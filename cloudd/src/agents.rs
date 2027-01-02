//! Agent Runtime in the core: the core is the single entry point, the agentd adapters in the workspaces are the
//! source of facts. Every 10 s all running workspaces are polled: usage records (`/v1/usage`) go into the expense
//! ledger (`llm_usage`, deduplicated by project, session and seq), the session list — into the cache for project
//! cards; the transitions "working → waiting for a decision" and "working → finished" become feed events, and if
//! Desktop is "away" (no visible tab polled the status for a minute and a half) — a push to ntfy (the phone only when
//! the person is not at the screen).
use crate::model::{AgentSessionBrief, AgentsSummary, UsageRow};
use crate::service::Service;
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;
use std::time::Duration;

pub const POLL_SECS: u64 = 10;
/// Desktop counts as "away" if a visible tab has not polled the status for longer than
/// this.
pub const AWAY_MS: u64 = 90_000;
pub const NTFY_TOPIC_KEY: &str = "agents.ntfy_topic";
pub const DEFAULT_TOPIC: &str = "cloudos";
/// The core's ntfy system user: secrets `app:ntfy` → `CLOUDOS_TOKEN` (push) and `CLOUDOS_PASSWORD` (subscription from the
/// phone).
pub const NTFY_USER: &str = "cloudos";

#[derive(Default)]
pub struct AgentsState {
    pub cache: RwLock<HashMap<String, AgentsSummary>>,
    presence_seen_ms: AtomicU64,
    /// Accounts blocked by a limit hit: id → until (epoch seconds); survives a core restart (kv `agents.blocked`)
    pub blocked: RwLock<HashMap<String, u64>>,
    /// Already handled hits: "project:session" → the mark's `at` (epoch seconds); kv `agents.limit_seen`, kept within
    /// `limit_seen_prune`. One put aside has a second record beside its own (failover.rs `aside_key`)
    pub limit_seen: RwLock<HashMap<String, u64>>,
    /// The chats a service of this host asked not to be told of when their turns end (`session_create`, `silent`: a workflow speaks for its
    /// steps itself): "project:session" → when it last asked (epoch seconds); kv `agents.silent`, within `silent_prune`
    pub silent: RwLock<HashMap<String, u64>>,
    /// The line of each project its new hits are handled in, one after another (failover.rs `failover_session`)
    pub limit_lines: std::sync::Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
    /// The env files of the owner's servers: which are delivered, which would not go (hosts.rs)
    pub hosts_env: std::sync::Mutex<crate::hosts::HostsEnv>,
    /// How many times `limit_seen` was written to kv
    #[cfg(test)]
    pub limit_seen_saves: AtomicU64,
    /// The adapters of workspaces a test answers for: project → `address:port` (`Service::agentd_client` finds a workspace's by its own
    /// network and one port for all)
    #[cfg(test)]
    pub adapters: std::sync::Mutex<HashMap<String, String>>,
}

/// kv keys of state that must survive a core restart: without them after a restart the pool would pick the
/// just-blocked account, and an uncleared limit hit in the session mark would trigger the switch again
pub const KV_BLOCKED: &str = "agents.blocked";
pub const KV_LIMIT_SEEN: &str = "agents.limit_seen";
pub const KV_BUDGET_WARNED: &str = "agents.budget_warned";
pub const KV_SILENT: &str = "agents.silent";
/// A chat is kept silent this long after the service last asked, and so many of them at most (the oldest go).
pub const SILENT_KEEP_SECS: u64 = 60 * 86_400;
pub const SILENT_MAX: usize = 10_000;
/// Retention of handled limit hits
pub const LIMIT_SEEN_TTL_SECS: u64 = 7 * 86_400;
/// How far ahead of the core's clock the `at` of a limit hit may point: clock skew of an owner's server only. A hit
/// further ahead is ignored, and a record further ahead is dropped — the `at` comes from the adapter.
pub const LIMIT_AT_AHEAD_MAX_SECS: u64 = 300;
/// The most handled hits `limit_seen` keeps (kv `agents.limit_seen` is read at every start).
pub const LIMIT_SEEN_MAX: usize = 2000;

/// Handled limit hits within their bounds, on load and before every save: a record older than `LIMIT_SEEN_TTL_SECS` or
/// further ahead than `LIMIT_AT_AHEAD_MAX_SECS` goes; past `LIMIT_SEEN_MAX` records the oldest go — first of the projects
/// that hold the most, so that one workspace reporting hit after hit pushes out its own records, not those of the others
/// (a forgotten hit would be acted on again).
pub fn limit_seen_prune(seen: &mut HashMap<String, u64>, now: u64) {
    seen.retain(|_, at| *at <= now + LIMIT_AT_AHEAD_MAX_SECS && now.saturating_sub(*at) < LIMIT_SEEN_TTL_SECS);
    if seen.len() <= LIMIT_SEEN_MAX { return }
    let mut by_project: HashMap<&str, Vec<(u64, &str)>> = HashMap::new();
    for (k, at) in seen.iter() { by_project.entry(k.split(':').next().unwrap_or_default()).or_default().push((*at, k.as_str())); }
    // the share every project may keep: the largest that lets all fit (the smaller projects keep all theirs); the slots
    // left over go one each to the projects over the share, in the order of their names
    let mut sizes: Vec<usize> = by_project.values().map(Vec::len).collect();
    sizes.sort_unstable();
    let (mut left, mut share) = (LIMIT_SEEN_MAX, LIMIT_SEEN_MAX);
    for (i, n) in sizes.iter().enumerate() {
        let rest = sizes.len() - i;
        if n * rest > left { share = left / rest; break }
        left -= n;
    }
    let mut extra = LIMIT_SEEN_MAX - sizes.iter().map(|n| (*n).min(share)).sum::<usize>();
    let mut projects: Vec<(&str, Vec<(u64, &str)>)> = by_project.into_iter().collect();
    projects.sort_unstable_by(|a, b| a.0.cmp(b.0));
    let mut gone: Vec<String> = Vec::new();
    for (_, mut list) in projects {
        if list.len() <= share { continue }
        list.sort_unstable_by(|a, b| b.cmp(a));
        let keep = share + usize::from(extra > 0);
        extra = extra.saturating_sub(1);
        gone.extend(list.into_iter().skip(keep).map(|(_, k)| k.to_string()));
    }
    for k in gone { seen.remove(&k); }
}

