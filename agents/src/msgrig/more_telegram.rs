//! More of the files both ways, of the voice messages and of what a bot says of its own accord. Each scene here fell when it was written, and what the owner would
//! have seen stands over it; those that did not fall, and stand for what was looked for, say so.
use super::*;

fn album(g: &str) -> Value { json!({ "media_group_id": g }) }
/// The chat is bound to the notices of the same Telegram, as the owner's own is.
pub(super) fn bound(w: &World) { w.app.store.put_kv(channels::KV_BINDINGS, &json!([{ "id": "n1", "channel": CH, "scope": "session", "project": WS, "session": main_of(P), "when": "always", "content": "full" }])).unwrap(); }
fn notices(w: &World) -> Vec<String> { w.tg.feed(Some(w.tg.topic("Notifications"))).into_iter().map(|m| m.replace("\n\n", " / ")).collect() }
/// … once there are so many: who tells of a turn takes his time over whose it was (msgfirst.rs `told_there`), and the service goes on meanwhile.
pub(super) async fn notices_of(w: &mut World, n: usize) -> Vec<String> { for _ in 0..400 { if notices(w).len() >= n { break } tokio::time::sleep(Duration::from_millis(5)).await; w.run(1).await; } notices(w) }
/// A release: the adapter goes and comes back, and what ran goes with it. The record of the chat says so (agentd session.rs `cut_by`), and its count of ends begins anew.
fn release(w: &World) {
    w.core.restart();
    w.core.begin(&main_of(P));
    w.core.set(&main_of(P), |c| c.extra = json!({ "cut_by": "restart", "loud_ends": 0 }));
}
/// He opens a file in his turn, by a tool of his engine or by a command.
fn opens(w: &World, name: &str, input: Value) {
    let ts = w.now;
    w.core.set(&main_of(P), |c| for mut e in [json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": format!("o{ts}"), "name": name, "input": input }] }), json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": format!("o{ts}"), "content": "…" }] })] {
        let n = c.journal.last().and_then(|e| e["seq"].as_i64()).unwrap_or(0) + 1;
        (e["seq"], e["ts"]) = (json!(n), json!(ts));
        c.wire.push(e.clone());
        c.journal.push(e);
    });
}
/// A minute later he says `ask`; the bot runs `with`, and answers. What stands in the topic since, of the bot's.
async fn talk(w: &mut World, ask: &str, with: &str, answer: &str) -> Vec<String> {
    let t = w.topic(P);
    let had = w.tg.feed(t).len();
    w.now += 60_000;
    w.run(1).await;
    w.tg.says(t, ask);
    w.run(2).await;
    if !with.is_empty() { opens(w, "Bash", json!({ "command": with })); }
    w.ends(P, "answered", answer);
    w.run(4).await;
    w.tg.feed(t)[had..].iter().filter(|m| m.starts_with("bot")).cloned().collect()
}
/// The service looks around by itself, side by side with whatever else it does: a second of its time every few moments of ours. Until this is dropped.
pub(super) struct Beat(tokio::task::JoinHandle<()>);
impl Drop for Beat { fn drop(&mut self) { self.0.abort(); } }
pub(super) fn beats(w: &World) -> Beat {
    let (app, core, desk, mut now) = (w.app.clone(), w.core.clone(), w.desk.clone(), w.now);
    Beat(tokio::spawn(async move { loop { now += 1_000; shown(&app, &core, &desk); let a = app.clone(); tokio::spawn(async move { msgrun::at_once(&a, now).await; }); crate::botinbox::pass(&app, now).await; tokio::time::sleep(Duration::from_millis(40)).await; } }))
}

// ---------- 1. a word of his, and what came with it ----------

/// He says `/stop`, or presses the button, while his file is on its way to the server or into the workspace. "The bot is not busy with anything now", he read; a
/// minute later the file was there, and the bot did as he had been told: "Delete everything on this list". Nor was there a button: nothing showed that a file was
/// on its way at all. What he says behind the stop is not stopped with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_is_of_what_is_on_its_way_too() {
    for way in ["fetched", "laid"] {
        let mut w = World::new().await;
        w.on(&[P]).await;
        let t = w.topic(P);
        if way == "fetched" { for _ in 0..3 { w.tg.next_is("download", Bad::Cut); } } else { w.core.wrong("fs/file", crate::roomrig::Fault::Hold); }
        w.tg.sends(t, "document", "list.txt", b"x", "Delete everything on this list", json!({}));
        w.run(1).await;
        w.tg.says(t, "/stop");
        w.run(1).await;
        assert_eq!(w.tg.last(t).text, "Stopped: messages the bot had not got to: 1.", "{way}");
        w.tg.says(t, "Better show what is in it");
        w.core.go.notify_one();
        for _ in 0..12 { w.run(1).await; }
        assert_eq!((w.given(P), w.on_host().len()), (vec!["Better show what is in it".to_string()], 0), "{way}");
    }
    let mut w = World::new().await;
    w.on(&[P]).await;
    let t = w.topic(P);
    for _ in 0..4 { w.tg.next_is("download", Bad::Cut); }
    let m = w.tg.sends(t, "document", "list.txt", b"x", "Delete everything on this list", json!({}));
    w.run(2).await;
    assert_eq!(w.tg.feed(t).last().unwrap(), &format!("bot↩{m}: Getting the file [{}]", crate::msgtext::STOP));
    assert!(w.tg.presses(w.tg.last(t).id, crate::msgtext::STOP.now()));
    for _ in 0..14 { w.run(1).await; }
    assert_eq!((w.tg.feed(t).last().unwrap().split(": ").last().unwrap(), w.given(P).len(), w.on_host().len()), ("Stopped · 00:00", 0, 0), "{:?}", w.tg.feed(t));
}

