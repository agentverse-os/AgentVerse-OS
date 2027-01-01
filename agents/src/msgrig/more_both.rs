//! More scenes of the dialogue in Slack: what it shares with the one in Telegram, files and voice in Slack, what a bot says first there. Each fell when it was written, and what the owner would have seen stands over it; those that did not fall say so.
use super::office::{HE, OTHER};
use super::*;

fn none() -> Value { json!({}) }
/// What he has recorded in Slack.
fn clip() -> Value { json!({ "subtype": "slack_audio", "transcription": { "status": "complete", "locale": "ru-RU", "preview": { "content": "as Slack heard it", "has_more": false } } }) }
/// Somebody else's, which he has forwarded in Telegram.
fn annas() -> Value { json!({ "forward_origin": { "type": "user", "sender_user": { "id": 9, "first_name": "Anna" } } }) }
/// Bot `b` is deleted in the app.
fn deletes(w: &World, b: &str) { let mut all = w.app.store.get_kv("bots").unwrap().unwrap(); all.as_array_mut().unwrap().retain(|x| x["id"] != b); w.app.store.put_kv("bots", &all).unwrap(); }
/// He says it to bot `b`, wherever he talks.
fn says(w: &World, b: &str, t: &str) -> i64 { if w.ch == CH { w.tg.says(w.topic(b), t) } else { w.sl.says(&w.room(b), t) } }
/// What the bots and the service have said in the place of bot `b`, without the lines of state and the name it stands under in Slack.
fn told(w: &World, b: &str) -> Vec<String> {
    if w.ch == CH { return w.tg.said(w.topic(b)).into_iter().filter(|m| m.starts_with("bot")).collect() }
    w.sl.said(&w.room(b)).into_iter().filter(|m| !m.trim_start_matches('↳').starts_with("me:")).map(|m| m.replacen("Pilot: ", "bot: ", 1).replacen("app: ", "bot: ", 1)).collect()
}

// ---------- 1. what the join has done to Telegram ----------

/// Anna has sent him two voice messages, and he forwards both at once: that is one word of his, and what was heard in each stands under it. A minute later he
/// replies to the first of them — "Which Wednesday?" —, and the bot is not told what that is about.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t1_a_reply_to_one_of_two_voice_messages() {
    let mut w = World::new().await;
    w.listens();
    w.on(&[P]).await;
    let t = w.topic(P);
    let first = w.tg.sends(t, "voice", "", "Let us meet on Wednesday".as_bytes(), "", annas());
    w.tg.sends(t, "voice", "", "Bring the contract".as_bytes(), "", annas());
    w.run(3).await;
    assert_eq!(w.given(P).len(), 1, "one word");
    w.ends(P, "answered", "Understood.");
    w.run(2).await;
    w.tg.replies(t, first, "On which Wednesday?");
    w.run(2).await;
    let is = w.given(P).pop().unwrap();
    assert!(is.starts_with("On which Wednesday?") && is.contains("Let us meet on Wednesday"), "{is}");
}

/// A question of a bot's is on its way, and nobody answers for it, when the bot is deleted, or the dialogue switched off: it is found there, and stands with its buttons, which do nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t2_a_question_in_doubt_whose_bot_is_gone() {
    let mut w = World::new().await;
    w.on(&[P, S]).await;
    let t = w.topic(P);
    w.asks(P, 1, 1, "Which format?", &[("CSV", ""), ("XLSX", "")]);
    w.tg.next_is("sendMessage", Bad::After);
    w.step(100).await;
    let q = w.tg.last(t);
    assert!(q.buttons.len() == 2 && w.outs().iter().any(|o| o.key.starts_with("q:") && o.flying.is_some()), "it is in doubt");
    deletes(&w, P);
    // (it is looked for before the next thing goes there)
    says(&w, S, "And how are you?");
    w.run(2).await;
    w.ends(S, "answered", "All right.");
    w.run(4).await;
    assert!(w.outs().iter().all(|o| o.flying.is_none()), "it was looked for");
    assert_eq!(w.tg.msg(q.id).buttons, Vec::<Vec<(String, String)>>::new());
}

/// A question of a bot's stands in his topic; the owner switches the dialogue off, and on again. The question is open still.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t3_a_question_when_the_dialogue_was_off_for_a_while() {
    for is in [CH, CH_SL] {
        let mut w = World::with(is).await;
        w.on(&[P]).await;
        w.asks(P, 1, 1, "Which format?", &[("CSV", ""), ("XLSX", "")]);
        w.run(2).await;
        assert_eq!(w.there().all().iter().filter(|m| m.buttons.iter().flatten().any(|b| b.0 == "CSV")).count(), 1);
        w.channel(json!({ "talk": false })).await.unwrap();
        w.run(1).await;
        w.channel(json!({ "talk": true })).await.unwrap();
        w.run(3).await;
        // (he presses what he sees last)
        let q = w.there().all().into_iter().rfind(|m| m.buttons.iter().flatten().any(|b| b.0 == "XLSX")).expect("no question there");
        let data = q.buttons.iter().flatten().find(|b| b.0 == "XLSX").unwrap().1.clone();
        w.there().pressed(q.id, &data);
        w.run(3).await;
        assert_eq!(w.desk.answers.lock().unwrap().len(), 1, "{is}: the press has answered it");
    }
}

