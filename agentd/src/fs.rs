//! Workspace files and git for the session card renderings (Chat | Shell | Files | Git): directory listing, file read and
//! write (upload from a phone), folder/rename/delete, git status, diff and log. Everything runs as the coder user inside
//! the container — the container itself sets the boundaries; here only ".." is rejected and size limits apply.
use crate::ApiError;
use anyhow::anyhow;
use axum::body::Bytes;
use axum::extract::Query;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

/// Limit for a single file on read and
/// write.
pub const MAX_FILE: usize = 64 * 1024 * 1024;
const MAX_DIFF: usize = 1024 * 1024;

pub fn home() -> PathBuf {
    std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/home/coder"))
}

/// Absolute path, `~/…` or a path relative to home; ".." is rejected — the path must be explicit.
pub fn resolve(p: &str) -> Result<PathBuf, ApiError> {
    let p = p.trim();
    let raw = if p.is_empty() || p == "~" { home() } else if let Some(rest) = p.strip_prefix("~/") { home().join(rest) } else if p.starts_with('/') { PathBuf::from(p) } else { home().join(p) };
    if raw.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(ApiError::BadRequest(said!("a path with “..” is not accepted").into()));
    }
    Ok(raw)
}

fn io_err(p: &Path, e: std::io::Error) -> ApiError {
    match e.kind() {
        std::io::ErrorKind::NotFound => ApiError::NotFound,
        std::io::ErrorKind::PermissionDenied => ApiError::BadRequest(said!("no permission: {}", p.display()).into()),
        _ => ApiError::Internal(anyhow!("{}: {e}", p.display())),
    }
}

/// Flag from the query: `1`, `true`, `yes`, `on` (serde out of the box accepts only
/// `true`/`false`).
fn flag<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let s = String::deserialize(d)?;
    Ok(matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

#[derive(Deserialize)]
pub struct PathQ {
    #[serde(default)]
    pub path: String,
    #[serde(default, deserialize_with = "flag")]
    pub recursive: bool,
    #[serde(default, deserialize_with = "flag")]
    pub download: bool,
    /// `PUT /v1/fs/file`: the file is replaced whole (`write_whole`), not written in place. Asked for by the service, for
    /// a file of its own that agentd reads while it may be rewritten — a bot's settings; nobody else asks
    #[serde(default, deserialize_with = "flag")]
    pub whole: bool,
}

/// `GET /v1/fs/file`, beside `PathQ` from the same query: `tail` — only the last so many bytes of the file (`tail_of`): what a
/// subagent or a command left in the background has written so far, read again and again while it grows. A type of its own:
/// the other routes of files take no tail.
#[derive(Deserialize)]
pub struct TailQ {
    #[serde(default)]
    pub tail: Option<u64>,
}

/// The file's tail is served (`GET /v1/fs/file?tail=`): for a service and an app that ask before they rely on it (main.rs
/// `/health`).
pub const FS_TAIL: u32 = 1;
/// The most a tail is.
pub const TAIL_MAX: u64 = 1024 * 1024;
/// A tail begins at a line: cut forward to the start of the next one when it is within this many bytes of the cut.
const TAIL_LINE_WITHIN: usize = 4096;

/// The last `want` bytes of a file (at most `TAIL_MAX`), as text: the whole file when it is no longer; otherwise from the
/// start of a line when one begins within the first `TAIL_LINE_WITHIN` bytes of the cut, and never from the middle of a
/// UTF-8 character. Only the tail is read, whatever the file's size — an output file grows without a bound.
pub(crate) fn tail_of(p: &Path, want: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let want = want.min(TAIL_MAX);
    let mut f = std::fs::File::open(p)?;
    let len = f.metadata()?.len();
    let from = len.saturating_sub(want);
    // (read from the byte before the cut, when there is a cut: whether a line ends there)
    let start = from.saturating_sub(1);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity((want + 1) as usize);
    Read::by_ref(&mut f).take(want + (from - start)).read_to_end(&mut buf)?;
    if from == 0 { return Ok(buf) }
    if buf.is_empty() { return Ok(buf) }
    // the byte before the cut ends a line already: the tail begins at one
    let at_line = buf.remove(0) == b'\n';
    let skip = if at_line { 0 } else {
        match buf.iter().take(TAIL_LINE_WITHIN).position(|b| *b == b'\n') {
            Some(nl) => nl + 1,
            // no line begins near the cut: at least not inside a character (continuation bytes are 10xxxxxx, a character
            // has at most three of them)
            None => buf.iter().take(3).take_while(|b| (**b & 0xC0) == 0x80).count(),
        }
    };
    buf.drain(..skip);
    Ok(buf)
}

#[derive(Deserialize)]
pub struct FindQ {
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub q: String,
    #[serde(default = "find_limit")]
    pub limit: usize,
}
fn find_limit() -> usize { 20 }

/// File suggestions for "@" in the composer (for Codex; Claude has the CLI's own `file_suggestions`): directory walk 5 levels
/// deep, without `.git`, `node_modules`, `target` and other heavy directories; rank — name prefix > path substring > subsequence.
pub async fn find(Query(q): Query<FindQ>) -> Result<Json<Value>, ApiError> {
    let root = resolve(&q.cwd)?;
    let needle = q.q.trim().to_lowercase();
    let mut out: Vec<(u8, usize, String, bool)> = Vec::new();
    let mut stack = vec![(root.clone(), 0usize)];
    let mut seen = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 20000 { break }
            let name = e.file_name().to_string_lossy().into_owned();
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let rel = e.path().strip_prefix(&root).map(|p| p.to_string_lossy().into_owned()).unwrap_or(name.clone());
            if is_dir {
                if depth < 5 && !matches!(name.as_str(), ".git" | "node_modules" | "target" | ".cache" | ".npm" | ".npm-global" | "dist" | "build" | ".venv" | "venv" | "__pycache__" | ".next" | ".claude" | ".codex") { stack.push((e.path(), depth + 1)); }
            }
            let lower = rel.to_lowercase();
            let rank = if needle.is_empty() { 3 } else if name.to_lowercase().starts_with(&needle) { 0 } else if lower.contains(&needle) { 1 } else if subseq(&lower, &needle) { 2 } else { continue };
            out.push((rank, rel.len(), rel, is_dir));
        }
    }
    out.sort();
    let items: Vec<Value> = out.into_iter().take(q.limit.clamp(1, 200)).map(|(_, _, rel, d)| json!({ "path": if d { format!("{rel}/") } else { rel } })).collect();
    Ok(Json(json!({ "suggestions": items, "cwd": root.to_string_lossy() })))
}

fn subseq(hay: &str, needle: &str) -> bool {
    let mut it = hay.chars();
    needle.chars().all(|c| it.any(|h| h == c))
}

#[derive(Serialize)]
pub struct Entry {
    pub name: String,
    pub kind: &'static str,
    pub link: bool,
    pub size: u64,
    pub mtime: u64,
    pub mode: u32,
}

pub async fn list(Query(q): Query<PathQ>) -> Result<Json<Value>, ApiError> {
    let dir = resolve(&q.path)?;
    let mut rd = tokio::fs::read_dir(&dir).await.map_err(|e| io_err(&dir, e))?;
    let mut entries = Vec::new();
    while let Some(e) = rd.next_entry().await.map_err(|er| io_err(&dir, er))? {
        let name = e.file_name().to_string_lossy().to_string();
        let link = e.file_type().await.map(|f| f.is_symlink()).unwrap_or(false);
        // target metadata (through the symlink); a broken link is a plain zero-size
        // file
        let md = tokio::fs::metadata(e.path()).await.ok();
        let kind = if md.as_ref().map(|m| m.is_dir()).unwrap_or(false) { "dir" } else { "file" };
        let (size, mtime, mode) = md.map(|m| (m.len(), m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0), m.permissions().mode() & 0o7777)).unwrap_or((0, 0, 0));
        entries.push(Entry { name, kind, link, size: if kind == "dir" { 0 } else { size }, mtime, mode });
    }
    entries.sort_by(|a, b| (a.kind != "dir").cmp(&(b.kind != "dir")).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(Json(json!({ "path": dir.to_string_lossy(), "home": home().to_string_lossy(), "entries": entries })))
}

