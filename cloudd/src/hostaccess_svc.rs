//! Host-access passport in the core: the single gate every deploy goes through, the owner's acceptance per app (kv
//! `app.hostaccess.<name>`), the passport of every app in the Store list (cached by file identity), the one-time acceptance
//! of what apps installed before this version already have. The scan itself is `hostaccess.rs`.

use crate::hostaccess::{self, HostAccessRequired, Item};
use crate::model::*;
use crate::service::Service;
use crate::store;
use anyhow::{bail, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What a generated secret that is not stored yet looks like to the gate: letters only, as generated values are.
pub const GENERATED_PLACEHOLDER: &str = "generated";
/// kv: the acceptance of apps installed before the gate existed has been recorded (once).
const MIGRATED_KEY: &str = "hostaccess.migrated";

fn record_key(name: &str) -> String { format!("app.hostaccess.{name}") }

/// The owner's decision for one app: the accepted keys; `legacy` — recorded by the core itself for an app installed before
/// this version.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Record {
    #[serde(default)]
    pub accepted: Vec<String>,
    #[serde(default)]
    pub legacy: bool,
    #[serde(default)]
    pub at: Option<String>,
}

/// The passport of every app for the Store list: scanning ~980 compose files on every request is too slow, so the items
/// are kept per app with a fingerprint of what they come from (files, port, links, shared network). Settings live in the
/// secret store, not in files: whatever saves them forgets the entry.
#[derive(Default)]
pub struct HostAccessCache(std::sync::Mutex<HashMap<String, (u64, Vec<Item>)>>);

/// Where a path really leads on this host: the longest existing part with its links resolved, the rest appended as written
/// (Docker creates a missing bind source along the same links); None — nothing of it resolves, or `..` in the missing rest.
/// The longest part is found by halving: the kernel resolves a part only when it resolves every shorter one, so this is the
/// part a walk back from the end finds, in a logarithmic number of resolutions instead of one per component — that walk
/// cost the square of a long path.
pub fn real_path(p: &Path) -> Option<PathBuf> {
    let parts: Vec<std::path::Component> = p.components().collect();
    let prefix = |k: usize| parts[..k].iter().collect::<PathBuf>();
    // parts up to `lo` resolve (to `best`), parts past `hi` do not
    let (mut lo, mut hi, mut best) = (0, parts.len(), None);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        match std::fs::canonicalize(prefix(mid)) { Ok(c) => { lo = mid; best = Some(c); } Err(_) => hi = mid - 1 }
    }
    let mut out = best?;
    for c in &parts[lo..] { match c { std::path::Component::Normal(x) => out.push(x), _ => return None } }
    Some(out)
}

/// A compose text as the core reads it: within the limits (`hostaccess::read_compose` — the length, the nodes and the string
/// bytes as aliases expand, a key written twice), and refused where Compose's YAML reader would read it otherwise: a plain
/// scalar that Go's YAML takes for a number while the core's reader takes it for text (`0755` is octal 493 to Go and the
/// text "0755" here, `1_000` is 1000), and `.inf`/`.nan`, which have no place in JSON. Such a value is not guessed: the owner
/// is told where it is and to quote it. Linear in the text: its plain tokens are found in one pass.
pub(crate) fn parse_compose(app: &str, text: &str) -> Result<serde_json::Value> {
    let doc = hostaccess::read_compose(text).map_err(|why| compose_unreadable(app, &why))?;
    let plain = plain_tokens(text);
    let mut odd = None;
    walk_string_values(&doc, &mut |s| { if odd.is_none() && plain.contains(s) && go_yaml_number(s) && !serde_yaml_ng::from_str::<serde_json::Value>(s).is_ok_and(|v| !v.is_string()) { odd = Some(s.to_string()); } });
    for special in [".inf", ".Inf", ".INF", ".nan", ".NaN", ".NAN"] { if odd.is_none() && plain.contains(special) { odd = Some(special.to_string()); } }
    if let Some(s) = odd { bail!(said!("{app}: the compose file cannot be used: the value “{s}” is written without quotes, and Compose will read it as a number while the core reads it as text; put it in quotes in the overrides. Nothing was deployed")); }
    Ok(doc)
}

/// A key the owner accepted before the keys were in one language: as it is written now.
fn key_now(k: String) -> String { match crate::i18n::WORDS.before(&k, " (stack directory)") { Some(x) => format!("{x} (stack directory)"), None => k } }

/// Why a compose text is not read, in the words the core says: not YAML at all, or over one of the limits (a 400).
pub(crate) fn compose_unreadable(app: &str, why: &str) -> anyhow::Error {
    if crate::i18n::WORDS.after(why, "not YAML").is_some() { anyhow::anyhow!(said!("{app}: the compose file is not understood — host access cannot be checked, the deployment is cancelled ({why})")) }
    else { anyhow::anyhow!(said!("{app}: the compose file cannot be used: {why}. Nothing was deployed")) }
}

/// The tokens of a YAML text where a plain scalar can stand: after a `:`, `-`, `[`, `,` or `{` (blanks skipped), at a line's
/// start or the text's, up to a blank, a line break, `,`, `]`, `}` or `#`. A number is short: a token longer than 64
/// characters is not one of them, which keeps this one pass over the text.
fn plain_tokens(text: &str) -> std::collections::HashSet<&str> {
    let mut out = std::collections::HashSet::new();
    let mut prev: Option<char> = None;
    for (i, c) in text.char_indices() {
        if c == ' ' || c == '\t' { continue }
        if matches!(prev, None | Some(':' | '-' | '[' | ',' | '{' | '\n')) && !matches!(c, '\r' | '\n' | ',' | ']' | '}' | '#') {
            let rest = &text[i..];
            let end = rest.char_indices().take(65).find(|(_, x)| matches!(x, ' ' | '\t' | '\r' | '\n' | ',' | ']' | '}' | '#')).map(|(e, _)| e).or((rest.chars().count() <= 64).then_some(rest.len()));
            if let Some(e) = end { out.insert(&rest[..e]); }
        }
        prev = Some(c);
    }
    out
}

/// Every string value inside `v` (not the keys).
fn walk_string_values(v: &serde_json::Value, f: &mut dyn FnMut(&str)) {
    match v {
        serde_json::Value::String(s) => f(s),
        serde_json::Value::Array(a) => { for x in a { walk_string_values(x, f); } }
        serde_json::Value::Object(o) => { for x in o.values() { walk_string_values(x, f); } }
        _ => {}
    }
}

/// Whether Go's YAML reader (go-yaml `resolve`, which compose-go reads with) takes the plain scalar `s` for a number: an
/// integer as Go's `ParseInt(…, 0, 64)` reads it once `_` are removed (`0x`, `0o`, `0b`, a leading `0` for octal), or a
/// float of YAML's style.
fn go_yaml_number(s: &str) -> bool {
    let plain = s.replace('_', "");
    let p = plain.strip_prefix(['+', '-']).unwrap_or(&plain);
    let all = |t: &str, f: fn(char) -> bool| !t.is_empty() && t.chars().all(f);
    let int = if let Some(h) = p.strip_prefix("0x").or_else(|| p.strip_prefix("0X")) { all(h, |c| c.is_ascii_hexdigit()) }
        else if let Some(b) = p.strip_prefix("0b").or_else(|| p.strip_prefix("0B")) { all(b, |c| c == '0' || c == '1') }
        else if let Some(o) = p.strip_prefix("0o").or_else(|| p.strip_prefix("0O")) { all(o, |c| ('0'..='7').contains(&c)) }
        else if p.len() > 1 && p.starts_with('0') { all(&p[1..], |c| ('0'..='7').contains(&c)) }
        else { all(p, |c| c.is_ascii_digit()) };
    if int { return true }
    // ^[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?$
    let (mant, exp) = match p.find(['e', 'E']) { Some(i) => (&p[..i], Some(&p[i + 1..])), None => (p, None) };
    let mant_ok = match mant.split_once('.') { Some((a, b)) => (a.is_empty() && all(b, |c| c.is_ascii_digit())) || (all(a, |c| c.is_ascii_digit()) && b.chars().all(|c| c.is_ascii_digit())), None => all(mant, |c| c.is_ascii_digit()) };
    mant_ok && exp.is_none_or(|e| all(e.strip_prefix(['+', '-']).unwrap_or(e), |c| c.is_ascii_digit()))
}

impl Service {
    /// The acceptance of `name` (none recorded — nothing accepted). A record the core cannot read accepts nothing.
    pub fn host_access_record(&self, name: &str) -> Result<Record> {
        Ok(match self.store.get_kv(&record_key(name))? {
            None | Some(serde_json::Value::Null) => Record::default(),
            Some(v) => serde_json::from_value(v).map(|mut r: Record| { r.accepted = r.accepted.into_iter().map(key_now).collect(); r }).unwrap_or_else(|e| { tracing::warn!("host access {name}: the record cannot be read ({e}) — taken as if nothing were allowed"); Record::default() }),
        })
    }

    /// Scan a compose text as it will be handed to Komodo, with the stack variables it is resolved with. The networks of
    /// linked providers and the shared network are the app's own when the store says so.
    pub(crate) fn host_access_scan(&self, m: &AppManifest, compose: &str, env: &[(String, String)]) -> Result<Vec<Item>> {
        let links = self.store.list_links()?;
        let shared = self.store.get_kv(&format!("app.shared.{}", m.name))?.and_then(|v| v.as_bool()).unwrap_or(false);
        self.host_access_scan_with(m, compose, env, &links, shared)
    }

    fn host_access_scan_with(&self, m: &AppManifest, compose: &str, env: &[(String, String)], links: &[AppLink], shared: bool) -> Result<Vec<Item>> {
        Ok(self.host_access_judge(m, compose, env, links, shared)?.1)
    }

    /// The compose resolved by the core (`hostaccess::canonical`: what the installer will get) and what it asks — one value,
    /// judged and sent. The text may be the catalog's (`${…}`, merge keys) or a hand-over text the installer holds (JSON,
    /// `$$`): both resolve to the value Compose works with.
    pub(crate) fn host_access_judge(&self, m: &AppManifest, compose: &str, env: &[(String, String)], links: &[AppLink], shared: bool) -> Result<(hostaccess::Canonical, Vec<Item>)> {
        let doc = parse_compose(&m.name, compose)?;
        // the stack's variables as Compose held them from the env file (`env_resolve`): the values the core fills in
        let env = hostaccess::env_lookup(env);
        let look = |k: &str| env.get(k).cloned();
        let mut ctx = hostaccess::Ctx::new(&m.name, &self.cfg.apps_data_dir, &look);
        let cfg = &self.cfg;
        // the core's state, the repository with every app's settings, the edge's socket directory, the installer (its
        // periphery holds every stack's files), the app data snapshots, the Incus socket
        ctx.core_dirs = vec![cfg.state_dir.clone(), cfg.repo_dir.clone(), cfg.edge_run_dir.clone(), cfg.apps_data_dir.join("komodo"), cfg.apps_data_dir.join(".zfs"), cfg.incus_socket.clone()];
        ctx.sockets = vec![cfg.docker_socket.clone()];
        // the app's own directory of the core's Docker view (the rewritten marker of the old proxy): reading Docker, not a
        // path of the host
        ctx.docker_view_dir = Some(self.docker_view_dir(&m.name));
        // the edge CA's public root: read-only it is the app's to mount, though it lies in the core's state directory
        ctx.edge_ca_dir = Some(self.edge_ca_dir());
        ctx.networks.extend(links.iter().filter(|l| l.consumer == m.name).map(|l| format!("{}-net", l.provider)));
        if shared { ctx.networks.push(crate::service::SHARED_NET.to_string()); }
        ctx.realpath = Some(&real_path);
        // what the core knows better than the defaults: whether its loopback listener asks for the key (an app in the host
        // network drives the core's API otherwise — `host_network` is danger then), its own container names (the edge, Coder's
        // database), and the host's own compose projects (their names, volumes and networks are not an app's)
        ctx.loopback_key_enforced = self.loopback.mode == crate::config::LoopbackKey::Enforce;
        ctx.platform_containers.extend([cfg.edge_container.clone(), cfg.coder_pg_container.clone()].into_iter().filter(|n| !n.is_empty()));
        for p in self.docker_known_host_projects() { ctx.platform_networks.push(format!("{p}_*")); ctx.platform_projects.push(p); }
        ctx.docker_readers = self.docker_view_apps().into_iter().filter(|a| *a != m.name).collect();
        let c = hostaccess::canonical(&doc, &ctx);
        let items = hostaccess::scan_canonical(&c, &ctx);
        Ok((c, items))
    }

    /// The stack's variables against what the core can read the way Compose did (`hostaccess::env_resolve`): a variable that
    /// depends on the installer's environment, or that Compose would have refused, is refused, wherever it comes from — a
    /// catalog literal, a setting, `user.env`, a link, a hook. Not a 409: nothing the owner can accept makes it readable.
    pub(crate) fn host_access_env_check(&self, m: &AppManifest, env: &[(String, String)]) -> Result<()> { self.host_access_env_check_from(m, env, None) }

    /// The same check for values on their way in (settings, a new `user.env`, a link hook's output), with where they come
    /// from: refused before anything is saved.
    pub(crate) fn host_access_env_check_from(&self, m: &AppManifest, env: &[(String, String)], fix: Option<&str>) -> Result<()> {
        match hostaccess::env_resolve(env).into_iter().find_map(|(k, r)| r.err().map(|why| (k, why))) { None => Ok(()), Some((k, why)) => bail!(crate::i18n::Said::of(|| self.env_refusal(m, &k, &why, fix))) }
    }

