//! More scenes of the dialogue in Slack.
use super::office::{APP, BOT_USER, DM, HE, TEAM};
use super::*;

/// The limit of the sign-in cuts the turn that runs, for `ms`.
impl World { fn later_by(&mut self, ms: i64) { self.now += ms; self.ages(ms); self.ticks(); } }
fn cut(w: &World, b: &str, ms: i64) { w.core.limits(&main_of(b), w.now + ms); }
fn says(w: &World, b: &str, t: &str) { if w.ch == CH { w.tg.says(w.topic(b), t); } else { w.sl.says(&w.room(b), t); } }
/// Which answer, or which line in place of one, stands under which question of his, in the order it went.
pub(crate) fn told(app: &App) -> Vec<String> { app.store.read(|c| rows::outs(c, "1 ORDER BY id", &[])).unwrap().iter().filter(|o| o.word != 0 && o.kind != "note" && o.state == "sent").map(|o| format!("{} → {}", o.body["quote"].as_str().unwrap_or(""), o.body["md"].as_str().or(o.body["text"].as_str()).unwrap_or(""))).collect() }
async fn both() -> [World; 2] { [World::new().await, World::of_slack().await] }

// ---------- 1. whose answer it is (the common base of both) ----------

/// "Put the report together": the bot leaves a helper at work. "What time is it?": he answers. The helper reports, the engine begins a turn for it by itself, and
/// the limit cuts that turn; it goes on when the limit is over, and the report is ready.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a1_a_report_cut_by_the_limit() {
    for mut w in both().await {
        w.on(&[P]).await;
        let c = main_of(P);
        says(&w, P, "Put the report together");
        w.run(2).await;
        w.core.helps(&c, 1, "Started a helper, I will tell you when it is done.");
        w.run(2).await;
        says(&w, P, "What time is it?");
        w.run(2).await;
        w.ends(P, "answered", "Half past eight.");
        w.run(2).await;
        w.core.reports(&c);
        w.core.speaks(&c);
        w.run(1).await;
        cut(&w, P, 60_000);
        w.run(4).await;
        assert_eq!(told(&w.app), ["What time is it? → Half past eight."], "{}: he goes on when the limit is over", w.ch);
        w.step(60_000).await;
        w.run(3).await;
        w.ends(P, "answered", "The report is ready: twelve pages.");
        w.run(8).await;
        assert_eq!(told(&w.app), ["What time is it? → Half past eight.", "Put the report together → The report is ready: twelve pages."], "{}", w.ch);
    }
}
/// A helper is at work, and he writes twice, or three times, before it has reported: the messages wait for the turn that hears the report. The adapter gives the first at the end of that turn, takes the empty turn the engine writes behind it for the end of the first, and gives the second at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a2_messages_that_wait_for_a_report() {
    for n in [2, 3] { for mut w in both().await {
        w.core.quick.store(true, SeqCst);
        w.on(&[P]).await;
        let c = main_of(P);
        says(&w, P, "Check the build");
        w.run(2).await;
        w.core.helps(&c, 1, "Started a helper.");
        w.run(2).await;
        w.core.reports(&c);
        w.core.speaks(&c);
        let asked = [("What time is it?", "Half past eight."), ("And the number?", "The thirty-first."), ("And the year?", "Twenty-six.")];
        for (q, _) in &asked[..n] { says(&w, P, q); w.run(1).await; }
        w.run(2).await;
        w.ends(P, "answered", "The build is green.");
        w.run(1).await;
        for (_, a) in &asked[..n] { w.ends(P, "answered", a); w.run(1).await; }
        w.run(8).await;
        let mut is = told(&w.app);
        is.sort();
        let mut want: Vec<String> = asked[..n].iter().map(|(q, a)| format!("{q} → {a}")).chain(["Check the build → The build is green.".to_string()]).collect();
        want.sort();
        assert_eq!((is, w.pushes()), (want, vec![]), "{}, {n} messages", w.ch);
    } }
}
/// The limit cuts a turn — it names no hour of its end, and the adapter pauses for an hour —; another helper of the same word reports before the adapter goes on, and that turn ends well. His last word is said when the pause is over (seed 50728 of the lives in Slack).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a3_the_last_word_behind_a_limit() {
    for mut w in both().await {
        w.on(&[P]).await;
        let c = main_of(P);
        says(&w, P, "Put the report together");
        w.run(2).await;
        w.core.helps(&c, 2, "Started two.");
        w.run(2).await;
        w.core.reports(&c);
        w.core.speaks(&c);
        w.run(1).await;
        cut(&w, P, 3_600_000);
        w.run(2).await;
        w.step(1_800_000).await;
        w.core.reports(&c);
        w.core.speaks(&c);
        w.run(1).await;
        w.ends(P, "answered", "Half of it is ready.");
        w.run(8).await;
        // (the pushes go by the real clock: by that one, too, what he has said so far went half an hour ago)
        w.app.store.inbox_exec("UPDATE msgr_words SET done_at = ?1 WHERE done_at IS NOT NULL", &[&(msgrun::now_ms() - 1_800_000)]).unwrap();
        assert_eq!(told(&w.app), ["Put the report together → Half of it is ready."], "{}", w.ch);
        w.step(1_800_000).await;
        w.run(3).await;
        w.ends(P, "answered", "The report is ready.");
        w.run(8).await;
        assert_eq!((told(&w.app), w.pushes()), (vec!["Put the report together → Half of it is ready.".to_string(), "Put the report together → The report is ready.".to_string()], vec![]), "{}", w.ch);
    }
}

