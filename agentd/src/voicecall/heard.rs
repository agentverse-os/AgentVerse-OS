//! What the owner has heard he has read: the answers the voice of a talk has said to him, in the chat's record (`Info::heard`). The service moves the mark of all
//! his devices by it (agents/src/readmarks.rs `hears`), as by a word he writes.
//!
//! Nobody says that an answer was heard. The nearest true thing known here, for all three voices:
//! - the voice was given the words of the answer (`given`): not that it is on the screen, and nothing of an answer to what was typed — that one is said to nobody;
//! - a phrase of the voice begun after the end of that answer was said to its end (`said`). Of Claude's own voice the page tells it once its sound has fallen silent (`played_out`); of the voices of
//!   OpenAI the end of the phrase is it, the sound is behind that by a second at most (speech.rs). What it was saying as the talk ended is no such phrase. What a phrase is about nobody says: the
//!   first one behind an answer is taken for that answer's, the next one for the next answer's;
//! - he was there: he has begun to speak since, or has hung up himself; or his device has given a sign of life since, and for `DEAF_FOR` after that has not said that its sound is gone — it finds that out
//!   so late, and what was said into a lost connection he has not heard (`lost`); of a phone with no network at all nothing comes. A browser that lets no sound through says so to its page alone: that
//!   is not known here.
use super::live::DEAF_FOR;
use super::speech::{worded, VOICE};
use super::{On, Way};
use crate::session::Session;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::time::Instant;

/// An answer the voice is to say: its number and the line it has ended on. `after` — so many phrases of the voice are none of it: they had begun by then, or are of the answers before it; `said` — its
/// phrase is over; `sign` — when the device was heard of first since.
struct Tale { n: u64, seq: u64, after: usize, given: Instant, said: bool, sign: Option<Instant> }

/// The answers from `first` to `n`, each of which he has heard; the line `n` has ended on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Run { first: u64, n: u64, seq: u64 }

/// (`On::heard`)
#[derive(Default)]
pub(super) struct Own {
    /// The voice has the words of the turn that ends now: its number comes with the line of the end.
    next: bool,
    tales: VecDeque<Tale>,
    /// The replies Claude's own voice has announced, and how many of them before the page has made the connection it has: it counts them from there.
    replies: usize,
    before: usize,
    /// The turn Claude Code is in was begun by something said aloud.
    asked: bool,
    pub(super) run: Option<Run>,
}

fn begun(on: &On) -> usize { if on.way == Way::Claude { on.heard.replies } else { on.own.spoke + usize::from(worded(&on.own.said[VOICE].text)) } }

/// The voice is given the words of the answer that ends now.
pub(super) fn given(on: &mut On) { on.heard.next = true; }
/// … by Claude Code itself, of a turn begun aloud: `asked` — one has begun; else one is over, and `words` — it has some.
pub(super) fn asked(on: &mut On) { on.heard.asked = true; }
pub(super) fn answered(on: &mut On, words: bool) { if std::mem::take(&mut on.heard.asked) && words { given(on); } }

/// The status of the chat in the journal: the line an answer ends on has its number (session.rs `status_line`).
pub(super) fn ended(on: &mut On, line: &Value) {
    if !std::mem::take(&mut on.heard.next) { return }
    let (Some(n), Some(seq)) = (line["answers"].as_u64(), line["seq"].as_u64()) else { return };
    let after = begun(on).max(on.heard.tales.back().map_or(0, |t| t.after + 1));
    on.heard.tales.push_back(Tale { n, seq, after, given: Instant::now(), said: false, sign: None });
}

/// The first `n` phrases of the voice are over.
pub(super) fn said(on: &mut On, n: usize) { for t in on.heard.tales.iter_mut().filter(|t| t.after < n) { t.said = true; } }
/// A frame of the device has come.
pub(super) fn sign(on: &mut On) {
    let mut any = false;
    for t in on.heard.tales.iter_mut().filter(|t| t.said && t.sign.is_none()) { (t.sign, any) = (Some(Instant::now()), true); }
    // (he may say nothing more, and nothing else move the record)
    if any { tokio::spawn(async { tokio::time::sleep(DEAF_FOR).await; crate::hub::touch(); }); }
}
/// Claude's own voice: what the engine says of a connection, `line`, and what the page says of its sound.
pub(super) fn reply(on: &mut On, line: &Value) {
    match (line["op"].as_str(), line["mark"].as_str()) { (Some("open"), _) => { dropped(on); on.heard.before = on.heard.replies; } (Some("reply"), Some("announced")) => on.heard.replies += 1, _ => {} }
}
pub(super) fn played(on: &mut On, line: &Value) {
    match line["event"].as_str() { Some("played_out") => { let n = on.heard.before + line["announced"].as_u64().unwrap_or(0) as usize; said(on, n.min(on.heard.replies)); } Some("lost") => lost(on, false), _ => {} }
}

/// What was said to him he has heard: `there` — he is there this moment —, or by the signs of his device.
fn sure(on: &mut On, there: bool) {
    while on.heard.tales.front().is_some_and(|t| t.said && (there || t.sign.is_some_and(|s| s.elapsed() >= DEAF_FOR))) {
        let Tale { n, seq, .. } = on.heard.tales.pop_front().unwrap();
        on.heard.run = Some(Run { first: on.heard.run.filter(|r| r.n + 1 == n).map_or(n, |r| r.first), n, seq });
    }
}
/// He speaks, or hangs up himself.
pub(super) fn there(on: &mut On) { let was = on.heard.run; sure(on, true); if on.heard.run != was { crate::hub::touch(); } }
/// The sound is gone, and was before anybody knew. `again` — the voice of the next connection is given once more what this one had lately (live.rs `not_heard`): it is to be said anew.
pub(super) fn lost(on: &mut On, again: bool) {
    sure(on, false);
    let from = begun(on);
    on.heard.tales.retain(|t| again && t.given.elapsed() < DEAF_FOR);
    for (i, t) in on.heard.tales.iter_mut().enumerate() { (t.said, t.sign, t.after) = (false, None, from + i); }
}
/// What was not said by now is not said any more: there was no connection to say it over, and something else is said in its place (codex.rs `speak`), or the voice that had the words is gone (live.rs `control`; Claude's own begins another connection).
pub(super) fn dropped(on: &mut On) { on.heard.tales.retain(|t| t.said); }

/// The talk is over: what he has heard in it stays in the record — the service may be away at the moment —, for as long as the adapter lives.
pub(super) fn over(s: &Session, on: &mut On) { sure(on, false); s.call.lock().unwrap().heard = on.heard.run; }
/// `Info::heard`; None — there is nothing.
pub(crate) fn heard_answers(s: &Session) -> Option<Value> {
    let mut c = s.call.lock().unwrap();
    let run = match c.on.as_mut() { Some(on) => { sure(on, false); on.heard.run } None => c.heard };
    run.map(|r| json!({ "first": r.first, "n": r.n, "seq": r.seq }))
}
