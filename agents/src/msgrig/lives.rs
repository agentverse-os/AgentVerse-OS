//! Lives by chance: the owner writes to three bots in Telegram, or in Slack, replies, forwards, edits, presses, stops, gives commands; the bots answer, ask him,
//! leave helpers at work, say nothing, fall over a limit; the app writes into the same chats and takes back; bots are renamed, switched off, deleted, topics too —
//! and meanwhile whatever can go wrong does. Among his words are files, several at once, what he has spoken; the bots make files and name them, hand some in, and
//! speak of their own accord. Telegram is late, refuses, slows us down or has done what it says nothing of; Slack besides drops the line, wants another one, gives
//! an event twice, late, behind the next one or never; the workspace stops, its adapter begins anew, the core has errors of its own; the service dies at any
//! request, or between two of them.
//!
//! When everything is well again every word of his has one end: the bot's answer to it, or one line that says why there is none — in the topic of its bot, in the order they were said. Nothing stands there twice, nothing is lost on the way, no bot was told a thing twice, a stop has stopped
//! what it was meant for, nothing went to anybody else, and nothing of a stranger is written down anywhere. A file of his lies with the bot it was for, with its own bytes and beside the words it came with, or a line names it; a file an answer names stands behind that answer once, as it was made in that turn, or a line says where it is, and none
//! that no answer names goes anywhere. What a bot says of his own accord stands in his topic once, and what he answers in the app does not.
//!
//! `FROM` — the first life, `LIVES` — how many (6): run some thousands, in processes side by side, after every change of msgrun.rs, msgpost.rs, msglive.rs, telegram.rs, slack.rs, msghear.rs, msgrows.rs or of the inbox. `PLAY=1` with `--nocapture` tells a life step by step.
use super::*;
use crate::roomrig::{Fault, Matter};
use crate::roomtext::quiet;
use std::collections::HashSet;
use tokio::runtime::Runtime;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whatever_happens_every_word_has_one_end() { lives(CH).await }
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whatever_happens_in_slack_every_word_has_one_end() { lives(CH_SL).await }
async fn lives(is: &'static str) {
    let env = |k: &str, or: u64| std::env::var(k).ok().and_then(|n| n.parse().ok()).unwrap_or(or);
    let mut met: BTreeMap<&'static str, u64> = BTreeMap::new();
    for seed in env("FROM", 1)..env("FROM", 1) + env("LIVES", 6) { for (k, n) in Life::new(seed, is).await.whole().await { *met.entry(k).or_default() += n; } }
    println!("{met:?}");
}

/// The line of state comes after so many ms here.
const SOON: i64 = 40;
/// What the owner has said there: `w<i>.` in message `id`.
#[derive(Clone, Debug, Default)]
struct Said { id: i64, bot: Option<&'static str>, /// nobody was to hear it: the dialogue was off
    deaf: bool, /// a command, a sticker: one line of the service's answers it
    line: bool, command: &'static str, key: String, /// it was sent once more from the app, so many times; taken back there
    again: usize, taken: bool, /// it is a file, `f<i>.…`, of this kind, whose bytes say `F<i>;`, with a word of his under it or without; larger than a bot is given; he has spoken it
    file: String, big: bool, voice: bool }
