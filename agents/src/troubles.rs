//! The troubles of the server reach the owner: no snapshot or copy of the data, a pool that fills up, an update that did not go — the
//! core's word (`GET /api/system/alerts`) —, and a list of this service's own that does not read (store.rs `Unreadable`). In November
//! there were no snapshots for six days and the phone said nothing: what is not known to have reached the owner is said again, and what
//! lasts is said again too.
//!
//! A loop of its own looks every 30 s, apart from the hub's base look, which waits for Coder and Incus — longest on a sick server. What is
//! known of each trouble (`Kept`) is kept in the memory, which leads, and in the kv, so that a restart — an update taken back is one —
//! neither says a thing twice nor loses one. A trouble is a card of "Inbox" (`cards`), a push by the switch `server` and a line to the
//! channels bound to everything (`say`). Neither the push nor the line carries the words of an error: the card has them.
use crate::store::Unreadable;
use crate::App;
use chrono::TimeZone;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

const KV: &str = "server.troubles";
const EVERY: Duration = Duration::from_secs(30);
const DAY: u64 = 86_400;
/// One that is over stays in "Inbox" this long, said as over — a press on its push must not lead to an empty place —, and one that comes
/// back within it is the same one: a copy that fails every other hour is one trouble, not a push at each failure
const OVER: u64 = DAY;
/// A push that no device took is tried again after this
const AGAIN: u64 = 3600;

/// What is known of a trouble, by its id (`id_of`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Kept {
    /// When it was first seen (unix s); with the id — the key of its card
    first: u64,
    /// When the owner was told of it last by a push (nobody to push to counts as told)
    #[serde(default, skip_serializing_if = "Option::is_none")] told: Option<u64>,
    /// … and when the channels had their line of it last: they are all he hears of it by while no push can leave the server
    #[serde(default, skip_serializing_if = "Option::is_none")] said: Option<u64>,
    /// Since when it is no more
    #[serde(default, skip_serializing_if = "Option::is_none")] gone: Option<u64>,
    /// The owner hid its card: nothing more is said of it. Here and not among the dismissed keys of watch.rs — those are forgotten in a week,
    /// and a pool may stand full for months
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] hidden: bool,
    /// Its fields as they were said last: what the card shows
    last: Value,
}
type Known = BTreeMap<String, Kept>;

/// What the service holds in memory of the troubles (`app.push.troubles`).
#[derive(Default)]
pub struct State {
    /// None — not read from the store yet
    known: Mutex<Option<Known>>,
    /// The lists that did not read at the look before
    unread: Mutex<HashSet<&'static str>>,
    /// By id: the last push that no device took
    tried: Mutex<HashMap<String, u64>>,
    /// The owner is being told now (`tell`)
    telling: AtomicBool,
    /// The store refused what is known (`save`)
    unsaved: AtomicBool,
}
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|p| p.into_inner()) }

/// What is known, changed by `f` — written down when it changed. A store that refuses the write (a full disk is one of the troubles) loses
/// nothing while the service runs: the memory leads, nothing is said twice, and every look tries to write it again.
fn with<R>(app: &App, f: impl FnOnce(&mut Known) -> R) -> R {
    let mut g = lock(&app.push.troubles.known);
    let m = g.get_or_insert_with(|| app.store.kv_or_default(KV));
    let was = m.clone();
    let out = f(m);
    if *m != was { save(app, m); }
    out
}
fn save(app: &App, m: &Known) {
    let unsaved = &app.push.troubles.unsaved;
    match app.store.put_kv(KV, &json!(m)) {
        Ok(()) => unsaved.store(false, Ordering::SeqCst),
        // (told once, not at every try)
        Err(e) => if !unsaved.swap(true, Ordering::SeqCst) { tracing::warn!("server troubles: the state was not saved: {e:#}"); }
    }
}

/// What makes two words of the core the same trouble. None — one this service does not know (a newer core).
fn id_of(t: &Value) -> Option<String> {
    let s = |k: &str| t.get(k).and_then(|v| v.as_str());
    Some(match (s("kind")?, s("what")?) {
        ("backup", "snapshot") => "backup:snapshot".into(),
        ("backup", "copy") => format!("backup:copy:{}", s("place").filter(|p| matches!(*p, "local" | "remote"))?),
        ("pool", w @ ("full" | "critical")) => format!("pool:{w}"),
        // (each update is a trouble of its own: the next one that does not go is told at once)
        ("update", "not_applied") => format!("update:{}", t.get("since")?.as_u64()?),
        _ => return None,
    })
}
fn key_of(id: &str, k: &Kept) -> String { format!("srv:{id}:{}", k.first) }

/// Whether the core is silent about trouble `id` because the pool is critical: it says nothing of the backups then, and a pool that was
/// full has only filled further. Neither is over before that level is.
fn hushed(m: &Known, id: &str) -> bool { (id.starts_with("backup:") || id == "pool:full") && m.get("pool:critical").is_some_and(|k| k.gone.is_none()) }

/// What is known after a look at `now`: `there` — the troubles that stand, by id, with their fields; `unsaid` — whether nothing was learnt
/// of an id (the core did not answer): what was known of it stays.
fn step(was: &Known, there: Vec<(String, Value)>, unsaid: impl Fn(&str) -> bool, now: u64) -> Known {
    let mut out = was.clone();
    // (their time of "over" moves on while that level stands: "over" of hours ago, when no snapshot could be made since, would not be true)
    for (_, k) in out.iter_mut().filter(|(id, k)| k.gone.is_some() && hushed(was, id)) { k.gone = Some(now); }
    out.retain(|_, k| k.gone.is_none_or(|g| now.saturating_sub(g) < OVER));
    for (id, k) in out.iter_mut() { if k.gone.is_none() && !unsaid(id) && !there.iter().any(|(t, _)| t == id) { k.gone = Some(now); } }
    for (id, last) in there {
        let k = out.entry(id).or_insert_with(|| Kept { first: now, told: None, said: None, gone: None, hidden: false, last: Value::Null });
        k.gone = None;
        k.last = last;
    }
    out
}

/// Whether the owner is to be told of `k` at `now`: it stands, he has not hidden it, and he was not told yet — or so long ago that it is said
/// again while it lasts. `last` — when he was: by a push (`told`) or by the channels (`said`). A pool that is only filling is said weekly,
/// an update that did not go once: the server runs all the same.
fn due(id: &str, k: &Kept, last: Option<u64>, now: u64) -> bool {
    let again = if id.starts_with("update:") { None } else if id == "pool:full" { Some(7 * DAY) } else { Some(DAY) };
    k.gone.is_none() && !k.hidden && last.is_none_or(|t| again.is_some_and(|a| now.saturating_sub(t) >= a))
}

