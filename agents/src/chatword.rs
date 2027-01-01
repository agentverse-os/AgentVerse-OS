//! What came of a message a bot was given, read out of the journal of its chat once the adapter says that the turn of its number has ended: one reading for the
//! rooms (roomrun.rs) and for the messengers (msgrun.rs). The first end of a turn is not always the end of the matter — helpers of the agent go on in the
//! background, a limit cuts a turn off that goes on later —: roomread.rs knows what is one word; here is when it is believed, by the record of the chat and by the
//! time.
//!
//! Nothing here writes: what was said before the answer behind other numbers is given to whoever wants it (`Came::Over`).
use crate::flowchat::{self, Off};
use crate::roomread::{self, Bad, Reader, Word};
use crate::App;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

/// The journal of a chat is read by pages, at most so many at a look; of a stretch longer than that the end.
pub const PAGE: i64 = 1000;
pub const PAGES: i64 = 20;
/// Something the agent had left at work is over: so long the engine is given to begin its turn for that. It does at once, or not at all.
pub const SOON_MS: i64 = 15_000;
/// While helpers are at work the journal is read again after so long: somebody else may have written in the chat meanwhile, and the word before that is over.
pub const READ_AGAIN_MS: i64 = 60_000;
/// The owner's own message may be written into a turn that runs already, and the record says nothing of one the engine has begun by itself a moment ago: whose turn it is stands before it. So many events before the message was given the reading begins.
pub const LEAD: i64 = 200;
/// The journal behind a message of the owner's own is read whole up to so many events; of a longer turn the last so many, from the middle of it: where the message stands is written down as soon as its turn has begun (msgrun.rs `stands`).
pub const MOST: i64 = (PAGES - 1) * PAGE;
pub const REST: i64 = 15 * PAGE;
/// Of a chat whose journal was cut — the owner has edited an older message there, and the numbers began anew — the last so many events are read.
const TAIL: i64 = 900;
const ASK_WAIT: Duration = Duration::from_secs(20);

/// How far the journal of a chat went when it was read last, since when it stands there, when that reading was (ms); by it the agent was at work, whatever his record says; a limit has cut him off in the
/// middle, and he goes on when it is over; how many turns the chat had ended then, by its record.
#[derive(Clone, Copy, Default)]
pub struct Still { pub end: i64, pub since: i64, pub read: i64, pub works: bool, pub later: bool, pub turns: i64 }
/// The words that have been said and are not believed yet, or whose agent goes on by himself: by the chat (a room has one turn of a bot at a time), or by the number.
pub type Stills = Mutex<HashMap<String, Still>>;
fn lock(m: &Stills) -> std::sync::MutexGuard<'_, HashMap<String, Still>> { m.lock().unwrap_or_else(|p| p.into_inner()) }

/// How a turn ended.
#[derive(Debug, Clone, Default)]
pub struct End { /// `answered`, or why there is no answer: `error`, `stopped`, `unknown`, `empty`, `refused`, a word of botinbox.rs `DECLINED`
    pub how: String, /// somebody else's words of it, one line
    pub words: String, pub text: String, /// what he said on the way to it, while helpers were at work: whom he asks there he asks
    pub before: Vec<String>, pub from: Option<i64>, pub to: Option<i64>, /// where the `result` stands that has its words: empty ones may follow
    pub at: Option<i64>, /// this is the start of it: the rest does not read
    pub cut: bool, /// something he has left at work for it goes on: more may come
    pub leaves: bool, /// his engine has compressed the chat, or begun it anew: what it was told once it has no more
    pub forgot: bool }
impl End { pub fn none(how: &str, words: &str) -> End { End { how: how.into(), words: crate::botitems::line(&bare(words), 300), ..Default::default() } } }
/// An engine's words without the body of the answer they came in, whole or cut off: 'API Error: 529 {"type":"error","error":{…"message":"Overloaded"}}' is "API Error: 529 Overloaded".
fn bare(w: &str) -> String {
    let said = || { let (at, rest) = (w.find('{')?, w[w.find("\"message\"")? + 9..].trim_start().strip_prefix(':')?); let m = serde_json::Deserializer::from_str(rest).into_iter::<String>().next()?.ok()?; (!m.trim().is_empty()).then(|| format!("{} {}", w[..at].trim(), m.trim()).trim().to_string()) };
    said().unwrap_or_else(|| w.to_string())
}

