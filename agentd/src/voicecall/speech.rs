//! What is said in a call with a voice of OpenAI's, by whichever way it goes — Codex's own (codex.rs) or the gate's (live.rs): one protocol, v3. Both
//! tell the words in pieces, hand over what is asked with its words alone, and say nothing of when the voice falls silent; both lose the talk with
//! their connection. What is made of that is here: the states of the call, the lines of the journal, which of them a request was said in, the words a
//! new connection is told; why a call ended, in the codes the page has words for. How a session is begun and ended, and what the agent's work is
//! told with, is each one's own.
use super::On;
use crate::session::{now_ms, Session};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// The states nobody tells — a pause of the voice, a phrase with no answer to it — are looked at so often.
pub(super) const LOOK: Duration = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_millis(300) };
/// The words of the voice run ahead of its sound by a second at most: with none for so long it does not speak.
pub(super) const SPOKEN_MS: u64 = if cfg!(test) { 120 } else { 1500 };
/// The words of the owner come every half a second while they speak.
pub(super) const HEARD_MS: u64 = if cfg!(test) { 120 } else { 3000 };
/// The voice answers in a second or two — or keeps silent, which is an answer too.
pub(super) const ANSWER_MS: u64 = if cfg!(test) { 150 } else { 5000 };

/// A connection made anew has its sound by then, or the talk is over.
pub(super) const ANEW_MS: u64 = if cfg!(test) { 250 } else { 30_000 };

/// Connections made anew in a row — the device goes from one network to another — before the talk is over.
pub(super) const AGAIN_MAX: u32 = 4;
pub(super) const STABLE_MS: u64 = 30_000;

/// OpenAI ends a session two hours after its beginning.
pub(super) const LONG_MS: u64 = 115 * 60 * 1000;
/// What was said, for the voice of a connection made anew: it remembers nothing of the one before.
pub(super) const LINES_MAX: usize = 40;
pub(super) const LINES_CHARS: usize = 6000;
pub(super) const SAID_MAX: usize = 16 * 1024;

/// A request is told as its phrase ends — from 0.8 s before the end is (live) to some seconds after —: a phrase over for longer, with others
/// after it, is not the one. A pause in the middle of a phrase is no longer than that either.
pub(super) const ASKED_MS: u64 = 10_000;
/// Words of a request that were not heard yet have begun to be said by then.
pub(super) const REST_MS: u64 = 3000;

pub(super) const OWNER: usize = 0;
pub(super) const VOICE: usize = 1;

/// What a call keeps of its connection and of its words (`On::own`).
#[derive(Default)]
pub(super) struct Own {
    /// The connection the page makes or has: every new one is counted, of an older one nothing is heard.
    pub(super) dial: u64,
    pub(super) again: u32,
    /// Since when the connection is up; 0 — it is being made, since `made_at`.
    pub(super) up_at: u64,
    pub(super) made_at: u64,
    /// What each side is saying now.
    pub(super) said: [Said; 2],
    pub(super) lines: Vec<(usize, String)>,
    /// An answer of the voice is waited for until then.
    pub(super) answer_by: u64,
    /// What the agent was asked last, bare words — in the turn it is in —; whether the owner has begun to say something else since.
    pub(super) request: String,
    pub(super) fresh: bool,
    /// The owner's last lines, where a request is looked for (`asked_in`), and how many the voice has said. The request told before the end of
    /// its phrase: the line that comes will name it (`Line`).
    pub(super) mine: Vec<Mine>,
    pub(super) spoke: usize,
    pub(super) became: Option<Became>,
    /// Since when the owner has the microphone off — by a clock nobody sets: what a room says then must not pass for his.
    pub(super) muted: Option<Instant>,
}
/// A line of the owner: begun at `from`, its end told `at`, after `spoke` lines of the voice; its id in the journal, while it is of no request.
pub(super) struct Mine { pub(super) id: Option<String>, pub(super) text: String, pub(super) from: u64, pub(super) at: u64, pub(super) spoke: usize }
/// Request `id` and those of its words whose line is still to come: the phrase being said (`now`), or one begun no later than `by` (ms), the voice
/// having said nothing more than its `spoke` lines.
pub(super) struct Became { pub(super) id: String, pub(super) rest: String, pub(super) now: bool, pub(super) by: u64, pub(super) spoke: usize }
/// What was asked aloud: the words, which of `mine` they were said in, and those whose line is still to come.
struct Asked { text: String, lines: std::ops::Range<usize>, rest: String }
/// A line for the journal: who said it, the words, when it was begun (ms), its id there, and the message to the agent it has become already.
pub(super) struct Line { who: usize, text: String, from: u64, id: String, request: Option<String> }
#[derive(Default)]
pub(super) struct Said { pub(super) text: String, pub(super) from: u64, pub(super) at: u64 }

