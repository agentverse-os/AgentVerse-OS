//! What the owner does in a messenger besides saying something, written down: a command, a press of a button, an edit, a stop. It is the same rows whoever has
//! heard it — telegram.rs, slack.rs —: who he is, where he is and what he has said there they know, and what is asked for here msgrun.rs does. Everything of one
//! thing he has done goes in one change of the store. And what a listener does while nobody lets it hear (`Falls`).
use crate::channels::Channel;
use crate::msgrows::{self as rows, Job, Out, Piece, Place};
use crate::msgtext as text;
use crate::App;
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::time::Duration;

/// So long between two tries while nobody lets us hear, s; when the line has dropped the first is made at once.
pub const PAUSES: [u64; 6] = [5, 15, 30, 60, 120, 300];
/// That a messenger is not reached the owner is told after so long.
const SILENT_MS: i64 = 60_000;
/// How often in a row a listener was not let hear, and since when.
#[derive(Default)]
pub struct Falls { n: usize, since: i64 }
impl Falls {
    /// `ear` is heard.
    pub fn heard(&mut self, app: &App, ear: &str, now: i64) { note(app, ear, None, now); self.n = 0; }
    /// … it is not: a word the page knows for the reason, the messenger's own; `asked` — so long it asks to wait, s. How long the next try is to wait. One that has passed by then is no trouble: the former service may be listening for a moment yet, and a line that has dropped comes back
    /// within a second or two. A key that is good no more, a switch that is off are no accident: that is said at once.
    pub fn fell(&mut self, app: &App, ear: &str, code: &str, words: &str, asked: u64, now: i64) -> Duration {
        if self.n == 0 { self.since = now; }
        let line = code == "network";
        if matches!(code, "revoked" | "off" | "scope") || if line { now - self.since >= SILENT_MS } else { self.n > 0 } { note(app, ear, Some((code, words)), self.since); }
        let s = if line { if self.n == 0 { 0 } else { PAUSES[(self.n - 1).min(PAUSES.len() - 1)] } } else { asked.max(PAUSES[self.n.min(PAUSES.len() - 1)]) };
        self.n += 1;
        Duration::from_secs(s)
    }
}
/// What does not let us hear `ear` is kept for the card of the channel, since it began.
pub fn note(app: &App, ear: &str, trouble: Option<(&str, &str)>, now: i64) {
    match app.store.tx(|c| rows::hears(c, ear, trouble, now)) { Ok(true) => { if let Some((code, w)) = trouble { tracing::warn!("{ear}: cannot hear: {code} {w}"); } else { tracing::info!("{ear}: hears"); } app.hub.notify_changed(); } Ok(false) => {} Err(e) => tracing::warn!("{ear}: {e:#}") }
}

/// A command that is older — the service was down, the channel was off — is not carried out: what it was to stop is another matter by now.
const LATE_MS: i64 = 10 * 60_000;
/// "Start over" may be pressed so long.
const PRESS_MS: i64 = 86_400_000;

/// What he is told at a button that does nothing any more, and at one whose answer is on its way.
pub const DEAD: crate::i18n::Text = text!("This button does not work any more");
pub const GOING: crate::i18n::Text = text!("The answer is already on its way");

/// Where something stands: a topic or a channel, none — outside them —, and the thread there it stands in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spot { pub place: Option<String>, pub thread: Option<String> }
impl From<Option<String>> for Spot { fn from(place: Option<String>) -> Spot { Spot { place, thread: None } } }

/// A sum of a text: by it an edit that has changed no word — a link got its picture — is known for none.
pub fn sum(t: &str) -> String { crate::bots::content_hash(t.as_bytes())[..16].to_string() }

