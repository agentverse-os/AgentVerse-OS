//! Lives of a sign-in made up by chance: a provider that knows what it has given, engines that keep Claude Code's rules, three workspaces that
//! start and stop, chats, the owner's checks and new sign-ins, outages — and after every step what must never be. A few of them run with the
//! tests; after a change of signins.rs run many, `SIM_N=150 cargo test --offline signins::sim -- --ignored --nocapture` (minutes). `SIM_FROM`
//! — the first seed, `SIM_LONG` — how many of the last steps of a life that went wrong are told.
use super::tests::*;
use super::*;
use crate::accounts::sign_in_tests::serve;
use crate::limits::tests::stored;
use crate::tests::FakeIncus;

const HOUR: u64 = 3600;
const ALL: [&str; 3] = ["alpha", "beta", "gamma"];
fn now() -> u64 { now_secs() }
fn env(key: &str, or: u64) -> u64 { std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(or) }

/// The provider: every token it has given, by its line — a sign-in and all that was made of it.
#[derive(Default)]
struct Real {
    /// refresh token → (its line, not used yet); access token → (its line, its end)
    rts: HashMap<String, (u32, bool)>, ats: HashMap<String, (u32, u64)>,
    n: u32,
    /// who sent a refresh token, which one, and whether it was used up already
    sent: Vec<(&'static str, String, bool)>,
    /// it does not say whose a token is; it renews nothing; it answers so late (ms)
    quiet: bool, down: bool, delay: u64,
    /// it refuses a living access token once, now and then; the lines of another person
    flaky: bool, coughed: HashSet<String>, foreign: HashSet<u32>,
}
impl Real {
    fn give(&mut self, line: u32, left: u64) -> (String, u64) {
        self.n += 1;
        let tag = format!("s{line}n{}", self.n);
        self.rts.insert(format!("rt-{tag}-invented"), (line, true));
        self.ats.insert(format!("at-{tag}-invented"), (line, now() + left));
        (tag, now() + left)
    }
    /// One renewal: a new pair, or the code of a refusal.
    fn renew(&mut self, who: &'static str, rt: &str) -> std::result::Result<(String, u64), u16> {
        if self.down { return Err(503) }
        let line = self.rts.get(rt).filter(|r| r.1).map(|r| r.0);
        self.sent.push((who, rt.to_string(), line.is_none()));
        let Some(line) = line else { return Err(400) };
        self.rts.insert(rt.to_string(), (line, false));
        Ok(self.give(line, 8 * HOUR))
    }
    fn alive(&self, rt: &str) -> bool { self.rts.get(rt).is_some_and(|r| r.1) }
    fn foreign(&self, rt: &str) -> bool { self.rts.get(rt).is_some_and(|r| self.foreign.contains(&r.0)) }
    fn works(&self, at: &str) -> bool { self.ats.get(at).is_some_and(|a| a.1 > now()) }
}

async fn provider(real: Arc<Mutex<Real>>) -> String {
    use axum::{http::StatusCode, response::IntoResponse};
    let (r1, r2) = (real.clone(), real);
    let app = axum::Router::new()
        .route("/v1/oauth/token", axum::routing::post(move |axum::Json(b): axum::Json<Value>| { let r = r1.clone(); async move {
            let half = Duration::from_millis(r.lock().unwrap().delay / 2);
            tokio::time::sleep(half).await;
            let got = r.lock().unwrap().renew("core", b["refresh_token"].as_str().unwrap_or(""));
            tokio::time::sleep(half).await;
            match got {
                Ok((tag, end)) => axum::Json(json!({ "access_token": format!("at-{tag}-invented"), "refresh_token": format!("rt-{tag}-invented"), "expires_in": end - now() })).into_response(),
                Err(400) => (StatusCode::BAD_REQUEST, axum::Json(json!({ "error": "invalid_grant", "error_description": "Refresh token not found or invalid" }))).into_response(),
                Err(c) => (StatusCode::from_u16(c).unwrap(), axum::Json(json!({}))).into_response(),
            }
        } }))
        .fallback(move |uri: axum::http::Uri, h: axum::http::HeaderMap| { let r = r2.clone(); async move {
            let late = Duration::from_millis(r.lock().unwrap().delay);
            tokio::time::sleep(late).await;
            let mut r = r.lock().unwrap();
            let at = h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").trim_start_matches("Bearer ").to_string();
            let works = r.works(&at);
            if uri.path() == "/api/oauth/usage" { return if works { axum::Json(json!({ "five_hour": { "utilization": 10.0 } })).into_response() } else { StatusCode::UNAUTHORIZED.into_response() } }
            if r.quiet { return StatusCode::SERVICE_UNAVAILABLE.into_response() }
            if !works { return StatusCode::UNAUTHORIZED.into_response() }
            if r.flaky && at.bytes().map(u32::from).sum::<u32>() % 3 == 0 && r.coughed.insert(at.clone()) { return if at.len() % 2 == 0 { StatusCode::UNAUTHORIZED } else { StatusCode::TOO_MANY_REQUESTS }.into_response() }
            let who = if r.ats.get(&at).is_some_and(|a| r.foreign.contains(&a.0)) { 2 } else { 1 };
            axum::Json(json!({ "account": { "uuid": format!("acc-{who}") }, "organization": { "uuid": format!("org-{who}") } })).into_response()
        } });
    serve(app).await
}

/// What may happen in a life besides turns, chats and the time.
#[derive(Clone, Copy, Default)]
struct May {
    /// the profile falls silent; the renewals are down; the store is full; a workspace cannot be read, or takes no commands
    outages: bool,
    /// the owner signs in anew; the core is down for hours; many things are done at the same moment
    owner: bool, idle_core: bool, at_once: bool,
    /// a living token is refused once; somebody signs in to another account in a workspace; a page is closed in the middle of a check
    flaky: bool, foreign: bool, gone: bool,
}

#[derive(Clone, Debug)]
enum Act { Pass(u64), Look, Turn(&'static str), Start(&'static str), Check, Read, Toggle(&'static str), Quiet, Down, Full, Unread(&'static str), Hang(&'static str), Owner, Restart, AtOnce(Vec<Act>), Foreign(&'static str), Gone }

struct Life { b: Bench, real: Arc<Mutex<Real>>, rng: u64, told: Vec<String>, line: u32, full: Option<rusqlite::Connection>, may: May }

fn inst(p: &str) -> String { format!("ws-admin-{p}") }
fn refresh_of(text: &str) -> Option<String> { parse(text).and_then(|v| Grant::Claude.refresh_token(&v)) }
fn end_of(text: &str) -> u64 { parse(text).and_then(|v| v.pointer("/claudeAiOauth/expiresAt").and_then(Value::as_u64)).unwrap_or(0) / 1000 }

impl Life {
    async fn new(seed: u64, may: May) -> Life {
        let b = Bench::new(4 * HOUR as i64, &ALL).await;
        let real = Arc::new(Mutex::new(Real { flaky: may.flaky, ..Default::default() }));
        b.s.set_test_provider_base(&provider(real.clone()).await);
        let (tag, end) = real.lock().unwrap().give(1, 4 * HOUR);
        b.all(&creds(&tag, end));
        Life { b, real, rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1, told: vec![], line: 1, full: None, may }
    }
    fn roll(&mut self, n: u64) -> u64 { self.rng ^= self.rng << 13; self.rng ^= self.rng >> 7; self.rng ^= self.rng << 17; (self.rng >> 11) % n }
    fn some(&mut self) -> &'static str { ALL[self.roll(3) as usize] }
    fn running(&mut self) -> Option<&'static str> { let p = self.some(); self.runs(p).then_some(p) }
    fn runs(&self, p: &str) -> bool { self.b.incus.lock().unwrap().running.contains(&inst(p)) }
    fn text(&self, p: &str) -> Option<String> { self.b.incus.lock().unwrap().files.get(&(inst(p), self.b.path())).map(|t| String::from_utf8(t.clone()).unwrap()) }
    fn store(&self) -> String { stored(&self.b.s, &self.b.a.id, &format!("file:{NAME}")) }

