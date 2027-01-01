//! The session journal on disk — `events.jsonl`, one JSON event per line, each with its `seq` — and what agentd keeps of
//! it in memory.
//!
//! The events themselves are not kept. What stays is an index — one entry per line: the event's `seq`, where the line
//! starts, how long it is, and what the scans choose lines by (the kind of the event, whether it is a subagent's, whether
//! it carries a uuid or tool results) — a summary for the session list (`Summary`), and the lines this process has
//! appended lately (`TAIL_MAX_EVENTS`, `TAIL_MAX_BYTES`). Everything else is read from the file by the index: a page of
//! the feed, the events a device has missed, one event by its number — only the lines asked for; a search, an export, a
//! comparison with the provider journal — line by line, with one event in memory at a time. A journal of 400 MB used to
//! take 1.2 GB of heap; now it takes 24 bytes per event.
//!
//! Numbers have gaps (a cleanup drops events and keeps the numbering of the rest), so a number is looked up in the index
//! and is never taken for a position.
//!
//! Reading does not hold the session's journal lock. Under the lock a reader takes the index entries it needs and a
//! handle of the file (`Lines`), and reads after the lock is released — a search or an export holds up neither the events
//! that keep arriving nor the session list. Two rules kept here make it safe: a line gets its index entry only after it
//! has been written whole, with one `write`; and whatever rewrites the journal (a cleanup, a message edit, a rebuild)
//! writes a new file and renames it over the old one, so a handle taken earlier keeps reading the very file its offsets
//! belong to.
use anyhow::{anyhow, bail, Context, Result};
use bytes::Bytes;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::enginemove::is_divider;
use crate::session::{count_from, now_ms, seq_of, Surplus};

/// The lines appended lately that stay in memory as they were written: what a device asks for right after an event —
/// the events it missed while reconnecting, the last page of the feed — is answered without the disk. The page of the
/// feed is 300 events (`PAGE` in the client); 512 covers it together with what arrives while the page is on its way. The
/// bytes are bounded as well, because one tool result may weigh megabytes: 2 MiB is those 512 events at the 4 KB an
/// event takes on average in the journals measured. Only appends fill the tail — a journal just opened has none: the
/// last page of an idle conversation costs one read of the file whenever it is asked for, while its lines kept in
/// memory would cost every conversation of the workspace the whole time.
pub(crate) const TAIL_MAX_EVENTS: usize = 512;
pub(crate) const TAIL_MAX_BYTES: usize = 2 * 1024 * 1024;
/// How much of the file one read takes; a longer line is read alone.
const READ_CHUNK: usize = 1024 * 1024;
/// How much of what a device has missed one step of the replay takes (`Journal::replay_next`).
const REPLAY_EVENTS: usize = 256;
const REPLAY_BYTES: usize = 1024 * 1024;

const FILE: &str = "events.jsonl";
const TMP: &str = "events.jsonl.tmp";
/// The journal as it was before the second copies were dropped from it (`Journal::dedupe`), kept for two weeks.
pub(crate) const DEDUPE_BACKUP: &str = "events.jsonl.pre-dedupe";

/// The kinds of events the scans choose lines by. `Engine` — the divider of a change of engine (enginemove.rs): what stands before it was said
/// to another engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kind { Other, User, Assistant, ToolResult, Result, Engine, Talk }

/// the line has no `seq` (nothing agentd writes, but a line is a line)
const NO_SEQ: u8 = 1;
/// `parent_tool_use_id` is there and is not null: an event of a subagent
const SUB: u8 = 2;
/// `uuid` is a string
const UUID: u8 = 4;
/// the event carries results of tool calls (`tool_result` blocks that name their call)
const RESULTS: u8 = 8;
/// an engine's own count of the money begins anew at the line (session.rs `count_from`)
const COUNTS: u8 = 16;
/// from the line on the engine's own conversation has another part of the talk: it was given a retelling, was compacted, or is a new one
/// (botmem.rs `recap_source`)
const HAS: u8 = 32;

/// One line of the journal: where it is, and what tells whether a scan needs to read it at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    /// 0 when the line has no number (`NO_SEQ`) — the way the feed has always counted such a line
    seq: u64,
    off: u64,
    /// without the line feed
    len: u32,
    pub(crate) kind: Kind,
    flags: u8,
}

impl Entry {
    fn of(ev: &Value, off: u64, len: u32) -> Self {
        let seq = seq_of(ev);
        let kind = match ev.get("kind").and_then(|k| k.as_str()) { Some("user") => Kind::User, Some("assistant") => Kind::Assistant, Some("tool_result") => Kind::ToolResult, Some("result") => Kind::Result, Some("system") if is_divider(ev) => Kind::Engine, Some("voice_talk") => Kind::Talk, _ => Kind::Other };
        let mut flags = 0;
        if seq.is_none() { flags |= NO_SEQ; }
        if ev.get("parent_tool_use_id").map(|p| !p.is_null()).unwrap_or(false) { flags |= SUB; }
        if ev.get("uuid").and_then(|u| u.as_str()).is_some() { flags |= UUID; }
        let names_a_call = |b: &Value| b.get("type").and_then(|t| t.as_str()) == Some("tool_result") && b.get("tool_use_id").and_then(|i| i.as_str()).is_some();
        if ev.get("content").and_then(|c| c.as_array()).map(|a| a.iter().any(names_a_call)).unwrap_or(false) { flags |= RESULTS; }
        if count_from(ev).is_some() { flags |= COUNTS; }
        if matches!(ev.get("subtype").and_then(|s| s.as_str()), Some("recap_sent" | "compact_boundary" | "thread_restarted")) || ev.get("loaded").and_then(|l| l.as_bool()) == Some(false) { flags |= HAS; }
        Self { seq: seq.unwrap_or(0), off, len, kind, flags }
    }

    /// The event's number, if it has one.
    pub(crate) fn seq(&self) -> Option<u64> { (self.flags & NO_SEQ == 0).then_some(self.seq) }
    /// The number as the feed counts it: a line without one is before everything.
    pub(crate) fn seq_or_0(&self) -> u64 { self.seq }
    /// How many bytes its line is.
    pub(crate) fn size(&self) -> u32 { self.len }
    pub(crate) fn is_sub(&self) -> bool { self.flags & SUB != 0 }
    pub(crate) fn has_uuid(&self) -> bool { self.flags & UUID != 0 }
    pub(crate) fn has_results(&self) -> bool { self.flags & RESULTS != 0 }
    pub(crate) fn counts_anew(&self) -> bool { self.flags & COUNTS != 0 }
    pub(crate) fn changes_what_it_has(&self) -> bool { self.flags & HAS != 0 }
}

/// What the session list and the restart need of a journal, without reading it: kept up to date by every line that gets
/// into the index — at the start, on an append, on a rewrite.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Summary {
    /// `ts` of the last event, ms (None — it has none)
    pub(crate) last_ts: Option<u64>,
    /// `status` of the last `status` event
    pub(crate) last_status: Option<String>,
    /// what the last `spawn` or `exit` says: a process of ours was started (true) or has ended (false)
    pub(crate) last_run: Option<bool>,
    /// where in the index the last `user` event and the last `initialized` event are — the second is what the engine said of itself: none
    /// from before the last change of engine
    last_user: Option<usize>,
    last_init: Option<usize>,
    /// the number of the last divider of a change of engine (`Kind::Engine`); None — the chat has had one engine
    pub(crate) divider: Option<u64>,
    /// the last turn has no end: its process went in the middle of it, or the adapter did with it, and nothing has been said since (retell.rs
    /// `CUT`). A talk brought in from an engine's own record has no ends at all, and says nothing of one
    pub(crate) cut: bool,
    /// … by a restart of the adapter, in the middle of a turn that was at work: not by the owner's stop, nor by the process going by itself (session.rs `Info.cut_by`)
    pub(crate) by_restart: bool,
    /// … by these: something has been said or done since the last end of a turn; the process it would be of is gone
    undone: bool,
    away: bool,
    /// how many answers the chat has had
    pub(crate) answers: Answers,
}

/// The answers a chat has had: the turns that ended with words for the owner, or with an error (session.rs `status_step_of` says which) — how many, and the number and the
/// time (ms) of the line of the last one. The line that ends one carries its count (`answers`), so the count lasts as long as the journal and goes where it goes. It only grows:
/// a cut of the journal takes the lines away, and the line that tells of the cut carries the count on (`Journal::carried`).
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub(crate) struct Answers { pub(crate) n: u64, pub(crate) seq: u64, pub(crate) at: u64 }

impl Summary {
    fn note(&mut self, ev: &Value, at: usize) {
        self.last_ts = ev.get("ts").and_then(|t| t.as_u64());
        self.note_turn(ev);
        if let Some(n) = ev.get("answers").and_then(|n| n.as_u64()).filter(|n| *n > self.answers.n) {
            let ends = ev.get("kind").and_then(|k| k.as_str()) != Some("history_truncated");
            self.answers = if ends { Answers { n, seq: seq_of(ev).unwrap_or(0), at: self.last_ts.unwrap_or(0) } } else { Answers { n, ..self.answers } };
        }
        match ev.get("kind").and_then(|k| k.as_str()) {
            Some("status") => self.last_status = ev.get("status").and_then(|s| s.as_str()).map(str::to_string),
            Some("spawn") => self.last_run = Some(true),
            Some("exit") => self.last_run = Some(false),
            Some("user") => self.last_user = Some(at),
            Some("initialized") => self.last_init = Some(at),
            Some("system") if is_divider(ev) => { self.last_init = None; self.divider = seq_of(ev); }
            _ => {}
        }
    }

    /// Whether the last turn has its end (`cut`). (Before the first start of ours a talk is one brought in from the disk: that start cuts nothing.)
    fn note_turn(&mut self, ev: &Value) {
        let (kind, sub) = (ev.get("kind").and_then(|k| k.as_str()).unwrap_or(""), ev.get("parent_tool_use_id").is_some_and(|p| !p.is_null()));
        let over = kind == "exit" || (kind == "system" && ev.get("subtype").and_then(|s| s.as_str()) == Some("agentd_restart"));
        match kind {
            "user" | "assistant" | "tool_result" if !sub => (self.cut, self.by_restart, self.undone) = (false, false, !self.away),
            "result" => (self.cut, self.by_restart, self.undone) = (false, false, false),
            "spawn" => (self.cut, self.undone, self.away) = (self.cut || self.undone && self.last_run.is_some(), false, false),
            _ if over => {
                // (… or the subagents that worked beside a turn that was over: the adapter's own word, session.rs `resume_live`)
                self.by_restart |= kind == "system" && (self.at_work() || ev.pointer("/data/helpers") == Some(&json!(true)));
                (self.cut, self.undone, self.away) = (self.cut || self.undone, false, true);
            }
            _ => {}
        }
    }

    /// Whether the chat is in the middle of a turn, by its journal: one is not over, and the chat was not at rest when it was last heard of.
    pub(crate) fn at_work(&self) -> bool { self.undone && self.last_status.as_deref() != Some("idle") }
}

