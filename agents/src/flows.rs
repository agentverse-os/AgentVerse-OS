//! The records of the workflows.
use crate::App;
use anyhow::Result;
use cloudos_shared::flow::{self, BotIs, Channel, Graph, Holds, Kind, Line, Login, Problem, Step, Watch, World};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

pub const TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS flows (
  id TEXT PRIMARY KEY, workspace TEXT NOT NULL, dir TEXT NOT NULL DEFAULT '', name TEXT NOT NULL,
  rev INTEGER NOT NULL DEFAULT 1, enabled INTEGER NOT NULL DEFAULT 0,
  cron TEXT NOT NULL DEFAULT '',                    -- the expression, only while the start is a schedule
  minute INTEGER,                                   -- the last minute (unix / 60) it was looked at for
  limit_run_usd REAL NOT NULL DEFAULT 0, limit_day_usd REAL NOT NULL DEFAULT 0,          -- 0: none
  updated_at INTEGER NOT NULL,
  watch TEXT NOT NULL DEFAULT '',                   -- what a start by an event looks at, only while the start is one (flowstart.rs)
  signal TEXT NOT NULL DEFAULT '',                  -- … what the card of the start says of its events, and the one that is kept
  seen_at INTEGER NOT NULL DEFAULT 0,               -- … when it was looked at last
  token TEXT NOT NULL DEFAULT '',                   -- the web address, made when the start becomes one, and kept: '' - none yet, else rt_ and 32 hex digits
  signed INTEGER NOT NULL DEFAULT 0,                -- … takes a body only with its signature; the key itself is at the core, notify:<flow>/signing
  marks TEXT NOT NULL DEFAULT '',                   -- … what was there at the last look: it may be long
  graph TEXT NOT NULL);                             -- the JSON as the page sent it

CREATE TABLE IF NOT EXISTS flow_runs (
  flow TEXT NOT NULL, n INTEGER NOT NULL,
  how TEXT NOT NULL,                                -- manual | schedule | webhook | event
  key TEXT NOT NULL, rev INTEGER NOT NULL,
  state TEXT NOT NULL,                              -- open | done | stopped | failed (closed) | skipped | queued (a web request in line)
  why TEXT NOT NULL DEFAULT '', step TEXT NOT NULL DEFAULT '',                           -- of a skipped start: the reason, and the step it is about
  step_name TEXT NOT NULL DEFAULT '', step_kind TEXT NOT NULL DEFAULT '',                -- … as it was called then: an edit may have taken it away since
  more_usd REAL NOT NULL DEFAULT 0, more_steps INTEGER NOT NULL DEFAULT 0,
  what TEXT NOT NULL DEFAULT '', after TEXT NOT NULL DEFAULT '[]',                       -- the event that has started it; the workflows whose runs stand behind that
  started_at INTEGER NOT NULL, ended_at INTEGER, told_at INTEGER,
  dir TEXT NOT NULL DEFAULT '', graph TEXT NOT NULL DEFAULT '',                          -- the run's own copy
  PRIMARY KEY (flow, n));
CREATE UNIQUE INDEX IF NOT EXISTS flow_runs_key ON flow_runs(flow, key);
CREATE UNIQUE INDEX IF NOT EXISTS flow_runs_open ON flow_runs(flow) WHERE state = 'open';

