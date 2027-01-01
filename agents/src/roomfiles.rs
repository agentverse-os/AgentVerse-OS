//! The files of a room: whose line each belongs to, the copies in the directories of the bots, what the bots give back. The bytes are uploads.rs, the boxes of the
//! reports reports.rs.
//!
//! **To the bots.** Which files a turn is to have is known when its words are composed, and there alone: `give` says what it lacks, writes it into the plan of the turn and is called again. In between `ready` has the files laid — at
//! `<directory of his chat>/agentverse-files/<room>/<line>/<name>`, by a task of its own, one for a workspace: whatever else goes on there goes on —, and the turn waits for `files`, two minutes at most. Then it goes, and its words name
//! what is not there. The adapter of the workspace writes; a path is made here, of the room, the number of the line and a name in which nothing leads anywhere.
//!
//! **Back.** A report out of the box of a room's chat (`report`): its files stand under the answer of the turn that runs (`lands`), or under a late line of their own.
use crate::bots::Bot;
use crate::flowchat::{self, Off};
use crate::roomrules::Is;
use crate::roomrun::{self, files_dir, No};
use crate::rooms::{self, Line, Room, Row};
use crate::roomtext::files::{DELETED, NOT_IN_TIME, NO_SPACE};
use crate::uploads;
use crate::App;
use anyhow::Result;
use base64::Engine;
use reqwest::Method;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

pub const READY: bool = true;
/// The pictures of a turn, base64, and how many.
pub(crate) const PICTURES_MAX: usize = 7 * 1024 * 1024;
pub(crate) const PICTURES: usize = 18;
/// A larger side makes the models of Claude refuse the whole request once a chat has more than twenty pictures, whoever put them there — and the picture stays in the chat: every turn behind it would fall as well. (Their own number; one
/// picture by itself may have eight thousand.) What is larger he opens by its path.
pub(crate) const SIDE_MAX: u32 = 3_000;
/// The folder of all rooms in the directory of a chat — and of the files of an ordinary chat (chatfiles.rs). Its name begins with no dot: a bot gives back no file out of a hidden one (agentd botrequests.rs).
pub(crate) const FOLDER: &str = "agentverse-files";
/// A name as the page shows it; as the file is called in the workspace, its ending with it — so many characters, and no more bytes than a file system takes.
pub const NAME_MAX: usize = 120;
const LAID_MAX: usize = 80;
const LAID_BYTES: usize = 240;
/// What the engines read as instructions wherever it lies: a file the owner was sent would give the bot orders.
const ORDERS: [&str; 5] = ["claude.md", "claude.local.md", "agents.md", "agents.override.md", "gemini.md"];
/// A file has so long to be copied for a turn (`Plan::missing`); of what has passed between two looks no more than this is its own; a request that has brought nothing is made again after so long; a look whether a file lies there.
pub(crate) const LAY_MS: i64 = 120_000;
const STEP_MS: i64 = 30_000;
pub(crate) const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 2_000 });
pub(crate) const LOOK: Duration = Duration::from_secs(15);
/// A folder that cannot be deleted is tried so often, a minute more in between each time.
const LITTER_TRIES: u32 = 10;

/// What the files of the rooms keep in the process. (It stands in reports.rs `State`, whose boxes are the way back.)
#[derive(Default)]
pub struct Work {
    pub host: uploads::Host,
    /// the ordinary chats files are being laid for (chatfiles.rs)
    pub chats: crate::chatfiles::Going,
    /// by turn: what it is to have, and what has become of that
    plans: Mutex<HashMap<i64, Arc<Mutex<Plan>>>>,
    /// by workspace: what is being copied there
    laying: Mutex<HashMap<String, Laying>>,
    /// the folders that did not go: how often that was tried, when it is tried again (ms)
    litter: Mutex<HashMap<(String, String), (u32, i64)>>,
    /// the workspaces with such folders the core did not know at the last look
    lost: Mutex<HashSet<String>>,
}
fn work(app: &App) -> &Work { &app.channels.reports.files }
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|p| p.into_inner()) }