/// … and the file comes when its word has been taken back already: nothing of it stays on the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_comes_behind_the_stop_does_not_stay() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    let t = w.topic(P);
    w.tg.next_is("download", Bad::Hold);
    w.tg.sends(t, "document", "list.txt", b"x", "Delete everything on this list", json!({}));
    w.hears().await;
    let beat = beats(&w);
    until("it is asked for", || w.tg.count("download") == 1).await;
    w.tg.says(t, "/stop");
    w.hears().await;
    until("it is stopped", || w.words()[0].state == "done").await;
    w.tg.go.notify_one();
    drop(beat);
    for _ in 0..6 { w.run(1).await; }
    assert_eq!((w.given(P).len(), w.on_host(), w.tg.count("download")), (0, vec![], 1));
}

/// Telegram takes the request for a file and says nothing more. That was waited for half an hour, five times over; and all that while whatever he had said to that bot behind it waited too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nobody_answers_for_the_file() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    let t = w.topic(P);
    // (four times over: each is given up long before a file is that comes slowly — telegram.rs `STANDS`, msgfiles.rs `COMES`)
    for _ in 0..4 { w.tg.next_is("download", Bad::Hold); }
    w.tg.sends(t, "document", "plan.pdf", b"%PDF", "What about the deadlines?", json!({}));
    w.tg.says(t, "and keep it short");
    w.hears().await;
    let (_beat, from) = (beats(&w), std::time::Instant::now());
    until("it is asked for once more, and comes", || !w.given(P).is_empty()).await;
    assert!(from.elapsed() < Duration::from_secs(10), "{:?}", from.elapsed());
    assert!(w.tg.count("download") == 5 && w.given(P)[0].starts_with("What about the deadlines?"), "{:?}", w.given(P));
    w.ends(P, "answered", "By Friday.");
    until("what he has said behind it goes", || w.given(P).len() == 2).await;
}

/// … or gives it byte by byte, and never stops: nothing was ever done about that. It is let go after a while, nothing of it stays, and it is asked for anew.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_comes_by_the_byte() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    w.tg.next_is("download", Bad::Drip);
    w.tg.sends(w.topic(P), "document", "plan.pdf", &[b'%'; 200], "What about the deadlines?", json!({}));
    w.run(1).await;
    assert_eq!((w.given(P).len(), w.on_host()), (0, vec![]));
    w.run(2).await;
    assert_eq!((w.given(P).len(), w.tg.count("download"), w.core.read(&w.laid()[0]).unwrap()), (1, 2, vec![b'%'; 200]));
}

/// The last picture of an album comes, or the words under one are changed, at the very moment the word is written into the inbox: it went into a word that was gone already, and nobody ever saw it — the bot spoke of two pictures, and he had sent three. (Seven of twenty-four, one sent every 25 ms after the others: the longer a
/// word is made ready — pictures of a few megabytes —, the likelier.) Now it is in it or a word of its own, and what the word was given as is what it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_comes_at_the_last_moment_is_not_lost() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    let t = w.topic(P);
    let goes = |w: &World, x: &Word| w.app.store.tx(|c| rows::goes(c, x)).unwrap();
    w.tg.sends(t, "photo", "", &png(100, 100, 5), "one", album("g"));
    w.tg.sends(t, "photo", "", &png(100, 100, 6), "", album("g"));
    w.hears().await;
    let read = w.words()[0].clone();
    w.tg.sends(t, "photo", "", &png(100, 100, 7), "three", album("g"));
    w.hears().await;
    assert!(!goes(&w, &read) && w.words().len() == 1, "it has more in it than was read: it does not go as it was");
    // the other way about: it is being given, and one more comes
    assert!(goes(&w, &w.words()[0].clone()));
    w.tg.sends(t, "photo", "", &png(100, 100, 8), "four", album("g"));
    w.hears().await;
    assert_eq!((w.words().len(), w.words()[0].until), (2, rows::GOES));
    // (the service has gone in between: it is given all the same, as it is)
    w.restart();
    w.run(3).await;
    w.ends(P, "answered", "I see three.");
    w.run(3).await;
    let given = w.given(P);
    assert_eq!(given.iter().map(|g| g.matches("[image/png").count()).collect::<Vec<_>>(), [3, 1], "{given:?}");
    assert!(given[0].contains("one") && given[0].contains("three") && given[1].contains("four"), "{given:?}");
    // an edit at that moment: he is told that it was not seen
    w.ends(P, "answered", "One more.");
    w.run(2).await;
    let m = w.tg.sends(t, "document", "plan.pdf", b"%PDF", "What about the deadlines?", json!({}));
    w.hears().await;
    let last = w.words().pop().unwrap();
    assert!(goes(&w, &last));
    let same = json!({ "document": { "file_id": "FILE0099", "file_unique_id": "uFILE0099", "file_name": "another.pdf", "file_size": 4 }, "caption": "And what about the money?" });
    w.tg.edits_with(m, "", same);
    w.run(4).await;
    let given = w.given(P).pop().unwrap();
    assert!(given.starts_with("What about the deadlines?") && w.tg.said(t).last().unwrap().ends_with(crate::msgtext::EDITED.now()), "{given} {:?}", w.tg.said(t));
}

/// His topic is deleted there while his file is fetched. "Who is this for?", he was asked, though he had said it in the bot's own
/// topic.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_topic_goes_while_his_file_is_fetched() {
    let mut w = World::new().await;
    w.on(&[P, S]).await;
    let t = w.topic(P);
    for _ in 0..3 { w.tg.next_is("download", Bad::Cut); }
    w.tg.sends(t, "document", "plan.pdf", b"%PDF", "What about the deadlines?", json!({}));
    w.run(1).await;
    w.tg.deletes_topic(t.unwrap());
    // (something is said there, and the topic is made anew)
    w.core.event(&main_of(P), json!({ "type": "worker_done", "title": "x" }));
    w.ends(P, "answered", "Done.");
    for _ in 0..14 { w.run(1).await; }
    assert_eq!((w.given(P).len(), w.given(S).len(), w.tg.feed(None)), (1, 0, vec![]));
}

