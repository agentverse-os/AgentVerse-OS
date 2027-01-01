//! The bytes of the files the owner sends and the bots give back: `<data>/files/<id>`, what is not whole yet — `<id>.part`. Nothing here knows of rooms but which
//! files they name.
//!
//! The directory itself says how far a file has come and what all of them take: a restart loses nothing of it. **One hand at a time** (`hand`): two devices may send one file, a message may name what a clean-up is about to delete.
//! The hand is taken before the store, never behind it: nothing that runs in a change of the store comes here.
use crate::botinbox::Said as No;
use crate::roomapi::{bad, body_of, no, not_ready, store, Body, R};
use crate::App;
use anyhow::Result;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const PIECE_MAX: usize = 512 * 1024;
const MB: i64 = 1024 * 1024;
/// One file; the files of all rooms together, with what is not whole yet; and so much stays free on the disk of the server, on which the databases lie too.
const FILE_MAX: i64 = 50 * MB;
const ALL_MAX: i64 = 4096 * MB;
const FLOOR: i64 = 2048 * MB;
/// What no message names is kept so long, and is looked for so often.
const KEEP_MS: i64 = 48 * 3_600_000;
const TIDY_MS: i64 = 3_600_000;
/// What the owner may delete at once when the store is full: the files older than so many days.
const DAYS: [i64; 3] = [30, 7, 1];
const DAY_MS: i64 = 86_400_000;
/// … and these are they: whole, and under a line he has seen.
const OLD: &str = "gone = 0 AND n > 0 AND at < ?1";
/// `df` is asked at most so often.
const ASK_EVERY: Duration = Duration::from_secs(10);

/// What is kept of it in the process (roomfiles.rs `Work`).
#[derive(Default)]
pub struct Host { one: Mutex<()>, /// what `df` has said, and when
    free: Mutex<Option<(Instant, i64)>>, /// when what nobody names was looked for last (ms)
    tidied: AtomicI64, /// tests: what is free on the disk; the disk is full behind so many bytes of the next piece
    #[cfg(test)] pub says: Mutex<Option<i64>>, #[cfg(test)] pub takes: Mutex<Option<usize>> }
#[cfg(test)]
impl Host { /// what nobody names is looked for at once
    pub fn forget_for_tests(&self) { self.tidied.store(1, SeqCst); } }
fn host(app: &App) -> &Host { &app.channels.reports.files.host }
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|p| p.into_inner()) }
/// Whoever writes, names or deletes a file has the hand.
pub fn hand(app: &App) -> MutexGuard<'_, ()> { lock(&host(app).one) }

fn dir(app: &App) -> PathBuf { app.data.join("files") }
/// Where file `id` lies once it is whole.
pub fn path(app: &App, id: &str) -> PathBuf { dir(app).join(id) }
fn part(app: &App, id: &str) -> PathBuf { dir(app).join(format!("{id}.part")) }
/// The name the page has given a file: nothing in it leads anywhere.
pub fn good(id: &str) -> bool { (16..=64).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')) }
fn len(p: &std::path::Path) -> Option<i64> { std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len() as i64) }
/// How much of file `id` is here, and whether that is all of it.
pub fn state(app: &App, id: &str) -> (i64, bool) { match len(&path(app, id)) { Some(n) => (n, true), None => (len(&part(app, id)).unwrap_or(0), false) } }
/// The first bytes of a whole file: they say whether it is a picture.
pub fn head(app: &App, id: &str) -> Vec<u8> {
    use std::io::Read;
    let mut b = Vec::new();
    let _ = std::fs::File::open(path(app, id)).and_then(|f| f.take(16).read_to_end(&mut b));
    b
}

// ---- how much there is room for ----