/// What is known of a file: an entry per line, in the order of the file, and the summary of them.
#[derive(Default)]
struct Index {
    entries: Vec<Entry>,
    /// a number smaller than the one before it has been seen: nothing agentd writes, but then the numbers are searched
    /// one by one instead of by halving
    unsorted: bool,
    sum: Summary,
    /// how many bytes of the file are accounted for: where the next line starts
    end: u64,
}

impl Index {
    fn note(&mut self, ev: &Value, off: u64, len: u32) {
        let e = Entry::of(ev, off, len);
        if self.entries.last().map(|last| e.seq < last.seq).unwrap_or(false) { self.unsorted = true; }
        self.sum.note(ev, self.entries.len());
        self.entries.push(e);
    }

    /// Where the events after `since` begin — when the numbers only grow.
    fn first_after(&self, since: u64) -> usize { self.entries.partition_point(|e| e.seq <= since) }
}

/// A file read from a position of its own: the handle's cursor belongs to the appends.
struct At<'a> { file: &'a File, pos: u64 }

impl Read for At<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read_at(buf, self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}

/// One pass over the file: the index of its lines and their summary; `each` sees every event in order. One event is in
/// memory at a time. A line that is not JSON is left out, as it always was.
fn scan(file: &File, each: &mut dyn FnMut(&Value)) -> std::io::Result<Index> {
    let mut idx = Index::default();
    let mut lines = BufReader::with_capacity(256 * 1024, At { file, pos: 0 });
    let mut line: Vec<u8> = Vec::new();
    loop {
        line.clear();
        let n = lines.read_until(b'\n', &mut line)?;
        if n == 0 { break }
        let body = line.strip_suffix(b"\n").unwrap_or(&line);
        if let (Ok(ev), Ok(len)) = (serde_json::from_slice::<Value>(body), u32::try_from(body.len())) {
            each(&ev);
            idx.note(&ev, idx.end, len);
        }
        idx.end += n as u64;
    }
    idx.entries.shrink_to_fit();
    Ok(idx)
}

pub(crate) struct Journal {
    pub(crate) seq: u64,
    /// The file, for the appends and for reading. A reader outside the lock holds a clone of its own; every rewrite
    /// makes a new file, so a clone always reads the file its offsets belong to.
    file: Arc<File>,
    path: PathBuf,
    idx: Index,
    /// The last lines appended by this process, without the line feed: the lines of the last `tail.len()` entries of
    /// the index.
    tail: VecDeque<Bytes>,
    tail_bytes: usize,
    /// Grows with every rewrite of the file: positions taken before it mean nothing after.
    gen: u64,
    /// how many answers there were before a cut took lines of theirs away: the line that tells of the cut carries it on (`Answers`)
    carried: u64,
    /// how many times the index had to be built anew because the file did not hold what it said (`reload`)
    reloads: u64,
    /// the last write failed — said once, not for every event
    failing: bool,
}

impl Journal {
    #[cfg(test)]
    pub(crate) fn open(dir: &PathBuf) -> Result<Self> { Self::open_with(dir, &mut |_| {}) }