/// What is written down of what was heard in channel `ch`, at `now`.
pub struct Hand<'a> { pub c: &'a Connection, pub ch: &'a Channel, pub now: i64 }
impl Hand<'_> {
    /// A line of the service's own, once by its `key`, where the message it answers stands.
    pub fn line(&self, key: String, bot: &str, at: Spot, words: &str, buttons: &[Vec<(String, String)>]) -> Result<()> {
        rows::send(self.c, &Out { key, channel: self.ch.id.clone(), bot: bot.into(), place: at.place, thread: at.thread, kind: "line".into(), body: rows::line(words, None, buttons), at: self.now, ..Default::default() }).map(drop)
    }
    pub fn job(&self, bot: &str, kind: &str, data: Value) -> Result<()> { rows::work(self.c, &Job { channel: self.ch.id.clone(), bot: bot.into(), kind: kind.into(), data, at: self.now, ..Default::default() }).map(drop) }

    /// Command `cmd` — `status`, `stop`, `new`, `help` — given at `at` where `here` is, under `key`; `name` — what the bot of that place is called.
    pub fn command(&self, cmd: &str, here: Option<&Place>, name: &str, spot: Spot, key: &str, at: i64) -> Result<()> {
        let says = text::says(&self.ch.kind);
        let bot = here.map(|p| p.bot.clone()).unwrap_or_default();
        let line = |words: &str, buttons: &[Vec<(String, String)>]| self.line(format!("re:{key}"), &bot, spot.clone(), words, buttons);
        if cmd == "help" { return line(says.help.now(), &[]) }
        let Some(p) = here.filter(|p| !p.bot.is_empty()) else { return line(says.elsewhere.now(), &[]) };
        if !p.answers { return line(&text::off(name), &[]) }
        match cmd {
            "new" => {
                let of = format!("{}:{bot}", self.ch.id);
                rows::unmark(self.c, "new", &of)?;
                let m = |yes: bool| rows::mark(self.c, &self.ch.id, "new", &of, json!({ "bot": bot, "yes": yes }), self.now + PRESS_MS);
                line(text::ANEW.now(), &[vec![(t!("Start over").into(), format!("m:{}", m(true)?)), (t!("Cancel").into(), format!("m:{}", m(false)?))]])
            }
            "stop" if self.now - at > LATE_MS => line(&t!("The command came {} late, nothing was stopped.", text::long(self.now - at)), &[]),
            // (a stop is of what he has said before it: msgrun.rs `take_back`)
            _ => { let upto: i64 = self.c.query_row("SELECT COALESCE(MAX(id), 0) FROM msgr_words", [], |r| r.get(0))?; self.job(&bot, cmd, json!({ "key": format!("re:{key}"), "upto": upto })) }
        }
    }

    /// He has changed message `n`: `sum` — of what it is now —, `own` — his words, as they are given to a bot —, `file` — the file it has now, where that may be another. One that waits still is said anew; of one that has gone he is told, once for each such message, that the bot does not see it. False — nobody knows that message for a word of his.
    pub fn edited(&self, n: &str, sum: String, own: &str, file: Option<Piece>, key: String) -> Result<bool> {
        let Some(mut w) = rows::words(self.c, "channel = ?1 AND heard LIKE ?2 ORDER BY id DESC LIMIT 1", &[&self.ch.id, &format!("%\"{n}\":%")])?.pop() else { return Ok(false) };
        // (one he has spoken is words by now: what is written beside them may be another — Slack writes such a message anew by itself, and changes nothing of that)
        let had = w.heard.get(n).cloned().unwrap_or_default();
        let (spoken, had) = match had.strip_prefix(rows::SPOKEN) { Some(rest) => (true, rest.trim_start_matches(':')), None => (false, had.as_str()) };
        if had == sum || spoken && had.is_empty() { return Ok(true) }
        w.heard.insert(n.into(), if spoken { format!("{}:{sum}", rows::SPOKEN) } else { sum });
        let theirs = w.said.iter().any(|p| matches!(p, Piece::Forwarded { .. }));
        if !theirs && !spoken && matches!(w.state.as_str(), "open" | "asked") && w.until != rows::GOES && w.heard.len() == 1 {
            if let (Some(Piece::File(new)), Some(old)) = (file, w.said.iter_mut().find_map(|p| match p { Piece::File(f) => Some(f), _ => None })) { *old = new; }
            // (words that were put under a picture stand before it)
            match w.said.iter_mut().find_map(|p| match p { Piece::Own(own) => Some(own), _ => None }) { Some(said) => *said = own.into(), None => { let i = w.said.iter().take_while(|p| matches!(p, Piece::Quote(_))).count(); w.said.insert(i, Piece::Own(own.into())); } }
            self.c.execute("UPDATE msgr_words SET said = ?2, heard = ?3 WHERE id = ?1", params![w.id, serde_json::to_string(&w.said)?, serde_json::to_string(&w.heard)?])?;
            return Ok(true)
        }
        self.c.execute("UPDATE msgr_words SET heard = ?2 WHERE id = ?1", params![w.id, serde_json::to_string(&w.heard)?])?;
        self.line(key, &w.bot, Spot { place: w.place.clone(), thread: w.thread.clone() }, text::EDITED.now(), &[])?;
        Ok(true)
    }

    /// The button behind `mark` was pressed, at message `stands` in `spot`; `rid` — the request it makes, when it answers a question. What is to be said to him at once.
    pub fn press(&self, mark: &str, stands: &str, spot: Spot, rid: String) -> Result<&'static str> {
        let c = self.c;
        let Some(m) = rows::pressed(c, &self.ch.id, mark, self.now)? else { return Ok(DEAD.now()) };
        rows::seen_there(c, &self.ch.id, mark, stands, self.now)?;
        let bot = m.data["bot"].as_str().unwrap_or("").to_string();
        // (a question of a bot's stands until the answer is taken: a press that did not go may be made again)
        if m.kind == "ask" {
            if !rows::jobs(c, "channel = ?1 AND kind = 'answer' AND json_extract(data, '$.key') = ?2", &[&self.ch.id, &m.of])?.is_empty() { return Ok(GOING.now()) }
            self.job(&bot, "answer", json!({ "key": m.of, "option": m.data["option"], "label": m.data["label"], "rid": rid, "place": spot.place, "thread": spot.thread, "at": self.now }))?;
            return Ok(t!("Passing it on"))
        }
        rows::unmark(c, &m.kind, &m.of)?;
        match m.kind.as_str() {
            "who" => {
                let n = c.execute("UPDATE msgr_words SET bot = ?2, state = 'open', until = 0 WHERE id = ?1 AND state = 'asked'", params![m.of.parse::<i64>().unwrap_or(0), bot])?;
                let (says, name) = (text::says(&self.ch.kind), m.data["name"].as_str().unwrap_or(""));
                self.job("", "edit", json!({ "message": stands, "words": if n > 0 { text::chosen(name, says) } else { says.late.into() } }))?;
                Ok(t!("Passing it on"))
            }
            "new" if m.data["yes"] == true => { self.job(&bot, "new", json!({ "message": stands }))?; Ok(t!("Starting over")) }
            "new" => { self.job("", "edit", json!({ "message": stands, "words": t!("The chat stayed as it was.") }))?; Ok(t!("OK")) }
            "stop" => { self.stop(m.of.parse().unwrap_or(0), &bot)?; Ok(t!("Stopping")) }
            _ => Ok(""),
        }
    }
    /// "Stop" at word `word`, which is for bot `bot`: once.
    pub fn stop(&self, word: i64, bot: &str) -> Result<()> {
        // (one whose files are on their way has no bot of its own yet)
        if self.c.execute("UPDATE msgr_words SET stop_at = ?2 WHERE id = ?1 AND state IN ('open', 'given') AND stop_at IS NULL", params![word, self.now])? > 0 { self.job(bot, "stop_word", json!({ "word": word }))?; }
        Ok(())
    }
}