/// (nothing inside takes another lock: the chat's status, which tells the page of itself, takes this one)
pub(super) fn on_of<T>(s: &Session, n: Option<u64>, f: impl FnOnce(&mut On) -> T) -> Option<T> { s.call.lock().unwrap().on.as_mut().filter(|on| n.is_none_or(|n| on.n == n)).map(f) }

/// The state of the call, told to its page when it has moved.
pub(super) fn show(on: &mut On, status: &str) {
    if on.state["status"] == json!(status) { return }
    on.state["status"] = json!(status);
    let v = on.state.clone();
    on.push(v);
}

/// The page is asked for a new connection.
pub(super) fn open(on: &mut On) {
    on.own.dial += 1;
    on.own.up_at = 0;
    on.own.made_at = now_ms();
    let muted = on.state["muted"] == json!(true);
    on.push(json!({ "ev": "sound", "dial": on.own.dial, "line": { "op": "open", "muted": muted } }));
}

/// The connection has its sound: whether the talk begins with it.
pub(super) fn is_up(on: &mut On) -> bool {
    on.own.up_at = now_ms();
    let began = on.since.is_none();
    if began { on.since = Some(now_ms()); on.state["since"] = json!(on.since); }
    show(on, "listening");
    began
}
/// The sound is lost — another network, a sleep of the device —: the page is asked for a new connection (`open`). Else why the talk is over: too many
/// in a row did not hold, or the first one never had a sound (the network lets none through).
pub(super) fn anew(on: &mut On) -> Option<&'static str> {
    if on.own.up_at > 0 && now_ms().saturating_sub(on.own.up_at) > STABLE_MS { on.own.again = 0; }
    on.own.again += 1;
    if on.own.again > AGAIN_MAX || on.since.is_none() && on.own.again > 1 { return Some(if on.since.is_some() { "media_lost_closed" } else { "dial_failed" }) }
    show(on, if on.since.is_some() { "reconnecting" } else { "connecting" });
    open(on);
    None
}
/// What nobody tells: the voice has fallen silent, a phrase has no answer.
pub(super) fn falls_silent(on: &mut On, now: u64) {
    let quiet = |who: usize| now.saturating_sub(on.own.said[who].at);
    let silent = match on.state["status"].as_str() { Some("speaking") => quiet(VOICE) > SPOKEN_MS, Some("hearing") => quiet(OWNER) > HEARD_MS, Some("replying") => now > on.own.answer_by, _ => false };
    if silent { show(on, "listening"); }
}
/// What was said so far, as the voice of a new connection is given it: the last lines, a few thousand characters.
pub(super) fn remembered(on: &On) -> Vec<Value> {
    let now = [OWNER, VOICE].into_iter().map(|w| (w, tidy(&on.own.said[w].text))).filter(|(_, t)| worded(t));
    let lines: Vec<(usize, String)> = on.own.lines.iter().cloned().chain(now).collect();
    let mut room = LINES_CHARS;
    let mut out = Vec::new();
    for (who, t) in lines.iter().rev().take(LINES_MAX) {
        if room == 0 { break }
        let long = t.chars().count();
        // (of a line there is no room for, its end)
        let text: String = t.chars().skip(long.saturating_sub(room)).collect();
        room = room.saturating_sub(long);
        out.push(json!({ "role": if *who == OWNER { "user" } else { "assistant" }, "text": text }));
    }
    out.reverse();
    out
}