// ---------- 5. what has changed for Telegram ----------

/// A line of state goes, and nobody answers for it; the word is over before it is known whether it stands there, and Telegram is out of reach a moment longer. He presses "Stop" at it, in vain. It goes from the chat all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t1_a_line_of_state_whose_button_is_dead() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    let t = w.topic(P);
    w.tg.says(t, "What about the export?");
    w.run(2).await;
    let word = w.words()[0].clone();
    let now = w.now;
    w.app.store.tx(|c| { let b = msgrun::stop_button(c, CH, word.id, P)?; rows::send(c, &Out { key: rows::note_key(word.id), channel: CH.into(), bot: P.into(), place: word.place.clone(), word: word.id, kind: "note".into(), body: rows::line("Working", None, &b), at: now, ..Default::default() }) }).unwrap();
    w.tg.next_is("sendMessage", Bad::After);
    w.step(100).await;
    let line = w.tg.last(t);
    assert!(line.text == "Working" && w.outs().iter().any(|o| o.kind == "note" && o.flying.is_some()));
    for _ in 0..4 { w.tg.next_is("editMessageReplyMarkup", Bad::Before); }
    w.ends(P, "answered", "Done.");
    w.step(100).await;
    assert_eq!(w.words()[0].state, "done");
    w.tg.wrong.lock().unwrap().clear();
    w.tg.pressed(line.id, &line.buttons[0][0].1);
    w.run(8).await;
    assert_eq!(w.tg.feed(t), ["me: What about the export?", "bot: Done."]);
}

// ---------- 2. what Slack may refuse ----------

/// A line of state stands over a turn, and he presses "Stop". In this workspace of Slack nobody may change a message once it is there — a setting of its own ("Message editing: never"), which `chat.update` answers with `edit_window_closed`.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn s1_a_stop_where_nothing_may_be_changed() {
    for word in ["edit_window_closed", "cant_update_message", "block_mismatch"] {
        let mut w = World::of_slack().await;
        w.on(&[P]).await;
        let room = w.room(P);
        *w.sl.chance.lock().unwrap() = Some(Box::new(move |m, _| (m == "chat.update").then_some(Bad::No(200, word))));
        w.sl.says(&room, "Count");
        w.run(2).await;
        crate::msglive::tend(&w.app, w.now);
        until("a line", || w.outs().iter().any(|o| o.kind == "note")).await;
        w.run(1).await;
        let l = w.sl.last(&room);
        assert!(w.sl.presses(l.m.id, crate::msgtext::STOP.now()));
        w.run(8).await;
        assert_eq!(w.sl.feed(&room), ["me: Count", "Pilot: Stopped · 00:00"], "{word}: nothing says any more that he works, and no button is there");
    }
}