/// Content type by extension, otherwise by the first bytes (text without NUL —
/// text/plain).
pub fn content_type(p: &Path, data: &[u8]) -> &'static str {
    let ext = p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "webp" => "image/webp", "svg" => "image/svg+xml", "bmp" => "image/bmp", "avif" => "image/avif",
        "pdf" => "application/pdf", "json" => "application/json; charset=utf-8", "html" | "htm" => "text/html; charset=utf-8", "css" => "text/css; charset=utf-8",
        "md" | "txt" | "rs" | "py" | "js" | "ts" | "mjs" | "cjs" | "svelte" | "toml" | "yaml" | "yml" | "sh" | "bash" | "env" | "ini" | "cfg" | "conf" | "log" | "csv" | "tsv" | "xml" | "sql" | "go" | "java" | "kt" | "c" | "h" | "cpp" | "hpp" | "rb" | "php" | "lock" | "gitignore" | "dockerfile" | "makefile" => "text/plain; charset=utf-8",
        _ => if data.iter().take(8192).any(|&b| b == 0) { "application/octet-stream" } else { "text/plain; charset=utf-8" },
    }
}

pub async fn read(Query(q): Query<PathQ>, Query(t): Query<TailQ>) -> Result<Response, ApiError> {
    let p = resolve(&q.path)?;
    let md = tokio::fs::metadata(&p).await.map_err(|e| io_err(&p, e))?;
    if md.is_dir() { return Err(ApiError::BadRequest(said!("this is a directory").into())); }
    // the tail of a file: text, whatever the file's size — off the async threads, as every read of the disk
    if let Some(want) = t.tail {
        let path = p.clone();
        let data = tokio::task::spawn_blocking(move || tail_of(&path, want)).await.map_err(|e| ApiError::Internal(anyhow!("{e}")))?.map_err(|e| io_err(&p, e))?;
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file").replace('"', "");
        return Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, format!("inline; filename=\"{name}\"")), (header::CACHE_CONTROL, "no-store".into())], Bytes::from(data)).into_response());
    }
    if md.len() as usize > MAX_FILE { return Err(ApiError::BadRequest(said!("the file is larger than 64 MB").into())); }
    let data = tokio::fs::read(&p).await.map_err(|e| io_err(&p, e))?;
    let ct = content_type(&p, &data);
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file").replace('"', "");
    let disp = format!("{}; filename=\"{name}\"", if q.download { "attachment" } else { "inline" });
    Ok(([(header::CONTENT_TYPE, ct.to_string()), (header::CONTENT_DISPOSITION, disp), (header::CACHE_CONTROL, "no-store".into())], Bytes::from(data)).into_response())
}

/// A file of the workspace is written in place, as it always was: it stays the file it is. What holds the file itself and
/// not its name — a descriptor kept open (`tail -f`, a daemon), a watch on the file (`inotifywait`, an editor), a bind
/// mount of the one file into a container (`./nginx.conf:/etc/nginx/nginx.conf`) — goes on seeing what is written: the
/// owner's editor and uploads write here. With `whole=1` the file is replaced whole instead (`write_whole`): a reader
/// never gets a part of it, and the name leads to another file afterwards — what the service asks for its own files.
pub async fn write(Query(q): Query<PathQ>, body: Bytes) -> Result<Json<Value>, ApiError> {
    let p = resolve(&q.path)?;
    if p.is_dir() { return Err(ApiError::BadRequest(said!("this is a directory").into())); }
    if body.len() > MAX_FILE { return Err(ApiError::BadRequest(said!("the file is larger than 64 MB").into())); }
    if q.whole {
        // off the async threads: the file is written and renamed in one go
        let (path, data) = (p.clone(), body.clone());
        tokio::task::spawn_blocking(move || write_whole(&path, &data)).await.map_err(|e| ApiError::Internal(anyhow!("{}: {e}", p.display())))?.map_err(|e| io_err(&p, e))?;
    } else {
        tokio::fs::write(&p, &body).await.map_err(|e| io_err(&p, e))?;
    }
    // a bot's settings written anew are news for the gate of the bot's conversations (bots.rs)
    crate::bots::file_written(&p);
    Ok(Json(json!({ "path": p.to_string_lossy(), "size": body.len() })))
}

/// A file written whole, so that whoever reads it at that moment gets the old content or the new one — never an empty or
/// a half-written file. agentd reads the settings the service writes at every call of a bot's tool (bots.rs `load`), and
/// a file cut to nothing for the length of a write was a bot without its settings for one call — so the service asks for
/// this (`whole=1`). The content goes into a new file next to the old one, which is then renamed over it
/// (`replace_whole`). Where that would change more of what the write does than which file the name leads to — see
/// there — and where it cannot be done (a directory this user may not write to, no room for a second copy), the file is
/// written in place.
pub(crate) fn write_whole(p: &Path, data: &[u8]) -> std::io::Result<()> {
    match replace_whole(p, data) { Ok(true) => Ok(()), _ => std::fs::write(p, data) }
}

/// `write_whole` by a rename: true — the file is replaced. False — this file is written in place, because a rename would
/// not do what a write does:
/// - a link to nowhere: the write creates the file it points to;
/// - what is not a plain file (a device, a FIFO, a socket): it is written to, not replaced by a file;
/// - a file with a second name (a hard link): the other name goes on seeing its content;
/// - a file with extended attributes (an ACL, a capability, a label): they would stay with the old one;
/// - a file this user may not write to: the write is refused — a rename would get around its permissions. (Asked of the
///   kernel without opening the file: an open for writing that writes nothing is still an event, `IN_CLOSE_WRITE`, for
///   whoever watches the file — a reload of what has not changed yet.)
/// A link is followed, as a write follows it: the link stays, the file it leads to is replaced. The new file has the old
/// one's permissions and owner before a byte of the content is in it (a file with keys in it — an owner's server gets its
/// `env.sh` by this route — is never readable by more than it was), and when the owner cannot be kept — the file is
/// another user's — it is written in place. A new file gets the permissions a write would give it. An error — the
/// attempt failed on the way and left nothing behind: the caller writes in place.
fn replace_whole(p: &Path, data: &[u8]) -> std::io::Result<bool> {
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let target = match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => match std::fs::canonicalize(p) { Ok(t) => t, Err(_) => return Ok(false) },
        _ => p.to_path_buf(),
    };
    let old = match std::fs::metadata(&target) { Ok(m) => Some(m), Err(e) if e.kind() == std::io::ErrorKind::NotFound => None, Err(_) => return Ok(false) };
    if let Some(m) = &old {
        if !m.file_type().is_file() || m.nlink() != 1 || has_xattrs(&target) || !may_write(&target) { return Ok(false) }
    }
    let Some(dir) = target.parent() else { return Ok(false) };
    // its name is the adapter's own and never one a file of the directory has: opened only as a new file, so a link put
    // there is not followed
    let tmp = dir.join(format!(".agentd-write-{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(if old.is_some() { 0o600 } else { 0o666 }).open(&tmp)?;
    let done = (|| {
        if let Some(m) = &old {
            let mine = f.metadata()?;
            if (m.uid(), m.gid()) != (mine.uid(), mine.gid()) { std::os::unix::fs::fchown(&f, Some(m.uid()), Some(m.gid()))?; }
            f.set_permissions(std::fs::Permissions::from_mode(m.mode() & 0o777))?;
        }
        f.write_all(data)?;
        f.flush()?;
        std::fs::rename(&tmp, &target)
    })();
    drop(f);
    if done.is_err() { let _ = std::fs::remove_file(&tmp); }
    done.map(|_| true)
}

/// Whether this user may write to a file, as an open for writing would be judged (by the effective ids) — asked without
/// opening it.
fn may_write(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return false };
    // SAFETY: faccessat reads the C string it is given and nothing else; `c` is a valid one.
    unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::W_OK, libc::AT_EACCESS) == 0 }
}

/// Whether a file has extended attributes — an ACL, a capability, a security label. A file system that keeps none says
/// so with an error: no attributes.
fn has_xattrs(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return true };
    // SAFETY: listxattr with a null buffer of size 0 only reports the size of the list; `c` is a valid C string.
    unsafe { libc::listxattr(c.as_ptr(), std::ptr::null_mut(), 0) > 0 }
}

