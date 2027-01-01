//! The engine's own record of a chat, in the folder its next process reads. Claude Code and Codex keep what was said in files of their own
//! under the directory of the sign-in — `projects/<the directory the CLI saw>/<id>.jsonl`, with its large results and subagents in `<id>/`
//! beside it; `sessions/YYYY/MM/DD/rollout-<time>-<thread>.jsonl` —, so a chat whose account has changed reads another directory from its
//! next start on, and an engine that finds nothing there knows nothing of the chat.
//!
//! **One file under several names.** Before the start the record is brought to where that process looks for it (session.rs `bring_record`): a
//! hard link, so what is said under any sign-in is in the record under each of them, and none falls behind. Where a link cannot be (another
//! disk) it is a copy, and at the next start the one that has gone on takes the place of the one that is its beginning. Two that have parted
//! — a copy, and both have gone on — are never mixed: the one written last goes on, the other is kept beside it. Not a folder linked
//! whole: Claude Code asks the owner before it reads its own kept results through one (probed on 2.1.358).
//!
//! **Found by its name**, in any folder of `projects/`: the CLI names the folder by the directory it saw (a link resolved, a long path cut
//! and hashed), which the adapter does not know for sure. Of several under one sign-in the CLI takes the one of its working directory, and
//! finds none when none is (probed) — so there it is put then.
use crate::import::is_uuid;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// What came of a look for the record before a start.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Brought {
    /// Where the next process reads it; None — nowhere: the engine has nothing of this chat
    pub place: Option<PathBuf>,
    /// It is, or was, under another sign-in too: the chat has run there
    pub several: bool,
    /// A newer one has stayed there: neither a link nor a copy went — why
    pub left: Option<String>,
}

// ---- the files ----

/// How much of the end of a file is compared: these files only grow, and no line of theirs is written twice the same — two that agree so far
/// back are one up to there, whatever their size.
const TAIL: u64 = 64 * 1024;

fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) { (Ok(x), Ok(y)) => (x.dev(), x.ino()) == (y.dev(), y.ino()), _ => false }
}

/// What `ours` is to `theirs`: the same words; its beginning, that `theirs` has gone on from; or neither.
#[derive(Clone, Copy, PartialEq)]
enum Rel { Same, Behind, Apart }
fn relation(ours: &Path, theirs: &Path) -> Rel {
    use std::os::unix::fs::FileExt;
    let read = || -> std::io::Result<Rel> {
        let (a, b) = (std::fs::File::open(ours)?, std::fs::File::open(theirs)?);
        let (n, m) = (a.metadata()?.len(), b.metadata()?.len());
        if n > m { return Ok(Rel::Apart) }
        let k = n.min(TAIL);
        let (mut x, mut y) = (vec![0; k as usize], vec![0; k as usize]);
        a.read_exact_at(&mut x, n - k)?;
        b.read_exact_at(&mut y, n - k)?;
        Ok(if x != y { Rel::Apart } else if n == m { Rel::Same } else { Rel::Behind })
    };
    read().unwrap_or(Rel::Apart)
}

fn written(p: &Path) -> Option<std::time::SystemTime> { std::fs::metadata(p).and_then(|m| m.modified()).ok() }

/// Of the names and copies of one record the one to go on with: none that is the beginning of another; of two that have parted, the one written
/// last — the last run's.
fn latest(files: &[PathBuf]) -> Option<&PathBuf> {
    files.iter().filter(|f| !files.iter().any(|g| relation(f, g) == Rel::Behind)).max_by_key(|f| written(f))
}

/// A name beside `p` that no engine and no scan of ours takes for a record; it goes with the record when the chat is deleted.
fn beside_it(p: &Path, what: &str) -> PathBuf { p.with_file_name(format!("{}.{}.{what}", p.file_name().unwrap_or_default().to_string_lossy(), uuid::Uuid::new_v4().simple())) }

/// `from` under the name `to`, in place of what is there: a link — a copy when a link cannot be, or is not wanted. Whole or not at all: made
/// under a name of its own and renamed into place.
fn put(from: &Path, to: &Path, link: bool) -> std::io::Result<()> { put_over(from, to, link, false) }
/// … `apart` — what is there has parted from it, and is kept beside. It leaves its name only once the other lies whole next to it: on a full disk
/// neither a link nor a copy may go, and then the record that was there is there still.
fn put_over(from: &Path, to: &Path, link: bool, apart: bool) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    if let Some(d) = to.parent() { std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?; }
    // (the file itself, not a link to it the owner may have put there)
    let (from, tmp) = (std::fs::canonicalize(from)?, beside_it(to, "tmp"));
    let linked = if link { std::fs::hard_link(&from, &tmp) } else { Err(std::io::ErrorKind::Unsupported.into()) };
    let done = linked.or_else(|_| std::fs::copy(&from, &tmp).map(|_| ())).and_then(|_| if apart { aside(to) } else { Ok(()) }).and_then(|_| std::fs::rename(&tmp, to));
    // (gone with the rename — unless both names were one file already, which a rename leaves as they are; and a copy cut short is no record)
    let _ = std::fs::remove_file(&tmp);
    done
}

/// A record out of its name, kept beside it.
fn aside(p: &Path) -> std::io::Result<()> {
    tracing::warn!("the chat record {} was put aside beside it", p.file_name().unwrap_or_default().to_string_lossy());
    match std::fs::rename(p, beside_it(p, "aside")) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e), _ => Ok(()) }
}