/// Slack tells of an answer in a thread by a second event, about the message it hangs on: `message_replied`, which comes over the Events API without its subtype ("Bug alert!", says the page of that event) — nobody's words, and no `user`. That is no message of a stranger.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s2_an_event_that_is_nobodys_message() {
    let mut w = World::of_slack().await;
    w.on(&[P]).await;
    let room = w.room(P);
    let id = w.sl.says(&room, "What about the export?");
    w.run(2).await;
    let root = w.sl.post(id);
    w.sl.says_under(id, "And the import?");
    let at = format!("{}.000900", w.now / 1000);
    w.sl.raw("events_api", json!({ "type": "event_callback", "team_id": TEAM, "api_app_id": APP, "event": { "type": "message", "message": { "type": "message", "user": HE, "text": "What about the export?", "thread_ts": root.ts, "reply_count": 1, "ts": root.ts }, "hidden": true, "channel": room, "event_ts": at, "ts": at } }));
    w.run(2).await;
    let day = crate::routines::owner_date(&w.app, w.now / 1000);
    assert_eq!((w.app.store.read(|c| rows::strangers(c, EAR_SL, &day)).unwrap(), w.words().len()), (0, 2), "nobody else has written");
}

/// A notice was on its way when the server went down — a power cut, an update of the host —, and it is an hour before it is up again: whether it has come is looked for, however long that was. (It is told for six hours.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s3_a_notice_when_the_server_was_down_for_an_hour() {
    let mut w = World::of_slack().await;
    w.on(&[P]).await;
    w.sl.next_is("chat.postMessage", Bad::KillAfter);
    channels::enqueue(&w.app, &channels::channels(&w.app)[0].clone(), channels::Msg { event: "share".into(), title: "Report for the night".into(), line: " — ready".into(), ..Default::default() }).await.unwrap();
    assert!(w.dies().await, "it goes, and the service with it");
    w.later_by(3_600_000);
    w.run(3).await;
    assert_eq!(w.sl.feed(DM).iter().filter(|m| m.contains("Report for the night")).count(), 1, "{:?}", w.sl.feed(DM));
}

/// The line of state "makes way for the end, and holds nothing back" (msgpost.rs). The messenger takes messages, and does not take one away for a quarter of an hour — a trouble of its own, or a proxy that lets nothing of that kind through.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn s4_an_answer_does_not_wait_for_its_line_of_state() {
    for mut w in both().await {
        w.on(&[P]).await;
        says(&w, P, "Count");
        w.run(2).await;
        crate::msglive::tend(&w.app, w.now);
        until("a line", || w.outs().iter().any(|o| o.kind == "note")).await;
        w.run(1).await;
        assert!(w.outs().iter().any(|o| o.kind == "note" && o.state == "sent"));
        *w.there().chance().lock().unwrap() = Some(Box::new(|m, _| matches!(m, "chat.delete" | "deleteMessage").then_some(Bad::Before)));
        w.ends(P, "answered", "Forty-two.");
        w.run(4).await;
        for _ in 0..16 { w.step(60_000).await; }
        assert_eq!((told(&w.app), w.words()[0].went.as_str()), (vec!["Count → Forty-two.".to_string()], "sent"), "{}: a quarter of an hour later; pushes {:?}", w.ch, w.pushes());
        // (and the line goes when it can)
        *w.there().chance().lock().unwrap() = None;
        w.step(600_000).await;
        w.run(2).await;
        let feed = if w.ch == CH { w.tg.feed(w.topic(P)) } else { w.sl.feed(&w.room(P)) };
        assert_eq!(feed.len(), 2, "{feed:?}");
    }
}

