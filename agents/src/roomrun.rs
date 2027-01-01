//! The work of the rooms. roomrules.rs says who speaks next; here it is done: a turn gets its place and a record of the host's inbox (kind `room`), the bot
//! its hidden chat of this room when it has none, the record its words; the end of the turn is asked by the record's number, its answer read by its place in
//! the journal and written into the feed; what it costs is counted; the owner is told once.
//!
//! **One change at a time.** What the rules decide is one transaction of the store (`Store::tx`): the line, the turn, the request move together or not at
//! all, and nothing is held in memory that a restart would lose. What goes over the wire comes after it and can be done twice: the record of a turn has the
//! request id `rt:<turn>`, the chat is looked for in the bot's record before one is opened, the adapter knows a number it has, a stop is repeated until it is
//! carried out. `pass` may run at any moment, any number of times.
//!
//! **A chat works beside its turns too**: a worker comes back and it begins a turn nobody numbered (`catch_up` brings its answer into the feed), a worker it
//! started is at work while it rests (`beside`). The page shows both, ■ stops both, and the money counts both.
use crate::botinbox::{self, Entry, Turn as Word};
use crate::bots::{self, Bot, Thread};
use crate::chatword::{self, as_recorded, ask, hold, journal, Asked, Came, Stills, Which, PAGE, PAGES, READ_AGAIN_MS, SOON_MS};
pub use crate::chatword::End;
use crate::flowchat::{self, Off};
use crate::roomread::{self, Bad};
use crate::roomrules::{self as rules, Is, State, OWNER, PLACES};
use crate::rooms::{self, Line, Member, Req, Room, Row, HALT_BOT, HALT_ENGINE, HALT_OUT, HALT_ROOM, HALT_WAY, HALT_WORKSPACE};
use crate::roomtext::{self as text, Said, Who};
use crate::App;
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A round waits so long for a bot who himself waits for something; then the others go on.
pub const WAIT_MS: i64 = 600_000;
/// A workspace seen stopped for so long in the middle of a request holds it no longer: the request stands. (A restart of it is shorter.)
const AWAY_MS: i64 = 120_000;
/// A stop the workspace has not answered is sent again.
const STOP_AGAIN_MS: i64 = 10_000;
/// A turn the adapter has, in a chat at rest that says nothing of why, is on its way for so long after anything moved there; then its engine does not start.
const START_MS: i64 = 30_000;
/// An engine may take its time to come up; one that has not after so long hangs, and the adapter waits for its first word for ever.
const HANG_MS: i64 = 120_000;
/// So long the next turn of a room with a limit of the day waits for the hub's word of what the last one cost.
const COUNT_MS: i64 = 5_000;
/// The late answers of a bot told one by one within a request; the next ones are counted.
pub const LATE_MAX: i64 = 2;
const TICK: Duration = Duration::from_secs(2);
/// What a turn waits for that belongs to the whole workspace, or to the place alone: nobody would get on without that bot, so its ten minutes do not run. (An engine
/// that does not start has an end of its own: `pass`.)
const SHARED: [&str; 5] = ["places", "silent", "spending", "engine", "files"];
/// … and of these, what stops everybody in the workspace at once and lets everybody go at once: who waits for it keeps his place, or more than two would go on then.
const KEEPS: &str = "waits_for IN ('silent', 'spending')";
fn keeps(t: &Row) -> bool { matches!(t.waits_for.as_deref(), Some("silent" | "spending")) }
/// What only the owner's word to that bot ends: his pause, the budget of his chat, the end of the continuations after a limit.
const FOR_HIM: [&str; 3] = ["pause", "budget", "stood"];
/// Whether room `room` waits for the owner: it stands until he presses or writes, or a bot of it does (notesover.rs).
pub(crate) fn waits_for_him(app: &App, room: &str) -> bool {
    crate::roomapi::cards(app).iter().any(|c| c["room"] == room) || app.store.read(|c| rooms::rows(c, "room = ?1 AND state != 'done' AND waits_for IS NOT NULL", &[&room])).unwrap_or_default().iter().any(|t| t.waits_for.as_deref().is_some_and(|w| FOR_HIM.contains(&w)))
}

#[derive(Default)]
pub struct Rooms {
    /// since when a workspace with something going is seen stopped; since when one is heard: what was in its chats before that, nobody has asked them yet
    away: Mutex<HashMap<String, i64>>,
    heard: Mutex<HashMap<String, i64>>,
    /// when a stop was sent last, by the chat or the number it names; when a chat last said that nothing of it runs
    sent: Mutex<HashMap<String, i64>>,
    rest: Mutex<HashMap<String, i64>>,
    /// the chats that have said something that is not believed yet, or whose agent goes on by himself (`still`)
    still: Stills,
    /// the turns whose end does not read, and since when the workspace refuses it (None — nobody has answered)
    unread: Mutex<HashMap<i64, Option<i64>>>,
    /// the chats seen in a turn they had begun by themselves after the day's money of their room was used up, each with the turns it had behind it then: that one is said to its end, and no other
    over: Mutex<HashMap<String, i64>>,
    /// the work beside the turns as the apps were last told of it, by room; whether its workspace was seen stopped then, or deleted: some of what a page shows hangs on that
    shown: Mutex<HashMap<String, (bool, bool, Vec<Beside>)>>,
    /// the workspaces whose work is under way (`beat`); whether one was asked for once more meanwhile
    under_way: Mutex<HashMap<String, bool>>,
    /// those in whose rooms something has moved: they are looked at now, not at the next beat (`wake`)
    moved: Mutex<HashSet<String>>,
    /// the clock at the last look (`set_back`)
    clock: std::sync::atomic::AtomicI64,
    wake: tokio::sync::Notify,
}
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(|p| p.into_inner()) }
fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }

/// The chats of the rooms, those of rooms that are no more among them, read once at the start — before the hub takes the first records in (main.rs).
pub fn mark(app: &App) {
    // (a service from before the rooms has run in between, put back by the owner's button. It took the end of a turn for itself, and gave up what it could not send: nobody would ask for either any more, the bot would never answer in
    // that room again, and the two places of the workspace would be held for good. The adapter is asked of both once more by their numbers. No record of this service is ever so while its turn is not over)
    let mine = "kind = 'room' AND n IN (SELECT inbox FROM room_turns WHERE state != 'done' AND inbox IS NOT NULL)";
    for (set, of) in [("ends = 1", "state = 'delivered' AND ends = 0"), ("state = 'waiting', why = 'ask', error = NULL, tries = 0, next_at = 0", "state = 'failed'")] {
        match app.store.inbox_exec(&format!("UPDATE bot_inbox SET {set} WHERE {mine} AND {of}"), &[]) { Ok(0) => {} Ok(n) => tracing::info!("rooms: turns the former service left behind: {n} — they will be asked about again"), Err(e) => tracing::warn!("rooms: the turns of the former service were not put right: {e:#}") }
    }
    // (what the owner tells all of them is said once more to whoever had it: a service from before that may have run in between, and it says nothing of a chat that was compressed under it, or of another one it has opened)
    let _ = app.store.tx(|c| Ok(c.execute("UPDATE room_members SET about_at = ?1 WHERE about_at != 0", [rooms::LOST])?));
    // (one who was taken out has his place there still. A chat that is to go is nobody's, whoever's row names it)
    let all = app.store.read(|c| Ok(c.prepare("SELECT r.workspace, m.chat, m.room FROM room_members m JOIN rooms r ON r.id = m.room WHERE m.chat IS NOT NULL AND NOT EXISTS (SELECT 1 FROM room_gone g WHERE g.workspace = r.workspace AND g.chat = m.chat) UNION SELECT workspace, chat, 'gone' FROM room_gone")?.query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?.collect::<rusqlite::Result<Vec<((String, String), String)>>>()?));
    let all = all.unwrap_or_default();
    for ((ws, chat), room) in &all { app.hub.room_chat(ws, chat, room); }
    // (the service went between "Start over" and the bots' records, `let_go`: the talk they have forgotten would come back with the chat)
    let to_go: HashSet<&(String, String)> = all.iter().filter(|x| x.1 == "gone").map(|x| &x.0).collect();
    for b in bots::all(app) { for r in b.threads.iter().filter(|t| t.is_room() && to_go.contains(&(b.workspace.clone(), t.session.clone()))).filter_map(|t| t.room.as_ref()) { bots::room_chat_lost(app, &b.id, r); } }
    bots::room_names(app, &all.into_iter().filter(|x| x.1 != "gone").map(|((_, chat), room)| (chat, room)).collect());
    // (a chat in a bot's record whose room is no more: the room was deleted while the chat was being opened, and the service went in that moment)
    let Ok(there) = app.store.read(|c| Ok(rooms::rooms(c, "1", &[])?.into_iter().map(|r| r.id).collect::<HashSet<_>>())) else { return };
    for (ws, chat) in bots::rooms_lost(app, &there) { nobodys(app, &ws, &chat); }
}
/// Chat `chat` of a room that is no more is to go, as those of a deleted room do (`sweep`); until then it stands in no list.
fn nobodys(app: &App, ws: &str, chat: &str) { let _ = app.store.tx(|c| rooms::gone(c, ws, chat, now_ms())); app.hub.room_chat(ws, chat, "gone"); }

// ---- the owner's word ----

#[derive(Debug, Clone, Default)]
pub struct Message { pub rid: String, pub text: String, /// the pictures, kept already: `{file, mime}`
    pub files: Vec<Value>, /// the bots named at its start
    pub names: Vec<String>, pub all: bool, /// the files of any kind it names, whole on the host (roomfiles.rs)
    pub uploads: Vec<crate::roomfiles::NewFile>, /// who, as the page showed it, answers
    pub shown: Vec<String> }
#[derive(Debug, PartialEq)]
pub enum Wrong { Gone, Changed, Late, Store, /// of a change of the room (roomedit.rs): six bots are in it; the last one stays; no such bot in its workspace; none in the room to lead it; the owner's instructions are others than his page had — these, of this version
    Full, Last, NoBot, NoLead, About(String, i64) }

/// The owner's message: its line, a turn for each it is to — in the open request, or in a new one. The same `rid` again is the same line (false). `Changed`:
/// now others would answer than the page showed.
pub fn say(app: &Arc<App>, room: &str, m: &Message, now: i64) -> Result<(Line, bool), Wrong> {
    let out = app.store.tx(|c| {
        let Some(r) = rooms::room(c, room)? else { return Ok(Err(Wrong::Gone)) };
        if let Some(l) = rooms::lines(c, "room = ?1 AND rid = ?2", &[&room, &m.rid])?.pop() { return Ok(Ok((l, false, r.workspace, Handed::default()))) }
        let (to, all) = rules::to_whom(&r.bots(), &r.lead, r.everyone, &m.names, m.all);
        if to.is_empty() || to.iter().collect::<HashSet<_>>() != m.shown.iter().collect::<HashSet<_>>() { return Ok(Err(Wrong::Changed)) }
        let mut q = match rooms::newest(c, room)?.filter(|q| q.q.state == State::Open) { Some(q) => q, None => rooms::begin(c, room, now)? };
        let mut l = Line { kind: "owner".into(), request: q.id, rid: Some(m.rid.clone()), asked: to.clone(), text: m.text.clone(), data: json!({ "files": m.files, "all": all, "named": !m.names.is_empty() }), at: now, ..Default::default() };
        l.n = rooms::add(c, room, &l)?;
        crate::roomfiles::taken(c, room, l.n, &m.uploads, now)?;
        q.q.say(l.n, &to, all);
        // (a run of a schedule he writes into is his matter from now on)
        (q.told, q.job) = (0, None);
        let mut h = Handed::default();
        for b in &to { take_over(c, &mut q, b, true, &mut h, now)?; }
        rooms::save(c, &mut q, now)?;
        renew(c, &q, &to, &mut h, now)?;
        Ok(Ok((l, true, r.workspace, h)))
    });
    let (l, new, ws, h) = out.map_err(|e| { tracing::warn!("rooms: the message was not written: {e:#}"); Wrong::Store })??;
    // (the owner's other devices see his message now, whether a turn moves by it or not)
    if new { h.go(app, now); changed(app, room); crate::hub::refresh_derived(app.clone()); pass(app, &ws, now); }
    Ok((l, new))
}

/// The records of the inbox a change of the turns moves, once it is written: the ones that go no more, the ones that are the owner's word now.
#[derive(Default)]
pub(crate) struct Handed { off: Vec<i64>, again: Vec<i64> }
impl Handed { pub(crate) fn go(self, app: &Arc<App>, now: i64) { for n in self.off { botinbox::room_off(app, n); } for n in self.again { botinbox::room_again(app, n, now); } } }

/// What a new turn of `bot` takes over from his earlier ones in this room, so that he has one turn that was not given yet and never a row of old ones: the owner's messages
/// of a turn nobody waits for any more that was not given (`Late`; held here for a limit, or for its place) — it is over. And when the owner speaks (`owner`), those
/// of a turn at the adapter that waits for nothing but his word (`FOR_HIM`): otherwise each would wait for the other. That one makes way, and what it was asked
/// is asked again.
pub(crate) fn take_over(c: &Connection, q: &mut Req, bot: &str, owner: bool, h: &mut Handed, now: i64) -> Result<()> {
    let (mut msgs, mut all) = (Vec::new(), true);
    for t in rooms::rows(c, "room = ?1 AND bot = ?2 AND state != 'done' AND stop IS NULL ORDER BY id", &[&q.room, &bot])? {
        let here = q.q.turns.iter().position(|x| x.id == t.id);
        if t.given_at.is_none() && t.is == Is::Late {
            c.execute("UPDATE room_turns SET state = 'done', done_at = ?2 WHERE id = ?1", params![t.id, now])?;
            if let Some(i) = here { q.q.turns[i].is = Is::Done; }
            h.off.extend(t.inbox);
        } else if owner && t.given_at.is_some() && t.waits_for.as_deref().is_some_and(|w| FOR_HIM.contains(&w)) {
            c.execute("UPDATE room_turns SET stop = ?2, moved_at = ?3 WHERE id = ?1", params![t.id, HALT_WAY, now])?;
            if let Some(i) = here { q.q.make_way(i); }
        } else { continue }
        if !t.msgs.is_empty() { all &= t.everyone; msgs.extend(t.msgs); }
    }
    q.q.take_over(bot, &msgs, all);
    Ok(())
}
/// The owner has spoken to a turn whose record is made already and waits here: the record is his word from now on, written now. A stopped workspace is woken by what he
/// said after its stop, and by whose word it is — by the record alone, no turn is read there (botwake.rs `wants`).
pub(crate) fn renew(c: &Connection, q: &Req, to: &[String], h: &mut Handed, now: i64) -> Result<()> {
    for t in q.q.turns.iter().filter(|t| t.is == Is::Line && t.begun && to.contains(&t.bot)) {
        let n: Option<i64> = c.query_row("SELECT inbox FROM room_turns WHERE id = ?1", [t.id], |r| r.get(0))?;
        let Some(n) = n else { continue };
        c.execute("UPDATE bot_inbox SET created_at = ?2, preview = json_set(COALESCE(preview, '{}'), '$.by', 'owner') WHERE n = ?1 AND state IN ('waiting', 'delivering')", params![n, now])?;
        c.execute("UPDATE bot_inbox SET next_at = ?2, tries = 0, why = NULL, error = NULL WHERE n = ?1 AND state = 'waiting' AND why IS NOT 'ask'", params![n, now])?;
        h.again.push(n);
    }
    Ok(())
}

