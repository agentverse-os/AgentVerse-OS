//! The app-server of these tests is the test itself: what the adapter writes to it is read here, what it says is given to
//! `codex_on_message`, in the order and the words it had in the live probes (0.170.0).
use super::super::{can, from_device, may, part, start, TuiOpen};
use super::*;
use crate::session::{CreateOpts, Manager};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;

struct Bench { s: Arc<Session>, dir: PathBuf, engine: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>, _cat: tokio::process::Child, live: Option<super::super::live::tests::Bench> }
/// (the stand-in engine goes with it: of thousands of talks each would hold a process for its minute)
impl Drop for Bench { fn drop(&mut self) { self.s.kill_now(); let _ = std::fs::remove_dir_all(&self.dir); } }

fn nowhere() -> &'static Path { Path::new("/nowhere") }
fn no_terminal() -> TuiOpen { Arc::new(|| false) }
fn login(home: &Path, v: Value) { std::fs::create_dir_all(home).unwrap(); std::fs::write(home.join("auth.json"), v.to_string()).unwrap(); }

/// A chat of Codex on a ChatGPT subscription, its thread open.
async fn chat() -> Bench {
    let dir = std::env::temp_dir().join(format!("vx-{}", uuid::Uuid::new_v4()));
    login(&dir.join("acc"), json!({ "auth_mode": "chatgpt", "tokens": { "access_token": "invented" } }));
    let m = Manager::open(dir.join("sessions")).unwrap();
    m.set_stand_in(Some(("sleep 60", 0)));
    let s = m.create(CreateOpts { agent: Some("codex".into()), cwd: Some(dir.to_string_lossy().into_owned()), account: Some("codex-invented".into()), env: [("CODEX_HOME".to_string(), dir.join("acc").to_string_lossy().into_owned())].into(), unset: vec!["OPENAI_BASE_URL".into(), "OPENAI_API_KEY".into()], ..Default::default() }).await.unwrap();
    let mut cat = s.capture_input().await;
    s.set_codex_ids(Some("th-1"), None);
    let engine = BufReader::new(cat.stdout.take().unwrap()).lines();
    Bench { s, dir, engine, _cat: cat, live: None }
}
/// … or one that is talked with through the gate (live.rs): the words are told by one protocol, and what is made of them is one (speech.rs). The tests below that
/// are of the words alone run over both.
async fn chat_by(way: Way) -> Bench {
    let mut b = chat().await;
    if way == Way::Live { b.s.kill_now(); let l = super::super::live::tests::chat().await; b.s = l.s.clone(); b.live = Some(l); }
    b
}
const BOTH: [Way; 2] = [Way::Codex, Way::Live];

type Page = mpsc::UnboundedReceiver<Value>;
impl Bench {
    /// The next request of the adapter.
    async fn told(&mut self) -> Value {
        let l = tokio::time::timeout(Duration::from_secs(3), self.engine.next_line()).await.expect("the app-server is asked something").unwrap().unwrap();
        serde_json::from_str(&l).unwrap()
    }
    /// The next request, which is to be `method`; answered.
    async fn takes(&mut self, method: &str) -> Value {
        let q = self.told().await;
        assert_eq!(q["method"], method, "{q}");
        self.s.codex_on_message(json!({ "id": q["id"], "result": {} })).await;
        q["params"].clone()
    }
    async fn refuses(&mut self, method: &str, why: &str) {
        let q = self.told().await;
        assert_eq!(q["method"], method, "{q}");
        self.s.codex_on_message(json!({ "id": q["id"], "error": { "code": -32600, "message": why } })).await;
    }
    async fn silent(&mut self) { assert!(tokio::time::timeout(Duration::from_millis(80), self.engine.next_line()).await.is_err(), "nothing is asked of the app-server"); }
    async fn says(&self, method: &str, mut p: Value) { p["threadId"] = json!("th-1"); self.s.codex_on_message(json!({ "method": method, "params": p })).await; }
    async fn voice(&self, what: &str, p: Value) { if self.live.is_some() { return super::super::live::tests::tells(&self.s, what, &p).await } self.says(&format!("thread/realtime/{what}"), p).await; }
    fn feed(&self, kinds: &[&str]) -> Vec<Value> { self.s.events_since(0, 10_000).into_iter().filter(|e| kinds.contains(&e["kind"].as_str().unwrap_or(""))).collect() }
    /// A message typed by the owner, whose turn is `turn`: asked, answered, begun.
    async fn types(&mut self, text: &str, turn: &str) {
        let (s, t) = (self.s.clone(), text.to_string());
        let sent = tokio::spawn(async move { s.prompt(json!(t)).await });
        let q = self.told().await;
        assert_eq!(q["method"], "turn/start", "{q}");
        self.s.codex_on_message(json!({ "id": q["id"], "result": { "turn": { "id": turn } } })).await;
        sent.await.unwrap().unwrap();
        self.says("turn/started", json!({ "turn": { "id": turn } })).await;
    }
    /// The next thing the voice is told to say.
    async fn spoken(&mut self) -> String { self.takes("thread/realtime/appendSpeech").await["text"].as_str().unwrap().to_string() }
    fn on<T>(&self, f: impl FnOnce(&mut On) -> T) -> T { super::super::speech::on_of(&self.s, None, f).expect("the chat is talked with") }
    async fn page(&self, tx: &mpsc::UnboundedSender<Value>, v: Value) { from_device(&self.s, "phone", tx, v, &no_terminal()).await; }
    async fn begins(&self, tx: &mpsc::UnboundedSender<Value>) -> Result<(), No> { start(&self.s, "phone", tx.clone(), false, false, nowhere(), &no_terminal()).await }
    /// A talk that goes on: the connection is made, the owner is listened to.
    async fn talks(&mut self) -> (mpsc::UnboundedSender<Value>, Page) {
        if self.live.is_some() { return super::super::live::tests::talks_by_itself(&self.s) }
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (s, t) = (self.s.clone(), tx.clone());
        let begun = tokio::spawn(async move { start(&s, "phone", t, false, false, nowhere(), &no_terminal()).await });
        self.takes("thread/settings/update").await;
        begun.await.unwrap().unwrap();
        self.connects(&tx, &mut rx, 1).await;
        (tx, rx)
    }
    /// Connection `dial` is made, from the page's offer to its sound; the parameters of the session.
    async fn connects(&mut self, tx: &mpsc::UnboundedSender<Value>, rx: &mut Page, dial: u64) -> Value {
        let open = until(rx, |v| v["ev"] == "sound").await;
        assert_eq!((&open["dial"], &open["line"]["op"]), (&json!(dial), &json!("open")));
        self.page(tx, json!({ "do": "line", "dial": dial, "line": { "event": "offer", "sdp": format!("offer {dial}") } })).await;
        let p = self.takes("thread/realtime/start").await;
        if dial > 1 { self.voice("closed", json!({ "reason": "requested" })).await; }
        self.voice("started", json!({ "realtimeSessionId": "th-1", "version": "v3" })).await;
        self.voice("sdp", json!({ "sdp": format!("answer {dial}") })).await;
        let answer = until(rx, |v| v["ev"] == "sound").await;
        assert_eq!((&answer["dial"], &answer["line"]), (&json!(dial), &json!({ "op": "answer", "sdp": format!("answer {dial}") })));
        self.page(tx, json!({ "do": "line", "dial": dial, "line": { "event": "connected" } })).await;
        let up = until(rx, |v| v["ev"] == "state" && v["status"] == "listening").await;
        assert!(up["since"].as_u64().is_some_and(|t| t > 0));
        p
    }
}
/// The next frame of the page that is such.
async fn until(rx: &mut Page, what: impl Fn(&Value) -> bool) -> Value {
    loop { let v = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await.expect("the page is told").unwrap(); if what(&v) { return v } }
}
fn drained(rx: &mut Page) -> Vec<Value> { let mut out = Vec::new(); while let Ok(v) = rx.try_recv() { out.push(v); } out }
fn ask(t: &str) -> Value { json!({ "item": { "type": "handoff_request", "input_transcript": t, "active_transcript": [{ "role": "user", "text": t }] } }) }
fn texts(b: &Bench, kind: &str) -> Vec<String> { b.feed(&[kind]).iter().map(|e| e["text"].as_str().or_else(|| e["content"][0]["text"].as_str()).unwrap_or("").to_string()).collect() }
/// The states the page was shown, as they came.
fn states(rx: &mut Page) -> Vec<String> { drained(rx).iter().filter(|v| v["ev"] == "state").map(|v| v["status"].as_str().unwrap_or(v["phase"].as_str().unwrap()).to_string()).collect() }

/// From the button to the end: what the app-server is asked, what the page is told, what the journal keeps.
#[tokio::test]
async fn a_codex_chat_is_talked_with() {
    let mut b = chat().await;
    assert_eq!((can(&b.s), b.s.caps()["voice_call"].as_str()), ("yes", Some("yes")));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (s, t) = (b.s.clone(), tx.clone());
    let begun = tokio::spawn(async move { start(&s, "phone", t, false, false, nowhere(), &no_terminal()).await });
    // the turns the voice will begin go by the settings of the chat, not by those of its last turn
    let set = b.takes("thread/settings/update").await;
    assert_eq!(set, json!({ "threadId": "th-1", "approvalPolicy": "on-request", "sandboxPolicy": { "type": "workspaceWrite" } }), "what the chat never said is left to Codex's own configuration");
    begun.await.unwrap().unwrap();
    let p = b.connects(&tx, &mut rx, 1).await;
    assert_eq!(p, json!({ "threadId": "th-1", "outputModality": "audio", "version": "v3", "clientManagedHandoffs": true, "transport": { "type": "webrtc", "sdp": "offer 1" } }));
    assert_eq!(b.feed(&["voice_call"]).len(), 1);
    assert_eq!(b.s.info().voice_call.unwrap()["device"], "phone");

    // the owner speaks; the voice answers over the last of it
    for d in [" Hello", ". Can you", " hear me", " we"] { b.voice("transcript/delta", json!({ "role": "user", "delta": d })).await; }
    b.voice("transcript/delta", json!({ "role": "assistant", "delta": " Hello" })).await;
    b.voice("transcript/delta", json!({ "role": "user", "delta": "ll" })).await;
    b.voice("transcript/delta", json!({ "role": "user", "delta": " ?" })).await;
    b.voice("transcript/delta", json!({ "role": "assistant", "delta": "! Yes, I can." })).await;
    b.voice("transcript/done", json!({ "role": "user", "text": " Hello. Can you hear me we ll ?" })).await;
    assert_eq!(states(&mut rx), ["hearing", "speaking"], "its last words do not take the state from the voice");
    // … and falls silent: nobody says so
    until(&mut rx, |v| v["status"] == "listening").await;
    b.voice("transcript/done", json!({ "role": "assistant", "text": " Hello! Yes, I can." })).await;
    let said = b.feed(&["voice_talk"]);
    assert_eq!(said.iter().map(|e| (e["who"].as_str().unwrap(), e["text"].as_str().unwrap())).collect::<Vec<_>>(), [("owner", "Hello. Can you hear me well?"), ("voice", "Hello! Yes, I can.")]);
    assert!(said.iter().all(|e| e["said_at"].as_u64().is_some_and(|t| t <= e["ts"].as_u64().unwrap())));

    b.voice("transcript/done", json!({ "role": "assistant", "text": "." })).await;
    assert_eq!(b.feed(&["voice_talk"]).len(), 2, "a point is no line");

    b.page(&tx, json!({ "do": "mute", "muted": true })).await;
    assert_eq!(until(&mut rx, |v| v["ev"] == "state").await["muted"], true);
    b.silent().await;
    b.page(&tx, json!({ "do": "hang_up" })).await;
    assert_eq!(b.told().await["method"], "thread/realtime/stop");
    // (a word too many about it is about nothing)
    for _ in 0..2 { b.voice("closed", json!({ "reason": "requested" })).await; }
    let end = until(&mut rx, |v| v["phase"] == "idle").await;
    assert_eq!(end["end"], json!({ "cause": "hung_up", "normal": true }));
    let calls = b.feed(&["voice_call"]);
    assert_eq!((calls.len(), &calls[1]["phase"], &calls[1]["asked"], &calls[1]["normal"]), (2, &json!("ended"), &json!(0), &json!(true)));
    assert!(b.s.info().voice_call.is_none() && b.s.alive(), "the process is the same, nothing is started anew");
    assert_eq!(b.feed(&["spawn", "exit"]).len(), 1);
}

