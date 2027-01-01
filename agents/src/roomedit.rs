//! The owner changes a room: a bot comes and goes, another name, instructions for all, the talk begun anew — and what of it the bots read.
//!
//! **One press is one change of the store**: all of it is judged first, then written, with the line of the feed that says so; what goes over the wire comes after it and can be done twice (roomrun.rs).
//!
//! * Who is **taken out** is not forgotten: his chat in the room stays his, with all it knows, and ■ goes to it. The turn he had is over for the others at once and for him when his chat says so; what he makes of it, or says later — a command he had left
//!   running wakes him —, comes into no feed. Brought back he reads on where he was, and what he was cut off from once more.
//! * The talk **begun anew** takes every chat the bots have had there away: they are to be deleted, what they cost till then is the room's still. The feed stays, and nobody is given a line of it from before.
//! * The owner's **instructions** stand behind the fence, where his own words stand. A chat on Claude Code has them once: its journal says when it has forgotten them. No other engine says so, and has them with every turn.
use crate::bots::Bot;
use crate::roomapi::{bad, body_of, open, wrong, Body, PAGE, R};
use crate::roomrules::{self as rules, State as Request, Turn};
use crate::roomrun::{self, Wrong};
use crate::rooms::{self, Member, Room, Row, HALT_OUT, LOST, OFF};
use crate::App;
use anyhow::Result;
use axum::extract::{Path, State};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::sync::Arc;

pub const READY: bool = true;
/// The owner's instructions for the bots of a room, in characters.
pub const ABOUT_MAX: usize = 2_000;

// ---- what the work of the rooms asks ----

