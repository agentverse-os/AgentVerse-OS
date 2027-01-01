//! What a room could do to the owner's other things: his money past the limit he has set, his word to a bot in the main chat, a turn a service of before has given
//! up, chats nobody sees. Each has its scene.
use super::*;
use crate::roomrules::Is;

fn put(app: &App, sql: &str) { app.store.tx(|c| Ok(c.execute(sql, [])?)).unwrap(); }
fn left(app: &App, sql: &str) -> i64 { app.store.read(|c| Ok(c.query_row(sql, [], |r| r.get::<_, i64>(0))?)).unwrap() }
async fn live(app: &Arc<App>) -> Value { body(app).await["live"].clone() }
/// Waits for what goes on in the background, without a turn of the clock.
async fn soon(what: &str, mut f: impl FnMut() -> bool) { for _ in 0..10_000 { if f() { return } tokio::time::sleep(std::time::Duration::from_millis(1)).await; } panic!("not in ten seconds: {what}"); }

/// The day limit of a room holds what works beside its turns too: a bot's worker is stopped, as by ■, when the money is used up — one line says why, the room stands with its card and one notification, and one press gives him his turn. A turn he has
/// begun by himself — to tell what the worker has brought — is said to its end, and the next one is not: otherwise each end of a worker would wake him to start another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_days_money_holds_what_works_beside_the_turns() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    put(&app, "UPDATE rooms SET day_usd = 0.2");
    say(&app, ROOM, "r1", "Assemble", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, P);
    let w = core.worker(P, &c);
    core.end(&c, "answered", "Given to a worker.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!((state(&app, ROOM).0, page(&app, ROOM).await.2, status(&core, &w)), (State::Over, vec!["P apart".to_string()], "working".to_string()), "there is money: it goes on");
    core.set(&w, |w| w.cost = 0.3);
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, ROOM), state(&app, ROOM), status(&core, &w)), (["me: Assemble", "P: Given to a worker.", "P[money]"].map(str::to_string).to_vec(), (State::Limit, "day".to_string()), "exited".to_string()));
    let v = live(&app).await;
    assert_eq!((v["left"].clone(), v["can"].clone(), v["turns"].clone(), v["today"]["usd"].clone()), (json!([{ "bot": P, "by": "owner", "text": "", "cut": true }]), json!(["continue"]), json!([]), json!(0.35)));
    let cards = crate::roomapi::cards(&app);
    assert_eq!((cards.len(), cards[0]["why"].clone(), pushes(&app)), (1, json!("day"), vec!["Release 1.4: the answer is ready".to_string(), "Release 1.4: the daily limit".into()]));
    run(&app, &core, &mut now, 5).await;
    assert_eq!((told(&app, ROOM).len(), pushes(&app).len(), core.log("interrupt")), (3, 2, 1), "said once, stopped once");
    // one press: as much again, and he goes on with what he was doing
    roomrun::go_on(&app, ROOM, now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((at_work(&app, &core, ROOM), usd(room(&app).day_more)), (vec![P.to_string()], 0.35));
    assert!(words(&app, &core, ROOM, P).contains("[3] (Pilot was stopped: the room's money for today is used up)") && words(&app, &core, ROOM, P).contains("The owner pressed \"Continue\": go on"), "{}", words(&app, &core, ROOM, P));
    // the money is used up by his own turn; he begins one by himself: it is said to its end, and the one behind it is stopped
    core.set(&c, |c| c.cost += 0.4);
    core.end(&c, "answered", "I go on.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(state(&app, ROOM), (State::Over, String::new()), "nobody is at work: nothing stands");
    core.alone(&c);
    run(&app, &core, &mut now, 3).await;
    assert_eq!((page(&app, ROOM).await.2, core.log("interrupt")), (vec!["P thinks".to_string()], 1));
    core.end(&c, "answered", "Assembled.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, ROOM).pop().unwrap(), state(&app, ROOM).0), ("P(late): Assembled.".to_string(), State::Over));
    core.alone(&c);
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, ROOM).pop().unwrap(), state(&app, ROOM), status(&core, &c), core.log("interrupt")), ("P[money]".to_string(), (State::Limit, "day".to_string()), "idle".to_string(), 2));
    // … and once more by itself, while the room stands: stopped, and nothing is said again
    core.alone(&c);
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, ROOM).iter().filter(|l| *l == "P[money]").count(), status(&core, &c), core.log("interrupt")), (2, "idle".to_string(), 3));
    let _ = std::fs::remove_dir_all(dir);
    // somebody thinks still: his turn is said to its end, and the room stands with it; what the owner has stopped is not brought back
    let (app, core, dir) = rig().await;
    put(&app, "UPDATE rooms SET day_usd = 0.2");
    say(&app, ROOM, "r1", "one", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let (c, w) = (chat(&app, ROOM, P), core.worker(P, &chat(&app, ROOM, P)));
    core.end(&c, "answered", "Given away.");
    run(&app, &core, &mut now, 1).await;
    core.set(&w, |w| w.cost = 0.3);
    run(&app, &core, &mut now, 3).await;
    assert_eq!((state(&app, ROOM).0, status(&core, &w), at_work(&app, &core, ROOM)), (State::Open, "exited".to_string(), vec![S.to_string()]));
    core.end(&chat(&app, ROOM, S), "answered", "My part.\n@lira: and you");
    run(&app, &core, &mut now, 2).await;
    let v = live(&app).await;
    assert_eq!((state(&app, ROOM), v["left"].as_array().unwrap().iter().map(|l| (l["bot"].as_str().unwrap().to_string(), l["cut"].as_bool().unwrap())).collect::<Vec<_>>()), ((State::Limit, "day".to_string()), vec![(P.to_string(), true), (L.to_string(), false)]));
    put(&app, "UPDATE rooms SET day_usd = 100");
    say(&app, ROOM, "r2", "two", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    roomrun::stop(&app, ROOM, None, now).unwrap();
    run(&app, &core, &mut now, 2).await;
    put(&app, "UPDATE rooms SET day_usd = 0.2");
    for _ in 0..2 { core.alone(&c); run(&app, &core, &mut now, 2).await; if status(&core, &c) == "working" { core.end(&c, "answered", "more"); run(&app, &core, &mut now, 2).await; } }
    assert_eq!((state(&app, ROOM), crate::roomapi::cards(&app).len(), status(&core, &c)), ((State::Stopped, "owner".to_string()), 0, "idle".to_string()));
    let _ = std::fs::remove_dir_all(dir);
}

/// The owner has put the former service back with his button, and later this one: what that one did with the turns that were under way holds nobody for good. One whose end it took for itself is asked for again, and its answer stands in the
/// feed as if nothing had been; those it could not send go now, and the third room gets its turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_service_of_before_has_given_up_is_asked_again() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "m1", "The first question", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, P), "answered", "An answer while the former one was at work.");
    // (botinbox.rs of that build: `Taken` of a record that is no run waits for nothing more. And it drops whose room a chat is)
    put(&app, "UPDATE bot_inbox SET ends = 0 WHERE kind = 'room'");
    let mut bots = app.store.get_kv("bots").unwrap().unwrap();
    for t in bots[0]["threads"].as_array_mut().unwrap() { t.as_object_mut().unwrap().remove("room"); }
    app.store.put_kv("bots", &bots).unwrap();
    now += 3_600_000;
    let app = again(&app, &core);
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM), state(&app, ROOM).0), (["me: The first question", "P: An answer while the former one was at work."].map(str::to_string).to_vec(), State::Over));
    say(&app, ROOM, "m2", "Where are you?", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!(at_work(&app, &core, ROOM), [P]);
    let _ = std::fs::remove_dir_all(dir);
    let (app, core, dir) = rig().await;
    let (r2, r3) = ("rm_00000000000b", "rm_00000000000c");
    make(&app, r2, &[S, L]); make(&app, r3, &[L, S]);
    for (r, m) in [(ROOM, "m1"), (r2, "m2")] { say(&app, r, m, "Question", &[], now).unwrap(); }
    core.no_file.store(1_000, SeqCst);
    run(&app, &core, &mut now, 1).await;
    core.no_file.store(0, SeqCst);
    put(&app, "UPDATE bot_inbox SET state = 'failed', why = 'refused', error = 'kind must be message, scheduled, job or opened' WHERE kind = 'room' AND state = 'waiting'");
    assert_eq!(left(&app, "SELECT COUNT(*) FROM bot_inbox WHERE state = 'failed'"), 2);
    let app = again(&app, &core);
    say(&app, r3, "m3", "And the third room?", &[], now).unwrap();
    run(&app, &core, &mut now, 3).await;
    for (r, b) in [(ROOM, P), (r2, S)] { assert_eq!(at_work(&app, &core, r), [b]); core.end(&chat(&app, r, b), "answered", "Done."); }
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, r2).pop().unwrap(), at_work(&app, &core, r3)), ("S: Done.".to_string(), vec![L.to_string()]));
    let _ = std::fs::remove_dir_all(dir);
}