/// The silent chats within their bounds, before every save.
pub fn silent_prune(silent: &mut HashMap<String, u64>, now: u64) {
    silent.retain(|_, at| now.saturating_sub(*at) < SILENT_KEEP_SECS);
    if silent.len() <= SILENT_MAX { return }
    let mut by_age: Vec<(u64, String)> = silent.iter().map(|(k, at)| (*at, k.clone())).collect();
    by_age.sort_unstable();
    for (_, k) in by_age.into_iter().take(silent.len() - SILENT_MAX) { silent.remove(&k); }
}

pub fn load_map(store: &crate::store::Store, key: &str) -> HashMap<String, u64> {
    match store.get_kv(key) {
        Ok(v) => v.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default(),
        Err(e) => { tracing::warn!("kv {key}: reading failed: {e:#}"); HashMap::new() }
    }
}

pub fn save_map(store: &crate::store::Store, key: &str, map: &HashMap<String, u64>) {
    if let Err(e) = store.put_kv(key, &serde_json::json!(map)) { tracing::warn!("kv {key}: writing failed: {e:#}"); }
}

impl AgentsState {
    /// State from kv at start: expired blocks and old hits are not loaded
    pub fn load(store: &crate::store::Store) -> Self {
        let now = now_ms() / 1000;
        let blocked: HashMap<String, u64> = load_map(store, KV_BLOCKED).into_iter().filter(|(_, until)| *until > now).collect();
        let mut limit_seen = load_map(store, KV_LIMIT_SEEN);
        limit_seen_prune(&mut limit_seen, now);
        if !blocked.is_empty() { tracing::info!("accounts: blocks by limit restored from kv: {}", blocked.len()); }
        Self { blocked: RwLock::new(blocked), limit_seen: RwLock::new(limit_seen), silent: RwLock::new(load_map(store, KV_SILENT)), ..Default::default() }
    }

    /// The end of a turn of chat `id` of `project` is told to nobody from now on; a request for a decision is told as any.
    pub fn silence(&self, store: &crate::store::Store, project: &str, id: &str) {
        let now = now_ms() / 1000;
        let all = { let mut g = self.silent.write().unwrap(); g.insert(format!("{project}:{id}"), now); silent_prune(&mut g, now); g.clone() };
        save_map(store, KV_SILENT, &all);
    }
    /// … and is told again: somebody else has brought the chat back, the owner for a question of his own.
    pub fn speak(&self, store: &crate::store::Store, project: &str, id: &str) {
        let all = { let mut g = self.silent.write().unwrap(); g.remove(&format!("{project}:{id}")).map(|_| g.clone()) };
        if let Some(all) = all { save_map(store, KV_SILENT, &all); }
    }

    /// Write the handled hits to kv — once per poll of a workspace, whatever the number of its hits.
    pub fn save_limit_seen(&self, store: &crate::store::Store, snapshot: &HashMap<String, u64>) {
        #[cfg(test)]
        self.limit_seen_saves.fetch_add(1, Ordering::Relaxed);
        save_map(store, KV_LIMIT_SEEN, snapshot);
    }

    pub fn touch_presence(&self) {
        self.presence_seen_ms.store(now_ms(), Ordering::Relaxed);
    }

    pub fn desktop_away(&self) -> bool {
        now_ms().saturating_sub(self.presence_seen_ms.load(Ordering::Relaxed)) > AWAY_MS
    }