/// How a bot comes to what was said here, at this turn: as ever; as a newcomer; as one who was away; behind "Start over".
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Came { No, New, Back, Anew }
/// He is given the lines behind `from`; an ask at or before line `settled` is not his to do (again). `cut` — his last turn in the chat he has was broken off by his leaving, and he has read there that what he handed in is in the room: how the reports of it
/// begin that are, for they had a line of their own at once.
pub struct Floor { pub from: i64, pub settled: i64, pub came: Came, pub cut: Option<Vec<String>> }
pub fn floor(c: &Connection, r: &Room, m: &Member) -> Result<Floor> {
    // (one who has read nothing in the chat he has now: it is his first turn here, or the first one since the room was begun anew, or his chat was deleted in the workspace. `since` — the line he came with, behind what he has read: he was out)
    let came = match (m.read, m.since) { (0, s) if s > r.anew => Came::New, (0, _) if r.anew > 0 => Came::Anew, (read, s) if read > 0 && s > read => Came::Back, _ => Came::No };
    // (what he was asked before he came is not his, nor is what he has answered already: a chat that was opened anew is given the last lines once more, and would do it all again)
    let from = m.read.max(r.anew);
    let answered: i64 = c.query_row(ANSWERED, params![r.id, m.bot, from], |x| x.get(0))?;
    // (once by itself: the turn he is told so with is the last one from then on)
    let last = if m.chat.is_some() { rooms::rows(c, "room = ?1 AND bot = ?2 AND given_at IS NOT NULL AND chat = ?3 ORDER BY id DESC LIMIT 1", &[&r.id, &m.bot, &m.chat])?.pop() } else { None };
    let cut = match last.filter(left) {
        Some(t) => Some(c.prepare_cached("SELECT text FROM room_feed WHERE request = ?1 AND bot = ?2 AND n > ?3 AND rid LIKE 'report:%' ORDER BY n")?.query_map(params![t.request, m.bot, t.upto], |x| x.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?),
        None => None,
    };
    Ok(Floor { from, settled: m.since.max(answered), came, cut })
}
/// How far bot ?2 of room ?1 has answered, by his turns that were given something behind line ?3; 0 — none of them has. An answer that came late is no line of its turn: that one is told by its place in the journal. Every turn that is given asks this with the
/// store held, and a room lives for years: his answers behind the line are read once, and no turn is held against each of them.
pub(crate) const ANSWERED: &str = "WITH his AS MATERIALIZED (SELECT n, json_extract(data, '$.chat') AS chat, json_extract(data, '$.seq') AS seq FROM room_feed WHERE room = ?1 AND n > ?3 AND kind = 'answer' AND bot = ?2)
    SELECT COALESCE(MAX(t.upto), 0) FROM room_turns t WHERE t.room = ?1 AND t.bot = ?2 AND t.upto > ?3
      AND (t.line IN (SELECT n FROM his) OR (t.chat, t.from_seq) IN (SELECT chat, seq FROM his) OR (t.chat, t.to_seq) IN (SELECT chat, seq FROM his))";
/// Whether the engine of chat `chat` says when it has forgotten what it was told: Claude Code alone does, in the journal (roomread.rs `forgot`). The bot's engine and that of the chat are both asked: a chat goes over to another one with this very turn. (Asked before the change: it looks at the hub.)
pub fn says(app: &App, b: &Bot, chat: &str) -> bool { b.agent == "claude" && app.hub.record_of(&b.workspace, chat).is_none_or(|r| r["agent"].as_str().is_none_or(|a| a == "claude")) }
/// The instructions this turn is to have; `Some("")` — the earlier ones hold no more, and he is told so once.
pub fn about<'a>(r: &'a Room, m: &Member, says: bool) -> Option<&'a str> { if r.about.is_empty() { (m.about_at != 0).then_some("") } else { (!says || m.about_at != r.about_at).then_some(&r.about) } }
/// Turn `t` is given, with `about`. (That they hold no more he has heard once his turn has come to its end: `ended`.)
pub fn given(c: &Connection, r: &Room, t: &Row) -> Result<()> {
    let at = if !r.about.is_empty() { r.about_at } else if r.member(&t.bot).is_some_and(|m| m.about_at != 0) { OFF } else { 0 };
    c.execute("UPDATE room_members SET about_at = ?3 WHERE room = ?1 AND bot = ?2", params![r.id, t.bot, at])?;
    Ok(())
}
/// Its bot was taken out of the room while it ran: nothing of it comes into the feed.
pub fn left(t: &Row) -> bool { t.stop.as_deref() == Some(HALT_OUT) }
/// Turn `t` has ended; `heard` — he has come to its end, with an answer or with nothing to add; `forgot` — its engine has compressed the chat meanwhile.
pub fn ended(c: &Connection, r: &Room, t: &Row, heard: bool, forgot: bool) -> Result<()> {
    if !heard || forgot { return forgets(c, &r.id, &t.bot) }
    c.execute("UPDATE room_members SET about_at = 0 WHERE room = ?1 AND bot = ?2 AND about_at = ?3", params![r.id, t.bot, OFF])?;
    Ok(())
}
/// What the owner has told all of them bot `bot` may have no more: he is told with his next turn. One who had nothing has nothing to forget.
pub fn forgets(c: &Connection, room: &str, bot: &str) -> Result<()> { c.execute("UPDATE room_members SET about_at = ?3 WHERE room = ?1 AND bot = ?2 AND about_at != 0", params![room, bot, LOST])?; Ok(()) }
/// Name, handle and face of a bot who leaves: by them he is shown when his record is gone.
pub fn kept(b: &Bot) -> Value { json!({ "name": b.name, "slug": b.slug, "avatar": b.avatar }) }

// ---- the words for the bots ----

/// `rule(&Said) -> String` behind "Also here: …"; `others(&Said) -> bool` — there is a colleague to ask; `head(Came, news, older) -> String`; `cut(&Said) ->
/// String` behind the news; `note(code) -> Option<&str>` of a note among them; `standing(&Said) -> String` behind the fence. They say something new once `Said` has
/// it: `parts.edit` (`READY`), `came`, `cut`, `about`, a note `joined` or `out`.
pub use crate::roomtext::edit::{cut, head, note, others, rule, standing};

// ---- what the owner sees of it elsewhere ----