/// "Continue" of the room's newest request: what a limit or a stopped workspace had left. The day limit gets as much again for today, counted from what is spent by
/// now
/// — turns under way end above it, and one press is to let the room go on —, when it is still used up: not after the owner has raised it, nor on the next day.
pub fn go_on(app: &Arc<App>, room: &str, now: i64) -> Result<(), Wrong> {
    let today = day(app, now);
    let (ws, h) = app.store.tx(|c| {
        let Some(r) = rooms::room(c, room)? else { return Ok(Err(Wrong::Gone)) };
        let Some(mut q) = rooms::newest(c, room)?.filter(|q| matches!(q.q.state, State::Limit | State::Stopped) && q.q.why != rules::BY_OWNER) else { return Ok(Err(Wrong::Late)) };
        if q.q.why == rules::DAY && spent(&r, &today) { c.execute("UPDATE rooms SET day_more = MAX(day_more, day_cost - day_usd) + day_usd WHERE id = ?1", [room])?; }
        q.q.go_on();
        (q.told, q.job) = (0, None);
        let mut h = Handed::default();
        for b in q.q.turns.iter().filter(|t| t.is == Is::Line).map(|t| t.bot.clone()).collect::<Vec<_>>() { take_over(c, &mut q, &b, true, &mut h, now)?; }
        rooms::save(c, &mut q, now)?;
        Ok(Ok((r.workspace, h)))
    }).map_err(|_| Wrong::Store)??;
    h.go(app, now);
    changed(app, room);
    crate::hub::refresh_derived(app.clone());
    pass(app, &ws, now);
    Ok(())
}

/// ■: one bot of the room, or all of it — with everything his chat has set going (`halts`). What was not given is over at once, what was given when the adapter says so.
/// One line of the feed for a press: now, or, of one bot who has a turn, when that turn ends.
pub fn stop(app: &Arc<App>, room: &str, bot: Option<&str>, now: i64) -> Result<(), Wrong> {
    let Some(ws) = app.store.read(|c| Ok(rooms::room(c, room)?.map(|r| r.workspace))).map_err(|_| Wrong::Store)? else { return Err(Wrong::Gone) };
    let records = app.hub.chats_of(&ws);
    let off = app.store.tx(|c| {
        let Some(r) = rooms::room(c, room)? else { return Ok(Err(Wrong::Gone)) };
        let on = |b: &str| bot.is_none_or(|x| x == b);
        // (what he was asked before the press, and is to be given when the round is over, is stopped with the rest)
        if let (Some(b), Some(mut q)) = (bot, rooms::newest(c, room)?.filter(|q| q.q.state == State::Open)) { q.q.lay(b); rooms::save(c, &mut q, now)?; }
        let going: Vec<Row> = rooms::rows(c, "room = ?1 AND state != 'done' ORDER BY id", &[&room])?.into_iter().filter(|t| on(&t.bot) && !crate::roomedit::left(t)).collect();
        let work = beside(&r, &records).iter().any(|x| on(&x.bot));
        let newest = rooms::newest(c, room)?;
        let request = newest.as_ref().map(|q| q.id).unwrap_or(0);
        let mut q = newest.filter(|q| q.q.state == State::Open);
        let said = |t: &Row| t.given_at.is_some() && t.stop.as_deref().is_none_or(|s| s == HALT_BOT);
        // (one bot who has a turn: the line comes with its end, and says what became of it)
        let n = if bot.is_some() && going.iter().any(said) || !(work || !going.is_empty() || bot.is_none() && q.is_some()) { 0 } else { rooms::note(c, room, request, bot.unwrap_or(""), "stopped", json!({}), now)? };
        if let (None, Some(q)) = (bot, q.as_mut()) { q.q.stand(rules::BY_OWNER, n, &r.bots()); q.told = 2; rooms::save(c, q, now)?; }
        let mut off = Vec::new();
        for t in &going {
            if t.given_at.is_some() { c.execute("UPDATE room_turns SET stop = ?2, moved_at = ?3 WHERE id = ?1 AND stop IS NULL", params![t.id, if bot.is_some() { HALT_BOT } else { HALT_ROOM }, now])?; continue }
            off.extend(t.inbox);
            let i = q.as_ref().and_then(|q| q.q.turns.iter().position(|x| x.id == t.id));
            match (bot, q.as_mut(), i) {
                // (behind his own turn that is being stopped: over with it — `end_turn`)
                (Some(_), Some(q), Some(i)) if n == 0 => { c.execute("UPDATE room_turns SET stop = ?2, inbox = NULL WHERE id = ?1", params![t.id, HALT_BOT])?; q.q.behind_stop(i, r.n); rooms::save(c, q, now)?; }
                (Some(_), Some(q), Some(i)) => { q.q.halted(i, n); rooms::save(c, q, now)?; }
                _ => { c.execute("UPDATE room_turns SET state = 'done', stop = ?3, done_at = COALESCE(done_at, ?2) WHERE id = ?1", params![t.id, now, HALT_ROOM])?; }
            }
        }
        // (the ■ he has come back with does the same, and what was said before it nobody is to hear: it stays that one)
        for m in r.members.iter().filter(|m| !m.unheard() && m.chat.is_some() && on(&m.bot)) { c.execute("UPDATE room_members SET stop_at = ?3 WHERE room = ?1 AND bot = ?2", params![room, m.bot, now])?; }
        Ok(Ok(off))
    }).map_err(|e| { tracing::warn!("rooms: the stop was not written: {e:#}"); Wrong::Store })??;
    for n in off { botinbox::room_off(app, n); }
    changed(app, room);
    pass(app, &ws, now);
    Ok(())
}

// ---- what goes on ----

/// What holds a turn that has its place: None — it is on its way to the bot, or he thinks —, else what it waits for (a word the page knows) and until when (ms). Only
/// what is known to go on counts as thinking: a word not known here waits, gives its place back and has its ten minutes.
fn stands(app: &App, ws: &str, t: &Row, record: Option<&Entry>, now: i64) -> Option<(&'static str, Option<i64>)> {
    if !app.hub.listening(ws) { return Some(("silent", None)) }
    if t.given_at.is_none() {
        // not given yet: what holds its record here (none — it was made this moment, or is being tried)
        let why = record.filter(|e| e.state == "waiting")?.why.as_deref()?;
        return match why {
            "limit" => Some(("limit", bots::one(app, &t.bot).ok().and_then(|b| limited(app, &b, record?.chat.as_str(), now)))),
            "busy" | "behind" => Some(("busy", None)), "places" => Some(("places", None)), "budget" => Some(("spending", None)), "silent" => Some(("silent", None)), "files" => Some(("files", None)),
            "settings" | "account" | "engine" | "unreadable" => Some(("settings", None)),
            "stopped" | "starting" => None,
            w if crate::botwake::is_word(w) => None,
            _ => Some(("retry", None)),
        }
    }
    let r = app.hub.record_of(ws, t.chat.as_deref()?)?;
    let n = |k: &str| r.get(k).and_then(|x| x.as_i64());
    let status = r["status"].as_str().unwrap_or("");
    if n("pending").unwrap_or(0) > 0 || status == "waiting" { return Some(("owner", None)) }
    let moved = t.given_at.unwrap_or(0).max(last_moved(&r, now)).max(lock(&app.bots.rooms.heard).get(ws).copied().unwrap_or(0));
    // (at rest himself, he may work on through helpers: his turn is over when they have reported — `over`)
    if status == "working" || status == "starting" && now - moved < HANG_MS || roomread::helpers(&r) { return None }
    if let Some(until) = n("limit_until").filter(|u| *u > now) { return Some(("limit", Some(until))) }
    match r["waits_for"].as_str() {
        Some("slot") => return Some(("slot", None)),
        // (a limit with no time: the end of a chain of continuations — the chat stands until the owner writes to the bot; its time just over — it goes in a moment)
        Some("limit") => return Some((if n("limit_until").is_none() { "stood" } else { "limit" }, None)),
        Some("pause") => return Some(("pause", None)),
        Some("budget") => return Some(("budget", None)),
        Some("host_limit") => return Some(("spending", None)),
        Some("settings") => return Some(("settings", None)),
        Some(_) => return Some(("retry", None)),
        None => {}
    }
    if r.pointer("/engine_next/waits").is_some_and(|w| !w.is_null() && *w != json!(false) && *w != json!("")) { return Some(("settings", None)) }
    // (a turn the engine has begun by itself: the record shows it from its first whole answer on)
    if t.chat.as_deref().is_some_and(|c| lock(&app.bots.rooms.still).get(c).is_some_and(|s| s.works && now - s.read < 2 * READ_AGAIN_MS)) { return None }
    // at rest, and not a word of why: on its way for a moment — it is being handed over, its end is being asked —, then an engine that does not start
    if now - moved < START_MS { return None }
    // (the adapter has not said that it has the message: its word is lost again and again, and the tries of the record have an end of their own. Nothing is known of an engine. Nor is it the engine when he has
    // answered, and the end of his turn does not read)
    let word = if record.is_some_and(|e| matches!(e.state.as_str(), "waiting" | "delivering")) { "silent" } else if lock(&app.bots.rooms.unread).contains_key(&t.id) { "retry" } else { "engine" };
    // (what held him a moment ago holds him no more, whatever time that took: he is on his way from now on)
    match t.waits_for.as_deref() { Some(w) if w != word => None, None if now - t.moved_at.unwrap_or(0) < START_MS => None, _ => Some((word, None)) }
}

/// When something moved last in the chat of record `r` (ms); 0 — it names a moment that is to come: the clock was set back since.
fn last_moved(r: &Value, now: i64) -> i64 { r["updated_at"].as_i64().map(|t| t.saturating_mul(1000)).filter(|t| *t <= now + 60_000).unwrap_or(0) }

/// The work of a bot in a room that has no number: a turn his chat has begun by itself (`thinks`), one of those that asks the owner (`waits`), or — his chat at rest — a
/// worker he started, a subagent he left in the background (`apart`; `why` `owner` when one of them asks the owner). `since` — ms, 0 — not known.
#[derive(Debug, Clone, PartialEq)]
pub struct Beside { pub bot: String, pub state: &'static str, pub why: &'static str, pub since: i64 }
fn thinks(s: &Value) -> bool { matches!(s["status"].as_str(), Some("starting" | "working")) }
pub(crate) fn asks(s: &Value) -> bool { s["status"] == "waiting" || s["status"] == "idle" && s["pending"].as_i64().unwrap_or(0) > 0 }
/// (a worker goes on after its turn too: with what it left in the background, and by itself once a limit is over)
pub(crate) fn goes_on(w: &Value) -> bool { thinks(w) || asks(w) || w["status"] == "idle" && w["background"].as_i64().unwrap_or(0) > 0 || w["limit_until"].is_i64() && w["continues"] != false }
/// The workers chat `chat` has started, among the hub's records of its workspace.
pub(crate) fn workers<'a>(records: &'a [Value], chat: &str) -> impl Iterator<Item = &'a Value> { let chat = json!(chat); records.iter().filter(move |w| w.pointer("/bot/kind") == Some(&json!("worker")) && w.pointer("/bot/by") == Some(&chat)) }
/// What chat `chat` has at work beside its turns, by their ids: the workers it has started, the commands and subagents it has left running. Each wakes it when it is over.
pub(crate) fn at_work(records: &[Value], chat: &str) -> Vec<String> {
    let tasks = records.iter().filter(|s| s["id"] == chat).flat_map(|s| s["tasks"].as_array().into_iter().flatten()).filter_map(|t| t["task_id"].as_str());
    workers(records, chat).filter(|w| goes_on(w)).filter_map(|w| w["id"].as_str()).chain(tasks).map(str::to_string).collect()
}
/// … of every bot of room `r`, by the hub's records of its workspace; none of a workspace that does not run (`Hub::chats_of`).
pub fn beside(r: &Room, records: &[Value]) -> Vec<Beside> {
    r.members.iter().filter(|m| m.left_at.is_none()).filter_map(|m| {
        let chat = m.chat.as_deref()?;
        let s = records.iter().find(|s| s["id"] == chat)?;
        let b = |state, why, since| Some(Beside { bot: m.bot.clone(), state, why, since });
        // (a record no newer than the end of the turn that was read last says how he was before that end: he would be at work once more under his own answer, for a moment)
        let new = s["last_seq"].as_i64().is_none_or(|n| n > m.seen_seq as i64);
        if new && asks(s) { return b("waits", "owner", 0) }
        if new && thinks(s) { return b("thinks", "", 0) }
        let mine: Vec<&Value> = workers(records, chat).filter(|w| goes_on(w)).collect();
        let agents = s["tasks"].as_array().into_iter().flatten().filter(|t| t["task_type"] == "local_agent");
        let since = mine.iter().filter_map(|w| Some(w["created_at"].as_i64()?.saturating_mul(1000))).chain(agents.map(|t| t["started_at"].as_i64().unwrap_or(0))).min()?;
        b("apart", if mine.iter().any(|w| asks(w)) { "owner" } else { "" }, since)
    }).collect()
}

struct Tell { room: Room, request: i64 }

