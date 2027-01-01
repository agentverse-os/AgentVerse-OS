//! What he has heard he has read (heard.rs), over the made-up gate of `live_tests.rs`: which answers of the agent the chat's record says he has heard. The two
//! other voices — codex_tests.rs and the tests of voicecall.rs.
use super::*;

/// The answers he has heard, as the chat's record says it: from, to.
fn heard(b: &Bench) -> Option<(u64, u64)> {
    let v = serde_json::to_value(b.s.info()).unwrap();
    let h = v.get("heard")?;
    let line = b.feed(&["status"]).into_iter().find(|e| e["answers"] == h["n"]).map(|e| e["seq"].clone());
    assert_eq!((h.as_object().unwrap().len(), Some(&h["seq"])), (3, line.as_ref()), "with the line the last of them has ended on: {h}");
    Some((h["first"].as_u64().unwrap(), h["n"].as_u64().unwrap()))
}
fn answers(b: &Bench) -> u64 { b.s.info().answers.n }
fn lines(s: &Session, who: &str) -> usize { s.events_since(0, 100_000).iter().filter(|e| e["kind"] == "voice_talk" && e["who"] == who).count() }
/// The voice begins a phrase, and is at its end; the whole of one.
async fn begins(b: &Bench, text: &str) { b.gate.says(b.now(), piece(false, &format!(" {text}"))).await; b.until("the voice speaks", |s| on_of(s, None, |on| worded(&on.own.said[VOICE].text)) == Some(true)).await; }
async fn is_over(b: &Bench, text: &str) { let n = lines(&b.s, "voice"); b.gate.says(b.now(), done("assistant", &format!(" {text}"))).await; b.until("its phrase is over", |s| lines(s, "voice") > n).await; }
async fn voice(b: &Bench, text: &str) { begins(b, text).await; is_over(b, text).await; }
/// The owner says something that is no request.
async fn speaks(b: &Bench) { let n = lines(&b.s, "owner"); for v in [piece(true, " Uh-huh."), done("user", " Uh-huh.")] { b.gate.says(b.now(), v).await; } b.until("he has spoken", |s| lines(s, "owner") > n).await; }
/// He asks for something aloud, and it is answered: the voice is given the words.
async fn answered(b: &Bench, id: &str, text: &str) { let n = b.feed(&["user"]).len(); b.asks(id, &format!("Errand {id}")).await; b.messages(n + 1).await; b.ends(text).await; b.hears(Some(id), text).await; }
async fn hangs_up(b: &Bench, tx: &Tx, rx: &mut Page) { b.page(tx, json!({ "do": "hang_up" })).await; until(rx, |v| v["phase"] == "idle").await; }

/// The voice has said the answer, and he has gone on speaking, or has hung up: he has heard it. What the voice was at as the answer came is none of it; one he hangs up before, or in the middle of, is not heard.
#[tokio::test]
async fn he_has_heard_what_was_said_to_its_end() {
    let b = chat().await;
    let (tx, mut rx) = b.talks().await;
    b.asks("d-1", "How many files?").await;
    b.messages(1).await;
    begins(&b, "I will look now.").await;
    b.ends("Three files.").await;
    b.hears(Some("d-1"), "Three files.").await;
    is_over(&b, "I will look now.").await;
    speaks(&b).await;
    assert_eq!((answers(&b), heard(&b)), (1, None), "that it looks is not what it has found");
    voice(&b, "There are three of them.").await;
    assert_eq!(heard(&b), None, "nobody has said yet that the sound was there");
    speaks(&b).await;
    assert_eq!(heard(&b), Some((1, 1)));
    // two in a row: a phrase for each
    answered(&b, "d-2", "Two folders.").await;
    answered(&b, "d-3", "One link.").await;
    voice(&b, "There are two folders.").await;
    speaks(&b).await;
    assert_eq!((answers(&b), heard(&b)), (3, Some((1, 2))));
    begins(&b, "A link").await;
    hangs_up(&b, &tx, &mut rx).await;
    assert_eq!(heard(&b), Some((1, 2)), "the talk was cut in the middle of the third");
    // (what he has heard stays when the talk is over; the next talk goes on from there. An answer that comes when he has hung up is heard by nobody)
    b.types("more").await;
    b.ends("More.").await;
    let (tx, mut rx) = b.talks().await;
    answered(&b, "d-5", "Done.").await;
    voice(&b, "Done.").await;
    b.asks("d-6", "And the last one").await;
    b.messages(6).await;
    hangs_up(&b, &tx, &mut rx).await;
    b.ends("The last one.").await;
    assert_eq!((answers(&b), heard(&b)), (6, Some((5, 5))), "he hung up himself, right behind the answer: the fifth he has heard, and none of the two before it");
}

