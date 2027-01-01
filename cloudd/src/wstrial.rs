//! A trial of a mode of the workspace network: `cloudd ws-net enforce --for 15m` puts the mode in force at once, and the core
//! goes back to the one of before by itself when the time is up and nobody has said `cloudd ws-net keep`.
//!
//! **What decides is a record in the store** (`KV_TRIAL`): the mode, the mode of before, how long, until when. The commands
//! write it, the running core looks at it every `LOOK`; whoever builds a table asks `WsNetState::mode`, which measures the
//! record by the clocks at that moment — so the time is up when it is up, whether or not the look came: the pass of every
//! 15 seconds alone would end the trial too. A core that starts in the middle takes the trial up again, one that starts
//! after it starts in the mode of before.
//!
//! **Two clocks.** The end is a time of the wall clock, which survives a reboot but can be moved; how much of the trial is
//! over is counted by the uptime of the boot it was last seen in, which cannot. Whichever says "over" first is right. After a
//! reboot the time between is taken from the wall — `SEEN_EVERY` at least, the most that was not written down yet; when the
//! wall stands before the moment the trial was last seen, nobody can tell how long it has been: the trial is over.
//!
//! **A changed setting is newer than a trial.** When a core starts with another mode in its environment than the one the
//! trial is to go back to, somebody has edited the file since: that mode holds, and the trial is over.
//!
//! **A core that is stopped** cannot take a table back, so a stop in the middle of a trial (`systemctl stop`, a restart, an
//! update) puts the mode of before in the kernel first; the start that follows takes the trial up again. A core that was
//! killed is started again by systemd within seconds, and a reboot leaves no table at all.

use crate::config::WsNetMode;
use crate::model::WsNetTrial;
use crate::service::Service;
use crate::store::Store;
use crate::wsnet::WsNetState;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const KV_TRIAL: &str = "ws_net.trial";
/// What the running core holds (`Held`): the commands read from it what became of what they asked.
pub const KV_HELD: &str = "ws_net.held";
/// How often the running core looks at the record.
pub const LOOK: Duration = Duration::from_secs(1);
/// How often it writes down how much of the trial is over (seconds): what a reboot needs, together with the wall clock.
const SEEN_EVERY: i64 = 15;
/// The shortest and the longest trial, seconds.
pub const SHORTEST: i64 = 60;
pub const LONGEST: i64 = 24 * 3600;
/// How long a command waits for the running core to take what it asked, and then for the table to be in the kernel.
const TAKEN_WAIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });
const TABLE_WAIT: Duration = Duration::from_secs(if cfg!(test) { 10 } else { 45 });
/// How long a stop waits for the table of the mode of before, and then for our table to be taken away instead.
const STOP_WAIT: Duration = Duration::from_secs(10);

/// The clocks at one moment: the wall (unix seconds), and which boot this is with the seconds since it began.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Now {
    pub wall: i64,
    pub boot: String,
    pub up: i64,
}

impl Now {
    /// From `/proc/sys/kernel/random/boot_id` and `/proc/uptime`; without them the wall clock is alone.
    pub fn of(wall: i64, boot: Option<String>, uptime: Option<String>) -> Self {
        let up = uptime.as_deref().and_then(|t| t.split(['.', ' ']).next()).and_then(|s| s.trim().parse().ok());
        match (boot.map(|b| b.trim().to_string()).filter(|b| !b.is_empty()), up) {
            (Some(boot), Some(up)) => Now { wall, boot, up },
            _ => Now { wall, ..Default::default() },
        }
    }
}

/// One trial, as it is in the store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trial {
    pub id: String,
    pub mode: WsNetMode,
    /// What the core goes back to.
    pub before: WsNetMode,
    /// How long it was asked for, seconds; when it began and when it ends by the wall clock.
    pub secs: i64,
    pub began: i64,
    pub until: i64,
    /// Seconds that were over at `seen`.
    pub spent: i64,
    pub seen: Now,
    /// `cloudd ws-net keep` has written the mode into the file of the environment: the running core has it for its own now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept: bool,
}

impl Trial {
    pub fn new(mode: WsNetMode, before: WsNetMode, secs: i64, now: Now) -> Self {
        Trial { id: uuid::Uuid::new_v4().simple().to_string(), mode, before, secs, began: now.wall, until: now.wall + secs, spent: 0, seen: now, kept: false }
    }
    /// The record in the store; None — there is none, or it does not read.
    pub fn stored(store: &Store) -> Option<Self> { store.get_kv(KV_TRIAL).ok().flatten().and_then(|v| serde_json::from_value(v).ok()) }

    /// Seconds that are over at `now`; None — it cannot be told.
    fn spent_at(&self, now: &Now) -> Option<i64> {
        let same_boot = !now.boot.is_empty() && now.boot == self.seen.boot;
        let since = if same_boot { now.up - self.seen.up } else { now.wall - self.seen.wall };
        (since >= 0).then_some(self.spent + if same_boot { since } else { since.max(SEEN_EVERY) })
    }
    /// Seconds left at `now`: by the clock that says fewer; 0 — it is over.
    pub fn left(&self, now: &Now) -> i64 {
        let by_run = self.spent_at(now).map_or(0, |s| self.secs - s);
        by_run.min(self.until - now.wall).max(0)
    }
    /// When it ends by the wall clock as that stands now: the time that was written, unless the clock has been moved since.
    fn ends(&self, wall: i64, left: i64) -> i64 { if (wall + left - self.until).abs() <= 2 { self.until } else { wall + left } }
    /// The same trial with what is over by `now` written down.
    fn seen_at(&self, now: &Now) -> Self { Trial { spent: self.spent_at(now).unwrap_or(self.secs), seen: now.clone(), ..self.clone() } }
}

/// The mode the running core holds, for the commands and for "since when".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub mode: WsNetMode,
    /// The mode outside a trial the core runs with.
    pub base: WsNetMode,
    /// Since when (unix seconds). `exact` false — an older core held it already: at least since then.
    pub since: i64,
    pub exact: bool,
    /// The trial it belongs to.
    #[serde(default)]
    pub trial: Option<String>,
    /// Whether the table of this mode has been put since; `error` — why not.
    #[serde(default)]
    pub put: bool,
    #[serde(default)]
    pub error: Option<String>,
    /// The core was stopped in the middle of the trial and has put the table of `mode` for as long as it is away.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
}

impl Held {
    pub fn stored(store: &Store) -> Option<Self> { store.get_kv(KV_HELD).ok().flatten().and_then(|v| serde_json::from_value(v).ok()) }
    /// For the view: when it is known exactly.
    pub fn said(&self) -> Option<String> { self.exact.then(|| crate::login_api::rfc3339(self.since)).flatten() }
}

