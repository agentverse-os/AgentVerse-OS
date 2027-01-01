//! The dialogue in the messengers over a Telegram, a Slack (office.rs) and a workspace in miniature (tests of telegram.rs, slack.rs, msghear.rs, msgrun.rs, msgpost.rs, msglive.rs): whatever the service does goes through its real modules — the listener, the rows, the inbox, the hub, the records of
//! the bots —, the workspace is the one of the rooms (roomrig.rs `Core`), whose bots have main chats here.
//!
//! The Telegram is as strict as the real one, by its documentation (Bot API 10.5) and by what a real bot has shown of it (a message of ours takes the draft away,
//! no client has a stop on a draft): an update comes again until a request names a higher `offset`, two who ask at once throw each other out; a topic that is not
//! there is a 400, and so is a message too long, a table too wide, a mark that does not read, a button with too much in it; a message of somebody else's is not to
//! be changed, and a change that changes nothing is refused in words of its own. A request may be done and nobody hears of it (`Bad`), or be the last one the
//! service ever makes. A file is given by a number, from an address that is good for a while, and no larger one than 20 MB; it takes no document over 50 MB, no
//! photograph over 10 — nor one that is no picture, or too large in its sides.
//!
//! Beside it, at an address of its own, the recogniser of the dictation: it hears what the bytes of a voice message say, or what the test has it hear (`Tg::hears`).
mod files;
mod lives;
mod office;
#[cfg(test)]
mod more_telegram;
pub(crate) mod more_slack;
#[cfg(test)]
mod more_both;
mod scenes;
mod slack_files;
mod slack_scenes;
use crate::botinbox::Said;
use crate::channels::{self, Channel, ChannelBody};
use crate::msgrows::{self as rows, Out, Word};
use crate::roomrig::{Core, Chat, WS};
use crate::{bots, msgrun, slack, telegram, App};
use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::extract::{Path, Query, State as Of};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;
pub use crate::roomrig::{L, P, S};

pub const EAR: &str = "@stand_bot";
pub const ME: i64 = 42;
pub const CH: &str = "ch_tg";
/// The channel of Slack, and who hears it.
pub const CH_SL: &str = "ch_sl";
pub const EAR_SL: &str = "slack:A0APP0001";
pub const TOKEN: &str = "7312345678:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw-x";
pub const LINK: &str = "https://stand.example";
/// Where the bots work.
pub const DIR: &str = "/home/coder/work";

/// What goes wrong with a request to Telegram.
#[derive(Clone, Debug, PartialEq)]
pub enum Bad { /// refused, in these words
    No(u16, &'static str), /// too many: after so many seconds
    Wait(u64), /// nobody answers: not done, done
    Before, After, /// the service dies before it is done, after it
    KillBefore, KillAfter, /// nobody answers until the test says so (`go`)
    Hold, /// a file: it breaks off in the middle; it stops in the middle, and nobody says anything; it comes byte by byte, ten a second
    Cut, Stall, Drip }
/// A message of the chat. `kind`: `text` | `rich` | `file` | `photo` | `service` — a topic was made; `name`, `bytes` — of a file.
#[derive(Clone, Debug, Default)]
pub struct Msg { pub id: i64, pub topic: Option<i64>, pub ours: bool, pub kind: &'static str, pub text: String, pub reply: Option<i64>, pub buttons: Vec<Vec<(String, String)>>, pub gone: bool, pub protect: bool, pub quiet: bool, pub name: String, pub bytes: Vec<u8>, pub edits: usize, /// it was to be written anew, and that was refused for good
    pub kept: bool }
#[derive(Clone, Debug, Default)]
pub struct Topic { pub name: String, pub color: i64, pub gone: bool }
#[derive(Default)]
struct Inside { top: i64, next: i64, msgs: Vec<Msg>, topics: BTreeMap<i64, Topic>, updates: Vec<Value>, /// `getUpdates` has named an `offset` below which nothing comes any more
    settings: Value, commands: Value, drafts: Vec<(Option<i64>, i64, String, std::time::Instant)>, /// the drafts he sees now, by the topic: any message of the bot's in the chat takes them all away
    shown: BTreeMap<Option<i64>, String> }
pub type Chance = Box<dyn FnMut(&str, &Value) -> Option<Bad> + Send>;

/// What a life (lives.rs) needs of a messenger, whichever it is: what he does there, what stands there. A topic — a channel of Slack — is its number, none is outside them; a message is the number it has here, `name` is what the service calls it.
pub trait There: Send + Sync {
    fn says(&self, topic: Option<i64>, text: &str) -> i64;
    fn replies(&self, topic: Option<i64>, to: i64, text: &str) -> i64;
    fn forwards(&self, topic: Option<i64>, text: &str) -> i64;
    /// Something no bot is given, and the key of the line that says so.
    fn cannot(&self, topic: Option<i64>, k: u64) -> i64;
    fn line_of(&self, id: i64) -> String;
    /// A command, and the key of the line that answers it.
    fn commands(&self, topic: Option<i64>, c: &str) -> (i64, String);
    fn edits(&self, id: i64, text: &str);
    fn pressed(&self, id: i64, data: &str);
    /// "Stop" at what is typed there: which word's that was.
    fn stops(&self, topic: i64) -> Option<i64>;
    /// A file of his. Its message, and the name the bot has it under; several sent at once, when they come in one message here. None — there is no such thing.
    fn sends(&self, topic: Option<i64>, f: &Sends) -> Option<(i64, String)>;
    fn sends_at_once(&self, _topic: Option<i64>, _l: &[Sends]) -> Option<(i64, Vec<String>)> { None }
    /// He speaks, now and then in reply to message `to`.
    fn speaks(&self, topic: Option<i64>, words: &str, to: Option<i64>) -> Option<i64>;
    /// Somebody else writes, or sends a file: its number. The numbers of all that were asked for.
    fn stranger(&self, k: u64) -> Option<String>;
    fn fetched(&self) -> Vec<String>;
    fn deletes_topic(&self, id: i64);
    /// The topics that stand there; every message that was ever there.
    fn stand(&self) -> Vec<i64>;
    fn ever(&self) -> Vec<Msg>;
    fn all(&self) -> Vec<Msg> { self.ever().into_iter().filter(|m| !m.gone).collect() }
    fn msg(&self, id: i64) -> Msg { self.ever().into_iter().find(|m| m.id == id).unwrap() }
    fn name(&self, id: i64) -> String;
    fn number(&self, name: &str) -> i64;
    fn place(&self, topic: Option<i64>) -> Option<String>;
    fn topic(&self, place: &str) -> i64;
    /// What it has said and nobody has confirmed.
    fn owed(&self) -> usize;
    fn owes(&self) -> String;
    fn taken(&self) -> &AtomicBool;
    fn chance(&self) -> &Mutex<Option<Chance>>;
    fn killed(&self) -> &tokio::sync::Notify;
    /// One of `ODD` things only this one does; whether message `id` came to us behind what was said after it, for none of our doing.
    fn odd(&self, k: u64) -> Option<&'static str>;
    fn late(&self, _id: i64) -> bool { false }
    /// Nobody can have heard it: there was no way for it to us, and there is none.
    fn unheard(&self, _id: i64) -> bool { false }
    fn heals(&self) {}
    fn moves_on(&self) {}
    /// What it does not know, in some lives.
    fn may_do_without(&self, seed: u64);
    fn secrets(&self) -> Vec<String>;
    /// A request that went to somebody else than him.
    fn misdirected(&self) -> Option<String>;
}
pub const ODD: u64 = 12;
/// A file he sends: its kind, as Telegram names it, its name, its bytes, the words under it (none — without); somebody else's, which he has forwarded; larger than a bot is given; one of several sent at once, and of which.
pub struct Sends { pub kind: &'static str, pub name: String, pub bytes: Vec<u8>, pub words: String, pub theirs: bool, pub big: bool, pub album: String }
impl There for Tg {
    fn says(&self, topic: Option<i64>, text: &str) -> i64 { Tg::says(self, topic, text) }
    fn replies(&self, topic: Option<i64>, to: i64, text: &str) -> i64 { Tg::replies(self, topic, to, text) }
    fn forwards(&self, topic: Option<i64>, text: &str) -> i64 { self.says_with(topic, text, json!({ "forward_origin": { "type": "user", "sender_user": { "id": 9, "first_name": "Anna" } } })) }
    fn cannot(&self, topic: Option<i64>, k: u64) -> i64 { self.says_with(topic, "", if k == 0 { json!({ "sticker": {} }) } else { json!({ "location": {} }) }) }
    fn line_of(&self, id: i64) -> String { format!("no:tg:{CH}:{id}") }
    fn commands(&self, topic: Option<i64>, c: &str) -> (i64, String) { let id = Tg::says(self, topic, c); (id, format!("re:tg:{CH}:{id}")) }
    fn edits(&self, id: i64, text: &str) { Tg::edits(self, id, text) }
    fn pressed(&self, id: i64, data: &str) { Tg::pressed(self, id, data) }
    fn stops(&self, topic: i64) -> Option<i64> { let d = self.draft_in(topic)?; Tg::stops(self, topic).then_some(d) }
    fn sends(&self, topic: Option<i64>, f: &Sends) -> Option<(i64, String)> {
        let mut m = self.file(f.kind, &f.name, &f.bytes);
        if f.big { for (_, v) in m.as_object_mut().unwrap() { v["file_size"] = json!(21 * 1024 * 1024); } }
        if !f.words.is_empty() { m["caption"] = json!(f.words); }
        if f.theirs { m["forward_origin"] = json!({ "type": "user", "sender_user": { "id": 9, "first_name": "Anna" } }); }
        if !f.album.is_empty() { m["media_group_id"] = json!(f.album); }
        let id = self.says_with(topic, "", m);
        // (a photograph has no name of its own)
        Some((id, if f.kind == "photo" { format!("photo-{id}.jpg") } else { f.name.clone() }))
    }
    fn speaks(&self, topic: Option<i64>, words: &str, to: Option<i64>) -> Option<i64> { Some(Tg::sends(self, topic, "voice", "", words.as_bytes(), "", to.map_or(json!({}), |m| self.reply(m)))) }
    fn stranger(&self, k: u64) -> Option<String> {
        match k {
            0 => self.other(9, json!({ "id": 9, "type": "private", "first_name": "Foreign" }), "FOREIGN"),
            1 => self.other(9, json!({ "id": ME, "type": "private" }), "/stop FOREIGN"),
            _ => { let kind = ["document", "voice"][self.clock.load(SeqCst) % 2]; let m = self.file(kind, "FOREIGN.pdf", "FOREIGN".as_bytes()); let id = m[kind]["file_id"].as_str().unwrap().to_string(); self.other_with(9, json!({ "id": 9, "type": "private" }), m); return Some(id) }
        }
        None
    }
    fn fetched(&self) -> Vec<String> { self.bodies("getFile").iter().filter_map(|q| q["file_id"].as_str().map(str::to_string)).collect() }
    fn deletes_topic(&self, id: i64) { Tg::deletes_topic(self, id) }
    fn stand(&self) -> Vec<i64> { Tg::stand(self) }
    fn ever(&self) -> Vec<Msg> { Tg::ever(self) }
    fn name(&self, id: i64) -> String { id.to_string() }
    fn number(&self, name: &str) -> i64 { name.parse().unwrap() }
    fn place(&self, topic: Option<i64>) -> Option<String> { topic.map(|t| t.to_string()) }
    fn topic(&self, place: &str) -> i64 { place.parse().unwrap() }
    fn owed(&self) -> usize { Tg::owed(self) }
    fn owes(&self) -> String { Tg::owes(self) }
    fn taken(&self) -> &AtomicBool { &self.taken }
    fn chance(&self) -> &Mutex<Option<Chance>> { &self.chance }
    fn killed(&self) -> &tokio::sync::Notify { &self.killed }
    fn odd(&self, _: u64) -> Option<&'static str> { None }
    fn may_do_without(&self, seed: u64) { let mut l = self.lacks.lock().unwrap(); if seed % 5 == 1 { l.push("sendRichMessageDraft".into()); } if seed % 7 == 3 { l.push("sendRichMessage".into()); } }
    fn secrets(&self) -> Vec<String> { vec![TOKEN.into()] }
    fn misdirected(&self) -> Option<String> { self.calls.lock().unwrap().iter().filter(|c| !matches!(c.0.as_str(), "getUpdates" | "setMySettings" | "setMyCommands" | "answerCallbackQuery" | "getMe" | "getFile" | "download")).find(|(_, q)| q["chat_id"] != ME && q["chat_id"] != ME.to_string()).map(|(m, q)| format!("{m} went to {}", q["chat_id"])) }
}
#[derive(Default)]
pub struct Tg {
    pub base: Mutex<String>, inside: Mutex<Inside>,
    /// the next request of this method goes wrong
    pub wrong: Mutex<Vec<(String, Bad)>>, /// … or any that this one says, by its method and its body
    pub chance: Mutex<Option<Chance>>,
    /// every request: the method, the body
    pub calls: Mutex<Vec<(String, Value)>>,
    /// somebody else asks for the updates
    pub taken: AtomicBool,
    /// the files that were sent to it, as they came
    got: Mutex<Vec<Vec<u8>>>,
    pub killed: tokio::sync::Notify, pub go: tokio::sync::Notify,
    /// it knows no such method (`sendRichMessageDraft`)
    pub lacks: Mutex<Vec<String>>,
    /// the clock of the test, s
    pub clock: AtomicUsize,
    /// the polls that wait for something now
    pub polls: AtomicUsize,
    /// what it has by its numbers; where each was last said to lie, and how often that was said
    pub files: Mutex<BTreeMap<String, Vec<u8>>>, pub paths: Mutex<Vec<(String, String)>>,
    /// what the recogniser says of the next voice messages: words, or a refusal; None — nobody answers. (Without any it reads them out of the bytes.) What it was asked, by the language and the first bytes
    pub hears: Mutex<std::collections::VecDeque<Option<(u16, String)>>>, pub spoken: Mutex<Vec<String>>,
}
/// A picture of this size, as far as its head tells it.
pub fn png(w: u32, h: u32, more: usize) -> Vec<u8> { let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec(); b.extend(w.to_be_bytes()); b.extend(h.to_be_bytes()); b.extend(vec![7u8; more]); b }
/// "Stopped · 20:10", whenever that was; with the day before it, when the clock of the scene is in another day than the real one.
pub fn timeless(t: &str) -> String { match t.split_once("Stopped · ") { Some((a, b)) if b.rsplit(", ").next().unwrap_or("").len() == 5 && b.len() <= 12 => format!("{a}Stopped · 00:00"), _ => t.to_string() } }
fn refused(code: u16, words: &str) -> Response { (StatusCode::from_u16(code).unwrap(), Json(json!({ "ok": false, "error_code": code, "description": words }))).into_response() }
fn done(v: Value) -> Response { Json(json!({ "ok": true, "result": v })).into_response() }
impl Tg {
    // ---- what the person does ----