/// A length of time in the words of a title: hours up to two days, then days.
fn span(secs: u64) -> String { if secs < 2 * DAY { t!("{} h", secs / 3600) } else { t!("{} d", secs / DAY) } }

/// What the push and the channels say of trouble `t` at `now`: a title and a line. The moments are written out by the owner's clock: a
/// phone may show the push hours after it was sent.
fn words(t: &Value, now: u64, tz: Option<chrono_tz::Tz>) -> (String, String) {
    let s = |k: &str| t.get(k).and_then(|v| v.as_str()).unwrap_or("");
    let is = |k: &str| t.get(k) == Some(&json!(true));
    let since = t.get("since").and_then(|v| v.as_u64());
    let at = since.and_then(|s| chrono::Utc.timestamp_opt(s as i64, 0).single()).map(|d| crate::routines::wall(tz, d).format(t!("%b %-d at %H:%M")).to_string());
    // (the last good one, or that there was none yet: its words differ by the gender of what is missing)
    let last = |said: &str, never: &str| t!("{}; what to do is in “Inbox”", match &at { Some(at) => format!("{said} — {at}"), None => never.to_string() });
    match (s("kind"), s("what")) {
        ("backup", "snapshot") => (match since { Some(s) => t!("No data snapshots for {}", span(now.saturating_sub(s))), None => t!("No data snapshots").into() }, last(t!("the last snapshot"), t!("no snapshot has succeeded yet"))),
        ("backup", _) if s("place") == "remote" => (t!("The backup does not reach the external storage").into(), last(t!("the last backup there"), t!("no backup has reached it yet"))),
        ("backup", _) => (t!("No fresh backup").into(), last(t!("the last backup"), t!("no backup has succeeded yet"))),
        ("pool", what) => {
            let (full, cap) = (what == "full", t.get("capacity").and_then(|v| v.as_u64()).unwrap_or(0));
            let title = if full { t!("The server disk is {cap}% full") } else { t!("The server disk is almost full: {cap}%") };
            // (`stopped` and not the level: a level is left two points below its limit, and there the core makes snapshots again)
            let body = if is("stopped") { t!("no new snapshots and backups are made; of the old snapshots the last ones are kept — free some space") } else if is("backups") { t!("from 95% on, snapshots and backups stop — free some space") } else if full { t!("free some space") } else { t!("free some space: on a full disk everything stops") };
            (title, body.into())
        }
        ("update", _) => (t!("The update was not applied").into(), if is("taken_back") { t!("the new build did not answer in 45 s; the server went back to the previous one and works").into() } else {
            let build = |k: &str| crate::botitems::line(s(k), 60);
            t!("build {} is running, and {} was being installed", build("running"), if build("build").is_empty() { t!("another one").into() } else { build("build") })
        }),
        (_, what) => {
            let (name, body) = match what {
                "agents" => (t!("roles"), t!("changes are not accepted, scheduled runs are on hold")), "routines" => (t!("routines"), t!("changes are not accepted, scheduled runs are on hold")),
                "channels" => (t!("notification channels"), t!("changes are not accepted, notifications do not go to the channels")), "bindings" => (t!("channel bindings"), t!("changes are not accepted, notifications do not go to the channels")),
                "skills" => (t!("skills"), t!("it is left as it is, changes are not accepted")), _ => (t!("settings"), t!("it is left as it is, changes are not accepted")),
            };
            (t!("A list cannot be read: {name}"), body.into())
        }
    }
}

/// The owner's lists of this service: the name of each, the key of its record, and whether the record does not read now (None — the store
/// did not answer: nothing is known of it).
fn lists(app: &App) -> [(&'static str, &'static str, Option<bool>); 6] {
    fn bad<T: DeserializeOwned>(app: &App, key: &str) -> Option<bool> { match app.store.read_kv::<T>(key) { Ok(_) => Some(false), Err(e) => e.is::<Unreadable>().then_some(true) } }
    use crate::channels::{Binding, Channel, KV_BINDINGS, KV_CHANNELS};
    [("agents", "agents", bad::<Vec<crate::routines::AgentDef>>(app, "agents")), ("routines", "routines", bad::<Vec<crate::routines::Routine>>(app, "routines")), ("skills", "skills", bad::<Vec<crate::skills::Skill>>(app, "skills")),
        ("channels", KV_CHANNELS, bad::<Vec<Channel>>(app, KV_CHANNELS)), ("bindings", KV_BINDINGS, bad::<Vec<Binding>>(app, KV_BINDINGS)), ("settings", "settings", bad::<Map<String, Value>>(app, "settings"))]
}

/// One look at `now`: what the core says and whether the lists read; "Inbox" derived anew when a card changed; the owner told of what is
/// due, in a task of its own (returned for the tests).
pub(crate) async fn look(app: &Arc<App>, now: u64) -> Option<tokio::task::JoinHandle<()>> {
    // (no answer, a core of before without the route, one whose first pass is not over: nothing is learnt of its troubles)
    let alerts = app.core_get("/system/alerts").await.ok().and_then(|v| v.get("alerts")?.as_array().cloned());
    let mut there: Vec<(String, Value)> = alerts.iter().flatten().filter_map(|a| Some((id_of(a)?, a.clone()))).collect();
    let mut unsure: Vec<String> = Vec::new();
    {
        let mut unread = lock(&app.push.troubles.unread);
        for (what, record, bad) in lists(app) {
            let id = format!("unreadable:{what}");
            // two looks in a row: a record being put right by hand is not told of
            match bad {
                Some(false) => { unread.remove(what); }
                Some(true) if !unread.insert(what) => there.push((id, json!({ "kind": "unreadable", "what": what, "record": record }))),
                _ => unsure.push(id),
            }
        }
    }
    // (what the store refused is written as soon as it takes it, changed since or not)
    if app.push.troubles.unsaved.load(Ordering::SeqCst) { with(app, |m| save(app, m)); }
    let before = cards(app);
    with(app, |m| *m = step(m, there, |id| if id.starts_with("unreadable:") { unsure.iter().any(|u| u == id) } else { alerts.is_none() }, now));
    // (not before the hub's first base snapshot: a derivation of no projects would be what push and the channels compare that snapshot with,
    // and every request that waits would be told anew after a restart; the first snapshot derives the cards itself)
    if cards(app) != before && app.hub.loaded() { crate::hub::refresh_derived(app.clone()); }
    tell(app, now)
}

