//! What the owner waits for. The owner asks the bot for something, the bot gives the work to a worker or sets a wait and ends its turn; the end of that comes as an
//! event, and a turn an event begins may end quietly (bots.rs `QUIET_RULE`): one run in five did, though the owner waited for the result. The adapter knows who
//! asked, so it is the adapter that sees to it.
//!
//! A turn answers the owner when his message began it or came into it, or when the event of what he waits for did. What the bot hands out in such a turn he waits
//! for too: the worker is marked (`BotTag::asked`), the wait is (`Wait::asked`) — on the disk, over a restart of the adapter. The event of its end takes the mark
//! along (`bot_event.asked`: the words that stand for the bot's answer), says so to the bot (`LINE`), and the quiet mark that ends its turn is no quiet end: those
//! words are the text of the `result` (`unsaid: true`), of the record and of what the owner is told. No turn of a model is spent on it.
//!
//! The turn may end quietly all the same when the bot has handed the work on in it — to a worker, by a wait, by a question to the owner or a call to him: he waits
//! for what comes of that —, and when the bot has told him of that end already, in a turn in which it had read the worker. A turn that broke has told him nothing.
//! (In a room of the bots nobody's turn is the owner's in this sense: every answer there goes its own way, botroom.rs.)
use crate::bots::{one_line, Signal, What};
use crate::session::{Manager, Session, Status};
use serde_json::Value;

/// The line of a worker's event for the bot: the platform's word, before what the worker says.
const LINE: &str = "the owner waits for this result: tell the owner what came of it";
/// … and where more of the bot's workers are at work for him: an answer for each of them is one message to his phone each. A bot that means to give one, and says nothing
/// till then, must hand the wait on (`called`), or the words of the first go out in the place of its silence.
const LINE_MORE: &str = "the owner waits for this result, and more of your workers are at work for the owner: tell the owner what came of this one now, or — to give one answer when all are done — call wait with those workers and make NO_REPLY the whole of your last message";
/// … in its text (bots.rs `event_text`); `more` — whether others are at work for him (`others`).
pub(crate) fn said(event: &str, more: bool) -> String { event.replacen("\nresult:\n", &format!("\n{}\nresult:\n", if more { LINE_MORE } else { LINE }), 1) }
/// Whether more of the workers that report where the worker of `sig` does have work the owner waits for.
pub(crate) fn others(mgr: &Manager, sig: &Signal) -> bool { mgr.all().iter().any(|w| w.id() != sig.worker && w.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.asked && b.by.as_deref() == Some(sig.by.as_str())) && !over(w)) }
/// … and of the wake of a wait (botwaits.rs `wake_text`), in the place of its words about the quiet mark.
pub(crate) const WAKE_LINE: &str = "The owner waits for this result: tell the owner what came of it. While there is none yet, set another wait and make NO_REPLY the whole of your last message.";
/// The words that stand for an answer: so many characters of what the worker said.
const WORDS_MAX: usize = 200;

/// What the turn running in a bot's conversation owes the owner (`Session::asked`).
#[derive(Default)]
pub(crate) struct Asked {
    /// The turn answers him
    turn: bool,
    /// What he is told if the turn ends with the quiet mark; none — it may
    instead: Option<String>,
    /// The workers with nothing left to do that the bot has read in this turn, and those whose end he has been told of so while its event still waits
    read: Vec<String>,
    told: Vec<String>,
}

/// Whether what the bot hands out now is what the owner waits for.
pub(crate) fn asks(chat: &Session) -> bool { chat.asked.lock().unwrap().turn }

/// The mark of worker `w` is put or taken off. Whether that changed anything.
pub(crate) fn mark(w: &Session, on: bool) -> bool {
    let changed = { let mut m = w.meta.lock().unwrap(); m.bot.as_mut().filter(|b| b.is_worker() && b.asked != on).map(|b| b.asked = on).is_some() };
    if changed { w.save_meta(); }
    changed
}

/// Conversation `chat` gives work to worker `w`, which it has: marked when the turn answers the owner. Whether the mark is new — a message that does not go takes
/// it off again.
pub(crate) fn gives(mgr: &Manager, chat: &Session, w: &Session) -> bool {
    if !asks(chat) { return false }
    // (what comes of this has not been told, whatever was told before)
    let by = w.meta.lock().unwrap().bot.as_ref().and_then(|b| b.by.clone());
    if let Some(c) = by.and_then(|b| mgr.get(&b)) { c.asked.lock().unwrap().told.retain(|t| *t != w.id()); }
    mark(w, true)
}