/// The words of both sides go to the page as they come, each time as far as they are known, for its feed to show them being said.
#[tokio::test]
async fn the_words_are_shown_as_they_are_said() {
    let mut b = chat().await;
    let (tx, mut rx) = b.talks().await;
    drained(&mut rx);
    for d in [" How many", " files", " ?"] { b.voice("transcript/delta", json!({ "role": "user", "delta": d })).await; }
    b.voice("transcript/delta", json!({ "role": "assistant", "delta": " Two" })).await;
    b.voice("transcript/delta", json!({ "role": "assistant", "delta": " " })).await;
    let got: Vec<Value> = drained(&mut rx).into_iter().filter(|v| v["ev"] == "words").collect();
    assert_eq!(got.iter().map(|v| (v["who"].as_str().unwrap(), v["text"].as_str().unwrap())).collect::<Vec<_>>(), [("owner", "How many"), ("owner", "How many files"), ("owner", "How many files?"), ("voice", "Two")]);
    // the line of the journal has begun when its words did: that is how the page knows it is theirs
    b.voice("transcript/done", json!({ "role": "user", "text": " How many files ?" })).await;
    let line = b.feed(&["voice_talk"]).pop().unwrap();
    assert!(got[..3].iter().all(|v| v["from"] == line["said_at"]) && line["text"] == "How many files?");
    // what a message to the agent has is not shown beside it, though the voice says it after; the same words long after that are
    let shown = |rx: &mut Page| drained(rx).iter().filter(|v| v["ev"] == "words" && v["who"] == "owner").map(|v| v["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    b.voice("itemAdded", ask("Show the report.")).await;
    b.voice("transcript/delta", json!({ "role": "user", "delta": " Show" })).await;
    assert_eq!(shown(&mut rx), [""; 0]);
    b.voice("transcript/delta", json!({ "role": "user", "delta": " the folder" })).await;
    b.voice("transcript/done", json!({ "role": "user", "text": " Show the folder" })).await;
    assert_eq!(shown(&mut rx), ["Show the folder"], "the words are others, after all");
    b.voice("itemAdded", ask("Yes.")).await;
    b.on(|on| on.own.became.as_mut().unwrap().by -= 60_000);
    b.voice("transcript/delta", json!({ "role": "user", "delta": " Yes." })).await;
    assert_eq!(shown(&mut rx), ["Yes."]);
    // a page that is away is kept what the call needs, not the words: its line tells them all
    part(&b.s, "phone", &tx);
    for _ in 0..100 { b.voice("transcript/delta", json!({ "role": "assistant", "delta": " and" })).await; }
    assert!(b.on(|on| on.kept.iter().all(|v| v["ev"] != "words")));
}

/// The message to the agent names the lines it was said in, and a line whose end is told after it names the message: the feed has the words once, and
/// guesses nothing. An older line with the same word in it is no part of the request.
#[tokio::test]
async fn a_request_names_the_lines_it_was_said_in() {
    let mut b = chat().await;
    let (_tx, mut rx) = b.talks().await;
    let lines = |b: &Bench| b.feed(&["voice_talk"]).into_iter().filter(|e| e["who"] == "owner").collect::<Vec<_>>();
    let done = |t: &str| json!({ "role": "user", "text": t });
    for t in ["Hello.", "What can you do?", "Say hello to the agent"] { b.voice("transcript/delta", json!({ "role": "user", "delta": t })).await; b.voice("transcript/done", done(t)).await; }
    b.voice("itemAdded", ask("Say hello to the agent")).await;
    let (l, m) = (lines(&b), b.feed(&["user"]));
    assert_eq!((m[0]["spoken"].clone(), l.iter().all(|e| e.get("request").is_none())), (json!([l[2]["uuid"]]), true));

    // told before the end of the phrase: its words are not shown beside the message, and its line, torn or not, says whose it is
    b.voice("transcript/delta", json!({ "role": "user", "delta": "Can you hear me well?" })).await;
    drained(&mut rx);
    b.voice("itemAdded", ask("Can you hear me well?")).await;
    b.voice("transcript/delta", json!({ "role": "user", "delta": " " })).await;
    b.voice("transcript/done", done("Can you hear me we ll ?")).await;
    let words: Vec<Value> = drained(&mut rx).into_iter().filter(|v| v["ev"] == "words").collect();
    let (l, m) = (lines(&b), b.feed(&["user"]));
    assert_eq!((words.len(), words[0]["text"].as_str(), m[1]["spoken"].clone(), l[3]["request"].clone()), (1, Some(""), json!([]), m[1]["ask"].clone()));
    assert!(m[1]["ask"].as_str().is_some_and(|a| Some(a) != m[0]["ask"].as_str()) && m[1]["uuid"].is_null());

    // a phrase in many pieces: those the message holds, and only those
    let pieces = ["Take a look", "in the", "folder", "with", "reports", "how many", "files"];
    for t in pieces { b.voice("transcript/delta", json!({ "role": "user", "delta": t })).await; b.voice("transcript/done", done(t)).await; }
    b.voice("itemAdded", json!({ "item": { "type": "handoff_request", "input_transcript": "files", "active_transcript": pieces.map(|t| json!({ "role": "user", "text": t })) } })).await;
    let (l, m) = (lines(&b), b.feed(&["user"]));
    let held = m[2]["spoken"].as_array().unwrap().clone();
    assert_eq!((m[2]["content"][0]["text"].as_str().unwrap().split(' ').count(), held.len()), (6, 5));
    assert_eq!(held, l[6..].iter().map(|e| e["uuid"].clone()).collect::<Vec<_>>());
}

/// Requests told at any moment — before the end of their phrase, after it, when the next one has begun, when it is over —, phrases in pieces, torn words, short
/// words that stand within others: a phrase is in the feed once, as its line or as the message it became, and no line goes with a message it is not in.
#[tokio::test]
async fn whenever_a_request_is_told_no_phrase_is_lost() {
    const WORDS: [&str; 14] = ["yes", "yesterday", "a", "work it out", "files", "thanks", "please", "hello", "agent", "tests", "on", "show", "only", "big"];
    for (way, seed) in BOTH.into_iter().flat_map(|w| (1..=12u64).map(move |s| (w, s))) {
        let mut r = seed * 7919;
        let mut rnd = move |n: u64| { r = r * 48_271 % 2_147_483_647; r % n };
        let mut b = chat_by(way).await;
        let (_tx, _rx) = b.talks().await;
        // (the words, and when the request is told: 0 — before the end, 1 — after it, 2 — the next one has begun, 3 — it is over, 4 — it is none, 5 — before the
        // end, and the phrase goes on with words that are not in it)
        let mut phrases: Vec<(String, u64)> = Vec::new();
        for i in 0..40 { let n = 1 + rnd(4); let w: Vec<&str> = (0..n).map(|_| WORDS[rnd(14) as usize]).collect(); let (first, more) = w[0].split_at(w[0].chars().next().unwrap().len_utf8()); phrases.push((format!("{}{more} {}{i}.", first.to_uppercase(), w[1..].iter().map(|w| format!("{w} ")).collect::<String>()), if rnd(2) == 0 { 4 } else { [0, 1, 2, 3, 5][rnd(5) as usize] })); }
        let mut asked: Vec<Option<usize>> = vec![None; phrases.len()];
        // (the requests are told one after another: the one of the phrase before is never told after this one's)
        async fn told(b: &Bench, asked: &mut [Option<usize>], phrases: &[(String, u64)], i: usize) {
            let n = b.feed(&["user"]).len();
            b.voice("itemAdded", ask(&phrases[i].0)).await;
            if b.feed(&["user"]).len() > n { asked[i] = Some(n); }
        }
        let mut of: Vec<usize> = Vec::new();
        let mut owed: Option<usize> = None;
        for i in 0..phrases.len() {
            let (text, when) = phrases[i].clone();
            let cut = text.char_indices().filter(|(_, c)| *c == ' ').nth(rnd(3) as usize).map(|(at, _)| at).filter(|_| rnd(3) == 0 && when != 5);
            let pieces: Vec<&str> = match cut { Some(at) => vec![&text[..at], &text[at..]], None => vec![&text] };
            for (k, piece) in pieces.iter().enumerate() {
                let half = piece.char_indices().nth(piece.chars().count() / 2).map(|(at, _)| at).unwrap_or(0);
                b.voice("transcript/delta", json!({ "role": "user", "delta": &piece[..half] })).await;
                if let Some(p) = owed.take_if(|p| phrases[*p].1 == 2) { told(&b, &mut asked, &phrases, p).await; }
                b.voice("transcript/delta", json!({ "role": "user", "delta": &piece[half..] })).await;
                if (when == 0 || when == 5) && k + 1 == pieces.len() { if let Some(p) = owed.take() { told(&b, &mut asked, &phrases, p).await; } told(&b, &mut asked, &phrases, i).await; }
                let on = if when == 5 { b.voice("transcript/delta", json!({ "role": "user", "delta": " and something else" })).await; format!("{piece} and something else") } else { piece.to_string() };
                let piece = &on.as_str();
                // (the end of a phrase tells it torn at times)
                let whole = if rnd(3) == 0 { let at = piece.char_indices().nth(1).map(|(at, _)| at).unwrap_or(0); format!("{} {}", &piece[..at], &piece[at..]) } else { piece.to_string() };
                b.voice("transcript/done", json!({ "role": "user", "text": whole })).await;
                of.push(i);
            }
            if let Some(p) = owed.take() { told(&b, &mut asked, &phrases, p).await; }
            if when == 1 { told(&b, &mut asked, &phrases, i).await; }
            if when == 2 || when == 3 { owed = Some(i); }
        }
        let (lines, asks) = (b.feed(&["voice_talk"]), b.feed(&["user"]));
        assert_eq!(lines.len(), of.len(), "{way:?}, seed {seed}: every piece has its line");
        for (l, i) in lines.iter().zip(of) {
            let by: Vec<usize> = asks.iter().enumerate().filter(|(_, m)| l["request"] == m["ask"] || m["spoken"].as_array().unwrap().contains(&l["uuid"])).map(|(n, _)| n).collect();
            // (a line that has more in it than the request stays a line: its other words would be lost)
            assert_eq!(by, asked[i].filter(|_| phrases[i].1 != 5).into_iter().collect::<Vec<_>>(), "{way:?}, seed {seed}, phrase {i} “{}” (told {}): {l}", phrases[i].0, phrases[i].1);
        }
    }
}

/// What the engine keeps of the talk for the next request and hands over with it (codex-rs, `realtime_websocket/methods.rs`,
/// `update_active_transcript`: 0.170 and 0.180 are one, the protocol is v3): a phrase from its first piece on; the rest of one a request was told in
/// the middle of — or, when it had been said, all of it once more with its end; the words handed over themselves, when no phrase is just that.
#[derive(Default)]
struct Heard { list: Vec<(usize, String)>, goes: [bool; 2] }
const ROLES: [&str; 2] = ["user", "assistant"];
impl Heard {
    async fn piece(&mut self, b: &Bench, who: usize, t: &str) {
        match self.list.iter_mut().rev().find(|e| e.0 == who).filter(|_| self.goes[who]) { Some(e) => e.1.push_str(t), None => self.list.push((who, t.to_string())) }
        self.goes[who] = true;
        b.voice("transcript/delta", json!({ "role": ROLES[who], "delta": t })).await;
    }
    async fn end(&mut self, b: &Bench, who: usize, t: &str) {
        match self.list.iter_mut().rev().find(|e| e.0 == who).filter(|_| self.goes[who]) { Some(e) => if t.starts_with(&e.1) { e.1 = t.to_string() }, None => self.list.push((who, t.to_string())) }
        self.goes[who] = false;
        b.voice("transcript/done", json!({ "role": ROLES[who], "text": t })).await;
    }
    async fn says(&mut self, b: &Bench, who: usize, t: &str) { self.piece(b, who, t).await; self.end(b, who, t).await; }
    async fn asks(&mut self, b: &Bench, input: &str) {
        if !self.list.iter().any(|(who, t)| *who == OWNER && t.trim() == input.trim()) { self.list.push((OWNER, input.trim().to_string())); }
        self.goes = [false; 2];
        let list: Vec<Value> = self.list.drain(..).map(|(who, t)| json!({ "role": ROLES[who], "text": t })).collect();
        b.voice("itemAdded", json!({ "item": { "type": "handoff_request", "input_transcript": input, "active_transcript": list } })).await;
    }
}
/// The owner's lines, and the message each has become — its number, 0: none.
fn became(b: &Bench) -> Vec<(String, usize)> {
    let asks = b.feed(&["user"]);
    let of = |l: &Value| asks.iter().position(|m| (!l["request"].is_null() && l["request"] == m["ask"]) || m["spoken"].as_array().is_some_and(|s| s.contains(&l["uuid"])));
    b.feed(&["voice_talk"]).iter().filter(|l| l["who"] == "owner").map(|l| (l["text"].as_str().unwrap().to_string(), of(l).map_or(0, |n| n + 1))).collect()
}

/// A request takes the lines it was said in and no others, whatever was said before it and after: `o` — a phrase of the owner, `v` — of the voice,
/// `+` — a piece, `.` — the end of the phrase, `?` — a request, `…` — time goes by. After them — the messages, and which of them each line of the
/// owner has become.
#[tokio::test]
async fn a_request_takes_its_own_lines() {
    let cases: [(&str, &[(&str, &str)], &[&str], &[usize]); 28] = [
        ("as it ends", &[("+", "Yes"), ("?", "Yes"), (".", "Yes.")], &["Yes"], &[1]),
        ("after its end", &[("o", "Yes."), ("?", "Yes.")], &["Yes."], &[1]),
        ("the next one has begun", &[("o", "Count the files."), ("+", " And"), ("?", "Count the files."), (".", "And show the report.")], &["Count the files."], &[1, 0]),
        ("the end of this one is told after that", &[("+", "Count the files."), ("+", " And"), ("?", "Count the files."), (".", "Count the files."), ("+", " show the report."), (".", " And show the report.")], &["Count the files."], &[1, 0]),
        ("and both are asked", &[("+", "Count the files."), ("+", " And show the report."), ("?", "Count the files."), ("?", "And show the report."), (".", "Count the files."), (".", " And show the report.")], &["Count the files.", "And show the report."], &[2, 2]),
        ("the next one is over", &[("o", "Count the files."), ("v", "Counting."), ("o", "Thank you."), ("?", "Count the files.")], &["Count the files."], &[1, 0]),
        ("it goes on", &[("+", "Count the files"), ("?", "Count the files"), ("+", " and show the report."), (".", "Count the files and show the report.")], &["Count the files"], &[0]),
        ("it had gone on, and is over", &[("o", "Count the files and show the report."), ("?", "Count the files")], &["Count the files"], &[0]),
        ("and the rest is asked", &[("+", "Count the files"), ("?", "Count the files"), ("+", " and show the report."), ("?", "and show the report."), (".", "Count the files and show the report.")], &["Count the files", "Count the files and show the report."], &[2]),
        ("cut by a pause, a question in it", &[("o", "Make a report"), ("v", "Which one?"), ("o", "on the sales."), ("?", "on the sales.")], &["Make a report on the sales."], &[1, 1]),
        ("its halves asked one by one", &[("+", "Write one word"), ("?", "Write one word"), (".", "Write one word"), ("o", ": hello."), ("?", ": hello.")], &["Write one word", "Write one word: hello."], &[1, 2]),
        ("the first one over by then", &[("o", "Write one word"), ("?", "Write one word"), ("o", ": hello."), ("?", ": hello.")], &["Write one word", "Write one word: hello."], &[1, 2]),
        ("the same word long before", &[("o", "Yes."), ("v", "What shall I do?"), ("o", "Nothing for now."), ("v", "Shall I run the tests?"), ("+", "Yes."), ("?", "Yes."), (".", "Yes.")], &["Yes."], &[0, 0, 1]),
        ("an older phrase that ends so", &[("o", "All right. Begin."), ("v", "What shall I begin?"), ("o", "Begin."), ("?", "Begin.")], &["Begin."], &[0, 1]),
        ("both its halves are handed over", &[("o", "Write one word"), ("v", "Listening."), ("o", ": hello."), ("+", " And"), ("?", "Write one word: hello."), (".", " And now the tests.")], &["Write one word: hello."], &[1, 1, 0]),
        ("only its end is handed over", &[("o", "Create a file sea there and write: hello."), ("?", "sea there and write: hello.")], &["Create a file sea there and write: hello."], &[1]),
        ("only its end, and it had begun when the one before was asked", &[("o", "Count the files."), ("+", " Cre"), ("?", "Count the files."), ("+", "ate the file sea."), ("?", "sea."), (".", " Create the file sea.")], &["Count the files.", "Create the file sea."], &[1, 2]),
        ("torn in the telling", &[("+", "Can you hear me"), ("+", " we"), ("+", " ll?"), ("?", "Can you hear me well?"), (".", "Can you hear me we ll?")], &["Can you hear me well?"], &[1]),
        ("nothing but a point", &[("+", "What is the weather"), ("?", "."), ("+", " in town?"), (".", "What is the weather in town?")], &["What is the weather"], &[0]),
        ("a small letter long after", &[("o", "Count the files."), ("?", "Count the files."), ("…", ""), ("o", "run the tests."), ("?", "run the tests.")], &["Count the files.", "run the tests."], &[1, 2]),
        // (what follows the engine does not do: every word it hands over it has told before)
        ("the same word long before, this one not heard yet", &[("o", "Yes."), ("v", "What shall I do?"), ("o", "Nothing for now."), ("v", "Shall I run the tests?"), ("?", "Yes."), ("o", "Yes.")], &["Yes."], &[0, 0, 1]),
        ("words of the voice's own", &[("o", "Start."), ("v", "What shall I start?"), ("o", "I will write it now."), ("v", "Shall I run the tests?"), ("o", "Yes, start."), ("?", "Start.")], &["Yes, start."], &[0, 0, 1]),
        ("words added to it, said in answer to something else", &[("+", "Yes"), ("?", "Yes, start the tests."), (".", "Yes"), ("v", "Done. Shall I run the linter?"), ("o", "Start.")], &["Yes, start the tests."], &[1, 0]),
        ("or long after", &[("+", "Yes"), ("?", "Yes, start the tests."), (".", "Yes"), ("…", ""), ("o", "Start.")], &["Yes, start the tests."], &[1, 0]),
        ("the end of it lost, the same word said in answer to something else", &[("+", "Yes"), ("?", "Yes."), (".", "."), ("v", "Done. Shall I show the report?"), ("o", "Yes.")], &["Yes."], &[0]),
        ("the voice in between, its own phrase all the same", &[("v+", "Lis"), ("+", "Yes."), ("?", "Yes."), ("v.", "Listening."), ("…", ""), (".", "Yes.")], &["Yes."], &[1]),
        ("its second half not heard yet", &[("o", "Write one word"), ("?", "Write one word: hello."), ("o", ": hello.")], &["Write one word: hello."], &[1, 1]),
        ("a word within a word", &[("o", "Yes."), ("?", "Yesterday it worked."), ("o", "Yesterday it worked.")], &["Yesterday it worked."], &[0, 1]),
    ];
    for (way, (name, steps, messages, lines)) in BOTH.into_iter().flat_map(|w| cases.map(move |c| (w, c))) {
        let mut b = chat_by(way).await;
        let (_tx, _rx) = b.talks().await;
        let mut h = Heard::default();
        for (what, t) in steps {
            match *what {
                "+" => h.piece(&b, OWNER, t).await, "." => h.end(&b, OWNER, t).await, "o" => h.says(&b, OWNER, t).await, "v" => h.says(&b, VOICE, t).await, "v+" => h.piece(&b, VOICE, t).await, "v." => h.end(&b, VOICE, t).await, "?" => h.asks(&b, t).await,
                _ => b.on(|on| { if let Some(r) = &mut on.own.became { r.by -= 60_000; } for l in &mut on.own.mine { l.from -= 60_000; l.at -= 60_000; } }),
            }
        }
        let got = became(&b);
        assert_eq!((texts(&b, "user").iter().map(String::as_str).collect::<Vec<_>>(), got.iter().map(|l| l.1).collect::<Vec<_>>()), (messages.to_vec(), lines.to_vec()), "{way:?}, {name}: {got:?}");
    }
}

/// Talks as the engine tells of them (`Heard`), at random: phrases of one to three pieces — a pause cuts them, each is told word by word —, the end
/// of a piece told at once or when the next one has begun, the voice in between; a request in the middle of the last piece, as it ends, right after,
/// when the next phrase has begun, when that is over; for all of the piece or for the end of it; and at times one for every piece. No word is said
/// twice in a talk, so it is known what each line has become: the message its words are in, when there is one.
#[tokio::test]
async fn every_line_becomes_the_message_that_has_its_words() {
    let runs: u64 = std::env::var("TALKS").ok().and_then(|v| v.parse().ok()).unwrap_or(40);
    let (mut asked, mut none) = (0, 0);
    for (way, seed) in BOTH.into_iter().flat_map(|w| (1..=runs).map(move |s| (w, s))) {
        let mut r = seed * 6007;
        let mut rnd = move |n: u64| { r = r * 48_271 % 2_147_483_647; r % n };
        let mut b = chat_by(way).await;
        let (_tx, _rx) = b.talks().await;
        let (mut h, mut n, mut told) = (Heard::default(), 0, Vec::<String>::new());
        // (the end of a piece that is told when the next one has begun; the request that is told when the next phrase has — or is over)
        let (mut end, mut owed): (Option<String>, Option<(String, bool)>) = (None, None);
        for _ in 0..12 {
            let pieces = 1 + rnd(3) * rnd(2);
            let (mode, each) = (rnd(7), rnd(4) == 0);
            for k in 0..pieces {
                let words: Vec<String> = (0..1 + rnd(4)).map(|i| { n += 1; format!("{}ord{n}", if i == 0 && k == 0 { 'W' } else { 'w' }) }).collect();
                let last = k + 1 == pieces;
                let mut said = String::new();
                for (i, w) in words.iter().enumerate() {
                    let piece = format!("{}{w}{}", if i == 0 && k > 0 && rnd(2) == 0 { ": " } else { " " }, if last && i + 1 == words.len() { "." } else { "" });
                    // (a word comes in two at times)
                    let half = piece.char_indices().nth(4).map(|(at, _)| at).filter(|_| rnd(2) == 0).unwrap_or(piece.len());
                    h.piece(&b, OWNER, &piece[..half]).await;
                    if let Some(t) = end.take() { if rnd(2) == 0 { if let Some((q, _)) = owed.take_if(|q| !q.1) { h.asks(&b, &q).await; } } h.end(&b, OWNER, &t).await; }
                    if let Some((q, _)) = owed.take_if(|q| !q.1) { h.asks(&b, &q).await; }
                    if half < piece.len() { h.piece(&b, OWNER, &piece[half..]).await; }
                    said += &piece;
                    // told in the middle: it may be asked for once more as it ends
                    if last && mode == 1 && i + 1 < words.len() && rnd(2) == 0 { if let Some((q, _)) = owed.take() { h.asks(&b, &q).await; } h.asks(&b, said.trim()).await; }
                }
                // ("at times only the end of a phrase")
                let whole = said.trim().to_string();
                let input = if rnd(4) == 0 { words.last().map(|w| format!("{w}{}", if last { "." } else { "" })).unwrap() } else { whole.clone() };
                let asks = if last { mode } else if each { 2 + rnd(2) } else { 0 };
                // (the voice asks for one thing after another)
                if asks == 2 { if let Some((q, _)) = owed.take() { h.asks(&b, &q).await; } h.asks(&b, &input).await; }
                told.push(tidy(&said));
                if rnd(5) == 0 && asks != 3 && !(last && asks == 5) { end = Some(said); } else { h.end(&b, OWNER, &said).await; }
                if owed.is_some() { let (q, _) = owed.take().unwrap(); h.asks(&b, &q).await; }
                if asks == 3 { h.asks(&b, &input).await; }
                if last && (mode == 4 || mode == 5) { owed = Some((input, mode == 5)); }
                if rnd(3) == 0 && end.is_none() { n += 1; h.says(&b, VOICE, &format!(" Answer{n}.")).await; }
            }
        }
        if let Some(t) = end { h.end(&b, OWNER, &t).await; }
        let words = |t: &str| -> Vec<String> { t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect() };
        let (lines, messages) = (became(&b), texts(&b, "user"));
        // (a request is the phrase from its beginning — or from the beginning of a piece of it —, and has every word up to its end)
        let (all, begin): (Vec<String>, Vec<usize>) = told.iter().fold(Default::default(), |(mut all, mut begin), t| { begin.push(all.len()); all.extend(words(t)); (all, begin) });
        for m in &messages { let m = words(m); assert!(begin.iter().any(|at| all[*at..].starts_with(&m)), "{way:?}, seed {seed}: {m:?} is no phrase of {told:?}"); }
        assert_eq!(lines.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), told.iter().map(String::as_str).collect::<Vec<_>>(), "{way:?}, seed {seed}: every phrase has its line, as it was said");
        for (text, by) in &lines {
            let of: Vec<usize> = messages.iter().enumerate().filter(|(_, m)| { let m = words(m); words(text).iter().all(|w| m.contains(w)) }).map(|(i, _)| i + 1).collect();
            assert!(if of.is_empty() { *by == 0 } else { of.contains(by) }, "{way:?}, seed {seed}: “{text}” has become {by}, its words are in {of:?} of {messages:?}\n{lines:?}");
            if *by > 0 { asked += 1 } else { none += 1 }
        }
    }
    assert!(asked > runs as usize && none > runs as usize, "{asked} lines have become messages, {none} have not");
}

/// A phrase with no answer to it, and one cut short by the end.
#[tokio::test]
async fn a_silence_is_seen_and_the_last_words_are_kept() {
    let mut b = chat().await;
    let (tx, mut rx) = b.talks().await;
    b.voice("transcript/delta", json!({ "role": "user", "delta": " Thank you" })).await;
    b.voice("transcript/done", json!({ "role": "user", "text": " Thank you" })).await;
    assert_eq!(until(&mut rx, |v| v["status"] == "replying").await["phase"], "calling");
    until(&mut rx, |v| v["status"] == "listening").await;
    b.voice("transcript/delta", json!({ "role": "user", "delta": " And one more thing" })).await;
    b.page(&tx, json!({ "do": "hang_up" })).await;
    b.told().await;
    b.voice("closed", json!({ "reason": "requested" })).await;
    until(&mut rx, |v| v["phase"] == "idle").await;
    assert_eq!(b.feed(&["voice_talk"]).iter().map(|e| e["text"].as_str().unwrap().to_string()).collect::<Vec<_>>(), ["Thank you", "And one more thing"]);
    assert_eq!(b.feed(&["voice_talk", "voice_call"]).last().unwrap()["phase"], "ended", "they stand before the end");
}

/// What is asked aloud is the owner's message, and a turn like any other; asked in the middle of one, it goes into it.
#[tokio::test]
async fn what_is_asked_aloud_is_a_turn() {
    let mut b = chat().await;
    let (_tx, mut rx) = b.talks().await;
    let hands = |input: &str, lines: Value| json!({ "item": { "type": "handoff_request", "handoff_id": "h", "item_id": "h", "input_transcript": input, "active_transcript": lines } });
    // (the voice has caught only the end of the phrase)
    b.voice("itemAdded", hands("sea and write in it: hello.", json!([{ "role": "assistant", "text": " Looking." }, { "role": "user", "text": " Create a file there named sea and write in it: hello." }, { "role": "user", "text": "sea and write in it: hello." }]))).await;
    let asked = b.feed(&["user"]);
    assert_eq!((asked.len(), &asked[0]["voice"], &asked[0]["content"][0]["text"]), (1, &json!(true), &json!("Create a file there named sea and write in it: hello.")));
    assert_eq!((b.s.status(), b.s.owed()), (Status::Working, 1));
    assert!(drained(&mut rx).iter().any(|v| v["ev"] == "agent" && v["status"] == "working"), "the strip says that the agent works");
    b.says("turn/started", json!({ "turn": { "id": "tu-1" } })).await;
    // "and also" in the middle: the same turn
    b.voice("itemAdded", hands("And count the lines .", json!([]))).await;
    assert_eq!((b.feed(&["user"])[1]["content"][0]["text"].as_str(), b.s.owed()), (Some("And count the lines."), 1));
    // a word on the way is for the screen: told of it, the voice takes it for the answer
    b.says("item/completed", json!({ "item": { "id": "m0", "type": "agentMessage", "phase": "commentary", "text": "I will look in the folder." } })).await;
    b.says("item/completed", json!({ "item": { "id": "m1", "type": "agentMessage", "phase": "final_answer", "text": "Done: the file is there." } })).await;
    b.silent().await;
    b.says("turn/completed", json!({ "turn": { "id": "tu-1", "status": "completed" } })).await;
    assert_eq!(b.spoken().await, "Done: the file is there.");
    let r = b.feed(&["result"]);
    assert_eq!((r.len(), &r[0]["text"], &r[0]["is_error"]), (1, &json!("Done: the file is there."), &json!(false)));
    assert!(r[0]["duration_ms"].as_u64().unwrap() < 60_000, "counted from the request, not from the last turn");
    assert_eq!((b.s.status(), b.s.owed()), (Status::Idle, 0));
    assert_eq!(b.on(|on| on.asked), 2);
    // what is typed meanwhile is answered on the screen
    b.types("what colour is the sky?", "tu-2").await;
    b.says("item/completed", json!({ "item": { "id": "m2", "type": "agentMessage", "text": "Blue." } })).await;
    b.says("turn/completed", json!({ "turn": { "id": "tu-2" } })).await;
    b.silent().await;
}

/// What else the voice is to say of the work: that a decision is waited for, a question, a failure. Nothing of a turn that was stopped.
#[tokio::test]
async fn the_voice_says_what_the_owner_is_waited_for() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Delete the old journals")).await;
    b.says("turn/started", json!({ "turn": { "id": "tu-1" } })).await;
    b.s.codex_on_message(json!({ "id": 7, "method": "item/commandExecution/requestApproval", "params": { "command": "rm secret.log" } })).await;
    assert_eq!(b.spoken().await, NEEDS_APPROVAL, "not a word of the command: it is on the screen");
    // (of several at once the first is told of: they stand one under another on the screen)
    b.s.codex_on_message(json!({ "id": 9, "method": "item/commandExecution/requestApproval", "params": { "command": "rm other.log" } })).await;
    b.silent().await;
    b.s.pending.lock().unwrap().clear();
    b.s.codex_on_message(json!({ "id": 8, "method": "item/tool/requestUserInput", "params": { "questions": [{ "id": "q", "question": "Which ones exactly?", "options": ["All"] }] } })).await;
    assert_eq!(b.spoken().await, format!("{NEEDS_ANSWER} Which ones exactly?"));
    b.says("turn/completed", json!({ "turn": { "id": "tu-1", "error": { "message": "stream disconnected, url: https://chatgpt.com/x" } } })).await;
    assert_eq!(b.spoken().await, format!("{TURN_FAILED} stream disconnected"));
    b.voice("itemAdded", ask("Continue")).await;
    b.says("turn/started", json!({ "turn": { "id": "tu-2" } })).await;
    b.says("item/completed", json!({ "item": { "id": "m3", "type": "agentMessage", "phase": "commentary", "text": "Looking for the others." } })).await;
    b.says("turn/completed", json!({ "turn": { "id": "tu-2", "status": "interrupted" } })).await;
    b.silent().await;
}

