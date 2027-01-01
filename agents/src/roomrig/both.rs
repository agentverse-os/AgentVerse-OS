//! The scenes the changes of a room and its schedule have only together: the owner changes a room (roomedit.rs) that sends itself messages by the clock
//! (roomjobs.rs). Each part has its own in change.rs and in jobs.rs.
use super::jobs::*;
use super::*;
use crate::botjobs;
use crate::roomedit::{self, Change};
use crate::roomjobs as rj;
use crate::roomrules::Is;

/// What stands before the owner's instructions behind the fence.
const HEAD: &str = "The owner's standing instructions for every bot of this room, in force until he changes them (a worker does not see this room: pass on to him whatever of them concerns his task):\n";
const BY_CLOCK: &str = "\nThe owner has this sent to the room by schedule:\n";

/// A press of his in "Room", at `now` — the clock of the scene, not of the machine.
pub(super) fn edit(app: &Arc<App>, x: Change, now: i64) { roomedit::change(app, ROOM, &x, &crate::bots::all(app), now).unwrap_or_else(|e| panic!("{e:?}")); }
pub(super) fn out(app: &Arc<App>, b: &str, now: i64) { edit(app, Change { out: Some(b.into()), ..Default::default() }, now); }
/// He is brought back — `leads`: as "Bring back" does with one who led —, and the ■ that comes back with him is carried
/// out.
pub(super) async fn back(app: &Arc<App>, core: &Core, b: &str, leads: bool, now: &mut i64) { edit(app, Change { add: Some(b.into()), lead: leads.then(|| b.to_string()), ..Default::default() }, *now); run(app, core, now, 2).await; assert_eq!(room(app).member(b).unwrap().stop_at, None); }
/// "Start over", of the room as a page shows it: its last line there may have hidden ones behind it.
pub(super) fn anew(app: &Arc<App>, now: i64) { roomedit::begin_anew(app, ROOM, feed(app, ROOM).last().map_or(0, |l| l.n), now).unwrap_or_else(|e| panic!("{e:?}")); }
/// The next quarter of an hour comes, and whoever is asked has the turn.
pub(super) async fn comes(app: &Arc<App>, core: &Core, now: &mut i64) { *now = quarter(*now) + 1_000; tick(app, *now).await; run(app, core, now, 1).await; }
fn behind(app: &App, core: &Core, b: &str) -> String { words(app, core, ROOM, b).rsplit_once("\n>>>").unwrap().1.to_string() }
/// Everybody who has the turn ends it, one after another, until the room is at rest.
pub(super) async fn all_end(app: &Arc<App>, core: &Core, now: &mut i64, text: &str) { for _ in 0..6 { all_say(app, core, now, text).await; if at_work(app, core, ROOM).is_empty() && state(app, ROOM).0 != State::Open { return } } panic!("{:?}", told(app, ROOM)); }

