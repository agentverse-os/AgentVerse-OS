//! The scheme of a workflow and the rules of its run (circles, a bot as a step, starts by an event and by an address). Pure: the JSON of the scheme is read by the
//! caller (agents flows.rs `graph_of`), what stands around it — engines, sign-ins, bots, channels, the clock — is asked through `World`.
//!
//! **Circles.** An arrow with a number of rounds leads back (`Circle`); all the others (`Graph::arrows`) have no circle among them, and whoever goes through the
//! scheme goes along them. The steps between the two ends of a circle are its body, and so is a circle that lies inside, with all that stands on its way back: they
//! run once in every round. What stands behind a circle waits until it is over, and gets the last of it; a message ("Send") that hangs on a step of the body goes
//! in every round.

pub const STEPS_MAX: usize = 30;
pub const ARROWS_MAX: usize = 60;
pub const NAME_MAX: usize = 80;
pub const DIR_MAX: usize = 200;
pub const CRON_MAX: usize = 120;
pub const CONTAINS_MAX: usize = 200;
pub const MODEL_MAX: usize = 120;
pub const ACCOUNT_MAX: usize = 100;
pub const EFFORT_MAX: usize = 20;
pub const TASK_MAX: usize = 20_000;
pub const QUESTION_MAX: usize = 2_000;
pub const WORDS_MAX: usize = 20;
pub const WORD_MAX: usize = 200;
pub const TEXT_MAX: usize = 4_000;
/// The texts of the steps before an agent, all together.
pub const INPUT_MAX: usize = 32_000;
/// The rounds of a circle: so many at least and at most, and so many at first. (The copy of a run may have more: the owner has added some.)
pub const ROUNDS_MIN: u32 = 2;
pub const ROUNDS_MAX: u32 = 20;
pub const ROUNDS_FIRST: u32 = 5;
/// What holds all the circles of a run together: so many steps of agents and of bots, and so many ways back.
pub const RUN_STEPS_MAX: usize = 60;
/// The folder and the names a start looks for, the branch, the kind of an event of the core.
pub const NAMES_MAX: usize = 120;
pub const BRANCH_MAX: usize = 200;
pub const EVENT_MAX: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Exit { Any, Yes, No }
impl Exit {
    pub fn word(self) -> &'static str { match self { Self::Any => "", Self::Yes => "yes", Self::No => "no" } }
    pub fn of(w: &str) -> Option<Exit> { match w { "" => Some(Self::Any), "yes" => Some(Self::Yes), "no" => Some(Self::No), _ => None } }
}
/// What a start by an event looks at: `on` — `commit`, `file`, `chat`, `trouble`, `feed` (`event` and `contains` are its kind and its words) —, and no oftener than once in `gap` minutes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Watch { pub on: String, pub event: String, pub contains: String, pub branch: String, pub folder: String, pub names: String, pub chat: String, pub gap: i64 }
/// The kinds of events this service looks for, and the pauses between two starts the owner may choose (min).
pub const WATCHED: [&str; 5] = ["commit", "file", "chat", "trouble", "feed"];
pub const GAPS: [i64; 3] = [1, 10, 60];
pub const GAP_FIRST: i64 = 10;
/// The words the owner chose stay words (`how`, `on`, `by`, `to`, `mode`, `chat` of a bot, `then` of a circle): one this service does not know is the problem `newer`, never a default.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Start { how: String, cron: String, watch: Watch },
    Agent { engine: String, model: String, effort: String, account: String, mode: String, task: String },
    /// `chat` — where he answers: `own`, one chat for all the runs of this workflow, or `main`
    Bot { bot: String, chat: String, task: String },
    Condition { by: String, question: String, words: Vec<String>, has: bool },
    Ask { question: String },
    Send { to: String, channel: String, text: String, with_answer: bool },
    Newer(String),
}
#[derive(Debug, Clone, PartialEq)]
pub struct Step { pub id: String, pub name: String, pub kind: Kind }
impl Kind { /// Whether it says something of its own: its answer goes to the steps behind it, and a condition can put its question to it.
    pub fn speaks(&self) -> bool { matches!(self, Kind::Agent { .. } | Kind::Bot { .. }) } }
/// Steps by their place in `Graph::steps`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Arrow { pub from: usize, pub to: usize, pub exit: Exit }
/// An arrow as the scheme names it: the ids of its two steps, the end it leaves by, and — one that leads back — the rounds and the word of what is done when they are used up.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line { pub from: String, pub to: String, pub exit: String, pub back: Option<(u32, String)> }
/// An arrow that leads back to a step before it, and the steps that run again by it. `max` — so many rounds in all; `then` — what is done behind the last one: `ask`, `stop`, `go`. `body` — the steps on the ways from `to` to `from`,
/// these two among them, and the circles inside (`Graph::rounds`); `all` — and the messages that hang on them.
#[derive(Debug, Clone, PartialEq)]
pub struct Circle { pub from: usize, pub to: usize, pub exit: Exit, pub max: u32, pub then: String, pub body: Vec<bool>, pub all: Vec<bool> }
/// The way that leads out of a circle when its rounds are used up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way { /// the other end of the one condition that has one
    Exit(usize, Exit), /// no condition decides: what stands behind the circle goes on
    On }
/// `circles` — the bigger ones first: of two that have a step in common one lies wholly inside the other.
#[derive(Debug, Clone, PartialEq)]
pub struct Graph { pub steps: Vec<Step>, pub arrows: Vec<Arrow>, pub circles: Vec<Circle> }

fn id_ok(s: &str) -> bool { (1..=24).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) }