/// An answer that comes while there is no connection is said when it is back.
#[tokio::test]
async fn an_answer_waits_for_the_connection() {
    let mut b = chat().await;
    let (tx, mut rx) = b.talks().await;
    b.voice("itemAdded", ask("Assemble the release")).await;
    b.says("turn/started", json!({ "turn": { "id": "tu-1" } })).await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost" } })).await;
    b.says("item/completed", json!({ "item": { "id": "m1", "type": "agentMessage", "text": "The release is assembled." } })).await;
    b.says("turn/completed", json!({ "turn": { "id": "tu-1" } })).await;
    b.connects(&tx, &mut rx, 2).await;
    assert_eq!(b.spoken().await, "The release is assembled.");
    b.silent().await;
}

/// The voice hands over the same words again while the agent is at them: the owner has asked once. And a request that comes while the
/// agent waits for a decision does not take the question off.
#[tokio::test]
async fn the_same_words_again_are_one_request() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    let ask = |t: &str| json!({ "item": { "type": "handoff_request", "input_transcript": t, "active_transcript": [{ "role": "user", "text": " Look which files are in the folder, and say how many there are ." }] } });
    b.voice("transcript/delta", json!({ "role": "user", "delta": " Look which files are in the folder, and say how many there are" })).await;
    b.voice("itemAdded", ask("Look which files are in the folder, and say how many there are.")).await;
    b.says("turn/started", json!({ "turn": { "id": "tu-1" } })).await;
    // (the end of the same phrase is no new one)
    b.voice("transcript/delta", json!({ "role": "user", "delta": " ." })).await;
    b.voice("transcript/done", json!({ "role": "user", "text": " Look which files are in the folder, and say how many there are ." })).await;
    b.voice("itemAdded", ask("say how many there are .")).await;
    b.voice("itemAdded", ask("which files are in the folder")).await;
    assert_eq!((b.feed(&["user"]).len(), b.on(|on| on.asked)), (1, 1));
    // … said once more by the owner, they are asked once more
    b.voice("transcript/delta", json!({ "role": "user", "delta": " Say how many there are" })).await;
    b.voice("itemAdded", ask("Say how many there are.")).await;
    assert_eq!(b.feed(&["user"]).len(), 2);
    b.s.codex_on_message(json!({ "id": 7, "method": "item/commandExecution/requestApproval", "params": { "command": "ls" } })).await;
    assert_eq!(b.s.status(), Status::Waiting);
    b.voice("itemAdded", ask("Allow it")).await;
    assert_eq!((b.feed(&["user"]).len(), b.s.status()), (3, Status::Waiting));
    // … the same words in the next turn are a new request
    b.says("turn/completed", json!({ "turn": { "id": "tu-1" } })).await;
    b.voice("itemAdded", ask("Allow it")).await;
    assert_eq!((b.feed(&["user"]).len(), b.s.status()), (4, Status::Working));
}

