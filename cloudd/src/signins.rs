//! A subscription's sign-in in the running workspaces that hold it. The engines renew it themselves, each in its own workspace, and a
//! refresh token is good for one renewal: with one sign-in in two workspaces the first engine to renew it left the other with a dead
//! one — "sign in again" in the middle of the work, until a chat was started there anew. So once a minute the core looks at every such
//! sign-in (`signin_look`). What a copy is, its tokens tell, not the times written in the file (`kin`): a refresh token the store has
//! replaced is used up; one the store does not know an engine got later — if the provider says that the copy works and is this
//! account's (`signin_word`), for a workspace writes what it likes into its file, and somebody may have signed in to another account
//! there.
//! - The living copy goes into the store (`signin_settled`): at every look, before a chat starts with it, before the limits are read.
//! - A sign-in that two or more workspaces hold is renewed by the core, once for all, half an hour before the engines would, or at once
//!   when the provider takes its access token no more (`signin_renewed`). One that a single workspace holds is left to the engine
//!   there, as before, unless no living copy is left there, or the owner asks.
//! - The living copy is put where an older one lies (`signin_spread`): also where an engine, refused by the provider, has emptied its
//!   own, and where the owner's new sign-in has not come yet. Only the sign-in itself is put: what else the engine keeps in the file
//!   stays the workspace's (`login_for`). Another account's sign-in is left alone.
//!
//! The lock of an account (limits.rs `refresh_lock`) is held for a renewal and for the store only: the workspaces are written, and the
//! provider is asked about copies, without it. Claude Code and Codex look at their sign-in file again when it has changed, so a
//! conversation that runs goes on with the new one.
use crate::accounts::{claude_identity_of_answers, codex_access_claims, codex_identity, judge_login_copy, prev_key, Account, LoginCopy, LOGIN_JSON_NODES_MAX, PREV_COPIES, WS_DIR};
use crate::failover::now_secs;
use crate::limits::{http, refresh_lock, Fresh, Grant, NoToken, NotRenewed, RefreshRefusal, ANTHROPIC_PROFILE_URL, CHATGPT_USAGE_URL, MSG_LATER, MSG_SHARED};
use crate::service::Service;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(60);
/// A look out of turn: the owner has signed in anew.
static SOON: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// How long a round of looks waits for one of them: the rest goes on by itself, and holds up neither the other sign-ins nor the next
/// round.
const LOOK_WAIT: Duration = Duration::from_secs(50);
/// How long a workspace's copy is waited for.
const COPY_WAIT: Duration = Duration::from_secs(5);
/// How long the writing of a new copy and the command that puts it in place may take, each; and how long a look waits for them.
const PUT_SECS: u64 = 10;
const PUT_WAIT: Duration = Duration::from_secs(15);
/// How long the start of a chat waits for the living copy to be found.
const START_WAIT: Duration = Duration::from_secs(8);
/// A copy the provider refused is asked about again after this, and one it did not answer about — after a pause that grows to the second.
const REFUSED_SECS: u64 = 300;
const SILENT_MAX_SECS: u64 = 600;
/// How long a renewal waits because of a workspace that cannot be read.
const UNREAD_SECS: u64 = 600;
/// A refusal of the store's refresh token is believed at a look that comes so much later.
const SECOND_LOOK_SECS: u64 = 45;
/// A late copy (`signin_tried`) that was tried so many times in vain lets the store's have its turn.
const TRIES_MAX: u32 = 3;
/// However short a new token is, the core renews it no sooner.
const RENEWED_SECS: u64 = 600;
/// kv: the workspaces that have had the sign-in the owner made last, by account. A later copy in any other one an engine has made of the
/// former sign-in. An account that was not signed in to anew since this is kept is not there.
const HAD_KEY: &str = "accounts_signin_had";

/// A new copy in place of the one that was read, in one step and only while it is still that one: `$1` the file, `$2` the new copy
/// beside it, `$3` the SHA-256 of what was read, empty when there was no file. An engine that has renewed the sign-in meanwhile keeps
/// its own (`moved`).
const SWAP: &str = r#"if [ "$(sha256sum < "$1" 2>/dev/null | cut -d ' ' -f 1)" != "$3" ]; then rm -f "$2"; echo moved; exit 0; fi
chown 1000:1000 "$2" && mv -f "$2" "$1" && echo ok && exit 0
rm -f "$2"; exit 1"#;

/// The sign-in file as a running workspace has it.
#[derive(Debug, Clone, PartialEq)]
enum There { File(String), Nothing, Unread }

/// What a workspace's copy is to the store's.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kin {
    Same,
    /// Used up, or such that the store's is better in every way.
    Old,
    /// An engine the provider refused has taken its tokens out.
    Emptied,
    /// The store does not know it: an engine has renewed the sign-in — or the workspace wrote what it liked.
    New,
    /// No sign-in, another account's, or a file no engine writes: not the core's to touch.
    Strange,
    Unread,
}

/// What the provider says of a copy, asked with its own access token.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Word {
    Ours,
    Other,
    Refused,
    /// No answer now.
    Later,
    /// The access token is over: nobody can ask with it.
    Ended,
}

/// What was said of an access token (`token_mark`), how many times in a row, and until when it counts.
#[derive(Debug, Clone)]
struct Said { token: String, word: Word, times: u32, until: u64 }

/// What the core remembers of a sign-in from one look to the next. It does not outlive the core: after a start all is found out anew.
#[derive(Default)]
struct Watch {
    said: Vec<Said>,
    /// The refresh tokens known to be used up, besides those of the copies the store has replaced.
    spent: Vec<String>,
    /// The store's refresh token the provider has refused, and when: a refusal is believed at the second look.
    dead: Option<(String, RefreshRefusal, u64)>,
    /// The refresh tokens whose renewal came to nothing: how many times in a row, and when each may be tried again.
    trouble: Vec<(String, u32, u64)>,
    renewed: u64,
    /// The workspaces that cannot be read: since when, with this refresh token in the store.
    unread: HashMap<String, (String, u64)>,
    /// A look of the round is under way.
    looking: bool,
}

impl Watch {
    fn said(&self, token: &str, now: u64) -> Option<Word> { self.said.iter().find(|s| s.token == token && now < s.until).map(|s| s.word) }
    /// The provider's last word against a copy: another account's, or refused twice — one refusal may be a moment's.
    fn unfit(&self, token: &str) -> bool { self.said.iter().any(|s| s.token == token && (s.word == Word::Other || s.word == Word::Refused && s.times > 1)) }
    fn hear(&mut self, token: &str, word: Word, now: u64) {
        let times = self.said.iter().find(|s| s.token == token && s.word == word).map_or(1, |s| s.times + 1);
        let until = match word { Word::Refused => now + REFUSED_SECS, Word::Later => now + (50 << (times - 1).min(4)).min(SILENT_MAX_SECS), _ => u64::MAX };
        self.said.retain(|s| s.token != token);
        self.said.insert(0, Said { token: token.to_string(), word, times, until });
        self.said.truncate(32);
    }
    fn used(&mut self, token: &str) {
        if !token.is_empty() && !self.spent.iter().any(|t| t == token) { self.spent.insert(0, token.to_string()); self.spent.truncate(32); }
    }
    /// One more renewal with `token` that came to nothing: how many there were in a row.
    fn failed(&mut self, token: &str, now: u64) -> u32 {
        let n = self.tries(token).0 + 1;
        self.trouble.retain(|(t, ..)| t != token);
        self.trouble.insert(0, (token.to_string(), n, now + (60u64 << (n - 1).min(4)).min(900)));
        self.trouble.truncate(8);
        n
    }
    /// How many times it was tried in vain, and until when it is let be.
    fn tries(&self, token: &str) -> (u32, u64) { self.trouble.iter().find(|(t, ..)| t == token).map_or((0, 0), |t| (t.1, t.2)) }
}

type Key = (PathBuf, String);
/// By installation (its state directory) and account.
fn watches() -> &'static Mutex<HashMap<Key, Watch>> {
    static W: OnceLock<Mutex<HashMap<Key, Watch>>> = OnceLock::new();
    W.get_or_init(Default::default)
}
/// The sign-in of the account is another one now: what was known of the former goes.
pub(crate) fn forget(state_dir: &Path, id: &str) { watches().lock().unwrap_or_else(|e| e.into_inner()).remove(&(state_dir.to_path_buf(), id.to_string())); }