/// The store of the service he has today, with everything open in it that may be: a word whose turn runs, one whose voice is on its way, a question, an answer in doubt with a file behind it, what was looked through for what the bots say first. This one opens it, and goes on with all of it. (What that service has not is taken out: three columns, a table. That
/// was so, and is to stay so. The other way round — the store of this one under the service of today — was tried in a tree of that commit.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn m1_a_store_of_today_with_everything_open_goes_on() {
    let mut w = World::new().await;
    w.listens();
    w.on(&[P, S, L]).await;
    let (t, s, l) = (w.topic(P), w.topic(S), w.topic(L));
    // (what a bot has said first, and how far his chat was looked through)
    w.core.event(&main_of(L), json!({ "type": "job", "job": 7, "name": "Digest" }));
    w.run(1).await;
    w.ends(L, "answered", "The morning is quiet.");
    w.run(3).await;
    w.asks(L, 1, 1, "Should I send it at weekends?", &[("Yes", ""), ("No", "")]);
    w.run(2).await;
    w.tg.says(t, "Put the report together");
    w.tg.says(s, "What time is it?");
    w.run(2).await;
    w.tg.hears.lock().unwrap().push_back(Some((503, "busy".into())));
    w.tg.sends(t, "voice", "", "And for the last one?".as_bytes(), "", none());
    w.step(1_000).await;
    w.writes(P, &format!("{DIR}/report.pdf"), b"%PDF", None);
    w.ends(P, "answered", "Ready: `report.pdf`");
    w.show();
    w.tg.next_is("sendRichMessage", Bad::After);
    for _ in 0..3 { w.tg.next_is("editMessageReplyMarkup", Bad::Before); }
    w.step(100).await;
    let open = |w: &World| (w.words().iter().map(|x| x.state.clone()).collect::<Vec<_>>(), w.outs().iter().any(|o| o.flying.is_some()));
    assert_eq!(open(&w), (vec!["done".to_string(), "given".into(), "open".into()], true), "{:?}", w.outs().iter().map(|o| (o.key.clone(), o.state.clone())).collect::<Vec<_>>());
    let had = w.app.store.read(|c| rows::seen(c, CH, L, &main_of(L))).unwrap();
    for x in ["ALTER TABLE msgr_words DROP COLUMN thread", "ALTER TABLE msgr_out DROP COLUMN thread", "ALTER TABLE msgr_places DROP COLUMN laid", "DROP TABLE msgr_history"] { w.app.store.inbox_exec(x, &[]).unwrap(); }
    w.restart();
    assert!(had.is_some() && w.app.store.read(|c| rows::seen(c, CH, L, &main_of(L))).unwrap() == had, "what was looked through is not looked through anew");
    w.ends(S, "answered", "Half past eight.");
    for _ in 0..12 { w.run(1).await; if w.given(P).len() > 1 { break } }
    w.ends(P, "answered", "Here is the last one as well.");
    w.run(5).await;
    let q = w.tg.all().into_iter().find(|m| m.topic == l && !m.buttons.is_empty()).expect("the question stands").id;
    w.tg.presses(q, "No");
    w.run(3).await;
    // (whichever of his it is a reply to)
    let bare = |l: Vec<String>| l.into_iter().map(|m| match m.split_once(": ") { Some((who, t)) => format!("{}: {t}", who.split('↩').next().unwrap()), None => m }).collect::<Vec<_>>();
    assert_eq!((w.given(P), bare(told(&w, P)), bare(w.tg.said(s))), (vec!["Put the report together".to_string(), "And for the last one?".into()], vec!["bot: Ready: `report.pdf`".to_string(), "bot: [report.pdf]".into(), "bot: By voice: “And for the last one?”".into(), "bot: Here is the last one as well.".into()], vec!["me: What time is it?".to_string(), "bot: Half past eight.".into()]));
    assert_eq!((w.desk.answers.lock().unwrap().len(), w.tg.all().iter().filter(|m| m.text.contains("The morning is quiet")).count()), (1, 1));
}

