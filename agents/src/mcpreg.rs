//! The installation's list of MCP servers ("Settings → MCP servers"): one list for the whole installation in the service's
//! kv (`mcp_servers`). A server says which workspaces it is on — one, some, all, and every one made later — and which
//! engines do not get it. The values of its headers and variables live in the core's encrypted store the way the
//! installation's passes do (mcpconn.rs: the routes the core gives only to its host's services, scope `mcp:srv_<id>`),
//! never in the kv, an answer, a log or an error text. A server reached by URL is signed in to as the installation by
//! default, wherever the server lets the installation register.
//!
//! Each workspace keeps its own list (agentd `~/.cloudos/mcp.json`). `reconcile` makes it what this list says — after a
//! change of the list, when a workspace starts, once at service start — and posts it only when it differs. The first time
//! a workspace is met its own servers are taken into this list (joined to an equal server, or made servers of their own):
//! nothing a workspace holds is lost or renamed. The platform's own entry (`browser`, agentd browser.rs) stays as the
//! workspace has it. The grants of a workspace (mcpconn.rs) are exactly its servers signed in to as the installation.
use crate::mcpconn::{self, Grant};
use crate::mcpid::{self, bad, upstream, Guard};
use crate::{ApiError, App};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const KV: &str = "mcp_servers";
/// The engines a server may be off for (Antigravity gets no servers at all)
pub const ENGINES: [&str; 5] = ["claude", "codex", "pi", "omp", "dsh"];
/// Entries of a workspace's list that the platform itself manages, with their names for people: kept as they are
const PLATFORM: [(&str, crate::i18n::Text); 1] = [("browser", text!("Agent browser"))];
/// A change of the list answers after the touched running workspaces were tried for this long; the rest goes on
const APPLY_WAIT: Duration = Duration::from_secs(20);
/// A workspace's own health check runs `claude mcp list`: up to 120 s in agentd, 150 s in the core
const HEALTH_LIMIT: Duration = Duration::from_secs(160);
const PASTE_MAX: usize = 64 * 1024;
/// The core keeps a secret of up to 16 KB: all the values of one server go in one
const VALUES_MAX: usize = 16 * 1024;
const VALUE_MAX: usize = 8192;
const ROWS_MAX: usize = 32;
const ARGS_MAX: usize = 64;
const TITLE_MAX: usize = 80;
const ID_MAX: usize = 40;
const SWITCH_OFF: crate::i18n::Text = text!("Sign-in as the installation is off: turn on “Connect to services as …” or choose sign-in by the engine.");

fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }
fn short(t: &str) -> String { mcpid::short(t).chars().take(300).collect() }
fn conflict(t: impl Into<crate::i18n::Said>) -> ApiError { ApiError(StatusCode::CONFLICT, t.into()) }
fn not_found() -> ApiError { ApiError(StatusCode::NOT_FOUND, said!("There is no such server in the list.").into()) }

// ---------- the list ----------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Where {
    /// also every workspace made afterwards
    #[serde(default)] pub later: bool,
    #[serde(default)] pub on: Vec<String>,
}

/// A server of the list as the kv keeps it: of its headers and variables only the names.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Server {
    pub id: String,
    pub name: String,
    #[serde(default)] pub title: String,
    /// http | sse | stdio
    pub kind: String,
    #[serde(default)] pub url: String,
    #[serde(default)] pub command: String,
    #[serde(default)] pub args: Vec<String>,
    #[serde(default)] pub headers: Vec<String>,
    #[serde(default)] pub env: Vec<String>,
    /// brand — as the installation | engine — each engine signs in itself | none
    pub sign: String,
    /// why it is not "brand" although that was tried, for the owner
    #[serde(default)] pub sign_note: Option<String>,
    #[serde(default)] pub engines_off: Vec<String>,
    #[serde(default)] pub workspaces: Where,
    #[serde(default)] pub catalog: Option<String>,
    #[serde(default)] pub created_at: u64,
    #[serde(default)] pub updated_at: u64,
}
impl Server {
    fn on(&self, ws: &str) -> bool { self.workspaces.on.iter().any(|w| w == ws) }
    fn brand(&self) -> bool { self.sign == "brand" }
    fn has_rows(&self) -> bool { !self.headers.is_empty() || !self.env.is_empty() }
}

/// `imported` — workspaces whose own list was taken in; `noticed` — every workspace the service has noticed in the hub's
/// snapshot, whatever its status, with what identifies it beyond its name ("" — the core says nothing); `fresh` —
/// workspaces noticed for the first time after the service's first look (`looked`), or noticed again under another
/// identity: they get the servers "for every workspace made later" at their first laying out, and leave the list then.
/// The first look is over when a look has seen workspaces or the first server was made, whichever comes first
#[derive(Serialize, Deserialize)]
struct Reg { #[serde(default = "one")] v: u32, #[serde(default)] servers: Vec<Server>, #[serde(default)] imported: Vec<String>,
    #[serde(default)] noticed: BTreeMap<String, String>, #[serde(default)] fresh: Vec<String>, #[serde(default)] looked: bool }
impl Default for Reg { fn default() -> Self { Reg { v: 1, servers: Vec::new(), imported: Vec::new(), noticed: BTreeMap::new(), fresh: Vec::new(), looked: false } } }
fn one() -> u32 { 1 }

const UNREADABLE: crate::i18n::Text = text!("The installation's list of MCP servers cannot be read — it is left as it is, the changes were not accepted.");
/// The list, or why it cannot be had: a record that is not there is an empty list, one that cannot be read or does not
/// parse is not — nothing is written over it
fn load(app: &App) -> Result<Reg, String> {
    match app.store.get_kv(KV) {
        Ok(None) => Ok(Reg::default()),
        Ok(Some(v)) => serde_json::from_value(v).map_err(|_| UNREADABLE.to_string()),
        Err(_) => Err(UNREADABLE.to_string()),
    }
}
fn load_api(app: &App) -> Result<Reg, ApiError> { load(app).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.into())) }
fn save(app: &App, r: &Reg) -> anyhow::Result<()> { app.store.put_kv(KV, &serde_json::to_value(r)?) }

/// The values of a server's headers and variables, as the core keeps them. Never printed (Debug shows the names only).
#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
struct Values { #[serde(default)] headers: BTreeMap<String, String>, #[serde(default)] env: BTreeMap<String, String> }
impl std::fmt::Debug for Values {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("Values").field("headers", &self.headers.keys().collect::<Vec<_>>()).field("env", &self.env.keys().collect::<Vec<_>>()).finish() }
}
impl Values { fn is_empty(&self) -> bool { self.headers.is_empty() && self.env.is_empty() } }

/// A server as agentd records it in a workspace's list (agentd mcp.rs `McpServer`). Holds values: no Debug.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct Rec {
    name: String,
    #[serde(default = "stdio")] transport: String,
    #[serde(default)] command: String,
    #[serde(default)] args: Vec<String>,
    #[serde(default)] url: String,
    #[serde(default)] env: BTreeMap<String, String>,
    #[serde(default)] headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "is_false")] brand: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")] off: Vec<String>,
}
fn stdio() -> String { "stdio".into() }
fn is_false(b: &bool) -> bool { !*b }
fn sorted(v: &[String]) -> Vec<String> { let mut v = v.to_vec(); v.sort(); v.dedup(); v }
/// An entry reduced to what decides whether two lists are the same: the order of a list and of a map does not count
fn canon(items: &[Value]) -> Vec<String> {
    let mut v: Vec<String> = items.iter().map(|i| match serde_json::from_value::<Rec>(i.clone()) {
        Ok(r) => json!([r.name, r.transport, r.command, r.args, r.url, r.env, r.headers, r.brand, sorted(&r.off)]).to_string(),
        Err(_) => i.to_string(),
    }).collect();
    v.sort();
    v
}

// ---------- state in memory ----------

#[derive(Clone)]
struct Outcome { state: &'static str, error: Option<String>, at: u64, note: Option<String> }

#[derive(Default)]
pub struct RegState {
    /// One change of the list at a time (the kv and the core's copy of the values together)
    edit: tokio::sync::Mutex<()>,
    /// One laying out per workspace at a time (this module's and mcpconn.rs's own saves)
    workspaces: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// What came of laying the list out, by (server id, workspace)
    apply: Mutex<HashMap<(String, String), Outcome>>,
    /// The last check of a server's connections, by server id
    health: Mutex<HashMap<String, Value>>,
    /// The platform's entries each workspace held when it was last laid out
    platform: Mutex<HashMap<String, Vec<Value>>>,
    /// Running workspaces laid out since they started; those that failed are tried again from `retry`
    started: Mutex<HashSet<String>>,
    retry: Mutex<HashMap<String, (Instant, u32)>>,
    /// Tests only: a shorter wait for the workspaces a change touches
    #[cfg(test)]
    pub wait: Mutex<Option<Duration>>,
}
fn apply_wait(app: &App) -> Duration {
    #[cfg(test)]
    if let Some(d) = *app.mcp_id.reg.wait.lock().unwrap() { return d }
    let _ = app;
    APPLY_WAIT
}

/// The lock of one workspace's list: held while it is read, compared and saved
pub(crate) fn ws_lock(app: &App, ws: &str) -> Arc<tokio::sync::Mutex<()>> { app.mcp_id.reg.workspaces.lock().unwrap().entry(ws.to_string()).or_default().clone() }

/// A workspace the installation knows: its status, and what identifies it beyond its name, when the core says it
struct Known { name: String, status: String, gen: Option<String> }
impl Known { fn running(&self) -> bool { self.status == "running" } }

/// The workspaces the installation knows (the hub's last snapshot) — but the hidden ones, the owner's own servers and the
/// ones being deleted
fn known(app: &App) -> Vec<Known> {
    let snap = app.hub.snapshot();
    let mut v: Vec<Known> = snap["projects"].as_array().map(|a| a.iter()
        .filter(|p| p.get("kind").and_then(|k| k.as_str()).unwrap_or("workspace") != "host" && p.get("hidden").and_then(|h| h.as_bool()) != Some(true))
        .filter_map(|p| {
            let name = p.get("name")?.as_str()?;
            let status = p.get("status").and_then(|s| s.as_str()).unwrap_or("").to_string();
            (mcpconn::valid_workspace(name) && !status.starts_with("delet")).then(|| Known { name: name.to_string(), status, gen: p.get("ws_gen").and_then(|g| g.as_str()).filter(|g| !g.is_empty()).map(str::to_string) })
        })
        .collect()).unwrap_or_default();
    v.sort_by(|a, b| a.name.cmp(&b.name)); v.dedup_by(|a, b| a.name == b.name);
    v
}
/// What identifies a workspace beyond its name in the hub's snapshot (api.rs `collect`, `ws_gen`): a digest of the core's id
/// of the workspace, which a workspace made anew under the same name does not share. None — the core says no id.
pub(crate) fn gen_of_id(id: &str) -> Option<String> {
    use sha2::Digest;
    let id = id.trim();
    if id.is_empty() || id.chars().all(|c| c == '0' || c == '-') { return None }
    Some(sha2::Sha256::digest(id.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect())
}

/// A workspace noticed under another identity than the one remembered is another workspace (deleted and made anew): it
/// leaves every server and the list's memory of its own list, and its grants go — with the change around it, when that
/// succeeds (`Grants::write`). The caller holds the edit lock.
fn forget(app: &App, reg: &mut Reg, g: &mut Grants, ws: &str) {
    for s in reg.servers.iter_mut().filter(|s| s.on(ws)) { s.workspaces.on.retain(|w| w != ws); s.updated_at = now(); }
    reg.imported.retain(|w| w != ws); reg.fresh.retain(|w| w != ws);
    g.drop_ws(ws);
    app.mcp_id.reg.apply.lock().unwrap().retain(|(_, w), _| w != ws);
    app.mcp_id.reg.platform.lock().unwrap().remove(ws);
    tracing::info!("MCP: the workspace {ws} was created anew — the installation's list meets it as a new one");
}
/// The service notices the workspaces the hub's snapshot names (the caller holds the edit lock). At its first look what is
/// there is not new; afterwards a workspace it never noticed is new (`fresh`) — whatever happens to the list before it is
/// first laid out —, and one noticed again under another identity is forgotten and new. A snapshot that names no
/// workspace changes nothing. → whether the record changed
fn notice(app: &App, reg: &mut Reg, g: &mut Grants) -> bool {
    let ks = known(app);
    if ks.is_empty() { return false }
    let first = !reg.looked;
    let mut changed = first;
    reg.looked = true;
    for k in ks {
        let gen = k.gen.unwrap_or_default();
        match reg.noticed.get(&k.name).cloned() {
            None => {
                if !first && !reg.imported.contains(&k.name) && !reg.fresh.contains(&k.name) { reg.fresh.push(k.name.clone()); }
                reg.noticed.insert(k.name, gen);
                changed = true;
            }
            Some(old) if !old.is_empty() && !gen.is_empty() && old != gen => {
                forget(app, reg, g, &k.name);
                reg.fresh.push(k.name.clone());
                reg.noticed.insert(k.name, gen);
                changed = true;
            }
            Some(old) if old.is_empty() && !gen.is_empty() => { reg.noticed.insert(k.name, gen); changed = true; }
            _ => {}
        }
    }
    changed
}

/// The grants record as a change leaves it: read strictly — a record that cannot be read is no empty one — and written
/// only at the end of a change that succeeded. A change of the list only takes grants away at once (`narrow`); a grant is
/// added or changed only when the workspace holds the list (`settle`, after a laying out that succeeded).
struct Grants { all: Vec<Grant>, read: Vec<Grant> }
impl Grants {
    fn read(app: &App) -> Result<Self, String> { let g = mcpconn::grants_strict(app)?; Ok(Grants { all: g.clone(), read: g }) }
    fn drop_ws(&mut self, ws: &str) { self.all.retain(|g| g.workspace != ws); }
    /// what the list no longer wants for workspace `ws` goes — never for a workspace whose own list was not taken in yet
    fn narrow(&mut self, app: &App, reg: &Reg, ws: &str) {
        if !reg.imported.iter().any(|w| w == ws) { return }
        let w = wanted(app, reg, ws);
        self.all.retain(|g| g.workspace != ws || w.contains(&(g.server.clone(), g.url.clone())));
    }
    /// workspace `ws` holds `holds` now: its grants are what it holds signed in to as the installation and the list wants
    fn settle(&mut self, app: &App, reg: &Reg, ws: &str, holds: &[Value]) {
        let w = wanted(app, reg, ws);
        let mut mine: Vec<Grant> = holds.iter().filter(|e| e.get("brand").and_then(|b| b.as_bool()) == Some(true))
            .filter_map(|e| Some((e.get("name")?.as_str()?.to_string(), mcpid::normalize(e.get("url")?.as_str()?, Guard::of(app)).ok()?)))
            .filter(|k| w.contains(k)).map(|(server, url)| Grant { workspace: ws.to_string(), server, url }).collect();
        mine.sort_by(|a, b| a.server.cmp(&b.server));
        self.all.retain(|g| g.workspace != ws);
        self.all.extend(mine);
    }
    fn write(&self, app: &App) -> anyhow::Result<()> { if self.all != self.read { mcpconn::save_grants(app, &self.all)?; } Ok(()) }
}
/// What the list wants a workspace to be granted: its servers signed in to as the installation, by name and address
fn wanted(app: &App, reg: &Reg, ws: &str) -> HashSet<(String, String)> {
    reg.servers.iter().filter(|s| s.on(ws) && s.brand()).filter_map(|s| mcpid::normalize(&s.url, Guard::of(app)).ok().map(|u| (s.name.clone(), u))).collect()
}
fn grants_api(app: &App) -> Result<Grants, ApiError> { Grants::read(app).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.into())) }

pub(crate) const NOT_READY: crate::i18n::Text = text!("The service is still reading the list of workspaces — try again in a few seconds.");
/// A change of the list waits for the hub's first snapshot since the start: before it, every workspace would look new and
/// get every server for new workspaces. Reading the list does not wait.
pub(crate) fn ready(app: &App) -> Result<(), ApiError> { if app.hub.loaded() { Ok(()) } else { Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, NOT_READY.into())) } }

fn mark(app: &App, ws: &str, ids: &[String], o: Option<Outcome>) {
    let mut m = app.mcp_id.reg.apply.lock().unwrap();
    m.retain(|(id, w), _| w != ws || ids.contains(id));
    for id in ids {
        let o = o.clone().unwrap_or(Outcome { state: "pending", error: None, at: now(), note: None });
        m.insert((id.clone(), ws.to_string()), o);
    }
}
fn ids_on(reg: &Reg, ws: &str) -> Vec<String> { reg.servers.iter().filter(|s| s.on(ws)).map(|s| s.id.clone()).collect() }

// ---------- the values in the core's store ----------

fn scope(id: &str) -> String { format!("mcp:srv_{id}") }

async fn read_values(app: &App, id: &str) -> Result<Values, String> {
    match crate::channels::kept(app, reqwest::Method::GET, &format!("{}/values", scope(id)), None).await {
        Err(why) => Err(why.into()),
        Ok((200, v)) => v.get("value").and_then(|x| x.as_str()).and_then(|s| serde_json::from_str(s).ok()).ok_or_else(|| t!("the core gave the saved values in a form that is not understood").to_string()),
        Ok((404, _)) => Ok(Values::default()),
        Ok((code, _)) => Err(said!("the core did not give the saved values: {code}").into()),
    }
}
async fn write_values(app: &App, id: &str, v: &Values) -> Result<(), String> {
    if v.is_empty() { return erase_values(app, id).await }
    let value = serde_json::to_string(v).unwrap_or_default();
    match crate::channels::kept(app, reqwest::Method::PUT, &format!("{}/values", scope(id)), Some(&json!({ "value": value }))).await {
        Ok((code, _)) if (200..300).contains(&code) => Ok(()),
        Ok((code, _)) => Err(said!("the core did not save the values: {code}").into()),
        Err(why) => Err(why.into()),
    }
}
async fn erase_values(app: &App, id: &str) -> Result<(), String> {
    match crate::channels::kept(app, reqwest::Method::DELETE, &scope(id), None).await {
        Ok((code, _)) if (200..300).contains(&code) || code == 404 => Ok(()),
        Ok((code, _)) => Err(said!("the core did not delete the values: {code}").into()),
        Err(why) => Err(why.into()),
    }
}

/// A server as a workspace's list records it, with its values from the core's store. The outer error — the store cannot
/// be had (the whole laying out is tried again); the inner one — the store answered and a value of this server is not
/// there (only this server waits for the owner)
async fn rec_of(app: &App, s: &Server) -> Result<Result<Rec, String>, String> {
    let vals = if s.has_rows() { read_values(app, &s.id).await? } else { Values::default() };
    let pick = |names: &[String], m: &BTreeMap<String, String>, what: &str| -> Result<BTreeMap<String, String>, String> {
        names.iter().map(|n| m.get(n).map(|v| (n.clone(), v.clone())).ok_or_else(|| t!("the server “{}” has no saved value of the {what} “{n}” — enter it again", s.name))).collect()
    };
    let (headers, env) = match (pick(&s.headers, &vals.headers, t!("header")), pick(&s.env, &vals.env, t!("variable"))) { (Ok(h), Ok(e)) => (h, e), (Err(w), _) | (_, Err(w)) => return Ok(Err(w)) };
    Ok(Ok(Rec { name: s.name.clone(), transport: s.kind.clone(), command: s.command.clone(), args: s.args.clone(), url: s.url.clone(), headers, env, brand: s.brand(), off: s.engines_off.clone() }))
}

