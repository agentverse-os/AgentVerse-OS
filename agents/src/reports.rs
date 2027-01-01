//! The agent's report box. An agent gets neither a key nor an address of a notification channel and goes nowhere itself. It has a box — a directory in its
//! workspace, `~/.cloudos/outbox/<conversation>/` — and a small script that puts a report there: `report.md` and the files next to it. This service looks into the
//! boxes of the conversations whose owner allowed reports, checks what was put (how many, how large, names and content that look like secrets), takes it out and
//! hands it to the channels bound to that conversation. The agent learns the outcome from the answer of the script; the owner sees every report as a line in the
//! conversation.
//!
//! Everything goes through the access to workspace files this service already has (the core's `fs` routes): nothing in
//! the workspaces has to change or restart.
//!
//! The boundary is the workspace, not the conversation: every program in a workspace runs as the same user, so any of
//! them can put a report into the box of a conversation that may report. What it cannot do is choose where the report
//! goes — that is fixed by the owner's bindings — or learn it: nothing written back into the workspace (the answer of
//! the script, the line in the conversation) names a channel or repeats the words of its service.
//!
//! The chat of a bot in a room has a box as well, open as long as the chat is there: no channel and no permission has a say in it. What it hands in goes into the
//! room (roomfiles.rs `report`), and nothing of it leaves the server.
//!
//! The main chat of a bot who answers in a messenger has an open one too: what he hands in goes into his topic there, and to no channel besides (msgfiles.rs
//! `report`).
use crate::channels::{self, MsgFile};
use crate::{chanfmt, App};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

pub const MAX_FILES: usize = 5;
pub const MAX_FILE: u64 = 20 * 1024 * 1024;
pub const PER_TURN: u32 = 5;
pub const PER_DAY: u32 = 20;
/// … of a bot in a room: a schedule may ask him for a file every quarter of an hour (roomjobs.rs), and the owner for as many as anywhere.
pub const ROOM_PER_DAY: u32 = 96 + PER_DAY;
/// The text of a report: longer ones are to be attached as a file.
const MAX_TEXT: usize = 200_000;
/// A box is looked into while its conversation is at work and this long after.
const LINGER: i64 = 90;
/// A report that has been lying in the box longer than this is nobody's news.
const REPORT_MAX_AGE: i64 = 15 * 60;
const ROOT: &str = "~/.cloudos/outbox";
const SCRIPT: &str = "~/.cloudos/bin/cloudos-report";
const KV_BOXES: &str = "notify.boxes";
/// The first line of the note that tells an agent about its box (the app folds the note away in the feed).
pub const INTRO_HEAD: &str = "# Reports to the owner";

/// The script in the workspace. It only moves files into the box and waits for the answer; it knows no address and no
/// key. Run with `sh`, so it needs no executable bit (the file API of the workspace sets none). A box is open while the
/// owner allows reports from its conversation (the `.open` mark, kept by the service): without it the script says so at
/// once instead of waiting for an answer that will not come.
const SCRIPT_BODY: &str = "#!/bin/sh\n# cloudos-report — hand a report (Markdown) and files over to the owner's notification channels.\n#   sh ~/.cloudos/bin/cloudos-report <box> <report.md> [file ...]\n# The script only puts the files into the box; a service outside the workspace checks and sends them.\nset -eu\nif [ \"$#\" -lt 2 ]; then echo \"usage: cloudos-report <box> <report.md> [file ...]\" >&2; exit 2; fi\nbox=\"$1\"; shift\nreport=\"$1\"; shift\ncase \"$box\" in \"\"|*[!A-Za-z0-9_-]*) echo \"cloudos-report: invalid box name\" >&2; exit 2;; esac\n[ -f \"$report\" ] || { echo \"cloudos-report: no such report file: $report\" >&2; exit 2; }\nroot=\"$HOME/.cloudos/outbox/$box\"\ni=0\nwhile [ ! -f \"$root/.open\" ]; do\n  i=$((i + 1))\n  if [ \"$i\" -gt 10 ]; then echo \"refused: the owner has not allowed reports from this chat or has turned them off already\"; exit 1; fi\n  sleep 1\ndone\nid=\"r-$(date +%s)-$$\"\ntmp=\"$root/.$id.tmp\"\nmkdir -p \"$tmp/files\"\ncp -- \"$report\" \"$tmp/report.md\"\nfor f in \"$@\"; do\n  [ -f \"$f\" ] || { echo \"cloudos-report: no such file: $f\" >&2; rm -rf \"${tmp:?}\"; exit 2; }\n  cp -- \"$f\" \"$tmp/files/\"\ndone\nmv \"$tmp\" \"$root/$id\"\ni=0\nwhile [ \"$i\" -lt 120 ]; do\n  if [ -f \"$root/$id.status\" ]; then\n    line=\"$(cat \"$root/$id.status\")\"; rm -f \"${root:?}/${id:?}.status\"\n    echo \"$line\"\n    case \"$line\" in sent*) exit 0;; *) exit 1;; esac\n  fi\n  sleep 1; i=$((i + 1))\ndone\necho \"cloudos-report: the service did not answer within 2 minutes; the report is still in the box and may go later\" >&2\nexit 3\n";

#[derive(Default, Clone)]
struct Count { day: i64, in_day: u32, turn: u64, in_turn: u32, told_limit: bool }
/// `owed` — the last look into the box of a room did not come to its end: it is looked into until one does, however long its bot has been at rest.
struct Active { at: i64, boxed: bool, retry_at: i64, owed: bool }
/// A box that did not read is asked for again after so long.
const AGAIN: i64 = if cfg!(test) { 0 } else { 30 };

/// What the boxes keep in the process. The daily count starts again with the service: a restart is rare, and the count
/// is a guard against a loop, not a ledger.
#[derive(Default)]
pub struct State {
    /// By "project:session": when the conversation was last seen at work, whether its box is known to exist
    active: Mutex<HashMap<String, Active>>,
    counts: Mutex<HashMap<String, Count>>,
    /// Reports already taken ("project:session:name"): one that could not be removed from the box is not sent twice
    taken: Mutex<HashSet<String>>,
    /// Workspaces that have the script, and when it was put
    scripts: Mutex<HashMap<String, i64>>,
    /// The boxes of the rooms' chats ("project:session") looked into since their workspace came: each once, whoever is at work
    rooms: Mutex<HashSet<String>>,
    /// The files of the rooms (roomfiles.rs), which have no place of their own in `App`
    pub(crate) files: crate::roomfiles::Work,
}

fn now() -> i64 { chrono::Utc::now().timestamp() }
fn short(s: &str, n: usize) -> String { let t: String = s.chars().take(n).collect(); if s.chars().count() > n { t + "…" } else { t } }

/// The note for the agent of a conversation: what the box is for and how to use it. `sid` is the name of the box.
pub fn intro(sid: &str) -> String {
    format!("{INTRO_HEAD}\nThe owner has allowed this chat to send them reports and files to their notification channel. To send one, write the report to a Markdown file and run\n`sh {SCRIPT} {sid} <report.md> [files…]`\nThe command waits for the answer and prints whether the report was accepted. Up to {MAX_FILES} files of {} MB each, up to {PER_TURN} reports a turn. Do not attach keys, tokens and files with secrets (.env, SSH keys) — such a report will not go. Send a report when the work whose result the owner wanted to know is finished, or when they asked for a file; do not write about trifles.", MAX_FILE / 1024 / 1024)
}

// ---------- workspace files through the core ----------