/// The service goes between the record of the inbox and the word that is to know of it, whether the bot has the record by then or not: he has it once. (That was so.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn between_the_record_and_the_word() {
    for delivered in [false, true] {
        let mut w = World::new().await;
        w.on(&[P]).await;
        let t = w.topic(P);
        if !delivered { w.core.stopped.store(true, SeqCst); w.show(); }
        w.tg.sends(t, "document", "plan.pdf", b"%PDF", "What about the deadlines?", json!({}));
        w.run(2).await;
        w.app.store.inbox_exec("UPDATE msgr_words SET state = 'open', inbox = NULL, workspace = '', chat = ''", &[]).unwrap();
        w.restart();
        w.core.stopped.store(false, SeqCst);
        w.run(6).await;
        assert_eq!((w.given(P).len(), w.laid().len()), (1, 1), "{delivered}");
        w.ends(P, "answered", "By Friday.");
        w.run(3).await;
        assert_eq!(w.tg.feed(t)[1..], ["bot: By Friday."], "{delivered}");
    }
}

/// He answers a question of the bot's by voice, and the recogniser takes its time: the line that says so has no word of its own any more when it is over, and goes all the same. (That line is new with this reading.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_voice_answer_that_takes_its_time_leaves_no_line_behind() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    w.listens();
    let t = w.topic(P);
    w.asks(P, 1, 11, "Turn it on for everybody?", &[("To everybody", "")]);
    w.run(2).await;
    let q = w.tg.last(t).id;
    w.tg.hears.lock().unwrap().push_back(None);
    let m = w.tg.sends(t, "voice", "", "Only me".as_bytes(), "", json!({ "reply_to_message": { "message_id": q } }));
    w.hears().await;
    let beat = beats(&w);
    until("the line stands there", || w.tg.feed(t).last().unwrap() == &format!("bot↩{m}: Listening to the voice message [{}]", crate::msgtext::STOP)).await;
    w.tg.go.notify_one();
    until("it is answered", || w.desk.answers.lock().unwrap().len() == 1).await;
    until("the line is gone", || !w.tg.feed(t).iter().any(|m| m.contains("Listening"))).await;
    drop(beat);
    assert_eq!(w.tg.feed(t).last().unwrap(), &format!("bot↩{m}: By voice: “Only me”"));
}

/// He answers a question of the bot's by voice, and forwards something right behind it: that is one word, as anything he forwards behind a word of his; what was heard went as the answer, and the word was over, with the rest of it. No bot ever saw it, and nobody said so. (Life 1300294. Within a second and a half: seldom.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_he_forwards_behind_a_voice_answer_is_not_lost() {
    for file in [true, false] {
        let mut w = World::new().await;
        w.on(&[P]).await;
        w.listens();
        let t = w.topic(P);
        w.asks(P, 1, 11, "Which contract?", &[("New", "")]);
        w.run(2).await;
        let q = w.tg.last(t).id;
        w.tg.sends(t, "voice", "", "This one".as_bytes(), "", json!({ "reply_to_message": { "message_id": q } }));
        let from = json!({ "forward_origin": { "type": "user", "sender_user": { "id": 99, "first_name": "Anna" } } });
        if file { w.tg.sends(t, "document", "contract.pdf", b"%PDF", "", from); } else { w.tg.says_with(t, "The contract of the third of May", from); }
        w.run(5).await;
        assert_eq!(w.desk.answers.lock().unwrap().iter().map(|a| a.1["text"].clone()).collect::<Vec<_>>(), [json!("This one")]);
        w.ends(P, "answered", "Understood.");
        w.run(4).await;
        let given = w.given(P);
        assert!(given.len() == 1 && given[0].contains(if file { "/contract.pdf (4 B)" } else { "The contract of the third of May" }), "{file}: {given:?} {:?}", w.tg.feed(t));
        assert_eq!((w.laid().len(), w.on_host().len(), w.tg.count("download")), (file as usize, 0, 1 + file as usize));
    }
}

/// … and in Slack, where he shares it with that very message: what he has written beside it goes with the answer, the other's words and file are a word of their own behind it, in the same thread. Of the files one is too large, and one does not come: each is named.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_he_shares_with_a_voice_answer_is_not_lost() {
    let mut w = World::of_slack().await;
    w.on(&[P]).await;
    w.listens();
    let room = w.room(P);
    w.asks(P, 1, 11, "Which contract?", &[("New", "")]);
    w.run(2).await;
    let q = w.sl.last(&room).m.id;
    let id = w.sl.sends(&room, Some(q), "urgent", &[w.sl.file("audio.mp4", "This one".as_bytes(), json!({ "subtype": "slack_audio", "mimetype": "audio/mp4" }))]);
    // (the change that brings it is heard while he is listened to)
    let l = [w.sl.file("contract.pdf", b"%PDF", json!({})), w.sl.file("film.mov", b"x", json!({ "size": 51 * 1024 * 1024 })), w.sl.file("scan.pdf", b"%PDF", json!({}))];
    w.sl.his.lock().unwrap().retain(|_, f| f.0["name"] != "scan.pdf");
    w.sl.shares(id, json!([{ "is_share": true, "author_id": "U0ANNA001", "author_name": "Anna", "text": "The contract of the third of May", "files": l }]));
    for _ in 0..40 { if !w.desk.answers.lock().unwrap().is_empty() { break } w.run(1).await; }
    w.run(2).await;
    assert_eq!(w.desk.answers.lock().unwrap().iter().map(|a| a.1["text"].clone()).collect::<Vec<_>>(), [json!("urgent\nThis one")]);
    w.ends(P, "answered", "Understood.");
    for _ in 0..40 { if !w.given(P).is_empty() { break } w.run(1).await; }
    w.run(1).await;
    let given = w.given(P);
    assert!(given.len() == 1 && given[0].contains("The contract of the third of May") && given[0].contains("/contract.pdf (4 B)"), "{given:?} {:?}", w.sl.feed(&room));
    let named = |f: &str| w.sl.feed(&room).iter().filter(|m| m.contains(&format!("“{f}” was not passed to the bot"))).count();
    assert_eq!((w.laid().len(), w.on_host().len(), w.sl.count("download"), named("scan.pdf"), named("film.mov")), (1, 0, 2, 1, 1), "{:?}", w.sl.feed(&room));
}