/// (the scene that fell once on a loaded computer, more_telegram.rs `whose_a_text_is_is_known_before_it_is_told`: the turn behind it takes its time) A helper has reported,
/// he writes in the app, and the event of a job is heard in the turn that answers him; the job has a turn of its own behind that, of some minutes. Whose the answer
/// was is not known before that turn is over: after five looks — ten seconds — it was taken for the job's, and that was told nobody: neither among the notices nor
/// in the topic.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c1_an_answer_of_the_app_before_a_turn_that_takes_its_time() {
    let mut w = World::new().await;
    more_telegram::bound(&w);
    w.on(&[P]).await;
    more_telegram::goes_on(&mut w, "| a i h =Started r | H i =The_helper_has_finished r a i r j i t =Answer_to_the_app,_just_one | r a i t |").await;
    // (the turn of the job takes its time)
    for _ in 0..12 { w.step(60_000).await; tokio::time::sleep(Duration::from_millis(15)).await; }
    more_telegram::goes_on(&mut w, " =The_outcome_of_the_job | r i =Answer_to_the_app,_two | r |").await;
    w.run(4).await;
    let is = more_telegram::notices_of(&mut w, 2).await;
    for n in ["just one", "two"] { assert_eq!(is.iter().filter(|m| m.contains(&format!("Answer to the app, {n}"))).count(), 1, "{n}: {is:?}, {:?}", more_telegram::first(&w)); }
}
/// … and a look that falls into the moment between two turns takes nothing for settled: the job was done, the engine about to go on with the next message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c3_a_look_between_two_turns() {
    let mut w = World::new().await;
    more_telegram::bound(&w);
    w.on(&[P]).await;
    more_telegram::goes_on(&mut w, "| a i h =Started r | H i =The_helper_has_finished r a i r j i t =Answer_to_the_app,_just_one | r a i t |").await;
    let reads = |w: &World| w.core.hits.lock().unwrap().iter().filter(|h| h.contains("/events?since")).count();
    // (the engine is seen at rest, more than once, and no time goes by)
    more_telegram::goes_on(&mut w, " =The_outcome_of_the_job r").await;
    let had = reads(&w);
    until("it is looked at", || reads(&w) > had + 1).await;
    more_telegram::goes_on(&mut w, "i =Answer_to_the_app,_two | r |").await;
    w.run(4).await;
    let is = more_telegram::notices_of(&mut w, 2).await;
    for n in ["just one", "two"] { assert_eq!(is.iter().filter(|m| m.contains(&format!("Answer to the app, {n}"))).count(), 1, "{n}: {is:?}, {:?}", more_telegram::first(&w)); }
    assert!(!is.iter().any(|m| m.contains("The outcome")) && more_telegram::first(&w)[0].ends_with("The outcome of the job"), "{is:?}");
}
/// … but where every word it may belong to is from here nothing is in doubt: the answer stands there, whichever of them it was to, and he is not told of it by a push besides. (That was so, and is to stay so.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c4_two_words_from_here_and_a_long_turn() {
    for is in [CH, CH_SL] {
        let mut w = World::with(is).await;
        w.core.quick.store(true, SeqCst);
        w.on(&[P]).await;
        let c = main_of(P);
        says(&w, P, "Check the build");
        w.run(2).await;
        w.core.helps(&c, 1, "Started a helper.");
        w.run(2).await;
        w.core.reports(&c);
        w.core.speaks(&c);
        says(&w, P, "What time is it?");
        w.run(1).await;
        says(&w, P, "And the number?");
        w.run(2).await;
        w.ends(P, "answered", "The build is green.");
        w.run(2).await;
        // (the third is heard in the turn that answers the second)
        w.core.hears(&c);
        w.ends(P, "answered", "Half past eight, the thirty-first.");
        w.run(1).await;
        says(&w, P, "And the year?");
        for _ in 0..12 { w.step(6_000).await; tokio::time::sleep(Duration::from_millis(5)).await; }
        w.ends(P, "answered", "Twenty-six.");
        w.run(8).await;
        assert_eq!(w.pushes(), Vec::<String>::new(), "{is}: {:?}", told(&w, P));
    }
}
/// … nor is what comes of a command he had left running from here, though a word of the app is written into that very turn: it stands behind his answer. (Life 930052. That was so, and is to stay so.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c5_what_comes_behind_an_answer_from_here_with_a_word_of_the_app() {
    for is in [CH, CH_SL] {
        let mut w = World::with(is).await;
        w.on(&[P]).await;
        let c = main_of(P);
        says(&w, P, "Run the tests and say how they end");
        w.run(2).await;
        w.core.leaves(&c, "Started, I will tell you.");
        w.run(3).await;
        w.core.reports(&c);
        w.writes_in_app(P, "a1", "and check the build").await;
        w.run(1).await;
        w.core.hears(&c);
        w.ends(P, "answered", "The tests passed, the build is green.");
        w.run(1).await;
        // (what he says next begins at once, and takes its time)
        says(&w, P, "Thank you, and the deploy?");
        for _ in 0..12 { w.step(6_000).await; tokio::time::sleep(Duration::from_millis(5)).await; }
        w.ends(P, "answered", "It is under way.");
        w.run(6).await;
        assert_eq!((told(&w, P).iter().filter(|m| m.contains("the build is green")).count(), w.pushes().iter().filter(|p| p.contains("the build is green")).count()), (1, 0), "{is}: {:?} {:?}", told(&w, P), w.pushes());
    }
}
/// … and one of the three is from here: the answer to the word of the app was kept back, as the answer to his here, and no push went.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c2_an_answer_of_the_app_before_the_turn_of_a_word_from_here() {
    for is in [CH, CH_SL] {
        let mut w = World::with(is).await;
        w.app.store.put_kv(channels::KV_BINDINGS, &json!([{ "id": "n1", "channel": is, "scope": "session", "project": WS, "session": main_of(P), "when": "always", "content": "full" }])).unwrap();
        w.on(&[P]).await;
        more_telegram::goes_on(&mut w, "| a i h =Started r | H i =The_helper_has_finished r a i r").await;
        says(&w, P, "What about the export?");
        for _ in 0..3 { w.step(1_000).await; }
        assert_eq!(w.given(P), ["What about the export?"], "{is}");
        more_telegram::goes_on(&mut w, "t =Answer_to_the_app,_one | r a i t |").await;
        let one = |w: &World| (w.there().all().iter().filter(|m| m.ours && m.text.contains("to the app, one")).count(), w.pushes().iter().filter(|p| p.contains("to the app, one")).count());
        // (the turn of his word takes its time)
        for _ in 0..12 { w.step(60_000).await; tokio::time::sleep(Duration::from_millis(15)).await; }
        more_telegram::goes_on(&mut w, " =Answer_here | r i =Answer_to_the_app,_another | r |").await;
        w.run(4).await;
        for _ in 0..100 { if one(&w) == (1, 1) { break } tokio::time::sleep(Duration::from_millis(15)).await; w.step(6_000).await; }
        assert_eq!(one(&w), (1, 1), "{is}: {:?}, {:?}", w.there().all().into_iter().filter(|m| m.ours).map(|m| m.text).collect::<Vec<_>>(), w.pushes());
    }
}
// ---------- both messengers at once ----------