/// He asks in a thread, and by the time the answer goes an administrator has switched the threads of that channel off: Slack refuses a reply in one (`restricted_action_non_threadable_channel`) and takes a message beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s5_a_channel_whose_threads_are_off() {
    let mut w = World::of_slack().await;
    w.on(&[P]).await;
    let room = w.room(P);
    let first = w.sl.says(&room, "We have begun");
    w.run(2).await;
    w.ends(P, "answered", "We have begun.");
    w.run(2).await;
    w.sl.says_under(first, "What about the export?");
    w.run(2).await;
    *w.sl.chance.lock().unwrap() = Some(Box::new(|m, q| (m == "chat.postMessage" && q["thread_ts"].is_string()).then_some(Bad::No(200, "restricted_action_non_threadable_channel"))));
    w.ends(P, "answered", "Done.");
    w.run(4).await;
    assert_eq!(w.sl.feed(&room).last().unwrap(), "Pilot: Done.", "{:?}", w.words().iter().map(|w| (w.went.clone(), w.error.clone())).collect::<Vec<_>>());
}

/// An answer has landed, and nobody has said so: the server goes down that moment, and is up again five minutes later. The history it is looked for in is refused once, in a word nobody here knows; the next time it is given (seed 21432 of the lives in Slack).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s6_a_history_that_is_refused_once() {
    let mut w = World::of_slack().await;
    w.on(&[P]).await;
    let room = w.room(P);
    w.sl.says(&room, "What about the export?");
    w.run(2).await;
    w.sl.next_is("chat.postMessage", Bad::KillAfter);
    w.ends(P, "answered", "It was 38 minutes, now it is 3.");
    for _ in 0..3 { if w.dies().await { break } }
    w.later_by(300_000);
    for _ in 0..3 { w.sl.next_is("conversations.history", Bad::No(200, "something_new")); }
    w.run(12).await;
    assert_eq!(w.sl.feed(&room).iter().filter(|m| m.contains("now it is 3")).count(), 1, "{:?}", w.sl.feed(&room));
}

/// Nobody has said whether the answer of one bot has landed, and the history of his channel is not given for a quarter of an hour. The other bots answer in channels of their own, and Slack takes their messages.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s7_a_doubt_in_the_channel_of_another() {
    let mut w = World::of_slack().await;
    w.on(&[P, S]).await;
    let (p, s) = (w.room(P), w.room(S));
    w.sl.says(&p, "What about the export?");
    w.sl.says(&s, "What time is it?");
    w.run(2).await;
    w.sl.next_is("chat.postMessage", Bad::After);
    w.ends(P, "answered", "It was 38 minutes, now it is 3.");
    let of = p.clone();
    *w.sl.chance.lock().unwrap() = Some(Box::new(move |m, q| (m == "conversations.history" && q["channel"] == of.as_str()).then_some(Bad::No(200, "internal_error"))));
    w.run(1).await;
    w.ends(S, "answered", "Half past eight.");
    for _ in 0..16 { w.step(60_000).await; }
    // (more than a minute has gone by: she calls him)
    assert_eq!(w.sl.feed(&s), ["me: What time is it?", "Sova: @me Half past eight."], "a quarter of an hour later; {:?}, pushes {:?}", w.words().iter().map(|w| (w.went.clone(), w.error.clone())).collect::<Vec<_>>(), w.pushes());
}

// ---------- 4. the first five minutes ----------

async fn begin(w: &World, b: Value) -> Result<Value, (u16, String)> { slack::begin(Of(w.app.clone()), Json(serde_json::from_value(b).unwrap())).await.map(|j| j.0).map_err(|e| (e.0.as_u16(), e.1)).map_err(|e| (e.0, e.1.into())) }
async fn find(w: &World, p: &Value) -> Value { slack::find(Of(w.app.clone()), Json(serde_json::from_value(json!({ "pending": p })).unwrap())).await.ok().unwrap().0 }
async fn form() -> (World, Value) {
    let w = World::of_slack().await;
    w.app.store.put_kv(channels::KV_CHANNELS, &json!([])).unwrap();
    let p = begin(&w, json!({ "token": XOXB })).await.unwrap()["pending"].clone();
    (w, p)
}
use super::office::{XAPP, XOXB};

