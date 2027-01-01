//! The turns of a Codex chat as the app-server tells of them, with nobody talking: helpers under threads of their own, a turn begun while the
//! one before it is finishing, what the thread was given and is to be told.
use crate::session::{CreateOpts, Manager, Session, Status};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};

#[path = "codex_model.rs"]
mod model;

/// The mark of a bot's conversation or worker.
fn tag(kind: &str) -> Option<crate::bots::BotTag> { Some(crate::bots::BotTag { id: "a1b2c3d4e5f6".into(), kind: kind.into(), by: (kind == "worker").then(|| "c0000000-0000-4000-8000-0000000000c1".to_string()), task: None, entry: None, asked: false }) }

struct Bench { s: Arc<Session>, dir: std::path::PathBuf, lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>, _cat: tokio::process::Child }
impl Drop for Bench { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); } }

async fn chat() -> Bench {
    let dir = std::env::temp_dir().join(format!("vo-{}", uuid::Uuid::new_v4()));
    let m = Manager::open(dir.join("sessions")).unwrap();
    m.set_stand_in(Some(("sleep 60", 0)));
    let s = m.create(CreateOpts { agent: Some("codex".into()), cwd: Some(dir.to_string_lossy().into_owned()), ..Default::default() }).await.unwrap();
    let mut cat = s.capture_input().await;
    s.set_codex_ids(Some("th-1"), None);
    let lines = BufReader::new(cat.stdout.take().unwrap()).lines();
    Bench { s, dir, lines, _cat: cat }
}
impl Bench {
    /// The next process of the chat, its input the test's.
    async fn again(&mut self) {
        self.s.raise().await.unwrap();
        let mut cat = self.s.capture_input().await;
        self.lines = BufReader::new(cat.stdout.take().unwrap()).lines();
        self._cat = cat;
    }
    async fn asked(&mut self) -> Value { let l = tokio::time::timeout(Duration::from_secs(3), self.lines.next_line()).await.expect("the engine is asked something").unwrap().unwrap(); serde_json::from_str(&l).unwrap() }
    async fn silent(&mut self) -> bool { tokio::time::timeout(Duration::from_millis(250), self.lines.next_line()).await.is_err() }
    async fn says(&self, thread: &str, method: &str, mut p: Value) { p["threadId"] = json!(thread); self.s.codex_on_message(json!({ "method": method, "params": p })).await; }
    /// A typed message on its way: its request, with no answer yet.
    async fn sends(&mut self, text: &str) -> (tokio::task::JoinHandle<anyhow::Result<Value>>, Value) {
        let (s, t) = (self.s.clone(), text.to_string());
        let sent = tokio::spawn(async move { s.prompt(json!(t)).await });
        let q = self.asked().await;
        assert_eq!(q["method"], "turn/start", "{q}");
        (sent, q)
    }
    async fn turn(&self, thread: &str, what: &str, id: &str, status: &str) { self.says(thread, &format!("turn/{what}"), json!({ "turn": { "id": id, "status": status } })).await; }
    /// A helper asks for the owner's decision: the key of its request.
    async fn helper_asks(&self) -> String {
        self.s.codex_on_message(json!({ "id": 77, "method": "item/commandExecution/requestApproval", "params": { "threadId": "th-helper", "turnId": "he-1", "command": "make" } })).await;
        self.s.pending()[0].request_id.clone()
    }
    async fn decides(&self, key: &str) { self.s.answer(key, "allow", None, None, None, false, None, None).await.unwrap(); }
    /// A typed message whose turn is `turn`: asked, answered, begun.
    async fn types(&mut self, text: &str, turn: &str) -> Value {
        let (sent, q) = self.sends(text).await;
        self.s.codex_on_message(json!({ "id": q["id"], "result": { "turn": { "id": turn } } })).await;
        sent.await.unwrap().unwrap();
        self.says("th-1", "turn/started", json!({ "turn": { "id": turn } })).await;
        q["params"].clone()
    }
    async fn message(&self, thread: &str, text: &str) { self.says(thread, "item/completed", json!({ "item": { "id": format!("m-{text}"), "type": "agentMessage", "phase": "final_answer", "text": text } })).await; }
    fn results(&self) -> Vec<Value> { self.s.events_since(0, 10_000).into_iter().filter(|e| e["kind"] == "result").collect() }
}

