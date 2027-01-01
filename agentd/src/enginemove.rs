//! A chat changes its engine in place: the same record, feed, directory and queue go on with another engine, which gets a retelling of what was said
//! (retell.rs). What the record keeps of it is here, how the change is made — and the line of the feed it leaves, which every reader of a journal of
//! two engines goes by.
//!
//! **The choice** (`choose`) is the chat's, not a message's: once it is on the record, every message handed over goes to the new engine — one
//! queued before it, a bot's event, the run of a job too —, and the next of them moves the chat. Until then nothing of the chat changes, and the
//! choice is taken back without a trace. A chat nobody has spoken in has nothing to be told: it is on the new engine at once.
//!
//! **When.** `waits` alone says what a move waits for: the end of a turn, the owner's answer, the work left in the background, the terminal. The
//! message lies in the queue meanwhile, on the disk, and whatever ends that wait looks again (`go`) — so does the clock. A look that finds
//! nothing to do writes nothing. An empty queue moves nothing: a chat brought up for its own sake is brought up on the engine whose record is whole.
//!
//! **The change** is made in the first step of the start that follows (`before_start`): one write of the record (`change`), with nothing of the
//! former process at work any more — a line of it read after that would go to the next engine's handler —, then the feed's line. The record says
//! that a change has been made until the new engine is up (`Engines::moving`): an adapter that goes anywhere in between takes it up from there.
//!
//! **The way back.** While the new engine has accepted no turn, the one before is kept whole (`Engines::left`): chosen again, it goes on with its own
//! conversation. An engine that does not start is no reason to go back by itself: the message waits, and the feed says how to return.
//!
//! **Rights** never widen by themselves: the mode on the new engine is the widest that is not wider than the chat's is at the move (`mode_for`).
use crate::bots;
use crate::engines::title;
use crate::journal::Kind;
use crate::session::{bypass_allowed, limit_hit_expired, marks_of, now_ms, Meta, Session, Status};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// What `/health` and a chat's `caps` say of this adapter: 1 — `POST` and `DELETE /v1/sessions/{id}/engine`, `Info::engine_next` and
/// `Info::engine_left`.
pub const ENGINE_SWITCH: u32 = 1;
/// How long a process stopped for the move is waited for (as a restart waits for one, session.rs `restart_if`).
const EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(6);
/// How long after the end of a turn or a task Claude Code may still begin a turn by itself (`waits`): it does within a moment, or not at all (a probe
/// of the CLI).
const GOES_ON_MS: u64 = 5_000;

/// What the chat's record keeps of its engines besides the present one (`Meta::engine`). One write of the record is the change: neither the
/// choice, nor the engine left, nor the retelling owed can be there without the others. A chat that never changed its engine has none of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Engines {
    /// The owner's choice of another engine: it waits for the next message
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Choice>,
    /// The engine the chat has left, whole, while a return to it costs no retelling: until the new one has accepted a turn
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Side>,
    /// The engine's own conversation is new and the chat is not: what was said goes with the next message, until a turn that carried it is
    /// accepted
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owed: Option<Owed>,
    /// … and what has come of it so far; goes with it
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried: Option<Tried>,
    /// The engines' own conversations this chat has had before the present one: their records on the disk are this chat's — no other chat is
    /// made of them (session.rs `sync_disk`), and they go when it is deleted (`remove`)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub past: Vec<Past>,
    /// The change just made, until the engine it went to is up
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving: Option<Moving>,
}

impl Engines {
    /// What a copy of the chat takes along — a fork, one brought from another workspace —: the retelling it owes, for the engine's own record is
    /// a copy too. Neither the choice nor the engines left: their records are the chat's it was copied from.
    pub fn of_a_copy(owed: Option<Owed>) -> Option<Box<Engines>> { owed.map(|o| Box::new(Engines { owed: Some(o), ..Default::default() })) }

    /// Nothing is kept: the record has no such field then.
    pub fn is_empty(&self) -> bool { self.next.is_none() && self.left.is_none() && self.owed.is_none() && self.tried.is_none() && self.past.is_empty() && self.moving.is_none() }

    /// A conversation of `agent` the chat has had before, once.
    pub fn former(&mut self, agent: &str, id: &str) {
        if !self.past.iter().any(|p| p.agent == agent && p.id == id) { self.past.push(Past { agent: agent.to_string(), id: id.to_string() }); }
    }
}

/// The owner's choice of another engine (`Engines::next`): what the core resolved for it, as for a new chat of that engine.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    /// The mode asked for: taken when it is not wider than the chat's own at the move
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub env: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unset: Vec<String>,
    /// When it was made, ms
    #[serde(default)]
    pub at: u64,
    /// The owner's word not to wait for background tasks: they end with the process
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub past_tasks: bool,
    /// `chat` — a bot's chat beside its main one: the choice is of this chat alone
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

/// One engine's side of the record (`Engines::left`): everything that belongs to the engine and not to the chat.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Side {
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced_lines: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub imported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_v: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_off: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_thinking_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_ttl: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub env: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unset: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_at: Option<String>,
    /// What the engine's own conversation had cost by its own count when the chat left it (`cost_from` of the divider of a return)
    #[serde(default)]
    pub cost_total: f64,
    /// Where the feed was when the chat left it: what the owner wrote after it this engine never saw
    #[serde(default)]
    pub seq: u64,
    /// What it had not been told yet itself when the chat left it — its own conversation was lost, or the last of its record —: it is owed that still
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owed: Option<Owed>,
    /// The mode the last move gave the chat, and whether another one has stood in the record since: then the owner's word is newer than the mode of
    /// this side, and a return is not wider than it (`mode_back`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub touched: bool,
}

/// A retelling that is owed (`Engines::owed`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Owed {
    /// `engine` — the chat changed its engine; `lost` — the engine has no such conversation any more, or cannot open one again; `account` —
    /// the record stayed under the former sign-in; `back` — a return: only what the owner wrote since goes
    pub why: String,
    /// The engine before (`engine`, `back`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Only what the feed has after this event is told (`back`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
}

/// What has come of the retelling owed, with the engine it is owed to (`Engines::tried`, retell.rs).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tried {
    /// How many turns the engine has failed with it, for a reason of its own
    #[serde(default, skip_serializing_if = "none")]
    pub times: u32,
    /// The engine's own record of the conversation has the text, though no turn that carried it was heard (Claude Code)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept: bool,
    /// The owner has been told that the messages go without it
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub said: bool,
}
fn none(n: &u32) -> bool { *n == 0 }

/// An engine's own conversation the chat had before (`Engines::past`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Past {
    pub agent: String,
    pub id: String,
}

/// A change that has been made and whose engine is not up yet (`Engines::moving`). The record is written before the feed's line and the start, so
/// that nothing of the change is there without the rest: an adapter that goes in between finds here what is still to be done.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Moving {
    /// The last event of the feed before the change: a divider after it is this change's, and is not written twice
    pub after: u64,
    /// `data` of that divider
    pub data: Value,
    /// The owner has been told that the engine does not start: once, not at every try of the clock
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
}

/// The `subtype` of the feed's line of a change of engine.
pub const SWITCHED: &str = "engine_switched";

/// The feed's line of a change of engine, the divider: `data` = `{ message, from: {agent, model}, to: {agent, model}, mode: {from, to} | null,
/// back, scope, cost_from, stopped_tasks }`. What stands before it was said to `from`, what stands after it — to `to`. `cost_from` — where the
/// count of the engine that goes on stands: 0 for a new conversation of its own, its former total for a return.
pub fn is_divider(ev: &Value) -> bool { ev.get("kind").and_then(|k| k.as_str()) == Some("system") && ev.get("subtype").and_then(|s| s.as_str()) == Some(SWITCHED) }

/// The engine before, at a divider (`is_divider`); None — any other event.
pub fn left_at(ev: &Value) -> Option<&str> { is_divider(ev).then(|| ev.pointer("/data/from/agent").and_then(|a| a.as_str()).unwrap_or("")) }

/// Where the count of the money begins after a divider.
pub fn cost_from(ev: &Value) -> f64 { ev.pointer("/data/cost_from").and_then(|c| c.as_f64()).filter(|c| c.is_finite() && *c >= 0.0).unwrap_or(0.0) }

impl Session {
    /// What the record keeps of the chat's engines, changed by `f` and written when it has changed; nothing left of it — no field.
    pub(crate) fn engines_with<T>(&self, f: impl FnOnce(&mut Engines) -> T) -> T {
        let (out, changed) = {
            let mut m = self.meta.lock().unwrap();
            let was = m.engine.take().map(|b| *b).unwrap_or_default();
            let mut e = was.clone();
            let out = f(&mut e);
            e.tried.take_if(|t| *t == Tried::default());
            let changed = e != was;
            m.engine = (!e.is_empty()).then(|| Box::new(e));
            (out, changed)
        };
        if changed { self.save_meta(); }
        out
    }

    /// A debt as it stands on the record (tests; what writes one is retell.rs `lost` and the change itself, `change`).
    #[cfg(test)]
    pub(crate) fn owe(&self, why: &str, from: Option<&str>, since: Option<u64>) {
        self.engines_with(|e| e.owed = Some(Owed { why: why.to_string(), from: from.map(str::to_string), since }));
    }
}

// ---- the permission mode: the nearest one that is not wider ----

/// How much an engine may do in a mode without the owner's word: 0 — it reads; 1 — it asks before every edit and command; 2 — it edits files by
/// itself, a command needs the owner or a rule; 3 — it acts by itself inside a sandbox, off the network; 4 — it acts by itself, a classifier
/// checks; 5 — nothing checks it.
fn width(engine: &str, mode: Option<&str>) -> u8 {
    let m = mode.unwrap_or("default");
    match engine {
        "claude" => match m { "plan" | "dontAsk" => 0, "acceptEdits" => 2, "auto" => 4, "bypassPermissions" => 5, _ => 1 },
        // (what the names mean to it codex.rs `approval` says: Claude Code's `default`, `acceptEdits` and `auto` are its `on-request` there)
        "codex" => match crate::codex::approval(Some(m)) { ("never", "danger-full-access") => 5, (_, "read-only") => 0, ("untrusted", _) => 1, _ => 3 },
        // (headless, it edits by itself in its asking mode too, and declines the commands it would ask about)
        "antigravity" => match crate::agy::mode_flags(Some(m)).join(" ").as_str() { "--dangerously-skip-permissions" => 5, "--mode plan" => 0, _ => 2 },
        // (it asks nothing: the word in its record is a level of thinking)
        "pi" => 5,
        "omp" => if m == "plan" { 0 } else { 1 },
        "dsh" => if crate::dsh::grants(Some(m)) { 5 } else if crate::dsh::refuses(Some(m)) { 0 } else { 1 },
        _ => 1,
    }
}

/// The modes an engine is offered in (its `caps.modes`), the narrowest first, each with its width.
fn modes_of(engine: &str) -> &'static [(&'static str, u8)] {
    match engine {
        "claude" => &[("plan", 0), ("default", 1), ("acceptEdits", 2), ("auto", 4), ("bypassPermissions", 5)],
        "codex" => &[("untrusted", 1), ("on-request", 3), ("never", 5)],
        "antigravity" => &[("plan", 0), ("acceptEdits", 2), ("auto", 5)],
        "omp" => &[("plan", 0), ("default", 1)],
        "dsh" => &[("default", 1), ("bypassPermissions", 5)],
        _ => &[],
    }
}

/// How wide a mode the chat may get when it leaves `from` in `mode`: as wide as it is now — and never one without questions where the
/// workspace's policy forbids them (`bypass`: session.rs `bypass_allowed`). pi never asked, so what it did was no word of the owner to another
/// engine: as wide as the owner names for the new one, or one that asks.
fn cap(from: &str, mode: Option<&str>, named: bool, bypass: bool) -> u8 {
    let now = if from == "pi" && !named { 1 } else { width(from, mode) };
    if bypass { now } else { now.min(3) }
}

/// The mode of the chat on `to`: the one `asked` for when it is not wider than the chat's now, else the widest that is not; None — the engine has
/// no modes (pi). The refusal is the owner's to read: a chat that asks goes to no engine that cannot — pi, which asks nothing, and Antigravity,
/// which edits by itself and declines every command.
fn mode_for(from: &str, mode: Option<&str>, to: &str, asked: Option<&str>, bypass: bool) -> Result<Option<&'static str>, String> {
    let cap = cap(from, mode, asked.is_some(), bypass);
    let cannot = || t!("{} cannot ask for permission — the chat stays on {} while it is in the mode “{}”. Change the chat's mode and choose {} once more", title(to), title(from), mode_name(from, mode), title(to));
    if to == "pi" {
        if !bypass { return Err(said!("{} does not ask before it acts, and the workspace's policy forbids work without questions — the chat stays on {}", title(to), title(from)).into()) }
        return if cap == 5 { Ok(None) } else { Err(cannot()) }
    }
    // (a chat nobody answers for stays one: what is not allowed there is refused, not asked)
    if to == "dsh" && mode == Some("dontAsk") && cap == 0 { return Ok(Some("dontAsk")) }
    let list = modes_of(to);
    if let Some((m, _)) = asked.and_then(|a| list.iter().find(|(id, w)| *id == a && *w <= cap)) { return Ok(Some(m)) }
    if cap == 1 && !list.iter().any(|(_, w)| *w == 1) { return if from == "pi" { Ok(Some("acceptEdits")) } else { Err(cannot()) } }
    // (an engine without a reading mode asks: nothing is done there without the owner's word)
    Ok(list.iter().rev().find(|(_, w)| *w <= cap).or_else(|| list.iter().find(|(_, w)| *w == 1)).map(|(m, _)| *m))
}

/// The mode a chat comes back in to the engine it left (`l`), from `from` in `now`: the one it had there, unless another than the move gave has
/// stood in the record since — then it is not wider than that one. Nor one without questions where they are not to be done without (`bypass`).
fn mode_back(l: &Side, from: &str, now: Option<&str>, bypass: bool) -> Result<Option<String>, String> {
    let (had, own) = (width(&l.agent, l.permission_mode.as_deref()), !l.touched && now == l.given.as_deref());
    if (own || had <= cap(from, now, true, bypass)) && (bypass || had <= 3) { return Ok(l.permission_mode.clone()) }
    Ok(mode_for(from, now, &l.agent, None, bypass)?.map(str::to_string))
}

/// A mode as the composer of the app calls it (agents/ui adapters.ts `modeLabel`).
fn mode_name(engine: &str, mode: Option<&str>) -> &'static str {
    match (engine, shown_mode(engine, mode).unwrap_or("default")) {
        ("claude", "default") => t!("Manual"),
        ("claude", "acceptEdits") => t!("Accept edits"),
        ("claude", "plan") => t!("Plan"),
        ("claude", "bypassPermissions") => t!("Bypass"),
        ("claude", "dontAsk") => t!("Don't ask"),
        ("codex", "on-request") => t!("on request"),
        ("codex", "untrusted") => t!("untrusted"),
        ("codex", "never") => t!("never ask"),
        ("antigravity", "acceptEdits") => t!("Accept file edits"),
        (_, "auto") => t!("Auto"),
        (_, "plan") => t!("plan only"),
        (_, "bypassPermissions") => t!("without asking"),
        (_, "dontAsk") => t!("never ask"),
        _ => t!("ask"),
    }
}

/// The mode of a record as its engine offers it: a record may have none — the engine's own default — or, on Codex, Claude Code's word for one
/// (codex.rs `approval`). None — the engine has no modes.
fn shown_mode<'a>(engine: &str, mode: Option<&'a str>) -> Option<&'a str> {
    if engine == "pi" { return None }
    let m = mode.unwrap_or("default");
    Some(if engine != "codex" { m } else { match crate::codex::approval(Some(m)) { ("never", "danger-full-access") => "never", ("untrusted", "workspace-write") => "untrusted", ("on-request", _) => "on-request", _ => m } })
}

/// What the choice comes to on record `m` as it is now: whether it is a return to the engine just left, which goes on with its own conversation,
/// and the mode the chat gets.
fn planned(m: &Meta, next: &Choice, bypass: bool) -> Result<(bool, Option<String>), String> {
    if let Some(l) = left_of(m).filter(|l| l.agent == next.agent) { return Ok((goes_on(l), mode_back(l, &m.agent, m.permission_mode.as_deref(), bypass)?)) }
    if let Some(mode) = bots::engine_mode(m, next.permission_mode.as_deref()) { return Ok((false, Some(mode))) }
    Ok((false, mode_for(&m.agent, m.permission_mode.as_deref(), &next.agent, next.permission_mode.as_deref(), bypass)?.map(str::to_string)))
}

fn left_of(m: &Meta) -> Option<&Side> { m.engine.as_ref()?.left.as_ref() }

/// Whether the engine left goes on with its own conversation when the chat comes back. pi and Oh My Pi begin a new one at every start (acp.rs), and
/// one that had lost its own has none: a return to it is a move as any other, all of the talk is told, and nobody is promised otherwise.
fn goes_on(l: &Side) -> bool { (!crate::engines::is_acp(&l.agent) || crate::dsh::is(&l.agent)) && l.owed.as_ref().is_none_or(|o| o.why == "account") }

// ---- what the chat is asked and what it says ----

/// The owner's choice as the core hands it over (`POST /v1/sessions/{id}/engine`): the engine, what it runs with — a field left out is the engine's
/// own default, or, at a return, what the chat had there —, the sign-in as the core resolved it, `wait_tasks: false` — "don’t wait".
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct Ask {
    pub agent: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub env: Option<HashMap<String, String>>,
    #[serde(default)]
    pub unset: Option<Vec<String>>,
    #[serde(default)]
    pub wait_tasks: Option<bool>,
    #[serde(default)]
    pub scope: Option<String>,
}

impl Ask {
    /// The sign-in is named: the core sends its three fields together, the gate — with nothing in them.
    fn signed(&self) -> bool { self.account.is_some() || self.env.is_some() || self.unset.is_some() }
    /// Nothing but the engine and "don’t wait".
    fn flag_alone(&self) -> bool {
        let words = [&self.model, &self.effort, &self.tier, &self.permission_mode, &self.scope];
        words.iter().all(|w| w.is_none()) && self.context_window.is_none() && !self.signed()
    }