/// Nothing of an answer to what was typed is said, whatever the voice says after it; nor of one the voice only says of that it is on the screen. A failure is said, and so is what the agent begins by himself.
#[tokio::test]
async fn what_was_not_said_is_not_heard() {
    let b = chat().await;
    let (_tx, _rx) = b.talks().await;
    b.types("fix the README").await;
    b.ends("The README is fixed.").await;
    voice(&b, "How else can I help?").await;
    speaks(&b).await;
    assert_eq!((answers(&b), heard(&b)), (1, None));
    b.asks("d-1", "Show the command").await;
    b.messages(2).await;
    b.ends("```\nls -la\n```").await;
    b.hears(Some("d-1"), ON_SCREEN).await;
    voice(&b, "The answer is on the screen.").await;
    speaks(&b).await;
    assert_eq!((answers(&b), heard(&b)), (2, None));
    b.asks("d-2", "Assemble the release").await;
    b.messages(3).await;
    b.s.on_message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "result": "no space left", "num_turns": 1, "total_cost_usd": 0.0 })).await;
    b.hears(Some("d-2"), &format!("{FAILED} no space left")).await;
    voice(&b, "It did not work: no space.").await;
    speaks(&b).await;
    assert_eq!((answers(&b), heard(&b)), (3, Some((3, 3))));
    review::by_itself(&b, "The helper has finished: everything is intact.").await;
    b.hears(None, "The helper has finished: everything is intact.").await;
    voice(&b, "The helper has finished, everything is intact.").await;
    speaks(&b).await;
    assert_eq!((answers(&b), heard(&b)), (4, Some((3, 4))));
}

/// He says nothing: a sign of life of his device after the answer, and no word for a while after that that its sound is gone. A phone with no network gives none.
#[tokio::test]
async fn he_may_say_nothing_more() {
    let b = chat().await;
    let (tx, _rx) = b.talks().await;
    answered(&b, "d-1", "Three files.").await;
    b.page(&tx, json!({ "do": "ping" })).await;
    voice(&b, "There are three of them.").await;
    tokio::time::sleep(DEAF_FOR * 2).await;
    assert_eq!(heard(&b), None, "nothing has come from the phone since");
    b.page(&tx, json!({ "do": "ping" })).await;
    assert_eq!(heard(&b), None, "it may be about to say that its sound is gone");
    b.until("it has not said so", |_| heard(&b) == Some((1, 1))).await;
}

/// The sound was gone before anybody knew: what was said into it he has not heard. The next connection says it once more, and then he has. A phrase the voice before ends meanwhile is heard by nobody.
#[tokio::test]
async fn what_was_said_into_a_lost_connection_is_not_heard() {
    let b = chat().await;
    let (tx, mut rx) = b.talks().await;
    answered(&b, "d-1", "Three files.").await;
    voice(&b, "There are three of them.").await;
    b.page(&tx, json!({ "do": "line", "dial": 1, "line": { "event": "lost" } })).await;
    voice(&b, "Hello?").await;
    b.connects(&tx, &mut rx, 2).await;
    speaks(&b).await;
    assert_eq!(heard(&b), None);
    // (the words are told again when they are of the last seconds: on a busy computer they may not be)
    b.calm().await;
    let again = b.gate.loud().iter().filter(|w| *w == "Three files.").count() == 2;
    voice(&b, "There are three of them.").await;
    speaks(&b).await;
    assert_eq!(heard(&b), again.then_some((1, 1)));
}

/// The line the voice is told by has broken off before it has said the answer, though it had the words: the next voice does not say them, and its first phrase is of something else. What was said by then he has heard.
#[tokio::test]
async fn what_the_voice_had_no_time_to_say_is_not_heard() {
    let b = chat().await;
    let (tx, mut rx) = b.talks().await;
    answered(&b, "d-1", "Three files.").await;
    voice(&b, "There are three of them.").await;
    answered(&b, "d-2", "Two folders.").await;
    b.gate.breaks(1).await;
    b.connects(&tx, &mut rx, 2).await;
    voice(&b, "I am here again.").await;
    speaks(&b).await;
    assert_eq!((answers(&b), heard(&b)), (2, Some((1, 1))));
}