#[derive(Deserialize)]
pub struct MkdirBody { pub path: String }

pub async fn mkdir(Json(b): Json<MkdirBody>) -> Result<Json<Value>, ApiError> {
    let p = resolve(&b.path)?;
    tokio::fs::create_dir_all(&p).await.map_err(|e| io_err(&p, e))?;
    Ok(Json(json!({ "path": p.to_string_lossy() })))
}

#[derive(Deserialize)]
pub struct RenameBody { pub from: String, pub to: String }

pub async fn rename(Json(b): Json<RenameBody>) -> Result<Json<Value>, ApiError> {
    let (from, to) = (resolve(&b.from)?, resolve(&b.to)?);
    if to.exists() { return Err(ApiError::BadRequest(said!("{} already exists", to.display()).into())); }
    tokio::fs::rename(&from, &to).await.map_err(|e| io_err(&from, e))?;
    Ok(Json(json!({ "path": to.to_string_lossy() })))
}

pub async fn remove(Query(q): Query<PathQ>) -> Result<StatusCode, ApiError> {
    let p = resolve(&q.path)?;
    if p == home() || p == Path::new("/") { return Err(ApiError::BadRequest(said!("this directory is not to be deleted").into())); }
    let md = tokio::fs::symlink_metadata(&p).await.map_err(|e| io_err(&p, e))?;
    if md.is_dir() {
        if q.recursive { tokio::fs::remove_dir_all(&p).await.map_err(|e| io_err(&p, e))?; }
        else { tokio::fs::remove_dir(&p).await.map_err(|e| if e.kind() == std::io::ErrorKind::DirectoryNotEmpty || e.raw_os_error() == Some(39) { ApiError::BadRequest(said!("the directory is not empty — delete it with recursive=1").into()) } else { io_err(&p, e) })?; }
    } else {
        tokio::fs::remove_file(&p).await.map_err(|e| io_err(&p, e))?;
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---- git ----

#[derive(Deserialize)]
pub struct GitQ {
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default, deserialize_with = "flag")]
    pub staged: bool,
    #[serde(default, deserialize_with = "flag")]
    pub untracked: bool,
    #[serde(default = "default_n")]
    pub n: usize,
}
fn default_n() -> usize { 30 }

async fn git(cwd: &Path, args: &[&str]) -> Result<(bool, String, String), ApiError> {
    let out = tokio::process::Command::new("git").arg("-C").arg(cwd).args(args).output().await.map_err(|e| ApiError::Internal(anyhow!("git: {e}")))?;
    Ok((out.status.success(), String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string()))
}

#[derive(Serialize, Debug, PartialEq)]
pub struct GitEntry { pub path: String, pub x: String, pub y: String, pub staged: bool, pub unstaged: bool, pub kind: &'static str }

/// Parse `git status --porcelain=v2 --branch`.
pub fn parse_status(out: &str) -> Value {
    let (mut head, mut upstream, mut ahead, mut behind) = (String::new(), None::<String>, 0i64, 0i64);
    let mut entries = Vec::new();
    for line in out.lines() {
        if let Some(rest) = line.strip_prefix("# ") {
            if let Some(v) = rest.strip_prefix("branch.head ") { head = v.to_string(); }
            else if let Some(v) = rest.strip_prefix("branch.upstream ") { upstream = Some(v.to_string()); }
            else if let Some(v) = rest.strip_prefix("branch.ab ") { let mut it = v.split(' '); ahead = it.next().and_then(|a| a.trim_start_matches('+').parse().ok()).unwrap_or(0); behind = it.next().and_then(|b| b.trim_start_matches('-').parse().ok()).unwrap_or(0); }
            continue;
        }
        let f: Vec<&str> = line.splitn(if line.starts_with('2') { 10 } else if line.starts_with('u') { 11 } else { 9 }, ' ').collect();
        let (x, y) = f.get(1).map(|xy| { let mut c = xy.chars(); (c.next().unwrap_or('.').to_string(), c.next().unwrap_or('.').to_string()) }).unwrap_or((".".into(), ".".into()));
        let mk = |path: &str, kind: &'static str, x: String, y: String| GitEntry { path: path.to_string(), staged: x != "." && kind != "untracked", unstaged: y != "." || kind == "untracked", x, y, kind };
        match line.chars().next() {
            Some('1') if f.len() >= 9 => entries.push(mk(f[8], "changed", x, y)),
            Some('2') if f.len() >= 10 => entries.push(mk(f[9].split('\t').next().unwrap_or(f[9]), "renamed", x, y)),
            Some('u') if f.len() >= 11 => entries.push(mk(f[10], "unmerged", x, y)),
            Some('?') => entries.push(mk(line[2..].trim(), "untracked", ".".into(), "?".into())),
            Some('!') => entries.push(mk(line[2..].trim(), "ignored", ".".into(), "!".into())),
            _ => {}
        }
    }
    json!({ "repo": true, "head": head, "upstream": upstream, "ahead": ahead, "behind": behind, "entries": entries })
}

pub async fn git_status(Query(q): Query<GitQ>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&q.cwd)?;
    if !cwd.is_dir() { return Err(ApiError::NotFound); }
    let (ok, out, err) = git(&cwd, &["status", "--porcelain=v2", "--branch"]).await?;
    if !ok { return Ok(Json(json!({ "repo": false, "cwd": cwd.to_string_lossy(), "reason": err.lines().next().unwrap_or("") }))); }
    let mut v = parse_status(&out);
    v["cwd"] = json!(cwd.to_string_lossy());
    Ok(Json(v))
}

pub async fn git_diff(Query(q): Query<GitQ>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&q.cwd)?;
    let mut args: Vec<&str> = vec!["diff", "--no-color"];
    if q.untracked {
        let Some(p) = q.path.as_deref() else { return Err(ApiError::BadRequest(said!("path is needed").into())) };
        args.extend(["--no-index", "--", "/dev/null", p]);
    } else {
        if q.staged { args.push("--cached"); }
        if let Some(p) = q.path.as_deref() { args.push("--"); args.push(p); }
    }
    let (_, out, _) = git(&cwd, &args).await?;
    let truncated = out.len() > MAX_DIFF;
    let text = if truncated { out.chars().take(MAX_DIFF).collect() } else { out };
    Ok(Json(json!({ "diff": text, "truncated": truncated })))
}

pub async fn git_log(Query(q): Query<GitQ>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&q.cwd)?;
    let n = q.n.clamp(1, 200).to_string();
    let (ok, out, _) = git(&cwd, &["log", "--format=%H%x1f%h%x1f%an%x1f%at%x1f%s", "-n", &n]).await?;
    if !ok { return Ok(Json(json!({ "entries": [] }))); }
    let entries: Vec<Value> = out.lines().filter_map(|l| {
        let f: Vec<&str> = l.split('\u{1f}').collect();
        (f.len() >= 5).then(|| json!({ "hash": f[0], "short": f[1], "author": f[2], "ts": f[3].parse::<u64>().unwrap_or(0), "subject": f[4] }))
    }).collect();
    Ok(Json(json!({ "entries": entries })))
}

// ---- git: index, commit, branches, remote, worktrees ----
#[derive(Deserialize, Default)]
pub struct GitBody {
    #[serde(default)] pub cwd: String,
    #[serde(default)] pub paths: Vec<String>,
    #[serde(default)] pub all: bool,
    #[serde(default)] pub message: Option<String>,
    #[serde(default)] pub branch: Option<String>,
    #[serde(default)] pub base: Option<String>,
    #[serde(default)] pub create: bool,
    #[serde(default)] pub name: Option<String>,
    #[serde(default)] pub url: Option<String>,
    #[serde(default)] pub remote: Option<String>,
    #[serde(default)] pub force: bool,
    #[serde(default)] pub delete_branch: bool,
    #[serde(default)] pub squash: Option<bool>,
    #[serde(default)] pub rebase: bool,
    #[serde(default)] pub bare: bool,
}