/// A request the engine drops does not leave the chat "at work".
#[tokio::test]
async fn a_request_without_a_turn_does_not_hold_the_chat() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", json!({ "item": { "type": "handoff_request", "input_transcript": "Do something", "active_transcript": [] } })).await;
    assert_eq!(b.s.status(), Status::Working);
    for _ in 0..100 { if b.s.status() == Status::Idle { break } tokio::time::sleep(Duration::from_millis(15)).await; }
    assert_eq!(b.s.status(), Status::Idle);
}

/// The device goes to another network: a new connection, whose voice is told the talk so far; what comes of the old one is not heard.
#[tokio::test]
async fn a_lost_sound_is_connected_anew() {
    let mut b = chat().await;
    let (tx, mut rx) = b.talks().await;
    b.voice("transcript/delta", json!({ "role": "user", "delta": " Remember the number seven" })).await;
    b.voice("transcript/done", json!({ "role": "user", "text": "" })).await;
    b.voice("transcript/delta", json!({ "role": "assistant", "delta": " Remembered" })).await;
    drained(&mut rx);
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost", "cause": "ice_failed" } })).await;
    assert_eq!(until(&mut rx, |v| v["ev"] == "state").await["status"], "reconnecting");
    let p = b.connects(&tx, &mut rx, 2).await;
    assert_eq!(texts(&b, "voice_talk"), ["Remember the number seven", "Remembered"], "what was being said is not lost");
    assert_eq!(p["initialItems"], json!([{ "role": "user", "text": "Remember the number seven" }, { "role": "assistant", "text": "Remembered" }]));
    assert_eq!((b.feed(&["voice_call"]).len(), b.s.info().voice_call.is_some()), (1, true), "one talk, not two");
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost" } })).await;
    b.silent().await;
    assert!(drained(&mut rx).is_empty());
    // a network that lets nothing stay: it is not tried for ever, and the session is not left behind
    for dial in 2..=5 { b.page(&tx, json!({ "do": "line", "dial": dial, "line": { "event": "lost" } })).await; }
    let told = drained(&mut rx);
    assert_eq!(told.iter().filter(|v| v["line"]["op"] == "open").count(), 3);
    assert_eq!(told.last().unwrap()["end"]["cause"], "media_lost_closed", "at once, not when the time of a connection is out");
    assert_eq!(b.told().await["method"], "thread/realtime/stop");
}

/// OpenAI sees the loss too, and ends the old session before the device has made its new offer: that is not the end of the talk. A new
/// connection that never comes about is.
#[tokio::test]
async fn the_end_of_the_lost_session_is_not_the_end() {
    let mut b = chat().await;
    let (tx, mut rx) = b.talks().await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost" } })).await;
    b.voice("error", json!({ "message": "stream closed" })).await;
    b.voice("closed", json!({ "reason": "transport_closed" })).await;
    b.connects(&tx, &mut rx, 2).await;
    assert!(b.s.info().voice_call.is_some());
    // … and the same when the new one is asked for already: the error is of the session that lives, not of the start
    b.page(&tx, json!({ "do": "line", "dial": 2, "line": { "event": "lost" } })).await;
    b.page(&tx, json!({ "do": "line", "dial": 3, "line": { "event": "offer", "sdp": "offer 3" } })).await;
    b.takes("thread/realtime/start").await;
    b.voice("error", json!({ "message": "stream closed" })).await;
    b.voice("closed", json!({ "reason": "error" })).await;
    b.voice("started", json!({ "version": "v3" })).await;
    b.page(&tx, json!({ "do": "line", "dial": 3, "line": { "event": "connected" } })).await;
    tokio::time::sleep(Duration::from_millis(ERROR_MS * 2)).await;
    assert!(b.s.info().voice_call.is_some());
    b.page(&tx, json!({ "do": "line", "dial": 3, "line": { "event": "lost" } })).await;
    let end = until(&mut rx, |v| v["phase"] == "idle").await;
    assert_eq!((end["end"]["cause"].as_str(), b.told().await["method"].as_str().map(str::to_string)), (Some("media_lost_closed"), Some("thread/realtime/stop".into())));
}