/// A room is deleted, and the owner writes to its bot in his main chat right away: the bot's settings are written again at once, not at the hub's next look, and what had come in between goes with them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_word_right_after_a_room_is_deleted() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    let of = |b: &str| crate::bots::file_behind(&app, &crate::bots::one(&app, b).unwrap());
    let e = |n: i64| app.store.inbox_rows("n = ?1", &[&n]).unwrap().pop().unwrap();
    // (a word that is held for his settings as it comes: the inbox would look at it again in a minute)
    put(&app, "INSERT INTO bot_inbox (workspace, bot, chat, kind, body, state, tries, next_at, why, created_at, updated_at) SELECT workspace, bot, 'main', 'message', '{}', 'waiting', 0, 9000000000000000, 'settings', created_at, updated_at FROM bot_inbox LIMIT 1");
    let n = left(&app, "SELECT MAX(n) FROM bot_inbox");
    assert!(!of(P));
    assert!(roomrun::remove(&app, ROOM, now).unwrap());
    soon("his file is written", || !of(P)).await;
    soon("what was held for it goes", || e(n).next_at == 0).await;
    assert!(!core.files.lock().unwrap()[&format!("/home/coder/.cloudos/bots/{P}.json")].contains("5e55"));
    let _ = std::fs::remove_dir_all(dir);
}