CREATE TABLE IF NOT EXISTS flow_steps (
  flow TEXT NOT NULL, run INTEGER NOT NULL, step TEXT NOT NULL, attempt INTEGER NOT NULL,
  state TEXT NOT NULL, why TEXT NOT NULL DEFAULT '', error TEXT NOT NULL DEFAULT '',
  since INTEGER NOT NULL, next_at INTEGER, begun_at INTEGER NOT NULL, told_at INTEGER,
  tries INTEGER NOT NULL DEFAULT 0,                 -- by themselves, since the owner's last word
  chat TEXT NOT NULL DEFAULT '',
  stage INTEGER NOT NULL DEFAULT 0,                 -- 0 nothing yet | 1 asked for | 2 given
  anchor INTEGER NOT NULL DEFAULT 0,                -- what counts has a higher number in the journal
  worked_s INTEGER NOT NULL DEFAULT 0,
  cost_usd REAL NOT NULL DEFAULT 0, base_usd REAL NOT NULL DEFAULT 0,
  approx INTEGER NOT NULL DEFAULT 0, unpriced INTEGER NOT NULL DEFAULT 0,
  exit TEXT NOT NULL DEFAULT '',
  input TEXT NOT NULL DEFAULT '[]',                 -- [["s2", 1], …]: step and try
  remark TEXT NOT NULL DEFAULT '',
  cut INTEGER NOT NULL DEFAULT 0,                   -- characters of the answer over 200 000: they are not kept
  round INTEGER NOT NULL DEFAULT 1,                 -- the round of the circle the step runs in, of the smallest one
  lap TEXT NOT NULL DEFAULT '',                     -- … of every circle it runs in, the biggest first: 2.1; '' - none
  ask TEXT NOT NULL DEFAULT '',                     -- the question of a bot the step waits for, or whose answer it reads: <item>:<question>
  was TEXT NOT NULL DEFAULT '',                     -- the `why` of its answer, kept while `why` says that the rounds of its circle are used up
  answer TEXT NOT NULL DEFAULT '');                 -- the last column: it may be long
CREATE UNIQUE INDEX IF NOT EXISTS flow_steps_key ON flow_steps(flow, run, step, attempt);

CREATE TABLE IF NOT EXISTS flow_chats (
  workspace TEXT NOT NULL, chat TEXT NOT NULL, flow TEXT NOT NULL, run INTEGER NOT NULL, step TEXT NOT NULL,
  made_at INTEGER NOT NULL,
  stop INTEGER NOT NULL DEFAULT 0,                  -- 1: its process is still to be stopped
  kept INTEGER NOT NULL DEFAULT 0,                  -- 1: the owner has written in it, the clean-up leaves it
  PRIMARY KEY (workspace, chat));
CREATE INDEX IF NOT EXISTS flow_chats_stop ON flow_chats(stop) WHERE stop = 1;

-- the turns of bots that are still to be stopped (flowbot.rs): of one message each, by its name in the inbox
CREATE TABLE IF NOT EXISTS flow_halts (rid TEXT PRIMARY KEY, bot TEXT NOT NULL, chat TEXT NOT NULL, floor INTEGER NOT NULL, ask TEXT NOT NULL DEFAULT '', at INTEGER NOT NULL);"#;
/// What the rounds, the bots as steps and the starts by an event have added to the tables of before: a run
/// of before has none of it, and goes on as it was.
pub const ADDED: &[&str] = &[
    "ALTER TABLE flow_steps ADD COLUMN round INTEGER NOT NULL DEFAULT 1", "ALTER TABLE flow_steps ADD COLUMN lap TEXT NOT NULL DEFAULT ''", "ALTER TABLE flow_steps ADD COLUMN ask TEXT NOT NULL DEFAULT ''", "ALTER TABLE flow_steps ADD COLUMN was TEXT NOT NULL DEFAULT ''",
    // (what the owner has added to the steps all circles of a run may take together)
    "ALTER TABLE flow_runs ADD COLUMN more_steps INTEGER NOT NULL DEFAULT 0", "ALTER TABLE flow_runs ADD COLUMN what TEXT NOT NULL DEFAULT ''", "ALTER TABLE flow_runs ADD COLUMN after TEXT NOT NULL DEFAULT '[]'",
    "ALTER TABLE flows ADD COLUMN watch TEXT NOT NULL DEFAULT ''", "ALTER TABLE flows ADD COLUMN signal TEXT NOT NULL DEFAULT ''", "ALTER TABLE flows ADD COLUMN seen_at INTEGER NOT NULL DEFAULT 0",
    "ALTER TABLE flows ADD COLUMN token TEXT NOT NULL DEFAULT ''", "ALTER TABLE flows ADD COLUMN signed INTEGER NOT NULL DEFAULT 0", "ALTER TABLE flows ADD COLUMN marks TEXT NOT NULL DEFAULT ''",
    "CREATE UNIQUE INDEX IF NOT EXISTS flows_token ON flows(token) WHERE token != ''", "CREATE INDEX IF NOT EXISTS flow_runs_line ON flow_runs(flow, n) WHERE state = 'queued'",
];

