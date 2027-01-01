//! Who speaks next in a room of bots: the rules alone — no clock, no network, no store. The owner writes; the one he asked answers and may ask his colleagues;
//! their answers come back to him; when nobody has anything left to do, the request is over. The rules work on what the tables have (`Request`), change it, and
//! say nothing else: roomrun.rs loads it, calls one of these, and writes it back within one change of the store.
//!
//! * One request of a room is open at a time; a message of the owner while it is open joins it.
//! * A **turn** is one reading of the room by one bot and his one answer. A **round** is over when all its turns are; then the next one is laid.
//! * An **ask** is a line of an answer (`@handle: what to do`). It is read once its bot was given a line of the feed at or after it (`upto`), done once that turn
//!   is over (`row`). One that a limit has refused stands in `left` and waits for "Continue" or for the owner's next word.
//! * `hands` counts the turns given for asks since the owner's last word: at most `HANDS` for each bot he asked.
//! * `own` are the bots the owner asked himself, by name or as the lead: the last word is theirs (`closing`), unless one passed the matter on whole.
//! * A turn the others went on without is **late**: its bot has nobody waiting for him, and what he says comes when it comes. The owner's word is late too, never
//!   dropped: one that had not begun begins when his bot is free.
use serde::{Deserialize, Serialize};

/// Asks between bots, for each bot the owner asked: then the room waits for him (no limit of answers).
pub const HANDS: u32 = 8;
/// Turns of rooms that think at once in one workspace.
pub const PLACES: usize = 2;
/// The owner, where a bot's id stands otherwise.
pub const OWNER: &str = "owner";

/// Where a turn is: in line — its bot was given nothing yet, and a new message of the owner joins it —, given to the bot, over for its round but
/// not for the bot (`Late`: he has it, or it waits for its place still; what he says comes into the feed and calls nobody), over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Is { Line, Sent, Late, Done }

#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    /// its number in the table; 0 — not written yet
    pub id: i64,
    pub round: u32,
    pub bot: String,
    /// whose word it is: `OWNER`, or the bot whose ask or answer brought it
    pub by: String,
    /// every message of the owner it answers was to everyone: the bots answer side by side, and may have nothing to add
    pub everyone: bool,
    /// the last word of one the owner asked himself: he can ask nobody any more
    pub closing: bool,
    /// "Continue" laid it
    pub pressed: bool,
    /// the owner's messages it answers: their lines in the feed. Of one "Continue" has laid, the asks too that he had read as news while a limit held them
    pub msgs: Vec<i64>,
    pub is: Is,
    /// it has a place: its record in the host's inbox is made, or is being made
    pub begun: bool,
    /// the last line of the feed its bot was given with it
    pub upto: Option<i64>,
    /// the line of the feed that came of it: an answer, or a note in place of one
    pub row: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ask { pub row: i64, pub by: String, pub to: String, /// the whole answer was this one ask: the matter is passed on
    pub whole: bool }

/// What a limit has not let go: an ask (its line, who asked whom), or the owner's own message (`by` — `OWNER`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Left { pub row: i64, pub by: String, pub to: String }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State { Open, Over, Limit, Stopped }

/// Why a request stands (`limit`, `stopped`): the asks are used up; the last word of a bot asked once more; the room's day limit is used up; the workspace stopped in the
/// middle; the owner's ■.
pub const ASKS: &str = "asks";
pub const LAST: &str = "last";
pub const DAY: &str = "day";
pub const WORKSPACE: &str = "workspace";
pub const BY_OWNER: &str = "owner";

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub state: State,
    pub why: &'static str,
    pub round: u32,
    pub hands: u32,
    pub most: u32,
    pub own: Vec<String>,
    pub closed: Vec<String>,
    pub left: Vec<Left>,
    pub turns: Vec<Turn>,
    pub asks: Vec<Ask>,
}

/// Rule 2: whom a message is to, in the order they begin, and whether it is to everyone. `names` — the bots named at its start, `all` — "@all".
/// The page counts the same (`rooms/who.ts`): one table of examples for both.
pub fn to_whom(members: &[String], lead: &str, everyone: bool, names: &[String], all: bool) -> (Vec<String>, bool) {
    if all || (everyone && names.is_empty()) { return (members.iter().filter(|m| *m == lead).chain(members.iter().filter(|m| *m != lead)).cloned().collect(), true) }
    if names.is_empty() { return (members.iter().filter(|m| *m == lead).cloned().collect(), false) }
    let mut out: Vec<String> = Vec::new();
    for n in names { if members.contains(n) && !out.contains(n) { out.push(n.clone()); } }
    (out, false)
}

impl Default for Request { fn default() -> Self { Request { state: State::Open, why: "", round: 1, hands: 0, most: HANDS, own: vec![], closed: vec![], left: vec![], turns: vec![], asks: vec![] } } }

impl Request {
    // ---- what follows from the tables ----
    /// The last line of the feed `b` was given in this request.
    fn seen(&self, b: &str) -> i64 { self.turns.iter().filter(|t| t.bot == b).filter_map(|t| t.upto).max().unwrap_or(0) }
    fn refused(&self, a: &Ask) -> bool { self.left.iter().any(|l| l.row == a.row && l.to == a.to) }
    /// The asks to `b` he was not given yet and no limit holds.
    pub fn unread(&self, b: &str) -> Vec<&Ask> { let s = self.seen(b); self.asks.iter().filter(|a| a.to == b && a.row > s && !self.refused(a)).collect() }
    /// The line that came of ask `a`: of the first turn that has read it and is over.
    fn done(&self, a: &Ask) -> Option<i64> { self.turns.iter().filter(|t| t.bot == a.to && t.upto.is_some_and(|u| u >= a.row)).find_map(|t| t.row) }
    /// What `b` has asked for himself: not passed on whole, not refused.
    fn mine<'a>(&'a self, b: &'a str) -> impl Iterator<Item = &'a Ask> { self.asks.iter().filter(move |a| a.by == b && !a.whole && !self.refused(a)) }
    fn waits(&self, b: &str) -> bool { self.mine(b).any(|a| self.done(a).is_none()) }
    fn round_of(&self, a: &Ask) -> u32 { self.turns.iter().find(|t| t.row == Some(a.row)).map(|t| t.round).unwrap_or(0) }
    /// The round `b` asked in, when something he asked for is done and he has not read it: the word comes back to him.
    pub fn owed(&self, b: &str) -> Option<u32> { let s = self.seen(b); self.mine(b).filter(|a| self.done(a).is_some_and(|r| r > s)).map(|a| self.round_of(a)).max() }
    /// The lines that came of what `b` asked for and he has not read: answers, or notes in place of one.
    pub fn came(&self, b: &str) -> Vec<i64> { let s = self.seen(b); let mut v: Vec<i64> = self.mine(b).filter_map(|a| self.done(a)).filter(|r| *r > s).collect(); v.sort_unstable(); v.dedup(); v }
    /// `b` has not read the last words of one he had called.
    fn behind(&self, b: &str) -> bool { let s = self.seen(b); self.turns.iter().any(|t| t.is == Is::Done && t.row.is_some_and(|r| r > s) && self.mine(b).any(|a| a.to == t.bot)) }
    /// Whether `b` has a turn with a place that is not over (a late one too): he gets no other one before.
    fn at_work(&self, b: &str) -> bool { self.turns.iter().any(|t| t.bot == b && t.begun && t.is != Is::Done) }