    fn set_full(&mut self, on: bool) {
        let refuse = |t: &str, on: &str| format!("CREATE TRIGGER {t} BEFORE INSERT ON {on} BEGIN SELECT RAISE(ABORT, 'disk full (invented)'); END;");
        if on && self.full.is_none() {
            let db = rusqlite::Connection::open(self.b.s.cfg.db_path()).unwrap();
            db.execute_batch(&(refuse("full", "secrets") + &refuse("full2", "kv"))).unwrap();
            self.full = Some(db);
        } else if !on { if let Some(db) = self.full.take() { db.execute_batch("DROP TRIGGER full; DROP TRIGGER full2").unwrap(); } }
    }
    /// So many seconds have passed for everybody.
    fn pass(&mut self, secs: u64) {
        let shift = |t: &str| { let Some(mut v) = parse(t) else { return t.to_string() }; if let Some(e) = v.pointer("/claudeAiOauth/expiresAt").and_then(Value::as_u64) { v["claudeAiOauth"]["expiresAt"] = json!(e.saturating_sub(secs * 1000)); } v.to_string() };
        let full = self.full.is_some(); self.set_full(false);
        for k in ["", ".prev", ".prev2", ".prev3", ".late"] {
            let key = format!("file:{NAME}{k}"); let t = stored(&self.b.s, &self.b.a.id, &key);
            if !t.is_empty() { self.b.s.store.put_secret(&format!("account:{}", self.b.a.id), &key, &shift(&t)).unwrap(); }
        }
        self.set_full(full);
        for p in ALL { if let Some(t) = self.text(p) { self.b.put(p, &shift(&t)); } }
        for a in self.real.lock().unwrap().ats.values_mut() { a.1 = a.1.saturating_sub(secs); }
        self.b.pass(secs);
    }

