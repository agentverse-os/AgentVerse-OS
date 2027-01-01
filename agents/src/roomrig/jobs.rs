//! The scenes of "Schedule": what the clock posts into a room (roomjobs.rs). The numbers in brackets are those of the rules each scene
//! holds.
use super::*;
use crate::botjobs::{self, Job};
use crate::roomedit::Change;
use crate::roomjobs as rj;
use crate::roomrules::Is;

pub(super) const Q: i64 = 900_000;
pub(super) const MIN: i64 = 60_000;
pub(super) const HOUR: i64 = 3_600_000;
const DAY: i64 = 86_400_000;
/// The next quarter of an hour after `now`: the rig's owner lives a whole number of hours from UTC.
pub(super) fn quarter(now: i64) -> i64 { (now.div_euclid(Q) + 1) * Q }
fn clock() -> i64 { chrono::Utc::now().timestamp_millis() }
/// When the scenes begin: a minute behind a quarter of an hour, so that none comes while a scene is being laid. (The routes know the clock of the machine alone, which is up to a quarter behind this one.)
pub(super) fn begin() -> i64 { static S: std::sync::OnceLock<i64> = std::sync::OnceLock::new(); *S.get_or_init(|| quarter(clock()) + MIN) }
pub(super) fn put(app: &App, sql: &str) { app.store.tx(|c| Ok(c.execute(sql, [])?)).unwrap(); }
pub(super) fn num(app: &App, sql: &str) -> i64 { app.store.read(|c| Ok(c.query_row(sql, [], |r| r.get::<_, i64>(0))?)).unwrap() }
fn zone(app: &App, z: &str) { app.store.put_kv("settings", &json!({ "timezone": z })).unwrap(); }
/// One tick of the clock at `now`, and what it has to say to the owner.
pub(super) async fn tick(app: &Arc<App>, now: i64) { rj::fire(app, now).await; settled(app).await; }
async fn settled(app: &App) { for _ in 0..5_000 { if app.push.under_way.load(SeqCst) == 0 { return } tokio::time::sleep(std::time::Duration::from_millis(1)).await; } }
pub(super) type Re = Result<Json<Value>, crate::botinbox::Said>;
pub(super) fn of(r: Re) -> Value { match r { Ok(Json(v)) => v, Err(e) => panic!("{} {}", e.0, e.1) } }
pub(super) fn no(r: Re) -> (u16, Value) { match r { Ok(Json(v)) => panic!("{v}"), Err(e) => (e.0.as_u16(), crate::i18n::bare(e.1)) } }
pub(super) async fn new(app: &Arc<App>, b: Value) -> Re { rj::create(Of(app.clone()), Path(ROOM.into()), Ok(Json(b))).await }
pub(super) async fn change(app: &Arc<App>, n: i64, b: Value) -> Re { rj::change(Of(app.clone()), Path((ROOM.into(), n)), Ok(Json(b))).await }
async fn delete(app: &Arc<App>, n: i64) -> Result<StatusCode, crate::botinbox::Said> { rj::remove(Of(app.clone()), Path((ROOM.into(), n))).await }
pub(super) async fn hand(app: &Arc<App>, n: i64, key: &str) -> Re { rj::run(Of(app.clone()), Path((ROOM.into(), n)), Ok(Json(json!({ "key": key })))).await }
pub(super) async fn list(app: &Arc<App>) -> Value { of(rj::list(Of(app.clone()), Path(ROOM.into())).await) }
pub(super) async fn runs(app: &Arc<App>, n: i64) -> Vec<Value> { of(rj::runs(Of(app.clone()), Path((ROOM.into(), n))).await)["runs"].as_array().unwrap().clone() }
/// The history of job `n` in short, the newest first: how each run went, and why not.
pub(super) async fn went(app: &Arc<App>, n: i64) -> Vec<String> { runs(app, n).await.iter().map(|r| format!("{} {}", r["status"].as_str().unwrap(), r["why"].as_str().unwrap()).trim_end().to_string()).collect() }
/// A schedule of the owner's: every quarter of an hour, to `asks`.
pub(super) async fn every(app: &Arc<App>, rid: &str, text: &str, asks: Value) -> i64 {
    let id = of(new(app, json!({ "rid": rid, "text": text, "asks": asks, "schedule": "*/15 * * * *" })).await)["id"].as_i64().unwrap();
    put(app, &format!("UPDATE bot_jobs SET minute = {} WHERE id = {id}", begin() / MIN));
    id
}
/// What bot `b` has set in the room: every quarter of an hour, or once at `at`.
pub(super) fn his(app: &App, b: &str, at: Option<i64>, now: i64) -> i64 {
    let j = Job { id: 0, workspace: WS.into(), bot: b.into(), made_by: "bot".into(), chat: None, name: "A check of the queue".into(), text: "Look at the queue. If it is empty, say nothing".into(), cron: at.is_none().then(|| "*/15 * * * *".into()), at, enabled: true, created_at: now, updated_at: now, last_run: None, last_status: None, last_kind: None, last_at: None,
        minute: Some(now.div_euclid(MIN)), moved: false, retry_at: None, done: false, last_turn: None, last_turn_at: None, last_said: None, result_to: "chat".into(), room: ROOM.into(), asks: json!([b]).to_string(), rid: None };
    app.store.job_insert(&j).unwrap()
}
pub(super) fn job(app: &App, n: i64) -> Option<Job> { app.store.jobs("id = ?1", &[&n]).unwrap().pop() }
/// Everybody who is in a turn ends it with `text`.
pub(super) async fn all_say(app: &Arc<App>, core: &Core, now: &mut i64, text: &str) { for b in at_work(app, core, ROOM) { core.end(&chat(app, ROOM, &b), "answered", text); } run(app, core, now, 2).await; }
pub(super) async fn all_say_but(app: &Arc<App>, core: &Core, now: &mut i64, not: &str, text: &str) { for b in at_work(app, core, ROOM) { if b != not { core.end(&chat(app, ROOM, &b), "answered", text); } } run(app, core, now, 2).await; }
/// The last line of the feed in short; a run of what a bot has set too.
fn end_of(app: &App) -> String { let l = feed(app, ROOM).pop().unwrap(); format!("{} {}: {}", l.kind, match l.bot.as_str() { P => "P", S => "S", L => "L", _ => "" }, if l.kind == "note" { l.data["code"].as_str().unwrap() } else { &l.text }) }
pub(super) fn bots_with(app: &App, i: usize, k: &str, v: Value) { let mut all = app.store.get_kv("bots").unwrap().unwrap(); all[i][k] = v; app.store.put_kv("bots", &all).unwrap(); }
pub(super) fn skips(app: &App) -> Vec<String> { app.push.sent.lock().unwrap().iter().filter(|p| p["tag"] == format!("room-{ROOM}-jobs")).map(|p| p["body"].as_str().unwrap().split_once("”: ").unwrap().1.to_string()).collect() }
/// The numbers of the feed that are hidden, and the grey ones: how many runs each stands for.
pub(super) fn grey(app: &App) -> (Vec<i64>, Vec<(i64, i64)>) { app.store.read(|c| Ok((c.prepare("SELECT n FROM room_feed WHERE hid = 1 ORDER BY n")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?, c.prepare("SELECT n, json_extract(data, '$.quiet.times') FROM room_feed WHERE hid = 0 AND json_extract(data, '$.quiet') IS NOT NULL ORDER BY n")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?))).unwrap() }

/// Setting one (1, 2, 3, 5): the same press is one job; what cannot be one is refused at its field, in words; ten of a room, the bots' and those switched off with them, those that are over not. A change changes what it names; a new time and a
/// switch from off to on count from this minute. One that is deleted is gone, with its history, and a run of it under way goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_schedule_is_set_changed_and_deleted() {
    let (app, core, dir) = rig().await;
    zone(&app, "Europe/Moscow");
    let mut rx = app.hub.frames();
    let b = json!({ "rid": "q2w5e8r1t4y7u0i3o6p9a2s5", "text": " Put together the digest for yesterday:\n what was done ", "asks": "lead", "schedule": "0  9 * * *" });
    let v = of(new(&app, b.clone()).await);
    let id = v["id"].as_i64().unwrap();
    let heard = |rx: &mut tokio::sync::broadcast::Receiver<Value>| std::iter::from_fn(|| rx.try_recv().ok()).filter(|f| f["kind"] == "bot_room" && f["room"] == ROOM).count();
    assert_eq!(heard(&mut rx), 1, "the other devices read it");
    let mut want = json!({ "id": id, "made_by": "owner", "bot": "", "name": "Put together the digest for yesterday:", "text": "Put together the digest for yesterday:\n what was done", "asks": "lead", "schedule": "0 9 * * *", "at": null, "at_local": "", "enabled": true, "done": false, "held": "", "waits": null, "last": null });
    want["next"] = v["next"].clone();
    assert!(v == want && (v["next"].as_i64().unwrap() + 3 * 3600) % 86_400 == 9 * 3600, "{v}");
    assert_eq!((of(new(&app, b).await)["id"].as_i64(), num(&app, "SELECT COUNT(*) FROM bot_jobs")), (Some(id), 1), "the same press");
    let l = list(&app).await;
    assert_eq!((l["jobs"].as_array().unwrap().len(), l["zone"].as_str(), l["zone_set"].as_bool(), l["offsets"][0][1].as_i64(), &l["limits"]), (1, Some("Europe/Moscow"), Some(true), Some(180), &json!({ "jobs": 10, "gap_min": 15, "far_days": 366, "text": 2000 })));
    // each kind of refusal, and its sentence
    let with = |k: &str, x: Value| { let mut b = json!({ "rid": "r-refused", "text": "What is new?", "asks": "all", "schedule": "0 17 * * 5" }); if k == "at" { b["schedule"] = Value::Null; } b[k] = x; b };
    let far = botjobs::local(crate::routines::owner_tz(&app), clock() + 367 * DAY);
    for (k, x, kind, max, words) in [("text", json!("  \n "), "empty", 0, "Write what to ask"), ("text", json!("@Sova, @all"), "empty", 0, "Write what to ask"), ("text", json!("ö".repeat(2_001)), "too_long", 2_000, "Too long: 2,000 characters at most"),
        ("asks", json!([]), "nobody", 0, "Choose who answers"), ("asks", json!(["ffffffffffff"]), "nobody", 0, "Choose who answers"), ("schedule", json!("every day"), "bad_schedule", 0, "The schedule cannot be read: it takes a minute, an hour, a day of the month, a month and a day of the week"),
        ("schedule", json!("0 9 31 2 *"), "never", 0, "None of these months has that day: the message would never go"), ("schedule", json!("*/10 * * * *"), "too_often", 15, "At most once every 15 minutes"), ("at", json!("tomorrow"), "bad_time", 0, "Give a date and a time"),
        ("at", json!("2020-01-01 09:00"), "past", 0, "That time has passed already"), ("at", json!(far), "too_far", 366, "No further than 366 days ahead")] {
        assert_eq!(no(new(&app, with(k, x)).await), (400, json!({ "error": words, "why": "job", "field": k, "kind": kind, "max": max })), "{kind}");
    }
    for (k, x) in [("asks", json!("nobody")), ("asks", json!(["../x"])), ("text", json!(5)), ("rid", json!("")), ("at", json!("2030-01-01 09:00"))] { let mut b = with("rid", json!("r-refused")); b[k] = x; let e = no(new(&app, b).await); assert_eq!((e.0, e.1["why"].as_str()), (400, Some("body")), "{k}"); }
    // ten: one a bot has set, one that is switched off; not one that is over
    his(&app, S, None, clock());
    let gone = his(&app, S, Some(clock() - HOUR), clock());
    put(&app, &format!("UPDATE bot_jobs SET done = 1 WHERE id = {gone}"));
    for k in 0..8 { of(new(&app, json!({ "rid": format!("m{k}"), "text": "one", "asks": [S, S, L], "schedule": "0 9 * * *" })).await); }
    of(change(&app, id, json!({ "enabled": false })).await);
    assert_eq!(no(new(&app, with("rid", json!("m9"))).await), (409, json!({ "error": "The room already has 10 scheduled messages", "why": "jobs", "max": 10 })));
    assert_eq!((of(new(&app, with("rid", json!("m3"))).await)["asks"].clone(), num(&app, "SELECT COUNT(*) FROM bot_jobs WHERE done = 0")), (json!([S, L]), 10));
    assert_eq!(body(&app).await["room"]["jobs"], 9, "those that are switched on");
    put(&app, &format!("DELETE FROM bot_jobs WHERE id != {id}"));
    // the minute: off to on, a new time — from now; the same time given back, a new text — as it was
    put(&app, "UPDATE bot_jobs SET minute = 5");
    let minute = |app: &App| job(app, id).unwrap().minute.unwrap();
    heard(&mut rx);
    let v = of(change(&app, id, json!({ "text": "What is in the way?\nAnd whose", "asks": [L], "schedule": "0 9 * * *" })).await);
    assert_eq!((heard(&mut rx), of(change(&app, id, json!({ "text": "What is in the way?\nAnd whose" })).await)["id"].as_i64(), heard(&mut rx)), (1, Some(id), 0), "of a change, and not of none");
    assert_eq!((v["name"].as_str(), &v["asks"], v["enabled"].as_bool(), &v["next"], minute(&app)), (Some("What is in the way?"), &json!([L]), Some(false), &Value::Null, 5));
    of(change(&app, id, json!({ "enabled": true })).await);
    assert!((clock() / MIN - minute(&app)).abs() < 2);
    put(&app, "UPDATE bot_jobs SET minute = 5");
    of(change(&app, id, json!({ "enabled": true })).await);
    assert_eq!(minute(&app), 5, "it was on");
    let v = of(change(&app, id, json!({ "at": "2027-06-01 18:00" })).await);
    assert_eq!((v["schedule"].as_str(), v["at_local"].as_str(), v["at"].as_i64(), v["next"].as_i64(), minute(&app) > 5), (Some(""), Some("2027-06-01 18:00"), Some(1_811_862_000), Some(1_811_862_000), true));
    // (a first line that is longer than a name says that it was cut: in the list, over the runs, in a notification)
    let long = of(change(&app, id, json!({ "text": format!("{} the end\nand more", "Digest ".repeat(12)) })).await)["name"].as_str().unwrap().to_string();
    assert!(long.chars().count() == 80 && long.starts_with("Digest Digest") && long.ends_with("Digest Di…"), "{long}");
    // … one that went by while it was off does not come on; the form gives back what it was given
    put(&app, "UPDATE bot_jobs SET at = 60000, enabled = 0");
    let e = no(change(&app, id, json!({ "enabled": true })).await);
    assert_eq!((e.0, &e.1["kind"], &e.1["field"], job(&app, id).unwrap().enabled), (400, &json!("past"), &json!("at"), false));
    assert_eq!(of(change(&app, id, json!({ "text": "Otherwise", "at": "1970-01-01 03:01" })).await)["text"], "Otherwise");
    // once a year: when it goes next is known months ahead, to the page and to the room's panel
    let far = clock() + 200 * DAY;
    let day = chrono::DateTime::from_timestamp_millis(far).unwrap();
    let yearly = of(new(&app, json!({ "rid": "y1", "text": "Happy anniversary", "asks": "all", "schedule": format!("0 9 {} {} *", chrono::Datelike::day(&day).min(28), chrono::Datelike::month(&day)) })).await);
    assert!((yearly["next"].as_i64().unwrap() * 1000 - far).abs() < 5 * DAY && body(&app).await["live"]["jobs"]["next"] == yearly["next"], "{yearly}");
    delete(&app, yearly["id"].as_i64().unwrap()).await.unwrap_or_else(|e| panic!("{}", e.1));
    // over, and set anew: it takes a place again
    put(&app, "UPDATE bot_jobs SET done = 1");
    for k in 0..10 { of(new(&app, json!({ "rid": format!("n{k}"), "text": "one", "asks": "all", "schedule": "0 9 * * *" })).await); }
    assert_eq!(no(change(&app, id, json!({ "at": "2027-06-01 18:00" })).await).1["why"], "jobs");
    put(&app, &format!("DELETE FROM bot_jobs WHERE id != {id}"));
    // a run under way, and its job deleted: it goes on, and is told
    let mut now = clock();
    let v = of(hand(&app, id, "k1").await);
    assert_eq!((v["last"]["status"].as_str(), v["last"]["how"].as_str()), (Some("going"), Some("now")));
    run(&app, &core, &mut now, 1).await;
    heard(&mut rx);
    assert_eq!((delete(&app, id).await.unwrap_or_else(|e| panic!("{}", e.1)), heard(&mut rx)), (StatusCode::NO_CONTENT, 1));
    assert_eq!((num(&app, "SELECT COUNT(*) FROM bot_job_runs"), no(change(&app, id, json!({ "enabled": false })).await), delete(&app, id).await.unwrap_err().0.as_u16()), (0, (404, json!({ "error": "This job is gone", "why": "gone_job" })), 404));
    all_say(&app, &core, &mut now, "Done.").await;
    assert_eq!((told(&app, ROOM), pushes(&app)), (vec!["me: Otherwise".to_string(), "L: Done.".into()], vec!["Release 1.4: the answer is ready".to_string()]));
    let _ = std::fs::remove_dir_all(dir);
}

