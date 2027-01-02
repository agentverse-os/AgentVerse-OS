//! Push notifications of the installed app: VAPID keys and device subscriptions in the service kv, sending through the browser push service
//! (aes128gcm encryption and VAPID signing — the web-push crate, HTTP — our reqwest), events — by transitions between hub snapshots: a new
//! pending permission request (with the "Allow/Deny" actions), end of a turn, an error, an exhausted spending limit, a bot that stands at the
//! usage limit of its account after its continuations (`stood`); and a record of the host's inbox "not delivered" (`undelivered`, by its own
//! transition, not by a snapshot), and a trouble of the server (`server`, told by troubles.rs). The private key and subscription keys are not
//! given to the browser; only the title and a short line go into the push — request and answer bodies stay with us. A project's pushes are
//! budgeted (`Budgets`): a burst, then one a slot, the rest as a summary; requests for a decision on slots of their own.
use crate::store::Store;
use crate::{ApiError, App};
use anyhow::{anyhow, Result};
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use web_push::{ContentEncoding, SubscriptionInfo, Urgency, VapidSignatureBuilder, WebPushMessageBuilder};

const KV_VAPID: &str = "push.vapid";
const KV_SUBS: &str = "push.subs";
const KV_PREFS: &str = "push.prefs";
const B64URL: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;
/// How many consecutive failures we tolerate before removing the subscription
/// (404/410 remove it at once)
const MAX_FAILS: u32 = 8;
/// Message lifetime in the push service: a permission request waits for the
/// owner for hours
const TTL_SECS: u32 = 6 * 3600;
/// … and a trouble of the server (`server`) for days: a phone that was off over a night, or a weekend, hears of it all the same
const SERVER_TTL_SECS: u32 = 3 * 86400;
/// The pushes a project's snapshots bring: this many at once, then one every PUSH_SLOT; what does not fit goes as one
/// summary of the project when its next slot opens (`Budgets`). Requests for a decision have slots of their own, by the
/// same numbers
const PUSH_BURST: u32 = 5;
const PUSH_SLOT: Duration = Duration::from_secs(30);

#[derive(Clone, Serialize, Deserialize)]
pub struct Vapid { pub public: String, pub private: String }

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Sub {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    #[serde(default)] pub ua: String,
    #[serde(default)] pub created_at: u64,
    #[serde(default)] pub last_ok: u64,
    #[serde(default)] pub fails: u32,
    /// its worker knows how to close a notification whose thing is over (notesover.rs)
    #[serde(default)] pub closes: bool,
}

/// Which events to send (all by default)
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Prefs {
    #[serde(default = "yes")] pub permission: bool,
    #[serde(default = "yes")] pub done: bool,
    #[serde(default = "yes")] pub error: bool,
    #[serde(default = "yes")] pub limit: bool,
    /// Workspace memory (a process ended, a workspace standing at its limit) and commands running for hours
    #[serde(default = "yes")] pub memory: bool,
    /// A bot calls its owner (`notify_owner`, botrequests.rs): prefs of before have none — on
    #[serde(default = "yes")] pub bot_notify: bool,
    /// The troubles of the server: no snapshot or copy, a pool that fills up, an update that did not go, a list that does not read
    /// (troubles.rs)
    #[serde(default = "yes")] pub server: bool,
}
fn yes() -> bool { true }
impl Default for Prefs { fn default() -> Self { Self { permission: true, done: true, error: true, limit: true, memory: true, bot_notify: true, server: true } } }

/// Memory of transitions between hub snapshots: what we have already seen, to
/// send only the new
#[derive(Default)]
pub struct PushState {
    seen: Mutex<Option<Seen>>,
    limits_blocked: Mutex<Option<HashSet<String>>>,
    /// Keys of the memory and long-command cards of the previous "Inbox" (watch.rs)
    watch_seen: Mutex<Option<HashSet<String>>>,
    /// Keys of the bots' questions of the previous "Inbox" (botitems.rs `asks_of`)
    asks_seen: Mutex<Option<HashSet<String>>>,
    /// What went to the devices, as it went (tests: the words of a push, which the push service gets sealed)
    #[cfg(test)]
    pub(crate) sent: Mutex<Vec<Value>>,
    /// … to each of them, with what was added for it (notesover.rs `text`)
    #[cfg(test)]
    pub(crate) texts: Mutex<Vec<(String, Value)>>,
    /// The words of the rooms that are not in `sent` yet (tests: they are sent by a task of their own)
    #[cfg(test)]
    pub(crate) under_way: std::sync::atomic::AtomicUsize,
    /// The ends of the chains of continuations after the limit the owner has been told of (`stood`), `project:conversation` →
    /// when first seen (ms); kept in the store too (`KV_STOOD`), read from it once: None — not read yet
    stood_seen: Mutex<Option<HashMap<String, i64>>>,
    /// What each known project may still send now, and what it did not (`Budgets`)
    budgets: Mutex<Budgets>,
    /// The troubles of the server: what is known of them, and the telling under way (troubles.rs)
    pub(crate) troubles: crate::troubles::State,
    /// What stands on the devices and is over (notesover.rs)
    pub(crate) notes: crate::notesover::Notes,
}
/// What the snapshot before showed: the requests for a decision, the status of each conversation, and the record's count of its turns
/// that did not end quietly (`loud_ends`, agentd) — an adapter of before gives none —; `answers` — of those, the ones that gave an answer, or failed
/// (`answers` of the record): a turn the owner stopped is not among them
#[derive(Default, Clone)]
struct Seen { requests: HashSet<String>, status: HashMap<String, String>, loud: HashMap<String, u64>, answers: HashMap<String, u64>, going: HashSet<String>, /// the chats in a turn, or with work left beside it, when they were last seen with a process
    work: HashSet<String> }

/// The pushes of a project are its workspace's doing: one that flips its conversations between "working" and "idle" as
/// fast as its snapshots are taken in would bury the owner's phone, and every push is a request to a push service. So
/// each project the service knows has a budget: PUSH_BURST at once, then one every PUSH_SLOT. What does not fit is
/// counted, not sent, and goes as one summary of the project when its next slot opens; the count then starts again.
/// Requests for a decision are a lane of their own in it, by the same numbers: a flood of finished turns takes none of
/// their slots and they never wait behind it, and a flood of made-up requests is held all the same. A summary tells what
/// both lanes of the project folded; one that tells of a request leads with it and wakes the device (`urgency`). One
/// small record per known project, gone with the project; one project's flood takes nothing from the others.
#[derive(Default)]
pub(crate) struct Budgets { per: HashMap<String, Budget> }
/// The two lanes of a project's budget
struct Budget { asked: Slots, rest: Slots }
/// The lane a payload takes: a request for a decision, or anything else
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lane { Asked, Rest }
impl Lane { fn of(p: &Value) -> Self { if asks(p) { Lane::Asked } else { Lane::Rest } } }
/// Whether a payload asks the owner for a decision: a conversation's request, and a bot's question (botitems.rs) — it goes by
/// the same switch, and takes the same lane, slots and hurry
fn asks(p: &Value) -> bool { matches!(p.get("kind").and_then(|k| k.as_str()), Some("permission" | "ask" | "room_ask")) }
/// One lane's slots
struct Slots {
    /// Slots free now
    free: u32,
    /// Since when the next slot accrues (kept at "now" while all are free)
    since: Instant,
    /// What did not fit since the last summary
    folded: Folded,
    /// When the summary of `folded` is due, once a task waits for it
    armed: Option<Instant>,
}
/// What a summary tells: how many of each
#[derive(Default, Clone, Copy, Debug, PartialEq)]
struct Folded { asked: usize, done: usize, failed: usize, other: usize }
impl Folded {
    fn total(&self) -> usize { self.asked + self.done + self.failed + self.other }
    fn add(&mut self, kind: &str) { match kind { "permission" | "ask" | "room_ask" => self.asked += 1, "done" | "room" => self.done += 1, "error" => self.failed += 1, _ => self.other += 1 } }
    fn and(self, o: Self) -> Self { Self { asked: self.asked + o.asked, done: self.done + o.done, failed: self.failed + o.failed, other: self.other + o.other } }
}
impl Budget {
    fn new(now: Instant) -> Self { Self { asked: Slots::new(now), rest: Slots::new(now) } }
    fn lane(&mut self, l: Lane) -> &mut Slots { match l { Lane::Asked => &mut self.asked, Lane::Rest => &mut self.rest } }
}
impl Slots {
    fn new(now: Instant) -> Self { Self { free: PUSH_BURST, since: now, folded: Folded::default(), armed: None } }
    /// The slots that opened by `now`
    fn refill(&mut self, now: Instant) {
        if self.free >= PUSH_BURST { self.since = now; return }
        let opened = (now.saturating_duration_since(self.since).as_millis() / PUSH_SLOT.as_millis()).min(PUSH_BURST as u128) as u32;
        if opened == 0 { return }
        if self.free + opened >= PUSH_BURST { self.free = PUSH_BURST; self.since = now; } else { self.free += opened; self.since += PUSH_SLOT * opened; }
    }
}
/// Which payload of a lane takes its free slot first: an error and the like before a finished turn
fn rank(p: &Value) -> u8 { match p.get("kind").and_then(|k| k.as_str()) { Some("permission" | "ask" | "room_ask") => 0, Some("done" | "room") => 2, _ => 1 } }
impl Budgets {
    /// The payloads of one snapshot: those that go now, in the order they came, and the summaries a task has to send
    /// later — (project, lane, when). A payload of no project (a spending limit) is no project's to count; one naming a
    /// project the service does not know is not sent — it would need a record of its own. Projects gone from the list
    /// are forgotten first.
    fn admit(&mut self, known: &HashSet<&str>, payloads: Vec<Value>, now: Instant) -> (Vec<Value>, Vec<(String, Lane, Instant)>) {
        self.per.retain(|p, _| known.contains(p.as_str()));
        let mut order: Vec<usize> = (0..payloads.len()).collect();
        order.sort_by_key(|&i| rank(&payloads[i]));
        let mut go = vec![false; payloads.len()];
        let mut later = vec![];
        for i in order {
            let p = &payloads[i];
            let Some(project) = p.get("project") else { go[i] = true; continue };
            let Some(project) = project.as_str().filter(|x| known.contains(x)) else { continue };
            let lane = Lane::of(p);
            let s = self.per.entry(project.to_string()).or_insert_with(|| Budget::new(now)).lane(lane);
            s.refill(now);
            // with something folded already, the slot that opens is the summary's: what comes meanwhile joins it
            if s.folded.total() == 0 && s.free > 0 { s.free -= 1; go[i] = true; continue }
            s.folded.add(p.get("kind").and_then(|k| k.as_str()).unwrap_or(""));
            if s.armed.is_none() { let at = s.since + PUSH_SLOT; s.armed = Some(at); later.push((project.to_string(), lane, at)); }
        }
        (payloads.into_iter().zip(go).filter_map(|(p, g)| g.then_some(p)).collect(), later)
    }
    /// The summary of `project` armed on `lane` for `at`, the lane's slot open by `now`: it takes that slot and tells what
    /// both lanes folded, and their counts start again
    fn flush(&mut self, project: &str, lane: Lane, at: Instant, now: Instant) -> Option<Value> {
        let b = self.per.get_mut(project)?;
        let s = b.lane(lane);
        if s.armed != Some(at) { return None }
        s.armed = None;
        s.refill(now);
        // not open after all: the next payload folded arms it again; told already by the other lane's summary: nothing
        if s.free == 0 || s.folded.total() == 0 { return None }
        s.free -= 1;
        // the other lane's count goes along: one push where two would go, on this lane's slot
        let f = std::mem::take(&mut b.asked.folded).and(std::mem::take(&mut b.rest.folded));
        Some(summary(project, &f))
    }
}
/// The push of what did not fit: "ws: 195 more events", and how many of what. One that folds requests for a decision
/// leads with them — "ws: waiting for a decision — 15" — goes with high urgency (`urgency`, by `asked`) and has a tag
/// of its own: a later summary of finished turns does not take its place on the device.
fn summary(project: &str, f: &Folded) -> Value {
    let rest: Vec<String> = [(t!("answers"), f.done), (t!("errors"), f.failed), (t!("other"), f.other)].iter().filter(|(_, k)| *k > 0).map(|(w, k)| format!("{w}: {k}")).collect();
    let body = if rest.is_empty() { t!("the details are in Inbox").to_string() } else { t!("{} — the details are in Inbox", rest.join(" · ")) };
    let (title, tag) = if f.asked > 0 { (t!("{project}: waiting for a decision — {}", f.asked), format!("asked-{project}")) } else {
        let n = f.total();
        let word = crate::i18n::form(n as u64, t!("event|events"));
        (t!("{project}: {n} more {word}"), format!("more-{project}"))
    };
    let mut v = json!({ "kind": "folded", "title": title, "body": body, "asked": f.asked, "project": project, "tag": tag, "renotify": true, "url": "/agents/?section=inbox" });
    if f.other > 0 { v["other"] = json!(f.other); }
    v
}
/// The push of a bot's new question of "Inbox" (`asks[]`, botitems.rs `asks_of`): what it says, whose it is, and where it
/// opens — the item's card in its conversation, `/agents/?open=<ws>/<chat>&item=<n>&epoch=<epoch>` (the app opens the card
/// when the epoch is the one of its copy, the conversation otherwise; no epoch while the store has none).
fn ask_payload(a: &Value, title: String, body: String) -> Value {
    let word = |k: &str| a.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let (project, chat, n) = (word("project"), word("chat"), a.get("n").and_then(|n| n.as_u64()).unwrap_or(0));
    let epoch = a.get("epoch").and_then(|e| e.as_str()).filter(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_alphanumeric())).map(|e| format!("&epoch={e}")).unwrap_or_default();
    json!({ "kind": "ask", "title": title, "body": body, "project": project, "id": chat, "tag": format!("ask-{}-{n}", word("bot")), "url": format!("/agents/?open={project}/{chat}&item={n}{epoch}") })
}

/// How many continuations a chain after the limit has before it ends (agentd botlimit.rs `CHAIN_MAX`), for the owner's words.
const CHAIN_MAX: u64 = 5;

/// kv: the ends of the chains told (`stood`), `project:conversation` → when first seen (ms) — so that a restart of the service
/// neither tells one again nor misses one that came while it was down.
const KV_STOOD: &str = "push.stood";
/// At most so many ends are kept, none older than `STOOD_KEEP_MS` from when it was first seen: past either the oldest go.
const STOOD_MAX: usize = 512;
const STOOD_KEEP_MS: i64 = 30 * 86_400_000;

/// The ends told as the store keeps them; None — never kept (a service of before ran here: its ends were told by it).
fn stood_kept(store: &Store) -> Option<HashMap<String, i64>> {
    let v = store.get_kv(KV_STOOD).ok().flatten()?;
    Some(v.as_object().map(|o| o.iter().filter_map(|(k, at)| Some((k.clone(), at.as_i64()?))).collect()).unwrap_or_default())
}

/// A bot's conversation or worker at the end of its chain of continuations after the usage limit of its account (agentd
/// botlimit.rs `stand`: it went on by itself `CHAIN_MAX` times, and the limit still holds; its record says `waits_for: "limit"`
/// and no `limit_until`), as the owner is told of it — once a chain: which bot, which conversation, what to do. `prev`
/// — the ends told before (`project:conversation` → when first seen, ms), `now` — this moment. Returned: the ends to remember
/// now — the ones of this snapshot, and the ones told before whose record is not in it while their workspace is known (it
/// stopped), or whose record another hold of the bot's covers now (its pause, the wait for its settings, the core's spending
/// stop, the line for a slot of the bot an owner's word past the end waits in: the end is under it) — so neither tells it again;
/// a record that says anything else ends it (the owner's word, another account), and a new end is told again —, within
/// `STOOD_MAX` and `STOOD_KEEP_MS`; and the pushes of the ends not told before, of the bots the service knows in that workspace.
fn stood(projects: &[Value], bots: &[crate::bots::Bot], prev: &HashMap<String, i64>, at: i64) -> (HashMap<String, i64>, Vec<Value>) {
    let (mut now, mut seen, mut out) = (HashMap::new(), HashSet::new(), Vec::new());
    for p in projects {
        let project = p.get("name").and_then(|n| n.as_str()).unwrap_or("");
        for s in p.get("sessions").and_then(|s| s.as_array()).map(|a| a.as_slice()).unwrap_or(&[]) {
            let id = s.get("id").and_then(|i| i.as_str()).unwrap_or("");
            let key = format!("{project}:{id}");
            seen.insert(key.clone());
            let (Some(bot), Some(kind)) = (s.pointer("/bot/id").and_then(|b| b.as_str()), s.pointer("/bot/kind").and_then(|k| k.as_str()).filter(|k| matches!(*k, "chat" | "worker"))) else { continue };
            let (waits, until) = (s.get("waits_for").and_then(|w| w.as_str()), s.get("limit_until").is_some());
            if until || waits != Some("limit") {
                if let Some(t) = prev.get(&key).filter(|_| !until && matches!(waits, Some("pause" | "settings" | "host_limit" | "slot"))) { now.insert(key, *t); }
                continue
            }
            if let Some(t) = prev.get(&key) { now.insert(key, *t); continue }
            now.insert(key.clone(), at);
            let Some(b) = bots.iter().find(|b| b.id == bot && b.workspace == project) else { continue };
            let worker = kind == "worker";
            let named = [s.pointer("/bot/task").filter(|_| worker), s.get("label"), s.get("title")].into_iter().flatten().filter_map(|t| t.as_str()).map(|t| crate::botitems::line(t, 80)).find(|t| !t.is_empty()).unwrap_or_else(|| t!("chat").into());
            let body = if worker { t!("The worker “{named}” stands still: it went on by itself {CHAIN_MAX} times, and the limit did not let go — write to it or change the bot's sign-in") } else { t!("The bot has stopped in the chat “{named}”: it went on by itself {CHAIN_MAX} times, and the limit did not let go — write to it or change the sign-in in the bot's form") };
            out.push(json!({ "kind": "stood", "title": t!("{}: the sign-in's limit still holds", crate::botitems::line(&b.name, 40)), "body": body, "project": project, "id": id, "tag": format!("stood-{id}"), "renotify": true, "url": place(s, project, id) }));
        }
    }
    // told before, and not in this snapshot: its workspace stopped — not told again when it runs, while it is known
    let known: HashSet<&str> = projects.iter().filter_map(|p| p.get("name").and_then(|n| n.as_str())).collect();
    for (k, t) in prev { if !seen.contains(k) && k.split_once(':').is_some_and(|(p, _)| known.contains(p)) { now.insert(k.clone(), *t); } }
    // within their bounds: the oldest go
    now.retain(|_, t| at.saturating_sub(*t) < STOOD_KEEP_MS);
    if now.len() > STOOD_MAX {
        let mut by_age: Vec<(i64, String)> = now.iter().map(|(k, t)| (*t, k.clone())).collect();
        by_age.sort();
        for (_, k) in by_age.into_iter().take(now.len() - STOOD_MAX) { now.remove(&k); }
    }
    (now, out)
}

