//! Account pool and auto-switching on limits. The fact of a limit hit is set by agentd (`limit_hit` in the session meta:
//! a `rejected` rate_limit_event or a turn error with limit text); the core's agent poller sees the new mark, blocks the
//! account (until `resets_at` as far as the core can confirm it), takes the next pool account of the same provider,
//! reassigns the session the same way as a manual reassignment (stop → resume with reassign), repeating the owner's last
//! request (not while a spending limit of the core stops the project's turns, or the limits cannot be read: budgets.rs)
//! and leaving a note in the conversation. At session and routine start a blocked default account is also replaced with
//! a free one from the pool. Blocks survive a core restart (kv `agents.blocked`). Everything a limit report says comes
//! from the workspace: the account, the reset time, the moment and the number of hits — so what one workspace can make
//! the core do about them is bounded.
use crate::accounts::Account;
use crate::model::AgentSessionBrief;
use crate::service::Service;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::HashMap;

/// Without `resets_at` the account is blocked for an hour: the five-hour window usually releases earlier, the weekly
/// one is checked by the limits
pub const DEFAULT_BLOCK_SECS: u64 = 3600;
/// An Antigravity account without `resets_at` is blocked for half an hour. agy reports no quotas, so nothing checks the block
/// afterwards the way the limits check a Claude or Codex account: a block too long keeps a recovered account out of the pool
/// with no way to notice, one too short costs a single refused turn and one more move. The reset is usually named (Google:
/// "Your quota will reset after 1h43m56s.") and is used then; without it — the longest wait the gate itself gives an
/// exhausted Antigravity credential that named no reset (30 min).
pub const AGY_DEFAULT_BLOCK_SECS: u64 = 1800;

/// How long an account of this provider stays blocked after a limit hit that named no reset time
pub fn default_block_secs(provider: &str) -> u64 { if provider == "antigravity" { AGY_DEFAULT_BLOCK_SECS } else { DEFAULT_BLOCK_SECS } }

/// The longest block a limit hit can set: the reset time comes from the adapter, i.e. from the workspace, and the longest
/// window of a subscription is a week — a day more for clock and rounding.
pub const MAX_BLOCK_SECS: u64 = 8 * 86_400;
/// Account switches after limit hits one project may cause in an hour: an adapter reporting hit after hit must not walk
/// the whole pool.
pub const MAX_SWITCHES_PER_HOUR: usize = 6;

/// New limit hits of one workspace acted on in one poll: every hit costs a task, a read of the accounts, a note and
/// maybe a notification; the rest wait for the next poll.
pub const LIMIT_HITS_PER_POLL: usize = 3;
/// Notifications and feed events about limit hits: at most one per project and kind in this period (the note in the
/// conversation itself goes every time).
pub const LIMIT_NOTICE_EVERY_SECS: u64 = 600;
/// The core's own reading of an account's usage (`pool_used`, its fullest window in percent) at or above this confirms a
/// reported limit: the reported reset is believed (within `MAX_BLOCK_SECS`).
pub const USED_CONFIRMS_PCT: f64 = 90.0;
/// A reading below this says the account is not exhausted: a reported limit blocks it for `CONTRADICTED_BLOCK_SECS` at
/// most.
pub const USED_CONTRADICTS_PCT: f64 = 50.0;
pub const CONTRADICTED_BLOCK_SECS: u64 = 600;
/// Pool accounts a project may get after limit hits in one day (UTC) that were never handed to it before: a workspace
/// reporting hit after hit must not collect the pool. Past it — a note and a notification, no switch.
pub const NEW_HANDOUTS_PER_DAY: u32 = 2;
/// kv: the new hand-outs of the day — `{"day": <days since the epoch>, "projects": {"<project>": <count>}}`.
pub const KV_NEW_HANDOUTS: &str = "agents.new_handouts";

/// What the core does about one limit hit an adapter reported. The account, the engine and the reset time come from
/// the adapter.
#[derive(Debug, PartialEq)]
pub enum LimitPlan {
    /// The adapter named an account the core never handed to this project: nothing is blocked, nothing is switched.
    Foreign(String),
    /// Act on the hit: `current` — the account the conversation reaches its model through (None — the gate, or another
    /// engine's sign-in), to be blocked (`limit_block_until`); the next pool account of `provider` is looked for.
    Honour { current: Option<String>, provider: Option<String> },
}

/// The plan for a limit hit of a conversation of engine `agent` in `project` that names account `named`. A named account
/// counts only when `handed` records it for this project.
pub fn limit_plan(project: &str, agent: &str, named: Option<&str>, accounts: &[Account], handed: &crate::accounts::Handed) -> LimitPlan {
    let named = named.filter(|id| !id.is_empty());
    if let Some(id) = named {
        if !handed.get(id).map(|ps| ps.iter().any(|p| p == project)).unwrap_or(false) { return LimitPlan::Foreign(id.to_string()) }
    }
    // the account the conversation reaches its model through: a sign-in of another engine (a Claude project default under an
    // Antigravity conversation) is not blocked for this limit — the conversation runs through the gate
    let cur = named.and_then(|id| accounts.iter().find(|a| a.id == id)).filter(|a| account_fits(agent, &a.provider));
    let provider = cur.map(|a| a.provider.clone()).or_else(|| provider_of_agent(agent).map(str::to_string));
    LimitPlan::Honour { current: cur.map(|a| a.id.clone()), provider }
}

/// Until when an account a limit hit names is blocked — for every project, so only as long as the core can confirm it
/// itself: with its own reading of the account's usage (`used`, `pool_used`) at or above `USED_CONFIRMS_PCT`, until the
/// reported reset `resets_at` (else the provider's default), within `MAX_BLOCK_SECS`; with no reading (an Antigravity
/// account, a key, a reading that failed) or one between, at most the provider's default (`default_block_secs`); with a
/// reading below `USED_CONTRADICTS_PCT`, at most `CONTRADICTED_BLOCK_SECS`. Never before `now`.
pub fn limit_block_until(provider: &str, resets_at: Option<u64>, used: Option<f64>, now: u64) -> u64 {
    let longest = match used {
        Some(u) if u >= USED_CONFIRMS_PCT => MAX_BLOCK_SECS,
        Some(u) if u < USED_CONTRADICTS_PCT => CONTRADICTED_BLOCK_SECS,
        _ => default_block_secs(provider),
    };
    resets_at.unwrap_or(now + default_block_secs(provider)).clamp(now, now + longest)
}

/// Why a conversation stays on its account after a limit hit.
#[derive(Debug, PartialEq)]
pub enum StayWhy {
    /// Its account is outside the pool: a manual choice is the owner's will.
    NotInPool,
    /// No free account of its provider in the pool.
    NoFreeAccount,
    /// The project's hourly budget (`MAX_SWITCHES_PER_HOUR`) is spent: nothing is blocked either, the hit is only noted.
    BudgetSpent,
    /// The next free account was never handed to this project, and the project has had `NEW_HANDOUTS_PER_DAY` such today.
    NewHandoutsSpent,
}

/// What the core does about one limit hit it honours.
#[derive(Debug, PartialEq)]
pub enum LimitStep {
    /// Block the account (id, until) if any, and move the conversation to the next pool account.
    Switch { block: Option<(String, u64)> },
    /// Block the account (id, until) if any; the conversation stays and gets a note.
    Stay { block: Option<(String, u64)>, why: StayWhy },
}

/// The decision about one limit hit of `project`: `cur` — the account it names, handed to the project (`limit_plan`),
/// blocked until `block_until` (`limit_block_until`); `next` — the next free pool account (None — none, or none looked
/// for); `handed_here` — `next` was handed to this project before. A block or a move takes one from the project's hourly
/// budget in `switches` (`take_switch`): with the budget spent nothing is blocked or moved. A move to an account new to
/// the project takes one of the project's `NEW_HANDOUTS_PER_DAY` in `handouts` (project → today's count); with those spent
/// the conversation stays. A hit with nothing to block and nowhere to go costs nothing.
#[allow(clippy::too_many_arguments)]
pub fn limit_step(project: &str, cur: Option<&Account>, block_until: Option<u64>, next: Option<&Account>, handed_here: bool, switches: &mut HashMap<String, Vec<u64>>, handouts: &mut HashMap<String, u32>, now: u64) -> LimitStep {
    let block = cur.zip(block_until).map(|(a, until)| (a.id.clone(), until));
    let stay = match (cur, next) {
        (Some(a), _) if !a.pool => Some(StayWhy::NotInPool),
        (_, None) => Some(StayWhy::NoFreeAccount),
        (_, Some(_)) if !handed_here && handouts.get(project).copied().unwrap_or(0) >= NEW_HANDOUTS_PER_DAY => Some(StayWhy::NewHandoutsSpent),
        (_, Some(_)) => None,
    };
    if block.is_none() { if let Some(why) = stay { return LimitStep::Stay { block: None, why } } }
    if !take_switch(switches, project, now) { return LimitStep::Stay { block: None, why: StayWhy::BudgetSpent } }
    if let Some(why) = stay { return LimitStep::Stay { block, why } }
    if !handed_here { *handouts.entry(project.to_string()).or_default() += 1; }
    LimitStep::Switch { block }
}

/// Today's new hand-outs per project from kv `KV_NEW_HANDOUTS` (`day` — days since the epoch): none stored, or another
/// day's — none yet; None — a record that cannot be read (no new hand-out is allowed then).
pub fn handouts_of_day(stored: Option<&Value>, day: u64) -> Option<HashMap<String, u32>> {
    let Some(v) = stored else { return Some(HashMap::new()) };
    if v.get("day")?.as_u64()? != day { return Some(HashMap::new()) }
    serde_json::from_value(v.get("projects")?.clone()).ok()
}

/// The limit hits of one poll of `project` to act on, recorded in `seen` ("project:session" → `at`): a hit is new when
/// `seen` has not got it with the same `at` (a mark without `at`, from an old agentd: when `seen` has not got the
/// conversation at all); at most `LIMIT_HITS_PER_POLL` of them, the rest wait for the next poll. A hit whose `at` lies
/// more than `LIMIT_AT_AHEAD_MAX_SECS` ahead is ignored; within that, its age counts from now at the most (`hit_stale`),
/// and it is kept as reported so that the next poll knows it. A stale hit is left alone. One put aside while the chat's choice of
/// another engine waited (`aside_key`) is acted on once more when the choice is gone and the mark still there — unless it is over by then
/// (`lapsed`).
pub fn limit_hits_to_act<'a>(seen: &mut HashMap<String, u64>, project: &str, sessions: &'a [AgentSessionBrief], now: u64) -> Vec<&'a AgentSessionBrief> {
    let mut out = Vec::new();
    for s in sessions {
        if out.len() >= LIMIT_HITS_PER_POLL { break }
        let Some(hit) = &s.limit_hit else { continue };
        let at = hit.get("at").and_then(Value::as_u64);
        if at.is_some_and(|at| at > now + crate::agents::LIMIT_AT_AHEAD_MAX_SECS) || hit_stale(hit, now) { continue }
        let key = format!("{project}:{}", s.id);
        let known = match at { Some(at) => seen.get(&key) == Some(&at), None => seen.contains_key(&key) };
        if known && (s.leaving || at.is_none_or(|at| seen.get(&aside_key(&key)) != Some(&at)) || lapsed(&s.agent, hit, now)) { continue }
        seen.remove(&aside_key(&key));
        seen.insert(key, at.unwrap_or(now));
        out.push(s);
    }
    out
}

/// The record next to a handled hit's own that says it was put aside: the move of its chat found the owner's choice of another engine
/// waiting (`ENGINE_FIRST`), and moved nothing. The choice may go without the chat — taken back, or dropped by the adapter at the move —,
/// and the mark of the limit stays as it was, with the same `at`: a hit handled for good would leave the chat at its limit with a free
/// account in the pool. (No id has a `/`.)
fn aside_key(key: &str) -> String { format!("{key}/aside") }

/// Whether a hit put aside is over for the core by now: it names no time of the reset, and it is older than the core itself takes such a limit to
/// last (`default_block_secs`). Its account has long been free then: to act on it would block the account for every project anew, and repeat a
/// request of that day, which nobody asks for any more.
fn lapsed(agent: &str, hit: &Value, now: u64) -> bool {
    let named = hit.get("resets_at").and_then(|r| r.as_str()).and_then(parse_rfc3339).is_some();
    !named && hit.get("at").and_then(Value::as_u64).is_some_and(|at| now.saturating_sub(at) >= default_block_secs(provider_of_agent(agent).unwrap_or_default()))
}