    /// Open the journal: one pass over the file builds the index and the summary; `each` sees every event of that pass
    /// in order (what a session restores from its journal is restored there, without a pass of its own).
    pub(crate) fn open_with(dir: &PathBuf, each: &mut dyn FnMut(&Value)) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(FILE);
        let file = OpenOptions::new().create(true).read(true).append(true).open(&path)?;
        let idx = scan(&file, each).with_context(|| said!("reading {}", path.display()))?;
        let seq = idx.entries.last().map(|e| e.seq).unwrap_or(0);
        Ok(Self { seq, file: Arc::new(file), path, idx, tail: VecDeque::new(), tail_bytes: 0, gen: 0, carried: 0, reloads: 0, failing: false })
    }

    /// Start the journal over (rebuilding a picked-up conversation with a new parser).
    pub(crate) fn reset(&mut self, dir: &PathBuf) -> Result<()> {
        let none = Lines { file: self.file.clone(), items: Vec::new() };
        self.rewrite(dir, &none, false, &mut |_, ev| Some(ev))?;
        self.seq = 0;
        Ok(())
    }

    /// Keep events up to and including `keep_seq` (message edit); numbering continues, the file is rewritten.
    pub(crate) fn truncate(&mut self, dir: &PathBuf, keep_seq: u64) -> Result<()> {
        let kept = self.pick(|e| e.seq_or_0() <= keep_seq);
        let had = self.idx.sum.answers.n;
        self.rewrite(dir, &kept, false, &mut |_, ev| Some(ev))?;
        self.carried = self.carried.max(had);
        Ok(())
    }

    /// Drop what the journal should not hold (`surplus`) and rewrite the file; the numbering of what stays does not change.
    /// The numbering continues from the last event and must not go back, so when the last event is to go, its place stays —
    /// as a `blank`, which nothing shows. Returns how many were dropped. (A session does the same in two halves: it finds
    /// the surplus in the pass that opens the journal, and hands it to `drop_surplus`.)
    #[cfg(test)]
    pub(crate) fn dedupe(&mut self, dir: &PathBuf) -> Result<usize> {
        let mut scan = crate::session::SurplusScan::default();
        self.all().each(|_, ev| { scan.note(&ev); true })?;
        self.drop_surplus(dir, &scan.finish("claude"), &mut |_| {})
    }

    /// The rewrite of `dedupe` for a `drop` already found (the session finds it in the pass that opens the journal).
    /// `each` sees every event that stays, in order.
    pub(crate) fn drop_surplus(&mut self, dir: &PathBuf, drop: &Surplus, each: &mut dyn FnMut(&Value)) -> Result<usize> {
        if drop.is_empty() { return Ok(0) }
        let all = self.all();
        let last = all.len().saturating_sub(1);
        // the journal as it was stays next to the new one for two weeks (a hard link: no copy, no extra space until then)
        self.rewrite(dir, &all, true, &mut |i, e| {
            let kept = if !seq_of(&e).map(|s| drop.has(s)).unwrap_or(false) { Some(e) } else { (i == last).then(|| json!({ "seq": e.get("seq"), "ts": e.get("ts"), "kind": "blank" })) };
            if let Some(k) = &kept { each(k); }
            kept
        })?;
        Ok(drop.len())
    }

    /// Write the events of `lines` — each through `keep`, which may change an event or leave it out — as the new file of
    /// the journal, and go on with that file. One event is in memory at a time. The new file is written next to the old
    /// one and renamed over it: a stop in the middle must not leave half a journal, and whoever is reading the old file
    /// (`Lines`) reads it to the end. If anything fails the journal stays as it was — the file and what is known of it.
    fn rewrite(&mut self, dir: &PathBuf, lines: &Lines, backup: bool, keep: &mut dyn FnMut(usize, Value) -> Option<Value>) -> Result<()> {
        let (path, tmp) = (dir.join(FILE), dir.join(TMP));
        let _ = std::fs::remove_file(&tmp);
        // the handle the journal goes on with is the one the file is written through: no reopening after the rename
        let file = OpenOptions::new().create_new(true).read(true).append(true).open(&tmp)?;
        let mut idx = Index::default();
        let written = (|| -> Result<()> {
            let mut out = BufWriter::with_capacity(256 * 1024, &file);
            let mut failed: Option<anyhow::Error> = None;
            lines.each(|i, ev| {
                let Some(ev) = keep(i, ev) else { return true };
                let step = (|| -> Result<u32> {
                    let line = serde_json::to_vec(&ev)?;
                    let len = u32::try_from(line.len()).map_err(|_| anyhow!(said!("event {:?} is longer than 4 GiB", seq_of(&ev))))?;
                    out.write_all(&line)?;
                    out.write_all(b"\n")?;
                    Ok(len)
                })();
                match step {
                    Ok(len) => { idx.note(&ev, idx.end, len); idx.end += len as u64 + 1; true }
                    Err(e) => { failed = Some(e); false }
                }
            })?;
            if let Some(e) = failed { return Err(e) }
            out.flush()?;
            Ok(())
        })();
        if let Err(e) = written { let _ = std::fs::remove_file(&tmp); return Err(e) }
        if backup { let bak = dir.join(DEDUPE_BACKUP); if !bak.exists() { let _ = std::fs::hard_link(&path, &bak); } }
        if let Err(e) = std::fs::rename(&tmp, &path) { let _ = std::fs::remove_file(&tmp); return Err(e.into()) }
        idx.entries.shrink_to_fit();
        self.file = Arc::new(file);
        self.path = path;
        self.idx = idx;
        self.tail.clear();
        self.tail_bytes = 0;
        self.gen += 1;
        Ok(())
    }

    /// Read the file anew: the index is only a description of the file, and when the two disagree (somebody else has
    /// changed the file) the file is right — it is what a restart would find. The numbering does not go back.
    pub(crate) fn reload(&mut self) -> Result<()> {
        let idx = scan(&self.file, &mut |_| {}).with_context(|| said!("reading {}", self.path.display()))?;
        self.seq = self.seq.max(idx.entries.last().map(|e| e.seq).unwrap_or(0));
        self.idx = idx;
        self.tail.clear();
        self.tail_bytes = 0;
        self.gen += 1;
        self.reloads += 1;
        tracing::warn!("journal {}: the index was built anew from the file — events: {}, bytes: {} (times since the start: {})", self.path.display(), self.idx.entries.len(), self.idx.end, self.reloads);
        Ok(())
    }

    /// How many times the journal has been read anew (`reload`): never, unless somebody else changes the file.
    #[cfg(test)]
    pub(crate) fn reloads(&self) -> u64 { self.reloads }

    /// Remove the pre-cleanup copy of the journal once it is two weeks old (by the time the link was made).
    pub(crate) fn drop_old_backup(dir: &PathBuf) {
        use std::os::unix::fs::MetadataExt;
        let bak = dir.join(DEDUPE_BACKUP);
        let Ok(md) = std::fs::metadata(&bak) else { return };
        if (now_ms() / 1000).saturating_sub(md.ctime().max(0) as u64) > 14 * 24 * 3600 { let _ = std::fs::remove_file(&bak); }
    }

    /// The line of the feed that ends an answer: it carries the count of them (`Answers`).
    pub(crate) fn append_answer(&mut self, mut ev: Value) -> Value {
        ev["answers"] = json!(self.idx.sum.answers.n.max(self.carried) + 1);
        self.append(ev)
    }

    pub(crate) fn append(&mut self, mut ev: Value) -> Value {
        if self.carried > self.idx.sum.answers.n && ev.get("kind").and_then(|k| k.as_str()) == Some("history_truncated") { ev["answers"] = json!(self.carried); }
        self.seq += 1;
        ev["seq"] = json!(self.seq);
        // events picked up from the provider journal come with their own time
        if ev.get("ts").and_then(|t| t.as_u64()).is_none() { ev["ts"] = json!(now_ms()); }
        self.write(&ev);
        ev
    }

    /// The line of an event into the file — with one `write`, so that nobody ever reads half of it — and only then into
    /// the index. Nothing is synced to the disk, as before: the line is as durable as the page cache.
    fn write(&mut self, ev: &Value) {
        let Ok(mut line) = serde_json::to_vec(ev) else { return };
        let Ok(len) = u32::try_from(line.len()) else { tracing::warn!("journal {}: event {} is longer than 4 GiB — not written", self.path.display(), self.seq); return };
        line.push(b'\n');
        let off = self.idx.end;
        let mut file = &*self.file;
        match file.write_all(&line).and_then(|_| file.stream_position()) {
            Ok(at) if at == off + line.len() as u64 => {
                if self.failing { self.failing = false; tracing::info!("journal {}: writing works again from event {} on", self.path.display(), self.seq); }
                self.idx.note(ev, off, len);
                self.idx.end = at;
                line.pop();
                self.keep(line);
            }
            Ok(at) => {
                // the line is in the file, but not where the index expected it: somebody else has written to the file
                tracing::warn!("journal {}: the file was changed by somebody else (it ends at {at}, {} was expected) — the index is built anew", self.path.display(), off + line.len() as u64);
                if let Err(e) = self.reload() { tracing::warn!("journal {}: {e:#}", self.path.display()); }
            }
            Err(e) => {
                // nothing of a line that did not get in whole may stay in the file: the next one has to start a line of
                // its own. Only our own unfinished bytes are cut — never more than the line that failed
                if let Ok(md) = self.file.metadata() { if md.len() > off && md.len() < off + line.len() as u64 { let _ = self.file.set_len(off); } }
                if !self.failing { self.failing = true; tracing::warn!("journal {}: event {} was not written ({e}) — it will reach the connected devices, but the history will not have it", self.path.display(), self.seq); }
            }
        }
    }

    /// The line just written stays in memory, and the oldest ones go to make room for it. A line larger than the whole
    /// allowance would push everything out and then go itself, so it is not taken in at all.
    fn keep(&mut self, mut line: Vec<u8>) {
        if line.len() > TAIL_MAX_BYTES {
            self.tail.clear();
            self.tail_bytes = 0;
            return;
        }
        // the buffer the line was written from is larger than the line: what is kept is the line alone
        line.shrink_to_fit();
        self.tail_bytes += line.len();
        self.tail.push_back(Bytes::from(line));
        while self.tail.len() > TAIL_MAX_EVENTS || self.tail_bytes > TAIL_MAX_BYTES {
            let Some(old) = self.tail.pop_front() else { break };
            self.tail_bytes -= old.len();
        }
    }

    /// All the events, the way a journal held in memory had them: what the tests compare everything else with.
    #[cfg(test)]
    pub(crate) fn events(&self) -> Vec<Value> { self.all().values().unwrap() }

    // ---- what is known without reading ----

    pub(crate) fn summary(&self) -> &Summary { &self.idx.sum }
    /// How many events the journal holds.
    pub(crate) fn len(&self) -> usize { self.idx.entries.len() }
    /// How many bytes of the file they take.
    pub(crate) fn bytes(&self) -> u64 { self.idx.end }
    /// How many bytes of memory the journal takes: the index and the lines kept.
    pub(crate) fn held(&self) -> usize { self.idx.entries.capacity() * std::mem::size_of::<Entry>() + self.tail_bytes }
    /// Is there an event `want` chooses?
    pub(crate) fn any(&self, want: impl Fn(&Entry) -> bool) -> bool { self.idx.entries.iter().any(want) }
    /// How many events `want` chooses.
    pub(crate) fn count(&self, want: impl Fn(&Entry) -> bool) -> usize { self.idx.entries.iter().filter(|e| want(e)).count() }
    /// The numbers of the events `want` chooses, in order.
    pub(crate) fn numbers(&self, want: impl Fn(&Entry) -> bool) -> Vec<u64> { self.idx.entries.iter().filter(|e| want(e)).map(|e| e.seq).collect() }
    /// Is there an event `want` chooses after the last one `until` chooses (anywhere, when it chooses none)?
    pub(crate) fn any_since(&self, until: impl Fn(&Entry) -> bool, want: impl Fn(&Entry) -> bool) -> bool { self.idx.entries.iter().rev().take_while(|e| !until(e)).any(want) }

    // ---- lines to read: picked here, under the lock, read by whoever asked after the lock is released ----

    fn lines(&self, at: impl Iterator<Item = usize>) -> Lines {
        let kept_from = self.idx.entries.len() - self.tail.len();
        Lines { file: self.file.clone(), items: at.map(|p| (self.idx.entries[p], (p >= kept_from).then(|| self.tail[p - kept_from].clone()))).collect() }
    }

    /// The whole journal.
    pub(crate) fn all(&self) -> Lines { self.lines(0..self.idx.entries.len()) }

    /// The events `want` chooses, in order.
    pub(crate) fn pick(&self, want: impl Fn(&Entry) -> bool) -> Lines { self.lines((0..self.idx.entries.len()).filter(|&p| want(&self.idx.entries[p]))) }

    /// The last event `want` chooses, if there is one.
    pub(crate) fn last(&self, want: impl Fn(&Entry) -> bool) -> Lines { self.lines((0..self.idx.entries.len()).rev().find(|&p| want(&self.idx.entries[p])).into_iter()) }

    /// The newest events `want` chooses, in order: at most `n` of them and `max_bytes` in all, a line longer than
    /// `line_max` left out unread (a bot reads other conversations by it, botconv.rs: the work is bounded whatever the
    /// size of the journal). The index is walked from its end and stops as soon as either bound is reached.
    pub(crate) fn pick_last(&self, want: impl Fn(&Entry) -> bool, n: usize, max_bytes: u64, line_max: u32) -> Lines {
        let (mut at, mut bytes) = (Vec::new(), 0u64);
        for p in (0..self.idx.entries.len()).rev() {
            if at.len() >= n { break }
            let e = &self.idx.entries[p];
            if !want(e) || e.len > line_max { continue }
            if bytes + e.len as u64 > max_bytes { break }
            bytes += e.len as u64;
            at.push(p);
        }
        at.reverse();
        self.lines(at.into_iter())
    }

    /// The events after `since`, at most `limit` of them (a page of the feed).
    pub(crate) fn after(&self, since: u64, limit: usize) -> Lines {
        let n = self.idx.entries.len();
        if self.idx.unsorted { return self.lines((0..n).filter(|&p| self.idx.entries[p].seq > since).take(limit)) }
        let from = self.idx.first_after(since);
        self.lines(from..from.saturating_add(limit).min(n))
    }

    /// The event with this number (the first one, should a file have two).
    pub(crate) fn at(&self, seq: u64) -> Lines {
        let n = self.idx.entries.len();
        let found = if self.idx.unsorted { (0..n).find(|&p| self.idx.entries[p].seq() == Some(seq)) } else {
            let from = self.idx.entries.partition_point(|e| e.seq < seq);
            (from..n).take_while(|&p| self.idx.entries[p].seq == seq).find(|&p| self.idx.entries[p].seq() == Some(seq))
        };
        self.lines(found.into_iter())
    }

    /// The last `user` event.
    pub(crate) fn last_user(&self) -> Lines { self.lines(self.idx.sum.last_user.into_iter()) }

    /// The last `initialized` event of the present engine.
    pub(crate) fn last_initialized(&self) -> Lines { self.lines(self.idx.sum.last_init.into_iter()) }

    /// What a device that has seen everything up to `since` has missed — to be read a step at a time (`replay_next`).
    pub(crate) fn replay(&self, since: u64) -> Replay {
        let n = self.idx.entries.len();
        let (pos, total) = if self.idx.unsorted { (0, self.idx.entries.iter().filter(|e| e.seq > since).count()) } else { let from = self.idx.first_after(since); (from, n - from) };
        Replay { gen: self.gen, pos, end: n, since, upto: self.seq, rewritten: false, last: since, total }
    }

    /// The next step of a replay; no lines — the replay is over.
    pub(crate) fn replay_next(&self, r: &mut Replay) -> Lines {
        let n = self.idx.entries.len();
        if r.gen != self.gen {
            // the file has been rewritten since: positions mean nothing now. Go on by the numbers — after the last event
            // taken, up to the last one there was at the attach (what came later reaches the device as it arrives)
            r.gen = self.gen;
            r.rewritten = true;
            r.since = r.since.max(r.last);
            r.pos = if self.idx.unsorted { 0 } else { self.idx.first_after(r.since) };
            r.end = n;
        }
        let (mut at, mut bytes) = (Vec::new(), 0usize);
        while r.pos < r.end.min(n) && at.len() < REPLAY_EVENTS {
            let e = &self.idx.entries[r.pos];
            if e.seq > r.since && (!r.rewritten || e.seq <= r.upto) {
                if !at.is_empty() && bytes + e.len as usize > REPLAY_BYTES { break }
                bytes += e.len as usize;
                at.push(r.pos);
            }
            r.pos += 1;
        }
        self.lines(at.into_iter())
    }
}

/// What a device has missed, as `Journal::replay` found it at the attach. However long the gap, memory holds one step of
/// it at a time.
pub(crate) struct Replay {
    gen: u64,
    /// the entries of the index still to look at: `pos..end`
    pos: usize,
    end: usize,
    /// the events after this number are replayed
    since: u64,
    /// the journal's last number at the attach, and whether the file has been rewritten under the replay: from then on
    /// the replay goes by the numbers, and only up to that one
    upto: u64,
    rewritten: bool,
    /// the number of the last event handed out
    last: u64,
    total: usize,
}

impl Replay {
    /// How many events there were to replay at the attach.
    pub(crate) fn len(&self) -> usize { self.total }
    /// The lines of a step have been read and handed out.
    pub(crate) fn taken(&mut self, lines: &Lines) { if let Some((e, _)) = lines.items.last() { self.last = self.last.max(e.seq); } }
}

/// Lines of the journal picked under its lock, to be read after the lock is released: their index entries, the lines
/// that were still in memory, and the file the offsets belong to.
pub(crate) struct Lines {
    file: Arc<File>,
    items: Vec<(Entry, Option<Bytes>)>,
}

impl Lines {
    pub(crate) fn len(&self) -> usize { self.items.len() }
    pub(crate) fn is_empty(&self) -> bool { self.items.is_empty() }
    /// How many bytes of the file the lines are.
    pub(crate) fn bytes(&self) -> u64 { self.items.iter().map(|(e, _)| e.len as u64).sum() }
    /// The number of the first of them.
    pub(crate) fn oldest(&self) -> Option<u64> { self.items.first().map(|(e, _)| e.seq) }

    /// Leave only the lines `want` chooses.
    pub(crate) fn retain(&mut self, want: impl Fn(&Entry) -> bool) { self.items.retain(|(e, _)| want(e)); }

    /// These lines and `other`, others of the same journal picked under the same lock, in the order of the file.
    pub(crate) fn with(mut self, other: Lines) -> Lines {
        self.items.extend(other.items);
        self.items.sort_by_key(|(e, _)| e.off);
        self
    }