impl Graph {
    /// A scheme some page could have drawn, or what is wrong with it, for the log.
    pub fn new(steps: Vec<Step>, lines: &[Line]) -> Result<Graph, &'static str> {
        if steps.len() > STEPS_MAX { return Err("too many steps") }
        if lines.len() > ARROWS_MAX { return Err("too many arrows") }
        if steps.iter().any(|s| !id_ok(&s.id)) { return Err("an id of a wrong shape") }
        let at = |id: &str| steps.iter().position(|s| s.id == id);
        if steps.iter().enumerate().any(|(i, s)| at(&s.id) != Some(i)) { return Err("an id twice") }
        if steps.iter().filter(|s| matches!(s.kind, Kind::Start { .. })).count() != 1 { return Err("not one start") }
        let (mut out, mut back): (Vec<Arrow>, Vec<(Arrow, u32, String)>) = Default::default();
        for l in lines {
            let (Some(from), Some(to)) = (at(&l.from), at(&l.to)) else { return Err("an arrow of a step that is not there") };
            let Some(exit) = Exit::of(&l.exit) else { return Err("an exit of no known word") };
            if from == to { return Err("an arrow to its own step") }
            if matches!(steps[to].kind, Kind::Start { .. }) { return Err("an arrow into the start") }
            if matches!(steps[from].kind, Kind::Send { .. }) { return Err("an arrow out of a send") }
            // (a kind of a later service may have exits of its own: its arrows are taken as they are)
            if !matches!(steps[from].kind, Kind::Newer(_)) && matches!(steps[from].kind, Kind::Condition { .. }) == (exit == Exit::Any) { return Err("an exit that does not fit its step") }
            let a = Arrow { from, to, exit };
            if out.contains(&a) || back.iter().any(|b| b.0 == a) { return Err("an arrow twice") }
            match &l.back { None => out.push(a), Some((max, then)) => { if *max < ROUNDS_MIN { return Err("a circle without a number") } back.push((a, *max, then.clone())) } }
        }
        let mut g = Graph { steps, arrows: out, circles: vec![] };
        if g.order().len() < g.steps.len() { return Err("a circle") }
        g.circles = g.rounds(back)?;
        // (a message on a step of a circle goes with it — not one on the way out, nor one that waits for somebody outside as well)
        let hangs = |g: &Graph, c: &Circle, i: usize| matches!(g.steps[i].kind, Kind::Send { .. }) && g.before(i).next().is_some() && g.before(i).all(|b| c.body[b.from] && !g.leads_out(c, b.from, b.exit));
        for k in 0..g.circles.len() { let all = (0..g.steps.len()).map(|i| g.circles[k].body[i] || hangs(&g, &g.circles[k], i)).collect(); g.circles[k].all = all; }
        if g.wait_for_each_other() { return Err("two circles that wait for each other") }
        Ok(g)
    }
    /// What stands behind a circle waits for its last step: whether some step waits for itself so — two circles, with a way from each of them into the other.
    fn wait_for_each_other(&self) -> bool {
        let waits: Vec<(usize, usize)> = self.arrows.iter().map(|a| (a.from, a.to)).chain(self.circles.iter().flat_map(|c| self.arrows.iter().filter(|a| c.all[a.from] && !c.all[a.to]).map(|a| (c.from, a.to)))).collect();
        let (mut left, mut gone): (Vec<usize>, Vec<usize>) = ((0..self.steps.len()).collect(), vec![]);
        loop {
            let (free, rest): (Vec<usize>, Vec<usize>) = left.iter().partition(|i| waits.iter().all(|(f, t)| t != *i || gone.contains(f)));
            if free.is_empty() { return !rest.is_empty() }
            gone.extend(free); left = rest;
        }
    }
    /// The circles these arrows back make, or why one of them cannot be. The ways from the first step of a circle to its last one are not all of it: where the tests do not pass, are repaired and run again, the repair stands on no
    /// way on — it only leads back —, and still it is done anew in every round of a circle around the tests. So a circle takes in every one that begins on its steps and does not end behind it, with all that stands on the ways
    /// there. (Behind it stands what its own last step leads to by the end it goes back by; the other answer of a condition is not behind, it is instead.) Of two that begin at one step the inner one is that which has nothing the
    /// other has not, else that which is left first: the way on goes out of it into the other.
    fn rounds(&self, back: Vec<(Arrow, u32, String)>) -> Result<Vec<Circle>, &'static str> {
        let down = |i: usize| self.along(i, |x, f| for n in self.after(x) { f(n.to) });
        let up = |i: usize| self.along(i, |x, f| for n in self.before(x) { f(n.from) });
        let join = |a: &mut Vec<bool>, b: &[bool]| for (a, b) in a.iter_mut().zip(b) { *a |= b; };
        let size = |l: &[bool]| l.iter().filter(|b| **b).count();
        let less = |a: &[bool], b: &[bool]| a != b && a.iter().zip(b).all(|(a, b)| !a || *b);
        let mut l: Vec<Circle> = Vec::new();
        for (a, max, then) in back {
            let body: Vec<bool> = down(a.to).into_iter().zip(up(a.from)).map(|(d, u)| d && u).collect();
            if !body[a.from] || a.from == a.to { return Err("an arrow back to a step that does not stand before it") }
            if l.iter().any(|c| (c.from, c.exit) == (a.from, a.exit)) { return Err("two ways back by one end") }
            l.push(Circle { from: a.from, to: a.to, exit: a.exit, max, then, all: vec![], body });
        }
        // what stands behind each, and what it takes in of those that begin later on its way
        let on: Vec<Vec<bool>> = l.iter().map(|c| { let mut on = vec![false; self.steps.len()]; for a in self.after(c.from).filter(|a| a.exit == c.exit) { join(&mut on, &down(a.to)); } on }).collect();
        let own: Vec<Vec<bool>> = l.iter().zip(&on).map(|(c, on)| {
            let (first, mut body) = (down(c.to), c.body.clone());
            while let Some(m) = l.iter().find(|m| m.to != c.to && body[m.to] && !body[m.from] && !on[m.from]) { let last = up(m.from); for (i, b) in body.iter_mut().enumerate() { *b |= first[i] && last[i]; } }
            body
        }).collect();
        // how far one goes along it before all that begin there are left: by a way on, or by an answer nothing follows. (A message beside a step is no way)
        let left: Vec<Vec<bool>> = l.iter().map(|c| {
            let mut here = vec![false; self.steps.len()]; for (x, own) in l.iter().zip(&own) { if x.to == c.to { join(&mut here, own); } }
            let ends = |i: usize| match &self.steps[i].kind {
                Kind::Condition { .. } => self.after(i).any(|a| !here[a.to]) || [Exit::Yes, Exit::No].iter().any(|e| !self.after(i).any(|a| a.exit == *e) && !l.iter().any(|x| (x.from, x.exit) == (i, *e))),
                _ => self.after(i).any(|a| !here[a.to] && !matches!(self.steps[a.to].kind, Kind::Send { .. })),
            };
            let out: Vec<usize> = (0..self.steps.len()).filter(|i| here[*i] && ends(*i)).collect();
            (0..self.steps.len()).map(|i| c.body[i] && { let d = down(i); out.iter().any(|o| d[*o]) }).collect()
        }).collect();
        let before = |x: usize, y: usize| l[x].to == l[y].to && (less(&own[x], &own[y]) || !less(&own[y], &own[x]) && less(&left[x], &left[y]));
        let (mut rest, mut out): (Vec<usize>, Vec<Circle>) = ((0..l.len()).collect(), vec![]);
        while let Some(x) = rest.iter().copied().min_by_key(|x| (rest.iter().any(|y| before(*y, *x)), size(&own[*x]), l[*x].from, l[*x].exit)) {
            rest.retain(|y| *y != x);
            let mut body = own[x].clone(); for c in out.iter().filter(|c| c.to == l[x].to && !on[x][c.from]) { join(&mut body, &c.body); }
            for c in &out { let both = body.iter().zip(&c.body).any(|(a, b)| *a && *b); if both && !less(&c.body, &body) && !less(&body, &c.body) { return Err("two circles that cross") } }
            out.push(Circle { body, ..l[x].clone() });
        }
        let order = self.order();
        out.sort_by_cached_key(|c| (std::cmp::Reverse(size(&c.body)), order.iter().position(|x| *x == c.to)));
        Ok(out)
    }
    /// The steps some way leads to from `i`, itself among them.
    fn along(&self, i: usize, next: impl Fn(usize, &mut dyn FnMut(usize))) -> Vec<bool> {
        let (mut seen, mut todo) = (vec![false; self.steps.len()], vec![i]);
        while let Some(x) = todo.pop() { if !std::mem::replace(&mut seen[x], true) { next(x, &mut |n| todo.push(n)); } }
        seen
    }
    /// Whether the end `e` of condition `i` of circle `c` leads out of it: to some step, and to none of its own — forward, or back.
    fn leads_out(&self, c: &Circle, i: usize, e: Exit) -> bool {
        let back = self.circles.iter().filter(|k| (k.from, k.exit) == (i, e)).map(|k| k.to);
        let mut to = self.after(i).filter(|a| a.exit == e).map(|a| a.to).chain(back).peekable();
        matches!(self.steps[i].kind, Kind::Condition { .. }) && to.peek().is_some() && to.all(|t| !c.body[t])
    }
    /// The one way that leads out of circle `k` when its rounds are used up; None — there is none, or there are several, and nobody has said which.
    pub fn way_out(&self, k: usize) -> Option<Way> {
        let c = &self.circles[k];
        let mut ends = (0..self.steps.len()).filter(|i| c.body[*i]).flat_map(|i| [Exit::Yes, Exit::No].map(|e| (i, e))).filter(|(i, e)| self.leads_out(c, *i, *e));
        match (ends.next(), ends.next()) {
            (Some((i, e)), None) => Some(Way::Exit(i, e)),
            (None, _) => self.arrows.iter().any(|a| c.body[a.from] && !c.all[a.to]).then_some(Way::On),
            _ => None,
        }
    }
    /// The circles step `i` runs in, the biggest first.
    pub fn rings(&self, i: usize) -> impl Iterator<Item = usize> + '_ { (0..self.circles.len()).filter(move |k| self.circles[*k].all[i]) }
    pub fn at(&self, id: &str) -> Option<usize> { self.steps.iter().position(|s| s.id == id) }
    pub fn start(&self) -> usize { self.steps.iter().position(|s| matches!(s.kind, Kind::Start { .. })).unwrap_or(0) }
    pub fn before(&self, i: usize) -> impl Iterator<Item = &Arrow> { self.arrows.iter().filter(move |a| a.to == i) }
    pub fn after(&self, i: usize) -> impl Iterator<Item = &Arrow> { self.arrows.iter().filter(move |a| a.from == i) }
    /// The order the steps run in when they run one after another: a way is followed to its end before the next one, "yes" before "no", the
    /// others as their arrows stand in the list — as the pages draw them; a step after everything before it; then the loose ones. Shorter than
    /// the scheme — a circle.
    pub fn order(&self) -> Vec<usize> {
        let mut left: Vec<usize> = (0..self.steps.len()).map(|i| self.before(i).count()).collect();
        let mut stack: Vec<usize> = (0..self.steps.len()).filter(|i| left[*i] == 0).collect();
        // (the start first, whatever its place)
        stack.sort_by_key(|i| (matches!(self.steps[*i].kind, Kind::Start { .. }), std::cmp::Reverse(*i)));
        let mut out = Vec::new();
        while let Some(i) = stack.pop() {
            out.push(i);
            let mut free: Vec<(Exit, usize)> = Vec::new();
            for a in self.after(i) { left[a.to] -= 1; if left[a.to] == 0 { free.push((a.exit, a.to)); } }
            free.sort_by_key(|f| f.0);
            stack.extend(free.into_iter().rev().map(|(_, t)| t));
        }
        out
    }
    /// The steps a way leads to from the start.
    pub fn reached(&self) -> Vec<bool> {
        let mut seen = vec![false; self.steps.len()];
        let mut todo = vec![self.start()];
        while let Some(i) = todo.pop() { if !std::mem::replace(&mut seen[i], true) { todo.extend(self.after(i).map(|a| a.to)); } }
        seen
    }
    /// The one agent or bot a condition can put its question to: the only step before it — none, where a circle comes back to it.
    pub fn asked_by(&self, cond: usize) -> Option<usize> { let mut i = self.before(cond); let a = i.next()?; (i.next().is_none() && self.steps[a.from].kind.speaks() && self.circles.iter().all(|c| c.to != cond)).then_some(a.from) }
    /// Whether some way brings step `i` a text to work on: an agent or a bot stands before it, or the start has brought one.
    pub fn fed(&self, i: usize) -> bool { let up = self.along(i, |x, f| for a in self.before(x) { f(a.from) }); (0..self.steps.len()).any(|x| x != i && up[x] && (self.steps[x].kind.speaks() || self.brings(x))) }
    /// Whether step `i` is a start that brings a text with it: what an address was sent, what an event was about.
    pub fn brings(&self, i: usize) -> bool { matches!(&self.steps[i].kind, Kind::Start { how, .. } if matches!(how.as_str(), "webhook" | "event")) }
    /// … somebody else's words: all but the troubles of the server, which are this platform's own.
    pub fn strange(&self) -> bool { let i = self.start(); self.brings(i) && !matches!(&self.steps[i].kind, Kind::Start { how, watch, .. } if how == "event" && watch.on == "trouble") }
    /// Whether what the start brings comes to step `i` as it is: with nobody between them who has read it and writes his own.
    pub fn straight(&self, i: usize) -> bool {
        let (mut seen, mut todo) = (vec![false; self.steps.len()], vec![i]);
        while let Some(x) = todo.pop() { for a in self.before(x) { if a.from == self.start() { return true } if !self.steps[a.from].kind.speaks() && !std::mem::replace(&mut seen[a.from], true) { todo.push(a.from); } } }
        false
    }
    /// The question at the end of the task of agent `i`: of the first condition that asks it.
    pub fn question_for(&self, i: usize) -> Option<(usize, &str)> {
        self.steps.iter().enumerate().find_map(|(c, s)| match &s.kind { Kind::Condition { by, question, .. } if by == "agent" && self.asked_by(c) == Some(i) => Some((c, question.as_str())), _ => None })
    }
}

