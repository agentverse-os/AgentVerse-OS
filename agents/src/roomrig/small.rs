//! What the great scenes and the random lives of roomrig.rs would not notice: the word each wait has on the page, whose place is the next one, what a bot is told
//! besides, what a press does where there is nothing to press. Found by taking every rule of the rooms back once: each of these held one that nothing else did.
use super::*;
use crate::roomrules::Is;
use crate::roomrun::{beside, Beside};

fn going(app: &App, room: &str) -> Vec<(String, bool, Option<String>)> { turns(app, room).into_iter().filter(|t| t.is != Is::Done).map(|t| (t.bot, t.begun, t.waits_for)).collect() }
fn put(app: &App, sql: &str) { app.store.tx(|c| Ok(c.execute(sql, [])?)).unwrap(); }

/// Why a turn does not go on has one word of the page for each reason: of the record that waits here, and, once it was given, of the record of the chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_wait_has_its_word() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    core.no_file.store(1_000, SeqCst);
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    for (why, shown) in [("limit", "waits limit"), ("busy", "waits busy"), ("behind", "waits busy"), ("places", "line"), ("budget", "waits spending"), ("silent", "waits silent"), ("files", "waits files"), ("settings", "waits settings"), ("account", "waits settings"), ("engine", "waits settings"), ("unreadable", "waits settings"),
        ("stopped", "begins"), ("starting", "begins"), ("waking", "begins"), ("retry", "waits retry"), ("a new one", "waits retry")] {
        put(&app, &format!("UPDATE bot_inbox SET state = 'waiting', why = '{why}' WHERE kind = 'room'"));
        roomrun::pass(&app, WS, now);
        assert_eq!(page(&app, ROOM).await.2, [format!("P {shown}")], "{why}");
    }
    core.no_file.store(0, SeqCst);
    put(&app, "UPDATE bot_inbox SET why = NULL, next_at = 0");
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, P);
    let (soon, past) = (now + 900_000, now - 1);
    let next = |waits: Value| json!({ "engine_next": { "agent": "codex", "at": 1, "waits": waits } });
    for (status, extra, shown) in [("working", json!({}), "thinks"), ("starting", json!({}), "thinks"), ("waiting", json!({}), "waits owner"), ("idle", json!({ "pending": 1 }), "waits owner"), ("idle", json!({ "limit_until": soon, "waits_for": "limit" }), "waits limit"),
        ("idle", json!({ "limit_until": soon }), "waits limit"), ("idle", json!({ "limit_until": past, "waits_for": "limit" }), "waits limit"), ("idle", json!({ "waits_for": "limit" }), "waits stood"), ("idle", json!({ "waits_for": "slot" }), "waits slot"), ("idle", json!({ "waits_for": "pause" }), "waits pause"),
        ("idle", json!({ "waits_for": "budget" }), "waits budget"), ("idle", json!({ "waits_for": "host_limit" }), "waits spending"), ("idle", json!({ "waits_for": "settings" }), "waits settings"), ("idle", json!({ "waits_for": "day_budget" }), "waits retry"), ("idle", next(json!("turn")), "waits settings"),
        ("idle", next(Value::Null), "thinks"), ("idle", json!({}), "thinks")] {
        core.set(&c, |c| (c.status, c.extra) = (status.into(), extra.clone()));
        core.show(&app);
        roomrun::pass(&app, WS, now);
        assert_eq!(page(&app, ROOM).await.2, [format!("P {shown}")], "{status} {extra}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Of the records of a workspace: who asks the owner, who has begun a turn of his own, whose workers and helpers go on while he rests, since when; nobody else's work, none of one who has left.
#[test]
fn what_a_bot_does_beside_his_turns() {
    let m = |bot: &str, chat: Option<&str>, left: bool| Member { bot: bot.into(), chat: chat.map(str::to_string), left_at: left.then_some(1), ..Default::default() };
    let r = Room { id: ROOM.into(), workspace: WS.into(), name: "R".into(), lead: P.into(), everyone: false, n: 0, day_usd: 0.0, day: String::new(), day_cost: 0.0, day_more: 0.0, day_unpriced: false, created_at: 1, updated_at: 1, members: vec![m(P, Some("c1"), false), m(S, Some("c2"), true), m(L, None, false)], ..Default::default() };
    let him = |more: Value| { let mut v = json!({ "id": "c1", "status": "idle", "created_at": 1 }); for (k, x) in more.as_object().unwrap() { v[k] = x.clone(); } v };
    let worker = |more: Value| { let mut v = json!({ "id": "w1", "status": "idle", "created_at": 5, "bot": { "id": P, "kind": "worker", "by": "c1" } }); for (k, x) in more.as_object().unwrap() { v[k] = x.clone(); } v };
    let one = |state, why, since| vec![Beside { bot: P.into(), state, why, since }];
    // (what was read of his journal last is event 7: a record as old as that says nothing of what he does now)
    let r = { let mut r = r; r.members[0].seen_seq = 7; r };
    for (records, want) in [
        (vec![him(json!({ "status": "working", "last_seq": 7 }))], vec![]), (vec![him(json!({ "status": "working", "last_seq": 8 }))], one("thinks", "", 0)), (vec![him(json!({ "status": "waiting", "last_seq": 6 }))], vec![]), (vec![him(json!({ "status": "waiting", "last_seq": 8 }))], one("waits", "owner", 0)),
        (vec![him(json!({ "status": "working", "last_seq": 7 })), worker(json!({ "status": "working" }))], one("apart", "", 5_000)),
        (vec![him(json!({}))], vec![]),
        (vec![him(json!({ "status": "working" }))], one("thinks", "", 0)), (vec![him(json!({ "status": "starting" }))], one("thinks", "", 0)),
        (vec![him(json!({ "status": "waiting" }))], one("waits", "owner", 0)), (vec![him(json!({ "pending": 1 }))], one("waits", "owner", 0)), (vec![him(json!({ "status": "exited", "pending": 1 }))], vec![]),
        (vec![him(json!({})), worker(json!({ "status": "working" }))], one("apart", "", 5_000)),
        (vec![him(json!({})), worker(json!({}))], vec![]), (vec![him(json!({})), worker(json!({ "status": "exited", "background": 1, "limit_until": null }))], vec![]),
        (vec![him(json!({})), worker(json!({ "background": 1 }))], one("apart", "", 5_000)), (vec![him(json!({})), worker(json!({ "limit_until": 9 }))], one("apart", "", 5_000)), (vec![him(json!({})), worker(json!({ "limit_until": 9, "continues": false }))], vec![]),
        (vec![him(json!({})), worker(json!({ "status": "waiting" }))], one("apart", "owner", 5_000)), (vec![him(json!({})), worker(json!({ "pending": 2 }))], one("apart", "owner", 5_000)),
        (vec![him(json!({})), worker(json!({ "status": "working", "bot": { "id": P, "kind": "worker", "by": "c9" } }))], vec![]), (vec![him(json!({})), worker(json!({ "status": "working", "bot": { "id": P, "kind": "chat", "by": "c1" } }))], vec![]),
        (vec![him(json!({ "tasks": [{ "task_type": "local_agent", "started_at": 7 }, { "task_type": "local_bash", "started_at": 3 }] }))], one("apart", "", 7)), (vec![him(json!({ "tasks": [{ "task_type": "local_bash", "started_at": 3 }] }))], vec![]),
        (vec![him(json!({ "tasks": [{ "task_type": "local_agent", "started_at": 7_000 }] })), worker(json!({ "status": "working" })), worker(json!({ "status": "working", "created_at": 9 }))], one("apart", "", 5_000)),
        (vec![him(json!({ "status": "working" })), worker(json!({ "status": "working" }))], one("thinks", "", 0)),
        (vec![json!({ "id": "c2", "status": "working" }), json!({ "id": "c7", "status": "working" })], vec![]),
    ] { assert_eq!(beside(&r, &records), want, "{records:?}"); }
}

/// The places: two think in all the rooms of the workspace, and the next one is the owner's word, whoever has waited longer; among words of one kind the oldest. A word that joins one in line is no second turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owners_word_has_the_next_place() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    for id in ["rm_a", "rm_b", "rm_c"] { make(&app, id, &[P, S, L]); }
    say(&app, ROOM, "r1", "one", &[P], now).unwrap();
    say(&app, "rm_a", "a1", "a", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    // (Lira is asked by a colleague in the first room, then twice by the owner in two others)
    core.end(&chat(&app, ROOM, P), "answered", "ok\n@lira: take a look");
    say(&app, "rm_c", "c1", "c", &[P], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert_eq!((going(&app, ROOM), at_work(&app, &core, "rm_a"), at_work(&app, &core, "rm_c")), (vec![(L.to_string(), false, None)], vec![S.to_string()], vec![P.to_string()]));
    say(&app, "rm_b", "b1", "b", &[L], now).unwrap();
    say(&app, "rm_b", "b2", "and more", &[L], now).unwrap();
    say(&app, "rm_c", "c2", "d", &[S], now).unwrap();
    assert_eq!((going(&app, "rm_b").len(), page(&app, "rm_b").await), (1, ("working".to_string(), 1, vec!["L line".to_string()])));
    core.end(&chat(&app, "rm_a", S), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((at_work(&app, &core, "rm_b"), words(&app, &core, "rm_b", L).ends_with("b\n\nThen he adds:\nand more"), going(&app, ROOM)), (vec![L.to_string()], true, vec![(L.to_string(), false, None)]), "the older of the owner's words, both of it");
    core.end(&chat(&app, "rm_b", L), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((at_work(&app, &core, "rm_c"), going(&app, ROOM)[0].1), (vec![P.to_string(), S.to_string()], false));
    core.end(&chat(&app, "rm_c", S), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(at_work(&app, &core, ROOM), [L]);
    let _ = std::fs::remove_dir_all(dir);
}

/// ■ of one who has not been given his turn: one line at once, his record goes no more, nobody is interrupted, he who had asked goes on. ■ of one with nothing going is no line, whatever the others do; so is ■ of a room at rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_of_one_who_has_not_begun() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, S), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    core.set(&chat(&app, ROOM, S), |c| c.extra = json!({ "limit_until": now + 3 * 3_600_000 }));
    say(&app, ROOM, "r2", "two", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: one\n@lira: two");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((page(&app, ROOM).await.2, queue(&app)), (vec!["S waits limit".to_string(), "L thinks".into()], 1));
    roomrun::stop(&app, ROOM, Some(S), now).unwrap();
    assert_eq!((told(&app, ROOM).pop().unwrap(), queue(&app)), ("S[stopped]".to_string(), 0));
    run(&app, &core, &mut now, 2).await;
    assert_eq!((core.log(&format!("inbox {}", turns(&app, ROOM)[0].inbox.unwrap())), at_work(&app, &core, ROOM)), (1, vec![L.to_string()]));
    core.end(&chat(&app, ROOM, L), "answered", "two is ready");
    run(&app, &core, &mut now, 2).await;
    assert!(words(&app, &core, ROOM, P).contains("(Sova was stopped by the owner)\n  [6] Lira: two is ready\nYou wait for nobody any more"), "{}", words(&app, &core, ROOM, P));
    // he thinks, and a worker of his is at work; she has nothing
    core.worker(P, &chat(&app, ROOM, P));
    run(&app, &core, &mut now, 1).await;
    let had = told(&app, ROOM).len();
    roomrun::stop(&app, ROOM, Some(L), now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM).len(), at_work(&app, &core, ROOM)), (had, vec![P.to_string()]));
    core.end(&chat(&app, ROOM, P), "answered", "The result.");
    for w in core.chats.lock().unwrap().values_mut() { if w.made["bot"]["kind"] == "worker" { w.status = "exited".into(); } }
    run(&app, &core, &mut now, 2).await;
    let had = told(&app, ROOM).len();
    for b in [Some(P), None] { roomrun::stop(&app, ROOM, b, now).unwrap(); run(&app, &core, &mut now, 2).await; }
    assert_eq!((told(&app, ROOM).len(), room(&app).members.iter().filter(|m| m.stop_at.is_some()).count(), page(&app, ROOM).await.1), (had, 0, 0));
    // … and of one in line for a place: the same, and nothing of him was ever made
    make(&app, "rm_line", &[P, S, L]);
    core.set(&chat(&app, ROOM, S), |c| c.extra = json!({}));
    say(&app, "rm_line", "n1", "all", &[P, S, L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert_eq!(page(&app, "rm_line").await.2, ["P thinks", "S thinks", "L line"]);
    roomrun::stop(&app, "rm_line", Some(L), now).unwrap();
    assert_eq!((told(&app, "rm_line").pop().unwrap(), page(&app, "rm_line").await.2), ("L[stopped]".to_string(), vec!["P thinks".to_string(), "S thinks".into()]));
    let _ = std::fs::remove_dir_all(dir);
}

/// "Continue" goes on once with what the newest request has left, and with nothing else: not while it is open, not when it is over, not after ■. What comes of it
/// is told as any end. The day's money is that of the day: on the next one it goes on and adds nothing. A word of the owner to one who was busy waits for the money
/// like any other turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn go_on_is_for_what_stands() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    assert_eq!(roomrun::go_on(&app, ROOM, now), Err(Wrong::Late), "nothing was ever asked here");
    put(&app, "UPDATE rooms SET day_usd = 0.08");
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    assert_eq!(roomrun::go_on(&app, ROOM, now), Err(Wrong::Late), "open");
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "ok\n@sova: check");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, S), "answered", "checked");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, ROOM), pushes(&app)), ((State::Limit, "day".to_string()), vec!["Release 1.4: the daily limit".to_string()]));
    // (the owner's day, by the clock of his settings: the next one)
    now += 86_400_000;
    roomrun::go_on(&app, ROOM, now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((at_work(&app, &core, ROOM), usd(room(&app).day_more)), (vec![P.to_string()], 0.0));
    core.end(&chat(&app, ROOM, P), "answered", "The result.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, ROOM).0, pushes(&app), roomrun::go_on(&app, ROOM, now)), (State::Over, vec!["Release 1.4: the daily limit".to_string(), "Release 1.4: the answer is ready".into()], Err(Wrong::Late)));
    // … late, for one who waits for her leave while the others end: her second word begins when there is money
    say(&app, ROOM, "r2", "one", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.set(&chat(&app, ROOM, S), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
    say(&app, ROOM, "r3", "and more", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    put(&app, "UPDATE rooms SET day_usd = 5");
    core.end(&chat(&app, ROOM, P), "answered", "looking\n@lira: fix it");
    run(&app, &core, &mut now, 1).await;
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 2).await;
    for (b, t) in [(L, "fixed it"), (P, "The result.")] { core.end(&chat(&app, ROOM, b), "answered", t); run(&app, &core, &mut now, 2).await; }
    assert_eq!((state(&app, ROOM).0, going(&app, ROOM).len()), (State::Over, 2));
    put(&app, "UPDATE rooms SET day_usd = 0.08");
    core.set(&chat(&app, ROOM, S), |c| { c.status = "working".into(); c.extra = json!({}); });
    core.end(&chat(&app, ROOM, S), "answered", "one from me too");
    run(&app, &core, &mut now, 3).await;
    assert_eq!((going(&app, ROOM), usd(room(&app).day_cost)), (vec![(S.to_string(), false, Some("money".to_string()))], 0.25), "0.25 of 0.08: and what she waits for is said");
    put(&app, "UPDATE rooms SET day_usd = 5");
    run(&app, &core, &mut now, 2).await;
    assert!(at_work(&app, &core, ROOM) == [S] && words(&app, &core, ROOM, S).contains("This comes to you late"));
    let _ = std::fs::remove_dir_all(dir);
}

/// What a bot is told besides the news: his asks that did not go when none were left; of a long feed the last forty lines, and how many he is not shown; what a late answer asked is news, not an ask to him; an ask above a stop
/// is not asked again. Twenty pictures are eighteen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_he_is_told_besides() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "let us begin", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    put(&app, "UPDATE room_requests SET hands = 7");
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: one\n@lira: two");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(at_work(&app, &core, ROOM), [S], "one ask was left");
    core.end(&chat(&app, ROOM, S), "answered", "one is ready");
    run(&app, &core, &mut now, 2).await;
    let w = words(&app, &core, ROOM, P);
    assert!(at_work(&app, &core, ROOM) == [P] && w.contains("\nNot passed on, no asks were left:\n  to Lira: two\nNo asks between bots are left for this request"), "{w}");
    core.end(&chat(&app, ROOM, P), "answered", "The result without Lira.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(state(&app, ROOM), (State::Limit, "asks".to_string()));
    // sixty lines later she is asked for the first time
    for k in 0..56 { app.store.tx(|c| rooms::add(c, ROOM, &Line { kind: "answer".into(), bot: S.into(), request: 1, text: format!("line {k}"), data: json!({ "asks": [{ "to": L, "text": format!("ask {k}") }], "late": true }), at: now, ..Default::default() })).unwrap(); }
    say(&app, ROOM, "r2", "Lira, are you here?", &[L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let w = words(&app, &core, ROOM, L);
    assert!(w.contains("Said since your last turn here, data indented (20 older left out):\n  [21] Sova (a late answer): line 16\n    asks Lira: ask 16\n") && w.matches("\n  [").count() == 40 && !w.contains("asks you, as a colleague"), "{w}");
    core.end(&chat(&app, ROOM, L), "answered", "here");
    run(&app, &core, &mut now, 2).await;
    let files = roomrun::files_dir(&app, ROOM);
    std::fs::create_dir_all(&files).unwrap();
    let all: Vec<Value> = (0..20).map(|k| { std::fs::write(files.join(format!("p{k}.png")), [7u8; 30]).unwrap(); json!({ "file": format!("p{k}.png"), "mime": "image/png" }) }).collect();
    roomrun::say(&app, ROOM, &Message { rid: "r3".into(), files: all, shown: vec![P.into()], ..Default::default() }, now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let given = core.bodies.lock().unwrap().values().last().unwrap()["content"].as_array().unwrap().clone();
    assert!(given.len() == 19 && given[0]["text"].as_str().unwrap().contains("\n2 of the owner's pictures did not fit"), "{} {}", given.len(), given[0]["text"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// The adapter of the workspace does not answer: everybody waits for that, keeps his place, and nobody's ten minutes run. Two who wait for reasons of their own: the feed has a line for each, with his own. The room can only wait
/// again after the owner has written: he is told again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_waits_and_for_what() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "all", &[P, S, L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.away.store(true, SeqCst);
    app.hub.set_projects(vec![json!({ "name": WS, "status": "running", "hub": false, "sessions": [], "ptys": [] })]);
    run(&app, &core, &mut now, 1).await;
    now += 2 * roomrun::WAIT_MS;
    run(&app, &core, &mut now, 2).await;
    assert_eq!((page(&app, ROOM).await.2, told(&app, ROOM).len()), (vec!["P waits silent".to_string(), "S waits silent".into(), "L line".into()], 1));
    core.away.store(false, SeqCst);
    run(&app, &core, &mut now, 1).await;
    core.set(&chat(&app, ROOM, P), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
    core.set(&chat(&app, ROOM, S), |c| { c.status = "idle".into(); c.extra = json!({ "waits_for": "slot" }); });
    run(&app, &core, &mut now, 2).await;
    assert_eq!(at_work(&app, &core, ROOM), [P, S, L]);
    core.end(&chat(&app, ROOM, L), "answered", "ok");
    run(&app, &core, &mut now, 1).await;
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 2).await;
    // (nobody is there to go on)
    let waits = |app: &App| feed(app, ROOM).iter().filter(|l| l.data["code"] == "waits").map(|l| (l.bot.clone(), l.data["for"].as_str().unwrap().to_string())).collect::<Vec<_>>();
    assert_eq!((waits(&app), pushes(&app).last().cloned()), (vec![], Some("Release 1.4: waiting for one of the bots".to_string())));
    say(&app, ROOM, "r2", "Lira, and you?", &[L], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, L), "answered", "I am here");
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 2).await;
    assert_eq!(pushes(&app).iter().filter(|p| p.ends_with("waiting for one of the bots")).count(), 2, "{:?}", pushes(&app));
    // one of them can: the two others have their lines
    core.set(&chat(&app, ROOM, P), |c| { c.status = "working".into(); c.extra = json!({}); });
    core.end(&chat(&app, ROOM, P), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    say(&app, ROOM, "r3", "Lira, ask Sova", &[L], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, L), "answered", "I will ask.\n@sova: how is it going");
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 3).await;
    // (she was asked in the round that had to go on without her: one line has said it)
    let w = words(&app, &core, ROOM, L);
    assert!(waits(&app) == [(S.to_string(), "slot".to_string())] && at_work(&app, &core, ROOM).contains(&L.to_string()) && w.contains("(Sova does not answer yet; the others went on without waiting)\nYou wait for nobody any more"), "{:?} {w}", told(&app, ROOM));
    let _ = std::fs::remove_dir_all(dir);
}

/// A workspace that is deleted in the middle: the request stands with its line, and asks nothing. The marks of the hidden chats are there again before the first record comes in, with a service that has begun anew: they say
/// nothing then either. The home of a bot who has never spoken is laid before his chat is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_there_after_the_end() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert!(core.files.lock().unwrap().keys().filter(|f| f.ends_with("/SOUL.md")).count() == 2, "{:?}", core.files.lock().unwrap().keys());
    let c = chat(&app, ROOM, P);
    let a = again(&app, &core);
    let s = a.hub.record_of(WS, &c).unwrap();
    assert_eq!((a.hub.room_of(WS, &c).as_deref(), s["room"].as_str()), (Some(ROOM), Some(ROOM)));
    core.lost_ws.store(true, SeqCst);
    run(&app, &core, &mut now, 14).await;
    assert_eq!((state(&app, ROOM), told(&app, ROOM), pushes(&app).len(), crate::roomapi::cards(&app).len()), ((State::Stopped, "workspace".to_string()), vec!["me: one".to_string(), "[workspace]".into()], 0, 0));
    let _ = std::fs::remove_dir_all(dir);
}

/// Every refusal of the routes has its status, its code and, of a body, the field — whatever the page has sent; a body too large for the route is a message too large, in words. What is kept of a picture is shown as what it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_refusal_has_its_code() {
    use crate::botinbox::Said;
    use crate::roomapi as api;
    let (app, core, dir) = rig().await;
    let no = |r: Result<Json<Value>, Said>| match r { Err(e) => { assert!(e.1["error"].as_str().is_some_and(|w| w.chars().count() > 10), "{}", e.1); format!("{} {} {}", e.0.as_u16(), e.1["why"].as_str().unwrap(), e.1["field"].as_str().unwrap_or("")).trim_end().to_string() } Ok(Json(v)) => panic!("{v}") };
    let put = |b: Value, k: &str, v: Value| { let mut b = b; b[k] = v; b };
    let png = json!({ "mime": "image/png", "data": "iVBORw0KGgo=" });
    let m = json!({ "rid": "m1", "text": "one", "shown": [P] });
    let says = |id: &str, b: Value| api::message(Of(app.clone()), Path(id.to_string()), Ok(Json(b)));
    for (b, want) in [
        (json!([]), "400 body body"), (put(m.clone(), "rid", json!("")), "400 body rid"), (put(m.clone(), "rid", json!("a b")), "400 body rid"), (put(m.clone(), "rid", json!(7)), "400 body rid"),
        (put(m.clone(), "to", json!("sova")), "400 body to"), (put(m.clone(), "to", json!(["sova"])), "400 body to"), (put(m.clone(), "to", json!([S, S, S, S, S, S, S])), "400 body to"), (put(m.clone(), "shown", json!([7])), "400 body shown"),
        (put(m.clone(), "text", json!("ö".repeat(100_001))), "400 too_long text"), (put(m.clone(), "text", json!(" \n")), "400 content text"), (put(m.clone(), "files", json!({})), "400 body files"),
        (put(m.clone(), "files", json!(vec![png.clone(); 20])), "400 content files"), (put(put(m.clone(), "text", json!("")), "files", json!(vec![png.clone(); 21])), "400 content files"), (put(m.clone(), "files", json!([{ "mime": "image/svg+xml", "data": "aa" }])), "400 content files"),
    ] { assert_eq!(no(says(ROOM, b.clone()).await), want, "{}", b.to_string().chars().take(200).collect::<String>()); }
    assert_eq!(no(says("rm_none", m.clone()).await), "404 gone");
    // (twenty without a word are taken; nothing is left of a message that was refused)
    assert!(std::fs::read_dir(roomrun::files_dir(&app, ROOM)).is_err());
    core.spent.store(true, SeqCst);
    assert_eq!(no(says(ROOM, m.clone()).await), "402 spending");
    core.spent.store(false, SeqCst);
    let v = match says(ROOM, json!({ "rid": "m2", "files": vec![png.clone(); 20], "shown": [P] })).await { Ok(Json(v)) => v, Err(e) => panic!("{}", e.1) };
    assert_eq!((v["line"]["files"].as_array().unwrap().len(), v["again"].as_bool()), (20, Some(false)));
    core.spent.store(true, SeqCst);
    assert_eq!(match says(ROOM, json!({ "rid": "m2", "text": "x", "shown": [S] })).await { Ok(Json(v)) => v["again"].clone(), Err(e) => panic!("{}", e.1) }, true, "it was written: nothing is asked of it again");
    core.spent.store(false, SeqCst);
    // the body as a whole, over the wire
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}/m/{ROOM}", l.local_addr().unwrap());
    let r = axum::Router::new().route("/m/{id}", axum::routing::post(api::message).layer(axum::extract::DefaultBodyLimit::max(200))).with_state(app.clone());
    tokio::spawn(async move { axum::serve(l, r).await });
    let sent = |b: String| { let at = at.clone(); async move { let r = reqwest::Client::new().post(at).header("content-type", "application/json").body(b).send().await.unwrap(); (r.status().as_u16(), r.json::<Value>().await.unwrap()["why"].as_str().unwrap().to_string()) } };
    assert_eq!((sent(json!({ "rid": "m3", "text": "x".repeat(400) }).to_string()).await, sent("{".into()).await), ((400, "content".to_string()), (400, "body".to_string())));
    // a room made, changed, stopped, gone on with
    let made = |b: Value| api::create(Of(app.clone()), Ok(Json(b)));
    let new = json!({ "rid": "new", "workspace": WS, "name": "One more room", "bots": [P, S], "lead": P });
    crate::botadapter::seen(&app, WS, &json!({ "bot_inbox": 1 }), 1);
    assert_eq!(no(made(new.clone()).await), "409 adapter");
    crate::botadapter::seen(&app, WS, &json!({ "bot_inbox": 1, "bot_rooms": 1 }), 2);
    for k in 1..rooms::ROOMS_MAX { make(&app, &format!("rm_{k}"), &[P, S]); }
    assert_eq!(no(made(new.clone()).await), "409 many");
    assert_eq!(no(made(put(new.clone(), "bots", json!("ab"))).await), "400 body bots");
    let mut rx = app.hub.frames();
    let saved = |b: Value| api::save(Of(app.clone()), Path(ROOM.into()), Ok(Json(b)));
    for (b, want) in [(json!({ "everyone": 1 }), "400 body everyone"), (json!({ "lead": 1 }), "400 body lead"), (json!({ "lead": "ffffffffffff" }), "400 body lead"), (json!({ "day_usd": "5" }), "400 body day_usd"), (json!({ "day_usd": -1 }), "400 body day_usd"), (json!({ "day_usd": 1e6 }), "400 body day_usd")] { assert_eq!(no(saved(b.clone()).await), want, "{b}"); }
    assert!(rx.try_recv().is_err());
    assert_eq!(match saved(json!({ "lead": S })).await { Ok(Json(v)) => (v["lead"].clone(), v["everyone"].clone()), Err(e) => panic!("{}", e.1) }, (json!(S), json!(false)));
    assert_eq!(rx.try_recv().map(|f| f["room"].clone()).ok(), Some(json!(ROOM)), "the other devices hear of it");
    assert_eq!(no(api::save(Of(app.clone()), Path("rm_none".into()), Ok(Json(json!({})))).await), "404 gone");
    let stopped = |id: &str, b: Value| api::stop(Of(app.clone()), Path(id.to_string()), Ok(Json(b)));
    assert_eq!((no(stopped(ROOM, json!({ "bot": "sova" })).await), no(stopped(ROOM, json!({ "bot": 1 })).await), no(stopped("rm_none", json!({})).await)), ("400 body bot".to_string(), "400 body bot".to_string(), "404 gone".to_string()));
    let goes = |id: &str, b: Value| api::go_on(Of(app.clone()), Path(id.to_string()), Ok(Json(b)));
    let q = app.store.read(|c| rooms::newest(c, ROOM)).unwrap().unwrap().id;
    assert_eq!((no(goes(ROOM, json!({})).await), no(goes(ROOM, json!({ "request": q })).await), no(goes("rm_none", json!({ "request": 1 })).await)), ("400 body request".to_string(), "409 late".to_string(), "404 gone".to_string()));
    // its pictures, by their kind
    let files = roomrun::files_dir(&app, ROOM);
    for (name, kind) in [("a.png", "image/png"), ("a.jpeg", "image/jpeg"), ("a.gif", "image/gif"), ("a.webp", "image/webp")] {
        std::fs::write(files.join(name), [1u8]).unwrap();
        let r = match api::file(Of(app.clone()), Path((ROOM.into(), name.into()))).await { Ok(r) => r, Err(e) => panic!("{}", e.1) };
        assert_eq!((r.headers()["content-type"].to_str().unwrap(), r.headers()["x-content-type-options"].to_str().unwrap()), (kind, "nosniff"));
    }
    std::fs::write(files.join("a.html"), [1u8]).unwrap();
    for name in ["a.html", "none.png", "../rooms"] { assert_eq!(api::file(Of(app.clone()), Path((ROOM.into(), name.into()))).await.err().map(|e| e.0.as_u16()), Some(404), "{name}"); }
    assert_eq!(api::file(Of(app.clone()), Path(("rm_none".into(), "a.png".into()))).await.err().map(|e| e.0.as_u16()), Some(404));
    // nobody is left in it
    for b in [P, S, L] { let _ = crate::bots::delete(Of(app.clone()), Path(b.to_string())).await.unwrap(); }
    assert_eq!((no(says(ROOM, put(m.clone(), "shown", json!([]))).await), no(goes(ROOM, json!({ "request": q })).await)), ("409 empty".to_string(), "409 empty".to_string()));
    let v = match api::get(Of(app.clone()), Path(ROOM.into()), Query(Default::default())).await { Ok(Json(v)) => v, Err(e) => panic!("{}", e.1) };
    assert_eq!((v["room"]["problem"].as_str(), v["members"].as_array().unwrap().iter().map(|m| (m["name"].as_str().unwrap(), m["gone"].as_bool().unwrap())).collect::<Vec<_>>()), (Some("empty"), vec![("Pilot", true), ("Sova", true), ("Lira", true)]));
    let _ = std::fs::remove_dir_all(dir);
}

/// The lines under the feed: whoever is in line stands last; the number in the list counts who is at work or in line, not one who is late and only waits; ■ of one
/// has no reason any more, and nothing is "being stopped" in a workspace that is stopped. Two asks to one bot of one answer have each its text on the card.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_stands_where_on_the_page() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "all", &[P, S, L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.set(&chat(&app, ROOM, S), |c| { c.status = "idle".into(); c.extra = json!({ "limit_until": now + 3 * 3_600_000, "waits_for": "limit" }); });
    run(&app, &core, &mut now, 2).await;
    assert_eq!(page(&app, ROOM).await, ("working".to_string(), 3, vec!["P thinks".to_string(), "S waits limit".into(), "L thinks".into()]));
    core.end(&chat(&app, ROOM, L), "answered", "ok");
    run(&app, &core, &mut now, 1).await;
    now += roomrun::WAIT_MS;
    core.end(&chat(&app, ROOM, P), "answered", "Without her.\n@lira: one");
    run(&app, &core, &mut now, 3).await;
    assert_eq!(page(&app, ROOM).await, ("working".to_string(), 1, vec!["S waits limit".to_string(), "L thinks".into()]), "she is late, and only waits");
    let v = body(&app).await["live"]["turns"][0].clone();
    assert!(v["late"] == true && v["until"].is_i64(), "{v}");
    core.deaf.store(100, SeqCst);
    roomrun::stop(&app, ROOM, Some(S), now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let v = body(&app).await["live"]["turns"].as_array().unwrap().iter().find(|t| t["bot"] == S).unwrap().clone();
    assert_eq!((v["state"].as_str(), v["why"].as_str(), v["until"].is_null()), (Some("stopping"), Some(""), true));
    core.stopped.store(true, SeqCst); core.restart(); core.show(&app);
    assert_eq!(page(&app, ROOM).await.2, ["L thinks"]);
    core.stopped.store(false, SeqCst); core.deaf.store(0, SeqCst);
    let _ = std::fs::remove_dir_all(dir);
    let (app, core, dir) = rig().await;
    say(&app, ROOM, "r1", "let us begin", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    put(&app, "UPDATE room_requests SET hands = 8");
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: one\n@lira: two\n@sova: three");
    run(&app, &core, &mut now, 2).await;
    let c = crate::roomapi::cards(&app).pop().unwrap();
    assert_eq!(c["left"], json!([{ "bot": S, "by": P, "text": "one; three", "cut": false }, { "bot": L, "by": P, "text": "two", "cut": false }]), "{c}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The words of a turn, without the sentences every one of them has, nor the one of who is at work beside him (harm.rs has that); `[n]` — so many asks are left.
fn given(app: &App, core: &Core, b: &str) -> String {
    let w = words(app, core, ROOM, b);
    let rest = w.split_once("Also here: ").unwrap().1.split_once(".\n").unwrap().1;
    let short = |l: &str| match l.strip_prefix("To ask another bot").and_then(|l| l.split_once("asks nobody. ")) { Some((_, n)) => format!("[{}]", n.split(' ').next().unwrap()), None => l.to_string() };
    // (nor what is told with every turn about changes of the room and about files)
    rest.lines().filter(|l| !l.starts_with("Only the owner changes who is in this room") && !l.starts_with("To give the owner a file, call send_report")).filter(|l| !l.starts_with("Always answer this in words") && !l.starts_with("Answer what you are asked and no more") && !l.starts_with("At work in this same workspace") && !l.starts_with("Only the last message of this turn") && *l != ">>>").map(short).collect::<Vec<_>>().join("\n")
}
const NEWS: &str = "Said since your last turn here, data indented:\n";

/// What a turn is told, as a whole: whose ask it is, what became of those he asked, what the others have said since — and nothing he has said or read already. The last word comes to him whose colleague has spoken again behind
/// his answer. An ask that a limit holds is news to him it was for, and no ask; of what is held he alone hears who had asked it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_each_turn_is_told_as_a_whole() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "What is in the way?", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert_eq!(given(&app, &core, P), "[8]\nThe owner writes in the room:\nWhat is in the way?");
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: one\n@lira: two");
    run(&app, &core, &mut now, 2).await;
    assert_eq!([given(&app, &core, S), given(&app, &core, L)], [("Lira: two", "one"), ("Sova: one", "two")].map(|(other, his)| format!("{NEWS}  [1] Owner: What is in the way?\n  [2] Pilot: Calling.\n    asks {other}\nPilot asks you, as a colleague:\n  {his}\n[6]")));
    core.end(&chat(&app, ROOM, S), "answered", "one is ready");
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, L), "answered", "two is ready");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(given(&app, &core, P), format!("{NEWS}  [3] Sova: one is ready\n  [4] Lira: two is ready\nEveryone you asked has finished; what they said is above.\n[6]"));
    say(&app, ROOM, "r2", "Sova, and one more", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert_eq!(given(&app, &core, S), format!("{NEWS}  [4] Lira: two is ready\n[8]\nThe owner writes in the room:\nSova, and one more"));
    core.end(&chat(&app, ROOM, P), "answered", "The result.");
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, S), "answered", "and one more is ready");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(given(&app, &core, P), format!("{NEWS}  [5] Owner to Sova: Sova, and one more\n  [7] Sova: and one more is ready\nThis is your last word on the owner's request: tell him the result, what is done and what is not. You can ask nobody any more."));
    core.end(&chat(&app, ROOM, P), "answered", "The result with it.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(state(&app, ROOM), (State::Over, String::new()));
    // Lira asks Sova, who asks her back when no ask is left
    say(&app, ROOM, "r3", "Lira, check", &[L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, L), "answered", "I will ask.\n@sova: help");
    run(&app, &core, &mut now, 2).await;
    put(&app, "UPDATE room_requests SET hands = 8 WHERE state = 'open'");
    core.end(&chat(&app, ROOM, S), "answered", "Helping.\n@lira: take it\n@pilot: take a look");
    run(&app, &core, &mut now, 2).await;
    let none = "No asks between bots are left for this request: finish it yourself, and tell the owner what is not done.";
    assert_eq!(given(&app, &core, L), format!("{NEWS}  [11] Sova: Helping.\n    asks Lira: take it\n    asks Pilot: take a look\nEveryone you asked has finished; what they said is above.\n{none}"));
    core.end(&chat(&app, ROOM, L), "answered", "Done.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, ROOM), app.store.read(|c| rooms::newest(c, ROOM)).unwrap().unwrap().q.left.iter().map(|l| (l.by.clone(), l.to.clone())).collect::<Vec<_>>()), ((State::Limit, "asks".to_string()), vec![(S.to_string(), P.to_string()), (S.to_string(), L.to_string())]));
    // … and once the owner goes on, they are asks again, of the colleague who had asked
    roomrun::go_on(&app, ROOM, now).unwrap();
    run(&app, &core, &mut now, 1).await;
    assert_eq!(given(&app, &core, L), format!("Sova asks you, as a colleague:\n  take it\nThe owner pressed \"Continue\": go on with what you were doing here, or were asked to do.\n[16]"));
    let _ = std::fs::remove_dir_all(dir);
}

/// What comes of his last message: the quiet mark is no answer when he alone was asked, nor is work without a word; two asks to one colleague are one turn of his with both; whom he asked before his helpers reported he asks once, however often he
/// says it; a name nobody has here any more is a word; of a very long answer the beginning, and how much is not shown.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_comes_of_his_last_message() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    let last = |app: &App| told(app, ROOM).pop().unwrap();
    for silent in [false, true] {
        say(&app, ROOM, &format!("q{silent}"), "Sova?", &[S], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        core.end(&chat(&app, ROOM, S), "answered", "NO_REPLY");
        // (she has done something, and said not a word)
        if silent { core.set(&chat(&app, ROOM, S), |c| for e in c.journal.iter_mut().filter(|e| e["kind"] == "assistant" || e["kind"] == "result") { if let Some(b) = e["content"].as_array_mut() { b.retain(|b| b["type"] != "text"); } else { e["text"] = json!(""); } }); }
        run(&app, &core, &mut now, 2).await;
        assert_eq!((last(&app), state(&app, ROOM).0), ("S[no_answer empty]".to_string(), State::Over), "{silent}");
    }
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "@sova: one\n@sova: two");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((feed(&app, ROOM).pop().unwrap().asked, turns(&app, ROOM).iter().filter(|t| t.bot == S && t.is != Is::Done).count()), (vec![S.to_string()], 1));
    assert!(given(&app, &core, S).contains("\nPilot asks you, as a colleague:\n  one\n  two\n["), "{}", given(&app, &core, S));
    core.end(&chat(&app, ROOM, S), "answered", "both");
    run(&app, &core, &mut now, 2).await;
    let c = chat(&app, ROOM, P);
    core.helps(&c, 3, "Calling.\n@lira: one");
    for text in ["A reminder.\n@lira: one", "And once more.\n@lira: one", "@lira: one\nWaiting for her."] { core.reports(&c); core.end(&c, "answered", text); run(&app, &core, &mut now, 1).await; }
    run(&app, &core, &mut now, 2).await;
    assert_eq!(last(&app), "P: Waiting for her. →L one", "{:?}", told(&app, ROOM));
    let _ = crate::bots::delete(Of(app.clone()), Path(S.to_string())).await.unwrap();
    core.end(&chat(&app, ROOM, L), "answered", "@sova: help\nThere is no way without her.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(last(&app), "L: @sova: help\nThere is no way without her.");
    core.end(&c, "answered", &"ö".repeat(rooms::ANSWER_MAX + 7));
    run(&app, &core, &mut now, 2).await;
    let l = feed(&app, ROOM).pop().unwrap();
    assert_eq!((l.text.chars().count(), l.data["cut"].as_u64()), (rooms::ANSWER_MAX, Some(7)));
    let _ = std::fs::remove_dir_all(dir);
}

/// One press does one thing: "Continue" on the asks that are used up is no money for a day that is used up as well — that has a card of its own, and a press of its
/// own. ■ of a room at rest leaves the request as it ended. ■ of one who was never given anything here is over at once: the next word to him goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_press_does_one_thing() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    put(&app, "UPDATE rooms SET day_usd = 0.04");
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    put(&app, "UPDATE room_requests SET hands = 8");
    core.end(&chat(&app, ROOM, P), "answered", "ok\n@sova: check");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, ROOM), usd(room(&app).day_cost)), ((State::Limit, "asks".to_string()), 0.05));
    roomrun::go_on(&app, ROOM, now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, ROOM), usd(room(&app).day_more), at_work(&app, &core, ROOM).len()), ((State::Limit, "day".to_string()), 0.0, 0));
    roomrun::go_on(&app, ROOM, now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, ROOM).0, usd(room(&app).day_more), at_work(&app, &core, ROOM)), (State::Open, 0.05, vec![S.to_string()]));
    put(&app, "UPDATE rooms SET day_usd = 0");
    core.end(&chat(&app, ROOM, S), "answered", "I have checked");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, P), "answered", "The result.");
    run(&app, &core, &mut now, 2).await;
    let had = told(&app, ROOM);
    roomrun::stop(&app, ROOM, None, now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, ROOM), told(&app, ROOM)), ((State::Over, String::new()), had));
    // (Lira has no chat in the room yet)
    say(&app, ROOM, "r2", "all", &[P, S, L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    roomrun::stop(&app, ROOM, Some(L), now).unwrap();
    say(&app, ROOM, "r3", "Lira, after all", &[L], now).unwrap();
    core.end(&chat(&app, ROOM, P), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM).into_iter().filter(|l| l.starts_with('L')).collect::<Vec<_>>(), at_work(&app, &core, ROOM)), (vec!["L[stopped]".to_string()], vec![S.to_string(), L.to_string()]));
    let _ = std::fs::remove_dir_all(dir);
}