    /// The choice as the record keeps it. `left` — the engine it would return to: what is not named is as the chat had it there, also when the way
    /// back closes before the chat moves.
    fn choice(self, left: Option<&Side>) -> Choice {
        let (signed, word) = (self.signed(), |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
        let mut c = Choice {
            agent: self.agent, model: word(self.model), context_window: self.context_window, effort: word(self.effort), tier: word(self.tier),
            permission_mode: word(self.permission_mode), account: self.account, env: self.env.unwrap_or_default(), unset: self.unset.unwrap_or_default(),
            at: now_ms(), past_tasks: self.wait_tasks == Some(false), scope: self.scope.filter(|s| s == "chat"),
        };
        if let Some(l) = left.filter(|l| l.agent == c.agent) {
            // (the window is its model's)
            if c.model.is_none() || c.model == l.model { c.model = l.model.clone(); c.context_window = c.context_window.or(l.context_window); }
            c.effort = c.effort.or_else(|| l.effort.clone());
            c.tier = c.tier.or_else(|| l.service_tier.clone());
            if !signed { (c.account, c.env, c.unset) = (l.account.clone(), l.env.clone(), l.unset.clone()); }
        }
        // (as a new chat on that model has it: session.rs `Manager::create`)
        c.context_window = c.context_window.or_else(|| c.model.as_deref().and_then(crate::codex::default_context_window));
        c
    }
}

fn agent_of(s: &Session) -> String { s.meta.lock().unwrap().agent.clone() }
fn choice_of(s: &Session) -> Option<Choice> { s.meta.lock().unwrap().engine.as_ref()?.next.clone() }
/// Whether a choice of another engine waits in the chat.
pub(crate) fn chosen(s: &Session) -> bool { bots::engine_waits(&s.meta.lock().unwrap()) }
/// The title of the engine the chat is to go to; None — no choice waits.
pub(crate) fn next_title(s: &Session) -> Option<&'static str> { choice_of(s).map(|c| title(&c.agent)) }

/// The refusal of what is asked of the present engine while the chat is leaving it: `what` — what would be done. None — no choice waits.
pub(crate) fn leaving_refusal(s: &Session, what: crate::i18n::Text) -> Option<crate::i18n::Said> { next_title(s).map(|t| said!("the chat is moving to {t}: {what} — cancel the change first — nothing was changed")) }

/// What an edit of a message would do to a chat that is leaving its engine, and the leave given to a declined call of Antigravity
/// (`leaving_refusal`).
pub(crate) const EDIT_LEAVING: crate::i18n::Text = text!("an edit would start the former engine anew");
pub(crate) const ALLOW_LEAVING: crate::i18n::Text = text!("the permission would go to the engine it is leaving");

/// `engine_next` and `engine_left` of the chat's record, for the app and the core (session.rs `Info`): the choice that waits — what the chat gets
/// with it now, what it waits for —, and the engine just left, while a return to it costs no retelling. Never an environment.
pub(crate) fn shown(s: &Session) -> (Option<Value>, Option<Value>) {
    let m = { let m = s.meta.lock().unwrap(); if m.engine.is_none() { return (None, None) } m.clone() };
    let left = left_of(&m).filter(|l| goes_on(l)).map(|l| json!({ "agent": l.agent, "model": l.model, "account": l.account }));
    let next = m.engine.as_ref().and_then(|e| e.next.as_ref()).map(|n| {
        let (back, mode) = match planned(&m, n, bypass_allowed()) { Ok((back, to)) => (back, modes(&m, &n.agent, to.as_deref())), Err(_) => (false, Value::Null) };
        json!({ "agent": n.agent, "model": n.model, "effort": n.effort, "tier": n.tier, "account": n.account, "mode": mode, "back": back, "at": n.at, "waits": waits(s), "tasks": s.work_left(at_limit(&m)), "scope": n.scope })
    });
    (next, left)
}

/// `mode: {from, to}` of a choice, an answer and a divider: the chat's mode now and the one it gets on `agent`; null — that engine has none. A bot's
/// chat works in its engine's own full mode, which its start puts into the record (bots.rs `full_mode`).
fn modes(m: &Meta, agent: &str, to: Option<&str>) -> Value {
    let to = if m.bot.is_some() { bots::full_mode(agent).or(to) } else { to };
    match shown_mode(agent, to) { Some(to) => json!({ "from": shown_mode(&m.agent, m.permission_mode.as_deref()), "to": to }), None => Value::Null }
}

/// The answer of the route: `switched` — `same`, `now` or `message` —, and of a choice that waits what the record shows of it.
fn answer(s: &Session, switched: &str, mode: Value) -> Value {
    let next = shown(s).0;
    let mut v = json!({ "switched": switched });
    let mode = next.as_ref().map(|n| n["mode"].clone()).unwrap_or(mode);
    if !mode.is_null() { v["mode"] = mode; }
    if next.as_ref().is_some_and(|n| n["back"] == true) { v["back"] = json!(true); }
    if let Some(n) = next { v["engine_next"] = n; }
    v
}

/// `POST /v1/sessions/{id}/engine`: the owner's choice of engine for the chat. The chat's own — a choice that waited is taken back, and nothing else
/// of the request is read; `{agent, wait_tasks}` of the choice that waits — the flag alone; else the choice replaces the one that waited, whole.
/// It waits for the chat's next message — one that waits in the queue already is that message —; a chat nobody has spoken in is on the new engine
/// at once. The error — why not, in the owner's words: nothing is changed then, and nothing stopped.
pub(crate) async fn choose(s: &Arc<Session>, ask: Ask) -> Result<Value, String> {
    // (the flag first: said late, of an engine the chat has gone to since, it takes back no choice made after that)
    if let Some(wait) = ask.wait_tasks.filter(|_| ask.flag_alone()) {
        if s.engines_with(|e| e.next.as_mut().filter(|n| n.agent == ask.agent).map(|n| n.past_tasks = !wait).is_some()) {
            let said = answer(s, "message", Value::Null);
            crate::hub::touch();
            go(s, true);
            return Ok(said)
        }
        // (a page that has not heard yet that the choice was taken back, or is another one: no new choice, with no sign-in, comes of it)
        return Err(said!("the change to {} no longer waits", title(&ask.agent)).into())
    }
    if ask.agent == agent_of(s) { drop_choice(s); return Ok(json!({ "switched": "same" })) }
    let next = { let m = s.meta.lock().unwrap(); ask.choice(left_of(&m)) };
    if let Some(why) = refusal(s, &next).await { return Err(why) }
    if !s.spoken() { if let Some(said) = at_once(s, &next).await? { return Ok(said) } }
    // (the chat has gone there while this was looked at: a choice made twice, by another device too, as the turn it waited for ended)
    if next.agent == agent_of(s) { drop_choice(s); return Ok(json!({ "switched": "same" })) }
    tracing::info!("session {}: engine {} is chosen: the chat moves to it with the next message", short(s), next.agent);
    s.engines_with(|e| e.next = Some(next));
    // (said before the move it may begin right now is made)
    let said = answer(s, "message", Value::Null);
    crate::hub::touch();
    bots::engine_choice(s);
    go(s, true);
    Ok(said)
}

/// `DELETE` of the path: the choice that waits is taken back, and what waited for it goes to the engine the chat is on. Whether there was one.
pub(crate) fn drop_choice(s: &Arc<Session>) -> bool {
    if !s.engines_with(|e| e.next.take().is_some()) { return false }
    crate::hub::touch();
    goes_on_here(s);
    true
}

/// What waits in the queue goes to the present engine: a bot's chat is moved as a wake moves it, any other as the clock moves it — at rest, with
/// nothing on its way.
fn goes_on_here(s: &Arc<Session>) {
    if tokio::runtime::Handle::try_current().is_err() { return }
    if s.meta.lock().unwrap().bot.is_some() { bots::kick(s, &bots::in_terminal) } else { bots::look_at_queues(std::slice::from_ref(s)) }
}

/// Why the chat may not go to the engine of `next`, in the owner's words; None — it may. Asked at the choice, and again at the move: the engine may
/// be gone by then, the chat's mode another, the bot a dispatcher.
async fn refusal(s: &Session, next: &Choice) -> Option<String> {
    let m = s.meta.lock().unwrap().clone();
    let to = next.agent.as_str();
    if let Some(gone) = crate::engines::retired_error(&m.agent) { return Some(gone.trim_end_matches('.').to_string()) }
    if crate::engines::get(to).is_none() { return Some(t!("{} is no longer supported", crate::engines::retired(to).map(str::to_string).unwrap_or_else(|| bots::one_line(to, 40)))) }
    if let Some(why) = bots::engine_refusal(&m, to, &s.user_home()) { return Some(why) }
    // the tools the chat is denied are held by the engines that read such rules alone (session.rs `claude_args`, agy.rs `agy_sync_rules`): on another
    // one they would be free. Not asked of the engine the chat had with them
    let reads = to == "claude" || crate::engines::is_agy(to) || left_of(&m).is_some_and(|l| l.agent == to);
    if !m.disallowed_tools.is_empty() && !reads { return Some(t!("tools are forbidden in the chat ({}), and {} does not know such bans", bots::one_line(&m.disallowed_tools.join(", "), 120), title(to))) }
    if let Err(why) = planned(&m, next, bypass_allowed()) { return Some(why) }
    if !here(s, to).await { return Some(t!("{} is missing from this workspace", title(to))) }
    None
}

/// Whether the engine is installed here — or it is not known.
#[cfg(not(test))]
async fn here(_: &Session, engine: &str) -> bool { crate::engines::installed(engine).await != Some(false) }
/// … in tests no shell is asked: the engines a test takes away from a chat are not here.
#[cfg(test)]
async fn here(s: &Session, engine: &str) -> bool { !tests::GONE.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(id, e)| *id == s.id() && e == engine) }

/// A chat nobody has spoken in: the choice is its record's right away — no line in the feed, nothing to retell; a process that runs is ended first,
/// and the new engine started in its place. None — somebody has spoken by now, or does in the terminal: the choice waits, as in any chat.
async fn at_once(s: &Arc<Session>, next: &Choice) -> Result<Option<Value>, String> {
    let _one = s.start_lock().lock().await;
    let quiet = |s: &Session| !s.spoken() && s.in_flight() == 0 && !matches!(s.status(), Status::Working | Status::Waiting);
    // (nor in one that is talked with for the first time: the choice waits for the end of the call, as in any chat)
    if !quiet(s) || in_terminal(s) || crate::voicecall::holds(s) { return Ok(None) }
    let ran = s.alive();
    if ran && !end(s, || quiet(s)).await.map_err(|e| format!("{e:#}"))? { return Ok(None) }
    if !s.hands_free().await { return Err(said!("the chat's former process is still ending: choose the engine again in a few seconds").into()) }
    s.engines_with(|e| e.next = Some(next.clone()));
    let was = s.meta.lock().unwrap().clone();
    let made = change(s, next, bypass_allowed(), 0);
    s.set_leaving(false);
    // (the mode was narrowed, the choice replaced since the look a moment ago: the chat is as it was, its process started again)
    let mode = match &made { Ok(_) => modes(&was, &next.agent, s.meta.lock().unwrap().permission_mode.as_deref()), Err(_) => Value::Null };
    if made.is_err() { s.engines_with(|e| if e.next.as_ref() == Some(next) { e.next = None; }); }
    // (as a new chat of that engine is started: there is nothing to bring back. Before the answer, for the first message comes right after it)
    if ran || moves(s) { if let Err(e) = s.spawn(false).await { s.emit(json!({ "kind": "error", "message": format!("{e:#}") })); } }
    match made { Ok(_) => Ok(Some(answer(s, "now", mode))), Err(Unmade::No(why)) => Err(why), Err(Unmade::Other) => Ok(Some(answer(s, "message", Value::Null))) }
}

fn short(s: &Session) -> String { s.id().chars().take(8).collect() }

// ---- when ----

/// The account of the chat's engine is at its usage limit.
fn at_limit(m: &Meta) -> bool { m.limit_hit.as_ref().is_some_and(|h| if m.bot.is_some() { crate::botlimit::in_force(m, h, now_ms()) } else { !limit_hit_expired(h, now_ms() / 1000) }) }

/// What the move of a chat waits for besides a message — the one place that says it: `terminal` — the owner has it in the terminal; `call` — the owner
/// talks with it by voice; `request` — its
/// engine has asked and waits for the answer; `turn` — a turn runs, or a message is on its way; `tasks` — work left in the background, which would
/// end with the process. None — it may go now. Nothing has been said to a process that is only starting: one that never comes up holds nobody.
///
/// The status is at rest while Claude Code already is in a turn it makes by itself: for what was written into the turn before, and for a task that
/// has ended — that turn is what the task was waited for. It says so when it begins one (`turn_begun`), and it begins one at once or not at all: a
/// message may have been answered within the turn that ran.
pub(crate) fn waits(s: &Session) -> Option<&'static str> {
    if in_terminal(s) { return Some("terminal") }
    // (looked at before the process: it is changed for a call, and there is none for a moment)
    if crate::voicecall::holds(s) { return Some("call") }
    if !s.alive() || s.status() == Status::Starting { return None }
    if s.status() == Status::Waiting || !s.pending.lock().unwrap().is_empty() { return Some("request") }
    let goes_on = just_ended(s);
    if s.status() == Status::Working || s.in_flight() > 0 || s.turn_open() || s.turn_begun() || goes_on && s.owed() > 0 { return Some("turn") }
    let (past, limit) = { let m = s.meta.lock().unwrap(); (m.engine.as_ref().and_then(|e| e.next.as_ref()).is_some_and(|n| n.past_tasks), at_limit(&m)) };
    // (the owner's "don’t wait"; the subagents of an engine at its limit do no more)
    if past { return None }
    if s.work_left(limit) > 0 { return Some("tasks") }
    (goes_on && s.task_over()).then_some("turn")
}

/// A turn or a task of the chat has only just ended (`GOES_ON_MS`).
fn just_ended(s: &Session) -> bool { now_ms().saturating_sub(s.ended_at()) < GOES_ON_MS }

/// The chats whose terminal is being opened: their process has been stopped for it, and the terminal is not there yet (main.rs `session_tui`).
static OPENING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// The terminal of chat `s` is being opened until this is dropped: a message that comes meanwhile does not start the chat beside it.
pub(crate) struct Opening(Arc<Session>);
pub(crate) fn opening(s: &Arc<Session>) -> Opening { OPENING.lock().unwrap_or_else(|e| e.into_inner()).push(s.id()); Opening(s.clone()) }
impl Drop for Opening {
    fn drop(&mut self) {
        { let (id, mut o) = (self.0.id(), OPENING.lock().unwrap_or_else(|e| e.into_inner())); if let Some(i) = o.iter().position(|x| *x == id) { o.swap_remove(i); } }
        // (one that did not open holds nobody)
        go(&self.0, true);
    }
}
/// The owner holds the chat in the terminal, or is about to.
pub(crate) fn in_terminal(s: &Session) -> bool { let id = s.id(); bots::in_terminal(&id) || OPENING.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|x| *x == id) }

/// Whether the queue holds something that may go now: a message, not held by the owner's stop — nor, in a bot's chat, by the owner's pause, the
/// core's spending stop, the budget of the conversation (botlimit.rs `queue_moves`; the usage limit holds nothing while a choice waits).
fn moves(s: &Session) -> bool {
    let bot = s.meta.lock().unwrap().bot.is_some();
    s.queue_len() + s.in_flight() > 0 && !s.queue_paused() && (!bot || crate::botlimit::queue_moves(s) && !crate::botpause::settings_behind(s))
}

/// A message written to a chat that is to change its engine (session.rs `prompt_as`): into the queue — on the disk before anything is stopped for it
/// —, and the chat moves as soon as it may, without a process too. So with one that comes when the change is made and the new engine is being
/// started. The owner's own word while the queue waits after the owner's stop goes first, and the pause is over, as at any message. The answer of the
/// message; None — it is a message as any.
pub(crate) fn takes(s: &Arc<Session>, content: &Value, extra: &Value) -> Option<Value> {
    if !chosen(s) && !between(s) { return None }
    let content = match content { Value::String(t) => json!([{ "type": "text", "text": t }]), c => c.clone() };
    let first = s.queue_paused() && marks_of(extra).is_null();
    let item = if first { s.queue_push_first_as(content, extra.clone()) } else { s.queue_push_as(content, extra.clone()) };
    if first { s.set_queue_paused(false); }
    go_now(s, true);
    Some(json!({ "queued": item, "waits_for": "engine" }))
}

/// Whether the chat is between two processes at this very moment: the former has ended for a change of engine, the new engine is being started. It is
/// no chat that does not run: a message waits for that start, and a stop is of it, not of the chat's record (main.rs `session_delete`).
pub(crate) fn between(s: &Session) -> bool {
    !s.alive() && s.meta.lock().unwrap().engine.as_ref().is_some_and(|e| e.next.is_some() || e.moving.is_some()) && s.start_lock().try_lock().is_err()
}

/// A look at a chat with a choice: it moves when a message waits and nothing holds it (`waits`), else nothing is done and nothing written — whoever
/// ends what holds it looks again. `word` — somebody has just asked for the chat to go on (a message, the choice itself, the owner's "go on"): it is
/// started when nothing runs, though its process was stopped on purpose.
pub(crate) fn go(s: &Arc<Session>, word: bool) {
    if !chosen(s) { return }
    // (a word said while the process that was stopped is on its way out: what that one was in the middle of holds nobody any more, and `step` waits for its
    // end)
    if waits(s).is_none() || word && s.alive() && s.stopping() { if moves(s) { go_now(s, word); } return }
    // (held only for a turn Claude Code may begin by itself: one that does not come ends nothing, so the chat is looked at again — and shown as it is
    // then — when its time is over)
    if s.status() == Status::Idle && !s.turn_begun() && just_ended(s) && tokio::runtime::Handle::try_current().is_ok() {
        let s = s.clone();
        tokio::spawn(async move { tokio::time::sleep(std::time::Duration::from_millis(GOES_ON_MS)).await; crate::hub::touch(); go(&s, false); });
    }
}

fn go_now(s: &Arc<Session>, word: bool) {
    if tokio::runtime::Handle::try_current().is_err() { return }
    // (a word is newer than the stop it finds, not than one that comes after it)
    let (s, word) = (s.clone(), word && (!s.alive() || s.stopping()));
    tokio::spawn(async move { if let Err(e) = step(&s, word).await { tracing::warn!("session {}: change of engine: {e:#}", short(&s)); } });
}

/// The move itself, one start at a time: everything is looked at again under the lock of the starts, the process that runs is ended, and the start
/// that follows makes the change (`before_start`). A choice taken back meanwhile, a chat that is no longer at rest: nothing is stopped; the message
/// then goes to the engine the chat has.
async fn step(s: &Arc<Session>, word: bool) -> Result<()> {
    let one = s.start_lock().lock().await;
    let due = |s: &Session| chosen(s) && moves(s) && waits(s).is_none();
    // (on its way out already: the owner's stop, the terminal taking the chat over)
    if s.alive() && s.stopping() && word { s.wait_exit(EXIT_WAIT).await; }
    if s.alive() {
        // (one that takes longer still: its end takes the change up, `process_gone`)
        if s.stopping() { if word { s.set_leaving(true); } return Ok(()) }
        // (a choice taken back as the message for it came: nobody else looks at what waits)
        if !due(s) { drop(one); if !chosen(s) { goes_on_here(s); } return Ok(()) }
        if let Some(next) = choice_of(s) { if let Some(why) = refusal(s, &next).await { refuse(s, &next, &why); drop(one); goes_on_here(s); return Ok(()) } }
        if !end(s, || due(s)).await? { return Ok(()) }
    } else {
        if !moves(s) || in_terminal(s) || !(word || chosen(s) && (s.leaving() || !s.stopping())) { return Ok(()) }
        // (nothing is started only to be told no: an ordinary chat's message waits for the owner now)
        if let Some(next) = choice_of(s) { if let Some(why) = refusal(s, &next).await { refuse(s, &next, &why); if !moves(s) { return Ok(()) } } }
    }
    s.spawn(true).await
}

/// The chat's process ended for a change of engine, if `still` holds once nothing is being written to it. False — it does not, and the process goes
/// on.
async fn end(s: &Session, still: impl Fn() -> bool) -> Result<bool> {
    // (known from before the stop: the end of the process is told by it, and the tasks go with the process)
    s.set_leaving(true);
    let tasks = s.work_left(false);
    if !s.stop_when(&still).await { s.set_leaving(false); return Ok(false) }
    s.wait_exit(EXIT_WAIT).await;
    // (its reader takes the change up when it ends after all: `process_gone`)
    if s.alive() { bail!(said!("the chat's process did not stop in {} s", EXIT_WAIT.as_secs())) }
    s.set_stopped_tasks(tasks);
    Ok(true)
}

/// The change cannot be made after all: the feed says why, and the choice goes. A bot's chat goes on with the engine it has, the message with it; the
/// message of an ordinary chat was written for another engine: it waits in the queue for the owner's word. Nothing is done when the choice is another
/// one by now.
fn refuse(s: &Session, next: &Choice, why: &str) {
    if choice_of(s).as_ref() != Some(next) { return }
    let (bot, stays) = { let m = s.meta.lock().unwrap(); (m.bot.is_some(), title(&m.agent)) };
    // (the queue held, and the word said, before the choice goes: once it is gone, whoever looks at the queue hands it to the engine the chat has)
    let held = !bot && s.queue_len() > 0 && s.set_queue_paused(true);
    // (a refusal for the mode's sake has said where the chat stays)
    let then = if bot { t!("The chat stays on {stays}: the message goes to it") } else if crate::i18n::WORDS.says(why, "the chat stays on") { t!("The message waits in the queue").into() } else { t!("The chat stays on {stays}, the message waits in the queue") };
    s.note(&format!("{why}. {then}"));
    let gone = s.engines_with(|e| { let same = e.next.as_ref() == Some(next); if same { e.next = None; } same });
    if held && !gone { s.set_queue_paused(false); }
    crate::hub::touch();
}

/// The owner has stopped the chat's process (main.rs `session_delete`) while a message waited to take the chat to another engine: it waits for the
/// owner's word now, as after a turn stopped by hand (`Meta::queue_paused`) — nothing starts the chat for it behind the owner's back, a restart of
/// the adapter neither. So does one that has gone there and has not been heard yet.
pub(crate) fn stopped_by_hand(s: &Session) { if s.queue_len() > 0 && { let m = s.meta.lock().unwrap(); m.bot.is_none() && begun(&m) } { s.set_queue_paused(true); } }

/// A chat that is to change its engine, or has changed it and has not been heard there yet: a message in its queue brings it up by itself (`unfinished`).
fn begun(m: &Meta) -> bool { m.engine.as_ref().is_some_and(|e| e.next.is_some() || e.moving.is_some() || e.owed.as_ref().is_some_and(|o| matches!(o.why.as_str(), "engine" | "back"))) }

/// The last word of a process's reader (session.rs `watch`), when nothing of the process is at work any more: a chat whose move waited for the end of
/// a turn that ended with its process, or for a process that took its time to go, moves now. Not one the owner has stopped, nor while a start is
/// under way.
pub(crate) fn process_gone(s: &Arc<Session>) { if chosen(s) && (s.leaving() || !s.stopping()) && s.start_lock().try_lock().is_ok() { go(s, false); } }

/// Whether a chat was to change its engine when the adapter went, or had just changed it, with a message waiting for that: nobody else starts it for
/// the message (session.rs `resume_live`, which goes by what ran). As there, not one quiet for more than a day.
pub(crate) fn unfinished(s: &Session) -> bool {
    let begun = begun(&s.meta.lock().unwrap());
    begun && s.queue_len() > 0 && moves(s) && !in_terminal(s) && now_ms().saturating_sub(s.active_ms()) < 24 * 3600 * 1000
}

// ---- the change ----

/// The first step of every start (session.rs `spawn`, one start at a time, no process running): the chat goes to the engine chosen for it when a
/// message waits for that; then the feed has its line. Whether the engine is to bring its conversation back — `resume` as asked when nothing changes.
pub(crate) async fn before_start(s: &Arc<Session>, resume: bool) -> Result<bool> {
    if s.meta.lock().unwrap().engine.is_none() { return Ok(resume) }
    // not beside a process a failed start has left, nor before the last line of the former one is read
    if !s.hands_free().await { bail!(said!("the chat's former process is still ending")) }
    let tasks = s.stopped_tasks();
    // the adapter went right after a change: what was to follow it follows now
    if let Some(d) = unsaid(s) { settle(s, d.pointer("/from/agent").and_then(|a| a.as_str()).unwrap_or(""), d["back"] == true, cost_from(&json!({ "data": d }))); line(s); }
    while let Some(next) = choice_of(s) {
        if !moves(s) || in_terminal(s) || crate::voicecall::holds(s) { break }
        let made = match refusal(s, &next).await {
            Some(why) => Err(Unmade::No(why)),
            None => {
                // a turn made in the terminal is the chat's: read with the record as it still is, it goes into the feed and into the retelling. And a
                // new sign-in that waited for this start was the owner's word for the engine that leaves: it is there when the chat comes back
                // (botaccount.rs)
                s.sync_transcript();
                crate::botaccount::before_start(s);
                change(s, &next, bypass_allowed(), tasks)
            }
        };
        match made {
            Ok(back) => { line(s); s.set_leaving(false); return Ok(back) }
            Err(Unmade::No(why)) => refuse(s, &next, &why),
            Err(Unmade::Other) => {}
        }
    }
    s.set_leaving(false);
    // (an engine the chat has gone to that has not been up yet has no conversation of its own to bring back)
    let new = s.meta.lock().unwrap().engine.as_ref().and_then(|e| e.moving.as_ref()).is_some_and(|m| m.data["back"] != true);
    Ok(resume && !new)
}

/// Why a change was not made: the choice on the record is another one by now; or it cannot be made, in the owner's words.
enum Unmade { Other, No(String) }