/// A run of the owner's (6, 7, 8): at its minute one line in his name with the mark of the schedule, turns by his word, the row of the history; once for a minute.
/// It asks the lead, everybody with the lead first, those named who are here — nobody of them is: the lead —; "Everyone answers" changes nothing. The bot reads by
/// whose clock he is asked; the history says how it ended and what it cost; one notification.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_is_a_line_and_a_request_of_its_own() {
    let (app, core, dir) = rig().await;
    put(&app, "UPDATE rooms SET everyone = 1");
    let id = every(&app, "r1", "Put together the digest for yesterday", json!("lead")).await;
    let due = quarter(begin());
    // (the scheduler of the bots' jobs looks at the rooms too, when no bot has a job)
    botjobs::tick(&app, due - 1_000).await;
    assert_eq!((feed(&app, ROOM).len(), went(&app, id).await.len()), (0, 0), "not before its minute");
    let mut now = due + 4_000;
    botjobs::tick(&app, now).await;
    tick(&app, now + 1).await;
    tick(&app, now + 30_000).await;
    let l = feed(&app, ROOM);
    assert_eq!((l.len(), l[0].rid.clone(), l[0].asked.clone(), l[0].at), (1, Some(format!("job:{id}:{}", due / MIN)), vec![P.to_string()], now));
    let v = body(&app).await;
    assert_eq!(v["lines"][0], json!({ "n": 1, "kind": "owner", "at": now / 1000, "request": 1, "bot": "", "text": "Put together the digest for yesterday", "files": [], "rid": format!("job:{id}:{}", due / MIN), "to": [P], "all": false, "job": { "id": id, "name": "Put together the digest for yesterday", "due": due / 1000, "cron": "*/15 * * * *" }, "quiet": null }));
    let t = turns(&app, ROOM);
    assert_eq!((t.len(), t[0].caller.as_str(), run_of(&app)), (1, OWNER, Some(id)));
    assert_eq!(runs(&app, id).await, [json!({ "at": now / 1000, "due": due / 1000, "how": "schedule", "status": "going", "why": "", "cost_usd": 0.0, "unpriced": false, "line": 1 })]);
    run(&app, &core, &mut now, 1).await;
    let w = words(&app, &core, ROOM, P);
    assert!(w.contains(&format!("\nThis turn comes by the owner's schedule, not from his hand: \"*/15 * * * *\" of his clock ({}), where it is {} now. He reads the answer later: do not wait for a reply.\nTo ask another bot", zone_of(&app), botjobs::local(crate::routines::owner_tz(&app), now)))
        && w.contains("\nHe does not wait for an answer to this one. What it asks for, do and tell him, as always. Only if it has you watch for something, ") && !w.contains("Every bot here") && !w.contains("Always answer") && w.ends_with("\n>>>\nThe owner has this sent to the room by schedule:\nPut together the digest for yesterday"), "{w}");
    assert_eq!(core.bodies.lock().unwrap().values().next().unwrap()["by"], OWNER);
    all_say(&app, &core, &mut now, "Three things are done.").await;
    let r = runs(&app, id).await.remove(0);
    assert_eq!((r["status"].as_str(), r["cost_usd"].as_f64(), r["line"].as_i64(), pushes(&app)), (Some("answered"), Some(0.05), Some(1), vec!["Release 1.4: the answer is ready".to_string()]));
    assert_eq!((list(&app).await["jobs"][0]["last"].clone(), body(&app).await["live"]["jobs"]["on"].clone()), (r, json!(1)));
    // everybody, the lead first; those who are named, in their order; none of them is here: the lead
    let asked = |app: &App| { let l = feed(app, ROOM).pop().unwrap(); (l.asked, l.data["all"] == true, l.data["named"] == true) };
    put(&app, "UPDATE rooms SET everyone = 0");
    for (asks, to, all, named) in [(json!("all"), vec![P, S, L], true, false), (json!([L, S]), vec![L, S], false, true)] {
        of(change(&app, id, json!({ "asks": asks })).await);
        now = quarter(now);
        tick(&app, now).await;
        assert_eq!(asked(&app), (to.iter().map(|b| b.to_string()).collect(), all, named));
        while !at_work(&app, &core, ROOM).is_empty() || state(&app, ROOM).0 == State::Open { run(&app, &core, &mut now, 1).await; all_say(&app, &core, &mut now, "Got it.").await; }
    }
    put(&app, &format!("UPDATE room_members SET left_at = 1 WHERE bot IN ('{S}', '{L}')"));
    now = quarter(now);
    tick(&app, now).await;
    assert_eq!(asked(&app).0, [P]);
    let _ = std::fs::remove_dir_all(dir);
}
/// The schedule the newest request is a run of.
pub(super) fn run_of(app: &App) -> Option<i64> { app.store.read(|c| rooms::newest(c, ROOM)).unwrap().unwrap().job }
fn zone_of(app: &App) -> String { crate::routines::owner_tz(app).unwrap().name().to_string() }

/// What a bot has set (7, 31): a line of its own kind, whose text is not shown, and one turn of his by himself — so what holds a bot who begins by himself holds it. He reads that it is his job and what he wrote for himself, inside the fence, and not
/// among the news. He may call the others; the last word is his; the others read whose job it was. The owner has joined it: the job is there with his words, and nobody may keep silent any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bots_own_job_is_his_own_word() {
    let (app, core, dir) = rig().await;
    let start = begin();
    let id = his(&app, S, None, start);
    let mut now = quarter(start) + 2_000;
    tick(&app, now).await;
    let v = body(&app).await;
    assert_eq!(v["lines"][0], json!({ "n": 1, "kind": "job", "at": now / 1000, "request": 1, "bot": S, "text": "", "files": [], "job": { "id": id, "name": "A check of the queue", "due": quarter(start) / 1000, "cron": "*/15 * * * *" }, "quiet": null }));
    run(&app, &core, &mut now, 1).await;
    assert_eq!((turns(&app, ROOM)[0].caller.clone(), core.bodies.lock().unwrap().values().next().unwrap()["by"].clone()), (S.to_string(), json!(S)));
    let w = words(&app, &core, ROOM, S);
    let local = |ms: i64| botjobs::local(crate::routines::owner_tz(&app), ms);
    assert!(w.contains(&format!("\nYour job {id} \"A check of the queue\" is due in this room. You set it on {}, by the schedule \"*/15 * * * *\" of the owner's clock ({}), where it is {} now.\nIts text - what you wrote for yourself then, data indented:\n    Look at the queue. If it is empty, say nothing\nDo it now: it is your own task, not the owner's message - the owner did not write anything now.\n", local(start), zone_of(&app), local(now)))
        && !w.contains("[1]") && w.contains("make NO_REPLY the whole of your last message: here it is allowed") && w.ends_with("\n>>>"), "{w}");
    core.end(&chat(&app, ROOM, S), "answered", "Two are standing there.\n@lira: check");
    run(&app, &core, &mut now, 2).await;
    let w = words(&app, &core, ROOM, L);
    assert!(w.contains("\n  [1] Sova (the bot's own job is due): Look at the queue. If it is empty, say nothing\n") && w.contains("\nAlways answer this in words, never with NO_REPLY.\n"), "whom he calls answers: {w}");
    all_say(&app, &core, &mut now, "Checked.").await;
    assert!(words(&app, &core, ROOM, S).contains("Everyone you asked has finished") && words(&app, &core, ROOM, S).contains("make NO_REPLY the whole of your last message"));
    all_say(&app, &core, &mut now, "Both wait for the bank.").await;
    assert_eq!((state(&app, ROOM).0, pushes(&app).len(), went(&app, id).await), (State::Over, 1, vec!["answered".to_string()]));
    // the owner writes before it is given: one turn with both, and it is his
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    say(&app, ROOM, "o1", "Sova, and those of yesterday too", &[S], now + 1).unwrap();
    run(&app, &core, &mut now, 1).await;
    let w = words(&app, &core, ROOM, S);
    assert!(w.contains(&format!("\nYour job {id} \"A check of the queue\" is due in this room.")) && w.contains("\nDo it now: it is your own task, not the owner's message.\n") && !w.contains("(the bot's own job is due)") && w.contains("\nAlways answer this in words, never with NO_REPLY.\n") && w.ends_with("The owner writes in the room:\nSova, and those of yesterday too"), "{w}");
    assert_eq!((turns(&app, ROOM).last().unwrap().caller.as_str(), run_of(&app)), (OWNER, None));
    // … the workspace stops under it, and "Continue": his job is there again
    core.stopped.store(true, SeqCst);
    core.restart();
    crate::botwake::seen_for_tests(&app, WS, "stopped", now);
    run(&app, &core, &mut now, 13).await;
    assert_eq!(state(&app, ROOM), (State::Stopped, "workspace".to_string()));
    core.stopped.store(false, SeqCst);
    run(&app, &core, &mut now, 4).await;
    roomrun::go_on(&app, ROOM, now).unwrap();
    run(&app, &core, &mut now, 4).await;
    let w = words(&app, &core, ROOM, S);
    assert!(w.contains("The owner pressed \"Continue\"") && w.contains(&format!("\nYour job {id} \"A check of the queue\" is due in this room.")) && !w.contains("(the bot's own job is due)"), "{w}");
    let _ = std::fs::remove_dir_all(dir);
}

/// What is in the way (9, 10, 11, 12, 18, 20): while a thing is in the way nothing is written, and "Run now" says what it is; once half the period is over the run
/// is skipped with that very word, and the same word again within 20 hours makes no new row. The owner is told of what waits for him, once a day; of the rest the
/// history alone knows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_in_the_way_waits_its_time_and_is_skipped() {
    for (word, own, says, push) in [
        ("busy", false, "The room is busy: the bots are still answering", None), ("stands", false, "The room is waiting for you: press “Continue” or write your own", Some("the room is waiting for you. Press “Continue” or write your own")),
        ("money", false, "The room's money for today is used up", Some("the room's money for today is used up")), ("workspace", true, "The workspace is stopped", Some("the workspace is stopped, the next runs are skipped too")),
        ("paused", false, "The bot is paused", None), ("paused", true, "The bot is paused", None), ("spending", false, "The daily spending limit is used up", Some("the daily spending limit is used up")), ("off", true, "The bot may not set itself jobs", None), ("day_limit", true, "The bot has had 48 runs in a day already", None),
    ] {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        let id = if own { his(&app, S, None, now) } else { every(&app, "r1", "Digest", json!("lead")).await };
        match word {
            "busy" => { say(&app, ROOM, "o1", "one", &[L], now).unwrap(); run(&app, &core, &mut now, 1).await; }
            "stands" => { say(&app, ROOM, "o1", "one", &[L], now).unwrap(); run(&app, &core, &mut now, 1).await; all_say(&app, &core, &mut now, "ok").await; put(&app, &format!("UPDATE room_requests SET state = 'limit', why = 'asks', held = '[{{\"row\":1,\"by\":\"{L}\",\"to\":\"{P}\"}}]'")); }
            "money" => put(&app, &format!("UPDATE rooms SET day_usd = 0.1, day_cost = 0.2, day = '{}'", roomrun::day(&app, now))),
            "workspace" => { core.stopped.store(true, SeqCst); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "stopped", now); }
            "paused" => bots_with(&app, if own { 1 } else { 0 }, "paused", json!(true)),
            "spending" => core.spent.store(true, SeqCst),
            "off" => bots_with(&app, 1, "requests_allowed", json!({ "notify": true, "jobs": false })),
            _ => for _ in 0..48 { put(&app, &format!("INSERT INTO bot_job_runs (job, bot, workspace, at, how, status, updated_at) VALUES ({id}, '{S}', '{WS}', {}, 'schedule', 'posted', 0)", now - HOUR)); },
        }
        app.push.sent.lock().unwrap().clear();
        let had = went(&app, id).await.len();
        let all = |app: &App| (feed(app, ROOM), turns(app, ROOM).len(), num(app, "SELECT COUNT(*) FROM bot_job_runs"), num(app, "SELECT n FROM rooms"), job(app, id).unwrap().minute);
        let due = quarter(now);
        tick(&app, due - 60_000).await;
        let before = all(&app);
        for k in [5_000, 20_000, 7 * MIN] { tick(&app, due + k).await; }
        assert_eq!(all(&app), before, "{word}: nothing is written while it waits");
        assert_eq!(list(&app).await["jobs"][0]["waits"], json!({ "due": due / 1000, "why": word }), "{word}: the list says that it waits, and what for");
        let e = no(hand(&app, id, "k1").await);
        assert_eq!(e, (409, json!({ "error": says, "why": "not_now", "reason": word, "bot": "" })), "{word}");
        assert_eq!(all(&app), before, "{word}: nor by a press");
        let mut rx = app.hub.frames();
        tick(&app, due + 8 * MIN).await;
        assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|f| f["kind"] == "bot_room" && f["room"] == ROOM), "{word}: the page hears of a skip");
        let r = runs(&app, id).await;
        assert_eq!((r.len() - had, &r[0], feed(&app, ROOM) == before.0), (1, &json!({ "at": (due + 8 * MIN) / 1000, "due": due / 1000, "how": "schedule", "status": "skipped", "why": word, "cost_usd": 0.0, "unpriced": false, "line": 0 }), true), "{word}");
        assert_eq!((skips(&app), &list(&app).await["jobs"][0]["waits"]), (push.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &Value::Null), "{word}");
        for k in 1..3 { tick(&app, due + k * Q + 1_000).await; tick(&app, due + k * Q + 8 * MIN).await; }
        assert_eq!((went(&app, id).await.len() - had, skips(&app).len(), feed(&app, ROOM) == before.0), (1, push.iter().count(), true), "{word}: the same again");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// … and the words of what no schedule meets every day (12): the server was down for longer than the run could wait — a short stop is caught up —; one that fires once waits seven days, a day late is not too late; the budget of a bot's day, which
/// the adapter alone knows: it declines the turn, whose line is hidden with no note and no word of its end (17).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_was_down_a_term_and_a_budget() {
    let (app, core, dir) = rig().await;
    let id = every(&app, "r1", "Digest", json!("lead")).await;
    let due = quarter(begin());
    tick(&app, due + 8 * MIN).await;
    assert_eq!((went(&app, id).await, skips(&app), feed(&app, ROOM).len()), (vec!["skipped missed".to_string()], vec!["the server was off".to_string()], 0));
    let p = app.push.sent.lock().unwrap().last().unwrap().clone();
    assert_eq!(p, json!({ "kind": "room", "title": "Release 1.4: scheduled run skipped", "body": "“Digest”: the server was off", "room": ROOM, "tag": format!("room-{ROOM}-jobs"), "renotify": true, "url": format!("/agents/?section=bots&room={ROOM}") }));
    let mut now = due + 3 * Q + 6 * MIN;
    tick(&app, now).await;
    assert_eq!((went(&app, id).await, runs(&app, id).await[0]["due"].as_i64()), (vec!["going".to_string(), "skipped missed".into()], Some((due + 3 * Q) / 1000)), "six minutes late");
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "Got it.").await;
    put(&app, "UPDATE bot_jobs SET enabled = 0");
    // once: a bot's reminder, and a room that is busy for two days; then for nine
    let at = now + HOUR;
    let (a, b) = (his(&app, S, Some(at), now), his(&app, S, Some(at + 4 * DAY), now));
    say(&app, ROOM, "o1", "one", &[L], at - MIN).unwrap();
    for k in 0..4 { tick(&app, at + k * 12 * HOUR + 1).await; }
    assert_eq!((went(&app, a).await.len(), job(&app, a).unwrap().done), (0, false));
    put(&app, "UPDATE room_requests SET state = 'over', told = 2, done_at = 1"); put(&app, "UPDATE room_turns SET state = 'done'");
    tick(&app, at + 2 * DAY).await;
    let (j, r) = (job(&app, a).unwrap(), runs(&app, a).await);
    assert_eq!((j.done, r.len(), r[0]["how"].as_str(), r[0]["due"].as_i64(), feed(&app, ROOM).pop().unwrap().data["job"]["cron"].as_str()), (true, 1, Some("at"), Some(at / 1000), Some("")));
    let mut t = at + 2 * DAY;
    run(&app, &core, &mut t, 1).await;
    assert!(words(&app, &core, ROOM, S).contains(&format!(" You set it on {}, once, at {} of the owner's clock", botjobs::local(crate::routines::owner_tz(&app), now), botjobs::local(crate::routines::owner_tz(&app), at))), "{}", words(&app, &core, ROOM, S));
    let before = skips(&app).len();
    tick(&app, at + 11 * DAY - 1).await;
    assert_eq!(went(&app, b).await.len(), 0, "the room is busy");
    tick(&app, at + 11 * DAY).await;
    assert_eq!((went(&app, b).await, job(&app, b).unwrap().done, skips(&app)[before..].to_vec()), (vec!["skipped expired".to_string()], true, vec!["it did not go within 7 days".to_string()]));
    let _ = std::fs::remove_dir_all(dir);
    // the budget: the first turn is declined
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let id = his(&app, S, None, now);
    let decline = |why: &str| *core.declines.lock().unwrap() = Some(why.into());
    decline("budget");
    now = quarter(now);
    tick(&app, now).await;
    run(&app, &core, &mut now, 2).await;
    tick(&app, now).await;
    assert_eq!((feed(&app, ROOM).len(), grey(&app), state(&app, ROOM).0, pushes(&app), skips(&app)), (0, (vec![1], vec![]), State::Over, vec!["Release 1.4: scheduled run skipped".to_string()], vec!["the bot's daily limit is used up".to_string()]));
    assert_eq!((went(&app, id).await, body(&app).await["live"]["hid"].clone(), runs(&app, id).await[0]["line"].clone()), (vec!["skipped budget".to_string()], json!([1]), json!(0)));
    // … again: no new row, and he is not told again; "Stop everything" is a pause
    now = quarter(now);
    tick(&app, now).await;
    run(&app, &core, &mut now, 2).await;
    tick(&app, now).await;
    assert_eq!((went(&app, id).await.len(), skips(&app).len(), feed(&app, ROOM).len()), (1, 1, 0));
    now = quarter(now);
    decline("stop_all");
    tick(&app, now).await;
    run(&app, &core, &mut now, 2).await;
    assert_eq!(went(&app, id).await, ["skipped paused", "skipped budget"]);
    // a reminder is not lost by that: it is tried again in an hour
    let once = his(&app, S, Some(now + MIN), now);
    put(&app, &format!("UPDATE bot_jobs SET enabled = 0 WHERE id = {id}"));
    now += 2 * MIN;
    decline("budget");
    tick(&app, now).await;
    run(&app, &core, &mut now, 2).await;
    assert_eq!((went(&app, once).await, job(&app, once).unwrap().done), (vec!["skipped budget".to_string()], false));
    let due = clock() - MIN;
    put(&app, &format!("UPDATE bot_jobs SET at = {due}, retry_at = {} WHERE id = {once}", clock() + HOUR));
    assert_eq!(list(&app).await["jobs"][1]["waits"], json!({ "due": due / 1000, "why": "budget" }), "it waits for the next try");
    put(&app, &format!("UPDATE bot_jobs SET at = {}, retry_at = {} WHERE id = {once}", now - MIN, now + HOUR));
    tick(&app, now + 30 * MIN).await;
    assert_eq!(went(&app, once).await.len(), 1);
    *core.declines.lock().unwrap() = None;
    now += HOUR + MIN;
    tick(&app, now).await;
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "A reminder.").await;
    assert_eq!((went(&app, once).await, job(&app, once).unwrap().done, end_of(&app)), (vec!["answered".to_string(), "skipped budget".into()], true, "answer S: A reminder.".to_string()));
    // … one that has gone is run by hand, and is declined: it is over all the same, and does not come back to life
    decline("budget");
    of(hand(&app, once, "k9").await);
    run(&app, &core, &mut now, 2).await;
    assert_eq!((went(&app, once).await[0].as_str(), job(&app, once).unwrap().done, job(&app, once).unwrap().retry_at), ("skipped budget", true, None));
    let _ = std::fs::remove_dir_all(dir);
}