fn used(app: &App) -> i64 { std::fs::read_dir(dir(app)).into_iter().flatten().flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len() as i64).sum() }
/// What is free on the disk the files lie on; None — nobody says, and a write that finds no room is refused all the same (`put`).
fn free_there(app: &App) -> Option<i64> {
    #[cfg(test)]
    if let Some(n) = *lock(&host(app).says) { return Some(n) }
    let mut kept = lock(&host(app).free);
    if let Some((at, n)) = *kept { if at.elapsed() < ASK_EVERY { return Some(n) } }
    let o = std::process::Command::new("df").args(["-B1", "--output=avail"]).arg(&app.data).output().ok()?;
    let n = String::from_utf8_lossy(&o.stdout).lines().nth(1)?.trim().parse().ok()?;
    *kept = Some((Instant::now(), n));
    Some(n)
}
/// Room for `more` bytes beside what is here, or the refusal: over what the files of all rooms may take (`cap`), or too little would stay on the disk (`disk`).
pub fn fits(app: &App, more: i64) -> Result<(), No> {
    let used = used(app);
    if used + more > ALL_MAX { return Err(full(app, "cap", used)) }
    if free_there(app).is_some_and(|f| f - more < FLOOR) { return Err(full(app, "disk", used)) }
    Ok(())
}
/// … with the way out of it: what the files older than so many days take, and the rooms that take most. No file deleted here makes a full disk of the server any better.
fn full(app: &App, of: &str, used: i64) -> No {
    let now = chrono::Utc::now().timestamp_millis();
    let (old, rooms): (Vec<Value>, Vec<Value>) = if of != "cap" { Default::default() } else {
        app.store.read(|c| {
            let old = DAYS.iter().map(|d| Ok(json!({ "days": d, "bytes": c.query_row(&format!("SELECT COALESCE(SUM(size), 0) FROM room_files WHERE {OLD}"), [now - d * DAY_MS], |r| r.get::<_, i64>(0))? }))).collect::<Result<_>>()?;
            let rooms = c.prepare("SELECT r.id, r.name, SUM(f.size) AS bytes FROM room_files f JOIN rooms r ON r.id = f.room WHERE f.gone = 0 GROUP BY r.id ORDER BY bytes DESC, r.id LIMIT 5")?.query_map([], |r| Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "bytes": r.get::<_, i64>(2)? })))?.collect::<rusqlite::Result<_>>()?;
            Ok((old, rooms))
        }).unwrap_or_default()
    };
    let words = if of == "cap" { t!("The 4 GB kept for the files of all rooms are used up") } else { t!("Less than 2 GB is left on the server's disk") };
    no(StatusCode::CONFLICT, "full", words, json!({ "of": of, "used": used, "max": ALL_MAX, "old": old, "rooms": rooms }))
}
/// Whether a write failed for want of room: the disk's, or the share of it a dataset has.
pub fn no_space(words: &str) -> bool { ["os error 28)", "os error 122)", "No space left", "quota exceeded"].iter().any(|w| words.contains(w)) }

// ---- the routes ----

fn named(id: &str) -> Result<(), No> { there()?; if good(id) { Ok(()) } else { Err(bad("id")) } }
fn there() -> Result<(), No> { if crate::roomfiles::READY { Ok(()) } else { Err(not_ready()) } }
fn upload((have, whole): (i64, bool)) -> R { Ok(Json(json!({ "have": have, "whole": whole }))) }

/// `GET /uploads/{id}`: how much of it is here. One nobody has sent is none of it.
pub async fn have(State(app): State<Arc<App>>, Path(id): Path<String>) -> R { named(&id)?; upload(state(&app, &id)) }

/// Where the piece begins, and how large the whole file is.
#[derive(serde::Deserialize, Default)]
pub struct Piece { #[serde(default)] pub at: Option<i64>, #[serde(default)] pub size: Option<i64> }
/// `PUT /uploads/{id}?at=&size=`: a piece. One that does not begin where the file ends writes nothing and gets the same answer: go on from `have`.
pub async fn piece(State(app): State<Arc<App>>, Path(id): Path<String>, q: Result<Query<Piece>, QueryRejection>, b: Result<Bytes, BytesRejection>) -> R {
    named(&id)?;
    let Query(q) = q.map_err(|_| bad("at"))?;
    let (at, size) = (q.at.filter(|n| *n >= 0).ok_or_else(|| bad("at"))?, q.size.filter(|n| (1..=FILE_MAX).contains(n)).ok_or_else(|| bad("size"))?);
    let b = b.map_err(|_| bad("body"))?;
    if at + b.len() as i64 > size { return Err(bad("size")) }
    tokio::task::spawn_blocking(move || put(&app, &id, at, size, &b)).await.map_err(|e| store(e.into()))?
}
fn put(app: &App, id: &str, at: i64, size: i64, b: &[u8]) -> R {
    let _one = hand(app);
    let (have, whole) = state(app, id);
    if whole { return upload((have, true)) }
    if have > size { return Err(bad("size")) }
    // (all of it is here, and the service went before it said so)
    if have == size { return done(app, id, size) }
    if at != have { return upload((have, false)) }
    // (by the whole of it, before its first byte is taken)
    fits(app, size - have)?;
    std::fs::create_dir_all(dir(app)).map_err(|e| store(e.into()))?;
    let put = || -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(part(app, id))?;
        #[cfg(test)]
        if let Some(n) = lock(&host(app).takes).take() { f.write_all(&b[..n])?; f.set_len(have as u64)?; return Err(std::io::Error::from_raw_os_error(28)) }
        // (what did not go in whole did not go in: the piece comes once more, and begins where the file ends)
        if let Err(e) = f.write_all(b) { f.set_len(have as u64)?; return Err(e) }
        if at + b.len() as i64 == size { f.sync_all()?; }
        Ok(())
    };
    if let Err(e) = put() { return Err(if no_space(&e.to_string()) { full(app, "disk", used(app)) } else { store(e.into()) }) }
    if at + b.len() as i64 == size { done(app, id, size) } else { upload((at + b.len() as i64, false)) }
}
fn done(app: &App, id: &str, size: i64) -> R { std::fs::rename(part(app, id), path(app, id)).map_err(|e| store(e.into()))?; upload((size, true)) }

