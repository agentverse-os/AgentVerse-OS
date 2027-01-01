//! The scenes the three parts of the rooms have only together: the owner changes a room (roomedit.rs) that sends itself messages by the clock (roomjobs.rs) and in
//! which files go both ways (roomfiles.rs). Each part has its own in change.rs, jobs.rs and files.rs, the first two together in both.rs.
use super::both::{all_end, anew, back, comes, edit, out};
use super::files::{answered, at, begun, count, goes_on, hands, looked, under, until, wall, Web, DAY, PNG, SENT};
use super::jobs::{begin, bots_with, every, grey, his, list, put, quarter, runs, tick, went};
use super::*;
use crate::roomedit::Change;
use crate::roomfiles::{laying, NewFile, OUT};
use crate::roomrules::Is;
use crate::uploads;

/// Where a file of line `n` lies for a bot who is at home in the home directory.
fn home(n: i64, name: &str) -> String { format!("/home/coder/agentverse-files/{ROOM}/{n}/{name}") }
/// The names of the room's files that have a line, in the order they came; how many have none.
fn has(app: &App) -> (Vec<String>, i64) { (app.store.read(|c| Ok(c.prepare("SELECT name FROM room_files WHERE n > 0 ORDER BY rowid")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)).unwrap(), count(app, "SELECT COUNT(*) FROM room_files WHERE n = 0")) }
fn told_of(app: &App) -> Vec<String> { app.push.sent.lock().unwrap().iter().filter(|p| p["room"] == ROOM).map(|p| format!("{} — {}", p["title"].as_str().unwrap(), p["body"].as_str().unwrap())).collect() }

/// "Start over" between files. What the bots have handed in, and no answer has yet — they have read that it is in the room —, is of the talk that ends: it stands
/// over the divider, each turn's under a line of its own, of one as well who was deleted this moment; nobody is notified, and in the new talk nobody is given it.
/// What nobody has taken out of a box yet is cut off with the turn it was made in. The files of before are opened as ever, and lie where they lay; the links of the
/// former answers lead where the bots are at home; a file of the new talk goes to the bot as any.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_handed_in_is_of_its_own_talk() {
    let (app, core, dir, w, mut now) = begun().await;
    for i in 0..3 { bots_with(&app, i, "place", json!("app")); }
    w.send("aaaaaaaaaaaaaaa1", b"of before").await;
    w.say("m1", "Sort these out", &[("aaaaaaaaaaaaaaa1", "payouts.csv")], &[P, S]).await;
    goes_on(&app, &core, &mut now).await;
    let was = [P, S].map(|b| chat(&app, ROOM, b));
    for (c, name, b) in [(&was[0], "result.csv", b"all of it"), (&was[1], "check.md", b"hers all.")] { hands(&core, c, "r-1", "Here", &[(name, b)]); }
    looked(&app, &core).await;
    assert_eq!((was.each_ref().map(|c| answered(&core, c, "r-1")), has(&app)), ([SENT, SENT].map(str::to_string), (vec!["payouts.csv".to_string()], 2)));
    hands(&core, &was[0], "r-2", "And more", &[("draft.csv", b"half of it")]);
    roomrun::bot_gone(&app, &crate::bots::one(&app, S).unwrap(), now);
    app.store.put_kv("bots", &json!(app.store.get_kv("bots").unwrap().unwrap().as_array().unwrap().iter().filter(|b| b["id"] != S).collect::<Vec<_>>())).unwrap();
    app.push.sent.lock().unwrap().clear();
    anew(&app, now);
    let feed = ["me: Sort these out", "S[gone]", "P(late): ", "S(late): ", "[anew]"].map(str::to_string);
    let l = w.lines().await;
    assert_eq!((told(&app, ROOM)[4..].to_vec(), under(&l[6]), under(&l[7]), l[6]["request"] == l[4]["request"]), (feed.to_vec(), vec!["result.csv".to_string()], vec!["check.md".to_string()], true));
    run(&app, &core, &mut now, 3).await;
    for _ in 0..2 { looked(&app, &core).await; }
    run(&app, &core, &mut now, 2).await;
    assert_eq!((told(&app, ROOM)[4..].to_vec(), told_of(&app), has(&app)), (feed.to_vec(), vec![], (["payouts.csv", "result.csv", "check.md"].map(str::to_string).to_vec(), 0)), "nothing of it comes behind the divider");
    assert_eq!(body(&app).await["members"][0]["dir"], "/home/coder/app", "he has no chat here now, and his links lead there all the same");
    // the talk that begins
    w.send("aaaaaaaaaaaaaaa2", b"of now").await;
    w.say("m2", "And now this", &[("aaaaaaaaaaaaaaa2", "payouts.csv")], &[]).await;
    goes_on(&app, &core, &mut now).await;
    let t = words(&app, &core, ROOM, P);
    assert!(chat(&app, ROOM, P) != was[0] && t.contains(&format!("The owner has begun this room anew: what was said here before is not given to you. If he refers to it, ask him.\nFiles sent here before the room was begun anew lie in {}/agentverse-files/{ROOM}, ", super::files::DIR)) && !t.contains("file of") && !t.contains("Said since") && t.contains(&format!("copied for you:\n  {} (1 KB)\nWhat is", at(10, "payouts.csv"))), "{t}");
    assert_eq!([5, 10].map(|n| core.read(&at(n, "payouts.csv")).unwrap()), [b"of before".to_vec(), b"of now".to_vec()], "the copy of before lies where it lay");
    for (k, want) in [(4, &b"of before"[..]), (6, b"all of it"), (7, b"hers all."), (9, b"of now")] { let l = w.lines().await[k].clone(); let (code, _, b) = w.raw(&format!("GET /rooms/{ROOM}/files/{}", l["files"][0]["file"].as_str().unwrap()), "").await; assert_eq!((code, b.as_slice()), (200, want), "{l}"); }
    let _ = std::fs::remove_dir_all(dir);
}