// ---------- 2. files that go, and files that do not ----------

/// He sends a contract, and asks this and that about it: it came back to him under every answer that spoke of it, and so did a report he had had an hour before. What he has already comes when it was changed, by a link, when he asks for it, and when the bot hands it over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_he_has_already_does_not_come_with_every_answer() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    let t = w.topic(P);
    w.tg.sends(t, "document", "contract.docx", b"PK\x03\x04", "Check the contract", json!({}));
    w.run(2).await;
    let at = w.laid()[0].clone();
    // (he opens it, as the fence tells him to)
    opens(&w, "Read", json!({ "file_path": at }));
    w.ends(P, "answered", "Checked `contract.docx`: no mistakes.");
    w.run(4).await;
    assert_eq!(w.tg.feed(t)[1..], ["bot: Checked `contract.docx`: no mistakes."]);
    let read = format!("python3 read.py {at}");
    for answer in ["The term in `contract.docx` is 30 days.", "The term in contract.docx is 30 days."] { assert_eq!(talk(&mut w, "And what is the term there?", &read, answer).await, [format!("bot: {answer}")]); }
    assert_eq!(talk(&mut w, "And the penalty?", &read, &format!("There is no penalty in the [contract]({at}).")).await[1..], ["bot: [contract.docx]"], "by a link");
    w.now += 60_000;
    w.run(1).await;
    w.tg.says(t, "Correct the term");
    w.run(2).await;
    w.writes(P, &at, b"PK\x03\x04 45", Some(&format!("python3 fix.py {at}")));
    w.ends(P, "answered", "Changed the term in `contract.docx` to 45 days.");
    w.run(4).await;
    assert_eq!(w.tg.feed(t).last().unwrap(), "bot: [contract.docx]", "it is another one now");
    assert_eq!(talk(&mut w, "What is the term there now?", &read, "It is 45 days in `contract.docx` now.").await.len(), 1);
    // he sends one to be put right, and the bot does it with a command: it has the size it had, and is another one
    let m = w.tg.sends(t, "document", "estimate.xlsx", b"PK\x03\x04 1", "Correct the sum", json!({}));
    w.run(3).await;
    let bill = w.laid().into_iter().find(|p| p.ends_with("/estimate.xlsx")).unwrap();
    w.now += 60_000;
    w.run(1).await;
    w.writes(P, &bill, b"PK\x03\x04 2", Some(&format!("python3 fix.py {bill}")));
    w.ends(P, "answered", "Corrected `estimate.xlsx`.");
    w.run(4).await;
    assert!(w.tg.last(t).bytes == b"PK\x03\x04 2" && w.tg.last(t).id > m, "{:?}", w.tg.feed(t));
    // … and one the bot has made
    w.tg.says(t, "Put the report together");
    w.run(2).await;
    w.writes(P, &format!("{DIR}/out/report.xlsx"), b"PK\x03\x04", None);
    w.ends(P, "answered", "Ready: `out/report.xlsx`");
    w.run(4).await;
    assert_eq!(w.tg.feed(t).last().unwrap(), "bot: [report.xlsx]");
    for (ask, with, answer) in [("How much for March?", "python3 sum.py out/report.xlsx", "It is 1,200,000 for March in `report.xlsx`."), ("And for April?", "", "There is no April in `out/report.xlsx`.")] { assert_eq!(talk(&mut w, ask, with, answer).await, [format!("bot: {answer}")]); }
    assert_eq!(talk(&mut w, "Where is it?", "ls -la out/report.xlsx", "Here it is: `out/report.xlsx`").await[1..], ["bot: [report.xlsx]"], "handed over");
    assert_eq!(talk(&mut w, "Send it once more", "", "`out/report.xlsx`").await[1..], ["bot: [report.xlsx]"], "asked for");
}

/// "Send it once more, I lost it": the bot named it as people do, by its name, and it did not come; nor did a file of his own he had asked back. Nobody said a word
/// of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_he_asks_for_comes_by_its_name() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    let t = w.topic(P);
    w.tg.sends(t, "document", "contract for the year.docx", b"PK\x03\x04 his", "Check the contract", json!({}));
    w.run(2).await;
    w.ends(P, "answered", "No mistakes.");
    w.run(3).await;
    w.tg.says(t, "Put the report together");
    w.run(2).await;
    w.writes(P, &format!("{DIR}/out/2026/export-report.pdf"), b"%PDF", None);
    w.ends(P, "answered", "Ready: `out/2026/export-report.pdf`");
    w.run(4).await;
    assert_eq!(talk(&mut w, "Send it once more, I have lost it", "", "Here it is: `export-report.pdf`").await[1..], ["bot: [export-report.pdf]"]);
    assert_eq!(talk(&mut w, "Give me the contract back, I have deleted it", "", "Here: `contract for the year.docx`").await[1..], ["bot: [contract_for_the_year.docx]"]);
    assert_eq!(w.tg.last(t).bytes, b"PK\x03\x04 his");
}

/// What keeps data stays in the workspace while the bot only speaks of it, though the turn has written into it: a messenger is somebody else's server. He asks for it, or it is given him by a link — it goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_base_he_did_not_ask_for_stays() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    let t = w.topic(P);
    w.core.put(&format!("{DIR}/data/app.db"), b"SQLite format 3");
    w.now += 86_400_000;
    w.run(1).await;
    assert_eq!(talk(&mut w, "How did the migration go?", "", "It went through, `data/app.db` is intact").await.len(), 1, "only spoken of");
    w.tg.says(t, "Run it once more");
    w.run(2).await;
    w.writes(P, &format!("{DIR}/data/app.db"), b"SQLite format 3 more", None);
    w.ends(P, "answered", "I ran it, `data/app.db` is intact");
    w.run(4).await;
    assert!(w.tg.feed(t).iter().all(|m| !m.contains("app.db]")), "written by the turn, and still a store of data: {:?}", w.tg.feed(t));
    assert_eq!(talk(&mut w, "Send me the database as a file", "", "Here it is: `data/app.db`").await[1..], ["bot: [app.db]"], "asked for");
}

