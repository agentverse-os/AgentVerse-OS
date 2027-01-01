//! The host's copy of the bots' items (the items themselves are agentd's, in the bot's home: its botitems.rs). A workspace
//! never comes to the host: the host reads. The service keeps, per bot, what the workspace's adapter last said of the bot's
//! items — kv `bot_items.<bot id>`: `{at, v, epoch, supported, items, closed, next_wake_at, failed}` — so the owner sees
//! what a bot is doing and what it asks while its workspace is stopped.
//!
//! When the copy is read again:
//! - the snapshot frame of a workspace carries `items_v`, agentd's counter of the writes of its bots' items — a number
//!   the copy of a bot of that workspace was not read under (hub.rs `take_in`);
//! - a workspace is found running that was not at the hub's last look (`on_running`);
//! - the service itself has written (the owner's close);
//! - every five minutes, with the sleep's look (botsleep.rs), for the frames that were lost.
//! Of one workspace one bot is read at a time, and one bot no more often than once in two seconds (`want`): a workspace
//! that moves its counter in every frame costs the host a request in two seconds per bot, not one per frame — and less
//! and less of them while the reads the count asks for bring nothing new: each such read doubles the bot's pause, up to
//! five minutes, and a change found in a copy of the workspace sets the pauses of its bots back (the count is the
//! workspace's, not a bot's). A read after the owner's close or the workspace's start is not held back by a pause; a
//! read begun before the owner's close keeps nothing (it may have what was before it). A stopped workspace is never
//! asked, and never started for it. The copy in the kv is written when what it says changed, not at every read: when it
//! was read and under which count the service keeps in memory (`Held`), and the frames are looked at against that, not
//! against the kv.
//!
//! What a workspace says is not trusted (whoever holds root there writes the answer): an item comes in only with a number,
//! a status of the six known and a plain id of its conversation; every text is cut to the model's limit, its control and
//! invisible characters out; a link comes in only as a worker (a plain id), an `http://` or `https://` address or a path;
//! at most 30 open items and 20 closed ones, within a megabyte together. The question on an item comes in only on one that
//! waits for the owner, with an id, at most six options of labels that differ, each text within its limit; the wait on an
//! item only on one that waits — for an event or for the owner (a question and a wait may be on one item) —, with an id,
//! its times, the plain ids of its workers, what it waits for in a line, the short word of what holds its wake (`wait_of`);
//! `next_wake_at` only as a time.
//!
//! The questions of the bots are "Inbox"'s too (`asks_of`): kept in memory by bot as the copies change (`keep`, `forget`) —
//! "Inbox" is counted again after every change of the snapshot, and the copies are not read for it. A new one is told the
//! owner by a push and a line to the channels of the bot's chat (push.rs). The owner's answer goes through the service
//! (`answer`): the workspace must run, its adapter know questions, its day limit not be used up.
//!
//! An adapter that does not say `bot_items` in its health is not asked for items, and a core that does not pass the
//! route on answers "not found": either way the copy says `supported: false`, and the app shows nothing new. A read that
//! fails leaves the items of the copy as they were and says so (`failed`: the adapter's or the core's words, one line),
//! until a read goes again. The copy carries the store's `epoch` (agentd's botitems.rs): items and ids of a store born
//! anew are told by it from those of the one before.
use crate::bots::{self, Bot};
use crate::{ApiError, App};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

/// The limits of the model, as agentd keeps them (its botitems.rs): what is over them here did not come from it.
pub const OPEN_MAX: usize = 30;
pub const CLOSED_MAX: usize = 20;
const TITLE_MAX: usize = 120;
const ABOUT_MAX: usize = 2000;
const DONE_MEANS_MAX: usize = 500;
const TEXT_MAX: usize = 2000;
const LINKS_MAX: usize = 12;
const URL_MAX: usize = 500;
const PATH_MAX: usize = 300;
const LAST_MAX: usize = 200;
const N_MAX: u64 = 999_999_999;
/// A question to the owner: one line, at most so many options of a label and a detail, what to know to answer it.
const QUESTION_MAX: usize = 300;
const OPTIONS_MAX: usize = 6;
const LABEL_MAX: usize = 80;
const DETAIL_MAX: usize = 200;
const CONTEXT_MAX: usize = 1000;
/// A wait on an item: at most so many workers, what it waits for in one line of so many characters.
const WAIT_WORKERS: usize = 16;
/// At most so many conversations a wait names (agentd botwaits.rs `CONVERSATIONS_MAX`).
const WAIT_CONVERSATIONS: usize = 4;
const WAIT_NOTE_MAX: usize = 200;
/// The adapter that takes the owner's answers says at least this of its items in its health.
const ANSWERS_FROM: u64 = 2;
/// One item with its events: at most this many events are taken.
const EVENTS_MAX: usize = 50;
/// What is kept of one answer, written out: the items of a bot within this, together.
pub const COPY_MAX: usize = 1024 * 1024;
/// An answer of a workspace about items is read up to this — above any list agentd writes (fifty items at their limits
/// in the widest characters are about 3 MiB); a longer one is not read at all.
pub const BODY_MAX: usize = 4 * 1024 * 1024;
/// Of a list in an answer at most this many entries are looked at, and of an item's links this many.
const SCAN_MAX: usize = 200;
/// The data of an event, written out, is no larger than this; a larger one is left out, the event stays.
const EVENT_DATA_MAX: usize = 16 * 1024;
/// A number the app may count with (2^53 - 1): a larger one is not a time, a version or an id.
const SAFE_MAX: u64 = 9_007_199_254_740_991;
/// A bot's items are read again no sooner than this after the last read of them began.
pub const READ_GAP: Duration = Duration::from_secs(2);
/// … and no sooner than its pause, which a count that moves for nothing doubles up to this.
pub const PAUSE_MAX: Duration = Duration::from_secs(300);
/// A copy read again that says what it said is written to the kv no more often than this (when it was read, for after a
/// restart of the service): ms.
const KEEP_EVERY_MS: i64 = 10 * 60_000;
/// The core waits for an adapter 10 s; a read of the items waits for the core no longer than this.
const READ_TIMEOUT: Duration = Duration::from_secs(20);
/// The adapter's health, when a read asks it, is read up to this (the core passes on up to 16 MiB).
const HEALTH_MAX: usize = 64 * 1024;
const STATUSES: [&str; 6] = ["planned", "working", "waiting", "needs_owner", "done", "canceled"];
const NO_ADAPTER: crate::i18n::Text = text!("cannot do this yet — update the workspace and try again");
const NO_CORE: crate::i18n::Text = text!("the platform's core does not let this request through to the workspace yet — update the platform and try again");

fn key(id: &str) -> String { format!("bot_items.{id}") }
fn now_ms() -> i64 { chrono::Utc::now().timestamp_millis() }

// ---- what a workspace says of items, as it is taken in ----

/// The characters no view of a text shows — zero-width ones, the controls of the writing direction, the tag block —,
/// by which a line on the owner's screen could read as something else; the same set agentd takes out of what a bot
/// writes (its botscreen.rs `invisible`).
pub(crate) fn invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{180E}' | '\u{061C}' | '\u{00AD}' | '\u{034F}' | '\u{E0000}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}' | '\u{2028}' | '\u{2029}')
}

/// A text of several lines as it is kept: no control characters but the line feed and the tab, no invisible ones, at
/// most `max` characters. No more of it than that is looked at, whatever came.
pub(crate) fn text(t: &str, max: usize) -> String { t.chars().filter(|c| (!c.is_control() || matches!(c, '\n' | '\t')) && !invisible(*c)).take(max).collect::<String>().trim().to_string() }

/// A text of one line, the same way: its runs of blanks are one space each. Any `max` — `usize::MAX` too — is one (no overflow of the
/// part looked at).
pub(crate) fn line(t: &str, max: usize) -> String {
    let kept: String = t.chars().take(max.saturating_mul(4).saturating_add(64)).filter(|c| !invisible(*c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

/// A short word of the adapter's own — the kind of an event: lowercase letters and `_`.
fn word(w: &str) -> bool { (1..=24).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') }

/// The epoch of a bot's store as the adapter gives it: a word of Latin letters and digits, or none (`null`).
fn epoch_of(v: Option<&Value>) -> Value { v.and_then(|e| e.as_str()).filter(|e| (1..=64).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric())).map(|e| json!(e)).unwrap_or(Value::Null) }

fn safe(v: Option<&Value>) -> Option<u64> { v.and_then(|x| x.as_u64()).filter(|n| *n <= SAFE_MAX) }

/// Whether an address is one the app may make a link of: `http://` or `https://` with something after it, at most
/// `URL_MAX` characters, none of them a blank, a control or an invisible one. The same rule as agentd's
/// (its botitems.rs `http_url`): a link of any other scheme does not reach the owner's screen.
pub(crate) fn http_url(u: &str) -> bool {
    let lower = u.get(..8).unwrap_or(u).to_ascii_lowercase();
    let rest = if lower.starts_with("https://") { &u[8..] } else if lower.starts_with("http://") { &u[7..] } else { return false };
    !rest.is_empty() && !rest.starts_with('/') && u.chars().count() <= URL_MAX && !u.chars().any(|c| c.is_whitespace() || c.is_control() || invisible(c))
}

/// A link of an item: a worker — a conversation, by a plain id —, an address the app may open (`http_url`), or a path,
/// which the app shows as text. A link of any other kind, or one that is not what its kind says, is left out; the item
/// stays — a kind a later adapter adds must not hide the item from an app of before.
fn link(raw: &Value) -> Option<Value> {
    let kind = raw.get("kind")?.as_str()?;
    let r = raw.get("ref")?.as_str()?;
    let r = match kind {
        "worker" => Some(r).filter(|r| crate::ids::plain_id(r))?.to_string(),
        "url" => Some(r).filter(|r| http_url(r))?.to_string(),
        "file" => Some(line(r, PATH_MAX)).filter(|p| !p.is_empty())?,
        _ => return None,
    };
    let mut out = json!({ "kind": kind, "ref": r });
    if let Some(t) = raw.get("title").and_then(|t| t.as_str()).map(|t| line(t, TITLE_MAX)).filter(|t| !t.is_empty()) { out["title"] = json!(t); }
    Some(out)
}

/// `last` of an item: when, who, what kind of event, its words in brief; anything else is no `last`.
fn last(raw: Option<&Value>) -> Value {
    let Some(o) = raw.and_then(|r| r.as_object()) else { return Value::Null };
    let (Some(by), Some(kind)) = (o.get("by").and_then(|b| b.as_str()).filter(|b| matches!(*b, "bot" | "owner" | "system")), o.get("kind").and_then(|k| k.as_str()).filter(|k| word(k))) else { return Value::Null };
    json!({ "at": safe(o.get("at")).unwrap_or(0), "by": by, "kind": kind, "text": o.get("text").and_then(|t| t.as_str()).map(|t| line(t, LAST_MAX)).unwrap_or_default() })
}

/// The open question of an item as the copy keeps it: `{id, at, question, options: [{label, detail?}], recommended?,
/// context?}` — an id, a question of one line, at most six options whose labels differ, each text within its limit, the
/// option advised one of them (an index from 0). Anything else is no question (`null`): an option is never left out or
/// moved, the owner's choice is told the adapter by its place.
fn ask_of(raw: Option<&Value>) -> Value {
    let Some(o) = raw.and_then(|a| a.as_object()) else { return Value::Null };
    let (Some(id), Some(question)) = (safe(o.get("id")).filter(|i| *i >= 1), o.get("question").and_then(|q| q.as_str()).map(|q| line(q, QUESTION_MAX)).filter(|q| !q.is_empty())) else { return Value::Null };
    let given = o.get("options").and_then(|x| x.as_array()).map(|a| a.as_slice()).unwrap_or(&[]);
    if given.len() > OPTIONS_MAX { return Value::Null }
    let (mut options, mut labels) = (Vec::new(), HashSet::new());
    for x in given {
        let label = x.get("label").and_then(|l| l.as_str()).map(|l| line(l, LABEL_MAX)).unwrap_or_default();
        if label.is_empty() || !labels.insert(label.to_lowercase()) { return Value::Null }
        let mut v = json!({ "label": label });
        if let Some(d) = x.get("detail").and_then(|d| d.as_str()).map(|d| line(d, DETAIL_MAX)).filter(|d| !d.is_empty()) { v["detail"] = json!(d); }
        options.push(v);
    }
    let mut ask = json!({ "id": id, "at": safe(o.get("at")).unwrap_or(0), "question": question, "options": options });
    if let Some(r) = o.get("recommended").and_then(|r| r.as_u64()).filter(|r| (*r as usize) < options.len()) { ask["recommended"] = json!(r); }
    if let Some(t) = o.get("context").and_then(|t| t.as_str()).map(|t| text(t, CONTEXT_MAX)).filter(|t| !t.is_empty()) { ask["context"] = json!(t); }
    ask
}

/// The wait on an item as the copy keeps it: `{id, since, until, workers, conversations?, note?, held?, retry_at?, queued?}` —
/// an id, two times, at most `WAIT_WORKERS` workers by their plain ids, at most `WAIT_CONVERSATIONS` conversations of the
/// workspace whose turn's end it waits for by their plain ids, what it waits for in one line, the short word of what holds its
/// wake (the day budget: `day_budget`) and when that wake goes then (a time), `true` while its wake waits in the queue of its
/// conversation. Anything else is no wait (`null`); a field that is not what it says is left out.
fn wait_of(raw: Option<&Value>) -> Value {
    let Some(o) = raw.and_then(|w| w.as_object()) else { return Value::Null };
    let (Some(id), Some(since), Some(until)) = (safe(o.get("id")).filter(|i| *i >= 1), safe(o.get("since")), safe(o.get("until"))) else { return Value::Null };
    let workers = match o.get("workers") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) if a.len() <= WAIT_WORKERS && a.iter().all(|w| w.as_str().is_some_and(crate::ids::plain_id)) => a.clone(),
        _ => return Value::Null,
    };
    let mut w = json!({ "id": id, "since": since, "until": until, "workers": workers });
    if let Some(Value::Array(a)) = o.get("conversations") { if !a.is_empty() && a.len() <= WAIT_CONVERSATIONS && a.iter().all(|c| c.as_str().is_some_and(crate::ids::plain_id)) { w["conversations"] = json!(a); } }
    if let Some(t) = o.get("note").and_then(|t| t.as_str()).map(|t| line(t, WAIT_NOTE_MAX)).filter(|t| !t.is_empty()) { w["note"] = json!(t); }
    if let Some(h) = o.get("held").and_then(|h| h.as_str()).filter(|h| word(h)) { w["held"] = json!(h); }
    if let Some(r) = safe(o.get("retry_at")) { w["retry_at"] = json!(r); }
    if o.get("queued").and_then(|q| q.as_bool()) == Some(true) { w["queued"] = json!(true); }
    w
}

/// An item as the copy keeps it and the app gets it: its number, one of the six statuses, the plain id of its
/// conversation and a title — or it is no item, and is left out; every text within the model's limit; the links that
/// are links; its question only while it waits for the owner (`ask_of`), its wait only while it waits (`wait_of`).
pub(crate) fn item(raw: &Value) -> Option<Value> {
    let o = raw.as_object()?;
    let n = o.get("n")?.as_u64().filter(|n| (1..=N_MAX).contains(n))?;
    let status = o.get("status")?.as_str().filter(|s| STATUSES.contains(s))?;
    let chat = o.get("chat")?.as_str().filter(|c| crate::ids::plain_id(c))?;
    let title = Some(line(o.get("title")?.as_str()?, TITLE_MAX)).filter(|t| !t.is_empty())?;
    let closed = matches!(status, "done" | "canceled");
    let words = |k: &str, max: usize| o.get(k).and_then(|t| t.as_str()).map(|t| text(t, max)).unwrap_or_default();
    let links: Vec<Value> = o.get("links").and_then(|l| l.as_array()).map(|l| l.iter().take(SCAN_MAX).filter_map(link).take(LINKS_MAX).collect()).unwrap_or_default();
    let ask = if status == "needs_owner" { ask_of(o.get("ask")) } else { Value::Null };
    let wait = if matches!(status, "waiting" | "needs_owner") { wait_of(o.get("wait")) } else { Value::Null };
    Some(json!({ "n": n, "title": title, "about": words("about", ABOUT_MAX), "done_means": words("done_means", DONE_MEANS_MAX), "status": status, "chat": chat, "links": links, "ask": ask, "wait": wait,
        "version": safe(o.get("version")).unwrap_or(0), "created_at": safe(o.get("created_at")).unwrap_or(0), "updated_at": safe(o.get("updated_at")).unwrap_or(0),
        "closed_at": safe(o.get("closed_at")).filter(|_| closed), "closed_by": o.get("closed_by").and_then(|b| b.as_str()).filter(|b| closed && matches!(*b, "bot" | "owner")),
        "close_note": o.get("close_note").and_then(|t| t.as_str()).filter(|_| closed).map(|t| text(t, TEXT_MAX)), "last": last(o.get("last")) }))
        // the title of its conversation as the workspace knows it: one line within a title's limit, or none
        .map(|mut v| { if let Some(t) = o.get("chat_title").and_then(|t| t.as_str()).map(|t| line(t, TITLE_MAX)).filter(|t| !t.is_empty()) { v["chat_title"] = json!(t); } v })
}

/// A value of an event's data, bounded: a text cut and cleaned, a number, a yes or no; a list of at most 16; an object
/// of at most 16 members whose names are the adapter's short words — three levels deep, nothing below.
fn tidy(v: &Value, depth: usize) -> Value {
    match v {
        Value::String(t) => json!(text(t, TEXT_MAX)),
        Value::Number(_) | Value::Bool(_) | Value::Null => v.clone(),
        Value::Array(a) if depth > 0 => Value::Array(a.iter().take(16).map(|x| tidy(x, depth - 1)).collect()),
        Value::Object(o) if depth > 0 => Value::Object(o.iter().filter(|(k, _)| word(k)).take(16).map(|(k, x)| (k.clone(), tidy(x, depth - 1))).collect()),
        _ => Value::Null,
    }
}

/// An event of item `n` as the app gets it: its id, who, a kind that is a short word; the conversation only as a plain
/// id; the data bounded (`tidy`), and a link in it only as a link of an item may be (`link`).
fn event(raw: &Value, n: u64) -> Option<Value> {
    let o = raw.as_object()?;
    let id = safe(o.get("id"))?;
    if o.get("item")?.as_u64() != Some(n) { return None }
    let by = o.get("by")?.as_str().filter(|b| matches!(*b, "bot" | "owner" | "system"))?;
    let kind = o.get("kind")?.as_str().filter(|k| word(k))?;
    let mut data = match o.get("data") { Some(d @ Value::Object(_)) => tidy(d, 3), _ => json!({}) };
    if let Some(l) = data.get("link").cloned() { match link(&l) { Some(l) => data["link"] = l, None => { data.as_object_mut().map(|d| d.remove("link")); } } }
    if data.to_string().len() > EVENT_DATA_MAX { data = json!({}); }
    Some(json!({ "id": id, "item": n, "ts": safe(o.get("ts")).unwrap_or(0), "by": by, "chat": o.get("chat").and_then(|c| c.as_str()).filter(|c| crate::ids::plain_id(c)), "kind": kind, "data": data }))
}

/// The copy made of an adapter's list (`{v, epoch, items, closed, next_wake_at}`): the items that are items (`item`),
/// each number once, the open ones among `items` (at most 30) and the closed ones among `closed` (at most 20) by their
/// own status, whichever list they came in — while they fit `COPY_MAX` together, the open ones first.
pub(crate) fn admit(v: &Value, at: i64) -> Value {
    let (mut open, mut closed, mut seen, mut size) = (Vec::new(), Vec::new(), HashSet::new(), 0usize);
    for list in ["items", "closed"] {
        for raw in v.get(list).and_then(|a| a.as_array()).map(|a| a.as_slice()).unwrap_or(&[]).iter().take(SCAN_MAX) {
            let Some(i) = item(raw) else { continue };
            let is_open = !matches!(i["status"].as_str(), Some("done" | "canceled"));
            let (into, max) = if is_open { (&mut open, OPEN_MAX) } else { (&mut closed, CLOSED_MAX) };
            let len = i.to_string().len();
            if into.len() >= max || size + len > COPY_MAX || !seen.insert(i["n"].as_u64()) { continue }
            size += len;
            into.push(i);
        }
    }
    let mut c = json!({ "at": at, "v": safe(v.get("v")), "epoch": epoch_of(v.get("epoch")), "supported": true, "items": open, "closed": closed, "next_wake_at": safe(v.get("next_wake_at")), "failed": Value::Null });
    // what the workspace's adapter keeps of the items (`bot_items` of its health): a small number, or not said
    if let Some(a) = v.get("adapter").and_then(|a| a.as_u64()).filter(|a| (1..=99).contains(a)) { c["adapter"] = json!(a); }
    c
}

/// The copy of a bot whose items are not kept where it runs: `why` — the workspace's adapter (`agent`) or the platform's
/// core (`core`) does not keep them yet.
fn unsupported(at: i64, why: &str) -> Value { json!({ "at": at, "v": Value::Null, "epoch": Value::Null, "supported": false, "items": [], "closed": [], "next_wake_at": Value::Null, "failed": Value::Null, "why": why }) }

/// The copy of bot `id` after a read that failed: what it says as it was (the kv), when it was read and under which count
/// as they were (memory) — an empty one when there was none —, and the words of the failure.
fn failed(app: &App, id: &str, why: &str) -> Value {
    let h = held_of(app, id);
    let mut c = copy_of(app, id).unwrap_or_else(|| json!({ "at": null, "v": null, "epoch": null, "supported": true, "items": [], "closed": [], "next_wake_at": null }));
    if h.there { c["at"] = json!(h.at); c["v"] = json!(h.v); }
    c["failed"] = json!(line(why, WORDS_MAX));
    c
}

// ---- the reads ----

/// What the service keeps in memory of the copies: which reads are under way, what the workspaces' frames said last.
#[derive(Default)]
pub struct Copies {
    /// By bot: a read of its items under way, another one wanted after it, when the last one began
    reads: Mutex<HashMap<String, Reading>>,
    /// By workspace: one read at a time
    lanes: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// By workspace: `items_v` of its last snapshot frame; None — the frame had none (an adapter of before)
    seen: Mutex<HashMap<String, Option<u64>>>,
    /// The workspaces that ran at the hub's last look
    ran: Mutex<HashSet<String>>,
    /// By bot: the open questions of its copy, as "Inbox" takes them (`asks_in`) — kept as the copies change; None — not
    /// read from the kv since the start
    asks: Mutex<Option<HashMap<String, Vec<Value>>>>,
    /// Tests: a shorter gap between two reads of a bot, a shorter longest pause
    #[cfg(test)]
    pub gap: Mutex<Option<Duration>>,
    #[cfg(test)]
    pub pause_max: Mutex<Option<Duration>>,
}

#[derive(Default)]
struct Reading {
    busy: bool,
    again: bool,
    last: Option<Instant>,
    /// The pause between two reads of the bot: None — the gap; doubled by a read a new count asked for that found the
    /// copy as it was, up to `PAUSE_MAX`; set back by a change found in a copy of the workspace (`calm`) and by a read
    /// asked for now (the owner's close, the workspace's start)
    pause: Option<Duration>,
    /// A new count asked for the read to come: when it brings nothing new, it doubles the pause
    by_count: bool,
    /// Woken when a read is asked for now while a pause holds the next one back
    wake: Arc<tokio::sync::Notify>,
    /// The service's own writes to the bot's items (the owner's close): a read begun before the last of them may have what
    /// was before it, and keeps nothing
    gen: u64,
    /// What is kept of the bot's copy, as `frame` and `list` look at it; None — not looked up in the kv since the start
    held: Option<Held>,
}

/// Why a read of a bot's items is asked for: a count of its workspace's frames it was not read under, or the app's look
/// at a list behind it (`Count`); the look every five minutes, or anything else that has no count to go by (`Look`);
/// the owner's close, the workspace's start (`Now`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Why { Count, Look, Now }

/// What the service keeps in memory of a bot's copy: whether there is one, when it was read and under which count,
/// whether the adapter keeps items, a sum of what it says. The kv has the copy as it was last written: at every change of
/// what it says, and otherwise no more often than once in `KEEP_EVERY_MS` (`written`) — its `at` and `v` are those of
/// that write.
#[derive(Clone, Default)]
struct Held { there: bool, at: Option<i64>, v: Option<u64>, supported: bool, sum: u64, written: i64 }

impl Held {
    fn of(c: &Value) -> Self { Self { there: true, at: c["at"].as_i64(), v: c["v"].as_u64(), supported: c["supported"] != false, sum: said(c), written: c["at"].as_i64().unwrap_or(0) } }
}

/// A sum of what a copy says — all of it but when it was read and under which count.
fn said(c: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut what = c.clone();
    if let Some(o) = what.as_object_mut() { o.remove("at"); o.remove("v"); }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    what.to_string().hash(&mut h);
    h.finish()
}

/// What is kept of the copy of bot `id`: in memory — or, the first time since the service started, from the kv.
fn held_of(app: &App, id: &str) -> Held {
    let mut reads = app.bots.items.reads.lock().unwrap_or_else(|p| p.into_inner());
    let r = reads.entry(id.to_string()).or_default();
    r.held.get_or_insert_with(|| copy_of(app, id).map(|c| Held::of(&c)).unwrap_or_default()).clone()
}

impl Copies {
    fn gap(&self) -> Duration {
        #[cfg(test)]
        if let Some(g) = *self.gap.lock().unwrap() { return g }
        READ_GAP
    }
    fn pause_max(&self) -> Duration {
        #[cfg(test)]
        if let Some(m) = *self.pause_max.lock().unwrap() { return m }
        PAUSE_MAX
    }
    fn lane(&self, ws: &str) -> Arc<tokio::sync::Mutex<()>> { self.lanes.lock().unwrap_or_else(|p| p.into_inner()).entry(ws.to_string()).or_default().clone() }
}

/// A read of a bot's items under way. When its task ends otherwise than by its own word — a panic, a cancelled task —
/// the bot is free for the next read all the same.
struct Busy { app: Arc<App>, id: String, ended: bool }
impl Busy { fn over(mut self) { self.ended = true; } }
impl Drop for Busy {
    fn drop(&mut self) { if !self.ended { if let Some(r) = self.app.bots.items.reads.lock().unwrap_or_else(|p| p.into_inner()).get_mut(&self.id) { r.busy = false; } } }
}

/// The items of bot `id` are to be read again, in the background: now — unless a read of them is under way: then once
/// more after it, however many times this was asked meanwhile —, and no sooner than `READ_GAP` after the last read of
/// them began, nor sooner than the bot's pause.
pub fn want(app: &Arc<App>, id: &str) { wanted(app, id, Why::Look) }

/// `want`, for a reason: a read asked for now sets the bot's pause back and wakes a read the pause holds back.
fn wanted(app: &Arc<App>, id: &str, why: Why) {
    {
        let mut reads = app.bots.items.reads.lock().unwrap_or_else(|p| p.into_inner());
        let r = reads.entry(id.to_string()).or_default();
        match why { Why::Count => r.by_count = true, Why::Now => r.pause = None, Why::Look => {} }
        if r.busy { r.again = true; if why == Why::Now { r.wake.notify_one(); } return }
        r.busy = true;
    }
    let busy = Busy { app: app.clone(), id: id.to_string(), ended: false };
    tokio::spawn(async move {
        let (app, id) = (busy.app.clone(), busy.id.clone());
        loop {
            paused(&app, &id).await;
            let by_count = match app.bots.items.reads.lock().unwrap_or_else(|p| p.into_inner()).get_mut(&id) { Some(r) => { r.again = false; std::mem::take(&mut r.by_count) } None => false };
            // a change in a copy of the workspace: its count moved for something, and its bots' pauses are set back; a read
            // a new count asked for that found the copy as it was doubles this bot's
            match refresh(&app, &id).await { Some((ws, true)) => calm(&app, &ws), Some((_, false)) if by_count => slow(&app, &id), _ => {} }
            // whether another one was asked for meanwhile, and the word that this one is over — under one lock: a `want`
            // that comes now either finds the read under way and is served by the next turn, or starts a read itself
            let mut reads = app.bots.items.reads.lock().unwrap_or_else(|p| p.into_inner());
            match reads.get_mut(&id) { Some(r) if r.again => continue, Some(r) => r.busy = false, None => {} }
            // a bot deleted while its items were read leaves no entry behind (`forget` left it to this read)
            if bots::one(&app, &id).is_err() { reads.remove(&id); }
            break
        }
        busy.over();
    });
}

/// Until the next read of bot `id` may begin: its pause after the last one began. A read asked for now while the pause
/// holds this one back wakes it: the pause is set back to the gap.
async fn paused(app: &App, id: &str) {
    loop {
        let (until, wake) = {
            let reads = app.bots.items.reads.lock().unwrap_or_else(|p| p.into_inner());
            let Some(r) = reads.get(id) else { return };
            let gap = app.bots.items.gap();
            (r.last.map(|t| t + r.pause.unwrap_or(gap).max(gap)), r.wake.clone())
        };
        let Some(until) = until.filter(|u| *u > Instant::now()) else { return };
        tokio::select! { _ = tokio::time::sleep_until(until) => return, _ = wake.notified() => {} }
    }
}

/// A read a new count asked for found the copy as it was: the bot's next read waits twice as long, up to `PAUSE_MAX`.
fn slow(app: &App, id: &str) {
    let (gap, max) = (app.bots.items.gap(), app.bots.items.pause_max());
    if let Some(r) = app.bots.items.reads.lock().unwrap_or_else(|p| p.into_inner()).get_mut(id) { r.pause = Some((r.pause.unwrap_or(gap).max(gap) * 2).min(max)); }
}

/// A change was found in a copy of workspace `ws`: its count moved for something — the pauses of its bots are set back.
fn calm(app: &App, ws: &str) {
    let ids: Vec<String> = bots::all(app).into_iter().filter(|b| b.workspace == ws).map(|b| b.id).collect();
    let mut reads = app.bots.items.reads.lock().unwrap_or_else(|p| p.into_inner());
    for id in ids { if let Some(r) = reads.get_mut(&id) { r.pause = None; } }
}

/// One read of a bot's items into its copy: the bot's workspace, and whether the copy changed. None — nothing was kept:
/// a bot that is gone has none; a workspace that does not run is not asked — the copy stays as it is. A read that fails
/// leaves the items as they were and says why, unless the workspace stopped meanwhile; the next one tries again.
async fn refresh(app: &Arc<App>, id: &str) -> Option<(String, bool)> {
    let Ok(b) = bots::one(app, id) else { forget(app, id); return None };
    if !app.hub.running().contains(&b.workspace) { return None }
    let lane = app.bots.items.lane(&b.workspace);
    let _one = lane.lock().await;
    // the read begins when the workspace is asked: what waited for the lane of another bot's read was not one
    let gen = app.bots.items.reads.lock().unwrap_or_else(|p| p.into_inner()).get_mut(id).map(|r| { r.last = Some(Instant::now()); r.gen }).unwrap_or(0);
    let copy = match read(app, &b).await {
        Ok(Ok(v)) => admit(&v, now_ms()),
        Ok(Err(why)) => unsupported(now_ms(), why),
        Err(why) => {
            tracing::debug!("bot “{}” ({}): the bot's items were not read from {}: {why}", b.name, b.id, b.workspace);
            if !app.hub.running().contains(&b.workspace) { return None }
            failed(app, &b.id, &why)
        }
    };
    keep(app, &b.id, copy, Some(gen)).map(|changed| (b.workspace, changed))
}

/// The adapter's list of a bot's items, as it answered; `Err` inside — it has none to give, and why: the adapter does not
/// say `bot_items` (`agent`: it is not asked then), or the core does not pass the route on (`core`).
async fn read(app: &App, b: &Bot) -> Result<Result<Value, &'static str>, String> {
    if !bots::valid_workspace(&b.workspace) || !bots::valid_id(&b.id) { return Err(said!("the bot has an invalid address").into()) }
    // whether the adapter keeps items its frames say when they carry its count: the health is asked only when they do
    // not (none seen since the workspace started, or the frames of an adapter of before) or the copy says it keeps none —
    // and read within its own bound, not the core's
    let counted = matches!(app.bots.items.seen.lock().unwrap_or_else(|p| p.into_inner()).get(&b.workspace), Some(Some(_)));
    let h = held_of(app, &b.id);
    let mut level = None;
    if !counted || (h.there && !h.supported) {
        let health = ask(app, reqwest::Method::GET, &format!("/projects/{}/agentd", b.workspace), None, HEALTH_MAX).await.map_err(failure)?;
        crate::botadapter::seen(app, &b.workspace, &health, chrono::Utc::now().timestamp_millis());
        if !supports(&health) { return Ok(Err("agent")) }
        level = health.get("bot_items").and_then(|v| v.as_u64());
    }
    match ask(app, reqwest::Method::GET, &format!("/projects/{}/bots/{}/items", b.workspace, b.id), None, BODY_MAX).await {
        // an answer that is no list of items is no word about them: the copy is not emptied by it
        Ok(v) if !v.get("items").map(Value::is_array).unwrap_or(false) => Err(said!("the workspace's answer is not a list").into()),
        // what the adapter keeps of the items: its list says it; an adapter of before says it in its health only
        Ok(mut v) => { if v.get("adapter").is_none() { if let Some(l) = level { v["adapter"] = json!(l); } } Ok(Ok(v)) }
        Err((_, why)) if core_knows_not(&why) => Ok(Err("core")),
        Err(e) => Err(failure(e)),
    }
}