/// "Finish" overtakes the beginning: the session that begins after it is nobody's, and is ended.
#[tokio::test]
async fn a_session_nobody_has_is_ended() {
    let mut b = chat().await;
    b.voice("started", json!({ "version": "v3" })).await;
    assert_eq!(b.told().await["method"], "thread/realtime/stop");
    b.voice("closed", json!({ "reason": "requested" })).await;
    b.silent().await;
}

/// Why a talk does not begin: Codex has only an error for it, and no end.
#[tokio::test]
async fn a_refusal_ends_it() {
    for (say, cause) in [
        ("unexpected status 403 Forbidden: {\"detail\":\"voice\"}, url: https://chatgpt.com/backend-api/codex/realtime/calls, cf-ray: 9f1", "not_listed"),
        ("You've hit your usage limit. Upgrade to Pro or try again at 11:19 AM.", "usage_limit"), ("unexpected status 401 Unauthorized", "token_expired"),
        ("error sending request for url", "dial_failed"), ("something new happened, url: https://chatgpt.com/x?id=401", "something new happened"),
    ] {
        let mut b = chat().await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (s, t) = (b.s.clone(), tx.clone());
        let begun = tokio::spawn(async move { start(&s, "phone", t, false, false, nowhere(), &no_terminal()).await });
        b.takes("thread/settings/update").await;
        begun.await.unwrap().unwrap();
        b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "offer", "sdp": "v=0" } })).await;
        b.takes("thread/realtime/start").await;
        b.voice("error", json!({ "message": say })).await;
        let end = until(&mut rx, |v| v["phase"] == "idle").await;
        assert_eq!((end["end"]["cause"].as_str(), end["since"].is_null()), (Some(cause), true));
        assert!(b.feed(&["voice_call"]).is_empty() && b.s.info().voice_call.is_none(), "a talk that never was leaves nothing");
    }
    // a Codex of before has no such request: said by the answer
    let mut b = chat().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (s, t) = (b.s.clone(), tx.clone());
    let begun = tokio::spawn(async move { start(&s, "phone", t, false, false, nowhere(), &no_terminal()).await });
    b.takes("thread/settings/update").await;
    begun.await.unwrap().unwrap();
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "offer", "sdp": "v=0" } })).await;
    b.refuses("thread/realtime/start", "Invalid request: unknown variant `thread/realtime/start`").await;
    assert_eq!(until(&mut rx, |v| v["phase"] == "idle").await["end"]["cause"], "too_old");
}

/// An error in the middle ends it too, once: the app-server closes the session right after.
#[tokio::test]
async fn an_error_in_the_middle_is_the_end() {
    let mut b = chat().await;
    let (_tx, mut rx) = b.talks().await;
    b.voice("error", json!({ "message": "You've hit your usage limit." })).await;
    assert!(b.s.info().voice_call.is_some());
    b.voice("closed", json!({ "reason": "error" })).await;
    assert_eq!(until(&mut rx, |v| v["phase"] == "idle").await["end"], json!({ "cause": "usage_limit", "normal": false }));
    let mut b = chat().await;
    let (_tx, mut rx) = b.talks().await;
    b.voice("closed", json!({ "reason": "transport_closed" })).await;
    assert_eq!(until(&mut rx, |v| v["phase"] == "idle").await["end"]["cause"], "media_lost_closed");
    // closed by somebody else's word it is over as well
    let mut b = chat().await;
    let (_tx, mut rx) = b.talks().await;
    b.voice("closed", json!({ "reason": "requested" })).await;
    assert_eq!(until(&mut rx, |v| v["phase"] == "idle").await["end"]["cause"], "media_lost_closed");
    // … after two hours it is not a break
    let mut b = chat().await;
    let (_tx, mut rx) = b.talks().await;
    b.on(|on| on.since = Some(now_ms() - LONG_MS - 1000));
    b.voice("closed", json!({ "reason": "transport_closed" })).await;
    assert_eq!(until(&mut rx, |v| v["phase"] == "idle").await["end"]["cause"], "too_long");
}

/// Who can be talked with: a chat that goes by the gate or by a key has no voice, whatever its login's file says.
#[tokio::test]
async fn only_a_subscription_has_the_voice() {
    let b = chat().await;
    let acc = b.dir.join("acc");
    let code = |s: &Session, p: &Path| may(s, p).err().map(|n| n.code);
    assert_eq!(code(&b.s, nowhere()), None);
    let policy = b.dir.join("policy.json");
    std::fs::write(&policy, r#"{"env":{"DISABLE_TELEMETRY":"1"}}"#).unwrap();
    assert_eq!(code(&b.s, &policy), Some("off"));
    login(&acc, json!({ "auth_mode": "apikey", "OPENAI_API_KEY": "invented" }));
    assert_eq!(code(&b.s, nowhere()), Some("route"));
    std::fs::remove_file(acc.join("auth.json")).unwrap();
    assert_eq!(code(&b.s, nowhere()), Some("route"));
    login(&acc, json!({ "tokens": { "access_token": "invented" } }));
    { let mut m = b.s.meta.lock().unwrap(); m.env = [("OPENAI_BASE_URL".to_string(), "http://127.0.0.1:1/v1".to_string())].into(); m.unset.clear(); }
    assert_eq!(code(&b.s, nowhere()), Some("route"));
    // a sign-in of the workspace's own (`~/.codex`) is no way for a chat that goes by the gate
    login(&b.dir.join(".codex"), json!({ "tokens": { "access_token": "invented" } }));
    let home = ("HOME".to_string(), b.dir.to_string_lossy().into_owned());
    assert!(by_subscription(&[home.clone()].into()));
    assert!(!by_subscription(&[home, ("OPENAI_BASE_URL".to_string(), "http://127.0.0.1:1/v1".to_string())].into()));
    let gone = std::env::temp_dir().join("vx-none");
    assert!(!by_subscription(&[("CODEX_HOME".to_string(), gone.to_string_lossy().into_owned())].into()));
}

/// The owner moves the mode in the middle of a talk: the thread has it before the chat's record says it, so a request aloud never goes by
/// another mode than the one written — and what the thread does not take is not written.
#[tokio::test]
async fn a_change_of_the_mode_reaches_the_turns_begun_aloud() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    let mode = |s: &Session| s.meta.lock().unwrap().permission_mode.clone();
    let s = b.s.clone();
    let set = tokio::spawn(async move { s.set_permission_mode("plan").await });
    let q = b.told().await;
    assert_eq!((q["method"].as_str(), &q["params"]["approvalPolicy"], &q["params"]["sandboxPolicy"]["type"]), (Some("thread/settings/update"), &json!("untrusted"), &json!("readOnly")));
    // on its way: the record is the old one yet, and so is a turn begun this moment
    b.voice("itemAdded", ask("Delete the build directory")).await;
    assert_eq!(mode(&b.s), None);
    b.s.codex_on_message(json!({ "id": q["id"], "result": {} })).await;
    set.await.unwrap().unwrap();
    assert_eq!(mode(&b.s).as_deref(), Some("plan"));
    let s = b.s.clone();
    let set = tokio::spawn(async move { s.set_permission_mode("bypassPermissions").await });
    b.refuses("thread/settings/update", "not now").await;
    assert!(set.await.unwrap().unwrap_err().to_string().contains("stay as they were"));
    assert_eq!((mode(&b.s).as_deref(), b.s.info().voice_call.is_some()), (Some("plan"), true), "the talk goes on by what is written");
}

/// What is typed takes its settings with it, and they are the thread's from then on: a change made meanwhile waits for it to have gone, or it
/// goes with the change. And two changes at once do not pass one another.
#[tokio::test]
async fn the_thread_and_the_record_say_the_same() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    let (s1, s2, s3) = (b.s.clone(), b.s.clone(), b.s.clone());
    let first = tokio::spawn(async move { s1.set_permission_mode("plan").await });
    let q = b.told().await;
    let second = tokio::spawn(async move { s2.set_permission_mode("dontAsk").await });
    let typed = tokio::spawn(async move { s3.prompt(json!("hello")).await });
    b.silent().await;
    b.s.codex_on_message(json!({ "id": q["id"], "result": {} })).await;
    first.await.unwrap().unwrap();
    let mut last = Value::Null;
    for _ in 0..2 {
        let q = b.told().await;
        last = q["params"]["sandboxPolicy"]["type"].clone();
        b.s.codex_on_message(json!({ "id": q["id"], "result": { "turn": { "id": "tu-1" } } })).await;
    }
    second.await.unwrap().unwrap();
    typed.await.unwrap().unwrap();
    assert_eq!((last, b.s.meta.lock().unwrap().permission_mode.as_deref()), (json!("workspaceWrite"), Some("dontAsk")));
}

/// A talk that began in the very moment of a change may have given the thread the settings there were before: it is given the record's
/// once more.
#[tokio::test]
async fn a_talk_that_began_in_the_moment_of_a_change() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.s.meta.lock().unwrap().permission_mode = Some("plan".into());
    let s = b.s.clone();
    let told = tokio::spawn(async move { s.codex_changed(None).await });
    assert_eq!(b.takes("thread/settings/update").await["approvalPolicy"], "untrusted");
    told.await.unwrap().unwrap();
}

/// The process is there and has not shaken hands yet: it takes nothing, and the change waits for whoever makes the call (`connect`).
#[tokio::test]
async fn a_change_before_the_handshake_is_left_to_the_start() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.s.set_status(Status::Starting);
    b.s.set_permission_mode("plan").await.unwrap();
    b.silent().await;
    assert_eq!(b.s.meta.lock().unwrap().permission_mode.as_deref(), Some("plan"));
}

/// "Fast" switched off and the effort put back to the model's own reach a thread that was given them — with nobody talking too.
#[tokio::test]
async fn what_the_thread_was_given_is_taken_back() {
    let mut b = chat().await;
    b.s.codex.lock().unwrap().models = vec![json!({ "value": "m1", "default": true, "default_effort": "medium", "efforts": ["medium", "high"] })];
    let (_tx, _rx) = b.talks().await;
    for (tier, effort, want) in [(Some("priority"), Some("high"), json!(["priority", "high"])), (None, None, json!([null, "medium"]))] {
        let s = b.s.clone();
        let set = tokio::spawn(async move { s.set_tier(tier.map(str::to_string)).await?; s.set_effort(effort.map(str::to_string)).await });
        b.takes("thread/settings/update").await;
        let p = b.takes("thread/settings/update").await;
        set.await.unwrap().unwrap();
        assert_eq!(json!([p["serviceTier"], p["effort"]]), want);
        assert!(p.get("serviceTier").is_some());
    }
}

/// A talk begins while the agent works — its process is not touched —, and ends with the process.
#[tokio::test]
async fn it_begins_in_the_middle_of_a_turn_and_ends_with_the_process() {
    let mut b = chat().await;
    b.says("turn/started", json!({ "turn": { "id": "tu-1" } })).await;
    assert_eq!(b.s.status(), Status::Working);
    let (_tx, mut rx) = b.talks().await;
    b.s.stop().unwrap();
    assert_eq!(until(&mut rx, |v| v["phase"] == "idle").await["end"]["cause"], "engine_gone");
}

/// Called off before the page has made its offer: the app-server has heard of nothing. And a page that is gone for long ends it.
#[tokio::test]
async fn called_off_early_and_left_for_good() {
    let mut b = chat().await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (s, t) = (b.s.clone(), tx.clone());
    let begun = tokio::spawn(async move { start(&s, "phone", t, false, false, nowhere(), &no_terminal()).await });
    b.takes("thread/settings/update").await;
    begun.await.unwrap().unwrap();
    b.page(&tx, json!({ "do": "hang_up" })).await;
    assert_eq!(until(&mut rx, |v| v["phase"] == "idle").await["end"]["cause"], "hung_up");
    b.silent().await;
    let (tx, _rx) = b.talks_again().await;
    part(&b.s, "phone", &tx);
    assert_eq!(b.told().await["method"], "thread/realtime/stop");
}
impl Bench {
    async fn talks_again(&mut self) -> (mpsc::UnboundedSender<Value>, Page) { self.talks().await }
}