    pub fn presence_seen_ms(&self) -> u64 {
        self.presence_seen_ms.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub fn reset_presence_for_test(&self) {
        self.presence_seen_ms.store(0, Ordering::Relaxed);
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Usage record from the agentd feed → a ledger row; the model — the first one from
/// `model_usage`.
pub fn usage_row(project: &str, r: &Value) -> Option<UsageRow> {
    let u = |k: &str| r.pointer(&format!("/usage/{k}")).and_then(|x| x.as_u64()).unwrap_or(0);
    Some(UsageRow {
        project: project.to_string(),
        // the ledger's session goes back out through the usage API: a record whose session id is not plain is not kept
        session: r.get("session")?.as_str().filter(|s| crate::agentd::plain_id(s))?.to_string(),
        seq: r.get("seq")?.as_u64()?,
        ts: r.get("ts")?.as_u64()?,
        agent: r.get("agent").and_then(|a| a.as_str()).unwrap_or("claude").to_string(),
        // the model_usage key of sessions with the `[1m]` tag is "claude-fable-5-1[1m]": the ledger keeps the canonical id (prices and grouping by
        // model); the turn model comes from `result.model` (the last answer, agentd), otherwise the first model_usage entry (cumulative, key with
        // `[1m]`) via canonicalModel. The name is the workspace's word: one that is not a model's name (too long, of
        // characters no id is written with) is not kept — the row is, with its tokens and its money, under no model
        model: r.get("model").and_then(|m| m.as_str()).filter(|m| !m.is_empty() && !m.starts_with('<')).map(|m| m.replace("[1m]", "").replace("[1M]", ""))
            .or_else(|| r.get("model_usage").and_then(|m| m.as_object()).and_then(|m| m.iter().next().map(|(k, v)| v.get("canonicalModel").and_then(|c| c.as_str()).map(str::to_string).unwrap_or_else(|| k.replace("[1m]", "").replace("[1M]", "")))))
            .filter(|m| crate::agentd::plain_model(m)),
        input: u("input_tokens"),
        output: u("output_tokens"),
        cache_read: u("cache_read_input_tokens"),
        cache_create: u("cache_creation_input_tokens"),
        // agentd with deltas sends `cost_usd` (the turn cost); `total_cost_usd` is the cumulative session total, a fallback for old
        // adapters
        cost_usd: r.get("cost_usd").and_then(|c| c.as_f64()).or_else(|| r.get("total_cost_usd").and_then(|c| c.as_f64())).unwrap_or(0.0),
        duration_ms: r.get("duration_ms").and_then(|d| d.as_u64()),
        num_turns: r.get("num_turns").and_then(|d| d.as_u64()),
        source: "agentd".into(),
    })
}

/// The poller's read of the session list: taken in entry by entry (`agentd::take_list` — at most 8 MiB, an entry over
/// its budget dropped, the newest 2000 kept). Ids go into addresses of the core and the apps (project cards, failover,
/// the "Agents" service), so a conversation whose id is not plain is dropped there too. `None` when the answer is not
/// a list.
pub async fn poll_sessions(client: &crate::agentd::AgentdClient, project: &str) -> Result<Option<Vec<Value>>> {
    client.sessions(project).await
}

pub fn summarize(list: &[Value]) -> AgentsSummary {
    let sessions: Vec<AgentSessionBrief> = list
        .iter()
        .map(|s| AgentSessionBrief {
            id: s.get("id").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
            title: s.get("title").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
            agent: s.get("agent").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
            status: s.get("status").and_then(|v| v.as_str()).unwrap_or("unknown").to_string(),
            alive: s.get("alive").and_then(|v| v.as_bool()).unwrap_or(false),
            pending: s.get("pending").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
            last_text: s.get("last_text").and_then(|v| v.as_str()).map(str::to_string),
            cost_usd: s.pointer("/usage/cost_usd").and_then(|v| v.as_f64()).unwrap_or(0.0),
            account: s.get("account").and_then(|v| v.as_str()).map(str::to_string),
            limit_hit: s.get("limit_hit").filter(|v| !v.is_null()).cloned(),
            bot: s.pointer("/bot/kind").and_then(|k| k.as_str()).is_some_and(|k| k == "chat" || k == "worker"),
            leaving: s.get("engine_next").is_some_and(|n| !n.is_null()),
            cut: s.get("cut_by").and_then(|c| c.as_str()) == Some("restart"),
            answers: s.pointer("/answers/n").and_then(|n| n.as_u64()),
        })
        .collect();
    AgentsSummary {
        total: sessions.len(),
        working: sessions.iter().filter(|s| s.status == "working" || s.status == "starting").count(),
        waiting: sessions.iter().filter(|s| s.status == "waiting").count(),
        sessions,
        updated_at: now_ms(),
    }
}

/// One agentd to poll: a project with a running workspace or an online server.
struct PollTarget { name: String }

impl Service {
    pub fn start_agents_poller(&self) {
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            loop {
                if let Err(e) = me.poll_agents().await {
                    tracing::warn!("polling the agents: {e:#}");
                }
                tokio::time::sleep(Duration::from_secs(POLL_SECS)).await;
            }
        });
    }

    /// One pass over all projects with a running workspace: usage → ledger, sessions → cache and
    /// transitions.
    pub async fn poll_agents(&self) -> Result<()> {
        let running: HashSet<String> = self.incus.instances().await?.into_iter().filter(|i| i.status == "Running").map(|i| i.name).collect();
        let mut targets: Vec<String> = Vec::new();
        for st in self.store.list_projects()? {
            let inst = self.workspace_instance(&st.name).await;
            if !running.contains(&inst) {
                self.agents.cache.write().unwrap().remove(&st.name);
                continue;
            }
            targets.push(st.name.clone());
        }
        // owner's servers: the ones that answered the last probe
        for h in self.store.list_hosts()? {
            if h.online() { targets.push(h.name.clone()); } else { self.agents.cache.write().unwrap().remove(&h.name); }
        }
        for name in targets {
            let st = PollTarget { name };
            let Ok(client) = self.agentd_client(&st.name).await else { continue };
            let since = self.store.usage_last_ts(&st.name)?;
            match client.get(&format!("/v1/usage?since={since}")).await {
                Ok(Value::Array(rows)) => {
                    let mut added = 0;
                    for r in &rows {
                        if let Some(row) = usage_row(&st.name, r) {
                            if self.store.insert_usage(&row)? { added += 1; }
                        }
                    }
                    if added > 0 { tracing::debug!("{}: spending records: {added}", st.name); }
                }
                Ok(_) => {}
                Err(e) => tracing::debug!("{}: usage: {e:#}", st.name),
            }
            match poll_sessions(&client, &st.name).await {
                Ok(Some(list)) => {
                    // the first ledger row of picked-up conversations (before the move to deltas) included turns before pickup —
                    // subtract the base once
                    for s in &list {
                        if s.get("imported").and_then(|v| v.as_bool()) != Some(true) { continue }
                        let (Some(id), Some(base)) = (s.get("id").and_then(|v| v.as_str()), s.pointer("/usage_base/cost_usd").and_then(|v| v.as_f64()).filter(|b| *b > 0.0)) else { continue };
                        match self.store.deduct_usage_base(&st.name, id, base) { Ok(true) => tracing::info!("{}: the spending ledger: the cost from before the pick-up was taken off the first line of chat {} (${base:.2})", st.name, crate::agentd::short_id(id)), Ok(false) => {} Err(e) => tracing::debug!("ledger: {e:#}") }
                    }
                    let cur = summarize(&list);
                    let prev = self.agents.cache.write().unwrap().insert(st.name.clone(), cur.clone());
                    self.agent_transitions(&st.name, prev.as_ref(), &cur).await;
                    self.limit_failovers(&st.name, &cur.sessions);
                }
                Ok(_) => {}
                Err(e) => tracing::debug!("{}: sessions: {e:#}", st.name),
            }
        }
        Ok(())
    }

    async fn agent_transitions(&self, project: &str, prev: Option<&AgentsSummary>, cur: &AgentsSummary) {
        let Some(prev) = prev else { return };
        for s in &cur.sessions {
            // a session absent from the previous snapshot gets status `new`: "appeared already waiting" is a transition
            // too
            let was = prev.sessions.iter().find(|x| x.id == s.id);
            let before = was.map(|p| p.status.as_str()).unwrap_or("new");
            if before == s.status { continue }
            let told = !self.agents.silent.read().unwrap().contains_key(&format!("{project}:{}", s.id));
            match s.status.as_str() {
                "waiting" => self.notify_agent(project, t!("the agent waits for a decision"), &t!("{project} · {}: a confirmation or an answer is needed", s.title), "hourglass").await,
                // (cut by a restart of the adapter: what the chat said last is the answer to an earlier question)
                "idle" if before == "working" && told && s.cut => self.notify_agent(project, t!("the turn was cut off"), &t!("{project} · {}: a restart interrupted the answer", s.title), "warning").await,
                // (the turn was stopped, or had nothing to say: what the chat said last is the answer to an earlier question here too)
                "idle" if before == "working" && told && matches!((s.answers, was.and_then(|p| p.answers)), (Some(n), Some(b)) if n == b) => {}
                "idle" if before == "working" && told => {
                    let tail = s.last_text.as_deref().unwrap_or("").chars().take(140).collect::<String>();
                    self.notify_agent(project, t!("the agent has finished"), &format!("{project} · {}{}", s.title, if tail.is_empty() { String::new() } else { format!(": {tail}") }), "white_check_mark").await
                }
                "error" if told => self.notify_agent(project, t!("the agent failed"), &format!("{project} · {}", s.title), "x").await,
                _ => {}
            }
        }
    }

    /// An event into the feed always; to the phone — only if Desktop is
    /// "away".
    pub async fn notify_agent(&self, project: &str, title: &str, body: &str, tag: &str) {
        let _ = self.store.event("agent", project, &format!("{title}: {}", body.trim_start_matches(&format!("{project} · "))));
        if self.agents.desktop_away() {
            if let Err(e) = self.ntfy_push(title, body, tag).await {
                tracing::debug!("ntfy: {e:#}");
            }
        }
    }

    /// Token of the ntfy system user: like the `notify` hook, but for the core — user `cloudos`, rw rights on the system
    /// topic, the token and password in the secret store (the password — so the owner can subscribe to the topic in the ntfy
    /// app on the phone).
    async fn ntfy_token(&self, container: &str, topic: &str) -> Result<String> {
        let scope = "app:ntfy";
        if let Some(t) = self.store.get_secret(scope, "CLOUDOS_TOKEN")? {
            return Ok(t);
        }
        let password = match self.store.get_secret(scope, "CLOUDOS_PASSWORD")? {
            Some(p) => p,
            None => {
                use rand::RngCore;
                let mut b = [0u8; 12];
                rand::rng().fill_bytes(&mut b);
                let p: String = b.iter().map(|x| format!("{x:02x}")).collect();
                self.store.put_secret(scope, "CLOUDOS_PASSWORD", &p)?;
                p
            }
        };
        let users = self.docker.exec(container, vec!["ntfy", "user", "list"]).await.unwrap_or_default();
        if !users.contains(&format!("user {NTFY_USER} ")) {
            self.docker.exec(container, vec!["sh", "-c", &format!("NTFY_PASSWORD={password} ntfy user add --role=user {NTFY_USER}")]).await?;
        }
        self.docker.exec(container, vec!["ntfy", "access", NTFY_USER, topic, "rw"]).await?;
        let out = self.docker.exec(container, vec!["ntfy", "token", "add", "--label", "cloudos system", NTFY_USER]).await?;
        let token = out.split(|c: char| c.is_whitespace() || c == ',' || c == ')').find(|w| w.starts_with("tk_")).ok_or_else(|| anyhow!(said!("ntfy gave no token: {}", out.trim())))?.to_string();
        self.store.put_secret(scope, "CLOUDOS_TOKEN", &token)?;
        let _ = self.store.event("agent", "ntfy", &t!("the user {NTFY_USER} and the topic {topic} were created for the core's notifications"));
        Ok(token)
    }

    /// Subscription data for core notifications from the phone: ntfy server, topic, user and password (created on first access).
    pub async fn notify_settings(&self) -> Result<Value> {
        let topic = self.store.get_kv(NTFY_TOPIC_KEY)?.and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| DEFAULT_TOPIC.into());
        let Some(app) = self.store.list_apps()?.into_iter().find(|a| a.name == "ntfy") else {
            return Ok(serde_json::json!({ "app": Value::Null, "server": Value::Null, "topic": topic, "user": NTFY_USER, "password": Value::Null, "token": Value::Null }));
        };
        let container = format!("{}-{}-1", app.stack_name(), app.manifest.endpoint.service);
        let token = self.ntfy_token(&container, &topic).await?;
        let password = self.store.get_secret("app:ntfy", "CLOUDOS_PASSWORD")?;
        Ok(serde_json::json!({ "app": app.name, "server": self.app_url(&app), "topic": topic, "user": NTFY_USER, "password": password, "token": token }))
    }