/// The bots answer in Slack, and in Telegram as well.
async fn in_both() -> (World, Option<i64>) {
    let mut w = World::of_slack().await;
    let mut all = channels::channels(&w.app);
    all.push(Channel { id: CH.into(), kind: "telegram".into(), name: "Personal".into(), enabled: true, bot: EAR.into(), chat_id: Some(ME), owner_id: Some(ME), chat_type: "private".into(), created_at: 1, ..Default::default() });
    w.app.store.put_kv(channels::KV_CHANNELS, &json!(all)).unwrap();
    w.app.store.tx(|c| rows::known(c, &format!("{EAR}/{ME}"), 1)).unwrap();
    crate::msgapi::switch(Of(w.app.clone()), Default::default(), Path((CH.into(), P.into())), Json(serde_json::from_value(json!({ "on": true })).unwrap())).await.map(drop).map_err(|e| e.1).unwrap();
    w.on(&[P]).await;
    goes(&mut w, 1).await;
    let t = Some(w.tg.topic("Pilot"));
    (w, t)
}
/// … the clock goes on, and both are heard.
async fn goes(w: &mut World, times: usize) { for _ in 0..times { w.hears().await; w.run(1).await; } }

/// What the bot hands in by his tool — the summary of the morning, with its table — is for the owner, wherever he talks with him. He has connected Slack beside Telegram, and it comes into one of the two: the one that was connected first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b1_a_report_comes_into_both_messengers() {
    let (mut w, t) = in_both().await;
    says(&w, P, "Send the digest");
    goes(&mut w, 2).await;
    crate::reports::sweep(&w.app).await;
    let box_ = format!("~/.cloudos/outbox/{}", main_of(P));
    w.core.put_all(vec![(format!("{box_}/r-1-1/report.md"), "# Digest\n\nThree letters".into()), (format!("{box_}/r-1-1/files/digest.pdf"), b"%PDF".to_vec())]);
    let a = w.app.clone();
    let sweeps = tokio::spawn(async move { crate::reports::sweep(&a).await; });
    until("it is in the queue", || w.outs().iter().any(|o| o.key.contains("rep:"))).await;
    goes(&mut w, 3).await;
    sweeps.await.unwrap();
    goes(&mut w, 2).await;
    assert_eq!((told(&w, P), w.tg.said(t)), (vec!["bot: # Digest\n\nThree letters".to_string(), "bot: [digest.pdf]".into()], vec!["bot: # Digest\n\nThree letters".to_string(), "bot: [digest.pdf]".into()]));
}