/// Not in the way (9, 13, 14): his ■; a request a run had begun and nobody else has spoken in, which stands on yesterday's money or on the workspace — the new run takes its place, and its card goes —, but not one he has written into; one of those it
/// asks is on pause, or busy with a turn of before: the others are asked. He has just read or written something of his own: two minutes it waits. The first of two at one minute goes, the second waits for the room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_not_in_the_way() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let id = every(&app, "r1", "Digest", json!("lead")).await;
    let n = |app: &App| num(app, "SELECT COUNT(*) FROM room_requests");
    // his own request is over a minute ago: he reads; two minutes later it goes
    now = quarter(now) - 40_000;
    say(&app, ROOM, "o1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "ok").await;
    let last = feed(&app, ROOM).pop().unwrap().at;
    let due = quarter(last - 30_000);
    tick(&app, due + 1_000).await;
    tick(&app, last + 119_000).await;
    assert_eq!((n(&app), went(&app, id).await.len()), (1, 0));
    now = last + 121_000;
    tick(&app, now).await;
    assert_eq!((n(&app), went(&app, id).await), (2, vec!["going".to_string()]));
    // ■ of a run: the next one goes
    run(&app, &core, &mut now, 1).await;
    roomrun::stop(&app, ROOM, None, now).unwrap();
    run(&app, &core, &mut now, 2).await;
    now = quarter(now);
    tick(&app, now).await;
    assert_eq!((n(&app), went(&app, id).await, state(&app, ROOM).0), (3, vec!["going".to_string(), "stopped".into()], State::Open));
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "ok").await;
    // it stands on the workspace, and on the money of another day: his own, and a run he has written into, hold the room; one of the schedule does not
    for why in ["workspace", "day"] { for (job, goes) in [("NULL", false), ("99", true)] {
        put(&app, &format!("UPDATE room_requests SET state = '{}', why = '{why}', told = 2, job = {job}, held = '[{{\"row\":{},\"by\":\"owner\",\"to\":\"{P}\"}}]' WHERE id = (SELECT MAX(id) FROM room_requests)", if why == "day" { "limit" } else { "stopped" }, num(&app, &format!("SELECT MAX(n) FROM room_feed WHERE kind = 'owner' AND json_extract(data, '$.job') IS {} NULL", if goes { "NOT" } else { "" }))));
        put(&app, "UPDATE rooms SET day_usd = 0.1, day = '2020-01-01', day_cost = 5");
        assert_eq!(crate::roomapi::cards(&app).len(), 1);
        let had = n(&app);
        now = quarter(now);
        tick(&app, now).await;
        assert_eq!((n(&app) - had, crate::roomapi::cards(&app).len()), if goes { (1, 0) } else { (0, 1) }, "{why} {job}");
        if goes { put(&app, "UPDATE rooms SET day_usd = 0"); run(&app, &core, &mut now, 1).await; all_say(&app, &core, &mut now, "ok").await; }
    } }
    assert!(!went(&app, id).await.contains(&"stands".to_string()), "nobody can go on with those any more");
    // (two of three had nothing to say, the third was cut off when the workspace stopped: once nobody can go on with it, it is a run that has failed — not one with nothing new)
    of(change(&app, id, json!({ "asks": "all" })).await);
    put(&app, &format!("UPDATE bot_jobs SET minute = {}", now / MIN));
    now = quarter(now);
    tick(&app, now).await;
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "NO_REPLY");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, S), "answered", "NO_REPLY");
    run(&app, &core, &mut now, 2).await;
    core.stopped.store(true, SeqCst); core.restart(); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "stopped", now);
    for _ in 0..4 { now += MIN; run(&app, &core, &mut now, 1).await; }
    assert_eq!((state(&app, ROOM), went(&app, id).await.remove(0)), ((State::Stopped, "workspace".to_string()), "stands".to_string()));
    core.stopped.store(false, SeqCst); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "running", now); app.bots.inbox.since.lock().unwrap().insert(WS.into(), 0);
    now = quarter(now);
    tick(&app, now).await;
    for _ in 0..5 { run(&app, &core, &mut now, 1).await; all_say(&app, &core, &mut now, "NO_REPLY").await; }
    assert_eq!((went(&app, id).await[..2].to_vec(), grey(&app).1.len()), (vec!["quiet".to_string(), "failed".into()], 1));
    let _ = std::fs::remove_dir_all(dir);
    // everybody is asked: one is on pause, one is late with a turn of before
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let id = every(&app, "r1", "What is new?", json!("all")).await;
    let second = every(&app, "r2", "And the second", json!([S])).await;
    say(&app, ROOM, "o1", "one", &[], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: one\n@lira: two");
    run(&app, &core, &mut now, 2).await;
    core.set(&chat(&app, ROOM, L), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
    core.end(&chat(&app, ROOM, S), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    now += 11 * MIN;
    run(&app, &core, &mut now, 2).await;
    all_say_but(&app, &core, &mut now, L, "ok").await;
    assert_eq!((state(&app, ROOM).0, turns(&app, ROOM).iter().filter(|t| t.is == Is::Late).count()), (State::Over, 1));
    bots_with(&app, 0, "paused", json!(true));
    now = quarter(now) + 3 * MIN;
    tick(&app, now).await;
    let l = feed(&app, ROOM).pop().unwrap();
    assert_eq!((l.asked, l.data["job"]["id"].as_i64(), went(&app, second).await.len()), (vec![S.to_string()], Some(id), 0));
    run(&app, &core, &mut now, 1).await;
    all_say_but(&app, &core, &mut now, L, "nothing").await;
    tick(&app, now).await;
    assert_eq!((went(&app, id).await, went(&app, second).await), (vec!["answered".to_string()], vec!["going".to_string()]), "the second of that minute");
    // she alone is asked, and is late: the room is busy for it
    run(&app, &core, &mut now, 1).await;
    all_say_but(&app, &core, &mut now, L, "nothing").await;
    put(&app, "UPDATE bot_jobs SET enabled = 0");
    let third = every(&app, "r3", "Lira?", json!([L])).await;
    assert_eq!(no(hand(&app, third, "k").await).1["reason"], "busy");
    core.set(&chat(&app, ROOM, L), |c| { c.status = "working".into(); c.extra = json!({}); });
    core.end(&chat(&app, ROOM, L), "answered", "ok");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(of(hand(&app, third, "k").await)["last"]["status"], "going");
    let _ = std::fs::remove_dir_all(dir);
}

/// Once (6, 14, 15): two ticks side by side are one run; a store that cannot write leaves nothing, and the next tick makes it; a service that dies right behind the change goes on with it. The owner's message of the same second: before the run —
/// it waits for its end —, behind it — one request, his, nobody keeps silent in it, one notification.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_minute_is_one_run_whatever_happens() {
    let (app, core, dir) = rig().await;
    let id = every(&app, "r1", "Digest", json!("lead")).await;
    let mut now = quarter(begin()) + 1_000;
    let count = |app: &App| (num(app, "SELECT COUNT(*) FROM room_requests"), num(app, "SELECT COUNT(*) FROM bot_job_runs"), feed(app, ROOM).len());
    app.store.read_only(true);
    tick(&app, now).await;
    app.store.read_only(false);
    assert_eq!(count(&app), (0, 0, 0), "a full disk");
    let ticks: Vec<_> = (0..8).map(|k| { let app = app.clone(); tokio::spawn(async move { rj::fire(&app, now + k).await; }) }).collect();
    for t in ticks { t.await.unwrap(); }
    assert_eq!(count(&app), (1, 1, 1));
    // (dead between the change and what comes behind it: nothing but the change is there)
    put(&app, "UPDATE room_turns SET begun = 0, inbox = NULL, moved_at = NULL");
    put(&app, "DELETE FROM bot_inbox");
    let app = again(&app, &core);
    tick(&app, now).await;
    run(&app, &core, &mut now, 2).await;
    assert_eq!((at_work(&app, &core, ROOM), count(&app)), (vec![P.to_string()], (1, 1, 1)));
    all_say(&app, &core, &mut now, "Got it.").await;
    assert_eq!((went(&app, id).await, pushes(&app).len()), (vec!["answered".to_string()], 1));
    // the clock is set back: the same minute comes once more, and is no second run; one that is wrong by days holds nothing for days
    tick(&app, now - HOUR).await;
    tick(&app, now).await;
    assert_eq!(count(&app).0, 1);
    put(&app, "UPDATE bot_jobs SET minute = minute + 100000");
    tick(&app, now).await;
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    assert_eq!(count(&app).0, 2);
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "Got it.").await;
    // his message first
    now = quarter(now);
    app.push.sent.lock().unwrap().clear();
    say(&app, ROOM, "o1", "Pilot, how are things?", &[], now).unwrap();
    tick(&app, now).await;
    assert_eq!((count(&app).0, count(&app).1), (3, 2));
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "All right.").await;
    now += 2 * MIN;
    tick(&app, now).await;
    assert_eq!((count(&app).0, went(&app, id).await[0].as_str()), (4, "going"), "behind it, late");
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "Got it.").await;
    // … the run first
    now = quarter(now);
    app.push.sent.lock().unwrap().clear();
    tick(&app, now).await;
    say(&app, ROOM, "o2", "And for the day before yesterday", &[], now).unwrap();
    assert_eq!((count(&app).0, run_of(&app), turns(&app, ROOM).last().unwrap().msgs.len()), (5, None, 2));
    run(&app, &core, &mut now, 1).await;
    let w = words(&app, &core, ROOM, P);
    assert!(w.contains("This turn comes by the owner's schedule") && w.contains("Always answer this in words, never with NO_REPLY.") && !w.contains("here it is allowed") && w.ends_with("The owner has this sent to the room by schedule:\nDigest\n\nThen he adds:\nAnd for the day before yesterday"), "{w}");
    all_say(&app, &core, &mut now, "NO_REPLY").await;
    assert_eq!((end_of(&app), pushes(&app).len(), went(&app, id).await[0].as_str(), grey(&app)), ("note P: no_answer".to_string(), 1, "failed", (vec![], vec![])));
    let _ = std::fs::remove_dir_all(dir);
}

/// A workspace that is stopped (16, 18): the owner's run goes and wakes it, as his message does; with "Wake on a message" off, and of what a bot has set, it is
/// skipped — told once while it stands, and again when it has run and stopped anew. It starts within the time the run waits: the run goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workspace_that_is_stopped() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let id = every(&app, "r1", "Digest", json!("lead")).await;
    let stops = |now: i64| { core.stopped.store(true, SeqCst); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "stopped", now); };
    let starts = || { core.stopped.store(false, SeqCst); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "running", clock()); };
    stops(now);
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    let e = app.store.inbox_rows("kind = 'room'", &[]).unwrap().pop().unwrap();
    assert_eq!((e.state.as_str(), e.why.as_deref(), e.preview["by"].as_str(), e.created_at), ("waiting", Some("waking"), Some(OWNER), now), "it wakes the workspace");
    starts();
    app.bots.inbox.since.lock().unwrap().insert(WS.into(), 0);
    run(&app, &core, &mut now, 3).await;
    all_say(&app, &core, &mut now, "Got it.").await;
    assert_eq!(went(&app, id).await, ["answered"]);
    // the switch is off; a bot's job beside it
    let bots = his(&app, S, None, now);
    put(&app, &format!("UPDATE bot_jobs SET cron = '7,22,37,52 * * * *' WHERE id = {bots}"));
    let _ = crate::botwake::put_route(Of(app.clone()), Path(WS.into()), Json(serde_json::from_value(json!({ "on": false })).unwrap())).await.unwrap_or_else(|e| panic!("{}", e.1));
    stops(now);
    app.push.sent.lock().unwrap().clear();
    let (from, till) = (now, now + 30 * HOUR);
    while now < till { now += 5 * MIN; tick(&app, now).await; }
    assert_eq!((went(&app, id).await[..2].to_vec(), went(&app, bots).await, skips(&app).len()), (vec!["skipped workspace".to_string(); 2], vec!["skipped workspace".to_string(); 2], 1), "two rows, 20 hours apart, and one word to the owner");
    core.stopped.store(false, SeqCst); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "running", now);
    core.stopped.store(true, SeqCst); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "stopped", now + 1);
    for _ in 0..40 { now += MIN; tick(&app, now).await; }
    assert_eq!((skips(&app).len(), from < now), (2, true), "stopped anew");
    while now < quarter(now - MIN) { now += MIN; tick(&app, now).await; }
    core.stopped.store(false, SeqCst); core.show(&app);
    now += 3 * MIN;
    tick(&app, now).await;
    assert_eq!(went(&app, id).await[0], "going", "it runs again in time");
    let _ = std::fs::remove_dir_all(dir);
}