/// Nothing is given up in a hurry: not when the service has begun and nobody has told it of the workspaces yet, however long that takes, nor when the core's list
/// is without the workspace for a minute. After two it is deleted: what was owed there is owed no more, and the devices hear of it. A turn the adapter calls
/// "running" for a week and a day ends without an answer, and the others go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_given_up_in_a_hurry() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let a = crate::ids::tests::reopen(&app);
    for _ in 0..60 { now += 11_000; roomrun::turn(&a, WS, now).await; }
    assert_eq!((state(&a, ROOM).0, going(&a, ROOM).len()), (State::Open, 2));
    core.lost_ws.store(true, SeqCst);
    run(&app, &core, &mut now, 5).await;
    assert_eq!((page(&app, ROOM).await.0, page(&app, ROOM).await.1), ("quiet".to_string(), 0), "the list says that the workspace is gone, and of nobody that he works there");
    core.lost_ws.store(false, SeqCst);
    run(&app, &core, &mut now, 2).await;
    assert_eq!((page(&app, ROOM).await.0, page(&app, ROOM).await.1), ("working".to_string(), 2));
    assert_eq!((state(&app, ROOM).0, at_work(&app, &core, ROOM).len(), told(&app, ROOM).len()), (State::Open, 2, 1));
    core.deaf.store(100, SeqCst);
    roomrun::stop(&app, ROOM, Some(S), now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.lost_ws.store(true, SeqCst);
    run(&app, &core, &mut now, 11).await;
    let mut rx = app.hub.frames();
    run(&app, &core, &mut now, 3).await;
    let left = |sql: &str| app.store.read(|c| Ok(c.query_row(sql, [], |r| r.get::<_, i64>(0))?)).unwrap();
    assert_eq!((state(&app, ROOM), going(&app, ROOM).len(), left("SELECT COUNT(*) FROM room_members WHERE stop_at IS NOT NULL"), left("SELECT COUNT(*) FROM bot_inbox WHERE kind = 'room' AND (state != 'removed' OR why IS NOT 'gone' OR ends = 1)")), ((State::Stopped, "workspace".to_string()), 0, 0, 0));
    assert_eq!(std::iter::from_fn(|| rx.try_recv().ok()).filter(|f| f["kind"] == "bot_room" && f["room"] == ROOM).count(), 1, "once");
    let _ = std::fs::remove_dir_all(dir);
    let (app, core, dir) = rig().await;
    say(&app, ROOM, "r1", "one", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "ok\n@lira: take a look");
    now += 6 * 86_400_000;
    run(&app, &core, &mut now, 2).await;
    assert_eq!(going(&app, ROOM), [(S.to_string(), true, None)]);
    now += 2 * 86_400_000;
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, ROOM).pop().unwrap(), at_work(&app, &core, ROOM).contains(&L.to_string())), ("S[no_answer unknown]".to_string(), true), "{:?}", told(&app, ROOM));
    let _ = std::fs::remove_dir_all(dir);
}