/// A record of the host's inbox has become "not delivered" (botinbox.rs `save`: from an open state to `failed` — once a record): the owner is told which bot, which
/// conversation and why (the record's words, bounded), and where it opens — a push by the switch of the errors (the owner's message did not go), through the
/// budgets of its project, and a line to the notification channels bound to everything, as a day limit spent and the end of a chain are. Nothing of what the
/// message said goes into it. A bot the service does not know: nothing. A word said in a messenger: it is told there, in a line of its topic (msgrun.rs `mend`).
pub(crate) fn undelivered(app: &std::sync::Arc<App>, e: &crate::botinbox::Entry) {
    // (… nor is an answer he has given there to a question of the bot's told of twice)
    if crate::msgrun::waits_for(app, e.n) { return }
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
    let Ok(b) = crate::bots::one(app, &e.bot) else { return };
    let (title, body) = undelivered_words(app, &b, e);
    let url = if e.chat.is_empty() { "/agents/?section=inbox".to_string() } else { format!("/agents/?open={}/{}", e.workspace, e.chat) };
    let payload = json!({ "kind": "undelivered", "title": title, "body": body, "project": e.workspace, "id": e.chat, "tag": format!("inbox-{}", e.n), "renotify": true, "url": url });
    // (where the bot writes first it stands in his topic)
    let told = crate::msgfirst::undelivered(app, &b, e.n, &e.chat, &body);
    let app = app.clone();
    rt.spawn(async move {
        crate::channels::system_event_but(&app, &title, &body, &told).await;
        if !prefs(&app.store).error { return }
        // (the budgets of the projects the hub knows: a payload of a project it does not know is not sent)
        let projects = app.hub.snapshot().get("projects").and_then(|p| p.as_array()).cloned().unwrap_or_default();
        let go = within_budget(&app, &projects, vec![payload]);
        deliver(&app, go).await;
    });
}

/// A bot calls its owner (botrequests.rs `notify`): a push by the owner's switch `bot_notify` — its title says it is the bot's
/// word, not the platform's; its body is the bot's line; it opens the conversation that called. It takes no slot of its
/// project's budget: its own limits hold it (botrequests.rs: 10 a day of a bot, 30 of a workspace), and a summary would lose its
/// words.
pub(crate) async fn bot_notify(app: &Arc<App>, bot: &crate::bots::Bot, ws: &str, chat: &str, tag: &str, text: &str) {
    if !prefs(&app.store).bot_notify { return }
    let mut p = bot_notify_payload(bot, ws, chat, tag, text);
    p["url"] = json!(place(&json!({ "room": app.hub.room_of(ws, chat) }), ws, chat));
    deliver(app, vec![p]).await;
}
/// A job of a bot skipped by its day budget or by the core's spending stop (botjobs.rs `tell`): a push by the switch of the
/// errors — the platform's word, not the bot's —, through the budgets of its project; it opens the conversation of the job.
pub(crate) async fn bot_job(app: &Arc<App>, bot: &crate::bots::Bot, chat: &str, tag: &str, text: &str, failed: bool) {
    if !prefs(&app.store).error { return }
    let ws = &bot.workspace;
    // (the title by what happened: a run skipped by the budget or the spending stop — "skipped"; a failure of the job — "did not run")
    let what = if failed { t!("a job failed") } else { t!("a job was skipped") };
    let payload = json!({ "kind": "bot_job", "title": t!("Bot “{}”: {what}", crate::botitems::line(&bot.name, 40)), "body": text, "project": ws, "id": chat, "bot": bot.id, "tag": tag, "url": format!("/agents/?open={ws}/{chat}") });
    let projects = app.hub.snapshot().get("projects").and_then(|p| p.as_array()).cloned().unwrap_or_default();
    let go = within_budget(app, &projects, vec![payload]);
    deliver(app, go).await;
}

/// The push of a bot's call (`bot_notify`).
fn bot_notify_payload(bot: &crate::bots::Bot, ws: &str, chat: &str, tag: &str, text: &str) -> Value {
    json!({ "kind": "bot_notify", "title": t!("The bot “{}” writes", crate::botitems::line(&bot.name, 40)), "body": text, "project": ws, "id": chat, "bot": bot.id, "tag": tag, "url": format!("/agents/?open={ws}/{chat}") })
}

/// The answer to what the owner has asked bot `w.bot` in a messenger did not go there (msgrun.rs `unsent`): he is told of the turn as of any that has ended. `answer` — there was one, and `words` are its start; else they say why there was none.
pub(crate) async fn unsent(app: &Arc<App>, w: &crate::msgrows::Word, words: &str, answer: bool) {
    let prefs = prefs(&app.store);
    if !(if answer { prefs.done } else { prefs.done || prefs.error }) { return }
    let name = crate::bots::one(app, &w.bot).map(|b| crate::botitems::line(&b.name, 40)).unwrap_or_else(|_| t!("Bot").into());
    let payload = json!({ "kind": if answer { "done" } else { "error" }, "title": format!("{name}: {}", if answer { t!("the answer is ready") } else { t!("no answer") }), "body": shown(words, 200), "project": w.workspace, "id": w.chat, "tag": format!("done-{}", w.chat), "url": format!("/agents/?open={}/{}", w.workspace, w.chat) });
    let projects = app.hub.snapshot().get("projects").and_then(|p| p.as_array()).cloned().unwrap_or_default();
    let go = within_budget(app, &projects, vec![payload]);
    deliver(app, go).await;
}
/// `undelivered_words`, for the tests of the inbox.
#[cfg(test)]
pub(crate) fn undelivered_words_for_tests(app: &App, b: &crate::bots::Bot, e: &crate::botinbox::Entry) -> (String, String) { undelivered_words(app, b, e) }

/// The words of a record "not delivered" (`undelivered`): "Pilot: not delivered" — 'The message to the chat "…" is not
/// delivered: …'.
fn undelivered_words(app: &App, b: &crate::bots::Bot, e: &crate::botinbox::Entry) -> (String, String) {
    let what = match e.kind.as_str() { "answer" => t!("The answer"), "scheduled" => t!("The scheduled message"), _ => t!("The message") };
    let item = e.preview.get("item_title").and_then(|t| t.as_str()).map(|t| crate::botitems::line(t, 80)).filter(|t| !t.is_empty());
    let to = match (e.common, crate::botinbox::chat_title(app, b, &e.chat), item) {
        (true, _, _) => t!(" to the main chat").to_string(),
        (_, Some(t), _) => t!(" to the chat “{}”", crate::botitems::line(&t, 80)),
        (_, None, Some(i)) if e.kind == "answer" => t!(" to the question on the task “{i}”"),
        _ => String::new(),
    };
    let why = e.error.as_deref().map(|w| crate::botitems::line(w, 160)).filter(|w| !w.is_empty()).unwrap_or_else(|| match e.why.as_deref() { Some("expired") => t!("the workspace did not take it within a day").into(), Some("tries") => t!("the tries to deliver it have run out").into(), Some("unknown") => t!("it may have reached the bot — check its answer").into(), _ => t!("the workspace did not take it").into() });
    (t!("{}: not delivered", crate::botitems::line(&b.name, 40)), t!("{what}{to} was not delivered: {why} — send it again or remove it in Inbox"))
}

/// What the push service is told of the hurry: a request for a decision, and a summary that folds one, wake the device
/// at once; the rest may wait for its next wake-up
fn urgency(payload: &Value) -> Urgency {
    let kind = payload.get("kind").and_then(|k| k.as_str());
    let asked = payload.get("asked").and_then(|n| n.as_u64()).unwrap_or(0);
    if matches!(kind, Some("permission" | "ask" | "flow_ask" | "room_ask")) || (kind == Some("folded") && asked > 0) { Urgency::High } else { Urgency::Normal }
}

fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

/// VAPID keys: from kv or a new P-256 pair (once per installation). A pair that does not read is an error, never a new pair in its
/// place: every device is subscribed under the old one, and would go deaf without a word
pub fn vapid(store: &Store) -> Result<Vapid> {
    if let Some(v) = store.read_kv::<Vapid>(KV_VAPID)? { return if v.public.is_empty() || v.private.is_empty() { Err(crate::store::Unreadable(KV_VAPID.into()).into()) } else { Ok(v) } }
    let sk = p256::SecretKey::random(&mut rand_core::OsRng);
    let v = Vapid { public: B64URL.encode(sk.public_key().to_encoded_point(false).as_bytes()), private: B64URL.encode(sk.to_bytes()) };
    store.put_kv(KV_VAPID, &serde_json::to_value(&v)?)?;
    Ok(v)
}
/// The devices and the switches are the service's own memory: what does not read is made anew — each device registers itself again when
/// the app is opened. An error here would keep the phone deaf until a repair by hand.
pub fn subs(store: &Store) -> Vec<Sub> { store.kv_or_default(KV_SUBS) }
fn save_subs(store: &Store, list: &[Sub]) -> Result<()> { store.put_kv(KV_SUBS, &serde_json::to_value(list)?) }
pub fn prefs(store: &Store) -> Prefs { store.kv_or_default(KV_PREFS) }

/// Subscription for the API answer: without encryption keys, the address — only the push
/// service host and the tail
fn public_sub(s: &Sub) -> Value {
    let host = s.endpoint.split('/').nth(2).unwrap_or("").to_string();
    let tail: String = s.endpoint.chars().rev().take(10).collect::<Vec<_>>().into_iter().rev().collect();
    json!({ "endpoint": s.endpoint, "host": host, "tail": tail, "ua": s.ua, "created_at": s.created_at, "last_ok": s.last_ok, "fails": s.fails })
}

pub fn public(store: &Store) -> Result<Value> {
    let v = vapid(store)?;
    let list = subs(store);
    Ok(json!({ "public_key": v.public, "subscriptions": list.iter().map(public_sub).collect::<Vec<_>>(), "count": list.len(), "prefs": prefs(store) }))
}

pub async fn get(State(app): State<Arc<App>>) -> Result<Json<Value>, ApiError> { Ok(Json(public(&app.store)?)) }