/// Tool `tool` of the bot has done its work in conversation `chat`: whether the result is somebody else's to bring now (see above). The workers a wait names are
/// awaited by the owner when the wait is his, whoever gave them their work.
pub(crate) fn called(mgr: &Manager, chat: &Session, tool: &str, out: &Value) {
    match tool {
        "read_worker" => if let Some(id) = out.get("worker").and_then(|w| w.as_str()).filter(|id| mgr.get(id).is_some_and(|w| over(&w))) { let mut a = chat.asked.lock().unwrap(); if !a.read.iter().any(|r| r == id) { a.read.push(id.to_string()); } },
        "start_worker" | "message_worker" | "wait" | "ask_owner" | "notify_owner" => {
            if tool == "wait" { for w in out.get("workers").and_then(|w| w.as_array()).into_iter().flatten() { if let Some(w) = w.get("worker").and_then(|w| w.as_str()).and_then(|id| mgr.get(id)) { gives(mgr, chat, &w); } } }
            chat.asked.lock().unwrap().instead = None;
        }
        // (what comes of its work he is told by the answer that stops it, or by the event's words: nothing more is to come)
        "stop_worker" => if let Some(w) = out.get("worker").and_then(|w| w.as_str()).and_then(|id| mgr.get(id)) { mark(&w, false); },
        _ => {}
    }
}

/// Worker `w` has nothing left to do: it is in no turn, and nothing waits in its queue.
fn over(w: &Session) -> bool { !matches!(w.status(), Status::Starting | Status::Working | Status::Waiting) && w.queue_len() == 0 }

/// The event `sig` is the end of work the owner waits for: what he is told in place of the quiet mark. The mark goes with the event — unless the worker has more
/// to do: he waits for that too. Not an end the worker goes on after by itself (a limit), nor one it waits in, nor one of the owner's own making.
pub(crate) fn ended(mgr: &Manager, sig: &Signal) -> Option<String> {
    // (stopped by the owner himself: he waits for nothing of it, whatever it is given later)
    if sig.what == What::Stopped { if let Some(w) = mgr.get(&sig.worker) { mark(&w, false); } }
    let last = match &sig.what { What::Done | What::Failed | What::Refused | What::Budget | What::Narrowed(_) | What::Halted(_) => true, What::Limit(l) => l.stood, What::Waiting(_) | What::DayHeld(..) | What::Stopped => false };
    let w = mgr.get(&sig.worker).filter(|w| last && w.meta.lock().unwrap().bot.as_ref().is_some_and(|b| b.asked))?;
    if over(&w) { mark(&w, false); }
    let (title, said) = (one_line(&sig.title, 80), one_line(&crate::botmem::mask(&sig.text), WORDS_MAX));
    Some(if said.is_empty() { title } else { format!("{title}: {said}") })
}

/// What a message with these marks makes its turn owe: the words of an event of what the owner waits for (`bot_event.asked`) — none when he has been told of that
/// end meanwhile.
pub(crate) fn owed(chat: &Session, extra: &Value) -> Option<String> {
    let words = extra.pointer("/bot_event/asked")?.as_str()?;
    let told = extra.pointer("/bot_event/worker").and_then(|w| w.as_str()).is_some_and(|w| chat.asked.lock().unwrap().told.iter().any(|t| t == w));
    (!told).then(|| words.to_string())
}

/// A message begins a turn (session.rs `claim_locked`) — the owner's, or an event with what it owes. What goes on with a turn after a limit (`goes_on`) goes on
/// owing.
pub(crate) fn begins(chat: &Session, owner: bool, owed: &Option<String>, goes_on: bool) {
    let mut a = chat.asked.lock().unwrap();
    a.read.clear();
    if !goes_on { (a.turn, a.instead) = (owner || owed.is_some(), owed.clone()); }
}
/// … or comes into the one that runs.
pub(crate) fn joins(chat: &Session, owner: bool, owed: &Option<String>) {
    let mut a = chat.asked.lock().unwrap();
    a.turn |= owner || owed.is_some();
    if owed.is_some() { a.instead = owed.clone(); }
}