/// Why a look is made.
#[derive(Clone, Copy)]
enum Why<'a> {
    Minute,
    /// A chat starts in this workspace: one more engine is to hold the sign-in.
    Start(&'a str),
    /// The owner asks for a sign-in that works in place of this file of it.
    Owner(&'a str),
}

/// What `signin_renewed` came to.
enum Renewal {
    /// Put off, or tried and come to nothing: what there is goes on.
    None,
    /// The sign-in file as it is now.
    New(String),
    /// The provider takes the refresh token no more, or there is another sign-in by now: nobody is given this one.
    Gone,
}

/// A sign-in at one look: `best` — the store's file, `kins` — what each of the copies is to it. `unsure` — a workspace has a later one, as it
/// seems, and there is no word on it yet.
struct Seen { a: Account, g: Grant, best: String, copies: Vec<(String, There)>, kins: Vec<Kin>, unsure: bool }

impl Seen {
    /// The latest of the copies the store does not know whose time is over, and the mark of its refresh token.
    fn ended(&self) -> Option<(usize, String)> {
        let now = now_secs();
        self.copies.iter().zip(&self.kins).enumerate().filter_map(|(i, ((_, there), k))| match there {
            There::File(t) if *k == Kin::New => parse(t).filter(|v| self.g.valid_access(v, now).is_none()).map(|v| (self.g.renewed_at(&v), i, refresh_mark(self.g, &v))),
            _ => None,
        }).max().map(|(_, i, token)| (i, token))
    }
}

fn parse(text: &str) -> Option<Value> { crate::agentd::bounded_json(text.as_bytes(), LOGIN_JSON_NODES_MAX).ok() }

/// A token in the memory of the core, where the token itself is not to be: the head of its SHA-256.
pub(crate) fn token_mark(token: &str) -> String { crate::agentd::sha256(token.as_bytes())[..24].to_string() }

/// The mark of the refresh token of a sign-in file; empty — it has none.
fn refresh_mark(g: Grant, v: &Value) -> String { g.refresh_token(v).map(|t| token_mark(&t)).unwrap_or_default() }

/// Something that is said to the log once, not at every look.
fn first_time(what: String) -> bool {
    static SAID: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let mut said = SAID.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if said.len() > 1000 { said.clear(); }
    said.insert(what)
}

/// The sign-in of `best` as it goes into a workspace whose file is `own` (None — there is none). Claude Code keeps more in this file than
/// the sign-in — its sign-ins to MCP servers, the secrets of plugins —, and those are the workspace's: they neither go to another one
/// nor are lost to its copy.
fn login_for(g: Grant, own: Option<&str>, best: &str) -> String {
    let only = |v: &Value| v.as_object().is_some_and(|o| o.keys().all(|k| k == "claudeAiOauth"));
    let (Grant::Claude, Some(v)) = (g, parse(best)) else { return best.to_string() };
    let mut own = own.and_then(parse).filter(Value::is_object).unwrap_or_else(|| json!({}));
    let Some(login) = v.get("claudeAiOauth").filter(|_| !(only(&own) && only(&v))) else { return best.to_string() };
    own["claudeAiOauth"] = login.clone();
    own.to_string()
}
/// The copy `text` of a workspace as the store takes it in place of `stored`: the sign-in alone, whatever else is written there.
fn login_from(g: Grant, stored: &str, text: &str) -> String {
    let (Grant::Codex, Some(mut out), Some(v)) = (g, parse(stored).filter(Value::is_object), parse(text)) else { return login_for(g, None, text) };
    for k in ["tokens", "last_refresh"] { out[k] = v.get(k).cloned().unwrap_or(Value::Null); }
    out.to_string()
}

/// A sign-in Claude Code has emptied itself: told by Anthropic that its refresh token is dead — another workspace had used it —, it writes
/// empty tokens into the file. A file without the sign-in is another thing: the owner signed out there.
fn emptied(g: Grant, v: &Value) -> bool {
    let none = |k: &str| v.pointer(&format!("/claudeAiOauth/{k}")).is_none_or(|t| t.is_null() || t.as_str().is_some_and(str::is_empty));
    g == Grant::Claude && v.get("claudeAiOauth").is_some_and(Value::is_object) && none("accessToken") && none("refreshToken")
}

/// An organization (or a ChatGPT account) and a person in it, as far as they are named.
pub(crate) type Who = (Option<String>, Option<String>);
/// Of `Account::identity`.
pub(crate) fn who(identity: &str) -> Who {
    let (org, person) = identity.split_once('/').unwrap_or(("", identity));
    let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
    (some(org), some(person))
}
/// Not the same: by what both name.
fn differ(x: &Who, y: &Who) -> bool {
    let other = |x: &Option<String>, y: &Option<String>| matches!((x, y), (Some(x), Some(y)) if x != y);
    other(&x.0, &y.0) || other(&x.1, &y.1)
}
/// Whom a sign-in file names itself: Claude Code writes the account into it, an access token of ChatGPT says it.
fn says(g: Grant, f: &Value) -> Who {
    let part = |p: &str| f.pointer(p).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    match g {
        Grant::Claude => (part("/claudeAiOauth/organizationUuid"), part("/claudeAiOauth/accountUuid")),
        Grant::Codex => { let (account, person) = g.access(f).map(|t| codex_access_claims(&t)).unwrap_or_default(); (account.or_else(|| part("/tokens/account_id")), person) }
    }
}
/// The account's own, as far as a token names it: that of ChatGPT may name the person otherwise than the id token, which the identity is
/// made of.
fn mine(a: &Account, g: Grant) -> Who {
    let (org, person) = a.identity.as_deref().map(who).unwrap_or_default();
    (org, person.filter(|_| g == Grant::Claude))
}

/// What the copy `v` is to `own`, the store's file; `spent` — the refresh tokens that are used up. An error — why the copy is not taken, for
/// the log.
fn kin(a: &Account, g: Grant, own: &Value, spent: &HashSet<String>, v: &Value, now: u64) -> std::result::Result<Kin, String> {
    // signed out there
    if v.get(match g { Grant::Claude => "claudeAiOauth", Grant::Codex => "tokens" }).is_none_or(Value::is_null) { return Ok(Kin::Strange) }
    if emptied(g, v) { return Ok(Kin::Emptied) }
    let (theirs, ours) = (refresh_mark(g, v), refresh_mark(g, own));
    if spent.contains(&theirs) { return Ok(Kin::Old) }
    // it cannot be renewed there, and the store's can
    if theirs.is_empty() && !ours.is_empty() { return Ok(Kin::Old) }
    if g.access(v).is_some() && g.access(v) == g.access(own) { return Ok(Kin::Same) }
    let id = |f: &Value| f.pointer("/tokens/id_token").and_then(Value::as_str).and_then(codex_identity).filter(|_| g == Grant::Codex);
    if differ(&says(g, own), &says(g, v)) || differ(&mine(a, g), &says(g, v)) || matches!((&a.identity, id(v)), (Some(x), Some(y)) if differ(&who(x), &who(&y))) { return Err(said!("this is another account").into()) }
    if id(own).is_some() && id(v).is_none() { return Err("id_token cannot be read".into()) }
    if let LoginCopy::Refused(why) = judge_login_copy(&a.provider, own, 0, v, now) { return Err(why) }
    let later = g.renewed_at(v) > g.renewed_at(own);
    // a provider may leave the refresh token as it was. One the store does not know, over and no later than the store's, is ancient: the
    // workspace was stopped for long
    let old = !later && (theirs == ours || g.valid_access(v, now).is_none());
    Ok(if old { Kin::Old } else { Kin::New })
}

impl Service {
    pub fn start_signins_watch(&self) {
        let s = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! { _ = tokio::time::sleep(EVERY) => {} _ = SOON.notified() => {} }
                if let Err(e) = s.signins_level().await { tracing::warn!("sign-ins in the workspaces: {e:#}"); }
            }
        });
    }

    fn signin_watch<T>(&self, id: &str, f: impl FnOnce(&mut Watch) -> T) -> T {
        f(watches().lock().unwrap_or_else(|e| e.into_inner()).entry((self.cfg.state_dir.clone(), id.to_string())).or_default())
    }

    /// One look at every subscription sign-in that was handed to a workspace; how many copies were put.
    pub(crate) async fn signins_level(&self) -> Result<usize> {
        let handed = self.accounts_handed().await;
        let ids = self.accounts()?.into_iter().filter(|a| a.kind == "subscription" && Grant::of(&a.provider).is_some() && handed.get(&a.id).is_some_and(|p| !p.is_empty())).map(|a| a.id);
        let looks: Vec<_> = ids.map(|id| { let me = self.clone(); tokio::spawn(async move {
            // (the last round's is not over yet)
            if me.signin_watch(&id, |w| std::mem::replace(&mut w.looking, true)) { return 0 }
            let put = match me.signin_look(&id, Why::Minute).await { Ok(Some(s)) => me.signin_spread(s).await, Ok(None) => 0, Err(e) => { me.signin_untold(&id, &e); 0 } };
            me.signin_watch(&id, |w| w.looking = false);
            put
        }) }).collect();
        Ok(futures_util::future::join_all(looks.into_iter().map(|l| tokio::time::timeout(LOOK_WAIT, l))).await.into_iter().map(|r| r.ok().and_then(|r| r.ok()).unwrap_or(0)).sum())
    }
    fn signin_untold(&self, id: &str, e: &anyhow::Error) { if first_time(format!("{id}: {e:#}")) { tracing::warn!("account {id}: the sign-in in the workspaces: {e:#}"); } }

    /// The owner's word (limits.rs `login_refresh` with `force`) on a sign-in running workspaces hold; `seen` — its file that works no more.
    /// What works in its place.
    pub(crate) async fn signin_now(&self, id: &str, g: Grant, seen: &str) -> Result<(String, Value)> {
        let found = self.signin_look(id, Why::Owner(seen)).await?;
        let best = match &found { Some(s) => s.best.clone(), None => self.login_stored(&self.account(id)?, g.file())? };
        // (a workspace that hangs does not keep the owner waiting)
        if let Some(s) = found { let me = self.clone(); tokio::spawn(async move { me.signin_spread(s).await; }); }
        let v = parse(&best).ok_or_else(|| anyhow!(said!("the sign-in file is not understood")))?;
        let access = g.valid_access(&v, now_secs()).ok_or_else(|| anyhow!(MSG_SHARED))?;
        Ok((access, v))
    }

    /// The living copy found and taken into the store, for who reads the store next (accounts.rs `freshest_login_file`).
    pub(crate) async fn signin_found(&self, id: &str) { if let Err(e) = self.signin_settled(id, false).await { self.signin_untold(id, &e); } }

    /// Before a chat starts in `inst`, which is recorded as a holder of the sign-in already: the living copy is found — and renewed, if its
    /// time is over while others have it too, or their engines and the new one would do it all at once. What takes too long goes on by
    /// itself.
    pub(crate) async fn signin_ready(&self, id: &str, inst: &str) {
        let (me, id, inst) = (self.clone(), id.to_string(), inst.to_string());
        let look = tokio::spawn(async move { match me.signin_look(&id, Why::Start(&inst)).await {
            Ok(Some(s)) => { tokio::spawn(async move { me.signin_spread(s).await; }); }
            Ok(None) => {}
            Err(e) => me.signin_untold(&id, &e),
        } });
        let _ = tokio::time::timeout(START_WAIT, look).await;
    }

    /// What the start of a chat leaves in its workspace: the store's sign-in — unless that is there, or one that may be later: an engine
    /// there has renewed it, and the provider has not said a word against it. A renewal under way is waited for: what the store has then
    /// is about to be used up. While the workspace is written nobody waits for this one, so the store is looked at once more after that.
    pub(crate) async fn signin_given(&self, a: &Account, g: Grant, inst: &str) -> Result<()> {
        for _ in 0..3 {
            let best = { let lock = refresh_lock(&self.cfg.state_dir, &a.id); let _one = lock.lock().await; self.login_stored(a, g.file())? };
            let copies = self.signin_copies(a, g, &[inst.to_string()]).await;
            let kin = self.signin_kin(a, g, &parse(&best).unwrap_or(Value::Null), &copies)[0];
            let was = match &copies[0].1 { There::File(t) => Some(t.as_str()), _ => None };
            let unfit = was.and_then(parse).and_then(|v| g.access(&v)).is_some_and(|t| self.signin_watch(&a.id, |w| w.unfit(&token_mark(&t))));
            if kin == Kin::Same || (kin == Kin::New && !unfit && self.signin_had(&a.id, inst)?) { return Ok(()) }
            if self.signin_put(a, g, inst, was, &best, crate::incus::EXEC_WAIT_SECS).await? && self.login_stored(a, g.file())? == best { return Ok(()) }
        }
        Ok(())
    }

    /// The store's sign-in is one the provider has just vouched for, with the account it is of: nobody need ask about it. `anew` — the
    /// owner has made it in place of a former one: the workspaces get it at once, and none of them has had it yet.
    pub(crate) fn signin_vouched(&self, a: &Account, anew: bool) {
        let (Some(_), Some(g)) = (&a.identity, Grant::of(&a.provider)) else { return };
        let access = self.login_stored(a, g.file()).ok().and_then(|t| parse(&t)).and_then(|v| g.access(&v));
        if let Some(t) = access { self.signin_watch(&a.id, |w| w.hear(&token_mark(&t), Word::Ours, now_secs())); }
        if !anew { return }
        // (after the sign-in itself: were it the other way round and the store failed between, the engines' renewals would pass for the former's)
        if let Err(e) = self.signin_had_change(|m| { m.insert(a.id.clone(), json!([])); true }) { tracing::warn!("account {}: the new sign-in was not set apart from the former one: {e:#}", a.id); }
        SOON.notify_one();
    }
    /// The provider has just refused this access token of the store's (limits.rs): the next look renews the sign-in.
    pub(crate) fn signin_refused(&self, id: &str, access: &str) { self.signin_watch(id, |w| w.hear(&token_mark(access), Word::Refused, now_secs())); }
    /// The account is deleted.
    pub(crate) fn signin_deleted(&self, id: &str) {
        forget(&self.cfg.state_dir, id);
        if let Err(e) = self.signin_had_change(|m| m.remove(id).is_some()) { tracing::warn!("account {id} is deleted, but it is still among the renewed ones: {e:#}"); }
    }

    /// Whether what `inst` has is of the sign-in the owner made last (`HAD_KEY`), as far as is known.
    fn signin_had(&self, id: &str, inst: &str) -> Result<bool> {
        Ok(self.store.get_kv(HAD_KEY)?.and_then(|m| m.get(id).and_then(Value::as_array).map(|l| l.iter().any(|x| x == inst))).unwrap_or(true))
    }
    fn signin_has(&self, id: &str, inst: &str, on: bool) -> Result<()> {
        self.signin_had_change(|m| m.get_mut(id).and_then(Value::as_array_mut).is_some_and(|l| { l.retain(|x| x != inst); if on { l.push(json!(inst)); } true }))
    }
    fn signin_had_change(&self, f: impl FnOnce(&mut serde_json::Map<String, Value>) -> bool) -> Result<()> {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut m = self.store.get_kv(HAD_KEY)?.and_then(|v| v.as_object().cloned()).unwrap_or_default();
        if f(&mut m) { self.store.put_kv(HAD_KEY, &Value::Object(m))?; }
        Ok(())
    }

    /// A look at one sign-in: what there is to put into the workspaces, if anything.
    async fn signin_look(&self, id: &str, why: Why<'_>) -> Result<Option<Seen>> {
        let owner = matches!(why, Why::Owner(_));
        let Some(mut s) = self.signin_settled(id, owner).await? else { return Ok(None) };
        let (g, now) = (s.g, now_secs());
        let v = parse(&s.best).unwrap_or(Value::Null);
        let token = refresh_mark(g, &v);
        let has = |k: Kin| s.kins.contains(&k);
        let marked = !token.is_empty() && s.a.needs_login.as_ref().is_some_and(|n| n.token.as_ref() == Some(&token));
        let dead = self.signin_watch(id, |w| w.dead.clone()).filter(|(t, ..)| *t == token);
        // the provider is asked about the store's copy when there is somebody to give it to — anew if an engine was refused with it
        let word = if !owner && (marked || dead.is_some()) { Word::Refused }
            else if owner || has(Kin::Old) || has(Kin::Emptied) { self.signin_word(&s.a, g, &v, owner || has(Kin::Emptied)).await }
            else { g.valid_access(&v, now).map_or(Word::Ended, |t| self.signin_watch(id, |w| w.said(&token_mark(&t), now)).unwrap_or(Word::Later)) };
        if word == Word::Other { self.signin_unfit(&s.a, t!("the storage"), t!("this is another account")); return Ok(None) }
        let usable = !matches!(word, Word::Ended | Word::Refused);
        let users = s.copies.iter().zip(&s.kins).filter(|((inst, _), k)| **k != Kin::Strange || matches!(why, Why::Start(i) if i == inst)).count();
        let alive = has(Kin::Same) || has(Kin::New) || has(Kin::Unread);
        let need = match why {
            Why::Owner(seen) => s.best == seen || !usable,
            _ if users > 1 => !usable || g.due(&v, now),
            // (its engine renews what it is given)
            Why::Start(_) => false,
            Why::Minute => users == 1 && !alive && (!usable || g.due(&v, now)),
        };
        // there may be a later copy: the store's refresh token is used up then, and sent again it may end the whole sign-in. One there is no
        // word on is waited for while it works by its time (then it is tried itself), a workspace that cannot be read — for a while
        let doubt = s.unsure | self.signin_watch(id, |w| {
            let gone: HashSet<&String> = s.copies.iter().zip(&s.kins).filter(|(_, k)| **k == Kin::Unread).map(|((inst, _), _)| inst).collect();
            w.unread.retain(|inst, (t, _)| *t == token && gone.contains(inst));
            for inst in gone { w.unread.entry(inst.clone()).or_insert_with(|| (token.clone(), now)); }
            w.unread.values().any(|(_, at)| now < at + UNREAD_SECS)
        });
        if owner && need && doubt { bail!(MSG_LATER) }
        // the store's is over, and so is a later one: nobody can be asked about that until it is renewed
        if need && !usable && !doubt { if let Some((i, late)) = s.ended() {
            if marked || dead.is_some() || self.signin_watch(id, |w| w.tries(&late).0) < TRIES_MAX { return self.signin_tried(s, i).await }
        } }
        if !owner {
            // refused: nobody is given it. Said at the second look: an engine that was a moment faster has written its copy by then, and
            // that one is found first
            if marked { return Ok(None) }
            if let Some((_, why, at)) = dead { if !doubt && now >= at + SECOND_LOOK_SECS { self.refused(&s.a, g, &s.best, why); } return Ok(None) }
            if doubt { return Ok((word == Word::Ours).then_some(s)) }
        }
        let mut sure = word == Word::Ours;
        if need {
            match self.signin_renewed(&s, &token, owner).await? {
                Renewal::None => {}
                Renewal::Gone => return Ok(None),
                // (whose it is, limits.rs `login_renew` has asked; what the workspaces have is used up)
                Renewal::New(new) => { sure = true; s.kins = self.signin_kin(&s.a, g, &parse(&new).unwrap_or(Value::Null), &s.copies); s.best = new; }
            }
        }
        Ok(sure.then_some(s))
    }

    /// The living copy found among the workspaces' and taken into the store; None — no running workspace holds the sign-in. `owner` — at the
    /// owner's word: what the provider said before is asked again.
    async fn signin_settled(&self, id: &str, owner: bool) -> Result<Option<Seen>> {
        let held = self.handed_instances_known(id).await?;
        if held.is_empty() { return Ok(None) }
        let mut a = self.account(id)?;
        let g = Grant::of(&a.provider).ok_or_else(|| anyhow!(said!("not a subscription sign-in")))?;
        let copies = self.signin_copies(&a, g, &held).await;
        let mut best = self.login_stored(&a, g.file())?;
        // an account made before identities gets its own from the provider's answer (`signin_asked`): of the store's copy first, while there is
        // one to ask with
        if a.identity.is_none() { self.signin_word(&a, g, &parse(&best).unwrap_or(Value::Null), false).await; a = self.account(id)?; }
        let mut unsure = false;
        // one the core renewed by itself, and could neither find out about nor give back (`signin_tried`)
        if let Some(late) = self.signin_late(&a, g) {
            match self.signin_word(&a, g, &parse(&late).unwrap_or(Value::Null), owner).await {
                Word::Ours => { best = self.signin_taken(&a, g, t!("the core"), &late, &best).await?; self.signin_late_over(&a, g); }
                Word::Other | Word::Ended => self.signin_late_over(&a, g),
                Word::Refused | Word::Later => unsure = true,
            }
        }
        let mut kins = self.signin_kin(&a, g, &parse(&best).unwrap_or(Value::Null), &copies);
        for ((inst, _), _) in copies.iter().zip(&kins).filter(|(_, k)| **k == Kin::Same) { if !self.signin_had(id, inst)? { let _ = self.signin_has(id, inst, true); } }
        let mut new: Vec<(u64, usize, Value)> = copies.iter().zip(&kins).enumerate().filter_map(|(i, ((_, there), k))| match there {
            There::File(t) if *k == Kin::New => parse(t).map(|v| (g.renewed_at(&v), i, v)),
            _ => None,
        }).collect();
        new.sort_by_key(|n| std::cmp::Reverse(n.0));
        for (_, i, v) in new {
            let (inst, There::File(text)) = &copies[i] else { continue };
            // (what an engine has made of the former sign-in, though it works, gives way to the owner's new one)
            let former = !self.signin_had(id, inst)?;
            match self.signin_word(&a, g, &v, owner).await {
                Word::Ours | Word::Ended if former => kins[i] = Kin::Old,
                Word::Ours => {
                    best = self.signin_taken(&a, g, inst, text, &best).await?;
                    kins = self.signin_kin(&a, g, &parse(&best).unwrap_or(Value::Null), &copies);
                    break;
                }
                Word::Other => { self.signin_unfit(&a, inst, t!("this is another account")); kins[i] = Kin::Strange; }
                Word::Refused if g.access(&v).is_some_and(|t| self.signin_watch(id, |w| w.unfit(&token_mark(&t)))) => { self.signin_unfit(&a, inst, t!("the provider does not accept it")); kins[i] = Kin::Strange; }
                Word::Refused | Word::Later => unsure |= !former,
                Word::Ended => {}
            }
        }
        Ok(Some(Seen { a, g, best, copies, kins, unsure }))
    }

    /// The sign-in file as the running workspaces `insts` have it; one that hangs holds nobody up.
    async fn signin_copies(&self, a: &Account, g: Grant, insts: &[String]) -> Vec<(String, There)> {
        let path = format!("{WS_DIR}/{}/{}", a.id, g.file());
        futures_util::future::join_all(insts.iter().map(|inst| async {
            let there = match tokio::time::timeout(COPY_WAIT, self.incus.file_pull_max(inst, &path, crate::incus::PULL_LOGIN_MAX)).await {
                Ok(Ok(b)) => String::from_utf8(b).map_or(There::Unread, There::File),
                Ok(Err(e)) if e.to_string().contains(": 404 ") => There::Nothing,
                _ => There::Unread,
            };
            (inst.clone(), there)
        })).await
    }

    fn signin_kin(&self, a: &Account, g: Grant, own: &Value, copies: &[(String, There)]) -> Vec<Kin> {
        let now = now_secs();
        let mut spent: HashSet<String> = self.signin_watch(&a.id, |w| w.spent.iter().cloned().collect());
        spent.extend((1..=PREV_COPIES).filter_map(|n| self.store.get_secret(&format!("account:{}", a.id), &prev_key(g.file(), n)).ok().flatten()).filter_map(|t| parse(&t)).map(|v| refresh_mark(g, &v)));
        // (a provider may give a new access token and leave the refresh token as it was)
        for own in [String::new(), refresh_mark(g, own)] { spent.remove(&own); }
        copies.iter().map(|(inst, there)| match there {
            There::Unread => Kin::Unread,
            There::Nothing => Kin::Strange,
            There::File(t) => parse(t).ok_or_else(|| "this is not a sign-in file".to_string()).and_then(|v| kin(a, g, own, &spent, &v, now)).unwrap_or_else(|why| {
                if first_time(format!("{}/{inst}: {why}", a.id)) { tracing::warn!("account {}: the copy of {} from {inst} was not accepted: {why}", a.id, g.file()); }
                Kin::Strange
            }),
        }).collect()
    }

    /// A copy that goes to nobody by the provider's word: said once of a workspace.
    fn signin_unfit(&self, a: &Account, inst: &str, why: &str) {
        if !first_time(format!("{}/{inst}/{why}", a.id)) { return }
        tracing::warn!("account {}: the copy of the sign-in from {inst} was not accepted: {why}", a.id);
        let _ = self.store.event("account", &a.id, &t!("the copy of the sign-in “{}” from {inst} was not accepted: {why} — it does not go to other workspaces", a.label));
    }

    /// What the provider says of the copy `v`: as it said last time, unless that is doubted (`anew`) — but a silence takes nothing back.
    async fn signin_word(&self, a: &Account, g: Grant, v: &Value, anew: bool) -> Word {
        let Some(access) = g.valid_access(v, now_secs()) else { return Word::Ended };
        let said = self.signin_watch(&a.id, |w| w.said(&token_mark(&access), now_secs()));
        if let Some(word) = said { if !anew || word == Word::Other { return word } }
        match self.signin_asked(a, g, v, &access).await {
            Word::Later if said == Some(Word::Ours) => { self.signin_watch(&a.id, |w| w.hear(&token_mark(&access), Word::Ours, now_secs())); Word::Ours }
            word => word,
        }
    }

    /// The provider asked with the copy's own access token whose it is: the profile of a Claude account, the usage of a ChatGPT one — taking
    /// the token, it vouches for what the token says of itself. An account that has no identity gets the one in the answer.
    async fn signin_asked(&self, a: &Account, g: Grant, v: &Value, access: &str) -> Word {
        let (word, who) = self.signin_answer(a, g, v, access).await.unwrap_or((Word::Later, None));
        self.signin_watch(&a.id, |w| w.hear(&token_mark(access), word, now_secs()));
        if let (None, Some(who)) = (&a.identity, who) { let _ = self.account_change(&a.id, |x| { let none = x.identity.is_none(); if none { x.identity = Some(who); } none }); }
        word
    }
    async fn signin_answer(&self, a: &Account, g: Grant, v: &Value, access: &str) -> Option<(Word, Option<String>)> {
        let http = http(10).ok()?;
        let named = says(g, v);
        let req = match g {
            Grant::Claude => http.get(self.provider_url(ANTHROPIC_PROFILE_URL)).header("anthropic-beta", "oauth-2025-04-20"),
            Grant::Codex => {
                let req = http.get(self.provider_url(CHATGPT_USAGE_URL)).header("User-Agent", "codex_cli_rs/0.156.1").header("originator", "codex_cli_rs");
                match &named.0 { Some(x) => req.header("ChatGPT-Account-Id", x), None => req }
            }
        };
        let r = req.bearer_auth(access).header("Accept", "application/json").send().await.ok()?;
        match r.status().as_u16() { 200 => {} 401 => return Some((Word::Refused, None)), _ => return None }
        if g == Grant::Codex {
            let id = v.pointer("/tokens/id_token").and_then(Value::as_str).and_then(codex_identity).filter(|i| codex_access_claims(access).0.is_some() && !differ(&named, &who(i)));
            return Some((Word::Ours, id));
        }
        let id = crate::agentd::bounded_json(&r.bytes().await.ok()?, LOGIN_JSON_NODES_MAX).ok().and_then(|p| claude_identity_of_answers(&Value::Null, Some(&p)).0);
        match (&a.identity, &id) {
            (Some(x), Some(y)) if differ(&who(x), &who(y)) => Some((Word::Other, None)),
            // an answer that names nobody is none
            (Some(_), None) => None,
            _ => Some((Word::Ours, id)),
        }
    }

    /// Whether the sign-in a refresh token has just brought is another account's: a workspace may have put a stranger's refresh token beside
    /// an access token of ours, and only that one was asked about. Told by the answer that came with it, or by the provider's word on the
    /// new access token. `own` — the file the refresh token was in.
    pub(crate) async fn signin_stranger(&self, a: &Account, g: Grant, own: &Value, new: &Fresh) -> bool {
        let known = if a.identity.is_some() { mine(a, g) } else { says(g, own) };
        let named = |w: &Who| match g { Grant::Claude => w.1.is_some(), Grant::Codex => w.0.is_some() };
        let word = if differ(&known, &new.who) || (g == Grant::Codex && differ(&says(g, own), &new.who)) { Word::Other } else if named(&known) && named(&new.who) { Word::Ours } else { return self.signin_word(a, g, &new.file, false).await == Word::Other };
        if let Some(t) = g.access(&new.file) { self.signin_watch(&a.id, |w| w.hear(&token_mark(&t), word, now_secs())); }
        word == Word::Other
    }
    /// The store goes back from a stranger's sign-in, which the refresh token of `planted` has brought, to the last copy it had before.
    pub(crate) fn signin_undone(&self, a: &Account, g: Grant, planted: &str, strangers: &str) {
        let (scope, mark) = (format!("account:{}", a.id), |t: &str| parse(t).map(|v| refresh_mark(g, &v)).unwrap_or_default());
        let bad = [mark(planted), mark(strangers)];
        self.signin_watch(&a.id, |w| for t in &bad { w.used(t); });
        let back = (1..=PREV_COPIES).filter_map(|n| self.store.get_secret(&scope, &prev_key(g.file(), n)).ok().flatten()).find(|t| !bad.contains(&mark(t))).unwrap_or_else(|| planted.to_string());
        if let Err(e) = self.while_login_file_is(&a.id, g.file(), strangers, || self.store.put_secret(&scope, &format!("file:{}", g.file()), &back)) { tracing::error!("account {}: the former copy of the sign-in was not put back: {e:#}", a.id); }
        tracing::warn!("account {}: the renewal token in the copy of the sign-in is another account's, the former copy is back", a.id);
        let _ = self.store.event("account", &a.id, &t!("the renewal token in the copy of the sign-in “{}” turned out to be another account's — the former copy is back", a.label));
    }

    /// The copy `text` of workspace `inst` into the store in place of `stored`. What the sign-in is now: the owner's new one, if that came
    /// meanwhile; the copy, too, when the store does not take it — then the workspaces have it from here, and the store from them, later.
    async fn signin_taken(&self, a: &Account, g: Grant, inst: &str, text: &str, stored: &str) -> Result<String> {
        let lock = refresh_lock(&self.cfg.state_dir, &a.id);
        let _one = lock.lock().await;
        let new = login_from(g, stored, text);
        let (scope, name) = (format!("account:{}", a.id), g.file());
        let taken = self.while_login_file_is(&a.id, name, stored, || { self.keep_replaced(&scope, name, stored)?; self.store.put_secret(&scope, &format!("file:{name}"), &new) });
        if matches!(taken, Ok(None)) { return self.login_stored(a, name) }
        let token = |t: &str| parse(t).map(|v| refresh_mark(g, &v)).unwrap_or_default();
        if token(stored) != token(&new) { self.signin_watch(&a.id, |w| w.used(&token(stored))); }
        if let Err(e) = taken {
            if first_time(format!("{}/{inst}: {e:#}", a.id)) { tracing::error!("account {}: the storage did not take the fresh copy of the sign-in from {inst}: {e:#} — placing it in the workspaces without the storage", a.id); }
            return Ok(new)
        }
        // the marks of a dead or doubtful sign-in go with its token
        let _ = self.account_change(&a.id, |x| x.login_unknown.take().is_some() | x.needs_login.take().is_some());
        let _ = self.store.event("account", &a.id, &t!("the tokens of “{}” were renewed in {inst} — the fresh copy of {name} was taken into the storage", a.label));
        tracing::info!("account {}: {name} from {inst} is newer than the copy in the storage — accepted", a.id);
        Ok(new)
    }

    fn signin_late(&self, a: &Account, g: Grant) -> Option<String> { self.store.get_secret(&format!("account:{}", a.id), &late_key(g)).ok().flatten() }
    fn signin_late_over(&self, a: &Account, g: Grant) { if let Err(e) = self.store.delete_secret(&format!("account:{}", a.id), &late_key(g)) { tracing::warn!("account {}: the spare copy of the sign-in was not removed: {e:#}", a.id); } }

    /// Copy `i`, later than the store's and over like it, is renewed, and then the provider is asked: ours goes to everybody. Another
    /// account's, or one there is no word on yet, goes back to its workspace: its own refresh token is used up now. Until it has its place
    /// the core keeps it (`signin_late`): it is the only one that works.
    async fn signin_tried(&self, mut s: Seen, i: usize) -> Result<Option<Seen>> {
        let (a, g) = (s.a.clone(), s.g);
        let (inst, There::File(text)) = s.copies[i].clone() else { return Ok(None) };
        let v = parse(&text).unwrap_or(Value::Null);
        let (Some(refresh), token) = (g.refresh_token(&v), refresh_mark(g, &v)) else { return Ok(None) };
        let put_off = || self.signin_watch(&a.id, |w| now_secs() < w.tries(&token).1 || w.spent.contains(&token));
        if put_off() { return Ok(None) }
        let new = {
            let lock = refresh_lock(&self.cfg.state_dir, &a.id);
            let _one = lock.lock().await;
            // (another look may have tried it while this one waited)
            if put_off() || self.signin_moved(&s).await? { return Ok(None) }
            let why = match self.login_exchange(&a.id, g, &v, &refresh).await {
                Ok(new) => {
                    self.signin_watch(&a.id, |w| w.used(&token));
                    if let Err(e) = self.store.put_secret(&format!("account:{}", a.id), &late_key(g), &new.file.to_string()) { tracing::warn!("account {}: the renewed sign-in from {inst} was not saved: {e:#}", a.id); }
                    Ok(new)
                }
                Err(NoToken::Refused(_)) => { self.signin_watch(&a.id, |w| w.used(&token)); return Ok(None) }
                Err(NoToken::Unknown(why)) => Err(why),
                Err(NoToken::Other(e)) => Err(format!("{e:#}")),
            };
            match why { Ok(new) => new, Err(why) => { self.signin_watch(&a.id, |w| w.failed(&token, now_secs())); tracing::info!("account {}: the sign-in from {inst} was not renewed: {why}", a.id); return Ok(None) } }
        };
        let renewed = new.file.to_string();
        let strangers = self.signin_stranger(&a, g, &v, &new).await;
        if !strangers && self.signin_word(&a, g, &new.file, false).await == Word::Ours {
            s.best = self.signin_taken(&a, g, &inst, &renewed, &s.best).await?;
            s.kins = self.signin_kin(&a, g, &parse(&s.best).unwrap_or(Value::Null), &s.copies);
            self.signin_late_over(&a, g);
            return Ok(Some(s))
        }
        match self.signin_put(&a, g, &inst, Some(&text), &renewed, PUT_SECS).await {
            Ok(true) => self.signin_late_over(&a, g),
            // (its workspace has another one by now, or does not answer)
            r => { tracing::warn!("account {}: the renewed sign-in was not given back to {inst}: {}", a.id, r.err().map(|e| format!("{e:#}")).unwrap_or_else(|| "there is another one there by now".into())); if strangers { self.signin_late_over(&a, g); } }
        }
        Ok(None)
    }

    /// Whether the store or a workspace has got another sign-in since the look began.
    async fn signin_moved(&self, s: &Seen) -> Result<bool> {
        if self.login_stored(&s.a, s.g.file())? != s.best { return Ok(true) }
        let held: Vec<String> = s.copies.iter().map(|(inst, _)| inst.clone()).collect();
        let now = self.signin_copies(&s.a, s.g, &held).await;
        let kins = self.signin_kin(&s.a, s.g, &parse(&s.best).unwrap_or(Value::Null), &now);
        Ok(now.iter().zip(&s.copies).zip(kins).any(|((now, was), k)| k == Kin::New && now != was))
    }

    /// The core's renewal of a sign-in. A renewal that came to nothing — the provider is down, answers something else — is tried again after a
    /// pause that grows, and is told in the feed once. At the owner's word there are no pauses, and a refusal is told at once.
    async fn signin_renewed(&self, s: &Seen, token: &str, owner: bool) -> Result<Renewal> {
        let (a, g) = (&s.a, s.g);
        // without a refresh token nobody can renew it: its engines say so when it ends
        let put_off = || token.is_empty() || (!owner && self.signin_watch(&a.id, |w| now_secs() < w.tries(token).1.max(w.renewed + RENEWED_SECS)));
        if put_off() { return Ok(Renewal::None) }
        let lock = refresh_lock(&self.cfg.state_dir, &a.id);
        let _one = lock.lock().await;
        // (another look may have tried it while this one waited)
        if !owner && self.signin_watch(&a.id, |w| w.dead.as_ref().is_some_and(|(t, ..)| t == token)) || self.signin_moved(s).await? { return Ok(Renewal::Gone) }
        if put_off() { return Ok(Renewal::None) }
        let e = match self.login_renew(a, g, &s.best, true, true).await {
            Ok((_, file)) => {
                self.signin_watch(&a.id, |w| { w.dead = None; w.trouble.clear(); w.renewed = now_secs(); if refresh_mark(g, &file) != token { w.used(token); } });
                return Ok(Renewal::New(file.to_string()))
            }
            Err(NotRenewed::Refused(why, stored)) => {
                if owner && !self.signin_moved(s).await? { return Err(self.refused(a, g, &stored, why)) }
                if !owner { self.signin_watch(&a.id, |w| w.dead = Some((token.to_string(), why, now_secs()))); }
                return Ok(Renewal::Gone)
            }
            Err(NotRenewed::Other(e)) => e,
        };
        // the owner has signed in anew meanwhile, or the token was a stranger's
        if self.login_stored(a, g.file())? != s.best { return Ok(Renewal::Gone) }
        if self.signin_watch(&a.id, |w| w.failed(token, now_secs())) == 1 { let _ = self.store.event("account", &a.id, &t!("the sign-in “{}” was not renewed ahead of time: {e:#} — the core will try again", a.label)); }
        tracing::info!("account {}: the sign-in was not renewed ahead of time: {e:#}", a.id);
        if owner { Err(e) } else { Ok(Renewal::None) }
    }

    /// The living copy in place of the older ones; how many were put within `PUT_WAIT`, the rest go on by themselves. A workspace that has
    /// no file is left without one: it gets it at the next start of a chat there.
    async fn signin_spread(&self, s: Seen) -> usize {
        let Seen { a, g, best, copies, kins, .. } = s;
        let old = copies.into_iter().zip(kins).filter_map(|((inst, there), k)| match there { There::File(t) if matches!(k, Kin::Old | Kin::Emptied) => Some((inst, t)), _ => None });
        let puts: Vec<_> = old.map(|(inst, was)| {
            let (me, a, best) = (self.clone(), a.clone(), best.clone());
            tokio::spawn(async move { me.signin_put(&a, g, &inst, Some(&was), &best, PUT_SECS).await.unwrap_or_else(|e| {
                if crate::agentd::now_and_then(&format!("signin:{}/{inst}", a.id), Duration::from_secs(600)) { tracing::warn!("account {}: the fresh copy of the sign-in was not written to {inst}: {e:#} (repeats: at most once in 10 minutes)", a.id); }
                false
            }) })
        }).collect();
        let put = futures_util::future::join_all(puts.into_iter().map(|p| tokio::time::timeout(PUT_WAIT, p))).await.into_iter().filter(|r| matches!(r, Ok(Ok(true)))).count();
        if put > 0 { tracing::info!("account {}: the fresh copy of the sign-in was written to workspaces: {put}", a.id); }
        put
    }

    /// The sign-in `best` in place of `was` in workspace `inst` (`SWAP`), one writer there at a time, every step within `secs`; false — the
    /// copy there is another one by now.
    async fn signin_put(&self, a: &Account, g: Grant, inst: &str, was: Option<&str>, best: &str, secs: u64) -> Result<bool> {
        static PLACES: OnceLock<Mutex<HashMap<(PathBuf, String), Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
        let dir = format!("{WS_DIR}/{}", a.id);
        let (path, limit) = (format!("{dir}/{}", g.file()), Duration::from_secs(secs));
        let beside = format!("{path}.core");
        let place = PLACES.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).entry((self.cfg.state_dir.clone(), format!("{inst}{path}"))).or_default().clone();
        let _one = tokio::time::timeout(limit, place.lock()).await.map_err(|_| anyhow!(said!("the former write has not ended yet")))?;
        // recorded before it is there: an engine may renew it the moment it has it
        let first = !self.signin_had(&a.id, inst)?;
        let mark = |on: bool| self.signin_has(&a.id, inst, on);
        if first {
            // (one that has left the store meanwhile is not the owner's new one)
            if self.login_stored(a, g.file())? != best { return Ok(false) }
            mark(true)?;
        }
        let steps = async {
            if was.is_none() { self.incus.exec_within(inst, &["mkdir", "-p", &dir], secs).await?; }
            tokio::time::timeout(limit, self.incus.file_write(inst, &beside, login_for(g, was, best).as_bytes(), 0o600)).await.map_err(|_| anyhow!(said!("the file was not written in {secs} s")))??;
            let read = was.map(|w| crate::agentd::sha256(w.as_bytes())).unwrap_or_default();
            Ok::<bool, anyhow::Error>(self.incus.exec_within(inst, &["sh", "-c", SWAP, "sh", &path, &beside, &read], secs).await?.trim() == "ok")
        };
        let done = steps.await;
        if first && !matches!(done, Ok(true)) {
            // (a command that was given up may have done its work: the file tells; one that does it later is seen at the next look)
            let before = was.map_or(There::Nothing, |w| There::File(w.to_string()));
            if done.is_ok() || self.signin_copies(a, g, &[inst.to_string()]).await[0].1 == before { let _ = mark(false); }
        }
        done
    }
}
/// The secret a late copy is kept in while it has no place (`signin_tried`).
fn late_key(g: Grant) -> String { format!("file:{}.late", g.file()) }

