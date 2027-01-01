//! Search across conversations and simple chat export: the query words — all of them, separately, case-insensitive, the
//! Russian letter yo counted as ye; the agentd of running workspaces are polled in parallel (`GET /projects/{p}/search`),
//! simple chats — from SQLite with a linear pass (the volumes allow it, FTS is not needed). The answer is one row per
//! conversation with the last match and their count.
use crate::{App, ApiError};
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

#[derive(Deserialize)]
pub struct SearchQuery { #[serde(default)] pub q: String, #[serde(default = "d_limit")] pub limit: usize }
fn d_limit() -> usize { 30 }

pub fn norm(s: &str) -> String { s.to_lowercase().replace('ё', "е") }

pub(crate) fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b { b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char), _ => out.push_str(&format!("%{b:02X}")) }
    }
    out
}

/// A ±80-character snippet around the first occurrence
/// of the word.
pub fn snippet(text: &str, word: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let n: Vec<char> = norm(text).chars().collect();
    let w: Vec<char> = word.chars().collect();
    let pos = (0..n.len().saturating_sub(w.len()).saturating_add(1)).find(|&i| n[i..].starts_with(&w)).unwrap_or(0);
    let end_lim = chars.len().min(n.len());
    let start = pos.saturating_sub(80); let end = (pos + w.len() + 80).min(end_lim);
    let mut s: String = chars[start.min(end_lim)..end].iter().collect::<String>().replace('\n', " ");
    if start > 0 { s.insert(0, '…'); } if end < chars.len() { s.push('…'); }
    s
}

pub async fn search(State(app): State<Arc<App>>, Query(q): Query<SearchQuery>) -> Result<Json<Value>, ApiError> {
    let words: Vec<String> = norm(&q.q).split_whitespace().filter(|w| w.chars().count() >= 2).map(str::to_string).collect();
    if words.is_empty() { return Ok(Json(json!({ "q": q.q, "words": [], "hits": [], "stopped": [], "total": 0 }))) }
    let projects = app.core_get("/projects").await.unwrap_or(json!([]));
    let (mut running, mut stopped): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for p in projects.as_array().cloned().unwrap_or_default() {
        let name = p.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
        if name.is_empty() { continue }
        // the workspace status at the core is inside `workspace` ({status:
        // running|stopped|…})
        if p.pointer("/workspace/status").and_then(|s| s.as_str()) == Some("running") { running.push(name) } else { stopped.push(name) }
    }
    let mut futs = Vec::new();
    for p in running {
        let app = app.clone(); let (qs, words) = (q.q.clone(), words.clone());
        futs.push(tokio::spawn(async move {
            let mut r = tokio::time::timeout(Duration::from_secs(8), app.core_get(&format!("/projects/{p}/search?q={}&limit=50", encode(&qs)))).await;
            // (what stands behind the owner's words for the model alone is no find: chatfiles.rs)
            if let Ok(Ok(v)) = &mut r {
                for s in v.get_mut("sessions").and_then(|s| s.as_array_mut()).into_iter().flatten() {
                    let Some(id) = s.get("session").and_then(|i| i.as_str()).filter(|i| crate::ids::plain_id(i)).map(str::to_string) else { continue };
                    if let Some(hits) = s.get_mut("hits").and_then(|h| h.as_array_mut()).map(std::mem::take) {
                        // (… nor what the lines say over a message he replied to in a messenger, or has forwarded there: msgtext.rs)
                        let hits = hits.into_iter().map(|mut h| { if h["role"] == "user" { if let Some(t) = h["snippet"].as_str().map(crate::msgtext::headless) { h["snippet"] = json!(t); } } h }).collect();
                        s["hits"] = json!(crate::chatfiles::found(&app, &p, &id, hits, &words).await);
                    }
                }
            }
            (p, r)
        }));
    }
    let mut hits: Vec<Value> = Vec::new();
    for f in futs {
        let Ok((p, r)) = f.await else { continue };
        let Ok(Ok(v)) = r else { continue };
        for s in v.get("sessions").and_then(|s| s.as_array()).cloned().unwrap_or_default() {
            let hs = s.get("hits").and_then(|h| h.as_array()).cloned().unwrap_or_default();
            let Some(last) = hs.last() else { continue };
            let ts = last.get("ts").and_then(|t| t.as_u64()).or_else(|| s.get("updated_at").and_then(|u| u.as_u64()).map(|u| u * 1000)).unwrap_or(0);
            hits.push(json!({ "kind": "session", "project": p, "id": s.get("session"), "title": s.get("title"), "agent": s.get("agent"), "ts": ts, "seq": last.get("seq"), "role": last.get("role"), "snippet": last.get("snippet"), "count": hs.len(),
                // (a bot's place in a room: the hit opens the room — hub.rs `room_of`)
                "room": s.get("session").and_then(|i| i.as_str()).and_then(|i| app.hub.room_of(&p, i)) }));
        }
    }
    hits.extend(app.store.chat_search(&words, 500).unwrap_or_default());
    // the feeds of the rooms, whether their workspaces run or not
    let (a, w) = (app.clone(), words.clone());
    merge(&app, &mut hits, tokio::task::spawn_blocking(move || room_search(&a, &w, ROOM_LINES)).await.unwrap_or_default());
    let total = hits.len(); hits.truncate(q.limit.clamp(1, 200));
    Ok(Json(json!({ "q": q.q, "words": words, "hits": hits, "stopped": stopped, "total": total })))
}