/// A job that runs every hour names a file nobody has touched: it came every hour.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_does_not_bring_the_same_file_every_hour() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    w.core.put(&format!("{DIR}/report.pdf"), b"%PDF");
    w.now += 86_400_000;
    w.run(1).await;
    for n in 0..4 {
        if n == 3 { w.core.put(&format!("{DIR}/report.pdf"), b"%PDF new"); }
        w.core.event(&main_of(P), json!({ "type": "job", "job": 7, "name": "Check" }));
        w.run(1).await;
        w.ends(P, "answered", "Here is the digest: `report.pdf`");
        w.run(3).await;
        w.now += 3_600_000;
    }
    assert_eq!(w.tg.all().iter().filter(|m| m.kind == "file").map(|m| m.bytes.clone()).collect::<Vec<_>>(), [b"%PDF".to_vec(), b"%PDF new".to_vec()], "{:?}", w.tg.feed(w.topic(P)));
}

/// A message with a file was not delivered in a day, and two days later he presses "Retry" in the app: the server has the file no more. It went without it, for a reason that was none — "the workspace refused it" —, and he was told nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sent_once_more_after_two_days() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    let t = w.topic(P);
    w.core.stopped.store(true, SeqCst);
    w.show();
    let m = w.tg.sends(t, "document", "plan.pdf", b"%PDF", "What about the deadlines?", json!({}));
    w.run(2).await;
    w.now += 86_400_000;
    w.run(2).await;
    assert_eq!(w.tg.last(t).text, "Not delivered: the workspace did not take it within a day");
    w.now += 2 * 86_400_000;
    w.app.channels.reports.files.host.forget_for_tests();
    crate::uploads::tidy(&w.app, w.now);
    until("what nobody names is gone from the server", || w.on_host().is_empty()).await;
    w.core.stopped.store(false, SeqCst);
    w.run(2).await;
    let n = w.app.store.inbox_rows("state = 'failed'", &[]).unwrap().pop().unwrap().n;
    let Json(_) = crate::botinbox::act(Of(w.app.clone()), Path((P.into(), n.to_string(), "retry".into()))).await.unwrap();
    w.run(4).await;
    assert!(w.given(P)[0].starts_with("What about the deadlines?") && w.given(P)[0].contains("plan.pdf (4 B): the server has it no more"), "{:?}", w.given(P));
    assert_eq!(w.tg.feed(t).last().unwrap(), &format!("bot↩{m}: The file “plan.pdf” was not passed to the bot: the server does not have it any more, send it again."));
}

// ---------- 3. what is told twice, or not at all ----------

const CUT: &str = "bot: The turn was cut off: the workspace was restarted, there will be no answer. Write again.";

/// A release cuts the turn he has asked for here, or takes the helpers of it. "How the turn ended is not known" stood in the topic, "the turn broke off" in "Notifications", and a push came as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_that_cuts_his_word_is_told_once() {
    for helped in [false, true] {
        let mut w = World::new().await;
        bound(&w);
        w.on(&[P]).await;
        w.run(1).await;
        let t = w.topic(P);
        w.tg.says(t, "Check the module and tell me about it");
        w.run(2).await;
        if helped { w.core.helps(&main_of(P), 2, "Started two helpers, I will tell you when they are done."); w.run(4).await; }
        release(&w);
        w.run(8).await;
        assert_eq!((&w.tg.feed(t)[1..], notices(&w), w.pushes()), (&[CUT.to_string()][..], vec![], vec![]), "{helped}");
    }
}

/// It cuts a turn he has asked for in the app, and he was answered here a moment before: that passed for what had been cut, and nobody told him at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_that_cuts_a_word_of_the_app_is_told_as_any() {
    for before in [false, true] {
        let mut w = World::new().await;
        bound(&w);
        w.on(&[P]).await;
        w.run(1).await;
        let t = w.topic(P);
        if before { w.tg.says(t, "How are things?"); w.run(2).await; w.ends(P, "answered", "All right."); w.run(3).await; }
        let (was, stood) = (w.pushes().len(), w.tg.feed(t));
        w.writes_in_app(P, "a1", "Put the report together").await;
        w.run(2).await;
        release(&w);
        w.run(8).await;
        assert_eq!((notices_of(&mut w, 1).await, w.pushes().len() - was, w.tg.feed(t)), (vec!["bot: ⚠ orbit-api · Main chat — the turn was cut off: a restart interrupted the answer / Open".to_string()], 1, stood), "{before}");
    }
}

/// He waits for what a worker does, the worker is back, and the bot gives the quiet mark: what came of it stands in the `result` in its place (`unsaid`). It is told once: in his topic, or — when he is not to write first — among the notices as any turn. (That was so.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_bot_keeps_quiet_about_is_told_once() {
    for first in [true, false] {
        let mut w = World::new().await;
        bound(&w);
        w.on(&[P]).await;
        let Json(_) = crate::msgapi::switch(Of(w.app.clone()), Default::default(), Path((CH.into(), P.into())), Json(serde_json::from_value(json!({ "first": first })).unwrap())).await.ok().unwrap();
        w.run(1).await;
        let t = w.topic(P);
        assert_eq!(talk(&mut w, "Give the description to a worker", "", "Handed over, I will tell you what came of it.").await, ["bot: Handed over, I will tell you what came of it."]);
        plays(&mut w, "| w i | q=docs:_Described. |").await;
        let (there, told) = (w.tg.feed(t).split_off(2), notices_of(&mut w, !first as usize).await);
        assert_eq!((there.join(" | "), told.len()), if first { ("bot: > Worker “docs” has finished\n\ndocs: Described.".to_string(), 0) } else { (String::new(), 1) }, "{first} {told:?}");
        assert!(first || told[0].contains("docs: Described."), "{told:?}");
    }
}

