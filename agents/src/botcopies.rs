//! A bot's copies of a repository as the owner reads them: `GET /agents/api/bots/{id}/copies` — the adapter's own look at them
//! (agentd botcopies.rs `route`, `GET /v1/bots/{id}/copies` through the core's `bots_op`), what `list_workers` says of each copy
//! and when git was asked (`at`): the same whatever the bot asked, whatever its engine, on any device. It is the workspace's
//! word, checked as every word of it: at most `COPIES_MAX` copies, each by a name of the shape of one, once; every text one line
//! within its bound, no control or invisible character; every number a safe integer; the workers of a copy plain ids, at most
//! `WORKERS_MAX`. What is not what it says is left out — a field, a copy. A workspace that is stopped is said so (409); an
//! adapter or a core of before has no route (the core's "not found" — 502), and the app goes on without it.
use crate::bots;
use crate::{ApiError, App};
use axum::extract::{Path, State};
use axum::Json;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::sync::Arc;

/// At most so many copies (agentd's `COPIES_MAX`).
const COPIES_MAX: usize = 10;
/// At most so many workers named in a copy.
const WORKERS_MAX: usize = 16;
/// The largest integer a client's JSON keeps exactly (2^53 − 1).
const SAFE_MAX: u64 = 9_007_199_254_740_991;
/// The texts of a copy and their bounds: its branch, its path, the main copy's branch it was made from, the branch it is on
/// when not its own (agentd gives 100 and the ellipsis), what kept git from answering.
const TEXTS: [(&str, usize); 5] = [("branch", 200), ("path", 400), ("from", 101), ("branch_now", 101), ("error", 700)];
const COUNTS: [&str; 5] = ["commits", "ahead", "uncommitted", "main_ahead", "hidden"];
const MARKS: [&str; 5] = ["gone", "merged", "in_main", "in_use", "removable"];

fn safe(v: Option<&Value>) -> Option<u64> { v.and_then(|x| x.as_u64()).filter(|n| *n <= SAFE_MAX) }

/// The name of a copy (agentd botcopies.rs `valid_name`): Latin letters, digits, `-`, `_`, `.`, at most 64, not from a dot.
fn valid_name(n: &str) -> bool { !n.is_empty() && n.len() <= 64 && !n.starts_with('.') && n.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)) }

/// One copy as the owner gets it; None — no name of the shape of one: it is left out.
fn one(raw: &Value) -> Option<Value> {
    let o = raw.as_object()?;
    let name = o.get("copy")?.as_str().filter(|n| valid_name(n))?;
    let mut v = Map::new();
    v.insert("copy".into(), json!(name));
    for (k, max) in TEXTS { if let Some(t) = o.get(k).and_then(|t| t.as_str()).map(|t| crate::botitems::line(t, max)).filter(|t| !t.is_empty()) { v.insert(k.into(), json!(t)); } }
    if let Some(b) = o.get("base").and_then(|b| b.as_str()).filter(|b| (7..=64).contains(&b.len()) && b.bytes().all(|c| c.is_ascii_hexdigit())) { v.insert("base".into(), json!(b)); }
    for k in COUNTS { if let Some(n) = safe(o.get(k)) { v.insert(k.into(), json!(n)); } }
    for k in MARKS { if let Some(b) = o.get(k).and_then(|b| b.as_bool()) { v.insert(k.into(), json!(b)); } }
    if let Some(ws) = o.get("workers").and_then(|w| w.as_array()) {
        let mut seen = HashSet::new();
        let ws: Vec<&str> = ws.iter().filter_map(|w| w.as_str()).filter(|w| crate::ids::plain_id(w) && seen.insert(*w)).take(WORKERS_MAX).collect();
        if !ws.is_empty() { v.insert("workers".into(), json!(ws)); }
    }
    Some(Value::Object(v))
}