/// The second key is a good one, and Slack asks to wait: it gives such an address about once a minute (Tier 1), and this is the second key he tries. What the form says must not send him to make another key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f1_a_good_key_that_slack_asks_to_wait_with() {
    let (w, p) = form().await;
    w.sl.next_is("apps.connections.open", Bad::Wait(30));
    let (code, words) = begin(&w, json!({ "pending": p, "app_token": XAPP })).await.unwrap_err();
    assert!(words.contains("to wait") && !words.contains("did not accept"), "{code} {words}");
}
/// He sends the code the moment he sees it, before the service has its connection: the event finds nobody, and nothing reads his private messages then — the form waits. Sent once more it is found: the words of the form say to do so ("Send it to the app …").
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f2_the_code_comes_before_the_connection() {
    let (mut w, p) = form().await;
    let code = begin(&w, json!({ "pending": p, "app_token": XAPP })).await.unwrap()["code"].as_str().unwrap().to_string();
    w.sl.says(DM, &code);
    for _ in 0..4 { w.hears_slack().await; w.later_by(3_000); }
    assert_eq!(find(&w, &p).await["found"], false);
    // (he sends it once more)
    w.sl.says(DM, &code);
    w.hears_slack().await;
    assert_eq!(find(&w, &p).await["found"], true);
}

/// "Save and check", and the core does not take the keys that moment (it is being updated). He presses once more: nothing of the four steps is to be done again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f3_the_core_misses_a_beat_at_the_end_of_the_form() {
    let (mut w, p) = form().await;
    let code = begin(&w, json!({ "pending": p, "app_token": XAPP })).await.unwrap()["code"].as_str().unwrap().to_string();
    w.hears_slack().await;
    w.sl.says(DM, &code);
    w.hears_slack().await;
    let save = async |w: &World| channels::create(Of(w.app.clone()), Default::default(), Json(serde_json::from_value(json!({ "kind": "slack_app", "pending": p, "talk": true, "bots": [P] })).unwrap())).await.map(|j| j.0).map_err(|e| (e.0.as_u16(), e.1));
    w.core.wrong("PUT /api/internal/secrets", crate::roomrig::Fault::Sick);
    let (code, words) = save(&w).await.unwrap_err();
    assert_eq!(code, 502, "{words}");
    assert!(channels::channels(&w.app).is_empty());
    let made = save(&w).await;
    assert!(made.is_ok(), "{made:?}");
    w.run(2).await;
    assert_eq!(w.sl.held().2, 1, "by the connection there is");
}