    /// The refusal in plain words, naming the variable and where to change it: as given, or found — the setting, `user.env`,
    /// the catalog, a link.
    fn env_refusal(&self, m: &AppManifest, k: &str, why: &str, fix: Option<&str>) -> String {
        let fix = match fix {
            Some(f) => f.to_string(),
            None => {
                let setting = m.settings.iter().find(|f| f.get("env").and_then(|e| e.as_str()) == Some(k)).map(|f| f.get("label").and_then(|l| l.as_str()).filter(|l| !l.is_empty()).unwrap_or(k).to_string());
                let in_user_env = std::fs::read_to_string(self.cfg.store_dir().join(&m.name).join("user.env")).map(|t| crate::service::parse_env(&t).iter().any(|(x, _)| x == k)).unwrap_or(false);
                if let Some(label) = setting { t!("change the setting “{label}”") }
                else if in_user_env { t!("correct it in the app's overrides (user.env)").to_string() }
                else if m.env.contains_key(k) { t!("this value comes from the catalog: the app cannot be deployed until it is corrected in the catalog").to_string() }
                else { t!("it came from a link with another app: disconnect the link or correct the provider").to_string() }
            }
        };
        t!("value not allowed in the environment variable {k} of the app {}: {why}. Nothing was deployed — {fix}", m.name)
    }

    /// Right before the hand-over to the installer: the gate once more — with the stack variables that really go (generated
    /// secrets stored, hook outputs in), after everything the core did since the first look (data directories made, owners
    /// set, a snapshot copied back) — and the text the installer gets: exactly the value that was judged (`handover_text`).
    /// The installer gets no stack env with it any more. What the running app or a foreign catalog changed in between is seen
    /// here, not by Compose first.
    pub(crate) fn host_access_handover(&self, m: &AppManifest, compose: &str, env: &[(String, String)]) -> Result<String> {
        let c = self.host_access_decide(m, compose, env)?;
        // the text is read back as Compose reads it — YAML — and must be the judged value
        hostaccess::handover_checked(&c.value).map_err(|why| anyhow::anyhow!(said!("{}: the compose file cannot be used: {why}. Nothing was deployed", m.name)))
    }

    /// Whether the stack the installer holds differs from what the core would hand over now — compared as the values Compose
    /// works with: the installer holds the core's hand-over text (JSON, `$$`) or, for a stack deployed before this version,
    /// the catalog's text with `${…}` (and an env file); both resolve with the app's stack variables (`host_access_judge`) to
    /// one value, so an unchanged app shows no change whichever form its stack is in. A text the core cannot resolve is
    /// compared as parsed YAML, as before.
    pub(crate) fn deployed_compose_differs(&self, m: &AppManifest, port: Option<u16>, deployed: &str, rendered: &str) -> bool {
        let links = self.store.list_links().unwrap_or_default();
        let shared = self.store.get_kv(&format!("app.shared.{}", m.name)).ok().flatten().and_then(|v| v.as_bool()).unwrap_or(false);
        let resolved = |text: &str| self.app_env_dry(m, port, None, None).and_then(|env| self.host_access_judge(m, text, &env, &links, shared)).map(|(c, _)| c.value);
        match (resolved(deployed), resolved(rendered)) {
            (Ok(a), Ok(b)) => a != b,
            _ => crate::updates::compose_differs(deployed, rendered),
        }
    }

    /// What the app's effective compose (catalog + override + links) asks now, with the env of its next deploy.
    pub fn host_access_items(&self, m: &AppManifest) -> Result<Vec<Item>> {
        if m.kind == AppKind::External { return Ok(vec![]); }
        let port = self.store.get_app(&m.name)?.and_then(|a| a.port);
        self.host_access_scan(m, &self.compose_text(m)?, &self.app_env_dry(m, port, None, None)?)
    }

    /// The single gate before a deploy: `compose` is the text that goes to Komodo, `env` the env it is interpolated with.
    /// Something blocking that the owner has not accepted — the typed `HostAccessRequired` (the API's 409), an event, and
    /// nothing is created, written or sent by the caller.
    pub(crate) fn host_access_gate(&self, m: &AppManifest, compose: &str, env: &[(String, String)]) -> Result<()> {
        if m.kind == AppKind::External { return Ok(()); }
        self.host_access_decide(m, compose, env).map(|_| ())
    }

    /// The gate's decision and the resolved compose it was taken on: the stack variables first (a 400 naming the variable),
    /// a compose that cannot be handed over at all (a 400 naming the place), then what is blocking (the 409).
    fn host_access_decide(&self, m: &AppManifest, compose: &str, env: &[(String, String)]) -> Result<hostaccess::Canonical> {
        self.host_access_env_check(m, env)?;
        self.host_access_forget(&m.name);
        let links = self.store.list_links()?;
        let shared = self.store.get_kv(&format!("app.shared.{}", m.name))?.and_then(|v| v.as_bool()).unwrap_or(false);
        let (c, items) = self.host_access_judge(m, compose, env, &links, shared)?;
        if let Some((at, why)) = c.refusals.first() { bail!(said!("{}: the compose file cannot be used: {why} ({at}). Nothing was deployed", m.name)); }
        let missing = hostaccess::blocking(&items, &self.host_access_record(&m.name)?.accepted);
        if missing.is_empty() { return Ok(c); }
        let e = HostAccessRequired { app: m.name.clone(), missing };
        self.store.event("app", &m.name, &t!("the deployment is stopped: it needs host access that is not allowed — {}", hostaccess::summary(&e.missing)))?;
        Err(e.into())
    }

    /// The gate for an operation that redeploys an installed app as it is (links, the shared network, a rotated secret, a
    /// permission repair, a restore): asked before the operation changes anything. Not installed — nothing deploys.
    pub(crate) fn host_access_check(&self, name: &str) -> Result<()> {
        let Some(st) = self.store.get_app(name)? else { return Ok(()) };
        if st.manifest.kind == AppKind::External { return Ok(()); }
        self.host_access_gate_next(&self.manifest(name)?, st.port)
    }

    /// The gate for the next deploy of `m` as the catalog and the saved settings make it (an app update: `m` is the new
    /// manifest).
    pub(crate) fn host_access_gate_next(&self, m: &AppManifest, port: Option<u16>) -> Result<()> {
        if m.kind == AppKind::External { return Ok(()); }
        self.host_access_gate(m, &self.compose_text(m)?, &self.app_env_dry(m, port, None, None)?)
    }

    /// Forget the cached passport of `name` (its settings changed, or a deploy looks at it anew).
    pub(crate) fn host_access_forget(&self, name: &str) { self.host_access.0.lock().unwrap().remove(name); }