/// One request to the core, in the types of a chat of a step: why it did not go is told by whose words they are, never by the number alone (flowchat.rs `off`).
pub async fn ask(app: &App, m: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value, Off> { crate::botitems::ask_for(app, m, path, body, 16 * 1024 * 1024, ASK_WAIT).await.map_err(|(code, w)| flowchat::off(&if code == 0 { anyhow::anyhow!(w) } else { anyhow::anyhow!(said!("core {code}: {w}")) })) }

/// The journal of chat `chat` behind event `since`, up to event `upto` when there is one, read (roomread.rs). `from` — the message whose turn runs at `since`; `rec` — the record of the chat: its engine.
pub async fn journal(app: &App, ws: &str, chat: &str, since: i64, upto: Option<i64>, from: Option<i64>, rec: Option<&Value>) -> Result<Reader, Off> {
    let mut j = Reader::new(rec.and_then(|r| r["agent"].as_str()).unwrap_or(""), from);
    let mut at = since.max(0);
    for _ in 0..PAGES {
        // (a page that breaks off on its way comes as a good answer with nothing in it: that is no journal without a line)
        let Value::Array(ev) = ask(app, reqwest::Method::GET, &format!("/projects/{ws}/sessions/{chat}/events?since={at}&limit={PAGE}&lite=1"), None).await? else { return Err(Off::Away) };
        let whole = (ev.len() as i64) < PAGE;
        for e in ev { let n = e["seq"].as_i64().unwrap_or(at); if upto.is_some_and(|u| n > u) { return Ok(j) } at = at.max(n); j.push(e); }
        if whole { return Ok(j) }
    }
    Err(Off::No(said!("the chat's journal is longer than what is read at once").into()))
}
/// What the record of the chat, as new as what was read of its journal, says of it besides: no process — nothing of it is at work —, no helper at work.
pub fn as_recorded(j: &mut Reader, rec: Option<&Value>) {
    let Some(r) = rec.filter(|r| r["last_seq"].as_i64().unwrap_or(0) >= j.end) else { return };
    if r["alive"] == false { j.gone(); } else if !roomread::helpers(r) { j.alone(); }
}
/// The word known by `key` is looked at again as soon as its chat is at rest; `works` — its agent is at work, by the journal. Since when nothing has moved there: its journal stands where it does, and nobody is at work.
pub fn hold(stills: &Stills, key: &str, j: &Reader, works: bool, now: i64) -> i64 {
    let mut all = lock(stills);
    let s = all.entry(key.to_string()).or_insert(Still { end: j.end, since: now, ..Default::default() });
    if s.end != j.end || s.works && !works { (s.end, s.since) = (j.end, now); }
    (s.read, s.works, s.later) = (now, works, false);
    s.since
}

/// Which message it is about.
#[derive(Clone, Copy)]
pub enum Which<'a> { /// where it stands in the journal, and the `result` of its turn: the adapter says both of a turn of a room (agentd botinbox.rs)
    At { from: i64, to: i64 }, /// … and neither of the owner's own message: it is known by the permanent id of its number there (`in:<n>`), the end of its turn is the first `result` behind it. `began` — where it stands, when somebody has seen it
    Keyed { key: &'a str, began: Option<i64> } }
/// A message whose turn has ended by the word of the adapter.
pub struct Asked<'a> { pub ws: &'a str, pub chat: &'a str, /// how `Stills` knows it
    pub key: &'a str, pub which: Which<'a>, /// the reading begins behind this event, or before the message
    pub since: i64, /// the adapter's own words of the end
    pub said: &'a str, /// it was to stop; and nothing it has set going is taken back with it, or all of it is
    pub stopped: bool, pub whole: bool, /// the adapter does not say that it was this message's turn that ended so: one a limit has cut off goes on, whatever ended before it
    pub open: bool }
#[derive(Debug)]
pub enum Came { /// his agent works on for it, through helpers he has left at work, or is to go on in a moment with what they have reported (roomread.rs)
    NotYet, /// … and the words of other messages, or of none, that have ended in what was read before this one did
    Over { end: End, before: Vec<Word> } }

// ---------- a message is taken back ----------

/// What came of taking a message back.
pub enum Back { /// it is over: it has not gone, its turn is stopped, or there is nothing of it to stop
    Done, /// it is on its way this moment: a little later
    Wait, /// a limit has cut it off, and the adapter goes on with it by itself when that is over: nothing calls that off before (agentd botlimit.rs `cancel` is for workers alone)
    Later, /// not now, and why
    Again(String) }
pub fn words_of(w: &Off) -> String { match w { Off::No(m) | Off::Core(m) | Off::Spent(m) => m.clone(), Off::Stopped => crate::bots::STOPPED.into(), _ => t!("the workspace does not answer").into() } }
/// Record `e` of the host's inbox, which stands in the journal of chat `chat` under `key`, is taken back: what has not begun goes out of its queue, a turn that runs ends — this message's, no other —, and the helpers it has left at work. For a word of a
/// messenger (msgrun.rs), and for a step of a workflow (flowbot.rs). `began` — where it stands, when somebody has seen it; `floor` — how far the journal went when it was given. It may be asked for again and again.
pub async fn take_back(app: &std::sync::Arc<App>, e: &crate::botinbox::Entry, chat: &str, key: &str, began: Option<i64>, floor: i64, now: i64) -> Back {
    let ws = e.workspace.as_str();
    let (at, rec) = (format!("/projects/{ws}/sessions/{chat}"), app.hub.record_of(ws, chat));
    match e.state.as_str() {
        // (one of which a try has gone may be there, whatever we have heard of it: it is stopped there, when the adapter is known to have it. The tries end in a quarter of an hour)
        "waiting" if (e.tries > 0 || e.why.as_deref() == Some("ask")) && app.hub.running().contains(ws) => return Back::Wait,
        "waiting" => return if crate::botinbox::take_out(app, e.n, now) { Back::Done } else { Back::Wait },
        "delivering" => return Back::Wait,
        "queued" => {
            let item = rec.as_ref().and_then(|r| r["queued"].as_array()?.iter().find(|q| q["qid"] == key)?["id"].as_str().map(str::to_string)).filter(|i| crate::ids::plain_id(i));
            let r = match item { Some(i) => ask(app, reqwest::Method::DELETE, &format!("{at}/queue/{i}"), None).await, None => Err(Off::Gone) };
            crate::botinbox::look_now(app, ws);
            return match r { Ok(_) => Back::Done, Err(Off::Gone) => Back::Again(t!("the bot has the message already").into()), Err(o) => Back::Again(words_of(&o)) }
        }
        "delivered" => {}
        _ => return Back::Done,
    }
    let since = (began.map_or(floor, |b| b - 1) - LEAD).max(rec.as_ref().and_then(|r| r["last_seq"].as_i64()).unwrap_or(0) - MOST);
    let mut j = match journal(app, ws, chat, since, None, began.filter(|b| *b <= since), rec.as_ref()).await { Ok(j) => j, Err(Off::Gone | Off::Asleep) => return Back::Done, Err(o) => return Back::Again(words_of(&o)) };
    as_recorded(&mut j, rec.as_ref());
    let Some(of) = j.keys.get(key).copied().or(began.filter(|b| *b <= since)) else { return Back::Again(t!("the message is not in the chat yet").into()) };
    let Some(i) = j.words.iter().position(|x| x.of == Some(of)) else { return Back::Done };
    let (runs, tasks) = (j.running_on(i), j.helpers_of(i));
    // (it was written into the turn of another: its own is to come)
    if !runs && tasks.is_empty() && j.owes(of) { return Back::Again(t!("the turn has not begun yet").into()) }
    if !runs && tasks.is_empty() && matches!(j.words[i].bad, Some(Bad::Error(_))) && rec.as_ref().is_some_and(roomread::held) { return Back::Later }
    let mut bad = None;
    if runs { if let Err(o) = ask(app, reqwest::Method::POST, &format!("{at}/interrupt"), Some(&serde_json::json!({}))).await { if !matches!(o, Off::Gone | Off::Asleep) { bad = Some(o); } } }
    for t in tasks.iter().filter(|t| crate::ids::plain_id(t)) { let _ = ask(app, reqwest::Method::POST, &format!("{at}/tasks/{t}/stop"), Some(&serde_json::json!({}))).await; }
    crate::botinbox::look_now(app, ws);
    match bad { Some(o) => Back::Again(words_of(&o)), None => Back::Done }
}

/// What the message came to, as the journal of its chat tells it.
pub async fn came(app: &App, stills: &Stills, a: &Asked<'_>, now: i64) -> Result<Came, Off> {
    let rec = app.hub.record_of(a.ws, a.chat);
    if rec.is_none() && !app.hub.listening(a.ws) { return Ok(Came::NotYet) }
    // (he was at work when the journal was read last, through helpers, or a limit had cut him off, and the record says that it is so still: hours of that are not read again and again. Behind the owner's ■
    // nobody goes on when the limit is over, and the record says of the sign-in what it said before)
    // (… in a room. In a chat the owner writes into himself the turn that has just ended may be of this message, while the next one of his keeps the chat at work)
    let keyed = matches!(a.which, Which::Keyed { .. });
    let turns = rec.as_ref().and_then(|r| r.pointer("/usage/turns")).and_then(Value::as_i64).unwrap_or(0);
    if a.whole && lock(stills).get(a.key).is_some_and(|s| now - s.read < READ_AGAIN_MS && (!keyed || s.turns == turns) && rec.as_ref().is_some_and(|r| s.works && roomread::busy(r) || s.later && !a.stopped && roomread::held(r))) { return Ok(Came::NotYet) }
    let (began, ended) = match a.which { Which::At { from, to } => (Some(from), to), Which::Keyed { began, .. } => (began, 0) };
    // (read from where the chat was read before; of a turn longer than a look reads, and of what his helpers have done behind it, the end)
    let since = if keyed { (began.map_or(a.since, |f| f - 1) - LEAD).max(0) } else { began.map_or(a.since, |f| a.since.min(f - 1)) };
    let last = rec.as_ref().and_then(|r| r["last_seq"].as_i64()).unwrap_or(ended).max(ended);
    // (the numbers of the journal began anew since: it was cut)
    let since = if last > 0 && since > last { last - TAIL } else { since };
    let long = last - since > if keyed { MOST } else { PAGES * PAGE / 2 };
    let since = if long { since.max(last - if keyed { REST } else { PAGES * PAGE / 4 }) } else { since };
    let mut j = journal(app, a.ws, a.chat, since, None, began.filter(|f| since >= *f), rec.as_ref()).await?;
    as_recorded(&mut j, rec.as_ref());
    let missing = |what: &str| Off::No(said!("{what} is not in the journal").into());
    let (from, to) = match a.which {
        Which::At { from, to } => (from, to),
        // (given again by an adapter that began anew it stands there twice: the last one is the one whose turn ends)
        Which::Keyed { key, began } => {
            let from = j.keys.get(key).copied().or(began.filter(|f| since >= *f)).ok_or_else(|| missing(t!("the message")))?;
            match j.ends.iter().copied().find(|e| *e > from) {
                Some(to) => (from, to),
                // (its turn went with the adapter, and nothing has ended there since)
                None if j.lost.contains(&from) => return Ok(Came::Over { end: End { from: Some(from), to: Some(j.end), ..End::none("unknown", "") }, before: vec![] }),
                None => return Err(missing(t!("the end of the turn"))),
            }
        }
    };
    if j.end < to { let lost = t!("the end of the turn {to}"); return Err(missing(&lost)) }
    let no = |how: &str, words: &str, to: Option<i64>| End { from: Some(from), to, ..End::none(how, words) };
    let ended = |j: &Reader| j.words.iter().filter(|w| w.to > 0).cloned().collect::<Vec<_>>();
    let at = match j.of(from) {
        Some(i) => i,
        // (written into a turn the engine had begun by itself: the adapter takes the end of that one for his. His own turn is to come — it went with its process — or the engine has taken the message in there
        // and then, or has nothing to say to it)
        None if j.owes(from) => { hold(stills, a.key, &j, true, now); if let Some(s) = lock(stills).get_mut(a.key) { s.turns = turns; } return Ok(Came::NotYet) }
        None if j.lost.contains(&from) => { let all = ended(&j); let to = all.iter().map(|w| w.to).max().unwrap_or(to).max(to); return Ok(Came::Over { end: no("unknown", "", Some(to)), before: all }) }
        None if now - hold(stills, a.key, &j, false, now) < SOON_MS => return Ok(Came::NotYet),
        // (stopped before it began)
        None if a.stopped => return Ok(Came::Over { end: no("stopped", "", Some(to)), before: ended(&j) }),
        None => match j.words.iter().position(|w| w.to >= to) { Some(i) => i, None => return Ok(Came::Over { end: End { how: "answered".into(), from: Some(from), to: Some(to), ..Default::default() }, before: vec![] }) },
    };
    // (a limit had cut it off together with another one, and one line has gone on for both: what came of that is its end too)
    let (mine, at) = (at, j.words[at].with.filter(|x| j.words[*x].to > j.words[at].to).unwrap_or(at));
    let w = j.words[at].clone();
    // (a report that has come while another message's turn runs lies in line behind that one: nobody else's runs in a room)
    let soon = j.soon_on(at) || j.soon_on(mine);
    // (what stands there for it may be the answer to the message before it: that is seen when the engine is at rest)
    let unsure = j.unsure(at) || j.unsure(mine);
    let works = j.works_on(at) || j.works_on(mine) || (soon && keyed || unsure) && j.running();
    // (a turn for a report cut off by the limit goes on when the limit is over, as any. What another helper has brought meanwhile is told at once, and the rest when it comes: `leaves`)
    let later = matches!(w.bad, Some(Bad::Error(_))) && rec.as_ref().is_some_and(|r| roomread::held(r) && (!w.said.is_empty() || a.open && r["continues"] != false));
    // (between the end of a turn and the one the engine begins by itself for a report lie some 20 ms, in which the record says that he is at rest: flowchat.rs `CALM_SECS`)
    // (… but not while the engine answers another message: it has gone on)
    let wait = if soon { SOON_MS } else if unsure || w.helped && !(keyed && j.running()) { flowchat::CALM_SECS * 1000 } else { 0 };
    if a.whole && (works || !a.stopped && (later || now - hold(stills, a.key, &j, false, now) < wait)) { hold(stills, a.key, &j, works, now); if let Some(s) = lock(stills).get_mut(a.key) { (s.later, s.turns) = (later, turns); } return Ok(Came::NotYet) }
    let before = ended(&j).into_iter().filter(|x| *x != w && x.to < w.to).collect();
    let end = match w.bad {
        // (taken back while his helpers go on, or the turn for them: what he has said so far is told with what is to come, late)
        _ if a.stopped && (works || soon) => no("stopped", "", None),
        // (stopped with his helpers: his last word was not said, and nobody will say it)
        _ if a.stopped && w.halted => no("stopped", "", Some(w.to)),
        Some(Bad::Stopped) => no("stopped", "", Some(w.to)),
        Some(Bad::Cut) => no("unknown", "", Some(w.to)),
        Some(Bad::Error(ref words)) => no("error", if w.said.is_empty() && !a.said.is_empty() { a.said } else { words }, Some(w.to)),
        None => End { how: "answered".into(), text: w.text().to_string(), before: w.before().iter().map(|b| b.1.clone()).collect(), from: w.of.filter(|_| at == mine).or(Some(from)), to: Some(w.to), at: w.at(), forgot: long || j.forgot, ..Default::default() },
    };
    Ok(Came::Over { end: End { leaves: j.leaves(at), ..end }, before })
}