/// The owner is being told: the flag goes down however the task ends.
struct Telling(Arc<App>);
impl Drop for Telling { fn drop(&mut self) { self.0.push.troubles.telling.store(false, Ordering::SeqCst); } }

/// Tell the owner of what is due (`due`): by a line to the channels, by a push — unless one was tried within the hour. In a task of its own,
/// one at a time: a device that does not answer holds it for 15 s, and the next look must neither wait for it nor tell the same thing beside
/// it.
fn tell(app: &Arc<App>, now: u64) -> Option<tokio::task::JoinHandle<()>> {
    let st = &app.push.troubles;
    let dues: Vec<(String, bool, bool)> = with(app, |m| {
        let mut tried = lock(&st.tried);
        tried.retain(|id, _| m.get(id).is_some_and(|k| k.gone.is_none()));
        let ways = |(id, k): (&String, &Kept)| (id.clone(), due(id, k, k.said, now), due(id, k, k.told, now) && tried.get(id).is_none_or(|t| now.saturating_sub(*t) >= AGAIN));
        m.iter().map(ways).filter(|(_, line, push)| *line || *push).collect()
    });
    if dues.is_empty() || st.telling.swap(true, Ordering::SeqCst) { return None }
    let telling = Telling(app.clone());
    Some(tokio::spawn(async move { for (id, line, push) in dues { say(&telling.0, &id, line, push, now).await; } }))
}

/// Tell the owner of trouble `id`: a line to the channels bound to everything (`line`), and the push (`push`). The push has told him when a
/// device took it or there is nobody to push to (push.rs `server`); otherwise it stays due and is tried again in an hour. The line goes by
/// its own days, whatever becomes of the push: the channels have a queue of their own, and what goes on trying there is no news a second time.
async fn say(app: &App, id: &str, line: bool, push: bool, now: u64) {
    // (hidden, or over, while the ones before it were being told)
    let Some(k) = with(app, |m| m.get(id).filter(|k| k.gone.is_none() && !k.hidden).cloned()) else { return };
    let (title, body) = words(&k.last, now, crate::routines::owner_tz(app));
    if line {
        tracing::warn!("server: {title} — {body}");
        crate::channels::system_event(app, &title, &body).await;
        with(app, |m| if let Some(k) = m.get_mut(id) { k.said = Some(now); });
    }
    if !push { return }
    lock(&app.push.troubles.tried).insert(id.to_string(), now);
    // `force`: the worker shows no notification while any window of the app or of the Desktop is open, and an open app says nothing of this one
    let push = json!({ "kind": "server", "title": title, "body": body, "tag": format!("srv-{id}"), "renotify": true, "force": true, "url": "/agents/?section=inbox" });
    if !crate::push::server(app, push).await { return }
    lock(&app.push.troubles.tried).remove(id);
    with(app, |m| if let Some(k) = m.get_mut(id) { k.told = Some(now); });
}

/// `server` of "Inbox": the fields of each trouble with `key`, `first` and, when it is over, `over` (unix s) — what stands before what is
/// over, the newest first; none the owner hid, and none as over while a critical pool hushes the core about it.
pub fn cards(app: &App) -> Vec<Value> {
    with(app, |m| {
        let mut shown: Vec<(&String, &Kept)> = m.iter().filter(|(id, k)| !k.hidden && !(k.gone.is_some() && hushed(m, id))).collect();
        shown.sort_by_key(|(_, k)| (k.gone.is_some(), std::cmp::Reverse(k.first)));
        shown.into_iter().map(|(id, k)| {
            let mut v = k.last.as_object().cloned().unwrap_or_default();
            v.insert("key".into(), json!(key_of(id, k))); v.insert("first".into(), json!(k.first));
            if let Some(g) = k.gone { v.insert("over".into(), json!(g)); }
            Value::Object(v)
        }).collect()
    })
}

/// The troubles that stand now, each with its key and the words the owner is told of it in: what a workflow may wait for (flowstart.rs). None he has hidden.
pub fn standing(app: &App) -> Vec<(String, String, String)> {
    let tz = crate::routines::owner_tz(app);
    with(app, |m| m.iter().filter(|(id, k)| k.gone.is_none() && !k.hidden && !hushed(m, id)).map(|(id, k)| { let (title, line) = words(&k.last, crate::watch::now_secs(), tz); (key_of(id, k), title, line) }).collect())
}

/// Tests: trouble `id` stands since `now`, or is over.
#[cfg(test)]
pub(crate) fn stands_for_tests(app: &App, id: &str, last: Option<Value>, now: u64) { with(app, |m| match last { Some(last) => { m.entry(id.into()).and_modify(|k| k.gone = None).or_insert(Kept { first: now, told: Some(now), said: None, gone: None, hidden: false, last }); } None => if let Some(k) = m.get_mut(id) { k.gone = Some(now); } }) }

/// The owner hid the card `key` (watch.rs `dismiss`): nothing more is said of that trouble while it is the same one. A card that said it is
/// over takes the trouble with it: news that has passed was put away, and if it comes back it is told as new.
pub fn hide(app: &App, key: &str) {
    with(app, |m| {
        let Some(id) = m.iter().find(|(id, k)| key_of(id, k) == key).map(|(id, _)| id.clone()) else { return };
        if m[&id].gone.is_some() { m.remove(&id); } else if let Some(k) = m.get_mut(&id) { k.hidden = true; }
    });
}

