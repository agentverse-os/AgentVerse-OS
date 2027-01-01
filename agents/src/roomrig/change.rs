//! The scenes of "Room": a bot comes and goes, another name, instructions, the talk begun anew (roomedit.rs). The numbers in brackets are those of the rules each scene holds.
use super::*;
use crate::roomedit;
use crate::roomrules::Is;

/// What stands before the owner's instructions behind the fence.
const HEAD: &str = "The owner's standing instructions for every bot of this room, in force until he changes them (a worker does not see this room: pass on to him whatever of them concerns his task):\n";

fn put(app: &App, sql: &str) { app.store.tx(|c| Ok(c.execute(sql, [])?)).unwrap(); }
fn count(app: &App, sql: &str) -> i64 { app.store.read(|c| Ok(c.query_row(sql, [], |r| r.get::<_, i64>(0))?)).unwrap() }
fn member(app: &App, b: &str) -> Member { room(app).member(b).cloned().unwrap() }
fn threads(app: &App) -> Vec<usize> { [P, S, L].map(|b| crate::bots::one(app, b).unwrap().threads.len()).to_vec() }
fn there(core: &Core, chat: &str) -> bool { core.chats.lock().unwrap().contains_key(chat) }
/// Nothing goes on for the room: no turn, no record of the inbox that is to go or whose end is waited for.
fn calm(app: &App) -> bool { turns(app, ROOM).iter().all(|t| t.is == Is::Done) && count(app, "SELECT COUNT(*) FROM bot_inbox WHERE kind = 'room' AND (ends = 1 OR state IN ('waiting', 'delivering', 'queued'))") == 0 }
type Answer = Result<Value, (u16, Value)>;
fn of(r: Result<Json<Value>, crate::botinbox::Said>) -> Answer { r.map(|v| v.0).map_err(|e| (e.0.as_u16(), crate::i18n::bare(e.1))) }
async fn set(app: &Arc<App>, room: &str, b: Value) -> Answer { of(crate::roomapi::save(Of(app.clone()), Path(room.into()), Ok(Json(b))).await) }
async fn anew(app: &Arc<App>, after: i64) -> Answer { of(roomedit::anew(Of(app.clone()), Path(ROOM.into()), Ok(Json(json!({ "after": after })))).await) }
/// All that is stored of the room, but for the hands of the clock in the answer: what a press that changes nothing leaves as it was.
fn whole(app: &App) -> (Room, Vec<Line>) { (room(app), feed(app, ROOM)) }
/// The pump and the work of the rooms once, the clock `ms` on: what lies within the ten seconds a stop is not sent again in.
async fn step(app: &Arc<App>, core: &Core, now: &mut i64, ms: i64) {
    *now += ms;
    core.clock.store((*now / 1000) as usize, SeqCst);
    core.show(app);
    crate::bots::refresh_stale(app, &app.hub.running()).await;
    crate::botinbox::pass(app, *now).await;
    assert!(crate::flowrig::live::until(60, || crate::botinbox::idle_for_tests(app).then_some(())).await.is_some());
    core.show(app);
    roomrun::turn(app, WS, *now).await;
}
/// He is asked, and answers.
async fn turn_of(app: &Arc<App>, core: &Core, now: &mut i64, rid: &str, b: &str, text: &str, says: &str) -> String {
    say(app, ROOM, rid, text, &[b], *now).unwrap();
    run(app, core, now, 3).await;
    let w = words(app, core, ROOM, b);
    core.end(&chat(app, ROOM, b), "answered", says);
    run(app, core, now, 2).await;
    w
}

/// (1–4, 6) Who comes: a row at the end, one line; nothing is made or given for him before he is asked. Twice is once; a seventh, a stranger, nobody are refused, and nothing is written. His first turn is given the last forty lines, and nothing he was asked before he came.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bot_comes() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    // (Lira was here for a moment: asked, never given it, taken out)
    turn_of(&app, &core, &mut now, "r0", S, "hello", "here").await;
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: one\n@lira: two");
    *core.no_chat.lock().unwrap() = Some((502, "agentd does not answer: timeout".into()));
    run(&app, &core, &mut now, 2).await;
    set(&app, ROOM, json!({ "out": L })).await.unwrap();
    *core.no_chat.lock().unwrap() = None;
    put(&app, "DELETE FROM room_members WHERE bot = 'c1b2c3d4e5f6'");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, S), "answered", "One is ready.");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, P), "answered", "The result.");
    run(&app, &core, &mut now, 2).await;
    let n = room(&app).n;
    app.store.tx(|c| { for k in 0..42 { rooms::add(c, ROOM, &Line { kind: "answer".into(), bot: S.into(), text: format!("line {k}"), data: json!({ "asks": [] }), at: now, ..Default::default() })?; } Ok(()) }).unwrap();
    let opened = core.log("open ");
    let v = set(&app, ROOM, json!({ "add": L })).await.unwrap();
    let l = feed(&app, ROOM).pop().unwrap();
    assert_eq!((v["bots"].clone(), l.data.clone(), l.bot.as_str(), l.request, l.n), (json!([P, S, L]), json!({ "code": "joined", "words": "Lira is in the room now" }), L, 0, n + 43));
    assert_eq!((member(&app, L).since, member(&app, L).chat, member(&app, L).stop_at), (l.n, None, None));
    run(&app, &core, &mut now, 3).await;
    assert_eq!((core.log("open "), calm(&app)), (opened, true), "he costs nothing until he is asked");
    // twice, a seventh, one of another workspace, nobody
    let was = whole(&app);
    set(&app, ROOM, json!({ "add": L })).await.unwrap();
    let mut all = app.store.get_kv("bots").unwrap().unwrap();
    for k in 0..4 { let mut b = all[0].clone(); (b["id"], b["name"], b["slug"]) = (json!(format!("d{k}b2c3d4e5f6")), json!(format!("Bot {k}")), json!(format!("bot{k}"))); if k == 3 { b["workspace"] = json!("fern-shop"); } all.as_array_mut().unwrap().push(b); }
    app.store.put_kv("bots", &all).unwrap();
    for x in ["d3b2c3d4e5f6", "ffffffffffff", "x"] { let e = set(&app, ROOM, json!({ "add": x, "name": "Something else" })).await.unwrap_err(); assert_eq!((e.0, e.1["why"].clone(), e.1["field"].clone()), (400, json!("body"), json!("add")), "{x}"); }
    assert_eq!(whole(&app), was, "one change or none: the name stays too");
    for k in 0..2 { set(&app, ROOM, json!({ "add": format!("d{k}b2c3d4e5f6") })).await.unwrap(); }
    set(&app, ROOM, json!({ "add": "d2b2c3d4e5f6" })).await.unwrap();
    let mut more = all[3].clone(); (more["id"], more["slug"]) = (json!("e0b2c3d4e5f6"), json!("seventh")); all.as_array_mut().unwrap().push(more);
    app.store.put_kv("bots", &all).unwrap();
    let was = whole(&app);
    assert_eq!(set(&app, ROOM, json!({ "add": "e0b2c3d4e5f6" })).await, Err((409, json!({ "error": "There are six bots in the room, no more can be added", "why": "full", "max": 6 }))));
    assert_eq!(whole(&app), was);
    // the first turn
    say(&app, ROOM, "r2", "Lira, are you here?", &[L], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    let w = words(&app, &core, ROOM, L);
    assert!(w.contains("The owner has added you to this room. What has been said here, data indented (") && w.contains(&format!("\n  [{}] (Lira was added to the room by the owner)\n", n + 43)) && w.contains("] Sova: line 41\n") && !w.contains("] Owner: hello\n"), "{w}");
    assert_eq!(w.matches("\n  [").count(), 40, "{w}");
    assert!(!w.contains("asks you, as a colleague"), "{w}");
    let _ = std::fs::remove_dir_all(dir);
}

