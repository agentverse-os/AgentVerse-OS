//! A notification whose thing is over, or read, goes from the devices it stands on: a request answered on the computer from the phone, "answer ready" of a chat
//! that was read on another one. What went to which device and stands there is written down (`push_notes`), and looked through whenever a request may be over or
//! something was read (`look`): what is over is told —
//! - to the pages by the frame `notes_over`: an open window of the app closes the notification itself, and says so (`POST /push/notes`, `gone`);
//! - to a device with the next push that goes there anyway (`over` in it: `text`), whatever that one is about;
//! - and a REQUEST that is over, two seconds later, by a push made for that alone (`close`): only to a device it went to and stands on still, whose worker knows how to close (`Sub::closes`), and not
//!   through Apple's and Mozilla's services, which forgive no push that shows nothing. What the worker may show in its place is its own count (sw-extra.js).
//!
//! What has not gone yet when its thing is over does not go (`text`); a request that waits at the push service for a phone that is off is replaced there by its end: both carry one `Topic`.
use crate::push::Sub;
use crate::App;
use axum::extract::State;
use axum::Json;
use base64::Engine;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use sha2::Digest;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// store.rs `open` runs it. `note` — the number of the notification; `data` — what it is about; `over_at` — since when that is over (ms), and the device is still to hear of it; `with` — the push
/// that carries the word.
pub const TABLES: &str = "
CREATE TABLE IF NOT EXISTS push_notes (dev TEXT NOT NULL, tag TEXT NOT NULL, note INTEGER NOT NULL, data TEXT NOT NULL, at INTEGER NOT NULL, over_at INTEGER, tried INTEGER NOT NULL DEFAULT 0, carried INTEGER, PRIMARY KEY (dev, tag));
CREATE INDEX IF NOT EXISTS push_notes_over ON push_notes(over_at);";

/// A device that closes the notification itself — a window of the app is open there — has this long to say so.
const WINDOW: Duration = Duration::from_secs(2);
/// What stood on a device this long ago is looked at no more.
const KEEP_MS: i64 = 7 * 86_400_000;
/// A device lists what stands there: one that has just gone to it may be on its way.
const FRESH_MS: i64 = 60_000;
/// How long a push may be with the words of what is over in it: its service takes four kilobytes, sealed.
const TEXT_MAX: usize = 3000;

/// What is under way of it in this service.
#[derive(Default)]
pub struct Notes { last: AtomicI64, wake: tokio::sync::Notify }

fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(|x| x.as_str()).unwrap_or("") }
fn hash(t: &str) -> [u8; 32] { sha2::Sha256::digest(t.as_bytes()).into() }
/// A device by its address at the push service.
fn dev_of(endpoint: &str) -> String { hash(endpoint)[..12].iter().map(|b| format!("{b:02x}")).collect() }
/// A request for the owner's decision or answer: its notification stands until it is answered.
pub(crate) fn asks(p: &Value) -> bool { matches!(s(p, "kind"), "permission" | "ask" | "flow_ask" | "room_ask") }
/// Whether a notification goes by itself once its thing is over: these are written down.
fn goes(p: &Value) -> bool { !s(p, "tag").is_empty() && (asks(p) || matches!(s(p, "kind"), "done" | "error" | "room" | "flow" | "folded")) }
/// The `Topic` of a push: a request and the word that it is over have the same, so that a device that was off gets the last of them alone.
pub(crate) fn topic(p: &Value) -> Option<String> { (asks(p) || s(p, "kind") == "over").then(|| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&hash(s(p, "tag"))[..18])) }
/// Whether a push that shows nothing may go through the service of this device: Safari takes the leave away for it, Firefox counts it against the site.
fn silent_ok(endpoint: &str) -> bool {
    let host = reqwest::Url::parse(endpoint).ok().and_then(|u| u.host_str().map(str::to_ascii_lowercase)).unwrap_or_default();
    let of = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    !of("push.apple.com") && !of("push.services.mozilla.com") && !of("services.mozilla.com")
}

/// Whether request `rid` of chat `id` waits for the owner no more, as far as the hub sees: where it does not — the workspace does not answer at this moment — it may wait still. Of several that wait in a chat at once the last one stands on
/// the device in place of the others: while one of them waits the chat waits for him, and that is what its notification says. (One nobody was told of yet takes its place by itself.)
/// `itself` — that one alone is asked about: he has pressed a button under it.
fn answered(app: &App, ws: &str, id: &str, rid: &str, itself: bool) -> bool {
    if !app.hub.loaded() { return false }
    let Some(status) = app.hub.status_of(ws) else { return true };
    if crate::botwake::off(&status) { return true }
    if !app.hub.listening(ws) { return false }
    let Some(r) = app.hub.record_of(ws, id) else { return true };
    if r["pending"].as_u64() == Some(0) { return true }
    // (something waits there: whether it is this one "Inbox" know)
    let inbox = app.hub.derived().0;
    let of = |w: &&Value| s(w, "project") == ws && w["session"]["id"] == id;
    inbox["waiting"].as_array().and_then(|l| l.iter().find(of)).and_then(|w| w["pending"].as_array()).is_some_and(|l| !l.is_empty() && !l.iter().any(|p| p["request_id"] == rid || !itself && crate::push::told(app, ws, id, s(p, "request_id"))))
}
/// Whether the thing notification `p` tells of is over, or read — by what there is now, whenever it went and whoever asks. False too where that is not known: the notification stands.
fn over(app: &App, p: &Value) -> bool {
    let (ws, id, room) = (s(p, "project"), s(p, "id"), s(p, "room"));
    match s(p, "kind") {
        "permission" => answered(app, ws, id, s(p, "request_id"), p["pressed"] == json!(true)),
        "done" | "error" => match crate::readmarks::all_read(app, ws, id) { Some(read) => read, None => app.hub.listening(ws) && app.hub.record_of(ws, id).is_none() },
        "ask" => {
            let mut at = s(p, "tag").rsplitn(2, '-');
            let (Some(n), Some(bot)) = (at.next().and_then(|n| n.parse::<u64>().ok()), at.next().and_then(|b| b.strip_prefix("ask-"))) else { return false };
            // (the answer waits for its workspace: the question is his no more)
            let open = |l: Vec<Value>| l.iter().any(|a| a["bot"] == bot && a["n"].as_u64() == Some(n));
            crate::botitems::asks_known(app, bot) && !open(crate::botinbox::unanswered(app, crate::botitems::asks_of(app, &[])))
        }
        // (one that tells of a schedule has no answer to be read)
        "room" => s(p, "tag") == format!("room-{room}") && { crate::readmarks::room(app, room); crate::readmarks::room_read(app, room) },
        "room_ask" => !crate::roomrun::waits_for_him(app, room),
        "flow_ask" | "flow" => {
            let (flow, run, step) = (s(p, "flow"), p["run"].as_i64().unwrap_or(0), s(p, "step"));
            // (a start that was skipped is told of under the workflow's own tag, and nothing ends it)
            if s(p, "tag") == format!("flow-{flow}") { return false }
            let now = app.store.read(|c| Ok(c.query_row("SELECT r.state, (SELECT state FROM flow_steps WHERE flow = r.flow AND run = r.n AND step = ?3 ORDER BY attempt DESC LIMIT 1) FROM flow_runs r WHERE r.flow = ?1 AND r.n = ?2", params![flow, run, step], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))).optional()?));
            let Ok(now) = now else { return false };
            let still = if s(p, "kind") == "flow_ask" { "waiting" } else { "failed" };
            // (a run that has failed for good stays so: its notification goes by the hand of the owner)
            match now { None => true, Some((r, st)) => (r == "open" || still == "waiting") && !(r == "open" && st.as_deref() == Some(still)) }
        }
        "folded" => {
            if !app.hub.loaded() { return false }
            // (it tells of other things too: a day limit, the memory)
            if p.get("other").is_some() { return false }
            if p["asked"].as_u64().unwrap_or(0) == 0 { return app.hub.listening(ws) && crate::readmarks::workspace_read(app, ws) }
            let waits = app.hub.sessions().iter().any(|x| x.project == ws && x.status == "waiting");
            app.hub.listening(ws) && !waits && !crate::botinbox::unanswered(app, crate::botitems::asks_of(app, &[])).iter().any(|a| a["project"] == ws) && !crate::roomapi::cards(app).iter().any(|c| c["project"] == ws)
        }
        _ => false,
    }
}