/// The adapter's look at a bot's copies, checked: `{at, copies, copies_max, error?}` — `at` a time the app may count with or
/// null, a copy once by its name.
pub(crate) fn checked(v: &Value) -> Value {
    let mut seen = HashSet::new();
    let copies: Vec<Value> = v.get("copies").and_then(|c| c.as_array()).map(|a| a.iter().take(COPIES_MAX * 4).filter_map(one).filter(|c| seen.insert(c["copy"].as_str().unwrap_or_default().to_string())).take(COPIES_MAX).collect()).unwrap_or_default();
    let mut out = json!({ "at": safe(v.get("at")), "copies": copies, "copies_max": safe(v.get("copies_max")).filter(|n| *n <= COPIES_MAX as u64) });
    if let Some(e) = v.get("error").and_then(|e| e.as_str()).map(|e| crate::botitems::line(e, 700)).filter(|e| !e.is_empty()) { out["error"] = json!(e); }
    out
}

/// `GET /agents/api/bots/{id}/copies`: the bot's copies as its adapter looks at them now (or looked within ten seconds), checked.
pub async fn list(State(app): State<Arc<App>>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let b = bots::one(&app, &id)?;
    let v = bots::agentd_call(&app, &b, reqwest::Method::GET, "copies", None).await?;
    Ok(Json(checked(&v)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    const W1: &str = "3d000001-0000-4000-8000-000000000001";
    const W2: &str = "3d000002-0000-4000-8000-000000000002";

    /// What the adapter says of the copies comes to the owner as it is; what a hostile workspace sends is cut to its bounds or
    /// left out — a field, a copy —, and never takes the answer with it.
    #[test]
    fn the_copies_come_to_the_owner_checked() {
        let good = json!({ "copy": "bot-pilot-fix-auth-3f2a", "branch": "bot/pilot/fix-auth-3f2a", "path": "/home/coder/orbit/.worktrees/bot-pilot-fix-auth-3f2a", "base": "a1b2c3d", "from": "main",
            "commits": 2, "merged": false, "ahead": 2, "uncommitted": 1, "main_ahead": 3, "workers": [W1], "in_use": true, "removable": false });
        let gone = json!({ "copy": "bot-pilot-old-run-1a2b", "branch": "bot/pilot/old-run-1a2b", "path": "/home/coder/orbit/.worktrees/bot-pilot-old-run-1a2b", "base": "b2c3d4e", "gone": true, "removable": false });
        let merged = json!({ "copy": "bot-pilot-docs-9c1e", "branch": "bot/pilot/docs-9c1e", "path": "/w/.worktrees/bot-pilot-docs-9c1e", "base": "c3d4e5f", "commits": 1, "merged": false, "in_main": true, "ahead": 1, "uncommitted": 0, "main_ahead": 0, "hidden": 2, "branch_now": "main", "workers": [W2, W1], "removable": false });
        let v = json!({ "at": 1_795_000_000_000u64, "copies": [good, gone, merged], "copies_max": 4 });
        assert_eq!(checked(&v), v, "as agentd gives it");
        assert_eq!(checked(&json!({ "at": 1_795_000_000_000u64, "copies": [], "copies_max": 4, "error": "copies.json is not JSON of the right shape" }))["error"], json!("copies.json is not JSON of the right shape"));
        // a hostile one
        let long = format!("{}\u{202E}\nsecond\u{0007}", "š".repeat(5_000));
        let mut many = vec![
            json!({ "copy": "../../etc", "commits": 1 }), json!({ "copy": ".hidden" }), json!({ "branch": "no name" }), json!("text"),
            json!({ "copy": "bot-pilot-x-0001", "branch": long, "path": long, "base": "not-hex!", "from": 7, "commits": -1, "ahead": 1e300, "uncommitted": "many", "main_ahead": 9_007_199_254_740_992u64, "hidden": 1,
                "merged": "yes", "removable": 1, "gone": true, "workers": ["../x", W1, W1, 5, W2], "error": long, "evil": { "x": 1 } }),
            json!({ "copy": "bot-pilot-x-0001", "commits": 9 }),
        ];
        many.extend((0..30).map(|i| json!({ "copy": format!("c{i}") })));
        let got = checked(&json!({ "at": "now", "copies": many, "copies_max": 1000 }));
        assert_eq!((got["at"].clone(), got["copies_max"].clone()), (Value::Null, Value::Null));
        let copies = got["copies"].as_array().unwrap();
        assert_eq!(copies.len(), COPIES_MAX);
        assert_eq!(copies.iter().take(3).map(|c| c["copy"].as_str().unwrap()).collect::<Vec<_>>(), ["bot-pilot-x-0001", "c0", "c1"], "no copy without a name of the shape of one, a name once");
        let c = &copies[0];
        for (k, max) in [("branch", 200), ("path", 400), ("error", 700)] { let t = c[k].as_str().unwrap(); assert!(t.chars().count() == max && !t.chars().any(|ch| ch.is_control() || ch == '\u{202E}'), "{k}"); }
        assert_eq!((c.get("base"), c.get("from"), c.get("commits"), c.get("ahead"), c.get("uncommitted"), c.get("main_ahead"), c["hidden"].clone(), c.get("merged"), c.get("removable"), c["gone"].clone(), c["workers"].clone(), c.get("evil")),
            (None, None, None, None, None, None, json!(1), None, None, json!(true), json!([W1, W2]), None));
        // not a list: no copies
        assert_eq!(checked(&json!({ "copies": { "c": 1 } }))["copies"], json!([]));
    }

    /// The route: the bot's copies through the core from its adapter, checked; a bot that is not there — 404; a stopped
    /// workspace — 409.
    #[tokio::test]
    async fn the_owner_reads_the_copies_of_a_bot() {
        let running = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (r, r2) = (running.clone(), running.clone());
        let router = axum::Router::new()
            .route("/api/projects/{p}", axum::routing::get(move |axum::extract::Path(p): axum::extract::Path<String>| { let r = r.clone(); async move { Json(json!({ "name": p, "workspace": { "status": if r.load(std::sync::atomic::Ordering::SeqCst) { "running" } else { "stopped" } } })) } }))
            .route("/api/projects/{p}/bots/{id}/copies", axum::routing::get(move |axum::extract::Path((p, id)): axum::extract::Path<(String, String)>| { let r = r2.clone(); async move {
                if !r.load(std::sync::atomic::Ordering::SeqCst) { return (StatusCode::BAD_GATEWAY, Json(json!({ "error": "agentd does not answer" }))) }
                if p != "orbit-api" || id != "a1b2c3d4e5f6" { return (StatusCode::NOT_FOUND, Json(json!({ "error": "bot: not found" }))) }
                (StatusCode::OK, Json(json!({ "at": 1_795_000_000_000u64, "copies": [{ "copy": "bot-pilot-docs-9c1e", "branch": "bot/pilot/docs-9c1e", "ahead": 2, "removable": false, "evil": 1 }, { "copy": "../x" }], "copies_max": 4 })))
            } }));
        let (app, dir) = crate::ids::tests::app_over(router).await;
        app.store.put_kv("bots", &json!([{ "id": "a1b2c3d4e5f6", "workspace": "orbit-api", "name": "Pilot", "slug": "pilot" }])).unwrap();
        let Json(v) = list(State(app.clone()), Path("a1b2c3d4e5f6".into())).await.unwrap();
        assert_eq!(v, json!({ "at": 1_795_000_000_000u64, "copies": [{ "copy": "bot-pilot-docs-9c1e", "branch": "bot/pilot/docs-9c1e", "ahead": 2, "removable": false }], "copies_max": 4 }));
        assert_eq!(list(State(app.clone()), Path("ffffffffffff".into())).await.unwrap_err().0, StatusCode::NOT_FOUND);
        running.store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(list(State(app.clone()), Path("a1b2c3d4e5f6".into())).await.unwrap_err().0, StatusCode::CONFLICT);
        let _ = std::fs::remove_dir_all(dir);
    }
}