/// Whether a notification of `kind` about `project` may go now, by `log` ("project:kind" → when the last one went): at
/// most one per `LIMIT_NOTICE_EVERY_SECS`.
pub fn notice_due(log: &mut HashMap<String, u64>, project: &str, kind: &str, now: u64) -> bool {
    log.retain(|_, t| now.saturating_sub(*t) < LIMIT_NOTICE_EVERY_SECS);
    let key = format!("{project}:{kind}");
    if log.contains_key(&key) { return false }
    log.insert(key, now);
    true
}

/// The notifications about limit hits that went in the last `LIMIT_NOTICE_EVERY_SECS` — in memory.
fn notice_log() -> &'static std::sync::Mutex<HashMap<String, u64>> {
    static L: std::sync::OnceLock<std::sync::Mutex<HashMap<String, u64>>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}

/// Give the switch of `project` taken at `at` back to its hourly budget (`Service::limit_give_back`).
fn untake_switch(log: &mut HashMap<String, Vec<u64>>, project: &str, at: u64) {
    if let Some(ts) = log.get_mut(project) { if let Some(i) = ts.iter().rposition(|t| *t == at) { ts.remove(i); } }
}

/// Take one switch of `project` from its hourly budget in `log` (project → times of its switches); false — spent.
pub fn take_switch(log: &mut std::collections::HashMap<String, Vec<u64>>, project: &str, now: u64) -> bool {
    log.retain(|_, ts| { ts.retain(|t| now.saturating_sub(*t) < 3600); !ts.is_empty() });
    let ts = log.entry(project.to_string()).or_default();
    if ts.len() >= MAX_SWITCHES_PER_HOUR { return false }
    ts.push(now);
    true
}

/// Account switches per project in the last hour — in memory, a restart starts the count afresh.
fn switch_log() -> &'static std::sync::Mutex<std::collections::HashMap<String, Vec<u64>>> {
    static L: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, Vec<u64>>>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}

/// A provider whose usage the pool goes by (limits.rs): Claude and ChatGPT subscriptions. The quotas of Antigravity are shown to the owner alone: they are of
/// groups of models, not of the account, not every agy tells them, and to read them two commands are run in a workspace (`agy_limits`) — such an account is neither
/// ranked by usage nor blocked ahead of a hit, and nothing is run for the pool.
fn reports_usage(provider: &str) -> bool { provider != "antigravity" }

pub fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

/// The body a bot's new sign-in is turned into an environment by (`next_session_account`), as a new conversation of `agent` is
/// (`resolve_session_account`): an account named — that one; `pool` — none named: the project's default, a blocked one swapped
/// for a free one of its pool (Codex and Antigravity without one: an account of their own), as for a new conversation that
/// names none; neither — the gate (`account: ""`, no account).
pub fn next_resolution(agent: &str, account: Option<&str>, pool: bool) -> Value {
    let mut body = json!({ "agent": agent, "env": {}, "unset": [] });
    if !pool { body["account"] = json!(account.unwrap_or_default()); }
    body
}

/// How long the core waits for agentd's switch of one conversation (`next_session_account`), s.
pub const NEXT_WAIT_SECS: u64 = 60;

/// What agentd gets for a conversation's new sign-in (`next_session_account`): a reassignment of record `id` that starts nothing
/// (`spawn: false`, no request repeated) — the account the resolution came to (`""`: the gate, by the owner's word; none: the core
/// found none), its environment and what it unsets, and the note of the feed; `agent` — the engine they were found for: a chat that
/// went to another one meanwhile must not get them.
pub fn next_create(id: &str, resolved: &Value, note: &str) -> Value {
    json!({ "resume": id, "reassign": true, "spawn": false, "retry_last": false, "agent": resolved.get("agent"), "account": resolved.get("account"), "env": resolved.get("env").cloned().unwrap_or_else(|| json!({})), "unset": resolved.get("unset").cloned().unwrap_or_else(|| json!([])), "note": note })
}

/// RFC3339 "2026-10-06T15:00:00Z" (also with fractional seconds / a ±hh:mm offset) →
/// epoch seconds
pub fn parse_rfc3339(s: &str) -> Option<u64> {
    time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok().map(|t| t.unix_timestamp().max(0) as u64)
}

/// The provider whose pool an engine's conversation moves within when it has no account of its own (or one that does not carry
/// it, `account_fits`). None — an engine with no accounts of its own: pi and Oh My Pi run through the gate only, and a Claude
/// account would give them nothing they read (the retired Gemini CLI has no pool either). DeepSeek Harness reads a DeepSeek
/// key (`deepseek` — an account of the kind `api_key`, agentd dsh.rs).
pub fn provider_of_agent(agent: &str) -> Option<&'static str> {
    match agent { "claude" | "" => Some("claude"), "codex" => Some("codex"), "antigravity" => Some("antigravity"), "dsh" => Some("deepseek"), _ => None }
}

/// Whether an account carries a conversation of this engine. A subscription or key of another engine's provider does not: a
/// Claude sign-in made the project default reaches an Antigravity conversation as CLAUDE_CONFIG_DIR, which agy never reads —
/// the conversation runs through the gate, and a limit there is not that account's. The gate and other proxies carry every engine.
/// A DeepSeek key is DeepSeek Harness's alone: no other engine reads it.
pub fn account_fits(agent: &str, provider: &str) -> bool {
    const OWN: [(&str, &[&str]); 4] = [("claude", &["claude", "anthropic"]), ("codex", &["codex", "openai"]), ("antigravity", &["antigravity", "gemini", "google"]), ("deepseek", &["deepseek"])];
    match OWN.iter().find(|(_, ps)| ps.contains(&provider)) { Some((engine, _)) => provider_of_agent(agent) == Some(*engine), None => true }
}

/// Human-readable ", reset in 1 h 20 min (15:00 UTC)" from RFC3339: the relative time does not depend on the
/// reader's time zone, the absolute one is as in the limits (server UTC)
/// Why a move of a conversation to another account of the pool repeats no request now (`Service::retry_stopped`): a spending
/// limit of the core stops the project's new turns — its words —, or the limits cannot be read.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Held { Stop(String), Unread }

/// The note of a move of a conversation from account `from` to `to` after its limit (`window`, `until` — as `until_text` says
/// it), and whether the request the limit cut goes again on the new account: not while the spending limits hold the project's
/// turns or cannot be read (`held`). A bot's conversation or worker (`bot`) keeps that request at the head of its queue (agentd
/// botlimit.rs), and goes on with it once the limit lets go — its note says so; another conversation's request is the owner's
/// to repeat.
pub(crate) fn move_note(from: &str, to: &str, window: Option<&str>, until: &str, held: Option<&Held>, bot: bool) -> (String, bool) {
    let why = match (held, bot) {
        (None, _) => String::new(),
        (Some(Held::Stop(_)), true) => t!("; the request is not repeated now: the spending limit holds — the bot will repeat it when the limit lets go").into(),
        (Some(Held::Stop(e)), false) => t!("; the request is not repeated — {e}"),
        (Some(Held::Unread), true) => t!("; the request is not repeated now — the spending limits were not read: the bot will repeat it by itself").into(),
        (Some(Held::Unread), false) => t!("; the request is not repeated — the spending limits were not read").into(),
    };
    (t!("account: {from} → {to}, the limit{} is used up{until}{why}", window.map(|w| format!(" {w}")).unwrap_or_default()), held.is_none())
}

/// The fields of the note of a move at a limit (`failover_session`), beside its words (`move_note`) — for the app, the words being
/// the app of before's: `kind: "limit_move"`, `moved: true`, `account: {from, to}` — the accounts by their ids (null — the
/// project's gate), `window` of the limit, `retried` — whether the request the limit cut goes again now, `held` — what keeps it
/// from going now: `host_limit` (a spending limit of the core stops the project's turns), `unread` (the limits cannot be read).
pub(crate) fn move_data(from: Option<&str>, to: Option<&str>, window: Option<&str>, held: Option<&Held>) -> Value {
    let mut v = json!({ "kind": "limit_move", "moved": true, "account": { "from": from, "to": to }, "window": window, "retried": held.is_none() });
    if let Some(h) = held { v["held"] = json!(match h { Held::Stop(_) => "host_limit", Held::Unread => "unread" }); }
    v
}

/// … of a move at a limit that moved nothing (`nothing_moved`): `moved: false`, the account the chat stays on (`from`; `to` — null: the one it
/// would have moved to was not handed to this project, and the workspace is not told of it), and `why` — `owner` (the owner's new sign-in came
/// first: the move is late), `engine` (the owner has taken the chat to another engine, or is taking it there), `no_mark` (the limit's mark is
/// gone from the record).
pub(crate) fn not_moved_data(from: Option<&str>, why: &str) -> Value {
    json!({ "kind": "limit_move", "moved": false, "account": { "from": from, "to": null }, "why": if crate::i18n::WORDS.says(why, "the sign-in was already changed by the owner") { "owner" } else if engine_first(why).is_some() { "engine" } else { "no_mark" } })
}

/// The body of the adapter's `POST /v1/sessions` that brings conversation `id` up again on `account` (`reassign_session_account`):
/// `retry_last` — the request the limit cut goes again, before what waits in the queue (the move of the pool decides it:
/// `move_note`); `by_limit` — the core's move at a limit, with the request repeated or not (`failover_session`), not the owner's
/// by hand: agentd keeps the owner's new sign-in of a bot's conversation that waits for it, and refuses a move whose limit the
/// owner's new sign-in took off (agentd botaccount.rs); `note` — into the conversation.
pub(crate) fn reassign_body(id: &str, account: Option<&str>, retry_last: bool, by_limit: bool, note: Option<&str>) -> Value {
    json!({ "resume": id, "reassign": true, "account": account.unwrap_or_default(), "env": {}, "unset": [], "retry_last": retry_last, "by_limit": by_limit, "note": note })
}

/// The words of a move at a limit that has nothing to move (`reassign_session_account`, agentd botaccount.rs): the limit's mark
/// is gone from the record — the owner's new sign-in took it off, its pause is over, a turn went well —, the owner's new sign-in came
/// between the stop and the start (agentd's refusal), or the owner's choice of another engine came first (`ENGINE_FIRST`).
pub(crate) const NOTHING_TO_MOVE: crate::i18n::Text = text!("nothing to move");
/// … and which of the two of the last: the choice waits for the chat's next message (`engine_next` of its record), or the chat is on another
/// engine than the account is for.
const ENGINE_FIRST: [crate::i18n::Text; 2] = [text!("the chat is moving to another engine"), text!("the chat is already on another engine")];
fn engine_first(why: &str) -> Option<&'static str> { ENGINE_FIRST.into_iter().find(|w| w.within(why)).map(crate::i18n::Text::now) }

/// The note of a move at the limit of account `from` (`until` — as `until_text` says it) that has nothing to move (`why` — the
/// words of it, `NOTHING_TO_MOVE` in them): the conversation stays where the owner put it, no notice of a switch.
pub(crate) fn nothing_moved(from: &str, until: &str, why: &str) -> String {
    if let Some(w) = engine_first(why) { return t!("account {from}: the limit is used up{until}, but {w} — the account is not changed") }
    let why = if crate::i18n::WORDS.says(why, "the sign-in was already changed by the owner") { t!("the sign-in was already changed by the owner") } else { t!("the chat no longer has the mark of the limit") };
    t!("account {from}: the limit is used up{until}, but {why} — the chat is not moved")
}

pub(crate) fn until_text(resets_at: Option<&str>) -> String { until_text_at(resets_at, now_secs()) }
fn until_text_at(resets_at: Option<&str>, now: u64) -> String {
    let Some(t) = resets_at.and_then(parse_rfc3339) else { return String::new() };
    let r = crate::accounts::rfc3339_utc(t); let hm = r.get(11..16).unwrap_or(&r);
    if t <= now { return t!(", the window has already reset ({hm} UTC)") }
    let m = (t - now).div_ceil(60);
    let dur = if m < 60 { t!("{m} min") } else if m.is_multiple_of(60) { t!("{} h", m / 60) } else { t!("{} h {} min", m / 60, m % 60) };
    t!(", resets in {dur} ({hm} UTC)")
}

/// Next pool account: the same provider, not the current one, not blocked, not exhausted per the limits; the least used
/// first
pub fn pick(accounts: &[Account], provider: &str, exclude: Option<&str>, blocked: &dyn Fn(&str) -> bool, used: &dyn Fn(&str) -> Option<f64>) -> Option<Account> {
    let mut cands: Vec<(f64, Account)> = accounts.iter()
        .filter(|a| a.pool && a.provider == provider && Some(a.id.as_str()) != exclude && !blocked(&a.id))
        .filter_map(|a| { let u = used(&a.id).unwrap_or(0.0); if u >= 100.0 { None } else { Some((u, a.clone())) } })
        .collect();
    cands.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.created_at.cmp(&b.1.created_at)));
    cands.into_iter().next().map(|c| c.1)
}