/// What a bot has promised in a room and does not come: his worker has done its part, and the turn that was to bring the result falls. The feed says so, and one notification — once for a request, and not when it is a limit that has cut him
/// off: he goes on then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_he_began_himself_falls_and_the_owner_hears_of_it() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "Assemble", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, P);
    core.end(&c, "answered", "The build is given away, I will send the result here.");
    run(&app, &core, &mut now, 2).await;
    core.alone(&c);
    core.limits(&c, now + 30_000);
    run(&app, &core, &mut now, 2).await;
    assert_eq!(told(&app, ROOM).len(), 2, "a limit: he goes on by himself");
    run(&app, &core, &mut now, 3).await;
    for _ in 0..2 {
        if core.chats.lock().unwrap()[&c].runs.is_none() { core.alone(&c); }
        core.end(&c, "error", "API Error: 529 overloaded");
        run(&app, &core, &mut now, 2).await;
    }
    let l = feed(&app, ROOM).pop().unwrap();
    assert_eq!((told(&app, ROOM).len(), l.data["code"].as_str(), l.data["why"].as_str(), l.data["words"].as_str()), (3, Some("no_answer"), Some("provider"), Some("API Error: 529 overloaded")));
    let p = app.push.sent.lock().unwrap().iter().filter(|p| p["room"] == ROOM).map(|p| (p["title"].as_str().unwrap().to_string(), p["body"].as_str().unwrap().to_string())).collect::<Vec<_>>();
    assert_eq!(p[1..], [("Release 1.4: the late answer did not come".to_string(), "Pilot: no answer. The model's provider does not respond".to_string())]);
    // (of the late answers it takes no place)
    for k in 1..=3 { core.alone(&c); core.end(&c, "answered", &format!("more {k}")); run(&app, &core, &mut now, 2).await; }
    assert_eq!((told(&app, ROOM)[3..].to_vec(), feed(&app, ROOM).pop().unwrap().data["more"].as_i64()), (vec!["P(late): more 1".to_string(), "P(late): more 2".into()], Some(1)));
    let _ = std::fs::remove_dir_all(dir);
}