    fn update(&self, i: &mut Inside, what: &str, v: Value) -> i64 { i.next += 1; let n = i.next; i.updates.push(json!({ "update_id": n, what: v })); n }
    fn chat() -> Value { json!({ "id": ME, "type": "private", "first_name": "Alexey" }) }
    /// The owner writes in topic `topic`; `more` — what the message has besides, or in place of its text. Its number.
    pub fn says_with(&self, topic: Option<i64>, text: &str, more: Value) -> i64 {
        let mut i = self.inside.lock().unwrap();
        i.top += 1;
        let id = i.top;
        let mut m = json!({ "message_id": id, "date": self.clock.load(SeqCst), "chat": Self::chat(), "from": { "id": ME, "first_name": "Alexey" } });
        if !text.is_empty() { m["text"] = json!(text); }
        if let Some(t) = topic {
            (m["message_thread_id"], m["is_topic_message"]) = (json!(t), json!(true));
            // (a message in a topic answers by itself to the one that has made it)
            m["reply_to_message"] = json!({ "message_id": t, "chat": Self::chat(), "forum_topic_created": { "name": i.topics.get(&t).map(|t| t.name.clone()).unwrap_or_default() } });
        }
        if let Some(o) = more.as_object() { for (k, v) in o { m[k.as_str()] = v.clone(); } }
        i.msgs.push(Msg { id, topic, kind: "text", text: text.into(), ..Default::default() });
        self.update(&mut i, "message", m);
        id
    }
    pub fn says(&self, topic: Option<i64>, text: &str) -> i64 { self.says_with(topic, text, json!({})) }
    /// A file of his, as a message of kind `kind` (`photo`, `document`, `voice`, …): what Telegram says of it — `size` in place of the true one, when that is to be another.
    pub fn file(&self, kind: &str, name: &str, bytes: &[u8]) -> Value {
        let id = { let mut f = self.files.lock().unwrap(); let id = format!("FILE{:04}", f.len()); f.insert(id.clone(), bytes.to_vec()); id };
        let one = |id: &str, more: Value| { let mut v = json!({ "file_id": id, "file_unique_id": format!("u{id}"), "file_size": bytes.len() }); for (k, x) in more.as_object().unwrap() { v[k.as_str()] = x.clone(); } v };
        match kind {
            // (every size of a photograph is a file of its own: the last one is the largest)
            "photo" => json!({ "photo": [one("SMALL", json!({ "width": 90, "height": 60, "file_size": 900 })), one(&id, json!({ "width": 1280, "height": 853 }))] }),
            "voice" => json!({ "voice": one(&id, json!({ "duration": 4, "mime_type": "audio/ogg" })) }),
            // (an animation comes as a document as well)
            "animation" => json!({ "animation": one(&id, json!({ "file_name": name })), "document": one(&id, json!({ "file_name": name })) }),
            k => { let mut v = json!({}); v[k] = if name.is_empty() { one(&id, json!({})) } else { one(&id, json!({ "file_name": name })) }; v }
        }
    }
    /// He sends it, with these words under it, and what the message has besides.
    pub fn sends(&self, topic: Option<i64>, kind: &str, name: &str, bytes: &[u8], caption: &str, more: Value) -> i64 {
        let mut m = self.file(kind, name, bytes);
        if !caption.is_empty() { m["caption"] = json!(caption); }
        for (k, v) in more.as_object().unwrap() { m[k.as_str()] = v.clone(); }
        self.says_with(topic, "", m)
    }
    /// … in reply to message `to`.
    pub fn replies(&self, topic: Option<i64>, to: i64, text: &str) -> i64 { self.says_with(topic, text, self.reply(to)) }
    /// What a message has besides when it is a reply to `to`.
    pub fn reply(&self, to: i64) -> Value {
        let m = self.msg(to);
        let mut r = json!({ "message_id": to, "chat": Self::chat(), "from": { "id": if m.ours { 7 } else { ME }, "is_bot": m.ours } });
        // (a rich message has no text for whoever replies to it)
        if m.kind == "text" { r["text"] = json!(m.text); }
        json!({ "reply_to_message": r })
    }
    pub fn edits(&self, id: i64, text: &str) { self.edits_with(id, text, json!({})) }
    pub fn edits_with(&self, id: i64, text: &str, more: Value) {
        let mut i = self.inside.lock().unwrap();
        let topic = { let m = i.msgs.iter_mut().find(|m| m.id == id).unwrap(); m.text = text.into(); m.topic };
        let mut m = json!({ "message_id": id, "date": self.clock.load(SeqCst), "edit_date": self.clock.load(SeqCst), "chat": Self::chat(), "from": { "id": ME }, "text": text });
        if let Some(t) = topic { m["message_thread_id"] = json!(t); }
        for (k, v) in more.as_object().unwrap() { m[k.as_str()] = v.clone(); }
        self.update(&mut i, "edited_message", m);
    }
    /// He presses the button of message `id` that says `label`; whether there is one.
    pub fn presses(&self, id: i64, label: &str) -> bool {
        let data = self.msg(id).buttons.iter().flatten().find(|b| b.0 == label).map(|b| b.1.clone());
        let Some(d) = data else { return false };
        self.pressed(id, &d);
        true
    }
    pub fn pressed(&self, id: i64, data: &str) {
        let m = self.msg(id);
        let mut i = self.inside.lock().unwrap();
        let mut on = json!({ "message_id": id, "chat": Self::chat(), "text": m.text });
        if let Some(t) = m.topic { on["message_thread_id"] = json!(t); }
        let n = i.next + 1;
        self.update(&mut i, "callback_query", json!({ "id": format!("cb{n}"), "from": { "id": ME }, "message": on, "data": data }));
    }
    /// "Stop" at the draft that stands in topic `topic`; whether one does.
    pub fn stops(&self, topic: i64) -> bool { self.stops_draft(topic).is_some() }
    /// … and which one that was.
    pub fn stops_draft(&self, topic: i64) -> Option<i64> {
        let mut i = self.inside.lock().unwrap();
        let d = i.drafts.iter().rev().find(|d| d.0 == Some(topic)).map(|d| d.1)?;
        self.update(&mut i, "stopped_message_generation", json!({ "chat": Self::chat(), "from": { "id": ME }, "message_thread_id": topic, "draft_id": d }));
        Some(d)
    }
    /// An update of this kind that says no more than `v`.
    pub fn raw(&self, what: &str, v: Value) { let mut i = self.inside.lock().unwrap(); self.update(&mut i, what, v); }
    /// Somebody else — another person, or the owner in another chat — says this to the bot: his message has the next number of the bot's, as all have.
    pub fn other(&self, from: i64, chat: Value, text: &str) { self.other_with(from, chat, json!({ "text": text })) }
    /// … or sends this.
    pub fn other_with(&self, from: i64, chat: Value, more: Value) { let mut i = self.inside.lock().unwrap(); i.top += 1; let mut v = json!({ "message_id": i.top, "date": self.clock.load(SeqCst), "chat": chat, "from": { "id": from } }); for (k, x) in more.as_object().unwrap() { v[k.as_str()] = x.clone(); } self.update(&mut i, "message", v); }
    /// There have been so many messages in the chat before.
    pub fn had(&self, n: i64) { self.inside.lock().unwrap().top = n; }
    /// The next update has this number.
    pub fn numbers_from(&self, n: i64) { self.inside.lock().unwrap().next = n - 1; }
    /// He deletes a message there, of his or of the bot's.
    pub fn deletes(&self, id: i64) { self.inside.lock().unwrap().msgs.iter_mut().find(|m| m.id == id).unwrap().gone = true; }
    pub fn deletes_topic(&self, id: i64) { let mut i = self.inside.lock().unwrap(); i.topics.get_mut(&id).unwrap().gone = true; for m in i.msgs.iter_mut().filter(|m| m.topic == Some(id)) { m.gone = true; } }