/// What the owner is told of a read that failed: the adapter's own words when it refused, the core's or the service's
/// otherwise — one line.
fn failure((code, why): (u16, crate::i18n::Said)) -> String { line(if code == 0 { why.now() } else { adapters_words(why.now()) }, WORDS_MAX) }

/// Whether an adapter keeps items, by its health as the core passes it on.
fn supports(health: &Value) -> bool { health.get("bot_items").and_then(|v| v.as_u64()).unwrap_or(0) >= 1 }
/// The core's own "not found" for a route of a bot it does not pass on (cloudd api.rs `bots_op`): a core of before.
pub(crate) fn core_knows_not(why: &crate::i18n::Said) -> bool { crate::i18n::WORDS.opened(why.en(), "bot: not found") }
/// The adapter's own words out of the core's (`agentd: 409 — …`).
pub(crate) fn adapters_words(why: &str) -> &str { why.strip_prefix("agentd: ").and_then(|r| r.split_once(" — ")).map(|(_, words)| words).unwrap_or(why) }
/// … of a refusal in two languages.
pub(crate) fn adapters(why: &crate::i18n::Said) -> crate::i18n::Said { why.each(|w| adapters_words(w).to_string()) }

/// The words of a refusal are the workspace's too: no more than this of them reaches the owner's screen or the log.
const WORDS_MAX: usize = 300;

/// One call of a bot's route at agentd through the core, the answer read within `max` and no longer than
/// `READ_TIMEOUT`: the JSON — or the status (0 — nothing came) and the words of the refusal, one line of at most
/// `WORDS_MAX` characters.
pub(crate) async fn ask(app: &App, method: reqwest::Method, path: &str, body: Option<&Value>, max: usize) -> Result<Value, (u16, crate::i18n::Said)> { ask_for(app, method, path, body, max, READ_TIMEOUT).await }
/// `ask` within `wait` (the pump of the host's inbox asks short: botinbox.rs).
pub(crate) async fn ask_for(app: &App, method: reqwest::Method, path: &str, body: Option<&Value>, max: usize, wait: Duration) -> Result<Value, (u16, crate::i18n::Said)> {
    let mut req = app.core_request(method, path).map_err(|e| (0, crate::i18n::said(&e)))?.timeout(wait);
    if let Some(b) = body { req = req.json(b); }
    let mut r = app.core_send(req).await.map_err(|e| (0, said!("the core does not answer: {e}")))?;
    let status = r.status();
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(|e| (0, said!("the core does not answer: {e}")))? {
        if bytes.len() + chunk.len() > max { let most = if max >= 1024 * 1024 { said!("{} MiB", max / 1024 / 1024) } else { said!("{} KiB", max / 1024) }; return Err((0, said!("the workspace's answer is over {most} — not read"))) }
        bytes.extend_from_slice(&chunk);
    }
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if status.is_success() { return Ok(v) }
    Err((status.as_u16(), crate::i18n::heard(&v).unwrap_or_else(|| String::from_utf8_lossy(&bytes[..bytes.len().min(4 * WORDS_MAX)]).into_owned().into()).each(|w| line(w, WORDS_MAX))))
}

/// The copy of a bot kept — unless the bot is gone meanwhile, or the copy is a read's (`gen` — the service's writes it
/// began after) that began before the service's last write to the bot's items —: in memory, and in the kv when what it
/// says is not what it said (when it was read, and under which count, does not make it another), or when the kv's is
/// older than `KEEP_EVERY_MS`; the apps are told when it changed, and "Inbox" is counted again when its questions did.
/// Some(true) — it changed; None — it is not kept.
fn keep(app: &Arc<App>, id: &str, copy: Value, gen: Option<u64>) -> Option<bool> {
    let changed = {
        // with `forget` under one lock: a read that ends after its bot was deleted brings no copy back
        let mut reads = app.bots.items.reads.lock().unwrap_or_else(|p| p.into_inner());
        if bots::one(app, id).is_err() { return None }
        let r = reads.entry(id.to_string()).or_default();
        // a read begun before the owner's close may have the item as it was before it: it would put that back for a
        // moment — the read behind the close brings what is now
        if gen.is_some_and(|g| g != r.gen) { r.again = true; return None }
        let was = r.held.take().unwrap_or_else(|| copy_of(app, id).map(|c| Held::of(&c)).unwrap_or_default());
        let mut now = Held::of(&copy);
        let changed = !was.there || was.sum != now.sum;
        now.written = was.written;
        if changed || now_ms() - was.written >= KEEP_EVERY_MS {
            if let Err(e) = app.store.put_kv(&key(id), &copy) { tracing::warn!("the copy of the items of bot {id} was not saved: {e:#}"); r.held = Some(was); return None }
            now.written = now_ms();
        }
        r.held = Some(now);
        changed
    };
    if changed {
        app.hub.bot_items_changed(id);
        if asks_kept(app, id, asks_in(&copy)) { crate::hub::refresh_derived(app.clone()); }
    }
    Some(changed)
}

// ---- the questions of the bots in "Inbox" ----

/// The open questions of a copy as "Inbox" takes them: `{n, title, chat, ask, epoch}` of each item that asks.
fn asks_in(c: &Value) -> Vec<Value> {
    if c["supported"] == false { return Vec::new() }
    c["items"].as_array().map(|a| a.iter().filter(|i| i["ask"].is_object()).map(|i| json!({ "n": i["n"], "title": i["title"], "chat": i["chat"], "ask": i["ask"], "epoch": c["epoch"] })).collect()).unwrap_or_default()
}

/// The copy of bot `id` as a read of the adapter's `list` leaves it (msgrig.rs).
#[cfg(test)]
pub(crate) fn read_for_tests(app: &Arc<App>, id: &str, list: &Value) { keep(app, id, admit(list, now_ms()), None); }
/// … and as an adapter of before leaves it.
#[cfg(test)]
pub(crate) fn unsupported_for_tests(app: &Arc<App>, id: &str) { keep(app, id, unsupported(now_ms(), "agent"), None); }

/// The questions of every bot, as the copies in the kv hold them (once after the start of the service).
fn asks_read(app: &App) -> HashMap<String, Vec<Value>> {
    bots::all(app).into_iter().filter_map(|b| { let a = asks_in(&copy_of(app, &b.id)?); (!a.is_empty()).then_some((b.id, a)) }).collect()
}

/// The questions of bot `id` as its copy has them now: true — they are not what they were.
fn asks_kept(app: &App, id: &str, now: Vec<Value>) -> bool {
    let mut all = app.bots.items.asks.lock().unwrap_or_else(|p| p.into_inner());
    let map = all.get_or_insert_with(|| asks_read(app));
    let was = map.get(id).cloned().unwrap_or_default();
    if was == now { return false }
    if now.is_empty() { map.remove(id); } else { map.insert(id.to_string(), now); }
    true
}

/// "Inbox"'s questions of the bots (api.rs `inbox_from`): every open question the copies hold — of a stopped workspace's
/// bots too —, from memory: the copies are not read for it. Each with its bot's name and picture, its workspace and whether
/// that runs (by the snapshot), the item, its conversation and the question; the key — `ask:<bot>:<epoch>:<n>:<ask id>` —
/// stays while the question does, and a store born anew gives its own (the epoch); `epoch` — the store's, as a field of its
/// own (none — the store has none). The longest waiting first.
pub fn asks_of(app: &App, projects: &[Value]) -> Vec<Value> {
    let held = { let mut all = app.bots.items.asks.lock().unwrap_or_else(|p| p.into_inner()); all.get_or_insert_with(|| asks_read(app)).clone() };
    if held.is_empty() { return Vec::new() }
    let running: HashSet<&str> = projects.iter().filter(|p| p.get("status").and_then(|s| s.as_str()) == Some("running")).filter_map(|p| p.get("name")?.as_str()).collect();
    let mut out: Vec<Value> = bots::all(app).into_iter().flat_map(|b| {
        let on = running.contains(b.workspace.as_str());
        held.get(&b.id).cloned().unwrap_or_default().into_iter().map(move |a| {
            let mut v = json!({ "key": format!("ask:{}:{}:{}:{}", b.id, a["epoch"].as_str().unwrap_or("0"), a["n"], a["ask"]["id"]), "bot": b.id, "name": b.name, "avatar": b.avatar,
                "project": b.workspace, "n": a["n"], "title": a["title"], "chat": a["chat"], "ask": a["ask"], "running": on });
            if let Some(e) = a["epoch"].as_str() { v["epoch"] = json!(e); }
            v
        })
    }).collect();
    out.sort_by_key(|a| a["ask"]["at"].as_u64().unwrap_or(0));
    out
}

/// What the owner is told of a new question (push.rs): "<bot> asks" and the question — one line, cut, its secrets
/// closed; plain words, no markup.
pub fn ask_notice(a: &Value) -> (String, String) {
    let name = line(a["name"].as_str().unwrap_or(""), 80);
    let q = crate::chanfmt::mask_secrets(&line(a["ask"]["question"].as_str().unwrap_or(""), QUESTION_MAX));
    (t!("{} is asking", if name.is_empty() { t!("Bot") } else { name.as_str() }), if q.chars().count() > 160 { format!("{}…", q.chars().take(159).collect::<String>()) } else { q })
}

/// A bot is deleted: its copy goes (bots.rs `delete`), and its questions with it — "Inbox" is counted again when it had any:
/// the frame the apps hold does not keep a question of a bot that is no more.
pub fn forget(app: &Arc<App>, id: &str) {
    let had = app.bots.items.asks.lock().unwrap_or_else(|p| p.into_inner()).as_mut().and_then(|all| all.remove(id)).is_some_and(|a| !a.is_empty());
    if had { crate::hub::refresh_derived(app.clone()); }
    let mut reads = app.bots.items.reads.lock().unwrap_or_else(|p| p.into_inner());
    if let Err(e) = app.store.del_kv(&key(id)) { tracing::warn!("the copy of the items of bot {id} was not removed: {e:#}"); }
    // a read under way keeps its entry: it frees it itself
    match reads.get_mut(id) { Some(r) if r.busy => r.held = Some(Held::default()), Some(_) => { reads.remove(id); } None => {} }
}