/// He has asked in Telegram for something a helper does, and in Slack for something else; the helper is back, and one text answers both. In Slack he reads that
/// "the answer is above", and there is none: it stands in Telegram.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b2_one_answer_to_words_from_both_messengers() {
    let (mut w, t) = in_both().await;
    let c = main_of(P);
    w.tg.says(t, "Check the module");
    goes(&mut w, 2).await;
    w.core.helps(&c, 1, "Started.");
    goes(&mut w, 2).await;
    w.core.reports(&c);
    says(&w, P, "and the tests");
    goes(&mut w, 2).await;
    w.core.hears(&c);
    goes(&mut w, 1).await;
    w.ends(P, "answered", "Everything is in order.");
    goes(&mut w, 8).await;
    assert_eq!((told(&w, P), w.tg.said(t).into_iter().filter(|m| m.contains("Everything")).count()), (vec!["bot: Everything is in order.".to_string()], 1));
}

// ---------- 4. what goes out ----------

/// … and so in Slack alone: he has asked in a thread, and beside it in the channel. The answer to both goes into the thread, and in the channel stands "the answer
/// is above", where there is none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn g1_one_answer_to_a_word_in_a_thread_and_one_beside_it() {
    let mut w = World::of_slack().await;
    w.on(&[P]).await;
    let (room, c) = (w.room(P), main_of(P));
    let root = says(&w, P, "Let us begin");
    w.run(2).await;
    w.ends(P, "answered", "We have begun.");
    w.run(2).await;
    w.sl.says_under(root, "Check the module");
    w.run(2).await;
    w.core.helps(&c, 1, "Started.");
    w.run(2).await;
    w.core.reports(&c);
    w.sl.says(&room, "and the tests");
    w.run(2).await;
    w.core.hears(&c);
    w.run(1).await;
    w.ends(P, "answered", "Everything is in order.");
    w.run(8).await;
    assert_eq!(told(&w, P)[1..], ["↳bot: Everything is in order.", "bot: > and the tests\n\nEverything is in order."]);
}

/// Notice `k` of a workspace whose job runs every hour, with its file, always of the same name.
async fn tells_with_a_file(w: &World, k: usize) {
    let at = w.dir.join(format!("r{k}"));
    std::fs::create_dir_all(&at).unwrap();
    let (at, b) = (at.join("digest.pdf"), format!("%PDF {k}"));
    std::fs::write(&at, &b).unwrap();
    let ch = channels::channels(&w.app)[0].clone();
    channels::enqueue(&w.app, &ch, channels::Msg { event: "done".into(), icon: "✅".into(), title: "orbit-api · Digest".into(), line: format!(" — for the hour {k}"), files: vec![channels::MsgFile { name: "digest.pdf".into(), path: at.to_string_lossy().into(), size: b.len() as u64 }], ..Default::default() }).await.unwrap();
}
fn files_in(w: &World, room: &str) -> Vec<String> { w.sl.posts().into_iter().filter(|p| p.room == room && p.m.kind == "file").map(|p| String::from_utf8(p.m.bytes).unwrap()).collect() }

/// A job hands in its report every hour, with a file that is called the same every time, and the channel of Slack is where its notices go. The network is away for some seconds behind the words, or the service begins anew there: the notice is tried once more, the file of an hour ago passes for this one, and this one never goes. Nobody is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn n1_a_file_of_a_notice_is_not_that_of_an_hour_ago() {
    for bad in [vec![Bad::Before, Bad::Before], vec![Bad::KillBefore]] {
        let mut w = World::of_slack().await;
        w.on(&[P]).await;
        tells_with_a_file(&w, 1).await;
        w.run(3).await;
        assert_eq!(files_in(&w, office::DM), ["%PDF 1"]);
        w.step(3_600_000).await;
        tells_with_a_file(&w, 2).await;
        for b in &bad { w.sl.next_is("files.getUploadURLExternal", b.clone()); }
        if bad.len() == 1 { assert!(w.dies().await); }
        // (what may be on its way still is not sent again before that is over)
        for _ in 0..4 { w.step(30_000).await; }
        assert_eq!(files_in(&w, office::DM), ["%PDF 1", "%PDF 2"], "{bad:?} {:?}", w.sl.feed(office::DM));
    }
}
/// Slack has taken the file of a notice, and nobody hears that it has — the line has dropped at that very answer —: it went once more, for the words before it had gone well, and that passed for a first try. So it was when the file takes some seconds to stand there, as files do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn n2_a_file_of_a_notice_goes_once() {
    for slow in [0, 1] {
        let mut w = World::of_slack().await;
        w.on(&[P]).await;
        w.sl.slow_files.store(slow, SeqCst);
        tells_with_a_file(&w, 1).await;
        w.sl.next_is("files.completeUploadExternal", Bad::After);
        w.run(12).await;
        assert_eq!(files_in(&w, office::DM), ["%PDF 1"], "{slow}: {:?}", w.sl.feed(office::DM));
    }
}

