//! In what order the adapter itself writes what comes around a report and a limit in a bot's main chat, and what the owner reads of it in a messenger. (It needs the adapter's binary: real.rs.)
use super::*;
use crate::msgrig::{more_slack::{told, Beside}, CH, CH_SL};

fn line(e: &Value) -> String {
    let t = e["content"].as_array().map(|c| c.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join(" ")).or(e["text"].as_str().map(str::to_string)).unwrap_or_default().replace('\n', " ").chars().take(46).collect::<String>();
    format!("{} {} {}{}“{t}”", e["seq"], e["kind"].as_str().unwrap_or(""), e["qid"].as_str().map(|q| format!("{q} ")).unwrap_or_default(), if e["is_error"] == true { "error " } else { "" })
}
struct Talk { w: World, b: Beside, chat: String }
impl Talk {
    /// The pilot answers in the messenger `is`, and does `turns`, one after another.
    async fn new(is: &'static str, turns: &[Value]) -> Talk {
        let w = World::new().await;
        w.ask(Method::POST, &format!("/bots/{P}/chat"), json!({})).await;
        let chat = crate::bots::one(&w.app, P).unwrap().chat_session.unwrap();
        w.real.plan("pilot", turns);
        let b = Beside::new(&w.app, is).await;
        w.ask(Method::PUT, &format!("/notify/channels/{is}/bots/{P}"), json!({ "on": true })).await;
        assert!(until(30, || b.place(P).map(drop)).await.is_some(), "a place for the bot");
        Talk { w, b, chat }
    }
    fn says(&self, t: &str) { self.b.says(P, &format!("[[pilot]] {t}")); }
    /// He was told so much, and his turns have ended so often.
    async fn did(&self, told: usize, turns: i64) { assert!(until(90, || (self.w.real.told("pilot").len() >= told && self.w.app.hub.record_of(WS, &self.chat).is_some_and(|r| r["status"] == "idle" && r["usage"]["turns"].as_i64().unwrap_or(0) >= turns)).then_some(())).await.is_some(), "{:?}\n{}", self.w.app.hub.record_of(WS, &self.chat), self.w.log()); }
    async fn is(&self, f: impl Fn(&Value) -> bool) { assert!(until(60, || self.w.app.hub.record_of(WS, &self.chat).filter(&f).map(drop)).await.is_some(), "{:?}\n{}", self.w.app.hub.record_of(WS, &self.chat), self.w.log()); }
    /// What stands under which question of his in the end, whatever the order; the journal, when that is not so.
    async fn ends(self, want: &[&str]) {
        let is = || { let mut l: Vec<String> = told(&self.w.app).into_iter().map(|t| t.replace("[[pilot]] ", "")).collect(); l.sort(); l };
        let mut want: Vec<String> = want.iter().map(|w| w.to_string()).collect();
        want.sort();
        let _ = until(60, || (is() == want).then_some(())).await;
        let l = self.w.ask(Method::GET, &format!("/core/projects/{WS}/sessions/{}/events?since=0&limit=1000", self.chat), json!({})).await;
        let journal: Vec<String> = l.as_array().unwrap().iter().filter(|e| matches!(e["kind"].as_str(), Some("user" | "init" | "result" | "task"))).map(line).collect();
        println!("{}: the journal\n  {}", self.b.is, journal.join("\n  "));
        let pushes: Vec<Value> = self.w.app.push.sent.lock().unwrap().iter().map(|p| p["body"].clone()).collect();
        assert_eq!((is(), pushes), (want, vec![]), "{}", self.b.is);
        drop(self.b);
        self.w.end().await;
    }
}

/// "Put the report together" leaves a helper at work; "What time is it?" is asked and answered; the helper reports, the engine begins a turn for it by itself, and
/// the limit of the sign-in cuts that one. What the adapter goes on with names the last message that stood in the journal — "What time is it?".
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_report_that_a_limit_cuts() {
    for is in [CH, CH_SL] {
        let t = Talk::new(is, &[json!({ "helpers": 1, "say": "Started a helper." }), json!({ "say": "Half past eight." }), json!({ "limit": 6 }), json!({ "say": "The report is ready." })]).await;
        t.says("Put the report together");
        t.did(1, 1).await;
        t.says("What time is it?");
        t.did(2, 2).await;
        t.w.real.go("pilot-1");
        t.is(|r| r["limit_until"].is_i64() || r["waits_for"] == "limit").await;
        t.did(3, 4).await;
        t.ends(&["What time is it? → Half past eight.", "Put the report together → The report is ready."]).await;
    }
}
/// A helper is at work, and he writes twice before the turn that hears its report is over. The adapter gives the first message at the end of that turn, takes the empty turn the engine writes behind it for the end of the first, and gives the second at once.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn two_messages_that_wait_for_a_report() {
    for is in [CH, CH_SL] {
        let t = Talk::new(is, &[json!({ "helpers": 1, "say": "Started a helper." }), json!({ "wait": "on", "say": "The build is green." }), json!({ "say": "Half past eight." }), json!({ "say": "The thirty-first." })]).await;
        t.says("Check the build");
        t.did(1, 1).await;
        t.w.real.go("pilot-1");
        t.is(|r| r["status"] == "working").await;
        t.says("What time is it?");
        tokio::time::sleep(Duration::from_millis(900)).await;
        t.says("And the number?");
        t.is(|r| r["queued"].as_array().is_some_and(|q| q.len() == 2)).await;
        t.w.real.go("on");
        t.did(3, 5).await;
        t.ends(&["Check the build → The build is green.", "What time is it? → Half past eight.", "And the number? → The thirty-first."]).await;
    }
}