#[derive(Debug, Clone, Default)]
pub struct Flow { pub id: String, pub workspace: String, pub dir: String, pub name: String, pub rev: i64, pub enabled: bool, pub cron: String, pub minute: Option<i64>, pub limit_run_usd: f64, pub limit_day_usd: f64, pub updated_at: i64, pub graph: String, pub watch: String, pub signal: String, pub token: String, pub signed: bool }
#[derive(Debug, Clone, Default)]
pub struct Run { pub flow: String, pub n: i64, pub how: String, pub key: String, pub rev: i64, pub state: String, pub why: String, pub step: String, pub step_name: String, pub step_kind: String, pub more_usd: f64, pub more_steps: i64, pub started_at: i64, pub ended_at: Option<i64>, pub dir: String, pub graph: String, pub what: String }
/// One try of a step. Its answer is read apart (`answer_of`): it may be `ANSWER_MAX` characters.
#[derive(Debug, Clone, Default)]
pub struct Row { pub step: String, pub attempt: i64, pub state: String, pub why: String, pub error: String, pub since: i64, pub next_at: Option<i64>, pub begun_at: i64, pub told_at: Option<i64>, pub tries: i64, pub chat: String, pub stage: i64, pub anchor: i64, pub worked_s: i64, pub cost_usd: f64, pub base_usd: f64, pub approx: bool, pub unpriced: bool, pub exit: String, pub input: String, pub remark: String, pub cut: i64, pub round: i64, pub lap: String, pub ask: String, pub was: String }
/// So much of an answer is kept: a workspace gone wild must not fill the host's disk.
pub const ANSWER_MAX: usize = 200_000;

/// The ways of starting this service carries out (`how`).
pub const STARTS: &[&str] = &["manual", "schedule", "webhook", "event"];
/// At most so many workflows; the JSON of a scheme no longer than so many characters.
pub const FLOWS_MAX: i64 = 100;
pub const GRAPH_MAX: usize = 1_000_000;

const FLOW: &str = "id, workspace, dir, name, rev, enabled, cron, minute, limit_run_usd, limit_day_usd, updated_at, graph, watch, signal, token, signed";
const RUN: &str = "flow, n, how, key, rev, state, why, step, step_name, step_kind, more_usd, started_at, ended_at, dir, graph, more_steps, what";
const ROW: &str = "step, attempt, state, why, error, since, next_at, begun_at, told_at, tries, chat, stage, anchor, worked_s, cost_usd, base_usd, approx, unpriced, exit, input, remark, cut, round, lap, ask, was";

