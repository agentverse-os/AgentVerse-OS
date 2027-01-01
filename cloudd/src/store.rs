//! Core state in SQLite (`tank/core`) and the secret store: encrypted age blobs under the host master key (2.9,
//! 3.5).

use crate::model::{AppState, Grant, ProjectState, UsageBucket, UsageRow, UsageSummary, UsageTotals};
use anyhow::{anyhow, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
    identity: Arc<age::x25519::Identity>,
    /// The database file, and a second connection to it (opened when first needed) for the one write that must not hold the
    /// shared connection while it waits for the database: the counted code guesses (`login_apply_aside`).
    path: Arc<PathBuf>,
    aside: Arc<Mutex<Option<Connection>>>,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS projects (
  name TEXT PRIMARY KEY, subnet_index INTEGER NOT NULL UNIQUE, coder_workspace_id TEXT, spec TEXT NOT NULL, created_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS apps (
  name TEXT PRIMARY KEY, manifest TEXT NOT NULL, port INTEGER, komodo_stack_id TEXT, installed_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS grants (
  project TEXT NOT NULL, capability TEXT NOT NULL, app TEXT NOT NULL, granted_at TEXT NOT NULL, PRIMARY KEY (project, capability));
CREATE TABLE IF NOT EXISTS secrets (
  scope TEXT NOT NULL, key TEXT NOT NULL, blob BLOB NOT NULL, updated_at TEXT NOT NULL, PRIMARY KEY (scope, key));
CREATE TABLE IF NOT EXISTS kv (
  key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS app_links (
  consumer TEXT NOT NULL, provider TEXT NOT NULL, created_at TEXT NOT NULL, PRIMARY KEY (consumer, provider));
CREATE TABLE IF NOT EXISTS events (
  id INTEGER PRIMARY KEY AUTOINCREMENT, at TEXT NOT NULL, kind TEXT NOT NULL, subject TEXT NOT NULL, message TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS llm_usage (
  project TEXT NOT NULL, session TEXT NOT NULL, seq INTEGER NOT NULL, ts INTEGER NOT NULL, agent TEXT NOT NULL, model TEXT,
  input INTEGER NOT NULL, output INTEGER NOT NULL, cache_read INTEGER NOT NULL, cache_create INTEGER NOT NULL,
  cost_usd REAL NOT NULL, duration_ms INTEGER, num_turns INTEGER, source TEXT NOT NULL, PRIMARY KEY (project, session, seq));
CREATE INDEX IF NOT EXISTS llm_usage_ts ON llm_usage(ts);
CREATE TABLE IF NOT EXISTS hosts (
  name TEXT PRIMARY KEY, state TEXT NOT NULL, created_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS login_devices (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL, created_at INTEGER NOT NULL, created_via TEXT NOT NULL,
  credential_id BLOB UNIQUE, public_key BLOB, algorithm INTEGER, sign_count INTEGER NOT NULL DEFAULT 0,
  backup_eligible INTEGER NOT NULL DEFAULT 0, backup_state INTEGER NOT NULL DEFAULT 0, transports TEXT NOT NULL DEFAULT '[]',
  last_used_at INTEGER, user_agent TEXT NOT NULL DEFAULT '', disabled_at INTEGER);
CREATE TABLE IF NOT EXISTS login_sessions (
  id TEXT PRIMARY KEY, token_hash BLOB NOT NULL UNIQUE, device_id TEXT NOT NULL, created_at INTEGER NOT NULL, last_seen_at INTEGER NOT NULL,
  expires_at INTEGER, host TEXT NOT NULL, revoked_at INTEGER);
CREATE TABLE IF NOT EXISTS login_codes (
  id TEXT PRIMARY KEY, salt BLOB NOT NULL, code_hash BLOB NOT NULL, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL, issued_by TEXT NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0, used_at INTEGER, used_by_device TEXT, without_key INTEGER NOT NULL DEFAULT 0);
"#;

pub fn now() -> String {
    time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339).unwrap_or_default()
}

impl Store {
    pub fn open(db_path: &Path, age_key_path: &Path) -> Result<Self> {
        if let Some(dir) = db_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(db_path).with_context(|| said!("opening {}", db_path.display()))?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
        conn.execute_batch(SCHEMA)?;
        let identity = load_or_create_identity(age_key_path)?;
        Ok(Self { conn: Arc::new(Mutex::new(conn)), identity: Arc::new(identity), path: Arc::new(db_path.to_path_buf()), aside: Arc::new(Mutex::new(None)) })
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let c = self.conn.lock().map_err(|_| anyhow!("store mutex poisoned"))?;
        f(&c)
    }

    /// Tests: a ledger that cannot be read, as with a damaged file.
    #[cfg(test)]
    pub fn break_ledger(&self) { let _ = self.with(|c| Ok(c.execute_batch("DROP TABLE llm_usage")?)); }

    // ---- projects ----
    pub fn list_projects(&self) -> Result<Vec<ProjectState>> {
        self.with(|c| {
            let mut st = c.prepare("SELECT name, subnet_index, coder_workspace_id, spec, created_at FROM projects ORDER BY name")?;
            let rows = st.query_map([], row_project)?;
            rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
        })
    }
    pub fn get_project(&self, name: &str) -> Result<Option<ProjectState>> {
        self.with(|c| {
            c.query_row("SELECT name, subnet_index, coder_workspace_id, spec, created_at FROM projects WHERE name=?1", [name], row_project)
                .optional()
                .map_err(Into::into)
        })
    }
    pub fn upsert_project(&self, p: &ProjectState) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO projects(name, subnet_index, coder_workspace_id, spec, created_at) VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(name) DO UPDATE SET coder_workspace_id=excluded.coder_workspace_id, spec=excluded.spec",
                params![p.name, p.subnet_index, p.coder_workspace_id.map(|u| u.to_string()), serde_json::to_string(&p.spec)?, p.created_at],
            )?;
            Ok(())
        })
    }
    pub fn delete_project(&self, name: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM grants WHERE project=?1", [name])?;
            c.execute("DELETE FROM secrets WHERE scope=?1", [format!("project:{name}")])?;
            c.execute("DELETE FROM projects WHERE name=?1", [name])?;
            Ok(())
        })
    }
    /// Free third octet of a project subnet (1..=254).
    pub fn next_subnet_index(&self) -> Result<u8> {
        self.with(|c| {
            let mut st = c.prepare("SELECT subnet_index FROM projects")?;
            let used: std::collections::HashSet<i64> = st.query_map([], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
            (1..=254i64).find(|i| !used.contains(i)).map(|i| i as u8).ok_or_else(|| anyhow!(said!("there are no free project subnets")))
        })
    }

    // ---- apps ----
    pub fn list_apps(&self) -> Result<Vec<AppState>> {
        self.with(|c| {
            let mut st = c.prepare("SELECT name, manifest, port, komodo_stack_id, installed_at FROM apps ORDER BY name")?;
            let rows = st.query_map([], row_app)?;
            rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
        })
    }
    pub fn get_app(&self, name: &str) -> Result<Option<AppState>> {
        self.with(|c| {
            c.query_row("SELECT name, manifest, port, komodo_stack_id, installed_at FROM apps WHERE name=?1", [name], row_app)
                .optional()
                .map_err(Into::into)
        })
    }
    pub fn upsert_app(&self, a: &AppState) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO apps(name, manifest, port, komodo_stack_id, installed_at) VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(name) DO UPDATE SET manifest=excluded.manifest, port=excluded.port, komodo_stack_id=excluded.komodo_stack_id",
                params![a.name, serde_json::to_string(&a.manifest)?, a.port, a.komodo_stack_id, a.installed_at],
            )?;
            Ok(())
        })
    }
    /// Removal of the install record. App secrets (`app:<name>`) are kept deliberately: a reinstall brings back the
    /// same passwords; only purge in Service::app_remove wipes them completely.
    pub fn delete_app(&self, name: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM grants WHERE app=?1", [name])?;
            c.execute("DELETE FROM apps WHERE name=?1", [name])?;
            Ok(())
        })
    }
    pub fn used_ports(&self) -> Result<Vec<u16>> {
        self.with(|c| {
            let mut st = c.prepare("SELECT port FROM apps WHERE port IS NOT NULL")?;
            let v = st.query_map([], |r| r.get::<_, i64>(0))?.collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(v.into_iter().map(|p| p as u16).collect())
        })
    }

    // ---- grants ----
    pub fn list_grants(&self, project: Option<&str>) -> Result<Vec<Grant>> {
        self.with(|c| {
            let mut out = Vec::new();
            let mut push = |r: &rusqlite::Row| -> rusqlite::Result<()> {
                out.push(Grant { project: r.get(0)?, capability: r.get(1)?, app: r.get(2)?, granted_at: r.get(3)? });
                Ok(())
            };
            match project {
                Some(p) => {
                    let mut st = c.prepare("SELECT project, capability, app, granted_at FROM grants WHERE project=?1 ORDER BY capability")?;
                    let mut rows = st.query([p])?;
                    while let Some(r) = rows.next()? { push(r)?; }
                }
                None => {
                    let mut st = c.prepare("SELECT project, capability, app, granted_at FROM grants ORDER BY project, capability")?;
                    let mut rows = st.query([])?;
                    while let Some(r) = rows.next()? { push(r)?; }
                }
            }
            Ok(out)
        })
    }
    pub fn put_grant(&self, g: &Grant) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT OR REPLACE INTO grants(project, capability, app, granted_at) VALUES(?1,?2,?3,?4)",
                params![g.project, g.capability, g.app, g.granted_at],
            )?;
            Ok(())
        })
    }
    pub fn delete_grant(&self, project: &str, capability: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM grants WHERE project=?1 AND capability=?2", params![project, capability])?;
            Ok(())
        })
    }

    // ---- app links (consumer → provider) ----
    pub fn list_links(&self) -> Result<Vec<crate::model::AppLink>> {
        self.with(|c| {
            let mut out = Vec::new();
            let mut st = c.prepare("SELECT consumer, provider, created_at FROM app_links ORDER BY consumer, provider")?;
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                out.push(crate::model::AppLink { consumer: r.get(0)?, provider: r.get(1)?, created_at: r.get(2)? });
            }
            Ok(out)
        })
    }
    pub fn put_link(&self, l: &crate::model::AppLink) -> Result<()> {
        self.with(|c| {
            c.execute("INSERT OR REPLACE INTO app_links(consumer, provider, created_at) VALUES(?1,?2,?3)", params![l.consumer, l.provider, l.created_at])?;
            Ok(())
        })
    }
    pub fn delete_link(&self, consumer: &str, provider: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM app_links WHERE consumer=?1 AND provider=?2", params![consumer, provider])?;
            Ok(())
        })
    }

    // ---- secrets (age) ----
    pub fn put_secret(&self, scope: &str, key: &str, value: &str) -> Result<()> {
        let blob = encrypt(&self.identity.to_public(), value.as_bytes())?;
        self.with(|c| {
            c.execute(
                "INSERT OR REPLACE INTO secrets(scope, key, blob, updated_at) VALUES(?1,?2,?3,?4)",
                params![scope, key, blob, now()],
            )?;
            Ok(())
        })
    }
    pub fn get_secret(&self, scope: &str, key: &str) -> Result<Option<String>> {
        let blob: Option<Vec<u8>> = self.with(|c| {
            c.query_row("SELECT blob FROM secrets WHERE scope=?1 AND key=?2", params![scope, key], |r| r.get(0))
                .optional()
                .map_err(Into::into)
        })?;
        match blob {
            Some(b) => Ok(Some(String::from_utf8(decrypt(&self.identity, &b)?)?)),
            None => Ok(None),
        }
    }
    pub fn delete_secrets(&self, scope: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM secrets WHERE scope=?1", [scope])?;
            Ok(())
        })
    }
    pub fn delete_secret(&self, scope: &str, key: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM secrets WHERE scope=?1 AND key=?2", params![scope, key])?;
            Ok(())
        })
    }
    pub fn list_secret_keys(&self, scope: &str) -> Result<Vec<String>> {
        self.with(|c| {
            let mut st = c.prepare("SELECT key FROM secrets WHERE scope=?1 ORDER BY key")?;
            let v = st.query_map([scope], |r| r.get(0))?.collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(v)
        })
    }

    // ---- kv: Desktop settings and other small JSON documents of the core
    // ----
    /// Dev server previews — a list in kv `previews`
    pub fn previews(&self) -> Result<Vec<crate::model::Preview>> {
        Ok(self.get_kv("previews")?.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default())
    }
    pub fn put_previews(&self, list: &[crate::model::Preview]) -> Result<()> { self.put_kv("previews", &serde_json::to_value(list)?) }
    pub fn get_kv(&self, key: &str) -> Result<Option<serde_json::Value>> {
        let v: Option<String> = self.with(|c| c.query_row("SELECT value FROM kv WHERE key=?1", [key], |r| r.get(0)).optional().map_err(Into::into))?;
        Ok(v.and_then(|s| serde_json::from_str(&s).ok()))
    }
    /// The stored text of a kv entry as it is: a value that is not JSON is not "absent" here (the panel login reads its mode
    /// with this — a damaged value must not read as "no login").
    pub fn get_kv_raw(&self, key: &str) -> Result<Option<String>> {
        self.with(|c| c.query_row("SELECT value FROM kv WHERE key=?1", [key], |r| r.get(0)).optional().map_err(Into::into))
    }
    pub fn put_kv(&self, key: &str, value: &serde_json::Value) -> Result<()> {
        self.with(|c| {
            c.execute("INSERT OR REPLACE INTO kv(key, value, updated_at) VALUES(?1,?2,?3)", params![key, serde_json::to_string(value)?, now()])?;
            Ok(())
        })
    }

    // ---- owner's servers: the record is one JSON document, the token lives in the secrets ----
    pub fn list_hosts(&self) -> Result<Vec<crate::model::HostState>> {
        self.with(|c| {
            let mut st = c.prepare("SELECT state FROM hosts ORDER BY name")?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.filter_map(|r| r.ok()).filter_map(|s| serde_json::from_str(&s).ok()).collect())
        })
    }
    pub fn get_host(&self, name: &str) -> Result<Option<crate::model::HostState>> {
        let v: Option<String> = self.with(|c| c.query_row("SELECT state FROM hosts WHERE name=?1", [name], |r| r.get(0)).optional().map_err(Into::into))?;
        Ok(v.and_then(|s| serde_json::from_str(&s).ok()))
    }
    pub fn put_host(&self, h: &crate::model::HostState) -> Result<()> {
        self.with(|c| {
            c.execute("INSERT INTO hosts(name, state, created_at) VALUES(?1,?2,?3) ON CONFLICT(name) DO UPDATE SET state=excluded.state", params![h.name, serde_json::to_string(h)?, h.created_at])?;
            Ok(())
        })
    }
    pub fn delete_host(&self, name: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM grants WHERE project=?1", [name])?;
            c.execute("DELETE FROM secrets WHERE scope=?1 OR scope LIKE ?2", params![format!("host:{name}"), format!("project:{name}:%")])?;
            c.execute("DELETE FROM hosts WHERE name=?1", [name])?;
            Ok(())
        })
    }
    pub fn kv_prefix(&self, prefix: &str) -> Result<Vec<(String, serde_json::Value)>> {
        self.with(|c| {
            let mut st = c.prepare("SELECT key, value FROM kv WHERE key LIKE ?1")?;
            let rows = st.query_map([format!("{}%", prefix.replace('%', "\\%").replace('_', "\\_"))], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            Ok(rows.filter_map(|r| r.ok()).filter_map(|(k, v)| serde_json::from_str(&v).ok().map(|v| (k, v))).collect())
        })
    }
    /// When the entry was last written (RFC 3339).
    pub fn kv_changed_at(&self, key: &str) -> Result<Option<String>> {
        self.with(|c| c.query_row("SELECT updated_at FROM kv WHERE key=?1", [key], |r| r.get(0)).optional().map_err(Into::into))
    }
    pub fn delete_kv(&self, key: &str) -> Result<()> {
        self.with(|c| { c.execute("DELETE FROM kv WHERE key=?1", [key])?; Ok(()) })
    }
    /// Take an entry away while it still says `value`; true — this call did. What two processes hand each other (a command and
    /// the running core) is taken by one of them.
    pub fn delete_kv_if(&self, key: &str, value: &serde_json::Value) -> Result<bool> {
        self.update_kv(key, |doc: &mut Option<serde_json::Value>| { let same = doc.as_ref() == Some(value); if same { *doc = None; } same })
    }
    /// One document read, changed by `f` and written back in one transaction: what another process of the core (a command
    /// beside the running one) wrote is never lost. A missing or unreadable value is the default one; nothing is written
    /// when `f` changed nothing, and a document that has become `null` (an `Option` emptied) is taken away. `f` must not use
    /// the store.
    pub fn update_kv<T, R>(&self, key: &str, f: impl FnOnce(&mut T) -> R) -> Result<R>
    where T: Default + Clone + PartialEq + serde::Serialize + serde::de::DeserializeOwned {
        self.with(|c| {
            let tx = rusqlite::Transaction::new_unchecked(c, rusqlite::TransactionBehavior::Immediate)?;
            let old: Option<String> = tx.query_row("SELECT value FROM kv WHERE key=?1", [key], |r| r.get(0)).optional()?;
            let mut doc: T = old.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
            let was = doc.clone();
            let r = f(&mut doc);
            if doc != was {
                match serde_json::to_value(&doc)? {
                    serde_json::Value::Null => { tx.execute("DELETE FROM kv WHERE key=?1", [key])?; }
                    v => { tx.execute("INSERT OR REPLACE INTO kv(key, value, updated_at) VALUES(?1,?2,?3)", params![key, serde_json::to_string(&v)?, now()])?; }
                }
            }
            tx.commit()?;
            Ok(r)
        })
    }

    // ---- panel login (login.rs): devices, sessions, pairing codes. Times are unix seconds. Only `login.rs` writes
    // here, one transaction per change ----
    /// Enabled devices, sessions not revoked, codes not used — what the core keeps in memory.
    pub fn login_rows(&self) -> Result<(Vec<crate::login::Device>, Vec<crate::login::SessionRow>, Vec<crate::login::CodeRow>)> {
        self.with(|c| {
            let mut st = c.prepare("SELECT id, name, kind, created_at, created_via, credential_id, public_key, algorithm, sign_count, backup_eligible, backup_state, transports, last_used_at, user_agent FROM login_devices WHERE disabled_at IS NULL ORDER BY created_at, id")?;
            let devices = st.query_map([], |r| {
                let kind: String = r.get(2)?;
                let transports: String = r.get(11)?;
                Ok(crate::login::Device {
                    id: r.get(0)?, name: r.get(1)?, kind: crate::login::DeviceKind::parse(&kind).ok_or_else(|| rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, t!("device kind {kind:?}").into()))?,
                    created_at: r.get(3)?, created_via: r.get(4)?, credential_id: r.get(5)?, public_key: r.get(6)?, algorithm: r.get(7)?, sign_count: r.get::<_, i64>(8)?.clamp(0, u32::MAX as i64) as u32,
                    backup_eligible: r.get::<_, i64>(9)? != 0, backup_state: r.get::<_, i64>(10)? != 0, transports: serde_json::from_str(&transports).unwrap_or_default(), last_used_at: r.get(12)?, user_agent: r.get(13)?,
                })
            })?.collect::<rusqlite::Result<Vec<_>>>()?;
            let mut st = c.prepare("SELECT id, token_hash, device_id, created_at, last_seen_at, expires_at, host FROM login_sessions WHERE revoked_at IS NULL")?;
            let sessions = st.query_map([], |r| {
                let h: Vec<u8> = r.get(1)?;
                Ok(crate::login::SessionRow { id: r.get(0)?, token_hash: h.try_into().map_err(|_| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Blob, t!("token_hash is not 32 bytes").into()))?, device_id: r.get(2)?, created_at: r.get(3)?, last_seen_at: r.get(4)?, expires_at: r.get(5)?, host: r.get(6)? })
            })?.collect::<rusqlite::Result<Vec<_>>>()?;
            let mut st = c.prepare("SELECT id, salt, code_hash, created_at, expires_at, issued_by, attempts, without_key FROM login_codes WHERE used_at IS NULL ORDER BY created_at DESC, id")?;
            let codes = st.query_map([], |r| {
                let (salt, hash): (Vec<u8>, Vec<u8>) = (r.get(1)?, r.get(2)?);
                let bad = |i: usize| rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Blob, t!("length").into());
                Ok(crate::login::CodeRow { id: r.get(0)?, salt: salt.try_into().map_err(|_| bad(1))?, hash: hash.try_into().map_err(|_| bad(2))?, created_at: r.get(3)?, expires_at: r.get(4)?, issued_by: r.get(5)?, attempts: r.get::<_, i64>(6)?.clamp(0, u32::MAX as i64) as u32, without_key: r.get::<_, i64>(7)? != 0 })
            })?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((devices, sessions, codes))
        })
    }

    /// One change of the login state: every op or none — and the login's generation moves with it, in the same transaction (a running core reads the state again when
    /// the generation is not the one it read). Returns the new generation and — when the ops set the mode — the mode's new counter: written in the same transaction as
    /// the mode, one above the last and never below the wall clock in milliseconds, so it only grows, survives a restart and a change made by the CLI, and a store made
    /// anew (a reinstall) starts above an old one's.
    pub fn login_apply(&self, ops: &[crate::login::LoginOp]) -> Result<(i64, Option<i64>)> { self.with(|c| login_apply_on(c, ops)) }

    /// `login_apply` over the second connection: while it waits for a database another process holds, the shared connection
    /// — every other read and write of the core, the gate's comparison of the generation included — is not held (a second
    /// code guess does not wait for the write of the first).
    pub fn login_apply_aside(&self, ops: &[crate::login::LoginOp]) -> Result<(i64, Option<i64>)> {
        let mut aside = self.aside.lock().map_err(|_| anyhow!("store mutex poisoned"))?;
        if aside.is_none() {
            let c = Connection::open(&*self.path).with_context(|| said!("opening {}", self.path.display()))?;
            c.execute_batch("PRAGMA foreign_keys=ON;")?;
            *aside = Some(c);
        }
        login_apply_on(aside.as_ref().expect("opened above"), ops)
    }

    /// The counter of the stored mode: 0 before the first change of the mode. A value that is not a number is an error.
    pub fn login_mode_counter(&self) -> Result<i64> {
        match self.get_kv_raw(crate::login::KV_MODE_COUNTER)? { None => Ok(0), Some(v) => Ok(v.trim().parse::<i64>().with_context(|| said!("{}: not a number", crate::login::KV_MODE_COUNTER))?) }
    }

    /// The login's generation (0 before the first login write). A value that is not a number is an error.
    pub fn login_generation(&self) -> Result<i64> {
        match self.get_kv_raw(crate::login::KV_GENERATION)? { None => Ok(0), Some(v) => Ok(v.trim().parse::<i64>().with_context(|| said!("{}: not a number", crate::login::KV_GENERATION))?) }
    }

    /// Tests: the login tables gone, as with a damaged file — every read and write of them fails.
    #[cfg(test)]
    pub fn break_login(&self) { let _ = self.with(|c| Ok(c.execute_batch("DROP TABLE login_sessions; DROP TABLE login_codes; DROP TABLE login_devices;")?)); }

    // ---- events (the feed for Desktop) ----
    pub fn event(&self, kind: &str, subject: &str, message: &str) -> Result<()> {
        tracing::info!(kind, subject, "{message}");
        self.with(|c| {
            c.execute("INSERT INTO events(at, kind, subject, message) VALUES(?1,?2,?3,?4)", params![now(), kind, subject, message])?;
            Ok(())
        })
    }
    // ---- LLM expense ledger ----

    /// INSERT OR IGNORE: a repeated agentd poll does not duplicate rows. true — the row is new. One-time recalculation of
    /// the expense ledger: before agentd with deltas, the `cost_usd` of rows held the cumulative `total_cost_usd` of the
    /// Claude Code session (it grows from turn to turn) and the sums inflated; turn every row into the difference from the
    /// previous row of the same session. The kv mark `usage.cost_deltas` prevents recalculating new, already correct rows.
    pub fn fix_cumulative_costs(&self) -> Result<usize> {
        if self.get_kv("usage.cost_deltas")?.is_some() { return Ok(0); }
        let fixed = self.with(|c| {
            let mut st = c.prepare("SELECT project, session, seq, cost_usd FROM llm_usage ORDER BY project, session, seq")?;
            let rows: Vec<(String, String, i64, f64)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            let mut prev: Option<(String, String, f64)> = None;
            let mut fixed = 0usize;
            let tx = c.unchecked_transaction()?;
            for (p, s, seq, cost) in rows {
                let last = match &prev { Some((pp, ss, l)) if pp == &p && ss == &s => *l, _ => 0.0 };
                let delta = if cost >= last { cost - last } else { cost };
                if (delta - cost).abs() > 1e-9 { tx.execute("UPDATE llm_usage SET cost_usd = ?1 WHERE project = ?2 AND session = ?3 AND seq = ?4", params![delta, p, s, seq])?; fixed += 1; }
                prev = Some((p, s, cost));
            }
            tx.commit()?;
            Ok(fixed)
        })?;
        self.put_kv("usage.cost_deltas", &serde_json::json!(crate::agents::now_ms()))?;
        Ok(fixed)
    }

    /// For a conversation picked up from disk before the move to deltas, the first ledger row is the CLI's cumulative
    /// total including turns before pickup: subtract the base (`usage_base.cost_usd` from cost-state) once, only for rows
    /// older than the recalculation.
    pub fn deduct_usage_base(&self, project: &str, session: &str, base: f64) -> Result<bool> {
        // v2: the first version set the mark even with a wrong recalculation time (`1`), those marks do not
        // count
        let key = format!("usage.base_fixed2.{session}");
        if self.get_kv(&key)?.is_some() { return Ok(false); }
        // time of the move to deltas: the first version of the mark stored `1`, then take/create a separate time
        // mark
        let mut migrated_at = self.get_kv("usage.cost_deltas")?.and_then(|v| v.as_u64()).unwrap_or(0) as i64;
        if migrated_at < 1_000_000 {
            migrated_at = match self.get_kv("usage.cost_deltas_at")?.and_then(|v| v.as_u64()) { Some(t) => t as i64, None => { let t = crate::agents::now_ms(); self.put_kv("usage.cost_deltas_at", &serde_json::json!(t))?; t as i64 } };
        }
        let changed = self.with(|c| {
            let first: Option<(i64, i64, f64)> = c.query_row("SELECT seq, ts, cost_usd FROM llm_usage WHERE project = ?1 AND session = ?2 ORDER BY seq LIMIT 1", params![project, session], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
            match first {
                Some((seq, ts, cost)) if ts < migrated_at && cost > base => {
                    c.execute("UPDATE llm_usage SET cost_usd = ?1 WHERE project = ?2 AND session = ?3 AND seq = ?4", params![cost - base, project, session, seq])?;
                    Ok(true)
                }
                _ => Ok(false),
            }
        })?;
        self.put_kv(&key, &serde_json::json!(1))?;
        Ok(changed)
    }

    pub fn insert_usage(&self, r: &UsageRow) -> Result<bool> {
        self.with(|c| {
            let n = c.execute(
                "INSERT OR IGNORE INTO llm_usage(project, session, seq, ts, agent, model, input, output, cache_read, cache_create, cost_usd, duration_ms, num_turns, source) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
                params![r.project, r.session, r.seq as i64, r.ts as i64, r.agent, r.model, r.input as i64, r.output as i64, r.cache_read as i64, r.cache_create as i64, r.cost_usd, r.duration_ms.map(|d| d as i64), r.num_turns.map(|d| d as i64), r.source],
            )?;
            Ok(n == 1)
        })
    }

    /// The latest record of the project — the `/v1/usage?since=` poll continues
    /// from it.
    pub fn usage_last_ts(&self, project: &str) -> Result<u64> {
        self.with(|c| Ok(c.query_row("SELECT COALESCE(MAX(ts), 0) FROM llm_usage WHERE project = ?1", params![project], |r| r.get::<_, i64>(0))? as u64))
    }

    /// Expense ledger rows from `since_ts` (ms), by time (CSV export).
    pub fn usage_rows(&self, since_ts: u64) -> Result<Vec<UsageRow>> {
        let c = self.conn.lock().map_err(|_| anyhow!("store mutex poisoned"))?;
        let mut st = c.prepare("SELECT project, session, seq, ts, agent, model, input, output, cache_read, cache_create, cost_usd, duration_ms, num_turns, source FROM llm_usage WHERE ts >= ?1 ORDER BY ts")?;
        let rows = st.query_map(params![since_ts as i64], |r| Ok(UsageRow {
            project: r.get(0)?, session: r.get(1)?, seq: r.get::<_, i64>(2)? as u64, ts: r.get::<_, i64>(3)? as u64, agent: r.get(4)?, model: r.get(5)?,
            input: r.get::<_, i64>(6)? as u64, output: r.get::<_, i64>(7)? as u64, cache_read: r.get::<_, i64>(8)? as u64, cache_create: r.get::<_, i64>(9)? as u64,
            cost_usd: r.get(10)?, duration_ms: r.get::<_, Option<i64>>(11)?.map(|d| d as u64), num_turns: r.get::<_, Option<i64>>(12)?.map(|n| n as u64), source: r.get(13)?,
        }))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn usage_summary(&self, since_ts: u64) -> Result<UsageSummary> {
        fn totals(r: &rusqlite::Row, o: usize) -> rusqlite::Result<UsageTotals> {
            Ok(UsageTotals {
                cost_usd: r.get::<_, Option<f64>>(o)?.unwrap_or(0.0),
                input: r.get::<_, Option<i64>>(o + 1)?.unwrap_or(0) as u64,
                output: r.get::<_, Option<i64>>(o + 2)?.unwrap_or(0) as u64,
                cache_read: r.get::<_, Option<i64>>(o + 3)?.unwrap_or(0) as u64,
                cache_create: r.get::<_, Option<i64>>(o + 4)?.unwrap_or(0) as u64,
                turns: r.get::<_, Option<i64>>(o + 5)?.unwrap_or(0) as u64,
            })
        }
        fn bucket(r: &rusqlite::Row) -> rusqlite::Result<UsageBucket> {
            Ok(UsageBucket { key: r.get::<_, Option<String>>(0)?.unwrap_or_else(|| "?".into()), totals: totals(r, 1)? })
        }
        const AGG: &str = "SUM(cost_usd), SUM(input), SUM(output), SUM(cache_read), SUM(cache_create), COUNT(*)";
        self.with(|c| {
            let total = c.query_row(&format!("SELECT {AGG} FROM llm_usage WHERE ts > ?1"), params![since_ts as i64], |r| totals(r, 0))?;
            let group = |expr: &str, order: &str| -> Result<Vec<UsageBucket>> {
                let mut st = c.prepare(&format!("SELECT {expr} AS k, {AGG} FROM llm_usage WHERE ts > ?1 GROUP BY k ORDER BY {order}"))?;
                let rows = st.query_map(params![since_ts as i64], bucket)?.collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(rows)
            };
            let by_project = group("project", "SUM(cost_usd) DESC")?;
            let by_model = group("model", "SUM(cost_usd) DESC")?;
            let by_day = group("strftime('%Y-%m-%d', ts / 1000, 'unixepoch')", "k ASC")?;
            Ok(UsageSummary { since_ts, total, by_project, by_model, by_day })
        })
    }

    pub fn recent_events(&self, limit: u32) -> Result<Vec<Event>> {
        self.with(|c| {
            let mut st = c.prepare("SELECT at, kind, subject, message FROM events ORDER BY id DESC LIMIT ?1")?;
            let v = st
                .query_map([limit], |r| Ok(Event { at: r.get(0)?, kind: r.get(1)?, subject: r.get(2)?, message: r.get(3)? }))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(v)
        })
    }
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct Event {
    pub at: String,
    pub kind: String,
    pub subject: String,
    pub message: String,
}

fn row_project(r: &rusqlite::Row) -> rusqlite::Result<ProjectState> {
    let spec: String = r.get(3)?;
    let ws: Option<String> = r.get(2)?;
    Ok(ProjectState {
        name: r.get(0)?,
        subnet_index: r.get::<_, i64>(1)? as u8,
        coder_workspace_id: ws.and_then(|s| s.parse().ok()),
        spec: serde_json::from_str(&spec).map_err(|e| rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(e)))?,
        created_at: r.get(4)?,
    })
}
fn row_app(r: &rusqlite::Row) -> rusqlite::Result<AppState> {
    let m: String = r.get(1)?;
    Ok(AppState {
        name: r.get(0)?,
        manifest: serde_json::from_str(&m).map_err(|e| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(e)))?,
        port: r.get::<_, Option<i64>>(2)?.map(|p| p as u16),
        komodo_stack_id: r.get(3)?,
        installed_at: r.get(4)?,
    })
}