    // ---- what stands there ----

    pub fn msg(&self, id: i64) -> Msg { self.inside.lock().unwrap().msgs.iter().find(|m| m.id == id).cloned().unwrap() }
    /// Every message that was ever there.
    pub fn ever(&self) -> Vec<Msg> { self.inside.lock().unwrap().msgs.clone() }
    /// The topics that stand there.
    pub fn stand(&self) -> Vec<i64> { self.inside.lock().unwrap().topics.iter().filter(|(_, t)| !t.gone).map(|(n, _)| *n).collect() }
    /// The draft that was written last in a topic, by its number.
    pub fn draft_in(&self, topic: i64) -> Option<i64> { self.inside.lock().unwrap().drafts.iter().rev().find(|d| d.0 == Some(topic)).map(|d| d.1) }
    pub fn all(&self) -> Vec<Msg> { self.inside.lock().unwrap().msgs.iter().filter(|m| !m.gone).cloned().collect() }
    pub fn topics(&self) -> Vec<(String, i64)> { self.inside.lock().unwrap().topics.values().filter(|t| !t.gone).map(|t| (t.name.clone(), t.color)).collect() }
    pub fn topic(&self, name: &str) -> i64 { self.inside.lock().unwrap().topics.iter().rev().find(|(_, t)| t.name == name && !t.gone).map(|(n, _)| *n).unwrap_or_else(|| panic!("no topic “{name}”")) }
    /// What stands in a topic, or outside all of them: "me" or "bot", the words; `↩` — a reply to message so and so, in brackets
    /// the buttons.
    pub fn feed(&self, topic: Option<i64>) -> Vec<String> {
        self.all().iter().filter(|m| m.topic == topic && m.kind != "service").map(|m| format!("{}{}: {}{}", if m.ours { "bot" } else { "me" }, m.reply.map(|n| format!("↩{n}")).unwrap_or_default(), match m.kind { "file" if m.text.contains("/answer.md") || m.name == "answer.md" => "[file]".to_string(), "file" => format!("[{}]", m.name), "photo" => format!("[photo {}]", m.name), _ => timeless(&m.text) }, if m.buttons.is_empty() { String::new() } else { format!(" [{}]", m.buttons.iter().flatten().map(|b| b.0.as_str()).collect::<Vec<_>>().join("|")) })).collect()
    }
    /// … without the lines of state.
    pub fn said(&self, topic: Option<i64>) -> Vec<String> { self.feed(topic).into_iter().filter(|m| !m.ends_with(&format!("[{}]", crate::msgtext::STOP))).collect() }
    /// The last message of the bot's in a topic.
    pub fn last(&self, topic: Option<i64>) -> Msg { self.all().into_iter().rfind(|m| m.ours && m.topic == topic && m.kind != "service").expect("nothing of the bot's there") }
    pub fn drafts(&self) -> Vec<String> { self.inside.lock().unwrap().drafts.iter().map(|d| d.2.clone()).collect() }
    /// The draft he sees in a topic now.
    pub fn typed(&self, topic: Option<i64>) -> Option<String> { self.inside.lock().unwrap().shown.get(&topic).cloned() }
    /// … and the pauses between them, ms.
    pub fn draft_gaps(&self) -> Vec<u128> { self.inside.lock().unwrap().drafts.windows(2).map(|w| w[1].3.duration_since(w[0].3).as_millis()).collect() }
    pub fn settings(&self) -> (Value, Value) { let i = self.inside.lock().unwrap(); (i.settings.clone(), i.commands.clone()) }
    /// The updates nobody has confirmed.
    pub fn owed(&self) -> usize { self.inside.lock().unwrap().updates.len() }
    pub fn owes(&self) -> String { json!(self.inside.lock().unwrap().updates).to_string() }
    pub fn count(&self, method: &str) -> usize { self.calls.lock().unwrap().iter().filter(|c| c.0 == method).count() }
    pub fn bodies(&self, method: &str) -> Vec<Value> { self.calls.lock().unwrap().iter().filter(|c| c.0 == method).map(|c| c.1.clone()).collect() }
    pub fn next_is(&self, method: &str, b: Bad) { self.wrong.lock().unwrap().push((method.into(), b)); }

    // ---- the server ----