/// The agent hands work to a helper and ends its own turn; the helper works on (Codex tells the client of its turns under another
/// `threadId`: app-server/tests/suite/v2/thread_unsubscribe.rs:741-757). The chat's turn is over, with the agent's words.
#[tokio::test]
async fn the_chats_turn_ends_though_a_helper_works_on() {
    let mut b = chat().await;
    b.types("Assemble the release", "tu-1").await;
    b.says("th-helper", "turn/started", json!({ "turn": { "id": "he-1" } })).await;
    b.message("th-1", "A helper runs the build, my part is done.").await;
    b.says("th-1", "turn/completed", json!({ "turn": { "id": "tu-1", "status": "completed" } })).await;
    assert_eq!((b.s.status(), b.results()[0]["text"].as_str()), (Status::Idle, Some("A helper runs the build, my part is done.")));
}
/// … and what waits in the queue goes after it.
#[tokio::test]
async fn the_queue_goes_after_the_chats_turn() {
    let mut b = chat().await;
    b.types("Assemble the release", "tu-1").await;
    b.says("th-helper", "turn/started", json!({ "turn": { "id": "he-1" } })).await;
    b.message("th-1", "Done.").await;
    b.s.queue_push(json!("and one more"));
    b.says("th-1", "turn/completed", json!({ "turn": { "id": "tu-1", "status": "completed" } })).await;
    assert!(!b.silent().await, "the owner's next message waits for the helper");
}

/// What a bot's turn with two helpers spent is counted whole.
#[tokio::test]
async fn the_tokens_of_a_turn_with_two_helpers() {
    let b = chat().await;
    b.s.meta.lock().unwrap().bot = tag("chat");
    let mut total = std::collections::HashMap::new();
    let mut report = |thread: &'static str, n: u64| { let t = total.entry(thread).or_insert(0u64); *t += n; json!({ "tokenUsage": { "total": { "inputTokens": *t, "cachedInputTokens": 0, "outputTokens": 0 }, "last": { "inputTokens": n, "cachedInputTokens": 0, "outputTokens": 0 } } }) };
    b.s.set_status(Status::Working);
    b.says("th-1", "turn/started", json!({ "turn": { "id": "tu-1" } })).await;
    b.says("th-1", "thread/tokenUsage/updated", report("th-1", 100_000)).await;
    for h in ["he-1", "he-2"] { b.says(if h == "he-1" { "th-h1" } else { "th-h2" }, "turn/started", json!({ "turn": { "id": h } })).await; }
    b.says("th-h1", "thread/tokenUsage/updated", report("th-h1", 10_000)).await;
    b.says("th-h2", "thread/tokenUsage/updated", report("th-h2", 10_000)).await;
    b.says("th-h1", "turn/completed", json!({ "turn": { "id": "he-1" } })).await;
    b.says("th-h2", "turn/completed", json!({ "turn": { "id": "he-2" } })).await;
    b.says("th-1", "turn/completed", json!({ "turn": { "id": "tu-1" } })).await;
    let spent: u64 = b.results().iter().map(|r| r["usage_turn"]["input_tokens"].as_u64().unwrap()).sum();
    assert_eq!(spent, 120_000);
    let _ = b.lines;
}

/// A message typed while the turn before it is finishing begins a turn of its own; the end of the one before, told after that, is not
/// its end (the answer to `turn/start` comes first here).
#[tokio::test]
async fn the_end_of_the_turn_before_a_typed_one() {
    let mut b = chat().await;
    b.types("first", "tu-1").await;
    b.message("th-1", "Done.").await;
    b.types("second", "tu-2").await;
    b.says("th-1", "turn/completed", json!({ "turn": { "id": "tu-1", "status": "completed" } })).await;
    assert_eq!(b.s.status(), Status::Working, "the second turn goes on");
}

/// "Fast" is switched off while the chat has no process: its thread, which keeps the tier it was given (app-server
/// thread_processor.rs:4274-4360: a resumed thread restores it), is told so with the next message.
#[tokio::test]
async fn the_tier_switched_off_while_the_chat_was_stopped() {
    let mut b = chat().await;
    b.s.set_tier(Some("priority".into())).await.unwrap();
    assert_eq!(b.types("quickly", "tu-1").await["serviceTier"], "priority");
    b.says("th-1", "turn/completed", json!({ "turn": { "id": "tu-1" } })).await;
    b.s.stop().unwrap();
    assert!(b.s.wait_exit(Duration::from_secs(5)).await);
    b.s.set_tier(None).await.unwrap();
    b.again().await;
    let p = b.types("as usual", "tu-2").await;
    assert_eq!(p.get("serviceTier"), Some(&Value::Null), "the thread goes on in the fast mode");
}