    /// The passport for `AppView`: (items, accepted keys, legacy). Cached by the identity of the manifest, the compose, the
    /// override and `user.env` plus the port, the links and the shared network. A compose the core cannot read is an
    /// `unknown` item (the gate refuses it as well).
    pub(crate) fn host_access_view(&self, m: &AppManifest, inst: Option<&AppState>, links: &[AppLink]) -> Result<(Vec<Item>, Vec<String>, bool)> {
        let rec = self.host_access_record(&m.name)?;
        if m.kind == AppKind::External { return Ok((vec![], rec.accepted, rec.legacy)); }
        use std::hash::{Hash, Hasher};
        let shared = self.store.get_kv(&format!("app.shared.{}", m.name))?.and_then(|v| v.as_bool()).unwrap_or(false);
        let dir = self.cfg.store_dir().join(&m.name);
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for f in [dir.join("manifest.yaml"), dir.join(&m.compose), dir.join("compose.override.yaml"), dir.join("user.env")] {
            match std::fs::metadata(&f) {
                Ok(md) => (md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0), md.len()).hash(&mut h),
                Err(_) => (u128::MAX, u64::MAX).hash(&mut h),
            }
        }
        let port = inst.and_then(|a| a.port);
        let providers: Vec<&str> = links.iter().filter(|l| l.consumer == m.name).map(|l| l.provider.as_str()).collect();
        (port, &providers, shared).hash(&mut h);
        let fp = h.finish();
        if let Some((cfp, items)) = self.host_access.0.lock().unwrap().get(&m.name) {
            if *cfp == fp { return Ok((items.clone(), rec.accepted, rec.legacy)); }
        }
        let items = match self.compose_text(m).and_then(|c| Ok((c, self.app_env_dry(m, port, None, None)?))).and_then(|(c, env)| self.host_access_scan_with(m, &c, &env, links, shared)) {
            Ok(items) => items,
            Err(e) => {
                tracing::warn!("host access {}: {e:#}", m.name);
                vec![Item { key: "unknown:compose".into(), code: "unknown".into(), level: hostaccess::Level::Danger, service: String::new(), detail: Some("compose".into()) }]
            }
        };
        self.host_access.0.lock().unwrap().insert(m.name.clone(), (fp, items.clone()));
        Ok((items, rec.accepted, rec.legacy))
    }

    /// The owner's decision (`PUT /api/apps/{name}/host-access`): replaces the accepted keys, `legacy` becomes false. Deploys
    /// nothing and stops nothing; works for apps that are not installed.
    pub async fn app_set_host_access(&self, name: &str, accepted: Vec<String>) -> Result<AppView> {
        // an installed app whose catalog entry cannot be read keeps running: its acceptance can still be changed
        self.manifest_or_installed(name)?;
        self.host_access_put(name, accepted)?;
        self.app(name).await
    }

    fn host_access_put(&self, name: &str, accepted: Vec<String>) -> Result<Vec<String>> {
        if accepted.len() > 500 { bail!(said!("host access value not allowed: more than 500 permissions")); }
        if let Some(k) = accepted.iter().find(|k| k.trim().is_empty() || k.len() > 2048) { bail!(said!("host access value not allowed: {:?}", k.chars().take(80).collect::<String>())); }
        let mut keys = accepted;
        keys.sort();
        keys.dedup();
        let rec = Record { accepted: keys.clone(), legacy: false, at: Some(store::now()) };
        self.store.put_kv(&record_key(name), &serde_json::to_value(&rec)?)?;
        let msg = if keys.is_empty() { t!("host access: the owner withdrew every permission").to_string() } else { t!("host access: allowed by the owner: {} — {}", keys.len(), keys.join(", ")) };
        self.store.event("app", name, &msg)?;
        Ok(keys)
    }

    /// `cloudd app host-access <name> --accept-all`: accept everything blocking the app asks now (the set is replaced).
    pub fn host_access_accept_all(&self, name: &str) -> Result<Vec<Item>> {
        let items = self.host_access_items(&self.manifest(name)?)?;
        let all: Vec<Item> = hostaccess::blocking(&items, &[]);
        self.host_access_put(name, all.iter().map(|i| i.key.clone()).collect())?;
        Ok(all)
    }

    /// `cloudd app install <name> --accept-host-access`: add what is blocking now to what is accepted; returns what was added.
    pub fn host_access_accept_missing(&self, name: &str) -> Result<Vec<Item>> {
        let items = self.host_access_items(&self.manifest(name)?)?;
        let rec = self.host_access_record(name)?;
        let missing = hostaccess::blocking(&items, &rec.accepted);
        if !missing.is_empty() { self.host_access_put(name, rec.accepted.into_iter().chain(missing.iter().map(|i| i.key.clone())).collect())?; }
        Ok(missing)
    }

    /// Once, at the core's start: every installed app gets what **its deployed stack** asks recorded as accepted with
    /// `legacy`, so the gate stops nothing that runs; one event per app that had anything. What the stack is deployed with is
    /// the compose text the installer holds (`GetStack` → `config.file_contents`), scanned with the same context as the gate —
    /// not the catalog's text now, which may ask for more than ever ran. The old shared proxy is never accepted on the owner's
    /// behalf (the core rewrites its marker at the next deploy; whatever still reaches it then is a way around that).
    ///
    /// The installer does not answer: nothing is accepted this time, the flag stays unset, the next start tries again (said
    /// in the log). An app whose deployed text cannot be read gets nothing accepted — its next deploy asks the owner. Returns
    /// how many apps got an acceptance.
    pub async fn host_access_migrate(&self) -> Result<usize> {
        if self.store.get_kv(MIGRATED_KEY)?.is_some_and(|v| !v.is_null()) { return Ok(0); }
        let mut n = 0;
        for st in self.store.list_apps()? {
            if st.manifest.kind == AppKind::External { continue; }
            if self.store.get_kv(&record_key(&st.name))?.is_some_and(|v| !v.is_null()) { continue; } // the owner already decided
            let deployed = match self.komodo.get_stack(&st.name).await {
                Ok(s) => s.and_then(|s| s.pointer("/config/file_contents").and_then(|f| f.as_str()).filter(|t| !t.trim().is_empty()).map(String::from)),
                Err(e) => {
                    tracing::warn!("host access: the installer did not answer ({e:#}) — the migration of the installed apps is put off until the next start of the core, nothing was accepted");
                    return Ok(n);
                }
            };
            let Some(text) = deployed else {
                tracing::warn!("host access {}: the text of the deployed stack was not read from the installer — nothing was accepted, the next deployment will ask the owner", st.name);
                continue;
            };
            let items = match self.manifest(&st.name).and_then(|m| { let env = self.app_env_dry(&m, st.port, None, None)?; self.host_access_scan(&m, &text, &env) }) {
                Ok(i) => i,
                Err(e) => { tracing::warn!("host access {}: not checked at the migration ({e:#}) — its next deployment will ask the owner", st.name); continue; }
            };
            let mut missing: Vec<Item> = hostaccess::blocking(&items, &[]).into_iter().filter(|i| i.code != "legacy_docker_proxy").collect();
            // an app that reads Docker today (through the old proxy) reads it through the core's view after its next deploy:
            // that, not the proxy, is what is accepted for it (reading Docker is the owner's decision now)
            if items.iter().any(|i| i.code == "legacy_docker_proxy") && !missing.iter().any(|i| i.code == "docker_read") {
                missing.push(Item { key: "docker_read".into(), code: "docker_read".into(), level: hostaccess::Level::Warn, service: String::new(), detail: None });
            }
            if missing.is_empty() { continue; }
            let rec = Record { accepted: missing.iter().map(|i| i.key.clone()).collect(), legacy: true, at: Some(store::now()) };
            self.store.put_kv(&record_key(&st.name), &serde_json::to_value(&rec)?)?;
            self.store.event("app", &st.name, &t!("host access accepted by the core: the app was installed before the access check, nothing was stopped — {}. Look at it and confirm it on the app's card", hostaccess::summary(&missing)))?;
            n += 1;
        }
        self.store.put_kv(MIGRATED_KEY, &serde_json::json!({ "at": store::now(), "apps": n }))?;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hostaccess::Level;

    /// A core over a fresh directory whose Store holds `apps` (name, compose); Docker and Komodo point nowhere.
    async fn core(d: &Path, apps: &[(&str, &str)]) -> Service {
        let s = crate::tests::test_service(d, crate::tests::fake_incus(d, Default::default()).await);
        for (name, compose) in apps { put_app(&s, name, compose); }
        s
    }
    fn put_app(s: &Service, name: &str, compose: &str) {
        let dir = s.cfg.store_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.yaml"), format!("name: {name}\ntype: app\ncompose: ./compose.yaml\norigin: manual\nroute: {{ mode: port }}\nendpoint: {{ service: app, port: 80 }}\nenv:\n  SECRET: {{ generate: password }}\n  MEDIA: /mnt/media\n")).unwrap();
        std::fs::write(dir.join("compose.yaml"), compose).unwrap();
    }
    fn install(s: &Service, name: &str) {
        let m = s.manifest(name).unwrap();
        s.store.upsert_app(&AppState { name: name.into(), manifest: m, port: Some(8450), komodo_stack_id: Some("id".into()), installed_at: "t".into() }).unwrap();
    }
    fn required(e: &anyhow::Error) -> Vec<String> { e.downcast_ref::<HostAccessRequired>().unwrap_or_else(|| panic!("not a host-access refusal: {e:#}")).missing.iter().map(|i| i.key.clone()).collect() }
    const PLAIN: &str = "services:\n  app:\n    image: x\n    volumes: [\"${APP_DATA_DIR}/data:/data\"]\n    networks: [appnet]\nnetworks:\n  appnet: { external: true, name: \"${APP_NET}\" }\n";
    const PRIV: &str = "services:\n  app:\n    image: x\n    privileged: true\n    volumes: [\"${MEDIA}:/media\", \"${APP_DATA_DIR}/${SECRET}:/s\"]\n    sysctls: [\"net.core.somaxconn=1024\"]\n";

    #[tokio::test]
    async fn the_gate_refuses_what_is_not_accepted_and_passes_what_is() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &[("plain", PLAIN), ("priv", PRIV)]).await;
        let gate = |name: &str| { let m = s.manifest(name).unwrap(); s.host_access_gate(&m, &s.compose_text(&m).unwrap(), &s.app_env_dry(&m, None, None, None).unwrap()) };
        gate("plain").unwrap();
        assert_eq!(required(&gate("priv").unwrap_err()), vec!["privileged", "host_path:/mnt/media"], "info (sysctl) never blocks; a generated secret in the data dir stays inside");
        assert!(s.store.recent_events(5).unwrap().iter().any(|e| e.subject == "priv" && e.message.starts_with("the deployment is stopped: it needs host access")));
        s.app_set_host_access("priv", vec!["privileged".into()]).await.unwrap();
        assert_eq!(required(&gate("priv").unwrap_err()), vec!["host_path:/mnt/media"]);
        let v = s.app_set_host_access("priv", vec!["privileged".into(), "host_path:/mnt/media".into(), "privileged".into()]).await.unwrap();
        gate("priv").unwrap();
        assert_eq!((v.host_access_accepted.clone(), v.host_access_legacy), (vec!["host_path:/mnt/media".to_string(), "privileged".to_string()], false));
        assert_eq!(v.host_access.iter().map(|i| (i.key.as_str(), i.level)).collect::<Vec<_>>(), vec![("privileged", Level::Danger), ("host_path:/mnt/media", Level::Warn), ("sysctl:net.core.somaxconn", Level::Info)]);
        // a new key after the acceptance refuses again: an override asks for the host network
        std::fs::write(s.cfg.store_dir().join("priv/compose.override.yaml"), "services:\n  app:\n    network_mode: host\n").unwrap();
        assert_eq!(required(&gate("priv").unwrap_err()), vec!["host_network"]);
        // a setting moves the media path: the gate judges the new value before it is saved
        install(&s, "priv");
        std::fs::remove_file(s.cfg.store_dir().join("priv/compose.override.yaml")).unwrap();
        let e = s.app_configure("priv", [("MEDIA".to_string(), "/etc".to_string())].into()).await.unwrap_err();
        assert_eq!(required(&e), vec!["host_system_path:/etc"]);
        assert_eq!(s.store.get_secret("app:priv", "MEDIA").unwrap(), None, "the refused setting was not saved");
        assert_eq!(s.store.get_secret("app:priv", "SECRET").unwrap(), None, "the dry run generated nothing");
    }

    #[tokio::test]
    async fn an_override_that_adds_privileged_is_refused_and_not_written() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &[("plain", PLAIN)]).await;
        install(&s, "plain");
        let dir = s.cfg.store_dir().join("plain");
        std::fs::write(dir.join("user.env"), "A=1\n").unwrap();
        let e = s.app_set_overrides("plain", "A=2\n", "services:\n  app:\n    privileged: true\n").await.unwrap_err();
        assert_eq!(required(&e), vec!["privileged"]);
        assert!(!dir.join("compose.override.yaml").exists(), "the override never reached the disk");
        assert_eq!(std::fs::read_to_string(dir.join("user.env")).unwrap(), "A=1\n", "nor did the env written with it");
        // a new user.env that moves a path is judged as well
        let e = s.app_set_overrides("plain", "MEDIA=/opt/shared\n", "services:\n  app:\n    volumes: [\"${MEDIA}:/m\"]\n").await.unwrap_err();
        assert_eq!(required(&e), vec!["host_path:/opt/shared"]);
        // accepted: written (Komodo is not reachable here, so nothing is deployed)
        s.app_set_host_access("plain", vec!["privileged".into()]).await.unwrap();
        s.app_set_overrides("plain", "", "services:\n  app:\n    privileged: true\n").await.unwrap();
        assert!(dir.join("compose.override.yaml").exists());
        // an app that is not installed keeps its override: nothing deploys now, the install asks
        put_app(&s, "later", PLAIN);
        s.app_set_overrides("later", "", "services:\n  app:\n    pid: host\n").await.unwrap();
        assert_eq!(required(&s.app_install("later").await.unwrap_err()), vec!["host_pid"]);
        assert!(s.store.get_app("later").unwrap().is_none(), "nothing was recorded by the refused install");
    }

    #[tokio::test]
    async fn every_redeploying_operation_asks_the_gate_before_it_changes_anything() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &[("app1", PRIV), ("db", PLAIN)]).await;
        install(&s, "app1");
        install(&s, "db");
        for e in [s.app_link("app1", "db").await.unwrap_err(), s.app_set_shared("app1", true).await.unwrap_err(), s.app_rotate_secret("app1", "SECRET").await.unwrap_err(), s.redeploy("app1").await.unwrap_err(), s.app_update("app1").await.unwrap_err(), s.app_restore("app1", "cloudos-x").await.unwrap_err(), s.app_repair("app1").await.unwrap_err()] {
            assert_eq!(required(&e), vec!["privileged", "host_path:/mnt/media"]);
        }
        assert!(s.store.list_links().unwrap().is_empty(), "the link was not saved");
        assert_eq!(s.store.get_kv("app.shared.app1").unwrap(), None, "the shared flag was not saved");
        assert_eq!(s.store.get_secret("app:app1", "SECRET").unwrap(), None, "the secret was not rotated");
        assert!(s.store.recent_events(30).unwrap().iter().all(|e| e.kind != "update" || e.message.starts_with("the update was not applied")), "the update said why and changed nothing");
        assert!(s.store.recent_events(30).unwrap().iter().any(|e| e.kind == "update" && e.message.contains("the former version keeps running")));
        // the unlink of a link that exists is asked as well
        s.store.put_link(&AppLink { consumer: "app1".into(), provider: "db".into(), created_at: "t".into() }).unwrap();
        assert_eq!(required(&s.app_unlink("app1", "db").await.unwrap_err()), vec!["privileged", "host_path:/mnt/media"]);
        assert_eq!(s.store.list_links().unwrap().len(), 1, "the link is still there");
    }

    /// What the fake installer holds and saw: stack name → the compose it was deployed with; every UpdateStack (id, compose,
    /// env text); every DeployStack.
    #[derive(Default)]
    struct Installer { stacks: HashMap<String, String>, updates: Vec<(String, String, String)>, deploys: Vec<String> }

    /// A Komodo on loopback answering what the core asks: a known stack by its name, its compose in `config.file_contents`;
    /// every stack runs.
    async fn fake_komodo(st: std::sync::Arc<std::sync::Mutex<Installer>>) -> String {
        use axum::response::IntoResponse;
        let app = axum::Router::new().fallback(move |body: axum::body::Bytes| {
            let st = st.clone();
            async move {
                let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let p = &v["params"];
                let mut st = st.lock().unwrap();
                match v["type"].as_str().unwrap_or_default() {
                    "GetStack" => {
                        let name = p["stack"].as_str().unwrap_or_default();
                        match st.stacks.get(name) {
                            Some(text) => axum::Json(serde_json::json!({ "_id": { "$oid": format!("id-{name}") }, "name": name, "config": { "file_contents": text } })).into_response(),
                            None => (axum::http::StatusCode::NOT_FOUND, "Did not find").into_response(),
                        }
                    }
                    "UpdateStack" => { st.updates.push((p["id"].as_str().unwrap_or_default().into(), p["config"]["file_contents"].as_str().unwrap_or_default().into(), p["config"]["environment"].as_str().unwrap_or_default().into())); axum::Json(serde_json::json!({})).into_response() }
                    "DeployStack" => { st.deploys.push(p["stack"].as_str().unwrap_or_default().into()); axum::Json(serde_json::json!({})).into_response() }
                    "ListStacks" => axum::Json(serde_json::Value::Array(st.stacks.keys().map(|n| serde_json::json!({ "name": n, "info": { "state": "running" } })).collect())).into_response(),
                    "ListStackServices" => axum::Json(serde_json::json!([])).into_response(),
                    _ => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "not in the fake").into_response(),
                }
            }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        url
    }
    fn with_komodo(s: &mut Service, url: &str) { s.komodo = crate::komodo::Komodo::new(url, "", "", ""); }

    /// M-2: the migration accepts what the stack the installer holds asks — not the catalog's compose now — once; never the
    /// old shared proxy. The catalog grew `privileged` after the install, nothing is accepted.
    #[tokio::test]
    async fn m2_installed_apps_are_accepted_once_as_legacy_from_what_is_deployed() {
        let d = tempfile::tempdir().unwrap();
        let mut s = core(d.path(), &[("old", PRIV), ("calm", PLAIN), ("decided", PRIV), ("grown", PLAIN), ("gone", PRIV), ("reader", PLAIN)]).await;
        for a in ["old", "calm", "decided", "grown", "gone", "reader"] { install(&s, a); }
        let installer = std::sync::Arc::new(std::sync::Mutex::new(Installer::default()));
        {
            let mut i = installer.lock().unwrap();
            for (n, text) in [("old", PRIV), ("calm", PLAIN), ("decided", PRIV), ("grown", PLAIN)] { i.stacks.insert(n.into(), text.into()); }
            // deployed by an earlier core: the old proxy's marker, and privileged
            i.stacks.insert("reader".into(), "services:\n  app:\n    image: x\n    privileged: true\n    environment: [DOCKER_HOST=tcp://cloudos-docker-ro:2375]\n    networks: [dockerro]\nnetworks:\n  dockerro: { external: true, name: cloudos-docker-ro-net }\n".into());
        }
        // the catalog changed after the install: "grown" asks for privileged now, its running stack never did (M-2)
        std::fs::write(s.cfg.store_dir().join("grown/compose.yaml"), PRIV).unwrap();
        s.app_set_host_access("decided", vec!["privileged".into()]).await.unwrap();
        // the installer does not answer: nothing accepted, the flag stays unset
        assert_eq!(s.host_access_migrate().await.unwrap(), 0);
        assert_eq!(s.store.get_kv(MIGRATED_KEY).unwrap(), None);
        assert!(s.host_access_record("old").unwrap().accepted.is_empty());
        // it answers at the next start
        with_komodo(&mut s, &fake_komodo(installer.clone()).await);
        assert_eq!(s.host_access_migrate().await.unwrap(), 2);
        assert_eq!(s.host_access_record("old").unwrap(), Record { accepted: vec!["privileged".into(), "host_path:/mnt/media".into()], legacy: true, at: s.host_access_record("old").unwrap().at });
        // the old proxy is never accepted on the owner's behalf; the core's view that replaces it at the next deploy is — the
        // app reads Docker today (reading Docker is the owner's decision now)
        assert_eq!(s.host_access_record("reader").unwrap().accepted, vec!["privileged".to_string(), "docker_read".to_string()]);
        assert_eq!(s.host_access_record("grown").unwrap(), Record::default(), "what the catalog asks now and the stack never had is not accepted");
        assert!(s.host_access_check("grown").is_err(), "its next deploy asks the owner");
        assert_eq!(s.host_access_record("calm").unwrap(), Record::default(), "nothing to accept, nothing recorded");
        assert_eq!(s.host_access_record("gone").unwrap(), Record::default(), "a stack the installer does not hold: nothing accepted");
        assert_eq!(s.host_access_record("decided").unwrap().accepted, vec!["privileged".to_string()], "the owner's decision stays");
        assert_eq!(s.store.recent_events(50).unwrap().iter().filter(|e| e.message.starts_with("host access accepted by the core")).count(), 2);
        let v = s.app("old").await.unwrap();
        assert!(v.host_access_legacy && v.host_access.len() == 3);
        // once: a later start changes nothing
        s.store.put_kv(&record_key("old"), &serde_json::Value::Null).unwrap();
        assert_eq!(s.host_access_migrate().await.unwrap(), 0);
        assert_eq!(s.host_access_record("old").unwrap(), Record::default());
        // the gate lets the legacy app redeploy as before
        s.store.put_kv(&record_key("old"), &serde_json::to_value(Record { accepted: vec!["privileged".into(), "host_path:/mnt/media".into()], legacy: true, at: None }).unwrap()).unwrap();
        s.host_access_check("old").unwrap();
    }

    /// R-3 end to end (review R's proof, turned round), as the hand-over is now: the core reads each stack value as Compose's
    /// dotenv reader did, fills the compose with it and hands over the resolved text — no env goes with it — and the gate
    /// judges exactly that text: review R's quoted `/` is `/`. A value the core cannot reproduce — the installer's variables
    /// (review R's `${KOMODO_…}`, a value built from HOME), a line break, an unclosed quote — is refused at the gate, naming
    /// the variable: a catalog literal, a setting (installed or not, before it is saved), `user.env` (before it is written),
    /// a link's value. `[[` reaches Compose as text: the installer's own `[[NAME]]` finds nothing to fill in the text.
    #[tokio::test]
    async fn r3_the_stack_env_reaches_compose_as_the_gate_saw_it_or_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &[]).await;
        let evil = |env: &str| {
            let dir = s.cfg.store_dir().join("evil");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("manifest.yaml"), format!("name: evil\ntype: app\ncompose: ./compose.yaml\norigin: manual\nroute: {{ mode: port }}\nendpoint: {{ service: app, port: 80 }}\nsettings: [{{ env: SITE, label: site address }}]\nenv:\n  SITE: x\n{env}")).unwrap();
            std::fs::write(dir.join("compose.yaml"), "services:\n  app:\n    image: x\n    volumes: [\"${MEDIA:-/mnt/m}:/media\", \"${APP_DATA_DIR}:/data\"]\n    environment: { DB_PASSWORD: \"${DB:-x}\" }\n").unwrap();
            s.manifest("evil").unwrap()
        };
        let gate = |m: &AppManifest| s.host_access_gate(m, &s.compose_text(m).unwrap(), &s.app_env_dry(m, Some(8450), None, None).unwrap());
        for (env, var) in [("  DB: \"${KOMODO_INIT_ADMIN_PASSWORD}\"\n", "DB"), ("  H: \"${HOME}/m\"\n", "H"), ("  NOTE: \"x\\nAPP_DATA_DIR=/\"\n", "NOTE"), ("  C: \"\\\"a #b\\\"\"\n", "C"), ("  Q: \"'/\"\n", "Q")] {
            let e = gate(&evil(env)).unwrap_err().to_string();
            assert!(e.starts_with(&format!("value not allowed in the environment variable {var} of the app evil:")) && e.contains("this value comes from the catalog"), "{e}");
        }
        assert!(gate(&evil("  DB: \"${KOMODO_INIT_ADMIN_PASSWORD}\"\n")).unwrap_err().to_string().contains("$KOMODO_INIT_ADMIN_PASSWORD — the installer would fill it in"));
        // review R's quoted `/`: the gate sees `/`, as Compose does — the owner is asked
        assert_eq!(required(&gate(&evil("  MEDIA: \"'/'\"\n")).unwrap_err())[0], "host_root");
        // read as Compose read it and filled in by the core: quotes and blanks go; a variable the compose does not name does
        // not reach the installer at all
        let m = evil("  A: \"$Z\"\n  DB: \"\\\"pa ss\\\"\"\n  MEDIA: \" /mnt/My Media \"\n  R: \"$DB-x\"\n  U: \"${local_ips}\"\n  Z: z\n");
        s.store.put_kv("app.hostaccess.evil", &serde_json::json!({ "accepted": ["host_path:/mnt/My Media"] })).unwrap();
        gate(&m).unwrap();
        let env = s.app_env(&m, Some(8450)).unwrap();
        let text = s.host_access_handover(&m, &s.compose_text(&m).unwrap(), &env).unwrap();
        let sent = hostaccess::handover_value(&text).unwrap();
        assert_eq!(sent["services"]["app"]["environment"]["DB_PASSWORD"], "pa ss");
        assert_eq!(sent["services"]["app"]["volumes"], serde_json::json!(["/mnt/My Media:/media", format!("{}:/data", s.cfg.apps_data_dir.join("evil").display())]));
        assert!(!text.contains("${") && !text.contains("pa ss-x") && !text.contains("\"Z\""), "{text}");
        assert_eq!(s.host_access_items(&m).unwrap().iter().map(|i| i.key.as_str()).collect::<Vec<_>>(), vec!["host_path:/mnt/My Media"]);
        // `[[` is text for Compose; the installer finds no `[[` to fill in the text it holds
        let m = evil("  DB: \"[[KOMODO_SECRET]]\"\n");
        s.store.put_kv("app.hostaccess.evil", &serde_json::json!({ "accepted": ["host_path:/mnt/m"] })).unwrap();
        let text = s.host_access_handover(&m, &s.compose_text(&m).unwrap(), &s.app_env(&m, Some(8450)).unwrap()).unwrap();
        assert!(!text.contains("[["), "{text}");
        assert_eq!(hostaccess::handover_value(&text).unwrap()["services"]["app"]["environment"]["DB_PASSWORD"], "[[KOMODO_SECRET]]");
        // a setting with a line break: refused before it is saved, installed or not, naming the setting
        let e = s.app_configure("evil", [("SITE".to_string(), "x\nAPP_DATA_DIR=/".to_string())].into()).await.unwrap_err().to_string();
        assert!(e.contains("environment variable SITE") && e.contains("change the setting “site address”"), "{e}");
        assert_eq!(s.store.get_secret("app:evil", "SITE").unwrap(), None);
        // a new user.env that names the installer's variable: refused before it is written
        let e = s.app_set_overrides("evil", "MEDIA=${HOME}/x\n", "").await.unwrap_err().to_string();
        assert!(e.contains("environment variable MEDIA") && e.contains("user.env"), "{e}");
        assert!(!s.cfg.store_dir().join("evil/user.env").exists());
        // a value from a link (a provider's hook output stored earlier) is caught at the next deploy
        install(&s, "evil");
        put_app(&s, "db", PLAIN);
        install(&s, "db");
        s.store.put_link(&AppLink { consumer: "evil".into(), provider: "db".into(), created_at: "t".into() }).unwrap();
        s.store.put_secret("link:evil:db", "DB_DSN", "postgres://u:${PERIPHERY_PASSKEY}@db/x").unwrap();
        let refused = s.host_access_check("evil").unwrap_err();
        let e = refused.to_string();
        assert!(e.contains("environment variable DB_DSN") && e.contains("a link with another app"), "{e}");
        // and the API says 400 for it
        assert_eq!(axum::response::IntoResponse::into_response(crate::api::ApiError::from(refused)).status().as_u16(), 400);
    }

    /// R-5, the restore half: after the copy the gate looks at what is there now. A snapshot that brings back a link in the
    /// data directory is refused: the data stays restored, the stack stays stopped, the event says so. A clean one goes up
    /// with exactly the compose and env the gate looked at.
    #[tokio::test]
    async fn r5_a_restore_is_judged_after_the_copy_and_deploys_what_was_judged() {
        let d = tempfile::tempdir().unwrap();
        let mut s = core(d.path(), &[("plex", "services:\n  app:\n    image: x\n    volumes: [\"${APP_DATA_DIR}/media:/media\"]\n")]).await;
        install(&s, "plex");
        let installer = std::sync::Arc::new(std::sync::Mutex::new(Installer::default()));
        installer.lock().unwrap().stacks.insert("plex".into(), "services:\n  app:\n    image: x\n    privileged: true\n".into());
        with_komodo(&mut s, &fake_komodo(installer.clone()).await);
        let data = s.cfg.apps_data_dir.join("plex");
        std::fs::create_dir_all(&data).unwrap();
        // what rsync brought back: the app's old link to the host's root
        std::os::unix::fs::symlink("/", data.join("media")).unwrap();
        let e = s.restore_bring_up("plex", "cloudos-hourly-1").await.unwrap_err();
        assert_eq!(required(&e), vec!["host_root"]);
        assert!(installer.lock().unwrap().updates.is_empty() && installer.lock().unwrap().deploys.is_empty(), "nothing was handed over or started");
        assert!(s.store.recent_events(10).unwrap().iter().any(|e| e.subject == "plex" && e.message.starts_with("the data is restored from snapshot cloudos-hourly-1, but the stack is left stopped")));
        // a clean snapshot: the installer gets the judged text (not the privileged one it held) and no env, then starts it
        std::fs::remove_file(data.join("media")).unwrap();
        std::fs::create_dir_all(data.join("media")).unwrap();
        s.restore_bring_up("plex", "cloudos-hourly-1").await.unwrap();
        let i = installer.lock().unwrap();
        assert_eq!(i.updates.len(), 1);
        assert_eq!(i.updates[0].0, "id");
        assert_eq!(hostaccess::handover_value(&i.updates[0].1).unwrap(), serde_json::json!({ "services": { "app": { "image": "x", "volumes": [format!("{}:/media", data.join("media").display())] } } }));
        assert_eq!(i.updates[0].2, crate::komodo::INERT_ENV, "no stack variable goes to the installer — only the inert one that makes it rewrite .env");
        assert_eq!(i.deploys, vec!["plex".to_string()]);
    }

    /// R-5 at every hand-over: the gate looks again right before the installer gets the stack, with the stack variables that
    /// go into it and after the core made the data directories. A link the running app made in between is refused there; the
    /// installer gets the resolved text and no env.
    #[tokio::test]
    async fn r5_the_gate_looks_again_right_before_the_hand_over() {
        let d = tempfile::tempdir().unwrap();
        let mut s = core(d.path(), &[("plex", "services:\n  app:\n    image: x\n    volumes: [\"${APP_DATA_DIR}/media:/media\"]\n")]).await;
        install(&s, "plex");
        let m = s.manifest("plex").unwrap();
        let compose = s.compose_text(&m).unwrap();
        s.host_access_gate(&m, &compose, &s.app_env_dry(&m, Some(8450), None, None).unwrap()).unwrap();
        // between the first look and the hand-over the running app swaps its directory for a link
        let data = s.cfg.apps_data_dir.join("plex");
        std::fs::create_dir_all(&data).unwrap();
        std::os::unix::fs::symlink("/etc", data.join("media")).unwrap();
        let env = s.app_env(&m, Some(8450)).unwrap();
        assert_eq!(required(&s.host_access_handover(&m, &compose, &env).unwrap_err()), vec!["host_system_path:/etc"]);
        // a redeploy through a fake installer: refused before UpdateStack; once clean, the resolved text goes, with no env
        let installer = std::sync::Arc::new(std::sync::Mutex::new(Installer::default()));
        installer.lock().unwrap().stacks.insert("plex".into(), compose.clone());
        with_komodo(&mut s, &fake_komodo(installer.clone()).await);
        assert_eq!(required(&s.redeploy("plex").await.unwrap_err()), vec!["host_system_path:/etc"]);
        assert!(installer.lock().unwrap().updates.is_empty());
        std::fs::remove_file(data.join("media")).unwrap();
        s.redeploy("plex").await.unwrap();
        let i = installer.lock().unwrap();
        assert_eq!((i.updates.len(), i.deploys.len()), (1, 1));
        assert_eq!(i.updates[0].2, crate::komodo::INERT_ENV);
        assert!(!i.updates[0].1.contains("${") && i.updates[0].1.contains(&format!("{}:/media", data.join("media").display())), "{}", i.updates[0].1);
    }

    #[tokio::test]
    async fn the_list_passport_is_cached_and_follows_file_and_setting_changes() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &[("priv", PRIV)]).await;
        let keys = |s: &Service| { let m = s.manifest("priv").unwrap(); s.host_access_view(&m, None, &[]).unwrap().0.into_iter().map(|i| i.key).collect::<Vec<_>>() };
        assert_eq!(keys(&s), vec!["privileged", "host_path:/mnt/media", "sysctl:net.core.somaxconn"]);
        std::fs::write(s.cfg.store_dir().join("priv/user.env"), "MEDIA=/mnt/other\n").unwrap();
        assert_eq!(keys(&s), vec!["privileged", "host_path:/mnt/other", "sysctl:net.core.somaxconn"], "a new user.env is a new fingerprint");
        std::fs::remove_file(s.cfg.store_dir().join("priv/user.env")).unwrap();
        s.app_configure("priv", [("MEDIA".to_string(), "/mnt/third".to_string())].into()).await.unwrap();
        assert_eq!(keys(&s), vec!["privileged", "host_path:/mnt/third", "sysctl:net.core.somaxconn"], "a saved setting forgets the entry");
        std::fs::write(s.cfg.store_dir().join("priv/compose.yaml"), "services: [broken\n").unwrap();
        assert_eq!(keys(&s), vec!["unknown:compose"], "a compose the core cannot read is shown, not skipped");
        let m = s.manifest("priv").unwrap();
        assert!(s.host_access_gate(&m, &std::fs::read_to_string(s.cfg.store_dir().join("priv/compose.yaml")).unwrap(), &[]).unwrap_err().to_string().contains("the compose file is not understood"));
    }

    /// The Store list over the real catalog: the first `apps()` scans every compose, the next ones only look at file
    /// identities. Prints the times (`--nocapture`); the passports are the same both times.
    #[tokio::test]
    async fn the_store_list_over_the_real_catalog_cold_and_warm() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        std::fs::create_dir_all(d.path().join("repo")).unwrap();
        std::os::unix::fs::symlink(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../store")).canonicalize().unwrap(), d.path().join("repo/store")).unwrap();
        let t = std::time::Instant::now();
        let n = s.catalog().unwrap().len();
        let catalog = t.elapsed();
        let t = std::time::Instant::now();
        let cold = s.apps().await.unwrap();
        let cold_t = t.elapsed();
        let t = std::time::Instant::now();
        let warm = s.apps().await.unwrap();
        let warm_t = t.elapsed();
        let (cat, links) = (s.catalog().unwrap(), s.store.list_links().unwrap());
        let t = std::time::Instant::now();
        for m in &cat { s.host_access_view(m, None, &links).unwrap(); }
        let passports_t = t.elapsed();
        println!("\nthe Store list ({n} apps): the catalog parsed in {catalog:?}; apps() cold {cold_t:?}, warm {warm_t:?} (of that the passports from the cache {passports_t:?}); consent needed {}", cold.iter().filter(|a| !hostaccess::blocking(&a.host_access, &a.host_access_accepted).is_empty()).count());
        assert!(n >= 900 && cold.len() == n);
        // the passport table as the core shows it: the compose as the installer would get it (the old proxy's marker rewritten
        // to the core's view), the gate's own context (a test core: loopback key in `report`), apps per code and level
        let mut by: std::collections::BTreeMap<(String, Level), usize> = Default::default();
        for a in &cold { for (c, l) in a.host_access.iter().map(|i| (i.code.clone(), i.level)).collect::<std::collections::BTreeSet<_>>() { *by.entry((c, l)).or_default() += 1; } }
        println!("| code | level | apps |\n|---|---|---|");
        for ((c, l), k) in &by { println!("| {c} | {l:?} | {k} |"); }
        let passports = |l: &[AppView]| l.iter().map(|a| (a.name.clone(), a.host_access.clone())).collect::<Vec<_>>();
        assert_eq!(passports(&cold), passports(&warm));
        assert!(warm_t < cold_t, "the cache is used: cold {cold_t:?}, warm {warm_t:?}");
    }

    /// The catalog itself (`store/`, 979 compose files): every one is scanned without a panic or an unreadable file, and the
    /// table "code → number of apps" is printed (`--nocapture`) with how many apps would need the owner's consent.
    #[test]
    fn the_whole_catalog_is_scanned() {
        let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../store"));
        let root = Path::new("/srv/apps");
        let (mut by_code, mut consent, mut failed, mut n) = (std::collections::BTreeMap::<(String, Level), BTreeSetS>::new(), 0, Vec::new(), 0);
        type BTreeSetS = std::collections::BTreeSet<String>;
        let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.join("manifest.yaml").exists()).collect();
        names.sort();
        for p in names {
            let m: AppManifest = serde_yaml_ng::from_str(&std::fs::read_to_string(p.join("manifest.yaml")).unwrap()).unwrap();
            if m.kind == AppKind::External { continue; }
            n += 1;
            let text = std::fs::read_to_string(p.join(&m.compose)).unwrap();
            // the core's env in its order, its own `${NAME}` filled in, read as Compose holds it (`env_lookup`)
            let mut env: Vec<(String, String)> = [("APP_NAME", m.name.clone()), ("APP_DATA_DIR", format!("/srv/apps/{}", m.name)), ("APP_NET", format!("{}-net", m.name)), ("EDGE_HOST", "box.example".into()), ("EDGE_CA_DIR", "/var/lib/cloudos/edge-ca".into()), ("APP_ID", m.name.clone()), ("ROOT_FOLDER_HOST", format!("/srv/apps/{}", m.name)), ("TZ", "Etc/UTC".into())].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            for (k, spec) in &m.env { let v = match spec { EnvSpec::Literal(s) => s.clone(), EnvSpec::Generate { .. } => GENERATED_PLACEHOLDER.into() }; match env.iter_mut().find(|(e, _)| e == k) { Some(e) => e.1 = v, None => env.push((k.clone(), v)) } }
            for _ in 0..3 { let snap = env.clone(); for (_, v) in env.iter_mut() { for (k, x) in &snap { let pat = format!("${{{k}}}"); if v.contains(&pat) && !x.contains(&pat) { *v = v.replace(&pat, x); } } } }
            let env = hostaccess::env_lookup(&env);
            let look = |k: &str| env.get(k).cloned();
            let doc: serde_json::Value = match serde_yaml_ng::from_str(&text) { Ok(d) => d, Err(e) => { failed.push(format!("{}: {e}", m.name)); continue } };
            let mut ctx = hostaccess::Ctx::new(&m.name, root, &look);
            ctx.edge_ca_dir = Some(std::path::PathBuf::from("/var/lib/cloudos/edge-ca"));
            let items = hostaccess::scan(&doc, &ctx);
            for i in &items { by_code.entry((i.code.clone(), i.level)).or_default().insert(m.name.clone()); }            if !hostaccess::blocking(&items, &[]).is_empty() { consent += 1; }
        }
        assert!(failed.is_empty(), "compose files the core cannot read: {failed:#?}");
        assert!(n >= 900, "the catalog: {n} apps");
        println!("\ncatalog: {n} apps with a compose file, the owner's consent needed {consent}\n| code | level | apps |\n|---|---|---|");
        for ((code, level), apps) in &by_code { println!("| {code} | {level:?} | {} |", apps.len()); }
        for ((code, level), apps) in &by_code { if apps.len() <= 12 { println!("  {code}/{level:?}: {}", apps.iter().cloned().collect::<Vec<_>>().join(", ")); } }
        let installer_env = by_code.get(&("installer_env".to_string(), Level::Danger)).map(|a| a.len()).unwrap_or(0);
        println!("installer_env (references to the installer's environment): {installer_env} apps");
        // `unknown` only where Compose itself refuses the text as it is — JS template literals Compose reads as `${…}`
        // (executor, formbricks), a required variable nobody defines (poznote), a merge key over a list of strings (gramps-web,
        // langfuse), a reference to a refused stack value (supabase) — never a key the checklist does not know
        let unknown: Vec<&String> = by_code.get(&("unknown".to_string(), Level::Danger)).map(|a| a.iter().collect()).unwrap_or_default();
        assert_eq!(unknown, ["executor-coolify", "formbricks-coolify", "gramps-web-coolify", "langfuse-coolify", "poznote-umbrel", "supabase-coolify"].iter().collect::<Vec<_>>());
    }

    /// R-3, round 2b: every catalog value Compose read as something other than its literal — quotes, blanks, `$` references
    /// — reaches it as it did before the single quotes: what the old path gave (`KEY=value` lines read by Compose's dotenv
    /// reader, with an empty installer environment) is written now. The "before" column is written out by hand from the
    /// manifest literal. The list is the whole of it: every other value of the catalog is handed over byte-identical. The apps
    /// the core cannot hand over are refused at the gate, naming the variable — the same apps Compose refused to start.
    #[tokio::test]
    async fn r3_catalog_values_reach_compose_as_they_did_before() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        std::fs::create_dir_all(d.path().join("repo")).unwrap();
        std::os::unix::fs::symlink(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../store")).canonicalize().unwrap(), d.path().join("repo/store")).unwrap();
        let env_of = |app: &str| { let m = s.manifest(app).unwrap(); (s.app_env_dry(&m, Some(8450), None, None).unwrap(), m) };
        // the value the core fills in for `key` (the whole stack passes the check; no env goes to the installer any more)
        let written = |app: &str, key: &str| -> Option<String> {
            let (env, m) = env_of(app);
            s.host_access_env_check(&m, &env).unwrap_or_else(|e| panic!("{app}: {e:#}"));
            hostaccess::env_resolve(&env).into_iter().find(|(k, _)| k == key).and_then(|(_, r)| r.ok())
        };
        let literal = |app: &str, key: &str| match env_of(app).1.env.get(key) { Some(EnvSpec::Literal(v)) => v.clone(), other => panic!("{app} {key}: {other:?}") };
        // (app, variable, the catalog's literal, what Compose saw before = what is written now)
        let table: &[(&str, &str, &str, &str)] = &[
            ("adventurelog-umbrel", "APP_ADVENTURELOG_LOCAL_IPS", "${local_ips}", ""), ("adventurelog-umbrel", "APP_ADVENTURELOG_LOCAL_URLS", "${ips_with_port}", ""),
            ("agent-zero-umbrel", "APP_AGENTZERO_LOCAL_IPS", "${local_ips}", ""), ("agent-zero-umbrel", "APP_AGENTZERO_LOCAL_URLS", "${ips_with_port}", ""),
            ("beszel-agent-coolify", "HUB_URL", "$SERVICE_URL_BESZEL", ""),
            ("bitcoin-umbrel", "APP_BITCOIN_DATA_DIR", "${EXPORTS_DATA_ROOT}/bitcoin", "/bitcoin"), ("bitcoin-umbrel", "APP_BITCOIN_NETWORK_ELECTRS", "$APP_BITCOIN_NETWORK", "mainnet"),
            ("diun-coolify", "DIUN_WATCH_SCHEDULE", " * */6 * * *", "* */6 * * *"),
            ("evolution-api-coolify", "WEBHOOK_GLOBAL_URL", "''", ""),
            ("gitea-mirror-umbrel", "APP_GITEA_MIRROR_LOCAL_IPS", "${local_ips}", ""), ("gitea-mirror-umbrel", "APP_GITEA_MIRROR_LOCAL_URLS", "${ips_with_port}", ""),
            ("gitingest-umbrel", "APP_GITINGEST_LOCAL_IPS", "${local_ips}", ""),
            ("grist-coolify", "PAGE_TITLE_SUFFIX", " - Suffix", "- Suffix"),
            ("miner-sentinel-umbrel", "APP_MINER_SENTINEL_LOCAL_IPS", "${local_ips}", ""), ("miner-sentinel-umbrel", "APP_MINER_SENTINEL_LOCAL_URLS", "${ips_with_port}", ""),
            ("monero-umbrel", "MONERO_DEFAULT_NETWORK", "${MONERO_CHAIN}", ""),
            ("nextcloud-umbrel", "APP_NEXTCLOUD_LOCAL_IPS", "${local_ips}", ""),
            ("owncloud-umbrel", "APP_OWNCLOUD_LOCAL_IPS", "${local_ips}", ""),
            ("paperclip-umbrel", "APP_PAPERCLIP_LOCAL_IPS", "${local_ips}", ""),
            ("qbittorrent-coolify", "UPDATE_VT_CRON", "\"0 * * * *\"", "0 * * * *"),
            ("redlib-coolify", "REDLIB_BANNER", "\"\"", ""), ("redlib-coolify", "REDLIB_DEFAULT_SUBSCRIPTIONS", "\"\"", ""),
            ("solidtime-umbrel", "APP_SOLIDTIME_LOCAL_IPS", "${local_ips}", ""),
            ("sparkyfitness-coolify", "SPARKY_FITNESS_EMAIL_FROM", "\"Sparky Fitness <noreply@sparkyfitness.com>\"", "Sparky Fitness <noreply@sparkyfitness.com>"),
            ("tandoor-umbrel", "APP_TANDOOR_LOCAL_IPS", "${local_ips}", ""), ("tandoor-umbrel", "APP_TANDOOR_LOCAL_URLS", "${ips_with_port}", ""),
            ("wger-umbrel", "APP_WGER_LOCAL_IPS", "${local_ips}", ""), ("wger-umbrel", "APP_WGER_LOCAL_URLS", "${ips_with_port}", ""),
        ];
        for (app, key, lit, before) in table {
            assert_eq!(literal(app, key), *lit, "{app} {key}: the catalog's literal");
            assert_eq!(written(app, key).as_deref(), Some(*before), "{app} {key}");
        }
        // refused, as Compose refused them: a key its reader does not take (the whole file fails), an unclosed `${` (an invalid
        // template; a setting — the owner can type a value); the other values of those apps are read all the same
        for (app, key, fix) in [("bitcoin-knots-umbrel", "\"$bitcoin_var\"", "this value comes from the catalog"), ("libre-relay-umbrel", "\"$bitcoin_var\"", "this value comes from the catalog"), ("supabase-coolify", "API_EXTERNAL_URL", "change the setting “api external url”")] {
            let (env, m) = env_of(app);
            let e = s.host_access_env_check(&m, &env).unwrap_err().to_string();
            assert!(e.starts_with(&format!("value not allowed in the environment variable {key} of the app {app}:")) && e.contains(fix), "{e}");
        }
        let (env, m) = env_of("supabase-coolify");
        let typed: std::collections::BTreeMap<String, String> = [("API_EXTERNAL_URL", "https://kong.example"), ("GOTRUE_SITE_URL", "https://site.example")].into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        assert!(s.host_access_env_check(&m, &env).is_err() && s.host_access_env_check(&m, &s.app_env_dry(&m, Some(8450), Some(&typed), None).unwrap()).is_ok(), "supabase deploys once the two addresses are typed");
        let in_refused: &[(&str, &str, &str, &str)] = &[
            ("bitcoin-knots-umbrel", "APP_BITCOIN_KNOTS_NETWORK_ELECTRS", "$APP_BITCOIN_KNOTS_NETWORK", "mainnet"),
            ("libre-relay-umbrel", "APP_LIBRE_RELAY_DATA_DIR", "${EXPORTS_DATA_ROOT}/bitcoin", "/bitcoin"), ("libre-relay-umbrel", "APP_LIBRE_RELAY_NETWORK_ELECTRS", "$APP_LIBRE_RELAY_NETWORK", ""), ("libre-relay-umbrel", "BITCOIN_DEFAULT_NETWORK", "${BITCOIN_CHAIN}", ""),
        ];
        for (app, key, lit, before) in in_refused {
            assert_eq!(literal(app, key), *lit, "{app} {key}");
            let got = hostaccess::env_resolve(&env_of(app).0).into_iter().find(|(k, _)| k == key).unwrap().1;
            assert_eq!(got.as_deref(), Ok(*before), "{app} {key}");
        }
        let supabase = hostaccess::env_resolve(&env_of("supabase-coolify").0);
        assert!(["API_EXTERNAL_URL", "GOTRUE_SITE_URL"].iter().all(|k| supabase.iter().any(|(x, r)| x == k && r.as_ref().is_err_and(|e| e.contains("Compose does not understand")))));
        // the whole of it: every other value of the catalog goes byte-identical
        let mut changed = std::collections::BTreeSet::new();
        for m in s.catalog().unwrap() {
            if m.kind == AppKind::External { continue }
            let env = s.app_env_dry(&m, Some(8450), None, None).unwrap();
            for ((k, raw), (_, r)) in env.iter().zip(hostaccess::env_resolve(&env)) { if r.as_ref() != Ok(raw) { changed.insert((m.name.clone(), k.clone())); } }
        }
        let expected: std::collections::BTreeSet<(String, String)> = table.iter().chain(in_refused).map(|(a, k, _, _)| (a.to_string(), k.to_string()))
            .chain([("bitcoin-knots-umbrel", "\"$bitcoin_var\""), ("libre-relay-umbrel", "\"$bitcoin_var\""), ("supabase-coolify", "API_EXTERNAL_URL"), ("supabase-coolify", "GOTRUE_SITE_URL")].map(|(a, k)| (a.to_string(), k.to_string()))).collect();
        assert_eq!(changed, expected);
        println!("\ncatalog: values Compose does not read as they are written, {} in {} apps; apps refused 3", table.len() + in_refused.len(), changed.iter().map(|(a, _)| a).collect::<std::collections::BTreeSet<_>>().len());
    }

    /// A core over the real catalog (`store/`): the Store reads the product's own manifests.
    async fn catalog_core(d: &Path) -> Service {
        let s = crate::tests::test_service(d, crate::tests::fake_incus(d, Default::default()).await);
        std::fs::create_dir_all(d.join("repo")).unwrap();
        std::os::unix::fs::symlink(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../store")).canonicalize().unwrap(), d.join("repo/store")).unwrap();
        s
    }

    /// Every string value inside `v`, and every key.
    fn strings_and_keys(v: &serde_json::Value, vals: &mut Vec<String>, keys: &mut Vec<String>) {
        match v {
            serde_json::Value::String(s) => vals.push(s.clone()),
            serde_json::Value::Array(a) => { for x in a { strings_and_keys(x, vals, keys); } }
            serde_json::Value::Object(o) => { for (k, x) in o { keys.push(k.clone()); strings_and_keys(x, vals, keys); } }
            _ => {}
        }
    }

    /// The hand-over over the whole catalog: for every compose under `store/`, the text the installer would get parses as
    /// JSON; no string value in it holds a `$` that is not doubled (so no `${`: Compose interpolates nothing); it holds no
    /// `[[` and no merge key; read back as Compose reads it, it is exactly the value the gate judged; and resolving it again
    /// gives that value (the update check compares the installer's text so). Two composes cannot be handed over at all:
    /// Compose's YAML reader refuses them as they are (a merge key over a list of strings).
    #[tokio::test]
    async fn the_hand_over_over_the_whole_catalog_is_the_judged_value() {
        let d = tempfile::tempdir().unwrap();
        let s = catalog_core(d.path()).await;
        let (mut n, mut refused, mut doubled) = (0, vec![], 0);
        let mut cat = s.catalog().unwrap();
        cat.sort_by(|a, b| a.name.cmp(&b.name));
        for m in cat {
            if m.kind == AppKind::External { continue }
            let compose = s.compose_text(&m).unwrap();
            let env = s.app_env_dry(&m, Some(8450), None, None).unwrap();
            let (c, _) = s.host_access_judge(&m, &compose, &env, &[], false).unwrap_or_else(|e| panic!("{}: {e:#}", m.name));
            if !c.refusals.is_empty() { refused.push(m.name.clone()); continue; }
            let text = hostaccess::handover_text(&c.value);
            let parsed: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: not JSON: {e}", m.name));
            let (mut vals, mut keys) = (vec![], vec![]);
            strings_and_keys(&parsed, &mut vals, &mut keys);
            assert!(vals.iter().all(|v| !v.replace("$$", "").contains('$')), "{}: a `$` that is not doubled", m.name);
            if vals.iter().any(|v| v.contains("$$")) { doubled += 1; }
            assert!(!keys.iter().any(|k| k == "<<") && !text.contains("[["), "{}", m.name);
            assert_eq!(hostaccess::handover_read(&text).as_ref(), Some(&c.value), "{}: the text sent, read as YAML (as Compose reads it), is the judged value", m.name);
            assert_eq!(hostaccess::handover_value(&text).as_ref(), Some(&c.value), "{}: and as JSON", m.name);
            assert_eq!(hostaccess::handover_checked(&c.value).as_deref(), Ok(text.as_str()), "{}: the check on every hand-over passes", m.name);
            let (again, _) = s.host_access_judge(&m, &text, &env, &[], false).unwrap();
            assert_eq!(again.value, c.value, "{}: resolving the text sent gives the same value", m.name);
            n += 1;
        }
        assert_eq!(refused, ["gramps-web-coolify", "langfuse-coolify"]);
        assert!(n >= 900, "{n}");
        println!("\nthe hand-over to the installer: {n} compose files checked, with a $ in their values {doubled}; not handed over {}: {}", refused.len(), refused.join(", "));
    }

    /// What real catalog apps of different shapes get, written out by hand: a multi-line value with references and a nested
    /// default (`invidious`: `${INVIDIOUS_EXTERNAL_PORT:-${APP_PORT}}` with the setting empty), `$$` in a health check,
    /// numbers and booleans kept as types, generated secrets, `${APP_DATA_DIR}` binds and `${APP_NET}`; merge keys over
    /// inline mappings with quoted values (`immich-umbrel`); a variable nobody defines and numbers in an environment
    /// (`plane-umbrel`); defaults, the core's own variables and a typed setting (`paperless-ngx`).
    #[tokio::test]
    async fn real_catalog_apps_resolve_as_compose_resolved_them() {
        let d = tempfile::tempdir().unwrap();
        let s = catalog_core(d.path()).await;
        let judge = |app: &str, settings: Option<&std::collections::BTreeMap<String, String>>| {
            let m = s.manifest(app).unwrap();
            let env = match settings { Some(_) => s.app_env_dry(&m, Some(8450), settings, None).unwrap(), None => s.app_env(&m, Some(8450)).unwrap() };
            let (c, items) = s.host_access_judge(&m, &s.compose_text(&m).unwrap(), &env, &[], false).unwrap();
            assert!(c.refusals.is_empty() && hostaccess::handover_value(&hostaccess::handover_text(&c.value)).as_ref() == Some(&c.value), "{app}");
            (c.value, items)
        };
        let data = |app: &str| s.cfg.apps_data_dir.join(app).display().to_string();
        let secret = |app: &str, k: &str| s.store.get_secret(&format!("app:{app}"), k).unwrap().unwrap();
        // invidious
        let (v, items) = judge("invidious", None);
        let (companion, hmac) = (secret("invidious", "INVIDIOUS_COMPANION_KEY"), secret("invidious", "INVIDIOUS_HMAC_KEY"));
        assert_eq!(v["networks"]["appnet"], serde_json::json!({ "external": true, "name": "invidious-net" }));
        assert_eq!(v["services"]["invidious"]["environment"]["INVIDIOUS_CONFIG"], format!("db:\n  dbname: invidious\n  user: tipi\n  password: tipi\n  host: invidious-db\n  port: 5432\ncheck_tables: true\ninvidious_companion:\n- private_url: \"http://invidious-companion:8282/companion\"\ninvidious_companion_key: {companion}\nhmac_key: {hmac}\nuse_innertube_for_captions: true\ndomain: \nexternal_port: 8450\nhttps_only: false"));
        assert_eq!(v["services"]["invidious"]["healthcheck"], serde_json::json!({ "interval": "30s", "retries": 2, "test": "wget -nv --tries=1 --spider http://127.0.0.1:3000/api/v1/trending || exit 1", "timeout": "5s" }));
        assert_eq!(v["services"]["invidious-db"]["healthcheck"]["test"], "pg_isready -U $POSTGRES_USER -d $POSTGRES_DB");
        assert!(hostaccess::handover_text(&v).contains("\"pg_isready -U $$POSTGRES_USER -d $$POSTGRES_DB\""));
        assert_eq!(v["services"]["invidious-companion"]["environment"], serde_json::json!({ "SERVER_SECRET_KEY": companion }));
        assert_eq!(v["services"]["invidious-db"]["volumes"][0], format!("{}/data/postgres:/var/lib/postgresql/data", data("invidious")));
        assert_eq!(v["services"]["invidious-db"]["environment"], serde_json::json!({ "POSTGRES_DB": "invidious", "POSTGRES_PASSWORD": "tipi", "POSTGRES_USER": "tipi" }));
        assert_eq!(v["services"]["invidious-companion"]["security_opt"], serde_json::json!(["no-new-privileges:true"]));
        assert!(items.iter().all(|i| i.code != "unknown" && i.code != "installer_env"), "{items:?}");
        // immich-umbrel
        let (v, _) = judge("immich-umbrel", None);
        let seed = secret("immich-umbrel", "APP_SEED");
        let ml = &v["services"]["machine-learning"]["environment"];
        assert_eq!(ml["JWT_SECRET"], seed.as_str());
        assert_eq!((&ml["DISABLE_REVERSE_GEOCODING"], &ml["REVERSE_GEOCODING_PRECISION"], &ml["PUBLIC_LOGIN_PAGE_MESSAGE"], &ml["MACHINE_LEARNING_MODEL_REVISION"]), (&serde_json::json!("false"), &serde_json::json!("3"), &serde_json::json!(""), &serde_json::json!("v2")));
        assert_eq!(ml.as_object().unwrap().len(), 13, "twelve merged and one written");
        assert!(v["services"]["postgres"]["environment"].get("<<").is_none() && v["services"]["postgres"]["environment"]["POSTGRES_INITDB_ARGS"] == "--data-checksums");
        // plane-umbrel: `$APP_PASSWORD` is defined by nobody — empty, as Compose gave it; numbers stay numbers
        let (v, _) = judge("plane-umbrel", None);
        let admin = &v["services"]["admin"]["environment"];
        assert_eq!((&admin["AWS_SECRET_ACCESS_KEY"], &admin["CSRF_COOKIE_SECURE"], &admin["FILE_SIZE_LIMIT"], &admin["AWS_S3_ENDPOINT_URL"]), (&serde_json::json!(""), &serde_json::json!(0), &serde_json::json!(52428800), &serde_json::json!("http://plane-minio-1:9000")));
        // paperless-ngx with the owner's user name typed in its setting
        let typed: std::collections::BTreeMap<String, String> = [("PAPERLESS_ADMIN_USERNAME".to_string(), "owner".to_string())].into();
        let (v, _) = judge("paperless-ngx", Some(&typed));
        let web = v["services"].as_object().unwrap().values().find(|x| x.get("environment").and_then(|e| e.get("PAPERLESS_URL")).is_some()).unwrap()["environment"].clone();
        assert_eq!(web["PAPERLESS_URL"], "https://box.example:8450");
        assert_eq!(web["PAPERLESS_CSRF_TRUSTED_ORIGINS"], "https://,https://box.example:8450,http://box.example:8450");
        assert_eq!((&web["PAPERLESS_ADMIN_USER"], &web["PAPERLESS_TIKA_ENABLED"], &web["PAPERLESS_ADMIN_PASSWORD"]), (&serde_json::json!("owner"), &serde_json::json!(""), &serde_json::json!(GENERATED_PLACEHOLDER)));
    }

    /// The update check compares like with like: the installer holds the hand-over text (JSON, `$$`) or, for an app deployed
    /// before this version, the catalog's text with `${…}` — an unchanged app shows no change either way, a changed compose
    /// shows one either way.
    #[tokio::test]
    async fn the_update_check_sees_no_change_in_an_unchanged_app_whatever_form_its_stack_is_in() {
        let d = tempfile::tempdir().unwrap();
        let mut s = core(d.path(), &[("plex", "services:\n  app:\n    image: \"x:1.2.3\"\n    command: [\"sh\", \"-c\", \"echo $$HOME ${SECRET}\"]\n    volumes: [\"${APP_DATA_DIR}/media:/media\"]\n")]).await;
        install(&s, "plex");
        let m = s.manifest("plex").unwrap();
        let rendered = s.compose_text(&m).unwrap();
        let env = s.app_env(&m, Some(8450)).unwrap();
        let handed = s.host_access_handover(&m, &rendered, &env).unwrap();
        let reformatted = "services:\n  app:\n    volumes:\n      - ${APP_DATA_DIR}/media:/media\n    image: 'x:1.2.3'\n    command:\n      - sh\n      - -c\n      - echo $$HOME ${SECRET}   # the same, written otherwise\n";
        for (form, held) in [("the hand-over text", handed.as_str()), ("the catalog text deployed before", rendered.as_str()), ("the same text formatted otherwise", reformatted)] {
            assert!(!s.deployed_compose_differs(&m, Some(8450), held, &rendered), "{form}");
        }
        // through the update list, with the installer holding the hand-over text
        let installer = std::sync::Arc::new(std::sync::Mutex::new(Installer::default()));
        installer.lock().unwrap().stacks.insert("plex".into(), handed.clone());
        with_komodo(&mut s, &fake_komodo(installer.clone()).await);
        assert!(!s.app_updates().await.unwrap().iter().find(|u| u.name == "plex").unwrap().compose_changed);
        // a changed compose is a change, whichever form the installer holds
        std::fs::write(s.cfg.store_dir().join("plex/compose.yaml"), "services:\n  app:\n    image: \"x:1.2.4\"\n    volumes: [\"${APP_DATA_DIR}/media:/media\"]\n").unwrap();
        let now = s.compose_text(&m).unwrap();
        for held in [handed.as_str(), rendered.as_str()] { assert!(s.deployed_compose_differs(&m, Some(8450), held, &now)); }
        assert!(s.app_updates().await.unwrap().iter().find(|u| u.name == "plex").unwrap().compose_changed);
    }

    /// The secrets are inside the text the installer holds now — the place its env file was — and nowhere in what the core
    /// says: not in its events, not in the app's view or its overrides (the owner sees the compose with `${…}`). The installer
    /// gets no env, so a `COMPOSE_*` value of the stack cannot steer Compose.
    #[tokio::test]
    async fn the_secrets_go_to_the_installer_and_nowhere_else() {
        let d = tempfile::tempdir().unwrap();
        let mut s = core(d.path(), &[]).await;
        let dir = s.cfg.store_dir().join("vault");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.yaml"), "name: vault\ntype: app\ncompose: ./compose.yaml\norigin: manual\nroute: { mode: port }\nendpoint: { service: app, port: 80 }\nenv:\n  DB_PASSWORD: { generate: password }\n  COMPOSE_PROFILES: debug\n  COMPOSE_FILE: /etc/x.yaml\n").unwrap();
        std::fs::write(dir.join("compose.yaml"), "services:\n  app:\n    image: x\n    environment: { DB_PASSWORD: \"${DB_PASSWORD}\" }\n").unwrap();
        install(&s, "vault");
        let installer = std::sync::Arc::new(std::sync::Mutex::new(Installer::default()));
        installer.lock().unwrap().stacks.insert("vault".into(), "services: {}\n".into());
        with_komodo(&mut s, &fake_komodo(installer.clone()).await);
        s.redeploy("vault").await.unwrap();
        let password = s.store.get_secret("app:vault", "DB_PASSWORD").unwrap().unwrap();
        let (text, env) = { let i = installer.lock().unwrap(); (i.updates[0].1.clone(), i.updates[0].2.clone()) };
        assert!(text.contains(&password), "the installer gets the value, inside the text");
        assert_eq!(env, crate::komodo::INERT_ENV, "no stack variable: COMPOSE_PROFILES and COMPOSE_FILE reach Compose from nowhere");
        assert!(!text.contains("debug") && !text.contains("/etc/x.yaml"));
        let events = serde_json::to_string(&s.store.recent_events(100).unwrap()).unwrap();
        let view = serde_json::to_string(&s.app("vault").await.unwrap()).unwrap();
        let overrides = serde_json::to_string(&s.app_overrides("vault").unwrap()).unwrap();
        for (what, said) in [("events", &events), ("the app's view", &view), ("its overrides", &overrides)] { assert!(!said.contains(&password), "{what}"); }
        assert!(overrides.contains("${DB_PASSWORD}"), "the owner sees the compose as written");
    }

    /// End to end: a catalog literal names a variable Periphery's image also sets. The core fills the compose with the stack's
    /// own value; the text the installer gets holds the resolved path — the app's own directory — and no env, so Periphery's
    /// `SSL_CERT_DIR` has nothing to replace.
    #[tokio::test]
    async fn r2_2_a_name_from_the_installers_image_is_the_stacks_own_in_the_text_sent() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &[]).await;
        let dir = s.cfg.store_dir().join("certs");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.yaml"), "name: certs\ntype: app\ncompose: ./compose.yaml\norigin: manual\nroute: { mode: port }\nendpoint: { service: app, port: 80 }\nenv:\n  SSL_CERT_DIR: \"${APP_DATA_DIR}/ca/a/b/c\"\n").unwrap();
        std::fs::write(dir.join("compose.yaml"), "services:\n  app:\n    image: x\n    restart: unless-stopped\n    volumes: [\"${SSL_CERT_DIR}/../../../..:/host\"]\n").unwrap();
        let m = s.manifest("certs").unwrap();
        let compose = s.compose_text(&m).unwrap();
        s.host_access_gate(&m, &compose, &s.app_env_dry(&m, Some(8450), None, None).unwrap()).unwrap();
        let text = s.host_access_handover(&m, &compose, &s.app_env(&m, Some(8450)).unwrap()).unwrap();
        assert_eq!(hostaccess::handover_value(&text).unwrap()["services"]["app"]["volumes"][0], format!("{}/ca/a/b/c/../../../..:/host", s.cfg.apps_data_dir.join("certs").display()));
        assert!(!text.contains("SSL_CERT_DIR"), "{text}");
    }

    /// Turned round: reading Docker through the core is the owner's decision (`docker_read`, warn: blocking). Accepted, it
    /// reads with the core's default scope, as before.
    #[tokio::test]
    async fn r2_9_reading_docker_is_the_owners_decision() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &[("spy", "services:\n  app:\n    image: x\n    environment: { DOCKER_HOST: \"unix:///run/cloudos-docker/docker.sock\" }\n"), ("bank", PLAIN)]).await;
        for a in ["spy", "bank"] { install(&s, a); }
        let m = s.manifest("spy").unwrap();
        let items = s.host_access_items(&m).unwrap();
        assert_eq!(items.iter().map(|i| (i.key.as_str(), i.level)).collect::<Vec<_>>(), vec![("docker_read", Level::Warn)]);
        assert_eq!(required(&s.host_access_check("spy").unwrap_err()), vec!["docker_read"]);
        s.app_set_host_access("spy", vec!["docker_read".into()]).await.unwrap();
        s.host_access_check("spy").unwrap();
        assert_eq!(s.docker_scope("spy").unwrap(), crate::dockerview_svc::Scope::Apps);
    }

    /// End to end: a compose with a NEL in it through `host_access_handover` — the text the installer gets, read as YAML
    /// (as Compose reads it) and as JSON, is the judged value: the NEL is there, not a folded blank. A compose whose text
    /// YAML would not read as written (a label key over 1024 characters) is refused with a 400.
    #[tokio::test]
    async fn r3_1_the_hand_over_read_as_yaml_is_the_judged_value() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &[("fold", "services:\n  app:\n    image: x\n    restart: unless-stopped\n    volumes: [\"${APP_DATA_DIR}/a\\N:/a\", \"${APP_DATA_DIR}/a /x:/x\"]\n")]).await;
        let m = s.manifest("fold").unwrap();
        let compose = s.compose_text(&m).unwrap();
        s.host_access_gate(&m, &compose, &s.app_env_dry(&m, Some(8450), None, None).unwrap()).unwrap();
        let text = s.host_access_handover(&m, &compose, &s.app_env(&m, Some(8450)).unwrap()).unwrap();
        let judged = serde_json::json!(format!("{}/a\u{85}:/a", s.cfg.apps_data_dir.join("fold").display()));
        assert_eq!(hostaccess::handover_read(&text).unwrap()["services"]["app"]["volumes"][0], judged, "as YAML");
        assert_eq!(hostaccess::handover_value(&text).unwrap()["services"]["app"]["volumes"][0], judged, "as JSON");
        // YAML reads a key that long only written as an explicit key (`? …`); the JSON text writes every key implicitly
        put_app(&s, "longkey", &format!("services:\n  app:\n    image: x\n    labels:\n      ? {}\n      : v\n", "k".repeat(1100)));
        let m = s.manifest("longkey").unwrap();
        let e = s.host_access_handover(&m, &s.compose_text(&m).unwrap(), &s.app_env(&m, Some(8450)).unwrap()).unwrap_err();
        assert!(e.to_string().starts_with("longkey: the compose file cannot be used: the text for the installer cannot be read as YAML"), "{e}");
        assert_eq!(axum::response::IntoResponse::into_response(crate::api::ApiError::from(e)).status().as_u16(), 400);
    }

    /// Over the real catalog: every compose is read within the limits, judged, resolved and handed over within them, with a
    /// wide margin — the largest sizes are printed with the limit each meets.
    #[tokio::test]
    async fn the_whole_catalog_stays_within_the_limits() {
        fn nodes(v: &serde_json::Value) -> usize { match v { serde_json::Value::Array(a) => 1 + a.iter().map(nodes).sum::<usize>(), serde_json::Value::Object(o) => 1 + o.values().map(nodes).sum::<usize>(), _ => 1 } }
        fn strings(v: &serde_json::Value, longest: &mut usize, total: &mut usize) {
            match v {
                serde_json::Value::String(s) => { *longest = (*longest).max(s.len()); *total += s.len() }
                serde_json::Value::Array(a) => { for x in a { strings(x, longest, total) } }
                serde_json::Value::Object(o) => { for (k, x) in o { *total += k.len(); strings(x, longest, total) } }
                _ => {}
            }
        }
        let d = tempfile::tempdir().unwrap();
        let s = catalog_core(d.path()).await;
        let (mut text_max, mut nodes_max, mut string_max, mut total_max, mut sent_max) = ((0, String::new()), (0, String::new()), (0, String::new()), (0, String::new()), (0, String::new()));
        let (mut path_bytes, mut path_parts) = ((0, String::new()), (0, String::new()));
        let bump = |m: &mut (usize, String), v: usize, app: &str| { if v > m.0 { *m = (v, app.to_string()) } };
        let t0 = std::time::Instant::now();
        for m in s.catalog().unwrap() {
            if m.kind == AppKind::External { continue }
            let text = s.compose_text(&m).unwrap_or_else(|e| panic!("{}: {e:#}", m.name));
            let read = hostaccess::read_compose(&text).unwrap_or_else(|e| panic!("{}: {e}", m.name));
            hostaccess::LONGEST_PATH.with(|l| l.set((0, 0)));
            let (c, _) = s.host_access_judge(&m, &text, &s.app_env_dry(&m, Some(8450), None, None).unwrap(), &[], false).unwrap();
            let (mut longest, mut total) = (0, 0);
            strings(&c.value, &mut longest, &mut total);
            bump(&mut text_max, text.len(), &m.name);
            bump(&mut nodes_max, nodes(&read), &m.name);
            bump(&mut string_max, longest, &m.name);
            bump(&mut total_max, total, &m.name);
            if c.refusals.is_empty() { bump(&mut sent_max, hostaccess::handover_checked(&c.value).unwrap().len(), &m.name); }
            let (bytes, parts) = hostaccess::LONGEST_PATH.with(|l| l.get());
            bump(&mut path_bytes, bytes, &m.name);
            bump(&mut path_parts, parts, &m.name);
        }
        let margin = |have: usize, limit: usize| format!("{:.1}×", limit as f64 / have as f64);
        println!("\nthe limits over the catalog ({:?}):", t0.elapsed());
        println!("  the text of the compose file: {} bytes ({}) of {} — to spare {}", text_max.0, text_max.1, hostaccess::TEXT_MAX, margin(text_max.0, hostaccess::TEXT_MAX));
        println!("  nodes: {} ({}) of {} — to spare {}", nodes_max.0, nodes_max.1, hostaccess::NODES_MAX, margin(nodes_max.0, hostaccess::NODES_MAX));
        println!("  one string after the substitution: {} bytes ({}) of {} — to spare {}", string_max.0, string_max.1, hostaccess::STRING_MAX, margin(string_max.0, hostaccess::STRING_MAX));
        println!("  all strings after the substitution: {} bytes ({}) of {} — to spare {}", total_max.0, total_max.1, hostaccess::STRINGS_TOTAL_MAX, margin(total_max.0, hostaccess::STRINGS_TOTAL_MAX));
        println!("  the text for the installer: {} bytes ({})", sent_max.0, sent_max.1);
        println!("  the longest path the scanner checks: {} bytes ({}) of {} — to spare {}; {} parts ({}) of {} — to spare {}", path_bytes.0, path_bytes.1, hostaccess::PATH_MAX, margin(path_bytes.0, hostaccess::PATH_MAX), path_parts.0, path_parts.1, hostaccess::PATH_COMPONENTS_MAX, margin(path_parts.0, hostaccess::PATH_COMPONENTS_MAX));
        assert!(text_max.0 * 5 < hostaccess::TEXT_MAX && nodes_max.0 * 5 < hostaccess::NODES_MAX && string_max.0 * 3 < hostaccess::STRING_MAX && total_max.0 * 5 < hostaccess::STRINGS_TOTAL_MAX);
        assert!(path_bytes.0 > 0 && path_bytes.0 * 10 < hostaccess::PATH_MAX && path_parts.0 * 10 < hostaccess::PATH_COMPONENTS_MAX, "the catalog's paths are far below the kernel's limits");
    }

    /// A catalog entry the core will not read — an alias bomb, a text over the limit — does not stall the Store list: it is
    /// listed quickly, with `unknown:compose` (danger) for that app, and its install is refused with a 400.
    #[tokio::test]
    async fn the_store_list_stays_responsive_whatever_is_in_the_catalog() {
        let mut laughs = String::from("services:\n  app: { image: x }\nx-l0: &l0 [x, x, x, x, x, x, x, x, x, x]\n");
        for i in 1..9 { laughs.push_str(&format!("x-l{i}: &l{i} [{}]\n", vec![format!("*l{}", i - 1); 10].join(", "))); }
        let long = format!("services:\n  app: {{ image: x }}\nx-a: \"{}\"\n", "a".repeat(hostaccess::TEXT_MAX));
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path(), &[("laughs", &laughs), ("long", &long), ("plain", PLAIN)]).await;
        let t = std::time::Instant::now();
        let list = s.apps().await.unwrap();
        assert!(t.elapsed() < std::time::Duration::from_secs(5), "{:?}", t.elapsed());
        for app in ["laughs", "long"] {
            let a = list.iter().find(|a| a.name == app).unwrap();
            assert_eq!(a.host_access.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(), vec!["unknown:compose"], "{app}");
            let e = s.app_install(app).await.unwrap_err();
            assert!(e.to_string().contains("the compose file cannot be used"), "{app}: {e}");
            assert_eq!(axum::response::IntoResponse::into_response(crate::api::ApiError::from(e)).status().as_u16(), 400, "{app}");
        }
        assert!(list.iter().find(|a| a.name == "plain").unwrap().host_access.is_empty());
        // a manifest is read within the same limits: the Store list answers at once and leaves that one entry out; asked by name it
        // says why
        std::fs::write(s.cfg.store_dir().join("laughs/manifest.yaml"), format!("name: laughs\ncompose: ./compose.yaml\nendpoint: {{ service: app, port: 80 }}\n{}", laughs.split_once("x-l0").map(|(_, r)| format!("x-l0{r}")).unwrap())).unwrap();
        let t = std::time::Instant::now();
        let list = s.apps().await.unwrap();
        assert!(t.elapsed() < std::time::Duration::from_secs(5), "{:?}", t.elapsed());
        assert!(list.iter().all(|a| a.name != "laughs") && list.iter().any(|a| a.name == "plain") && list.iter().any(|a| a.name == "long"), "the unreadable entry is left out, the rest of the Store is listed");
        let e = format!("{:#}", s.manifest("laughs").unwrap_err());
        assert!(e.contains("more than 10000 nodes"), "{e}");
        std::fs::remove_dir_all(s.cfg.store_dir().join("laughs")).unwrap();
        // an override is held to the same limits before it is written
        install(&s, "plain");
        let e = s.app_set_overrides("plain", "", &laughs).await.unwrap_err().to_string();
        assert!(e.contains("more than 10000 nodes"), "{e}");
        assert!(!s.cfg.store_dir().join("plain/compose.override.yaml").exists());
    }

    /// Where a path leads is found by halving — the same part the walk back from the end found (kept here), through links
    /// to directories and files, relative, dangling, looping and to `/`, with `..` before and after what exists, and for a
    /// path of 200 missing components.
    #[test]
    fn r4_1_real_path_finds_what_the_walk_from_the_end_found() {
        fn old(p: &Path) -> Option<PathBuf> {
            let (mut head, mut tail) = (p.to_path_buf(), Vec::new());
            loop {
                if let Ok(c) = std::fs::canonicalize(&head) { let mut out = c; for t in tail.iter().rev() { out.push(t); } return Some(out); }
                tail.push(head.file_name()?.to_os_string());
                if !head.pop() { return None; }
            }
        }
        use std::os::unix::fs::symlink;
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        std::fs::create_dir_all(r.join("a/b/c")).unwrap();
        std::fs::write(r.join("a/f"), "").unwrap();
        symlink(r.join("a/b"), r.join("l")).unwrap();
        symlink("b/c", r.join("a/rel")).unwrap();
        symlink(r.join("none"), r.join("dang")).unwrap();
        symlink(r.join("loop2"), r.join("loop1")).unwrap();
        symlink(r.join("loop1"), r.join("loop2")).unwrap();
        symlink("/", r.join("root")).unwrap();
        symlink(r.join("a/f"), r.join("lf")).unwrap();
        let tails = ["", "a", "a/b/c", "a/b/c/x/y", "l", "l/c/x", "a/rel/x", "dang", "dang/x", "loop1", "loop1/x", "root/etc/x", "lf", "lf/x", "a/f/x", "a/../a/b/x", "a/x/../y", "missing/../x", "a/b/../../l/x", "l/../x", "./a", "a/b/c/.."];
        for t in tails { let p = r.join(t); assert_eq!(real_path(&p), old(&p), "{t}"); }
        let deep = r.join("a/b").join("x/".repeat(200));
        assert_eq!(real_path(&deep), old(&deep));
        assert_eq!(real_path(&deep).unwrap(), r.canonicalize().unwrap().join("a/b").join("x/".repeat(200)));
        for p in ["", "no-such-dir-r4/x", "/"] { assert_eq!(real_path(Path::new(p)), old(Path::new(p)), "{p:?}"); }
    }

    /// `${NAME}` inside the stack values is filled with one scan of each value per pass — over the whole catalog with the
    /// result replacing name after name gave (kept here); a long `user.env`, a chain of 5,000 values naming each other and
    /// values that double at every name stay fast, and no value grows past `ENV_VALUE_MAX`.
    #[tokio::test]
    async fn r4_1_filling_references_gives_the_catalog_what_replacing_name_by_name_gave() {
        fn old(env: &mut [(String, String)]) {
            for _ in 0..3 {
                let snapshot = env.to_vec();
                let mut changed = false;
                for (_, v) in env.iter_mut() {
                    if v.contains("${") {
                        let mut nv = v.clone();
                        for (ok, ov) in &snapshot {
                            let pat = format!("${{{ok}}}");
                            if nv.contains(&pat) && !ov.contains(&pat) { nv = nv.replace(&pat, ov); }
                        }
                        if nv != *v { *v = nv; changed = true; }
                    }
                }
                if !changed { break; }
            }
        }
        let d = tempfile::tempdir().unwrap();
        let s = catalog_core(d.path()).await;
        let (mut apps, mut with_refs, mut filled) = (0, 0, 0);
        for m in s.catalog().unwrap() {
            if m.kind == AppKind::External { continue }
            let data = s.cfg.apps_data_dir.join(&m.name).display().to_string();
            let edge = s.cfg.edge_host.clone();
            // the env as `app_env` makes it before the filling, for an app not installed yet
            let mut env: Vec<(String, String)> = [("APP_NAME", m.name.clone()), ("APP_DATA_DIR", data.clone()), ("APP_NET", format!("{}-net", m.name)), ("EDGE_HOST", edge.clone()), ("EDGE_CA_DIR", s.edge_ca_dir().display().to_string()), ("APP_PORT", "8450".into()), ("APP_ID", m.name.clone()), ("APP_HOST", edge.clone()), ("APP_PROTOCOL", "https".into()), ("APP_DOMAIN", format!("{edge}:8450")), ("APP_EXPOSED", "true".into()), ("ROOT_FOLDER_HOST", data), ("INTERNAL_IP", edge.clone()), ("TZ", "Etc/UTC".into()), ("TIPI_VERSION", "cloudos".into())].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            for (k, spec) in &m.env { env.push((k.clone(), match spec { EnvSpec::Literal(v) => v.clone(), EnvSpec::Generate { .. } => GENERATED_PLACEHOLDER.to_string() })); }
            let (mut a, mut b) = (env.clone(), env.clone());
            old(&mut a);
            crate::service::fill_env_refs(&mut b);
            assert_eq!(b, s.app_env_dry(&m, Some(8450), None, None).unwrap(), "{}: the env as the core makes it", m.name);
            assert_eq!(a, b, "{}", m.name);
            apps += 1;
            if env.iter().any(|(_, v)| v.contains("${")) { with_refs += 1; }
            if env != b { filled += 1; }
        }
        println!("R4-1: {apps} apps of the catalog, {with_refs} with `${{` in a value, {filled} filled — each as before");
        assert!(apps > 900 && filled > 0);
        // a chain of 5,000 values, each naming the next: three levels, as before, in a moment
        let mut env: Vec<(String, String)> = (0..5_000).map(|i| (format!("V{i}"), format!("x${{V{}}}", i + 1))).collect();
        let t = std::time::Instant::now();
        crate::service::fill_env_refs(&mut env);
        let chain = t.elapsed();
        assert_eq!(env[0].1, "xxxxxxxx${V8}");
        // values that double at every name: 40 levels would be 2^40 copies; held to the limits
        let mut env: Vec<(String, String)> = (0..40).map(|i| (format!("A{i}"), format!("${{A{}}}${{A{}}}", i + 1, i + 1))).chain([("A40".to_string(), "y".repeat(1000))]).collect();
        let wide: Vec<(String, String)> = (0..20).map(|i| (format!("W{i}"), format!("${{W{}}}", i + 1).repeat(1000))).chain([("W20".to_string(), "z".into())]).collect();
        env.extend(wide);
        let t = std::time::Instant::now();
        crate::service::fill_env_refs(&mut env);
        let doubling = t.elapsed();
        assert!(env.iter().all(|(_, v)| v.len() <= hostaccess::ENV_VALUE_MAX), "{:?}", env.iter().map(|(_, v)| v.len()).max());
        // a long user.env: each line is found in a map, not searched for among the others
        let d2 = tempfile::tempdir().unwrap();
        let s2 = core(d2.path(), &[("plain", PLAIN)]).await;
        let m = s2.manifest("plain").unwrap();
        let text: String = (0..20_000).map(|i| format!("U{i}=v{i}\n")).collect();
        let t = std::time::Instant::now();
        let env = s2.app_env_dry(&m, None, None, Some(&text)).unwrap();
        let user = t.elapsed();
        assert_eq!(env.last().unwrap(), &("U19999".to_string(), "v19999".to_string()));
        println!("R4-1: a chain of 5,000 {chain:?}, doubling and wide values {doubling:?}, 20,000 lines of user.env {user:?}");
        assert!(chain < std::time::Duration::from_secs(2) && doubling < std::time::Duration::from_secs(2) && user < std::time::Duration::from_secs(2), "{chain:?} {doubling:?} {user:?}");
    }

    /// Turned round: an installed app whose catalog manifest became unreadable — or whose catalog entry is gone
    /// — stays in the Store list from the manifest stored at its install, flagged, with its passport; its card opens; the
    /// owner can change what it may access, to the host and to Docker; install, redeploy and update wait for the catalog and
    /// name the file; removal works as before. An app that is not installed and cannot be read stays out.
    #[tokio::test]
    async fn r4_2_an_installed_app_whose_catalog_entry_breaks_stays_listed_and_its_access_can_be_changed() {
        let d = tempfile::tempdir().unwrap();
        let mut s = core(d.path(), &[("priv", PRIV), ("plain", PLAIN), ("stray", PLAIN)]).await;
        with_komodo(&mut s, &fake_komodo(Default::default()).await);
        install(&s, "priv");
        s.app_set_host_access("priv", vec!["privileged".into(), "host_path:/mnt/media".into()]).await.unwrap();
        let before = s.app("priv").await.unwrap();
        assert!(!before.catalog_broken && before.host_access.len() == 3);
        // a catalog update: the same manifest with one key written twice — for the installed app and for one that is not
        for app in ["priv", "stray"] {
            let p = s.cfg.store_dir().join(app).join("manifest.yaml");
            let text = std::fs::read_to_string(&p).unwrap();
            std::fs::write(&p, format!("{text}type: app\n")).unwrap();
        }
        let list = s.apps().await.unwrap();
        assert_eq!(list.iter().map(|a| (a.name.as_str(), a.installed, a.catalog_broken)).collect::<Vec<_>>(), vec![("plain", false, false), ("priv", true, true)], "in its place by name; the one not installed stays out");
        let v = &list[1];
        assert_eq!((&v.host_access, &v.host_access_accepted, v.port), (&before.host_access, &before.host_access_accepted, Some(8450)), "its passport, as before");
        // its card
        let v = s.app("priv").await.unwrap();
        assert!(v.catalog_broken && v.installed && v.host_access == before.host_access);
        // the owner takes an acceptance back and narrows its Docker view
        let v = s.app_set_host_access("priv", vec!["privileged".into()]).await.unwrap();
        assert!(v.catalog_broken);
        assert_eq!(s.host_access_record("priv").unwrap().accepted, vec!["privileged".to_string()]);
        s.app_set_docker_access("priv", crate::dockerview_svc::Scope::Own).await.unwrap();
        assert_eq!(s.docker_scope("priv").unwrap(), crate::dockerview_svc::Scope::Own);
        // what deploys waits for the catalog and says which file
        let file = s.cfg.store_dir().join("priv/manifest.yaml").display().to_string();
        for (what, e) in [("install", s.app_install("priv").await.unwrap_err()), ("redeploy", s.redeploy("priv").await.unwrap_err()), ("update", s.app_update("priv").await.unwrap_err())] {
            let e = format!("{e:#}");
            assert!(e.contains(&file) && e.contains("twice in one mapping"), "{what}: {e}");
        }
        assert_eq!(s.store.get_app("priv").unwrap().unwrap().manifest.env.len(), 2, "the stored manifest is untouched");
        // not installed and unreadable: nothing to show, nothing to change
        assert!(s.app("stray").await.is_err());
        assert!(s.app_set_host_access("stray", vec![]).await.is_err());
        assert!(s.app_set_docker_access("stray", crate::dockerview_svc::Scope::Own).await.is_err());
        // the catalog entry gone altogether: still listed, its compose cannot be judged any more — said as such
        std::fs::remove_dir_all(s.cfg.store_dir().join("priv")).unwrap();
        let list = s.apps().await.unwrap();
        let v = list.iter().find(|a| a.name == "priv").unwrap();
        assert!(v.catalog_broken && v.installed);
        assert_eq!(v.host_access.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(), vec!["unknown:compose"]);
        s.app_set_host_access("priv", vec![]).await.unwrap();
        assert!(s.app("priv").await.unwrap().catalog_broken);
        // removal, as before (the edge is not there in tests: the record goes first)
        let e = s.app_remove("priv", false).await.unwrap_err();
        assert!(format!("{e:#}").contains("caddy"), "{e:#}");
        assert!(s.store.get_app("priv").unwrap().is_none());
        assert!(s.apps().await.unwrap().iter().all(|a| a.name != "priv"));
        assert!(s.app("priv").await.is_err());
        // an AppView of an older core, without the flag, reads as not broken
        let mut j = serde_json::to_value(&before).unwrap();
        j.as_object_mut().unwrap().remove("catalog_broken");
        assert!(!serde_json::from_value::<AppView>(j).unwrap().catalog_broken);
    }
}