    /// The lines of the feed turn `t` is given, when the last one is `n`: one to everyone — up to the owner's message, whoever has answered it already; a late one —
    /// up to the line where the others went on without it: what was asked of its bot since is for his next turn.
    pub fn upto(t: &Turn, n: i64) -> i64 { if t.is == Is::Late { t.row.unwrap_or(n) } else if t.everyone { t.msgs.last().copied().unwrap_or(n) } else { n } }

    fn add(&mut self, bot: &str, by: &str) -> &mut Turn {
        self.turns.push(Turn { id: 0, round: self.round, bot: bot.into(), by: by.into(), everyone: false, closing: false, pressed: false, msgs: vec![], is: Is::Line, begun: false, upto: None, row: None });
        self.turns.last_mut().unwrap()
    }

    // ---- what changes them ----
    /// Rule 1: the owner's message, line `row` of the feed, `to` and `all` as `to_whom` says. The count begins anew: what a limit had refused waits
    /// again — his own earlier words that the day limit holds while somebody still thinks, too. A turn in line takes the message in; one that was given goes on, and its bot
    /// gets the next one in this very round.
    pub fn say(&mut self, row: i64, to: &[String], all: bool) {
        let held: Vec<Left> = self.left.drain(..).filter(|l| l.by == OWNER && l.row > 0).collect();
        self.closed.clear();
        (self.hands, self.most, self.why) = (0, HANDS * to.len() as u32, "");
        for b in to {
            if !all && !self.own.contains(b) { self.own.push(b.clone()); }
            if let Some(t) = self.turns.iter_mut().find(|t| t.bot == *b && t.is == Is::Line) {
                t.everyone = all && t.by == OWNER && t.everyone;
                t.by = OWNER.into(); t.closing = false; t.msgs.push(row);
            } else { let t = self.add(b, OWNER); t.everyone = all; t.msgs.push(row); }
        }
        for l in held {
            if !self.turns.iter().any(|t| t.bot == l.to && t.is == Is::Line) { self.add(&l.to, OWNER); }
            self.take_over(&l.to, &[l.row], false);
        }
    }
    /// Bot `b`'s own job is due in the room (roomjobs.rs `post`): line `row` of the feed, and one turn of his by his own word — whatever holds a bot who begins by himself holds it. He may call the others as one the owner has asked, and
    /// the last word is his. The request is a new one: nothing of the clock joins another.
    pub fn wake(&mut self, row: i64, b: &str) {
        (self.hands, self.most, self.why) = (0, HANDS, "");
        if !self.own.iter().any(|o| o == b) { self.own.push(b.into()); }
        self.add(b, b).msgs.push(row);
    }
    /// The turn of `b` that is in line takes the owner's messages `msgs` of an earlier one of his over, before its own (`all` — they were to everyone): that one was
    /// not given and never will be, or makes way for the owner's word (roomrun.rs `take_over`).
    pub fn take_over(&mut self, b: &str, msgs: &[i64], all: bool) {
        let Some(t) = self.turns.iter_mut().find(|t| t.bot == b && t.is == Is::Line).filter(|_| !msgs.is_empty()) else { return };
        t.everyone = all && t.everyone;
        t.by = OWNER.into(); t.closing = false;
        t.msgs.extend(msgs); t.msgs.sort_unstable(); t.msgs.dedup();
    }
    /// Turn `i` makes way: it is as if it had never been laid, though its bot may have it still (`Late`) — what he was asked is unread again, and his next turn has it.
    pub fn make_way(&mut self, i: usize) { let t = &mut self.turns[i]; (t.is, t.upto, t.row) = (Is::Late, None, None); }