/// Who has set a job is taken out: it stands — the list and the panel say so, the clock passes it by with no skip and no word, a press is refused by his name —,
/// and goes from the minute he is back; what he hears then is that he was away, and that his job is due. Taken out in the middle of his own run he is stopped, and
/// the history says that the owner did it: nobody is told, and no word of it comes into the feed. What he had asked of the host in a turn that was cut off so is
/// his main chat's, not the room's; the time of a job that stands he may change, and the feed says nothing of that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_has_set_a_job_goes_and_comes_back() {
    let (app, core, dir) = rig().await;
    bots_with(&app, 1, "chat_session", json!("c0000000-0000-4000-8000-b1b2c3d4e5f6"));
    let mut now = begin();
    say(&app, ROOM, "o0", "Sova, look at the queue every quarter of an hour", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    all_end(&app, &core, &mut now, "Done.").await;
    let id = his(&app, S, None, now);
    out(&app, S, now);
    run(&app, &core, &mut now, 2).await;
    let (l, live) = (list(&app).await["jobs"][0].clone(), body(&app).await["live"]["jobs"].clone());
    assert_eq!((&l["held"], &l["next"], &l["waits"], live), (&json!("out"), &Value::Null, &Value::Null, json!({ "on": 1, "next": null, "held": 1, "asleep": [id] })));
    app.push.sent.lock().unwrap().clear();
    let (n, from) = (room(&app).n, now);
    while now < from + 3 * HOUR { now += 4 * MIN; tick(&app, now).await; }
    assert_eq!((went(&app, id).await.len(), room(&app).n, skips(&app).len()), (0, n, 0), "nothing of it while he is away");
    assert_eq!(no(hand(&app, id, "k0").await), (409, json!({ "error": "Sova is not in the room", "why": "not_now", "reason": "out", "bot": S })));
    // … another time for it, from his main chat: it stands there still, and the room he is not in hears nothing of him
    let b = crate::bots::one(&app, S).unwrap();
    let sets = |chat: &str, data: Value, at: i64| { let d = botjobs::decide(&app, &b, botjobs::SET, (chat, at), &data, at).unwrap_or_else(|e| panic!("{e:?}")); botjobs::act(&app, &b, botjobs::SET, &d, at) };
    sets(&b.chat_session.clone().unwrap(), json!({ "job": id, "schedule": "0,15,30,45 * * * *" }), now);
    assert_eq!((job(&app, id).unwrap().room.as_str(), room(&app).n), (ROOM, n));
    back(&app, &core, S, false, &mut now).await;
    tick(&app, now).await;
    assert_eq!(went(&app, id).await.len(), 0, "from this minute on");
    comes(&app, &core, &mut now).await;
    let w = words(&app, &core, ROOM, S);
    assert!(w.contains("You were out of this room for a while, and the owner has brought you back.") && w.contains(&format!("\nYour job {id} \"A check of the queue\" is due in this room.")) && w.contains("here it is allowed"), "{w}");
    // in the middle of his run
    let c = chat(&app, ROOM, S);
    out(&app, S, now);
    core.end(&c, "answered", "A mystery.");
    run(&app, &core, &mut now, 3).await;
    assert_eq!((went(&app, id).await, state(&app, ROOM).0, pushes(&app).len(), told(&app, ROOM).pop().unwrap()), (vec!["stopped".to_string()], State::Over, 0, "S[out]".to_string()), "{:?}", told(&app, ROOM));
    assert_eq!((&list(&app).await["jobs"][0]["held"], grey(&app)), (&json!("out"), (vec![], vec![])));
    // in the middle of a turn by the owner's word, with something asked of the host on its way
    back(&app, &core, S, false, &mut now).await;
    say(&app, ROOM, "o1", "Sova, and look at the mail every hour", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let (asked, what) = (now, json!({ "name": "Mail", "text": "Look at the mail", "schedule": "0 * * * *" }));
    assert_eq!(rj::asked_in(&app, &c, asked).map(|x| x.0).as_deref(), Some(ROOM));
    out(&app, S, now);
    let (n, v) = (room(&app).n, sets(&c, what, asked));
    assert_eq!((v["main_chat"].as_bool(), job(&app, v["job"].as_i64().unwrap()).unwrap().room.as_str(), room(&app).n), (Some(true), "", n), "{v}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A run at the moment the lead leaves. It is his: he is stopped, the request is over, the history says that the owner did it, and that minute does not come again;
/// the next run asks who leads now. He had not begun: the same. In one moment, whichever is first: one run, of him who leads then or of him who was cut off. He is
/// back as the lead in the minute of a run: it waits until his ■ is carried out, and is his. Two of three had nothing to say when the third is taken out at work:
/// that was the owner's hand too, and the room is at rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_and_the_lead_who_leaves() {
    for begun in [true, false] {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        let id = every(&app, "r1", "Digest", json!("lead")).await;
        // (two think in another room: his turn stands in line)
        if !begun { make(&app, "rm_other", &[S, L]); say(&app, "rm_other", "x1", "one", &[S, L], now).unwrap(); run(&app, &core, &mut now, 1).await; }
        comes(&app, &core, &mut now).await;
        assert_eq!((at_work(&app, &core, ROOM).len(), turns(&app, ROOM).len()), (begun as usize, 1));
        out(&app, P, now);
        tick(&app, now).await;
        run(&app, &core, &mut now, 3).await;
        assert_eq!((went(&app, id).await, state(&app, ROOM).0, pushes(&app).len(), told(&app, ROOM), queue(&app), room(&app).lead.as_str()), (vec!["stopped".to_string()], State::Over, 0, vec!["me: Digest".to_string(), "P[out]".into()], 0, S), "begun: {begun}");
        if !begun { for b in [S, L] { core.end(&chat(&app, "rm_other", b), "answered", "ok"); } run(&app, &core, &mut now, 2).await; }
        comes(&app, &core, &mut now).await;
        assert_eq!(at_work(&app, &core, ROOM), [S], "who leads now");
        all_end(&app, &core, &mut now, "Got it.").await;
        // the former lead is back in the minute of the next one, and leads
        now = quarter(now) + 1_000;
        edit(&app, Change { add: Some(P.into()), lead: Some(P.into()), ..Default::default() }, now);
        tick(&app, now).await;
        if begun { assert_eq!(list(&app).await["jobs"][0]["waits"], json!({ "due": now.div_euclid(Q) * Q / 1000, "why": "busy" }), "his ■ is not carried out yet"); }
        let due = now.div_euclid(Q) * Q / 1000;
        run(&app, &core, &mut now, 2).await;
        tick(&app, now).await;
        run(&app, &core, &mut now, 1).await;
        assert_eq!((at_work(&app, &core, ROOM), runs(&app, id).await[0]["due"].as_i64()), (vec![P.to_string()], Some(due)), "begun: {begun}");
        let _ = std::fs::remove_dir_all(dir);
    }
    for k in 0..16u64 {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        let id = every(&app, "r1", "Digest", json!("lead")).await;
        now = quarter(now) + 1_000;
        let (a, b) = (app.clone(), app.clone());
        let late = move |on: bool| async move { if on { tokio::time::sleep(std::time::Duration::from_micros(k * 150)).await; } };
        let _ = tokio::join!(tokio::spawn(async move { late(k % 2 == 0).await; rj::fire(&a, now).await; }), tokio::spawn(async move { late(k % 2 == 1).await; out(&b, P, now); }));
        run(&app, &core, &mut now, 3).await;
        let l = feed(&app, ROOM).into_iter().find(|l| l.kind == "owner").expect("it has gone");
        assert_eq!((num(&app, "SELECT COUNT(*) FROM room_requests"), went(&app, id).await.len()), (1, 1), "{k}");
        if l.asked == [S] { assert_eq!(at_work(&app, &core, ROOM), [S], "{k}"); } else { assert_eq!((l.asked, went(&app, id).await, state(&app, ROOM).0, at_work(&app, &core, ROOM).len()), (vec![P.to_string()], vec!["stopped".to_string()], State::Over, 0), "{k}"); }
        let _ = std::fs::remove_dir_all(dir);
    }
    // two have nothing to say, the third goes in the middle; then one goes first, and the others have nothing to say
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let id = every(&app, "r1", "What is new?", json!("all")).await;
    comes(&app, &core, &mut now).await;
    core.end(&chat(&app, ROOM, P), "answered", "NO_REPLY");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, L), "answered", "NO_REPLY");
    run(&app, &core, &mut now, 2).await;
    out(&app, S, now);
    run(&app, &core, &mut now, 3).await;
    assert_eq!((went(&app, id).await, state(&app, ROOM).0, pushes(&app).len(), grey(&app).1), (vec!["stopped".to_string()], State::Over, 0, vec![]));
    back(&app, &core, S, false, &mut now).await;
    comes(&app, &core, &mut now).await;
    out(&app, S, now);
    for _ in 0..3 { all_say(&app, &core, &mut now, "NO_REPLY").await; }
    assert_eq!((went(&app, id).await[0].as_str(), pushes(&app).len(), grey(&app).1.len()), ("quiet", 0, 1), "nobody who is here had anything to say");
    let _ = std::fs::remove_dir_all(dir);
}