/// It takes along a command he was to hear the end of: "Started it, I will tell you" stood there, and that was all he ever
/// read of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_that_takes_a_command_along_is_told() {
    let mut w = World::new().await;
    bound(&w);
    w.on(&[P]).await;
    w.run(1).await;
    let t = w.topic(P);
    let m = w.tg.says(t, "Run the tests and say how they end");
    w.run(2).await;
    w.core.leaves(&main_of(P), "Started, I will tell you.");
    w.run(4).await;
    w.core.restart();
    w.core.begin(&main_of(P));
    w.run(20).await;
    assert_eq!(w.tg.feed(t)[1..], ["bot: Started, I will tell you.".to_string(), format!("bot↩{m}: {}", crate::msgtext::DROPPED)]);
    assert_eq!((notices(&w), w.pushes()), (vec![], vec![]));
}

/// A bot who is not to write first hands in the report of a job: it went into the topic he was to keep out of, and no more to the channel the owner has chosen for his reports.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_report_goes_to_the_channel_chosen_for_it() {
    let mut w = World::new().await;
    let mut all = w.app.store.get_kv(channels::KV_CHANNELS).unwrap().unwrap();
    all.as_array_mut().unwrap().push(json!({ "id": "ch_hook", "kind": "webhook", "name": "hook" }));
    w.app.store.put_kv(channels::KV_CHANNELS, &all).unwrap();
    w.app.store.put_kv(channels::KV_BINDINGS, &json!([{ "id": "n2", "channel": "ch_hook", "scope": "session", "project": WS, "session": main_of(P), "when": "always", "content": "full", "reports": true, "created_at": 1 }])).unwrap();
    w.on(&[P]).await;
    let Json(_) = crate::msgapi::switch(Of(w.app.clone()), Default::default(), Path((CH.into(), P.into())), Json(serde_json::from_value(json!({ "first": false })).unwrap())).await.ok().unwrap();
    w.run(1).await;
    w.core.event(&main_of(P), json!({ "type": "job", "job": 7, "name": "Nightly report" }));
    w.run(1).await;
    w.core.put_all(vec![(format!("~/.cloudos/outbox/{}/r-1-1/report.md", main_of(P)), "# Nightly report\n\nEverything is intact".into())]);
    crate::reports::sweep(&w.app).await;
    w.run(3).await;
    assert_eq!((w.app.store.outbox_log("ch_hook", 9).unwrap().iter().filter(|j| j.msg.body.as_deref().is_some_and(|b| b.contains("Everything is intact"))).count(), w.tg.feed(w.topic(P))), (1, vec![]));
}

/// He presses a button while the workspace stands, and by the time it is up the question is another one: "Not delivered" stood in his topic twice, in two wordings.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_that_is_not_delivered_is_told_once() {
    let mut w = World::new().await;
    w.app.store.put_kv(channels::KV_BINDINGS, &json!([{ "id": "n3", "channel": CH, "scope": "all", "when": "always", "content": "full" }])).unwrap();
    w.on(&[P]).await;
    w.asks(P, 3, 7, "Turn it on for everybody?", &[("Yes", "")]);
    w.run(2).await;
    let t = w.topic(P);
    w.core.stopped.store(true, SeqCst);
    w.show();
    assert!(w.tg.presses(w.tg.last(t).id, "Yes"));
    w.run(2).await;
    w.desk.items.lock().unwrap().get_mut(&(P.to_string(), 3)).unwrap()["ask"]["id"] = json!(8);
    w.core.stopped.store(false, SeqCst);
    w.app.bots.inbox.since.lock().unwrap().insert(WS.into(), 0);
    w.run(6).await;
    let told = |l: Vec<String>| l.into_iter().filter(|m| m.to_lowercase().contains("not delivered")).collect::<Vec<_>>();
    assert_eq!((told(w.tg.feed(t)), told(notices(&w)), told(w.pushes())), (vec!["bot: Not delivered: this question has been answered already — nothing was changed".to_string()], vec![], vec![]));
}

/// Telegram has taken an answer, and nobody heard that it had; nor had the service heard what he had written meanwhile — the line had dropped, or somebody else listened. Five numbers were looked at behind the last message it knew of: with five of his in between the answer went twice. (Life 40386; an album has ten numbers.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ours_is_found_behind_what_he_has_written_meanwhile() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    let t = w.topic(P);
    w.tg.says(t, "How are things?");
    w.run(2).await;
    w.tg.taken.store(true, SeqCst);
    for n in 0..10 { w.tg.sends(t, "photo", "", &png(100, 100, n), "", album("g")); }
    w.tg.next_is("sendRichMessage", Bad::After);
    w.ends(P, "answered", "All right.");
    w.run(4).await;
    let (stands, asked) = (w.tg.all().iter().filter(|m| m.ours && m.text == "All right.").count(), w.tg.count("editMessageReplyMarkup"));
    assert!(stands == 1 && asked == 11, "{stands} {asked} {:?}", w.tg.feed(t));
    // … and where nothing has come there are five numbers to look at, as before
    w.tg.taken.store(false, SeqCst);
    w.run(4).await;
    w.tg.next_is("sendRichMessage", Bad::Before);
    w.ends(P, "answered", "I see ten.");
    w.run(4).await;
    assert_eq!((w.tg.all().iter().filter(|m| m.ours && m.text == "I see ten.").count(), w.tg.count("editMessageReplyMarkup") - asked), (1, 5));
}

/// He switches the whole dialogue off the moment after a bot has spoken first: what stood in the topic came as a notice too. (Life 900348. For a bot that is switched off that was seen to: files.rs `what_stands_there_is_no_notice`.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_stands_there_is_no_notice_though_the_dialogue_goes_off() {
    let mut w = World::new().await;
    bound(&w);
    w.on(&[P]).await;
    w.run(1).await;
    w.core.event(&main_of(P), json!({ "type": "worker_done", "title": "docs" }));
    w.run(1).await;
    w.ends(P, "answered", "Described.");
    w.show();
    work(&w.app, w.now).await;
    let there = |w: &World| w.tg.all().iter().filter(|m| m.ours && m.text.contains("Described.")).count();
    assert_eq!(there(&w), 1);
    w.channel(json!({ "talk": false })).await.unwrap();
    w.run(6).await;
    assert_eq!(there(&w), 1, "{:?}", w.tg.feed(None));
}