/// The microphone of the device is taken from the talk, or given back: the page does it, the state is told to whoever looks.
pub(super) fn mute(s: &Session, n: u64, muted: bool) {
    on_of(s, Some(n), |on| { on.state["muted"] = json!(muted); on.own.muted = muted.then(Instant::now); let v = on.state.clone(); on.push(v); });
}

/// A piece of what is being said. Both sides may speak at once: the owner's words are of the state only when the voice is silent.
pub(super) fn hears(on: &mut On, who: usize, piece: &str) {
    let now = now_ms();
    let said = &mut on.own.said[who];
    let begins = said.text.is_empty();
    // (a piece of no words is nobody's speech)
    if piece.trim().is_empty() { if !begins { said.text.push_str(piece); } return }
    if begins { said.from = now; }
    if said.text.len() < SAID_MAX { said.text.push_str(piece); }
    said.at = now;
    if begins && who == OWNER { on.own.fresh = true; super::heard::there(on); }
    words(on, who);
    // (while a connection is being made, that is what the state says)
    if on.own.up_at == 0 { return }
    if who == VOICE { show(on, "speaking"); } else if on.state["status"] != "speaking" { show(on, "hearing"); }
}
/// What is being said, as far as it is known, for the page of the call: its feed shows the words as they come, and gives their place to the line of
/// the journal, which has begun at the same moment (`from` is its `said_at`). For a page that is away nothing is kept: the line comes all
/// the same.
pub(super) fn words(on: &On, who: usize) {
    let Some(out) = &on.out else { return };
    // (what has become a message to the agent already stands in the feed as that message)
    if who == OWNER && awaited(&on.own, on.own.said[OWNER].from).is_some_and(|b| tight(&b.rest).starts_with(&tight(&on.own.said[OWNER].text))) { return }
    let text = tidy(&on.own.said[who].text);
    if worded(&text) { let _ = out.send(json!({ "ev": "words", "who": name(who), "text": text, "from": on.own.said[who].from })); }
}
pub(super) fn name(who: usize) -> &'static str { if who == OWNER { "owner" } else { "voice" } }
/// A phrase is over, `whole` — its words, torn at times ("hea rd") where the pieces are not: the pieces of it, as they came. The next
/// phrase may have begun before the end of this one was told: its pieces stay.
pub(super) fn cut(said: &mut Said, whole: &str) -> String {
    let want: Vec<char> = whole.chars().filter(|c| !c.is_whitespace()).collect();
    let (mut n, mut end) = (0, 0);
    let same = said.text.char_indices().filter(|(_, c)| !c.is_whitespace()).take(want.len()).all(|(i, c)| { let ok = want[n] == c; n += 1; end = i + c.len_utf8(); ok });
    if want.is_empty() { end = said.text.len(); } else if !same || n < want.len() { said.text.clear(); said.from = 0; return tidy(whole) }
    let rest = said.text.split_off(end);
    let line = std::mem::replace(&mut said.text, rest);
    if said.text.trim().is_empty() { said.text.clear(); said.from = 0; } else { said.from = now_ms(); }
    tidy(&line)
}
/// A phrase of `who` is over, `whole` — its words: the line of the journal.
pub(super) fn ends(on: &mut On, who: usize, whole: &str) -> Option<Line> {
    let from = match on.own.said[who].from { 0 => now_ms(), t => t };
    let text = cut(&mut on.own.said[who], whole);
    if who == OWNER && on.state["status"] == "hearing" { on.own.answer_by = now_ms() + ANSWER_MS; show(on, "replying"); }
    remember(on, who, &text);
    let line = lined(on, who, text, from);
    // (one that ends while a connection is being made is of the voice before, and he has not heard it)
    if who == VOICE && line.is_some() && on.own.up_at > 0 { super::heard::said(on, on.own.spoke); }
    line
}
/// What is being said this moment, taken as said: the call ends (`finish`), or its session does.
pub(super) fn last_words(on: &mut On) -> Vec<Line> {
    let mut out = Vec::new();
    for who in [OWNER, VOICE] {
        let said = std::mem::take(&mut on.own.said[who]);
        on.own.said[who].at = said.at;
        let text = tidy(&said.text);
        if worded(&text) { remember(on, who, &text); }
        out.extend(lined(on, who, text, said.from));
    }
    out
}
/// What was said as a line of the journal; None — there is no word in it.
pub(super) fn lined(on: &mut On, who: usize, text: String, from: u64) -> Option<Line> {
    let own = &mut on.own;
    if !worded(&text) {
        if let Some(b) = own.became.as_mut().filter(|_| who == OWNER) { b.now = false; }
        return None
    }
    let id = uuid::Uuid::new_v4().to_string();
    if who == VOICE { own.spoke += 1; return Some(Line { who, text, from, id, request: None }) }
    let request = rest_of(own, &text, from);
    if own.mine.len() == LINES_MAX { own.mine.remove(0); }
    own.mine.push(Mine { id: request.is_none().then(|| id.clone()), text: text.clone(), from, at: now_ms(), spoke: own.spoke });
    Some(Line { who, text, from, id, request })
}
/// The request that the owner's phrase begun at `from` may be of, told before the end of it: after the voice has said something, or long after, the
/// same words are an answer to something else.
pub(super) fn awaited(own: &Own, from: u64) -> Option<&Became> { own.became.as_ref().filter(|b| b.now || from <= b.by && own.spoke <= b.spoke) }
/// The request the owner's line `text`, begun at `from`, is of, when its words are what was still to come of it, or the beginning of that. One that
/// has other words, or more, is a line of its own.
pub(super) fn rest_of(own: &mut Own, text: &str, from: u64) -> Option<String> {
    let of = awaited(own, from).and_then(|b| Some((b.id.clone(), after(&b.rest, &tight(text))?.to_string())));
    let b = own.became.take();
    let (id, rest) = of?;
    own.became = b.filter(|_| worded(&rest)).map(|b| Became { rest, now: worded(&own.said[OWNER].text), ..b });
    Some(id)
}
/// (a point the voice was cut at is no line)
pub(super) fn worded(text: &str) -> bool { text.chars().any(char::is_alphanumeric) }
pub(super) fn remember(on: &mut On, who: usize, text: &str) {
    if !worded(text) { return }
    if on.own.lines.len() == LINES_MAX { on.own.lines.remove(0); }
    on.own.lines.push((who, text.to_string()));
}
/// Lines of the talk in the journal, with when each began to be said.
pub(super) fn tell(s: &Session, lines: Vec<Line>) {
    for l in lines {
        let mut ev = json!({ "kind": "voice_talk", "who": name(l.who), "text": l.text, "said_at": l.from, "uuid": l.id });
        if let Some(r) = l.request { ev["request"] = json!(r); }
        s.emit(ev);
    }
}