/// The hits of all kinds, the newest first, with those in the feeds of the rooms (`feeds`): where the words stand in one, its bots' chats have the same once more, and are not named.
pub(crate) fn merge(app: &App, hits: &mut Vec<Value>, feeds: Vec<Value>) {
    hits.retain(|h| !h.get("room").and_then(|r| r.as_str()).is_some_and(|r| feeds.iter().any(|f| f["room"] == r)));
    hits.extend(feeds);
    hits.sort_by(|a, b| b.get("ts").and_then(|t| t.as_u64()).cmp(&a.get("ts").and_then(|t| t.as_u64())));
    rooms_once(app, hits);
}
/// So many of the newest lines of the rooms are looked at — a schedule of every quarter of an hour writes some two hundred a day —, and so many at once: the store is held for no longer than that.
const ROOM_LINES: usize = 20_000;
const ROOM_PAGE: usize = 500;
/// The words in the feeds of the rooms: in the messages, in the answers with what they ask, in the name of what a bot has set for himself — its text is on no
/// screen —, in no hidden line. One row for a room: its newest line that has them, and how many do. Of one that has begun anew two: what was said before that is
/// what he searches for when the bots have forgotten it, and their "I do not know" has the same words and is newer. (That row has an id of its own: a page takes
/// two rows of one id for a fault.)
pub(crate) fn room_search(app: &App, words: &[String], scan: usize) -> Vec<Value> {
    let all = app.store.read(|c| crate::rooms::rooms(c, "1", &[])).unwrap_or_default();
    let (mut hits, mut before, mut left): (Vec<Value>, i64, usize) = (Vec::new(), i64::MAX, scan);
    while left > 0 {
        let page = app.store.read(|c| Ok(c.prepare_cached("SELECT rowid, room, n, kind, text, json_extract(data, '$.asks'), json_extract(data, '$.job.name'), at FROM room_feed WHERE rowid < ?1 AND kind IN ('owner', 'answer', 'job') AND hid = 0 ORDER BY rowid DESC LIMIT ?2")?
            .query_map(rusqlite::params![before, left.min(ROOM_PAGE) as i64], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, Option<String>>(5)?, r.get::<_, Option<String>>(6)?, r.get::<_, i64>(7)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)).unwrap_or_default();
        let Some(last) = page.last() else { break };
        (before, left) = (last.0, left - page.len());
        for (_, room, n, kind, mut text, asks, name, at) in page {
            if kind == "job" { text = name.unwrap_or_default(); }
            for a in asks.and_then(|a| serde_json::from_str::<Vec<Value>>(&a).ok()).into_iter().flatten() { text.push('\n'); text.push_str(a["text"].as_str().unwrap_or("")); }
            let t = norm(&text);
            if !words.iter().all(|w| t.contains(w.as_str())) { continue }
            let anew = all.iter().find(|r| r.id == room).map_or(0, |r| r.anew);
            match hits.iter_mut().find(|h| h["room"] == room.as_str() && (h["n"].as_i64() > Some(anew)) == (n > anew)) {
                Some(h) => h["count"] = json!(h["count"].as_u64().unwrap_or(1) + 1),
                None => hits.push(json!({ "kind": "room", "id": if n > anew { room.clone() } else { format!("{room}:{anew}") }, "room": room, "n": n, "ts": at, "role": if kind == "owner" { "user" } else { "agent" }, "snippet": snippet(&text, &words[0]), "count": 1 })),
            }
        }
    }
    hits.retain_mut(|h| { let Some(r) = all.iter().find(|r| h["room"] == r.id.as_str()) else { return false }; (h["project"], h["title"]) = (json!(r.workspace), json!(r.name)); true });
    hits
}

/// The hits in the bots' chats of rooms: the owner's message stands in the chat of everyone it was to, and the hit opens the room — one of a room, the newest
/// (`hits` are sorted so), under the room's name; none of a room that is deleted. (Of its feed each: `room_search` has chosen them.)
pub(crate) fn rooms_once(app: &App, hits: &mut Vec<Value>) {
    let mut seen = std::collections::HashSet::new();
    hits.retain_mut(|h| {
        let Some(id) = h.get("room").and_then(|r| r.as_str()).map(str::to_string) else { return true };
        let Some(r) = app.store.read(|c| crate::rooms::room(c, &id)).ok().flatten().filter(|_| seen.insert((id, h["n"].as_i64()))) else { return false };
        h["title"] = json!(r.name);
        true
    });
}

#[derive(Deserialize)]
pub struct ExportQuery { #[serde(default)] pub format: String }

fn fmt_ts(v: i64) -> String {
    let secs = if v > 10_000_000_000 { v / 1000 } else { v };
    chrono::DateTime::from_timestamp(secs, 0).map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

/// Simple chat export: Markdown (default) or JSON {chat, messages}.
pub async fn chat_export(State(app): State<Arc<App>>, Path(id): Path<String>, Query(q): Query<ExportQuery>) -> Result<Response, ApiError> {
    let (chat, msgs) = crate::simplechat::load(&app, &id).map_err(|e| ApiError(StatusCode::NOT_FOUND, crate::i18n::said(&e)))?;
    let slug: String = chat.title.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect::<String>().split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    let base = if slug.is_empty() { format!("chat-{}", id.trim_start_matches("ch_").chars().take(8).collect::<String>()) } else { slug.chars().take(60).collect() };
    if q.format == "json" {
        let body = serde_json::to_string_pretty(&json!({ "chat": chat, "messages": msgs })).unwrap_or_default();
        return Ok(([(header::CONTENT_TYPE, "application/json; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{base}.json\""))], body).into_response());
    }
    let mut out = t!("# {}\n\n- Simple chat · model: {} · route: {}\n- Created: {} UTC · messages: {} · tokens {}↑ {}↓ · ${:.2}\n\n---\n\n",
        if chat.title.trim().is_empty() { id.clone() } else { chat.title.clone() }, chat.model, chat.route, fmt_ts(chat.created_at), msgs.len(), chat.tokens_in, chat.tokens_out, chat.cost_usd);
    for m in &msgs {
        let who = if m.role == "user" { t!("Owner") } else { t!("Model") };
        out.push_str(&format!("**{who}** · {}\n\n", fmt_ts(m.created_at)));
        if !m.attachments.is_empty() { out.push_str(&t!("_Attachments: {}_\n\n", m.attachments.iter().map(|a| a.name.clone()).collect::<Vec<_>>().join(", "))); }
        for tu in &m.tools {
            out.push_str(&format!("▸ **{}**: `{}`\n", tu.name, serde_json::to_string(&tu.args).unwrap_or_default().replace('`', "'").chars().take(300).collect::<String>()));
            let res: String = tu.result.chars().take(4000).collect();
            if !res.trim().is_empty() { out.push_str(&format!("<details><summary>{}</summary>\n\n```\n{}\n```\n\n</details>\n\n", if tu.ok { t!("result") } else { t!("error") }, res.trim_end())); }
        }
        if !m.text.trim().is_empty() { out.push_str(m.text.trim()); out.push_str("\n\n"); }
        // the two states kept in the error field are written in words, as the interface shows them
        match m.error.as_deref() {
            Some(crate::simplechat::STOPPED) => out.push_str(t!("_Stopped._\n\n")),
            Some(crate::simplechat::INTERRUPTED) => out.push_str(t!("_The answer was cut short by a service restart._\n\n")),
            Some(e) => out.push_str(&format!("⚠ {e}\n\n")),
            None => {}
        }
    }
    Ok(([(header::CONTENT_TYPE, "text/markdown; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{base}.md\""))], out).into_response())
}