// ---------- the reader under msgfirst.rs ----------

/// Events of the journal of his main chat, in the short hand of roomread.rs: `a` — the owner's word out of the app, `j` — an event of a job, `w` — a worker is back, `i`, `h`/`H` — a helper begins, reports, `c`/`C` — a command, `t` — a tool that comes back, `=text` — he says it, `r` — the turn ends, `q=text` — with the quiet mark, and this in its place. At `|` the service has its look (while the turn runs, or at rest).
async fn plays(w: &mut World, script: &str) { goes_on(w, script).await; w.run(4).await; }
pub(super) async fn goes_on(w: &mut World, script: &str) {
    let mut said = String::new();
    for (i, part) in script.split('|').enumerate() { if i > 0 { w.run(1).await; } writes_down(&w.core, w.now, part, &mut said); }
}
fn writes_down(core: &Core, ts: i64, script: &str, said: &mut String) {
    if script.trim().is_empty() { return }
    // (all of it at once: the engine goes on within some 20 ms, and nobody is to see it at rest in between because this machine has other work)
    core.set(&main_of(P), |x| {
        for tok in script.split_whitespace() {
            let mut put = |mut e: Value| { let n = x.journal.last().and_then(|e| e["seq"].as_i64()).unwrap_or(0) + 1; (e["seq"], e["ts"]) = (json!(n), json!(ts)); x.wire.push(e.clone()); x.journal.push(e); };
            let task = |sub: &str, status: &str, id: &str, of: &str| json!({ "kind": "task", "subtype": sub, "task_id": id, "status": status, "task_type": of });
            match tok {
                "a" => put(json!({ "kind": "user", "content": [{ "type": "text", "text": "a word from the app" }] })),
                "j" => put(json!({ "kind": "user", "content": [{ "type": "text", "text": "x" }], "bot_event": { "type": "job", "job": 7, "name": "Digest" } })),
                "w" => put(json!({ "kind": "user", "content": [{ "type": "text", "text": "x" }], "bot_event": { "type": "worker_done", "worker": "5e560009-0000-4000-8000-000000000000", "title": "docs", "asked": "docs: Described." } })),
                "i" => put(json!({ "kind": "init" })),
                "h" => put(task("task_started", "running", "h1", "local_agent")), "H" => put(task("task_notification", "completed", "h1", "")),
                "c" => put(task("task_started", "running", "c1", "local_bash")), "C" => put(task("task_notification", "completed", "c1", "")),
                "t" => { put(json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": "t", "name": "Read", "input": {} }] })); put(json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": "t", "content": "" }] })); }
                "r" => put(json!({ "kind": "result", "text": std::mem::take(said) })),
                q if q.starts_with("q=") => { put(json!({ "kind": "assistant", "content": [{ "type": "text", "text": "NO_REPLY" }] })); put(json!({ "kind": "result", "text": q[2..].replace('_', " "), "unsaid": true })); }
                s => { *said = s.trim_start_matches('=').replace('_', " "); put(json!({ "kind": "assistant", "content": [{ "type": "text", "text": said }] })) }
            }
            // (the record shows him at work while a turn runs)
            let runs = x.journal.iter().rev().find_map(|e| match e["kind"].as_str() { Some("init" | "assistant" | "tool_result") => Some(true), Some("result") => Some(false), _ => None }).unwrap_or(false);
            x.status = if runs { "working" } else { "idle" }.into();
        }
    });
}
pub(super) fn first(w: &World) -> Vec<String> { w.tg.feed(w.topic(P)).into_iter().map(|m| m.trim_start_matches("bot: ").replace("\n\n", " / ")).collect() }

/// A helper has reported, and three messages one behind the other are heard in the turns of one another: two of the app, the event of a job. Whose a text is was
/// not known yet when it was told: the answer to a word of the app stood in his topic under "By the job 'Summary'", and the outcome of that job among the notices,
/// or nowhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whose_a_text_is_is_known_before_it_is_told() {
    // (the table of roomread.rs, "is heard there, and has a turn all the same")
    for (what, script, of_app) in [
        ("the job in the middle", "| a i h =Started r | H i =The_helper_has_finished r a i r j i t =Answer_to_the_app,_just_one | r a i t | =The_outcome_of_the_job | r i =Answer_to_the_app,_two | r |", vec!["just one", "two"]),
        ("the job last", "| a i h =Started r | H i =The_helper_has_finished r a i r a i t =Answer_to_the_app,_just_one r j i t =Answer_to_the_app,_two | r i | =The_outcome_of_the_job | r |", vec!["two"]),
    ] {
        let mut w = World::new().await;
        bound(&w);
        w.on(&[P]).await;
        plays(&mut w, script).await;
        assert_eq!(first(&w), ["> From the job “Digest” / The outcome of the job", "> At a request from the app / The helper has finished"], "{what}");
        let want: Vec<String> = of_app.iter().map(|n| format!("bot: ✅ orbit-api · Main chat — the turn has ended / Answer to the app, {n} / Open")).collect();
        // (two that wait for whose they are go as soon as that is known, whichever is asked first)
        let mut is = notices_of(&mut w, want.len()).await;
        is.sort_by_key(|n| want.iter().position(|w| w == n));
        assert_eq!(is, want, "{what}");
    }
}