/// A workflow. One whose record holds a value of a wrong kind or a text that is none is there all the same, with nothing in it: it is shown as unreadable, and can be deleted.
pub fn flow_of(c: &Connection, id: &str) -> Result<Option<Flow>> {
    let f = c.query_row(&format!("SELECT {FLOW} FROM flows WHERE id = ?1"), params![id], |r| Ok(Flow { id: r.get(0)?, workspace: r.get(1)?, dir: r.get(2)?, name: r.get(3)?, rev: r.get(4)?, enabled: r.get(5)?, cron: r.get(6)?, minute: r.get(7)?, limit_run_usd: r.get(8)?, limit_day_usd: r.get(9)?, updated_at: r.get(10)?, graph: r.get(11)?, watch: r.get(12)?, signal: r.get(13)?, token: r.get(14)?, signed: r.get(15)? })).optional();
    match f { Err(e) if !matches!(e, rusqlite::Error::SqliteFailure(..)) => Ok(Some(Flow { id: id.into(), name: id.into(), ..Default::default() })), f => Ok(f?) }
}
pub fn runs_of(c: &Connection, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Run>> {
    let mut st = c.prepare(&format!("SELECT {RUN} FROM flow_runs WHERE {cond}"))?;
    let rows = st.query_map(p, |r| Ok(Run { flow: r.get(0)?, n: r.get(1)?, how: r.get(2)?, key: r.get(3)?, rev: r.get(4)?, state: r.get(5)?, why: r.get(6)?, step: r.get(7)?, step_name: r.get(8)?, step_kind: r.get(9)?, more_usd: r.get(10)?, started_at: r.get(11)?, ended_at: r.get(12)?, dir: r.get(13)?, graph: r.get(14)?, more_steps: r.get(15)?, what: r.get(16)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}
pub fn run_of(c: &Connection, flow: &str, n: i64) -> Result<Option<Run>> { Ok(runs_of(c, "flow = ?1 AND n = ?2", &[&flow, &n])?.into_iter().next()) }
pub fn rows_of(c: &Connection, flow: &str, n: i64) -> Result<Vec<Row>> {
    let mut st = c.prepare(&format!("SELECT {ROW} FROM flow_steps WHERE flow = ?1 AND run = ?2 ORDER BY attempt"))?;
    let rows = st.query_map(params![flow, n], |r| Ok(Row { step: r.get(0)?, attempt: r.get(1)?, state: r.get(2)?, why: r.get(3)?, error: r.get(4)?, since: r.get(5)?, next_at: r.get(6)?, begun_at: r.get(7)?, told_at: r.get(8)?, tries: r.get(9)?, chat: r.get(10)?, stage: r.get(11)?, anchor: r.get(12)?, worked_s: r.get(13)?, cost_usd: r.get(14)?, base_usd: r.get(15)?, approx: r.get(16)?, unpriced: r.get(17)?, exit: r.get(18)?, input: r.get(19)?, remark: r.get(20)?, cut: r.get(21)?, round: r.get(22)?, lap: r.get(23)?, ask: r.get(24)?, was: r.get(25)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}
pub fn answer_of(c: &Connection, flow: &str, n: i64, step: &str, attempt: i64) -> Result<String> {
    Ok(c.query_row("SELECT answer FROM flow_steps WHERE flow = ?1 AND run = ?2 AND step = ?3 AND attempt = ?4", params![flow, n, step, attempt], |r| r.get(0)).optional()?.unwrap_or_default())
}
pub fn all_flows(c: &Connection) -> Result<Vec<Flow>> {
    let ids = { let mut st = c.prepare("SELECT id FROM flows ORDER BY id")?; let v = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?; v };
    ids.iter().filter_map(|id| flow_of(c, id).transpose()).collect()
}
/// The models the steps name, as `{model}`, of every workflow and of the runs that go on: their prices stay in the table (prices.rs `sync`). A scheme that does not read is an error: its models
/// would look gone.
pub fn models(app: &App) -> Result<Vec<Value>> {
    let texts = app.store.read(|c| { let mut st = c.prepare("SELECT graph FROM flows UNION ALL SELECT graph FROM flow_runs WHERE state = 'open'")?; let v = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?; Ok(v) })?;
    let all = texts.iter().map(|t| read_graph(t)).collect::<Result<Vec<_>, String>>().map_err(|e| anyhow::anyhow!(said!("the scheme of the workflow cannot be read: {e}")))?;
    Ok(all.into_iter().flat_map(|g| g.steps).filter_map(|s| match s.kind { Kind::Agent { model, .. } if !model.is_empty() => Some(json!({ "model": model })), _ => None }).collect())
}
/// A new workflow; false — there are `FLOWS_MAX` already.
pub fn insert_flow(app: &App, f: &Flow) -> Result<bool> {
    app.store.tx(|c| Ok(c.execute(&format!("INSERT INTO flows ({FLOW}) SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?14,'',?15,0 WHERE (SELECT COUNT(*) FROM flows) < ?13"),
        params![f.id, f.workspace, f.dir, f.name, f.rev, f.enabled, f.cron, f.minute, f.limit_run_usd, f.limit_day_usd, f.updated_at, f.graph, FLOWS_MAX, f.watch, f.token])? > 0))
}
/// A workflow as it was saved, over the revision the page had seen; false — it is another one by now. `from` — the minute its schedule counts from, when it was
/// switched on or changed. The minute the loop has handled is the loop's: a save never puts one back, or the minute would start a second run. `anew` — a start by an event was switched on or off, or waits for something else: its looks begin from what is there
/// then, and what was kept goes with them.
pub fn update_flow(app: &App, f: &Flow, rev: i64, from: Option<i64>, anew: bool) -> Result<bool> {
    app.store.tx(|c| Ok(c.execute("UPDATE flows SET dir = ?3, name = ?4, rev = rev + 1, enabled = ?5, cron = ?6, minute = CASE WHEN ?7 IS NULL THEN minute ELSE MAX(COALESCE(minute, 0), ?7) END, limit_run_usd = ?8, limit_day_usd = ?9, updated_at = ?10, graph = ?11, watch = ?12, token = CASE WHEN token = '' THEN ?15 ELSE token END,
        marks = CASE WHEN ?13 THEN '' ELSE marks END, seen_at = CASE WHEN ?13 THEN 0 ELSE seen_at END, signal = CASE WHEN ?13 THEN ?14 ELSE signal END
        WHERE id = ?1 AND rev = ?2", params![f.id, rev, f.dir, f.name, f.enabled, f.cron, from, f.limit_run_usd, f.limit_day_usd, f.updated_at, f.graph, f.watch, anew, f.signal, f.token])? > 0))
}
impl Flow {
    /// Nothing of what the page may change differs: the scheme is compared as JSON, its words in any order.
    pub fn same_as(&self, o: &Flow) -> bool {
        let g = |f: &Flow| serde_json::from_str::<Value>(&f.graph).ok();
        (&self.name, &self.dir, self.enabled, &self.cron, self.limit_run_usd, self.limit_day_usd) == (&o.name, &o.dir, o.enabled, &o.cron, o.limit_run_usd, o.limit_day_usd) && (self.graph == o.graph || g(self) == g(o))
    }
}

/// The scheme as the page sent it, read with its defaults; a shape no page draws is an error. Only what may be left out has a default: a step without its kind, an
/// arrow without the end it leaves by would be given back so, and nobody could read it. `v` is 2 where an arrow leads back, and only there: whoever does not know
/// circles would run such a scheme otherwise than it is drawn.
pub fn graph_of(v: &Value) -> Result<Graph, String> {
    let of = v.get("v").and_then(Value::as_i64).filter(|n| (1..=2).contains(n)).ok_or("v is neither 1 nor 2")?;
    let s = |x: &Value, k: &str| x.get(k).and_then(|t| t.as_str()).unwrap_or("").to_string();
    let or = |t: String, d: &str| if t.is_empty() { d.to_string() } else { t };
    let steps = v.get("steps").and_then(|s| s.as_array()).ok_or("no steps")?.iter().map(|x| {
        let kind = match x.get("kind").and_then(|k| k.as_str()).ok_or("a step without its kind")? {
            "start" => Kind::Start { how: or(s(x, "how"), "manual"), cron: s(x, "cron"), watch: Watch { on: s(x, "on"), event: s(x, "event"), contains: s(x, "contains"), branch: s(x, "branch"), folder: s(x, "folder"), names: s(x, "names"), chat: s(x, "chat"), gap: x.get("gap").map_or(flow::GAP_FIRST, |g| g.as_i64().unwrap_or(-1)) } },
            "bot" => Kind::Bot { bot: s(x, "bot"), chat: or(s(x, "chat"), "own"), task: s(x, "task") },
            "agent" => Kind::Agent { engine: s(x, "engine"), model: s(x, "model"), effort: s(x, "effort"), account: s(x, "account"), mode: or(s(x, "mode"), "ask"), task: s(x, "task") },
            "condition" => Kind::Condition { by: or(s(x, "by"), "agent"), question: s(x, "question"), words: x.get("words").and_then(|w| w.as_array()).map(|a| a.iter().filter_map(|w| w.as_str().map(str::to_string)).collect()).unwrap_or_default(), has: x.get("has").and_then(|h| h.as_bool()).unwrap_or(true) },
            "ask" => Kind::Ask { question: s(x, "question") },
            "send" => Kind::Send { to: or(s(x, "to"), "phone"), channel: s(x, "channel"), text: s(x, "text"), with_answer: x.get("with_answer").and_then(|h| h.as_bool()).unwrap_or(true) },
            other => Kind::Newer(other.to_string()),
        };
        Ok(Step { id: s(x, "id"), name: s(x, "name").split_whitespace().collect::<Vec<_>>().join(" "), kind })
    }).collect::<Result<Vec<_>, String>>()?;
    let arrows: Vec<Line> = v.get("arrows").and_then(|a| a.as_array()).ok_or("no arrows")?.iter().map(|a| Ok(Line { from: s(a, "from"), to: s(a, "to"), exit: a.get("exit").and_then(|e| e.as_str()).ok_or("an arrow without its end")?.to_string(),
        back: match a.get("max") { None => None, Some(n) => Some((n.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("rounds that are no number")?, or(s(a, "then"), "ask"))) } })).collect::<Result<_, String>>()?;
    if of == 1 && arrows.iter().any(|a| a.back.is_some()) { return Err("an arrow back in a scheme that says it has none".into()) }
    Graph::new(steps, &arrows).map_err(str::to_string)
}
pub fn read_graph(text: &str) -> Result<Graph, String> { graph_of(&serde_json::from_str::<Value>(text).map_err(|e| e.to_string())?) }

/// The step of a scheme takes over the settings of `step`, of the same id and kind; its arrows stay.
pub fn put_step(graph: &mut Value, step: &Value) {
    let of = |s: &Value, k: &str| s.get(k).and_then(|x| x.as_str()).map(str::to_string);
    if let Some(s) = graph.get_mut("steps").and_then(|s| s.as_array_mut()).and_then(|a| a.iter_mut().find(|s| of(s, "id") == of(step, "id"))) { if of(s, "kind") == of(step, "kind") { *s = step.clone(); } }
}

/// The arrow that makes circle `k` of scheme `g`, as it stands in its JSON.
pub fn arrow_in<'a>(graph: &'a Value, g: &Graph, k: usize) -> Option<&'a Value> { graph.get("arrows")?.as_array()?.iter().find(|a| is_arrow(a, g, k)) }
fn is_arrow(a: &Value, g: &Graph, k: usize) -> bool { let (c, of) = (&g.circles[k], |key: &str| a.get(key).and_then(|x| x.as_str()).unwrap_or("")); (of("from"), of("to"), of("exit")) == (g.steps[c.from].id.as_str(), g.steps[c.to].id.as_str(), c.exit.word()) && a.get("max").is_some() }
/// In the copy of a run circle `k` may have `max` rounds from now on; `first` — as many as the scheme gave it.
pub fn raise(graph: &mut Value, g: &Graph, k: usize, max: u32) {
    if let Some(a) = graph.get_mut("arrows").and_then(|a| a.as_array_mut()).and_then(|a| a.iter_mut().find(|a| is_arrow(a, g, k))) { if a.get("first").is_none() { a["first"] = a["max"].clone(); } a["max"] = json!(max); }
}

pub fn state_word(s: flow::State) -> &'static str { use flow::State::*; match s { Queued => "queued", Working => "working", Waiting => "waiting", Paused => "paused", Done => "done", Failed => "failed", Stopped => "stopped", Skipped => "skipped" } }
pub fn state_of(w: &str) -> Option<flow::State> { use flow::State::*; Some(match w { "queued" => Queued, "working" => Working, "waiting" => Waiting, "paused" => Paused, "done" => Done, "failed" => Failed, "stopped" => Stopped, "skipped" => Skipped, _ => return None }) }

/// The word of the wire for a kind; one this service does not know is its own word.
pub fn kind_word(k: &Kind) -> &str { match k { Kind::Start { .. } => "start", Kind::Agent { .. } => "agent", Kind::Bot { .. } => "bot", Kind::Condition { .. } => "condition", Kind::Ask { .. } => "ask", Kind::Send { .. } => "send", Kind::Newer(w) => w } }
/// The name of a step, or the word of its kind.
pub fn name_of(s: &Step) -> &str { called(&s.name, kind_word(&s.kind)) }
pub fn called<'a>(name: &'a str, kind: &str) -> &'a str { if !name.is_empty() { return name } match kind { "start" => t!("Start"), "agent" => t!("Agent"), "bot" => t!("Bot"), "condition" => t!("Condition"), "ask" => t!("Ask me"), "send" => t!("Send"), _ => t!("Step") } }
// ---------- what stands around a scheme ----------

/// What the core told of a workspace last: the engines installed there, and the accounts with their providers and whether a sign-in is dead; each with the moment it was asked for. None — not known. `heard` — there
/// was somebody in the workspace to answer when its engines were asked for.
#[derive(Clone, Default)]
pub struct Around { engines_at: i64, heard: bool, accounts_at: i64, engines: Option<Vec<String>>, accounts: Option<Vec<(String, String, bool)>> }
/// So long an answer of a route, or a start, waits for a word of the core. What does not come is not known, and stands in nobody's way: the loop asks again before a step begins, with more patience.
async fn soon<T>(f: impl std::future::Future<Output = T>) -> Option<T> { tokio::time::timeout(std::time::Duration::from_secs(2), f).await.ok() }
/// … each asked at most once a minute, never waited for longer than two seconds, and what does not come leaves what was known. `fresh` — before a start: not
/// older than ten seconds. A workspace that does not run, or that the hub has not heard of yet, cannot be asked for its engines: that counts as no question, and they are asked for as soon as it runs — and
/// once more when its adapter is up, if nobody has answered: a workspace runs for some seconds before there is anybody in it.
pub async fn around(app: &App, ws: &str, fresh: bool) -> Around {
    let now = chrono::Utc::now().timestamp();
    let had = app.runs.flows.around.lock().unwrap_or_else(|p| p.into_inner()).get(ws).cloned().unwrap_or_default();
    let (up, there, due) = (app.hub.running().contains(ws), app.hub.listening(ws), |at: i64| now - at >= if fresh { 10 } else { 60 });
    let (ask_engines, ask_accounts) = (up && (due(had.engines_at) || there && !had.heard), due(had.accounts_at));
    if !ask_engines && !ask_accounts { return had }
    let get = |path: String| async move { soon(app.core_get(&path)).await.and_then(Result::ok) };
    let (engines, accounts) = tokio::join!(async { if ask_engines { get(format!("/projects/{ws}/engines")).await } else { None } }, async { if ask_accounts { get("/accounts".into()).await } else { None } });
    let s = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let list = |v: &Option<Value>, k: &str| v.as_ref().and_then(|v| v.get(k)?.as_array().cloned());
    let now_is = Around {
        engines_at: if ask_engines { now } else { had.engines_at }, heard: if ask_engines { there || engines.is_some() } else { had.heard }, accounts_at: if ask_accounts { now } else { had.accounts_at },
        engines: list(&engines, "engines").map(|l| l.iter().filter(|e| e.get("installed") == Some(&json!(true))).map(|e| s(e, "id")).collect()).or(had.engines),
        accounts: list(&accounts, "accounts").map(|l| l.iter().map(|a| (s(a, "id"), s(a, "provider"), a.get("needs_login").is_some_and(Value::is_object))).collect()).or(had.accounts),
    };
    app.runs.flows.around.lock().unwrap_or_else(|p| p.into_inner()).insert(ws.to_string(), now_is.clone());
    now_is
}
/// What stands in the way of a scheme now, by what the service knows.
pub fn problems_of(app: &App, f: &Flow, g: &Graph, a: &Around) -> Vec<Problem> {
    let bots = crate::bots::listed(app).ok();
    let prices = crate::api::settings_value(app).get("prices").cloned().unwrap_or(json!({}));
    let channels = crate::channels::channels_strict(app).ok();
    flow::problems(g, &World {
        workspace: !app.hub.loaded() || app.hub.known(&f.workspace),
        starts: STARTS,
        limited: f.limit_run_usd > 0.0 || f.limit_day_usd > 0.0,
        devices: !crate::push::subs(&app.store).is_empty(),
        installed: &|e| a.engines.as_ref().map(|l| l.iter().any(|x| x == e)),
        login: &|e, id| a.accounts.as_ref().map(|l| match l.iter().find(|x| x.0 == id) { Some(x) if crate::bots::account_fits(e, &x.1) => if x.2 { Login::Dead } else { Login::Good }, _ => Login::Unfit }),
        channel: &|id| channels.as_ref().map(|l| match l.iter().find(|c| c.id == id) { None => Channel::Gone, Some(c) if !c.enabled => Channel::Off, Some(_) => Channel::On }),
        priced: &|e, m| crate::flowchat::priced(&prices, e, m), chat: &|id| app.hub.listening(&f.workspace).then(|| app.hub.record_of(&f.workspace, id).is_some()),
        // (a bot who works on tokens is counted by the adapter itself: agentd bots.rs `turn_spent`; of Oh My Pi nobody knows them)
        bot: &|id| bots.as_ref().map(|l| match l.iter().find(|b| b.id == id && b.workspace == f.workspace) { Some(b) => BotIs { there: true, asks: crate::flowrun::flowbot::asks_first(b), priced: b.agent == "codex" || crate::flowchat::priced(&prices, &b.agent, &b.model) }, None => BotIs { there: false, asks: false, priced: true } }),
    })
}
/// The first problem that holds a start: its code and the id of its step. `by_itself` — a start nobody pressed: a problem that holds only those counts as well.
fn holds(g: &Graph, all: Vec<Problem>, by_itself: bool) -> Option<(String, String)> { all.into_iter().find(|p| p.holds == Holds::Start || by_itself && p.holds == Holds::Itself).map(|p| (p.code.into(), p.step.map(|i| g.steps[i].id.clone()).unwrap_or_default())) }
/// … of the scheme by itself, without the world around it: asked again where a run is written, for an edit may have come since the world was asked.
pub fn unsound(g: &Graph, by_itself: bool) -> Option<(String, String)> { holds(g, flow::problems(g, &World { workspace: true, starts: STARTS, limited: false, devices: true, installed: &|_| None, login: &|_, _| None, channel: &|_| None, priced: &|_, _| true, bot: &|_| None, chat: &|_| None }), by_itself) }
/// What stands in the way of a start now, as `holds` says it, or a code of the workspace.
pub async fn in_the_way(app: &App, id: &str, by_itself: bool) -> Option<(String, String)> {
    let f = app.store.read(|c| flow_of(c, id)).ok().flatten()?;
    let of_all = |code: &str| Some((code.to_string(), String::new()));
    if !app.hub.known(&f.workspace) { return of_all("workspace_gone") }
    let Ok(g) = read_graph(&f.graph) else { return of_all("unreadable") };
    if soon(crate::flowchat::up(app, &f.workspace)).await == Some(false) { return of_all("workspace_stopped") }
    let a = around(app, &f.workspace, true).await;
    if let Some(p) = holds(&g, problems_of(app, &f, &g, &a), by_itself) { return Some(p) }
    soon(crate::flowchat::spent_out(app, &f.workspace)).await.flatten().and_then(|_| of_all("spending"))
}