/// The bot's place in a room as the owner knows it now — "<room> · <bot>" —, by the record of its chat, which keeps the title it was opened under. None — `s` is no such chat, or the room is no more.
pub fn title(app: &App, s: &Value) -> Option<String> {
    let id = s.get("room")?.as_str()?;
    let r = app.store.read(|c| rooms::room(c, id)).ok()??;
    Some(match crate::bots::one(app, s.pointer("/bot/id").and_then(|b| b.as_str()).unwrap_or("")) { Ok(b) => format!("{} · {}", r.name, b.name), Err(_) => r.name })
}
/// The source `rooms` of "What the bot reads" (bots.rs `context`): the instructions of every room bot `bot` is in, as he is given them. None — nowhere are
/// any.
pub fn source(app: &App, bot: &str) -> Option<Value> {
    let told = app.store.read(|c| rooms::rooms(c, "about != '' AND id IN (SELECT room FROM room_members WHERE bot = ?1 AND left_at IS NULL) ORDER BY created_at, id", &[&bot])).ok().filter(|t| !t.is_empty())?;
    Some(json!({ "key": "rooms", "writer": "you", "read": "turn", "file": null, "text": null, "chars": told.iter().map(|r| r.about.chars().count()).sum::<usize>(), "limit": null, "editable": false, "enabled": true, "share_pct": null, "in_force": { "state": "n/a" },
        "items": told.iter().map(|r| json!({ "room": r.id, "name": r.name, "text": r.about })).collect::<Vec<_>>() }))
}

// ---- the owner's hand ----

/// What one press changes of a room; what is None stays as it is. `about` — the text, and the version of the one it was written over.
#[derive(Debug, Clone, Default)]
pub struct Change { pub name: Option<String>, pub about: Option<(String, i64)>, pub add: Option<String>, pub out: Option<String>, pub lead: Option<String>, pub everyone: Option<bool>, pub day_usd: Option<f64> }