    /// Which of the lines is the last one `want` chooses.
    pub(crate) fn rposition(&self, want: impl Fn(&Entry) -> bool) -> Option<usize> { self.items.iter().rposition(|(e, _)| want(e)) }

    /// A line is what the index says it is: JSON, with the number the index has for it. Anything else means the file was
    /// changed by somebody else (`Journal::reload`).
    fn parse(e: &Entry, line: &[u8]) -> Result<Value> {
        let ev: Value = serde_json::from_slice(line).map_err(|err| anyhow!(said!("the line at offset {} cannot be read: {err}", e.off)))?;
        if seq_of(&ev) != e.seq() { bail!(said!("at offset {} there is event {:?}, and the index says {:?}", e.off, seq_of(&ev), e.seq())) }
        Ok(ev)
    }

    /// The lines `a..b` lie in the file one right after another: read them with one call.
    fn read_run(&self, a: usize, b: usize, buf: &mut Vec<u8>) -> Result<()> {
        let (first, last) = (&self.items[a].0, &self.items[b - 1].0);
        buf.clear();
        buf.resize((last.off + last.len as u64 - first.off) as usize, 0);
        self.file.read_exact_at(buf, first.off).with_context(|| said!("reading the journal at offset {}", first.off))
    }

    /// Does line `i` start right where line `i - 1` ends in the file, both of them on the disk?
    fn follows(&self, i: usize) -> bool {
        let ((prev, prev_kept), (next, next_kept)) = (&self.items[i - 1], &self.items[i]);
        prev_kept.is_none() && next_kept.is_none() && next.off == prev.off + prev.len as u64 + 1
    }

    /// One event.
    pub(crate) fn get(&self, i: usize) -> Result<Value> {
        let (e, kept) = &self.items[i];
        if let Some(line) = kept { return Self::parse(e, line) }
        let mut buf = Vec::new();
        self.read_run(i, i + 1, &mut buf)?;
        Self::parse(e, &buf)
    }

    pub(crate) fn first(&self) -> Result<Option<Value>> { if self.items.is_empty() { Ok(None) } else { self.get(0).map(Some) } }

    /// Every event in order, each with its place among the lines, until `f` says "enough" (false). One event is in
    /// memory at a time, and at most one read of the file (`READ_CHUNK`, or one longer line).
    pub(crate) fn each(&self, mut f: impl FnMut(usize, Value) -> bool) -> Result<()> {
        let mut buf = Vec::new();
        let mut i = 0;
        while i < self.items.len() {
            let (e, kept) = &self.items[i];
            if let Some(line) = kept { if !f(i, Self::parse(e, line)?) { return Ok(()) } i += 1; continue }
            let (start, mut j) = (e.off, i + 1);
            while j < self.items.len() && self.follows(j) && (self.items[j].0.off + self.items[j].0.len as u64 - start) as usize <= READ_CHUNK { j += 1; }
            self.read_run(i, j, &mut buf)?;
            for k in i..j {
                let e = &self.items[k].0;
                let a = (e.off - start) as usize;
                if !f(k, Self::parse(e, &buf[a..a + e.len as usize])?) { return Ok(()) }
            }
            i = j;
        }
        Ok(())
    }

    /// The same from the end.
    pub(crate) fn each_rev(&self, mut f: impl FnMut(usize, Value) -> bool) -> Result<()> {
        let mut buf = Vec::new();
        let mut i = self.items.len();
        while i > 0 {
            let (e, kept) = &self.items[i - 1];
            if let Some(line) = kept { if !f(i - 1, Self::parse(e, line)?) { return Ok(()) } i -= 1; continue }
            let (end, mut j) = (e.off + e.len as u64, i - 1);
            while j > 0 && self.follows(j) && (end - self.items[j - 1].0.off) as usize <= READ_CHUNK { j -= 1; }
            self.read_run(j, i, &mut buf)?;
            let start = self.items[j].0.off;
            for k in (j..i).rev() {
                let e = &self.items[k].0;
                let a = (e.off - start) as usize;
                if !f(k, Self::parse(e, &buf[a..a + e.len as usize])?) { return Ok(()) }
            }
            i = j;
        }
        Ok(())
    }

    /// All the events at once — for what is small by its nature: a page, a step of a replay.
    pub(crate) fn values(&self) -> Result<Vec<Value>> {
        let mut out = Vec::with_capacity(self.items.len());
        self.each(|_, ev| { out.push(ev); true })?;
        Ok(out)
    }

    /// The events as a journal file of their own (the history a fork starts with): each on a line, written the way the
    /// journal writes it.
    pub(crate) fn write_to(&self, path: &Path) -> Result<()> {
        let mut out = BufWriter::with_capacity(256 * 1024, File::create(path)?);
        let mut failed: Option<anyhow::Error> = None;
        self.each(|_, ev| {
            let step = serde_json::to_writer(&mut out, &ev).map_err(anyhow::Error::from).and_then(|_| out.write_all(b"\n").map_err(anyhow::Error::from));
            if let Err(e) = step { failed = Some(e); }
            failed.is_none()
        })?;
        if let Some(e) = failed { return Err(e) }
        out.flush()?;
        Ok(())
    }
}

/// What the tests of the journal — here and in session.rs — are built from.
#[cfg(test)]
pub(crate) mod testkit {
    use super::*;

    pub(crate) fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("agentd-journal-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The journal the way it used to be held in memory — every line of the file that is JSON, parsed (this is the old
    /// `Journal::open`, word for word). Everything read by the index is checked against it.
    pub(crate) fn naive(dir: &PathBuf) -> Vec<Value> {
        let mut events = Vec::new();
        if let Ok(text) = std::fs::read_to_string(dir.join(FILE)) {
            events.extend(text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()));
        }
        events
    }

    pub(crate) fn write(dir: &PathBuf, events: &[Value]) {
        std::fs::write(dir.join(FILE), events.iter().map(|e| e.to_string() + "\n").collect::<String>()).unwrap();
    }

    /// Numbers and times for events that have none; `gaps` leaves holes in the numbering, the way a cleanup does.
    pub(crate) fn numbered(events: Vec<Value>, gaps: bool) -> Vec<Value> {
        let mut seq = 0u64;
        events.into_iter().enumerate().map(|(i, mut e)| {
            seq += if gaps && i % 7 == 3 { 3 } else if gaps && i % 11 == 5 { 2 } else { 1 };
            e["seq"] = json!(seq);
            if e.get("ts").is_none() { e["ts"] = json!(1_790_000_000_000u64 + seq * 1500); }
            e
        }).collect()
    }