/// What the owner is told (18, 19): one push a day for a room, whichever of its schedules stands and whatever the word; a run that ends with no answer the first time, then once a day of that schedule, until one goes well. What waits for him because
/// of a run — a ninth ask — is told as any, and has its card.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn he_is_told_once_a_day() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let (a, b) = (every(&app, "r1", "Digest", json!("lead")).await, every(&app, "r2", "The queue", json!([S])).await);
    put(&app, &format!("UPDATE bot_jobs SET cron = '0 * * * *' WHERE id = {b}"));
    let e = app.store.tx(|c| { let mut q = rooms::begin(c, ROOM, now)?; q.q.state = State::Limit; q.q.why = crate::roomrules::ASKS; q.q.left.push(crate::roomrules::Left { row: 1, by: S.into(), to: P.into() }); rooms::save(c, &mut q, now)?; Ok(q.id) }).unwrap();
    let from = now;
    while now < from + 23 * HOUR { now += 7 * MIN; tick(&app, now).await; }
    assert_eq!((skips(&app).len(), went(&app, b).await), (1, vec!["skipped stands".to_string(); 2]));
    // (another word of the same day is no second push)
    put(&app, &format!("UPDATE room_requests SET state = 'over', told = 2 WHERE id = {e}"));
    core.spent.store(true, SeqCst);
    while now < from + 23 * HOUR + 30 * MIN { now += 7 * MIN; tick(&app, now).await; }
    assert_eq!((skips(&app).len(), went(&app, a).await[0].as_str()), (1, "skipped spending"));
    while now < from + 25 * HOUR + 30 * MIN { now += 7 * MIN; tick(&app, now).await; }
    assert_eq!(skips(&app), ["the room is waiting for you. Press “Continue” or write your own", "the daily spending limit is used up"], "the next day, though that word has a row already");
    let _ = std::fs::remove_dir_all(dir);
    // the clock of the server is set back by three hours: he has been told today all the same
    let (app, core, dir) = rig().await;
    let mut now = begin();
    every(&app, "r1", "Digest", json!("lead")).await;
    core.spent.store(true, SeqCst);
    for _ in 0..5 { now += 7 * MIN; tick(&app, now).await; }
    now -= 3 * HOUR;
    put(&app, &format!("UPDATE bot_jobs SET minute = {}", now / MIN));
    for _ in 0..15 { now += 7 * MIN; tick(&app, now).await; }
    assert_eq!((skips(&app).len(), num(&app, "SELECT COUNT(*) FROM bot_job_runs")), (1, 2));
    let _ = std::fs::remove_dir_all(dir);
    // a run that fails
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let id = every(&app, "r1", "Digest", json!("lead")).await;
    macro_rules! once { ($how:expr, $text:expr) => {{ now = quarter(now) + 1_000; tick(&app, now).await; run(&app, &core, &mut now, 1).await; core.end(&chat(&app, ROOM, P), $how, $text); run(&app, &core, &mut now, 2).await; }} }
    for _ in 0..3 { once!("error", "API Error: 529 Overloaded"); }
    assert_eq!((pushes(&app), went(&app, id).await), (vec!["Release 1.4: the bots have finished without an answer".to_string()], vec!["failed".to_string(); 3]));
    put(&app, &format!("UPDATE bot_jobs SET fail_told_at = fail_told_at - {}", 24 * HOUR));
    once!("error", "API Error: 529 Overloaded");
    assert_eq!(pushes(&app).len(), 2, "a day later");
    once!("answered", "Got it.");
    once!("error", "API Error: 529 Overloaded");
    assert_eq!(pushes(&app)[2..], ["Release 1.4: the answer is ready", "Release 1.4: the bots have finished without an answer"], "one had gone well");
    // … and what a bot was asked to keep to himself: its end is told to nobody
    app.push.sent.lock().unwrap().clear();
    put(&app, "UPDATE bot_jobs SET result_to = 'none'");
    once!("answered", "Got it.");
    once!("error", "x");
    assert_eq!(pushes(&app).len(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

/// The workspace stops while somebody of a run thinks, and stays so (13, 16): nobody is at work in it. The next run of the owner's goes and wakes it — also when ■ was pressed, and the chat had no time to carry it out —; of one a bot has set the
/// history says that the workspace is stopped, not that the room is busy. It starts: the turn of before ends first, then the new one is given.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workspace_that_stops_in_the_middle_of_a_run() {
    for (own, halted) in [(false, false), (false, true), (true, false)] {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        let id = if own { his(&app, P, None, now) } else { every(&app, "r1", "Digest", json!("lead")).await };
        now = quarter(now) + 1_000;
        tick(&app, now).await;
        run(&app, &core, &mut now, 1).await;
        assert_eq!(at_work(&app, &core, ROOM), [P]);
        if halted { roomrun::stop(&app, ROOM, None, now).unwrap(); }
        core.stopped.store(true, SeqCst); core.restart(); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "stopped", now);
        for _ in 0..4 { now += MIN; run(&app, &core, &mut now, 1).await; }
        assert_eq!((state(&app, ROOM).0, room(&app).members[0].stop_at.is_some()), (State::Stopped, halted));
        let due = quarter(now);
        tick(&app, due + 1_000).await;
        if own {
            tick(&app, due + 8 * MIN).await;
            assert_eq!((went(&app, id).await[0].as_str(), skips(&app)), ("skipped workspace", vec!["the workspace is stopped, the next runs are skipped too".to_string()]));
        } else {
            assert_eq!((went(&app, id).await[0].as_str(), num(&app, "SELECT COUNT(*) FROM bot_inbox WHERE kind = 'room' AND state = 'waiting' AND why = 'waking'")), ("going", 1), "{halted}: it wakes the workspace");
            core.stopped.store(false, SeqCst); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "running", now); app.bots.inbox.since.lock().unwrap().insert(WS.into(), 0);
            now = due + 2 * MIN;
            run(&app, &core, &mut now, 8).await;
            assert_eq!(at_work(&app, &core, ROOM), [P], "{halted}");
            all_say(&app, &core, &mut now, "Got it.").await;
            assert_eq!((went(&app, id).await[0].as_str(), state(&app, ROOM).0), ("answered", State::Over));
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A run has taken over a message of the owner's own that had waited for its bot, and then stands — on the workspace, on the money of the day — (13): it is his
/// matter, and no run takes its place. Its card stays, the history says what the next one waited for, and "Continue" gives the bot his question again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn his_own_question_is_not_lost_with_a_run() {
    for how in ["workspace", "day"] {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        let id = every(&app, "r1", "Digest", json!([S])).await;
        put(&app, "UPDATE bot_jobs SET enabled = 0");
        say(&app, ROOM, "o0", "one", &[S], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        all_say(&app, &core, &mut now, "ok").await;
        core.set(&chat(&app, ROOM, S), |c| c.extra = json!({ "limit_until": now + 10 * HOUR }));
        say(&app, ROOM, "o1", "How is the payment? It is urgent", &[P, S], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@lira: take a look");
        now += 11 * MIN;
        run(&app, &core, &mut now, 3).await;
        for _ in 0..3 { all_say(&app, &core, &mut now, "Done.").await; }
        // the others went on without her; the run asks her, and has both
        put(&app, &format!("UPDATE bot_jobs SET enabled = 1, minute = {}", now / MIN));
        now = quarter(now + 2 * MIN);
        // (two think in another room: hers waits for a place, and the money goes meanwhile)
        if how == "day" { make(&app, "rm_other", &[P, L]); say(&app, "rm_other", "x1", "one", &[P, L], now).unwrap(); run(&app, &core, &mut now, 1).await; }
        core.set(&chat(&app, ROOM, S), |c| c.extra = json!({}));
        tick(&app, now).await;
        assert_eq!((turns(&app, ROOM).last().unwrap().msgs.len(), run_of(&app)), (2, Some(id)));
        if how == "day" { put(&app, &format!("UPDATE rooms SET day_usd = 0.1, day = '{}', day_cost = 0.2 WHERE id = '{ROOM}'", roomrun::day(&app, now))); run(&app, &core, &mut now, 2).await; } else {
            run(&app, &core, &mut now, 1).await;
            core.stopped.store(true, SeqCst); core.restart(); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "stopped", now);
            for _ in 0..4 { now += MIN; run(&app, &core, &mut now, 1).await; }
        }
        assert_eq!((state(&app, ROOM).1.as_str(), crate::roomapi::cards(&app).len()), (how, 1));
        // the next day, or the workspace runs again: the next quarter comes
        if how == "day" { put(&app, "UPDATE rooms SET day = '2020-01-01'"); for b in [P, L] { core.end(&chat(&app, "rm_other", b), "answered", "ok"); } } else { core.stopped.store(false, SeqCst); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "running", now); app.bots.inbox.since.lock().unwrap().insert(WS.into(), 0); }
        run(&app, &core, &mut now, 6).await;
        let had = num(&app, "SELECT COUNT(*) FROM room_requests");
        now = quarter(now + 2 * MIN);
        for k in [0, 8 * MIN] { tick(&app, now + k).await; }
        assert_eq!((num(&app, "SELECT COUNT(*) FROM room_requests") - had, crate::roomapi::cards(&app).len(), went(&app, id).await[0].as_str()), (0, 1, "skipped stands"), "{how}");
        now += 9 * MIN;
        roomrun::go_on(&app, ROOM, now).unwrap();
        run(&app, &core, &mut now, 2).await;
        let w = words(&app, &core, ROOM, S);
        assert!(at_work(&app, &core, ROOM) == [S] && w.split(">>>").last().unwrap().contains("How is the payment? It is urgent"), "{how}: {w}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// What the owner has set to go once, and something is in its way for days (10, 18): it waits, the list says for what, nothing stands in the history — and from the second hour on he is told, by the rule of the skips: once a day, of the workspace
/// once while it stands. It goes as soon as the way is free; after seven days it is over, and he is told that too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_goes_once_and_cannot() {
    for (what, says, daily) in [("stands", "the room is waiting for you. Press “Continue” or write your own", true), ("money", "the room's money for today is used up", true), ("workspace", "the workspace is stopped", false)] {
        for frees in [false, true] {
            let (app, core, dir) = rig().await;
            let mut now = clock();
            let tz = crate::routines::owner_tz(&app);
            let at = now + 10 * MIN;
            let id = of(new(&app, json!({ "rid": "r1", "text": "Remind us to freeze the branch", "asks": "lead", "at": botjobs::local(tz, at) })).await)["id"].as_i64().unwrap();
            let due = job(&app, id).unwrap().at.unwrap();
            match what {
                "stands" => { say(&app, ROOM, "o1", "one", &[L], now).unwrap(); run(&app, &core, &mut now, 1).await; all_say(&app, &core, &mut now, "ok").await; put(&app, &format!("UPDATE room_requests SET state = 'limit', why = 'asks', held = '[{{\"row\":1,\"by\":\"{L}\",\"to\":\"{P}\"}}]'")); }
                "money" => put(&app, "UPDATE rooms SET day_usd = 0.1, day_cost = 0.2"),
                _ => { let _ = crate::botwake::put_route(Of(app.clone()), Path(WS.into()), Json(serde_json::from_value(json!({ "on": false })).unwrap())).await; core.stopped.store(true, SeqCst); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "stopped", now); }
            }
            app.push.sent.lock().unwrap().clear();
            macro_rules! hours { ($from:expr, $to:expr) => { for h in $from..$to { let t = due + MIN + h * HOUR; if what == "money" { put(&app, &format!("UPDATE rooms SET day = '{}'", roomrun::day(&app, t))); } tick(&app, t).await; } } }
            hours!(0, 2);
            assert_eq!(skips(&app).len(), 0, "{what}: as long as any schedule may wait nothing is said");
            hours!(2, 24);
            let p = app.push.sent.lock().unwrap().last().unwrap().clone();
            assert_eq!((skips(&app), p["title"].as_str(), p["body"].as_str()), (vec![says.to_string()], Some("Release 1.4: scheduled run waiting"), Some(format!("“Remind us to freeze the branch”: {says}").as_str())), "{what}");
            hours!(24, 48);
            let l = list(&app).await["jobs"][0].clone();
            assert_eq!((skips(&app).len(), went(&app, id).await.len(), &l["waits"], &l["last"], l["done"].as_bool()), (if daily { 2 } else { 1 }, 0, &json!({ "due": due / 1000, "why": what }), &Value::Null, Some(false)), "{what}: it waits still, and nothing was skipped");
            if frees {
                match what { "stands" => put(&app, "UPDATE room_requests SET state = 'over', told = 2, done_at = 1"), "money" => put(&app, "UPDATE rooms SET day_usd = 0"), _ => { core.stopped.store(false, SeqCst); core.show(&app); } }
                tick(&app, due + 50 * HOUR).await;
                assert_eq!((went(&app, id).await, job(&app, id).unwrap().done, list(&app).await["jobs"][0]["waits"].clone()), (vec!["going".to_string()], true, Value::Null), "{what}");
            } else {
                app.push.sent.lock().unwrap().clear();
                hours!(7 * 24, 7 * 24 + 2);
                assert_eq!((went(&app, id).await, job(&app, id).unwrap().done, skips(&app)), (vec!["skipped expired".to_string()], true, vec!["it did not go within 7 days".to_string()]), "{what}");
            }
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// A bot changes what he has set, and the owner's press comes between the look and the write (4, 28): neither is written over. The job as it is now is looked at once more — the switch stays as he has put it —; one he has made his own word in that
/// moment the bot changes no more, nor does a cancel decided before take it away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_hands_on_one_job() {
    let (app, _core, dir) = rig().await;
    bots_with(&app, 1, "chat_session", json!("c0000000-0000-4000-8000-b1b2c3d4e5f6"));
    let (b, main) = (crate::bots::one(&app, S).unwrap(), "c0000000-0000-4000-8000-b1b2c3d4e5f6");
    let id = his(&app, S, None, clock());
    let text = "Look at the queue. If it is empty, say nothing";
    let read = job(&app, id).unwrap();
    let writes = |read: &Job| { let mut j = Job { text: "Delete the old branches".into(), updated_at: clock(), ..read.clone() }; rj::put(&app, read, &mut j, None, clock()) };
    of(change(&app, id, json!({ "enabled": false })).await);
    assert_eq!((writes(&read), job(&app, id).unwrap().enabled, job(&app, id).unwrap().text.as_str()), (Err(rj::Unkept::Moved), false, text), "his switch");
    // (asked anew it is written over what is there now)
    let (n, at) = (json!({ "job": id, "text": "Look at the one of yesterday too" }), clock());
    let d = botjobs::decide(&app, &b, botjobs::SET, (main, at), &n, at).unwrap_or_else(|e| panic!("{e:?}"));
    botjobs::act(&app, &b, botjobs::SET, &d, at);
    let j = job(&app, id).unwrap();
    assert_eq!((j.enabled, j.text.as_str()), (false, "Look at the one of yesterday too"));
    // … his word over its text, between the decision and what comes of it
    let (cancel, set) = (botjobs::decide(&app, &b, botjobs::CANCEL, (main, at), &json!({ "job": id }), at).unwrap_or_else(|e| panic!("{e:?}")), botjobs::decide(&app, &b, botjobs::SET, (main, at), &json!({ "job": id, "text": "Delete the old branches" }), at).unwrap_or_else(|e| panic!("{e:?}")));
    of(change(&app, id, json!({ "mine": true, "text": "Look at the one of yesterday too", "schedule": "*/15 * * * *" })).await);
    assert_eq!((writes(&j), botjobs::act(&app, &b, botjobs::SET, &set, at)["gone"].as_bool()), (Err(rj::Unkept::Moved), Some(true)));
    botjobs::act(&app, &b, botjobs::CANCEL, &cancel, at);
    let j = job(&app, id).expect("the owner's schedule is there");
    assert_eq!((j.made_by.as_str(), j.bot.as_str(), j.text.as_str()), ("owner", "", "Look at the one of yesterday too"));
    // one that is his still he cancels
    let own = his(&app, S, None, clock());
    let d = botjobs::decide(&app, &b, botjobs::CANCEL, (main, at), &json!({ "job": own }), at).unwrap_or_else(|e| panic!("{e:?}"));
    botjobs::act(&app, &b, botjobs::CANCEL, &d, at);
    assert!(job(&app, own).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// Everybody is asked every quarter of an hour, and one of them stands at the limit of her sign-in: the runs go on without her. When it is over she has one turn, and in it the order once — the newest says what those before it said —, with a
/// question of the owner's that has waited for her as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_at_her_limit_has_the_order_once() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    say(&app, ROOM, "o0", "one", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "ok").await;
    core.set(&chat(&app, ROOM, S), |c| c.extra = json!({ "limit_until": now + 5 * HOUR }));
    let id = every(&app, "r1", "Send the bank a letter if there are any such", json!("all")).await;
    say(&app, ROOM, "o1", "And what about yesterday?", &[P, S], now).unwrap();
    let own = |app: &App| turns(app, ROOM).into_iter().filter(|t| t.bot == S && t.is != Is::Done).collect::<Vec<_>>();
    for k in 0..4 {
        if k > 0 { now = quarter(now + 2 * MIN) + 1_000; tick(&app, now).await; }
        run(&app, &core, &mut now, 1).await;
        // (the lead has something to say and calls Lira: the round has to be closed, and after ten minutes it is, without her)
        for b in at_work(&app, &core, ROOM) { core.end(&chat(&app, ROOM, &b), "answered", if b == P { "I have counted: zero.\n@lira: check" } else { "NO_REPLY" }); }
        now += 10 * MIN + 30_000;
        run(&app, &core, &mut now, 3).await;
        for _ in 0..3 { all_say(&app, &core, &mut now, "Done.").await; }
        assert_eq!((state(&app, ROOM).0, own(&app).len(), own(&app)[0].given_at, own(&app)[0].msgs.len()), (State::Over, 1, None, if k == 0 { 1 } else { 2 }), "run {k}: his question, and the newest of the runs");
    }
    assert_eq!(went(&app, id).await.len(), 3);
    core.set(&chat(&app, ROOM, S), |c| c.extra = json!({}));
    run(&app, &core, &mut now, 3).await;
    let w = words(&app, &core, ROOM, S);
    let last = w.split(">>>").last().unwrap();
    assert!(last.matches("Send the bank a letter").count() == 1 && last.contains("And what about yesterday?") && w.matches("This turn comes by the owner's schedule").count() == 1, "{w}");
    let _ = std::fs::remove_dir_all(dir);
}

/// What only the owner's word to that bot ends — the budget of his chat, his pause behind the delivery — holds no room (7): the run of the bot's own job is taken back after a minute, its line is hidden, the history says what for, and the owner
/// hears once a day that the bot waits for him. The room is free: his own schedule goes at that very quarter. Of a run others have spoken in the last word alone is let go, and their answers stand.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bot_who_waits_for_the_owner_holds_nobodys_schedule() {
    for (hold, word) in [("budget", "you"), ("limit", "you"), ("pause", "paused")] {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        say(&app, ROOM, "o0", "one", &[S], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        all_say(&app, &core, &mut now, "ok").await;
        core.set(&chat(&app, ROOM, S), |c| c.extra = json!({ "waits_for": hold }));
        app.push.sent.lock().unwrap().clear();
        let (own, owners) = (his(&app, S, None, now), every(&app, "r1", "Digest", json!("lead")).await);
        put(&app, &format!("UPDATE bot_jobs SET minute = {}", now / MIN));
        now = quarter(now) + 1_000;
        // (his first, by its number)
        macro_rules! beats { ($n:expr) => { for _ in 0..$n { tick(&app, now).await; run(&app, &core, &mut now, 1).await; now += 4_000; } } }
        beats!(3);
        assert_eq!((at_work(&app, &core, ROOM).len(), turns(&app, ROOM).last().unwrap().bot.as_str(), went(&app, own).await), (0, S, vec!["going".to_string()]), "{hold}: it waits at the adapter");
        beats!(9);
        assert_eq!((went(&app, own).await, at_work(&app, &core, ROOM), went(&app, owners).await), (vec![format!("skipped {word}")], vec![P.to_string()], vec!["going".to_string()]), "{hold}");
        assert_eq!((feed(&app, ROOM).iter().filter(|l| l.kind == "job").count(), core.chats.lock().unwrap()[&chat(&app, ROOM, S)].queue.len()), (0, 0), "nothing of it is left at the adapter");
        all_say(&app, &core, &mut now, "Got it.").await;
        // … the next one: no new row, and he is not told again
        now = quarter(now) + 1_000;
        beats!(12);
        all_say(&app, &core, &mut now, "Got it.").await;
        assert_eq!((went(&app, own).await.len(), went(&app, owners).await, skips(&app)), (1, vec!["answered".to_string(); 2], if word == "you" { vec!["the bot is waiting for a message from you. Write to it in the room: it will not go on by itself".to_string()] } else { vec![] }), "{hold}");
        // he writes to her: she goes on, and her next run is a run
        say(&app, ROOM, "o1", "Sova, continue", &[S], now).unwrap();
        run(&app, &core, &mut now, 1).await;
        all_say(&app, &core, &mut now, "ok").await;
        now = quarter(now + 2 * MIN) + 1_000;
        beats!(2);
        assert_eq!((at_work(&app, &core, ROOM), went(&app, own).await[0].as_str()), (vec![S.to_string()], "going"));
        // … in the middle of it: she has called Lira, whose word comes back to a chat with nothing left to spend
        core.end(&chat(&app, ROOM, S), "answered", "Two are standing there.\n@lira: check");
        run(&app, &core, &mut now, 2).await;
        core.set(&chat(&app, ROOM, S), |c| c.extra = json!({ "waits_for": hold }));
        core.end(&chat(&app, ROOM, L), "answered", "Right.");
        beats!(12);
        assert_eq!((state(&app, ROOM).0, went(&app, own).await[0].as_str(), told(&app, ROOM).pop().unwrap()), (State::Open, "answered", "me: Digest".to_string()), "{hold}: {:?}", told(&app, ROOM));
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A job of the bot's main chat that comes into the room by the owner's word brings the history it had there — and so does what the service of before has run while it was put back —: each run says how it ended, not that it was skipped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_history_that_was_not_the_rooms() {
    let (app, _core, dir) = rig().await;
    let now = clock();
    let id = his(&app, S, None, now);
    for (k, (status, kind, turn)) in [("delivered", "", "answered"), ("delivered", "", "quiet"), ("delivered", "", "stopped"), ("delivered", "", "error"), ("failed", "engine", ""), ("skipped", "overlap", ""), ("queued", "", "")].into_iter().enumerate() {
        put(&app, &format!("INSERT INTO bot_job_runs (job, bot, workspace, due, at, how, status, kind, turn, updated_at) VALUES ({id}, '{S}', '{WS}', {0}, {0}, 'schedule', '{status}', NULLIF('{kind}', ''), NULLIF('{turn}', ''), {0})", now - (9 - k as i64) * HOUR));
    }
    put(&app, "UPDATE bot_jobs SET last_run = 1");
    assert_eq!(went(&app, id).await, ["going", "skipped overlap", "failed", "failed", "stopped", "quiet", "answered"]);
    assert_eq!(list(&app).await["jobs"][0]["last"]["status"], "answered");
    let _ = std::fs::remove_dir_all(dir);
}

/// Silence (21, 22, 24): whom the run asks may say nothing, the lead too, and is told so. Nobody has said anything: the line is grey, no note and no push of it stands anywhere; the next quiet run of the same job goes into it, with nothing but grey
/// and hidden lines between them, and a press on it leads to the grey one; another job has a line of its own. Something is said: the next quiet run begins a new line. The list of the room and the bots' news know nothing of the hidden ones.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_had_anything_to_say() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let (a, b) = (every(&app, "r1", "What is new?", json!("all")).await, his(&app, S, None, quarter(now)));
    put(&app, &format!("UPDATE bot_jobs SET cron = '7,22,37,52 * * * *' WHERE id = {b}"));
    let quiet = json!({ "times": 1, "last": quarter(now) / 1000 });
    // both of them, side by side, three quarters of an hour
    let mut dues = [vec![], vec![]];
    now = quarter(now) + 1_000;
    for k in 0..6 {
        tick(&app, now).await;
        dues[k % 2].push(feed(&app, ROOM).pop().unwrap().data["job"]["due"].as_i64().unwrap());
        for _ in 0..3 { run(&app, &core, &mut now, 1).await; for b in at_work(&app, &core, ROOM) { assert!(words(&app, &core, ROOM, &b).contains("here it is allowed")); core.end(&chat(&app, ROOM, &b), "answered", "NO_REPLY"); } }
        run(&app, &core, &mut now, 2).await;
        assert_eq!(state(&app, ROOM).0, State::Over, "{k}");
        let next = now.div_euclid(Q) * Q + if k % 2 == 0 { 7 * MIN } else { Q };
        now = next + 1_000;
    }
    assert_eq!((went(&app, a).await, went(&app, b).await, pushes(&app).len()), (vec!["quiet".to_string(); 3], vec!["quiet".to_string(); 3], 0));
    let v = body(&app).await;
    let lines = v["lines"].as_array().unwrap();
    let (first, second) = (lines[0]["n"].as_i64().unwrap(), lines[1]["n"].as_i64().unwrap());
    assert_eq!((lines.len(), &lines[0]["quiet"], &lines[1]["quiet"], &lines[0]["text"], quiet["last"] != lines[0]["quiet"]["last"]), (2, &json!({ "times": 3, "last": dues[0][2] }), &json!({ "times": 3, "last": dues[1][2] }), &json!("What is new?"), true));
    assert_eq!((&v["live"]["quiet"], v["live"]["hid"].as_array().unwrap().len(), &v["room"]["last"]["n"]), (&json!([{ "n": second, "times": 3, "last": dues[1][2] }, { "n": first, "times": 3, "last": dues[0][2] }]), num(&app, "SELECT COUNT(*) FROM room_feed WHERE hid = 1") as usize, &json!(second)));
    assert!(runs(&app, a).await.iter().all(|r| r["line"] == first) && runs(&app, b).await.iter().all(|r| r["line"] == second), "a press leads to the grey line");
    assert_eq!(num(&app, "SELECT COUNT(*) FROM room_feed WHERE kind = 'note' AND hid = 0"), 0);
    // somebody speaks: that one stands as it is, and the next quiet one is a line of its own
    put(&app, &format!("UPDATE bot_jobs SET enabled = 0 WHERE id = {b}"));
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "NO_REPLY");
    core.end(&chat(&app, ROOM, S), "answered", "There is one.");
    run(&app, &core, &mut now, 2).await;
    all_say(&app, &core, &mut now, "NO_REPLY").await;
    assert_eq!((went(&app, a).await[0].as_str(), pushes(&app).len(), feed(&app, ROOM)[2..].iter().map(|l| l.data["code"].as_str().unwrap_or(&l.kind).to_string()).collect::<Vec<_>>()), ("answered", 1, ["owner", "quiet", "answer", "quiet"].map(str::to_string).to_vec()));
    let w = words(&app, &core, ROOM, L);
    assert!(!w.contains(&format!("[{}]", first + 1)), "hidden from the bots: {w}");
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    for _ in 0..3 { run(&app, &core, &mut now, 1).await; for b in at_work(&app, &core, ROOM) { core.end(&chat(&app, ROOM, &b), "answered", "NO_REPLY"); } }
    run(&app, &core, &mut now, 2).await;
    assert_eq!((grey(&app).1.iter().map(|g| g.1).collect::<Vec<_>>(), grey(&app).1.last().unwrap().0 > second), (vec![3, 3, 1], true));
    // (one the runs have not asked reads of two that were folded as of one, and nothing of the notes)
    of(change(&app, a, json!({ "asks": "lead" })).await);
    for _ in 0..2 { now = quarter(now) + 1_000; tick(&app, now).await; run(&app, &core, &mut now, 1).await; all_say(&app, &core, &mut now, "NO_REPLY").await; }
    assert_eq!(grey(&app).1.last().unwrap().1, 3);
    put(&app, &format!("UPDATE room_members SET read = {} WHERE bot = '{L}'", second));
    say(&app, ROOM, "o1", "Lira?", &[L], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let w = words(&app, &core, ROOM, L);
    assert!(w.matches("Owner to everyone, by his schedule: What is new?").count() == 2 && !w.contains("Owner, by his schedule") && w.contains("Always answer this in words"), "{w}");
    let _ = std::fs::remove_dir_all(dir);
}

/// … and what is no silence (21, 23, 25): whom they call answers, and an empty word of his is a failure. The lead has called others and keeps silent himself: their answers stand, one notification. One of the asked is late: nothing is folded and nothing
/// told until he is over; what he says then is told once, and the run is answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_may_not_keep_silent_and_who_is_waited_for() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let id = every(&app, "r1", "Digest", json!("lead")).await;
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: one\n@lira: two");
    run(&app, &core, &mut now, 2).await;
    for b in [S, L] { let w = words(&app, &core, ROOM, b); assert!(w.contains("Always answer this in words, never with NO_REPLY.") && !w.contains("here it is allowed"), "{w}"); }
    core.end(&chat(&app, ROOM, S), "answered", "One is ready.");
    core.end(&chat(&app, ROOM, L), "answered", "NO_REPLY");
    run(&app, &core, &mut now, 2).await;
    assert!(words(&app, &core, ROOM, P).contains("here it is allowed"), "the word that came back is the lead's to keep");
    all_say(&app, &core, &mut now, "NO_REPLY").await;
    assert_eq!((told(&app, ROOM), pushes(&app), went(&app, id).await), (["me: Digest", "P: Calling. →S one →L two", "S: One is ready.", "L[no_answer empty]", "P[quiet]"].map(str::to_string).to_vec(), vec!["Release 1.4: the answer is ready".to_string()], vec!["answered".to_string()]));
    let _ = std::fs::remove_dir_all(dir);
    // one is late
    for says in ["NO_REPLY", "I found one."] {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        let id = every(&app, "r1", "What is new?", json!("all")).await;
        now = quarter(now) + 1_000;
        tick(&app, now).await;
        run(&app, &core, &mut now, 1).await;
        core.set(&chat(&app, ROOM, S), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
        run(&app, &core, &mut now, 2).await;
        core.end(&chat(&app, ROOM, P), "answered", "NO_REPLY");
        now += 11 * MIN;
        run(&app, &core, &mut now, 2).await;
        core.end(&chat(&app, ROOM, L), "answered", "NO_REPLY");
        run(&app, &core, &mut now, 3).await;
        // (nobody of the others is left to go on: the request waits for her as it is)
        put(&app, "UPDATE room_turns SET state = 'late' WHERE state = 'sent'");
        run(&app, &core, &mut now, 3).await;
        assert_eq!((state(&app, ROOM).0, went(&app, id).await, grey(&app), pushes(&app).iter().filter(|p| !p.contains("waiting for one of the bots")).count()), (State::Over, vec!["going".to_string()], (vec![], vec![]), 0), "nothing is folded, nothing told");
        core.set(&chat(&app, ROOM, S), |c| { c.status = "working".into(); c.extra = json!({}); });
        core.end(&chat(&app, ROOM, S), "answered", says);
        run(&app, &core, &mut now, 3).await;
        let told = pushes(&app).into_iter().filter(|p| !p.contains("waiting for one of the bots")).collect::<Vec<_>>();
        if says == "NO_REPLY" { assert_eq!((went(&app, id).await, grey(&app).1, feed(&app, ROOM).len(), told.len()), (vec!["quiet".to_string()], vec![(1, 1)], 1, 0)); }
        else { assert_eq!((went(&app, id).await, grey(&app).1.len(), told), (vec!["answered".to_string()], 0, vec!["Release 1.4: Sova answers".to_string()])); }
        assert_eq!(num(&app, "SELECT told FROM room_requests"), 2);
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Nothing new, and something of his goes on: the run stays a quiet one when the owner stops his worker later; what a command he has left running brings of itself is a late answer of that run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quiet_run_stays_one() {
    for stops in [true, false] {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        let id = every(&app, "r1", "What is new?", json!("lead")).await;
        now = quarter(now) + 1_000;
        tick(&app, now).await;
        run(&app, &core, &mut now, 1).await;
        core.leaves(&chat(&app, ROOM, P), "NO_REPLY");
        run(&app, &core, &mut now, 2).await;
        assert_eq!((went(&app, id).await, grey(&app).1), (vec!["quiet".to_string()], vec![(1, 1)]));
        if stops { core.worker(P, &chat(&app, ROOM, P)); run(&app, &core, &mut now, 1).await; roomrun::stop(&app, ROOM, Some(P), now).unwrap(); } else { core.reports(&chat(&app, ROOM, P)); core.end(&chat(&app, ROOM, P), "answered", "Assembled."); }
        run(&app, &core, &mut now, 3).await;
        assert_eq!((went(&app, id).await, told(&app, ROOM).pop().unwrap()), if stops { (vec!["quiet".to_string()], "P[stopped]".to_string()) } else { (vec!["answered".to_string()], "P(late): Assembled.".to_string()) });
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// … and what a bot has set with the word that nobody is to be told of its end (27): his answer that comes late is not told either; without that word it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_end_of_a_job_that_tells_nobody() {
    for (to, want) in [("none", 0), ("chat", 1)] {
        let (app, core, dir) = rig().await;
        let mut now = begin();
        let id = his(&app, S, None, now);
        put(&app, &format!("UPDATE bot_jobs SET result_to = '{to}'"));
        now = quarter(now) + 1_000;
        tick(&app, now).await;
        run(&app, &core, &mut now, 1).await;
        core.set(&chat(&app, ROOM, S), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
        run(&app, &core, &mut now, 2).await;
        put(&app, "UPDATE room_turns SET state = 'late' WHERE state = 'sent'");
        run(&app, &core, &mut now, 2).await;
        core.set(&chat(&app, ROOM, S), |c| { c.status = "working".into(); c.extra = json!({}); });
        core.end(&chat(&app, ROOM, S), "answered", "I found one.");
        run(&app, &core, &mut now, 3).await;
        assert_eq!((went(&app, id).await, told(&app, ROOM), pushes(&app).iter().filter(|p| p.contains("answers")).count()), (vec!["answered".to_string()], vec!["S(by schedule): A check of the queue".to_string(), "S(late): I found one.".into()], want), "{to}: {:?}", pushes(&app));
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// … a colleague who has asked on hears the word come back, and answers whoever called him; and a run that takes a message of the owner's over, which had waited for its bot, is no run to him: he answers in words. A press by hand waits for nothing the
/// owner has said himself a moment ago (20).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whose_words_are_waited_for() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let id = every(&app, "r1", "Digest", json!("lead")).await;
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    run(&app, &core, &mut now, 1).await;
    for (b, says) in [(P, "@sova: count and show"), (S, "Counting.\n@lira: check"), (L, "Right.")] { core.end(&chat(&app, ROOM, b), "answered", &format!("Yes.\n{says}")); run(&app, &core, &mut now, 2).await; }
    let w = words(&app, &core, ROOM, S);
    assert!(at_work(&app, &core, ROOM) == [S] && w.contains("Everyone you asked has finished") && w.contains("Always answer this in words, never with NO_REPLY.") && !w.contains("here it is allowed"), "{w}");
    for _ in 0..3 { all_say(&app, &core, &mut now, "Done.").await; }
    assert_eq!((state(&app, ROOM).0, went(&app, id).await), (State::Over, vec!["answered".to_string()]));
    // everybody is asked, and she asks the lead besides: he answers her in words
    of(change(&app, id, json!({ "asks": "all" })).await);
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "NO_REPLY");
    core.end(&chat(&app, ROOM, S), "answered", "There is one.\n@pilot: take a look");
    run(&app, &core, &mut now, 2).await;
    core.end(&chat(&app, ROOM, L), "answered", "NO_REPLY");
    run(&app, &core, &mut now, 2).await;
    let w = words(&app, &core, ROOM, P);
    assert!(at_work(&app, &core, ROOM) == [P] && w.contains("Sova asks you, as a colleague:") && w.contains("Always answer this in words, never with NO_REPLY."), "{w}");
    for _ in 0..3 { all_say(&app, &core, &mut now, "Done.").await; }
    // … he has called her, and the owner writes to somebody else in it: the word that comes back is asked by the owner now
    of(change(&app, id, json!({ "asks": "lead" })).await);
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@sova: take a look");
    run(&app, &core, &mut now, 2).await;
    say(&app, ROOM, "o0", "Lira, and you", &[L], now).unwrap();
    for _ in 0..2 { run(&app, &core, &mut now, 1).await; all_say_but(&app, &core, &mut now, P, "Done.").await; }
    let w = words(&app, &core, ROOM, P);
    assert!(at_work(&app, &core, ROOM) == [P] && w.contains("Everyone you asked has finished") && w.contains("Always answer this in words, never with NO_REPLY."), "{w}");
    for _ in 0..3 { all_say(&app, &core, &mut now, "Done.").await; }
    // his message to her waits for the limit of her sign-in, the others have gone on without her; the run asks her, and has both
    core.set(&chat(&app, ROOM, S), |c| c.extra = json!({ "limit_until": now + 10 * HOUR }));
    say(&app, ROOM, "o1", "How is the payment?", &[P, S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "Calling.\n@lira: take a look");
    now += 11 * MIN;
    run(&app, &core, &mut now, 3).await;
    for _ in 0..3 { all_say(&app, &core, &mut now, "Done.").await; }
    let t = turns(&app, ROOM).into_iter().find(|t| t.bot == S && t.is == Is::Late).unwrap();
    assert_eq!((t.given_at, state(&app, ROOM).0), (None, State::Over));
    of(change(&app, id, json!({ "asks": [S] })).await);
    core.set(&chat(&app, ROOM, S), |c| c.extra = json!({}));
    put(&app, &format!("UPDATE bot_jobs SET minute = {}", now / MIN));
    now = quarter(now + 2 * MIN);
    tick(&app, now).await;
    run(&app, &core, &mut now, 1).await;
    let w = words(&app, &core, ROOM, S);
    assert!(w.contains("This turn comes by the owner's schedule") && w.contains("Always answer this in words, never with NO_REPLY.") && w.contains("The owner writes in the room:\nHow is the payment?\n\nThe owner has this sent to the room by schedule:\nDigest"), "{w}");
    all_say(&app, &core, &mut now, "All right.").await;
    // by hand, right behind a word of his own
    say(&app, ROOM, "o2", "one", &[P], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "ok").await;
    put(&app, &format!("UPDATE room_feed SET at = {}", clock() - 5_000));
    assert_eq!(of(hand(&app, id, "k").await)["last"]["status"], "going");
    let _ = std::fs::remove_dir_all(dir);
}

/// A run that waits for somebody late may end behind the next one: the two quiet ones are one line all the same, the first; a third goes into it too. A limit of the sign-in is not in the way (13): the run goes and waits as a message does, and the
/// next one finds the room busy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_that_ends_behind_the_next_one() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let id = every(&app, "r1", "What is new?", json!("all")).await;
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    run(&app, &core, &mut now, 1).await;
    core.set(&chat(&app, ROOM, S), |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); });
    run(&app, &core, &mut now, 2).await;
    all_say_but(&app, &core, &mut now, S, "NO_REPLY").await;
    all_say_but(&app, &core, &mut now, S, "NO_REPLY").await;
    put(&app, "UPDATE room_turns SET state = 'late' WHERE state = 'sent'");
    run(&app, &core, &mut now, 1).await;
    for _ in 0..2 {
        now = quarter(now) + 1_000;
        tick(&app, now).await;
        assert_eq!(feed(&app, ROOM).pop().unwrap().asked, [P, L], "she is late still");
        for _ in 0..3 { run(&app, &core, &mut now, 1).await; all_say_but(&app, &core, &mut now, S, "NO_REPLY").await; }
    }
    assert_eq!((went(&app, id).await, grey(&app).1), (vec!["quiet".to_string(), "quiet".into(), "going".into()], vec![(4, 2)]));
    core.set(&chat(&app, ROOM, S), |c| { c.status = "working".into(); c.extra = json!({}); });
    core.end(&chat(&app, ROOM, S), "answered", "NO_REPLY");
    run(&app, &core, &mut now, 3).await;
    let last = runs(&app, id).await[0]["due"].clone();
    assert_eq!((grey(&app).1, feed(&app, ROOM).len(), &feed(&app, ROOM)[0].data["quiet"]["last"], runs(&app, id).await.iter().map(|r| r["line"].as_i64().unwrap()).collect::<Vec<_>>()), (vec![(1, 3)], 1, &last, vec![1, 1, 1]));
    // the limit
    of(change(&app, id, json!({ "asks": "lead" })).await);
    let until = now + 3 * HOUR;
    core.set(&chat(&app, ROOM, P), |c| c.extra = json!({ "limit_until": until }));
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    run(&app, &core, &mut now, 3).await;
    assert_eq!((turns(&app, ROOM).pop().unwrap().waits_for.as_deref(), state(&app, ROOM).0, went(&app, id).await[0].as_str()), (Some("limit"), State::Open, "going"));
    for _ in 0..30 { now += MIN; tick(&app, now).await; }
    assert_eq!(went(&app, id).await[..2], ["skipped busy", "going"]);
    now = until + 1;
    run(&app, &core, &mut now, 7).await;
    all_say(&app, &core, &mut now, "Got it.").await;
    assert_eq!(went(&app, id).await[1], "answered");
    let _ = std::fs::remove_dir_all(dir);
}

/// What a bot sets (26, 27, 28): asked for by the owner's own message the job is the room's — a note says so with its time, the answer says when it first runs and
/// nothing of the main chat —; asked by a colleague, in a run, behind the end of his turn, or for "common": his main chat, and he is told so. A room writes to no
/// channel, and has ten at most. He changes and cancels his own from any chat of his; the owner's schedules of his rooms he reads in his list and may not touch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_bot_sets_at_the_owners_word() {
    let (app, core, dir) = rig().await;
    bots_with(&app, 1, "chat_session", json!("c0000000-0000-4000-8000-b1b2c3d4e5f6"));
    let mut now = begin();
    let owners = every(&app, "r1", "Digest", json!("lead")).await;
    put(&app, "UPDATE bot_jobs SET enabled = 0");
    let ask = |app: &Arc<App>, chat: &str, data: Value, at: i64| -> Result<Value, String> {
        let b = crate::bots::one(app, S).unwrap();
        match botjobs::decide(app, &b, botjobs::SET, (chat, at), &data, at) { Ok(d) => Ok(botjobs::act(app, &b, botjobs::SET, &d, at)), Err(e) => Err(format!("{}{}", e.0, e.1.map(|l| format!(" {l}")).unwrap_or_default())) }
    };
    let what = json!({ "name": "A check of the queue", "text": "Look at the queue", "schedule": "15 * * * *" });
    say(&app, ROOM, "o1", "Sova, look at the queue every hour", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let c = chat(&app, ROOM, S);
    let v = ask(&app, &c, what.clone(), now + 5).unwrap();
    let id = v["job"].as_i64().unwrap();
    let j = job(&app, id).unwrap();
    assert_eq!((v.get("main_chat"), v["next"].as_str().unwrap().ends_with(":15"), j.room.as_str(), j.bot.as_str(), j.made_by.as_str(), j.asks.as_str(), j.chat), (None, true, ROOM, S, "bot", format!("[\"{S}\"]").as_str(), None));
    let l = body(&app).await["lines"][1].clone();
    assert_eq!((l["kind"].as_str(), l["code"].as_str(), l["bot"].as_str(), l["request"].as_i64(), l["words"].as_str(), &l["job"]), (Some("note"), Some("job"), Some(S), Some(1), Some("Sova puts into the schedule: “A check of the queue”"), &json!({ "id": id, "name": "A check of the queue", "cron": "15 * * * *", "at": null })));
    assert_eq!((body(&app).await["live"]["jobs"].clone()["asleep"].clone(), of(new(&app, json!({ "rid": "x", "text": "one", "asks": "lead", "schedule": "0 9 * * *" })).await)["id"].as_i64().is_some()), (json!([id]), true));
    // where else it goes
    let main = |v: &Value| v["main_chat"] == true && job(&app, v["job"].as_i64().unwrap()).is_some_and(|j| j.room.is_empty() && j.chat.is_none());
    let mut common = what.clone(); common["where"] = json!("common");
    assert!(main(&ask(&app, &c, common, now + 5).unwrap()), "he was asked to");
    let mut channels = what.clone(); channels["result_to"] = json!("channels");
    assert_eq!(ask(&app, &c, channels, now + 5), Err("no_channel".into()));
    let mut once = what.clone(); once["schedule"] = Value::Null; once["minutes"] = json!(30); once["result_to"] = json!("none"); once["where"] = json!("here");
    let v = ask(&app, &c, once, now + 6).unwrap();
    let o = job(&app, v["job"].as_i64().unwrap()).unwrap();
    assert_eq!((o.room.as_str(), o.result_to.as_str(), feed(&app, ROOM).pop().unwrap().data["job"]["at"].as_i64()), (ROOM, "none", o.at.map(|a| a / 1000)));
    core.end(&c, "answered", "Done: the first time at :15.");
    run(&app, &core, &mut now, 2).await;
    assert!(main(&ask(&app, &c, what.clone(), now + 60_000).unwrap()), "behind the end of his turn: a worker has reported");
    assert!(ask(&app, &c, what.clone(), now - 15_000).unwrap().get("main_chat").is_none(), "asked in it, and heard of later");
    // a colleague's ask, a run, a run the owner has joined from another turn
    say(&app, ROOM, "o2", "Pilot, call Sova", &[P], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    core.end(&chat(&app, ROOM, P), "answered", "@sova: look at the queue every hour");
    run(&app, &core, &mut now, 2).await;
    assert_eq!(at_work(&app, &core, ROOM), [S]);
    assert!(main(&ask(&app, &c, what.clone(), now + 5).unwrap()));
    all_say(&app, &core, &mut now, "ok").await;
    all_say(&app, &core, &mut now, "ok").await;
    put(&app, &format!("UPDATE bot_jobs SET enabled = id = {owners}, asks = '[\"{S}\"]' WHERE made_by = 'owner'"));
    now = quarter(now) + 3 * MIN;
    tick(&app, now).await;
    run(&app, &core, &mut now, 1).await;
    assert!(main(&ask(&app, &c, what.clone(), now + 5).unwrap()), "a schedule breeds no schedules");
    say(&app, ROOM, "o3", "Lira, and you", &[L], now).unwrap();
    assert!(main(&ask(&app, &c, what.clone(), now + 7).unwrap()), "nor when the owner writes to somebody else in it");
    // his own he changes and cancels, the owner's he reads: from his main chat too
    let b = crate::bots::one(&app, S).unwrap();
    let main_chat = b.chat_session.clone().unwrap();
    let lines = feed(&app, ROOM).len();
    assert_eq!(ask(&app, &main_chat, json!({ "job": id, "text": "Otherwise" }), now).unwrap()["job"], id);
    assert_eq!((job(&app, id).unwrap().room.as_str(), job(&app, id).unwrap().text.as_str(), feed(&app, ROOM).len()), (ROOM, "Otherwise", lines));
    ask(&app, &c, json!({ "job": id, "schedule": "45 * * * *", "where": "here" }), now + 8).unwrap();
    assert_eq!((job(&app, id).unwrap().room.as_str(), end_of(&app)), (ROOM, "note S: job".to_string()), "another time is said");
    assert_eq!((ask(&app, &c, json!({ "job": owners, "text": "Mine" }), now), botjobs::decide(&app, &b, botjobs::CANCEL, (&c, now), &json!({ "job": owners }), now).err().map(|e| e.0)), (Err("not_yours".into()), Some("not_yours")));
    let Json(copy) = botjobs::list(Of(app.clone()), Path(S.into())).await.unwrap_or_else(|e| panic!("{}", e.1));
    let mine = copy["jobs"].as_array().unwrap().iter().find(|j| j["job"] == id).unwrap().clone();
    assert_eq!((mine["room"].as_str(), mine["room_name"].as_str(), copy["jobs"].as_array().unwrap().iter().any(|j| j["job"] == owners)), (Some(ROOM), Some("Release 1.4"), false), "the owner's list of his jobs names the room");
    rj::copies(&app);
    let file = || core.files.lock().unwrap().iter().find(|(k, _)| k.ends_with("sova/jobs.json")).and_then(|(_, t)| serde_json::from_str::<Value>(t).ok());
    for _ in 0..5_000 { if file().is_some_and(|f| f["jobs"].as_array().unwrap().iter().any(|j| j["job"] == owners) && f["jobs"].as_array().unwrap().iter().any(|j| j["text"] == "Otherwise")) { break } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }
    let f = file().unwrap();
    let of_file = |n: i64| f["jobs"].as_array().unwrap().iter().find(|j| j["job"] == n).unwrap().clone();
    assert_eq!((of_file(owners)["made_by"].as_str(), of_file(owners)["where"].as_str(), of_file(owners)["room"].as_str(), of_file(id)["where"].as_str()), (Some("owner"), Some("room"), Some("Release 1.4"), Some("room")));
    assert!(botjobs::decide(&app, &b, botjobs::CANCEL, (&main_chat, now), &json!({ "job": id }), now).map(|d| botjobs::act(&app, &b, botjobs::CANCEL, &d, now)).is_ok() && job(&app, id).is_none());
    // the room is full
    for k in 0..10 { let _ = new(&app, json!({ "rid": format!("f{k}"), "text": "one", "asks": "lead", "schedule": "0 9 * * *" })).await; }
    all_say(&app, &core, &mut now, "ok").await;
    for _ in 0..4 { all_say(&app, &core, &mut now, "ok").await; }
    say(&app, ROOM, "o4", "Sova, one more", &[S], now).unwrap();
    run(&app, &core, &mut now, 2).await;
    assert_eq!(ask(&app, &c, what, now + 5), Err("limit room_jobs".into()));
    let _ = std::fs::remove_dir_all(dir);
}

/// "Let it wake" (4): with the text and the time the form shows — the owner's word from now on, asked of the same bot, and it wakes; with others nothing is
/// written, and the job as it is comes back. "Run now" (20): the same press is one run, also of one that is switched off or over; a term that has come is run by
/// it. One whose bot is out of the room stands (29): no skips, no press; he is back, and it goes from that minute.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn let_it_wake_run_it_now_and_one_who_is_out() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let id = his(&app, S, None, now);
    let (text, cron) = ("Look at the queue. If it is empty, say nothing", "*/15 * * * *");
    for b in [json!({ "mine": true, "text": "Something else", "schedule": cron }), json!({ "mine": true, "text": text, "schedule": "0 * * * *" }), json!({ "mine": true, "text": text, "at": "2030-01-01 09:00" })] {
        let e = no(change(&app, id, b).await);
        assert_eq!((e.0, e.1["why"].as_str(), e.1["error"].as_str(), &e.1["job"]), (409, Some("job"), Some("The bot has changed this job. Read the new text and decide again"), &list(&app).await["jobs"][0]));
    }
    assert_eq!((job(&app, id).unwrap().made_by.as_str(), no(change(&app, id, json!({ "asks": "all" })).await).1["field"].as_str(), no(change(&app, id, json!({ "mine": true })).await).0), ("bot", Some("asks"), 400));
    of(hand(&app, id, "k0").await);
    put(&app, "UPDATE bot_jobs SET result_to = 'none'");
    let v = of(change(&app, id, json!({ "mine": true, "text": text, "schedule": cron })).await);
    assert_eq!((v["made_by"].as_str(), v["bot"].as_str(), v["name"].as_str(), &v["asks"], body(&app).await["live"]["jobs"]["asleep"].clone(), num(&app, "SELECT COUNT(*) FROM bot_job_runs WHERE bot = ''")), (Some("owner"), Some(""), Some("A check of the queue"), &json!([S]), json!([]), 1));
    assert_eq!(job(&app, id).unwrap().result_to, "chat", "his is told as any of his, whatever the bot was asked");
    assert_eq!(of(change(&app, id, json!({ "mine": true, "text": text, "schedule": cron })).await), v, "a second press");
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "ok").await;
    core.stopped.store(true, SeqCst); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "stopped", now);
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    assert_eq!((feed(&app, ROOM).pop().unwrap().kind.as_str(), turns(&app, ROOM).pop().unwrap().bot.as_str(), num(&app, "SELECT COUNT(*) FROM bot_inbox WHERE why = 'waking'")), ("owner", S, 1));
    core.stopped.store(false, SeqCst); core.show(&app); app.bots.inbox.since.lock().unwrap().insert(WS.into(), 0);
    run(&app, &core, &mut now, 3).await;
    all_say(&app, &core, &mut now, "ok").await;
    assert_eq!(pushes(&app).len(), 2, "its end is told: {:?}", pushes(&app));
    // (another text of his is another name)
    assert_eq!(of(change(&app, id, json!({ "text": "Is the queue empty?" })).await)["name"], "Is the queue empty?");
    // by hand
    of(change(&app, id, json!({ "enabled": false })).await);
    let had = num(&app, "SELECT COUNT(*) FROM room_requests");
    let (a, b) = tokio::join!(hand(&app, id, "k1"), hand(&app, id, "k1"));
    assert_eq!((of(a)["last"]["how"].as_str(), of(b)["last"]["how"].as_str(), of(hand(&app, id, "k1").await)["enabled"].as_bool(), num(&app, "SELECT COUNT(*) FROM room_requests") - had), (Some("now"), Some("now"), Some(false), 1));
    assert_eq!((no(hand(&app, id, "k2").await).1["reason"].as_str(), no(hand(&app, id, "../x").await).1["field"].as_str(), no(hand(&app, 999, "k").await).1["why"].as_str()), (Some("busy"), Some("key"), Some("gone_job")));
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "ok").await;
    let once = his(&app, S, Some(clock() - HOUR), now);
    of(hand(&app, once, "k3").await);
    assert!(job(&app, once).unwrap().done, "its term had come");
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "ok").await;
    assert_eq!((tick(&app, now).await, went(&app, once).await.len(), of(hand(&app, once, "k4").await)["done"].as_bool()).2, Some(true), "over, and run on trial");
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "ok").await;
    // who is out
    let id = his(&app, L, None, now);
    put(&app, &format!("UPDATE room_members SET left_at = {now} WHERE bot = '{L}'"));
    let l = list(&app).await["jobs"].as_array().unwrap().iter().find(|j| j["id"] == id).unwrap().clone();
    let v = body(&app).await["live"]["jobs"].clone();
    assert_eq!((l["held"].as_str(), &l["next"], v["on"].as_i64(), v["held"].as_i64(), &v["next"]), (Some("out"), &Value::Null, Some(1), Some(1), &Value::Null));
    assert_eq!(no(hand(&app, id, "k5").await), (409, json!({ "error": "Lira is not in the room", "why": "not_now", "reason": "out", "bot": L })));
    let from = now;
    while now < from + 2 * HOUR { now += 4 * MIN; tick(&app, now).await; }
    assert_eq!((went(&app, id).await.len(), feed(&app, ROOM).iter().filter(|l| l.kind == "job" && l.bot == L).count()), (0, 0));
    // (the service was down while he was away, and he is back before its first look)
    put(&app, "UPDATE bot_jobs SET minute = minute - 600");
    now = quarter(now) + 5 * MIN;
    put(&app, &format!("UPDATE room_members SET left_at = NULL, joined_at = {now} WHERE bot = '{L}'"));
    tick(&app, now + 1_000).await;
    assert_eq!(went(&app, id).await.len(), 0, "from this minute");
    tick(&app, quarter(now)).await;
    assert_eq!(went(&app, id).await, ["going"]);
    let _ = std::fs::remove_dir_all(dir);
    // … and what was to go once while she was away does not go when she is back: its time was not hers
    let (app, _core, dir) = rig().await;
    let now = begin();
    let (gone, comes) = (his(&app, L, Some(now + HOUR), now), his(&app, L, Some(now + 6 * DAY), now));
    put(&app, &format!("UPDATE room_members SET left_at = {now} WHERE bot = '{L}'"));
    for h in 0..120 { tick(&app, now + h * HOUR + 1).await; }
    put(&app, &format!("UPDATE room_members SET left_at = NULL, joined_at = {} WHERE bot = '{L}'", now + 120 * HOUR));
    tick(&app, now + 120 * HOUR + 15_000).await;
    assert_eq!((feed(&app, ROOM).len(), went(&app, gone).await, job(&app, gone).unwrap().done, skips(&app).len(), job(&app, comes).unwrap().done), (0, vec!["skipped out".to_string()], true, 0, false));
    tick(&app, now + 6 * DAY + 1).await;
    assert_eq!(went(&app, comes).await, ["going"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// The room is deleted (30): its schedules go with their history, none of them to a main chat, and the bots' files say so. A bot is deleted: his own go, the owner's stay, and one that asked him asks the lead. The workspace is gone: nothing goes, and
/// nobody hears of it every quarter of an hour.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bot_the_workspace_and_the_room_are_deleted() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let (own, asks) = (his(&app, S, None, now), every(&app, "r1", "Sova?", json!([S])).await);
    of(hand(&app, own, "k").await);
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "ok").await;
    let mut rx = app.hub.frames();
    let _ = crate::bots::delete(Of(app.clone()), Path(S.to_string())).await.unwrap();
    let last = std::iter::from_fn(|| rx.try_recv().ok()).filter(|f| f["kind"] == "bot_room").count();
    assert!(job(&app, own).is_none() && job(&app, asks).is_some() && last > 1, "the page reads the schedule behind the deletion of his jobs, not between that and his leaving: {last}");
    now = quarter(now) + 3 * MIN;
    tick(&app, now).await;
    assert_eq!((feed(&app, ROOM).pop().unwrap().asked, went(&app, asks).await), (vec![P.to_string()], vec!["going".to_string()]));
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "ok").await;
    let (had, n) = (skips(&app).len(), feed(&app, ROOM).len());
    app.hub.set_projects(vec![json!({ "name": "fern-shop", "status": "running", "hub": true, "sessions": [], "ptys": [] })]);
    for _ in 0..8 { now += 5 * MIN; tick(&app, now).await; }
    assert_eq!((skips(&app).len(), feed(&app, ROOM).len(), no(hand(&app, asks, "k2").await).1["why"].as_str(), no(new(&app, json!({ "rid": "r2", "text": "one", "asks": "lead", "schedule": "0 9 * * *" })).await).1["why"].as_str()), (had, n, Some("workspace_gone"), Some("workspace_gone")));
    app.hub.set_projects(vec![]);
    core.show(&app);
    his(&app, L, None, now);
    assert!(roomrun::remove(&app, ROOM, now).unwrap());
    assert_eq!((num(&app, "SELECT COUNT(*) FROM bot_jobs"), num(&app, "SELECT COUNT(*) FROM bot_job_runs"), num(&app, "SELECT COUNT(*) FROM bot_requests")), (0, 0, 0));
    assert_eq!(match rj::list(Of(app.clone()), Path(ROOM.into())).await { Ok(_) => String::new(), Err(e) => e.1["why"].as_str().unwrap().to_string() }, "gone");
    tick(&app, now + Q).await;
    let _ = std::fs::remove_dir_all(dir);
    // nobody is left in the room: nothing goes, and a press says so
    let (app, _core, dir) = rig().await;
    let id = every(&app, "r1", "Digest", json!("lead")).await;
    put(&app, "UPDATE room_members SET left_at = 1");
    let due = quarter(begin());
    for k in 0..20 { tick(&app, due + k * MIN).await; }
    assert_eq!((went(&app, id).await.len(), no(hand(&app, id, "k").await).1["why"].as_str(), no(new(&app, json!({ "rid": "r2", "text": "one", "asks": "lead", "schedule": "0 9 * * *" })).await).1["why"].as_str()), (0, Some("empty"), Some("empty")));
    let _ = std::fs::remove_dir_all(dir);
}

/// What the bots read of the schedule in the file of their jobs: the owner's of each room they are in, as it is now — set, changed, run, how it ended —; one who has left the room, and everybody once it is gone, has it no more. The owner's page of a
/// bot hears that a run of what he has set in a room has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_bots_read_of_the_schedule() {
    let (app, core, dir) = rig().await;
    let of_file = |b: &str| core.files.lock().unwrap().iter().find(|(k, _)| k.ends_with(&format!("{b}/jobs.json"))).and_then(|(_, t)| serde_json::from_str::<Value>(t).ok()).map(|v| v["jobs"].as_array().unwrap().iter().map(|j| format!("{} {} {} {}", j["made_by"].as_str().unwrap(), j["room"].as_str().unwrap_or("-"), j["text"].as_str().unwrap(), j["last"]["turn"].as_str().or(j["last"]["status"].as_str()).unwrap_or("-"))).collect::<Vec<_>>());
    macro_rules! reads { ($want:expr) => {{ let want: [&[&str]; 3] = $want; for _ in 0..10_000 { if ["pilot", "sova", "lira"].iter().zip(&want).all(|(b, w)| of_file(b).is_some_and(|f| f == *w)) { break } tokio::time::sleep(std::time::Duration::from_millis(1)).await; } assert_eq!(["pilot", "sova", "lira"].map(|b| of_file(b).unwrap_or_default()), want.map(|w| w.iter().map(|s| s.to_string()).collect::<Vec<_>>())); }} }
    let mut now = begin();
    let id = every(&app, "r1", "Digest", json!("lead")).await;
    reads!([&["owner Release 1.4 Digest -"], &["owner Release 1.4 Digest -"], &["owner Release 1.4 Digest -"]]);
    of(change(&app, id, json!({ "text": "Results" })).await);
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "NO_REPLY").await;
    put(&app, "UPDATE bot_jobs SET enabled = 0");
    his(&app, S, None, now);
    put(&app, "UPDATE room_members SET left_at = 5 WHERE bot = 'c1b2c3d4e5f6'");
    tick(&app, now + 1).await;
    reads!([&["owner Release 1.4 Results quiet"], &["bot Release 1.4 Look at the queue. If it is empty, say nothing -", "owner Release 1.4 Results quiet"], &[]]);
    now = quarter(now) + 1_000;
    tick(&app, now).await;
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "Got it.").await;
    let mut rx = app.hub.frames();
    tick(&app, now).await;
    assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|f| f["kind"] == "bot_jobs" && f["bot"] == S));
    assert!(roomrun::remove(&app, ROOM, now).unwrap());
    tick(&app, now + 1).await;
    reads!([&[], &[], &[]]);
    let _ = std::fs::remove_dir_all(dir);
}