#[derive(Deserialize)]
pub struct SubscribeBody { pub endpoint: String, pub keys: SubKeys, #[serde(default)] pub ua: String }
#[derive(Deserialize)]
pub struct SubKeys { pub p256dh: String, pub auth: String }

pub fn upsert(store: &Store, b: SubscribeBody) -> Result<usize> {
    if !b.endpoint.starts_with("https://") && !b.endpoint.starts_with("http://127.0.0.1") { anyhow::bail!(said!("the endpoint of a subscription must be https")) }
    if b.keys.p256dh.trim().is_empty() || b.keys.auth.trim().is_empty() { anyhow::bail!(said!("the subscription has no keys")) }
    let mut list = subs(store);
    let closes = list.iter().any(|s| s.endpoint == b.endpoint && s.closes);
    list.retain(|s| s.endpoint != b.endpoint);
    list.push(Sub { endpoint: b.endpoint, p256dh: b.keys.p256dh.trim().to_string(), auth: b.keys.auth.trim().to_string(), ua: b.ua.chars().take(120).collect(), created_at: now_secs(), last_ok: 0, fails: 0, closes });
    if list.len() > 20 { list.remove(0); }
    save_subs(store, &list)?;
    Ok(list.len())
}
/// The worker of device `endpoint` knows how to close a notification (notesover.rs).
pub(crate) fn closes(store: &Store, endpoint: &str) {
    let mut list = subs(store);
    for s in list.iter_mut().filter(|s| s.endpoint == endpoint) { s.closes = true; }
    let _ = save_subs(store, &list);
}
pub fn remove(store: &Store, endpoint: &str) -> Result<usize> {
    let mut list = subs(store); list.retain(|s| s.endpoint != endpoint); save_subs(store, &list)?; Ok(list.len())
}

pub async fn subscribe(State(app): State<Arc<App>>, Json(b): Json<SubscribeBody>) -> Result<Json<Value>, ApiError> {
    let n = upsert(&app.store, b).map_err(|e| ApiError(StatusCode::BAD_REQUEST, crate::i18n::said(&e)))?;
    Ok(Json(json!({ "ok": true, "count": n })))
}
#[derive(Deserialize)]
pub struct EndpointBody { pub endpoint: String }
pub async fn unsubscribe(State(app): State<Arc<App>>, Json(b): Json<EndpointBody>) -> Result<Json<Value>, ApiError> {
    let n = remove(&app.store, &b.endpoint)?;
    Ok(Json(json!({ "ok": true, "count": n })))
}
#[derive(Deserialize)]
pub struct PrefsPatch { pub permission: Option<bool>, pub done: Option<bool>, pub error: Option<bool>, pub limit: Option<bool>, pub memory: Option<bool>, #[serde(default)] pub bot_notify: Option<bool>, #[serde(default)] pub server: Option<bool> }
pub async fn put_prefs(State(app): State<Arc<App>>, Json(b): Json<PrefsPatch>) -> Result<Json<Value>, ApiError> {
    let mut p = prefs(&app.store);
    if let Some(v) = b.permission { p.permission = v; } if let Some(v) = b.done { p.done = v; } if let Some(v) = b.error { p.error = v; } if let Some(v) = b.limit { p.limit = v; } if let Some(v) = b.memory { p.memory = v; } if let Some(v) = b.bot_notify { p.bot_notify = v; } if let Some(v) = b.server { p.server = v; }
    app.store.put_kv(KV_PREFS, &serde_json::to_value(&p)?)?;
    Ok(Json(serde_json::to_value(&p)?))
}
#[derive(Deserialize, Default)]
pub struct TestBody { pub endpoint: Option<String> }
/// Test notification: to one device or to all
pub async fn test(State(app): State<Arc<App>>, Json(b): Json<TestBody>) -> Result<Json<Value>, ApiError> {
    let payload = json!({ "kind": "test", "title": "AgentVerse Agents", "body": t!("push works — requests for permission and the agents' answers will come like this"), "tag": "test", "url": "/agents/?section=settings&tab=notify", "force": true });
    let r = send(&app.http, &app.store, &payload, b.endpoint.as_deref()).await;
    Ok(Json(json!({ "sent": r.sent, "failed": r.errors.len(), "errors": r.errors })))
}

pub struct SendResult { pub sent: usize, pub errors: Vec<String> }

/// Send the payload to all subscriptions (or one); 404/410 remove the subscription, a series of failures too. No answer at all is a
/// failure only when another device took the same push: else a server without a network for an hour would forget every device. Never
/// counted, a push service this server cannot reach would hold each push up for 15 s for good
pub async fn send(http: &reqwest::Client, store: &Store, payload: &Value, only: Option<&str>) -> SendResult { let body = payload.to_string(); send_each(http, store, payload, only, &|_| Some(body.clone()), &|_| {}).await }
/// … to each device in its own words (`text`; none — it is not for that one now); `took` — it has taken it: said at once, not once every device was asked. One whose push service does not answer holds this up for 15 s, and whoever waits
/// for the whole of it may give up meanwhile (hub.rs `derive_within`).
pub(crate) async fn send_each(http: &reqwest::Client, store: &Store, payload: &Value, only: Option<&str>, text: &(dyn Fn(&Sub) -> Option<String> + Sync), took: &(dyn Fn(&Sub) + Sync)) -> SendResult {
    let mut out = SendResult { sent: 0, errors: vec![] };
    let Ok(v) = vapid(store) else { out.errors.push(t!("the VAPID keys are not available").into()); return out };
    let list = subs(store);
    if list.is_empty() { return out }
    let urgency = urgency(payload);
    let topic = crate::notesover::topic(payload);
    // (a workflow and a room speak once: a phone that was off for the night hears it in the morning)
    let ttl = if matches!(payload.get("kind").and_then(|k| k.as_str()), Some("server" | "flow" | "flow_ask" | "flow_send" | "room" | "room_ask")) || payload.get("keep") == Some(&json!(true)) { SERVER_TTL_SECS } else { TTL_SECS };
    let (mut there, mut failed, mut silent, mut gone) = (vec![], vec![], vec![], vec![]);
    for s in list.iter().filter(|s| only.is_none_or(|e| s.endpoint == e)) {
        let Some(body) = text(s) else { continue };
        let heard = match send_one(http, &v, s, body.as_bytes(), urgency.clone(), ttl, topic.clone()).await {
            Ok(()) => { out.sent += 1; took(s); &mut there }
            Err(e) => {
                let m = format!("{e:#}");
                out.errors.push(format!("{}: {m}", s.endpoint.split('/').nth(2).unwrap_or("")));
                if e.is::<reqwest::Error>() { &mut silent } else if m.contains("410") || m.contains("404") { &mut gone } else { &mut failed }
            }
        };
        heard.push(&s.endpoint);
    }
    if out.sent > 0 { failed.append(&mut silent); }
    // what was learned goes into the list as it is by now. With the one read before the wait a device registered meanwhile would be lost, and
    // so would what another sending has learned; one removed would come back
    let was = subs(store);
    let mut now = was.clone();
    now.retain_mut(|s| {
        if there.contains(&&s.endpoint) { s.last_ok = now_secs(); s.fails = 0; }
        let fell = failed.contains(&&s.endpoint);
        if fell { s.fails += 1; }
        !gone.contains(&&s.endpoint) && !(fell && s.fails >= MAX_FAILS)
    });
    if now != was { let _ = save_subs(store, &now); }
    out
}
/// A notification to every device: its number on it, with what is over there; what is over itself does not go (notesover.rs; `told` — there is nothing behind it to be over: `settled`).
async fn go(app: &App, payload: &Value, told: bool) -> SendResult {
    let mut p = payload.clone();
    if !crate::notesover::begin(app, &mut p) { return SendResult { sent: 0, errors: vec![] } }
    send_each(&app.http, &app.store, &p, None, &|d| crate::notesover::text(app, &p, d, told), &|d| crate::notesover::went(app, &p, d, told)).await
}
/// How much waits for the owner now: the number on the icon of the app, as the app itself counts it (state.svelte.ts `syncBadge`) — the requests of the chats, the questions of the bots, the workflows and the rooms that stand, what was not
/// delivered, the bots' chats their budget holds.
pub(crate) fn waiting(app: &App) -> usize {
    let inbox = app.hub.derived().0;
    let list = |k: &str| inbox[k].as_array().cloned().unwrap_or_default();
    let held = crate::bots::all(app).iter().map(|b| app.hub.chats_of(&b.workspace).iter().filter(|s| s["waits_for"] == "budget" && s["id"].as_str().is_some_and(|id| crate::botinbox::names_of(b, id))).count()).sum::<usize>();
    list("waiting").iter().map(|w| w["pending"].as_array().map_or(1, |l| l.len().max(1))).sum::<usize>() + ["asks", "flows", "rooms", "undelivered"].iter().map(|k| list(k).len()).sum::<usize>() + held
}
/// Whether the devices were told of request `rid` of chat `id` in its turn: it was there when what was new was sent last. By a service that has just begun nothing was sent, and what waits was told by the one before.
pub(crate) fn told(app: &App, ws: &str, id: &str, rid: &str) -> bool { app.push.seen.lock().unwrap().as_ref().is_none_or(|s| s.requests.contains(&format!("{ws}:{id}:{rid}"))) }

async fn send_one(http: &reqwest::Client, v: &Vapid, s: &Sub, body: &[u8], urgency: Urgency, ttl: u32, topic: Option<String>) -> Result<()> {
    let info = SubscriptionInfo::new(s.endpoint.clone(), s.p256dh.clone(), s.auth.clone());
    let mut sig = VapidSignatureBuilder::from_base64(&v.private, &info).map_err(|e| anyhow!("vapid: {e}"))?;
    sig.add_claim("sub", "mailto:owner@agentverse.local");
    let sig = sig.build().map_err(|e| anyhow!("vapid: {e}"))?;
    let mut b = WebPushMessageBuilder::new(&info);
    b.set_payload(ContentEncoding::Aes128Gcm, body);
    b.set_vapid_signature(sig);
    b.set_ttl(ttl);
    b.set_urgency(urgency);
    if let Some(t) = topic { b.set_topic(t); }
    let msg = b.build().map_err(|e| anyhow!("web-push: {e}"))?;
    let req = web_push::request_builder::build_request::<Vec<u8>>(msg);
    let url = req.uri().to_string();
    let mut r = http.post(&url).timeout(std::time::Duration::from_secs(15));
    for (k, val) in req.headers().iter() { if let Ok(vs) = val.to_str() { r = r.header(k.as_str(), vs); } }
    let resp = r.body(req.into_body()).send().await.map_err(|e| anyhow::Error::from(e.without_url()).context(said!("push service")))?;
    let st = resp.status();
    if st.is_success() { return Ok(()) }
    let text = resp.text().await.unwrap_or_default();
    Err(anyhow!("{}: {}", st.as_u16(), text.chars().take(120).collect::<String>()))
}

/// Short request line for the notification: the Bash command, the file path or the tool
/// name. Its secrets are closed before it is cut — half a key no longer looks like one
pub fn request_line(tool: &str, input: &Value) -> String {
    let s = |k: &str| input.get(k).and_then(|v| v.as_str()).map(|x| crate::chanfmt::mask_secrets(&x.trim().chars().take(4000).collect::<String>().replace('\n', " "))).unwrap_or_default();
    // (an engine over ACP names its file `path`; Codex changes several files by one request)
    let file = || { let f = Some(s("file_path")).filter(|f| !f.is_empty()).unwrap_or_else(|| s("path")); match input.get("changes").and_then(|c| c.as_array()).map(|c| c.len()) { Some(n) if n > 1 => t!("{f} (and {} more)", n - 1), _ => f } };
    let text = match tool {
        "Bash" => format!("Bash: {}", s("command")),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => format!("{tool}: {}", file()),
        "Read" | "Glob" | "Grep" => format!("{tool}: {}", if s("file_path").is_empty() { s("pattern") } else { s("file_path") }),
        "AskUserQuestion" => t!("a question to the owner").to_string(),
        _ => { let desc = s("description"); if desc.is_empty() { tool.to_string() } else { format!("{tool}: {desc}") } }
    };
    if text.chars().count() > 120 { format!("{}…", text.chars().take(119).collect::<String>()) } else { text }
}

/// All a request for a decision asks for, the way it is read outside the app — in a push, in a channel — before "Allow": the command; the files and their lines;
/// the input of any other tool. In front of it — what the card says of it in the platform's words: a way out of the sandbox. None — the record does not say what is
/// asked: of an engine over ACP it has the choices or a title alone, of a change by Codex the place and not the change (an older adapter). A record that is `cut`
/// does not say all of it.
pub fn request_text(p: &Value) -> Option<String> {
    let input = p.get("input").unwrap_or(&Value::Null);
    let s = |v: Option<&Value>| v.and_then(|v| v.as_str()).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    let (tool, kind) = (p.get("tool_name").and_then(|t| t.as_str()).unwrap_or(""), p.get("kind").and_then(|k| k.as_str()).unwrap_or(""));
    let changes = kind == "codex_file" || kind == "acp" && matches!(tool, "Edit" | "Write") && input.get("diff").is_some();
    let text = match tool {
        "AskUserQuestion" => None,
        "Bash" => s(input.get("command")),
        _ if changes => s(input.get("diff")),
        _ => input.as_object().filter(|o| o.keys().any(|k| kind != "acp" || !matches!(k.as_str(), "options" | "title" | "locations"))).map(|_| serde_json::to_string_pretty(input).unwrap_or_default()),
    }?;
    Some(match s(p.get("title")) { Some(t) => format!("{t}\n\n{text}"), None => text })
}
/// Whether a text has something in it that its reader does not see: what no view shows, what turns the direction of the letters, a control character — but the line feed and
/// the tab. It looks whole, and the shell is given another.
pub fn hides(t: &str) -> bool { t.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t') || crate::botitems::invisible(c)) }
/// Whether that is all of it, as far as the adapter knows (`Pending::cut` of agentd).
pub fn request_cut(p: &Value) -> bool { p.get("cut") == Some(&json!(true)) }

/// The words of a request for a decision in a push — title, body — and the buttons under them. "Allow" stands under what is seen whole on
/// the lock screen: a command of one line that fits, with nothing of it closed. Anything else is opened or refused from here; of one whose
/// contents are not known the body says so. A question is answered with a choice, not with "allow", and a plan is pages long: both can
/// only be opened.
fn request_words(title: &str, p: &Value) -> (String, String, Value) {
    let (tool, input) = (p.get("tool_name").and_then(|t| t.as_str()).unwrap_or(""), p.get("input").unwrap_or(&Value::Null));
    let open = || json!([{ "action": "open", "title": t!("Open") }]);
    match tool {
        "AskUserQuestion" => {
            let asked: Vec<&str> = input.get("questions").and_then(|q| q.as_array()).into_iter().flatten().filter_map(|q| q.get("question")?.as_str()).filter(|q| !q.trim().is_empty()).collect();
            let first = asked.first().map(|q| shown(q, 140)).unwrap_or_else(|| t!("open it to answer").into());
            (t!("A question for you: {title}"), if asked.len() > 1 { t!("{first} (and {} more)", asked.len() - 1) } else { first }, open())
        }
        "ExitPlanMode" => (t!("A plan is waiting for a decision: {title}"), t!("open it to read and decide").into(), open()),
        _ => {
            let (line, text) = (request_line(tool, input), request_text(p));
            let closed = |t: &str| crate::chanfmt::mask_secrets(t) != t || hides(t) || t.contains(['\n', '\t']);
            let whole = tool == "Bash" && !request_cut(p) && text.as_deref().is_some_and(|t| line == format!("Bash: {t}") && !closed(t));
            let body = match text { Some(_) => crate::chanfmt::mask_secrets(&line), None => t!("{} — what exactly cannot be seen from here: open the app", Some(line.trim_end_matches([':', ' '])).filter(|l| !l.is_empty()).unwrap_or(t!("request"))) };
            let first = if whole { json!({ "action": "allow", "title": t!("Allow") }) } else { json!({ "action": "open", "title": t!("Open") }) };
            (t!("{title} is waiting for a decision"), body, json!([first, { "action": "deny", "title": t!("Deny") }]))
        }
    }
}
/// Words of an agent or of an engine as a push shows them: one line of at most `max` characters, its secrets closed before it is cut —
/// half a key no longer looks like one.
fn shown(text: &str, max: usize) -> String {
    let s = crate::chanfmt::mask_secrets(&crate::botitems::line(text, 4 * max));
    if s.chars().count() > max { format!("{}…", s.chars().take(max - 1).collect::<String>()) } else { s }
}

/// Scopes stopped by a spending limit: the action is "stop" and today's usage is not below the limit — the
/// same arithmetic as the composer bar (`data.budgetOf`)
pub fn blocked_scopes(limits: &[Value], projects: &[Value], today: &Value) -> Vec<(String, f64, f64)> {
    let mut out = vec![];
    for l in limits {
        let scope = l.get("scope").and_then(|s| s.as_str()).unwrap_or(""); let per_day = l.get("per_day").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if scope.is_empty() || per_day <= 0.0 || l.get("action").and_then(|a| a.as_str()) != Some("stop") { continue }
        let spent = if scope == "total" { today.get("cost_usd").and_then(|v| v.as_f64()).unwrap_or(0.0) } else { projects.iter().find(|p| p.get("name").and_then(|n| n.as_str()) == Some(scope)).and_then(|p| p.get("cost_today")).and_then(|v| v.as_f64()).unwrap_or(0.0) };
        if spent >= per_day { out.push((scope.to_string(), spent, per_day)); }
    }
    out
}

/// Events by transitions between hub snapshots (called after the "Inbox" recompute)
pub async fn on_snapshot(app: &std::sync::Arc<App>, projects: &[Value], today: &Value, inbox: &Value) {
    // what the notification channels are told about the server goes in a task of its own: this one is cancelled by
    // the next snapshot, and nothing may stand between "the new state is remembered" and "the notice is on its way"
    let to_channels = |title: String, body: String| { let a = app.clone(); tokio::spawn(async move { crate::channels::system_event(&a, &title, &body).await; }); };
    let prefs = prefs(&app.store);
    // limits: a scope's transition to "stopped" → one
    // notification
    let limits = crate::api::settings_of(app).ok().and_then(|s| s.get("limits").and_then(|l| l.as_array()).cloned()).unwrap_or_default();
    let blocked_now = blocked_scopes(&limits, projects, today);
    let blocked_set: HashSet<String> = blocked_now.iter().map(|b| b.0.clone()).collect();
    let prev_blocked = { let mut g = app.push.limits_blocked.lock().unwrap(); let prev = g.clone(); *g = Some(blocked_set.clone()); prev };
    let mut limit_payloads: Vec<Value> = vec![];
    if let Some(prev_blocked) = prev_blocked {
        for (scope, spent, per_day) in &blocked_now {
            if prev_blocked.contains(scope) { continue }
            let who = if scope == "total" { t!("in total").to_string() } else { t!("for {scope}") };
            let body = t!("{who}: ${spent:.2} of ${per_day:.2} in 24 h — new turns are stopped");
            // the notification channels hear about the server as a whole by their own binding, not by the push
            // switches
            to_channels(t!("The daily limit is used up").into(), body.clone());
            if prefs.limit { limit_payloads.push(json!({ "kind": "limit", "title": t!("The daily limit is used up"), "body": body, "tag": format!("limit-{scope}"), "url": "/agents/?section=models" })); }
        }
    }
    // memory and long commands: a card that was not in the previous "Inbox"; the first snapshot only remembers
    {
        let cur = crate::watch::keys(inbox);
        let prev = app.push.watch_seen.lock().unwrap().replace(cur);
        if let Some(prev) = prev {
            let cards = crate::watch::push_payloads(inbox, &prev, crate::watch::now_secs());
            for c in &cards { to_channels(c.get("title").and_then(|t| t.as_str()).unwrap_or(t!("Memory")).to_string(), c.get("body").and_then(|t| t.as_str()).unwrap_or("").to_string()); }
            if prefs.memory { limit_payloads.extend(cards); }
        }
    }
    // the bots' questions (botitems.rs): one that was not in the previous "Inbox" — a push by the switch of the requests for
    // a decision, and a line to the channels bound to the bot's chat; the first count after the start only remembers
    {
        let asks = inbox.get("asks").and_then(|a| a.as_array()).cloned().unwrap_or_default();
        let key = |a: &Value| a.get("key").and_then(|k| k.as_str()).unwrap_or("").to_string();
        let prev = app.push.asks_seen.lock().unwrap().replace(asks.iter().map(key).collect());
        if let Some(prev) = prev {
            for a in asks.iter().filter(|a| !prev.contains(&key(a))) {
                let (title, body) = crate::botitems::ask_notice(a);
                // the channels of the bot's common chat hear of it whatever the switches of the pushes say
                let (to, bot, name, line, at) = (app.clone(), a.get("bot").and_then(|b| b.as_str()).unwrap_or("").to_string(), a.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(), body.clone(), a["ask"]["at"].as_i64().unwrap_or_else(crate::msgrun::now_ms));
                tokio::spawn(async move { if let Ok(b) = crate::bots::one(&to, &bot) { if let Some(common) = b.chat_session.as_deref() { crate::channels::bot_asks(&to, &b.workspace, common, &name, &line, at).await; } } });
                if prefs.permission { limit_payloads.push(ask_payload(a, title, body)); }
            }
        }
    }
    // a bot that stands at the usage limit of its account after its continuations (`stood`): one push a chain, by the switch of the
    // limits, and a line to the channels as for a day limit spent; the ends told are kept in the store — the first look after a
    // start tells what it does not have (one that came while the service was down) and not what it has; a store that never kept any
    // (the first start after a service of before) only remembers
    {
        let kept = app.push.stood_seen.lock().unwrap().take();
        let (prev, first) = match kept { Some(m) => (m, false), None => match stood_kept(&app.store) { Some(m) => (m, false), None => (HashMap::new(), true) } };
        let (now, cards) = stood(projects, &crate::bots::all(app), &prev, chrono::Utc::now().timestamp_millis());
        if first || now != prev { if let Err(e) = app.store.put_kv(KV_STOOD, &json!(now)) { tracing::warn!("the ends of the chains of continuations were not saved: {e:#}"); } }
        *app.push.stood_seen.lock().unwrap() = Some(now);
        if !first {
            for c in &cards { to_channels(c["title"].as_str().unwrap_or("").to_string(), c["body"].as_str().unwrap_or("").to_string()); }
            if prefs.limit { limit_payloads.extend(cards); }
        }
    }
    let mut requests: HashSet<String> = HashSet::new();
    let mut status: HashMap<String, String> = HashMap::new();
    let (mut loud, mut answers): (HashMap<String, u64>, HashMap<String, u64>) = Default::default();
    // (the chats in a turn whose end takes them to another engine)
    let mut going: HashSet<String> = HashSet::new();
    // (… and those at work: what a restart of the adapter has cut, is told of these alone, and once. A chat that is being brought back, or whose workspace
    // does not answer at this moment, was at work when it was seen last)
    let was = app.push.seen.lock().unwrap().as_ref().map(|s| s.work.clone()).unwrap_or_default();
    let mut work: HashSet<String> = HashSet::new();
    let mut new_requests: Vec<Value> = vec![];
    let mut total_pending = 0usize;
    for w in inbox.get("waiting").and_then(|w| w.as_array()).cloned().unwrap_or_default() {
        let project = w.get("project").and_then(|p| p.as_str()).unwrap_or("").to_string();
        let sess = w.get("session").cloned().unwrap_or(Value::Null);
        let id = sess.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
        // (a bot's chat of a room keeps the title it was opened under: the room may have another name now)
        let title = crate::roomedit::title(app, &sess).unwrap_or_else(|| sess.get("title").and_then(|t| t.as_str()).unwrap_or(t!("chat")).to_string());
        for p in w.get("pending").and_then(|p| p.as_array()).cloned().unwrap_or_default() {
            let rid = p.get("request_id").and_then(|r| r.as_str()).unwrap_or("").to_string();
            if rid.is_empty() { continue }
            total_pending += 1;
            let key = format!("{project}:{id}:{rid}");
            requests.insert(key.clone());
            let (words, body, actions) = request_words(&title, &p);
            new_requests.push(json!({ "kind": "permission", "key": key, "title": words, "body": body,
                "project": project, "id": id, "request_id": rid, "tag": format!("perm-{id}"), "renotify": true, "url": place(&sess, &project, &id), "actions": actions }));
            // (a step of a workflow asks at night too, and a bot in a room: the phone may be off until the morning — `send`)
            if sess.get("flow").is_some() || sess.get("room").is_some() { if let Some(r) = new_requests.last_mut() { r["keep"] = json!(true); } }
        }
    }
    let mut transitions: Vec<Value> = vec![];
    for p in projects {
        let project = p.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
        if p.get("reachable") == Some(&json!(false)) { work.extend(was.iter().filter(|k| k.strip_prefix(&project).is_some_and(|r| r.starts_with(':'))).cloned()); }
        for s in p.get("sessions").and_then(|s| s.as_array()).cloned().unwrap_or_default() {
            let id = s.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
            let st = s.get("status").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let title = s.get("title").and_then(|t| t.as_str()).unwrap_or(t!("chat")).to_string();
            let last = s.get("last_text").and_then(|t| t.as_str()).unwrap_or("").trim().chars().take(140).collect::<String>();
            status.insert(format!("{project}:{id}"), st.clone());
            // (a last turn that ended quietly — the record's word, its `result` said `quiet: true`; the count of the turns that did
            // not)
            let quiet = s.get("quiet") == Some(&json!(true));
            let loud_ends = s.get("loud_ends").and_then(|n| n.as_u64());
            if let Some(n) = loud_ends { loud.insert(format!("{project}:{id}"), n); }
            let n_answers = s.pointer("/answers/n").and_then(|n| n.as_u64());
            if let Some(n) = n_answers { answers.insert(format!("{project}:{id}"), n); }
            if matches!(st.as_str(), "working" | "waiting") && s.get("engine_next").is_some_and(|n| !n.is_null()) { going.insert(format!("{project}:{id}")); }
            let at_work = match st.as_str() { "working" | "waiting" => true, "idle" => s.get("background").and_then(|b| b.as_u64()).unwrap_or(0) > 0, "exited" | "starting" => was.contains(&format!("{project}:{id}")), _ => false };
            if at_work { work.insert(format!("{project}:{id}")); }
            // (a step of a workflow: the workflow speaks for it — flowrun.rs; its requests are in `waiting` like any, and the owner's own turn in its chat is told as in any)
            // (… and a bot's chat of a room: the room speaks for it — roomrun.rs)
            if app.hub.of_a_run(&project, &id) || s.get("room").is_some() { continue }
            // (why its last turn told broke, "" — not known: only a turn that did has it; a record held by a limit goes on by itself)
            transitions.push(json!({ "project": project, "id": id, "status": st, "title": title, "last": last, "quiet": quiet, "loud_ends": loud_ends, "answers": n_answers, "failed": s.get("failed"), "held": s.get("limit_until").is_some(), "cut": crate::hub::cut(&s) }));
        }
    }
    let prev = { let mut g = app.push.seen.lock().unwrap(); let prev = g.clone(); *g = Some(Seen { requests: requests.clone(), status: status.clone(), loud, answers, going, work }); prev };
    // the first snapshot after start — only remember: otherwise every service restart would send a batch of notifications about old
    // requests. What is new by a memory kept over the restart goes all the same: the ends of the chains the store has not told
    // (`stood`; the other cards of `limit_payloads` only remember at their first look)
    let Some(prev) = prev else { deliver(app, within_budget(app, projects, limit_payloads)).await; return };
    let mut payloads: Vec<Value> = limit_payloads.drain(..).collect();
    if prefs.permission {
        for r in new_requests { if !prev.requests.contains(r["key"].as_str().unwrap_or("")) { let mut r = r; r["badge"] = json!(total_pending); if let Some(o) = r.as_object_mut() { o.remove("key"); } payloads.push(r); } }
    }
    for t in transitions {
        let key = format!("{}:{}", t["project"].as_str().unwrap_or(""), t["id"].as_str().unwrap_or(""));
        let before = prev.status.get(&key).map(String::as_str).unwrap_or("");
        let now = t["status"].as_str().unwrap_or("");
        // a turn that did not end quietly has ended between two snapshots that both found the conversation at work — the next turn began at
        // once (a message that waited in the queue: the owner's, a run of a job, a worker's event): the record's count moved, its status
        // did not. "Answer ready" goes now, with the words the record keeps (a turn told to nobody or a quiet one right after the answer
        // lost it)
        let at_work = |st: &str| matches!(st, "working" | "waiting");
        // … or found the former engine gone, or the next one being started: the chat waited for that end to change its engine. A count that went
        // down has begun anew, with the adapter: it says nothing of the turns between
        let inside = at_work(before) && (at_work(now) || matches!(now, "starting" | "exited") && prev.going.contains(&key)) && matches!((t["loud_ends"].as_u64(), prev.loud.get(&key)), (Some(n), Some(b)) if n > *b);
        let title = t["title"].as_str().unwrap_or(t!("chat")); let id = t["id"].as_str().unwrap_or(""); let project = t["project"].as_str().unwrap_or("");
        let url = format!("/agents/?open={project}/{id}");
        // (a turn a restart of the adapter has cut: the chat is at rest again and its counts begin anew, which is no answer)
        if t["cut"] == json!(true) {
            if was.contains(&key) && prefs.error { payloads.push(json!({ "kind": "error", "title": t!("{title}: the turn was cut off"), "body": t!("a restart interrupted the answer — open the chat to go on"), "project": project, "id": id, "tag": format!("err-{id}"), "url": url, "badge": total_pending })); }
            continue
        }
        // Whether an answer has come since the look before, by the record's own count of them. A turn the owner stopped moves the count of the ends and not this one: "the answer is ready" went with the
        // words of the answer before it. So does one the limit of a bot's account cut, and one without a word. The count comes a moment after the status does: where a look fell between the two, the next
        // one tells — of a worker let go at once too, whose process is gone by then, but not of an adapter started anew, whose ends begin at 0. Of a process that ended in the middle of its turn nothing
        // is told here. None — an adapter of before: by the ends, as before
        let ends_stand = matches!((t["loud_ends"].as_u64(), prev.loud.get(&key)), (Some(n), Some(b)) if n == *b && n > 0);
        let here = match now { "idle" | "working" | "waiting" => true, "starting" => prev.going.contains(&key), "exited" => prev.going.contains(&key) || before == "idle" && ends_stand, _ => false };
        let answered = match (t["answers"].as_u64(), prev.answers.get(&key)) { (Some(n), Some(b)) if n >= *b => Some(n > *b && here), _ => None };
        if before.is_empty() || before == now && !answered.unwrap_or(inside) { continue }
        // (a conversation that called its owner a moment before: its "done" has gone already — botrequests.rs `called_lately`; a turn
        // that ended quietly — the bot had nothing to say: nothing is pushed, told by the record's count of the turns that did not: it
        // has moved since the snapshot before — a quiet turn the hub saw as one end with the answer before it takes nothing from that
        // answer, whose words the record keeps; with no count on either side — an adapter of before — by the record's word on the last
        // turn)
        let loud = match (t["loud_ends"].as_u64(), prev.loud.get(&key)) { (Some(n), Some(b)) if n >= *b => n != *b, _ => t["quiet"] != json!(true) };
        // (a turn that broke is no answer: its words are the reason, and either switch lets it through — the owner who hears of answers or of
        // errors waits for this one too)
        let failed = t["failed"].as_str();
        if answered.unwrap_or(inside || now == "idle" && before == "working" && loud) && (prefs.done || failed.is_some() && prefs.error) && !crate::botrequests::called_lately(app, project, id, crate::botrequests::End::Push) {
            if let Some(why) = failed {
                if t["held"] == json!(true) { continue }
                let why = shown(why, 200);
                payloads.push(json!({ "kind": "error", "title": t!("{title}: the turn was cut off"), "body": if why.is_empty() { t!("the engine did not name the reason — open the chat").to_string() } else { why }, "project": project, "id": id, "tag": format!("err-{id}"), "url": url, "badge": total_pending }));
                continue
            }
            let last = t["last"].as_str().unwrap_or("");
            payloads.push(json!({ "kind": "done", "title": t!("{title}: the answer is ready"), "body": if last.is_empty() { t!("the turn has ended").to_string() } else { last.to_string() }, "project": project, "id": id, "tag": format!("done-{id}"), "url": url, "badge": total_pending }));
        } else if now == "error" && prefs.error {
            payloads.push(json!({ "kind": "error", "title": t!("{title}: error"), "body": if t["last"].as_str().unwrap_or("").is_empty() { t!("the agent failed") } else { t["last"].as_str().unwrap_or("") }, "project": project, "id": id, "tag": format!("err-{id}"), "url": url, "badge": total_pending }));
        }
    }
    // … but for a turn the owner has asked for in a messenger: its answer is there (msgrun.rs); and one a workflow has asked a bot for, which tells of itself (flowbot.rs). Whose turn it was is read in its chat, by a task of its own: nothing else waits for that
    let now = app.channels.msgr.now();
    let (asked, payloads): (Vec<Value>, Vec<Value>) = payloads.into_iter().partition(|p| matches!(p["kind"].as_str(), Some("done" | "error")) && { let (ws, chat) = (p["project"].as_str().unwrap_or(""), p["id"].as_str().unwrap_or("")); crate::msgrun::concerns(app, ws, chat, now) || crate::flowrun::flowbot::concerns(app, ws, chat, now / 1000) });
    for p in asked {
        let (project, id) = (p["project"].as_str().unwrap_or("").to_string(), p["id"].as_str().unwrap_or("").to_string());
        let last = app.hub.record_of(&project, &id).and_then(|r| r["last_seq"].as_i64()).unwrap_or(0);
        let (app, projects) = (app.clone(), projects.to_vec());
        #[cfg(test)]
        app.push.under_way.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let tells = async move {
            if !crate::msgrun::asked_there(&app, &project, &id, last, now).await && !crate::flowrun::flowbot::asked_here(&app, &project, &id, last, now / 1000).await { let go = within_budget(&app, &projects, vec![p]); deliver(&app, go).await; }
            #[cfg(test)]
            app.push.under_way.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        };
        #[cfg(test)]
        let tells = A_PUSH.scope((), tells);
        tokio::spawn(tells);
    }
    // what each project may send now (`Budgets`): a workspace flooding its own transitions is told by summaries
    let payloads = within_budget(app, projects, payloads);
    deliver(app, payloads).await;
}

// Tests: the task is one of a push; one that waits for whose turn it was (msgfirst.rs `Doubts`) is no work under way — the scene goes on, for what it waits for is to come.
#[cfg(test)]
tokio::task_local! { static A_PUSH: (); }
#[cfg(test)]
pub(crate) async fn aside(app: &App, pause: impl std::future::Future<Output = ()>) {
    let is = A_PUSH.try_with(|_| ()).is_ok();
    if is { app.push.under_way.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); }
    pause.await;
    if is { app.push.under_way.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }
}

/// The budgets of the projects over the payloads of a snapshot (`Budgets`): what goes now is returned; a summary that
/// has to wait for its slot is sent by a task of its own — at most one per lane of a project waits at a time.
fn within_budget(app: &Arc<App>, projects: &[Value], payloads: Vec<Value>) -> Vec<Value> {
    let known: HashSet<&str> = projects.iter().filter_map(|p| p.get("name").and_then(|n| n.as_str())).collect();
    let (go, later) = app.push.budgets.lock().unwrap().admit(&known, payloads, Instant::now());
    for (project, lane, at) in later {
        let a = app.clone();
        tokio::spawn(async move { tokio::time::sleep_until(at).await; summary_due(&a, &project, lane, at, Instant::now()).await; });
    }
    go
}
/// … for the tests of other modules (roomrig.rs): what goes now; the summary of a workspace, as it would go when the next slot of its turns opens.
#[cfg(test)]
pub(crate) fn admitted_for_tests(app: &Arc<App>, projects: &[Value], payloads: Vec<Value>) -> Vec<Value> { within_budget(app, projects, payloads) }
#[cfg(test)]
pub(crate) fn folded_for_tests(app: &App, project: &str) -> Option<Value> { let mut b = app.push.budgets.lock().unwrap(); let at = b.per.get(project)?.rest.armed?; b.flush(project, Lane::Rest, at, at) }
/// The summary of `project` armed on `lane` for `at`, sent if the lane's slot is open by `now`
async fn summary_due(app: &App, project: &str, lane: Lane, at: Instant, now: Instant) {
    let s = app.push.budgets.lock().unwrap().flush(project, lane, at, now);
    if let Some(s) = s { deliver(app, vec![s]).await; }
}
/// Where a press on what is said of a chat leads: to it, or to the room it is a bot's place in (`room` of its record: hub.rs `marked`).
pub(crate) fn place(s: &Value, project: &str, id: &str) -> String { match s.get("room").and_then(|r| r.as_str()) { Some(r) => format!("/agents/?section=bots&room={r}"), None => format!("/agents/?open={project}/{id}") } }
/// Why bot `bot` of a room has not answered, by the note that stands in place of an answer.
fn none(bot: &str, l: &crate::rooms::Line) -> String {
    let w = match l.data["why"].as_str() { Some("provider") => t!("The model's provider does not respond").into(), Some("provider_limit") => t!("The provider's limit is used up").into(), _ => shown(l.data["words"].as_str().unwrap_or(""), 160) };
    let mut c = w.chars();
    // (words of our own begin small, and are a sentence here; an engine's stand as they are)
    let ours = !matches!(l.data["why"].as_str(), Some("provider" | "provider_limit")) && crate::i18n::lang() != crate::i18n::Lang::En;
    let w = match c.next().filter(|x| matches!(x, 'а'..='я' | 'ё' | 'і' | 'ї' | 'є' | 'ґ') || ours && x.is_lowercase()) { Some(x) => format!("{}{}", x.to_uppercase(), c.as_str()), None => w };
    t!("{bot}: no answer{}{w}", if w.is_empty() { "" } else { ". " })
}
/// What a room of the bots has to say (roomrun.rs): everybody has answered (`over`), a limit, a late answer, … — one notification each, the room's own address in
/// it and no chat's: a press opens the room. A finished request and a late answer go by the switch of the answers, what waits for the owner by that of the
/// requests; through the budget of the workspace.
pub(crate) fn room(app: &Arc<App>, r: &crate::rooms::Room, what: &str, last: Option<&crate::rooms::Line>, left: &[crate::roomrules::Left]) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
    let name = shown(&r.name, 60);
    let named = |id: &str| crate::bots::one(app, id).map(|b| crate::botitems::line(&b.name, 40)).unwrap_or_default();
    // (what a bot has handed in may come behind his deletion — roomfiles.rs `strays` —: by the name he had here)
    let had = |id: &str| r.member(id)?.kept.as_ref()?["name"].as_str().filter(|_| what == "late").map(|n| crate::botitems::line(n, 40));
    let bot = last.map(|l| Some(named(&l.bot)).filter(|n| !n.is_empty()).or_else(|| had(&l.bot)).unwrap_or_default()).unwrap_or_default();
    // (what an answer says; an answer that is files alone: their names; one that is all asks: whom it asks)
    let files = |l: &crate::rooms::Line| { let n = app.store.read(|c| crate::roomfiles::names(c, &r.id, l.n)).unwrap_or_default(); (!n.is_empty()).then(|| shown(&format!("{} {}", if n.len() == 1 { t!("file") } else { t!("files") }, n.join(", ")), 200)) };
    let said = last.filter(|l| l.kind == "answer").map(|l| if !l.text.is_empty() { shown(&l.text, 200) } else { files(l).unwrap_or_else(|| format!("→ {}", l.asked.iter().map(|b| named(b)).collect::<Vec<_>>().join(", "))) });
    let (title, body, asks) = match what {
        "over" => match said {
            Some(t) if bot.is_empty() => (t!("{name}: the answer is ready"), t, false),
            Some(t) => (t!("{name}: the answer is ready"), format!("{bot}: {t}"), false),
            // nobody has answered: why, by the last word in place of an answer
            None => (t!("{name}: the bots have finished without an answer"), last.filter(|_| !bot.is_empty()).map(|l| none(&bot, l)).unwrap_or_else(|| t!("Open the room").into()), false),
        },
        // (or it does not come: the turn that was to bring it fell)
        "late" => match (said, last) { (None, Some(l)) => (t!("{name}: the late answer did not come"), none(&bot, l), false), (said, _) => (t!("{name}: {bot} answers"), said.unwrap_or_default(), false) },
        "last" => (t!("{name}: a request is left after the summary"), match left.first() { Some(l) => t!("{} → {}. Press “Continue” or write your own", named(&l.by), named(&l.to)), None => t!("Press “Continue” or write your own").into() }, true),
        "limit" => (t!("{name}: the limit of requests"), t!("The bots have asked each other as many times as they may without you. Press “Continue” or write your own").into(), true),
        "day" => (t!("{name}: the daily limit"), t!("The room's money for today is used up. Add more or wait until tomorrow").into(), true),
        "stopped" => (t!("{name}: the room has stopped"), t!("The workspace was stopped in the middle of the work. Press “Continue” when you are ready").into(), true),
        "you" => (t!("{name}: {bot} is waiting for a message from you"), t!("Write to this bot in the room: it will not go on by itself").into(), true),
        _ => (t!("{name}: waiting for one of the bots"), match last.and_then(|l| l.data["until"].as_i64()) { Some(u) => t!("{bot}: the sign-in's limit until {}. The answer will come by itself", crate::routines::owner_when(app, u / 1000)), None => t!("The others have finished. Its answer will come by itself").into() }, false),
    };
    let p = prefs(&app.store);
    if !(if asks { p.permission } else { p.done }) { return }
    let payload = json!({ "kind": if asks { "room_ask" } else { "room" }, "title": title, "body": body, "room": r.id, "tag": format!("room-{}", r.id), "renotify": true, "url": format!("/agents/?section=bots&room={}", r.id) });
    let (app, ws) = (app.clone(), r.workspace.clone());
    #[cfg(test)]
    app.push.under_way.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    rt.spawn(async move {
        // (the budget is the workspace's: it is named for the count alone — with a project and an id a press would open a chat)
        let projects = app.hub.snapshot().get("projects").and_then(|p| p.as_array()).cloned().unwrap_or_default();
        let mut go = within_budget(&app, &projects, vec![{ let mut p = payload; p["project"] = json!(ws); p }]);
        for p in go.iter_mut() { if p.get("room").is_some() { if let Some(o) = p.as_object_mut() { o.remove("project"); } } }
        deliver(&app, go).await;
        #[cfg(test)]
        app.push.under_way.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    });
}
/// A run of room `r`'s schedule "name" did not go, for `why` (roomjobs.rs) — or `waits`: it goes once, and does as soon as that is out of its way —: by the switch of the errors, through the budget of the workspace.
pub(crate) fn room_skipped(app: &Arc<App>, r: &crate::rooms::Room, name: &str, why: &str, waits: bool) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
    if !prefs(&app.store).error { return }
    let why = match why {
        "stands" => t!("the room is waiting for you. Press “Continue” or write your own"), "money" => t!("the room's money for today is used up"), "workspace" if waits => t!("the workspace is stopped"), "workspace" => t!("the workspace is stopped, the next runs are skipped too"),
        "spending" => t!("the daily spending limit is used up"), "budget" => t!("the bot's daily limit is used up"), crate::roomjobs::YOU => t!("the bot is waiting for a message from you. Write to it in the room: it will not go on by itself"), "expired" => t!("it did not go within 7 days"), _ => t!("the server was off"),
    };
    let payload = json!({ "kind": "room", "title": t!("{}: scheduled run {}", shown(&r.name, 60), if waits { t!("waiting") } else { t!("skipped") }), "body": format!("{}: {why}", crate::i18n::quoted(&shown(name, 80))), "room": r.id, "tag": format!("room-{}-jobs", r.id), "renotify": true, "url": format!("/agents/?section=bots&room={}", r.id) });
    let (app, ws) = (app.clone(), r.workspace.clone());
    #[cfg(test)]
    app.push.under_way.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    rt.spawn(async move {
        // (the budget is the workspace's: it is named for the count alone, as in `room`)
        let projects = app.hub.snapshot().get("projects").and_then(|p| p.as_array()).cloned().unwrap_or_default();
        let mut go = within_budget(&app, &projects, vec![{ let mut p = payload; p["project"] = json!(ws); p }]);
        for p in go.iter_mut() { if p.get("room").is_some() { if let Some(o) = p.as_object_mut() { o.remove("project"); } } }
        deliver(&app, go).await;
        #[cfg(test)]
        app.push.under_way.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    });
}
/// A push about the server itself (troubles.rs), by its own switch. Whether the owner counts as told: a device took it, or there is
/// nobody to tell — no device, the switch off. No device in reach is no telling: the caller tries again.
pub(crate) async fn server(app: &App, payload: Value) -> bool {
    if !prefs(&app.store).server || subs(&app.store).is_empty() { return true }
    #[cfg(test)]
    app.push.sent.lock().unwrap().push(payload.clone());
    let r = go(app, &payload, false).await;
    if !r.errors.is_empty() { tracing::info!("push about the server: devices that took it {}, did not take it {}: {}", r.sent, r.errors.len(), r.errors.join("; ")); }
    r.sent > 0
}
/// What a workflow has to say itself (flowrun.rs `notices`), by the switches of a request and of an error. True as of `server`: a device took it, or there
/// is nobody to tell.
pub(crate) async fn flow(app: &App, mut payload: Value) -> bool {
    let p = prefs(&app.store);
    if !(if payload.get("kind").and_then(|k| k.as_str()) == Some("flow_ask") { p.permission } else { p.error }) || subs(&app.store).is_empty() { return true }
    for (k, max) in [("title", 120), ("body", 500)] { let t = cut(payload.get(k).and_then(|t| t.as_str()).unwrap_or(""), max); payload[k] = json!(t); }
    #[cfg(test)]
    app.push.sent.lock().unwrap().push(payload.clone());
    go(app, &payload, false).await.sent > 0
}
/// A text for a push: secrets closed, and no longer than `max` characters.
fn cut(t: &str, max: usize) -> String { let t = crate::chanfmt::mask_secrets(t); if t.chars().count() > max { format!("{}…", t.chars().take(max - 1).collect::<String>()) } else { t } }
/// What a step "Send" says to the phone. The owner asked for it in the scheme: no switch, no budget, shown over an open app too. Err(None) — no
/// device takes notifications; Err(Some) — none took this one, and why.
pub(crate) async fn flow_send(app: &App, title: &str, text: &str, tag: &str, mut link: Value) -> std::result::Result<(), Option<String>> {
    if subs(&app.store).is_empty() { return Err(None) }
    for (k, v) in [("kind", json!("flow_send")), ("title", json!(cut(title, 80))), ("body", json!(cut(text, 500))), ("tag", json!(tag)), ("renotify", json!(true)), ("force", json!(true))] { link[k] = v; }
    #[cfg(test)]
    app.push.sent.lock().unwrap().push(link.clone());
    let r = go(app, &link, false).await;
    if r.sent > 0 { Ok(()) } else { Err(Some(r.errors.into_iter().next().unwrap_or_default())) }
}
/// Send the payloads one by one, to every device; nothing when there is none
async fn deliver(app: &App, payloads: Vec<Value>) {
    #[cfg(test)]
    app.push.sent.lock().unwrap().extend(payloads.iter().cloned());
    if payloads.is_empty() || subs(&app.store).is_empty() { return }
    // (by now, not once those before it have gone: a slow push service gives him the time to read)
    let told: Vec<bool> = payloads.iter().map(|p| crate::notesover::settled(app, p)).collect();
    for (p, told) in payloads.into_iter().zip(told) { let r = go(app, &p, told).await; if !r.errors.is_empty() { tracing::debug!("push: {}", r.errors.join("; ")); } }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use axum::routing::post;
    use axum::Router;
    use axum::http::HeaderMap;
    use bytes::Bytes;

    fn store() -> (Store, std::path::PathBuf) { let dir = std::env::temp_dir().join(format!("agents-push-{}-{}", std::process::id(), uuid::Uuid::new_v4())); (Store::open(&dir).unwrap(), dir) }

    /// Push service mock: remembers the headers and body size, answers with the given status
    /// per path
    pub(crate) async fn mock_push(seen: Arc<Mutex<Vec<(String, HashMap<String, String>, usize)>>>) -> String {
        let s2 = seen.clone();
        let handler = move |axum::extract::Path(code): axum::extract::Path<u16>, headers: HeaderMap, body: Bytes| { let seen = s2.clone(); async move {
            let h: HashMap<String, String> = headers.iter().map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string())).collect();
            seen.lock().unwrap().push((format!("/{code}"), h, body.len()));
            StatusCode::from_u16(code).unwrap()
        } };
        let app = Router::new().route("/push/{code}", post(handler));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        format!("http://{addr}/push")
    }
    /// An address nobody answers at: a port held and not listened on — one given back would be another test's in a moment, and that one
    /// answers. It is held while the socket lives.
    pub(crate) fn nobody() -> (tokio::net::TcpSocket, std::net::SocketAddr) { let s = tokio::net::TcpSocket::new_v4().unwrap(); s.bind("127.0.0.1:0".parse().unwrap()).unwrap(); let a = s.local_addr().unwrap(); (s, a) }
    /// A real subscription key pair (p256dh + auth), as the browser makes it
    pub(crate) fn fake_sub(endpoint: &str) -> SubscribeBody {
        let sk = p256::SecretKey::random(&mut rand_core::OsRng);
        let p256dh = B64URL.encode(sk.public_key().to_encoded_point(false).as_bytes());
        SubscribeBody { endpoint: endpoint.into(), keys: SubKeys { p256dh, auth: B64URL.encode([7u8; 16]) }, ua: "Chrome Android".into() }
    }

    #[test]
    fn vapid_keys_are_generated_once_and_persist() {
        let (s, dir) = store();
        let a = vapid(&s).unwrap(); let b = vapid(&s).unwrap();
        assert_eq!(a.public, b.public); assert_eq!(a.private, b.private);
        assert_eq!(B64URL.decode(&a.public).unwrap().len(), 65, "an uncompressed P-256 point"); assert_eq!(B64URL.decode(&a.private).unwrap().len(), 32);
        let pubv = public(&s).unwrap();
        assert_eq!(pubv["public_key"], a.public); assert_eq!(pubv["count"], 0); assert_eq!(pubv["prefs"]["permission"], true);
        assert!(pubv.get("private").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn subscriptions_upsert_and_remove() {
        let (s, dir) = store();
        assert_eq!(upsert(&s, fake_sub("https://push.example/a")).unwrap(), 1);
        assert_eq!(upsert(&s, fake_sub("https://push.example/a")).unwrap(), 1, "the same endpoint — a replacement, not a double");
        assert_eq!(upsert(&s, fake_sub("https://push.example/b")).unwrap(), 2);
        assert!(upsert(&s, SubscribeBody { endpoint: "http://plain.example/x".into(), keys: SubKeys { p256dh: "k".into(), auth: "a".into() }, ua: String::new() }).is_err());
        let pubv = public(&s).unwrap();
        assert_eq!(pubv["subscriptions"][0]["host"], "push.example"); assert!(pubv["subscriptions"][0].get("p256dh").is_none(), "the keys are not given out");
        assert_eq!(remove(&s, "https://push.example/a").unwrap(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn send_encrypts_signs_and_drops_gone_subscriptions() {
        let (s, dir) = store();
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&s, fake_sub(&format!("{base}/201"))).unwrap();
        upsert(&s, fake_sub(&format!("{base}/410"))).unwrap();
        upsert(&s, fake_sub(&format!("{base}/500"))).unwrap();
        let r = send(&reqwest::Client::new(), &s, &json!({ "kind": "permission", "title": "t", "body": "b" }), None).await;
        assert_eq!(r.sent, 1); assert_eq!(r.errors.len(), 2, "{:?}", r.errors);
        let got = seen.lock().unwrap().clone();
        let ok = got.iter().find(|g| g.0 == "/201").unwrap();
        assert_eq!(ok.1.get("content-encoding").map(String::as_str), Some("aes128gcm"));
        assert!(ok.1.get("authorization").map(|a| a.starts_with("vapid t=")).unwrap_or(false), "{:?}", ok.1.get("authorization"));
        assert_eq!(ok.1.get("ttl").map(String::as_str), Some("21600")); assert_eq!(ok.1.get("urgency").map(String::as_str), Some("high"));
        assert!(ok.2 > 40, "an encrypted body with the ece header");
        let left = subs(&s);
        assert_eq!(left.len(), 2, "410 takes the subscription off, 500 — only the count of failures");
        assert!(left.iter().all(|x| !x.endpoint.ends_with("/410")));
        assert_eq!(left.iter().find(|x| x.endpoint.ends_with("/500")).unwrap().fails, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A device that gives no answer at all: beside one that takes the same push it has a failure each time and leaves the list as any
    /// other does — each of its silences holds the pushes up for 15 s. With nobody taking the push it is the server that has no network,
    /// and a trial push to that device alone tells nothing of the network either: neither counts.
    #[tokio::test]
    async fn a_silent_device_leaves_the_list_only_when_others_are_reached() {
        let (s, dir) = store();
        let ((_held, silent), base) = (nobody(), mock_push(Default::default()).await);
        upsert(&s, fake_sub(&format!("http://{silent}/push/1"))).unwrap();
        let http = reqwest::Client::new();
        let push = async |only: Option<&str>| send(&http, &s, &json!({ "kind": "done" }), only).await.sent;
        let fails = || subs(&s).iter().map(|x| x.fails).collect::<Vec<_>>();
        for _ in 0..MAX_FAILS + 1 { assert_eq!(push(None).await, 0); }
        assert_eq!(fails(), [0], "no network");
        let phone = format!("{base}/201");
        upsert(&s, fake_sub(&phone)).unwrap();
        assert_eq!((push(Some(&format!("http://{silent}/push/1"))).await, push(Some(&phone)).await, fails()), (0, 1, vec![0, 0]), "to one of them");
        for n in 1..MAX_FAILS { assert_eq!((push(None).await, fails()), (1, vec![n, 0])); }
        assert_eq!(push(None).await, 1);
        assert_eq!(subs(&s).iter().map(|x| x.endpoint.clone()).collect::<Vec<_>>(), [phone]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A sending waits for its devices, up to 15 s each, and the list changes meanwhile: a phone registers itself, a device is removed,
    /// another sending has its own word of one. None of it is lost or comes back when the first one ends: it brings only what it learned.
    #[tokio::test]
    async fn what_changed_while_a_push_waited_is_kept() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let (came, gate) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
        let (c2, g2) = (came.clone(), gate.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let slow = format!("http://{}/push/slow", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, Router::new().fallback(move || { let (c, g) = (c2.clone(), g2.clone()); async move { c.notify_one(); g.notified().await; StatusCode::CREATED } })).await.unwrap(); });
        let base = mock_push(Default::default()).await;
        let (broken, old, phone) = (format!("{base}/500"), format!("{base}/201"), "https://push.example/phone".to_string());
        for e in [&slow, &broken, &old] { upsert(&app.store, fake_sub(e)).unwrap(); }
        let first = { let app = app.clone(); tokio::spawn(async move { send(&app.http, &app.store, &json!({ "kind": "done" }), None).await.sent }) };
        came.notified().await;
        upsert(&app.store, fake_sub(&phone)).unwrap();
        remove(&app.store, &old).unwrap();
        send(&app.http, &app.store, &json!({ "kind": "done" }), Some(&broken)).await;
        gate.notify_one();
        assert_eq!(first.await.unwrap(), 2);
        assert_eq!(subs(&app.store).iter().map(|x| (x.endpoint.clone(), x.last_ok > 0, x.fails)).collect::<Vec<_>>(), [(slow, true, 0), (broken, false, 2), (phone, false, 0)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn blocked_scopes_follow_the_composer_arithmetic() {
        let limits = vec![json!({ "scope": "total", "per_day": 10.0, "action": "stop" }), json!({ "scope": "alpha", "per_day": 1.0, "action": "stop" }), json!({ "scope": "beta", "per_day": 1.0, "action": "warn" }), json!({ "scope": "gamma", "per_day": 0, "action": "stop" })];
        let projects = vec![json!({ "name": "alpha", "cost_today": 1.5 }), json!({ "name": "beta", "cost_today": 5.0 }), json!({ "name": "gamma", "cost_today": 9.0 })];
        let b = blocked_scopes(&limits, &projects, &json!({ "cost_usd": 4.0 }));
        assert_eq!(b, vec![("alpha".to_string(), 1.5, 1.0)], "warn and a limit that is off do not block, total is under the limit");
    }

    #[test]
    fn request_line_shapes() {
        assert_eq!(request_line("Bash", &json!({ "command": "rm -rf build\n&& npm run build" })), "Bash: rm -rf build && npm run build");
        assert_eq!(request_line("Edit", &json!({ "file_path": "/w/src/a.rs", "old_string": "x" })), "Edit: /w/src/a.rs");
        assert_eq!(request_line("Edit", &json!({ "path": "/w/src/a.rs" })), "Edit: /w/src/a.rs");
        assert_eq!(request_line("Edit", &json!({ "file_path": "/w/src/a.rs", "changes": ["/w/src/a.rs", "/w/b.rs", "/w/c.rs"] })), "Edit: /w/src/a.rs (and 2 more)");
        assert_eq!(request_line("WebFetch", &json!({ "url": "https://x", "description": "fetch docs" })), "WebFetch: fetch docs");
        assert_eq!(request_line("AskUserQuestion", &json!({})), "a question to the owner");
        assert!(request_line("Bash", &json!({ "command": "a".repeat(300) })).chars().count() <= 120);
    }

    /// A question of the agent and its plan can only be opened from a push: with "allow" under them a question goes back with no answer and
    /// a plan is approved unseen. The push shows the question itself — one line, cut, its secrets closed, how many more there are —; who it
    /// is for, the lane and the hurry stay those of a request for a decision. Another request has its two buttons as before.
    #[tokio::test]
    async fn a_question_and_a_plan_can_only_be_opened_from_a_push() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let (today, projects) = (json!({ "cost_usd": 0.0 }), vec![json!({ "name": "ws", "sessions": [] })]);
        let asks = |rid: &str, tool: &str, input: Value| json!({ "waiting": [{ "project": "ws", "session": { "id": "s1", "title": "Fix the login" }, "pending": [{ "request_id": rid, "tool_name": tool, "input": input }] }] });
        on_snapshot(&app, &projects, &today, &json!({})).await;
        let open = json!([{ "action": "open", "title": "Open" }]);
        let payload = |rid: &str, title: &str, body: &str, actions: Value| json!({ "kind": "permission", "title": title, "body": body, "project": "ws", "id": "s1", "request_id": rid, "tag": "perm-s1", "renotify": true, "url": "/agents/?open=ws/s1", "actions": actions, "badge": 1 });
        let last = || app.push.sent.lock().unwrap().last().unwrap().clone();
        let q = |t: &str| json!({ "question": t, "header": "Layout", "options": [{ "label": "A" }, { "label": "B" }] });
        on_snapshot(&app, &projects, &today, &asks("r1", "AskUserQuestion", json!({ "questions": [q("Which layout\nto take?"), q("And the colour?"), q("And the font?")] }))).await;
        assert_eq!(last(), payload("r1", "A question for you: Fix the login", "Which layout to take? (and 2 more)", open.clone()));
        on_snapshot(&app, &projects, &today, &asks("r2", "AskUserQuestion", json!({ "questions": [q(&format!("Take the key sk-ant-api03-{}? {}", "A".repeat(40), "ñ".repeat(400)))] }))).await;
        let body = last()["body"].as_str().unwrap().to_string();
        assert!(body.starts_with("Take the key “hidden”? ñññ") && body.chars().count() == 140 && body.ends_with('…'), "{body}");
        on_snapshot(&app, &projects, &today, &asks("r3", "AskUserQuestion", json!({ "questions": [] }))).await;
        assert_eq!(last(), payload("r3", "A question for you: Fix the login", "open it to answer", open.clone()));
        on_snapshot(&app, &projects, &today, &asks("r4", "ExitPlanMode", json!({ "plan": "# Plan\n\n1. Delete the prod", "planFilePath": "/x/plan.md" }))).await;
        assert_eq!(last(), payload("r4", "A plan is waiting for a decision: Fix the login", "open it to read and decide", open));
        on_snapshot(&app, &projects, &today, &asks("r5", "Bash", json!({ "command": "make" }))).await;
        assert_eq!(last(), payload("r5", "Fix the login is waiting for a decision", "Bash: make", json!([{ "action": "allow", "title": "Allow" }, { "action": "deny", "title": "Deny" }])));
        assert_eq!(urgencies(&seen), vec!["high"; 5]);
        assert_eq!(app.push.budgets.lock().unwrap().per["ws"].rest.free, PUSH_BURST, "none of them took a slot of the turns");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// "Allow" stands in a push only under a request that is seen whole there: a command of one line, with nothing of it closed. Under a longer one, a change of
    /// files, a way out of the sandbox — "Open" and "Deny"; one whose contents are not known says to open the app. The records are the adapter's (acp.rs, codex.rs),
    /// and those of an older adapter: an engine's choices alone, a change of Codex without its lines.
    #[tokio::test]
    async fn a_push_offers_to_allow_only_what_it_shows_whole() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let (today, projects) = (json!({ "cost_usd": 0.0 }), vec![json!({ "name": "ws", "sessions": [] })]);
        on_snapshot(&app, &projects, &today, &json!({})).await;
        let choices = json!([{ "optionId": "y", "kind": "allow_once" }]);
        let long = format!("npm test -- {}", "--flag ".repeat(20));
        let out = "Leaving the sandbox: this call will run without its limits — with the network and writing anywhere";
        const UNSEEN: &str = "what exactly cannot be seen from here: open the app";
        let cases = [
            ("a command", json!({ "tool_name": "Bash", "kind": "claude", "input": { "command": "npm test", "description": "Run the tests" } }), true, "Bash: npm test".to_string()),
            ("a command of an engine over ACP", json!({ "tool_name": "Bash", "kind": "acp", "input": { "command": "make", "title": "make" }, "options": choices }), true, "Bash: make".into()),
            ("a long command", json!({ "tool_name": "Bash", "kind": "claude", "input": { "command": long } }), false, format!("{}…", format!("Bash: {}", long.trim()).chars().take(119).collect::<String>())),
            ("two commands", json!({ "tool_name": "Bash", "kind": "claude", "input": { "command": "make\nrm -rf /" } }), false, "Bash: make rm -rf /".into()),
            ("a command with a key", json!({ "tool_name": "Bash", "kind": "claude", "input": { "command": "deploy --token glpat-INVENTEDINVENTED00" } }), false, "Bash: deploy --token “hidden”".into()),
            ("a command written backwards", json!({ "tool_name": "Bash", "kind": "claude", "input": { "command": "echo \u{202E}abc" } }), false, "Bash: echo \u{202E}abc".into()),
            ("a command the title stands for", json!({ "tool_name": "Bash", "kind": "acp", "input": { "command": "Run the tests", "title": "Run the tests" }, "cut": true }), false, "Bash: Run the tests".into()),
            ("a way out of the sandbox", json!({ "tool_name": "Bash", "kind": "acp", "input": { "command": "make" }, "title": out, "reason": "The agent's explanation: network" }), false, "Bash: make".into()),
            ("a change of files", json!({ "tool_name": "Edit", "kind": "codex_file", "input": { "file_path": "/w/a.rs", "changes": ["/w/a.rs", "/w/b.rs"], "diff": "--- /w/a.rs\n+ x\n--- /w/b.rs\n+ y" } }), false, "Edit: /w/a.rs (and 1 more)".into()),
            ("… of Claude Code", json!({ "tool_name": "Write", "kind": "claude", "input": { "file_path": "/w/a.md", "content": "x" } }), false, "Write: /w/a.md".into()),
            ("Codex before: no lines", json!({ "tool_name": "Edit", "kind": "codex_file", "input": { "file_path": null, "reason": null } }), false, format!("Edit — {UNSEEN}")),
            ("… with a place", json!({ "tool_name": "Edit", "kind": "codex_file", "input": { "file_path": "/w/src", "reason": "x" } }), false, format!("Edit: /w/src — {UNSEEN}")),
            ("ACP before: the choices alone", json!({ "tool_name": "Bash", "kind": "acp", "input": { "options": choices } }), false, format!("Bash — {UNSEEN}")),
            ("… of an edit", json!({ "tool_name": "Edit", "kind": "acp", "input": { "options": choices } }), false, format!("Edit — {UNSEEN}")),
            ("a title alone", json!({ "tool_name": "Tool", "kind": "acp", "input": { "title": "Deploy" }, "cut": true, "options": choices }), false, format!("Tool — {UNSEEN}")),
        ];
        for (n, (what, record, allow, body)) in cases.into_iter().enumerate() {
            let mut p = record; p["request_id"] = json!(format!("r{n}"));
            // (more of them at once than a workspace may send in a row)
            *app.push.budgets.lock().unwrap() = Budgets::default();
            on_snapshot(&app, &projects, &today, &json!({ "waiting": [{ "project": "ws", "session": { "id": "s1", "title": "Build" }, "pending": [p] }] })).await;
            let sent = app.push.sent.lock().unwrap().last().unwrap().clone();
            let first = if allow { json!({ "action": "allow", "title": "Allow" }) } else { json!({ "action": "open", "title": "Open" }) };
            assert_eq!((sent["title"].as_str(), sent["body"].as_str(), sent["actions"].clone(), sent["request_id"].clone()), (Some("Build is waiting for a decision"), Some(body.as_str()), json!([first, { "action": "deny", "title": "Deny" }]), json!(format!("r{n}"))), "{what}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner stops a turn in the app, and the phone said "the answer is ready" with the words of the answer before it. An answer is told when the record has counted one (`answers`): a stopped
    /// turn moves the count of the ends alone. The count may come a look later than the end does, and is told then — once.
    #[tokio::test]
    async fn a_turn_that_was_stopped_is_no_answer() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let (no, broke, cut, beside) = (json!({}), json!({ "failed": "Overloaded" }), json!({ "cut_by": "restart" }), json!({ "background": 2 }));
        // (what the chat is doing, the ends of its turns, its answers, what else its record says; what is told at each look after the first)
        let cases: Vec<(&str, Vec<(&str, u64, u64, &Value)>, Vec<&str>)> = vec![
            ("stopped; the next one answers", vec![("working", 4, 3, &no), ("idle", 5, 3, &no), ("idle", 5, 3, &no), ("working", 5, 3, &no), ("idle", 6, 4, &no), ("idle", 6, 4, &no)], vec!["", "", "", "done", ""]),
            ("the count comes a look later", vec![("working", 4, 3, &no), ("idle", 5, 3, &no), ("idle", 5, 4, &no), ("idle", 5, 4, &no)], vec!["", "done", ""]),
            ("… of a turn that broke", vec![("working", 4, 3, &no), ("idle", 5, 3, &broke), ("idle", 5, 4, &broke), ("idle", 5, 4, &broke)], vec!["", "error", ""]),
            ("… of a worker let go at once", vec![("working", 4, 3, &no), ("idle", 5, 3, &no), ("exited", 5, 4, &no), ("exited", 5, 4, &no)], vec!["", "done", ""]),
            ("stopped, and what waited in the queue began at once", vec![("working", 4, 3, &no), ("working", 5, 3, &no), ("idle", 6, 4, &no)], vec!["", "done"]),
            ("answered, and the next one, which began at once, stopped", vec![("working", 4, 3, &no), ("working", 5, 4, &no), ("idle", 6, 4, &no)], vec!["done", ""]),
            ("stopped with its process", vec![("working", 4, 3, &no), ("exited", 5, 3, &no)], vec![""]),
            ("it failed", vec![("working", 4, 3, &no), ("error", 5, 4, &no), ("error", 5, 4, &no)], vec!["error", ""]),
            ("a restart of the adapter took its helpers along", vec![("idle", 4, 3, &beside), ("exited", 0, 4, &no), ("starting", 0, 4, &no), ("idle", 0, 4, &cut), ("idle", 0, 4, &cut)], vec!["", "", "error", ""]),
        ];
        for (what, looks, told) in cases {
            (*app.push.seen.lock().unwrap(), *app.push.budgets.lock().unwrap()) = (None, Budgets::default());
            let mut got = vec![];
            for (st, ends, n, more) in looks {
                let mut s = json!({ "id": "c1", "status": st, "title": "Build", "last_text": "The answer before.", "loud_ends": ends, "answers": { "n": n, "seq": 10 * n, "at": 1 } });
                for (k, v) in more.as_object().unwrap() { s[k] = v.clone(); }
                on_snapshot(&app, &[json!({ "name": "ws", "sessions": [s] })], &json!({ "cost_usd": 0.0 }), &json!({})).await;
                got.push(app.push.sent.lock().unwrap().drain(..).map(|p| p["kind"].as_str().unwrap().to_string()).collect::<Vec<_>>().join(" "));
            }
            assert_eq!((got[0].as_str(), got[1..].to_vec()), ("", told.iter().map(|t| t.to_string()).collect()), "{what}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The end of a turn that broke (`failed` of the record) is told as broken, with the reason — in one line, its secrets closed; "the engine gave no reason —
    /// open the chat" when it is not known — and not as an answer with the words of the turn before. It goes by the switch of the errors or by that of the
    /// finished turns; a record a limit holds is told nothing of it: it goes on by itself, or its end has a push of its own. An end with no such word, an adapter
    /// of before included, is an answer as before.
    #[tokio::test]
    async fn a_turn_that_broke_is_told_as_broken() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let (today, inbox) = (json!({ "cost_usd": 0.0 }), json!({}));
        let frame = |st: &str, loud: u64, more: Value| { let mut s = json!({ "id": "c1", "status": st, "title": "Login", "last_text": "Done: the tests are green.", "loud_ends": loud }); for (k, v) in more.as_object().unwrap() { s[k] = v.clone(); } vec![json!({ "name": "ws", "sessions": [s] })] };
        let sent = |app: &App| app.push.sent.lock().unwrap().drain(..).map(|p| format!("{} | {} | {} | {}", p["kind"].as_str().unwrap(), p["title"].as_str().unwrap(), p["body"].as_str().unwrap(), p["tag"].as_str().unwrap())).collect::<Vec<_>>();
        let n = std::cell::Cell::new(5u64);
        let turn = async |more: Value| { on_snapshot(&app, &frame("working", n.get(), json!({})), &today, &inbox).await; n.set(n.get() + 1); on_snapshot(&app, &frame("idle", n.get(), more), &today, &inbox).await; sent(&app) };
        let broken = |why: &str| vec![format!("error | Login: the turn was cut off | {why} | err-c1")];
        assert_eq!(turn(json!({ "failed": "unexpected status 401 Unauthorized:\nkey sk-proj-INVENTEDINVENTEDINVENTED" })).await, broken("unexpected status 401 Unauthorized: key “hidden”"));
        assert_eq!(turn(json!({ "failed": "" })).await, broken("the engine did not name the reason — open the chat"));
        assert_eq!(turn(json!({ "failed": "You've hit your limit", "limit_until": 1_797_000_000_000u64 })).await, Vec::<String>::new(), "held by a limit");
        assert_eq!(turn(json!({})).await, ["done | Login: the answer is ready | Done: the tests are green. | done-c1"]);
        // the next turn began at once: told at the frame inside it, once
        on_snapshot(&app, &frame("working", n.get(), json!({})), &today, &inbox).await;
        on_snapshot(&app, &frame("working", n.get() + 1, json!({ "failed": "Overloaded" })), &today, &inbox).await;
        assert_eq!(sent(&app), broken("Overloaded"));
        on_snapshot(&app, &frame("idle", n.get() + 1, json!({ "failed": "Overloaded" })), &today, &inbox).await;
        assert_eq!(sent(&app), Vec::<String>::new());
        n.set(n.get() + 1);
        // … or its end takes the chat to another engine: the frame finds the former process gone, or the next engine being started. One that goes
        // nowhere and is started anew says nothing here
        *app.push.budgets.lock().unwrap() = Budgets::default();
        for (found, goes) in [("starting", true), ("exited", true), ("starting", false)] {
            on_snapshot(&app, &frame("working", n.get(), if goes { json!({ "engine_next": { "agent": "codex", "at": 1 } }) } else { json!({}) }), &today, &inbox).await;
            n.set(n.get() + 1);
            on_snapshot(&app, &frame(found, n.get(), json!({})), &today, &inbox).await;
            assert_eq!(sent(&app), if goes { vec!["done | Login: the answer is ready | Done: the tests are green. | done-c1".to_string()] } else { vec![] }, "{found}, {goes}");
            for st in ["starting", "working"] { on_snapshot(&app, &frame(st, n.get(), json!({})), &today, &inbox).await; }
            assert_eq!(sent(&app), Vec::<String>::new(), "once");
        }
        // … or a restart of the adapter cut it: the chat comes back at rest, its count of ends begins anew — no answer is told of, and the cut is told of once,
        // whatever the hub saw on the way and however often the adapter is restarted before something is said again
        let cut = json!({ "cut_by": "restart" });
        for on_the_way in [vec![], vec![("exited", json!({})), ("starting", json!({}))]] {
            *app.push.budgets.lock().unwrap() = Budgets::default();
            on_snapshot(&app, &frame("working", n.get(), json!({})), &today, &inbox).await;
            for (st, more) in &on_the_way { on_snapshot(&app, &frame(st, 0, more.clone()), &today, &inbox).await; }
            on_snapshot(&app, &frame("idle", 0, cut.clone()), &today, &inbox).await;
            assert_eq!(sent(&app), broken("a restart interrupted the answer — open the chat to go on"), "{on_the_way:?}");
            for (st, more) in [("idle", cut.clone()), ("exited", json!({})), ("starting", json!({})), ("idle", cut.clone())] { on_snapshot(&app, &frame(st, 0, more), &today, &inbox).await; }
            assert_eq!(sent(&app), Vec::<String>::new(), "once");
        }
        on_snapshot(&app, &frame("working", 0, json!({})), &today, &inbox).await;
        n.set(0);
        // the switches: either lets a broken turn through, an answer goes by its own alone
        for (prefs, failed, done) in [(json!({ "done": false }), 1, 0), (json!({ "error": false }), 1, 1), (json!({ "done": false, "error": false }), 0, 0)] {
            app.store.put_kv(KV_PREFS, &prefs).unwrap();
            // (the project's burst is spent by now)
            *app.push.budgets.lock().unwrap() = Budgets::default();
            assert_eq!((turn(json!({ "failed": "x" })).await.len(), turn(json!({})).await.len()), (failed, done), "{prefs}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Whose turn a restart has cut is told by where the chat was when its adapter went. On the day the release is put in every adapter begins to say `cut_by`,
    /// and says it of each chat whose last turn some restart of weeks ago has cut, for its journal has that: such a chat stood at rest, and nothing has happened
    /// in it. And a look that finds the workspace away in between — the core asks its adapter while that one is being replaced — forgets nobody who was at work.
    #[tokio::test]
    async fn a_restart_is_told_of_the_chats_it_has_cut_and_of_no_other() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let (today, inbox) = (json!({ "cost_usd": 0.0 }), json!({}));
        let frame = |st: &str, more: Value| { let mut s = json!({ "id": "c1", "status": st, "title": "Login", "last_text": "Looking.", "loud_ends": 0 }); for (k, v) in more.as_object().unwrap() { s[k] = v.clone(); } vec![json!({ "name": "ws", "reachable": true, "sessions": [s] })] };
        let away = vec![json!({ "name": "ws", "reachable": false, "sessions": [] })];
        let sent = |app: &App| app.push.sent.lock().unwrap().drain(..).map(|p| p["title"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let cut = json!({ "cut_by": "restart" });
        // (an adapter of before does not know the word)
        for f in [frame("idle", json!({})), frame("exited", json!({})), frame("starting", json!({})), frame("idle", cut.clone())] { on_snapshot(&app, &f, &today, &inbox).await; }
        assert_eq!(sent(&app), Vec::<String>::new(), "it stood at rest");
        for f in [frame("working", json!({})), away, frame("exited", json!({})), frame("starting", json!({})), frame("idle", cut.clone())] { on_snapshot(&app, &f, &today, &inbox).await; }
        assert_eq!(sent(&app), ["Login: the turn was cut off"], "it was at work");
        for f in [frame("exited", json!({})), frame("starting", json!({})), frame("idle", cut.clone())] { on_snapshot(&app, &f, &today, &inbox).await; }
        assert_eq!(sent(&app), Vec::<String>::new(), "once, whatever restarts come after");
        // its helpers were at work, and what they were to bring does not come
        for f in [frame("idle", json!({ "background": 2 })), frame("exited", json!({})), frame("idle", cut.clone())] { on_snapshot(&app, &f, &today, &inbox).await; }
        assert_eq!(sent(&app), ["Login: the turn was cut off"]);
        // it goes on by itself — a bot, a chat with messages in its queue —, and the hub was away for the whole of the restart: the count of its ends has begun anew, which is no answer
        for f in [frame("working", json!({ "loud_ends": 5 })), frame("working", json!({ "loud_ends": 0 }))] { on_snapshot(&app, &f, &today, &inbox).await; }
        assert_eq!(sent(&app), Vec::<String>::new(), "nothing has ended");
        on_snapshot(&app, &frame("idle", json!({ "loud_ends": 1 })), &today, &inbox).await;
        assert_eq!(sent(&app), ["Login: the answer is ready"], "now it has");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Keys that do not read are an error and stay as they are: a new pair in their place would leave every device subscribed under the old
    /// one, deaf without a word. The devices and the switches are made anew: the phone registers itself at the next opening of the app —
    /// strictness there would keep it deaf until a repair by hand.
    #[test]
    fn unreadable_keys_stay_and_unreadable_devices_heal() {
        let (s, dir) = store();
        let good = vapid(&s).unwrap();
        for text in ["{\"public\": \"BINVENTED", "{\"public\": 7}", "{\"public\": \"\", \"private\": \"\"}"] {
            s.put_text(KV_VAPID, text);
            let e = format!("{:#}", public(&s).unwrap_err());
            assert_eq!(e, "the record push.vapid in the storage cannot be read — it is left as it is, the changes were not accepted");
            assert_eq!(s.kv_text(KV_VAPID).as_deref(), Some(text));
        }
        s.put_kv(KV_VAPID, &serde_json::to_value(&good).unwrap()).unwrap();
        for text in ["[{\"endpoint\"", "[{\"endpoint\": \"https://push.example/a\", \"p256dh\": 1}]"] {
            s.put_text(KV_SUBS, text);
            assert_eq!(public(&s).unwrap()["count"], 0, "the app sees that it is not registered");
            assert_eq!(upsert(&s, fake_sub("https://push.example/phone")).unwrap(), 1, "… and registers itself");
        }
        s.put_text(KV_PREFS, "{\"permission\": \"no\"}");
        assert_eq!(prefs(&s), Prefs::default());
        // the switch of the server's troubles: on in the prefs of before
        s.put_kv(KV_PREFS, &json!({ "memory": false })).unwrap();
        assert_eq!((prefs(&s).server, prefs(&s).memory, public(&s).unwrap()["prefs"]["server"].clone()), (true, false, json!(true)));
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---------- the budgets of the projects ----------

    /// A finished turn, as on_snapshot makes it
    fn done(project: &str, i: usize) -> Value {
        json!({ "kind": "done", "title": format!("Chat {i}: the answer is ready"), "body": "the turn has ended", "project": project, "id": format!("s{i}"), "tag": format!("done-s{i}"), "url": format!("/agents/?open={project}/s{i}"), "badge": 0 })
    }
    /// A request for a decision, as on_snapshot makes it
    fn asked(project: &str, i: usize) -> Value {
        json!({ "kind": "permission", "title": format!("Chat {i} is waiting for a decision"), "body": "Bash: make", "project": project, "id": format!("s{i}"), "request_id": format!("r{i}"), "tag": format!("perm-s{i}"), "renotify": true, "badge": 1 })
    }
    fn known<'a>(names: &[&'a str]) -> HashSet<&'a str> { names.iter().copied().collect() }

    /// A workspace flipping 200 conversations at once reaches the owner as PUSH_BURST pushes, then one summary a slot,
    /// the count starting again after each; the other project's push of the same moment goes out as it came, and a flood
    /// that goes on for minutes still costs one push a slot.
    #[test]
    fn a_flood_in_one_project_is_folded_slot_by_slot() {
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        let k = known(&["loud", "calm"]);
        let mut b = Budgets::default();
        let mut batch: Vec<Value> = (0..200).map(|i| done("loud", i)).collect();
        batch.insert(100, done("calm", 7));
        let (go, later) = b.admit(&k, batch.clone(), t0);
        let mut expect = batch[..5].to_vec(); expect.push(done("calm", 7));
        assert_eq!(go, expect, "five of the flood as they came, and the calm project's push unchanged");
        assert_eq!(later, vec![("loud".to_string(), Lane::Rest, s(30))]);
        // more of it before the slot opens: counted, no second summary armed; the calm project is not held
        let (go, later) = b.admit(&k, (200..210).map(|i| done("loud", i)).chain([done("calm", 8)]).collect(), s(29));
        assert_eq!((go, later), (vec![done("calm", 8)], vec![]));
        let sum = b.flush("loud", Lane::Rest, s(30), s(30)).unwrap();
        assert_eq!((sum["title"].as_str().unwrap(), sum["body"].as_str().unwrap()), ("loud: 205 more events", "answers: 205 — the details are in Inbox"));
        assert_eq!((sum["project"].as_str(), sum["tag"].as_str(), sum["url"].as_str()), (Some("loud"), Some("more-loud"), Some("/agents/?section=inbox")));
        assert_eq!(b.flush("loud", Lane::Rest, s(30), s(30)), None, "sent once");
        // the count started again: the next summary tells only what came after
        let (go, later) = b.admit(&k, vec![done("loud", 1), done("loud", 2)], s(31));
        assert_eq!((go, later), (vec![], vec![("loud".to_string(), Lane::Rest, s(60))]));
        let sum = b.flush("loud", Lane::Rest, s(60), s(60)).unwrap();
        assert_eq!((sum["title"].as_str().unwrap(), sum["body"].as_str().unwrap()), ("loud: 2 more events", "answers: 2 — the details are in Inbox"));
        // the flood goes on: 200 transitions every second for five minutes, the summary task played by hand
        let (mut sent, mut due) = (0, None::<Instant>);
        for t in 61..=360 {
            if let Some(at) = due.filter(|at| *at <= s(t)) { sent += b.flush("loud", Lane::Rest, at, s(t)).iter().count(); due = None; }
            let (go, later) = b.admit(&k, (0..200).map(|i| done("loud", i)).collect(), s(t));
            sent += go.len();
            if let Some((_, _, at)) = later.into_iter().next() { due = Some(at); }
        }
        assert_eq!(sent, 10, "one summary a slot: at 90, 120, …, 360 s");
    }

    /// A bot's question is a request for a decision (it goes by that switch): it takes the requests' lane — a burst of finished
    /// turns takes none of its slots — and wakes the device; a flood of questions is held on the requests' own slots, and
    /// their summary leads with them and wakes it too.
    #[test]
    fn a_question_of_a_bot_takes_the_lane_of_the_requests() {
        let t0 = Instant::now();
        let k = known(&["ws"]);
        let mut b = Budgets::default();
        assert_eq!(b.admit(&k, (0..5).map(|i| done("ws", i)).collect(), t0).0.len(), PUSH_BURST as usize, "the burst of the finished turns spent");
        let ask = |n: u64| json!({ "kind": "ask", "title": "Pilot is asking", "body": "Deploy now?", "project": "ws", "id": "c1", "tag": format!("ask-a1b2c3d4e5f6-{n}"), "url": format!("/agents/?open=ws/c1&item={n}") });
        let (go, later) = b.admit(&k, vec![ask(1)], t0);
        assert_eq!((&go, later), (&vec![ask(1)], vec![]), "at once, past the burst of the turns");
        assert_eq!(urgency(&go[0]), Urgency::High, "it wakes the device");
        // a flood of questions is held on the requests' own slots, and their summary leads with them and wakes the device
        let (go, later) = b.admit(&k, (2..2 + PUSH_BURST as u64 + 3).map(ask).collect(), t0);
        assert_eq!((go.len(), later.len(), later[0].1), (PUSH_BURST as usize - 1, 1, Lane::Asked));
        let sum = b.flush("ws", Lane::Asked, later[0].2, later[0].2).unwrap();
        assert_eq!((sum["asked"].as_u64(), sum["title"].as_str(), urgency(&sum)), (Some(4), Some("ws: waiting for a decision — 4"), Urgency::High));
    }

    /// A request for a decision has slots of its own: with the burst of a project spent on finished turns in the same
    /// instant it still goes at once, as its own push that wakes the device.
    #[test]
    fn a_request_goes_at_once_after_a_burst_of_turns() {
        let t0 = Instant::now();
        let k = known(&["ws"]);
        let mut b = Budgets::default();
        assert_eq!(b.admit(&k, (0..5).map(|i| done("ws", i)).collect(), t0).0.len(), PUSH_BURST as usize, "the burst spent");
        let (go, later) = b.admit(&k, vec![asked("ws", 90)], t0);
        assert_eq!((&go, later), (&vec![asked("ws", 90)], vec![]), "at once");
        assert_eq!(urgency(&go[0]), Urgency::High);
    }

    /// 200 finished turns, then a request: the turns past the burst are folded, the request is not among them — it went
    /// at once — and the summary of the turns wakes nothing.
    #[test]
    fn a_request_after_200_turns_is_not_in_their_summary() {
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        let k = known(&["ws"]);
        let mut b = Budgets::default();
        let (go, later) = b.admit(&k, (0..200).map(|i| done("ws", i)).collect(), t0);
        assert_eq!((go.len(), later), (PUSH_BURST as usize, vec![("ws".to_string(), Lane::Rest, s(30))]));
        let (go, _) = b.admit(&k, vec![done("ws", 200), asked("ws", 91)], s(1));
        let sum = b.flush("ws", Lane::Rest, s(30), s(30)).unwrap();
        assert_eq!((sum["title"].as_str().unwrap(), sum["body"].as_str().unwrap(), sum["asked"].as_u64(), sum["tag"].as_str()),
            ("ws: 196 more events", "answers: 196 — the details are in Inbox", Some(0), Some("more-ws")), "the request is not among the folded");
        assert_eq!(urgency(&sum), Urgency::Normal, "a summary of finished turns only");
        assert_eq!(go, vec![asked("ws", 91)], "it went at once");
    }

    /// Made-up requests are held all the same, on their own slots: 20 at once are PUSH_BURST pushes and one summary when
    /// the slot opens, which leads with the requests, tells what else the project folded meanwhile and wakes the device;
    /// the turns of the project are not held behind the requests, the other project is held by neither, and a flood of
    /// requests going on for minutes costs one push a slot.
    #[test]
    fn a_flood_of_requests_is_folded_into_a_summary_that_wakes_the_device() {
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        let k = known(&["ws", "calm"]);
        let mut b = Budgets::default();
        let (go, later) = b.admit(&k, (0..20).map(|i| asked("ws", i)).collect(), t0);
        assert_eq!((go, later), ((0..5).map(|i| asked("ws", i)).collect::<Vec<_>>(), vec![("ws".to_string(), Lane::Asked, s(30))]));
        let (go, later) = b.admit(&k, vec![done("ws", 50), asked("calm", 1), done("calm", 2)], s(1));
        assert_eq!((go, later), (vec![done("ws", 50), asked("calm", 1), done("calm", 2)], vec![]), "neither the turns nor the other project wait");
        // the turns of the project overflow their own slots meanwhile: they go along with the requests' summary
        let (go, later) = b.admit(&k, (51..61).map(|i| done("ws", i)).collect(), s(2));
        assert_eq!((go.len(), later), (4, vec![("ws".to_string(), Lane::Rest, s(31))]));
        let sum = b.flush("ws", Lane::Asked, s(30), s(30)).unwrap();
        assert_eq!((sum["title"].as_str().unwrap(), sum["body"].as_str().unwrap(), sum["asked"].as_u64(), sum["tag"].as_str()),
            ("ws: waiting for a decision — 15", "answers: 6 — the details are in Inbox", Some(15), Some("asked-ws")));
        assert_eq!(urgency(&sum), Urgency::High);
        assert_eq!(b.flush("ws", Lane::Rest, s(31), s(31)), None, "told already");
        // requests alone: the body has nothing else to tell
        let (go, later) = b.admit(&k, vec![asked("ws", 70), asked("ws", 71)], s(32));
        assert_eq!((go, later), (vec![], vec![("ws".to_string(), Lane::Asked, s(60))]));
        let sum = b.flush("ws", Lane::Asked, s(60), s(60)).unwrap();
        assert_eq!((sum["title"].as_str().unwrap(), sum["body"].as_str().unwrap()), ("ws: waiting for a decision — 2", "the details are in Inbox"));
        assert_eq!(urgency(&sum), Urgency::High);
        // the flood goes on: 200 new requests every second for five minutes, the summary task played by hand
        let (mut sent, mut due) = (0, None::<Instant>);
        for t in 61..=360 {
            if let Some(at) = due.filter(|at| *at <= s(t)) { sent += b.flush("ws", Lane::Asked, at, s(t)).iter().count(); due = None; }
            let (go, later) = b.admit(&k, (0..200).map(|i| asked("ws", 1000 * t as usize + i)).collect(), s(t));
            sent += go.len();
            if let Some((_, _, at)) = later.into_iter().next() { due = Some(at); }
        }
        assert_eq!(sent, 10, "one summary a slot: at 90, 120, …, 360 s");
    }

    /// One small record per project the service knows: thousands of conversations a workspace makes up stay one record,
    /// a payload naming a project the service does not know makes none (and is not sent), a payload of no project (a
    /// spending limit) is not counted, and a project gone from the list is forgotten with its summary.
    #[test]
    fn the_budgets_hold_only_the_known_projects() {
        let t0 = Instant::now();
        let k = known(&["ws", "calm"]);
        let mut b = Budgets::default();
        let made_up: Vec<Value> = (0..2000).map(|i| done("ws", i)).chain((0..2000).map(|i| done(&format!("ghost{i}"), i))).collect();
        let (go, later) = b.admit(&k, made_up, t0);
        assert_eq!((go.len(), later.len(), b.per.len()), (PUSH_BURST as usize, 1, 1));
        let limit = json!({ "kind": "limit", "title": "The daily limit is used up", "body": "in total: $10.00 of $10.00 in 24 h — new turns are stopped", "tag": "limit-total", "url": "/agents/?section=models" });
        assert_eq!(b.admit(&k, vec![limit.clone(); 20], t0).0, vec![limit; 20]);
        assert_eq!(b.per.len(), 1);
        b.admit(&k, vec![done("calm", 0)], t0);
        assert_eq!(b.per.len(), 2);
        b.admit(&known(&["calm"]), vec![], t0 + Duration::from_secs(1));
        assert_eq!(b.per.keys().collect::<Vec<_>>(), ["calm"]);
        assert_eq!(b.flush("ws", Lane::Rest, t0 + PUSH_SLOT, t0 + PUSH_SLOT), None, "the summary of a project gone is not sent");
    }

    /// The projects of a snapshot: 200 conversations in "loud", one in "calm", all in the status `st`
    fn flood(st: &str) -> Vec<Value> {
        vec![json!({ "name": "loud", "sessions": (0..200).map(|i| json!({ "id": format!("s{i}"), "status": st, "title": format!("Chat {i}") })).collect::<Vec<_>>() }),
             json!({ "name": "calm", "sessions": [{ "id": "c1", "status": st, "title": "The quiet one" }] })]
    }

    /// End to end, from two snapshots to the push service: 200 conversations of one project finishing their turns at once
    /// reach the device as five pushes, the other project's one as one more, and the summary as one when its slot opens.
    #[tokio::test]
    async fn on_snapshot_folds_a_flood_on_the_way_to_the_devices() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let (today, inbox) = (json!({ "cost_usd": 0.0 }), json!({}));
        on_snapshot(&app, &flood("working"), &today, &inbox).await;
        let t = Instant::now();
        on_snapshot(&app, &flood("idle"), &today, &inbox).await;
        assert_eq!(seen.lock().unwrap().len(), 6);
        let at = app.push.budgets.lock().unwrap().per["loud"].rest.armed.unwrap();
        assert!(at >= t + PUSH_SLOT && at <= Instant::now() + PUSH_SLOT);
        summary_due(&app, "loud", Lane::Rest, at, at).await;
        assert_eq!(seen.lock().unwrap().len(), 7, "the summary");
        summary_due(&app, "loud", Lane::Rest, at, at).await;
        assert_eq!(seen.lock().unwrap().len(), 7, "once");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot's call (botrequests.rs) is pushed with all its fields, by the owner's switch `bot_notify`; its own limits hold
    /// it, not the project's budget — seven at once all go, none is folded into a summary.
    #[tokio::test]
    async fn a_bots_call_is_pushed_by_its_switch_and_is_never_folded() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let b: crate::bots::Bot = serde_json::from_value(json!({ "id": "a1b2c3d4e5f6", "workspace": "ws", "name": "Pilot", "slug": "pilot" })).unwrap();
        assert_eq!(bot_notify_payload(&b, "ws", "c1", "notify-a1b2c3d4e5f6-k3-7", "Done: the report is put together"),
            json!({ "kind": "bot_notify", "title": "The bot “Pilot” writes", "body": "Done: the report is put together", "project": "ws", "id": "c1", "bot": "a1b2c3d4e5f6", "tag": "notify-a1b2c3d4e5f6-k3-7", "url": "/agents/?open=ws/c1" }));
        // a project the hub knows, its budget spent by finished turns: the calls go all the same
        let projects = vec![json!({ "name": "ws", "sessions": [] })];
        within_budget(&app, &projects, (0..PUSH_BURST as usize).map(|i| done("ws", i)).collect());
        for i in 0..7 { bot_notify(&app, &b, "ws", "c1", &format!("notify-{i}"), "x").await; }
        assert_eq!(urgencies(&seen).len(), 7);
        app.store.put_kv(KV_PREFS, &json!({ "bot_notify": false })).unwrap();
        bot_notify(&app, &b, "ws", "c1", "notify-8", "x").await;
        assert_eq!(urgencies(&seen).len(), 7, "the owner's switch off");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A conversation that called its owner a moment before its turn ended (botrequests.rs `calling`): the end of that turn pushes
    /// no "answer ready" — one notification for one "done" —; another conversation's end does, and so does the end of its next
    /// turn.
    #[tokio::test]
    async fn the_end_of_a_turn_that_called_the_owner_is_not_pushed_again() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let (today, inbox) = (json!({ "cost_usd": 0.0 }), json!({}));
        let snap = |st: &str| vec![json!({ "name": "ws", "sessions": [{ "id": "c1", "status": st, "title": "Pilot" }, { "id": "c2", "status": st, "title": "Owl" }] })];
        on_snapshot(&app, &snap("working"), &today, &inbox).await;
        crate::botrequests::calling(&app, "ws", "c1", &["push"]);
        on_snapshot(&app, &snap("idle"), &today, &inbox).await;
        assert_eq!(seen.lock().unwrap().len(), 1, "the end of Owl's turn alone");
        on_snapshot(&app, &snap("working"), &today, &inbox).await;
        on_snapshot(&app, &snap("idle"), &today, &inbox).await;
        assert_eq!(seen.lock().unwrap().len(), 3, "the next turn of both");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A turn that ended quietly (the record says `quiet: true`, agentd's word on its `result`) pushes no "answer ready";
    /// another conversation's end does, and so does its own next turn that is not quiet.
    #[tokio::test]
    async fn a_turn_that_ended_quietly_is_not_pushed() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let (today, inbox) = (json!({ "cost_usd": 0.0 }), json!({}));
        let snap = |st: &str, quiet: bool| { let mut c1 = json!({ "id": "c1", "status": st, "title": "Pilot", "last_text": "NO_REPLY" }); if quiet { c1["quiet"] = json!(true); } vec![json!({ "name": "ws", "sessions": [c1, { "id": "c2", "status": st, "title": "Owl" }] })] };
        on_snapshot(&app, &snap("working", false), &today, &inbox).await;
        on_snapshot(&app, &snap("idle", true), &today, &inbox).await;
        assert_eq!(seen.lock().unwrap().len(), 1, "the end of Owl's turn alone");
        on_snapshot(&app, &snap("working", false), &today, &inbox).await;
        on_snapshot(&app, &snap("idle", false), &today, &inbox).await;
        assert_eq!(seen.lock().unwrap().len(), 3, "the next turn of both");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner's turn ends, and the turn of a worker's event queued meanwhile begins at once and ends quietly (agentd drains its
    /// queue at the result; the hub's frame, built 250 ms later, never shows the rest between the two) — the record's count of the
    /// turns that did not end quietly has moved: "answer ready" goes, with the words of the answer the record keeps. A quiet turn alone
    /// moves no count: nothing goes. No count on one side (an adapter of before) — the record's word on the last turn decides, as
    /// before.
    #[tokio::test]
    async fn an_answer_to_the_owner_followed_at_once_by_a_quiet_turn_is_pushed() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let (today, inbox) = (json!({ "cost_usd": 0.0 }), json!({}));
        let answer = "The release is built, the tests are green.";
        let frame = |st: &str, loud: Option<u64>, quiet: bool, last: &str| {
            let mut c1 = json!({ "id": "c1", "status": st, "title": "Pilot", "last_text": last });
            if let Some(n) = loud { c1["loud_ends"] = json!(n); }
            if quiet { c1["quiet"] = json!(true); }
            vec![json!({ "name": "ws", "sessions": [c1] })]
        };
        let done = |app: &App| app.push.sent.lock().unwrap().iter().filter(|p| p["kind"] == "done").map(|p| format!("{} — {}", p["title"].as_str().unwrap_or(""), p["body"].as_str().unwrap_or(""))).collect::<Vec<_>>();
        // the owner wrote: the owner's turn runs; the next frame — the answer and the quiet turn after it, one end for the two
        on_snapshot(&app, &frame("working", Some(5), false, "Done."), &today, &inbox).await;
        on_snapshot(&app, &frame("idle", Some(6), true, answer), &today, &inbox).await;
        assert_eq!(done(&app), [format!("Pilot: the answer is ready — {answer}")]);
        assert_eq!(seen.lock().unwrap().len(), 1);
        // a quiet turn alone: the count stays, nothing goes
        on_snapshot(&app, &frame("working", Some(6), false, answer), &today, &inbox).await;
        on_snapshot(&app, &frame("idle", Some(6), true, answer), &today, &inbox).await;
        assert_eq!(done(&app).len(), 1, "a quiet turn alone");
        // no count before (an adapter of before, updated meanwhile): the word on the last turn — quiet, nothing; not quiet, "answer
        // ready"
        on_snapshot(&app, &frame("working", None, false, answer), &today, &inbox).await;
        on_snapshot(&app, &frame("idle", Some(1), true, answer), &today, &inbox).await;
        assert_eq!(done(&app).len(), 1, "quiet, by its word");
        on_snapshot(&app, &frame("working", Some(1), false, answer), &today, &inbox).await;
        on_snapshot(&app, &frame("idle", None, false, "Done."), &today, &inbox).await;
        assert_eq!(done(&app).len(), 2, "no count now: not quiet, by its word");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner's turn ends, and the turn of a run told to nobody queued meanwhile begins at once (agentd leaves the record's last words
    /// and its count as they were at the run's end). One end for the two — "answer ready" with the answer, once; a frame inside the run's
    /// turn — the count moved, the status did not — the same, once, at that frame; and so with a quiet turn. Two turns that did not end
    /// quietly, a frame inside the second — two, each with its words.
    #[tokio::test]
    async fn an_answer_followed_at_once_by_a_turn_told_to_nobody_is_pushed_once() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let (today, inbox) = (json!({ "cost_usd": 0.0 }), json!({}));
        let answer = "The release is built, the tests are green.";
        let frame = |st: &str, loud: u64, quiet: bool, last: &str| {
            let mut c1 = json!({ "id": "c1", "status": st, "title": "Pilot", "last_text": last, "loud_ends": loud });
            if quiet { c1["quiet"] = json!(true); }
            vec![json!({ "name": "ws", "sessions": [c1] })]
        };
        let done = |app: &App| app.push.sent.lock().unwrap().iter().filter(|p| p["kind"] == "done").map(|p| p["body"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
        // one end for the two: the count moved by one, the words are the answer's
        on_snapshot(&app, &frame("working", 5, false, "Done."), &today, &inbox).await;
        on_snapshot(&app, &frame("idle", 6, false, answer), &today, &inbox).await;
        assert_eq!(done(&app), [answer]);
        // a frame inside the run's turn: told there, and not again at its end
        on_snapshot(&app, &frame("working", 6, false, answer), &today, &inbox).await;
        on_snapshot(&app, &frame("working", 7, false, "The deploy is at 18:00."), &today, &inbox).await;
        assert_eq!(done(&app), [answer, "The deploy is at 18:00."], "told at the frame inside");
        on_snapshot(&app, &frame("idle", 7, false, "The deploy is at 18:00."), &today, &inbox).await;
        assert_eq!(done(&app).len(), 2, "the run's end moves no count: nothing");
        // … and with a quiet turn after the answer, the frame inside it waiting for a worker's decision
        on_snapshot(&app, &frame("working", 7, false, "The deploy is at 18:00."), &today, &inbox).await;
        on_snapshot(&app, &frame("waiting", 8, false, "The build is green."), &today, &inbox).await;
        on_snapshot(&app, &frame("idle", 8, true, "The build is green."), &today, &inbox).await;
        assert_eq!(done(&app), [answer, "The deploy is at 18:00.", "The build is green."], "once, at the frame inside");
        // two turns that did not end quietly, a frame inside the second: each with its words
        on_snapshot(&app, &frame("working", 8, false, "The build is green."), &today, &inbox).await;
        on_snapshot(&app, &frame("working", 9, false, "The first."), &today, &inbox).await;
        on_snapshot(&app, &frame("idle", 10, false, "The second."), &today, &inbox).await;
        assert_eq!(done(&app)[3..], ["The first.", "The second."]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The inbox of a snapshot: `n` requests for a decision waiting in conversations of `project`
    fn waiting(project: &str, n: usize) -> Value {
        json!({ "waiting": (0..n).map(|i| json!({ "project": project, "session": { "id": format!("s{i}"), "title": format!("Chat {i}") },
            "pending": [{ "request_id": format!("r{i}"), "tool_name": "Bash", "input": { "command": "make" } }] })).collect::<Vec<_>>() })
    }
    /// The urgency of each push the push service got, in the order they came
    fn urgencies(seen: &Mutex<Vec<(String, HashMap<String, String>, usize)>>) -> Vec<String> {
        seen.lock().unwrap().iter().map(|g| g.1.get("urgency").cloned().unwrap_or_default()).collect()
    }

    /// What the live check found, end to end: the burst of a project spent on finished turns a moment ago, a request for
    /// a decision of the same project still reaches the device at once, as its own push, with high urgency; the summary of
    /// the turns, when its slot opens, is normal.
    #[tokio::test]
    async fn a_request_after_a_burst_of_turns_reaches_the_device_at_once_with_high_urgency() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let today = json!({ "cost_usd": 0.0 });
        on_snapshot(&app, &flood("working"), &today, &json!({})).await;
        on_snapshot(&app, &flood("idle"), &today, &json!({})).await;
        assert_eq!(urgencies(&seen), vec!["normal"; 6], "five of the flood and the calm project's one");
        on_snapshot(&app, &flood("idle"), &today, &waiting("loud", 1)).await;
        assert_eq!(urgencies(&seen)[6..], ["high"], "the request, at once");
        let at = app.push.budgets.lock().unwrap().per["loud"].rest.armed.unwrap();
        summary_due(&app, "loud", Lane::Rest, at, at).await;
        assert_eq!(urgencies(&seen)[7..], ["normal"], "the summary of finished turns");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Twenty requests of a project at once reach the device as PUSH_BURST pushes and one summary of the other fifteen when
    /// the slot opens, all with high urgency.
    #[tokio::test]
    async fn a_flood_of_requests_reaches_the_device_as_a_burst_and_a_summary_with_high_urgency() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let today = json!({ "cost_usd": 0.0 });
        on_snapshot(&app, &flood("idle"), &today, &json!({})).await;
        on_snapshot(&app, &flood("idle"), &today, &waiting("loud", 20)).await;
        assert_eq!(urgencies(&seen), vec!["high"; 5]);
        let at = app.push.budgets.lock().unwrap().per["loud"].asked.armed.unwrap();
        summary_due(&app, "loud", Lane::Asked, at, at).await;
        assert_eq!(urgencies(&seen)[5..], ["high"], "the summary of the requests");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The summary waits for its slot and not a moment longer: the task a snapshot arms spends the slot on it when it opens,
    /// with no snapshot after (no devices here — what is seen is the budget).
    #[tokio::test(start_paused = true)]
    async fn the_summary_goes_when_its_slot_opens() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let (today, inbox) = (json!({ "cost_usd": 0.0 }), json!({}));
        on_snapshot(&app, &flood("working"), &today, &inbox).await;
        on_snapshot(&app, &flood("idle"), &today, &inbox).await;
        let loud = || { let g = app.push.budgets.lock().unwrap(); let b = &g.per["loud"].rest; (b.folded.total(), b.armed.is_some(), b.free) };
        assert_eq!(loud(), (195, true, 0));
        tokio::time::sleep(PUSH_SLOT - Duration::from_millis(1)).await;
        assert_eq!(loud(), (195, true, 0));
        tokio::time::sleep(Duration::from_millis(2)).await;
        assert_eq!(loud(), (0, false, 0), "sent, the slot spent, the count reset");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The same for the requests, on their own slots: twenty at once spend the burst, the fifteen folded go when the slot
    /// opens, and the turns' slots are not touched.
    #[tokio::test(start_paused = true)]
    async fn the_summary_of_requests_goes_when_its_slot_opens() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let today = json!({ "cost_usd": 0.0 });
        on_snapshot(&app, &flood("idle"), &today, &json!({})).await;
        on_snapshot(&app, &flood("idle"), &today, &waiting("loud", 20)).await;
        let loud = || { let g = app.push.budgets.lock().unwrap(); let (a, r) = (&g.per["loud"].asked, &g.per["loud"].rest); ((a.folded.total(), a.armed.is_some(), a.free), r.free) };
        assert_eq!(loud(), ((15, true, 0), PUSH_BURST));
        tokio::time::sleep(PUSH_SLOT - Duration::from_millis(1)).await;
        assert_eq!(loud(), ((15, true, 0), PUSH_BURST));
        tokio::time::sleep(Duration::from_millis(2)).await;
        assert_eq!(loud(), ((0, false, 0), PUSH_BURST), "sent on the requests' slot");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A question of a bot that was not in the previous "Inbox" reaches the devices by the switch of the requests for a
    /// decision — once, and not at the first count after the start, which only remembers. What it says: who asks, and the
    /// question in a line, cut, its secrets closed.
    #[tokio::test]
    async fn a_question_of_a_bot_is_pushed_when_it_is_new() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let (today, projects) = (json!({ "cost_usd": 0.0 }), vec![json!({ "name": "ws", "sessions": [] })]);
        let ask = |key: &str| json!({ "key": key, "bot": "a1b2c3d4e5f6", "name": "Pilot", "project": "ws", "n": 2, "chat": "c1", "ask": { "id": 5, "question": format!("Deploy now? The key is sk-ant-api03-{}", "A".repeat(30)) } });
        let inbox = |keys: &[&str]| json!({ "asks": keys.iter().map(|k| ask(k)).collect::<Vec<_>>() });
        on_snapshot(&app, &projects, &today, &inbox(&["ask:a1b2c3d4e5f6:e1:2:5"])).await;
        on_snapshot(&app, &projects, &today, &inbox(&["ask:a1b2c3d4e5f6:e1:2:5"])).await;
        assert_eq!(seen.lock().unwrap().len(), 0, "the first count remembers; the same question is not new");
        on_snapshot(&app, &projects, &today, &inbox(&["ask:a1b2c3d4e5f6:e1:2:5", "ask:a1b2c3d4e5f6:e1:3:7"])).await;
        assert_eq!(seen.lock().unwrap().len(), 1, "the new one");
        // the switch of the requests for a decision off: none
        let mut p = prefs(&app.store); p.permission = false; app.store.put_kv(KV_PREFS, &serde_json::to_value(&p).unwrap()).unwrap();
        on_snapshot(&app, &projects, &today, &inbox(&["ask:a1b2c3d4e5f6:e1:2:5", "ask:a1b2c3d4e5f6:e1:3:7", "ask:a1b2c3d4e5f6:e1:4:9"])).await;
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert_eq!(crate::botitems::ask_notice(&ask("k")), ("Pilot is asking".to_string(), "Deploy now? The key is “hidden”".to_string()));
        // what the push says and where it opens: the item's card in its conversation, of its store
        let mut a = ask("ask:a1b2c3d4e5f6:e1:2:5");
        a["epoch"] = json!("e1");
        assert_eq!(ask_payload(&a, "Pilot is asking".into(), "Deploy now?".into()), json!({ "kind": "ask", "title": "Pilot is asking", "body": "Deploy now?", "project": "ws", "id": "c1", "tag": "ask-a1b2c3d4e5f6-2", "url": "/agents/?open=ws/c1&item=2&epoch=e1" }));
        a.as_object_mut().unwrap().remove("epoch");
        assert_eq!(ask_payload(&a, String::new(), String::new())["url"], "/agents/?open=ws/c1&item=2", "a store with no epoch");
        a["epoch"] = json!("e1&x=1");
        assert_eq!(ask_payload(&a, String::new(), String::new())["url"], "/agents/?open=ws/c1&item=2", "what is no epoch goes into no address");
        let long = json!({ "name": "", "ask": { "question": "ñ".repeat(300) } });
        let (title, body) = crate::botitems::ask_notice(&long);
        assert!(title == "Bot is asking" && body.chars().count() == 160 && body.ends_with('…'), "{title} {body}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot's conversation or worker at the end of its chain of continuations after the usage limit — its record says `waits_for:
    /// "limit"` and no `limit_until` —: one push a chain — which bot, which conversation, what to do —; the end told is not told
    /// again while a hold of the bot's covers it or its workspace stands; its record that says anything else ends it, and a new end
    /// is told again. A pause of the limit that names its time, a conversation of no bot, of a bot the service does not know or of
    /// another workspace: nothing.
    #[test]
    fn the_end_of_a_chain_is_told_once() {
        const T: i64 = 1_797_000_000_000;
        let bots: Vec<crate::bots::Bot> = serde_json::from_value(json!([{ "id": "a1b2c3d4e5f6", "workspace": "orbit-api", "name": "Pilot" }, { "id": "b1b2c3d4e5f6", "workspace": "other-ws", "name": "Other" }])).unwrap();
        let rec = |id: &str, bot: &str, kind: &str, more: Value| { let mut v = json!({ "id": id, "title": "Pilot · 2", "status": "idle", "bot": { "id": bot, "kind": kind } }); for (k, x) in more.as_object().unwrap() { if k == "task" { v["bot"]["task"] = x.clone(); } else { v[k] = x.clone(); } } v };
        let ws = |sessions: Vec<Value>| vec![json!({ "name": "orbit-api", "sessions": sessions }), json!({ "name": "other-ws", "sessions": [] })];
        let limit = json!({ "waits_for": "limit" });
        let all = || vec![rec("c1", "a1b2c3d4e5f6", "chat", limit.clone()), rec("w1", "a1b2c3d4e5f6", "worker", json!({ "waits_for": "limit", "task": "docs" })), rec("c2", "a1b2c3d4e5f6", "chat", json!({ "waits_for": "limit", "limit_until": 1_797_000_000_000u64 })),
            json!({ "id": "o1", "title": "own", "waits_for": "limit" }), rec("c3", "ffffffffffff", "chat", limit.clone()), rec("c4", "b1b2c3d4e5f6", "chat", limit.clone())];
        let (seen, cards) = stood(&ws(all()), &bots, &HashMap::new(), T);
        assert_eq!(cards, [json!({ "kind": "stood", "title": "Pilot: the sign-in's limit still holds", "body": "The bot has stopped in the chat “Pilot · 2”: it went on by itself 5 times, and the limit did not let go — write to it or change the sign-in in the bot's form", "project": "orbit-api", "id": "c1", "tag": "stood-c1", "renotify": true, "url": "/agents/?open=orbit-api/c1" }),
            json!({ "kind": "stood", "title": "Pilot: the sign-in's limit still holds", "body": "The worker “docs” stands still: it went on by itself 5 times, and the limit did not let go — write to it or change the bot's sign-in", "project": "orbit-api", "id": "w1", "tag": "stood-w1", "renotify": true, "url": "/agents/?open=orbit-api/w1" })]);
        // told once: the same snapshot, a hold over it, the workspace stopped — nothing again
        let (seen, cards) = stood(&ws(all()), &bots, &seen, T);
        assert!(cards.is_empty());
        let (seen, cards) = stood(&ws(vec![rec("c1", "a1b2c3d4e5f6", "chat", json!({ "waits_for": "pause" })), rec("w1", "a1b2c3d4e5f6", "worker", json!({ "waits_for": "host_limit" }))]), &bots, &seen, T);
        assert!(cards.is_empty() && seen.contains_key("orbit-api:c1") && seen.contains_key("orbit-api:w1"), "{seen:?}");
        let (seen, cards) = stood(&ws(vec![]), &bots, &seen, T);
        assert!(cards.is_empty() && seen.contains_key("orbit-api:c1"), "stopped: kept");
        let (seen, cards) = stood(&ws(all()), &bots, &seen, T);
        assert!(cards.is_empty());
        // the owner's word ends the chain: a new end is told again; a workspace gone takes its ends with it
        let (seen, _) = stood(&ws(vec![rec("c1", "a1b2c3d4e5f6", "chat", json!({ "status": "working" })), rec("w1", "a1b2c3d4e5f6", "worker", limit.clone())]), &bots, &seen, T);
        assert!(!seen.contains_key("orbit-api:c1"));
        let (seen, cards) = stood(&ws(all()), &bots, &seen, T);
        assert_eq!(cards.iter().map(|c| c["id"].as_str().unwrap()).collect::<Vec<_>>(), ["c1"]);
        let (seen, _) = stood(&[json!({ "name": "other-ws", "sessions": [] })], &bots, &seen, T);
        assert!(seen.is_empty(), "{seen:?}");
    }

    /// … and it reaches the owner's devices by the switch of the limits, through the budgets of the project — not at the first
    /// look after the start, which only remembers.
    #[tokio::test]
    async fn the_end_of_a_chain_reaches_the_owners_devices() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        app.store.put_kv("bots", &json!([{ "id": "a1b2c3d4e5f6", "workspace": "orbit-api", "name": "Pilot" }])).unwrap();
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let today = json!({ "cost_usd": 0.0 });
        let projects = |waits: Option<&str>| { let mut s = json!({ "id": "c1", "title": "Pilot", "status": "idle", "bot": { "id": "a1b2c3d4e5f6", "kind": "chat" } }); if let Some(w) = waits { s["waits_for"] = json!(w); } vec![json!({ "name": "orbit-api", "sessions": [s] })] };
        on_snapshot(&app, &projects(Some("limit")), &today, &json!({})).await;
        assert_eq!(seen.lock().unwrap().len(), 0, "the first look remembers");
        on_snapshot(&app, &projects(None), &today, &json!({})).await;
        on_snapshot(&app, &projects(Some("limit")), &today, &json!({})).await;
        assert_eq!(seen.lock().unwrap().len(), 1, "a new end");
        on_snapshot(&app, &projects(Some("limit")), &today, &json!({})).await;
        assert_eq!(seen.lock().unwrap().len(), 1, "once a chain");
        // the switch of the limits off: none
        let mut p = prefs(&app.store); p.limit = false; app.store.put_kv(KV_PREFS, &serde_json::to_value(&p).unwrap()).unwrap();
        on_snapshot(&app, &projects(None), &today, &json!({})).await;
        on_snapshot(&app, &projects(Some("limit")), &today, &json!({})).await;
        assert_eq!(seen.lock().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// One chain, one push: the end of a chain whose record waits for a slot of the bot a moment (the owner's message, let past the
    /// end, waits for the bot's one slot; the owner takes it out of the queue) is kept under that word, and not told again when the
    /// record says `limit` once more. The ends kept are bounded: none older than `STOOD_KEEP_MS`, at most `STOOD_MAX` — the oldest
    /// go.
    #[test]
    fn an_end_whose_record_waits_for_a_slot_is_told_once() {
        const T: i64 = 1_797_000_000_000;
        let bots: Vec<crate::bots::Bot> = serde_json::from_value(json!([{ "id": "a1b2c3d4e5f6", "workspace": "orbit-api", "name": "Pilot" }])).unwrap();
        let ws = |more: Value| { let mut v = json!({ "id": "c1", "title": "Pilot · 2", "status": "idle", "bot": { "id": "a1b2c3d4e5f6", "kind": "chat" } }); for (k, x) in more.as_object().unwrap() { v[k.as_str()] = x.clone(); } vec![json!({ "name": "orbit-api", "sessions": [v] })] };
        let (seen, cards) = stood(&ws(json!({ "waits_for": "limit" })), &bots, &HashMap::new(), T);
        assert_eq!(cards.len(), 1);
        let (seen, cards) = stood(&ws(json!({ "waits_for": "slot" })), &bots, &seen, T + 1_000);
        assert!(cards.is_empty() && seen.get("orbit-api:c1") == Some(&T), "kept, from when it was first seen: {seen:?}");
        let (seen, cards) = stood(&ws(json!({ "waits_for": "limit" })), &bots, &seen, T + 2_000);
        assert!(cards.is_empty() && seen.contains_key("orbit-api:c1"), "the same chain, told once");
        // the bounds: an end kept a month goes; past `STOOD_MAX`, the oldest go
        let (old, _) = stood(&[json!({ "name": "orbit-api", "sessions": [] })], &bots, &seen, T + STOOD_KEEP_MS);
        assert!(old.is_empty(), "{old:?}");
        let many: HashMap<String, i64> = (0..STOOD_MAX as i64 + 3).map(|i| (format!("orbit-api:c{i}"), T + i)).collect();
        let (kept, _) = stood(&[json!({ "name": "orbit-api", "sessions": [] })], &bots, &many, T + 10_000);
        assert!(kept.len() == STOOD_MAX && !kept.contains_key("orbit-api:c0") && !kept.contains_key("orbit-api:c2") && kept.contains_key("orbit-api:c3"));
    }

    /// A restart of the service: the end of a chain that came while the service was down is told at its first look after the
    /// start; the end told before the restart, in a workspace that stood at the restart, is not told again once it runs — the
    /// ends told are kept in the store. Each end goes to the notification channels too, as a day limit spent does.
    #[tokio::test]
    async fn a_restart_of_the_service_tells_each_end_once() {
        let (app, dir) = crate::ids::tests::app_over(axum::Router::new()).await;
        app.store.put_kv("bots", &json!([{ "id": "a1b2c3d4e5f6", "workspace": "orbit-api", "name": "Pilot" }, { "id": "b1b2c3d4e5f6", "workspace": "far", "name": "Far" }])).unwrap();
        let seen = Arc::new(Mutex::new(vec![])); let base = mock_push(seen.clone()).await;
        upsert(&app.store, fake_sub(&format!("{base}/201"))).unwrap();
        let channel = crate::channels::queue_for_tests(&app);
        let today = json!({ "cost_usd": 0.0 });
        let rec = |id: &str, bot: &str, waits: Option<&str>| { let mut s = json!({ "id": id, "title": "Pilot", "status": "idle", "bot": { "id": bot, "kind": "chat" } }); if let Some(w) = waits { s["waits_for"] = json!(w); } s };
        let world = |c1: Option<&str>, far: bool| vec![json!({ "name": "orbit-api", "sessions": [rec("c1", "a1b2c3d4e5f6", c1)] }), json!({ "name": "far", "sessions": if far { json!([rec("f1", "b1b2c3d4e5f6", Some("limit"))]) } else { json!([]) } })];
        // the service runs: the chain of the far workspace ends — told once
        on_snapshot(&app, &world(None, false), &today, &json!({})).await;
        on_snapshot(&app, &world(None, true), &today, &json!({})).await;
        assert_eq!(seen.lock().unwrap().len(), 1);
        // the far workspace stops; the service restarts (what it kept in memory goes) — and meanwhile the chain of c1 ends
        on_snapshot(&app, &world(None, false), &today, &json!({})).await;
        { *app.push.stood_seen.lock().unwrap() = None; *app.push.seen.lock().unwrap() = None; *app.push.limits_blocked.lock().unwrap() = None; *app.push.watch_seen.lock().unwrap() = None; *app.push.asks_seen.lock().unwrap() = None; }
        on_snapshot(&app, &world(Some("limit"), false), &today, &json!({})).await;
        on_snapshot(&app, &world(Some("limit"), false), &today, &json!({})).await;
        assert_eq!(seen.lock().unwrap().len(), 2, "the end of c1's chain, come while the service was down, is told");
        // the far workspace runs again: its chain, told before the restart, is not told again
        on_snapshot(&app, &world(Some("limit"), true), &today, &json!({})).await;
        assert_eq!(seen.lock().unwrap().len(), 2, "not told again after the restart");
        // the channels heard of both ends
        let mut titles = Vec::new();
        for _ in 0..200 { titles = app.store.outbox_pending(&channel).unwrap().into_iter().map(|j| j.msg.title).collect::<Vec<_>>(); if titles.len() >= 2 { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        assert_eq!(titles, ["Far: the sign-in's limit still holds", "Pilot: the sign-in's limit still holds"]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