/// The whole form, from the first key to "Save", for bot `P`.
async fn connects(w: &mut World) -> String {
    let p = begin(w, json!({ "token": XOXB })).await.unwrap()["pending"].clone();
    let code = begin(w, json!({ "pending": p, "app_token": XAPP })).await.unwrap()["code"].as_str().unwrap().to_string();
    w.hears_slack().await;
    w.sl.says(DM, &code);
    w.hears_slack().await;
    let made = channels::create(Of(w.app.clone()), Default::default(), Json(serde_json::from_value(json!({ "kind": "slack_app", "pending": p, "talk": true, "bots": [P] })).unwrap())).await.map(|j| j.0).map_err(|e| (e.0.as_u16(), e.1)).unwrap();
    w.run(3).await;
    made["id"].as_str().unwrap().to_string()
}
fn room_in(w: &World, ch: &str) -> String { w.app.store.read(|c| rows::place(c, ch, P)).unwrap().and_then(|p| p.place).expect("he has no channel") }
/// He deletes the card, and connects the same app again: a thing one does on the first day. The channel of his bot stands in his Slack as it stood, with the app in it and what was said, and he writes where he has written before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f4_the_same_app_connected_again() {
    let mut w = World::of_slack().await;
    w.app.store.put_kv(channels::KV_CHANNELS, &json!([])).unwrap();
    let ch = connects(&mut w).await;
    let room = room_in(&w, &ch);
    w.sl.says(&room, "We have begun");
    w.run(2).await;
    w.ends(P, "answered", "We have begun.");
    w.run(2).await;
    assert_eq!(w.sl.feed(&room), ["me: We have begun", "Pilot: We have begun."]);
    assert!(channels::remove(Of(w.app.clone()), Path(ch)).await.is_ok());
    w.run(2).await;
    // (nobody answers meanwhile, and it is for nobody)
    w.sl.says(&room, "Is anybody here?");
    w.run(1).await;
    let ch = connects(&mut w).await;
    w.sl.says(&room, "What about the export?");
    w.run(4).await;
    if w.given(P).len() > 1 { w.ends(P, "answered", "Ready."); }
    w.run(4).await;
    let names = |w: &World| -> Vec<String> { w.sl.rooms().into_iter().filter(|r| !r.gone && !r.archived && r.id != DM && r.members.contains(HE)).map(|r| r.name).collect() };
    assert_eq!((w.sl.feed(&room).last().unwrap().as_str(), room_in(&w, &ch) == room, w.given(P).len()), ("Pilot: Ready.", true, 2), "his channels now: {:?}", names(&w));
    // … and once more, but he has archived the channel in between: there is a new one
    assert!(channels::remove(Of(w.app.clone()), Path(ch)).await.is_ok());
    w.sl.archives(&room);
    let ch = connects(&mut w).await;
    w.run(3).await;
    let new = room_in(&w, &ch);
    w.sl.says(&new, "And now?");
    w.run(2).await;
    w.ends(P, "answered", "And now.");
    w.run(3).await;
    assert_eq!((w.sl.feed(&new).last().unwrap().as_str(), new != room, names(&w).len()), ("Pilot: And now.", true, 1), "{:?}", names(&w));
}

///  Telegram gives no updates for a while and takes messages all the same. He writes seven times; the answer to his first word lands behind them, and nobody says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t2_an_answer_behind_many_he_was_not_heard_with() {
    let mut w = World::new().await;
    w.on(&[P]).await;
    let t = w.topic(P);
    w.tg.says(t, "What about the export?");
    w.run(2).await;
    *w.tg.chance.lock().unwrap() = Some(Box::new(|m, _| (m == "getUpdates").then_some(Bad::Before)));
    for i in 0..7 { w.tg.says(t, &format!("and {i} more")); }
    w.tg.next_is("sendRichMessage", Bad::After);
    w.ends(P, "answered", "It was 38 minutes, now it is 3.");
    w.run(4).await;
    *w.tg.chance.lock().unwrap() = None;
    w.run(4).await;
    assert_eq!(w.tg.feed(t).iter().filter(|m| m.contains("now it is 3")).count(), 1, "{:?}", w.tg.feed(t));
}

///  The same beat missed at the end of Telegram's form: he has made a bot, pasted its token and sent the code.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn t3_the_core_misses_a_beat_at_the_end_of_telegrams_form() {
    let w = World::new().await;
    w.app.store.put_kv(channels::KV_CHANNELS, &json!([])).unwrap();
    let v = channels::tg_begin(Of(w.app.clone()), Json(channels::TgBegin { token: TOKEN.into() })).await.map(|j| j.0).map_err(|e| e.1).unwrap();
    w.tg.says(None, v["code"].as_str().unwrap());
    let found = async || channels::tg_find(Of(w.app.clone()), Json(channels::TgFind { pending: v["pending"].as_str().unwrap().into() })).await.ok().unwrap().0["found"] == true;
    for _ in 0..2_000 { if found().await { break } tokio::time::sleep(Duration::from_millis(5)).await; }
    let save = async || channels::create(Of(w.app.clone()), Default::default(), Json(serde_json::from_value(json!({ "kind": "telegram", "pending": v["pending"], "talk": true, "bots": [P] })).unwrap())).await.map(|j| j.0).map_err(|e| (e.0.as_u16(), e.1));
    w.core.wrong("PUT /api/internal/secrets", crate::roomrig::Fault::Sick);
    let (code, words) = save().await.unwrap_err();
    assert_eq!(code, 502, "{words}");
    let made = save().await;
    assert!(made.is_ok(), "{made:?}");
    assert!(save().await.is_err() && channels::channels(&w.app).len() == 1, "once");
}