/// The room is changed, in all of it or in nothing: who goes is judged first, then who comes, then who leads those who are there then. A bot who is there already is no newcomer, one who is not does not go, the same text is no change: nothing is written of
/// that. `all` — the bots there are.
pub fn change(app: &Arc<App>, room: &str, x: &Change, all: &[Bot], now: i64) -> Result<(), Wrong> {
    let done = app.store.tx(|c| {
        let Some(r) = rooms::room(c, room)? else { return Ok(Err(Wrong::Gone)) };
        let mut here = r.bots();
        let out = x.out.as_ref().filter(|b| here.contains(b)).and_then(|id| all.iter().find(|b| b.id == *id));
        if let Some(b) = out { if here.len() == 1 { return Ok(Err(Wrong::Last)) } here.retain(|h| *h != b.id); }
        let add = match x.add.as_ref().filter(|b| !here.contains(b)) {
            None => None,
            Some(id) => { let Some(b) = all.iter().find(|b| b.id == *id && b.workspace == r.workspace) else { return Ok(Err(Wrong::NoBot)) }; if here.len() >= rooms::BOTS_MAX { return Ok(Err(Wrong::Full)) } Some(b) }
        };
        // (the next one in the order leads where the lead has gone; where nobody leads, he who comes)
        let next = here.first().cloned();
        here.extend(add.map(|b| b.id.clone()));
        let lead = match &x.lead { Some(l) if !here.contains(l) => return Ok(Err(Wrong::NoLead)), Some(l) => l.clone(), None if here.contains(&r.lead) => r.lead.clone(), None => next.or(add.map(|b| b.id.clone())).unwrap_or_else(|| r.lead.clone()) };
        // (his own text once more, whose answer was lost on its way, is written over nobody's)
        let about = match &x.about { Some((t, at)) if *t != r.about => if *at == r.about_at { Some(t) } else { return Ok(Err(Wrong::About(r.about.clone(), r.about_at))) }, _ => None };
        let (name, everyone, day) = (x.name.as_ref().unwrap_or(&r.name), x.everyone.unwrap_or(r.everyone), x.day_usd.unwrap_or(r.day_usd));
        if out.is_none() && add.is_none() && about.is_none() && (name, &lead, everyone, day) == (&r.name, &r.lead, r.everyone, r.day_usd) { return Ok(Ok(None)) }
        c.execute("UPDATE rooms SET name = ?2, lead = ?3, everyone = ?4, day_usd = ?5, updated_at = ?6 WHERE id = ?1", params![r.id, name, lead, everyone, day, now])?;
        let off = match out { Some(b) => goes(c, &r, b, (r.lead == b.id).then(|| all.iter().find(|x| x.id == lead)).flatten(), now)?, None => vec![] };
        if let Some(b) = add { let n = rooms::note(c, &r.id, 0, &b.id, "joined", json!({ "words": t!("{} is in the room now", b.name) }), now)?; rooms::joins(c, &r, &b.id, n, now)?; }
        if let Some(t) = about { tells(c, &r, t, now)?; }
        let his = add.and_then(|b| r.member(&b.id)).and_then(|m| m.chat.clone());
        Ok(Ok(Some((r.workspace, off, out.is_some() || add.is_some(), his))))
    }).map_err(|e| { tracing::warn!("rooms: the change was not written: {e:#}"); Wrong::Store })??;
    let Some((ws, off, bots, his)) = done else { return Ok(()) };
    for n in off { crate::botinbox::room_off(app, n); }
    if let Some(chat) = his { roomrun::stop_again(app, &chat); }
    roomrun::changed(app, room);
    // (a card of a room that stood for him alone goes, others go on without him, ■ is on its way)
    if bots { crate::hub::refresh_derived(app.clone()); roomrun::pass(app, &ws, now); roomrun::wake(app, &ws); }
    // (deleted on another device in the very moment he came: his record is gone, and his leaving had found him in no room yet)
    if let Some(b) = x.add.as_ref().and_then(|id| all.iter().find(|b| b.id == *id)) { if crate::bots::listed(app).is_ok_and(|l| !l.iter().any(|y| y.id == b.id)) { roomrun::bot_gone(app, b, now); } }
    Ok(())
}
/// Bot `b` goes out of room `r`, within the change; `next` — who leads now, when he led. The records of the inbox that go no more: what he was not given is over at once; what he was, when his chat has carried out the ■ that goes to it.
fn goes(c: &Connection, r: &Room, b: &Bot, next: Option<&Bot>, now: i64) -> Result<Vec<i64>> {
    let going = rooms::rows(c, "room = ?1 AND bot = ?2 AND state != 'done' ORDER BY id", &[&r.id, &b.id])?;
    let has = |t: &Turn| going.iter().any(|g| g.id == t.id && g.given_at.is_some());
    let (n, mut moved) = (r.n + 1, 0);
    if let Some(mut q) = rooms::newest(c, &r.id)?.filter(|q| q.q.state != Request::Over) {
        let was = q.q.clone();
        q.q.taken_out(&b.id, n, has);
        if q.q != was {
            // (one the owner has stopped, or the talk he has begun anew since, goes nowhere any more: the line is not of it, or its sum would come down under that)
            if was.why != rules::BY_OWNER { moved = q.id; }
            // (he alone was asked: it is over, and the owner, who has done it with his own hand, is told of nothing)
            let mut end = q.q.clone();
            end.close(&r.bots().into_iter().filter(|x| *x != b.id).collect::<Vec<_>>());
            if end.state == Request::Over { (q.q, q.told) = (end, 2); }
            rooms::save(c, &mut q, now)?;
        }
    }
    let mut said = json!({ "words": match next { Some(l) => t!("{} is no longer in the room. {} leads", b.name, l.name), None => t!("{} is no longer in the room", b.name) } });
    if let Some(l) = next { said["lead"] = json!(l.id); }
    let at = rooms::note(c, &r.id, moved, &b.id, "out", said, now)?;
    anyhow::ensure!(at == n, "line {at}, not {n}");
    c.execute("UPDATE room_members SET left_at = ?3, kept = ?4, stop_at = CASE WHEN chat IS NOT NULL THEN ?3 END WHERE room = ?1 AND bot = ?2", params![r.id, b.id, now, kept(b).to_string()])?;
    let mut off = Vec::new();
    for t in going {
        if t.given_at.is_some() { c.execute("UPDATE room_turns SET stop = ?2, moved_at = ?3 WHERE id = ?1", params![t.id, HALT_OUT, now])?; continue }
        c.execute("UPDATE room_turns SET state = 'done', done_at = COALESCE(done_at, ?2) WHERE id = ?1", params![t.id, now])?;
        off.extend(t.inbox);
    }
    Ok(off)
}
/// The instructions of room `r` are `t` now; the version is larger than any before. The line that says so stands once, however often he saves them with nothing said between.
fn tells(c: &Connection, r: &Room, t: &str, now: i64) -> Result<()> {
    c.execute("UPDATE rooms SET about = ?2, about_at = MAX(?3, about_at + 1) WHERE id = ?1", params![r.id, t, now])?;
    let (off, last) = (t.is_empty(), rooms::lines(c, "room = ?1 ORDER BY n DESC LIMIT 1", &[&r.id])?.pop());
    if last.is_some_and(|l| l.kind == "note" && l.data["code"] == "about" && (l.data["off"] == true) == off) { return Ok(()) }
    rooms::note(c, &r.id, 0, "", "about", if off { json!({ "words": t!("The instructions for all were removed"), "off": true }) } else { json!({ "words": t!("The instructions for all were changed") }) }, now)?;
    Ok(())
}

