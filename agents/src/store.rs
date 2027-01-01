//! The service's own storage: SQLite with a kv table (JSON by key). What the core does not have lives here: model
//! prices, per-agent defaults, spending limits, later — routines and scratch chats. Everything about workspaces and
//! sessions is at the core.
use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;

/// A record of the kv table that is there and does not read: its text is no JSON, or not of the shape its reader wants. Taken for
/// "no record", the next save would write over what can still be put right by hand. The words name the record and never quote it:
/// tokens live in this table, and serde's own words repeat the value they stumbled on.
#[derive(Debug)]
pub struct Unreadable(pub String);
impl std::error::Error for Unreadable {}
impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let key = self.0.as_str();
        let list = match key { "agents" => t!("of roles"), "routines" => t!("of routines"), "skills" => t!("of skills"), "notify.channels" => t!("of channels"), "notify.bindings" => t!("of channel bindings"), "bots" => t!("of bots"), "chat.presets" => t!("of chat presets"), "mcp_identity" => t!("of registrations with MCP servers"), _ => return write!(f, "{}", t!("the record {key} in the storage cannot be read — it is left as it is, the changes were not accepted")) };
        write!(f, "{}", t!("the list {list} in the storage cannot be read — it is left as it is, the changes were not accepted (record {key})"))
    }
}

pub struct Store {
    conn: Mutex<Connection>,
    /// The records the log was told of as not reading: once each — some are read several times a minute
    unread: Mutex<HashSet<String>>,
    /// Tests: how many bodies of the records of the bots' inbox were read (botinbox.rs: only to deliver them)
    #[cfg(test)]
    pub inbox_bodies: std::sync::atomic::AtomicU64,
}