/// A chat whose process has ended is started for the talk, as a message would start it; one that does not start says so.
#[tokio::test]
async fn a_stopped_chat_is_started() {
    let b = chat().await;
    b.s.stop().unwrap();
    assert!(b.s.wait_exit(Duration::from_secs(5)).await);
    let (tx, mut rx) = mpsc::unbounded_channel();
    b.s.set_codex_ids(None, None);
    let e = b.begins(&tx).await.unwrap_err();
    assert_eq!(e.code, "start", "its thread never came: {}", e.message);
    assert!(b.s.info().voice_call.is_none());
    assert!(!drained(&mut rx).iter().any(|v| v["ev"] == "sound"));
    assert_eq!(b.feed(&["spawn"]).len(), 2, "the process is there now");
}

#[test]
fn the_words_as_they_are_read() {
    assert_eq!(tidy("  and say,  how many there are ."), "and say, how many there are.");
    for (text, said, left) in [("Write a word: hello.", "writeaword", Some("hello.")), (": hello.", "", Some("hello.")), ("He ar me well?", "hear", Some("me well?")), ("Yes.", "yes", Some("")), ("Yes.", "", Some("Yes.")), ("Yesterday then", "yes", None), ("Yes", "yesterday", None), ("No, yes", "yes", None)] { assert_eq!(after(text, said), left, "{text} / {said}"); }
    for (phrase, part, up) in [("Count the files. And", "Count the files.", Some("Count the files.")), ("Yes, start.", "Start.", Some("Yes, start.")), ("Can you hear me we ll? A", "well?", Some("Can you hear me we ll? ")), ("Yes, yes", "Yes", Some("Yes")), ("Yesterday", "Yes", None), ("Forgive", "give", None), ("", "Yes", None)] { assert_eq!(upto(phrase, part).map(|end| &phrase[..end]), up, "{phrase} / {part}"); }
    assert_eq!(request(&json!({ "input_transcript": "", "active_transcript": [{ "role": "user", "text": " Check the tests" }, { "role": "assistant", "text": "Yes" }] })), "Check the tests");
    assert_eq!(request(&json!({ "input_transcript": "Check the tests" })), "Check the tests");
    // a phrase cut in the middle by a pause (live)
    let cut = json!([{ "role": "user", "text": " Look which files are there." }, { "role": "assistant", "text": " Three." }, { "role": "user", "text": " Create a file there and write one word in it" }, { "role": "assistant", "text": "." }, { "role": "user", "text": ": hello." }]);
    for input in [": hello.", "hello."] { assert_eq!(request(&json!({ "input_transcript": input, "active_transcript": cut })), "Create a file there and write one word in it: hello."); }
    assert_eq!(request(&json!({ "input_transcript": "and check the tests", "active_transcript": [{ "role": "user", "text": " Fix the sign-in" }, { "role": "user", "text": "and check the tests" }] })), "Fix the sign-in and check the tests");
    assert_eq!(request(&json!({ "input_transcript": "Check the tests.", "active_transcript": [{ "role": "user", "text": " Thank you." }, { "role": "user", "text": "Check the tests." }] })), "Check the tests.", "a phrase of its own stays by itself");
    assert_eq!(request(&json!({ "input_transcript": ".", "active_transcript": [] })), ".");
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut on = On::new(1, "phone", Way::Codex, Some(tx), json!({}));
    for i in 0..60 { remember(&mut on, i % 2, &format!("{i} {}", "é".repeat(300))); }
    let kept = remembered(&on);
    assert!((15..22).contains(&kept.len()) && kept.last().unwrap()["text"].as_str().unwrap().starts_with("59 "), "the last ones, as many as there is room for");
    remember(&mut on, VOICE, &format!("the beginning {} the end", "é".repeat(LINES_CHARS)));
    let kept = remembered(&on);
    assert!(kept.len() == 1 && kept[0]["text"].as_str().unwrap().ends_with("é the end"), "of a line there is no room for, its end");
    assert_eq!(cause(&crate::i18n::Said::of(|| format!("codex thread/realtime/start: {}", said!("no answer to {method} in 120 s", method = "thread/realtime/start")))), "dial_failed");
}


/// A short answer whose letters stand inside a word of the request before it is a request of its own.
#[tokio::test]
async fn a_short_answer_is_not_swallowed() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Delete the old journals")).await;
    b.says("turn/started", json!({ "turn": { "id": "tu-1" } })).await;
    b.s.codex_on_message(json!({ "id": 7, "method": "item/commandExecution/requestApproval", "params": { "command": "rm old.log" } })).await;
    b.voice("itemAdded", ask("Yes")).await;
    assert_eq!(texts(&b, "user"), ["Delete the old journals", "Yes"]);
}

/// The same words asked again later, in a turn begun by a typed message, are a new request.
#[tokio::test]
async fn the_same_words_in_a_later_turn_are_not_swallowed() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Run the tests")).await;
    b.says("turn/started", json!({ "turn": { "id": "tu-1" } })).await;
    b.says("turn/completed", json!({ "turn": { "id": "tu-1", "status": "completed" } })).await;
    b.types("fix the README", "tu-2").await;
    b.voice("itemAdded", ask("Run the tests")).await;
    assert_eq!(texts(&b, "user"), ["Run the tests", "fix the README", "Run the tests"]);
}

/// The final of a phrase that comes after the pieces of the next one (codex-api methods.rs:843) writes nothing twice.
#[tokio::test]
async fn a_late_end_of_a_phrase_writes_nothing_twice() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("transcript/delta", json!({ "role": "user", "delta": " Check the tests." })).await;
    b.voice("transcript/delta", json!({ "role": "user", "delta": " And the build." })).await;
    b.voice("transcript/done", json!({ "role": "user", "text": " Check the tests." })).await;
    b.voice("transcript/done", json!({ "role": "user", "text": " And the build." })).await;
    let said = texts(&b, "voice_talk").join(" ");
    assert_eq!(said.matches("And the build").count(), 1, "{said}");
}

/// The final of a phrase cut by a lost connection comes from the old session, which lives on: the words are there already.
#[tokio::test]
async fn the_end_of_a_phrase_after_the_loss_writes_nothing_twice() {
    let mut b = chat().await;
    let (tx, _rx) = b.talks().await;
    b.voice("transcript/delta", json!({ "role": "user", "delta": " Remember the number seven" })).await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost", "cause": "ice_failed" } })).await;
    b.voice("transcript/done", json!({ "role": "user", "text": " Remember the number seven" })).await;
    assert_eq!(texts(&b, "voice_talk"), ["Remember the number seven"]);
}

/// What is being said when the process ends is in the journal.
#[tokio::test]
async fn the_words_are_kept_when_the_process_ends() {
    let mut b = chat().await;
    let (_tx, mut rx) = b.talks().await;
    b.voice("transcript/delta", json!({ "role": "user", "delta": " Important last words" })).await;
    b.s.stop().unwrap();
    until(&mut rx, |v| v["phase"] == "idle").await;
    assert_eq!(texts(&b, "voice_talk"), ["Important last words"]);
}
/// … and when the engine does not confirm the end.
#[tokio::test]
async fn the_words_are_kept_when_the_end_is_not_confirmed() {
    let mut b = chat().await;
    let (tx, mut rx) = b.talks().await;
    b.voice("transcript/delta", json!({ "role": "user", "delta": " Important last words" })).await;
    b.page(&tx, json!({ "do": "hang_up" })).await;
    assert_eq!(b.told().await["method"], "thread/realtime/stop");
    until(&mut rx, |v| v["phase"] == "idle").await;
    assert_eq!(texts(&b, "voice_talk"), ["Important last words"]);
}

/// A request the engine has dropped does not hold the chat when the owner hangs up before it is seen. (After a turn refused by the
/// safety policy core hands on no request of this session and still tells of them: core/tests/suite/realtime_misalignment.rs.)
#[tokio::test]
async fn a_dropped_request_does_not_hold_the_chat_after_the_talk() {
    let mut b = chat().await;
    let (tx, mut rx) = b.talks().await;
    b.voice("itemAdded", ask("Try once more")).await;
    b.page(&tx, json!({ "do": "hang_up" })).await;
    assert_eq!(b.told().await["method"], "thread/realtime/stop");
    b.voice("closed", json!({ "reason": "requested" })).await;
    until(&mut rx, |v| v["phase"] == "idle").await;
    tokio::time::sleep(Duration::from_millis(TURN_MS * 10)).await;
    assert_eq!((b.s.status(), b.s.interrupt().await.map_err(|e| e.to_string()).err()), (Status::Idle, Some("there is no active turn".into())));
}

/// The chat whose process is starting for the talk when the owner changes its mode: the answer they get, the page's side of the talk.
async fn mode_changed_at_the_start(b: &mut Bench) -> (anyhow::Result<Value>, mpsc::UnboundedSender<Value>, Page) {
    b.s.stop().unwrap();
    assert!(b.s.wait_exit(Duration::from_secs(5)).await);
    b.s.set_stand_in(Some(("sleep 60", 200)));
    let (tx, rx) = mpsc::unbounded_channel();
    let (s, t) = (b.s.clone(), tx.clone());
    let begun = tokio::spawn(async move { start(&s, "phone", t, false, false, nowhere(), &no_terminal()).await });
    tokio::time::sleep(Duration::from_millis(60)).await;
    let said = b.s.set_permission_mode("plan").await;
    // the process is there; whatever is asked of it is answered well
    while !begun.is_finished() { tokio::time::sleep(Duration::from_millis(10)).await; for id in 1..40 { b.s.codex_on_message(json!({ "id": id, "result": {} })).await; } }
    begun.await.unwrap().unwrap();
    let mut cat = b.s.capture_input().await;
    b.engine = BufReader::new(cat.stdout.take().unwrap()).lines();
    b._cat = cat;
    (said, tx, rx)
}
/// The mode is changed while the chat's process is starting for the talk: the talk is over, as the owner is told, or it is not, and they
/// are not told so.
#[tokio::test]
async fn a_change_of_the_mode_while_the_process_starts() {
    let mut b = chat().await;
    let (said, _tx, mut rx) = mode_changed_at_the_start(&mut b).await;
    let opened = drained(&mut rx).iter().any(|v| v["line"]["op"] == "open");
    assert!(!(said.is_err() && opened), "the owner is told “{}”, and the page is asked for its connection", said.unwrap_err());
}
/// … and such a talk lives through a new connection as any other.
#[tokio::test]
async fn and_the_first_new_connection_after_it() {
    let mut b = chat().await;
    let (_said, tx, mut rx) = mode_changed_at_the_start(&mut b).await;
    b.connects(&tx, &mut rx, 1).await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost" } })).await;
    b.page(&tx, json!({ "do": "line", "dial": 2, "line": { "event": "offer", "sdp": "offer 2" } })).await;
    b.takes("thread/realtime/start").await;
    drained(&mut rx);
    b.voice("closed", json!({ "reason": "requested" })).await;
    assert!(b.s.info().voice_call.is_some(), "the talk is ended by its own new connection: {:?}", drained(&mut rx));
}

/// The answer of a session the page has given up is not given to its next connection (core handlers.rs:560: the starts are done one
/// after another, so the second is asked for before the first has begun).
#[tokio::test]
async fn the_answer_of_a_given_up_connection_is_not_the_next_ones() {
    let mut b = chat().await;
    let (tx, mut rx) = b.talks().await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost" } })).await;
    b.page(&tx, json!({ "do": "line", "dial": 2, "line": { "event": "offer", "sdp": "offer 2" } })).await;
    b.takes("thread/realtime/start").await;
    // the network moves once more before the answer
    b.page(&tx, json!({ "do": "line", "dial": 2, "line": { "event": "lost" } })).await;
    b.page(&tx, json!({ "do": "line", "dial": 3, "line": { "event": "offer", "sdp": "offer 3" } })).await;
    b.takes("thread/realtime/start").await;
    drained(&mut rx);
    b.voice("closed", json!({ "reason": "requested" })).await;
    b.voice("started", json!({ "realtimeSessionId": "th-1", "version": "v3" })).await;
    b.voice("sdp", json!({ "sdp": "answer to offer 2" })).await;
    b.voice("closed", json!({ "reason": "requested" })).await;
    b.voice("started", json!({ "realtimeSessionId": "th-1", "version": "v3" })).await;
    b.voice("sdp", json!({ "sdp": "answer to offer 3" })).await;
    let given: Vec<(Value, Value)> = drained(&mut rx).into_iter().filter(|v| v["ev"] == "sound").map(|v| (v["dial"].clone(), v["line"]["sdp"].clone())).collect();
    assert_eq!(given, [(json!(3), json!("answer to offer 3"))]);
}
/// … nor is the failure of it the end of the next one.
#[tokio::test]
async fn the_failure_of_a_given_up_connection_is_not_the_next_ones() {
    let mut b = chat().await;
    let (tx, _rx) = b.talks().await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost" } })).await;
    b.page(&tx, json!({ "do": "line", "dial": 2, "line": { "event": "offer", "sdp": "offer 2" } })).await;
    b.takes("thread/realtime/start").await;
    b.page(&tx, json!({ "do": "line", "dial": 2, "line": { "event": "lost" } })).await;
    b.page(&tx, json!({ "do": "line", "dial": 3, "line": { "event": "offer", "sdp": "offer 3" } })).await;
    b.takes("thread/realtime/start").await;
    b.voice("closed", json!({ "reason": "requested" })).await;
    b.voice("error", json!({ "message": "error sending request for url" })).await;
    assert!(b.s.info().voice_call.is_some(), "the third connection is still being made");
}