/// Two who hold the round for reasons of their own have a line each, with his own. One of them is deleted while he is waited for: one line says so, nobody waits for him, and nobody can ask him any more. She who comes late has kept
/// what she was told alone: of a message to her and one to everybody she must answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_of_those_who_are_waited_for() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: one\n@lira: two");
    run(&app, &core, &mut now, 2).await;
    core.set(&chat(&app, ROOM, S), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
    core.set(&chat(&app, ROOM, L), |c| { c.status = "idle".into(); c.extra = json!({ "waits_for": "slot" }); });
    run(&app, &core, &mut now, 1).await;
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 2).await;
    let waits: Vec<(String, String)> = feed(&app, ROOM).iter().filter(|l| l.data["code"] == "waits").map(|l| (l.bot.clone(), l.data["for"].as_str().unwrap().to_string())).collect();
    assert_eq!((waits, at_work(&app, &core, ROOM).contains(&P.to_string())), (vec![(S.to_string(), "owner".to_string()), (L.to_string(), "slot".to_string())], true));
    let _ = std::fs::remove_dir_all(dir);
    let (app, core, dir) = rig().await;
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: one\n@lira: two");
    run(&app, &core, &mut now, 2).await;
    let _ = crate::bots::delete(Of(app.clone()), Path(S.to_string())).await.unwrap();
    core.end(&chat(&app, ROOM, L), "answered", "two is ready");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM), given(&app, &core, P)), (["me: one", "P: Calling. →S one →L two", "S[gone]", "L: two is ready"].map(str::to_string).to_vec(),
        format!("{NEWS}  [3] (Sova is no longer in the room)\n  [4] Lira: two is ready\nYou wait for nobody any more: what became of those you asked is above.\n[6]")));
    // … and the limit holds nothing for one who is gone
    put(&app, "UPDATE room_requests SET hands = 8");
    core.end(&chat(&app, ROOM, P), "answered", "More.\n@lira: three");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(state(&app, ROOM), (State::Limit, "asks".to_string()));
    let _ = crate::bots::delete(Of(app.clone()), Path(L.to_string())).await.unwrap();
    run(&app, &core, &mut now, 1).await;
    assert_eq!((state(&app, ROOM), crate::roomapi::cards(&app).len()), ((State::Over, String::new()), 0));
    let _ = std::fs::remove_dir_all(dir);
    let (app, core, dir) = rig().await;
    say(&app, ROOM, "r0", "Lira, hello", &[L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, L), "answered", "hello");
    core.set(&chat(&app, ROOM, L), |c| c.extra = json!({ "limit_until": now + 3 * 3_600_000 }));
    run(&app, &core, &mut now, 2).await;
    say(&app, ROOM, "r1", "Pilot and Lira, one", &[P, L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "ok\n@sova: take a look");
    run(&app, &core, &mut now, 1).await;
    now += roomrun::WAIT_MS;
    run(&app, &core, &mut now, 2).await;
    for (b, t) in [(S, "I took a look"), (P, "The result.")] { core.end(&chat(&app, ROOM, b), "answered", t); run(&app, &core, &mut now, 2).await; }
    assert_eq!((state(&app, ROOM).0, going(&app, ROOM)), (State::Over, vec![(L.to_string(), true, Some("limit".to_string()))]));
    roomrun::say(&app, ROOM, &Message { rid: "r2".into(), text: "All, two".into(), all: true, shown: vec![P.into(), S.into(), L.into()], ..Default::default() }, now).unwrap();
    core.set(&chat(&app, ROOM, L), |c| c.extra = json!({}));
    for b in [P, S] { run(&app, &core, &mut now, 2).await; core.end(&chat(&app, ROOM, b), "answered", "ok"); }
    run(&app, &core, &mut now, 2).await;
    let w = words(&app, &core, ROOM, L);
    assert!(w.ends_with("The owner writes in the room:\nPilot and Lira, one\n\nThen he adds:\nAll, two") && !w.contains("Every bot here") && w.contains("never with NO_REPLY"), "{w}");
    let _ = std::fs::remove_dir_all(dir);
}