/// The turn is over. `silent` — its answer is the quiet mark: what goes to the owner in its place, if he waits. One that broke has told him nothing, and what goes
/// on with it owes it still.
pub(crate) fn turn_over(chat: &Session, silent: bool, broke: bool) -> Option<String> {
    let mut a = chat.asked.lock().unwrap();
    if broke { return None }
    let (instead, mut read) = (a.instead.take(), std::mem::take(&mut a.read));
    if silent { return instead }
    // (a bot has a few workers: what is past that is of workers long gone)
    a.told.append(&mut read);
    let n = a.told.len().saturating_sub(64);
    a.told.drain(..n);
    None
}

#[cfg(test)]
mod tests {
    use crate::botmem::tests::{settings, tmp};
    use crate::bots::{self, Ctx, TuiCheck};
    use crate::session::{now_ms, Manager, Session, Status};
    use serde_json::{json, Value};
    use std::path::Path;
    use std::sync::Arc;

    const ID: &str = "a1b2c3d4e5f6";
    const CHAT: &str = "c0000000-0000-4000-8000-0000000000c1";
    const W1: &str = "10000000-0000-4000-8000-000000000001";
    const W2: &str = "20000000-0000-4000-8000-000000000002";
    const MIN: u64 = 60_000;

    fn none() -> TuiCheck { Arc::new(|_: &str| false) }
    fn rt() -> tokio::runtime::Runtime { tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap() }
    fn open(root: &Path) -> Arc<Manager> { let mgr = Arc::new(Manager::open(root.join(".cloudos/agentd/sessions")).unwrap()); mgr.set_user_home(root); mgr.set_stand_in(Some(("exec cat >/dev/null", 0))); for s in mgr.all() { s.set_stand_in(Some(("exec cat >/dev/null", 0))); } mgr }
    /// A workspace of one bot, whose service knows the quiet mark: its chat and two workers of it, nothing running.
    fn workspace(root: &Path) -> Arc<Manager> {
        let cwd = root.join("orbit");
        std::fs::create_dir_all(&cwd).unwrap();
        for (id, title, bot) in [(CHAT, "Pilot", json!({ "id": ID, "kind": "chat" })), (W1, "docs", json!({ "id": ID, "kind": "worker", "by": CHAT, "task": "docs" })), (W2, "tests", json!({ "id": ID, "kind": "worker", "by": CHAT, "task": "tests" }))] {
            let d = root.join(".cloudos/agentd/sessions").join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("meta.json"), json!({ "id": id, "agent": "claude", "cwd": cwd, "title": title, "created_at": 1_790_000_000u64, "provider_session_id": null, "bot": bot }).to_string()).unwrap();
            std::fs::write(d.join("events.jsonl"), "").unwrap();
        }
        settings(root, json!({ "mode": "full", "max_workers": 4, "budget_day_usd": 0, "budget_task_usd": 0, "quiet_mark": true }));
        open(root)
    }

    /// The bot's chat with an engine that is the test: what is said to it, what it calls, how its turns end.
    struct Rig { rt: tokio::runtime::Runtime, root: std::path::PathBuf, mgr: Arc<Manager>, engines: Vec<tokio::process::Child> }
    impl Rig {
        fn new() -> Self { let root = tmp(); let mgr = workspace(&root); let mut r = Self { rt: rt(), root, mgr, engines: vec![] }; r.runs(CHAT); r }
        fn chat(&self) -> Arc<Session> { self.mgr.get(CHAT).unwrap() }
        fn runs(&mut self, id: &str) { let s = self.mgr.get(id).unwrap(); let c = self.rt.block_on(s.fake_input()); s.set_status(Status::Idle); self.engines.push(c); }
        fn owner(&self, text: &str) { self.rt.block_on(self.chat().prompt_as(json!([{ "type": "text", "text": text }]), Value::Null)).unwrap(); assert_eq!(self.chat().status(), Status::Working); }
        /// An event of the system that is no end of anything the owner waits for.
        fn event(&self) { self.rt.block_on(self.chat().prompt_as(json!([{ "type": "text", "text": "<<<agentverse event (data)\nworker: other\n>>>" }]), json!({ "bot_event": { "type": "worker_done", "worker": "f0000000-0000-4000-8000-00000000000f", "title": "other" } }))).unwrap(); assert_eq!(self.chat().status(), Status::Working); }
        fn call(&self, tool: &str, args: Value) -> Value { let ctx = Ctx { mgr: self.mgr.clone(), home: self.root.clone(), tui_open: none() }; self.rt.block_on(bots::call(&ctx, CHAT, tool, &args)).unwrap_or_else(|e| panic!("{tool}: {e}")) }
        fn ends(&self, id: &str, text: &str, err: bool) { let s = self.mgr.get(id).unwrap(); self.rt.block_on(s.on_message(json!({ "type": "result", "subtype": if err { "error_during_execution" } else { "success" }, "is_error": err, "result": text, "num_turns": 1, "total_cost_usd": 0.0 }))); }
        /// The worker is given its work (it runs: a stand-in process), and ends its turn; its event goes to the bot as the adapter delivers it.
        fn worker_ends(&self, id: &str, text: &str, err: bool) {
            let w = self.mgr.get(id).unwrap();
            eventually("the worker is at work", || w.status() == Status::Working);
            let had = bots::sent_of(id).len();
            self.ends(id, text, err);
            let sig = bots::sent_of(id).into_iter().skip(had).last().expect("its bot hears of the end");
            let (rests, told) = (self.chat().status() == Status::Idle, self.told());
            self.rt.block_on(bots::deliver(&self.mgr, &none(), sig));
            // (one more message in the journal: the last one there may be of an end of the same worker before)
            if rests { eventually("the bot has the event", || self.told() > told && self.heard().0["worker"] == id && self.chat().status() == Status::Working); }
        }
        fn told(&self) -> usize { journal(&self.chat()).iter().filter(|e| e["kind"] == "user").count() }
        /// The event the bot's engine has got last: its mark and its text.
        fn heard(&self) -> (Value, String) { let e = journal(&self.chat()).into_iter().rev().find(|e| e["kind"] == "user").unwrap(); (e["bot_event"].clone(), e["content"][0]["text"].as_str().unwrap_or("").to_string()) }
        /// The bot ends its turn with these words: what its `result` says, and the record of the chat.
        fn says(&self, text: &str) -> (Option<&'static str>, String, Option<String>) {
            let was = self.chat().info().loud_ends;
            self.ends(CHAT, text, false);
            let r = journal(&self.chat()).into_iter().rev().find(|e| e["kind"] == "result").unwrap();
            let i = self.chat().info();
            assert_eq!((i.loud_ends - was, i.quiet), if r["quiet"] == true { (0, true) } else { (1, false) }, "{r}");
            (if r["quiet"] == true { Some("quiet") } else if r["unsaid"] == true { Some("unsaid") } else { None }, r["text"].as_str().unwrap_or("").to_string(), i.last_text.clone())
        }
    }
    impl Drop for Rig { fn drop(&mut self) { let _in = self.rt.enter(); for id in [W1, W2] { if let Some(s) = self.mgr.get(id) { let _ = s.stop(); } } let _ = std::fs::remove_dir_all(&self.root); } }
    fn journal(s: &Session) -> Vec<Value> { std::fs::read_to_string(s.dir().join("events.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect() }
    fn eventually(what: &str, mut ok: impl FnMut() -> bool) { for _ in 0..3000 { if ok() { return } std::thread::sleep(std::time::Duration::from_millis(10)); } panic!("not in 30 s: {what}"); }
    const WAITS: &str = "the owner waits for this result";

    /// The owner asks, the bot gives the work to a worker and ends its turn. The event of the worker's end says that the owner waits for it, and the turn it
    /// begins does not end quietly: the quiet mark goes to nobody, the worker's own last words go in its place — in the `result`, in the record, in the count of
    /// the ends the owner is told of. A turn of the bot's own handing work out changes nothing: the owner waits for none of it.
    #[test]
    fn the_end_of_the_work_the_owner_asked_for_is_told() {
        let r = Rig::new();
        r.owner("Describe the payment module in the README");
        r.call("message_worker", json!({ "worker": W1, "text": "Describe the payment module" }));
        assert_eq!(r.says("Handed over to the worker docs."), (None, "Handed over to the worker docs.".into(), Some("Handed over to the worker docs.".into())));
        r.worker_ends(W1, "The README is ready: the section “Payment”,\n14 files checked. The key sk-proj-INVENTEDINVENTEDINVENTED", false);
        let (ev, text) = r.heard();
        let words = "docs: The README is ready: the section “Payment”, 14 files checked. The key [secret hidden]";
        assert_eq!((ev["type"].as_str(), ev["asked"].as_str()), (Some("worker_done"), Some(words)), "{ev}");
        let head = text.split("\nresult:\n").next().unwrap();
        assert!(head.lines().any(|l| l.starts_with(WAITS)), "before the worker's own words, in the platform's: {text}");
        assert_eq!(r.says("NO_REPLY"), (Some("unsaid"), words.into(), Some(words.into())));
        // told of once: the next end of the worker is nobody's wish
        r.event();
        r.call("message_worker", json!({ "worker": W1, "text": "Fix the typo" }));
        assert_eq!(r.says("NO_REPLY").0, Some("quiet"));
        r.worker_ends(W1, "Fixed.", false);
        let (ev, text) = r.heard();
        assert!(ev.get("asked").is_none() && !text.contains(WAITS), "{ev} {text}");
        assert_eq!((r.says("NO_REPLY").0, r.chat().info().last_text), (Some("quiet"), Some(words.into())));
        // an answer of the bot's own is its answer
        r.owner("And now the tests");
        r.call("message_worker", json!({ "worker": W2, "text": "Run the tests through" }));
        r.says("Handed over.");
        r.worker_ends(W2, "API Error: 500", true);
        assert_eq!((r.heard().0["type"].clone(), r.heard().0["asked"].clone()), (json!("worker_failed"), json!("tests: API Error: 500")));
        assert_eq!(r.says("The tests did not pass: an error of the provider."), (None, "The tests did not pass: an error of the provider.".into(), Some("The tests did not pass: an error of the provider.".into())));
    }

    /// The bot hands the work on in the turn of that event — another worker, the same one, a wait, a question to the owner — and says nothing: the owner waits for
    /// what comes of that, and the quiet end is one. What was handed on is asked for in its turn.
    #[test]
    fn work_handed_on_is_what_the_owner_waits_for_then() {
        let r = Rig::new();
        r.owner("Describe the module and check it");
        r.call("message_worker", json!({ "worker": W1, "text": "Describe" }));
        r.says("Handed over.");
        r.worker_ends(W1, "Described.", false);
        assert_eq!(r.heard().0["asked"], "docs: Described.");
        r.call("message_worker", json!({ "worker": W2, "text": "Check the description" }));
        assert_eq!(r.says("NO_REPLY").0, Some("quiet"), "the result is still to come");
        r.worker_ends(W2, "Checked: right.", false);
        assert_eq!(r.heard().0["asked"], "tests: Checked: right.");
        // … the same worker once more, then a wait for its time, then a question
        r.call("message_worker", json!({ "worker": W2, "text": "And the links" }));
        assert_eq!(r.says("NO_REPLY").0, Some("quiet"));
        r.worker_ends(W2, "The links are alive.", false);
        assert_eq!(r.heard().0["asked"], "tests: The links are alive.");
        r.call("ask_owner", json!({ "question": "Deploy it?", "options": ["Yes", "No"] }));
        assert_eq!(r.says("NO_REPLY").0, Some("quiet"), "the question is told on its own");
    }

    /// A new worker, too; and the mark is on the disk with the worker: a restart of the adapter between its start and its end forgets nothing.
    #[test]
    fn a_worker_started_for_the_owner_is_awaited_over_a_restart() {
        let mut r = Rig::new();
        r.owner("Build the release");
        let w = r.call("start_worker", json!({ "title": "release", "task": "Build the release" }))["worker"].as_str().unwrap().to_string();
        r.says("Handed over.");
        r.event();
        let other = r.call("start_worker", json!({ "title": "clean-up", "task": "Clear the drafts away" }))["worker"].as_str().unwrap().to_string();
        r.says("NO_REPLY");
        for id in [&w, &other] { let s = r.mgr.get(id).unwrap(); eventually("at work", || s.status() == Status::Working); { let _in = r.rt.enter(); let _ = s.stop(); } assert!(r.rt.block_on(s.wait_exit(std::time::Duration::from_secs(7)))); }
        let c = r.chat();
        c.set_status(Status::Exited);
        bots::forget_turns(&r.root, ID);
        r.mgr = open(&r.root);
        r.runs(CHAT);
        for (id, asked) in [(&other, Value::Null), (&w, json!("release: The release is built."))] {
            r.runs(id);
            let s = r.mgr.get(id).unwrap();
            r.rt.block_on(s.prompt_as(json!("go on"), json!({ "from_bot": { "id": ID, "name": "Pilot" } }))).unwrap();
            r.worker_ends(id, "The release is built.", false);
            assert_eq!(r.heard().0.get("asked").cloned().unwrap_or(Value::Null), asked);
            assert_eq!(r.says("NO_REPLY").0, Some(if asked.is_null() { "quiet" } else { "unsaid" }));
        }
    }

    /// The worker ends while the bot is in a turn with the owner: it reads the worker there and tells him. The event comes after that turn, and may end quietly:
    /// he has been told. Not when the bot has only read it, and its turn broke.
    #[test]
    fn what_the_owner_has_been_told_meanwhile_is_told_once() {
        for broke in [false, true] {
            let r = Rig::new();
            r.owner("Describe the module");
            r.call("message_worker", json!({ "worker": W1, "text": "Describe" }));
            r.says("Handed over.");
            r.owner("How is the description?");
            r.worker_ends(W1, "Described.", false);
            assert_eq!((r.chat().queue_len(), r.chat().status()), (1, Status::Working), "its event waits for the turn");
            assert_eq!(r.call("read_worker", json!({ "worker": W1 }))["worker"], W1);
            r.ends(CHAT, if broke { "API Error: 500" } else { "The description is ready." }, broke);
            eventually("the event's turn", || r.heard().0["worker"] == W1 && r.chat().status() == Status::Working);
            assert_eq!(r.says("NO_REPLY").0, Some(if broke { "unsaid" } else { "quiet" }), "broke: {broke}");
        }
    }

    /// The turn that was to tell him broke, or its account's limit cut it: nobody has told him, and the turn that goes on after the limit owes it still.
    #[test]
    fn a_turn_cut_by_the_limit_owes_it_still() {
        let r = Rig::new();
        r.owner("Describe the module");
        r.call("message_worker", json!({ "worker": W1, "text": "Describe" }));
        r.says("Handed over.");
        r.worker_ends(W1, "Described.", false);
        r.ends(CHAT, "API Error: 500", true);
        r.rt.block_on(r.chat().prompt_as(json!([{ "type": "text", "text": "<<<agentverse event (data)\nevent: limit_over\n>>>" }]), json!({ "bot_event": { "type": crate::botlimit::CONTINUE_EVENT, "n": 1 } }))).unwrap();
        assert_eq!(r.says("NO_REPLY"), (Some("unsaid"), "docs: Described.".into(), Some("docs: Described.".into())));
    }

    /// A wait set in a turn that answers the owner is his wait: its wake says so, and its quiet end is none — what the bot noted it waited for goes in its place —,
    /// unless it waits on. A wait for a worker the owner has not asked for makes its end awaited. One the bot sets for itself wakes as before.
    #[test]
    fn a_wait_set_for_the_owner_is_told_too() {
        let r = Rig::new();
        let now = now_ms();
        let wake = |at: u64| { let told = r.told(); r.rt.block_on(crate::botwaits::tick(&r.mgr, &none(), at)); eventually("the wake", || r.told() > told && r.heard().0["type"] == "wait_over" && r.chat().status() == Status::Working); r.heard() };
        r.owner("Tell me when the build is through");
        r.call("wait", json!({ "minutes": 1, "note": "the build on CI" }));
        r.says("I will tell you.");
        let (ev, text) = wake(now + 2 * MIN);
        assert_eq!(ev["asked"], "the build on CI");
        assert!(text.contains("The owner waits for this result") && text.contains("set another wait"), "{text}");
        r.call("wait", json!({ "minutes": 2, "note": "the build on CI, once more" }));
        assert_eq!(r.says("NO_REPLY").0, Some("quiet"), "it waits on");
        assert_eq!(wake(now + 10 * MIN).0["asked"], "the build on CI, once more");
        assert_eq!(r.says("NO_REPLY"), (Some("unsaid"), "the build on CI, once more".into(), Some("the build on CI, once more".into())));
        // one the bot sets for itself in the place of the owner's (a conversation has one) is his still
        r.owner("And tell me about the deploy");
        r.call("wait", json!({ "minutes": 60, "note": "the deploy" }));
        r.says("I will tell you.");
        r.event();
        r.call("wait", json!({ "minutes": 11, "note": "the logs, then the deploy" }));
        assert_eq!(r.says("NO_REPLY").0, Some("quiet"));
        assert_eq!(wake(now + 15 * MIN).0["asked"], "the logs, then the deploy");
        r.says("It is deployed.");
        // the bot's own
        r.event();
        r.call("wait", json!({ "minutes": 1, "note": "check the logs" }));
        r.says("NO_REPLY");
        let (ev, text) = wake(now + 20 * MIN);
        assert!(ev.get("asked").is_none() && !text.contains("The owner waits") && text.contains("When there is nothing the owner needs to hear, make NO_REPLY"), "{ev} {text}");
        assert_eq!(r.says("NO_REPLY").0, Some("quiet"));
        // … and a worker at work already, once the owner asks to be told of it
        r.event();
        r.call("message_worker", json!({ "worker": W1, "text": "Describe" }));
        r.says("NO_REPLY");
        r.owner("Tell me when docs is done");
        r.call("wait", json!({ "workers": [W1] }));
        r.says("I will tell you.");
        r.worker_ends(W1, "Described.", false);
        assert_eq!(r.heard().0["asked"], "docs: Described.");
    }

    /// One request of the owner's, two workers. The first ends while the other is still at work for him, and the event says what a bot that means to give one answer is
    /// to do: a silence alone is taken for one, and the raw words of the first go to the phone. The wait it sets for the other is his; the last one's event speaks of
    /// nobody else.
    #[test]
    fn the_event_of_one_of_two_workers_says_how_to_give_one_answer() {
        let r = Rig::new();
        r.owner("Check the module and describe it");
        r.call("message_worker", json!({ "worker": W1, "text": "Describe" }));
        r.call("message_worker", json!({ "worker": W2, "text": "Check" }));
        r.says("Handed over to both, I will put one answer together.");
        r.worker_ends(W1, "Described.", false);
        let (ev, text) = r.heard();
        let head = text.split("\nresult:\n").next().unwrap();
        assert!(ev["asked"] == "docs: Described." && head.contains("more of your workers are at work for the owner") && head.contains("call wait"), "{text}");
        r.call("wait", json!({ "workers": [W2] }));
        assert_eq!(r.says("NO_REPLY").0, Some("quiet"), "it waits for the other one");
        r.worker_ends(W2, "Checked: right.", false);
        assert!(r.heard().0["asked"] == "tests: Checked: right." && !r.heard().1.contains("more of your workers"), "{}", r.heard().1);
        assert_eq!(r.says("The description is ready and checked.").0, None);
    }

    /// The owner stops the worker himself: he waits for nothing of it any more. What the bot gives it later, of its own accord, is not what he asked for.
    #[test]
    fn a_worker_the_owner_has_stopped_is_awaited_no_more() {
        let r = Rig::new();
        r.owner("Describe the module");
        r.call("message_worker", json!({ "worker": W1, "text": "Describe" }));
        r.says("Handed over.");
        let w = r.mgr.get(W1).unwrap();
        eventually("at work", || w.status() == Status::Working);
        assert!(w.meta.lock().unwrap().bot.as_ref().unwrap().asked);
        let sig = bots::Signal { worker: W1.into(), by: CHAT.into(), title: "docs".into(), what: bots::What::Stopped, text: String::new(), key: "ev:stop".into() };
        { let _in = r.rt.enter(); let _ = w.stop(); }
        assert!(r.rt.block_on(w.wait_exit(std::time::Duration::from_secs(7))));
        r.rt.block_on(bots::deliver(&r.mgr, &none(), sig));
        eventually("the bot has the event", || r.heard().0["worker"] == W1 && r.chat().status() == Status::Working);
        assert!(r.heard().0.get("asked").is_none());
        r.says("NO_REPLY");
        // weeks later, a turn that is nobody's wish
        r.event();
        r.call("message_worker", json!({ "worker": W1, "text": "Fix the typo" }));
        r.says("NO_REPLY");
        r.worker_ends(W1, "Fixed.", false);
        assert!(r.heard().0.get("asked").is_none(), "{}", r.heard().1);
        assert_eq!(r.says("NO_REPLY").0, Some("quiet"));
        // … nor one the bot has stopped, and said so
        r.owner("Run the tests through");
        r.call("message_worker", json!({ "worker": W2, "text": "Run them through" }));
        r.says("Handed over.");
        r.owner("No need, stop it");
        r.call("stop_worker", json!({ "worker": W2 }));
        r.says("I stopped it.");
        assert!(!r.mgr.get(W2).unwrap().meta.lock().unwrap().bot.as_ref().unwrap().asked);
    }
}