fn load_or_create_identity(path: &Path) -> Result<age::x25519::Identity> {
    use std::str::FromStr;
    if path.exists() {
        let text = std::fs::read_to_string(path)?;
        let line = text.lines().find(|l| l.starts_with("AGE-SECRET-KEY-")).ok_or_else(|| anyhow!(said!("there is no age key in {}", path.display())))?;
        return age::x25519::Identity::from_str(line).map_err(|e| anyhow!("age key: {e}"));
    }
    let id = age::x25519::Identity::generate();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new().create_new(true).write(true).open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    use secrecy::ExposeSecret;
    writeln!(f, "# cloudd master key — make an offline copy\n# public: {}\n{}", id.to_public(), id.to_string().expose_secret())?;
    tracing::warn!("a new master key {} was created — make an offline copy", path.display());
    Ok(id)
}

fn encrypt(recipient: &age::x25519::Recipient, plain: &[u8]) -> Result<Vec<u8>> {
    let enc = age::Encryptor::with_recipients(std::iter::once(recipient as &dyn age::Recipient)).map_err(|e| anyhow!("age: {e}"))?;
    let mut out = Vec::new();
    let mut w = enc.wrap_output(&mut out)?;
    w.write_all(plain)?;
    w.finish()?;
    Ok(out)
}
fn decrypt(identity: &age::x25519::Identity, blob: &[u8]) -> Result<Vec<u8>> {
    let dec = age::Decryptor::new(blob)?;
    let mut r = dec.decrypt(std::iter::once(identity as &dyn age::Identity))?;
    let mut out = Vec::new();
    r.read_to_end(&mut out)?;
    Ok(out)
}