    /// A turn of the engine in `p`, in its own time (ms): it reads its file; near the end of its token it asks for a new one, and writes it down a moment later. Refused, it
    /// empties its file — `blind`: whatever lies there by then, or only what it had read.
    async fn turn(incus: Arc<Mutex<FakeIncus>>, path: String, real: Arc<Mutex<Real>>, p: &'static str, wait: [u64; 3], blind: bool) -> &'static str {
        let key = (inst(p), path);
        let read = || incus.lock().unwrap().files.get(&key).map(|t| String::from_utf8(t.clone()).unwrap());
        let write = |t: &str| { incus.lock().unwrap().files.insert(key.clone(), t.as_bytes().to_vec()); };
        tokio::time::sleep(Duration::from_millis(wait[0])).await;
        let Some(t) = read() else { return "no file" };
        let (Some(at), Some(rt)) = (parse(&t).and_then(|v| Grant::Claude.access(&v)), refresh_of(&t)) else { return "signed out" };
        if end_of(&t) > now() + 300 && real.lock().unwrap().works(&at) { return "works" }
        tokio::time::sleep(Duration::from_millis(wait[1])).await;
        let got = real.lock().unwrap().renew("engine", &rt);
        tokio::time::sleep(Duration::from_millis(wait[2])).await;
        match got {
            Ok((tag, end)) => { write(&creds(&tag, end)); "renewed" }
            Err(400) => { if blind || read().and_then(|t| refresh_of(&t)) == Some(rt) { write(&emptied_one()); } "refused" }
            Err(_) => "no answer",
        }
    }
    fn engine(&self) -> (Arc<Mutex<FakeIncus>>, String, Arc<Mutex<Real>>) { (self.b.incus.clone(), self.b.path(), self.real.clone()) }

    /// The living refresh tokens of the account's own, and who has them.
    fn living(&self) -> Vec<(&'static str, String)> {
        let r = self.real.lock().unwrap();
        let kept = [("store", Some(self.store())), ("store", Some(stored(&self.b.s, &self.b.a.id, &format!("file:{NAME}.late"))))];
        kept.into_iter().chain(ALL.iter().map(|p| (*p, self.text(p)))).filter_map(|(w, t)| Some((w, refresh_of(&t?)?))).filter(|(_, rt)| r.alive(rt) && !r.foreign(rt)).collect()
    }
    fn tell(&mut self, what: String) {
        let s = {
            let r = self.real.lock().unwrap();
            let one = |t: Option<String>| match t { None => "-".to_string(), Some(t) => refresh_of(&t).map_or("∅".into(), |rt| format!("{}{}{:+}m", rt.trim_start_matches("rt-").trim_end_matches("-invented"), if r.alive(&rt) { "" } else { "†" }, end_of(&t) as i64 / 60 - now() as i64 / 60)) };
            let places: Vec<String> = ALL.iter().map(|p| format!("{p}{} {}", if self.runs(p) { "" } else { "(off)" }, one(self.text(p)))).collect();
            format!("{what:<42} → store {} | {}{}", one(Some(self.store())), places.join(" "), if self.b.marked() { " MARKED" } else { "" })
        };
        self.told.push(s);
    }
    fn wrong(&self, seed: u64, why: &str) -> String { format!("seed {seed}: {why}\n    {}", self.told.iter().rev().take(env("SIM_LONG", 22) as usize).rev().cloned().collect::<Vec<_>>().join("\n    ")) }

    async fn act(&mut self, act: &Act) -> String {
        // (what goes on by itself after an answer)
        let rest = || tokio::time::sleep(Duration::from_millis(25));
        let flip = |set: &mut HashSet<String>, p: &str| { let on = !set.remove(&inst(p)); if on { set.insert(inst(p)); } on };
        let short = |e: Option<String>| e.map_or("ok".into(), |e| e.chars().take(40).collect::<String>());
        match act {
            Act::Pass(s) => { self.pass(*s); format!("{} min pass", s / 60) }
            Act::Look => { self.b.look().await; "a look".into() }
            Act::Turn(p) => { let (i, path, real) = self.engine(); format!("a turn in {p}: {}", Life::turn(i, path, real, p, [0; 3], true).await) }
            Act::Start(p) => { let ok = self.b.s.account_session_env(p, &self.b.a.id).await.is_ok(); rest().await; format!("a chat starts in {p} ({})", if ok { "ok" } else { "error" }) }
            Act::Check => { let e = self.b.limits().await; rest().await; format!("the owner's check: {}", short(e)) }
            Act::Read => format!("a reading of the limits: {}", short(self.b.s.account_limits(&self.b.a.id, false).await.error)),
            Act::Toggle(p) => { let on = self.runs(p); let mut f = self.b.incus.lock().unwrap(); if on { f.running.retain(|r| *r != inst(p)); } else { f.running.push(inst(p)); } format!("{p} is {}", if on { "stopped" } else { "started" }) }
            Act::Quiet => { let mut r = self.real.lock().unwrap(); r.quiet = !r.quiet; format!("the profile is silent: {}", r.quiet) }
            Act::Down => { let mut r = self.real.lock().unwrap(); r.down = !r.down; format!("the renewals are down: {}", r.down) }
            Act::Full => { let on = self.full.is_none(); self.set_full(on); format!("the store is full: {on}") }
            Act::Unread(p) => format!("{p} cannot be read: {}", flip(&mut self.b.incus.lock().unwrap().pull_fails, p)),
            Act::Hang(p) => format!("{p} takes no commands: {}", flip(&mut self.b.incus.lock().unwrap().hang, p)),
            Act::Owner => { self.line += 1; let (tag, _) = self.real.lock().unwrap().give(self.line, 8 * HOUR); self.b.signs_in(&tag).await; "the owner signs in".into() }
            Act::Foreign(p) => {
                self.line += 1;
                let (tag, end) = { let mut r = self.real.lock().unwrap(); r.foreign.insert(self.line); r.give(self.line, 8 * HOUR) };
                self.b.put(p, &creds(&tag, end));
                format!("somebody signs in to another account in {p}")
            }
            Act::Restart => { forget(&self.b.s.cfg.state_dir, &self.b.a.id); "the core restarts".into() }
            Act::Gone => {
                let ms = self.roll(60);
                self.real.lock().unwrap().delay = 30;
                let page = { let (s, id) = (self.b.s.clone(), self.b.a.id.clone()); tokio::spawn(async move { s.account_limits(&id, true).await; }) };
                tokio::time::sleep(Duration::from_millis(ms)).await;
                page.abort();
                tokio::time::sleep(Duration::from_millis(1500)).await;
                self.real.lock().unwrap().delay = 0;
                format!("the owner's check, the page is closed after {ms} ms")
            }
            Act::AtOnce(acts) => {
                { let d = self.roll(40); self.real.lock().unwrap().delay = d; let (push, pull) = (self.roll(3) * 15, self.roll(3) * 15); let mut f = self.b.incus.lock().unwrap(); f.push_delay_ms = push; for p in ALL { f.pull_delay.insert(inst(p), pull); } }
                let mut all = Vec::new();
                for act in acts.clone() {
                    let (at, wait, blind) = (self.roll(80), [self.roll(20), self.roll(40), self.roll(60)], self.roll(2) == 0);
                    let (s, id, (incus, path, real)) = (self.b.s.clone(), self.b.a.id.clone(), self.engine());
                    all.push(tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(at)).await;
                        match act {
                            Act::Look => { let _ = s.signins_level().await; }
                            Act::Turn(p) => { Life::turn(incus, path, real, p, wait, blind).await; }
                            Act::Start(p) => { let _ = s.account_session_env(p, &id).await; }
                            Act::Check => { s.account_limits(&id, true).await; }
                            _ => { s.account_limits(&id, false).await; }
                        }
                    }));
                }
                for t in all { t.await.unwrap(); }
                tokio::time::sleep(Duration::from_millis(200)).await;
                { self.real.lock().unwrap().delay = 0; let mut f = self.b.incus.lock().unwrap(); f.push_delay_ms = 0; f.pull_delay.clear(); }
                format!("at once: {acts:?}")
            }
        }
    }

    /// One act, and what must hold after it; an error — what went wrong.
    async fn step(&mut self, seed: u64, act: Act) -> std::result::Result<(), String> {
        let (before, marked, line) = (self.living(), self.b.marked(), self.stores_line());
        let sent = self.real.lock().unwrap().sent.len();
        // (what the core cannot know of then)
        let blind = self.real.lock().unwrap().quiet || !self.b.incus.lock().unwrap().pull_fails.is_empty();
        let known = !blind && before.iter().any(|(w, _)| self.runs(w));
        let at_once = matches!(act, Act::AtOnce(_));
        let what = self.act(&act).await;
        let used: Vec<String> = self.real.lock().unwrap().sent[sent..].iter().filter(|s| s.2).map(|s| format!("{} sent a used-up {}", s.0, s.1.trim_start_matches("rt-").trim_end_matches("-invented"))).collect();
        self.tell(if used.is_empty() { what } else { format!("{what} [{}]", used.join(", ")) });
        let after = self.living();
        // (an engine whose workspace stops, or that signs in to another account, takes its token with it: that is no act of the core)
        if !matches!(act, Act::Foreign(_)) && !before.is_empty() && after.is_empty() { return Err(self.wrong(seed, "LOST: nobody has the last living refresh token")) }
        if !at_once && known && used.iter().any(|u| u.starts_with("core")) { return Err(self.wrong(seed, "REUSED: the core sent a used-up token while a running workspace had the living one")) }
        if !blind && !marked && self.b.marked() && after.iter().any(|(w, _)| *w == "store" || self.runs(w)) { return Err(self.wrong(seed, "FALSELY DEAD: marked while a living one is there")) }
        // (an engine that is renewing the former one at the very moment the owner's comes to its place writes over it: known and let be — both live)
        if !self.may.at_once && self.stores_line() < line { return Err(self.wrong(seed, "FORMER: a sign-in the owner has replaced is in the store again")) }
        let foreign: Vec<(&str, String)> = { let r = self.real.lock().unwrap(); std::iter::once(("store", Some(self.store()))).chain(ALL.iter().map(|p| (*p, self.text(p)))).filter_map(|(w, t)| Some((w, refresh_of(&t?)?))).filter(|(_, rt)| r.foreign(rt)).collect() };
        if foreign.iter().any(|(w, rt)| *w == "store" || foreign.iter().any(|(w2, rt2)| w != w2 && rt == rt2)) { return Err(self.wrong(seed, "ANOTHER'S: another account's sign-in has gone further")) }
        Ok(())
    }
    fn stores_line(&self) -> u32 { refresh_of(&self.store()).and_then(|rt| self.real.lock().unwrap().rts.get(&rt).map(|x| x.0)).unwrap_or(0) }

    /// What happens next.
    fn next(&mut self) -> Vec<Act> {
        let may = self.may;
        match self.roll(22) {
            0..=4 => vec![Act::Pass(60), Act::Look],
            5 => (0..12).flat_map(|_| [Act::Pass(300), Act::Look]).collect(),
            6 | 7 => (0..12).flat_map(|_| { let mut v = vec![Act::Pass(1200)]; if self.roll(3) == 0 { v.extend(self.running().map(Act::Turn)); } v.push(Act::Look); v }).collect(),
            8..=11 => self.running().map(Act::Turn).into_iter().collect(),
            12 | 13 => self.running().map(|p| vec![Act::Start(p), Act::Turn(p)]).unwrap_or_default(),
            14 => vec![Act::Check],
            15 => vec![Act::Read],
            16 => vec![Act::Toggle(self.some())],
            17 if may.outages => vec![match self.roll(5) { 0 => Act::Quiet, 1 => Act::Down, 2 => Act::Full, 3 => Act::Unread(self.some()), _ => Act::Hang(self.some()) }],
            18 if may.owner && self.full.is_none() => vec![Act::Owner],
            19 if may.idle_core => { let mut v = vec![Act::Pass((1 + self.roll(9)) * HOUR)]; if self.roll(2) == 0 { v.extend(self.running().map(Act::Turn)); } v.push(Act::Restart); v }
            19 => vec![Act::Restart],
            20 if may.foreign && self.roll(3) == 0 => self.running().map(Act::Foreign).into_iter().collect(),
            21 if may.gone && self.roll(3) == 0 => vec![Act::Gone],
            20 | 21 if may.at_once => {
                let mut v = Vec::new();
                // near the end of the token, or after it
                if self.roll(2) == 0 {
                    let secs = end_of(&self.store()).saturating_sub(now()).saturating_sub([35 * 60, 20 * 60, 4 * 60, 0][self.roll(4) as usize]) / 60 * 60;
                    for _ in 0..secs / 900 { v.extend([Act::Pass(900), Act::Look]); }
                    v.push(Act::Pass(secs % 900));
                }
                let mut turns = HashSet::new();
                v.push(Act::AtOnce((0..2 + self.roll(4)).filter_map(|_| match self.roll(9) {
                    0..=2 => Some(Act::Look),
                    3..=5 => self.running().filter(|p| turns.insert(*p)).map(Act::Turn),
                    6 | 7 => self.running().map(Act::Start),
                    _ => Some(if self.roll(2) == 0 { Act::Check } else { Act::Read }),
                }).collect()));
                v
            }
            _ => vec![],
        }
    }
}