/// Whether a workspace's entry is this very server: the same way to reach it, the same values, the same sign-in and engines
async fn same_def(app: &App, s: &Server, r: &Rec) -> Result<bool, String> {
    let keys = |m: &BTreeMap<String, String>| m.keys().cloned().collect::<Vec<_>>();
    let quick = s.name == r.name && s.kind == r.transport && s.url == r.url && s.command == r.command && s.args == r.args && s.brand() == r.brand
        && sorted(&s.engines_off) == sorted(&r.off) && sorted(&s.headers) == keys(&r.headers) && sorted(&s.env) == keys(&r.env);
    if !quick { return Ok(false) }
    if r.headers.is_empty() && r.env.is_empty() { return Ok(true) }
    Ok(match rec_of(app, s).await? { Ok(mine) => mine.headers == r.headers && mine.env == r.env, Err(_) => false })
}

/// An id for a new server: its name in plain letters, made unique in the list
fn new_id(reg: &Reg, name: &str) -> String {
    let mut base: String = name.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    base = base.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    base.truncate(ID_MAX - 4);
    if base.is_empty() { base = "server".into(); }
    let mut id = base.clone();
    let mut n = 2;
    while reg.servers.iter().any(|s| s.id == id) { id = format!("{base}-{n}"); n += 1; }
    id
}

/// A server made of a workspace's own entry: on that workspace only; signed in to the way the entry says
fn from_rec(reg: &Reg, r: &Rec, ws: &str) -> Server {
    let t = now();
    let sign = if r.brand { "brand" } else if r.transport == "stdio" { "none" } else { "engine" };
    Server { id: new_id(reg, &r.name), name: r.name.clone(), title: String::new(), kind: r.transport.clone(), url: r.url.clone(), command: r.command.clone(), args: r.args.clone(),
        headers: r.headers.keys().cloned().collect(), env: r.env.keys().cloned().collect(), sign: sign.into(), sign_note: None,
        engines_off: sorted(&r.off.iter().filter(|e| ENGINES.contains(&e.as_str())).cloned().collect::<Vec<_>>()),
        workspaces: Where { later: false, on: vec![ws.to_string()] }, catalog: None, created_at: t, updated_at: t }
}

/// A workspace's own entries into the list (the caller holds the edit lock): one equal to a server of the list joins it;
/// any other becomes a server of its own. At the first meeting of the workspace its own entry wins over a server of that
/// name the list put on it without having seen its list: such a server leaves it when it differs. `replace` — the entries
/// are the whole list the workspace is to have (the old route): a server whose entry is gone or differs leaves it.
async fn merge(app: &App, reg: &mut Reg, ws: &str, recs: &[Rec], replace: bool) -> Result<(), String> {
    for i in 0..reg.servers.len() {
        if !reg.servers[i].on(ws) { continue }
        let keep = match recs.iter().find(|r| r.name == reg.servers[i].name) { Some(r) => same_def(app, &reg.servers[i], r).await?, None => !replace };
        if !keep { let s = &mut reg.servers[i]; s.workspaces.on.retain(|w| w != ws); s.updated_at = now(); }
    }
    for r in recs {
        if reg.servers.iter().any(|s| s.name == r.name && s.on(ws)) { continue }
        let mut joined = false;
        for i in 0..reg.servers.len() {
            if reg.servers[i].name != r.name || !same_def(app, &reg.servers[i], r).await? { continue }
            let s = &mut reg.servers[i];
            s.workspaces.on.push(ws.to_string()); s.workspaces.on.sort(); s.updated_at = now();
            joined = true;
            break
        }
        if joined { continue }
        let s = from_rec(reg, r, ws);
        write_values(app, &s.id, &Values { headers: r.headers.clone(), env: r.env.clone() }).await?;
        reg.servers.push(s);
    }
    Ok(())
}

/// A workspace's list split: the entries to take into the installation's list, and the platform's own (kept as they are)
fn split_held(items: &[Value]) -> (Vec<Rec>, Vec<Value>) {
    let (mut recs, mut kept) = (Vec::new(), Vec::new());
    for i in items {
        let name = i.get("name").and_then(|n| n.as_str()).unwrap_or("");
        if PLATFORM.iter().any(|(p, _)| *p == name) { kept.push(i.clone()); continue }
        match serde_json::from_value::<Rec>(i.clone()) { Ok(r) => recs.push(r), Err(_) => kept.push(i.clone()) }
    }
    (recs, kept)
}

// ---------- from the list to a workspace ----------

const OLD_ADAPTER: crate::i18n::Text = text!("the workspace's adapter is older than the service — the list will be applied once the adapter is updated");
const DAMAGED_WS: crate::i18n::Text = text!("the workspace's list of MCP servers (~/.cloudos/mcp.json) is damaged — repair or delete this file, then the installation's list will be applied");

/// What workspace `ws` holds now — when it can take the installation's list at all: its adapter knows the list's fields
/// (`mcp_list` ≥ 2 in its health: a server's `off`, a save's `keep`) and its own list can be read. → (entries, switch,
/// what the adapter left as a person made it, by server: agentd mcp.rs `notes_in`)
pub(crate) async fn held_of(app: &App, ws: &str) -> Result<(Vec<Value>, bool, Value), String> {
    let health = app.core_get(&format!("/projects/{ws}/agentd")).await.map_err(|e| short(&format!("{e:#}")))?;
    if health.get("mcp_list").and_then(|v| v.as_u64()).unwrap_or(0) < 2 { return Err(OLD_ADAPTER.into()) }
    let held = app.core_get(&format!("/projects/{ws}/mcp")).await.map_err(|e| short(&format!("{e:#}")))?;
    if held.get("unreadable").and_then(|u| u.as_bool()) == Some(true) { return Err(DAMAGED_WS.into()) }
    Ok((held.get("servers").and_then(|s| s.as_array()).cloned().unwrap_or_default(), held.get("bridge").and_then(|b| b.as_bool()).unwrap_or(true), held.get("notes").cloned().unwrap_or(Value::Null)))
}

fn is_platform(e: &Value) -> bool { PLATFORM.iter().any(|(p, _)| e.get("name").and_then(|n| n.as_str()) == Some(*p)) }
fn name_of(e: &Value) -> &str { e.get("name").and_then(|n| n.as_str()).unwrap_or("") }

/// What a laying out came to: the workspace's answer when the list was posted; the adapter's words on servers it left as
/// a person made them (by server name); the servers whose saved values are gone, with the words (by server id)
pub(crate) struct Ran { pub posted: Option<Value>, notes: HashMap<String, String>, lost: HashMap<String, String> }
/// The adapter's notes `[{server, engine, note}]` joined per server
fn notes_by_server(v: &Value) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    for n in v.as_array().into_iter().flatten() {
        let (Some(server), Some(note)) = (n.get("server").and_then(|s| s.as_str()), n.get("note").and_then(|s| s.as_str())) else { continue };
        let e = out.entry(server.to_string()).or_default();
        if !e.is_empty() { e.push_str("; "); }
        e.push_str(&short(note));
    }
    out
}

/// Make workspace `ws` hold what the list says: read its list, take in what is new there (once), post the list with the
/// switch when it differs. → whether it was posted. The outcome is remembered per server.
pub(crate) async fn reconcile(app: &App, ws: &str) -> Result<bool, String> {
    if !mcpconn::valid_workspace(ws) { return Err(said!("the workspace name will not do").into()) }
    let lock = ws_lock(app, ws); let _one = lock.lock().await;
    run_marked(app, ws, false).await.map(|r| r.posted.is_some())
}

/// `run`, its outcome remembered per server — `ok` with the adapter's words when it left a person's own entry, `failed`
/// for a server whose saved value is gone — and a failure of the whole tried again by the watch while the workspace runs,
/// 10 s → 5 min apart. The caller holds the workspace's lock.
pub(crate) async fn run_marked(app: &App, ws: &str, force: bool) -> Result<Ran, String> {
    if let Ok(reg) = load(app) { mark(app, ws, &ids_on(&reg, ws), None); }
    let r = run(app, ws, force).await;
    let reg = load(app).ok();
    let ids = reg.as_ref().map(|reg| ids_on(reg, ws)).unwrap_or_default();
    match &r {
        Ok(ran) => {
            let at = now();
            mark(app, ws, &ids, Some(Outcome { state: "ok", error: None, at, note: None }));
            let mut m = app.mcp_id.reg.apply.lock().unwrap();
            for s in reg.iter().flat_map(|r| r.servers.iter()).filter(|s| s.on(ws)) {
                let o = match ran.lost.get(&s.id) {
                    Some(words) => Outcome { state: "failed", error: Some(words.clone()), at, note: None },
                    None => Outcome { state: "ok", error: None, at, note: ran.notes.get(&s.name).cloned() },
                };
                m.insert((s.id.clone(), ws.to_string()), o);
            }
            drop(m);
            app.mcp_id.reg.retry.lock().unwrap().remove(ws);
            if ran.posted.is_some() { tracing::info!("MCP: the installation's list is applied in {ws}"); }
        }
        Err(e) => {
            mark(app, ws, &ids, Some(Outcome { state: "failed", error: Some(e.clone()), at: now(), note: None }));
            let mut retry = app.mcp_id.reg.retry.lock().unwrap();
            let n = retry.get(ws).map(|x| x.1 + 1).unwrap_or(0);
            retry.insert(ws.to_string(), (Instant::now() + Duration::from_secs((10u64 << n.min(5)).min(300)), n));
            tracing::warn!("MCP: the installation's list was not applied in {ws}: {e}");
        }
    }
    r
}

/// The laying out itself (the caller holds the workspace's lock). Under the edit lock, in one picture: the workspaces the
/// hub names are noticed (one remade is forgotten); at the first meeting the workspace's own servers come into the list; a
/// workspace new since the service's first look gets the servers for every new workspace; the servers on it are read with
/// their values — one whose value is gone stays as the workspace holds it —; the list and the grants (only taken away
/// here) are written at the end. The list goes with the platform's entries kept as the workspace has them at the save
/// (`keep`), and only when the rest differs or the switch does — or `force`. Then, the workspace holding the list, its
/// grants become what it holds and the list wants.
async fn run(app: &App, ws: &str, force: bool) -> Result<Ran, String> {
    let (items, bridge, held_notes) = held_of(app, ws).await?;
    let (recs, kept) = split_held(&items);
    let mut ours: Vec<Value> = Vec::new();
    let mut lost: HashMap<String, String> = HashMap::new();
    {
        let _e = app.mcp_id.reg.edit.lock().await;
        let mut reg = load(app)?;
        let mut g = Grants::read(app)?;
        let mut changed = notice(app, &mut reg, &mut g);
        if !reg.imported.iter().any(|w| w == ws) {
            merge(app, &mut reg, ws, &recs, false).await?;
            reg.imported.push(ws.to_string());
            changed = true;
        }
        if reg.fresh.iter().any(|w| w == ws) {
            let mut taken: HashSet<String> = reg.servers.iter().filter(|s| s.on(ws)).map(|s| s.name.clone()).collect();
            for s in reg.servers.iter_mut().filter(|s| s.workspaces.later && !s.on(ws)) {
                if !taken.insert(s.name.clone()) { continue }
                s.workspaces.on.push(ws.to_string()); s.workspaces.on.sort(); s.updated_at = now();
            }
            reg.fresh.retain(|w| w != ws);
            changed = true;
        }
        for s in reg.servers.iter().filter(|s| s.on(ws)) {
            match rec_of(app, s).await? {
                Ok(r) => ours.push(serde_json::to_value(r).unwrap_or(Value::Null)),
                // left as the workspace holds it (or not added), and said for this server
                Err(words) => { lost.insert(s.id.clone(), words); if let Some(h) = items.iter().find(|i| !is_platform(i) && name_of(i) == s.name) { ours.push(h.clone()); } }
            }
        }
        if changed { save(app, &reg).map_err(|e| format!("{e:#}"))?; }
        g.narrow(app, &reg, ws);
        g.write(app).map_err(|e| format!("{e:#}"))?;
    }
    app.mcp_id.reg.platform.lock().unwrap().insert(ws.to_string(), kept.iter().filter(|k| is_platform(k)).cloned().collect());
    // the workspace's entries this list could not read go back as they are
    for k in kept.iter().filter(|k| !is_platform(k)) { if !ours.iter().any(|o| name_of(o) == name_of(k)) { ours.push(k.clone()); } }
    let on = mcpconn::master_on(app);
    let held_ours: Vec<Value> = items.iter().filter(|i| !is_platform(i)).cloned().collect();
    let (posted, holds, notes) = if !force && bridge == on && canon(&held_ours) == canon(&ours) { (None, held_ours, held_notes) } else {
        let mut servers: Vec<Value> = kept.into_iter().filter(is_platform).collect();
        servers.extend(ours.iter().cloned());
        let keep: Vec<&str> = PLATFORM.iter().map(|(p, _)| *p).collect();
        let answer = app.core_post(&format!("/projects/{ws}/mcp"), &json!({ "servers": servers, "bridge": on, "keep": keep })).await.map_err(|e| short(&format!("{e:#}")))?;
        let notes = answer.get("notes").cloned().unwrap_or(Value::Null);
        (Some(answer), ours, notes)
    };
    // the workspace holds the list now: grants are added or changed to what it holds and the list wants
    {
        let _e = app.mcp_id.reg.edit.lock().await;
        let reg = load(app)?;
        let mut g = Grants::read(app)?;
        if reg.imported.iter().any(|w| w == ws) { g.settle(app, &reg, ws, &holds); }
        g.write(app).map_err(|e| format!("{e:#}"))?;
    }
    Ok(Ran { posted, notes: notes_by_server(&notes), lost })
}

/// The touched running workspaces are laid out, waited for up to `APPLY_WAIT`; what does not finish goes on
async fn apply(app: &Arc<App>, touched: impl IntoIterator<Item = String>) {
    let running = app.hub.running();
    let set: BTreeSet<String> = touched.into_iter().filter(|w| running.contains(w)).collect();
    if let Ok(reg) = load(app) { for w in &set { mark(app, w, &ids_on(&reg, w), None); } }
    let handles: Vec<_> = set.into_iter().map(|w| { let a = app.clone(); tokio::spawn(async move { let _ = reconcile(&a, &w).await; }) }).collect();
    let _ = tokio::time::timeout(apply_wait(app), futures_util::future::join_all(handles)).await;
}

/// The relay's watch (mcprelay.rs, every 10 s): every running workspace is laid out once since it started — at service
/// start every running one; one that failed (here or after a change of the list) is tried again, 10 s → 5 min apart.
pub(crate) fn watch(app: &Arc<App>) {
    let running: HashSet<String> = known(app).into_iter().filter(Known::running).map(|k| k.name).collect();
    let at = Instant::now();
    let due: Vec<String> = {
        let mut started = app.mcp_id.reg.started.lock().unwrap();
        let mut retry = app.mcp_id.reg.retry.lock().unwrap();
        started.retain(|w| running.contains(w));
        retry.retain(|w, _| running.contains(w));
        let mut due: Vec<String> = running.iter().filter(|w| started.insert((*w).clone())).cloned().collect();
        for (w, (when, _)) in retry.iter_mut() { if *when <= at { due.push(w.clone()); *when = at + Duration::from_secs(3600); } }
        due.sort(); due.dedup();
        due
    };
    for w in due { let a = app.clone(); tokio::spawn(async move { let _ = reconcile(&a, &w).await; }); }
}

/// The checks the adapter makes of a list (agentd mcp.rs `validate`), and the size the core keeps of a server's values:
/// what the old route saves must pass them before the installation's list takes it
fn check_recs(recs: &[Rec]) -> Result<(), ApiError> {
    let mut names = HashSet::new();
    for r in recs {
        if !valid_name(&r.name) { return Err(bad(said!("The name “{}” must be Latin letters, digits, “-”, “_”, “.”, up to 64 characters, beginning with a letter or a digit.", short(&r.name)))) }
        if !names.insert(r.name.as_str()) { return Err(bad(said!("The name “{}” is there twice.", r.name))) }
        match r.transport.as_str() {
            "stdio" => if r.command.trim().is_empty() { return Err(bad(said!("{}: a command is needed.", r.name))) },
            "http" | "sse" => if !(r.url.starts_with("http://") || r.url.starts_with("https://")) { return Err(bad(said!("{}: the address must begin with http:// or https://.", r.name))) },
            _ => return Err(bad(said!("{}: the kind of connection must be http, sse or stdio.", r.name))),
        }
        if r.brand && r.transport == "stdio" { return Err(bad(said!("{}: connecting under the installation's name is only for http and sse.", r.name))) }
        values_fit(&Values { headers: r.headers.clone(), env: r.env.clone() }).map_err(|e| bad(format!("{}: {}", r.name, e.1)))?;
    }
    Ok(())
}

/// The old route (`PUT /agents/api/mcp/workspaces/{ws}`, mcpconn.rs) saves `servers` as the whole list of `ws`: the
/// installation's list takes it first — all of it or nothing; grants only taken away here —, and the route then brings
/// the workspace to the list (which adds the grants it holds). The saved list is the whole of it: nothing "for every new
/// workspace" is added to it.
pub(crate) async fn import_saved(app: &App, ws: &str, servers: &[Value]) -> Result<(), ApiError> {
    let (recs, _) = split_held(servers);
    check_recs(&recs)?;
    let _e = app.mcp_id.reg.edit.lock().await;
    let mut reg = load_api(app)?;
    let mut g = grants_api(app)?;
    notice(app, &mut reg, &mut g);
    merge(app, &mut reg, ws, &recs, true).await.map_err(|e| upstream(said!("The list was not taken over: {e}")))?;
    if !reg.imported.iter().any(|w| w == ws) { reg.imported.push(ws.to_string()); }
    reg.fresh.retain(|w| w != ws);
    save(app, &reg)?;
    g.narrow(app, &reg, ws);
    g.write(app)?;
    Ok(())
}

// ---------- checks of a change ----------

/// A server name: what the engines see (agentd mcp.rs `valid_name`)
fn valid_name(n: &str) -> bool { n.chars().next().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false) && n.chars().count() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) }
fn check_name(n: &str) -> Result<(), ApiError> {
    if let Some((_, t)) = PLATFORM.iter().find(|(p, _)| *p == n) { return Err(bad(said!("The name “{n}” is taken by the platform's server “{t}” — choose another."))) }
    if !valid_name(n) { return Err(bad(said!("A server name must be Latin letters, digits, “-”, “_”, “.”, up to 64 characters, beginning with a letter or a digit."))) }
    Ok(())
}
fn check_url(u: &str) -> Result<String, ApiError> {
    let u = u.trim();
    let ok = reqwest::Url::parse(u).map(|x| matches!(x.scheme(), "http" | "https") && x.username().is_empty() && x.password().is_none() && x.host_str().map(|h| !h.is_empty()).unwrap_or(false)).unwrap_or(false);
    if ok && u.len() <= 2048 { Ok(u.to_string()) } else { Err(bad(M_URL)) }
}
fn plain(t: &str) -> bool { !t.chars().any(|c| c.is_control()) }