/// A text of a scheme over its limit: the step, the field, the limit. A word that has none there — an engine, a channel, an event — is judged as a word, a problem
/// of the step at most; the whole scheme has a limit of its own.
pub fn too_long(g: &Graph) -> Option<(usize, &'static str, usize)> {
    let over = |t: &str, max: usize| t.chars().nth(max).is_some();
    for (i, s) in g.steps.iter().enumerate() {
        let mut fields: Vec<(&'static str, &str, usize)> = vec![("name", &s.name, NAME_MAX)];
        match &s.kind {
            Kind::Start { cron, watch: w, .. } => fields.extend([("cron", cron.as_str(), CRON_MAX), ("contains", &w.contains, CONTAINS_MAX), ("event", &w.event, EVENT_MAX), ("branch", &w.branch, BRANCH_MAX), ("folder", &w.folder, DIR_MAX), ("names", &w.names, NAMES_MAX)]),
            Kind::Agent { model, effort, account, task, .. } => fields.extend([("model", model.as_str(), MODEL_MAX), ("effort", effort, EFFORT_MAX), ("account", account, ACCOUNT_MAX), ("task", task, TASK_MAX)]),
            Kind::Bot { task, .. } => fields.push(("task", task, TASK_MAX)),
            Kind::Condition { question, words, .. } => { fields.push(("question", question, QUESTION_MAX)); if words.len() > WORDS_MAX { return Some((i, "words", WORDS_MAX)) } fields.extend(words.iter().map(|w| ("words", w.as_str(), WORD_MAX))); }
            Kind::Ask { question } => fields.push(("question", question, QUESTION_MAX)),
            Kind::Send { text, .. } => fields.push(("text", text, TEXT_MAX)),
            Kind::Newer(_) => {}
        }
        if let Some((f, _, max)) = fields.into_iter().find(|(_, t, max)| over(t, *max)) { return Some((i, f, max)) }
    }
    None
}

// ---- rights ----

/// What stands between a step and the workspace: the five words of the page (`wk.checks.*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checks { Asks, AutoMode, Sandbox, None, Cannot }
impl Checks { pub fn word(self) -> &'static str { match self { Self::Asks => "asks", Self::AutoMode => "auto_mode", Self::Sandbox => "sandbox", Self::None => "none", Self::Cannot => "cannot" } } }
/// The host's own table of rights: the engine, "ask" and "autonomous" — each the adapter's permission mode it starts in and what that means.
pub type Right = (Option<&'static str>, Checks);
pub const RIGHTS: [(&str, Right, Right); 6] = [
    ("claude", (Some("default"), Checks::Asks), (Some("auto"), Checks::AutoMode)),
    ("codex", (Some("default"), Checks::Sandbox), (Some("bypassPermissions"), Checks::None)),
    ("pi", (Some("default"), Checks::None), (Some("default"), Checks::None)),
    ("omp", (Some("default"), Checks::Asks), (Some("default"), Checks::Asks)),
    ("antigravity", (None, Checks::Cannot), (Some("auto"), Checks::None)),
    ("dsh", (Some("default"), Checks::Asks), (Some("default"), Checks::Asks)),
];
pub fn right(engine: &str, mode: &str) -> Option<Right> { let r = RIGHTS.iter().find(|r| r.0 == engine)?; match mode { "ask" => Some(r.1), "auto" => Some(r.2), _ => None } }

// ---- problems ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holds { Start, Itself, No }
impl Holds { pub fn word(self) -> &'static str { match self { Self::Start => "start", Self::Itself => "self", Self::No => "" } } }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem { pub step: Option<usize>, pub code: &'static str, pub holds: Holds }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Login { Good, Dead, Unfit }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel { On, Off, Gone }
/// A bot as the service has him: `there` — in the workspace of the workflow; `asks` — his own rights ask before they act; `priced` — what he costs is seen whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotIs { pub there: bool, pub asks: bool, pub priced: bool }
/// What a scheme is judged against. A question answered None: not known — and what is not known is no problem.
pub struct World<'a> {
    pub workspace: bool,
    /// The ways of starting this service carries out.
    pub starts: &'a [&'a str],
    pub limited: bool,
    pub devices: bool,
    pub installed: &'a dyn Fn(&str) -> Option<bool>,
    pub login: &'a dyn Fn(&str, &str) -> Option<Login>,
    pub channel: &'a dyn Fn(&str) -> Option<Channel>,
    pub priced: &'a dyn Fn(&str, &str) -> bool,
    pub bot: &'a dyn Fn(&str) -> Option<BotIs>,
    /// a chat of the workspace a start waits for: false — it is there no more
    pub chat: &'a dyn Fn(&str) -> Option<bool>,
}

/// What stands in the way of a scheme: of the workflow first, then in the order the steps run, then the loose steps.
pub fn problems(g: &Graph, w: &World) -> Vec<Problem> {
    let mut out: Vec<Problem> = Vec::new();
    if !w.workspace { out.push(Problem { step: None, code: "workspace_gone", holds: Holds::Start }); }
    let reached = g.reached();
    let mut order = g.order();
    order.sort_by_key(|i| !reached[*i]);
    let mut asked: Vec<usize> = Vec::new();
    // (whose question an agent gets is said by the order of `steps`, as `question_for` finds it)
    let first = |c: usize, a: usize| g.question_for(a).map(|(f, _)| f) == Some(c);
    for i in order {
        let mut say = |code: &'static str, holds: Holds| out.push(Problem { step: Some(i), code, holds });
        if !reached[i] { say("unreached", Holds::Start); continue }
        match &g.steps[i].kind {
            Kind::Start { how, cron, watch } => {
                if g.after(i).next().is_none() { say("empty", Holds::Start); }
                if !w.starts.contains(&how.as_str()) { say("newer", Holds::Itself); }
                if how == "schedule" { match crate::cron::Cron::parse(cron) { None => say("schedule", Holds::Itself), Some(c) if !c.fires_ever() => say("never", Holds::Itself), _ => {} } }
                if how == "event" {
                    if watch.on.is_empty() { say("event", Holds::Itself); } else if !WATCHED.contains(&watch.on.as_str()) || !GAPS.contains(&watch.gap) { say("newer", Holds::Itself); }
                    if watch.on == "chat" && !watch.chat.is_empty() && (w.chat)(&watch.chat) == Some(false) { say("chat_gone", Holds::Itself); }
                }
            }
            Kind::Agent { engine, model, account, mode, task, .. } => {
                if task.trim().is_empty() { say("task", Holds::Start); }
                match right(engine, mode) {
                    None if RIGHTS.iter().any(|r| r.0 == engine) => say("newer", Holds::Start),
                    None => { say("engine", Holds::Start); continue }
                    Some((None, _)) => say("cannot_ask", Holds::Start),
                    // (somebody else's words would run with nothing between them and the workspace)
                    Some((_, Checks::None)) if g.strange() => say("unchecked", Holds::Itself),
                    Some(_) => {}
                }
                if (w.installed)(engine) == Some(false) { say("engine_missing", Holds::Start); }
                if !account.is_empty() && account != "gate" { match (w.login)(engine, account) { Some(Login::Unfit) => say("account", Holds::Start), Some(Login::Dead) => say("login", Holds::No), _ => {} } }
                if w.limited && !(w.priced)(engine, model) { say("price", Holds::No); }
            }
            Kind::Bot { bot, chat, task } => {
                if bot.is_empty() { say("bot", Holds::Start); }
                if task.trim().is_empty() { say("task", Holds::Start); }
                if !matches!(chat.as_str(), "own" | "main") { say("newer", Holds::Start); }
                match (w.bot)(bot) {
                    _ if bot.is_empty() => {}
                    Some(b) if !b.there => say("bot_gone", Holds::Start),
                    Some(b) => { if !b.asks && g.strange() && g.straight(i) { say("unchecked", Holds::Itself); } if w.limited && !b.priced { say("price", Holds::No); } }
                    None => {}
                }
            }
            Kind::Condition { by, question, words, .. } => match by.as_str() {
                "agent" => {
                    if question.trim().is_empty() { say("question", Holds::Start); }
                    match g.asked_by(i) { None => say("no_agent", Holds::Start), Some(a) => { if !first(i, a) { say("agent_taken", Holds::Start); } asked.push(a); } }
                }
                "words" => {
                    if words.iter().all(|w| w.trim().is_empty()) { say("words", Holds::Start); }
                    if !g.fed(i) { say("nothing", Holds::Start); }
                }
                _ => say("newer", Holds::Start),
            },
            Kind::Ask { .. } => {}
            Kind::Send { to, channel, text, .. } => {
                if text.trim().is_empty() && !g.fed(i) { say("nothing", Holds::Start); }
                match to.as_str() {
                    "phone" => if !w.devices { say("no_device", Holds::No) },
                    "channel" if channel.is_empty() => say("channel", Holds::Start),
                    "channel" => match (w.channel)(channel) { Some(Channel::Gone) => say("channel_gone", Holds::Start), Some(Channel::Off) => say("channel_off", Holds::No), _ => {} },
                    _ => say("newer", Holds::Start),
                }
            }
            Kind::Newer(_) => say("newer", Holds::Start),
        }
        // the circle this step sends back
        for (k, c) in g.circles.iter().enumerate().filter(|(_, c)| c.from == i) {
            match c.then.as_str() { "ask" | "stop" => {} "go" => if g.way_out(k).is_none() { say("no_way", Holds::Start) }, _ => say("newer", Holds::Start) }
            // (nobody in it says anything new: every round would be the one before)
            if !(0..g.steps.len()).any(|x| c.body[x] && matches!(g.steps[x].kind, Kind::Agent { .. } | Kind::Bot { .. } | Kind::Ask { .. } | Kind::Newer(_))) { say("idle", Holds::Start); }
        }
    }
    out
}

// ---- the run ----

/// Where a step of a run stands, as the rules see its newest try. `No` — not begun, or its question taken back by "Send
/// back…".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At { No, Going, Held, Skipped, Done(Exit) }
/// What follows; `Back` — the rounds go on: circle `k` begins its next one at its first step, unless they are used up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Do { Begin(usize), Skip(usize), Back(usize) }
/// Where a run stands: every step as it stands in the round its circles are in now — one that has not had its turn in it yet is `No`, whatever became of it in the rounds before —; and by circle its round, 1 at first, and whether
/// the run goes on out of it though it would have gone back: its rounds are used up. `given` — the steps that pass on what was written down with them, not what comes to them along the arrows (`writers`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Walk { pub at: Vec<At>, pub round: Vec<u32>, pub out: Vec<bool>, pub given: Vec<bool> }
impl Walk { /// … at the beginning
    pub fn new(g: &Graph) -> Walk { Walk { at: vec![At::No; g.steps.len()], round: vec![1; g.circles.len()], out: vec![false; g.circles.len()], given: vec![false; g.steps.len()] } }
    /// Whether step `i` was begun by an arrow back: the first one of a circle that is past its first round.
    pub fn came_back(&self, g: &Graph, i: usize) -> bool { g.circles.iter().zip(&self.round).any(|(c, n)| c.to == i && *n > 1) }
}

/// Whether the way `e` step `i` leaves by is the one it took.
fn took(w: &Walk, i: usize, e: Exit) -> bool { matches!(w.at[i], At::Done(x) if e == Exit::Any || e == x) }
/// Whether an arrow is open: its step is done and took this way — and says something in this round: what stands outside a circle has said it before the first one, and begins no other.
fn open(g: &Graph, w: &Walk, a: &Arrow) -> bool { took(w, a.from, a.exit) && !g.circles.iter().zip(&w.round).any(|(c, n)| *n > 1 && c.all[a.to] && !c.all[a.from]) }
/// Whether circle `m` lies inside circle `k`. (The bigger ones stand first, and two that have a step in common are never of one size.)
fn inside(g: &Graph, m: usize, k: usize) -> bool { m > k && g.circles[k].body[g.circles[m].to] }
/// Whether circle `k` is over: its last step has gone another way or was left out, or its rounds are used up and the run goes on — and so is every circle inside it: one that goes back brings the last step of this one round again.
pub fn over(g: &Graph, w: &Walk, k: usize) -> bool {
    let c = &g.circles[k];
    (w.at[c.from] == At::Skipped || matches!(w.at[c.from], At::Done(_)) && (w.out[k] || !took(w, c.from, c.exit))) && (k + 1..g.circles.len()).all(|m| !inside(g, m, k) || over(g, w, m))
}
/// Whether nothing more is to come along an arrow: its step has ended, and so has every circle the arrow leaves.
fn settled(g: &Graph, w: &Walk, a: &Arrow) -> bool { matches!(w.at[a.from], At::Done(_) | At::Skipped) && (0..g.circles.len()).all(|k| !g.circles[k].all[a.from] || g.circles[k].all[a.to] || over(g, w, k)) }
/// A step whose turn it is or is not: None — something before it has not ended (or stands, failed); Some(false) — no way led here.
pub fn ready(g: &Graph, w: &Walk, i: usize) -> Option<bool> {
    let mut any = w.came_back(g, i);
    for a in g.before(i) { if !settled(g, w, a) { return None } any |= open(g, w, a); }
    Some(any)
}
/// Whether circle `k` goes back now: its last step has taken that way, the circles inside it are over, and nothing of its round is under way or still to begin.
fn goes_back(g: &Graph, w: &Walk, k: usize) -> bool {
    let c = &g.circles[k];
    took(w, c.from, c.exit) && !w.out[k] && (0..g.steps.len()).all(|i| !c.all[i] || !matches!(w.at[i], At::No | At::Going))
        && (0..g.circles.len()).all(|m| !inside(g, m, k) || over(g, w, m))
}
/// What follows from where the steps stand now: called again after what it says is done, until it says nothing. A step no way leads to from
/// the start is never begun.
pub fn next(g: &Graph, w: &Walk) -> Vec<Do> {
    let start = g.start();
    let mut out: Vec<Do> = g.order().into_iter().filter(|i| *i != start && w.at[*i] == At::No && g.before(*i).next().is_some()).filter_map(|i| Some(if ready(g, w, i)? { Do::Begin(i) } else { Do::Skip(i) })).collect();
    // (one after another: the round of an outer circle begins those of the inner ones anew)
    out.extend((0..g.circles.len()).rev().find(|k| goes_back(g, w, *k)).map(Do::Back));
    out
}
/// Whose texts come into step `i`, in the order of the scheme, each once: a condition and an asking step write nothing and pass on what they
/// got; the start writes what it was started with. `Given` — the texts written down with that step, which had them by an arrow back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Text { Of(usize), Given(usize) }
pub fn writers(g: &Graph, w: &Walk, i: usize) -> Vec<Text> {
    let (mut seen, mut todo, mut out) = (vec![false; g.steps.len()], vec![i], Vec::new());
    while let Some(x) = todo.pop() {
        for a in g.before(x).filter(|a| open(g, w, a)) {
            if std::mem::replace(&mut seen[a.from], true) { continue }
            if g.steps[a.from].kind.speaks() || matches!(g.steps[a.from].kind, Kind::Start { .. }) { out.push(Text::Of(a.from)) } else if w.given[a.from] { out.push(Text::Given(a.from)) } else { todo.push(a.from) }
        }
    }
    out.sort_by_key(|t| match t { Text::Of(i) | Text::Given(i) => *i });
    out
}
/// What comes back to the first step of circle `k` for its next round: what its last step has said, or has passed on.
pub fn brought(g: &Graph, w: &Walk, k: usize) -> Vec<Text> { let f = g.circles[k].from; if g.steps[f].kind.speaks() { vec![Text::Of(f)] } else if w.given[f] { vec![Text::Given(f)] } else { writers(g, w, f) } }
/// How many steps of agents and bots one round of circle `k` takes, the circles inside it walked once.
pub fn works(g: &Graph, k: usize) -> usize { (0..g.steps.len()).filter(|i| g.circles[k].body[*i] && g.steps[*i].kind.speaks()).count() }
/// Whether circle `k` of a run may begin another round: None — it may; else what holds it, with how much there was of it. `steps` — the steps of agents and bots begun so far, `backs` — the ways back taken, `more` — what the owner has
/// added to `RUN_STEPS_MAX`. (A round begins only when all of it fits, and what is still to come behind it: no run takes more steps than that.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Used { /// so many rounds, all there are
    Rounds(u32), /// all circles of the run together: so many steps
    Steps(usize) }
