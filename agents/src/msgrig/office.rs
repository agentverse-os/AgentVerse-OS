//! A Slack in miniature: its Web API and its socket, by its documentation, as strict where that is — and stricter where it is silent, so that nothing here leans on
//! a guess.
//!
//! What reads takes a form and no JSON; `markdown_text` stands with neither text nor blocks; a message written anew keeps the buttons it had unless they are named; a name stays taken by a channel that was archived; two channels may give the same `ts`; an answer
//! to a file names no message; whoever is not in a channel cannot speak there. A file of his is given at an address of its own for the key of the bot, and whoever asks without it is sent to sign in. The socket greets with how many hold it, pings, gives an envelope until it is acknowledged — or drops, asks for a new connection, gives one twice, late, behind the next one, or never.
use super::{Bad, Chance, Msg, There};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State as Of};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

pub const TEAM: &str = "T0TEAM001";
pub const APP: &str = "A0APP0001";
pub const BOT_USER: &str = "U0BOT0001";
pub const BOT_ID: &str = "B0BOT0001";
/// He, his private messages with the app; somebody else, who has his own.
pub const HE: &str = "U0OWNER01";
pub const DM: &str = "D0OWNER01";
pub const OTHER: &str = "U0OTHER01";
pub const OTHER_DM: &str = "D0OTHER01";
pub const XOXB: &str = "xoxb-0000-0000-the-key-of-the-tests";
/// … of a bot in another workspace, when it is among the keys that are good.
pub const XOXB_ELSE: &str = "xoxb-999999999999-000000000000-of-another-workspace";
pub const XAPP: &str = "xapp-1-A0APP0001-0000000000000-0123456789abcdef0123456789abcdef";
const TICKET: &str = "ticket-that-nobody-is-to-see";

/// What becomes of an event on its way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fate { Given, /// by the same envelope, and by another one
    Twice, /// at the next step; behind the one that comes after it; nobody ever hears of it
    Late, Behind, Never }
#[derive(Clone, Debug, Default)]
pub struct Room { pub id: String, pub name: String, pub archived: bool, pub gone: bool, pub members: HashSet<String> }
/// A message: what the rig knows of any (`m`: its number, whose, what it says, its buttons), and what is Slack's own of it.
#[derive(Clone, Debug, Default)]
pub struct Post { pub m: Msg, pub room: String, pub ts: String, pub user: String, pub thread: Option<String>, pub key: Option<Value>, pub name: String, pub icon: String, /// whether he is called by it
    pub calls: bool, pub blocks: Value, pub files: Value, pub more: Value, pub edited: bool, /// it is there for whoever looks from this second on
    pub soon: usize, /// what became of the event it made: it came late, or behind another one, or never and was read too late; whether anybody was given it
    pub late: bool, pub given: bool }
struct Conn { n: u64, tx: UnboundedSender<Value>, /// it has been told to go
    leaves: bool }
#[derive(Default)]
struct Inside { n: i64, rooms: Vec<Room>, posts: Vec<Post>, conns: Vec<Conn>, ever: u64, /// the envelopes nobody has acknowledged, with the connection each went by
    owed: BTreeMap<String, (u64, Value)>, /// the presses and commands nobody has taken: Slack has said so to him
    refused: HashSet<String>, sent: u64, late: Vec<Value>, behind: Vec<Value>, files: HashMap<String, (String, Vec<u8>)>, last: HashMap<String, i64>, most: usize }