/// Columns of a run, in the order `row_run` reads them.
const RUN_COLS: &str = "id, routine, routine_name, agent, agent_name, project, session, trigger_kind, status, started_at, ended_at, cost_usd, summary, reason, prompt, from_agent, reply_to, hops, attempt, retry_at, retry_of, extra, kind";

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| said!("directory {}", dir.display()))?;
        let conn = Connection::open(dir.join("agents.db"))?;
        // kv holds provider keys (search, voice): the database is readable only by the owner; SQLite creates -wal/-shm with the
        // same permissions
        #[cfg(unix)]
        for f in ["agents.db", "agents.db-wal", "agents.db-shm"] {
            use std::os::unix::fs::PermissionsExt;
            let p = dir.join(f);
            if p.exists() { let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)); }
        }
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=3000; CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS runs (id TEXT PRIMARY KEY, routine TEXT, routine_name TEXT, agent TEXT NOT NULL, agent_name TEXT NOT NULL, project TEXT NOT NULL, session TEXT, trigger_kind TEXT NOT NULL, status TEXT NOT NULL, started_at INTEGER NOT NULL, ended_at INTEGER, cost_usd REAL NOT NULL DEFAULT 0, summary TEXT, reason TEXT, prompt TEXT);
            CREATE INDEX IF NOT EXISTS runs_started ON runs(started_at DESC);
            CREATE TABLE IF NOT EXISTS scheduled (id TEXT PRIMARY KEY, project TEXT NOT NULL, session TEXT NOT NULL, content TEXT NOT NULL, at INTEGER NOT NULL, status TEXT NOT NULL, created_at INTEGER NOT NULL, sent_at INTEGER, error TEXT, note TEXT);
            CREATE INDEX IF NOT EXISTS scheduled_at ON scheduled(status, at);")?;
        // a table from an early build — without note: add the column (a repeated ALTER fails with "duplicate column",
        // that is normal)
        let _ = conn.execute("ALTER TABLE scheduled ADD COLUMN note TEXT", []);
        // simple chat (simplechat.rs): chats and messages; incognito is not
        // written here
        conn.execute_batch("CREATE TABLE IF NOT EXISTS chats (id TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '', route TEXT NOT NULL, model TEXT NOT NULL, system TEXT NOT NULL DEFAULT '', tools TEXT NOT NULL DEFAULT '{}', created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, cost_usd REAL NOT NULL DEFAULT 0, tokens_in INTEGER NOT NULL DEFAULT 0, tokens_out INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE IF NOT EXISTS chat_messages (id TEXT PRIMARY KEY, chat TEXT NOT NULL, seq INTEGER NOT NULL, role TEXT NOT NULL, text TEXT NOT NULL DEFAULT '', attachments TEXT NOT NULL DEFAULT '[]', tools TEXT NOT NULL DEFAULT '[]', tokens_in INTEGER NOT NULL DEFAULT 0, tokens_out INTEGER NOT NULL DEFAULT 0, cost_usd REAL NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, error TEXT);
            CREATE INDEX IF NOT EXISTS chat_messages_chat ON chat_messages(chat, seq);")?;
        // mail between agents (routines.rs): sender, source run, chain length
        for ddl in ["ALTER TABLE runs ADD COLUMN from_agent TEXT", "ALTER TABLE runs ADD COLUMN reply_to TEXT", "ALTER TABLE runs ADD COLUMN hops INTEGER NOT NULL DEFAULT 0"] { let _ = conn.execute(ddl, []); }
        // notification channels (channels.rs): what waits to be delivered and what became of it
        conn.execute_batch("CREATE TABLE IF NOT EXISTS notify_outbox (id TEXT PRIMARY KEY, channel TEXT NOT NULL, kind TEXT NOT NULL, payload TEXT NOT NULL, tries INTEGER NOT NULL DEFAULT 0, next_at INTEGER NOT NULL, status TEXT NOT NULL, error TEXT, created_at INTEGER NOT NULL, done_at INTEGER);
            CREATE INDEX IF NOT EXISTS notify_outbox_due ON notify_outbox(status, next_at);")?;
        // the host's inbox of the bots (botinbox.rs): what the owner sends a bot's conversation, recorded first and delivered under
        // its number (`n`, never given twice: it starts at the moment the table was made, ms, and every start of the service raises
        // the counter to the moment of the start when it is behind it — a base put back from its copy, a backup or a snapshot of the
        // dataset rolled back, would give again the numbers given after the copy, and the adapter knows them; a number is never
        // larger than the moment it is given, fewer records than one a ms, so the new ones are ahead of every one given before) when
        // the workspace takes it; a scheduled message to a bot's conversation names its record (`inbox`)
        conn.execute_batch("CREATE TABLE IF NOT EXISTS bot_inbox (n INTEGER PRIMARY KEY AUTOINCREMENT, workspace TEXT NOT NULL, bot TEXT NOT NULL, chat TEXT NOT NULL, kind TEXT NOT NULL, body TEXT NOT NULL, request_id TEXT, state TEXT NOT NULL, tries INTEGER NOT NULL DEFAULT 0, next_at INTEGER NOT NULL, why TEXT, error TEXT, legacy INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, done_at INTEGER, retry_of INTEGER, scheduled TEXT, size INTEGER NOT NULL DEFAULT 0);
            CREATE UNIQUE INDEX IF NOT EXISTS bot_inbox_rid ON bot_inbox(bot, request_id);
            CREATE INDEX IF NOT EXISTS bot_inbox_state ON bot_inbox(state, next_at);")?;
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(1);
        conn.execute("INSERT INTO sqlite_sequence (name, seq) SELECT 'bot_inbox', ?1 WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'bot_inbox')", params![ms])?;
        conn.execute("UPDATE sqlite_sequence SET seq = MAX(seq, ?1) WHERE name = 'bot_inbox'", params![ms])?;
        // the ledger of the bots' requests to the host (botrequests.rs): a request by (bot, epoch, number, the time it was asked as the
        // workspace gives it — `AT_NONE` without one) — the decision is written before anything is done for it (`acted_at`), and the
        // outcome goes back to the adapter after (`answered_at`). A table keyed without the time (the candidate of the part, never
        // handed over under a tag) is dropped: its rows are not carried over
        let old: Option<String> = conn.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'bot_requests'", [], |r| r.get(0)).ok();
        if old.is_some_and(|s| !s.contains("PRIMARY KEY (bot, epoch, n, asked_at)")) { conn.execute_batch("DROP TABLE bot_requests;")?; }
        conn.execute_batch("CREATE TABLE IF NOT EXISTS bot_requests (bot TEXT NOT NULL, epoch TEXT NOT NULL, n INTEGER NOT NULL, workspace TEXT NOT NULL, kind TEXT NOT NULL, chat TEXT NOT NULL, data TEXT NOT NULL, state TEXT NOT NULL, reason TEXT, lim TEXT, asked_at INTEGER NOT NULL, decided_at INTEGER NOT NULL, acted_at INTEGER, answered_at INTEGER, answer TEXT, interrupted INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (bot, epoch, n, asked_at));
            CREATE INDEX IF NOT EXISTS bot_requests_ws ON bot_requests(workspace, decided_at);
            CREATE INDEX IF NOT EXISTS bot_requests_bot ON bot_requests(bot, decided_at);
            CREATE INDEX IF NOT EXISTS bot_requests_owed ON bot_requests(workspace) WHERE answered_at IS NULL;")?;
        let _ = conn.execute("ALTER TABLE scheduled ADD COLUMN inbox INTEGER", []);
        // the jobs of the bots and their runs (botjobs.rs): a job a bot set for itself or the owner set it — by a schedule of the
        // owner's clock (`cron`) or by a term (`at`, ms) —, the minute of its schedule handled last; a run: which minute or term,
        // when, what came of it and its class, the record of the host's inbox it went by. A record of the inbox that is a run of a job
        // names it (`run`): it has a count of its own, no card "not delivered", and its outcome goes to the run
        conn.execute_batch("CREATE TABLE IF NOT EXISTS bot_jobs (id INTEGER PRIMARY KEY AUTOINCREMENT, workspace TEXT NOT NULL, bot TEXT NOT NULL, made_by TEXT NOT NULL, chat TEXT, name TEXT NOT NULL, text TEXT NOT NULL, cron TEXT, at INTEGER, enabled INTEGER NOT NULL DEFAULT 1, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, last_run INTEGER, last_status TEXT, last_kind TEXT, last_at INTEGER, minute INTEGER, moved INTEGER NOT NULL DEFAULT 0, retry_at INTEGER, done INTEGER NOT NULL DEFAULT 0);
            CREATE INDEX IF NOT EXISTS bot_jobs_bot ON bot_jobs(bot);
            CREATE TABLE IF NOT EXISTS bot_job_runs (id INTEGER PRIMARY KEY AUTOINCREMENT, job INTEGER NOT NULL, bot TEXT NOT NULL, workspace TEXT NOT NULL, due INTEGER, at INTEGER NOT NULL, how TEXT NOT NULL, status TEXT NOT NULL, kind TEXT, reason TEXT, inbox INTEGER, updated_at INTEGER NOT NULL, told INTEGER NOT NULL DEFAULT 0);
            CREATE INDEX IF NOT EXISTS bot_job_runs_job ON bot_job_runs(job, at);
            CREATE INDEX IF NOT EXISTS bot_job_runs_bot ON bot_job_runs(bot, at);")?;
        conn.execute_batch(crate::rooms::TABLES)?;
        conn.execute_batch(crate::chatfiles::TABLES)?;
        conn.execute_batch(crate::msgrows::TABLES)?;
        conn.execute_batch(crate::readmarks::TABLES)?;
        conn.execute_batch(crate::notesover::TABLES)?;
        for ddl in crate::rooms::COLUMNS.iter().chain(&crate::msgrows::COLUMNS).chain(&crate::readmarks::COLUMNS) { let _ = conn.execute(ddl, []); }
        let _ = conn.execute("ALTER TABLE bot_inbox ADD COLUMN run INTEGER", []);
        // how the turn of a run ended: the record of a run its engine has waits for the adapter's word of it (`ends`); the run keeps it —
        // `turn`, when (`turn_at`), the start of its last message (`said`) —, and so does its job of its last run. Tables of before get
        // the columns (none — nothing waits, nothing known)
        for ddl in ["ALTER TABLE bot_inbox ADD COLUMN ends INTEGER NOT NULL DEFAULT 0", "ALTER TABLE bot_job_runs ADD COLUMN turn TEXT", "ALTER TABLE bot_job_runs ADD COLUMN turn_at INTEGER", "ALTER TABLE bot_job_runs ADD COLUMN said TEXT",
            "ALTER TABLE bot_jobs ADD COLUMN last_turn TEXT", "ALTER TABLE bot_jobs ADD COLUMN last_turn_at INTEGER", "ALTER TABLE bot_jobs ADD COLUMN last_said TEXT",
            // … when the owner was told last that the job fails (botjobs.rs `fault`): none — it does not, or a run went well since
            "ALTER TABLE bot_jobs ADD COLUMN fail_told_at INTEGER",
            // … where the result of its runs goes (`chat` — the conversation, as before; `channels`; `none`), and what became of a run's line
            // to the channels (botjobs.rs `channel_line`)
            "ALTER TABLE bot_jobs ADD COLUMN result_to TEXT NOT NULL DEFAULT 'chat'", "ALTER TABLE bot_job_runs ADD COLUMN line TEXT",
            // … and when that line went (`sent`): the limits of the notifications count it by that moment (a line of before has none —
            // the run's start stands for it)
            "ALTER TABLE bot_job_runs ADD COLUMN line_at INTEGER"] { let _ = conn.execute(ddl, []); }
        // when the adapter last said it has a record (`queued`): one it says nothing of for a week is "not delivered" (botinbox.rs);
        // a table of before gets the column (none — the record's last change counts)
        let _ = conn.execute("ALTER TABLE bot_inbox ADD COLUMN heard_at INTEGER", []);
        // what a record shows of its words, kept with it when it is made: its body — pictures are megabytes — is read only to
        // deliver it (botinbox.rs `preview_of`); a record of before, without it, shows them from its body
        let _ = conn.execute("ALTER TABLE bot_inbox ADD COLUMN preview TEXT", []);
        // the record went to the bot's common chat: "Retry" sends it to the common chat the bot has then (botinbox.rs)
        let _ = conn.execute("ALTER TABLE bot_inbox ADD COLUMN common INTEGER NOT NULL DEFAULT 0", []);
        conn.execute_batch(crate::flows::TABLES)?;
        for ddl in crate::flows::ADDED { let _ = conn.execute(ddl, []); }
        // honest runs: the attempt number and the time of the next retry, the first run of a retry chain, the
        // substitutions a retry needs again, the class of a failure or a skip
        for ddl in ["ALTER TABLE runs ADD COLUMN attempt INTEGER NOT NULL DEFAULT 0", "ALTER TABLE runs ADD COLUMN retry_at INTEGER", "ALTER TABLE runs ADD COLUMN retry_of TEXT", "ALTER TABLE runs ADD COLUMN extra TEXT", "ALTER TABLE runs ADD COLUMN kind TEXT"] { let _ = conn.execute(ddl, []); }
        // A scheduled message caught mid-send by a restart stayed "sending" for ever. One that was due within the last hour
        // goes out with the first tick; an older one is a leftover of some earlier crash — sent now it would surprise the
        // conversation, so it is closed with the reason (`cut_short`).
        let hour_ago = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) - 3600;
        let _ = conn.execute("UPDATE scheduled SET status = 'pending' WHERE status = 'sending' AND at >= ?1", params![hour_ago]);
        Ok(Self { conn: Mutex::new(conn), unread: Default::default(), #[cfg(test)] inbox_bodies: Default::default() })
    }
    /// … once the service knows which language its owner speaks: the reason is theirs to read.
    pub fn cut_short(&self) { let _ = self.conn.lock().unwrap_or_else(|p| p.into_inner()).execute("UPDATE scheduled SET status = 'failed', error = ?1 WHERE status = 'sending'", params![t!("sending was cut short by a service restart")]); }
    /// One change of the workflows: one transaction under the lock of the store; an error changes nothing. Nothing in `f` may ask the store
    /// again: its lock is held.
    pub fn tx<T>(&self, f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut c = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }
    /// A reading of several statements under one lock.
    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> { f(&self.conn.lock().unwrap_or_else(|p| p.into_inner())) }
    /// Routine runs (routines.rs): insert/update of the whole row, selection by filter, "hanging" ones, usage over a
    /// period.
    pub fn put_run(&self, r: &crate::routines::Run) -> Result<()> {
        self.conn.lock().unwrap().execute(
            &format!("INSERT INTO runs ({RUN_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)
             ON CONFLICT(id) DO UPDATE SET session = excluded.session, status = excluded.status, ended_at = excluded.ended_at, cost_usd = excluded.cost_usd, summary = excluded.summary, reason = excluded.reason, retry_at = excluded.retry_at, kind = excluded.kind"),
            params![r.id, r.routine, r.routine_name, r.agent, r.agent_name, r.project, r.session, r.trigger, r.status, r.started_at, r.ended_at, r.cost_usd, r.summary, r.reason, r.prompt, r.from_agent, r.reply_to, r.hops, r.attempt, r.retry_at, r.retry_of, r.extra, r.kind])?;
        Ok(())
    }
    /// Tests: a store that refuses writes, as with a full disk.
    #[cfg(test)]
    pub fn read_only(&self, on: bool) { let _ = self.conn.lock().unwrap().execute_batch(if on { "PRAGMA query_only = ON" } else { "PRAGMA query_only = OFF" }); }
    /// Runs of a routine that are still going (the overlap rule): started after `since` — an older row marked running
    /// is one whose last write was lost, not a run.
    pub fn running_for_routine(&self, routine: &str, since: i64) -> Result<i64> {
        Ok(self.conn.lock().unwrap().query_row("SELECT COUNT(*) FROM runs WHERE routine = ?1 AND status = 'running' AND started_at > ?2", params![routine, since], |r| r.get(0))?)
    }
    /// Failed runs whose retry is due. The caller clears the retry time (`clear_retry`) once the retry has been attempted.
    pub fn due_retries(&self, now: i64) -> Result<Vec<crate::routines::Run>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(&format!("SELECT {RUN_COLS} FROM runs WHERE retry_at IS NOT NULL AND retry_at <= ?1 ORDER BY retry_at"))?;
        let rows = st.query_map(params![now], row_run)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    pub fn clear_retry(&self, id: &str) -> Result<()> {
        self.conn.lock().unwrap().execute("UPDATE runs SET retry_at = NULL WHERE id = ?1", params![id])?;
        Ok(())
    }
    /// Forget finished runs older than `before`, keeping the newest `keep` whatever their age.
    pub fn prune_runs(&self, before: i64, keep: u32) -> Result<usize> {
        Ok(self.conn.lock().unwrap().execute("DELETE FROM runs WHERE started_at < ?1 AND status != 'running' AND retry_at IS NULL AND id NOT IN (SELECT id FROM runs ORDER BY started_at DESC LIMIT ?2)", params![before, keep])?)
    }
    pub fn runs(&self, routine: Option<&str>, agent: Option<&str>, limit: u32) -> Result<Vec<crate::routines::Run>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(&format!("SELECT {RUN_COLS} FROM runs WHERE (?1 IS NULL OR routine = ?1) AND (?2 IS NULL OR agent = ?2) ORDER BY started_at DESC LIMIT ?3"))?;
        let rows = st.query_map(params![routine, agent, limit], row_run)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    pub fn run(&self, id: &str) -> Result<Option<crate::routines::Run>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(&format!("SELECT {RUN_COLS} FROM runs WHERE id = ?1"))?;
        let mut rows = st.query_map(params![id], row_run)?;
        Ok(rows.next().transpose()?)
    }
    pub fn running_runs(&self) -> Result<Vec<crate::routines::Run>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(&format!("SELECT {RUN_COLS} FROM runs WHERE status = 'running' ORDER BY started_at"))?;
        let rows = st.query_map([], row_run)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    /// Scheduled messages (scheduled.rs): insert, list (by session or all pending), status update, deletion.
    pub fn put_scheduled(&self, m: &crate::scheduled::Scheduled) -> Result<()> {
        self.conn.lock().unwrap().execute("INSERT INTO scheduled (id, project, session, content, at, status, created_at, sent_at, error, note, inbox) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11) ON CONFLICT(id) DO UPDATE SET status = excluded.status, sent_at = excluded.sent_at, error = excluded.error, note = excluded.note, inbox = excluded.inbox",
            params![m.id, m.project, m.session, m.content, m.at, m.status, m.created_at, m.sent_at, m.error, m.note, m.inbox])?;
        Ok(())
    }
    pub fn scheduled(&self, project: Option<&str>, session: Option<&str>, pending_only: bool) -> Result<Vec<crate::scheduled::Scheduled>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare("SELECT id, project, session, content, at, status, created_at, sent_at, error, note, inbox FROM scheduled WHERE (?1 IS NULL OR project = ?1) AND (?2 IS NULL OR session = ?2) AND (?3 = 0 OR status = 'pending') ORDER BY at")?;
        let rows = st.query_map(params![project, session, pending_only as i64], |r| Ok(crate::scheduled::Scheduled { id: r.get(0)?, project: r.get(1)?, session: r.get(2)?, content: r.get(3)?, at: r.get(4)?, status: r.get(5)?, created_at: r.get(6)?, sent_at: r.get(7)?, error: r.get(8)?, note: r.get(9)?, inbox: r.get(10)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    pub fn delete_scheduled(&self, id: &str) -> Result<bool> { Ok(self.conn.lock().unwrap().execute("DELETE FROM scheduled WHERE id = ?1", params![id])? > 0) }
    /// Take all pending ones with at <= now for sending: the status changes atomically, the next tick
    /// will not see them.
    pub fn claim_due_scheduled(&self, now: i64) -> Result<Vec<crate::scheduled::Scheduled>> {
        let due = self.scheduled(None, None, true)?.into_iter().filter(|m| m.at <= now).collect::<Vec<_>>();
        let c = self.conn.lock().unwrap();
        let mut claimed = Vec::new();
        for m in due { if c.execute("UPDATE scheduled SET status = 'sending' WHERE id = ?1 AND status = 'pending'", params![m.id])? > 0 { claimed.push(m); } }
        Ok(claimed)
    }

    pub fn delete_run(&self, id: &str) -> Result<()> { self.conn.lock().unwrap().execute("DELETE FROM runs WHERE id = ?1", params![id])?; Ok(()) }
    /// The run a session belongs to, if a routine or an agent started it (the newest one).
    pub fn run_by_session(&self, session: &str) -> Result<Option<crate::routines::Run>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(&format!("SELECT {RUN_COLS} FROM runs WHERE session = ?1 ORDER BY started_at DESC LIMIT 1"))?;
        let mut rows = st.query_map(params![session], row_run)?;
        Ok(match rows.next() { Some(r) => Some(r?), None => None })
    }

    // ---- the host's inbox of the bots (botinbox.rs) ----
    /// A new record; its number, as the table gives it — None: the bot has a record of this request_id already (two requests with
    /// it at once: the second finds the first's). One of a conversation (bot and chat) that has an earlier record still open
    /// (`waiting`, `delivering`) is made waiting behind it — `why` `behind`, unless it has a word of its own — in the same
    /// statement: the records of one conversation go in the order of their numbers (botinbox.rs), and two made at once do not both
    /// take the head. A record of the owner's does not wait behind a run of a job (`run`): a run that waits for its try holds back
    /// nothing of the owner's.
    pub fn inbox_insert(&self, e: &crate::botinbox::Entry) -> Result<Option<i64>> {
        let c = self.conn.lock().unwrap();
        c.execute("INSERT INTO bot_inbox (workspace, bot, chat, kind, body, request_id, state, tries, next_at, why, error, legacy, created_at, updated_at, done_at, retry_of, scheduled, size, preview, common, run)
            SELECT ?1,?2,?3,?4,?5,?6, CASE WHEN a.ahead THEN 'waiting' ELSE ?7 END, ?8, ?9, CASE WHEN a.ahead AND ?10 IS NULL THEN 'behind' ELSE ?10 END, ?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21
            FROM (SELECT EXISTS (SELECT 1 FROM bot_inbox WHERE bot = ?2 AND chat = ?3 AND state IN ('waiting', 'delivering') AND (?21 IS NOT NULL OR ?4 IN ('opened', 'room') OR (run IS NULL AND kind NOT IN ('opened', 'room')))) AS ahead) a WHERE true
            ON CONFLICT (bot, request_id) DO NOTHING",
            params![e.workspace, e.bot, e.chat, e.kind, e.body.to_string(), e.request_id, e.state, e.tries, e.next_at, e.why, e.error, e.legacy, e.created_at, e.updated_at, e.done_at, e.retry_of, e.scheduled, e.size, (!e.preview.is_null()).then(|| e.preview.to_string()), e.common, e.run])?;
        Ok((c.changes() > 0).then(|| c.last_insert_rowid()))
    }
    /// A record as it is now, by its number. One closed (`delivered`, `removed`) keeps no body: what it shows is its preview.
    pub fn inbox_put(&self, e: &crate::botinbox::Entry) -> Result<()> {
        self.conn.lock().unwrap().execute("UPDATE bot_inbox SET state = ?2, tries = ?3, next_at = ?4, why = ?5, error = ?6, legacy = ?7, updated_at = ?8, done_at = ?9, heard_at = ?10, ends = ?11, body = CASE WHEN ?2 IN ('delivered', 'removed') AND preview IS NOT NULL THEN 'null' ELSE body END WHERE n = ?1", params![e.n, e.state, e.tries, e.next_at, e.why, e.error, e.legacy, e.updated_at, e.done_at, e.heard_at, e.ends])?;
        Ok(())
    }
    /// The records `cond` (SQL of botinbox.rs over the table's columns) picks, in the order it says — without their bodies
    /// (`body` Null): what they show is their preview; a record of before, without one, comes with its body.
    pub fn inbox_rows(&self, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<crate::botinbox::Entry>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(&format!("SELECT n, workspace, bot, chat, kind, CASE WHEN preview IS NULL THEN body ELSE 'null' END, request_id, state, tries, next_at, why, error, legacy, created_at, updated_at, done_at, retry_of, scheduled, size, heard_at, preview, common, run, ends FROM bot_inbox WHERE {cond}"))?;
        let rows = st.query_map(p, |r| Ok(crate::botinbox::Entry { n: r.get(0)?, workspace: r.get(1)?, bot: r.get(2)?, chat: r.get(3)?, kind: r.get(4)?, body: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or(Value::Null), request_id: r.get(6)?, state: r.get(7)?, tries: r.get(8)?, next_at: r.get(9)?,
            why: r.get(10)?, error: r.get(11)?, legacy: r.get(12)?, created_at: r.get(13)?, updated_at: r.get(14)?, done_at: r.get(15)?, retry_of: r.get(16)?, scheduled: r.get(17)?, size: r.get(18)?, heard_at: r.get(19)?,
            preview: r.get::<_, Option<String>>(20)?.and_then(|p| serde_json::from_str(&p).ok()).unwrap_or(Value::Null), common: r.get(21)?, run: r.get(22)?, ends: r.get(23)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
        #[cfg(test)]
        self.inbox_bodies.fetch_add(rows.iter().filter(|e| !e.body.is_null()).count() as u64, std::sync::atomic::Ordering::Relaxed);
        Ok(rows)
    }
    /// The body of record `n`, to deliver it or to record it anew; None — no such record, or one closed.
    pub fn inbox_body(&self, n: i64) -> Result<Option<Value>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare("SELECT body FROM bot_inbox WHERE n = ?1")?;
        let mut rows = st.query_map(params![n], |r| r.get::<_, String>(0))?;
        let body = match rows.next() { Some(b) => serde_json::from_str::<Value>(&b?).ok().filter(|v| !v.is_null()), None => None };
        #[cfg(test)]
        if body.is_some() { self.inbox_bodies.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
        Ok(body)
    }
    /// Record `n` and every later one of its conversation (bot and chat) that waits, in their order, recorded anew under new numbers
    /// in one change (botinbox.rs `renumber`: the adapter knows the number with another message): each old one closes (`removed`,
    /// `renumbered`), its request_id goes to its new one, and the new one waits — the first for its try, the rest behind it —, with
    /// its body, its day (`created_at`) and the old one's number (`retry_of`); a record of a run of a job stays the run's (`run`),
    /// and its run is told the new number. The pairs (old, new). The new one of `n` itself counts the old one's tries and one more —
    /// a number taken is a try that did not go (botinbox.rs `attempt` stops recording anew at `TRIES`): a workspace that calls every
    /// number taken cannot have the records of a conversation written anew without end. Those behind it start their tries anew, as
    /// before.
    pub fn inbox_renumber(&self, n: i64, now: i64) -> Result<Vec<(i64, i64)>> {
        let mut c = self.conn.lock().unwrap();
        let tx = c.transaction()?;
        let (bot, chat): (String, String) = tx.query_row("SELECT bot, chat FROM bot_inbox WHERE n = ?1", params![n], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let olds: Vec<i64> = { let mut st = tx.prepare("SELECT n FROM bot_inbox WHERE bot = ?1 AND chat = ?2 AND (n = ?3 OR (n > ?3 AND state = 'waiting')) ORDER BY n")?; let v = st.query_map(params![bot, chat, n], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?; v };
        let mut out = Vec::new();
        for (k, old) in olds.into_iter().enumerate() {
            let rid: Option<String> = tx.query_row("SELECT request_id FROM bot_inbox WHERE n = ?1", params![old], |r| r.get(0))?;
            tx.execute("UPDATE bot_inbox SET request_id = NULL WHERE n = ?1", params![old])?;
            tx.execute("INSERT INTO bot_inbox (workspace, bot, chat, kind, body, request_id, state, tries, next_at, why, error, legacy, created_at, updated_at, done_at, retry_of, scheduled, size, preview, common, run) SELECT workspace, bot, chat, kind, body, ?2, 'waiting', CASE WHEN ?4 IS NULL THEN tries + 1 ELSE 0 END, ?3, ?4, NULL, 0, created_at, ?3, NULL, n, scheduled, size, preview, common, run FROM bot_inbox WHERE n = ?1",
                params![old, rid, now, (k > 0).then_some("behind")])?;
            let new = tx.last_insert_rowid();
            tx.execute("UPDATE bot_job_runs SET inbox = ?2 WHERE inbox = ?1", params![old, new])?;
            tx.execute("UPDATE room_turns SET inbox = ?2 WHERE inbox = ?1", params![old, new])?;
            tx.execute("UPDATE msgr_words SET inbox = ?2 WHERE inbox = ?1", params![old, new])?;
            tx.execute("UPDATE bot_inbox SET state = 'removed', why = 'renumbered', error = NULL, done_at = ?2, updated_at = ?2, body = CASE WHEN preview IS NOT NULL THEN 'null' ELSE body END WHERE n = ?1", params![old, now])?;
            out.push((old, new));
        }
        tx.commit()?;
        Ok(out)
    }
    /// Record `n` moved from state `from` to `to`, when it is still in `from`: whether it was (one taker of a record at a time).
    pub fn inbox_claim(&self, n: i64, from: &str, to: &str, now: i64) -> Result<bool> {
        Ok(self.conn.lock().unwrap().execute("UPDATE bot_inbox SET state = ?3, updated_at = ?4 WHERE n = ?1 AND state = ?2", params![n, from, to, now])? > 0)
    }
    /// How many records `cond` picks, and the size of their bodies together.
    pub fn inbox_count(&self, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<(i64, i64)> {
        Ok(self.conn.lock().unwrap().query_row(&format!("SELECT COUNT(*), COALESCE(SUM(size), 0) FROM bot_inbox WHERE {cond}"), p, |r| Ok((r.get(0)?, r.get(1)?)))?)
    }
    /// A change of many records at once (SQL of botinbox.rs): how many it changed.
    pub fn inbox_exec(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<usize> { Ok(self.conn.lock().unwrap().execute(sql, p)?) }

    // ---- the ledger of the bots' requests to the host (botrequests.rs) ----
    /// A request decided, before anything is done for it: whether it went in — false: the ledger has it already.
    pub fn req_insert(&self, r: &crate::botrequests::Row) -> Result<bool> {
        let c = self.conn.lock().unwrap();
        c.execute("INSERT INTO bot_requests (bot, epoch, n, workspace, kind, chat, data, state, reason, lim, asked_at, decided_at, acted_at, answered_at, answer, interrupted) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16) ON CONFLICT (bot, epoch, n, asked_at) DO NOTHING",
            params![r.bot, r.epoch, r.n, r.workspace, r.kind, r.chat, r.data.to_string(), r.state, r.reason, r.limit, r.asked_at.unwrap_or(crate::botrequests::AT_NONE), r.decided_at, r.acted_at, r.answered_at, r.answer, r.interrupted])?;
        Ok(c.changes() > 0)
    }
    /// The requests `cond` (SQL of botrequests.rs over the table's columns) picks, in the order it says.
    pub fn req_rows(&self, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<crate::botrequests::Row>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(&format!("SELECT bot, epoch, n, workspace, kind, chat, data, state, reason, lim, asked_at, decided_at, acted_at, answered_at, answer, interrupted FROM bot_requests WHERE {cond}"))?;
        let rows = st.query_map(p, |r| Ok(crate::botrequests::Row { bot: r.get(0)?, epoch: r.get(1)?, n: r.get(2)?, workspace: r.get(3)?, kind: r.get(4)?, chat: r.get(5)?, data: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or(Value::Null), state: r.get(7)?, reason: r.get(8)?, limit: r.get(9)?,
            asked_at: Some(r.get::<_, i64>(10)?).filter(|a| *a >= 0), decided_at: r.get(11)?, acted_at: r.get(12)?, answered_at: r.get(13)?, answer: r.get(14)?, interrupted: r.get(15)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    /// The workspaces with a request whose outcome has not gone back (by the index of such rows: the base look of the hub asks
    /// it every 30 s).
    pub fn req_owed(&self) -> Result<Vec<String>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare("SELECT DISTINCT workspace FROM bot_requests WHERE answered_at IS NULL")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    /// How many requests `cond` picks.
    pub fn req_count(&self, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<i64> { Ok(self.conn.lock().unwrap().query_row(&format!("SELECT COUNT(*) FROM bot_requests WHERE {cond}"), p, |r| r.get(0))?) }
    /// A change of the ledger (SQL of botrequests.rs): how many it changed.
    pub fn req_exec(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<usize> { Ok(self.conn.lock().unwrap().execute(sql, p)?) }

    // ---- the jobs of the bots and their runs (botjobs.rs) ----
    /// A new job: its number.
    pub fn job_insert(&self, j: &crate::botjobs::Job) -> Result<i64> { add_job(&self.conn.lock().unwrap(), j) }
    /// A job as it is now, by its number: whether it is there.
    pub fn job_put(&self, j: &crate::botjobs::Job) -> Result<bool> {
        Ok(self.conn.lock().unwrap().execute("UPDATE bot_jobs SET chat = ?2, name = ?3, text = ?4, cron = ?5, at = ?6, enabled = ?7, updated_at = ?8, last_run = ?9, last_status = ?10, last_kind = ?11, last_at = ?12, minute = ?13, moved = ?14, retry_at = ?15, done = ?16, result_to = ?17, asks = ?18 WHERE id = ?1",
            params![j.id, j.chat, j.name, j.text, j.cron, j.at, j.enabled, j.updated_at, j.last_run, j.last_status, j.last_kind, j.last_at, j.minute, j.moved, j.retry_at, j.done, j.result_to, j.asks])? > 0)
    }
    /// The jobs `cond` (SQL of botjobs.rs over the table's columns) picks, in the order it says.
    pub fn jobs(&self, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<crate::botjobs::Job>> { jobs_in(&self.conn.lock().unwrap(), cond, p) }
    /// A new run of a job: its number.
    pub fn run_insert(&self, r: &crate::botjobs::JobRun) -> Result<i64> { add_run(&self.conn.lock().unwrap(), r) }
    /// A run as it is now, by its number.
    pub fn run_put(&self, r: &crate::botjobs::JobRun) -> Result<()> {
        self.conn.lock().unwrap().execute("UPDATE bot_job_runs SET status = ?2, kind = ?3, reason = ?4, inbox = ?5, updated_at = ?6, told = ?7 WHERE id = ?1", params![r.id, r.status, r.kind, r.reason, r.inbox, r.updated_at, r.told])?;
        Ok(())
    }
    /// The runs `cond` picks, in the order it says.
    pub fn job_runs(&self, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<crate::botjobs::JobRun>> { runs_in(&self.conn.lock().unwrap(), cond, p) }
    /// How many rows of `table` (`bot_jobs` or `bot_job_runs`) `cond` picks.
    pub fn jobs_count(&self, table: &str, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<i64> { Ok(self.conn.lock().unwrap().query_row(&format!("SELECT COUNT(*) FROM {table} WHERE {cond}"), p, |r| r.get(0))?) }
    /// A change of the jobs or of their runs (SQL of botjobs.rs): how many it changed.
    pub fn jobs_exec(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<usize> { Ok(self.conn.lock().unwrap().execute(sql, p)?) }

    // ---- delivery queue of the notification channels ----
    pub fn outbox_put(&self, j: &crate::channels::Job) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO notify_outbox (id, channel, kind, payload, tries, next_at, status, error, created_at, done_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
             ON CONFLICT(id) DO UPDATE SET payload = excluded.payload, tries = excluded.tries, next_at = excluded.next_at, status = excluded.status, error = excluded.error, created_at = excluded.created_at, done_at = excluded.done_at",
            params![j.id, j.channel, j.kind, serde_json::to_string(&j.msg)?, j.tries, j.next_at, j.status, j.error, j.created_at, j.done_at])?;
        Ok(())
    }
    /// A new job; one of its number that is there already stays as it is.
    pub fn outbox_add(&self, j: &crate::channels::Job) -> Result<()> {
        self.conn.lock().unwrap().execute("INSERT INTO notify_outbox (id, channel, kind, payload, tries, next_at, status, error, created_at, done_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT(id) DO NOTHING",
            params![j.id, j.channel, j.kind, serde_json::to_string(&j.msg)?, j.tries, j.next_at, j.status, j.error, j.created_at, j.done_at])?;
        Ok(())
    }
    fn outbox_rows(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<crate::channels::Job>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(sql)?;
        let rows = st.query_map(p, |r| Ok(crate::channels::Job { id: r.get(0)?, channel: r.get(1)?, kind: r.get(2)?, msg: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(), tries: r.get(4)?, next_at: r.get(5)?, status: r.get(6)?, error: r.get(7)?, created_at: r.get(8)?, done_at: r.get(9)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    pub fn outbox_job(&self, id: &str) -> Result<Option<crate::channels::Job>> {
        Ok(self.outbox_rows("SELECT id, channel, kind, payload, tries, next_at, status, error, created_at, done_at FROM notify_outbox WHERE id = ?1", &[&id])?.into_iter().next())
    }
    /// What is due for a channel: its waiting jobs whose time has come, oldest first. Asked channel by channel, so that
    /// a long queue of one does not stand in front of the others.
    pub fn outbox_due(&self, channel: &str, now: i64, limit: u32) -> Result<Vec<crate::channels::Job>> {
        self.outbox_rows("SELECT id, channel, kind, payload, tries, next_at, status, error, created_at, done_at FROM notify_outbox WHERE status = 'pending' AND channel = ?1 AND next_at <= ?2 ORDER BY created_at, rowid LIMIT ?3", &[&channel, &now, &limit])
    }
    /// Channels that have something waiting (a channel that is gone or switched off has its queue closed by the pump).
    pub fn outbox_channels(&self) -> Result<Vec<String>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare("SELECT DISTINCT channel FROM notify_outbox WHERE status = 'pending'")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    /// Take a waiting job to send it: from this moment nothing is folded into it, and what was folded a moment ago is in
    /// the row that comes back. None — somebody else has it, or it is gone.
    pub fn outbox_claim(&self, id: &str) -> Result<Option<crate::channels::Job>> {
        let n = self.conn.lock().unwrap().execute("UPDATE notify_outbox SET status = 'sending' WHERE id = ?1 AND status = 'pending'", params![id])?;
        if n == 0 { return Ok(None) }
        self.outbox_job(id)
    }
    /// The jobs that are being sent.
    pub fn outbox_sending(&self) -> Result<Vec<String>> { let c = self.conn.lock().unwrap(); let mut st = c.prepare("SELECT id FROM notify_outbox WHERE status = 'sending'")?; let l = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?; Ok(l) }
    /// Jobs that were being sent when the service stopped go back to waiting (they go on from the count they kept).
    pub fn outbox_revive(&self) -> Result<usize> { Ok(self.conn.lock().unwrap().execute("UPDATE notify_outbox SET status = 'pending' WHERE status = 'sending'", [])?) }
    /// Waiting jobs of a channel (the burst rule looks at them).
    pub fn outbox_pending(&self, channel: &str) -> Result<Vec<crate::channels::Job>> {
        self.outbox_rows("SELECT id, channel, kind, payload, tries, next_at, status, error, created_at, done_at FROM notify_outbox WHERE status = 'pending' AND channel = ?1 ORDER BY created_at, rowid", &[&channel])
    }
    /// The delivery journal of a channel, newest first.
    pub fn outbox_log(&self, channel: &str, limit: u32) -> Result<Vec<crate::channels::Job>> {
        self.outbox_rows("SELECT id, channel, kind, payload, tries, next_at, status, error, created_at, done_at FROM notify_outbox WHERE channel = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2", &[&channel, &limit])
    }
    pub fn outbox_sent_since(&self, channel: &str, since: i64) -> Result<i64> {
        Ok(self.conn.lock().unwrap().query_row("SELECT COUNT(*) FROM notify_outbox WHERE channel = ?1 AND status = 'sent' AND done_at >= ?2", params![channel, since], |r| r.get(0))?)
    }
    /// Finished jobs older than `before` go away; the newest `keep` of a channel stay as its journal.
    pub fn outbox_prune(&self, before: i64, keep: u32) -> Result<usize> {
        Ok(self.conn.lock().unwrap().execute("DELETE FROM notify_outbox WHERE status NOT IN ('pending', 'sending') AND created_at < ?1 AND id NOT IN (SELECT id FROM notify_outbox o2 WHERE o2.channel = notify_outbox.channel ORDER BY created_at DESC, rowid DESC LIMIT ?2)", params![before, keep])?)
    }
    pub fn outbox_drop_channel(&self, channel: &str) -> Result<()> { self.conn.lock().unwrap().execute("DELETE FROM notify_outbox WHERE channel = ?1", params![channel])?; Ok(()) }
    pub fn runs_cost_since(&self, routine: &str, since: i64) -> Result<f64> {
        let c = self.conn.lock().unwrap();
        Ok(c.query_row("SELECT COALESCE(SUM(cost_usd), 0) FROM runs WHERE routine = ?1 AND started_at >= ?2", params![routine, since], |r| r.get::<_, f64>(0))?)
    }
    /// Simple chat (simplechat.rs): chats and
    /// messages.
    pub fn chat_put(&self, c: &crate::simplechat::Chat) -> Result<()> {
        self.conn.lock().unwrap().execute("INSERT INTO chats (id, title, route, model, system, tools, created_at, updated_at, cost_usd, tokens_in, tokens_out) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11) ON CONFLICT(id) DO UPDATE SET title = excluded.title, route = excluded.route, model = excluded.model, system = excluded.system, tools = excluded.tools, updated_at = excluded.updated_at, cost_usd = excluded.cost_usd, tokens_in = excluded.tokens_in, tokens_out = excluded.tokens_out",
            params![c.id, c.title, c.route, c.model, c.system, serde_json::to_string(&c.tools)?, c.created_at, c.updated_at, c.cost_usd, c.tokens_in as i64, c.tokens_out as i64])?;
        Ok(())
    }
    pub fn chats(&self) -> Result<Vec<crate::simplechat::Chat>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare("SELECT c.id, c.title, c.route, c.model, c.system, c.tools, c.created_at, c.updated_at, c.cost_usd, c.tokens_in, c.tokens_out, (SELECT COUNT(*) FROM chat_messages m WHERE m.chat = c.id) FROM chats c ORDER BY updated_at DESC")?;
        let rows = st.query_map([], row_chat)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    pub fn chat_get(&self, id: &str) -> Result<Option<crate::simplechat::Chat>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare("SELECT c.id, c.title, c.route, c.model, c.system, c.tools, c.created_at, c.updated_at, c.cost_usd, c.tokens_in, c.tokens_out, (SELECT COUNT(*) FROM chat_messages m WHERE m.chat = c.id) FROM chats c WHERE c.id = ?1")?;
        let mut rows = st.query_map(params![id], row_chat)?;
        Ok(rows.next().transpose()?)
    }
    pub fn chat_delete(&self, id: &str) -> Result<bool> {
        let c = self.conn.lock().unwrap();
        c.execute("DELETE FROM chat_messages WHERE chat = ?1", params![id])?;
        c.execute("DELETE FROM read_simple WHERE chat = ?1", params![id])?;
        Ok(c.execute("DELETE FROM chats WHERE id = ?1", params![id])? > 0)
    }
    pub fn chat_msg_put(&self, m: &crate::simplechat::Message) -> Result<()> {
        self.conn.lock().unwrap().execute("INSERT INTO chat_messages (id, chat, seq, role, text, attachments, tools, tokens_in, tokens_out, cost_usd, created_at, error) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12) ON CONFLICT(id) DO UPDATE SET text = excluded.text, tools = excluded.tools, tokens_in = excluded.tokens_in, tokens_out = excluded.tokens_out, cost_usd = excluded.cost_usd, error = excluded.error",
            params![m.id, m.chat, m.seq as i64, m.role, m.text, serde_json::to_string(&m.attachments)?, serde_json::to_string(&m.tools)?, m.tokens_in as i64, m.tokens_out as i64, m.cost_usd, m.created_at, m.error])?;
        Ok(())
    }
    /// Cut the tail of a chat: the messages from `from_seq` on (an edited message with everything after it, an answer
    /// being regenerated).
    pub fn chat_msgs_cut(&self, chat: &str, from_seq: u64) -> Result<usize> {
        Ok(self.conn.lock().unwrap().execute("DELETE FROM chat_messages WHERE chat = ?1 AND seq >= ?2", params![chat, from_seq as i64])?)
    }
    /// Search across simple chat messages: a linear pass over the last `scan` messages, all words (case-insensitive,
    /// the Russian letter yo counted as ye — SQLite lower() does not know Cyrillic); one row per chat with the last
    /// match and their count.
    pub fn chat_search(&self, words: &[String], scan: usize) -> Result<Vec<serde_json::Value>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare("SELECT m.chat, m.id, m.seq, m.role, m.text, m.created_at, c.title, c.model FROM chat_messages m JOIN chats c ON c.id = m.chat ORDER BY m.created_at DESC LIMIT ?1")?;
        let rows = st.query_map(params![scan as i64], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, i64>(5)?, r.get::<_, String>(6)?, r.get::<_, String>(7)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut by_chat: std::collections::HashMap<String, serde_json::Value> = std::collections::HashMap::new();
        let mut order: Vec<String> = Vec::new();
        for (chat, id, seq, role, text, created, title, model) in rows {
            let n = crate::search::norm(&text);
            if !words.iter().all(|w| n.contains(w.as_str())) { continue }
            let ts = if created > 10_000_000_000 { created } else { created * 1000 };
            match by_chat.get_mut(&chat) {
                Some(v) => { v["count"] = serde_json::json!(v["count"].as_u64().unwrap_or(1) + 1); }
                None => { order.push(chat.clone()); by_chat.insert(chat.clone(), serde_json::json!({ "kind": "chat", "id": chat, "title": if title.trim().is_empty() { text.chars().take(48).collect::<String>() } else { title }, "model": model, "ts": ts, "mid": id, "seq": seq, "role": if role == "user" { "user" } else { "agent" }, "snippet": crate::search::snippet(&text, &words[0]), "count": 1 })); }
            }
        }
        Ok(order.into_iter().filter_map(|c| by_chat.remove(&c)).collect())
    }

    pub fn chat_msgs(&self, chat: &str) -> Result<Vec<crate::simplechat::Message>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare("SELECT id, chat, seq, role, text, attachments, tools, tokens_in, tokens_out, cost_usd, created_at, error FROM chat_messages WHERE chat = ?1 ORDER BY seq")?;
        let rows = st.query_map(params![chat], |r| Ok(crate::simplechat::Message {
            id: r.get(0)?, chat: r.get(1)?, seq: r.get::<_, i64>(2)? as u64, role: r.get(3)?, text: r.get(4)?,
            attachments: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(), tools: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or_default(),
            tokens_in: r.get::<_, i64>(7)? as u64, tokens_out: r.get::<_, i64>(8)? as u64, cost_usd: r.get(9)?, created_at: r.get(10)?, error: r.get(11)?,
        }))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    /// A record; None — there is none. A text that is no JSON is an error naming the key (`Unreadable`), not "none".
    pub fn get_kv(&self, key: &str) -> Result<Option<Value>> { self.read_kv(key) }
    /// A record as a `T`, strictly: what the owner entered is read so before it is changed and saved, and when the app asks for it. One
    /// that is there and is no `T` — an error too (`Unreadable`), told in the log once.
    pub fn read_kv<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        // (as bytes: a text a bad disk made no UTF-8 is as unreadable as one cut in the middle — not a failure of SQLite)
        let text = { let c = self.conn.lock().unwrap(); let mut st = c.prepare("SELECT CAST(value AS BLOB) FROM kv WHERE key = ?1")?; let mut rows = st.query(params![key])?; match rows.next()? { Some(r) => r.get::<_, Vec<u8>>(0)?, None => return Ok(None) } };
        match serde_json::from_slice::<Value>(&text).and_then(serde_json::from_value) {
            Ok(v) => Ok(Some(v)),
            Err(_) => { if self.unread.lock().unwrap().insert(key.to_string()) { tracing::warn!("the record {key} in the storage cannot be read"); } Err(Unreadable(key.to_string()).into()) }
        }
    }
    /// A record leniently: one that does not read counts as none (the log has a line of it: `read_kv`). For the service's own memories,
    /// which it makes anew and writes over, and for a reader that writes nothing of what it read.
    pub fn kv_or_default<T: DeserializeOwned + Default>(&self, key: &str) -> T { self.read_kv(key).ok().flatten().unwrap_or_default() }
    /// Tests: the text of a record as it stands, and one put there as it is (no JSON, say).
    #[cfg(test)]
    pub fn kv_text(&self, key: &str) -> Option<String> { self.conn.lock().unwrap().query_row("SELECT value FROM kv WHERE key = ?1", params![key], |r| r.get(0)).ok() }
    #[cfg(test)]
    pub fn put_text(&self, key: &str, text: &str) { self.conn.lock().unwrap().execute("INSERT INTO kv (key, value, updated_at) VALUES (?1, ?2, 0) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, text]).unwrap(); }
    /// SQL of a test's own (a trigger that makes a write fail, say).
    #[cfg(test)]
    pub fn exec_for_test(&self, sql: &str) -> Result<()> { self.conn.lock().unwrap().execute_batch(sql)?; Ok(()) }

    pub fn del_kv(&self, key: &str) -> Result<()> {
        self.conn.lock().unwrap().execute("DELETE FROM kv WHERE key = ?1", params![key])?;
        Ok(())
    }
    pub fn put_kv(&self, key: &str, value: &Value) -> Result<()> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
        self.conn.lock().unwrap().execute("INSERT INTO kv (key, value, updated_at) VALUES (?1, ?2, ?3) ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at", params![key, value.to_string(), now])?;
        Ok(())
    }
}

// ---- the jobs and their runs over a connection: within a change of the rooms too (`Store::tx`, roomjobs.rs), where the store cannot be asked ----

pub fn jobs_in(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<crate::botjobs::Job>> {
    let mut st = c.prepare(&format!("SELECT id, workspace, bot, made_by, chat, name, text, cron, at, enabled, created_at, updated_at, last_run, last_status, last_kind, last_at, minute, moved, retry_at, done, last_turn, last_turn_at, last_said, result_to, room, asks, rid FROM bot_jobs WHERE {cond}"))?;
    let rows = st.query_map(p, |r| Ok(crate::botjobs::Job { id: r.get(0)?, workspace: r.get(1)?, bot: r.get(2)?, made_by: r.get(3)?, chat: r.get(4)?, name: r.get(5)?, text: r.get(6)?, cron: r.get(7)?, at: r.get(8)?, enabled: r.get(9)?, created_at: r.get(10)?, updated_at: r.get(11)?,
        last_run: r.get(12)?, last_status: r.get(13)?, last_kind: r.get(14)?, last_at: r.get(15)?, minute: r.get(16)?, moved: r.get(17)?, retry_at: r.get(18)?, done: r.get(19)?, last_turn: r.get(20)?, last_turn_at: r.get(21)?, last_said: r.get(22)?, result_to: r.get(23)?, room: r.get(24)?, asks: r.get(25)?, rid: r.get(26)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}
pub fn add_job(c: &Connection, j: &crate::botjobs::Job) -> Result<i64> {
    c.execute("INSERT INTO bot_jobs (workspace, bot, made_by, chat, name, text, cron, at, enabled, created_at, updated_at, last_run, last_status, last_kind, last_at, minute, moved, retry_at, done, result_to, room, asks, rid) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)",
        params![j.workspace, j.bot, j.made_by, j.chat, j.name, j.text, j.cron, j.at, j.enabled, j.created_at, j.updated_at, j.last_run, j.last_status, j.last_kind, j.last_at, j.minute, j.moved, j.retry_at, j.done, j.result_to, j.room, j.asks, j.rid])?;
    Ok(c.last_insert_rowid())
}
pub fn runs_in(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<crate::botjobs::JobRun>> {
    let mut st = c.prepare(&format!("SELECT id, job, bot, workspace, due, at, how, status, kind, reason, inbox, updated_at, told, turn, turn_at, said, line, request FROM bot_job_runs WHERE {cond}"))?;
    let rows = st.query_map(p, |r| Ok(crate::botjobs::JobRun { id: r.get(0)?, job: r.get(1)?, bot: r.get(2)?, workspace: r.get(3)?, due: r.get(4)?, at: r.get(5)?, how: r.get(6)?, status: r.get(7)?, kind: r.get(8)?, reason: r.get(9)?, inbox: r.get(10)?, updated_at: r.get(11)?, told: r.get(12)?, turn: r.get(13)?, turn_at: r.get(14)?, said: r.get(15)?, line: r.get(16)?, request: r.get(17)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}
pub fn add_run(c: &Connection, r: &crate::botjobs::JobRun) -> Result<i64> {
    c.execute("INSERT INTO bot_job_runs (job, bot, workspace, due, at, how, status, kind, reason, inbox, updated_at, told, request) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
        params![r.job, r.bot, r.workspace, r.due, r.at, r.how, r.status, r.kind, r.reason, r.inbox, r.updated_at, r.told, r.request])?;
    Ok(c.last_insert_rowid())
}

fn row_chat(r: &rusqlite::Row) -> rusqlite::Result<crate::simplechat::Chat> {
    Ok(crate::simplechat::Chat {
        id: r.get(0)?, title: r.get(1)?, route: r.get(2)?, model: r.get(3)?, system: r.get(4)?, tools: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
        incognito: false, created_at: r.get(6)?, updated_at: r.get(7)?, cost_usd: r.get(8)?, tokens_in: r.get::<_, i64>(9)? as u64, tokens_out: r.get::<_, i64>(10)? as u64, messages: r.get::<_, i64>(11)? as u64,
    })
}

fn row_run(r: &rusqlite::Row) -> rusqlite::Result<crate::routines::Run> {
    Ok(crate::routines::Run {
        id: r.get(0)?, routine: r.get(1)?, routine_name: r.get(2)?, agent: r.get(3)?, agent_name: r.get(4)?, project: r.get(5)?, session: r.get(6)?, trigger: r.get(7)?, status: r.get(8)?,
        started_at: r.get(9)?, ended_at: r.get(10)?, cost_usd: r.get(11)?, summary: r.get(12)?, reason: r.get(13)?, prompt: r.get(14)?,
        from_agent: r.get(15)?, reply_to: r.get(16)?, hops: r.get::<_, i64>(17).unwrap_or(0).max(0) as u32,
        attempt: r.get::<_, i64>(18).unwrap_or(0).max(0) as u32, retry_at: r.get(19)?, retry_of: r.get(20)?, extra: r.get(21)?, kind: r.get(22)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kv_roundtrip() {
        let dir = std::env::temp_dir().join(format!("agents-store-{}", std::process::id()));
        let s = Store::open(&dir).unwrap();
        assert!(s.get_kv("x").unwrap().is_none());
        s.put_kv("x", &serde_json::json!({ "a": 1 })).unwrap();
        s.put_kv("x", &serde_json::json!({ "a": 2 })).unwrap();
        assert_eq!(s.get_kv("x").unwrap().unwrap()["a"], 2);
        s.del_kv("x").unwrap();
        s.del_kv("never-there").unwrap();
        assert!(s.get_kv("x").unwrap().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A record that is there and does not read is not "none": no JSON — cut in the middle, not even UTF-8 —, or not the shape its reader
    /// wants. The error is of a type of its own, names the record and quotes nothing of it; a failure of SQLite is another error; the lenient
    /// reader gets nothing of any of them.
    #[test]
    fn a_record_that_does_not_read_is_told_from_one_that_is_not_there() {
        let dir = std::env::temp_dir().join(format!("agents-store-unread-{}", std::process::id()));
        let s = Store::open(&dir).unwrap();
        type Hooks = Vec<std::collections::HashMap<String, String>>;
        assert!(s.read_kv::<Hooks>("routines").unwrap().is_none() && s.kv_or_default::<Hooks>("routines").is_empty());
        s.put_kv("routines", &serde_json::json!([{ "token": "rt_INVENTED" }])).unwrap();
        assert_eq!(s.read_kv::<Hooks>("routines").unwrap().unwrap()[0]["token"], "rt_INVENTED");
        let unread = |r: Result<()>| { let e = r.unwrap_err(); assert!(e.is::<Unreadable>(), "{e:#}"); format!("{e:#} {e:?}") };
        for text in ["[{\"token\": \"rt_INVENTED", "{\"token\": \"rt_INVENTED\"}", "[{\"token\": 7, \"was\": \"rt_INVENTED\"}]", "", "null"] {
            s.put_text("routines", text);
            let words = unread(s.read_kv::<Hooks>("routines").map(drop));
            assert!(words.starts_with("the list of routines in the storage cannot be read — it is left as it is, the changes were not accepted (record routines)") && !words.contains("INVENTED"), "{words}");
            assert!(s.kv_or_default::<Hooks>("routines").is_empty());
            assert_eq!(s.get_kv("routines").is_err(), serde_json::from_str::<Value>(text).is_err(), "{text}: as any JSON it reads or not");
            assert_eq!(s.kv_text("routines").as_deref(), Some(text));
        }
        // bytes that are no text at all: a page the disk spoiled
        s.exec_for_test("INSERT OR REPLACE INTO kv (key, value, updated_at) VALUES ('settings', CAST(X'7B22FF22' AS TEXT), 0)").unwrap();
        assert!(unread(s.get_kv("settings").map(drop)).starts_with("the record settings in the storage cannot be read — it is left as it is, the changes were not accepted"));
        // the store itself does not answer: that says nothing of the record
        s.exec_for_test("ALTER TABLE kv RENAME TO kv_away").unwrap();
        let e = s.get_kv("routines").unwrap_err();
        assert!(!e.is::<Unreadable>(), "{e:#}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A store an older service has left (roomrig/store169.sql: made by its own code) opens and keeps everything: each row of each table reads as it did, what was
    /// added since says "nothing yet", the rooms and the jobs load, and a second start changes nothing. The same press of the owner makes one schedule of a room,
    /// whoever asks twice.
    #[test]
    fn a_store_of_slice_169_opens_and_keeps_everything() {
        use crate::rooms::{self, COLUMNS};
        use crate::roomrules::{Is, State};
        let dir = std::env::temp_dir().join(format!("agents-store-169-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let list = |c: &Connection, sql: &str| -> Vec<String> { c.prepare(sql).unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap() };
        let rows = |c: &Connection, table: &str, cols: &[String]| list(c, &format!("SELECT {} FROM {table} ORDER BY rowid", cols.iter().map(|x| format!("quote(\"{x}\")")).collect::<Vec<_>>().join(" || ' ' || ")));
        let was: Vec<(String, Vec<String>, Vec<String>)> = {
            let c = Connection::open(dir.join("agents.db")).unwrap();
            c.execute_batch(include_str!("roomrig/store169.sql")).unwrap();
            list(&c, "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'").into_iter().map(|t| { let cols = list(&c, &format!("SELECT name FROM pragma_table_info('{t}')")); let r = rows(&c, &t, &cols); (t, cols, r) }).collect()
        };
        let there = |t: &str| was.iter().find(|x| x.0 == t).map_or(0, |x| x.2.len());
        assert_eq!(["rooms", "room_members", "room_feed", "room_requests", "room_turns", "room_gone", "bot_jobs", "bot_job_runs", "bot_inbox"].map(there), [2, 6, 14, 4, 9, 1, 3, 1, 8]);
        for start in 1..=2 {
            let s = Store::open(&dir).unwrap();
            s.read(|c| {
                for (t, cols, r) in &was { assert_eq!(rows(c, t, cols), *r, "{t}, start {start}"); }
                // ALTER TABLE t ADD COLUMN c TYPE [NOT NULL DEFAULT d]
                for w in COLUMNS.iter().filter(|d| d.starts_with("ALTER")).map(|d| d.split_whitespace().collect::<Vec<_>>()) {
                    let nothing = match w.last() { Some(&"0") if w[6] == "REAL" => "0.0", Some(d) if w.contains(&"DEFAULT") => d, _ => "NULL" };
                    assert_eq!(list(c, &format!("SELECT DISTINCT quote({}) FROM {}", w[5], w[2])), [nothing], "{w:?}");
                }
                assert_eq!(list(c, "SELECT CAST((SELECT COUNT(*) FROM room_files) + (SELECT COUNT(*) FROM room_litter) AS TEXT)"), ["0"]);
                let all = rooms::rooms(c, "1 ORDER BY id", &[])?;
                assert_eq!(all.iter().map(|r| (r.name.as_str(), r.n, r.bots().len(), r.members.len(), r.about.as_str(), r.about_at, r.anew)).collect::<Vec<_>>(), [("Release 1.4", 12, 2, 3, "", 0, 0), ("Digests", 2, 2, 3, "", 0, 0)]);
                assert!(all.iter().flat_map(|r| &r.members).all(|m| (m.since, m.about_at) == (0, 0)) && all[0].members[2].kept.as_ref().is_some_and(|k| k["name"] == "Lira"));
                let lines = rooms::lines(c, "room = ?1 ORDER BY n", &[&all[0].id])?;
                assert_eq!((lines.len(), lines[0].data["files"][0]["file"].as_str(), rooms::line_at(c, &all[0].id, 12)?.map(|l| l.data["code"].clone())), (12, Some("m1-0.png"), Some(serde_json::json!("gone"))));
                let (q, open) = (rooms::newest(c, &all[0].id)?.unwrap(), rooms::newest(c, &all[1].id)?.unwrap());
                assert_eq!((q.q.state, q.q.why, q.q.left.len(), q.job, open.q.state, open.job), (State::Limit, crate::roomrules::DAY, 1, None, State::Open, None));
                assert_eq!(rooms::rows(c, "state != 'done'", &[])?.iter().map(|t| (t.room.as_str(), t.is, t.hush)).collect::<Vec<_>>(), [("rm_b", Is::Sent, false)]);
                Ok(())
            }).unwrap();
            assert_eq!(s.jobs("1 ORDER BY id", &[]).unwrap().iter().map(|j| (j.name.as_str(), j.room.as_str(), j.asks.as_str(), j.rid.as_deref())).collect::<Vec<_>>(), [("Morning digest", "", "lead", None), ("Remind of the release", "", "lead", None), ("A single check", "", "lead", None)]);
            assert_eq!(s.job_runs("1", &[]).unwrap().iter().map(|r| (r.status.as_str(), r.request)).collect::<Vec<_>>(), [("delivered", None)]);
        }
        let s = Store::open(&dir).unwrap();
        let of = |room: &str| { let j = s.jobs("id = 2", &[]).unwrap().pop().unwrap(); crate::botjobs::Job { bot: String::new(), room: room.into(), asks: "all".into(), rid: Some("q2w5e8r1t4y7u0i3".into()), ..j } };
        let n = s.job_insert(&of("rm_b")).unwrap();
        assert!(s.job_insert(&of("rm_b")).is_err() && s.job_insert(&of("rm_0123456789ab")).is_ok(), "one press, one schedule in a room");
        let mut j = s.jobs("id = ?1", &[&n]).unwrap().pop().unwrap();
        assert_eq!((j.room.as_str(), j.asks.as_str(), j.rid.as_deref()), ("rm_b", "all", Some("q2w5e8r1t4y7u0i3")));
        j.asks = "lead".into();
        assert!(s.job_put(&j).unwrap() && s.jobs("id = ?1", &[&n]).unwrap()[0].asks == "lead");
        let r = crate::botjobs::JobRun { request: Some(7), ..s.job_runs("1", &[]).unwrap().pop().unwrap() };
        let k = s.run_insert(&r).unwrap();
        assert_eq!(s.job_runs("id = ?1", &[&k]).unwrap()[0].request, Some(7));
        assert!(serde_json::to_value(&r).unwrap().get("request").is_none(), "the routes of a bot's jobs say what they said");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The ledger of the bots' requests knows a request by its time too: a table of the candidate, keyed without it, is dropped at
    /// the opening, and the one made in its place takes the same number with another time.
    #[test]
    fn a_ledger_keyed_without_the_time_is_made_anew() {
        let dir = std::env::temp_dir().join(format!("agents-store-req-{}", std::process::id()));
        Store::open(&dir).unwrap();
        { let c = Connection::open(dir.join("agents.db")).unwrap(); c.execute_batch("DROP TABLE bot_requests; CREATE TABLE bot_requests (bot TEXT NOT NULL, epoch TEXT NOT NULL, n INTEGER NOT NULL, PRIMARY KEY (bot, epoch, n)); INSERT INTO bot_requests VALUES ('a1b2c3d4e5f6', 'k3', 7);").unwrap(); }
        let s = Store::open(&dir).unwrap();
        let row = |at: Option<i64>| crate::botrequests::Row { bot: "a1b2c3d4e5f6".into(), epoch: "k3".into(), n: 7, workspace: "ws".into(), kind: "notify".into(), chat: "c1".into(), data: serde_json::json!({}), state: "done".into(), reason: None, limit: None, asked_at: at, decided_at: 1, acted_at: None, answered_at: None, answer: None, interrupted: false };
        assert_eq!((s.req_insert(&row(Some(5))).unwrap(), s.req_insert(&row(Some(6))).unwrap(), s.req_insert(&row(None)).unwrap(), s.req_insert(&row(Some(5))).unwrap(), s.req_insert(&row(None)).unwrap()), (true, true, true, false, false));
        assert_eq!(s.req_rows("n = 7 ORDER BY asked_at", &[]).unwrap().into_iter().map(|r| r.asked_at).collect::<Vec<_>>(), [None, Some(5), Some(6)]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