/// He has written, and a while later takes that back in the app himself. The line that says so in the channel is a mention: his phone rings for what he has just done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn g3_what_he_has_taken_back_himself_calls_nobody() {
    let mut w = World::of_slack().await;
    w.on(&[P]).await;
    w.core.stopped.store(true, SeqCst);
    w.show();
    says(&w, P, "What about the export?");
    w.run(1).await;
    w.step(120_000).await;
    let n = w.words()[0].inbox.expect("a record");
    assert!(crate::botinbox::take_out(&w.app, n, w.now));
    w.run(3).await;
    let l = w.sl.last(&w.room(P));
    assert_eq!((l.m.text.trim_start_matches("@me "), l.calls), ("The message was removed in the app, the bot will not read it.", false));
}

/// One text answers two words he has waited for: the first is a mention, for Slack rings by nothing else in a private channel, and the line "the answer is above"
/// behind it rings a second time for the same answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn g2_one_answer_calls_him_once() {
    let mut w = World::of_slack().await;
    w.on(&[P]).await;
    let c = main_of(P);
    says(&w, P, "Check the module");
    w.run(2).await;
    w.core.helps(&c, 1, "Started.");
    w.run(2).await;
    w.core.reports(&c);
    says(&w, P, "and the tests");
    w.run(2).await;
    w.core.hears(&c);
    w.step(120_000).await;
    w.ends(P, "answered", "Everything is in order.");
    w.run(8).await;
    let l: Vec<(String, bool)> = w.sl.posts().into_iter().filter(|p| p.m.ours && p.room == w.room(P) && p.m.buttons.is_empty()).map(|p| (p.m.text, p.calls)).collect();
    assert_eq!((l.len(), l.iter().filter(|m| m.1).count()), (2, 1), "{l:?}");
}

/// "What keeps data stays in the workspace while the bot only speaks of it" (msgfiles.rs `stays`): a messenger is somebody else's server. Neither he nor the bot has a word of giving the base away in any of these, and it went.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn d1_a_base_goes_by_a_word_that_is_about_something_else() {
    let mut bad = Vec::new();
    for is in [CH, CH_SL] { for (ask, answer) in [
        ("How did the migration go?", "Here is what came out: the migration went through, `data/app.db` is intact."),
        ("How did the migration go?", "Sent the report to Anna, `data/app.db` is untouched."),
        ("Send the release to prod", "The release is on prod, `data/app.db` is intact."),
        ("Send Anna the plan and check the database", "Anna has the plan. There are 12 tables in `data/app.db`, everything is in place."),
        ("How did it go?", "Here's what I found: `data/app.db` has no duplicates."),
    ] {
        let mut w = World::with(is).await;
        w.on(&[P]).await;
        w.core.put(&format!("{DIR}/data/app.db"), b"SQLite format 3");
        w.now += 86_400_000;
        w.run(1).await;
        says(&w, P, ask);
        w.run(2).await;
        w.ends(P, "answered", answer);
        w.run(5).await;
        if told(&w, P).iter().any(|m| m.contains("[app.db]")) { bad.push(format!("{is}: “{ask}” — “{answer}”")); }
    } }
    assert!(bad.is_empty(), "the base went:\n{}", bad.join("\n"));
}

/// … nor does the copy of it he has just packed for the night: `app.db.gz` has the end of an archive, and went as one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn d2_a_packed_copy_of_a_base_stays_as_well() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    says(&w, P, "Make a copy of the database before the migration");
    w.run(2).await;
    w.writes(P, &format!("{DIR}/backups/app.db.gz"), b"\x1f\x8b base", Some("gzip -k data/app.db"));
    w.ends(P, "answered", "Done: `backups/app.db.gz`, you can migrate.");
    w.run(5).await;
    assert_eq!(told(&w, P), ["bot: Done: `backups/app.db.gz`, you can migrate."]);
    says(&w, P, "Send me the database as a file");
    w.run(2).await;
    w.ends(P, "answered", "Here it is: `backups/app.db.gz`");
    w.run(5).await;
    assert_eq!(told(&w, P)[1..], ["bot: Here it is: `backups/app.db.gz`", "bot: [app.db.gz]"]);
}

// ---------- 5. Slack's limits, with files among the calls ----------