/// The change of the record, whole, in one write: the new side, the engine left (or the one kept from before, or taken back), what is owed, and that
/// it has just been made. Whether it is a return: the engine goes on with its own conversation. `tasks` — how many went with the process stopped for
/// it.
fn change(s: &Arc<Session>, next: &Choice, bypass: bool, tasks: usize) -> Result<bool, Unmade> {
    let (spoken, seq, total) = (s.spoken(), s.last_seq(), s.last_total());
    // (what was written while it was away: the engine the chat comes back to never saw it. The journal's lock is never taken under the record's:
    // `emit` takes them the other way round)
    let since = left_of(&s.meta.lock().unwrap()).map(|l| l.seq);
    let unheard = since.is_some_and(|q| s.journal_locked(|j| j.any(|e| e.kind == Kind::User && !e.is_sub() && e.seq_or_0() > q)));
    if crate::engines::is_agy(&agent_of(s)) { s.agy_mark_home_before_move(); }
    let model = s.model_now();
    let (from, back, cost, name) = {
        let mut m = s.meta.lock().unwrap();
        if m.engine.as_ref().and_then(|e| e.next.as_ref()) != Some(next) { return Err(Unmade::Other) }
        // (never from an engine to itself: its own conversation would be left for a retelling of it)
        if m.agent == next.agent { if let Some(e) = m.engine.as_mut() { e.next = None; } return Err(Unmade::Other) }
        let (back, mode) = planned(&m, next, bypass).map_err(Unmade::No)?;
        let mut e = m.engine.take().map(|b| *b).unwrap_or_default();
        (e.next, e.tried) = (None, None);
        let (from, mode_said) = (m.agent.clone(), modes(&m, &next.agent, mode.as_deref()));
        // (what this engine has not heard yet itself, a return that came to nothing behind it: from there on it is told when the chat comes back)
        let owed = e.owed.take();
        let here = Side { cost_total: total, seq: owed.as_ref().and_then(|o| o.since).unwrap_or(seq), owed: owed.filter(|o| o.since.is_none()), given: mode.clone(), ..Side::of(&m) };
        // the engine the chat may go back to is the last that has accepted anything: one tried in between leaves only its conversation behind
        let returned = e.left.take_if(|l| l.agent == next.agent);
        if spoken {
            if returned.is_some() || e.left.is_some() { if let Some(id) = &here.provider_session_id { e.former(&from, id); } }
            if let Some(l) = &mut e.left { l.touched |= here.permission_mode != l.given; l.given = mode.clone(); } else if returned.is_none() { e.left = Some(here); }
        }
        let cost = returned.as_ref().filter(|_| back).map(|l| l.cost_total).unwrap_or(0.0);
        e.owed = match &returned {
            _ if !spoken => None,
            Some(l) if back => l.owed.clone().or_else(|| unheard.then(|| Owed { why: "back".into(), from: Some(from.clone()), since: Some(l.seq) })),
            Some(_) => Some(Owed { why: "lost".into(), ..Owed::default() }),
            None => Some(Owed { why: "engine".into(), from: e.left.as_ref().map(|l| l.agent.clone()), since: None }),
        };
        if let Some((l, id)) = returned.as_ref().filter(|_| !back).and_then(|l| Some((l, l.provider_session_id.as_ref()?))) { e.former(&l.agent, id); }
        let side = Side::new(returned, back, next, mode);
        let (old, new) = (title(&from), title(&next.agent));
        let message = if back { t!("The chat went back from {old} to {new}: it goes on from where it stopped") } else { t!("The chat moved from {old} to {new}: it will get a recap") };
        e.moving = spoken.then(|| Moving {
            after: seq,
            data: json!({ "message": message, "from": { "agent": from, "model": model }, "to": { "agent": next.agent, "model": side.model }, "mode": mode_said, "back": back, "scope": next.scope, "cost_from": cost, "stopped_tasks": tasks }),
            failed: false,
        });
        side.lay(&mut m);
        // (a name nobody has given: that of the engine the chat was opened on)
        let name = (!spoken && m.bot.is_none() && named_by_its_engine(&m.title, &from)).then(|| new.to_string());
        if let Some(t) = &name { m.title = t.clone(); }
        m.engine = (!e.is_empty()).then(|| Box::new(e));
        (from, back, cost, name)
    };
    s.save_meta();
    tracing::info!("session {}: the chat's engine {from} → {}{}", short(s), next.agent, if back { " (return)" } else { "" });
    settle(s, &from, back, cost);
    if let Some(t) = name { s.emit(json!({ "kind": "title", "title": t })); }
    crate::hub::touch();
    Ok(back)
}

/// Whether the title of a chat is only the name of the engine it was opened on (session.rs `prompt_now` gives such a chat a name by its first
/// message).
fn named_by_its_engine(name: &str, engine: &str) -> bool { name == title(engine) || (engine == "claude" && name == "Claude") }

/// What follows the write of the record: nothing the adapter keeps of the former engine — in memory, in the files beside the record — speaks for the
/// one the chat is on now; a bot's part is done by its own hook. Done once more, it changes nothing.
fn settle(s: &Arc<Session>, from: &str, back: bool, cost: f64) {
    s.forget_engine(cost);
    crate::voicecall::forget(s);
    let left = left_of(&s.meta.lock().unwrap()).map(|l| l.agent.clone());
    // (what an agent on ACP said of its models and modes comes back with it: a stopped chat shows them)
    let aside = match left { _ if back => bots::Aside::Back, Some(l) if l == from => bots::Aside::Set, Some(_) => bots::Aside::Stands, None => bots::Aside::Drop };
    aside.of(s.dir(), "acp.json");
    bots::engine_moved(s, from, back);
}

/// `data` of the divider of the change just made when the feed has none of it yet; None — it has, or nothing has been changed.
fn unsaid(s: &Session) -> Option<Value> {
    let made = s.meta.lock().unwrap().engine.as_ref()?.moving.clone()?;
    let said = s.journal_locked(|j| j.summary().divider).is_some_and(|q| q > made.after);
    (!said).then_some(made.data)
}

/// The feed's line of the change, once.
fn line(s: &Session) { if let Some(data) = unsaid(s) { s.emit(json!({ "kind": "system", "subtype": SWITCHED, "data": data })); } }

impl Side {
    /// The present engine's side of record `m`.
    fn of(m: &Meta) -> Side {
        Side {
            agent: m.agent.clone(), provider_session_id: m.provider_session_id.clone(), transcript: m.transcript.clone(), synced_lines: m.synced_lines,
            imported: m.imported, import_v: m.import_v, model: m.model.clone(), context_window: m.context_window, effort: m.effort.clone(),
            service_tier: m.service_tier.clone(), fast_off: m.fast_off.clone(), max_thinking_tokens: m.max_thinking_tokens, cache_ttl: m.cache_ttl.clone(),
            permission_mode: m.permission_mode.clone(), account: m.account.clone(), env: m.env.clone(), unset: m.unset.clone(), resume_at: m.resume_at.clone(),
            ..Side::default()
        }
    }

    /// The side the choice gives the chat: `returned` — the one it had on that engine, going on with its conversation there (`back`) or not — with
    /// what the choice names over it, or a new one. Claude Code gets the id of a new conversation from us, and always another one: it takes none
    /// twice ("already in use"); the others name theirs themselves.
    fn new(returned: Option<Side>, back: bool, next: &Choice, mode: Option<String>) -> Side {
        let mut side = returned.unwrap_or_else(|| Side { agent: next.agent.clone(), ..Side::default() });
        if !back {
            (side.provider_session_id, side.synced_lines) = ((next.agent == "claude").then(|| uuid::Uuid::new_v4().to_string()), Some(0));
            (side.transcript, side.imported, side.import_v, side.resume_at) = (None, false, None, None);
        }
        (side.model, side.context_window, side.effort, side.permission_mode) = (next.model.clone(), next.context_window, next.effort.clone(), mode);
        // (speeds are of these two alone: session.rs `set_tier`)
        side.service_tier = match (next.agent.as_str(), next.tier.as_deref()) { ("claude", Some("fast" | "priority")) => Some("fast".into()), ("codex", t) => t.map(str::to_string), _ => None };
        (side.account, side.env, side.unset) = (next.account.clone(), next.env.clone(), next.unset.clone());
        side
    }

    /// Record `m` gets this side in place of the one it has: everything that is the engine's, also what the new one has nothing of. What is the
    /// chat's stays: its id, directory, names, origin, bot, the queue's pause, the tools it is allowed and denied, what it had cost before it came to
    /// us.
    fn lay(self, m: &mut Meta) {
        (m.agent, m.provider_session_id, m.transcript, m.synced_lines, m.imported, m.import_v) = (self.agent, self.provider_session_id, self.transcript, self.synced_lines, self.imported, self.import_v);
        (m.model, m.context_window, m.effort, m.service_tier, m.fast_off, m.max_thinking_tokens, m.cache_ttl) = (self.model, self.context_window, self.effort, self.service_tier, self.fast_off, self.max_thinking_tokens, self.cache_ttl);
        (m.permission_mode, m.account, m.env, m.unset, m.resume_at) = (self.permission_mode, self.account, self.env, self.unset, self.resume_at);
        (m.limit_hit, m.own_run) = (None, Some(false));
    }
}

// ---- the start of the new engine ----

/// The engine the chat has gone to is up (its first rest, session.rs `swap_status`): the change is over.
pub(crate) fn up(s: &Session) { if s.meta.lock().unwrap().engine.as_ref().is_some_and(|e| e.moving.is_some()) { s.engines_with(|e| e.moving = None); } }

/// Whether the feed has said that the engine the chat has gone to does not start (`start_failed`): the clock tries a bot's chat again and again, the owner
/// may too, and a try that comes to the same end is no news.
pub(crate) fn known_not_to_start(s: &Session) -> bool { s.meta.lock().unwrap().engine.as_ref().is_some_and(|e| e.moving.as_ref().is_some_and(|m| m.failed)) }