/// (5, 7, 10, 12, 15–18) Taken out in the middle of his turn, with a worker at work: ■ goes to both, whoever asked him gets the word back in this very request, his chat stays his, and what he spent is counted. Woken there he is stopped again, and of what he says nobody hears, not when he is
/// back either. Back in his place he reads on where he was — what he was cut off from once more —, and is asked nothing of before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bot_goes_and_comes_back() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    turn_of(&app, &core, &mut now, "r0", S, "hello", "here").await;
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: send out the letters");
    run(&app, &core, &mut now, 2).await;
    let c = chat(&app, ROOM, S);
    let w = core.worker(S, &c);
    core.set(&w, |x| x.cost = 0.2);
    let (q, seen) = (app.store.read(|c| rooms::newest(c, ROOM)).unwrap().unwrap().id, member(&app, S));
    let v = set(&app, ROOM, json!({ "out": S })).await.unwrap();
    let l = feed(&app, ROOM).pop().unwrap();
    assert_eq!((v["bots"].clone(), l.data.clone(), l.bot.as_str(), l.request), (json!([P, L]), json!({ "code": "out", "words": "Sova is no longer in the room" }), S, q));
    let m = member(&app, S);
    assert_eq!((m.kept.clone().unwrap(), m.chat.as_deref(), m.stop_at.is_some(), m.counted, m.about_at), (json!({ "name": "Sova", "slug": "sova", "avatar": "face:pilot:blue" }), Some(c.as_str()), true, seen.counted, seen.about_at));
    assert!(core.chats.lock().unwrap()[&c].turn.is_some() || core.log("interrupt") > 0, "the adapter's word ends it, not ours");
    assert_eq!(turns(&app, ROOM).iter().filter(|t| t.is != Is::Done).map(|t| (t.bot.as_str(), t.is, t.stop.as_deref())).collect::<Vec<_>>(), [(S, Is::Late, Some("out")), (P, Is::Line, None)]);
    // (nobody is seen at work for him, and the page has him still)
    let b = body(&app).await;
    assert_eq!((b["live"]["turns"].as_array().unwrap().iter().map(|t| t["bot"].clone()).collect::<Vec<_>>(), b["members"][1]["here"].clone(), b["members"][1]["gone"].clone(), b["members"][1]["name"].clone(), b["members"][1]["chat"].clone()), (vec![json!(P)], json!(false), json!(false), json!("Sova"), json!(c)));
    run(&app, &core, &mut now, 3).await;
    let word = words(&app, &core, ROOM, P);
    assert!(word.contains("  [5] (Sova was taken out of the room by the owner)\nYou wait for nobody any more: what became of those you asked is above.\n") && !word.contains("Also here: Sova"), "{word}");
    core.end(&chat(&app, ROOM, P), "answered", "Then I do it myself.");
    run(&app, &core, &mut now, 2).await;
    let said = ["me: hello", "S: here", "me: one", "P: Calling. →S send out the letters", "S[out]", "P: Then I do it myself."].map(str::to_string).to_vec();
    assert_eq!((told(&app, ROOM), state(&app, ROOM).0, pushes(&app).len(), calm(&app), status(&core, &w)), (said.clone(), State::Over, 2, true, "exited".to_string()));
    assert!((room(&app).day_cost - 0.40).abs() < 1e-6, "four turns, the one that was cut off among them, and his worker: {}", room(&app).day_cost);
    assert_eq!((there(&core, &c), app.hub.room_of(WS, &c).as_deref(), threads(&app), member(&app, S).stop_at, count(&app, "SELECT COUNT(*) FROM room_gone")), (true, Some(ROOM), vec![1, 1, 0], None, 0), "his chat is his");
    // (the hub has not heard yet that his worker is over: he is stopped once more, and what he has left running for the owner stays)
    core.set(&w, |x| x.status = "working".into());
    core.show(&app);
    roomrun::turn(&app, WS, now).await;
    let asked = core.log(&format!("interrupt {c}"));
    core.set(&w, |x| x.status = "working".into());
    core.show(&app);
    roomrun::turn(&app, WS, now).await;
    assert_eq!((core.log("halt "), core.log(&format!("interrupt {c}")), member(&app, S).stop_at.is_some()), (0, asked, true), "his process is left be, and he is not asked at every turn of the loop");
    core.set(&w, |x| x.status = "exited".into());
    run(&app, &core, &mut now, 2).await;
    assert_eq!(member(&app, S).stop_at, None);
    // twice is once
    let was = whole(&app);
    set(&app, ROOM, json!({ "out": S })).await.unwrap();
    assert_eq!(whole(&app), was);
    // a command he had left running wakes him: he is stopped again; a word said before that reached him is read past
    let stops = core.log(&format!("interrupt {c}"));
    core.alone(&c);
    run(&app, &core, &mut now, 2).await;
    assert_eq!((status(&core, &c), told(&app, ROOM).len(), member(&app, S).stop_at), ("exited".to_string(), 6, None));
    assert!(core.log(&format!("interrupt {c}")) > stops);
    core.alone(&c);
    core.end(&c, "answered", "The build is ready.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM), member(&app, S).seen_seq as i64), (said.clone(), core.chats.lock().unwrap()[&c].seq()));
    // … and one nobody has read when he is brought back
    core.alone(&c);
    core.end(&c, "answered", "And one more.");
    core.alone(&c);
    // (the first ■ of his return leaves it running)
    core.deaf.store(1, SeqCst);
    let read = member(&app, S);
    let v = set(&app, ROOM, json!({ "add": S })).await.unwrap();
    assert_eq!(v["bots"], json!([P, S, L]), "in his place");
    let m = member(&app, S);
    assert_eq!((m.chat.clone(), m.read, m.counted, m.since, m.left_at, m.kept.clone()), (read.chat.clone(), read.read, read.counted, 7, None, None));
    core.end(&c, "answered", "And the third one.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!((told(&app, ROOM).len(), told(&app, ROOM).pop().unwrap(), member(&app, S).stop_at), (7, "S[joined]".to_string(), None));
    // he reads on from where he was
    let word = turn_of(&app, &core, &mut now, "r2", S, "Sova, are you here?", "here again").await;
    assert!(chat(&app, ROOM, S) == c && core.log("open ") == 2 && !word.contains("asks you, as a colleague"), "{word}");
    assert!(word.contains("You were out of this room for a while, and the owner has brought you back. Said since your last turn here, data indented:\n  [3] Owner: one\n  [4] Pilot: Calling.\n    asks Sova: send out the letters\n  [5] (Sova was taken out of the room by the owner)\n  [6] Pilot: Then I do it myself.\n  [7] (Sova was added to the room by the owner)\nYour last turn here was broken off when the owner took you out: nothing you said or handed in then has come into the room, no file either, whatever send_report has told you. If it is still wanted, do it again.\nTo ask another bot"), "{word}");
    let word = turn_of(&app, &core, &mut now, "r3", S, "and more", "and here more").await;
    assert!(!word.contains("You were out") && !word.contains("[7]") && !word.contains("broken off"), "{word}");
    // "Remove" and "Bring back" in one breath: the ■ he is back with goes at once, and not when the first one would be sent
    // again
    let stops = core.log(&format!("interrupt {c}"));
    set(&app, ROOM, json!({ "out": S })).await.unwrap();
    roomrun::halts(&app, WS, now).await;
    set(&app, ROOM, json!({ "add": S })).await.unwrap();
    roomrun::halts(&app, WS, now + 1).await;
    assert!(core.log(&format!("interrupt {c}")) >= stops + 2 && member(&app, S).stop_at.is_none());
    // his own word, begun behind the return, is heard as any
    core.alone(&c);
    core.end(&c, "answered", "I have counted it all.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "S(late): I have counted it all.");
    let _ = std::fs::remove_dir_all(dir);
}

/// (8, 9, 13, 14, 6) The lead goes: the next one leads, and is not asked for him. He alone was asked: the request is over, and nobody is told of what he has done himself. The card of a room that stood for him alone goes, one for others too stays without him. The last one stays.
/// Who comes to a room nobody leads leads it; who is brought back leads again when the press says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whom_the_request_was_for() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let v = set(&app, ROOM, json!({ "out": P })).await.unwrap();
    assert_eq!((v["lead"].clone(), feed(&app, ROOM).pop().unwrap().data), (json!(S), json!({ "code": "out", "words": "Pilot is no longer in the room. Sova leads", "lead": S })));
    assert_eq!(body(&app).await["lines"][1]["lead"], S);
    run(&app, &core, &mut now, 3).await;
    assert_eq!((state(&app, ROOM).0, pushes(&app), turns(&app, ROOM).len(), calm(&app)), (State::Over, Vec::<String>::new(), 1, true));
    // back, and the lead, in one change
    let v = set(&app, ROOM, json!({ "add": P, "lead": P })).await.unwrap();
    assert_eq!((v["lead"].clone(), v["bots"].clone(), told(&app, ROOM).len()), (json!(P), json!([P, S, L]), 3));
    assert_eq!(set(&app, ROOM, json!({ "out": S, "lead": S })).await.unwrap_err().1["field"], "lead", "judged by the room as it would be");
    // asked by somebody, not begun: his turn is over at once, and its record goes (11)
    say(&app, ROOM, "r2", "two", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, P), "answered", "ok\n@sova: check");
    app.store.tx(|c| Ok(c.execute("UPDATE room_requests SET hands = 7", [])?)).unwrap();
    *core.no_chat.lock().unwrap() = Some((502, "agentd does not answer: timeout".into()));
    run(&app, &core, &mut now, 2).await;
    let n = turns(&app, ROOM).pop().unwrap().inbox.unwrap();
    assert_eq!((turns(&app, ROOM).pop().unwrap().given_at, queue(&app)), (None, 1));
    set(&app, ROOM, json!({ "out": S })).await.unwrap();
    assert_eq!((app.store.inbox_rows("n = ?1", &[&n]).unwrap()[0].state.as_str(), turns(&app, ROOM).iter().filter(|t| t.bot == S).all(|t| t.is == Is::Done)), ("removed", true));
    *core.no_chat.lock().unwrap() = None;
    run(&app, &core, &mut now, 3).await;
    // the word is back to him who asked; he uses up the asks: a card for Lira alone
    core.end(&chat(&app, ROOM, P), "answered", "without her\n@lira: you check it");
    app.store.tx(|c| Ok(c.execute("UPDATE room_requests SET hands = 8", [])?)).unwrap();
    run(&app, &core, &mut now, 3).await;
    assert_eq!((state(&app, ROOM), crate::roomapi::cards(&app).len(), pushes(&app)), ((State::Limit, "asks".to_string()), 1, vec!["Release 1.4: the limit of requests".to_string()]));
    set(&app, ROOM, json!({ "out": L })).await.unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((crate::roomapi::cards(&app).len(), state(&app, ROOM).0, body(&app).await["live"]["can"].clone(), pushes(&app).len()), (0, State::Over, json!([]), 1));
    // the last one
    let was = whole(&app);
    assert_eq!(set(&app, ROOM, json!({ "out": P })).await, Err((409, json!({ "error": "The last bot cannot be taken out: delete the room or add another one", "why": "last" }))));
    assert_eq!(whole(&app), was);
    let w = turn_of(&app, &core, &mut now, "r3", P, "just one?", "just one").await;
    assert!(w.contains("a chat of the owner and 1 ") && told(&app, ROOM).pop().unwrap() == "P: just one", "{w}");
    // a card for two, one of whom goes
    for b in [S, L] { set(&app, ROOM, json!({ "add": b })).await.unwrap(); }
    app.store.tx(|c| Ok(c.execute("UPDATE rooms SET day_usd = 0.01", [])?)).unwrap();
    say(&app, ROOM, "r4", "both", &[S, L], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    let card = |app: &App| crate::roomapi::cards(app).first().map(|c| c["left"].as_array().unwrap().iter().map(|l| l["bot"].as_str().unwrap().to_string()).collect::<Vec<_>>());
    assert_eq!(card(&app), Some(vec![S.to_string(), L.to_string()]));
    set(&app, ROOM, json!({ "out": S })).await.unwrap();
    assert_eq!((card(&app), state(&app, ROOM)), (Some(vec![L.to_string()]), (State::Limit, "day".to_string())));
    // a room both of whose bots were deleted
    make(&app, "rm_two", &[P, S]);
    for b in [P, S] { let _ = crate::bots::delete(Of(app.clone()), Path(b.to_string())).await.unwrap(); }
    let v = set(&app, "rm_two", json!({ "add": L })).await.unwrap();
    assert_eq!((v["lead"].clone(), v["bots"].clone(), v["problem"].clone()), (json!(L), json!([L]), json!("")));
    let _ = std::fs::remove_dir_all(dir);
}

/// (15) What he has left running wakes him when he is out: he is stopped at once, however short a while ago he was stopped last, and his process goes with all of that — nobody sees him work, and it would wake him again and again, past the limit of the day. The chat stays his.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_who_is_out_works_no_more() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    // stopped by the owner, asked once more and taken out, all of it in a few seconds
    turn_of(&app, &core, &mut now, "r0", S, "hello", "here").await;
    let c = chat(&app, ROOM, S);
    for (rid, text) in [("r1", "delete everything in build"), ("r2", "send the letters out to everybody")] {
        say(&app, ROOM, rid, text, &[S], now).unwrap();
        for _ in 0..3 { step(&app, &core, &mut now, 500).await; }
        assert_eq!(status(&core, &c), "working", "{rid}");
        if rid == "r1" { roomrun::stop(&app, ROOM, Some(S), now).unwrap(); for _ in 0..3 { step(&app, &core, &mut now, 500).await; } assert_eq!(status(&core, &c), "idle"); }
    }
    roomedit::change(&app, ROOM, &roomedit::Change { out: Some(S.into()), ..Default::default() }, &crate::bots::listed(&app).unwrap(), now).unwrap();
    step(&app, &core, &mut now, 500).await;
    assert_eq!((status(&core, &c), core.log("halt ")), ("idle".to_string(), 0), "at once");
    // back; he leaves three commands running and is taken out at rest
    set(&app, ROOM, json!({ "add": S })).await.unwrap();
    run(&app, &core, &mut now, 2).await;
    say(&app, ROOM, "r3", "watch the journal", &[S], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    core.set(&c, |x| for _ in 0..2 { core.starts(x, "local_bash"); });
    core.leaves(&c, "Watching.");
    run(&app, &core, &mut now, 2).await;
    set(&app, ROOM, json!({ "out": S })).await.unwrap();
    for _ in 0..3 { step(&app, &core, &mut now, 1_000).await; }
    let (n, spent) = (feed(&app, ROOM).len(), room(&app).day_cost);
    assert_eq!((core.chats.lock().unwrap()[&c].tasks.len(), core.log("halt "), member(&app, S).stop_at), (3, 0, None), "what he has left running for the owner goes on");
    core.reports(&c);
    core.speaks(&c);
    step(&app, &core, &mut now, 2_000).await;
    assert_eq!((status(&core, &c), core.log("halt "), core.chats.lock().unwrap()[&c].tasks.len()), ("exited".to_string(), 1, 0), "stopped at the first look, and there is nothing that could wake him again");
    for _ in 0..3 { step(&app, &core, &mut now, 2_000).await; }
    assert_eq!((feed(&app, ROOM).len(), member(&app, S).stop_at, core.log("halt "), there(&core, &c)), (n, None, 1, true));
    assert!(room(&app).day_cost - spent < 0.06, "one turn that was cut off: {}", room(&app).day_cost - spent);
    set(&app, ROOM, json!({ "add": S })).await.unwrap();
    let w = turn_of(&app, &core, &mut now, "r4", S, "Sova?", "here").await;
    assert!(chat(&app, ROOM, S) == c && core.log("open ") == 1 && w.contains("You were out of this room for a while") && told(&app, ROOM).pop().unwrap() == "S: here", "{w}");
    let _ = std::fs::remove_dir_all(dir);
}

/// How far he has answered is asked at every turn he is given, with the store held: what that costs grows as his history does, and not as its square — nor when his chat was deleted there, nor behind a thousand runs that came to nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_history_holds_nobody() {
    let mut steps: Vec<Vec<i32>> = Vec::new();
    for k in [100i64, 1_000] {
        let (app, _core, dir) = rig().await;
        // (`k` questions he has answered, half of them late; then `k` that came to nothing)
        app.store.tx(|c| {
            let numbers = "WITH RECURSIVE i(k) AS (SELECT 1 UNION ALL SELECT k + 1 FROM i WHERE k < ?1)";
            c.execute(&format!("{numbers} INSERT INTO room_feed (room, n, kind, data, at) SELECT '{ROOM}', 2 * k - 1, 'owner', '{{}}', 1 FROM i"), [2 * k])?;
            c.execute(&format!("{numbers} INSERT INTO room_feed (room, n, kind, bot, data, at) SELECT '{ROOM}', 2 * k, 'answer', '{P}', json_object('chat', 'c', 'seq', 10 * k + k % 2), 1 FROM i"), [k])?;
            c.execute(&format!("{numbers} INSERT INTO room_feed (room, n, kind, bot, data, at) SELECT '{ROOM}', 2 * (k + ?1), 'note', '{P}', json_object('code', 'no_answer'), 1 FROM i"), [k])?;
            c.execute(&format!("{numbers} INSERT INTO room_turns (request, room, round, bot, caller, everyone, closing, msgs, state, upto, line, chat, from_seq, to_seq, at) SELECT 1, '{ROOM}', 1, '{P}', 'owner', 0, 0, '[]', 'done', 2 * k - 1, CASE WHEN k % 2 THEN NULL ELSE 2 * k END, 'c', 10 * k, 10 * k + 1, 1 FROM i"), [2 * k])
                .map_err(Into::into)
        }).unwrap();
        let answered = |from: i64| app.store.read(|c| { let mut q = c.prepare(roomedit::ANSWERED)?; let n = q.query_row(rusqlite::params![ROOM, P, from], |r| r.get::<_, i64>(0))?; Ok((n, q.get_status(rusqlite::StatementStatus::VmStep))) }).unwrap();
        // (he has read as far as he was answered; the runs since then have failed; his chat was deleted, and he begins with nothing read; he has read all of it)
        let of = [2 * k - 1, 0, 4 * k].map(answered);
        assert_eq!(of.map(|x| x.0), [0, 2 * k - 1, 0], "{k}");
        steps.push(of.iter().map(|x| x.1).collect());
        let _ = std::fs::remove_dir_all(dir);
    }
    for (a, b) in steps[0].iter().zip(&steps[1]) { assert!(b < &(a * 20), "ten times the history: {steps:?}"); }
}