const FS_SECS: u64 = 15;
/// A request to the files of `project` at the core (`tail` — "", `/file`, `/mkdir`), judged and keyed as every request
/// to the core is (main.rs `App::core_request`).
fn fs_req(app: &App, method: reqwest::Method, project: &str, tail: &str) -> Result<reqwest::RequestBuilder> { app.core_request(method, &format!("/projects/{project}/fs{tail}")) }
async fn fs_fail(r: reqwest::Response) -> anyhow::Error {
    let code = r.status().as_u16();
    let text = r.text().await.unwrap_or_default();
    let msg = serde_json::from_str::<Value>(&text).ok().and_then(|v| crate::i18n::heard(&v)).unwrap_or_else(|| text.into());
    anyhow!(said!("core {code}: {}", msg.each(|w| short(w, 200))))
}
async fn fs_list(app: &App, project: &str, path: &str) -> Result<Vec<Value>> { Ok(fs_listed(app, project, path).await?.unwrap_or_default()) }
/// … None — an answer that broke off on its way: it comes as a good one with nothing in it (cloudd agentd.rs `json_answer`), and is no empty directory.
async fn fs_listed(app: &App, project: &str, path: &str) -> Result<Option<Vec<Value>>> {
    let r = app.core_send(fs_req(app, reqwest::Method::GET, project, "")?.query(&[("path", path)]).timeout(std::time::Duration::from_secs(FS_SECS))).await.map_err(|e| anyhow!(said!("the core does not answer: {e}")))?;
    if !r.status().is_success() { return Err(fs_fail(r).await); }
    let v: Value = r.json().await.unwrap_or(Value::Null);
    Ok(v.get("entries").and_then(|e| e.as_array()).cloned())
}
/// A file of a workspace, no larger than `cap`: read as it comes and dropped as soon as it turns out larger — what a
/// listing said about its size a moment ago binds nobody.
async fn fs_bytes(app: &App, project: &str, path: &str, cap: u64) -> Result<Vec<u8>> {
    let mut r = app.core_send(fs_req(app, reqwest::Method::GET, project, "/file")?.query(&[("path", path)]).timeout(std::time::Duration::from_secs(60))).await.map_err(|e| anyhow!(said!("the core does not answer: {e}")))?;
    if !r.status().is_success() { return Err(fs_fail(r).await); }
    let mut out: Vec<u8> = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(|e| anyhow!(said!("core: {e}")))? {
        if (out.len() + chunk.len()) as u64 > cap { bail!(said!("over {} MB", (cap / 1024 / 1024).max(1))); }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}
async fn fs_put(app: &App, project: &str, path: &str, body: Vec<u8>) -> Result<()> {
    let r = app.core_send(fs_req(app, reqwest::Method::PUT, project, "/file")?.query(&[("path", path)]).body(body).timeout(std::time::Duration::from_secs(FS_SECS))).await.map_err(|e| anyhow!(said!("the core does not answer: {e}")))?;
    if !r.status().is_success() { return Err(fs_fail(r).await); }
    Ok(())
}
async fn fs_mkdir(app: &App, project: &str, path: &str) -> Result<()> {
    let r = app.core_send(fs_req(app, reqwest::Method::POST, project, "/mkdir")?.json(&json!({ "path": path })).timeout(std::time::Duration::from_secs(FS_SECS))).await.map_err(|e| anyhow!(said!("the core does not answer: {e}")))?;
    if !r.status().is_success() { return Err(fs_fail(r).await); }
    Ok(())
}
async fn fs_rm(app: &App, project: &str, path: &str) -> Result<()> {
    let r = app.core_send(fs_req(app, reqwest::Method::DELETE, project, "")?.query(&[("path", path), ("recursive", "1")]).timeout(std::time::Duration::from_secs(FS_SECS))).await.map_err(|e| anyhow!(said!("the core does not answer: {e}")))?;
    if !r.status().is_success() { return Err(fs_fail(r).await); }
    Ok(())
}
/// A grey line in the conversation. It is kept in the conversation's journal — a file in the workspace — so nothing in
/// it names a channel or repeats what a channel's service answered.
async fn say(app: &App, project: &str, sid: &str, line: &str) {
    let req = match app.core_request(reqwest::Method::POST, &format!("/projects/{project}/sessions/{sid}/note")) { Ok(r) => r, Err(e) => { tracing::debug!("the line about the report was not written: {e:#}"); return } };
    let r = app.core_send(req.json(&json!({ "message": short(line, 300) })).timeout(std::time::Duration::from_secs(FS_SECS))).await;
    if let Err(e) = r { tracing::debug!("the line about the report was not written: {}", e.without_url()); }
}

/// The script and the root of the boxes in a workspace. Written again once a day: a workspace rebuilt from its
/// template has neither.
pub async fn ensure_script(app: &App, project: &str) {
    if !channels::plain_id(project) { return }
    if app.channels.reports.scripts.lock().unwrap().get(project).map(|t| now() - *t < 86400).unwrap_or(false) { return }
    let done = async {
        fs_mkdir(app, project, "~/.cloudos/bin").await?;
        fs_mkdir(app, project, ROOT).await?;
        fs_put(app, project, SCRIPT, SCRIPT_BODY.as_bytes().to_vec()).await
    }.await;
    match done { Ok(()) => { app.channels.reports.scripts.lock().unwrap().insert(project.to_string(), now()); } Err(e) => tracing::debug!("the report box in {project}: {e:#}") }
}

// ---------- a box is open while the owner allows reports ----------

/// The boxes that are open: (workspace, conversation, when it was opened).
fn boxes(app: &App) -> Vec<(String, String, i64)> { app.store.kv_or_default(KV_BOXES) }
fn save_boxes(app: &App, list: &[(String, String, i64)]) { let _ = app.store.put_kv(KV_BOXES, &json!(list)); }
fn remember_box(app: &App, project: &str, sid: &str) {
    let mut list = boxes(app);
    if !list.iter().any(|(p, s, _)| p == project && s == sid) { list.push((project.to_string(), sid.to_string(), now())); save_boxes(app, &list); }
}

/// Open the box of a conversation: the directory, the script, and the mark the script looks for. The box is remembered,
/// so that it is closed when the owner takes the permission back (or a "once" binding has done its work).
pub async fn open_box(app: &App, project: &str, sid: &str) {
    if !channels::plain_id(project) || !channels::plain_id(sid) { return }
    remember_box(app, project, sid);
    ensure_script(app, project).await;
    let dir = format!("{ROOT}/{sid}");
    let done = async { fs_mkdir(app, project, &dir).await?; fs_put(app, project, &format!("{dir}/.open"), now().to_string().into_bytes()).await }.await;
    if let Err(e) = done { tracing::debug!("box {project}/{sid} was not opened: {e:#} — it will be once the chat begins to work"); }
}
/// The room chat `sid` is a bot's place in, by the service's own record; none of a chat that is to go.
fn room_of(app: &App, project: &str, sid: &str) -> Option<String> { app.hub.room_of(project, sid).filter(|r| r != "gone" && crate::roomfiles::READY) }
/// The box of a room's chat is open before the bot is given a turn (roomfiles.rs `ready`): his tool puts a report into an open one alone. No script — his adapter has the tool. One that could not be opened now is opened at the first look
/// while he is at work.
pub(crate) async fn open_room(app: &App, project: &str, sid: &str) { if !boxes(app).iter().any(|(p, s, _)| p == project && s == sid) { put_open(app, project, sid).await; } }
async fn put_open(app: &App, project: &str, sid: &str) {
    if !channels::plain_id(project) || !channels::plain_id(sid) { return }
    let dir = format!("{ROOT}/{sid}");
    let done = async { fs_mkdir(app, project, &dir).await?; fs_put(app, project, &format!("{dir}/.open"), now().to_string().into_bytes()).await }.await;
    match done { Ok(()) => remember_box(app, project, sid), Err(e) => tracing::debug!("the room's box {project}/{sid} was not opened: {e:#}") }
}
/// Close the boxes that have no use any more: the conversation may not report (the owner took the permission back, a
/// "once" binding has done its work) or is over (a routine's run that ended; a conversation that was stopped or is
/// gone). The mark goes away, and the script of an agent that still remembers the box answers at once that reports are
/// off. A conversation that comes back to work has its box opened again at the first look. A workspace that is not
/// running is tried again later. `binds` None — they do not read now: nobody is known to have taken a permission back. The box of
/// a room's chat asks for no permission.
fn close_boxes(app: &App, binds: Option<&[channels::Binding]>) -> Vec<Work> {
    let list = boxes(app);
    if list.is_empty() { return vec![] }
    let running: HashSet<String> = app.hub.running();
    let alive: HashSet<String> = app.hub.sessions().into_iter().filter(|s| !matches!(s.status.as_str(), "exited" | "error")).map(|s| format!("{}:{}", s.project, s.id)).collect();
    let t = now();
    let mut shut: Vec<Work> = Vec::new();
    for (project, sid, at) in &list {
        let of_a_room = room_of(app, project, sid).is_some();
        if !running.contains(project) || !of_a_room && binds.is_none() { continue }
        let allowed = of_a_room || !channels::in_topics(app, project, sid).is_empty() || binds.is_some_and(|b| !channels::reports_to(app, b, project, sid).is_empty());
        // a conversation just made may not be in the snapshot yet: its box is not closed in its first minute
        let over = !alive.contains(&format!("{project}:{sid}")) && t - *at > 60;
        if !allowed || over { shut.push(Work { of: of_a_room.then(|| project.clone()), what: What::Shut(project.clone(), sid.clone()) }); }
    }
    shut
}
/// One of them. False — its workspace says nothing.
async fn close_box(app: &App, project: &str, sid: &str) -> bool {
    // closed when the mark is gone: removed now, or not there any more
    let rm = fs_rm(app, project, &format!("{ROOT}/{sid}/.open")).await;
    if rm.as_ref().is_err_and(silent) { return false }
    let closed = rm.is_ok() || fs_list(app, project, &format!("{ROOT}/{sid}")).await.map(|e| !e.iter().any(|x| x.get("name").and_then(|n| n.as_str()) == Some(".open"))).unwrap_or(false);
    // (another one may have been opened meanwhile)
    if closed { save_boxes(app, &boxes(app).into_iter().filter(|(p, s, _)| p != project || s != sid).collect::<Vec<_>>()); }
    true
}

/// One thing to be done at the boxes; `of` — the workspace, of the box of a room.
struct Work { of: Option<String>, what: What }
enum What { Shut(String, String), Look(Look) }
/// Nobody has answered: the request ran out of its time, or the core has not reached the adapter.
fn silent(e: &anyhow::Error) -> bool { matches!(crate::flowchat::off(e), crate::flowchat::Off::Away) }
/// All of `todo`: what is of no room one after another, as ever; beside it that of the rooms, each workspace by itself. One that takes requests and answers none is asked for nothing more this time: whatever goes on elsewhere does not
/// wait for it longer than for one answer.
async fn work_off(app: &Arc<App>, todo: Vec<Work>) {
    let mut lines: Vec<(Option<String>, Vec<What>)> = Vec::new();
    for w in todo { match lines.iter_mut().find(|l| l.0 == w.of) { Some(l) => l.1.push(w.what), None => lines.push((w.of, vec![w.what])) } }
    futures_util::future::join_all(lines.into_iter().map(|(of, line)| async move {
        let mut there = true;
        for w in line {
            if there || of.is_none() { there = match w { What::Shut(p, s) => close_box(app, &p, &s).await, What::Look(l) => look(app, l).await }; }
            else if let What::Look(l) = w { owe(app, &format!("{}:{}", l.project, l.sid), true, true); }
        }
    })).await;
}

// ---------- the note for the agent goes with the owner's next message ----------

/// `projects/<p>/sessions/<id>/prompt` (or `/queue`, `/edit`) of the core API → (project, session, is it an edit).
fn prompt_target(path: &str) -> Option<(String, String, bool)> {
    let p: Vec<&str> = path.trim_matches('/').split('/').collect();
    if p.len() == 5 && p[0] == "projects" && p[2] == "sessions" && matches!(p[4], "prompt" | "queue" | "edit") { Some((p[1].to_string(), p[3].to_string(), p[4] == "edit")) } else { None }
}
/// The text of a message as the owner typed it: the string, or the text blocks of a list of blocks.
fn typed(content: &Value) -> String {
    match content { Value::String(s) => s.clone(), Value::Array(b) => b.iter().filter_map(|x| x.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("\n"), _ => String::new() }
}
/// The owner's message on its way to a conversation whose agent has not been told about the box yet: the note is put
/// after the text (the first line of the first message becomes the name of the conversation — it must stay the
/// owner's). Returns the new body and the binding to mark once the core has taken the message. A body that is not
/// what we expect goes on untouched.
///
/// A command (`/model`, `/compact`…) is not a message for the agent: the note does not go with it. After `/clear` and
/// `/compact` the agent no longer remembers the note — it is to be told again with the next real message.
pub fn with_intro(app: &App, path: &str, body: &[u8]) -> Option<(Vec<u8>, String)> {
    let (project, session, edit) = prompt_target(path)?;
    // a bot's conversation learns of its reports from its tool and its rule (agentd botrequests.rs `send_report`, `REPORT_RULE`): the
    // note of the script — a shell command a dispatcher may not run — never comes to it where its adapter has the tool (`bot_reports` of
    // its health, botadapter.rs); an adapter of before has none, and its bot gets the note as before. The other ways into a conversation
    // carry no note: the host's inbox, the way of before of what came in (botinbox.rs `as_the_app`), the channels (they take presses and
    // handshakes, no messages)
    if crate::botadapter::of(app, &project)["bot_reports"].as_u64().unwrap_or(0) >= 1 && crate::bots::all(app).iter().any(|b| b.workspace == project && crate::botinbox::names_of(b, &session)) { return None }
    let mine = |b: &channels::Binding| b.scope == "session" && b.reports && b.project == project && b.session == session;
    let all = channels::bindings(app);
    if !all.iter().any(|b| mine(b)) { return None }
    let mut v: Value = serde_json::from_slice(body).ok()?;
    let text = typed(v.get("content")?);
    let said = text.trim();
    if said.starts_with('/') && !said.contains('\n') {
        if said == "/clear" || said.starts_with("/clear ") || said == "/compact" || said.starts_with("/compact ") {
            let mut all = all;
            for b in all.iter_mut().filter(|b| mine(b)) { b.intro_sent = false; }
            let _ = channels::save_bindings(app, &all);
        }
        return None;
    }
    // a message rewritten by the owner takes the conversation back to that point — the note may have been after it, so
    // an edit always carries the note again
    let b = all.into_iter().find(|b| mine(b) && (edit || !b.intro_sent))?;
    let note = intro(&session);
    let joined = |old: &str| if old.trim().is_empty() { note.clone() } else { format!("{old}\n\n---\n{note}") };
    match v.get_mut("content")? {
        Value::String(s) => { *s = joined(s); }
        Value::Array(blocks) => {
            match blocks.iter_mut().rev().find(|x| x.get("type").and_then(|t| t.as_str()) == Some("text")) {
                Some(t) => { let old = t.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string(); t["text"] = json!(joined(&old)); }
                None => blocks.push(json!({ "type": "text", "text": note })),
            }
        }
        _ => return None,
    }
    Some((serde_json::to_vec(&v).ok()?, b.id))
}
/// `projects/<p>/sessions/<id>/engine` of the core API → (project, session): the chat's choice of another engine.
pub(crate) fn engine_target(path: &str) -> Option<(&str, &str)> {
    let p: Vec<&str> = path.trim_matches('/').split('/').collect();
    (p.len() == 5 && p[0] == "projects" && p[2] == "sessions" && p[4] == "engine").then(|| (p[1], p[3]))
}
/// The chat's next message goes to another engine, by the core's answer to the choice (`switched`: `message`, `now`): that one has not been
/// told of the box, whatever the retelling holds of it — the note goes with the message anew, as after `/clear`.
pub(crate) fn engine_chosen(app: &App, path: &str, answer: &[u8]) {
    let Some((project, session)) = engine_target(path) else { return };
    let goes = serde_json::from_slice::<Value>(answer).ok().is_some_and(|v| matches!(v.get("switched").and_then(|w| w.as_str()), Some("message" | "now")));
    let mut all = channels::bindings(app);
    let mut told = all.iter_mut().filter(|b| b.scope == "session" && b.project == project && b.session == session && b.intro_sent).peekable();
    if !goes || told.peek().is_none() { return }
    for b in told { b.intro_sent = false; }
    let _ = channels::save_bindings(app, &all);
}
/// The core took the message: the agent of that conversation knows about its box now.
pub async fn intro_delivered(app: &App, binding: &str) {
    let mut all = channels::bindings(app);
    let Some((project, session)) = all.iter().find(|b| b.id == binding).map(|b| (b.project.clone(), b.session.clone())) else { return };
    // one note serves every channel bound to the conversation
    for b in all.iter_mut().filter(|b| b.scope == "session" && b.project == project && b.session == session) { b.intro_sent = true; }
    let _ = channels::save_bindings(app, &all);
    open_box(app, &project, &session).await;
}

// ---------- looking into the boxes ----------

/// One look: the boxes of the conversations that may report and are at work (or were a moment ago). An idle
/// conversation costs nothing here — a report is put by the script, and the script waits for the answer inside a turn.
/// The boxes of the rooms' chats first: no channel holds them.
pub async fn sweep(app: &Arc<App>) {
    let t = now();
    crate::roomfiles::tidy(app, t * 1000);
    crate::roomfiles::strays(app, t * 1000);
    // (while the bindings do not read nobody is known to have taken a permission back, and while the channels do not no report has anywhere to
    // go: the boxes stay as they are — but for those of the rooms)
    let binds = match (channels::bindings_strict(app), channels::channels_strict(app)) { (Ok(b), Ok(_)) => Some(b), _ => None };
    let mut todo = close_boxes(app, binds.as_deref());
    let any = binds.as_ref().is_some_and(|b| b.iter().any(|b| b.reports)) || !crate::msgrun::talking(app).is_empty();
    let mut live: HashSet<String> = HashSet::new();
    let all = app.hub.sessions();
    // (a workspace that stood, an adapter that was away: what was handed in behind the last look is in its box still)
    { let here: HashSet<String> = all.iter().map(|s| format!("{}:{}", s.project, s.id)).collect(); app.channels.reports.rooms.lock().unwrap().retain(|k| here.contains(k)); }
    for s in all {
        // the names come from the workspace and go into addresses of the core: plain ones only
        if !channels::plain_id(&s.project) || !channels::plain_id(&s.id) { continue }
        let room = room_of(app, &s.project, &s.id);
        if room.is_none() && !any { continue }
        let key = format!("{}:{}", s.project, s.id);
        let busy = matches!(s.status.as_str(), "working" | "waiting" | "starting");
        let known = app.channels.reports.active.lock().unwrap().contains_key(&key);
        // (what lay in the box of a room when the service or the workspace went is looked for once, whether its bot is at work or not)
        let first = room.is_some() && app.channels.reports.rooms.lock().unwrap().insert(key.clone());
        if !busy && !known && !first { continue }
        let since = match (&room, &binds) {
            (Some(_), _) => 0,
            (None, Some(binds)) => {
                let (allowed, topics) = (channels::reports_to(app, binds, &s.project, &s.id), channels::in_topics(app, &s.project, &s.id));
                if allowed.is_empty() && topics.is_empty() { continue }
                // a report counts from the moment reports were allowed: what lay in the box before is not one the owner asked for
                topics.iter().map(|(ch, _)| ch.talk_at / 1000).chain(allowed.iter().map(|b| if b.reports_at > 0 { b.reports_at } else { b.created_at })).min().unwrap_or(0)
            }
            _ => continue,
        };
        let mut g = app.channels.reports.active.lock().unwrap();
        let a = g.entry(key.clone()).or_insert(Active { at: if busy { t } else { t - LINGER }, boxed: false, retry_at: 0, owed: false });
        if busy { a.at = t; }
        if t - a.at > LINGER && !a.owed { continue }
        live.insert(key);
        if a.retry_at > t { continue }
        todo.push(Work { of: room.is_some().then(|| s.project.clone()), what: What::Look(Look { project: s.project, sid: s.id, title: s.title, turns: s.turns, boxed: a.boxed, since, busy, room }) });
    }
    app.channels.reports.active.lock().unwrap().retain(|k, _| live.contains(k) || binds.is_none());
    work_off(app, todo).await;
}

/// Tests whose clock is not the computer's: a box that did not read a moment ago is looked into at the next look.
#[cfg(test)]
pub fn no_waiting(app: &App) { for a in app.channels.reports.active.lock().unwrap().values_mut() { a.retry_at = 0; } }
fn mark(app: &App, key: &str, boxed: bool, retry_in: i64) {
    if let Some(a) = app.channels.reports.active.lock().unwrap().get_mut(key) { a.boxed = boxed; a.retry_at = if retry_in > 0 { now() + retry_in } else { 0 }; }
}

/// A box to look into: of which conversation, how many turns that has had, whether the box is known to exist, since when its reports count, whether the conversation is at work; `room` — the room it is a bot's place in.
struct Look { project: String, sid: String, title: String, turns: u64, boxed: bool, since: i64, busy: bool, room: Option<String> }
/// The box of a room is to be looked into again though its bot is at rest (`owed`); `later` — not at the next look, but at one in half a minute.
fn owe(app: &App, key: &str, owed: bool, later: bool) { if let Some(a) = app.channels.reports.active.lock().unwrap().get_mut(key) { a.owed = owed; a.retry_at = if later && AGAIN > 0 { now() + AGAIN } else { 0 }; } }
/// False — of a room's: its workspace says nothing.
async fn look(app: &Arc<App>, l: Look) -> bool {
    let Look { project, sid, title, turns, boxed, since, busy, room } = &l;
    let (turns, since, busy) = (*turns, *since, *busy);
    let key = format!("{project}:{sid}");
    let dir = format!("{ROOT}/{sid}");
    if !boxed && room.is_none() {
        ensure_script(app, project).await;
        if let Err(e) = fs_mkdir(app, project, &dir).await { tracing::debug!("box {key}: {e:#}"); mark(app, &key, false, 30); return true }
        mark(app, &key, true, 0);
    }
    let entries = match fs_list(app, project, &dir).await {
        Ok(e) => e,
        // (a room of before has no box yet, and one whose home was made anew has none any more)
        Err(e) if room.is_some() && crate::i18n::en(&e).starts_with("core 404") => { owe(app, &key, false, false); if busy { put_open(app, project, sid).await; } return true }
        Err(e) if room.is_some() => { tracing::debug!("the room's box {key}: {e:#}"); owe(app, &key, true, true); return !silent(&e) }
        Err(e) => { tracing::debug!("box {key}: {e:#}"); mark(app, &key, false, 30); return true }
    };
    if room.is_some() { owe(app, &key, false, false); }
    let t = now();
    let mut names: Vec<(String, i64)> = Vec::new();
    let mut open = false;
    for e in &entries {
        let name = e.get("name").and_then(|n| n.as_str()).unwrap_or("");
        let dir_kind = e.get("kind").and_then(|k| k.as_str()) == Some("dir");
        let mtime = e.get("mtime").and_then(|m| m.as_i64()).unwrap_or(t);
        if name == ".open" { open = true; continue }
        let plain = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        if !plain { continue }
        if dir_kind && name.starts_with("r-") && e.get("link").and_then(|l| l.as_bool()) != Some(true) { names.push((name.to_string(), mtime)); }
        // what a killed script left behind: an answer nobody read, a report half put
        else if (name.ends_with(".status") && t - mtime > 600) || (name.starts_with(".r-") && name.ends_with(".tmp") && t - mtime > 3600) { let _ = fs_rm(app, project, &format!("{dir}/{name}")).await; }
    }
    // the conversation may report and is at work: its box is open (the mark may be missing after the workspace was
    // rebuilt, or the box was closed when the conversation stopped). A conversation that has just finished gets its
    // last reports taken, but its box is not opened again.
    if !open && busy { remember_box(app, project, sid); let _ = fs_put(app, project, &format!("{dir}/.open"), t.to_string().into_bytes()).await; }
    names.sort();
    for (name, mtime) in names.into_iter().take(10) {
        // (what a room's bot has handed in is never too old, and the store knows which of it was taken)
        if let Some(room) = room { if !take_room(app, project, sid, room, turns, &name).await { owe(app, &key, true, !busy); } continue }
        let id = format!("{key}:{name}");
        if app.channels.reports.taken.lock().unwrap().contains(&id) { let _ = fs_rm(app, project, &format!("{dir}/{name}")).await; continue }
        // put before reports were allowed, or lying here for long: not a report the owner is waiting for
        let stale = if mtime + 5 < since { Some("the report was put there before the owner allowed reports") } else if t - mtime > REPORT_MAX_AGE { Some("the report has been lying there too long — send it again") } else { None };
        match stale {
            Some(why) => { let _ = fs_rm(app, project, &format!("{dir}/{name}")).await; let _ = fs_put(app, project, &format!("{dir}/{name}.status"), format!("refused: {why}").into_bytes()).await; }
            None => take(app, project, sid, title, turns, &name).await,
        }
        let mut g = app.channels.reports.taken.lock().unwrap();
        if g.len() > 2000 { g.clear(); }
        g.insert(id);
    }
    true
}

struct Report { md: String, files: Vec<MsgFile>, local: std::path::PathBuf }

/// Whether the conversation may hand in one more report now, `per_day` of them a day; counts it when it may.
fn within_limits(app: &App, key: &str, turns: u64, per_day: u32) -> Result<(), (crate::i18n::Said, bool)> {
    let day = now() / 86400;
    let mut g = app.channels.reports.counts.lock().unwrap();
    if g.len() > 500 { g.retain(|_, c| c.day == day); }
    let c = g.entry(key.to_string()).or_default();
    if c.day != day { *c = Count { day, turn: turns, ..Default::default() }; }
    if c.turn != turns { c.turn = turns; c.in_turn = 0; c.told_limit = false; }
    let over = if c.in_day >= per_day { Some(if per_day == ROOM_PER_DAY { format!("the limit: files can be handed over {per_day} times a day").into() } else { said!("the limit of reports: {per_day} a day for a chat") }) } else if c.in_turn >= PER_TURN { Some(said!("the limit of reports: {PER_TURN} a turn")) } else { None };
    if let Some(why) = over { let first = !c.told_limit; c.told_limit = true; return Err((why, first)); }
    c.in_day += 1; c.in_turn += 1;
    Ok(())
}

/// A file name as it goes out: the last part of the path, nothing a chat would not show.
fn safe_name(name: &str) -> String {
    let n: String = name.rsplit('/').next().unwrap_or(name).chars().filter(|c| !c.is_control()).take(120).collect();
    if n.trim().is_empty() || n == "." || n == ".." { "file".into() } else { n }
}
fn looks_text(data: &[u8]) -> bool { !data.iter().take(8192).any(|&b| b == 0) }

/// Read a report out of the box and check it. The files land in the service's own directory; a refusal leaves nothing
/// behind. Only what the listing calls a plain file of some size is read at all — a pipe or a device looks like an empty
/// file there and is never opened — and never more than the size allowed. An archive or a binary file is not looked
/// into: that is the honest limit of this check. `leaves` — it goes to a channel: of a room's nothing leaves the server, and
/// what its files hold is not looked at (a README with a key made up for it would be refused); and a list that broke off is no
/// report without files there: they would go with its box, and the bot would read that they are in the room.
async fn read_report(app: &App, project: &str, dir: &str, leaves: bool) -> Result<Report> {
    let list = |path: String| async move { match fs_listed(app, project, &path).await? { None if !leaves => Err(anyhow!("the workspace's answer broke off")), l => Ok(l.unwrap_or_default()) } };
    let entries = list(dir.to_string()).await.map_err(|e| anyhow!(said!("the box cannot be read: {e:#}")))?;
    let entry = |name: &str| entries.iter().find(|e| e.get("name").and_then(|n| n.as_str()) == Some(name));
    let size_of = |e: &Value| e.get("size").and_then(|s| s.as_u64()).unwrap_or(0);
    let regular = |e: &Value| e.get("kind").and_then(|k| k.as_str()) == Some("file") && e.get("link").and_then(|l| l.as_bool()) != Some(true);
    let rep = entry("report.md").filter(|e| regular(e)).ok_or_else(|| anyhow!(said!("the report has no file report.md")))?;
    let too_long = || anyhow!(said!("the report is longer than {MAX_TEXT} characters — attach it as a file"));
    let text_cap = (MAX_TEXT * 4) as u64;
    if size_of(rep) > text_cap { return Err(too_long()); }
    let md = if size_of(rep) == 0 { String::new() } else { String::from_utf8_lossy(&fs_bytes(app, project, &format!("{dir}/report.md"), text_cap).await.map_err(|_| too_long())?).to_string() };
    if md.chars().count() > MAX_TEXT { return Err(too_long()); }
    let has_files = entry("files").map(|e| e.get("kind").and_then(|k| k.as_str()) == Some("dir") && e.get("link").and_then(|l| l.as_bool()) != Some(true)).unwrap_or(false);
    let listed = if has_files { list(format!("{dir}/files")).await? } else { Vec::new() };
    if listed.len() > MAX_FILES { bail!(said!("files: {}, and {MAX_FILES} at most are allowed", listed.len())); }
    for e in &listed {
        let name = e.get("name").and_then(|n| n.as_str()).unwrap_or("");
        if !regular(e) || name.contains('/') { bail!(said!("“{}” is not a regular file", short(name, 80))); }
        if size_of(e) > MAX_FILE { bail!(said!("the file {} is over {} MB", short(name, 80), MAX_FILE / 1024 / 1024)); }
        if size_of(e) == 0 { bail!(said!("the file {} is empty", short(name, 80))); }
        if chanfmt::secret_name(name) { bail!(said!("the file {} looks like secrets — such files are not sent", short(name, 80))); }
    }
    if md.trim().is_empty() && listed.is_empty() { bail!(said!("the report is empty")); }
    let local = app.data.join("notify-files").join(format!("in_{}", uuid::Uuid::new_v4().simple()));
    let mut files: Vec<MsgFile> = Vec::new();
    let got = async {
        tokio::fs::create_dir_all(&local).await?;
        for (i, e) in listed.iter().enumerate() {
            let name = e.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let data = fs_bytes(app, project, &format!("{dir}/files/{name}"), MAX_FILE).await.map_err(|err| anyhow!(said!("the file {}: {err:#}", short(name, 80))))?;
            let (data, secret) = if leaves && looks_text(&data) { tokio::task::spawn_blocking(move || { let s = chanfmt::has_secret(&String::from_utf8_lossy(&data)); (data, s) }).await? } else { (data, false) };
            if secret { bail!(said!("a key or a token was found in the file {} — the report was not sent", short(name, 80))); }
            // every file in a directory of its own: two files of a report may not share a name on the way out
            let path = local.join(i.to_string()).join(safe_name(name));
            if let Some(d) = path.parent() { tokio::fs::create_dir_all(d).await?; }
            tokio::fs::write(&path, &data).await?;
            files.push(MsgFile { name: safe_name(name), path: path.to_string_lossy().to_string(), size: data.len() as u64 });
        }
        Ok(())
    }.await;
    if let Err(e) = got { let _ = tokio::fs::remove_dir_all(&local).await; return Err(e); }
    Ok(Report { md, files, local })
}

/// How the jobs of a report ended: (delivered, refused, still on their way). The queue is helped along here rather than
/// waited for — a job is taken by whoever comes first, so two hands on the queue never send the same thing twice.
async fn outcome(app: &App, jobs: &[String]) -> (usize, usize, usize) {
    let count = |app: &App| jobs.iter().fold((0usize, 0usize, 0usize), |(s, f, p), id| match app.store.outbox_job(id).ok().flatten().map(|j| j.status) { Some(st) if st == "sent" => (s + 1, f, p), Some(st) if st == "failed" => (s, f + 1, p), _ => (s, f, p + 1) });
    for _ in 0..40 {
        channels::pump(app).await;
        let c = count(app);
        if c.2 == 0 { return c }
        tokio::time::sleep(std::time::Duration::from_millis(if cfg!(test) { 5 } else { 500 })).await;
    }
    count(app)
}

/// One report: read and checked, taken out of the box, handed to the channels; the answer goes to the script (the
/// `.status` file next to the report: the agent reads it, in English) and into the conversation as a grey line, in the owner's language.
async fn take(app: &App, project: &str, sid: &str, title: &str, turns: u64, name: &str) {
    let key = format!("{project}:{sid}");
    let dir = format!("{ROOT}/{sid}/{name}");
    // (one who is not to write first hands in there what he was asked for there; anything else goes to the channels the owner has chosen for it, as before)
    let topics = channels::asks_in(app, project, sid, crate::msgrun::now_ms());
    let (status, note) = match within_limits(app, &key, turns, PER_DAY) {
        Err((why, first)) => (format!("refused: {}", why.en()), first.then(|| t!("📤 the agent's report was not sent: {why}"))),
        Ok(()) => match read_report(app, project, &dir, true).await {
            Err(e) => { let why = crate::i18n::said(&e).each(|w| short(w, 240)); (format!("refused: {}", why.en()), Some(t!("📤 the agent's report was not sent: {why}"))) }
            Ok(rep) if !topics.is_empty() => to_the_topics(app, &topics, sid, name, rep).await,
            Ok(rep) => {
                let what = chanfmt::title_of(&rep.md);
                let n = rep.files.len();
                let attached = if n > 0 { t!(" · files: {n}") } else { String::new() };
                let (queued, failed) = channels::report(app, project, sid, title, &rep.md, rep.files, Vec::new()).await;
                let _ = tokio::fs::remove_dir_all(&rep.local).await;
                if queued.is_empty() {
                    let why = if failed.is_empty() { said!("there is no enabled channel that this chat's reports may go to") } else { said!("the delivery queue is not available") };
                    (format!("refused: {}", why.en()), Some(t!("📤 the report “{what}” was not sent: {why}")))
                } else {
                    let jobs: Vec<String> = queued.iter().map(|q| q.1.clone()).collect();
                    let (sent, refused, waiting) = outcome(app, &jobs).await;
                    // neither the answer nor the line names a channel or repeats its service: both are read inside the workspace
                    let all = jobs.len();
                    let how = if sent == all { t!("sent to the owner ✓").to_string() }
                        else if sent + waiting == 0 { t!("not delivered — the reason is in the channel's journal (Settings → Notifications)").to_string() }
                        else if refused == 0 { t!("accepted, on its way").to_string() }
                        else { t!("delivered to only {} of {all} channels — the reason is in the channel's journal", sent + waiting) };
                    let st = if sent + waiting > 0 { format!("sent: the report was accepted and sent to the owner (channels: {})", sent + waiting) } else { "refused: the owner's channel did not accept the report — try again later".to_string() };
                    (st, Some(t!("📤 the report “{what}”{attached} — {how}")))
                }
            }
        },
    };
    // the report leaves the box before the answer is written: the script reads the answer and the agent may go on
    if let Err(e) = fs_rm(app, project, &dir).await { tracing::debug!("box {key}: the report {name} was not removed: {e:#}"); }
    if let Err(e) = fs_put(app, project, &format!("{ROOT}/{sid}/{name}.status"), status.clone().into_bytes()).await { tracing::debug!("box {key}: the answer was not written: {e:#}"); }
    tracing::info!("report from {project}/{}: {}", sid.chars().take(8).collect::<String>(), status.split(':').next().unwrap_or(""));
    if let Some(n) = note { say(app, project, sid, &n).await; }
}

/// … of a bot who answers in a messenger, out of his main chat: into his topic. The answer for him, the line of the chat: neither names the messenger.
async fn to_the_topics(app: &App, topics: &[(channels::Channel, String)], sid: &str, name: &str, rep: Report) -> (String, Option<String>) {
    let what = if rep.md.trim().is_empty() { rep.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ") } else { chanfmt::title_of(&rep.md) };
    let attached = if rep.files.is_empty() { String::new() } else { t!(" · files: {}", rep.files.len()) };
    let (mut keys, mut why) = (Vec::new(), String::new());
    for (i, (ch, bot)) in topics.iter().enumerate() {
        // (each of them has files of its own: what has gone is deleted)
        let mut files = Vec::new();
        for f in &rep.files { let to = rep.local.join(format!("c{i}")).join(new_name(files.len(), &f.name)); if let Some(d) = to.parent() { let _ = tokio::fs::create_dir_all(d).await; } match tokio::fs::copy(&f.path, &to).await { Ok(_) => files.push(MsgFile { path: to.to_string_lossy().to_string(), ..f.clone() }), Err(e) => why = format!("{e}") } }
        if files.len() < rep.files.len() { continue }
        match crate::msgfiles::report(app, ch, bot, sid, name, &rep.md, &files, chrono::Utc::now().timestamp_millis()) { Ok(k) => keys.extend(k), Err(w) => why = w }
    }
    let _ = tokio::fs::remove_dir_all(&rep.local).await;
    if keys.is_empty() { tracing::warn!("the bot's report was not written: {why}"); return ("refused: the server could not keep it, try again later".into(), Some(t!("📤 the report “{what}” was not sent: {}", short(&why, 160)))) }
    let mut c = crate::msgfiles::report_stands(app, &keys);
    for _ in 0..40 { if c.2 == 0 { break } tokio::time::sleep(std::time::Duration::from_millis(if cfg!(test) { 5 } else { 500 })).await; c = crate::msgfiles::report_stands(app, &keys); }
    let (st, how) = match c { (_, 0, 0) => ("sent: the owner has it", t!("sent to the owner ✓")), (_, 0, _) => ("sent: taken, on its way to the owner", t!("accepted, on its way")), (0, _, 0) => ("refused: it did not reach the owner, try again later", t!("not delivered")), _ => ("sent: the owner has some of it, the rest did not go", t!("not all of it was delivered")) };
    (st.into(), Some(t!("📤 the report “{what}”{attached} — {how}")))
}
fn new_name(k: usize, name: &str) -> String { format!("{k}-{name}") }

/// What lies in the box of a room's chat whose bot is out of the room, or has just come back (roomrun.rs `past`), comes into no room: it is taken out, and he is told why. False — nobody says what lies there now. (A box that is refused to us holds
/// nobody: he would never be given a turn again.)
pub(crate) async fn read_past(app: &App, project: &str, sid: &str) -> bool {
    if !channels::plain_id(project) || !channels::plain_id(sid) { return true }
    let dir = format!("{ROOT}/{sid}");
    let list = match fs_listed(app, project, &dir).await { Ok(Some(l)) => l, Ok(None) => return false, Err(e) => return !silent(&e) };
    for name in list.iter().filter(|e| e["kind"] == "dir" && e["link"] != true).filter_map(|e| e["name"].as_str()).filter(|n| n.starts_with("r-") && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))) {
        match fs_rm(app, project, &format!("{dir}/{name}")).await { Ok(()) => {} Err(e) if silent(&e) => return false, Err(e) => { tracing::warn!("rooms: box {project}:{sid} was not sorted out: {e:#}"); continue } }
        let _ = fs_put(app, project, &format!("{dir}/{name}.status"), format!("refused: {}", crate::roomfiles::OUT).into_bytes()).await;
    }
    true
}
/// One report out of the box of a chat of room `room`: its files are the room's from now on — under the answer of the turn that runs, or under a late line with its text. No channel hears of it, and the chat gets no line: nobody reads
/// there but the bot, who has the answer from his tool. False — it lies in its box still: the workspace went away in the middle of it.
async fn take_room(app: &Arc<App>, project: &str, sid: &str, room: &str, turns: u64, name: &str) -> bool {
    let dir = format!("{ROOT}/{sid}/{name}");
    let status = match to_the_room(app, project, sid, room, turns, name, &dir).await {
        Ok(own) => {
            if let (Some(n), Ok(Some(r))) = (own, app.store.read(|c| crate::rooms::room(c, room))) { crate::roomrun::tell_late(app, &r, n); }
            crate::roomrun::changed(app, room);
            crate::roomtext::files::SENT.to_string()
        }
        Err(why) => format!("refused: {why}"),
    };
    // the report leaves the box before the answer is written: the bot reads the answer and goes on
    let cleared = fs_rm(app, project, &dir).await.map_err(|e| tracing::debug!("the room's box {project}:{sid}: the report {name} was not removed: {e:#}")).is_ok();
    // (… one that could not be read, and lies there still, is no refusal: it is looked at again)
    if !cleared && status != crate::roomtext::files::SENT { return false }
    if let Err(e) = fs_put(app, project, &format!("{ROOT}/{sid}/{name}.status"), status.clone().into_bytes()).await { tracing::debug!("the room's box {project}:{sid}: the answer was not written: {e:#}"); }
    tracing::info!("rooms: the bot's files from {project}/{}: {}", sid.chars().take(8).collect::<String>(), status.split(':').next().unwrap_or(""));
    cleared
}
/// … into the room: the number of the line of its own it has got, if it has. Else why it did not go, for the bot (in English, as all he reads).
async fn to_the_room(app: &Arc<App>, project: &str, sid: &str, room: &str, turns: u64, name: &str, dir: &str) -> Result<Option<i64>, String> {
    let unwritten = |e: anyhow::Error| { tracing::warn!("rooms: the bot's files were not written: {e:#}"); "the server could not write the files — try again later".to_string() };
    // (the service went between taking it and clearing the box)
    if app.store.read(|c| crate::roomfiles::had(c, sid, name)).map_err(unwritten)? { return Ok(None) }
    // (one that is looked at again costs one of his five once)
    let id = format!("{project}:{sid}:{name}");
    if !app.channels.reports.taken.lock().unwrap().contains(&id) { within_limits(app, &format!("{project}:{sid}"), turns, ROOM_PER_DAY).map_err(|(why, _)| why.en().to_string())?; let mut g = app.channels.reports.taken.lock().unwrap(); if g.len() > 2000 { g.clear(); } g.insert(id); }
    let rep = read_report(app, project, dir, false).await.map_err(|e| short(&crate::i18n::en(&e), 240))?;
    let seq = app.hub.record_of(project, sid).and_then(|r| r["last_seq"].as_i64()).unwrap_or(0);
    let took = kept(app, project, sid, room, name, &rep, seq).map_err(|e| e.map_or_else(|w| w, unwritten));
    let _ = tokio::fs::remove_dir_all(&rep.local).await;
    match took? { crate::roomfiles::Took::Under => Ok(None), crate::roomfiles::Took::Own(n) => Ok(Some(n)), crate::roomfiles::Took::No(why) => Err(why.into()) }
}
/// The files of report `rep` moved among those of the rooms and written down, or neither. (Err(Ok) — what was not written, Err(Err) — why there is no room for it.)
fn kept(app: &App, project: &str, sid: &str, room: &str, name: &str, rep: &Report, seq: i64) -> Result<crate::roomfiles::Took, Result<anyhow::Error, String>> {
    use crate::{roomfiles, uploads};
    let _one = uploads::hand(app);
    let ids = uploads::keep(app, &rep.files.iter().map(|f| f.path.clone().into()).collect::<Vec<_>>()).map_err(|e| Err(crate::i18n::heard(&e.1).unwrap_or_default().en().to_string()))?;
    let names = roomfiles::titles(rep.files.iter().map(|f| f.name.as_str()));
    let works = crate::roomrun::at_work(&app.hub.chats_of(project), sid);
    let files: Vec<roomfiles::NewFile> = ids.iter().zip(&rep.files).zip(names).map(|((id, f), name)| roomfiles::NewFile { file: id.clone(), mime: roomfiles::kind(&name, &uploads::head(app, id)), name, size: f.size as i64 }).collect();
    let took = app.store.tx(|c| roomfiles::report(c, project, room, sid, name, &rep.md, &files, seq, &works, chrono::Utc::now().timestamp_millis()));
    if !matches!(took, Ok(roomfiles::Took::Under | roomfiles::Took::Own(_))) { uploads::unkeep(app, &ids); }
    took.map_err(Ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channels::rig::*;
    use crate::channels::Binding;

    fn boxed(w: &World, sid: &str, name: &str, md: &str, files: &[(&str, &[u8])]) {
        w.put(&format!("{ROOT}/{sid}/{name}/report.md"), md.as_bytes());
        for (n, d) in files { w.put(&format!("{ROOT}/{sid}/{name}/files/{n}"), d); }
    }
    fn answer(w: &World, sid: &str, name: &str) -> Option<String> { w.files.lock().unwrap().get(&format!("{ROOT}/{sid}/{name}.status")).map(|d| String::from_utf8_lossy(d).to_string()) }
    fn left(w: &World, sid: &str, name: &str) -> bool { w.dirs.lock().unwrap().contains(&format!("{ROOT}/{sid}/{name}")) }
    fn open(w: &World, sid: &str) -> bool { w.files.lock().unwrap().contains_key(&format!("{ROOT}/{sid}/.open")) }
    fn reporting(app: &App, channel: &str, sid: &str) -> Binding { bound(app, Binding { channel: channel.into(), scope: "session".into(), project: "ws".into(), session: sid.into(), when: "always".into(), content: "fact".into(), reports: true, reports_at: now(), ..Default::default() }) }
    /// Everything the workspace holds or was told: its files and the lines written into its conversations
    fn inside(w: &World) -> String { w.files.lock().unwrap().values().map(|d| String::from_utf8_lossy(d).to_string()).chain(w.notes.lock().unwrap().iter().map(|n| n.1.clone())).collect::<Vec<_>>().join("\n") }

    /// A report with files: formatted for the channel, the files next to it, the answer for the script, a line in the
    /// conversation — and the agent has seen neither a key nor an address nor the name of the channel.
    #[tokio::test]
    async fn a_report_with_files_reaches_the_bound_channel() {
        let (app, w, dir) = world().await;
        telegram(&app, &w, "ch_tg", false);
        reporting(&app, "ch_tg", "s1");
        app.hub.set_projects(snap("s1", "Research", "working", 0));
        boxed(&w, "s1", "r-100-1", "# Results of the market research\n\n- three suppliers fit by **price**\n- see `data.csv`\n\n| name | price |\n|---|---|\n| A | 10 |\n", &[("chart.png", &[0x89, b'P', b'N', b'G', 0, 1, 2, 3]), ("data.csv", b"name,price\nA,10\n")]);
        sweep(&app).await;
        let msgs = w.at("/sendMessage");
        assert_eq!(msgs.len(), 1);
        let text = msgs[0]["text"].as_str().unwrap();
        assert!(text.starts_with("<b>📄 ws · Research</b> — the agent's report\n\n<b>Results of the market research</b>\n\n• three suppliers fit by <b>price</b>\n• see <code>data.csv</code>"), "{text}");
        assert!(text.contains("<pre>name │ price\nA    │ 10</pre>") && text.ends_with("<a href=\"https://stand.example/agents/?open=ws/s1\">Open</a>"), "{text}");
        let docs = w.texts("/sendDocument");
        assert_eq!(docs.len(), 2);
        assert!(docs[0].contains("filename=\"chart.png\"") && docs[1].contains("filename=\"data.csv\"") && docs[1].contains("name,price"));
        assert_eq!(answer(&w, "s1", "r-100-1").as_deref(), Some("sent: the report was accepted and sent to the owner (channels: 1)"));
        assert!(!left(&w, "s1", "r-100-1"), "the report is taken out of the box");
        assert_eq!(*w.notes.lock().unwrap(), vec![("s1".to_string(), "📤 the report “Results of the market research” · files: 2 — sent to the owner ✓".to_string())]);
        // the workspace got the script and an open box; nothing in it — its files, the line in the conversation — names
        // a key, an address or the channel itself
        let script = String::from_utf8(w.files.lock().unwrap().get(SCRIPT).cloned().unwrap()).unwrap();
        assert!(script.starts_with("#!/bin/sh") && script.contains(".cloudos/outbox/$box") && script.contains(".open"));
        assert!(open(&w, "s1"));
        let seen = inside(&w);
        assert!(!seen.contains("AAHdq") && !seen.contains("api.telegram") && !seen.contains("Personal") && !seen.contains("stand_bot"), "the workspace holds no secret and no addressee");
        // nothing is left in the service's directory, and a second look sends nothing again
        assert_eq!(std::fs::read_dir(dir.join("notify-files")).unwrap().count(), 0);
        sweep(&app).await;
        assert_eq!(w.count("/sendMessage"), 1); assert_eq!(w.notes.lock().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What does not leave: secrets by name and by content, too many or too large files, an empty report. The agent is
    /// told why in the answer of the script, the owner — by a line in the conversation.
    #[tokio::test]
    async fn refusals_by_name_content_and_size() {
        let (app, w, dir) = world().await;
        telegram(&app, &w, "ch_tg", false);
        reporting(&app, "ch_tg", "s1");
        app.hub.set_projects(snap("s1", "Research", "working", 0));
        let key = b"-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----\n";
        let cut = b"-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA7 (the end line was lost on the way)\n";
        let big = vec![b'x'; MAX_FILE as usize + 1];
        let cases: Vec<(&str, &str, Vec<(&str, &[u8])>, &str)> = vec![
            ("r-1", "A dump of the environment", vec![(".env", b"A=1\n")], "the file .env looks like secrets"),
            ("r-2", "A key", vec![("notes.txt", key)], "a key or a token was found in the file notes.txt"),
            ("r-3", "Many", vec![("1.txt", b"1"), ("2.txt", b"2"), ("3.txt", b"3"), ("4.txt", b"4"), ("5.txt", b"5"), ("6.txt", b"6")], "files: 6, and 5 at most are allowed"),
            ("r-4", "  \n", vec![], "the report is empty"),
            ("r-5", "A big one", vec![("dump.bin", &big)], "the file dump.bin is over 20 MB"),
            ("r-6", "An empty file", vec![("empty.txt", b"")], "the file empty.txt is empty"),
            ("r-7", "A key cut short", vec![("part.txt", cut)], "a key or a token was found in the file part.txt"),
        ];
        // five reports a turn: the rest go in the next turn
        for (name, md, files, _) in &cases[..5] { boxed(&w, "s1", name, md, files); }
        sweep(&app).await;
        app.hub.set_projects(snap("s1", "Research", "working", 1));
        for (name, md, files, _) in &cases[5..] { boxed(&w, "s1", name, md, files); }
        sweep(&app).await;
        for (name, _, _, why) in &cases {
            let a = answer(&w, "s1", name).unwrap_or_default();
            assert!(a.starts_with("refused: ") && a.contains(why), "{name}: {a}");
            assert!(!left(&w, "s1", name), "{name} is taken out all the same");
        }
        assert_eq!(w.count("/sendMessage") + w.count("/sendDocument"), 0, "nothing left the stand");
        let notes: Vec<String> = w.notes.lock().unwrap().iter().map(|n| n.1.clone()).collect();
        assert_eq!(notes.len(), 7); assert!(notes[0].starts_with("📤 the agent's report was not sent: the file .env looks like secrets"), "{notes:?}");
        assert_eq!(std::fs::read_dir(dir.join("notify-files")).map(|d| d.count()).unwrap_or(0), 0, "a refused report leaves nothing behind");
        // a report without report.md, a file that is a directory
        app.hub.set_projects(snap("s1", "Research", "working", 2));
        w.mkdir(&format!("{ROOT}/s1/r-8/files"));
        boxed(&w, "s1", "r-9", "A directory", &[]); w.mkdir(&format!("{ROOT}/s1/r-9/files/inner"));
        sweep(&app).await;
        assert!(answer(&w, "s1", "r-8").unwrap().contains("no file report.md"));
        assert!(answer(&w, "s1", "r-9").unwrap().contains("is not a regular file"));
        // secrets in the text itself are closed, the report goes
        boxed(&w, "s1", "r-a", "The token was ghp_abcdefghijklmnopqrstuvwxyz0123456789, then the conclusions.", &[]);
        sweep(&app).await;
        let text = w.at("/sendMessage")[0]["text"].as_str().unwrap().to_string();
        assert!(text.contains("The token was “hidden”, then the conclusions.") && !text.contains("ghp_"), "{text}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Only what a listing calls a plain file of some size is read at all, and never more than is allowed: a pipe looks
    /// like an empty file and is not opened; a file that turned out larger than it was listed is dropped while being read.
    #[tokio::test]
    async fn nothing_is_read_that_is_not_a_plain_file_of_the_allowed_size() {
        let (app, w, dir) = world().await;
        telegram(&app, &w, "ch_tg", false);
        reporting(&app, "ch_tg", "s1");
        app.hub.set_projects(snap("s1", "Chat", "working", 0));
        // a pipe named report.md: the listing gives it as a file of no size — it is not read, the files go with the first line alone
        boxed(&w, "s1", "r-1", "nobody will read this", &[("data.csv", b"a,b\n")]);
        w.fake_size.lock().unwrap().insert(format!("{ROOT}/s1/r-1/report.md"), 0);
        sweep(&app).await;
        assert!(!w.reads.lock().unwrap().iter().any(|p| p.ends_with("r-1/report.md")), "a file of no size is not opened: {:?}", w.reads.lock().unwrap());
        assert!(answer(&w, "s1", "r-1").unwrap().starts_with("sent: "));
        assert!(!w.at("/sendMessage")[0]["text"].as_str().unwrap().contains("nobody will read"));
        // a file listed as small that is in fact larger than the limit: dropped while being read, the report refused
        let big = vec![b'x'; MAX_FILE as usize + 4096];
        boxed(&w, "s1", "r-2", "A growing file", &[("grow.log", &big)]);
        w.fake_size.lock().unwrap().insert(format!("{ROOT}/s1/r-2/files/grow.log"), 1024);
        sweep(&app).await;
        let a = answer(&w, "s1", "r-2").unwrap();
        assert!(a.starts_with("refused: the file grow.log") && a.contains("over 20 MB"), "{a}");
        assert_eq!(w.count("/sendDocument"), 1, "only the file of the first report went");
        // the report text itself has its own bound
        let long = "ý".repeat(MAX_TEXT + 1);
        boxed(&w, "s1", "r-3", &long, &[]);
        sweep(&app).await;
        assert!(answer(&w, "s1", "r-3").unwrap().contains("the report is longer than 200000 characters"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Five reports a turn; the rest are refused, and the conversation gets one line about it, not a line per attempt.
    #[tokio::test]
    async fn the_number_of_reports_is_bounded() {
        let (app, w, dir) = world().await;
        telegram(&app, &w, "ch_tg", false);
        reporting(&app, "ch_tg", "s1");
        app.hub.set_projects(snap("s1", "Loop", "working", 3));
        for i in 0..8 { boxed(&w, "s1", &format!("r-{i}"), &format!("Report {i}"), &[]); }
        sweep(&app).await;
        assert_eq!(w.count("/sendMessage"), PER_TURN as usize);
        for i in 0..5 { assert!(answer(&w, "s1", &format!("r-{i}")).unwrap().starts_with("sent: "), "{i}"); }
        for i in 5..8 { assert_eq!(answer(&w, "s1", &format!("r-{i}")).as_deref(), Some("refused: the limit of reports: 5 a turn"), "{i}"); }
        let limit_notes = w.notes.lock().unwrap().iter().filter(|n| n.1.contains("the limit of reports")).count();
        assert_eq!(limit_notes, 1);
        // the next turn may report again
        app.hub.set_projects(snap("s1", "Loop", "working", 4));
        boxed(&w, "s1", "r-next", "The report of the next turn", &[]);
        sweep(&app).await;
        assert!(answer(&w, "s1", "r-next").unwrap().starts_with("sent: "));
        // the day's bound
        app.channels.reports.counts.lock().unwrap().get_mut("ws:s1").unwrap().in_day = PER_DAY;
        app.hub.set_projects(snap("s1", "Loop", "working", 5));
        boxed(&w, "s1", "r-day", "Another one", &[]);
        sweep(&app).await;
        assert_eq!(answer(&w, "s1", "r-day").as_deref(), Some("refused: the limit of reports: 20 a day for a chat"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A box is looked into only where the owner allowed reports, and only while the conversation is at work; what was
    /// put before the permission is not a report; a channel that refuses is said so — without its name and its words.
    #[tokio::test]
    async fn only_allowed_conversations_at_work_and_an_honest_outcome() {
        let (app, w, dir) = world().await;
        telegram(&app, &w, "ch_tg", false);
        // bound, but without "the agent may hand in reports"
        bound(&app, Binding { channel: "ch_tg".into(), scope: "session".into(), project: "ws".into(), session: "s1".into(), when: "always".into(), content: "full".into(), ..Default::default() });
        app.hub.set_projects(snap("s1", "Chat", "working", 0));
        boxed(&w, "s1", "r-1", "A try before the leave", &[]);
        sweep(&app).await;
        assert!(left(&w, "s1", "r-1") && answer(&w, "s1", "r-1").is_none() && w.got.lock().unwrap().is_empty(), "a box nobody opened for reports is not even looked into");
        assert!(!open(&w, "s1"), "and it carries no mark of an open box");
        // the owner allows reports a minute later; the conversation is idle: nothing is asked of the workspace
        w.age(&format!("{ROOT}/s1/r-1"), 60);
        let mut all = channels::bindings(&app); all[0].reports = true; all[0].reports_at = now(); channels::save_bindings(&app, &all).unwrap();
        app.hub.set_projects(snap("s1", "Chat", "idle", 0));
        sweep(&app).await;
        assert!(left(&w, "s1", "r-1"));
        // at work: what lay in the box before the permission is not a report the owner asked for
        app.hub.set_projects(snap("s1", "Chat", "working", 0));
        sweep(&app).await;
        assert_eq!(answer(&w, "s1", "r-1").as_deref(), Some("refused: the report was put there before the owner allowed reports"));
        assert!(!left(&w, "s1", "r-1") && w.count("/sendMessage") == 0 && open(&w, "s1"));
        // a report lying for too long is not news either
        boxed(&w, "s1", "r-old", "Yesterday's", &[]); w.age(&format!("{ROOT}/s1/r-old"), REPORT_MAX_AGE + 10);
        let mut all = channels::bindings(&app); all[0].reports_at = now() - 86400; channels::save_bindings(&app, &all).unwrap();
        sweep(&app).await;
        assert!(answer(&w, "s1", "r-old").unwrap().contains("lying there too long"));
        // a fresh one goes; the channel refuses it — and that is what everybody is told, without the channel's name or words
        boxed(&w, "s1", "r-2", "A try", &[]);
        w.say("sendMessage", 403, json!({ "ok": false, "error_code": 403, "description": "Forbidden: bot was blocked by the user" }));
        sweep(&app).await;
        assert_eq!(answer(&w, "s1", "r-2").as_deref(), Some("refused: the owner's channel did not accept the report — try again later"));
        assert_eq!(w.notes.lock().unwrap().last().unwrap().1, "📤 the report “A try” — not delivered — the reason is in the channel's journal (Settings → Notifications)");
        assert!(!inside(&w).contains("Personal") && !inside(&w).contains("blocked by the user"));
        // a moment after the turn the box is still looked into (the script may have been late), later it is not
        app.hub.set_projects(snap("s1", "Chat", "idle", 1));
        boxed(&w, "s1", "r-3", "In its wake", &[]);
        sweep(&app).await;
        assert!(answer(&w, "s1", "r-3").unwrap().starts_with("sent: "));
        app.channels.reports.active.lock().unwrap().get_mut("ws:s1").unwrap().at = now() - LINGER - 1;
        boxed(&w, "s1", "r-4", "Too late", &[]);
        sweep(&app).await;
        assert!(left(&w, "s1", "r-4") && answer(&w, "s1", "r-4").is_none());
        // a channel switched off: the agent is told there is nowhere to send
        let mut c = channels::channels(&app); c[0].enabled = false; app.store.put_kv("notify.channels", &serde_json::to_value(&c).unwrap()).unwrap();
        app.hub.set_projects(snap("s1", "Chat", "working", 1));
        sweep(&app).await;
        assert!(answer(&w, "s1", "r-4").unwrap().contains("there is no enabled channel"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// While the bindings do not read nobody has taken a permission back: the box stays open, and its agent is not told "the owner has not
    /// allowed reports".
    #[tokio::test]
    async fn an_unreadable_list_of_bindings_closes_no_box() {
        let (app, w, dir) = world().await;
        telegram(&app, &w, "ch_tg", false);
        reporting(&app, "ch_tg", "s1");
        app.hub.set_projects(snap("s1", "Chat", "working", 0));
        sweep(&app).await;
        assert!(open(&w, "s1"));
        let good = app.store.kv_text("notify.bindings").unwrap();
        app.store.put_text("notify.bindings", "[{");
        sweep(&app).await;
        assert!(open(&w, "s1") && boxes(&app).len() <= 1);
        app.store.put_text("notify.bindings", &good);
        boxed(&w, "s1", "r-1", "Report", &[]);
        sweep(&app).await;
        assert!(answer(&w, "s1", "r-1").unwrap().starts_with("sent: "));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// While the channels do not read a report has nowhere to go, and no channel is known to be switched off: it stays in its box with its
    /// file, neither its script nor the chat is told "no channel is switched on", and it goes once the list is put right.
    #[tokio::test]
    async fn an_unreadable_list_of_channels_keeps_a_report_in_its_box() {
        let (app, w, dir) = world().await;
        telegram(&app, &w, "ch_tg", false);
        reporting(&app, "ch_tg", "s1");
        app.hub.set_projects(snap("s1", "Chat", "working", 0));
        let good = app.store.kv_text("notify.channels").unwrap();
        app.store.put_text("notify.channels", "[{\"id\": \"ch_tg\"");
        boxed(&w, "s1", "r-1", "# Results of the week\n\ntext", &[("data.csv", b"name,price\nA,10\n")]);
        for _ in 0..2 { sweep(&app).await; }
        assert_eq!((left(&w, "s1", "r-1"), answer(&w, "s1", "r-1"), w.notes.lock().unwrap().len()), (true, None, 0));
        app.store.put_text("notify.channels", &good);
        sweep(&app).await;
        assert!(answer(&w, "s1", "r-1").unwrap().starts_with("sent: "));
        assert_eq!((w.count("/sendMessage"), w.count("/sendDocument")), (1, 1));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The box is open while reports are allowed and is closed when the owner takes the permission back (or a "once"
    /// binding has done its work): the script of an agent that still remembers the box then answers at once.
    #[tokio::test]
    async fn a_box_is_closed_when_reports_are_taken_back() {
        let (app, w, dir) = world().await;
        telegram(&app, &w, "ch_tg", false);
        app.hub.set_projects(snap("s1", "Chat", "idle", 0));
        let body = |reports: bool| channels::BindBody { channel: "ch_tg".into(), scope: "session".into(), project: "ws".into(), session: "s1".into(), routine: String::new(), when: Some("once".into()), content: Some("fact".into()), reports: Some(reports), away_only: None, origin: None };
        let axum::Json(b) = channels::bind(axum::extract::State(app.clone()), no_headers(), axum::Json(body(true))).await.ok().unwrap();
        assert!(open(&w, "s1"), "allowing reports opens the box at once");
        assert!(b["reports_at"].as_i64().unwrap() >= now() - 2);
        sweep(&app).await; assert!(open(&w, "s1"));
        // the permission is taken back
        let axum::Json(_) = channels::bind(axum::extract::State(app.clone()), no_headers(), axum::Json(body(false))).await.ok().unwrap();
        sweep(&app).await;
        assert!(!open(&w, "s1"), "the mark is gone: the script refuses without waiting");
        assert!(boxes(&app).is_empty());
        // allowed again, then the binding itself goes away (a "once" binding after its turn, a removed channel)
        let axum::Json(b) = channels::bind(axum::extract::State(app.clone()), no_headers(), axum::Json(body(true))).await.ok().unwrap();
        assert!(open(&w, "s1"));
        channels::unbind(axum::extract::State(app.clone()), axum::extract::Path(b["id"].as_str().unwrap().to_string())).await.ok().unwrap();
        // the workspace is not running: the box stays remembered and is closed when the workspace is back
        app.hub.set_projects(vec![json!({ "name": "ws", "status": "stopped", "sessions": [] })]);
        sweep(&app).await;
        assert!(open(&w, "s1") && boxes(&app).len() == 1);
        app.hub.set_projects(snap("s1", "Chat", "idle", 1));
        sweep(&app).await;
        assert!(!open(&w, "s1") && boxes(&app).is_empty());
        // a routine's run: its box is opened at the start and closed when the run's conversation is over — the binding of
        // the routine stays, the boxes of its past runs do not pile up
        bound(&app, Binding { channel: "ch_tg".into(), scope: "routine".into(), routine: "rt".into(), when: "always".into(), content: "fact".into(), reports: true, reports_at: now(), ..Default::default() });
        app.store.put_run(&crate::routines::Run { id: "run_1".into(), routine: Some("rt".into()), session: Some("s9".into()), project: "ws".into(), status: "running".into(), ..Default::default() }).unwrap();
        open_box(&app, "ws", "s9").await;
        app.hub.set_projects(snap("s9", "Nightly run", "working", 0));
        sweep(&app).await; assert!(open(&w, "s9"));
        app.hub.set_projects(snap("s9", "Nightly run", "exited", 1));
        sweep(&app).await; assert!(open(&w, "s9"), "not in its first minute: a conversation just made may be missing from the snapshot");
        let mut l = boxes(&app); l[0].2 -= 120; save_boxes(&app, &l);
        sweep(&app).await;
        assert!(!open(&w, "s9") && boxes(&app).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A long report to a channel that takes no files goes as far as it fits and says what did not — it is not cut to its
    /// first lines with a promise of a file that will never come.
    #[tokio::test]
    async fn a_long_report_to_a_channel_without_files_says_what_did_not_fit() {
        let (app, w, dir) = world().await;
        hook(&app, &w, "ch_sl", "slack");
        reporting(&app, "ch_sl", "s1");
        app.hub.set_projects(snap("s1", "Research", "working", 0));
        let long = format!("# A big report\n\n{}", (0..300).map(|i| format!("Paragraph number {i} with a text long enough to make up the volume.")).collect::<Vec<_>>().join("\n\n"));
        boxed(&w, "s1", "r-1", &long, &[("data.csv", b"a,b\n")]);
        sweep(&app).await;
        let sent = w.at("/slack/hook");
        assert_eq!(sent.len(), 3, "as many messages as allowed, not one");
        let all: String = sent.iter().map(|m| m["text"].as_str().unwrap().to_string()).collect::<Vec<_>>().join("\n");
        assert!(all.contains("characters did not fit: a Slack webhook takes no files") && all.contains("files not sent (1)") && !all.contains("in the app"), "{}", &all[all.len().saturating_sub(400)..]);
        assert!(answer(&w, "s1", "r-1").unwrap().starts_with("sent: "));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The note about the box goes with the owner's next message — once, whatever the shape of the message — and only to
    /// a conversation whose binding allows reports. A command is not a message; after `/clear` the note is due again.
    #[tokio::test]
    async fn the_note_about_the_box_goes_once_with_the_next_message() {
        let (app, w, dir) = world().await;
        telegram(&app, &w, "ch_tg", false); hook(&app, &w, "ch_dc", "discord");
        let b = reporting(&app, "ch_tg", "s1");
        reporting(&app, "ch_dc", "s1");
        bound(&app, Binding { channel: "ch_tg".into(), scope: "session".into(), project: "ws".into(), session: "s2".into(), when: "always".into(), content: "fact".into(), ..Default::default() });
        let plain = serde_json::to_vec(&json!({ "content": "Research the market" })).unwrap();
        assert!(with_intro(&app, "projects/ws/sessions/s2/prompt", &plain).is_none(), "no reports — no note");
        assert!(with_intro(&app, "projects/ws/sessions/s1/model", &plain).is_none() && with_intro(&app, "projects/other/sessions/s1/prompt", &plain).is_none());
        // a command is not a message for the agent
        for cmd in ["/model fable", "/compact", " /cost "] { assert!(with_intro(&app, "projects/ws/sessions/s1/prompt", &serde_json::to_vec(&json!({ "content": cmd })).unwrap()).is_none(), "{cmd}"); }
        let (body, id) = with_intro(&app, "projects/ws/sessions/s1/prompt", &plain).unwrap();
        assert_eq!(id, b.id);
        let text = serde_json::from_slice::<Value>(&body).unwrap()["content"].as_str().unwrap().to_string();
        assert!(text.starts_with(&format!("Research the market\n\n---\n{INTRO_HEAD}\n")) && text.contains("sh ~/.cloudos/bin/cloudos-report s1 <report.md> [files…]"), "{text}");
        assert!(!text.contains("Personal") && !text.contains("telegram") && !text.contains("discord"), "the agent is not told where its reports go");
        // blocks with an image: the note joins the text block; an image alone gets a text block of its own
        let blocks = serde_json::to_vec(&json!({ "content": [{ "type": "image", "source": {} }, { "type": "text", "text": "what is in the picture?" }] })).unwrap();
        let v: Value = serde_json::from_slice(&with_intro(&app, "projects/ws/sessions/s1/queue", &blocks).unwrap().0).unwrap();
        assert_eq!(v["content"][0]["type"], "image"); assert!(v["content"][1]["text"].as_str().unwrap().starts_with(&format!("what is in the picture?\n\n---\n{INTRO_HEAD}")));
        let image = serde_json::to_vec(&json!({ "content": [{ "type": "image", "source": {} }] })).unwrap();
        let v: Value = serde_json::from_slice(&with_intro(&app, "projects/ws/sessions/s1/prompt", &image).unwrap().0).unwrap();
        assert_eq!(v["content"].as_array().unwrap().len(), 2); assert!(v["content"][1]["text"].as_str().unwrap().starts_with(INTRO_HEAD));
        // a body of another shape goes on untouched
        assert!(with_intro(&app, "projects/ws/sessions/s1/prompt", b"not json").is_none());
        // the core took the message: both channels of the conversation are served by the one note, and the box is open
        intro_delivered(&app, &id).await;
        assert!(channels::bindings(&app).iter().filter(|b| b.session == "s1").all(|b| b.intro_sent));
        assert!(with_intro(&app, "projects/ws/sessions/s1/prompt", &plain).is_none());
        assert!(w.files.lock().unwrap().contains_key(SCRIPT) && open(&w, "s1"), "the script and the open box are in the workspace by then");
        // a rewritten message carries the note again: the conversation is taken back, the note may be gone with it
        let edited = serde_json::to_vec(&json!({ "seq": 4, "content": [{ "type": "text", "text": "Research the market another way" }] })).unwrap();
        let v: Value = serde_json::from_slice(&with_intro(&app, "projects/ws/sessions/s1/edit", &edited).unwrap().0).unwrap();
        assert_eq!(v["seq"], 4); assert!(v["content"][0]["text"].as_str().unwrap().starts_with(&format!("Research the market another way\n\n---\n{INTRO_HEAD}")));
        assert!(with_intro(&app, "projects/ws/sessions/s2/edit", &edited).is_none());
        // the agent's memory is cleared: the note is due again with the next real message
        assert!(with_intro(&app, "projects/ws/sessions/s1/prompt", &serde_json::to_vec(&json!({ "content": "/clear" })).unwrap()).is_none());
        assert!(channels::bindings(&app).iter().filter(|b| b.session == "s1").all(|b| !b.intro_sent));
        assert!(with_intro(&app, "projects/ws/sessions/s1/prompt", &plain).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A bot's conversation — its common chat, one opened next to it — never gets the note about the script of the box where its adapter has
    /// the tool `send_report` (`bot_reports` of its health): it learns of its reports from the tool and its rule, and a dispatcher may not
    /// run a shell command. No way of the proxy carries it there — a message, the queue, an edit —, though reports are allowed from it; an
    /// ordinary conversation of the same workspace still gets it. An adapter of before — not seen yet, or without the tool —: its bot gets
    /// the note as before.
    #[tokio::test]
    async fn the_note_about_the_box_never_goes_to_a_bots_conversation() {
        let (app, w, dir) = world().await;
        telegram(&app, &w, "ch_tg", false);
        app.store.put_kv("bots", &json!([{ "id": "a1b2c3d4e5f6", "workspace": "ws", "name": "Pilot", "slug": "pilot", "chat_session": "s1", "threads": [{ "session": "s2", "kind": "chat", "created_at": 1 }] }])).unwrap();
        for s in ["s1", "s2", "s3"] { reporting(&app, "ch_tg", s); }
        let plain = serde_json::to_vec(&json!({ "content": "Put the report together" })).unwrap();
        // an adapter of before — never seen, or without the tool: its bot gets the note as before
        assert!(with_intro(&app, "projects/ws/sessions/s1/prompt", &plain).is_some(), "an adapter not seen yet");
        crate::botadapter::seen(&app, "ws", &json!({ "bot_inbox": 1, "bot_jobs": 1 }), chrono::Utc::now().timestamp_millis());
        assert!(with_intro(&app, "projects/ws/sessions/s2/prompt", &plain).is_some(), "an adapter without the tool");
        crate::botadapter::seen(&app, "ws", &json!({ "bot_inbox": 1, "bot_jobs": 1, "bot_reports": 1 }), chrono::Utc::now().timestamp_millis());
        let edited = serde_json::to_vec(&json!({ "seq": 4, "content": "Assemble it another way" })).unwrap();
        for s in ["s1", "s2"] { for way in ["prompt", "queue"] { assert!(with_intro(&app, &format!("projects/ws/sessions/{s}/{way}"), &plain).is_none(), "{s} {way}"); } assert!(with_intro(&app, &format!("projects/ws/sessions/{s}/edit"), &edited).is_none(), "{s} edit"); }
        assert!(with_intro(&app, "projects/ws/sessions/s3/prompt", &plain).is_some(), "an ordinary conversation gets it");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The files of the boxes and the lines in a conversation go to the core with the install key; a box named to
    /// leave its place gets no line.
    #[tokio::test]
    async fn the_boxes_go_to_the_core_with_the_key() {
        let (app, log, dir) = crate::ids::tests::app_over_keyed(crate::ids::tests::any_core()).await;
        fs_list(&app, "ws", ROOT).await.unwrap();
        fs_bytes(&app, "ws", &format!("{ROOT}/s1/r/report.md"), 1024).await.unwrap();
        fs_put(&app, "ws", &format!("{ROOT}/s1/r.status"), b"sent".to_vec()).await.unwrap();
        fs_mkdir(&app, "ws", &format!("{ROOT}/s1")).await.unwrap();
        fs_rm(&app, "ws", &format!("{ROOT}/s1/r")).await.unwrap();
        say(&app, "ws", "s1", "📤 a report").await;
        say(&app, "ws", "../../victim?", "📤 a report").await;
        assert_eq!(log.paths(), ["GET /api/projects/ws/fs", "GET /api/projects/ws/fs/file", "PUT /api/projects/ws/fs/file", "POST /api/projects/ws/fs/mkdir", "DELETE /api/projects/ws/fs", "POST /api/projects/ws/sessions/s1/note"]);
        assert!(log.unkeyed().is_empty(), "{:?}", log.unkeyed());
        let _ = std::fs::remove_dir_all(dir);
    }
}