/// Random secret: token (32 hex) or password (24 characters [A-Za-z0-9]).
pub fn generate(kind: crate::model::GenerateKind) -> String {
    use rand::Rng as _;
    let mut rng = rand::rng();
    match kind {
        crate::model::GenerateKind::Token => (0..32).map(|_| format!("{:x}", rng.random_range(0..16u8))).collect(),
        crate::model::GenerateKind::Hex64 => (0..64).map(|_| format!("{:x}", rng.random_range(0..16u8))).collect(),
        crate::model::GenerateKind::Password => {
            const A: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789";
            (0..24).map(|_| A[rng.random_range(0..A.len())] as char).collect()
        }
    }
}

pub fn path_in(dir: &Path, name: &str) -> PathBuf {
    dir.join(name)
}

/// One login write in one transaction on `c` (`Store::login_apply`): the ops, the mode's counter when they set the mode, the
/// generation bumped.
fn login_apply_on(c: &Connection, ops: &[crate::login::LoginOp]) -> Result<(i64, Option<i64>)> {
    use crate::login::LoginOp as Op;
    let tx = c.unchecked_transaction()?;
        let mut mode_set = false;
    for op in ops {
        match op {
            Op::WipeAll => { tx.execute_batch("DELETE FROM login_sessions; DELETE FROM login_codes; DELETE FROM login_devices;")?; }
            Op::PutDevice(d) => {
                tx.execute("INSERT INTO login_devices(id, name, kind, created_at, created_via, credential_id, public_key, algorithm, sign_count, backup_eligible, backup_state, transports, last_used_at, user_agent) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
                    params![d.id, d.name, d.kind.as_str(), d.created_at, d.created_via, d.credential_id, d.public_key, d.algorithm, d.sign_count as i64, d.backup_eligible as i64, d.backup_state as i64, serde_json::to_string(&d.transports)?, d.last_used_at, d.user_agent])?;
            }
            Op::DisableDevice { id, at } => { tx.execute("UPDATE login_devices SET disabled_at=?2, credential_id=NULL, public_key=NULL WHERE id=?1", params![id, at])?; }
            Op::RenameDevice { id, name } => { tx.execute("UPDATE login_devices SET name=?2 WHERE id=?1", params![id, name])?; }
            Op::DeviceUsed { id, at, sign_count } => {
                match sign_count {
                    Some(n) => tx.execute("UPDATE login_devices SET last_used_at=?2, sign_count=?3 WHERE id=?1", params![id, at, *n as i64])?,
                    None => tx.execute("UPDATE login_devices SET last_used_at=?2 WHERE id=?1", params![id, at])?,
                };
            }
            Op::PutSession(s) => {
                tx.execute("INSERT INTO login_sessions(id, token_hash, device_id, created_at, last_seen_at, expires_at, host) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![s.id, &s.token_hash[..], s.device_id, s.created_at, s.last_seen_at, s.expires_at, s.host])?;
            }
            Op::RevokeSession { id, at } => { tx.execute("UPDATE login_sessions SET revoked_at=?2 WHERE id=?1 AND revoked_at IS NULL", params![id, at])?; }
            Op::RevokeDeviceSessions { device_id, at, except } => {
                tx.execute("UPDATE login_sessions SET revoked_at=?2 WHERE device_id=?1 AND revoked_at IS NULL AND id IS NOT ?3", params![device_id, at, except])?;
            }
            Op::RevokeOtherSessions { except, at } => { tx.execute("UPDATE login_sessions SET revoked_at=?2 WHERE revoked_at IS NULL AND id<>?1", params![except, at])?; }
            Op::SessionSeen { id, at } => { tx.execute("UPDATE login_sessions SET last_seen_at=?2 WHERE id=?1", params![id, at])?; }
            Op::DeleteSession { id } => { tx.execute("DELETE FROM login_sessions WHERE id=?1", params![id])?; }
            Op::PutCode(k) => {
                tx.execute("INSERT INTO login_codes(id, salt, code_hash, created_at, expires_at, issued_by, attempts, without_key) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                    params![k.id, &k.salt[..], &k.hash[..], k.created_at, k.expires_at, k.issued_by, k.attempts as i64, k.without_key as i64])?;
            }
            Op::EndCodes { at } => { tx.execute("UPDATE login_codes SET used_at=?1 WHERE used_at IS NULL", params![at])?; }
            // never back: counted guesses reach the store in any order
            Op::CodeAttempts { id, attempts } => { tx.execute("UPDATE login_codes SET attempts=MAX(attempts, ?2) WHERE id=?1", params![id, *attempts as i64])?; }
            Op::EndCode { id, at } => { tx.execute("UPDATE login_codes SET used_at=?2 WHERE id=?1 AND used_at IS NULL", params![id, at])?; }
            Op::CodeUsed { id, at, device } => {
                // exactly once: a code already used changes nothing, and the transaction fails
                let n = tx.execute("UPDATE login_codes SET used_at=?2, used_by_device=?3 WHERE id=?1 AND used_at IS NULL", params![id, at, device])?;
                if n != 1 { anyhow::bail!(said!("the code has already been used")) }
            }
            Op::Kv { key, value } => {
                mode_set |= key == crate::login::KV_MODE;
                tx.execute("INSERT OR REPLACE INTO kv(key, value, updated_at) VALUES(?1,?2,?3)", params![key, serde_json::to_string(value)?, now()])?;
            }
        }
    }
    let counter = if mode_set {
        let key = crate::login::KV_MODE_COUNTER;
        let old: Option<String> = tx.query_row("SELECT value FROM kv WHERE key=?1", [key], |r| r.get(0)).optional()?;
        let old = match old { None => 0, Some(v) => v.trim().parse::<i64>().with_context(|| said!("{key}: not a number"))? };
        let next = old.saturating_add(1).max(time::OffsetDateTime::now_utc().unix_timestamp().saturating_mul(1000));
        tx.execute("INSERT OR REPLACE INTO kv(key, value, updated_at) VALUES(?1,?2,?3)", params![key, next.to_string(), now()])?;
        Some(next)
    } else { None };
    let key = crate::login::KV_GENERATION;
    tx.execute("INSERT INTO kv(key, value, updated_at) VALUES(?1, '1', ?2) ON CONFLICT(key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT), updated_at = excluded.updated_at", params![key, now()])?;
    let g: String = tx.query_row("SELECT value FROM kv WHERE key=?1", [key], |r| r.get(0))?;
    tx.commit()?;
    Ok((g.trim().parse::<i64>()?, counter))
}