/// git with an exit code check: stdout on success, otherwise 400 with the last stderr
/// lines.
async fn git_ok(cwd: &Path, args: &[&str]) -> Result<String, ApiError> {
    let (ok, out, err) = git(cwd, args).await?;
    if ok { Ok(out) } else {
        let tail: Vec<&str> = err.trim().lines().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect();
        Err(ApiError::BadRequest(format!("git {}: {}", args.first().copied().unwrap_or(""), tail.join(" · ").chars().take(400).collect::<String>()).into()))
    }
}

/// Commit; without user.name/email in the workspace — on behalf
/// of AgentVerse.
async fn git_commit_in(dir: &Path, msg: &str) -> Result<Value, ApiError> {
    let (ok, _, err) = git(dir, &["commit", "-q", "-m", msg]).await?;
    if !ok {
        if err.contains("Please tell me who you are") || err.contains("Author identity unknown") || err.contains("empty ident") {
            git_ok(dir, &["-c", "user.name=AgentVerse", "-c", "user.email=agent@cloudos.local", "commit", "-q", "-m", msg]).await?;
        } else {
            return Err(ApiError::BadRequest(format!("git commit: {}", err.trim().lines().last().unwrap_or("").chars().take(300).collect::<String>()).into()));
        }
    }
    let (_, out, _) = git(dir, &["log", "-1", "--format=%H%x1f%h%x1f%s"]).await?;
    let f: Vec<&str> = out.trim().split('\u{1f}').collect();
    Ok(json!({ "hash": f.first().copied().unwrap_or(""), "short": f.get(1).copied().unwrap_or(""), "subject": f.get(2).copied().unwrap_or("") }))
}

pub async fn git_init(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    tokio::fs::create_dir_all(&cwd).await.map_err(|e| io_err(&cwd, e))?;
    let mut args = vec!["init", "-q", "-b", "main"];
    if b.bare { args.push("--bare"); }
    git_ok(&cwd, &args).await?;
    Ok(Json(json!({ "cwd": cwd.to_string_lossy(), "bare": b.bare })))
}

pub async fn git_remote(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    let name = b.name.as_deref().unwrap_or("origin");
    let url = b.url.as_deref().map(str::trim).filter(|u| !u.is_empty()).ok_or_else(|| ApiError::BadRequest(said!("url is needed").into()))?;
    if git(&cwd, &["remote", "get-url", name]).await?.0 { git_ok(&cwd, &["remote", "set-url", name, url]).await?; } else { git_ok(&cwd, &["remote", "add", name, url]).await?; }
    Ok(Json(json!({ "name": name, "url": url })))
}

pub async fn git_stage(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    if b.all || b.paths.is_empty() { git_ok(&cwd, &["add", "-A"]).await?; }
    else { let mut a = vec!["add", "-A", "--"]; a.extend(b.paths.iter().map(String::as_str)); git_ok(&cwd, &a).await?; }
    Ok(Json(json!({ "ok": true })))
}

pub async fn git_unstage(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    // no HEAD before the first commit: from the index — rm
    // --cached
    let has_head = git(&cwd, &["rev-parse", "--verify", "-q", "HEAD"]).await?.0;
    let mut a: Vec<&str> = if has_head { vec!["restore", "--staged", "--"] } else { vec!["rm", "--cached", "-r", "-q", "--"] };
    if b.all || b.paths.is_empty() { a.push("."); } else { a.extend(b.paths.iter().map(String::as_str)); }
    git_ok(&cwd, &a).await?;
    Ok(Json(json!({ "ok": true })))
}

/// Revert file changes: tracked ones back to HEAD (index and working tree), new ones removed from the index and
/// deleted.
pub async fn git_discard(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    if b.paths.is_empty() { return Err(ApiError::BadRequest(said!("paths are needed").into())); }
    for p in &b.paths {
        if git(&cwd, &["cat-file", "-e", &format!("HEAD:{p}")]).await?.0 { git_ok(&cwd, &["restore", "--staged", "--worktree", "--", p]).await?; }
        else { let _ = git(&cwd, &["rm", "--cached", "-r", "-q", "--", p]).await; git_ok(&cwd, &["clean", "-fdq", "--", p]).await?; }
    }
    Ok(Json(json!({ "ok": true, "paths": b.paths })))
}

pub async fn git_commit(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    let msg = b.message.as_deref().map(str::trim).filter(|m| !m.is_empty()).ok_or_else(|| ApiError::BadRequest(said!("the commit message is empty").into()))?;
    if b.all { git_ok(&cwd, &["add", "-A"]).await?; }
    let (_, staged, _) = git(&cwd, &["diff", "--cached", "--name-only"]).await?;
    if staged.trim().is_empty() { return Err(ApiError::BadRequest(said!("the index is empty — there is nothing to commit").into())); }
    Ok(Json(git_commit_in(&cwd, msg).await?))
}

pub async fn git_branches(Query(q): Query<GitQ>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&q.cwd)?;
    let fmt = "--format=%(refname:short)\u{1f}%(upstream:short)\u{1f}%(HEAD)\u{1f}%(objectname:short)\u{1f}%(committerdate:unix)\u{1f}%(subject)";
    let out = git_ok(&cwd, &["branch", "--list", fmt]).await?;
    let mut head = String::new();
    let branches: Vec<Value> = out.lines().filter_map(|l| {
        let f: Vec<&str> = l.split('\u{1f}').collect();
        if f.len() < 6 { return None; }
        let current = f[2] == "*";
        if current { head = f[0].to_string(); }
        Some(json!({ "name": f[0], "upstream": (!f[1].is_empty()).then(|| f[1]), "current": current, "short": f[3], "ts": f[4].parse::<u64>().unwrap_or(0), "subject": f[5] }))
    }).collect();
    let (_, remotes, _) = git(&cwd, &["remote"]).await?;
    Ok(Json(json!({ "head": head, "branches": branches, "remotes": remotes.lines().map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>() })))
}

pub async fn git_checkout(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    let br = b.branch.as_deref().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| ApiError::BadRequest(said!("a branch is needed").into()))?;
    if b.create { let mut a = vec!["checkout", "-q", "-b", br]; if let Some(base) = b.base.as_deref().filter(|s| !s.trim().is_empty()) { a.push(base); } git_ok(&cwd, &a).await?; }
    else { git_ok(&cwd, &["checkout", "-q", br]).await?; }
    Ok(Json(json!({ "branch": br })))
}

pub async fn git_fetch(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    let (ok, out, err) = git(&cwd, &["fetch", "--prune", "--all"]).await?;
    if !ok { return Err(ApiError::BadRequest(format!("git fetch: {}", err.trim().lines().last().unwrap_or("")).into())); }
    Ok(Json(json!({ "ok": true, "out": format!("{out}{err}").trim() })))
}

pub async fn git_pull(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    let a: [&str; 2] = if b.rebase { ["pull", "--rebase"] } else { ["pull", "--ff-only"] };
    let (ok, out, err) = git(&cwd, &a).await?;
    if !ok { return Err(ApiError::BadRequest(format!("git pull: {}", err.trim().lines().last().unwrap_or("")).into())); }
    Ok(Json(json!({ "ok": true, "out": format!("{out}{err}").trim() })))
}

pub async fn git_push(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    let has_upstream = git(&cwd, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).await?.0;
    let remote = b.remote.clone().filter(|r| !r.trim().is_empty()).unwrap_or_else(|| "origin".into());
    let (ok, out, err) = if has_upstream { git(&cwd, &["push", "--porcelain"]).await? } else { git(&cwd, &["push", "--porcelain", "-u", &remote, "HEAD"]).await? };
    if !ok { return Err(ApiError::BadRequest(format!("git push: {}", err.trim().lines().last().unwrap_or("").chars().take(300).collect::<String>()).into())); }
    Ok(Json(json!({ "ok": true, "set_upstream": !has_upstream, "out": format!("{out}{err}").trim() })))
}