/// Two servers of one name must not meet in a workspace, nor both be for every new workspace
fn clash(reg: &Reg, me: &Server) -> Result<(), ApiError> {
    for o in reg.servers.iter().filter(|o| o.id != me.id && o.name == me.name) {
        let other = if o.title.is_empty() { o.id.clone() } else { o.title.clone() };
        if let Some(w) = me.workspaces.on.iter().find(|w| o.on(w)) {
            return Err(conflict(said!("The workspace {w} already has a server named “{}” ({other}): names do not repeat within one workspace — remove it from there or give another name.", me.name)))
        }
        if me.workspaces.later && o.workspaces.later {
            return Err(conflict(said!("A server named “{}” ({other}) is already on for new workspaces: a new workspace would get two of them — leave “New workspaces” to one of them or give another name.", me.name)))
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct RowIn { name: String, #[serde(default)] value: Option<String> }
/// Where a server is on, as a change: `on` (when given) is the whole set, then `remove` and `add` change it; `later` only
/// when given
#[derive(Deserialize, Default)]
struct WhereIn { later: Option<bool>, on: Option<Vec<String>>, add: Option<Vec<String>>, remove: Option<Vec<String>> }
/// A request's fields; every one may be left out of a change
#[derive(Deserialize, Default)]
struct Body {
    name: Option<String>, title: Option<String>, kind: Option<String>, url: Option<String>, command: Option<String>, args: Option<Vec<String>>,
    headers: Option<Vec<RowIn>>, env: Option<Vec<RowIn>>, sign: Option<String>, engines_off: Option<Vec<String>>, workspaces: Option<WhereIn>,
    #[serde(default, deserialize_with = "present")] catalog: Option<Option<String>>,
}
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> { Option::<String>::deserialize(d).map(Some) }
/// The body: its own words on a wrong one — the parser's would quote what it did not take, a value too
fn body_of(v: Value) -> Result<Body, ApiError> {
    if !v.is_object() { return Err(bad(said!("An object with the server's fields is needed."))) }
    serde_json::from_value(v).map_err(|_| bad(said!("Check the server's fields: the name, the kind, the address or the command are strings, the arguments and the engines are lists of strings, the rows of headers and variables are {{name, value}}.")))
}

/// The rows of a request over what is saved: a value — that value; a saved name without a value — the saved one; a saved
/// name left out — deleted. Nothing of a value goes into a message. → (names in order, values)
fn rows(given: &[RowIn], saved: &BTreeMap<String, String>, header: bool) -> Result<(Vec<String>, BTreeMap<String, String>), ApiError> {
    let what = if header { said!("header") } else { said!("variable") };
    if given.len() > ROWS_MAX { return Err(bad(said!("{ROWS_MAX} rows of {} at most.", if header { said!("headers") } else { said!("variables") }))) }
    let (mut names, mut vals) = (Vec::new(), BTreeMap::new());
    for r in given {
        let n = r.name.trim();
        let ok = if header { !n.is_empty() && n.len() <= 128 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') }
            else { n.len() <= 128 && n.chars().next().map(|c| c.is_ascii_alphabetic() || c == '_').unwrap_or(false) && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') };
        if !ok { return Err(bad(if header { said!("The header name “{}” must be Latin letters, digits, “-” and “_”.", short(n)) } else { said!("The variable name “{}” must be Latin letters, digits and “_”, not beginning with a digit.", short(n)) })) }
        if names.iter().any(|x| x == n) { return Err(bad(said!("The row of the {what} “{n}” is given twice."))) }
        let v = match &r.value {
            Some(v) => v.clone(),
            None => saved.get(n).cloned().ok_or_else(|| bad(said!("The {what} “{n}” has no value — enter it.")))?,
        };
        if v.len() > VALUE_MAX || v.contains('\0') || (header && (v.contains('\n') || v.contains('\r'))) { return Err(bad(said!("The value of the {what} “{n}” must be {}up to {} characters.", if header { said!("one line of ") } else { Default::default() }, VALUE_MAX))) }
        names.push(n.to_string());
        vals.insert(n.to_string(), v);
    }
    Ok((names, vals))
}
fn values_fit(v: &Values) -> Result<(), ApiError> {
    if serde_json::to_string(v).map(|s| s.len()).unwrap_or(0) > VALUES_MAX { return Err(bad(said!("The values of the headers and variables of one server are up to 16 KB together."))) }
    Ok(())
}

/// The request's own parts of a server (not its sign-in, rows or id) laid over `s`
fn fill(s: &mut Server, b: &Body, creating: bool) -> Result<(), ApiError> {
    if let Some(n) = &b.name { let n = n.trim(); check_name(n)?; s.name = n.to_string(); }
    if let Some(t) = &b.title { let t = t.trim(); if t.chars().count() > TITLE_MAX || !plain(t) { return Err(bad(said!("The server's caption is one line of up to {TITLE_MAX} characters."))) } s.title = t.to_string(); }
    if let Some(k) = &b.kind { let k = k.trim(); if !matches!(k, "http" | "sse" | "stdio") { return Err(bad(said!("The kind of connection must be http, sse or stdio."))) } s.kind = k.to_string(); }
    if creating && s.kind.is_empty() { return Err(bad(said!("The kind of connection must be http, sse or stdio."))) }
    if s.kind == "stdio" {
        if let Some(c) = &b.command { s.command = c.trim().to_string(); }
        if let Some(a) = &b.args { s.args = a.clone(); }
        s.url.clear();
        if s.command.is_empty() || s.command.len() > 4096 || !plain(&s.command) { return Err(bad(said!("The command that starts the server is needed — one line."))) }
        if s.args.len() > ARGS_MAX || s.args.iter().any(|a| a.len() > 4096 || a.contains('\0')) { return Err(bad(said!("Up to {ARGS_MAX} arguments, each up to 4096 characters."))) }
    } else {
        if let Some(u) = &b.url { s.url = u.trim().to_string(); }
        s.url = check_url(&s.url)?;
        s.command.clear(); s.args.clear();
    }
    if let Some(e) = &b.engines_off {
        for x in e { if !ENGINES.contains(&x.as_str()) { return Err(bad(said!("Unknown engine “{}”: it can be {}.", short(x), ENGINES.join(", ")))) } }
        s.engines_off = sorted(e);
    }
    if let Some(w) = &b.workspaces {
        if let Some(x) = w.on.iter().chain(w.add.iter()).chain(w.remove.iter()).flatten().find(|x| !mcpconn::valid_workspace(x)) { return Err(bad(said!("The workspace name “{}” will not do.", short(x)))) }
        if let Some(l) = w.later { s.workspaces.later = l; }
        if let Some(on) = &w.on { s.workspaces.on = on.clone(); }
        if let Some(r) = &w.remove { s.workspaces.on.retain(|x| !r.contains(x)); }
        if let Some(a) = &w.add { s.workspaces.on.extend(a.iter().cloned()); }
        s.workspaces.on = sorted(&s.workspaces.on);
    }
    if let Some(c) = &b.catalog {
        s.catalog = match c.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
            None => None,
            Some(c) if c.len() <= 64 && c.chars().all(|x| x.is_ascii_alphanumeric() || x == '-' || x == '_') => Some(c.to_string()),
            Some(_) => return Err(bad(said!("A catalog entry takes Latin letters, digits, “-”, “_”."))),
        };
    }
    Ok(())
}

/// Signing in as the installation can be had for this URL now: the switch on, an https address without a query or a
/// login, and the server lets the installation register (`mcpid::ensure`, kept or new)
async fn brand_ok(app: &App, url: &str) -> Result<(), ApiError> {
    if !mcpconn::master_on(app) { return Err(bad(SWITCH_OFF)) }
    let key = mcpid::normalize(url, Guard::of(app))?;
    mcpid::ensure(app, &key, false).await?;
    Ok(())
}
fn note_of(e: &ApiError) -> String {
    if e.1 == SWITCH_OFF { return t!("Sign-in as the installation is off in the settings — each engine signs in to the server by itself.").into() }
    t!("The server does not accept a sign-in as the installation ({}) — each engine signs in to it by itself.", e.1.now().trim_end_matches('.'))
}

/// How the server is signed in to, and the note when it is not as the installation although that was tried. Asked for
/// nothing on a new server reached by URL — as the installation first, and as each engine when that cannot be had (a
/// server that came with a key, or lets anyone in, has no sign-in at all); asked
/// for "brand" — as the installation or an error. A server already signed in to as the installation stays so; its new
/// URL must allow it (registered while the switch is on).
async fn decide_sign(app: &App, s: &Server, asked: Option<&str>, old: Option<&Server>) -> Result<(String, Option<String>), ApiError> {
    let asked = asked.map(str::trim).filter(|a| !a.is_empty());
    if let Some(a) = asked { if !matches!(a, "brand" | "engine" | "none") { return Err(bad(said!("The sign-in must be brand (as the installation), engine (each engine by itself) or none (no sign-in)."))) } }
    if s.kind == "stdio" {
        if asked == Some("brand") { return Err(bad(said!("Sign-in as the installation is only for servers by address (http, sse)."))) }
        return Ok(("none".into(), None))
    }
    let moved = old.map(|o| o.url != s.url || o.kind == "stdio").unwrap_or(true);
    let keep_brand = |url: String| async move {
        mcpid::normalize(&url, Guard::of(app))?;
        if mcpconn::master_on(app) { brand_ok(app, &url).await?; }
        Ok::<_, ApiError>(())
    };
    match (asked, old) {
        (Some("brand"), Some(o)) if o.brand() && !moved => Ok(("brand".into(), None)),
        (Some("brand"), _) => { brand_ok(app, &s.url).await?; Ok(("brand".into(), None)) }
        (Some(a), _) => Ok((a.to_string(), None)),
        (None, Some(o)) if o.kind != "stdio" => {
            if o.brand() { if moved { keep_brand(s.url.clone()).await?; } return Ok(("brand".into(), None)) }
            Ok((o.sign.clone(), if moved { None } else { o.sign_note.clone() }))
        }
        // a key the owner gave with the server is its sign-in: the server is asked nothing
        (None, _) if !s.headers.is_empty() => Ok(("none".into(), None)),
        (None, _) => match brand_ok(app, &s.url).await {
            Ok(()) => Ok(("brand".into(), None)),
            // it lets anyone in: there is nothing to sign in to, and nothing to tell the owner
            Err(e) if e.1.en().contains(mcpid::OPEN.key) => Ok(("none".into(), None)),
            Err(e) => Ok(("engine".into(), Some(note_of(&e)))),
        },
    }
}

// ---------- the API ----------

/// The connection's state of a server signed in to as the installation (mcpconn.rs)
async fn connection(app: &App, url: &str) -> String {
    let Ok(key) = mcpid::normalize(url, Guard::of(app)) else { return "unavailable".into() };
    mcpconn::status(app, &key).await.ok().and_then(|v| v.get("state").and_then(|s| s.as_str()).map(str::to_string)).unwrap_or_else(|| "unavailable".into())
}

async fn view(app: &App, s: &Server, running: &HashSet<String>) -> Value {
    let conn = if s.brand() { json!(connection(app, &s.url).await) } else { Value::Null };
    let apply: serde_json::Map<String, Value> = {
        let m = app.mcp_id.reg.apply.lock().unwrap();
        s.workspaces.on.iter().map(|w| {
            let v = if !running.contains(w) { json!({ "state": "stopped" }) } else {
                match m.get(&(s.id.clone(), w.clone())) {
                    Some(o) if o.state == "failed" => json!({ "state": "failed", "error": o.error, "at": o.at }),
                    Some(o) if o.state == "ok" => match &o.note { Some(n) => json!({ "state": "ok", "at": o.at, "note": n }), None => json!({ "state": "ok", "at": o.at }) },
                    _ => json!({ "state": "pending" }),
                }
            };
            (w.clone(), v)
        }).collect()
    };
    let health = app.mcp_id.reg.health.lock().unwrap().get(&s.id).cloned().unwrap_or(Value::Null);
    let rows = |names: &[String]| names.iter().map(|n| json!({ "name": n, "saved": true })).collect::<Vec<_>>();
    json!({
        "id": s.id, "name": s.name, "title": s.title, "kind": s.kind, "url": s.url, "command": s.command, "args": s.args,
        "headers": rows(&s.headers), "env": rows(&s.env), "sign": s.sign, "sign_note": s.sign_note, "engines_off": s.engines_off,
        "workspaces": s.workspaces, "catalog": s.catalog, "created_at": s.created_at, "updated_at": s.updated_at,
        "state": { "connection": conn, "apply": apply, "health": health },
    })
}
async fn view_of(app: &App, id: &str) -> Result<Value, ApiError> {
    let s = load_api(app)?.servers.into_iter().find(|s| s.id == id).ok_or_else(not_found)?;
    Ok(view(app, &s, &app.hub.running()).await)
}

/// `GET /agents/api/mcp/servers` → {brand: {name, on}, servers, platform, workspaces: [{name, running}]}
pub async fn list(State(app): State<Arc<App>>) -> Result<Json<Value>, ApiError> {
    let reg = load_api(&app)?;
    let running = app.hub.running();
    let mut servers = Vec::new();
    for s in &reg.servers { servers.push(view(&app, s, &running).await); }
    let platform: Vec<Value> = {
        let held = app.mcp_id.reg.platform.lock().unwrap();
        PLATFORM.iter().filter_map(|(name, title)| {
            let mut ws: Vec<&String> = held.iter().filter(|(_, l)| l.iter().any(|e| e.get("name").and_then(|n| n.as_str()) == Some(*name))).map(|(w, _)| w).collect();
            ws.sort();
            let e = held.values().flatten().find(|e| e.get("name").and_then(|n| n.as_str()) == Some(*name))?;
            let command = std::iter::once(e.get("command").and_then(|c| c.as_str()).unwrap_or("").to_string()).chain(e.get("args").and_then(|a| a.as_array()).into_iter().flatten().filter_map(|a| a.as_str().map(str::to_string))).collect::<Vec<_>>().join(" ");
            Some(json!({ "id": name, "name": name, "title": title.now(), "command": command, "workspaces": ws }))
        }).collect()
    };
    let workspaces: Vec<Value> = known(&app).into_iter().map(|k| json!({ "name": k.name, "running": k.running() })).collect();
    Ok(Json(json!({ "brand": { "name": mcpid::brand_of(&app), "on": mcpconn::master_on(&app) }, "servers": servers, "platform": platform, "workspaces": workspaces })))
}

/// `POST /agents/api/mcp/servers` → 201 the server. `workspaces` left out — on every workspace known now and every one
/// made later; given — a change of the empty set (`{later?, on?, add?, remove?}`)
pub async fn create(State(app): State<Arc<App>>, Json(v): Json<Value>) -> Result<(StatusCode, Json<Value>), ApiError> {
    ready(&app)?;
    let b = body_of(v)?;
    let t = now();
    let mut s = Server { created_at: t, updated_at: t, workspaces: Where { later: true, on: known(&app).into_iter().map(|k| k.name).collect() }, ..Default::default() };
    if b.name.is_none() { return Err(bad(said!("A server name is needed."))) }
    if b.workspaces.is_some() { s.workspaces = Where::default(); }
    fill(&mut s, &b, true)?;
    let empty = BTreeMap::new();
    let (hn, hv) = if s.kind == "stdio" { (Vec::new(), BTreeMap::new()) } else { rows(b.headers.as_deref().unwrap_or(&[]), &empty, true)? };
    let (en, ev) = if s.kind == "stdio" { rows(b.env.as_deref().unwrap_or(&[]), &empty, false)? } else { (Vec::new(), BTreeMap::new()) };
    let vals = Values { headers: hv, env: ev };
    values_fit(&vals)?;
    s.headers = hn; s.env = en;
    // a clash is told before the server is asked anything
    clash(&load_api(&app)?, &s)?;
    let (sign, note) = decide_sign(&app, &s, b.sign.as_deref(), None).await?;
    s.sign = sign; s.sign_note = note;
    {
        let _e = app.mcp_id.reg.edit.lock().await;
        let mut reg = load_api(&app)?;
        let mut g = grants_api(&app)?;
        notice(&app, &mut reg, &mut g);
        // the first look is over with the first server, too: a workspace noticed after a server made while none was known
        // is new
        reg.looked = true;
        clash(&reg, &s)?;
        s.id = new_id(&reg, &s.name);
        write_values(&app, &s.id, &vals).await.map_err(|e| upstream(said!("The values were not saved: {e}")))?;
        reg.servers.push(s.clone());
        save(&app, &reg)?;
        for w in &s.workspaces.on { g.narrow(&app, &reg, w); }
        g.write(&app)?;
    }
    apply(&app, s.workspaces.on.clone()).await;
    Ok((StatusCode::CREATED, Json(view_of(&app, &s.id).await?)))
}

/// `PUT /agents/api/mcp/servers/{id}` (any of the fields; `workspaces` as a change `{later?, on?, add?, remove?}`) → the
/// server. The request's fields are laid over the server as it stands when the change is made — a workspace joined to it
/// meanwhile stays; how it is signed in to, decided before over the network, is carried over only when the request
/// touched it.
pub async fn update(State(app): State<Arc<App>>, Path(id): Path<String>, Json(v): Json<Value>) -> Result<Json<Value>, ApiError> {
    ready(&app)?;
    let b = body_of(v)?;
    let old = load_api(&app)?.servers.into_iter().find(|s| s.id == id).ok_or_else(not_found)?;
    let mut pre = old.clone();
    fill(&mut pre, &b, false)?;
    clash(&load_api(&app)?, &pre)?;
    let decided = decide_sign(&app, &pre, b.sign.as_deref(), Some(&old)).await?;
    let signs = b.sign.is_some() || b.url.is_some() || b.kind.is_some();
    let (touched, s): (BTreeSet<String>, Server);
    {
        let _e = app.mcp_id.reg.edit.lock().await;
        let mut reg = load_api(&app)?;
        let mut g = grants_api(&app)?;
        notice(&app, &mut reg, &mut g);
        let i = reg.servers.iter().position(|x| x.id == id).ok_or_else(not_found)?;
        let cur = reg.servers[i].clone();
        let mut next = cur.clone();
        fill(&mut next, &b, false)?;
        if signs { next.sign = decided.0.clone(); next.sign_note = decided.1.clone(); }
        if next.kind == "stdio" { next.sign = "none".into(); next.sign_note = None; }
        let saved = if cur.has_rows() { read_values(&app, &id).await.map_err(|e| upstream(said!("The saved values were not read: {e}")))? } else { Values::default() };
        let keep = |names: &[String], m: &BTreeMap<String, String>| (names.to_vec(), m.iter().filter(|(k, _)| names.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect::<BTreeMap<_, _>>());
        let (hn, hv) = if next.kind == "stdio" { (Vec::new(), BTreeMap::new()) } else { match &b.headers { Some(r) => rows(r, &saved.headers, true)?, None => keep(&cur.headers, &saved.headers) } };
        let (en, ev) = if next.kind != "stdio" { (Vec::new(), BTreeMap::new()) } else { match &b.env { Some(r) => rows(r, &saved.env, false)?, None => keep(&cur.env, &saved.env) } };
        let vals = Values { headers: hv, env: ev };
        values_fit(&vals)?;
        next.headers = hn; next.env = en;
        next.updated_at = now();
        clash(&reg, &next)?;
        if vals != saved { write_values(&app, &id, &vals).await.map_err(|e| upstream(said!("The values were not saved: {e}")))?; }
        reg.servers[i] = next.clone();
        save(&app, &reg)?;
        touched = old.workspaces.on.iter().chain(cur.workspaces.on.iter()).chain(next.workspaces.on.iter()).cloned().collect();
        for w in &touched { g.narrow(&app, &reg, w); }
        g.write(&app)?;
        s = next;
    }
    // the health of before is of another definition
    if old.url != s.url || old.command != s.command || old.name != s.name { app.mcp_id.reg.health.lock().unwrap().remove(&id); }
    apply(&app, touched).await;
    Ok(Json(view_of(&app, &id).await?))
}

/// `DELETE /agents/api/mcp/servers/{id}` → 204. Its saved values go; the installation's sign-in to its URL ends when no
/// grant of any workspace names that URL any more.
pub async fn remove(State(app): State<Arc<App>>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    ready(&app)?;
    let gone = {
        let _e = app.mcp_id.reg.edit.lock().await;
        let mut reg = load_api(&app)?;
        let mut g = grants_api(&app)?;
        notice(&app, &mut reg, &mut g);
        let i = reg.servers.iter().position(|x| x.id == id).ok_or_else(not_found)?;
        let s = reg.servers[i].clone();
        if let Err(e) = erase_values(&app, &id).await { if s.has_rows() { return Err(upstream(said!("The saved values were not deleted ({e}) — try again."))) } }
        reg.servers.remove(i);
        save(&app, &reg)?;
        for w in &s.workspaces.on { g.narrow(&app, &reg, w); }
        g.write(&app)?;
        s
    };
    { app.mcp_id.reg.apply.lock().unwrap().retain(|(sid, _), _| *sid != id); app.mcp_id.reg.health.lock().unwrap().remove(&id); }
    apply(&app, gone.workspaces.on.clone()).await;
    if gone.brand() { end_sign_in(&app, &gone.url).await; }
    Ok(StatusCode::NO_CONTENT)
}
/// The installation's sign-in to `url` ends — unless a server of the list signed in to as the installation, or a grant of
/// a workspace the hub knows (one whose own list was not taken in yet keeps its own), still uses it. A grant of a
/// workspace that no longer exists keeps nothing alive; while the hub knows no workspace at all, nothing is ended.
async fn end_sign_in(app: &App, url: &str) {
    let g = Guard::of(app);
    let Ok(key) = mcpid::normalize(url, g) else { return };
    let Ok(reg) = load(app) else { return };
    if reg.servers.iter().any(|s| s.brand() && mcpid::normalize(&s.url, g).ok().as_deref() == Some(key.as_str())) { return }
    let hub: HashSet<String> = app.hub.snapshot()["projects"].as_array().into_iter().flatten()
        .filter(|p| !p.get("status").and_then(|s| s.as_str()).unwrap_or("").starts_with("delet"))
        .filter_map(|p| p.get("name").and_then(|n| n.as_str()).map(str::to_string)).collect();
    if hub.is_empty() { return }
    let Ok(grants) = mcpconn::grants_strict(app) else { return };
    if grants.iter().any(|x| x.url == key && hub.contains(&x.workspace)) { return }
    if !matches!(mcpid::kept(app, &key), Ok(Some(_))) { return }
    match tokio::time::timeout(Duration::from_secs(30), mcpconn::sign_out(app, &key)).await {
        Ok(Ok(_)) => tracing::info!("MCP: the server is removed — the installation is signed out of it"),
        _ => tracing::warn!("MCP: the server is removed, but the installation could not be signed out of it"),
    }
}

// ---------- the checks of the connections ----------

async fn health_of(app: &App, ws: &str) -> Result<Vec<Value>, String> {
    match tokio::time::timeout(HEALTH_LIMIT, app.core_call(reqwest::Method::GET, &format!("/projects/{ws}/mcp/health?refresh=1"), None)).await {
        Err(_) => Err(said!("the check did not fit into {} s", HEALTH_LIMIT.as_secs()).into()),
        Ok(Err(e)) => Err(short(&format!("{e:#}"))),
        Ok(Ok(v)) => Ok(v.get("servers").and_then(|s| s.as_array()).cloned().unwrap_or_default()),
    }
}
/// One server in one workspace's check (it checks through Claude Code's list)
fn health_entry(s: &Server, got: &Result<Vec<Value>, String>) -> Value {
    if s.engines_off.iter().any(|e| e == "claude") { return json!({ "status": "unknown", "detail": t!("Claude Code does not get this server, and the check goes through it.") }) }
    match got {
        Err(e) => json!({ "status": "unknown", "detail": t!("the workspace did not answer: {e}") }),
        Ok(list) => match list.iter().find(|h| h.get("name").and_then(|n| n.as_str()) == Some(s.name.as_str())) {
            Some(h) => {
                let st = h.get("status").and_then(|x| x.as_str()).filter(|x| matches!(*x, "ok" | "auth" | "fail" | "unknown")).unwrap_or("unknown");
                json!({ "status": st, "detail": short(h.get("detail").and_then(|d| d.as_str()).unwrap_or("")) })
            }
            None => json!({ "status": "unknown", "detail": t!("Claude Code in the workspace does not know this server — perhaps the list is not laid out yet.") }),
        },
    }
}
async fn checks(app: &App, wanted: BTreeSet<String>) -> HashMap<String, Result<Vec<Value>, String>> {
    let got = futures_util::future::join_all(wanted.iter().map(|w| health_of(app, w))).await;
    wanted.into_iter().zip(got).collect()
}

/// `POST /agents/api/mcp/servers/{id}/check` → {at, workspaces: {W: {status, detail}}}: in every running workspace it is on
pub async fn check_one(State(app): State<Arc<App>>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    let s = load_api(&app)?.servers.into_iter().find(|s| s.id == id).ok_or_else(not_found)?;
    let running = app.hub.running();
    let got = checks(&app, s.workspaces.on.iter().filter(|w| running.contains(*w)).cloned().collect()).await;
    let ws: serde_json::Map<String, Value> = got.iter().map(|(w, r)| (w.clone(), health_entry(&s, r))).collect();
    let v = json!({ "at": now(), "workspaces": ws });
    app.mcp_id.reg.health.lock().unwrap().insert(id, v.clone());
    Ok(Json(v))
}
/// `POST /agents/api/mcp/check` → {at, servers: {id: {at, workspaces}}}: each running workspace checked once
pub async fn check_all(State(app): State<Arc<App>>) -> Result<Json<Value>, ApiError> {
    let reg = load_api(&app)?;
    let running = app.hub.running();
    let got = checks(&app, reg.servers.iter().flat_map(|s| s.workspaces.on.iter()).filter(|w| running.contains(*w)).cloned().collect()).await;
    let at = now();
    let mut out = serde_json::Map::new();
    for s in &reg.servers {
        let ws: serde_json::Map<String, Value> = s.workspaces.on.iter().filter_map(|w| got.get(w).map(|r| (w.clone(), health_entry(s, r)))).collect();
        let v = json!({ "at": at, "workspaces": ws });
        app.mcp_id.reg.health.lock().unwrap().insert(s.id.clone(), v.clone());
        out.insert(s.id.clone(), v);
    }
    Ok(Json(json!({ "at": at, "servers": out })))
}

// ---------- what a person pastes into "Own server" ----------

const M_JSON: crate::i18n::Text = text!("Check the JSON you pasted: it cannot be read.");
const M_NONE: crate::i18n::Text = text!("The block has no server with an address or a command.");
const M_ADD: crate::i18n::Text = text!("Check the mcp add line: it must have a name and an address or a command.");
const M_URL: crate::i18n::Text = text!("An http or https address without a login and a password in it is needed.");
const M_VAR: crate::i18n::Text = text!("Values like $VARIABLE in a command are not filled in: write the values themselves.");
const M_LONG: crate::i18n::Text = text!("What you pasted is longer than 64 KB — paste the entry of one server.");

/// A server read from a paste; its header and variable values are the ones the person has just pasted
#[derive(Clone, Default, PartialEq, Debug)]
pub(crate) struct Pasted { pub name: String, pub kind: String, pub url: String, pub command: String, pub args: Vec<String>, pub headers: Vec<(String, String)>, pub env: Vec<(String, String)> }

/// One URL; a start command (`KEY=value` before it allowed); a JSON block `{"mcpServers": {...}}`, the inner object, or
/// one entry with a name; lines `claude mcp add …`, `claude mcp add-json …`, `codex mcp add …`.
pub(crate) fn parse_paste(text: &str) -> Result<Vec<Pasted>, &'static str> {
    let t = text.trim();
    if t.len() > PASTE_MAX { return Err(M_LONG.now()) }
    if t.starts_with('{') || t.starts_with('[') || t.starts_with('"') { return from_json(t) }
    let joined = t.replace("\\\r\n", " ").replace("\\\n", " ");
    let lines: Vec<&str> = joined.lines().map(str::trim).map(|l| l.strip_prefix("$ ").or_else(|| l.strip_prefix("> ")).unwrap_or(l).trim()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    if lines.is_empty() { return Err(M_NONE.now()) }
    let split: Vec<Option<Vec<String>>> = lines.iter().map(|l| words(l)).collect();
    let is_add = |w: &Option<Vec<String>>| w.as_ref().map(|w| w.len() >= 3 && matches!(w[0].rsplit('/').next(), Some("claude" | "codex")) && w[1] == "mcp" && matches!(w[2].as_str(), "add" | "add-json")).unwrap_or(false);
    let mut out = Vec::new();
    if split.iter().any(is_add) || lines.iter().any(|l| l.contains("mcp add")) {
        for (w, raw) in split.iter().zip(&lines) {
            if is_add(w) { out.push(mcp_add(w.as_deref().unwrap_or(&[]))?) } else if raw.contains("mcp add") { return Err(M_ADD.now()) }
        }
        return Ok(out)
    }
    for w in split {
        let w = w.ok_or(M_NONE)?;
        if w.len() == 1 && w[0].contains("://") { out.push(from_url(&w[0], None)?) } else { out.push(from_command(&w)?) }
    }
    Ok(out)
}

/// A line split into words as a shell would, quotes and escapes; None — a quote is left open
fn words(line: &str) -> Option<Vec<String>> {
    let (mut out, mut cur, mut any, mut q) = (Vec::new(), String::new(), false, None::<char>);
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        match q {
            Some('\'') => if c == '\'' { q = None } else { cur.push(c) },
            Some(_) => match c {
                '"' => q = None,
                '\\' => match it.peek().copied() { Some(n) if matches!(n, '"' | '\\' | '$' | '`') => { cur.push(n); it.next(); } _ => cur.push('\\') },
                _ => cur.push(c),
            },
            None => match c {
                '\'' | '"' => { q = Some(c); any = true; }
                '\\' => { if let Some(n) = it.next() { cur.push(n); } }
                c if c.is_whitespace() => { if any || !cur.is_empty() { out.push(std::mem::take(&mut cur)); any = false; } }
                _ => cur.push(c),
            },
        }
    }
    if q.is_some() { return None }
    if any || !cur.is_empty() { out.push(cur); }
    Some(out)
}

fn has_var(s: &str) -> bool { s.as_bytes().windows(2).any(|w| w[0] == b'$' && (w[1].is_ascii_alphabetic() || w[1] == b'_' || w[1] == b'{')) }
fn vars(p: &Pasted) -> Result<(), &'static str> {
    let all = std::iter::once(&p.command).chain(p.args.iter()).chain(std::iter::once(&p.url)).chain(p.headers.iter().map(|h| &h.1)).chain(p.env.iter().map(|e| &e.1));
    for s in all { if has_var(s) { return Err(M_VAR.now()) } }
    Ok(())
}
/// A name as the engines take it: what is not a latin letter, a digit, `-`, `_`, `.` becomes `-`
fn clean_name(s: &str) -> String {
    let out: String = s.trim().chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' }).collect();
    let mut out = out.trim_start_matches(|c: char| !c.is_ascii_alphanumeric()).to_string();
    out.truncate(64);
    if out.is_empty() { "server".into() } else { out }
}
fn name_from_host(host: &str) -> String {
    let labels: Vec<&str> = host.trim_end_matches('.').split('.').filter(|l| !l.is_empty()).collect();
    if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') || labels.len() < 2 { return clean_name(labels.first().copied().unwrap_or("server")) }
    let mut body = &labels[..labels.len() - 1];
    if body.len() >= 2 && matches!(*body.last().unwrap_or(&""), "co" | "com" | "org" | "net" | "gov" | "ac") { body = &body[..body.len() - 1]; }
    clean_name(body.iter().rev().find(|l| !matches!(**l, "mcp" | "www" | "api")).copied().unwrap_or(labels[0]))
}
/// A name for a start command: the package or image it runs, without its scope, version, tag and the usual "mcp"/"server"
fn name_from_command(cmd: &str, args: &[String]) -> String {
    const VALUED: [&str; 12] = ["-e", "--env", "-v", "--volume", "--name", "-p", "--publish", "--network", "-w", "--workdir", "--from", "--with"];
    const SUB: [&str; 5] = ["run", "dlx", "exec", "x", "tool"];
    let (mut skip, mut pick) = (false, None);
    for a in args {
        if skip { skip = false; continue }
        if a.starts_with('-') { skip = VALUED.contains(&a.as_str()); continue }
        if SUB.contains(&a.as_str()) { continue }
        pick = Some(a.as_str()); break
    }
    let mut s = pick.unwrap_or(cmd).to_string();
    if let Some(i) = s.rfind('@') { if i > 0 { s.truncate(i); } }
    // `@playwright/mcp`: a package called just "mcp" is named by its scope
    let parts: Vec<&str> = s.split('/').filter(|p| !p.is_empty()).collect();
    let mut last = parts.last().copied().unwrap_or("");
    if parts.len() >= 2 && matches!(last.split(':').next().unwrap_or(""), "mcp" | "server" | "mcp-server") { last = parts[parts.len() - 2]; }
    let mut s = last.trim_start_matches('@').split(':').next().unwrap_or("").to_ascii_lowercase();
    for suf in [".py", ".js", ".mjs", ".ts", "-mcp-server", "-mcp", "-server", "_mcp"] { if let Some(x) = s.strip_suffix(suf).filter(|x| !x.is_empty()) { s = x.to_string(); } }
    for pre in ["mcp-server-", "server-", "mcp-"] { if let Some(x) = s.strip_prefix(pre).filter(|x| !x.is_empty()) { s = x.to_string(); } }
    clean_name(&s)
}
fn from_url(u: &str, kind: Option<&str>) -> Result<Pasted, &'static str> {
    let u = u.trim();
    let url = reqwest::Url::parse(u).map_err(|_| M_URL)?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() || url.host_str().map(str::is_empty).unwrap_or(true) { return Err(M_URL.now()) }
    let kind = match kind.map(|k| k.to_ascii_lowercase()) { Some(k) if k == "sse" => "sse", Some(_) => "http", None => if url.path().trim_end_matches('/').ends_with("/sse") { "sse" } else { "http" } };
    let p = Pasted { name: name_from_host(url.host_str().unwrap_or("")), kind: kind.into(), url: u.to_string(), ..Default::default() };
    vars(&p)?;
    Ok(p)
}
fn assign(x: &str) -> Option<(String, String)> {
    let (k, v) = x.split_once('=')?;
    (k.chars().next().map(|c| c.is_ascii_alphabetic() || c == '_').unwrap_or(false) && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then(|| (k.to_string(), v.to_string()))
}
fn header(x: &str) -> Option<(String, String)> {
    let (k, v) = x.split_once(':')?;
    let k = k.trim();
    (!k.is_empty() && !k.contains(char::is_whitespace)).then(|| (k.to_string(), v.trim().to_string()))
}
fn from_command(w: &[String]) -> Result<Pasted, &'static str> {
    let mut i = 0;
    let mut env = Vec::new();
    while let Some(kv) = w.get(i).and_then(|x| assign(x)) { env.push(kv); i += 1; }
    let Some(cmd) = w.get(i) else { return Err(M_NONE.now()) };
    let p = Pasted { name: name_from_command(cmd, &w[i + 1..]), kind: "stdio".into(), command: cmd.clone(), args: w[i + 1..].to_vec(), env, ..Default::default() };
    vars(&p)?;
    Ok(p)
}
fn from_mcp_value(name: &str, e: &Value) -> Result<Option<Pasted>, &'static str> {
    let Some(o) = e.as_object() else { return Ok(None) };
    let s = |k: &str| o.get(k).and_then(|x| x.as_str()).map(str::trim).filter(|x| !x.is_empty());
    let text = |v: &Value| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
    let map = |k: &str| -> Vec<(String, String)> { o.get(k).and_then(|m| m.as_object()).map(|m| m.iter().map(|(k, v)| (k.clone(), text(v))).collect()).unwrap_or_default() };
    let kind = s("type").or_else(|| s("transport"));
    let mut p = if let Some(u) = s("url").or_else(|| s("serverUrl")).or_else(|| s("httpUrl")) {
        let mut p = from_url(u, kind.filter(|k| *k != "stdio"))?;
        p.headers = map("headers");
        p
    } else if let Some(c) = s("command") {
        let args = o.get("args").and_then(|a| a.as_array()).map(|a| a.iter().map(text).collect::<Vec<_>>()).unwrap_or_default();
        Pasted { name: name_from_command(c, &args), kind: "stdio".into(), command: c.to_string(), args, env: map("env"), ..Default::default() }
    } else { return Ok(None) };
    if !name.trim().is_empty() { p.name = clean_name(name); }
    vars(&p)?;
    Ok(Some(p))
}
fn from_json(t: &str) -> Result<Vec<Pasted>, &'static str> {
    let v: Value = serde_json::from_str(t).or_else(|_| serde_json::from_str(&format!("{{{t}}}"))).map_err(|_| M_JSON)?;
    let entry_like = |o: &serde_json::Map<String, Value>| ["command", "url", "serverUrl", "httpUrl"].iter().any(|k| o.contains_key(*k));
    let mut list: Vec<(String, Value)> = Vec::new();
    match &v {
        Value::Object(o) => {
            if let Some(m) = ["mcpServers", "servers", "mcp_servers"].iter().find_map(|k| o.get(*k).and_then(|x| x.as_object())) { list.extend(m.iter().map(|(k, x)| (k.clone(), x.clone()))) }
            else if entry_like(o) { list.push((o.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(), v.clone())) }
            else { list.extend(o.iter().filter(|(_, x)| x.is_object()).map(|(k, x)| (k.clone(), x.clone()))) }
        }
        Value::Array(a) => list.extend(a.iter().map(|x| (x.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(), x.clone()))),
        _ => return Err(M_JSON.now()),
    }
    let mut out = Vec::new();
    for (name, e) in &list { if let Some(p) = from_mcp_value(name, e)? { out.push(p); } }
    if out.is_empty() { return Err(M_NONE.now()) }
    Ok(out)
}
/// One `claude mcp add …`, `claude mcp add-json …` or `codex mcp add …` line, split into words
fn mcp_add(w: &[String]) -> Result<Pasted, &'static str> {
    let codex = w[0].ends_with("codex");
    let (mut pos, mut rest, mut env, mut hd) = (Vec::<String>::new(), Vec::<String>::new(), Vec::new(), Vec::new());
    let (mut transport, mut url) = (None::<String>, None::<String>);
    let mut i = 3;
    while i < w.len() {
        let x = w[i].as_str();
        if x == "--" { rest = w[i + 1..].to_vec(); break }
        let (flag, inline) = match x.strip_prefix("--").and_then(|r| r.split_once('=')) { Some((f, v)) => (format!("--{f}"), Some(v.to_string())), None => (x.to_string(), None) };
        let takes = |i: &mut usize| -> Option<String> { if inline.is_some() { inline.clone() } else { *i += 1; w.get(*i).cloned() } };
        match flag.as_str() {
            "-t" | "--transport" => transport = takes(&mut i),
            "--url" => url = takes(&mut i),
            "-e" | "--env" => {
                env.push(takes(&mut i).as_deref().and_then(assign).ok_or(M_ADD)?);
                // Claude Code's `-e` takes several values
                if !codex && inline.is_none() { while let Some(kv) = w.get(i + 1).filter(|n| !n.starts_with('-')).and_then(|n| assign(n)) { env.push(kv); i += 1; } }
            }
            "-H" | "--header" => {
                hd.push(takes(&mut i).as_deref().and_then(header).ok_or(M_ADD)?);
                if inline.is_none() { while let Some(h) = w.get(i + 1).filter(|n| !n.starts_with('-') && !n.contains("://")).and_then(|n| header(n)) { hd.push(h); i += 1; } }
            }
            "-s" | "--scope" | "--callback-port" | "--client-id" | "--client-secret" | "--bearer-token-env-var" | "--startup-timeout-sec" | "--tool-timeout-sec" => { takes(&mut i); }
            f if f.starts_with('-') && f.len() > 1 => {}
            _ => pos.push(w[i].clone()),
        }
        i += 1;
    }
    if w[2] == "add-json" {
        let (Some(name), Some(j)) = (pos.first(), pos.get(1)) else { return Err(M_ADD.now()) };
        let v: Value = serde_json::from_str(j).map_err(|_| M_JSON)?;
        return from_mcp_value(name, &v)?.ok_or(M_ADD.now())
    }
    let Some(name) = pos.first().cloned() else { return Err(M_ADD.now()) };
    let target = if let Some(u) = url { Some((u, Vec::new())) }
        else if pos.len() >= 2 { Some((pos[1].clone(), pos[2..].iter().chain(rest.iter()).cloned().collect())) }
        else if !rest.is_empty() { Some((rest[0].clone(), rest[1..].to_vec())) } else { None };
    let Some((t, args)) = target else { return Err(M_ADD.now()) };
    let mut p = if t.contains("://") { let mut p = from_url(&t, transport.as_deref().filter(|k| *k != "stdio"))?; p.headers = hd; p }
        else { Pasted { kind: "stdio".into(), command: t, args, env, ..Default::default() } };
    p.name = clean_name(&name);
    vars(&p)?;
    Ok(p)
}