/// What turn `…` is to have, as `give` has found it: the files, those of the messages he answers first, then the newest; the pictures that may go with it, in the same order. Where each file lies for him, by the last look; why one does
/// not. `under_way` — of those that do not lie there yet: how long each has been copied (ms), and when that was counted last, 0 — it has not been since.
#[derive(Default)]
struct Plan { touched: i64, under_way: HashMap<String, (i64, i64)>, want: Vec<Want>, pictures: Vec<Picture>, lies: HashMap<String, String>, not: HashMap<String, &'static str> }
/// The files that are being copied into directory `dir` of a workspace, for turn `turn`.
struct Laying { turn: i64, dir: String, files: HashSet<String>, task: tokio::task::AbortHandle }
/// A file of line `n`, and what it is called in the workspace.
#[derive(Debug, Clone, PartialEq)]
struct Want { file: String, n: i64, name: String }
/// `old` — a picture from before the files, which stands in the line itself and is laid nowhere.
#[derive(Debug, Clone, PartialEq)]
struct Picture { file: String, mime: String, old: bool }

// ---- whose they are ----

/// A file a message names, looked at already: whole on the host.
#[derive(Debug, Clone, Default)]
pub struct NewFile { pub file: String, pub name: String, pub mime: String, pub size: i64 }
/// The files of the owner's message are line `n`'s now.
pub fn taken(c: &Connection, room: &str, n: i64, files: &[NewFile], now: i64) -> Result<()> { for f in files { row(c, room, n, "", 0, "", f, now)?; } Ok(()) }
#[allow(clippy::too_many_arguments)]
fn row(c: &Connection, room: &str, n: i64, bot: &str, turn: i64, report: &str, f: &NewFile, now: i64) -> Result<()> {
    c.execute("INSERT INTO room_files (file, room, n, bot, turn, report, name, mime, size, at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)", params![f.file, room, n, bot, turn, report, f.name, f.mime, f.size, now])?;
    Ok(())
}
/// The files of `lines` as the page reads them, by line: a picture from before the files stands in the line itself and has
/// no name.
pub fn shown(c: &Connection, room: &str, lines: &[Line]) -> Result<HashMap<i64, Vec<Value>>> {
    let mut out: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut st = c.prepare_cached("SELECT file, name, mime, size, gone FROM room_files WHERE room = ?1 AND n = ?2 ORDER BY rowid")?;
    for l in lines {
        let old = l.data["files"].as_array().into_iter().flatten().map(|f| json!({ "file": f["file"], "name": "", "mime": f["mime"], "size": 0, "shown": true, "gone": false }));
        let new = st.query_map(rusqlite::params![room, l.n], |r| { let mime: String = r.get(2)?; Ok(json!({ "file": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "shown": picture(&mime), "mime": mime, "size": r.get::<_, i64>(3)?, "gone": r.get::<_, bool>(4)? })) })?.collect::<rusqlite::Result<Vec<_>>>()?;
        let all: Vec<Value> = old.chain(new).collect();
        if !all.is_empty() { out.insert(l.n, all); }
    }
    Ok(out)
}
/// The names of the files of line `n`, for a notification of an answer that is nothing else.
pub fn names(c: &Connection, room: &str, n: i64) -> Result<Vec<String>> { Ok(c.prepare_cached("SELECT name FROM room_files WHERE room = ?1 AND n = ?2 ORDER BY rowid")?.query_map(params![room, n], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?) }
/// The kinds that are shown in place; `mime` of a file is one of them only when its first bytes say so.
pub fn picture(mime: &str) -> bool { matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/webp") }
/// The larger side of a picture, as its head tells it; 0 — it does not.
pub(crate) fn side(b: &[u8]) -> u32 {
    let be = |i: usize, n: usize| b.get(i..i + n).map_or(0, |x| x.iter().fold(0u32, |a, c| a << 8 | *c as u32));
    let le = |i: usize, n: usize| b.get(i..i + n).map_or(0, |x| x.iter().rev().fold(0u32, |a, c| a << 8 | *c as u32));
    if b.starts_with(b"\x89PNG") { return be(16, 4).max(be(20, 4)) }
    if b.starts_with(b"GIF8") { return le(6, 2).max(le(8, 2)) }
    if b.starts_with(b"RIFF") {
        return match b.get(12..16) { Some(b"VP8X") => le(24, 3).max(le(27, 3)) + 1, Some(b"VP8L") => (le(21, 4) & 0x3fff).max(le(21, 4) >> 14 & 0x3fff) + 1, Some(b"VP8 ") => (le(26, 2) & 0x3fff).max(le(28, 2) & 0x3fff), _ => 0 }
    }
    // (JPEG: from one mark to the next, up to that of the frame)
    let mut i = 2;
    while be(i, 1) == 0xff && be(i + 2, 2) >= 2 {
        if matches!(be(i + 1, 1), 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) { return be(i + 5, 2).max(be(i + 7, 2)) }
        i += 2 + be(i + 2, 2) as usize;
    }
    0
}
/// What a file is: a picture by its first bytes, anything else by its name — one that is called a picture and is none is nothing in particular.
pub fn kind(name: &str, head: &[u8]) -> String {
    if let Some(m) = crate::bots::sniff(head) { return m.into() }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") { return "image/gif".into() }
    mime_guess::from_path(name).first_raw().filter(|m| !picture(m)).unwrap_or("application/octet-stream").into()
}
/// A file of room `room` as the route gives it: its name, its kind. None — the room has none like it, or its bytes were deleted.
pub fn named_so(c: &Connection, room: &str, file: &str) -> Result<Option<(String, String)>> { Ok(c.query_row("SELECT name, mime FROM room_files WHERE file = ?1 AND room = ?2 AND n > 0 AND gone = 0", [file, room], |r| Ok((r.get(0)?, r.get(1)?))).optional()?) }

/// `name` cut to `max` characters, its ending kept.
fn cut(name: &str, max: usize) -> String {
    let n = name.chars().count();
    if n <= max { return name.into() }
    let end = name.rsplit_once('.').map(|(_, e)| e).filter(|e| (1..=16).contains(&e.chars().count())).map(|e| format!(".{e}")).unwrap_or_default();
    format!("{}{end}", name.chars().take(max - end.chars().count()).collect::<String>())
}
/// The name of a file as the feed shows it, whatever it came with: one line, nothing invisible.
pub fn title(name: &str) -> String { let t = cut(&crate::botitems::line(name, 1_000), NAME_MAX); if t.is_empty() { "file".into() } else { t } }
/// `names`, each cut to `max` characters and `bytes`, and no two alike: the second one of a name gets a number before its ending, `-2`, for which there is always room.
fn apart(names: impl IntoIterator<Item = String>, max: usize, bytes: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let (stem, end) = match name.rsplit_once('.') { Some((s, e)) if !s.is_empty() && (1..=16).contains(&e.chars().count()) => (s, format!(".{e}")), _ => (name.as_str(), String::new()) };
        let with = |mark: &str| {
            let (mut s, tail) = (String::new(), format!("{mark}{end}"));
            for ch in stem.chars().take(max.saturating_sub(tail.chars().count())) { if s.len() + ch.len_utf8() + tail.len() > bytes { break } s.push(ch); }
            s + &tail
        };
        let one = std::iter::once(with("")).chain((2..).map(|k| with(&format!("-{k}")))).find(|n| !out.contains(n)).unwrap_or_default();
        out.push(one);
    }
    out
}
/// The names of the files of one report as the feed shows them. (Two that differ in what nobody sees alone are two: the store knows a file of a report by its name.)
pub fn titles<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> { apart(names.into_iter().map(title), NAME_MAX, usize::MAX) }
/// What the files of one line are called in the workspace, in their order: letters and digits of any script, `-`, `_`, `.`; no dot in front; none that an engine takes for orders; no two alike.
pub(crate) fn called(names: &[String]) -> Vec<String> {
    apart(names.iter().map(|name| {
        let plain: String = name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect();
        let mut plain = plain.trim_start_matches('.').to_string();
        if plain.is_empty() { plain = "file".into(); }
        if ORDERS.contains(&plain.to_lowercase().as_str()) { plain.insert(0, '_'); }
        plain
    }), LAID_MAX, LAID_BYTES)
}
/// The files of line `n`, each with what it is called in the workspace: by the names of all of them, those too whose bytes are gone — the others keep theirs.
fn of_line(c: &Connection, room: &str, n: i64) -> Result<Vec<(NewFile, String, bool)>> {
    let all = c.prepare_cached("SELECT file, name, mime, size, gone FROM room_files WHERE room = ?1 AND n = ?2 ORDER BY rowid")?.query_map(params![room, n], |r| Ok((NewFile { file: r.get(0)?, name: r.get(1)?, mime: r.get(2)?, size: r.get(3)? }, r.get::<_, bool>(4)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let names = called(&all.iter().map(|f| f.0.name.clone()).collect::<Vec<_>>());
    Ok(all.into_iter().zip(names).map(|((f, gone), name)| (f, name, gone)).collect())
}

// ---- to the bots ----

/// The files of all that `b` is about to read lie in the directory of his chat, and its box is open — else the turn waits (`No::Held("files", …)`) while they are laid.
pub async fn ready(app: &Arc<App>, b: &Bot, t: &Row, chat: &str, now: i64) -> Result<(), No> {
    if !READY { return Ok(()) }
    let ws = b.workspace.as_str();
    crate::reports::open_room(app, ws, chat).await;
    // (no plan: nothing he is about to read has a file as far as anybody knows — `give` knows)
    let Some(plan) = lock(&work(app).plans).get(&t.id).cloned() else { return Ok(()) };
    let want = lock(&plan).want.clone();
    if want.is_empty() { return Ok(()) }
    let dir = dir_of(app, b, chat).await;
    // (None: nobody says what lies there. Nothing is written over what the bot may have changed)
    let there = match &dir { Some(d) => look(app, ws, d, &t.room, &want).await, None => None };
    let known = there.is_some();
    let missing = lock(&plan).missing(want, there.unwrap_or_default(), now);
    if missing.is_empty() {
        if let Some(l) = lock(&work(app).laying).get(ws).filter(|l| l.turn == t.id) { l.task.abort(); }
        return Ok(())
    }
    // (a workspace that does not say what lies there is asked and does not answer: that is time of theirs as well)
    let copied = match dir.filter(|_| known) { Some(d) => lay(app, ws, t, d, &missing, plan.clone()), None => missing.iter().map(|w| w.file.clone()).collect() };
    lock(&plan).goes_on(&copied, now);
    Err(No::Held("files", said!("the room's files are being copied to the workspace").into()))
}
impl Plan {
    /// Those of `want` that do not lie there yet and are still to be waited for. Each has two minutes of its own, and of being copied alone: nobody copies it while the bot waits for his place, while his workspace stands or another turn's
    /// files are being copied there. One whose time is over is given up: the turn goes without it, and says so.
    fn missing(&mut self, want: Vec<Want>, lies: HashMap<String, String>, now: i64) -> Vec<Want> {
        self.lies = lies;
        let missing: Vec<Want> = want.into_iter().filter(|w| !self.lies.contains_key(&w.file) && !self.not.contains_key(&w.file)).collect();
        self.under_way.retain(|f, _| missing.iter().any(|w| w.file == *f));
        // (looked at every ten seconds: what is longer than half a minute he has waited for something else)
        for (had, at) in self.under_way.values_mut() { if *at != 0 { *had += (now - *at).clamp(0, STEP_MS); *at = now; } }
        let (over, missing): (Vec<Want>, Vec<Want>) = missing.into_iter().partition(|w| self.under_way.get(&w.file).is_some_and(|t| t.0 >= LAY_MS));
        self.not.extend(over.into_iter().map(|w| (w.file, NOT_IN_TIME)));
        missing
    }
    /// The files `copied` are under way from now on, the others are not.
    fn goes_on(&mut self, copied: &HashSet<String>, now: i64) { for (f, t) in self.under_way.iter_mut() { if !copied.contains(f) { t.1 = 0; } } for f in copied { self.under_way.entry(f.clone()).or_default().1 = now; } }
}
/// The directory chat `chat` works in: by its record — his place may be another one since —; of a chat made this moment, which the hub has not heard of yet, by the workspace's list. None: nobody says now.
async fn dir_of(app: &App, b: &Bot, chat: &str) -> Option<String> {
    if let Some(d) = app.hub.record_of(&b.workspace, chat).as_ref().and_then(works_in) { return Some(d) }
    let list = app.core_get(&format!("/projects/{}/sessions", b.workspace)).await.ok()?;
    list.as_array()?.iter().find(|s| s["id"] == chat).and_then(works_in).or_else(|| works_in(&crate::bots::session_body(b).ok()?))
}
/// The directory the record of a chat names, when a path can be made of it.
pub(crate) fn works_in(s: &Value) -> Option<String> { s["cwd"].as_str().filter(|d| d.starts_with('/') && !d.contains("..") && !d.chars().any(char::is_control)).map(|d| d.trim_end_matches('/').to_string()) }
fn folder(dir: &str, room: &str) -> String { format!("{dir}/{FOLDER}/{room}") }
/// The folder in which the files of the talk before the last beginning lie for `b`, whose new chat works where he is at home; None — nothing of it was ever copied there, or the owner has deleted all of it.
pub fn former(c: &Connection, r: &Room, b: &Bot) -> Result<Option<String>> {
    let Some(dir) = crate::bots::session_body(b).ok().and_then(|s| s["cwd"].as_str().map(str::to_string)) else { return Ok(None) };
    let some: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM room_files f, json_each(f.laid) d WHERE f.room = ?1 AND f.n BETWEEN 1 AND ?2 AND f.gone = 0 AND d.value = ?3)", params![r.id, r.anew, dir], |x| x.get(0))?;
    Ok(some.then(|| folder(&dir, &r.id)))
}

/// Where those of `want` lie that lie in `dir`: laid there whole once, and there by the workspace's word of this moment. None: it does not say.
async fn look(app: &App, ws: &str, dir: &str, room: &str, want: &[Want]) -> Option<HashMap<String, String>> {
    let laid: HashSet<String> = app.store.read(|c| {
        let mut st = c.prepare_cached("SELECT EXISTS(SELECT 1 FROM room_files f, json_each(f.laid) d WHERE f.file = ?1 AND d.value = ?2)")?;
        let mut laid = HashSet::new();
        for w in want { if st.query_row([w.file.as_str(), dir], |r| r.get(0))? { laid.insert(w.file.clone()); } }
        Ok(laid)
    }).ok()?;
    let lines: BTreeSet<i64> = want.iter().filter(|w| laid.contains(&w.file)).map(|w| w.n).collect();
    let mut there: HashMap<i64, HashMap<String, i64>> = HashMap::new();
    for (n, r) in futures_util::future::join_all(lines.into_iter().map(|n| async move { (n, files(app, ws, &format!("{}/{n}", folder(dir, room))).await) })).await { there.insert(n, r?); }
    Some(want.iter().filter(|w| laid.contains(&w.file) && there.get(&w.n).is_some_and(|l| l.contains_key(&w.name))).map(|w| (w.file.clone(), format!("{}/{}/{}", folder(dir, room), w.n, w.name))).collect())
}
/// The files in directory `path` of workspace `ws`, each with its size; none when there is no such directory. None: it did not say.
async fn files(app: &App, ws: &str, path: &str) -> Option<HashMap<String, i64>> { in_folder(app, ws, path).await.ok() }
/// … or why it did not.
pub(crate) async fn in_folder(app: &App, ws: &str, path: &str) -> Result<HashMap<String, i64>, Off> {
    match fs(app, Method::GET, ws, "", &[("path", path)], None, LOOK).await {
        Ok(v) => Ok(v["entries"].as_array().ok_or(Off::Away)?.iter().filter(|e| e["kind"] == "file").filter_map(|e| Some((e["name"].as_str()?.to_string(), e["size"].as_i64().unwrap_or(-1)))).collect()),
        Err(Off::Gone) => Ok(HashMap::new()),
        Err(w) => Err(w),
    }
}
/// One request to the files of workspace `ws`, through the core: its answer, or why there is none, by whose words that is (flowchat.rs `off`).
pub(crate) async fn fs(app: &App, m: Method, ws: &str, tail: &str, q: &[(&str, &str)], body: Option<reqwest::Body>, wait: Duration) -> Result<Value, Off> {
    let mut r = app.core_request(m, &format!("/projects/{ws}/fs{tail}")).map_err(|e| Off::No(format!("{e:#}")))?.query(q).timeout(wait);
    if let Some(b) = body { r = r.header("content-type", if tail == "/mkdir" { "application/json" } else { "application/octet-stream" }).body(b); }
    let a = app.core_send(r).await.map_err(|_| Off::Away)?;
    let (code, text) = (a.status(), a.text().await.map_err(|_| Off::Away)?);
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if code.is_success() { return Ok(v) }
    let why = crate::i18n::heard(&v).unwrap_or_else(|| text.into());
    Err(flowchat::off(&anyhow::anyhow!(said!("core {}: {}", code.as_u16(), why))))
}

/// Whether files are being copied into workspace `ws` (tests).
#[cfg(test)]
pub(crate) fn laying(app: &App, ws: &str) -> bool { lock(&work(app).laying).contains_key(ws) }
/// The service goes, and its copying with it, where that lives in a runtime of the test's own (tests).
#[cfg(test)]
pub(crate) fn cut_off(app: &App) { for l in lock(&work(app).laying).values() { l.task.abort(); } }
/// The workspace is free for the next copying, however this one ends.
struct UnderWay(Arc<App>, String);
impl Drop for UnderWay { fn drop(&mut self) { lock(&work(&self.0).laying).remove(&self.1); } }
/// The files `missing` of turn `t` are copied into `dir` — unless some are being copied in that workspace already: then they come behind those. Which of them are under way now: for another bot into the same directory is as good.
fn lay(app: &Arc<App>, ws: &str, t: &Row, dir: String, missing: &[Want], plan: Arc<Mutex<Plan>>) -> HashSet<String> {
    let mut all = lock(&work(app).laying);
    let files: HashSet<String> = missing.iter().map(|w| w.file.clone()).collect();
    if let Some(l) = all.get(ws) { return if l.dir == dir { files.intersection(&l.files).cloned().collect() } else { HashSet::new() } }
    let (app, w, turn, room, into, missing) = (app.clone(), ws.to_string(), t.id, t.room.clone(), dir.clone(), missing.to_vec());
    let task = tokio::spawn(async move {
        let one = UnderWay(app.clone(), w.clone());
        // (over with its turn, in the middle of a file too: his ■ while the workspace hangs on one, and the next bot's are waiting)
        let copied = async { tokio::select! { _ = copy(&app, &w, turn, &room, &dir, missing, &plan) => {} _ = async { while needed(&app, turn) { tokio::time::sleep(PAUSE).await; } } => {} } };
        let _ = tokio::time::timeout(Duration::from_millis(LAY_MS as u64), copied).await;
        // (the room was deleted meanwhile, and what has just been written is in no row of it)
        let _ = app.store.tx(|c| if rooms::room(c, &room)?.is_none() { litters(c, &w, &dir, &room) } else { Ok(()) });
        drop(one);
        // (the try that has begun this may not have written down yet that it waits for it)
        for _ in 0..1_200 { if !crate::botinbox::room_ready(&app, &w, turn) { break } tokio::time::sleep(Duration::from_millis(50)).await; }
    });
    all.insert(ws.to_string(), Laying { turn, dir: into, files: files.clone(), task: task.abort_handle() });
    files
}
/// Whether turn `turn` is to have its files still: no more once it is over — the owner's ■, the room begun anew or deleted.
fn needed(app: &App, turn: i64) -> bool { app.store.read(|c| Ok(c.query_row("SELECT 1 FROM room_turns WHERE id = ?1 AND state != 'done' AND stop IS NULL", [turn], |_| Ok(())).optional()?.is_some())).unwrap_or(true) }
/// Each of `files`, one after another; what has become of it stands in the plan.
async fn copy(app: &App, ws: &str, turn: i64, room: &str, dir: &str, files: Vec<Want>, plan: &Mutex<Plan>) {
    let mut hidden = false;
    for w in files {
        let (at, mut tries) = (format!("{}/{}", folder(dir, room), w.n), 0);
        loop {
            if !needed(app, turn) { return }
            begins(app, &w.file, dir);
            let bytes = tokio::fs::read(uploads::path(app, &w.file)).await;
            let gone = bytes.is_err();
            let why = match put(app, ws, dir, &format!("{at}/{}", w.name), bytes.ok(), &mut hidden).await {
                Ok(_) => { lies(app, &w.file, dir); break }
                // (its bytes were deleted this moment: its row says so)
                Err(_) if gone => Some(NOT_IN_TIME),
                Err(Off::No(e)) if uploads::no_space(&e) => Some(NO_SPACE),
                // (refused by what it is, again: asking once more brings nothing)
                Err(Off::No(_)) if tries >= 2 => Some(NOT_IN_TIME),
                Err(_) => None,
            };
            if let Some(why) = why {
                if !gone { unput(app, ws, &format!("{at}/{}", w.name)).await; }
                lock(plan).not.insert(w.file.clone(), why);
                break
            }
            tries += 1;
            tokio::time::sleep(PAUSE).await;
        }
    }
}
/// A file of the owner's is written to `path`, in the folder of all files (`FOLDER`) under directory `dir` of workspace `ws`: whole, or not at all. `hidden` — git has been told already. (No bytes: they were deleted this moment)
pub(crate) async fn put(app: &App, ws: &str, dir: &str, path: &str, bytes: Option<Vec<u8>>, hidden: &mut bool) -> Result<(), Off> {
    fs(app, Method::POST, ws, "/mkdir", &[], Some(json!({ "path": path.rsplit_once('/').map_or("", |p| p.0) }).to_string().into()), LOOK).await?;
    if !*hidden { hide(app, ws, dir).await?; *hidden = true; }
    fs(app, Method::PUT, ws, "/file", &[("path", path), ("whole", "1")], Some(bytes.ok_or(Off::Gone)?.into()), Duration::from_millis(LAY_MS as u64)).await.map(|_| ())
}
/// … what a write that was refused has left there goes (an adapter that finds no room for a second copy writes in place: agentd fs.rs `write_whole`).
pub(crate) async fn unput(app: &App, ws: &str, path: &str) { let _ = fs(app, Method::DELETE, ws, "", &[("path", path)], None, LOOK).await; }
/// Git sees nothing of the folder.
async fn hide(app: &App, ws: &str, dir: &str) -> Result<(), Off> {
    let at = format!("{dir}/{FOLDER}");
    if files(app, ws, &at).await.ok_or(Off::Away)?.contains_key(".gitignore") { return Ok(()) }
    fs(app, Method::PUT, ws, "/file", &[("path", &format!("{at}/.gitignore"))], Some("*\n".into()), LOOK).await.map(|_| ())
}
/// File `file` is about to be written into `dir`: nobody believes that it lies there, but its room takes that directory along when it goes — the service may die, or the two minutes be over, between the file and the word that it is whole.
fn begins(app: &App, file: &str, dir: &str) { laid(app, file, dir, &format!("{BEGUN}{dir}")); }
/// … and lies there now, whole.
fn lies(app: &App, file: &str, dir: &str) { laid(app, file, dir, dir); }
/// (either word takes the place of the other: a copy that lay there whole once, and is written anew, is a stump until it is whole again)
fn laid(app: &App, file: &str, dir: &str, word: &str) { let _ = app.store.tx(|c| Ok(c.execute("UPDATE room_files SET laid = (SELECT json_group_array(value) FROM (SELECT value FROM json_each(laid) WHERE value NOT IN (?2, ?3) UNION ALL SELECT ?4)) WHERE file = ?1", [file, dir, &format!("{BEGUN}{dir}"), word])?)); }
/// (how `laid` has a directory in which the file was begun alone)
const BEGUN: char = '?';

/// What was read for a turn before its change: where its files lie, its pictures.
pub struct Loaded { plan: Arc<Mutex<Plan>>, lies: HashMap<String, String>, not: HashMap<String, &'static str>, pictures: Vec<(Picture, Option<String>)>, /// his engine is shown no pictures: he has their paths
    blind: bool }
/// (of the pictures the newest that fit, by their sizes; the others are not read)
pub fn load(app: &App, r: &Room, turn: i64, b: &Bot, _chat: &str) -> Loaded {
    let now = chrono::Utc::now().timestamp_millis();
    let plan = { let mut all = lock(&work(app).plans); all.retain(|id, p| *id == turn || now - lock(p).touched < 3_600_000); all.entry(turn).or_default().clone() };
    let (lies, not, pictures) = { let mut p = lock(&plan); p.touched = now; (p.lies.clone(), p.not.clone(), p.pictures.clone()) };
    let (old, mut size, mut n) = (files_dir(app, &r.id), 0usize, 0usize);
    let pictures = pictures.into_iter().map(|p| {
        let at = if p.old { old.join(&p.file) } else { uploads::path(app, &p.file) };
        let fits = n < PICTURES && std::fs::metadata(&at).is_ok_and(|m| size + (m.len() as usize).div_ceil(3) * 4 <= PICTURES_MAX);
        let data = fits.then(|| std::fs::read(&at).ok()).flatten().filter(|b| side(b) <= SIDE_MAX).map(|b| base64::engine::general_purpose::STANDARD.encode(b));
        if let Some(d) = &data { size += d.len(); n += 1; }
        (p, data)
    }).collect();
    Loaded { plan, lies, not, pictures, blind: b.agent == "antigravity" }
}
/// A file of line `n`: it lies for him at `path`, or — `why` is not empty — it does not.
#[derive(Debug, Clone, PartialEq)]
pub struct Laid { pub n: i64, pub name: String, pub path: String, pub size: i64, pub why: &'static str }
pub struct Given { pub pictures: Vec<Value>, pub unseen: usize, pub laid: Vec<Laid> }
impl Loaded {
    /// What goes with the turn: of the messages it answers (`mine`) and of the news. None — these lines have files that were not made ready: they stand in the plan of the turn now.
    pub fn give(&self, c: &Connection, r: &Room, mine: &[Line], news: &[Line]) -> Result<Option<Given>> {
        let mut of = HashMap::new();
        for l in mine.iter().chain(news) { of.insert(l.n, of_line(c, &r.id, l.n)?); }
        let (mut want, mut pictures) = (Vec::new(), Vec::new());
        // (the newest first)
        for l in mine.iter().rev().chain(news.iter().rev()) {
            for f in l.data["files"].as_array().into_iter().flatten().filter(|_| l.kind == "owner") { pictures.push(Picture { file: f["file"].as_str().filter(|x| crate::ids::plain_id(x)).unwrap_or("-").into(), mime: f["mime"].as_str().unwrap_or("").into(), old: true }); }
            for (f, name, _) in of[&l.n].iter().filter(|f| !f.2) {
                want.push(Want { file: f.file.clone(), n: l.n, name: name.clone() });
                if picture(&f.mime) && !self.blind { pictures.push(Picture { file: f.file.clone(), mime: f.mime.clone(), old: false }); }
            }
        }
        if want.iter().any(|w| !self.lies.contains_key(&w.file) && !self.not.contains_key(&w.file)) || !pictures.iter().eq(self.pictures.iter().map(|p| &p.0)) {
            let mut p = lock(&self.plan);
            (p.want, p.pictures) = (want, pictures);
            return Ok(None)
        }
        let laid = news.iter().chain(mine).flat_map(|l| of[&l.n].iter().map(|(f, _, gone)| {
            let (path, why) = match (gone, self.lies.get(&f.file)) { (true, _) => (String::new(), DELETED), (_, Some(p)) => (p.clone(), ""), _ => (String::new(), self.not[&f.file]) };
            Laid { n: l.n, name: f.name.clone(), path, size: f.size, why }
        })).collect();
        let shown: Vec<Value> = self.pictures.iter().filter_map(|(p, d)| Some(json!({ "type": "image", "source": { "type": "base64", "media_type": p.mime, "data": d.as_ref()? } }))).collect();
        Ok(Some(Given { unseen: self.pictures.len() - shown.len(), pictures: shown, laid }))
    }
}

// ---- back ----

/// Whether the bot has given files back in turn `turn`.
pub fn any(c: &Connection, turn: i64) -> Result<bool> { Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM room_files WHERE turn = ?1 AND turn != 0 AND n = 0)", [turn], |r| r.get(0))?) }
/// The turn has ended with line `k` (0 — with none): its files stand under it, or under a late line of their own, whose number comes back. (Of a bot who was taken out while it ran — roomedit.rs `left` — nothing comes into the feed.)
pub fn lands(c: &Connection, r: &Room, t: &Row, k: i64, now: i64) -> Result<Option<i64>> {
    if !any(c, t.id)? { return Ok(None) }
    // (nobody names them any more: they go as what no message names does — uploads.rs `tidy`)
    if crate::roomedit::left(t) { c.execute("DELETE FROM room_files WHERE turn = ?1 AND n = 0", [t.id])?; return Ok(None) }
    let own = if k > 0 { None } else { Some(own_line(c, r, &t.bot, (t.request, t.msgs.first().copied()), true, "", t.chat.as_deref().unwrap_or(""), None, t.from_seq.unwrap_or(0), now)?) };
    c.execute("UPDATE room_files SET n = ?2 WHERE turn = ?1 AND n = 0", params![t.id, own.unwrap_or(k)])?;
    Ok(own)
}
/// "Start over" (roomedit.rs `begun`, before its line): what the bots have handed in and no line has yet is of the talk that ends here. It stands over the divider,
/// each turn's under a line of its own: the owner has it, and nobody is given it as news of the talk that begins.
pub fn land(c: &Connection, r: &Room, now: i64) -> Result<()> {
    let turns = c.prepare_cached("SELECT DISTINCT turn FROM room_files WHERE room = ?1 AND n = 0 AND turn != 0 ORDER BY turn")?.query_map([&r.id], |x| x.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for id in turns { if let Some(t) = rooms::rows(c, "id = ?1", &[&id])?.pop() { lands(c, r, &t, 0, now)?; } }
    Ok(())
}
/// What a bot has handed in, in a turn that was closed without a word of its end — he was deleted, or his workspace was —, stands in the feed too: he has read that it is in the room, and nobody else has it. With every look into the boxes
/// (reports.rs `sweep`).
pub fn strays(app: &Arc<App>, now: i64) {
    let left = app.store.read(|c| Ok(c.prepare_cached("SELECT DISTINCT f.turn FROM room_files f JOIN room_turns t ON t.id = f.turn WHERE f.turn != 0 AND f.n = 0 AND t.state = 'done'")?.query_map([], |r| r.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)).unwrap_or_default();
    for id in left {
        let own = app.store.tx(|c| { let Some(t) = rooms::rows(c, "id = ?1", &[&id])?.pop() else { return Ok(None) }; let Some(r) = rooms::room(c, &t.room)? else { return Ok(None) }; Ok(lands(c, &r, &t, 0, now)?.map(|n| (r, n))) });
        if let Ok(Some((r, n))) = own { roomrun::tell_late(app, &r, n); roomrun::changed(app, &r.id); }
    }
}
/// A line for what a bot has given back when none of his answers has it: it is none of the two late words he has of a request (`report`), and calls nobody. `late` — no turn of his that somebody waits for goes on.
#[allow(clippy::too_many_arguments)]
fn own_line(c: &Connection, r: &Room, bot: &str, (request, first): (i64, Option<i64>), late: bool, text: &str, chat: &str, rid: Option<String>, seq: i64, now: i64) -> Result<i64> {
    let (text, about) = (text.trim(), roomrun::about(c, &r.id, request, first)?);
    let cut = text.chars().count().saturating_sub(rooms::ANSWER_MAX);
    rooms::add(c, &r.id, &Line { kind: "answer".into(), bot: bot.into(), request, rid, text: text.chars().take(rooms::ANSWER_MAX).collect(), data: json!({ "asks": [], "whole": false, "late": late, "cut": cut, "for": about.iter().collect::<Vec<_>>(), "chat": chat, "seq": seq, "report": true }), at: now, ..Default::default() })
}
/// What he says of a file beside it, when it stands under his answer: one line, no longer.
const BESIDE_MAX: usize = 300;
/// Where a report has gone: into the turn that runs, whose end tells of it — under his answer, or right into the feed when it has more words than that —; under a line of its own, which is to be told; or why it goes nowhere.
#[derive(Debug, PartialEq)]
pub enum Took { Under, Own(i64), No(&'static str) }
/// … nor does anything he hands in while he is out of the room (reports.rs `read_past` too).
pub const OUT: &str = "the bot is no longer in this room";
fn mark(chat: &str, name: &str) -> String { format!("{chat}/{name}") }
/// Report `name` out of the box of chat `chat` was taken before: the service went before the box was cleared.
pub fn had(c: &Connection, chat: &str, name: &str) -> Result<bool> { Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM room_files WHERE report = ?1) OR EXISTS(SELECT 1 FROM room_feed WHERE rid = ?2)", [mark(chat, name), format!("report:{chat}:{name}")], |r| r.get(0))?) }
/// Report `name` of chat `chat` of room `room` in workspace `ws`, its files on the host already. Whether a turn of his runs is read in the change that writes it down: his answer has the files, or has not. (`seq` — how far his journal goes; `works` — what
/// his chat has at work now, for `whose` it is.)
#[allow(clippy::too_many_arguments)]
pub fn report(c: &Connection, ws: &str, room: &str, chat: &str, name: &str, text: &str, files: &[NewFile], seq: i64, works: &[String], now: i64) -> Result<Took> {
    let Some(r) = rooms::room(c, room)?.filter(|r| r.workspace == ws) else { return Ok(Took::No("this room is gone")) };
    // (nor of one who is back, while the ■ that came back with him is not carried out: he had handed it in while he was out — `Member::unheard`)
    let Some(m) = r.members.iter().find(|m| m.chat.as_deref() == Some(chat) && !m.unheard()) else { return Ok(Took::No(OUT)) };
    let turns = rooms::rows(c, "room = ?1 AND bot = ?2 AND given_at IS NOT NULL ORDER BY id", &[&r.id, &m.bot])?;
    let going = turns.iter().find(|t| t.is != Is::Done && t.chat.as_deref() == Some(chat));
    if going.is_some_and(crate::roomedit::left) { return Ok(Took::No(OUT)) }
    let report = mark(chat, name);
    // (words alone have no answer they could stand under: they are a line of their own whether he is at work or not. So are words that are more than the one line he was asked for beside a file: his answer does not have them, and nobody
    // else would)
    let brief = text.trim().lines().count() <= 1 && text.chars().count() <= BESIDE_MAX;
    if let Some(t) = going.filter(|_| !files.is_empty() && brief) { for f in files { row(c, &r.id, 0, &m.bot, t.id, &report, f, now)?; } return Ok(Took::Under) }
    let of = match going { Some(t) => Some(t), None => crate::roomjobs::whose(c, &turns.iter().collect::<Vec<_>>(), works)? };
    let of = match of { Some(t) => (t.request, t.msgs.first().copied()), None => (rooms::newest(c, &r.id)?.map_or(0, |q| q.id), None) };
    let late = going.is_none_or(|t| t.is == Is::Late);
    let n = own_line(c, &r, &m.bot, of, late, text, chat, Some(format!("report:{chat}:{name}")), seq, now)?;
    for f in files { row(c, &r.id, n, &m.bot, 0, &report, f, now)?; }
    // (in a turn somebody waits for it is one of his answers: the end of the request tells of them all, once)
    Ok(if late { Took::Own(n) } else { Took::Under })
}

// ---- a room that is no more ----

/// The folder of room `room` in directory `dir` of workspace `ws` is to go once the workspace runs.
fn litters(c: &Connection, ws: &str, dir: &str, room: &str) -> Result<()> { c.execute("INSERT INTO room_litter (workspace, path) VALUES (?1, ?2) ON CONFLICT DO NOTHING", [ws, &folder(dir, room)])?; Ok(()) }
/// The room is deleted: its rows go, the copies in the workspace are litter. The files whose bytes are to be erased.
pub fn forget_room(c: &Connection, r: &Room) -> Result<Vec<String>> {
    for dir in c.prepare("SELECT DISTINCT d.value FROM room_files f, json_each(f.laid) d WHERE f.room = ?1")?.query_map([&r.id], |x| x.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()? { litters(c, &r.workspace, dir.trim_start_matches(BEGUN), &r.id)?; }
    let files = c.prepare("SELECT file FROM room_files WHERE room = ?1")?.query_map([&r.id], |x| x.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    c.execute("DELETE FROM room_files WHERE room = ?1", [&r.id])?;
    Ok(files)
}
/// The copies that are left of deleted rooms go, in workspace `ws`, which runs.
pub async fn litter(app: &Arc<App>, ws: &str, now: i64) {
    let list = app.store.read(|c| Ok(c.prepare("SELECT path FROM room_litter WHERE workspace = ?1")?.query_map([ws], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)).unwrap_or_default();
    for path in list {
        let key = (ws.to_string(), path.clone());
        if lock(&work(app).litter).get(&key).is_some_and(|l| l.1 > now && l.1 - now <= 60_000 * LITTER_TRIES as i64) { continue }
        let said = fs(app, Method::DELETE, ws, "", &[("path", &path), ("recursive", "1")], None, LOOK).await;
        // (gone in the adapter's words alone. One that refuses — a file in there is not the workspace's own — is asked a few times more, and then let be: one folder is not worth a request a minute for ever)
        let done = match said {
            Ok(_) | Err(Off::Gone) => true,
            Err(w) => { let mut all = lock(&work(app).litter); let l = all.entry(key.clone()).or_default(); if matches!(w, Off::No(_)) { l.0 += 1; } l.1 = now + 60_000 * l.0.max(1) as i64; if l.0 >= LITTER_TRIES { tracing::warn!("rooms: {ws}: the files folder of the deleted room was not removed: {w:?}"); } l.0 >= LITTER_TRIES }
        };
        if done { lock(&work(app).litter).remove(&key); let _ = app.store.tx(|c| Ok(c.execute("DELETE FROM room_litter WHERE workspace = ?1 AND path = ?2", [ws, &path])?)); }
    }
}
/// Once an hour (the loop of the boxes, reports.rs): the bytes nobody names (uploads.rs); what is left of a room the service of before has deleted, put back for a while; and the folders in a workspace that was deleted, which are asked for
/// by nobody any more — the core has not known it for an hour.
pub fn tidy(app: &App, now: i64) {
    if !uploads::tidy(app, now) || !app.hub.loaded() { return }
    // (that service knows neither of these tables. Which workspace the room was of nobody has written down: its folder is asked for in each — its name is no other room's —, and where there is none the adapter says so)
    let all: Vec<String> = app.hub.snapshot()["projects"].as_array().into_iter().flatten().filter_map(|p| p["name"].as_str().map(str::to_string)).collect();
    let _ = app.store.tx(|c| {
        for (room, dir) in c.prepare("SELECT DISTINCT f.room, d.value FROM room_files f, json_each(f.laid) d WHERE f.room NOT IN (SELECT id FROM rooms)")?.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()? { for ws in &all { litters(c, ws, dir.trim_start_matches(BEGUN), &room)?; } }
        Ok(c.execute("DELETE FROM room_files WHERE room NOT IN (SELECT id FROM rooms)", [])?)
    });
    let all = app.store.read(|c| Ok(c.prepare("SELECT DISTINCT workspace FROM room_litter")?.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<HashSet<_>>>()?)).unwrap_or_default();
    let lost: HashSet<String> = all.into_iter().filter(|w| !app.hub.known(w)).collect();
    let was = std::mem::replace(&mut *lock(&work(app).lost), lost.clone());
    for w in lost.intersection(&was) { let _ = app.store.tx(|c| Ok(c.execute("DELETE FROM room_litter WHERE workspace = ?1", [w])?)); }
}

// ---- the words for the bots ----

/// `under(&Said, &Line) -> String` under a line of the news; `before(&Said) -> String` behind them, of one who begins anew; `unseen(&Said) -> String` — the
/// pictures that are not shown; `block(&Said) -> String` before "Only the last message of this turn is posted…". They say something new once `Said` has it:
/// `files`, `former` — why one does not lie there is `roomtext::files::NO_SPACE`, `NOT_IN_TIME` or `DELETED` —, `parts.files` (`READY`). The answer to a report is
/// `roomtext::files::SENT`.
pub use crate::roomtext::files::{before, block, under, unseen};