/// The engine the chat has gone to does not start — a broken install, no sign-in —: the message stays in the queue, the chat does not go back by
/// itself, and the feed says so with the way back. Once, however many times the clock tries.
pub(crate) fn start_failed(s: &Session, why: &str) {
    if !s.meta.lock().unwrap().engine.as_ref().is_some_and(|e| e.moving.as_ref().is_some_and(|m| !m.failed)) { return }
    let left = s.engines_with(|e| { if let Some(m) = &mut e.moving { m.failed = true; } e.left.as_ref().map(|l| (title(&l.agent), goes_on(l))) });
    let why = bots::one_line(&crate::botmem::mask(why), 300);
    let waits = if s.queue_len() + s.in_flight() > 0 { t!(" The message waits in the queue.") } else { "" };
    let back = left.map(|(l, goes_on)| t!(" Choose {l} — the chat goes back to it{}", if goes_on { t!(" without a recap") } else { "" })).unwrap_or_default();
    s.note(&t!("{} did not start: {}.{waits}{back}", title(&agent_of(s)), why.trim_end_matches(['.', ' '])));
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::journal::testkit::{dir, naive, numbered, write};
    use crate::session::{CreateOpts, Manager};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// The engines a test takes away from a chat: `(session, engine)`.
    pub(crate) static GONE: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
    fn not_here(s: &Session, engine: &str) { GONE.lock().unwrap_or_else(|e| e.into_inner()).push((s.id(), engine.to_string())); }

    // ---- a chat whose engines are the test ----

    fn user(t: &str) -> Value { json!({ "kind": "user", "content": [{ "type": "text", "text": t }] }) }
    fn says(t: &str) -> Value { json!({ "kind": "assistant", "content": [{ "type": "text", "text": t }] }) }
    fn over(total: f64) -> Value { json!({ "kind": "result", "subtype": "success", "is_error": false, "num_turns": 1, "text": "", "total_cost_usd": total }) }
    /// A talk of two turns that cost 3.2 $.
    fn talk() -> Vec<Value> { vec![user("Make the export"), says("Ready: export.csv"), over(1.0), user("Check the links"), says("The links are intact"), over(3.2)] }

    /// What a process of the chat runs: it keeps all it is given in a file of its engine's (`Chat::given`) and takes every request; what an engine
    /// says is said by the test (`Chat::answers`, `Chat::fails`). `more` — what the shell does before that.
    fn stand_in(root: &Path, more: &str) -> String {
        // (it says it is there once `more` is done: a signal then finds the trap set)
        let keeps = format!(r#"{more} echo "$STAND_IN $$" >> "{0}/procs"; tee -a "{0}/given.$STAND_IN""#, root.display());
        let to_a_control = r#"s/.*"request_id":"\([^"]*\)","type":"control_request".*/{"type":"control_response","response":{"subtype":"success","request_id":"\1","response":{}}}/p"#;
        let to_a_turn = r#"s/^{"id":\([0-9]*\),.*"method":"turn\/start".*/{"id":\1,"result":{"turn":{"id":"tu-1"}}}/p"#;
        // (a command after the pipe: a shell that has become the last of it has no trap any more)
        format!("{keeps} | sed -u -n -e '{to_a_control}' -e '{to_a_turn}'; :")
    }
    async fn until(what: &str, mut ok: impl FnMut() -> bool) { for _ in 0..6000 { if ok() { return } tokio::time::sleep(Duration::from_millis(5)).await; } panic!("not in 30 s: {what}"); }
    /// (what is not to happen has had its time to)
    async fn a_while() { tokio::time::sleep(Duration::from_millis(200)).await; }

    /// A chat on the disk in an adapter of its own, every process of it a stand-in.
    struct Chat { root: PathBuf, m: Arc<Manager>, s: Arc<Session> }
    impl Drop for Chat { fn drop(&mut self) { for s in self.m.all() { if s.alive() { s.kill_now(); } } let _ = std::fs::remove_dir_all(&self.root); } }
    impl Chat {
        /// A chat of `agent` with these fields of its record over a journal of these events, as the adapter finds it on the disk.
        fn new(agent: &str, fields: Value, events: Vec<Value>) -> Self {
            let (root, id) = (std::fs::canonicalize(dir()).unwrap(), uuid::Uuid::new_v4().to_string());
            let mut m = json!({ "id": id, "agent": agent, "cwd": root, "title": "Export", "created_at": 1_790_000_000, "provider_session_id": "5f0c0f7e-0000-4000-8000-0000000000a1", "synced_lines": 0 });
            for (k, v) in fields.as_object().unwrap() { m[k.as_str()] = v.clone(); }
            let d = root.join("sessions").join(&id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("meta.json"), m.to_string()).unwrap();
            write(&d, &numbered(events, false));
            let c = Self::open(root, &id);
            c.s.save_meta();
            c
        }
        /// A conversation of a bot, its chat or a worker, with these settings of the bot over the usual ones.
        fn of_bot(agent: &str, kind: &str, settings: Value, events: Vec<Value>) -> Self {
            let c = Self::new(agent, json!({ "bot": { "id": "a1b2c3d4e5f6", "kind": kind } }), events);
            let mut over = json!({ "chat": c.s.id(), "budget_day_usd": 0 });
            for (k, v) in settings.as_object().unwrap() { over[k] = v.clone(); }
            crate::botmem::tests::settings(&c.root, over);
            c
        }
        fn open(root: PathBuf, id: &str) -> Self {
            let m = Arc::new(Manager::open(root.join("sessions")).unwrap());
            m.set_user_home(&root);
            let s = m.get(id).unwrap();
            s.set_stand_in(Some((&stand_in(&root, ""), 0)));
            Self { root, m, s }
        }
        /// The adapter killed at this very moment and started again: what is on the disk now, opened anew. What still runs here is of no matter to
        /// it.
        fn killed(&self) -> Self {
            let root = std::fs::canonicalize(dir()).unwrap();
            assert!(std::process::Command::new("cp").arg("-a").arg(self.root.join("sessions")).arg(&root).status().unwrap().success());
            Self::open(root, &self.s.id())
        }
        /// The same chat with its process up, at rest.
        async fn up(self) -> Self { self.s.spawn(true).await.unwrap(); until("at rest", || self.s.status() == Status::Idle && self.running().len() == 1).await; self }
        async fn down(&self) { let _ = self.s.stop(); assert!(self.s.wait_exit(Duration::from_secs(10)).await); assert!(self.s.hands_free().await); }

        async fn choose(&self, ask: Value) -> Result<Value, String> { choose(&self.s, serde_json::from_value(ask).unwrap()).await }
        /// The owner's choice, as the core hands it over: with the sign-in it found, a new chat's mode.
        async fn to(&self, engine: &str) -> Value { self.choose(json!({ "agent": engine, "account": format!("{engine}-9z9z"), "env": { "ENGINE_HOME": format!("/accounts/{engine}") }, "unset": ["GATE_URL"] })).await.unwrap() }
        async fn say(&self, t: &str) -> Value { self.s.prompt(json!(t)).await.unwrap() }

        /// What the engine has been given, all its processes together: each message as the texts of its blocks, a picture — by its kind.
        fn given(&self, engine: &str) -> Vec<Vec<String>> {
            let text = std::fs::read_to_string(self.root.join(format!("given.{engine}"))).unwrap_or_default();
            text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter_map(|v| match engine {
                "claude" => (v["type"] == "user").then(|| v["message"]["content"].clone()),
                "codex" => (v["method"] == "turn/start").then(|| v["params"]["input"].clone()),
                "antigravity" => (v["event"] == "user").then(|| json!([{ "text": v["message"]["content"] }])),
                _ => (v["method"] == "session/prompt").then(|| v["params"]["prompt"].clone()),
            }).map(|b| b.as_array().unwrap().iter().map(|b| b["text"].as_str().map(str::to_string).unwrap_or_else(|| format!("<{}>", b["type"].as_str().unwrap_or("?")))).collect()).collect()
        }
        /// … the owner's words of it alone: a retelling goes before them.
        fn heard(&self, engine: &str) -> Vec<String> { self.given(engine).into_iter().map(|b| b.last().unwrap().rsplit("\n>>>\n---\n").next().unwrap().to_string()).collect() }
        /// These are the messages the engine has been given, by the owner's words; none is on its way any more.
        async fn hears(&self, engine: &str, words: &[&str]) {
            for _ in 0..6000 { if self.heard(engine).len() >= words.len() && self.settled() { break } tokio::time::sleep(Duration::from_millis(5)).await; }
            assert_eq!(self.heard(engine), words, "{engine}; the feed: {:#?}", self.feed());
        }
        /// What the feed says of the queue is what the queue holds: a message handed over is said to have left it once its file has that.
        fn settled(&self) -> bool {
            let mut waits: Vec<String> = Vec::new();
            for e in naive(self.s.dir()) { match e["kind"].as_str() { Some("queued") => waits.push(e["item"]["id"].to_string()), Some("unqueued") => waits.retain(|id| *id != e["id"].to_string()), _ => {} } }
            waits.sort();
            waits.dedup();
            self.s.in_flight() == 0 && waits.len() == self.s.queue_len()
        }
        /// Whether the last message the engine was given had the talk in front of it.
        fn retold(&self, engine: &str) -> bool { self.given(engine).last().unwrap().concat().contains(crate::retell::FENCE) }

        /// The engine the chat is on ends its turn: with these words and the running total of its money; or with an error.
        async fn answers(&self, words: &str, total: f64) { self.ends(words, None, total).await }
        async fn fails(&self, error: &str) { self.ends("", Some(error), self.s.last_total()).await }
        async fn ends(&self, words: &str, error: Option<&str>, total: f64) {
            until("a turn to end", || self.s.in_flight() == 0 && self.s.status() == Status::Working).await;
            let said = match agent_of(&self.s).as_str() {
                "claude" => [json!({ "type": "assistant", "uuid": uuid::Uuid::new_v4().to_string(), "message": { "model": "claude-opus-5-5", "content": [{ "type": "text", "text": words }] } }),
                    json!({ "type": "result", "subtype": "success", "is_error": error.is_some(), "result": error.unwrap_or(words), "num_turns": 1, "total_cost_usd": total })],
                "codex" => [json!({ "method": "item/completed", "params": { "item": { "type": "agentMessage", "id": "m1", "text": words } } }),
                    json!({ "method": "turn/completed", "params": { "turn": { "id": "tu-1", "error": error.map(|e| json!({ "message": e })) } } })],
                "antigravity" => [json!({ "event": "step_update", "step_update": { "step_index": 0, "state": "ACTIVE", "step_type": "agent_response", "text_delta": words } }),
                    json!({ "event": "result", "result": match error { None => json!({ "status": "SUCCESS" }), Some(e) => json!({ "status": "ERROR", "error": e }) } })],
                engine => {
                    let id = std::fs::read_to_string(self.root.join(format!("given.{engine}"))).unwrap().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).rfind(|v| v["method"] == "session/prompt").unwrap()["id"].clone();
                    [json!({ "method": "session/update", "params": { "update": { "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": words } } } }),
                        match error { None => json!({ "id": id, "result": { "stopReason": "end_turn" } }), Some(e) => json!({ "id": id, "error": { "message": e } }) }]
                }
            };
            for v in said.into_iter().skip(usize::from(error.is_some())) { self.s.on_message(v).await; }
        }

        /// The feed from event `after` on, a line an event: who said what, how a turn ended, the processes, the queue, what the adapter says; not the
        /// statuses.
        fn feed_from(&self, after: u64) -> Vec<String> {
            naive(self.s.dir()).iter().filter(|e| e["seq"].as_u64().unwrap() > after).filter_map(|e| {
                let e = if e["kind"] == "queued" { &{ let mut q = e["item"].clone(); q["kind"] = json!("queued"); q["again"] = e["again"].clone(); q } } else { e };
                let text = || e["content"].as_array().map(|b| b.iter().map(|b| b["text"].as_str().unwrap_or("<picture>")).collect::<Vec<_>>().join(" + ")).unwrap_or_else(|| e["content"].as_str().unwrap_or("").to_string());
                let said = || e["data"]["message"].as_str().or(e["message"].as_str()).unwrap_or("").to_string();
                Some(match (e["kind"].as_str().unwrap(), e["subtype"].as_str().unwrap_or("")) {
                    ("status" | "init" | "initialized" | "recap", _) => return None,
                    ("user", _) => format!("owner: {}", text()),
                    ("assistant", _) => format!("agent: {}", text()),
                    ("result", _) => (if e["is_error"] == true { "turn failed" } else { "turn over" }).to_string(),
                    ("spawn", _) => format!("start of {}{}", e["agent"].as_str().or(e["cmd"][0].as_str()).unwrap(), if e["resume"] == true { ", its conversation goes on" } else { "" }),
                    ("queued", _) => format!("queued{}: {}", if e["again"] == true { " again" } else { "" }, text()),
                    ("unqueued", _) => (if e["sent"] == true { "out of the queue, sent" } else { "out of the queue" }).to_string(),
                    ("system", "agent_note") => format!("note: {}", said()),
                    ("system", SWITCHED) => format!("divider: {}", said()),
                    ("system", "recap_sent") => format!("the talk is told to {}", e["data"]["agent"].as_str().unwrap()),
                    ("system", sub) => format!("{sub}: {}", said()),
                    ("error", _) => format!("error: {}", said()),
                    ("title", _) => format!("title: {}", e["title"].as_str().unwrap()),
                    (kind, _) => kind.to_string(),
                })
            }).collect()
        }
        fn feed(&self) -> Vec<String> { self.feed_from(0) }
        fn last(&self, n: usize) -> Vec<String> { let f = self.feed(); f[f.len() - n..].to_vec() }
        /// The lines of the feed that a change of engine leaves.
        fn dividers(&self) -> Vec<Value> { naive(self.s.dir()).into_iter().filter(is_divider).map(|e| e["data"].clone()).collect() }
        fn notes(&self) -> Vec<String> { self.feed().into_iter().filter_map(|l| l.strip_prefix("note: ").map(str::to_string)).collect() }

        fn record(&self) -> Value { serde_json::from_slice(&std::fs::read(self.s.dir().join("meta.json")).unwrap()).unwrap() }
        /// The file of the queue: the words of what waits; what is handed over and has no answer yet is marked.
        fn queue(&self) -> Vec<String> {
            let v: Value = std::fs::read(self.s.dir().join("queue.json")).map(|b| serde_json::from_slice(&b).unwrap()).unwrap_or_default();
            let words = |i: &Value| format!("{}{}", if i["handed"] == true { "handed: " } else { "" }, i["content"][0]["text"].as_str().or(i["content"].as_str()).unwrap_or("?"));
            v["items"].as_array().map(|a| a.iter().map(words).collect()).unwrap_or_default()
        }
        /// The chat's files as they are, byte for byte: its record, its feed, its queue.
        fn bytes(&self) -> Vec<Option<Vec<u8>>> { ["meta.json", "events.jsonl", "queue.json"].iter().map(|f| std::fs::read(self.s.dir().join(f)).ok()).collect() }
        fn next(&self) -> Value { serde_json::to_value(self.s.info()).unwrap()["engine_next"].clone() }
        fn waits(&self) -> Option<String> { self.next()["waits"].as_str().map(str::to_string) }
        /// The processes of the chat that are there, by the engine each stands in for.
        fn running(&self) -> Vec<String> {
            let all = std::fs::read_to_string(self.root.join("procs")).unwrap_or_default();
            all.lines().filter_map(|l| l.split_once(' ')).filter(|(_, pid)| std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|t| !t.contains(") Z "))).map(|(e, _)| e.to_string()).collect()
        }
        /// How many processes the chat has had.
        fn starts(&self) -> usize { self.s.starts() }
    }

    // ---- the record and the divider ----

    #[test]
    fn a_record_without_a_change_keeps_its_shape() {
        assert!(Engines::default().is_empty());
        assert_eq!(serde_json::to_value(Engines::default()).unwrap(), json!({}));
        let e = Engines { next: Some(Choice { agent: "codex".into(), at: 5, ..Default::default() }), ..Default::default() };
        assert_eq!(serde_json::to_value(&e).unwrap(), json!({ "next": { "agent": "codex", "at": 5 } }));
        assert_eq!(serde_json::from_value::<Engines>(json!({ "next": { "agent": "codex", "at": 5 } })).unwrap(), e);
    }

    #[test]
    fn a_divider_is_told_from_any_other_line() {
        let d = json!({ "kind": "system", "subtype": SWITCHED, "data": { "from": { "agent": "claude" }, "to": { "agent": "codex" }, "cost_from": 3.2 } });
        assert_eq!((left_at(&d), cost_from(&d)), (Some("claude"), 3.2));
        assert_eq!(left_at(&json!({ "kind": "system", "subtype": "agent_note", "data": {} })), None);
        assert_eq!(cost_from(&json!({ "data": { "cost_from": -1 } })), 0.0);
    }

    // ---- the mode ----

    /// The mode on another engine, every pair: the widest that is not wider than the chat's; a chat that asks goes to no engine that cannot ask
    /// (`-`), one that only reads goes to one that asks where there is no such mode. With the bypass forbidden here (the second word where it is
    /// another) — none without questions, and pi not at all.
    #[test]
    fn the_mode_on_another_engine_is_the_widest_that_is_not_wider() {
        const ENGINES: [&str; 6] = ["claude", "codex", "antigravity", "omp", "dsh", "pi"];
        // from, its mode:                 Claude Code                    Codex             Antigravity       Oh My Pi  DeepSeek Harness            pi
        const TABLE: &str = "
            claude plan                    .                              untrusted         plan              plan      default                     -
            claude default                 .                              untrusted         -                 default   default                     -
            claude acceptEdits             .                              untrusted         acceptEdits       default   default                     -
            claude auto                    .                              on-request        acceptEdits       default   default                     -
            claude bypassPermissions       .                              never/on-request  auto/acceptEdits  default   bypassPermissions/default   none/-
            claude dontAsk                 .                              untrusted         plan              plan      dontAsk                     -
            codex untrusted                default                        .                 -                 default   default                     -
            codex on-request               acceptEdits                    .                 acceptEdits       default   default                     -
            codex default                  acceptEdits                    .                 acceptEdits       default   default                     -
            codex acceptEdits              acceptEdits                    .                 acceptEdits       default   default                     -
            codex auto                     acceptEdits                    .                 acceptEdits       default   default                     -
            codex dontAsk                  acceptEdits                    .                 acceptEdits       default   default                     -
            codex never                    bypassPermissions/acceptEdits  .                 auto/acceptEdits  default   bypassPermissions/default   none/-
            codex bypassPermissions        bypassPermissions/acceptEdits  .                 auto/acceptEdits  default   bypassPermissions/default   none/-
            codex plan                     plan                           .                 plan              plan      default                     -
            antigravity plan               plan                           untrusted         .                 plan      default                     -
            antigravity default            acceptEdits                    untrusted         .                 default   default                     -
            antigravity acceptEdits        acceptEdits                    untrusted         .                 default   default                     -
            antigravity auto               bypassPermissions/acceptEdits  never/on-request  .                 default   bypassPermissions/default   none/-
            antigravity bypassPermissions  bypassPermissions/acceptEdits  never/on-request  .                 default   bypassPermissions/default   none/-
            antigravity dontAsk            bypassPermissions/acceptEdits  never/on-request  .                 default   bypassPermissions/default   none/-
            omp plan                       plan                           untrusted         plan              .         default                     -
            omp default                    default                        untrusted         -                 .         default                     -
            dsh default                    default                        untrusted         -                 default   .                           -
            dsh bypassPermissions          bypassPermissions/acceptEdits  never/on-request  auto/acceptEdits  default   .                           none/-
            dsh dontAsk                    plan                           untrusted         plan              plan      .                           -
            pi -                           default                        untrusted         acceptEdits       default   default                     .";
        for row in TABLE.lines().filter(|l| !l.trim().is_empty()) {
            let w: Vec<&str> = row.split_whitespace().collect();
            assert_eq!(w.len(), 2 + ENGINES.len(), "{row}");
            let (from, mode) = (w[0], Some(w[1]).filter(|m| *m != "-"));
            for (to, want) in ENGINES.iter().zip(&w[2..]).filter(|(to, _)| **to != from) {
                for (bypass, want) in [(true, want.split('/').next().unwrap()), (false, want.split('/').next_back().unwrap())] {
                    let got = mode_for(from, mode, to, None, bypass);
                    assert_eq!(match &got { Err(_) => "-", Ok(m) => m.unwrap_or("none") }, want, "{from} {mode:?} → {to}, bypass {bypass}: {got:?}");
                    // … and the one asked for is taken when it is no wider, else it changes nothing — but for pi, which has no word of the owner to
                    // go by
                    for (asked, width) in modes_of(to) {
                        let (named, now) = (mode_for(from, mode, to, Some(asked), bypass), cap(from, mode, true, bypass));
                        if *width <= now { assert_eq!(named, Ok(Some(*asked)), "{from} {mode:?} → {to} asked {asked}"); } else if from != "pi" { assert_eq!(named, got, "{from} {mode:?} → {to} asked {asked}"); }
                    }
                }
            }
        }
        // no mode on the record is the engine's own default; a word nobody knows asks for nothing
        for (from, to) in [("claude", "codex"), ("codex", "claude"), ("dsh", "claude")] { assert_eq!(mode_for(from, None, to, Some("root"), true), mode_for(from, Some("default"), to, None, true)); }
    }

    /// The words of a refusal: the engine that cannot ask, the one the chat stays on, its mode as the composer of the app calls it, what to do.
    #[test]
    fn a_mode_no_engine_can_keep_is_refused_in_the_owners_words() {
        assert_eq!(mode_for("claude", None, "pi", None, true).unwrap_err(), "pi cannot ask for permission — the chat stays on Claude Code while it is in the mode “Manual”. Change the chat's mode and choose pi once more");
        assert_eq!(mode_for("codex", Some("untrusted"), "antigravity", None, true).unwrap_err(), "Antigravity cannot ask for permission — the chat stays on Codex while it is in the mode “untrusted”. Change the chat's mode and choose Antigravity once more");
        assert_eq!(mode_for("claude", Some("bypassPermissions"), "pi", None, false).unwrap_err(), "pi does not ask before it acts, and the workspace's policy forbids work without questions — the chat stays on Claude Code");
        for (engine, mode, word) in [("claude", "acceptEdits", "Accept edits"), ("claude", "plan", "Plan"), ("claude", "auto", "Auto"), ("claude", "bypassPermissions", "Bypass"),
            ("codex", "default", "on request"), ("codex", "bypassPermissions", "never ask"), ("antigravity", "acceptEdits", "Accept file edits"), ("dsh", "bypassPermissions", "without asking"),
            ("omp", "default", "ask")] {
            assert_eq!(mode_name(engine, Some(mode)), word, "{engine} {mode}");
        }
    }

    /// The way back: the mode the chat had there — it has not asked for less since. Once another mode than the move gave has stood on the record, the
    /// owner's newer word bounds it: as wide as that, no wider; the mode it had when that is not wider.
    #[test]
    fn a_return_has_its_mode_back_unless_the_owner_has_narrowed_it_since() {
        let side = |mode: &str, touched: bool| Side { agent: "claude".into(), permission_mode: Some(mode.into()), given: Some("untrusted".into()), touched, ..Side::default() };
        let back = |l: &Side, now: &str, bypass: bool| mode_back(l, "codex", Some(now), bypass).unwrap().unwrap();
        // Claude Code edits by itself, Codex asks before every edit: a narrower mode than the chat had, and nobody chose it
        assert_eq!(back(&side("acceptEdits", false), "untrusted", true), "acceptEdits");
        assert_eq!(back(&side("bypassPermissions", false), "untrusted", false), "default", "the workspace forbids work without questions by now");
        // the owner has set one since: wider — the chat's own; narrower than the chat's own — no wider than that
        assert_eq!((back(&side("acceptEdits", false), "on-request", true), back(&side("bypassPermissions", false), "on-request", true)), ("acceptEdits".to_string(), "acceptEdits".to_string()));
        assert_eq!((back(&side("plan", false), "never", true), back(&side("acceptEdits", false), "plan", true)), ("plan".to_string(), "plan".to_string()));
        // … set, and set again to what the move gave: it is the owner's all the same
        assert_eq!((back(&side("acceptEdits", true), "untrusted", true), back(&side("default", true), "untrusted", true)), ("default".to_string(), "default".to_string()));
        // pi asks nothing in any mode
        assert_eq!(mode_back(&Side { agent: "pi".into(), given: Some("never".into()), ..Side::default() }, "codex", Some("never"), true), Ok(None));
        assert!(mode_back(&Side { agent: "pi".into(), given: Some("never".into()), ..Side::default() }, "codex", Some("untrusted"), true).is_err(), "the owner has asked to be asked");
    }

    // ---- the choice and the move ----

    /// The whole of an ordinary change. The choice changes nothing but the record's one field, and its answer says what will be; the next message
    /// goes into the queue, the process ends, the feed has its line, the new engine starts and is given the talk and the message. The record has the
    /// new engine's side and nothing of the former's — that is kept whole beside it —, what is the chat's own stays; a turn that is accepted closes
    /// the way back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_next_message_takes_the_chat_to_the_engine_chosen() {
        let own = json!({ "title": "Export", "label": "green", "allowed_tools": ["Bash(npm test:*)"], "usage_base": { "input": 9, "output": 8, "cache_read": 7, "cache_create": 6, "cost_usd": 1.5, "turns": 4 } });
        let claude = json!({ "model": "claude-opus-5-5", "effort": "high", "permission_mode": "acceptEdits", "account": "claude-1a2b", "env": { "CLAUDE_CONFIG_DIR": "/accounts/claude" }, "unset": ["ANTHROPIC_BASE_URL"],
            "service_tier": "fast", "fast_off": "x", "max_thinking_tokens": 4096, "cache_ttl": "1h", "transcript": "/no/such.jsonl", "import_v": 3 });
        let mut fields = own.clone();
        for (k, v) in claude.as_object().unwrap() { fields[k] = v.clone(); }
        let c = Chat::new("claude", fields, talk()).up().await;
        let (was, start) = (c.record(), c.s.last_seq());
        let codex = json!({ "agent": "codex", "model": "gpt-6-sol", "context_window": 272_000, "effort": "xhigh", "account": "codex-9z9z", "env": { "CODEX_HOME": "/accounts/codex" }, "unset": ["OPENAI_API_KEY"] });
        let mut ask = codex.clone();
        ask["permission_mode"] = json!("default");
        let (said, mode) = (c.choose(ask).await.unwrap(), json!({ "from": "acceptEdits", "to": "untrusted" }));
        let next = json!({ "agent": "codex", "model": "gpt-6-sol", "effort": "xhigh", "tier": null, "account": "codex-9z9z", "mode": mode, "back": false, "at": said["engine_next"]["at"], "waits": null, "tasks": 0, "scope": null });
        assert_eq!(said, json!({ "switched": "message", "mode": mode, "engine_next": next }));
        assert!(now_ms() - said["engine_next"]["at"].as_u64().unwrap() < 10_000);
        a_while().await;
        // nothing of the chat has changed, and nobody is told its environment
        let mut now = c.record();
        assert_eq!(now["engine"]["next"]["env"], json!({ "CODEX_HOME": "/accounts/codex" }));
        now.as_object_mut().unwrap().remove("engine");
        assert_eq!((now, c.s.last_seq(), c.s.alive(), c.next()), (was.clone(), start, true, next));
        let shown = serde_json::to_value(c.m.list().remove(0)).unwrap();
        assert!(shown["engine_next"]["agent"] == "codex" && shown["engine_left"].is_null() && !shown.to_string().contains("/accounts/"), "{shown}");
        assert_eq!(c.s.caps()["engine_switch"], 1);

        let taken = c.say("Now the mail").await;
        assert_eq!((taken["waits_for"].as_str(), taken["queued"]["content"][0]["text"].as_str()), (Some("engine"), Some("Now the mail")));
        c.hears("codex", &["Now the mail"]).await;
        let divider = "The chat moved from Claude Code to Codex: it will get a recap";
        assert_eq!(c.feed_from(start), ["queued: Now the mail", "exit", &format!("divider: {divider}"), "start of codex", "the talk is told to codex", "owner: Now the mail", "out of the queue, sent"]);
        let (from, to) = (json!({ "agent": "claude", "model": "claude-opus-5-5" }), json!({ "agent": "codex", "model": "gpt-6-sol" }));
        assert_eq!(c.dividers(), [json!({ "message": divider, "from": from, "to": to, "mode": mode, "back": false, "scope": null, "cost_from": 0.0, "stopped_tasks": 0 })]);
        assert!(c.retold("codex") && c.given("codex")[0][0].contains("Owner: Make the export\nAgent: Ready: export.csv\n") && c.given("codex")[0].len() == 2 && c.given("claude").is_empty());
        assert_eq!(c.queue(), ["handed: Now the mail"], "the queue's file has it until the engine has answered");

        let r = c.record();
        for k in ["id", "cwd", "created_at"].into_iter().chain(own.as_object().unwrap().keys().map(String::as_str)) { assert_eq!(r[k], was[k], "{k} is the chat's"); }
        for (k, v) in codex.as_object().unwrap() { assert_eq!(r[k], *v, "{k} is Codex's"); }
        assert_eq!((r["permission_mode"].as_str(), r["synced_lines"].as_u64(), r["imported"].as_bool()), (Some("untrusted"), Some(0), Some(false)));
        for k in ["service_tier", "fast_off", "max_thinking_tokens", "cache_ttl", "transcript", "import_v", "resume_at", "limit_hit"] { assert!(r[k].is_null(), "nothing of Claude Code is left: {k} {}", r[k]); }
        assert_ne!(r["provider_session_id"], was["provider_session_id"]);
        let left = &r["engine"]["left"];
        for (k, v) in claude.as_object().unwrap() { assert_eq!(left[k], *v, "{k} is kept for a return"); }
        assert_eq!((&left["provider_session_id"], left["cost_total"].as_f64(), left["seq"].as_u64()), (&was["provider_session_id"], Some(3.2), Some(naive(c.s.dir()).iter().find(|e| is_divider(e)).unwrap()["seq"].as_u64().unwrap() - 1)));
        assert_eq!((&r["engine"]["owed"], r["engine"].get("next"), r["engine"].get("moving"), r["engine"].get("past")), (&json!({ "why": "engine", "from": "claude" }), None, None, None));
        let info = serde_json::to_value(c.s.info()).unwrap();
        assert_eq!((info["agent"].as_str(), &info["engine_next"], &info["engine_left"]), (Some("codex"), &Value::Null, &json!({ "agent": "claude", "model": "claude-opus-5-5", "account": "claude-1a2b" })));

        c.answers("The mail is ready", 0.0).await;
        assert_eq!((&c.record()["engine"], c.queue().is_empty()), (&json!({ "past": [{ "agent": "claude", "id": was["provider_session_id"] }] }), true));
        assert!(serde_json::to_value(c.s.info()).unwrap()["engine_left"].is_null());
        // … and the next message is an ordinary one
        c.say("And the attachments?").await;
        c.hears("codex", &["Now the mail", "And the attachments?"]).await;
        assert!(!c.retold("codex") && c.starts() == 2 && c.dividers().len() == 1);
    }

    /// What a chat does decides when it goes, and the answer of the choice names it: the end of a turn; the owner's answer and then the end of its
    /// turn; the terminal. The message lies in the file of the queue meanwhile, and the engine that goes is given nothing of it. The clock's looks
    /// write nothing, neither in the feed nor in the record.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_choice_waits_for_what_holds_the_chat_and_a_look_writes_nothing() {
        let none: bots::TuiCheck = Arc::new(|_: &str| false);
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.say("one").await;
        c.hears("claude", &["one"]).await;
        assert_eq!(c.to("codex").await["engine_next"]["waits"], "turn");
        c.say("two").await;
        let quiet = async |waits: &str| {
            let was = c.bytes();
            for _ in 0..3 { bots::tick(&c.m, &none, now_ms()).await; go(&c.s, true); c.s.drain_queue(); a_while().await; }
            assert_eq!((c.bytes() == was, c.waits().as_deref(), c.starts(), c.heard("claude").len(), c.queue()), (true, Some(waits), 1, 1, vec!["two".to_string()]), "{waits}");
        };
        quiet("turn").await;
        c.s.on_message(json!({ "type": "control_request", "request_id": "q1", "request": { "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "ls" } } })).await;
        quiet("request").await;
        c.s.answer("q1", "allow", None, None, None, false, None, None).await.unwrap();
        quiet("turn").await;
        c.answers("ready", 3.3).await;
        c.hears("codex", &["two"]).await;
        assert!(c.given("codex")[0][0].contains("Owner: one\nAgent: ready\n"), "the turn it waited for is in the retelling");
        assert_eq!((c.starts(), c.dividers().len(), c.queue()), (2, 1, vec!["handed: two".to_string()]));

        // the terminal: the turn made there is the chat's, and is told
        let c = Chat::new("claude", json!({}), talk());
        bots::IN_TERMINAL.lock().unwrap().push(c.s.id());
        assert_eq!(c.to("codex").await["engine_next"]["waits"], "terminal");
        assert_eq!(c.say("after the terminal").await["waits_for"], "engine");
        let was = c.bytes();
        for _ in 0..3 { bots::tick(&c.m, &none, now_ms()).await; go(&c.s, true); a_while().await; }
        assert_eq!((c.bytes() == was, c.starts(), c.waits().as_deref()), (true, 0, Some("terminal")));
        let of_the_cli = |kind: &str, t: &str| json!({ "type": kind, "uuid": uuid::Uuid::new_v4().to_string(), "timestamp": "2026-12-26T10:00:00.000Z", "message": { "role": kind, "content": [{ "type": "text", "text": t }] } }).to_string();
        let kept = c.root.join(".claude/projects/-x");
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("5f0c0f7e-0000-4000-8000-0000000000a1.jsonl"), [of_the_cli("user", "from the terminal"), of_the_cli("assistant", "done there")].join("\n") + "\n").unwrap();
        bots::IN_TERMINAL.lock().unwrap().retain(|id| *id != c.s.id());
        bots::terminal_released(&c.m, &c.s.id(), &|_: &str| false);
        c.hears("codex", &["after the terminal"]).await;
        assert!(c.given("codex")[0][0].contains("Owner: from the terminal\nAgent: done there\n"), "{:?}", c.given("codex"));
        assert_eq!(c.last(7), ["owner: from the terminal", "agent: done there", "divider: The chat moved from Claude Code to Codex: it will get a recap", "start of codex", "the talk is told to codex", "owner: after the terminal", "out of the queue, sent"]);
    }

    /// A turn stopped while it waited for the owner's answer takes its request with it: the choice made then waits for nothing, and the next message
    /// takes the chat over. An answer to a card nobody waits for makes no work of a chat at rest.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_request_of_a_stopped_turn_holds_nothing() {
        for (from, to) in [("claude", "codex"), ("codex", "claude")] {
            let c = Chat::new(from, json!({}), talk()).up().await;
            c.s.set_codex_ids(Some("th-1"), None);
            c.say("one").await;
            c.hears(from, &["one"]).await;
            c.s.on_message(if from == "claude" { json!({ "type": "control_request", "request_id": "q1", "request": { "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "ls" } } }) }
                else { json!({ "id": 7, "method": "item/commandExecution/requestApproval", "params": { "threadId": "th-1", "turnId": "tu-1", "command": "ls", "cwd": "/w" } }) }).await;
            assert_eq!((c.s.status(), waits(&c.s)), (Status::Waiting, Some("request")));
            // the engine takes it back as it stops (Claude Code), or says that the turn is over
            if from == "claude" {
                c.s.on_message(json!({ "type": "control_cancel_request", "request_id": "q0" })).await;
                assert_eq!(c.s.status(), Status::Waiting, "another one waits");
                c.s.on_message(json!({ "type": "control_cancel_request", "request_id": "q1" })).await;
                c.fails("stopped").await;
            } else { c.s.on_message(json!({ "method": "turn/completed", "params": { "turn": { "id": "tu-1", "status": "interrupted", "error": null } } })).await; }
            assert_eq!((c.s.status(), waits(&c.s), c.s.pending.lock().unwrap().len()), (Status::Idle, None, 0), "{from}");
            assert!(c.to(to).await["engine_next"]["waits"].is_null());
            c.say("go on").await;
            c.hears(to, &["go on"]).await;
        }
        // a helper of Codex's has asked too, in a turn of its own that outlives the chat's: its request stays and holds the move; once Codex says that nobody
        // waits for it, the message that waited goes
        let c = Chat::new("codex", json!({}), talk()).up().await;
        c.s.set_codex_ids(Some("th-1"), None);
        c.say("one").await;
        c.hears("codex", &["one"]).await;
        for (id, thread, turn) in [(7, "th-1", "tu-1"), (8, "th-2", "tu-9")] { c.s.on_message(json!({ "id": id, "method": "item/commandExecution/requestApproval", "params": { "threadId": thread, "turnId": turn, "command": "ls", "cwd": "/w" } })).await; }
        c.s.on_message(json!({ "method": "turn/completed", "params": { "threadId": "th-1", "turn": { "id": "tu-1", "status": "interrupted", "error": null } } })).await;
        let asked: Vec<Value> = c.s.pending.lock().unwrap().values().map(|p| p.rpc_id.clone().unwrap()).collect();
        assert_eq!((asked, waits(&c.s)), (vec![json!(8)], Some("request")));
        c.to("claude").await;
        c.say("go on").await;
        c.s.on_message(json!({ "method": "serverRequest/resolved", "params": { "threadId": "th-1", "requestId": 7 } })).await;
        a_while().await;
        assert_eq!((agent_of(&c.s).as_str(), c.queue()), ("codex", vec!["go on".to_string()]));
        c.s.on_message(json!({ "method": "serverRequest/resolved", "params": { "threadId": "th-2", "requestId": 8 } })).await;
        c.hears("claude", &["go on"]).await;

        // a subagent in the background asks after the end of the turn; the owner answers, and the chat is at rest as it was
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.say("one").await;
        c.hears("claude", &["one"]).await;
        c.s.on_message(json!({ "type": "control_request", "request_id": "q2", "request": { "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "ls" } } })).await;
        c.s.set_status(Status::Idle);
        c.s.answer("q2", "allow", None, None, None, false, None, None).await.unwrap();
        assert_eq!(c.s.status(), Status::Idle);
    }

    /// A choice made twice — another model of the same engine, or a second device — as the turn it waited for ends: it comes when the chat has gone there
    /// already. A chat never goes from an engine to itself: its own conversation would be left for a retelling of it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_never_goes_to_the_engine_it_is_on() {
        let c = Chat::new("claude", json!({}), talk());
        c.to("codex").await;
        c.say("one").await;
        c.hears("codex", &["one"]).await;
        let its_own = c.record()["provider_session_id"].clone();
        c.s.engines_with(|e| e.next = Some(Choice { agent: "codex".into(), at: 1, ..Default::default() }));
        c.answers("ok", 3.3).await;
        c.say("two").await;
        c.hears("codex", &["one", "two"]).await;
        assert_eq!((c.dividers().len(), &c.record()["provider_session_id"], c.next(), c.retold("codex")), (1, &its_own, Value::Null, false));
        assert_eq!(c.choose(json!({ "agent": "codex", "model": "gpt-6.2-luna" })).await.unwrap(), json!({ "switched": "same" }));
    }

    /// What was said in a call by voice was said: a chat that was only talked with is no empty one — it goes with a message, as any, and the next engine
    /// is told the talk. The words of the call its former process lived by are of no matter to the next one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_that_was_only_talked_with_is_told() {
        let line = |who: &str, t: &str| json!({ "kind": "voice_talk", "who": who, "text": t, "uuid": format!("u-{who}") });
        let c = Chat::new("claude", json!({}), vec![line("owner", "what is the password of the warehouse?"), line("voice", "birch")]);
        crate::voicecall::granted(&c.s, Some(&json!([{ "type": "addRules", "destination": "session", "behavior": "allow", "rules": [{ "toolName": "Bash" }] }])));
        assert!(!crate::voicecall::nothing_kept(&c.s));
        assert_eq!(c.to("codex").await["switched"], "message");
        c.say("go on").await;
        c.hears("codex", &["go on"]).await;
        assert!(c.given("codex")[0][0].contains("Owner (aloud): what is the password of the warehouse?\nAgent (aloud): birch"), "{:?}", c.given("codex"));
        assert!(crate::voicecall::nothing_kept(&c.s));
    }

    /// A chat the owner has stopped as it had gone to its new engine and was not heard there yet: the message waits for the owner's word, as in one that
    /// was only to go — the next start of the adapter does not bring it up behind the owner's back. Nor is a chat brought up beside the terminal.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_stopped_before_it_was_heard_waits_for_a_word() {
        let c = Chat::new("codex", json!({}), talk());
        c.s.engines_with(|e| e.owed = Some(Owed { why: "engine".into(), from: Some("claude".into()), since: None }));
        c.s.queue_push(json!([{ "type": "text", "text": "go on" }]));
        assert!(unfinished(&c.s));
        bots::IN_TERMINAL.lock().unwrap().push(c.s.id());
        assert!(!unfinished(&c.s));
        bots::IN_TERMINAL.lock().unwrap().retain(|id| *id != c.s.id());
        stopped_by_hand(&c.s);
        assert_eq!((c.s.queue_paused(), unfinished(&c.s)), (true, false));
    }

    /// What is heard of a turn after its process has gone — the last answer of a start, a stop that closes the turn — brings no chat back to life: one at
    /// rest with no process would take no message, and a choice would wait for an end that has come already. A start does, and the choice goes with it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_late_word_brings_no_chat_back_to_life() {
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.down().await;
        for late in [Status::Idle, Status::Working, Status::Waiting] { c.s.set_status(late); assert_eq!((c.s.status(), c.s.alive()), (Status::Exited, false)); }
        c.to("codex").await;
        c.say("go on").await;
        c.hears("codex", &["go on"]).await;
        assert!(c.s.alive() && c.dividers().len() == 1);
    }

    /// "Don’t wait" pressed on a page that has not heard that the choice was taken back, or is another one by now: refused in words. No new choice comes
    /// of it — it would be one with no sign-in and no model —, and the one that waits stays as it is.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn not_to_wait_is_no_choice_of_its_own() {
        let c = Chat::new("claude", json!({}), talk());
        let was = c.bytes();
        assert_eq!(c.choose(json!({ "agent": "codex", "wait_tasks": false })).await.unwrap_err(), "the change to Codex no longer waits");
        assert!(c.bytes() == was);
        c.to("codex").await;
        let was = c.bytes();
        assert_eq!(c.choose(json!({ "agent": "dsh", "wait_tasks": false })).await.unwrap_err(), "the change to DeepSeek Harness no longer waits");
        assert!(c.bytes() == was);
        assert_eq!(c.choose(json!({ "agent": "codex", "wait_tasks": false })).await.unwrap()["switched"], "message");
        // … said late, of the engine the chat has gone to since: the choice made after that stays
        c.say("one").await;
        c.hears("codex", &["one"]).await;
        c.to("claude").await;
        let was = c.bytes();
        assert_eq!(c.choose(json!({ "agent": "codex", "wait_tasks": false })).await.unwrap_err(), "the change to Codex no longer waits");
        assert!(c.bytes() == was && c.next()["agent"] == "claude");
    }

    /// A bot's chat with a choice stands still after the adapter's start until the service has said that the bot's settings are fresh, the owner's
    /// message in its queue with it: the owner may have taken the bot back to its engine while the workspace was stopped.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_bots_chat_goes_nowhere_by_settings_that_may_be_old() {
        let none: bots::TuiCheck = Arc::new(|_: &str| false);
        for stays in [true, false] {
            let c = Chat::of_bot("claude", "chat", json!({ "mode": "full" }), talk());
            c.to("codex").await;
            crate::botpause::starting(&c.root, now_ms());
            c.say("go on").await;
            for _ in 0..3 { bots::tick(&c.m, &none, now_ms()).await; go(&c.s, true); a_while().await; }
            assert_eq!((agent_of(&c.s).as_str(), c.dividers().len(), c.queue()), ("claude", 0, vec!["go on".to_string()]), "{stays}");
            if stays { assert!(drop_choice(&c.s)); }
            crate::botpause::settings_written(&c.root, "a1b2c3d4e5f6");
            c.hears(if stays { "claude" } else { "codex" }, &["go on"]).await;
            assert_eq!((agent_of(&c.s).as_str(), c.dividers().len()), if stays { ("claude", 0) } else { ("codex", 1) });
        }
    }

    /// A chat goes from whatever state it is in, and two processes never work for it: one stopped; one whose process takes its time to go, and says
    /// something more on its way out — that is the former engine's, read as such, before the line of the change —; one in error whose process lives
    /// on beside it; one whose engine has not answered its start; one whose process has fallen in the turn the move waited for.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_goes_from_any_state_and_two_processes_never_work_for_it() {
        const GOES: [&str; 5] = ["divider: The chat moved from Claude Code to Codex: it will get a recap", "start of codex", "the talk is told to codex", "owner: go on", "out of the queue, sent"];
        let ends = |c: &Chat, first: &[&str]| { let f = c.feed(); assert_eq!(f[f.len() - first.len() - GOES.len()..], first.iter().chain(&GOES).map(|l| l.to_string()).collect::<Vec<_>>()); };
        // stopped: it is not started on the engine it leaves
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.down().await;
        assert_eq!(c.to("codex").await["engine_next"]["waits"], Value::Null);
        c.say("go on").await;
        c.hears("codex", &["go on"]).await;
        assert_eq!((c.starts(), c.running()), (2, vec!["codex".to_string()]));
        ends(&c, &["exit", "queued: go on"]);
        // on its way out, by whoever's hand
        let last_word = r#"trap 'sleep 0.5; echo "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"the last word\"}]}}"; sleep 0.3; exit' TERM;"#;
        for before in [true, false] {
            let c = Chat::new("claude", json!({}), talk());
            c.s.set_stand_in(Some((&stand_in(&c.root, last_word), 0)));
            let c = c.up().await;
            until("the trap", || c.running() == ["claude"]).await;
            c.to("codex").await;
            if before { let _ = c.s.stop(); }
            c.say("go on").await;
            c.hears("codex", &["go on"]).await;
            assert_eq!((c.starts(), c.running()), (2, vec!["codex".to_string()]), "{before}");
            ends(&c, &["queued: go on", "agent: the last word", "exit"]);
        }
        // in error, its process beside it: Codex's whose thread did not open (session.rs `codex_start_failed`)
        let c = Chat::new("codex", json!({ "permission_mode": "never" }), talk()).up().await;
        c.s.codex_start_failed(&anyhow::anyhow!("thread/start: no sign-in"));
        assert_eq!((c.s.status(), c.running()), (Status::Error, vec!["codex".to_string()]));
        c.choose(json!({ "agent": "claude" })).await.unwrap();
        let asked = std::time::Instant::now();
        c.say("go on").await;
        c.hears("claude", &["go on"]).await;
        assert!(c.starts() == 2 && c.running() == ["claude"] && asked.elapsed() < Duration::from_secs(4), "{:?}", asked.elapsed());
        assert_eq!(c.feed()[c.feed().len() - 6..][..3], ["exit", "divider: The chat moved from Codex to Claude Code: it will get a recap", "start of claude"]);
        // starting for good: nothing has been said to that process, and it holds nobody
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.s.set_status(Status::Starting);
        assert_eq!(c.to("codex").await["engine_next"]["waits"], Value::Null);
        c.say("go on").await;
        c.hears("codex", &["go on"]).await;
        assert_eq!((c.starts(), c.running()), (2, vec!["codex".to_string()]));
        ends(&c, &["queued: go on", "exit"]);
        // its process falls in the turn the message waited behind: the chat goes on by itself …
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.say("one").await;
        c.hears("claude", &["one"]).await;
        c.to("codex").await;
        c.say("go on").await;
        c.s.kill_now();
        c.hears("codex", &["go on"]).await;
        assert!(c.starts() == 2 && c.given("codex")[0][0].contains("Owner: one"), "{:?}", c.given("codex"));
        // … but not when the owner has stopped it: the queue waits for the owner's word then (main.rs `session_delete`), and goes to the new engine
        // at it
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.say("one").await;
        c.hears("claude", &["one"]).await;
        c.to("codex").await;
        // (the stop is newer than the message, however late the look at that comes)
        let late = c.s.start_lock().lock().await;
        c.say("go on").await;
        let _ = c.s.stop();
        assert!(c.s.wait_exit(Duration::from_secs(10)).await);
        drop(late);
        a_while().await;
        assert_eq!(c.starts(), 1);
        stopped_by_hand(&c.s);
        assert_eq!((c.starts(), c.running(), c.queue(), c.record()["queue_paused"].as_bool()), (1, vec![], vec!["go on".to_string()], Some(true)));
        assert!(c.s.queue_resume());
        c.hears("codex", &["go on"]).await;
    }

    /// Something the old process has left behind holds its output, and its reader with it, past the time the move waits for: the move is not lost,
    /// the end of the reader takes it up — also where somebody had stopped the process before the message came.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_move_that_has_waited_in_vain_is_taken_up_when_the_last_of_the_process_is_gone() {
        let held = async |stopped: bool| {
            let c = Chat::new("claude", json!({}), talk());
            let left = format!("[ $STAND_IN = claude ] && (setsid sh -c ': > {0}/there; for i in $(seq 600); do [ -e {0}/free ] && exit; sleep 0.1; done' &);", c.root.display());
            c.s.set_stand_in(Some((&stand_in(&c.root, &left), 0)));
            let c = c.up().await;
            until("what is left behind", || c.root.join("there").exists()).await;
            c.to("codex").await;
            if stopped { let _ = c.s.stop(); }
            c.say("go on").await;
            for _ in 0..600 { if c.s.leaving() && c.s.start_lock().try_lock().is_ok() { break } tokio::time::sleep(Duration::from_millis(50)).await; }
            assert_eq!((c.starts(), c.queue(), c.s.alive(), c.s.leaving()), (1, vec!["go on".to_string()], true, true), "{stopped}: the move has given up");
            std::fs::write(c.root.join("free"), "").unwrap();
            c.hears("codex", &["go on"]).await;
            assert_eq!((c.starts(), c.dividers().len()), (2, 1), "{stopped}");
        };
        // (… and one in error that does not go when it is told to)
        let deaf = async || {
            let c = Chat::new("codex", json!({ "permission_mode": "never" }), talk());
            c.s.set_stand_in(Some((&stand_in(&c.root, "[ $STAND_IN = codex ] && trap '' TERM;"), 0)));
            let c = c.up().await;
            c.s.codex_start_failed(&anyhow::anyhow!("thread/start: no sign-in"));
            c.choose(json!({ "agent": "claude" })).await.unwrap();
            c.say("go on").await;
            c.hears("claude", &["go on"]).await;
            assert_eq!((c.starts(), c.running()), (2, vec!["claude".to_string()]));
        };
        tokio::join!(held(true), held(false), deaf());
    }

    /// The last choice is the one that counts, and it counts whole. The chat's own engine chosen again takes it back, and so does the route's DELETE:
    /// the record and the feed are as if there had been none, and what waited for it goes to the engine the chat is on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_last_choice_counts_and_one_taken_back_leaves_nothing() {
        let c = Chat::new("claude", json!({ "permission_mode": "acceptEdits" }), talk()).up().await;
        let was = c.bytes();
        let whole = json!({ "agent": "codex", "model": "gpt-6-sol", "context_window": 272_000, "effort": "xhigh", "tier": "fast", "account": "codex-9z9z", "env": { "CODEX_HOME": "/x" }, "unset": ["K"], "wait_tasks": false, "scope": "chat" });
        c.choose(whole).await.unwrap();
        c.choose(json!({ "agent": "antigravity", "account": "", "env": {}, "unset": [] })).await.unwrap();
        let next = c.record()["engine"]["next"].clone();
        assert_eq!(next, json!({ "agent": "antigravity", "account": "", "at": next["at"] }));
        // (the window of a model that comes without one is a new chat's)
        assert_eq!(Ask { agent: "codex".into(), model: Some(" gpt-6-sol ".into()), ..Ask::default() }.choice(None).context_window, crate::codex::default_context_window("gpt-6-sol"));
        // the flag alone is of the choice that waits: with another engine it is refused, and the choice is as it was
        assert_eq!(c.choose(json!({ "agent": "antigravity", "wait_tasks": false })).await.unwrap()["switched"], "message");
        assert_eq!(c.record()["engine"]["next"], json!({ "agent": "antigravity", "account": "", "at": next["at"], "past_tasks": true }));
        assert_eq!(c.choose(json!({ "agent": "codex", "wait_tasks": false })).await.unwrap_err(), "the change to Codex no longer waits");
        assert_eq!(c.record()["engine"]["next"], json!({ "agent": "antigravity", "account": "", "at": next["at"], "past_tasks": true }));
        assert_eq!(c.choose(json!({ "agent": "claude", "model": "claude-haiku-4-5" })).await.unwrap(), json!({ "switched": "same" }));
        assert_eq!((c.bytes() == was, c.choose(json!({ "agent": "claude" })).await.unwrap()), (true, json!({ "switched": "same" })), "nothing waited: nothing is done");
        c.to("codex").await;
        assert_eq!((drop_choice(&c.s), c.bytes() == was, drop_choice(&c.s)), (true, true, false));
        // what waited: at the end of the turn, and at once when the chat is at rest (a task held the move)
        c.say("one").await;
        c.to("codex").await;
        c.say("two").await;
        assert!(drop_choice(&c.s));
        c.hears("claude", &["one"]).await;
        c.answers("ok", 3.3).await;
        c.hears("claude", &["one", "two"]).await;
        c.answers("ok", 3.4).await;
        c.s.on_message(json!({ "type": "system", "subtype": "task_started", "task_id": "t1", "description": "npm run dev", "is_backgrounded": true, "task_type": "local_bash" })).await;
        c.to("codex").await;
        c.say("three").await;
        a_while().await;
        assert_eq!((c.heard("claude").len(), c.waits().as_deref()), (2, Some("tasks")));
        c.choose(json!({ "agent": "claude" })).await.unwrap();
        c.hears("claude", &["one", "two", "three"]).await;
        assert!(c.starts() == 1 && c.dividers().is_empty() && c.given("codex").is_empty() && c.queue() == ["handed: three"]);
    }

    /// The choice is taken back at the very moment the turn it waited for ends. Whichever comes first, the message goes to one engine, once: to the
    /// chosen one with a line of the change, to the present one without; and one process is there in the end.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_choice_taken_back_as_the_turn_ends_loses_and_doubles_nothing() {
        // (the moment is hunted for: a little earlier after a chat that went, a little later after one that stayed)
        let (mut went, mut stayed, mut at) = (0, 0, 4_000u64);
        for i in 0..24 {
            let c = Chat::new("claude", json!({}), talk()).up().await;
            c.say("one").await;
            c.hears("claude", &["one"]).await;
            c.to("codex").await;
            c.say("two").await;
            let undone = tokio::spawn({ let s = c.s.clone(); async move { tokio::time::sleep(Duration::from_micros(at)).await; drop_choice(&s) } });
            tokio::time::sleep(Duration::from_millis(4)).await;
            c.answers("ok", 3.3).await;
            let undone = undone.await.unwrap();
            until("the message is with an engine", || c.heard("claude").len() + c.heard("codex").len() == 2 && c.settled()).await;
            let moved = c.heard("codex").len() == 1;
            if moved { went += 1; at = at.saturating_sub(500); } else { stayed += 1; at += 500; }
            assert_eq!((c.dividers().len(), c.starts() > 1 || !moved, c.running()), (usize::from(moved), true, vec![if moved { "codex" } else { "claude" }.to_string()]), "{i}: {:#?}", c.feed());
            assert!(undone != moved && c.record()["engine"].get("next").is_none() && c.queue() == ["handed: two"], "{i}: {undone} {:?}", c.queue());
        }
        assert!(went > 0 && stayed > 0, "both ways were tried: {went}, {stayed}");
        // … at the very moment the message comes, its own look at the queue made before that is there: the message is not left lying
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.to("codex").await;
        let late = c.s.start_lock().lock().await;
        c.say("two").await;
        c.s.engines_with(|e| e.next = None);
        drop(late);
        c.hears("claude", &["two"]).await;
        assert_eq!((c.starts(), c.dividers().len()), (1, 0));
        // … while something is being written to the engine: the chat is looked at again once that is done, and its process is left alone
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.to("codex").await;
        let input = c.s.hold_input().await;
        c.say("two").await;
        a_while().await;
        assert!(drop_choice(&c.s) && !c.s.stopping());
        drop(input);
        c.hears("claude", &["two"]).await;
        a_while().await;
        assert_eq!((c.starts(), c.dividers().len(), c.s.alive()), (1, 0, true));
        // … and while its process is being ended for the change: it is started again, on the engine the chat stays with
        let c = Chat::new("claude", json!({}), talk());
        c.s.set_stand_in(Some((&stand_in(&c.root, "trap 'sleep 0.4; exit' TERM;"), 0)));
        let c = c.up().await;
        c.s.on_message(json!({ "type": "system", "subtype": "task_started", "task_id": "t1", "description": "npm run dev", "is_backgrounded": true, "task_type": "local_bash" })).await;
        c.to("codex").await;
        c.choose(json!({ "agent": "codex", "wait_tasks": false })).await.unwrap();
        c.say("two").await;
        until("its process is on its way out", || c.s.stopping()).await;
        assert!(drop_choice(&c.s));
        c.hears("claude", &["two"]).await;
        assert_eq!((c.starts(), c.dividers().len(), c.running(), c.given("claude")[0].len()), (2, 0, vec!["claude".to_string()], 1), "{:#?}", c.feed());
        // (the task that went with it then is of no later change)
        c.down().await;
        c.to("codex").await;
        c.say("three").await;
        c.hears("codex", &["three"]).await;
        assert_eq!(c.dividers()[0]["stopped_tasks"], 0);
    }

    /// Two messages at once to a chat with a choice: it changes its engine once, the talk goes with the first of them, the second follows as after
    /// any turn.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_messages_at_once_move_the_chat_once() {
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.to("codex").await;
        let say = |t: &'static str| tokio::spawn({ let s = c.s.clone(); async move { s.prompt(json!(t)).await.unwrap()["waits_for"].clone() } });
        let (a, b) = (say("one"), say("two"));
        assert_eq!((a.await.unwrap(), b.await.unwrap()), (json!("engine"), json!("engine")));
        until("the first", || c.heard("codex").len() == 1).await;
        c.answers("ok", 0.0).await;
        until("the second", || c.heard("codex").len() == 2).await;
        let mut heard = c.heard("codex");
        assert_eq!((c.starts(), c.dividers().len(), c.retold("codex"), c.given("codex")[0].len()), (2, 1, false, 2));
        heard.sort();
        assert_eq!((heard, c.running()), (vec!["one".to_string(), "two".into()], vec!["codex".to_string()]));
        // (the look that follows a choice taken back takes no second message while the first is on its way)
        let c = Chat::new("claude", json!({}), talk()).up().await;
        let input = c.s.hold_input().await;
        for t in ["one", "two"] { c.s.queue_push(json!([{ "type": "text", "text": t }])); }
        c.s.drain_queue();
        goes_on_here(&c.s);
        a_while().await;
        assert_eq!((c.s.in_flight(), c.s.queue_len(), c.s.status()), (1, 1, Status::Idle));
        drop(input);
        c.hears("claude", &["one"]).await;
    }

    /// From engine to engine before any of them has accepted a turn: the way back leads to the one that last had, whole. That one goes on with its
    /// own conversation, is told only what the owner wrote while it was away, counts its money on from where it stood; of the engines tried the chat
    /// keeps their conversations, to be deleted with it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_way_back_leads_to_the_last_engine_that_answered() {
        let c = Chat::new("claude", json!({ "model": "claude-opus-5-5", "effort": "high", "permission_mode": "auto", "account": "claude-1a2b", "env": { "CLAUDE_CONFIG_DIR": "/one" }, "cache_ttl": "1h" }), talk()).up().await;
        let was = c.record();
        c.to("codex").await;
        c.say("one").await;
        c.hears("codex", &["one"]).await;
        let left = c.record()["engine"]["left"].clone();
        c.fails("stream disconnected").await;
        assert_eq!((&c.record()["engine"]["left"], &c.record()["engine"]["owed"]), (&left, &json!({ "why": "engine", "from": "claude" })), "a turn that failed closes nothing");
        c.to("antigravity").await;
        c.say("two").await;
        c.hears("antigravity", &["two"]).await;
        assert!(c.given("antigravity")[0][0].contains("Owner: Make the export\n") && c.given("antigravity")[0][0].contains("Owner: one\n"), "the talk, and what was asked in vain");
        c.fails("API key not valid").await;
        let r = c.record();
        let codex = r["engine"]["past"][0]["id"].clone();
        let mut still = left.clone();
        still["given"] = json!("acceptEdits");
        // (what Antigravity has failed with is counted for Antigravity: Codex's failure went with it)
        assert_eq!(r["engine"], json!({ "left": still, "owed": { "why": "engine", "from": "claude" }, "tried": { "times": 1 }, "past": [{ "agent": "codex", "id": codex }] }));

        let said = c.choose(json!({ "agent": "claude", "effort": "max", "account": "claude-9z9z", "env": { "CLAUDE_CONFIG_DIR": "/two" }, "unset": [] })).await.unwrap();
        assert_eq!((&said["back"], &said["mode"], &said["engine_next"]["back"], &said["engine_next"]["model"]), (&json!(true), &json!({ "from": "acceptEdits", "to": "auto" }), &json!(true), &json!("claude-opus-5-5")));
        c.say("three").await;
        c.hears("claude", &["three"]).await;
        let d = c.dividers().pop().unwrap();
        assert_eq!((&d["back"], &d["cost_from"], &d["mode"]), (&json!(true), &json!(3.2), &json!({ "from": "acceptEdits", "to": "auto" })));
        assert_eq!(c.last(6), ["exit", "divider: The chat went back from Antigravity to Claude Code: it goes on from where it stopped", "start of claude, its conversation goes on", "the talk is told to claude", "owner: three", "out of the queue, sent"]);
        let told = &c.given("claude")[0][0];
        assert!(told.contains("Owner: one\n") && told.contains("Owner: two\n") && !told.contains("Make the export"), "{told}");
        // the sign-in and what else the owner has just named; all the rest as it was left
        let mut now = c.record();
        let kept = now.as_object_mut().unwrap().remove("engine").unwrap();
        let mut want = was;
        for (k, v) in [("effort", json!("max")), ("account", json!("claude-9z9z")), ("env", json!({ "CLAUDE_CONFIG_DIR": "/two" })), ("own_run", json!(false))] { want[k] = v; }
        assert_eq!(now, want);
        let agy = kept["past"][1]["id"].clone();
        assert_eq!(kept, json!({ "owed": { "why": "back", "from": "antigravity", "since": left["seq"] }, "past": [{ "agent": "codex", "id": codex }, { "agent": "antigravity", "id": agy }] }));
        assert!(serde_json::to_value(c.s.info()).unwrap()["engine_left"].is_null(), "the present engine is the way back");
        c.answers("ok", 3.5).await;
        assert!((c.s.info().usage.cost_usd - 3.5).abs() < 1e-9, "{}", c.s.info().usage.cost_usd);
        assert_eq!(c.record()["engine"], json!({ "past": kept["past"] }));
    }

    /// An engine left before it had been told what it was itself to be told is owed that still when the chat comes back: what was written while it
    /// was away the first time, though its account was still at its limit then; and all of the talk where its own conversation had been lost — such
    /// an engine is no way back, and begins anew.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_an_engine_was_owed_when_it_was_left_it_is_owed_still() {
        let c = Chat::new("claude", json!({ "permission_mode": "auto" }), talk()).up().await;
        // (not by the limit: a message it refuses waits at the head of the queue, and goes to the next engine first — botlimit.rs `refused`)
        for (engine, words, error) in [("codex", "one", "stream disconnected"), ("claude", "two", "API Error: 500 Internal server error"), ("antigravity", "three", "API key not valid")] {
            c.to(engine).await;
            c.say(words).await;
            c.hears(engine, &[words]).await;
            c.fails(error).await;
        }
        assert_eq!(c.to("claude").await["back"], true);
        c.say("four").await;
        c.hears("claude", &["two", "four"]).await;
        let told = &c.given("claude")[1][0];
        assert!(["one", "two", "three"].iter().all(|w| told.contains(&format!("Owner: {w}\n"))) && !told.contains("Make the export"), "{told}");
        assert_eq!((c.dividers().len(), c.dividers().pop().unwrap()["cost_from"].as_f64()), (4, Some(3.2)));

        let c = Chat::new("claude", json!({ "effort": "high", "engine": { "owed": { "why": "lost" } } }), talk()).up().await;
        c.to("codex").await;
        c.say("one").await;
        c.hears("codex", &["one"]).await;
        c.fails("stream disconnected").await;
        assert!(serde_json::to_value(c.s.info()).unwrap()["engine_left"].is_null());
        let said = c.to("claude").await;
        assert!(said.get("back").is_none() && said["engine_next"]["effort"] == "high", "{said}");
        c.say("two").await;
        c.hears("claude", &["two"]).await;
        let (r, was) = (c.record(), "5f0c0f7e-0000-4000-8000-0000000000a1");
        assert!(c.given("claude")[0][0].contains("Owner: Make the export\n") && c.feed().contains(&"start of claude".to_string()) && r["provider_session_id"] != was);
        assert_eq!((&r["engine"]["owed"], &r["engine"]["past"][1], c.dividers()[1]["back"].as_bool()), (&json!({ "why": "lost" }), &json!({ "agent": "claude", "id": was }), Some(false)));
    }

    /// The owner's newest word about the rights holds on the way back, wherever it was given: a chat that was told to ask on the engine it left does
    /// not come back to one that acts by itself, though another engine has been tried since.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_mode_narrowed_on_the_way_is_not_wider_after_the_return() {
        let c = Chat::new("claude", json!({ "permission_mode": "auto" }), talk());
        c.to("codex").await;
        c.say("one").await;
        c.hears("codex", &["one"]).await;
        c.fails("stream disconnected").await;
        assert_eq!(c.record()["permission_mode"], "on-request");
        assert_eq!(c.to("claude").await["mode"], json!({ "from": "on-request", "to": "auto" }));
        assert!(drop_choice(&c.s));
        c.s.set_permission_mode("untrusted").await.unwrap();
        assert_eq!(c.to("claude").await["mode"], json!({ "from": "untrusted", "to": "default" }));
        c.to("omp").await;
        c.say("two").await;
        c.hears("omp", &["two"]).await;
        c.fails("no key").await;
        assert_eq!((c.record()["permission_mode"].as_str(), c.record()["engine"]["left"]["touched"].as_bool()), (Some("default"), Some(true)));
        assert_eq!(c.to("claude").await["mode"], json!({ "from": "default", "to": "default" }), "Oh My Pi has the mode the move gave it, and the chat's own is still not the owner's last word");
        c.say("three").await;
        c.hears("claude", &["three"]).await;
        assert_eq!(c.record()["permission_mode"], "default");
    }

    /// pi and Oh My Pi begin a new conversation at every start: a chat that comes back to one of them before the other has answered has its side
    /// again — model, sign-in —, but is told everything; so neither the page nor the feed promises a return.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_engine_that_keeps_no_conversation_is_no_way_back() {
        let c = Chat::new("omp", json!({ "model": "gpt-6-sol", "account": "omp-1a2b" }), talk()).up().await;
        c.to("claude").await;
        c.say("one").await;
        c.hears("claude", &["one"]).await;
        c.fails("API Error: 529").await;
        assert!(serde_json::to_value(c.s.info()).unwrap()["engine_left"].is_null());
        let said = c.choose(json!({ "agent": "omp" })).await.unwrap();
        assert!(said.get("back").is_none() && said["engine_next"]["back"] == false && said["engine_next"]["model"] == "gpt-6-sol" && said["engine_next"]["account"] == "omp-1a2b", "{said}");
        c.say("two").await;
        c.hears("omp", &["two"]).await;
        let d = c.dividers().pop().unwrap();
        assert_eq!((&d["back"], &d["cost_from"], d["message"].as_str()), (&json!(false), &json!(0.0), Some("The chat moved from Claude Code to Oh My Pi: it will get a recap")));
        assert!(c.given("omp")[0].concat().contains("Owner: Make the export\n") && c.feed().contains(&"start of omp".to_string()) && c.record()["engine"]["owed"]["why"] == "lost", "{:?}", c.record()["engine"]);
    }

    /// A chat nobody has spoken in is on the new engine at once: nothing in the feed but the process started in the place of the other, nothing to
    /// tell, no way back to offer; a name that was only the engine's is the new one's, one somebody gave stays. A stopped one is not started for it.
    /// A first message that waits goes with it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_nobody_has_spoken_in_is_on_the_new_engine_at_once() {
        let c = Chat::new("claude", json!({ "title": "Claude Code", "provider_session_id": null }), vec![]).up().await;
        assert_eq!(c.to("codex").await, json!({ "switched": "now", "mode": { "from": "default", "to": "untrusted" } }));
        assert!(c.starts() == 2 && c.s.alive(), "its first message may come right after the answer");
        assert_eq!(c.feed(), ["start of claude, its conversation goes on", "exit", "title: Codex", "start of codex"]);
        let r = c.record();
        assert_eq!((r["agent"].as_str(), r["title"].as_str(), r["account"].as_str(), r["permission_mode"].as_str(), r.get("engine")), (Some("codex"), Some("Codex"), Some("codex-9z9z"), Some("untrusted"), None));
        c.s.set_codex_ids(Some("th-1"), None);
        c.say("Hello").await;
        c.hears("codex", &["Hello"]).await;
        assert!(!c.retold("codex") && c.dividers().is_empty() && c.running() == ["codex"]);

        let c = Chat::new("claude", json!({ "title": "Report for the year" }), vec![]);
        assert_eq!(c.to("codex").await["switched"], "now");
        a_while().await;
        assert_eq!((c.starts(), c.record()["title"].as_str(), c.feed().is_empty()), (0, Some("Report for the year"), true));
        // one refused is told so, and is as it was
        let was = c.bytes();
        assert_eq!(c.choose(json!({ "agent": "pi" })).await, Err("pi cannot ask for permission — the chat stays on Codex while it is in the mode “untrusted”. Change the chat's mode and choose pi once more".to_string()));
        assert!(c.bytes() == was);
        // its first message waited for a process that never came up
        let c = Chat::new("codex", json!({}), vec![]).up().await;
        c.s.set_status(Status::Starting);
        c.s.queue_push(json!([{ "type": "text", "text": "Hello" }]));
        assert_eq!(c.to("claude").await["switched"], "now");
        c.hears("claude", &["Hello"]).await;
        assert_eq!((c.running(), c.dividers().len(), c.record().get("engine")), (vec!["claude".to_string()], 0, None));
    }

    /// What the adapter keeps beside the record is of the engine that left, and speaks for no other: how full its context was, its own total, how
    /// often a message was refused by it, what an agent on ACP said of its models — that is there again when the chat comes back, for a stopped chat
    /// shows it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_is_kept_beside_the_record_goes_with_its_engine() {
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.s.on_message(json!({ "type": "assistant", "message": { "model": "claude-opus-5-5", "content": [], "usage": { "input_tokens": 1000, "output_tokens": 5 } } })).await;
        c.s.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "ok", "num_turns": 1, "total_cost_usd": 3.3 })).await;
        assert!(!c.s.context_fill().is_null() && c.s.last_total() == 3.3 && c.s.model_now().is_some());
        c.to("codex").await;
        c.say("one").await;
        c.hears("codex", &["one"]).await;
        assert_eq!((c.s.context_fill(), c.s.last_total(), c.s.model_now()), (Value::Null, 0.0, None));

        let c = Chat::new("dsh", json!({ "permission_mode": "bypassPermissions" }), talk());
        let said = json!({ "models": [{ "value": "deepseek-v4", "label": "DeepSeek V4" }] }).to_string();
        std::fs::write(c.s.dir().join("acp.json"), &said).unwrap();
        std::fs::write(c.s.dir().join("queue.json"), json!({ "v": 1, "items": [{ "id": "q1", "ts": 1, "tries": 2, "content": [{ "type": "text", "text": "one" }] }], "done": [] }).to_string()).unwrap();
        let c = c.killed();
        c.to("claude").await;
        c.hears("claude", &["one"]).await;
        let file = |f: &str| std::fs::read_to_string(c.s.dir().join(f)).unwrap_or_default();
        assert_eq!((file("acp.json").as_str(), file("queue.json").contains("tries"), c.record()["permission_mode"].as_str()), ("", false, Some("bypassPermissions")));
        c.fails("API Error: 529").await;
        assert_eq!(c.to("dsh").await["back"], true);
        c.say("two").await;
        c.hears("dsh", &["two"]).await;
        assert_eq!(file("acp.json"), said);
    }

    /// The core's move of a chat to another account names the engine it has found the account for, and it is looked at once more under the lock of
    /// the starts: of a chat that has changed its engine meanwhile nothing is changed or stopped. The gate chosen by hand (`""`) is no account of a
    /// bot's worker.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_sign_in_for_another_engine_changes_nothing() {
        let c = Chat::new("codex", json!({ "account": "codex-9z9z" }), talk()).up().await;
        let was = c.bytes();
        let order = |agent: Option<&str>, account: &str| CreateOpts { resume: Some(c.s.id()), reassign: true, retry_last: true, by_limit: true, agent: agent.map(str::to_string), account: Some(account.into()), ..Default::default() };
        let Err(e) = c.m.create(order(Some("claude"), "claude-1a2b")).await else { panic!("it was moved") };
        assert!(e.is::<crate::botaccount::OtherEngine>() && c.bytes() == was && c.s.alive());
        c.down().await;
        c.m.create(order(Some("codex"), "codex-3c4d")).await.map(|_| ()).unwrap();
        c.down().await;
        c.m.create(order(None, "")).await.map(|_| ()).unwrap();
        assert_eq!(c.record()["account"], "");
        for (account, env, entry) in [(Some("claude-1a2b"), false, "account"), (Some(""), false, "workspace"), (Some(""), true, "account"), (None, false, "workspace")] {
            let w = Chat::of_bot("claude", "worker", json!({}), vec![]);
            w.s.reassign(account.map(str::to_string), if env { HashMap::from([("K".to_string(), "v".to_string())]) } else { HashMap::new() }, vec![]);
            assert_eq!((w.record()["bot"]["entry"].as_str(), w.record()["account"].as_str()), (Some(entry), account));
        }
    }

    // ---- the queue on the way ----

    /// The case the change is for: the account is at its limit, two messages wait, the subagents of the turn it cut are still on the list. The choice
    /// alone takes the chat away — no new message is needed — and what waited goes to the new engine in its order; the limit's mark is the former
    /// account's, and goes with it. A limit that comes while a choice waits promises no change of account: the core makes none.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_at_its_limit_goes_with_what_waits_in_its_queue() {
        let agent = |id: &str| json!({ "type": "system", "subtype": "task_started", "task_id": id, "description": "Check it", "is_backgrounded": true, "subagent_type": "general-purpose", "task_type": "local_agent" });
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.say("one").await;
        c.hears("claude", &["one"]).await;
        c.s.on_message(agent("a1")).await;
        c.s.set_limit_hit(json!({ "window": "five_hour", "resets_at": null }));
        for t in ["two", "three"] { c.s.queue_push(json!([{ "type": "text", "text": t }])); }
        let said = c.to("codex").await;
        assert_eq!((&said["switched"], &said["engine_next"]["waits"], &said["engine_next"]["tasks"]), (&json!("message"), &json!("turn"), &json!(0)));
        c.fails("You've hit your limit · resets 3pm").await;
        c.hears("codex", &["two"]).await;
        assert_eq!((c.queue(), c.record()["limit_hit"].is_null(), c.dividers()[0]["stopped_tasks"].as_u64(), c.heard("claude").len()), (vec!["three".to_string(), "handed: two".into()], true, Some(1), 1));
        c.answers("ok", 0.0).await;
        c.hears("codex", &["two", "three"]).await;
        assert!(c.notes()[0].ends_with("— the core will switch the account if the pool has a free one"), "{:?}", c.notes());
        // at rest under the limit: at once
        let c = Chat::new("claude", json!({ "limit_hit": { "at": now_ms() / 1000, "source": "result" } }), talk()).up().await;
        c.s.queue_push(json!([{ "type": "text", "text": "two" }]));
        assert_eq!(c.to("codex").await["switched"], "message");
        c.hears("codex", &["two"]).await;
        // the message it has refused before a word was said waits too, and is the first the next engine gets
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.s.queue_push(json!([{ "type": "text", "text": "one" }]));
        c.s.drain_queue();
        c.hears("claude", &["one"]).await;
        c.s.set_limit_hit(json!({ "window": "five_hour", "resets_at": null }));
        c.fails("You've hit your limit · resets 3pm").await;
        assert_eq!(c.queue(), ["one"]);
        c.to("codex").await;
        c.hears("codex", &["one"]).await;
        // the limit after the choice
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.to("codex").await;
        c.s.set_limit_hit(json!({ "window": "five_hour", "resets_at": null }));
        assert!(c.notes()[0].ends_with("— the account is not changed: the chat is moving to Codex"), "{:?}", c.notes());
    }

    /// Work left in the background would end with the process: the move waits for it, then for the turn Claude Code answers it with — which is what
    /// it was waited for. A turn that does not come holds nobody for long. The owner's "don’t wait" ends the wait, now or at the end of the turn,
    /// and the line of the change says how many were stopped.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn work_in_the_background_holds_the_move_until_it_is_answered_or_the_owner_does_not_wait() {
        let runs = json!({ "type": "system", "subtype": "task_started", "task_id": "t1", "description": "npm run build", "is_backgrounded": true, "task_type": "local_bash" });
        let ended = json!({ "type": "system", "subtype": "task_updated", "task_id": "t1", "patch": { "status": "completed" } });
        let begins = json!({ "type": "system", "subtype": "init", "model": "claude-opus-5-5", "session_id": "p1" });
        let none: bots::TuiCheck = Arc::new(|_: &str| false);
        let busy = async || {
            let c = Chat::new("claude", json!({}), talk()).up().await;
            c.s.on_message(runs.clone()).await;
            let said = c.to("codex").await;
            assert_eq!((&said["engine_next"]["waits"], &said["engine_next"]["tasks"]), (&json!("tasks"), &json!(1)));
            c.say("go on").await;
            a_while().await;
            assert_eq!((c.starts(), c.queue()), (1, vec!["go on".to_string()]));
            c
        };
        let c = busy().await;
        c.s.on_message(ended.clone()).await;
        bots::tick(&c.m, &none, now_ms()).await;
        a_while().await;
        assert_eq!((c.starts(), c.waits().as_deref()), (1, Some("turn")), "Claude Code has not said what came of it");
        c.s.on_message(begins.clone()).await;
        c.s.set_heard_at(now_ms() - 60_000);
        c.s.set_ended_at(now_ms() - 60_000);
        bots::tick(&c.m, &none, now_ms()).await;
        a_while().await;
        assert_eq!((c.starts(), c.s.status(), c.waits().as_deref()), (1, Status::Idle, Some("turn")), "the model thinks, and the status knows nothing of it");
        c.s.on_message(json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": "The build passed" }] } })).await;
        c.s.on_message(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "The build passed", "num_turns": 1, "total_cost_usd": 3.4 })).await;
        c.hears("codex", &["go on"]).await;
        assert!(c.given("codex")[0][0].contains("Agent: The build passed\n") && c.dividers()[0]["stopped_tasks"] == 0 && c.record()["engine"]["left"]["cost_total"] == 3.4);
        // … and never says it: a few seconds of silence, and the clock takes the chat
        let c = busy().await;
        c.s.on_message(ended.clone()).await;
        assert_eq!(c.waits().as_deref(), Some("turn"));
        c.s.set_ended_at(now_ms() - GOES_ON_MS);
        assert_eq!(c.waits(), None);
        bots::tick(&c.m, &none, now_ms()).await;
        c.hears("codex", &["go on"]).await;

        // "don’t wait": the flag alone, and the chat goes
        let c = busy().await;
        let at = c.next()["at"].clone();
        let said = c.choose(json!({ "agent": "codex", "wait_tasks": false })).await.unwrap();
        assert_eq!((&said["switched"], &said["engine_next"]["account"], &said["engine_next"]["at"], &said["engine_next"]["waits"]), (&json!("message"), &json!("codex-9z9z"), &at, &Value::Null));
        c.hears("codex", &["go on"]).await;
        assert_eq!((c.dividers()[0]["stopped_tasks"].as_u64(), c.running(), c.record()["account"].as_str()), (Some(1), vec!["codex".to_string()], Some("codex-9z9z")));
        // … said in a turn: the turn ends first
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.say("one").await;
        c.hears("claude", &["one"]).await;
        c.s.on_message(runs.clone()).await;
        c.to("codex").await;
        c.say("go on").await;
        assert_eq!(c.choose(json!({ "agent": "codex", "wait_tasks": false })).await.unwrap()["engine_next"]["waits"], "turn");
        // (taken back, the wait is there again)
        assert_eq!(c.choose(json!({ "agent": "codex", "wait_tasks": true })).await.unwrap()["engine_next"]["tasks"], 1);
        c.choose(json!({ "agent": "codex", "wait_tasks": false })).await.unwrap();
        a_while().await;
        assert_eq!(c.starts(), 1);
        c.answers("ok", 3.3).await;
        c.hears("codex", &["go on"]).await;
        assert_eq!(c.dividers()[0]["stopped_tasks"], 1);
    }

    /// Messages written into a running turn are answered by the turn Claude Code begins next by itself — it says so at once —, or were by the turn
    /// that ran: a chat at rest for a few seconds holds nobody, whatever its engine is counted to owe.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_turn_begun_for_what_was_written_into_the_last_one_is_waited_for() {
        let end = |t: &str| json!({ "type": "result", "subtype": "success", "is_error": false, "result": t, "num_turns": 1, "total_cost_usd": 3.3 });
        let begins = json!({ "type": "system", "subtype": "init", "session_id": "p1" });
        let c = Chat::new("claude", json!({}), talk()).up().await;
        // (what it says while it starts is no turn)
        c.s.set_heard_at(now_ms());
        c.s.set_status(Status::Starting);
        c.s.on_message(begins.clone()).await;
        assert_eq!((c.s.status(), waits(&c.s)), (Status::Idle, None));
        for t in ["one", "two", "three"] { c.say(t).await; }
        c.hears("claude", &["one", "two", "three"]).await;
        c.to("codex").await;
        c.say("go on").await;
        c.s.on_message(end("one")).await;
        a_while().await;
        assert_eq!((c.starts(), c.s.status(), c.waits().as_deref()), (1, Status::Idle, Some("turn")));
        c.s.on_message(begins).await;
        c.s.set_heard_at(now_ms() - 60_000);
        c.s.set_ended_at(now_ms() - 60_000);
        assert_eq!(c.waits().as_deref(), Some("turn"));
        // (both of them at once: one answer is counted as owed for good. The chat looks again by itself, the clock does not run here)
        c.s.on_message(end("two and three")).await;
        assert_eq!((c.s.owed(), c.waits().as_deref()), (1, Some("turn")));
        c.s.set_ended_at(now_ms() - GOES_ON_MS);
        assert_eq!((c.waits(), c.starts()), (None, 1));
        c.hears("codex", &["go on"]).await;
    }

    /// After the owner's stop the queue waits for the owner: a choice moves nothing of it. The owner's next message goes first — it takes the chat
    /// over, the pause is over —, and what waited follows it on the new engine. So does "go on" alone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_owners_word_goes_before_what_the_pause_held() {
        for word in [true, false] {
            let c = Chat::new("claude", json!({}), talk()).up().await;
            c.say("one").await;
            c.hears("claude", &["one"]).await;
            c.s.queue_push(json!([{ "type": "text", "text": "old" }]));
            c.s.interrupt().await.unwrap();
            c.fails("Request interrupted by user").await;
            c.to("codex").await;
            a_while().await;
            assert_eq!((c.starts(), c.queue(), c.record()["queue_paused"].as_bool(), c.waits()), (1, vec!["old".to_string()], Some(true), None));
            if word { c.say("new").await; } else { assert!(c.s.queue_resume()); }
            c.hears("codex", if word { &["new"] } else { &["old"] }).await;
            assert_eq!((c.record()["queue_paused"].as_bool().unwrap_or(false), c.queue()), (false, if word { vec!["old".to_string(), "handed: new".into()] } else { vec!["handed: old".to_string()] }));
            c.answers("ok", 0.0).await;
            if word { c.hears("codex", &["new", "old"]).await; }
            assert_eq!((c.starts(), c.dividers().len()), (2, 1));
        }
    }

    /// A message that comes when the change is made and the new engine is not there yet waits for it with the first one: a chat between two processes
    /// is not one that does not run.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_message_that_comes_while_the_new_engine_is_started_waits_for_it() {
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.s.set_stand_in(Some((&stand_in(&c.root, ""), 700)));
        c.to("codex").await;
        c.say("one").await;
        until("the change", || agent_of(&c.s) == "codex").await;
        assert!(!c.s.alive() && !chosen(&c.s));
        assert_eq!(c.say("two").await["waits_for"], "engine");
        assert_eq!(c.queue(), ["one", "two"]);
        c.hears("codex", &["one"]).await;
        c.answers("ok", 0.0).await;
        c.hears("codex", &["one", "two"]).await;
        assert_eq!((c.starts(), c.dividers().len()), (2, 1));
    }

    /// A picture goes the whole way: it lies in the queue's file, whole, while the old process ends, the new engine is given it as it takes pictures,
    /// and it is in the feed as one of the message's own — the talk in front of it is not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_message_with_a_picture_goes_whole() {
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let content = json!([{ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": PNG } }, { "type": "text", "text": "What is here?" }]);
        let c = Chat::new("claude", json!({}), talk());
        c.s.set_stand_in(Some((&stand_in(&c.root, "trap 'sleep 0.3; exit' TERM;"), 0)));
        let c = c.up().await;
        c.to("codex").await;
        c.s.prompt(content.clone()).await.unwrap();
        let kept: Value = serde_json::from_slice(&std::fs::read(c.s.dir().join("queue.json")).unwrap()).unwrap();
        assert_eq!((&kept["items"][0]["content"], c.starts()), (&content, 1));
        until("given", || c.given("codex").len() == 1 && c.settled()).await;
        assert_eq!(c.given("codex")[0][1..], ["<localImage>".to_string(), "What is here?".into()]);
        let raw = std::fs::read_to_string(c.root.join("given.codex")).unwrap();
        let sent: Value = raw.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).rfind(|v| v["method"] == "turn/start").unwrap();
        assert!(std::fs::read(sent["params"]["input"][1]["path"].as_str().unwrap()).unwrap().starts_with(b"\x89PNG"));
        let said = naive(c.s.dir()).into_iter().rfind(|e| e["kind"] == "user").unwrap();
        assert_eq!((said["content"].as_array().unwrap().len(), said["content"][1]["text"].as_str()), (2, Some("What is here?")));
    }

    // ---- a refusal ----

    /// Why a chat may not go: said at the choice, with nothing changed and nothing stopped.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_choice_that_cannot_be_is_refused_in_words_and_changes_nothing() {
        let c = Chat::new("claude", json!({ "permission_mode": "acceptEdits", "disallowed_tools": ["WebFetch", "Bash(rm:*)"] }), talk()).up().await;
        not_here(&c.s, "antigravity");
        let was = c.bytes();
        for (to, why) in [("gemini", "Gemini CLI is no longer supported"), ("no-such", "no-such is no longer supported"), ("codex", "tools are forbidden in the chat (WebFetch, Bash(rm:*)), and Codex does not know such bans"),
            ("antigravity", "Antigravity is missing from this workspace")] {
            assert_eq!(c.choose(json!({ "agent": to })).await, Err(why.to_string()));
        }
        assert!(c.bytes() == was && c.s.alive() && c.starts() == 1);
        // a chat of an engine that is no more is only read
        let c = Chat::new("gemini", json!({}), talk());
        assert_eq!(c.choose(json!({ "agent": "claude" })).await, Err(c.s.retired().unwrap().trim_end_matches('.').to_string()));
        // a bot's worker, a dispatcher, DeepSeek Harness for any bot
        for (kind, mode, to, why) in [("worker", "full", "codex", "a worker stays on its own engine"), ("chat", "full", "dsh", ""), ("chat", "dispatcher", "codex", "")] {
            let c = Chat::of_bot("claude", kind, json!({ "mode": mode }), talk());
            let (was, said) = (c.bytes(), c.choose(json!({ "agent": to, "permission_mode": "default" })).await.unwrap_err());
            assert!(c.bytes() == was && (said == why || why.is_empty() && said == bots::engine_refusal(&c.s.meta.lock().unwrap(), to, &c.root).unwrap()), "{said}");
        }
    }

    /// … and what has changed since the choice is seen at the move, before the process is ended: an ordinary chat's message was for the other engine
    /// — it waits in the queue, held, with the reason in the feed, once; a bot's chat goes on with the engine it has, the message with it. A stopped
    /// chat is not started only to be told no.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_move_that_cannot_be_made_leaves_the_message_and_says_why() {
        let none: bots::TuiCheck = Arc::new(|_: &str| false);
        for alive in [true, false] {
            let c = Chat::new("claude", json!({ "permission_mode": "acceptEdits" }), talk());
            let c = if alive { c.up().await } else { c };
            c.choose(json!({ "agent": "antigravity" })).await.unwrap();
            // the owner wants to be asked again
            c.s.set_permission_mode("default").await.unwrap();
            assert_eq!((c.next()["mode"].clone(), c.next()["agent"].as_str()), (Value::Null, Some("antigravity")));
            c.say("go on").await;
            until("the refusal", || !c.notes().is_empty()).await;
            for _ in 0..2 { bots::tick(&c.m, &none, now_ms()).await; a_while().await; }
            assert_eq!(c.notes(), ["Antigravity cannot ask for permission — the chat stays on Claude Code while it is in the mode “Manual”. Change the chat's mode and choose Antigravity once more. The message waits in the queue"]);
            assert_eq!((c.queue(), c.record()["queue_paused"].as_bool(), c.record().get("engine"), c.starts(), c.s.alive()), (vec!["go on".to_string()], Some(true), None, usize::from(alive), alive));
            // the owner's word, on the engine the chat has
            if !alive { c.s.raise().await.unwrap(); }
            assert!(c.s.queue_resume());
            c.hears("claude", &["go on"]).await;
        }
        // the engine is there no more, seen when the turn it waited for is over
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.say("one").await;
        c.hears("claude", &["one"]).await;
        c.to("codex").await;
        c.say("go on").await;
        not_here(&c.s, "codex");
        // (whoever looks at the queue meanwhile gives nothing of it to the engine the chat stays with)
        let looks = tokio::spawn({ let s = c.s.clone(); async move { for _ in 0..400 { bots::look_at_queues(std::slice::from_ref(&s)); tokio::time::sleep(Duration::from_micros(200)).await; } } });
        c.answers("ok", 3.3).await;
        looks.await.unwrap();
        assert_eq!((c.notes(), c.queue(), c.starts()), (vec!["Codex is missing from this workspace. The chat stays on Claude Code, the message waits in the queue".to_string()], vec!["go on".to_string()], 1));
        // a bot's chat, in the turn the message waits for: the bot is made a dispatcher
        let c = Chat::of_bot("claude", "chat", json!({ "mode": "full" }), talk()).up().await;
        c.say("one").await;
        c.hears("claude", &["one"]).await;
        c.to("codex").await;
        c.say("go on").await;
        crate::botmem::tests::settings(&c.root, json!({ "mode": "dispatcher", "chat": c.s.id(), "budget_day_usd": 0 }));
        let why = bots::engine_refusal(&c.s.meta.lock().unwrap(), "codex", &c.root).unwrap();
        c.answers("ok", 3.3).await;
        c.hears("claude", &["one", "go on"]).await;
        assert_eq!((c.notes(), c.record().get("engine"), c.record()["queue_paused"].as_bool().unwrap_or(false)), (vec![format!("{why}. The chat stays on Claude Code: the message goes to it")], None, false));
    }

    /// What is asked of the engine a chat is leaving would start it anew, or be lost with it: an edit, the leave for a declined call, a message
    /// handed into the running turn are refused while a choice waits, each in its words.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn nothing_is_asked_of_an_engine_the_chat_is_leaving() {
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.say("one").await;
        c.hears("claude", &["one"]).await;
        c.to("codex").await;
        let q = c.say("two").await["queued"]["id"].as_str().unwrap().to_string();
        assert!(matches!(c.s.queue_now(&q).await, Err(crate::session::QueueRefusal::No(why)) if why == "the message goes to Codex — it waits for the end of the turn — nothing was changed"));
        let last = naive(c.s.dir()).into_iter().rfind(|e| e["kind"] == "user").unwrap()["seq"].as_u64().unwrap();
        assert_eq!(c.s.edit(last, json!("one!")).await.unwrap_err().to_string(), "the chat is moving to Codex: an edit would start the former engine anew — cancel the change first — nothing was changed");
        assert_eq!(leaving_refusal(&c.s, ALLOW_LEAVING).unwrap(), "the chat is moving to Codex: the permission would go to the engine it is leaving — cancel the change first — nothing was changed");
        assert_eq!((c.starts(), c.queue(), c.heard("claude").len()), (1, vec!["two".to_string()], 1));
        drop_choice(&c.s);
        assert!(leaving_refusal(&c.s, EDIT_LEAVING).is_none());
    }

    // ---- the adapter goes in the middle ----

    /// The adapter is killed at any step of the change: before the record is written, before the feed's line, before the start. What the disk has is
    /// enough: the next adapter brings the chat up by itself for the message that waits, the feed has one line of the change, the message goes once
    /// with the talk in front of it, and the record and the feed are those of a change nobody cut. Killed when the engine has the message and has not
    /// answered: that is not sent again, the talk goes with the next one, the way back is open.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_adapter_killed_in_the_middle_of_a_change_goes_on_with_it() {
        let chat = async || {
            let c = Chat::new("claude", json!({ "model": "claude-opus-5-5", "permission_mode": "acceptEdits", "account": "claude-1a2b" }), talk()).up().await;
            c.to("codex").await;
            c.down().await;
            c.s.queue_push(json!([{ "type": "text", "text": "go on" }]));
            c
        };
        // (what differs from one run to another by itself: ids, times, the count of the feed's lines, the directory)
        let bare = |mut r: Value| {
            for k in ["id", "cwd", "provider_session_id"] { r[k] = Value::Null; }
            for k in ["seq"] { r["engine"]["left"][k] = Value::Null; }
            r
        };
        let whole = { let c = chat().await; go(&c.s, true); c.hears("codex", &["go on"]).await; (bare(c.record()), c.feed()) };
        assert_eq!(whole.1[whole.1.len() - 7..], ["exit", "queued: go on", "divider: The chat moved from Claude Code to Codex: it will get a recap", "start of codex", "the talk is told to codex", "owner: go on", "out of the queue, sent"]);
        for step in ["stopped", "recorded", "said"] {
            let c = chat().await;
            if step != "stopped" { assert!(matches!(change(&c.s, &choice_of(&c.s).unwrap(), true, 0), Ok(false))); }
            if step == "said" { line(&c.s); }
            assert_eq!((c.dividers().len(), c.record()["engine"].get("moving").is_some(), c.queue()), (usize::from(step == "said"), step != "stopped", vec!["go on".to_string()]), "{step}");
            let c = c.killed();
            // (in memory it is as after any change: nothing of the former engine)
            assert_eq!(c.m.resume_live().await, 1, "{step}");
            c.hears("codex", &["go on"]).await;
            assert!(c.retold("codex") && c.given("codex")[0][0].contains("Owner: Make the export"), "{step}");
            assert_eq!(bare(c.record()), whole.0, "{step}");
            let mut feed = c.feed();
            assert!(feed.iter().filter(|l| l.starts_with("agentd_restart: ")).count() == 1, "{step}");
            feed.retain(|l| !l.starts_with("agentd_restart: "));
            assert_eq!(feed, whole.1, "{step}");
            assert_eq!((c.s.last_total(), c.dividers()[0]["cost_from"].as_f64()), (0.0, Some(0.0)));
            // killed with the message at the engine
            let c = c.killed();
            assert_eq!(c.m.resume_live().await, 1);
            until("up", || c.s.status() == Status::Idle).await;
            a_while().await;
            assert_eq!((c.given("codex").len(), c.dividers().len(), c.queue().len()), (0, 1, 0), "{step}");
            assert!(serde_json::to_value(c.s.info()).unwrap()["engine_left"]["agent"] == "claude");
            c.say("are you there?").await;
            until("given", || c.given("codex").len() == 1 && c.settled()).await;
            assert!(c.given("codex")[0][0].contains("Owner: go on") && c.heard("codex") == ["are you there?"], "{:?}", c.given("codex"));
        }
        // right after the record was written, before anything else was done for the change: the next adapter does it
        let c = Chat::new("dsh", json!({ "permission_mode": "bypassPermissions" }), talk());
        c.to("claude").await;
        c.s.queue_push(json!([{ "type": "text", "text": "go on" }]));
        assert!(matches!(change(&c.s, &choice_of(&c.s).unwrap(), true, 0), Ok(false)));
        std::fs::write(c.s.dir().join("acp.json"), r#"{"models":[]}"#).unwrap();
        let c = c.killed();
        assert_eq!(c.m.resume_live().await, 1);
        c.hears("claude", &["go on"]).await;
        assert!(!c.s.dir().join("acp.json").exists(), "what the agent of DeepSeek Harness had said of itself is not Claude Code's");
        // nothing waits for a chat with a choice: it is not started for it; nor for one the owner holds
        for held in [false, true] {
            let c = Chat::new("claude", json!({}), talk());
            c.to("codex").await;
            if held { c.s.queue_push(json!([{ "type": "text", "text": "go on" }])); c.s.set_queue_paused(true); }
            assert_eq!(c.killed().m.resume_live().await, 0, "{held}");
        }
    }

    /// The owner opens the terminal, and a message comes while its process is being stopped for that: it does not start the chat beside the terminal;
    /// one that did not open lets the chat go.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_whose_terminal_is_being_opened_waits_for_it() {
        let c = Chat::new("claude", json!({}), talk()).up().await;
        c.to("codex").await;
        let open = opening(&c.s);
        assert_eq!(c.waits().as_deref(), Some("terminal"));
        c.down().await;
        c.say("go on").await;
        a_while().await;
        assert_eq!((c.starts(), c.queue()), (1, vec!["go on".to_string()]));
        drop(open);
        c.hears("codex", &["go on"]).await;
    }

    // ---- a bot's chat ----

    /// A bot's chat goes as any other, with what a bot's chat has besides: a system's event takes it over too, a chat asleep is woken by it; its mode
    /// is the one the choice asks for — what the engine it leaves was given at its start says nothing —, and what the page is shown is the one it
    /// will work in. A sign-in the owner has chosen for the engine being left, that waited for its turn to end, is there when the chat comes back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_bots_chat_goes_with_an_event_and_comes_back_on_its_new_sign_in() {
        let none: bots::TuiCheck = Arc::new(|_: &str| false);
        let event = json!({ "bot_event": { "type": "worker_done", "worker": "c0000000-0000-4000-8000-0000000000d1", "title": "docs" } });
        // asleep, at rest
        let c = Chat::of_bot("claude", "chat", json!({ "mode": "full" }), talk()).up().await;
        c.s.put_to_sleep();
        assert!(c.s.wait_exit(Duration::from_secs(10)).await && c.s.hands_free().await && c.s.asleep());
        let said = c.choose(json!({ "agent": "codex", "account": "codex-9z9z", "env": {}, "unset": [], "permission_mode": "default" })).await.unwrap();
        assert_eq!((&said["mode"], &said["engine_next"]["waits"]), (&json!({ "from": "default", "to": "never" }), &Value::Null));
        bots::tick(&c.m, &none, now_ms()).await;
        a_while().await;
        assert_eq!(c.starts(), 1, "an empty queue wakes nobody");
        c.s.prompt_as(json!([{ "type": "text", "text": "event" }]), event).await.unwrap();
        c.hears("codex", &["event"]).await;
        assert_eq!((c.starts(), c.record()["permission_mode"].as_str(), c.s.asleep()), (2, Some("default"), false));
        assert_eq!(naive(c.s.dir()).into_iter().rfind(|e| e["kind"] == "user").unwrap()["bot_event"]["title"], "docs", "it is an event still");

        // in a turn; a new sign-in for it was chosen first
        let c = Chat::of_bot("claude", "chat", json!({ "mode": "full" }), talk()).up().await;
        c.s.meta.lock().unwrap().account = Some("claude-1a2b".into());
        c.say("one").await;
        c.hears("claude", &["one"]).await;
        let env = HashMap::from([("CLAUDE_CONFIG_DIR".to_string(), "/three".to_string())]);
        let order = CreateOpts { resume: Some(c.s.id()), reassign: true, spawn: Some(false), agent: Some("claude".into()), account: Some("claude-3c4d".into()), env, ..Default::default() };
        assert_eq!(crate::botaccount::create_route(&c.m, order, &none).await.unwrap_or_else(|_| panic!("refused"))["switched"], "turn");
        c.choose(json!({ "agent": "codex", "account": "codex-9z9z", "env": {}, "unset": [], "permission_mode": "default" })).await.unwrap();
        c.say("two").await;
        c.answers("ok", 3.3).await;
        c.hears("codex", &["two"]).await;
        let left = c.record()["engine"]["left"].clone();
        assert_eq!((left["account"].as_str(), &left["env"], c.record()["account"].as_str(), c.record().get("account_next")), (Some("claude-3c4d"), &json!({ "CLAUDE_CONFIG_DIR": "/three" }), Some("codex-9z9z"), None));
        c.fails("stream disconnected").await;
        // (the service names no account for a return: the one the chat has there)
        assert_eq!(c.choose(json!({ "agent": "claude", "permission_mode": "default" })).await.unwrap()["engine_next"]["account"], "claude-3c4d");
        c.say("three").await;
        c.hears("claude", &["one", "three"]).await;
        assert_eq!((c.record()["account"].as_str(), c.dividers()[1]["back"].as_bool()), (Some("claude-3c4d"), Some(true)));
    }

    // ---- a chat that stays ----

    /// A chat that never changes its engine: nothing of all this in its record, in what the apps are shown, in its feed, in what its engine is asked
    /// — through a turn, a message queued in it, a stop, a start anew.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chat_that_stays_is_stored_and_run_as_ever() {
        for (engine, asked) in [("claude", json!({ "type": "user", "message": { "role": "user", "content": [{ "type": "text", "text": "one" }] } })),
            ("codex", json!({ "threadId": "th-1", "input": [{ "type": "text", "text": "one" }], "approvalPolicy": "on-request", "sandboxPolicy": { "type": "workspaceWrite" } }))] {
            let c = Chat::new(engine, json!({}), talk()).up().await;
            c.s.set_codex_ids(Some("th-1"), None);
            let was = c.record();
            c.say("one").await;
            c.hears(engine, &["one"]).await;
            let first: Value = std::fs::read_to_string(c.root.join(format!("given.{engine}"))).unwrap().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).rfind(|v| v["method"] == "turn/start" || v["type"] == "user").unwrap();
            let body = if engine == "codex" { first["params"].clone() } else { first };
            for (k, v) in asked.as_object().unwrap() { if k == "sandboxPolicy" { assert_eq!(body[k]["type"], v["type"]); } else { assert_eq!(body[k], *v, "{engine} {k}"); } }
            // (no tier may be said, too: `serviceTier: null` — the thread keeps the one it had otherwise)
            assert_eq!(body.as_object().unwrap().iter().filter(|(k, v)| asked.get(k.as_str()).is_none() && !["parent_tool_use_id", "session_id", "uuid"].contains(&k.as_str()) && !(*k == "serviceTier" && v.is_null())).count(), 0, "{engine}: {body}");
            c.s.queue_push(json!([{ "type": "text", "text": "two" }]));
            c.answers("ok", 3.3).await;
            c.hears(engine, &["one", "two"]).await;
            c.answers("ok", 3.4).await;
            c.down().await;
            let first = format!("start of {engine}, its conversation goes on");
            assert_eq!(c.feed()[6..], [&first, "owner: one", "queued: two", "agent: ok", "turn over", "owner: two", "out of the queue, sent", "agent: ok", "turn over", "exit"].map(String::from), "{engine}");
            let mut now = c.record();
            assert_eq!(now.as_object_mut().unwrap().remove("own_run"), Some(json!(false)), "the end of its process, as ever");
            assert_eq!(now, was);
            let shown = serde_json::to_value(c.s.info()).unwrap();
            assert!(!["engine", "engine_next", "engine_left"].iter().any(|k| shown.get(k).is_some_and(|v| !v.is_null())), "{shown}");
        }
    }

    // ---- the whole way, by the real start, with stand-ins for both command lines ----

    /// A stand-in for `codex app-server`: a thread lives in a file, one that is not there does not open; an answer repeats the words it is to, a
    /// moment later, as a model would. What it does besides the test writes into `codex.does`: `no thread` — it begins none, `fail` — a turn breaks
    /// off.
    const FAKE_CODEX: &str = r#"