/// The name `at` is made one of `best`. A copy that holds the same is left as it is; one that has parted from it goes aside.
fn settle(best: &Path, at: &Path) -> std::io::Result<()> {
    if same_file(best, at) { return Ok(()) }
    let there = std::fs::symlink_metadata(at).is_ok().then(|| relation(at, best));
    if there == Some(Rel::Same) { return Ok(()) }
    put_over(best, at, true, there == Some(Rel::Apart))
}

/// What lies in the folder beside a record (`<id>/subagents`, `<id>/tool-results`): the files `to` does not have, or has the beginning of.
fn bring_side(from: &Path, to: &Path, link: bool) {
    let Ok(rd) = std::fs::read_dir(from) else { return };
    for e in rd.flatten() {
        let (p, q) = (e.path(), to.join(e.file_name()));
        match e.file_type() {
            Ok(t) if t.is_dir() => bring_side(&p, &q, link),
            Ok(t) if t.is_file() && !same_file(&p, &q) && (std::fs::symlink_metadata(&q).is_err() || relation(&q, &p) == Rel::Behind) => { let _ = put(&p, &q, link); }
            _ => {}
        }
    }
}

// ---- the directories ----

/// Every directory an engine may have kept a record under, each once: `now` — the one the chat's own process reads —, the workspace's own way
/// (`var` of env.sh), the usual one of the home, and each account's, which the core lays a sign-in out in.
fn directories(home: &Path, now: &Path, var: &str, usual: &str) -> Vec<PathBuf> {
    let mut accounts: Vec<PathBuf> = std::fs::read_dir(home.join(".cloudos/accounts")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    accounts.sort();
    let mut v = vec![now.to_path_buf()];
    for d in crate::codex::workspace_env().get(var).map(PathBuf::from).into_iter().chain([home.join(usual)]).chain(accounts) { if !v.contains(&d) { v.push(d); } }
    v
}

/// The directory a Claude Code process with the environment `env` keeps its records under.
pub(crate) fn claude_config(env: &HashMap<String, String>, home: &Path) -> PathBuf { env.get("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".claude")) }
fn claude_configs(home: &Path, now: &Path) -> Vec<PathBuf> { directories(home, now, "CLAUDE_CONFIG_DIR", ".claude") }

/// The directory a Codex process with the environment `env` keeps its threads under.
pub(crate) fn codex_home(env: &HashMap<String, String>, home: &Path) -> PathBuf { env.get("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".codex")) }
fn codex_homes(home: &Path, now: &Path) -> Vec<PathBuf> { directories(home, now, "CODEX_HOME", ".codex") }

/// The id of every record the two engines have, in the folders of all the sign-ins: one look for a pass over all the chats (session.rs
/// `Manager::sync_disk`). To look for each by its name is a look into every folder, and most chats of a workspace some months old have no record
/// any more — Claude Code deletes one a month after its last line.
pub(crate) fn kept_ids(home: &Path, claude: &Path, codex: &Path) -> HashSet<String> {
    let inside = |d: PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path());
    let records = claude_configs(home, claude).into_iter().flat_map(|c| inside(c.join("projects"))).flat_map(inside).filter_map(|p| Some(p.file_name()?.to_str()?.strip_suffix(".jsonl")?.to_string()));
    let threads = codex_homes(home, codex).into_iter().flat_map(|c| crate::import::rollouts(&c)).filter_map(|p| crate::import::rollout_id(&p));
    records.chain(threads).collect()
}

// ---- Claude Code ----

/// The names record `id` has under `config`, whichever folder of `projects/` they are in; the error — why the folders could not be read.
fn claude_names(config: &Path, id: &str) -> std::io::Result<Vec<PathBuf>> {
    let folders = match std::fs::read_dir(config.join("projects")) { Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => return Ok(Vec::new()), r => r? };
    let mut v = Vec::new();
    for d in folders { let p = d?.path().join(format!("{id}.jsonl")); if p.is_file() { v.push(p); } }
    v.sort();
    Ok(v)
}

/// A record in which nothing has been said is a few lines of the CLI's own: a longer one is not looked into.
const SMALL: u64 = 64 * 1024;
/// Whether the record has a message in it, of either side, or a line of a conversation by voice: the CLI goes on with a record of a talk alone, in
/// which nothing was asked of its agent (probed on 2.1.357). The CLI makes the file a moment before it writes the first one, and a process that
/// ends in that moment leaves it with a line of the CLI's own: "No conversation found" for `--resume` then, and "already in use" for
/// `--session-id` (probed). One that does not read is not judged.
fn said(p: &Path) -> bool {
    if std::fs::metadata(p).is_ok_and(|m| m.len() > SMALL) { return true }
    let Ok(text) = std::fs::read(p) else { return true };
    text.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice::<Value>(l).ok()).any(|v| {
        let of = |k: &str| v.get(k).and_then(|t| t.as_str());
        matches!(of("type"), Some("user" | "assistant")) || (of("type"), of("subtype")) == (Some("system"), Some("voice_call_talk"))
    })
}

/// Claude Code's record `id` of a chat brought to `config`, where the chat's next process — started in the directory `cwd` — looks for it.
/// `pinned` — where the chat's own record says it is (one brought in from the disk, a fork). `shared` — another chat of ours goes on under the
/// same id: the one that is here is this chat's then, whatever the others hold, and one that is not here comes as a copy — no two chats write
/// into one file. Nowhere: a file of that name here without a message in it goes aside, so that a conversation may begin under the id. None —
/// the folders could not be read: nothing is known.
pub(crate) fn bring_claude(home: &Path, config: &Path, cwd: &str, id: &str, pinned: Option<&Path>, shared: bool) -> Option<Brought> {
    if !is_uuid(id) { return None }
    let name = format!("{id}.jsonl");
    let (here, mute): (Vec<PathBuf>, Vec<PathBuf>) = claude_names(config, id).ok()?.into_iter().partition(|p| said(p));
    for p in &mute { let _ = aside(p); }
    let (mut there, mut unread) = (Vec::new(), false);
    for c in claude_configs(home, config).iter().skip(1) { match claude_names(c, id) { Ok(v) => there.extend(v), Err(_) => unread = true } }
    if let Some(p) = pinned.filter(|p| p.file_name().is_some_and(|n| *n == *name) && p.is_file() && !here.iter().chain(&there).any(|q| q == p)) { there.push(p.to_path_buf()); }
    there.retain(|p| said(p));
    let several = !there.is_empty();
    let all: Vec<PathBuf> = if shared && !here.is_empty() { here.clone() } else { here.iter().chain(&there).cloned().collect() };
    let Some(best) = latest(&all) else { return (!unread).then(Brought::default) };
    // where the CLI looks: the one there is, or the one of its working directory; where there is none — in a folder named as the CLI itself
    // named it under the other sign-in
    let usual = crate::session::claude_transcript(&config.to_string_lossy(), &std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.into()).to_string_lossy(), id);
    let seat = match here.as_slice() {
        [one] => one.clone(),
        [] => best.parent().and_then(|d| d.file_name()).map(|d| config.join("projects").join(d).join(&name)).unwrap_or(usual),
        _ => usual,
    };
    let mut left = None;
    // (no other sign-in has it, and it is where the CLI looks: as it always was)
    if several || !here.contains(&seat) {
        if !same_file(best, &seat) { tracing::info!("the record of chat {id} is moved to the directory of its present sign-in"); }
        for at in here.iter().chain((!here.contains(&seat)).then_some(&seat)) {
            if let Err(e) = if shared && here.is_empty() { put(best, at, false) } else { settle(best, at) } { tracing::warn!("the record of chat {id} was not moved: {e}"); left = Some(e.to_string()); }
        }
        for o in all.iter().filter(|o| **o != seat) { bring_side(&o.with_extension(""), &seat.with_extension(""), !shared); }
    }
    Some(Brought { place: seat.is_file().then_some(seat), several, left })
}

/// Where the record is now, for a reader that brings nothing (session.rs `transcript_path`): under `config`, or — a chat whose account has
/// changed and that has not started since — under another sign-in.
pub(crate) fn find_claude(home: &Path, config: &Path, id: &str) -> Option<PathBuf> {
    if !is_uuid(id) { return None }
    let of = |c: &PathBuf| claude_names(c, id).unwrap_or_default();
    let configs = claude_configs(home, config);
    let here = of(&configs[0]);
    if !here.is_empty() { return latest(&here).cloned() }
    latest(&configs[1..].iter().flat_map(of).collect::<Vec<_>>()).cloned()
}

/// The chat is deleted: its record goes from every directory — with what was kept beside it, and the folder of its results.
pub(crate) fn forget_claude(home: &Path, env: &HashMap<String, String>, id: &str) {
    if !is_uuid(id) { return }
    for folder in claude_configs(home, &claude_config(env, home)).iter().filter_map(|c| std::fs::read_dir(c.join("projects")).ok()).flatten().flatten() {
        for f in std::fs::read_dir(folder.path()).into_iter().flatten().flatten() {
            let rest = f.file_name().to_str().and_then(|n| n.strip_prefix(id)).map(str::to_string);
            match rest.as_deref() {
                Some("") => { let _ = std::fs::remove_dir_all(f.path()); }
                Some(r) if r == ".jsonl" || r.starts_with(".jsonl.") => { let _ = std::fs::remove_file(f.path()); }
                _ => {}
            }
        }
    }
}

// ---- Codex ----

/// The files of thread `tid` under the directory `codex` — and what is kept beside them —, by their places in `sessions/`.
fn thread_files(codex: &Path, tid: &str) -> Vec<PathBuf> {
    fn walk(root: &Path, dir: &Path, depth: u8, tid: &str, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() { if depth < 4 { walk(root, &p, depth + 1, tid, out); } }
            else if e.file_name().to_str().is_some_and(|n| crate::import::thread_of(n) == Some(tid)) { if let Ok(rel) = p.strip_prefix(root) { out.push(rel.to_path_buf()); } }
        }
    }
    let (root, mut out) = (codex.join("sessions"), Vec::new());
    walk(&root, &root, 0, tid, &mut out);
    out.sort();
    out
}

/// Thread `tid` brought to the directory a Codex process with the environment `env` reads: every file of it — Codex goes on in another one
/// after a revert —, each by the same rule as Claude Code's record. One left cold Codex packs (`….jsonl.zst`, under the time it had), and where
/// both forms are it reads the plain one: a packed one is the newer only by its time, and then no plain one may stand before it. A thread no
/// other directory has is left alone. `pinned`, `shared` — as `bring_claude`'s; the place is the file the chat's own record names, else the one
/// the thread began in.
pub(crate) fn bring_codex(home: &Path, env: &HashMap<String, String>, tid: &str, pinned: Option<&Path>, shared: bool) -> Brought {
    let here = codex_home(env, home);
    // (each file by its place without `.zst`: the plain ones, the packed ones)
    let mut files: BTreeMap<PathBuf, (Vec<PathBuf>, Vec<PathBuf>)> = BTreeMap::new();
    let mut several = false;
    for dir in codex_homes(home, &here) {
        for rel in thread_files(&dir, tid) {
            let at = dir.join("sessions").join(&rel);
            let packed = rel.extension().is_some_and(|x| x == "zst");
            // (what is kept beside a file is none of the thread's; nor is a packed one Codex has only begun)
            let whole = if packed { std::fs::metadata(&at).is_ok_and(|m| m.len() > 0) } else { rel.extension().is_some_and(|x| x == "jsonl") };
            if !whole { continue }
            several |= dir != here;
            let of = files.entry(if packed { rel.with_extension("") } else { rel }).or_default();
            if packed { of.1.push(at) } else { of.0.push(at) }
        }
    }
    let (mut places, mut left) = (Vec::new(), None);
    for (rel, (plain, packed)) in &files {
        let at = here.join("sessions").join(rel);
        let zst = { let mut z = at.clone().into_os_string(); z.push(".zst"); PathBuf::from(z) };
        if (shared || !several) && (at.is_file() || zst.is_file()) { places.push(if at.is_file() { at } else { zst }); continue }
        let (p, z) = (latest(plain), packed.iter().max_by_key(|f| written(f)));
        let cold = match (p, z) { (Some(p), Some(z)) => written(z) > written(p), (p, _) => p.is_none() };
        let Some(best) = (if cold { z } else { p }) else { continue };
        let seat = if cold { zst } else { at.clone() };
        if !same_file(best, &seat) { tracing::info!("codex: the file of thread {tid} is moved to the directory of the present sign-in"); }
        // (… nor does that plain one go before the packed one is in its place; when that cannot be put there, the plain one is what Codex reads)
        let done = if shared { put(best, &seat, false) } else { settle(best, &seat).and_then(|_| if cold && std::fs::symlink_metadata(&at).is_ok() { aside(&at) } else { Ok(()) }) };
        if let Err(e) = done { tracing::warn!("codex: the file of thread {tid} was not moved: {e}"); left = Some(e.to_string()); }
        if let Some(p) = [seat, at].into_iter().find(|p| p.is_file()) { places.push(p); }
    }
    let named = |p: &&PathBuf| pinned.is_some_and(|q| p.file_name() == q.file_name());
    Brought { place: places.iter().find(named).or(places.first()).cloned(), several, left }
}

/// The chat is deleted: every file of its thread goes from every directory.
pub(crate) fn forget_codex(home: &Path, env: &HashMap<String, String>, tid: &str) {
    if !is_uuid(tid) { return }
    for dir in codex_homes(home, &codex_home(env, home)) { for rel in thread_files(&dir, tid) { let _ = std::fs::remove_file(dir.join("sessions").join(rel)); } }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const ID: &str = "5f0c0f7e-0000-4000-8000-0000000000a1";
    const TID: &str = "01a0bbf2-7462-7242-b286-fd9576385034";
    /// A home of the test's own: the gate's way (`.claude`), two accounts, and a working directory.
    struct Home { dir: PathBuf, gate: PathBuf, one: PathBuf, two: PathBuf, cwd: String }
    impl Home {
        fn new() -> Self {
            let dir = std::fs::canonicalize({ let d = std::env::temp_dir().join(format!("agentd-record-{}", uuid::Uuid::new_v4())); std::fs::create_dir_all(&d).unwrap(); d }).unwrap();
            let acc = |id: &str| { let d = dir.join(".cloudos/accounts").join(id); std::fs::create_dir_all(&d).unwrap(); d };
            let (one, two, cwd) = (acc("claude-1a2b"), acc("claude-3c4d"), dir.join("orbit"));
            std::fs::create_dir_all(&cwd).unwrap();
            Home { gate: dir.join(".claude"), one, two, cwd: cwd.to_string_lossy().into_owned(), dir }
        }
        /// Where the CLI itself puts the record under `config`.
        fn at(&self, config: &Path) -> PathBuf { crate::session::claude_transcript(&config.to_string_lossy(), &self.cwd, ID) }
        fn bring(&self, config: &Path) -> Option<Brought> { bring_claude(&self.dir, config, &self.cwd, ID, None, false) }
    }
    impl Drop for Home { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); } }

    fn line(t: &str) -> String { format!("{}\n", serde_json::json!({ "type": "user", "message": { "role": "user", "content": t } })) }
    fn write(p: &Path, text: &str) { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, text).unwrap(); }
    fn append(p: &Path, text: &str) { std::fs::OpenOptions::new().append(true).open(p).unwrap().write_all(text.as_bytes()).unwrap(); }
    fn read(p: &Path) -> String { std::fs::read_to_string(p).unwrap() }
    /// The file was last written `secs` ago.
    fn aged(p: &Path, secs: u64) { std::fs::File::options().append(true).open(p).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(secs)).unwrap(); }
    /// The names in a folder, those kept beside a record by their ends alone.
    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).map(|n| match n.rsplit_once('.') { Some((_, "aside")) => "aside".to_string(), _ => n }).collect();
        v.sort();
        v
    }

    /// A chat goes from the gate to an account, on to another and back: every one of them has the record, one file under all their names, so a
    /// turn made under any is in it for the next — and it stays when the directory it was begun in goes with its account.
    #[test]
    fn the_record_follows_the_chat_from_one_sign_in_to_another_and_back() {
        let h = Home::new();
        let gate = h.at(&h.gate);
        assert_eq!(h.bring(&h.gate), Some(Brought::default()), "nowhere");
        write(&gate, &line("one"));
        write(&gate.with_extension("").join("tool-results/x.txt"), "out");
        assert_eq!(h.bring(&h.gate), Some(Brought { place: Some(gate.clone()), several: false, left: None }), "a chat that has had one sign-in");
        assert_eq!(names(&h.one), Vec::<String>::new());
        assert_eq!(h.bring(&h.one), Some(Brought { place: Some(h.at(&h.one)), several: true, left: None }));
        assert!(same_file(&gate, &h.at(&h.one)) && read(&h.at(&h.one).with_extension("").join("tool-results/x.txt")) == "out");
        append(&h.at(&h.one), &line("two"));
        write(&h.at(&h.one).with_extension("").join("subagents/a.jsonl"), "sub");
        assert_eq!(h.bring(&h.two).unwrap().place, Some(h.at(&h.two)));
        append(&h.at(&h.two), &line("three"));
        // the account it went to first is deleted, its directory with it
        std::fs::remove_dir_all(&h.one).unwrap();
        assert_eq!(h.bring(&h.gate), Some(Brought { place: Some(gate.clone()), several: true, left: None }));
        assert_eq!(read(&gate), line("one") + &line("two") + &line("three"));
        assert_eq!(read(&gate.with_extension("").join("subagents/a.jsonl")), "sub");
        assert_eq!(names(gate.parent().unwrap()), [ID.to_string(), format!("{ID}.jsonl")], "nothing is left beside it");
    }

    /// A copy (no link could be made, or the owner made it) that has fallen behind gives its place to the one that has gone on, whichever side it
    /// is on. Two that have both gone on are not mixed: the one written last is the chat's, the other is kept beside it whole.
    #[test]
    fn a_copy_that_is_behind_gives_its_place_and_two_that_have_parted_are_not_mixed() {
        let h = Home::new();
        let (gate, one) = (h.at(&h.gate), h.at(&h.one));
        let long = line(&"x".repeat(200_000));
        write(&gate, &(long.clone() + &line("two")));
        write(&one, &long);
        // (the copy is the newer file, and still the older record)
        aged(&gate, 600);
        assert_eq!(h.bring(&h.one).unwrap().place, Some(one.clone()));
        assert!(same_file(&gate, &one) && read(&one).ends_with(&line("two")));
        // copies with the same words are left as they are
        std::fs::remove_file(&one).unwrap();
        std::fs::copy(&gate, &one).unwrap();
        h.bring(&h.one).unwrap();
        assert!(!same_file(&gate, &one) && names(one.parent().unwrap()).len() == 1);
        // each has gone on its own way: the last run was under the account
        append(&gate, &line("said by hand on the gate"));
        append(&one, &line("said under the account"));
        aged(&gate, 60);
        assert_eq!(h.bring(&h.one).unwrap().place, Some(one.clone()));
        assert!(read(&one).ends_with(&line("said under the account")) && read(&gate).ends_with(&line("said by hand on the gate")));
        // … and the chat goes back to the gate: the last run's record is what the engine goes on from there, the other is not lost
        let was = read(&gate);
        assert_eq!(h.bring(&h.gate).unwrap().place, Some(gate.clone()));
        assert!(same_file(&gate, &one) && read(&gate).ends_with(&line("said under the account")));
        assert_eq!(names(gate.parent().unwrap()), [format!("{ID}.jsonl"), "aside".to_string()]);
        let kept = std::fs::read_dir(gate.parent().unwrap()).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "aside")).unwrap();
        assert_eq!(read(&kept), was);
        assert!(crate::import::scan_claude(&h.gate, &Default::default()).is_empty(), "no chat is made of it");
    }

    /// The record that takes the place of another cannot be put there — a full disk in life; a folder in its place here, which is neither linked nor
    /// copied —: the one that was there is there still, under its name, and nothing is left beside it.
    #[test]
    fn a_record_leaves_its_name_only_when_the_other_is_there() {
        let h = Home::new();
        let at = h.at(&h.gate);
        write(&at, &line("said on the gate"));
        std::fs::create_dir_all(h.dir.join("no-file")).unwrap();
        assert!(settle(&h.dir.join("no-file"), &at).is_err());
        assert_eq!((read(&at), names(at.parent().unwrap())), (line("said on the gate"), vec![format!("{ID}.jsonl")]));
    }

    /// Of two records of one id under a sign-in the CLI reads the one in the folder of its working directory, and none when neither is there
    /// (probed): that is where the one to go on with is put. The folder is named by the directory a link leads to.
    #[test]
    fn of_several_names_under_one_sign_in_the_one_the_cli_reads_has_the_chat() {
        let h = Home::new();
        let link = h.dir.join("link");
        std::os::unix::fs::symlink(&h.cwd, &link).unwrap();
        let in_folder = |config: &Path, f: &str| config.join("projects").join(f).join(format!("{ID}.jsonl"));
        // one alone is found wherever it is
        write(&in_folder(&h.gate, "-elsewhere"), &line("one"));
        assert_eq!(h.bring(&h.gate).unwrap().place, Some(in_folder(&h.gate, "-elsewhere")));
        assert_eq!(find_claude(&h.dir, &h.gate, ID), Some(in_folder(&h.gate, "-elsewhere")));
        write(&in_folder(&h.gate, "-another"), &(line("one") + &line("two")));
        let seen = bring_claude(&h.dir, &h.gate, &link.to_string_lossy(), ID, None, false).unwrap();
        assert_eq!((seen.place.as_deref(), read(&h.at(&h.gate))), (Some(h.at(&h.gate).as_path()), line("one") + &line("two")));
        // … and one that is there already is the chat's while no other sign-in has it, whatever lies in the other folders
        let words = line("one") + &line("two") + &line("elsewhere");
        std::fs::remove_file(in_folder(&h.gate, "-another")).unwrap();
        write(&in_folder(&h.gate, "-another"), &words);
        assert_eq!((h.bring(&h.gate).unwrap().place, read(&h.at(&h.gate))), (Some(h.at(&h.gate)), line("one") + &line("two")));
        // brought to another sign-in, it goes into a folder of the name the CLI gave it
        for f in ["-another", "-elsewhere"] { std::fs::remove_file(in_folder(&h.gate, f)).unwrap(); }
        std::fs::rename(h.at(&h.gate), { let to = in_folder(&h.gate, "-long-path-cut-1x2y3z"); std::fs::create_dir_all(to.parent().unwrap()).unwrap(); to }).unwrap();
        assert_eq!(h.bring(&h.one).unwrap().place, Some(in_folder(&h.one, "-long-path-cut-1x2y3z")));
    }

    /// A process ended a moment after the first message leaves a file with a line of the CLI's own and no word of the chat: neither `--resume` nor
    /// `--session-id` takes it (probed). It is no record: it goes out of the way of a new conversation, and never takes a real one's place.
    #[test]
    fn a_file_without_a_message_is_no_record_and_stands_in_nobodys_way() {
        let h = Home::new();
        let own = "{\"type\":\"api-request-route\",\"credential\":\"token\"}\n";
        for text in ["", own, &format!("{own}{{\"type\":\"user\",\"mess")] {
            write(&h.at(&h.gate), text);
            assert_eq!(h.bring(&h.gate), Some(Brought::default()), "{text:?}");
            assert!(!h.at(&h.gate).exists());
        }
        write(&h.at(&h.one), &(own.to_string() + &line("one")));
        write(&h.at(&h.gate), own);
        assert_eq!(h.bring(&h.gate).unwrap().place, Some(h.at(&h.gate)));
        assert!(same_file(&h.at(&h.gate), &h.at(&h.one)));
        // a long file is not judged by its beginning, nor one that does not read by what it may hold
        write(&h.at(&h.two), &"{\"type\":\"attachment\"}\n".repeat(5000));
        assert!(said(&h.at(&h.two)));
        // the folders of a sign-in that do not read are no proof that the record is gone
        std::fs::remove_dir_all(&h.gate).unwrap(); std::fs::remove_dir_all(h.one.join("projects")).unwrap(); std::fs::remove_dir_all(h.two.join("projects")).unwrap();
        assert_eq!(h.bring(&h.gate), Some(Brought::default()));
        std::os::unix::fs::symlink(h.one.join("projects"), h.one.join("projects")).unwrap();
        assert_eq!(h.bring(&h.gate), None);
        assert_eq!(h.bring(&h.one), None);
    }

    /// A chat that has only been talked with — nothing was asked of its agent aloud — has a record like any other: the CLI resumes it (probed), so it
    /// stays where it is, and goes with the chat to another sign-in. (It used to go aside, and the next talk was refused: the engine "does not know
    /// this chat".)
    #[test]
    fn a_record_of_a_talk_alone_is_a_record() {
        let h = Home::new();
        let talk = "{\"type\":\"session-owner\"}\n{\"type\":\"system\",\"subtype\":\"voice_call_talk\",\"content\":\"[TALK FROM A VOICE CALL - NOT USER INPUT]\\nUser (voice): yes\",\"origin\":{\"kind\":\"voice-call\"}}\n";
        write(&h.at(&h.one), talk);
        assert_eq!(h.bring(&h.one), Some(Brought { place: Some(h.at(&h.one)), several: false, left: None }));
        assert_eq!(h.bring(&h.two), Some(Brought { place: Some(h.at(&h.two)), several: true, left: None }));
        assert!(read(&h.at(&h.one)) == talk && same_file(&h.at(&h.one), &h.at(&h.two)));
        // (another line of the system's is no word of the chat)
        std::fs::remove_file(h.at(&h.one)).unwrap(); std::fs::remove_file(h.at(&h.two)).unwrap();
        write(&h.at(&h.one), "{\"type\":\"system\",\"subtype\":\"informational\"}\n");
        assert_eq!(h.bring(&h.one), Some(Brought::default()));
    }

    /// Two chats that go on under one id of the engine each keep a record of their own: what one writes is not the other's. What is here is the
    /// chat's, however much longer another's is.
    #[test]
    fn a_record_another_chat_goes_on_with_is_copied_and_never_linked() {
        let h = Home::new();
        write(&h.at(&h.gate), &line("one"));
        write(&h.at(&h.gate).with_extension("").join("subagents/a.jsonl"), "sub");
        let shared = || bring_claude(&h.dir, &h.one, &h.cwd, ID, None, true).unwrap();
        assert_eq!(shared().place, Some(h.at(&h.one)));
        append(&h.at(&h.gate), &line("two"));
        append(&h.at(&h.gate).with_extension("").join("subagents/a.jsonl"), " more");
        assert_eq!((read(&h.at(&h.one)), read(&h.at(&h.one).with_extension("").join("subagents/a.jsonl"))), (line("one"), "sub".to_string()));
        assert_eq!((shared().place, read(&h.at(&h.one))), (Some(h.at(&h.one)), line("one")));
    }

    /// Where the chat's own record names a place no sign-in has (a conversation brought in from a directory that is no more in use), the record is
    /// brought from there. A record that cannot be brought is told so, and what is here is not lost for it.
    #[test]
    fn a_pinned_place_counts_and_a_record_that_cannot_be_brought_is_told() {
        let h = Home::new();
        let old = h.dir.join("old/projects/-w").join(format!("{ID}.jsonl"));
        write(&old, &line("one"));
        assert_eq!(h.bring(&h.one), Some(Brought::default()));
        let b = bring_claude(&h.dir, &h.one, &h.cwd, ID, Some(&old), false).unwrap();
        assert_eq!((b.place.clone(), b.several), (Some(h.one.join("projects/-w").join(format!("{ID}.jsonl"))), true));
        // a file in the place of a folder: neither a link nor a copy goes there
        write(&h.at(&h.gate), &(line("one") + &line("two")));
        std::fs::remove_dir_all(h.two.join("projects")).ok();
        std::fs::create_dir_all(h.two.join("projects")).unwrap();
        std::fs::write(h.two.join("projects").join(h.at(&h.gate).parent().unwrap().file_name().unwrap()), "").unwrap();
        let b = h.bring(&h.two).unwrap();
        assert!(b.place.is_none() && b.several && b.left.is_some(), "{b:?}");
    }

    /// Where the system refuses the link the file is copied (a file of another user's here: `fs.protected_hardlinks`; another disk in life).
    #[test]
    fn a_link_refused_is_a_copy() {
        let h = Home::new();
        let foreign = Path::new("/usr/lib/os-release");
        if !foreign.is_file() { return }
        let refused = std::fs::hard_link(foreign, h.dir.join("try")).is_err();
        let to = h.dir.join("a/b.txt");
        put(foreign, &to, true).unwrap();
        assert_eq!((std::fs::read(&to).unwrap() == std::fs::read(foreign).unwrap(), same_file(foreign, &to), names(to.parent().unwrap())), (true, !refused, vec!["b.txt".to_string()]));
    }

    /// One look gives the ids of all that is kept, under whichever sign-in and in whichever folder: Claude Code's records and Codex's threads, and
    /// neither what lies beside a record nor a thread that is packed (nothing is read from it).
    #[test]
    fn one_look_tells_every_record_there_is() {
        const OTHER: &str = "5f0c0f7e-0000-4000-8000-0000000000a2";
        const PACKED: &str = "01a0bbf2-7462-7242-b286-fd9576385099";
        let h = Home::new();
        let kept = || kept_ids(&h.dir, &h.gate, &h.dir.join(".codex"));
        assert!(kept().is_empty());
        write(&h.at(&h.gate), &line("one"));
        write(&h.at(&h.gate).with_file_name("5f0c0f7e-0000-4000-8000-0000000000a3.jsonl.0f.aside"), "kept");
        write(&h.at(&h.gate).with_extension("").join("subagents/a.jsonl"), "sub");
        write(&h.two.join("projects/-elsewhere").join(format!("{OTHER}.jsonl")), &line("two"));
        write(&h.one.join(format!("sessions/2026/12/25/rollout-2026-12-25T10-00-00-{TID}.jsonl")), "three\n");
        write(&h.one.join(format!("sessions/2026/12/25/rollout-2026-12-25T10-00-00-{PACKED}.jsonl.zst")), "packed");
        assert_eq!(kept(), HashSet::from([ID, OTHER, TID].map(str::to_string)));
    }

    /// The chat is deleted: its record is in no directory any more, with its results and all that was kept beside it. Not another's, and nothing at
    /// all by a name that is no id.
    #[test]
    fn a_deleted_chat_leaves_its_record_nowhere() {
        const OTHER: &str = "5f0c0f7e-0000-4000-8000-0000000000a2";
        let h = Home::new();
        let env = |c: &Path| HashMap::from([("CLAUDE_CONFIG_DIR".to_string(), c.to_string_lossy().into_owned())]);
        let away = h.dir.join("own-config");
        for c in [&h.gate, &h.one, &away] {
            let f = h.at(c);
            write(&f, &line("one"));
            write(&f.with_file_name(format!("{ID}.jsonl.0f.aside")), "kept");
            write(&f.with_file_name(format!("{ID}.jsonl.0f.tmp")), "cut short");
            write(&f.with_extension("").join("tool-results/x.txt"), "out");
            write(&f.with_file_name(format!("{OTHER}.jsonl")), &line("another"));
        }
        for bad in ["", ".", "../x", "5f0c0f7e"] { forget_claude(&h.dir, &env(&away), bad); }
        assert_eq!(names(h.at(&h.gate).parent().unwrap()).len(), 5);
        forget_claude(&h.dir, &env(&away), ID);
        for c in [&h.gate, &h.one, &away] { assert_eq!(names(h.at(c).parent().unwrap()), [format!("{OTHER}.jsonl")]); }
    }

    /// A thread of Codex goes there and back: the newest of each of its files is where the next process looks — the copy of before is not what it
    /// resumes on —, the second file it went on in after a revert with the first. What the chat's own record names keeps its name.
    #[test]
    fn a_thread_of_codex_is_brought_whole_and_never_from_an_old_copy() {
        let h = Home::new();
        let env = |c: Option<&Path>| c.map(|c| HashMap::from([("CODEX_HOME".to_string(), c.to_string_lossy().into_owned())])).unwrap_or_default();
        let gate = h.dir.join(".codex");
        let first = format!("sessions/2026/12/25/rollout-2026-12-25T10-00-00-{TID}.jsonl");
        let second = format!("sessions/2026/12/26/rollout-2026-12-26T10-00-00-{TID}_01a0bbf2-7462-7242-b286-fd9576385099.jsonl");
        let bring = |c: Option<&Path>, pinned: Option<&Path>| bring_codex(&h.dir, &env(c), TID, pinned, false);
        assert_eq!(bring(None, None), Brought::default());
        write(&gate.join(&first), "one\n");
        assert_eq!(bring(None, None), Brought { place: Some(gate.join(&first)), several: false, left: None });
        // to the account and on there; its old copy (the adapter of before copied) stays behind on the gate
        std::fs::create_dir_all(h.one.join("sessions/2026/12/25")).unwrap();
        std::fs::copy(gate.join(&first), h.one.join(&first)).unwrap();
        append(&h.one.join(&first), "two\n");
        write(&h.one.join(&second), "three\n");
        let b = bring(None, None);
        assert_eq!((b.place, b.several, read(&gate.join(&first)), read(&gate.join(&second))), (Some(gate.join(&first)), true, "one\ntwo\n".to_string(), "three\n".to_string()));
        append(&gate.join(&second), "four\n");
        assert_eq!(bring(Some(&h.two), Some(&gate.join(&second))).place, Some(h.two.join(&second)));
        assert_eq!((read(&h.two.join(&first)), read(&h.two.join(&second))), ("one\ntwo\n".to_string(), "three\nfour\n".to_string()));
        // another thread is none of it
        assert!(thread_files(&gate, "01a0bbf2-7462-7242-b286-fd9576385099").is_empty(), "a file's own id is no thread");
        forget_codex(&h.dir, &env(Some(&h.two)), TID);
        for c in [&gate, &h.one, &h.two] { assert!(thread_files(c, TID).is_empty()); }
    }

    /// Codex packs a thread left cold, under the time it had, and reads the plain file where both are: a packed one that is the newer comes with
    /// the plain one of before out of its way; one that is not does not stand in for what was said since.
    #[test]
    fn a_packed_thread_is_brought_when_it_is_the_newer() {
        let h = Home::new();
        let none = HashMap::new();
        let (gate, rel) = (h.dir.join(".codex"), format!("sessions/2026/12/25/rollout-2026-12-25T10-00-00-{TID}.jsonl"));
        let packed = |c: &Path| c.join(format!("{rel}.zst"));
        write(&packed(&h.one), "packed");
        write(&gate.join(&rel), "one\n");
        aged(&gate.join(&rel), 600);
        assert_eq!(bring_codex(&h.dir, &none, TID, None, false).place, Some(packed(&gate)));
        assert_eq!(names(gate.join(&rel).parent().unwrap()), ["aside".to_string(), packed(&gate).file_name().unwrap().to_string_lossy().into_owned()]);
        // the chat went on here since: what is packed there is older
        write(&gate.join(&rel), "one\ntwo\n");
        aged(&packed(&h.one), 600);
        assert_eq!(bring_codex(&h.dir, &none, TID, None, false).place, Some(gate.join(&rel)));
        // … and one Codex has only begun to pack is not the thread, however new
        write(&packed(&h.two), "");
        assert_eq!(bring_codex(&h.dir, &none, TID, None, false).place, Some(gate.join(&rel)));
        // a thread no other directory has is Codex's own business, both forms of it
        for c in [&h.one, &h.two] { std::fs::remove_dir_all(c.join("sessions")).unwrap(); }
        aged(&gate.join(&rel), 900);
        assert_eq!((bring_codex(&h.dir, &none, TID, None, false).place, read(&gate.join(&rel))), (Some(gate.join(&rel)), "one\ntwo\n".to_string()));
        // two chats on one thread: neither gets the other's file
        aged(&gate.join(&rel), 0);
        assert_eq!(bring_codex(&h.dir, &HashMap::from([("CODEX_HOME".to_string(), h.one.to_string_lossy().into_owned())]), TID, None, true).place, Some(h.one.join(&rel)));
        assert!(!same_file(&gate.join(&rel), &h.one.join(&rel)));
        // the packed one cannot be put here — a full disk in life; a name too long for the one it is made under here —: the plain one stands where it was
        let h = Home::new();
        let rel = format!("sessions/2026/12/25/rollout-{}-{TID}.jsonl", "2".repeat(216 - "rollout--.jsonl".len() - TID.len()));
        let gate = h.dir.join(".codex").join(&rel);
        write(&h.one.join(format!("{rel}.zst")), "packed");
        write(&gate, "one\n");
        aged(&gate, 600);
        let b = bring_codex(&h.dir, &none, TID, None, false);
        assert_eq!((b.place, b.left.is_some(), read(&gate)), (Some(gate), true, "one\n".to_string()));
    }
}