/// A limit hit that needs no action any more: its window has already reset, or it is older than the memory of handled hits.
/// `limit_seen` forgets a hit after a week while the mark in the session lives until a successful turn — so an old mark in
/// a conversation nobody continued was handled anew at every core restart: one more note in the conversation and one more
/// notification each time.
pub fn hit_stale(hit: &Value, now: u64) -> bool {
    let reset_passed = hit.get("resets_at").and_then(|r| r.as_str()).and_then(parse_rfc3339).map(|t| t <= now).unwrap_or(false);
    let at = hit.get("at").and_then(|a| a.as_u64()).unwrap_or(now);
    reset_passed || now.saturating_sub(at) >= crate::agents::LIMIT_SEEN_TTL_SECS
}

impl Service {
    pub fn block_account(&self, id: &str, until: u64) {
        let snapshot = { let mut b = self.agents.blocked.write().unwrap(); b.insert(id.to_string(), until); b.clone() };
        crate::agents::save_map(&self.store, crate::agents::KV_BLOCKED, &snapshot);
    }
    pub fn unblock_account(&self, id: &str) {
        let snapshot = { let mut b = self.agents.blocked.write().unwrap(); if b.remove(id).is_none() { return } b.clone() };
        crate::agents::save_map(&self.store, crate::agents::KV_BLOCKED, &snapshot);
    }
    /// Until when the account is blocked by a limit hit (expired entries are removed; kv catches up on the next write)
    pub fn account_blocked_until(&self, id: &str) -> Option<u64> {
        let now = now_secs();
        let mut b = self.agents.blocked.write().unwrap();
        match b.get(id).copied() { Some(u) if u > now => Some(u), Some(_) => { b.remove(id); None } None => None }
    }
    /// Blocks for the API: `{id: rfc3339}`
    pub fn blocked_accounts(&self) -> Value {
        let now = now_secs();
        let b = self.agents.blocked.read().unwrap();
        Value::Object(b.iter().filter(|(_, u)| **u > now).map(|(k, u)| (k.clone(), json!(crate::accounts::rfc3339_utc(*u)))).collect())
    }

    /// Maximum usage of the account's windows per the limits cache (subscriptions; unknown for keys
    /// and proxies)
    async fn pool_used(&self, a: &Account) -> Option<f64> {
        if a.kind != "subscription" || !reports_usage(&a.provider) { return None }
        let l = self.account_limits(&a.id, false).await;
        if l.error.is_some() { return None }
        // a window exhausted per the limits but without a block — block until its resets_at so it is not chosen
        // again
        if let Some(w) = l.windows.iter().find(|w| w.used_pct >= 100.0) { self.block_account(&a.id, w.resets_at.as_deref().and_then(parse_rfc3339).unwrap_or(now_secs() + DEFAULT_BLOCK_SECS)); }
        l.windows.iter().map(|w| w.used_pct).fold(None, |m, u| Some(m.map_or(u, |x: f64| x.max(u))))
    }

    /// Next free pool account for the provider (except `exclude`)
    pub async fn next_pool_account(&self, provider: &str, exclude: Option<&str>) -> Option<Account> {
        let accounts = self.accounts().unwrap_or_default();
        let pool: Vec<&Account> = accounts.iter().filter(|a| a.pool && a.provider == provider && Some(a.id.as_str()) != exclude).collect();
        if pool.is_empty() { return None }
        let mut used = std::collections::HashMap::new();
        for a in &pool { if self.account_blocked_until(&a.id).is_none() { if let Some(u) = self.pool_used(a).await { used.insert(a.id.clone(), u); } } }
        pick(&accounts, provider, exclude, &|id| self.account_blocked_until(id).is_some(), &|id| used.get(id).copied())
    }

    /// Reassign the session account: stop, wait for exit, bring up with resume and the new environment (same journal). `retry_last` —
    /// repeat the owner's last request (the turn rejected by the limit was never executed); `by_limit` — the core's move at a limit
    /// (`reassign_body`): a record whose limit mark is gone has nothing to move, and nothing is stopped for it (`NOTHING_TO_MOVE`) — any
    /// record, not a bot's alone: the owner may have taken the chat to another engine, and a late move would stop that engine in its first
    /// turn; nor has one with such a choice waiting (`engine_next`). An account the chat's engine does not read, and any account on an
    /// owner's server, where none is placed (`resolve_session_account`), is refused before anything is stopped; `note` — a note into the
    /// conversation.
    pub async fn reassign_session_account(&self, project: &str, id: &str, account: Option<&str>, retry_last: bool, by_limit: bool, note: Option<&str>) -> Result<Value> { self.reassign_session_account_with(project, id, account, retry_last, by_limit, note, None).await }