import json, os, sys, time, uuid
home = os.environ.get("FAKE_HOME", "")
if not os.path.exists(os.path.join(home, ".fake-test-home")) or not os.path.realpath(os.environ.get("CODEX_HOME", "")).startswith(os.path.realpath(home) + os.sep): sys.exit(3)
out = lambda v: print(json.dumps(v), flush=True)
kept = os.path.join(home, "codex.threads")
def read(f): return open(f).read() if os.path.exists(f) else ""
for l in sys.stdin:
    v = json.loads(l)
    i, m, p, does = v.get("id"), v.get("method"), v.get("params") or {}, read(os.path.join(home, "codex.does"))
    if i is None: continue
    if m == "thread/start" and does == "no thread": out({"id": i, "error": {"code": -32000, "message": "not signed in"}}); continue
    if m == "thread/resume" and p["threadId"] not in read(kept): out({"id": i, "error": {"code": -32600, "message": "no rollout found for thread id " + p["threadId"]}}); continue
    t = p.get("threadId") or str(uuid.uuid4())
    if m == "thread/start": open(kept, "a").write(t + "\n")
    out({"id": i, "result": {"data": [], "thread": {"id": t, "model": "gpt-6-sol"}, "turn": {"id": "tu-1"}}})
    if m != "turn/start": continue
    time.sleep(0.2)
    if does == "fail": out({"method": "turn/completed", "params": {"turn": {"id": "tu-1", "error": {"message": "stream disconnected"}}}}); continue
    out({"method": "item/completed", "params": {"item": {"type": "agentMessage", "id": "m1", "text": "Codex: " + p["input"][-1]["text"]}}})
    out({"method": "turn/completed", "params": {"turn": {"id": "tu-1"}}})