/// `POST /agents/api/mcp/parse {text}` → {servers: [{name, kind, url, command, args, headers: [{name, value}], env: [{name,
/// value}], taken}]} or 400 with what to fix. The values come back: the caller has just sent them and sends them on.
pub async fn parse(State(app): State<Arc<App>>, Json(b): Json<Value>) -> Result<Json<Value>, ApiError> {
    let text = b.get("text").and_then(|t| t.as_str()).unwrap_or("");
    let found = parse_paste(text).map_err(bad)?;
    let reg = load_api(&app)?;
    let taken = |n: &str| PLATFORM.iter().any(|(p, _)| *p == n) || reg.servers.iter().any(|s| s.name == n && (!s.workspaces.on.is_empty() || s.workspaces.later));
    let rows = |r: &[(String, String)]| r.iter().map(|(n, v)| json!({ "name": n, "value": v })).collect::<Vec<_>>();
    let servers: Vec<Value> = found.iter().map(|p| json!({ "name": p.name, "kind": p.kind, "url": p.url, "command": p.command, "args": p.args, "headers": rows(&p.headers), "env": rows(&p.env), "taken": taken(&p.name) })).collect();
    Ok(Json(json!({ "servers": servers })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcpfake::{self, World};

    async fn call(api: &str, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut r = reqwest::Client::new().request(reqwest::Method::from_bytes(method.as_bytes()).unwrap(), format!("{api}{path}"));
        if let Some(b) = body { r = r.json(&b); }
        let r = r.send().await.unwrap();
        let st = r.status().as_u16();
        (st, r.json().await.unwrap_or(Value::Null))
    }
    fn projects(w: &World, list: &[(&str, &str)]) { w.app.hub.set_projects(list.iter().map(|(n, s)| json!({ "name": n, "status": s })).collect()); }
    fn held(w: &World, ws: &str) -> Vec<Value> { w.core.saved(ws).and_then(|v| v["servers"].as_array().cloned()).unwrap_or_default() }
    fn entry(w: &World, ws: &str, name: &str) -> Value { held(w, ws).into_iter().find(|s| s["name"] == name).unwrap_or(Value::Null) }
    fn names_in(w: &World, ws: &str) -> Vec<String> { let mut v: Vec<String> = held(w, ws).iter().filter_map(|s| s["name"].as_str().map(str::to_string)).collect(); v.sort(); v }
    fn kv(w: &World) -> String { w.app.store.get_kv(KV).unwrap().map(|v| v.to_string()).unwrap_or_default() }
    fn err(v: &Value) -> String { v["error"].as_str().unwrap_or("").to_string() }
    fn server(w: &World, id: &str) -> Server { load(&w.app).unwrap().servers.into_iter().find(|s| s.id == id).unwrap_or_else(|| panic!("no server {id}")) }
    fn switch(w: &World, on: bool) { let mut s = crate::api::settings_value(&w.app); s[mcpconn::SETTING] = json!(on); w.app.store.put_kv("settings", &s).unwrap(); }
    /// every server on `ws` has an outcome there, and none is pending
    fn settled(w: &World, ws: &str) -> bool { let m = w.app.mcp_id.reg.apply.lock().unwrap(); let mine: Vec<_> = m.iter().filter(|((_, x), _)| x == ws).collect(); !mine.is_empty() && mine.iter().all(|(_, o)| o.state != "pending") }
    async fn until(what: &str, f: impl Fn() -> bool) { for _ in 0..250 { if f() { return } tokio::time::sleep(Duration::from_millis(20)).await; } panic!("{what}"); }
    async fn conn_state(w: &World, url: &str) -> String { mcpconn::status(&w.app, &mcpid::normalize(url, Guard::of(&w.app)).unwrap()).await.unwrap()["state"].as_str().unwrap_or("").to_string() }

    /// The three kinds made through the API reach every running workspace they are on, a stopped one waits. The values of
    /// headers and variables reach the core's store and the workspaces' lists — and nothing else: no answer, not the kv, no
    /// error, through a kept row, a replaced one, a deleted one, refused changes and the removal of the server.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn three_kinds_and_values_only_in_the_core() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running"), ("lumen-web", "running"), ("dusk", "stopped")]);
        let mut seen = String::new();
        let (st, ctx) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "context7", "title": "Context7", "kind": "http", "url": "https://mcp.context7.example/mcp", "headers": [{ "name": "Authorization", "value": "Bearer ctx-SECRET-1" }], "sign": "engine", "catalog": "context7" }))).await;
        seen += &ctx.to_string();
        assert_eq!(st, 201, "{ctx}");
        assert_eq!((ctx["id"].as_str(), ctx["sign"].as_str(), ctx["catalog"].as_str()), (Some("context7"), Some("engine"), Some("context7")));
        assert_eq!((ctx["headers"].clone(), ctx["workspaces"].clone()), (json!([{ "name": "Authorization", "saved": true }]), json!({ "later": true, "on": ["dusk", "lumen-web", "orbit-api"] })));
        let a = &ctx["state"]["apply"];
        assert_eq!((a["orbit-api"]["state"].as_str(), a["lumen-web"]["state"].as_str(), a["dusk"].clone()), (Some("ok"), Some("ok"), json!({ "state": "stopped" })));
        assert!(ctx["state"]["connection"].is_null() && ctx["state"]["health"].is_null() && ctx["sign_note"].is_null());
        for ws in ["orbit-api", "lumen-web"] {
            let e = entry(&w, ws, "context7");
            assert_eq!((e["transport"].as_str(), e["url"].as_str(), e["headers"].clone()), (Some("http"), Some("https://mcp.context7.example/mcp"), json!({ "Authorization": "Bearer ctx-SECRET-1" })), "{ws}");
            assert!(e.get("brand").is_none() && e.get("off").is_none());
        }
        assert!(w.core.saved("dusk").is_none() && w.core.posts("dusk") == 0, "a stopped workspace is not asked");
        let (st, sse) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "events", "kind": "sse", "url": "https://events.example/sse", "sign": "none", "engines_off": ["dsh", "codex"], "workspaces": { "on": ["orbit-api"] } }))).await;
        assert_eq!((st, sse["sign"].as_str(), sse["workspaces"].clone()), (201, Some("none"), json!({ "later": false, "on": ["orbit-api"] })), "{sse}");
        let e = entry(&w, "orbit-api", "events");
        assert_eq!((e["transport"].as_str(), e["off"].clone()), (Some("sse"), json!(["codex", "dsh"])));
        assert!(!names_in(&w, "lumen-web").contains(&"events".to_string()));
        let (st, echo) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "echo", "kind": "stdio", "command": "npx", "args": ["-y", "@x/mcp"], "env": [{ "name": "API_KEY", "value": "env-SECRET-2" }], "sign": "engine", "workspaces": { "later": false, "on": ["orbit-api", "lumen-web"] } }))).await;
        seen += &echo.to_string();
        assert_eq!((st, echo["sign"].as_str(), echo["env"].clone()), (201, Some("none"), json!([{ "name": "API_KEY", "saved": true }])), "a local server needs no sign-in: {echo}");
        assert_eq!(entry(&w, "lumen-web", "echo")["env"], json!({ "API_KEY": "env-SECRET-2" }));
        assert_eq!(entry(&w, "lumen-web", "echo")["args"], json!(["-y", "@x/mcp"]));
        // a row kept by its name, a new one beside it; then the new one only, its value replaced
        let (st, v) = call(&api, "PUT", "/mcp/servers/context7", Some(json!({ "headers": [{ "name": "Authorization" }, { "name": "X-Team", "value": "team-SECRET-3" }] }))).await;
        seen += &v.to_string();
        assert_eq!(st, 200, "{v}");
        assert_eq!(entry(&w, "orbit-api", "context7")["headers"], json!({ "Authorization": "Bearer ctx-SECRET-1", "X-Team": "team-SECRET-3" }));
        let (st, v) = call(&api, "PUT", "/mcp/servers/context7", Some(json!({ "headers": [{ "name": "X-Team", "value": "team-SECRET-4" }] }))).await;
        seen += &v.to_string();
        assert_eq!((st, v["headers"].clone()), (200, json!([{ "name": "X-Team", "saved": true }])));
        assert_eq!(entry(&w, "lumen-web", "context7")["headers"], json!({ "X-Team": "team-SECRET-4" }));
        assert!(!w.core.all_secrets().contains("ctx-SECRET-1") && !w.core.all_secrets().contains("team-SECRET-3"), "a row left out is deleted, a replaced value is gone");
        // refusals name the row, never its value
        for body in [json!({ "headers": [{ "name": "Bad Name", "value": "bad-SECRET-5" }] }), json!({ "headers": [{ "name": "X-Team", "value": "two\nlines-SECRET-6" }] }),
                     json!({ "headers": [{ "name": "X-Team", "value": 12345 }] }), json!({ "headers": [{ "name": "Fresh" }] }), json!({ "env": "API_KEY=env-SECRET-7" })] {
            let (st, v) = call(&api, "PUT", "/mcp/servers/context7", Some(body.clone())).await;
            seen += &v.to_string();
            assert_eq!(st, 400, "{body}: {v}");
        }
        let (_, v) = call(&api, "PUT", "/mcp/servers/context7", Some(json!({ "headers": [{ "name": "Fresh" }] }))).await;
        assert_eq!(err(&v), "The header “Fresh” has no value — enter it.");
        assert!(!seen.contains("12345"));
        // the list as the app reads it
        let (st, list) = call(&api, "GET", "/mcp/servers", None).await;
        seen += &list.to_string();
        if std::env::var("MCPREG_PRINT").is_ok() { println!("{}", serde_json::to_string(&list).unwrap()); }
        assert_eq!((st, list["servers"].as_array().map(|a| a.len()), list["brand"].clone()), (200, Some(3), json!({ "name": "AgentVerse OS", "on": true })));
        assert_eq!(list["workspaces"], json!([{ "name": "dusk", "running": false }, { "name": "lumen-web", "running": true }, { "name": "orbit-api", "running": true }]));
        // the stdio server goes: its values leave the core, its entry the workspaces
        assert!(w.core.secret("mcp:srv_echo", "values").is_some());
        let (st, _) = call(&api, "DELETE", "/mcp/servers/echo", None).await;
        assert_eq!(st, 204);
        assert!(w.core.secret("mcp:srv_echo", "values").is_none());
        assert_eq!((names_in(&w, "orbit-api"), names_in(&w, "lumen-web")), (vec!["context7".to_string(), "events".into()], vec!["context7".to_string()]));
        let (st, v) = call(&api, "DELETE", "/mcp/servers/echo", None).await;
        assert_eq!(st, 404, "{v}");
        // nothing of a value anywhere but the core's store and the workspaces' own lists
        assert!(!seen.contains("SECRET"), "{seen}");
        assert!(!kv(&w).contains("SECRET") && w.core.all_secrets().contains("team-SECRET-4"));
        let printed = format!("{:?}", Values { headers: [("A".to_string(), "v-SECRET".to_string())].into(), env: Default::default() });
        assert!(!printed.contains("SECRET") && printed.contains("\"A\""), "{printed}");
    }

    /// One name once per workspace: two servers of one name live side by side while their workspaces do not meet; a change
    /// that would give a workspace both is refused with the workspace and the other server named; both for every new
    /// workspace — refused too. The platform's name is not for the list. The parser tells a taken name.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn one_name_once_per_workspace() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running"), ("lumen-web", "running"), ("dusk", "running")]);
        let jira = |title: &str, url: &str, on: &[&str]| json!({ "name": "jira", "title": title, "kind": "http", "url": url, "sign": "engine", "workspaces": { "on": on } });
        let (st, a) = call(&api, "POST", "/mcp/servers", Some(jira("Jira A", "https://jira-a.example/mcp", &["orbit-api"]))).await;
        assert_eq!((st, a["id"].as_str()), (201, Some("jira")));
        let (st, b) = call(&api, "POST", "/mcp/servers", Some(jira("Jira B", "https://jira-b.example/mcp", &["lumen-web"]))).await;
        assert_eq!((st, b["id"].as_str()), (201, Some("jira-2")), "{b}");
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(jira("Jira C", "https://jira-c.example/mcp", &["dusk", "lumen-web"]))).await;
        assert!(st == 409 && err(&v).contains("The workspace lumen-web") && err(&v).contains("“jira”") && err(&v).contains("Jira B"), "{st} {v}");
        let (st, v) = call(&api, "PUT", "/mcp/servers/jira-2", Some(json!({ "workspaces": { "on": ["lumen-web", "orbit-api"] } }))).await;
        assert!(st == 409 && err(&v).contains("orbit-api") && err(&v).contains("Jira A"), "{st} {v}");
        assert_eq!(server(&w, "jira-2").workspaces.on, vec!["lumen-web"], "a refused change changes nothing");
        let (st, v) = call(&api, "PUT", "/mcp/servers/jira-2", Some(json!({ "name": "jira-b", "workspaces": { "on": ["lumen-web", "orbit-api"] } }))).await;
        assert_eq!((st, v["name"].as_str(), v["id"].as_str()), (200, Some("jira-b"), Some("jira-2")), "the id stays: {v}");
        assert_eq!(names_in(&w, "orbit-api"), vec!["jira", "jira-b"]);
        let (st, _) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "ctx", "kind": "stdio", "command": "ctx-mcp", "workspaces": { "later": true } }))).await;
        assert_eq!(st, 201);
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "ctx", "kind": "stdio", "command": "other-ctx", "workspaces": { "later": true } }))).await;
        assert!(st == 409 && err(&v).contains("new workspaces"), "{st} {v}");
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "browser", "kind": "stdio", "command": "x" }))).await;
        assert!(st == 400 && err(&v).contains("Agent browser"), "{v}");
        for bad_one in [json!({ "name": "-x", "kind": "stdio", "command": "x" }), json!({ "name": "x", "kind": "ws", "url": "https://x.example/" }), json!({ "name": "x", "kind": "http", "url": "https://u:p@x.example/" }),
                        json!({ "name": "x", "kind": "stdio" }), json!({ "name": "x", "kind": "stdio", "command": "x", "engines_off": ["antigravity"] }), json!({ "name": "x", "kind": "stdio", "command": "x", "sign": "brand" })] {
            let (st, v) = call(&api, "POST", "/mcp/servers", Some(bad_one.clone())).await;
            assert_eq!(st, 400, "{bad_one}: {v}");
        }
        // the parser: a name on in some workspace is taken, the platform's too
        let (st, v) = call(&api, "POST", "/mcp/parse", Some(json!({ "text": "https://mcp.jira.example/mcp" }))).await;
        assert_eq!((st, v["servers"][0]["name"].as_str(), v["servers"][0]["taken"].as_bool()), (200, Some("jira"), Some(true)), "{v}");
        let (_, v) = call(&api, "POST", "/mcp/parse", Some(json!({ "text": "npx -y @x/server-free\nnpx -y @playwright/mcp@latest" }))).await;
        assert_eq!(v["servers"].as_array().unwrap().iter().map(|s| (s["name"].as_str().unwrap().to_string(), s["taken"].as_bool().unwrap())).collect::<Vec<_>>(), vec![("free".to_string(), false), ("playwright".to_string(), false)]);
        let (_, v) = call(&api, "POST", "/mcp/parse", Some(json!({ "text": r#"{"mcpServers": {"browser": {"command": "npx"}}}"# }))).await;
        assert_eq!(v["servers"][0]["taken"], json!(true));
        let (st, v) = call(&api, "POST", "/mcp/parse", Some(json!({ "text": "{ nope" }))).await;
        assert_eq!((st, err(&v).as_str()), (400, M_JSON.now()));
    }

    /// A new http server is signed in to as the installation by default where the server lets the installation register;
    /// where it cannot, as each engine, with the reason; asked for explicitly, it is that or an error and nothing is saved.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_installation_signs_in_by_default() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running")]);
        let url = w.mcp_url();
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "atlassian", "title": "Jira and Confluence", "kind": "http", "url": url, "catalog": "atlassian" }))).await;
        assert_eq!((st, v["sign"].as_str(), v["sign_note"].clone(), v["state"]["connection"].as_str()), (201, Some("brand"), Value::Null, Some("needs_login")), "{v}");
        assert_eq!(w.up.registrations(), vec!["AgentVerse OS"]);
        assert_eq!((entry(&w, "orbit-api", "atlassian")["brand"].as_bool(), w.core.saved("orbit-api").unwrap()["bridge"].as_bool()), (Some(true), Some(true)));
        assert_eq!(mcpconn::grants(&w.app), vec![Grant { workspace: "orbit-api".into(), server: "atlassian".into(), url: url.clone() }]);
        // a server where the installation cannot register: each engine signs in itself, and the owner is told why
        let lost = "http://127.0.0.1:1/mcp";
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "lost", "kind": "http", "url": lost }))).await;
        let note = v["sign_note"].as_str().unwrap_or("").to_string();
        assert!(st == 201 && v["sign"] == "engine" && note.contains("is unavailable") && note.contains("each engine signs in"), "{st} {v}");
        assert!(entry(&w, "orbit-api", "lost").get("brand").is_none() && v["state"]["connection"].is_null());
        // a server that lets anyone in has no sign-in at all, and there is nothing to tell the owner; asked for the
        // installation there — refused in the server's own words
        let open = w.open_url();
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "docs", "kind": "http", "url": open }))).await;
        assert_eq!((st, v["sign"].as_str(), v["sign_note"].clone(), v["state"]["connection"].clone()), (201, Some("none"), Value::Null, Value::Null), "{v}");
        assert!(entry(&w, "orbit-api", "docs").get("brand").is_none());
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "docs2", "kind": "http", "url": open, "sign": "brand" }))).await;
        assert!(st == 502 && err(&v).contains(mcpid::OPEN.now()), "{st} {v}");
        // a server that came with a key: the key is its sign-in, and the server is asked nothing
        let before = w.up.registrations().len();
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "keyed", "kind": "http", "url": w.mcp_url(), "headers": [{ "name": "Authorization", "value": "Bearer k-1" }], "workspaces": { "later": false, "on": [] } }))).await;
        assert_eq!((st, v["sign"].as_str(), v["sign_note"].clone()), (201, Some("none"), Value::Null), "{v}");
        assert_eq!(w.up.registrations().len(), before, "no registration was asked for");
        for id in ["docs", "keyed"] { assert_eq!(call(&api, "DELETE", &format!("/mcp/servers/{id}"), None).await.0, 204); }
        // asked for explicitly: an error, nothing saved
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "lost2", "kind": "http", "url": lost, "sign": "brand" }))).await;
        assert!(st == 502 && err(&v).contains("is unavailable"), "{st} {v}");
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "q", "kind": "http", "url": format!("{url}?key=1"), "sign": "brand" }))).await;
        assert!(st == 400 && err(&v).contains("with parameters"), "{st} {v}");
        assert_eq!(load(&w.app).unwrap().servers.len(), 2);
        // the switch off: each engine signs in, the owner is told; asked for the installation — refused
        switch(&w, false);
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "jira", "kind": "http", "url": url }))).await;
        assert!(st == 201 && v["sign"] == "engine" && v["sign_note"].as_str().unwrap_or("").contains("is off in the settings"), "{st} {v}");
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "jira2", "kind": "http", "url": url, "sign": "brand" }))).await;
        assert_eq!((st, err(&v).as_str()), (400, SWITCH_OFF.now()));
        switch(&w, true);
        // asked later: the kept registration serves, the grant follows, the note goes
        let (st, v) = call(&api, "PUT", "/mcp/servers/jira", Some(json!({ "sign": "brand" }))).await;
        assert_eq!((st, v["sign"].as_str(), v["sign_note"].clone()), (200, Some("brand"), Value::Null), "{v}");
        assert_eq!(mcpconn::grants(&w.app).iter().map(|g| g.server.as_str()).collect::<Vec<_>>(), vec!["atlassian", "jira"]);
        assert_eq!(w.up.registrations().len(), 1, "one registration for one URL");
        // and back to each engine: the grant goes
        let (_, v) = call(&api, "PUT", "/mcp/servers/jira", Some(json!({ "sign": "engine" }))).await;
        assert_eq!((v["sign"].as_str(), entry(&w, "orbit-api", "jira").get("brand").is_none()), (Some("engine"), true));
        assert_eq!(mcpconn::grants(&w.app).len(), 1);
        // signed in: the list says so
        w.sign_in().await;
        let (_, list) = call(&api, "GET", "/mcp/servers", None).await;
        assert_eq!(list["servers"][0]["state"]["connection"], json!("signed_in"));
    }

    /// What a workspace must hold: the servers on it with the engines they are off for, the platform's entry as it is, the
    /// grants of its servers signed in to as the installation; the list goes only when it differs (or the switch did).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_workspace_gets_the_list_only_when_it_differs() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running")]);
        let browser = json!({ "name": "browser", "transport": "stdio", "command": "npx", "args": ["-y", "@playwright/mcp@latest", "--cdp-endpoint", "http://127.0.0.1:9222", "--caps", "vision"], "url": "", "env": {}, "headers": {} });
        w.core.seed("orbit-api", json!([browser]));
        let url = w.mcp_url();
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "atlassian", "kind": "http", "url": url, "engines_off": ["codex"] }))).await;
        assert_eq!((st, v["sign"].as_str()), (201, Some("brand")), "{v}");
        let (st, _) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "echo", "kind": "stdio", "command": "npx", "args": ["-y", "@x/mcp"] }))).await;
        assert_eq!(st, 201);
        let list = held(&w, "orbit-api");
        assert_eq!(list.iter().find(|s| s["name"] == "browser"), Some(&browser), "the platform's entry is kept as it is");
        let atl = entry(&w, "orbit-api", "atlassian");
        assert_eq!((atl["brand"].as_bool(), atl["off"].clone(), atl["url"].as_str()), (Some(true), json!(["codex"]), Some(url.as_str())));
        assert_eq!(names_in(&w, "orbit-api"), vec!["atlassian", "browser", "echo"]);
        assert_eq!(mcpconn::grants(&w.app), vec![Grant { workspace: "orbit-api".into(), server: "atlassian".into(), url: url.clone() }]);
        // nothing differs: nothing is posted
        let n = w.core.posts("orbit-api");
        assert_eq!(reconcile(&w.app, "orbit-api").await, Ok(false));
        assert_eq!(w.core.posts("orbit-api"), n);
        // the workspace's list was changed past the service: put right
        w.core.seed("orbit-api", json!([browser, atl]));
        assert_eq!(reconcile(&w.app, "orbit-api").await, Ok(true));
        assert_eq!((w.core.posts("orbit-api"), names_in(&w, "orbit-api")), (n + 1, vec!["atlassian".to_string(), "browser".into(), "echo".into()]));
        // the switch changed: the same list goes with it
        switch(&w, false);
        assert_eq!(reconcile(&w.app, "orbit-api").await, Ok(true));
        assert_eq!(w.core.saved("orbit-api").unwrap()["bridge"], json!(false));
        switch(&w, true);
        assert_eq!(reconcile(&w.app, "orbit-api").await, Ok(true));
        // the app sees the platform's entry and where it is
        let (_, v) = call(&api, "GET", "/mcp/servers", None).await;
        assert_eq!(v["platform"], json!([{ "id": "browser", "name": "browser", "title": "Agent browser", "command": "npx -y @playwright/mcp@latest --cdp-endpoint http://127.0.0.1:9222 --caps vision", "workspaces": ["orbit-api"] }]));
        // off the workspace: out of its list, and its grant with it
        let (st, _) = call(&api, "PUT", "/mcp/servers/atlassian", Some(json!({ "workspaces": { "on": [] } }))).await;
        assert_eq!(st, 200);
        assert_eq!((names_in(&w, "orbit-api"), mcpconn::grants(&w.app)), (vec!["browser".to_string(), "echo".into()], vec![]));
    }

    /// The first time a workspace is met its own servers come into the list: equal ones of two workspaces become one server,
    /// different ones of one name stay apart; nothing a workspace holds is lost or renamed, and nothing is posted for it.
    /// Once: a server taken off a workspace does not come back from it. The old route's save is taken in the same way and
    /// takes servers off the workspace too.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn workspaces_own_servers_are_taken_in() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running"), ("lumen-web", "running")]);
        let url = w.mcp_url();
        let ctx = json!({ "name": "context7", "transport": "http", "command": "", "args": [], "url": "https://mcp.context7.example/mcp", "env": {}, "headers": { "Authorization": "Bearer tok-SECRET-7" } });
        let echo = |pkg: &str| json!({ "name": "echo", "transport": "stdio", "command": "npx", "args": ["-y", pkg], "url": "", "env": { "K": "v" }, "headers": {} });
        let atl = json!({ "name": "atlassian", "transport": "http", "command": "", "args": [], "url": url, "env": {}, "headers": {}, "brand": true, "off": ["codex"] });
        let browser = json!({ "name": "browser", "transport": "stdio", "command": "npx", "args": ["-y", "@playwright/mcp@latest"], "url": "", "env": {}, "headers": {} });
        w.core.seed("orbit-api", json!([ctx, echo("@x/mcp"), atl, browser]));
        w.core.seed("lumen-web", json!([ctx, echo("@x/other")]));
        let before = (held(&w, "orbit-api"), held(&w, "lumen-web"));
        watch(&w.app);
        until("both workspaces were laid out", || settled(&w, "orbit-api") && settled(&w, "lumen-web")).await;
        let reg = load(&w.app).unwrap();
        assert_eq!(sorted(&reg.imported), vec!["lumen-web", "orbit-api"]);
        let c = server(&w, "context7");
        assert_eq!((c.workspaces.clone(), c.sign.as_str(), c.headers.clone()), (Where { later: false, on: vec!["lumen-web".into(), "orbit-api".into()] }, "engine", vec!["Authorization".to_string()]));
        let echoes: Vec<&Server> = reg.servers.iter().filter(|s| s.name == "echo").collect();
        assert_eq!(echoes.len(), 2, "different servers of one name stay apart");
        for (ws, pkg) in [("orbit-api", "@x/mcp"), ("lumen-web", "@x/other")] {
            let e = echoes.iter().find(|s| s.workspaces.on == vec![ws.to_string()]).unwrap_or_else(|| panic!("{ws}"));
            assert_eq!((e.args.clone(), e.sign.as_str(), e.env.clone()), (vec!["-y".to_string(), pkg.into()], "none", vec!["K".to_string()]));
        }
        let a = server(&w, "atlassian");
        assert_eq!((a.sign.as_str(), a.engines_off.clone(), a.workspaces.on.clone()), ("brand", vec!["codex".to_string()], vec!["orbit-api".to_string()]));
        assert!(!reg.servers.iter().any(|s| s.name == "browser"), "the platform's entry is not the list's");
        assert_eq!((held(&w, "orbit-api"), held(&w, "lumen-web")), before, "nothing a workspace holds is lost or renamed");
        assert_eq!((w.core.posts("orbit-api"), w.core.posts("lumen-web")), (0, 0), "and nothing is posted for it");
        assert!(!kv(&w).contains("SECRET") && w.core.all_secrets().contains("tok-SECRET-7"));
        assert_eq!(mcpconn::grants(&w.app), vec![Grant { workspace: "orbit-api".into(), server: "atlassian".into(), url: url.clone() }]);
        // once: taken off a workspace, a server does not come back from the list the workspace still held
        let (st, _) = call(&api, "PUT", "/mcp/servers/context7", Some(json!({ "workspaces": { "on": ["orbit-api"] } }))).await;
        assert_eq!(st, 200);
        assert_eq!(names_in(&w, "lumen-web"), vec!["echo"]);
        w.core.seed("lumen-web", json!([ctx, echo("@x/other")]));
        assert_eq!(reconcile(&w.app, "lumen-web").await, Ok(true), "the workspace still had it: it is taken out, not taken in");
        assert_eq!((names_in(&w, "lumen-web"), server(&w, "context7").workspaces.on), (vec!["echo".to_string()], vec!["orbit-api".to_string()]));
        // the old route: what it saves is the workspace's whole list
        let notes = json!({ "name": "notes", "transport": "stdio", "command": "notes-mcp" });
        let r = reqwest::Client::new().put(format!("{api}/mcp/workspaces/orbit-api")).json(&json!({ "servers": [ctx, notes] })).send().await.unwrap();
        assert_eq!(r.status().as_u16(), 200);
        let reg = load(&w.app).unwrap();
        let on = |id: &str| reg.servers.iter().find(|s| s.id == id).map(|s| s.workspaces.on.clone()).unwrap_or_default();
        assert_eq!((on("context7"), on("notes"), on("atlassian")), (vec!["orbit-api".to_string()], vec!["orbit-api".to_string()], vec![]));
        assert!(echoes_on(&reg, "orbit-api").is_empty(), "the echo it no longer holds is off it");
        assert!(mcpconn::grants(&w.app).is_empty());
        assert_eq!(reconcile(&w.app, "orbit-api").await, Ok(false), "the list and the workspace agree");
    }
    fn echoes_on(reg: &Reg, ws: &str) -> Vec<String> { reg.servers.iter().filter(|s| s.name == "echo" && s.on(ws)).map(|s| s.id.clone()).collect() }

    // ---------- further checks ----------

    /// the hub's snapshot with what identifies each workspace (api.rs `collect`, `ws_gen`)
    fn projects_g(w: &World, list: &[(&str, &str, &str)]) { w.app.hub.set_projects(list.iter().map(|(n, s, g)| json!({ "name": n, "status": s, "ws_gen": g })).collect()); }
    fn stdio_body(name: &str, on: Value) -> Value { json!({ "name": name, "kind": "stdio", "command": format!("{name}-mcp"), "workspaces": on }) }
    fn due_now(w: &World, ws: &str) { if let Some(d) = w.app.mcp_id.reg.retry.lock().unwrap().get_mut(ws) { d.0 = Instant::now(); } }

    /// Fix 1: a workspace met for the first time keeps its own entry of a name the list put on it without having seen its
    /// list — its URL and its value stay, and it becomes a server of its own; the list's server leaves it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_workspace_met_first_keeps_its_own_entry() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running"), ("dusk", "stopped")]);
        w.core.seed("dusk", json!([{ "name": "context7", "transport": "http", "url": "https://own.example/mcp", "headers": { "Authorization": "Bearer own-SECRET" } }]));
        assert_eq!(call(&api, "POST", "/mcp/servers", Some(json!({ "name": "context7", "kind": "http", "url": "https://mcp.context7.example/mcp", "sign": "none" }))).await.0, 201);
        assert!(server(&w, "context7").on("dusk"), "on every known workspace by default");
        projects(&w, &[("orbit-api", "running"), ("dusk", "running")]);
        watch(&w.app);
        until("dusk laid out", || settled(&w, "dusk")).await;
        let e = entry(&w, "dusk", "context7");
        assert_eq!((e["url"].as_str(), e["headers"].clone()), (Some("https://own.example/mcp"), json!({ "Authorization": "Bearer own-SECRET" })));
        assert_eq!(server(&w, "context7").workspaces.on, vec!["orbit-api"]);
        let reg = load(&w.app).unwrap();
        let own = reg.servers.iter().find(|s| s.name == "context7" && s.on("dusk")).expect("dusk's own server");
        assert_eq!((own.url.as_str(), own.headers.clone()), ("https://own.example/mcp", vec!["Authorization".to_string()]));
        assert!(!kv(&w).contains("SECRET") && w.core.all_secrets().contains("own-SECRET"));
        assert_eq!(w.core.posts("dusk"), 0, "it already holds what the list says now");
    }

    /// Fix 2: a change is laid over the server as it stands when it is made: a workspace joined meanwhile stays. And
    /// `workspaces` as a change: `later` alone, `remove`, `add`, `on` then `add`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_change_keeps_what_happened_to_the_server_meanwhile() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running"), ("dusk", "stopped")]);
        assert_eq!(call(&api, "POST", "/mcp/servers", Some(stdio_body("notes", json!({ "on": ["orbit-api"] })))).await.0, 201);
        w.core.seed("dusk", json!([{ "name": "notes", "transport": "stdio", "command": "notes-mcp" }]));
        projects(&w, &[("orbit-api", "running"), ("dusk", "running")]);
        watch(&w.app);
        until("dusk joined notes", || server(&w, "notes").on("dusk")).await;
        // the server read by a change, then a workspace joined, then the change written
        let held = w.app.mcp_id.reg.edit.lock().await;
        let put = { let api = api.clone(); tokio::spawn(async move { call(&api, "PUT", "/mcp/servers/notes", Some(json!({ "title": "Notes" }))).await }) };
        tokio::time::sleep(Duration::from_millis(300)).await;
        { let mut reg = load(&w.app).unwrap(); let on = &mut reg.servers.iter_mut().find(|s| s.id == "notes").unwrap().workspaces.on; on.push("nova".into()); on.sort(); save(&w.app, &reg).unwrap(); }
        drop(held);
        let (st, v) = put.await.unwrap();
        assert_eq!((st, v["title"].as_str()), (200, Some("Notes")));
        assert_eq!(server(&w, "notes").workspaces.on, vec!["dusk", "nova", "orbit-api"], "the join made meanwhile stays");
        let (apir, wr) = (&api, &w);
        let set = |v: Value| async move { let (st, v) = call(apir, "PUT", "/mcp/servers/notes", Some(json!({ "workspaces": v }))).await; assert_eq!(st, 200, "{v}"); server(wr, "notes").workspaces };
        assert_eq!(set(json!({ "later": true })).await, Where { later: true, on: vec!["dusk".into(), "nova".into(), "orbit-api".into()] });
        assert_eq!(set(json!({ "remove": ["orbit-api", "nova"] })).await, Where { later: true, on: vec!["dusk".into()] });
        assert!(names_in(&w, "dusk").contains(&"notes".to_string()) && !names_in(&w, "orbit-api").contains(&"notes".to_string()), "only orbit-api lost it");
        assert_eq!(set(json!({ "add": ["orbit-api"], "later": false })).await, Where { later: false, on: vec!["dusk".into(), "orbit-api".into()] });
        assert_eq!(set(json!({ "on": [], "add": ["dusk"] })).await.on, vec!["dusk"]);
        let (st, _) = call(&api, "PUT", "/mcp/servers/notes", Some(json!({ "workspaces": { "add": ["-bad"] } }))).await;
        assert_eq!(st, 400);
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(stdio_body("more", json!({ "add": ["orbit-api"] })))).await;
        assert_eq!((st, v["workspaces"].clone()), (201, json!({ "later": false, "on": ["orbit-api"] })), "POST takes the same shape");
    }

    /// Fix 3: removing a server does not end the installation's sign-in while a grant of any workspace still names the URL
    /// (a workspace whose own list was not taken in yet keeps its own grants).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn removing_keeps_a_sign_in_a_grant_still_uses() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running"), ("dusk", "stopped")]);
        let url = w.mcp_url();
        mcpconn::save_grants(&w.app, &[Grant { workspace: "dusk".into(), server: "jira".into(), url: url.clone() }]).unwrap();
        let (_, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "atlassian", "kind": "http", "url": url, "workspaces": { "on": ["orbit-api"] } }))).await;
        assert_eq!(v["sign"], json!("brand"), "{v}");
        w.sign_in().await;
        assert_eq!(call(&api, "DELETE", "/mcp/servers/atlassian", None).await.0, 204);
        assert_eq!(conn_state(&w, &url).await, "signed_in");
        assert!(w.up.revoked().is_empty());
        assert_eq!(mcpconn::grants(&w.app), vec![Grant { workspace: "dusk".into(), server: "jira".into(), url: url.clone() }]);
    }

    /// Fix 5: the list goes with `keep` of the platform's entries — an agent's browser turned off or on between the
    /// service's read and its save is neither put back nor taken away — and the platform's entry is no difference.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_platforms_entry_toggled_meanwhile_stays_as_toggled() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running")]);
        let browser = json!({ "name": "browser", "transport": "stdio", "command": "npx", "args": ["-y", "@playwright/mcp@latest"], "url": "", "env": {}, "headers": {} });
        w.core.seed("orbit-api", json!([browser]));
        call(&api, "POST", "/mcp/servers", Some(stdio_body("echo", json!({ "on": ["orbit-api"] })))).await;
        assert_eq!(w.core.last_body("orbit-api").unwrap()["keep"], json!(["browser"]));
        assert_eq!(names_in(&w, "orbit-api"), vec!["browser", "echo"]);
        w.core.toggle_before_next_save("orbit-api", None);
        call(&api, "POST", "/mcp/servers", Some(stdio_body("notes", json!({ "on": ["orbit-api"] })))).await;
        assert_eq!(names_in(&w, "orbit-api"), vec!["echo", "notes"], "turned off meanwhile: not put back");
        w.core.toggle_before_next_save("orbit-api", Some(browser.clone()));
        call(&api, "POST", "/mcp/servers", Some(stdio_body("more", json!({ "on": ["orbit-api"] })))).await;
        assert_eq!(names_in(&w, "orbit-api"), vec!["browser", "echo", "more", "notes"], "turned on meanwhile: not taken away");
        // only the platform's entry differs: nothing is posted
        let n = w.core.posts("orbit-api");
        let ours: Vec<Value> = held(&w, "orbit-api").into_iter().filter(|e| e["name"] != "browser").collect();
        w.core.seed("orbit-api", json!(ours));
        assert_eq!(reconcile(&w.app, "orbit-api").await, Ok(false));
        assert_eq!(w.core.posts("orbit-api"), n);
    }

    /// Fix 6: the old route — the list takes the save first and whole, then the workspace is brought to the list; a save the
    /// list cannot take, or a workspace that cannot take the list, fails the request with nothing posted or changed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_old_route_saves_the_list_first() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running")]);
        call(&api, "POST", "/mcp/servers", Some(json!({ "name": "context7", "kind": "http", "url": "https://mcp.context7.example/mcp", "sign": "none" }))).await;
        let (n, before) = (w.core.posts("orbit-api"), kv(&w));
        let put = |servers: Value| { let api = api.clone(); async move { let r = reqwest::Client::new().put(format!("{api}/mcp/workspaces/orbit-api")).json(&json!({ "servers": servers })).send().await.unwrap(); (r.status().as_u16(), r.json::<Value>().await.unwrap_or(Value::Null)) } };
        let big = json!({ "name": "big", "transport": "http", "url": "https://big.example/mcp", "headers": { "X-Key": "v".repeat(17 * 1024) } });
        for (servers, words) in [(json!([big]), "16 KB"), (json!([{ "name": "a", "transport": "stdio", "command": "x" }, { "name": "a", "transport": "stdio", "command": "y" }]), "is there twice"), (json!([{ "name": "u", "transport": "http", "url": "ftp://x.example/" }]), "http://")] {
            let (st, v) = put(servers).await;
            assert!(st == 400 && err(&v).contains(words), "{st} {}", err(&v).chars().take(200).collect::<String>());
            assert_eq!((w.core.posts("orbit-api"), kv(&w)), (n, before.clone()), "nothing posted, the list unchanged");
        }
        w.core.set_level("orbit-api", 1);
        let (st, v) = put(json!([{ "name": "notes", "transport": "stdio", "command": "notes-mcp" }])).await;
        assert!(st == 502 && err(&v) == OLD_ADAPTER, "{st} {v}");
        assert_eq!((w.core.posts("orbit-api"), kv(&w)), (n, before.clone()));
        w.core.set_level("orbit-api", 2);
        let ctx = held(&w, "orbit-api").into_iter().find(|e| e["name"] == "context7").unwrap();
        let (st, v) = put(json!([ctx, { "name": "notes", "transport": "stdio", "command": "notes-mcp" }])).await;
        assert_eq!((st, v["grants"].as_u64(), v["applied"]["claude"].as_str()), (200, Some(0), Some("ok")), "{v}");
        assert_eq!(names_in(&w, "orbit-api"), vec!["context7", "notes"]);
        assert!(server(&w, "notes").on("orbit-api"));
        assert_eq!(reconcile(&w.app, "orbit-api").await, Ok(false), "the list and the workspace agree");
    }

    /// Fix 7: a workspace deleted and made again under its name is another workspace — it leaves every server, loses its
    /// grants, has its own list taken in and gets the servers for every new workspace. A snapshot that knows no workspace
    /// for a moment wipes nothing; a workspace being deleted is not known.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_workspace_made_anew_is_another_workspace() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects_g(&w, &[("orbit-api", "running", "g-orbit"), ("dusk", "running", "g-dusk-1")]);
        let url = w.mcp_url();
        call(&api, "POST", "/mcp/servers", Some(stdio_body("solo", json!({ "on": ["dusk"] })))).await;
        call(&api, "POST", "/mcp/servers", Some(stdio_body("late", json!({ "later": true, "on": ["orbit-api"] })))).await;
        let (_, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "atlassian", "kind": "http", "url": url, "workspaces": { "on": ["dusk"] } }))).await;
        assert_eq!(v["sign"], json!("brand"));
        assert_eq!(mcpconn::grants(&w.app).len(), 1);
        assert_eq!(load(&w.app).unwrap().noticed.get("dusk").map(String::as_str), Some("g-dusk-1"));
        // a snapshot that knows no workspace for a moment: a change wipes nothing
        projects(&w, &[]);
        call(&api, "POST", "/mcp/servers", Some(stdio_body("idle", json!({ "on": [] })))).await;
        assert!(server(&w, "solo").on("dusk") && mcpconn::grants(&w.app).len() == 1);
        // being deleted: not known
        projects_g(&w, &[("orbit-api", "running", "g-orbit"), ("dusk", "deleting", "g-dusk-1")]);
        let (_, list) = call(&api, "GET", "/mcp/servers", None).await;
        assert_eq!(list["workspaces"], json!([{ "name": "orbit-api", "running": true }]));
        watch(&w.app);
        // made anew, with its own list
        w.core.seed("dusk", json!([{ "name": "mine", "transport": "stdio", "command": "mine-mcp" }]));
        projects_g(&w, &[("orbit-api", "running", "g-orbit"), ("dusk", "running", "g-dusk-2")]);
        watch(&w.app);
        until("the new dusk laid out", || names_in(&w, "dusk") == vec!["late", "mine"]).await;
        assert!(!server(&w, "solo").on("dusk") && !server(&w, "atlassian").on("dusk") && server(&w, "late").on("dusk"));
        assert!(mcpconn::grants(&w.app).is_empty(), "the old one's grant is gone");
        assert_eq!(load(&w.app).unwrap().noticed.get("dusk").map(String::as_str), Some("g-dusk-2"));
        assert_eq!(gen_of_id("0f3c9a2e-1b4d-4c8e-9a7f-2d5e6b8c1a00").map(|g| g.len()), Some(16));
        assert_eq!((gen_of_id(""), gen_of_id("00000000-0000-0000-0000-000000000000")), (None, None));
    }

    /// Fix 8 (and C): a workspace still being made at a change of the list gets the servers for every new workspace when it
    /// first runs — it is new since the service's first look.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_workspace_being_made_gets_the_servers_for_new_ones() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running")]);
        call(&api, "POST", "/mcp/servers", Some(stdio_body("late", json!({ "later": true, "on": ["orbit-api"] })))).await;
        projects(&w, &[("orbit-api", "running"), ("nova", "pending")]);
        call(&api, "POST", "/mcp/servers", Some(stdio_body("idle", json!({ "on": [] })))).await;
        assert!(load(&w.app).unwrap().fresh.contains(&"nova".to_string()));
        projects(&w, &[("orbit-api", "running"), ("nova", "running")]);
        watch(&w.app);
        until("nova got the server for new workspaces", || names_in(&w, "nova") == vec!["late"]).await;
    }

    // ---------- cases A–G ----------

    /// A: what the adapter left as a person made it reaches the server's row of that workspace as words — `ok` with a
    /// `note` —, also when nothing is posted later.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_persons_own_entry_is_said_on_the_servers_row() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running")]);
        let note = "Codex has an entry “github” of its own in this workspace — left as it is";
        w.core.set_notes("orbit-api", json!([{ "server": "github", "engine": "codex", "note": note }]));
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(stdio_body("github", json!({ "on": ["orbit-api"] })))).await;
        assert_eq!((st, v["state"]["apply"]["orbit-api"]["state"].as_str(), v["state"]["apply"]["orbit-api"]["note"].as_str()), (201, Some("ok"), Some(note)), "{v}");
        let n = w.core.posts("orbit-api");
        assert_eq!(reconcile(&w.app, "orbit-api").await, Ok(false));
        assert_eq!(w.core.posts("orbit-api"), n);
        let (_, list) = call(&api, "GET", "/mcp/servers", None).await;
        assert_eq!(list["servers"][0]["state"]["apply"]["orbit-api"]["note"], json!(note), "read from the workspace's list when nothing is posted");
        w.core.set_notes("orbit-api", json!([]));
        reconcile(&w.app, "orbit-api").await.unwrap();
        let (_, list) = call(&api, "GET", "/mcp/servers", None).await;
        assert!(list["servers"][0]["state"]["apply"]["orbit-api"].get("note").is_none());
    }

    /// B: a grant is added or changed only once the workspace holds the list; a change of the list only takes grants away,
    /// and never touches a workspace whose own list was not taken in yet.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_grant_follows_what_the_workspace_holds() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running")]);
        let (a, b) = ("https://jira-a.example/mcp".to_string(), w.mcp_url());
        w.core.set_level("orbit-api", 1);
        w.core.seed("orbit-api", json!([{ "name": "jira", "transport": "http", "url": a, "brand": true }]));
        mcpconn::save_grants(&w.app, &[Grant { workspace: "orbit-api".into(), server: "jira".into(), url: a.clone() }]).unwrap();
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "jira", "kind": "http", "url": b }))).await;
        assert_eq!((st, v["sign"].as_str(), v["state"]["apply"]["orbit-api"]["state"].as_str()), (201, Some("brand"), Some("failed")), "{v}");
        assert_eq!(mcpconn::grant_for(&w.app, "orbit-api", "jira"), Some(a.clone()), "not imported: untouched, never B");
        // the adapter is new: the workspace's own jira wins, and its grant is what it holds
        w.core.set_level("orbit-api", 2);
        reconcile(&w.app, "orbit-api").await.unwrap();
        assert_eq!(mcpconn::grant_for(&w.app, "orbit-api", "jira"), Some(a.clone()));
        let own = load(&w.app).unwrap().servers.into_iter().find(|s| s.name == "jira" && s.on("orbit-api")).unwrap();
        assert_eq!(own.url, a);
        // imported now: a change that would point the grant elsewhere takes it away at once, and gives the new one only
        // after the workspace holds it
        w.core.set_level("orbit-api", 1);
        let (st, _) = call(&api, "PUT", &format!("/mcp/servers/{}", own.id), Some(json!({ "url": b }))).await;
        assert_eq!(st, 200);
        assert_eq!(mcpconn::grant_for(&w.app, "orbit-api", "jira"), None, "taken away, not changed");
        w.core.set_level("orbit-api", 2);
        reconcile(&w.app, "orbit-api").await.unwrap();
        assert_eq!(mcpconn::grant_for(&w.app, "orbit-api", "jira"), Some(b.clone()));
    }

    /// C: a workspace noticed after the service's first look gets the servers for every new workspace at its first laying
    /// out, whatever change of the list comes first — a new one, and one remade under an old name.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn new_is_decided_when_a_workspace_is_first_noticed() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects_g(&w, &[("orbit-api", "running", "g-orbit"), ("dusk", "running", "g-dusk-1")]);
        call(&api, "POST", "/mcp/servers", Some(stdio_body("late", json!({ "later": true, "on": ["orbit-api"] })))).await;
        reconcile(&w.app, "dusk").await.unwrap();
        assert!(!server(&w, "late").on("dusk"), "known at the first look: not new");
        // a new workspace running, and an owner's change before its first laying out
        projects_g(&w, &[("orbit-api", "running", "g-orbit"), ("dusk", "running", "g-dusk-1"), ("nova", "running", "g-nova")]);
        call(&api, "POST", "/mcp/servers", Some(stdio_body("idle", json!({ "on": [] })))).await;
        reconcile(&w.app, "nova").await.unwrap();
        assert_eq!(names_in(&w, "nova"), vec!["late"]);
        // dusk remade under its name, and a change before its first laying out
        projects_g(&w, &[("orbit-api", "running", "g-orbit"), ("dusk", "running", "g-dusk-2"), ("nova", "running", "g-nova")]);
        call(&api, "POST", "/mcp/servers", Some(stdio_body("idle2", json!({ "on": [] })))).await;
        reconcile(&w.app, "dusk").await.unwrap();
        assert_eq!(names_in(&w, "dusk"), vec!["late"]);
        assert!(load(&w.app).unwrap().fresh.is_empty());
    }

    /// C (third pass): an installation with no workspace yet — a server made then "for every new workspace" goes to the
    /// first workspace that appears. (At the first run on an installation with workspaces nothing is new: see
    /// `new_is_decided_when_a_workspace_is_first_noticed`.)
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_first_look_is_over_with_the_first_server() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[]);
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(stdio_body("late", json!({ "later": true })))).await;
        assert_eq!((st, v["workspaces"].clone()), (201, json!({ "later": true, "on": [] })));
        projects(&w, &[("nova", "running")]);
        watch(&w.app);
        until("the first workspace got the server for new ones", || names_in(&w, "nova") == vec!["late"]).await;
        assert!(server(&w, "late").on("nova"));
    }

    /// C leftover (last pass): until the hub's first snapshot since the start, the routes that change the list answer 503
    /// and change nothing — a server made then would end the first look with nothing noticed, and every workspace would
    /// look new; reading the list does not wait. An empty snapshot counts as one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_list_waits_for_the_first_snapshot() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        w.app.hub.set_unloaded();
        let before = kv(&w);
        for (m, path, body) in [("POST", "/mcp/servers", Some(stdio_body("late", json!({ "later": true })))), ("PUT", "/mcp/servers/late", Some(json!({ "title": "t" }))), ("DELETE", "/mcp/servers/late", None), ("PUT", "/mcp/workspaces/orbit-api", Some(json!({ "servers": [] })))] {
            let (st, v) = call(&api, m, path, body).await;
            assert!(st == 503 && err(&v) == NOT_READY, "{m} {path}: {st} {v}");
        }
        assert_eq!(kv(&w), before, "nothing changed");
        assert_eq!(call(&api, "GET", "/mcp/servers", None).await.0, 200, "reading does not wait");
        // the snapshot comes: the workspaces there are not new
        projects(&w, &[("orbit-api", "running")]);
        assert_eq!(call(&api, "POST", "/mcp/servers", Some(stdio_body("late", json!({ "later": true })))).await.0, 201);
        reconcile(&w.app, "orbit-api").await.unwrap();
        assert!(!server(&w, "late").on("orbit-api"), "a workspace known at the first look is not new");
        assert!(load(&w.app).unwrap().fresh.is_empty());
    }

    /// D: a server whose saved value is gone stays in each workspace as the workspace holds it and is failed there with the
    /// words; the rest of the list still applies. A store that does not answer fails the whole laying out.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_lost_value_holds_back_only_its_server() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running")]);
        call(&api, "POST", "/mcp/servers", Some(json!({ "name": "ctx", "kind": "stdio", "command": "ctx-mcp", "env": [{ "name": "API_KEY", "value": "v1" }], "workspaces": { "on": ["orbit-api"] } }))).await;
        call(&api, "POST", "/mcp/servers", Some(stdio_body("notes", json!({ "on": ["orbit-api"] })))).await;
        w.core.drop_secrets("mcp:srv_ctx");
        let (st, v) = call(&api, "PUT", "/mcp/servers/notes", Some(json!({ "args": ["--fast"] }))).await;
        assert_eq!((st, v["state"]["apply"]["orbit-api"]["state"].as_str()), (200, Some("ok")), "{v}");
        assert_eq!(entry(&w, "orbit-api", "notes")["args"], json!(["--fast"]), "the rest of the list applies");
        assert_eq!(entry(&w, "orbit-api", "ctx")["env"], json!({ "API_KEY": "v1" }), "kept as the workspace holds it");
        let (_, list) = call(&api, "GET", "/mcp/servers", None).await;
        let c = &list["servers"][0]["state"]["apply"]["orbit-api"];
        assert!(c["state"] == "failed" && c["error"].as_str().unwrap_or("").contains("no saved value of the variable “API_KEY” — enter it again"), "{c}");
        // a workspace that does not hold it does not get it
        projects(&w, &[("orbit-api", "running"), ("nova", "running")]);
        let (_, v) = call(&api, "PUT", "/mcp/servers/ctx", Some(json!({ "workspaces": { "add": ["nova"] } }))).await;
        assert_eq!(v["state"]["apply"]["nova"]["state"], json!("failed"));
        assert!(!names_in(&w, "nova").contains(&"ctx".to_string()));
        // the store does not answer: the whole laying out waits
        call(&api, "PUT", "/mcp/servers/ctx", Some(json!({ "env": [{ "name": "API_KEY", "value": "v2" }] }))).await;
        w.core.fail_gets(5);
        assert!(reconcile(&w.app, "orbit-api").await.is_err());
        w.core.fail_gets(0);
        assert!(reconcile(&w.app, "orbit-api").await.is_ok());
        assert_eq!(entry(&w, "orbit-api", "ctx")["env"], json!({ "API_KEY": "v2" }));
    }

    /// E: a remade workspace noticed by a change that then fails keeps everything — the list and its grants are written
    /// only with a change that succeeded.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn nothing_is_written_by_a_change_that_fails() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects_g(&w, &[("orbit-api", "running", "g-orbit"), ("dusk", "running", "g-dusk-1")]);
        call(&api, "POST", "/mcp/servers", Some(stdio_body("late", json!({ "later": true, "on": [] })))).await;
        let (_, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "atlassian", "kind": "http", "url": w.mcp_url(), "workspaces": { "on": ["dusk"] } }))).await;
        assert_eq!(v["sign"], json!("brand"));
        assert_eq!(mcpconn::grants(&w.app).len(), 1);
        projects_g(&w, &[("orbit-api", "running", "g-orbit"), ("dusk", "stopped", "g-dusk-2")]);
        let before = (kv(&w), mcpconn::grants(&w.app));
        // the change fails after the workspace was noticed: the store does not take the new server's values
        w.core.fail_puts(1);
        let (st, _) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "keyed", "kind": "stdio", "command": "keyed-mcp", "env": [{ "name": "API_KEY", "value": "k1" }], "workspaces": { "on": [] } }))).await;
        assert_eq!(st, 502);
        assert_eq!((kv(&w), mcpconn::grants(&w.app)), before, "nothing written");
        call(&api, "POST", "/mcp/servers", Some(stdio_body("other", json!({ "on": [] })))).await;
        assert!(mcpconn::grants(&w.app).is_empty() && !server(&w, "atlassian").on("dusk"), "forgotten with a change that succeeded");
    }

    /// F: a grants record that cannot be read is no empty record: every writer gives up, nothing is written over it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_grants_record_that_cannot_be_read_is_not_written_over() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running")]);
        call(&api, "POST", "/mcp/servers", Some(stdio_body("ctx", json!({ "on": ["orbit-api"] })))).await;
        w.app.store.put_kv("mcp_grants", &json!({ "not": "a list" })).unwrap();
        let (before, n) = (kv(&w), w.core.posts("orbit-api"));
        for (m, path, body) in [("POST", "/mcp/servers", Some(stdio_body("x", json!({ "on": ["orbit-api"] })))), ("PUT", "/mcp/servers/ctx", Some(json!({ "title": "t" }))), ("DELETE", "/mcp/servers/ctx", None), ("PUT", "/mcp/workspaces/orbit-api", Some(json!({ "servers": [] })))] {
            let (st, v) = call(&api, m, path, body).await;
            assert!(st == 500 && err(&v) == mcpconn::GRANTS_UNREADABLE, "{m} {path}: {st} {v}");
        }
        assert_eq!(reconcile(&w.app, "orbit-api").await, Err(mcpconn::GRANTS_UNREADABLE.to_string()));
        assert_eq!((kv(&w), w.core.posts("orbit-api")), (before, n));
        assert_eq!(w.app.store.get_kv("mcp_grants").unwrap(), Some(json!({ "not": "a list" })));
    }

    /// G: grants of workspaces the hub no longer knows keep no sign-in alive — but while the hub knows no workspace at all,
    /// nothing is ended.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_gone_workspace_keeps_no_sign_in_alive() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running")]);
        let url = w.mcp_url();
        mcpconn::save_grants(&w.app, &[Grant { workspace: "ghost".into(), server: "jira".into(), url: url.clone() }]).unwrap();
        let brand = json!({ "name": "atlassian", "kind": "http", "url": url, "workspaces": { "on": ["orbit-api"] } });
        call(&api, "POST", "/mcp/servers", Some(brand.clone())).await;
        w.sign_in().await;
        assert_eq!(call(&api, "DELETE", "/mcp/servers/atlassian", None).await.0, 204);
        assert_eq!(conn_state(&w, &url).await, "needs_login", "a workspace that no longer exists keeps nothing alive");
        call(&api, "POST", "/mcp/servers", Some(brand)).await;
        w.sign_in().await;
        projects(&w, &[]);
        assert_eq!(call(&api, "DELETE", "/mcp/servers/atlassian", None).await.0, 204);
        assert_eq!(conn_state(&w, &url).await, "signed_in", "the hub knows no workspace: nothing is ended");
    }

    /// Fix 9 and 10: a laying out reads the servers on the workspace and their values in one picture, under the list's lock,
    /// and writes the grants under it — as the old route does.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn one_picture_and_the_grants_under_the_lists_lock() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running")]);
        call(&api, "POST", "/mcp/servers", Some(json!({ "name": "ctx", "kind": "http", "url": "https://a.example/mcp", "headers": [{ "name": "Authorization", "value": "tok-1" }], "workspaces": { "on": ["orbit-api"] } }))).await;
        let url = w.mcp_url();
        call(&api, "POST", "/mcp/servers", Some(json!({ "name": "atlassian", "kind": "http", "url": url, "workspaces": { "on": ["orbit-api"] } }))).await;
        let n = w.core.posts("orbit-api");
        let held_lock = w.app.mcp_id.reg.edit.lock().await;
        mcpconn::save_grants(&w.app, &[]).unwrap();
        let a = w.app.clone();
        let t = tokio::spawn(async move { reconcile(&a, "orbit-api").await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!t.is_finished() && w.core.posts("orbit-api") == n && mcpconn::grants(&w.app).is_empty(), "nothing read or written while the list's lock is held");
        // meanwhile the server's URL and its token change together
        { let mut reg = load(&w.app).unwrap(); reg.servers.iter_mut().find(|s| s.id == "ctx").unwrap().url = "https://b.example/mcp".into(); save(&w.app, &reg).unwrap(); }
        write_values(&w.app, "ctx", &Values { headers: [("Authorization".to_string(), "tok-2".to_string())].into(), env: Default::default() }).await.unwrap();
        drop(held_lock);
        assert_eq!(t.await.unwrap(), Ok(true));
        let e = entry(&w, "orbit-api", "ctx");
        assert_eq!((e["url"].as_str(), e["headers"]["Authorization"].as_str()), (Some("https://b.example/mcp"), Some("tok-2")));
        assert_eq!(mcpconn::grants(&w.app).len(), 1);
        // the old route waits for the list's lock before the grants change
        let held_lock = w.app.mcp_id.reg.edit.lock().await;
        let api2 = api.clone();
        let put = tokio::spawn(async move { reqwest::Client::new().put(format!("{api2}/mcp/workspaces/orbit-api")).json(&json!({ "servers": [] })).send().await.unwrap().status().as_u16() });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(mcpconn::grants(&w.app).len(), 1, "not written while the lock is held");
        drop(held_lock);
        assert_eq!(put.await.unwrap(), 200);
        assert!(mcpconn::grants(&w.app).is_empty());
    }

    /// Fix 11: a record that cannot be read is no empty list — the service's list that does not parse fails every change and
    /// is not written over; a workspace whose own list is damaged is neither taken in nor posted to, and says so.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn what_cannot_be_read_is_not_an_empty_list() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running"), ("dusk", "running")]);
        w.app.store.put_kv(KV, &json!({ "v": 1, "servers": "not a list" })).unwrap();
        let before = kv(&w);
        for (m, path, body) in [("GET", "/mcp/servers", None), ("POST", "/mcp/servers", Some(stdio_body("x", json!({ "on": ["orbit-api"] })))), ("PUT", "/mcp/servers/x", Some(json!({ "title": "t" }))), ("DELETE", "/mcp/servers/x", None)] {
            let (st, v) = call(&api, m, path, body).await;
            assert!(st == 500 && err(&v) == UNREADABLE, "{m} {path}: {st} {v}");
        }
        assert_eq!(reconcile(&w.app, "orbit-api").await, Err(UNREADABLE.to_string()));
        assert_eq!((kv(&w), w.core.posts("orbit-api")), (before, 0), "nothing written over it, nothing posted");
        w.app.store.put_kv(KV, &serde_json::to_value(Reg::default()).unwrap()).unwrap();
        // a workspace whose ~/.cloudos/mcp.json is damaged
        w.core.seed("dusk", json!([{ "name": "own", "transport": "stdio", "command": "own-mcp" }]));
        w.core.set_unreadable("dusk", true);
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(stdio_body("ctx", json!({ "on": ["dusk"] })))).await;
        assert_eq!((st, v["state"]["apply"]["dusk"]["state"].as_str(), v["state"]["apply"]["dusk"]["error"].as_str()), (201, Some("failed"), Some(DAMAGED_WS.now())), "{v}");
        assert!(DAMAGED_WS.contains("~/.cloudos/mcp.json") && DAMAGED_WS.contains("repair or delete"));
        assert_eq!(w.core.posts("dusk"), 0);
        assert!(!load(&w.app).unwrap().imported.contains(&"dusk".to_string()), "nothing taken in from it");
        assert!(w.app.mcp_id.reg.retry.lock().unwrap().contains_key("dusk"), "tried again later");
        w.core.set_unreadable("dusk", false);
        due_now(&w, "dusk");
        watch(&w.app);
        until("dusk repaired and laid out", || names_in(&w, "dusk") == vec!["ctx", "own"]).await;
    }

    /// Fix 12: nothing is posted to an adapter older than the service (`mcp_list` < 2): the workspace is "failed" with
    /// the words, and gets the list once its adapter is updated.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn nothing_goes_to_an_adapter_of_before() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running")]);
        w.core.set_level("orbit-api", 1);
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(stdio_body("ctx", json!({ "on": ["orbit-api"] })))).await;
        assert_eq!((st, v["state"]["apply"]["orbit-api"]["state"].as_str(), v["state"]["apply"]["orbit-api"]["error"].as_str()), (201, Some("failed"), Some(OLD_ADAPTER.now())), "{v}");
        assert_eq!(w.core.posts("orbit-api"), 0);
        w.core.set_level("orbit-api", 2);
        due_now(&w, "orbit-api");
        watch(&w.app);
        until("laid out once the adapter is new", || names_in(&w, "orbit-api") == vec!["ctx"]).await;
    }

    /// A stopped workspace is "stopped" and gets its list when it starts; a workspace the list has never seen gets the
    /// servers for every new workspace, one the list knew does not; a workspace whose adapter does not answer is "failed"
    /// with the words, and "ok" once it answers.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn new_and_stopped_workspaces() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running"), ("dusk", "stopped")]);
        let (st, v) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "context7", "kind": "http", "url": "https://mcp.context7.example/mcp", "sign": "engine" }))).await;
        assert_eq!((st, v["workspaces"].clone(), v["state"]["apply"]["dusk"].clone()), (201, json!({ "later": true, "on": ["dusk", "orbit-api"] }), json!({ "state": "stopped" })));
        call(&api, "POST", "/mcp/servers", Some(json!({ "name": "solo", "kind": "stdio", "command": "solo-mcp", "workspaces": { "on": ["orbit-api"] } }))).await;
        let (st, _) = call(&api, "POST", "/mcp/servers", Some(json!({ "name": "late", "kind": "stdio", "command": "late-mcp", "workspaces": { "later": true, "on": ["orbit-api"] } }))).await;
        assert_eq!(st, 201);
        assert!(w.core.saved("dusk").is_none());
        // a new workspace
        projects(&w, &[("orbit-api", "running"), ("dusk", "stopped"), ("nova", "running")]);
        watch(&w.app);
        until("the new workspace got its list", || names_in(&w, "nova") == vec!["context7", "late"]).await;
        assert!(server(&w, "context7").on("nova") && server(&w, "late").on("nova") && !server(&w, "solo").on("nova"));
        // the stopped one starts: what it is on, nothing for "every new workspace" — the list knew it
        projects(&w, &[("orbit-api", "running"), ("dusk", "running"), ("nova", "running")]);
        watch(&w.app);
        until("the started workspace got its list", || names_in(&w, "dusk") == vec!["context7"]).await;
        until("laid out", || settled(&w, "dusk")).await;
        assert!(!server(&w, "late").on("dusk"));
        let (_, list) = call(&api, "GET", "/mcp/servers", None).await;
        assert_eq!(list["servers"][0]["state"]["apply"]["dusk"]["state"], json!("ok"));
        // laid out once since it started: the watch does not ask again
        let n = w.core.posts("dusk");
        watch(&w.app); tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(w.core.posts("dusk"), n);
        // an adapter that does not answer
        w.core.set_down("orbit-api", true);
        let (st, v) = call(&api, "PUT", "/mcp/servers/context7", Some(json!({ "title": "Context7 docs" }))).await;
        let o = &v["state"]["apply"]["orbit-api"];
        assert!(st == 200 && o["state"] == "failed" && o["error"].as_str().unwrap_or("").contains("does not answer"), "{v}");
        w.core.set_down("orbit-api", false);
        // the watch tries it again when its time comes
        { let mut r = w.app.mcp_id.reg.retry.lock().unwrap(); let due = r.get_mut("orbit-api").expect("a failed workspace is tried again"); assert!(due.0 > Instant::now()); due.0 = Instant::now(); }
        watch(&w.app);
        until("tried again", || !w.app.mcp_id.reg.retry.lock().unwrap().contains_key("orbit-api")).await;
        let (_, list) = call(&api, "GET", "/mcp/servers", None).await;
        assert_eq!(list["servers"][0]["state"]["apply"]["orbit-api"]["state"], json!("ok"));
    }

    /// The removal of a server signed in to as the installation ends that sign-in only when no other such server uses the URL.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn removing_ends_the_sign_in_only_when_nothing_else_uses_it() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running"), ("lumen-web", "running")]);
        let url = w.mcp_url();
        call(&api, "POST", "/mcp/servers", Some(json!({ "name": "atlassian", "kind": "http", "url": url, "workspaces": { "on": ["orbit-api"] } }))).await;
        call(&api, "POST", "/mcp/servers", Some(json!({ "name": "jira", "kind": "http", "url": url, "workspaces": { "on": ["lumen-web"] } }))).await;
        assert_eq!((server(&w, "atlassian").sign.as_str(), server(&w, "jira").sign.as_str()), ("brand", "brand"));
        w.sign_in().await;
        let (st, _) = call(&api, "DELETE", "/mcp/servers/atlassian", None).await;
        assert_eq!(st, 204);
        assert_eq!(conn_state(&w, &url).await, "signed_in", "jira still uses it");
        assert!(w.up.revoked().is_empty() && names_in(&w, "orbit-api").is_empty());
        assert_eq!(mcpconn::grants(&w.app), vec![Grant { workspace: "lumen-web".into(), server: "jira".into(), url: url.clone() }]);
        let (st, _) = call(&api, "DELETE", "/mcp/servers/jira", None).await;
        assert_eq!(st, 204);
        assert_eq!(conn_state(&w, &url).await, "needs_login");
        assert_eq!(w.up.revoked().len(), 2, "both tokens revoked");
        assert!(mcpconn::grants(&w.app).is_empty() && names_in(&w, "lumen-web").is_empty());
        assert!(w.core.secret(&format!("mcp:{}", mcpconn::conn_id(&url)), "token").is_none());
    }

    /// The check runs in every running workspace a server is on, in parallel, and is kept for the list; a server off for
    /// Claude Code cannot be checked through it; a workspace that does not answer says so.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn checks_run_in_every_running_workspace() {
        let w = mcpfake::world().await;
        let api = w.serve().await;
        projects(&w, &[("orbit-api", "running"), ("lumen-web", "running"), ("dusk", "stopped")]);
        call(&api, "POST", "/mcp/servers", Some(json!({ "name": "context7", "kind": "http", "url": "https://mcp.context7.example/mcp", "sign": "engine" }))).await;
        call(&api, "POST", "/mcp/servers", Some(json!({ "name": "echo", "kind": "stdio", "command": "npx", "engines_off": ["claude"], "workspaces": { "on": ["orbit-api"] } }))).await;
        w.core.set_health("orbit-api", json!({ "servers": [{ "name": "context7", "transport": "http", "status": "ok", "detail": "Connected" }, { "name": "echo", "transport": "stdio", "status": "ok", "detail": "" }] }));
        w.core.set_down("lumen-web", true);
        let (st, v) = call(&api, "POST", "/mcp/servers/context7/check", None).await;
        assert_eq!((st, v["workspaces"]["orbit-api"].clone()), (200, json!({ "status": "ok", "detail": "Connected" })), "{v}");
        assert!(v["workspaces"]["lumen-web"]["status"] == "unknown" && v["workspaces"]["lumen-web"]["detail"].as_str().unwrap_or("").contains("did not answer"), "{v}");
        assert!(v["workspaces"].get("dusk").is_none() && v["at"].as_u64().unwrap_or(0) > 0);
        let (st, all) = call(&api, "POST", "/mcp/check", None).await;
        assert_eq!((st, all["servers"]["context7"]["workspaces"]["orbit-api"]["status"].as_str()), (200, Some("ok")));
        let e = &all["servers"]["echo"]["workspaces"]["orbit-api"];
        assert!(e["status"] == "unknown" && e["detail"].as_str().unwrap_or("").contains("Claude Code"), "{all}");
        let (_, list) = call(&api, "GET", "/mcp/servers", None).await;
        assert_eq!(list["servers"][0]["state"]["health"], all["servers"]["context7"]);
        let (st, _) = call(&api, "POST", "/mcp/servers/nope/check", None).await;
        assert_eq!(st, 404);
    }

    /// Every accepted form of a paste, and every message of the parser.
    #[test]
    fn pasted_servers_and_every_message() {
        let one = |t: &str| { let v = parse_paste(t).unwrap_or_else(|e| panic!("{t}: {e}")); assert_eq!(v.len(), 1, "{t}"); v.into_iter().next().unwrap() };
        let kv = |pairs: &[(&str, &str)]| pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // one URL
        let p = one("  https://mcp.atlassian.com/v2/mcp \n");
        assert_eq!((p.name.as_str(), p.kind.as_str(), p.url.as_str()), ("atlassian", "http", "https://mcp.atlassian.com/v2/mcp"));
        assert_eq!((one("https://mcp.linear.app/sse").kind.as_str(), one("https://mcp.linear.app/sse").name.as_str()), ("sse", "linear"));
        assert_eq!(one("https://api.githubcopilot.com/mcp/").name, "githubcopilot");
        // a start command, variables before it
        let p = one("API_KEY=k1 npx -y @modelcontextprotocol/server-everything");
        assert_eq!((p.name.as_str(), p.kind.as_str(), p.command.as_str(), p.args.clone(), p.env.clone()), ("everything", "stdio", "npx", s(&["-y", "@modelcontextprotocol/server-everything"]), kv(&[("API_KEY", "k1")])));
        assert_eq!(one("npx -y @upstash/context7-mcp@latest").name, "context7");
        assert_eq!(one("uvx mcp-server-fetch").name, "fetch");
        assert_eq!(one("docker run -i --rm -e GITHUB_TOKEN ghcr.io/github/github-mcp-server").name, "github");
        // JSON: the block, the inner object, one entry with a name, an entry pasted without braces, an array
        let v = parse_paste(r#"{"mcpServers": {"ctx": {"type": "http", "url": "https://mcp.context7.com/mcp", "headers": {"Authorization": "Bearer t1"}}, "fs": {"command": "npx", "args": ["-y", "@x/fs", 3], "env": {"ROOT": "/srv"}}, "nothing": {"type": "stdio"}}}"#).unwrap();
        assert_eq!(v.iter().map(|p| (p.name.as_str(), p.kind.as_str())).collect::<Vec<_>>(), vec![("ctx", "http"), ("fs", "stdio")]);
        assert_eq!((v[0].headers.clone(), v[1].args.clone(), v[1].env.clone()), (kv(&[("Authorization", "Bearer t1")]), s(&["-y", "@x/fs", "3"]), kv(&[("ROOT", "/srv")])));
        assert_eq!(parse_paste(r#"{"ctx": {"url": "https://mcp.context7.com/mcp"}, "x": 1}"#).unwrap()[0].name, "ctx");
        let p = one(r#"{"name": "notes", "command": "notes-mcp", "args": ["--ro"]}"#);
        assert_eq!((p.name.as_str(), p.command.as_str()), ("notes", "notes-mcp"));
        assert_eq!(one(r#""events": {"type": "sse", "url": "https://events.example/stream"}"#).kind, "sse");
        assert_eq!(one(r#"[{"name": "a1", "serverUrl": "https://a.example/mcp"}]"#).name, "a1");
        // claude mcp add: transport, headers, variables (Claude's -e takes several), `--`, a continued line, a prompt
        let p = one("claude mcp add --transport http sentry https://mcp.sentry.dev/mcp --header \"Authorization: Bearer s1\" -H 'X-Org: acme'");
        assert_eq!((p.name.as_str(), p.kind.as_str(), p.url.as_str(), p.headers.clone()), ("sentry", "http", "https://mcp.sentry.dev/mcp", kv(&[("Authorization", "Bearer s1"), ("X-Org", "acme")])));
        let p = one("$ claude mcp add airtable -s user -e AIRTABLE_KEY=a1 OTHER=b2 \\\n  -- npx -y airtable-mcp-server");
        assert_eq!((p.name.as_str(), p.command.as_str(), p.args.clone(), p.env.clone()), ("airtable", "npx", s(&["-y", "airtable-mcp-server"]), kv(&[("AIRTABLE_KEY", "a1"), ("OTHER", "b2")])));
        assert_eq!(one("claude mcp add -t sse asana https://mcp.asana.com/sse").kind, "sse");
        let p = one(r#"claude mcp add-json weather '{"type":"http","url":"https://weather.example/mcp","headers":{"X-Key":"w1"}}'"#);
        assert_eq!((p.name.as_str(), p.headers.clone()), ("weather", kv(&[("X-Key", "w1")])));
        // codex mcp add: variables one by one, a URL
        let p = one("codex mcp add fs --env ROOT=/srv --env=MODE=ro -- npx -y @x/fs");
        assert_eq!((p.name.as_str(), p.command.as_str(), p.env.clone()), ("fs", "npx", kv(&[("ROOT", "/srv"), ("MODE", "ro")])));
        assert_eq!(one("codex mcp add linear --url https://mcp.linear.app/mcp").url, "https://mcp.linear.app/mcp");
        // several lines, several servers; comments and empty lines aside
        let v = parse_paste("# two of them\nclaude mcp add a1 -- a1-mcp\n\nclaude mcp add b2 https://b2.example/mcp\n").unwrap();
        assert_eq!(v.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), vec!["a1", "b2"]);
        // every message
        let long = "x".repeat(PASTE_MAX + 1);
        for (t, m) in [
            ("{ \"mcpServers\": ", M_JSON), ("[1, 2", M_JSON), ("claude mcp add-json w '{nope'", M_JSON),
            (r#"{"mcpServers": {"x": {"type": "http"}}}"#, M_NONE), ("{}", M_NONE), ("   ", M_NONE), ("npx 'open", M_NONE),
            ("claude mcp add onlyname", M_ADD), ("codex mcp add", M_ADD), ("claude mcp add x -e NOTANASSIGNMENT -- y", M_ADD), ("claude mcp add 'open -- x", M_ADD),
            ("https://user:pw@mcp.example.com/mcp", M_URL), ("ftp://mcp.example.com/", M_URL), (r#"{"x": {"url": "https://u:p@x.example/"}}"#, M_URL), ("claude mcp add x ftp://x.example/", M_URL),
            ("npx -y pkg --token $TOKEN", M_VAR), (r#"{"x": {"command": "npx", "env": {"KEY": "${API_KEY}"}}}"#, M_VAR), ("claude mcp add x https://x.example/mcp -H \"Authorization: Bearer $TOKEN\"", M_VAR),
            (long.as_str(), M_LONG),
        ] {
            assert_eq!(parse_paste(t), Err(m.now()), "{t:.80}");
        }
        assert_eq!(clean_name("--weird name!"), "weird-name-");
        assert_eq!(name_from_host("10.0.0.1"), "10");
    }
}