/// `DELETE /uploads/{id}`: the owner has taken it out of a message that has not gone. What a message names stays.
pub async fn drop(State(app): State<Arc<App>>, Path(id): Path<String>) -> Result<StatusCode, No> {
    named(&id)?;
    unnamed(&app, &id).map_err(store)?;
    Ok(StatusCode::NO_CONTENT)
}
/// The bytes of file `id` go, unless a message of a room has it.
pub fn unnamed(app: &App, id: &str) -> Result<()> { let _one = hand(app); if !app.store.read(|c| of_a_message(c, id))? { away(app, id); } Ok(()) }
/// Whether a message of the owner or a bot has file `id`, or had it before its bytes were deleted.
pub fn of_a_message(c: &Connection, id: &str) -> Result<bool> { Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM room_files WHERE file = ?1)", [id], |r| r.get(0))?) }
fn away(app: &App, id: &str) { for p in [path(app, id), part(app, id)] { let _ = std::fs::remove_file(p); } }

/// `POST /uploads/free {days}`: the bytes of the files older than so many days go, in all rooms; under their lines stand their names.
pub async fn free(State(app): State<Arc<App>>, b: Body) -> R {
    there()?;
    let days = body_of(b)?["days"].as_i64().filter(|d| DAYS.contains(d)).ok_or_else(|| bad("days"))?;
    let (a, before) = (app.clone(), chrono::Utc::now().timestamp_millis() - days * DAY_MS);
    let gone = tokio::task::spawn_blocking(move || -> Result<Vec<(String, String, i64)>> {
        let one = hand(&a);
        let gone = a.store.tx(|c| {
            let gone: Vec<(String, String, i64)> = c.prepare(&format!("SELECT file, room, size FROM room_files WHERE {OLD}"))?.query_map([before], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
            c.execute(&format!("UPDATE room_files SET gone = 1 WHERE {OLD}"), params![before])?;
            Ok(gone)
        })?;
        for (file, ..) in &gone { away(&a, file); }
        std::mem::drop(one);
        // (the pages show "the file is deleted" where they stood. Here, and not behind the answer: whoever has pressed may be gone
        // by then)
        for room in gone.iter().map(|g| g.1.as_str()).collect::<std::collections::BTreeSet<_>>() { if let Ok(Some(r)) = a.store.read(|c| crate::rooms::room(c, room)) { a.hub.room_anew(room, r.n); } }
        Ok(gone)
    }).await.map_err(|e| store(e.into()))?.map_err(store)?;
    Ok(Json(json!({ "freed": gone.iter().map(|g| g.2).sum::<i64>(), "files": gone.len() })))
}

// ---- what goes by itself ----

/// The bytes of `files` go: the rows that named them are gone.
pub fn erase(app: &App, files: &[String]) { if files.is_empty() { return } let _one = hand(app); for f in files { away(app, f); } }
/// What no message names goes two days after its last piece: he has thought better of it, or its message was refused for good. What one names never goes by itself. (True: it was looked for; that is done once an hour.)
pub fn tidy(app: &App, now: i64) -> bool {
    let last = host(app).tidied.load(SeqCst);
    if last != 0 && (0..TIDY_MS).contains(&(now - last)) { return false }
    host(app).tidied.store(now, SeqCst);
    // (what a service that is no more had read of a report when it went: reports.rs `read_report`)
    if last == 0 { for e in std::fs::read_dir(app.data.join("notify-files")).into_iter().flatten().flatten() { if e.file_name().to_string_lossy().starts_with("in_") { let _ = std::fs::remove_dir_all(e.path()); } } }
    let _one = hand(app);
    // (what a bot gave back in a turn there is no record of is under no line, and never will be; in one that is over — roomfiles.rs `strays`)
    let _ = app.store.tx(|c| Ok(c.execute("DELETE FROM room_files WHERE n = 0 AND turn NOT IN (SELECT id FROM room_turns)", [])?));
    // (rows that do not read say of no file that it is nobody's)
    let Ok(named) = app.store.read(|c| Ok(c.prepare("SELECT file FROM room_files WHERE gone = 0")?.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<std::collections::HashSet<_>>>()?)) else { return true };
    for e in std::fs::read_dir(dir(app)).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|t| now - t.as_millis() as i64 > KEEP_MS);
        if old && !e.file_name().to_str().is_some_and(|n| named.contains(n)) { let _ = std::fs::remove_file(e.path()); }
    }
    true
}
/// When nothing of a file has come for so long, it does not come.
const STALLED: Duration = Duration::from_millis(if cfg!(test) { 700 } else { 60_000 });
/// Why a file the service fetches itself has not come: it is larger than it may be; there is no room for it, in words; it broke off on its way.
#[derive(Debug, PartialEq)]
pub(crate) enum Broke { Big, Full(String), Off(String) }
/// A file out of a messenger, or out of a workspace (msgfiles.rs), is taken in as it comes, under `id`: no more of it is in memory than the piece that has just come. `size` — how much it is to be (0 — nobody has said), `most` — how much it may be, whatever was said. Its size.
/// (Nobody else brings anything under such a number: the hand is taken for its last step alone. What no message names goes after two days, as everything here does.)
pub(crate) async fn bring(app: &App, id: &str, size: i64, most: i64, mut r: reqwest::Response) -> Result<i64, Broke> {
    use tokio::io::AsyncWriteExt;
    let size = if size > 0 { size } else { r.content_length().map_or(0, |n| n as i64) };
    if size > most { return Err(Broke::Big) }
    fits(app, size).map_err(|No(_, v)| Broke::Full(v["error"].as_str().unwrap_or("").to_string()))?;
    let (to, disk) = (part(app, id), |e: std::io::Error| if no_space(&e.to_string()) { Broke::Full(t!("There is no space left on the server's disk").into()) } else { Broke::Off(e.to_string()) });
    let come = async {
        std::fs::create_dir_all(dir(app)).map_err(disk)?;
        let mut f = tokio::fs::File::create(&to).await.map_err(disk)?;
        let mut n = 0;
        // (an address may hold a key: no word of an error has it)
        while let Some(b) = tokio::time::timeout(STALLED, r.chunk()).await.map_err(|_| Broke::Off(t!("the file is not coming through").into()))?.map_err(|e| Broke::Off(e.without_url().to_string()))? {
            n += b.len() as i64;
            if n > most { return Err(Broke::Big) }
            f.write_all(&b).await.map_err(disk)?;
        }
        if size > 0 && n != size { return Err(Broke::Off(said!("the file broke off").into())) }
        f.sync_all().await.map_err(disk)?;
        Ok(n)
    }.await;
    let n = match come { Ok(n) => n, Err(e) => { let _ = std::fs::remove_file(&to); return Err(e) } };
    let _one = hand(app);
    std::fs::rename(&to, path(app, id)).map_err(disk)?;
    Ok(n)
}
/// Files a bot gives back, which the service has read already, are among the others from now on, under the names that come back. (The caller has the hand.)
pub fn keep(app: &App, files: &[PathBuf]) -> Result<Vec<String>, No> {
    if files.is_empty() { return Ok(vec![]) }
    fits(app, files.iter().filter_map(|f| len(f)).sum())?;
    std::fs::create_dir_all(dir(app)).map_err(|e| store(e.into()))?;
    let mut ids: Vec<String> = Vec::new();
    for f in files {
        let id = uuid::Uuid::new_v4().simple().to_string();
        if let Err(e) = std::fs::rename(f, path(app, &id)) { unkeep(app, &ids); return Err(store(e.into())) }
        ids.push(id);
    }
    Ok(ids)
}
/// … or are not: what names them was not written. (The caller has the hand.)
pub fn unkeep(app: &App, ids: &[String]) { for id in ids { away(app, id); } }