"#;

    impl Chat {
        /// A chat whose engines are started as they are in a workspace — by a login shell, with their arguments and the sign-in's environment —, both
        /// their CLIs stand-ins of this home (session.rs `FAKE_CLAUDE`, `FAKE_CODEX`). `claude.does`, `codex.does`: `hang` — the CLI says nothing
        /// from its start on, `refuse` — it ends there.
        async fn on_fakes(agent: &str, events: Vec<Value>) -> Self {
            use std::os::unix::fs::PermissionsExt;
            bots::cli_knows_its_flags().await;
            let c = Self::new(agent, json!({ "provider_session_id": null, "model": if agent == "claude" { "claude-haiku-4-5" } else { "gpt-6-sol" } }), events);
            c.s.set_stand_in(None);
            let (r, bin) = (c.root.display(), c.root.join("bin"));
            for d in ["bin", ".claude", ".codex"] { std::fs::create_dir_all(c.root.join(d)).unwrap(); }
            std::fs::write(c.root.join(".fake-test-home"), "").unwrap();
            for (cli, py) in [("claude", crate::session::FAKE_CLAUDE), ("codex", FAKE_CODEX)] {
                std::fs::write(bin.join(format!("{cli}.py")), py).unwrap();
                // (what it is to do is read before it says it is there: a test may change it then)
                let hangs = format!("does=$(cat '{r}/{cli}.does' 2>/dev/null)\necho \"{cli} $$\" >> '{r}/procs'\n[ \"$does\" = hang ] && exec sleep 600\n[ \"$does\" = refuse ] && exit 1");
                let runs = format!("exec < <(tee -a '{r}/given.{cli}')\nexec python3 -I '{r}/bin/{cli}.py' \"$@\"");
                std::fs::write(bin.join(cli), format!("#!/bin/bash\n{hangs}\n{runs}\n")).unwrap();
                std::fs::set_permissions(bin.join(cli), std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            c.s.meta.lock().unwrap().env = serde_json::from_value(c.sign_in(agent)).unwrap();
            c.s.save_meta();
            c
        }
        fn sign_in(&self, engine: &str) -> Value {
            let mut v = json!({ "FAKE_HOME": self.root, "PATH": format!("{}/bin:/usr/local/bin:/usr/bin:/bin", self.root.display()) });
            v[if engine == "claude" { "CLAUDE_CONFIG_DIR" } else { "CODEX_HOME" }] = json!(self.root.join(format!(".{engine}")));
            v
        }
        async fn onto(&self, engine: &str) -> Value { self.choose(json!({ "agent": engine, "account": "", "env": self.sign_in(engine), "unset": ["OPENAI_BASE_URL", "OPENAI_API_KEY"] })).await.unwrap() }
        fn does(&self, cli: &str, what: &str) { std::fs::write(self.root.join(format!("{cli}.does")), what).unwrap(); }
        /// The chat is at rest with nothing to hand over, after so many turns.
        async fn rests(&self, turns: usize) {
            for _ in 0..6000 { if self.feed().iter().filter(|l| l.starts_with("turn ")).count() == turns && self.s.status() == Status::Idle && self.settled() { return } tokio::time::sleep(Duration::from_millis(5)).await; }
            panic!("not in 30 s: {turns} turns; the feed: {:#?}", self.feed());
        }
        /// The talk the engine was told with its last message, and that message.
        fn told(&self, engine: &str) -> (String, String) {
            let b = self.given(engine).pop().unwrap();
            (b[0].split_once(&format!("\n{}\n", crate::retell::FENCE)).and_then(|(_, t)| t.strip_suffix("\n>>>")).unwrap_or("").to_string(), b.last().unwrap().clone())
        }
        /// How Claude Code was started, each time: whether its conversation was to be a new one, and its id.
        fn claude_starts(&self) -> Vec<(String, String)> {
            let log = std::fs::read_to_string(self.root.join("starts.log")).unwrap_or_default();
            log.lines().filter_map(|l| { let w: Vec<&str> = l.split(' ').collect(); let at = w.iter().position(|a| ["--resume", "--session-id"].contains(a))?; Some((w[at].to_string(), w[at + 1].to_string())) }).collect()
        }
    }

    /// The whole way of a chat: Claude Code, then Codex with a message that waited, whose first turn breaks off and whose second is accepted, then
    /// Claude Code again. The feed line by line, the record, the file of the queue, the money, and what each engine was given, word for word.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_whole_way_from_claude_code_to_codex_and_back() {
        let c = Chat::on_fakes("claude", vec![]).await;
        c.s.spawn(false).await.unwrap();
        for (i, t) in ["Make the export", "Check the links"].iter().enumerate() { c.rests(i).await; c.say(t).await; }
        c.rests(2).await;
        let first = c.claude_starts()[0].1.clone();
        // a message waits: the choice alone takes the chat over
        c.does("codex", "fail");
        c.s.queue_push(json!([{ "type": "text", "text": "Now the mail" }]));
        assert_eq!(c.onto("codex").await["switched"], "message");
        c.rests(3).await;
        let talk = "Owner: Make the export\nAgent: Make the export\nOwner: Check the links\nAgent: Make the export; Check the links";
        assert_eq!(c.told("codex"), (talk.to_string(), "Now the mail".to_string()));
        let r = c.record();
        assert_eq!((&r["engine"]["owed"], &r["engine"]["left"]["cost_total"], r["account"].as_str(), c.s.queue_len()), (&json!({ "why": "engine", "from": "claude" }), &json!(0.02), Some(""), 0));
        c.does("codex", "");
        c.say("Once more").await;
        c.rests(4).await;
        let failed = format!("{talk}\nOwner: Now the mail\n[this turn failed]");
        assert_eq!(c.told("codex"), (failed.clone(), "Once more".to_string()));
        let r = c.record();
        let thread = r["provider_session_id"].clone();
        assert_eq!((r["agent"].as_str(), r["model"].as_str(), &r["engine"]), (Some("codex"), Some("gpt-6-sol"), &json!({ "past": [{ "agent": "claude", "id": first }] })));
        assert!((c.s.info().usage.cost_usd - 0.02).abs() < 1e-9);
        c.say("Thank you").await;
        c.rests(5).await;
        assert_eq!(c.given("codex").pop().unwrap(), ["Thank you"], "it remembers by itself now");
        // … and back: Codex has answered, so it is a move as any other — another conversation of Claude Code, told all that was said
        c.onto("claude").await;
        c.say("Sum it up").await;
        c.rests(6).await;
        assert_eq!(c.told("claude"), (format!("{failed}\nOwner: Once more\nAgent: Codex: Once more\nOwner: Thank you\nAgent: Codex: Thank you"), "Sum it up".to_string()));
        let second = c.claude_starts()[1].clone();
        assert!(c.claude_starts().len() == 2 && second.0 == "--session-id" && second.1 != first && c.record()["provider_session_id"] == second.1.as_str());
        assert_eq!((c.record()["engine"].clone(), c.queue().len(), c.running()), (json!({ "past": [{ "agent": "claude", "id": first }, { "agent": "codex", "id": thread }] }), 0, vec!["claude".to_string()]));
        // the money: two turns of the first conversation, one of the second, whose own count began at nothing; Codex names no price
        assert!((c.s.info().usage.cost_usd - 0.03).abs() < 1e-9 && (c.s.last_total() - 0.01).abs() < 1e-9, "{:?}", c.s.info().usage);
        assert_eq!(c.killed().s.info().usage.cost_usd, c.s.info().usage.cost_usd, "and counted anew from the feed");
        // every reader of the feed knows the line of a change: the export, the edit of a message
        let mut md = Vec::new();
        c.s.export_md_to(&mut |b| { md.extend(b); true }).unwrap();
        let md = String::from_utf8(md).unwrap();
        assert_eq!((md.matches("--- Claude Code → Codex, ").count(), md.matches("--- Codex → Claude Code, ").count()), (1, 1), "{md}");
        let asked = |t: &str| naive(c.s.dir()).iter().find(|e| e["kind"] == "user" && e["content"][0]["text"] == t).unwrap()["seq"].as_u64().unwrap();
        for t in ["Make the export", "Thank you"] {
            let why = c.s.edit(asked(t), json!("x")).await.unwrap_err().to_string();
            assert_eq!(why, "this message is from before the change to Claude Code: an edit would change the history of the former engine — nothing was changed", "{t}");
        }
        // (an engine as quick as these may have answered before the feed has the message out of the queue)
        let (out, feed): (Vec<String>, Vec<String>) = c.feed().into_iter().partition(|l| l == "out of the queue, sent");
        assert_eq!((out.len(), feed), (2, [
            "start of claude", "owner: Make the export", "agent: Make the export", "turn over", "owner: Check the links", "agent: Make the export; Check the links", "turn over",
            "queued: Now the mail", "exit", "divider: The chat moved from Claude Code to Codex: it will get a recap", "start of codex", "the talk is told to codex", "owner: Now the mail", "provider_error: stream disconnected", "turn failed",
            "the talk is told to codex", "owner: Once more", "agent: Codex: Once more", "turn over", "owner: Thank you", "agent: Codex: Thank you", "turn over",
            "queued: Sum it up", "exit", "divider: The chat moved from Codex to Claude Code: it will get a recap", "start of claude", "the talk is told to claude", "owner: Sum it up", "agent: Sum it up", "turn over"].map(String::from).to_vec()));
    }

    /// Codex does not start here — it is not signed in —: the message stays in the queue, the feed says why and how to go back, once, however often
    /// the chat is started after that. The chat does not go back by itself, and takes no message until somebody starts it. Claude Code chosen again:
    /// what waited goes to it at once, to its own conversation, which is told nothing for it has missed nothing, and its money counts on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_engine_that_does_not_start_leaves_the_message_and_the_way_back() {
        let c = Chat::on_fakes("claude", vec![]).await;
        c.s.spawn(false).await.unwrap();
        c.say("one").await;
        c.rests(1).await;
        c.does("codex", "refuse");
        c.onto("codex").await;
        let start = c.s.last_seq();
        c.say("go on").await;
        until("it is said", || !c.notes().is_empty()).await;
        assert!(c.s.hands_free().await && !c.s.alive());
        let note = c.notes().remove(0);
        assert!(note.starts_with("Codex did not start: ") && note.ends_with(". The message waits in the queue. Choose Claude Code — the chat goes back to it without a recap"), "{note}");
        let r = c.record();
        assert_eq!((r["agent"].as_str(), &r["engine"]["moving"]["failed"], &r["engine"]["owed"]["why"], c.queue()), (Some("codex"), &json!(true), &json!("engine"), vec!["go on".to_string()]));
        assert_eq!(serde_json::to_value(c.s.info()).unwrap()["engine_left"], json!({ "agent": "claude", "model": "claude-haiku-4-5", "account": null }));
        assert_eq!(c.s.prompt(json!("more")).await.unwrap_err().to_string(), "the chat is not running — resume it", "as any chat that does not run");
        for _ in 0..2 {
            let _ = c.m.create(CreateOpts { resume: Some(c.s.id()), ..Default::default() }).await;
            until("refused again", || !c.s.alive()).await;
            assert!(c.s.hands_free().await);
        }
        assert_eq!((c.notes().len(), c.dividers().len(), c.queue(), c.running().len()), (1, 1, vec!["go on".to_string()], 0));
        // … and the tries themselves are no news: one error at most, and the ends of the processes after the first are not shown
        let feed = naive(c.s.dir());
        assert!(feed.iter().filter(|e| e["kind"] == "error").count() <= 1);
        assert_eq!(feed.iter().filter(|e| e["kind"] == "exit").map(|e| e["quiet"] == true).collect::<Vec<_>>(), [false, false, true, true], "Claude Code's, the first of Codex's");
        // an adapter started anew tries it once more, and says no more than that
        let again = c.killed();
        again.s.set_stand_in(None);
        assert_eq!(again.m.resume_live().await, 1);
        until("refused again", || !again.s.alive()).await;
        assert!(again.s.hands_free().await && again.notes().len() == 1 && again.dividers().len() == 1);

        let said = c.choose(json!({ "agent": "claude" })).await.unwrap();
        assert_eq!((&said["back"], &said["engine_next"]["waits"]), (&json!(true), &Value::Null));
        c.rests(2).await;
        assert_eq!(c.given("claude"), [["one"], ["go on"]], "nothing in front of it");
        let starts = c.claude_starts();
        assert_eq!((starts.len(), starts[1].0.as_str(), &starts[1].1, c.record().get("engine"), c.running()), (2, "--resume", &starts[0].1, None, vec!["claude".to_string()]));
        assert_eq!((c.dividers()[1]["cost_from"].as_f64(), c.s.info().usage.cost_usd), (Some(0.01), 0.02));
        let feed: Vec<String> = c.feed_from(start).into_iter().filter(|l| !l.starts_with("error: ") && l != "out of the queue, sent").collect();
        assert_eq!(feed.iter().filter(|l| l.starts_with("note: ") || *l == "exit" || *l == "start of codex").count(), 1 + 4 + 3, "{feed:#?}");
        assert_eq!(feed[..4], ["queued: go on", "exit", "divider: The chat moved from Claude Code to Codex: it will get a recap", "start of codex"]);
        assert_eq!(feed[feed.len() - 6..], ["exit", "divider: The chat went back from Codex to Claude Code: it goes on from where it stopped", "start of claude, its conversation goes on", "owner: go on", "agent: one; go on", "turn over"]);
    }

    /// The owner stops the chat in the middle of a turn and puts a message into its queue at once, while its process is still on its way out: the turn that
    /// was cut holds nobody, and the message takes the chat to the engine chosen.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_word_said_while_a_stopped_process_goes_is_not_lost() {
        for _ in 0..3 {
            let c = Chat::new("claude", json!({}), talk());
            c.s.set_stand_in(Some((&stand_in(&c.root, "trap 'sleep 0.4; exit 0' TERM;"), 0)));
            let c = c.up().await;
            c.say("one").await;
            c.hears("claude", &["one"]).await;
            c.to("codex").await;
            c.s.stop().unwrap();
            // (put into the queue, and the chat asked to go on: main.rs `session_queue`)
            c.s.queue_push(json!([{ "type": "text", "text": "go on" }]));
            assert_eq!((c.s.alive(), c.s.stopping(), waits(&c.s)), (true, true, Some("turn")));
            go(&c.s, true);
            c.hears("codex", &["go on"]).await;
            assert_eq!((agent_of(&c.s).as_str(), c.dividers().len()), ("codex", 1));
        }
    }

    /// It is told of every engine, however it fails: Claude Code, which ends at its start and says nothing to us; Codex, which runs and begins no
    /// thread — its process does not live on beside the one the chat goes back to.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn every_way_of_not_starting_is_told_with_the_way_back() {
        for (from, to, does, why) in [("codex", "claude", "refuse", "the process ended while starting (code 1)"), ("claude", "codex", "no thread", "codex thread/start: not signed in")] {
            let c = Chat::on_fakes(from, talk()).await;
            c.does(to, does);
            c.onto(to).await;
            c.say("go on").await;
            until("it is said", || !c.notes().is_empty()).await;
            assert_eq!(c.notes(), [format!("{} did not start: {why}. The message waits in the queue. Choose {} — the chat goes back to it without a recap", title(to), title(from))]);
            c.onto(from).await;
            c.rests(3).await;
            assert_eq!((c.running(), c.dividers().len(), c.notes().len(), c.queue().iter().all(|q| q.starts_with("handed: "))), (vec![from.to_string()], 2, 1, true));
        }
    }

    /// Claude Code hangs before it has answered its start: nothing has been said to it, and the chat leaves it at once. The new engine — Claude Code,
    /// this time — hangs too, and the adapter goes: the next one starts it under the id it was to have, with nothing said of a record that is gone,
    /// and the talk still goes before the message. So it does when that process ended by itself.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_engine_that_hangs_at_its_start_holds_nobody_and_its_conversation_begins_once() {
        let c = Chat::on_fakes("claude", talk()).await;
        c.does("claude", "hang");
        c.s.spawn(false).await.unwrap();
        until("it hangs", || c.running() == ["claude"]).await;
        assert_eq!((c.s.status(), c.onto("codex").await["engine_next"]["waits"].clone()), (Status::Starting, Value::Null));
        let asked = std::time::Instant::now();
        c.say("one").await;
        c.rests(3).await;
        assert!(asked.elapsed() < Duration::from_secs(20) && c.running() == ["codex"] && c.told("codex").0.ends_with("Agent: The links are intact"));

        c.onto("claude").await;
        c.say("two").await;
        until("it hangs", || c.running() == ["claude"] && c.s.status() == Status::Starting).await;
        let id = c.record()["provider_session_id"].clone();
        assert!(c.record()["engine"]["moving"].is_object() && c.queue() == ["two"]);
        let mut again = c.killed();
        again.s.set_stand_in(None);
        c.does("claude", "");
        assert_eq!(again.m.resume_live().await, 1);
        again.rests(4).await;
        // (its CLIs are of the first home)
        let mine = std::mem::replace(&mut again.root, c.root.clone());
        let ((told, last), starts, feed) = (again.told("claude"), again.claude_starts(), again.feed());
        again.root = mine;
        assert!(told.ends_with("Owner: one\nAgent: Codex: one") && last == "two", "{told}");
        assert_eq!((starts, id.as_str()), (vec![("--session-id".to_string(), id.as_str().unwrap().to_string())], again.record()["provider_session_id"].as_str()));
        assert_eq!((feed.iter().filter(|l| l.starts_with("divider: ")).count(), feed.iter().any(|l| l.starts_with("thread_restarted")), again.record()["engine"].get("owed")), (2, false, None), "{feed:#?}");
        // Codex hangs, and its start is cut short for the chat to leave: that is no failure to tell
        let c = Chat::on_fakes("codex", talk()).await;
        c.does("codex", "hang");
        c.s.spawn(false).await.unwrap();
        until("it hangs", || c.running() == ["codex"]).await;
        c.onto("claude").await;
        c.say("one").await;
        c.rests(3).await;
        assert!(!c.feed().iter().any(|l| l.starts_with("error: ") || l.starts_with("note: ")) && c.running() == ["claude"], "{:#?}", c.feed());
    }
}