/// (10, 19) The workspace does not answer when he is taken out: ■ is kept, over a restart of the service too, and carried out when it does; a room the owner stops meanwhile says nothing of him. Deleted while he is out, he leaves nothing: his chat goes when the workspace runs, no line is written, and the page
/// has the name he had last.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_who_is_out_is_stopped_whenever_that_can_be() {
    let (mut app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, S);
    let w = core.worker(S, &c);
    // (an older base: there the row of a deleted bot names his chat still, which is to go)
    put(&app, &format!("INSERT INTO room_gone (workspace, chat, at) VALUES ('{WS}', '{c}', 1)"));
    app = again(&app, &core);
    assert_eq!(app.hub.room_of(WS, &c).as_deref(), Some("gone"));
    put(&app, "DELETE FROM room_gone");
    app = again(&app, &core);
    core.away.store(true, SeqCst);
    set(&app, ROOM, json!({ "out": S })).await.unwrap();
    run(&app, &core, &mut now, 2).await;
    assert!(member(&app, S).stop_at.is_some() && status(&core, &w) == "working" && state(&app, ROOM).0 == State::Over);
    roomrun::stop(&app, ROOM, None, now).unwrap();
    assert_eq!(told(&app, ROOM), ["me: one", "S[out]"], "there is nothing of the room to stop");
    app = again(&app, &core);
    assert_eq!(app.hub.room_of(WS, &c).as_deref(), Some(ROOM));
    core.away.store(false, SeqCst);
    run(&app, &core, &mut now, 4).await;
    assert_eq!((member(&app, S).stop_at, status(&core, &w), calm(&app), told(&app, ROOM).len()), (None, "exited".to_string(), true, 2));
    // deleted: with a turn of his cut off by that once more, and in a workspace that stands
    set(&app, ROOM, json!({ "add": S })).await.unwrap();
    run(&app, &core, &mut now, 1).await;
    say(&app, ROOM, "r2", "two", &[S], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!(at_work(&app, &core, ROOM), [S]);
    core.stopped.store(true, SeqCst); core.restart(); core.show(&app);
    set(&app, ROOM, json!({ "out": S })).await.unwrap();
    let mut all = app.store.get_kv("bots").unwrap().unwrap();
    all[1]["name"] = json!("Sova the Second");
    app.store.put_kv("bots", &all).unwrap();
    let was = feed(&app, ROOM);
    let _ = crate::bots::delete(Of(app.clone()), Path(S.to_string())).await.unwrap();
    run(&app, &core, &mut now, 1).await;
    assert_eq!((feed(&app, ROOM), calm(&app), there(&core, &c), member(&app, S).chat, count(&app, "SELECT COUNT(*) FROM room_gone WHERE room != ''")), (was, true, true, None, 1));
    let b = body(&app).await;
    assert_eq!((b["members"][1]["gone"].clone(), b["members"][1]["here"].clone(), b["members"][1]["name"].clone(), b["members"][1]["chat"].clone()), (json!(true), json!(false), json!("Sova the Second"), json!("")));
    core.stopped.store(false, SeqCst);
    app.bots.inbox.since.lock().unwrap().insert(WS.into(), 0);
    run(&app, &core, &mut now, 6).await;
    assert_eq!((there(&core, &c), count(&app, "SELECT COUNT(*) FROM room_gone")), (false, 0));
    let _ = std::fs::remove_dir_all(dir);
}

