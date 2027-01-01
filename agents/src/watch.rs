//! Workspace memory and long silent commands in "Inbox". The core's pressure watch does the work (states, ending a
//! process, the feed event); here its last action becomes a card, a conversation whose turn has been silent for hours
//! becomes another one, and both get a push. A card can be dismissed: the key is kept in the service kv.
use crate::store::Store;
use crate::{ApiError, App};
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

const KV_DISMISSED: &str = "inbox.dismissed";
/// "A process was ended" stays in "Inbox" for a day
const DONE_TTL: u64 = 24 * 3600;
/// "Stands at the limit" stays while it does and an hour after
const STALLED_TTL: u64 = 3600;
/// Dismissed keys are forgotten after a week (their cards are long gone)
const DISMISSED_TTL: u64 = 7 * 24 * 3600;
/// Default threshold of a long command when the core does not say
const LONG_HOURS: f64 = 2.0;

pub fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

pub fn dismissed(store: &Store) -> HashMap<String, u64> { store.kv_or_default(KV_DISMISSED) }

pub fn dismiss_key(store: &Store, key: &str, now: u64) -> anyhow::Result<()> {
    let mut m = dismissed(store);
    m.retain(|_, at| now.saturating_sub(*at) < DISMISSED_TTL);
    m.insert(key.to_string(), now);
    store.put_kv(KV_DISMISSED, &json!(m))
}