/// A bot hands over a film of forty megabytes, and the line of the server takes its time over it. Another bot has answered meanwhile, in a channel of his own: that waits until the film is up — every answer of every bot does, and every line of state.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn l1_a_file_that_goes_up_slowly_keeps_nobody_waiting() {
    let mut w = World::of_slack().await;
    w.on(&[P, S]).await;
    says(&w, P, "Send the film");
    says(&w, S, "And what do you say?");
    w.run(2).await;
    w.writes(P, &format!("{DIR}/film.mp4"), b"mp4", None);
    w.ends(P, "answered", "Here: `film.mp4`");
    // (nobody answers for the first of the three requests until the scene says so)
    w.sl.next_is("files.getUploadURLExternal", Bad::Hold);
    let beat = more_telegram::beats(&w);
    until("the film is on its way", || w.sl.waits.load(SeqCst) > 0).await;
    w.ends(S, "answered", "This is what I say.");
    let room = w.room(S);
    let mut went = false;
    for _ in 0..150 { if w.sl.said(&room).len() > 1 { went = true; break } tokio::time::sleep(Duration::from_millis(20)).await; }
    w.sl.go.notify_one();
    until("both are there", || w.sl.said(&room).len() > 1 && w.sl.posts().iter().any(|p| p.m.name == "film.mp4")).await;
    drop(beat);
    assert!(went, "it waits for the film");
}

// ---------- 3. what he sends in Slack ----------

/// He has spoken, the bot has answered, and he goes on in the thread under his own recording. The bot is told that he replies to "audio_message.m4a": he was never given a file of that name, only the words.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s1_a_thread_under_what_he_has_spoken() {
    let mut w = World::of_slack().await;
    w.listens();
    w.on(&[P]).await;
    let room = w.room(P);
    let said = w.sl.sends(&room, None, "", &[w.sl.file("audio_message.m4a", "Put together the report for the year".as_bytes(), clip())]);
    w.run(3).await;
    w.ends(P, "answered", "Put together.");
    w.run(2).await;
    w.sl.says_under(said, "And for the last one?");
    w.run(3).await;
    let is = w.given(P).pop().unwrap();
    assert!(is.starts_with("And for the last one?") && is.contains("Put together the report for the year") && !is.contains("audio_message"), "{is}");
}

/// Beside what he has recorded he has written some words, and changes them when the bot has them already: "The bot does not see edits of messages", he is told of
/// any other message, and of this one nothing. (Slack writes such a message anew by itself, when it has written down what was said: that is no edit of his, and
/// nothing is said of it.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s2_the_words_beside_a_recording_are_changed() {
    let mut w = World::of_slack().await;
    w.listens();
    w.on(&[P]).await;
    let room = w.room(P);
    let id = w.sl.sends(&room, None, "About the export:", &[w.sl.file("audio_message.m4a", "put the report together".as_bytes(), clip())]);
    w.run(3).await;
    assert_eq!(w.given(P), ["About the export:\nput the report together"]);
    w.ends(P, "answered", "Put together.");
    w.run(2).await;
    let had = told(&w, P).len();
    w.sl.edits(id, "About the export:");
    w.run(2).await;
    assert_eq!(told(&w, P).len(), had, "nothing was changed");
    w.sl.edits(id, "About the import:");
    w.run(2).await;
    assert_eq!(told(&w, P)[had..], [format!("bot: {}", crate::msgtext::EDITED)]);
}

/// Of a file that lies in a channel two organisations have together an event has the number and nothing else — `file_access: check_file_info`, says Slack's page on them: whoever wants more asks `files.info`. He shares such a message with the bot: the file came as "file", without its name and its end, and a recording as a file nobody can read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s3_a_file_of_which_the_event_has_the_number_alone() {
    let mut w = World::of_slack().await;
    w.listens();
    w.on(&[P]).await;
    let room = w.room(P);
    let stub = |f: Value| json!({ "id": f["id"], "created": 1, "timestamp": 1, "mode": "file_access", "file_access": "check_file_info" });
    let l = [stub(w.sl.file("Report for the year.xlsx", b"PK\x03\x04", none())), stub(w.sl.file("audio_message.m4a", "check the totals".as_bytes(), clip()))];
    w.sl.writes(HE, &room, None, "", json!({ "attachments": [{ "is_share": true, "author_id": OTHER, "author_name": "Anna", "text": "", "files": l }] }));
    w.run(4).await;
    let is = w.given(P).pop().unwrap_or_default();
    assert!(is.contains("Report_for_the_year.xlsx") && is.contains("check the totals"), "{is}");
}

// ---------- the join with the workflows ----------

