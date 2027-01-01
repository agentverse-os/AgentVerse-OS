//! What the rounds, the bots as steps and the starts by an event leave as it was: a store of the service before them (store179.sql, made by its own code) opens and
//! keeps everything, and its workflows, schedules and runs go on where they stood.
use super::tests::*;
use super::*;
use crate::flowrun::{self, Began, How};
use crate::flows;
use rusqlite::Connection;

#[tokio::test]
async fn a_store_of_before_opens_and_its_runs_go_on() {
    let (app, core, dir) = world().await;
    for f in ["agents.db", "agents.db-wal", "agents.db-shm"] { let _ = std::fs::remove_file(dir.join(f)); }
    let list = |c: &Connection, sql: &str| -> Vec<String> { c.prepare(sql).unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap() };
    let rows = |c: &Connection, table: &str, cols: &[String]| list(c, &format!("SELECT {} FROM {table} ORDER BY rowid", cols.iter().map(|x| format!("quote(\"{x}\")")).collect::<Vec<_>>().join(" || ' ' || ")));
    let was: Vec<(String, Vec<String>, Vec<String>)> = {
        let c = Connection::open(dir.join("agents.db")).unwrap(); c.execute_batch(include_str!("store179.sql")).unwrap();
        ["flows", "flow_runs", "flow_steps", "flow_chats"].iter().map(|t| { let cols = list(&c, &format!("SELECT name FROM pragma_table_info('{t}')")); let r = rows(&c, t, &cols); (t.to_string(), cols, r) }).collect()
    };
    assert_eq!(was.iter().map(|x| x.2.len()).collect::<Vec<_>>(), [5, 7, 26, 8]);
    // every row reads as it did, what is new says "nothing", and a second start changes nothing
    let mut app = app;
    for start in 1..=2 {
        app = crate::ids::tests::reopen(&app);
        app.store.read(|c| {
            for (t, cols, r) in &was { assert_eq!(rows(c, t, cols), *r, "{t}, start {start}"); }
            for (t, col, nothing) in [("flow_steps", "round", "1"), ("flow_steps", "lap", "''"), ("flow_steps", "ask", "''"), ("flow_steps", "was", "''"), ("flow_runs", "more_steps", "0"), ("flow_runs", "what", "''"), ("flow_runs", "after", "'[]'"), ("flows", "watch", "''"), ("flows", "signal", "''"), ("flows", "seen_at", "0"), ("flows", "token", "''"), ("flows", "signed", "0"), ("flows", "marks", "''")] { assert_eq!(list(c, &format!("SELECT DISTINCT quote({col}) FROM {t}")), [nothing], "{t}.{col}"); }
            assert_eq!(list(c, "SELECT name FROM sqlite_master WHERE type = 'index' AND name IN ('flows_token', 'flow_runs_line') ORDER BY 1"), ["flow_runs_line", "flows_token"]); Ok(())
        }).unwrap();
    }
    for (id, c) in app.store.get_kv("rig.chats").unwrap().unwrap().as_object().unwrap() {
        let l = |k: &str| c[k].as_array().unwrap().clone();
        core.chats.lock().unwrap().insert(id.clone(), Chat { body: c["body"].clone(), status: c["status"].as_str().unwrap().into(), alive: c["alive"] == true, turns: c["turns"].as_u64().unwrap(), cost: c["cost"].as_f64().unwrap(), events: l("events"), prompts: l("prompts").iter().map(|p| p.as_str().unwrap().into()).collect(), made: c["made"].as_i64().unwrap(), ..Default::default() });
    }
    let goes = |at: i64| { let (app, core) = (app.clone(), core.clone()); async move { let now = T + at; core.clock.store(now, Ordering::Relaxed); for _ in 0..2 { hub_sees(&app, &core, "running"); flowrun::stops(&app, now).await; crate::flowstart::look(&app, now).await; crate::flowstart::promote(&app, now).await; for (f, n) in flowrun::open_runs(&app) { flowrun::advance(&app, &f, n, now).await; } } } };
    let runs = |f: &str| app.store.read(|c| flows::runs_of(c, "flow = ?1 ORDER BY n", &[&f])).unwrap().into_iter().map(|r| format!("{} {} {}{}", r.n, r.how, r.state, r.why)).collect::<Vec<_>>();
    let at = |f: &str, n: i64, step: &str| app.store.read(|c| flows::rows_of(c, f, n)).unwrap().into_iter().rfind(|r| r.step == step).map(|r| (format!("{}{}#{}", r.state, r.why, r.attempt), r.chat, r.since)).unwrap();
    // the message that had gone is found by its words, and not given again: they are what they were
    assert_eq!(runs("fl_1"), ["1 manual done", "2 schedule skippedworkspace_stopped", "3 manual failed", "4 schedule open"]); let (s, chat, _) = at("fl_1", 4, "s7"); assert_eq!((s.as_str(), core.with(&chat, |c| c.prompts.len())), ("working#1", 1));
    goes(600).await; assert_eq!((core.with(&chat, |c| c.prompts.len()), core.ids("working").contains(&chat)), (1, true)); core.answer(&chat, "Committed."); goes(610).await; assert_eq!(runs("fl_1")[3], "4 schedule done"); assert_eq!(app.store.read(|c| flows::answer_of(c, "fl_1", 4, "s7", 1)).unwrap(), "Committed.");
    // the agent of the run that was stopped has gone; the step at the limit goes on at its time in the chat it has; the one that waits takes the owner's word
    assert!(!core.with(&at("fl_4", 1, "s2").1, |c| c.alive)); let (s, chat, _) = at("fl_3", 1, "s2"); assert_eq!((s.as_str(), core.with(&chat, |c| c.prompts.len())), ("pausedlimit#1", 1)); goes(700).await; assert_eq!(at("fl_3", 1, "s2").0, "working#2"); assert_eq!((at("fl_3", 1, "s2").1, core.with(&chat, |c| c.prompts.len())), (chat, 2));
    let (s, _, since) = at("fl_2", 1, "s3"); assert_eq!(s, "waitingask#2"); assert!(flowrun::answer(&app, "fl_2", 1, "s3", "allow", since, "", 0.0, None, T + 710).unwrap()); goes(720).await; let (s, chat, _) = at("fl_2", 1, "s4"); assert_eq!(s, "working#1"); assert!(said(&core, &chat, 0).contains("  Short report.\n>>>") && said(&core, &chat, 0).ends_with("\n(run 1, step s4, try 1)"));
    // the pages have of them what they had, and nothing of what is new
    let (_, l) = call(&app, "GET", "flows", None).await; for f in l["flows"].as_array().unwrap() { assert_eq!((&f["hook"], &f["start"]["heard"], &f["start"]["on"]), (&Value::Null, &Value::Null, &json!("")), "{f}"); }
    let (_, r) = call(&app, "GET", "flows/fl_1/runs/4", None).await; assert_eq!((&r["circles"], &r["graph"]["v"], &r["run"]["what"], r["steps"].as_array().unwrap().iter().all(|s| s["laps"] == 1 && s["old"] == false && s["rounds"].is_null())), (&json!([]), &json!(1), &Value::Null, true)); let (_, s) = call(&app, "GET", "flows/fl_1/runs/4/steps/s5", None).await; assert_eq!((&s["step"]["attempt"], &s["before"], &s["answer"]["text"]), (&json!(2), &json!([]), &json!("Repaired both.")));
    // the schedule starts it at its minute, once, and a save of the scheme as it is changes nothing
    let had = app.store.read(|c| flows::flow_of(c, "fl_1")).unwrap().unwrap(); let (c, v) = call(&app, "PUT", "flows/fl_1", Some(json!({ "rev": had.rev, "graph": serde_json::from_str::<Value>(&had.graph).unwrap(), "enabled": true }))).await; assert_eq!((c, &v["rev"]), (StatusCode::OK, &json!(had.rev)));
    app.store.put_kv("settings", &json!({ "timezone": "UTC" })).unwrap(); let next = v["next_at"].as_i64().unwrap(); let _ = next; let due = { let m = had.minute.unwrap(); let c = crate::routines::Cron::parse("0 3 * * *").unwrap(); (m + 1..).find(|k| crate::routines::due_in(&c, crate::routines::owner_tz(&app), *k, chrono::DateTime::from_timestamp(k * 60, 0).unwrap()).is_some_and(|d| d.0 == *k)).unwrap() };
    for k in [0, 10, 20, 70] { flowrun::schedule(&app, due * 60 + k).await; } assert_eq!(runs("fl_1").len(), 5); assert_eq!(runs("fl_1")[4], "5 schedule open");
    // … and by hand any of them, under the next number
    assert_eq!(flowrun::start(&app, "fl_5", How::Hand("hand-1"), None, T + 800).unwrap(), Began::Run(1)); assert!(flowrun::stop(&app, "fl_3", 1, T + 800).unwrap()); assert_eq!(flowrun::start(&app, "fl_3", How::Hand("hand-2"), None, T + 810).unwrap(), Began::Run(2));
    let _ = std::fs::remove_dir_all(dir);
}