/// The "long command" threshold of a project in seconds, 0 — off: the core's stand-wide value or the project override
pub fn long_secs(cfg: &Value, project: &str) -> u64 {
    let h = cfg.get("projects").and_then(|p| p.get(project)).and_then(|o| o.get("long_turn_hours")).and_then(|v| v.as_f64())
        .or_else(|| cfg.get("long_turn_hours").and_then(|v| v.as_f64()))
        .unwrap_or(LONG_HOURS);
    if cfg.get("enabled").and_then(|e| e.as_bool()) == Some(false) || h <= 0.0 { 0 } else { (h * 3600.0).round().max(1.0) as u64 }
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str { v.get(key).and_then(|x| x.as_str()).unwrap_or("") }
fn n(v: &Value, key: &str) -> u64 { v.get(key).and_then(|x| x.as_u64()).unwrap_or(0) }

fn session_title(p: &Value, id: &str) -> Option<String> {
    p.get("sessions")?.as_array()?.iter().find(|x| s(x, "id") == id).map(|x| s(x, "title").to_string()).filter(|t| !t.is_empty())
}

/// Cards from the watch's last action per workspace: a process ended by the watch or by the system (a day), the workspace
/// standing at its limit (while it does and an hour after)
pub fn memory_cards(projects: &[Value], dismissed: &HashMap<String, u64>, now: u64) -> Vec<Value> {
    let mut out = Vec::new();
    for p in projects {
        let name = s(p, "name");
        let Some(m) = p.get("memory").filter(|m| m.is_object()) else { continue };
        let Some(last) = m.get("last").filter(|l| l.is_object()) else { continue };
        let (kind, at, state) = (s(last, "kind"), n(last, "at"), s(m, "state"));
        let live = kind == "stalled" && state == "stalled";
        let age = now.saturating_sub(at);
        let show = match kind { "killed" | "oom" => age < DONE_TTL, "stalled" => live || age < STALLED_TTL, _ => false };
        let key = format!("mem:{name}:{at}");
        if !show || dismissed.contains_key(&key) { continue }
        let session = last.get("session").and_then(|x| x.as_str()).filter(|x| crate::ids::plain_id(x));
        out.push(json!({
            "key": key, "project": name, "kind": kind, "at": at, "cmd": s(last, "cmd"), "rss": n(last, "rss"), "procs": n(last, "procs"), "age_secs": n(last, "age_secs"),
            "stalled_secs": n(last, "stalled_secs"), "full60": last.get("full60").cloned().unwrap_or(json!(0)), "limit": n(last, "limit"), "note": last.get("note").cloned().unwrap_or(Value::Null),
            "session": session, "session_title": session.and_then(|id| session_title(p, id)),
            "live": live,
            // the owner's "end the process" button: the workspace is still not calm and there is somebody to end
            "can_kill": kind == "stalled" && state != "ok" && m.get("top").map(|t| t.is_object()).unwrap_or(false),
        }));
    }
    out.sort_by(|a, b| n(b, "at").cmp(&n(a, "at")));
    out
}

/// Long-command cards of one project at most (its longest silences): how many conversations are at work is the
/// workspace's word, and each card may cost a lookup at the core
pub const LONG_PER_PROJECT: usize = 20;

/// Conversations whose turn has produced no journal event for longer than the project's threshold, at most
/// `LONG_PER_PROJECT` of a project. `of_a_run` — of a project and a conversation: its turn is that of a step of a workflow, which speaks for its
/// steps itself (hub.rs; a turn the owner has begun there is told as in any conversation)
pub fn long_candidates(projects: &[Value], dismissed: &HashMap<String, u64>, now: u64, of_a_run: impl Fn(&str, &str) -> bool) -> Vec<Value> {
    let mut out = Vec::new();
    for p in projects {
        let name = s(p, "name");
        let limit = n(p, "long_turn_secs");
        if limit == 0 { continue }
        let mut mine: Vec<(u64, String, &Value)> = Vec::new();
        for sess in p.get("sessions").and_then(|x| x.as_array()).map(|a| a.as_slice()).unwrap_or(&[]) {
            if s(sess, "status") != "working" { continue }
            // the card looks its command up at the core by this id
            if !crate::ids::plain_id(s(sess, "id")) || of_a_run(name, s(sess, "id")) { continue }
            let since = n(sess, "updated_at");
            if since == 0 || now.saturating_sub(since) < limit { continue }
            let key = format!("long:{name}:{}:{since}", s(sess, "id"));
            if dismissed.contains_key(&key) { continue }
            mine.push((since, key, sess));
        }
        mine.sort_by_key(|(since, _, _)| *since);
        out.extend(mine.into_iter().take(LONG_PER_PROJECT).map(|(since, key, sess)| json!({ "key": key, "project": name, "session": sess, "since": since })));
    }
    out.sort_by(|a, b| n(a, "since").cmp(&n(b, "since")));
    out
}

/// The tool call still waiting for its result at the tail of a journal: "Bash: node gen-maps.mjs"
pub fn running_tool(events: &[Value]) -> Option<String> {
    let mut open: Vec<(String, String)> = Vec::new();
    for e in events {
        for b in e.get("content").and_then(|c| c.as_array()).cloned().unwrap_or_default() {
            match s(&b, "type") {
                "tool_use" => open.push((s(&b, "id").to_string(), crate::push::request_line(s(&b, "name"), b.get("input").unwrap_or(&Value::Null)))),
                "tool_result" => { let id = s(&b, "tool_use_id").to_string(); open.retain(|(i, _)| *i != id); }
                _ => {}
            }
        }
    }
    open.pop().map(|(_, line)| line)
}

/// Long-command cards with the running command looked up at the core, in the pass of `pass` (hub.rs `Pass`: a few of a
/// project at a time, all within its budget). What was found is kept in the hub by project and conversation for a minute —
/// what the workspace says of the turn (its `updated_at`) does not make the core be asked again; a project left to the
/// cache is not asked, and a card whose lookup did not end in time comes without its command.
pub async fn long_cards(app: &App, projects: &[Value], dismissed: &HashMap<String, u64>, now: u64, pass: &crate::hub::Pass) -> Vec<Value> {
    let jobs: Vec<_> = long_candidates(projects, dismissed, now, |p, id| app.hub.of_a_run(p, id)).into_iter().map(|mut c| async move {
        let (project, id, last_seq) = (s(&c, "project").to_string(), s(&c["session"], "id").to_string(), n(&c["session"], "last_seq"));
        let tool = match app.hub.long_tools.get(&project, &id) {
            Some(t) => t,
            None if app.hub.is_slow(&project) => None,
            None => {
                let path = format!("/projects/{project}/sessions/{id}/events?since={}&lite=1", last_seq.saturating_sub(60));
                match pass.ask(&project, app.core_get(&path)).await {
                    Some(r) => { let t = r.ok().and_then(|v| v.as_array().map(|a| running_tool(a))).flatten(); app.hub.long_tools.put(&project, &id, t.clone()); t }
                    None => None,
                }
            }
        };
        c["tool"] = json!(tool);
        c
    }).collect();
    futures_util::future::join_all(jobs).await
}

fn gib(b: u64) -> String {
    let g = b as f64 / 1_073_741_824.0;
    if g >= 1.0 { t!("{g:.1} GiB") } else { t!("{:.0} MiB", b as f64 / 1_048_576.0) }
}
fn dur(secs: u64) -> String {
    if secs >= 7200 { t!("{} h", secs / 3600) } else if secs >= 120 { t!("{} min", secs / 60) } else { t!("{secs} s") }
}

/// Push payloads for the cards that were not in the previous "Inbox"
pub fn push_payloads(inbox: &Value, prev: &std::collections::HashSet<String>, now: u64) -> Vec<Value> {
    let mut out = Vec::new();
    for c in inbox.get("memory").and_then(|m| m.as_array()).cloned().unwrap_or_default() {
        if prev.contains(s(&c, "key")) { continue }
        let (project, cmd) = (s(&c, "project"), s(&c, "cmd"));
        // a group of processes (a browser with its tabs) is named by one of them, the rest are counted
        let more = match n(&c, "procs") { 0 | 1 => String::new(), k => t!(" (+{} of the same group)", k - 1) };
        let (title, body) = match s(&c, "kind") {
            "killed" => (
                if s(&c, "note") == "host" { t!("{project}: a process was ended — the server was out of memory") } else { t!("{project}: a process was ended — the workspace stood at its memory limit") },
                t!("{cmd}{more} — {}, ran {}", gib(n(&c, "rss")), dur(n(&c, "age_secs"))),
            ),
            "oom" => (t!("{project}: a process was ended by the system — out of memory"), if cmd.is_empty() { t!("workspace limit {}", gib(n(&c, "limit"))) } else { format!("{cmd} — {}", gib(n(&c, "rss"))) }),
            _ => (t!("{project}: the workspace stands at its memory limit"), if cmd.is_empty() { t!("limit {}", gib(n(&c, "limit"))) } else { t!("largest process: {cmd}{more} — {}", gib(n(&c, "rss"))) }),
        };
        let url = match c.get("session").and_then(|x| x.as_str()) { Some(id) => format!("/agents/?open={project}/{id}"), None => "/agents/?section=inbox".to_string() };
        out.push(json!({ "kind": "memory", "title": title, "body": body, "project": project, "id": c.get("session").cloned().unwrap_or(Value::Null), "tag": format!("mem-{project}"), "renotify": true, "url": url }));
    }
    for c in inbox.get("long").and_then(|m| m.as_array()).cloned().unwrap_or_default() {
        if prev.contains(s(&c, "key")) { continue }
        let (project, sess) = (s(&c, "project"), &c["session"]);
        let (id, title) = (s(sess, "id"), if s(sess, "title").is_empty() { t!("chat") } else { s(sess, "title") });
        let body = match c.get("tool").and_then(|t| t.as_str()) { Some(t) => t.to_string(), None => t!("{project}: a turn with no events") };
        out.push(json!({ "kind": "long", "title": t!("{title}: command running for {}", dur(now.saturating_sub(n(&c, "since")))), "body": body, "project": project, "id": id, "tag": format!("long-{id}"), "url": crate::push::place(&c["session"], &project, &id),
            "actions": [{ "action": "open", "title": t!("Open") }, { "action": "interrupt", "title": t!("Interrupt the turn") }] }));
    }
    out
}

pub fn keys(inbox: &Value) -> std::collections::HashSet<String> {
    ["memory", "long"].iter().flat_map(|k| inbox.get(*k).and_then(|m| m.as_array()).cloned().unwrap_or_default()).map(|c| s(&c, "key").to_string()).collect()
}

#[derive(Deserialize)]
pub struct DismissBody { pub key: String }

/// `POST /agents/api/inbox/dismiss` — hide a memory card, stop reminding about a long command (until the turn moves on) or of a trouble of the
/// server (while it lasts: troubles.rs keeps that with the trouble — a week from now, when the keys below are forgotten, it may still stand)
pub async fn dismiss(State(app): State<Arc<App>>, Json(b): Json<DismissBody>) -> Result<Json<Value>, ApiError> {
    if !["mem:", "long:", "srv:"].iter().any(|p| b.key.starts_with(p)) || b.key.len() > 300 { return Err(ApiError(StatusCode::BAD_REQUEST, said!("unknown card").into())) }
    if b.key.starts_with("srv:") { crate::troubles::hide(&app, &b.key); } else { dismiss_key(&app.store, &b.key, now_secs())?; }
    crate::hub::refresh_derived(app.clone());
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (Store, std::path::PathBuf) { let dir = std::env::temp_dir().join(format!("agents-watch-{}-{}", std::process::id(), uuid::Uuid::new_v4())); (Store::open(&dir).unwrap(), dir) }

    fn project(name: &str, state: &str, last: Value, sessions: Value) -> Value {
        json!({ "name": name, "long_turn_secs": 7200, "sessions": sessions,
            "memory": { "used": 4_000_000_000u64, "limit": 4_294_967_296u64, "state": state, "action": "kill", "top": { "cmd": "node hog.js", "rss": 2_000_000_000u64 }, "last": last } })
    }

    #[test]
    fn memory_cards_follow_the_last_action() {
        let now = 1_800_000_000u64;
        let killed = json!({ "at": now - 60, "kind": "killed", "cmd": "node rust/tools/gen-maps.mjs", "rss": 2_791_728_742u64, "procs": 3, "age_secs": 172_800, "stalled_secs": 120, "full60": 62.0, "limit": 4_294_967_296u64, "session": "s1" });
        let sessions = json!([{ "id": "s1", "title": "Flights from Washington", "status": "working" }]);
        let ps = vec![project("alpha", "ok", killed.clone(), sessions.clone())];
        let cards = memory_cards(&ps, &HashMap::new(), now);
        assert_eq!(cards.len(), 1);
        let c = &cards[0];
        assert_eq!((s(c, "key"), s(c, "kind"), s(c, "cmd"), s(c, "session"), s(c, "session_title")), (format!("mem:alpha:{}", now - 60).as_str(), "killed", "node rust/tools/gen-maps.mjs", "s1", "Flights from Washington"));
        assert_eq!(n(c, "procs"), 3, "how many processes there were in the group is in the card");
        assert_eq!((c["live"].as_bool(), c["can_kill"].as_bool()), (Some(false), Some(false)));
        // a day later the card is gone; a dismissed one is gone at once
        assert!(memory_cards(&ps, &HashMap::new(), now + DONE_TTL).is_empty());
        let mut d = HashMap::new(); d.insert(format!("mem:alpha:{}", now - 60), now);
        assert!(memory_cards(&ps, &d, now).is_empty());

        // "stands at the limit": alive while the workspace is stalled (with the button), an hour after it calmed down, then gone
        let stalled = json!({ "at": now - 5000, "kind": "stalled", "cmd": "node hog.js", "rss": 2_000_000_000u64, "note": "notify", "limit": 4_294_967_296u64 });
        let live = memory_cards(&[project("beta", "stalled", stalled.clone(), json!([]))], &HashMap::new(), now);
        assert_eq!((live.len(), live[0]["live"].as_bool(), live[0]["can_kill"].as_bool(), s(&live[0], "note")), (1, Some(true), Some(true), "notify"));
        assert!(memory_cards(&[project("beta", "ok", stalled, json!([]))], &HashMap::new(), now).is_empty(), "it calmed down more than an hour ago");
        let recent = json!({ "at": now - 600, "kind": "stalled", "cmd": "node hog.js" });
        let calm = memory_cards(&[project("beta", "ok", recent, json!([]))], &HashMap::new(), now);
        assert_eq!((calm.len(), calm[0]["can_kill"].as_bool()), (1, Some(false)), "after a stall the card stays another hour, but there is nothing to end any more");
        // a conversation named by an id that is not plain: the card does not link it
        let odd = json!({ "at": now - 60, "kind": "killed", "cmd": "node hog.js", "session": "../../victim?" });
        assert_eq!(memory_cards(&[project("gamma", "ok", odd, json!([]))], &HashMap::new(), now)[0]["session"], Value::Null);
        // no watch data (a stopped workspace, an owner's server) — no cards
        assert!(memory_cards(&[json!({ "name": "host1", "memory": null }), json!({ "name": "x" })], &HashMap::new(), now).is_empty());
    }

    #[test]
    fn long_commands_and_thresholds() {
        let now = 1_800_000_000u64;
        let cfg = json!({ "enabled": true, "long_turn_hours": 2.0, "projects": { "e2e": { "long_turn_hours": 0.01 }, "quiet": { "long_turn_hours": 0 } } });
        assert_eq!((long_secs(&cfg, "alpha"), long_secs(&cfg, "e2e"), long_secs(&cfg, "quiet")), (7200, 36, 0));
        assert_eq!(long_secs(&json!({}), "alpha"), 7200, "the core has not answered — the default threshold");
        assert_eq!(long_secs(&json!({ "enabled": false, "long_turn_hours": 2.0 }), "alpha"), 0);

        let sessions = json!([
            { "id": "s1", "title": "Flights", "status": "working", "updated_at": now - 7500, "last_seq": 300 },
            { "id": "s2", "title": "A fresh one", "status": "working", "updated_at": now - 600 },
            { "id": "s3", "title": "Waiting", "status": "idle", "updated_at": now - 90_000 },
            { "id": "s4", "title": "Question", "status": "waiting", "updated_at": now - 90_000 },
        ]);
        let ps = vec![json!({ "name": "alpha", "long_turn_secs": 7200, "sessions": sessions.clone() }), json!({ "name": "quiet", "long_turn_secs": 0, "sessions": sessions })];
        let none = |_: &str, _: &str| false;
        let c = long_candidates(&ps, &HashMap::new(), now, none);
        assert_eq!(c.len(), 1, "only a turn with no events for longer than the threshold; waiting for the owner and finished chats are no “long command”");
        assert_eq!((s(&c[0], "key"), n(&c[0], "since")), (format!("long:alpha:s1:{}", now - 7500).as_str(), now - 7500));
        // "do not remind" holds until the turn moves on: a new event changes updated_at, hence the key
        let mut d = HashMap::new(); d.insert(s(&c[0], "key").to_string(), now);
        assert!(long_candidates(&ps, &d, now, none).is_empty());
        let moved = vec![json!({ "name": "alpha", "long_turn_secs": 7200, "sessions": [{ "id": "s1", "status": "working", "updated_at": now - 7300 }] })];
        assert_eq!(long_candidates(&moved, &d, now, none).len(), 1);
        // the turn of a step of a workflow is no card; it takes no other's place
        let many: Vec<Value> = (0..LONG_PER_PROJECT + 1).map(|i| json!({ "id": format!("s{i}"), "status": "working", "updated_at": now - 9000 + i as u64 })).collect();
        let many = vec![json!({ "name": "alpha", "long_turn_secs": 7200, "sessions": many })];
        let left: Vec<String> = long_candidates(&many, &HashMap::new(), now, |p, id| p == "alpha" && id == "s0").iter().map(|c| s(&c["session"], "id").to_string()).collect();
        assert_eq!((left.len(), left[0].as_str(), left[LONG_PER_PROJECT - 1].as_str()), (LONG_PER_PROJECT, "s1", format!("s{LONG_PER_PROJECT}").as_str()));
        // an id the card could not look its command up by is no card
        let odd = vec![json!({ "name": "alpha", "long_turn_secs": 7200, "sessions": [{ "id": "../../victim?", "status": "working", "updated_at": now - 7500 }, { "id": "%41bc", "status": "working", "updated_at": now - 7500 }] })];
        assert!(long_candidates(&odd, &HashMap::new(), now, none).is_empty());
    }

    #[test]
    fn running_tool_is_the_last_call_without_a_result() {
        let ev = vec![
            json!({ "kind": "assistant", "content": [{ "type": "text", "text": "starting it" }, { "type": "tool_use", "id": "t1", "name": "Read", "input": { "file_path": "/a" } }] }),
            json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": "ok" }] }),
            json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t2", "name": "Bash", "input": { "command": "node rust/tools/gen-maps.mjs" } }] }),
        ];
        assert_eq!(running_tool(&ev).as_deref(), Some("Bash: node rust/tools/gen-maps.mjs"));
        assert_eq!(running_tool(&ev[..2]), None);
        assert_eq!(running_tool(&[]), None);
    }

    #[test]
    fn push_only_for_new_cards() {
        let now = 1_800_000_000u64;
        let inbox = json!({
            "memory": [{ "key": "mem:alpha:1", "project": "alpha", "kind": "killed", "cmd": "node gen-maps.mjs", "rss": 2_791_728_742u64, "age_secs": 172_800, "session": "s1" },
                       { "key": "mem:beta:2", "project": "beta", "kind": "stalled", "cmd": "python3 hog.py", "rss": 900_000_000u64, "limit": 4_294_967_296u64, "session": null },
                       { "key": "mem:harbor:3", "project": "harbor", "kind": "oom", "cmd": "", "limit": 12_884_901_888u64, "session": null }],
            "long": [{ "key": "long:alpha:s1:5", "project": "alpha", "since": now - 7500, "tool": "Bash: node gen-maps.mjs", "session": { "id": "s1", "title": "Flights" } }],
        });
        assert_eq!(keys(&inbox).len(), 4);
        let all = push_payloads(&inbox, &Default::default(), now);
        assert_eq!(all.len(), 4);
        assert_eq!((s(&all[0], "kind"), s(&all[0], "url"), s(&all[0], "body")), ("memory", "/agents/?open=alpha/s1", "node gen-maps.mjs — 2.6 GiB, ran 48 h"));
        assert!(s(&all[0], "title").contains("alpha") && s(&all[0], "title").contains("a process was ended"));
        assert_eq!((s(&all[1], "url"), s(&all[1], "body")), ("/agents/?section=inbox", "largest process: python3 hog.py — 858 MiB"));
        assert!(s(&all[2], "title").contains("was ended by the system") && s(&all[2], "body").contains("12.0 GiB"));
        assert_eq!((s(&all[3], "kind"), s(&all[3], "title"), s(&all[3], "body"), s(&all[3]["actions"][1], "action")), ("long", "Flights: command running for 2 h", "Bash: node gen-maps.mjs", "interrupt"));
        // what was already in the previous "Inbox" is not sent again
        let prev = keys(&inbox);
        assert!(push_payloads(&inbox, &prev, now).is_empty());
        // a group of processes is named by one of them; ended for the host's sake — the title says so
        let host = json!({ "memory": [{ "key": "mem:gamma:9", "project": "gamma", "kind": "killed", "note": "host", "cmd": "chrome-headless-shell --headless", "rss": 2_254_857_830u64, "procs": 8, "age_secs": 600, "session": null }] });
        let one = push_payloads(&host, &Default::default(), now);
        assert_eq!((s(&one[0], "title"), s(&one[0], "body")), ("gamma: a process was ended — the server was out of memory", "chrome-headless-shell --headless (+7 of the same group) — 2.1 GiB, ran 10 min"));
    }

    #[test]
    fn dismissed_keys_persist_and_expire() {
        let (st, dir) = store();
        assert!(dismissed(&st).is_empty());
        dismiss_key(&st, "mem:alpha:1", 1000).unwrap();
        dismiss_key(&st, "long:alpha:s1:5", 1000 + DISMISSED_TTL - 1).unwrap();
        assert_eq!(dismissed(&st).len(), 2);
        dismiss_key(&st, "mem:beta:2", 1000 + DISMISSED_TTL + 5).unwrap();
        let d = dismissed(&st);
        assert!(!d.contains_key("mem:alpha:1") && d.contains_key("long:alpha:s1:5") && d.contains_key("mem:beta:2"), "older than a week — forgotten");
        let _ = std::fs::remove_dir_all(dir);
    }
}