/// Files, and who comes and goes. One who has just come has them all: those of the lines he reads, and those of the message to him. Taken out while his are
/// being copied he is given nothing, the copying ends, and nobody is told; back again he has that message with its file. "Start over" while they are being
/// copied: the same, and in the new talk no word of them — the owner has them in the feed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_and_who_comes_and_goes() {
    let (app, core, dir) = rig().await;
    let (w, mut now) = (Web::of(&app).await, wall());
    out(&app, L, now);
    for (id, b) in [("aaaaaaaaaaaaaaa1", &b"for everybody"[..]), ("aaaaaaaaaaaaaaa2", b"for her"), ("aaaaaaaaaaaaaaa3", b"slow"), ("aaaaaaaaaaaaaaa4", b"of before")] { w.send(id, b).await; }
    w.say("m1", "Here is the contract", &[("aaaaaaaaaaaaaaa1", "contract.pdf")], &[]).await;
    goes_on(&app, &core, &mut now).await;
    core.end(&chat(&app, ROOM, P), "answered", "I have read it.");
    run(&app, &core, &mut now, 2).await;
    edit(&app, Change { add: Some(L.into()), ..Default::default() }, now);
    w.say("m2", "Lira, rewrite it", &[("aaaaaaaaaaaaaaa2", "text.md")], &[L]).await;
    goes_on(&app, &core, &mut now).await;
    let t = words(&app, &core, ROOM, L);
    assert!(at_work(&app, &core, ROOM) == [L] && t.contains("The owner has added you to this room. What has been said here, data indented") && t.contains(&format!("  [2] Owner: Here is the contract\n  file of [2]: {} (1 KB)\n", home(2, "contract.pdf"))) && t.contains(&format!("Files of the owner's message below, copied for you:\n  {} (1 KB)\n", home(5, "text.md"))), "{t}");
    core.end(&chat(&app, ROOM, L), "answered", "Rewritten.");
    run(&app, &core, &mut now, 2).await;
    // taken out while hers is being copied
    app.push.sent.lock().unwrap().clear();
    let given = core.log("inbox ");
    core.wrong("%2F7%2F", Fault::Hold);
    w.say("m3", "Lira, and this", &[("aaaaaaaaaaaaaaa3", "changes.md")], &[L]).await;
    run(&app, &core, &mut now, 1).await;
    assert_eq!((page(&app, ROOM).await.2, laying(&app, WS)), (vec!["L waits files".to_string()], true));
    // (called off before that request was made, the next one for this message would be held, and by nobody let go)
    let held = || core.on.lock().unwrap().is_none();
    until("the request that is held", held).await;
    out(&app, L, now);
    until("the end of the copying nobody needs", || !laying(&app, WS)).await;
    run(&app, &core, &mut now, 3).await;
    assert_eq!((core.lies("/7/"), core.log("inbox "), state(&app, ROOM).0, told_of(&app), told(&app, ROOM).pop().unwrap()), (vec![], given, State::Over, vec![], "L[out]".to_string()));
    back(&app, &core, L, false, &mut now).await;
    say(&app, ROOM, "m4", "Lira, are you here?", &[L], now).unwrap();
    goes_on(&app, &core, &mut now).await;
    let t = words(&app, &core, ROOM, L);
    assert!(t.contains("You were out of this room for a while") && t.contains(&format!("  [7] Owner to Lira: Lira, and this\n  file of [7]: {} (1 KB)\n", home(7, "changes.md"))) && !t.contains("file of [5]") && !t.contains("broken off"), "{t}");
    assert_eq!(core.read(&home(7, "changes.md")).unwrap(), b"slow");
    core.end(&chat(&app, ROOM, L), "answered", "Here I am.");
    run(&app, &core, &mut now, 2).await;
    // the talk begins anew while his are being copied
    let (n, given) = (room(&app).n + 1, core.log("inbox "));
    core.wrong(&format!("%2F{n}%2F"), Fault::Hold);
    w.say("m5", "Pilot, here is the plan", &[("aaaaaaaaaaaaaaa4", "plan.md")], &[P]).await;
    run(&app, &core, &mut now, 1).await;
    assert!(laying(&app, WS));
    until("the request that is held", held).await;
    anew(&app, now);
    until("the end of the copying nobody needs", || !laying(&app, WS)).await;
    run(&app, &core, &mut now, 3).await;
    assert_eq!((core.lies(&format!("/{n}/")), core.log("inbox "), turns(&app, ROOM).iter().all(|t| t.is == Is::Done)), (vec![], given, true));
    say(&app, ROOM, "m6", "What do we have?", &[], now).unwrap();
    goes_on(&app, &core, &mut now).await;
    let t = words(&app, &core, ROOM, P);
    assert!(t.contains("The owner has begun this room anew") && !t.contains("plan.md") && !t.contains("file of"), "{t}");
    assert_eq!(w.raw(&format!("GET /rooms/{ROOM}/files/aaaaaaaaaaaaaaa4"), "").await.2, b"of before");
    let _ = std::fs::remove_dir_all(dir);
}