/// How many processes a chat of `agent` has been given when a talk is asked for while the owner opens it in a terminal (main.rs
/// `session_tui`: the guard, the stop, then the seconds before the terminal is there).
async fn processes_beside_an_opening_terminal(s: &Arc<Session>) -> (usize, Option<&'static str>) {
    let opening = super::super::terminal(s).await;
    s.stop().unwrap();
    assert!(s.wait_exit(Duration::from_secs(5)).await);
    let (tx, _rx) = mpsc::unbounded_channel();
    let (me, t) = (s.clone(), tx.clone());
    let begun = tokio::spawn(async move { start(&me, "phone", t, false, false, nowhere(), &no_terminal()).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let n = s.starts();
    let code = if begun.is_finished() { begun.await.unwrap().err().map(|e| e.code) } else { begun.abort(); None };
    drop(opening);
    (n, code)
}
/// While the owner opens the chat in a terminal no process is started beside it (voicecall.rs `terminal`).
#[tokio::test]
async fn no_process_beside_the_terminal_that_opens() {
    let b = chat().await;
    assert_eq!(processes_beside_an_opening_terminal(&b.s).await.0, 1, "a second process on the same thread");
}
/// (the same with Claude Code, for comparison)
#[tokio::test]
async fn nor_beside_it_with_claude_code() {
    let dir = std::env::temp_dir().join(format!("vy-{}", uuid::Uuid::new_v4()));
    let m = Manager::open(dir.join("sessions")).unwrap();
    m.set_stand_in(Some(("sleep 60", 0)));
    let s = m.create(CreateOpts { agent: Some("claude".into()), cwd: Some(dir.to_string_lossy().into_owned()), account: Some("claude-invented".into()), env: [("CLAUDE_CONFIG_DIR".to_string(), dir.join("acc").to_string_lossy().into_owned())].into(), unset: vec!["ANTHROPIC_BASE_URL".into(), "ANTHROPIC_AUTH_TOKEN".into(), "ANTHROPIC_API_KEY".into()], ..Default::default() }).await.unwrap();
    let got = processes_beside_an_opening_terminal(&s).await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(got, (1, Some("busy")));
}

/// What the old session still says does not hide that the connection is being made anew.
#[tokio::test]
async fn the_state_of_a_connection_being_made_is_not_hidden() {
    let mut b = chat().await;
    let (tx, mut rx) = b.talks().await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost" } })).await;
    b.voice("transcript/delta", json!({ "role": "assistant", "delta": " and more" })).await;
    tokio::time::sleep(Duration::from_millis(180)).await;
    assert_eq!(states(&mut rx), ["reconnecting"]);
}

/// `turn/started` before the request it came of (nothing in core orders the two): the same request in the next turn, its answer.
#[tokio::test]
async fn the_turn_is_told_before_its_request() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Run the tests")).await;
    b.says("turn/started", json!({ "turn": { "id": "tu-1" } })).await;
    b.says("item/completed", json!({ "item": { "id": "m1", "type": "agentMessage", "text": "The tests passed." } })).await;
    b.says("turn/completed", json!({ "turn": { "id": "tu-1", "status": "completed" } })).await;
    b.says("turn/started", json!({ "turn": { "id": "tu-2" } })).await;
    b.voice("itemAdded", ask("Run the tests")).await;
    b.says("turn/completed", json!({ "turn": { "id": "tu-2", "status": "interrupted" } })).await;
    assert_eq!((texts(&b, "user").len(), b.feed(&["result"])[1]["text"].as_str()), (2, Some("")));
}

/// The end of the turn before, told after the next one has begun, is not the end of the next one (core turn_input.rs:976,
/// tasks/mod.rs:755-982: a finishing turn takes no more words, and a new one does not wait for its end).
#[tokio::test]
async fn the_end_of_the_turn_before_is_not_the_end_of_the_next() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Run the tests")).await;
    b.says("turn/started", json!({ "turn": { "id": "tu-1" } })).await;
    b.voice("itemAdded", ask("And now assemble the release")).await;
    b.says("turn/started", json!({ "turn": { "id": "tu-2" } })).await;
    b.says("turn/completed", json!({ "turn": { "id": "tu-1", "status": "completed" } })).await;
    b.says("item/started", json!({ "item": { "id": "c1", "type": "commandExecution", "command": "make", "cwd": "/w" } })).await;
    assert_eq!((b.s.status(), b.s.codex.lock().unwrap().turn_id.clone()), (Status::Working, Some("tu-2".into())));
}

/// A long phrase is in the journal whole.
#[tokio::test]
async fn a_long_phrase_is_kept_whole() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    let words: Vec<String> = (0..3000).map(|i| format!("word{i}")).collect();
    for w in &words { b.voice("transcript/delta", json!({ "role": "user", "delta": format!(" {w}") })).await; }
    b.voice("transcript/done", json!({ "role": "user", "text": words.join(" ") })).await;
    assert!(texts(&b, "voice_talk")[0].ends_with("word2999"));
}

/// A process that died in the middle of a turn leaves no turn behind it: a request aloud to the next process begins one.
#[tokio::test]
async fn a_turn_of_a_process_that_is_gone_is_nobodys() {
    let mut b = chat().await;
    b.types("Assemble the release", "tu-1").await;
    b.s.stop().unwrap();
    assert!(b.s.wait_exit(Duration::from_secs(5)).await);
    b.s.raise().await.unwrap();
    let mut cat = b.s.capture_input().await;
    b.engine = BufReader::new(cat.stdout.take().unwrap()).lines();
    b._cat = cat;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Run the tests")).await;
    assert_eq!((b.s.status(), b.s.owed()), (Status::Working, 1));
}

/// After the talk is over by itself the engine's session, which has not been told so, begins no turns by a mode that is no more.
#[tokio::test]
async fn the_session_before_a_failed_start_is_not_left_open() {
    let mut b = chat().await;
    let (tx, mut rx) = b.talks().await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost" } })).await;
    b.page(&tx, json!({ "do": "line", "dial": 2, "line": { "event": "offer", "sdp": "offer 2" } })).await;
    b.takes("thread/realtime/start").await;
    // (core realtime_conversation.rs:1411-1423: a start that fails while it is prepared leaves the session before it alone)
    let why = "realtime credentials and transport must share the application network policy";
    b.voice("error", json!({ "message": why })).await;
    assert_eq!(until(&mut rx, |v| v["phase"] == "idle").await["end"]["cause"], why, "why it did not begin, not that the time is out");
    let next = tokio::time::timeout(Duration::from_millis(300), b.engine.next_line()).await;
    assert!(next.is_ok(), "the session before is left open in the engine, and nobody has it");
}

/// A piece of no words is nobody's speech: the state stays.
#[tokio::test]
async fn an_empty_piece_is_no_speech() {
    let mut b = chat().await;
    let (_tx, mut rx) = b.talks().await;
    drained(&mut rx);
    let empties = || async { for _ in 0..12 { b.voice("transcript/delta", json!({ "role": "assistant", "delta": " " })).await; tokio::time::sleep(Duration::from_millis(40)).await; } };
    empties().await;
    assert_eq!(states(&mut rx), Vec::<String>::new());
    b.voice("transcript/delta", json!({ "role": "assistant", "delta": " Yes" })).await;
    empties().await;
    assert_eq!(states(&mut rx), ["speaking", "listening"], "nor does it go on with them");
}

/// … the other way round: the terminal is asked for while the process is starting for a talk — it waits for the start (as for Claude
/// Code, whose start is `changing`), and does not take the chat for one without a process.
#[tokio::test]
async fn the_terminal_waits_for_the_start() {
    let b = chat().await;
    b.s.stop().unwrap();
    assert!(b.s.wait_exit(Duration::from_secs(5)).await);
    b.s.set_stand_in(Some(("sleep 60", 300)));
    let (tx, _rx) = mpsc::unbounded_channel();
    let (s, t) = (b.s.clone(), tx.clone());
    let begun = tokio::spawn(async move { start(&s, "phone", t, false, false, nowhere(), &no_terminal()).await });
    tokio::time::sleep(Duration::from_millis(80)).await;
    let opening = super::super::terminal(&b.s).await;
    let seen = b.s.alive();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let after = b.s.alive();
    drop(opening);
    begun.abort();
    assert_eq!((seen, after), (true, true), "the terminal opens as for a chat without a process, and the process appears beside it");
}

// ---- what is said aloud, and what is left behind

async fn message(b: &Bench, thread: &str, phase: Option<&str>, text: &str) {
    b.s.codex_on_message(json!({ "method": "item/completed", "params": { "threadId": thread, "item": { "id": format!("m-{text}"), "type": "agentMessage", "phase": phase, "text": text } } })).await;
}
async fn turn(b: &Bench, thread: &str, what: &str, id: &str, status: &str) {
    b.s.codex_on_message(json!({ "method": format!("turn/{what}"), "params": { "threadId": thread, "turn": { "id": id, "status": status } } })).await;
}
/// Everything the voice is given to say within a while; nothing else may be asked of the engine.
async fn all_spoken(b: &mut Bench) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(l) = tokio::time::timeout(Duration::from_millis(150), b.engine.next_line()).await {
        let q: Value = serde_json::from_str(&l.unwrap().unwrap()).unwrap();
        b.s.codex_on_message(json!({ "id": q["id"], "result": {} })).await;
        out.push(match q["method"].as_str() { Some("thread/realtime/appendSpeech") => q["params"]["text"].as_str().unwrap().to_string(), m => format!("<{}>", m.unwrap_or("?")) });
    }
    out
}

/// Two things asked aloud one after the other, the second at the very end of the first turn (the events of
/// `the_end_of_the_turn_before_is_not_the_end_of_the_next`): both are answered.
#[tokio::test]
async fn both_turns_asked_aloud_are_answered() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Run the tests")).await;
    turn(&b, "th-1", "started", "tu-1", "inProgress").await;
    message(&b, "th-1", Some("final_answer"), "The tests passed.").await;
    b.voice("itemAdded", ask("And now assemble the release")).await;
    turn(&b, "th-1", "started", "tu-2", "inProgress").await;
    turn(&b, "th-1", "completed", "tu-1", "completed").await;
    message(&b, "th-1", Some("final_answer"), "The release is assembled.").await;
    turn(&b, "th-1", "completed", "tu-2", "completed").await;
    assert_eq!(all_spoken(&mut b).await, ["The tests passed.", "The release is assembled."]);
}
/// … the same when the first turn was of a typed message: its answer is for the screen, the asked one is said.
#[tokio::test]
async fn the_answer_of_a_typed_turn_is_not_said_for_the_asked_one() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.types("fix the README", "tu-1").await;
    message(&b, "th-1", Some("final_answer"), "The answer to what was typed.").await;
    b.voice("itemAdded", ask("Assemble the release")).await;
    turn(&b, "th-1", "started", "tu-2", "inProgress").await;
    turn(&b, "th-1", "completed", "tu-1", "completed").await;
    message(&b, "th-1", Some("final_answer"), "The release is assembled.").await;
    turn(&b, "th-1", "completed", "tu-2", "completed").await;
    assert_eq!(all_spoken(&mut b).await, ["The release is assembled."]);
}

/// The agent asks a helper: what the voice says is the agent's answer, not the helper's report.
#[tokio::test]
async fn a_helpers_words_are_not_the_answer() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Check the release")).await;
    turn(&b, "th-1", "started", "tu-1", "inProgress").await;
    turn(&b, "th-helper", "started", "he-1", "inProgress").await;
    message(&b, "th-helper", Some("final_answer"), "Raw report of the helper.").await;
    turn(&b, "th-helper", "completed", "he-1", "completed").await;
    message(&b, "th-1", Some("final_answer"), "The release is in order.").await;
    turn(&b, "th-1", "completed", "tu-1", "completed").await;
    assert_eq!(all_spoken(&mut b).await, ["The release is in order."]);
}