/// A late answer says what it is to when the owner has asked something else since: his own first words of that request; one with a number, the message it was given. With nothing asked since, the question stands right above.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_answer_says_what_it_is_to() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "Make the build\nand work out its size", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, P);
    core.end(&c, "answered", "Given away.");
    run(&app, &core, &mut now, 2).await;
    core.alone(&c);
    core.end(&c, "answered", "Almost.");
    run(&app, &core, &mut now, 2).await;
    say(&app, ROOM, "r2", "Who will check the refunds?", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, S), "answered", "Me.");
    run(&app, &core, &mut now, 2).await;
    core.alone(&c);
    core.end(&c, "answered", "41 MB.");
    run(&app, &core, &mut now, 2).await;
    let of = |t: &str| feed(&app, ROOM).into_iter().find(|l| l.text == t).unwrap().data["for"].clone();
    assert_eq!((of("Almost."), of("41 MB.")), (json!([]), json!([{ "by": "owner", "text": "Make the build and work out its size" }])));
    // one with a number: she waits ten minutes for the owner, the others go on
    say(&app, ROOM, "r3", "Pilot and Lira, one", &[P, L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.set(&chat(&app, ROOM, L), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
    core.end(&c, "answered", "ok\n@sova: take a look");
    run(&app, &core, &mut now, 2).await;
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 2).await;
    for (b, t) in [(S, "I took a look"), (P, "The result.")] { core.end(&chat(&app, ROOM, b), "answered", t); run(&app, &core, &mut now, 2).await; }
    say(&app, ROOM, "r4", "Something else", &[S], now).unwrap();
    core.set(&chat(&app, ROOM, L), |c| { c.status = "working".into(); c.extra = json!({}); });
    core.end(&chat(&app, ROOM, L), "answered", "Lira is here.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(of("Lira is here."), json!([{ "by": "owner", "text": "Pilot and Lira, one" }]));
    let _ = std::fs::remove_dir_all(dir);
}

/// Two bots who may change one file at once are told of each other: the first one too, who is given his words a moment earlier. Not in a round where all but the lead are told to change nothing; of another room of the workspace as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_works_at_the_same_moment_is_told_so() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "m1", "Fix the basket", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    let beside = |b: &str| words(&app, &core, ROOM, b).lines().find_map(|l| l.strip_prefix("At work in this same workspace at this very moment: ").map(|l| l.split('.').next().unwrap().to_string()));
    assert_eq!(beside(P), None);
    core.end(&chat(&app, ROOM, P), "answered", "We share it.\n@sova: fix src/cart.ts\n@lira: rewrite the texts in src/cart.ts");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((beside(S), beside(L)), (Some("Lira".to_string()), Some("Sova".to_string())));
    for b in [S, L] { core.end(&chat(&app, ROOM, b), "answered", "ok"); }
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, P), "answered", "The result.");
    run(&app, &core, &mut now, 2).await;
    // (all of one room, two at a time: only the lead may change files there. In another room a bot is at work)
    make(&app, "rm_two", &[L, S]);
    say(&app, "rm_two", "m2", "And here", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    roomrun::say(&app, ROOM, &Message { rid: "m3".into(), text: "All of you?".into(), all: true, shown: vec![P.into(), S.into(), L.into()], ..Default::default() }, now).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert_eq!(beside(P), Some("Lira".to_string()));
    core.end(&chat(&app, "rm_two", L), "answered", "ok");
    core.end(&chat(&app, ROOM, P), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((beside(S), beside(L)), (None, None));
    let _ = std::fs::remove_dir_all(dir);
}

/// The owner deletes a room while the chat of its first bot is being opened: the chat goes too, and stands in no record — also when the service has gone in that moment.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_room_deleted_while_a_chat_is_being_opened() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    core.wrong("POST /api/projects/orbit-api/sessions", Fault::Hold);
    say(&app, ROOM, "r1", "Hello", &[], now).unwrap();
    now += 11_000;
    core.clock.store((now / 1000) as usize, SeqCst);
    core.show(&app);
    let one = { let (app, now) = (app.clone(), now); tokio::spawn(async move { crate::botinbox::pass(&app, now).await }) };
    soon("the chat is asked for", || core.hits.lock().unwrap().iter().any(|h| h.starts_with("POST /api/projects/orbit-api/sessions"))).await;
    assert!(roomrun::remove(&app, ROOM, now).unwrap());
    core.go.notify_one();
    one.await.unwrap();
    soon("the pump is done", || crate::botinbox::idle_for_tests(&app)).await;
    run(&app, &core, &mut now, 5).await;
    let threads = |app: &App| crate::bots::one(app, P).unwrap().threads.len();
    assert_eq!((core.chats.lock().unwrap().len(), threads(&app), left(&app, "SELECT COUNT(*) FROM room_gone")), (0, 0, 0));
    // the service went between the bot's record and that look: the record names a chat of a room that is no more
    make(&app, "rm_two", &[P, S]);
    say(&app, "rm_two", "r2", "And here", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((core.chats.lock().unwrap().len(), threads(&app)), (1, 1));
    for t in ["rooms", "room_members", "room_feed", "room_requests", "room_turns"] { put(&app, &format!("DELETE FROM {t}")); }
    let app = again(&app, &core);
    assert_eq!((threads(&app), app.hub.room_of(WS, core.chats.lock().unwrap().keys().next().unwrap()).as_deref()), (0, Some("gone")));
    run(&app, &core, &mut now, 5).await;
    assert_eq!((core.chats.lock().unwrap().len(), left(&app, "SELECT COUNT(*) FROM room_gone")), (0, 0));
    let _ = std::fs::remove_dir_all(dir);
}

/// A process of the workspace has made a chat that calls itself a room's: the app shows it nowhere. It is found where no room has a chat too, and goes when it is ten minutes old.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_that_calls_itself_a_rooms() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    core.clock.store((now / 1000) as usize, SeqCst);
    core.chats.lock().unwrap().insert("5e570000-0000-4000-8000-000000000000".into(), Chat { made: json!({ "title": "Helper", "origin": "room" }), status: "idle".into(), extra: json!({}), at: (now / 1000) as usize, ..Default::default() });
    core.show(&app);
    assert_eq!((app.hub.room_workspaces().len(), app.hub.room_strays()), (0, vec![WS.to_string()]));
    run(&app, &core, &mut now, 3).await;
    assert_eq!(core.chats.lock().unwrap().len(), 1, "one being opened this moment looks the same");
    now += 600_000;
    run(&app, &core, &mut now, 5).await;
    assert_eq!((core.chats.lock().unwrap().len(), app.hub.room_strays().len()), (0, 0));
    let _ = std::fs::remove_dir_all(dir);
}