/// The loop (hub.rs `start`): the first look at once — it tells what stands and was not told.
pub fn start(app: Arc<App>) {
    tokio::spawn(async move { loop { look(&app, crate::watch::now_secs()).await; tokio::time::sleep(EVERY).await; } });
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    const T: u64 = 1_797_000_000;
    const HOUR: u64 = 3600;
    fn known(v: Value) -> Known { serde_json::from_value(v).unwrap() }
    /// The ids of what is due, in their order
    fn dues(m: &Known, now: u64) -> Vec<&str> { m.iter().filter(|(id, k)| due(id, k, k.told, now)).map(|(id, _)| id.as_str()).collect() }
    fn snapshot() -> Value { json!({ "kind": "backup", "what": "snapshot", "since": T - 7 * HOUR, "error": { "at": T - 60, "text": "zfs: no space left, key sk-ant-api03-INVENTED" } }) }
    fn pool(what: &str, capacity: u64) -> Value { json!({ "kind": "pool", "what": what, "pool": "tank", "capacity": capacity, "limit": if what == "full" { 85 } else { 95 }, "backups": true, "stopped": capacity >= 95, "largest": [{ "name": "workspaces", "used": 1 }] }) }
    fn update(since: u64) -> Value { json!({ "kind": "update", "what": "not_applied", "since": since, "taken_back": true, "build": "20261226-abc", "running": "20261225-def" }) }

    /// One trouble through its days, the clock in hand: due at once and, told, not again within a day; after it — again, while it lasts. One
    /// that went and came back within a day is the same one — its key, and the day that runs; one that stayed away longer is new. An
    /// answer the core did not give changes nothing.
    #[test]
    fn a_trouble_is_told_at_once_and_again_while_it_lasts() {
        let (id, there) = ("backup:snapshot".to_string(), || vec![("backup:snapshot".to_string(), snapshot())]);
        let (heard, silent) = (|_: &str| false, |_: &str| true);
        let mut m = step(&Known::new(), there(), heard, T);
        assert_eq!((dues(&m, T), key_of(&id, &m[&id])), (vec!["backup:snapshot"], format!("srv:backup:snapshot:{T}")));
        m.get_mut(&id).unwrap().told = Some(T);
        m = step(&m, there(), heard, T + DAY - 1);
        assert!(dues(&m, T + DAY - 1).is_empty(), "told within the day");
        assert_eq!(dues(&m, T + DAY), ["backup:snapshot"], "a day later, and it lasts");
        m.get_mut(&id).unwrap().told = Some(T + DAY);
        // a core that does not answer: neither over nor new
        let kept = step(&m, vec![], silent, T + DAY + HOUR);
        assert_eq!(kept, m);
        // gone, and back in two hours: the same one — no push at each failure
        m = step(&m, vec![], heard, T + DAY + HOUR);
        assert_eq!(m[&id].gone, Some(T + DAY + HOUR));
        m = step(&m, there(), heard, T + DAY + 3 * HOUR);
        assert_eq!((m[&id].gone, m[&id].first), (None, T));
        assert!(dues(&m, T + DAY + 3 * HOUR).is_empty());
        assert_eq!(dues(&m, T + 2 * DAY), ["backup:snapshot"], "it lasts: a day after the last word");
        // gone for good: kept as over for a day, then forgotten — and what comes after is a new one, told at once
        m = step(&m, vec![], heard, T + 2 * DAY);
        assert!(step(&m, vec![], heard, T + 3 * DAY - 1).contains_key(&id) && step(&m, vec![], heard, T + 3 * DAY).is_empty());
        let back = step(&m, there(), heard, T + 3 * DAY);
        assert_eq!((back[&id].first, back[&id].told, dues(&back, T + 3 * DAY)), (T + 3 * DAY, None, vec!["backup:snapshot"]));
    }

    /// How often each is said again: a pool that is only filling — weekly, one about to stop everything — daily, an update that did not go
    /// — once, and the next update is a trouble of its own. What the owner hid is not said again.
    #[test]
    fn each_trouble_is_said_again_in_its_own_time() {
        let m = known(json!({ "backup:copy:remote": { "first": T, "told": T, "last": {} }, "pool:full": { "first": T, "told": T, "last": {} }, "pool:critical": { "first": T, "told": T, "last": {} },
            "unreadable:agents": { "first": T, "told": T, "last": {} }, "update:5": { "first": T, "told": T, "last": {} }, "backup:snapshot": { "first": T, "told": T, "hidden": true, "last": {} } }));
        assert!(dues(&m, T + DAY - 1).is_empty());
        assert_eq!(dues(&m, T + DAY), ["backup:copy:remote", "pool:critical", "unreadable:agents"]);
        assert_eq!(dues(&m, T + 7 * DAY - 1), ["backup:copy:remote", "pool:critical", "unreadable:agents"]);
        assert_eq!(dues(&m, T + 7 * DAY), ["backup:copy:remote", "pool:critical", "pool:full", "unreadable:agents"]);
        let m = step(&m, vec![(id_of(&update(5)).unwrap(), update(5)), (id_of(&update(9)).unwrap(), update(9))], |_| false, T + 400 * DAY);
        assert_eq!(dues(&m, T + 400 * DAY), ["update:9"]);
        // the kinds it knows, and one of a newer core: not a trouble this service would name wrongly
        assert_eq!([json!({ "kind": "backup", "what": "copy", "place": "local" }), json!({ "kind": "backup", "what": "copy", "place": "moon" }), json!({ "kind": "pool", "what": "gone" }), json!({ "kind": "fire", "what": "hot" }), json!("x")].map(|v| id_of(&v)), [Some("backup:copy:local".to_string()), None, None, None, None]);
    }

    /// While the pool is critical the core says nothing of the backups, and a pool that was full has only filled further: their "over" counts
    /// from the end of that level, however long it lasted, and what the owner hid before it is hidden after it. Another trouble is over when it
    /// is over.
    #[test]
    fn nothing_is_over_before_the_critical_level_is() {
        let (heard, there) = (|_: &str| false, |ids: &[&str]| ids.iter().map(|id| (id.to_string(), json!({}))).collect::<Vec<_>>());
        let mut m = step(&Known::new(), there(&["backup:snapshot", "backup:copy:local", "pool:full", "update:5"]), heard, T);
        m.get_mut("backup:copy:local").unwrap().hidden = true;
        for h in 1..=50 { m = step(&m, there(&["pool:critical"]), heard, T + h * HOUR); }
        assert_eq!(m.keys().collect::<Vec<_>>(), ["backup:copy:local", "backup:snapshot", "pool:critical", "pool:full"], "two days of it: none forgotten but the update");
        assert!(dues(&m, T + 50 * HOUR) == ["pool:critical"]);
        let end = T + 51 * HOUR;
        m = step(&m, vec![], heard, end);
        assert!(m.values().all(|k| k.gone == Some(end)) && m["backup:copy:local"].hidden, "{m:?}");
        // … and from there as any other: the same one for a day, then forgotten
        assert_eq!(step(&m, there(&["backup:snapshot"]), heard, end + DAY - 1)["backup:snapshot"].first, T);
        assert!(step(&m, vec![], heard, end + DAY).is_empty());
    }

    /// The words of the phone and of the channels, by the owner's clock — and nothing of the error's text in them.
    #[test]
    fn the_words_name_what_is_wrong_and_what_to_do() {
        let dubai: Option<chrono_tz::Tz> = Some("Asia/Dubai".parse().unwrap());
        // 2026-12-25 03:05 UTC is 07:05 there
        let good = 1_798_167_900u64;
        let say = |v: Value| { let (t, b) = words(&v, good + 7 * HOUR + 600, dubai); assert!(!format!("{t}{b}").contains("INVENTED"), "{t} {b}"); format!("{t} | {b}") };
        let backup = |what: &str, place: &str, since: Value| json!({ "kind": "backup", "what": what, "place": place, "since": since, "error": { "at": good, "text": "Fatal: INVENTED" } });
        assert_eq!(say(backup("snapshot", "", json!(good))), "No data snapshots for 7 h | the last snapshot — Dec 25 at 07:05; what to do is in “Inbox”");
        assert_eq!(say(backup("snapshot", "", Value::Null)), "No data snapshots | no snapshot has succeeded yet; what to do is in “Inbox”");
        assert_eq!(say(backup("snapshot", "", json!(good - 6 * DAY))), "No data snapshots for 6 d | the last snapshot — Dec 19 at 07:05; what to do is in “Inbox”");
        assert_eq!(say(backup("copy", "local", json!(good))), "No fresh backup | the last backup — Dec 25 at 07:05; what to do is in “Inbox”");
        assert_eq!(say(backup("copy", "local", Value::Null)), "No fresh backup | no backup has succeeded yet; what to do is in “Inbox”");
        assert_eq!(say(backup("copy", "remote", json!(good))), "The backup does not reach the external storage | the last backup there — Dec 25 at 07:05; what to do is in “Inbox”");
        assert_eq!(say(backup("copy", "remote", Value::Null)), "The backup does not reach the external storage | no backup has reached it yet; what to do is in “Inbox”");
        let off = |mut v: Value| { v["backups"] = json!(false); v["stopped"] = json!(false); v };
        assert_eq!(say(pool("full", 86)), "The server disk is 86% full | from 95% on, snapshots and backups stop — free some space");
        assert_eq!(say(off(pool("full", 86))), "The server disk is 86% full | free some space");
        assert_eq!(say(pool("critical", 96)), "The server disk is almost full: 96% | no new snapshots and backups are made; of the old snapshots the last ones are kept — free some space");
        assert_eq!(say(pool("critical", 94)), "The server disk is almost full: 94% | from 95% on, snapshots and backups stop — free some space", "two points below the limit the core makes snapshots again: the words do not deny it");
        assert_eq!(say(off(pool("critical", 96))), "The server disk is almost full: 96% | free some space: on a full disk everything stops");
        assert_eq!(say(update(T)), "The update was not applied | the new build did not answer in 45 s; the server went back to the previous one and works");
        let mut other = update(T); other["taken_back"] = json!(false);
        assert_eq!(say(other.clone()), "The update was not applied | build 20261225-def is running, and 20261226-abc was being installed");
        other["build"] = Value::Null;
        assert_eq!(say(other), "The update was not applied | build 20261225-def is running, and another one was being installed");
        let list = |what: &str| say(json!({ "kind": "unreadable", "what": what, "record": what }));
        assert_eq!(["agents", "routines", "channels", "bindings", "skills", "settings"].map(list), [
            "A list cannot be read: roles | changes are not accepted, scheduled runs are on hold", "A list cannot be read: routines | changes are not accepted, scheduled runs are on hold",
            "A list cannot be read: notification channels | changes are not accepted, notifications do not go to the channels", "A list cannot be read: channel bindings | changes are not accepted, notifications do not go to the channels",
            "A list cannot be read: skills | it is left as it is, changes are not accepted", "A list cannot be read: settings | it is left as it is, changes are not accepted"].map(String::from));
    }

    /// A core whose word of its troubles the test sets: None — it has no such route (404).
    type Says = Arc<Mutex<Option<Value>>>;
    async fn service() -> (Arc<App>, Says, std::path::PathBuf) {
        let says: Says = Arc::new(Mutex::new(Some(json!([]))));
        let s2 = says.clone();
        let router = axum::Router::new().route("/api/system/alerts", axum::routing::get(move || { let v = s2.lock().unwrap().clone(); async move { match v { Some(a) => (StatusCode::OK, axum::Json(json!({ "alerts": a }))), None => (StatusCode::NOT_FOUND, axum::Json(json!({}))) } } }));
        let (app, dir) = crate::ids::tests::app_over(router).await;
        (app, says, dir)
    }
    type Seen = Arc<Mutex<Vec<(String, HashMap<String, String>, usize)>>>;
    /// A device that answers with `code`; what reached it
    async fn device(app: &App, code: u16) -> Seen {
        let seen: Seen = Default::default();
        let base = crate::push::tests::mock_push(seen.clone()).await;
        crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("{base}/{code}"))).unwrap();
        seen
    }
    async fn looked(app: &Arc<App>, now: u64) { if let Some(h) = look(app, now).await { h.await.unwrap(); } }
    fn pushed(app: &App) -> Vec<Value> { app.push.sent.lock().unwrap().clone() }
    fn told(app: &App, id: &str) -> Option<u64> { with(app, |m| m.get(id).and_then(|k| k.told)) }

    /// End to end: the first look tells what stands — the push as the worker needs it, a life of days in the push service —, and the channels
    /// bound to everything hear the same words; the next looks say nothing until the day is out. The card carries the core's fields, stays
    /// as over for a day, and a restart of the service neither repeats what was told nor loses what was not.
    #[tokio::test]
    async fn a_trouble_reaches_the_phone_and_the_channels_once() {
        let (app, says, dir) = service().await;
        let seen = device(&app, 201).await;
        let channel = crate::channels::queue_for_tests(&app);
        *says.lock().unwrap() = Some(json!([snapshot()]));
        looked(&app, T).await;
        assert_eq!(pushed(&app).iter().map(|p| { let mut p = p.clone(); p["body"] = json!("…"); p }).collect::<Vec<_>>(), [json!({ "kind": "server", "title": "No data snapshots for 7 h", "body": "…", "tag": "srv-backup:snapshot", "renotify": true, "force": true, "url": "/agents/?section=inbox" })]);
        assert_eq!(seen.lock().unwrap()[0].1.get("ttl").map(String::as_str), Some("259200"), "three days");
        let lines = || app.store.outbox_pending(&channel).unwrap().into_iter().map(|j| format!("{}{}", j.msg.title, j.msg.line)).collect::<Vec<_>>();
        assert!(lines().len() == 1 && lines()[0].starts_with("No data snapshots for 7 h — the last snapshot — ") && !lines()[0].contains("INVENTED"), "{:?}", lines());
        for t in [30, HOUR, DAY - 1] { looked(&app, T + t).await; }
        assert_eq!((pushed(&app).len(), lines().len()), (1, 1));
        looked(&app, T + DAY).await;
        assert_eq!((pushed(&app).len(), lines().len()), (2, 2), "it lasts: said again");
        // the card: the core's fields under the key of the trouble
        let mut card = snapshot(); card["key"] = json!(format!("srv:backup:snapshot:{T}")); card["first"] = json!(T);
        assert_eq!(cards(&app), [card.clone()]);
        // the service starts anew: what was told is not told again, what came meanwhile is told at the first look
        *says.lock().unwrap() = Some(json!([snapshot(), update(T)]));
        let again = crate::ids::tests::reopen(&app);
        looked(&again, T + DAY + 60).await;
        assert_eq!(pushed(&again).iter().map(|p| p["tag"].clone()).collect::<Vec<_>>(), [json!(format!("srv-update:{T}"))]);
        // over: said so for a day, the newest that stands before it; then gone
        *says.lock().unwrap() = Some(json!([update(T)]));
        looked(&again, T + DAY + 90).await;
        card["over"] = json!(T + DAY + 90);
        assert_eq!(cards(&again).iter().map(|c| c["kind"].clone()).collect::<Vec<_>>(), ["update", "backup"]);
        assert_eq!(cards(&again)[1], card);
        looked(&again, T + 2 * DAY + 90).await;
        assert_eq!(cards(&again).len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Told is what a device took. No network: the trouble stays due, the push is tried again in an hour and not at every look, the channels
    /// — they have a queue of their own — hear of it once, and no device is forgotten for it. Nobody subscribed, or the switch off: there
    /// is nobody to tell, and turning it on a day later brings no old news at once.
    #[tokio::test]
    async fn a_push_no_device_took_is_tried_again_in_an_hour() {
        let (app, says, dir) = service().await;
        let channel = crate::channels::queue_for_tests(&app);
        // no answer at all
        let (_held, closed) = crate::push::tests::nobody();
        crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("http://{closed}/push/410"))).unwrap();
        *says.lock().unwrap() = Some(json!([pool("critical", 96)]));
        looked(&app, T).await;
        looked(&app, T + 30).await;
        assert_eq!((pushed(&app).len(), told(&app, "pool:critical")), (1, None));
        for h in 1..=10 { looked(&app, T + h * HOUR).await; }
        assert_eq!((pushed(&app).len(), app.store.outbox_pending(&channel).unwrap().len()), (11, 1), "once an hour; the channels once");
        let kept = crate::push::subs(&app.store);
        assert!(kept.len() == 1 && kept[0].fails == 0, "a server without a network forgets no device: {kept:?}");
        // (what is said of it names the push service, not the device's own address there: whoever has that can push to it)
        let r = crate::push::send(&app.http, &app.store, &json!({ "kind": "test" }), None).await;
        assert!(r.sent == 0 && r.errors.len() == 1 && r.errors[0].starts_with(&format!("{closed}: push service: ")) && !r.errors[0].contains("/push"), "{:?}", r.errors);
        // the network is back
        let seen = device(&app, 201).await;
        looked(&app, T + 11 * HOUR).await;
        assert_eq!((seen.lock().unwrap().len(), told(&app, "pool:critical")), (1, Some(T + 11 * HOUR)));
        let _ = std::fs::remove_dir_all(dir);
        // nobody to tell: told
        let (app, says, dir) = service().await;
        *says.lock().unwrap() = Some(json!([pool("full", 86)]));
        looked(&app, T).await;
        assert_eq!((pushed(&app).len(), told(&app, "pool:full")), (0, Some(T)), "no device");
        let seen = device(&app, 201).await;
        let off = crate::push::put_prefs(axum::extract::State(app.clone()), axum::Json(serde_json::from_value(json!({ "server": false })).unwrap())).await.unwrap().0;
        assert_eq!((off["server"].clone(), off["error"].clone()), (json!(false), json!(true)));
        *says.lock().unwrap() = Some(json!([pool("full", 86), snapshot()]));
        looked(&app, T + 30).await;
        assert_eq!((seen.lock().unwrap().len(), told(&app, "backup:snapshot")), (0, Some(T + 30)), "the switch off");
        assert_eq!(cards(&app).len(), 2, "the cards are there all the same");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The channels hear of a trouble by their own days, whatever becomes of the push: with the push service out of reach, or push keys that
    /// do not read, they are all the owner hears of it by. A line a day while it lasts, and none sooner: not at each try of the push, not
    /// after a restart of the service, not when the trouble goes and comes back.
    #[tokio::test]
    async fn the_channels_hear_of_it_daily_while_no_push_can_leave() {
        let (_held, closed) = crate::push::tests::nobody();
        for keys in [true, false] {
            let (app, says, dir) = service().await;
            let channel = crate::channels::queue_for_tests(&app);
            // (the lines since the last count: taken out as sent ones are)
            let lines = |app: &App| { let n = app.store.outbox_pending(&channel).unwrap().len(); app.store.exec_for_test("DELETE FROM notify_outbox").unwrap(); n };
            crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("http://{closed}/push/1"))).unwrap();
            if !keys { app.store.put_text("push.vapid", "{\"public\""); }
            *says.lock().unwrap() = Some(json!([snapshot()]));
            let mut days = vec![];
            for d in 0..4 { for h in [0, 1, 12, 23] { looked(&app, T + d * DAY + h * HOUR).await; } days.push(lines(&app)); }
            assert_eq!((days, pushed(&app).len(), told(&app, "backup:snapshot")), (vec![1; 4], 16, None), "the keys read: {keys}");
            let (t, again) = (T + 4 * DAY, crate::ids::tests::reopen(&app));
            looked(&again, t - 60).await;
            assert_eq!(lines(&again), 0, "a restart within the day");
            looked(&again, t).await;
            assert_eq!(lines(&again), 1);
            for h in 1..=6 { *says.lock().unwrap() = Some(if h % 2 == 1 { json!([]) } else { json!([snapshot()]) }); looked(&again, t + h * HOUR).await; }
            assert_eq!(lines(&again), 0, "gone and back three times");
            looked(&again, t + DAY).await;
            assert_eq!(lines(&again), 1);
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// What was told and hidden while the store refused writes — a full disk is one of the troubles — is written once it takes them, though
    /// nothing has changed since: after a restart nothing is told twice, and no hidden card is back.
    #[tokio::test]
    async fn what_the_store_refused_is_written_once_it_works() {
        let (app, says, dir) = service().await;
        device(&app, 201).await;
        // (the keys are made when a device subscribes, long before)
        crate::push::vapid(&app.store).unwrap();
        *says.lock().unwrap() = Some(json!([update(T), snapshot(), pool("full", 86)]));
        app.store.read_only(true);
        looked(&app, T).await;
        hide(&app, &format!("srv:pool:full:{T}"));
        looked(&app, T + 30).await;
        assert_eq!((pushed(&app).len(), app.store.kv_text(KV)), (3, None));
        app.store.read_only(false);
        looked(&app, T + 60).await;
        let again = crate::ids::tests::reopen(&app);
        looked(&again, T + 90).await;
        assert_eq!((pushed(&again).len(), cards(&again).len()), (0, 2));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A store that refuses writes — a full disk is one of the troubles — does not make a push repeat; and a device that hangs is not sent
    /// the same trouble by the next look: one telling at a time.
    #[tokio::test]
    async fn a_trouble_is_not_told_twice() {
        let (app, says, dir) = service().await;
        let seen = device(&app, 201).await;
        *says.lock().unwrap() = Some(json!([pool("critical", 97)]));
        // (the keys are made when a device subscribes, long before)
        crate::push::vapid(&app.store).unwrap();
        app.store.read_only(true);
        for t in 0..5 { looked(&app, T + 30 * t).await; }
        app.store.read_only(false);
        assert_eq!((pushed(&app).len(), seen.lock().unwrap().len()), (1, 1));
        let _ = std::fs::remove_dir_all(dir);
        let (app, says, dir) = service().await;
        let (hits, gate) = (Arc::new(std::sync::atomic::AtomicUsize::new(0)), Arc::new(tokio::sync::Notify::new()));
        let (h2, g2) = (hits.clone(), gate.clone());
        let slow = axum::Router::new().fallback(move || { let (h, g) = (h2.clone(), g2.clone()); async move { h.fetch_add(1, Ordering::SeqCst); g.notified().await; StatusCode::CREATED } });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, slow).await.unwrap(); });
        crate::push::upsert(&app.store, crate::push::tests::fake_sub(&format!("http://{addr}/push/slow"))).unwrap();
        *says.lock().unwrap() = Some(json!([pool("critical", 97)]));
        let first = look(&app, T).await.expect("told");
        // (two hours on by the clock of the looks, and the device has not answered yet)
        for t in [30, 2 * HOUR] { assert!(look(&app, T + t).await.is_none()); }
        gate.notify_one();
        first.await.unwrap();
        assert_eq!((hits.load(Ordering::SeqCst), told(&app, "pool:critical")), (1, Some(T)));
        assert!(look(&app, T + 2 * HOUR + 30).await.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The owner hides a card (`POST …/inbox/dismiss`): nothing more is said of it while it lasts, a restart and a month included. A card that
    /// said "over" is put away with its trouble: when that comes back it is told. What the core does not say of the backups under a
    /// critical pool is no "over", nor is a pool full before it.
    #[tokio::test]
    async fn a_hidden_trouble_is_not_said_again_and_silence_is_not_over() {
        let (app, says, dir) = service().await;
        device(&app, 201).await;
        let hide = |app: &Arc<App>, key: String| { let app = app.clone(); async move { crate::watch::dismiss(axum::extract::State(app), axum::Json(serde_json::from_value(json!({ "key": key })).unwrap())).await.map(|v| v.0) } };
        *says.lock().unwrap() = Some(json!([pool("full", 86), snapshot()]));
        looked(&app, T).await;
        assert_eq!(pushed(&app).len(), 2);
        assert_eq!(hide(&app, format!("srv:pool:full:{T}")).await.unwrap()["ok"], true);
        assert_eq!(cards(&app).iter().map(|c| c["what"].clone()).collect::<Vec<_>>(), ["snapshot"]);
        let again = crate::ids::tests::reopen(&app);
        for d in 1..=30 { looked(&again, T + d * DAY).await; }
        assert!(pushed(&again).iter().all(|p| p["tag"] == "srv-backup:snapshot") && pushed(&again).len() == 30, "{}", pushed(&again).len());
        assert!(crate::watch::dismissed(&again.store).is_empty(), "kept with the trouble, not among the keys forgotten in a week");
        assert_eq!(hide(&again, "srv:never:1".into()).await.unwrap()["ok"], true, "a card that is gone by now");
        assert_eq!(hide(&again, "server:x".into()).await.unwrap_err().0, StatusCode::BAD_REQUEST);
        // put away when it was over; back within the day — a new one
        let t = T + 31 * DAY;
        *says.lock().unwrap() = Some(json!([]));
        looked(&again, t).await;
        assert_eq!(cards(&again).iter().map(|c| c["over"].clone()).collect::<Vec<_>>(), [json!(t)]);
        hide(&again, format!("srv:backup:snapshot:{T}")).await.unwrap();
        assert!(cards(&again).is_empty());
        *says.lock().unwrap() = Some(json!([snapshot()]));
        looked(&again, t + HOUR).await;
        assert_eq!((pushed(&again).len(), told(&again, "backup:snapshot")), (31, Some(t + HOUR)));
        // the pool runs full: the core says nothing of the snapshot any more — nothing is over
        *says.lock().unwrap() = Some(json!([pool("critical", 96)]));
        looked(&again, t + 2 * HOUR).await;
        assert_eq!(cards(&again).iter().map(|c| c["what"].clone()).collect::<Vec<_>>(), ["critical"]);
        *says.lock().unwrap() = Some(json!([]));
        looked(&again, t + 3 * HOUR).await;
        assert_eq!(cards(&again).iter().map(|c| c["over"].clone()).collect::<Vec<_>>(), [json!(t + 3 * HOUR), json!(t + 3 * HOUR)], "both from the end of the critical level");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The core that does not answer, or has no such route, leaves what was known as it was; a list of this service's own is told of after two
    /// looks at which its record did not read, by the name of the list and of the record, and is over once it reads — a store that does not
    /// answer decides nothing.
    #[tokio::test]
    async fn a_silent_core_changes_nothing_and_a_list_is_told_after_two_looks() {
        let (app, says, dir) = service().await;
        device(&app, 201).await;
        *says.lock().unwrap() = Some(json!([snapshot()]));
        looked(&app, T).await;
        *says.lock().unwrap() = None;
        looked(&app, T + 30).await;
        assert_eq!((cards(&app).len(), cards(&app)[0].get("over")), (1, None));
        let text = "[{\"id\": \"rt_1\", \"token\": \"rt_INVENTED";
        app.store.put_text("routines", text);
        looked(&app, T + 60).await;
        assert_eq!(cards(&app).len(), 1, "one look is not enough");
        looked(&app, T + 90).await;
        assert_eq!(cards(&app)[0], json!({ "key": format!("srv:unreadable:routines:{}", T + 90), "kind": "unreadable", "what": "routines", "record": "routines", "first": T + 90 }));
        assert_eq!(pushed(&app).last().unwrap()["title"], "A list cannot be read: routines");
        // … a restart with it standing: the first look has nothing to compare with, and does not call it over
        let again = crate::ids::tests::reopen(&app);
        looked(&again, T + 120).await;
        let stand = |app: &App| cards(app).iter().filter(|c| c.get("over").is_none()).count();
        assert_eq!((stand(&again), pushed(&again).len()), (2, 0));
        // the store does not answer (the table is away): nothing is known — nothing changes
        again.store.exec_for_test("ALTER TABLE kv RENAME TO kv_away").unwrap();
        looked(&again, T + 150).await;
        assert_eq!(stand(&again), 2);
        again.store.exec_for_test("ALTER TABLE kv_away RENAME TO kv").unwrap();
        assert_eq!(again.store.kv_text("routines").as_deref(), Some(text));
        again.store.put_kv("routines", &json!([])).unwrap();
        looked(&again, T + 180).await;
        assert_eq!(cards(&again).iter().map(|c| (c["what"].clone(), c.get("over").is_some())).collect::<Vec<_>>(), [(json!("snapshot"), false), (json!("routines"), true)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The cards are in "Inbox" (`server`), and the apps get the frame anew when a trouble comes — not before the hub has its first base
    /// snapshot: a derivation of no projects would make push take every old request for a new one after a restart.
    #[tokio::test]
    async fn the_cards_are_in_inbox_and_the_apps_hear_of_them() {
        let (app, says, dir) = service().await;
        *says.lock().unwrap() = Some(json!([pool("full", 86)]));
        app.hub.set_unloaded();
        looked(&app, T).await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(app.hub.derived().0, Value::Null, "nothing derived before the first base snapshot");
        assert_eq!(crate::api::inbox_from(&app, &[], &json!({})).await["server"], json!(cards(&app)));
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [] })]);
        let mut rx = app.hub.frames();
        *says.lock().unwrap() = Some(json!([pool("full", 87)]));
        looked(&app, T + 30).await;
        let frame = tokio::time::timeout(Duration::from_secs(5), async { loop { let v = rx.recv().await.unwrap(); if v["kind"] == "inbox" { return v } } }).await.expect("the frame");
        assert_eq!((frame["server"][0]["capacity"].clone(), frame["server"][0]["key"].clone()), (json!(87), json!(format!("srv:pool:full:{T}"))));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A press on a push about the server finds its card (`GET …/inbox`) when the projects cannot be listed: the core answers with an error, or
    /// hangs with its Coder longer than the app waits (20 s). The rest is what the hub holds — after a restart nothing. With no such card the
    /// error stays: an empty list would say that nobody waits.
    #[tokio::test]
    async fn the_cards_are_there_while_the_projects_cannot_be_listed() {
        let (stands, hangs) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (s2, h2) = (stands.clone(), hangs.clone());
        let router = axum::Router::new().route("/api/system/alerts", axum::routing::get(move || { let on = s2.load(Ordering::SeqCst); async move { axum::Json(json!({ "alerts": if on { vec![snapshot()] } else { vec![] } })) } }))
            .fallback(move || { let hangs = h2.load(Ordering::SeqCst); async move { if hangs { std::future::pending::<()>().await; } (StatusCode::BAD_GATEWAY, axum::Json(json!({ "error": "coder does not answer" }))) } });
        let (app, dir) = crate::ids::tests::app_over(router).await;
        app.hub.set_unloaded();
        looked(&app, T).await;
        let inbox = || crate::api::inbox(axum::extract::State(app.clone()));
        assert!(inbox().await.unwrap_err().1.now().contains("coder does not answer"));
        stands.store(true, Ordering::SeqCst);
        looked(&app, T + 30).await;
        let v = inbox().await.unwrap().0;
        assert_eq!((v["server"].clone(), v["waiting"].clone(), v["failed"].clone()), (json!(cards(&app)), json!([]), json!([])));
        assert_eq!(v["server"][0]["what"], "snapshot");
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "running", "sessions": [{ "id": "s1", "status": "error" }] })]);
        hangs.store(true, Ordering::SeqCst);
        tokio::time::pause();
        let t = tokio::time::Instant::now();
        let v = inbox().await.unwrap().0;
        assert!(t.elapsed() < Duration::from_secs(15), "{:?}", t.elapsed());
        assert_eq!((v["server"].as_array().unwrap().len(), v["failed"][0]["session"]["id"].clone()), (1, json!("s1")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The loop starts with the hub: without its line there no trouble would ever be told, and every test above calls `look` itself.
    #[tokio::test]
    async fn the_hub_starts_the_loop() {
        let (app, rec, dir) = crate::ids::tests::app_over_a_recorder().await;
        crate::hub::start(app.clone());
        let asked = || rec.seen().iter().any(|h| h == "GET /api/system/alerts");
        for _ in 0..150 { if asked() { break } tokio::time::sleep(Duration::from_millis(20)).await; }
        assert!(asked(), "{:?}", rec.seen());
        let _ = std::fs::remove_dir_all(dir);
    }
}