/// The engine does not read its input this moment: a message waits for it, a change of the mode is the record's alone and does not.
#[tokio::test]
async fn a_change_of_the_mode_does_not_wait_for_the_engine() {
    let b = chat().await;
    let held = b.s.hold_input().await;
    let s = b.s.clone();
    let sent = tokio::spawn(async move { s.prompt(json!("hello")).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    b.s.set_status(Status::Working);
    let s = b.s.clone();
    let content = json!([{ "type": "text", "text": "in the line at the input" }]);
    let second = tokio::spawn(async move { s.codex_prompt(&content).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let done = tokio::time::timeout(Duration::from_millis(500), b.s.set_permission_mode("plan")).await;
    drop(held);
    sent.abort(); second.abort();
    assert!(done.is_ok(), "the change waits for the engine's input");
}

/// A bot's worker on Codex hands a part to a helper and ends its turn: its bot hears that it is done, in its own words.
#[tokio::test]
async fn a_bots_worker_that_has_a_helper() {
    let mut b = chat().await;
    b.s.meta.lock().unwrap().bot = tag("worker");
    b.s.set_status(Status::Working);
    b.says("th-1", "turn/started", json!({ "turn": { "id": "tu-1" } })).await;
    b.says("th-helper", "turn/started", json!({ "turn": { "id": "he-1" } })).await;
    b.message("th-1", "The release is built.").await;
    b.says("th-1", "turn/completed", json!({ "turn": { "id": "tu-1", "status": "completed" } })).await;
    let told: Vec<String> = crate::bots::sent_of(&b.s.id()).iter().map(|s| s.text.clone()).collect();
    b.message("th-helper", "Raw report of the helper.").await;
    b.says("th-helper", "turn/completed", json!({ "turn": { "id": "he-1", "status": "completed" } })).await;
    let after: Vec<String> = crate::bots::sent_of(&b.s.id()).iter().map(|s| s.text.clone()).collect();
    let _ = &mut b.lines;
    assert_eq!(told, ["The release is built."]);
    assert_eq!(after, told, "the end of the helper's turn is no end of its own");
}

/// The agent goes on after its helper has done its part: the chat is at work, and nothing is over.
#[tokio::test]
async fn the_end_of_a_helper_is_not_the_end_of_the_turn() {
    let mut b = chat().await;
    b.types("Assemble the release", "tu-1").await;
    b.says("th-helper", "turn/started", json!({ "turn": { "id": "he-1" } })).await;
    b.message("th-helper", "The helper's report.").await;
    b.says("th-helper", "turn/completed", json!({ "turn": { "id": "he-1", "status": "completed" } })).await;
    assert_eq!((b.s.status(), b.results().len()), (Status::Working, 0));
    let s = b.s.clone();
    let stop = tokio::spawn(async move { s.interrupt().await });
    let q = b.asked().await;
    assert_eq!((q["method"].as_str(), q["params"]["turnId"].as_str()), (Some("turn/interrupt"), Some("tu-1")), "“Stop” is for the chat's own turn");
    b.s.codex_on_message(json!({ "id": q["id"], "result": {} })).await;
    stop.await.unwrap().unwrap();
    b.says("th-1", "turn/completed", json!({ "turn": { "id": "tu-1", "status": "interrupted" } })).await;
    assert_eq!((b.s.status(), b.results()[0]["text"].as_str()), (Status::Idle, Some("")), "nor are the helper's words the answer");
}

/// The answer to `turn/start` read after the turn is over (a short one) does not open it again.
#[tokio::test]
async fn a_late_answer_does_not_open_the_turn_again() {
    let mut b = chat().await;
    let s = b.s.clone();
    let sent = tokio::spawn(async move { s.prompt(json!("hello")).await });
    let q = b.asked().await;
    b.says("th-1", "turn/started", json!({ "turn": { "id": "tu-1" } })).await;
    b.message("th-1", "Hello!").await;
    b.says("th-1", "turn/completed", json!({ "turn": { "id": "tu-1", "status": "completed" } })).await;
    b.s.codex_on_message(json!({ "id": q["id"], "result": { "turn": { "id": "tu-1" } } })).await;
    sent.await.unwrap().unwrap();
    assert!(b.s.codex.lock().unwrap().turn_id.is_none());
}

/// A helper that has outlived the chat's turn asks for a decision, and gets it: no turn of the chat runs, so none will end — the chat is at rest
/// again at once, not "at work" for good, what waited in its queue goes, and no answer is told to be ready.
#[tokio::test]
async fn a_helper_asks_after_the_chats_turn() {
    let mut b = chat().await;
    b.types("Assemble the release", "tu-1").await;
    b.turn("th-helper", "started", "he-1", "inProgress").await;
    b.message("th-1", "A helper runs the build.").await;
    b.turn("th-1", "completed", "tu-1", "completed").await;
    let ends = b.s.turn_ends();
    let key = b.helper_asks().await;
    assert_eq!(b.s.status(), Status::Waiting);
    b.decides(&key).await;
    assert_eq!(b.asked().await["result"]["decision"], "accept");
    assert_eq!((b.s.status(), b.s.turn_ends()), (Status::Idle, ends));
    let key = b.helper_asks().await;
    b.s.queue_push(json!("and one more"));
    b.decides(&key).await;
    assert_eq!(b.asked().await["result"]["decision"], "accept");
    assert_eq!((b.asked().await["method"].as_str(), b.s.queue_len()), (Some("turn/start"), 0), "the owner's next message waits for ever");
}
/// … and one whose request is still open when the chat's turn ends holds the queue until it is decided, not longer.
#[tokio::test]
async fn a_helper_waits_when_the_chats_turn_ends() {
    let mut b = chat().await;
    b.types("Assemble the release", "tu-1").await;
    b.turn("th-helper", "started", "he-1", "inProgress").await;
    let key = b.helper_asks().await;
    b.s.queue_push(json!("and one more"));
    b.turn("th-1", "completed", "tu-1", "completed").await;
    assert!(b.silent().await, "a question to the owner holds the queue");
    b.decides(&key).await;
    assert_eq!(b.asked().await["result"]["decision"], "accept");
    assert_eq!((b.asked().await["method"].as_str(), b.s.queue_len()), (Some("turn/start"), 0));
}
/// … while the chat's own turn goes on after a decision, whoever asked.
#[tokio::test]
async fn a_helper_asks_in_the_chats_turn() {
    let mut b = chat().await;
    b.types("Assemble the release", "tu-1").await;
    b.turn("th-helper", "started", "he-1", "inProgress").await;
    let key = b.helper_asks().await;
    b.decides(&key).await;
    assert_eq!(b.s.status(), Status::Working);
    let _ = &mut b.lines;
}

/// A message typed at the very end of a turn begins the next one; stopped before a word, that one has no words — not those of the turn before.
#[tokio::test]
async fn a_turn_without_words_has_none() {
    let mut b = chat().await;
    b.types("first", "tu-1").await;
    b.message("th-1", "Done: the first one is made.").await;
    let (sent, q) = b.sends("second").await;
    b.turn("th-1", "completed", "tu-1", "completed").await;
    b.s.codex_on_message(json!({ "id": q["id"], "result": { "turn": { "id": "tu-2" } } })).await;
    sent.await.unwrap().unwrap();
    b.turn("th-1", "started", "tu-2", "inProgress").await;
    b.turn("th-1", "completed", "tu-2", "interrupted").await;
    assert_eq!(b.results().iter().map(|r| r["text"].as_str().unwrap()).collect::<Vec<_>>(), ["Done: the first one is made.", ""]);
}

/// The process dies while one turn is finishing and the next has begun: what both have spent comes with the turn after.
#[tokio::test]
async fn the_tokens_of_turns_cut_by_the_end_of_the_process() {
    let mut b = chat().await;
    let report = |total: u64, last: u64| json!({ "tokenUsage": { "total": { "inputTokens": total, "cachedInputTokens": 0, "outputTokens": 0 }, "last": { "inputTokens": last, "cachedInputTokens": 0, "outputTokens": 0 } } });
    b.types("first", "tu-1").await;
    b.says("th-1", "thread/tokenUsage/updated", report(100_000, 100_000)).await;
    b.types("second", "tu-2").await;
    b.says("th-1", "thread/tokenUsage/updated", report(110_000, 10_000)).await;
    b.s.stop().unwrap();
    assert!(b.s.wait_exit(Duration::from_secs(5)).await);
    b.again().await;
    b.types("third", "tu-3").await;
    b.says("th-1", "thread/tokenUsage/updated", report(115_000, 5_000)).await;
    b.s.meta.lock().unwrap().bot = tag("chat");
    b.turn("th-1", "completed", "tu-3", "completed").await;
    assert_eq!(b.results()[0]["usage_turn"]["input_tokens"], 115_000);
}

/// The end of a turn told after the next one has begun: the chat stays at work, and the answer is counted — who waits for it is told of it.
#[tokio::test]
async fn an_end_told_late_is_counted() {
    let mut b = chat().await;
    b.types("first", "tu-1").await;
    b.message("th-1", "Done.").await;
    b.types("second", "tu-2").await;
    let (loud, read) = (b.s.info().loud_ends, b.s.info().answers.n);
    b.turn("th-1", "completed", "tu-1", "completed").await;
    assert_eq!((b.s.status(), b.s.info().loud_ends, b.s.info().last_text.as_deref(), b.s.info().answers.n), (Status::Working, loud + 1, Some("Done."), read + 1));
    b.turn("th-1", "completed", "tu-2", "completed").await;
    assert_eq!((b.s.status(), b.s.info().loud_ends, b.s.info().answers.n), (Status::Idle, loud + 2, read + 2));
}

/// A bot writes to its worker at the very end of the worker's turn: it hears what that turn came to, and the worker, whose queue is empty, is
/// not stopped in the middle of what it was written. After that one it is.
#[tokio::test]
async fn a_worker_written_to_at_the_end_of_its_turn() {
    let mut b = chat().await;
    b.types("build", "tu-1").await;
    b.message("th-1", "The release is built.").await;
    b.types("and test it", "tu-2").await;
    b.s.meta.lock().unwrap().bot = tag("worker");
    let told = |b: &Bench| crate::bots::sent_of(&b.s.id()).iter().map(|s| s.text.clone()).collect::<Vec<_>>();
    b.turn("th-1", "completed", "tu-1", "completed").await;
    assert_eq!(told(&b), ["The release is built."]);
    assert!(!b.s.stopping() && !b.s.wait_exit(Duration::from_millis(300)).await, "the worker is stopped in the middle of its turn");
    b.message("th-1", "The tests pass.").await;
    b.turn("th-1", "completed", "tu-2", "completed").await;
    assert_eq!(told(&b), ["The release is built.", "The tests pass."]);
    assert!(b.s.wait_exit(Duration::from_secs(5)).await, "a worker with nothing left to do");
}

/// The answer to a message taken into a turn comes when that turn is over already — "Stop" was quicker —, and the page that sent it has gone:
/// the turn is not opened again.
#[tokio::test]
async fn the_answer_to_a_message_of_a_stopped_turn() {
    let mut b = chat().await;
    b.types("first", "tu-1").await;
    let (sent, q) = b.sends("more").await;
    sent.abort();
    let _ = sent.await;
    b.turn("th-1", "completed", "tu-1", "interrupted").await;
    b.s.codex_on_message(json!({ "id": q["id"], "result": { "turn": { "id": "tu-1" } } })).await;
    assert_eq!((b.s.status(), b.s.codex.lock().unwrap().turn_id.clone()), (Status::Idle, None));
}

/// The end of a turn nobody has heard of leaves the chat in its own, with its own words.
#[tokio::test]
async fn the_end_of_a_turn_nobody_knows() {
    let mut b = chat().await;
    b.types("first", "tu-1").await;
    b.message("th-1", "Half of it is ready.").await;
    b.turn("th-1", "completed", "tu-0", "completed").await;
    assert_eq!(b.s.status(), Status::Working);
    b.message("th-1", "Done.").await;
    b.turn("th-1", "completed", "tu-1", "completed").await;
    assert_eq!((b.s.status(), b.results().iter().map(|r| r["text"].as_str().unwrap()).collect::<Vec<_>>()), (Status::Idle, vec!["", "Done."]));
}

/// A message nobody waits for the answer of any more goes with its process: the chat of the next one is not "about to begin a turn".
#[tokio::test]
async fn a_message_goes_with_its_process() {
    let mut b = chat().await;
    let (sent, _) = b.sends("first").await;
    sent.abort();
    let _ = sent.await;
    b.s.stop().unwrap();
    assert!(b.s.wait_exit(Duration::from_secs(5)).await);
    b.again().await;
    b.s.set_status(Status::Idle);
    let key = b.helper_asks().await;
    b.decides(&key).await;
    assert_eq!(b.s.status(), Status::Idle);
}

/// A turn of an event that ended quietly, its end told after the next one has begun: its result says so, the chat at work does not, and
/// nobody is told of an answer.
#[tokio::test]
async fn a_quiet_end_told_late() {
    let mut b = chat().await;
    let loud = b.s.info().loud_ends;
    for (n, turn) in [(1, "tu-1"), (2, "tu-2")] {
        let s = b.s.clone();
        let sent = tokio::spawn(async move { s.prompt_as(json!([{ "type": "text", "text": format!("event {n}") }]), json!({ "bot_event": { "type": "worker_done" } })).await });
        let q = b.asked().await;
        b.s.codex_on_message(json!({ "id": q["id"], "result": { "turn": { "id": turn } } })).await;
        sent.await.unwrap().unwrap();
        b.turn("th-1", "started", turn, "inProgress").await;
        if n == 1 { b.message("th-1", "NO_REPLY").await; }
    }
    b.turn("th-1", "completed", "tu-1", "completed").await;
    assert_eq!((b.results()[0]["quiet"].clone(), b.s.info().quiet, b.s.info().loud_ends, b.s.status(), b.s.info().answers.n), (json!(true), false, loud, Status::Working, 0));
}

/// A change of files is asked for with what it changes: Codex names the item alone, and what it is — the files, the lines — it has told of when the item began. The
/// card of the feed and the record that waits have both, the record within a limit (`cut` says when it is not all of it); of a change it never told of there is the
/// place alone, and that is said too. The next change is its own, not the one before.
#[tokio::test]
async fn a_change_of_files_is_asked_for_with_its_lines() {
    let mut b = chat().await;
    b.types("Fix it", "tu-1").await;
    let begins = |id: &str, changes: Value| json!({ "turnId": "tu-1", "item": { "id": id, "type": "fileChange", "status": "inProgress", "changes": changes } });
    let two = json!([{ "path": "/w/src/a.rs", "kind": { "type": "update", "move_path": null }, "diff": "@@ -1 +1 @@\n-let x = 1;\n+let x = 2;\n" }, { "path": "/w/notes.md", "kind": { "type": "add" }, "diff": "# Notes\none\n" }, { "path": "/w/old.md", "kind": { "type": "delete" }, "diff": "what was there\n" }]);
    let big = json!([{ "path": "/w/big.md", "kind": { "type": "add" }, "diff": "a row\n".repeat(3_000) }]);
    for (n, (item, changes, place, paths, lines, cut)) in [
        ("c1", Some(two), Value::Null, json!(["/w/src/a.rs", "/w/notes.md", "/w/old.md"]), "--- /w/src/a.rs\n@@ -1 +1 @@\n-let x = 1;\n+let x = 2;\n--- /w/notes.md\n+ # Notes\n+ one\n--- /w/old.md\n- what was there", false),
        ("c2", Some(big), Value::Null, json!(["/w/big.md"]), "--- /w/big.md\n+ a row\n+ a row\n", true),
        ("c3", None, json!("/w/src"), Value::Null, "", true),
    ].into_iter().enumerate() {
        if let Some(c) = changes { b.says("th-1", "item/started", begins(item, c)).await; }
        b.s.codex_on_message(json!({ "id": 80 + n, "method": "item/fileChange/requestApproval", "params": { "threadId": "th-1", "turnId": "tu-1", "itemId": item, "reason": "outside of the folder", "grantRoot": place } })).await;
        let r = serde_json::to_value(b.s.pending()).unwrap()[0].clone();
        let (fed, i) = (b.s.events_since(0, 10_000).into_iter().filter(|e| e["kind"] == "permission_request").next_back().unwrap(), r["input"].clone());
        let first = paths.get(0).cloned().unwrap_or(place);
        assert_eq!((i["file_path"].clone(), i["changes"].clone(), i["reason"].as_str(), r["cut"] == true), (first.clone(), paths.clone(), Some("outside of the folder"), cut), "{item}: {r:.400}");
        assert_eq!((fed["input"]["file_path"].clone(), fed["input"]["changes"].clone()), (first, paths), "{item}");
        let (kept, shown) = (i["diff"].as_str().unwrap_or(""), fed["input"]["diff"].as_str().unwrap_or(""));
        assert!(kept.starts_with(lines) && shown.starts_with(lines) && kept.len() < 10_000, "{item}: {kept:.300}");
        if !cut { assert_eq!((kept, shown), (lines, lines), "{item}"); }
        if item == "c2" { assert!(shown.lines().count() > 2 * kept.lines().count(), "the feed has more of it"); }
        b.decides(r["request_id"].as_str().unwrap()).await;
        assert_eq!(b.asked().await["result"]["decision"], "accept");
        b.says("th-1", "item/completed", begins(item, json!([]))).await;
    }
}