/// Right after a release a workspace that stands is remembered with the adapter it had: a room can be made there all the same, for it comes up with the present one. One that runs with an adapter of before is told of.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_in_a_workspace_that_stands() {
    let (app, core, dir) = rig().await;
    core.old.store(true, SeqCst);
    let _ = crate::bots::reachable(&app, WS).await;
    let make = |rid: &str| { let (app, b) = (app.clone(), json!({ "rid": rid, "workspace": WS, "name": "New", "bots": [P, S], "lead": P })); async move { crate::roomapi::create(Of(app), Ok(Json(b))).await.map(|_| ()).map_err(|e| e.1["why"].as_str().unwrap().to_string()) } };
    core.show(&app);
    assert_eq!(make("a").await, Err("adapter".to_string()));
    core.stopped.store(true, SeqCst);
    core.show(&app);
    assert_eq!(make("b").await, Ok(()));
    let _ = std::fs::remove_dir_all(dir);
}

/// A message that is nothing but names is refused before anybody begins; with a picture it says something.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_alone_asks_nothing() {
    let (app, _core, dir) = rig().await;
    let write = |rid: &str, text: &str, files: Value| { let (app, b) = (app.clone(), json!({ "rid": rid, "text": text, "files": files, "all": true, "shown": [P, S, L] })); async move { crate::roomapi::message(Of(app), Path(ROOM.to_string()), Ok(Json(b))).await.map(|_| ()).map_err(|e| (e.1["why"].as_str().unwrap().to_string(), e.1["error"].as_str().unwrap().to_string())) } };
    assert_eq!(write("a", "@all, ", json!([])).await, Err(("content".to_string(), "Write what to ask".to_string())));
    assert!(feed(&app, ROOM).is_empty() && turns(&app, ROOM).iter().all(|t| t.is == Is::Done));
    assert_eq!((write("b", "@all, ", json!([{ "mime": "image/png", "data": "iVBORw0KGgo=" }])).await, write("c", "@all, are you here?", json!([])).await), (Ok(()), Ok(())));
    let _ = std::fs::remove_dir_all(dir);
}