pub fn used_up(g: &Graph, w: &Walk, k: usize, steps: usize, backs: usize, more: usize) -> Option<Used> {
    if w.round[k] >= g.circles[k].max { return Some(Used::Rounds(w.round[k])) }
    let ahead = (0..g.steps.len()).filter(|i| w.at[*i] == At::No && !g.circles[k].body[*i] && g.steps[*i].kind.speaks()).count();
    (steps + works(g, k) + ahead > RUN_STEPS_MAX + more || backs >= RUN_STEPS_MAX + more).then_some(Used::Steps(steps))
}

/// The states of a step and of a run, as the wire names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State { Queued, Working, Waiting, Paused, Done, Failed, Stopped, Skipped }
/// One step of an open run for `run_state`: its place, its state, since when, when it goes on.
pub type Stand = (usize, State, i64, Option<i64>);
/// The state of an open run and the step that decides it.
pub fn run_state(g: &Graph, steps: &[Stand]) -> (State, Option<usize>) {
    let of = |s: State| steps.iter().filter(move |x| x.1 == s);
    let place = |i: usize| g.order().iter().position(|x| *x == i).unwrap_or(usize::MAX);
    if let Some(s) = of(State::Waiting).min_by_key(|s| (s.2, place(s.0))) { return (State::Waiting, Some(s.0)) }
    if let Some(s) = of(State::Working).min_by_key(|s| (s.2, place(s.0))).or_else(|| of(State::Queued).min_by_key(|s| place(s.0))) { return (State::Working, Some(s.0)) }
    if let Some(s) = of(State::Paused).min_by_key(|s| (s.3.is_none(), s.3, s.2, place(s.0))) { return (State::Paused, Some(s.0)) }
    if let Some(s) = steps.iter().filter(|x| matches!(x.1, State::Failed | State::Stopped)).min_by_key(|s| (s.2, place(s.0))) { return (State::Failed, Some(s.0)) }
    (State::Done, None)
}

// ---- texts ----

/// The last line of an agent's answer, when it is the service's: `ANSWER: yes|no`, `STEP FAILED: <why>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Last { Nothing, Answer(Exit), Unclear, Failed(String) }
/// The answer without the service's last line, and what that line says. The last line that has anything in it, without the marks of
/// Markdown around it; upper and lower case alike. (A model may copy the line every message to it ends with, `(run 14, step s5, try 2)`: it
/// says nothing.)
pub fn last_line(text: &str) -> (String, Last) {
    let copied = |l: &str| l.starts_with("(run ") && l.ends_with(')') && l.contains(", step ") && l.contains(", try ");
    let bare = |l: &str| l.trim_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '_' | '#' | '>' | '-' | '"' | '«' | '»')).to_string();
    let lines: Vec<&str> = text.lines().collect();
    let Some(at) = lines.iter().rposition(|l| !bare(l).is_empty() && !copied(l.trim())) else { return (String::new(), Last::Nothing) };
    let line = bare(lines[at]);
    let after = |mark: &str| line.get(..mark.len()).filter(|h| h.eq_ignore_ascii_case(mark)).map(|_| line[mark.len()..].to_string());
    let last = if let Some(a) = after("ANSWER:") {
        match a.trim_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '_' | '.' | '!')).to_lowercase().as_str() { "yes" | "да" => Last::Answer(Exit::Yes), "no" | "нет" => Last::Answer(Exit::No), _ => Last::Unclear }
    } else if after("STEP FAILED:").is_some() {
        // (the reason as it was written; only the marks the line itself stands in go: `**STEP FAILED: no key**`)
        let raw = lines[at].trim();
        let marks: String = raw.chars().take_while(|c| matches!(c, '*' | '`' | '_')).collect();
        let why = raw[raw.to_ascii_lowercase().find("step failed:").map(|p| p + "step failed:".len()).unwrap_or(0)..].trim();
        Last::Failed(why.strip_suffix(&marks.chars().rev().collect::<String>()).unwrap_or(why).trim().to_string())
    } else { return (lines[..=at].join("\n").trim().to_string(), Last::Nothing) };
    (lines[..at].join("\n").trim().to_string(), last)
}
/// The way of an exact check: `has` — "yes" when at least one phrase is there; not `has` — "yes" when none
/// is.
pub fn way_of_words(words: &[String], has: bool, texts: &[&str]) -> Exit {
    let texts: Vec<String> = texts.iter().map(|t| t.to_lowercase()).collect();
    let found = words.iter().map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).any(|w| texts.iter().any(|t| t.contains(&w)));
    if found == has { Exit::Yes } else { Exit::No }
}
/// Whether a file of this name is one of those a start waits for: `*` — any letters, `?` — one; upper and lower case alike; no pattern — every name. (Names that begin with a dot are taken when the pattern begins with one: a
/// program that lays a file down piece by piece often keeps it under such a name until it is whole.)
pub fn named(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.trim().to_lowercase().chars().collect(), name.to_lowercase().chars().collect());
    if n.first() == Some(&'.') && p.first() != Some(&'.') { return false }
    if p.is_empty() { return true }
    // (where the last `*` stands, and how far it has reached: one is enough to go back to)
    let (mut i, mut k, mut star) = (0, 0, None);
    while k < n.len() {
        if i < p.len() && p[i] == '*' { star = Some((i, k)); i += 1; } else if i < p.len() && (p[i] == '?' || p[i] == n[k]) { i += 1; k += 1; } else if let Some((s, t)) = star { star = Some((s, t + 1)); i = s + 1; k = t + 1; } else { return false }
    }
    p[i..].iter().all(|c| *c == '*')
}
/// Fair shares of `max` characters: a short text goes whole, what it leaves over goes to the longer ones.
pub fn shares(lens: &[usize], max: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..lens.len()).collect();
    order.sort_by_key(|i| lens[*i]);
    let (mut out, mut left) = (vec![0; lens.len()], max);
    for (k, i) in order.iter().enumerate() { let share = left / (lens.len() - k); out[*i] = lens[*i].min(share); left -= out[*i]; }
    out
}