// ---------- a messenger for a service over the adapter's own program (roomrig/real/in_order.rs) ----------

pub(crate) fn secret(scope: &str, key: &str) -> &'static str { match (scope.ends_with(CH), key) { (true, _) => TOKEN, (_, "app") => office::XAPP, _ => office::XOXB } }
/// A Telegram, or a Slack, and the channel in it, for a service that runs by itself, in real time.
pub(crate) struct Beside { pub app: Arc<App>, pub tg: Arc<Tg>, pub sl: Arc<office::Sl>, pub is: &'static str, tasks: Vec<tokio::task::JoinHandle<()>> }
impl Drop for Beside { fn drop(&mut self) { for t in &self.tasks { t.abort(); } } }
impl Beside {
    pub async fn new(app: &Arc<App>, is: &'static str) -> Beside {
        let (tg, sl) = (Arc::new(Tg::default()), Arc::new(office::Sl::new()));
        let mut tasks = vec![];
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        *tg.base.lock().unwrap() = format!("http://{}", l.local_addr().unwrap());
        tasks.push(tokio::spawn(serve(tg.clone(), l)));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        *sl.base.lock().unwrap() = format!("http://{}/api", l.local_addr().unwrap());
        tasks.push(tokio::spawn(office::serve(sl.clone(), l)));
        { let mut b = app.channels.bases.lock().unwrap(); (b.telegram, b.slack) = (tg.base.lock().unwrap().clone(), sl.base.lock().unwrap().clone()); }
        app.channels.lax.store(true, SeqCst);
        { let (tg, sl) = (tg.clone(), sl.clone()); let tick = move || { let s = chrono::Utc::now().timestamp() as usize; tg.clock.store(s, SeqCst); sl.clock.store(s, SeqCst); }; tick(); tasks.push(tokio::spawn(async move { loop { tick(); tokio::time::sleep(Duration::from_millis(50)).await; } })); }
        app.store.put_kv("notify.origin", &json!(LINK)).unwrap();
        let ch = if is == CH { Channel { id: CH.into(), kind: "telegram".into(), name: "Personal".into(), enabled: true, bot: EAR.into(), chat_id: Some(ME), chat_title: "Alexey".into(), owner_id: Some(ME), protect: true, chat_type: "private".into(), created_at: 1, ..Default::default() } }
            else { let of = slack::Home { team: TEAM.into(), app: APP.into(), user: BOT_USER.into(), bot: office::BOT_ID.into(), owner: HE.into(), dm: DM.into() }; Channel { id: CH_SL.into(), kind: slack::KIND.into(), name: "Orbit".into(), enabled: true, bot: "@my-agents".into(), chat_title: "Orbit".into(), slack: of, created_at: 1, ..Default::default() } };
        tg.had(1);
        app.store.tx(|c| rows::known(c, &ch.at(), 1)).unwrap();
        app.store.put_kv(channels::KV_CHANNELS, &json!([ch])).unwrap();
        msgrun::start(app.clone());
        Beside { app: app.clone(), tg, sl, is, tasks }
    }
    pub fn place(&self, bot: &str) -> Option<String> { self.app.store.read(|c| rows::place(c, self.is, bot)).unwrap().filter(|p| self.is == CH || !slack::unready(p)).and_then(|p| p.place) }
    pub fn says(&self, bot: &str, t: &str) { let p = self.place(bot).unwrap(); if self.is == CH { self.tg.says(p.parse().ok(), t); } else { self.sl.says(&p, t); } }
}