fn copy_of(app: &App, id: &str) -> Option<Value> { app.store.get_kv(&key(id)).ok().flatten().filter(|v| v.is_object()) }

/// Open item `n` of bot `id` as the copy has it (botinbox.rs: the conversation and the option's label of an answer it
/// records); Null — not there.
pub(crate) fn copied_item(app: &App, id: &str, n: u64) -> Value { copy_of(app, id).and_then(|c| c["items"].as_array().and_then(|a| a.iter().find(|i| i["n"].as_u64() == Some(n)).cloned())).unwrap_or(Value::Null) }

/// Whether the open questions of bot `id` are known here (notesover.rs): there is a copy of his items.
pub(crate) fn asks_known(app: &App, id: &str) -> bool { copy_of(app, id).is_some_and(|c| c["supported"] != false) }
/// Whether question `ask` stands on item `n` of bot `id` still, by the copy; None — it says nothing of that: there is none, or the adapter keeps no items now (msgrun.rs `asks`).
pub(crate) fn asks_still(app: &App, id: &str, n: u64, ask: u64) -> Option<bool> {
    let c = copy_of(app, id).filter(|c| c["supported"] != false)?;
    Some(c["items"].as_array()?.iter().any(|i| i["n"].as_u64() == Some(n) && i["ask"]["id"].as_u64() == Some(ask)))
}

/// A snapshot frame of workspace `ws` was taken in (hub.rs `take_in`): `items_v` — its counter of the writes of items,
/// None from an adapter that keeps none. When the frame says something new of the counter, the copies of the
/// workspace's bots that were not read under this number are read again — and under an adapter of before, the copies
/// that still say `supported`.
pub fn frame(app: &Arc<App>, ws: &str, items_v: Option<u64>) {
    {
        let mut seen = app.bots.items.seen.lock().unwrap_or_else(|p| p.into_inner());
        if seen.get(ws) == Some(&items_v) { return }
        seen.insert(ws.to_string(), items_v);
    }
    // against what is kept in memory: a frame comes up to ten times a second, and the kv is not read for it
    for b in bots::all(app).into_iter().filter(|b| b.workspace == ws) {
        let h = held_of(app, &b.id);
        let behind = match (items_v, h.there) {
            (Some(v), true) => h.v != Some(v) || !h.supported,
            (Some(_), false) => true,
            (None, true) => h.supported,
            (None, false) => false,
        };
        if behind { wanted(app, &b.id, Why::Count); }
    }
}

/// The hub found these workspaces running (hub.rs `start`, every 30 s and when the memory state of one changes): the
/// items of the bots of the ones that were not running at its last look are read — a workspace that has just started,
/// every running one after the service's own start.
pub fn on_running(app: &Arc<App>, running: &[String]) {
    let started: Vec<String> = {
        let mut ran = app.bots.items.ran.lock().unwrap_or_else(|p| p.into_inner());
        let started = running.iter().filter(|w| !ran.contains(*w)).cloned().collect();
        *ran = running.iter().cloned().collect();
        started
    };
    // a workspace that runs no more is forgotten: the first frame after its next start says something new
    app.bots.items.seen.lock().unwrap_or_else(|p| p.into_inner()).retain(|w, _| running.contains(w));
    if started.is_empty() { return }
    // a workspace started anew is read now, whatever pause its bots had
    for b in bots::all(app).into_iter().filter(|b| started.contains(&b.workspace)) { wanted(app, &b.id, Why::Now); }
}

/// Every five minutes (botsleep.rs `start`): the items of every bot whose workspace runs are read — whatever its
/// frames said, or did not say.
pub fn look(app: &Arc<App>) {
    let running = app.hub.running();
    for b in bots::all(app).into_iter().filter(|b| running.contains(&b.workspace)) { want(app, &b.id); }
}

// ---- HTTP ----

type R = Result<Json<Value>, ApiError>;

/// The epoch of the store the app read the item from, as the owner's write names it (`epoch` of the body): a word of Latin
/// letters and digits, passed on to the adapter — another store's is a conflict there; None — not named (an app of before).
fn named_epoch(body: &Value) -> Result<Option<String>, ApiError> {
    match body.get("epoch") {
        None | Some(Value::Null) => Ok(None),
        Some(e) => epoch_of(Some(e)).as_str().map(|e| Some(e.to_string())).ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, said!("epoch must be the epoch of the store: Latin letters and digits, up to 64 characters").into())),
    }
}

/// An item's number in an address: one to nine digits, not zero.
fn number(n: &str) -> Result<u64, ApiError> {
    Some(n).filter(|n| (1..=9).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())).and_then(|n| n.parse::<u64>().ok()).filter(|n| *n >= 1).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, said!("not found: the number has 1 to 9 digits").into()))
}

/// A refusal of the workspace as the owner reads it: the adapter's own words with its status when it refused by the
/// rules (400, 404, 409); anything else is a failure on the way.
fn refusal((code, why): (u16, crate::i18n::Said)) -> ApiError {
    if core_knows_not(&why) { return ApiError(StatusCode::CONFLICT, NO_CORE.into()) }
    match code { 400 | 404 | 409 => ApiError(StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY), adapters_words(why.now()).to_string().into()), _ => ApiError(StatusCode::BAD_GATEWAY, said!("the workspace did not answer as it should: {why}").into()) }
}

/// `GET /agents/api/bots/{id}/items`: the bot's items as the service has them — `{supported, running, at, epoch, items,
/// closed, next_wake_at, failed, why?, adapter?}` —, from the copy: a stopped workspace's too, and no workspace is asked for
/// the answer. `adapter` — `bot_items` of the workspace's adapter as the last read found it. `why` — with `supported: false`,
/// what does not keep the items yet: the workspace's adapter (`agent`) or the core (`core`). `at` — when the copy was last
/// read (ms), `null` — never yet; `epoch` — the store's; `running` — the workspace runs now, by the hub; `failed` — the words
/// of the last read when it failed (the items are the last ones read), `null` when it went. A running workspace whose copy is
/// missing, or was not read under the counter of its last frame, is read in the background.
pub async fn list(State(app): State<Arc<App>>, Path(id): Path<String>) -> R {
    let b = bots::one(&app, &id)?;
    let running = app.hub.running().contains(&b.workspace);
    // when it was read and under which count: from memory — the kv has them as of the copy's last write
    let h = held_of(&app, &b.id);
    if running {
        let seen = app.bots.items.seen.lock().unwrap_or_else(|p| p.into_inner()).get(&b.workspace).cloned().flatten();
        if !h.there || (seen.is_some() && h.v != seen) { wanted(&app, &b.id, Why::Count); }
    }
    let c = copy_of(&app, &b.id).unwrap_or_else(|| json!({ "supported": true }));
    let list = |k: &str| c.get(k).filter(|l| l.is_array()).cloned().unwrap_or_else(|| json!([]));
    let at = if h.there { h.at } else { c.get("at").and_then(|a| a.as_i64()) };
    let mut out = json!({ "supported": c["supported"] != false, "running": running, "at": at, "epoch": epoch_of(c.get("epoch")), "items": list("items"), "closed": list("closed"), "next_wake_at": c.get("next_wake_at").and_then(|a| a.as_u64()), "failed": c.get("failed").and_then(|f| f.as_str()) });
    // not supported: what does not keep the items yet — the workspace's adapter or the platform's core (a copy of before
    // does not say)
    if c["supported"] == false { if let Some(w) = c.get("why").and_then(|w| w.as_str()).filter(|w| matches!(*w, "agent" | "core")) { out["why"] = json!(w); } }
    // what the workspace's adapter keeps of the items, as the last read found it (below 3 the budget of a conversation does
    // not work there); not said — not known
    if let Some(a) = c.get("adapter").and_then(|a| a.as_u64()) { out["adapter"] = json!(a); }
    Ok(Json(out))
}

/// `GET /agents/api/bots/{id}/items/{n}[?after=<event id> | ?before=<event id>]`: one item with its events, from the workspace — `{supported,
/// epoch, item, events, more}`, checked as the copy is. A stopped workspace: 409. An adapter or a core that knows no
/// items: `supported: false`, and nothing else.
pub async fn one(State(app): State<Arc<App>>, Path((id, n)): Path<(String, String)>, Query(q): Query<HashMap<String, String>>) -> R {
    let n = number(&n)?;
    // the events after one the card has, or before the earliest it has: one of the two
    let id_of = |k: &str| match q.get(k).map(|a| a.trim()).filter(|a| !a.is_empty()) {
        None => Ok(None),
        Some(a) if (1..=20).contains(&a.len()) && a.bytes().all(|b| b.is_ascii_digit()) => Ok(Some(format!("?{k}={a}"))),
        Some(_) => Err(ApiError(StatusCode::BAD_REQUEST, said!("{k} must be the number of an event").into())),
    };
    let after = match (id_of("after")?, id_of("before")?) {
        (Some(_), Some(_)) => return Err(ApiError(StatusCode::BAD_REQUEST, said!("either after or before, not both").into())),
        (a, b) => a.or(b).unwrap_or_default(),
    };
    let b = bots::one(&app, &id)?;
    let none = || Ok(Json(json!({ "supported": false, "epoch": Value::Null, "item": Value::Null, "events": [], "more": false })));
    if !supports(&bots::reachable(&app, &b.workspace).await?) { return none() }
    let v = match ask(&app, reqwest::Method::GET, &format!("/projects/{}/bots/{}/items/{n}{after}", b.workspace, b.id), None, BODY_MAX).await {
        Ok(v) => v,
        Err((_, why)) if core_knows_not(&why) => return none(),
        Err(e) => return Err(refusal(e)),
    };
    let item = v.get("item").and_then(item).filter(|i| i["n"].as_u64() == Some(n)).ok_or_else(|| ApiError(StatusCode::BAD_GATEWAY, said!("the workspace answered in an unexpected form").into()))?;
    let events: Vec<Value> = v.get("events").and_then(|e| e.as_array()).map(|e| e.iter().take(SCAN_MAX).filter_map(|e| event(e, n)).take(EVENTS_MAX).collect()).unwrap_or_default();
    Ok(Json(json!({ "supported": true, "epoch": epoch_of(v.get("epoch")), "item": item, "events": events, "more": v.get("more").and_then(|m| m.as_bool()).unwrap_or(false) })))
}

/// `POST /agents/api/bots/{id}/items/{n}/close {status: "done" | "canceled", note?}`: the owner closes an item. The
/// workspace must run (409 otherwise), and its adapter must keep items. The answer — `{item, changed, epoch}`: the item
/// as the workspace now has it; the copy takes it at once — unless the copy is of another store —, and the whole list is
/// read again behind it.
pub async fn close(State(app): State<Arc<App>>, Path((id, n)): Path<(String, String)>, Json(body): Json<Value>) -> R {
    let n = number(&n)?;
    let bad = |m: crate::i18n::Said| ApiError(StatusCode::BAD_REQUEST, m);
    let status = body.get("status").and_then(|s| s.as_str()).filter(|s| matches!(*s, "done" | "canceled")).ok_or_else(|| bad(said!("status must be done or canceled")))?;
    let note = match body.get("note") {
        None | Some(Value::Null) => None,
        Some(Value::String(t)) if t.chars().nth(4 * TEXT_MAX).is_some() || text(t, usize::MAX).chars().count() > TEXT_MAX => return Err(bad(said!("the reason is {TEXT_MAX} characters at most"))),
        Some(Value::String(t)) => Some(text(t, TEXT_MAX)).filter(|t| !t.is_empty()),
        Some(_) => return Err(bad(said!("note must be text"))),
    };
    let named = named_epoch(&body)?;
    let b = bots::one(&app, &id)?;
    if !supports(&bots::reachable(&app, &b.workspace).await?) { return Err(ApiError(StatusCode::CONFLICT, said!("the agent of the workspace {} {NO_ADAPTER}", b.workspace).into())) }
    let mut sent = json!({ "status": status });
    if let Some(t) = &note { sent["note"] = json!(t); }
    if let Some(e) = &named { sent["epoch"] = json!(e); }
    // a refusal (closed otherwise, another store) or a request cut short: the copy is read again at once, not at its turn —
    // the app reads the item from it
    let v = match ask(&app, reqwest::Method::POST, &format!("/projects/{}/bots/{}/items/{n}/close", b.workspace, b.id), Some(&sent), BODY_MAX).await {
        Ok(v) => v,
        Err(e) => { wanted(&app, &b.id, Why::Now); return Err(refusal(e)) }
    };
    let closed = v.get("item").and_then(item).filter(|i| i["n"].as_u64() == Some(n)).ok_or_else(|| ApiError(StatusCode::BAD_GATEWAY, said!("the workspace answered in an unexpected form").into()))?;
    // the copy takes the item as it is now — the owner's screen does not wait for the next read —, and the read follows;
    // when it was read and under which count stay what they were. A copy of another store (born anew since the copy was
    // read: its epoch is not the close's) is not one the item's number means the same in: the read alone brings it
    let epoch = epoch_of(v.get("epoch"));
    // the service has written: a read of the list under way began before it, and keeps nothing
    app.bots.items.reads.lock().unwrap_or_else(|p| p.into_inner()).entry(b.id.clone()).or_default().gen += 1;
    if let Some(mut c) = copy_of(&app, &b.id).filter(|c| c["supported"] != false && (c["epoch"].is_null() || c["epoch"] == epoch)) {
        let without = |l: &Value| -> Vec<Value> { l.as_array().map(|a| a.iter().filter(|i| i["n"].as_u64() != Some(n)).cloned().collect()).unwrap_or_default() };
        let (open, mut rest) = (without(&c["items"]), without(&c["closed"]));
        let h = held_of(&app, &b.id);
        if h.there { c["at"] = json!(h.at); c["v"] = json!(h.v); }
        if matches!(closed["status"].as_str(), Some("done" | "canceled")) { rest.insert(0, closed.clone()); rest.truncate(CLOSED_MAX); c["items"] = json!(open); c["closed"] = json!(rest); keep(&app, &b.id, c, None); }
    }
    wanted(&app, &b.id, Why::Now);
    Ok(Json(json!({ "item": closed, "changed": v.get("changed").and_then(|c| c.as_bool()).unwrap_or(true), "epoch": epoch })))
}