// ---- what goes to a device ----

/// Notification `p` is about to go (push.rs `go`): it has its number, by which one that stands on a device is told from a later one under the same tag. False — its request is over: it does not go.
pub(crate) fn begin(app: &App, p: &mut Value) -> bool {
    if asks(p) && over(app, p) { return false }
    let n = &app.push.notes.last;
    if n.load(Ordering::SeqCst) == 0 { let kept: i64 = app.store.read(|c| Ok(c.query_row("SELECT COALESCE(MAX(note), 0) FROM push_notes", [], |r| r.get(0))?)).unwrap_or(0); n.fetch_max(kept, Ordering::SeqCst); }
    // (it only grows, whatever the clock does)
    let now = now_ms();
    p["note"] = json!(n.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |was| Some(now.max(was + 1))).map(|was| now.max(was + 1)).unwrap_or(now));
    true
}
/// Whether there is nothing to read behind notification `p` as it comes: a room that waits for the limit of a bot; a turn the owner has stopped himself, under an adapter of before that does not count
/// the answers (under any other it is not told of: push.rs). It is told all the same.
pub(crate) fn settled(app: &App, p: &Value) -> bool {
    match s(p, "kind") { "done" | "error" => crate::readmarks::no_answer(app, s(p, "project"), s(p, "id")), "room" => over(app, p), _ => false }
}
/// The words of notification `p` for device `d`, with what is over there; none — meanwhile (`settled` — it was so before) its own thing is, and it does not go.
pub(crate) fn text(app: &App, p: &Value, d: &Sub, settled: bool) -> Option<String> {
    if !settled && goes(p) && over(app, p) { return None }
    let (dev, mut v) = (dev_of(&d.endpoint), p.clone());
    let mut size = v.to_string().len() + 12;
    let mine = (s(p, "kind") == "over").then(|| json!([p["tag"], p["note"]]));
    let owed: Vec<(String, i64)> = app.store.read(|c| Ok(c.prepare_cached("SELECT tag, note FROM push_notes WHERE dev = ?1 AND over_at IS NOT NULL AND tag != ?2 ORDER BY over_at DESC")?.query_map([&dev, s(p, "tag")], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)).unwrap_or_default();
    let mut list: Vec<Value> = mine.into_iter().collect();
    let (mut tags, owes): (Vec<String>, bool) = (Vec::new(), !owed.is_empty());
    for (tag, note) in owed {
        let x = json!([tag, note]);
        size += x.to_string().len() + 1;
        if size > TEXT_MAX { break }
        list.push(x);
        tags.push(tag);
    }
    // (nothing is written for a device that is owed nothing: the store is slow to write, and the next device waits)
    if owes { let _ = app.store.tx(|c| { c.execute("UPDATE push_notes SET carried = NULL WHERE dev = ?1", [&dev])?; for t in &tags { c.execute("UPDATE push_notes SET carried = ?3 WHERE dev = ?1 AND tag = ?2", params![dev, t, p["note"].as_i64()])?; } Ok(()) }); }
    if !list.is_empty() { v["over"] = json!(list); }
    let v = v.to_string();
    #[cfg(test)]
    app.push.texts.lock().unwrap().push((d.endpoint.clone(), serde_json::from_str(&v).unwrap()));
    Some(v)
}
/// Notification `p` was taken by device `d`: what is over there it has heard of with it, and it stands there now. (`settled` — there was nothing to read behind it as it went: it stands as one of
/// before does, and nothing ends it.) One with a `topic` may wait at the push service for a phone that is off, and the next one of that topic takes its place there with every word in it: what it carried goes with the next push again, until one goes that nothing takes the place of.
pub(crate) fn went(app: &App, p: &Value, d: &Sub, settled: bool) {
    let (note, now) = (p["note"].as_i64().unwrap_or(0), now_ms());
    // (what it is about, and no more: its words are nobody's here)
    let data: serde_json::Map<String, Value> = ["kind", "tag", "project", "id", "request_id", "room", "flow", "run", "step", "asked", "other", "url", "keep"].iter().filter_map(|k| Some((k.to_string(), p.get(*k)?.clone()))).collect();
    let done = app.store.tx(|c| {
        let dev = dev_of(&d.endpoint);
        if topic(p).is_none() { c.execute("DELETE FROM push_notes WHERE dev = ?1 AND carried = ?2", params![dev, note])?; }
        if goes(p) {
            c.execute("DELETE FROM push_notes WHERE dev = ?1 AND tag = ?2", params![dev, s(p, "tag")])?;
            if !settled { c.execute("INSERT INTO push_notes (dev, tag, note, data, at) VALUES (?1,?2,?3,?4,?5)", params![dev, s(p, "tag"), note, Value::Object(data).to_string(), now])?; }
        }
        c.execute("DELETE FROM push_notes WHERE at < ?1", [now - KEEP_MS])?;
        Ok(())
    });
    if let Err(e) = done { tracing::warn!("push: what stands on the devices was not recorded: {e:#}"); }
    // (it may be over since)
    if goes(p) && !settled { look(app); }
}

/// What stands on the devices is looked through: what is over is told to the windows that are open now, and the rest hears of it later.
pub(crate) fn look(app: &App) {
    let all: Vec<(String, i64, String)> = app.store.read(|c| Ok(c.prepare_cached("SELECT DISTINCT tag, note, data FROM push_notes WHERE over_at IS NULL")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?)).unwrap_or_default();
    let gone: Vec<(String, i64)> = all.into_iter().filter(|x| serde_json::from_str::<Value>(&x.2).is_ok_and(|p| over(app, &p))).map(|x| (x.0, x.1)).collect();
    if gone.is_empty() { return }
    let now = now_ms();
    let done = app.store.tx(|c| { for (tag, note) in &gone { c.execute("UPDATE push_notes SET over_at = ?3 WHERE tag = ?1 AND note = ?2 AND over_at IS NULL", params![tag, note, now])?; } Ok(()) });
    if let Err(e) = done { tracing::warn!("push: what was taken off the devices was not recorded: {e:#}"); return }
    app.hub.notes_over(json!(gone));
    app.push.notes.wake.notify_one();
}

/// What is over and stands on a device, by its number there and what it is about: nothing was sent to close it yet.
type Due = (String, String, i64, String);
pub(crate) fn due(app: &App) -> Vec<Due> { app.store.read(|c| Ok(c.prepare("SELECT dev, tag, note, data FROM push_notes WHERE over_at IS NOT NULL AND tried = 0 ORDER BY over_at, note")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?)).unwrap_or_default() }
/// The requests of these that stand there still, `WINDOW` later: each is closed by a push of its own, once — one that did not go is carried by the next push. The devices are asked side by side: one whose push service takes its time holds up no other.
pub(crate) async fn close(app: &App, due: Vec<Due>) {
    let _ = app.store.tx(|c| { for (dev, tag, note, _) in &due { c.execute("UPDATE push_notes SET tried = 1 WHERE dev = ?1 AND tag = ?2 AND note = ?3", params![dev, tag, note])?; } Ok(()) });
    let mut of: std::collections::BTreeMap<String, Vec<Due>> = Default::default();
    for x in due { of.entry(x.0.clone()).or_default().push(x); }
    futures_util::future::join_all(of.into_values().map(|l| close_there(app, l))).await;
}
/// … of one device.
async fn close_there(app: &App, due: Vec<Due>) {
    let subs = crate::push::subs(&app.store);
    for (dev, tag, note, data) in due {
        let Ok(p) = serde_json::from_str::<Value>(&data) else { continue };
        let Some(d) = subs.iter().find(|d| dev_of(&d.endpoint) == dev).filter(|d| d.closes && asks(&p) && silent_ok(&d.endpoint)) else { continue };
        // (carried by another push meanwhile, or the device has said that it is gone)
        if !stands(app, &dev, &tag, note) { continue }
        let mut end = json!({ "kind": "over", "title": t!("Decided on another device"), "body": about(app, &p), "tag": tag, "note": note, "url": p["url"], "badge": crate::push::waiting(app) });
        if p["keep"] == json!(true) || matches!(s(&p, "kind"), "flow_ask" | "room_ask") { end["keep"] = json!(true); }
        let r = crate::push::send_each(&app.http, &app.store, &end, Some(&d.endpoint), &|d| text(app, &end, d, true), &|d| {
            went(app, &end, d, true);
            let _ = app.store.tx(|c| Ok(c.execute("DELETE FROM push_notes WHERE dev = ?1 AND tag = ?2 AND note = ?3", params![dev, tag, note])?));
        }).await;
        if !r.errors.is_empty() { tracing::debug!("push: {}", r.errors.join("; ")); }
    }
}
fn stands(app: &App, dev: &str, tag: &str, note: i64) -> bool { app.store.read(|c| Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM push_notes WHERE dev = ?1 AND tag = ?2 AND note = ?3)", params![dev, tag, note], |r| r.get(0))?)).unwrap_or(false) }
/// What a request was about, for the quiet notification that may stand in its place: the name of the chat, of the room, of the workflow — never what was asked.
fn about(app: &App, p: &Value) -> String {
    let name = match s(p, "kind") {
        "permission" => app.hub.record_of(s(p, "project"), s(p, "id")).map(|r| s(&r, "label").to_string()).filter(|t| !t.is_empty()).or_else(|| app.hub.record_of(s(p, "project"), s(p, "id")).map(|r| s(&r, "title").to_string())),
        "room_ask" => app.store.read(|c| Ok(crate::rooms::room(c, s(p, "room"))?.map(|r| r.name))).ok().flatten(),
        "flow_ask" => app.store.read(|c| Ok(crate::flows::flow_of(c, s(p, "flow"))?.map(|f| f.name))).ok().flatten(),
        "ask" => s(p, "tag").strip_prefix("ask-").and_then(|t| t.rsplit_once('-')).and_then(|(b, _)| crate::bots::one(app, b).ok()).map(|b| b.name),
        _ => None,
    };
    crate::botitems::line(&name.unwrap_or_default(), 80)
}
/// The task that closes them (main.rs).
pub fn start(app: Arc<App>) {
    // (what a service that went has left to be told)
    app.push.notes.wake.notify_one();
    tokio::spawn(async move {
        loop {
            app.push.notes.wake.notified().await;
            let now = due(&app);
            tokio::time::sleep(WINDOW).await;
            // (side by side with what is over next; what is taken here is `tried` by then)
            let app = app.clone();
            tokio::spawn(async move { close(&app, now).await });
        }
    });
}

/// `POST /agents/api/push/notes {endpoint?, closes?, shown?, gone?}` — a device says what of ours stands there. `closes` — its worker knows how to close; `shown` — everything that stands there now,
/// as the notifications have it: the answer names those whose thing is over (`pressed` of one: a button under it was, and it is asked about that very request); `gone` — `[[tag, note]]`: closed there, by the owner's hand or by the app.
pub async fn notes(State(app): State<Arc<App>>, Json(b): Json<Value>) -> Json<Value> {
    let list = |k: &str| b.get(k).and_then(|l| l.as_array()).map(|l| l.iter().take(200).cloned().collect::<Vec<_>>());
    let of = |x: &Value| (x[0].as_str().unwrap_or("").to_string(), x[1].as_i64().unwrap_or(i64::MAX));
    let (gone, shown) = (list("gone").unwrap_or_default(), list("shown"));
    let out: Vec<Value> = shown.iter().flatten().filter(|p| !s(p, "tag").is_empty() && (s(p, "kind") == "over" || goes(p) && over(&app, p))).map(|p| json!([p["tag"], p["note"]])).collect();
    if let Some(d) = b.get("endpoint").and_then(|e| e.as_str()).and_then(|e| crate::push::subs(&app.store).into_iter().find(|d| d.endpoint == e)) {
        if b.get("closes") == Some(&json!(true)) && !d.closes { crate::push::closes(&app.store, &d.endpoint); }
        let (dev, old) = (dev_of(&d.endpoint), now_ms() - FRESH_MS);
        let _ = app.store.tx(|c| {
            for x in gone.iter().chain(&out) { let (tag, note) = of(x); c.execute("DELETE FROM push_notes WHERE dev = ?1 AND tag = ?2 AND note <= ?3", params![dev, tag, note])?; }
            // (what the owner has put away himself is there no more: nothing is to be closed)
            if let Some(l) = &shown {
                let tags: Vec<String> = c.prepare("SELECT tag FROM push_notes WHERE dev = ?1 AND at < ?2")?.query_map(params![dev, old], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
                for t in tags.iter().filter(|t| !l.iter().any(|p| s(p, "tag") == t.as_str())) { c.execute("DELETE FROM push_notes WHERE dev = ?1 AND tag = ?2", params![dev, t])?; }
            }
            Ok(())
        });
    }
    Json(json!({ "over": out }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::tests::{app_over, reopen};
    use crate::push::tests::{fake_sub, mock_push};
    use crate::push::{self, upsert};
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// A workspace with two chats at work — `c1` asks for things, `c2` answers —, and a push service the devices are subscribed at.
    struct World { app: Arc<App>, asks: Arc<Mutex<Vec<String>>>, seen: Arc<Mutex<Vec<(String, HashMap<String, String>, usize)>>>, base: String, looks: AtomicI64, dir: std::path::PathBuf }
    impl World {
        async fn new() -> World {
            let asks: Arc<Mutex<Vec<String>>> = Default::default();
            let there = asks.clone();
            let (app, dir) = app_over(axum::Router::new().route("/api/projects/ws/sessions/c1", axum::routing::get(move || { let l: Vec<Value> = there.lock().unwrap().iter().map(|r| json!({ "request_id": r, "tool_name": "Bash", "input": { "command": "make deploy" } })).collect(); async move { Json(json!({ "pending": l })) } }))).await;
            let seen: Arc<Mutex<Vec<_>>> = Default::default();
            let w = World { base: mock_push(seen.clone()).await, app, asks, seen, looks: AtomicI64::new(0), dir };
            w.up().await;
            w
        }
        /// The service begins: the list of the workspaces, their frames, the first count, which only remembers.
        async fn up(&self) {
            self.app.hub.derive_by_hand();
            self.app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [], "ptys": [] })]);
            crate::readmarks::serve(&self.app);
            if self.looks.load(Ordering::SeqCst) == 0 { self.now(&[], 0); self.count().await; }
        }
        fn device(&self, name: &str, closes: bool) -> String {
            let e = format!("{}/201?{name}", self.base);
            upsert(&self.app.store, fake_sub(&e)).unwrap();
            if closes { push::closes(&self.app.store, &e); }
            e
        }
        /// The workspace says how it is: what waits for the owner in `c1`, how many answers `c2` has had, what it is doing, how many of its turns ended (`loud` — one he has stopped is no answer).
        fn now_as(&self, asks: &[&str], answers: i64, st: &str, loud: i64) {
            *self.asks.lock().unwrap() = asks.iter().map(|a| a.to_string()).collect();
            let n = 100 + self.looks.fetch_add(1, Ordering::SeqCst);
            let list = json!([
                { "id": "c1", "title": "Build", "agent": "claude", "status": if asks.is_empty() { "working" } else { "waiting" }, "alive": true, "pending": asks.len(), "last_seq": n, "updated_at": 1_790_000_000, "loud_ends": 0, "answers": { "n": 0, "seq": 0, "at": 0 } },
                { "id": "c2", "title": "Login", "agent": "claude", "status": st, "alive": true, "pending": 0, "last_seq": n, "updated_at": 1_790_000_000, "loud_ends": loud, "answers": { "n": answers, "seq": answers * 10, "at": 1_790_000_000_000i64 } }]);
            crate::hub::take_in(&self.app, "ws", &json!({ "kind": "snapshot", "sessions": list, "ptys": [] }).to_string(), &mut None);
        }
        fn now(&self, asks: &[&str], answers: i64) { self.now_as(asks, answers, "working", answers) }
        /// "Inbox" are counted, and what is new goes to the devices.
        async fn count(&self) { crate::hub::derive_within(self.app.clone()).await }
        /// The two seconds are over.
        async fn closes(&self) -> Vec<(String, Value)> { close(&self.app, due(&self.app)).await; self.went() }
        /// What has gone since it was asked last: to which device, in which words.
        fn went(&self) -> Vec<(String, Value)> { std::mem::take(&mut *self.app.push.texts.lock().unwrap()).into_iter().map(|(e, v)| (e.rsplit('?').next().unwrap().to_string(), v)).collect() }
        async fn asked(&self, asks: &[&str], answers: i64) -> Vec<(String, Value)> { self.now(asks, answers); self.count().await; self.went() }
        async fn says(&self, b: Value) -> Value { notes(State(self.app.clone()), Json(b)).await.0["over"].clone() }
        fn rows(&self) -> Vec<String> { self.app.store.read(|c| Ok(c.prepare("SELECT tag FROM push_notes ORDER BY dev, tag")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)).unwrap() }
    }
    impl Drop for World { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); } }
    /// Of each push: the device, what kind it is, what is over in it.
    fn short(went: &[(String, Value)]) -> Vec<(&str, &str, Value)> { went.iter().map(|(d, v)| (d.as_str(), v["kind"].as_str().unwrap(), v.get("over").cloned().unwrap_or(Value::Null))).collect() }
    /// What the open windows have heard to be over.
    fn heard(rx: &mut tokio::sync::broadcast::Receiver<Value>) -> Vec<Value> { let mut out = vec![]; while let Ok(f) = rx.try_recv() { if f["kind"] == "notes_over" { out.push(f["over"].clone()); } } out }

    /// The notification of an answer he has heard in a conversation by voice goes, as that of one he has read: from the windows that are open at once, from the rest with the next push. That of a request stays, in a chat he has heard as
    /// well: nothing said aloud allows anything.
    #[tokio::test]
    async fn what_he_has_heard_is_over_and_a_request_is_not() {
        let w = World::new().await;
        w.device("phone", true);
        let went = w.asked(&["r1"], 1).await;
        assert_eq!(went.iter().map(|(_, v)| v["tag"].as_str().unwrap()).collect::<Vec<_>>(), ["perm-c1", "done-c2"]);
        let gone = json!([["done-c2", went[1].1["note"]]]);
        let chat = |id: &str, st: &str, asks: usize| json!({ "id": id, "title": id, "agent": "claude", "status": st, "alive": true, "pending": asks, "last_seq": 300, "updated_at": 1_790_000_000, "loud_ends": 1, "answers": { "n": 1, "seq": 10, "at": 1_790_000_000_000i64 }, "heard": { "first": 1, "n": 1, "seq": 10 } });
        let mut frames = w.app.hub.frames();
        crate::hub::take_in(&w.app, "ws", &json!({ "kind": "snapshot", "sessions": [chat("c1", "waiting", 1), chat("c2", "idle", 0)], "ptys": [] }).to_string(), &mut None);
        assert_eq!((heard(&mut frames), w.closes().await), (vec![gone.clone()], vec![]));
        w.count().await;
        crate::push::server(&w.app, json!({ "kind": "server", "title": "x", "body": "y", "tag": "srv-1" })).await;
        assert_eq!((short(&w.went()), w.rows()), (vec![("phone", "server", gone)], vec!["perm-c1".to_string()]));
    }

    /// A request goes to every device, with its number. It is answered: the open windows hear it by the workspace's own frame, before "Inbox" are counted; two seconds
    /// later the device whose worker knows how to close gets a push for that alone — once, under the topic of the request, with the name of the chat and nothing of
    /// what was asked. One whose worker does not know hears of it with the next push that goes there anyway, once; one that was not there when it went hears nothing.
    #[tokio::test]
    async fn an_answered_request_is_closed_where_it_went() {
        let w = World::new().await;
        (w.device("phone", true), w.device("pc", false));
        let went = w.asked(&["r1"], 0).await;
        assert_eq!(short(&went), [("phone", "permission", Value::Null), ("pc", "permission", Value::Null)]);
        let note = went[0].1["note"].clone();
        assert!(note.as_i64().unwrap() > 0 && went[1].1["note"] == note && went[0].1["tag"] == "perm-c1", "{went:?}");
        w.device("late", true);
        look(&w.app);
        assert_eq!(w.closes().await, [], "it waits still");
        let mut frames = w.app.hub.frames();
        w.now(&[], 0);
        assert_eq!(heard(&mut frames), [json!([["perm-c1", note]])]);
        let mut closed = w.closes().await;
        // (the number on the icon is a test of its own)
        closed[0].1.as_object_mut().unwrap().remove("badge");
        assert_eq!(closed, [("phone".to_string(), json!({ "kind": "over", "title": "Decided on another device", "body": "Build", "tag": "perm-c1", "note": note, "url": "/agents/?open=ws/c1", "over": [["perm-c1", note]] }))]);
        let topics: Vec<Option<String>> = w.seen.lock().unwrap().iter().map(|x| x.1.get("topic").cloned()).collect();
        assert!(topics.len() == 3 && topics[0].as_ref().is_some_and(|t| t.len() <= 32) && topics.iter().all(|t| *t == topics[0]), "{topics:?}");
        assert_eq!(w.closes().await, []);
        assert_eq!(short(&w.asked(&[], 1).await), [("phone", "done", Value::Null), ("pc", "done", json!([["perm-c1", note]])), ("late", "done", Value::Null)]);
        assert!(w.seen.lock().unwrap().last().unwrap().1.get("topic").is_none(), "an answer does not take the place of another one");
        assert_eq!(short(&w.asked(&[], 2).await), [("phone", "done", Value::Null), ("pc", "done", Value::Null), ("late", "done", Value::Null)]);
        assert!(heard(&mut frames).is_empty());
    }

    /// What is over before it goes does not go: answered between the count of "Inbox" and the push, or while the device before this one takes its time.
    #[tokio::test]
    async fn what_is_over_does_not_go() {
        let w = World::new().await;
        w.device("phone", true);
        w.now(&["r1"], 0);
        let then = w.app.hub.snapshot()["projects"].as_array().unwrap().clone();
        let inbox = json!({ "waiting": [{ "project": "ws", "session": then[0]["sessions"][0], "pending": [{ "request_id": "r1", "tool_name": "Bash", "input": { "command": "make" } }] }] });
        w.now(&[], 0);
        push::on_snapshot(&w.app, &then, &json!({ "cost_usd": 0.0 }), &inbox).await;
        assert_eq!((w.app.push.sent.lock().unwrap().len(), w.went()), (1, vec![]));
        // the second device is slow, and the owner answers meanwhile
        let (came, go) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
        let (c2, g2) = (came.clone(), go.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let slow = format!("http://{}/slow?tv", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, axum::Router::new().route("/slow", axum::routing::post(move || { let (c, g) = (c2.clone(), g2.clone()); async move { c.notify_one(); g.notified().await; axum::http::StatusCode::CREATED } }))).await.unwrap(); });
        upsert(&w.app.store, fake_sub(&slow)).unwrap();
        w.device("pc", true);
        w.now(&["r2"], 0);
        let count = tokio::spawn(crate::hub::derive_within(w.app.clone()));
        came.notified().await;
        w.now(&[], 0);
        go.notify_one();
        count.await.unwrap();
        assert_eq!(w.went().iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["phone", "tv"]);
        // … and where it went it is over
        assert_eq!(short(&w.closes().await).iter().map(|x| (x.0, x.1)).collect::<Vec<_>>(), [("phone", "over")]);
    }

    /// The device says what became of it there: closed by an open window, or by his hand while it waits still — no push is made for it —, or put away with nobody there to tell: known from the list of what
    /// stands there, but for one that may be on its way still. That list is answered with what of it is over, by what each notification tells of: one of a service of before too, which has no number.
    #[tokio::test]
    async fn a_device_says_what_stands_there() {
        let w = World::new().await;
        let phone = w.device("phone", false);
        assert_eq!(w.says(json!({ "endpoint": phone, "closes": true })).await, json!([]));
        assert!(push::subs(&w.app.store)[0].closes);
        let note = w.asked(&["r1"], 0).await[0].1["note"].clone();
        w.now(&[], 0);
        w.says(json!({ "endpoint": phone, "gone": [["perm-c1", note]] })).await;
        assert_eq!(w.closes().await, []);
        let note = w.asked(&["r2"], 0).await[0].1["note"].clone();
        w.says(json!({ "endpoint": phone, "gone": [["perm-c1", note]] })).await;
        w.now(&[], 0);
        assert_eq!(w.closes().await, []);
        w.asked(&["r3"], 0).await;
        w.says(json!({ "endpoint": phone, "shown": [] })).await;
        assert_eq!(w.rows(), ["perm-c1"], "it has just gone there");
        w.app.store.tx(|c| Ok(c.execute("UPDATE push_notes SET at = at - 2 * ?1", [FRESH_MS])?)).unwrap();
        w.says(json!({ "endpoint": phone, "shown": [] })).await;
        assert!(w.rows().is_empty());
        let went = w.asked(&["r4"], 1).await;
        let done = went.iter().find(|x| x.1["kind"] == "done").unwrap().1["note"].clone();
        let mut shown: Vec<Value> = went.into_iter().map(|x| x.1).collect();
        shown.extend([json!({ "kind": "permission", "tag": "perm-c9", "project": "ws", "id": "c9", "request_id": "r9" }), json!({ "kind": "over", "tag": "perm-c8", "note": 5 }), json!({ "kind": "test", "tag": "test" })]);
        assert_eq!(w.says(json!({ "endpoint": phone, "shown": shown })).await, json!([["perm-c9", null], ["perm-c8", 5]]));
        crate::readmarks::wrote(&w.app, "ws", "c2", None);
        assert_eq!(w.says(json!({ "shown": shown })).await, json!([["done-c2", done], ["perm-c9", null], ["perm-c8", 5]]));
    }

    /// A new request under the tag of one that is over takes its place on the device: the old one closes nothing there, and the new one goes when it is over itself.
    #[tokio::test]
    async fn a_newer_notification_keeps_the_tag() {
        let w = World::new().await;
        w.device("phone", true);
        let one = w.asked(&["r1"], 0).await[0].1["note"].clone();
        let mut frames = w.app.hub.frames();
        let went = w.asked(&["r2"], 0).await;
        let two = went[0].1["note"].clone();
        assert!(short(&went) == [("phone", "permission", Value::Null)] && two.as_i64() > one.as_i64(), "{went:?}");
        assert_eq!((heard(&mut frames), w.closes().await), (vec![json!([["perm-c1", one]])], vec![]));
        w.now(&[], 0);
        assert_eq!(short(&w.closes().await), [("phone", "over", json!([["perm-c1", two]]))]);
    }

    /// "The answer is ready" of an answer that was read goes with an open window or the next push that goes there, never by one of its own; read before it went, it does not go. A turn he has stopped himself is no
    /// answer and makes no push either; the word that the answer before it was read still waits for the next one.
    #[tokio::test]
    async fn a_read_answer_makes_no_push_of_its_own() {
        let w = World::new().await;
        w.device("phone", true);
        let note = w.asked(&[], 1).await[0].1["note"].clone();
        let mut frames = w.app.hub.frames();
        let read = async |n: i64| { let _ = crate::readmarks::post(State(w.app.clone()), Json(json!({ "marks": [{ "key": "c:ws/c2", "n": n, "seq": n * 10 }] }))).await; };
        read(1).await;
        assert_eq!((heard(&mut frames), w.closes().await), (vec![json!([["done-c2", note]])], vec![]));
        assert_eq!(short(&w.asked(&["r1"], 1).await), [("phone", "permission", json!([["done-c2", note]]))]);
        // on the screen of the computer when it came
        w.now(&["r1"], 2);
        read(2).await;
        w.count().await;
        assert_eq!(w.went(), []);
        for (st, loud) in [("idle", 2), ("working", 2), ("idle", 3)] { w.now_as(&["r1"], 2, st, loud); w.count().await; }
        assert_eq!((short(&w.went()), heard(&mut frames), w.rows()), (vec![], vec![], vec!["done-c2".to_string(), "perm-c1".to_string()]));
    }

    /// The service goes between the end of a request and the push that tells of it, or before it has seen the end: the next one says it. The numbers go on from the last one, whatever the clock says.
    #[tokio::test]
    async fn a_restart_loses_no_end() {
        let mut w = World::new().await;
        w.device("phone", true);
        let one = w.asked(&["r1"], 0).await[0].1["note"].clone();
        w.now(&[], 0);
        w.app = reopen(&w.app); w.up().await;
        assert_eq!(short(&w.closes().await), [("phone", "over", json!([["perm-c1", one]]))]);
        w.now(&[], 0); w.count().await;
        let two = w.asked(&["r2"], 0).await[0].1["note"].clone();
        let late = two.as_i64().unwrap() + 86_400_000;
        w.app.store.tx(|c| Ok(c.execute("UPDATE push_notes SET note = ?1", [late])?)).unwrap();
        w.app = reopen(&w.app); w.up().await;
        w.now(&["r2"], 0); w.count().await;
        assert_eq!(w.asked(&["r3"], 0).await[0].1["note"], late + 1, "a day before the last one, by the clock");
        w.app = reopen(&w.app); w.up().await;
        w.now(&[], 0); w.count().await;
        assert_eq!(short(&w.closes().await), [("phone", "over", json!([["perm-c1", late + 1]]))]);
    }

    /// Safari takes the leave to push away for one that shows nothing, Firefox counts it: nothing goes there to close alone.
    #[tokio::test]
    async fn which_services_forgive_a_push_that_shows_nothing() {
        for (e, ok) in [("https://web.push.apple.com/QGi", false), ("https://updates.push.services.mozilla.com/wpush/v2/gAAA", false), ("https://WEB.PUSH.APPLE.COM/x", false), ("https://fcm.googleapis.com/fcm/send/x", true), ("https://notpush.apple.com.example/x", true), ("https://web.push.apple.com.example/x", true)] { assert_eq!(silent_ok(e), ok, "{e}"); }
        let w = World::new().await;
        let apple = "https://web.push.apple.com/tablet?tablet";
        upsert(&w.app.store, fake_sub(apple)).unwrap();
        push::closes(&w.app.store, apple);
        w.now(&["r1"], 0);
        went(&w.app, &json!({ "kind": "permission", "tag": "perm-c1", "note": 7, "project": "ws", "id": "c1", "request_id": "r1" }), push::subs(&w.app.store).iter().find(|d| d.endpoint == apple).unwrap(), false);
        w.now(&[], 0);
        assert_eq!(due(&w.app).len(), 1);
        assert_eq!(w.closes().await, []);
        assert_eq!(w.rows(), ["perm-c1"], "the next push that goes there carries it");
    }

    /// Much is over at once: a push carries as much of it as its service takes, the next ones the rest.
    #[tokio::test]
    async fn what_does_not_fit_goes_with_the_next_push() {
        let w = World::new().await;
        let phone = w.device("phone", false);
        w.app.store.tx(|c| { for i in 0..150 { c.execute("INSERT INTO push_notes (dev, tag, note, data, at, over_at) VALUES (?1, ?2, ?3, '{}', ?4, ?4)", params![dev_of(&phone), format!("done-5e550{i:03}-0000-4000-8000-000000000000"), i, now_ms()])?; } Ok(()) }).unwrap();
        let mut told = std::collections::HashSet::new();
        for n in 1..=5 {
            let went = w.asked(&[], n).await;
            assert!(went[0].1.to_string().len() < TEXT_MAX + 200, "{}", went[0].1.to_string().len());
            for x in went[0].1["over"].as_array().into_iter().flatten() { assert!(told.insert(x[0].as_str().unwrap().to_string()), "{x} twice"); }
            if n < 3 { assert!(told.len() < 150 && told.len() >= 30 * n as usize, "{}", told.len()); }
        }
        assert_eq!(told.len(), 150);
    }

    /// Two requests wait in one chat at once — the agent and its subagent, two commands side by side —, and stand on the device as one: the later one took the place of the first. One of them is answered on the computer: the chat waits
    /// for him still, and its notification stands. With the last of them it goes.
    #[tokio::test]
    async fn a_chat_that_waits_still_keeps_its_notification() {
        for (first, left) in [("r2", "r1"), ("r1", "r2")] {
            let w = World::new().await;
            w.device("phone", true);
            let went = w.asked(&["r1", "r2"], 0).await;
            assert_eq!(short(&went), [("phone", "permission", Value::Null), ("phone", "permission", Value::Null)]);
            let mut frames = w.app.hub.frames();
            w.now(&[left], 0);
            w.count().await;
            assert_eq!((heard(&mut frames), w.closes().await, w.rows()), (vec![], vec![], vec!["perm-c1".to_string()]), "{first} is answered, {left} waits");
            // (… a button pressed under it asks about that request alone, and the app that looks through what stands there leaves it)
            let of = |rid: &str, pressed: bool| json!({ "kind": "permission", "tag": "perm-c1", "note": 5, "project": "ws", "id": "c1", "request_id": rid, "pressed": pressed });
            for (rid, pressed, over) in [(first, true, true), (left, true, false), (first, false, false)] { assert_eq!(w.says(json!({ "shown": [of(rid, pressed)] })).await.as_array().unwrap().len() == 1, over, "{rid} {pressed}"); }
            w.now(&[], 0);
            assert_eq!(short(&w.closes().await), [("phone", "over", json!([["perm-c1", went[1].1["note"]]]))]);
        }
    }

    /// A push service that does not answer holds the count of "Inbox" up until its time is over, and the rest of it is cut off: what the phone has taken by then is known all the same, and goes from it when its request is answered.
    #[tokio::test]
    async fn what_a_device_has_taken_is_known_though_the_next_one_never_answers() {
        let w = World::new().await;
        w.device("phone", true);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let silent = format!("http://{}/slow?tv", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, axum::Router::new().route("/slow", axum::routing::post(|| async { std::future::pending::<axum::http::StatusCode>().await }))).await.unwrap(); });
        upsert(&w.app.store, fake_sub(&silent)).unwrap();
        w.app.hub.budgets_for_tests(Duration::from_secs(1), Duration::from_millis(800));
        w.now(&["r1"], 0);
        w.count().await;
        assert_eq!(w.went().iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["phone", "tv"]);
        w.now(&[], 0);
        look(&w.app);
        assert_eq!(short(&w.closes().await).iter().map(|x| (x.0, x.1)).collect::<Vec<_>>(), [("phone", "over")]);
    }

    /// A push waits at its service for a phone that is off, and the next one under the same `Topic` takes its place there: the words of what is over that it carried are lost with it, so the one that takes its place says them again.
    #[tokio::test]
    async fn what_a_replaced_push_carried_is_said_again() {
        let w = World::new().await;
        w.device("phone", true);
        let done = w.asked(&[], 1).await[0].1["note"].clone();
        let _ = crate::readmarks::post(State(w.app.clone()), Json(json!({ "marks": [{ "key": "c:ws/c2", "n": 1, "seq": 10 }] }))).await;
        // (the phone is off from here on)
        let went = w.asked(&["r1"], 1).await;
        assert_eq!(short(&went), [("phone", "permission", json!([["done-c2", done]]))]);
        w.now(&[], 1);
        let over = w.closes().await;
        let topics: Vec<Option<String>> = w.seen.lock().unwrap().iter().map(|x| x.1.get("topic").cloned()).collect();
        assert!(over.len() == 1 && topics.len() == 3 && topics[1].is_some() && topics[1] == topics[2], "{topics:?}");
        // it is on again: of the two its push service has kept the last
        assert!(over[0].1["over"].as_array().unwrap().contains(&json!(["done-c2", done])), "“the answer is ready” of the chat he has read stands there for good: {}", over[0].1);
        // … and what it has heard it is not told once more
        assert_eq!(short(&w.asked(&[], 2).await).iter().map(|x| x.2.clone()).collect::<Vec<_>>(), [Value::Null]);
    }

    /// The number on the icon of the app is what waits for him: it goes with the notification of the last request, on a phone where the app is shut too.
    #[tokio::test]
    async fn the_number_on_the_icon_goes_with_the_request() {
        let w = World::new().await;
        w.device("phone", true);
        assert_eq!(w.asked(&["r1"], 0).await[0].1["badge"], 1);
        w.now(&[], 0);
        w.count().await;
        assert_eq!(w.closes().await[0].1["badge"], 0);
        // … and says what waits besides, as the app counts it: here a room that stands
        use crate::rooms::{self, Member, Room};
        let r = Room { id: "rm_1".into(), workspace: "ws".into(), name: "Release".into(), lead: "a1b2c3d4e5f6".into(), created_at: 1, updated_at: 1, members: vec![Member { bot: "a1b2c3d4e5f6".into(), ..Default::default() }], ..Default::default() };
        w.app.store.tx(|c| { rooms::insert(c, &r, "rid1")?; c.execute("INSERT INTO room_requests (id, room, state, why, round, hands, most, own, closed, held, created_at) VALUES (1, 'rm_1', 'limit', 'hands', 1, 8, 8, '[]', '[]', '[]', 0)", [])?; Ok(()) }).unwrap();
        w.asked(&["r2"], 0).await;
        w.now(&[], 0);
        w.count().await;
        assert_eq!(w.closes().await[0].1["badge"], 1);
    }

    /// A device whose push service is slow holds up nobody else: the request goes from the phone two seconds later whatever the other device is at.
    #[tokio::test]
    async fn a_slow_device_does_not_hold_up_the_closing_on_another() {
        let w = World::new().await;
        let (came, l) = (Arc::new(tokio::sync::Notify::new()), tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap());
        let (c2, slow, n) = (came.clone(), format!("http://{}/slow?tv", l.local_addr().unwrap()), Arc::new(AtomicI64::new(0)));
        // (it takes the request, and never says a word of the next one)
        tokio::spawn(async move { axum::serve(l, axum::Router::new().route("/slow", axum::routing::post(move || { let (c, n) = (c2.clone(), n.clone()); async move { if n.fetch_add(1, Ordering::SeqCst) > 0 { c.notify_one(); std::future::pending::<()>().await; } axum::http::StatusCode::CREATED } }))).await.unwrap(); });
        upsert(&w.app.store, fake_sub(&slow)).unwrap();
        push::closes(&w.app.store, &slow);
        w.device("phone", true);
        w.asked(&["r1"], 0).await;
        w.now(&[], 0);
        let (app, now) = (w.app.clone(), due(&w.app));
        assert_eq!(now.len(), 2);
        // (whichever of them is the first)
        for turn in [0, 1] {
            let (app, mut now) = (app.clone(), now.clone());
            now.sort_by_key(|x| (x.0 == dev_of(&slow)) == (turn == 1));
            w.app.store.tx(|c| Ok(c.execute("UPDATE push_notes SET tried = 0", [])?)).unwrap();
            let task = tokio::spawn(async move { close(&app, now).await });
            came.notified().await;
            let seen = crate::flowrig::live::until(3, || w.app.push.texts.lock().unwrap().iter().any(|t| t.0.ends_with("?phone")).then_some(())).await;
            task.abort();
            assert!(seen.is_some(), "the phone waits for the other device ({turn})");
            w.went();
        }
    }

    /// Lives by chance of what stands on a phone: requests come, one or two at once, and are answered elsewhere; answers come and are read elsewhere; the phone is off at times, and of the pushes that wait for it its push service keeps the last of each `Topic`; the
    /// service is started anew; he swipes a notification away. While a request of a chat waits that the phone was told of, it says so there. In the end everything is answered and read, and the next push that tells of something else leaves nothing of it there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lives_of_what_stands_there_by_chance() {
        struct Rng(u64);
        impl Rng { fn below(&mut self, n: u64) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 % n } }
        /// the phone: what stands there, by its tag; the pushes that wait for it while it is off
        #[derive(Default)]
        struct Phone { stands: HashMap<String, Value>, off: bool, waits: Vec<Value> }
        impl Phone {
            // (sw-extra.js: what is over goes first; a push made for that alone shows nothing, or a quiet one that closes itself with the next word)
            fn hears(&mut self, v: &Value) {
                for x in v["over"].as_array().into_iter().flatten() { if self.stands.get(s0(x)).is_some_and(|n| n["note"].as_i64() <= x[1].as_i64()) { self.stands.remove(s0(x)); } }
                if v["kind"] != "over" { self.stands.insert(s(v, "tag").into(), v.clone()); }
            }
            fn takes(&mut self, v: Value) { if !self.off { return self.hears(&v) } if let Some(t) = topic(&v) { self.waits.retain(|w| topic(w).as_ref() != Some(&t)); } self.waits.push(v); }
            fn on(&mut self) { self.off = false; for v in std::mem::take(&mut self.waits) { self.hears(&v); } }
        }
        fn s0(x: &Value) -> &str { x[0].as_str().unwrap_or("") }
        let lives: u64 = std::env::var("LIVES").ok().and_then(|n| n.parse().ok()).unwrap_or(12);
        for seed in 1..=lives {
            let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut w = World::new().await;
            let phone = w.device("phone", true);
            w.device("pc", false);
            let (mut p, mut asks, mut n, mut answers, mut log) = (Phone::default(), Vec::<String>::new(), 0, 0i64, Vec::<String>::new());
            // (what he has put away himself is not looked for there: what went since is)
            let mut since = 0;
            for step in 0..60 {
                match r.below(12) {
                    0..=2 if asks.len() < 2 => { for _ in 0..=r.below(2) { n += 1; asks.push(format!("r{n}")); } log.push(format!("{step} asks {asks:?}")); }
                    3..=4 if !asks.is_empty() => { let i = r.below(asks.len() as u64) as usize; log.push(format!("{step} {} is answered", asks.remove(i))); }
                    5..=6 => { answers += 1; log.push(format!("{step} answer {answers}")); }
                    7 => { let _ = crate::readmarks::post(State(w.app.clone()), Json(json!({ "marks": [{ "key": "c:ws/c2", "n": answers, "seq": answers * 10 }] }))).await; log.push(format!("{step} read to {answers}")); }
                    8 => { if p.off { p.on() } else { p.off = true } log.push(format!("{step} the phone is {}", if p.off { "off" } else { "on" })); }
                    9 if !p.off => { let tags: Vec<String> = p.stands.keys().cloned().collect(); if let Some(t) = tags.first() { let v = p.stands.remove(t).unwrap(); if asks_(&v) { since = w.app.push.sent.lock().unwrap().len(); w.says(json!({ "endpoint": phone, "gone": [[t, v["note"]]] })).await; } log.push(format!("{step} {t} is put away")); } }
                    10 => { w.app = reopen(&w.app); w.up().await; since = 0; log.push(format!("{step} the service anew")); }
                    _ => {}
                }
                let of: Vec<&str> = asks.iter().map(|a| a.as_str()).collect();
                w.now(&of, answers);
                w.count().await;
                close(&w.app, due(&w.app)).await;
                for (d, v) in w.went() { if d == "phone" { p.takes(v); } }
                // (what waited as the service began anew it was not told of, if it had come in between: the first count only remembers; nor of what the budget of the workspace has folded)
                let told = asks.iter().any(|a| w.app.push.sent.lock().unwrap()[since..].iter().any(|v| v["request_id"] == a.as_str()));
                if told && !p.off { assert!(p.stands.contains_key("perm-c1"), "seed {seed}: {asks:?} wait, and nothing of it stands on the phone\n{}", log.join("\n")); }
            }
            if p.off { p.on(); }
            w.now(&[], answers);
            let _ = crate::readmarks::post(State(w.app.clone()), Json(json!({ "marks": [{ "key": "c:ws/c2", "n": answers, "seq": answers * 10 }] }))).await;
            w.count().await;
            close(&w.app, due(&w.app)).await;
            // something else is told: a push nothing takes the place of
            crate::push::server(&w.app, json!({ "kind": "server", "title": "x", "body": "y", "tag": "srv-1" })).await;
            for (d, v) in w.went() { if d == "phone" { p.takes(v); } }
            assert_eq!(p.stands.keys().collect::<Vec<_>>(), ["srv-1"], "seed {seed}\n{}", log.join("\n"));
        }
        fn asks_(v: &Value) -> bool { asks(v) }
    }

    /// Which end is whose: a question of a bot, a room that has said something and one that stands, a step of a workflow that waits or fell, the summary of what did not fit. What is not known here is not over.
    #[tokio::test]
    async fn every_kind_is_over_by_its_own_state() {
        use crate::rooms::{self, Line, Member, Room};
        const P: &str = "a1b2c3d4e5f6";
        let w = World::new().await;
        let app = &w.app;
        app.store.put_kv("bots", &json!([{ "id": P, "workspace": "ws", "name": "Pilot", "slug": "pilot", "avatar": "face:pilot:blue", "chat_session": "c2", "threads": [] }])).unwrap();
        let sql = |q: &str| { app.store.tx(|c| Ok(c.execute(q, [])?)).unwrap(); };
        // a bot's question
        let ask = json!({ "kind": "ask", "tag": format!("ask-{P}-3"), "project": "ws", "id": "c2" });
        assert!(!over(app, &ask), "nothing is known of his items");
        let item = |ask: Value| json!({ "v": 1, "items": [{ "n": 3, "title": "Region", "about": "", "done_means": "", "status": "needs_owner", "chat": "c2", "links": [], "wait": null, "version": 4, "created_at": 1, "updated_at": 2, "closed_at": null, "closed_by": null, "close_note": null, "last": null, "ask": ask }], "closed": [], "next_wake_at": null });
        crate::botitems::read_for_tests(app, P, &item(json!({ "id": 9, "at": 1, "question": "EU or US?", "options": [] })));
        assert!(!over(app, &ask) && about(app, &ask) == "Pilot");
        crate::botitems::read_for_tests(app, P, &item(Value::Null));
        assert!(over(app, &ask));
        // a room
        let r = Room { id: "rm_1".into(), workspace: "ws".into(), name: "Release".into(), lead: P.into(), created_at: 1, updated_at: 1, members: vec![Member { bot: P.into(), ..Default::default() }], ..Default::default() };
        app.store.tx(|c| rooms::insert(c, &r, "rid1")).unwrap();
        crate::readmarks::room(app, "rm_1");
        let (said, stands) = (json!({ "kind": "room", "tag": "room-rm_1", "room": "rm_1" }), json!({ "kind": "room_ask", "tag": "room-rm_1", "room": "rm_1" }));
        app.store.tx(|c| rooms::add(c, "rm_1", &Line { kind: "answer".into(), bot: P.into(), request: 1, text: "x".into(), at: now_ms(), ..Default::default() })).unwrap();
        assert!(!over(app, &said) && over(app, &stands) && !over(app, &json!({ "kind": "room", "tag": "room-rm_1-jobs", "room": "rm_1" })));
        crate::readmarks::wrote_room(app, "rm_1", None);
        assert!(over(app, &said));
        sql("INSERT INTO room_requests (id, room, state, why, round, hands, most, own, closed, held, created_at) VALUES (1, 'rm_1', 'limit', 'hands', 1, 8, 8, '[]', '[]', '[]', 0)");
        assert!(!over(app, &stands) && about(app, &stands) == "Release");
        sql("UPDATE room_requests SET state = 'open', why = ''");
        assert!(over(app, &stands));
        // a workflow
        let (asks, fell, skipped) = (json!({ "kind": "flow_ask", "tag": "flow-fl_1-1-s2", "flow": "fl_1", "run": 1, "step": "s2" }), json!({ "kind": "flow", "tag": "flow-fl_1-1-s2", "flow": "fl_1", "run": 1, "step": "s2" }), json!({ "kind": "flow", "tag": "flow-fl_1", "flow": "fl_1", "run": 1, "step": "s2" }));
        sql("INSERT INTO flow_runs (flow, n, how, key, rev, state, started_at) VALUES ('fl_1', 1, 'manual', 'p', 1, 'open', 1)");
        sql("INSERT INTO flow_steps (flow, run, step, attempt, state, why, since, begun_at) VALUES ('fl_1', 1, 's2', 1, 'waiting', 'ask', 1, 1)");
        assert!(!over(app, &asks));
        sql("UPDATE flow_steps SET state = 'failed'");
        assert!(over(app, &asks) && !over(app, &fell));
        sql("INSERT INTO flow_steps (flow, run, step, attempt, state, since, begun_at) VALUES ('fl_1', 1, 's2', 2, 'working', 1, 1)");
        assert!(over(app, &fell) && !over(app, &skipped));
        sql("UPDATE flow_steps SET state = 'failed' WHERE attempt = 2"); sql("UPDATE flow_runs SET state = 'failed'");
        assert!(!over(app, &fell), "it has failed for good");
        sql("DELETE FROM flow_runs");
        assert!(over(app, &fell) && over(app, &asks));
        // what did not fit
        let more = |asked: u64, other: bool| { let mut v = json!({ "kind": "folded", "tag": "more-ws", "project": "ws", "asked": asked }); if other { v["other"] = json!(1); } v };
        w.now(&["r1"], 1);
        assert!(!over(app, &more(0, false)) && !over(app, &more(1, false)));
        crate::readmarks::wrote(app, "ws", "c2", None);
        assert!(over(app, &more(0, false)) && !over(app, &more(1, false)) && !over(app, &more(0, true)));
        w.now(&[], 1);
        assert!(over(app, &more(1, false)));
    }
}