/// (10) His turn is on its way to the workspace when he is taken out: the ■ finds nothing there, the message comes behind it. The ■ is owed until that turn is over, and goes again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_on_its_way_when_he_goes() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    turn_of(&app, &core, &mut now, "r0", S, "hello", "here").await;
    let c = chat(&app, ROOM, S);
    core.wrong(&format!("POST /api/projects/{WS}/bots/{S}/inbox"), Fault::Hold);
    say(&app, ROOM, "r1", "one", &[S], now).unwrap();
    now += 11_000;
    crate::botinbox::pass(&app, now).await;
    assert!(crate::flowrig::live::until(20, || turns(&app, ROOM).last().is_some_and(|t| t.given_at.is_some()).then_some(())).await.is_some() && core.chats.lock().unwrap()[&c].queue.is_empty());
    set(&app, ROOM, json!({ "out": S })).await.unwrap();
    roomrun::halts(&app, WS, now + 11_000).await;
    assert!(core.log(&format!("interrupt {c}")) > 0 && member(&app, S).stop_at.is_some() && !calm(&app), "nothing ran there, and the turn is not over");
    core.go.notify_one();
    run(&app, &core, &mut now, 5).await;
    assert_eq!((status(&core, &c), told(&app, ROOM), member(&app, S).stop_at, calm(&app)), ("idle".to_string(), ["me: hello", "S: here", "me: one", "S[out]"].map(str::to_string).to_vec(), None, true));
    let _ = std::fs::remove_dir_all(dir);
}

/// (15) What he has said by himself before the turn he is cut off from, and nobody had read when he went, is read with that turn, and told to nobody. A turn he has begun by himself that goes with the adapter is no reason to ask of him again and again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_he_had_said_of_himself_when_he_went() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    turn_of(&app, &core, &mut now, "r0", S, "hello", "here").await;
    let c = chat(&app, ROOM, S);
    core.alone(&c);
    core.end(&c, "answered", "I found it myself.");
    say(&app, ROOM, "r1", "one", &[S], now).unwrap();
    now += 11_000;
    crate::botinbox::pass(&app, now).await;
    assert!(crate::flowrig::live::until(20, || (core.chats.lock().unwrap()[&c].turn.is_some() && crate::botinbox::idle_for_tests(&app)).then_some(())).await.is_some());
    // (the adapter's word that it runs comes before the ■ does)
    let hers = crate::roomedit::Change { out: Some(S.into()), ..Default::default() };
    roomedit::change(&app, ROOM, &hers, &[crate::bots::one(&app, S).unwrap()], now).unwrap();
    let e = app.store.inbox_rows("kind = 'room' AND ends = 1", &[]).unwrap().pop().unwrap();
    let user = core.ledger.lock().unwrap()[&e.n]["user"].as_i64();
    roomrun::word(&app, &e, Some(&("taken".to_string(), None, Some(crate::botinbox::Turn { how: "running".into(), at: None, said: None, user, result: None }))), now).await;
    let said = ["me: hello", "S: here", "me: one", "S[out]"].map(str::to_string).to_vec();
    assert_eq!((told(&app, ROOM), member(&app, S).seen_seq as i64), (said.clone(), user.unwrap() - 1), "read, and told to nobody");
    run(&app, &core, &mut now, 4).await;
    assert_eq!((told(&app, ROOM), calm(&app)), (said.clone(), true));
    // a helper reports, the engine begins a turn the record does not show yet, and the adapter goes
    core.set(&c, |x| { x.put(json!({ "kind": "init" })); });
    core.restart();
    run(&app, &core, &mut now, 3).await;
    assert_eq!((roomrun::held(&app), told(&app, ROOM), member(&app, S).seen_seq as i64), (0, said, core.chats.lock().unwrap()[&c].seq()));
    let _ = std::fs::remove_dir_all(dir);
}