/// One pass over the rooms of workspace `ws` at `now`: rounds that are over are closed, those whose bots only wait go on without them, what the workspace
/// or the day limit holds stands, places are given; then — outside the change — the records are made and the owner is told.
pub fn pass(app: &Arc<App>, ws: &str, now: i64) {
    let running = app.hub.running().contains(ws);
    // (a stop that was seen: "unknown" of a core that does not reach Coder, a start under way are none — botwake.rs `off`. A workspace the core does not know was deleted)
    let status = app.hub.status_of(ws);
    let lost = app.hub.loaded() && status.is_none();
    let away = { let mut a = lock(&app.bots.rooms.away); if lost || status.as_deref().is_some_and(crate::botwake::off) { Some(*a.entry(ws.to_string()).or_insert(now)) } else { a.remove(ws); None } };
    let gone = away.is_some_and(|t| now - t >= AWAY_MS);
    { let mut h = lock(&app.bots.rooms.heard); if running && app.hub.listening(ws) { h.entry(ws.to_string()).or_insert(now); } else { h.remove(ws); } }
    // (it runs, or nobody can say so now: then all is as it was — who waits, since when, who has a place)
    let on = running || away.is_none();
    if lost && gone { return forsake(app, ws, now) }
    let stopped = crate::botwake::stop_of(app, ws).or(away).unwrap_or(i64::MIN);
    const GOING: &str = "state != 'done' AND room IN (SELECT id FROM rooms WHERE workspace = ?1) ORDER BY id";
    // (a record that does not read now is not one that is gone: nothing is done in this pass)
    let look = || { let g = app.store.read(|c| rooms::rows(c, GOING, &[&ws])).ok()?; let mut r: HashMap<i64, Entry> = HashMap::new(); for n in g.iter().filter_map(|t| t.inbox) { if let Some(e) = app.store.inbox_rows("n = ?1", &[&n]).ok()?.pop() { r.insert(e.n, e); } } Some((g, r)) };
    let Some((mut going, mut records)) = look() else { return };
    if mend(app, &going, &records, now) { let Some(l) = look() else { return }; (going, records) = l; }
    let at: HashMap<i64, (&'static str, Option<i64>)> = if running { going.iter().filter(|t| t.begun).filter_map(|t| Some((t.id, stands(app, ws, t, t.inbox.and_then(|n| records.get(&n)), now)?))).collect() } else { HashMap::new() };
    let today = day(app, now);
    // how far the hub has heard of each chat's journal
    let chats = app.hub.chats_of(ws);
    let heard: HashMap<String, i64> = chats.iter().filter_map(|s| Some((s["id"].as_str()?.to_string(), s["last_seq"].as_i64()?))).collect();
    let done: Result<(Vec<Tell>, Handed, HashSet<String>)> = app.store.tx(|c| {
        let (mut tell, mut h, mut moved) = (Vec::new(), Handed::default(), HashSet::new());
        let all = rooms::rooms(c, "workspace = ?1 ORDER BY id", &[&ws])?;
        // who waits, and since when: a place given back, and the ten minutes
        let mut going = rooms::rows(c, GOING, &[&ws])?;
        for i in 0..if running || !on { going.len() } else { 0 } {
            let t = &going[i];
            // (one in line behind another turn of his own that waits, waits as long as that one does — for the workspace, when that one does)
            let before = || going.iter().filter(|x| x.id != t.id && x.room == t.room && x.bot == t.bot && x.begun).filter_map(|x| Some((x.waits_since?, SHARED.into_iter().find(|w| x.waits_for.as_deref() == Some(*w)).unwrap_or("busy")))).min();
            // (the owner's word that is late and has not begun, in a room whose money for today is used up: it is given when the day has some — tomorrow, or when he raises the limit —, and the page is to say so, not that he stands in line)
            let poor = || t.is == Is::Late && t.stop.is_none() && all.iter().any(|r| r.id == t.room && spent(r, &today)) && c.query_row("SELECT state != 'open' FROM room_requests WHERE id = ?1", [t.request], |r| r.get(0)).unwrap_or(false);
            let (w, since) = if t.begun { (at.get(&t.id).copied(), None) } else { match before().filter(|_| running) { Some((since, w)) => (Some((w, None)), Some(since)), None => (poor().then_some(("money", None)), None) } };
            if w.map(|w| w.0) == t.waits_for.as_deref() && w.and_then(|w| w.1) == t.waits_until && (since.is_none() || since == t.waits_since) { continue }
            let since = w.map(|_| since.or(t.waits_since).unwrap_or(now));
            c.execute("UPDATE room_turns SET moved_at = CASE WHEN waits_for IS ?3 THEN moved_at ELSE ?5 END, waits_since = ?2, waits_for = ?3, waits_until = ?4 WHERE id = ?1", params![t.id, since, w.map(|w| w.0), w.and_then(|w| w.1), now])?;
            moved.insert(t.room.clone());
            let t = &mut going[i];
            (t.waits_since, t.waits_for, t.waits_until) = (since, w.map(|w| w.0.to_string()), w.and_then(|w| w.1));
        }
        let waits = |id: i64, ms: i64, whose: fn(&str) -> bool| going.iter().any(|t| t.id == id && t.waits_since.is_some_and(|s| now - s >= ms) && t.waits_for.as_deref().is_some_and(whose));
        // an engine that has not started in ten minutes will not: the turn ends, and the feed says why (one in line behind it is his next turn: it is tried)
        for t in going.iter().filter(|t| running && t.given_at.is_some() && t.stop.is_none() && waits(t.id, WAIT_MS, |w| w == "engine")) { c.execute("UPDATE room_turns SET stop = ?2 WHERE id = ?1", params![t.id, HALT_ENGINE])?; moved.insert(t.room.clone()); }
        let mut open: Vec<Req> = Vec::new();
        for r in &all {
            // (a bot who is out of the room, woken there by a command he had left running: he is stopped again — nobody sees him go on, and nobody hears him)
            for m in r.members.iter().filter(|m| m.left_at.is_some() && m.stop_at.is_none() && awake(m, &chats)) { c.execute("UPDATE room_members SET stop_at = ?3 WHERE room = ?1 AND bot = ?2", params![r.id, m.bot, now])?; }
            let Some(mut q) = rooms::newest(c, &r.id)? else { continue };
            let bots = r.bots();
            if q.q.state == State::Open {
                let was = q.clone();
                let mine = |q: &Req, t: &Row| q.q.turns.iter().any(|x| x.id == t.id && matches!(x.is, Is::Line | Is::Sent));
                // the workspace went in the middle, and the owner has written nothing since that is to wake it
                let woken = || -> Result<bool> { for t in going.iter().filter(|t| t.is == Is::Line && t.caller == OWNER && mine(&q, t)) { if rooms::word_at(c, t)? > stopped { return Ok(true) } } Ok(false) };
                if gone && going.iter().any(|t| mine(&q, t)) && !woken()? {
                    let n = rooms::note(c, &r.id, q.id, "", "workspace", json!({}), now)?;
                    // (its turns alone: a late one of before, for which nobody waits, goes on when the workspace does)
                    for t in going.iter().filter(|t| mine(&q, t)) { if t.given_at.is_some() { c.execute("UPDATE room_turns SET stop = COALESCE(stop, ?2) WHERE id = ?1", params![t.id, HALT_WORKSPACE])?; } else { h.off.extend(t.inbox); } }
                    q.q.stand(rules::WORKSPACE, n, &bots);
                } else {
                    let over = |q: &Req, i: usize| waits(q.q.turns[i].id, WAIT_MS, |w| !SHARED.contains(&w));
                    if running && q.q.stuck(|i| over(&q, i)) {
                        let last = rooms::lines(c, "room = ?1 ORDER BY n DESC LIMIT ?2", &[&r.id, &(rooms::BOTS_MAX as i64)])?;
                        let said = |b: &str| last.iter().take_while(|l| l.kind == "note" && l.data["code"] == "waits" && l.request == q.id).find(|l| l.bot == b).map(|l| l.n);
                        if let Some(lines) = q.q.go_without(r.n + 1, &bots, said) {
                            for (k, b) in lines.iter().enumerate() {
                                let w = going.iter().filter(|t| t.room == r.id && t.bot == *b && t.waits_for.is_some()).min_by_key(|t| (!t.begun, t.id));
                                let n = rooms::note(c, &r.id, q.id, b, "waits", json!({ "for": w.and_then(|w| w.waits_for.clone()), "until": w.and_then(|w| w.waits_until) }), now)?;
                                anyhow::ensure!(n == r.n + 1 + k as i64, "line {n}, not {}", r.n + 1 + k as i64);
                            }
                        } else if q.told == 0 && going.iter().any(|t| mine(&q, t) && t.begun && t.waits_for.as_deref() != Some("owner")) {
                            // (who waits for the owner has told him himself: his request for leave is a notification)
                            tell.push(Tell { room: r.clone(), request: q.id });
                        }
                    }
                    q.q.close(&bots);
                    for b in q.q.turns.iter().filter(|t| t.id == 0).map(|t| t.bot.clone()).collect::<Vec<_>>() { take_over(c, &mut q, &b, false, &mut h, now)?; }
                    if spent(r, &today) { q.q.no_money(&bots); }
                }
                rooms::save(c, &mut q, now)?;
                if q != was { moved.insert(r.id.clone()); }
            }
            if let Some(cut) = beyond(app, r, &going, &chats, &today) {
                for bot in cut {
                    // (stopped once more — by a command that has ended since, a wait —: the line and the card are there)
                    if !(q.q.state != State::Open && q.q.left.iter().any(|l| l.to == bot && l.row == 0)) {
                        rooms::note(c, &r.id, q.id, &bot, "money", json!({}), now)?;
                        let over = q.q.state != State::Open;
                        q.q.cut_short(&bot);
                        // (it comes to stand now, whatever it was: a card of its own, a notification)
                        if over && q.q.why == rules::DAY { (q.told, q.done_at) = (0, None); }
                        rooms::save(c, &mut q, now)?;
                    }
                    c.execute("UPDATE room_members SET stop_at = ?3 WHERE room = ?1 AND bot = ?2", params![r.id, bot, now])?;
                    moved.insert(r.id.clone());
                }
            }
            // (a run of a schedule nobody had anything to say to is folded, and nobody is told: `settle`; one before the newest too, which has waited for a word that was late)
            let mut over = rooms::requests(c, "room = ?1 AND id < ?2 AND state != 'open' AND told < 2 AND job IS NOT NULL ORDER BY id", &[&r.id, &q.id])?;
            if q.q.state == State::Open { open.push(q); } else if q.told < 2 { over.push(q); }
            for mut q in over { if !crate::roomjobs::settle(c, r, &mut q, now)? { tell.push(Tell { room: r.clone(), request: q.id }); } else if q.told == 2 { moved.insert(r.id.clone()); } }
        }
        // … and the requests, whatever became of them, with a word of the owner that waits for its bot: it is late, and is given all the same — when the day has money
        for id in going.iter().filter(|t| t.is == Is::Late && !t.begun && t.stop.is_none()).map(|t| t.request).collect::<std::collections::BTreeSet<_>>() {
            if open.iter().any(|q| q.id == id) || all.iter().any(|r| going.iter().any(|t| t.request == id && t.room == r.id) && spent(r, &today)) { continue }
            open.extend(rooms::requests(c, "id = ?1", &[&id])?);
        }
        // the places: two think at once in the workspace; who waits has given his back. The owner's word first, then the oldest
        // (in a workspace that does not run nobody thinks: a place is held by what waits for it to start)
        let thinks = going.iter().filter(|t| t.begun && (t.waits_since.is_none() || keeps(t)) && (on || t.given_at.is_none())).filter(|t| !t.inbox.is_some_and(|n| h.off.contains(&n))).count();
        let mut free = PLACES.saturating_sub(thinks);
        let mut may: Vec<(bool, i64, usize, usize)> = Vec::new();
        for (k, q) in open.iter().enumerate() {
            // (a room with a limit of the day: the hub may hear a moment later than the adapter has told of it that a turn is over, and what it cost comes with that. Nobody begins before it is counted)
            let behind = |m: &Member| m.chat.as_deref().and_then(|chat| heard.get(chat)).is_some_and(|n| *n < m.seen_seq as i64);
            if all.iter().any(|r| r.id == q.room && r.day_usd > 0.0 && r.members.iter().any(behind)) && c.query_row("SELECT COALESCE(MAX(done_at), 0) FROM room_turns WHERE room = ?1", [&q.room], |r| r.get::<_, i64>(0))? > now - COUNT_MS { continue }
            let busy = |b: &str| going.iter().any(|t| t.room == q.room && t.bot == b && t.request != q.id && t.begun);
            let halts = |id: i64| going.iter().any(|t| t.id == id && t.stop.is_some());
            if on { for i in q.q.may_begin(busy) { let t = &q.q.turns[i]; if !halts(t.id) { may.push((t.by != OWNER, t.id, k, i)); } } }
            // (a workspace that does not run: the owner's word gets its record at once, whoever else has one there — it is the record that wakes it; nothing goes
            // before the bot's turn of before is over: `lay`)
            else { for (i, t) in q.q.turns.iter().enumerate().filter(|(_, t)| t.is == Is::Line && !t.begun && t.by == OWNER) { may.push((false, t.id, k, i)); } }
        }
        may.sort_unstable();
        let mut begun = Vec::new();
        for (_, id, k, i) in may { if free == 0 { break } free -= 1; open[k].q.turns[i].begun = true; begun.push(id); moved.insert(open[k].room.clone()); }
        for q in open.iter_mut() { rooms::save(c, q, now)?; }
        for id in begun { c.execute("UPDATE room_turns SET moved_at = ?2 WHERE id = ?1", params![id, now])?; }
        Ok((tell, h, moved))
    });
    let (tell, h, moved) = match done { Ok(d) => d, Err(e) => { tracing::warn!("rooms: {ws}: the pass was not written: {e:#}"); return } };
    h.go(app, now);
    offer(app, ws, running, now);
    for t in tell { told(app, &t); }
    for r in moved { changed(app, &r); }
}
/// The workspace was deleted, and its chats with it: nothing of its rooms goes on, and nothing is asked of the owner. What was said is read, until he deletes the room.
fn forsake(app: &Arc<App>, ws: &str, now: i64) {
    let of = "room IN (SELECT id FROM rooms WHERE workspace = ?1)";
    let moved = app.store.tx(|c| {
        let mut moved: Vec<String> = c.prepare(&format!("SELECT DISTINCT room FROM room_turns WHERE state != 'done' AND {of}"))?.query_map([ws], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for r in rooms::rooms(c, "workspace = ?1", &[&ws])? {
            let Some(mut q) = rooms::newest(c, &r.id)?.filter(|q| q.q.state == State::Open || q.told < 2) else { continue };
            if q.q.state == State::Open { let n = rooms::note(c, &r.id, q.id, "", "workspace", json!({}), now)?; q.q.stand(rules::WORKSPACE, n, &r.bots()); }
            q.told = 2;
            rooms::save(c, &mut q, now)?;
            if !moved.contains(&r.id) { moved.push(r.id); }
        }
        c.execute(&format!("UPDATE bot_inbox SET state = 'removed', why = 'gone', body = 'null', ends = 0, done_at = ?2, updated_at = ?2 WHERE kind = 'room' AND n IN (SELECT inbox FROM room_turns WHERE state != 'done' AND {of})"), params![ws, now])?;
        c.execute(&format!("UPDATE room_turns SET state = 'done', done_at = COALESCE(done_at, ?2) WHERE state != 'done' AND {of}"), params![ws, now])?;
        c.execute(&format!("UPDATE room_members SET stop_at = NULL WHERE stop_at IS NOT NULL AND {of}"), [ws])?;
        // (the chats that were to go, the folders of deleted rooms: they went with it, and nobody is there to be asked)
        for t in ["room_gone", "room_litter"] { c.execute(&format!("DELETE FROM {t} WHERE workspace = ?1"), [ws])?; }
        Ok(moved)
    });
    for r in moved.unwrap_or_default() { changed(app, &r); }
}
/// The turns that have a place and no record of the inbox yet — begun a moment ago, or before a restart — get it.
fn offer(app: &Arc<App>, ws: &str, running: bool, now: i64) {
    let begun = app.store.read(|c| rooms::rows(c, "state != 'done' AND begun = 1 AND inbox IS NULL AND room IN (SELECT id FROM rooms WHERE workspace = ?1) ORDER BY id", &[&ws])).unwrap_or_default();
    for t in begun {
        let Ok(b) = bots::one(app, &t.bot) else { continue };
        let chat = chat_of(app, &t.room, &t.bot).unwrap_or_else(|| format!("room:{}", t.room));
        // (in a workspace that does not run the record is as old as the word: only what he said after its stop wakes it. In one that runs its day begins now)
        let at = if running { now } else { app.store.read(|c| rooms::word_at(c, &t)).unwrap_or(now).min(now) };
        match botinbox::room_turn(app, &b, &chat, t.id, &t.caller, at) {
            Ok(n) => { let _ = app.store.tx(|c| Ok(c.execute("UPDATE room_turns SET inbox = ?2 WHERE id = ?1", params![t.id, n])?)); }
            Err(crate::ApiError(_, w)) => tracing::warn!("rooms: turn {} was not recorded in the inbox: {w} (again in a pass, {now})", t.id),
        }
    }
}
fn chat_there(app: &App, room: &str) -> bool { app.store.read(|c| Ok(rooms::room(c, room)?.is_some())).unwrap_or(true) }
fn chat_of(app: &App, room: &str, bot: &str) -> Option<String> { app.store.read(|c| Ok(rooms::room(c, room)?.and_then(|r| r.member(bot).and_then(|m| m.chat.clone())))).ok().flatten() }

/// Whether the chat of member `m` is at work, or a worker it has started. (A record no newer than what was read of it last says how it was before that: `beside`.)
fn awake(m: &Member, records: &[Value]) -> bool {
    let Some(chat) = m.chat.as_deref() else { return false };
    let works = |s: &Value| matches!(s["status"].as_str(), Some("starting" | "working" | "waiting")) || s["pending"].as_i64().unwrap_or(0) > 0;
    let his = |s: &Value| s["id"] == chat && s["last_seq"].as_i64().is_none_or(|n| n > m.seen_seq as i64) || s.pointer("/bot/kind") == Some(&json!("worker")) && s.pointer("/bot/by") == Some(&json!(chat));
    records.iter().any(|s| his(s) && works(s))
}

/// Room `r` has used up its money for today: the bots who are at work there with no turn of the room, and are to be stopped as ■ stops them. A turn that was given is said to its end; and so is one a bot has begun by himself — mostly
/// to tell what his worker has brought —, but one alone: a worker, a helper left behind, the turn after that one go on no more. (Otherwise each end of a worker would wake the bot, who starts the next one, and no limit would ever hold
/// them.) None — the room has money.
fn beyond(app: &App, r: &Room, going: &[Row], chats: &[Value], today: &str) -> Option<Vec<String>> {
    let mut seen = lock(&app.bots.rooms.over);
    if !spent(r, today) { for m in &r.members { if let Some(chat) = &m.chat { seen.remove(chat); } } return None }
    let mut cut = Vec::new();
    for x in beside(r, chats) {
        let Some(m) = r.member(&x.bot).filter(|m| m.stop_at.is_none()) else { continue };
        if going.iter().any(|t| t.room == r.id && t.bot == x.bot && t.given_at.is_some()) { continue }
        let turns = || m.chat.as_deref().and_then(|chat| Some((chat, chats.iter().find(|s| s["id"] == chat)?.pointer("/usage/turns")?.as_i64()?)));
        if x.state != "apart" { if let Some((chat, n)) = turns() { if n <= *seen.entry(chat.to_string()).or_insert(n) { continue } } }
        cut.push(x.bot);
    }
    Some(cut)
}
pub(crate) fn day(app: &App, now: i64) -> String { crate::routines::owner_date(app, now / 1000) }
pub(crate) fn spent(r: &Room, today: &str) -> bool { r.day_usd > 0.0 && r.day == today && r.day_cost >= r.day_usd + r.day_more }

// ---- a turn goes to its bot ----

/// Why a turn does not go now.
pub enum No { /// it is over: its record goes with it
    Over, /// it is to stop, and a delivery of it may have reached the adapter: only the adapter's word ends it
    Asked, Held(&'static str, String), Again(String), /// refused by what it is, in the words of whoever refused: asking again brings nothing
    Refused(String) }

/// Until when (ms) the usage limit of the sign-in holds the turn, when it is known: by the bot's chat of the room, or, with none yet, by his main chat.
pub fn limited(app: &App, b: &Bot, chat: &str, now: i64) -> Option<i64> {
    let r = app.hub.record_of(&b.workspace, chat).or_else(|| app.hub.record_of(&b.workspace, b.chat_session.as_deref()?))?;
    r.get("limit_until").and_then(|u| u.as_i64()).filter(|u| *u > now)
}

/// The turn a record is of: by its request id, which it has from the first — the number of the record is written into the turn a moment later.
fn turn_of(e: &Entry) -> Option<i64> { e.request_id.as_deref()?.strip_prefix("rt:")?.parse().ok() }

/// The record of a turn made ready to go: the bot's chat for the room — found, or opened now — and its words. Written once: a second try sends the same.
pub async fn lay(app: &Arc<App>, b: &Bot, e: &mut Entry, now: i64) -> Result<(), No> {
    let again = |e: anyhow::Error| No::Again(format!("{e:#}"));
    let Some(id) = turn_of(e) else { return Err(No::Over) };
    let Some(t) = app.store.read(|c| rooms::rows(c, "id = ?1", &[&id])).map_err(again)?.pop() else { return Err(No::Over) };
    if t.stop.is_some() && t.given_at.is_some() && t.is != Is::Done { return Err(No::Asked) }
    if t.is == Is::Done || t.stop.is_some() { return Err(No::Over) }
    if t.given_at.is_some() {
        if let Some(c) = t.chat { e.chat = c; }
        // (its words are kept until the adapter has said that it has them: there are none — it has, and nothing empty goes to the bot)
        e.body = app.store.inbox_body(e.n).map_err(again)?.ok_or(No::Asked)?;
        return Ok(())
    }
    // (one turn of a bot at a time; and none while his chat has not carried out the owner's ■: a stop names the chat, and would reach the new turn)
    let (before, halts, think) = app.store.read(|c| Ok((
        !rooms::rows(c, "room = ?1 AND bot = ?2 AND id != ?3 AND given_at IS NOT NULL AND state != 'done'", &[&t.room, &t.bot, &t.id])?.is_empty(),
        rooms::room(c, &t.room)?.is_some_and(|r| r.member(&t.bot).is_some_and(|m| m.stop_at.is_some())),
        // (the places again: one that began while the workspace did not run finds there who was at work before)
        rooms::rows(c, &format!("given_at IS NOT NULL AND state != 'done' AND (waits_since IS NULL OR {KEEPS}) AND stop IS NULL AND room IN (SELECT id FROM rooms WHERE workspace = ?1)"), &[&b.workspace])?.len()))).map_err(again)?;
    if before || halts { return Err(No::Held("busy", said!("the bot is still finishing its previous turn in this room").into())) }
    if think >= PLACES { return Err(No::Held("places", said!("two are thinking at once").into())) }
    let chat = bring(app, b, &t, e.tries).await?;
    // (the files of what he is about to read are laid before the turn goes; a message that has come in since may have brought more)
    for _ in 0..3 {
        crate::roomfiles::ready(app, b, &t, &chat, now).await?;
        match give(app, id, e.n, b, &chat, now).map_err(again)? { Gave::Body(body) => { e.chat = chat; e.body = body; changed(app, &t.room); return Ok(()) } Gave::Over => return Err(No::Over), Gave::Again => {} }
    }
    Err(No::Held("files", said!("the room's files are still being copied").into()))
}
/// What came of `give`: the words of the turn; it is over; its lines are others than those whose files were made ready.
enum Gave { Body(Value), Over, Again }

/// The chat bot `b` has for the room of turn `t`: the one in his record, or a new one — opened as any chat of his (botthreads.rs `open`), marked `origin: room`,
/// under the name "<room> · <bot>". Whatever breaks off between the session and the record leaves a chat no record names: it is looked for before another one is
/// made (each is a process and a record in every frame of the hub), and one that is found no more goes with `sweep`. `tries` — how often this did not go before.
async fn bring(app: &Arc<App>, b: &Bot, t: &Row, tries: i64) -> Result<String, No> {
    let have = |b: &Bot| b.threads.iter().find(|x| x.room.as_deref() == Some(t.room.as_str())).map(|x| x.session.clone());
    let keep = |chat: &str| {
        // (another chat than the room had knows nothing of it: it is told from the beginning, as a first one)
        let n = app.store.tx(|c| Ok(c.execute("UPDATE room_members SET read = CASE WHEN chat = ?3 THEN read ELSE 0 END, seen_seq = CASE WHEN chat = ?3 THEN seen_seq ELSE 0 END, counted = CASE WHEN chat = ?3 THEN counted ELSE 0 END, unpriced = CASE WHEN chat = ?3 THEN unpriced ELSE 0 END, about_at = CASE WHEN chat = ?3 THEN about_at ELSE 0 END, chat = ?3
            WHERE room = ?1 AND bot = ?2 AND (left_at IS NULL OR chat = ?3) AND NOT EXISTS (SELECT 1 FROM room_gone WHERE workspace = ?4 AND chat = ?3)", params![t.room, t.bot, chat, b.workspace])?)).map_err(|e| No::Again(format!("{e:#}")))?;
        // (while the chat was being opened, which takes seconds, the room was deleted or begun anew, or he was taken out of it: his turn is over with that, and nobody else would look for this chat. The others keep theirs)
        if n == 0 { nobodys(app, &b.workspace, chat); bots::room_chat_lost(app, &t.bot, &t.room); bots::write_soon(app, vec![t.bot.clone()]); wake(app, &b.workspace); return Err(No::Over) }
        app.hub.room_chat(&b.workspace, chat, &t.room);
        Ok(chat.to_string())
    };
    let mutex = app.bots.of(&b.id);
    let one = mutex.lock().await;
    let mut b2 = bots::one(app, &b.id).map_err(|_| No::Over)?;
    // (the room was begun anew this moment, and his record has the former chat still: it is nobody's)
    if let Some(chat) = have(&b2) { if app.store.read(|c| rooms::going(c, &b.workspace)).map_err(|e| No::Again(format!("{e:#}")))?.contains(&chat) { bots::room_chat_lost(app, &b.id, &t.room); b2 = bots::one(app, &b.id).map_err(|_| No::Over)?; } }
    drop(one);
    let unwritten = || No::Held("settings", said!("the bot's settings are not in the workspace yet").into());
    if let Some(chat) = have(&b2) {
        // (in his record and not in the room's: an open cut off between the record and the settings file, which nothing marks as behind — the adapter takes the
        // chat for the bot's only once the file names it)
        if chat_of(app, &t.room, &t.bot).as_deref() == Some(chat.as_str()) { return Ok(chat) }
        if !bots::write_now(app, &b.id).await { return Err(unwritten()) }
        return keep(&chat)
    }
    let Some(room) = app.store.read(|c| rooms::room(c, &t.room)).ok().flatten() else { return Err(No::Over) };
    // (nobody has answered: nothing is refused, and who asks waits as for a workspace that is silent. An error of the core's own may be Incus, busy, or an account that does not fit: they have one
    // number. The workspace has answered a moment ago — `try_one` —, so the third one in a row is a refusal; of the workspace's own words the second one is)
    let away = |crate::ApiError(_, w): crate::ApiError| match flowchat::off(&anyhow::anyhow!(w.clone())) {
        _ if w == bots::STOPPED => No::Held("stopped", w.into()),
        Off::Stopped => No::Held("stopped", bots::STOPPED.into()),
        Off::Spent(w) => No::Held("budget", w),
        Off::Away => No::Held("silent", said!("the workspace does not answer").into()),
        Off::Core(w) => if tries >= 2 { No::Refused(w) } else { No::Again(w) },
        Off::No(w) => if tries >= 1 { No::Refused(w) } else { No::Again(w) },
        Off::Gone | Off::Asleep => No::Again(said!("the workspace did not open the chat").into()),
    };
    bots::lay_home(app, &b2, None).await.map_err(away)?;
    let title = format!("{} · {}", room.name, b2.name);
    let new = match bots::left_session(app, &b2, &title, &t.room).await { Some(s) => s, None => bots::open_session(app, &b2, Some(title), true).await.map_err(away)? };
    let _one = mutex.lock().await;
    let b3 = bots::one(app, &b.id).map_err(|_| No::Over)?;
    let id = t.room.clone();
    let o = bots::open_record(app, &b3, new, move |x| Thread { kind: "room".into(), room: Some(id), ..x }).await.map_err(away)?;
    if o.written.is_err() && chat_there(app, &t.room) { return Err(unwritten()) }
    drop(_one);
    keep(&o.thread.session)
}

/// The words of the turn of record `n`, for chat `chat`: what the bot has not read, what he is asked, the owner's own words and pictures — composed and written
/// into the record in the change in which the turn is given. None — the turn is over.
fn give(app: &App, id: i64, n: i64, b: &Bot, chat: &str, now: i64) -> Result<Gave> {
    let Some(room) = app.store.read(|c| Ok(match rooms::rows(c, "id = ?1", &[&id])?.pop() { Some(t) => rooms::room(c, &t.room)?, None => None }))? else { return Ok(Gave::Over) };
    let all = text::who(app, &room)?;
    let everybody = bots::listed(app).map_err(|crate::ApiError(_, w)| anyhow::anyhow!(w))?;
    // (asked before the change: what reads the hub, the disk or the settings cannot be asked in it)
    let (files, says, tz, works) = (crate::roomfiles::load(app, &room, id, b, chat), crate::roomedit::says(app, b, chat), crate::routines::owner_tz(app), at_work(&app.hub.chats_of(&room.workspace), chat));
    app.store.tx(|c| {
        let Some(t) = rooms::rows(c, "id = ?1", &[&id])?.pop().filter(|t| t.is != Is::Done && t.stop.is_none()) else { return Ok(Gave::Over) };
        let (Some(r), Some(mut q)) = (rooms::room(c, &t.room)?, rooms::requests(c, "id = ?1", &[&t.request])?.pop()) else { return Ok(Gave::Over) };
        let Some(i) = q.q.turns.iter().position(|x| x.id == t.id) else { return Ok(Gave::Over) };
        let m = r.member(&t.bot).cloned().unwrap_or_default();
        let (read, floor) = (m.read, crate::roomedit::floor(c, &r, &m)?);
        let late = t.is == Is::Late;
        // what the rules say of him before he is given this
        let back = !late && q.q.owed(&t.bot).is_some();
        let mut rows: Vec<i64> = q.q.unread(&t.bot).iter().map(|a| a.row).collect();
        let refused: Vec<i64> = q.q.left.iter().filter(|l| l.to == t.bot).map(|l| l.row).collect();
        let came: Vec<i64> = if back { q.q.came(&t.bot) } else { vec![] };
        let held: Vec<(i64, String)> = if late { vec![] } else { q.q.left.iter().filter(|l| l.by == t.bot).map(|l| (l.row, l.to.clone())).collect() };
        q.q.given(i, r.n);
        let g = q.q.turns[i].clone();
        let upto = g.upto.unwrap_or(r.n);
        // (his own answers he has in his chat — unless it is a new one)
        let mine = if read > 0 { t.bot.as_str() } else { "" };
        let mut news = rooms::lines(c, "room = ?1 AND n > ?2 AND n <= ?3 AND NOT (kind = 'answer' AND bot = ?4) ORDER BY n", &[&r.id, &floor.from, &upto, &mine])?;
        news.retain(|l| !(matches!(l.kind.as_str(), "owner" | "job") && g.msgs.contains(&l.n)) && !(late && Some(l.n) == g.row));
        let older = if read == 0 && news.len() > text::FIRST_LINES { let k = news.len() - text::FIRST_LINES; news.drain(..k); k } else { 0 };
        // … and the asks a turn of his was given that brought no answer (cut off, made way): he is given them again. Not one a limit holds, nor one the owner has stopped
        let settled: i64 = c.query_row("SELECT COALESCE(MAX(n), 0) FROM room_feed WHERE room = ?1 AND kind = 'note' AND bot IN ('', ?2) AND json_extract(data, '$.code') = 'stopped'", params![r.id, t.bot], |x| x.get(0))?;
        let settled = settled.max(floor.settled);
        for l in news.iter().filter(|l| l.n > settled && l.kind == "answer" && l.asked.contains(&t.bot) && l.data["late"] != true && !refused.contains(&l.n)) { if !rows.contains(&l.n) { rows.push(l.n); } }
        let line = |k: i64| rooms::line_at(c, &r.id, k);
        // … and those he had read as news while a limit held them (roomrules.rs `go_on`)
        for k in &g.msgs { if !rows.contains(k) && line(*k)?.is_some_and(|l| l.kind == "answer") { rows.push(*k); } }
        rows.retain(|k| *k <= upto);
        rows.sort_unstable();
        let asked = |l: &Line, to: &str| -> Vec<(String, String)> { l.data["asks"].as_array().into_iter().flatten().filter(|a| a["to"] == to).map(|a| (l.bot.clone(), a["text"].as_str().unwrap_or("").to_string())).collect() };
        let (mut asks, mut missing, mut kept, mut words) = (Vec::new(), false, Vec::new(), Vec::new());
        for k in rows { if let Some(l) = line(k)? { asks.extend(asked(&l, &t.bot)); } }
        for k in came { missing |= line(k)?.is_some_and(|l| l.kind == "note"); }
        for (k, to) in held { if let Some(l) = line(k)? { kept.extend(asked(&l, &to).into_iter().map(|(_, w)| (to.clone(), w))); } }
        let mut mine: Vec<Line> = Vec::new();
        for k in &g.msgs { if let Some(l) = line(*k)?.filter(|l| matches!(l.kind.as_str(), "owner" | "job")) { if l.kind == "owner" { words.push(text::Word { text: l.text.clone(), by_clock: l.data["job"].is_object() }); } mine.push(l); } }
        // (what the turn has no room to tell needs no files: of a schedule that brings one every hour a week of them would be copied before he may say a word)
        let k = text::untold(&news, |n| crate::roomfiles::names(c, &r.id, n).map_or(0, |f| f.len()));
        news.drain(..k);
        let older = older + k;
        let Some(files) = files.give(c, &r, &mine, &news)? else { return Ok(Gave::Again) };
        let former = if floor.came == crate::roomedit::Came::Anew { crate::roomfiles::former(c, &r, b)? } else { None };
        let run = crate::roomjobs::of_turn(c, &q, &t, &mine, tz, now)?;
        // (those who are told to change no files are at work on none: everybody but the lead of the same message to all)
        let mut beside: Vec<String> = Vec::new();
        for x in rooms::rows(c, "state != 'done' AND begun = 1 AND stop IS NULL AND waits_since IS NULL AND bot != ?1 AND room IN (SELECT id FROM rooms WHERE workspace = ?2) ORDER BY id", &[&t.bot, &r.workspace])? {
            if g.everyone && x.request == t.request { continue }
            if let Some(b) = everybody.iter().find(|b| b.id == x.bot).filter(|b| !beside.contains(&b.name)) { beside.push(b.name.clone()); }
        }
        let turn = if late { text::Turn::Late } else if g.closing { text::Turn::Closing } else if back { text::Turn::Back } else { text::Turn::Asked };
        let said = text::turn(&Said { about: crate::roomedit::about(&r, &m, says), came: floor.came, cut: floor.cut.as_deref(), former: former.as_deref(), due: &run.due, hush: run.hush, files: &files.laid, parts: text::Parts::now(), room: &r, all: &all, me: &t.bot, turn, pressed: g.pressed, everyone: g.everyone, news: &news, older, asks: &asks, missing, held: &kept, left: q.q.most.saturating_sub(q.q.hands), words: &words, unseen: files.unseen, beside: &beside, waits: b.agent == "codex" });
        let mut content = vec![json!({ "type": "text", "text": said })];
        content.extend(files.pictures);
        // (`at` — when the owner said the newest of these words: what he wrote before "Stop everything" of the bot waits at the adapter until he lifts
        // it)
        let body = json!({ "by": t.caller, "content": content, "at": if t.caller == OWNER { rooms::word_at(c, &t)? } else { now } });
        rooms::save(c, &mut q, now)?;
        let answers: Vec<Value> = asks.iter().map(|(by, w)| json!({ "by": by, "text": crate::botitems::line(w, 200) })).collect();
        c.execute("UPDATE room_turns SET inbox = ?5, chat = ?2, read_was = ?3, given_at = ?4, moved_at = ?4, answers = ?6, waits_since = NULL, waits_for = NULL, waits_until = NULL, hush = ?7, owes = ?8 WHERE id = ?1", params![t.id, chat, read, now, n, json!(answers).to_string(), run.hush, crate::roomjobs::owes(c, &t, chat, &works)?.to_string()])?;
        crate::roomedit::given(c, &r, &t)?;
        c.execute("UPDATE room_members SET read = MAX(read, ?3) WHERE room = ?1 AND bot = ?2", params![t.room, t.bot, upto])?;
        let raw = body.to_string();
        c.execute("UPDATE bot_inbox SET body = ?2, chat = ?3, size = ?4 WHERE n = ?1", params![n, raw, chat, raw.len() as i64])?;
        tracing::info!("rooms: {}: turn {} goes to the bot “{}”", t.room, t.id, b.name);
        Ok(Gave::Body(body))
    })
}

// ---- a turn is over ----

/// The record of a turn moved (botinbox.rs `save`): closed without having gone, it ends its turn — in the pass (`mend`), which finds it after a restart too.
pub fn moved(app: &Arc<App>, e: &Entry, now: i64) { if e.state == "removed" { pass(app, &e.workspace, now); } else { wake(app, &e.workspace); } }
/// The words of a record that did not go, for the owner: who did not answer whom among the platform's own parts, and under which address, says nothing to him.
fn plain(w: &str) -> String { if crate::i18n::WORDS.mentions(w, "core ") || ["agentd", "http://", "incus "].iter().any(|x| w.contains(x)) { t!("The workspace does not answer").into() } else { w.into() } }
/// Turns under way whose record is closed, or is there no more: nothing will come of them. Their reason is the record's.
fn mend(app: &Arc<App>, going: &[Row], records: &HashMap<i64, Entry>, now: i64) -> bool {
    let mut some = false;
    for t in going.iter().filter(|t| t.begun) {
        let Some(n) = t.inbox else { continue };
        let end = match records.get(&n) { None => End::none("unknown", ""), Some(e) if e.state == "removed" && e.why.as_deref() != Some("renumbered") => End::none(e.why.as_deref().unwrap_or("refused"), &plain(e.error.as_deref().unwrap_or(""))), _ => continue };
        end_turn(app, t.id, end, now);
        some = true;
    }
    some
}

/// The adapter's word of number `e.n`, whose turn its chat has (botinbox.rs `look`): it runs — where it began is kept; it has ended — what came of it is read out of the
/// journal and goes into the feed (`over`); the adapter knows the number no more — nobody knows how it ended. What the chat has said before it of itself comes into the feed
/// before it. An answer that cannot be read now is read at the next look; one that does not read for ten minutes is given by the start the adapter keeps of it.
pub async fn word(app: &Arc<App>, e: &Entry, said: Option<&(String, Option<String>, Option<Word>)>, now: i64) {
    let Some(id) = turn_of(e) else { return };
    let began = match said { Some((s, _, Some(t))) if s == "taken" => t.user, _ => None };
    let gone = |w: &Off| *w == Off::Gone;
    if let Some(user) = began { if let Err(w) = began_at(app, e, id, user, now).await { if !gone(&w) && !unread(app, id, &w, now) { return } } }
    let end = match said {
        Some((s, _, Some(t))) if s == "taken" && t.how == botinbox::RUNNING => return,
        Some((s, _, Some(t))) if s == "taken" => match over(app, e, id, t, now).await {
            Ok(Some(end)) => end,
            Ok(None) => { lock(&app.bots.rooms.unread).remove(&id); return }
            // (the chat was deleted there meanwhile)
            Err(w) if gone(&w) => End::none("closed", ""),
            Err(w) if !unread(app, id, &w, now) => return,
            Err(_) => match t.said.as_deref() { Some(s) if matches!(t.how.as_str(), "answered" | "quiet") => End { how: "answered".into(), text: format!("{s}…"), from: t.user, to: t.result, forgot: true, ..Default::default() }, _ => End { from: t.user, to: t.result, ..End::none(if matches!(t.how.as_str(), "answered" | "quiet") { "unknown" } else { &t.how }, t.said.as_deref().unwrap_or("")) } },
        },
        Some((s, why, _)) if s == "dropped" => End::none(why.as_deref().unwrap_or("refused"), ""),
        // (it waits in the queue again: the adapter started anew and gives the turn once more)
        Some((s, ..)) if s == "queued" => return,
        _ => End::none("unknown", ""),
    };
    // (what it cost is counted before anybody else begins: the day limit)
    end_turn(app, id, end, now);
    count(app, &e.workspace, now);
    pass(app, &e.workspace, now);
}
/// The end of turn `id` does not read, for the reason `w`. Whether it is given up: the workspace answers, and has refused it for ten minutes. (Nobody answered: that says nothing of the
/// journal, and it is asked for as long as it takes.)
fn unread(app: &App, id: i64, w: &Off, now: i64) -> bool {
    tracing::info!("rooms: the end of turn {id} was not read: {w:?}");
    let mut all = lock(&app.bots.rooms.unread);
    let since = all.entry(id).or_default();
    if !matches!(w, Off::No(_)) { *since = None; return false }
    now - *since.get_or_insert(now) >= WAIT_MS
}
/// What turn `id` came to once the adapter says that it has ended (`t`), as the journal of its chat tells it (chatword.rs `came`). None — it is not over. What the chat has said before the answer behind no number comes into the feed first.
async fn over(app: &Arc<App>, e: &Entry, id: i64, t: &Word, now: i64) -> Result<Option<End>, Off> {
    let store = |w: anyhow::Error| Off::Core(format!("{w:#}"));
    let no = |how: &str, words: &str, to: Option<i64>| Some(End { from: t.user, to, ..End::none(how, words) });
    let said = t.said.as_deref().unwrap_or("");
    // (one that was stopped, one nobody knows the end of, one that fell before there was a `result`: the adapter's word is all there is)
    let Some(to) = t.result.filter(|_| !matches!(t.how.as_str(), "stopped" | "unknown")) else { return Ok(no(if matches!(t.how.as_str(), "answered" | "quiet") { "unknown" } else { &t.how }, said, t.result)) };
    let Some((row, room)) = app.store.read(|c| Ok(match rooms::rows(c, "id = ?1", &[&id])?.pop() { Some(t) => rooms::room(c, &t.room)?.map(|r| (t, r)), None => None })).map_err(store)? else { return Ok(no("unknown", "", Some(to))) };
    let Some(m) = room.member(&row.bot) else { return Ok(no("unknown", "", Some(to))) };
    let from = t.user.unwrap_or(to).min(to);
    // (■ of the owner is over when nothing of the chat runs; any other stop takes back this turn alone, and what its helpers say later comes late)
    let whole = matches!(row.stop.as_deref(), None | Some(HALT_BOT | HALT_ROOM | HALT_OUT));
    let since = if m.chat.as_deref() == Some(e.chat.as_str()) { m.seen_seq as i64 } else { from - 1 };
    match chatword::came(app, &app.bots.rooms.still, &Asked { ws: &e.workspace, chat: &e.chat, key: &e.chat, which: Which::At { from, to }, since, said, stopped: row.stop.is_some(), whole, open: false }, now).await? {
        Came::NotYet => Ok(None),
        Came::Over { end, before: mut words } => {
            words.sort_by_key(|w| w.to);
            if let Some(seen) = words.last().map(|w| w.to) { tell(app, &room, m, &e.chat, &words, Some(id), seen, app.hub.record_of(&e.workspace, &e.chat).as_ref().is_some_and(roomread::held), false, now)?; }
            Ok(Some(end))
        }
    }
}
/// Turn `id` began with event `user` of its chat's journal: kept once, and whatever its bot said there before it without a number is told now.
async fn began_at(app: &Arc<App>, e: &Entry, id: i64, user: i64, now: i64) -> Result<(), Off> {
    let Ok(Some((t, r))) = app.store.read(|c| Ok(match rooms::rows(c, "id = ?1 AND from_seq IS NULL", &[&id])?.pop() { Some(t) => rooms::room(c, &t.room)?.map(|r| (t, r)), None => None })) else { return Ok(()) };
    if let Some(m) = r.member(&t.bot).filter(|m| m.chat.as_deref() == Some(e.chat.as_str())) { catch_up(app, &r, m, user - 1, Some(id), now).await?; }
    let _ = app.store.tx(|c| Ok(c.execute("UPDATE room_turns SET from_seq = ?2 WHERE id = ?1", params![id, user])?));
    Ok(())
}

/// A week without a word of number `e.n`: nobody knows how its turn ended.
pub fn word_of_none(app: &Arc<App>, e: &Entry, now: i64) { if let Some(id) = turn_of(e) { end_turn(app, id, End::none("unknown", ""), now); pass(app, &e.workspace, now); } }

/// Turn `id` is over: its answer or the note in place of one goes into the feed, and the rules hear of it — in one change, with the record that waits for nothing
/// any more. The second word of the same turn changes nothing.
pub fn end_turn(app: &Arc<App>, id: i64, end: End, now: i64) {
    let Ok(Some((t, room))) = app.store.read(|c| Ok(match rooms::rows(c, "id = ?1", &[&id])?.pop() { Some(t) => rooms::room(c, &t.room)?.map(|r| (t, r)), None => None })) else { return };
    let n = t.inbox.unwrap_or(-1);
    // (the bots' names do not read now: whom he asks would be lost. The end is asked for again)
    let Ok(all) = text::who(app, &room) else { return };
    let why = app.hub.record_of(&room.workspace, t.chat.as_deref().unwrap_or("")).and_then(|r| r["failed"].as_str().map(str::to_string)).unwrap_or_default();
    let told = app.store.tx(|c| {
        c.execute("UPDATE bot_inbox SET ends = 0 WHERE n = ?1", [n])?;
        let Some(t) = rooms::rows(c, "id = ?1", &[&id])?.pop().filter(|t| t.is != Is::Done) else { return Ok(None) };
        let (Some(r), Some(mut q)) = (rooms::room(c, &t.room)?, rooms::requests(c, "id = ?1", &[&t.request])?.pop()) else { return Ok(None) };
        let late = t.is == Is::Late;
        // (stopped with the whole room or with the workspace, or making way: one line has said so already, or nobody needs one)
        let end = match t.stop.as_deref().filter(|_| end.how != "answered") { Some(HALT_ENGINE) => End { from: end.from, to: end.to, ..End::none("engine", &why) }, Some(HALT_BOT) => End { how: "stopped".into(), ..end.clone() }, _ => end.clone() };
        // (what he was cut off from by his leaving comes nowhere; a run the adapter has declined leaves no line of its own; with a file an answer without words is one)
        let (out, declined, files) = (crate::roomedit::left(&t), crate::roomjobs::declined(c, &r, &mut q, &t, &end, now)?, crate::roomfiles::any(c, t.id)?);
        let mut l = line_of(&r, &all, &t, &end, late, files, now);
        let answered = l.kind == "answer" && !out;
        if late && answered { if let (Some(x), Some(o)) = (about(c, &r.id, t.request, t.msgs.first().copied())?, l.data["for"].as_array_mut()) { o.insert(0, x); } }
        let silent = out || declined || !answered && matches!(t.stop.as_deref(), Some(HALT_ROOM | HALT_WAY | HALT_WORKSPACE)) || late && l.data["code"] == "quiet";
        let k = if silent { 0 } else { rooms::add(c, &r.id, &l)? };
        let own = crate::roomfiles::lands(c, &r, &t, k, now)?;
        let i = q.q.turns.iter().position(|x| x.id == t.id).unwrap_or(usize::MAX);
        anyhow::ensure!(i != usize::MAX, "turn {} is not in its request", t.id);
        q.q.ended(i, k, &r.bots(), if out { &[] } else { &l.asked }, l.data["whole"] == true);
        rooms::save(c, &mut q, now)?;
        c.execute("UPDATE room_turns SET from_seq = COALESCE(?2, from_seq), to_seq = ?3, waits_since = NULL, waits_for = NULL, waits_until = NULL, given_at = COALESCE(given_at, ?4) WHERE id = ?1", params![t.id, end.from, end.to, now])?;
        if let Some(to) = end.to { c.execute("UPDATE room_members SET seen_seq = MAX(seen_seq, ?3) WHERE room = ?1 AND bot = ?2", params![r.id, t.bot, to])?; }
        // what a turn without an answer was given, the next one gets again — of one he was cut off from by his leaving, whatever he made of it, once he is back
        let heard = answered || !out && l.data["code"] == "quiet";
        if let (false, Some(was)) = (heard, t.read_was) { c.execute("UPDATE room_members SET read = MIN(read, ?3) WHERE room = ?1 AND bot = ?2", params![r.id, t.bot, was])?; }
        crate::roomedit::ended(c, &r, &t, heard, end.forgot)?;
        // his chat is no more in the workspace (deleted there): the next turn opens a new one, which is told the last lines of the room as a first one is
        if end.how == "closed" { c.execute("UPDATE room_members SET chat = NULL, read = 0, seen_seq = 0, counted = 0, unpriced = 0, stop_at = NULL, about_at = 0 WHERE room = ?1 AND bot = ?2 AND (?3 IS NULL OR chat IS ?3)", params![r.id, t.bot, t.chat])?; }
        // what stood behind it when the owner pressed ■ on this bot is over with it, by the same line — by one of its own when this one has answered after all
        let behind = rooms::rows(c, "room = ?1 AND bot = ?2 AND state != 'done' AND given_at IS NULL AND stop = ?3", &[&r.id, &t.bot, &HALT_BOT])?;
        if !behind.is_empty() {
            let k = if answered { rooms::note(c, &r.id, t.request, &t.bot, "stopped", json!({}), now)? } else { k };
            for x in behind { let Some(mut q) = rooms::requests(c, "id = ?1", &[&x.request])?.pop() else { continue }; if let Some(i) = q.q.turns.iter().position(|y| y.id == x.id) { q.q.halted(i, k); rooms::save(c, &mut q, now)?; } }
        }
        Ok(Some(own.map_or((late && k > 0 && answered, k), |n| (true, n))))
    });
    lock(&app.bots.rooms.unread).remove(&id);
    // (a turn that was over already says nothing of the chat he has now)
    if end.how == "closed" && matches!(told, Ok(Some(_))) { bots::room_chat_lost(app, &t.bot, &room.id); bots::write_soon(app, vec![t.bot.clone()]); }
    if let Some(chat) = &t.chat { lock(&app.bots.rooms.still).remove(chat); rested(app, &room.workspace, &room.id, &t.bot, chat); }
    match told {
        Ok(Some((late, k))) => { if late { tell_late(app, &room, k); } changed(app, &room.id); }
        Ok(None) => {}
        Err(e) => tracing::warn!("rooms: the end of turn {id} was not written: {e:#}"),
    }
}
/// Why an engine fell, in a word the page has a sentence for: the provider of the model does not answer, its limit is used up (the sorting of the workflows: steprun.rs `transient`); anything else is told in the engine's own words.
fn fell(words: &str) -> &'static str { match crate::steprun::transient(words) { Some("limit") => "provider_limit", Some(_) => "provider", None => "error" } }
/// What a late answer of request `request` is to, once the owner has asked something else since: his own words — message `n`, else the first one of that request —, in the form of an ask. None: nothing was asked since, and the
/// question stands right above.
pub(crate) fn about(c: &Connection, room: &str, request: i64, n: Option<i64>) -> Result<Option<Value>> {
    if rooms::newest(c, room)?.is_none_or(|q| q.id <= request) { return Ok(None) }
    let l = rooms::lines(c, "room = ?1 AND request = ?2 AND kind = 'owner' AND text != '' ORDER BY n = ?3 DESC, n LIMIT 1", &[&room, &request, &n])?.pop();
    Ok(l.map(|l| json!({ "by": OWNER, "text": crate::botitems::line(&l.text, 200) })))
}
/// The line that comes of a turn: the answer read (roomtext.rs `parse`), or a note.
fn line_of(r: &Room, all: &[Who], t: &Row, end: &End, late: bool, files: bool, now: i64) -> Line {
    let base = Line { bot: t.bot.clone(), request: t.request, at: now, ..Default::default() };
    let note = |code: &str, why: &str| Line { kind: "note".into(), data: json!({ "code": code, "why": why, "words": end.words }), ..base.clone() };
    // (`removed`: the owner took it out of the queue of its chat by other ways than the room's)
    if matches!(end.how.as_str(), "stopped" | "removed") { return note("stopped", "") }
    if end.how != "answered" { return note("no_answer", if end.how == "error" { fell(&end.words) } else { &end.how }) }
    // (silence only where everybody was asked, and never of the lead)
    // (… or in a run that has let him; and with a file he has not kept silent)
    if text::quiet(&end.text) && !files { return if t.hush || t.everyone && t.bot != r.lead { note("quiet", "") } else { note("no_answer", "empty") } }
    let here: Vec<Who> = all.iter().filter(|w| r.bots().contains(&w.id)).cloned().collect();
    let mut p = if late { text::Parsed { text: end.text.trim().to_string(), asks: vec![] } } else { text::parse(&end.text, &t.bot, &here) };
    // (whom he asked before his helpers reported he has asked: that message is not shown, and the ask would be lost with it)
    if !late { let mut asks: Vec<(String, String)> = end.before.iter().flat_map(|b| text::parse(b, &t.bot, &here).asks).filter(|a| !p.asks.contains(a)).collect(); asks.dedup(); asks.append(&mut p.asks); p.asks = asks; }
    if files && text::quiet(&p.text) { p.text.clear(); }
    if p.text.is_empty() && p.asks.is_empty() && !files { return note("no_answer", "empty") }
    let mut asked: Vec<String> = Vec::new();
    for (to, _) in &p.asks { if !asked.contains(to) { asked.push(to.clone()); } }
    let cut = p.text.chars().count().saturating_sub(rooms::ANSWER_MAX);
    let data = json!({ "asks": p.asks.iter().map(|(to, w)| json!({ "to": to, "text": w })).collect::<Vec<_>>(), "whole": p.whole(), "late": late, "cut": cut, "for": t.answers, "chat": t.chat, "seq": end.from.or(end.to) });
    Line { kind: "answer".into(), asked, text: if cut > 0 { p.text.chars().take(rooms::ANSWER_MAX).collect() } else { p.text }, data, ..base }
}

// ---- stops, a bot that is gone, chats that are gone ----

/// The stops owed in workspace `ws`, side by side. ■ of the owner goes to the chat (`interrupt`: agentd botroom.rs `stop` — the turn that runs, whoever began it, the
/// workers, what waits), again until the chat says that nothing of it runs and his turns that were to stop are over. Every other stop names a number and leaves
/// the rest of the chat alone (`off` of the inbox: botroom.rs `take_back`), again until the adapter says that it is over. ■ goes to who was taken out of the room, too, and what he has said till then is read past (`past`). One whom something he had left
/// running has woken since is stopped with all of that: nobody sees him work, and it would wake him again and again.
pub async fn halts(app: &Arc<App>, ws: &str, now: i64) {
    let of = "room IN (SELECT id FROM rooms WHERE workspace = ?1)";
    let owed: Result<(Vec<(String, String, String, i64, bool)>, Vec<Row>)> = app.store.read(|c| Ok((
        c.prepare(&format!("SELECT room, bot, chat, stop_at, left_at IS NOT NULL AND stop_at > left_at FROM room_members WHERE stop_at IS NOT NULL AND chat IS NOT NULL AND {of}"))?.query_map([ws], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<rusqlite::Result<_>>()?,
        rooms::rows(c, &format!("stop IN ('{HALT_WAY}', '{HALT_WORKSPACE}', '{HALT_ENGINE}') AND given_at IS NOT NULL AND state != 'done' AND {of}"), &[&ws])?)));
    let Ok((chats, numbers)) = owed else { return };
    let due = |key: &str| { let mut s = lock(&app.bots.rooms.sent); s.retain(|_, at| now - *at < 10 * STOP_AGAIN_MS); if s.get(key).is_some_and(|at| now - at < STOP_AGAIN_MS) { return false } s.insert(key.to_string(), now); true };
    let whole = chats.into_iter().filter(|(_, _, chat, ..)| due(chat)).map(|(room, bot, chat, at, again)| async move {
        unhang(app, ws, &chat, now).await;
        match ask(app, reqwest::Method::POST, &format!("/projects/{ws}/sessions/{chat}/interrupt"), Some(&json!({}))).await {
            // (something of it still runs: again at the next beat)
            Ok(v) if v["rest"] == false => { lock(&app.bots.rooms.sent).remove(&chat); }
            // nothing runs there, or there is no such chat: what became of his turn is asked at once. (An answer that broke off on its way, a workspace the core does not know now, a core with an error of its own say nothing of it)
            Ok(Value::Object(_)) | Err(Off::Gone | Off::Asleep) => {
                let Some(spoke) = past(app, ws, &room, &bot, &chat).await else { lock(&app.bots.rooms.sent).remove(&chat); return };
                // (his process goes with what he had left running. The chat stays his, and his next turn starts it anew: brought back meanwhile, he is only stopped)
                if again && spoke && app.store.read(|c| Ok(rooms::room(c, &room)?.is_some_and(|r| r.member(&bot).is_some_and(|m| m.left_at.is_some())))).unwrap_or(false) { let _ = ask(app, reqwest::Method::DELETE, &format!("/projects/{ws}/sessions/{chat}?stop=1"), None).await; }
                lock(&app.bots.rooms.rest).insert(chat.clone(), at); rested(app, ws, &room, &bot, &chat); botinbox::look_now(app, ws);
                // (nothing had run in his chat: the hub is behind with the end of a worker of his. It is not asked of that at every turn of the loop)
                if again && !spoke { lock(&app.bots.rooms.sent).insert(chat.clone(), now); }
            }
            w => tracing::info!("rooms: the chat of bot {bot} was not stopped: {w:?}"),
        }
    });
    let one = numbers.into_iter().filter(|t| due(&format!("rt:{}", t.id))).map(|t| async move {
        let body = json!({ "n": t.inbox, "chat": t.chat, "kind": "room", "by": t.caller, "off": true, "silent": true });
        match ask(app, reqwest::Method::POST, &format!("/projects/{ws}/bots/{}/inbox", t.bot), Some(&body)).await { Ok(_) => botinbox::look_now(app, ws), Err(w) => tracing::info!("rooms: turn {} was not taken off: {w:?}", t.id) }
        if let (Some(HALT_ENGINE), Some(chat)) = (t.stop.as_deref(), t.chat.as_deref()) { unhang(app, ws, chat, now).await; }
    });
    tokio::join!(futures_util::future::join_all(whole), futures_util::future::join_all(one));
}
/// What the chat of a bot who is out of the room, or was when it was said (`Member::unheard`), has said and handed in up to now is read past: it comes into no feed, not once he is back either. Whether a turn was in what was read; None: it does not read now. (Of anybody
/// else nothing is done here.)
async fn past(app: &App, ws: &str, room: &str, bot: &str, chat: &str) -> Option<bool> {
    let his = |c: &Connection| Ok(rooms::room(c, room)?.and_then(|r| r.member(bot).filter(|m| m.chat.as_deref() == Some(chat) && m.unheard()).cloned()));
    let m = match app.store.read(his) { Ok(Some(m)) => m, Ok(None) => return Some(false), Err(_) => return None };
    // (… and what he has handed in: looked at once he is back, it would be a file of the turn he was cut off from)
    if !crate::reports::read_past(app, ws, chat).await { return None }
    lock(&app.bots.rooms.still).remove(chat);
    let rec = app.hub.record_of(ws, chat);
    let last = rec.as_ref().and_then(|r| r["last_seq"].as_i64()).unwrap_or(0);
    let (end, forgot, spoke) = match journal(app, ws, chat, (m.seen_seq as i64).max(last - PAGES * PAGE / 2), None, None, rec.as_ref()).await {
        Ok(j) => (j.end, j.forgot || last - m.seen_seq as i64 > PAGES * PAGE / 2, !j.words.is_empty()),
        Err(Off::Gone | Off::Asleep) => return Some(false),
        // (it does not read at all: as far as the hub has heard of it)
        Err(Off::No(_)) => (last, true, last > m.seen_seq as i64),
        Err(w) => { tracing::info!("rooms: the chat of bot {bot} was not read: {w:?}"); return None }
    };
    app.store.tx(|c| { if his(c)?.is_some() { c.execute("UPDATE room_members SET seen_seq = MAX(seen_seq, ?3) WHERE room = ?1 AND bot = ?2", params![room, bot, end])?; if forgot { crate::roomedit::forgets(c, room, bot)?; } } Ok(()) }).ok().map(|()| spoke)
}
/// The next stop of chat `chat` goes at once, however short a while ago the last one did: he was taken out this moment and is back, and is given nothing before it is carried out (rooms.rs `joins`).
pub(crate) fn stop_again(app: &App, chat: &str) { lock(&app.bots.rooms.sent).remove(chat); }
/// The engine of chat `chat` hangs at its start: there is no turn to interrupt, and nothing else would ever end that — its process is stopped, no more than that, and the bot's next turn starts it anew.
async fn unhang(app: &App, ws: &str, chat: &str, now: i64) {
    if app.hub.record_of(ws, chat).is_some_and(|r| r["status"] == "starting" && now - last_moved(&r, now) >= HANG_MS) {
        let r = ask(app, reqwest::Method::DELETE, &format!("/projects/{ws}/sessions/{chat}?stop=1"), None).await;
        tracing::info!("rooms: the engine of chat {chat} hung at its start, the process is being stopped: {r:?}");
    }
}
/// ■ is carried out once the chat has said, after the press, that nothing of it runs, and no turn of the bot that was to stop is left there: from now on he may be given the next one.
fn rested(app: &App, ws: &str, room: &str, bot: &str, chat: &str) {
    let Some(at) = lock(&app.bots.rooms.rest).get(chat).copied() else { return };
    let done = app.store.tx(|c| Ok(c.execute(&format!("UPDATE room_members SET stop_at = NULL WHERE room = ?1 AND bot = ?2 AND stop_at <= ?3 AND NOT EXISTS (SELECT 1 FROM room_turns t WHERE t.room = ?1 AND t.bot = ?2 AND t.given_at IS NOT NULL AND t.state != 'done' AND t.stop IN ('{HALT_BOT}', '{HALT_ROOM}', '{HALT_OUT}'))"), params![room, bot, at])?)).unwrap_or(0);
    // (the next stop of this chat is another one: it goes at once, however short a while ago this one did)
    if done > 0 { for x in [&app.bots.rooms.rest, &app.bots.rooms.sent] { lock(x).remove(chat); } changed(app, room); wake(app, ws); }
}
/// Bot `b` is deleted (bots.rs `delete`): he leaves his rooms — his lines stay, under the name he had —, the next one leads where he did, nobody waits for him. A room he was taken out of before says nothing of it: his chat there goes, too.
pub fn bot_gone(app: &Arc<App>, b: &Bot, now: i64) {
    let left = app.store.tx(|c| {
        let mut left = Vec::new();
        c.execute("UPDATE room_members SET kept = ?2 WHERE bot = ?1", params![b.id, crate::roomedit::kept(b).to_string()])?;
        for r in rooms::rooms(c, "id IN (SELECT room FROM room_members WHERE bot = ?1 AND (left_at IS NULL OR chat IS NOT NULL))", &[&b.id])? {
            let Some(m) = r.member(&b.id) else { continue };
            if m.left_at.is_none() {
                c.execute("UPDATE room_members SET left_at = ?3 WHERE room = ?1 AND bot = ?2", params![r.id, b.id, now])?;
                if let Some(next) = r.bots().into_iter().find(|x| *x != b.id).filter(|_| r.lead == b.id) { c.execute("UPDATE rooms SET lead = ?2 WHERE id = ?1", params![r.id, next])?; }
                let mut q = rooms::newest(c, &r.id)?.filter(|q| q.q.state != State::Over);
                let n = rooms::note(c, &r.id, q.as_ref().map(|q| q.id).unwrap_or(0), &b.id, "gone", json!({}), now)?;
                if let Some(q) = q.as_mut() { q.q.gone(&b.id, n); rooms::save(c, q, now)?; }
            }
            rooms::no_turns(c, &r.id, Some(&b.id), now)?;
            rooms::lets_go(c, &r, m, now)?;
            left.push(r);
        }
        Ok(left)
    });
    if let Err(e) = &left { tracing::warn!("rooms: the bot “{}” did not leave its rooms: {e:#}", b.name); }
    let left = left.unwrap_or_default();
    for r in &left { let_go(app, r, Some(&b.id)); }
    pass(app, &b.workspace, now);
    // (a room at rest has moved by that too: its line about him, who leads, that nobody is left; one that stood for him alone has no card in "Inbox" any more)
    for r in &left { changed(app, &r.id); }
    if !left.is_empty() { crate::hub::refresh_derived(app.clone()); }
}
/// The chats the bots had in room `r` as it was — of `bot` alone, with one — are nobody's from now on; the store has it so already (rooms.rs `lets_go`): no mark says that they are the room's, no record names them — `bring` would take one for a chat whose
/// opening was cut off, and the old talk with it —, nothing here remembers them. The service may go before this is done: `mark` does it then.
pub(crate) fn let_go(app: &Arc<App>, r: &Room, bot: Option<&str>) {
    let (mem, mut behind) = (&app.bots.rooms, Vec::new());
    for (m, chat) in r.members.iter().filter(|m| bot.is_none_or(|b| b == m.bot)).filter_map(|m| Some((m, m.chat.as_deref()?))) {
        app.hub.room_chat(&r.workspace, chat, "gone");
        for x in [&mem.sent, &mem.rest, &mem.over] { lock(x).remove(chat); }
        lock(&mem.still).remove(chat);
        if bots::one(app, &m.bot).is_ok_and(|b| b.threads.iter().any(|t| t.session == chat)) { bots::room_chat_lost(app, &m.bot, &r.id); behind.push(m.bot.clone()); }
    }
    bots::write_soon(app, behind);
}
/// A room is deleted: everything of it at once, its chats when their workspace runs.
pub fn remove(app: &Arc<App>, room: &str, now: i64) -> Result<bool> {
    let gone = app.store.tx(|c| { let Some(r) = rooms::room(c, room)? else { return Ok(None) }; c.execute("UPDATE bot_inbox SET state = 'removed', why = 'removed', body = 'null', ends = 0, done_at = ?2, updated_at = ?2 WHERE kind = 'room' AND n IN (SELECT inbox FROM room_turns WHERE room = ?1)", params![room, now])?; let files = rooms::remove(c, &r, now)?; Ok(Some((r.workspace, files))) })?;
    let Some((ws, files)) = gone else { return Ok(false) };
    crate::uploads::erase(app, &files);
    let _ = std::fs::remove_dir_all(files_dir(app, room));
    bots::write_soon(app, bots::room_left(app, room));
    lock(&app.bots.rooms.shown).remove(room);
    wake(app, &ws);
    crate::hub::refresh_derived(app.clone());
    changed(app, room);
    Ok(true)
}
/// The chats of rooms and bots that are no more, and of rooms that were begun anew, in running workspace `ws`: each is stopped first, with its workers — nobody would see them go on —, then, in a later pass, deleted, again
/// until the core says there is none (the first `DELETE` of a sleeping chat only wakes it). And a chat of the workspace marked `origin: room` that no room has: the
/// service stopped between the session and the record.
pub async fn sweep(app: &Arc<App>, ws: &str, now: i64) {
    // (a list of the bots that does not read now says of no chat that it is nobody's)
    if let Ok(all) = bots::listed(app) {
        let mut known = app.hub.room_chats(ws);
        known.extend(all.into_iter().filter(|b| b.workspace == ws).flat_map(|b| b.threads).map(|t| t.session));
        for s in app.hub.chats_of(ws) {
            let (id, made) = (s["id"].as_str().unwrap_or(""), s["created_at"].as_i64().unwrap_or(i64::MAX / 1000).saturating_mul(1000));
            // (ten minutes: one being opened this moment is in no record yet, and a bot who comes for his place finds it — `bring`; whoever is first has it)
            if s["origin"] == "room" && crate::ids::plain_id(id) && !known.contains(id) && now - made > 600_000 && app.hub.room_claim(ws, id, "gone") { let _ = app.store.tx(|c| rooms::gone(c, ws, id, now)); }
        }
    }
    let list: Vec<(String, bool)> = app.store.read(|c| Ok(c.prepare("SELECT chat, stopped FROM room_gone WHERE workspace = ?1 AND next_at <= ?2")?.query_map(params![ws, now], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)).unwrap_or_default();
    for (chat, stopped) in list {
        let at = format!("/projects/{ws}/sessions/{chat}");
        // (whoever was asking of it when it went asks no more)
        lock(&app.bots.rooms.still).remove(&chat);
        let said = if stopped { Ok(json!({})) } else { ask(app, reqwest::Method::POST, &format!("{at}/interrupt"), Some(&json!({}))).await };
        let rest = match &said { Ok(v) => v.is_object() && v["rest"] != false, Err(w) => matches!(w, Off::Gone | Off::Asleep) };
        // (what the turn that was cut off has cost, and its workers, the hub hears a moment behind the word that nothing runs: `count` is to read it before the chat is gone. Of one that is not there nothing is to come.
        // Gone in the adapter's words alone: a core that does not know the workspace for a moment has a 404 of its own)
        let gone = (stopped && app.hub.listening(ws) || said == Err(Off::Gone)) && ask(app, reqwest::Method::DELETE, &at, None).await == Err(Off::Gone);
        let _ = app.store.tx(|c| Ok(if gone { c.execute("DELETE FROM room_gone WHERE workspace = ?1 AND chat = ?2", params![ws, chat])? } else { c.execute("UPDATE room_gone SET stopped = ?4, next_at = ?3 WHERE workspace = ?1 AND chat = ?2", params![ws, chat, now + if rest && !stopped { 1_000 } else { 10_000 }, rest])? }));
    }
}

// ---- money ----

/// What the chats of the rooms of `ws` and the workers they started have cost since it was counted last, by the hub's records: to the request the bot was last at work for,
/// and to the day — of who is out of the room as well, and of the chats that are to go: a turn that was cut off costs what it has cost. A bot's chat says both what its engine named and what was estimated where it named nothing (agentd session.rs `Usage`), and how
/// many of its turns have no price at all: as the app itself counts a bot's money (state.svelte.ts `costOf`).
pub fn count(app: &App, ws: &str, now: i64) {
    let records = app.hub.chats_of(ws);
    if records.is_empty() { return }
    let today = day(app, now);
    // (what chat `chat` has cost, and its workers; None — nothing is known of it)
    let cost = |chat: &str| {
        let (mut sum, mut none, mut seen) = (0.0, 0i64, false);
        for s in records.iter().filter(|s| s["id"] == chat || (s.pointer("/bot/kind") == Some(&json!("worker")) && s.pointer("/bot/by") == Some(&json!(chat)))) {
            let x = |k: &str| s.pointer(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite() && *x > 0.0).unwrap_or(0.0);
            sum += x("/usage/cost_usd") + x("/usage/cost_est_usd"); none += s["unpriced_turns"].as_i64().unwrap_or(0).max(0); seen = true;
        }
        seen.then_some((sum, none))
    };
    let moved: Result<Vec<String>> = app.store.tx(|c| {
        let mut moved = Vec::new();
        // (whose: the member of the room, or — None — a chat it has let go)
        let mut all: Vec<(String, Option<String>, String, f64, i64)> = Vec::new();
        for r in rooms::rooms(c, "workspace = ?1", &[&ws])? { for m in r.members { if let Some(chat) = m.chat { all.push((r.id.clone(), Some(m.bot), chat, m.counted, m.unpriced)); } } }
        all.extend(c.prepare("SELECT room, NULL, chat, counted, unpriced FROM room_gone WHERE workspace = ?1 AND room != ''")?.query_map([ws], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<rusqlite::Result<Vec<_>>>()?);
        for (room, bot, chat, counted, was) in all {
            // (a worker's record that went takes its cost with it: the sum begins anew from there, nothing is taken back)
            let Some((sum, none)) = cost(&chat).filter(|(sum, none)| (sum - counted).abs() >= 1e-9 || *none != was) else { continue };
            let (more, unpriced) = ((sum - counted).max(0.0), none > was);
            match &bot { Some(b) => c.execute("UPDATE room_members SET counted = ?3, unpriced = ?4 WHERE room = ?1 AND bot = ?2", params![room, b, sum, none])?, None => c.execute("UPDATE room_gone SET counted = ?3, unpriced = ?4 WHERE workspace = ?1 AND chat = ?2", params![ws, chat, sum, none])? };
            if more <= 0.0 && !unpriced { continue }
            c.execute("UPDATE room_requests SET cost = cost + ?4, unpriced = unpriced OR ?5 WHERE id = (SELECT request FROM room_turns WHERE room = ?1 AND CASE WHEN ?2 IS NULL THEN chat = ?3 ELSE bot = ?2 END AND given_at IS NOT NULL ORDER BY id DESC LIMIT 1)", params![room, bot, chat, more, unpriced])?;
            c.execute("UPDATE rooms SET day_cost = CASE WHEN day = ?2 THEN day_cost ELSE 0 END + ?3, day_unpriced = CASE WHEN day = ?2 THEN day_unpriced ELSE 0 END OR ?4, day_more = CASE WHEN day = ?2 THEN day_more ELSE 0 END, day = ?2 WHERE id = ?1", params![room, today, more, unpriced])?;
            moved.push(room);
        }
        Ok(moved)
    });
    for r in moved.unwrap_or_default() { changed(app, &r); }
}

// ---- answers nobody asked for ----

/// What the chat of member `m` has said of itself, in turns nobody numbered — a worker came back, a wait ended, the adapter went on after a limit and lost the number —, behind what was read
/// and up to event `upto` of its journal: each `result` is a late answer at the end of the feed; nobody is called by it. `before` — the turn that begins right
/// behind `upto`; None — the bot has no turn under way there, and nothing is told if he has been given one meanwhile: `word` comes to it then.
async fn catch_up(app: &Arc<App>, r: &Room, m: &Member, upto: i64, before: Option<i64>, now: i64) -> Result<(), Off> {
    let Some(chat) = m.chat.clone() else { return Ok(()) };
    if m.seen_seq as i64 >= upto { return Ok(()) }
    let rec = app.hub.record_of(&r.workspace, &chat);
    let mut j = journal(app, &r.workspace, &chat, (m.seen_seq as i64).max(upto - PAGES * PAGE / 2), before.map(|_| upto), None, rec.as_ref()).await?;
    if before.is_none() {
        // (he goes on by himself with what his helpers report: one word, when it is whole)
        as_recorded(&mut j, rec.as_ref());
        let wait = if j.soon() { SOON_MS } else if j.words.iter().any(|w| w.helped) { flowchat::CALM_SECS * 1000 } else { 0 };
        if now - hold(&app.bots.rooms.still, &chat, &j, j.works(), now) < wait || j.works() { return Ok(()) }
        lock(&app.bots.rooms.still).remove(&chat);
    }
    let mut said: Vec<usize> = (0..j.words.len()).filter(|i| j.words[*i].to > 0).collect();
    said.sort_by_key(|i| j.words[*i].to);
    // (the message came while he was at work by himself: what is not over yet, and what stands behind it, is read whole with the end of his turn — `over`)
    let open = said.iter().position(|i| j.works_on(*i) || j.soon_on(*i)).filter(|_| before.is_some());
    if let Some(k) = open { said.truncate(k); }
    let said: Vec<roomread::Word> = said.into_iter().map(|i| j.words[i].clone()).collect();
    let seen = if before.is_some() && (open.is_some() || j.running()) { said.last().map_or(0, |w| w.to) } else { j.end.max(if before.is_some() { upto } else { 0 }) };
    tell(app, r, m, &chat, &said, before, seen, rec.as_ref().is_some_and(roomread::held), j.forgot, now)
}
/// The words `said` of chat `chat` of member `m` that no turn of the room has come to the end of its feed; the journal is read up to `seen` with them, in the same
/// change. A turn he had begun by himself that fell with nothing said is told as well, once for a request: what he had promised — "gave the build away, the outcome
/// will come here" — does not come. (`held` — a limit has cut it off: he goes on by himself when that is over.) `forgot` — his engine has compressed the chat
/// meanwhile. Of who is out of the room nothing is told.
#[allow(clippy::too_many_arguments)]
fn tell(app: &Arc<App>, r: &Room, m: &Member, chat: &str, said: &[roomread::Word], before: Option<i64>, seen: i64, held: bool, forgot: bool, now: i64) -> Result<(), Off> {
    let works = at_work(&app.hub.chats_of(&r.workspace), chat);
    let told = app.store.tx(|c| {
        // (it was read while the owner began the room anew: that chat is his place no more)
        let Some(m) = rooms::room(c, &r.id)?.and_then(|r| r.member(&m.bot).filter(|m| m.chat.as_deref() == Some(chat)).cloned()) else { return Ok(None) };
        let turns = rooms::rows(c, "room = ?1 AND bot = ?2 AND given_at IS NOT NULL ORDER BY id", &[&r.id, &m.bot])?;
        if before.is_none() && turns.iter().any(|t| t.is != Is::Done) { return Ok(None) }
        if forgot { crate::roomedit::forgets(c, &r.id, &m.bot)?; }
        // (the ends of his turns in this very chat: a former one of his has had the same numbers)
        let known: HashSet<i64> = turns.iter().filter(|t| t.chat.as_deref() == Some(chat)).filter_map(|t| t.to_seq).collect();
        let request = match crate::roomjobs::whose(c, &turns.iter().filter(|t| before.is_none_or(|b| t.id < b)).collect::<Vec<_>>(), &works)? { Some(t) => t.request, None => rooms::newest(c, &r.id)?.map(|q| q.id).unwrap_or(0) };
        let mut out = Vec::new();
        // (a quiet one, one that fell or was stopped with nothing said before that says nothing here; nor does what he wrote down for himself)
        let about = about(c, &r.id, request, None)?;
        for w in said.iter().filter(|w| !w.aside && !known.contains(&w.to) && !m.unheard()) {
            let t = w.text();
            let had = |kind: &str| -> Result<i64> { Ok(c.query_row("SELECT COUNT(*) FROM room_feed WHERE request = ?1 AND bot = ?2 AND kind = ?3 AND json_extract(data, '$.late') = 1 AND json_extract(data, '$.report') IS NOT 1", params![request, m.bot, kind], |x| x.get(0))?) };
            if t.trim().is_empty() || text::quiet(t) {
                if let (Some(Bad::Error(e)), false) = (&w.bad, held) { let words = End::none("error", e).words; if had("note")? == 0 { out.push(rooms::note(c, &r.id, request, &m.bot, "no_answer", json!({ "why": fell(&words), "words": words, "late": true }), now)?); } }
                continue
            }
            let had = had("answer")?;
            let cut = t.chars().count().saturating_sub(rooms::ANSWER_MAX);
            if had >= LATE_MAX { c.execute("UPDATE room_feed SET data = json_set(data, '$.more', COALESCE(json_extract(data, '$.more'), 0) + 1) WHERE room = ?1 AND n = (SELECT MAX(n) FROM room_feed WHERE request = ?2 AND bot = ?3 AND kind = 'answer' AND json_extract(data, '$.late') = 1 AND json_extract(data, '$.report') IS NOT 1)", params![r.id, request, m.bot])?; out.push(0); continue }
            out.push(rooms::add(c, &r.id, &Line { kind: "answer".into(), bot: m.bot.clone(), request, text: t.trim().chars().take(rooms::ANSWER_MAX).collect(), data: json!({ "asks": [], "whole": false, "late": true, "cut": cut, "for": about.iter().collect::<Vec<_>>(), "chat": chat, "seq": w.to }), at: now, ..Default::default() })?);
        }
        c.execute("UPDATE room_members SET seen_seq = MAX(seen_seq, ?3) WHERE room = ?1 AND bot = ?2", params![r.id, m.bot, seen])?;
        Ok(Some(out))
    }).map_err(|e| Off::Core(format!("{e:#}")))?;
    let told = told.unwrap_or_default();
    for n in &told { if *n > 0 { tell_late(app, r, *n); } }
    if !told.is_empty() { changed(app, &r.id); }
    Ok(())
}
/// … of every bot of the rooms of `ws` who has no turn under way there: a chat whose journal has moved. (Of one who is out it is read past.)
pub async fn late(app: &Arc<App>, ws: &str, now: i64) {
    let Ok(all) = app.store.read(|c| rooms::rooms(c, "workspace = ?1", &[&ws])) else { return };
    for r in all { for m in r.members.iter() {
        let Some(s) = m.chat.as_deref().and_then(|chat| app.hub.record_of(ws, chat)) else { continue };
        let last = s["last_seq"].as_i64().unwrap_or(0);
        // (at rest: the turn that runs is read when it has ended, one whose helpers are at work when they have reported)
        if last <= m.seen_seq as i64 || !matches!(s["status"].as_str(), Some("idle" | "exited" | "error")) || roomread::busy(&s) { continue }
        let going = app.store.read(|c| rooms::rows(c, "room = ?1 AND bot = ?2 AND given_at IS NOT NULL AND state != 'done'", &[&r.id, &m.bot])).map(|v| !v.is_empty()).unwrap_or(true);
        if going { continue }
        // (one who is out is waited for in nothing: a turn he had begun by himself that went with the adapter is told to be over by nobody before his next one)
        if m.unheard() { past(app, ws, &r.id, &m.bot, m.chat.as_deref().unwrap_or("")).await; continue }
        if let Err(w) = catch_up(app, &r, m, last, None, now).await { tracing::info!("rooms: the chat of bot {} was not read: {w:?}", m.bot); }
    } }
}

// ---- what the owner and the apps are told ----

pub(crate) fn changed(app: &App, room: &str) { let n = app.store.read(|c| Ok(rooms::room(c, room)?.map(|r| r.n))).ok().flatten(); crate::readmarks::room(app, room); app.hub.room_changed(room, n); }
/// The work beside the turns of the rooms of `ws` has moved, or how the workspace stands: the apps read them again.
fn show(app: &App, ws: &str) {
    let Ok(all) = app.store.read(|c| rooms::rooms(c, "workspace = ?1", &[&ws])) else { return };
    let (records, status) = (app.hub.chats_of(ws), app.hub.status_of(ws));
    let (off, lost) = (status.as_deref().is_some_and(crate::botwake::off), app.hub.loaded() && status.is_none());
    for r in all { let now = (off, lost, beside(&r, &records)); if lock(&app.bots.rooms.shown).insert(r.id.clone(), now.clone()).unwrap_or_default() != now { changed(app, &r.id); } }
}
/// The request ended, or can only wait: one notification of each. Kept as told before it goes: two passes side by side say it once.
fn told(app: &Arc<App>, t: &Tell) {
    let Ok(Some(q)) = app.store.read(|c| Ok(rooms::requests(c, "id = ?1", &[&t.request])?.pop())) else { return };
    let step = if q.q.state == State::Open { 1 } else { 2 };
    if !app.store.tx(|c| Ok(c.execute("UPDATE room_requests SET told = ?2 WHERE id = ?1 AND told < ?2", params![q.id, step])? > 0)).unwrap_or(false) { return }
    // the last answer of this very request — none: the last word in place of one
    let last = |kind: &str| app.store.read(|c| rooms::lines(c, "request = ?1 AND kind = ?2 AND json_extract(data, '$.late') IS NOT 1 ORDER BY n DESC LIMIT 1", &[&q.id, &kind])).ok().and_then(|mut l| l.pop());
    let what = match q.q.state { State::Limit => match q.q.why { rules::DAY => "day", rules::LAST => "last", _ => "limit" }, State::Stopped => "stopped", State::Open => "waits", State::Over => "over" };
    // (what it can only wait for: whose turn, and whether the owner has to write to that bot)
    let waits = if q.q.state != State::Open { None } else { app.store.read(|c| rooms::rows(c, "request = ?1 AND begun = 1 AND state IN ('line', 'sent') AND waits_for IS NOT NULL ORDER BY waits_for IN ('pause', 'budget', 'stood') DESC, id LIMIT 1", &[&q.id])).ok().and_then(|mut l| l.pop()) };
    let (what, line) = match &waits {
        Some(t) if t.waits_for.as_deref().is_some_and(|w| FOR_HIM.contains(&w)) => ("you", Some(Line { kind: "note".into(), bot: t.bot.clone(), ..Default::default() })),
        Some(t) => (what, Some(Line { kind: "note".into(), bot: t.bot.clone(), data: json!({ "until": t.waits_until.filter(|_| t.waits_for.as_deref() == Some("limit")) }), ..Default::default() })),
        None => (what, last("answer").or_else(|| last("note"))),
    };
    // (a schedule that fails again and again says so once a day)
    if crate::roomjobs::loud(app, &q, line.as_ref().is_some_and(|l| l.kind == "answer"), now_ms()) { crate::push::room(app, &t.room, what, line.as_ref(), &q.q.left); }
    // ("Inbox" have a card of a room that stands: counted again)
    if matches!(q.q.state, State::Limit | State::Stopped) { crate::hub::refresh_derived(app.clone()); }
}
pub(crate) fn tell_late(app: &Arc<App>, r: &Room, n: i64) { let l = app.store.read(|c| rooms::lines(c, "room = ?1 AND n = ?2", &[&r.id, &n])).ok().and_then(|mut l| l.pop()); if !l.as_ref().is_some_and(|l| crate::roomjobs::for_nobody(app, l.request)) { crate::push::room(app, r, "late", l.as_ref(), &[]); } }

pub fn files_dir(app: &App, room: &str) -> std::path::PathBuf { app.data.join("room-files").join(room) }

// ---- the background ----

/// The workspaces with something of the rooms to do: a request open or not told, a turn going, a stop not carried out, a chat to delete.
fn busy(app: &App) -> Vec<String> {
    app.store.read(|c| Ok(c.prepare("SELECT workspace FROM rooms WHERE id IN (SELECT room FROM room_requests WHERE state = 'open' OR told < 2 UNION SELECT room FROM room_turns WHERE state != 'done' UNION SELECT room FROM room_members WHERE stop_at IS NOT NULL) UNION SELECT workspace FROM room_gone UNION SELECT workspace FROM room_litter")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?)).unwrap_or_default()
}
/// Everything the rooms of `ws` need at `now`, once.
pub async fn turn(app: &Arc<App>, ws: &str, now: i64) {
    set_back(app, now);
    count(app, ws, now);
    pass(app, ws, now);
    show(app, ws);
    if !app.hub.running().contains(ws) { return }
    // (an agent who went on by himself behind the end of his turn is at rest now: the adapter is asked of the number at once, not at its next beat)
    let waits: Vec<String> = lock(&app.bots.rooms.still).keys().cloned().collect();
    if waits.iter().any(|c| app.hub.record_of(ws, c).is_some_and(|r| !roomread::busy(&r) && !roomread::held(&r))) { botinbox::look_now(app, ws); }
    halts(app, ws, now).await;
    late(app, ws, now).await;
    sweep(app, ws, now).await;
    crate::roomfiles::litter(app, ws, now).await;
}
/// The clock was set back: what is remembered of a later moment would hold an answer, a stop, the ten minutes of a round, a turn on its way, a chat that is to go until the clock has caught up. (While the service was down, perhaps:
/// what the store has is looked at once at the start.)
fn set_back(app: &App, now: i64) {
    let r = &app.bots.rooms;
    let was = r.clock.swap(now, std::sync::atomic::Ordering::Relaxed);
    if was != 0 && was <= now + 60_000 { return }
    if was != 0 { tracing::warn!("rooms: the clock was turned back"); }
    for m in [&r.away, &r.heard, &r.sent] { lock(m).clear(); }
    lock(&r.still).clear();
    lock(&r.unread).clear();
    let moved = app.store.tx(|c| {
        c.execute("UPDATE room_turns SET given_at = MIN(given_at, ?1), moved_at = MIN(moved_at, ?1), waits_since = MIN(waits_since, ?1) WHERE state != 'done'", [now])?;
        c.execute("UPDATE bot_inbox SET next_at = MIN(next_at, ?1) WHERE kind = 'room' AND state = 'waiting'", [now])?;
        c.execute("UPDATE room_gone SET next_at = MIN(next_at, ?1)", [now])?;
        Ok(c.prepare("SELECT DISTINCT room FROM room_turns WHERE state != 'done'")?.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)
    });
    for r in moved.unwrap_or_default() { changed(app, &r); }
    botinbox::look_anew(app);
}
/// How many chats are looked at again as soon as they are at rest (tests).
#[cfg(test)]
pub(crate) fn held(app: &App) -> usize { lock(&app.bots.rooms.still).len() }
/// The workspaces the loop was asked to look at (tests).
#[cfg(test)]
pub(crate) fn woken(app: &App) -> Vec<String> { std::mem::take(&mut *lock(&app.bots.rooms.moved)).into_iter().collect() }
/// The workspaces of `list` looked at, side by side: one that takes requests and answers none holds nobody else's rooms. One whose work is under way still is left be, and looked at once more behind that.
pub(crate) fn beat(app: &Arc<App>, list: Vec<String>) {
    for ws in list {
        if let Some(again) = lock(&app.bots.rooms.under_way).get_mut(&ws) { *again = true; continue }
        lock(&app.bots.rooms.under_way).insert(ws.clone(), false);
        let one = UnderWay(app.clone(), ws);
        tokio::spawn(async move { let _ = tokio::time::timeout(Duration::from_secs(60), turn(&one.0, &one.1, now_ms())).await; drop(one); });
    }
}
struct UnderWay(Arc<App>, String);
impl Drop for UnderWay { fn drop(&mut self) { let again = lock(&self.0.bots.rooms.under_way).remove(&self.1); if again == Some(true) { wake(&self.0, &self.1); } } }
pub(crate) fn wake(app: &App, ws: &str) { lock(&app.bots.rooms.moved).insert(ws.to_string()); app.bots.rooms.wake.notify_one(); }
/// A chat of a room of `ws` has moved, or a worker of one (hub.rs `take_in`): their state is looked at now.
pub fn frame(app: &App, ws: &str) { wake(app, ws) }
pub fn start(app: Arc<App>) {
    tokio::spawn(async move {
        let (mut n, mut tick) = (0u32, tokio::time::interval(TICK));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            // (at a frame the workspace it is of, and that alone: a bot at work brings some every second. At a beat every one where something goes on, whoever brings frames meanwhile)
            let list = tokio::select! {
                _ = tick.tick() => {
                    let mut list = busy(&app);
                    // (a late answer comes to a room with nothing going: every room's workspace at the start, and every half a minute. And one where some process has made a chat that calls itself a room's: it stands in no list of the owner's, works and
                    // costs, and `sweep` alone finds it)
                    if n % 15 == 0 { for w in app.hub.room_workspaces().into_iter().chain(app.hub.room_strays()) { if !list.contains(&w) { list.push(w); } } }
                    n = n.wrapping_add(1);
                    list
                }
                _ = app.bots.rooms.wake.notified() => std::mem::take(&mut *lock(&app.bots.rooms.moved)).into_iter().collect(),
            };
            beat(&app, list);
        }
    });
}