// ---- money ----

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Money { pub day: bool, pub spent: f64, pub limit: f64, pub add: f64 }
/// Whether a run may spend on: None — it may. `run`, `day` — what it and today's runs have spent; a limit of 0 is none; `more` — what the
/// owner added to this run. `add` — the limit that holds, as many times as it takes to go on by both.
pub fn money(run: f64, day: f64, limit_run: f64, limit_day: f64, more: f64) -> Option<Money> {
    let held = |spent: f64, limit: f64| limit > 0.0 && spent >= limit + more;
    let (is_day, spent, own) = if held(run, limit_run) { (false, run, limit_run) } else if held(day, limit_day) { (true, day, limit_day) } else { return None };
    let mut times = 1.0;
    let goes = |m: f64| [(run, limit_run), (day, limit_day)].iter().all(|(s, l)| *l <= 0.0 || *s < l + more + m);
    while !goes(times * own) && times < 1e6 { times += 1.0; }
    Some(Money { day: is_day, spent, limit: own + more, add: times * own })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str) -> Step { Step { id: id.into(), name: String::new(), kind: Kind::Agent { engine: "claude".into(), model: String::new(), effort: String::new(), account: String::new(), mode: "ask".into(), task: "do".into() } } }
    fn bot(id: &str) -> Step { Step { id: id.into(), name: String::new(), kind: Kind::Bot { bot: "b1".into(), chat: "own".into(), task: "do".into() } } }
    fn start() -> Step { Step { id: "s".into(), name: String::new(), kind: Kind::Start { how: "manual".into(), cron: String::new(), watch: Watch::default() } } }
    fn cond(id: &str, by: &str) -> Step { Step { id: id.into(), name: String::new(), kind: Kind::Condition { by: by.into(), question: "ok?".into(), words: vec!["ok".into()], has: true } } }
    fn ask(id: &str) -> Step { Step { id: id.into(), name: String::new(), kind: Kind::Ask { question: String::new() } } }
    fn send(id: &str) -> Step { Step { id: id.into(), name: String::new(), kind: Kind::Send { to: "phone".into(), channel: String::new(), text: String::new(), with_answer: true } } }
    fn line(a: &str, b: &str, c: &str) -> Line { Line { from: a.into(), to: b.into(), exit: c.into(), back: None } }
    fn g(steps: Vec<Step>, arrows: &[(&str, &str, &str)]) -> Result<Graph, &'static str> { round(steps, arrows, &[]) }
    /// … with arrows back: the rounds, and what is done behind them.
    fn round(steps: Vec<Step>, arrows: &[(&str, &str, &str)], back: &[(&str, &str, &str, u32, &str)]) -> Result<Graph, &'static str> {
        Graph::new(steps, &arrows.iter().map(|(a, b, c)| line(a, b, c)).chain(back.iter().map(|(a, b, c, max, then)| Line { back: Some((*max, then.to_string())), ..line(a, b, c) })).collect::<Vec<_>>())
    }
    fn walk(g: &Graph, at: &[At]) -> Walk { Walk { at: at.to_vec(), ..Walk::new(g) } }
    fn follows(g: &Graph, at: &[At]) -> Vec<Do> { next(g, &walk(g, at)) }
    fn texts(g: &Graph, at: &[At], i: usize) -> Vec<Text> { writers(g, &walk(g, at), i) }
    impl Walk {
        /// Circle `k` begins its next round — the service finds this in its rows (agents flowrun.rs `walk_of`).
        fn back(&mut self, g: &Graph, k: usize) {
            self.round[k] += 1;
            for i in 0..g.steps.len() { if g.circles[k].all[i] { (self.at[i], self.given[i]) = (At::No, false); } }
            for m in 0..g.circles.len() { if m == k || g.circles[m].body.iter().zip(&g.circles[k].body).all(|(m, k)| !m || *k) { self.out[m] = false; if m != k { self.round[m] = 1; } } }
            (self.at[g.circles[k].to], self.given[g.circles[k].to]) = (At::Going, true);
        }
        /// … or the run goes on out of it.
        fn go(&mut self, g: &Graph, k: usize) { self.out[k] = true; if let Some(Way::Exit(c, e)) = g.way_out(k) { (self.at[c], self.given[c]) = (At::Done(e), true); } }
    }
    fn world(f: impl FnOnce(&World) -> Vec<Problem>) -> Vec<Problem> { f(&World { workspace: true, starts: &["manual", "schedule", "webhook", "event"], limited: false, devices: true, installed: &|_| None, login: &|_, _| None, channel: &|_| None, priced: &|_, _| true, bot: &|_| None, chat: &|_| None }) }

    #[test]
    fn what_no_page_draws_is_refused() {
        assert!(g(vec![start(), agent("a")], &[("s", "a", "")]).is_ok());
        for (steps, arrows) in [
            (vec![agent("a")], vec![]), (vec![start(), start()], vec![]), (vec![start(), agent("a"), agent("a")], vec![]), (vec![start(), agent("a b")], vec![]),
            (vec![start(), agent("a")], vec![("s", "x", "")]), (vec![start(), agent("a")], vec![("a", "a", "")]), (vec![start(), agent("a")], vec![("a", "s", "")]), (vec![start(), send("a"), agent("b")], vec![("a", "b", "")]),
            (vec![start(), agent("a")], vec![("s", "a", ""), ("s", "a", "")]), (vec![start(), agent("a")], vec![("s", "a", "yes")]), (vec![start(), cond("a", "words"), agent("b")], vec![("a", "b", "")]),
            (vec![start(), agent("a"), agent("b")], vec![("s", "a", ""), ("a", "b", ""), ("b", "a", "")]), (vec![start(), agent("a")], vec![("s", "a", "maybe")]),
        ] { assert!(g(steps.clone(), &arrows).is_err(), "{arrows:?}"); }
        assert!(g((0..31).map(|i| if i == 0 { start() } else { agent(&format!("a{i}")) }).collect(), &[]).is_err());
        assert!(g(vec![start(), cond("c", "words"), agent("a")], &[("s", "c", ""), ("c", "a", "yes"), ("c", "a", "no")]).is_ok(), "“yes” and “no” may lead to one step");
    }

    /// An example of a scheme, and its run.
    #[test]
    fn the_scheme_of_the_wire_runs_as_it_says() {
        let g = g(vec![start(), agent("s2"), cond("s3", "agent"), send("s4"), agent("s5"), ask("s6"), agent("s7")], &[("s", "s2", ""), ("s2", "s3", ""), ("s3", "s4", "yes"), ("s3", "s5", "no"), ("s5", "s6", ""), ("s6", "s7", "")]).unwrap();
        assert_eq!(g.order(), [0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(g.question_for(1), Some((2, "ok?")));
        let mut at = vec![At::No; 7]; at[0] = At::Done(Exit::Any);
        assert_eq!(follows(&g, &at), [Do::Begin(1)]);
        at[1] = At::Going; assert_eq!(follows(&g, &at), []);
        at[1] = At::Done(Exit::Any); assert_eq!(follows(&g, &at), [Do::Begin(2)]);
        at[2] = At::Done(Exit::No); assert_eq!(follows(&g, &at), [Do::Skip(3), Do::Begin(4)]);
        at[3] = At::Skipped; at[4] = At::Done(Exit::Any); at[5] = At::Going;
        assert_eq!(texts(&g, &at, 5), [Text::Of(4)]);
        // "Send back…"
        at[5] = At::No; at[4] = At::Going; assert_eq!(follows(&g, &at), []);
        at[4] = At::Done(Exit::Any); assert_eq!(follows(&g, &at), [Do::Begin(5)]);
        at[5] = At::Done(Exit::Any); assert_eq!(follows(&g, &at), [Do::Begin(6)]);
        assert_eq!(texts(&g, &at, 6), [Text::Of(4)], "an asking step passes on what it got");
        at[6] = At::Held; assert_eq!(follows(&g, &at), []);
        let st = |v: &[Stand]| run_state(&g, v);
        assert_eq!(st(&[(1, State::Working, 5, None), (5, State::Waiting, 9, None)]), (State::Waiting, Some(5)), "a run waits before it works");
        assert_eq!(st(&[(1, State::Paused, 5, Some(50)), (4, State::Queued, 9, None)]), (State::Working, Some(4)));
        assert_eq!(st(&[(1, State::Paused, 5, None), (4, State::Paused, 9, Some(70))]), (State::Paused, Some(4)));
        assert_eq!(st(&[(1, State::Done, 5, None), (4, State::Stopped, 9, None), (6, State::Failed, 7, None)]), (State::Failed, Some(6)));
        assert_eq!(st(&[(1, State::Done, 5, None), (4, State::Skipped, 9, None)]), (State::Done, None));
    }

    /// Two ways that meet: the step waits for both, begins when one is open, is skipped when none is; a failed one holds what is behind it.
    #[test]
    fn ways_meet_are_skipped_and_held() {
        let g = g(vec![start(), agent("a"), agent("b"), agent("j")], &[("s", "a", ""), ("s", "b", ""), ("a", "j", ""), ("b", "j", "")]).unwrap();
        let d = At::Done(Exit::Any);
        assert_eq!(follows(&g, &[d, d, At::Going, At::No]), []);
        assert_eq!(follows(&g, &[d, d, At::Held, At::No]), []);
        assert_eq!(follows(&g, &[d, d, At::Skipped, At::No]), [Do::Begin(3)]);
        assert_eq!(follows(&g, &[d, At::Skipped, At::Skipped, At::No]), [Do::Skip(3)]);
        assert_eq!(texts(&g, &[d, d, d, At::No], 3), [Text::Of(1), Text::Of(2)]);
    }

    /// One after another: a way to its end, then the next one as the arrows stand in the list; "yes" before "no" wherever they stand; where ways meet, after both.
    #[test]
    fn the_ways_run_as_the_page_draws_them() {
        let ids = |g: Result<Graph, &'static str>| { let g = g.unwrap(); g.order().iter().map(|i| g.steps[*i].id.clone()).collect::<Vec<_>>().join(" ") };
        assert_eq!(ids(g(vec![start(), agent("a"), agent("b"), agent("c"), agent("j")], &[("s", "b", ""), ("s", "a", ""), ("b", "c", ""), ("c", "j", ""), ("a", "j", "")])), "s b c a j");
        assert_eq!(ids(g(vec![start(), cond("q", "words"), agent("a"), agent("b")], &[("s", "q", ""), ("q", "a", "no"), ("q", "b", "yes")])), "s q b a");
    }

    /// The circle the owner has seen: the tests, "All passed?", the repair and back; behind it a bot, and a report that hangs on the tests.
    fn tested(then: &str) -> Graph { round(vec![start(), agent("t"), cond("c", "agent"), agent("r"), bot("p"), send("m"), agent("o")], &[("s", "t", ""), ("t", "c", ""), ("c", "p", "yes"), ("c", "r", "no"), ("t", "m", ""), ("t", "o", "")], &[("r", "t", "", 3, then)]).unwrap() }

    /// An arrow back needs a number and a step that stands before it on its own way; two circles have nothing in common, or one lies wholly inside the other.
    #[test]
    fn a_circle_has_a_number_and_a_place_of_its_own() {
        let chain = || vec![start(), agent("a"), agent("b"), agent("c"), agent("d"), send("e")];
        let way = [("s", "a", ""), ("a", "b", ""), ("b", "c", ""), ("c", "d", ""), ("a", "e", "")];
        let is = |back: &[(&str, &str, &str, u32, &str)]| round(chain(), &way, back).map(|g| g.circles.iter().map(|c| format!("{}{}", g.steps[c.to].id, g.steps[c.from].id)).collect::<Vec<_>>().join(" "));
        assert_eq!([is(&[("c", "a", "", 5, "ask")]).unwrap(), is(&[("b", "a", "", 2, "ask"), ("d", "a", "", 2, "ask")]).unwrap(), is(&[("b", "a", "", 2, "ask"), ("d", "c", "", 20, "stop")]).unwrap()], ["ac", "ad ab", "ab cd"]);
        for (why, back) in [
            ("without a number", vec![("c", "a", "", 0, "ask")]), ("one round is none", vec![("c", "a", "", 1, "ask")]), ("to itself", vec![("c", "c", "", 5, "ask")]), ("into the start", vec![("c", "s", "", 5, "ask")]), ("out of a send", vec![("e", "a", "", 5, "ask")]),
            ("forward", vec![("a", "c", "", 5, "ask")]), ("an end it does not have", vec![("c", "a", "yes", 5, "ask")]), ("they cross", vec![("c", "a", "", 5, "ask"), ("d", "b", "", 5, "ask")]), ("two ways back by one end", vec![("d", "a", "", 5, "ask"), ("d", "b", "", 5, "ask")]), ("twice", vec![("d", "a", "", 5, "ask"), ("d", "a", "", 5, "ask")]),
        ] { assert!(is(&back).is_err(), "{why}"); }
        // … to a step on another way
        let two = |back: &[(&str, &str, &str, u32, &str)]| round(vec![start(), agent("a"), cond("q", "words"), agent("b"), agent("c")], &[("s", "a", ""), ("a", "q", ""), ("q", "b", "yes"), ("q", "c", "no")], back);
        assert!(two(&[("b", "c", "", 5, "ask")]).is_err() && two(&[("b", "a", "", 5, "ask"), ("c", "a", "", 5, "ask")]).is_ok() && two(&[("q", "a", "yes", 5, "ask"), ("q", "a", "no", 5, "ask")]).is_err() && two(&[("b", "a", "", 5, "ask")]).is_ok());
        // … nor two that wait for each other: from each of them a way leads into the other
        let apart = |back: &[(&str, &str, &str, u32, &str)]| round(vec![start(), agent("a"), agent("b"), agent("c"), agent("d")], &[("s", "a", ""), ("s", "b", ""), ("a", "c", ""), ("b", "d", ""), ("a", "d", ""), ("b", "c", "")], back);
        assert!(apart(&[("c", "a", "", 2, "ask"), ("d", "b", "", 2, "ask")]).is_err() && apart(&[("c", "a", "", 2, "ask")]).is_ok() && apart(&[("d", "b", "", 2, "ask")]).is_ok());
        // the arrows of a scheme are counted together
        assert!(Graph::new(chain(), &vec![Line::default(); ARROWS_MAX + 1]).is_err());
        // a condition a circle comes back to has nobody to ask
        let back = round(vec![start(), agent("a"), cond("q", "agent"), agent("b")], &[("s", "a", ""), ("a", "q", ""), ("q", "b", "no")], &[("b", "q", "", 5, "ask")]).unwrap(); assert_eq!((back.asked_by(2), back.question_for(1)), (None, None));
    }

    /// The tests are run, repaired and run again; what passed is reviewed, and a remark is seen to and sends it all back: the circle of the tests, with the repair that only leads back, is a part of every round of the review — wherever
    /// the review begins, however long the repair is. Behind the one the review goes on, behind the other what comes after both.
    #[test]
    fn a_step_on_the_way_back_goes_round_with_the_circle_around_it() {
        let steps = || vec![start(), agent("p"), agent("t"), cond("q", "words"), agent("n"), agent("m"), agent("r"), cond("g", "words"), agent("f"), agent("c")];
        let way = [("s", "p", ""), ("p", "t", ""), ("t", "q", ""), ("q", "n", "no"), ("n", "m", ""), ("q", "r", "yes"), ("r", "g", ""), ("g", "f", "no"), ("g", "c", "yes")];
        let names = |g: &Graph, k: usize| (0..g.steps.len()).filter(|i| g.circles[k].body[*i]).map(|i| g.steps[i].id.as_str()).collect::<String>();
        for (to, outer) in [("t", "tqnmrgf"), ("p", "ptqnmrgf")] { for swap in [false, true] {
            let mut back = [("m", "t", "", 5, "go"), ("f", to, "", 3, "go")]; if swap { back.reverse(); }
            let g = round(steps(), &way, &back).unwrap(); assert_eq!((names(&g, 0), names(&g, 1)), (outer.to_string(), "tqnm".to_string()), "back to {to}");
            let at = |id: &str| g.at(id).unwrap(); assert_eq!((g.way_out(0), g.way_out(1)), (Some(Way::Exit(at("g"), Exit::Yes)), Some(Way::Exit(at("q"), Exit::Yes))));
            assert_eq!((g.rings(at("m")).collect::<Vec<_>>(), g.rings(at("r")).collect::<Vec<_>>()), (vec![0, 1], vec![0]));
            // the tests did not pass, are repaired, pass; the review has a remark: all of it again, and the count of the tests anew
            let (any, yes, no) = (At::Done(Exit::Any), At::Done(Exit::Yes), At::Done(Exit::No)); let mut w = Walk::new(&g); for id in ["s", "p", "t"] { w.at[at(id)] = any; }
            w.at[at("q")] = no; assert_eq!(next(&g, &w), [Do::Begin(at("n"))], "the review waits: the tests may pass yet"); w.at[at("n")] = any; w.at[at("m")] = any; assert_eq!(next(&g, &w), [Do::Back(1)]);
            w.back(&g, 1); w.at[at("t")] = any; w.at[at("q")] = yes; for id in ["n", "m"] { assert_eq!(next(&g, &w), [Do::Skip(at(id))]); w.at[at(id)] = At::Skipped; } assert_eq!(next(&g, &w), [Do::Begin(at("r"))]);
            w.at[at("r")] = any; w.at[at("g")] = no; assert_eq!(next(&g, &w), [Do::Begin(at("f"))]); w.at[at("f")] = any; assert_eq!((next(&g, &w), w.round[1]), (vec![Do::Back(0)], 2));
            w.back(&g, 0); assert_eq!((w.round.clone(), w.at[at("n")], w.at[at(to)]), (vec![2, 1], At::No, At::Going)); if to == "p" { w.at[at("p")] = any; } w.at[at("t")] = any; w.at[at("q")] = no; w.at[at("n")] = any; w.at[at("m")] = any; assert_eq!(next(&g, &w), [Do::Back(1)]);
            // … and when the owner has them go on without having passed, what comes next is the review, not what stands behind it
            w.go(&g, 1); assert_eq!(next(&g, &w), [Do::Begin(at("r"))]);
        } }
        // … and with it a step on a way of its own into the middle of the inner one
        let by = round(vec![start(), cond("q", "words"), agent("t"), agent("n"), agent("x"), agent("f")], &[("s", "q", ""), ("q", "t", "yes"), ("t", "n", ""), ("t", "f", ""), ("q", "x", "no"), ("x", "n", "")], &[("n", "t", "", 5, "ask"), ("f", "q", "", 3, "ask")]).unwrap();
        assert_eq!((names(&by, 0), names(&by, 1)), ("qtnxf".into(), "tn".into()));
        // … or by the other answer of the step the outer one ends at. What hangs on the first step of the outer one waits for both: the inner one goes back, and the question is asked again
        let two = round(vec![start(), agent("a"), agent("b"), cond("q", "words"), agent("n"), agent("z")], &[("s", "a", ""), ("a", "b", ""), ("b", "q", ""), ("q", "n", "yes"), ("a", "z", "")], &[("q", "a", "no", 3, "ask"), ("n", "b", "", 5, "ask")]).unwrap();
        assert_eq!((names(&two, 0), names(&two, 1)), ("abqn".into(), "bqn".into())); let (any, yes, no) = (At::Done(Exit::Any), At::Done(Exit::Yes), At::Done(Exit::No));
        let mut w = walk(&two, &[any, any, any, yes, any, At::No]); assert_eq!(next(&two, &w), [Do::Back(1)]); w.back(&two, 1); (w.at[2], w.at[3], w.at[4]) = (any, no, At::Skipped); assert_eq!(next(&two, &w), [Do::Back(0)]);
        w.out[0] = true; assert_eq!(next(&two, &w), [Do::Begin(5)]);
        assert!(round(vec![start(), agent("a"), agent("b"), cond("q", "words"), agent("n")], &[("s", "a", ""), ("a", "b", ""), ("b", "q", ""), ("q", "n", "no")], &[("q", "a", "no", 3, "ask"), ("n", "b", "", 5, "ask")]).is_err(), "behind it, and back into it");
        // both answers go round, each with a count of its own; a third circle around them has both
        let both = round(vec![start(), agent("p"), agent("a"), cond("q", "words"), agent("b"), agent("c"), agent("d")], &[("s", "p", ""), ("p", "a", ""), ("a", "q", ""), ("q", "b", "yes"), ("q", "c", "no"), ("c", "d", "")], &[("b", "a", "", 5, "ask"), ("d", "a", "", 4, "ask"), ("a", "p", "", 2, "ask")]);
        assert!(both.is_err(), "the tests of p and a end before the question, and it stands in the middle of the others");
        let both = round(vec![start(), agent("p"), agent("a"), cond("q", "words"), agent("b"), agent("c"), agent("d")], &[("s", "p", ""), ("p", "a", ""), ("a", "q", ""), ("q", "b", "yes"), ("q", "c", "no"), ("c", "d", "")], &[("b", "a", "", 5, "ask"), ("d", "p", "", 4, "ask")]).unwrap();
        assert_eq!((names(&both, 0), names(&both, 1)), ("paqbcd".into(), "aqb".into()));
    }

    /// A round is one walk through the steps of the circle: each once. What stands behind it waits until it is over; a message on one of its steps goes in every round; what has been said in a round comes back to its first step.
    #[test]
    fn the_steps_of_a_circle_run_again_and_what_stands_behind_it_waits() {
        let g = tested("ask"); let (any, yes, no) = (At::Done(Exit::Any), At::Done(Exit::Yes), At::Done(Exit::No));
        assert_eq!((g.circles[0].body.clone(), g.circles[0].all.clone()), (vec![false, true, true, true, false, false, false], vec![false, true, true, true, false, true, false]));
        let mut w = walk(&g, &[any, any, At::No, At::No, At::No, At::No, At::No]);
        assert_eq!(next(&g, &w), [Do::Begin(2), Do::Begin(5)], "the report is sent, whoever else hangs there waits");
        w.at[2] = no; w.at[5] = At::Going; assert_eq!(next(&g, &w), [Do::Begin(3)]);
        w.at[3] = any; assert_eq!(next(&g, &w), [], "a message of the round is still on its way");
        w.at[5] = any; assert_eq!(next(&g, &w), [Do::Back(0)]); assert_eq!(brought(&g, &w, 0), [Text::Of(3)]);
        w.back(&g, 0); assert_eq!((next(&g, &w), ready(&g, &w, 1), w.round[0]), (vec![], Some(true), 2));
        w.at[1] = any; assert_eq!(next(&g, &w), [Do::Begin(2), Do::Begin(5)]);
        // passed: the repair is left out, the circle is over, and all that waits goes with the last of it
        (w.at[2], w.at[5]) = (yes, any); assert_eq!(next(&g, &w), [Do::Skip(3)]); w.at[3] = At::Skipped;
        assert_eq!(next(&g, &w), [Do::Begin(4), Do::Begin(6)]); assert_eq!((texts(&g, &w.at, 4), over(&g, &w, 0)), (vec![Text::Of(1)], true));
        // a step that stands failed holds the circle
        let held = walk(&g, &[any, any, no, At::Held, At::No, any, At::No]); assert_eq!(next(&g, &held), []);
        // one that hangs there and fell does not
        let fell = walk(&g, &[any, any, no, any, At::No, At::Held, At::No]); assert_eq!(next(&g, &fell), [Do::Back(0)]);
    }

    /// The rounds are used up: by their number, or by what all the circles of a run may take together. The way that leads out is the other end of the one condition that has one; without a condition it is what stands behind.
    #[test]
    fn rounds_are_used_up_and_the_way_out_is_the_only_one() {
        let g = tested("ask"); let (any, no) = (At::Done(Exit::Any), At::Done(Exit::No));
        let mut w = walk(&g, &[any, any, no, any, At::No, any, At::No]);
        assert_eq!([1, 2, 3, 4].map(|n| { w.round[0] = n; used_up(&g, &w, 0, 2, 0, 0) }), [None, None, Some(Used::Rounds(3)), Some(Used::Rounds(4))]);
        w.round[0] = 1; assert_eq!([(56, 0, 0), (57, 0, 0), (57, 0, 5), (2, 59, 0), (2, 60, 0)].map(|(s, b, m)| used_up(&g, &w, 0, s, b, m)), [None, Some(Used::Steps(57)), None, None, Some(Used::Steps(2))], "two steps of the round, and two behind it");
        assert_eq!((g.way_out(0), works(&g, 0)), (Some(Way::Exit(2, Exit::Yes)), 2));
        w.round[0] = 3; w.go(&g, 0); assert_eq!((next(&g, &w), w.at[2]), (vec![Do::Begin(4), Do::Begin(6)], At::Done(Exit::Yes)));
        assert_eq!(writers(&g, &w, 4), [Text::Given(2)], "what the condition had is passed on by it");
        let out = |arrows: &[(&str, &str, &str)], back: &[(&str, &str, &str, u32, &str)]| round(vec![start(), agent("a"), cond("q", "words"), agent("b"), agent("x"), send("e")], arrows, back).unwrap().way_out(0);
        let to = [("s", "a", ""), ("a", "q", "")];
        assert_eq!(out(&[to[0], to[1], ("q", "x", "yes"), ("q", "b", "no")], &[("q", "a", "no", 5, "go")]), Some(Way::Exit(2, Exit::Yes)));
        assert_eq!(out(&[to[0], to[1], ("q", "b", "no")], &[("b", "a", "", 5, "go")]), None, "an end with nothing behind it leads nowhere");
        assert_eq!(out(&[to[0], to[1], ("q", "e", "yes"), ("q", "b", "no")], &[("b", "a", "", 5, "go")]), Some(Way::Exit(2, Exit::Yes)), "a message on the way out is not one of the circle");
        assert_eq!(out(&[("s", "a", ""), ("a", "b", ""), ("b", "x", "")], &[("b", "a", "", 5, "go")]), Some(Way::On));
        assert_eq!(out(&[("s", "a", ""), ("a", "b", "")], &[("b", "a", "", 5, "go")]), None);
        // two conditions, and each may lead out
        let two = round(vec![start(), agent("a"), cond("q", "words"), cond("r", "words"), agent("b"), agent("x"), agent("y")], &[("s", "a", ""), ("a", "q", ""), ("q", "r", "yes"), ("q", "x", "no"), ("r", "y", "yes"), ("r", "b", "no")], &[("b", "a", "", 5, "go")]).unwrap(); assert_eq!(two.way_out(0), None);
        // the way out of an inner one may lead back, by the outer one
        let nest = round(vec![start(), agent("p"), agent("a"), cond("q", "words"), cond("r", "words"), agent("x")], &[("s", "p", ""), ("p", "a", ""), ("a", "q", ""), ("q", "r", "yes"), ("r", "x", "yes")], &[("q", "a", "no", 5, "go"), ("r", "p", "no", 3, "ask")]).unwrap();
        assert_eq!((nest.way_out(0), nest.way_out(1), nest.rings(3).collect::<Vec<_>>(), nest.rings(1).collect::<Vec<_>>()), (Some(Way::Exit(4, Exit::Yes)), Some(Way::Exit(3, Exit::Yes)), vec![0, 1], vec![0]));
    }

    /// An inner circle begins anew in every round of the outer one; what stands outside a circle has said its word before it, and begins no round by itself.
    #[test]
    fn a_circle_inside_another_begins_its_count_anew() {
        let g = round(vec![start(), agent("p"), agent("a"), cond("q", "words"), cond("r", "words"), agent("x")], &[("s", "p", ""), ("p", "a", ""), ("a", "q", ""), ("q", "r", "yes"), ("r", "x", "yes"), ("s", "q", "")], &[("q", "a", "no", 5, "ask"), ("r", "p", "no", 3, "ask")]).unwrap();
        let (any, yes, no) = (At::Done(Exit::Any), At::Done(Exit::Yes), At::Done(Exit::No));
        let mut w = walk(&g, &[any, any, any, no, At::No, At::No]);
        assert_eq!(next(&g, &w), [Do::Back(1)]); w.back(&g, 1); assert_eq!(w.round, [1, 2]);
        w.at[2] = any; w.at[3] = yes; assert_eq!(next(&g, &w), [Do::Begin(4)]); w.at[4] = no; assert_eq!(next(&g, &w), [Do::Back(0)]);
        w.back(&g, 0); assert_eq!((w.round.clone(), w.at[1]), (vec![2, 1], At::Going));
        w.at[1] = any; assert_eq!(next(&g, &w), [Do::Begin(2)]); w.at[2] = At::Skipped;
        assert_eq!(next(&g, &w), [Do::Skip(3)], "the arrow from the start is no word of this round");
    }

    /// Any scheme with circles, any ends of its steps, the owner at every circle that is used up: a run comes to its end. No step begins twice in one round, no circle has more rounds than it may, what stands behind a circle does not begin
    /// before it is over, and all together take no more steps than they may.
    #[test]
    fn a_run_with_circles_comes_to_its_end() {
        let mut seed = 11u64;
        let mut rnd = |n: usize| { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); ((seed >> 33) as usize) % n };
        let (mut circled, mut nested, mut aside, mut deep, mut held_by_steps) = (0, 0, 0, 0, 0);
        for _ in 0..30_000 {
            let n = 3 + rnd(9);
            let steps: Vec<Step> = (0..n).map(|i| if i == 0 { start() } else { let id = format!("a{i}"); match rnd(7) { 0 | 1 => cond(&id, "words"), 2 => ask(&id), 3 => send(&id), 4 => bot(&id), _ => agent(&id) } }).collect();
            let mut lines: Vec<Line> = Vec::new();
            for to in 1..n { for _ in 0..1 + rnd(2) { let from = rnd(to); if matches!(steps[from].kind, Kind::Send { .. }) { continue } let e = if matches!(steps[from].kind, Kind::Condition { .. }) { ["yes", "no"][rnd(2)] } else { "" }; let a = line(&steps[from].id, &steps[to].id, e); if !lines.contains(&a) { lines.push(a); } } }
            for _ in 0..rnd(9) {
                let (from, to) = (1 + rnd(n - 1), 1 + rnd(n - 1)); let e = if matches!(steps[from].kind, Kind::Condition { .. }) { ["yes", "no"][rnd(2)] } else { "" };
                let wide = [4, 4, 19][rnd(3)]; let mut more = lines.clone(); more.push(Line { back: Some((2 + rnd(wide) as u32, ["ask", "stop", "go"][rnd(3)].into())), ..line(&steps[from].id, &steps[to].id, e) });
                if Graph::new(steps.clone(), &more).is_ok() { lines = more; }
            }
            let mut g = Graph::new(steps, &lines).unwrap();
            if !g.reached().iter().all(|r| *r) || g.circles.is_empty() { continue }
            circled += 1; nested += (g.circles.len() > 1 && g.circles[0].body[g.circles[1].to]) as usize;
            // (with a step in it that stands on the way back of an inner one alone)
            let up = g.along(g.circles[0].from, |x, f| for a in g.before(x) { f(a.from) }); aside += (0..n).any(|i| g.circles[0].body[i] && !up[i]) as usize;
            let mut w = Walk::new(&g); w.at[0] = At::Done(Exit::Any);
            let mut begun: std::collections::HashMap<(usize, Vec<u32>), usize> = Default::default();
            let (mut worked, mut backs, mut more, mut stopped, mut turns) = (0, 0, 0, false, 0);
            // (the circles something behind them has begun after: they go round no more)
            let mut left = vec![false; g.circles.len()];
            'run: loop {
                turns += 1; assert!(turns < 5_000, "it never ends");
                let todo = next(&g, &w);
                for d in &todo {
                    if let Do::Begin(i) | Do::Skip(i) = d { for k in 0..g.circles.len() { if !g.circles[k].all[*i] && g.before(*i).any(|a| g.circles[k].all[a.from]) { assert!(over(&g, &w, k), "{i} begins before circle {k} is over"); left[k] = true; } } }
                    match d {
                        Do::Begin(i) => { let lap: Vec<u32> = g.rings(*i).map(|k| w.round[k]).collect(); *begun.entry((*i, lap)).or_default() += 1; worked += g.steps[*i].kind.speaks() as usize; w.at[*i] = At::Going; }
                        Do::Skip(i) => w.at[*i] = At::Skipped,
                        Do::Back(k) => match used_up(&g, &w, *k, worked, backs, more) {
                            None => {
                                assert!(!left[*k], "circle {k} goes round again behind the back of what has begun after it"); for m in 0..g.circles.len() { if inside(&g, m, *k) { left[m] = false; } }
                                backs += 1; w.back(&g, *k); let to = g.circles[*k].to; let lap = g.rings(to).map(|k| w.round[k]).collect(); *begun.entry((to, lap)).or_default() += 1; worked += g.steps[to].kind.speaks() as usize; }
                            Some(why) => {
                                deep = deep.max(w.round[*k]); held_by_steps += matches!(why, Used::Steps(_)) as usize;
                                let then = match g.circles[*k].then.as_str() { "ask" => ["ask", "go", "stop"][rnd(3)], t => ["stop", "go"][(t == "go") as usize] };
                                if then == "ask" && more < 200 { match why { Used::Rounds(n) => g.circles[*k].max = n + 5, Used::Steps(_) => more += 60 } } else if then == "stop" { stopped = true; break 'run } else { w.go(&g, *k); }
                            }
                        },
                    }
                }
                let going: Vec<usize> = (0..n).filter(|i| w.at[*i] == At::Going).collect();
                if going.is_empty() { if todo.is_empty() { break } continue }
                let i = going[rnd(going.len())];
                w.at[i] = if rnd(40) == 0 { At::Held } else if matches!(g.steps[i].kind, Kind::Condition { .. }) { At::Done([Exit::Yes, Exit::No][rnd(2)]) } else { At::Done(Exit::Any) };
            }
            assert!(begun.values().all(|n| *n == 1), "a step ran twice in a round: {begun:?}");
            assert!((0..g.circles.len()).all(|k| w.round[k] <= g.circles[k].max) && worked <= RUN_STEPS_MAX + more && backs <= RUN_STEPS_MAX + more);
            if !stopped && !w.at.contains(&At::Held) { for i in 1..n { assert_ne!(w.at[i], At::No, "{i} of {:?}", w.at); } }
        }
        assert!(circled > 8_000 && nested > 500 && aside > 200 && deep > 20 && held_by_steps > 5, "{circled} {nested} {aside} {deep} {held_by_steps}");
    }

    #[test]
    fn the_last_line_is_read_whatever_stands_around_it() {
        for (t, body, last) in [("Fine.\n\nANSWER: yes", "Fine.", Last::Answer(Exit::Yes)), ("x\n**ANSWER: No.**\n\n", "x", Last::Answer(Exit::No)), ("x\n`answer: yes`", "x", Last::Answer(Exit::Yes)), ("x\n- ANSWER: maybe", "x", Last::Unclear), ("ANSWER:", "", Last::Unclear),
            ("ANSWER: yes\nbye", "ANSWER: yes\nbye", Last::Nothing), ("did it\nSTEP FAILED: no such branch `x`", "did it", Last::Failed("no such branch `x`".into())), ("**Step failed: no key.**", "", Last::Failed("no key.".into())),
            ("Fine.\n\nANSWER: yes\n(run 14, step s5, try 2)", "Fine.", Last::Answer(Exit::Yes)), ("Fine.\n(run 14, step s5, try 2)\n", "Fine.", Last::Nothing), ("Fine.\nANSWER: no\n(run 14, step s5, round 2, try 1)", "Fine.", Last::Answer(Exit::No)), ("```\nANSWER: no\n```", "```", Last::Answer(Exit::No)), ("", "", Last::Nothing), ("é", "é", Last::Nothing), ("ANSWERS: yes", "ANSWERS: yes", Last::Nothing)] {
            assert_eq!(last_line(t), (body.to_string(), last), "{t:?}");
        }
    }

    #[test]
    fn shares_are_fair_and_words_are_found() {
        assert_eq!(shares(&[10, 20], 100), [10, 20]);
        assert_eq!(shares(&[100, 10, 100], 100), [45, 10, 45]);
        assert_eq!(shares(&[], 100), Vec::<usize>::new());
        assert_eq!(shares(&[100, 100, 100], 100), [33, 33, 34]);
        let w = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!((way_of_words(&w(&["error"]), true, &["There is an ERROR"]), way_of_words(&w(&["error"]), false, &["There is an ERROR"]), way_of_words(&w(&["x", " "]), true, &["y z"]), way_of_words(&w(&["x"]), false, &[])), (Exit::Yes, Exit::No, Exit::No, Exit::Yes));
    }

    #[test]
    fn a_name_fits_its_pattern() {
        for (p, yes, no) in [("*.csv", vec!["a.csv", "B.CSV", ".csv.csv.csv"], vec!["a.csv.part", "csv", ".a.csv"]), ("", vec!["anything", "Résumé.pdf"], vec![".hidden", ".~lock.a.odt#"]), (" report-?.* ", vec!["report-1.pdf", "Report-É."], vec!["report-10.pdf", "report-.pdf"]), ("*a*b*", vec!["ab", "xxaxxbxx", "aab"], vec!["ba", "a"]), ("Été*", vec!["été 14.txt", "ÉTÉ"], vec!["mon été"]), ("**", vec!["x"], vec![]), ("*.CSV", vec!["nightly.csv"], vec!["x.tsv"]), (".*", vec![".env"], vec!["env"])] {
            for n in yes { assert!(named(p, n) || n.starts_with('.') && !p.starts_with('.'), "{p} {n}"); } for n in no { assert!(!named(p, n), "{p} {n}"); }
        }
    }

    #[test]
    fn money_holds_and_says_how_much_more() {
        assert_eq!(money(9.0, 90.0, 0.0, 0.0, 0.0), None);
        assert_eq!(money(4.99, 4.99, 5.0, 10.0, 0.0), None);
        assert_eq!(money(5.0, 5.0, 5.0, 10.0, 0.0), Some(Money { day: false, spent: 5.0, limit: 5.0, add: 5.0 }));
        assert_eq!(money(5.0, 5.0, 5.0, 10.0, 5.0), None);
        assert_eq!(money(17.0, 17.0, 5.0, 10.0, 5.0), Some(Money { day: false, spent: 17.0, limit: 10.0, add: 10.0 }));
        assert_eq!(money(1.0, 12.0, 5.0, 10.0, 0.0), Some(Money { day: true, spent: 12.0, limit: 10.0, add: 10.0 }));
    }

    #[test]
    fn problems_come_in_the_order_the_steps_run() {
        let codes = |g: &Graph, w: &World| problems(g, w).into_iter().map(|p| (p.step.map(|i| g.steps[i].id.clone()).unwrap_or_default(), p.code, p.holds.word())).collect::<Vec<_>>();
        let s = |a: &str, b: &'static str, c: &'static str| (a.to_string(), b, c);
        let empty = g(vec![start()], &[]).unwrap();
        world(|w| { assert_eq!(codes(&empty, w), [s("s", "empty", "start")]); vec![] });
        let mut odd = g(vec![agent("loose"), start(), agent("a"), cond("c", "agent"), cond("d", "agent"), send("e")], &[("s", "a", ""), ("a", "c", ""), ("a", "d", ""), ("c", "e", "yes")]).unwrap();
        if let Kind::Agent { engine, mode, task, .. } = &mut odd.steps[2].kind { *engine = "antigravity".into(); *mode = "ask".into(); task.clear(); }
        if let Kind::Send { to, .. } = &mut odd.steps[5].kind { *to = "channel".into(); }
        if let Kind::Start { how, cron, .. } = &mut odd.steps[1].kind { *how = "schedule".into(); *cron = "0 0 31 2 *".into(); }
        world(|w| { assert_eq!(codes(&odd, &World { workspace: false, installed: &|_| Some(false), ..*w }), [s("", "workspace_gone", "start"), s("s", "never", "self"), s("a", "task", "start"), s("a", "cannot_ask", "start"), s("a", "engine_missing", "start"), s("e", "channel", "start"), s("d", "agent_taken", "start"), s("loose", "unreached", "start")]); vec![] });
        // what works on a text needs an agent before it on some way; a sending may have a text of its own
        let bare = |text: &str| g(vec![start(), ask("m"), cond("c", "words"), Step { kind: Kind::Send { to: "phone".into(), channel: String::new(), text: text.into(), with_answer: true }, ..send("e") }], &[("s", "m", ""), ("m", "c", ""), ("c", "e", "yes")]).unwrap();
        world(|w| { assert_eq!(codes(&bare(" "), w), [s("c", "nothing", "start"), s("e", "nothing", "start")]); assert_eq!(codes(&bare("Go"), w), [s("c", "nothing", "start")]); vec![] });
        let fed = g(vec![start(), agent("a"), ask("m"), send("e")], &[("s", "a", ""), ("s", "m", ""), ("a", "e", ""), ("m", "e", "")]).unwrap(); world(|w| { assert_eq!(codes(&fed, w), []); vec![] });
    }

    /// What a circle, a bot and a start that brings somebody else's words may lack. Nothing of it is said of a scheme without them.
    #[test]
    fn problems_of_circles_of_bots_and_of_starts() {
        let codes = |g: &Graph, w: &World| problems(g, w).into_iter().map(|p| format!("{} {} {}", p.step.map(|i| g.steps[i].id.clone()).unwrap_or_default(), p.code, p.holds.word()).trim().to_string()).collect::<Vec<_>>();
        let here = |asks: bool| Some(BotIs { there: true, asks, priced: true });
        world(|w| {
            assert_eq!([codes(&tested("ask"), w), codes(&tested("stop"), w), codes(&tested("go"), w)], [vec![], vec![], Vec::<String>::new()]);
            assert_eq!(codes(&tested("again"), w), ["r newer start"]);
            // no way out, two of them; nobody in the circle says anything new
            let none = round(vec![start(), agent("a"), agent("b")], &[("s", "a", ""), ("a", "b", "")], &[("b", "a", "", 5, "go")]).unwrap(); assert_eq!(codes(&none, w), ["b no_way start"]);
            let idle = round(vec![start(), agent("a"), cond("q", "words"), cond("r", "words"), agent("x")], &[("s", "a", ""), ("a", "q", ""), ("q", "r", "no"), ("r", "x", "yes")], &[("r", "q", "no", 5, "ask")]).unwrap(); assert_eq!(codes(&idle, w), ["r idle start"]);
            let asks = round(vec![start(), agent("a"), ask("m"), cond("q", "words")], &[("s", "a", ""), ("a", "m", ""), ("m", "q", "")], &[("q", "m", "no", 5, "ask")]).unwrap(); assert_eq!(codes(&asks, w), Vec::<String>::new(), "the owner may answer otherwise");
            let nobody = round(vec![start(), agent("a"), cond("q", "agent"), agent("b")], &[("s", "a", ""), ("a", "q", ""), ("q", "b", "no")], &[("b", "q", "", 5, "ask")]).unwrap(); assert_eq!(codes(&nobody, w), ["q no_agent start"]);
            // a bot is asked as an agent is
            let mut with = g(vec![start(), bot("p"), cond("q", "agent"), send("e")], &[("s", "p", ""), ("p", "q", ""), ("q", "e", "yes")]).unwrap(); assert_eq!((codes(&with, w), with.question_for(1), with.asked_by(2)), (vec![], Some((2, "ok?")), Some(1)));
            let gone = World { bot: &|_| Some(BotIs { there: false, asks: true, priced: true }), ..*w }; assert_eq!(codes(&with, &gone), ["p bot_gone start"]);
            assert_eq!(codes(&with, &World { limited: true, bot: &|_| Some(BotIs { there: true, asks: true, priced: false }), ..*w }), ["p price"]);
            if let Kind::Bot { bot, chat, task } = &mut with.steps[1].kind { bot.clear(); *chat = "room".into(); task.clear(); } assert_eq!(codes(&with, &gone), ["p bot start", "p task start", "p newer start"]);
            vec![]
        });
        // what a start brings is somebody else's: nobody without checks works on it, a bot who acts by himself does not have it at first hand
        let by = |how: &str, on: &str, first: Step| { let mut g = g(vec![start(), first, ask("m"), bot("p"), agent("z"), bot("k")], &[("s", "a", ""), ("a", "z", ""), ("s", "m", ""), ("m", "p", ""), ("a", "k", "")]).unwrap(); g.steps[0].kind = Kind::Start { how: how.into(), cron: "0 3 * * *".into(), watch: Watch { on: on.into(), gap: GAP_FIRST, ..Default::default() } }; if let Kind::Agent { engine, mode, .. } = &mut g.steps[4].kind { *engine = "codex".into(); *mode = "auto".into(); } g };
        world(|w| {
            let w = World { bot: &|_| here(false), ..*w };
            for (how, on, strange) in [("manual", "", false), ("schedule", "", false), ("webhook", "", true), ("event", "commit", true), ("event", "file", true), ("event", "chat", true), ("event", "feed", true), ("event", "trouble", false)] {
                let want: Vec<&str> = if strange { vec!["z unchecked self", "p unchecked self"] } else { vec![] };
                assert_eq!((how, on, codes(&by(how, on, agent("a")), &w)), (how, on, want.iter().map(|x| x.to_string()).collect()));
            }
            assert_eq!(codes(&by("webhook", "", bot("a")), &World { bot: &|_| here(true), ..w }), ["z unchecked self"]);
            assert_eq!(codes(&by("event", "", agent("a")), &World { bot: &|_| None, ..w }), ["s event self", "z unchecked self"]);
            assert_eq!(codes(&by("event", "moon", agent("a")), &World { bot: &|_| None, ..w }), ["s newer self", "z unchecked self"]);
            // a start that brings a text feeds what works on one
            let fed = |how: &str| { let mut g = g(vec![start(), cond("c", "words"), send("e")], &[("s", "c", ""), ("c", "e", "yes")]).unwrap(); if let Kind::Start { how: h, watch, .. } = &mut g.steps[0].kind { *h = how.into(); (watch.on, watch.gap) = ("commit".into(), 1); } codes(&g, &w) };
            assert_eq!((fed("manual"), fed("event"), fed("webhook")), (vec!["c nothing start".to_string(), "e nothing start".into()], vec![], vec![]));
            // the chat it waits for
            let mut chat = by("event", "chat", agent("a")); if let Kind::Start { watch, .. } = &mut chat.steps[0].kind { (watch.chat, watch.gap) = ("c1".into(), 7); }
            assert_eq!(codes(&chat, &World { chat: &|_| Some(false), bot: &|_| None, ..w }), ["s newer self", "s chat_gone self", "z unchecked self"]);
            vec![]
        });
    }

    /// Whatever stands in the store or comes from a page, an arrow back that leads on and two that cross among it: it is taken or refused, and what follows from it is known, in no time. A walk that looked again until nothing is found would hold the whole service, and no test
    /// would say so: it is done beside this one, which waits for it and names the scheme it stands at. `SCHEMES` — how many (20 000).
    #[test]
    fn no_scheme_holds_the_service_up() {
        let count: u64 = std::env::var("SCHEMES").ok().and_then(|s| s.parse().ok()).unwrap_or(20_000);
        let (tell, hear) = std::sync::mpsc::channel::<Option<u64>>();
        std::thread::spawn(move || {
            let (mut taken, mut circles, mut turned_down) = (0usize, 0usize, 0usize);
            for k in 0..count {
                let _ = tell.send(Some(k));
                let mut x = 184_000_000 + k; let mut r = move |n: usize| { x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); ((x >> 33) as usize) % n };
                let n = 2 + r(11);
                let steps: Vec<Step> = (0..n).map(|i| { let id = format!("n{i}"); if i == 0 { return start() } match r(7) { 0 | 1 => agent(&id), 2 => bot(&id), 3 | 4 => cond(&id, if r(2) == 0 { "agent" } else { "words" }), 5 => ask(&id), _ => send(&id) } }).collect();
                let mut lines: Vec<Line> = Vec::new();
                // (ways on, then arrows back: most of them to a step before — and some to anywhere, as nobody would draw them)
                for back in [false, true] { for _ in 0..r(if back { 5 } else { 2 * n + 1 }) {
                    let (a, b) = (r(n), r(n)); let (from, to) = if a == b { continue } else if back && r(4) > 0 { (a.max(b), a.min(b)) } else if back { (a, b) } else { (a.min(b), a.max(b)) };
                    let exit = if matches!(steps[from].kind, Kind::Condition { .. }) { ["yes", "no"][r(2)] } else { "" };
                    // (what is turned down before the circles are looked at tells nothing of them)
                    if to == 0 || matches!(steps[from].kind, Kind::Send { .. }) || lines.iter().any(|l| (l.from.as_str(), l.to.as_str(), l.exit.as_str()) == (steps[from].id.as_str(), steps[to].id.as_str(), exit)) { continue }
                    lines.push(Line { back: back.then(|| (2 + r(19) as u32, ["ask", "stop", "go"][r(3)].to_string())), ..line(&steps[from].id, &steps[to].id, exit) });
                } }
                let Ok(g) = Graph::new(steps, &lines) else { turned_down += 1; continue }; taken += 1; circles += g.circles.len();
                for k in 0..g.circles.len() { let _ = (g.way_out(k), works(&g, k)); }
                let _ = (g.order(), g.reached());
                for i in 0..n { let _ = (g.asked_by(i), g.fed(i)); }
                // (any place its steps may stand at, also one no run comes to)
                for _ in 0..6 {
                    let mut w = Walk::new(&g);
                    for i in 0..n { w.at[i] = [At::No, At::Going, At::Held, At::Skipped, At::Done(Exit::Any), At::Done(Exit::Yes), At::Done(Exit::No)][r(7)]; w.given[i] = r(4) == 0; }
                    for k in 0..g.circles.len() { w.round[k] = 1 + r(3) as u32; w.out[k] = r(4) == 0; }
                    let _ = next(&g, &w); for i in 0..n { let _ = (writers(&g, &w, i), ready(&g, &w, i)); } for k in 0..g.circles.len() { let _ = (over(&g, &w, k), brought(&g, &w, k), used_up(&g, &w, k, r(70), r(70), 0)); }
                }
            }
            println!("{taken} of {count} taken with {circles} circles, {turned_down} turned down for a circle"); assert!(taken * 4 > count as usize && circles * 20 > count as usize && turned_down * 4 > count as usize, "{taken} {circles} {turned_down}"); let _ = tell.send(None);
        });
        let mut at = 0;
        loop { match hear.recv_timeout(std::time::Duration::from_secs(20)) { Ok(Some(k)) => at = k, Ok(None) => return, Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("it does not end: scheme {at}"), Err(_) => panic!("it fell at scheme {at}") } }
    }
    /// Any scheme, any ends of its steps: a run comes to its end, no step begins before what it waits for, none begins twice, and what did
    /// not begin was skipped or stands behind a failure.
    #[test]
    fn a_run_of_any_scheme_comes_to_its_end() {
        let mut seed = 7u64;
        let mut rnd = |n: usize| { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); ((seed >> 33) as usize) % n };
        for _ in 0..20_000 {
            let n = 2 + rnd(9);
            let steps: Vec<Step> = (0..n).map(|i| if i == 0 { start() } else { let id = format!("a{i}"); match rnd(5) { 0 => cond(&id, "words"), 1 => ask(&id), 2 => send(&id), _ => agent(&id) } }).collect();
            let mut arrows: Vec<Line> = Vec::new();
            for to in 1..n { for _ in 0..1 + rnd(3) { let from = rnd(to); if matches!(steps[from].kind, Kind::Send { .. }) { continue } let e = if matches!(steps[from].kind, Kind::Condition { .. }) { ["yes", "no"][rnd(2)] } else { "" }; let a = line(&steps[from].id, &steps[to].id, e); if !arrows.contains(&a) { arrows.push(a); } } }
            let g = Graph::new(steps, &arrows).unwrap();
            // (a scheme with a loose step does not start: a step behind it would wait for ever)
            if !g.reached().iter().all(|r| *r) { continue }
            let mut at = vec![At::No; n]; at[0] = At::Done(Exit::Any);
            let mut begun = vec![0; n];
            loop {
                let todo = follows(&g, &at);
                for d in &todo {
                    let i = match d { Do::Begin(i) => { begun[*i] += 1; *i } Do::Skip(i) => *i, Do::Back(_) => unreachable!() };
                    assert!(g.before(i).all(|a| matches!(at[a.from], At::Done(_) | At::Skipped)));
                    at[i] = if matches!(d, Do::Begin(_)) { At::Going } else { At::Skipped };
                }
                let going: Vec<usize> = (0..n).filter(|i| at[*i] == At::Going).collect();
                if going.is_empty() { if todo.is_empty() { break } continue }
                let i = going[rnd(going.len())];
                at[i] = if rnd(12) == 0 { At::Held } else if matches!(g.steps[i].kind, Kind::Condition { .. }) { At::Done([Exit::Yes, Exit::No][rnd(2)]) } else { At::Done(Exit::Any) };
            }
            let held = at.contains(&At::Held);
            for i in 1..n { assert!(begun[i] <= 1); if !held { assert_ne!(at[i], At::No); } }
        }
    }
}