    pub(crate) struct Rng(pub(crate) u64);
    impl Rng {
        pub(crate) fn below(&mut self, n: u64) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 % n }
    }

    const WORDS: [&str; 12] = ["queue", "migration", "worker", "deploy", "backlog", "Ёлка", "transfer", "tests", "index", "journal", "restart", "memory"];
    pub(crate) fn words(r: &mut Rng, n: usize) -> String { (0..n).map(|_| WORDS[r.below(WORDS.len() as u64) as usize]).collect::<Vec<_>>().join(" ") }

    /// One event of every kind agentd writes (and a few it only reads), shaped the way the code builds them.
    pub(crate) fn every_kind() -> Vec<Value> {
        vec![
            json!({ "kind": "spawn", "cmd": ["claude", "-p"], "resume": false, "account": null, "env": ["ANTHROPIC_BASE_URL"], "unset": [] }),
            json!({ "kind": "status", "status": "starting" }),
            json!({ "kind": "initialized", "response": { "commands": [{ "name": "compact", "description": "Compact the conversation" }], "models": [{ "value": "opus", "displayName": "Opus" }], "account": { "email": "owner@example.com" }, "output_style": "default" } }),
            json!({ "kind": "init", "model": "claude-opus-5-5", "tools": ["Bash", "Read"], "permission_mode": "default", "session_id": "p1", "cwd": "/home/coder/w" }),
            json!({ "kind": "status", "status": "idle" }),
            json!({ "kind": "title", "title": "Build the project" }),
            json!({ "kind": "user", "content": [{ "type": "text", "text": "Build the project and run the tests" }, { "type": "image", "media_type": "image/png", "bytes": 1234 }] }),
            json!({ "kind": "status", "status": "working" }),
            json!({ "kind": "assistant", "content": [{ "type": "thinking", "thinking": "plan" }, { "type": "text", "text": "Building the project." }, { "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "make `all`" } }, { "type": "tool_use", "id": "t2", "name": "Agent", "input": { "prompt": "look around", "n": 2 } }], "model": "claude-opus-5-5", "parent_tool_use_id": null, "uuid": "a1", "usage": { "input_tokens": 10, "output_tokens": 3 }, "local": false }),
            json!({ "kind": "permission_request", "request_id": "r1", "tool_name": "Bash", "input": { "command": "make `all`" }, "suggestions": null, "blocked_path": null, "decision_reason": null, "title": null, "description": null, "display_name": null, "tool_use_id": "t1", "question": false }),
            json!({ "kind": "status", "status": "waiting" }),
            json!({ "kind": "permission_result", "request_id": "r1", "tool_name": "Bash", "behavior": "allow", "remember": true, "scope": "session", "rules": ["Bash(make:*)"] }),
            json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": "cc -o app main.c\nok" }], "parent_tool_use_id": null }),
            json!({ "kind": "assistant", "content": [{ "type": "text", "text": "The subagent looks around" }, { "type": "tool_use", "id": "s1", "name": "Read", "input": { "file_path": "/home/coder/w/main.c" } }], "model": "claude-opus-5-5", "parent_tool_use_id": "t2", "uuid": "sa1", "usage": null, "local": false }),
            json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": "s1", "content": [{ "type": "text", "text": "int main" }, { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "AAAA" } }] }], "parent_tool_use_id": "t2" }),
            json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": "t2", "content": [{ "type": "text", "text": "two files" }, { "type": "text", "text": "no tests" }], "is_error": true }, { "type": "tool_result", "content": "a result that names no call" }], "parent_tool_use_id": null }),
            json!({ "kind": "task", "subtype": "task_started", "task_id": "b1", "tool_use_id": "t1", "task_type": "bash", "description": "make", "workflow_name": null, "status": "running", "summary": null, "output_file": null, "patch": null }),
            json!({ "kind": "system", "subtype": "status", "data": { "type": "system", "subtype": "status", "status": "compacting" } }),
            json!({ "kind": "system", "subtype": "compact_boundary", "data": { "trigger": "auto" } }),
            json!({ "kind": "system", "subtype": "api_retry", "data": { "attempt": 2 } }),
            json!({ "kind": "system", "subtype": "agent_note", "data": { "message": "the subscription's limit is used up" } }),
            json!({ "kind": "system", "subtype": "recap_sent", "data": { "message": "retold" } }),
            json!({ "kind": "queued", "item": { "id": "q1", "content": [{ "type": "text", "text": "and then deploy" }], "ts": 1 } }),
            json!({ "kind": "unqueued", "id": "q1", "sent": true }),
            json!({ "kind": "interrupt" }),
            json!({ "kind": "model", "model": "sonnet" }),
            json!({ "kind": "effort", "effort": "high" }),
            json!({ "kind": "thinking", "max_thinking_tokens": 4000 }),
            json!({ "kind": "cache_ttl", "ttl": "1h" }),
            json!({ "kind": "tier", "tier": "fast" }),
            json!({ "kind": "permission_mode", "mode": "acceptEdits" }),
            json!({ "kind": "rate_limit_event", "data": { "rate_limit_info": { "status": "allowed" } } }),
            json!({ "kind": "auth_status", "data": { "isAuthenticating": false } }),
            // the output of a local slash command, and a message read back from the provider journal: its own time, a uuid
            json!({ "kind": "assistant", "content": [{ "type": "text", "text": "Set model to sonnet" }], "model": "<synthetic>", "parent_tool_use_id": null, "uuid": "l1", "usage": null, "local": true }),
            json!({ "kind": "user", "content": [{ "type": "text", "text": "typed in the terminal" }], "uuid": "u9", "ts": 1_790_000_900_000u64 }),
            json!({ "kind": "user", "content": "a message stored as a plain string" }),
            json!({ "kind": "assistant", "content": [{ "type": "text", "text": "Done: 2 files, the tests are green" }], "model": "claude-opus-5-5", "parent_tool_use_id": null, "uuid": "a2", "usage": { "input_tokens": 20 }, "local": false }),
            json!({ "kind": "result", "subtype": "success", "is_error": false, "duration_ms": 1234, "num_turns": 3, "total_cost_usd": 0.1 + 0.2, "usage": { "input_tokens": 30, "output_tokens": 12, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 7 }, "model_usage": { "claude-opus-5-5": { "costUSD": 0.1 + 0.2 } }, "text": "Done: 2 files, the tests are green", "session_id": "p1", "model": "claude-opus-5-5", "cost_usd": 0.1 + 0.2 }),
            json!({ "kind": "result", "subtype": "success", "is_error": false, "num_turns": 0, "total_cost_usd": 99.0, "text": "the output of /cost is not a turn" }),
            json!({ "kind": "error", "message": "automatic resume failed" }),
            json!({ "kind": "history_truncated", "at": 3, "anchor": "a1" }),
            json!({ "kind": "forked", "from": "another", "at": 5 }),
            json!({ "kind": "status", "status": 7 }),
            json!({ "kind": "exit", "code": 0 }),
            json!({ "kind": "status", "status": "exited" }),
            json!({ "kind": "system", "subtype": "agentd_restart", "data": { "message": "agentd was restarted" } }),
            json!({ "kind": "blank" }),
        ]
    }

    /// A conversation of `turns` turns as the stream of Claude Code records it: messages, answers with tool calls, their
    /// results (mostly small, some of tens of kilobytes), a subagent now and then, a result of the turn, a restart of
    /// the process every ninth turn. The same for the same `seed`.
    pub(crate) fn conversation(turns: usize, seed: u64) -> Vec<Value> {
        let mut r = Rng(seed | 1);
        let spawn = || json!({ "kind": "spawn", "cmd": ["claude", "-p"], "resume": true, "account": null, "env": [], "unset": [] });
        let mut out = vec![spawn(), json!({ "kind": "status", "status": "starting" }), json!({ "kind": "initialized", "response": { "commands": [{ "name": "compact" }], "models": [{ "value": "opus" }] } }), json!({ "kind": "status", "status": "idle" })];
        let mut call = 0u64;
        for t in 0..turns {
            out.push(json!({ "kind": "user", "content": [{ "type": "text", "text": format!("{} #{t}", words(&mut r, 6)) }] }));
            out.push(json!({ "kind": "status", "status": "working" }));
            for _ in 0..(1 + r.below(3)) {
                call += 1;
                let id = format!("toolu_{call:05}");
                out.push(json!({ "kind": "assistant", "content": [{ "type": "text", "text": words(&mut r, 12) }, { "type": "tool_use", "id": id, "name": "Bash", "input": { "command": format!("grep -rn {} src", words(&mut r, 1)) } }], "model": "claude-opus-5-5", "parent_tool_use_id": null, "uuid": format!("a-{call}"), "usage": { "input_tokens": 100 + call }, "local": false }));
                let size = match r.below(20) { 0 => 60_000, 1 | 2 => 9_000, _ => 200 + r.below(900) as usize };
                let mut body = String::new();
                while body.len() < size { body.push_str(&words(&mut r, 9)); body.push('\n'); }
                let content = if r.below(5) == 0 { json!([{ "type": "text", "text": body }, { "type": "text", "text": "the second part" }]) } else { json!(body) };
                out.push(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": id, "content": content, "is_error": r.below(9) == 0 }], "parent_tool_use_id": null }));
                if r.below(6) == 0 {
                    out.push(json!({ "kind": "assistant", "content": [{ "type": "text", "text": words(&mut r, 5) }], "model": "claude-opus-5-5", "parent_tool_use_id": id, "uuid": format!("s-{call}"), "usage": null, "local": false }));
                    out.push(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": format!("sub_{call}"), "content": "found" }], "parent_tool_use_id": id }));
                }
            }
            out.push(json!({ "kind": "assistant", "content": [{ "type": "text", "text": words(&mut r, 20) }], "model": "claude-opus-5-5", "parent_tool_use_id": null, "uuid": format!("f-{t}"), "usage": { "input_tokens": 500 + t }, "local": false }));
            out.push(json!({ "kind": "result", "subtype": "success", "is_error": false, "duration_ms": 1000 + t, "num_turns": 1 + r.below(3), "total_cost_usd": 0.1 * (t + 1) as f64 + 0.2, "usage": { "input_tokens": 1000 + t, "output_tokens": 50, "cache_read_input_tokens": 7, "cache_creation_input_tokens": 3 }, "model_usage": {}, "text": words(&mut r, 8), "session_id": "p1", "model": "claude-opus-5-5", "cost_usd": 0.1 }));
            out.push(json!({ "kind": "status", "status": "idle" }));
            if t % 9 == 8 {
                out.extend([json!({ "kind": "exit", "code": 0 }), json!({ "kind": "status", "status": "exited" }), json!({ "kind": "system", "subtype": "agentd_restart", "data": { "message": "agentd was restarted" } }), spawn(), json!({ "kind": "initialized", "response": { "commands": [{ "name": format!("after-{t}") }] } }), json!({ "kind": "status", "status": "idle" })]);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::testkit::*;
    use super::*;

    // ---- what the journal answered when it was held in memory: the expressions of the old code, word for word ----

    fn after_naive(all: &[Value], since: u64, limit: usize) -> Vec<Value> {
        all.iter().filter(|e| e.get("seq").and_then(|s| s.as_u64()).unwrap_or(0) > since).take(limit).cloned().collect()
    }
    fn at_naive(all: &[Value], seq: u64) -> Option<Value> {
        all.iter().find(|e| e.get("seq").and_then(|s| s.as_u64()) == Some(seq)).cloned()
    }
    /// (time of the last event, the last status, whether the last run was started, the last message of the owner, the last
    /// `initialized`)
    fn summary_naive(all: &[Value]) -> (Option<u64>, Option<String>, Option<bool>, Option<Value>, Option<Value>) {
        (
            all.last().and_then(|e| e.get("ts").and_then(|t| t.as_u64())),
            all.iter().rev().find(|e| e.get("kind").and_then(|k| k.as_str()) == Some("status")).and_then(|e| e.get("status").and_then(|s| s.as_str()).map(str::to_string)),
            all.iter().rev().find_map(|e| match e.get("kind").and_then(|k| k.as_str()) { Some("spawn") => Some(true), Some("exit") => Some(false), _ => None }),
            all.iter().rev().find(|e| e.get("kind").and_then(|k| k.as_str()) == Some("user")).cloned(),
            all.iter().rev().find(|e| e.get("kind").and_then(|k| k.as_str()) == Some("initialized")).cloned(),
        )
    }

    fn summary_of(j: &Journal) -> (Option<u64>, Option<String>, Option<bool>, Option<Value>, Option<Value>) {
        let s = j.summary();
        (s.last_ts, s.last_status.clone(), s.last_run, j.last_user().first().unwrap(), j.last_initialized().first().unwrap())
    }

    /// A replay taken to its end: how many events it promised and what it handed out, with the sizes of its steps.
    fn replayed(j: &Journal, since: u64) -> (usize, Vec<Value>, Vec<usize>) {
        let mut r = j.replay(since);
        let (promised, mut out, mut steps) = (r.len(), Vec::new(), Vec::new());
        loop {
            let step = j.replay_next(&mut r);
            if step.is_empty() { break }
            out.extend(step.values().unwrap());
            r.taken(&step);
            steps.push(step.len());
        }
        (promised, out, steps)
    }

    /// Every way of reading a range, for every number there is (and a few there are not) and for a set of limits.
    fn check_reads(j: &Journal, all: &[Value]) {
        let top = all.iter().filter_map(seq_of).max().unwrap_or(0) + 3;
        for since in 0..=top {
            for limit in [0usize, 1, 2, 5, 300, 5000, usize::MAX] {
                assert_eq!(j.after(since, limit).values().unwrap(), after_naive(all, since, limit), "after {since}, at most {limit}");
            }
            let (promised, got, _) = replayed(j, since);
            let want = after_naive(all, since, usize::MAX);
            assert_eq!((promised, got), (want.len(), want), "catching up after {since}");
            assert_eq!(j.at(since).first().unwrap(), at_naive(all, since), "event {since}");
        }
        assert_eq!(j.events(), all);
        let mut back = Vec::new();
        j.all().each_rev(|_, e| { back.push(e); true }).unwrap();
        back.reverse();
        assert_eq!(back, all);
        assert_eq!((j.len(), j.bytes()), (all.len(), std::fs::metadata(&j.path).unwrap().len()));
    }

    /// The index, the summary and the lines of a journal are those a fresh open of its file finds.
    fn same_as_reopened(j: &Journal, d: &PathBuf) {
        let fresh = Journal::open(d).unwrap();
        assert_eq!(j.idx.entries, fresh.idx.entries);
        assert_eq!((j.idx.unsorted, &j.idx.sum, j.idx.end), (fresh.idx.unsorted, &fresh.idx.sum, fresh.idx.end));
        assert_eq!(j.idx.end, std::fs::metadata(d.join(FILE)).unwrap().len());
        assert_eq!(j.events(), naive(d));
        assert_eq!(summary_of(j), summary_naive(&naive(d)));
        assert!(j.tail.len() <= j.idx.entries.len() && j.tail_bytes == j.tail.iter().map(|l| l.len()).sum::<usize>());
    }

    #[test]
    fn pages_replays_and_single_events_are_what_a_full_parse_of_the_file_gives() {
        let d = dir();
        let mut on_disk = every_kind();
        on_disk.extend(conversation(3, 7));
        write(&d, &numbered(on_disk, true));
        let mut j = Journal::open(&d).unwrap();
        // just opened: nothing is kept in memory, every line comes from the file — across the gaps in the numbering, at the
        // first and the last event, past the end, with a limit of nothing, one and "all"
        assert_eq!((j.tail.len(), j.idx.unsorted), (0, false));
        let all = naive(&d);
        assert!(all.len() > 60 && all.windows(2).any(|w| seq_of(&w[1]).unwrap() > seq_of(&w[0]).unwrap() + 1), "there are gaps in the numbering");
        check_reads(&j, &all);
        // events arrive: the last lines are in memory now, and a range may begin in the file and end in memory
        for ev in conversation(3, 9).into_iter().take(30) { j.append(ev); }
        assert_eq!(j.tail.len(), 30);
        let all = naive(&d);
        check_reads(&j, &all);
        same_as_reopened(&j, &d);
        // what is kept in memory is the line as it is in the file, not the event as it was handed in: a number that does
        // not survive the trip through text exactly is the same from memory, from the file and after a restart
        let odd = j.append(json!({ "kind": "result", "total_cost_usd": 0.1 + 0.2, "cost_usd": 1.0 / 3.0, "big": 12345678901234567890u64, "text": "é \u{1b}[0m \" \\ \n" }));
        assert_eq!(j.after(seq_of(&odd).unwrap() - 1, 1).values().unwrap(), vec![naive(&d).last().unwrap().clone()]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A change of engine (enginemove.rs) is known by the index: where the last one is, that what the engine before it said of itself is not the
    /// present one's word, and at which lines an engine's count of the money begins anew — as the events come, after a reopening, and once the
    /// change itself is cut off with the end of the journal.
    #[test]
    fn a_change_of_engine_is_known_without_reading() {
        let d = dir();
        let of = |word: &str| json!({ "kind": "initialized", "response": { "output_style": word } });
        let divider = json!({ "kind": "system", "subtype": crate::enginemove::SWITCHED, "data": { "from": { "agent": "claude" }, "to": { "agent": "codex" }, "cost_from": 0.0 } });
        let mut j = Journal::open(&d).unwrap();
        for e in [of("one"), json!({ "kind": "user", "content": "a" }), json!({ "kind": "system", "subtype": "agent_note", "data": { "message": "x" } })] { j.append(e); }
        let known = |j: &Journal| (j.summary().divider, j.last_initialized().first().unwrap().map(|e| e["response"]["output_style"].clone()), j.count(|e| e.kind == Kind::Engine), j.count(|e| e.counts_anew()));
        assert_eq!(known(&j), (None, Some(json!("one")), 0, 0));
        j.append(divider.clone());
        assert_eq!(known(&j), (Some(4), None, 1, 1));
        for e in [of("two"), json!({ "kind": "system", "subtype": "thread_restarted", "data": { "message": "x" } }), json!({ "kind": "history_truncated", "at": 5, "anchor": "a1" }), json!({ "kind": "history_truncated", "at": 5, "anchor": null, "cost_from": 0.0 })] { j.append(e); }
        assert_eq!(known(&j), (Some(4), Some(json!("two")), 1, 3));
        same_as_reopened_but_for_the_engine(&j, &d);
        j.append(divider);
        assert_eq!((known(&j).0, known(&j).1), (Some(9), None));
        j.truncate(&d, 8).unwrap();
        assert_eq!(known(&j), (Some(4), Some(json!("two")), 1, 3));
        j.truncate(&d, 3).unwrap();
        assert_eq!(known(&j), (None, Some(json!("one")), 0, 0));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Whether the last turn was cut with its process, as events come, after a reopening, and after a cut of the journal: from the end of the process
    /// — or the adapter's word that it has been started anew — until something is said again. Not a turn that goes on, nor one with its end; nor a talk
    /// brought in from an engine's own record, which has no ends. By whom, too: a restart of the adapter cuts a turn at work, and nobody else is said to.
    #[test]
    fn a_turn_without_an_end_is_known_without_reading() {
        let e = |kind: &str| match kind {
            "agentd_restart" => json!({ "kind": "system", "subtype": kind }),
            "of a subagent" => json!({ "kind": "assistant", "content": [], "parent_tool_use_id": "t1" }),
            "idle" | "working" => json!({ "kind": "status", "status": kind }),
            _ => json!({ "kind": kind, "content": [] }),
        };
        let known = |j: &Journal| (j.summary().cut, j.summary().by_restart);
        let (no, gone, restart) = ((false, false), (true, false), (true, true));
        for (events, cut) in [(vec!["spawn", "user", "assistant", "result", "status", "exit"], no), (vec!["spawn", "user", "exit"], gone), (vec!["spawn", "user", "assistant", "tool_result", "agentd_restart", "spawn", "init", "status"], restart), (vec!["spawn", "user", "spawn"], gone),
            (vec!["spawn", "user", "exit", "spawn", "user"], no), (vec!["spawn", "user", "exit", "spawn", "user", "result", "exit"], no), (vec!["spawn", "user", "result", "of a subagent", "exit"], no), (vec!["spawn", "user", "exit", "user", "assistant", "spawn"], no),
            (vec!["user", "assistant", "spawn"], no), (vec!["user", "assistant", "agentd_restart"], restart), (vec!["spawn", "user", "queued", "status"], no),
            // the second restart with nothing said in between; one after the owner's stop; one of a chat at rest whose journal has no end of its last turn
            (vec!["spawn", "user", "working", "agentd_restart", "spawn", "idle", "agentd_restart", "spawn", "idle"], restart), (vec!["spawn", "user", "working", "exit", "spawn", "idle", "agentd_restart", "spawn", "idle"], gone), (vec!["spawn", "user", "assistant", "idle", "agentd_restart", "spawn"], gone),
            // … and what is said next takes it back: the owner, the engine going on by itself; the end of a turn
            (vec!["spawn", "user", "agentd_restart", "spawn", "user"], no), (vec!["spawn", "user", "agentd_restart", "spawn", "assistant", "result"], no), (vec!["spawn", "user", "agentd_restart", "spawn", "of a subagent"], restart)] {
            let d = dir();
            let mut j = Journal::open(&d).unwrap();
            for k in &events { j.append(e(k)); }
            assert_eq!(known(&j), cut, "{events:?}");
            same_as_reopened_but_for_the_engine(&j, &d);
            j.append(e("user"));
            assert_eq!(known(&j), no);
            j.truncate(&d, events.len() as u64).unwrap();
            assert_eq!(known(&j), cut, "{events:?}, cut back");
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// How many answers the chat has had is known without reading, and lasts: the line that ends one carries the count, and says where the last one is and when; any
    /// other line leaves it. It is there after a reopening; a cut of the journal takes lines of answers away, and not their number — the next one is the next —: the
    /// line that tells of the cut carries it on, over a reopening too.
    #[test]
    fn the_count_of_the_answers_lasts() {
        let d = dir();
        let mut j = Journal::open(&d).unwrap();
        let line = |k: &str| json!({ "kind": k, "content": [] });
        let known = |j: &Journal| { let a = j.summary().answers; (a.n, a.seq) };
        assert_eq!(j.summary().answers, Answers::default());
        j.append(line("user")); j.append(line("result"));
        let end = j.append_answer(json!({ "kind": "status", "status": "idle" }));
        assert_eq!((end["answers"].clone(), known(&j), j.summary().answers.at), (json!(1), (1, 3), end["ts"].as_u64().unwrap()));
        for k in ["user", "status", "exit"] { assert!(j.append(line(k)).get("answers").is_none()); }
        assert_eq!(known(&j), (1, 3));
        for n in 2..=4u64 { j.append(line("user")); j.append_answer(json!({ "kind": "status", "status": "idle" })); assert_eq!(known(&j).0, n); }
        same_as_reopened_but_for_the_engine(&j, &d);
        // the owner edits the message behind the second answer: two of them go with their lines
        let at = j.idx.entries.iter().map(|e| e.seq).nth(7).unwrap();
        j.truncate(&d, at).unwrap();
        assert_eq!(known(&j), (2, 8));
        same_as_reopened_but_for_the_engine(&j, &d);
        let cut = j.append(json!({ "kind": "history_truncated", "at": at }));
        assert_eq!((cut["answers"].clone(), known(&j)), (json!(4), (4, 8)), "their number stays, and the last one there is, is where it was");
        same_as_reopened_but_for_the_engine(&j, &d);
        let mut j = Journal::open(&d).unwrap();
        let next = j.append_answer(json!({ "kind": "status", "status": "idle" }));
        assert_eq!((next["answers"].clone(), known(&j)), (json!(5), (5, seq_of(&next).unwrap())));
        // (an answer that comes before the line of the cut is no second fifth; and a cut that takes none away says nothing of them)
        let top = j.seq;
        j.truncate(&d, 3).unwrap();
        assert_eq!(j.append_answer(json!({ "kind": "status", "status": "idle" }))["answers"], 6);
        j.truncate(&d, top + 10).unwrap();
        assert!(j.append(json!({ "kind": "history_truncated", "at": top })).get("answers").is_none());
        assert_eq!(known(&j).0, 6);
        same_as_reopened_but_for_the_engine(&j, &d);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The index and the summary are those a fresh open finds (`same_as_reopened`, whose old expressions know of one engine).
    fn same_as_reopened_but_for_the_engine(j: &Journal, d: &PathBuf) {
        let fresh = Journal::open(d).unwrap();
        assert_eq!((&j.idx.entries, &j.idx.sum, j.idx.end), (&fresh.idx.entries, &fresh.idx.sum, fresh.idx.end));
    }

    #[test]
    fn long_reads_go_through_the_file_a_piece_at_a_time() {
        let d = dir();
        let big = |n: usize, c: &str| json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": format!("t{n}"), "content": c.repeat(n) }] });
        let mut events = vec![json!({ "kind": "user", "content": "start" })];
        for i in 0..12 { events.push(big(300_000 + i, "x")); events.push(json!({ "kind": "status", "status": "working" })); }
        events.push(big(1_500_000, "y"));                                  // longer than one read: read alone
        for i in 0..700 { events.push(json!({ "kind": "status", "status": if i % 2 == 0 { "idle" } else { "working" } })); }
        write(&d, &numbered(events, true));
        let j = Journal::open(&d).unwrap();
        let all = naive(&d);
        assert_eq!(j.events(), all);
        let mut back = Vec::new();
        j.all().each_rev(|_, e| { back.push(e); true }).unwrap();
        back.reverse();
        assert_eq!(back, all);
        for (since, limit) in [(0u64, 3usize), (0, usize::MAX), (5, 20), (seq_of(&all[24]).unwrap(), 2), (seq_of(&all[26]).unwrap(), 5000)] {
            assert_eq!(j.after(since, limit).values().unwrap(), after_naive(&all, since, limit));
        }
        // a replay hands out what was missed in steps: none holds more than its share of events and of bytes — unless a
        // single event is longer than that
        let (promised, got, steps) = replayed(&j, 0);
        assert_eq!((promised, &got), (all.len(), &all));
        assert!(steps.len() >= 8 && steps.contains(&1) && steps.contains(&REPLAY_EVENTS) && steps.iter().all(|&n| n <= REPLAY_EVENTS), "{steps:?}");
        let mut r = j.replay(0);
        loop {
            let step = j.replay_next(&mut r);
            if step.is_empty() { break }
            let bytes: usize = step.items.iter().map(|(e, _)| e.len as usize).sum();
            assert!(bytes <= REPLAY_BYTES || step.len() == 1, "{} events, {bytes} bytes", step.len());
        }
        // a reader may stop: nothing past the event it stopped at is parsed
        let mut seen = 0;
        j.all().each(|i, _| { seen = i; i < 3 }).unwrap();
        assert_eq!(seen, 3);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_append_is_in_the_index_in_the_summary_and_in_the_next_read() {
        let d = dir();
        let mut j = Journal::open(&d).unwrap();
        assert_eq!((j.seq, j.len(), j.bytes()), (0, 0, 0));
        assert_eq!(summary_of(&j), summary_naive(&[]));
        let mut events = every_kind();
        events.extend(conversation(2, 3));
        for (i, ev) in events.into_iter().enumerate() {
            let stored = j.append(ev.clone());
            // numbered and stamped, and nothing else is touched; the line is in the file whole, ending the file
            assert_eq!((seq_of(&stored), j.seq), (Some(i as u64 + 1), i as u64 + 1));
            assert!(stored.get("ts").and_then(|t| t.as_u64()).is_some() && (ev.get("ts").is_none() || stored["ts"] == ev["ts"]));
            let text = std::fs::read_to_string(d.join(FILE)).unwrap();
            assert!(text.ends_with(&format!("{stored}\n")));
            // the next read sees it — by its number, as the last page, as what a device has missed
            let all = naive(&d);
            let on_disk = all.last().unwrap().clone();
            assert_eq!(j.at(i as u64 + 1).first().unwrap(), Some(on_disk.clone()));
            assert_eq!(j.after(i as u64, 10).values().unwrap(), vec![on_disk.clone()]);
            assert_eq!(replayed(&j, i as u64).1, vec![on_disk]);
            // and the summary is the one all the events give
            assert_eq!(summary_of(&j), summary_naive(&all), "after event {}", i + 1);
            assert_eq!((j.len(), j.bytes()), (all.len(), text.len() as u64));
        }
        same_as_reopened(&j, &d);
        check_reads(&j, &naive(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn one_pass_at_the_start_gives_the_summary_and_the_index_of_all_events() {
        let mut events = every_kind();
        events.extend(conversation(2, 5));
        let events = numbered(events, true);
        // a journal that ends at every event in turn: whatever was last, the summary of the pass is the one all the events give
        for n in 0..=events.len() {
            let d = dir();
            write(&d, &events[..n]);
            let mut seen = Vec::new();
            let j = Journal::open_with(&d, &mut |e| seen.push(e.clone())).unwrap();
            let all = naive(&d);
            assert_eq!(seen, all, "the pass sees every event in its order");
            assert_eq!(summary_of(&j), summary_naive(&all), "a journal of the first {n} events");
            assert_eq!(j.seq, all.last().and_then(seq_of).unwrap_or(0));
            let _ = std::fs::remove_dir_all(&d);
        }
        // what the index says of a line is what the line says of itself — the scans choose lines by it without reading them
        let d = dir();
        write(&d, &events);
        let j = Journal::open(&d).unwrap();
        let mut kinds = std::collections::HashSet::new();
        for (e, ev) in j.idx.entries.iter().zip(naive(&d)) {
            let kind = ev.get("kind").and_then(|k| k.as_str()).unwrap_or("");
            kinds.insert(kind.to_string());
            assert_eq!(e.kind, match kind { "user" => Kind::User, "assistant" => Kind::Assistant, "tool_result" => Kind::ToolResult, "result" => Kind::Result, _ => Kind::Other });
            assert_eq!(e.seq(), seq_of(&ev));
            assert_eq!(e.is_sub(), ev.get("parent_tool_use_id").map(|p| !p.is_null()).unwrap_or(false));
            assert_eq!(e.has_uuid(), ev.get("uuid").and_then(|u| u.as_str()).is_some());
            assert_eq!(e.has_results(), !crate::session::result_ids(&ev).is_empty());
        }
        assert!(kinds.len() >= 29, "the sample has every kind of event: {}", kinds.len());
        assert_eq!(std::mem::size_of::<Entry>(), 24);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The file a cut of the journal used to leave: the events up to `keep`, each written anew.
    fn cut_naive(all: &[Value], keep: u64) -> String {
        all.iter().filter(|e| e.get("seq").and_then(|s| s.as_u64()).unwrap_or(0) <= keep).map(|e| e.to_string() + "\n").collect()
    }

    #[test]
    fn a_cut_leaves_the_file_and_the_journal_a_fresh_open_would_find() {
        let mut events = numbered(conversation(4, 11), true);
        events.insert(0, json!({ "kind": "note", "text": "a line without a number stays, as it did" }));
        let top = events.iter().filter_map(seq_of).max().unwrap();
        let gap = (1..top).find(|s| !events.iter().any(|e| seq_of(e) == Some(*s))).unwrap();
        for keep in [0, 1, 2, gap, top / 2, top - 1, top, top + 10] {
            let d = dir();
            write(&d, &events);
            let mut j = Journal::open(&d).unwrap();
            // some of the cuts are made with the last lines in memory
            if keep % 2 == 0 { for ev in every_kind().into_iter().take(9) { j.append(ev); } }
            let (before, seq) = (naive(&d), j.seq);
            j.truncate(&d, keep).unwrap();
            assert_eq!(std::fs::read_to_string(d.join(FILE)).unwrap(), cut_naive(&before, keep), "up to {keep}");
            assert_eq!((j.seq, j.tail.len()), (seq, 0), "the numbering goes on, nothing of the former file is in memory");
            assert!(!d.join(TMP).exists() && !d.join(DEDUPE_BACKUP).exists());
            same_as_reopened(&j, &d);
            check_reads(&j, &naive(&d));
            // the next event continues the numbering and lands after the cut
            assert_eq!(seq_of(&j.append(json!({ "kind": "history_truncated", "at": keep }))), Some(seq + 1));
            same_as_reopened(&j, &d);
            assert_eq!(naive(&d).len(), cut_naive(&before, keep).lines().count() + 1);
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn a_cleanup_leaves_the_file_and_the_journal_a_fresh_open_would_find() {
        let e = |seq: u64, kind: &str, extra: Value| { let mut e = json!({ "seq": seq, "kind": kind, "ts": 1_000_000 + seq * 1000 }); for (k, v) in extra.as_object().cloned().unwrap_or_default() { e[k] = v; } e };
        let text = |t: &str| json!([{ "type": "text", "text": t }]);
        let result = |id: &str| json!([{ "type": "tool_result", "tool_use_id": id, "content": "out" }]);
        // a turn as the stream recorded it, a restart, the same turn read back from the provider journal — and one more
        // copy at the very end, whose place in the numbering has to stay
        let events = vec![
            e(1, "user", json!({ "content": text("build it") })), e(2, "assistant", json!({ "content": [{ "type": "tool_use", "id": "t1", "name": "Bash" }], "uuid": "a1" })),
            e(3, "tool_result", json!({ "content": result("t1") })), e(4, "result", json!({ "subtype": "success", "total_cost_usd": 0.5, "text": "built" })), e(5, "status", json!({ "status": "idle" })),
            e(6, "system", json!({ "subtype": "agentd_restart" })), e(7, "spawn", json!({})),
            e(8, "user", json!({ "content": text("build it"), "uuid": "u1", "ts": 1_002_500u64 })), e(9, "tool_result", json!({ "content": result("t1"), "ts": 1_003_100u64 })),
            e(10, "initialized", json!({ "response": { "commands": [] } })), e(11, "status", json!({ "status": "idle" })), e(12, "tool_result", json!({ "content": result("t1") })),
        ];
        for in_memory in [false, true] {
            let d = dir();
            write(&d, &events[..if in_memory { 6 } else { 12 }]);
            let mut j = Journal::open(&d).unwrap();
            if in_memory { for ev in &events[6..] { let mut ev = ev.clone(); ev.as_object_mut().unwrap().remove("seq"); j.append(ev); } }
            let before = naive(&d);
            assert_eq!(before, events);
            // what the cleanup used to leave: the surplus out, a `blank` in the place of the last event when it goes
            let drop = crate::session::surplus(&before);
            assert_eq!((drop.copies.len(), drop.len()), (3, 3));
            let last = before.len() - 1;
            let want: String = before.iter().enumerate().filter_map(|(i, e)| {
                if !seq_of(e).map(|s| drop.has(s)).unwrap_or(false) { return Some(e.clone()) }
                (i == last).then(|| json!({ "seq": e.get("seq"), "ts": e.get("ts"), "kind": "blank" }))
            }).map(|e| e.to_string() + "\n").collect();
            let mut kept = Vec::new();
            let mut scan = crate::session::SurplusScan::default();
            j.all().each(|_, ev| { scan.note(&ev); true }).unwrap();
            assert_eq!(j.drop_surplus(&d, &scan.finish("claude"), &mut |e| kept.push(e.clone())).unwrap(), 3);
            assert_eq!(std::fs::read_to_string(d.join(FILE)).unwrap(), want);
            assert_eq!(kept, naive(&d), "what is left is what is shown, in its order");
            assert_eq!((j.seq, j.tail.len()), (12, 0));
            assert_eq!(std::fs::read_to_string(d.join(DEDUPE_BACKUP)).unwrap().lines().count(), 12, "the journal as it was lies beside it");
            assert!(!d.join(TMP).exists());
            same_as_reopened(&j, &d);
            check_reads(&j, &naive(&d));
            assert_eq!(j.dedupe(&d).unwrap(), 0, "a second pass finds nothing");
            assert_eq!(seq_of(&j.append(json!({ "kind": "status", "status": "working" }))), Some(13));
            same_as_reopened(&j, &d);
            // starting over (a picked-up conversation rebuilt by a new parser): an empty file, the numbering from one
            j.reset(&d).unwrap();
            assert_eq!((j.seq, j.len(), j.bytes(), std::fs::read(d.join(FILE)).unwrap().len()), (0, 0, 0, 0));
            same_as_reopened(&j, &d);
            assert_eq!(seq_of(&j.append(json!({ "kind": "user", "content": "again" }))), Some(1));
            same_as_reopened(&j, &d);
            check_reads(&j, &naive(&d));
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn the_lines_kept_in_memory_stay_within_their_bounds() {
        // a large journal just opened: 50 thousand events, and nothing of them in memory but 24 bytes each
        let d = dir();
        let kinds = every_kind();
        let mut body = String::new();
        let mut seq = 0u64;
        while seq < 50_000 { for e in &kinds { seq += 1; let mut e = e.clone(); e["seq"] = json!(seq); e["ts"] = json!(1_790_000_000_000u64 + seq); body.push_str(&e.to_string()); body.push('\n'); } }
        std::fs::write(d.join(FILE), &body).unwrap();
        let mut j = Journal::open(&d).unwrap();
        assert_eq!((j.len() as u64, j.seq, j.bytes()), (seq, seq, body.len() as u64));
        assert_eq!((j.tail.len(), j.tail_bytes), (0, 0));
        assert!(j.held() >= j.len() * 24 && j.held() < j.len() * 25, "the index takes 24 bytes an event: {} bytes for {} events", j.held(), j.len());
        drop(body);
        // many small events: the count is the bound
        for i in 0..3000u64 {
            j.append(json!({ "kind": "status", "status": if i % 2 == 0 { "working" } else { "idle" } }));
            assert!(j.tail.len() <= TAIL_MAX_EVENTS && j.tail_bytes <= TAIL_MAX_BYTES);
        }
        assert_eq!(j.tail.len(), TAIL_MAX_EVENTS);
        assert_eq!(j.tail_bytes, j.tail.iter().map(|l| l.len()).sum::<usize>());
        // large events: the bytes are the bound, however few events that is
        for i in 0..40 {
            j.append(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": format!("t{i}"), "content": "z".repeat(300_000) }] }));
            assert!(j.tail.len() <= TAIL_MAX_EVENTS && j.tail_bytes <= TAIL_MAX_BYTES);
        }
        assert!(j.tail.len() >= 5 && j.tail.len() <= 7 && j.tail_bytes > TAIL_MAX_BYTES - 310_000, "{} lines, {} bytes", j.tail.len(), j.tail_bytes);
        // an event larger than the whole allowance is not kept at all — and is read from the file like any other
        let huge = j.append(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": "huge", "content": "w".repeat(TAIL_MAX_BYTES + 1) }] }));
        assert_eq!((j.tail.len(), j.tail_bytes), (0, 0));
        assert_eq!(j.at(seq_of(&huge).unwrap()).first().unwrap(), Some(huge));
        j.append(json!({ "kind": "status", "status": "idle" }));
        assert_eq!(j.tail.len(), 1);
        // whatever is kept, the ranges read the same as the file parsed whole
        let all = naive(&d);
        assert_eq!(all.len(), j.len());
        let top = j.seq;
        for (since, limit) in [(top - 1, 10usize), (top - 2, 1), (top - 45, 300), (top - 3050, 40), (25_000, 3), (0, 2), (top, 5), (top + 9, 5)] {
            assert_eq!(j.after(since, limit).values().unwrap(), after_naive(&all, since, limit), "after {since}, at most {limit}");
        }
        assert_eq!(j.held(), j.idx.entries.capacity() * 24 + j.tail_bytes);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn lines_that_are_not_events_and_numbers_out_of_order_read_as_they_did() {
        let d = dir();
        // what a file may hold besides the lines agentd writes: an empty line, a line that is not JSON, Windows line ends,
        // JSON that is not an object or has no number, numbers that repeat and go back
        let lines = [
            r#"{"seq":1,"kind":"user","content":"one","ts":10}"#, "", "not json at all", "{\"seq\":2,\"kind\":\"status\",\"status\":\"idle\",\"ts\":20}\r",
            r#"{"kind":"note"}"#, "[1,2,3]", r#""a string""#, r#"{"seq":2,"kind":"assistant","uuid":"twice"}"#, r#"{"seq":9,"kind":"user","content":"nine"}"#,
            r#"{"seq":4,"kind":"exit"}"#, r#"{"seq":"seven","kind":"spawn"}"#, r#"{"seq":0,"kind":"user","content":"zero"}"#, r#"{"seq":12,"kind":"result","text":"t"}  "#,
            r#"{"seq":13,"kind":"status","status":"working","ts":130}"#,
        ];
        std::fs::write(d.join(FILE), lines.join("\n")).unwrap();
        let mut j = Journal::open(&d).unwrap();
        let all = naive(&d);
        assert_eq!((all.len(), j.len(), j.idx.unsorted, j.seq), (12, 12, true, 13));
        check_reads(&j, &all);
        assert_eq!(summary_of(&j), summary_naive(&all));
        // the numbered lines in order (one number twice): the numbers are found by halving, and found the same
        let sorted: String = [0usize, 1, 2, 3, 7, 8, 12, 13].iter().map(|&i| format!("{}\n", lines[i])).collect();
        let d2 = dir();
        std::fs::write(d2.join(FILE), &sorted).unwrap();
        let j2 = Journal::open(&d2).unwrap();
        assert_eq!((j2.len(), j2.idx.unsorted), (6, false));
        check_reads(&j2, &naive(&d2));
        // the file ends in the middle of a line (the last write was cut short by a stop). The event appended next is read
        // in this run — as before — and, glued to that line in the file, is gone after the next start — as before
        let torn = format!("{sorted}{{\"seq\":14,\"kind\":\"us");
        std::fs::write(d2.join(FILE), &torn).unwrap();
        let mut j3 = Journal::open(&d2).unwrap();
        assert_eq!((j3.len(), j3.seq, j3.bytes()), (6, 13, torn.len() as u64));
        let glued = j3.append(json!({ "kind": "status", "status": "idle" }));
        assert_eq!((seq_of(&glued), j3.at(14).first().unwrap().is_some(), j3.events().len()), (Some(14), true, 7));
        assert_eq!(naive(&d2).len(), 6);
        let after = j3.append(json!({ "kind": "status", "status": "working" }));
        assert_eq!(naive(&d2).last(), Some(&after));
        // in the first journal the file ended with a whole line that had no line feed: an append goes on the same line there
        // too, and the two are read in this run by their own offsets
        let next = j.append(json!({ "kind": "status", "status": "idle" }));
        assert_eq!((seq_of(&next), j.at(13).first().unwrap().map(|e| e["status"].clone()), j.at(14).first().unwrap()), (Some(14), Some(json!("working")), Some(next)));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&d2);
    }

    #[test]
    fn a_reader_keeps_the_journal_it_took_while_the_file_is_rewritten() {
        let d = dir();
        let events = numbered(conversation(70, 13), false);
        write(&d, &events);
        let mut j = Journal::open(&d).unwrap();
        let before = naive(&d);
        let top = j.seq;
        assert!(before.len() > 600);
        // taken under the lock, read later: a page, the whole journal, a replay one step in
        let (page, whole) = (j.after(10, 50), j.all());
        let mut r = j.replay(0);
        let mut replayed: Vec<Value> = Vec::new();
        let step = j.replay_next(&mut r);
        replayed.extend(step.values().unwrap());
        r.taken(&step);
        assert_eq!((r.len(), replayed.len()), (before.len(), REPLAY_EVENTS));
        // meanwhile a message is edited — the journal is cut and goes on — and then cleaned and started over
        let keep = seq_of(&before[400]).unwrap();
        j.truncate(&d, keep).unwrap();
        let note = j.append(json!({ "kind": "history_truncated", "at": keep }));
        assert_eq!(seq_of(&note), Some(top + 1));
        // the readers read the file they took — the journal as it was — to the end
        assert_eq!(page.values().unwrap(), after_naive(&before, 10, 50));
        assert_eq!(whole.values().unwrap(), before);
        // the replay goes on by the numbers: what is left of the events up to the attach, nothing twice, nothing of what
        // came after the attach (that reaches the device as it arrives)
        loop { let step = j.replay_next(&mut r); if step.is_empty() { break } replayed.extend(step.values().unwrap()); r.taken(&step); }
        assert_eq!(replayed, before[..=400].to_vec());
        j.reset(&d).unwrap();
        assert_eq!(whole.values().unwrap(), before);
        assert_eq!(j.events(), Vec::<Value>::new());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_event_that_could_not_be_written_is_not_in_the_journal() {
        let d = dir();
        let mut j = Journal::open(&d).unwrap();
        j.append(json!({ "kind": "user", "content": "kept" }));
        // the file can no longer be written (a full disk, a quota) — here, a handle without the right to write
        let good = std::mem::replace(&mut j.file, Arc::new(File::open(d.join(FILE)).unwrap()));
        let lost = j.append(json!({ "kind": "assistant", "content": "lost" }));
        // the event is handed back with its number (the devices connected get it) and the numbering goes on; the journal
        // holds what the file holds — the event is not in it, neither now nor after a restart
        assert_eq!((seq_of(&lost), j.seq, j.len(), j.failing), (Some(2), 2, 1, true));
        assert_eq!(j.append(json!({ "kind": "assistant", "content": "lost too" }))["seq"], 3);
        same_as_reopened(&j, &d);
        check_reads(&j, &naive(&d));
        // the file can be written again: the next event is in the journal, on a line of its own
        j.file = good;
        let next = j.append(json!({ "kind": "status", "status": "idle" }));
        assert_eq!((seq_of(&next), j.len(), j.failing, j.reloads()), (Some(4), 2, false, 0));
        assert_eq!(naive(&d).last(), Some(&next));
        same_as_reopened(&j, &d);
        check_reads(&j, &naive(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_changed_by_somebody_else_is_read_anew() {
        let d = dir();
        write(&d, &numbered(conversation(3, 17), true));
        let mut j = Journal::open(&d).unwrap();
        for ev in every_kind().into_iter().take(5) { j.append(ev); }
        let seq = j.seq;
        // somebody rewrites the file in place: the lines are no longer where the index has them. A read says so instead of
        // handing out something else …
        let other = numbered(conversation(1, 99), false);
        std::fs::OpenOptions::new().write(true).truncate(true).open(d.join(FILE)).unwrap().write_all(other.iter().map(|e| e.to_string() + "\n").collect::<String>().as_bytes()).unwrap();
        assert!(j.after(0, 5000).values().is_err());
        assert!(j.at(3).first().is_err() || j.at(3).first().unwrap() == at_naive(&naive(&d), 3));
        // … and the journal read anew is the one a restart would find; the numbering does not go back
        j.reload().unwrap();
        same_as_reopened(&j, &d);
        check_reads(&j, &naive(&d));
        assert_eq!(j.seq, seq);
        // somebody appends a line behind our back: the next event of ours lands after it, the index notices and takes both
        std::fs::OpenOptions::new().append(true).open(d.join(FILE)).unwrap().write_all(b"{\"seq\":7000,\"kind\":\"status\",\"status\":\"idle\"}\n").unwrap();
        let ours = j.append(json!({ "kind": "status", "status": "working" }));
        assert_eq!(seq_of(&ours), Some(seq + 1));
        same_as_reopened(&j, &d);
        assert_eq!(j.events().len(), other.len() + 2);
        assert_eq!(seq_of(&j.append(json!({ "kind": "status", "status": "idle" }))), Some(seq + 2), "the numbering goes on from the last event, as after a restart");
        same_as_reopened(&j, &d);
        let _ = std::fs::remove_dir_all(&d);
    }
}