    async fn answer(self: Arc<Self>, method: String, q: Value) -> Response {
        self.calls.lock().unwrap().push((method.clone(), q.clone()));
        if self.lacks.lock().unwrap().contains(&method) { return refused(404, "Not Found: method not found") }
        let bad = { let mut w = self.wrong.lock().unwrap(); w.iter().position(|x| x.0 == method).map(|k| w.remove(k).1) }.or_else(|| self.chance.lock().unwrap().as_mut().and_then(|f| f(&method, &q)));
        let gone = || (StatusCode::BAD_GATEWAY, "Bad Gateway").into_response();
        match bad {
            None => self.does(&method, &q).await,
            Some(Bad::No(code, w)) => { if method == "editMessageText" { if let Some(m) = self.inside.lock().unwrap().msgs.iter_mut().find(|m| Some(m.id) == q["message_id"].as_i64()) { m.kept = true; } } refused(code, w) }
            Some(Bad::Wait(s)) => (StatusCode::TOO_MANY_REQUESTS, Json(json!({ "ok": false, "error_code": 429, "description": format!("Too Many Requests: retry after {s}"), "parameters": { "retry_after": s } }))).into_response(),
            Some(Bad::Before) => gone(),
            Some(Bad::After) => { self.does(&method, &q).await; gone() }
            Some(Bad::KillBefore) => { self.killed.notify_one(); std::future::pending().await }
            Some(Bad::KillAfter) => { self.does(&method, &q).await; self.killed.notify_one(); std::future::pending().await }
            Some(Bad::Hold) => { self.go.notified().await; self.does(&method, &q).await }
            Some(Bad::Cut | Bad::Stall | Bad::Drip) => gone(),
        }
    }
    async fn does(&self, method: &str, q: &Value) -> Response {
        if method == "getUpdates" { return self.updates(q).await }
        let n = |k: &str| q[k].as_i64();
        let mut i = self.inside.lock().unwrap();
        if method == "getMe" { return done(json!({ "id": 7, "is_bot": true, "username": &EAR[1..] })) }
        if method == "setMySettings" { i.settings = q.clone(); return done(json!(true)) }
        if method == "setMyCommands" { i.commands = q.clone(); return done(json!(true)) }
        if method == "answerCallbackQuery" { return if q["callback_query_id"].is_string() { done(json!(true)) } else { refused(400, "Bad Request: query is too old") } }
        if method == "getFile" {
            let id = q["file_id"].as_str().unwrap_or("").to_string();
            let Some(n) = self.files.lock().unwrap().get(&id).map(Vec::len) else { return refused(400, "Bad Request: wrong file_id or the file is temporarily unavailable") };
            if n > 20 * 1024 * 1024 { return refused(400, "Bad Request: file is too big") }
            let mut p = self.paths.lock().unwrap();
            let path = format!("documents/file_{}.bin", p.len());
            p.push((path.clone(), id.clone()));
            return done(json!({ "file_id": id, "file_size": n, "file_path": path }))
        }
        // (a multipart form has everything in words)
        if n("chat_id").or_else(|| q["chat_id"].as_str()?.parse().ok()) != Some(ME) { return refused(400, "Bad Request: chat not found") }
        let topic = n("message_thread_id").or_else(|| q["message_thread_id"].as_str()?.parse().ok());
        if let Some(t) = topic { if !matches!(method, "editForumTopic") && i.topics.get(&t).is_none_or(|t| t.gone) { return refused(400, "Bad Request: message thread not found") } }
        let mut buttons = Vec::new();
        for r in q["reply_markup"]["inline_keyboard"].as_array().into_iter().flatten() {
            let r: Vec<(String, String)> = r.as_array().unwrap().iter().map(|b| (b["text"].as_str().unwrap().to_string(), b["callback_data"].as_str().unwrap().to_string())).collect();
            if r.iter().any(|b| b.0.trim().is_empty() || b.1.is_empty() || b.1.len() > 64) { return refused(400, "Bad Request: BUTTON_DATA_INVALID") }
            buttons.push(r);
        }
        let text = match method {
            "sendMessage" | "editMessageText" => {
                let t = q["text"].as_str().unwrap_or("");
                let plain = if q["parse_mode"] == "HTML" { match unmarked(t) { Ok(p) => p, Err(w) => return refused(400, &format!("Bad Request: can't parse entities: {w}")) } } else { t.to_string() };
                if plain.trim().is_empty() { return refused(400, "Bad Request: message text is empty") }
                if plain.encode_utf16().count() > 4096 { return refused(400, "Bad Request: message is too long") }
                plain
            }
            "sendRichMessage" | "sendRichMessageDraft" => { let t = q["rich_message"]["markdown"].as_str().unwrap_or(""); if t.trim().is_empty() { return refused(400, "Bad Request: message text is empty") } if let Some(w) = too_much(t) { return refused(400, w) } t.to_string() }
            _ => String::new(),
        };
        match method {
            "sendChatAction" => done(json!(true)),
            "sendRichMessageDraft" => { let d = n("draft_id").unwrap(); assert!(d > 0 && d <= i32::MAX as i64); i.shown.insert(topic, text.clone()); i.drafts.push((topic, d, text, std::time::Instant::now())); done(json!(true)) }
            "sendMessage" | "sendRichMessage" | "sendDocument" | "sendPhoto" => {
                let file = if method == "sendPhoto" { &q["photo"] } else { &q["document"] };
                let bytes = file["at"].as_u64().and_then(|k| self.got.lock().unwrap().get(k as usize).cloned()).unwrap_or_default();
                if method == "sendDocument" && bytes.is_empty() { return refused(400, "Bad Request: file must be non-empty") }
                if bytes.len() > 50 * 1024 * 1024 { return refused(413, "Request Entity Too Large") }
                if method == "sendPhoto" { let s = crate::roomfiles::side(&bytes); if bytes.len() > 10 * 1024 * 1024 || bots::sniff(&bytes).is_none() || !(1..=8_000).contains(&s) { return refused(400, "Bad Request: PHOTO_INVALID_DIMENSIONS") } }
                let r = &q["reply_parameters"];
                let r = r.as_str().map_or(r.clone(), |t| serde_json::from_str(t).unwrap());
                let reply = r["message_id"].as_i64();
                if let Some(n) = reply { if !i.msgs.iter().any(|m| m.id == n && !m.gone && m.topic == topic) && r["allow_sending_without_reply"] != true { return refused(400, "Bad Request: message to be replied not found") } }
                i.top += 1;
                i.shown.clear();
                let id = i.top;
                i.msgs.push(Msg { id, topic, ours: true, quiet: q["disable_notification"] == true || q["disable_notification"] == "true", kind: match method { "sendMessage" => "text", "sendRichMessage" => "rich", "sendPhoto" => "photo", _ => "file" }, text: if bytes.is_empty() { text } else { String::from_utf8_lossy(&bytes[..bytes.len().min(300_000)]).into_owned() }, name: file["name"].as_str().unwrap_or("").into(), bytes, reply, buttons, protect: q["protect_content"] == true || q["protect_content"] == "true", ..Default::default() });
                done(json!({ "message_id": id, "chat": Self::chat() }))
            }
            "editMessageText" | "editMessageReplyMarkup" | "deleteMessage" => {
                let Some(m) = i.msgs.iter_mut().find(|m| Some(m.id) == n("message_id") && !m.gone) else { return refused(400, if method == "deleteMessage" { "Bad Request: message to delete not found" } else { "Bad Request: message to edit not found" }) };
                if !m.ours || m.kind == "service" { return refused(400, "Bad Request: message can't be edited") }
                if method == "deleteMessage" { m.gone = true; return done(json!(true)) }
                if m.buttons == buttons && (method == "editMessageReplyMarkup" || m.text == text) { return refused(400, "Bad Request: message is not modified: specified new message content and reply markup are exactly the same as a current content and reply markup of the message") }
                if method == "editMessageText" { m.text = text; }
                (m.buttons, m.edits) = (buttons, m.edits + 1);
                done(json!({ "message_id": m.id }))
            }
            "createForumTopic" => {
                if i.settings["has_topics_enabled"] != true { return refused(400, "Bad Request: the chat is not a forum") }
                let name = q["name"].as_str().unwrap_or("").to_string();
                if name.is_empty() || name.chars().count() > 128 { return refused(400, "Bad Request: invalid topic name") }
                i.top += 1;
                let id = i.top;
                i.shown.clear();
                i.msgs.push(Msg { id, topic: Some(id), ours: true, kind: "service", ..Default::default() });
                i.topics.insert(id, Topic { name: name.clone(), color: n("icon_color").unwrap_or(0), gone: false });
                done(json!({ "message_thread_id": id, "name": name }))
            }
            "editForumTopic" => {
                let name = q["name"].as_str().unwrap_or("").to_string();
                match i.topics.get_mut(&topic.unwrap_or(0)) { Some(t) if !t.gone => { if t.name == name { return refused(400, "Bad Request: TOPIC_NOT_MODIFIED") } t.name = name; done(json!(true)) } _ => refused(400, "Bad Request: TOPIC_ID_INVALID") }
            }
            m => refused(404, &format!("Not Found: {m}")),
        }
    }
    async fn updates(&self, q: &Value) -> Response {
        if self.taken.load(SeqCst) { return refused(409, "Conflict: terminated by other getUpdates request; make sure that only one bot instance is running") }
        // (a long poll: it is answered as soon as there is something, or when its time is over)
        let of = |i: &Inside| -> Vec<Value> { let allowed: Vec<&str> = q["allowed_updates"].as_array().unwrap().iter().filter_map(|x| x.as_str()).collect(); i.updates.iter().filter(|u| allowed.iter().any(|k| u.get(*k).is_some())).take(q["limit"].as_u64().unwrap_or(100) as usize).cloned().collect() };
        if let Some(n) = q["offset"].as_i64().filter(|n| *n > 0) { self.inside.lock().unwrap().updates.retain(|u| u["update_id"].as_i64().unwrap() >= n); }
        let end = std::time::Instant::now() + Duration::from_secs(q["timeout"].as_u64().unwrap_or(0));
        self.polls.fetch_add(1, SeqCst);
        let page = loop { let page = of(&self.inside.lock().unwrap()); if !page.is_empty() || std::time::Instant::now() >= end { break page } tokio::time::sleep(Duration::from_millis(3)).await; };
        self.polls.fetch_sub(1, SeqCst);
        done(json!(page))
    }
}
/// The words of a message set in HTML, as they are seen; an error — it does not read.
fn unmarked(t: &str) -> Result<String, String> {
    let (mut out, mut open, mut rest) = (String::new(), Vec::new(), t);
    while let Some(k) = rest.find(['<', '&']) {
        out.push_str(&rest[..k]);
        rest = &rest[k..];
        if rest.starts_with('&') {
            let (e, c) = [("&lt;", '<'), ("&gt;", '>'), ("&amp;", '&'), ("&quot;", '"')].into_iter().find(|x| rest.starts_with(x.0)).ok_or("a bare &")?;
            out.push(c); rest = &rest[e.len()..];
            continue
        }
        let end = rest.find('>').ok_or("a tag without an end")?;
        let tag = &rest[1..end];
        let name = tag.trim_start_matches('/').split([' ', '=']).next().unwrap_or("");
        if !["b", "i", "u", "s", "a", "code", "pre", "blockquote", "tg-spoiler"].contains(&name) { return Err(format!("unsupported start tag \"{name}\"")) }
        if tag.starts_with('/') { if open.pop() != Some(name) { return Err(format!("unmatched end tag \"{name}\"")) } } else { open.push(name); }
        rest = &rest[end + 1..];
    }
    if !open.is_empty() { return Err("a tag that is not closed".into()) }
    out.push_str(rest);
    Ok(out)
}
/// What a rich message has too much of.
fn too_much(md: &str) -> Option<&'static str> {
    use pulldown_cmark::{Event, Options, Parser, Tag};
    if md.chars().count() > 32_768 { return Some("Bad Request: rich message is too long") }
    let (mut n, mut wide) = (0, 0);
    for e in Parser::new_ext(md, Options::ENABLE_TABLES) { match e { Event::Start(Tag::Table(c)) => { n += 1; wide = wide.max(c.len()); } Event::Start(Tag::Paragraph | Tag::Heading { .. } | Tag::Item | Tag::CodeBlock(_) | Tag::BlockQuote(_) | Tag::TableRow | Tag::List(_)) => n += 1, _ => {} } }
    if n > 500 { Some("Bad Request: rich message has too many blocks") } else if wide > 20 { Some("Bad Request: rich message table has too many columns") } else { None }
}
/// The fields of a multipart form: a word each; a file — its name, and which of those that came it is (`Tg::got`).
fn fields(b: &[u8], tg: &Tg) -> Value {
    let find = |from: usize, what: &[u8]| b[from..].windows(what.len()).position(|w| w == what).map(|i| i + from);
    let mut out = json!({});
    let Some(end) = find(0, b"\r\n") else { return out };
    let mark = [b"\r\n", &b[..end]].concat();
    let mut at = end + 2;
    while let (Some(body), Some(next)) = (find(at, b"\r\n\r\n"), find(at, &mark)) {
        let head = String::from_utf8_lossy(&b[at..body]).into_owned();
        let of = |k: &str| head.split(&format!("{k}=\"")).nth(1).and_then(|r| r.split('"').next()).map(str::to_string);
        let data = &b[(body + 4).min(next)..next];
        if let Some(n) = of("; name") { out[n] = match of("filename") { Some(f) => { let mut g = tg.got.lock().unwrap(); g.push(data.to_vec()); json!({ "name": f, "at": g.len() - 1 }) } None => json!(String::from_utf8_lossy(data)) }; }
        at = next + mark.len() + 2;
    }
    out
}
/// A file byte by byte, ten a second.
fn drip(b: Vec<u8>) -> Response { let n = b.len(); let s = futures_util::stream::unfold((bytes::Bytes::from(b), 0), |(b, k)| async move { if k >= b.len() { return None } tokio::time::sleep(Duration::from_millis(100)).await; Some((Ok::<_, std::io::Error>(b.slice(k..k + 1)), (b, k + 1))) }); Response::builder().header("content-length", n).body(axum::body::Body::from_stream(s)).unwrap() }
/// Half of a file, and it breaks off (`end`), or nothing more comes. (It says how much there is to come, whatever comes of it.)
fn half(b: &[u8], end: bool) -> Response { let (n, first) = (b.len(), bytes::Bytes::from(b[..b.len() / 2].to_vec())); let s = futures_util::stream::unfold(0, move |k| { let first = first.clone(); async move { match k { 0 => Some((Ok::<_, std::io::Error>(first), 1)), _ if end => Some((Err(std::io::Error::other("cut")), 2)), _ => std::future::pending().await } } }); Response::builder().header("content-length", n).body(axum::body::Body::from_stream(s)).unwrap() }
async fn serve(tg: Arc<Tg>, l: tokio::net::TcpListener) {
    type T = Of<Arc<Tg>>;
    let r = axum::Router::new().route("/bot{token}/{method}", axum::routing::post(|Of(t): T, Path((token, method)): Path<(String, String)>, req: axum::extract::Request| async move {
        if token != TOKEN { return refused(401, "Unauthorized") }
        let form = req.headers().get("content-type").and_then(|c| c.to_str().ok()).is_some_and(|c| c.starts_with("multipart/"));
        // (a request that breaks off — the service has died over a file — is none)
        let Ok(bytes) = axum::body::to_bytes(req.into_body(), 64 * 1024 * 1024).await else { return refused(400, "Bad Request: the request is not whole") };
        let q = if form { fields(&bytes, &t) } else { serde_json::from_slice(&bytes).unwrap_or(Value::Null) };
        // (it says what time it is, by its own clock)
        let mut r = t.clone().answer(method, q).await;
        if let Some(at) = chrono::DateTime::from_timestamp(t.clock.load(SeqCst) as i64, 0) { r.headers_mut().insert("date", at.to_rfc2822().parse().unwrap()); }
        r
    })).route("/file/bot{token}/{*path}", axum::routing::get(|Of(t): T, Path((token, path)): Path<(String, String)>| async move {
        if token != TOKEN { return refused(401, "Unauthorized") }
        t.calls.lock().unwrap().push(("download".into(), json!({ "path": path })));
        let bad = { let mut w = t.wrong.lock().unwrap(); w.iter().position(|x| x.0 == "download").map(|k| w.remove(k).1) }.or_else(|| t.chance.lock().unwrap().as_mut().and_then(|f| f("download", &Value::Null)));
        let of = t.paths.lock().unwrap().iter().find(|p| p.0 == path).map(|p| p.1.clone());
        let Some(b) = of.and_then(|id| t.files.lock().unwrap().get(&id).cloned()) else { return (StatusCode::NOT_FOUND, "Not Found").into_response() };
        match bad {
            None => b.into_response(),
            // (the address is good no more, and is never another file's)
            Some(Bad::No(404, _)) => { for p in t.paths.lock().unwrap().iter_mut().filter(|p| p.0 == path) { p.1.clear(); } (StatusCode::NOT_FOUND, "Not Found").into_response() }
            Some(Bad::No(..) | Bad::Before | Bad::After) => (StatusCode::BAD_GATEWAY, "Bad Gateway").into_response(),
            Some(Bad::Wait(s)) => (StatusCode::TOO_MANY_REQUESTS, [("retry-after", s.to_string())], "slow down").into_response(),
            Some(Bad::KillBefore | Bad::KillAfter) => { t.killed.notify_one(); std::future::pending().await }
            Some(Bad::Hold) => { t.go.notified().await; b.into_response() }
            Some(Bad::Cut) => half(&b, true),
            Some(Bad::Stall) => half(&b, false),
            Some(Bad::Drip) => drip(b),
        }
    })).route("/voice/v1/speech-to-text", axum::routing::post(|Of(t): T, bytes: axum::body::Bytes| async move {
        let q = fields(&bytes, &t);
        let b = q["file"]["at"].as_u64().map(|k| t.got.lock().unwrap()[k as usize].clone()).unwrap_or_default();
        let read = String::from_utf8_lossy(&b).into_owned();
        t.spoken.lock().unwrap().push(format!("{} {} {}", q["language_code"].as_str().unwrap_or("-"), q["file"]["name"].as_str().unwrap_or(""), read.chars().take(40).collect::<String>()));
        let next = t.hears.lock().unwrap().pop_front();
        match next { None => Json(json!({ "text": read, "language_code": "ru" })).into_response(), Some(Some((200, w))) => Json(json!({ "text": w })).into_response(), Some(Some((c, w))) => (StatusCode::from_u16(c).unwrap(), Json(json!({ "detail": { "message": w } }))).into_response(), Some(None) => { t.go.notified().await; Json(json!({ "text": read })).into_response() } }
    })).layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)).with_state(tg.clone());
    axum::serve(l, r).await.unwrap();
}