impl WsNetState {
    /// The trial that runs, as the interface is told of it.
    pub fn trial_view(&self) -> Option<WsNetTrial> {
        if self.firewall_off() { return None }
        let (t, left) = self.trial().filter(|(_, left)| *left > 0)?;
        Some(WsNetTrial { until: crate::login_api::rfc3339(t.ends(self.host().now().wall, left))?, then: t.before.as_str().into() })
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The running core

impl Service {
    /// What the store says of the trial, into this process; the record that was followed. Changes nothing in the store; when it
    /// does not read, what is known goes on — and ends by its clocks. A record that was `kept` before this process read its
    /// environment says nothing new: the file has it.
    pub(crate) fn ws_net_trial_follow(&self) -> Option<Trial> {
        let Ok(rec) = self.store.get_kv(KV_TRIAL) else { return None };
        let rec = rec.and_then(|v| serde_json::from_value::<Trial>(v).ok());
        if let Some(t) = rec.as_ref().filter(|t| t.kept && self.wsnet.kept_before() != Some(t.id.clone())) { self.wsnet.set_base(t.mode, "CLOUDD_WS_NET"); }
        // the core was stopped in the middle: until it is there again no command puts the table of the trial — nobody would take it back
        let away = !self.wsnet.is_core() && Held::stored(&self.store).is_some_and(|h| h.stopped);
        self.wsnet.set_trial(rec.clone().filter(|t| !t.kept && !away && t.before == self.wsnet.base().0));
        rec
    }

    /// Once, at the core's start: since when it holds its mode, and a trial that went on while the core was away.
    pub(crate) async fn ws_net_trial_start(&self) {
        self.wsnet.set_core();
        let now = self.wsnet.host().now();
        // `keep` was said when this process had been given its environment and had not read the store yet: the file has the mode
        // then, and the environment the one of before. (Another mode in the file as well is the owner's own later word.)
        if let Some(t) = Trial::stored(&self.store).filter(|t| t.kept && t.mode != self.wsnet.base().0) {
            let file = std::fs::read_to_string(&self.cfg.env_file).unwrap_or_default();
            if crate::config::env_file_values(&file).into_iter().any(|(k, v)| k == "CLOUDD_WS_NET" && WsNetMode::parse(&v) == Some(t.mode)) { self.wsnet.set_base(t.mode, "CLOUDD_WS_NET"); }
        }
        // what is over is written down in this boot's own time at once: from here on the uptime counts it
        if let Some(t) = Trial::stored(&self.store).filter(|t| t.left(&now) > 0) { self.trial_seen(&t, &now); }
        self.ws_net_trial_follow();
        let (mode, was) = (self.wsnet.effective(), Held::stored(&self.store));
        // no record: a core of an earlier version may have held this mode for long
        let held = match was {
            Some(h) if h.mode == mode => Held { base: self.wsnet.base().0, trial: self.trial_id(), stopped: false, ..h },
            Some(_) => self.held_now(mode, now.wall, true),
            None => self.held_now(mode, now.wall, false),
        };
        self.ws_net_hold(held);
        if let Some((t, left)) = self.wsnet.trial().filter(|(_, l)| *l > 0) { tracing::info!("workspace network: the trial of the mode {} goes on, {} left, then {}", t.mode.as_str(), span(left), t.before.as_str()); }
    }

    /// One look, every `LOOK`: when what holds by now is not what was held — a trial has begun, or it is over, or was kept —
    /// a pass is made at once, whatever the kernel was seen to have (`back` puts a table past this process); then the record
    /// of a trial that is over is put away — the one this look has followed: `keep` may come at any moment of it.
    pub(crate) async fn ws_net_trial_look(&self) {
        // the stop has its own word (`ws_net_stop`)
        if self.wsnet.stopping() { return }
        let rec = self.ws_net_trial_follow();
        let now = self.wsnet.host().now();
        let mode = self.wsnet.effective();
        let id = self.trial_id();
        let held = self.wsnet.held();
        let same = held.as_ref().is_some_and(|h| h.mode == mode && h.trial == id && h.base == self.wsnet.base().0);
        if !same {
            // the same mode, kept or tried for longer, has held since it began
            let (since, exact) = held.as_ref().filter(|h| h.mode == mode).map_or((now.wall, true), |h| (h.since, h.exact));
            if let Some((t, _)) = self.wsnet.trial().filter(|_| id.is_some() && held.as_ref().and_then(|h| h.trial.clone()) != id) {
                let _ = self.store.event("perimeter", "ws-net", &t!("workspace network: a trial of the mode {} for {} — until {}, then {}", t.mode.as_str(), span(t.secs), at(t.until), t.before.as_str()));
            }
            self.ws_net_hold(self.held_now(mode, since, exact));
            self.ws_net_put_mode(mode).await;
        } else if let Some(h) = held { self.ws_net_hold(h); }
        if let Some(t) = rec { self.ws_net_trial_put_away(t, &now); }
    }

    fn trial_id(&self) -> Option<String> { self.wsnet.trial().filter(|(_, left)| *left > 0 && !self.wsnet.firewall_off()).map(|(t, _)| t.id) }
    fn held_now(&self, mode: WsNetMode, since: i64, exact: bool) -> Held { Held { mode, base: self.wsnet.base().0, since, exact, trial: self.trial_id(), put: false, error: None, stopped: false } }

    /// Known here and, for the commands, in the store: one the store has not taken is written at every look until it does.
    fn ws_net_hold(&self, h: Held) {
        let (same, stored) = (self.wsnet.held().as_ref() == Some(&h), self.wsnet.held_stored());
        if same && stored { return }
        self.wsnet.set_held(h.clone());
        let put = serde_json::to_value(&h).map_err(Into::into).and_then(|v| self.store.put_kv(KV_HELD, &v));
        self.wsnet.set_held_stored(put.is_ok());
        if let Err(e) = put { if !same { tracing::warn!("workspace network: the mode was not written to the storage: {e:#}"); } }
    }

    /// The table of a mode that has just begun to hold. When that of the mode of before does not go in and that mode refuses
    /// nothing, our table is taken away instead: the refusals of a trial must not outlive it. (The pass of every 15 seconds
    /// goes on trying.)
    async fn ws_net_put_mode(&self, mode: WsNetMode) {
        let mut res = self.ensure_ws_net().await.map(|_| ());
        if res.is_err() && mode != WsNetMode::Enforce && self.remove_ws_net().await.is_ok() { res = Ok(()); }
        if let Err(e) = &res { tracing::error!("workspace network: the table of the mode {} is not in place: {e:#}", mode.as_str()); }
        self.ws_net_was_put(mode, res.err().map(|e| format!("{e:#}")));
    }

    /// What became of the table of `mode`, for the commands — unless another mode has begun to hold meanwhile: that one has
    /// its own answer.
    pub(crate) fn ws_net_was_put(&self, mode: WsNetMode, error: Option<String>) {
        if let Some(h) = self.wsnet.held().filter(|h| h.mode == mode) { self.ws_net_hold(Held { put: error.is_none(), error, ..h }); }
    }

    /// How much of a running trial is over, written down every `SEEN_EVERY`; the record of one that is over taken out of the
    /// store, with a line in the events — by whoever takes it out: `back` and `keep` say their own. `t` — the record as this
    /// look has followed it: one that has changed since stays where it is, for the next look.
    fn ws_net_trial_put_away(&self, t: Trial, now: &Now) {
        let (left, base) = (t.left(now), self.wsnet.base().0);
        if !t.kept && t.before == base && left > 0 {
            if now.wall - t.seen.wall >= SEEN_EVERY || now.wall < t.seen.wall || now.boot != t.seen.boot { self.trial_seen(&t, now); }
            return;
        }
        let Ok(v) = serde_json::to_value(&t) else { return };
        match self.ws_net_trial_written(self.store.delete_kv_if(KV_TRIAL, &v), "the record of the trial was not removed") {
            Some(true) if !t.kept => {
                let why = if t.before != base { t!("the setting CLOUDD_WS_NET has changed since then") } else { t!("the time is up") };
                let _ = self.store.event("perimeter", "ws-net", &t!("workspace network: the trial of the mode {} is over ({why}) — {} is in force", t.mode.as_str(), base.as_str()));
            }
            _ => {}
        }
    }

    /// `t` with what is over by `now`, in its place — unless a command has changed the record since it was read.
    fn trial_seen(&self, t: &Trial, now: &Now) {
        let r = self.store.update_kv(KV_TRIAL, |rec: &mut Option<Trial>| if rec.as_ref() == Some(t) { *rec = Some(t.seen_at(now)); });
        self.ws_net_trial_written(r, "the progress of the trial was not recorded");
    }

    /// What came of a write of the trial's record; that the store does not take it is said once, until it does — a look comes
    /// every second.
    fn ws_net_trial_written<T>(&self, r: Result<T>, what: &str) -> Option<T> {
        let before = self.wsnet.set_unwritten(r.is_err());
        r.map_err(|e| if !before { tracing::warn!("workspace network: {what}: {e:#}"); }).ok()
    }

    /// The core is being stopped. In a trial the mode of before goes into the kernel first: nobody else would take the
    /// table back. The record stays — a core that starts before the time is up takes the trial up again; until then `show`
    /// says what the kernel has.
    pub async fn ws_net_stop(&self) {
        if self.trial_id().is_none() { return }
        self.wsnet.set_stopping();
        let base = self.wsnet.base().0;
        tracing::info!("workspace network: the core is stopping in the middle of a trial — putting the table of the mode {} in place", base.as_str());
        let put = matches!(tokio::time::timeout(STOP_WAIT, self.ensure_ws_net()).await, Ok(Ok(_)))
            || base != WsNetMode::Enforce && matches!(tokio::time::timeout(STOP_WAIT, self.remove_ws_net()).await, Ok(Ok(_)));
        if put { self.ws_net_hold(Held { put, stopped: true, ..self.held_now(base, self.wsnet.host().now().wall, true) }); }
        else if base != WsNetMode::Enforce { tracing::error!("workspace network: the table of the trial is still in the kernel; to take it down: sudo cloudd ws-net remove"); }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The commands: they write into the store, the running core does what is asked

/// `2026-12-31 12:15:02 UTC`.
pub fn at(t: i64) -> String { crate::login_api::rfc3339(t).unwrap_or_default().replace('T', " ").replace('Z', " UTC") }

/// `45 s`, `14 min`, `1 h 5 min`.
pub fn span(secs: i64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match (h, m) { (0, 0) => t!("{s} s"), (0, _) if s > 0 && m < 5 => t!("{m} min {s} s"), (0, _) => t!("{m} min"), (_, 0) => t!("{h} h"), _ => t!("{h} h {m} min") }
}

/// Wait until the running core says `f` of what it holds. `wait` is counted in looks, not by a clock: a computer that stood
/// still for a moment did so for the core as well.
async fn wait_held(svc: &Service, wait: Duration, f: impl Fn(&Held) -> bool) -> Option<Held> {
    const EVERY: Duration = Duration::from_millis(200);
    for look in 0..=wait.as_millis() / EVERY.as_millis() {
        if look > 0 { tokio::time::sleep(EVERY).await; }
        if let Some(h) = Held::stored(&svc.store).filter(|h| f(h)) { return Some(h) }
    }
    None
}

/// `cloudd ws-net <mode> --for <time>`: the record, and what the running core made of it. A core that does not take it within
/// `TAKEN_WAIT` does not run (or is of an earlier version): the record is taken back — a trial nobody ends must not begin.
pub async fn begin(svc: &Service, mode: WsNetMode, secs: i64) -> Result<(Trial, Held)> {
    if !(SHORTEST..=LONGEST).contains(&secs) { bail!(said!("--for: from 1 minute to 24 hours, for example 15m, 2h, 1h30m")) }
    if svc.wsnet.firewall_off() { bail!(said!("CLOUDD_FIREWALL=off: the core puts no rules in place at all — there is nothing to try")) }
    svc.ws_net_trial_follow();
    let base = svc.wsnet.base().0;
    if let Some(h) = Held::stored(&svc.store).filter(|h| h.base != base) {
        bail!(said!("the environment file has the mode {}, and the running core was started with {}: restart the core (sudo systemctl restart cloudd) or put the line CLOUDD_WS_NET back, then try", base.as_str(), h.base.as_str()));
    }
    if mode == base { bail!(said!("the mode {} is set as it is — there is nothing to try{}", mode.as_str(), if svc.wsnet.trial().is_some_and(|(_, l)| l > 0) { said!("; to end the trial under way: sudo cloudd ws-net back") } else { Default::default() })) }
    let t = Trial::new(mode, base, secs, svc.wsnet.host().now());
    // in the place of the trial that runs, if one does — not of a `keep` the core has not taken over yet: only the record says it
    let was = svc.store.update_kv(KV_TRIAL, |rec: &mut Option<Trial>| match rec { Some(r) if r.kept => Err(r.mode), _ => Ok(rec.replace(t.clone())) }).context(said!("the trial has not begun: the storage did not take the write"))?;
    let was = match was { Ok(was) => was, Err(kept) => bail!(said!("the trial has not begun: the mode {} has just been kept (sudo cloudd ws-net keep) — see sudo cloudd ws-net show and try again", kept.as_str())) };
    if wait_held(svc, TAKEN_WAIT, |h| h.trial.as_deref() == Some(&t.id)).await.is_none() {
        // the record is as it was written — nobody has taken it: what stood there before it goes back in its place
        let (taken_back, mine) = svc.store.update_kv(KV_TRIAL, |rec: &mut Option<Trial>| { let same = rec.as_ref() == Some(&t); if same { *rec = was; } (same, rec.as_ref().is_some_and(|r| r.id == t.id)) })?;
        if taken_back { bail!(said!("the running core did not take the mode in {} s — the trial has not begun, everything is as it was. Check: systemctl status cloudd", TAKEN_WAIT.as_secs())) }
        if !mine { bail!(said!("another command has meanwhile replaced or ended the trial of the mode {} — see sudo cloudd ws-net show", mode.as_str())) }
    }
    match wait_held(svc, TABLE_WAIT, |h| h.trial.as_deref() == Some(&t.id) && (h.put || h.error.is_some())).await {
        Some(h) => Ok((t, h)),
        None => bail!(said!("the core has taken the trial, but the table is not in place yet: see sudo cloudd ws-net show; to end it now: sudo cloudd ws-net back")),
    }
}

/// `cloudd ws-net back`: the record is gone, and the table of the mode of before is put by this very process — so it is in
/// place also when no core runs. The trial that was ended and whether the running core follows.
///
/// The table does not wait for the store: a line of the events or the record itself that cannot be written does not leave the
/// trial's table standing. And one that was cut short between the record and the table is finished by the next.
pub async fn back(svc: &Service) -> Result<(Trial, bool)> {
    let taken = svc.store.update_kv(KV_TRIAL, |rec: &mut Option<Trial>| match rec { Some(t) if t.kept => Err(()), _ => Ok(rec.take()) });
    let t = match taken {
        Ok(Ok(Some(t))) => {
            let _ = svc.store.event("perimeter", "ws-net", &t!("workspace network: the trial of the mode {} was ended by the command back — {} again", t.mode.as_str(), t.before.as_str()));
            t
        }
        // no record, and no core that has put the trial away: the `back` before this one did not get to the table. (Not when the
        // file has another mode by now: a core that was started with it has not been able to write down what it holds.)
        Ok(Ok(None)) => match Held::stored(&svc.store).filter(|h| h.trial.is_some() && !h.stopped && h.base == svc.wsnet.base().0) {
            Some(h) => Trial::new(h.mode, h.base, 0, svc.wsnet.host().now()),
            None => bail!(said!("there is no trial: {} is in force", outside(svc).as_str())),
        },
        Ok(Err(())) => bail!(said!("there is no trial: {} is in force", outside(svc).as_str())),
        Err(e) => {
            let t = Trial::stored(&svc.store).filter(|t| !t.kept);
            let (before, until) = (t.as_ref().map_or(svc.wsnet.base().0, |t| t.before), t.map(|t| format!(" {}", at(t.until))).unwrap_or_default());
            put_outside(svc, before).await.with_context(|| said!("the core's storage did not take the write: {e:#}"))?;
            return Err(e.context(said!("the trial is not over: the core's storage did not take the write. This command put the table of the mode {} in place, but within 15 s the running core will bring back the table of the trial — and will end it by itself{until}. To end it now: sudo systemctl stop cloudd (stopping it puts the former mode in place) — or remove the cause and try again", before.as_str())));
        }
    };
    put_outside(svc, t.before).await?;
    Ok((t, wait_held(svc, TAKEN_WAIT, |h| h.trial.is_none()).await.is_some()))
}

/// The table of `before`, the mode outside the trial, whatever the store still says of one and the file by now; ours taken away
/// instead when that does not go in and the mode refuses nothing.
async fn put_outside(svc: &Service, before: WsNetMode) -> Result<()> {
    svc.wsnet.set_base(before, svc.wsnet.base().1);
    svc.wsnet.set_stopping();
    let put = svc.ensure_ws_net().await;
    if put.is_err() && before != WsNetMode::Enforce { svc.remove_ws_net().await.context(said!("the table of the trial was not taken down — try again: sudo cloudd ws-net back"))?; } else { put?; }
    Ok(())
}

/// The mode outside a trial, as far as a command can know: another `keep` may have changed it since this process read the file —
/// its record says so until the core has taken it over, then the core does.
fn outside(svc: &Service) -> WsNetMode {
    if let Some(t) = Trial::stored(&svc.store).filter(|t| t.kept) { return t.mode }
    Held::stored(&svc.store).filter(|h| h.trial.is_none()).map_or(svc.wsnet.base().0, |h| h.base)
}

/// `cloudd ws-net keep`: the mode into the file of the environment the service reads, then the trial is over. When the file
/// cannot be written nothing is kept and the trial goes on to its end. Returns the trial and the copy of the file.
///
/// One at a time: of two that write the file at once the second would find the trial kept by the first, take that for its end
/// — and put the file back.
pub async fn keep(svc: &Service) -> Result<(Trial, std::path::PathBuf)> {
    let file = &svc.cfg.env_file;
    let one = crate::setup::env_file_hold(file);
    let now = svc.wsnet.host().now();
    let Some(t) = Trial::stored(&svc.store).filter(|t| !t.kept && t.left(&now) > 0) else { bail!(said!("there is no trial — there is nothing to keep: {} is in force", outside(svc).as_str())) };
    let goes_on = |left: i64| t!("nothing was kept; the trial of the mode {} goes on for another {}, then {}", t.mode.as_str(), span(left), t.before.as_str());
    let _one = one.with_context(|| goes_on(t.left(&now)))?;
    let was = std::fs::read_to_string(file).with_context(|| goes_on(t.left(&now)))?;
    let copy = crate::setup::env_file_keep(file, "CLOUDD_WS_NET", t.mode.as_str(), "before-ws-net").with_context(|| goes_on(t.left(&now)))?;
    // the trial may have ended, or been ended, while the file was written: then the file goes back to what it was
    let kept = svc.store.update_kv(KV_TRIAL, |rec: &mut Option<Trial>| match rec {
        Some(r) if r.id == t.id && !r.kept && r.left(&svc.wsnet.host().now()) > 0 => { r.kept = true; true }
        _ => false,
    });
    if !matches!(kept, Ok(true)) {
        let like = std::fs::metadata(&copy).ok();
        crate::setup::replace_file(&std::fs::canonicalize(file)?, &was, like.as_ref()).with_context(|| said!("the environment file did not go back to what it was — bring it back from the copy {}", copy.display()))?;
        return match kept {
            Err(e) => Err(e.context(said!("{}; the environment file is as it was", goes_on(t.left(&svc.wsnet.host().now()))))),
            Ok(_) => Err(anyhow::anyhow!(said!("the trial ended before the file was written"))).with_context(|| said!("nothing was kept: {} is in force or soon will be; the environment file is as it was", t.before.as_str())),
        };
    }
    let _ = svc.store.event("perimeter", "ws-net", &t!("workspace network: the mode {} is kept — written to the environment file, the trial is over", t.mode.as_str()));
    Ok((t, copy))
}

/// The first lines of `cloudd ws-net show`: which mode holds, since when, and in a trial until when and what comes then.
/// `held` — what the running core has written down.
pub fn show_lines(st: &WsNetState, held: Option<&Held>) -> Vec<String> {
    let mode = st.effective();
    let since = held.filter(|h| h.mode == mode).map(|h| if h.exact { t!(" since {}", at(h.since)) } else { t!(" since {} at the latest", at(h.since)) }).unwrap_or_default();
    let mut out = Vec::new();
    let now = st.host().now().wall;
    match st.trial().filter(|(_, left)| *left > 0 && !st.firewall_off()) {
        Some((t, left)) if held.is_some_and(|h| h.stopped) => {
            let h = held.expect("asked just now");
            return vec![t!("mode: {} since {} — the core was stopped in the middle of a trial of the mode {}; if it starts before {}, it will go on with the trial", h.mode.as_str(), at(h.since), t.mode.as_str(), at(t.ends(now, left))), t!("to end the trial now: sudo cloudd ws-net back").into()]
        }
        Some((t, left)) => {
            out.push(t!("mode: {}{since} — a trial until {} ({} left), then {}", mode.as_str(), at(t.ends(now, left)), span(left), t.before.as_str()));
            out.push(t!("to keep it for good: sudo cloudd ws-net keep · to go back to the former one now: sudo cloudd ws-net back").into());
        }
        None => out.push(t!("mode: {}{since} (set by: {})", mode.as_str(), if st.firewall_off() { "CLOUDD_FIREWALL" } else { st.set_by() })),
    }
    match held {
        Some(h) if h.mode != mode => out.push(t!("the running core holds another mode: {} — if this does not pass in a few seconds, it is not working or was started with another environment file", h.mode.as_str())),
        Some(h) if h.error.is_some() => out.push(t!("the table of this mode is not in place: {}", h.error.as_deref().unwrap_or_default())),
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wsnet::tests::{fake_docker, setup, Sim};
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::sync::Arc;
    use WsNetMode::{Enforce, Off, Report};

    const T0: i64 = 1_798_000_000;
    const MIN: i64 = 60;

    fn now(wall: i64, boot: &str, up: i64) -> Now { Now { wall, boot: boot.into(), up } }
    /// `secs` after the beginning of the test, in the same boot, nobody having moved a clock.
    fn set(sim: &Sim, secs: i64) { *sim.clock.lock().unwrap() = Some(now(T0 + secs, "boot-1", 5000 + secs)); }

    /// A core over the state in `dir` whose environment says `mode`, on the host `sim` — as a start of the service makes it.
    fn core(dir: &Path, mode: WsNetMode, sim: &Arc<Sim>) -> Service {
        let mut s = crate::tests::test_service(dir, dir.join("incus.sock"));
        s.wsnet = Arc::new(WsNetState::load(&s.store, Some(mode), false));
        s.wsnet.set_host(sim.clone());
        s
    }
    /// The projects, a Docker, the host's clock at the beginning, and the first core with `mode`: it has started and put its
    /// table.
    async fn stand(dir: &Path, mode: WsNetMode) -> (Service, Arc<Sim>) {
        fake_docker(dir, None, None, None).await;
        let sim = setup(&crate::tests::test_service(dir, dir.join("incus.sock")));
        set(&sim, 0);
        let s = core(dir, mode, &sim);
        s.ws_net_trial_start().await;
        s.ensure_ws_net().await.unwrap();
        assert_eq!(sim.mode(), Some(mode).filter(|m| *m != Off));
        (s, sim)
    }
    /// The look of a running core, going on until it is dropped.
    struct Running(tokio::task::JoinHandle<()>);
    impl Drop for Running { fn drop(&mut self) { self.0.abort(); } }
    fn run(s: &Service) -> Running {
        let s = s.clone();
        Running(tokio::spawn(async move { loop { s.ws_net_trial_look().await; tokio::time::sleep(Duration::from_millis(20)).await; } }))
    }
    fn said(s: &Service) -> Vec<String> { s.store.recent_events(50).unwrap().into_iter().filter(|e| e.subject == "ws-net").map(|e| e.message).rev().collect() }
    fn why<T>(r: Result<T>) -> String { match r { Ok(_) => "went through".into(), Err(e) => format!("{e:#}") } }

    #[test]
    fn what_is_left_by_two_clocks() {
        let t = Trial::new(Enforce, Report, 15 * MIN, now(T0, "a", 100));
        assert_eq!((t.until, t.left(&now(T0, "a", 100)), t.left(&now(T0 + 600, "a", 700))), (T0 + 900, 900, 300));
        assert_eq!((t.left(&now(T0 + 899, "a", 999)), t.left(&now(T0 + 900, "a", 1000)), t.left(&now(T0 + 5000, "a", 5100))), (1, 0, 0));
        // the wall moved back an hour, a day, before the beginning: the uptime counts on
        for back in [3600, 86_400] { assert_eq!((t.left(&now(T0 + 600 - back, "a", 700)), t.left(&now(T0 + 900 - back, "a", 1000))), (300, 0)); }
        // the wall moved forward ends it early, never late
        assert_eq!((t.left(&now(T0 + 700, "a", 200)), t.left(&now(T0 + 3600, "a", 200))), (200, 0));
        // after a reboot: ten minutes were over and written down, the machine was away for two
        let s = t.seen_at(&now(T0 + 600, "a", 700));
        assert_eq!((s.spent, s.left(&now(T0 + 720, "b", 40)), s.left(&now(T0 + 900, "b", 220))), (600, 180, 0));
        // the clock came up a little behind the last look, or years: nobody can tell — over
        for wall in [T0 + 599, T0, 0] { assert_eq!(s.left(&now(wall, "b", 40)), 0, "{wall}"); }
        // it came up behind the truth but after the last look: not more than what was left by then, less what may not have been written down
        assert_eq!(s.left(&now(T0 + 601, "b", 40)), 300 - SEEN_EVERY);
        // no uptime to read: the wall alone, and a wall that goes back ends it
        let t = Trial::new(Enforce, Report, 900, now(T0, "", 0));
        assert_eq!((t.left(&now(T0 + 600, "", 0)), t.left(&now(T0 + 900, "", 0)), t.left(&now(T0 - 1, "", 0))), (300, 0, 0));
        // what the kernel says of itself
        assert_eq!(Now::of(7, Some("0a1b\n".into()), Some("4242.77 9000.10\n".into())), now(7, "0a1b", 4242));
        for (b, u) in [(None, Some("1.0 2.0")), (Some(" \n"), Some("1.0 2.0")), (Some("x"), Some("")), (Some("x"), None)] { assert_eq!(Now::of(7, b.map(str::to_string), u.map(str::to_string)), now(7, "", 0)); }
    }

    #[tokio::test]
    async fn a_trial_takes_the_mode_at_once_and_ends_by_itself() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        let cli = core(d.path(), Report, &sim);
        let (t, held) = begin(&cli, Enforce, 15 * MIN).await.unwrap();
        assert_eq!((t.before, t.until, held.put, held.error), (Report, T0 + 900, true, None));
        assert_eq!((sim.mode(), s.wsnet.mode(), s.wsnet.set_by()), (Some(Enforce), Enforce, "trial"));
        let v = s.ws_net_view();
        assert_eq!((v.mode.as_str(), v.set_by.as_str(), v.trial), ("enforce", "trial", Some(WsNetTrial { until: crate::login_api::rfc3339(T0 + 900).unwrap(), then: "report".into() })));
        assert_eq!(v.since, crate::login_api::rfc3339(T0));
        let alpha = s.store.get_project("alpha").unwrap().unwrap();
        assert_eq!((s.ws_net_project_view(&alpha, &[], &[]).mode, s.ws_net_project_view(&alpha, &[], &[]).trial_until), ("enforce".to_string(), crate::login_api::rfc3339(T0 + 900)));
        // `show`, from another process
        let lines = show_lines(&core(d.path(), Report, &sim).wsnet, Held::stored(&s.store).as_ref());
        assert_eq!(lines[0], format!("mode: enforce since {} — a trial until {} (15 min left), then report", at(T0), at(T0 + 900)));
        drop(running);
        // to the last second, then back
        set(&sim, 899);
        s.ws_net_trial_look().await;
        assert_eq!((sim.mode(), Trial::stored(&s.store).map(|t| t.spent)), (Some(Enforce), Some(899)), "how much is over is written down");
        set(&sim, 900);
        s.ws_net_trial_look().await;
        assert_eq!((sim.mode(), s.wsnet.mode(), s.wsnet.set_by(), Trial::stored(&s.store)), (Some(Report), Report, "CLOUDD_WS_NET", None));
        assert_eq!(said(&s), vec![
            format!("workspace network: a trial of the mode enforce for 15 min — until {}, then report", at(T0 + 900)),
            "workspace network: the trial of the mode enforce is over (the time is up) — report is in force".to_string(),
        ]);
        assert_eq!(show_lines(&s.wsnet, s.wsnet.held().as_ref()), vec![format!("mode: report since {} (set by: CLOUDD_WS_NET)", at(T0 + 900))]);
        assert_eq!((s.ws_net_view().trial, s.ws_net_project_view(&alpha, &[], &[]).trial_until), (None, None));
    }

    /// The table is taken back by whoever builds one next, also when nobody looks at the record any more.
    #[tokio::test]
    async fn the_pass_alone_ends_a_trial() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Off).await;
        s.store.put_kv(KV_TRIAL, &serde_json::to_value(Trial::new(Enforce, Off, 600, sim_now(&sim))).unwrap()).unwrap();
        s.ensure_ws_net().await.unwrap();
        assert_eq!(sim.mode(), Some(Enforce));
        // the store does not answer: what is known goes on, and ends
        set(&sim, 600);
        s.ensure_ws_net().await.unwrap();
        assert_eq!(sim.mode(), None);
    }
    fn sim_now(sim: &Sim) -> Now { sim.clock.lock().unwrap().clone().unwrap() }

    #[tokio::test]
    async fn the_clocks_moved_back_and_forward_in_the_middle() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 10 * MIN).await.unwrap();
        drop(running);
        let clocks = |wall: i64, up: i64| *sim.clock.lock().unwrap() = Some(now(T0 + wall, "boot-1", 5000 + up));
        // five minutes in, the clock goes back by an hour: five minutes are left, and the end is told by the clock as it stands
        clocks(-3300, 300);
        s.ws_net_trial_look().await;
        assert_eq!((sim.mode(), s.ws_net_view().trial.unwrap().until), (Some(Enforce), crate::login_api::rfc3339(T0 - 3000).unwrap()));
        clocks(-3001, 599);
        s.ws_net_trial_look().await;
        assert_eq!(sim.mode(), Some(Enforce));
        clocks(-3000, 600);
        s.ws_net_trial_look().await;
        assert_eq!((sim.mode(), Trial::stored(&s.store)), (Some(Report), None), "not a second longer than ten minutes");
        // the next one: the clock goes forward by a day after a minute
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 10 * MIN).await.unwrap();
        drop(running);
        clocks(86_400, 660);
        s.ws_net_trial_look().await;
        assert_eq!((sim.mode(), Trial::stored(&s.store)), (Some(Report), None), "earlier, never later");
    }

    #[tokio::test]
    async fn a_core_restarted_in_the_middle_takes_the_trial_up_and_one_after_its_end_does_not() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 15 * MIN).await.unwrap();
        drop(running);
        set(&sim, 300);
        let s2 = core(d.path(), Report, &sim);
        assert_eq!((s2.wsnet.mode(), s2.wsnet.base().0), (Enforce, Report), "before anything has run");
        s2.ensure_ws_net().await.unwrap();
        assert_eq!(sim.mode(), Some(Enforce), "the first pass does not take it back in between");
        s2.ws_net_trial_start().await;
        s2.ws_net_trial_look().await;
        assert_eq!((said(&s2).len(), s2.ws_net_view().since), (1, crate::login_api::rfc3339(T0)), "one trial, begun once");
        // the machine was rebooted: no table, another boot, two minutes away
        sim.reboot();
        *sim.clock.lock().unwrap() = Some(now(T0 + 420, "boot-2", 30));
        let s3 = core(d.path(), Report, &sim);
        s3.ws_net_trial_start().await;
        s3.ensure_ws_net().await.unwrap();
        assert_eq!((sim.mode(), s3.wsnet.trial().unwrap().1), (Some(Enforce), 480));
        // …and from there the clock of the wall is moved back again
        *sim.clock.lock().unwrap() = Some(now(T0, "boot-2", 30 + 480));
        s3.ws_net_trial_look().await;
        assert_eq!(sim.mode(), Some(Report));
        // one more, and the core is away when it ends
        let running = run(&s3);
        begin(&core(d.path(), Report, &sim), Enforce, 5 * MIN).await.unwrap();
        drop(running);
        assert_eq!(sim.mode(), Some(Enforce), "the core was killed: nobody took the table back");
        *sim.clock.lock().unwrap() = Some(now(T0 + 1000, "boot-2", 2000));
        let s4 = core(d.path(), Report, &sim);
        assert_eq!(s4.wsnet.mode(), Report);
        s4.ensure_ws_net().await.unwrap();
        assert_eq!(sim.mode(), Some(Report));
        s4.ws_net_trial_start().await;
        s4.ws_net_trial_look().await;
        assert_eq!(Trial::stored(&s4.store), None);
        assert_eq!(said(&s4).last().unwrap(), "workspace network: the trial of the mode enforce is over (the time is up) — report is in force");
    }

    #[tokio::test]
    async fn keep_writes_the_file_and_nothing_else_in_it() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let file = d.path().join("cloudd.env");
        let text = "# the installer\nCLOUDD_EDGE_HOST=box.example\r\nCLOUDOS_ADMIN_PASSWORD=\"p=1 # x\"\n  CLOUDD_WS_NET = report\n\n# CLOUDD_WS_NET=off\nCLOUDD_WS_NET=report\nlast=no newline";
        std::fs::write(&file, text).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        let cli = core(d.path(), Report, &sim);
        assert!(why(keep(&cli).await).contains("there is no trial — there is nothing to keep: report is in force"));
        let running = run(&s);
        begin(&cli, Enforce, 15 * MIN).await.unwrap();
        set(&sim, 120);
        let (t, copy) = keep(&cli).await.unwrap();
        assert_eq!((t.mode, &copy), (Enforce, &d.path().join("cloudd.env.before-ws-net")));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "# the installer\nCLOUDD_EDGE_HOST=box.example\r\nCLOUDOS_ADMIN_PASSWORD=\"p=1 # x\"\nCLOUDD_WS_NET=enforce\n\n# CLOUDD_WS_NET=off\nlast=no newline");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), text);
        for f in [&file, &copy] { assert_eq!(std::fs::metadata(f).unwrap().permissions().mode() & 0o7777, 0o640, "{}", f.display()); }
        // the running core has the mode for its own, long after the trial would have ended
        wait_held(&s, Duration::from_secs(5), |h| h.base == Enforce && h.trial.is_none()).await.expect("taken over");
        set(&sim, 86_400);
        for _ in 0..500 { if Trial::stored(&s.store).is_none() { break } tokio::time::sleep(Duration::from_millis(20)).await }
        drop(running);
        s.ws_net_trial_look().await;
        s.ensure_ws_net().await.unwrap();
        assert_eq!((sim.mode(), s.wsnet.mode(), s.wsnet.set_by()), (Some(Enforce), Enforce, "CLOUDD_WS_NET"));
        assert_eq!(s.ws_net_view().since, crate::login_api::rfc3339(T0), "since the trial began");
        assert_eq!(said(&s).last().unwrap(), "workspace network: the mode enforce is kept — written to the environment file, the trial is over");
        // the next start reads it from there
        let next = core(d.path(), Enforce, &sim);
        next.ws_net_trial_start().await;
        next.ws_net_trial_look().await;
        assert_eq!((next.wsnet.mode(), next.wsnet.trial()), (Enforce, None));
        // …and a start after the owner has written another mode by hand follows him, even if the core never saw the `keep`
        let mut kept = Trial::new(Enforce, Report, 900, sim_now(&sim));
        kept.kept = true;
        next.store.put_kv(KV_TRIAL, &serde_json::to_value(&kept).unwrap()).unwrap();
        std::fs::write(&file, "CLOUDD_WS_NET=off\n").unwrap();
        let off = core(d.path(), Off, &sim);
        off.ws_net_trial_start().await;
        off.ws_net_trial_look().await;
        off.ensure_ws_net().await.unwrap();
        assert_eq!((off.wsnet.mode(), sim.mode(), Trial::stored(&off.store)), (Off, None, None));
    }

    #[tokio::test]
    async fn a_file_that_cannot_be_written_keeps_nothing_and_the_trial_goes_on() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        let cli = core(d.path(), Report, &sim);
        begin(&cli, Enforce, 15 * MIN).await.unwrap();
        let file = d.path().join("cloudd.env");
        let goes_on = "nothing was kept; the trial of the mode enforce goes on for another 15 min, then report";
        // there is none
        let e = why(keep(&cli).await);
        assert!(e.contains(goes_on) && e.contains("No such file or directory"), "{e}");
        // the copy cannot be made (a directory stands in its place): the file is not touched either
        std::fs::write(&file, "CLOUDD_WS_NET=report\n").unwrap();
        std::fs::create_dir(d.path().join("cloudd.env.before-ws-net")).unwrap();
        let e = why(keep(&cli).await);
        assert!(e.contains(goes_on) && e.contains("the copy of the environment file was not made"), "{e}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "CLOUDD_WS_NET=report\n");
        assert_eq!(std::fs::read_dir(d.path()).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with(".cloudd.env")).count(), 0, "nothing is left beside it");
        assert_eq!((sim.mode(), said(&s).len()), (Some(Enforce), 1));
        drop(running);
        set(&sim, 900);
        s.ws_net_trial_look().await;
        assert_eq!(sim.mode(), Some(Report), "to its end");
        // a trial that is over by the time the file is written: the file goes back to what it was
        std::fs::remove_dir(d.path().join("cloudd.env.before-ws-net")).unwrap();
        s.store.put_kv(KV_TRIAL, &serde_json::to_value(Trial::new(Enforce, Report, 60, sim_now(&sim))).unwrap()).unwrap();
        *sim.tick.lock().unwrap() = 60;
        let e = why(keep(&cli).await);
        assert!(e.contains("nothing was kept: report is in force") && e.contains("the trial ended before the file was written"), "{e}");
        assert_eq!((std::fs::read_to_string(&file).unwrap().as_str(), Trial::stored(&s.store).map(|t| t.kept)), ("CLOUDD_WS_NET=report\n", Some(false)));
    }

    #[tokio::test]
    async fn back_ends_it_at_once_also_when_no_core_runs() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let cli = core(d.path(), Report, &sim);
        assert!(why(back(&cli).await).contains("there is no trial: report is in force"));
        let running = run(&s);
        begin(&cli, Enforce, 60 * MIN).await.unwrap();
        let (t, follows) = back(&core(d.path(), Report, &sim)).await.unwrap();
        assert_eq!((t.before, follows, sim.mode()), (Report, true, Some(Report)));
        assert_eq!(s.wsnet.mode(), Report);
        assert_eq!(said(&s).last().unwrap(), "workspace network: the trial of the mode enforce was ended by the command back — report again");
        begin(&cli, Enforce, 60 * MIN).await.unwrap();
        assert_eq!(sim.mode(), Some(Enforce));
        drop(running);
        let (_, follows) = back(&core(d.path(), Report, &sim)).await.unwrap();
        assert_eq!((follows, sim.mode()), (false, Some(Report)), "the command put the table itself");
        // the core comes round only now, to the next trial: what it held before says nothing about the kernel
        assert_eq!(s.wsnet.held().map(|h| (h.mode, h.put)), Some((Enforce, true)));
        // the table of the mode of before does not go in: ours is taken away
        let running = run(&s);
        begin(&cli, Enforce, 60 * MIN).await.unwrap();
        drop(running);
        sim.refuse(&[":report:"]);
        back(&core(d.path(), Report, &sim)).await.unwrap();
        assert_eq!(sim.mode(), None);
    }

    #[tokio::test]
    async fn two_trials_one_after_another_and_one_within_another() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        let cli = core(d.path(), Report, &sim);
        begin(&cli, Enforce, 10 * MIN).await.unwrap();
        assert!(why(begin(&cli, Report, 10 * MIN).await).contains("the mode report is set as it is — there is nothing to try; to end the trial under way: sudo cloudd ws-net back"));
        // in the middle of it another mode: what comes then is the mode of before both
        set(&sim, 300);
        let (t, _) = begin(&cli, Off, 5 * MIN).await.unwrap();
        assert_eq!((t.before, sim.mode()), (Report, None));
        // the same mode again, for longer
        begin(&cli, Enforce, 5 * MIN).await.unwrap();
        set(&sim, 400);
        let (t, _) = begin(&cli, Enforce, 30 * MIN).await.unwrap();
        assert_eq!((t.before, t.until, sim.mode()), (Report, T0 + 400 + 1800, Some(Enforce)));
        drop(running);
        // past the end of all the earlier ones
        set(&sim, 2199);
        s.ws_net_trial_look().await;
        assert_eq!(sim.mode(), Some(Enforce));
        set(&sim, 2200);
        s.ws_net_trial_look().await;
        assert_eq!(sim.mode(), Some(Report));
        // a new one after the end
        let running = run(&s);
        begin(&cli, Enforce, MIN).await.unwrap();
        assert_eq!(sim.mode(), Some(Enforce));
        drop(running);
        set(&sim, 2260);
        s.ws_net_trial_look().await;
        assert_eq!((sim.mode(), Trial::stored(&s.store)), (Some(Report), None));
    }

    #[tokio::test]
    async fn a_trial_nobody_would_end_does_not_begin() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let cli = core(d.path(), Report, &sim);
        for secs in [0, 59, 86_401, i64::MAX] { assert!(why(begin(&cli, Enforce, secs).await).contains("from 1 minute to 24 hours"), "{secs}"); }
        // no core runs
        let e = why(begin(&cli, Enforce, 900).await);
        assert!(e.contains("the running core did not take the mode") && e.contains("the trial has not begun"), "{e}");
        assert_eq!((Trial::stored(&s.store), sim.mode()), (None, Some(Report)));
        // the file says another mode than the core was started with: what the trial would go back to is not clear
        let e = why(begin(&core(d.path(), Off, &sim), Enforce, 900).await);
        assert!(e.contains("the environment file has the mode off, and the running core was started with report"), "{e}");
        cli.wsnet.set_firewall_off(true);
        assert!(why(begin(&cli, Enforce, 900).await).contains("CLOUDD_FIREWALL=off"));
        // the table of the mode does not go in: the trial runs, and it is said
        let running = run(&s);
        sim.refuse(&[":enforce:"]);
        let (_, held) = begin(&core(d.path(), Report, &sim), Enforce, 900).await.unwrap();
        assert!(held.error.as_deref().is_some_and(|e| e.contains("is not in place")), "{held:?}");
        assert!(show_lines(&core(d.path(), Report, &sim).wsnet, Some(&held)).last().unwrap().starts_with("the table of this mode is not in place: "));
        drop(running);
        // …and its end does not depend on that
        set(&sim, 900);
        s.ws_net_trial_look().await;
        assert_eq!((sim.mode(), Trial::stored(&s.store)), (Some(Report), None));
    }

    #[tokio::test]
    async fn the_refusals_of_a_trial_do_not_outlive_it() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 900).await.unwrap();
        drop(running);
        // the table that only counts does not go in when the time is up
        sim.refuse(&[":report:"]);
        set(&sim, 900);
        s.ws_net_trial_look().await;
        assert_eq!((sim.mode(), s.wsnet.mode()), (None, Report), "ours is gone altogether");
        // the next pass puts it when it can
        sim.refuse(&[]);
        s.ensure_ws_net().await.unwrap();
        assert_eq!(sim.mode(), Some(Report));
    }

    #[tokio::test]
    async fn the_file_changed_by_hand_in_the_middle_is_the_later_word() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 900).await.unwrap();
        drop(running);
        let s = core(d.path(), Off, &sim);
        assert_eq!((s.wsnet.mode(), s.wsnet.set_by()), (Off, "CLOUDD_WS_NET"));
        s.ws_net_trial_start().await;
        s.ensure_ws_net().await.unwrap();
        s.ws_net_trial_look().await;
        assert_eq!((sim.mode(), Trial::stored(&s.store)), (None, None));
        assert_eq!(said(&s).last().unwrap(), "workspace network: the trial of the mode enforce is over (the setting CLOUDD_WS_NET has changed since then) — off is in force");
    }

    #[tokio::test]
    async fn a_stop_in_the_middle_puts_the_mode_of_before_first() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        s.ws_net_stop().await;
        assert!(!s.wsnet.held().is_some_and(|h| h.trial.is_some()), "without a trial a stop is nothing");
        begin(&core(d.path(), Report, &sim), Enforce, 900).await.unwrap();
        s.ws_net_stop().await;
        assert_eq!(sim.mode(), Some(Report));
        // the looks and passes that still come before the process is gone do not put it back
        s.ensure_ws_net().await.unwrap();
        s.ws_net_trial_look().await;
        assert_eq!(sim.mode(), Some(Report));
        drop(running);
        // a restart: the trial goes on
        set(&sim, 100);
        let s2 = core(d.path(), Report, &sim);
        s2.ws_net_trial_start().await;
        s2.ensure_ws_net().await.unwrap();
        assert_eq!((sim.mode(), s2.wsnet.trial().unwrap().1), (Some(Enforce), 800));
        // the table of before does not go in: ours is taken away
        sim.refuse(&[":report:"]);
        s2.ws_net_stop().await;
        assert_eq!(sim.mode(), None);
    }

    /// The first start of this version: since when the mode holds is not known exactly, and is not made up.
    #[tokio::test]
    async fn since_when_is_said_only_as_far_as_it_is_known() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        assert_eq!(s.ws_net_view().since, None);
        let lines = |s: &Service| show_lines(&s.wsnet, s.wsnet.held().as_ref());
        assert_eq!(lines(&s), vec![format!("mode: report since {} at the latest (set by: CLOUDD_WS_NET)", at(T0))]);
        // a start with the same mode does not begin it anew; one with another does
        set(&sim, 5000);
        let s = core(d.path(), Report, &sim);
        s.ws_net_trial_start().await;
        assert_eq!(lines(&s), vec![format!("mode: report since {} at the latest (set by: CLOUDD_WS_NET)", at(T0))]);
        let s = core(d.path(), Enforce, &sim);
        s.ws_net_trial_start().await;
        assert_eq!(lines(&s), vec![format!("mode: enforce since {} (set by: CLOUDD_WS_NET)", at(T0 + 5000))]);
        for (secs, w) in [(45, "45 s"), (60, "1 min"), (290, "4 min 50 s"), (899, "14 min"), (3600, "1 h"), (5400, "1 h 30 min"), (86_400, "24 h")] { assert_eq!(span(secs), w); }
    }

    /// The host `sim`, and what another process does at the moment this one looks at the clock for the n-th time from now.
    struct Meanwhile { sim: Arc<Sim>, at: std::sync::Mutex<Option<(usize, Box<dyn FnOnce() + Send>)>> }
    impl Meanwhile {
        fn new(sim: &Arc<Sim>) -> Arc<Self> { Arc::new(Meanwhile { sim: sim.clone(), at: Default::default() }) }
        fn at(&self, n: usize, f: impl FnOnce() + Send + 'static) { *self.at.lock().unwrap() = Some((n, Box::new(f))); }
        /// What was to happen has happened.
        fn over(&self) -> bool { self.at.lock().unwrap().is_none() }
    }
    impl crate::wsnet::Host for Meanwhile {
        fn nft_list(&self) -> crate::wsnet::BoxFut<'_, Result<Option<String>>> { self.sim.nft_list() }
        fn nft_apply(&self, input: String) -> crate::wsnet::BoxFut<'_, Result<()>> { self.sim.nft_apply(input) }
        fn ts_routes(&self) -> crate::wsnet::BoxFut<'_, Result<String>> { self.sim.ts_routes() }
        fn addrs(&self) -> Vec<std::net::Ipv4Addr> { self.sim.addrs() }
        fn read(&self, path: &str) -> Option<String> { self.sim.read(path) }
        fn lookup(&self, host: String, port: u16) -> crate::wsnet::BoxFut<'_, Option<Vec<std::net::Ipv4Addr>>> { self.sim.lookup(host, port) }
        fn now(&self) -> Now {
            let due = { let mut at = self.at.lock().unwrap(); match at.as_mut() { Some((1, _)) => at.take(), Some((n, _)) => { *n -= 1; None } None => None } };
            if let Some((_, f)) = due { f(); }
            self.sim.now()
        }
    }
    /// A command that waits for nothing, to its end.
    fn at_once<T>(f: impl std::future::Future<Output = T>) -> T { futures_util::FutureExt::now_or_never(f).expect("it waited for something") }

    /// `keep` may come at any moment of a look: what the look then takes out of the store has to be what it has followed, or the
    /// mode that was kept is in the file alone, and the core that runs goes back to the one of before.
    #[tokio::test]
    async fn a_keep_in_the_middle_of_a_look_is_not_lost() {
        let mut lost = Vec::new();
        for n in 1.. {
            let d = tempfile::tempdir().unwrap();
            let (s, sim) = stand(d.path(), Report).await;
            let file = d.path().join("cloudd.env");
            std::fs::write(&file, "CLOUDD_WS_NET=report\n").unwrap();
            let running = run(&s);
            begin(&core(d.path(), Report, &sim), Enforce, 15 * MIN).await.unwrap();
            drop(running);
            let host = Meanwhile::new(&sim);
            s.wsnet.set_host(host.clone());
            let cli = core(d.path(), Report, &sim);
            host.at(n, move || { at_once(keep(&cli)).unwrap(); });
            s.ws_net_trial_look().await;
            // the look was over before the clock was read so many times: every moment of it has been tried
            if !host.over() { assert!(n > 3, "{n}"); break }
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "CLOUDD_WS_NET=enforce\n");
            for _ in 0..2 { s.ws_net_trial_look().await; }
            set(&sim, 86_400);
            s.ws_net_trial_look().await;
            s.ensure_ws_net().await.unwrap();
            if (sim.mode(), s.wsnet.mode(), Trial::stored(&s.store)) != (Some(Enforce), Enforce, None) { lost.push((n, s.wsnet.mode())); }
        }
        assert!(lost.is_empty(), "kept, and the core that runs went back (the moment of the look, the mode): {lost:?}");
    }

    /// Two people say `keep` at once: whoever is told that the mode is kept is told the truth, the other one that there is nothing
    /// left to keep, and the copy is the file as it was before both.
    #[test]
    fn two_keeps_at_once_do_not_undo_each_other() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = rt.block_on(stand(d.path(), Report));
        let (file, copy) = (d.path().join("cloudd.env"), d.path().join("cloudd.env.before-ws-net"));
        for round in 0..10 {
            std::fs::write(&file, "CLOUDD_WS_NET=report\n").unwrap();
            s.store.put_kv(KV_TRIAL, &serde_json::to_value(Trial::new(Enforce, Report, 900, sim_now(&sim))).unwrap()).unwrap();
            let (clis, start) = ([core(d.path(), Report, &sim), core(d.path(), Report, &sim)], std::sync::Barrier::new(2));
            let mut said: Vec<String> = std::thread::scope(|sc| clis.iter().map(|c| { let start = &start; sc.spawn(move || { start.wait(); why(at_once(keep(c))) }) }).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).collect());
            said.sort();
            let texts = [&file, &copy].map(|f| std::fs::read_to_string(f).unwrap());
            assert_eq!((said, texts), (vec!["there is no trial — there is nothing to keep: enforce is in force".to_string(), "went through".into()], ["CLOUDD_WS_NET=enforce\n".to_string(), "CLOUDD_WS_NET=report\n".into()]), "round {round}");
        }
    }

    /// A disk without room, as the store sees it: these writes are refused from now on, reading goes on.
    fn full(s: &Service, writes: &[(&str, &str)]) {
        let db = rusqlite::Connection::open(s.cfg.db_path()).unwrap();
        for (table, op) in writes { db.execute_batch(&format!("CREATE TRIGGER full_{table}_{op} BEFORE {op} ON {table} BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END")).unwrap(); }
    }

    /// No core runs, so `back` alone can take the table back. When it did not get that far — whoever typed it lost the
    /// connection, the kernel did not take the table — the next one does the rest: it is what the first one asks for.
    #[tokio::test]
    async fn a_back_that_was_cut_short_is_finished_by_the_next() {
        for how in ["the kernel refuses", "cut"] {
            let d = tempfile::tempdir().unwrap();
            let (s, sim) = stand(d.path(), Report).await;
            let running = run(&s);
            begin(&core(d.path(), Report, &sim), Enforce, 60 * MIN).await.unwrap();
            drop(running);
            let cli = core(d.path(), Report, &sim);
            if how == "cut" { assert!(futures_util::poll!(Box::pin(back(&cli))).is_pending()); } else {
                sim.refuse(&["table inet"]);
                let e = why(back(&cli).await);
                assert!(e.contains("try again: sudo cloudd ws-net back"), "{e}");
                sim.refuse(&[]);
            }
            assert_eq!((sim.mode(), Trial::stored(&s.store)), (Some(Enforce), None), "{how}");
            let second = back(&core(d.path(), Report, &sim)).await.map(|(t, follows)| (t.mode, t.before, follows));
            assert_eq!((sim.mode(), why(second)), (Some(Report), "went through".to_string()), "{how}");
            // the core comes back and puts the trial away: from now on there is none
            let s = core(d.path(), Report, &sim);
            s.ws_net_trial_start().await;
            assert!(why(back(&core(d.path(), Report, &sim)).await).contains("there is no trial: report is in force"), "{how}");
        }
        // what was kept is not ended by it, also before the core has seen that
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        std::fs::write(d.path().join("cloudd.env"), "CLOUDD_WS_NET=report\n").unwrap();
        let running = run(&s);
        let cli = core(d.path(), Report, &sim);
        begin(&cli, Enforce, 60 * MIN).await.unwrap();
        drop(running);
        keep(&cli).await.unwrap();
        assert!(why(back(&cli).await).contains("there is no trial: enforce is in force"));
        assert_eq!(sim.mode(), Some(Enforce));
    }

    /// A line of the events that cannot be written stops neither command half-way.
    #[tokio::test]
    async fn a_line_that_is_not_written_down_changes_nothing_of_what_was_asked() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        std::fs::write(d.path().join("cloudd.env"), "CLOUDD_WS_NET=report\n").unwrap();
        let running = run(&s);
        let cli = core(d.path(), Report, &sim);
        begin(&cli, Enforce, 60 * MIN).await.unwrap();
        drop(running);
        full(&s, &[("events", "INSERT")]);
        assert_eq!((why(back(&cli).await), sim.mode()), ("went through".to_string(), Some(Report)));
        s.store.put_kv(KV_TRIAL, &serde_json::to_value(Trial::new(Enforce, Report, 900, sim_now(&sim))).unwrap()).unwrap();
        assert_eq!(why(keep(&cli).await), "went through", "the file has it, the trial is over");
    }

    /// The store does not take a word: `back` puts the table all the same, and says what the core that runs does then and how
    /// to end it now.
    #[tokio::test]
    async fn back_with_a_store_that_cannot_be_written() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 60 * MIN).await.unwrap();
        drop(running);
        full(&s, &[("events", "INSERT"), ("kv", "INSERT"), ("kv", "UPDATE"), ("kv", "DELETE")]);
        let e = why(back(&core(d.path(), Report, &sim)).await);
        assert_eq!(sim.mode(), Some(Report), "{e}");
        for part in ["database or disk is full", &at(T0 + 3600), "sudo systemctl stop cloudd"] { assert!(e.contains(part), "{part}: {e}"); }
    }

    /// Two people at once: one begins a trial while the other says `keep`. What was kept is kept, and whoever came too late is
    /// told so.
    #[tokio::test]
    async fn a_trial_begun_over_a_keep_does_not_undo_it() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        std::fs::write(d.path().join("cloudd.env"), "CLOUDD_WS_NET=report\n").unwrap();
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 15 * MIN).await.unwrap();
        drop(running);
        // the last thing `begin` asks before it writes its record is the time
        let (late, host, first) = (core(d.path(), Report, &sim), Meanwhile::new(&sim), core(d.path(), Report, &sim));
        late.wsnet.set_host(host.clone());
        host.at(1, move || { at_once(keep(&first)).unwrap(); });
        let said = why(begin(&late, Off, 15 * MIN).await);
        assert!(host.over() && said.contains("the trial has not begun") && said.contains("enforce"), "{said}");
        set(&sim, 86_400);
        for _ in 0..2 { s.ws_net_trial_look().await; }
        s.ensure_ws_net().await.unwrap();
        assert_eq!((sim.mode(), s.wsnet.mode()), (Some(Enforce), Enforce), "as the file says; the other one was told: {said}");
    }

    /// A trial another command has replaced or ended before the core saw it: that is what is said, not that the core has taken it.
    #[tokio::test]
    async fn a_trial_replaced_or_ended_by_another_command_says_so() {
        for ended in [false, true] {
            let d = tempfile::tempdir().unwrap();
            let (_s, sim) = stand(d.path(), Report).await;
            let (mine, theirs) = (core(d.path(), Report, &sim), core(d.path(), Report, &sim));
            let other = serde_json::to_value(Trial::new(Off, Report, 900, sim_now(&sim))).unwrap();
            let (said, ()) = tokio::join!(begin(&mine, Enforce, 15 * MIN), async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if ended { theirs.store.delete_kv(KV_TRIAL).unwrap(); } else { theirs.store.put_kv(KV_TRIAL, &other).unwrap(); }
            });
            let said = why(said);
            assert!(said.contains("another command") && !said.contains("the core has taken the trial"), "ended {ended}: {said}");
            assert_eq!(theirs.store.get_kv(KV_TRIAL).unwrap(), Some(other).filter(|_| !ended), "theirs is theirs");
        }
    }

    /// A second trial that no core takes: "everything is as it was" — the one that ran before it is there too.
    #[tokio::test]
    async fn a_second_trial_that_is_not_taken_leaves_the_first() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 60 * MIN).await.unwrap();
        drop(running);
        let first = Trial::stored(&s.store);
        let e = why(begin(&core(d.path(), Report, &sim), Off, 120 * MIN).await);
        assert!(e.contains("the trial has not begun, everything is as it was"), "{e}");
        assert_eq!(Trial::stored(&s.store), first, "{e}");
    }

    /// While the core is away after a stop in the middle, `show` says what the kernel has — the mode of before — and that the
    /// trial goes on when the core is there again.
    #[tokio::test]
    async fn show_after_a_stop_in_the_middle_says_what_the_kernel_has() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 900).await.unwrap();
        set(&sim, 100);
        s.ws_net_stop().await;
        // (the looks that come before the process is gone)
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(running);
        assert_eq!(sim.mode(), Some(Report));
        let lines = |secs: i64| { set(&sim, secs); show_lines(&core(d.path(), Report, &sim).wsnet, Held::stored(&s.store).as_ref()) };
        assert_eq!(lines(200), vec![format!("mode: report since {} — the core was stopped in the middle of a trial of the mode enforce; if it starts before {}, it will go on with the trial", at(T0 + 100), at(T0 + 900)), "to end the trial now: sudo cloudd ws-net back".to_string()]);
        // after its end there is nothing to go on with
        assert_eq!(lines(900), vec![format!("mode: report since {} (set by: CLOUDD_WS_NET)", at(T0 + 100))]);
        // the core is there again in time
        set(&sim, 300);
        let s = core(d.path(), Report, &sim);
        s.ws_net_trial_start().await;
        s.ensure_ws_net().await.unwrap();
        assert_eq!(show_lines(&s.wsnet, Held::stored(&s.store).as_ref())[0], format!("mode: enforce since {} — a trial until {} (10 min left), then report", at(T0 + 300), at(T0 + 900)));
    }

    /// The table of a trial goes in only when a stop would take it back: a core that is stopped in the first moment of its first
    /// trial would leave it for good.
    #[tokio::test]
    async fn the_table_of_a_trial_waits_until_a_stop_would_take_it_back() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        s.wsnet.guard_comes();
        let _running = run(&s);
        let cli = core(d.path(), Report, &sim);
        let (begun, ()) = tokio::join!(begin(&cli, Enforce, 900), async {
            s.wsnet.trial_comes().await;
            for _ in 0..10 { tokio::time::sleep(Duration::from_millis(20)).await; assert_eq!(sim.mode(), Some(Report)); }
            s.wsnet.guard_stands();
        });
        begun.unwrap();
        assert_eq!(sim.mode(), Some(Enforce));
        // …and the end of one waits for nobody
        s.wsnet.guard_comes();
        set(&sim, 900);
        s.ws_net_trial_look().await;
        assert_eq!(sim.mode(), Some(Report));
    }

    /// `keep` is said after systemd has read the file for a new process and before that process has read the store: its
    /// environment has the mode of before, the file the one that was kept.
    #[tokio::test]
    async fn a_keep_at_the_moment_of_a_start_holds_for_the_core_that_starts() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let file = d.path().join("cloudd.env");
        std::fs::write(&file, "CLOUDD_WS_NET=report\n").unwrap();
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 900).await.unwrap();
        drop(running);
        keep(&core(d.path(), Report, &sim)).await.unwrap();
        let s = core(d.path(), Report, &sim);
        s.ws_net_trial_start().await;
        for _ in 0..2 { s.ws_net_trial_look().await; }
        s.ensure_ws_net().await.unwrap();
        assert_eq!((sim.mode(), s.wsnet.mode(), Trial::stored(&s.store)), (Some(Enforce), Enforce, None), "the file: {}", std::fs::read_to_string(&file).unwrap());
    }

    /// A computer that stood still for a moment — the core and the command with it — is no core that does not answer.
    #[tokio::test]
    async fn a_moment_in_which_nothing_ran_is_not_taken_for_silence() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        // it looks as often as the real one
        let _running = Running(tokio::spawn(async move { loop { tokio::time::sleep(LOOK).await; s.ws_net_trial_look().await; } }));
        let cli = core(d.path(), Report, &sim);
        let (begun, ()) = tokio::join!(begin(&cli, Enforce, 900), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            std::thread::sleep(TAKEN_WAIT + Duration::from_secs(1));
        });
        assert_eq!((why(begun), sim.mode()), ("went through".to_string(), Some(Enforce)));
    }

    /// What the core holds was not written down when it changed — a full disk, a store that was locked for longer than anybody waits:
    /// it is as soon as that goes. Until then the commands are told what the core held before, and refuse.
    #[tokio::test]
    async fn what_the_core_holds_is_written_down_when_the_store_takes_it_again() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        full(&s, &[("kv", "INSERT")]);
        // the owner has changed the file and started the core again
        let s = core(d.path(), Enforce, &sim);
        s.ws_net_trial_start().await;
        s.ensure_ws_net().await.unwrap();
        s.ws_net_trial_look().await;
        rusqlite::Connection::open(s.cfg.db_path()).unwrap().execute_batch("DROP TRIGGER full_kv_INSERT").unwrap();
        s.ws_net_trial_look().await;
        let cli = core(d.path(), Enforce, &sim);
        assert_eq!(show_lines(&cli.wsnet, Held::stored(&s.store).as_ref()), vec![format!("mode: enforce since {} (set by: CLOUDD_WS_NET)", at(T0))]);
        let _running = run(&s);
        assert_eq!(why(begin(&cli, Report, 900).await), "went through");
    }

    /// The file was changed by hand in the middle of a trial, and the core has not been started again: `back` goes back to the
    /// mode of before the trial, as it says, and not to the one of the file — that one holds from the next start.
    #[tokio::test]
    async fn back_goes_back_to_the_mode_of_before_whatever_the_file_says_by_now() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Off, 900).await.unwrap();
        drop(running);
        let (t, _) = back(&core(d.path(), Enforce, &sim)).await.unwrap();
        assert_eq!((t.before, sim.mode()), (Report, Some(Report)));
    }

    /// The store does not take the word of `keep`: the file is what it was, and the trial goes on to its end — which is what is
    /// said, not that the mode of before holds.
    #[tokio::test]
    async fn keep_with_a_store_that_cannot_be_written_says_that_the_trial_goes_on() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let file = d.path().join("cloudd.env");
        std::fs::write(&file, "CLOUDD_WS_NET=report\n").unwrap();
        let _running = run(&s);
        let cli = core(d.path(), Report, &sim);
        begin(&cli, Enforce, 2 * 3600).await.unwrap();
        full(&s, &[("kv", "INSERT"), ("kv", "UPDATE"), ("kv", "DELETE")]);
        let e = why(keep(&cli).await);
        assert!(e.contains("nothing was kept; the trial of the mode enforce goes on for another 2 h, then report") && e.contains("database or disk is full"), "{e}");
        assert_eq!((std::fs::read_to_string(&file).unwrap().as_str(), sim.mode()), ("CLOUDD_WS_NET=report\n", Some(Enforce)));
    }

    /// The core looks at the trial every second: what the store does not take is a line in the log once, not at every look — the
    /// log is on the same full disk.
    #[tokio::test]
    async fn a_store_that_takes_nothing_is_a_line_in_the_log_once() {
        #[derive(Clone, Default)]
        struct Log(Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Log {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { self.0.lock().unwrap().extend_from_slice(b); Ok(b.len()) }
            fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
        }
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 900).await.unwrap();
        drop(running);
        full(&s, &[("events", "INSERT"), ("kv", "INSERT"), ("kv", "UPDATE"), ("kv", "DELETE")]);
        let log = Log::default();
        let to = log.clone();
        let _to = tracing::subscriber::set_default(tracing_subscriber::fmt().with_writer(move || to.clone()).with_ansi(false).finish());
        for secs in (20..60).chain(900..940) { set(&sim, secs); s.ws_net_trial_look().await; }
        let said = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = said.lines().filter(|l| l.contains("database or disk is full")).collect();
        // (the record while it runs, and at its end what each thing that changes then has to say)
        assert!((1..=6).contains(&lines.len()), "{} lines in eighty seconds, the first: {:?}", lines.len(), lines.first());
        assert_eq!(sim.mode(), Some(Report), "it ends all the same");
    }

    /// The core was stopped in the middle of a trial: other commands that make a pass meanwhile (`cloudd ws-net apply`, `cloudd project
    /// apply`) put the table of the mode of before, as the stop did. That of the trial would stay: nobody is there to take it back.
    #[tokio::test]
    async fn no_command_puts_the_table_of_a_trial_while_the_core_is_away() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 900).await.unwrap();
        // beside a core that runs a command puts what that one holds
        let cli = core(d.path(), Report, &sim);
        cli.ensure_ws_net().await.unwrap();
        assert_eq!(sim.mode(), Some(Enforce));
        s.ws_net_stop().await;
        drop(running);
        cli.ensure_ws_net().await.unwrap();
        core(d.path(), Report, &sim).ensure_ws_net().await.unwrap();
        assert_eq!(sim.mode(), Some(Report));
        // the core that starts takes the trial up all the same
        let s = core(d.path(), Report, &sim);
        s.ws_net_trial_start().await;
        s.ensure_ws_net().await.unwrap();
        core(d.path(), Report, &sim).ensure_ws_net().await.unwrap();
        assert_eq!(sim.mode(), Some(Enforce));
    }

    /// The roll-back step when the store does not read (`main.rs`).
    #[tokio::test]
    async fn the_table_is_taken_away_without_a_store() {
        let d = tempfile::tempdir().unwrap();
        let (_s, sim) = stand(d.path(), Report).await;
        sim.refuse(&["table inet"]);
        assert!(why(crate::wsnet::take_away(&*sim).await).contains("is not in place"));
        sim.refuse(&[]);
        assert_eq!((why(crate::wsnet::take_away(&*sim).await), sim.mode()), ("went through".to_string(), None));
        assert!(crate::wsnet::take_away(&*sim).await.unwrap().is_empty(), "there is none any more");
    }

    /// A `back` with nothing to end leaves the table alone, also when the store has an old word of what the core holds: it was
    /// started with another file since, on a disk that is full.
    #[tokio::test]
    async fn back_without_a_trial_leaves_the_table_of_a_core_that_was_started_with_another_file() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 900).await.unwrap();
        drop(running);
        s.store.delete_kv(KV_TRIAL).unwrap();
        full(&s, &[("kv", "INSERT")]);
        let s = core(d.path(), Enforce, &sim);
        s.ws_net_trial_start().await;
        s.ensure_ws_net().await.unwrap();
        assert!(why(back(&core(d.path(), Enforce, &sim)).await).contains("there is no trial"));
        assert_eq!(sim.mode(), Some(Enforce));
    }

    /// A trial that was over does not begin again when the clock goes back by seconds. The uptime sees to that — but not after a
    /// reboot on a full disk: the start could not write down in its own boot's time how much was over, and the wall alone says it.
    #[tokio::test]
    async fn a_trial_that_was_over_does_not_begin_again_when_the_clock_goes_back() {
        let d = tempfile::tempdir().unwrap();
        let (s, sim) = stand(d.path(), Report).await;
        let running = run(&s);
        begin(&core(d.path(), Report, &sim), Enforce, 600).await.unwrap();
        drop(running);
        full(&s, &[("kv", "INSERT"), ("kv", "UPDATE"), ("kv", "DELETE")]);
        sim.reboot();
        *sim.clock.lock().unwrap() = Some(now(T0 + 610, "boot-2", 30));
        let s = core(d.path(), Report, &sim);
        s.ws_net_trial_start().await;
        s.ensure_ws_net().await.unwrap();
        assert_eq!(sim.mode(), Some(Report));
        *sim.clock.lock().unwrap() = Some(now(T0 + 597, "boot-2", 31));
        s.ws_net_trial_look().await;
        s.ensure_ws_net().await.unwrap();
        assert_eq!(sim.mode(), Some(Report));
    }
}