// ---- what was asked ----

/// The words without what is between them: one may be torn in one telling and whole in another.
pub(super) fn tight(t: &str) -> String { t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() }
/// What of `text` comes after its first words, `said` (bare): None — it does not begin with them, or they end in the middle of a word of it
/// (the Russian "da", yes, of "davay", go ahead).
pub(super) fn after<'a>(text: &'a str, said: &str) -> Option<&'a str> {
    let (mut said, mut within) = (said.chars().peekable(), false);
    for (i, c) in text.char_indices() {
        if !c.is_alphanumeric() { within = false; continue }
        if said.peek().is_none() { return (!within).then(|| &text[i..]) }
        if !c.to_lowercase().all(|c| said.next() == Some(c)) { return None }
        within = true;
    }
    said.peek().is_none().then_some("")
}
/// Where the words of `part` end in `phrase`, the last time they are there: to the letter or, torn in one of the two, by the words. None — it has
/// them not.
pub(super) fn upto(phrase: &str, part: &str) -> Option<usize> {
    let edge = |i: usize| !(phrase[..i].ends_with(char::is_alphanumeric) && phrase[i..].starts_with(char::is_alphanumeric));
    let words = tight(part);
    phrase.rmatch_indices(part).map(|(i, _)| (i, i + part.len())).find(|(i, end)| edge(*i) && edge(*end)).map(|(_, end)| end)
        .or_else(|| phrase.char_indices().rev().filter(|(i, c)| c.is_alphanumeric() && edge(*i)).find_map(|(i, _)| after(&phrase[i..], &words)).map(|left| phrase.len() - left.len()))
}
/// It goes on from the words before it: a small letter, a mark that closes.
pub(super) fn goes_on(t: &str) -> bool { t.starts_with(|c: char| c.is_lowercase() || ".,;:!?…)»%".contains(c)) }