/// A life of `steps` steps; what went wrong, if anything did.
async fn live(seed: u64, steps: usize, may: May) -> Option<String> {
    let mut m = Life::new(seed, may).await;
    for _ in 0..steps { for act in m.next() { if let Err(e) = m.step(seed, act).await { return Some(e) } } }
    // everything is well again: less than half an hour later everybody has the living one, or the owner knows
    { let mut r = m.real.lock().unwrap(); r.quiet = false; r.down = false; }
    m.set_full(false);
    { let mut f = m.b.incus.lock().unwrap(); f.pull_fails.clear(); f.hang.clear(); f.running = ALL.iter().map(|p| inst(p)).collect(); }
    m.tell("all is well again".into());
    for _ in 0..25 { m.pass(60); m.b.look().await; }
    m.tell("25 minutes of looks".into());
    // (of the owner's last sign-in: a former one that lives still is not wanted)
    let line = m.stores_line();
    let living: Vec<_> = m.living().into_iter().filter(|(_, rt)| m.real.lock().unwrap().rts[rt].0 == line).collect();
    let of = |p: &str| m.text(p).and_then(|t| refresh_of(&t));
    if living.is_empty() {
        if m.b.marked() { return None }
        // dead: found out at the end of the access token at the latest
        for _ in 0..110 { m.pass(300); m.b.look().await; }
        for p in ALL { let (i, path, real) = m.engine(); Life::turn(i, path, real, p, [0; 3], true).await; }
        for _ in 0..25 { m.pass(60); m.b.look().await; }
        m.tell("nine hours more".into());
        return (!m.b.marked()).then(|| m.wrong(seed, "NOT TOLD: the sign-in is dead and the owner does not know"))
    }
    if m.b.marked() { return Some(m.wrong(seed, "STILL MARKED: there is a living one")) }
    // (one that is over in the only workspace of the account is its engine's to renew)
    let ours: Vec<&str> = ALL.into_iter().filter(|p| of(p).is_some_and(|rt| !m.real.lock().unwrap().foreign(&rt))).collect();
    let engines = matches!(ours[..], [p] if living.iter().all(|(w, _)| *w == p) && end_of(&m.text(p).unwrap()) < now() + 60);
    if !engines && !living.iter().any(|(w, _)| *w == "store") { return Some(m.wrong(seed, "NOT IN THE STORE: a workspace has the living one")) }
    ours.iter().find(|p| !m.real.lock().unwrap().alive(&of(p).unwrap())).map(|p| m.wrong(seed, &format!("NOT HEALED: {p}")))
}