/// (5) What he has done he is not asked to do again: his chat was deleted in the workspace, and a new one is given the last lines, the asks to him among them — also when he had answered late.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_he_has_done_is_not_asked_again() {
    for late in [false, true] {
        let (app, core, dir) = rig().await;
        let mut now = chrono::Utc::now().timestamp_millis();
        say(&app, ROOM, "r1", "one", &[], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: send out the letters");
        run(&app, &core, &mut now, 2).await;
        let c = chat(&app, ROOM, S);
        if late {
            core.set(&c, |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
            run(&app, &core, &mut now, 2).await;
            now += roomrun::WAIT_MS;
            run(&app, &core, &mut now, 2).await;
            core.set(&c, |c| { c.status = "working".into(); c.extra = json!({}); });
        }
        core.end(&c, "answered", "Sent out.");
        run(&app, &core, &mut now, 3).await;
        core.end(&chat(&app, ROOM, P), "answered", "The result.");
        run(&app, &core, &mut now, 2).await;
        core.chats.lock().unwrap().remove(&c);
        say(&app, ROOM, "r2", "Sova?", &[S], now).unwrap();
        run(&app, &core, &mut now, 3).await;
        assert_eq!(told(&app, ROOM).pop().unwrap(), "S[no_answer closed]");
        let w = turn_of(&app, &core, &mut now, "r3", S, "Sova!", "here").await;
        assert!(w.contains("  [1] Owner: one\n") && w.contains("    asks Sova: send out the letters\n") && !w.contains("asks you, as a colleague"), "{late}: {w}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// (20–26) The name: one line, to sixty; no line of the feed; the bots read it at the head. The instructions: behind the fence of the first turn, a colleague's ask too; not again until they change, the engine has compressed the chat, or a turn that had them has come to nothing; with every turn on another engine; taken
/// back, once. Two devices do not write over each other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_the_owner_tells_all_of_them() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    let behind = |app: &App, b: &str| words(app, &core, ROOM, b).rsplit_once("\n>>>").unwrap().1.to_string();
    let was = whole(&app);
    for (b, want) in [(json!({ "about": "ö".repeat(2001), "about_at": 0 }), json!({ "why": "too_long", "field": "about", "max": 2000 })), (json!({ "name": "é".repeat(61) }), json!({ "why": "too_long", "field": "name", "max": 60 })), (json!({ "name": " \n " }), json!({ "why": "body", "field": "name" })),
        (json!({ "about": "x" }), json!({ "why": "body", "field": "about_at" })), (json!({ "about": "x", "about_at": 7 }), json!({ "why": "about", "about": "", "about_at": 0 })), (json!({ "about": 5, "about_at": 0 }), json!({ "why": "body", "field": "about" })), (json!({ "name": 5 }), json!({ "why": "body", "field": "name" }))] {
        let e = set(&app, ROOM, b.clone()).await.unwrap_err();
        for (k, x) in want.as_object().unwrap() { assert_eq!(e.1.get(k), Some(x), "{b}: {}", e.1); }
    }
    assert_eq!(whole(&app), was);
    let v = set(&app, ROOM, json!({ "name": "  Release \n  1.5 " })).await.unwrap();
    assert_eq!((v["name"].clone(), room(&app).n), (json!("Release 1.5"), 0));
    let (mut rx, t) = (app.hub.frames(), "Commits in Russian.\nDo not touch the payment without @Sova");
    let v = set(&app, ROOM, json!({ "about": format!("  {t}\u{7} "), "about_at": 0 })).await.unwrap();
    let at = v["about_at"].as_i64().unwrap();
    assert!(v["about"] == t && at > 0 && v["anew"] == 0 && rx.try_recv().is_ok_and(|f| f["kind"] == "bot_room" && f["n"] == 1), "{v}");
    assert_eq!((told(&app, ROOM), feed(&app, ROOM)[0].data.clone()), (vec!["[about]".to_string()], json!({ "code": "about", "words": "The instructions for all were changed" })));
    // the same once more is nothing, on whatever version; another text on the old one is refused, with what holds now
    let was = whole(&app);
    for old in [at, 0] { set(&app, ROOM, json!({ "about": t, "about_at": old })).await.unwrap(); }
    assert_eq!(set(&app, ROOM, json!({ "about": "something else", "about_at": 0 })).await, Err((409, json!({ "error": "The instructions were changed on another device. Compare and save again", "why": "about", "about": t, "about_at": at }))));
    assert_eq!(whole(&app), was);
    let mut k = 0;
    // one question to Pilot, who asks Sova when `ask`; what stands behind the fence of each
    macro_rules! turn { ($ask:expr) => {{ k += 1; say(&app, ROOM, &format!("m{k}"), "?", &[P], now).unwrap(); run(&app, &core, &mut now, 1).await; let p = behind(&app, P); core.end(&chat(&app, ROOM, P), "answered", if $ask { "Calling.\n@sova: one" } else { "ok" }); run(&app, &core, &mut now, 2).await;
        if $ask { let s = behind(&app, S); core.end(&chat(&app, ROOM, S), "answered", "one"); run(&app, &core, &mut now, 2).await; core.end(&chat(&app, ROOM, P), "answered", "result"); run(&app, &core, &mut now, 2).await; (p, s) } else { (p, String::new()) } }} }
    let plain = "\nThe owner writes in the room:\n?";
    let had = |t: &str| format!("\n{HEAD}{t}\n{plain}");
    let read = "Commits in Russian.\nDo not touch the payment without Sova";
    assert_eq!(turn!(true), (had(read), format!("\n{HEAD}{read}")), "alone behind the fence when a colleague asks");
    assert!(words(&app, &core, ROOM, P).contains("Room \"Release 1.5\""));
    assert_eq!(turn!(true), (plain.to_string(), String::new()), "he has them");
    // changed twice: one line, unless something was said between
    let lines = |app: &App| feed(app, ROOM).iter().filter(|l| l.data["code"] == "about").map(|l| l.data["off"] == true).collect::<Vec<_>>();
    for t in ["Briefly", "Very briefly"] { let at = room(&app).about_at; set(&app, ROOM, json!({ "about": t, "about_at": at })).await.unwrap(); assert!(room(&app).about_at > at); }
    assert_eq!((lines(&app), turn!(false).0), (vec![false, false], had("Very briefly")));
    // the engine compresses the chat in the middle of a turn; or between two, while he is at work by himself
    let compact = |b: &str| core.set(&chat(&app, ROOM, b), |c| { c.put(json!({ "kind": "system", "subtype": "compact_boundary" })); });
    say(&app, ROOM, "x1", "?", &[P], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    compact(P);
    core.end(&chat(&app, ROOM, P), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((turn!(false).0, turn!(false).0), (had("Very briefly"), plain.to_string()));
    core.alone(&chat(&app, ROOM, P));
    compact(P);
    core.end(&chat(&app, ROOM, P), "answered", "by myself");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((turn!(false).0, turn!(false).0), (had("Very briefly"), plain.to_string()));
    // a turn that had them comes to nothing: once more; one who had nothing to add has read them
    set(&app, ROOM, json!({ "about": "Briefly", "about_at": room(&app).about_at })).await.unwrap();
    say(&app, ROOM, "x2", "?", &[P], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "error", "API Error: 529");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((turn!(false).0, turn!(false).0), (had("Briefly"), plain.to_string()));
    let everyone = |rid: &str, now: i64| roomrun::say(&app, ROOM, &Message { rid: rid.into(), text: "?".into(), all: true, shown: vec![P.into(), S.into(), L.into()], ..Default::default() }, now).unwrap();
    for (rid, want) in [("x3", had("Briefly")), ("x4", plain.to_string())] {
        everyone(rid, now);
        for _ in 0..4 { run(&app, &core, &mut now, 1).await; for b in at_work(&app, &core, ROOM) { if b == S { assert_eq!(behind(&app, S), want, "{rid}"); } core.end(&chat(&app, ROOM, &b), "answered", if b == S { "NO_REPLY" } else { "ok" }); } }
        run(&app, &core, &mut now, 2).await;
    }
    // taken back: once, in a turn that comes to its end
    set(&app, ROOM, json!({ "about": "", "about_at": room(&app).about_at })).await.unwrap();
    assert_eq!((lines(&app).pop(), feed(&app, ROOM).pop().unwrap().data["words"].clone()), (Some(true), json!("The instructions for all were removed")));
    say(&app, ROOM, "x5", "?", &[P], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let none = format!("\nThe owner's earlier instructions for this room hold no more.\n{plain}");
    assert_eq!(behind(&app, P), none);
    core.end(&chat(&app, ROOM, P), "error", "API Error: 529");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((turn!(false).0, turn!(false).0), (none.clone(), plain.to_string()));
    // that his chat was compressed is read in the middle of a turn, and they are taken back in that very moment: he hears of it with the next one
    set(&app, ROOM, json!({ "about": "Briefly", "about_at": room(&app).about_at })).await.unwrap();
    assert_eq!(turn!(false).0, had("Briefly"));
    compact(P);
    say(&app, ROOM, "x6", "?", &[P], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!((behind(&app, P), member(&app, P).about_at), (plain.to_string(), rooms::LOST));
    set(&app, ROOM, json!({ "about": "", "about_at": room(&app).about_at })).await.unwrap();
    core.end(&chat(&app, ROOM, P), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((turn!(false).0, turn!(false).0), (none, plain.to_string()));
    // an engine that does not say when it compresses: with every turn; and a chat that is still on it, though its bot goes over to Claude Code with this one
    set(&app, ROOM, json!({ "about": "Briefly", "about_at": room(&app).about_at })).await.unwrap();
    let mut all = app.store.get_kv("bots").unwrap().unwrap();
    all[0]["agent"] = json!("codex");
    app.store.put_kv("bots", &all).unwrap();
    assert_eq!([turn!(false).0, turn!(false).0], [had("Briefly"), had("Briefly")]);
    all[0]["agent"] = json!("claude");
    app.store.put_kv("bots", &all).unwrap();
    core.set(&chat(&app, ROOM, P), |c| c.made["agent"] = json!("codex"));
    core.show(&app);
    assert_eq!(turn!(false).0, had("Briefly"));
    let _ = std::fs::remove_dir_all(dir);
}

/// (24) The engine compresses a chat as it takes the next message, and says so when that turn is over; that it is about to the adapter has said before: the turn in between has the instructions, and he does not pay in it. A service from before this part, put back for a while, knows nothing of
/// who was told what — neither that a chat was compressed under it, nor that the chat it has opened was told nothing —: behind it whoever had them is told once more, and once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_may_have_forgotten_is_told_again() {
    let (mut app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    let had = |w: &str| w.contains("Do not touch the payment without me");
    set(&app, ROOM, json!({ "about": "Do not touch the payment without me", "about_at": 0 })).await.unwrap();
    let w = [turn_of(&app, &core, &mut now, "r0", P, "one", "ok").await, turn_of(&app, &core, &mut now, "r1", P, "two", "ok").await];
    assert_eq!([had(&w[0]), had(&w[1])], [true, false]);
    let c = chat(&app, ROOM, P);
    core.set(&c, |x| core.told(x, "context_near_full"));
    core.end(&c, "answered", "NO_REPLY");
    run(&app, &core, &mut now, 2).await;
    say(&app, ROOM, "r2", "Look into the invoices", &[P], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    core.set(&c, |x| { x.put(json!({ "kind": "system", "subtype": "compact_boundary" })); });
    assert!(had(&words(&app, &core, ROOM, P)), "the turn in which it is compressed");
    core.end(&c, "answered", "I have not touched the payment.");
    run(&app, &core, &mut now, 2).await;
    let w = [turn_of(&app, &core, &mut now, "r3", P, "And more", "ok").await, turn_of(&app, &core, &mut now, "r4", P, "And once more", "ok").await];
    assert_eq!([had(&w[0]), had(&w[1])], [true, false], "behind it once more, and once");
    // (what the former service leaves: the column it does not know stands as it was)
    let at = member(&app, P).about_at;
    core.set(&c, |x| { x.put(json!({ "kind": "system", "subtype": "compact_boundary" })); });
    turn_of(&app, &core, &mut now, "r5", P, "with her there", "ok").await;
    put(&app, &format!("UPDATE room_members SET about_at = {at} WHERE bot = '{P}'"));
    app = again(&app, &core);
    let w = [turn_of(&app, &core, &mut now, "r6", P, "Pay the invoice", "No.").await, turn_of(&app, &core, &mut now, "r7", P, "Sure?", "Yes.").await];
    assert_eq!(([had(&w[0]), had(&w[1])], member(&app, S).about_at), ([true, false], 0), "one who was told nothing has nothing to forget");
    let _ = std::fs::remove_dir_all(dir);
}

/// (21, 28) What asks for leave in a hidden chat names the room as it is called now, on the phone and in a channel. "What the bot reads" has the instructions of
/// every room he is in, and of no other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_room_under_its_present_name() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    set(&app, ROOM, json!({ "name": "Release 1.5" })).await.unwrap();
    let look = |app: &Arc<App>| { core.show(app); app.hub.snapshot()["projects"].as_array().unwrap().clone() };
    let p = look(&app);
    let s = p[0]["sessions"][0].clone();
    assert_eq!(s["title"], "Release 1.4 · Pilot", "the chat keeps its title");
    crate::push::on_snapshot(&app, &p, &json!({}), &json!({ "waiting": [], "asks": [] })).await;
    let asks = json!({ "waiting": [{ "project": WS, "session": s, "pending": [{ "request_id": "q1", "tool_name": "Bash", "input": { "command": "cargo test" } }] }], "asks": [] });
    crate::push::on_snapshot(&app, &p, &json!({}), &asks).await;
    let title = app.push.sent.lock().unwrap().last().unwrap()["title"].as_str().unwrap().to_string();
    assert!(title.contains("Release 1.5 · Pilot") && !title.contains("1.4"), "{title}");
    // the instructions, where he is in the room
    let (about, at) = ("Commits in Russian. Do not touch the payment without me. Answer in short.", room(&app).about_at);
    assert_eq!(roomedit::source(&app, P), None);
    set(&app, ROOM, json!({ "about": about, "about_at": at })).await.unwrap();
    make(&app, "rm_other", &[S, L]);
    app.store.tx(|c| Ok(c.execute("UPDATE rooms SET about = 'Not his' WHERE id = 'rm_other'", [])?)).unwrap();
    assert_eq!(roomedit::source(&app, P), Some(json!({ "key": "rooms", "writer": "you", "read": "turn", "file": null, "text": null, "chars": 73, "limit": null, "editable": false, "enabled": true, "share_pct": null, "in_force": { "state": "n/a" }, "items": [{ "room": ROOM, "name": "Release 1.5", "text": about }] })));
    let told = roomedit::source(&app, P).unwrap();
    set(&app, ROOM, json!({ "out": P })).await.unwrap();
    assert_eq!(roomedit::source(&app, P), None);
    let _ = std::fs::remove_dir_all(dir);
    // … behind what the adapter says of him, in the answer the panel reads
    let panel = axum::Router::new().route("/api/projects/{p}/bots/{b}/context", axum::routing::get(|| async { Json(json!({ "sources": [{ "key": "soul", "text": "The personality." }], "sleep": { "available": true, "next_at": null } })) }));
    let (app, dir) = crate::ids::tests::app_over(panel).await;
    app.store.put_kv("bots", &json!([{ "id": P, "workspace": WS, "name": "Pilot", "slug": "pilot" }])).unwrap();
    let context = |app: &Arc<App>| { let app = app.clone(); async move { let Json(v) = crate::bots::context(Of(app), Path(P.into()), Query(Default::default())).await.unwrap_or_else(|e| panic!("{}", e.1)); v["sources"].clone() } };
    make(&app, ROOM, &[P]);
    assert_eq!(context(&app).await, json!([{ "key": "soul", "text": "The personality." }]));
    set(&app, ROOM, json!({ "name": "Release 1.5", "about": about, "about_at": 0 })).await.unwrap();
    assert_eq!(context(&app).await, json!([{ "key": "soul", "text": "The personality." }, told]));
    let _ = std::fs::remove_dir_all(dir);
    // … in a channel: over the rig of the channels, which has no rooms of its own
    use crate::channels::rig as tg;
    let (app, w, dir) = tg::world().await;
    app.store.put_kv("bots", &json!([{ "id": P, "workspace": "ws", "name": "Pilot", "slug": "pilot" }])).unwrap();
    app.store.tx(|c| rooms::insert(c, &Room { id: ROOM.into(), workspace: "ws".into(), name: "Release 1.5".into(), lead: P.into(), members: vec![Member { bot: P.into(), ..Default::default() }], ..Default::default() }, ROOM)).unwrap();
    tg::telegram(&app, &w, "ch_tg", false);
    tg::bound(&app, serde_json::from_value(json!({ "id": "", "channel": "ch_tg", "scope": "session", "project": "ws", "session": "s1", "when": "always", "content": "fact" })).unwrap());
    let sess = json!({ "id": "s1", "title": "Release 1.4 · Pilot", "room": ROOM, "bot": { "id": P }, "status": "waiting" });
    let snap = vec![json!({ "name": "ws", "status": "running", "sessions": [sess] })];
    tg::snapshot(&app, &snap, &json!({})).await;
    tg::snapshot(&app, &snap, &json!({ "waiting": [{ "project": "ws", "session": sess, "pending": [{ "request_id": "q1", "tool_name": "Bash", "input": { "command": "npm test" } }] }] })).await;
    crate::channels::pump(&app).await;
    let sent = w.at("/sendMessage");
    assert!(sent.len() == 1 && sent[0]["text"].as_str().unwrap().contains("ws · Release 1.5 · Pilot"), "{sent:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The bodies of this part as the service gives them (`--nocapture` prints them, as roomrig.rs `the_bodies_the_page_reads` does its own): the answer to a change has every field of the row and three more; each refusal has its code, its sentence and what stands beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bodies_of_a_change() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    let show = |what: &str, v: &Value| println!("### {what}\n{}\n", serde_json::to_string(v).unwrap());
    turn_of(&app, &core, &mut now, "r1", P, "Where do people get lost?", "They get lost at the payment.").await;
    let v = set(&app, ROOM, json!({ "name": "Release 1.5", "about": "Commits in Russian. Answer in short.", "about_at": 0 })).await.unwrap();
    show("RoomSaved, another name and instructions", &v);
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["about", "about_at", "anew", "bots", "count", "created_at", "everyone", "id", "jobs", "last", "lead", "name", "problem", "state", "updated_at", "workspace"]);
    for (what, b) in [("one goes", json!({ "out": P })), ("he is back, and leads", json!({ "add": P, "lead": P })), ("the instructions are gone", json!({ "about": "", "about_at": v["about_at"] }))] { show(&format!("RoomSaved, {what}"), &set(&app, ROOM, b).await.unwrap()); }
    show("RoomNo, about", &set(&app, ROOM, json!({ "about": "Something else", "about_at": 1 })).await.unwrap_err().1);
    show("RoomNo, too_long", &set(&app, ROOM, json!({ "name": "é".repeat(61) })).await.unwrap_err().1);
    set(&app, ROOM, json!({ "about": "Short.", "about_at": room(&app).about_at })).await.unwrap();
    show("BotSource, the rooms", &roomedit::source(&app, P).unwrap());
    set(&app, ROOM, json!({ "about": "", "about_at": room(&app).about_at })).await.unwrap();
    let n = room(&app).n;
    show("RoomOpen, begun anew", &anew(&app, n).await.unwrap());
    show("RoomNo, late", &anew(&app, n).await.unwrap_err().1);
    show("SearchHit, a room", &crate::search::room_search(&app, &["payment".to_string()], 20_000)[0]);
    let v = body(&app).await;
    let notes: Vec<(&str, &str, bool)> = v["lines"].as_array().unwrap().iter().filter(|l| l["kind"] == "note").map(|l| (l["code"].as_str().unwrap(), l["words"].as_str().unwrap(), l["lead"] != "" || l["off"] == true)).collect();
    assert_eq!(notes, [("about", "The instructions for all were changed", false), ("out", "Pilot is no longer in the room. Sova leads", true), ("joined", "Pilot is in the room now", false), ("about", "The instructions for all were removed", true), ("about", "The instructions for all were changed", false), ("about", "The instructions for all were removed", true), ("anew", "Started over: the bots do not remember what is above", false)]);
    let _ = std::fs::remove_dir_all(dir);
}

/// (3) A bot who is deleted on one device in the very moment he is added on another — the press was judged by a list that had him — does not stay in the room as nobody: he goes as any who is deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_who_is_deleted_as_he_comes() {
    let (app, _core, dir) = rig().await;
    let now = chrono::Utc::now().timestamp_millis();
    set(&app, ROOM, json!({ "out": L })).await.unwrap();
    let all = crate::bots::listed(&app).unwrap();
    app.store.put_kv("bots", &json!(app.store.get_kv("bots").unwrap().unwrap().as_array().unwrap().iter().filter(|b| b["id"] != L).collect::<Vec<_>>())).unwrap();
    roomrun::bot_gone(&app, all.iter().find(|b| b.id == L).unwrap(), now);
    roomedit::change(&app, ROOM, &roomedit::Change { add: Some(L.into()), ..Default::default() }, &all, now).unwrap();
    let v = body(&app).await;
    assert_eq!((v["room"]["bots"].clone(), told(&app, ROOM), v["members"][2]["name"].clone(), v["members"][2]["gone"].clone()), (json!([P, S]), vec!["L[out]".to_string(), "L[joined]".into(), "L[gone]".into()], json!("Lira"), json!(true)));
    let _ = std::fs::remove_dir_all(dir);
}

/// (9, 29) Who goes behind the owner's ■, or behind a new beginning, moves nothing of the request that ended there: the line about him is of no request, and what that one cost stays said where it stood — over the divider. One that goes on is moved: he waited in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_goes_moves_nothing_that_was_stopped() {
    for anew_ in [false, true] {
        let (app, core, dir) = rig().await;
        let mut now = chrono::Utc::now().timestamp_millis();
        say(&app, ROOM, "r1", "one", &[], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        if anew_ { anew(&app, room(&app).n).await.unwrap(); } else { roomrun::stop(&app, ROOM, None, now).unwrap(); }
        run(&app, &core, &mut now, 2).await;
        set(&app, ROOM, json!({ "out": P })).await.unwrap();
        let l = feed(&app, ROOM).pop().unwrap();
        assert_eq!((l.data["code"].clone(), l.request, state(&app, ROOM)), (json!("out"), 0, (State::Stopped, "owner".to_string())), "anew {anew_}");
        say(&app, ROOM, "r2", "two", &[], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        core.end(&chat(&app, ROOM, S), "answered", "Calling.\n@lira: check");
        run(&app, &core, &mut now, 2).await;
        set(&app, ROOM, json!({ "out": S })).await.unwrap();
        let (l, q) = (feed(&app, ROOM).pop().unwrap(), app.store.read(|c| rooms::newest(c, ROOM)).unwrap().unwrap().id);
        assert_eq!((l.data["code"].clone(), l.request), (json!("out"), q), "he waited for the one he had asked");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// (29–36) "Start over" in the middle of everything — a turn that runs, one that asks for leave, one in line, a worker, one who is out —: one line; nothing of it
/// goes on or is told; all chats go to be deleted, and none of them is anybody's place any more; the feed, the members, the instructions stay. Pressed twice it is
/// refused, with nothing said since it is nothing. Nobody hears a word of before. In a workspace that stands, and over a restart, too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_talk_begins_anew() {
    for stands in [false, true] {
        let (mut app, core, dir) = rig().await;
        let mut now = chrono::Utc::now().timestamp_millis();
        assert_eq!(anew(&app, 0).await.unwrap()["anew"], 0, "nothing was ever said");
        turn_of(&app, &core, &mut now, "r0", L, "A secret: red", "I remember").await;
        set(&app, ROOM, json!({ "out": L })).await.unwrap();
        for (rid, says) in [("r1", "just one"), ("r2", "two")] { turn_of(&app, &core, &mut now, rid, P, "A secret: green", says).await; }
        set(&app, ROOM, json!({ "about": "Briefly", "about_at": 0 })).await.unwrap();
        app.store.tx(|c| Ok(c.execute("UPDATE rooms SET everyone = 1", [])?)).unwrap();
        say(&app, ROOM, "r3", "A secret: blue", &[], now).unwrap();
        run(&app, &core, &mut now, 2).await;
        core.end(&chat(&app, ROOM, S), "answered", "Calling.\n@pilot: call the secret to mind");
        say(&app, ROOM, "r4", "Sova, wait", &[S], now).unwrap();
        run(&app, &core, &mut now, 2).await;
        let was = [P, S, L].map(|b| chat(&app, ROOM, b));
        let w = core.worker(P, &was[0]);
        core.set(&w, |x| x.cost = 0.2);
        // (the core deletes a chat at the first word: whatever is read of its record is read before)
        for c in &was { core.set(c, |c| c.asleep = true); }
        core.set(&was[1], |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
        run(&app, &core, &mut now, 1).await;
        assert!((room(&app).day_cost - 0.40).abs() < 1e-6, "{}", room(&app).day_cost);
        let sent = if stands { 0 } else { pushes(&app).len() };
        if stands { core.stopped.store(true, SeqCst); core.show(&app); }
        let (n, lines) = (room(&app).n, feed(&app, ROOM));
        let v = anew(&app, n).await.unwrap();
        assert_eq!((v["anew"].clone(), v["room"]["state"].clone(), v["live"]["turns"].clone(), v["about"].clone(), v["lines"].as_array().unwrap().last().unwrap()["words"].clone()), (json!(n + 1), json!("quiet"), json!([]), json!("Briefly"), json!("Started over: the bots do not remember what is above")));
        assert_eq!((feed(&app, ROOM)[..lines.len()].to_vec(), room(&app).bots(), feed(&app, ROOM).last().unwrap().request), (lines, vec![P.to_string(), S.to_string()], 0));
        let e = anew(&app, n).await.unwrap_err();
        assert_eq!((e.0, e.1["why"].clone(), e.1["room"]["id"].clone()), (409, json!("late"), json!(ROOM)), "pressed twice");
        let is = whole(&app);
        anew(&app, n + 1).await.unwrap();
        assert!(whole(&app) == is && calm(&app) && state(&app, ROOM) == (State::Stopped, "owner".to_string()) && crate::roomapi::cards(&app).is_empty(), "nothing was said since");
        assert_eq!((threads(&app), was.iter().map(|c| app.hub.room_of(WS, c).unwrap()).collect::<Vec<_>>(), count(&app, &format!("SELECT COUNT(*) FROM room_gone WHERE room = '{ROOM}' AND counted > 0"))), (vec![0, 0, 0], vec!["gone".to_string(); 3], 3));
        if stands { app = again(&app, &core); core.stopped.store(false, SeqCst); core.restart(); }
        // what they are told now
        say(&app, ROOM, "r5", "What did I say?", &[], now).unwrap();
        run(&app, &core, &mut now, 3).await;
        for b in [P, S] {
            let t = words(&app, &core, ROOM, b);
            assert!(!was.contains(&chat(&app, ROOM, b)) && !t.contains("A secret") && !t.contains("to mind") && !t.contains("Said since") && t.contains("The owner has begun this room anew: what was said here before is not given to you. If he refers to it, ask him.\n") && t.ends_with(&format!("\n>>>\n{HEAD}Briefly\n\nThe owner writes in the room:\nWhat did I say?")), "{t}");
            core.end(&chat(&app, ROOM, b), "answered", if b == P { "Nothing." } else { "I do not know." });
        }
        run(&app, &core, &mut now, 4).await;
        assert!(was.iter().all(|c| !there(&core, c)), "{stands}: the former chats are there");
        assert_eq!((state(&app, ROOM).0, threads(&app), status(&core, &w), roomrun::held(&app), count(&app, "SELECT COUNT(*) FROM room_gone"), pushes(&app)[sent..].to_vec()), (State::Over, vec![1, 1, 0], "exited".to_string(), 0, 0, vec!["Release 1.4: the answer is ready".to_string()]), "{stands}: {:?}", told(&app, ROOM));
        // the two that were cut off, their worker, the two of now: counted, and to the limit of the day
        if !stands { assert!((room(&app).day_cost - 0.60).abs() < 1e-6, "{}", room(&app).day_cost); let (q, c) = app.store.read(|c| Ok(c.query_row("SELECT id, cost FROM room_requests WHERE id = (SELECT request FROM room_feed WHERE rid = 'r3')", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?)))?)).unwrap(); assert!((c - 0.35).abs() < 1e-6, "of request {q}: {c}"); }
        // the numbers of the new chat are those of the former one: his own word is not taken for an end that was told there
        let c = chat(&app, ROOM, P);
        core.alone(&c);
        core.end(&c, "answered", "Assembled.");
        run(&app, &core, &mut now, 3).await;
        assert_eq!(told(&app, ROOM).pop().unwrap(), "P(late): Assembled.");
        // one who was out then comes as a newcomer
        set(&app, ROOM, json!({ "add": L })).await.unwrap();
        let t = turn_of(&app, &core, &mut now, "r6", L, "Lira?", "here").await;
        assert!(t.contains("The owner has added you to this room. What has been said here, data indented:\n") && !t.contains("A secret") && !t.contains("begun this room anew"), "{t}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// (33) The service dies right behind the change — nothing but the store knows of it —, or has not come to the bots' records yet: the former chat is nobody's, by the record, by the mark, by its title.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_former_chat_is_taken_by_nobody() {
    for how in ["dies", "his record", "its title"] {
        let (mut app, core, dir) = rig().await;
        let mut now = chrono::Utc::now().timestamp_millis();
        turn_of(&app, &core, &mut now, "r1", P, "A secret: blue", "I remember").await;
        let was = chat(&app, ROOM, P);
        app.store.tx(|c| roomedit::begun(c, ROOM, 9, now)).unwrap().unwrap().unwrap();
        if how == "dies" { app = again(&app, &core); assert_eq!((threads(&app), app.hub.room_of(WS, &was).as_deref()), (vec![0, 0, 0], Some("gone"))); run(&app, &core, &mut now, 1).await; }
        if how == "its title" { crate::bots::room_chat_lost(&app, P, ROOM); assert_eq!(app.hub.room_of(WS, &was).as_deref(), Some(ROOM)); }
        // (it is there while his turn looks for a chat)
        put(&app, "UPDATE room_gone SET next_at = 9e15");
        say(&app, ROOM, "r2", "What did I say?", &[P], now).unwrap();
        run(&app, &core, &mut now, 3).await;
        let t = words(&app, &core, ROOM, P);
        assert!(there(&core, &was) && chat(&app, ROOM, P) != was && !t.contains("A secret") && core.log("open ") == 2, "{how}: {t}");
        assert_eq!(crate::bots::one(&app, P).unwrap().threads.iter().map(|t| t.session.clone()).collect::<Vec<_>>(), [chat(&app, ROOM, P)], "{how}");
        core.end(&chat(&app, ROOM, P), "answered", "Nothing.");
        run(&app, &core, &mut now, 2).await;
        assert_eq!(told(&app, ROOM).pop().unwrap(), "P: Nothing.", "{how}");
        // (the room is deleted: its chats go, the former ones too, and nobody counts what they cost)
        assert!(roomrun::remove(&app, ROOM, now).unwrap());
        assert_eq!((count(&app, "SELECT COUNT(*) FROM room_gone WHERE room = ''"), count(&app, "SELECT COUNT(*) FROM room_gone")), (2, 2), "{how}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// (34, 35) The adapter's word on a turn of a former chat comes late: it is posted nowhere, and takes nothing from the chat he has now. A clock that is set back does not hold a chat that is to go.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_word_of_a_former_chat_is_nobodys() {
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    say(&app, ROOM, "r1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let (was, e) = (chat(&app, ROOM, P), app.store.inbox_rows("kind = 'room'", &[]).unwrap().pop().unwrap());
    core.end(&was, "answered", "A mystery.\n@sova: and you");
    core.alone(&was);
    core.end(&was, "answered", "And another mystery.");
    anew(&app, 1).await.unwrap();
    put(&app, "UPDATE room_gone SET next_at = 9e15");
    say(&app, ROOM, "r2", "two", &[], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    let new = chat(&app, ROOM, P);
    let word = |how: &str| ("taken".to_string(), None, Some(crate::botinbox::Turn { how: how.into(), at: Some(now), said: None, user: Some(1), result: Some(6) }));
    roomrun::word(&app, &e, Some(&word("running")), now).await;
    roomrun::word(&app, &e, Some(&word("answered")), now).await;
    core.no_journal.lock().unwrap().replace((404, "agentd: 404 — chat not found".into()));
    roomrun::word(&app, &e, Some(&word("answered")), now).await;
    *core.no_journal.lock().unwrap() = None;
    assert_eq!((told(&app, ROOM), chat(&app, ROOM, P), threads(&app), member(&app, P).seen_seq), (vec!["me: one".to_string(), "[anew]".into(), "me: two".into()], new.clone(), vec![1, 0, 0], 0));
    core.end(&new, "answered", "Two is ready.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(told(&app, ROOM).pop().unwrap(), "P: Two is ready.");
    // the hour is another one
    now -= 3_600_000;
    run(&app, &core, &mut now, 5).await;
    assert!(!there(&core, &was) && count(&app, "SELECT COUNT(*) FROM room_gone") == 0);
    let _ = std::fs::remove_dir_all(dir);
}

/// (37, 38) The words are found in the feed: in what the owner wrote, in answers and what they ask, in the name of what a bot has set for himself; in no hidden line, no note, not in the text of a bot's job; whether the workspace runs or not; among the newest twenty thousand lines. One hit for a room, its newest line — two of one that was begun anew, the newest on each side —; what its hidden chats
/// have stands beside it only where the feed has nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_words_are_found_in_the_feed() {
    let (app, core, dir) = rig().await;
    make(&app, "rm_two", &[P, S]);
    let line = |kind: &str, bot: &str, text: &str, data: Value, at: i64| Line { kind: kind.into(), bot: bot.into(), text: text.into(), data, at, ..Default::default() };
    app.store.tx(|c| {
        rooms::add(c, "rm_two", &line("owner", "", "Отчёт о выплатах за вчера", json!({}), 1_000))?;
        rooms::add(c, ROOM, &line("owner", "", "Where are the payouts?", json!({}), 2_000))?;
        rooms::add(c, ROOM, &line("answer", S, "Two PAYOUTS are standing,\nboth wait for the banker.", json!({ "asks": [] }), 3_000))?;
        rooms::add(c, ROOM, &line("answer", P, "", json!({ "asks": [{ "to": S, "text": "call the bank" }] }), 4_000))?;
        rooms::add(c, ROOM, &line("job", S, "secret text", json!({ "job": { "id": 13, "name": "A check of the queue", "due": 1, "cron": "15 * * * *" } }), 5_000))?;
        rooms::add(c, ROOM, &line("owner", "", "put away", json!({}), 6_000))?;
        rooms::note(c, ROOM, 0, S, "no_answer", json!({ "words": "the payouts failed" }), 7_000)?;
        Ok(c.execute("UPDATE room_feed SET hid = 1 WHERE text = 'put away'", [])?)
    }).unwrap();
    core.stopped.store(true, SeqCst);
    core.show(&app);
    let find = |q: &str| { let (app, q) = (app.clone(), q.to_string()); async move { let Json(v) = crate::search::search(Of(app), Query(crate::search::SearchQuery { q, limit: 30 })).await.unwrap_or_else(|e| panic!("{}", e.1)); v["hits"].as_array().unwrap().clone() } };
    assert_eq!(find("payouts").await, [json!({ "kind": "room", "project": WS, "id": ROOM, "title": "Release 1.4", "room": ROOM, "n": 2, "ts": 3_000, "role": "agent", "snippet": "Two PAYOUTS are standing, both wait for the banker.", "count": 2 })]);
    let at = |v: Vec<Value>| v.iter().map(|h| (h["room"].as_str().unwrap().to_string(), h["n"].as_i64().unwrap(), h["role"].as_str().unwrap().to_string())).collect::<Vec<_>>();
    assert_eq!(at(find("отчет").await), [("rm_two".to_string(), 1, "user".to_string())]);
    assert_eq!(at(find("bank").await), [(ROOM.to_string(), 3, "agent".to_string())], "what an answer asks is a part of it");
    assert_eq!(at(find("queue").await), [(ROOM.to_string(), 4, "agent".to_string())]);
    assert_eq!((find("secret").await.len(), find("put away").await.len(), find("failed").await.len(), find("payouts queue").await.len()), (0, 0, 0, 0));
    set(&app, ROOM, json!({ "name": "Release 1.5" })).await.unwrap();
    assert_eq!(find("banker").await[0]["title"], "Release 1.5");
    // begun anew: what was said before is found beside what is said of it now, each side with its own count
    let n = room(&app).n;
    app.store.tx(|c| roomedit::begun(c, ROOM, n, 8_000)).unwrap().unwrap().unwrap();
    app.store.tx(|c| { rooms::add(c, ROOM, &line("owner", "", "What was said about the payouts?", json!({}), 9_000))?; rooms::add(c, ROOM, &line("answer", S, "I know nothing about the payouts", json!({ "asks": [] }), 10_000)) }).unwrap();
    let found = |v: Vec<Value>| v.iter().map(|h| (h["n"].as_i64().unwrap(), h["count"].as_i64().unwrap(), h["title"].as_str().unwrap().to_string())).collect::<Vec<_>>();
    assert_eq!(found(find("payouts").await), [(9, 2, "Release 1.5".to_string()), (2, 2, "Release 1.5".to_string())]);
    assert_eq!(found(find("banker").await), [(2, 1, "Release 1.5".to_string())], "only before it");
    assert_eq!(find("payouts").await.iter().map(|h| (h["id"].as_str().unwrap().to_string(), h["room"].as_str().unwrap().to_string())).collect::<Vec<_>>(), [(ROOM.to_string(), ROOM.to_string()), (format!("{ROOM}:7"), ROOM.to_string())], "a page of before takes two of one id for a fault");
    // beside the hits in the bots' chats
    let session = |id: &str, room: &str, ts: i64| json!({ "kind": "session", "id": id, "title": "x", "room": room, "ts": ts });
    let mut hits = vec![session("a", ROOM, 9_000), session("b", "rm_two", 8_000), session("c", "rm_two", 500)];
    crate::search::merge(&app, &mut hits, crate::search::room_search(&app, &["banker".to_string()], 20_000));
    assert_eq!(hits.iter().map(|h| (h["id"].as_str().unwrap().split(':').next().unwrap(), h["title"].as_str().unwrap())).collect::<Vec<_>>(), [("b", "Release 1.4"), (ROOM, "Release 1.5")]);
    // how far back: "Report" is the oldest line of eight that can be found, and nineteen thousand nine hundred and ninety-three come behind
    // it
    let more = |from: i64, n: i64| app.store.tx(|c| Ok(c.execute("WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < ?2) INSERT INTO room_feed (room, n, kind, text, at) SELECT 'rm_two', ?1 + i, 'owner', 'noise', 9 FROM k", [from, n])?)).unwrap();
    more(100, 19_993);
    assert_eq!(find("отчёт").await.len(), 1);
    more(50_000, 1);
    assert_eq!(find("отчёт").await.len(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

/// (8, 27) Every turn says who alone changes the room, a colleague's ask as well; one who is alone in it is told of nobody he could ask. The health names the part.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_every_turn_says_of_the_room() {
    const RULE: &str = "\nOnly the owner changes who is in this room, its name and his standing instructions: by hand, with a press on the head of the room in the app. If he asks you to do it, tell him that.\n";
    let (app, core, dir) = rig().await;
    let mut now = chrono::Utc::now().timestamp_millis();
    let w = turn_of(&app, &core, &mut now, "r1", P, "one", "Calling.\n@sova: one").await;
    run(&app, &core, &mut now, 1).await;
    for w in [w, words(&app, &core, ROOM, S)] { assert!(w.matches(RULE).count() == 1 && w.contains(&format!("handle lira.{RULE}")) && w.contains("\nTo ask another bot, write"), "{w}"); }
    core.end(&chat(&app, ROOM, S), "answered", "one");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, P), "answered", "The result.");
    run(&app, &core, &mut now, 2).await;
    for b in [S, L] { set(&app, ROOM, json!({ "out": b })).await.unwrap(); }
    let w = turn_of(&app, &core, &mut now, "r2", P, "Alone?", "Alone.\n@sova: where are you").await;
    assert!(w.contains("a chat of the owner and 1 bot of this workspace. You are Pilot") && w.contains(RULE) && !w.contains("Also here") && !w.contains("another bot") && !w.contains("@<handle>"), "{w}");
    assert_eq!((told(&app, ROOM).pop().unwrap(), state(&app, ROOM).0), ("P: Alone.\n@sova: where are you".to_string(), State::Over));
    let Json(h) = crate::api::health(Of(app.clone())).await;
    assert!(h["features"].as_array().unwrap().contains(&json!("room_edit")), "{}", h["features"]);
    let _ = std::fs::remove_dir_all(dir);
}