/// What was asked, and in which words of the owner. The engine hands over what it has written down, and tells of both in one order: the words have
/// been heard by then, and it is there that they are looked for — its own list of phrases (`request`) is cut at every request, wherever the owner is
/// at that moment, and has the words handed over in it as one phrase more. They are the latest phrase that has them, up to their end: at times the
/// voice hands over the end of a phrase only — then it is the phrase —, and it may have gone on since. A pause in the middle of one cuts it into
/// lines — "…write one word" ": hello." —, and those are put together again, handed over together or not.
///
/// The end of a phrase is told after its request as often as before, and the next one may have begun, or be over already: what of it is being said
/// is told from the line that comes (`rest_of`). A line with other words in it than the request's is none of it: some words may then stand in the
/// feed twice — none is lost.
fn asked_in(own: &Own, item: &Value) -> Asked {
    let (t, done) = (now_ms(), own.mine.len());
    let (input, now) = (tidy(item.get("input_transcript").and_then(|t| t.as_str()).unwrap_or("")), tidy(&own.said[OWNER].text));
    let phrase = |i: usize| own.mine.get(i).map_or(now.as_str(), |l| l.text.as_str());
    let begun = |i: usize| own.mine.get(i).map_or(own.said[OWNER].from, |l| l.from);
    // (the voice has answered a phrase once by the time of its request, at the most: with more said since it is an old one)
    let near = |i: usize| own.mine.get(i).is_none_or(|l| l.at + ASKED_MS >= t && own.spoke <= l.spoke + 1);
    let run = |first: usize, end: usize| tight(&(first..end).map(phrase).collect::<String>());
    let last = if worded(&now) { done } else { done.saturating_sub(1) };
    let mut latest = (0..=last).rev().filter(|i| worded(phrase(*i)) && (*i == last || near(*i)));
    let found = if !worded(&input) { latest.next().filter(|i| near(*i)).map(|i| (i, i, phrase(i).len())) } else {
        latest.clone().find_map(|i| upto(phrase(i), &input).map(|end| (i, i, end)))
            .or_else(|| latest.find_map(|i| (0..i).rev().find(|f| run(*f, i + 1) == tight(&input)).map(|f| (f, i, phrase(i).len()))))
    };
    let Some((mut first, i, end)) = found else {
        // words of the voice's own, or not heard yet — the engine is known for neither: the lines that have the beginning of them, and the one
        // that will have the rest
        let text = request(item);
        let first = (0..done).find(|f| near(done - 1) && after(&text, &run(*f, done)).is_some()).unwrap_or(done);
        let rest = after(&text, &run(first, done)).unwrap_or("").to_string();
        return Asked { text, lines: first..done, rest };
    };
    let (said, whole) = (phrase(i), !worded(&phrase(i)[end..]));
    // (two phrases are in one while the end of the first is not told: the request before has stopped where the second begins)
    let from = awaited(own, begun(i)).filter(|_| i == done).and_then(|b| after(said, &tight(&b.rest)))
        .map(|left| said.len() - left.len()).filter(|f| *f < end && !goes_on(&said[*f..])).unwrap_or(0);
    let mut text = if first < i || (whole && tight(said) == tight(&input)) { input } else { said[from..if whole { said.len() } else { end }].trim().to_string() };
    while from == 0 && first > 0 && first + 4 > i && goes_on(&text) && begun(first) <= own.mine[first - 1].at + ASKED_MS {
        first -= 1;
        text = format!("{}{}{text}", phrase(first), if text.starts_with(char::is_alphanumeric) { " " } else { "" });
    }
    Asked { text, lines: first..i + usize::from(whole && i < done), rest: if i == done { said[..end].to_string() } else { String::new() } }
}
/// Request `id` is told: its words and the ids of its lines, which are of no other from now on. What of it is being said the page does not show
/// beside the message.
pub(super) fn taken(on: &mut On, id: &str, item: &Value) -> (String, Vec<String>) {
    let own = &mut on.own;
    let Asked { text, lines, rest } = asked_in(own, item);
    if worded(&rest) {
        let now = worded(&own.said[OWNER].text);
        own.became = Some(Became { id: id.to_string(), rest, now, by: now_ms() + REST_MS, spoke: own.spoke });
        if let Some(out) = on.out.as_ref().filter(|_| now) { let _ = out.send(json!({ "ev": "words", "who": name(OWNER), "text": "", "from": own.said[OWNER].from })); }
    }
    (text, own.mine[lines].iter_mut().filter_map(|l| l.id.take()).collect())
}