async fn lives(name: &str, n: u64, steps: usize, may: May) {
    let gate = Arc::new(tokio::sync::Semaphore::new(6));
    let from = env("SIM_FROM", 1);
    let all: Vec<_> = (from..from + env("SIM_N", n)).map(|seed| { let gate = gate.clone(); tokio::spawn(async move { let _g = gate.acquire_owned().await.unwrap(); live(seed, steps, may).await }) }).collect();
    let (total, mut bad) = (all.len(), Vec::new());
    for r in all { bad.extend(r.await.unwrap()); }
    println!("{name}: {total} lives, {} went wrong", bad.len());
    assert!(bad.is_empty(), "{name}: {} of {total}\n{}", bad.len(), bad.into_iter().take(3).collect::<Vec<_>>().join("\n"));
}

const EVERYTHING: May = May { outages: true, owner: true, idle_core: true, at_once: true, flaky: true, foreign: true, gone: true };

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_few_lives() { lives("everything", 12, 40, EVERYTHING).await }

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "minutes: run it after a change of signins.rs"]
async fn many_calm_lives() { lives("calm", 150, 60, May::default()).await; lives("the owner's sign-ins, the core down for hours", 150, 60, May { owner: true, idle_core: true, ..May::default() }).await }
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "minutes: run it after a change of signins.rs"]
async fn many_lives_with_outages() { lives("outages", 150, 80, May { outages: true, owner: true, idle_core: true, ..May::default() }).await }
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "minutes: run it after a change of signins.rs"]
async fn many_lives_at_once() { lives("at once", 150, 60, May { at_once: true, ..May::default() }).await; lives("everything", 150, 80, EVERYTHING).await }
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "minutes: run it after a change of signins.rs"]
async fn many_lives_with_strangers() { lives("a provider that errs once, another account's sign-ins", 150, 70, May { flaky: true, foreign: true, owner: true, ..May::default() }).await }