/// A request the engine dropped leaves nothing behind: what is typed after it is answered on the screen.
#[tokio::test]
async fn a_dropped_request_does_not_make_the_next_answer_aloud() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Try once more")).await;
    tokio::time::sleep(Duration::from_millis(TURN_MS * 2)).await;
    assert_eq!(b.s.status(), Status::Idle);
    b.types("fix the README", "tu-1").await;
    message(&b, "th-1", Some("final_answer"), "The answer to what was typed.").await;
    turn(&b, "th-1", "completed", "tu-1", "completed").await;
    assert_eq!(all_spoken(&mut b).await, Vec::<String>::new());
}

/// Two commands wait for the owner's decision at once: it is said once.
#[tokio::test]
async fn two_decisions_waited_for_are_one_word() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Clean the directory")).await;
    turn(&b, "th-1", "started", "tu-1", "inProgress").await;
    for id in [7, 8] { b.s.codex_on_message(json!({ "id": id, "method": "item/commandExecution/requestApproval", "params": { "command": format!("rm {id}") } })).await; }
    assert_eq!(all_spoken(&mut b).await, [NEEDS_APPROVAL]);
}

/// Of a turn the owner stopped nothing is said — with a model that names no phases too (`phase: null`).
#[tokio::test]
async fn nothing_is_said_of_a_stopped_turn() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Assemble the release")).await;
    turn(&b, "th-1", "started", "tu-1", "inProgress").await;
    message(&b, "th-1", None, "I will look now what is in the directory.").await;
    turn(&b, "th-1", "completed", "tu-1", "interrupted").await;
    assert_eq!(all_spoken(&mut b).await, Vec::<String>::new());
}

/// An answer given in parts (protocol/src/models.rs:1059 `PartialAnswer`, core/tests/suite/scenarios_partial_answers.rs) is said whole.
#[tokio::test]
async fn an_answer_in_parts_is_said_whole() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Give me both results")).await;
    turn(&b, "th-1", "started", "tu-1", "inProgress").await;
    message(&b, "th-1", Some("partial_answer"), "The first result is ready.").await;
    message(&b, "th-1", Some("commentary"), "Checking the second one.").await;
    message(&b, "th-1", Some("final_answer"), "The second result is ready.").await;
    turn(&b, "th-1", "completed", "tu-1", "completed").await;
    let said = all_spoken(&mut b).await.join(" ");
    assert!(said.contains("The first result is ready.") && said.contains("The second result is ready."), "{said}");
}

/// The end is asked for: nothing is given to a voice that is going (core realtime_conversation.rs:2224-2239: "conversation is not
/// running", an error of the thread — it marks the turn that runs as failed, app-server bespoke_event_handling.rs:1059, 1582).
#[tokio::test]
async fn nothing_is_said_after_the_end_is_asked_for() {
    let mut b = chat().await;
    let (tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Clean the directory")).await;
    turn(&b, "th-1", "started", "tu-1", "inProgress").await;
    b.page(&tx, json!({ "do": "hang_up" })).await;
    b.s.codex_on_message(json!({ "id": 7, "method": "item/commandExecution/requestApproval", "params": { "command": "rm -r x" } })).await;
    assert_eq!(all_spoken(&mut b).await, ["<thread/realtime/stop>"]);
}

/// The page that sent a message went away before Codex answered `turn/start`: nothing of it is left for the turns after (session.rs
/// `prompt_as`: the request's future is dropped with its client).
#[tokio::test]
async fn a_message_whose_client_went_away() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    let s = b.s.clone();
    let typed = tokio::spawn(async move { s.prompt(json!("typed")).await });
    assert_eq!(b.told().await["method"], "turn/start");
    typed.abort();
    let _ = typed.await;
    turn(&b, "th-1", "started", "tu-1", "inProgress").await;
    message(&b, "th-1", Some("final_answer"), "The answer to what was typed.").await;
    turn(&b, "th-1", "completed", "tu-1", "completed").await;
    // a request aloud, stopped before the agent has said a word
    b.voice("itemAdded", ask("Assemble the release")).await;
    let at_once = b.s.status();
    turn(&b, "th-1", "started", "tu-2", "inProgress").await;
    turn(&b, "th-1", "completed", "tu-2", "interrupted").await;
    assert_eq!((at_once, all_spoken(&mut b).await, b.feed(&["result"])[1]["text"].as_str()), (Status::Working, Vec::new(), Some("")));
}

/// A start that failed while a session lived, and the owner hung up before that was seen (`ERROR_MS`): the next talk begins.
#[tokio::test]
async fn the_talk_after_a_failed_start() {
    let mut b = chat().await;
    let (tx, mut rx) = b.talks().await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost" } })).await;
    b.page(&tx, json!({ "do": "line", "dial": 2, "line": { "event": "offer", "sdp": "offer 2" } })).await;
    b.takes("thread/realtime/start").await;
    b.voice("error", json!({ "message": "realtime credentials and transport must share the application network policy" })).await;
    b.page(&tx, json!({ "do": "hang_up" })).await;
    assert_eq!(b.told().await["method"], "thread/realtime/stop");
    b.voice("closed", json!({ "reason": "requested" })).await;
    until(&mut rx, |v| v["phase"] == "idle").await;
    // a new talk
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (s, t) = (b.s.clone(), tx.clone());
    let begun = tokio::spawn(async move { start(&s, "phone", t, false, false, nowhere(), &no_terminal()).await });
    b.takes("thread/settings/update").await;
    begun.await.unwrap().unwrap();
    until(&mut rx, |v| v["ev"] == "sound").await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "offer", "sdp": "offer" } })).await;
    b.takes("thread/realtime/start").await;
    b.voice("started", json!({ "version": "v3" })).await;
    b.voice("sdp", json!({ "sdp": "answer" })).await;
    assert!(drained(&mut rx).iter().any(|v| v["line"]["op"] == "answer"), "the page is never given its answer: {:?}", { let c = b.s.call.lock().unwrap(); (c.codex.starts.clone(), c.codex.live) });
}

/// The answer to a change of the settings does not come (120 s, or the request is lost): what the thread goes by is not known, and it
/// is not left at that — the old ones are asked for again, or the talk is over.
#[tokio::test]
async fn a_change_nobody_answered() {
    let mut b = chat().await;
    b.s.meta.lock().unwrap().permission_mode = Some("plan".into());
    let (_tx, mut rx) = b.talks().await;
    let s = b.s.clone();
    let set = tokio::spawn(async move { s.set_permission_mode("bypassPermissions").await });
    let q = b.told().await;
    b.s.ctrl_forget(&q["id"].to_string());
    let said = set.await.unwrap().unwrap_err().to_string();
    let next = tokio::time::timeout(Duration::from_millis(300), b.engine.next_line()).await;
    assert!(next.is_ok(), "the owner is told “{said}”, and the thread may have them");
    // … and an engine that says nothing to that either does not hold the page
    assert_eq!(until(&mut rx, |v| v["phase"] == "idle").await["end"], json!({ "cause": "hung_up", "normal": true }));
}

/// A message typed at the very end of a turn asked aloud: Codex names its turn while the one before it is still open. Its answer is for the
/// screen, the asked one is said.
#[tokio::test]
async fn a_turn_named_before_it_begins_is_of_the_typed_message() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Run the tests")).await;
    turn(&b, "th-1", "started", "tu-1", "inProgress").await;
    message(&b, "th-1", Some("final_answer"), "The tests passed.").await;
    b.types("fix the README", "tu-2").await;
    turn(&b, "th-1", "completed", "tu-1", "completed").await;
    message(&b, "th-1", Some("final_answer"), "The README is fixed.").await;
    turn(&b, "th-1", "completed", "tu-2", "completed").await;
    assert_eq!(all_spoken(&mut b).await, ["The tests passed."]);
}

/// The end of the turn before, told late, does not make a new request of the one the voice hands over again.
#[tokio::test]
async fn a_request_handed_over_again_after_the_end_of_the_turn_before() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("itemAdded", ask("Run the tests")).await;
    turn(&b, "th-1", "started", "tu-1", "inProgress").await;
    b.voice("itemAdded", ask("Assemble the release")).await;
    turn(&b, "th-1", "started", "tu-2", "inProgress").await;
    turn(&b, "th-1", "completed", "tu-1", "completed").await;
    b.voice("itemAdded", ask("Assemble the release")).await;
    assert_eq!(texts(&b, "user"), ["Run the tests", "Assemble the release"]);
}

/// Two things asked aloud into the turn of a typed message, the second at its very end: they begin a turn of their own, and the typed one is
/// answered on the screen alone.
#[tokio::test]
async fn two_requests_into_a_typed_turn_at_its_end() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.types("fix the README", "tu-1").await;
    message(&b, "th-1", Some("final_answer"), "The README is fixed.").await;
    b.voice("itemAdded", ask("Assemble the release")).await;
    b.voice("itemAdded", ask("And run the tests")).await;
    turn(&b, "th-1", "started", "tu-2", "inProgress").await;
    turn(&b, "th-1", "completed", "tu-1", "completed").await;
    message(&b, "th-1", Some("final_answer"), "The release is assembled, the tests passed.").await;
    turn(&b, "th-1", "completed", "tu-2", "completed").await;
    assert_eq!(all_spoken(&mut b).await, ["The release is assembled, the tests passed."]);
}

/// The end is asked of a call that is over by then — Codex has closed it in the same moment —: nothing is written into the app-server, which has no word of Claude Code's.
#[tokio::test]
async fn the_end_of_a_call_that_is_over_is_asked_of_nobody() {
    let mut b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.voice("closed", json!({ "reason": "error" })).await;
    assert!(b.s.info().voice_call.is_none());
    super::super::hang_up(&b.s, 1).await;
    b.silent().await;
}

/// What he has heard he has read (heard.rs), by Codex's own voice: the answer to what was asked aloud, once it was said; not one to what was typed, nor one that
/// was said into a connection that is gone — it is not said again —, nor one another has taken the place of while there was none.
#[tokio::test]
async fn he_has_heard_what_codex_has_said() {
    let mut b = chat().await;
    let (tx, mut rx) = b.talks().await;
    let heard = |b: &Bench| b.s.info().heard.map(|h| (h["first"].as_u64().unwrap(), h["n"].as_u64().unwrap()));
    async fn says(b: &Bench, who: &str, text: &str) { for what in ["transcript/delta", "transcript/done"] { b.voice(what, json!({ "role": who, if what.ends_with("done") { "text" } else { "delta" }: format!(" {text}") })).await; } }
    async fn turn(b: &Bench, id: &str, text: &str) {
        b.says("turn/started", json!({ "turn": { "id": id } })).await;
        b.says("item/completed", json!({ "item": { "id": format!("m-{id}"), "type": "agentMessage", "text": text } })).await;
        b.says("turn/completed", json!({ "turn": { "id": id, "status": "completed" } })).await;
    }
    b.voice("itemAdded", ask("How many files?")).await;
    turn(&b, "tu-1", "Three files.").await;
    assert_eq!(b.spoken().await, "Three files.");
    says(&b, "assistant", "There are three of them.").await;
    assert_eq!((b.s.info().answers.n, heard(&b)), (1, None));
    says(&b, "user", "Uh-huh.").await;
    assert_eq!(heard(&b), Some((1, 1)));
    // typed
    b.types("what colour is the sky?", "tu-2").await;
    b.says("item/completed", json!({ "item": { "id": "m2", "type": "agentMessage", "text": "Blue." } })).await;
    b.says("turn/completed", json!({ "turn": { "id": "tu-2" } })).await;
    says(&b, "assistant", "Listening.").await;
    says(&b, "user", "Nothing.").await;
    assert_eq!((b.s.info().answers.n, heard(&b)), (2, Some((1, 1))));
    // said, and the sound was gone
    b.voice("itemAdded", ask("And folders?")).await;
    turn(&b, "tu-3", "Two folders.").await;
    assert_eq!(b.spoken().await, "Two folders.");
    says(&b, "assistant", "There are two folders.").await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost" } })).await;
    // … and two more come while there is none: the last one is said over the next
    for (q, id, text) in [("And links?", "tu-4", "One."), ("And sockets?", "tu-5", "None.")] { b.voice("itemAdded", ask(q)).await; turn(&b, id, text).await; }
    b.connects(&tx, &mut rx, 2).await;
    assert_eq!(b.spoken().await, "None.");
    says(&b, "user", "Hello?").await;
    assert_eq!((b.s.info().answers.n, heard(&b)), (5, Some((1, 1))));
    says(&b, "assistant", "There are no sockets.").await;
    says(&b, "user", "Clear.").await;
    assert_eq!(heard(&b), Some((5, 5)));
}