#[cfg(test)]
mod sim;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{rfc3339_utc, sign_in_tests::jwt, AccountCreate};
    use crate::limits::tests::{core, stored, Fake};
    use crate::tests::FakeIncus;

    pub(super) const NAME: &str = ".credentials.json";
    const HOUR: u64 = 3600;
    fn now() -> u64 { now_secs() }
    fn login(tag: &str, expires: u64) -> Value { json!({ "claudeAiOauth": { "accessToken": format!("at-{tag}-invented"), "refreshToken": format!("rt-{tag}-invented"), "expiresAt": expires * 1000, "scopes": ["user:profile", "user:inference", "user:plugins", "user:voice"] } }) }
    pub(super) fn creds(tag: &str, expires: u64) -> String { login(tag, expires).to_string() }
    fn named(tag: &str, expires: u64, org: Option<&str>, person: &str) -> String { let mut v = login(tag, expires); v["claudeAiOauth"]["organizationUuid"] = json!(org); v["claudeAiOauth"]["accountUuid"] = json!(person); v.to_string() }
    pub(super) fn emptied_one() -> String { json!({ "claudeAiOauth": { "accessToken": "", "refreshToken": "", "expiresAt": 0, "scopes": ["user:inference"] } }).to_string() }
    fn refusal() -> Option<(u16, Value, Option<u64>)> { Some((400, json!({ "error": "invalid_grant", "error_description": "Refresh token not found or invalid" }), None)) }
    /// The name a refresh token was invented by.
    fn name(token: &Value) -> String { token.as_str().unwrap().trim_start_matches("rt-").trim_end_matches("-invented").to_string() }

    pub(super) struct Bench { pub s: Service, pub a: Account, pub incus: Arc<Mutex<FakeIncus>>, pub fake: Arc<Mutex<Fake>>, _d: tempfile::TempDir }
    impl Bench {
        /// Projects alpha, beta and gamma were given one sign-in, `old`, that lasts for `left` more seconds (less than none — it is over);
        /// `running` of them run. The provider knows the tokens by their names: `junk` is nobody's, `other` — another account's.
        pub(super) async fn new(left: i64, running: &[&str]) -> Self {
            let _d = tempfile::tempdir().unwrap();
            let incus = Arc::new(Mutex::new(FakeIncus { running: ["alpha", "beta", "gamma"].iter().map(|p| format!("ws-admin-{p}")).collect(), ..Default::default() }));
            let fake = Arc::new(Mutex::new(Fake { people: true, ..Default::default() }));
            let s = core(_d.path(), incus.clone(), &fake).await;
            for (i, p) in ["beta", "gamma"].iter().enumerate() { crate::tests::add_project(&s, p, i as u8 + 2); }
            let a = s.account_create(AccountCreate { provider: "claude".into(), kind: "subscription".into(), label: "t".into(), env: Default::default(), files: [(NAME.to_string(), creds("old", now() + 8 * HOUR))].into() }).unwrap();
            let a = s.account_change(&a.id, |x| { x.identity = Some("org-1/acc-1".into()); true }).unwrap();
            for p in ["alpha", "beta", "gamma"] { s.account_session_env(p, &a.id).await.unwrap(); }
            let b = Bench { s, a, incus, fake, _d };
            // (time goes by; the core is started anew)
            b.all(&creds("old", (now() as i64 + left) as u64));
            forget(&b.s.cfg.state_dir, &b.a.id);
            { let mut f = b.incus.lock().unwrap(); f.running = running.iter().map(|p| format!("ws-admin-{p}")).collect(); f.pushed.clear(); f.execs.clear(); }
            b.fake.lock().unwrap().profiles = 0;
            b
        }
        pub(super) fn path(&self) -> String { format!("{WS_DIR}/{}/{NAME}", self.a.id) }
        pub(super) fn put(&self, p: &str, text: &str) { self.incus.lock().unwrap().files.insert((format!("ws-admin-{p}"), self.path()), text.as_bytes().to_vec()); }
        fn keep(&self, text: &str) { self.s.store.put_secret(&format!("account:{}", self.a.id), &format!("file:{NAME}"), text).unwrap(); }
        /// The store and every workspace have this one.
        pub(super) fn all(&self, text: &str) { self.keep(text); for p in ["alpha", "beta", "gamma"] { self.put(p, text); } }
        fn file(&self, p: &str) -> Value { serde_json::from_slice(&self.incus.lock().unwrap().files[&(format!("ws-admin-{p}"), self.path())]).unwrap() }
        /// Which sign-in workspace `p` has, by the name of its refresh token.
        fn has(&self, p: &str) -> String { name(&self.file(p)["claudeAiOauth"]["refreshToken"]) }
        fn kept(&self) -> String { name(&serde_json::from_str::<Value>(&stored(&self.s, &self.a.id, &format!("file:{NAME}"))).unwrap()["claudeAiOauth"]["refreshToken"]) }
        /// Which ones the store, alpha and beta have.
        fn three(&self) -> [String; 3] { [self.kept(), self.has("alpha"), self.has("beta")] }
        pub(super) async fn look(&self) -> usize { self.s.signins_level().await.unwrap() }
        /// The next look of the core, a minute later.
        async fn minute(&self) -> usize { self.pass(60); self.look().await }
        fn looks(&self) -> tokio::task::JoinHandle<usize> { let s = self.s.clone(); tokio::spawn(async move { s.signins_level().await.unwrap() }) }
        async fn start(&self, p: &str) { self.s.account_session_env(p, &self.a.id).await.unwrap(); }
        /// The refresh tokens the provider was given, by name.
        fn sent(&self) -> Vec<String> { self.fake.lock().unwrap().bodies.iter().map(|b| name(&b["refresh_token"])).collect() }
        fn asked(&self) -> usize { self.sent().len() }
        fn answers(&self, a: Option<(u16, Value, Option<u64>)>) { self.fake.lock().unwrap().answer = a; }
        fn denies(&self, tag: &str, times: usize) { self.fake.lock().unwrap().deny.insert(format!("at-{tag}-"), times); }
        pub(super) fn marked(&self) -> bool { self.s.account(&self.a.id).unwrap().needs_login.is_some() }
        fn feed(&self, what: &str) -> usize { self.s.store.recent_events(500).unwrap().into_iter().filter(|e| e.subject == self.a.id && e.message.contains(what)).count() }
        pub(super) async fn limits(&self) -> Option<String> { self.s.account_limits(&self.a.id, true).await.error }
        /// So many seconds have passed, for what the core remembers.
        pub(super) fn pass(&self, secs: u64) {
            self.s.signin_watch(&self.a.id, |w| {
                for s in w.said.iter_mut().filter(|s| s.until != u64::MAX) { s.until = s.until.saturating_sub(secs); }
                for t in &mut w.trouble { t.2 = t.2.saturating_sub(secs); }
                for u in w.unread.values_mut() { u.1 = u.1.saturating_sub(secs); }
                if let Some(d) = &mut w.dead { d.2 = d.2.saturating_sub(secs); }
                w.renewed = w.renewed.saturating_sub(secs);
            });
        }
        pub(super) async fn signs_in(&self, tag: &str) {
            let c = AccountCreate { provider: "claude".into(), kind: "subscription".into(), label: "t".into(), env: Default::default(), files: [(NAME.to_string(), creds(tag, now() + 8 * HOUR))].into() };
            assert!(self.s.account_sign_in(c, Some("org-1/acc-1".into()), None, false).unwrap().renewed);
        }
        async fn until(&self, what: impl Fn(&Self) -> bool) { for _ in 0..200 { if what(self) { return } tokio::time::sleep(Duration::from_millis(10)).await; } panic!("it has not come"); }
    }
    fn three(kept: &str, alpha: &str, beta: &str) -> [String; 3] { [kept.into(), alpha.into(), beta.into()] }

    /// The engine in alpha has renewed the sign-in: within a look beta has it too, the provider is not asked for a new one, a workspace
    /// that does not run is not touched, and the next look has nothing to do. Later is the one the store does not know, though it may end
    /// sooner.
    #[tokio::test]
    async fn what_one_engine_renewed_reaches_the_other_workspaces() {
        let b = Bench::new(3 * HOUR as i64, &["alpha", "beta"]).await;
        b.put("alpha", &creds("alpha", now() + 8 * HOUR));
        assert_eq!((b.look().await, b.three(), b.has("gamma")), (1, three("alpha", "alpha", "alpha"), "old".into()));
        assert!(stored(&b.s, &b.a.id, &format!("file:{NAME}.prev")).contains("rt-old-invented"));
        assert_eq!((b.asked(), b.look().await), (0, 0));
        assert!(b.incus.lock().unwrap().pushed.iter().all(|(i, p, _)| i == "ws-admin-beta" && p.ends_with(".credentials.json.core")), "never written over the file itself");
        b.put("beta", &creds("short", now() + 2 * HOUR));
        assert_eq!((b.look().await, b.three(), b.asked()), (1, three("short", "short", "short"), 0));
    }

    /// Half an hour before its end the core renews a sign-in two workspaces hold — once, asking for all the rights it has — and puts
    /// it in both; however short the new one is, not at every look. One that a single running workspace holds is left to the engine there.
    #[tokio::test]
    async fn the_core_renews_ahead_of_the_engines_once_for_all() {
        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        assert_eq!((b.look().await, b.asked(), b.three()), (2, 1, three("new", "new", "new")));
        let body = b.fake.lock().unwrap().bodies[0].clone();
        assert_eq!((body["refresh_token"].as_str(), body["scope"].as_str()), (Some("rt-old-invented"), Some("user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins user:voice")));
        assert_eq!((b.look().await, b.asked()), (0, 1));
        let one = Bench::new(60, &["alpha"]).await;
        assert_eq!((one.look().await, one.asked(), one.has("alpha")), (0, 0, "old".into()));
        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        b.answers(Some((200, json!({ "access_token": "at-short-invented", "refresh_token": "rt-short-invented", "expires_in": 1500 }), None)));
        for _ in 0..5 { b.look().await; }
        assert_eq!((b.asked(), b.three()), (1, three("short", "short", "short")));
        b.pass(RENEWED_SECS);
        assert_eq!((b.look().await, b.asked()), (0, 2));
    }

    /// An engine the provider refused empties its own sign-in: it gets the living one at the next look, as does a workspace that is alone
    /// with a sign-in the owner has renewed. The store's is over as well — it is renewed, for no engine is left to do it. A workspace where
    /// the owner signed out (no sign-in in the file, or no file) is left so.
    #[tokio::test]
    async fn a_workspace_left_without_a_sign_in_is_healed() {
        let b = Bench::new(3 * HOUR as i64, &["alpha", "beta", "gamma"]).await;
        b.put("alpha", &creds("alpha", now() + 8 * HOUR));
        b.put("beta", &emptied_one());
        b.put("gamma", "{\"mcpOAuth\":{}}");
        assert_eq!((b.look().await, b.has("beta"), b.file("gamma")), (1, "alpha".into(), json!({ "mcpOAuth": {} })));
        let one = Bench::new(60, &["alpha"]).await;
        one.put("alpha", &emptied_one());
        one.signs_in("owner").await;
        assert_eq!((one.look().await, one.has("alpha"), one.asked()), (1, "owner".into(), 0));
        one.incus.lock().unwrap().files.clear();
        assert_eq!(one.look().await, 0);
        // stopped for so long that the store does not remember its token any more
        let b = Bench::new(3 * HOUR as i64, &["alpha", "beta"]).await;
        b.put("beta", &creds("ancient", now() - 40 * 24 * HOUR));
        assert_eq!((b.look().await, b.three(), b.asked()), (1, three("old", "old", "old"), 0));
        // (so is one whose engine has just been refused with it: it is not put back for its last minutes)
        for left in [-600, 4 * 60] {
            let one = Bench::new(left, &["alpha"]).await;
            one.put("alpha", &emptied_one());
            assert_eq!((one.look().await, one.has("alpha"), one.asked()), (1, "new".into(), 1), "{left}");
        }
    }

    /// The provider refuses the token — because an engine used it a moment before and has not written its copy yet: nothing is said, the
    /// next look finds that copy. No such copy — the sign-in is dead: said once, the provider asked no more; the mark stands while the access
    /// token still works. The owner's check tries again; the mark goes with a renewal that goes through, or with the owner's new sign-in.
    #[tokio::test]
    async fn a_refusal_is_believed_at_the_second_look() {
        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        b.answers(refusal());
        assert_eq!((b.look().await, b.asked(), b.marked()), (0, 1, false));
        b.put("alpha", &creds("alpha", now() + 8 * HOUR));
        b.put("beta", &emptied_one());
        assert_eq!((b.look().await, b.asked(), b.marked(), b.has("beta")), (1, 1, false, "alpha".into()));

        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        b.answers(refusal());
        for _ in 0..3 { assert_eq!((b.look().await, b.marked()), (0, false), "a look that comes at once — a chat has started — is not the second one"); }
        for _ in 0..3 { assert_eq!(b.minute().await, 0); }
        assert_eq!((b.asked(), b.marked(), b.feed("sign in again")), (1, true, 1));
        assert!(b.s.account(&b.a.id).unwrap().public()["needs_login"].get("token").is_none(), "what was refused is the core's to know");
        assert_eq!((b.limits().await, b.marked(), b.asked()), (None, true, 2), "the access token has minutes still");
        b.answers(None);
        assert_eq!((b.limits().await, b.marked(), b.asked()), (None, false, 3));
        b.until(|b| b.three() == three("new", "new", "new")).await;
        b.answers(refusal()); b.all(&creds("old", now() + 20 * 60)); b.pass(RENEWED_SECS); forget(&b.s.cfg.state_dir, &b.a.id);
        for _ in 0..2 { b.minute().await; }
        assert!(b.marked());
        b.signs_in("owner").await;
        assert_eq!((b.look().await, b.marked(), b.three()), (2, false, three("owner", "owner", "owner")));
    }

    /// The mark of a sign-in that turned out to live goes with the copy that says so.
    #[tokio::test]
    async fn a_newer_copy_takes_a_false_mark_off() {
        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        b.answers(refusal());
        for _ in 0..2 { b.minute().await; }
        assert!(b.marked());
        b.put("alpha", &creds("alpha", now() + 8 * HOUR));
        assert_eq!((b.look().await, b.marked(), b.has("beta")), (1, false, "alpha".into()));
    }

    /// There may be a later copy than the store's: an engine has renewed it and the provider does not say whose it is, or the workspace cannot
    /// be read. The used-up token is not sent, not even at the owner's word; the answer comes — everybody has the living one. For a workspace
    /// that cannot be read the core waits ten minutes, for the word on a copy that works — as long as it does.
    #[tokio::test]
    async fn a_renewal_waits_while_there_may_be_a_later_copy() {
        for unread in [false, true] {
            let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
            b.put("alpha", &creds("alpha", now() + 8 * HOUR));
            b.put("beta", &emptied_one());
            b.answers(refusal());
            let doubt = |on: bool| { b.fake.lock().unwrap().profile_code = (on && !unread).then_some(503); let mut f = b.incus.lock().unwrap(); if on && unread { f.pull_fails.insert("ws-admin-alpha".into()); } else { f.pull_fails.clear(); } };
            doubt(true);
            for _ in 0..if unread { 3 } else { 100 } { b.minute().await; }
            b.s.signin_refused(&b.a.id, "at-old-invented");
            { let mut f = b.fake.lock().unwrap(); f.strict_usage = true; } b.denies("old", usize::MAX);
            assert_eq!((b.limits().await.as_deref(), b.asked(), b.marked(), b.kept()), (Some(MSG_LATER.now()), 0, false, "old".into()), "unread: {unread}");
            doubt(false); b.pass(SILENT_MAX_SECS);
            assert_eq!((b.look().await, b.three(), b.asked()), (1, three("alpha", "alpha", "alpha"), 0), "unread: {unread}");
        }
        let b = Bench::new(20 * 60, &["alpha", "beta", "gamma"]).await;
        b.incus.lock().unwrap().pull_fails.insert("ws-admin-gamma".into());
        assert_eq!((b.look().await, b.asked()), (0, 0));
        b.pass(UNREAD_SECS);
        assert_eq!((b.look().await, b.three(), b.has("gamma")), (2, three("new", "new", "new"), "old".into()));
        // (one that has been so for long does not use up the wait for another)
        b.all(&creds("next", now() + 20 * 60)); b.pass(RENEWED_SECS);
        assert_eq!((b.look().await, b.asked()), (0, 1), "with another sign-in in the store the wait begins anew");
        b.pass(UNREAD_SECS); b.incus.lock().unwrap().pull_fails.insert("ws-admin-alpha".into());
        assert_eq!((b.look().await, b.asked()), (0, 1));
        b.pass(UNREAD_SECS);
        assert_eq!((b.look().await, b.sent()), (1, vec!["old".to_string(), "next".into()]));
        // refused already, and then a workspace cannot be read
        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        b.answers(refusal());
        b.look().await;
        b.incus.lock().unwrap().pull_fails.insert("ws-admin-alpha".into());
        for _ in 0..3 { b.minute().await; assert!(!b.marked()); }
        b.pass(UNREAD_SECS);
        b.look().await;
        assert_eq!((b.marked(), b.asked()), (true, 1));
    }

    /// The provider refuses an access token once: the core's own new one goes to the workspaces all the same, an engine's is asked about again
    /// five minutes later.
    #[tokio::test]
    async fn one_refusal_of_an_access_token_is_not_the_last_word() {
        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        b.denies("new", 1);
        assert_eq!((b.look().await, b.three(), b.look().await, b.asked(), b.marked()), (2, three("new", "new", "new"), 0, 1, false));
        let b = Bench::new(3 * HOUR as i64, &["alpha", "beta"]).await;
        b.put("alpha", &creds("alpha", now() + 8 * HOUR));
        b.denies("alpha", 1);
        for _ in 0..3 { assert_eq!((b.look().await, b.kept(), b.feed("was not accepted")), (0, "old".into(), 0)); }
        b.pass(REFUSED_SECS);
        assert_eq!((b.look().await, b.three()), (1, three("alpha", "alpha", "alpha")));
    }

    /// The owner has ended the sign-in at the provider, or an engine signed out for everybody: by its time it would be good for hours. The core
    /// does not put it back where the engines have emptied it, but finds out and says so, once; alone in a workspace, too. An access token
    /// the provider takes no more is renewed at once.
    #[tokio::test]
    async fn a_sign_in_the_provider_has_ended_is_not_put_back() {
        for running in [&["alpha", "beta"][..], &["beta"][..]] {
            let b = Bench::new(5 * HOUR as i64, running).await;
            b.put("alpha", "{}"); b.put("beta", &emptied_one());
            // (it worked a while ago, and the core knows that)
            assert_eq!((b.look().await, b.has("beta")), (1, "old".into()), "{running:?}");
            b.put("beta", &emptied_one());
            b.denies("old", usize::MAX); b.answers(refusal());
            for _ in 0..10 { assert_eq!((b.minute().await, b.file("beta")["claudeAiOauth"]["refreshToken"].clone()), (0, json!("")), "{running:?}"); }
            assert_eq!((b.asked(), b.marked(), b.feed("sign in again")), (1, true, 1), "{running:?}");
            assert_eq!(b.fake.lock().unwrap().profiles, 2, "{running:?}: known to be dead, it is not asked about");
        }
        let b = Bench::new(5 * HOUR as i64, &["alpha", "beta"]).await;
        { let mut f = b.fake.lock().unwrap(); f.strict_usage = true; } b.denies("old", usize::MAX);
        assert_eq!(b.s.account_limits(&b.a.id, false).await.error.as_deref(), Some(MSG_SHARED.now()));
        assert_eq!((b.look().await, b.three(), b.asked()), (2, three("new", "new", "new"), 1));
    }

    /// A renewal that comes to nothing — the provider is down, answers something else — is tried again with growing pauses and told once;
    /// the provider back, the sign-in is renewed, and the pauses of the former token are not the next one's. At the owner's word — at once,
    /// for all the workspaces.
    #[tokio::test]
    async fn a_renewal_that_came_to_nothing_is_tried_again() {
        for code in [503, 403, 404] {
            let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
            b.answers(Some((code, json!({}), None)));
            for _ in 0..5 { b.look().await; }
            assert_eq!((b.asked(), b.feed("was not renewed ahead of time")), (1, 1), "{code}: a pause between");
            for n in 2..5 { b.pass(900); b.look().await; assert_eq!((b.asked(), b.feed("was not renewed ahead of time")), (n, 1), "{code}"); }
            let pause = || b.s.signin_watch(&b.a.id, |w| w.trouble[0].2) - now();
            assert!((400..=480).contains(&pause()), "{code}: and the pause grows");
            // an engine has renewed it meanwhile; hours later that one is due, and the pauses begin anew
            b.all(&creds("engines", now() + 20 * 60));
            b.look().await;
            assert_eq!((b.asked(), b.feed("was not renewed ahead of time"), pause() <= 60), (5, 2, true), "{code}");
            b.answers(None); b.pass(900);
            assert_eq!((b.look().await, b.three(), b.marked()), (2, three("new", "new", "new"), false), "{code}");
            assert!(b.s.account(&b.a.id).unwrap().login_unknown.is_none());
            b.all(&creds("next", now() + 20 * 60)); b.pass(RENEWED_SECS); b.answers(Some((code, json!({}), None)));
            b.look().await;
            assert_eq!((b.asked(), b.feed("was not renewed ahead of time")), (7, 3), "{code}");
        }
        let b = Bench::new(30, &["alpha", "beta"]).await;
        b.answers(Some((503, json!({}), None)));
        b.look().await;
        assert!(b.limits().await.unwrap().contains("503"));
        b.answers(None);
        assert_eq!(b.limits().await, None);
        b.until(|b| b.three() == three("new", "new", "new")).await;
        assert_eq!(b.asked(), 3);
    }

    /// A workspace writes a sign-in with later times that does not work, or that is another account's: it goes to nobody, the store does not
    /// take it — at a look or at a reading of the limits —, it is said once; without the provider's answer nothing is decided.
    #[tokio::test]
    async fn a_copy_goes_to_others_by_the_providers_word_alone() {
        let b = Bench::new(3 * HOUR as i64, &["alpha", "beta", "gamma"]).await;
        for tag in ["junk", "other"] {
            b.put("alpha", &creds(tag, now() + 6 * 24 * HOUR));
            for _ in 0..3 { assert_eq!((b.look().await, b.limits().await, b.kept(), b.has("beta")), (0, None, "old".into(), "old".into()), "{tag}"); }
        }
        assert_eq!(b.feed("was not accepted"), 1, "another account's; one refusal may be a moment's");
        b.put("alpha", &creds("junk", now() + 6 * 24 * HOUR)); b.pass(REFUSED_SECS);
        for _ in 0..3 { b.look().await; }
        assert_eq!((b.feed("was not accepted"), b.kept()), (2, "old".into()));
        let asked = b.fake.lock().unwrap().profiles;
        b.put("alpha", &named("alpha", now() + 8 * HOUR, Some("org-1"), "acc-2"));
        assert_eq!((b.look().await, b.kept(), b.fake.lock().unwrap().profiles), (0, "old".into(), asked), "its own file says it is another's");
        b.put("alpha", &creds("other", now() + 8 * HOUR)); b.s.signin_watch(&b.a.id, |w| w.said.clear());
        b.fake.lock().unwrap().profile_code = Some(200);
        assert_eq!((b.look().await, b.kept()), (0, "old".into()), "an answer that names nobody is none");
        b.fake.lock().unwrap().profile_code = None;
        b.put("alpha", &named("alpha", now() + 8 * HOUR, None, "acc-1"));
        b.fake.lock().unwrap().people = false;
        assert_eq!((b.look().await, b.kept()), (0, "old".into()), "no answer");
        b.fake.lock().unwrap().people = true; b.pass(60);
        assert_eq!((b.look().await, b.has("beta"), b.has("gamma")), (2, "alpha".into(), "alpha".into()));
        let asked = b.fake.lock().unwrap().profiles;
        for _ in 0..3 { b.look().await; }
        assert_eq!(b.fake.lock().unwrap().profiles, asked, "a word once given is remembered");
    }

    /// The owner signed in to another account in alpha's terminal: the looks leave it there and go on with the others; a chat started in
    /// alpha with this account gets this account's. A sign-in that cannot be renewed where it lies gives way.
    #[tokio::test]
    async fn another_accounts_sign_in_is_left_until_a_chat_starts_there() {
        let b = Bench::new(20 * 60, &["alpha", "beta", "gamma"]).await;
        b.put("alpha", &named("other", now() + 2 * HOUR, Some("org-2"), "acc-2"));
        assert_eq!((b.look().await, b.look().await, b.three()), (2, 0, three("new", "other", "new")));
        b.start("alpha").await;
        assert_eq!((b.has("alpha"), b.look().await), ("new".into(), 0));
        let mut bare = login("new", now() + 9 * HOUR); bare["claudeAiOauth"]["refreshToken"] = json!("");
        b.put("alpha", &bare.to_string());
        assert_eq!((b.look().await, b.three()), (1, three("new", "new", "new")));
        // its file does not say whose it is, the provider does: nobody there holds this account's, so its engine will not renew it
        let b = Bench::new(-600, &["alpha", "beta"]).await;
        b.put("alpha", &creds("other", now() + 2 * HOUR)); b.put("beta", &emptied_one());
        assert_eq!((b.look().await, b.three()), (1, three("new", "other", "new")));
        // and an engine beside it is alone with this account's: it renews its own
        let b = Bench::new(-600, &["alpha", "beta"]).await;
        b.put("alpha", &creds("other", now() + 2 * HOUR));
        assert_eq!((b.look().await, b.asked()), (0, 0));
        let one = Bench::new(-600, &["alpha"]).await;
        one.put("alpha", &creds("other", now() + 2 * HOUR));
        assert_eq!((one.limits().await, one.kept(), one.has("alpha")), (None, "new".into(), "other".into()));
    }

    /// An account made before identities gets its own from the provider's answer to the store's copy — once, and then another account's copy is
    /// known for what it is.
    #[tokio::test]
    async fn an_account_without_an_identity_gets_one() {
        let b = Bench::new(3 * HOUR as i64, &["alpha", "beta"]).await;
        b.s.account_change(&b.a.id, |x| { x.identity = None; true }).unwrap();
        for _ in 0..3 { b.look().await; }
        assert_eq!((b.s.account(&b.a.id).unwrap().identity.as_deref(), b.fake.lock().unwrap().profiles), (Some("org-1/acc-1"), 1));
        b.put("alpha", &creds("other", now() + 8 * HOUR));
        assert_eq!((b.look().await, b.three()), (0, three("old", "other", "old")));
    }

    /// So it does when nobody could be asked about the store's copy: from the one that is taken.
    #[tokio::test]
    async fn an_account_without_an_identity_gets_that_of_the_copy_taken() {
        let b = Bench::new(-600, &["alpha", "beta"]).await;
        b.s.account_change(&b.a.id, |x| { x.identity = None; true }).unwrap();
        b.put("alpha", &creds("alpha", now() + 8 * HOUR));
        assert_eq!((b.look().await, b.three()), (1, three("alpha", "alpha", "alpha")));
        assert_eq!(b.s.account(&b.a.id).unwrap().identity.as_deref(), Some("org-1/acc-1"));
    }

    /// A profile that never answers is asked with pauses; the owner's new sign-in needs no word of it.
    #[tokio::test]
    async fn a_silent_provider_is_asked_with_pauses() {
        let b = Bench::new(5 * HOUR as i64, &["alpha", "beta"]).await;
        b.fake.lock().unwrap().profile_code = Some(403);
        b.put("alpha", &creds("alpha", now() + 8 * HOUR));
        for _ in 0..30 { b.pass(60); assert_eq!(b.look().await, 0); }
        let asked = b.fake.lock().unwrap().profiles;
        assert!((4..=8).contains(&asked), "half an hour, {asked} questions");
        b.signs_in("owner").await;
        assert_eq!((b.look().await, b.three()), (1, three("owner", "alpha", "owner")), "(whose alpha's is, nobody has said)");
        // nor does its silence take back what it has said
        b.put("beta", &emptied_one());
        assert_eq!((b.minute().await, b.has("beta")), (1, "owner".into()));
        b.start("alpha").await;
        assert_eq!(b.has("alpha"), "owner");
    }

    /// Only the sign-in travels: a workspace's own sign-ins to MCP servers stay, and go to nobody — by the look and by the start of a chat.
    #[tokio::test]
    async fn what_else_the_engine_keeps_in_the_file_is_the_workspaces() {
        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        let with = |who: &str, mut v: Value| { v["mcpOAuth"] = json!({ "srv": who }); v.to_string() };
        b.put("alpha", &with("alpha", login("alpha", now() + 8 * HOUR)));
        b.put("beta", &with("beta", login("old", now() + 20 * 60)));
        assert_eq!((b.look().await, b.has("beta"), b.file("beta")["mcpOAuth"].clone(), b.file("alpha")["mcpOAuth"].clone()), (1, "alpha".into(), json!({ "srv": "beta" }), json!({ "srv": "alpha" })));
        assert!(!stored(&b.s, &b.a.id, &format!("file:{NAME}")).contains("mcpOAuth"));
        b.put("beta", &with("beta", login("old", now() + 20 * 60)));
        b.start("beta").await;
        assert_eq!((b.has("beta"), b.file("beta")["mcpOAuth"].clone()), ("alpha".into(), json!({ "srv": "beta" })));
        assert_eq!(login_for(Grant::Codex, Some("{\"a\":1}"), "{\"b\":2}"), "{\"b\":2}");
    }

    /// The provider has given a new token and the store does not take it: the workspaces have it, and the store gets it from them; the same with
    /// one an engine has renewed. A store that takes nothing at all is found out before the token is used.
    #[tokio::test]
    async fn a_new_token_is_not_lost_with_the_store() {
        let full = |b: &Bench, on: &str| { let db = rusqlite::Connection::open(b.s.cfg.db_path()).unwrap(); db.execute_batch(&format!("CREATE TRIGGER full BEFORE INSERT ON {on} BEGIN SELECT RAISE(ABORT, 'disk full (invented)'); END;")).unwrap(); db };
        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        let db = full(&b, "secrets WHEN NEW.key = 'file:.credentials.json'");
        assert_eq!((b.look().await, b.three()), (2, three("old", "new", "new")));
        db.execute_batch("DROP TRIGGER full").unwrap();
        assert_eq!((b.look().await, b.kept(), b.asked(), b.marked()), (0, "new".into(), 1, false));
        for beta in [creds("old", now() + 3 * HOUR), emptied_one()] {
            let b = Bench::new(3 * HOUR as i64, &["alpha", "beta"]).await;
            full(&b, "secrets");
            b.put("alpha", &creds("alpha", now() + 8 * HOUR)); b.put("beta", &beta);
            assert_eq!((b.look().await, b.look().await, b.three()), (1, 0, three("old", "alpha", "alpha")));
        }
        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        full(&b, "kv");
        assert_eq!((b.look().await, b.asked()), (0, 0));
    }

    /// A new token that ends sooner than the one it replaced would have: the used-up one does not come back for its later times. Nor do the
    /// store's own tokens with another time in the file count for a later copy.
    #[tokio::test]
    async fn a_used_up_token_does_not_come_back() {
        let b = Bench::new(25 * 60, &["alpha", "beta"]).await;
        b.answers(Some((200, json!({ "access_token": "at-new-invented", "refresh_token": "rt-new-invented", "expires_in": 900 }), None)));
        assert_eq!((b.look().await, b.three()), (2, three("new", "new", "new")));
        b.put("beta", &creds("old", now() + 25 * 60)); b.put("alpha", &creds("new", now() + 6 * 24 * HOUR));
        assert_eq!((b.look().await, b.three()), (1, three("new", "new", "new")));
        let ends = parse(&stored(&b.s, &b.a.id, &format!("file:{NAME}"))).unwrap()["claudeAiOauth"]["expiresAt"].as_u64().unwrap() / 1000;
        assert!(ends <= now() + 900);
        b.pass(RENEWED_SECS); b.answers(refusal());
        b.put("beta", &creds("old", now() + 25 * 60));
        b.look().await;
        assert_eq!((b.kept(), b.sent()), ("new".into(), vec!["old".to_string(), "new".into()]));
    }

    /// The store's copy is over, and so is a later one an engine has left: it is that one that lives. It is renewed first and then asked about.
    /// Another account's goes back to its workspace; a worthless one is thrown away; then it is the store's turn.
    #[tokio::test]
    async fn a_later_copy_that_is_over_is_renewed_and_then_asked_about() {
        let given = |tag: &str| Some((200, json!({ "access_token": format!("at-{tag}-invented"), "refresh_token": format!("rt-{tag}-invented"), "expires_in": 28800 }), None));
        let b = Bench::new(-9 * HOUR as i64, &["alpha", "beta"]).await;
        b.put("alpha", &creds("alpha", now() - 600));
        assert_eq!((b.look().await, b.sent(), b.three()), (2, vec!["alpha".to_string()], three("new", "new", "new")));
        for tag in ["other", "junk"] {
            let b = Bench::new(-600, &["alpha", "beta", "gamma"]).await;
            b.put("alpha", &creds(tag, now() - 300));
            b.answers(if tag == "junk" { refusal() } else { given("other2") });
            assert_eq!((b.look().await, b.sent(), b.kept(), b.has("beta")), (0, vec![tag.to_string()], "old".into(), "old".into()), "{tag}");
            b.answers(None);
            let alpha = if tag == "junk" { "new" } else { "other2" };
            b.look().await;
            assert_eq!((b.sent(), b.three(), b.marked()), (vec![tag.to_string(), "old".into()], three("new", alpha, "new"), false), "{tag}");
        }
        // the provider is silent: the copy goes back renewed, and is asked about later
        let b = Bench::new(-600, &["alpha", "beta"]).await;
        b.put("alpha", &creds("alpha", now() - 300));
        b.fake.lock().unwrap().people = false;
        assert_eq!((b.look().await, b.three()), (0, three("old", "new", "old")));
        b.fake.lock().unwrap().people = true; b.pass(60);
        assert_eq!((b.look().await, b.sent(), b.three()), (1, vec!["alpha".to_string()], three("new", "new", "new")));
        // silent, and the copy has nowhere to go back to: an engine has emptied the file meanwhile. The core keeps it, through a restart too
        let b = Bench::new(-600, &["alpha", "beta"]).await;
        b.put("alpha", &creds("alpha", now() - 300));
        { let mut f = b.fake.lock().unwrap(); f.people = false; f.delay_ms = 400; }
        let look = b.looks();
        b.until(|b| b.asked() == 1).await;
        b.put("alpha", &emptied_one());
        assert_eq!((look.await.unwrap(), b.kept(), b.file("alpha")["claudeAiOauth"]["refreshToken"].clone()), (0, "old".into(), json!("")));
        forget(&b.s.cfg.state_dir, &b.a.id);
        assert_eq!((b.look().await, b.asked()), (0, 1), "nothing else is sent while it waits for a word");
        b.fake.lock().unwrap().people = true; b.pass(60);
        assert_eq!((b.look().await, b.asked(), b.three()), (2, 1, three("new", "new", "new")));
        assert!(!b.s.store.list_secret_keys(&format!("account:{}", b.a.id)).unwrap().iter().any(|k| k.ends_with(".late")));
        // tried in vain — no refusal, but no token either — it lets the store's have its turn
        let b = Bench::new(-600, &["alpha", "beta"]).await;
        b.put("alpha", &creds("late", now() - 300));
        b.answers(Some((403, json!({}), None)));
        for _ in 0..4 { b.look().await; b.pass(900); }
        assert_eq!((b.sent().join(" "), b.has("alpha")), ("late late late old".into(), "late".into()));
        b.answers(None);
        assert_eq!((b.look().await, b.three()), (2, three("new", "new", "new")));
        // one that cannot be read may have a later one still
        let b = Bench::new(-600, &["alpha", "beta", "gamma"]).await;
        b.put("alpha", &creds("alpha", now() - 300));
        b.incus.lock().unwrap().pull_fails.insert("ws-admin-gamma".into());
        assert_eq!((b.look().await, b.asked()), (0, 0));
        b.pass(UNREAD_SECS);
        assert_eq!((b.look().await, b.sent()), (2, vec!["alpha".to_string()]));
        // alone, it is its engine's to renew
        let one = Bench::new(-600, &["alpha"]).await;
        one.put("alpha", &creds("alpha", now() - 300));
        assert_eq!((one.look().await, one.asked(), one.kept()), (0, 0, "old".into()));
    }

    /// A workspace that takes its time, or a provider that does, holds up neither the others nor the start of a chat elsewhere. A command that
    /// never ends is cancelled. Of two that write in one place the later finds the former's copy.
    #[tokio::test]
    async fn nobody_is_held_up() {
        let b = Bench::new(3 * HOUR as i64, &["alpha", "beta", "gamma"]).await;
        let free = || refresh_lock(&b.s.cfg.state_dir, &b.a.id).try_lock().is_ok();
        b.put("beta", &creds("beta", now() + 8 * HOUR));
        b.incus.lock().unwrap().push_delay_ms = 700;
        let look = b.looks();
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(free(), "the copies are put without the lock");
        assert_eq!(look.await.unwrap(), 2);
        b.incus.lock().unwrap().push_delay_ms = 0;
        b.fake.lock().unwrap().profile_delay_ms = 700; b.put("beta", &creds("slow", now() + 8 * HOUR));
        let look = b.looks();
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(free(), "the provider is asked without the lock");
        assert_eq!(look.await.unwrap(), 2);

        b.incus.lock().unwrap().hang.insert("ws-admin-alpha".into());
        b.fake.lock().unwrap().profile_delay_ms = 0; b.put("beta", &creds("beta2", now() + 8 * HOUR));
        assert_eq!((b.look().await, b.three(), b.has("gamma")), (1, three("beta2", "slow", "beta2"), "beta2".into()));
        assert_eq!(b.incus.lock().unwrap().cancelled, 1);
        b.incus.lock().unwrap().hang.clear();
        assert_eq!((b.look().await, b.has("alpha")), (1, "beta2".into()));

        // a chat starts in a workspace that is never written: the others start, and the looks go on
        b.incus.lock().unwrap().files.remove(&("ws-admin-gamma".to_string(), b.path()));
        b.incus.lock().unwrap().push_delay_ms = 3_600_000;
        let start = { let (s, id) = (b.s.clone(), b.a.id.clone()); tokio::spawn(async move { s.account_session_env("gamma", &id).await.map(|_| ()) }) };
        tokio::time::sleep(Duration::from_millis(400)).await;
        b.incus.lock().unwrap().push_delay_ms = 0;
        let t = std::time::Instant::now();
        b.start("beta").await;
        b.put("beta", &creds("beta3", now() + 8 * HOUR));
        assert_eq!((b.look().await, b.three()), (1, three("beta3", "beta3", "beta3")));
        assert!(t.elapsed() < Duration::from_secs(3));
        start.abort();

        b.incus.lock().unwrap().exec_delay.insert("ws-admin-alpha".into(), 300);
        let was = b.file("alpha").to_string();
        b.put("alpha", &was);
        let write = |tag: &str| { let (s, a, was, text) = (b.s.clone(), b.a.clone(), was.clone(), creds(tag, now() + 8 * HOUR)); tokio::spawn(async move { s.signin_put(&a, Grant::Claude, "ws-admin-alpha", Some(&was), &text, PUT_SECS).await.unwrap() }) };
        let first = write("first");
        tokio::time::sleep(Duration::from_millis(100)).await;
        let second = write("second");
        assert_eq!((first.await.unwrap(), second.await.unwrap(), b.has("alpha")), (true, false, "first".into()));
    }

    /// A chat starts: with the living copy, though the look has not come yet; over a sign-in others hold that is over, the core renews it before
    /// their engines and the new one would all do it at once. The one an engine in that workspace has renewed meanwhile stays, as does one
    /// there is no word on yet; what the provider refuses does not.
    #[tokio::test]
    async fn a_chat_starts_with_a_sign_in_that_works() {
        let b = Bench::new(3 * HOUR as i64, &["alpha", "beta"]).await;
        b.put("alpha", &creds("alpha", now() + 8 * HOUR));
        b.start("beta").await;
        assert_eq!((b.three(), b.asked()), (three("alpha", "alpha", "alpha"), 0));

        let b = Bench::new(-600, &["alpha", "beta"]).await;
        b.incus.lock().unwrap().files.remove(&("ws-admin-beta".to_string(), b.path()));
        b.start("beta").await;
        assert_eq!((b.kept(), b.has("beta"), b.asked()), ("new".into(), "new".into(), 1));
        b.until(|b| b.has("alpha") == "new").await;

        let one = Bench::new(-600, &["alpha"]).await;
        one.start("alpha").await;
        assert_eq!((one.has("alpha"), one.asked()), ("old".into(), 0), "alone, the engine there renews it");

        // between the reading of the file and its writing
        let b = Bench::new(3 * HOUR as i64, &["alpha"]).await;
        b.put("alpha", &emptied_one());
        b.incus.lock().unwrap().push_delay_ms = 400;
        let start = { let (s, id) = (b.s.clone(), b.a.id.clone()); tokio::spawn(async move { s.account_session_env("alpha", &id).await.map(|_| ()) }) };
        tokio::time::sleep(Duration::from_millis(200)).await;
        b.put("alpha", &creds("alive", now() + 8 * HOUR));
        start.await.unwrap().unwrap();
        assert_eq!(b.has("alpha"), "alive");

        let b = Bench::new(3 * HOUR as i64, &["alpha"]).await;
        b.fake.lock().unwrap().people = false;
        b.put("alpha", &creds("alive", now() + 8 * HOUR));
        b.start("alpha").await;
        assert_eq!((b.has("alpha"), b.kept()), ("alive".into(), "old".into()));
        b.put("alpha", &creds("junk", now() + 8 * HOUR));
        b.fake.lock().unwrap().people = true;
        b.start("alpha").await;
        assert_eq!(b.has("alpha"), "junk", "one refusal may be a moment's");
        b.pass(REFUSED_SECS);
        b.start("alpha").await;
        assert_eq!(b.has("alpha"), "old");
    }

    /// The owner signs in anew — for a right the former sign-in had not, say — while an engine has just renewed the former: that one, though it
    /// works, gives way everywhere. Later ones of the engines are taken as ever.
    #[tokio::test]
    async fn the_owners_new_sign_in_goes_before_the_former() {
        let b = Bench::new(3 * HOUR as i64, &["alpha", "beta"]).await;
        b.put("alpha", &creds("former", now() + 8 * HOUR - 60));
        b.signs_in("owner").await;
        assert_eq!((b.look().await, b.three()), (2, three("owner", "owner", "owner")));
        b.put("alpha", &creds("later", now() + 9 * HOUR));
        assert_eq!((b.look().await, b.three()), (1, three("later", "later", "later")));
        // gamma was stopped all the time; started, its engine renews the former one before the look comes — or it is over by then. The core
        // was started anew meanwhile
        for left in [10 * HOUR as i64, -60] {
            b.incus.lock().unwrap().running = ["alpha", "beta", "gamma"].iter().map(|p| format!("ws-admin-{p}")).collect();
            b.put("gamma", &creds("former2", (now() as i64 + left) as u64));
            forget(&b.s.cfg.state_dir, &b.a.id);
            assert_eq!((b.look().await, b.three(), b.has("gamma")), (1, three("later", "later", "later"), "later".into()), "{left}");
            // from here on it has the owner's, and what its engine makes of that is taken
            b.put("gamma", &creds("gamma", now() + 11 * HOUR));
            assert_eq!((b.look().await, b.kept()), (2, "gamma".into()), "{left}");
            b.all(&creds("later", now() + 9 * HOUR));
            b.signs_in("owner").await;
            for p in ["alpha", "beta"] { b.start(p).await; }
            b.all(&creds("later", now() + 9 * HOUR));
        }
        // the engine has renewed the former one while the owner's was on its way there: the place has not had it
        let b = Bench::new(3 * HOUR as i64, &["alpha", "beta"]).await;
        b.signs_in("owner").await;
        b.incus.lock().unwrap().push_delay_ms = 300;
        let look = b.looks();
        tokio::time::sleep(Duration::from_millis(150)).await;
        b.put("alpha", &creds("former", now() + 9 * HOUR));
        assert_eq!((look.await.unwrap(), b.has("alpha")), (1, "former".into()));
        b.incus.lock().unwrap().push_delay_ms = 0;
        assert_eq!((b.look().await, b.three()), (1, three("owner", "owner", "owner")));
        // nor has a place whose command never ended — unless it did its work after all: that is seen at the next look
        for came in [false, true] {
            let b = Bench::new(3 * HOUR as i64, &["alpha", "beta"]).await;
            b.incus.lock().unwrap().hang.insert("ws-admin-alpha".into());
            b.signs_in("owner").await;
            assert_eq!((b.look().await, b.has("alpha")), (1, "old".into()));
            b.incus.lock().unwrap().hang.clear();
            if came { b.put("alpha", &creds("owner", now() + 8 * HOUR)); b.look().await; }
            b.put("alpha", &creds("next", now() + 9 * HOUR));
            let all = if came { "next" } else { "owner" };
            assert_eq!((b.look().await, b.three()), (1, three(all, all, all)), "{came}");
        }
    }

    /// A workspace puts a stranger's refresh token beside an access token of ours, which is all the provider is asked with: what that brings
    /// is a stranger's, and goes no further; the store goes back to what it had. With Codex the new token says itself whose it is, and
    /// whatever else is written in a copy stays where it was.
    #[tokio::test]
    async fn a_strangers_refresh_token_goes_no_further() {
        let b = Bench::new(3 * HOUR as i64, &["alpha", "beta", "gamma"]).await;
        let mut mixed = login("mine", now() + 20 * 60); mixed["claudeAiOauth"]["refreshToken"] = json!("rt-other-invented");
        b.put("alpha", &mixed.to_string());
        b.answers(Some((200, json!({ "access_token": "at-other2-invented", "refresh_token": "rt-other2-invented", "expires_in": 28800 }), None)));
        b.look().await;
        assert_eq!((b.sent(), b.kept(), b.has("beta"), b.feed("another account's")), (vec!["other".to_string()], "old".into(), "old".into(), 1));
        assert_eq!((b.minute().await, b.three(), b.has("gamma"), b.marked()), (1, three("old", "old", "old"), "old".into(), false));
        // the answer to a renewal may name the account itself: then nobody is asked
        let asked = b.fake.lock().unwrap().profiles;
        b.all(&creds("next", now() + 20 * 60));
        b.answers(Some((200, json!({ "access_token": "at-named-invented", "refresh_token": "rt-named-invented", "expires_in": 28800, "organization": { "uuid": "org-1" }, "account": { "uuid": "acc-1" } }), None)));
        assert_eq!((b.look().await, b.three(), b.fake.lock().unwrap().profiles - asked), (3, three("named", "named", "named"), 0));
        // nor does it when nobody runs with it any more
        let b = Bench::new(-600, &[]).await;
        let mut mixed = login("mine", now() - 60); mixed["claudeAiOauth"]["refreshToken"] = json!("rt-other-invented");
        b.s.keep_replaced(&format!("account:{}", b.a.id), NAME, &creds("old", now() - 600)).unwrap(); b.keep(&mixed.to_string());
        b.answers(Some((200, json!({ "access_token": "at-other2-invented", "refresh_token": "rt-other2-invented", "expires_in": 28800 }), None)));
        assert_eq!((b.limits().await.as_deref(), b.kept()), (Some(crate::limits::MSG_STRANGER.now()), "old".into()));
    }

    /// They need not wait for the next minute to get it.
    #[tokio::test]
    async fn the_owners_new_sign_in_goes_out_at_once() {
        let b = Bench::new(3 * HOUR as i64, &["alpha", "beta"]).await;
        b.s.start_signins_watch();
        b.signs_in("owner").await;
        b.until(|b| b.three() == three("owner", "owner", "owner")).await;
    }

    /// The page is closed while the core waits for the answer to a renewal the owner has asked for: the new token is not lost with it. A mark
    /// set while a living copy was on its way goes with it.
    #[tokio::test]
    async fn a_request_that_is_dropped_loses_no_token() {
        for running in [&["alpha", "beta"][..], &[]] {
            let b = Bench::new(-600, running).await;
            b.fake.lock().unwrap().delay_ms = 400;
            let page = { let (s, id) = (b.s.clone(), b.a.id.clone()); tokio::spawn(async move { s.account_limits(&id, true).await }) };
            tokio::time::sleep(Duration::from_millis(200)).await;
            page.abort();
            b.until(|b| b.asked() == 1).await;
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert_eq!((b.kept(), b.asked()), ("new".into(), 1), "{running:?}");
        }
        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        let old = b.s.login_stored(&b.a, NAME).unwrap();
        let _ = b.s.refused(&b.a, Grant::Claude, &old, RefreshRefusal::Revoked);
        assert!(b.marked());
        b.s.signin_taken(&b.a, Grant::Claude, "ws-admin-alpha", &creds("alpha", now() + 8 * HOUR), &old).await.unwrap();
        assert!(!b.marked());
    }

    /// Two looks at once (the minute's, and that of a chat's start): one renewal, and its sign-in is what everybody has.
    #[tokio::test]
    async fn two_looks_at_once_renew_once() {
        for _ in 0..5 {
            let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
            b.put("beta", &emptied_one());
            b.fake.lock().unwrap().delay_ms = 50;
            let (x, y) = (b.looks(), b.looks());
            assert_eq!((x.await.unwrap() + y.await.unwrap(), b.asked(), b.three()), (2, 1, three("new", "new", "new")));
        }
        // many chats start at once: one refusal, or one failure, is enough for all of them
        for (answer, delay) in [(refusal(), 100), (Some((503, json!({}), None)), 1000)] {
            let b = Bench::new(-600, &["alpha", "beta", "gamma"]).await;
            b.answers(answer); b.fake.lock().unwrap().delay_ms = delay;
            let t = std::time::Instant::now();
            let starts: Vec<_> = (0..6).map(|i| { let (s, id) = (b.s.clone(), b.a.id.clone()); tokio::spawn(async move { s.account_session_env(["alpha", "beta", "gamma"][i % 3], &id).await.map(|_| ()) }) }).collect();
            for s in starts { s.await.unwrap().unwrap(); }
            assert!(b.asked() == 1 && t.elapsed() < Duration::from_secs(3), "{} in {:?}", b.asked(), t.elapsed());
        }
        // the second of them, coming to its turn, gives nobody the sign-in it began with
        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        b.put("beta", &emptied_one());
        let lock = refresh_lock(&b.s.cfg.state_dir, &b.a.id);
        let first = lock.lock().await;
        let look = b.looks();
        tokio::time::sleep(Duration::from_millis(200)).await;
        b.keep(&creds("first", now() + 8 * HOUR));
        drop(first);
        assert_eq!((look.await.unwrap(), b.file("beta")["claudeAiOauth"]["refreshToken"].clone(), b.asked()), (0, json!(""), 0));
    }

    /// What the store has taken while the provider was asked, or while the core renewed, is not undone by the look.
    #[tokio::test]
    async fn the_owners_new_sign_in_is_not_undone() {
        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        b.fake.lock().unwrap().delay_ms = 500;
        let look = b.looks();
        tokio::time::sleep(Duration::from_millis(250)).await;
        b.signs_in("owner").await;
        assert_eq!((look.await.unwrap(), b.kept()), (0, "owner".into()));
        assert_eq!((b.look().await, b.three(), b.asked()), (2, three("owner", "owner", "owner"), 1));
        b.fake.lock().unwrap().profile_delay_ms = 500; b.put("alpha", &creds("alpha", now() + 8 * HOUR));
        let look = b.looks();
        tokio::time::sleep(Duration::from_millis(250)).await;
        b.signs_in("owner2").await;
        look.await.unwrap();
        assert_eq!(b.kept(), "owner2");
        let b = Bench::new(20 * 60, &["alpha", "beta"]).await;
        b.fake.lock().unwrap().delay_ms = 500;
        let look = b.looks();
        tokio::time::sleep(Duration::from_millis(250)).await;
        b.s.account_delete(&b.a.id).unwrap();
        look.await.unwrap();
        assert!(b.s.store.list_secret_keys(&format!("account:{}", b.a.id)).unwrap().is_empty());
    }

    /// Codex: the file says itself when it was renewed, so a new token that ends sooner is the later one; an access token of another ChatGPT
    /// account is not taken for this one's, whatever the rest of the file says.
    #[tokio::test]
    async fn codex_copies_are_told_apart() {
        let (n, day) = (now(), 86_400);
        let id = jwt(json!({ "https://api.openai.com/auth": { "chatgpt_account_id": "acc-1", "chatgpt_user_id": "user-1" } }));
        let file = |rt: &str, exp: u64, account: &str, id: &str, last: u64| json!({ "auth_mode": "chatgpt", "OPENAI_API_KEY": null, "tokens": { "id_token": id, "access_token": jwt(json!({ "exp": exp, "https://api.openai.com/auth": { "chatgpt_account_id": account } })), "refresh_token": format!("rt-{rt}-invented"), "account_id": "acc-1" }, "last_refresh": rfc3339_utc(last) }).to_string();
        let d = tempfile::tempdir().unwrap();
        let incus = Arc::new(Mutex::new(FakeIncus { running: ["alpha", "beta"].iter().map(|p| format!("ws-admin-{p}")).collect(), ..Default::default() }));
        let fake = Arc::new(Mutex::new(Fake::default()));
        let s = core(d.path(), incus.clone(), &fake).await;
        crate::tests::add_project(&s, "beta", 2);
        let a = s.account_create(AccountCreate { provider: "codex".into(), kind: "subscription".into(), label: "t".into(), env: Default::default(), files: [("auth.json".to_string(), file("old", n + 5 * day, "acc-1", &id, n - day))].into() }).unwrap();
        for p in ["alpha", "beta"] { s.account_session_env(p, &a.id).await.unwrap(); }
        let path = format!("{WS_DIR}/{}/auth.json", a.id);
        let put = |p: &str, text: &str| { incus.lock().unwrap().files.insert((format!("ws-admin-{p}"), path.clone()), text.as_bytes().to_vec()); };
        let has = |p: &str| name(&serde_json::from_slice::<Value>(&incus.lock().unwrap().files[&(format!("ws-admin-{p}"), path.clone())]).unwrap()["tokens"]["refresh_token"]);
        put("alpha", &file("alive", n + 2 * HOUR, "acc-1", &id, n));
        assert_eq!((s.signins_level().await.unwrap(), has("alpha"), has("beta")), (1, "alive".into(), "alive".into()));
        assert_eq!(s.account(&a.id).unwrap().identity.as_deref(), Some("acc-1/user-1"));
        put("alpha", &file("other", n + 5 * day, "acc-9", "not-a-token", n + 60));
        assert_eq!((s.signins_level().await.unwrap(), has("alpha"), has("beta")), (0, "other".into(), "alive".into()));
        // what else is written there stays there; a file Codex could not read goes nowhere
        let mut odd: Value = serde_json::from_str(&file("odd", n + 7 * day, "acc-1", &id, n + 90)).unwrap();
        odd["auth_mode"] = json!("agentIdentity"); odd["agent_identity"] = json!({ "workspace_id": "invented" });
        put("alpha", &odd.to_string());
        assert_eq!((s.signins_level().await.unwrap(), has("beta")), (1, "odd".into()));
        let beta: Value = serde_json::from_slice(&incus.lock().unwrap().files[&("ws-admin-beta".to_string(), path.clone())]).unwrap();
        assert_eq!((beta["auth_mode"].as_str(), beta.get("agent_identity")), (Some("chatgpt"), None));
        put("alpha", &file("unread", n + 8 * day, "acc-1", "not-a-token", n + 120));
        assert_eq!((s.signins_level().await.unwrap(), has("beta")), (0, "odd".into()));
        put("alpha", &file("third", n + 9 * day, "acc-1", &id, n + 150));
        assert_eq!((s.signins_level().await.unwrap(), has("beta")), (1, "third".into()));
        // over, and refused in the race with another engine: Codex leaves its file as it was
        put("alpha", &file("old", n + 5 * day, "acc-1", &id, n - day));
        assert_eq!((s.signins_level().await.unwrap(), has("alpha"), fake.lock().unwrap().token_calls), (1, "third".into(), 0));
        // so a dead one in a single workspace looks as if it lived: the owner's check finds it out
        incus.lock().unwrap().running = vec!["ws-admin-alpha".into()];
        let over = file("over", n - 600, "acc-1", &id, n - 9 * day);
        s.store.put_secret(&format!("account:{}", a.id), "file:auth.json", &over).unwrap(); put("alpha", &over);
        assert_eq!((s.account_limits(&a.id, false).await.error.as_deref(), s.signins_level().await.unwrap()), (Some(crate::limits::MSG_HANDED.now()), 0));
        fake.lock().unwrap().answer = Some((401, json!({ "error": { "code": "refresh_token_reused", "message": "invented" } }), None));
        assert!(s.account_limits(&a.id, true).await.error.unwrap().contains("sign in again") && s.account(&a.id).unwrap().needs_login.is_some());
    }

    /// The core is half an hour ahead of the engines: Claude Code renews at the end of the access token, Codex at the end of its own
    /// or eight days after the last renewal; a token whose time cannot be read is due.
    #[test]
    fn a_sign_in_is_due_half_an_hour_before_the_engines_would_renew_it() {
        let codex = |exp: u64, last: u64| json!({ "tokens": { "access_token": jwt(json!({ "exp": exp })) }, "last_refresh": rfc3339_utc(last) });
        let (n, day) = (now(), 86_400);
        for (g, v, due) in [
            (Grant::Claude, login("x", n + 29 * 60), true), (Grant::Claude, login("x", n + 31 * 60), false), (Grant::Claude, json!({}), true),
            (Grant::Codex, codex(n + 2 * day, n - 7 * day), false), (Grant::Codex, codex(n + 29 * 60, n - day), true), (Grant::Codex, codex(n + 2 * day, n - 8 * day + 20 * 60), true),
        ] { assert_eq!(g.due(&v, n), due, "{g:?} {v}"); }
    }

    /// The step itself, in a shell: the copy that was read is replaced by one move, a newer one stays, the spare copy goes; where there was
    /// no file, only while there is none; a step that did not come off is an error.
    #[test]
    fn a_copy_is_swapped_only_while_it_is_the_one_that_was_read() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        // (who the files belong to is the workspace's matter: `chown` here does what it is told)
        std::fs::create_dir(d.path().join("bin")).unwrap();
        let chown = |code: u8| { let p = d.path().join("bin/chown"); std::fs::write(&p, format!("#!/bin/sh\nexit {code}\n")).unwrap(); std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap(); };
        let (file, spare) = (d.path().join("a file"), d.path().join("a file.core"));
        let run = |there: Option<&str>, read: Option<&str>| {
            let _ = std::fs::remove_file(&file);
            if let Some(t) = there { std::fs::write(&file, t).unwrap(); }
            std::fs::write(&spare, "new").unwrap();
            let out = std::process::Command::new("sh").args(["-c", SWAP, "sh"]).arg(&file).arg(&spare).arg(read.map(|r| crate::agentd::sha256(r.as_bytes())).unwrap_or_default())
                .env("PATH", format!("{}:{}", d.path().join("bin").display(), std::env::var("PATH").unwrap())).output().unwrap();
            (String::from_utf8(out.stdout).unwrap().trim().to_string(), std::fs::read_to_string(&file).unwrap_or_default(), spare.exists(), out.status.success())
        };
        chown(0);
        assert_eq!(run(Some("old"), Some("old")), ("ok".into(), "new".into(), false, true));
        assert_eq!(run(Some("newer"), Some("old")), ("moved".into(), "newer".into(), false, true));
        assert_eq!(run(None, Some("old")), ("moved".into(), "".into(), false, true));
        assert_eq!(run(None, None), ("ok".into(), "new".into(), false, true));
        assert_eq!(run(Some("there"), None), ("moved".into(), "there".into(), false, true));
        chown(1);
        assert_eq!(run(Some("old"), Some("old")), ("".into(), "old".into(), false, false));
    }
}