pub(super) fn bare(t: &str) -> String { t.chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase() }

/// The same by the list of the engine alone, when nothing of it was heard.
pub(super) fn request(item: &Value) -> String {
    let of = |v: Option<&Value>| tidy(v.and_then(|t| t.as_str()).unwrap_or(""));
    let input = of(item.get("input_transcript"));
    let mut lines: Vec<String> = item.get("active_transcript").and_then(|a| a.as_array()).into_iter().flatten().filter(|e| e.get("role").and_then(|r| r.as_str()) == Some("user")).map(|e| of(e.get("text"))).filter(|l| worded(l)).collect();
    if !worded(&input) { return lines.last().cloned().unwrap_or(input) }
    // the line it is, or is the end of; what was said after that one — nothing, or the same words once more — is not before it
    let whole = lines.iter().rposition(|l| l.len() > input.len() && l.ends_with(&input)).or_else(|| lines.iter().position(|l| *l == input));
    let mut asked = whole.map(|i| lines.drain(i..).next().unwrap()).unwrap_or(input);
    for before in lines.iter().rev().take(4) {
        let Some(first) = asked.chars().next() else { break };
        if first.is_alphanumeric() && !first.is_lowercase() { break }
        asked = if first.is_alphanumeric() { format!("{before} {asked}") } else { format!("{before}{asked}") };
    }
    asked
}

/// The words come in pieces, and a point has a space before it at times.
pub(super) fn tidy(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    for w in t.split_whitespace() {
        if !out.is_empty() && !w.starts_with(['.', ',', '!', '?', ';', ':', '…']) { out.push(' '); }
        out.push_str(w);
    }
    out
}

// ---- why it ended ----

// ---- why it ended ----

/// The causes the page has words of its own for (talks.ts `endKey`).
pub(super) const KNOWN: [&str; 9] = ["usage_limit", "token_expired", "not_listed", "too_old", "overloaded", "dial_failed", "too_long", "media_lost_closed", "no_offer"];
/// Why Codex or OpenAI ended the call, or did not begin it: a cause the page has words for, or the words themselves.
pub(super) fn cause(why: &crate::i18n::Said) -> String {
    // (known by the English words)
    let w = plain(why.en()).to_lowercase();
    let has = |words: &[&str]| words.iter().any(|x| w.contains(x));
    let known = if crate::session::is_limit_text(why.en()) || has(&["usage limit", "429", "too many requests", "quota"]) { "usage_limit" }
        else if has(&["401", "unauthorized", "refresh token", "sign in again", "log in again", "token has expired", "token is expired"]) { "token_expired" }
        else if has(&["method not found", "unknown variant", "experimentalapi", "not supported by this version", "unknown method"]) { "too_old" }
        else if has(&["403", "forbidden", "404", "not available", "not enabled", "not allowed", "no access"]) { "not_listed" }
        else if has(&["overloaded", "at capacity", "503", "502", "500 internal", "server_error"]) { "overloaded" }
        else if has(&["timed out", "timeout", "error sending request", "dns", "connection", "no answer to"]) { "dial_failed" }
        else { return said_no(why.now()) };
    known.to_string()
}
/// The words of an error without its address and the numbers of the request, which Codex puts after them.
pub(super) fn plain(why: &str) -> &str { [", url:", ", cf-ray", ", request id", ", x-request-id"].iter().fold(why, |w, cut| w.split(cut).next().unwrap_or(w)).trim() }
pub(super) fn said_no(why: &str) -> String { plain(why).chars().take(200).collect() }