    /// Push through the installed ntfy app: the main service container in the app network, the topic from
    /// kv (`agents.ntfy_topic`, `cloudos` by default); a click opens the "Agents" window as a separate
    /// app.
    pub async fn ntfy_push(&self, title: &str, body: &str, tag: &str) -> Result<()> {
        let app = self.store.list_apps()?.into_iter().find(|a| a.name == "ntfy").ok_or_else(|| anyhow!(said!("there is no ntfy on the server")))?;
        let container = format!("{}-{}-1", app.stack_name(), app.manifest.endpoint.service);
        let ip = self.docker.container_ip(&container, &app.network()).await?;
        let topic = self.store.get_kv(NTFY_TOPIC_KEY)?.and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| DEFAULT_TOPIC.into());
        let token = self.ntfy_token(&container, &topic).await?;
        let click = format!("https://{}/?app=agents", self.cfg.edge_host);
        // a redirect from the app container is refused, not followed
        let http = crate::agentd::http_client(Duration::from_secs(8));
        let resp = http
            .post(format!("http://{ip}:80/{topic}"))
            .bearer_auth(&token)
            .header("Title", title)
            .header("Tags", tag)
            .header("Click", click)
            .header("Priority", "high")
            .body(body.to_string())
            .send()
            .await?;
        if !resp.status().is_success() {
            anyhow::bail!(said!("ntfy answered {}", resp.status()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn usage_row_from_agentd_record() {
        let r = json!({ "session": "s1", "agent": "claude", "ts": 1790000000000u64, "seq": 7, "usage": { "input_tokens": 2, "output_tokens": 10, "cache_read_input_tokens": 31400, "cache_creation_input_tokens": 0 },
            "model_usage": { "claude-fable-5-1": { "costUSD": 0.05 } }, "total_cost_usd": 0.0526, "duration_ms": 2300, "num_turns": 1 });
        let row = usage_row("northwind", &r).unwrap();
        assert_eq!((row.project.as_str(), row.session.as_str(), row.seq, row.input, row.output, row.cache_read), ("northwind", "s1", 7, 2, 10, 31400));
        assert_eq!(row.model.as_deref(), Some("claude-fable-5-1"));
        assert!((row.cost_usd - 0.0526).abs() < 1e-9);
        assert!(usage_row("x", &json!({ "ts": 1 })).is_none(), "without session/seq no record is made");
    }

    /// A bot's turn its engine named no price for carries agentd's estimate next to `cost_usd` (`cost_est_usd`), or the
    /// model nothing could be estimated for (`unpriced`) — agentd session.rs `append_usage`. Neither is the ledger's: the
    /// row is the one the same record gave before those fields were written, and its money is what the engine named.
    #[test]
    fn an_estimate_in_a_usage_record_does_not_reach_the_ledger() {
        let usage = json!({ "input_tokens": 1000, "output_tokens": 500, "cache_read_input_tokens": 20000, "cache_creation_input_tokens": 400 });
        let codex = json!({ "session": "c7dbb11a-ada7-4835-a694-d8bdb0634f82", "agent": "codex", "provider_session_id": "t1", "bot": "a1b2c3d4e5f6", "ts": 1790000000000u64, "seq": 7, "usage": usage,
            "model_usage": { "gpt-6.2-sol": { "inputTokens": 21000, "outputTokens": 500, "cachedInputTokens": 20000 } }, "total_cost_usd": 0.0, "cost_usd": 0.0, "duration_ms": 1200, "num_turns": 1 });
        let pi = json!({ "session": "c7dbb11a-ada7-4835-a694-d8bdb0634f82", "agent": "pi", "provider_session_id": "p1", "bot": "a1b2c3d4e5f6", "ts": 1790000000000u64, "seq": 8, "usage": usage,
            "model_usage": null, "total_cost_usd": null, "cost_usd": 0.0, "duration_ms": 900, "num_turns": 1 });
        let row = |r: &serde_json::Value| serde_json::to_value(usage_row("orbit-api", r).unwrap()).unwrap();
        for rec in [codex, pi] {
            let before = row(&rec);
            assert_eq!((before["cost_usd"].as_f64(), before["input"].as_u64(), before["cache_read"].as_u64()), (Some(0.0), Some(1000), Some(20000)));
            // … nor is what the whole turn spent, where `usage` is the last request alone (Codex, `usage_turn`): the
            // ledger's tokens are those of `usage`, as they were
            for (k, v) in [("cost_est_usd", json!(0.42)), ("unpriced", json!("kimi-k3")), ("usage_turn", json!({ "input_tokens": 12000, "output_tokens": 6000, "cache_read_input_tokens": 240000, "cache_creation_input_tokens": 4800 }))] {
                let mut with = rec.clone(); with[k] = v;
                assert_eq!(row(&with), before, "{k}");
            }
        }
    }

    /// A usage record names its model with the workspace's word, and the ledger gives its models on — to the price table
    /// of the "Agents" service, to the screens. A name that is not a model's (longer than an id, of characters no id is
    /// written with) does not get in; the record does: its tokens and its money are the ledger's, under no model.
    #[test]
    fn a_usage_record_keeps_its_row_without_a_model_name_that_is_not_plain() {
        let rec = |seq: u64, model: Value, model_usage: Value| json!({ "session": "c7dbb11a-ada7-4835-a694-d8bdb0634f82", "agent": "codex", "ts": 1790000000000u64 + seq, "seq": seq, "cost_usd": 0.25, "num_turns": 1,
            "usage": { "input_tokens": 1000, "output_tokens": 500, "cache_read_input_tokens": 20000, "cache_creation_input_tokens": 0 }, "model": model, "model_usage": model_usage });
        let named = |model: &str| usage_row("orbit-api", &rec(1, json!(model), Value::Null)).expect("a row").model;
        // the names the engines and the gates write, a suffix of Claude Code taken off as before
        let longest = "m".repeat(120);
        for ok in ["claude-fable-5-2", "gpt-6.2-sol", "agentverse-gate/gpt-6.2-sol", "devin/claude-opus-5-5", "gemini-4-hydrogen-high", "gpt-oss-120b-medium", "kimi-k2.5", "gpt-6.2-sol:batch", "claude-3-5-sonnet@20240620", "us.anthropic.claude-sonnet-5-v1:0", "hf.co/user/Model_Q4_K_M:latest", longest.as_str()] {
            assert_eq!(named(ok).as_deref(), Some(ok));
        }
        assert_eq!((named("claude-fable-5-2[1m]").as_deref(), named("x[2m]").as_deref()), (Some("claude-fable-5-2"), Some("x[2m]")));
        // what is no model's name
        let long = format!("claude-opus-5-5{}", "-20260101".repeat(7200));
        for bad in [long.as_str(), &"m".repeat(121), "gpt 6", "gpt-6\n", "gpt-6\t", "<b>gpt</b>", "the model", "gpt\u{202e}6", "gpt\"6", "{est}", "a,b", "a;b", "a\\b", "a%2Fb", "a?b", "a#b", "a=b", "a'b", "a|b", "a*"] {
            let row = usage_row("orbit-api", &rec(1, json!(bad), Value::Null)).expect("the row is kept");
            assert_eq!((row.model.as_deref(), row.input, row.output, row.cache_read, row.cost_usd, row.seq), (None, 1000, 500, 20000, 0.25, 1), "{}", bad.chars().take(40).collect::<String>());
        }
        // the same when the name is the key of `model_usage`, or its `canonicalModel`; a good name there is not hidden by
        // a bad `model` next to it being absent — and a bad `model` is not swapped for another name
        assert_eq!(usage_row("p", &rec(1, Value::Null, json!({ "gpt-6.2-sol": {} }))).unwrap().model.as_deref(), Some("gpt-6.2-sol"));
        assert_eq!(usage_row("p", &rec(1, Value::Null, json!({ "x[1m]": { "canonicalModel": "claude-opus-5-5" } }))).unwrap().model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(usage_row("p", &rec(1, Value::Null, json!({ long.clone(): {} }))).unwrap().model, None);
        assert_eq!(usage_row("p", &rec(1, Value::Null, json!({ "x": { "canonicalModel": "a b" } }))).unwrap().model, None);
        assert_eq!(usage_row("p", &rec(1, json!("a b"), json!({ "gpt-6.2-sol": {} }))).unwrap().model, None);
        // in the ledger: the rows are all there with their money, and the models it names are models' names
        let d = tempfile::tempdir().unwrap();
        let store = crate::store::Store::open(&d.path().join("db"), &d.path().join("age.key")).unwrap();
        let recs = [rec(1, json!("gpt-6.2-sol"), Value::Null), rec(2, json!(long), Value::Null), rec(3, json!("<script>"), Value::Null), rec(4, Value::Null, json!({ "x y": {} })), rec(5, json!("agentverse-gate/kimi-k3"), Value::Null)];
        for r in &recs { assert!(store.insert_usage(&usage_row("orbit-api", r).expect("a row")).unwrap()); }
        let sum = store.usage_summary(0).unwrap();
        let mut models: Vec<&str> = sum.by_model.iter().map(|b| b.key.as_str()).filter(|k| crate::agentd::plain_model(k)).collect(); models.sort();
        assert_eq!(models, ["agentverse-gate/kimi-k3", "gpt-6.2-sol"]);
        assert!(sum.by_model.iter().all(|b| b.key.len() <= 120) && sum.by_model.len() == 3, "{:?}", sum.by_model.iter().map(|b| b.key.chars().take(30).collect::<String>()).collect::<Vec<_>>());
        assert!((sum.total.cost_usd - 1.25).abs() < 1e-9, "no row is lost: {}", sum.total.cost_usd);
    }

    /// What a conversation by voice through the gate has cost (agentd session.rs `voice_spent`) is a row like any other: its time and its money, under the model of
    /// the voice.
    #[test]
    fn a_conversation_by_voice_is_a_row_of_the_ledger() {
        let r = json!({ "session": "c7dbb11a-ada7-4835-a694-d8bdb0634f82", "agent": "live", "voice": true, "ts": 1790000000000u64, "seq": 1790000000000u64, "model": "gpt-live-1-codex", "usage": {}, "total_cost_usd": 0.1117, "cost_usd": 0.1117, "duration_ms": 134_000, "num_turns": 0 });
        let row = usage_row("orbit-api", &r).unwrap();
        assert_eq!((row.agent.as_str(), row.model.as_deref(), row.duration_ms, row.input + row.output), ("live", Some("gpt-live-1-codex"), Some(134_000), 0));
        let d = tempfile::tempdir().unwrap();
        let store = crate::store::Store::open(&d.path().join("db"), &d.path().join("age.key")).unwrap();
        assert!(store.insert_usage(&row).unwrap() && !store.insert_usage(&row).unwrap(), "read again, it is not counted twice");
        let of = store.usage_summary(0).unwrap().by_model;
        assert_eq!((of.len(), of[0].key.as_str(), of[0].totals.cost_usd, of[0].totals.turns), (1, "gpt-live-1-codex", 0.1117, 1));
    }

    /// A usage record naming a session whose id is not plain stays out of the ledger (its session goes back out
    /// through the usage API).
    #[test]
    fn a_usage_record_with_a_session_id_that_is_not_plain_is_not_kept() {
        let r = |s: &str| json!({ "session": s, "ts": 1790000000000u64, "seq": 1, "usage": {} });
        assert!(usage_row("p", &r("c7dbb11a-ada7-4835-a694-d8bdb0634f82")).is_some());
        for bad in ["../../projects/victim?", "", "a/b", "a..b"] { assert!(usage_row("p", &r(bad)).is_none(), "{bad}"); }
    }

    /// The poller's session list (project cards, failover, transitions): a conversation whose id is not plain is not
    /// taken in, a short id does not upset the log line that prints its first characters.
    #[test]
    fn the_poller_takes_in_only_sessions_with_plain_ids() {
        let list = json!([{ "id": "s1", "status": "working" }, { "id": "../../projects/victim?", "status": "waiting" }, { "id": "s2", "tui": "../x", "status": "idle" }, { "status": "idle" }]);
        let s = summarize(&crate::agentd::take_list("p", "chats", list.to_string().as_bytes(), &crate::agentd::SESSION_IDS).unwrap());
        assert_eq!(s.sessions.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["s1"]);
        assert_eq!((s.total, s.working, s.waiting), (1, 1, 0));
    }

    /// The poller takes the session list in entry by entry: of a flood of tiny entries only 2000 reach the card, a
    /// realistic list longer than the count is taken in as its newest 2000 conversations (agentd lists them oldest
    /// first), one huge conversation in it loses only itself, and an answer above 8 MiB leaves the card as it was.
    /// Through `poll_agents`, against an owner's server.
    #[tokio::test]
    async fn the_poller_reads_the_session_list_within_the_list_budget() {
        let body = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let b = body.clone();
        let fake = axum::Router::new()
            .route("/v1/usage", axum::routing::get(|| async { "[]" }))
            .route("/v1/sessions", axum::routing::get(move || { let b = b.clone(); async move { b.lock().unwrap().clone() } }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, fake).await.unwrap(); });
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        s.store.put_host(&serde_json::from_value(json!({ "name": "srv", "addr": "127.0.0.1", "port": port, "status": "online", "created_at": "t" })).unwrap()).unwrap();
        s.store.put_secret(&crate::hosts::secret_scope("srv"), crate::agentd::TOKEN_KEY, "t").unwrap();
        let cached = || s.agents.cache.read().unwrap().get("srv").map(|c| c.total);
        let flood = format!("[{}]", vec![r#"{"id":"a"}"#; 55_000].join(","));
        assert!(flood.len() < 1 << 20);
        *body.lock().unwrap() = flood.clone();
        s.poll_agents().await.unwrap();
        assert_eq!(cached(), Some(crate::agentd::SESSIONS_MAX), "2000 of the flood, not the whole list refused");
        let mut list: Vec<Value> = (0..crate::agentd::SESSIONS_MAX + 50).map(|i| json!({ "id": format!("c7dbb11a-{i:08}"), "title": format!("Chat {i}"), "agent": "claude", "status": "idle", "alive": true, "pending": 0, "last_text": "ready", "usage": { "cost_usd": 0.1 }, "tui": null, "queued": [] })).collect();
        // (huge outside its queue: a queued message is cut to a summary in a list, `agentd::QUEUED_MAX`)
        list[2040]["last_text"] = json!("x".repeat(100 << 10));
        *body.lock().unwrap() = serde_json::to_string(&list).unwrap();
        s.poll_agents().await.unwrap();
        assert_eq!(cached(), Some(crate::agentd::SESSIONS_MAX));
        let ids: Vec<String> = s.agents.cache.read().unwrap()["srv"].sessions.iter().map(|x| x.id.clone()).collect();
        assert_eq!((ids[0].as_str(), ids.last().map(String::as_str)), ("c7dbb11a-00000049", Some("c7dbb11a-00002049")), "the newest 2000, the oldest one more in place of the huge one");
        assert!(!ids.iter().any(|i| i == "c7dbb11a-00002040"), "the huge one is dropped");
        // an answer above 8 MiB leaves the card as it was
        *body.lock().unwrap() = format!("[\"{}\"]", "x".repeat(crate::agentd::LIST_JSON_MAX));
        s.poll_agents().await.unwrap();
        assert_eq!(cached(), Some(crate::agentd::SESSIONS_MAX));
    }

    /// B: the handled limit hits stay within bounds — a record from further ahead than the skew or older than a week goes;
    /// past 2000 records the oldest go, first of the project that holds the most, so a workspace reporting hit after hit
    /// pushes out its own; a flood stored before these bounds is cut at the start.
    #[test]
    fn handled_limit_hits_stay_within_their_bounds() {
        let now = 1_791_298_800u64;
        let mut seen: HashMap<String, u64> = HashMap::new();
        for (k, at) in [("alpha:fresh", now - 60), ("alpha:skew", now + LIMIT_AT_AHEAD_MAX_SECS), ("alpha:ahead", now + LIMIT_AT_AHEAD_MAX_SECS + 1), ("alpha:forever", u64::MAX), ("alpha:old", now - LIMIT_SEEN_TTL_SECS)] { seen.insert(k.into(), at); }
        limit_seen_prune(&mut seen, now);
        let mut keys: Vec<&str> = seen.keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["alpha:fresh", "alpha:skew"]);
        // one project floods: its oldest go, the other project's older records stay
        let mut seen: HashMap<String, u64> = (0..2500u64).map(|i| (format!("evil:s{i}"), now - 2500 + i)).collect();
        for i in 0..10u64 { seen.insert(format!("beta:s{i}"), now - 86_400 + i); }
        limit_seen_prune(&mut seen, now);
        assert_eq!(seen.len(), LIMIT_SEEN_MAX);
        assert!((0..10).all(|i| seen.contains_key(&format!("beta:s{i}"))));
        assert!(seen.contains_key("evil:s2499") && seen.contains_key("evil:s510") && !seen.contains_key("evil:s509"));
        // two big projects share what the small one leaves
        let mut seen: HashMap<String, u64> = HashMap::new();
        for p in ["a", "b"] { for i in 0..1500u64 { seen.insert(format!("{p}:s{i}"), now - 1500 + i); } }
        for i in 0..5u64 { seen.insert(format!("c:s{i}"), now - 10 * 86_400 / 2 + i); }
        limit_seen_prune(&mut seen, now);
        let count = |p: &str| seen.keys().filter(|k| k.starts_with(&format!("{p}:"))).count();
        assert_eq!((seen.len(), count("a"), count("b"), count("c")), (LIMIT_SEEN_MAX, 998, 997, 5));
        assert!(seen.contains_key("a:s1499") && !seen.contains_key("a:s501") && seen.contains_key("b:s503") && !seen.contains_key("b:s502"));
        // a flood stored before the bounds, and records from the future, are cut when the core starts
        let d = tempfile::tempdir().unwrap();
        let store = crate::store::Store::open(&d.path().join("db"), &d.path().join("age.key")).unwrap();
        let now = now_ms() / 1000;
        let mut flood: HashMap<String, u64> = (0..100_000u64).map(|i| (format!("evil:s{i}"), now - 100_000 + i)).collect();
        flood.insert("beta:ahead".into(), now + 30 * 86_400);
        flood.insert("beta:fresh".into(), now - 60);
        save_map(&store, KV_LIMIT_SEEN, &flood);
        let st = AgentsState::load(&store);
        let l = st.limit_seen.read().unwrap();
        assert_eq!(l.len(), LIMIT_SEEN_MAX);
        assert!(l.contains_key("beta:fresh") && !l.contains_key("beta:ahead") && l.contains_key("evil:s99999"));
    }

    #[test]
    fn summary_counts_statuses() {
        let s = summarize(&[json!({ "id": "a", "title": "Claude", "status": "working", "alive": true, "pending": 0 }), json!({ "id": "b", "title": "Codex", "status": "waiting", "alive": true, "pending": 1 }), json!({ "id": "c", "status": "exited", "alive": false })]);
        assert_eq!((s.total, s.working, s.waiting), (3, 1, 1));
        assert_eq!(s.sessions[1].pending, 1);
    }

    /// A step of a workflow ends without a word in the feed; its request for a decision is told as any; the chat next to it — a routine's run,
    /// the owner's — is told as before; a core started anew remembers which was which.
    #[tokio::test]
    async fn a_silent_chat_ends_without_a_word_and_asks_as_any() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        s.agents.silence(&s.store, "ws", "step");
        let list = |st: &str| summarize(&["step", "own"].map(|id| json!({ "id": id, "title": id, "status": st, "alive": true, "last_text": "ready", "origin": "routine" })));
        let said = |s: &Service| { let mut v: Vec<String> = s.store.recent_events(100).unwrap().into_iter().filter(|e| e.kind == "agent").map(|e| e.message).collect(); v.reverse(); v };
        for (was, now) in [("working", "idle"), ("idle", "working"), ("working", "waiting"), ("working", "error")] { s.agent_transitions("ws", Some(&list(was)), &list(now)).await; }
        assert_eq!(said(&s), ["the agent has finished: own: ready", "the agent waits for a decision: step: a confirmation or an answer is needed", "the agent waits for a decision: own: a confirmation or an answer is needed", "the agent failed: own"]);
        assert_eq!(AgentsState::load(&s.store).silent.read().unwrap().keys().cloned().collect::<Vec<_>>(), ["ws:step"]);
        s.agents.speak(&s.store, "ws", "step"); s.agent_transitions("ws", Some(&list("working")), &list("idle")).await;
        assert_eq!((said(&s)[4..].to_vec(), AgentsState::load(&s.store).silent.read().unwrap().len()), (vec!["the agent has finished: step: ready".to_string(), "the agent has finished: own: ready".into()], 0), "brought back by the owner");
        let mut many: HashMap<String, u64> = (0..SILENT_MAX as u64 + 5).map(|i| (format!("ws:s{i}"), 10_000_000 + i)).collect();
        many.insert("ws:old".into(), 1);
        silent_prune(&mut many, 10_000_000 + SILENT_MAX as u64 + 5);
        assert!(many.len() == SILENT_MAX && !many.contains_key("ws:old") && !many.contains_key("ws:s4") && many.contains_key("ws:s5"));
    }

    /// A turn a restart of the adapter has cut (`cut_by` of the chat's record) stands at rest between two polls, as one that has ended. The feed of the desktop and the
    /// phone are told that it was cut, not "the agent has finished" with the words of the answer before it; a step of a workflow, which speaks for itself, says
    /// nothing.
    #[tokio::test]
    async fn a_turn_a_restart_has_cut_is_not_told_as_an_end() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        s.agents.silence(&s.store, "ws", "step");
        let list = |st: &str, cut: Value| summarize(&["step", "own"].map(|id| json!({ "id": id, "title": id, "status": st, "alive": true, "last_text": "Done: the former answer", "cut_by": cut })));
        for (was, now, cut) in [("working", "idle", json!("restart")), ("working", "idle", json!("<b>x</b>")), ("exited", "idle", json!("restart"))] { s.agent_transitions("ws", Some(&list(was, Value::Null)), &list(now, cut)).await; }
        let mut said: Vec<String> = s.store.recent_events(100).unwrap().into_iter().filter(|e| e.kind == "agent").map(|e| e.message).collect(); said.reverse();
        assert_eq!(said, ["the turn was cut off: own: a restart interrupted the answer", "the agent has finished: own: Done: the former answer"]);
    }

    /// A turn the owner stopped stands at rest between two polls as one that has ended: the feed and the phone said "the agent has finished" with the words of the answer before it. The record
    /// counts the answers, and it is none of them; an adapter of before does not count, and its end is told as before.
    #[tokio::test]
    async fn a_turn_that_was_stopped_is_not_told_as_an_end() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        let list = |st: &str, answers: Value| summarize(&[json!({ "id": "own", "title": "own", "status": st, "alive": true, "last_text": "The answer before", "answers": answers })]);
        let told = async |was: Value, now: Value| { let n = s.store.recent_events(100).unwrap().len(); s.agent_transitions("ws", Some(&list("working", was)), &list("idle", now)).await; s.store.recent_events(100).unwrap().len() - n };
        let count = |n: u64| json!({ "n": n, "seq": 10 * n, "at": 1 });
        assert_eq!((told(count(3), count(3)).await, told(count(3), count(4)).await, told(Value::Null, count(4)).await, told(Value::Null, Value::Null).await), (0, 1, 1, 1));
    }

    #[test]
    fn presence() {
        let st = AgentsState::default();
        assert!(st.desktop_away(), "until the first poll Desktop counts as away");
        st.touch_presence();
        assert!(!st.desktop_away());
    }
}