// ---------- the workspace: what is asked of it besides what the rooms ask ----------

/// The questions the bots ask: the items that wait for the owner, by the bot and the item; what was answered, by the request; the permissions that were decided.
#[derive(Default)]
pub struct Desk { pub items: Mutex<BTreeMap<(String, u64), Value>>, pub answers: Mutex<Vec<(String, Value)>>, pub decided: Mutex<Vec<Value>>, asked: AtomicUsize }
fn none(w: &str) -> Response { (StatusCode::NOT_FOUND, Json(json!({ "error": format!("agentd: 404 — {w}") }))).into_response() }
fn off(c: &Core) -> Option<Response> { if c.stopped.load(SeqCst) { return Some((StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "workspace orbit-api is not running" }))).into_response()) } c.away.load(SeqCst).then(|| (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer: connection refused" }))).into_response()) }
pub(crate) fn routes(desk: Arc<Desk>) -> axum::Router<Arc<Core>> {
    type C = Of<Arc<Core>>;
    type Q = Query<HashMap<String, String>>;
    let (d1, d2) = (desk.clone(), desk);
    axum::Router::new()
        .route("/api/internal/secrets/{scope}/{key}", axum::routing::get(|Path((scope, key)): Path<(String, String)>| async move { Json(json!({ "value": match (scope.ends_with(CH), key.as_str()) { (true, _) => TOKEN, (_, "app") => office::XAPP, _ => office::XOXB } })) }).put(|| async { StatusCode::NO_CONTENT }))
        .route("/api/internal/secrets/{scope}", axum::routing::delete(|| async { StatusCode::NO_CONTENT }))
        .route("/api/projects/{p}/workspace/start", axum::routing::post(|Of(c): C| async move { c.calls.lock().unwrap().push("start".into()); c.stopped.store(false, SeqCst); Json(json!({ "workspace": { "status": "starting" } })) }))
        .route("/api/projects/{p}/sessions/{id}/ws", axum::routing::get(|Of(c): C, Path((_, id)): Path<(String, String)>, Query(q): Q, ws: WebSocketUpgrade| async move {
            if let Some(r) = off(&c) { return r }
            if !c.chats.lock().unwrap().contains_key(&id) { return none("chat not found") }
            c.calls.lock().unwrap().push(format!("socket {id}"));
            let since: i64 = q["since"].parse().unwrap();
            ws.on_upgrade(move |mut s| async move {
                // (what he has missed, then everything as it comes: what is typed is told to whoever is there)
                let (mut at, back) = { let all = c.chats.lock().unwrap(); let x = &all[&id]; (x.wire.len(), x.journal.iter().filter(|e| e["seq"].as_i64().unwrap() > since).cloned().collect::<Vec<_>>()) };
                let _ = s.send(Message::Text(json!({ "kind": "hello", "replay": back.len() }).to_string().into())).await;
                for e in back { let _ = s.send(Message::Text(e.to_string().into())).await; }
                loop {
                    let new: Option<Vec<Value>> = if off(&c).is_some() { None } else { c.chats.lock().unwrap().get(&id).map(|x| x.wire[at.min(x.wire.len())..].to_vec()) };
                    let Some(new) = new else { let _ = s.send(Message::Close(None)).await; return };
                    at += new.len();
                    for e in new { if s.send(Message::Text(e.to_string().into())).await.is_err() { return } }
                    if let Ok(m) = tokio::time::timeout(Duration::from_millis(3), s.recv()).await { if !matches!(m, Some(Ok(_))) { return } }
                }
            }) }))
        .route("/api/projects/{p}/sessions/{id}/queue/{q}", axum::routing::delete(|Of(c): C, Path((_, id, item)): Path<(String, String, String)>| async move {
            if let Some(r) = off(&c) { return r }
            c.calls.lock().unwrap().push(format!("unqueue {id} {item}"));
            let n = { let mut all = c.chats.lock().unwrap(); let Some(x) = all.get_mut(&id) else { return none("chat not found") }; let Some(k) = x.queue.iter().position(|q| format!("q{}", q.0) == item) else { return none("not in the queue") }; x.queue.remove(k).0 };
            if n > 0 { c.ledger.lock().unwrap().insert(n, json!({ "n": n, "state": "dropped", "why": "removed" })); }
            c.v.fetch_add(1, SeqCst);
            StatusCode::NO_CONTENT.into_response() }))
        .route("/api/projects/{p}/sessions/{id}/tasks/{t}/stop", axum::routing::post(|Of(c): C, Path((_, id, t)): Path<(String, String, String)>| async move {
            if let Some(r) = off(&c) { return r }
            c.calls.lock().unwrap().push(format!("untask {t}"));
            if !c.chats.lock().unwrap().contains_key(&id) { return none("chat not found") }
            c.stops_task(&id, &t);
            Json(json!({ "ok": true })).into_response() }))
        .route("/api/projects/{p}/sessions/{id}/permission", axum::routing::post({ let d = d1.clone(); move |Of(c): C, Path((_, _id)): Path<(String, String)>, Json(b): Json<Value>| { let d = d.clone(); async move { if let Some(r) = off(&c) { return r } d.decided.lock().unwrap().push(b); Json(json!({ "ok": true })).into_response() } } }))
        .route("/api/projects/{p}/bots/{id}/context", axum::routing::get(|Of(c): C| async move { if let Some(r) = off(&c) { return r } c.calls.lock().unwrap().push("context".into()); Json(json!({ "now": { "spend_day_usd": 1.2, "budget_day_usd": 5.0 } })).into_response() }))
        .route("/api/projects/{p}/bots/{id}/items/{n}/answer", axum::routing::post(move |Of(c): C, Path((_, bot, n)): Path<(String, String, u64)>, Json(b): Json<Value>| { let d = d2.clone(); async move {
            if let Some(r) = off(&c) { return r }
            let refuse = |w: &str| (StatusCode::CONFLICT, Json(json!({ "error": format!("agentd: 409 — {w}") }))).into_response();
            let key = (bot.clone(), n);
            let mut items = d.items.lock().unwrap();
            let Some(it) = items.get_mut(&key) else { return none("there is no record") };
            let rid = b["request_id"].as_str().unwrap().to_string();
            // (the same request again is the answer made)
            if d.answers.lock().unwrap().iter().any(|a| a.0 == rid) { return Json(json!({ "item": it, "changed": false, "epoch": "e1" })).into_response() }
            if it["ask"]["id"] != b["ask"] { return refuse("this question has been answered already — nothing was changed") }
            let ask = it["ask"].clone();
            let said = b["text"].as_str().map(str::to_string).unwrap_or_else(|| ask["options"][b["option"].as_u64().unwrap() as usize]["label"].as_str().unwrap().to_string());
            (it["ask"], it["status"]) = (Value::Null, json!("working"));
            d.answers.lock().unwrap().push((rid, b.clone()));
            // (the owner's answer goes into the chat of the item, as a message of his — or, once that is the bot's no more, into the main chat he has now: agentd bots.rs `astray`)
            let mut chat = it["chat"].as_str().unwrap().to_string();
            let his = c.files.lock().unwrap().get(&format!("/home/coder/.cloudos/bots/{bot}.json")).cloned().unwrap_or_default();
            if !his.contains(&chat) { if let Some(now) = c.chats.lock().unwrap().keys().find(|id| his.contains(id.as_str())) { chat = now.clone(); } }
            c.answered(&chat, -(d.asked.fetch_add(1, SeqCst) as i64) - 1, { let mut m = json!({ "n": n, "ask": b["ask"] }); m[if b["text"].is_string() { "words" } else { "label" }] = json!(said); m }, &said);
            Json(json!({ "item": it, "changed": true, "epoch": "e1" })).into_response() } }))
}

// ---------- the world ----------

/// What the hub hears of the workspace now, and of the questions of its bots.
pub(crate) fn shown(app: &Arc<App>, core: &Core, desk: &Desk) {
    core.show(app);
    if core.stopped.load(SeqCst) || core.away.load(SeqCst) { return }
    let all = desk.items.lock().unwrap();
    for b in [P, S, L] { if bots::one(app, b).is_ok() { crate::botitems::read_for_tests(app, b, &json!({ "v": core.v.load(SeqCst), "epoch": "e1", "items": all.iter().filter(|(k, _)| k.0 == b).map(|(_, i)| i).collect::<Vec<_>>(), "closed": [] })); } }
}
pub struct World { pub app: Arc<App>, pub core: Arc<Core>, pub tg: Arc<Tg>, pub sl: Arc<office::Sl>, pub desk: Arc<Desk>, pub dir: std::path::PathBuf, pub now: i64, pub ear: Hears, /// the channel he talks in
    pub ch: &'static str }
/// The listener of either.
#[derive(Default)]
pub struct Hears { pub tg: telegram::Ear, pub sl: slack::Ear }
pub fn main_of(b: &str) -> String { format!("c0000000-0000-4000-8000-0000000000{}", match b { P => "c1", S => "c2", _ => "c3" }) }
/// The zone where it is eleven in the morning now: what is counted by the owner's day is not torn by a midnight in the middle of a scene, whenever the
/// tests are run. (The signs of `Etc/` are the other way round: `Etc/GMT-3` is UTC+3.)
fn at_eleven(now: chrono::DateTime<chrono::Utc>) -> String {
    let by = 11 - chrono::Timelike::hour(&now) as i32;
    if by == 0 { "Etc/UTC".into() } else { format!("Etc/GMT{:+}", -by) }
}

impl World {
    /// Three bots in a workspace that runs, each with his main chat; a private chat with a bot of Telegram, as a handshake leaves it.
    pub async fn new() -> World { World::with(CH).await }
    /// … an app of Slack in place of that.
    pub async fn of_slack() -> World { World::with(CH_SL).await }
    async fn with(is: &'static str) -> World {
        let (core, tg, sl, desk) = (Arc::new(Core::default()), Arc::new(Tg::default()), Arc::new(office::Sl::new()), Arc::new(Desk::default()));
        core.mains.store(true, SeqCst);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        *tg.base.lock().unwrap() = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(serve(tg.clone(), l));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        *sl.base.lock().unwrap() = format!("http://{}/api", l.local_addr().unwrap());
        tokio::spawn(office::serve(sl.clone(), l));
        let (app, dir) = crate::ids::tests::app_over(crate::roomrig::router_with(core.clone(), routes(desk.clone()))).await;
        std::fs::write(dir.join("no-key-here"), "0123456789abcdef0123456789abcdef").unwrap();
        let bot = |id: &str, name: &str, slug: &str, face: &str| json!({ "id": id, "workspace": WS, "name": name, "slug": slug, "role": "", "place": "work", "chat_session": main_of(id), "avatar": face });
        app.store.put_kv("bots", &json!([bot(P, "Pilot", "pilot", "face:pilot:blue"), bot(S, "Sova", "sova", "face:owl:violet"), bot(L, "Lira", "lira", "face:fox:orange")])).unwrap();
        app.store.put_kv("settings", &json!({ "timezone": at_eleven(chrono::Utc::now()) })).unwrap();
        app.store.put_kv("notify.origin", &json!(LINK)).unwrap();
        for b in [P, S, L] { core.chats.lock().unwrap().insert(main_of(b), Chat { made: json!({ "title": "Main chat", "cwd": DIR, "bot": { "id": b, "kind": "chat" } }), status: "idle".into(), extra: json!({}), ..Default::default() }); }
        let ch = Channel { id: CH.into(), kind: "telegram".into(), name: "Personal".into(), enabled: true, bot: EAR.into(), chat_id: Some(ME), chat_title: "Alexey".into(), owner_id: Some(ME), protect: true, chat_type: "private".into(), created_at: 1, ..Default::default() };
        // (the message with the code is the first one there)
        tg.had(1);
        app.store.tx(|c| rows::known(c, &ch.at(), 1)).unwrap();
        let of = slack::Home { team: office::TEAM.into(), app: office::APP.into(), user: office::BOT_USER.into(), bot: office::BOT_ID.into(), owner: office::HE.into(), dm: office::DM.into() };
        let sl_ch = Channel { id: CH_SL.into(), kind: slack::KIND.into(), name: "Orbit".into(), enabled: true, bot: "@my-agents".into(), chat_title: "Orbit".into(), slack: of, created_at: 1, ..Default::default() };
        app.store.put_kv(channels::KV_CHANNELS, &json!([if is == CH { ch } else { sl_ch }])).unwrap();
        let mut w = World { app, core, tg, sl, desk, dir, now: chrono::Utc::now().timestamp_millis() + 5_000, ear: Default::default(), ch: is };
        w.wakes();
        for b in [P, S, L] { assert!(bots::write_now(&w.app, b).await); }
        w
    }
    /// A service that begins: what main.rs does, and where Telegram is.
    fn wakes(&mut self) {
        self.ear = Default::default();
        self.app.channels.msgr.by_hand.store(true, SeqCst);
        self.app.hub.derive_by_hand();
        self.app.channels.bases.lock().unwrap().telegram = self.tg.base.lock().unwrap().clone();
        self.app.channels.bases.lock().unwrap().slack = self.sl.base.lock().unwrap().clone();
        self.app.channels.lax.store(true, SeqCst);
        channels::revive(&self.app);
        self.ticks();
        crate::botinbox::revive_for_tests(&self.app, self.now);
        self.show();
        self.app.bots.inbox.since.lock().unwrap().insert(WS.into(), 0);
    }
    pub fn show(&self) { shown(&self.app, &self.core, &self.desk); }
    /// The dictation is set up.
    pub fn listens(&self) { self.app.store.put_kv("voice", &json!({ "provider": "elevenlabs", "language": "ru", "elevenlabs": { "key": "xi-INVENTED-7", "base": format!("{}/voice", self.tg.base.lock().unwrap()) } })).unwrap(); }
    /// He writes a file in his turn, by a tool of his engine or by a command.
    pub fn writes(&self, b: &str, path: &str, bytes: &[u8], by: Option<&str>) { self.core.writes(&main_of(b), path, bytes, by); }
    /// Where the files of his messages were laid.
    pub fn laid(&self) -> Vec<String> { self.core.lies("/agentverse-files/").into_iter().filter(|p| !p.ends_with(".gitignore")).collect() }
    /// What lies among the uploads of the host.
    pub fn on_host(&self) -> Vec<String> { std::fs::read_dir(self.dir.join("files")).into_iter().flatten().flatten().map(|e| e.file_name().into_string().unwrap()).collect() }
    /// Whoever he talks through.
    pub fn there(&self) -> Arc<dyn There> { if self.ch == CH { self.tg.clone() } else { self.sl.clone() } }
    /// Everybody has the same clock.
    pub fn ticks(&self) { let at = (self.now / 1000) as usize; self.app.channels.msgr.clock.store(self.now, SeqCst); self.core.clock.store(at, SeqCst); self.tg.clock.store(at, SeqCst); let of = self.now + 1000 * self.sl.skew.load(SeqCst); self.sl.clock.store((of / 1000) as usize, SeqCst); if self.ch == CH_SL { self.app.channels.msgr.goes_on(of); } }
    /// The dialogue is switched on, for these bots: by the routes of the app; and the topics are there.
    pub async fn on(&mut self, bots: &[&str]) {
        for b in bots { self.switch(b, true).await.unwrap(); }
        self.run(1).await;
    }
    pub async fn switch(&self, bot: &str, on: bool) -> Result<Value, String> { crate::msgapi::switch(Of(self.app.clone()), Default::default(), Path((self.ch.into(), bot.into())), Json(serde_json::from_value(json!({ "on": on })).unwrap())).await.map(|j| j.0).map_err(|e| e.1).map_err(String::from) }
    /// Bot `bot` may write there of his own accord, or not.
    pub async fn lets_first(&self, bot: &str, first: bool) -> Result<(), String> { crate::msgapi::switch(Of(self.app.clone()), Default::default(), Path((self.ch.into(), bot.into())), Json(serde_json::from_value(json!({ "first": first })).unwrap())).await.map(drop).map_err(|e| e.1).map_err(String::from) }
    pub async fn channel(&self, b: Value) -> Result<Value, String> { let b: ChannelBody = serde_json::from_value(b).unwrap(); channels::update(Of(self.app.clone()), Default::default(), Path(self.ch.into()), Json(b)).await.map(|j| j.0).map_err(|e| e.1).map_err(String::from) }
    /// What Telegram has is heard; how long the listener would pause then.
    pub async fn hears(&mut self) -> Option<Duration> { let (app, now) = (self.app.clone(), self.now); telegram::once(&app, EAR, &mut self.ear.tg, now, 0).await }
    /// … what Slack has: until there is nothing more to hear, or it is to wait. For how long, s.
    pub async fn hears_slack(&mut self) -> i64 { let (app, sl, now) = (self.app.clone(), self.sl.clone(), self.now); heard_out(&app, &sl, &mut self.ear.sl, now).await }
    /// The listener asks as it does in life, and waits: nothing comes for so long, and then `then` happens. The clock is where it has come by then.
    pub async fn waits(&mut self, silent: Duration, then: impl FnOnce(&World)) {
        let (app, now, from, mut ear) = (self.app.clone(), self.now, std::time::Instant::now(), std::mem::take(&mut self.ear.tg));
        let ask = tokio::spawn(async move { telegram::once(&app, EAR, &mut ear, now, 20).await; ear });
        until("somebody listens", || self.tg.polls.load(SeqCst) > 0).await;
        tokio::time::sleep(silent).await;
        self.now += from.elapsed().as_millis() as i64;
        self.tg.clock.store((self.now / 1000) as usize, SeqCst);
        then(self);
        self.ear.tg = ask.await.unwrap();
        self.now += 20;
    }
    /// The clock goes on, and everything the service does by itself is done: `times` over, three seconds each.
    pub async fn run(&mut self, times: usize) { for _ in 0..times { self.step(3_000).await; } }
    /// The notices wait by the clock of the computer, which does not go on with that of the scene: they are as much older by it.
    pub fn ages(&self, ms: i64) { self.app.store.inbox_exec("UPDATE notify_outbox SET created_at = created_at - ?1 WHERE status IN ('pending', 'sending')", &[&(ms / 1000)]).unwrap(); }
    pub async fn step(&mut self, ms: i64) {
        self.now += ms;
        self.ages(ms);
        self.ticks();
        self.there().moves_on();
        self.show();
        if self.ch == CH { self.hears().await; } else { self.hears_slack().await; }
        work(&self.app, self.now).await;
        self.show();
        crate::hub::derive_within(self.app.clone()).await;
        // (the queue of the notices goes by a clock of its own: what waits for its next try is due)
        for mut j in self.app.store.outbox_pending(self.ch).unwrap() { j.next_at = 0; self.app.store.outbox_put(&j).unwrap(); }
        channels::pump(&self.app).await;
        for _ in 0..2_000 { if self.app.push.under_way.load(SeqCst) == 0 { break } tokio::time::sleep(Duration::from_millis(1)).await; }
    }
    /// The service goes, and comes back over what it has written down.
    pub fn restart(&mut self) { self.app = crate::ids::tests::reopen(&self.app); self.wakes(); }
    /// … at the request that is to be its last (`Bad::KillBefore`, `Fault::KillBefore` and the like), at the latest at the end of the step. Whether it went at one.
    pub async fn dies(&mut self) -> bool {
        self.now += 3_000;
        self.ages(3_000);
        self.ticks();
        self.there().moves_on();
        self.show();
        let (app, core, tg, sl, now, mut ear, is) = (self.app.clone(), self.core.clone(), self.tg.clone(), self.sl.clone(), self.now, std::mem::take(&mut self.ear), self.ch);
        let killed = tokio::task::spawn_blocking(move || {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            let killed = rt.block_on(async { tokio::select! { _ = async { if is == CH { telegram::once(&app, EAR, &mut ear.tg, now, 0).await; } else { heard_out(&app, &sl, &mut ear.sl, now).await; } work(&app, now).await; channels::pump(&app).await } => false, _ = core.killed.notified() => true, _ = tg.killed.notified() => true, _ = sl.killed.notified() => true } });
            drop(ear);
            // (to the last thread: a dead process writes nothing more)
            rt.shutdown_timeout(Duration::from_secs(60));
            killed
        }).await.unwrap();
        self.restart();
        killed
    }

    // ---- what is looked at ----

    pub fn words(&self) -> Vec<Word> { self.app.store.read(|c| rows::words(c, "1 ORDER BY id", &[])).unwrap() }
    pub fn outs(&self) -> Vec<Out> { self.app.store.read(|c| rows::outs(c, "1 ORDER BY id", &[])).unwrap() }
    /// What the bot was given last in his main chat.
    pub fn given(&self, b: &str) -> Vec<String> { self.core.chats.lock().unwrap()[&main_of(b)].journal.iter().filter(|e| e["kind"] == "user" && e["qid"].as_str().is_some_and(|q| q.starts_with("in:"))).map(|e| e["content"].as_array().map_or_else(|| e["content"].as_str().unwrap_or("").to_string(), |c| c.iter().map(|b| if b["type"] == "image" { format!("[{} {}]", b["source"]["media_type"].as_str().unwrap(), b["source"]["data"].as_str().unwrap().len()) } else { b["text"].as_str().unwrap().to_string() }).collect::<Vec<_>>().join("\n"))).collect() }
    pub fn ends(&self, b: &str, how: &str, text: &str) { self.core.end(&main_of(b), how, text); }
    pub fn topic(&self, b: &str) -> Option<i64> { self.app.store.read(|c| rows::place(c, self.ch, b)).unwrap().and_then(|p| p.place).map(|p| self.there().topic(&p)) }
    /// The channel of Slack bot `b` has.
    pub fn room(&self, b: &str) -> String { self.app.store.read(|c| rows::place(c, CH_SL, b)).unwrap().and_then(|p| p.place).expect("he has no channel") }
    pub async fn card(&self) -> Value { channels::list(Of(self.app.clone())).await.ok().unwrap().0["channels"][0].clone() }
    pub async fn marks(&self, b: &str) -> Vec<Value> { crate::msgapi::marks(Of(self.app.clone()), Path((WS.into(), main_of(b)))).await.ok().unwrap().0["marks"].as_array().unwrap().clone() }
    /// The titles of the pushes that went, and their words.
    pub fn pushes(&self) -> Vec<String> { self.app.push.sent.lock().unwrap().iter().map(|p| format!("{} — {}", p["title"].as_str().unwrap_or(""), p["body"].as_str().unwrap_or(""))).collect() }
    /// Bot `b` asks the owner about item `n`, question `ask`, in his main chat.
    pub fn asks(&self, b: &str, n: u64, ask: u64, question: &str, options: &[(&str, &str)]) {
        let o: Vec<Value> = options.iter().map(|(l, d)| json!({ "label": l, "detail": d })).collect();
        self.desk.items.lock().unwrap().insert((b.into(), n), json!({ "n": n, "title": "Export", "status": "needs_owner", "chat": bots::one(&self.app, b).ok().and_then(|b| b.chat_session).unwrap_or_else(|| main_of(b)), "ask": { "id": ask, "at": self.now, "question": question, "options": o } }));
        self.core.v.fetch_add(1, SeqCst);
    }
    /// An open question of a bot is his no more; closed with no answer.
    pub fn takes_back(&self, b: &str, n: u64) { self.desk.items.lock().unwrap().remove(&(b.to_string(), n)); self.core.v.fetch_add(1, SeqCst); }
    /// The owner answers in the app.
    pub async fn answers_in_app(&self, b: &str, n: u64, body: Value) -> Result<Value, Said> { crate::botitems::answer(Of(self.app.clone()), Path((b.into(), n.to_string())), Json(body)).await.map(|j| j.0) }
    /// He writes to the bot in the app.
    pub async fn writes_in_app(&self, b: &str, rid: &str, text: &str) { let Json(_) = crate::botinbox::send(Of(self.app.clone()), Path(b.into()), Json(json!({ "chat": main_of(b), "content": text, "request_id": rid }))).await.unwrap(); }
    /// Every text of the store, in one string: what was written down nowhere is not in it.
    pub fn everything_written(&self) -> String {
        self.app.store.read(|c| {
            let tables: Vec<String> = c.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            let mut out = String::new();
            for t in tables { let mut s = c.prepare(&format!("SELECT * FROM {t}"))?; let n = s.column_count(); let mut rows = s.query([])?; while let Some(r) = rows.next()? { for i in 0..n { out.push_str(&format!("{:?}\n", r.get_ref(i)?)); if let Ok(t) = r.get::<_, String>(i) { out.push_str(&t); out.push('\n'); } } } }
            Ok(out)
        }).unwrap()
    }
}
impl Drop for World { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); } }
/// Slack is listened to until there is nothing more to hear and nothing of the listener's own under way, or it is to wait: for how long, s.
pub async fn heard_out(app: &Arc<App>, sl: &office::Sl, ear: &mut slack::Ear, now: i64) -> i64 {
    let from = std::time::Instant::now();
    for i in 0.. {
        if !slack::once(app, EAR_SL, ear, now, Duration::from_millis(2)).await { return 0 }
        let p = ear.pause(now);
        if p > 0 { return p }
        // (a machine with other work takes its time, and a line that has dropped is not known for one yet; what cannot be written down, or is held up by the scene, is not to be waited for)
        if ear.at_rest(now) && (sl.settled() && sl.held().0 > 0 || i >= 400) || i >= 400 && (ear.is_full() || sl.waits.load(SeqCst) > 0) || from.elapsed() > Duration::from_secs(20) { return 0 }
    }
    0
}
/// Until it is so, ten seconds at most.
pub async fn until(what: &str, f: impl Fn() -> bool) { for _ in 0..2_000 { if f() { return } tokio::time::sleep(Duration::from_millis(5)).await; } panic!("it did not come to that: {what}") }
/// What the service does by itself at `now`: the words, the pump of the inbox, the words again.
pub async fn work(app: &Arc<App>, now: i64) {
    msgrun::turn(app, now).await;
    bots::refresh_stale(app, &app.hub.running()).await;
    crate::botinbox::pass(app, now).await;
    for _ in 0..60_000 { if crate::botinbox::idle_for_tests(app) { break } tokio::time::sleep(Duration::from_millis(1)).await; }
    msgrun::turn(app, now).await;
}