/// Parse `git worktree list --porcelain`: path, name, head, branch, bare/detached/locked.
pub fn parse_worktrees(out: &str) -> Vec<Value> {
    let mut list = Vec::new(); let mut cur: Option<Value> = None;
    for line in out.lines().chain(std::iter::once("")) {
        if line.is_empty() { if let Some(c) = cur.take() { list.push(c); } continue; }
        if let Some(p) = line.strip_prefix("worktree ") {
            let name = Path::new(p).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            cur = Some(json!({ "path": p, "name": name, "head": null, "branch": null, "bare": false, "detached": false, "locked": false }));
        } else if let Some(c) = cur.as_mut() {
            if let Some(h) = line.strip_prefix("HEAD ") { c["head"] = json!(h.chars().take(7).collect::<String>()); }
            else if let Some(br) = line.strip_prefix("branch ") { c["branch"] = json!(br.strip_prefix("refs/heads/").unwrap_or(br)); }
            else if line == "bare" { c["bare"] = json!(true); }
            else if line == "detached" { c["detached"] = json!(true); }
            else if line.starts_with("locked") { c["locked"] = json!(true); }
        }
    }
    for (i, w) in list.iter_mut().enumerate() { w["main"] = json!(i == 0); }
    list
}

async fn worktree_list(cwd: &Path) -> Result<Vec<Value>, ApiError> { Ok(parse_worktrees(&git_ok(cwd, &["worktree", "list", "--porcelain"]).await?)) }

fn find_worktree<'a>(list: &'a [Value], name: &str) -> Option<&'a Value> {
    list.iter().find(|w| w.get("name").and_then(|n| n.as_str()) == Some(name) || w.get("path").and_then(|p| p.as_str()) == Some(name))
}

pub async fn git_worktrees(Query(q): Query<GitQ>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&q.cwd)?;
    let mut list = worktree_list(&cwd).await?;
    // current one is the longest path containing cwd; changes are counted per directory
    let cur = list.iter().enumerate().filter(|(_, w)| w["path"].as_str().map(|p| cwd.starts_with(p)).unwrap_or(false)).max_by_key(|(_, w)| w["path"].as_str().map(str::len).unwrap_or(0)).map(|(i, _)| i);
    for (i, w) in list.iter_mut().enumerate() {
        w["current"] = json!(Some(i) == cur);
        let p = PathBuf::from(w["path"].as_str().unwrap_or(""));
        let n = if w["bare"].as_bool() == Some(true) || !p.is_dir() { 0 } else { git(&p, &["status", "--porcelain"]).await.map(|(_, o, _)| o.lines().count()).unwrap_or(0) };
        w["changes"] = json!(n);
    }
    Ok(Json(json!({ "cwd": cwd.to_string_lossy(), "worktrees": list })))
}

pub async fn git_worktree_add(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    let name = b.name.as_deref().map(str::trim).filter(|n| !n.is_empty() && n.len() <= 64 && !n.starts_with('.') && n.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c)))
        .ok_or_else(|| ApiError::BadRequest(said!("the name of a worktree: letters, digits, “-”, “_”, “.”").into()))?;
    let list = worktree_list(&cwd).await?;
    let main = list.first().and_then(|w| w["path"].as_str()).map(PathBuf::from).ok_or_else(|| ApiError::BadRequest(said!("there is no main worktree").into()))?;
    let path = worktrees_dir(&main).await?.join(name);
    if path.exists() { return Err(ApiError::BadRequest(said!("the directory already exists: {}", path.display()).into())); }
    let branch = b.branch.clone().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| name.to_string());
    let exists = git(&cwd, &["rev-parse", "--verify", "-q", &format!("refs/heads/{branch}")]).await?.0;
    let ps = path.to_string_lossy().into_owned();
    if exists { git_ok(&cwd, &["worktree", "add", &ps, &branch]).await?; }
    else { let mut a = vec!["worktree", "add", "-b", &branch, &ps]; if let Some(base) = b.base.as_deref().filter(|s| !s.trim().is_empty()) { a.push(base); } git_ok(&cwd, &a).await?; }
    Ok(Json(json!({ "path": ps, "name": name, "branch": branch })))
}

/// Where the worktrees of a repository go: `<main>/.worktrees`, created when missing, and in the repository's local exclude
/// (no edits inside the repository itself). The panel's way, and a bot's copies go the same way (botcopies.rs), so the
/// panel shows them as its own. git is asked in the main worktree itself: what it answers there is relative to it.
pub(crate) async fn worktrees_dir(main: &Path) -> Result<PathBuf, ApiError> {
    let dir = worktrees_of(main);
    tokio::fs::create_dir_all(&dir).await.map_err(|e| io_err(&dir, e))?;
    if let Ok(common) = git_ok(main, &["rev-parse", "--git-common-dir"]).await {
        let common = common.trim(); let common = if Path::new(common).is_absolute() { PathBuf::from(common) } else { main.join(common) };
        let ex = common.join("info").join("exclude");
        let cur = tokio::fs::read_to_string(&ex).await.unwrap_or_default();
        if let Some(text) = exclude_with_worktrees(&cur) {
            let _ = tokio::fs::create_dir_all(common.join("info")).await;
            let _ = tokio::fs::write(&ex, text).await;
        }
    }
    Ok(dir)
}

/// The directory the worktrees of a repository go to: `.worktrees` of its main worktree.
pub(crate) fn worktrees_of(main: &Path) -> PathBuf { main.join(".worktrees") }

/// The repository's local exclude `cur` with `.worktrees/` in it: the text to write — None, the line is there already.
pub(crate) fn exclude_with_worktrees(cur: &str) -> Option<String> {
    if cur.lines().any(|l| matches!(l.trim(), ".worktrees/" | ".worktrees" | "/.worktrees/" | "/.worktrees")) { return None }
    Some(format!("{cur}{}.worktrees/\n", if cur.is_empty() || cur.ends_with('\n') { "" } else { "\n" }))
}

pub async fn git_worktree_remove(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    let name = b.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| ApiError::BadRequest(said!("the name of a worktree is needed").into()))?;
    let list = worktree_list(&cwd).await?;
    let w = find_worktree(&list, name).ok_or(ApiError::NotFound)?;
    if w["main"].as_bool() == Some(true) { return Err(ApiError::BadRequest(said!("the main worktree cannot be deleted").into())); }
    let path = w["path"].as_str().unwrap_or("").to_string(); let branch = w["branch"].as_str().map(str::to_string);
    let mut a = vec!["worktree", "remove"]; if b.force { a.push("--force"); } a.push(&path);
    git_ok(&cwd, &a).await?;
    if b.delete_branch { if let Some(br) = &branch { let _ = git(&cwd, &["branch", "-D", br]).await; } }
    Ok(Json(json!({ "removed": path, "branch": branch, "branch_deleted": b.delete_branch })))
}

/// Merge a worktree branch into the main worktree (squash by default); the main one must be clean, a conflict means rollback
/// and an error.
pub async fn git_worktree_merge(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    let name = b.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| ApiError::BadRequest(said!("the name of a worktree is needed").into()))?;
    let list = worktree_list(&cwd).await?;
    let w = find_worktree(&list, name).ok_or(ApiError::NotFound)?;
    if w["main"].as_bool() == Some(true) { return Err(ApiError::BadRequest(said!("this is the main worktree").into())); }
    let path = PathBuf::from(w["path"].as_str().unwrap_or(""));
    let br = w["branch"].as_str().map(str::to_string).ok_or_else(|| ApiError::BadRequest(said!("the worktree has no branch (detached HEAD)").into()))?;
    let main = PathBuf::from(list[0]["path"].as_str().unwrap_or(""));
    let (_, st, _) = git(&main, &["status", "--porcelain"]).await?;
    if !st.trim().is_empty() { return Err(ApiError::BadRequest(said!("the main worktree has uncommitted changes — commit them or roll them back first").into())); }
    let (_, wst, _) = git(&path, &["status", "--porcelain"]).await?;
    if !wst.trim().is_empty() && !b.force { return Err(ApiError::BadRequest(said!("the worktree has uncommitted changes — they will not get into the merge; commit them or confirm the merge without them").into())); }
    let squash = b.squash.unwrap_or(true);
    let msg = b.message.clone().map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).unwrap_or_else(|| format!("Merge worktree {name} ({br})"));
    let commit = if squash {
        if let Err(e) = git_ok(&main, &["merge", "--squash", "-q", &br]).await { let _ = git(&main, &["merge", "--abort"]).await; let _ = git(&main, &["reset", "-q", "--hard"]).await; return Err(e); }
        let (_, staged, _) = git(&main, &["diff", "--cached", "--name-only"]).await?;
        if staged.trim().is_empty() { return Err(ApiError::BadRequest(said!("nothing to merge: the branch is already in the main one").into())); }
        git_commit_in(&main, &msg).await?
    } else {
        if let Err(e) = git_ok(&main, &["merge", "--no-ff", "-q", "-m", &msg, &br]).await { let _ = git(&main, &["merge", "--abort"]).await; return Err(e); }
        let (_, out, _) = git(&main, &["log", "-1", "--format=%H%x1f%h%x1f%s"]).await?;
        let f: Vec<&str> = out.trim().split('\u{1f}').collect();
        json!({ "hash": f.first().copied().unwrap_or(""), "short": f.get(1).copied().unwrap_or(""), "subject": f.get(2).copied().unwrap_or("") })
    };
    let mut removed = false;
    if b.delete_branch {
        let ps = path.to_string_lossy().into_owned();
        git_ok(&main, &["worktree", "remove", "--force", &ps]).await?;
        let _ = git(&main, &["branch", "-D", &br]).await;
        removed = true;
    }
    Ok(Json(json!({ "commit": commit, "branch": br, "squash": squash, "removed": removed })))
}