    /// Rule 3: the turns that may have a place now, the owner's word first: their bots have no other one under way — in this request, nor in one
    /// before it (`busy`: a late one, one that is being stopped). A late word of the owner that had not begun is one of them, whatever became of the request.
    pub fn may_begin(&self, busy: impl Fn(&str) -> bool) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        for owner in [true, false] {
            for (i, t) in self.turns.iter().enumerate() {
                if matches!(t.is, Is::Line | Is::Late) && !t.begun && (t.by == OWNER) == owner && !self.at_work(&t.bot) && !busy(&t.bot) && !out.iter().any(|j| self.turns[*j].bot == t.bot) { out.push(i); }
            }
        }
        out
    }
    /// Turn `i` goes to its bot now, when the last line of the feed is `n`: from here on it takes no other message in.
    pub fn given(&mut self, i: usize, n: i64) {
        let t = &mut self.turns[i];
        t.upto = Some(Self::upto(t, n));
        if t.is == Is::Line { t.is = Is::Sent; }
    }

    /// Turn `i` is over: line `row` of the feed came of it, with the asks of the answer (`to` — bots of the room, `whole` — it was nothing but one
    /// ask). A late one calls nobody. The asks of a closing one go nowhere: they stand in `left`.
    pub fn ended(&mut self, i: usize, row: i64, members: &[String], to: &[String], whole: bool) {
        let t = &mut self.turns[i];
        if t.is == Is::Done { return }
        if t.is == Is::Late { t.is = Is::Done; return }
        t.is = Is::Done;
        t.row = Some(row);
        if t.upto.is_none() { t.upto = Some(row); }
        let (by, closing) = (t.bot.clone(), t.closing);
        let mut kept: Vec<String> = Vec::new();
        for x in to { if members.contains(x) && *x != by && !kept.contains(x) { kept.push(x.clone()); } }
        let whole = whole && kept.len() == 1 && !closing;
        for x in kept {
            if closing { self.left.push(Left { row, by: by.clone(), to: x.clone() }); }
            self.asks.push(Ask { row, by: by.clone(), to: x, whole });
        }
    }

    /// What `b` was asked and has not been given is a turn of his now, not at the end of the round: ■ is to reach it.
    pub fn lay(&mut self, b: &str) {
        let Some(by) = self.unread(b).last().map(|a| a.by.clone()) else { return };
        if !self.turns.iter().any(|t| t.bot == b && t.is == Is::Line) { self.add(b, &by); }
    }
    /// ■ has reached turn `i`, which was not given: line `row` says so.
    pub fn halted(&mut self, i: usize, row: i64) { let t = &mut self.turns[i]; t.is = Is::Done; if t.row.is_none() { t.row = Some(row); } if t.upto.is_none() { t.upto = Some(row); } }
    /// … and it stands behind another one of its bot that is being stopped: over for its round (the feed ends with line `n` now); the line that is to say so comes with
    /// the end of that one (`halted`).
    pub fn behind_stop(&mut self, i: usize, n: i64) { let t = &mut self.turns[i]; (t.is, t.begun) = (Is::Late, false); if t.upto.is_none() { t.upto = Some(n); } }

    /// Whether the round can only wait: everybody in it waits (`waits`, by the turn's place in `turns`) — for the owner, a limit, his own chats, or, not
    /// begun yet, for the end of a late turn of his own.
    pub fn stuck(&self, waits: impl Fn(usize) -> bool) -> bool {
        let mut some = false;
        for (i, t) in self.turns.iter().enumerate() { if matches!(t.is, Is::Line | Is::Sent) { if !waits(i) { return false } some = true; } }
        some
    }
    /// Rule 5: the ten minutes of those who wait are over. The others go on without them — for each of these bots a line of the feed, from `row` on, says so —,
    /// when there is anybody to go on; None: there is nobody, the request waits for them as it is. The bots, in the order of their lines. `said` — the line that has just said the same of a bot, with nobody's word
    /// behind it: it is not said twice (he was asked once more in that very round).
    pub fn go_without(&mut self, row: i64, members: &[String], said: impl Fn(&str) -> Option<i64>) -> Option<Vec<String>> {
        if !self.turns.iter().any(|t| matches!(t.is, Is::Line | Is::Sent)) { return None }
        let mut next = self.clone();
        let mut lines: Vec<String> = Vec::new();
        for t in next.turns.iter_mut().filter(|t| matches!(t.is, Is::Line | Is::Sent)) {
            let n = said(&t.bot).unwrap_or_else(|| row + lines.iter().position(|b| *b == t.bot).unwrap_or_else(|| { lines.push(t.bot.clone()); lines.len() - 1 }) as i64);
            // (a colleague's ask that had not begun is over: whoever asked goes on, and its bot is given it again with his next turn. The owner's word stays)
            t.is = if t.begun || !t.msgs.is_empty() { Is::Late } else { Is::Done };
            t.row = Some(n);
            if t.upto.is_none() { t.upto = t.row; }
        }
        next.close(members);
        if next.state != State::Open { return None }
        *self = next;
        Some(lines)
    }

    /// Rules 5–7: the round is over — the next one is laid, or the request ends. Nothing happens while a turn of it is not over.
    pub fn close(&mut self, members: &[String]) {
        if self.state != State::Open || self.turns.iter().any(|t| matches!(t.is, Is::Line | Is::Sent)) { return }
        self.round += 1;
        // the asks nobody was given yet: one turn for all of them — unless the word comes back to that bot anyway
        let spent = self.hands >= self.most;
        for x in members {
            if self.unread(x).is_empty() || (self.owed(x).is_some() && !spent) { continue }
            if self.hands >= self.most { self.refuse(x); continue }
            let (mut by, mut passed) = (String::new(), Vec::new());
            for a in self.unread(x) { by = a.by.clone(); if a.whole && self.own.contains(&a.by) { passed.push(a.by.clone()); } }
            // rule 7: the matter was passed on whole — the last word is now his
            for b in passed { self.own.retain(|o| *o != b); if !self.own.contains(x) { self.own.push(x.clone()); } }
            self.hands += 1;
            self.add(x, &by);
        }
        if self.turns.iter().any(|t| t.is == Is::Line) { return }
        // nobody new: the word goes back to him whose asks are done, the last to ask first; nobody has all of them done — to the last to ask
        let owed: Vec<(String, u32, bool)> = members.iter().filter_map(|b| self.owed(b).map(|r| (b.clone(), r, !self.waits(b)))).collect();
        if !owed.is_empty() {
            let ready = owed.iter().any(|o| o.2);
            let last = owed.iter().filter(|o| o.2 || !ready).map(|o| o.1).max().unwrap_or(0);
            for (b, ..) in owed.iter().filter(|o| (o.2 || !ready) && o.1 == last) {
                if !self.unread(b).is_empty() { if self.hands >= self.most { self.refuse(b) } else { self.hands += 1 } }
                let s = self.seen(b);
                let by = self.mine(b).filter_map(|a| self.done(a).filter(|r| *r > s).map(|r| (r, a.to.clone()))).max().map(|x| x.1).unwrap_or_default();
                self.add(b, &by);
            }
            return
        }
        // the last word of those the owner asked himself
        if self.left.is_empty() {
            let closing: Vec<String> = members.iter().filter(|b| self.own.contains(b) && !self.closed.contains(b) && self.behind(b)).cloned().collect();
            for b in &closing { let by = self.turns.iter().filter(|t| t.is == Is::Done && t.bot != *b).max_by_key(|t| t.row).map(|t| t.bot.clone()).unwrap_or_default(); self.closed.push(b.clone()); self.add(b, &by).closing = true; }
            if !closing.is_empty() { return }
        }
        (self.state, self.why) = if self.left.is_empty() { (State::Over, "") } else { (State::Limit, if self.why == DAY { DAY } else if self.hands >= self.most { ASKS } else { LAST }) };
    }
    fn refuse(&mut self, x: &str) { let more: Vec<Left> = self.unread(x).into_iter().map(|a| Left { row: a.row, by: a.by.clone(), to: a.to.clone() }).collect(); self.left.extend(more); }

    /// Rule 8: "Continue" — the count begins anew, and everybody in `left` gets a turn, as the owner's word. A word that was only to come back (no line,
    /// from a bot) comes back by itself once the others have ended.
    pub fn go_on(&mut self) {
        let mut left = std::mem::take(&mut self.left);
        if left.iter().any(|l| l.row > 0 || l.by == OWNER) { left.retain(|l| l.row > 0 || l.by == OWNER); }
        let mut to: Vec<String> = Vec::new();
        for l in &left { if !to.contains(&l.to) { to.push(l.to.clone()); } }
        (self.state, self.why, self.hands, self.most) = (State::Open, "", 0, HANDS * to.len().max(1) as u32);
        self.closed.clear();
        self.round += 1;
        for b in to {
            // (the word had come back to him when the last ask was used up: what he was asked behind it he has read, and it is unread no more)
            let seen = self.seen(&b);
            let mut msgs: Vec<i64> = left.iter().filter(|l| l.to == b && l.row > 0 && (l.by == OWNER || l.row <= seen)).map(|l| l.row).collect();
            msgs.sort_unstable();
            msgs.dedup();
            let t = self.add(&b, OWNER);
            (t.msgs, t.pressed) = (msgs, true);
        }
    }

    /// The room's day limit is reached: what has not begun does not begin and stands in `left`; what thinks goes on to its end, and then the request
    /// stands too (`Limit`, `DAY`).
    pub fn no_money(&mut self, members: &[String]) {
        if self.state != State::Open || !self.turns.iter().any(|t| t.is == Is::Line && !t.begun) { return }
        self.unlay(|t| !t.begun);
        self.why = DAY;
        if self.turns.iter().any(|t| matches!(t.is, Is::Line | Is::Sent)) { return }
        for x in members { self.refuse(x); }
        self.state = State::Limit;
    }
    /// The room's day limit is reached while bot `b` is at work with no turn of the room — a worker of his, a turn he has begun by himself —: he is stopped, and stands
    /// in `left` as one who was cut off: "Continue" gives him a turn. The request stands (`DAY`), a finished one too, once nobody of it thinks any more. What the owner
    /// has stopped himself stays so.
    pub fn cut_short(&mut self, b: &str) {
        if self.why == BY_OWNER { return }
        if !self.left.iter().any(|l| l.to == b) { self.left.push(Left { row: 0, by: OWNER.into(), to: b.into() }); }
        if self.state == State::Stopped { return }
        self.why = DAY;
        if !self.turns.iter().any(|t| matches!(t.is, Is::Line | Is::Sent)) { self.state = State::Limit; }
    }
    /// The request stands at once: the workspace stopped in the middle of it (`WORKSPACE`) — whoever had not ended stands in `left`, with the owner's messages he
    /// was at —, or the owner pressed ■ (`BY_OWNER`), which leaves nothing. What was not given is as if it had never been laid, what was given is late: line `row`
    /// stands in its place.
    pub fn stand(&mut self, why: &'static str, row: i64, members: &[String]) {
        self.unlay(|_| true);
        for x in members { self.refuse(x); }
        for t in self.turns.iter_mut().filter(|t| t.is == Is::Sent) {
            (t.is, t.row) = (Is::Late, Some(row));
            if t.msgs.is_empty() { self.left.push(Left { row: 0, by: OWNER.into(), to: t.bot.clone() }); }
            for m in &t.msgs { self.left.push(Left { row: *m, by: OWNER.into(), to: t.bot.clone() }); }
        }
        if why == BY_OWNER { self.left.clear(); }
        (self.state, self.why) = (State::Stopped, why);
    }
    /// The turns in line that `which` picks are taken back, as if they had never been laid (`Done`, nothing given, no line of the feed): what they were for —
    /// the owner's messages, the asks, the word that came back — stands in `left`.
    fn unlay(&mut self, which: impl Fn(&Turn) -> bool) {
        for i in 0..self.turns.len() {
            if self.turns[i].is != Is::Line || !which(&self.turns[i]) { continue }
            let t = self.turns[i].clone();
            let mut left: Vec<Left> = t.msgs.iter().map(|m| Left { row: *m, by: OWNER.into(), to: t.bot.clone() }).collect();
            left.extend(self.unread(&t.bot).into_iter().map(|a| Left { row: a.row, by: a.by.clone(), to: a.to.clone() }));
            if left.is_empty() { left.push(Left { row: 0, by: t.by.clone(), to: t.bot.clone() }); }
            self.left.extend(left);
            (self.turns[i].is, self.turns[i].begun) = (Is::Done, false);
        }
    }

    /// Bot `b` is no longer in the room (deleted): line `row` says so. His turns are over, what he was asked is done with this line, nothing waits for him.
    pub fn gone(&mut self, b: &str, row: i64) { self.leaves(b, row, |_| false) }
    /// … the owner has taken him out, and his chat stays his: a turn he has (`has`) is over for its round alone, it is the adapter's word that ends it. (Nobody hears what he says then: roomedit.rs `left`.)
    pub fn taken_out(&mut self, b: &str, row: i64, has: impl Fn(&Turn) -> bool) { self.leaves(b, row, has) }
    fn leaves(&mut self, b: &str, row: i64, has: impl Fn(&Turn) -> bool) {
        for t in self.turns.iter_mut().filter(|t| t.bot == b && t.is != Is::Done) { if t.row.is_none() { t.row = Some(row); } if t.upto.is_none() { t.upto = Some(row); } t.is = if has(t) { Is::Late } else { Is::Done }; }
        self.left.retain(|l| l.to != b);
        self.own.retain(|o| o != b);
        if !self.unread(b).is_empty() { let t = self.add(b, OWNER); t.is = Is::Done; t.upto = Some(row); t.row = Some(row); }
        // (it stood for him alone, whatever had stopped it: a card with nobody on it would do nothing at "Continue")
        if matches!(self.state, State::Limit | State::Stopped) && self.why != BY_OWNER && self.left.is_empty() { (self.state, self.why) = (State::Over, ""); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Who answers: the table the page counts by too (agents/ui/src/lib/rooms/who.ts).
    #[test]
    fn who_answers_is_one_table_for_both_sides() {
        let all: serde_json::Value = serde_json::from_str(include_str!("../ui/src/lib/rooms/who.cases.json")).unwrap();
        let list = |v: &serde_json::Value| -> Vec<String> { serde_json::from_value(v.clone()).unwrap() };
        let cases = all["answers"].as_array().unwrap();
        assert!(cases.len() >= 13);
        for c in cases { assert_eq!(to_whom(&list(&c["bots"]), c["lead"].as_str().unwrap(), c["everyone"] == true, &list(&c["to"]), c["all"] == true), (list(&c["ids"]), c["every"] == true), "{}", c["what"]); }
    }

    /// A room and its bots, who answer as they are told: the same moves roomrun.rs makes, with a feed that is a counter.
    struct Play { m: Vec<String>, lead: String, everyone: bool, n: i64, q: Request, log: Vec<String> }
    fn ids(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }
    impl Play {
        fn new(everyone: bool) -> Play { Play { m: ids(&["P", "S", "L"]), lead: "P".into(), everyone, n: 0, q: Request::default(), log: vec![] } }
        fn say(&mut self, names: &[&str], all: bool) {
            let (to, all) = to_whom(&self.m, &self.lead, self.everyone, &ids(names), all);
            if self.q.state != State::Open || self.n == 0 { self.q = Request::default(); }
            self.n += 1;
            self.q.say(self.n, &to, all);
        }
        /// The turns that may begin have their places and are given.
        fn begin(&mut self) -> Vec<usize> {
            let going = self.q.turns.iter().filter(|t| t.is == Is::Sent).count();
            let v: Vec<usize> = self.q.may_begin(|_| false).into_iter().take(PLACES.saturating_sub(going)).collect();
            for i in &v { self.q.turns[*i].begun = true; self.q.given(*i, self.n); }
            v
        }
        fn end(&mut self, i: usize, to: &[&str], whole: bool) {
            self.n += 1;
            let t = self.q.turns[i].clone();
            self.q.ended(i, self.n, &self.m, &ids(to), whole);
            self.log.push(format!("{}{}{}{}", t.bot, if t.closing { "*" } else { "" }, if to.is_empty() || t.is == Is::Late { "" } else { "→" }, if t.is == Is::Late { "(late)".into() } else { to.join(",") }));
        }
        /// To its end: each bot gives its answers in turn, and nothing more when they are over.
        fn run(&mut self, script: &[(&str, &[&[&str]])]) -> String {
            let mut k: std::collections::HashMap<String, usize> = Default::default();
            for _ in 0..200 {
                self.begin();
                let Some(i) = self.q.turns.iter().position(|t| t.is == Is::Sent) else { self.q.close(&self.m); if self.q.state != State::Open { return self.show() } continue };
                let b = self.q.turns[i].bot.clone();
                let at = k.entry(b.clone()).or_default();
                let said: &[&str] = script.iter().find(|(x, _)| *x == b).and_then(|(_, a)| a.get(*at)).copied().unwrap_or(&[]);
                *at += 1;
                let whole = said.first() == Some(&"!");
                self.end(i, if whole { &said[1..] } else { said }, whole);
            }
            panic!("does not end: {}", self.log.join("|"))
        }
        fn show(&self) -> String { format!("{} {:?}{} {}", self.log.join("|"), self.q.state, if self.q.left.is_empty() { String::new() } else { format!(" left {}", self.q.left.iter().map(|l| l.to.as_str()).collect::<Vec<_>>().join(",")) }, self.q.hands) }
    }
    type Script<'a> = &'a [(&'a str, &'a [&'a [&'a str]])];

    /// The pictures of the design and the cases beside them: who speaks, whom he asks (`*` — his closing turn), how the request ends, the asks counted.
    #[test]
    fn who_speaks_next_case_by_case() {
        let one = |names: &[&str], all: bool, everyone: bool, script: Script| { let mut p = Play::new(everyone); p.say(names, all); p.run(script) };
        for (what, names, all, everyone, script, want) in [
            ("nobody is asked", &[][..], false, false, &[][..] as Script, "P Over 0"),
            ("two at once", &[], false, false, &[("P", &[&["S", "L"]])], "P→S,L|S|L|P Over 2"),
            ("a name at the start; she asks on", &["S"], false, false, &[("S", &[&["L"]])], "S→L|L|S Over 1"),
            ("repair and check, twice", &[], false, false, &[("P", &[&["S"], &["S"]]), ("S", &[&["P"], &["P"]])], "P→S|S→P|P→S|S→P|P|S|P* Over 4"),
            ("two steps in a row", &[], false, false, &[("P", &[&["S"], &["L"]])], "P→S|S|P→L|L|P Over 2"),
            ("do it, then check again", &[], false, false, &[("P", &[&["S"], &["S"]])], "P→S|S|P→S|S|P Over 2"),
            ("a third ask to the same bot", &[], false, false, &[("P", &[&["S"], &["S"], &["S"]])], "P→S|S|P→S|S|P→S|S|P Over 3"),
            ("a chain of three", &[], false, false, &[("P", &[&["S"]]), ("S", &[&["L"]])], "P→S|S→L|L|S|P Over 2"),
            ("passed on whole", &[], false, false, &[("P", &[&["!", "S"]])], "P→S|S Over 1"),
            ("passed on whole, and asked on", &[], false, false, &[("P", &[&["!", "S"]]), ("S", &[&["L"]])], "P→S|S→L|L|S Over 2"),
            ("everyone", &[], false, true, &[], "P|S|L Over 0"),
            ("everyone, and one asks", &[], false, true, &[("S", &[&["P"]])], "P|S→P|L|P|S Over 1"),
            ("everyone, but a name", &["S"], false, true, &[], "S Over 0"),
            ("“@all” once", &[], true, false, &[], "P|S|L Over 0"),
            ("two names", &["S", "L"], false, false, &[], "S|L Over 0"),
            ("himself, a stranger, twice the same", &[], false, false, &[("P", &[&["P", "X", "S", "S"]])], "P→P,X,S,S|S|P Over 1"),
        ] { assert_eq!(one(names, all, everyone, script), want, "{what}"); }
    }

    /// Eight asks for each bot the owner asked: the ninth stands in `left`, and "Continue" lets it go with a count begun anew.
    #[test]
    fn the_ninth_ask_waits_for_the_owner() {
        let nine: Vec<&[&str]> = vec![&["S"]; 9];
        let back: Vec<&[&str]> = vec![&["P"]; 9];
        let mut p = Play::new(false);
        p.say(&[], false);
        assert_eq!(p.run(&[("P", &nine), ("S", &back)]), "P→S|S→P|P→S|S→P|P→S|S→P|P→S|S→P|P→S|S→P Limit left S,P 8");
        assert_eq!((p.q.why, p.q.most), (ASKS, 8));
        p.q.go_on();
        p.log.clear();
        // (hers to him is unread; his to her came to her as news, with the word that came back to her: it goes with her turn)
        let asks = |p: &Play, b: &str| (p.q.unread(b).iter().map(|a| a.row).collect::<Vec<_>>(), p.q.turns.iter().find(|t| t.bot == b && t.pressed).unwrap().msgs.clone());
        assert_eq!((asks(&p, "S"), asks(&p, "P")), ((vec![], vec![10]), (vec![11], vec![])));
        assert_eq!(p.run(&[]), "S|P|S|P* Over 0");
        assert_eq!(p.q.most, 16, "eight for each of the two who go on");
    }

    /// A message that follows: before anybody began it is one turn with both; to a bot at work, his next turn; the count begins anew.
    #[test]
    fn a_message_that_follows_joins() {
        let mut p = Play::new(false);
        p.say(&[], false); p.say(&[], false);
        assert_eq!(p.q.turns.iter().map(|t| (t.bot.as_str(), t.msgs.clone())).collect::<Vec<_>>(), [("P", vec![1, 2])]);
        // both he called are at work
        let mut p = Play::new(false);
        p.say(&[], false); p.begin(); p.end(0, &["S", "L"], false); p.q.close(&p.m); p.begin(); p.say(&[], false); p.begin();
        assert_eq!(p.run(&[]), "P→S,L|S|L|P|P Over 0");
        // the lead himself is
        let mut p = Play::new(false);
        p.say(&[], false); p.begin(); p.say(&[], false); p.begin(); p.end(0, &["S"], false);
        assert_eq!(p.run(&[]), "P→S|P|S|P Over 1");
        // to another one
        let mut p = Play::new(false);
        p.say(&[], false); p.begin(); p.say(&["L"], false); p.begin(); p.end(0, &["S"], false);
        assert_eq!(p.run(&[]), "P→S|L|S|P Over 1");
        // to everyone, then to one of them by name before she began: she answers him, and may not keep silent
        let mut p = Play::new(true);
        p.say(&[], false); p.say(&["L"], false);
        assert_eq!(p.q.turns.iter().map(|t| (t.bot.as_str(), t.everyone, t.msgs.len())).collect::<Vec<_>>(), [("P", true, 1), ("S", true, 1), ("L", false, 2)]);
    }

    /// One who waits holds the round for ten minutes; then the others go on without him, and what he says later calls nobody. With nobody to go on the
    /// request waits as it is.
    #[test]
    fn the_others_go_on_without_one_who_waits() {
        let mut p = Play::new(false);
        p.say(&[], false); p.begin(); p.end(0, &["S", "L"], false); p.q.close(&p.m); p.begin();
        p.end(2, &[], false);
        assert!(!p.q.stuck(|_| false) && p.q.stuck(|i| i == 1));
        let row = p.n + 1;
        assert_eq!(p.q.go_without(row, &p.m, |_| None).unwrap(), ["S"]);
        p.n = row;
        p.begin(); p.end(3, &[], false); p.q.close(&p.m);
        assert_eq!(p.q.state, State::Over);
        p.end(1, &["L"], false);
        assert_eq!(p.show(), "P→S,L|L|P|S(late) Over 2");
        // asked once more in the round that had to go on without him: over with the line that has said so
        let mut p = Play::new(false);
        p.say(&["P", "S"], false); p.begin(); p.end(0, &["S"], false);
        let row = p.n + 1;
        assert_eq!(p.q.go_without(row, &p.m, |_| None).unwrap(), ["S"]);
        p.n = row;
        assert!(p.begin().is_empty() && p.q.turns.last().is_some_and(|t| t.bot == "S" && t.is == Is::Line));
        assert_eq!(p.q.go_without(row + 1, &p.m, |b| (b == "S").then_some(row)).unwrap(), [""; 0]);
        assert_eq!(p.q.turns.iter().map(|t| (t.bot.as_str(), t.is, t.row)).collect::<Vec<_>>()[2..], [("S", Is::Done, Some(row)), ("P", Is::Line, None)]);
        let mut p = Play::new(false);
        p.say(&[], false); p.begin();
        let before = p.q.clone();
        assert!(p.q.go_without(2, &p.m, |_| None).is_none() && p.q == before);
        assert_eq!(p.run(&[("P", &[&["S"]])]), "P→S|S|P Over 1");
    }

    /// A second word of the owner to a bot who waits: both his turns wait, one line says so, the others go on; once he is free he is given it — with what was said up to
    /// that line, and calls nobody. What a colleague asked him behind his back is over with the line, and unread by nobody.
    #[test]
    fn a_word_of_the_owner_to_one_who_waits_is_never_dropped() {
        let mut p = Play::new(false);
        p.say(&["P", "S"], false); p.begin(); p.say(&["S"], false);
        p.end(0, &["L"], false);
        assert!(p.q.may_begin(|_| false).is_empty(), "one turn of a bot at a time");
        let row = p.n + 1;
        assert_eq!(p.q.go_without(row, &p.m, |_| None).unwrap(), ["S"]);
        p.n = row;
        assert_eq!(p.q.turns.iter().filter(|t| t.bot == "S").map(|t| (t.is, t.begun, t.msgs.clone(), t.row)).collect::<Vec<_>>(), [(Is::Late, true, vec![1], Some(row)), (Is::Late, false, vec![2], Some(row))]);
        assert_eq!(p.begin(), [3], "the round goes on: L is asked");
        p.end(1, &[], false);
        p.n += 4;
        assert_eq!(p.q.may_begin(|_| false), [2], "her second word, once the first is over");
        p.begin();
        assert_eq!((p.q.turns[2].is, p.q.turns[2].upto), (Is::Late, Some(row)));
        p.end(2, &["P"], false);
        assert_eq!((p.q.turns[2].is, p.q.asks.len()), (Is::Done, 1), "a late answer calls nobody");
        // asked by a colleague while she waits, not begun: over with the line; the owner's word that takes an earlier one over has both
        let mut p = Play::new(false);
        p.say(&["P", "S"], false); p.begin(); p.end(0, &["S"], false);
        p.q.turns[1].is = Is::Done; p.q.turns[1].row = Some(9); p.q.close(&p.m);
        assert_eq!(p.q.turns.last().map(|t| (t.bot.as_str(), t.by.as_str())), Some(("S", "P")));
        p.q.take_over("S", &[1], false);
        assert_eq!(p.q.turns.last().map(|t| (t.by.as_str(), t.msgs.clone())), Some((OWNER, vec![1])));
        p.q.say(12, &ids(&["S"]), false); p.q.take_over("S", &[1, 4], false);
        assert_eq!(p.q.turns.last().map(|t| t.msgs.clone()), Some(vec![1, 4, 12]));
    }

    /// An ask that waits for nothing but the owner's word makes way for it: his message has the ask with it, and he who asked gets the answer to both.
    #[test]
    fn an_ask_that_makes_way_is_given_again() {
        let mut p = Play::new(false);
        p.say(&[], false); p.begin(); p.end(0, &["S"], false); p.q.close(&p.m); p.begin();
        p.say(&["S"], false); p.q.make_way(1);
        assert!(p.q.unread("S").len() == 1 && p.q.may_begin(|_| false).is_empty(), "she has the former one still");
        p.end(1, &[], false);
        assert_eq!(p.run(&[("S", &[&[], &["L"]])]), "P→S|S(late)|S|P Over 0");
        assert!(p.q.turns.iter().all(|t| t.is == Is::Done));
    }

    /// The workspace stopped in the middle: whoever had not ended goes on with "Continue", and the word still comes back to him who asked; the owner's
    /// own ■ leaves nothing; the day limit lets what thinks end, and holds the rest.
    #[test]
    fn a_request_that_stands_goes_on_where_it_was() {
        let mut p = Play::new(false);
        p.say(&[], false); p.begin(); p.end(0, &["S", "L"], false); p.q.close(&p.m); p.begin();
        p.n += 1;
        { let m = p.m.clone(); p.q.stand(WORKSPACE, p.n, &m); }
        assert_eq!((p.q.state, p.q.left.iter().map(|l| l.to.as_str()).collect::<Vec<_>>()), (State::Stopped, vec!["S", "L"]));
        for i in [1, 2] { p.q.ended(i, 0, &p.m, &[], false); }
        p.q.go_on();
        p.log.clear();
        assert_eq!(p.run(&[]), "S|L|P Over 0");
        // … with the owner's own words, when it was one of his he was at
        let mut p = Play::new(false);
        p.say(&["S"], false); p.say(&["S"], false); p.begin(); p.n += 1;
        { let m = p.m.clone(); p.q.stand(WORKSPACE, p.n, &m); }
        p.q.ended(0, 0, &p.m, &[], false); p.q.go_on();
        assert_eq!(p.q.turns.last().map(|t| (t.bot.as_str(), t.msgs.clone(), t.pressed)), Some(("S", vec![1, 2], true)));
        let mut p = Play::new(false);
        p.say(&[], false); p.begin(); p.n += 1; { let m = p.m.clone(); p.q.stand(BY_OWNER, p.n, &m); }
        assert_eq!((p.q.state, p.q.left.len(), p.q.turns[0].is), (State::Stopped, 0, Is::Late));
        // the day limit: L was in line, S thinks
        let mut p = Play::new(false);
        p.say(&[], false); p.begin(); p.end(0, &["S", "L"], false); p.q.close(&p.m);
        p.q.turns[1].begun = true; p.q.given(1, p.n);
        { let m = p.m.clone(); p.q.no_money(&m); }
        assert_eq!((p.q.state, p.q.why, p.q.left.len()), (State::Open, DAY, 1));
        p.end(1, &[], false); p.q.close(&p.m); { let m = p.m.clone(); p.q.no_money(&m); }
        assert_eq!((p.q.state, p.q.why, p.q.left.iter().map(|l| l.to.as_str()).collect::<Vec<_>>()), (State::Limit, DAY, vec!["L", "P"]));
        p.q.go_on(); p.log.clear();
        assert_eq!(p.run(&[]), "L|P Over 0");
        // … and holds his own words too; he writes to another one while somebody thinks: they wait again, for the bot they were to
        let mut p = Play::new(false);
        p.say(&["P", "S"], false); p.q.turns[0].begun = true; p.q.given(0, p.n);
        { let m = p.m.clone(); p.q.no_money(&m); }
        p.say(&["L"], false);
        assert_eq!((p.q.left.len(), p.q.turns.iter().filter(|t| t.is == Is::Line).map(|t| (t.bot.as_str(), t.msgs.clone())).collect::<Vec<_>>()), (0, vec![("L", vec![2]), ("S", vec![1])]));
    }

    /// A bot deleted in the middle: his turn is over with the line that says so, and whoever asked him gets the word back; asked and not begun — the same.
    #[test]
    fn a_bot_that_is_gone_leaves_nobody_waiting() {
        let mut p = Play::new(false);
        p.say(&[], false); p.begin(); p.end(0, &["S", "L"], false); p.q.close(&p.m); p.begin();
        p.n += 1; p.m.retain(|m| m != "S"); p.q.gone("S", p.n);
        assert_eq!(p.run(&[]), "P→S,L|L|P Over 2");
        let mut p = Play::new(false);
        p.say(&[], false); p.begin(); p.end(0, &["S"], false);
        p.n += 1; p.m.retain(|m| m != "S"); p.q.gone("S", p.n);
        assert_eq!(p.run(&[]), "P→S|P Over 0");
    }

    /// … taken out by the owner while he thinks: the round goes on at once, whoever asked him gets the word back, and his turn ends when his chat says so. Back in the middle of it, he is asked nothing he was asked before, begins nothing while he has that turn, and what
    /// he had asked for himself comes back to him. A request that stood for him alone is over, for others too it stands without him.
    #[test]
    fn a_bot_that_is_taken_out_has_his_turn_until_his_chat_ends_it() {
        let mut p = Play::new(false);
        p.say(&[], false); p.begin(); p.end(0, &["S", "L"], false); p.q.close(&p.m); p.begin();
        p.n += 1; p.m.retain(|m| m != "S"); p.q.taken_out("S", p.n, |t| t.begun);
        assert_eq!((p.q.turns[1].is, p.q.turns[1].row, p.q.owed("P").is_some()), (Is::Late, Some(p.n), true));
        p.m.push("S".into());
        assert!(p.q.unread("S").is_empty() && p.q.may_begin(|_| false).is_empty());
        p.end(2, &["S"], false); p.q.close(&p.m);
        assert!(p.q.turns.iter().any(|t| t.bot == "S" && t.is == Is::Line) && !p.q.may_begin(|_| false).iter().any(|i| p.q.turns[*i].bot == "S"), "she is asked anew, and has the former turn still");
        p.end(1, &["L"], false);
        assert_eq!(p.run(&[]), "P→S,L|L→S|S(late)|S|L|P Over 3");
        // the one who had asked for something himself
        let mut p = Play::new(false);
        p.say(&[], false); p.begin(); p.end(0, &["S"], false); p.q.close(&p.m); p.begin();
        p.n += 1; p.m.retain(|m| m != "P"); p.q.taken_out("P", p.n, |t| t.begun);
        p.m.insert(0, "P".into());
        assert_eq!(p.run(&[]), "P→S|S|P Over 1");
        // the cards
        for (why, others) in [(WORKSPACE, false), (WORKSPACE, true), (DAY, false)] {
            let mut p = Play::new(false);
            p.say(if others { &["S", "L"] } else { &["S"] }, false); p.n += 1;
            let m = p.m.clone();
            if why == DAY { p.q.no_money(&m); } else { p.q.stand(why, p.n, &m); }
            p.n += 1; p.m.retain(|m| m != "S"); p.q.taken_out("S", p.n, |t| t.begun);
            assert_eq!((p.q.state, p.q.left.iter().map(|l| l.to.as_str()).collect::<Vec<_>>()), if others { (State::Stopped, vec!["L"]) } else { (State::Over, vec![]) }, "{why}");
        }
    }

    /// A bot's own job is due (`wake`): one turn of his, by himself, with its line; whom he calls comes back to him, and the last word is his. The owner's word that comes before it is given takes it in and makes the turn his own, one that comes
    /// behind it is his next one; what a stopped workspace had cut goes on with the line of the job.
    #[test]
    fn a_job_of_his_own_is_one_turn_and_the_last_word_is_his() {
        let begun = || { let mut p = Play::new(true); p.n = 1; p.q.wake(1, "S"); p };
        let mut p = begun();
        assert_eq!(p.q.turns.iter().map(|t| (t.bot.as_str(), t.by.as_str(), t.msgs.clone(), t.everyone)).collect::<Vec<_>>(), [("S", "S", vec![1], false)]);
        assert_eq!(p.run(&[("S", &[&["L"]]), ("L", &[&["P"]])]), "S→L|L→P|P|L|S Over 2");
        let mut p = begun();
        assert_eq!(p.run(&[("S", &[&["L"]]), ("L", &[&["S"]])]), "S→L|L→S|S|L|S* Over 2");
        // the owner's word, before and behind
        let mut p = begun();
        p.say(&["S"], false);
        assert_eq!(p.q.turns.iter().map(|t| (t.by.as_str(), t.msgs.clone())).collect::<Vec<_>>(), [(OWNER, vec![1, 2])]);
        let mut p = begun();
        p.begin(); p.say(&["S"], false);
        assert_eq!(p.run(&[]), "S|S Over 0");
        // cut off by the workspace, and gone on with
        let mut p = begun();
        p.begin(); p.n += 1; { let m = p.m.clone(); p.q.stand(WORKSPACE, p.n, &m); }
        p.q.ended(0, 0, &p.m, &[], false); p.q.go_on();
        assert_eq!(p.q.turns.last().map(|t| (t.bot.as_str(), t.by.as_str(), t.msgs.clone(), t.pressed)), Some(("S", OWNER, vec![1], true)));
        // random ones: asks, messages that join, a wait, a workspace that stops. Each ends within its bounds, the line of the job was given to its bot or stands on the card, and no ask is lost
        for seed in 1..=300u64 {
            let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
            let mut die = move |n: u64| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 11) % n };
            let (mut p, talk, mut heard, mut more, mut steps) = (begun(), die(100), false, 0, 0);
            loop {
                steps += 1;
                assert!(steps < 1000 && p.q.hands <= p.q.most, "seed {seed}: {:?}", p.q);
                heard |= p.begin().iter().any(|i| p.q.turns[*i].msgs.contains(&1));
                let going: Vec<usize> = p.q.turns.iter().enumerate().filter(|(_, t)| t.is == Is::Sent).map(|x| x.0).collect();
                match die(20) {
                    0 if more < 4 => { more += 1; let to = [["S"], ["P"], ["L"]][die(3) as usize]; if p.q.state == State::Open { p.say(&to, false); } }
                    1 if p.q.state == State::Open => { p.n += 1; { let m = p.m.clone(); p.q.stand(WORKSPACE, p.n, &m); } }
                    2 if p.q.state == State::Open => { let m = p.m.clone(); if let Some(l) = p.q.go_without(p.n + 1, &m, |_| None) { p.n += l.len() as i64; } }
                    _ if !going.is_empty() => { let i = going[die(going.len() as u64) as usize]; let to: Vec<&str> = ["P", "S", "L"].into_iter().filter(|_| die(100) < talk).collect(); let whole = die(5) == 0; p.end(i, &to, whole); }
                    _ => { let m = p.m.clone(); p.q.close(&m); }
                }
                if p.q.state == State::Open { continue }
                if let Some(i) = p.q.turns.iter().position(|t| t.is == Is::Late && t.begun) { p.end(i, &[], false); continue }
                assert!(heard || p.q.left.iter().any(|l| l.to == "S" && l.row == 1) || p.q.turns.iter().any(|t| t.is == Is::Late && t.msgs.contains(&1)), "seed {seed}: the job is lost: {:?}", p.q);
                for b in ["P", "S", "L"] { assert!(p.q.unread(b).is_empty(), "seed {seed}: an ask to {b} is lost"); }
                if matches!(p.q.state, State::Limit | State::Stopped) && more < 4 && !p.q.left.is_empty() { more += 1; p.q.go_on(); continue }
                break
            }
        }
    }

    /// Random rooms: two to six bots who ask at random, messages that follow, turns that wait, late answers, ■, a workspace that stops, a day limit, a bot
    /// deleted, one taken out and brought back. The bounds hold, everything ends, neither a word of the owner nor an ask is lost, and the last word is of him the owner asked.
    #[test]
    fn whatever_the_bots_say_a_request_ends_and_loses_nothing() {
        let mut seen: std::collections::BTreeMap<String, u64> = Default::default();
        let n = |k: &str| std::env::var(k).ok().and_then(|n| n.parse::<u64>().ok());
        let from = n("FROM").unwrap_or(1);
        for seed in from..from + n("ROOMS").unwrap_or(300) { one_room(seed, &mut seen); }
        for k in ["over", "limit asks", "limit day", "stopped workspace", "stopped owner", "joined", "to one who waits", "waited", "without", "late", "a late word", "gone", "taken out", "back", "went on"] { assert!(seen.get(k).copied().unwrap_or(0) > 2, "{k}: {seen:?}"); }
        if std::env::var("ROOMS").is_ok() { println!("{seen:?}"); }
    }
    fn one_room(seed: u64, seen: &mut std::collections::BTreeMap<String, u64>) {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut die = move |n: u64| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 11) % n };
        let size = 2 + die(5) as usize;
        let mut p = Play::new(die(10) < 4);
        p.m = (0..size).map(|i| format!("b{i}")).collect();
        p.lead = p.m[0].clone();
        let (talk, whole, chatty, slow, odd) = (die(100), die(40), die(6), [0, 0, 5, 20][die(4) as usize], if die(3) == 0 { 2 } else { 0 });
        let mut count = |k: &str| *seen.entry(k.to_string()).or_default() += 1;
        let mut waits: Vec<usize> = vec![];
        // the owner's words of this request: the line, to whom; the ones each bot was given
        let mut said: Vec<(i64, Vec<String>)> = vec![];
        let mut out: Vec<String> = vec![];
        let mut heard: std::collections::HashSet<(String, i64)> = Default::default();
        let (mut steps, mut more) = (0, 0);
        let (mut begun, mut poor): (u32, bool);
        let mut ended = false;
        macro_rules! say { () => {{
            let names: Vec<String> = if die(10) < 3 { p.m.iter().filter(|_| die(3) == 0).cloned().collect() } else { vec![] };
            let once = names.is_empty() && die(10) == 0;
            let (to, all) = to_whom(&p.m, &p.lead, p.everyone, &names, once);
            if p.q.state == State::Open && !said.is_empty() { count("joined"); if to.iter().any(|b| p.q.turns.iter().enumerate().any(|(i, t)| t.bot == *b && waits.contains(&i))) { count("to one who waits"); } } else { p.q = Request::default(); said.clear(); waits.clear(); }
            p.n += 1; p.q.say(p.n, &to, all); said.push((p.n, to)); begun = 0; poor = false;
        }} }
        say!();
        loop {
            steps += 1;
            assert!(steps < 3000, "seed {seed}: does not end");
            // places: who waits has given his back
            let thinks = p.q.turns.iter().enumerate().filter(|(i, t)| t.is == Is::Sent && !waits.contains(i)).count();
            if poor { { let m = p.m.clone(); p.q.no_money(&m); } }
            let v: Vec<usize> = p.q.may_begin(|_| false).into_iter().take(PLACES.saturating_sub(thinks)).collect();
            for i in v { let t = &mut p.q.turns[i]; t.begun = true; heard.extend(t.msgs.iter().map(|m| (t.bot.clone(), *m))); let (is, row) = (t.is, t.row); p.q.given(i, p.n); begun += 1; if is == Is::Late { count("a late word"); assert_eq!((p.q.turns[i].is, p.q.turns[i].upto), (Is::Late, row)); } }
            let going: Vec<usize> = p.q.turns.iter().enumerate().filter(|(i, t)| t.is == Is::Sent && !waits.contains(i)).map(|x| x.0).collect();
            let held: Vec<usize> = p.q.turns.iter().enumerate().filter(|(i, t)| t.is == Is::Late && t.begun || t.is == Is::Sent && waits.contains(i)).map(|x| x.0).collect();
            assert!(going.len() <= PLACES && p.q.hands <= p.q.most, "seed {seed}");
            for b in &p.m { assert!(p.q.turns.iter().filter(|t| t.bot == *b && t.begun && t.is != Is::Done).count() <= 1, "seed {seed}: two turns of {b} at once"); }
            let at_most = p.q.most + 2 * (size as u32) * (1 + p.q.hands) + said.len() as u32 * size as u32;
            assert!(begun <= at_most, "seed {seed}: {begun} turns");
            let end = |p: &mut Play, i: usize, waits: &mut Vec<usize>, die: &mut dyn FnMut(u64) -> u64| {
                let to: Vec<String> = if die(20) == 0 { vec![] } else { p.m.iter().filter(|_| die(100) < talk).cloned().collect() };
                p.n += 1;
                let m = p.m.clone();
                p.q.ended(i, p.n, &m, &to, die(100) < whole);
                waits.retain(|w| *w != i);
            };
            if p.q.state == State::Open && die(100) < chatty && said.len() < 6 { say!(); }
            else if p.q.state == State::Open && die(100) < odd {
                match die(5) {
                    0 => { p.n += 1; { let m = p.m.clone(); p.q.stand(BY_OWNER, p.n, &m); } said.clear(); for t in p.q.turns.iter_mut().filter(|t| !t.begun) { t.is = Is::Done; } }
                    1 => { p.n += 1; { let m = p.m.clone(); p.q.stand(WORKSPACE, p.n, &m); } }
                    2 => poor = true,
                    k @ (3 | 4) if p.m.len() > 1 => { let b = p.m.remove(die(p.m.len() as u64) as usize); p.n += 1; if k == 3 { p.q.gone(&b, p.n); count("gone"); } else { p.q.taken_out(&b, p.n, |t| t.begun); count("taken out"); out.push(b.clone()); } for (_, to) in said.iter_mut() { to.retain(|x| *x != b); } if p.lead == b { p.lead = p.m[0].clone(); } }
                    _ => {}
                }
            }
            else if !out.is_empty() && die(100) < 20 { p.n += 1; p.m.push(out.remove(0)); count("back"); }
            else if !going.is_empty() && die(100) < slow { waits.push(going[die(going.len() as u64) as usize]); count("waited"); }
            else if !held.is_empty() && die(100) < if going.is_empty() { 50 } else { 15 } { let i = held[die(held.len() as u64) as usize]; if p.q.turns[i].is == Is::Late { count("late"); } end(&mut p, i, &mut waits, &mut die); }
            else if going.is_empty() && p.q.stuck(|i| waits.contains(&i) || !p.q.turns[i].begun && p.q.turns.iter().any(|t| t.bot == p.q.turns[i].bot && t.begun && t.is != Is::Done)) { let m = p.m.clone(); if let Some(l) = p.q.go_without(p.n + 1, &m, |_| None) { p.n += l.len() as i64; count("without"); } }
            else if !going.is_empty() { let i = going[die(going.len() as u64) as usize]; end(&mut p, i, &mut waits, &mut die); }
            else {
                let m = p.m.clone();
                p.q.close(&m);
                if p.q.state == State::Open { continue }
                // what he asked for himself he has read, and the last word is his (as it ends: what comes later comes late)
                if !ended { count(&match p.q.state { State::Over => "over".to_string(), State::Limit => format!("limit {}", p.q.why), _ => format!("stopped {}", p.q.why) }); }
                if p.q.state == State::Over && !ended { for b in &p.q.own { assert!(p.q.owed(b).is_none(), "seed {seed}: {b} has not read what he asked for"); assert!(!p.q.behind(b) || p.q.closed.contains(b), "seed {seed}: the last word is not of {b}"); } }
                ended = true;
                // no ask is lost: read, or on the card
                if p.q.why != BY_OWNER { for b in &p.m { assert!(p.q.unread(b).is_empty(), "seed {seed}: an ask to {b} is lost"); } }
                // nor a word of the owner: each bot it was to was given it, or will be — it stands on the card, or its late turn waits for its place
                for (row, to) in &said { for b in to { assert!(heard.contains(&(b.clone(), *row)) || p.q.left.iter().any(|l| l.to == *b && l.row == *row && l.by == OWNER) || p.q.turns.iter().any(|t| t.bot == *b && t.is == Is::Late && t.msgs.contains(row)), "seed {seed}: a word to {b} is lost: {:?}", p.q); } }
                if matches!(p.q.state, State::Limit | State::Stopped) && !p.q.left.is_empty() && die(2) == 0 && more < 3 { more += 1; begun = 0; poor = false; ended = false; p.q.go_on(); count("went on"); continue }
                // (the late ones end when they end, and the words that waited behind them are given then)
                if let Some(i) = p.q.turns.iter().position(|t| t.is == Is::Late && t.begun) { count("late"); end(&mut p, i, &mut waits, &mut die); continue }
                assert!(p.q.turns.iter().all(|t| t.is == Is::Done), "seed {seed}: a turn is left");
                break
            }
        }
    }
}