#[derive(Default)]
pub struct Sl {
    pub base: Mutex<String>, inside: Mutex<Inside>,
    pub wrong: Mutex<Vec<(String, Bad)>>, pub chance: Mutex<Option<Chance>>,
    /// every request: the method, the body
    pub calls: Mutex<Vec<(String, Value)>>,
    /// what becomes of the next events, one by one; of any, by a chance
    pub fates: Mutex<VecDeque<Fate>>, pub fate: Mutex<Option<Box<dyn FnMut() -> Fate + Send>>>,
    /// another program holds a connection too, and gets every second event; Socket Mode is off; nobody is pinged
    pub taken: AtomicBool, pub off: AtomicBool, pub mute: AtomicBool, half: AtomicUsize, /// a new connection is not greeted; the addresses it gives are somebody else's
    pub shy: AtomicBool, pub foreign: AtomicBool,
    pub killed: tokio::sync::Notify, pub go: tokio::sync::Notify, /// so many requests wait for that
    pub waits: AtomicUsize,
    /// it knows no `markdown_text`, no key of a message, no mention in Markdown; the rights that are missing
    pub lacks: Mutex<Vec<String>>,
    /// the keys that are good; what is acknowledged with words; what he alone sees
    pub keys: Mutex<Vec<String>>, pub acked: Mutex<Vec<Value>>, pub whispers: Mutex<Vec<String>>,
    /// its clock, s; so much it goes before that of the service, s
    pub clock: AtomicUsize, pub skew: std::sync::atomic::AtomicI64,
    /// a page of a history has no more than so many messages, whatever is asked for (0 — as many)
    pub page: AtomicUsize,
    /// a file is there so many times eight seconds behind the word that it is
    pub slow_files: AtomicUsize,
    /// the files people have sent: what Slack says of each, and its bytes
    pub his: Mutex<BTreeMap<String, (Value, Vec<u8>)>>,
}
fn no(words: &str) -> Response { Json(json!({ "ok": false, "error": words })).into_response() }
fn ok(mut v: Value) -> Response { v["ok"] = json!(true); Json(v).into_response() }
/// A text as it is seen: Slack's own signs opened.
fn seen(t: &str) -> String { t.replace(&format!("<@{HE}>"), "@me").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&") }

impl Sl {
    pub fn new() -> Sl { let s = Sl::default(); s.keys.lock().unwrap().extend([XOXB.to_string(), XAPP.to_string()]); { let mut i = s.inside.lock().unwrap(); let of = |id: &str, who: &str| Room { id: id.into(), members: [who, BOT_USER].map(str::to_string).into(), ..Default::default() }; i.rooms.extend([of(DM, HE), of(OTHER_DM, OTHER)]); } s }

    // ---- what the people do ----

    /// `ts` of the next message in `room`: the second, and a number within it — the same in every room.
    fn ts(&self, i: &mut Inside, room: &str) -> String {
        let at = (self.clock.load(SeqCst) as i64 * 1_000_000 + 100).max(i.last.get(room).copied().unwrap_or(0) + 100);
        i.last.insert(room.into(), at);
        format!("{}.{:06}", at / 1_000_000, at % 1_000_000)
    }
    fn put(&self, i: &mut Inside, mut p: Post) -> i64 { i.n += 1; p.m.id = i.n; if p.ts.is_empty() { p.ts = self.ts(i, &p.room.clone()); } i.posts.push(p); i.n }
    /// `user` writes `text` — as Slack writes it — into `room`; `more` — what the message has besides. Its number.
    pub fn writes(&self, user: &str, room: &str, thread: Option<i64>, text: &str, more: Value) -> i64 {
        let mut i = self.inside.lock().unwrap();
        assert!(i.rooms.iter().any(|r| r.id == room && r.members.contains(user) && !r.gone && !r.archived), "{user} is not in {room}");
        // (a thread hangs on the message it was begun under)
        let thread = thread.map(|t| { let p = i.posts.iter().find(|p| p.m.id == t).unwrap(); p.thread.clone().unwrap_or_else(|| p.ts.clone()) });
        let id = self.put(&mut i, Post { m: Msg { kind: "text", text: seen(text), ..Default::default() }, room: room.into(), user: user.into(), thread, more: { let mut m = more; m["raw"] = json!(text); m }, ..Default::default() });
        let p = i.posts.last().unwrap().clone();
        let mut e = self.shown(&i, &p, false);
        (e["channel"], e["event_ts"], e["channel_type"]) = (json!(room), json!(p.ts), json!(if room.starts_with('D') { "im" } else { "group" }));
        self.event(&mut i, e);
        id
    }
    pub fn says(&self, room: &str, text: &str) -> i64 { self.writes(HE, room, None, text, json!({})) }
    /// A file of somebody's, by what Slack says of it: `more` — besides, or in place of that.
    pub fn file(&self, name: &str, bytes: &[u8], more: Value) -> Value {
        let mut all = self.his.lock().unwrap();
        let id = format!("F0HIS{:04}", all.len());
        let kind = match name.rsplit('.').next() { Some("png") => "image/png", Some("pdf") => "application/pdf", Some("m4a") => "audio/mp4", Some("mp3") => "audio/mpeg", Some("mp4") => "video/mp4", Some("html") => "text/html", _ => "application/octet-stream" };
        let at = format!("{}/files/{id}", self.at());
        let mut v = json!({ "id": id, "name": name, "title": name, "mimetype": kind, "size": bytes.len(), "mode": "hosted", "is_external": false, "url_private": at, "url_private_download": format!("{at}/download/x") });
        for (k, x) in more.as_object().unwrap() { v[k.as_str()] = x.clone(); }
        all.insert(id, (v.clone(), bytes.to_vec()));
        v
    }
    /// He sends files, all of them in one message, with these words.
    pub fn sends(&self, room: &str, under: Option<i64>, text: &str, files: &[Value]) -> i64 { self.writes(HE, room, under, text, json!({ "subtype": "file_share", "files": files })) }
    /// What was shared with message `id` is there now: Slack writes the message anew.
    pub fn shares(&self, id: i64, l: Value) {
        let mut i = self.inside.lock().unwrap();
        let p = { let p = i.posts.iter_mut().find(|p| p.m.id == id).unwrap(); let was = p.clone(); (p.more["attachments"], p.late) = (l, true); (was, p.clone()) };
        let e = json!({ "type": "message", "subtype": "message_changed", "hidden": true, "channel": p.1.room, "ts": format!("{}.999998", self.clock.load(SeqCst)), "message": self.shown(&i, &p.1, false), "previous_message": self.shown(&i, &p.0, false) });
        self.event(&mut i, e);
    }
    /// … in the thread of message `under`.
    pub fn says_under(&self, under: i64, text: &str) -> i64 { let room = self.post(under).room; self.writes(HE, &room, Some(under), text, json!({})) }
    pub fn edits(&self, id: i64, text: &str) {
        let mut i = self.inside.lock().unwrap();
        let p = { let p = i.posts.iter_mut().find(|p| p.m.id == id).unwrap(); let was = p.clone(); (p.m.text, p.more["raw"], p.edited) = (seen(text), json!(text), true); (was, p.clone()) };
        let e = json!({ "type": "message", "subtype": "message_changed", "hidden": true, "channel": p.1.room, "ts": format!("{}.999999", self.clock.load(SeqCst)), "message": self.shown(&i, &p.1, false), "previous_message": self.shown(&i, &p.0, false) });
        self.event(&mut i, e);
    }
    /// He presses the button of message `id` that says `label`; whether there is one.
    pub fn presses(&self, id: i64, label: &str) -> bool { let d = self.post(id).m.buttons.iter().flatten().find(|b| b.0 == label).map(|b| b.1.clone()); d.map(|d| self.press(HE, id, &d)).is_some() }
    pub fn press(&self, user: &str, id: i64, value: &str) {
        let mut i = self.inside.lock().unwrap();
        let p = i.posts.iter().find(|p| p.m.id == id).unwrap().clone();
        i.sent += 1;
        let v = json!({ "type": "block_actions", "api_app_id": APP, "trigger_id": format!("{}.{}", i.sent, TEAM), "team": { "id": TEAM }, "user": { "id": user, "team_id": TEAM }, "channel": { "id": p.room }, "container": { "type": "message", "message_ts": p.ts, "channel_id": p.room }, "message": self.shown(&i, &p, false), "response_url": "https://hooks.slack.com/actions/never", "actions": [{ "type": "button", "action_id": "b0", "value": value }] });
        self.envelope(&mut i, "interactive", v, true);
    }
    /// `/bot <text>`, given by `user` in `room`: the number the command has.
    pub fn commands(&self, user: &str, room: &str, text: &str) -> String {
        let mut i = self.inside.lock().unwrap();
        i.sent += 1;
        let trigger = format!("{}.{}", i.sent, TEAM);
        self.envelope(&mut i, "slash_commands", json!({ "command": "/bot", "text": text, "api_app_id": APP, "team_id": TEAM, "user_id": user, "user_name": "alexey", "channel_id": room, "trigger_id": trigger, "response_url": "https://hooks.slack.com/commands/never" }), true);
        trigger
    }
    /// He leaves a channel.
    pub fn leaves(&self, room: &str) {
        let mut i = self.inside.lock().unwrap();
        i.rooms.iter_mut().find(|r| r.id == room).unwrap().members.remove(HE);
        self.put(&mut i, Post { m: Msg { kind: "service", ..Default::default() }, room: room.into(), user: HE.into(), more: json!({ "subtype": "channel_leave" }), ..Default::default() });
        let p = i.posts.last().unwrap().clone();
        let mut e = self.shown(&i, &p, false);
        e["channel"] = json!(room);
        self.event(&mut i, e);
    }
    /// A message is deleted, whoever has written it: what hangs on it hangs on nothing.
    pub fn deletes(&self, id: i64) { self.inside.lock().unwrap().posts.iter_mut().find(|p| p.m.id == id).unwrap().m.gone = true; }
    pub fn archives(&self, room: &str) { self.inside.lock().unwrap().rooms.iter_mut().find(|r| r.id == room).unwrap().archived = true; }
    pub fn deletes_room(&self, room: &str) { let mut i = self.inside.lock().unwrap(); i.rooms.iter_mut().find(|r| r.id == room).unwrap().gone = true; for p in i.posts.iter_mut().filter(|p| p.room == room) { p.m.gone = true; } }
    pub fn joins(&self, room: &str, user: &str) { self.inside.lock().unwrap().rooms.iter_mut().find(|r| r.id == room).unwrap().members.insert(user.into()); }
    /// Another channel, in which are he and the app — it is none of ours — and a name somebody else has.
    pub fn founds(&self, id: &str, name: &str) { self.inside.lock().unwrap().rooms.push(Room { id: id.into(), name: name.into(), members: [HE, OTHER, BOT_USER].map(str::to_string).into(), ..Default::default() }); }
    /// Whatever envelope, as it stands.
    pub fn raw(&self, kind: &str, payload: Value) { let mut i = self.inside.lock().unwrap(); self.envelope(&mut i, kind, payload, true); }
    /// A frame that is no envelope.
    pub fn frame(&self, v: Value) { for c in &self.inside.lock().unwrap().conns { let _ = c.tx.send(v.clone()); } }

    // ---- the socket ----

    fn event(&self, i: &mut Inside, e: Value) { i.sent += 1; let p = json!({ "type": "event_callback", "team_id": TEAM, "api_app_id": APP, "event_id": format!("Ev{}", i.sent), "event_time": self.clock.load(SeqCst), "authorizations": [{ "team_id": TEAM, "user_id": BOT_USER, "is_bot": true }], "event": e }); self.envelope(i, "events_api", p, false); }
    fn envelope(&self, i: &mut Inside, kind: &str, payload: Value, answers: bool) {
        i.sent += 1;
        // (the other program gets every second one: we never hear of it)
        let late = |i: &mut Inside, p: &Value| { let (r, t) = (p["event"]["channel"].clone(), p["event"]["ts"].clone()); for x in i.posts.iter_mut().filter(|x| r == x.room.as_str() && t == x.ts.as_str()) { x.late = true; } };
        if self.taken.load(SeqCst) && self.half.fetch_add(1, SeqCst) % 2 == 1 { late(i, &payload); if let Some(t) = payload["trigger_id"].as_str() { i.refused.insert(t.into()); } return }
        // (a message somebody says is known by its place and its time)
        let of = (kind == "events_api").then(|| (payload["event"]["channel"].as_str().unwrap_or("").to_string(), payload["event"]["ts"].as_str().unwrap_or("").to_string()));
        let v = json!({ "envelope_id": format!("env-{}", i.sent), "type": kind, "payload": payload, "accepts_response_payload": answers });
        let fate = self.fates.lock().unwrap().pop_front().unwrap_or_else(|| if answers { Fate::Given } else { self.fate.lock().unwrap().as_mut().map_or(Fate::Given, |f| f()) });
        if let Some((r, t)) = of.filter(|_| matches!(fate, Fate::Late | Fate::Never)) { for x in i.posts.iter_mut().filter(|x| x.room == r && x.ts == t) { x.late = true; } }
        match fate { Fate::Never => if let Some(t) = v["payload"]["trigger_id"].as_str() { i.refused.insert(t.into()); }, Fate::Late => i.late.push(v), Fate::Behind => i.behind.push(v), Fate::Given | Fate::Twice => { self.give(i, v.clone()); if fate == Fate::Twice { let mut again = v; again["envelope_id"] = json!(format!("env-{}-again", i.sent)); self.give(i, again.clone()); self.give(i, again); } for b in std::mem::take(&mut i.behind) { self.give(i, b); } } }
    }
    /// By the newest connection that is not to go; without one nobody hears of it.
    fn give(&self, i: &mut Inside, v: Value) { let Some((n, tx)) = i.conns.iter().rfind(|c| !c.leaves).or(i.conns.last()).map(|c| (c.n, c.tx.clone())) else { if let Some(t) = v["payload"]["trigger_id"].as_str() { i.refused.insert(t.into()); } return }; i.owed.insert(v["envelope_id"].as_str().unwrap().into(), (n, v.clone())); let (r, t) = (&v["payload"]["event"]["channel"], &v["payload"]["event"]["ts"]); for x in i.posts.iter_mut().filter(|x| *r == x.room.as_str() && *t == x.ts.as_str()) { x.given = true; } let _ = tx.send(v); }
    /// A step has gone by: what was late comes; a connection that was to go is closed once there is another one.
    pub fn moves_on(&self) {
        let mut i = self.inside.lock().unwrap();
        for v in std::mem::take(&mut i.late).into_iter().chain(std::mem::take(&mut i.behind)).collect::<Vec<_>>() { let (r, t) = (v["payload"]["event"]["channel"].clone(), v["payload"]["event"]["ts"].clone()); for x in i.posts.iter_mut().filter(|x| r == x.room.as_str() && t == x.ts.as_str()) { x.late = true; } self.give(&mut i, v); }
        if i.conns.iter().any(|c| !c.leaves) { i.conns.retain(|c| !c.leaves); }
        let live: HashSet<u64> = i.conns.iter().map(|c| c.n).collect();
        // (what a connection that is gone was given: once more by another one, or never)
        let lost: Vec<String> = i.owed.iter().filter(|(_, o)| !live.contains(&o.0)).map(|(k, _)| k.clone()).collect();
        for (k, id) in lost.into_iter().enumerate() { let v = i.owed.remove(&id).unwrap().1; let (r, t) = (v["payload"]["event"]["channel"].clone(), v["payload"]["event"]["ts"].clone()); for x in i.posts.iter_mut().filter(|x| r == x.room.as_str() && t == x.ts.as_str()) { x.late = true; } if k % 2 == 0 { self.give(&mut i, v); } else if let Some(t) = v["payload"]["trigger_id"].as_str() { i.refused.insert(t.into()); } }
    }
    /// The line breaks, without a word.
    pub fn drops(&self) { self.inside.lock().unwrap().conns.clear(); }
    /// Slack wants another connection in place of each there is.
    pub fn refreshes(&self, reason: &str) { for c in &mut self.inside.lock().unwrap().conns { let _ = c.tx.send(json!({ "type": "disconnect", "reason": reason, "debug_info": { "host": "applink-1" } })); c.leaves = true; } }
    pub fn switches_off(&self) { self.off.store(true, SeqCst); self.refreshes("link_disabled"); self.drops_soon(); }
    fn drops_soon(&self) { let l: Vec<Conn> = std::mem::take(&mut self.inside.lock().unwrap().conns); drop(l); }
    /// How many connections are there; how many there were at once at most, and in all.
    pub fn held(&self) -> (usize, usize, u64) { let i = self.inside.lock().unwrap(); (i.conns.len(), i.most, i.ever) }
    /// Nothing that was given by a connection still there waits for an answer.
    pub fn settled(&self) -> bool { let i = self.inside.lock().unwrap(); !i.owed.values().any(|o| i.conns.iter().any(|c| c.n == o.0)) }
    async fn link(self: Arc<Self>, mut ws: WebSocket) {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let n = { let mut i = self.inside.lock().unwrap(); i.ever += 1; let n = i.ever; i.conns.push(Conn { n, tx, leaves: false }); i.most = i.most.max(i.conns.len()); let all = i.conns.len() + self.taken.load(SeqCst) as usize; if !self.shy.load(SeqCst) { let _ = i.conns.last().unwrap().tx.send(json!({ "type": "hello", "num_connections": all, "connection_info": { "app_id": APP }, "debug_info": { "host": "applink-1", "approximate_connection_time": 18060 } })); } n };
        loop {
            tokio::select! {
                v = rx.recv() => match v { Some(v) => if ws.send(Message::Text(v.to_string().into())).await.is_err() { break }, None => break },
                m = ws.recv() => match m {
                    Some(Ok(Message::Text(t))) => { let v: Value = serde_json::from_str(&t).unwrap(); let mut i = self.inside.lock().unwrap(); i.owed.remove(v["envelope_id"].as_str().expect("an answer names its envelope")); if v.get("payload").is_some() { self.acked.lock().unwrap().push(v["payload"].clone()); } }
                    Some(Ok(_)) => {}
                    _ => break,
                },
                _ = tokio::time::sleep(Duration::from_millis(60)) => if !self.mute.load(SeqCst) && ws.send(Message::Ping(vec![1].into())).await.is_err() { break },
            }
        }
        self.inside.lock().unwrap().conns.retain(|c| c.n != n);
    }

    // ---- what stands there ----

    pub fn post(&self, id: i64) -> Post { self.inside.lock().unwrap().posts.iter().find(|p| p.m.id == id).cloned().unwrap() }
    pub fn posts(&self) -> Vec<Post> { self.inside.lock().unwrap().posts.iter().filter(|p| !p.m.gone).cloned().collect() }
    pub fn rooms(&self) -> Vec<Room> { self.inside.lock().unwrap().rooms.clone() }
    pub fn room(&self, id: &str) -> Room { self.rooms().into_iter().find(|r| r.id == id).unwrap() }
    /// What stands in a room: "me" or "stranger", or the name it stands under, the words; `↳` — in a thread; in
    /// brackets the buttons.
    pub fn feed(&self, room: &str) -> Vec<String> {
        self.posts().iter().filter(|p| p.room == room && p.m.kind != "service").map(|p| format!("{}{}: {}{}", if p.thread.is_some() { "↳" } else { "" }, match p.user.as_str() { HE => "me", OTHER => "stranger", _ if p.name.is_empty() => "app", _ => &p.name }, if p.m.kind == "file" { format!("{}[{}]", p.more["raw"].as_str().filter(|t| !t.is_empty()).map(|t| format!("{t} ")).unwrap_or_default(), if p.m.name == "answer.md" { "file" } else { &p.m.name }) } else { super::timeless(&p.m.text) }, if p.m.buttons.is_empty() { String::new() } else { format!(" [{}]", p.m.buttons.iter().flatten().map(|b| b.0.as_str()).collect::<Vec<_>>().join("|")) })).collect()
    }
    /// … without the lines of state.
    pub fn said(&self, room: &str) -> Vec<String> { self.feed(room).into_iter().filter(|m| !m.ends_with(&format!("[{}]", crate::msgtext::STOP))).collect() }
    /// The last message of ours in a room.
    pub fn last(&self, room: &str) -> Post { self.posts().into_iter().rfind(|p| p.m.ours && p.room == room && p.m.kind != "service").expect("nothing of ours there") }
    pub fn count(&self, method: &str) -> usize { self.calls.lock().unwrap().iter().filter(|c| c.0 == method).count() }
    pub fn bodies(&self, method: &str) -> Vec<Value> { self.calls.lock().unwrap().iter().filter(|c| c.0 == method).map(|c| c.1.clone()).collect() }
    pub fn next_is(&self, method: &str, b: Bad) { self.wrong.lock().unwrap().push((method.into(), b)); }
    fn lacks(&self, what: &str) -> bool { self.lacks.lock().unwrap().iter().any(|x| x == what) }

    /// A message as Slack gives it; `keys` — with what it carries. One that is deleted while something hangs on it stays, as a stone.
    fn shown(&self, i: &Inside, p: &Post, keys: bool) -> Value {
        let mut v = json!({ "type": "message", "user": p.user, "text": p.more["raw"], "ts": p.ts, "team": TEAM });
        if p.m.gone { v = json!({ "type": "message", "subtype": "tombstone", "user": "USLACKBOT", "text": "This message was deleted.", "hidden": true, "ts": p.ts, "thread_ts": p.ts, "latest_reply": self.under(i, p).last().map(|x| x.ts.clone()) }); return v }
        if let Some(o) = p.more.as_object() { for (k, x) in o.iter().filter(|(k, _)| *k != "raw") { v[k.as_str()] = x.clone(); } }
        if p.m.ours { (v["bot_id"], v["app_id"]) = (json!(BOT_ID), json!(APP)); if !p.name.is_empty() { v["username"] = json!(p.name); } }
        if p.blocks.as_array().is_some_and(|b| !b.is_empty()) { v["blocks"] = p.blocks.clone(); }
        if !p.files.is_null() { v["files"] = p.files.clone(); }
        if p.edited { v["edited"] = json!({ "user": p.user, "ts": p.ts }); }
        if let Some(t) = &p.thread { v["thread_ts"] = json!(t); }
        let under = self.under(i, p);
        if !under.is_empty() { (v["thread_ts"], v["reply_count"], v["latest_reply"]) = (json!(p.ts), json!(under.len()), json!(under.last().unwrap().ts)); }
        if keys && !self.lacks("keys") { if let Some(k) = &p.key { v["metadata"] = k.clone(); } }
        v
    }

    /// What hangs on message `p`.
    fn under<'a>(&self, i: &'a Inside, p: &Post) -> Vec<&'a Post> { i.posts.iter().filter(|x| x.room == p.room && x.thread.as_deref() == Some(&p.ts) && !x.m.gone).collect() }

    // ---- the server ----

    async fn answer(self: Arc<Self>, method: String, key: String, q: Value) -> Response {
        self.calls.lock().unwrap().push((method.clone(), q.clone()));
        let bad = { let mut w = self.wrong.lock().unwrap(); w.iter().position(|x| x.0 == method).map(|k| w.remove(k).1) }.or_else(|| self.chance.lock().unwrap().as_mut().and_then(|f| f(&method, &q)));
        let gone = || (StatusCode::BAD_GATEWAY, "Bad Gateway").into_response();
        // (a history that does not come: what is to be read there waits, and what is said by then does not wait for it for ever)
        if bad.is_some() && method.starts_with("conversations.") { for p in self.inside.lock().unwrap().posts.iter_mut().filter(|p| p.user == HE && !p.given) { p.late = true; } }
        match bad {
            None => self.does(&method, &key, &q),
            Some(Bad::No(_, w)) => { if method == "chat.update" { if let Some(p) = self.inside.lock().unwrap().posts.iter_mut().find(|p| q["channel"] == p.room.as_str() && q["ts"] == p.ts.as_str()) { p.m.kept = true; } } no(w) }
            Some(Bad::Wait(s)) => (StatusCode::TOO_MANY_REQUESTS, [("retry-after", s.to_string())], Json(json!({ "ok": false, "error": "ratelimited" }))).into_response(),
            Some(Bad::Before) => gone(),
            Some(Bad::After) => { self.does(&method, &key, &q); gone() }
            Some(Bad::KillBefore) => { self.killed.notify_one(); std::future::pending().await }
            Some(Bad::KillAfter) => { self.does(&method, &key, &q); self.killed.notify_one(); std::future::pending().await }
            Some(Bad::Cut | Bad::Stall | Bad::Drip) => gone(),
            Some(Bad::Hold) => { self.waits.fetch_add(1, SeqCst); self.go.notified().await; self.waits.fetch_sub(1, SeqCst); self.does(&method, &key, &q) }
        }
    }
    /// Where it is to be found itself.
    fn at(&self) -> String { let b = self.base.lock().unwrap().clone(); if self.foreign.load(SeqCst) { b.replace("127.0.0.1", "localhost") } else { b } }
    fn does(&self, method: &str, key: &str, q: &Value) -> Response {
        let s = |k: &str| q[k].as_str().unwrap_or("").to_string();
        if key.is_empty() { return no("not_authed") }
        if !self.keys.lock().unwrap().iter().any(|k| k == key) { return no("invalid_auth") }
        if key.starts_with("xapp-") != (method == "apps.connections.open") { return no("not_allowed_token_type") }
        let needs = match method { "chat.postMessage" | "chat.update" | "chat.delete" | "chat.postEphemeral" => "chat:write", "conversations.create" | "conversations.invite" | "conversations.rename" => "groups:write", "conversations.history" | "conversations.replies" => if s("channel").starts_with('D') { "im:history" } else { "groups:history" }, "files.getUploadURLExternal" | "files.completeUploadExternal" => "files:write", "files.info" => "files:read", "apps.connections.open" => "connections:write", _ => "" };
        let scope = |x: &str| Json(json!({ "ok": false, "error": "missing_scope", "needed": x, "provided": "chat:write" })).into_response();
        if !needs.is_empty() && self.lacks(needs) { return scope(needs) }
        if method == "apps.connections.open" { return if self.off.load(SeqCst) { no("socket_mode_disabled") } else { ok(json!({ "url": format!("{}/link?ticket={TICKET}&app_id={APP}", self.at().replace("http://", "ws://").trim_end_matches("/api")) })) } }
        let mut i = self.inside.lock().unwrap();
        let i = &mut *i;
        if method == "auth.test" { let rights: Vec<&str> = crate::slack::SCOPES.into_iter().filter(|x| !self.lacks(x)).collect(); return ([("x-oauth-scopes", rights.join(","))], Json(json!({ "ok": true, "team": "Orbit", "team_id": if key == XOXB_ELSE { "T0ELSE001" } else { TEAM }, "user": "my-agents", "user_id": if key == XOXB_ELSE { "U0ELSE001" } else { BOT_USER }, "bot_id": BOT_ID, "url": "https://orbit.slack.com/" }))).into_response() }
        if method == "conversations.create" {
            let name = s("name");
            if name.is_empty() || name.len() > 80 || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')) { return no("invalid_name_specials") }
            assert_eq!(q["is_private"], true, "a channel everybody can read");
            if i.rooms.iter().any(|r| r.name == name && !r.gone) { return no("name_taken") }
            let id = format!("C0ROOM{:03}", i.rooms.len());
            i.rooms.push(Room { id: id.clone(), name: name.clone(), members: [BOT_USER.to_string()].into(), ..Default::default() });
            return ok(json!({ "channel": { "id": id, "name": name, "is_private": true } }))
        }
        if method == "files.info" { return match self.his.lock().unwrap().get(&s("file")) { Some((f, _)) => ok(json!({ "file": f })), None => no("file_not_found") } }
        if method == "files.getUploadURLExternal" { if s("length").parse::<usize>().unwrap_or(0) == 0 || s("filename").is_empty() { return no("invalid_arguments") } let id = format!("F0FILE{:03}", i.files.len()); i.files.insert(id.clone(), (s("filename"), vec![])); return ok(json!({ "upload_url": format!("{}/up/{id}", self.at()), "file_id": id })) }
        let at = if method == "files.completeUploadExternal" { s("channel_id") } else { s("channel") };
        let Some(room) = i.rooms.iter().position(|r| r.id == at && !r.gone && r.members.contains(BOT_USER)) else { return no("channel_not_found") };
        if i.rooms[room].archived && !matches!(method, "conversations.history" | "conversations.replies") { return no("is_archived") }
        let thread = q["thread_ts"].as_str().map(str::to_string);
        match method {
            "conversations.invite" => { if s("users") != HE { return no("user_not_found") } if !i.rooms[room].members.insert(HE.into()) { return no("already_in_channel") } ok(json!({ "channel": { "id": at } })) }
            "conversations.rename" => { let name = s("name"); if i.rooms.iter().any(|r| r.name == name && !r.gone) { return no("name_taken") } i.rooms[room].name = name.clone(); ok(json!({ "channel": { "id": at, "name": name } })) }
            "conversations.history" | "conversations.replies" => {
                let of = s("ts");
                let threads = method == "conversations.replies";
                let there = |p: &Post| !p.m.gone || p.thread.is_none() && !self.under(i, p).is_empty();
                if threads && !i.posts.iter().any(|p| p.room == at && p.ts == of && there(p)) { return no("thread_not_found") }
                let n: usize = s("limit").parse().unwrap_or(100);
                if n == 0 || n > 999 { return no("invalid_limit") }
                let n = match self.page.load(SeqCst) { 0 => n, most => n.min(most) };
                let from = s("oldest");
                let mut l: Vec<&Post> = i.posts.iter().filter(|p| p.room == at && there(p) && p.soon <= self.clock.load(SeqCst) && if threads { p.thread.as_deref() == Some(of.as_str()) && (from.is_empty() || p.ts >= from) || p.ts == of } else { (p.thread.is_none() || p.more["subtype"] == "thread_broadcast") && (from.is_empty() || p.ts >= from) }).collect();
                l.sort_by(|a, b| a.ts.cmp(&b.ts));
                // (the newest first; of a thread the first first)
                if !threads { l.reverse(); }
                let at = s("cursor").strip_prefix("at-").and_then(|c| c.parse::<usize>().ok()).unwrap_or(0);
                let page: Vec<Value> = l.iter().skip(at).take(n).map(|p| self.shown(i, p, q["include_all_metadata"] == "true")).collect();
                let more = at + n < l.len();
                ok(json!({ "messages": page, "has_more": more, "response_metadata": { "next_cursor": if more { format!("at-{}", at + n) } else { String::new() } } }))
            }
            "files.completeUploadExternal" => {
                let id = q["files"][0]["id"].as_str().unwrap_or("").to_string();
                let Some((name, data)) = i.files.get(&id).cloned() else { return no("file_not_found") };
                if data.is_empty() { return no("file_not_found") }
                self.put(i, Post { m: Msg { ours: true, kind: "file", name: name.clone(), text: String::from_utf8_lossy(&data[..data.len().min(300_000)]).into_owned(), bytes: data, ..Default::default() }, room: at, user: BOT_USER.into(), thread, files: json!([{ "id": id, "name": name, "title": q["files"][0]["title"] }]), more: json!({ "raw": q["initial_comment"].as_str().unwrap_or("") }), soon: self.clock.load(SeqCst) + 8 * self.slow_files.load(SeqCst), ..Default::default() });
                ok(json!({ "files": [{ "id": id }] }))
            }
            "chat.postEphemeral" => { assert_eq!(s("user"), HE); self.whispers.lock().unwrap().push(s("text")); ok(json!({ "message_ts": "1.000000" })) }
            "chat.delete" => { let Some(p) = i.posts.iter_mut().find(|p| p.room == at && p.ts == s("ts") && !p.m.gone) else { return no("message_not_found") }; if !p.m.ours { return no("cant_delete_message") } p.m.gone = true; ok(json!({ "ts": s("ts") })) }
            "chat.postMessage" | "chat.update" => {
                let (text, marks) = (s("text"), s("markdown_text"));
                if !marks.is_empty() && (!text.is_empty() || !q["blocks"].is_null()) { return no("markdown_text_conflict") }
                if !marks.is_empty() && (self.lacks("markdown_text") || self.lacks("tables") && marks.contains("|---")) { return no("invalid_arguments") }
                if marks.chars().count() > 12_000 || text.chars().count() > 40_000 { return no("msg_too_long") }
                let mut buttons = Vec::new();
                let mut ids = HashSet::new();
                for b in q["blocks"].as_array().into_iter().flatten() {
                    match b["type"].as_str() {
                        Some("section") => if b["text"]["type"] != "mrkdwn" || !(1..=3_000).contains(&b["text"]["text"].as_str().unwrap_or("").chars().count()) { return no("invalid_blocks") },
                        Some("actions") => {
                            let l = b["elements"].as_array().cloned().unwrap_or_default();
                            if !(1..=25).contains(&l.len()) { return no("invalid_blocks") }
                            buttons.push(l.iter().map(|x| (x["text"]["text"].as_str().unwrap_or("").to_string(), x["value"].as_str().unwrap_or("").to_string())).collect::<Vec<_>>());
                            if l.iter().any(|x| x["type"] != "button" || x["text"]["type"] != "plain_text" || !(1..=75).contains(&x["text"]["text"].as_str().unwrap_or("").chars().count()) || !(1..=2_000).contains(&x["value"].as_str().unwrap_or("").len()) || !ids.insert(x["action_id"].to_string())) { return no("invalid_blocks") }
                        }
                        _ => return no("invalid_blocks"),
                    }
                }
                if q["blocks"].as_array().is_some_and(|b| b.len() > 50) { return no("invalid_blocks") }
                if text.trim().is_empty() && marks.trim().is_empty() { return no("no_text") }
                let raw = if marks.is_empty() { text.clone() } else if self.lacks("mentions") { marks.replace("<@", "&lt;@") } else { marks.clone() };
                let shown = if self.lacks("mentions") && !marks.is_empty() { raw.clone() } else { seen(&raw) };
                if method == "chat.update" {
                    let Some(p) = i.posts.iter_mut().find(|p| p.room == at && p.ts == s("ts") && !p.m.gone) else { return no("message_not_found") };
                    if !p.m.ours || p.m.kind == "file" { return no("cant_update_message") }
                    // (what is not named stays)
                    if !q["blocks"].is_null() { (p.m.buttons, p.blocks) = (buttons, q["blocks"].clone()); }
                    (p.m.text, p.more["raw"], p.m.edits) = (shown, json!(raw), p.m.edits + 1);
                    return ok(json!({ "channel": at, "ts": s("ts"), "text": text }))
                }
                if !q["username"].is_null() && self.lacks("chat:write.customize") { return scope("chat:write.customize") }
                if !q["metadata"].is_null() { if self.lacks("metadata") { return no("invalid_metadata_format") } if !q["metadata"]["event_type"].is_string() || !q["metadata"]["event_payload"].is_object() { return no("invalid_metadata_schema") } }
                if let Some(t) = &thread { if !i.posts.iter().any(|p| p.room == at && p.ts == *t && !p.m.gone) { return no("cannot_reply_to_message") } }
                let key = (!q["metadata"].is_null()).then(|| q["metadata"].clone());
                self.put(i, Post { calls: raw.contains(&format!("<@{HE}>")), m: Msg { ours: true, kind: if marks.is_empty() { "text" } else { "rich" }, text: shown, buttons, ..Default::default() }, room: at.clone(), user: BOT_USER.into(), thread, key, name: s("username"), icon: s("icon_emoji"), blocks: q["blocks"].clone(), more: json!({ "raw": raw }), ..Default::default() });
                let p = i.posts.last().unwrap().clone();
                ok(json!({ "channel": at, "ts": p.ts, "message": self.shown(i, &p, false) }))
            }
            m => panic!("Slack knows no {m}"),
        }
    }
}
/// File `id` is asked for by `key`: it is given for one that is good, and for no other.
async fn gives(s: Arc<Sl>, id: String, key: String) -> Response {
    let good = s.keys.lock().unwrap().contains(&key) && key.starts_with("xoxb-");
    s.calls.lock().unwrap().push(("download".into(), json!({ "file": id, "key": good })));
    let signs_in = || (StatusCode::FOUND, [("location", format!("{}/signin", s.at()))]).into_response();
    if !good { return signs_in() }
    let bad = { let mut w = s.wrong.lock().unwrap(); w.iter().position(|x| x.0 == "download").map(|k| w.remove(k).1) }.or_else(|| s.chance.lock().unwrap().as_mut().and_then(|f| f("download", &Value::Null)));
    let Some((f, b)) = s.his.lock().unwrap().get(&id).cloned() else { return (StatusCode::NOT_FOUND, "Not Found").into_response() };
    let whole = |b: Vec<u8>| ([("content-type", f["mimetype"].as_str().unwrap_or("").to_string())], b).into_response();
    match bad {
        None => whole(b),
        Some(Bad::No(302, _)) => signs_in(),
        Some(Bad::No(200, page)) => ([("content-type", "text/html; charset=utf-8")], page).into_response(),
        Some(Bad::No(404, _)) => (StatusCode::NOT_FOUND, "Not Found").into_response(),
        Some(Bad::No(..) | Bad::Before | Bad::After) => (StatusCode::BAD_GATEWAY, "Bad Gateway").into_response(),
        Some(Bad::Wait(n)) => (StatusCode::TOO_MANY_REQUESTS, [("retry-after", n.to_string())], "slow down").into_response(),
        Some(Bad::KillBefore | Bad::KillAfter) => { s.killed.notify_one(); std::future::pending().await }
        Some(Bad::Hold) => { s.waits.fetch_add(1, SeqCst); s.go.notified().await; s.waits.fetch_sub(1, SeqCst); whole(b) }
        Some(Bad::Cut) => super::half(&b, true),
        Some(Bad::Stall) => super::half(&b, false),
        Some(Bad::Drip) => super::drip(b),
    }
}
pub async fn serve(sl: Arc<Sl>, l: tokio::net::TcpListener) {
    type S = Of<Arc<Sl>>;
    let key = |h: &HeaderMap| h.get("authorization").and_then(|x| x.to_str().ok()).and_then(|k| k.strip_prefix("Bearer ")).unwrap_or("").to_string();
    let r = axum::Router::new()
        .route("/api/files/{file}", axum::routing::get(move |Of(s): S, Path(f): Path<String>, h: HeaderMap| gives(s, f, key(&h))))
        .route("/api/files/{file}/{*rest}", axum::routing::get(move |Of(s): S, Path((f, _)): Path<(String, String)>, h: HeaderMap| gives(s, f, key(&h))))
        .route("/api/signin", axum::routing::get(|Of(s): S, h: HeaderMap| async move { s.calls.lock().unwrap().push(("signin".into(), json!(h.contains_key("authorization")))); "Sign in" }))
        .route("/api/up/{file}", axum::routing::post(|Of(s): S, Path(f): Path<String>, body: axum::body::Bytes| async move {
            s.calls.lock().unwrap().push(("upload".into(), Value::Null));
            let bad = { let mut w = s.wrong.lock().unwrap(); w.iter().position(|x| x.0 == "upload").map(|k| w.remove(k).1) }.or_else(|| s.chance.lock().unwrap().as_mut().and_then(|f| f("upload", &Value::Null)));
            match bad { None | Some(Bad::After) => {} Some(Bad::KillBefore | Bad::KillAfter) => { s.killed.notify_one(); return std::future::pending().await } Some(_) => return (StatusCode::BAD_GATEWAY, "Bad Gateway").into_response() }
            match s.inside.lock().unwrap().files.get_mut(&f) { Some(x) => { x.1 = body.to_vec(); "OK".into_response() } None => StatusCode::NOT_FOUND.into_response() } }))
        .route("/api/{method}", axum::routing::post(|Of(s): S, Path(method): Path<String>, h: HeaderMap, body: axum::body::Bytes| async move {
            let head = |k: &str| h.get(k).and_then(|x| x.to_str().ok()).unwrap_or("").to_string();
            let key = head("authorization").strip_prefix("Bearer ").unwrap_or("").to_string();
            let form = head("content-type").starts_with("application/x-www-form-urlencoded");
            // (what reads knows forms alone)
            let q = if form { json!(reqwest::Url::parse(&format!("http://x/?{}", String::from_utf8_lossy(&body))).unwrap().query_pairs().map(|(k, v)| (k.to_string(), v.to_string())).collect::<HashMap<_, _>>()) } else if matches!(method.as_str(), "conversations.history" | "conversations.replies" | "files.getUploadURLExternal") { return no("invalid_arguments") } else { serde_json::from_slice(&body).unwrap_or(Value::Null) };
            // (it says what time it is, by its own clock)
            let mut r = s.clone().answer(method, key, q).await;
            if let Some(at) = chrono::DateTime::from_timestamp(s.clock.load(SeqCst) as i64, 0) { r.headers_mut().insert("date", at.to_rfc2822().parse().unwrap()); }
            r
        }))
        .route("/link", axum::routing::get(|Of(s): S, uri: axum::http::Uri, ws: WebSocketUpgrade| async move { if !uri.query().unwrap_or("").contains(TICKET) || s.off.load(SeqCst) { return StatusCode::FORBIDDEN.into_response() } ws.on_upgrade(move |w| s.link(w)).into_response() }))
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)).with_state(sl);
    axum::serve(l, r).await.unwrap();
}