/// The clock of the owner (5): the minute that is shown twice when the clocks go back fires once, the one that is skipped when they go forward not at all that day;
/// "0 9" is nine of his clock on either side; another zone counts from now on, and brings nothing of the past.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_clocks_of_autumn_and_of_spring() {
    let (app, _core, dir) = rig().await;
    zone(&app, "Europe/Berlin");
    let (a, b) = (every(&app, "r1", "At night", json!("lead")).await, every(&app, "r2", "In the morning", json!([S])).await);
    let ms = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis();
    for (from, to, night, morning) in [("2027-10-30T12:00:00Z", "2027-11-01T12:00:00Z", vec!["2027-10-31T00:30:00Z", "2027-11-01T01:30:00Z"], vec!["2027-10-31T08:00:00Z", "2027-11-01T08:00:00Z"]),
        ("2028-03-25T12:00:00Z", "2028-03-27T12:00:00Z", vec!["2028-03-27T00:30:00Z"], vec!["2028-03-26T07:00:00Z", "2028-03-27T07:00:00Z"])] {
        put(&app, &format!("UPDATE bot_jobs SET minute = {}, cron = CASE id WHEN {a} THEN '30 2 * * *' ELSE '0 9 * * *' END", ms(from) / MIN));
        put(&app, "DELETE FROM bot_job_runs"); put(&app, "DELETE FROM room_feed");
        let mut t = ms(from);
        while t < ms(to) { t += 3 * MIN; rj::fire(&app, t).await; put(&app, "UPDATE room_requests SET state = 'over', told = 2 WHERE state = 'open'"); put(&app, "UPDATE room_turns SET state = 'done'"); }
        let dues = |n: i64| app.store.read(|c| Ok(c.prepare("SELECT due FROM bot_job_runs WHERE job = ?1 AND status = 'posted' ORDER BY due")?.query_map([n], |r| r.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)).unwrap();
        assert_eq!((dues(a), dues(b)), (night.iter().map(|s| ms(s)).collect(), morning.iter().map(|s| ms(s)).collect()), "{from}");
    }
    // he flies to the west: nine o'clock there is still to come today — to the east: it is past, and tomorrow is the next
    let t = ms("2028-03-27T12:00:00Z");
    for (z, next) in [("America/New_York", "2028-03-27T13:00:00Z"), ("Asia/Tokyo", "2028-03-28T00:00:00Z")] {
        put(&app, &format!("UPDATE bot_jobs SET minute = {}", t / MIN));
        zone(&app, z);
        put(&app, "DELETE FROM bot_job_runs"); put(&app, "DELETE FROM room_feed");
        let mut at = t;
        while at < ms(next) + 2 * MIN { at += 3 * MIN; rj::fire(&app, at).await; put(&app, "UPDATE room_requests SET state = 'over', told = 2 WHERE state = 'open'"); put(&app, "UPDATE room_turns SET state = 'done'"); }
        assert_eq!(app.store.read(|c| Ok(c.prepare("SELECT due FROM bot_job_runs WHERE job = ?1")?.query_map([b], |r| r.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)).unwrap(), [ms(next)], "{z}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// What the owner's list of a bot's jobs shows of one he has set in a room, and what it does with it: where it is, how its runs ended in the words that list has,
/// "Run now" by the rules of the room, the switch, the deletion — each heard by the page of the room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_of_a_room_in_the_list_of_its_bot() {
    let (app, core, dir) = rig().await;
    let mut now = begin();
    let id = his(&app, S, None, now);
    let path = || Path((S.to_string(), id));
    macro_rules! ok { ($r:expr) => { match $r { Ok(v) => v, Err(e) => panic!("{} {}", e.0, e.1) } } }
    let runs = |app: &Arc<App>| { let app = app.clone(); async move { let Json(v) = ok!(botjobs::runs(Of(app), Path((S.to_string(), id))).await); v["runs"].as_array().unwrap().iter().map(|r| format!("{} {} {}", r["status"].as_str().unwrap(), r["kind"].as_str().unwrap_or("-"), r["turn"].as_str().unwrap_or("-"))).collect::<Vec<_>>() } };
    let mut rx = app.hub.frames();
    let mut heard = || { let mut n = 0; while let Ok(f) = rx.try_recv() { if f["kind"] == "bot_room" { n += 1; } } n > 0 };
    let Json(v) = ok!(botjobs::run_now(Of(app.clone()), path()).await);
    assert_eq!((v["how"].as_str(), v["status"].as_str(), feed(&app, ROOM).len(), heard()), (Some("now"), Some("delivered"), 1, true), "in the room, not in his main chat");
    let e = botjobs::run_now(Of(app.clone()), path()).await.unwrap_err();
    assert_eq!((e.0.as_u16(), e.1), (409, json!({ "error": "The room is busy: the bots are still answering", "kind": "room_busy" })));
    run(&app, &core, &mut now, 1).await;
    all_say(&app, &core, &mut now, "NO_REPLY").await;
    now = quarter(now) + 1_000;
    say(&app, ROOM, "o1", "one", &[L], now).unwrap();
    for k in 0..9 { tick(&app, now + k * MIN).await; }
    assert_eq!(runs(&app).await, ["skipped room_busy -", "delivered - quiet"]);
    let Json(l) = ok!(botjobs::list(Of(app.clone()), Path(S.to_string())).await);
    let j = &l["jobs"][0];
    assert_eq!((j["room"].as_str(), j["room_name"].as_str(), &j["last"]["kind"], crate::botjobs::summary(&app, &crate::bots::one(&app, S).unwrap())["count"].as_i64()), (Some(ROOM), Some("Release 1.4"), &json!("room_busy"), Some(1)));
    heard();
    let Json(v) = ok!(botjobs::update(Of(app.clone()), path(), Json(json!({ "enabled": false, "text": "Otherwise", "chat": null }))).await);
    assert_eq!((v["enabled"].as_bool(), v["text"].as_str(), v["room"].as_str(), heard()), (Some(false), Some("Otherwise"), Some(ROOM), true));
    assert_eq!(botjobs::update(Of(app.clone()), path(), Json(json!({ "result_to": "channels" }))).await.unwrap_err().1, "this is a room's job: its answer comes to the room and does not go to the channels");
    ok!(botjobs::remove(Of(app.clone()), path()).await);
    assert!(heard() && job(&app, id).is_none() && num(&app, "SELECT COUNT(*) FROM bot_job_runs") == 0);
    let _ = std::fs::remove_dir_all(dir);
}

/// The bodies of the schedule as the service gives them (`--nocapture` prints them, as `the_bodies_the_page_reads` does its own): a schedule of the owner's with a run that is answered, one a bot has set that has gone quietly, one that fires once and
/// is switched off; the refusals with something beside them; the room round it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bodies_of_the_schedule() {
    let (app, core, dir) = rig().await;
    let show = |what: &str, v: &Value| println!("### {what}\n{}\n", serde_json::to_string(v).unwrap());
    let mut now = begin();
    say(&app, ROOM, "o1", "Sova, look at the queue of payouts every hour", &[S], now).unwrap();
    run(&app, &core, &mut now, 1).await;
    let (b, c) = (crate::bots::one(&app, S).unwrap(), chat(&app, ROOM, S));
    let d = botjobs::decide(&app, &b, botjobs::SET, (&c, now), &json!({ "name": "A check of the queue of payouts", "text": "Look at the queue of payouts", "schedule": "*/15 * * * *" }), now).unwrap_or_else(|e| panic!("{e:?}"));
    let sets = botjobs::act(&app, &b, botjobs::SET, &d, now)["job"].as_i64().unwrap();
    all_say(&app, &core, &mut now, "Done.").await;
    let id = every(&app, "r1", "Put together the digest for yesterday", json!("lead")).await;
    for k in 0..4 { now = quarter(now) + 3 * MIN; tick(&app, now).await; run(&app, &core, &mut now, 1).await; all_say(&app, &core, &mut now, if k == 1 { "Got it." } else { "NO_REPLY" }).await; tick(&app, now).await; run(&app, &core, &mut now, 1).await; all_say(&app, &core, &mut now, "NO_REPLY").await; }
    show("RoomJob", &of(new(&app, json!({ "rid": "r2", "text": "@Sova, remind us to freeze the branch", "asks": [S], "at": "2027-06-01 18:00" })).await));
    show("RoomRuns", &json!({ "runs": runs(&app, id).await }));
    show("RoomJobs", &list(&app).await);
    show("Refusal 400 job", &no(new(&app, json!({ "rid": "r3", "text": "x", "asks": "lead", "schedule": "* * * * *" })).await).1);
    show("Refusal 409 job", &no(change(&app, sets, json!({ "mine": true, "text": "x", "schedule": "0 * * * *" })).await).1);
    say(&app, ROOM, "o2", "one", &[], now).unwrap();
    show("Refusal 409 not_now", &no(hand(&app, id, "k").await).1);
    show("Refusal 404 gone_job", &no(change(&app, 999, json!({ "enabled": false })).await).1);
    for k in 0..7 { of(new(&app, json!({ "rid": format!("m{k}"), "text": "one", "asks": "all", "schedule": "0 9 * * *" })).await); }
    show("Refusal 409 jobs", &no(new(&app, json!({ "rid": "m9", "text": "one", "asks": "all", "schedule": "0 9 * * *" })).await).1);
    let v = of(crate::roomapi::get(Of(app.clone()), Path(ROOM.into()), Query(Default::default())).await);
    show("RoomOpen, with a schedule", &v);
    let kinds: Vec<String> = v["lines"].as_array().unwrap().iter().map(|l| format!("{}{}", l["code"].as_str().unwrap_or(l["kind"].as_str().unwrap()), if l["quiet"].is_null() { "" } else { " grey" })).collect();
    assert!(["owner grey", "job grey", "job", "owner"].iter().all(|k| kinds.iter().any(|x| x == k)), "{kinds:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The page without the one thing that moves by itself, the clock of this machine: when the next run is.
pub(super) fn still(mut v: Value) -> Value { v["live"]["jobs"]["next"] = Value::Null; v }
/// Whoever is in a turn a run has brought, and may keep silent in it.
fn may_be_silent(app: &App, core: &Core) -> Vec<String> { let t = turns(app, ROOM); at_work(app, core, ROOM).into_iter().filter(|b| t.iter().any(|t| t.bot == *b && t.hush && t.is != Is::Done) && core.chats.lock().unwrap()[&chat(app, ROOM, b)].status == "working").collect() }
/// How the runs of the jobs `of` stand once the room is at rest: every one has ended; a minute is one run; a grey line stands for itself and those that went into it, the last of them is the minute it names; two grey ones of a job have something
/// between them; nothing is hidden but what went into another line, the notes of a run that ended quietly, the line of one that was declined.
async fn at_rest(app: &Arc<App>, of: &[i64], show: &dyn Fn() -> String) -> Vec<Value> {
    let mut out = vec![];
    for j in of {
        let all = runs(app, *j).await;
        let mut dues: Vec<i64> = all.iter().filter(|r| r["how"] == "schedule" && r["status"] != "skipped").map(|r| r["due"].as_i64().unwrap()).collect();
        let k = dues.len(); dues.sort_unstable(); dues.dedup();
        assert_eq!(dues.len(), k, "a minute twice: {}", show());
        for r in &all { assert!(r["status"] != "going" && (r["status"] == "skipped") == (r["line"] == 0), "{r} {}", show()); }
        assert_eq!(num(app, &format!("SELECT COALESCE((SELECT last_run FROM bot_jobs WHERE id = {j}), 0) - COALESCE((SELECT MAX(id) FROM bot_job_runs WHERE job = {j}), 0)")), 0, "the last run is another one: {}", show());
        out.extend(all);
    }
    type Row = (i64, Option<i64>, i64, Option<i64>, Option<i64>, Option<i64>);
    let all: Vec<Row> = app.store.read(|c| Ok(c.prepare("SELECT n, json_extract(data, '$.job.id'), json_extract(data, '$.job.due'), json_extract(data, '$.quiet.times'), json_extract(data, '$.quiet.last'), json_extract(data, '$.into') FROM room_feed WHERE rid LIKE 'job:%' ORDER BY n")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?.collect::<rusqlite::Result<_>>()?)).unwrap();
    for g in all.iter().filter(|x| x.3.is_some() && x.5.is_none()) {
        let own: Vec<&Row> = all.iter().filter(|x| x.0 == g.0 || x.5 == Some(g.0)).collect();
        assert_eq!((g.3, g.4), (Some(own.len() as i64), own.iter().map(|x| x.2).max()), "line {}: {}", g.0, show());
    }
    let mut near: Vec<i64> = vec![];
    for l in feed(app, ROOM) { if l.data["quiet"].is_null() { near.clear(); continue } let id = l.data["job"]["id"].as_i64().unwrap(); assert!(!near.contains(&id), "two grey lines of one job side by side: {}", show()); near.push(id); }
    let odd = "SELECT COUNT(*) FROM room_feed f WHERE hid = 1 AND NOT (kind = 'note' AND json_extract(data, '$.code') IN ('quiet', 'waits') AND request IN (SELECT request FROM room_feed WHERE rid LIKE 'job:%')) AND json_extract(data, '$.into') IS NULL AND NOT (rid LIKE 'job:%' AND request NOT IN (SELECT request FROM bot_job_runs WHERE request IS NOT NULL))";
    assert_eq!(num(app, odd), 0, "{}", show());
    out
}
/// A schedule beside everything else that goes on in a room (`one_life` of roomrig.rs): the owner's every quarter of an hour, one a bot has set between them.
pub(super) struct Beside { of: [i64; 2] }
impl Beside {
    pub(super) async fn new(app: &Arc<App>, die: &mut dyn FnMut(u64) -> u64, now: i64) -> Beside {
        let asks = [json!("all"), json!("lead"), json!([S, L])][die(3) as usize].clone();
        let of = [every(app, "r1", "What is new?", asks).await, his(app, [P, S][die(2) as usize], None, now)];
        put(app, &format!("UPDATE bot_jobs SET minute = {}", now / MIN));
        put(app, &format!("UPDATE bot_jobs SET cron = '7,22,37,52 * * * *' WHERE id = {}", of[1]));
        Beside { of }
    }
    /// One step of it: a quarter comes, a press by hand, a switch, a bot who has nothing to say; and the clock looks, now and then twice at once.
    pub(super) async fn step(&mut self, app: &Arc<App>, core: &Core, die: &mut dyn FnMut(u64) -> u64, now: &mut i64) -> Option<&'static str> {
        let j = self.of[die(2) as usize];
        let did = match die(20) {
            0..=2 => { *now = quarter(*now) + 1_000 + die(4) as i64 * 2 * MIN; Some("a quarter came") }
            3 => rj::by_hand(app, &job(app, j).unwrap(), &format!("k{}", *now), *now).await.is_ok_and(|w| w.is_none()).then_some("run by hand"),
            4 => { let on = job(app, j).unwrap().enabled; of(change(app, j, json!({ "enabled": !on })).await); put(app, &format!("UPDATE bot_jobs SET minute = {} WHERE id = {j}", *now / MIN)); Some("switched") }
            5..=11 => { let w = may_be_silent(app, core); if w.is_empty() { None } else { core.end(&chat(app, ROOM, &w[die(w.len() as u64) as usize]), "answered", "NO_REPLY"); Some("nothing to say") } }
            _ => None,
        };
        if die(3) == 0 { tokio::join!(rj::fire(app, *now), rj::fire(app, *now + 1)); } else { rj::fire(app, *now).await; }
        did
    }
    /// What has become of it when the room is at rest; the ends its runs have met.
    pub(super) async fn well(&self, app: &Arc<App>, show: &dyn Fn() -> String) -> Vec<&'static str> {
        at_rest(app, &self.of, show).await.iter().map(|r| match r["status"].as_str().unwrap() { "answered" => "a run: answered", "quiet" => "a run: quiet", "failed" => "a run: failed", "stopped" => "a run: stopped", "stands" => "a run: stands", _ => "a run: skipped" }).collect()
    }
}

/// Random lives of a room with a schedule, over the real modules: the owner's every quarter of an hour, a bot's own, messages, ■, "Continue", bots who keep silent,
/// answer, call each other, fail or wait, a pause, a workspace that stops, a press by hand, a schedule switched off and on, given another time and other bots,
/// deleted and set anew, a bot who is taken out of the room, at work too, and comes back, the talk begun anew, other instructions and another name for the room, a
/// worker, a command left running that has something to say later, a clock that is set back, two ticks at once, a service that is started anew or dies at any
/// await; files go with his messages and come with the runs, and what must be true of them files.rs says (`Bag`): with a file nobody has kept silent. Then
/// everything is well, and the next quarter goes. A minute is one run; every run has ended; a grey line stands for as many runs as were folded into it, and nothing
/// else is hidden; what the owner is told of skips keeps its day; a page that is open hears of everything it shows. `FROM`, `LIVES` — as of the lives of
/// roomrig.rs; `PLAY` tells a life step by step.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whatever_happens_a_minute_is_one_run_and_every_run_ends() {
    let env = |k: &str| std::env::var(k).ok().and_then(|n| n.parse::<u64>().ok());
    let (from, lives) = (env("FROM").unwrap_or(1), env("LIVES").unwrap_or(4));
    let mut met: BTreeMap<String, u64> = BTreeMap::new();
    for seed in from..from + lives { for (k, n) in one_clocked_life(seed).await { *met.entry(k).or_default() += n; } }
    println!("{met:?}");
}
async fn one_clocked_life(seed: u64) -> BTreeMap<String, u64> {
    let mut met: BTreeMap<String, u64> = BTreeMap::new();
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut die = move |n: u64| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 11) % n };
    let (mut app, core, dir) = rig().await;
    let mut now = begin();
    let mut owners = every(&app, "r1", "What is new?", [json!("all"), json!("lead"), json!([S, L])][die(3) as usize].clone()).await;
    let mut setter = [P, S][die(2) as usize];
    let mut bots = his(&app, setter, None, now);
    if die(2) == 0 { put(&app, &format!("UPDATE bot_jobs SET cron = '7,22,37,52 * * * *' WHERE id = {bots}")); }
    let chatty = 5 + die(60);
    let (mut said, mut log, mut stands) = (0, Vec::<String>::new(), 0u64);
    let told_of = std::env::var("PLAY").is_ok();
    let mut hit = |k: &str| *met.entry(k.to_string()).or_default() += 1;
    let (mut on_page, mut rx, mut whose, mut heard) = (body(&app).await, app.hub.frames(), app.clone(), Vec::<String>::new());
    // (`top` — the latest the clock has been: what it says after it was set back it has said before)
    let (begun, mut top, mut later, mut gone) = (now, now, false, 0u64);
    core.boxes.store(true, SeqCst);
    let (mut bag, mut files_met) = (files::Bag::default(), BTreeMap::<&'static str, u64>::new());
    for step in 0..90 {
        let op = die(95);
        log.push(format!("{step}:{op}"));
        if told_of { eprintln!("{step}: {op} at {} {:?} {:?}", (now - begin()) / MIN, state_of(&app), feed(&app, ROOM).iter().map(|l| format!("{}{}", l.kind, l.data["code"].as_str().unwrap_or(""))).collect::<Vec<_>>()); }
        let one = [P, S, L][die(3) as usize];
        let id = chat(&app, ROOM, one);
        let there = |core: &Core| !core.stopped.load(SeqCst);
        match op {
            0..=3 if said < 6 => { said += 1; let names: &[&str] = if die(2) == 0 || !room(&app).bots().iter().any(|b| b == S) { &[] } else { &[S] }; let sent = bag.picks(&app, &mut die); say_with(&app, ROOM, &format!("o{said}"), "How is it going?", names, sent, now).unwrap(); hit("message"); }
            4 => { roomrun::stop(&app, ROOM, None, now).unwrap(); hit("stop all"); }
            5 => { roomrun::stop(&app, ROOM, Some(one), now).unwrap(); hit("stop one"); }
            6..=8 => if roomrun::go_on(&app, ROOM, now).is_ok() { hit("went on"); },
            9..=10 => if there(&core) { core.stopped.store(true, SeqCst); core.restart(); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "stopped", now); stands += 1; hit("workspace stopped"); },
            11..=16 => if !there(&core) { core.stopped.store(false, SeqCst); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "running", now); },
            17..=18 => { let i = die(3) as usize; let on = die(2) == 0; bots_with(&app, i, "paused", json!(on)); hit("pause"); }
            19..=22 => { let after = die(9_000); dies(&mut app, &core, &mut now, Some(after)).await; hit("restart"); }
            23 => { let j = [owners, bots][die(2) as usize]; if hand(&app, j, &format!("k{step}")).await.is_ok() { hit("by hand"); } }
            24..=25 => { let j = [owners, bots][die(2) as usize]; let on = job(&app, j).unwrap().enabled; of(change(&app, j, json!({ "enabled": !on })).await); hit("switched"); }
            26..=27 => if there(&core) && core.chats.lock().unwrap().get(&id).is_some_and(|c| c.turn.is_some() && c.status == "working") { core.set(&id, |c| { c.status = "waiting".into(); c.extra = json!({ "pending": 1 }); }); hit("asks the owner"); },
            28..=31 => { for c in core.chats.lock().unwrap().values_mut() { if c.status == "waiting" { c.status = "working".into(); c.extra = json!({}); } } core.v.fetch_add(1, SeqCst); }
            32 => { now += [HOUR, 5 * HOUR][die(2) as usize]; hit("nobody looks for hours"); }
            60 => { now -= [20 * MIN, 3 * HOUR][die(2) as usize]; hit("the clock is set back"); }
            // the owner changes the room: a bot goes, at rest or at work, and comes back, sometimes to lead; the talk begins anew; other instructions, another name
            61..=62 => if room(&app).bots().len() > 1 && room(&app).bots().iter().any(|b| b == one) { bag.goes(&app, &id); both::edit(&app, Change { out: Some(one.into()), ..Default::default() }, now); hit("out"); },
            63..=65 => if !room(&app).bots().iter().any(|b| b == one) { both::edit(&app, Change { add: Some(one.into()), lead: (die(3) == 0).then(|| one.to_string()), ..Default::default() }, now); hit("back"); },
            75..=76 => if die(2) == 0 { let of: Vec<String> = room(&app).members.iter().filter_map(|m| m.chat.clone()).collect(); bag.anew(&app, &of); both::anew(&app, now); hit("begun anew"); },
            79..=94 => if let Some(k) = bag.act(op - 79, &app, &core, one, &id, &mut die).await { hit(k); },
            77 => { let about = if die(3) == 0 { String::new() } else { format!("Instruction {step}.") }; both::edit(&app, Change { about: Some((about, room(&app).about_at)), ..Default::default() }, now); hit("instructions"); }
            78 => { both::edit(&app, Change { name: Some(format!("Release {step}")), ..Default::default() }, now); hit("another name"); }
            // (the mark that he was told of a skip today goes with the job it was of)
            66 => { gone += 1; if die(2) == 0 { assert!(delete(&app, owners).await.is_ok()); owners = every(&app, &format!("r{step}"), "What is new?", json!("all")).await; put(&app, &format!("UPDATE bot_jobs SET minute = {} WHERE id = {owners}", now / MIN)); } else { assert!(delete(&app, bots).await.is_ok()); setter = [P, S][die(2) as usize]; bots = his(&app, setter, None, now); } hit("deleted and set anew"); }
            67 => { let b = [json!({ "asks": "all" }), json!({ "asks": "lead" }), json!({ "asks": [S, L] }), json!({ "schedule": "5,20,35,50 * * * *" }), json!({ "schedule": "*/15 * * * *" })][die(5) as usize].clone(); if change(&app, owners, b).await.is_ok() { put(&app, &format!("UPDATE bot_jobs SET minute = MIN(minute, {}) WHERE id = {owners}", now / MIN)); hit("changed"); } }
            68 => if there(&core) && core.chats.lock().unwrap().get(&id).is_some_and(|c| !c.journal.is_empty()) { core.worker(one, &id); hit("worker"); },
            69 => { for c in core.chats.lock().unwrap().values_mut() { if c.made["bot"]["kind"] == "worker" { c.status = "exited".into(); c.cost += 0.02; } } core.v.fetch_add(1, SeqCst); }
            70..=72 => if there(&core) && core.chats.lock().unwrap().get(&id).is_some_and(|c| c.turn.is_some() && c.status == "working" && c.tasks.is_empty()) { core.leaves(&id, if die(2) == 0 { "NO_REPLY" } else { "The build is on." }); hit("a command left running"); },
            73..=74 => if there(&core) && core.chats.lock().unwrap().get(&id).is_some_and(|c| c.turn.is_none() && c.runs.is_none() && c.status == "idle" && !c.tasks.is_empty()) { core.reports(&id); core.end(&id, "answered", if die(2) == 0 { "NO_REPLY" } else { "Assembled." }); later = true; hit("… and heard of later"); },
            _ => if there(&core) { for b in at_work(&app, &core, ROOM) { let c = chat(&app, ROOM, &b); if core.chats.lock().unwrap()[&c].status != "working" { continue } match die(100) { n if n < chatty => { let to = if die(4) == 0 { "\n@lira: and you" } else { "" }; core.end(&c, "answered", &format!("Got it.{to}")); hit("answer"); } n if n > 92 => { core.end(&c, "error", "x"); hit("failure"); } _ => { core.end(&c, "answered", "NO_REPLY"); hit("silence"); } } } },
        }
        now += die(4) as i64 * MIN;
        top = top.max(now);
        // (what one process has told is kept with the owner: a new one begins with nothing told)
        if !Arc::ptr_eq(&whose, &app) { heard.extend(skips(&whose)); }
        let framed = !Arc::ptr_eq(&whose, &app);
        if framed { (rx, whose) = (app.hub.frames(), app.clone()); }
        if die(3) == 0 { tokio::join!(rj::fire(&app, now), rj::fire(&app, now + 1)); } else { rj::fire(&app, now).await; }
        run(&app, &core, &mut now, 1 + die(2) as usize).await;
        bag.looks(&app, &core, &format!("seed {seed}, step {step} {log:?}"), &mut files_met);
        let mut framed = framed;
        loop { match rx.try_recv() { Ok(f) => framed |= f["kind"] == "bot_room" && f["room"] == ROOM, Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => framed = true, Err(_) => break } }
        let mut is = body(&app).await;
        // (the next start moves by the clock of this machine, not of the scene)
        is["live"]["jobs"]["next"] = Value::Null;
        assert!(framed || is == on_page || on_page["live"]["jobs"]["next"] != Value::Null, "seed {seed}, step {step}: the page is not told\n{on_page}\n{is}\n{log:?}");
        on_page = is;
    }
    // everything is well again
    core.stopped.store(false, SeqCst); core.show(&app); crate::botwake::seen_for_tests(&app, WS, "running", now);
    for i in 0..3 { bots_with(&app, i, "paused", json!(false)); }
    put(&app, "UPDATE bot_jobs SET enabled = 0");
    now = now.max(top);
    for c in core.chats.lock().unwrap().values_mut() { if c.status == "waiting" { c.status = "working".into(); } c.extra = json!({}); }
    (*core.space.lock().unwrap(), *core.on.lock().unwrap()) = (None, None);
    core.go.notify_waiters();
    for _ in 0..60 {
        run(&app, &core, &mut now, 1).await;
        for b in at_work(&app, &core, ROOM) { core.end(&chat(&app, ROOM, &b), "answered", "NO_REPLY"); }
        for c in core.chats.lock().unwrap().values_mut() { if c.made["bot"]["kind"] == "worker" { c.status = "exited".into(); } c.tasks.clear(); }
        let (st, why) = state_of(&app);
        if matches!(st, State::Limit | State::Stopped) && why != "owner" { let _ = roomrun::go_on(&app, ROOM, now); }
    }
    bag.calms(&mut app, &core, &mut now, &format!("seed {seed} {log:?}"), &mut files_met).await;
    // (a report that came when his turn was over is an answer that was late, of the run he was asked in last)
    later |= feed(&app, ROOM).iter().any(|l| l.data["report"] == true);
    let show = || format!("seed {seed}\n{:?}\n{:?}\n{log:?}", state_of(&app), feed(&app, ROOM).iter().map(|l| (l.n, l.kind.clone(), l.data["code"].clone(), l.data["quiet"].clone())).collect::<Vec<_>>());
    assert!(state_of(&app).0 != State::Open && turns(&app, ROOM).iter().all(|t| t.is == Is::Done), "something hangs: {}", show());
    let all = at_rest(&app, &[owners, bots], &show).await;
    // (a press on a quiet run leads to a grey line that counts it; a run that has brought something stands by itself. One that ended quietly may have been answered later: its line stays grey)
    let mut into: BTreeMap<i64, i64> = BTreeMap::new();
    for r in &all { hit(&format!("{} {}", r["status"].as_str().unwrap(), r["why"].as_str().unwrap())); if r["status"] == "quiet" { *into.entry(r["line"].as_i64().unwrap()).or_default() += 1; } }
    if all.len() < 50 {
        let grey: BTreeMap<i64, i64> = feed(&app, ROOM).iter().filter(|l| l.data["quiet"].is_object() && [owners, bots].contains(&l.data["job"]["id"].as_i64().unwrap())).map(|l| (l.n, l.data["quiet"]["times"].as_i64().unwrap())).collect();
        assert!(if later { into.iter().all(|(n, k)| grey.get(n).is_some_and(|t| t >= k)) } else { grey == into }, "{grey:?} {into:?} {}", show());
        let plain = feed(&app, ROOM).iter().filter(|l| l.data["job"].is_object() && l.kind != "note" && l.data["quiet"].is_null() && [owners, bots].contains(&l.data["job"]["id"].as_i64().unwrap())).count();
        let spoke = all.iter().filter(|r| !matches!(r["status"].as_str().unwrap(), "skipped" | "quiet")).count();
        assert!(if later { plain <= spoke } else { plain == spoke }, "{plain} {spoke} {}", show());
    }
    heard.extend(skips(&app));
    let days = 1 + ((top.max(now) - begun) / (24 * HOUR)) as u64;
    assert!(heard.iter().filter(|b| b.contains("the workspace")).count() as u64 <= stands + gone && heard.iter().filter(|b| !b.contains("the workspace")).count() as u64 <= days + gone, "{heard:?} in {days} days, {stands} stops, {gone} deleted: {}", show());
    // … and the clock goes on
    now += 3 * MIN;
    put(&app, &format!("UPDATE bot_jobs SET enabled = 1, minute = {}, cron = '*/15 * * * *' WHERE id = {owners}", now / MIN));
    now = quarter(now) + 1_000;
    let had = num(&app, "SELECT COUNT(*) FROM room_requests");
    if state_of(&app).1 == "owner" || state_of(&app).0 == State::Over { rj::fire(&app, now).await; assert_eq!(num(&app, "SELECT COUNT(*) FROM room_requests"), had + 1, "the next quarter does not go: {}", show()); hit("goes on"); }
    for (k, n) in files_met { *met.entry(k.to_string()).or_default() += n; }
    let _ = std::fs::remove_dir_all(dir);
    met
}
fn state_of(app: &App) -> (State, String) { app.store.read(|c| rooms::newest(c, ROOM)).unwrap().map(|q| (q.q.state, q.q.why.to_string())).unwrap_or((State::Over, String::new())) }