/// Commit message from the index diff (or the working tree if the index is empty): headless Claude (haiku through the gate) without
/// session persistence and without anything it could use (llm.rs `ask`).
pub async fn git_suggest(Json(b): Json<GitBody>) -> Result<Json<Value>, ApiError> {
    let cwd = resolve(&b.cwd)?;
    let (_, mut diff, _) = git(&cwd, &["diff", "--cached", "--no-color", "--stat=100", "--patch"]).await?;
    let mut scope = "staged";
    if diff.trim().is_empty() {
        let (_, d2, _) = git(&cwd, &["diff", "--no-color", "--stat=100", "--patch"]).await?;
        let (_, un, _) = git(&cwd, &["ls-files", "--others", "--exclude-standard"]).await?;
        diff = if un.trim().is_empty() { d2 } else { format!("{d2}\n# untracked files:\n{un}") }; scope = "worktree";
    }
    if diff.trim().is_empty() { return Err(ApiError::BadRequest(said!("no changes — nothing to describe").into())); }
    const MAX: usize = 60_000;
    let diff: String = if diff.len() > MAX { let mut s: String = diff.chars().take(MAX).collect(); s.push_str("\n… (diff truncated)"); s } else { diff };
    let prompt = format!("Write a git commit message for the diff below. First line: an imperative summary of at most 72 characters, no trailing period. If useful, add a blank line and up to 5 short bullet lines explaining what and why. Output only the message: no quotes, no markdown fences, no preamble, no trailers such as Co-Authored-By.\n\n{diff}");
    let text = crate::llm::ask(&prompt, crate::llm::DEFAULT_MODEL, &cwd, 120).await?;
    // CLI trailers (Co-Authored-By, "Generated with") are not ours: the repository rule is no attribution in
    // commits
    let message = text.trim().trim_start_matches("```").trim_end_matches("```").lines()
        .filter(|l| { let t = l.trim_start().to_ascii_lowercase(); !(t.starts_with("co-authored-by:") || t.starts_with("🤖 generated with") || t.starts_with("generated with [claude")) })
        .collect::<Vec<_>>().join("\n").trim().to_string();
    Ok(Json(json!({ "message": message, "scope": scope, "model": crate::llm::DEFAULT_MODEL })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_paths() {
        std::env::set_var("HOME", "/home/coder");
        assert_eq!(resolve("").unwrap(), PathBuf::from("/home/coder"));
        assert_eq!(resolve("~/x").unwrap(), PathBuf::from("/home/coder/x"));
        assert_eq!(resolve("rel/a").unwrap(), PathBuf::from("/home/coder/rel/a"));
        assert_eq!(resolve("/tmp/a").unwrap(), PathBuf::from("/tmp/a"));
        assert!(resolve("/tmp/../etc").is_err());
    }

    /// What an inotify descriptor has seen since it was last read, by the names of the events.
    fn watched(fd: i32) -> Vec<&'static str> {
        let names = [(libc::IN_MODIFY, "MODIFY"), (libc::IN_CLOSE_WRITE, "CLOSE_WRITE"), (libc::IN_ATTRIB, "ATTRIB"), (libc::IN_DELETE_SELF, "DELETE_SELF"), (libc::IN_MOVE_SELF, "MOVE_SELF")];
        let (mut out, mut buf) = (Vec::new(), [0u8; 4096]);
        loop {
            // SAFETY: read into a buffer of the size given.
            let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 { break }
            let mut at = 0usize;
            while at + 16 <= n as usize {
                let mask = u32::from_ne_bytes(buf[at + 4..at + 8].try_into().unwrap());
                let len = u32::from_ne_bytes(buf[at + 12..at + 16].try_into().unwrap()) as usize;
                out.extend(names.iter().filter(|(bit, _)| mask & bit != 0).map(|(_, name)| *name));
                at += 16 + len;
            }
        }
        out
    }

    /// The route writes a file in place unless the request asks for it whole. What holds the file itself and not its name
    /// — a descriptor kept open, a watch on the file, a bind mount of the one file into a container — goes on seeing what
    /// the owner's editor and uploads write, as it did before a file could be replaced at all. Asked for whole (the
    /// service, for a bot's settings), the name leads to a new file — and the old one is told of no write: none was made.
    #[tokio::test]
    async fn a_file_is_written_in_place_unless_it_is_asked_for_whole() {
        use std::io::{Read, Seek, SeekFrom};
        use std::os::unix::fs::MetadataExt;
        use tower::ServiceExt;
        let dir = std::env::temp_dir().join(format!("agentd-fs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let app = axum::Router::new().route("/v1/fs/file", axum::routing::put(write));
        let put = |p: &Path, more: &str, text: &'static str| {
            let (app, uri) = (app.clone(), format!("/v1/fs/file?path={}{more}", p.display()));
            async move { app.oneshot(axum::http::Request::put(uri).body(axum::body::Body::from(text)).unwrap()).await.unwrap().status().as_u16() }
        };
        let through = |held: &mut std::fs::File| { let mut s = String::new(); held.seek(SeekFrom::Start(0)).unwrap(); held.read_to_string(&mut s).unwrap(); s };
        let watch = |p: &Path| -> i32 {
            let c = std::ffi::CString::new(p.to_string_lossy().as_bytes()).unwrap();
            // SAFETY: inotify_init1 takes no pointer; inotify_add_watch reads the C string it is given.
            unsafe { let fd = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC); assert!(fd >= 0 && libc::inotify_add_watch(fd, c.as_ptr(), libc::IN_ALL_EVENTS) >= 0); fd }
        };
        let ino = |p: &Path| std::fs::metadata(p).unwrap().ino();
        // a file of the owner's, held open and watched — as a daemon, an editor or a container holds one
        let conf = dir.join("nginx.conf");
        std::fs::write(&conf, "listen 80;\n").unwrap();
        let (mut held, fd, was) = (std::fs::File::open(&conf).unwrap(), watch(&conf), ino(&conf));
        for (flag, text) in [("", "listen 8080;\n"), ("&whole=0", "listen 9090;\n")] {
            assert_eq!(put(&conf, flag, text).await, 200);
            // the close of the write is told when the last holder of the file lets it go — a process another test forks at
            // that moment holds it until its exec: the events are read until both came, for 2 s at most
            let mut events = Vec::new();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                events.extend(watched(fd));
                if (events.contains(&"MODIFY") && events.contains(&"CLOSE_WRITE")) || std::time::Instant::now() > until { break }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            assert_eq!((through(&mut held).as_str(), ino(&conf)), (text, was), "{flag:?}: the same file, written into");
            assert!(events.contains(&"MODIFY") && events.contains(&"CLOSE_WRITE"), "{flag:?}: the watch on the file is told: {events:?}");
        }
        // SAFETY: a descriptor of this test's own.
        unsafe { libc::close(fd) };
        // a file of the service's, asked for whole: another file under the same name; the one that was there is not
        // written to — and nothing says it was (an open of it for writing, to see whether it may be written, said so)
        let set = dir.join("settings.json");
        std::fs::write(&set, "{\"max_threads\":1}").unwrap();
        let (mut held, fd, was) = (std::fs::File::open(&set).unwrap(), watch(&set), ino(&set));
        assert_eq!(put(&set, "&whole=1", "{\"max_threads\":2}").await, 200);
        let events = watched(fd);
        assert_eq!((std::fs::read_to_string(&set).unwrap().as_str(), through(&mut held).as_str()), ("{\"max_threads\":2}", "{\"max_threads\":1}"));
        assert_ne!(ino(&set), was, "renamed over");
        assert!(!events.contains(&"CLOSE_WRITE") && !events.contains(&"MODIFY"), "the file that was there was not written: {events:?}");
        // SAFETY: as above.
        unsafe { libc::close(fd) };
        // a file that is not there yet is made either way, and nothing of the adapter's own is left next to the files
        assert_eq!((put(&dir.join("new.txt"), "", "a").await, put(&dir.join("new.json"), "&whole=true", "b").await), (200, 200));
        let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["new.json", "new.txt", "nginx.conf", "settings.json"]);
        assert_eq!((std::fs::read_to_string(dir.join("new.txt")).unwrap().as_str(), std::fs::read_to_string(dir.join("new.json")).unwrap().as_str()), ("a", "b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file replaced whole (the route's `whole=1`) is never seen cut short: a reader that reads it over and over while
    /// it is rewritten gets one whole content or the other. And the write is still the write it was: the permissions of
    /// the file stay, a link is followed and stays a link, a second name of the file sees the new content, a file that
    /// may not be written is refused, a link to nowhere gets its file, and nothing of the adapter's is left in the
    /// directory.
    #[test]
    fn a_file_is_replaced_whole_and_stays_the_file_it_was() {
        use std::os::unix::fs::MetadataExt;
        let dir = std::env::temp_dir().join(format!("agentd-fs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().mode() & 0o7777;
        let names = |d: &Path| -> Vec<String> { let mut n: Vec<String> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect(); n.sort(); n };
        // a new file: what a plain write makes
        let (new, plain) = (dir.join("new.json"), dir.join("plain.json"));
        write_whole(&new, b"{}").unwrap();
        std::fs::write(&plain, b"{}").unwrap();
        assert_eq!((std::fs::read(&new).unwrap(), mode(&new)), (b"{}".to_vec(), mode(&plain)));
        // a file with keys in it keeps its permissions, and is another file on the disk from then on — the old one was
        // never cut
        let keys = dir.join("env.sh");
        std::fs::write(&keys, "export KEY=old\n").unwrap();
        std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o600)).unwrap();
        let before = std::fs::metadata(&keys).unwrap().ino();
        write_whole(&keys, b"export KEY=new\n").unwrap();
        assert_eq!((std::fs::read_to_string(&keys).unwrap().as_str(), mode(&keys)), ("export KEY=new\n", 0o600));
        assert_ne!(std::fs::metadata(&keys).unwrap().ino(), before, "renamed over, not written into");
        // a reader never sees a part of it
        let (a, b) = (vec![b'a'; 3 * 1024 * 1024], vec![b'b'; 3 * 1024 * 1024]);
        let big = dir.join("settings.json");
        write_whole(&big, &a).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader = { let (big, stop, len) = (big.clone(), stop.clone(), a.len()); std::thread::spawn(move || {
            let (mut reads, mut torn) = (0usize, 0usize);
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let Ok(got) = std::fs::read(&big) else { torn += 1; continue };
                reads += 1;
                if got.len() != len || got.iter().any(|c| *c != got[0]) { torn += 1; }
            }
            (reads, torn)
        }) };
        for i in 0..60 { write_whole(&big, if i % 2 == 0 { &b } else { &a }).unwrap(); }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let (reads, torn) = reader.join().unwrap();
        assert!(reads > 0 && torn == 0, "{torn} of {reads} reads saw a file cut short");
        // a link is followed and stays; the file it leads to keeps its permissions
        let (target, link) = (dir.join("target.md"), dir.join("link.md"));
        std::fs::write(&target, "old").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        write_whole(&link, b"through the link").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!((std::fs::read_to_string(&target).unwrap().as_str(), mode(&target)), ("through the link", 0o640));
        // a link to nowhere: the write creates the file it points to
        let (nowhere, dangling) = (dir.join("later.md"), dir.join("dangling.md"));
        std::os::unix::fs::symlink(&nowhere, &dangling).unwrap();
        write_whole(&dangling, b"made").unwrap();
        assert!(std::fs::symlink_metadata(&dangling).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&nowhere).unwrap(), "made");
        // a second name of the file goes on seeing its content: such a file is written in place
        let (one, two) = (dir.join("one.txt"), dir.join("two.txt"));
        std::fs::write(&one, "old").unwrap();
        std::fs::hard_link(&one, &two).unwrap();
        let ino = std::fs::metadata(&one).unwrap().ino();
        write_whole(&one, b"both").unwrap();
        assert_eq!((std::fs::read_to_string(&two).unwrap().as_str(), std::fs::metadata(&one).unwrap().ino()), ("both", ino));
        // a file with an extended attribute keeps it: written in place (where the disk of the test takes attributes at all)
        let marked = dir.join("marked.txt");
        std::fs::write(&marked, "old").unwrap();
        let c = std::ffi::CString::new(marked.to_string_lossy().as_bytes()).unwrap();
        // SAFETY: setxattr reads the three buffers it is given, each with its length or its NUL.
        if unsafe { libc::setxattr(c.as_ptr(), c"user.agentd-test".as_ptr(), b"1".as_ptr().cast(), 1, 0) } == 0 {
            let ino = std::fs::metadata(&marked).unwrap().ino();
            write_whole(&marked, b"new").unwrap();
            assert_eq!((std::fs::read_to_string(&marked).unwrap().as_str(), std::fs::metadata(&marked).unwrap().ino(), has_xattrs(&marked)), ("new", ino, true));
        }
        // nothing of the adapter's own stays next to the files
        assert_eq!(names(&dir), ["dangling.md", "env.sh", "later.md", "link.md", "marked.txt", "new.json", "one.txt", "plain.json", "settings.json", "target.md", "two.txt"]);
        // what the user may not write is refused as it was (root may write anything: nothing to check as root)
        // SAFETY: geteuid has no arguments and cannot fail.
        if unsafe { libc::geteuid() } != 0 {
            let ro = dir.join("readonly.txt");
            std::fs::write(&ro, "keep").unwrap();
            std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o444)).unwrap();
            assert_eq!(write_whole(&ro, b"no").unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
            assert_eq!(std::fs::read_to_string(&ro).unwrap(), "keep");
            // a directory that takes no new file: the file in it is written in place, as before
            let closed = dir.join("closed");
            std::fs::create_dir(&closed).unwrap();
            let inside = closed.join("a.txt");
            std::fs::write(&inside, "old").unwrap();
            std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o555)).unwrap();
            let ino = std::fs::metadata(&inside).unwrap().ino();
            write_whole(&inside, b"in place").unwrap();
            assert_eq!((std::fs::read_to_string(&inside).unwrap().as_str(), std::fs::metadata(&inside).unwrap().ino(), names(&closed)), ("in place", ino, vec!["a.txt".to_string()]));
            std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The panel's worktree (`POST /v1/git/worktrees`) goes under the main worktree, `.worktrees/<name>`, and that directory
    /// into the repository's own exclude — asked from a directory below the main worktree too: git answers there relative
    /// to where it is asked, and the line once went to `<main>/../.git/info/exclude`, a `.git` made next to the repository.
    /// A bot's copies are made the same way (`worktrees_dir`, botcopies.rs).
    #[tokio::test]
    async fn a_worktree_goes_under_the_main_one_and_into_its_exclude() {
        if !std::process::Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) { eprintln!("git is not in this environment: no worktree is made"); return }
        let root = std::env::temp_dir().join(format!("agentd-fs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("orbit/src")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let repo = root.join("orbit");
        let git = |args: &[&str]| { let o = std::process::Command::new("git").arg("-C").arg(&repo).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap(); assert!(o.status.success(), "{args:?}"); String::from_utf8_lossy(&o.stdout).into_owned() };
        git(&["init", "-q", "-b", "main"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        let add = |cwd: &Path, name: &str| git_worktree_add(Json(GitBody { cwd: cwd.to_string_lossy().into(), name: Some(name.into()), ..Default::default() }));
        let v = add(&repo.join("src"), "fix").await.unwrap().0;
        assert_eq!((v["path"].as_str(), v["branch"].as_str()), (repo.join(".worktrees/fix").to_str(), Some("fix")));
        let exclude = || std::fs::read_to_string(repo.join(".git/info/exclude")).unwrap();
        assert!(exclude().lines().any(|l| l == ".worktrees/") && !root.join(".git").exists(), "{}", exclude());
        assert_eq!(git(&["status", "--porcelain"]), "", "the main worktree does not see it");
        // a second one: the line is there once
        let _ = add(&repo, "two").await.unwrap();
        assert_eq!(exclude().matches(".worktrees").count(), 1);
        assert_eq!(worktrees_dir(&repo).await.unwrap(), repo.join(".worktrees"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn worktrees_porcelain() {
        let out = "worktree /home/coder/repo\nHEAD abcdef1234567890\nbranch refs/heads/main\n\nworktree /home/coder/repo/.worktrees/fix\nHEAD 1234567abcdef\nbranch refs/heads/fix\nlocked\n\nworktree /home/coder/repo/.worktrees/x\nHEAD 999999999\ndetached\n";
        let l = parse_worktrees(out);
        assert_eq!(l.len(), 3);
        assert_eq!(l[0]["name"], "repo"); assert_eq!(l[0]["main"], true); assert_eq!(l[0]["branch"], "main"); assert_eq!(l[0]["head"], "abcdef1");
        assert_eq!(l[1]["name"], "fix"); assert_eq!(l[1]["locked"], true); assert_eq!(l[1]["main"], false);
        assert_eq!(l[2]["detached"], true); assert!(l[2]["branch"].is_null());
    }

    /// The tail of a file: a file no longer than asked for comes whole; a longer one from the start of a line within 4 KiB of
    /// the cut — or right at the cut when a line ends there —, never from the middle of a UTF-8 character when no line begins
    /// near it; never more than 1 MiB. The route answers it as text; without `tail` it answers as it did.
    #[tokio::test]
    async fn the_tail_of_a_file_begins_at_a_line_and_never_inside_a_character() {
        use tower::ServiceExt;
        let dir = std::env::temp_dir().join(format!("agentd-fs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let put = |name: &str, bytes: &[u8]| { let p = dir.join(name); std::fs::write(&p, bytes).unwrap(); p };
        // shorter than asked: whole
        let short = put("short.output", b"one\ntwo");
        assert_eq!(tail_of(&short, 100).unwrap(), b"one\ntwo");
        // 1000 lines of 10 bytes: a cut inside a line goes on to the next one; a cut at a line's start stays
        let lines: String = (0..1000).map(|i| format!("line {i:04}\n")).collect();
        let long = put("long.output", lines.as_bytes());
        assert_eq!(String::from_utf8(tail_of(&long, 95).unwrap()).unwrap(), (991..1000).map(|i| format!("line {i:04}\n")).collect::<String>());
        assert_eq!(String::from_utf8(tail_of(&long, 100).unwrap()).unwrap(), (990..1000).map(|i| format!("line {i:04}\n")).collect::<String>());
        // no line begins within 4 KiB of the cut: from the cut, but not inside a character
        let cyr = put("cyr.output", "ü".repeat(5000).as_bytes());
        let t = tail_of(&cyr, 101).unwrap();
        assert_eq!((t.len(), String::from_utf8(t).unwrap()), (100, "ü".repeat(50)));
        let wide = put("wide.output", format!("{}\nend\n", "a".repeat(9000)).as_bytes());
        let t = tail_of(&wide, 8000).unwrap();
        assert_eq!((t.len(), t[0], t.ends_with(b"\nend\n")), (8000, b'a', true), "a newline 7995 bytes in is too far to cut to");
        // never more than 1 MiB
        let big = put("big.output", "0123456789abcde\n".repeat(2 * 65536).as_bytes());
        assert_eq!(tail_of(&big, 5 << 20).unwrap().len() as u64, TAIL_MAX);
        assert!(tail_of(&dir.join("none.output"), 10).is_err());
        // the route
        let app = axum::Router::new().route("/v1/fs/file", axum::routing::get(read));
        let get = |uri: String| { let app = app.clone(); async move { let r = app.oneshot(axum::http::Request::get(uri).body(axum::body::Body::empty()).unwrap()).await.unwrap(); let ct = r.headers().get(header::CONTENT_TYPE).map(|v| v.to_str().unwrap().to_string()); (r.status().as_u16(), ct, axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap().to_vec()) } };
        assert_eq!(get(format!("/v1/fs/file?path={}&tail=95", long.display())).await, (200, Some("text/plain; charset=utf-8".to_string()), (991..1000).map(|i| format!("line {i:04}\n")).collect::<String>().into_bytes()));
        assert_eq!(get(format!("/v1/fs/file?path={}", long.display())).await, (200, Some("text/plain; charset=utf-8".to_string()), lines.clone().into_bytes()), "without a tail: the file, as before");
        let png = put("shot.png", &[0x89, b'P', b'N', b'G', 0, 1]);
        assert_eq!(get(format!("/v1/fs/file?path={}", png.display())).await.1.as_deref(), Some("image/png"));
        assert_eq!(get(format!("/v1/fs/file?path={}&tail=4", png.display())).await.1.as_deref(), Some("text/plain; charset=utf-8"));
        assert_eq!(get(format!("/v1/fs/file?path={}&tail=10", dir.join("none.output").display())).await.0, 404);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn query_flags() {
        let q: PathQ = serde_urlencoded::from_str("path=/x&download=1&recursive=true").unwrap();
        assert!(q.download && q.recursive);
        let q: PathQ = serde_urlencoded::from_str("path=/x&download=0").unwrap();
        assert!(!q.download && !q.recursive && !q.whole);
        let q: PathQ = serde_urlencoded::from_str("path=/x&whole=1").unwrap();
        assert!(q.whole && !q.download);
        let g: GitQ = serde_urlencoded::from_str("cwd=/x&staged=yes&untracked=false").unwrap();
        assert!(g.staged && !g.untracked && g.n == 30);
    }

    #[test]
    fn content_types() {
        assert_eq!(content_type(Path::new("a.png"), b""), "image/png");
        assert_eq!(content_type(Path::new("a.rs"), b""), "text/plain; charset=utf-8");
        assert_eq!(content_type(Path::new("bin"), b"\x00\x01"), "application/octet-stream");
        assert_eq!(content_type(Path::new("noext"), b"hello"), "text/plain; charset=utf-8");
    }

    #[test]
    fn parses_porcelain_v2() {
        let out = "# branch.oid abc\n# branch.head main\n# branch.upstream origin/main\n# branch.ab +2 -1\n1 .M N... 100644 100644 100644 h1 h2 a.txt\n1 A. N... 000000 100644 100644 h1 h2 src/new file.rs\n2 R. N... 100644 100644 100644 h1 h2 R100 new.txt\told.txt\n? b.txt\n";
        let v = parse_status(out);
        assert_eq!(v["head"], "main"); assert_eq!(v["upstream"], "origin/main"); assert_eq!(v["ahead"], 2); assert_eq!(v["behind"], 1);
        let e = v["entries"].as_array().unwrap();
        assert_eq!(e.len(), 4);
        assert_eq!(e[0]["path"], "a.txt"); assert_eq!(e[0]["staged"], false); assert_eq!(e[0]["unstaged"], true); assert_eq!(e[0]["y"], "M");
        assert_eq!(e[1]["path"], "src/new file.rs"); assert_eq!(e[1]["staged"], true); assert_eq!(e[1]["unstaged"], false);
        assert_eq!(e[2]["path"], "new.txt"); assert_eq!(e[2]["kind"], "renamed");
        assert_eq!(e[3]["path"], "b.txt"); assert_eq!(e[3]["kind"], "untracked"); assert_eq!(e[3]["unstaged"], true);
    }
}
