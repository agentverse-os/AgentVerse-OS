//! The routes of the rooms, `/agents/api/rooms…`: what the page is shown and what it may do. Every refusal is JSON with a code (`why`) beside its words;
//! every field is always there; moments are unix seconds, money is dollars to four places. Nothing here decides who speaks next (roomrun.rs).
use crate::botinbox::Said;
use crate::bots::{self, Bot};
use crate::roomrules::{self as rules, Is, State};
use crate::roomrun::{self, Message, Wrong};
use crate::rooms::{self, Line, Member, Req, Room, Row};
use crate::App;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State as Of};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

pub(crate) type R = Result<Json<Value>, Said>;
pub(crate) type Body = Result<Json<Value>, JsonRejection>;
/// Lines of the feed at once, and at most.
pub(crate) const PAGE: i64 = 50;
const PAGE_MAX: i64 = 200;
/// So many of the newest requests come with every answer about a room: how they ended, what they cost.
const NEWEST: i64 = 10;
/// What a row of the list shows of the last line; what a line shows of the ask it answers.
const LAST: usize = 200;
const USD_MAX: f64 = 100_000.0;
/// Pictures of one message without a text (botinbox.rs `BLOCKS_MAX`); with one it takes a place among them.
const PICTURES: usize = 20;
/// … and so many bytes of files.
pub(crate) const TOGETHER: i64 = 100 * 1024 * 1024;
/// The part of the slice a route belongs to is not there yet: `features` of the health does not name it either.
pub(crate) fn not_ready() -> Said { no(StatusCode::NOT_FOUND, "not_ready", said!("The server cannot do this yet. Reload the page"), json!({})) }

fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }
pub(crate) fn no(code: StatusCode, why: &str, words: impl Into<crate::i18n::Said>, more: Value) -> Said {
    let mut v = crate::i18n::body(&words.into()); v["why"] = json!(why);
    if let (Some(o), Value::Object(m)) = (v.as_object_mut(), more) { o.extend(m); }
    Said(code, v)
}
pub(crate) fn bad(field: &str) -> Said { no(StatusCode::BAD_REQUEST, "body", said!("The server did not take the request. Reload the page and try again"), json!({ "field": field })) }
pub(crate) fn long(field: &str, max: usize) -> Said { no(StatusCode::BAD_REQUEST, "too_long", said!("Too long: {max} characters at most"), json!({ "field": field, "max": max })) }
pub(crate) fn nobody() -> Said { no(StatusCode::CONFLICT, "empty", said!("No bots are left in the room: there is nobody to answer"), json!({})) }
pub(crate) fn gone() -> Said { no(StatusCode::NOT_FOUND, "gone", said!("This room is gone"), json!({})) }
pub(crate) fn store(e: anyhow::Error) -> Said { tracing::warn!("rooms: {e:#}"); no(StatusCode::INTERNAL_SERVER_ERROR, "store", said!("The server could not write the change. Try again; if it does not help, check the disk space"), json!({})) }
/// The workspace the core knows no more: nobody can be woken there.
pub(crate) fn lost(app: &App, ws: &str) -> Result<(), Said> { if app.hub.loaded() && !app.hub.known(ws) { Err(no(StatusCode::CONFLICT, "workspace_gone", said!("The workspace {ws} is gone: there is nobody to answer"), json!({ "workspace": ws }))) } else { Ok(()) } }
/// (a body over the limit of the route is a message too large, not a bad one: "reload the page" would lose it)
pub(crate) fn body_of(b: Body) -> Result<Value, Said> { match b { Ok(Json(v)) if v.is_object() => Ok(v), Err(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => Err(content("files", t!("The pictures are over 8 MiB together: send some of them apart"))), _ => Err(bad("body")) } }
pub(crate) fn content(field: &str, words: impl Into<crate::i18n::Said>) -> Said { no(StatusCode::BAD_REQUEST, "content", words, json!({ "field": field })) }
pub(crate) fn wrong(app: &App, id: &str, w: Wrong) -> Said {
    match w {
        Wrong::Gone => gone(),
        // (the page shows who answers now, and keeps the text in its field)
        Wrong::Changed => no(StatusCode::CONFLICT, "changed", said!("It is no longer the one on the screen who will answer: the room was changed while the message was on its way. Check and send again"), json!({ "room": one(app, id).ok().map(|r| row_json(app, &r)) })),
        Wrong::Late => no(StatusCode::CONFLICT, "late", said!("Already decided on another device. This is what there is now"), json!({ "room": one(app, id).ok().map(|r| row_json(app, &r)) })),
        Wrong::Store => store(anyhow::anyhow!("not written")),
        // (a change of the room: roomedit.rs)
        Wrong::Full => no(StatusCode::CONFLICT, "full", said!("There are six bots in the room, no more can be added"), json!({ "max": rooms::BOTS_MAX })),
        Wrong::Last => no(StatusCode::CONFLICT, "last", said!("The last bot cannot be taken out: delete the room or add another one"), json!({})),
        Wrong::NoBot => bad("add"),
        Wrong::NoLead => bad("lead"),
        Wrong::About(about, at) => no(StatusCode::CONFLICT, "about", said!("The instructions were changed on another device. Compare and save again"), json!({ "about": about, "about_at": at })),
    }
}

// ---- what is shown ----

pub(crate) fn usd(x: f64) -> f64 { (x * 10_000.0).round() / 10_000.0 }
pub(crate) fn one(app: &App, id: &str) -> Result<Room, Said> { app.store.read(|c| rooms::room(c, id)).map_err(store)?.ok_or_else(gone) }
/// (a list of the bots that does not read now says of nobody that he was deleted)
fn listed(app: &App) -> Result<Vec<Bot>, Said> { bots::listed(app).map_err(|crate::ApiError(_, w)| no(StatusCode::INTERNAL_SERVER_ERROR, "store", w, json!({}))) }
/// A bot of the room, as his record has him — or as he was, when he is gone.
fn bot_json(m: &Member, all: &[Bot], records: &[Value]) -> Value {
    let k = |f: &str| m.kept.as_ref().and_then(|k| k[f].as_str()).unwrap_or("").to_string();
    let here = m.left_at.is_none();
    match all.iter().find(|b| b.id == m.bot) {
        // (he has no chat here now, for the room was begun anew: the next one will be where he is at home, as the last one was, and the links in his answers lead there)
        Some(b) => { let chat = m.chat.clone().unwrap_or_default(); let home = || bots::session_body(b).unwrap_or_default(); let dir = if chat.is_empty() { Some(home()) } else { records.iter().find(|s| s["id"] == chat.as_str()).cloned() }.and_then(|s| s["cwd"].as_str().map(str::to_string)).unwrap_or_default(); json!({ "id": b.id, "name": b.name, "slug": b.slug, "avatar": b.avatar, "role": b.role, "agent": b.agent, "chat": chat, "here": here, "gone": false, "dir": dir }) }
        None => json!({ "id": m.bot, "name": k("name"), "slug": k("slug"), "avatar": k("avatar"), "role": "", "agent": "", "chat": "", "here": here, "gone": true, "dir": "" }),
    }
}
/// What of a room's workspace is read outside the store: whether the core knows it, whether it is seen stopped, the records of its chats, the owner's date.
struct Around { lost: bool, off: bool, records: Vec<Value>, today: String, tz: Option<chrono_tz::Tz> }
fn around(app: &App, ws: &str) -> Around { Around { lost: app.hub.loaded() && !app.hub.known(ws), off: app.hub.status_of(ws).is_some_and(|s| crate::botwake::off(&s)), records: app.hub.chats_of(ws), today: crate::routines::owner_date(app, now_ms() / 1000), tz: crate::routines::owner_tz(app) } }

/// Where a turn is, in one word of the page: in line, begins (it has a place and is on its way to the bot), thinks, waits.
fn turn_json(t: &Row) -> Value {
    let places = t.waits_for.as_deref() == Some("places");
    let state = if t.stop.is_some() { "stopping" } else if places { "line" } else if t.waits_since.is_some() { "waits" } else if t.given_at.is_some() { "thinks" } else if t.begun { "begins" } else { "line" };
    json!({ "bot": t.bot, "state": state, "why": t.waits_for.clone().filter(|_| state == "waits").unwrap_or_default(), "until": t.waits_until.filter(|_| state == "waits").map(|u| u / 1000), "since": t.moved_at.unwrap_or(t.at) / 1000, "late": t.is == Is::Late })
}
/// Who is at work in the room: one entry for each bot who has something not over — his turn that was given, else the one with a place, else the one in line; with
/// none, what his chat does beside them (roomrun.rs `beside`). The service's own housekeeping (a turn that makes way, one the workspace cut) is not shown, and
/// nothing is "being stopped" in a workspace that is stopped.
fn work_in(c: &rusqlite::Connection, r: &Room, a: &Around) -> anyhow::Result<Vec<Value>> {
    let turns = rooms::rows(c, "room = ?1 AND state != 'done' ORDER BY given_at IS NULL, begun DESC, id", &[&r.id])?;
    let beside = roomrun::beside(r, &a.records);
    let mut out = Vec::new();
    for m in r.members.iter().filter(|m| m.left_at.is_none()) {
        let turn = turns.iter().find(|t| t.bot == m.bot && match t.stop.as_deref() { None => true, Some(rooms::HALT_BOT | rooms::HALT_ROOM) => !a.off, _ => false });
        let mut v = match (turn, beside.iter().find(|x| x.bot == m.bot)) {
            (Some(t), _) => turn_json(t),
            (None, Some(x)) => json!({ "bot": x.bot, "state": x.state, "why": x.why, "until": Value::Null, "since": x.since / 1000, "late": true }),
            _ => continue,
        };
        if let Some(at) = m.stop_at.filter(|_| !a.off) { v["state"] = json!("stopping"); v["why"] = json!(""); v["until"] = Value::Null; v["since"] = json!(at / 1000); }
        out.push(v);
    }
    // (those in line last)
    out.sort_by_key(|v| (v["state"] == "line", v["since"].as_i64().unwrap_or(0)));
    Ok(out)
}
/// The words of a line the owner is shown: what a bot has written down for himself (`job`) is not for him here.
fn words(l: &Line) -> &str { if l.kind == "job" { "" } else { &l.text } }
/// (`files` — roomfiles.rs `shown`, by the line)
fn line_json(l: &Line, files: &HashMap<i64, Vec<Value>>) -> Value {
    let base = json!({ "n": l.n, "kind": l.kind, "at": l.at / 1000, "request": l.request, "bot": l.bot, "text": words(l), "files": files.get(&l.n).cloned().unwrap_or_default() });
    let more = match l.kind.as_str() {
        "owner" => json!({ "rid": l.rid.clone().unwrap_or_default(), "to": l.asked, "all": l.data["all"] == true, "job": l.data["job"], "quiet": l.data["quiet"] }),
        "job" => json!({ "job": l.data["job"], "quiet": l.data["quiet"] }),
        "answer" => json!({ "asks": l.data["asks"].as_array().cloned().unwrap_or_default(), "for": l.data["for"].as_array().cloned().unwrap_or_default(), "late": l.data["late"] == true, "more": l.data["more"].as_i64().unwrap_or(0), "cut": l.data["cut"].as_i64().unwrap_or(0), "chat": l.data["chat"].as_str().unwrap_or(""), "seq": l.data["seq"].as_i64().unwrap_or(0) }),
        _ => json!({ "code": l.data["code"].as_str().unwrap_or(""), "why": l.data["why"].as_str().or(l.data["for"].as_str()).unwrap_or(""), "words": l.data["words"].as_str().unwrap_or(""), "until": l.data["until"].as_i64().map(|u| u / 1000), "lead": l.data["lead"].as_str().unwrap_or(""), "off": l.data["off"] == true, "job": l.data["job"] }),
    };
    let (Value::Object(mut a), Value::Object(b)) = (base, more) else { return Value::Null };
    a.extend(b);
    Value::Object(a)
}
fn request_json(q: &Req) -> Value { json!({ "id": q.id, "state": rooms::state_word(q.q.state), "why": q.q.why, "hands": q.q.hands, "most": q.q.most, "cost_usd": usd(q.cost), "unpriced": q.unpriced }) }
/// What the newest request can be told now: nothing where nobody could go on.
fn can(q: Option<&Req>, r: &Room, lost: bool) -> Vec<&'static str> { match q { Some(q) if !lost && !r.bots().is_empty() && matches!(q.q.state, State::Limit | State::Stopped) && q.q.why != rules::BY_OWNER => vec!["continue"], _ => vec![] } }

fn row_json(app: &App, r: &Room) -> Value { let a = around(app, &r.workspace); app.store.read(|c| row_in(c, r, &a)).unwrap_or(Value::Null) }
fn row_in(c: &rusqlite::Connection, r: &Room, a: &Around) -> anyhow::Result<Value> {
    let q = rooms::newest(c, &r.id)?;
    let work = work_in(c, r, a)?;
    let last = rooms::lines(c, "room = ?1 AND NOT (kind = 'note' AND bot = '') ORDER BY n DESC LIMIT 1", &[&r.id])?.pop();
    // (bots who wait for the owner, a request that stands until he presses: his turn; else how many bots are at work or in line — not one who is late and only waits)
    let asked = work.iter().filter(|t| t["state"] == "waits" && t["why"] == "owner").count();
    let stands = !can(q.as_ref(), r, a.lost).is_empty();
    let going = work.iter().filter(|t| t["state"] != "waits" || t["late"] == false).count();
    let (bots, lost) = (r.bots(), a.lost);
    // (in a workspace that was deleted nobody is at work, though it is known for sure only after two minutes)
    let (state, count) = if lost { ("quiet", 0) } else if asked > 0 || stands { ("waiting", asked.max(1)) } else if going > 0 { ("working", going) } else { ("quiet", 0) };
    Ok(json!({ "id": r.id, "workspace": r.workspace, "name": r.name, "lead": r.lead, "everyone": r.everyone, "bots": bots, "state": state, "count": count,
        "last": last.map(|l| json!({ "n": l.n, "kind": l.kind, "bot": l.bot, "code": l.data["code"].as_str().unwrap_or(""), "text": crate::botitems::line(words(&l), LAST), "at": l.at / 1000 })),
        "problem": if lost { "workspace_gone" } else if bots.is_empty() { "empty" } else { "" }, "jobs": crate::roomjobs::on(c, &r.id)?, "created_at": r.created_at / 1000, "updated_at": r.updated_at / 1000 }))
}
/// What goes on now: who is at work, the newest request, today's money. The page reads it at every frame of the room, with the lines it has not.
fn live_in(c: &rusqlite::Connection, r: &Room, a: &Around) -> anyhow::Result<Value> {
    let q = rooms::newest(c, &r.id)?;
    // (a late answer beyond the two shown moves no line of the feed: how many there are behind which line)
    let later: Vec<Value> = rooms::lines(c, "room = ?1 AND kind = 'answer' AND json_extract(data, '$.more') > 0 ORDER BY n DESC LIMIT 20", &[&r.id])?.iter().map(|l| json!({ "n": l.n, "more": l.data["more"] })).collect();
    // (… and a run that ended quietly changes lines that are there: grey ones that grow, hidden ones)
    let quiet: Vec<Value> = rooms::lines(c, "room = ?1 AND json_extract(data, '$.quiet') IS NOT NULL ORDER BY n DESC LIMIT 20", &[&r.id])?.iter().map(|l| json!({ "n": l.n, "times": l.data["quiet"]["times"], "last": l.data["quiet"]["last"] })).collect();
    let hid = c.prepare_cached("SELECT n FROM room_feed WHERE room = ?1 AND hid = 1 ORDER BY n DESC LIMIT 100")?.query_map([&r.id], |x| x.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({ "turns": work_in(c, r, a)?, "request": q.as_ref().map(request_json), "left": left_in(c, r, q.as_ref())?, "can": can(q.as_ref(), r, a.lost), "today": today_json(r, &a.today), "later": later, "jobs": crate::roomjobs::live(c, r, a.tz, now_ms())?, "quiet": quiet, "hid": hid }))
}
fn today_json(r: &Room, today: &str) -> Value { let of_today = r.day == today; json!({ "usd": usd(if of_today { r.day_cost } else { 0.0 }), "unpriced": of_today && r.day_unpriced, "limit_usd": usd(r.day_usd), "added_usd": usd(if of_today { r.day_more } else { 0.0 }) }) }
/// What did not go: the asks, each with its text — two to one bot in one answer are one turn of his, and one entry —; a bot who was cut off, once.
fn left_in(c: &rusqlite::Connection, r: &Room, q: Option<&Req>) -> anyhow::Result<Vec<Value>> {
    let mut left: Vec<Value> = Vec::new();
    for l in q.iter().flat_map(|q| q.q.left.iter()) {
        let text = if l.row > 0 && l.by != rules::OWNER { crate::botitems::line(&rooms::lines(c, "room = ?1 AND n = ?2", &[&r.id, &l.row])?.pop().iter().flat_map(|x| x.data["asks"].as_array().into_iter().flatten()).filter(|a| a["to"] == l.to.as_str()).filter_map(|a| a["text"].as_str()).collect::<Vec<_>>().join("; "), LAST) } else { String::new() };
        // (`cut`: he was at work, and did not come to the end of it; else he has not begun)
        let v = json!({ "bot": l.to, "by": l.by, "text": text, "cut": l.row == 0 && l.by == rules::OWNER });
        if !left.contains(&v) { left.push(v); }
    }
    Ok(left)
}
/// The room as it opens: its row, everybody who was ever in it, the last lines — or those before line `before`, or after `after` —, what goes on now.
pub(crate) fn open(app: &App, id: &str, before: Option<i64>, after: Option<i64>, limit: i64) -> R {
    let r = one(app, id)?;
    let (bots, a) = (listed(app)?, around(app, &r.workspace));
    let mut v = app.store.read(|c| {
        let limit = limit.clamp(1, PAGE_MAX);
        let mut lines = match after { Some(n) => rooms::lines(c, "room = ?1 AND n > ?2 ORDER BY n LIMIT ?3", &[&id, &n, &limit])?, None => { let mut l = rooms::lines(c, "room = ?1 AND n < ?2 ORDER BY n DESC LIMIT ?3", &[&id, &before.unwrap_or(i64::MAX), &limit])?; l.reverse(); l } };
        lines.dedup_by_key(|l| l.n);
        let mut of: Vec<i64> = lines.iter().map(|l| l.request).filter(|q| *q > 0).collect();
        // (… and the newest ones whatever the lines are: how one ended whose end left no line, and the money that came to it later — a worker's — are in no line the page asks for)
        of.extend(c.prepare_cached("SELECT id FROM room_requests WHERE room = ?1 ORDER BY id DESC LIMIT ?2")?.query_map(rusqlite::params![r.id, NEWEST], |r| r.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?);
        of.sort_unstable();
        of.dedup();
        // (what is shown of them alone: their turns and answers are not read for that at every frame)
        let mut one = c.prepare_cached("SELECT id, state, why, hands, most, cost, unpriced FROM room_requests WHERE id = ?1")?;
        let mut requests = Vec::new();
        for q in of { requests.extend(one.query_map([q], |q| Ok(json!({ "id": q.get::<_, i64>(0)?, "state": q.get::<_, String>(1)?, "why": q.get::<_, String>(2)?, "hands": q.get::<_, i64>(3)?, "most": q.get::<_, i64>(4)?, "cost_usd": usd(q.get(5)?), "unpriced": q.get::<_, bool>(6)? })))?.collect::<rusqlite::Result<Vec<_>>>()?); }
        let files = crate::roomfiles::shown(c, &r.id, &lines)?;
        Ok(json!({ "room": row_in(c, &r, &a)?, "members": r.members.iter().map(|m| bot_json(m, &bots, &a.records)).collect::<Vec<_>>(), "lines": lines.iter().map(|l| line_json(l, &files)).collect::<Vec<_>>(), "requests": requests, "live": live_in(c, &r, &a)?, "about": r.about, "about_at": r.about_at, "anew": r.anew, "now": now_ms() / 1000 }))
    }).map_err(store)?;
    // (what of it he has not read: behind the lines, so whatever is in them it knows of — a page that opens a room may be behind with its hub)
    v["read"] = crate::readmarks::told(app, &format!("r:{id}"));
    Ok(Json(v))
}

/// The group `rooms` of "Inbox" (api.rs `inbox_from`): the rooms that stand until the owner presses "Continue" or writes, the one that waits longest first. (A bot
/// who waits for the owner's leave is in `waiting`, as any chat.) None of a room nobody could go on in. A card's `key` is new for every time a room comes to stand.
pub fn cards(app: &App) -> Vec<Value> {
    let (today, loaded) = (crate::routines::owner_date(app, now_ms() / 1000), app.hub.loaded());
    app.store.read(|c| {
        let mut out = Vec::new();
        for r in rooms::rooms(c, "id IN (SELECT room FROM room_requests WHERE state IN ('limit', 'stopped') AND why != 'owner')", &[])? {
            let can = |q: &Req| can(Some(q), &r, loaded && !app.hub.known(&r.workspace));
            let Some(q) = rooms::newest(c, &r.id)?.filter(|q| !can(q).is_empty()) else { continue };
            let since = q.done_at.unwrap_or(q.created_at) / 1000;
            out.push(json!({ "key": format!("{}:{}:{since}", r.id, q.id), "project": r.workspace, "room": r.id, "name": r.name, "bots": r.bots(), "why": q.q.why, "hands": q.q.hands, "most": q.q.most, "left": left_in(c, &r, Some(&q))?, "today": today_json(&r, &today), "request": q.id, "since": since, "can": can(&q) }));
        }
        out.sort_by_key(|x| x["since"].as_i64().unwrap_or(0));
        Ok(out)
    }).unwrap_or_default()
}

// ---- the routes ----

/// `GET /rooms`: all of them, in no promised order; how many a workspace may have.
pub async fn list(Of(app): Of<Arc<App>>) -> R {
    let all = app.store.read(|c| rooms::rooms(c, "1 ORDER BY created_at, id", &[])).map_err(store)?;
    let mut of: HashMap<String, Around> = HashMap::new();
    for r in &all { if !of.contains_key(&r.workspace) { of.insert(r.workspace.clone(), around(&app, &r.workspace)); } }
    let rows = app.store.read(|c| all.iter().map(|r| row_in(c, r, &of[&r.workspace])).collect::<anyhow::Result<Vec<_>>>()).map_err(store)?;
    Ok(Json(json!({ "rooms": rows, "max": rooms::ROOMS_MAX, "now": now_ms() / 1000 })))
}
/// `POST /rooms {rid, workspace, name, bots, lead}`: a new room of two to six bots of one workspace; the same `rid` again is the same room.
pub async fn create(Of(app): Of<Arc<App>>, b: Body) -> R {
    let b = body_of(b)?;
    let s = |k: &str| b[k].as_str().unwrap_or("");
    let rid = Some(s("rid")).filter(|r| crate::ids::plain_id(r)).ok_or_else(|| bad("rid"))?.to_string();
    // (made already, its answer was lost on the way: nothing is asked of it again)
    if let Some(id) = app.store.read(|c| rooms::by_rid(c, &rid)).map_err(store)? { return open(&app, &id, None, None, PAGE) }
    let name = crate::botitems::line(s("name"), rooms::NAME_MAX + 1);
    if name.is_empty() { return Err(bad("name")) }
    if name.chars().count() > rooms::NAME_MAX { return Err(long("name", rooms::NAME_MAX)) }
    let ws = Some(s("workspace")).filter(|w| bots::valid_workspace(w)).ok_or_else(|| bad("workspace"))?.to_string();
    let mut ids: Vec<String> = Vec::new();
    for x in b["bots"].as_array().ok_or_else(|| bad("bots"))? { let x = x.as_str().unwrap_or("").to_string(); if !ids.contains(&x) { ids.push(x); } }
    let all = listed(&app)?;
    if !(rooms::BOTS_MIN..=rooms::BOTS_MAX).contains(&ids.len()) || !ids.iter().all(|i| all.iter().any(|x| x.id == *i && x.workspace == ws)) { return Err(bad("bots")) }
    let lead = Some(s("lead")).filter(|l| ids.iter().any(|i| i == l)).ok_or_else(|| bad("lead"))?.to_string();
    lost(&app, &ws)?;
    // (known only once the workspace has run: one never seen is not refused — a turn says it then. Nor is one that stands: what is remembered of it is the adapter it had, and it comes up with the present one)
    if app.hub.running().contains(&ws) && crate::botadapter::of(&app, &ws).get("bot_rooms").and_then(|l| l.as_u64()) == Some(0) { return Err(no(StatusCode::CONFLICT, "adapter", said!("The workspace {ws} does not know rooms yet. Update it in Workspaces and try again"), json!({ "workspace": ws }))) }
    let now = now_ms();
    let r = Room { id: format!("rm_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]), workspace: ws.clone(), name, lead, everyone: false, n: 0, day_usd: 0.0, day: String::new(), day_cost: 0.0, day_more: 0.0, day_unpriced: false, created_at: now, updated_at: now,
        members: ids.into_iter().map(|bot| Member { bot, ..Default::default() }).collect(), ..Default::default() };
    let id = app.store.tx(|c| {
        if let Some(was) = rooms::by_rid(c, &rid)? { return Ok(Some(was)) }
        if rooms::rooms(c, "workspace = ?1", &[&ws])?.len() >= rooms::ROOMS_MAX { return Ok(None) }
        rooms::insert(c, &r, &rid)?;
        Ok(Some(r.id.clone()))
    }).map_err(store)?.ok_or_else(|| no(StatusCode::CONFLICT, "many", said!("The workspace {ws} already has {} rooms. Delete one you do not need", rooms::ROOMS_MAX), json!({ "workspace": ws, "max": rooms::ROOMS_MAX })))?;
    crate::readmarks::room(&app, &id);
    app.hub.room_changed(&id, Some(0));
    open(&app, &id, None, None, PAGE)
}
#[derive(serde::Deserialize, Default)]
pub struct Page { before: Option<i64>, after: Option<i64>, limit: Option<i64> }
/// `GET /rooms/{id}?before=&after=&limit=`.
pub async fn get(Of(app): Of<Arc<App>>, Path(id): Path<String>, Query(p): Query<Page>) -> R { open(&app, &id, p.before, p.after, p.limit.unwrap_or(PAGE)) }
/// `PUT /rooms/{id} {name?, about? with about_at, add?, out?, lead?, everyone?, day_usd?}`: what changed of it, one change or none (roomedit.rs `change`). The answer is the row, with the owner's instructions, their version, and where the talk has begun anew.
pub async fn save(Of(app): Of<Arc<App>>, Path(id): Path<String>, b: Body) -> R {
    let b = body_of(b)?;
    let text = |k: &str| match &b[k] { Value::Null => Ok(None), Value::String(t) => Ok(Some(t.as_str())), _ => Err(bad(k)) };
    let bot = |k: &str| match text(k)? { Some(x) if !bots::valid_id(x) => Err(bad(k)), x => Ok(x.map(str::to_string)) };
    let everyone = match &b["everyone"] { Value::Null => None, Value::Bool(x) => Some(*x), _ => return Err(bad("everyone")) };
    let day_usd = match &b["day_usd"] { Value::Null => None, x => Some(x.as_f64().filter(|x| (0.0..=USD_MAX).contains(x)).ok_or_else(|| bad("day_usd"))?) };
    let name = text("name")?.map(|n| crate::botitems::line(n, rooms::NAME_MAX + 1));
    if name.as_ref().is_some_and(|n| n.is_empty()) { return Err(bad("name")) }
    if name.as_ref().is_some_and(|n| n.chars().count() > rooms::NAME_MAX) { return Err(long("name", rooms::NAME_MAX)) }
    // (with the version it was written over: what another device has saved meanwhile is not lost)
    let about = match (text("about")?, b["about_at"].as_i64()) { (Some(t), Some(at)) => Some((crate::botitems::text(t, usize::MAX), at)), (Some(_), None) => return Err(bad("about_at")), (None, _) if !b["about_at"].is_null() => return Err(bad("about")), _ => None };
    if about.as_ref().is_some_and(|a| a.0.chars().count() > crate::roomedit::ABOUT_MAX) { return Err(long("about", crate::roomedit::ABOUT_MAX)) }
    let x = crate::roomedit::Change { name, about, add: bot("add")?, out: bot("out")?, lead: text("lead")?.map(str::to_string), everyone, day_usd };
    if x.add.is_some() && x.add == x.out { return Err(bad("add")) }
    // (judged by the room as it is in the change: a bot may have been deleted a moment ago)
    let all = if x.add.is_some() || x.out.is_some() { listed(&app)? } else { vec![] };
    crate::roomedit::change(&app, &id, &x, &all, now_ms()).map_err(|w| wrong(&app, &id, w))?;
    // (a limit raised lets go nothing by itself: the owner presses "Continue")
    let r = one(&app, &id)?;
    if x.add.is_some() || x.out.is_some() { let (a, ws) = (app.clone(), r.workspace.clone()); tokio::spawn(async move { roomrun::halts(&a, &ws, now_ms()).await }); }
    let mut v = row_json(&app, &r);
    (v["about"], v["about_at"], v["anew"]) = (json!(r.about), json!(r.about_at), json!(r.anew));
    Ok(Json(v))
}
/// `DELETE /rooms/{id}`: 204; again — 404.
pub async fn delete(Of(app): Of<Arc<App>>, Path(id): Path<String>) -> Result<StatusCode, Said> { if roomrun::remove(&app, &id, now_ms()).map_err(store)? { Ok(StatusCode::NO_CONTENT) } else { Err(gone()) } }

/// `POST /rooms/{id}/messages {rid, text, files?, to?, all?, shown}`: the owner's message. `files` — `[{file, name}]`, whole uploads (uploads.rs), or, as the page of before sends them, `[{mime, data}]`, pictures in base64; never both.
/// `to` — the bots named at its start; `shown` — who, as the page showed it, would answer. The answer: the line, whether it was there already, what goes on.
pub async fn message(Of(app): Of<Arc<App>>, Path(id): Path<String>, b: Body) -> R {
    let b = body_of(b)?;
    let r = one(&app, &id)?;
    let ids = |k: &str| -> Result<Vec<String>, Said> { match &b[k] { Value::Null => Ok(vec![]), Value::Array(a) if a.len() <= rooms::BOTS_MAX => a.iter().map(|x| x.as_str().filter(|x| bots::valid_id(x)).map(str::to_string).ok_or_else(|| bad(k))).collect(), _ => Err(bad(k)) } };
    let rid = b["rid"].as_str().filter(|r| crate::ids::plain_id(r)).ok_or_else(|| bad("rid"))?.to_string();
    let (to, shown) = (ids("to")?, ids("shown")?);
    let text = b["text"].as_str().unwrap_or("").trim().to_string();
    if text.chars().count() > crate::botinbox::TEXT_MAX { return Err(long("text", crate::botinbox::TEXT_MAX)) }
    // (written already, its answer was lost on the way: nothing is asked of it again)
    if let Some(l) = app.store.read(|c| rooms::lines(c, "room = ?1 AND rid = ?2", &[&id, &rid])).map_err(store)?.pop() { return live(&app, &id, json!({ "line": said(&app, &l, &id)?, "again": true })) }
    lost(&app, &r.workspace)?;
    if r.bots().is_empty() { return Err(nobody()) }
    // the pictures by the rule of a chat's message (`content_of`: four kinds, twenty blocks with the text, eight megabytes)
    let files = match &b["files"] { Value::Null => vec![], Value::Array(a) => a.clone(), _ => return Err(bad("files")) };
    let most = if text.is_empty() { PICTURES } else { PICTURES - 1 };
    // … or whole files, by their names alone: the bytes are here
    let named = named(&files)?;
    if files.len() > most { return Err(content("files", if named.is_empty() { said!("{most} pictures in one message at most") } else { said!("{most} files at most") })) }
    let mut blocks: Vec<Value> = files.iter().filter(|_| named.is_empty()).map(|f| json!({ "type": "image", "source": { "type": "base64", "media_type": f["mime"], "data": f["data"] } })).collect();
    if !text.is_empty() { blocks.push(json!({ "type": "text", "text": text })); }
    // (a name and nothing behind it, sent by a slip: each bot named, all of them after "@all", would begin on nothing, and that costs money)
    if files.is_empty() && crate::roomtext::bare(&text, &crate::roomtext::who(&app, &r).map_err(store)?) { return Err(content("text", t!("Write what to ask"))) }
    let (content, _) = if blocks.is_empty() && !named.is_empty() { (json!([]), 0) } else { crate::botinbox::content_of(Some(&json!(blocks))).map_err(|w| no(StatusCode::BAD_REQUEST, "content", w, json!({ "field": if files.is_empty() { "text" } else { "files" } })))? };
    if let Some(l) = crate::botitems::day_limit(&app, &r.workspace).await { return Err(no(StatusCode::PAYMENT_REQUIRED, "spending", said!("The daily spending limit is used up. Raise it in Models or wait"), json!({ "words": l.words() }))) }
    let mut kept = Vec::new();
    let dir = roomrun::files_dir(&app, &id);
    for (i, f) in content.as_array().into_iter().flatten().filter(|b| b["type"] == "image").enumerate() {
        let mime = f.pointer("/source/media_type").and_then(|m| m.as_str()).unwrap_or("");
        let name = format!("{rid}-{i}.{}", mime.trim_start_matches("image/"));
        let bytes = base64::engine::general_purpose::STANDARD.decode(f.pointer("/source/data").and_then(|d| d.as_str()).unwrap_or("")).map_err(|_| bad("files"))?;
        std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(&name), bytes)).map_err(|e| store(e.into()))?;
        kept.push(json!({ "file": name, "mime": mime }));
    }
    let mut m = Message { rid, text, files: kept, names: to, all: b["all"] == true, uploads: vec![], shown };
    let (l, new) = {
        // (one hand from the look at the files to the change that names them: nobody deletes one in between, and no other message takes it)
        let _one = (!named.is_empty()).then(|| crate::uploads::hand(&app));
        m.uploads = whole(&app, named)?;
        // (a message that was not written leaves no pictures)
        roomrun::say(&app, &id, &m, now_ms()).map_err(|w| { for f in &m.files { let _ = std::fs::remove_file(dir.join(f["file"].as_str().unwrap_or("-"))); } wrong(&app, &id, w) })?
    };
    // (what was said here before it he has read; `waited` — how long it waited for the network: readmarks.rs)
    if new { crate::readmarks::wrote_room(&app, &id, b["waited"].as_i64()); }
    live(&app, &id, json!({ "line": said(&app, &l, &id)?, "again": !new }))
}
/// The files a message names, each by the id it was sent under and the owner's name of it; empty — it names none (pictures of its own are told apart by their bytes).
pub(crate) fn named(files: &[Value]) -> Result<Vec<(String, String)>, Said> {
    if !crate::roomfiles::READY || files.iter().all(|f| f["file"].is_null()) { return Ok(vec![]) }
    let mut out: Vec<(String, String)> = Vec::new();
    for f in files {
        let id = f["file"].as_str().filter(|x| crate::uploads::good(x) && f["data"].is_null() && !out.iter().any(|o| o.0 == *x)).ok_or_else(|| bad("files"))?;
        out.push((id.into(), crate::roomfiles::title(f["name"].as_str().ok_or_else(|| bad("files"))?)));
    }
    Ok(out)
}
/// … looked at: nobody else's, whole on the host — or the page brings the rest and comes again (`upload` is no refusal) —, not too much together. (The caller has the hand of uploads.rs.)
pub(crate) fn whole(app: &App, named: Vec<(String, String)>) -> Result<Vec<crate::roomfiles::NewFile>, Said> {
    let mut out = Vec::new();
    for (file, name) in named {
        if app.store.read(|c| crate::uploads::of_a_message(c, &file)).map_err(store)? { return Err(bad("files")) }
        let (size, whole) = crate::uploads::state(app, &file);
        if !whole { return Err(no(StatusCode::CONFLICT, "upload", said!("The file has not reached the server whole yet"), json!({ "file": file, "have": size }))) }
        let mime = crate::roomfiles::kind(&name, &crate::uploads::head(app, &file));
        out.push(crate::roomfiles::NewFile { file, name, mime, size });
    }
    if out.iter().map(|f| f.size).sum::<i64>() > TOGETHER { return Err(content("files", t!("More than 100 MB together: send some of them apart"))) }
    Ok(out)
}
fn said(app: &App, l: &Line, room: &str) -> Result<Value, Said> { let files = app.store.read(|c| crate::roomfiles::shown(c, room, std::slice::from_ref(l))).map_err(store)?; Ok(line_json(l, &files)) }
fn live(app: &App, id: &str, more: Value) -> R {
    let r = one(app, id)?;
    let a = around(app, &r.workspace);
    let mut v = app.store.read(|c| Ok(json!({ "room": row_in(c, &r, &a)?, "live": live_in(c, &r, &a)?, "now": now_ms() / 1000 }))).map_err(store)?;
    if let (Some(o), Value::Object(m)) = (v.as_object_mut(), more) { o.extend(m); }
    Ok(Json(v))
}
/// `POST /rooms/{id}/stop {bot?}`: ■ — one bot, or the whole room. What is stopped already stays so: 200 with what is.
pub async fn stop(Of(app): Of<Arc<App>>, Path(id): Path<String>, b: Body) -> R {
    let b = body_of(b)?;
    let bot = match &b["bot"] { Value::Null => None, Value::String(x) if bots::valid_id(x) => Some(x.clone()), _ => return Err(bad("bot")) };
    roomrun::stop(&app, &id, bot.as_deref(), now_ms()).map_err(|w| wrong(&app, &id, w))?;
    let (a, ws) = (app.clone(), one(&app, &id)?.workspace);
    tokio::spawn(async move { roomrun::halts(&a, &ws, now_ms()).await });
    live(&app, &id, json!({}))
}
/// `POST /rooms/{id}/continue {request}`: "Continue" of the request the owner saw.
pub async fn go_on(Of(app): Of<Arc<App>>, Path(id): Path<String>, b: Body) -> R {
    let b = body_of(b)?;
    let q = b["request"].as_i64().ok_or_else(|| bad("request"))?;
    let r = one(&app, &id)?;
    lost(&app, &r.workspace)?;
    if r.bots().is_empty() { return Err(nobody()) }
    if app.store.read(|c| rooms::newest(c, &id)).map_err(store)?.is_none_or(|n| n.id != q) { return Err(wrong(&app, &id, Wrong::Late)) }
    roomrun::go_on(&app, &id, now_ms()).map_err(|w| wrong(&app, &id, w))?;
    live(&app, &id, json!({}))
}
/// `GET /rooms/{id}/files/{file}`: a picture, by its first bytes, is shown in place; anything else is given to be kept — a page or a drawing opened on this address would have the owner's session in its hands.
pub async fn file(Of(app): Of<Arc<App>>, Path((id, file)): Path<(String, String)>) -> Result<Response, Said> {
    one(&app, &id)?;
    let gone = || no(StatusCode::NOT_FOUND, "gone_file", said!("This file was deleted"), json!({}));
    let (name, mime, at) = match app.store.read(|c| crate::roomfiles::named_so(c, &id, &file)).map_err(store)? {
        Some((name, mime)) => (name, mime, crate::uploads::path(&app, &file)),
        // (a picture from before the files: it stands in its line, and is called by its kind)
        None => { let mime = match file.rsplit('.').next() { Some("png") => "image/png", Some("jpeg") => "image/jpeg", Some("gif") => "image/gif", Some("webp") => "image/webp", _ => return Err(gone()) }; if !crate::ids::plain_id(&file) { return Err(gone()) } (file.clone(), mime.into(), roomrun::files_dir(&app, &id).join(&file)) }
    };
    let bytes = tokio::fs::read(at).await.map_err(|_| gone())?;
    let mut r = bytes.into_response();
    let mut put = |k: header::HeaderName, v: String| { if let Ok(v) = header::HeaderValue::from_str(&v) { r.headers_mut().insert(k, v); } };
    if crate::roomfiles::picture(&mime) { put(header::CONTENT_TYPE, mime); put(header::CACHE_CONTROL, "private, max-age=31536000, immutable".into()); }
    else { put(header::CONTENT_TYPE, "application/octet-stream".into()); put(header::CACHE_CONTROL, "no-store".into()); put(header::CONTENT_DISPOSITION, attachment(&name)); }
    put(header::X_CONTENT_TYPE_OPTIONS, "nosniff".into());
    put(header::CONTENT_SECURITY_POLICY, "sandbox".into());
    Ok(r)
}
/// `Content-Disposition` of a file to be kept under `name`: letters of any script stand in `filename*` (RFC 6266), what every browser knows — in `filename`.
fn attachment(name: &str) -> String {
    let plain: String = name.chars().map(|c| if c.is_ascii_graphic() && !matches!(c, '"' | '\\' | '/' | '%') || c == ' ' { c } else { '_' }).collect();
    let whole: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{whole}")
}