/// What an engine says of its fall is told without the body it came in, whole or cut off; anything else as it is.
#[test]
fn an_engines_words_are_told_bare() {
    for (said, told) in [
        (r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"},"request_id":"req_1"}"#, "API Error: 529 Overloaded"), (r#"API Error: 400 {"type":"error","error":{"message" : "a \"b\"","param":"x"#, r#"API Error: 400 a "b""#),
        (r#"{"message":"No sign-in"}"#, "No sign-in"), (r#"exit {"code":1}"#, r#"exit {"code":1}"#), (r#"429 {"message":""}"#, r#"429 {"message":""}"#), (r#"429 {"message":"cut o"#, r#"429 {"message":"cut o"#), (r#"429 {"message":7}"#, r#"429 {"message":7}"#), ("message: {no}", "message: {no}"), ("", ""), ("API Error:\n 503", "API Error: 503"),
    ] { assert_eq!(roomrun::End::none("error", said).words, told); }
}

/// A bot is deleted while his rooms are at rest: the apps that show them hear of it at once, of each room he was in and of no other; one that stands with nobody left has no card any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bot_leaves_a_room_at_rest() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    make(&app, "rm_two", &[P, S]);
    make(&app, "rm_other", &[P, L]);
    say(&app, "rm_two", "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    put(&app, "UPDATE room_requests SET hands = 8");
    core.end(&chat(&app, "rm_two", P), "answered", "ok\n@sova: check");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((state(&app, "rm_two"), crate::roomapi::cards(&app).len()), ((State::Limit, "asks".to_string()), 1));
    let mut rx = app.hub.frames();
    let mut heard = || { let mut l: Vec<String> = std::iter::from_fn(|| rx.try_recv().ok()).filter(|f| f["kind"] == "bot_room").filter_map(|f| f["room"].as_str().map(str::to_string)).collect(); l.sort(); l.dedup(); l };
    let _ = crate::bots::delete(Of(app.clone()), Path(S.to_string())).await.unwrap();
    let mut his = vec![ROOM.to_string(), "rm_two".into()];
    his.sort();
    assert_eq!(heard(), his);
    let _ = crate::bots::delete(Of(app.clone()), Path(P.to_string())).await.unwrap();
    his.push("rm_other".into());
    his.sort();
    assert_eq!((heard(), told(&app, "rm_other"), crate::roomapi::cards(&app).len()), (his, vec!["P[gone]".to_string()], 0));
    let _ = std::fs::remove_dir_all(dir);
}

/// The adapter tells of the end of a turn before the hub has heard of it, and of what it cost: in a room with a limit of the day nobody begins on money that is not counted yet — and nobody waits for that word for long.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_begins_on_money_that_is_not_counted() {
    for comes in [true, false] {
        let (app, core, dir) = rig().await;
        let mut now = chrono::Utc::now().timestamp_millis();
        put(&app, "UPDATE rooms SET day_usd = 0.04");
        say(&app, ROOM, "r1", "one", &[], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        core.end(&chat(&app, ROOM, P), "answered", "ok\n@sova: check");
        now += 11_000;
        crate::botinbox::pass(&app, now).await;
        for _ in 0..60_000 { if crate::botinbox::idle_for_tests(&app) { break } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }
        roomrun::pass(&app, WS, now + 1_000);
        assert_eq!((told(&app, ROOM).len(), state(&app, ROOM).0, going(&app, ROOM), room(&app).day_cost), (2, State::Open, vec![(S.to_string(), false, None)], 0.0), "his answer is there, and the hub knows of nothing");
        if comes { core.show(&app); roomrun::turn(&app, WS, now + 2_000).await; } else { roomrun::pass(&app, WS, now + 6_000); }
        assert_eq!((state(&app, ROOM), going(&app, ROOM)), if comes { ((State::Limit, "day".to_string()), vec![]) } else { ((State::Open, String::new()), vec![(S.to_string(), true, None)]) }, "{comes}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