/// "Start over" while a run is going: it ends as by ■, nobody is told; the schedule stays, and the next run comes to a new chat, which knows nothing of before.
/// While one waits for the room: it goes for the very minute it was due, two minutes behind the divider. Behind two quiet runs folded into one: what the page shows
/// last is the grey line, and the numbers behind it are hidden; the next quiet run does not go over the divider into it. A run before the last that waits for
/// somebody late is over with that: grey, or without an answer, and he hears of neither. What a bot had set at his word in a turn that has ended so is set, and the
/// line that says it is of no request: its sum stays where it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_beginning_under_a_schedule() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let id = every(&app, "r1", "What is new?", json!("all")).await;
    comes(&app, &core, &mut now).await;
    let was = chat(&app, ROOM, P);
    anew(&app, now);
    assert_eq!(went(&app, id).await, ["stopped"]);
    run(&app, &core, &mut now, 3).await;
    assert_eq!((pushes(&app).len(), told(&app, ROOM), grey(&app).1, body(&app).await["live"]["jobs"]["on"].clone()), (0, vec!["me: What is new?".to_string(), "[anew]".into()], vec![], json!(1)));
    comes(&app, &core, &mut now).await;
    let w = words(&app, &core, ROOM, P);
    assert!(chat(&app, ROOM, P) != was && w.contains("The owner has begun this room anew") && w.contains("This turn comes by the owner's schedule") && w.contains("here it is allowed") && !w.contains("Said since"), "{w}");
    // two quiet ones are one line; then he begins anew once more
    all_end(&app, &core, &mut now, "NO_REPLY").await;
    comes(&app, &core, &mut now).await;
    all_end(&app, &core, &mut now, "NO_REPLY").await;
    let first = feed(&app, ROOM).pop().unwrap().n;
    assert!(grey(&app).1 == [(first, 2)] && first < room(&app).n, "{:?}", grey(&app));
    anew(&app, now);
    assert_eq!((room(&app).anew, feed(&app, ROOM).pop().unwrap().data["code"].as_str()), (room(&app).n, Some("anew")));
    // … pressed again with nothing said since it is nothing, though a run has come and gone unseen: his is the last line of the page
    let is = room(&app);
    anew(&app, now);
    assert_eq!(room(&app), is);
    comes(&app, &core, &mut now).await;
    all_end(&app, &core, &mut now, "NO_REPLY").await;
    let g = grey(&app).1;
    assert_eq!((g.len(), g[0], g[1].1, g[1].0 > room(&app).anew), (2, (first, 2), 1, true), "not over the divider");
    assert_eq!(runs(&app, id).await.iter().map(|r| r["line"].as_i64().unwrap()).collect::<Vec<_>>(), [g[1].0, first, first, 1]);
    // one that waits for the room
    say(&app, ROOM, "o1", "How are things?", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    now = quarter(now) + 1_000;
    let due = now.div_euclid(Q) * Q / 1000;
    tick(&app, now).await;
    assert_eq!(list(&app).await["jobs"][0]["waits"], json!({ "due": due, "why": "busy" }));
    app.push.sent.lock().unwrap().clear();
    anew(&app, now);
    run(&app, &core, &mut now, 3).await;
    tick(&app, now).await;
    assert_eq!((went(&app, id).await.len(), state(&app, ROOM).0), (4, State::Stopped), "he has just pressed: two minutes");
    now += 2 * MIN;
    tick(&app, now).await;
    assert_eq!((went(&app, id).await[0].as_str(), runs(&app, id).await[0]["due"].as_i64(), pushes(&app).len()), ("going", Some(due), 0));
    run(&app, &core, &mut now, 1).await;
    all_end(&app, &core, &mut now, "Got it.").await;
    // what he has asked a bot for, and the host has heard of it: he begins anew before it is done
    put(&app, "UPDATE bot_jobs SET enabled = 0");
    say(&app, ROOM, "o2", "Sova, look at the queue every hour", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let (b, c) = (crate::bots::one(&app, S).unwrap(), chat(&app, ROOM, S));
    let d = botjobs::decide(&app, &b, botjobs::SET, (&c, now), &json!({ "name": "The queue", "text": "Look at the queue", "schedule": "0 * * * *" }), now).unwrap_or_else(|e| panic!("{e:?}"));
    anew(&app, now);
    let v = botjobs::act(&app, &b, botjobs::SET, &d, now);
    let l = feed(&app, ROOM).pop().unwrap();
    assert_eq!((job(&app, v["job"].as_i64().unwrap()).unwrap().room.as_str(), l.data["code"].as_str(), l.request, l.n > room(&app).anew), (ROOM, Some("job"), 0, true));
    let _ = std::fs::remove_dir_all(dir);
    // a run before the last
    for quiet in [true, false] {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        let id = every(&app, "r1", "What is new?", json!([P, S])).await;
        comes(&app, &core, &mut now).await;
        core.set(&chat(&app, ROOM, S), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
        run(&app, &core, &mut now, 2).await;
        core.end(&chat(&app, ROOM, P), if quiet { "answered" } else { "error" }, if quiet { "NO_REPLY" } else { "API Error: 529" });
        run(&app, &core, &mut now, 2).await;
        put(&app, "UPDATE room_turns SET state = 'late' WHERE state = 'sent'");
        run(&app, &core, &mut now, 1).await;
        say(&app, ROOM, "o1", "one", &[P], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        all_say_but(&app, &core, &mut now, S, "ok").await;
        assert_eq!((went(&app, id).await, state(&app, ROOM).0), (vec!["going".to_string()], State::Over), "it waits for her");
        app.push.sent.lock().unwrap().clear();
        anew(&app, now);
        run(&app, &core, &mut now, 3).await;
        assert_eq!((went(&app, id).await, pushes(&app), grey(&app).1.len(), num(&app, "SELECT COUNT(*) FROM room_requests WHERE told < 2")), (vec![if quiet { "quiet" } else { "failed" }.to_string()], vec![], quiet as usize, 0), "quiet: {quiet}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The room has another name while it has a schedule: whatever is told of a run says the present one — a skip, an answer —, the bots read it at the head of the turn and in the file of their jobs, the owner's list of a bot's jobs names it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_name_over_a_schedule() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let (id, own) = (every(&app, "r1", "Digest", json!("lead")).await, his(&app, S, None, now));
    put(&app, &format!("UPDATE bot_jobs SET cron = '7,22,37,52 * * * *' WHERE id = {own}"));
    edit(&app, Change { name: Some("Release 1.5".into()), ..Default::default() }, now);
    core.spent.store(true, SeqCst);
    now = quarter(now);
    for k in [1, 8] { tick(&app, now + k * MIN).await; }
    now += 8 * MIN;
    assert_eq!((went(&app, id).await, pushes(&app)), (vec!["skipped spending".to_string()], vec!["Release 1.5: scheduled run skipped".to_string()]));
    let of_file = |b: &str| core.files.lock().unwrap().iter().find(|(k, _)| k.ends_with(&format!("{b}/jobs.json"))).and_then(|(_, t)| serde_json::from_str::<Value>(t).ok()).map(|v| v["jobs"].as_array().unwrap().iter().map(|j| j["room"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>()).unwrap_or_default();
    for _ in 0..10_000 { if of_file("sova") == ["Release 1.5"; 2] && of_file("lira") == ["Release 1.5"] { break } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }
    let Json(l) = botjobs::list(Of(app.clone()), Path(S.into())).await.unwrap_or_else(|e| panic!("{}", e.1));
    assert_eq!((of_file("sova"), of_file("lira"), l["jobs"][0]["room_name"].as_str()), (vec!["Release 1.5".to_string(); 2], vec!["Release 1.5".to_string()], Some("Release 1.5")));
    core.spent.store(false, SeqCst);
    put(&app, &format!("UPDATE bot_jobs SET enabled = 0 WHERE id = {own}"));
    comes(&app, &core, &mut now).await;
    assert!(words(&app, &core, ROOM, P).contains("Room \"Release 1.5\""), "{}", words(&app, &core, ROOM, P));
    all_end(&app, &core, &mut now, "Got it.").await;
    assert_eq!(pushes(&app).pop().unwrap(), "Release 1.5: the answer is ready");
    let _ = std::fs::remove_dir_all(dir);
}

/// The instructions hold for a run as for his own message: behind the fence, before the words the clock has sent; alone there in a run of what a bot has set
/// himself. One who had nothing to say has read them, and has them once; another text comes with the next run; an engine that does not say when it forgets has them
/// with every run; a run the workspace did not take gave him nothing, and they come with the next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn his_instructions_hold_for_a_run() {
    let (app, core, dir) = rig().await;
    bots_with(&app, 1, "agent", json!("codex"));
    let mut now = begin();
    every(&app, "r1", "Digest", json!("lead")).await;
    let (sova, lira) = (his(&app, S, None, now), his(&app, L, None, now));
    put(&app, &format!("UPDATE bot_jobs SET cron = '7,22,37,52 * * * *', enabled = 0 WHERE id IN ({sova}, {lira})"));
    let tells = |t: &str, now: i64| edit(&app, Change { about: Some((t.into(), room(&app).about_at)), ..Default::default() }, now);
    tells("Short.", now);
    comes(&app, &core, &mut now).await;
    assert_eq!(behind(&app, &core, P), format!("\n{HEAD}Short.\n{BY_CLOCK}Digest"));
    assert!(words(&app, &core, ROOM, P).contains("here it is allowed"));
    all_end(&app, &core, &mut now, "NO_REPLY").await;
    comes(&app, &core, &mut now).await;
    assert_eq!(behind(&app, &core, P), format!("{BY_CLOCK}Digest"), "he has them");
    tells("In Russian.", now);
    all_end(&app, &core, &mut now, "Got it.").await;
    comes(&app, &core, &mut now).await;
    assert_eq!(behind(&app, &core, P), format!("\n{HEAD}In Russian.\n{BY_CLOCK}Digest"));
    all_end(&app, &core, &mut now, "Got it.").await;
    // what the bots have set themselves
    put(&app, &format!("UPDATE bot_jobs SET enabled = id = {sova}, minute = {}", now / MIN));
    let alone = format!("\n{HEAD}In Russian.");
    for k in 0..2 {
        now = quarter(now) + 7 * MIN + 1_000;
        tick(&app, now).await;
        run(&app, &core, &mut now, 1).await;
        assert_eq!((at_work(&app, &core, ROOM), behind(&app, &core, S)), (vec![S.to_string()], alone.clone()), "{k}: with every turn on Codex");
        all_end(&app, &core, &mut now, "NO_REPLY").await;
    }
    put(&app, &format!("UPDATE bot_jobs SET enabled = id = {lira}, minute = {}", now / MIN));
    for (k, declined) in [true, false, false].into_iter().enumerate() {
        *core.declines.lock().unwrap() = declined.then(|| "budget".to_string());
        now = quarter(now) + 7 * MIN + 1_000;
        tick(&app, now).await;
        run(&app, &core, &mut now, 2).await;
        if declined { assert_eq!((went(&app, lira).await, at_work(&app, &core, ROOM).len()), (vec!["skipped budget".to_string()], 0)); continue }
        assert_eq!(behind(&app, &core, L), if k == 1 { alone.clone() } else { String::new() }, "{k}: she has them once");
        all_end(&app, &core, &mut now, "NO_REPLY").await;
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// What the clock has sent is found: the text of the owner's schedule, the name of what a bot has set; quiet runs that were folded are one line and are counted once, by the grey one; one that did not go is not found. The page round that line has it, whatever is hidden beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_clock_has_sent_is_found() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let (id, own) = (every(&app, "r1", "Digest of the payouts", json!("lead")).await, his(&app, S, None, now));
    put(&app, &format!("UPDATE bot_jobs SET cron = '7,22,37,52 * * * *', enabled = 0 WHERE id = {own}"));
    let find = |q: &str| { let (app, q) = (app.clone(), q.to_string()); async move { let Json(v) = crate::search::search(Of(app), Query(crate::search::SearchQuery { q, limit: 30 })).await.unwrap_or_else(|e| panic!("{}", e.1)); v["hits"].as_array().unwrap().iter().map(|h| (h["kind"].as_str().unwrap().to_string(), h["n"].as_i64().unwrap(), h["count"].as_i64().unwrap(), h["role"].as_str().unwrap().to_string())).collect::<Vec<_>>() } };
    for _ in 0..3 { comes(&app, &core, &mut now).await; all_end(&app, &core, &mut now, "NO_REPLY").await; }
    let first = grey(&app).1;
    assert_eq!((first.clone(), find("PAYOUTS").await), (vec![(1, 3)], vec![("room".to_string(), 1, 1, "user".to_string())]), "three of them are one line");
    let around = |n: i64| { let app = app.clone(); async move { match crate::roomapi::get(Of(app), Path(ROOM.into()), Query(serde_json::from_value(json!({ "before": n + 25, "limit": 50 })).unwrap())).await { Ok(Json(v)) => v["lines"].as_array().unwrap().iter().map(|l| (l["n"].as_i64().unwrap(), l["quiet"]["times"].as_i64())).collect::<Vec<_>>(), Err(e) => panic!("{}", e.1) } } };
    assert_eq!(around(1).await, [(1, Some(3))]);
    comes(&app, &core, &mut now).await;
    all_end(&app, &core, &mut now, "Two are standing.").await;
    let line = feed(&app, ROOM).iter().rev().find(|l| l.kind == "owner").unwrap().n;
    assert_eq!((find("payouts").await, find("standing").await[0].1), (vec![("room".to_string(), line, 2, "user".to_string())], line + 1));
    // a bot's: by its name, and not while its line is one that did not go
    put(&app, &format!("UPDATE bot_jobs SET enabled = id = {own}, minute = {}", now / MIN));
    *core.declines.lock().unwrap() = Some("budget".into());
    now = quarter(now) + 7 * MIN + 1_000;
    tick(&app, now).await;
    run(&app, &core, &mut now, 2).await;
    assert_eq!((went(&app, own).await, find("queue").await), (vec!["skipped budget".to_string()], vec![]));
    *core.declines.lock().unwrap() = None;
    now = quarter(now) + 7 * MIN + 1_000;
    tick(&app, now).await;
    run(&app, &core, &mut now, 1).await;
    all_end(&app, &core, &mut now, "NO_REPLY").await;
    let g = grey(&app).1.pop().unwrap();
    assert_eq!((find("queue").await, g.1, around(g.0).await.last().copied()), (vec![("room".to_string(), g.0, 1, "agent".to_string())], 1, Some((g.0, Some(1)))));
    assert_eq!(went(&app, id).await.len(), 4);
    let _ = std::fs::remove_dir_all(dir);
}

/// The money of the day is used up behind a word of the owner's: the bot had waited for ten minutes, the others went on without him, and the owner's second word
/// to him stands behind the first. It is given when the day has money, and until then it is not "in line": it says what it waits for, the room is at rest, and a
/// schedule is skipped by the same word. The limit raised, or the next day: it goes at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_word_that_waits_for_the_money_of_the_day_says_so() {
    for raised in [true, false] {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        say(&app, ROOM, "o1", "How is the payment?", &[P, S], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        core.set(&chat(&app, ROOM, S), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
        say(&app, ROOM, "o2", "Sova, and the delivery", &[S], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@lira: take a look");
        now += roomrun::WAIT_MS + MIN;
        run(&app, &core, &mut now, 3).await;
        for _ in 0..3 { all_say_but(&app, &core, &mut now, S, "Done.").await; }
        assert_eq!((state(&app, ROOM).0, page(&app, ROOM).await.2, turns(&app, ROOM).iter().filter(|t| t.is == Is::Late).map(|t| t.begun).collect::<Vec<_>>()), (State::Over, vec!["S waits owner".to_string()], vec![true, false]), "{:?}", told(&app, ROOM));
        // the day's money goes with what the others have done; then she answers the first one
        edit(&app, Change { day_usd: Some(0.1), ..Default::default() }, now);
        core.set(&chat(&app, ROOM, S), |c| { c.status = "working".into(); c.extra = json!({}); });
        core.end(&chat(&app, ROOM, S), "answered", "The payment is intact.");
        let mut rx = app.hub.frames();
        run(&app, &core, &mut now, 3).await;
        assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|f| f["kind"] == "bot_room" && f["room"] == ROOM));
        assert_eq!((page(&app, ROOM).await, at_work(&app, &core, ROOM).len()), (("quiet".to_string(), 0, vec!["S waits money".to_string()]), 0));
        let id = every(&app, "r1", "Digest", json!("lead")).await;
        put(&app, &format!("UPDATE bot_jobs SET minute = {}", now / MIN));
        now = quarter(now) + 1_000;
        // (his last word is over two minutes ago, and it is not the room that is busy)
        tick(&app, now).await;
        assert_eq!(list(&app).await["jobs"][0]["waits"]["why"], "money");
        for _ in 0..4 { now += 5 * MIN; run(&app, &core, &mut now, 1).await; }
        assert_eq!((page(&app, ROOM).await.2, at_work(&app, &core, ROOM).len()), (vec!["S waits money".to_string()], 0), "for as long as it takes");
        if raised { edit(&app, Change { day_usd: Some(5.0), ..Default::default() }, now); } else { put(&app, "UPDATE rooms SET day = '2020-01-01'"); }
        run(&app, &core, &mut now, 2).await;
        assert_eq!((at_work(&app, &core, ROOM), page(&app, ROOM).await.2, behind(&app, &core, S).ends_with("Sova, and the delivery")), (vec![S.to_string()], vec!["S thinks".to_string()], true), "raised: {raised}");
        core.end(&chat(&app, ROOM, S), "answered", "And the delivery.");
        run(&app, &core, &mut now, 2).await;
        assert_eq!((told(&app, ROOM).pop().unwrap(), page(&app, ROOM).await.2.len(), went(&app, id).await.len()), ("S(late): And the delivery.".to_string(), 0, 0));
        let _ = std::fs::remove_dir_all(dir);
    }
}