/// A spending limit of the core that stops the new turns of a workspace now (`day_limit`): its words, as the tasks say it
/// (routines.rs), and which limit it is — `workspace` (the workspace's own) or `total` (the platform's).
pub(crate) struct DayLimit { pub words: String, pub reason: &'static str }

/// The word of a refusal by a spending limit (`code` beside `error` of a 402), as the core says it of its own (cloudd api.rs
/// `SPENDING_STOP`).
pub(crate) const SPENDING_STOP: &str = "spending_stop";

impl DayLimit {
    /// The refusal of a request by it: 402 — `{error, code: "spending_stop", reason}`.
    pub(crate) fn words(&self) -> &str { &self.words }
    pub(crate) fn refusal(&self) -> crate::botinbox::Said { crate::botinbox::Said(StatusCode::PAYMENT_REQUIRED, json!({ "error": self.words, "code": SPENDING_STOP, "reason": self.reason })) }
}

/// The spending limit of the core that stops the new turns of workspace `ws` now — its own or the total one —; None — none stops
/// them, or the core did not say.
pub(crate) async fn day_limit(app: &App, ws: &str) -> Option<DayLimit> {
    let st = app.core_get("/agents/budgets/state").await.ok()?;
    let b = st.as_array()?.iter().find(|b| b.get("blocked").and_then(|x| x.as_bool()) == Some(true) && matches!(b.get("scope").and_then(|x| x.as_str()), Some(sc) if sc == "total" || sc == ws))?;
    let total = b.get("scope").and_then(|x| x.as_str()) == Some("total");
    let who = if total { t!("in total").to_string() } else { ws.to_string() };
    Some(DayLimit { words: t!("the daily spending limit ({who}) is used up: ${:.2} of ${:.2} in 24 h", b.get("spent").and_then(|x| x.as_f64()).unwrap_or(0.0), b.get("per_day").and_then(|x| x.as_f64()).unwrap_or(0.0)), reason: if total { "total" } else { "workspace" } })
}

/// `POST /agents/api/bots/{id}/items/{n}/answer {ask, option? | text?, request_id}`: the owner answers the open question of
/// an item — with one of its options (`option`, its place from 0) or in the owner's own words (`text`, up to 2000). `ask` —
/// the question's id (`ask.id` of the item in the copy); `request_id` — the app's own id of this answer: the same one again
/// is the answer made, and no second message. One request of a bot at a time (its lock). No spending limit of the core may
/// stop the workspace's turns now (402, in the words of the tasks): the answer starts a turn of the bot. The answer is
/// recorded in the host's inbox first and goes now when the workspace takes it (botinbox.rs `answer`) — a stopped
/// workspace, an adapter that does not answer refuse it no more: it goes once they do. Its adapter must take answers
/// (`bot_items` 2 in its health: otherwise 409, what to update). The adapter refuses another question, none, a closed item
/// with 409 in its own words — the app reads the item again. The answer — `{item, changed, epoch}`, the item as the
/// workspace has it now (`deliver_answer`); recorded and not delivered now — the item as the copy has it (`answer_kept`),
/// 200 with `waits_for: "chat"` at a stopped workspace, 503 in words at one that runs (botinbox.rs).
pub async fn answer(State(app): State<Arc<App>>, Path((id, n)): Path<(String, String)>, Json(body): Json<Value>) -> Result<Json<Value>, crate::botinbox::Said> {
    let n = number(&n)?;
    let bad = |m: crate::i18n::Said| ApiError(StatusCode::BAD_REQUEST, m);
    let asked = body.get("ask").and_then(|a| a.as_u64()).filter(|a| (1..=SAFE_MAX).contains(a)).ok_or_else(|| bad(said!("ask must be the number of a question")))?;
    let rid = body.get("request_id").and_then(|r| r.as_str()).filter(|r| crate::ids::plain_id(r)).ok_or_else(|| bad(said!("request_id must be the id of a request: Latin letters, digits, - _ . :, up to 120 characters")))?.to_string();
    let option = match body.get("option") { None | Some(Value::Null) => None, Some(o) => Some(o.as_u64().filter(|k| (*k as usize) < OPTIONS_MAX).ok_or_else(|| bad(said!("option must be the number of an option, 0 to 5")))?) };
    let words = match body.get("text") {
        None | Some(Value::Null) => None,
        Some(Value::String(t)) if t.chars().nth(4 * TEXT_MAX).is_some() || text(t, usize::MAX).chars().count() > TEXT_MAX => return Err(bad(said!("the answer is {TEXT_MAX} characters at most")).into()),
        Some(Value::String(t)) => Some(text(t, TEXT_MAX)).filter(|t| !t.is_empty()),
        Some(_) => return Err(bad(said!("text must be text")).into()),
    };
    match (&option, &words) {
        (Some(_), Some(_)) => return Err(bad(said!("the answer is the number of an option (option) or your own words (text), not both")).into()),
        (None, None) => return Err(bad(said!("an answer is needed: the number of an option (option) or your own words (text)")).into()),
        _ => {}
    }
    let named = named_epoch(&body)?;
    let b = bots::one(&app, &id)?;
    let lock = app.bots.of(&b.id);
    let _one = lock.lock().await;
    if let Some(m) = day_limit(&app, &b.workspace).await { return Err(m.refusal()) }
    let mut sent = json!({ "ask": asked, "request_id": rid });
    if let Some(k) = option { sent["option"] = json!(k); }
    if let Some(t) = &words { sent["text"] = json!(t); }
    if let Some(e) = &named { sent["epoch"] = json!(e); }
    crate::botinbox::answer(&app, &b, n, sent).await.map(Json)
}

/// What became of one delivery of the owner's answer (`deliver_answer`): the answer as the app gets it (`Took`); refused by
/// the rules (`Refused`: the adapter's 400, 404, 409, a core of before, an adapter that takes no answers); failed on the way
/// (`Lost`: no answer, the adapter's 5xx, an answer of no form) — it may go again under its request_id.
pub(crate) enum Answered { Took(Value), Refused(ApiError), Lost(String) }

/// One delivery of the owner's answer `sent` to item `n` of bot `b` through the core (the route's own, and the host's inbox's
/// later ones: botinbox.rs). The adapter must take answers (`bot_items` 2 in `health`). The copy takes the item from the
/// adapter's answer and from nothing before it: a request cut short leaves the copy as the adapter has it, and the list is
/// read again behind it.
pub(crate) async fn deliver_answer(app: &Arc<App>, b: &Bot, n: u64, sent: &Value, health: &Value) -> Answered {
    if health.get("bot_items").and_then(|v| v.as_u64()).unwrap_or(0) < ANSWERS_FROM { return Answered::Refused(ApiError(StatusCode::CONFLICT, said!("the agent of the workspace {} {NO_ADAPTER}", b.workspace).into())) }
    // a request that does not come back leaves the copy as it is; the read behind it says what the adapter has
    let v = match ask(app, reqwest::Method::POST, &format!("/projects/{}/bots/{}/items/{n}/answer", b.workspace, b.id), Some(sent), BODY_MAX).await {
        Ok(v) => v,
        Err(e) => {
            wanted(app, &b.id, Why::Now);
            return if core_knows_not(&e.1) || matches!(e.0, 400 | 404 | 409) { Answered::Refused(refusal(e)) } else { Answered::Lost((refusal(e).1).into()) }
        }
    };
    let Some(now) = v.get("item").and_then(item).filter(|i| i["n"].as_u64() == Some(n)) else { wanted(app, &b.id, Why::Now); return Answered::Lost(t!("the workspace answered in an unexpected form").into()) };
    let epoch = epoch_of(v.get("epoch"));
    // the service has written: a read of the list under way began before it, and keeps nothing
    app.bots.items.reads.lock().unwrap_or_else(|p| p.into_inner()).entry(b.id.clone()).or_default().gen += 1;
    // the copy takes the item as the adapter has it now — a copy of the same store —, in the list of its status
    if let Some(mut c) = copy_of(app, &b.id).filter(|c| c["supported"] != false && (c["epoch"].is_null() || c["epoch"] == epoch)) {
        let without = |l: &Value| -> Vec<Value> { l.as_array().map(|a| a.iter().filter(|i| i["n"].as_u64() != Some(n)).cloned().collect()).unwrap_or_default() };
        let (mut open, mut closed) = (without(&c["items"]), without(&c["closed"]));
        if matches!(now["status"].as_str(), Some("done" | "canceled")) { closed.insert(0, now.clone()); closed.truncate(CLOSED_MAX); } else if open.len() < OPEN_MAX { open.push(now.clone()); open.sort_by_key(|i| i["n"].as_u64()); }
        let h = held_of(app, &b.id);
        if h.there { c["at"] = json!(h.at); c["v"] = json!(h.v); }
        c["items"] = json!(open);
        c["closed"] = json!(closed);
        keep(app, &b.id, c, None);
    }
    wanted(app, &b.id, Why::Now);
    let mut out = json!({ "item": now, "changed": v.get("changed").and_then(|c| c.as_bool()).unwrap_or(true), "epoch": epoch });
    // the item has no living conversation to take the answer: kept, it goes once there is one — the app says so (the word
    // the adapter has for it, and no other)
    if v.get("waits_for").and_then(|w| w.as_str()) == Some("chat") { out["waits_for"] = json!("chat"); }
    Answered::Took(out)
}

/// The owner's answer to a question of item `n` recorded in the host's inbox and not delivered yet (botinbox.rs: the
/// workspace stopped, its adapter silent, the answer lost on its way): the item as the copy has it — its question still on
/// it: the copy stays as the adapter has it, and nothing given to the app says the question went before the adapter says
/// so ("Inbox" leaves the question out while its answer waits: botinbox.rs `unanswered`). For the app of before,
/// `waits_for: "chat"` — its words for an answer recorded that the bot gets later.
pub(crate) fn answer_kept(app: &Arc<App>, b: &Bot, n: u64) -> Value {
    let Some(c) = copy_of(app, &b.id).filter(|c| c["supported"] != false) else { return json!({ "item": Value::Null, "changed": true, "epoch": Value::Null, "waits_for": "chat" }) };
    let it = c["items"].as_array().and_then(|a| a.iter().find(|i| i["n"].as_u64() == Some(n)).cloned()).unwrap_or(Value::Null);
    json!({ "item": it, "changed": true, "epoch": c["epoch"], "waits_for": "chat" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::RawQuery;
    use axum::response::IntoResponse;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    const BOT: &str = "a1b2c3d4e5f6";
    /// another bot of the same workspace, and one of a workspace that does not run
    const OTHER: &str = "b1b2c3d4e5f6";
    const IDLE: &str = "c1b2c3d4e5f6";
    const WS: &str = "orbit-api";
    const CHAT: &str = "c0000000-0000-4000-8000-0000000000c1";
    const WORKER: &str = "10000000-0000-4000-8000-000000000001";
    const GAP: Duration = Duration::from_millis(150);
    /// what the service says of a workspace that does not run (bots.rs `STOPPED`)
    const STOPPED: &str = "the workspace is stopped — start it";

    fn refused<T, E: Into<ApiError>>(r: Result<T, E>) -> (u16, String) { match r.map_err(Into::into) { Ok(_) => panic!("expected a refusal"), Err(ApiError(c, m)) => (c.as_u16(), m.into()) } }

    /// A core with one running workspace whose adapter keeps items — or is one of before, or behind a core of before.
    #[derive(Default)]
    struct Core {
        stopped: AtomicBool,
        /// what the adapter's health says of `bot_items`; None — nothing: an adapter of before
        level: Mutex<Option<u64>>,
        /// how many times the health was asked; how long a pad it carries (bytes)
        healths: AtomicUsize,
        health_pad: AtomicUsize,
        /// a core of before: it does not pass the routes of items on, and says "not found" itself
        old_core: AtomicBool,
        /// what the adapter answers to `GET items` of a bot — the body as it goes; none — its "not found"
        lists: Mutex<HashMap<String, String>>,
        /// … unless it fails: the status and the body, for every bot
        list_fails: Mutex<Option<(u16, Value)>>,
        /// … to `GET items/{n}` and to `POST items/{n}/close`: the status and the body
        one: Mutex<Option<(u16, Value)>>,
        close: Mutex<Option<(u16, Value)>>,
        /// … to `POST items/{n}/answer`
        answer: Mutex<Option<(u16, Value)>>,
        /// the state of the core's spending limits (`GET /agents/budgets/state`); None — the core does not say
        budgets: Mutex<Option<Value>>,
        /// the calls of the bots' routes: (method, op, query, body)
        calls: Mutex<Vec<(String, String, Option<String>, String)>>,
        /// the reads of a list: (bot, when it began)
        reads: Mutex<Vec<(String, std::time::Instant)>>,
        /// how long a read of a list takes (ms); how many are under way, and the most there were at once
        delay_ms: AtomicU64,
        under_way: AtomicUsize,
        most: AtomicUsize,
    }
    impl Core {
        fn reads_of(&self, bot: &str) -> Vec<std::time::Instant> { self.reads.lock().unwrap().iter().filter(|(b, _)| b == bot).map(|(_, at)| *at).collect() }
        fn ops(&self) -> Vec<String> { self.calls.lock().unwrap().iter().map(|(m, op, q, _)| format!("{m} {op}{}", q.as_ref().map(|q| format!("?{q}")).unwrap_or_default())).collect() }
        fn set_list(&self, bot: &str, v: u64, items: Vec<Value>, closed: Vec<Value>) { self.lists.lock().unwrap().insert(bot.to_string(), json!({ "v": v, "items": items, "closed": closed, "next_wake_at": null }).to_string()); }
    }

    /// An item as agentd gives it.
    fn an_item(n: u64, status: &str) -> Value {
        let closed = matches!(status, "done" | "canceled");
        json!({ "n": n, "title": format!("Item {n}"), "about": "Details.", "done_means": "It works.", "status": status, "chat": CHAT, "links": [{ "kind": "worker", "ref": WORKER, "title": "docs" }, { "kind": "url", "ref": "https://example.org/pr/12" }, { "kind": "file", "ref": "docs/plan.md" }],
            "ask": null, "wait": null, "version": 3, "created_at": 1_796_000_000_000u64, "updated_at": 1_796_000_060_000u64, "closed_at": if closed { json!(1_796_000_060_000u64) } else { Value::Null }, "closed_by": if closed { json!("bot") } else { Value::Null },
            "close_note": if closed { json!("Merged.") } else { Value::Null }, "last": { "at": 1_796_000_060_000u64, "by": "bot", "kind": "commented", "text": "Half done." } })
    }
    fn bot(id: &str, ws: &str, name: &str) -> Value { json!({ "id": id, "workspace": ws, "name": name, "slug": name.to_lowercase(), "avatar": "face:pilot:blue", "home": format!("/home/coder/.agentverse/bots/{}", name.to_lowercase()) }) }

    async fn rig() -> (Arc<App>, Arc<Core>, std::path::PathBuf) {
        let core = Arc::new(Core::default());
        *core.level.lock().unwrap() = Some(1);
        type S = State<Arc<Core>>;
        let answer = |a: Option<(u16, Value)>| match a { Some((code, v)) => (StatusCode::from_u16(code).unwrap(), Json(v)).into_response(), None => (StatusCode::NOT_FOUND, Json(json!({ "error": "agentd: 404" }))).into_response() };
        let router = axum::Router::new()
            .route("/api/projects/{p}", axum::routing::get(|State(c): S, Path(p): Path<String>| async move {
                if p != WS { return (StatusCode::NOT_FOUND, Json(json!({ "error": format!("project {p} not found") }))) }
                (StatusCode::OK, Json(json!({ "name": p, "kind": "workspace", "spec": { "hidden": false }, "workspace": { "status": if c.stopped.load(Ordering::Relaxed) { "stopped" } else { "running" } } }))) }))
            .route("/api/agents/budgets/state", axum::routing::get(|State(c): S| async move { match c.budgets.lock().unwrap().clone() { Some(v) => Json(v).into_response(), None => StatusCode::NOT_FOUND.into_response() } }))
            .route("/api/projects/{p}/agentd", axum::routing::get(|State(c): S| async move {
                c.healths.fetch_add(1, Ordering::SeqCst);
                let mut health = json!({ "version": "0.1.0", "protocol": 1, "bot_threads": true });
                if let Some(l) = *c.level.lock().unwrap() { health["bot_items"] = json!(l); }
                let pad = c.health_pad.load(Ordering::SeqCst);
                if pad > 0 { health["pad"] = json!("x".repeat(pad)); }
                Json(health) }))
            .route("/api/projects/{p}/bots/{*op}", axum::routing::any(move |State(c): S, method: axum::http::Method, Path((_, op)): Path<(String, String)>, RawQuery(q): RawQuery, body: String| async move {
                c.calls.lock().unwrap().push((method.to_string(), op.clone(), q, body));
                let (id, rest) = op.split_once('/').unwrap_or((op.as_str(), ""));
                let parts: Vec<&str> = rest.split('/').collect();
                if c.old_core.load(Ordering::Relaxed) && parts[0] == "items" { return (StatusCode::NOT_FOUND, Json(json!({ "error": format!("bot: not found — {op}") }))).into_response() }
                match (method.as_str(), parts.as_slice()) {
                    ("GET", ["items"]) => {
                        c.reads.lock().unwrap().push((id.to_string(), std::time::Instant::now()));
                        c.most.fetch_max(c.under_way.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                        // what it has when it is asked — the answer takes its time after that
                        let (body, fails) = (c.lists.lock().unwrap().get(id).cloned(), c.list_fails.lock().unwrap().clone());
                        tokio::time::sleep(Duration::from_millis(c.delay_ms.load(Ordering::Relaxed))).await;
                        c.under_way.fetch_sub(1, Ordering::SeqCst);
                        if let Some((code, v)) = fails { return (StatusCode::from_u16(code).unwrap(), Json(v)).into_response() }
                        match body { Some(b) => ([(axum::http::header::CONTENT_TYPE, "application/json")], b).into_response(), None => (StatusCode::NOT_FOUND, Json(json!({ "error": format!("agentd: 404 — bot {id} not found in this workspace") }))).into_response() }
                    }
                    ("GET", ["items", _]) => answer(c.one.lock().unwrap().clone()),
                    ("POST", ["items", _, "close"]) => answer(c.close.lock().unwrap().clone()),
                    ("POST", ["items", _, "answer"]) => answer(c.answer.lock().unwrap().clone()),
                    ("POST", ["retire"]) => Json(json!({ "chat": null, "stopped": false, "running": false })).into_response(),
                    _ => answer(None),
                } }))
            .with_state(core.clone());
        let (app, dir) = crate::ids::tests::app_over(router).await;
        app.store.put_kv("bots", &json!([bot(BOT, WS, "Pilot"), bot(OTHER, WS, "Owl"), bot(IDLE, "idle-ws", "Mole")])).unwrap();
        app.hub.set_projects(vec![json!({ "name": WS, "status": "running", "sessions": [], "ptys": [] }), json!({ "name": "idle-ws", "status": "stopped", "sessions": [], "ptys": [] })]);
        *app.bots.items.gap.lock().unwrap() = Some(GAP);
        (app, core, dir)
    }

    /// Every read asked for is over.
    async fn settled(app: &App) {
        for _ in 0..500 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            if app.bots.items.reads.lock().unwrap().values().all(|r| !r.busy && !r.again) { return }
        }
        panic!("the reads did not settle");
    }
    fn kinds(rx: &mut tokio::sync::broadcast::Receiver<Value>) -> Vec<String> { let mut out = Vec::new(); while let Ok(v) = rx.try_recv() { out.push(match v["kind"].as_str() { Some("bot_items") => format!("bot_items {}", v["bot"].as_str().unwrap_or("?")), k => k.unwrap_or("?").to_string() }); } out }
    async fn listed(app: &Arc<App>, id: &str) -> Value { match list(State(app.clone()), Path(id.to_string())).await { Ok(Json(v)) => v, Err(ApiError(c, m)) => panic!("{c}: {m}") } }
    fn numbers(l: &Value) -> Vec<u64> { l.as_array().unwrap().iter().map(|i| i["n"].as_u64().unwrap()).collect() }
    /// A snapshot frame of the workspace as the core passes it on, with the adapter's count of its items' writes.
    fn frame_of(items_v: Option<u64>) -> String {
        let mut f = json!({ "kind": "snapshot", "sessions": [{ "id": CHAT, "status": "idle" }], "ptys": [], "engines_v": 3 });
        if let Some(v) = items_v { f["items_v"] = json!(v); }
        f.to_string()
    }

    /// The copy follows `items_v` of the workspace's frames: a frame with a count the copies were not read under has the
    /// workspace's bots read — one at a time, a bot no sooner than the gap after its last read, and however many frames
    /// come meanwhile, once more after the read under way.
    #[tokio::test]
    async fn the_copy_is_read_by_the_count_in_the_frame_one_read_at_a_time() {
        let (app, core, dir) = rig().await;
        core.set_list(BOT, 100, vec![an_item(1, "working")], vec![]);
        core.set_list(OTHER, 100, vec![], vec![]);
        core.delay_ms.store(60, Ordering::Relaxed);
        let mut rx = app.hub.frames();
        let mut last = None;
        // nothing was read yet: the list says so, and asks for the read itself
        assert_eq!(listed(&app, IDLE).await, json!({ "supported": true, "running": false, "at": null, "epoch": null, "items": [], "closed": [], "next_wake_at": null, "failed": null }));
        // the first frame of the subscription: both bots of the workspace, one after the other
        crate::hub::take_in(&app, WS, &frame_of(Some(100)), &mut last);
        settled(&app).await;
        assert_eq!((core.reads_of(BOT).len(), core.reads_of(OTHER).len(), core.most.load(Ordering::SeqCst)), (1, 1, 1), "{:?}", core.ops());
        let c = copy_of(&app, BOT).unwrap();
        assert_eq!((c["v"].as_u64(), c["supported"].as_bool(), numbers(&c["items"]), c["items"][0].clone()), (Some(100), Some(true), vec![1], an_item(1, "working")));
        assert!(c["at"].as_i64().unwrap() > 1_700_000_000_000);
        let got = kinds(&mut rx);
        assert!(got.contains(&"project".to_string()) && got.contains(&format!("bot_items {BOT}")) && got.contains(&format!("bot_items {OTHER}")), "{got:?}");
        let l = listed(&app, BOT).await;
        assert_eq!((l["supported"].as_bool(), l["running"].as_bool(), l["at"].as_i64(), numbers(&l["items"]), l["closed"].clone(), l["next_wake_at"].clone()), (Some(true), Some(true), c["at"].as_i64(), vec![1], json!([]), Value::Null));
        // the same frame again brings nothing; nor does a read of the list by the app
        crate::hub::take_in(&app, WS, &frame_of(Some(100)), &mut last);
        settled(&app).await;
        assert_eq!((core.reads_of(BOT).len(), core.reads_of(OTHER).len(), kinds(&mut rx)), (1, 1, Vec::<String>::new()));
        // a frame that differs in the count alone is taken in: the bots are read again, and the apps hear of the bot whose
        // items changed — not of the one whose copy is what it was
        core.set_list(BOT, 101, vec![an_item(1, "working"), an_item(2, "planned")], vec![]);
        core.set_list(OTHER, 101, vec![], vec![]);
        crate::hub::take_in(&app, WS, &frame_of(Some(101)), &mut last);
        settled(&app).await;
        assert_eq!((core.reads_of(BOT).len(), core.reads_of(OTHER).len(), core.most.load(Ordering::SeqCst)), (2, 2, 1));
        assert_eq!((copy_of(&app, BOT).unwrap()["v"].as_u64(), numbers(&copy_of(&app, BOT).unwrap()["items"]), held_of(&app, OTHER).v, copy_of(&app, OTHER).unwrap()["v"].as_u64()), (Some(101), vec![1, 2], Some(101), Some(100)), "what says what it said is not written again");
        assert_eq!(kinds(&mut rx), ["project".to_string(), format!("bot_items {BOT}")]);
        // a workspace that moves its count in every frame: one read under way and one more after it, not one a frame
        core.delay_ms.store(120, Ordering::Relaxed);
        for v in 102..122u64 {
            core.set_list(BOT, v, vec![an_item(1, "working"), an_item(2, "working")], vec![]);
            core.set_list(OTHER, v, vec![], vec![]);
            crate::hub::take_in(&app, WS, &frame_of(Some(v)), &mut last);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        settled(&app).await;
        let (mine, others) = (core.reads_of(BOT), core.reads_of(OTHER));
        assert!((3..=7).contains(&mine.len()) && (3..=7).contains(&others.len()), "a read under way and one or two after it, not one a frame: {} {}", mine.len(), others.len());
        assert_eq!((core.most.load(Ordering::SeqCst), held_of(&app, BOT).v, held_of(&app, OTHER).v), (1, Some(121), Some(121)), "never two reads of a workspace at once; the last read has the last count");
        for w in mine.windows(2).chain(others.windows(2)) { assert!(w[1] - w[0] >= GAP - Duration::from_millis(5), "{:?}", w[1] - w[0]); }
        // the gap is the bot's own, whatever else holds a read back: one bot alone, an adapter that answers at once, a
        // read asked for while one is under way — the second begins no sooner than the gap after the first began
        // (a longer gap here: what is measured is when the adapter was asked, a request of the health later each time)
        let long = Duration::from_millis(400);
        *app.bots.items.gap.lock().unwrap() = Some(long);
        core.delay_ms.store(0, Ordering::Relaxed);
        tokio::time::sleep(long).await;
        let had = core.reads_of(OTHER).len();
        for _ in 0..5 { want(&app, OTHER); }
        tokio::time::sleep(Duration::from_millis(40)).await;
        for _ in 0..5 { want(&app, OTHER); }
        settled(&app).await;
        let two = core.reads_of(OTHER)[had..].to_vec();
        assert!(two.len() == 2 && two[1] - two[0] >= long - Duration::from_millis(100), "{} reads, {:?}", two.len(), two.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>());
        *app.bots.items.gap.lock().unwrap() = Some(GAP);
        // … and what is asked for while a read is under way is not lost: one more read follows it, however many times it
        // was asked, and has what the adapter has by then
        core.delay_ms.store(150, Ordering::Relaxed);
        tokio::time::sleep(GAP).await;
        // (the count that moved above for nothing in the other bot's items doubled its pause: back to the gap)
        app.bots.items.reads.lock().unwrap().get_mut(OTHER).unwrap().pause = None;
        let had = core.reads_of(OTHER).len();
        core.set_list(OTHER, 300, vec![], vec![]);
        want(&app, OTHER);
        tokio::time::sleep(Duration::from_millis(40)).await;
        core.set_list(OTHER, 301, vec![an_item(9, "working")], vec![]);
        for _ in 0..3 { want(&app, OTHER); }
        settled(&app).await;
        assert_eq!((core.reads_of(OTHER).len() - had, copy_of(&app, OTHER).unwrap()["v"].as_u64(), numbers(&copy_of(&app, OTHER).unwrap()["items"])), (2, Some(301), vec![9]));
        // the app's own look at a list whose copy is of an older count has it read — and a copy of the last count does not
        let before = core.reads_of(BOT).len();
        listed(&app, BOT).await;
        settled(&app).await;
        assert_eq!(core.reads_of(BOT).len(), before);
        app.bots.items.seen.lock().unwrap().insert(WS.to_string(), Some(500));
        listed(&app, BOT).await;
        settled(&app).await;
        assert_eq!(core.reads_of(BOT).len(), before + 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stopped workspace is shown from the copy and is never asked: the list answers with what was read last, one
    /// item and the close say that the workspace is stopped.
    #[tokio::test]
    async fn a_stopped_workspace_gives_the_copy_and_is_not_asked() {
        let (app, core, dir) = rig().await;
        core.set_list(BOT, 7, vec![an_item(1, "working"), an_item(2, "needs_owner")], vec![an_item(3, "done")]);
        want(&app, BOT);
        settled(&app).await;
        let was = copy_of(&app, BOT).unwrap();
        // the workspace stops
        core.stopped.store(true, Ordering::Relaxed);
        app.hub.set_projects(vec![json!({ "name": WS, "status": "stopped", "sessions": [], "ptys": [] })]);
        on_running(&app, &[]);
        let asked = core.ops();
        let l = listed(&app, BOT).await;
        // (`adapter`: what its adapter's health said when the read asked it)
        assert_eq!(l, json!({ "supported": true, "running": false, "at": was["at"], "epoch": null, "items": [an_item(1, "working"), an_item(2, "needs_owner")], "closed": [an_item(3, "done")], "next_wake_at": null, "failed": null, "adapter": 1 }));
        // nothing reads a workspace that does not run: not the list, not a frame that is late, not the look, not a wish
        frame(&app, WS, Some(8));
        look(&app);
        want(&app, BOT);
        settled(&app).await;
        assert_eq!((core.ops(), copy_of(&app, BOT).unwrap()), (asked.clone(), was));
        // one item and the close need the workspace
        assert_eq!(refused(one(State(app.clone()), Path((BOT.to_string(), "1".to_string())), Query(HashMap::new())).await), (409, STOPPED.to_string()));
        assert_eq!(refused(close(State(app.clone()), Path((BOT.to_string(), "1".to_string())), Json(json!({ "status": "done" }))).await), (409, STOPPED.to_string()));
        assert_eq!(core.ops(), asked);
        // a bot that is none
        assert_eq!(refused(list(State(app.clone()), Path("ffffffffffff".to_string())).await), (404, "bot not found".to_string()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What a workspace says of items is its own word: what is no item is left out, every text is cut to the model's
    /// limit, a link is a worker, an http(s) address or a path, the lists and the whole are bounded.
    #[tokio::test]
    async fn what_a_workspace_says_of_items_is_cut_or_left_out() {
        let with = |f: &dyn Fn(&mut Value)| { let mut i = an_item(1, "working"); f(&mut i); i };
        // what is no item: no number, a status of its own, a conversation that is no plain id, no title
        for bad in [with(&|i| i["n"] = json!("1")), with(&|i| i["n"] = json!(0)), with(&|i| i["n"] = json!(-4)), with(&|i| i["n"] = json!(1.5)), with(&|i| i["n"] = json!(1_000_000_000u64)), with(&|i| { i.as_object_mut().unwrap().remove("n"); }),
            with(&|i| i["status"] = json!("paused")), with(&|i| i["status"] = json!("Working")), with(&|i| i["status"] = json!(1)), with(&|i| i["chat"] = json!("../../etc/passwd")), with(&|i| i["chat"] = json!("c1/../../other?x")), with(&|i| i["chat"] = json!("")),
            with(&|i| i["title"] = json!(" \u{200B}\n ")), with(&|i| i["title"] = json!(["a title"])), json!("an item"), json!(["n", 1]), Value::Null] {
            assert_eq!(item(&bad), None, "{}", bad.to_string().chars().take(200).collect::<String>());
        }
        assert_eq!(item(&an_item(1, "working")), Some(an_item(1, "working")), "what agentd gives comes in as it is");
        // the texts: within the model's limits, no controls, no characters that hide or turn the line
        let i = item(&with(&|i| { i["title"] = json!(format!("Pay \u{202E}now\u{202C}\n{}", "ç".repeat(1_000_000))); i["about"] = json!(format!("a\u{0}b\u{200B}\n{}", "ñ".repeat(1_000_000))); i["done_means"] = json!("ü".repeat(501)); i["last"]["text"] = json!("x".repeat(10_000)); })).unwrap();
        assert_eq!((i["title"].as_str().unwrap().chars().count(), i["about"].as_str().unwrap().chars().count(), i["done_means"].as_str().unwrap().chars().count(), i["last"]["text"].as_str().unwrap().len()), (120, 2000, 500, 200));
        assert!(i["title"].as_str().unwrap().starts_with("Pay now ç") && i["about"].as_str().unwrap().starts_with("ab\nñ"), "{i}");
        // what is not to be taken in here, and what is not what it says (the question is taken in as its own test says)
        let i = item(&with(&|i| { i["status"] = json!("needs_owner"); i["ask"] = json!({ "id": 1, "question": "?" }); i["wait"] = json!({ "until": 5 }); i["version"] = json!(1e300); i["updated_at"] = json!(u64::MAX); i["closed_at"] = json!(5); i["closed_by"] = json!("root"); i["close_note"] = json!("x");
            i["last"] = json!({ "at": 1, "by": "bot", "kind": "<script>" }); i["evil"] = json!("extra"); })).unwrap();
        assert_eq!((i["ask"].clone(), i["wait"].clone(), i["version"].as_u64(), i["updated_at"].as_u64(), i["closed_at"].clone(), i["closed_by"].clone(), i["close_note"].clone(), i["last"].clone(), i.get("evil")), (json!({ "id": 1, "at": 0, "question": "?", "options": [] }), Value::Null, Some(0), Some(0), Value::Null, Value::Null, Value::Null, Value::Null, None));
        assert_eq!(item(&with(&|i| { i["status"] = json!("canceled"); i["closed_at"] = json!(9); i["closed_by"] = json!("root"); i["close_note"] = json!("ń".repeat(3000)); })).map(|i| (i["closed_at"].as_u64(), i["closed_by"].clone(), i["close_note"].as_str().unwrap().chars().count())), Some((Some(9), Value::Null, 2000)));
        // the links: a worker by a plain id, an address of http or https, a path; any other is left out and the item stays
        let links = json!([{ "kind": "worker", "ref": WORKER, "title": "docs" }, { "kind": "worker", "ref": "../../victim" }, { "kind": "url", "ref": "https://example.org/a?b=1#c" }, { "kind": "url", "ref": "HTTP://Example.org/x", "title": "t\u{202E}it\nle" },
            { "kind": "url", "ref": "javascript:alert(1)" }, { "kind": "url", "ref": " https://example.org" }, { "kind": "url", "ref": "https://example.org/a b" }, { "kind": "url", "ref": "https://" }, { "kind": "url", "ref": "https:///etc" }, { "kind": "url", "ref": "data:text/html,x" },
            { "kind": "url", "ref": format!("https://example.org/{}", "a".repeat(500)) }, { "kind": "url", "ref": "https://exa\u{200B}mple.org" }, { "kind": "url", "ref": "ftp://example.org" }, { "kind": "file", "ref": format!("docs/{}", "p".repeat(400)) }, { "kind": "file", "ref": "" },
            { "kind": "job", "ref": "nightly" }, { "kind": "pr", "ref": "12" }, { "ref": "x" }, "https://example.org", { "kind": "url", "ref": 5 }]);
        let i = item(&with(&|i| i["links"] = links.clone())).unwrap();
        assert_eq!(i["links"], json!([{ "kind": "worker", "ref": WORKER, "title": "docs" }, { "kind": "url", "ref": "https://example.org/a?b=1#c" }, { "kind": "url", "ref": "HTTP://Example.org/x", "title": "tit le" }, { "kind": "file", "ref": format!("docs/{}", "p".repeat(295)) }]));
        let many: Vec<Value> = (0..500).map(|k| json!({ "kind": "file", "ref": format!("f{k}") })).collect();
        assert_eq!(item(&with(&|i| i["links"] = json!(many))).unwrap()["links"].as_array().unwrap().len(), 12);
        // the list: a thousand items are thirty, each number once, each in the list of its own status, the rest left out
        let crowd: Vec<Value> = (1..=1000).map(|n| an_item(n, "working")).collect();
        let c = admit(&json!({ "v": 5, "items": crowd, "closed": (1001..=1100).map(|n| an_item(n, "done")).collect::<Vec<_>>(), "next_wake_at": "soon" }), 77);
        assert_eq!((c["at"].as_i64(), c["v"].as_u64(), c["supported"].as_bool(), numbers(&c["items"]), numbers(&c["closed"]), c["next_wake_at"].clone()), (Some(77), Some(5), Some(true), (1..=30).collect::<Vec<_>>(), (1001..=1020).collect::<Vec<_>>(), Value::Null));
        let c = admit(&json!({ "v": "5", "items": [an_item(1, "working"), an_item(1, "planned"), an_item(2, "done"), { "n": "x" }, an_item(3, "paused"), an_item(4, "waiting")], "closed": [an_item(5, "needs_owner"), an_item(2, "canceled"), an_item(6, "canceled")], "next_wake_at": 1_796_000_000_000u64 }), 1);
        assert_eq!((c["v"].clone(), numbers(&c["items"]), numbers(&c["closed"]), c["items"][0]["status"].as_str(), c["next_wake_at"].as_u64()), (Value::Null, vec![1, 4, 5], vec![2, 6], Some("working"), Some(1_796_000_000_000)));
        assert_eq!(admit(&json!({ "items": "all of them", "closed": { "n": 1 } }), 1)["items"], json!([]));
        // … and all of it within a megabyte: thirty open items at their limits in the widest characters fit, and of twenty
        // closed ones as fat only those that still do — the open ones come first
        let fat = |n: u64, status: &str| with(&|i| { *i = an_item(n, status); i["about"] = json!("😀".repeat(2000)); i["done_means"] = json!("😀".repeat(500)); if status == "done" { i["close_note"] = json!("😀".repeat(2000)); }
            i["links"] = json!((0..12).map(|k| json!({ "kind": "file", "ref": format!("{k}{}", "😀".repeat(299)), "title": "😀".repeat(120) })).collect::<Vec<_>>()); });
        let c = admit(&json!({ "v": 1, "items": (1..=30).map(|n| fat(n, "working")).collect::<Vec<_>>(), "closed": (31..=50).map(|n| fat(n, "done")).collect::<Vec<_>>() }), 1);
        let (open, closed) = (c["items"].as_array().unwrap().len(), c["closed"].as_array().unwrap().len());
        assert!(open == 30 && (1..10).contains(&closed) && c.to_string().len() <= COPY_MAX + 1024 && c.to_string().len() > COPY_MAX - 64 * 1024, "{open} open, {closed} closed, {} bytes", c.to_string().len());
        // the events of an item
        let ev = |f: &dyn Fn(&mut Value)| { let mut e = json!({ "id": 12, "item": 1, "ts": 1_796_000_000_000u64, "by": "bot", "chat": CHAT, "kind": "commented", "data": { "text": "Half done." } }); f(&mut e); e };
        assert_eq!(event(&ev(&|_| {}), 1), Some(ev(&|_| {})));
        for bad in [ev(&|e| e["id"] = json!("12")), ev(&|e| e["id"] = json!(-1)), ev(&|e| e["item"] = json!(2)), ev(&|e| e["by"] = json!("root")), ev(&|e| e["kind"] = json!("DROP TABLE")), ev(&|e| e["kind"] = json!("")), json!(7)] { assert_eq!(event(&bad, 1), None, "{bad}"); }
        let deep = json!({ "a": { "b": { "c": { "d": { "e": "too deep" } } } }, "text": format!("x\u{0}\u{202E}{}", "y".repeat(5000)), "Bad Key": 1, "list": (0..100).collect::<Vec<_>>(), "link": { "kind": "url", "ref": "javascript:alert(1)" }, "fields": { "title": { "from": "a", "to": "b" } }, "forced": true, "n": 3 });
        let e = event(&ev(&|e| { e["data"] = deep.clone(); e["chat"] = json!("../x"); e["ts"] = json!("now"); }), 1).unwrap();
        assert_eq!((e["chat"].clone(), e["ts"].as_u64(), e["data"]["a"].clone(), e["data"]["text"].as_str().unwrap().len(), e["data"].get("Bad Key"), e["data"]["list"].as_array().unwrap().len(), e["data"].get("link"), e["data"]["fields"].clone(), e["data"]["forced"].clone()),
            (Value::Null, Some(0), json!({ "b": { "c": null } }), 2000, None, 16, None, json!({ "title": { "from": "a", "to": "b" } }), json!(true)));
        assert_eq!(event(&ev(&|e| e["data"] = json!({ "link": { "kind": "url", "ref": "https://example.org/pr/12", "title": "PR" } })), 1).unwrap()["data"], json!({ "link": { "kind": "url", "ref": "https://example.org/pr/12", "title": "PR" } }));
        let huge: serde_json::Map<String, Value> = (0..16).map(|k| (format!("k{}", (b'a' + k as u8) as char), json!("z".repeat(2000)))).collect();
        assert_eq!(event(&ev(&|e| e["data"] = Value::Object(huge.clone())), 1).unwrap()["data"], json!({}), "data over its size is left out, the event stays");
        assert_eq!(event(&ev(&|e| e["data"] = json!("text")), 1).unwrap()["data"], json!({}));
        // end to end: megabytes of it from the adapter leave a copy within the limits — and an answer too long to read, one
        // that is no list, or no JSON at all, leaves the items of the copy as they were — the copy says the read failed
        let (app, core, dir) = rig().await;
        let mut hostile: Vec<Value> = vec![an_item(1, "working"), with(&|i| { i["n"] = json!(2); i["title"] = json!("ç".repeat(1_000_000)); }), with(&|i| { i["n"] = json!(3); i["chat"] = json!("../../other"); }), with(&|i| { i["n"] = json!("4"); }), with(&|i| { i["n"] = json!(5); i["status"] = json!("root"); })];
        hostile.extend((6..=1000).map(|n| an_item(n, "working")));
        core.lists.lock().unwrap().insert(BOT.to_string(), json!({ "v": 9, "items": hostile, "closed": [] }).to_string());
        assert!(core.lists.lock().unwrap()[BOT].len() > 2 * 1024 * 1024);
        want(&app, BOT);
        settled(&app).await;
        let c = copy_of(&app, BOT).unwrap();
        assert_eq!((numbers(&c["items"])[..3].to_vec(), c["items"].as_array().unwrap().len(), c["items"][1]["title"].as_str().unwrap().chars().count()), (vec![1, 2, 6], 30, 120));
        assert!(app.store.get_kv(&key(BOT)).unwrap().unwrap().to_string().len() < 64 * 1024);
        let mut rx = app.hub.frames();
        for (body, says) in [(format!("{{\"v\":10,\"items\":[],\"pad\":\"{}\"}}", "x".repeat(BODY_MAX)), "the workspace's answer is over 4 MiB — not read"), ("{\"v\":10,\"items\":{}}".to_string(), "the workspace's answer is not a list"), ("[]".to_string(), "the workspace's answer is not a list"), ("not json".to_string(), "the workspace's answer is not a list"), (String::new(), "the workspace's answer is not a list")] {
            core.lists.lock().unwrap().insert(BOT.to_string(), body);
            want(&app, BOT);
            settled(&app).await;
            let mut now = copy_of(&app, BOT).unwrap();
            assert_eq!(now["failed"], says);
            now["failed"] = Value::Null;
            assert_eq!(now, c);
        }
        assert_eq!(kinds(&mut rx), [format!("bot_items {BOT}"), format!("bot_items {BOT}")], "the apps hear that a read failed, and that its words changed — not of every failure");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An adapter that does not say it keeps items is not asked for them, and a core of before does not pass the routes
    /// on: either way the app is told `supported: false`, with no error — and a close says what to update.
    #[tokio::test]
    async fn an_adapter_or_a_core_of_before_has_no_items_for_the_app() {
        let (app, core, dir) = rig().await;
        core.set_list(BOT, 3, vec![an_item(1, "working")], vec![]);
        let item_of = |n: &str, q: &[(&str, &str)]| one(State(app.clone()), Path((BOT.to_string(), n.to_string())), Query(q.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()));
        let closing = |n: &str| close(State(app.clone()), Path((BOT.to_string(), n.to_string())), Json(json!({ "status": "done" })));
        // an adapter of before: its frames carry no count and its health no word of items
        *core.level.lock().unwrap() = None;
        let mut last = None;
        crate::hub::take_in(&app, WS, &frame_of(None), &mut last);
        settled(&app).await;
        assert!(core.ops().is_empty() && copy_of(&app, BOT).is_none(), "nothing is asked of it by a frame");
        // the app looks: not known yet — and then known, without a call of a route the adapter does not have
        assert_eq!(listed(&app, BOT).await, json!({ "supported": true, "running": true, "at": null, "epoch": null, "items": [], "closed": [], "next_wake_at": null, "failed": null }));
        settled(&app).await;
        let l = listed(&app, BOT).await;
        assert_eq!((l["supported"].as_bool(), l["running"].as_bool(), l["at"].is_i64(), l["items"].clone(), l["why"].as_str()), (Some(false), Some(true), true, json!([]), Some("agent")));
        assert_eq!(item_of("1", &[]).await.unwrap().0, json!({ "supported": false, "epoch": null, "item": null, "events": [], "more": false }));
        assert_eq!(refused(closing("1").await), (409, "the agent of the workspace orbit-api cannot do this yet — update the workspace and try again".to_string()));
        assert!(core.ops().is_empty(), "{:?}", core.ops());
        // the adapter is updated: its frame carries the count, and the copy is read (the list it gives is of the count of
        // its frames, so the app's own look at the list asks for no read)
        *core.level.lock().unwrap() = Some(1);
        let mut rx = app.hub.frames();
        crate::hub::take_in(&app, WS, &frame_of(Some(3)), &mut last);
        settled(&app).await;
        let l = listed(&app, BOT).await;
        assert_eq!((l["supported"].as_bool(), numbers(&l["items"]), l.get("why")), (Some(true), vec![1], None));
        assert!(kinds(&mut rx).contains(&format!("bot_items {BOT}")));
        // a core of before under an adapter that keeps items: the core's own "not found"
        core.old_core.store(true, Ordering::Relaxed);
        core.set_list(BOT, 4, vec![an_item(1, "working")], vec![]);
        crate::hub::take_in(&app, WS, &frame_of(Some(4)), &mut last);
        settled(&app).await;
        let l = listed(&app, BOT).await;
        assert_eq!((l["supported"].as_bool(), l["items"].clone(), l["why"].as_str()), (Some(false), json!([]), Some("core")), "what was kept of it is not shown as if it were current");
        assert_eq!(item_of("1", &[]).await.unwrap().0, json!({ "supported": false, "epoch": null, "item": null, "events": [], "more": false }));
        assert_eq!(refused(closing("1").await), (409, NO_CORE.to_string()));
        // … and back; then the adapter is put back to one of before, and its frames lose the count
        core.old_core.store(false, Ordering::Relaxed);
        core.set_list(BOT, 5, vec![an_item(1, "working")], vec![]);
        crate::hub::take_in(&app, WS, &frame_of(Some(5)), &mut last);
        settled(&app).await;
        assert_eq!(listed(&app, BOT).await["supported"], true);
        settled(&app).await;
        let reads = core.reads_of(BOT).len();
        *core.level.lock().unwrap() = None;
        crate::hub::take_in(&app, WS, &frame_of(None), &mut last);
        settled(&app).await;
        assert_eq!((copy_of(&app, BOT).unwrap()["supported"].as_bool(), core.reads_of(BOT).len()), (Some(false), reads), "the frame without a count had the copy looked at again, and the adapter was not asked for a list");
        assert_eq!(listed(&app, BOT).await["supported"], false);
        // a higher word in the health is an adapter that keeps items too
        *core.level.lock().unwrap() = Some(3);
        core.set_list(BOT, 6, vec![an_item(1, "working")], vec![]);
        crate::hub::take_in(&app, WS, &frame_of(Some(6)), &mut last);
        settled(&app).await;
        assert_eq!(listed(&app, BOT).await["supported"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// One item comes from its workspace, checked like the copy: the item and its events as the app may take them, the
    /// query passed on, the adapter's refusal in its own words.
    #[tokio::test]
    async fn one_item_with_its_events_comes_from_the_workspace_checked() {
        let (app, core, dir) = rig().await;
        let item_of = |n: &str, q: &[(&str, &str)]| one(State(app.clone()), Path((BOT.to_string(), n.to_string())), Query(q.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()));
        let good = |id: u64| json!({ "id": id, "item": 1, "ts": 1_796_000_000_000u64 + id, "by": "bot", "chat": CHAT, "kind": "commented", "data": { "text": format!("step {id}") } });
        let mut it = an_item(1, "working");
        it["about"] = json!("ñ".repeat(5000));
        it["links"] = json!([{ "kind": "url", "ref": "javascript:alert(1)" }, { "kind": "url", "ref": "https://example.org/pr/12" }]);
        let mut events: Vec<Value> = vec![good(1), json!({ "id": "2", "item": 1, "by": "bot", "kind": "commented" }), json!({ "id": 3, "item": 2, "by": "bot", "kind": "commented" }), json!({ "id": 4, "item": 1, "by": "root", "kind": "commented" }), good(5)];
        events.extend((6..200).map(good));
        *core.one.lock().unwrap() = Some((200, json!({ "item": it, "events": events, "more": true, "extra": "x" })));
        let Json(v) = item_of("1", &[("after", "12")]).await.unwrap();
        assert_eq!((v["supported"].as_bool(), v["more"].as_bool(), v["item"]["about"].as_str().unwrap().chars().count(), v["item"]["links"].clone(), v.get("extra")), (Some(true), Some(true), 2000, json!([{ "kind": "url", "ref": "https://example.org/pr/12" }]), None));
        assert_eq!((v["events"].as_array().unwrap().len(), v["events"][0].clone(), v["events"][1]["id"].as_u64()), (50, good(1), Some(5)));
        assert_eq!(core.ops(), [format!("GET {BOT}/items/1?after=12")]);
        // what is no number or no event id never reaches the core
        for n in ["0", "abc", "1234567890", "-1", "1.5", ""] { assert_eq!(refused(item_of(n, &[]).await), (404, "not found: the number has 1 to 9 digits".to_string()), "{n}"); }
        for after in ["soon", "-1", "1 OR 1", "123456789012345678901"] { assert_eq!(refused(item_of("1", &[("after", after)]).await), (400, "after must be the number of an event".to_string()), "{after}"); }
        for before in ["soon", "-1", "123456789012345678901"] { assert_eq!(refused(item_of("1", &[("before", before)]).await), (400, "before must be the number of an event".to_string()), "{before}"); }
        assert_eq!(refused(item_of("1", &[("after", "3"), ("before", "9")]).await), (400, "either after or before, not both".to_string()));
        assert_eq!(core.ops().len(), 1);
        // the events before one the card has are asked for the same way
        let _ = item_of("1", &[("before", "12")]).await.unwrap();
        assert_eq!(core.ops().last().cloned(), Some(format!("GET {BOT}/items/1?before=12")));
        core.calls.lock().unwrap().pop();
        // an answer that is not that item is none
        *core.one.lock().unwrap() = Some((200, json!({ "item": an_item(2, "working"), "events": [] })));
        assert_eq!(refused(item_of("1", &[]).await), (502, "the workspace answered in an unexpected form".to_string()));
        *core.one.lock().unwrap() = Some((200, json!({ "events": [] })));
        assert_eq!(refused(item_of("1", &[]).await).0, 502);
        // the adapter's refusal keeps its status and its own words; a failure on the way is a failure
        *core.one.lock().unwrap() = Some((404, json!({ "error": "agentd: 404 — no. 9 not found with the bot: there is no such number, or it was closed long ago and taken off the list" })));
        assert_eq!(refused(item_of("9", &[]).await), (404, "no. 9 not found with the bot: there is no such number, or it was closed long ago and taken off the list".to_string()));
        *core.one.lock().unwrap() = Some((500, json!({ "error": "agentd: 500 — the bot's home: items/items.json does not read" })));
        assert_eq!(refused(item_of("1", &[]).await), (502, "the workspace did not answer as it should: agentd: 500 — the bot's home: items/items.json does not read".to_string()));
        // the words of a refusal are the workspace's own: a line of them, not megabytes and not a second line
        *core.one.lock().unwrap() = Some((409, json!({ "error": format!("agentd: 409 — taken\u{202e}\nthe second line {}", "é".repeat(1_000_000)) })));
        let (code, said) = refused(item_of("1", &[]).await);
        assert!(code == 409 && said.starts_with("taken the second line ééé") && said.chars().count() < 300 && !said.contains('\n'), "{code} {}", said.chars().take(80).collect::<String>());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner closes an item through the service: the body is checked here, the adapter closes, the copy takes the
    /// item at once and the apps are told, and the whole list is read again behind it. The adapter's refusal comes in
    /// its own words.
    #[tokio::test]
    async fn the_owner_closes_an_item_through_the_service() {
        let (app, core, dir) = rig().await;
        core.set_list(BOT, 7, vec![an_item(1, "working"), an_item(2, "needs_owner")], vec![an_item(3, "done")]);
        want(&app, BOT);
        settled(&app).await;
        let closing = |n: &str, body: Value| close(State(app.clone()), Path((BOT.to_string(), n.to_string())), Json(body));
        let asked = core.ops().len();
        // what is refused before the workspace hears of it
        for (body, says) in [(json!({}), "status must be done or canceled"), (json!({ "status": "working" }), "status must be done or canceled"), (json!({ "status": ["done"] }), "status must be done or canceled"), (json!({ "status": "done", "note": 5 }), "note must be text"),
            (json!({ "status": "done", "note": "ñ".repeat(2001) }), "the reason is 2000 characters at most"), (json!({ "status": "done", "note": "ñ".repeat(1_000_000) }), "the reason is 2000 characters at most")] { assert_eq!(refused(closing("2", body).await), (400, says.to_string())); }
        for n in ["0", "two", "1234567890"] { assert_eq!(refused(closing(n, json!({ "status": "done" })).await).0, 404, "{n}"); }
        assert_eq!(core.ops().len(), asked);
        // the close: the note goes cleaned, the answer is the item as the workspace has it now
        let mut closed = an_item(2, "canceled");
        closed["closed_by"] = json!("owner");
        closed["close_note"] = json!("not needed");
        *core.close.lock().unwrap() = Some((200, json!({ "item": closed, "changed": true })));
        core.set_list(BOT, 8, vec![an_item(1, "working")], vec![closed.clone(), an_item(3, "done")]);
        let read_at = held_of(&app, BOT).at;
        core.delay_ms.store(500, Ordering::Relaxed);
        let mut rx = app.hub.frames();
        let Json(v) = closing("2", json!({ "status": "canceled", "note": "  not\u{200b} needed\0 \n" })).await.unwrap();
        assert_eq!(v, json!({ "item": closed, "changed": true, "epoch": null }));
        let sent = core.calls.lock().unwrap().iter().find(|(m, ..)| m == "POST").cloned().unwrap();
        assert_eq!((sent.1.as_str(), serde_json::from_str::<Value>(&sent.3).unwrap()), (format!("{BOT}/items/2/close").as_str(), json!({ "status": "canceled", "note": "not needed" })));
        // at once, before the list is read again: the copy has the item among the closed ones, and the apps are told
        let c = copy_of(&app, BOT).unwrap();
        assert_eq!((numbers(&c["items"]), numbers(&c["closed"]), c["closed"][0]["closed_by"].as_str(), c["v"].as_u64(), c["at"].as_i64()), (vec![1], vec![2, 3], Some("owner"), Some(7), read_at));
        assert_eq!(kinds(&mut rx), [format!("bot_items {BOT}")]);
        settled(&app).await;
        assert_eq!((held_of(&app, BOT).v, copy_of(&app, BOT).unwrap()["v"].as_u64(), core.ops().last().cloned(), kinds(&mut rx)), (Some(8), Some(7), Some(format!("GET {BOT}/items")), Vec::<String>::new()), "the read behind it finds what the copy has, and writes nothing");
        // closed that way already: the adapter says so, and nothing changes
        *core.close.lock().unwrap() = Some((200, json!({ "item": closed, "changed": false })));
        assert_eq!(closing("2", json!({ "status": "canceled" })).await.unwrap().0["changed"], false);
        // the epoch of the store the app read the item from goes on to the adapter; what is no epoch does not
        assert_eq!(closing("2", json!({ "status": "canceled", "epoch": "9f3c2b1a0d4e5f6a" })).await.unwrap().0["changed"], false);
        let sent = core.calls.lock().unwrap().iter().rev().find(|(m, ..)| m == "POST").cloned().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&sent.3).unwrap(), json!({ "status": "canceled", "epoch": "9f3c2b1a0d4e5f6a" }));
        let posts = core.ops().iter().filter(|o| o.starts_with("POST")).count();
        for bad in [json!("../x"), json!(7), json!("époque"), json!("a".repeat(65))] { assert_eq!(refused(closing("2", json!({ "status": "canceled", "epoch": bad })).await), (400, "epoch must be the epoch of the store: Latin letters and digits, up to 64 characters".to_string())); }
        assert_eq!(core.ops().iter().filter(|o| o.starts_with("POST")).count(), posts, "nothing reached the workspace");
        settled(&app).await;
        assert_eq!(kinds(&mut rx), Vec::<String>::new());
        // the adapter refuses: its status and its own words; what is no answer is a failure, and the copy stays
        let was = copy_of(&app, BOT).unwrap();
        *core.close.lock().unwrap() = Some((409, json!({ "error": "agentd: 409 — no. 2 is already closed in another way (cancelled) — nothing was changed: only the bot can open it again" })));
        let reads = core.reads_of(BOT).len();
        assert_eq!(refused(closing("2", json!({ "status": "done" })).await), (409, "no. 2 is already closed in another way (cancelled) — nothing was changed: only the bot can open it again".to_string()));
        settled(&app).await;
        assert!(core.reads_of(BOT).len() > reads, "the copy is read again at once after a refusal (D12)");
        *core.close.lock().unwrap() = Some((404, json!({ "error": "agentd: 404 — no. 9 not found with the bot: there is no such number, or it was closed long ago and taken off the list" })));
        assert_eq!(refused(closing("9", json!({ "status": "done" })).await).0, 404);
        for answer in [(200, json!({ "item": an_item(1, "done"), "changed": true })), (200, json!({ "changed": true })), (200, json!({ "item": { "n": 2, "status": "root" } })), (500, json!({ "error": "agentd: 500 — the bot's home: …" })), (502, json!({ "error": "agentd does not answer" }))] {
            *core.close.lock().unwrap() = Some(answer.clone());
            assert_eq!(refused(closing("2", json!({ "status": "done" })).await).0, 502, "{answer:?}");
        }
        settled(&app).await;
        let mut now = copy_of(&app, BOT).unwrap();
        now["at"] = was["at"].clone();
        assert_eq!(now, was);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A read of the list begun before the owner's close brings nothing back of what was before it: the item the owner
    /// closed does not come back open into the copy for a moment, and the apps are told once — the read behind the close
    /// brings what is now.
    #[tokio::test]
    async fn a_read_begun_before_the_owners_close_brings_nothing_back() {
        let (app, core, dir) = rig().await;
        core.set_list(BOT, 7, vec![an_item(1, "working"), an_item(2, "working")], vec![]);
        want(&app, BOT);
        settled(&app).await;
        // a read is under way, with the list as it was before the close
        core.delay_ms.store(300, Ordering::Relaxed);
        want(&app, BOT);
        for _ in 0..500 { if core.under_way.load(Ordering::SeqCst) == 1 { break } tokio::time::sleep(Duration::from_millis(5)).await; }
        assert_eq!(core.under_way.load(Ordering::SeqCst), 1);
        // the owner closes number 2 meanwhile
        let mut closed = an_item(2, "canceled");
        closed["closed_by"] = json!("owner");
        *core.close.lock().unwrap() = Some((200, json!({ "item": closed, "changed": true })));
        core.set_list(BOT, 8, vec![an_item(1, "working")], vec![closed.clone()]);
        let mut rx = app.hub.frames();
        let Json(v) = close(State(app.clone()), Path((BOT.to_string(), "2".to_string())), Json(json!({ "status": "canceled" }))).await.map_err(|ApiError(c, m)| format!("{c} {m}")).unwrap();
        assert_eq!(v["changed"], true);
        let c = copy_of(&app, BOT).unwrap();
        assert_eq!((numbers(&c["items"]), numbers(&c["closed"])), (vec![1], vec![2]));
        // the read under way ends with number 2 open: it keeps nothing, and the one behind it has what is now
        settled(&app).await;
        let c = copy_of(&app, BOT).unwrap();
        assert_eq!((numbers(&c["items"]), numbers(&c["closed"]), held_of(&app, BOT).v, core.reads_of(BOT).len()), (vec![1], vec![2], Some(8), 3));
        assert_eq!(kinds(&mut rx), [format!("bot_items {BOT}")], "no item came back open for a moment");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A deleted bot leaves no copy — a read of its items that ends after it is gone brings none back.
    #[tokio::test]
    async fn deleting_a_bot_takes_the_copy_of_its_items() {
        let (app, core, dir) = rig().await;
        core.set_list(BOT, 7, vec![an_item(1, "working")], vec![]);
        core.set_list(OTHER, 7, vec![an_item(1, "planned")], vec![]);
        want(&app, BOT);
        want(&app, OTHER);
        settled(&app).await;
        assert!(copy_of(&app, BOT).is_some() && copy_of(&app, OTHER).is_some());
        // a read of the bot's items is under way when the owner deletes it
        core.delay_ms.store(600, Ordering::Relaxed);
        want(&app, BOT);
        for _ in 0..500 { if core.under_way.load(Ordering::SeqCst) == 1 { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        assert_eq!(core.under_way.load(Ordering::SeqCst), 1);
        assert_eq!(bots::delete(State(app.clone()), Path(BOT.to_string())).await.map_err(|ApiError(c, m)| format!("{c} {m}")).unwrap(), StatusCode::NO_CONTENT);
        assert!(copy_of(&app, BOT).is_none());
        settled(&app).await;
        assert!(copy_of(&app, BOT).is_none() && app.store.get_kv(&key(BOT)).unwrap().is_none(), "the read that ended later kept nothing");
        assert_eq!(refused(list(State(app.clone()), Path(BOT.to_string())).await), (404, "bot not found".to_string()));
        // the other bot's copy is its own
        assert_eq!(numbers(&copy_of(&app, OTHER).unwrap()["items"]), [1]);
        // … and nothing reads a bot that is gone
        let reads = core.reads_of(BOT).len();
        want(&app, BOT);
        frame(&app, WS, Some(99));
        settled(&app).await;
        assert_eq!((core.reads_of(BOT).len(), copy_of(&app, BOT)), (reads, None));
        assert!(!app.bots.items.reads.lock().unwrap().contains_key(BOT), "nothing is kept of a bot that is gone");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An open item at the model's limits in four-byte characters, as a workspace may give it: thirty of them are close
    /// to the megabyte of a copy.
    fn fat(n: u64) -> Value {
        let mut i = an_item(n, "working");
        i["about"] = json!("😀".repeat(2000));
        i["done_means"] = json!("😀".repeat(500));
        i["links"] = json!((0..12).map(|k| json!({ "kind": "file", "ref": format!("{k}{}", "😀".repeat(299)), "title": "😀".repeat(120) })).collect::<Vec<_>>());
        i
    }

    /// A read that finds the items as they were writes nothing: the kv keeps the copy as it was last written, while when
    /// it was read and under which count are kept in memory — the list answers with them — and go to the kv with the copy
    /// no more often than once in `KEEP_EVERY_MS`; after a restart of the service they are the kv's.
    #[tokio::test]
    async fn a_copy_that_says_what_it_said_is_not_written_again() {
        let (app, core, dir) = rig().await;
        *app.bots.items.gap.lock().unwrap() = Some(Duration::from_millis(20));
        core.set_list(BOT, 1, (1..=30).map(fat).collect(), vec![]);
        want(&app, BOT);
        settled(&app).await;
        let first = app.store.get_kv(&key(BOT)).unwrap().unwrap();
        assert!(first.to_string().len() > 900_000 && first["v"] == 1, "{}", first.to_string().len());
        let mut rx = app.hub.frames();
        // ten reads of a list that says what it said, each under a count of its own
        for v in 2..12u64 {
            core.set_list(BOT, v, (1..=30).map(fat).collect(), vec![]);
            tokio::time::sleep(Duration::from_millis(5)).await;
            want(&app, BOT);
            settled(&app).await;
        }
        assert_eq!((core.reads_of(BOT).len(), app.store.get_kv(&key(BOT)).unwrap().unwrap()), (11, first.clone()), "the kv as it was written first, its at and v too");
        let (h, l) = (held_of(&app, BOT), listed(&app, BOT).await);
        assert!(h.v == Some(11) && h.at > first["at"].as_i64() && l["at"].as_i64() == h.at && l["items"].as_array().unwrap().len() == 30, "the list says when it was read last: {:?} {:?}", h.at, l["at"]);
        assert_eq!(kinds(&mut rx), Vec::<String>::new());
        // what it says changes: written at once, and the apps hear of it
        core.set_list(BOT, 12, (1..=29).map(fat).collect(), vec![]);
        want(&app, BOT);
        settled(&app).await;
        let second = app.store.get_kv(&key(BOT)).unwrap().unwrap();
        assert_eq!((second["v"].as_u64(), second["items"].as_array().unwrap().len(), kinds(&mut rx)), (Some(12), 29, vec![format!("bot_items {BOT}")]));
        // when the kv's is older than KEEP_EVERY_MS, a read that brings nothing new writes the copy with its own at and v
        core.set_list(BOT, 13, (1..=29).map(fat).collect(), vec![]);
        app.bots.items.reads.lock().unwrap().get_mut(BOT).unwrap().held.as_mut().unwrap().written -= KEEP_EVERY_MS;
        want(&app, BOT);
        settled(&app).await;
        let third = app.store.get_kv(&key(BOT)).unwrap().unwrap();
        assert!(third["v"] == 13 && third["at"].as_i64() > second["at"].as_i64() && third["items"] == second["items"], "{}", third["v"]);
        assert_eq!(kinds(&mut rx), Vec::<String>::new(), "nothing it says changed");
        core.set_list(BOT, 14, (1..=29).map(fat).collect(), vec![]);
        want(&app, BOT);
        settled(&app).await;
        assert_eq!(app.store.get_kv(&key(BOT)).unwrap().unwrap()["v"], 13);
        // the service starts again: what it kept in memory is gone, and the list says what the kv has
        let kept = held_of(&app, BOT);
        app.bots.items.reads.lock().unwrap().clear();
        let l = listed(&app, BOT).await;
        assert!(l["at"].as_i64() == third["at"].as_i64() && l["at"].as_i64() < kept.at && held_of(&app, BOT).v == Some(13), "{} {:?}", l["at"], kept.at);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A frame is looked at against what the service keeps in memory of the copies, not against the kv: a frame comes up
    /// to ten times a second, and copies near a megabyte are not read and parsed for it. After a restart of the service
    /// the kv is read once for each bot.
    #[tokio::test]
    async fn a_frame_is_looked_at_against_the_copies_in_memory() {
        let (app, core, dir) = rig().await;
        core.set_list(BOT, 5, (1..=30).map(fat).collect(), vec![]);
        core.set_list(OTHER, 5, vec![an_item(1, "working")], vec![]);
        let mut last = None;
        crate::hub::take_in(&app, WS, &frame_of(Some(5)), &mut last);
        settled(&app).await;
        let (copy, reads) = (app.store.get_kv(&key(BOT)).unwrap().unwrap(), core.reads.lock().unwrap().len());
        assert_eq!(reads, 2);
        // the copies leave the kv behind the service's back: a frame of the count they were read under (after one of
        // another) asks for nothing — it did not look there
        for k in [&key(BOT), &key(OTHER)] { app.store.del_kv(k).unwrap(); }
        app.bots.items.seen.lock().unwrap().insert(WS.to_string(), Some(4));
        frame(&app, WS, Some(5));
        settled(&app).await;
        assert_eq!(core.reads.lock().unwrap().len(), reads);
        // a new count is a new count
        core.set_list(BOT, 6, (1..=30).map(fat).collect(), vec![]);
        core.set_list(OTHER, 6, vec![an_item(1, "working")], vec![]);
        frame(&app, WS, Some(6));
        settled(&app).await;
        assert_eq!(core.reads.lock().unwrap().len(), reads + 2);
        // the service starts again with the copies in the kv: the first frame takes them from there, and asks for nothing
        // when they are of its count
        app.store.put_kv(&key(BOT), &copy).unwrap();
        app.store.put_kv(&key(OTHER), &json!({ "at": 1, "v": 5, "supported": true, "items": [], "closed": [], "next_wake_at": null })).unwrap();
        app.bots.items.reads.lock().unwrap().clear();
        app.bots.items.seen.lock().unwrap().clear();
        frame(&app, WS, Some(5));
        settled(&app).await;
        assert_eq!(core.reads.lock().unwrap().len(), reads + 2);
        assert!(held_of(&app, BOT).there && held_of(&app, OTHER).v == Some(5));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A read that fails leaves the items of the copy as they were and says so: the copy and the list carry the words of
    /// the adapter (or of the core), one line without the characters that hide or turn it; the apps hear of it when the
    /// words are new, not at every failure; a read that goes takes them off. A copy never read that fails is an empty one
    /// with the words. A workspace stopped while it was read is not said to have failed.
    #[tokio::test]
    async fn a_read_that_fails_is_said_and_the_items_stay() {
        let (app, core, dir) = rig().await;
        *app.bots.items.gap.lock().unwrap() = Some(Duration::from_millis(10));
        core.set_list(BOT, 7, vec![an_item(1, "working")], vec![]);
        want(&app, BOT);
        settled(&app).await;
        let read = listed(&app, BOT).await;
        assert_eq!(read["failed"], Value::Null);
        let mut rx = app.hub.frames();
        // the bot's store does not read: the adapter says so with a 500, as agentd does, three times over
        let words = "the bot's home: items/items.json does not read (key must be a string at line 1 column 3): it is left as it is, and the items are unavailable until the owner has repaired the file or moved it aside";
        *core.list_fails.lock().unwrap() = Some((500, json!({ "error": format!("agentd: 500 — {words}") })));
        for _ in 0..3 { want(&app, BOT); settled(&app).await; }
        let l = listed(&app, BOT).await;
        assert_eq!((l["items"].clone(), l["at"].clone(), l["supported"].clone(), l["failed"].as_str()), (read["items"].clone(), read["at"].clone(), json!(true), Some(words)));
        assert_eq!((copy_of(&app, BOT).unwrap()["failed"].as_str(), kinds(&mut rx)), (Some(words), vec![format!("bot_items {BOT}")]));
        // the words are the workspace's: a line of them, not megabytes, without what hides or turns it
        *core.list_fails.lock().unwrap() = Some((409, json!({ "error": format!("agentd: 409 — taken\u{202e}\nthe second line {}", "é".repeat(1_000_000)) })));
        want(&app, BOT);
        settled(&app).await;
        let said = listed(&app, BOT).await["failed"].as_str().unwrap().to_string();
        assert!(said.starts_with("taken the second line ééé") && said.chars().count() <= 300 && !said.contains('\n') && !said.contains('\u{202E}'), "{}", said.chars().take(80).collect::<String>());
        // the read goes again: the words are taken off, and the items are the new ones
        *core.list_fails.lock().unwrap() = None;
        core.set_list(BOT, 8, vec![an_item(1, "working"), an_item(2, "planned")], vec![]);
        want(&app, BOT);
        settled(&app).await;
        let l = listed(&app, BOT).await;
        assert_eq!((l["failed"].clone(), numbers(&l["items"]), kinds(&mut rx)), (Value::Null, vec![1, 2], vec![format!("bot_items {BOT}"), format!("bot_items {BOT}")]));
        // a copy never read: an empty one with the words
        *core.list_fails.lock().unwrap() = Some((409, json!({ "error": "the workspace is running, but its agentd does not answer — wait a minute" })));
        want(&app, OTHER);
        settled(&app).await;
        assert_eq!(listed(&app, OTHER).await, json!({ "supported": true, "running": true, "at": null, "epoch": null, "items": [], "closed": [], "next_wake_at": null, "failed": "the workspace is running, but its agentd does not answer — wait a minute" }));
        assert_eq!(kinds(&mut rx), [format!("bot_items {OTHER}")]);
        // the workspace stops while the bot's items are read, and the read fails: that is no failure to tell
        core.delay_ms.store(300, Ordering::Relaxed);
        want(&app, BOT);
        for _ in 0..500 { if core.under_way.load(Ordering::SeqCst) == 1 { break } tokio::time::sleep(Duration::from_millis(5)).await; }
        app.hub.set_projects(vec![json!({ "name": WS, "status": "stopped", "sessions": [], "ptys": [] })]);
        settled(&app).await;
        assert_eq!((listed(&app, BOT).await["failed"].clone(), kinds(&mut rx)), (Value::Null, Vec::<String>::new()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The store's epoch comes to the copy, the list, one item and the close as the adapter gives it — a word of letters
    /// and digits, or none. A close whose epoch is not the copy's — the store was born anew since the copy was read, and
    /// its numbers are others' — puts nothing into the copy: the read behind it brings the new store's items.
    #[tokio::test]
    async fn the_epoch_of_the_store_comes_to_the_copy() {
        let (app, core, dir) = rig().await;
        let (e1, e2) = ("0123456789abcdef", "fedcba9876543210");
        core.lists.lock().unwrap().insert(BOT.to_string(), json!({ "v": 1, "epoch": e1, "items": [an_item(1, "working"), an_item(2, "working")], "closed": [] }).to_string());
        want(&app, BOT);
        settled(&app).await;
        assert_eq!((copy_of(&app, BOT).unwrap()["epoch"].clone(), listed(&app, BOT).await["epoch"].clone()), (json!(e1), json!(e1)));
        *core.one.lock().unwrap() = Some((200, json!({ "epoch": e1, "item": an_item(1, "working"), "events": [] })));
        let Json(v) = one(State(app.clone()), Path((BOT.to_string(), "1".to_string())), Query(HashMap::new())).await.map_err(|ApiError(c, m)| format!("{c} {m}")).unwrap();
        assert_eq!(v["epoch"], e1);
        // what is no epoch
        for bad in [json!("../x"), json!("a".repeat(65)), json!(5), json!("ab cd"), json!("hérisson"), json!(""), json!({ "e": 1 })] {
            assert_eq!(admit(&json!({ "v": 1, "epoch": bad, "items": [] }), 1)["epoch"], Value::Null, "{bad}");
        }
        // the store is born anew — the owner moved it aside —, and its number 2 is another item: closed under the new epoch,
        // it is not put in place of the old store's number 2
        let mut other = an_item(2, "done");
        other["title"] = json!("Another item 2");
        other["closed_by"] = json!("owner");
        *core.close.lock().unwrap() = Some((200, json!({ "epoch": e2, "item": other, "changed": true })));
        core.lists.lock().unwrap().insert(BOT.to_string(), json!({ "v": 2, "epoch": e2, "items": [], "closed": [other] }).to_string());
        core.delay_ms.store(200, Ordering::Relaxed);
        let Json(v) = close(State(app.clone()), Path((BOT.to_string(), "2".to_string())), Json(json!({ "status": "done" }))).await.map_err(|ApiError(c, m)| format!("{c} {m}")).unwrap();
        assert_eq!((v["epoch"].as_str(), v["item"]["title"].as_str()), (Some(e2), Some("Another item 2")));
        let c = copy_of(&app, BOT).unwrap();
        assert_eq!((c["epoch"].as_str(), numbers(&c["items"]), numbers(&c["closed"])), (Some(e1), vec![1, 2], vec![]), "the old store's copy as it was");
        settled(&app).await;
        let c = copy_of(&app, BOT).unwrap();
        assert_eq!((c["epoch"].as_str(), numbers(&c["items"]), c["closed"][0]["title"].as_str()), (Some(e2), vec![], Some("Another item 2")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The adapter's health is asked before a read only when the workspace's frames do not say it keeps items — none came
    /// since the workspace started, or they are an adapter's of before — or the copy says it keeps none; and it is read
    /// within its own bound: a health of megabytes is not taken in.
    #[tokio::test]
    async fn the_health_is_asked_only_when_the_frames_do_not_say_and_never_whole() {
        let (app, core, dir) = rig().await;
        *app.bots.items.gap.lock().unwrap() = Some(Duration::from_millis(10));
        core.set_list(BOT, 1, vec![an_item(1, "working")], vec![]);
        core.set_list(OTHER, 1, vec![], vec![]);
        let healths = || core.healths.load(Ordering::SeqCst);
        // no frame yet since the workspace started: the health is asked
        want(&app, BOT);
        settled(&app).await;
        assert_eq!((healths(), core.reads_of(BOT).len()), (1, 1));
        // the frames carry the count: an adapter that counts its items' writes keeps them — five reads, no health
        let mut last = None;
        crate::hub::take_in(&app, WS, &frame_of(Some(2)), &mut last);
        settled(&app).await;
        for _ in 0..5 { want(&app, BOT); settled(&app).await; }
        assert_eq!((healths(), core.reads_of(BOT).len(), core.reads_of(OTHER).len()), (1, 7, 1));
        // a frame of an adapter of before: the health is asked, and says no items
        *core.level.lock().unwrap() = None;
        crate::hub::take_in(&app, WS, &frame_of(None), &mut last);
        settled(&app).await;
        assert_eq!((healths(), held_of(&app, BOT).supported, core.reads_of(BOT).len()), (3, false, 7));
        // the adapter is updated, and its frames carry the count again: a copy that says no items has the health asked
        *core.level.lock().unwrap() = Some(1);
        crate::hub::take_in(&app, WS, &frame_of(Some(3)), &mut last);
        settled(&app).await;
        assert_eq!((healths(), held_of(&app, BOT).supported, core.reads_of(BOT).len()), (5, true, 8));
        want(&app, BOT);
        settled(&app).await;
        assert_eq!((healths(), core.reads_of(BOT).len()), (5, 9));
        // the workspace starts anew and its health is of megabytes: it is not taken in, and the read goes no further
        on_running(&app, &[]);
        core.health_pad.store(12 * 1024 * 1024, Ordering::SeqCst);
        on_running(&app, &[WS.to_string()]);
        settled(&app).await;
        assert_eq!((healths(), core.reads_of(BOT).len(), held_of(&app, BOT).supported), (7, 9, true));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A count that moves while what the copies say does not — a workspace that bumps it for nothing — has each bot read
    /// less and less often: a read the count asked for that brought nothing new doubles the bot's pause, up to the most.
    /// A change found in a copy of the workspace sets the pauses of its bots back (the count is the workspace's: another
    /// bot's write moves it too); a read after the workspace's start or the owner's close is not held back by a pause, and
    /// one the pause holds back already is woken for it.
    #[tokio::test]
    async fn a_count_that_moves_for_nothing_is_read_less_and_less_often() {
        let (app, core, dir) = rig().await;
        let (gap, most) = (Duration::from_millis(30), Duration::from_millis(480));
        *app.bots.items.gap.lock().unwrap() = Some(gap);
        *app.bots.items.pause_max.lock().unwrap() = Some(most);
        let pause = |id: &str| app.bots.items.reads.lock().unwrap().get(id).and_then(|r| r.pause);
        let set_pause = |id: &str, p: Duration| app.bots.items.reads.lock().unwrap().get_mut(id).unwrap().pause = Some(p);
        core.set_list(BOT, 1, vec![an_item(1, "working")], vec![]);
        core.set_list(OTHER, 1, vec![], vec![]);
        let mut last = None;
        crate::hub::take_in(&app, WS, &frame_of(Some(1)), &mut last);
        settled(&app).await;
        // a frame every 10 ms for a second and a half, each with a count of its own and nothing new behind it: not a read
        // in every gap (about fifty), but ever further apart
        let had = core.reads_of(BOT).len();
        for v in 2..152u64 {
            core.set_list(BOT, v, vec![an_item(1, "working")], vec![]);
            core.set_list(OTHER, v, vec![], vec![]);
            crate::hub::take_in(&app, WS, &frame_of(Some(v)), &mut last);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        settled(&app).await;
        let mine = core.reads_of(BOT)[had..].to_vec();
        let gaps: Vec<Duration> = mine.windows(2).map(|w| w[1] - w[0]).collect();
        assert!((4..=16).contains(&mine.len()) && *gaps.last().unwrap() >= most - Duration::from_millis(20), "{} reads, {gaps:?}", mine.len());
        assert_eq!((pause(BOT), pause(OTHER), held_of(&app, BOT).v), (Some(most), Some(most), Some(151)), "the last count is read all the same");
        // something changes — in the other bot's items: the pauses of both are set back (this one's may be doubled once
        // again by its own read of the same count, which found nothing new)
        core.set_list(OTHER, 200, vec![an_item(7, "working")], vec![]);
        core.set_list(BOT, 200, vec![an_item(1, "working")], vec![]);
        crate::hub::take_in(&app, WS, &frame_of(Some(200)), &mut last);
        settled(&app).await;
        assert!(pause(OTHER).is_none() && pause(BOT).unwrap_or_default() <= 2 * gap, "{:?} {:?}", pause(OTHER), pause(BOT));
        // a read with no count to go by (the look every five minutes) that brings nothing new doubles nothing
        let before = pause(BOT);
        want(&app, BOT);
        settled(&app).await;
        assert_eq!(pause(BOT), before);
        // the pause at its longest holds a read back — and the workspace's start wakes it: read now, and the pause is gone
        let t0 = *core.reads_of(BOT).last().unwrap();
        set_pause(BOT, most);
        want(&app, BOT);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(*core.reads_of(BOT).last().unwrap(), t0, "held back by the pause");
        on_running(&app, &[]);
        on_running(&app, &[WS.to_string()]);
        settled(&app).await;
        let t1 = *core.reads_of(BOT).last().unwrap();
        assert!(t1 - t0 < Duration::from_millis(300) && pause(BOT).is_none(), "{:?}", t1 - t0);
        // … and so does the owner's close: the read behind it is not held back by the pause
        set_pause(BOT, most);
        *core.close.lock().unwrap() = Some((200, json!({ "item": an_item(1, "done"), "changed": true })));
        core.set_list(BOT, 201, vec![], vec![an_item(1, "done")]);
        let Json(closed) = close(State(app.clone()), Path((BOT.to_string(), "1".to_string())), Json(json!({ "status": "done" }))).await.map_err(|ApiError(c, m)| format!("{c} {m}")).unwrap();
        assert_eq!(closed["changed"], true);
        settled(&app).await;
        let t2 = *core.reads_of(BOT).last().unwrap();
        assert!(t2 > t1 && t2 - t1 < Duration::from_millis(300) && held_of(&app, BOT).v == Some(201), "{:?}", t2 - t1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot's gap counts from when its workspace is asked, not from when its read began to wait for the lane of another
    /// bot's read: the adapter hears of one bot no more often than the gap, whatever held its reads back.
    #[tokio::test]
    async fn a_bots_gap_counts_from_when_its_workspace_is_asked() {
        let (app, core, dir) = rig().await;
        core.set_list(BOT, 1, vec![an_item(1, "working")], vec![]);
        core.set_list(OTHER, 1, vec![], vec![]);
        // the frames carry the count: no health is asked, a read is a list alone
        let mut last = None;
        crate::hub::take_in(&app, WS, &frame_of(Some(1)), &mut last);
        settled(&app).await;
        core.delay_ms.store(100, Ordering::Relaxed);
        let had = core.reads_of(BOT).len();
        // the other bot's read holds the lane when this one's begins; this one is asked for once more meanwhile
        want(&app, OTHER);
        for _ in 0..500 { if core.under_way.load(Ordering::SeqCst) == 1 { break } tokio::time::sleep(Duration::from_millis(2)).await; }
        want(&app, BOT);
        tokio::time::sleep(Duration::from_millis(20)).await;
        want(&app, BOT);
        settled(&app).await;
        let mine = core.reads_of(BOT)[had..].to_vec();
        assert!(mine.len() == 2 && mine[1] - mine[0] >= GAP - Duration::from_millis(5), "{} reads, {:?}", mine.len(), mine.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A workspace that has just started has its bots' items read, once; every five minutes the look reads the bots of
    /// the workspaces that run — and none of one that does not.
    #[tokio::test]
    async fn a_workspace_that_starts_and_the_look_every_five_minutes() {
        let (app, core, dir) = rig().await;
        for b in [BOT, OTHER, IDLE] { core.set_list(b, 1, vec![], vec![]); }
        let reads = |core: &Core| (core.reads_of(BOT).len(), core.reads_of(OTHER).len(), core.reads_of(IDLE).len());
        // the hub's first look after the service's start: every running workspace is new to it
        on_running(&app, &[WS.to_string()]);
        settled(&app).await;
        assert_eq!(reads(&core), (1, 1, 0));
        // it goes on running: nothing; it stops and starts again: once more
        on_running(&app, &[WS.to_string()]);
        settled(&app).await;
        assert_eq!(reads(&core), (1, 1, 0));
        on_running(&app, &[]);
        on_running(&app, &[WS.to_string()]);
        settled(&app).await;
        assert_eq!(reads(&core), (2, 2, 0));
        // a workspace that stopped is forgotten: the count of its first frame after the next start is news, whatever it is
        frame(&app, WS, Some(1));
        settled(&app).await;
        assert_eq!(reads(&core), (2, 2, 0), "the copies are of that count already");
        on_running(&app, &[]);
        assert!(app.bots.items.seen.lock().unwrap().is_empty());
        // the look: the bots of the workspaces that run, whatever the frames said
        look(&app);
        settled(&app).await;
        assert_eq!(reads(&core), (3, 3, 0));
        // a read that fails leaves the items of the copy as they were and says why, and the next look tries again
        let mut was = copy_of(&app, BOT).unwrap();
        was["at"] = json!(held_of(&app, BOT).at);
        core.lists.lock().unwrap().remove(BOT);
        look(&app);
        settled(&app).await;
        was["failed"] = json!(format!("bot {BOT} not found in this workspace"));
        assert_eq!((reads(&core).0, copy_of(&app, BOT).unwrap()), (4, was));
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- the question to the owner ----

    /// An item that waits for the owner, with its question as agentd gives it.
    fn asking(n: u64, ask: u64, at: u64) -> Value {
        let mut i = an_item(n, "needs_owner");
        i["ask"] = json!({ "id": ask, "at": at, "question": format!("Question {n}?"), "options": [{ "label": "yes", "detail": "go on" }, { "label": "no" }], "recommended": 0 });
        i
    }

    /// The question on an item comes into the copy checked: only on an item that waits for the owner; with an id, a
    /// question of one line within its limit, at most six options whose labels differ — an option is never left out or
    /// moved, since the owner's choice goes to the adapter by its place: a list with one that is no option is no question
    /// at all —, the one advised one of them, the context within its limit.
    #[test]
    fn a_question_comes_into_the_copy_checked() {
        let ask = json!({ "id": 7, "at": 1_796_000_000_000u64, "question": "Which region?", "options": [{ "label": "EU", "detail": "lower latency" }, { "label": "US" }], "recommended": 0, "context": "The EU users are 70%." });
        let with = |status: &str, a: Value| { let mut i = an_item(1, status); i["ask"] = a; item(&i).unwrap()["ask"].clone() };
        assert_eq!(with("needs_owner", ask.clone()), ask, "what agentd gives comes in as it is");
        for status in ["working", "planned", "waiting", "done"] { assert_eq!(with(status, ask.clone()), Value::Null, "{status}: only an item that waits for the owner asks"); }
        let changed = |f: &dyn Fn(&mut Value)| { let mut a = ask.clone(); f(&mut a); with("needs_owner", a) };
        for bad in [changed(&|a| { a.as_object_mut().unwrap().remove("id"); }), changed(&|a| a["id"] = json!("7")), changed(&|a| a["id"] = json!(0)), changed(&|a| a["question"] = json!(" \u{200B} ")), changed(&|a| a["question"] = json!(5)),
            changed(&|a| a["options"] = json!((0..7).map(|k| json!({ "label": format!("o{k}") })).collect::<Vec<_>>())), changed(&|a| a["options"][1]["label"] = json!("")), changed(&|a| a["options"][1] = json!("US")),
            changed(&|a| a["options"][1]["label"] = json!(" eu\u{200B} ")), with("needs_owner", json!("Which region?"))] {
            assert_eq!(bad, Value::Null);
        }
        // the texts cut and cleaned, markup as plain characters; the one advised past the options left out; nothing else
        let got = changed(&|a| { a["question"] = json!(format!("Which\u{202E} region?\n{}", "q".repeat(1000))); a["options"][0]["label"] = json!("E".repeat(200)); a["options"][0]["detail"] = json!(format!("<b>{}</b>", "d".repeat(500)));
            a["recommended"] = json!(2); a["context"] = json!(format!("c\u{0}{}", "c".repeat(5000))); a["evil"] = json!(1); a["at"] = json!(u64::MAX); });
        assert_eq!((got["question"].as_str().unwrap().chars().count(), got["question"].as_str().unwrap().starts_with("Which region? qq"), got["options"][0]["label"].as_str().unwrap().len(), got["options"][0]["detail"].as_str().unwrap().starts_with("<b>ddd"), got["options"][0]["detail"].as_str().unwrap().chars().count(), got.get("recommended"), got["context"].as_str().unwrap().len(), got.get("evil"), got["at"].as_u64()),
            (300, true, 80, true, 200, None, 1000, None, Some(0)));
        assert_eq!(changed(&|a| a["options"] = json!([])), json!({ "id": 7, "at": 1_796_000_000_000u64, "question": "Which region?", "options": [], "context": "The EU users are 70%." }), "no options: the owner answers in words");
    }

    /// The wait on an item comes into the copy checked: on an item that waits — for an event, or for the owner with a
    /// question open on it —, with an id, its times, the plain ids of its workers, what it waits for in a line, the word of
    /// what holds its wake; anything else is no wait. `next_wake_at` comes in as a time, or not at all.
    #[test]
    fn a_wait_comes_into_the_copy_checked() {
        let wait = json!({ "id": 9, "since": 1_796_000_000_000u64, "until": 1_796_001_200_000u64, "workers": ["10000000-0000-4000-8000-000000000001"], "note": "the CI run", "held": "day_budget" });
        let with = |status: &str, w: Value| { let mut i = an_item(1, status); i["wait"] = w; item(&i).unwrap()["wait"].clone() };
        assert_eq!(with("waiting", wait.clone()), wait, "what agentd gives comes in as it is");
        assert_eq!(with("needs_owner", wait.clone()), wait, "a question and a wait on one item");
        for status in ["working", "planned", "done", "canceled"] { assert_eq!(with(status, wait.clone()), Value::Null, "{status}: only an item that waits has a wait"); }
        let changed = |f: &dyn Fn(&mut Value)| { let mut w = wait.clone(); f(&mut w); with("waiting", w) };
        for bad in [changed(&|w| { w.as_object_mut().unwrap().remove("id"); }), changed(&|w| w["id"] = json!(0)), changed(&|w| w["until"] = json!("soon")), changed(&|w| w["until"] = json!(u64::MAX)), changed(&|w| w["since"] = json!(-1)),
            changed(&|w| w["workers"] = json!(["../../x"])), changed(&|w| w["workers"] = json!("mine")), changed(&|w| w["workers"] = json!((0..17).map(|k| format!("w{k}")).collect::<Vec<_>>())), with("waiting", json!("soon"))] {
            assert_eq!(bad, Value::Null);
        }
        // its text cut and cleaned; a word of what holds it that is no word, and anything else, left out
        let got = changed(&|w| { w["note"] = json!(format!("the\u{202E} CI\n{}", "n".repeat(500))); w["held"] = json!("Day Budget!"); w["evil"] = json!(1); });
        assert_eq!((got["note"].as_str().unwrap().chars().count(), got["note"].as_str().unwrap().starts_with("the CI nnn"), got.get("held"), got.get("evil")), (200, true, None, None));
        let copy = |v: Value| admit(&json!({ "v": 1, "items": [], "closed": [], "next_wake_at": v }), 1)["next_wake_at"].clone();
        assert_eq!((copy(json!(1_796_001_200_000u64)), copy(json!("soon")), copy(json!(u64::MAX)), copy(json!(-1))), (json!(1_796_001_200_000u64), Value::Null, Value::Null, Value::Null));
        // when the held wake goes: a time; that its wake waits in the queue: `true` — anything else is left out
        let more = json!({ "id": 9, "since": 1_796_000_000_000u64, "until": 1_796_001_200_000u64, "workers": [], "held": "day_budget", "retry_at": 1_796_040_000_000u64, "queued": true });
        assert_eq!(with("waiting", more.clone()), more, "what agentd gives comes in as it is");
        let odd = changed(&|w| { w["retry_at"] = json!("midnight"); w["queued"] = json!("yes"); });
        assert_eq!((odd.get("retry_at"), odd.get("queued"), odd["id"].as_u64()), (None, None, Some(9)), "the wait stays, the odd fields go");
        assert_eq!((changed(&|w| w["retry_at"] = json!(u64::MAX)).get("retry_at"), changed(&|w| w["queued"] = json!(false)).get("queued")), (None, None));
    }

    /// The conversations a wait names come into the copy as at most four plain ids; anything else is left out, and the wait
    /// stays.
    #[test]
    fn the_conversations_of_a_wait_come_into_the_copy_checked() {
        let wait = json!({ "id": 9, "since": 1_796_000_000_000u64, "until": 1_796_001_200_000u64, "workers": [], "conversations": ["e1000000-0000-4000-8000-0000000000e1"] });
        let with = |w: Value| { let mut i = an_item(1, "waiting"); i["wait"] = w; item(&i).unwrap()["wait"].clone() };
        assert_eq!(with(wait.clone()), wait, "what agentd gives comes in as it is");
        for bad in [json!(["../x"]), json!("e1000000"), json!([]), json!([1]), json!((0..5).map(|k| format!("e{k}000000-0000-4000-8000-0000000000e1")).collect::<Vec<_>>())] {
            let mut w = wait.clone(); w["conversations"] = bad.clone();
            let got = with(w);
            assert_eq!((got["id"].as_u64(), got.get("conversations")), (Some(9), None), "{bad}");
        }
    }

    /// "Inbox" has the bots' open questions — of a stopped workspace's bot too —, each with its bot, workspace, item and
    /// conversation, keyed by the store's epoch, the longest waiting first; from what the service keeps in memory as the
    /// copies change: the copies are not read for a count of "Inbox". A question answered leaves it, a bot deleted takes its
    /// own.
    #[tokio::test]
    async fn the_questions_are_in_the_inbox_from_memory() {
        let (app, core, dir) = rig().await;
        // the copy of a stopped workspace's bot, as a service of before kept it
        app.store.put_kv(&key(IDLE), &json!({ "at": 1, "v": 1, "epoch": "e3", "supported": true, "items": [asking(1, 3, 1_796_000_000_300)], "closed": [], "next_wake_at": null, "failed": null })).unwrap();
        core.lists.lock().unwrap().insert(BOT.into(), json!({ "v": 1, "epoch": "e1", "items": [an_item(1, "working"), asking(2, 5, 1_796_000_000_200)], "closed": [] }).to_string());
        core.lists.lock().unwrap().insert(OTHER.into(), json!({ "v": 1, "epoch": "e2", "items": [asking(4, 9, 1_796_000_000_100)], "closed": [] }).to_string());
        let mut rx = app.hub.frames();
        want(&app, BOT);
        want(&app, OTHER);
        settled(&app).await;
        // a question that came into a copy has "Inbox" counted again: the apps get it there without another change
        let inbox = tokio::time::timeout(Duration::from_secs(5), async { loop { if let Ok(v) = rx.recv().await { if v["kind"] == "inbox" && v["asks"].as_array().map(|a| a.len() == 3).unwrap_or(false) { return v } } } }).await.expect("no frame of \"Inbox\" with the questions");
        assert_eq!(inbox["asks"][0]["key"], format!("ask:{OTHER}:e2:4:9"));
        let projects = vec![json!({ "name": WS, "status": "running", "sessions": [] }), json!({ "name": "idle-ws", "status": "stopped", "sessions": [] })];
        let asks = asks_of(&app, &projects);
        assert_eq!(asks.iter().map(|a| a["key"].as_str().unwrap().to_string()).collect::<Vec<_>>(), [format!("ask:{OTHER}:e2:4:9"), format!("ask:{BOT}:e1:2:5"), format!("ask:{IDLE}:e3:1:3")]);
        assert_eq!(asks[1], json!({ "key": format!("ask:{BOT}:e1:2:5"), "bot": BOT, "name": "Pilot", "avatar": "face:pilot:blue", "project": WS, "n": 2, "title": "Item 2", "chat": CHAT, "ask": asking(2, 5, 1_796_000_000_200)["ask"], "running": true, "epoch": "e1" }));
        assert_eq!((asks[0]["name"].as_str(), asks[2]["name"].as_str(), asks[2]["project"].as_str(), asks[2]["running"].as_bool()), (Some("Owl"), Some("Mole"), Some("idle-ws"), Some(false)));
        // "Inbox" has them, read from memory: the copies may go from the kv behind the service's back
        for id in [BOT, OTHER, IDLE] { app.store.del_kv(&key(id)).unwrap(); }
        let inbox = crate::api::inbox_from(&app, &projects, &json!({})).await;
        assert_eq!(inbox["asks"].as_array().unwrap().len(), 3);
        // answered: the adapter's list has it no more
        core.lists.lock().unwrap().insert(BOT.into(), json!({ "v": 2, "epoch": "e1", "items": [an_item(1, "working"), an_item(2, "working")], "closed": [] }).to_string());
        want(&app, BOT);
        settled(&app).await;
        assert_eq!(asks_of(&app, &projects).iter().map(|a| a["bot"].as_str().unwrap().to_string()).collect::<Vec<_>>(), [OTHER, IDLE]);
        // the store born anew: the same number and question id are another question, under another key
        core.lists.lock().unwrap().insert(OTHER.into(), json!({ "v": 2, "epoch": "e9", "items": [asking(4, 9, 1_796_000_000_100)], "closed": [] }).to_string());
        want(&app, OTHER);
        settled(&app).await;
        assert_eq!((asks_of(&app, &projects)[0]["key"].clone(), asks_of(&app, &projects)[0]["epoch"].clone()), (json!(format!("ask:{OTHER}:e9:4:9")), json!("e9")));
        // a store with no epoch yet: the key says 0, and the question has no epoch
        core.lists.lock().unwrap().insert(OTHER.into(), json!({ "v": 3, "items": [asking(4, 9, 1_796_000_000_100)], "closed": [] }).to_string());
        want(&app, OTHER);
        settled(&app).await;
        assert_eq!((asks_of(&app, &projects)[0]["key"].clone(), asks_of(&app, &projects)[0].get("epoch").cloned()), (json!(format!("ask:{OTHER}:0:4:9")), None));
        // a bot deleted takes its questions
        forget(&app, OTHER);
        assert_eq!(asks_of(&app, &projects).iter().map(|a| a["bot"].as_str().unwrap().to_string()).collect::<Vec<_>>(), [IDLE]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot of a stopped workspace is deleted with a question open: its question leaves what the service keeps, and "Inbox"
    /// is counted again — the apps get a frame without it, and the hub holds none of it.
    #[tokio::test]
    async fn a_deleted_bots_question_leaves_the_inbox_frame() {
        let (app, _core, dir) = rig().await;
        app.store.put_kv(&key(IDLE), &json!({ "at": 1, "v": 1, "epoch": "e3", "supported": true, "items": [asking(1, 3, 1_796_000_000_300)], "closed": [], "next_wake_at": null, "failed": null })).unwrap();
        let mut rx = app.hub.frames();
        crate::hub::refresh_derived(app.clone());
        let asks = |v: &Value| v["asks"].as_array().map(Vec::len);
        tokio::time::timeout(Duration::from_secs(5), async { loop { if let Ok(v) = rx.recv().await { if v["kind"] == "inbox" && asks(&v) == Some(1) { return } } } }).await.expect("the question in a frame of Inbox");
        let _ = crate::bots::delete(State(app.clone()), Path(IDLE.to_string())).await;
        let next = tokio::time::timeout(Duration::from_secs(5), async { loop { if let Ok(v) = rx.recv().await { if v["kind"] == "inbox" { return v } } } }).await.expect("a frame of Inbox after the delete");
        assert_eq!((asks(&next), app.hub.derived().0["asks"].as_array().map(Vec::len)), (Some(0), Some(0)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The title of an item's conversation comes into the copy as one line within a title's limit, cleaned — or not at all
    /// : the app names the conversation by it while the workspace is stopped.
    #[test]
    fn the_title_of_an_items_conversation_comes_into_the_copy_checked() {
        let titled = |t: Value| { let mut i = an_item(1, "working"); i["chat_title"] = t; item(&i).unwrap().get("chat_title").cloned() };
        assert_eq!(titled(json!("Pilot · 2")), Some(json!("Pilot · 2")));
        assert_eq!(titled(json!("  Pilot\u{202E}\n\t· 2 ")), Some(json!("Pilot · 2")));
        assert_eq!(titled(json!("ø".repeat(500))).and_then(|t| t.as_str().map(|t| t.chars().count())), Some(TITLE_MAX));
        for none in [json!(""), json!(" \u{200B} "), json!(7), json!({ "t": "x" }), Value::Null] { assert_eq!(titled(none.clone()), None, "{none}"); }
        assert!(item(&an_item(1, "working")).unwrap().get("chat_title").is_none(), "an adapter of before gives none");
        let c = admit(&json!({ "v": 1, "items": [{ "chat_title": "Pilot", "n": 1, "title": "t", "status": "working", "chat": CHAT }], "closed": [] }), 1);
        assert_eq!(c["items"][0]["chat_title"], "Pilot");
    }

    /// The owner answers through the service: the shape is checked here; the workspace must run, its adapter take answers
    /// and no spending limit stop its turns; the answer goes cleaned, the copy takes the item from the adapter's answer at
    /// once and the list is read behind it. A refusal of the adapter comes in its own words; a request cut short leaves the
    /// copy as it was — never ahead of the adapter —, and the list is read to say what the adapter has.
    #[tokio::test]
    async fn the_owner_answers_through_the_service() {
        let (app, core, dir) = rig().await;
        *core.level.lock().unwrap() = Some(2);
        core.set_list(BOT, 7, vec![an_item(1, "working"), asking(2, 5, 1_796_000_000_000)], vec![]);
        want(&app, BOT);
        settled(&app).await;
        let answering = |n: &str, body: Value| answer(State(app.clone()), Path((BOT.to_string(), n.to_string())), Json(body));
        let asked = core.ops().len();
        let rid = "request_id must be the id of a request: Latin letters, digits, - _ . :, up to 120 characters";
        for (body, says) in [(json!({ "option": 0, "request_id": "r" }), "ask must be the number of a question"), (json!({ "ask": "5", "option": 0, "request_id": "r" }), "ask must be the number of a question"), (json!({ "ask": 5, "option": 0 }), rid), (json!({ "ask": 5, "option": 0, "request_id": "../x" }), rid), (json!({ "ask": 5, "option": 0, "request_id": "a b" }), rid),
            (json!({ "ask": 5, "option": 6, "request_id": "r" }), "option must be the number of an option, 0 to 5"), (json!({ "ask": 5, "option": "1", "request_id": "r" }), "option must be the number of an option, 0 to 5"), (json!({ "ask": 5, "option": 0, "text": "yes", "request_id": "r" }), "the answer is the number of an option (option) or your own words (text), not both"),
            (json!({ "ask": 5, "request_id": "r" }), "an answer is needed: the number of an option (option) or your own words (text)"), (json!({ "ask": 5, "text": " \u{200B} ", "request_id": "r" }), "an answer is needed: the number of an option (option) or your own words (text)"), (json!({ "ask": 5, "text": "ñ".repeat(2001), "request_id": "r" }), "the answer is 2000 characters at most"),
            (json!({ "ask": 5, "text": "ñ".repeat(1_000_000), "request_id": "r" }), "the answer is 2000 characters at most"), (json!({ "ask": 5, "text": 7, "request_id": "r" }), "text must be text")] {
            assert_eq!(refused(answering("2", body.clone()).await), (400, says.to_string()), "{body}");
        }
        for n in ["0", "two", "1234567890"] { assert_eq!(refused(answering(n, json!({ "ask": 5, "option": 0, "request_id": "r" })).await).0, 404, "{n}"); }
        assert_eq!(refused(answer(State(app.clone()), Path(("ffffffffffff".to_string(), "2".to_string())), Json(json!({ "ask": 5, "option": 0, "request_id": "r" }))).await).0, 404);
        assert_eq!(core.ops().len(), asked, "nothing reached the workspace");
        // the answer: in words, cleaned; the copy has the item as the adapter answered, at once, before the list is read again
        let mut now = an_item(2, "working");
        now["version"] = json!(9);
        *core.answer.lock().unwrap() = Some((200, json!({ "item": now, "changed": true, "epoch": null })));
        core.delay_ms.store(400, Ordering::Relaxed);
        let mut rx = app.hub.frames();
        let Json(mut v) = answering("2", json!({ "ask": 5, "text": "  Frankfurt\u{200B}, please\u{0}  ", "request_id": "app:7f3a" })).await.unwrap();
        // (it went through the host's inbox — its record says so beside the answer of before)
        let inbox = v.as_object_mut().unwrap().remove("inbox").unwrap();
        assert_eq!((inbox["state"].as_str(), inbox["kind"].as_str(), inbox["text"].as_str()), (Some("delivered"), Some("answer"), Some("Frankfurt, please")));
        assert_eq!(v, json!({ "item": now, "changed": true, "epoch": null }));
        // an answer the item has no living conversation for: the app is told it waits for one — by that word alone
        for (said, told) in [(json!("chat"), Some("chat")), (json!("slot"), None), (json!({ "x": 1 }), None)] {
            *core.answer.lock().unwrap() = Some((200, json!({ "item": now, "changed": false, "epoch": null, "waits_for": said })));
            let Json(v) = answering("2", json!({ "ask": 5, "text": "Frankfurt, please", "request_id": "app:7f3a" })).await.unwrap();
            assert_eq!(v.get("waits_for").and_then(|w| w.as_str()), told, "{v}");
        }
        let sent = core.calls.lock().unwrap().iter().rev().find(|(m, ..)| m == "POST").cloned().unwrap();
        assert_eq!((sent.1.as_str(), serde_json::from_str::<Value>(&sent.3).unwrap()), (format!("{BOT}/items/2/answer").as_str(), json!({ "ask": 5, "request_id": "app:7f3a", "text": "Frankfurt, please" })));
        let c = copy_of(&app, BOT).unwrap();
        assert_eq!((numbers(&c["items"]), c["items"][1]["status"].as_str(), c["items"][1]["ask"].clone(), c["items"][1]["version"].as_u64()), (vec![1, 2], Some("working"), Value::Null, Some(9)));
        assert!(kinds(&mut rx).contains(&format!("bot_items {BOT}")));
        core.delay_ms.store(0, Ordering::Relaxed);
        settled(&app).await;
        // by an option: what goes
        core.set_list(BOT, 8, vec![an_item(1, "working"), asking(2, 6, 1_796_000_000_000)], vec![]);
        want(&app, BOT);
        settled(&app).await;
        let _ = answering("2", json!({ "ask": 6, "option": 1, "request_id": "app:2" })).await.unwrap();
        let sent = core.calls.lock().unwrap().iter().rev().find(|(m, ..)| m == "POST").cloned().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&sent.3).unwrap(), json!({ "ask": 6, "request_id": "app:2", "option": 1 }));
        // … with the epoch of the store the question was read from; what is no epoch never reaches the workspace
        let _ = answering("2", json!({ "ask": 6, "option": 1, "request_id": "app:2", "epoch": "9f3c2b1a0d4e5f6a" })).await.unwrap();
        let sent = core.calls.lock().unwrap().iter().rev().find(|(m, ..)| m == "POST").cloned().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&sent.3).unwrap(), json!({ "ask": 6, "request_id": "app:2", "option": 1, "epoch": "9f3c2b1a0d4e5f6a" }));
        assert_eq!(refused(answering("2", json!({ "ask": 6, "option": 1, "request_id": "app:2", "epoch": "../x" })).await).0, 400);
        // the adapter refuses: in its own words, the status kept, and the list is read to bring the item as it is
        settled(&app).await;
        core.set_list(BOT, 9, vec![an_item(1, "working"), asking(2, 7, 1_796_000_000_000)], vec![]);
        *core.answer.lock().unwrap() = Some((409, json!({ "error": "agentd: 409 — no. 2 has another question now — nothing was changed" })));
        let reads = core.reads_of(BOT).len();
        assert_eq!(refused(answering("2", json!({ "ask": 6, "option": 0, "request_id": "app:3" })).await), (409, "no. 2 has another question now — nothing was changed".to_string()));
        settled(&app).await;
        assert!(core.reads_of(BOT).len() > reads && copy_of(&app, BOT).unwrap()["items"][1]["ask"]["id"] == 7, "read again: the new question is there");
        // a request cut short on its way: the copy is not ahead of the adapter — the question stays until a read says otherwise;
        // the answer is recorded and goes again under its request_id (503 in words while the workspace runs, the item as the
        // copy has it, and the record; the app of before shows the words with "Retry")
        *core.answer.lock().unwrap() = Some((500, json!({ "error": "agentd does not answer: the connection was cut" })));
        let crate::botinbox::Said(code, v) = answering("2", json!({ "ask": 7, "option": 0, "request_id": "app:4" })).await.unwrap_err();
        settled(&app).await;
        assert_eq!((code.as_u16(), v["error"].as_str(), v["inbox"]["state"].as_str(), v["inbox"]["why"].as_str(), v["item"]["ask"]["id"].as_u64()), (503, Some(crate::botinbox::RECORDED.now()), Some("waiting"), Some("retry"), Some(7)));
        assert_eq!((copy_of(&app, BOT).unwrap()["items"][1]["ask"]["id"].as_u64(), copy_of(&app, BOT).unwrap()["items"][1]["status"].as_str()), (Some(7), Some("needs_owner")));
        // (its record is taken out of the inbox: one answer to a question waits there at a time)
        app.store.inbox_exec("UPDATE bot_inbox SET state = 'removed' WHERE state IN ('waiting', 'delivering')", &[]).unwrap();
        // an answer that is not that item is none, and the copy does not take it: recorded, it goes again
        *core.answer.lock().unwrap() = Some((200, json!({ "item": an_item(1, "working"), "changed": true })));
        let crate::botinbox::Said(code, v) = answering("2", json!({ "ask": 7, "option": 0, "request_id": "app:5" })).await.unwrap_err();
        assert_eq!((code.as_u16(), v["inbox"]["state"].as_str(), v["inbox"]["error"].as_str()), (503, Some("waiting"), Some("the workspace answered in an unexpected form")));
        assert_eq!(copy_of(&app, BOT).unwrap()["items"][1]["ask"]["id"].as_u64(), Some(7));
        app.store.inbox_exec("UPDATE bot_inbox SET state = 'removed' WHERE state IN ('waiting', 'delivering')", &[]).unwrap();
        // a spending limit that stops the workspace's turns: 402, in the words of the tasks; one of another workspace does not
        *core.budgets.lock().unwrap() = Some(json!([{ "scope": "other-ws", "per_day": 1.0, "action": "stop", "spent": 2.0, "pct": 200.0, "blocked": true }]));
        *core.answer.lock().unwrap() = Some((200, json!({ "item": an_item(2, "working"), "changed": true })));
        assert!(answering("2", json!({ "ask": 7, "option": 0, "request_id": "app:6" })).await.is_ok());
        let calls = core.ops().len();
        for (scope, who, reason) in [(WS, WS, "workspace"), ("total", "in total", "total")] {
            *core.budgets.lock().unwrap() = Some(json!([{ "scope": scope, "per_day": 10.0, "action": "stop", "spent": 12.5, "pct": 125.0, "blocked": true }]));
            assert_eq!(refused(answering("2", json!({ "ask": 7, "option": 0, "request_id": "app:7" })).await), (402, format!("the daily spending limit ({who}) is used up: $12.50 of $10.00 in 24 h")));
            // … by its word too, and which limit
            let crate::botinbox::Said(_, v) = answering("2", json!({ "ask": 7, "option": 0, "request_id": "app:7" })).await.unwrap_err();
            assert_eq!((v["code"].as_str(), v["reason"].as_str()), (Some("spending_stop"), Some(reason)), "{v}");
        }
        assert_eq!(core.ops().iter().filter(|o| o.starts_with("POST")).count(), core.ops()[..calls].iter().filter(|o| o.starts_with("POST")).count(), "nothing was answered past the limit");
        *core.budgets.lock().unwrap() = None;
        // an adapter that keeps items and takes no answers yet, a core of before, a stopped workspace
        *core.level.lock().unwrap() = Some(1);
        assert_eq!(refused(answering("2", json!({ "ask": 7, "option": 0, "request_id": "app:8" })).await), (409, "the agent of the workspace orbit-api cannot do this yet — update the workspace and try again".to_string()));
        *core.level.lock().unwrap() = Some(2);
        core.old_core.store(true, Ordering::Relaxed);
        assert_eq!(refused(answering("2", json!({ "ask": 7, "option": 0, "request_id": "app:9" })).await), (409, NO_CORE.to_string()));
        core.old_core.store(false, Ordering::Relaxed);
        // a stopped workspace: no 409 any more — the answer is recorded and waits for it
        core.stopped.store(true, Ordering::Relaxed);
        app.hub.set_projects(vec![json!({ "name": WS, "status": "stopped", "sessions": [], "ptys": [] })]);
        let Json(v) = answering("2", json!({ "ask": 7, "option": 0, "request_id": "app:10" })).await.unwrap();
        assert_eq!((v["waits_for"].as_str(), v["inbox"]["state"].as_str(), v["inbox"]["why"].as_str()), (Some("chat"), Some("waiting"), Some("stopped")));
        let _ = STOPPED;
        let _ = std::fs::remove_dir_all(dir);
    }
    /// The list says what the workspace's adapter keeps of the items (`bot_items` of its health — the form tells by it that
    /// the budget of a conversation does not work there yet): as the adapter's list says it, a small number; from an
    /// adapter that does not say it, as its health said when the read asked it; anything else — nothing.
    #[tokio::test]
    async fn the_list_says_what_the_workspaces_adapter_keeps() {
        let (app, core, dir) = rig().await;
        let list_with = |v: u64, adapter: Value| { core.lists.lock().unwrap().insert(BOT.to_string(), json!({ "v": v, "items": [], "closed": [], "next_wake_at": null, "adapter": adapter }).to_string()); };
        let mut last = None;
        list_with(7, json!(3));
        crate::hub::take_in(&app, WS, &frame_of(Some(7)), &mut last);
        settled(&app).await;
        assert_eq!(listed(&app, BOT).await["adapter"], json!(3));
        list_with(8, json!("3; drop table"));
        crate::hub::take_in(&app, WS, &frame_of(Some(8)), &mut last);
        settled(&app).await;
        assert!(listed(&app, BOT).await.get("adapter").is_none(), "not a number: not said");
        // an adapter of before: its list says nothing, its frames carry no count — the health the read asks says it
        *core.level.lock().unwrap() = Some(2);
        core.set_list(BOT, 9, vec![], vec![]);
        crate::hub::take_in(&app, WS, &frame_of(None), &mut last);
        settled(&app).await;
        assert_eq!(listed(&app, BOT).await["adapter"], json!(2));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A line with no limit worth the name — `usize::MAX` — is taken as any other: cleaned, one line, nothing cut and no overflow (item
    /// 15).
    #[test]
    fn a_line_with_the_greatest_limit() {
        assert_eq!(line(" Report\u{200b} on  \nthe release\t", usize::MAX), "Report on the release");
        assert_eq!(line(&"ü".repeat(100), usize::MAX).chars().count(), 100);
        assert_eq!(line(&"ü".repeat(100), 10).chars().count(), 10);
    }

}