/// A run of the schedule that brings a file. A file is something to say: who hands one in and says NO_REPLY has not kept silent, the run has its answer, and the
/// notification names the file; a bot's own job the same. One that comes when the run is over, and grey already, is told as a late answer: the history says that
/// there is one, the grey line stays, and the next quiet run is no more folded over it. Of one who is taken out in the middle nothing comes: not what he had handed
/// in, not what lay in his box when he was brought back before anybody had looked into it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_that_brings_a_file() {
    let (app, core, dir) = rig().await;
    let (w, mut now) = (Web::of(&app).await, begin());
    let id = every(&app, "r1", "What is new?", json!("all")).await;
    comes(&app, &core, &mut now).await;
    assert!(words(&app, &core, ROOM, P).contains("here it is allowed"));
    hands(&core, &chat(&app, ROOM, P), "r-1", "Digest", &[("digest.csv", b"1;2")]);
    looked(&app, &core).await;
    all_end(&app, &core, &mut now, "NO_REPLY").await;
    assert_eq!((went(&app, id).await, told(&app, ROOM), under(&w.lines().await[1]), grey(&app).1), (vec!["answered".to_string()], ["me: What is new?", "P: ", "S[quiet]", "L[quiet]"].map(str::to_string).to_vec(), vec!["digest.csv".to_string()], vec![]));
    assert_eq!(told_of(&app), ["Release 1.4: the answer is ready — Pilot: file digest.csv"]);
    // a quiet one, and what a worker of hers has made since
    app.push.sent.lock().unwrap().clear();
    comes(&app, &core, &mut now).await;
    all_end(&app, &core, &mut now, "NO_REPLY").await;
    let (_, first) = grey(&app);
    assert_eq!((first.len(), first[0].1, told_of(&app).len()), (1, 1, 0));
    let s = chat(&app, ROOM, S);
    core.alone(&s);
    hands(&core, &s, "r-2", "The result for the month", &[("result.csv", b"3;4")]);
    looked(&app, &core).await;
    core.end(&s, "answered", "NO_REPLY");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((went(&app, id).await[0].as_str(), grey(&app).1, told(&app, ROOM).pop().unwrap(), told_of(&app)), ("answered", first.clone(), "S(late): The result for the month".to_string(), vec!["Release 1.4: Sova answers — The result for the month".to_string()]));
    comes(&app, &core, &mut now).await;
    all_end(&app, &core, &mut now, "NO_REPLY").await;
    assert_eq!((went(&app, id).await[0].as_str(), grey(&app).1.iter().map(|g| g.1).collect::<Vec<_>>()), ("quiet", vec![1, 1]), "her file stands between them");
    // taken out in the middle: with a file that nobody has shown yet, and one that lies in her box when she is back
    app.push.sent.lock().unwrap().clear();
    let (files, n) = (has(&app), feed(&app, ROOM).len());
    comes(&app, &core, &mut now).await;
    assert_eq!(at_work(&app, &core, ROOM), [P, S]);
    hands(&core, &s, "r-3", "Here", &[("mystery.csv", b"5;6")]);
    looked(&app, &core).await;
    assert_eq!((answered(&core, &s, "r-3"), has(&app).1), (SENT.to_string(), 1));
    hands(&core, &s, "r-4", "And more", &[("second.csv", b"7;8")]);
    out(&app, S, now);
    edit(&app, Change { add: Some(S.into()), ..Default::default() }, now);
    // (the box is looked into before her ■ is carried out; then the ■ before the box)
    looked(&app, &core).await;
    let no = format!("refused: {OUT}");
    assert_eq!((answered(&core, &s, "r-4"), room(&app).member(S).unwrap().stop_at.is_some(), has(&app)), (no.clone(), true, (files.0.clone(), 1)));
    hands(&core, &s, "r-5", "And this", &[("third.csv", b"9")]);
    run(&app, &core, &mut now, 2).await;
    looked(&app, &core).await;
    assert_eq!((answered(&core, &s, "r-5"), room(&app).member(S).unwrap().stop_at, has(&app)), (no, None, files.clone()), "of a turn she was cut off from");
    all_end(&app, &core, &mut now, "NO_REPLY").await;
    looked(&app, &core).await;
    // (the others had nothing to say: this run is one with the quiet one right above it)
    assert_eq!((went(&app, id).await[0].as_str(), told(&app, ROOM)[n..].to_vec(), has(&app), told_of(&app), grey(&app).1.last().unwrap().1), ("quiet", ["S[out]", "S[joined]"].map(str::to_string).to_vec(), files, vec![], 2), "{:?}", told(&app, ROOM));
    // … by a job of his own
    put(&app, &format!("UPDATE bot_jobs SET enabled = 0 WHERE id = {id}"));
    let own = his(&app, S, None, now);
    comes(&app, &core, &mut now).await;
    hands(&core, &s, "r-6", "The queue", &[("queue.csv", b"9")]);
    looked(&app, &core).await;
    all_end(&app, &core, &mut now, "NO_REPLY").await;
    assert_eq!((went(&app, own).await, told(&app, ROOM)[n + 2..].to_vec(), told_of(&app)), (vec!["answered".to_string()], ["S(by schedule): A check of the queue", "S: "].map(str::to_string).to_vec(), vec!["Release 1.4: the answer is ready — Sova: file queue.csv".to_string()]));
    // (woken by a command she had left running while she was out, she has no turn to be cut off from: what she hands in then, and is looked at once she is back and before her ■ is carried out, comes into no feed either)
    let (all, lines) = (has(&app), feed(&app, ROOM).len());
    out(&app, S, now);
    core.alone(&s);
    hands(&core, &s, "r-9", "While I was away", &[("late.csv", b"0")]);
    edit(&app, Change { add: Some(S.into()), ..Default::default() }, now);
    looked(&app, &core).await;
    assert_eq!((answered(&core, &s, "r-9"), room(&app).member(S).unwrap().stop_at.is_some(), has(&app), feed(&app, ROOM).len()), (format!("refused: {OUT}"), true, all, lines + 2));
    core.end(&s, "answered", "Done.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((room(&app).member(S).unwrap().stop_at, feed(&app, ROOM).len()), (None, lines + 2), "nor what she has said");
    // (a box nobody can clear, and one that does not read for a moment: she is not held by the one, and waits for the other)
    for (k, stuck) in [(7, true), (8, false)] {
        hands(&core, &s, &format!("r-{k}"), "More", &[("more.csv", b"0")]);
        out(&app, S, now);
        edit(&app, Change { add: Some(S.into()), ..Default::default() }, now);
        core.stuck.store(stuck, SeqCst);
        if !stuck { core.wrong("fs?path=%7E%2F.cloudos%2Foutbox", Fault::DeafBefore); }
        run(&app, &core, &mut now, 1).await;
        assert_eq!((room(&app).member(S).unwrap().stop_at.is_some(), core.on.lock().unwrap().is_none()), (!stuck, true), "{k}");
        run(&app, &core, &mut now, 2).await;
        assert_eq!(room(&app).member(S).unwrap().stop_at, None, "{k}");
        core.stuck.store(false, SeqCst);
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A room full of old files while a run is due. Whom it asks has read none of them: he waits while they are copied — the next quarter waits for him —, and has the
/// last forty lines with every file of theirs; those the owner deletes in the middle are named as deleted, and hold nobody. The store is full: what he hands in is
/// refused in words, he says so, and the run has its answer; the owner lets the old ones go, and the next run brings the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_room_full_of_old_files_and_a_run_that_is_due() {
    let (app, core, dir) = rig().await;
    let (w, mut now, mb) = (Web::of(&app).await, begin(), 1024 * 1024i64);
    std::fs::create_dir_all(app.data.join("files")).unwrap();
    for k in 1..=44i64 {
        let file = format!("old-old-old-old-{k}");
        std::fs::write(uploads::path(&app, &file), format!("file {k}")).unwrap();
        app.store.tx(|c| { let n = rooms::add(c, ROOM, &Line { kind: "answer".into(), bot: P.into(), text: format!("Line {k}."), data: json!({ "asks": [], "for": [] }), at: now, ..Default::default() })?; crate::roomfiles::taken(c, ROOM, n, &[NewFile { file, name: format!("{k}.csv"), mime: "text/csv".into(), size: 8 }], wall() - if k % 2 == 0 { 9 * DAY } else { 0 }) }).unwrap();
    }
    let id = every(&app, "r1", "What is in the files?", json!([S])).await;
    core.wrong("%2F20%2F", Fault::Hold);
    comes(&app, &core, &mut now).await;
    assert_eq!((page(&app, ROOM).await.2, laying(&app, WS)), (vec!["S waits files".to_string()], true));
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    assert_eq!((went(&app, id).await, list(&app).await["jobs"][0]["waits"]["why"].as_str()), (vec!["going".to_string()], Some("busy")));
    assert_eq!(w.ask("POST /uploads/free", "{\"days\":7}").await.1["files"], 22);
    core.go.notify_one();
    goes_on(&app, &core, &mut now).await;
    let t = words(&app, &core, ROOM, S);
    let files: Vec<&str> = t.lines().filter(|l| l.starts_with("  file of [")).collect();
    // (the run's own line is the last of the forty-five; hers begins behind the fifth)
    assert!(at_work(&app, &core, ROOM) == [S] && t.contains("(4 older left out)") && files.len() == 40, "{} {t}", files.len());
    for (k, l) in (5..=44).zip(files) { assert_eq!(l, if k % 2 == 0 { format!("  file of [{k}]: {k}.csv (1 KB) is not here: the owner has deleted it.") } else { format!("  file of [{k}]: {} (1 KB)", home(k, &format!("{k}.csv"))) }); }
    assert_eq!(core.lies("/21/"), [home(21, "21.csv")]);
    // the store is full, by what lies in another room
    make(&app, "rm_other", &[P, L]);
    let fills = |days: i64| { std::fs::File::create(uploads::path(&app, "fullfullfullfull")).unwrap().set_len(4_096 * mb as u64).unwrap(); app.store.tx(|c| Ok(c.execute("INSERT INTO room_files (file, room, n, name, size, at) VALUES ('fullfullfullfull', 'rm_other', 1, 'recording.mov', ?1, ?2)", rusqlite::params![4_096 * mb, wall() - days * DAY])?)).unwrap(); };
    fills(9);
    let s = chat(&app, ROOM, S);
    hands(&core, &s, "r-1", "Digest", &[("digest.csv", b"1;2")]);
    looked(&app, &core).await;
    assert_eq!(answered(&core, &s, "r-1"), "refused: The 4 GB kept for the files of all rooms are used up");
    core.end(&s, "answered", "The digest is ready, but the file did not fit: there is no space left.");
    run(&app, &core, &mut now, 2).await;
    assert_eq!((went(&app, id).await[0].as_str(), told(&app, ROOM).pop().unwrap(), has(&app).1), ("answered", "S: The digest is ready, but the file did not fit: there is no space left.".to_string(), 0));
    let b = b"what the owner sends";
    assert_eq!(w.no(&format!("PUT /uploads/bbbbbbbbbbbbbbbb?at=0&size={}", b.len()), b.to_vec()).await, "409 full");
    assert_eq!(w.ask("POST /uploads/free", "{\"days\":7}").await.1["files"], 1);
    w.send("bbbbbbbbbbbbbbbb", b).await;
    // (what had waited for him goes now, or the next quarter does)
    comes(&app, &core, &mut now).await;
    assert_eq!(at_work(&app, &core, ROOM), [S]);
    hands(&core, &s, "r-2", "Digest", &[("digest.csv", b"1;2")]);
    looked(&app, &core).await;
    all_end(&app, &core, &mut now, "NO_REPLY").await;
    assert_eq!((went(&app, id).await[0].as_str(), under(w.lines().await.last().unwrap()), grey(&app).1), ("answered", vec!["digest.csv".to_string()], vec![]));
    let _ = std::fs::remove_dir_all(dir);
}

/// "Delete the room" while everything of it is there: a schedule of the owner's and a bot's own, files of his, one a bot has handed in and nobody has seen, a bot
/// at work with a worker, another one whose files are being copied. All of it goes at once; the chats and the copies when the workspace runs; no quarter of an
/// hour comes to it any more, and nobody is told of anything. A workspace that is deleted takes along what was to go there: nobody asks for it, and nobody looks
/// at it every two seconds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deleted_room_takes_all_of_it_along() {
    for lost in [false, true] {
        let (app, core, dir, w, mut now) = begun().await;
        // (the clock of the scene is that of the schedules)
        now = now.max(begin());
        every(&app, "r1", "Digest", json!("lead")).await;
        his(&app, S, None, now);
        comes(&app, &core, &mut now).await;
        for (id, b) in [("aaaaaaaaaaaaaaa1", &b"a contract"[..]), ("aaaaaaaaaaaaaaa2", b"on its way"), ("aaaaaaaaaaaaaaa3", b"not named by a message yet")] { w.send(id, b).await; }
        for _ in 0..3 { for b in at_work(&app, &core, ROOM) { core.end(&chat(&app, ROOM, &b), "answered", "Got it."); } run(&app, &core, &mut now, 1).await; }
        let n = room(&app).n + 1;
        w.say("m1", "Here is the contract", &[("aaaaaaaaaaaaaaa1", "contract.pdf")], &[P]).await;
        goes_on(&app, &core, &mut now).await;
        let p = chat(&app, ROOM, P);
        hands(&core, &p, "r-1", "Here", &[("result.csv", b"1;2")]);
        looked(&app, &core).await;
        core.worker(P, &p);
        core.wrong(&format!("%2F{}%2F", n + 1), Fault::Hold);
        w.say("m2", "Sova, and this", &[("aaaaaaaaaaaaaaa2", "plan.md")], &[S]).await;
        run(&app, &core, &mut now, 1).await;
        assert!(laying(&app, WS) && has(&app).1 == 1 && core.lies("contract.pdf").len() == 1 && count(&app, "SELECT COUNT(*) FROM bot_jobs") == 2);
        app.push.sent.lock().unwrap().clear();
        if lost { core.stopped.store(true, SeqCst); core.show(&app); }
        let gone = [P, S, L].map(|b| chat(&app, ROOM, b));
        assert!(roomrun::remove(&app, ROOM, now).unwrap());
        let left = |app: &App| ["bot_jobs", "bot_job_runs", "room_files", "room_feed", "room_requests", "room_turns", "room_members"].map(|t| count(app, &format!("SELECT COUNT(*) FROM {t}")));
        assert_eq!((left(&app), std::fs::read_dir(app.data.join("files")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>()), ([0; 7], vec!["aaaaaaaaaaaaaaa3".to_string()]), "at once");
        until("the end of the copying nobody needs", || !laying(&app, WS)).await;
        let owed = || count(&app, "SELECT COUNT(*) FROM room_gone") + count(&app, "SELECT COUNT(*) FROM room_litter");
        if lost {
            run(&app, &core, &mut now, 2).await;
            assert_eq!(owed(), 4, "they wait for the workspace");
            core.lost_ws.store(true, SeqCst);
        }
        for _ in 0..3 { now = quarter(now) + 1_000; tick(&app, now).await; run(&app, &core, &mut now, 8).await; }
        looked(&app, &core).await;
        assert_eq!((owed(), left(&app), told_of(&app).len()), (0, [0; 7], 0), "{lost}");
        if !lost { assert_eq!((core.lies(ROOM), gone.iter().filter(|c| core.chats.lock().unwrap().contains_key(*c)).count()), (vec![], 0)); }
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// What bot S had left at work for chat `s` is done — a worker of hers, or a command —, and her chat begins a turn for that by itself: she hands in `file` with a line about it, and says `word`.
async fn she_is_done(app: &Arc<App>, core: &Core, now: &mut i64, s: &str, worker: bool, file: &str, word: &str) {
    if worker { for c in core.chats.lock().unwrap().values_mut() { if c.made["bot"]["kind"] == "worker" { c.status = "exited".into(); } } core.alone(s); } else { core.reports(s); }
    core.show(app);
    hands(core, s, "r-late", "Report for the year", &[(file, b"1;2")]);
    looked(app, core).await;
    assert_eq!(answered(core, s, "r-late"), SENT);
    core.end(s, "answered", word);
    run(app, core, now, 4).await;
}
/// What he waits for comes past the schedule. He has asked her for a file; she has given that to a worker, or left a command running, and says that it will come.
/// Her own job goes by twice meanwhile — with nothing to say or with a word, its end told to nobody or as any —, and then the work is done: the file and her word
/// are an answer to HIS question, which stands over each, both are told, and the runs stay as they had ended. What a run has left at work itself is that run's,
/// whatever he had asked her by hand before: the history says that it has an answer, and leads to it; of a job whose end is told to nobody nobody hears.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_he_waits_for_comes_past_the_schedule() {
    const ASKED: &str = "Sova, put together the report for the year as a file";
    for (none, worker, word) in [(true, true, "NO_REPLY"), (false, true, "NO_REPLY"), (true, false, "NO_REPLY"), (true, true, "Two are standing."), (true, false, "Two are standing.")] {
        let (app, core, dir) = rig().await;
        let (at, mut now) = (format!("told to nobody: {none}, a worker: {worker}, {word}"), begin());
        say(&app, ROOM, "o0", ASKED, &[S], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        let s = chat(&app, ROOM, S);
        if worker { core.worker(S, &s); core.end(&s, "answered", "Given to a worker, I will send the file here."); } else { core.leaves(&s, "Putting it together, I will send the file here."); }
        run(&app, &core, &mut now, 2).await;
        let own = his(&app, S, None, now);
        if none { put(&app, &format!("UPDATE bot_jobs SET result_to = 'none' WHERE id = {own}")); }
        for _ in 0..2 { comes(&app, &core, &mut now).await; all_end(&app, &core, &mut now, word).await; }
        let (ended, n) = (went(&app, own).await, feed(&app, ROOM).len());
        assert_eq!(ended, [if word == "NO_REPLY" { "quiet" } else { "answered" }; 2], "{at}");
        app.push.sent.lock().unwrap().clear();
        she_is_done(&app, &core, &mut now, &s, worker, "report.xlsx", "The report is ready: the file is above.").await;
        let l = feed(&app, ROOM)[n..].iter().map(|l| (l.text.clone(), l.request, l.data["for"][0]["text"].as_str().unwrap_or("").to_string())).collect::<Vec<_>>();
        assert_eq!(l, ["Report for the year", "The report is ready: the file is above."].map(|t| (t.to_string(), 1, ASKED.to_string())), "{at}");
        assert_eq!((told_of(&app), went(&app, own).await), (["Report for the year", "The report is ready: the file is above."].map(|t| format!("Release 1.4: Sova answers — {t}")).to_vec(), ended), "{at}");
        let _ = std::fs::remove_dir_all(dir);
    }
    for none in [false, true] {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        say(&app, ROOM, "o0", "Sova, are you here?", &[S], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        all_end(&app, &core, &mut now, "Here I am.").await;
        let own = his(&app, S, None, now);
        if none { put(&app, &format!("UPDATE bot_jobs SET result_to = 'none' WHERE id = {own}")); }
        comes(&app, &core, &mut now).await;
        let s = chat(&app, ROOM, S);
        core.worker(S, &s);
        all_end(&app, &core, &mut now, "NO_REPLY").await;
        assert_eq!((went(&app, own).await, grey(&app).1), (vec!["quiet".to_string()], vec![(3, 1)]));
        app.push.sent.lock().unwrap().clear();
        she_is_done(&app, &core, &mut now, &s, true, "queue.csv", "The queue is sorted out.").await;
        let l = feed(&app, ROOM).pop().unwrap();
        assert_eq!((l.text.as_str(), l.request, &l.data["for"], told_of(&app).len()), ("The queue is sorted out.", 2, &json!([]), if none { 0 } else { 2 }), "told to nobody: {none}");
        assert_eq!((went(&app, own).await, runs(&app, own).await[0]["line"].as_i64(), grey(&app).1), (vec!["answered".to_string()], Some(l.n - 1), vec![(3, 1)]), "it leads to the file, not to the grey line that says there was nothing");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// She has handed a file in and read that it is in the room; then the budget of her chat is used up, or he pauses her, and the run is taken back, so that the room is free. It has its answer all the same: its line stays, the history says so and leads to it, and the one notification names the file. With nothing handed in it is skipped, as ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_taken_back_behind_a_file() {
    for (word, why) in [("budget", "you"), ("pause", "paused")] { for file in [true, false] {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        let own = his(&app, S, None, now);
        comes(&app, &core, &mut now).await;
        let c = chat(&app, ROOM, S);
        if file { hands(&core, &c, "r-1", "The queue", &[("queue.csv", b"1;2")]); looked(&app, &core).await; assert_eq!(answered(&core, &c, "r-1"), SENT); }
        core.set(&c, |c| { c.status = "idle".into(); c.extra = json!({ "waits_for": word }); });
        for _ in 0..12 { now += 15_000; tick(&app, now).await; run(&app, &core, &mut now, 1).await; }
        let (l, r) = (told(&app, ROOM), runs(&app, own).await);
        if file { assert_eq!((l, went(&app, own).await, r[0]["line"].as_i64(), told_of(&app), has(&app)), (["S(by schedule): A check of the queue", "S(late): "].map(str::to_string).to_vec(), vec!["answered".to_string()], Some(1), vec!["Release 1.4: Sova answers — file queue.csv".to_string()], (vec!["queue.csv".to_string()], 0)), "{word}"); }
        else { assert_eq!((l.len(), went(&app, own).await, told_of(&app).len()), (0, vec![format!("skipped {why}")], (word == "budget") as usize), "{word}"); }
        let _ = std::fs::remove_dir_all(dir);
    } }
}

/// A run is told of once, by its end, whatever he hands in while it goes: a table with a page about it, a page alone. Each stands in the feed at once as an answer
/// of his — not as a late one, over the answer of a turn that goes on —, and with NO_REPLY behind them the last of them is what the notification says. A schedule
/// asks for a file every time, day and night: the limit of a day for the channels does not hold it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_is_told_of_once_and_may_bring_a_file_every_time() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let id = every(&app, "r1", "Send the export as a file", json!("lead")).await;
    for (k, end) in ["The export is in the file.", "NO_REPLY"].into_iter().enumerate() {
        app.push.sent.lock().unwrap().clear();
        let n = feed(&app, ROOM).len();
        comes(&app, &core, &mut now).await;
        let c = chat(&app, ROOM, P);
        for (r, text, files) in [("a", "# Export\n\nLine one.\nLine two.", &[("export.csv", &b"1;2"[..])][..]), ("b", "# What has changed\n\nNothing.", &[])] { hands(&core, &c, &format!("r-{k}{r}"), text, files); }
        looked(&app, &core).await;
        assert_eq!((told(&app, ROOM)[n + 1..].to_vec(), told_of(&app).len()), (["P: # Export\n\nLine one.\nLine two.", "P: # What has changed\n\nNothing."].map(str::to_string).to_vec(), 0), "{end}: he is at work still");
        all_end(&app, &core, &mut now, end).await;
        run(&app, &core, &mut now, 2).await;
        assert_eq!((went(&app, id).await[0].as_str(), told_of(&app), grey(&app).1.len()), ("answered", vec![format!("Release 1.4: the answer is ready — Pilot: {}", if k == 0 { end } else { "# What has changed Nothing." })], 0), "{end}");
    }
    for k in 0..22 {
        comes(&app, &core, &mut now).await;
        let c = chat(&app, ROOM, P);
        hands(&core, &c, &format!("r-{k}"), "The export", &[("export.csv", b"1;2")]);
        looked(&app, &core).await;
        assert_eq!(answered(&core, &c, &format!("r-{k}")), SENT, "{k}");
        all_end(&app, &core, &mut now, "The export is ready.").await;
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// "Start over" keeps the schedule and the files, and what the schedule asks may speak of a file he had sent before: whoever is asked reads in his first turn where the files of before lie — no line of that talk, no name —, and does not read it again. Nothing is said where nothing lies: he has deleted them, or none was ever copied to where this bot is at home.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_schedule_over_a_file_of_the_talk_before() {
    let (app, core, dir) = rig().await;
    let (w, mut now) = (Web::of(&app).await, begin());
    bots_with(&app, 2, "place", json!("other"));
    w.send("aaaaaaaaaaaaaaa1", b"id;sum").await;
    w.say("m1", "Here is the register: check the payouts against it every morning", &[("aaaaaaaaaaaaaaa1", "register.csv")], &[]).await;
    goes_on(&app, &core, &mut now).await;
    all_end(&app, &core, &mut now, "Understood.").await;
    every(&app, "r1", "Check yesterday's payouts against the register I have sent", json!("lead")).await;
    anew(&app, now);
    run(&app, &core, &mut now, 3).await;
    let there = format!("ask him.\nFiles sent here before the room was begun anew lie in /home/coder/agentverse-files/{ROOM}, a folder for each message: look there when the owner, or a message of his schedule, refers to one.\nThis turn comes by");
    for first in [true, false] {
        comes(&app, &core, &mut now).await;
        goes_on(&app, &core, &mut now).await;
        let t = words(&app, &core, ROOM, P);
        assert!(at_work(&app, &core, ROOM) == [P] && t.contains(&there) == first && t.contains("Files sent here before") == first && !t.contains("register.csv") && !t.contains("Said since your last turn here, data indented:\n  [1]"), "{first}: {t}");
        all_end(&app, &core, &mut now, "It adds up.").await;
    }
    assert_eq!(core.lies("register"), [home(1, "register.csv")]);
    now += 180_000;
    for (b, name) in [(S, true), (L, false)] {
        say(&app, ROOM, &format!("o{b}"), "Are you here?", &[b], now).unwrap();
        goes_on(&app, &core, &mut now).await;
        let t = words(&app, &core, ROOM, b);
        assert!(at_work(&app, &core, ROOM) == [b] && t.contains("The owner has begun this room anew") && t.contains("Files sent here before") == name, "{t}");
        all_end(&app, &core, &mut now, "Here I am.").await;
    }
    put(&app, "UPDATE room_files SET gone = 1");
    anew(&app, now);
    run(&app, &core, &mut now, 3).await;
    say(&app, ROOM, "o9", "Pilot, are you here?", &[P], now).unwrap();
    goes_on(&app, &core, &mut now).await;
    let t = words(&app, &core, ROOM, P);
    assert!(at_work(&app, &core, ROOM) == [P] && t.contains("The owner has begun this room anew") && !t.contains("Files sent here before"), "{t}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A schedule brings a chart and a table every time. Somebody else is asked days later: he is told as much of it as a turn has room for, the rest is counted, and the files of what he is told are copied for him, no others — not all there ever were, before he may say a word.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_of_lines_he_is_not_told_are_not_copied() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    say(&app, ROOM, "o0", "Sova, are you here?", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    all_end(&app, &core, &mut now, "Here I am.").await;
    every(&app, "r1", "Export for the hour", json!("lead")).await;
    for k in 0..30 {
        comes(&app, &core, &mut now).await;
        hands(&core, &chat(&app, ROOM, P), &format!("r-{k}"), "Here", &[("chart.png", PNG), ("export.csv", format!("{k};").as_bytes())]);
        looked(&app, &core).await;
        all_end(&app, &core, &mut now, &format!("Done {k}. {}", "Details of the export, lines and sums. ".repeat(40))).await;
    }
    let wrote = core.wrote.lock().unwrap().len();
    now += 180_000;
    say(&app, ROOM, "o1", "Sova, are you still here?", &[S], now).unwrap();
    goes_on(&app, &core, &mut now).await;
    let t = words(&app, &core, ROOM, S);
    let count = |start: &str| t.lines().filter(|l| l.starts_with(start)).count();
    let (files, lines) = (count("  file of ["), count("  ["));
    let older: usize = t.split_once(" older left out)").and_then(|x| x.0.rsplit_once('(')).unwrap_or_else(|| panic!("{t}")).1.parse().unwrap();
    // (hers and the owner's to her are no news)
    assert!(at_work(&app, &core, ROOM) == [S] && lines + older == 60 && t.contains("Done 29.") && t.contains("What is in a file"), "{lines} told, {older} older: {t}");
    assert!((16..40).contains(&files) && core.wrote.lock().unwrap().len() - wrote == files + 1, "{files} told, {} written: with the one that hides the folder from git", core.wrote.lock().unwrap().len() - wrote);
    let _ = std::fs::remove_dir_all(dir);
}

/// She was taken out in the middle of her turn, by mistake, and is back. Her tool had told her that the file is in the room, and it is not, nor is what she said last: she reads so with her next turn, once, and may do it again. A report with more words than a line stood in the feed at once: it is named as what is here, and is not made twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_she_was_cut_off_from_is_taken_back() {
    const WAS: &str = "Your last turn here was broken off when the owner took you out";
    for long in [false, true] {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        // (one who is cut off from her very first turn here has read nothing: she comes as one who was added)
        if long { say(&app, ROOM, "o", "Sova, are you here?", &[S], now).unwrap(); run(&app, &core, &mut now, 1).await; all_end(&app, &core, &mut now, "Here I am.").await; }
        say(&app, ROOM, "o0", "Sova, send the digest as a file", &[S], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        let c = chat(&app, ROOM, S);
        hands(&core, &c, "r-1", "Digest", &[("digest.csv", b"1;2")]);
        if long { hands(&core, &c, "r-2", "# Review\n\nTwo have been standing for over an hour.", &[("review.md", b"all of it")]); }
        looked(&app, &core).await;
        assert_eq!((answered(&core, &c, "r-1"), has(&app).1), (SENT.to_string(), 1));
        out(&app, S, now);
        back(&app, &core, S, false, &mut now).await;
        say(&app, ROOM, "o1", "Sova, that was a mistake, go on", &[S], now).unwrap();
        goes_on(&app, &core, &mut now).await;
        let (t, sent) = (words(&app, &core, ROOM, S), if long { vec!["review.md".to_string()] } else { vec![] });
        let want = if long { format!("\n{WAS}. Of what you handed in then this stands in the room: \"# Review Two have been standing for over an hour.\". Nothing else does, no file either, whatever send_report has told you: if it is still wanted, do it again.\n") } else { format!("\n{WAS}: nothing you said or handed in then has come into the room, no file either, whatever send_report has told you. If it is still wanted, do it again.\n") };
        assert!(chat(&app, ROOM, S) == c && t.contains(if long { "You were out of this room for a while" } else { "The owner has added you to this room" }) && t.contains(&want), "{t}");
        assert_eq!((has(&app), told(&app, ROOM).iter().filter(|l| l.starts_with("S:")).count()), ((sent, 0), 2 * long as usize));
        all_end(&app, &core, &mut now, "Done.").await;
        say(&app, ROOM, "o2", "And once more", &[S], now).unwrap();
        goes_on(&app, &core, &mut now).await;
        let t = words(&app, &core, ROOM, S);
        assert!(at_work(&app, &core, ROOM) == [S] && !t.contains(WAS), "{t}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