/// A file a bot has made in the turn whose words are `t<k>!`; whether these name it.
#[derive(Clone, Debug)]
struct Made { name: String, bytes: Vec<u8>, named: bool }
/// Where the words `t<k>!` were said, by whom; whether he wrote first then, as far as he was let.
#[derive(Clone, Debug)]
struct Spoke { chat: String, bot: &'static str, first: bool }
/// What a message a bot was given has of the owner's: his words, by their numbers; his files that are with it, and where each lies — a picture in the message lies nowhere —; those it says are not there.
#[derive(Debug, Default)]
struct Stand { words: Vec<usize>, files: Vec<(usize, Option<String>)>, not: Vec<usize> }
struct Life { w: World, there: Arc<dyn There>, /// the service, with everything it has begun: that goes with it
    rt: Option<Runtime>, seed: u64, x: u64, log: Vec<String>, met: BTreeMap<&'static str, u64>, said: Vec<Said>,
    /// the turns that have ended, the questions, the words out of the app
    turns: u32, asked: u32, app: u32,
    /// whose topic each one is, or was; the bots that are switched off, the one that is deleted; whether the dialogue is on
    whose: BTreeMap<i64, &'static str>, off: HashSet<&'static str>, gone: Option<&'static str>, on: bool,
    /// the words that were open when the dialogue was switched off: nothing is said of them any more; those whose matter has left a command running, or was cut by a limit and may say something before he goes on with it: what he says when that is over comes behind the answer
    hushed: HashSet<i64>, loose: HashSet<usize>, /// the words he has pressed "Stop" for
    halted: HashSet<i64>, /// … whose answer did not go at first, and went once more: a push has told of it meanwhile
    anew: HashSet<i64>, /// the bots that were switched off once
    ever_off: HashSet<&'static str>,
    /// who has said what, by the number of the words; the files the bots have made for them; what they have called him for, and handed in: its number, by whom, whether it is to stand in his topic
    spoke: BTreeMap<u32, Spoke>, made: BTreeMap<u32, Vec<Made>>, calls: Vec<(u32, &'static str, bool)>, handed: Vec<(u32, &'static str, String)>,
    /// the bots that do not write first now, that did not once; the words from which on everybody does, and nothing is wrong; a file of somebody else's
    mute: HashSet<&'static str>, ever_mute: HashSet<&'static str>, well: u32, theirs: Vec<String>, /// what the bots hand in is looked for
    boxes: bool,
    /// every push of every service there has been; what was sent into the chats of the app
    pushes: Vec<String>, seen: usize,
    /// what is typed is shown there; the work is done side by side; nothing is wrong but with Telegram; the hub has not heard of the workspace yet
    live: bool, side: bool, calm: bool, dark: bool }
impl Drop for Life { fn drop(&mut self) { if let Some(rt) = self.rt.take() { rt.shutdown_background(); } } }

/// Everything the service does by itself at one look.
async fn look(app: &Arc<App>, core: &Core, desk: &Desk, sl: Option<&office::Sl>, ear: &mut Hears, now: i64, (dark, live, side, boxes): (bool, bool, bool, bool)) {
    let shown = |app: &Arc<App>| if !dark { shown(app, core, desk); if !core.away.load(SeqCst) { crate::botwake::seen_for_tests(app, WS, if core.stopped.load(SeqCst) { "stopped" } else { "running" }, now); } };
    // (a notice, a push, a box go by the clock of the computer, which is behind that of the test: what they have written is as old as the rest of this look)
    let top: i64 = app.store.read(|c| Ok(c.query_row("SELECT COALESCE(MAX(id), 0) FROM msgr_out", [], |r| r.get(0))?)).unwrap();
    let by_the_clock = |app: &App| app.store.inbox_exec("UPDATE msgr_out SET at = ?1 WHERE id > ?2 AND at < ?1", &[&now, &top]).unwrap();
    shown(app);
    match sl { Some(sl) => { heard_out(app, sl, &mut ear.sl, now).await; } None => { telegram::once(app, EAR, &mut ear.tg, now, 0).await; } }
    crate::botwake::pass(app, now).await;
    if side { msgrun::at_once(app, now).await; } else { msgrun::turn(app, now).await; }
    bots::refresh_stale(app, &app.hub.running()).await;
    crate::botinbox::pass(app, now).await;
    for _ in 0..60_000 { if crate::botinbox::idle_for_tests(app) { break } tokio::time::sleep(Duration::from_millis(1)).await; }
    if live { crate::msglive::tend(app, now); }
    if boxes { crate::reports::no_waiting(app); crate::reports::sweep(app).await; by_the_clock(app); }
    if side { msgrun::at_once(app, now).await; } else { msgrun::turn(app, now).await; }
    shown(app);
    crate::hub::derive_within(app.clone()).await;
    // (the queue of the notices goes by a clock of its own: what waits for its next try is due)
    for mut j in app.store.outbox_pending(if sl.is_some() { CH_SL } else { CH }).unwrap() { j.next_at = 0; app.store.outbox_put(&j).unwrap(); }
    channels::pump(app).await;
    for _ in 0..2_000 { if app.push.under_way.load(SeqCst) == 0 { break } tokio::time::sleep(Duration::from_millis(1)).await; }
    by_the_clock(app);
}
fn mix(mut x: u64) -> u64 { x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9); x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb); x ^ (x >> 31) }
/// What stands in a message for the bot, without the start of the one he replies to.
fn own(e: &Value) -> String {
    let t = e["content"].as_array().map_or_else(|| e["content"].as_str().unwrap_or("").to_string(), |c| c.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"));
    let mut out = String::new();
    let mut quoted = false;
    for l in t.lines() { if l.starts_with("<<<agentverse quote") { quoted = true; } if !quoted { out.push_str(l); out.push('\n'); } if l == ">>>" { quoted = false; } }
    out
}
/// The words of the owner in it: `w<i>.`, `a<i>.` of the app.
fn tokens(t: &str) -> Vec<String> { t.split_whitespace().filter(|w| w.len() > 2 && w.starts_with(['w', 'a']) && w.ends_with('.') && w[1..w.len() - 1].bytes().all(|b| b.is_ascii_digit())).map(str::to_string).collect() }
/// Whose file it is, by its bytes: `F<i>;`.
fn stamped(b: &[u8]) -> Option<usize> { let t = String::from_utf8_lossy(b); let (_, r) = t.rsplit_once('F')?; r.split_once(';')?.0.parse().ok() }
/// The number of a turn's words in a message: `t<k>!`.
fn turn_of(t: &str) -> Option<&str> { t.split_whitespace().find(|w| w.len() > 2 && w.starts_with('t') && w.ends_with('!') && w[1..w.len() - 1].bytes().all(|b| b.is_ascii_digit())) }

impl Life {
    async fn new(seed: u64, is: &'static str) -> Life {
        let mut w = World::with(is).await;
        let there = w.there();
        // (the notices of the workspace go into the same chat in every third life)
        if seed.is_multiple_of(3) { w.app.store.put_kv(channels::KV_BINDINGS, &json!([{ "id": "nb", "channel": is, "scope": "workspace", "project": WS, "when": "always", "content": "full" }])).unwrap(); }
        there.may_do_without(seed);
        // (the adapter as its program is, in two lives of three)
        w.core.quick.store(!seed.is_multiple_of(3), SeqCst);
        if seed % 8 != 5 { w.listens(); }
        // (the adapter as its program is, in two lives of three)
        w.core.quick.store(!(seed / 3).is_multiple_of(3), SeqCst);
        for b in [P, S, L] { w.switch(b, true).await.unwrap(); }
        w.app.channels.msgr.live.soon.store(SOON, SeqCst);
        w.now += 1_000;
        let mut l = Life { w, there, rt: None, seed, x: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1, log: vec![], met: BTreeMap::new(), said: vec![], turns: 0, asked: 0, app: 0, whose: BTreeMap::new(), off: HashSet::new(), gone: None, on: true, hushed: HashSet::new(), loose: HashSet::new(), halted: HashSet::new(), anew: HashSet::new(), ever_off: HashSet::new(), pushes: vec![], seen: 0, spoke: BTreeMap::new(), made: BTreeMap::new(), calls: vec![], handed: vec![], mute: HashSet::new(), ever_mute: HashSet::new(), well: u32::MAX, theirs: vec![], boxes: seed % 3 == 1,
            live: seed % 5 < 3, side: seed.is_multiple_of(2), calm: seed.is_multiple_of(4), dark: false };
        l.round(3_000, None).await;
        l
    }
    fn die(&mut self, n: u64) -> u64 { self.x ^= self.x << 13; self.x ^= self.x >> 7; self.x ^= self.x << 17; (self.x >> 11) % n }
    fn one<T: Clone>(&mut self, l: &[T]) -> Option<T> { if l.is_empty() { None } else { Some(l[self.die(l.len() as u64) as usize].clone()) } }

    /// The clock goes on, and the service has its look; `end` — it dies after so long, if not at a request before. Whether it lived.
    async fn round(&mut self, ms: i64, end: Option<Duration>) -> bool {
        let w = &mut self.w;
        w.now += ms;
        w.ticks();
        self.there.moves_on();
        let (app, core, there, sl, desk, now, how) = (w.app.clone(), w.core.clone(), self.there.clone(), (w.ch == CH_SL).then(|| w.sl.clone()), w.desk.clone(), w.now, (std::mem::take(&mut self.dark), self.live, self.side, self.boxes));
        let (rt, mut ear) = (self.rt.take(), std::mem::take(&mut w.ear));
        let was = w.app.clone();
        let lived = tokio::task::spawn_blocking(move || {
            let rt = rt.unwrap_or_else(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap());
            let lived = rt.block_on(async { tokio::select! {
                _ = look(&app, &core, &desk, sl.as_deref(), &mut ear, now, how) => true,
                _ = core.killed.notified() => false, _ = there.killed().notified() => false,
                _ = async { match end { Some(d) => tokio::time::sleep(d).await, None => std::future::pending().await } } => false,
            } });
            // (to the last thread: a dead process writes nothing more)
            if lived { Some((rt, ear)) } else { drop(ear); rt.shutdown_timeout(Duration::from_secs(60)); None }
        }).await.unwrap();
        let l = was.push.sent.lock().unwrap();
        self.pushes.extend(l[self.seen..].iter().map(|p| format!("{} — {}", p["title"].as_str().unwrap_or(""), p["body"].as_str().unwrap_or(""))));
        self.seen = l.len();
        drop(l);
        let alive = lived.is_some();
        match lived { Some((rt, ear)) => { self.rt = Some(rt); self.w.ear = ear; } None => { self.w.restart(); self.w.app.channels.msgr.live.soon.store(SOON, SeqCst); self.seen = 0; } }
        for b in [P, S, L] { if let Some(t) = self.w.topic(b) { self.whose.insert(t, b); } }
        alive
    }

    // ---- what he does in Telegram ----

    /// Where he may write: in the topic of a bot mostly, now and then in another one, or in none.
    fn somewhere(&mut self) -> Option<i64> {
        let all = self.there.stand();
        let his: Vec<i64> = all.iter().copied().filter(|t| self.whose.contains_key(t)).collect();
        match self.die(12) { 0 => None, 1 => self.one(&all), _ => self.one(&his) }
    }
    fn put(&mut self, topic: Option<i64>, id: i64) -> usize { self.said.push(Said { id, bot: topic.and_then(|t| self.whose.get(&t).copied()), deaf: !self.on, ..Default::default() }); self.said.len() - 1 }
    fn says(&mut self, topic: Option<i64>, more: &str) -> usize { let id = self.there.says(topic, &format!("w{}. {more}", self.said.len())); self.put(topic, id) }
    /// A file of some kind, with a word of his under it or without; now and then one that is larger than a bot is given. `n` of them at once, the words under the `worded`th; those from the `apart`th on come a while later, where they come as messages of their own. Whether there is such a thing here.
    async fn sends(&mut self, topic: Option<i64>, theirs: bool, n: usize, worded: usize, apart: usize) -> bool {
        let first = self.said.len();
        let mut l = vec![];
        for k in 0..n {
            let i = first + k;
            let (kind, end) = [("document", "txt"), ("document", "pdf"), ("photo", ""), ("photo", ""), ("document", "png"), ("video", "mp4"), ("animation", "gif"), ("audio", "mp3")][self.die(8) as usize];
            let bytes = [if matches!(end, "" | "png") { png(64, 48, 8) } else { vec![] }, format!("F{i};").into_bytes()].concat();
            l.push(Sends { kind, name: format!("f{i}.{end}"), bytes, words: if k == worded { format!("w{i}. take a look") } else { String::new() }, theirs, big: kind != "photo" && self.die(12) == 0, album: if n > 1 { format!("g{first}") } else { String::new() } });
        }
        if let Some((id, names)) = self.there.sends_at_once(topic, &l) {
            for (f, name) in l.iter().zip(names) { let i = self.put(topic, id); (self.said[i].file, self.said[i].big) = (name, f.big); }
            return true
        }
        for (k, f) in l.iter().enumerate() {
            if k == apart { let ms = [1_000, 1_500, 4_000][self.die(3) as usize]; self.round(ms, None).await; }
            let Some((id, name)) = self.there.sends(topic, f) else { return false };
            let i = self.put(topic, id);
            (self.said[i].file, self.said[i].big) = (name, f.big);
        }
        true
    }
    /// Whose file it is, by the name it has with the bots.
    fn by_name(&self, n: &str) -> Option<usize> { self.said.iter().position(|s| !s.file.is_empty() && s.file == n) }
    fn stand(&self, e: &Value) -> Stand {
        let t = own(e);
        let (words, files) = crate::chatfiles::parts(&t);
        let mut out = Stand { words: tokens(&words).iter().filter_map(|t| t.strip_prefix('w')?.strip_suffix('.')?.parse().ok()).collect(), ..Default::default() };
        for f in &files { out.files.push((self.by_name(&f.name).unwrap_or_else(|| panic!("seed {}: {} is no file of his", self.seed, f.name)), Some(f.path.clone()))); }
        for b in e["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "image") {
            use base64::Engine;
            let b = base64::engine::general_purpose::STANDARD.decode(b["source"]["data"].as_str().unwrap()).unwrap();
            let i = stamped(&b).unwrap_or_else(|| panic!("seed {}: a picture of nobody's", self.seed));
            // (one he has sent as a file is both)
            if !out.files.iter().any(|f| f.0 == i) { out.files.push((i, None)); }
        }
        let mut within = false;
        for l in t.lines() { if l.starts_with("<<<agentverse missing") { within = true; continue } if l == ">>>" { within = false; } if within { if let Some(i) = l.trim().split(' ').next().and_then(|n| self.by_name(n)) { out.not.push(i); } } }
        out
    }
    /// … a command: which one it was, by its message.
    fn commands(&mut self, topic: Option<i64>, c: &'static str) { let (id, key) = self.there.commands(topic, c); let i = self.put(topic, id); (self.said[i].line, self.said[i].command, self.said[i].key) = (true, c, key); }

    // ---- what goes on in the workspace ----

    fn there(&self) -> bool { !self.w.core.away.load(SeqCst) && !self.w.core.stopped.load(SeqCst) }
    fn main(&self, b: &str) -> Option<String> { bots::one(&self.w.app, b).ok()?.chat_session }
    /// The chats of the bots of which this is so: the main ones, and those that were.
    fn chats(&self, f: impl Fn(&Chat) -> bool) -> Vec<String> { self.w.core.chats.lock().unwrap().iter().filter(|(_, c)| c.made["bot"]["kind"] != "worker" && f(c)).map(|(id, _)| id.clone()).collect() }
    /// Whether bot `b` writes in his topic first, as things are.
    fn first(&self, b: &str) -> bool { self.on && !self.off.contains(b) && !self.mute.contains(b) && self.gone.is_none_or(|g| g != b) }
    /// The next words, said in chat `id`.
    fn words(&mut self, id: &str) -> String {
        self.turns += 1;
        let bot = match self.w.core.chats.lock().unwrap()[id].made["bot"]["id"].as_str() { Some(x) if x == P => P, Some(x) if x == S => S, _ => L };
        self.spoke.insert(self.turns, Spoke { chat: id.into(), bot, first: self.first(bot) });
        format!("t{}!", self.turns)
    }
    /// … with files made for them, each named in one of the ways a bot names one; or not at all.
    fn makes(&mut self, id: &str) -> String {
        let mut t = self.words(id);
        let (k, dir) = (self.turns, self.w.core.chats.lock().unwrap()[id].made["cwd"].as_str().unwrap_or("/home/coder").to_string());
        for j in 0..1 + self.die(6) {
            let end = ["pdf", "png", "xlsx", "csv", "docx"][self.die(5) as usize];
            let (name, sub) = (format!("t{k}-{j}.{end}"), ["", "out/", "reports/2026/"][self.die(3) as usize]);
            let bytes = [if end == "png" { png(40, 30, 5) } else { vec![] }, format!("T{k}-{j};").into_bytes()].concat();
            // (a command does not say where it has put them)
            let by = (self.die(3) == 0).then(|| format!("python3 make.py {k}"));
            self.w.core.writes(id, &format!("{dir}/{sub}{name}"), &bytes, by.as_deref());
            let named = self.die(8) > 0;
            if named { t.push_str(&match self.die(4) { 0 => format!("\n- `{sub}{name}`"), 1 => format!("\n- [{name}]({sub}{name})"), 2 if by.is_none() => format!("\n- `{name}`"), _ => format!("\n- {dir}/{sub}{name}") }); }
            self.made.entry(k).or_default().push(Made { name, bytes, named });
        }
        t
    }
    /// Whoever is in a turn ends it.
    fn ends(&mut self) -> Option<&'static str> {
        let all = self.chats(|c| c.runs.is_some() && c.status != "waiting");
        let id = self.one(&all)?;
        Some(match self.die(24) {
            0 => { self.w.core.end(&id, "answered", "NO_REPLY"); "he has nothing to say" }
            1 => { self.w.core.end(&id, "error", "API Error: 529 Overloaded"); "a turn breaks off" }
            2 => { let t = format!("{}\n\n{}", self.words(&id), "A paragraph about the export.\n\n".repeat(1_900)); self.w.core.end(&id, "answered", &t); "a long answer" }
            3 => { let t = format!("{}\n\n{}<b>&\n```\nx < y", self.words(&id), "| a | b |\n|---|---|\n| 1 | 2 |\n\n![x](https://x.example/a.png) "); self.w.core.end(&id, "answered", &t); "an answer with all the marks" }
            4..=10 => { let t = self.makes(&id); self.w.core.end(&id, "answered", &t); "an answer with files" }
            _ => { let t = self.words(&id); self.w.core.end(&id, "answered", &t); "answer" }
        })
    }

    /// One thing happens; what.
    async fn happens(&mut self) -> Option<&'static str> {
        let op = self.die(124);
        // (whatever is wrong passes)
        if self.w.core.stopped.load(SeqCst) && self.die(4) == 0 { self.w.core.stopped.store(false, SeqCst); }
        if self.w.core.away.load(SeqCst) && self.die(3) == 0 { self.w.core.away.store(false, SeqCst); }
        if self.there.taken().load(SeqCst) && self.die(3) == 0 { self.there.taken().store(false, SeqCst); }
        if !self.on && self.die(3) == 0 { self.talks(true).await; }
        let core = self.w.core.clone();
        let tg = self.there.clone();
        // (what only Slack does)
        if self.w.ch == CH_SL && self.die(5) == 0 { let k = self.die(ODD); if let Some(did) = tg.odd(k) { return Some(did) } }
        match op {
            0..=17 => { for _ in 0..1 + self.die(3) { let t = self.somewhere(); self.says(t, "and words"); } Some("words") }
            18..=20 => {
                let t = self.somewhere();
                let l: Vec<i64> = tg.all().iter().filter(|m| m.topic == t && m.kind != "service").map(|m| m.id).collect();
                let to = self.one(&l)?;
                let id = tg.replies(t, to, &format!("w{}. in reply", self.said.len()));
                self.put(t, id);
                Some("a reply")
            }
            21..=22 => {
                let t = self.somewhere();
                if self.die(2) == 0 { self.says(t, "look"); }
                let id = tg.forwards(t, &format!("w{}. somebody else's words", self.said.len()));
                self.put(t, id);
                Some("forwarded")
            }
            23 => { let t = self.somewhere(); self.says(t, &"ñ".repeat(4_050)); self.says(t, "the end"); Some("in pieces") }
            24..=26 => {
                let i = self.said.len().checked_sub(1 + self.die(3) as usize)?;
                let m = tg.msg(self.said[i].id);
                if m.gone || self.said[i].line || m.text.is_empty() { return None }
                tg.edits(m.id, &format!("w{i}. change {}", self.log.len()));
                Some("an edit")
            }
            27 => { let t = self.somewhere(); let k = self.die(2); let id = tg.cannot(t, k); let i = self.put(t, id); (self.said[i].line, self.said[i].command, self.said[i].key) = (true, "sticker", tg.line_of(id)); Some("a sticker") }
            28..=31 => { let t = self.somewhere(); let c = ["/status", "/stop", "/new", "/help"][self.die(4) as usize]; self.commands(t, c); Some(c) }
            32..=37 => {
                let l: Vec<Msg> = tg.all().into_iter().filter(|m| m.ours && !m.buttons.is_empty()).collect();
                let m = self.one(&l)?;
                let b = self.one(&m.buttons.concat())?;
                // (by the mark: of a line that went while Telegram said nothing the service does not know the number yet)
                if b.0 == crate::msgtext::STOP { let w: Option<String> = self.w.app.store.read(|c| Ok(c.query_row("SELECT of FROM msgr_marks WHERE mark = ?1", [&b.1[2..]], |r| r.get(0)).ok())).unwrap(); self.halted.extend(w.and_then(|n| n.parse::<i64>().ok())); }
                tg.pressed(m.id, &b.1);
                Some(match b.0.as_str() { s if crate::msgtext::STOP.is(s) => "pressed: stop", "Start over" => "pressed: anew", "Cancel" => "pressed: not anew", _ if m.text.ends_with("Who is this for?") => "pressed: to whom", _ => "pressed: an answer" })
            }
            38..=39 => {
                let t = self.somewhere()?;
                let d = tg.stops(t)?;
                self.halted.extend(self.w.words().iter().filter(|w| w.inbox.is_some_and(|n| telegram::draft_of(n) == d)).map(|w| w.id));
                Some("a draft is stopped")
            }
            40 => { let k = self.die(3); let f = tg.stranger(k); self.theirs.extend(f); Some("a stranger") }
            41..=60 => if self.there() { self.ends() } else { None },
            61..=63 => {
                let l = self.chats(|c| c.runs.is_some() && c.status == "working");
                let id = self.one(&l).filter(|_| self.there())?;
                let t = self.words(&id);
                if self.die(4) == 0 { let m = core.chats.lock().unwrap()[&id].runs.unwrap(); self.loose.insert(m); core.leaves(&id, &t); return Some("a command left running") }
                core.helps(&id, 1 + self.die(2) as usize, &t);
                Some("helpers left at work")
            }
            64..=67 => { let l = self.chats(|c| !c.tasks.is_empty() && c.status != "waiting"); let id = self.one(&l).filter(|_| self.there())?; core.reports(&id); if self.die(2) == 0 { core.speaks(&id); } Some("a report") }
            68 => { let l = self.chats(|c| c.status == "idle" && c.queue.is_empty() && c.runs.is_none() && c.off.is_none() && !c.journal.is_empty()); let id = self.one(&l).filter(|_| self.there())?; core.alone(&id); Some("a turn of his own") }
            69 => { let b = self.one(&[P, S, L])?; let id = self.main(b)?; if core.chats.lock().unwrap().values().any(|c| c.made["bot"]["kind"] == "worker" && c.status == "working") { for c in core.chats.lock().unwrap().values_mut().filter(|c| c.made["bot"]["kind"] == "worker") { c.status = "exited".into(); } core.v.fetch_add(1, SeqCst); } else { core.worker(b, &id); } Some("a worker") }
            70 => { let l = self.chats(|c| c.runs.is_some() && !c.itself && c.status == "working"); let id = self.one(&l)?; core.set(&id, |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); }); Some("asks for leave") }
            71..=72 => { for c in core.chats.lock().unwrap().values_mut() { if c.status == "waiting" { c.status = "working".into(); c.extra = json!({}); } } core.v.fetch_add(1, SeqCst); None }
            73..=74 => {
                let b = self.one(&[P, S, L]).filter(|b| Some(*b) != self.gone && self.there() && self.main(b).is_some())?;
                self.asked += 1;
                let n = self.asked as u64;
                let (yes, no) = (format!("yes {n}"), format!("no {n}"));
                let o: Vec<(&str, &str)> = if self.die(3) == 0 { vec![] } else { vec![(&yes, ""), (&no, "at all")] };
                self.w.asks(b, n, 100 + n, &format!("q{n}?"), &o);
                Some("a question")
            }
            75 => {
                let l: Vec<(String, u64, Value)> = self.w.desk.items.lock().unwrap().iter().filter(|(_, i)| !i["ask"].is_null()).map(|(k, i)| (k.0.clone(), k.1, i["ask"]["id"].clone())).collect();
                let (b, n, ask) = self.one(&l)?;
                if self.die(2) == 0 { self.w.takes_back(&b, n); return Some("a question is taken back") }
                self.app += 1;
                let _ = self.w.answers_in_app(&b, n, json!({ "ask": ask, "text": format!("a{}.", self.app), "request_id": format!("app-{}", self.app), "epoch": "e1" })).await;
                Some("answered in the app")
            }
            76..=78 => { let b = self.one(&[P, S, L])?; let chat = self.main(b)?; self.app += 1; let _ = crate::botinbox::send(Of(self.w.app.clone()), Path(b.into()), Json(json!({ "chat": chat, "content": format!("a{}. from the app", self.app), "request_id": format!("app-{}", self.app) }))).await; Some("a word in the app") }
            79 => {
                // (out of the queue of the chat, or of the box, in the app)
                let l: Vec<(String, i64)> = core.chats.lock().unwrap().iter().flat_map(|(id, c)| c.queue.iter().filter(|q| q.0 > 0).map(|q| (id.clone(), q.0)).collect::<Vec<_>>()).collect();
                let waits: Vec<(String, i64)> = self.w.app.store.inbox_rows("state = 'waiting'", &[]).unwrap().into_iter().map(|e| (e.bot, e.n)).collect();
                let n = if let Some((id, n)) = self.one(&l).filter(|_| self.there()) { self.w.app.core_delete(&format!("/projects/{WS}/sessions/{id}/queue/q{n}")).await.ok()?; n } else { let (b, n) = self.one(&waits)?; let _card = crate::botinbox::act(Of(self.w.app.clone()), Path((b, n.to_string(), "dismiss".into()))).await.ok()?; n };
                if let Some(w) = self.w.words().into_iter().find(|w| w.inbox == Some(n)) { for i in self.of(&w) { self.said[i].taken = true; } }
                Some("taken back in the app")
            }
            80 => {
                let l: Vec<(String, i64)> = self.w.app.store.inbox_rows("state = 'failed'", &[]).unwrap().into_iter().map(|e| (e.bot, e.n)).collect();
                if let Some((b, n)) = self.one(&l) {
                    let w = self.w.words().into_iter().find(|w| w.inbox == Some(n));
                    // (it may go, and the answer that it did not come: the adapter knows the number)
                    let r = crate::botinbox::act(Of(self.w.app.clone()), Path((b, n.to_string(), "retry".into()))).await;
                    if let Some(w) = w { for i in self.of(&w) { self.said[i].again += 1; } }
                    let _card = r.ok()?;
                    return Some("sent once more from the app")
                }
                let l: Vec<i64> = self.w.words().iter().filter(|w| w.went == "failed").map(|w| w.id).collect();
                let id = self.one(&l)?;
                let _said = crate::msgapi::again(Of(self.w.app.clone()), Path(id)).await.ok()?;
                self.anew.insert(id);
                Some("the answer once more")
            }
            81..=82 => {
                let b = self.one(&[P, S, L]).filter(|b| Some(*b) != self.gone)?;
                let on = self.off.contains(b);
                self.w.switch(b, on).await.ok()?;
                if on { self.off.remove(b); } else { self.off.insert(b); self.ever_off.insert(b); }
                Some(if on { "a bot is switched on" } else { "a bot is switched off" })
            }
            83 => { let mut all = self.w.app.store.get_kv("bots").unwrap().unwrap(); let n = all.as_array().unwrap().len() as u64; let i = self.die(n) as usize; all[i]["name"] = json!(["Captain", "Pilot", "Sova", "<Lira> & Co"][self.die(4) as usize]); self.w.app.store.put_kv("bots", &all).unwrap(); Some("a bot is renamed") }
            84 => if self.on && self.die(2) == 0 { self.talks(false).await; Some("the dialogue is off") } else { None },
            85 => { let all = tg.stand(); let t = self.one(&all)?; tg.deletes_topic(t); Some("a topic is deleted") }
            86 => if self.gone.is_none() && self.die(3) == 0 { let b = self.one(&[P, S, L])?; if bots::delete(Of(self.w.app.clone()), Path(b.into())).await.is_err() { return None } self.gone = Some(b); Some("a bot is deleted") } else { None },
            87 => { let l = self.chats(|c| c.runs.is_some() && c.status != "waiting" && c.line.is_empty() && c.lying.is_empty()); let id = self.one(&l).filter(|_| self.there())?; { let all = core.chats.lock().unwrap(); self.loose.extend(all[&id].runs.into_iter().chain(all[&id].joined.iter().copied())); } core.limits(&id, self.w.now + self.x as i64 % 3 * 60_000); Some("cut by the limit") }
            // (the engine has heard the message in the turn it had begun by itself, or in that of the one before)
            88 => { let l = self.chats(|c| !c.line.is_empty() && c.runs.is_some() && c.status != "waiting"); let id = self.one(&l).filter(|_| self.there())?; core.hears(&id); Some("two at once") }
            89 => { if tg.chance().lock().unwrap().is_none() { let n = 6 + self.die(20); self.rough(n); Some("Telegram is rough") } else { *tg.chance().lock().unwrap() = None; None } }
            90 => { tg.taken().store(true, SeqCst); Some("somebody else listens") }
            91 => { let ms = [600_000, 3_700_000][self.die(2) as usize]; self.w.now += ms; Some("time passes") }
            // ---- files, what he speaks, what the bots say first
            100..=104 => { let t = self.somewhere(); let (theirs, worded) = (self.die(6) == 0, self.die(3) > 0); self.sends(t, theirs, 1, if worded { 0 } else { 1 }, 1).await.then_some("a file") }
            105..=106 => {
                // (they come as messages of their own, one of them with the words; now and then the rest of them a while later)
                let (t, n) = (self.somewhere(), 2 + self.die(4));
                let (worded, apart) = (self.die(n + 1), if self.die(3) == 0 { 1 + self.die(n - 1) } else { n });
                self.sends(t, false, n as usize, worded as usize, apart as usize).await.then_some(if apart < n { "an album in two halves" } else { "an album" })
            }
            107..=109 => {
                let i = self.said.len();
                // (the recogniser stands beside Telegram, whoever he talks through)
                let heard = [Some((200, String::new())), Some((401, "Invalid API key".into())), Some((503, "busy".into()))].into_iter().nth(self.die(9) as usize);
                // (now and then in reply to a question of a bot's)
                let asks: Vec<Msg> = tg.all().into_iter().filter(|m| m.ours && m.text.starts_with('q') && !m.buttons.is_empty()).collect();
                let q = self.one(&asks).filter(|_| self.die(3) == 0);
                let t = match &q { Some(m) => m.topic, None => self.somewhere() };
                let id = tg.speaks(t, &format!("w{i}. said aloud"), q.map(|m| m.id))?;
                self.w.tg.hears.lock().unwrap().extend(heard);
                self.put(t, id);
                self.said[i].voice = true;
                Some("spoken")
            }
            110..=113 => {
                let l = self.chats(|c| c.status == "idle" && c.queue.is_empty() && c.runs.is_none() && c.off.is_none());
                let id = self.one(&l).filter(|_| self.there())?;
                core.event(&id, [json!({ "type": "job", "job": 7, "run": op, "name": "Digest" }), json!({ "type": "worker_done", "worker": "w1", "title": "docs" }), json!({ "type": "wait_over", "wait": 1 })][self.die(3) as usize].clone());
                Some("a turn nobody has asked for")
            }
            114..=115 => {
                let b = self.one(&[P, S, L]).filter(|b| Some(*b) != self.gone)?;
                let on = self.mute.contains(b);
                self.w.lets_first(b, on).await.ok()?;
                if on { self.mute.remove(b); } else { self.mute.insert(b); self.ever_mute.insert(b); }
                Some(if on { "he may write first" } else { "he is not to write first" })
            }
            116..=117 => {
                let b = self.one(&[P, S, L]).filter(|b| Some(*b) != self.gone)?;
                let (bot, chat) = (bots::one(&self.w.app, b).ok()?, self.main(b).unwrap_or_default());
                self.app += 1;
                let n = self.app;
                for _ in 0..1 + self.die(2) { crate::msgfirst::calls(&self.w.app, &bot, &chat, &format!("e1:{n}"), &format!("call{n}. a password is needed")); }
                self.calls.push((n, b, self.first(b)));
                Some("he calls")
            }
            118..=119 => {
                // (by his tool, in his turn: it takes nothing while his box is shut)
                let l = self.chats(|c| c.runs.is_some() && c.status == "working");
                let id = self.one(&l).filter(|_| self.there())?;
                core.read(&format!("~/.cloudos/outbox/{id}/.open"))?;
                self.app += 1;
                let (n, at) = (self.app, format!("~/.cloudos/outbox/{id}/r-{}-1", self.app));
                let bot = match core.chats.lock().unwrap()[&id].made["bot"]["id"].as_str() { Some(x) if x == P => P, Some(x) if x == S => S, _ => L };
                core.put_all(vec![(format!("{at}/report.md"), format!("digest{n}. The outcome of the day.").into_bytes()), (format!("{at}/files/r{n}-0.pdf"), format!("R{n}-0;").into_bytes()), (format!("{at}/files/r{n}-1.png"), [png(30, 20, 3), format!("R{n}-1;").into_bytes()].concat())]);
                self.handed.push((n, bot, id));
                Some("something is handed in")
            }
            120..=123 => if self.there() { self.ends() } else { None },
            _ if self.calm => None,
            92 => { core.stopped.store(true, SeqCst); core.restart(); Some("the workspace stops") }
            93 => { core.away.store(true, SeqCst); core.restart(); Some("the adapter begins anew") }
            94..=95 => { let f = [Fault::DeafBefore, Fault::DeafAfter, Fault::Sick, Fault::Torn][self.die(4) as usize]; let k = 1 + self.die(9) as usize; *core.fault.lock().unwrap() = Some((core.count.load(SeqCst) + k, f)); Some("a request goes wrong") }
            96..=97 => { let after = Duration::from_micros(self.die(30_000)); self.dark = self.die(3) == 0; Some(if self.round(1_000, Some(after)).await { "it was quicker" } else { "the service dies" }) }
            _ => {
                let after = self.die(2) == 0;
                if self.die(2) == 0 { let k = 1 + self.die(9) as usize; *core.fault.lock().unwrap() = Some((core.count.load(SeqCst) + k, if after { Fault::KillAfter } else { Fault::KillBefore })); }
                else { let mut n = self.die(5); let was = tg.chance().lock().unwrap().take(); *tg.chance().lock().unwrap() = Some(Box::new(move |m, _| { if matches!(m, "sendChatAction" | "answerCallbackQuery" | "chat.postEphemeral") { return None } if n == 0 { return Some(if after { Bad::KillAfter } else { Bad::KillBefore }) } n -= 1; None })); drop(was); }
                self.dark = self.die(3) == 0;
                let lived = self.round(3_000, None).await;
                *core.fault.lock().unwrap() = None;
                *tg.chance().lock().unwrap() = None;
                Some(if lived { "no such request" } else { "the service dies at a request" })
            }
        }
    }
    /// The messages a word of his was said in.
    fn of(&self, w: &Word) -> Vec<usize> { self.said.iter().enumerate().filter(|(_, s)| { let n = self.there.name(s.id); w.message == n || w.heard.contains_key(&n) }).map(|x| x.0).collect() }
    /// The dialogue is switched off: what has not been heard by then nobody hears, and nothing is said of what is open. Or on: from then on he is heard.
    async fn talks(&mut self, on: bool) {
        if !on {
            let words = self.w.words();
            for i in 0..self.said.len() { let n = self.there.name(self.said[i].id); if !words.iter().any(|w| (w.message == n || w.heard.contains_key(&n)) && (w.inbox.is_some() || w.state == "done")) { self.said[i].deaf = true; } }
            self.hushed.extend(words.iter().filter(|w| w.state != "done" || w.went.is_empty()).map(|w| w.id));
        }
        self.w.channel(json!({ "talk": on })).await.unwrap();
        self.on = on;
        // (his bot is asked for the updates at the next look: what was said until now is of before. The clocks may differ by ten seconds)
        if on { self.w.now += 2_000; let mut all = channels::channels(&self.w.app); all[0].talk_at = self.w.now + 10_000; self.w.app.store.put_kv(channels::KV_CHANNELS, &json!(all)).unwrap(); self.w.now += 1_000; self.w.ticks(); }
    }
    /// So many requests in a hundred go wrong at Telegram: it has done nothing, or done it and says nothing, asks to wait, refuses — for good now and then, in one life of five.
    fn rough(&mut self, rate: u64) {
        let (seed, hard) = (mix(self.x), self.seed % 5 == 2);
        let mut n: HashMap<String, u64> = HashMap::new();
        *self.there.chance().lock().unwrap() = Some(Box::new(move |m, _| {
            let k = n.entry(m.to_string()).or_default();
            *k += 1;
            let h = mix(seed ^ mix(m.bytes().fold(7u64, |a, b| a.wrapping_mul(31) + b as u64) ^ *k));
            if h % 100 >= rate { return None }
            // (a file breaks off on its way, or its address is good no more)
            if m == "download" { return Some(match (h >> 8) % 5 { 0 | 1 => Bad::Cut, 2 => Bad::No(404, ""), 3 => Bad::Wait(1 + (h >> 16) % 5), _ => Bad::Before }) }
            Some(match (h >> 8) % 20 { 0..=6 => Bad::Before, 7..=13 => Bad::After, 14..=17 => Bad::Wait(1 + (h >> 16) % 40), 18 if matches!(m, "sendRichMessage" | "chat.postMessage") || hard => Bad::No(400, "Bad Request: something odd"), 19 if hard => Bad::No(403, "Forbidden: bot was blocked by the user"), _ => Bad::Before })
        }));
    }

    async fn whole(mut self) -> BTreeMap<&'static str, u64> {
        let told = std::env::var("PLAY").is_ok();
        for step in 0..84 {
            let Some(did) = self.happens().await else { continue };
            *self.met.entry(did).or_default() += 1;
            self.log.push(format!("{step} {did}"));
            if told { eprintln!("life {}, {step}: {did}", self.seed); }
            let ms = [1_000, 3_000, 3_000, 11_000, 31_000][self.die(5) as usize];
            self.round(ms, None).await;
            *self.w.core.fault.lock().unwrap() = None;
            if told { eprintln!("{}\n   pushes: {:?}", self.stands(), self.w.pushes().iter().map(|p| p.chars().take(60).collect::<String>()).collect::<Vec<_>>()); }
        }
        self.heals().await;
        self.judged().await;
        std::mem::take(&mut self.met)
    }
    /// Everything is well again, and there is time: whoever is asked answers, nobody waits.
    async fn heals(&mut self) {
        let (core, tg) = (self.w.core.clone(), self.there.clone());
        *tg.chance().lock().unwrap() = None;
        tg.taken().store(false, SeqCst);
        tg.heals();
        self.w.tg.hears.lock().unwrap().clear();
        core.stopped.store(false, SeqCst); core.away.store(false, SeqCst);
        for c in core.chats.lock().unwrap().values_mut() { if c.status == "waiting" { c.status = "working".into(); c.extra = json!({}); } if c.made["bot"]["kind"] == "worker" { c.status = "exited".into(); } }
        core.v.fetch_add(1, SeqCst);
        if !self.on { self.talks(true).await; }
        for b in std::mem::take(&mut self.off) { if Some(b) != self.gone { self.w.switch(b, true).await.unwrap(); } }
        for b in std::mem::take(&mut self.mute) { if Some(b) != self.gone { self.w.lets_first(b, true).await.unwrap(); } }
        self.log.push("well again".into());
        for last in [false, true] {
            // (what Slack has lost on its way is read once in ten minutes)
            if self.w.ch == CH_SL { self.w.now += 660_000; self.round(3_000, None).await; }
            if last {
                self.well = self.turns;
                for b in [P, S, L] {
                    if Some(b) == self.gone { continue }
                    let t = self.w.topic(b).filter(|t| tg.stand().contains(t));
                    if self.die(2) == 0 || !self.sends(t, false, 1, 0, 1).await { self.says(t, "last"); }
                    if let Some(id) = self.main(b).filter(|id| core.chats.lock().unwrap().get(id).is_some_and(|c| c.status == "idle" && c.runs.is_none())) { core.event(&id, json!({ "type": "job", "job": 9, "run": 1, "name": "Last" })); }
                }
            }
            let mut calm = 0;
            for n in 0.. {
                assert!(n < 260, "seed {}: it does not come to rest {}\n{}", self.seed, self.stands(), self.journals());
                let (words, outs) = (self.w.words(), self.w.outs());
                let asked = |m: &Msg| words.iter().any(|w| w.state == "asked" && outs.iter().any(|o| o.key == format!("who:{}", w.id) && o.taken.first() == Some(&tg.name(m.id))));
                for m in tg.all().into_iter().filter(|m| m.ours && !m.buttons.is_empty() && asked(m)) { let b = self.one(&m.buttons.concat()).unwrap(); tg.pressed(m.id, &b.1); }
                for id in self.chats(|c| c.runs.is_some() || !c.tasks.is_empty()) { if core.chats.lock().unwrap()[&id].runs.is_some() { let t = self.words(&id); core.end(&id, "answered", &t); } else { core.reports(&id); } }
                // (what a bot says first is looked at again after a minute, while something held it)
                self.round(if n < 60 && calm < 3 { 5_000 } else { 61_000 }, None).await;
                calm = if self.still() { calm + 1 } else { 0 };
                if calm == 5 { break }
            }
        }
    }
    /// Whose word it is he was asked in a topic he has deleted since, or in one that takes nothing of ours any more.
    fn unasked(&self, w: &Word) -> bool { w.state == "asked" && self.w.outs().iter().any(|o| o.key == format!("who:{}", w.id) && (o.state == "failed" || o.taken.first().is_some_and(|n| self.there.ever().iter().any(|m| m.gone && self.there.name(m.id) == *n)))) }
    /// Nothing waits for anything any more.
    fn still(&self) -> bool {
        self.chats(|c| c.runs.is_some() || !c.queue.is_empty() || !c.tasks.is_empty() || c.off.is_some()).is_empty() && self.there.owed() == 0 && self.w.words().iter().all(|w| w.state == "done" || self.unasked(w)) && self.w.outs().iter().all(|o| o.state != "waiting" && (o.kind != "note" || o.state != "sent"))
            && self.w.app.store.read(|c| Ok(rows::jobs(c, "1", &[])?.is_empty())).unwrap()
    }
    /// All there is to see of it, for whoever looks why it fell.
    fn stands(&self) -> String {
        let feed = |t: Option<i64>| self.there.ever().iter().filter(|m| m.topic == t && m.kind != "service").map(|m| format!("      {}{}{}{}: {}{}", m.id, if m.gone { " (gone)" } else { "" }, if m.ours { " bot" } else { " he" }, m.reply.map(|r| format!(" ↩{r}")).unwrap_or_default(), if matches!(m.kind, "file" | "photo") { format!("[{} {}]", m.kind, m.name) } else { m.text.replace('\n', " ").chars().take(70).collect::<String>() }, if m.buttons.is_empty() { "" } else { " […]" })).collect::<Vec<_>>().join("\n");
        let topics: Vec<Option<i64>> = [None].into_iter().chain({ let mut l: Vec<i64> = self.there.ever().iter().filter_map(|m| m.topic).collect(); l.sort(); l.dedup(); l }.into_iter().map(Some)).collect();
        let name = |b: &str| match b { P => "P", S => "S", L => "L", _ => "-" }.to_string();
        format!("\n{:?}\n   owed: {}, the ear: {:?}\n   on {}, off {:?}, not first {:?}, gone {:?}, read {:?}\n{}\n   words:\n{}\n   out:\n{}\n   jobs: {:?}\n   said: {}\n{}", self.log, self.there.owes(), self.w.app.store.read(|c| rows::trouble(c, if self.w.ch == CH { EAR } else { EAR_SL })).unwrap(), self.on, self.off.iter().map(|b| name(b)).collect::<Vec<_>>(), self.mute.iter().map(|b| name(b)).collect::<Vec<_>>(), self.gone.map(name), [P, S, L].map(|b| (name(b), self.main(b).map(|c| (self.w.app.store.read(|x| rows::seen(x, self.w.ch, b, &c)).unwrap(), self.w.core.chats.lock().unwrap().get(&c).and_then(|c| c.journal.last()?["seq"].as_i64()))))),
            topics.iter().map(|t| format!("   {t:?} {}\n{}", t.and_then(|t| self.whose.get(&t)).map(|b| name(b)).unwrap_or_default(), feed(*t))).collect::<Vec<_>>().join("\n"),
            self.w.words().iter().map(|w| format!("      {} {} {} m{} {:?} in {:?} ask {:?} {}..{:?} floor {} told {:?} went {} {:?}{}", w.id, w.state, name(&w.bot), w.message, w.place, w.inbox, w.ask, w.began.unwrap_or(0), w.ended, w.floor, w.told, w.went, w.error, if w.state == "given" { self.w.app.store.inbox_rows("n = ?1", &[&w.inbox]).unwrap().pop().map(|e| format!(" | {} {:?} ends {} tries {} next {} error {:?}, the matter {:?}", e.state, e.why, e.ends, e.tries, (e.next_at - self.w.now) / 1000, e.error, self.w.core.matters.lock().unwrap().iter().filter(|m| m.n == w.inbox).cloned().collect::<Vec<_>>())).unwrap_or_default() } else { String::new() })).collect::<Vec<_>>().join("\n"),
            self.w.outs().iter().map(|o| format!("      {} {} {} {} w{} {}{} {:?} fly {:?} tries {} {:?}: {}", o.id, o.key, o.kind, name(&o.bot), o.word, o.state, if o.unsure { " unsure" } else { "" }, o.taken, o.flying, o.tries, o.error, o.body.to_string().chars().take(90).collect::<String>())).collect::<Vec<_>>().join("\n"),
            self.w.app.store.read(|c| rows::jobs(c, "1", &[])).unwrap(), self.said.iter().enumerate().map(|(i, s)| format!("w{i}=m{}{}{}{}{}", s.id, if s.deaf { "-" } else { "" }, s.command, if s.file.is_empty() { String::new() } else { format!("[{}{}]", s.file, if s.big { " big" } else { "" }) }, if s.voice { "[voice]" } else { "" })).collect::<Vec<_>>().join(" "), self.w.core.brief())
    }

    /// The whole journals of the chats, and what every message in them came to (a life that fell writes them).
    fn journals(&self) -> String {
        let (all, m) = (self.w.core.chats.lock().unwrap(), self.w.core.matters.lock().unwrap());
        let line = |e: &Value| { let k = e["kind"].as_str().unwrap_or(""); format!("{}{} {}", e["seq"], k, match k { "user" => format!("{} [{}]", e["qid"].as_str().or(e["bot_event"]["type"].as_str()).unwrap_or(""), own(e).trim().replace('\n', " ").chars().take(24).collect::<String>()), "task" => format!("{} {} {}", e["task_id"].as_str().unwrap_or(""), e["subtype"].as_str().unwrap_or(""), e["status"].as_str().unwrap_or("")), "result" => format!("{:?}{}{}", turn_of(e["text"].as_str().unwrap_or("")), if e["stopped"] == true { " stopped" } else { "" }, if e["is_error"] == true { " error" } else { "" }), "system" => e["subtype"].to_string(), _ => String::new() }) };
        all.iter().map(|(id, c)| format!("CHAT {} {}\n{}\n", &id[..8], c.made["bot"]["id"], c.journal.iter().filter(|e| !matches!(e["kind"].as_str(), Some("assistant" | "tool_result"))).map(line).collect::<Vec<_>>().join(" · "))).collect::<String>() + &m.iter().enumerate().map(|(k, m)| format!("MATTER {k} {:?} said {:?}{}{}{}\n", m.n, m.said.iter().map(|t| turn_of(t).unwrap_or("quiet")).collect::<Vec<_>>(), if m.over { " over" } else { "" }, if m.blurred { " blurred" } else { "" }, if m.stopped { " stopped" } else { "" })).collect::<String>()
    }

    /// What must be true at the end of a life.
    async fn judged(&mut self) {
        let (words, outs, there, seed) = (self.w.words(), self.w.outs(), self.there.clone(), self.seed);
        let all = there.ever();
        let msg = |n: i64| all.iter().find(|m| m.id == n).unwrap();
        macro_rules! must { ($is:expr, $($what:tt)+) => { assert!($is, "seed {seed}: {}\n{}\n{}", format!($($what)+), self.stands(), self.journals()) } }
        // every message of ours is one part of one row, every part that was taken one message, or a notice in its topic
        let mut whose: HashMap<i64, usize> = HashMap::new();
        for (k, o) in outs.iter().enumerate() { for n in &o.taken { let n = there.number(n); must!(whose.insert(n, k).is_none() && msg(n).ours, "message {n} is there for two"); } }
        // (in one life of five Telegram refuses in words nobody knows, a question whose message that is too: what is not found for that goes once more, and is written down for one that may stand there twice. Slack is asked again until it says)
        // (sent the way of before, a list has dots for its dashes, and a line of nothing before it)
        let start = |t: &str| t.replace('•', "-").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(12).collect::<String>();
        // (… and that one may have been refused for good. A line of state says something else a moment later: the one that went once more is known by whose it is)
        let same = |o: &Out, m: &Msg| if o.kind == "file" { o.body["name"] == m.name.as_str() } else { ["md", "text"].iter().filter_map(|k| o.body[*k].as_str()).any(|t| start(t) == start(&m.text)) };
        let twice = |m: &Msg| self.w.ch == CH && seed % 5 == 2 && !whose.contains_key(&m.id) && outs.iter().any(|o| o.unsure && (o.state == "failed" && same(o, m) || o.taken.iter().any(|n| { let x = msg(there.number(n)); x.id != m.id && x.topic == m.topic && (start(&x.text) == start(&m.text) || o.kind == "note" && x.reply == m.reply && x.kind == m.kind && m.id < x.id && m.buttons.iter().flatten().any(|b| b.0 == crate::msgtext::STOP)) })));
        for m in all.iter().filter(|m| m.ours && !m.gone && m.kind != "service") { must!(whose.contains_key(&m.id) || twice(m) || m.topic.is_none_or(|t| !self.whose.contains_key(&t)) && turn_of(&m.text).is_none_or(|_| self.seed.is_multiple_of(3)), "message {} is nobody's", m.id); }
        for o in &outs { must!(matches!(o.state.as_str(), "sent" | "failed" | "gone") && o.flying.is_none(), "row {} is not over", o.id); }
        // the words of a turn stand there once, and then not among the notices of the same chat — while the journals read, and nothing went a second time from the app
        // (… but where he has asked in a thread of Slack and beside it, and one text answers both: then it stands in both)
        let his_topic = |m: &Msg| m.topic.is_some_and(|t| self.whose.contains_key(&t));
        let thread = |m: &Msg| if self.w.ch == CH_SL { self.w.sl.post(m.id).thread } else { None };
        for k in 1..=self.turns {
            let t = format!("t{k}!");
            let l: Vec<&Msg> = all.iter().filter(|m| m.ours && !m.gone && !matches!(m.kind, "file" | "photo") && turn_of(&m.text) == Some(&t) && !twice(m)).collect();
            let mut at: Vec<_> = l.iter().filter(|m| his_topic(m)).map(|m| (m.topic, thread(m))).collect();
            let n = at.len();
            at.sort();
            at.dedup();
            must!(at.len() == n, "{t} stands there {n} times");
            must!(n == 0 || l.len() == n || !self.calm || self.met.contains_key("the answer once more"), "{t} stands there, and among the notices: {:?}", l.iter().map(|m| (m.id, m.topic)).collect::<Vec<_>>());
        }
        // what the bots were given: each word once, in the order it was said in its topic, with its own files and nobody else's, each of which lies where the bot is told
        let chats = self.w.core.chats.lock().unwrap().clone();
        let mut given: HashMap<String, usize> = HashMap::new();
        let (mut passed, mut denied): (HashMap<usize, usize>, HashSet<usize>) = Default::default();
        for c in chats.values() {
            let mut last: HashMap<Option<&str>, usize> = HashMap::new();
            for e in c.journal.iter().filter(|e| e["kind"] == "user") {
                for t in tokens(&own(e)).into_iter().filter(|t| t.starts_with('a')) { *given.entry(t).or_default() += 1; }
                let s = self.stand(e);
                let mine: std::collections::BTreeSet<usize> = s.words.iter().copied().chain(s.files.iter().map(|f| f.0)).collect();
                for i in &mine { *given.entry(format!("w{i}.")).or_default() += 1; }
                for (i, at) in &s.files { *passed.entry(*i).or_default() += 1; if let Some(at) = at { must!(self.w.core.read(at).as_deref().and_then(stamped) == Some(*i), "{at}, the file of w{i}, has other bytes"); } }
                denied.extend(&s.not);
                if let Some(w) = e["qid"].as_str().and_then(|q| q.strip_prefix("in:")?.parse::<i64>().ok()).and_then(|n| words.iter().find(|w| w.inbox == Some(n))) { let of = self.of(w); must!(mine.iter().chain(&s.not).all(|i| of.contains(i)), "word {} was given with something of another message: {mine:?}, not {:?}, {of:?}", w.id, s.not); }
                for i in &mine {
                    // (one that was asked whose it is, sent once more, or given in answer to a question goes when it goes)
                    let s = &self.said[*i];
                    if s.bot.is_none() || s.again > 0 || there.late(s.id) || words.iter().any(|w| (w.ask.is_some() || outs.iter().any(|o| o.key == format!("who:{}", w.id))) && self.of(w).contains(i)) { continue }
                    if let Some(was) = last.insert(s.bot, *i) { must!(was < *i, "w{i} was given behind w{was}"); }
                }
            }
        }
        let lines: Vec<&str> = outs.iter().filter(|o| o.kind == "line").filter_map(|o| o.body["text"].as_str()).collect();
        let matters: Vec<Matter> = self.w.core.matters.lock().unwrap().clone();
        let answers: HashMap<i64, Value> = self.w.core.bodies.lock().unwrap().iter().filter(|(n, _)| **n < 0).map(|(n, b)| (*n, b["item_answer"].clone())).collect();
        for (i, s) in self.said.iter().enumerate() {
            let n = given.get(&format!("w{i}.")).copied().unwrap_or(0);
            must!(n <= 1 + s.again, "w{i} was given {n} times");
            if s.deaf { continue }
            if s.line {
                // (a command, a sticker: one line; or what it asked for did not come about, and that is said; a bot who is deleted meanwhile says nothing)
                let l = outs.iter().filter(|o| o.key == s.key).count();
                must!(l == 1 || l == 0 && there.unheard(s.id) || l == 0 && (s.command == "/stop" || s.command == "/status") && (s.bot.is_some_and(|b| self.gone == Some(b)) || outs.iter().any(|o| o.key.starts_with("job:"))), "{} (m{}) has {l} lines", s.command, s.id);
                continue
            }
            let Some(w) = words.iter().find(|w| self.of(w).contains(&i)) else { must!(there.unheard(s.id), "w{i} is lost"); continue };
            // (nothing is told of a word that was open when the dialogue was switched off, nor in the topic of a bot who is no more)
            let untold = self.hushed.contains(&w.id) || self.gone.is_some_and(|b| b == w.bot) || self.met.contains_key("the dialogue is off");
            if !s.file.is_empty() {
                let (n, went, line) = (passed.get(&i).copied().unwrap_or(0), self.of(w).iter().any(|i| given.contains_key(&format!("w{i}."))), lines.iter().any(|l| l.contains(&s.file)));
                must!(n <= 1 + s.again && (!s.big || n == 0), "the file of w{i} was given {n} times");
                must!(n > 0 || line || !went || untold, "the file of w{i} is with nobody, and no line names it");
                must!(!denied.contains(&i) || line || untold, "the bot is told that the file of w{i} is not there, and he is not");
                *self.met.entry(if n > 0 { "a file is there" } else if line { "a file is told of" } else { "a file whose word did not go" }).or_default() += 1;
            }
            if s.voice && n > 0 {
                let l: Vec<&Out> = outs.iter().filter(|o| o.key == format!("hv:{}:{}", self.w.ch, there.name(s.id))).collect();
                must!(l.len() == 1 || untold, "what was heard in w{i} stands there {} times", l.len());
                for o in l.iter().filter(|o| o.state == "sent") { let m = msg(there.number(&o.taken[0])); must!(m.text.contains(&format!("w{i}.")) && (self.w.ch == CH_SL || m.quiet && (m.topic != msg(s.id).topic || m.reply == Some(s.id) || msg(s.id).gone)), "what was heard in w{i}: {m:?}"); *self.met.entry("heard").or_default() += 1; }
            }
        }
        for w in &words {
            if self.unasked(w) || self.hushed.contains(&w.id) { continue }
            must!(w.state == "done", "word {} is open", w.id);
            let mine = self.of(w);
            let again = mine.iter().map(|i| self.said[*i].again).max().unwrap_or(0);
            // (what comes behind the answer is no second one)
            let ends: Vec<&Out> = outs.iter().filter(|o| o.word == w.id && !matches!(o.kind.as_str(), "note" | "file") && !rows::is_late(o)).collect();
            let told = w.told.as_ref().is_some_and(|k| outs.iter().any(|o| o.key == *k));
            // what the bot has said to it, by the workspace: its words in the turns of its number, the last one that says something
            let of: Vec<(usize, &Matter)> = matters.iter().enumerate().filter(|(_, m)| m.n.is_some_and(|n| Some(n) == w.inbox && n > 0 || n < 0 && w.ask.as_ref().is_some_and(|a| answers[&n]["n"].as_i64().zip(answers[&n]["ask"].as_i64()).is_some_and(|(i, q)| format!("{i}:{q}") == *a)))).collect();
            let loud = |m: &Matter| m.said.iter().rfind(|t| !quiet(t)).cloned();
            must!(of.len() <= 1, "word {} has {} matters", w.id, of.len());
            if ends.is_empty() { must!(told || w.ask.is_some() && of.first().is_none_or(|(_, m)| m.over || m.blurred || loud(m).is_none()) || w.state == "done" && w.message.is_empty() && w.ask.is_some(), "word {} has no end", w.id); continue }
            must!(ends.len() <= 1 + again, "word {} has {} ends", w.id, ends.len());
            let o = ends[ends.len() - 1];
            // where: in the topic of its bot, the one he has now or had; of a bot who has none, where it was said
            for n in &o.taken { let m = msg(there.number(n)); must!(m.topic.is_some_and(|t| self.whose.get(&t) == Some(&w.bot.as_str())) || there.place(m.topic) == w.place || self.gone.is_some_and(|b| b == w.bot) || m.topic.is_none(), "the end of word {} went into {:?}", w.id, m.topic); }
            if o.state == "failed" { self.met.entry("an answer that did not go").and_modify(|n| *n += 1).or_insert(1); continue }
            if o.kind == "answer" {
                let t = msg(there.number(&o.taken[0])).text.clone();
                let Some((k, m)) = of.first() else { must!(false, "word {} has an answer nobody gave", w.id); continue };
                let said = turn_of(&t).unwrap_or("");
                must!(m.blurred || m.said.iter().any(|x| turn_of(x) == Some(said)), "word {} has the answer {said}, of another one", w.id);
                must!(m.blurred || m.over || self.loose.contains(k) || loud(m).as_deref().and_then(turn_of) == Some(said), "word {} has the answer {said}, not his last word", w.id);
                // … and what came of a command he had left running then is told there as well — unless the bot, or the dialogue, was off meanwhile: then as any
                if self.loose.contains(k) && !m.blurred && !m.over && !self.ever_off.contains(w.bot.as_str()) && self.gone.is_none_or(|b| b != w.bot) && !self.met.contains_key("the dialogue is off") {
                    let at = m.said.iter().position(|x| turn_of(x) == Some(said)).unwrap_or(0);
                    for x in m.said[at + 1..].iter().filter(|x| !quiet(x)).filter_map(|x| turn_of(x)) {
                        must!(all.iter().any(|m| m.ours && turn_of(&m.text) == Some(x)) || outs.iter().any(|o| o.word == w.id && o.state == "failed") && self.pushes.iter().any(|p| p.contains(x)), "{x}, which came of what word {} had left running, is told nowhere: {:?}", w.id, self.pushes);
                        *self.met.entry("told later").or_default() += 1;
                        if self.calm && !self.anew.contains(&w.id) { must!(!self.pushes.iter().any(|p| p.contains(x)), "{x}, said later, was told twice: {:?}", self.pushes); }
                    }
                }
                *self.met.entry("answered there").or_default() += 1;
                // (a turn for two words, the bot of one of which was off, is told to each of them; and a word of the app whose turn he has stopped here is told of by the app in its own way: with the last words of the chat, which are those of the turn before)
                let halted = matters.iter().any(|m| m.stopped && !words.iter().any(|w| w.inbox.is_some() && w.inbox == m.n));
                if self.calm && !halted && !self.anew.contains(&w.id) && matters.iter().filter(|m| m.said.iter().any(|x| turn_of(x) == Some(said))).count() < 2 && !matters.iter().any(|m| m.blurred && m.said.iter().any(|x| turn_of(x) == Some(said))) { must!(!self.pushes.iter().any(|p| p.contains(said)), "{said} was told twice: {:?}", self.pushes); }
            } else {
                // (a line in place of an answer: there was none)
                let said = of.first().filter(|(_, m)| !m.over && !m.blurred).and_then(|(_, m)| loud(m));
                let line = o.body["text"].as_str().unwrap_or("");
                // (one that was taken back in the app while a try of it was on its way says that the answer, if there is one, is in the app. One the limit has cut off is over when his next word goes past that, and what the bot says to it after all comes behind the line)
                let later = |t: &str| outs.iter().any(|o| o.word == w.id && rows::is_late(o) && turn_of(o.body["md"].as_str().unwrap_or("")) == turn_of(t));
                must!(said.as_deref().is_none_or(later) || self.gone.is_some_and(|b| b == w.bot) || line.starts_with("The bot answered this together") && all.iter().any(|m| m.ours && turn_of(&m.text) == said.as_deref().and_then(turn_of)) || line.contains("the answer will be there") || w.ask.is_some() && line.contains("this question has been answered already"), "the answer to word {} is lost: {said:?}, “{line}”", w.id);
                *self.met.entry("a line in place of an answer").or_default() += 1;
            }
        }
        // the files of an answer: every one it names stands behind it, once, as it was made for it, or a line says where it is; no other one does
        let (gone, once_off) = (self.gone, self.met.contains_key("the dialogue is off"));
        let steady = move |b: &str| gone.is_none_or(|g| g != b) && !once_off;
        let bytes_of = |name: &str| -> Option<(Vec<u8>, bool)> { if let Some(n) = name.strip_prefix('r') { let end = name.ends_with(".png"); let n = n.split('.').next()?; return Some(([if end { png(30, 20, 3) } else { vec![] }, format!("R{n};").into_bytes()].concat(), true)) } self.made.values().flatten().find(|m| m.name == name).map(|m| (m.bytes.clone(), m.named)) };
        for o in outs.iter().filter(|o| o.kind == "file") {
            let (name, of) = (o.body["name"].as_str().unwrap_or(""), o.body["of"].as_str().unwrap_or(""));
            if o.state == "gone" { continue }
            let Some((bytes, named)) = bytes_of(name) else { must!(false, "{name} is no file of a bot's"); continue };
            must!(named, "{name} goes, and no answer names it");
            // (of a word that was sent once more from the app the rows of the first time have other keys, and what they stood behind has too: msgrun.rs `again`)
            let a = outs.iter().find(|a| a.key == of && o.key.strip_prefix(&format!("f:{of}:")).is_some_and(|k| !k.contains(':')));
            if let (Some(a), Some(k)) = (a, name.strip_prefix('t').and_then(|n| n.split('-').next())) { must!(turn_of(a.body["md"].as_str().unwrap_or("")) == Some(&format!("t{k}!")), "{name} stands behind {}", a.body["md"]); }
            for n in &o.taken { let m = msg(self.there.number(n)); must!(m.name == name && m.bytes == bytes, "{name} has other bytes: {}", m.name); if let Some(a) = a.filter(|a| a.state == "sent" && a.taken.len() == 1) { must!(self.there.number(a.taken.last().unwrap()) < m.id, "{name} went before its answer"); } must!(m.topic.is_some_and(|t| self.whose.get(&t) == Some(&o.bot.as_str())) || self.gone.is_some_and(|b| b == o.bot) || o.bot.is_empty() || m.topic.is_none(), "{name} went into {:?}", m.topic); }
            if o.state == "sent" { *self.met.entry("a file of an answer").or_default() += 1; if self.calm { must!(!self.w.on_host().contains(&o.body["file"].as_str().unwrap_or("-").to_string()), "{name} has gone, and is kept"); } }
            if o.state == "failed" && a.is_none_or(|a| a.state == "sent") && steady(&o.bot) { must!(lines.iter().any(|l| l.contains(name)), "{name} did not go, and no line says so"); *self.met.entry("a file that did not go").or_default() += 1; }
        }
        // (… once in each place the answer stands in)
        for l in self.made.values() { for m in l { let mut at: Vec<_> = all.iter().filter(|x| x.ours && !x.gone && x.name == m.name && !twice(x)).map(|x| (x.topic, thread(x))).collect(); let n = at.len(); at.sort(); at.dedup(); must!(at.len() == n, "{} stands there {n} times", m.name); } }
        for a in outs.iter().filter(|a| a.kind == "answer" && a.state == "sent" && steady(&a.bot)) {
            let Some(k) = turn_of(a.body["md"].as_str().unwrap_or("")).and_then(|t| t[1..t.len() - 1].parse::<u32>().ok()) else { continue };
            // (of one that was sent once more from the app the files of the first time are another's)
            if words.iter().any(|w| w.id == a.word && self.of(w).iter().any(|i| self.said[*i].again > 0)) { continue }
            let rows: Vec<&Out> = outs.iter().filter(|o| o.key.starts_with(&format!("f:{}:", a.key))).collect();
            let none = rows.iter().any(|o| o.body["text"].as_str().is_some_and(|t| t.starts_with("The files of the answer")));
            let l: Vec<&Made> = self.made.get(&k).into_iter().flatten().filter(|m| m.named).collect();
            for m in &l { must!(none || rows.iter().any(|o| o.body["name"] == m.name.as_str() || o.body["text"].as_str().is_some_and(|t| t.contains(&m.name))), "{}, which t{k}! names, is nowhere: {:?}", m.name, rows.iter().map(|o| (&o.key, &o.body)).collect::<Vec<_>>()); }
            must!(rows.iter().filter(|o| o.kind == "file").count() == l.len().min(4) || none || rows.iter().any(|o| o.key.ends_with(":no")), "of {} files of t{k}! {:?} go", l.len(), rows.iter().map(|o| &o.key).collect::<Vec<_>>());
        }
        // what a bot has said of his own accord stands in his topic, once: all of a turn nobody has asked for, what comes behind the answer of one that was asked for in the app — and that answer does not
        for (k, sp) in &self.spoke {
            let t = format!("t{k}!");
            // (one turn may be of several: what was written into it is heard there)
            let of: Vec<(&Matter, usize)> = matters.iter().filter_map(|m| m.said.iter().position(|x| turn_of(x) == Some(&t)).map(|at| (m, at))).collect();
            if of.is_empty() || of.iter().any(|(m, _)| m.blurred) { continue }
            let asked = |m: &Matter| m.n.is_some_and(|n| if n > 0 { words.iter().any(|w| w.inbox == Some(n)) } else { words.iter().any(|w| w.ask.as_ref().is_some_and(|a| answers[&n]["n"].as_i64().zip(answers[&n]["ask"].as_i64()).is_some_and(|(i, q)| format!("{i}:{q}") == *a))) });
            if of.iter().any(|(m, _)| asked(m)) { continue }
            let there: Vec<&Msg> = all.iter().filter(|m| m.ours && !matches!(m.kind, "file" | "photo") && turn_of(&m.text) == Some(&t) && his_topic(m) && !twice(m)).collect();
            if of.iter().all(|(m, at)| m.n.is_some() && *at == 0) { must!(there.is_empty(), "{t}, the answer to a word out of the app, stands in a topic"); continue }
            for m in &there { must!(self.whose.get(&m.topic.unwrap()) == Some(&sp.bot), "{t}, said by {}, stands in {:?}", sp.bot, m.topic); }
            // (his last word of it, and he has written first all along, in the chat he has now)
            let last = of.iter().any(|(m, at)| (m.n.is_none() || *at > 0) && m.said[at + 1..].iter().all(|x| quiet(x)));
            let all_along = (*k > self.well || steady(sp.bot) && !self.ever_off.contains(sp.bot) && !self.ever_mute.contains(sp.bot)) && self.main(sp.bot).as_ref() == Some(&sp.chat);
            if last && sp.first && all_along {
                // (one that went with its topic before anybody had said that it was there goes once more)
                must!(!there.is_empty() && there.iter().filter(|m| !m.gone).count() <= 1 || outs.iter().any(|o| o.key.starts_with("s:") && o.state == "failed" && turn_of(o.body["md"].as_str().unwrap_or("")) == Some(&t)), "{t}, which {} has said of his own accord, stands there {} times", sp.bot, there.len());
                *self.met.entry("said first").or_default() += 1;
            }
        }
        for (n, b, first) in &self.calls { let l = outs.iter().filter(|o| o.body["text"].as_str().is_some_and(|t| t.contains(&format!("call{n}."))) || o.key == format!("c:e1:{n}:{}", self.w.ch)).count(); must!(l == *first as usize, "call {n} of {b} has {l} lines"); let m = all.iter().filter(|m| m.ours && !m.gone && m.text.contains(&format!("call{n}.")) && !twice(m)).count(); must!(m <= *first as usize, "call {n} of {b} stands there {m} times"); }
        for (n, b, chat) in &self.handed {
            let l: Vec<&Msg> = all.iter().filter(|m| m.ours && (m.text.contains(&format!("digest{n}.")) || m.name.starts_with(&format!("r{n}-"))) && !twice(m)).collect();
            // (one that went with its topic before anybody had said that it was there goes once more)
            must!(l.iter().filter(|m| !m.gone).count() <= 3, "what {b} has handed in, {n}, stands there {} times", l.len());
            let status = self.w.core.read(&format!("~/.cloudos/outbox/{chat}/r-{n}-1.status")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let rows: Vec<&Out> = outs.iter().filter(|o| o.key.contains(&format!(":r-{n}-1"))).collect();
            must!(l.len() >= 3 || rows.iter().any(|o| o.state != "sent") || status.starts_with("refused") || !steady(b) || self.ever_off.contains(b) || self.main(b).as_ref() != Some(chat), "of what {b} has handed in, {n}, {} parts stand there: “{status}”", l.len());
            if l.len() >= 3 { *self.met.entry("handed in").or_default() += 1; }
        }
        // what goes to one topic goes in the order it was written down (one that failed at first may go once more, behind the others)
        let mut last: HashMap<Option<i64>, (i64, i64)> = HashMap::new();
        // (one that was to go to a topic which is there no more goes outside of them, once that is known: behind what went there meanwhile)
        let moved = |o: &Out, m: &Msg| m.topic.is_none() && !o.bot.is_empty();
        // (the end of a word that was stopped stands where its line of state stood)
        // (and what he is asked, when it does not go for long, comes when it can. In Slack the files of an answer go up beside everything else, and the line about the others stands behind them)
        for o in outs.iter().filter(|o| o.kind != "note" && o.kind != "file" && !(self.w.ch == CH_SL && o.key.starts_with("f:")) && o.state == "sent" && o.body["stopped"] != true && !o.key.starts_with("who:") && !o.key.starts_with("q:") && !words.iter().any(|w| w.id == o.word && self.of(w).iter().any(|i| self.said[*i].again > 0))) {
            // (the answer of a bot whose topic is gone for good stands where nobody's does: it has tried his own first)
            for n in &o.taken { let m = msg(there.number(n)); if moved(o, m) { continue } if let Some((was, row)) = last.insert(m.topic, (m.id, o.id)) { must!(was < m.id || self.met.contains_key("the answer once more"), "row {} went before row {row}", o.id); } }
        }
        // a stop has stopped what was under way when it was asked for: the word whose button it was, or what ran at `/stop`, and nothing he has said behind it
        let both = self.w.core.both.lock().unwrap().clone();
        for (k, m) in matters.iter().enumerate().filter(|(_, m)| m.stopped) {
            let by = |w: &Word| { let at = self.of(w).iter().map(|i| self.said[*i].id).max().unwrap_or(0); self.halted.contains(&w.id) || self.said.iter().any(|s| s.command == "/stop" && s.id > at && s.bot == Some(match w.bot.as_str() { P => P, S => S, _ => L })) };
            let of = |w: &&Word| m.n.is_some() && w.inbox == m.n || m.n.is_some_and(|n| n < 0) && w.ask.as_ref().is_some_and(|a| answers[&m.n.unwrap()]["n"].as_i64().zip(answers[&m.n.unwrap()]["ask"].as_i64()).is_some_and(|(i, q)| format!("{i}:{q}") == *a));
            // (one turn may be of two: he has stopped it for either)
            if both.iter().any(|(a, b)| *a == k && matters[*b].stopped || *b == k && matters[*a].stopped) { continue }
            must!(match words.iter().find(of) { Some(w) => m.blurred || by(w), None => self.said.iter().any(|s| s.command == "/stop") || m.blurred }, "{m:?} was stopped by nobody");
        }
        // nothing went to anybody else, and nothing of a stranger, nor the token, is written down
        let astray = there.misdirected();
        must!(astray.is_none(), "{}", astray.unwrap());
        let kept = self.w.everything_written();
        must!(!kept.contains("FOREIGN") && !there.secrets().iter().any(|t| kept.contains(t)) && !given.keys().any(|k| k.contains("FOREIGN")), "a stranger, or the token, is written down");
        let got = there.fetched();
        must!(!kept.contains("/file_") && !self.theirs.iter().any(|f| got.contains(f)), "the address of a file is written down, or a stranger's is fetched");
        must!(self.w.app.channels.reports.files.chats.1.available_permits() == 2, "a hand was not given back");
        // the questions: each stands there once, with its buttons as long as it is open
        let open: HashSet<String> = self.w.desk.items.lock().unwrap().iter().filter(|(_, i)| !i["ask"].is_null()).map(|(k, _)| format!("q{}?", k.1)).collect();
        for n in 1..=self.asked {
            let q = format!("q{n}?");
            let l: Vec<&Msg> = all.iter().filter(|m| m.ours && !m.gone && m.text.trim_start_matches("@me ").starts_with(&q)).collect();
            must!(l.len() <= 1 + self.met.get("the dialogue is off").copied().unwrap_or(0) as usize, "{q} stands there {} times", l.len());
            for m in l { let over = m.text.contains("You answered") || m.text.contains("Question was revoked"); must!(!over || m.buttons.is_empty(), "{q} is over, and has its buttons"); must!(over || open.contains(&q) || self.met.contains_key("the dialogue is off") || self.gone.is_some() || m.kept, "{q} is over, and nobody says so"); }
        }
        // one topic for a bot
        let stand = there.stand();
        for b in [P, S, L] { let l: Vec<&i64> = stand.iter().filter(|t| self.whose.get(t) == Some(&b)).collect(); must!(l.len() <= 1, "{b} has the topics {l:?}"); }
        // the app marks what came from there, and nothing waits
        for b in [P, S, L] { if Some(b) == self.gone { continue } let Some(chat) = self.main(b) else { continue }; let Json(v) = crate::msgapi::marks(Of(self.w.app.clone()), Path((WS.into(), chat))).await.ok().unwrap(); must!(v["marks"].as_array().unwrap().iter().all(|m| m["state"] == "done"), "a mark waits: {v}"); }
        self.w.card().await;
    }
}