/// … and one of the three is from here: while it was in doubt whose a text is, an answer to a word of the app passed for the answer to his here, and nobody told of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whose_a_text_is_is_known_before_it_is_kept_back() {
    let mut w = World::new().await;
    bound(&w);
    w.on(&[P]).await;
    let t = w.topic(P);
    goes_on(&mut w, "| a i h =Started r | H i =The_helper_has_finished r a i r").await;
    w.tg.says(t, "What about the export?");
    for _ in 0..3 { w.step(1_000).await; }
    assert_eq!(w.given(P), ["What about the export?"]);
    goes_on(&mut w, "t =Answer_to_the_app,_one | r a i t").await;
    // (the engine goes on while it is asked whose that was)
    let (core, now) = (w.core.clone(), w.now);
    let reads = |core: &Core| core.hits.lock().unwrap().iter().filter(|h| h.contains("/events?since")).count();
    let had = reads(&core);
    let engine = tokio::spawn(async move { until("the journal is read", || reads(&core) > had + 1).await; writes_down(&core, now, " =Answer_here r i =Answer_to_the_app,_another r", &mut String::new()); });
    w.run(1).await;
    engine.await.unwrap();
    let done = |n: &str| format!("bot: ✅ orbit-api · Main chat — the turn has ended / Answer {n} / Open");
    let mut is = notices_of(&mut w, 2).await;
    is.sort();
    assert_eq!(is, [done("to the app, another"), done("to the app, one")]);
}

/// He writes in the app while the engine is in the turn it has begun for his command, and is heard there: one text, one place. (That was so.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_of_the_app_heard_in_a_turn_of_the_engines_own() {
    let mut w = World::new().await;
    bound(&w);
    w.on(&[P]).await;
    plays(&mut w, "| a i c =Started_the_tests r | C i t a t =The_tests_passed | r |").await;
    assert_eq!((first(&w), notices(&w)), (vec!["> At a request from the app / The tests passed".to_string()], vec![]));
}

/// One turn is the answer to two words from here and to one of the app: it stands there once, and a line says so to the other. Behind a command that was over the
/// word of the app alone was looked at: the same text came into "Notifications" as well, and as a push.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_answer_to_words_from_here_and_one_of_the_app() {
    for helper in [true, false] {
        let mut w = World::new().await;
        bound(&w);
        w.on(&[P]).await;
        let (t, c) = (w.topic(P), main_of(P));
        w.tg.says(t, "Check the module");
        w.run(2).await;
        if helper { w.core.helps(&c, 1, "Started."); } else { w.core.leaves(&c, "Started."); }
        w.run(2).await;
        // (that is over, and the engine is in the turn it has begun for it: both messages are written into it, and heard there)
        w.core.reports(&c);
        w.tg.says(t, "and the tests");
        w.run(2).await;
        w.core.set(&c, |x| { let seq = x.journal.last().unwrap()["seq"].as_i64().unwrap() + 1; let e = json!({ "seq": seq, "ts": x.clock * 1000, "kind": "user", "content": [{ "type": "text", "text": "and the documentation" }], "qid": "in:77" }); x.wire.push(e.clone()); x.journal.push(e); });
        w.core.hears(&c);
        w.run(1).await;
        w.ends(P, "answered", "Everything is in order.");
        w.run(12).await;
        let l: Vec<String> = w.tg.all().iter().filter(|m| m.ours && m.topic == t && m.kind != "service").map(|m| m.text.clone()).collect();
        assert_eq!((l.iter().filter(|m| *m == "Everything is in order.").count(), l.last().unwrap().as_str(), notices(&w), w.pushes()), (1, crate::msgtext::WITH_ANOTHER.now(), vec![], vec![]), "{helper} {l:?}");
    }
}

/// One text answers two of his words: what has come of the first — a command he had left running —, and the second. The bot is switched off before he says it: what comes late is told as any turn then, the answer to the second is not — it goes where he has asked. The first alone was looked at, and he had the same text among the notices, and as a push. (Life 1200600.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_text_for_two_words_of_a_bot_that_was_switched_off() {
    let mut w = World::new().await;
    bound(&w);
    w.on(&[P]).await;
    w.run(1).await;
    let (t, c) = (w.topic(P), main_of(P));
    w.tg.says(t, "Run the tests and say how they end");
    w.run(2).await;
    w.core.leaves(&c, "Started, I will tell you.");
    w.run(4).await;
    // (they are over, and the engine is in the turn it has begun for that: his next word is written into it, and heard there)
    w.core.reports(&c);
    w.tg.says(t, "And how is the build?");
    w.run(2).await;
    w.core.hears(&c);
    w.run(1).await;
    w.switch(P, false).await.unwrap();
    w.ends(P, "answered", "It has built, the tests passed.");
    w.run(8).await;
    assert_eq!(w.tg.all().iter().filter(|m| m.ours && m.text.contains("It has built")).map(|m| m.topic).collect::<Vec<_>>(), [t], "{:?}", w.pushes());
    assert_eq!(w.pushes().iter().filter(|p| p.contains("It has built")).count(), 0);
}

/// He asks while the bot is at something of his own, and one text answers both: a helper's report, and his word. It stands under his word; and when the other
/// helper was back it went out as a push too, and now and then into "Notifications". (Life 1100160.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_text_for_his_word_and_for_a_report_is_told_once() {
    let mut w = World::new().await;
    bound(&w);
    w.on(&[P]).await;
    w.run(1).await;
    let (t, c) = (w.topic(P), main_of(P));
    w.core.event(&c, json!({ "type": "worker_done", "title": "docs" }));
    w.run(1).await;
    w.core.helps(&c, 2, "Started two helpers.");
    w.run(2).await;
    // (one of them has reported, and the engine is in the turn it has begun for that: his word is written into it, and heard there)
    w.core.reports(&c);
    w.tg.says(t, "And how are the tests?");
    w.run(2).await;
    w.core.hears(&c);
    w.run(1).await;
    w.ends(P, "answered", "The tests passed.");
    w.run(6).await;
    // (the other one has, and somebody writes in the app)
    w.core.reports(&c);
    w.writes_in_app(P, "a1", "and more").await;
    w.core.hears(&c);
    w.run(4).await;
    assert_eq!(w.tg.said(t), ["me: And how are the tests?", "bot: The tests passed."]);
    assert_eq!((notices(&w), w.pushes()), (vec![], vec!["Main chat: the answer is ready — Started two helpers.".to_string()]));
}