/// "Start over": the bots forget the talk, the feed stays, with a line behind which they read. What goes on is broken off, what stands goes on no more, nobody is
/// told. `after` — the last line the page showed: the room has begun anew behind it — pressed twice, or on another device —: `Late`. Nothing was said since it
/// began: nothing is done.
pub fn begin_anew(app: &Arc<App>, room: &str, after: i64, now: i64) -> Result<(), Wrong> {
    let r = app.store.tx(|c| begun(c, room, after, now)).map_err(|e| { tracing::warn!("rooms: “Start over” was not written: {e:#}"); Wrong::Store })??;
    let Some(r) = r else { return Ok(()) };
    roomrun::let_go(app, &r, None);
    roomrun::changed(app, room);
    crate::hub::refresh_derived(app.clone());
    roomrun::pass(app, &r.workspace, now);
    roomrun::wake(app, &r.workspace);
    Ok(())
}
/// … the change alone: the room as it was. Whoever was ever there loses his chat, one who is out too.
pub(crate) fn begun(c: &Connection, room: &str, after: i64, now: i64) -> Result<Result<Option<Room>, Wrong>> {
    let Some(r) = rooms::room(c, room)? else { return Ok(Err(Wrong::Gone)) };
    if r.anew > after { return Ok(Err(Wrong::Late)) }
    if r.n == r.anew { return Ok(Ok(None)) }
    crate::roomfiles::land(c, &r, now)?;
    let n = rooms::note(c, room, 0, "", "anew", json!({ "words": t!("Started over: the bots do not remember what is above") }), now)?;
    if let Some(mut q) = rooms::newest(c, room)?.filter(|q| q.q.state != Request::Over) { q.q.stand(rules::BY_OWNER, n, &r.bots()); q.told = 2; rooms::save(c, &mut q, now)?; }
    rooms::no_turns(c, room, None, now)?;
    // (what had ended and was not told yet, a run of the schedule that had waited for somebody late among them: nobody speaks in it any more. One nobody had anything to say to is a grey line, and of none he is told: he has done this with his own hand)
    for mut q in rooms::requests(c, "room = ?1 AND state != 'open' AND told < 2 ORDER BY id", &[&room])? { if !crate::roomjobs::settle(c, &r, &mut q, now)? { q.told = 2; rooms::save(c, &mut q, now)?; } }
    for m in &r.members { rooms::lets_go(c, &r, m, now)?; }
    c.execute("UPDATE rooms SET anew = ?2 WHERE id = ?1", params![room, n])?;
    Ok(Ok(Some(r)))
}

// ---- the routes ----

/// `POST /rooms/{id}/anew {after}`: "Start over" of the room as the owner saw it, `after` — its last line there. The answer is the room, as it opens.
pub async fn anew(State(app): State<Arc<App>>, Path(id): Path<String>, b: Body) -> R {
    let after = body_of(b)?["after"].as_i64().ok_or_else(|| bad("after"))?;
    begin_anew(&app, &id, after, chrono::Utc::now().timestamp_millis()).map_err(|w| wrong(&app, &id, w))?;
    open(&app, &id, None, None, PAGE)
}