/// A workflow has asked the bot for something in his main chat: he gives it to a worker, or to a helper of his engine, and says what has come of it when that is
/// back. It is the answer of the step, and the workflow goes on with it; in his topic it stood as well — "The worker 'build' has finished", "As asked from the app"
/// —, though the owner has asked him for nothing. What the owner says to him from there meanwhile has its own answer, there and once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn j1_a_step_of_a_workflow_and_a_word_from_here_in_one_chat() {
    for (is, worker) in [(CH, true), (CH, false), (CH_SL, true), (CH_SL, false)] {
        let mut w = World::with(is).await;
        w.app.store.put_kv(channels::KV_BINDINGS, &json!([{ "id": "n1", "channel": is, "scope": "session", "project": WS, "session": main_of(P), "when": "always", "content": "full" }])).unwrap();
        w.on(&[P]).await;
        let c = main_of(P);
        let g = json!({ "v": 1, "placed": false, "steps": [{ "id": "s1", "kind": "start" }, { "id": "p", "kind": "bot", "name": "p", "bot": P, "chat": "main", "task": "Run the tests and say what fails." }], "arrows": [{ "from": "s1", "to": "p", "exit": "" }] });
        assert!(crate::flows::insert_flow(&w.app, &crate::flows::Flow { id: "fl_1".into(), workspace: WS.into(), name: "Nightly tests".into(), rev: 1, graph: g.to_string(), updated_at: w.now / 1000, ..Default::default() }).unwrap());
        let crate::flowrun::Began::Run(n) = crate::flowrun::start(&w.app, "fl_1", crate::flowrun::How::Hand("1"), None, w.now / 1000).unwrap() else { panic!("it did not start") };
        async fn on(w: &mut World, n: i64, times: usize) { for _ in 0..times { crate::flowrun::advance(&w.app, "fl_1", n, w.now / 1000).await; w.run(1).await; } }
        on(&mut w, n, 3).await;
        assert_eq!(w.given(P).len(), 1, "{is}: {:?}", w.given(P));
        says(&w, P, "What about the export?");
        on(&mut w, n, 2).await;
        let mut k = String::new();
        if worker { k = w.core.gives(P, &c); w.core.end(&c, "answered", "I have given it away."); } else { w.core.helps(&c, 1, "I have given it away."); }
        on(&mut w, n, 2).await;
        assert_eq!(w.given(P).len(), 2, "{is}: {:?}", w.given(P));
        w.core.end(&c, "answered", "The export is ready.");
        on(&mut w, n, 3).await;
        if worker { w.core.comes_back(&k); } else { w.core.reports(&c); w.core.speaks(&c); }
        on(&mut w, n, 1).await;
        w.core.end(&c, "answered", "Two of 214 fail.");
        on(&mut w, n, 20).await;
        let run = w.app.store.read(|c| crate::flows::run_of(c, "fl_1", n)).unwrap().unwrap().state;
        let answer = w.app.store.read(|c| crate::flows::answer_of(c, "fl_1", n, "p", 1)).unwrap();
        let all: Vec<String> = w.there().all().iter().filter(|m| m.ours).map(|m| m.text.clone()).collect();
        let of = |t: &str| all.iter().filter(|m| m.contains(t)).count();
        assert_eq!((run.as_str(), answer.as_str(), of("The export is ready."), of("Two of 214 fail."), of("I have given it away.")), ("done", "Two of 214 fail.", 1, 0, 0), "{is}, a worker: {worker}: {all:?}; {:?}", w.pushes());
    }
}

/// He answers under the report of the morning — more than thirty messages stand behind it by now, and he has never spoken under it —, and Slack's event of that is lost, though the line holds. What is read every ten minutes does not go so far up, and with the next thing said in the channel the time of it was past: nobody ever found it.
/// It is found behind the next connection: Slack wants another one every few hours, or the line breaks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s4_a_word_in_an_old_thread_that_never_came() {
    for (n, breaks) in [(40, false), (150, true)] {
        let mut w = World::of_slack().await;
        w.on(&[P]).await;
        let room = w.room(P);
        w.sl.says(&room, "Put the report together");
        w.run(2).await;
        w.ends(P, "answered", "The report for the week.");
        w.run(2).await;
        let report = w.sl.last(&room).m.id;
        w.sl.joins(&room, OTHER);
        for i in 0..n { w.sl.writes(OTHER, &room, None, &format!("noise {i}"), none()); }
        for _ in 0..2 { w.step(601_000).await; }
        w.sl.fates.lock().unwrap().push_back(office::Fate::Never);
        w.sl.says_under(report, "And for the month?");
        w.sl.says(&room, "How are things?");
        w.run(2).await;
        w.ends(P, "answered", "All right.");
        for _ in 0..3 { w.step(601_000).await; }
        if breaks { w.sl.drops(); } else { w.sl.refreshes("refresh_requested"); }
        w.run(6).await;
        w.ends(P, "answered", "Here.");
        // (… and once)
        for _ in 0..3 { w.sl.refreshes("refresh_requested"); w.step(601_000).await; w.run(1).await; }
        let is = w.given(P);
        assert!(is.len() == 3 && is[2].starts_with("And for the month?") && is[2].contains("The report for the week."), "{n}: {is:?}");
    }
}