    /// `reassign_session_account`, the note with its fields (`note_data`: `move_data`) — an adapter of before writes its words alone.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn reassign_session_account_with(&self, project: &str, id: &str, account: Option<&str>, retry_last: bool, by_limit: bool, note: Option<&str>, note_data: Option<&Value>) -> Result<Value> {
        let c = self.agentd_client(project).await?;
        let rec = c.get(&format!("/v1/sessions/{id}")).await?;
        let kept = |k: &str| rec.pointer(&format!("/info/{k}")).is_some_and(|v| !v.is_null());
        if by_limit && kept("engine_next") { return Err(anyhow!(crate::i18n::Said::of(|| format!("{} — {NOTHING_TO_MOVE}", ENGINE_FIRST[0])))) }
        // (the engine before the mark: a chat that has gone to another one has no mark either, and that is not why it is not moved)
        let have = rec.pointer("/info/agent").and_then(|a| a.as_str()).unwrap_or("claude").to_string();
        if let Some(a) = account.map(|id| self.account(id)).transpose()?.filter(|a| !account_fits(&have, &a.provider)) {
            return Err(if by_limit { anyhow!(crate::i18n::Said::of(|| format!("{} — {NOTHING_TO_MOVE}", ENGINE_FIRST[1]))) } else { anyhow!(said!("account “{}” does not fit a chat on the engine “{have}” — nothing was changed", a.label)) })
        }
        if by_limit && !kept("limit_hit") { return Err(anyhow!(said!("the chat no longer has the mark of the limit — {NOTHING_TO_MOVE}"))) }
        if account.is_some() && self.store.get_host(project)?.is_some() { return Err(anyhow!(said!("accounts are not placed on the server {project}: sign in from a terminal on the server itself — nothing was changed"))) }
        let alive = rec.pointer("/info/alive").and_then(|v| v.as_bool()).unwrap_or(false);
        if alive {
            c.delete(&format!("/v1/sessions/{id}")).await?;
            for _ in 0..30 {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                if c.get(&format!("/v1/sessions/{id}")).await?.pointer("/info/alive").and_then(|v| v.as_bool()) == Some(false) { break }
            }
        }
        let mut body = reassign_body(id, account, retry_last, by_limit, note);
        // (the engine the account was judged for: the adapter refuses the move of a chat that went to another one meanwhile)
        body["agent"] = json!(have);
        if let Some(d) = note_data { body["note_data"] = d.clone(); }
        // (`""` — the gate, by the owner's hand — goes as it is: none would be "never chosen", and the next start of a Codex chat would find
        // it a subscription again)
        self.resolve_session_account(project, &mut body).await?;
        // the conversation brought up anew is the adapter's answer: its id must be plain
        crate::agentd::created(c.post("/v1/sessions", &body).await?)
    }

    /// The account the next start of conversation `id` of `project` runs on, handed to agentd without a start (agents botaccount.rs:
    /// the owner's new sign-in of a bot): turned into the environment as for a new conversation of its engine (`next_resolution`) —
    /// the engine the host names (`agent`, the bot's) must be the conversation's, or nothing is changed —, then `create {resume,
    /// reassign, spawn: false}` (`next_create`): agentd writes it into the record at once at rest, after the turn in one, after the
    /// owner's terminal, and starts nothing for it (agentd botaccount.rs). The note of the feed names the sign-ins by their labels.
    /// What agentd says of it (`switched`, `workers`), its id checked. In a task of its own, which the answer waits for: the service
    /// leaving (its time up, its request cut) does not cut the switch half-way.
    pub async fn next_session_account(&self, project: &str, id: &str, account: Option<&str>, pool: bool, agent: Option<&str>) -> Result<Value> {
        let (me, project, id, account, agent) = (self.clone(), project.to_string(), id.to_string(), account.map(str::to_string), agent.map(str::to_string));
        tokio::spawn(async move { me.next_account_now(&project, &id, account.as_deref(), pool, agent.as_deref()).await }).await.map_err(|e| anyhow!(said!("moving to the new sign-in: {e}")))?
    }

    async fn next_account_now(&self, project: &str, id: &str, account: Option<&str>, pool: bool, agent: Option<&str>) -> Result<Value> {
        if !crate::agentd::plain_id(id) { return Err(anyhow!(said!("chat: identifier value not allowed"))) }
        let c = self.agentd_client(project).await?;
        let rec = c.get(&format!("/v1/sessions/{id}")).await?;
        let have = rec.pointer("/info/agent").and_then(|a| a.as_str()).unwrap_or("claude").to_string();
        if let Some(a) = agent.filter(|a| *a != have) { return Err(anyhow!(said!("chat {} is on the engine “{have}”, not on “{a}”: the sign-in was not replaced — nothing was changed", crate::agentd::short_id(id)))) }
        let from = rec.pointer("/info/account").and_then(|a| a.as_str()).filter(|a| !a.is_empty()).map(str::to_string);
        let mut body = next_resolution(&have, account, pool);
        self.resolve_session_account(project, &mut body).await?;
        let to = body.get("account").and_then(|a| a.as_str()).filter(|a| !a.is_empty()).map(str::to_string);
        let label = |a: &Option<String>| a.as_deref().map(|x| self.account(x).map(|acc| acc.label).unwrap_or_else(|_| x.to_string())).unwrap_or_else(|| t!("project gate").into());
        // (the core's own note of the choice — a blocked default swapped for a free one of the pool: `pool_substitute`)
        let why = body.get("note").and_then(|n| n.as_str()).map(|n| format!("; {n}")).unwrap_or_default();
        let note = t!("sign-in: {} → {}{}{why}", label(&from), if pool { t!("pool, ") } else { "" }, label(&to));
        // (longer than the client's 10 s: agentd stops a process at rest and waits for its end, its workers' too — up to 6 s each)
        crate::agentd::created(c.post_slow("/v1/sessions", &next_create(id, &body, &note), NEXT_WAIT_SECS).await?)
    }

    /// The line the limit hits of `project` are handled in (`failover_session`): each has a hold of it while it waits and while it is handled.
    fn limit_line(&self, project: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> { self.agents.limit_lines.lock().unwrap_or_else(|e| e.into_inner()).entry(project.to_string()).or_default().clone() }

    /// Limit hits in a fresh session snapshot of `project`: the new ones (`limit_hits_to_act`, at most
    /// `LIMIT_HITS_PER_POLL`) are handled in the background, and the handled hits are written to kv once. While hits of the polls before are
    /// being handled none is taken: they stay new for a later one, and an adapter that makes each wait for its answers gathers no line of them.
    pub fn limit_failovers(&self, project: &str, sessions: &[AgentSessionBrief]) {
        // (the state and this look have a hold of the line, and nobody else)
        if std::sync::Arc::strong_count(&self.limit_line(project)) > 2 { return }
        let now = now_secs();
        let (act, snapshot) = {
            let mut seen = self.agents.limit_seen.write().unwrap();
            let act: Vec<AgentSessionBrief> = limit_hits_to_act(&mut seen, project, sessions, now).into_iter().cloned().collect();
            if act.is_empty() { return }
            crate::agents::limit_seen_prune(&mut seen, now);
            (act, seen.clone())
        };
        self.agents.save_limit_seen(&self.store, &snapshot);
        for s in act {
            let me = self.clone(); let project = project.to_string();
            tokio::spawn(async move { if let Err(e) = me.failover_session(&project, &s).await { tracing::warn!("{project}: switching the account of chat {}: {e:#}", crate::agentd::short_id(&s.id)); } });
        }
    }

    /// Switching one session after a limit hit: the account the hit names counts only where the core handed it (`limit_plan`), its block lasts as
    /// long as the core can confirm (`limit_block_until`), and whether it is blocked and the conversation moved is `limit_step`'s decision. The
    /// note goes into the conversation every time; notifications and feed events — at most one per project and kind in 10 minutes
    /// (`limit_notice`).
    ///
    /// The hits of a project go one after another, whichever poll brought them (`limit_line`): each takes of the budgets before it knows whether
    /// its chat moves, and gives back what it did not use (`limit_give_back`) — two chats on their way to another engine would have had the day's
    /// hand-outs in their hands just when the third, which stays, was refused one for good. A chat that takes long to stop holds up the hits of
    /// its own project alone.
    pub async fn failover_session(&self, project: &str, s: &AgentSessionBrief) -> Result<()> {
        let line = self.limit_line(project);
        let _one = line.lock().await;
        let hit = s.limit_hit.clone().unwrap_or(Value::Null);
        let resets_at = hit.get("resets_at").and_then(|r| r.as_str()).map(str::to_string);
        let window = hit.get("window").and_then(|w| w.as_str()).map(str::to_string);
        let accounts = self.accounts()?;
        let handed = self.accounts_handed().await;
        let short = crate::agentd::short_id(&s.id);
        let now = now_secs();
        let (current, provider) = match limit_plan(project, &s.agent, s.account.as_deref(), &accounts, &handed) {
            LimitPlan::Foreign(id) => {
                if crate::agentd::now_and_then(&format!("limit-foreign:{project}"), std::time::Duration::from_secs(LIMIT_NOTICE_EVERY_SECS)) {
                    tracing::warn!("{project}: chat {short}: the adapter reported a limit of account {:?}, which was never given to this project — nothing is blocked or switched (repeats: at most once in 10 minutes)", id.chars().take(64).collect::<String>());
                }
                return Ok(());
            }
            LimitPlan::Honour { current, provider } => (current, provider),
        };
        let cur = current.as_deref().and_then(|id| accounts.iter().find(|a| a.id == id));
        // how long the account stays blocked for everyone is what the core confirms itself: its own reading of the usage
        let block_until = match cur { Some(a) => Some(limit_block_until(&a.provider, resets_at.as_deref().and_then(parse_rfc3339), self.pool_used(a).await, now)), None => None };
        // only sessions of pool accounts are switched (a manual account choice outside the pool is the owner's will); on an owner's server no
        // account is placed at all: its chat stays on the server's gate, and gets the note of that
        let server = self.store.get_host(project)?.is_some();
        let next = match (&provider, cur) { _ if server => None, (_, Some(a)) if !a.pool => None, (Some(p), _) => self.next_pool_account(p, s.account.as_deref()).await, (None, _) => None };
        let handed_here = next.as_ref().is_some_and(|n| handed.get(&n.id).is_some_and(|ps| ps.iter().any(|p| p == project)));
        let step = self.limit_decide(project, cur, block_until, next.as_ref(), handed_here, now);
        let until = until_text(resets_at.as_deref());
        // a free account is blocked at once. A block that stands is made longer only by a hit that has cost its switch — for a move, once it is known
        // that nothing is given back (below): a workspace that says a limit of a chat with a choice waiting again and again would hold the account
        // from every project for nothing
        let block = match &step { LimitStep::Switch { block } | LimitStep::Stay { block, .. } => block.clone() };
        let blocked_now = block.as_ref().is_some_and(|(id, _)| self.account_blocked_until(id).is_none());
        let put_block = || if let Some((id, at)) = &block { self.block_account(id, *at) };
        if blocked_now || matches!(step, LimitStep::Stay { .. }) { put_block() }
        let (LimitStep::Switch { .. }, Some(next)) = (&step, next) else {
            let (kind, title, msg, why) = match step {
                LimitStep::Stay { why: StayWhy::BudgetSpent, .. } => ("budget", t!("automatic switching of accounts is paused"), t!("the limit is used up{until}; account switches in the project in the last hour: {MAX_SWITCHES_PER_HOUR} — automatic switching is paused, the chat waits"), "budget"),
                LimitStep::Stay { why: StayWhy::NewHandoutsSpent, .. } => ("handouts", t!("the pool's new accounts for today are used up"), t!("the limit is used up{until}; pool accounts new to the project given to it today: {NEW_HANDOUTS_PER_DAY} — the next one is given by hand only, the chat waits"), "handouts"),
                LimitStep::Stay { why: StayWhy::NotInPool, .. } => ("limit", t!("the agent hit its limit"), t!("the limit is used up{until}; the account is not in the pool, automatic switching does not apply"), "not_in_pool"),
                _ if cur.is_some() => ("limit", t!("the agent hit its limit"), t!("the limit is used up, there are no free accounts in the pool — the chat waits{until}"), "no_free"),
                _ => ("limit", t!("the agent hit its limit"), t!("the limit is used up{until}; the chat goes through the project gate, there are no free accounts in the pool"), "gate"),
            };
            tracing::info!("{project}: chat {short}: {msg}");
            // (its fields beside its words: why it stays)
            let data = json!({ "kind": "limit_stay", "why": why, "account": cur.map(|a| a.id.as_str()), "window": window });
            if let Ok(c) = self.agentd_client(project).await { let _ = c.post(&format!("/v1/sessions/{}/note", s.id), &json!({ "message": msg, "data": data })).await; }
            self.limit_notice(project, kind, title, &format!("{project} · {}: {msg}", s.title), "no_entry", None).await;
            return Ok(());
        };
        let from = cur.map(|a| a.label.clone()).unwrap_or_else(|| t!("project gate").into());
        // a spending limit of the core that stops the project's turns, or limits that cannot be read: the conversation moves, and the
        // request the limit cut is not repeated — the repeat is a turn as any (budgets.rs); the note says why (`move_note`)
        let held = self.retry_stopped(project).await;
        let (note, retry) = move_note(&from, &next.label, window.as_deref(), &until, held.as_ref(), s.bot);
        tracing::info!("{project}: chat {short}: {note}");
        // (the note's fields beside its words)
        let data = move_data(cur.map(|a| a.id.as_str()), Some(&next.id), window.as_deref(), held.as_ref());
        let moved = self.reassign_session_account_with(project, &s.id, Some(&next.id), retry, true, Some(&note), Some(&data)).await;
        // (a move that moved nothing, by the core's own word: what it took is given back, below)
        let given_back = moved.as_ref().is_err_and(|e| { let why = format!("{e:#}"); NOTHING_TO_MOVE.within(&why) && !why.starts_with("agentd: ") });
        if !blocked_now && !given_back { put_block() }
        match moved {
            Ok(_) => {}
            // nothing to move: the owner's new sign-in of a bot was there first (agentd botaccount.rs), or the mark is gone — the
            // conversation stays where it is, no notice of a switch: a short note in it
            Err(e) if NOTHING_TO_MOVE.within(&format!("{e:#}")) => {
                let why = format!("{e:#}");
                let msg = nothing_moved(&from, &until, &why);
                tracing::info!("{project}: chat {short}: {msg}");
                // what was taken for the move is given back — but the switch of a hit that has blocked the account, a block costs one too. On
                // the core's own word alone: the adapter's refusal comes after the account's sign-in was laid out in its workspace, and one
                // that refused every move would collect the pool
                if given_back { self.limit_give_back(project, !blocked_now, !handed_here, now); }
                let waits = ENGINE_FIRST[0].within(&why);
                if waits { self.limit_put_aside(project, s); }
                // (the note goes once: an adapter that names the choice in the chat's record and not in its list would get it at every poll)
                if waits && !notice_due(&mut notice_log().lock().unwrap_or_else(|e| e.into_inner()), project, &format!("leaving:{}:{}", s.id, hit.get("at").and_then(Value::as_u64).unwrap_or(0)), now) { return Ok(()) }
                let data = not_moved_data(cur.map(|a| a.id.as_str()), &why);
                if let Ok(c) = self.agentd_client(project).await { let _ = c.post(&format!("/v1/sessions/{}/note", s.id), &json!({ "message": msg, "data": data })).await; }
                return Ok(())
            }
            Err(e) => return Err(anyhow!(said!("reassigning to “{}”: {e:#}", next.label))),
        }
        self.limit_notice(project, "switched", t!("the account was switched"), &format!("{project} · {}: {note}", s.title), "arrows_counterclockwise", Some(&next.id)).await;
        Ok(())
    }

    /// Why a move of a conversation of `project` to another account of the pool repeats no request now: a spending limit of the
    /// core stops the project's new turns (budgets.rs `budget_check`, as at a prompt: a "warn" lets the repeat go, and says so as a
    /// prompt would) — its words; or the limits cannot be read (the store refused): that stops it too, said so, not in the store's
    /// words. None — the request goes again.
    pub(crate) async fn retry_stopped(&self, project: &str) -> Option<Held> {
        let read = self.budgets().and_then(|b| if crate::budgets::applicable(&b, project).is_empty() { Ok(()) } else { self.spent_24h().map(|_| ()) });
        if let Err(e) = read { tracing::warn!("{project}: the spending limits were not read — moving the chat will not repeat the request: {e:#}"); return Some(Held::Unread) }
        self.budget_check(project).await.err().map(|e| Held::Stop(format!("{e:#}")))
    }

    /// `limit_step` under the lock of the switch budget, with the day's new hand-outs from kv, written back when they change.
    /// A record of the hand-outs that cannot be read allows none.
    fn limit_decide(&self, project: &str, cur: Option<&Account>, block_until: Option<u64>, next: Option<&Account>, handed_here: bool, now: u64) -> LimitStep {
        let mut switches = switch_log().lock().unwrap_or_else(|e| e.into_inner());
        let day = now / 86_400;
        let stored = match self.store.get_kv(KV_NEW_HANDOUTS) {
            Ok(v) => handouts_of_day(v.as_ref(), day).ok_or_else(|| anyhow!("the record is not of the kind expected")),
            Err(e) => Err(e),
        };
        if let Err(e) = &stored {
            if crate::agentd::now_and_then("new-handouts-read", std::time::Duration::from_secs(LIMIT_NOTICE_EVERY_SECS)) { tracing::warn!("kv {KV_NEW_HANDOUTS}: not read ({e:#}) — no pool accounts new to the project are given out after limits"); }
        }
        let stored = stored.ok();
        let mut handouts = stored.clone().unwrap_or_else(|| HashMap::from([(project.to_string(), NEW_HANDOUTS_PER_DAY)]));
        let step = limit_step(project, cur, block_until, next, handed_here, &mut switches, &mut handouts, now);
        if stored.is_some_and(|s| s != handouts) {
            if let Err(e) = self.store.put_kv(KV_NEW_HANDOUTS, &json!({ "day": day, "projects": handouts })) { tracing::warn!("kv {KV_NEW_HANDOUTS}: could not write: {e:#}"); }
        }
        step
    }

    /// A move that moved nothing gives back what `limit_decide` took for it at `now`: the switch of the hour, the new hand-out of the day —
    /// or chats the owner is taking to another engine would leave the ones that stay without the pool.
    fn limit_give_back(&self, project: &str, switch: bool, handout: bool, now: u64) {
        let mut switches = switch_log().lock().unwrap_or_else(|e| e.into_inner());
        if switch { untake_switch(&mut switches, project, now); }
        if !handout { return }
        let day = now / 86_400;
        let Some(mut handouts) = self.store.get_kv(KV_NEW_HANDOUTS).ok().and_then(|v| handouts_of_day(v.as_ref(), day)) else { return };
        let Some(n) = handouts.get_mut(project).filter(|n| **n > 0) else { return };
        *n -= 1;
        if let Err(e) = self.store.put_kv(KV_NEW_HANDOUTS, &json!({ "day": day, "projects": handouts })) { tracing::warn!("kv {KV_NEW_HANDOUTS}: could not write: {e:#}"); }
    }

    /// The hit of chat `s` of `project` put aside (`aside_key`): its choice of another engine waits. A hit with no `at` (an old agentd, which
    /// keeps no such choices) stays handled.
    fn limit_put_aside(&self, project: &str, s: &AgentSessionBrief) {
        let Some(at) = s.limit_hit.as_ref().and_then(|h| h.get("at")).and_then(Value::as_u64) else { return };
        let snapshot = { let mut seen = self.agents.limit_seen.write().unwrap(); seen.insert(aside_key(&format!("{project}:{}", s.id)), at); seen.clone() };
        self.agents.save_limit_seen(&self.store, &snapshot);
    }

    /// A notification and a feed event about a limit hit of `project` (`account` — the account the event is about too):
    /// at most one per project and `kind` in `LIMIT_NOTICE_EVERY_SECS` (`notice_due`).
    async fn limit_notice(&self, project: &str, kind: &str, title: &str, body: &str, tag: &str, account: Option<&str>) {
        if !notice_due(&mut notice_log().lock().unwrap_or_else(|e| e.into_inner()), project, kind, now_secs()) { return }
        if let Some(id) = account { let _ = self.store.event("account", id, body); }
        self.notify_agent(project, title, body, tag).await;
    }

    /// Proactive substitution at start: the default account is blocked by a limit hit or exhausted per the limits → a free one
    /// from the pool. Returns a note for the conversation if a substitution happened.
    pub async fn pool_substitute(&self, id: &str) -> Option<(Account, String)> {
        let a = self.account(id).ok()?;
        if !a.pool { return None }
        let others = self.accounts().ok()?.into_iter().any(|x| x.pool && x.provider == a.provider && x.id != a.id);
        if !others { return None }
        let blocked = match self.account_blocked_until(&a.id) { Some(u) => Some(u), None => { self.pool_used(&a).await; self.account_blocked_until(&a.id) } };
        let until = blocked?;
        let next = self.next_pool_account(&a.provider, Some(&a.id)).await?;
        Some((next.clone(), t!("account: {} → {}, the limit is used up{}", a.label, next.label, until_text(Some(&crate::accounts::rfc3339_utc(until))))))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn stale_limit_hits_are_left_alone() {
        use serde_json::json;
        let at = 1_793_003_122u64;  // 2026-10-26 08:25 UTC
        let week = crate::agents::LIMIT_SEEN_TTL_SECS;
        // a fresh hit without a reset time is acted on; the same hit a week later is not (limit_seen has forgotten it by then,
        // and acting again would repeat the note in the conversation at every core restart)
        let bare = json!({ "at": at, "source": "result", "text": "usage limit" });
        assert!(!super::hit_stale(&bare, at + 60));
        assert!(!super::hit_stale(&bare, at + week - 1));
        assert!(super::hit_stale(&bare, at + week));
        assert!(super::hit_stale(&bare, at + 19 * 86_400), "the three-week-old mark from the stand");
        // with a reset time: stale as soon as the window has reset, however young the hit
        let timed = json!({ "at": at, "window": "five_hour", "resets_at": "2026-10-26T11:19:08Z" });
        assert!(!super::hit_stale(&timed, at + 600));
        assert!(super::hit_stale(&timed, 1_793_013_548));
        // a mark without `at` (an old agentd) is not dropped blindly
        assert!(!super::hit_stale(&json!({ "source": "result" }), at));
    }

    use super::*;

    fn acc(id: &str, provider: &str, pool: bool, created: &str) -> Account {
        Account { id: id.into(), provider: provider.into(), kind: "subscription".into(), label: id.into(), created_at: created.into(), env_keys: vec![], files: vec![], imported_from: None, pool, stamp: 0, models: Vec::new(), ..Default::default() }
    }

    #[test]
    fn pick_prefers_least_used_pool_account_of_same_provider() {
        let list = vec![acc("a", "claude", true, "1"), acc("b", "claude", true, "2"), acc("c", "claude", false, "3"), acc("d", "codex", true, "4")];
        let used = |id: &str| match id { "a" => Some(80.0), "b" => Some(20.0), _ => None };
        assert_eq!(pick(&list, "claude", Some("a"), &|_| false, &used).map(|a| a.id).as_deref(), Some("b"));
        // the current one is excluded, b is blocked, c is not in
        // the pool → nobody
        assert!(pick(&list, "claude", Some("a"), &|id| id == "b", &used).is_none());
        // an exhausted window (≥100%) is not taken
        assert!(pick(&list, "claude", Some("a"), &|_| false, &|_| Some(100.0)).is_none());
        // without usage data — by creation date
        assert_eq!(pick(&list, "claude", None, &|_| false, &|_| None).map(|a| a.id).as_deref(), Some("a"));
    }

    #[test]
    fn antigravity_conversations_move_within_their_own_pool() {
        // the provider of a conversation without an account of its own: its engine's — Antigravity's own, no longer Claude's;
        // pi, Oh My Pi and the retired Gemini CLI have no pool
        assert_eq!(provider_of_agent("antigravity"), Some("antigravity"));
        assert_eq!(provider_of_agent("claude"), Some("claude")); assert_eq!(provider_of_agent("codex"), Some("codex"));
        assert_eq!(provider_of_agent("pi"), None); assert_eq!(provider_of_agent("omp"), None); assert_eq!(provider_of_agent("gemini"), None);
        // an account carries its own engine, a proxy carries every engine, another engine's sign-in carries none
        assert!(account_fits("antigravity", "antigravity") && account_fits("antigravity", "gate") && account_fits("claude", "openrouter"));
        assert!(account_fits("claude", "anthropic") && account_fits("codex", "openai") && account_fits("claude", "claude"));
        assert!(!account_fits("antigravity", "claude") && !account_fits("antigravity", "codex") && !account_fits("codex", "antigravity") && !account_fits("pi", "claude"));
        // DeepSeek Harness: a DeepSeek key is its own, and nobody else's; the gate carries it as it carries every engine
        assert_eq!(provider_of_agent("dsh"), Some("deepseek"));
        assert!(account_fits("dsh", "deepseek") && account_fits("dsh", "gate") && account_fits("dsh", "openrouter"));
        assert!(!account_fits("dsh", "claude") && !account_fits("dsh", "openai") && !account_fits("claude", "deepseek") && !account_fits("codex", "deepseek") && !account_fits("pi", "deepseek"));
        // agy reports no usage: the free pool accounts go in the order they were added; the current one, a blocked one, one
        // outside the pool and other providers' are left out
        let list = vec![acc("g1", "antigravity", true, "2026-11-01"), acc("g2", "antigravity", true, "2026-11-02"), acc("g3", "antigravity", false, "2026-11-03"), acc("c1", "claude", true, "2026-10-01")];
        let unknown = |_: &str| None;
        assert_eq!(pick(&list, "antigravity", Some("g1"), &|_| false, &unknown).map(|a| a.id).as_deref(), Some("g2"));
        assert_eq!(pick(&list, "antigravity", Some("g2"), &|_| false, &unknown).map(|a| a.id).as_deref(), Some("g1"), "an account whose block has run out is taken again");
        assert_eq!(pick(&list, "antigravity", None, &|id| id == "g1", &unknown).map(|a| a.id).as_deref(), Some("g2"));
        assert!(pick(&list, "antigravity", Some("g1"), &|id| id == "g2", &unknown).is_none(), "g3 is not in the pool, c1 is Claude's");
        // the block of a hit that named no reset; nothing is asked of a workspace to rank Antigravity accounts
        assert_eq!((default_block_secs("antigravity"), AGY_DEFAULT_BLOCK_SECS), (1800, 1800));
        assert_eq!((default_block_secs("claude"), default_block_secs("codex"), default_block_secs("gate")), (DEFAULT_BLOCK_SECS, DEFAULT_BLOCK_SECS, DEFAULT_BLOCK_SECS));
        assert!(!reports_usage("antigravity") && reports_usage("claude") && reports_usage("codex"));
    }

    /// The account a limit report names counts only where the core handed it.
    #[test]
    fn a_limit_hit_on_an_account_not_handed_to_the_project_changes_nothing() {
        let list = vec![acc("c1", "claude", true, "1"), acc("c2", "claude", true, "2"), acc("g1", "antigravity", true, "3")];
        let handed: crate::accounts::Handed = [("c1".to_string(), vec!["alpha".to_string()]), ("g1".to_string(), vec!["alpha".to_string(), "beta".to_string()])].into();
        // c1 was handed to alpha only: beta reporting it is ignored, so is c2 (handed nowhere) and an id the core never made
        assert_eq!(limit_plan("beta", "claude", Some("c1"), &list, &handed), LimitPlan::Foreign("c1".into()));
        assert_eq!(limit_plan("alpha", "claude", Some("c2"), &list, &handed), LimitPlan::Foreign("c2".into()));
        assert_eq!(limit_plan("alpha", "claude", Some("../x"), &list, &handed), LimitPlan::Foreign("../x".into()));
        // handed: blocked and switched as before
        assert_eq!(limit_plan("alpha", "claude", Some("c1"), &list, &handed), LimitPlan::Honour { current: Some("c1".into()), provider: Some("claude".into()) });
        assert_eq!(limit_plan("beta", "antigravity", Some("g1"), &list, &handed), LimitPlan::Honour { current: Some("g1".into()), provider: Some("antigravity".into()) });
        // no account named: the conversation runs through the gate — nothing to block, the pool of its engine
        assert_eq!(limit_plan("beta", "codex", None, &list, &handed), LimitPlan::Honour { current: None, provider: Some("codex".into()) });
        assert_eq!(limit_plan("beta", "codex", Some(""), &list, &handed), LimitPlan::Honour { current: None, provider: Some("codex".into()) });
        // another engine's sign-in handed to the project: not blocked for this limit
        assert_eq!(limit_plan("alpha", "antigravity", Some("c1"), &list, &handed), LimitPlan::Honour { current: None, provider: Some("antigravity".into()) });
    }

    /// C: a block holds every project off the account, so it lasts only as long as the core confirms by its own reading
    /// of the account's usage — confirmed: the reported reset within eight days; no reading: the provider's default at
    /// most; contradicted: ten minutes at most.
    #[test]
    fn a_block_lasts_as_long_as_the_core_can_confirm_it() {
        let now = 1_791_298_800u64; // 2026-10-06T15:00:00Z
        let at = |s: &str| parse_rfc3339(s);
        let five_hours = at("2026-10-06T20:00:00Z");
        // confirmed (the core's own reading ≥ 90 %): as reported, within eight days
        for used in [Some(90.0), Some(97.5), Some(100.0)] {
            assert_eq!(limit_block_until("claude", five_hours, used, now), now + 5 * 3600, "{used:?}");
        }
        assert_eq!(limit_block_until("claude", at("2026-10-13T15:00:00Z"), Some(100.0), now), now + 7 * 86_400, "a week as reported");
        assert_eq!(limit_block_until("claude", at("2027-10-06T15:00:00Z"), Some(100.0), now), now + MAX_BLOCK_SECS, "a year — eight days");
        assert_eq!(limit_block_until("claude", at("9999-12-31T23:59:59Z"), Some(95.0), now), now + MAX_BLOCK_SECS);
        assert_eq!(limit_block_until("claude", at("2026-10-01T00:00:00Z"), Some(100.0), now), now, "already past — no block");
        assert_eq!(limit_block_until("claude", None, Some(100.0), now), now + DEFAULT_BLOCK_SECS, "no reset named — the default");
        // unknown (no reading, or one between): the provider's default at most
        assert_eq!(limit_block_until("claude", five_hours, None, now), now + DEFAULT_BLOCK_SECS);
        assert_eq!(limit_block_until("codex", at("2027-10-06T15:00:00Z"), Some(70.0), now), now + DEFAULT_BLOCK_SECS);
        assert_eq!(limit_block_until("antigravity", five_hours, None, now), now + AGY_DEFAULT_BLOCK_SECS);
        assert_eq!(limit_block_until("claude", at("2026-10-06T15:20:00Z"), None, now), now + 20 * 60, "a nearer reset as reported");
        assert_eq!(limit_block_until("claude", None, None, now), now + DEFAULT_BLOCK_SECS);
        // contradicted (the core's reading < 50 %): ten minutes at most
        for used in [Some(0.0), Some(12.0), Some(49.9)] {
            assert_eq!(limit_block_until("claude", five_hours, used, now), now + CONTRADICTED_BLOCK_SECS, "{used:?}");
        }
        assert_eq!(limit_block_until("claude", at("2026-10-06T15:05:00Z"), Some(5.0), now), now + 300);
        assert_eq!(limit_block_until("claude", None, Some(5.0), now), now + CONTRADICTED_BLOCK_SECS);
    }

    /// C: with the project's hourly budget spent, a hit is only noted — nothing blocked, nothing moved; a hit with nothing
    /// to block and nowhere to go costs no budget; a block or a move costs one.
    #[test]
    fn with_the_hourly_budget_spent_a_limit_hit_blocks_nothing() {
        let now = 1_791_298_800u64;
        let (c1, c2, manual) = (acc("c1", "claude", true, "1"), acc("c2", "claude", true, "2"), acc("m1", "claude", false, "3"));
        let (mut switches, mut handouts) = (HashMap::new(), HashMap::new());
        let step = |cur: Option<&Account>, until: Option<u64>, next: Option<&Account>, sw: &mut HashMap<String, Vec<u64>>, ho: &mut HashMap<String, u32>| limit_step("alpha", cur, until, next, true, sw, ho, now);
        // nothing to block (a gate session) and nowhere to go: a note, the budget untouched
        assert_eq!(step(None, None, None, &mut switches, &mut handouts), LimitStep::Stay { block: None, why: StayWhy::NoFreeAccount });
        assert!(switches.is_empty());
        // a block with nowhere to go, a block outside the pool, a move: one each
        assert_eq!(step(Some(&c1), Some(now + 600), None, &mut switches, &mut handouts), LimitStep::Stay { block: Some(("c1".into(), now + 600)), why: StayWhy::NoFreeAccount });
        assert_eq!(step(Some(&manual), Some(now + 600), Some(&c2), &mut switches, &mut handouts), LimitStep::Stay { block: Some(("m1".into(), now + 600)), why: StayWhy::NotInPool });
        assert_eq!(step(Some(&c1), Some(now + 600), Some(&c2), &mut switches, &mut handouts), LimitStep::Switch { block: Some(("c1".into(), now + 600)) });
        assert_eq!(step(None, None, Some(&c2), &mut switches, &mut handouts), LimitStep::Switch { block: None });
        assert_eq!(switches["alpha"].len(), 4);
        while take_switch(&mut switches, "alpha", now) {}
        // spent: neither the block nor the move, whatever the hit names
        for (cur, next) in [(Some(&c1), Some(&c2)), (Some(&c1), None), (None, Some(&c2)), (Some(&manual), None)] {
            assert_eq!(step(cur, cur.map(|_| now + 3600), next, &mut switches, &mut handouts), LimitStep::Stay { block: None, why: StayWhy::BudgetSpent }, "{:?} → {:?}", cur.map(|a| &a.id), next.map(|a| &a.id));
        }
        assert!(handouts.is_empty(), "nothing new was handed out");
        // another project has its own budget
        assert_eq!(limit_step("beta", Some(&c1), Some(now + 600), Some(&c2), true, &mut switches, &mut handouts, now), LimitStep::Switch { block: Some(("c1".into(), now + 600)) });
    }

    /// C: a gate session's hit hands the project the next pool account; one the project never had counts against its
    /// two a day — the third is refused with a note — while one it had before does not count.
    #[test]
    fn the_third_new_pool_account_of_a_day_is_not_handed_out() {
        let now = 1_791_298_800u64;
        let pool: Vec<Account> = (1..=4).map(|i| acc(&format!("c{i}"), "claude", true, &i.to_string())).collect();
        let (mut switches, mut handouts) = (HashMap::new(), HashMap::new());
        assert_eq!(limit_step("alpha", None, None, Some(&pool[0]), false, &mut switches, &mut handouts, now), LimitStep::Switch { block: None });
        assert_eq!(limit_step("alpha", None, None, Some(&pool[1]), false, &mut switches, &mut handouts, now + 60), LimitStep::Switch { block: None });
        assert_eq!(handouts.get("alpha"), Some(&NEW_HANDOUTS_PER_DAY));
        assert_eq!(limit_step("alpha", None, None, Some(&pool[2]), false, &mut switches, &mut handouts, now + 120), LimitStep::Stay { block: None, why: StayWhy::NewHandoutsSpent });
        assert_eq!(switches["alpha"].len(), 2, "a refused hand-out with nothing to block costs no budget");
        // a hit that names a handed account: it is still blocked, the conversation stays
        assert_eq!(limit_step("alpha", Some(&pool[0]), Some(now + 600), Some(&pool[3]), false, &mut switches, &mut handouts, now + 180), LimitStep::Stay { block: Some(("c1".into(), now + 600)), why: StayWhy::NewHandoutsSpent });
        // an account handed to the project before is no new hand-out
        assert_eq!(limit_step("alpha", None, None, Some(&pool[0]), true, &mut switches, &mut handouts, now + 240), LimitStep::Switch { block: None });
        assert_eq!(handouts.get("alpha"), Some(&NEW_HANDOUTS_PER_DAY));
        // another project has its own two
        assert_eq!(limit_step("beta", None, None, Some(&pool[2]), false, &mut switches, &mut handouts, now), LimitStep::Switch { block: None });
        // the record is per day: another day's starts afresh, one that cannot be read allows none
        let day = now / 86_400;
        let stored = json!({ "day": day, "projects": handouts });
        assert_eq!(handouts_of_day(Some(&stored), day), Some(handouts.clone()));
        assert_eq!(handouts_of_day(Some(&stored), day + 1), Some(HashMap::new()));
        assert_eq!(handouts_of_day(None, day), Some(HashMap::new()));
        for bad in [json!({ "day": day, "projects": ["alpha"] }), json!({ "projects": {} }), json!("x"), json!({ "day": day })] { assert_eq!(handouts_of_day(Some(&bad), day), None, "{bad}"); }
    }

    fn brief(id: &str, hit: Option<Value>) -> AgentSessionBrief {
        AgentSessionBrief { id: id.into(), title: format!("Chat {id}"), agent: "claude".into(), status: "idle".into(), alive: true, pending: 0, last_text: None, cost_usd: 0.0, account: None, limit_hit: hit, bot: false, leaving: false, cut: false, answers: None }
    }

    /// B: a hit whose `at` lies more than five minutes ahead is ignored; at most three new hits of a project are acted on
    /// in one poll, the rest in the next ones; a hit is acted on once.
    #[test]
    fn limit_hits_are_taken_a_few_a_poll_and_never_from_the_future() {
        let now = 1_791_298_800u64;
        let mut seen = HashMap::new();
        let ahead = crate::agents::LIMIT_AT_AHEAD_MAX_SECS;
        let far = [brief("far", Some(json!({ "at": now + ahead + 1 }))), brief("year", Some(json!({ "at": now + 365 * 86_400 })))];
        assert!(limit_hits_to_act(&mut seen, "alpha", &far, now).is_empty());
        assert!(seen.is_empty(), "nothing recorded for a hit from the future");
        // within the skew: acted on once, kept as reported, and its age counts from now
        let near = [brief("near", Some(json!({ "at": now + ahead })))];
        assert_eq!(limit_hits_to_act(&mut seen, "alpha", &near, now).len(), 1);
        assert!(limit_hits_to_act(&mut seen, "alpha", &near, now + 10).is_empty(), "the next poll knows it");
        assert!(!hit_stale(&json!({ "at": now + ahead }), now));
        // a mark without `at` (an old agentd): once
        let bare = [brief("bare", Some(json!({ "source": "result" })))];
        assert_eq!(limit_hits_to_act(&mut seen, "alpha", &bare, now).len(), 1);
        assert!(limit_hits_to_act(&mut seen, "alpha", &bare, now + 10).is_empty());
        // five new hits: three now, two in the next poll, none after; another project in the same poll has its own three
        let five: Vec<AgentSessionBrief> = (0..5).map(|i| brief(&format!("s{i}"), Some(json!({ "at": now - 60 + i })))).collect();
        let ids = |v: Vec<&AgentSessionBrief>| v.into_iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(limit_hits_to_act(&mut seen, "alpha", &five, now)), ["s0", "s1", "s2"]);
        assert_eq!(ids(limit_hits_to_act(&mut seen, "beta", &five, now)), ["s0", "s1", "s2"]);
        assert_eq!(ids(limit_hits_to_act(&mut seen, "alpha", &five, now + 10)), ["s3", "s4"]);
        assert!(limit_hits_to_act(&mut seen, "alpha", &five, now + 20).is_empty());
        // a new hit of the same conversation (a new `at`) is new
        let again = [brief("s0", Some(json!({ "at": now + 5 })))];
        assert_eq!(limit_hits_to_act(&mut seen, "alpha", &again, now + 30).len(), 1);
    }

    /// A hit put aside is acted on when the choice is gone only while the core itself would take its limit to last: with no reset named — an hour,
    /// half an hour for Antigravity; with one — until then. The account of an older one has been free since, and nobody waits for the request.
    #[test]
    fn a_hit_put_aside_is_over_when_its_limit_is() {
        let now = 1_791_298_800u64;
        let acts = |agent: &str, hit: Value, aside: bool| {
            let (at, mut b) = (hit["at"].as_u64().unwrap(), brief("c1", Some(hit)));
            b.agent = agent.into();
            let mut seen = HashMap::from([("alpha:c1".to_string(), at)]);
            if aside { seen.insert(aside_key("alpha:c1"), at); }
            limit_hits_to_act(&mut seen, "alpha", &[b], now).len() == 1
        };
        let bare = |age: u64| json!({ "at": now - age, "source": "result", "text": "usage limit" });
        for (agent, lasts) in [("claude", DEFAULT_BLOCK_SECS), ("codex", DEFAULT_BLOCK_SECS), ("antigravity", AGY_DEFAULT_BLOCK_SECS)] {
            assert_eq!([lasts - 1, lasts, 48 * 3600].map(|age| acts(agent, bare(age), true)), [true, false, false], "{agent}");
        }
        assert!(!acts("claude", bare(60), false), "handled, and not put aside");
        let timed = |resets_at: &str| json!({ "at": now - 48 * 3600, "window": "seven_day", "resets_at": resets_at });
        assert!(acts("claude", timed("2026-10-06T15:20:00Z"), true) && !acts("claude", timed("2026-10-06T14:59:00Z"), true));
        assert!(!acts("claude", timed("soon"), true), "no time of a reset");
        // one no poll has seen is no matter of this: as before
        assert_eq!(limit_hits_to_act(&mut HashMap::new(), "alpha", &[brief("c1", Some(bare(48 * 3600)))], now).len(), 1);
    }

    /// B: notifications and feed events about limit hits — at most one per project and kind in ten minutes.
    #[test]
    fn limit_notices_go_once_in_ten_minutes_per_project_and_kind() {
        let now = 1_791_298_800u64;
        let mut log = HashMap::new();
        assert!(notice_due(&mut log, "alpha", "limit", now));
        assert!(!notice_due(&mut log, "alpha", "limit", now + 1));
        assert!(notice_due(&mut log, "alpha", "budget", now + 1), "another kind");
        assert!(notice_due(&mut log, "beta", "limit", now + 1), "another project");
        assert!(!notice_due(&mut log, "alpha", "limit", now + LIMIT_NOTICE_EVERY_SECS - 1));
        assert!(notice_due(&mut log, "alpha", "limit", now + LIMIT_NOTICE_EVERY_SECS));
        assert!(log.len() <= 3, "the log forgets what is older than the period: {log:?}");
    }

    /// B, through the core against an adapter: every conversation gets its note, the owner one notification and one feed
    /// event per kind; the handled hits of a poll are written to kv once.
    #[tokio::test]
    async fn every_conversation_gets_its_note_and_the_owner_one_notice() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let notes = std::sync::Arc::new(AtomicUsize::new(0));
        let bodies: std::sync::Arc<std::sync::Mutex<Vec<Value>>> = Default::default();
        let (n, b) = (notes.clone(), bodies.clone());
        let fake = axum::Router::new().route("/v1/sessions/{id}/note", axum::routing::post(move |axum::Json(body): axum::Json<Value>| { let (n, b) = (n.clone(), b.clone()); async move { n.fetch_add(1, Ordering::SeqCst); b.lock().unwrap().push(body); axum::Json(json!({ "ok": true })) } }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, fake).await.unwrap(); });
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), crate::tests::fake_incus(d.path(), Default::default()).await);
        // a project name of its own: the notice log is the process's
        let project = format!("srv-{}", uuid::Uuid::new_v4().simple());
        s.store.put_host(&serde_json::from_value(json!({ "name": project, "addr": "127.0.0.1", "port": port, "status": "online", "created_at": "t" })).unwrap()).unwrap();
        s.store.put_secret(&crate::hosts::secret_scope(&project), crate::agentd::TOKEN_KEY, "t").unwrap();
        let now = now_secs();
        // gate sessions with nothing in the pool: a note each, nowhere to go
        let sessions: Vec<AgentSessionBrief> = (0..3).map(|i| brief(&format!("c7dbb11a-{i}"), Some(json!({ "at": now - 30 })))).collect();
        for x in &sessions { s.failover_session(&project, x).await.unwrap(); }
        assert_eq!(notes.load(Ordering::SeqCst), 3);
        // each note with its fields beside its words
        let first = bodies.lock().unwrap()[0].clone();
        assert!(first["message"].as_str().is_some_and(|m| m.contains("the chat goes through the project gate")), "{first}");
        assert_eq!(first["data"], json!({ "kind": "limit_stay", "why": "gate", "account": null, "window": null }));
        let events = || s.store.recent_events(1000).unwrap().into_iter().filter(|e| e.subject == project && e.message.starts_with("the agent hit its limit")).count();
        assert_eq!(events(), 1);
        // the poll: five new hits, three handled, the record written once; the next poll the other two, once more
        let saves = || s.agents.limit_seen_saves.load(std::sync::atomic::Ordering::Relaxed);
        let five: Vec<AgentSessionBrief> = (0..5).map(|i| brief(&format!("c7dbb11a-p{i}"), Some(json!({ "at": now - 30 })))).collect();
        s.limit_failovers(&project, &five);
        assert_eq!((saves(), s.agents.limit_seen.read().unwrap().len()), (1, 3));
        s.limit_failovers(&project, &five);
        s.limit_failovers(&project, &five);
        assert_eq!((saves(), s.agents.limit_seen.read().unwrap().len()), (2, 5));
        let stored = crate::agents::load_map(&s.store, crate::agents::KV_LIMIT_SEEN);
        assert_eq!(stored.len(), 5);
    }

    /// An adapter with several chats: their records by id, what a start of one is answered with (else its id), and what was asked of it but the
    /// reads (the method and the path, the body); how long a read takes, whether a process stopped stays all the same.
    #[derive(Default)]
    struct Chats { info: std::sync::Mutex<HashMap<String, Value>>, refuses: std::sync::Mutex<Option<&'static str>>, seen: std::sync::Mutex<Vec<(String, Value)>>, read_ms: std::sync::atomic::AtomicU64, stays: std::sync::atomic::AtomicBool }
    impl Chats {
        fn set(&self, id: &str, v: Value) { let mut v = v; v["id"] = json!(id); self.info.lock().unwrap().insert(id.into(), v); }
        fn asked(&self) -> Vec<(String, Value)> { std::mem::take(&mut *self.seen.lock().unwrap()) }
        /// the chats as the poller reads them of the adapter's list
        fn briefs(&self) -> Vec<AgentSessionBrief> { crate::agents::summarize(&self.info.lock().unwrap().values().cloned().collect::<Vec<_>>()).sessions }
        fn brief(&self, id: &str) -> AgentSessionBrief { self.briefs().into_iter().find(|b| b.id == id).unwrap() }
        /// waits until `what` has been asked of it
        async fn heard(&self, what: &str) {
            for _ in 0..500 { if self.seen.lock().unwrap().iter().any(|(p, _)| p == what) { return } tokio::time::sleep(std::time::Duration::from_millis(10)).await; }
            panic!("{what} was not asked: {:?}", self.seen.lock().unwrap());
        }
    }
    async fn serve(a: &std::sync::Arc<Chats>) -> String {
        use axum::response::IntoResponse;
        async fn any(axum::extract::State(a): axum::extract::State<std::sync::Arc<Chats>>, req: axum::extract::Request) -> axum::response::Response {
            let (method, path) = (req.method().to_string(), req.uri().path().to_string());
            let body: Value = serde_json::from_slice(&axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap()).unwrap_or(Value::Null);
            if method != "GET" { a.seen.lock().unwrap().push((format!("{method} {path}"), body.clone())); }
            if method == "GET" { tokio::time::sleep(std::time::Duration::from_millis(a.read_ms.load(std::sync::atomic::Ordering::Relaxed))).await; }
            if path == "/v1/sessions" {
                if let Some(no) = *a.refuses.lock().unwrap() { return (axum::http::StatusCode::CONFLICT, axum::Json(json!({ "error": no }))).into_response() }
                return axum::Json(json!({ "id": body["resume"] })).into_response()
            }
            let mut all = a.info.lock().unwrap();
            let Some(info) = path.split('/').nth(3).and_then(|id| all.get_mut(id)) else { return (axum::http::StatusCode::NOT_FOUND, axum::Json(json!({ "error": "there is no chat" }))).into_response() };
            if method == "DELETE" { info["alive"] = json!(a.stays.load(std::sync::atomic::Ordering::Relaxed)); }
            axum::Json(json!({ "info": info.clone(), "caps": { "engine_switch": 1 } })).into_response()
        }
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = l.local_addr().unwrap().to_string();
        let app = axum::Router::new().fallback(any).with_state(a.clone());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        at
    }
    /// A core with a workspace whose adapter `a` is — of a name of its own: the budgets and the notices are the process's —, and two accounts
    /// of the pool, the first given to that project.
    async fn pool_of_two(d: &std::path::Path, a: &std::sync::Arc<Chats>) -> (Service, String, Account, Account) {
        let s = crate::tests::test_service(d, crate::tests::fake_incus(d, Default::default()).await);
        let project = format!("ws-{}", uuid::Uuid::new_v4().simple());
        crate::tests::add_project(&s, &project, 1);
        s.agents.adapters.lock().unwrap().insert(project.clone(), serve(a).await);
        let key = |label: &str| {
            let x = s.account_create(crate::accounts::AccountCreate { provider: "claude".into(), kind: "api_key".into(), label: label.into(), env: HashMap::from([("INVENTED_KEY".to_string(), format!("k-{label}"))]), files: Default::default() }).unwrap();
            s.account_update(&x.id, crate::accounts::AccountPatch { label: None, pool: Some(true) }).unwrap()
        };
        let (one, two) = (key("one"), key("two"));
        s.account_session_env(&project, &one.id).await.unwrap();
        (s, project, one, two)
    }
    fn at_limit(on: &Account, at: u64) -> Value { json!({ "agent": "claude", "alive": true, "status": "idle", "account": on.id, "limit_hit": { "at": at, "source": "result", "window": "five_hour" } }) }
    fn to_codex(mut v: Value) -> Value { v["engine_next"] = json!({ "agent": "codex", "at": 1 }); v }
    /// The hour's switches of a project, the day's new hand-outs.
    fn taken(s: &Service, project: &str) -> (usize, u64) {
        (switch_log().lock().unwrap().get(project).map_or(0, |t| t.len()), s.store.get_kv(KV_NEW_HANDOUTS).unwrap().map_or(0, |v| v["projects"][project].as_u64().unwrap_or(0)))
    }

    /// Chats the owner is taking to another engine move nothing at the limit of their account, and take nothing of the budgets from the ones
    /// that stay: the hour's switch is the one that blocked the account, the day's new hand-outs are untouched — the third chat gets the
    /// account the project never had, and so does the ninth. The note tells the workspace nothing of that account.
    #[tokio::test]
    async fn chats_that_leave_take_nothing_from_the_ones_that_stay() {
        let d = tempfile::tempdir().unwrap();
        let a: std::sync::Arc<Chats> = Default::default();
        let (s, p, one, two) = pool_of_two(d.path(), &a).await;
        let at = now_secs() - 5;
        let hit = |id: &str, v: Value| { a.set(id, v); let b = a.briefs().into_iter().find(|b| b.id == id).unwrap(); let (s, p, a) = (s.clone(), p.clone(), a.clone()); async move { s.failover_session(&p, &b).await.unwrap(); a.asked() } };
        for (i, id) in ["l1", "l2"].into_iter().enumerate() {
            let asked = hit(id, to_codex(at_limit(&one, at))).await;
            assert_eq!(asked.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(), [format!("POST /v1/sessions/{id}/note")], "neither stopped nor started");
            assert!(asked[0].1["message"].as_str().unwrap().ends_with("but the chat is moving to another engine — the account is not changed"), "{}", asked[0].1);
            assert_eq!(asked[0].1["data"], json!({ "kind": "limit_move", "moved": false, "account": { "from": one.id, "to": null }, "why": "engine" }));
            assert!(!asked[0].1.to_string().contains(&two.id), "the account it was not given is not named");
            assert_eq!(taken(&s, &p), (1, 0), "{i}: one switch, for the block of the account");
        }
        assert!(s.account_handed_to(&two.id).await.is_empty() && s.account_blocked_until(&one.id).is_some());
        let moved = |asked: &[(String, Value)]| asked.iter().find(|(p, _)| p == "POST /v1/sessions").map(|(_, b)| (b["resume"].clone(), b["account"].clone()));
        assert_eq!(moved(&hit("s1", at_limit(&one, at)).await), Some((json!("s1"), json!(two.id))));
        assert_eq!(taken(&s, &p), (2, 1));
        for id in ["l3", "l4", "l5", "l6", "l7", "l8"] { assert_eq!(moved(&hit(id, to_codex(at_limit(&one, at))).await), None, "{id}"); }
        assert_eq!(moved(&hit("s2", at_limit(&one, at)).await), Some((json!("s2"), json!(two.id))), "the hour is not used up either");
        assert_eq!(taken(&s, &p), (3, 1));
    }

    /// The hits of a project are handled one after another, whichever poll brought them: of three of one poll two chats are on their way to another
    /// engine, and what they took of the day's hand-outs is there again for the third, which stays — or it would be refused the account for good.
    /// A chat that takes long to stop holds up its own project and no other: the hits of the polls meanwhile stay new, and are handled after it.
    #[tokio::test]
    async fn the_hits_of_a_project_are_handled_one_after_another() {
        use std::sync::atomic::Ordering;
        let d = tempfile::tempdir().unwrap();
        let a: std::sync::Arc<Chats> = Default::default();
        let (s, p, one, two) = pool_of_two(d.path(), &a).await;
        // (a record is read over a bridge, not in no time)
        a.read_ms.store(30, Ordering::Relaxed);
        let at = now_secs() - 60;
        for id in ["l1", "l2"] { a.set(id, to_codex(at_limit(&one, at))); }
        a.set("s1", at_limit(&one, at));
        s.limit_failovers(&p, &["l1", "l2", "s1"].map(|id| a.brief(id)));
        a.heard("POST /v1/sessions").await;
        let asked = a.asked();
        assert_eq!(asked.iter().map(|(p, b)| (p.as_str(), b["account"].clone())).collect::<Vec<_>>(),
            [("POST /v1/sessions/l1/note", Value::Null), ("POST /v1/sessions/l2/note", Value::Null), ("DELETE /v1/sessions/s1", Value::Null), ("POST /v1/sessions", json!(two.id))]);
        assert_eq!(taken(&s, &p), (2, 1), "the block of the account and the move; one new account");
        // a chat that does not stop yet; the next polls of its project, and another project
        let other: std::sync::Arc<Chats> = Default::default();
        let q = format!("ws-{}", uuid::Uuid::new_v4().simple());
        crate::tests::add_project(&s, &q, 2);
        s.agents.adapters.lock().unwrap().insert(q.clone(), serve(&other).await);
        s.account_session_env(&q, &one.id).await.unwrap();
        a.stays.store(true, Ordering::Relaxed);
        a.set("s2", at_limit(&one, at + 1));
        s.limit_failovers(&p, &[a.brief("s2")]);
        a.heard("DELETE /v1/sessions/s2").await;
        a.asked();
        a.set("l3", to_codex(at_limit(&one, at + 2)));
        for _ in 0..3 { s.limit_failovers(&p, &[a.brief("l3")]); }
        other.set("o1", at_limit(&one, at));
        s.limit_failovers(&q, &other.briefs());
        other.heard("POST /v1/sessions").await;
        assert!(a.asked().is_empty() && !s.agents.limit_seen.read().unwrap().contains_key(&format!("{p}:l3")), "it waits, and is new to a later poll");
        // it has stopped: a poll after that takes it
        a.info.lock().unwrap().get_mut("s2").unwrap()["alive"] = json!(false);
        a.heard("POST /v1/sessions").await;
        while !s.agents.limit_seen.read().unwrap().contains_key(&format!("{p}:l3")) { s.limit_failovers(&p, &[a.brief("l3")]); tokio::time::sleep(std::time::Duration::from_millis(10)).await; }
        a.heard("POST /v1/sessions/l3/note").await;
    }

    /// A hit whose move is given back makes no block longer: it costs nothing, and a workspace that says a limit of one chat with a choice
    /// waiting again and again would hold the account from every project. One that costs a switch — the first, a chat that moves, one the
    /// adapter refuses to move, one with nowhere to go — blocks as it did.
    #[tokio::test]
    async fn a_hit_that_costs_nothing_makes_no_block_longer() {
        let d = tempfile::tempdir().unwrap();
        let a: std::sync::Arc<Chats> = Default::default();
        let (s, p, one, two) = pool_of_two(d.path(), &a).await;
        let at = now_secs() - 100;
        let left = || s.account_blocked_until(&one.id).map_or(0, |u| u.saturating_sub(now_secs()));
        let hit = |v: Value| { a.set("c1", v); let (s, p, b) = (s.clone(), p.clone(), a.brief("c1")); async move { s.failover_session(&p, &b).await.unwrap() } };
        hit(to_codex(at_limit(&one, at))).await;
        assert!(left() > 3500 && taken(&s, &p) == (1, 0), "{}", left());
        s.block_account(&one.id, now_secs() + 30);
        for n in 1..9 { hit(to_codex(at_limit(&one, at + n))).await; assert!(left() <= 30, "hit {n}: {}", left()); }
        assert_eq!(taken(&s, &p), (1, 0));
        hit(at_limit(&one, at + 20)).await;
        assert!(left() > 3500 && taken(&s, &p) == (2, 1), "{}", left());
        s.block_account(&one.id, now_secs() + 30);
        *a.refuses.lock().unwrap() = Some("the chat is already on another engine — nothing to move");
        hit(at_limit(&one, at + 21)).await;
        assert!(left() > 3500 && taken(&s, &p) == (3, 1), "{}", left());
        s.block_account(&one.id, now_secs() + 30); s.block_account(&two.id, now_secs() + 3600);
        hit(at_limit(&one, at + 22)).await;
        assert!(left() > 3500 && taken(&s, &p) == (4, 1), "{}", left());
    }

    /// The adapter's own refusal of a move gives nothing back: by then the account's sign-in lies in its workspace, and one that refused
    /// every move would get the whole pool, however few it may be given in a day.
    #[tokio::test]
    async fn a_move_the_adapter_refuses_costs_what_it_cost() {
        let d = tempfile::tempdir().unwrap();
        let a: std::sync::Arc<Chats> = Default::default();
        let (s, p, one, two) = pool_of_two(d.path(), &a).await;
        *a.refuses.lock().unwrap() = Some("the chat is already on another engine — nothing to move");
        a.set("c1", at_limit(&one, now_secs() - 5));
        s.failover_session(&p, &a.briefs()[0]).await.unwrap();
        assert_eq!(s.account_handed_to(&two.id).await, [p.clone()]);
        assert_eq!(taken(&s, &p), (1, 1));
        let note = a.asked().pop().unwrap();
        assert_eq!((note.0.as_str(), note.1["data"]["why"].as_str(), note.1["data"]["account"]["to"].clone()), ("POST /v1/sessions/c1/note", Some("engine"), Value::Null));
    }

    /// A limit met while the owner's choice of another engine waits is not handled for good: the chat is told once that it stays on its
    /// account, and once the choice is gone with the mark still there — taken back, or dropped by the adapter at the move — the pool moves it,
    /// once; after a restart of the core as well. A chat that has gone to the other engine has no mark, and nothing is done.
    #[tokio::test]
    async fn a_limit_met_while_a_choice_waits_is_acted_on_when_it_is_gone() {
        let d = tempfile::tempdir().unwrap();
        let a: std::sync::Arc<Chats> = Default::default();
        let (s, p, one, two) = pool_of_two(d.path(), &a).await;
        let at = now_secs() - 5;
        a.set("c1", to_codex(at_limit(&one, at)));
        assert!(a.briefs()[0].leaving, "the poller's own word of it: nothing is asked of a chat put aside while its choice waits");
        // one poll, and what came of it: the task it starts ends with a request to the adapter, or there is none
        let poll = |wait: u64| { let (s, p, a) = (s.clone(), p.clone(), a.clone()); async move {
            s.limit_failovers(&p, &a.briefs());
            tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
            a.asked().into_iter().map(|(p, b)| (p, b["account"].clone())).collect::<Vec<_>>()
        } };
        assert_eq!(poll(700).await, [("POST /v1/sessions/c1/note".to_string(), Value::Null)]);
        for _ in 0..2 { assert!(poll(200).await.is_empty(), "told once while the choice waits"); }
        // what the core keeps of it is read at its start as it was
        let kept = |leaving: bool| { let mut b = a.briefs(); b[0].leaving = leaving; limit_hits_to_act(&mut crate::agents::AgentsState::load(&s.store).limit_seen.write().unwrap(), &p, &b, now_secs()).len() };
        assert_eq!((kept(true), kept(false)), (0, 1));
        // the choice is gone, the mark is the one it was
        a.set("c1", at_limit(&one, at));
        assert_eq!(poll(1500).await, [("DELETE /v1/sessions/c1".to_string(), Value::Null), ("POST /v1/sessions".to_string(), json!(two.id))]);
        assert!(poll(200).await.is_empty(), "moved once");
        assert_eq!(kept(false), 0);
        // an adapter that names the choice in the chat's record and not in its list: each poll finds it gone, and the chat is told once all the same
        let whys = |asked: Vec<(String, Value)>| asked.into_iter().map(|(_, b)| b["data"]["why"].clone()).collect::<Vec<_>>();
        a.set("c2", to_codex(at_limit(&one, at + 2)));
        for told in [vec![json!("engine")], vec![], vec![]] {
            s.limit_failovers(&p, &a.briefs().into_iter().map(|mut b| { b.leaving = false; b }).collect::<Vec<_>>());
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            assert_eq!(whys(a.asked()), told);
        }
        a.info.lock().unwrap().remove("c2");
        // the next limit of a chat that goes to the other engine: no mark there, nothing to do
        s.unblock_account(&one.id);
        a.set("c1", to_codex(at_limit(&two, at + 1)));
        s.limit_failovers(&p, &a.briefs());
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        assert_eq!(whys(a.asked()), [json!("engine")]);
        a.set("c1", json!({ "agent": "codex", "alive": true, "status": "idle", "account": null }));
        assert!(poll(200).await.is_empty());
    }

    /// An owner's server has no accounts placed on it: one named for a chat there is refused before the chat is stopped, by the owner's hand;
    /// at the limit of its gate, with a free account in the pool, the chat goes on running and gets the note of the gate.
    #[tokio::test]
    async fn a_chat_on_a_server_is_not_stopped_for_an_account() {
        let d = tempfile::tempdir().unwrap();
        let a: std::sync::Arc<Chats> = Default::default();
        let (s, _, one, two) = pool_of_two(d.path(), &a).await;
        let srv = format!("srv-{}", uuid::Uuid::new_v4().simple());
        s.store.put_host(&serde_json::from_value(json!({ "name": srv, "addr": "127.0.0.1", "port": serve(&a).await.rsplit_once(':').unwrap().1.parse::<u16>().unwrap(), "status": "online", "created_at": "t" })).unwrap()).unwrap();
        s.store.put_secret(&crate::hosts::secret_scope(&srv), crate::agentd::TOKEN_KEY, "t").unwrap();
        let mut chat = at_limit(&one, now_secs() - 5); chat["account"] = json!("");
        a.set("c1", chat);
        let e = s.reassign_session_account(&srv, "c1", Some(&two.id), false, false, None).await.unwrap_err();
        assert_eq!(format!("{e:#}"), format!("accounts are not placed on the server {srv}: sign in from a terminal on the server itself — nothing was changed"));
        assert!(a.asked().is_empty(), "nothing stopped, nothing started");
        s.failover_session(&srv, &a.briefs()[0]).await.unwrap();
        let asked = a.asked();
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert!(asked[0].0 == "POST /v1/sessions/c1/note" && asked[0].1["message"].as_str().unwrap().contains("the chat goes through the project gate"), "{asked:?}");
        assert_eq!((a.info.lock().unwrap()["c1"]["alive"].clone(), taken(&s, &srv)), (json!(true), (0, 0)));
    }

    #[test]
    fn switches_after_limit_hits_are_capped_per_project_and_hour() {
        let mut log = std::collections::HashMap::new();
        let t = 1_791_298_800u64;
        for i in 0..MAX_SWITCHES_PER_HOUR as u64 { assert!(take_switch(&mut log, "alpha", t + i * 60), "switch {i}"); }
        assert!(!take_switch(&mut log, "alpha", t + 600), "the seventh within the hour");
        assert!(take_switch(&mut log, "beta", t + 600), "another project has its own budget");
        assert!(!take_switch(&mut log, "alpha", t + 3599));
        assert!(take_switch(&mut log, "alpha", t + 3600), "the first switch has left the hour");
        assert!(!take_switch(&mut log, "alpha", t + 3601));
    }

    /// A move of the pool under the spending limits: with nothing in the way the request the limit cut goes again; a "stop", or
    /// limits that cannot be read, repeat none — and the note says why: an ordinary conversation in the core's words (or that the
    /// limits are not read, not the store's own words), a bot's conversation or worker that the bot repeats it itself once the
    /// limit lets go. The body of the adapter's request carries the decision. A record of the adapter says it is a bot's by its
    /// tag.
    #[test]
    fn a_move_under_the_spending_limits_repeats_no_request_and_says_why() {
        let stop = Held::Stop("the daily limit of $5.00 for srv is used up ($6.00 in 24 h): new turns are stopped until the spending drops; the limit is in “Models”".into());
        let note = |held: Option<&Held>, bot: bool| move_note("main", "spare", Some("five_hour"), ", resets in 2 h (15:00 UTC)", held, bot);
        let head = "account: main → spare, the limit five_hour is used up, resets in 2 h (15:00 UTC)";
        assert_eq!(note(None, false), (head.to_string(), true));
        assert_eq!(note(None, true), (head.to_string(), true));
        assert_eq!(note(Some(&stop), false), (format!("{head}; the request is not repeated — the daily limit of $5.00 for srv is used up ($6.00 in 24 h): new turns are stopped until the spending drops; the limit is in “Models”"), false));
        assert_eq!(note(Some(&stop), true), (format!("{head}; the request is not repeated now: the spending limit holds — the bot will repeat it when the limit lets go"), false));
        assert_eq!(note(Some(&Held::Unread), false), (format!("{head}; the request is not repeated — the spending limits were not read"), false));
        assert_eq!(note(Some(&Held::Unread), true), (format!("{head}; the request is not repeated now — the spending limits were not read: the bot will repeat it by itself"), false));
        assert_eq!(move_note("project gate", "spare", None, "", None, false).0, "account: project gate → spare, the limit is used up");
        // the adapter's request carries the decision
        let (text, retry) = note(Some(&stop), true);
        assert_eq!(reassign_body("c7dbb11a", Some("acc-2"), retry, true, Some(&text)), serde_json::json!({ "resume": "c7dbb11a", "reassign": true, "account": "acc-2", "env": {}, "unset": [], "retry_last": false, "by_limit": true, "note": text }));
        assert_eq!(reassign_body("c7dbb11a", None, true, true, None), serde_json::json!({ "resume": "c7dbb11a", "reassign": true, "account": "", "env": {}, "unset": [], "retry_last": true, "by_limit": true, "note": null }));
        // … and the note's fields beside its words: moved, from what to what, the window, whether the request goes again, and what
        // holds it
        assert_eq!(move_data(Some("main"), Some("spare"), Some("five_hour"), None), serde_json::json!({ "kind": "limit_move", "moved": true, "account": { "from": "main", "to": "spare" }, "window": "five_hour", "retried": true }));
        assert_eq!(move_data(None, Some("spare"), None, Some(&stop)), serde_json::json!({ "kind": "limit_move", "moved": true, "account": { "from": null, "to": "spare" }, "window": null, "retried": false, "held": "host_limit" }));
        assert_eq!(move_data(Some("main"), Some("spare"), None, Some(&Held::Unread))["held"], "unread");
        // (nothing moved: the account it was not moved to is not named)
        assert_eq!(not_moved_data(Some("main"), "agentd: 409 — the sign-in was already changed by the owner — nothing to move"), serde_json::json!({ "kind": "limit_move", "moved": false, "account": { "from": "main", "to": null }, "why": "owner" }));
        assert_eq!(not_moved_data(None, "the chat no longer has the mark of the limit — nothing to move")["why"], "no_mark");
        // a bot's record by its tag
        let list = vec![serde_json::json!({ "id": "c1", "bot": { "id": "a1b2c3d4e5f6", "kind": "chat" } }), serde_json::json!({ "id": "w1", "bot": { "id": "a1b2c3d4e5f6", "kind": "worker" } }), serde_json::json!({ "id": "o1" }), serde_json::json!({ "id": "o2", "bot": { "kind": "spy" } })];
        assert_eq!(crate::agents::summarize(&list).sessions.iter().map(|s| s.bot).collect::<Vec<_>>(), [true, true, false, false]);
    }

    #[test]
    fn rfc3339_roundtrip_and_until_text() {
        assert_eq!(parse_rfc3339("2026-10-06T15:00:00Z"), Some(1791298800));
        assert_eq!(parse_rfc3339("2026-10-06T15:00:00.5+02:00"), Some(1791291600));
        assert_eq!(parse_rfc3339("yesterday"), None);
        let now = 1791298800 - 80 * 60;
        assert_eq!(until_text_at(Some("2026-10-06T15:00:00Z"), now), ", resets in 1 h 20 min (15:00 UTC)");
        assert_eq!(until_text_at(Some("2026-10-06T15:00:00Z"), now + 75 * 60), ", resets in 5 min (15:00 UTC)");
        assert_eq!(until_text_at(Some("2026-10-06T15:00:00Z"), now + 20 * 60), ", resets in 1 h (15:00 UTC)");
        assert_eq!(until_text_at(Some("2026-10-06T15:00:00Z"), now + 100 * 60), ", the window has already reset (15:00 UTC)");
        assert_eq!(until_text_at(None, now), "");
    }
}