/// The numbers of the rooms for a life: the private messages are none, a channel has the number in its name.
fn number_of(room: &str) -> Option<i64> { if room == OTHER_DM { Some(999) } else { room.strip_prefix("C0ROOM").and_then(|n| n.parse().ok()) } }
fn room_of(topic: Option<i64>) -> String { topic.map_or(DM.to_string(), |n| format!("C0ROOM{n:03}")) }
impl There for Sl {
    fn says(&self, topic: Option<i64>, text: &str) -> i64 { Sl::says(self, &room_of(topic), text) }
    fn replies(&self, _topic: Option<i64>, to: i64, text: &str) -> i64 { self.says_under(to, text) }
    /// (now and then it comes without what was shared, and that a moment later)
    fn forwards(&self, topic: Option<i64>, text: &str) -> i64 {
        let l = json!([{ "is_share": true, "is_msg_unfurl": true, "author_id": OTHER, "author_name": "Anna", "text": text }]);
        let late = self.inside.lock().unwrap().n % 3 == 0;
        let id = self.writes(HE, &room_of(topic), None, "", if late { json!({}) } else { json!({ "attachments": l }) });
        if late { self.shares(id, l); }
        id
    }
    /// (a file he has deleted at once)
    fn cannot(&self, topic: Option<i64>, k: u64) -> i64 { let gone = json!([{ "id": "F0GONE001", "mode": "tombstone" }]); self.writes(HE, &room_of(topic), None, "", if k == 0 { json!({ "subtype": "file_share", "files": gone }) } else { json!({ "files": gone }) }) }
    fn commands(&self, topic: Option<i64>, c: &str) -> (i64, String) { let room = room_of(topic); let t = Sl::commands(self, HE, &room, c.trim_start_matches('/')); let mut i = self.inside.lock().unwrap(); let n = self.put(&mut i, Post { m: Msg { kind: "service", topic, ..Default::default() }, room, user: HE.into(), more: json!({ "subtype": "command", "trigger": t }), ..Default::default() }); (n, format!("re:sl:{}:cmd:{}", super::CH_SL, crate::slack::number(&t))) }
    fn line_of(&self, id: i64) -> String { let p = self.post(id); format!("no:sl:{}:{}:{}", super::CH_SL, p.room, p.ts) }
    fn edits(&self, id: i64, text: &str) { Sl::edits(self, id, text) }
    fn pressed(&self, id: i64, data: &str) { self.press(HE, id, data) }
    fn stops(&self, _topic: i64) -> Option<i64> { None }
    fn sends(&self, _topic: Option<i64>, _f: &super::Sends) -> Option<(i64, String)> { None }
    /// (several of them, and one, are one message)
    fn sends_at_once(&self, topic: Option<i64>, l: &[super::Sends]) -> Option<(i64, Vec<String>)> {
        let names: Vec<String> = l.iter().map(|f| if f.kind == "photo" { format!("{}png", f.name) } else { f.name.clone() }).collect();
        let files: Vec<Value> = l.iter().zip(&names).map(|(f, n)| self.file(n, &f.bytes, if f.big { json!({ "size": 51 * 1024 * 1024 }) } else { json!({}) })).collect();
        let words = l.iter().map(|f| f.words.as_str()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("\n");
        let theirs = l.iter().any(|f| f.theirs);
        Some((if theirs { self.writes(HE, &room_of(topic), None, "", json!({ "attachments": [{ "is_share": true, "author_id": OTHER, "author_name": "Anna", "text": words, "fallback": "[no preview available]", "files": files }] })) } else { Sl::sends(self, &room_of(topic), None, &words, &files) }, names))
    }
    fn speaks(&self, topic: Option<i64>, words: &str, to: Option<i64>) -> Option<i64> { let f = self.file("audio_message.m4a", words.as_bytes(), json!({ "subtype": "slack_audio", "transcription": { "status": "processing" } })); Some(Sl::sends(self, &room_of(topic), to, "", &[f])) }
    fn fetched(&self) -> Vec<String> { self.bodies("files.info").iter().chain(&self.bodies("download")).filter_map(|q| q["file"].as_str().map(str::to_string)).collect() }
    fn stranger(&self, k: u64) -> Option<String> { if k == 2 { let f = self.file("FOREIGN.pdf", "FOREIGN".as_bytes(), json!({})); self.writes(OTHER, OTHER_DM, None, "", json!({ "subtype": "file_share", "files": [f] })); return f["id"].as_str().map(str::to_string) } if k == 0 { self.writes(OTHER, OTHER_DM, None, "FOREIGN", json!({})); } else { let rooms: Vec<Room> = self.rooms().into_iter().filter(|r| r.id.starts_with('C') && !r.gone && !r.archived).collect(); match rooms.first() { Some(r) => { self.joins(&r.id, OTHER); self.writes(OTHER, &r.id, None, "/stop FOREIGN", json!({})); Sl::commands(self, OTHER, &r.id, "stop FOREIGN"); } None => { Sl::commands(self, OTHER, DM, "stop FOREIGN"); } } } None }
    fn deletes_topic(&self, id: i64) { let room = room_of(Some(id)); if id % 2 == 0 { self.archives(&room); } else { self.deletes_room(&room); } }
    fn stand(&self) -> Vec<i64> { self.rooms().iter().filter(|r| !r.gone && !r.archived && r.members.contains(HE)).filter_map(|r| number_of(&r.id)).collect() }
    /// (what stands in an archive can be read, and nothing of it changed)
    fn ever(&self) -> Vec<Msg> { let i = self.inside.lock().unwrap(); i.posts.iter().map(|p| Msg { topic: number_of(&p.room), gone: p.m.gone || i.rooms.iter().any(|r| r.id == p.room && r.archived), ..p.m.clone() }).collect() }
    fn name(&self, id: i64) -> String { let p = self.post(id); if p.files.is_null() { format!("{}/{}", p.room, p.ts) } else { format!("{}/{}", p.room, p.files[0]["id"].as_str().unwrap()) } }
    fn number(&self, name: &str) -> i64 { let (r, t) = name.split_once('/').unwrap(); self.inside.lock().unwrap().posts.iter().find(|p| p.room == r && (p.ts == t || p.files[0]["id"] == t)).unwrap_or_else(|| panic!("no message {name}")).m.id }
    fn place(&self, topic: Option<i64>) -> Option<String> { Some(room_of(topic)) }
    fn topic(&self, place: &str) -> i64 { number_of(place).unwrap_or(0) }
    fn owed(&self) -> usize { let i = self.inside.lock().unwrap(); i.owed.len() + i.late.len() + i.behind.len() }
    fn owes(&self) -> String { let i = self.inside.lock().unwrap(); format!("{} owed, {} late, {} connections", i.owed.len(), i.late.len(), i.conns.len()) }
    fn taken(&self) -> &AtomicBool { &self.taken }
    fn chance(&self) -> &Mutex<Option<Chance>> { &self.chance }
    fn killed(&self) -> &tokio::sync::Notify { &self.killed }
    /// Something happens to the connection.
    fn odd(&self, k: u64) -> Option<&'static str> {
        Some(match k {
            0..=2 => { self.drops(); "the line drops" }
            3..=5 => { self.refreshes(if k == 3 { "warning" } else { "refresh_requested" }); "a new connection is wanted" }
            6 => { self.fates.lock().unwrap().push_back(Fate::Never); "an event is lost" }
            7 => { self.fates.lock().unwrap().push_back(Fate::Twice); "an event comes twice" }
            8 => { self.fates.lock().unwrap().push_back(Fate::Late); "an event comes late" }
            9 => { self.fates.lock().unwrap().push_back(Fate::Behind); "an event comes behind the next one" }
            10 => { let on = self.slow_files.load(SeqCst); self.slow_files.store((on + 1) % 3, SeqCst); "a file is slow" }
            _ => { let l = There::stand(self); let r = room_of(Some(*l.first()?)); self.leaves(&r); "he leaves a channel" }
        })
    }
    fn heals(&self) { *self.fate.lock().unwrap() = None; self.fates.lock().unwrap().clear(); self.off.store(false, SeqCst); self.slow_files.store(0, SeqCst); }
    fn moves_on(&self) { Sl::moves_on(self) }
    fn may_do_without(&self, seed: u64) { let l: &[&str] = match seed % 7 { 1 => &["markdown_text"], 3 => &["keys"], 5 => &["mentions"], _ => &[] }; self.lacks.lock().unwrap().extend(l.iter().map(|x| x.to_string())); }
    fn secrets(&self) -> Vec<String> { vec![XOXB.into(), XAPP.into(), TICKET.into()] }
    fn late(&self, id: i64) -> bool { self.post(id).late }
    fn unheard(&self, id: i64) -> bool { let i = self.inside.lock().unwrap(); let p = i.posts.iter().find(|p| p.m.id == id).unwrap(); p.m.gone || p.more["trigger"].as_str().is_some_and(|t| i.refused.contains(t)) }
    fn misdirected(&self) -> Option<String> { if self.calls.lock().unwrap().iter().any(|c| c.0 == "signin" || c.0 == "download" && c.1["key"] != true) { return Some("a file was asked for where it is not, or without the key".into()) } self.calls.lock().unwrap().iter().filter(|c| c.0.starts_with("chat.") || c.0.starts_with("files.complete")).find(|(_, q)| { let r = q["channel"].as_str().or(q["channel_id"].as_str()).unwrap_or(""); r != DM && number_of(r).is_none() }).map(|(m, q)| format!("{m} went to {q}")) }
}
