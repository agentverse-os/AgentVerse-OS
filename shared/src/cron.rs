//! Schedules of routines: five cron fields, the next firing minute, the common forms a schedule is named by. The service
//! (`agents/src/routines.rs`) fires routines with this code; the app shows the owner what a schedule being typed will do
//! with the same code.
//!
//! Time comes in from the caller. A schedule runs on the owner's wall clock, and what that clock shows at a moment is
//! the caller's knowledge: the service asks its time-zone database, the browser is handed a table of the zone's offsets
//! by the service ([`Offsets`]). So both walk the same minutes and see the same clock.

/// How far ahead a firing minute is looked for, in minutes: 60 days. A schedule that does not fire within it is told to
/// the owner as one that will not fire.
pub const HORIZON_MIN: i64 = 60 * 24 * 60;

/// How far back a minute is looked for that the clock has shown already (`shown_before`): the clocks of the world go back by two
/// hours at most.
pub const BACK_MIN: i64 = 180;

/// A moment on a wall clock, as a schedule sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wall {
    pub minute: u32,
    pub hour: u32,
    /// The day of the month, from 1.
    pub day: u32,
    /// The month, from 1.
    pub month: u32,
    /// The day of the week, 0 — Sunday.
    pub weekday: u32,
}

/// Five cron fields (minute hour day month weekday): `*`, `*/n`, `a`, `a-b`, `a-b/n`, comma-separated lists; weekdays 0–7 (0
/// and 7 — Sunday). As in cron, when both the day of month and the weekday are set, either of the two fires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron { min: Vec<bool>, hour: Vec<bool>, dom: Vec<bool>, mon: Vec<bool>, dow: Vec<bool>, dom_any: bool, dow_any: bool }

fn field(spec: &str, lo: u32, hi: u32) -> Option<Vec<bool>> {
    let mut set = vec![false; (hi + 1) as usize];
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() { return None; }
        let (range, step) = match part.split_once('/') { Some((r, s)) => (r, s.parse::<u32>().ok().filter(|s| *s > 0)?), None => (part, 1) };
        let (a, b) = if range == "*" { (lo, hi) } else if let Some((a, b)) = range.split_once('-') { (a.parse().ok()?, b.parse().ok()?) } else { let a: u32 = range.parse().ok()?; (a, if part.contains('/') { hi } else { a }) };
        if a < lo || b > hi || a > b { return None; }
        let mut v = a;
        // a step may be as large as u32 allows: the sum must not wrap around into the range again
        while v <= b { set[v as usize] = true; match v.checked_add(step) { Some(n) => v = n, None => break } }
    }
    Some(set)
}

impl Cron {
    pub fn parse(expr: &str) -> Option<Cron> {
        let f: Vec<&str> = expr.split_whitespace().collect();
        if f.len() != 5 { return None; }
        let mut dow = field(f[4], 0, 7)?;
        if dow[7] { dow[0] = true; }
        Some(Cron { min: field(f[0], 0, 59)?, hour: field(f[1], 0, 23)?, dom: field(f[2], 1, 31)?, mon: field(f[3], 1, 12)?, dow, dom_any: f[2] == "*", dow_any: f[4] == "*" })
    }

    /// Whether the schedule fires at this minute of a wall clock. A clock value out of its range matches nothing.
    pub fn matches(&self, w: &Wall) -> bool {
        let on = |set: &[bool], i: u32| set.get(i as usize).copied().unwrap_or(false);
        if !on(&self.min, w.minute) || !on(&self.hour, w.hour) || !on(&self.mon, w.month) { return false; }
        let dom = on(&self.dom, w.day);
        let dow = on(&self.dow, w.weekday);
        if self.dom_any && self.dow_any { true } else if self.dom_any { dow } else if self.dow_any { dom } else { dom || dow }
    }

    /// The next firing minute after `from` (unix seconds), as unix seconds: the minutes after `from` are walked one by
    /// one, up to [`HORIZON_MIN`] of them, and `wall` tells what the owner's clock shows at each. A minute the clock shows a second
    /// time (the clocks go back) fires not: the first one did ([`shown_before`]; the service's scheduler keeps the same rule).
    pub fn next_after(&self, from: i64, wall: impl Fn(i64) -> Wall) -> Option<i64> {
        let mut t = from.div_euclid(60).checked_add(1)?.checked_mul(60)?;
        for _ in 0..HORIZON_MIN {
            if self.matches(&wall(t)) && !shown_before(t, &wall) { return Some(t); }
            t = t.checked_add(60)?;
        }
        None
    }

    /// The fewest minutes of the wall clock between two firings of the schedule (a bot's job may not run oftener than a limit:
    /// agents botjobs.rs): two minutes of the minute field within one hour, the last of an hour and the first of the next where
    /// both hours are in the hour field — 23 and 0 too, as if the next day matched as well (the safe side). None — no two firings
    /// come within one hour and the next: a firing an hour apart at least.
    pub fn min_gap(&self) -> Option<u32> {
        let mins: Vec<u32> = (0..60).filter(|m| self.min[*m as usize]).collect();
        let hours: Vec<u32> = (0..24).filter(|h| self.hour[*h as usize]).collect();
        let (first, last) = (*mins.first()?, *mins.last()?);
        let within = mins.windows(2).map(|w| w[1] - w[0]).min();
        let next_hour = hours.iter().any(|h| self.hour[((h + 1) % 24) as usize]).then_some(60 - last + first);
        within.into_iter().chain(next_hour).min()
    }

    /// Whether the schedule fires at all: on some day of the months it names, by the fields as `matches` reads them — a day of the
    /// week named fires in every month (with a day of the month too: either of the two); a day of the month alone fires where a month
    /// of the field has it, the 29th of February in a leap year. A bot's job that never fires is refused (agents botjobs.rs).
    pub fn fires_ever(&self) -> bool {
        const DAYS: [usize; 12] = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        self.dom_any || !self.dow_any || (1..=12).any(|m| self.mon[m] && (1..=DAYS[m - 1]).any(|d| self.dom[d]))
    }

    /// The next `count` firing minutes after `from`, soonest first; fewer when the schedule does not fire that often
    /// within the horizon of each.
    pub fn upcoming(&self, from: i64, count: usize, wall: impl Fn(i64) -> Wall) -> Vec<i64> {
        // room is taken as the minutes are found: a count of any size asks for no memory up front
        let mut out = Vec::new();
        let mut at = from;
        while out.len() < count {
            let Some(n) = self.next_after(at, &wall) else { break };
            out.push(n);
            at = n;
        }
        out
    }
}

/// The common forms of a schedule, by which it is named to the owner ("every day at 03:00"); the words are the caller's —
/// the service names them in its language, the app in the owner's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// `m h * * *`
    Daily { hour: u32, minute: u32 },
    /// `m h * * 1-5`
    Weekdays { hour: u32, minute: u32 },
    /// `m h * * 0,6` (or `6,0`)
    Weekend { hour: u32, minute: u32 },
    /// `m * * * *`
    Hourly { minute: u32 },
    /// `*/n * * * *`
    EveryMinutes { n: u32 },
    /// `0 */n * * *`
    EveryHours { n: u32 },
    /// Anything else, an expression that is not a schedule included: it is shown as written.
    Other,
}

impl Form {
    /// The form as it is written out to the app — by the service in the list of routines and by the app's module for a
    /// schedule being typed: its name and its numbers by their names. One spelling for both.
    pub fn fields(&self) -> (&'static str, Vec<(&'static str, u32)>) {
        match *self {
            Form::Daily { hour, minute } => ("daily", vec![("hour", hour), ("minute", minute)]),
            Form::Weekdays { hour, minute } => ("weekdays", vec![("hour", hour), ("minute", minute)]),
            Form::Weekend { hour, minute } => ("weekend", vec![("hour", hour), ("minute", minute)]),
            Form::Hourly { minute } => ("hourly", vec![("minute", minute)]),
            Form::EveryMinutes { n } => ("every_minutes", vec![("n", n)]),
            Form::EveryHours { n } => ("every_hours", vec![("n", n)]),
            Form::Other => ("other", Vec::new()),
        }
    }
}

/// The form of a schedule expression. Only an expression that is a schedule has one: `0 25 * * *` is not "every day at
/// 25:00".
pub fn form(expr: &str) -> Form {
    if Cron::parse(expr).is_none() { return Form::Other; }
    let f: Vec<&str> = expr.split_whitespace().collect();
    // a number is read the way the fields read it (`+5` and `005` are five there), so a form says what will fire
    let num = |s: &str| s.parse::<u32>().ok();
    let step = |s: &str, max: u32| s.strip_prefix("*/").and_then(num).filter(|n| (1..=max).contains(n));
    match (f[0], f[1], f[2], f[3], f[4]) {
        (m, h, "*", "*", dow) if num(m).is_some() && num(h).is_some() => {
            let (hour, minute) = (num(h).unwrap_or(0), num(m).unwrap_or(0));
            match dow { "*" => Form::Daily { hour, minute }, "1-5" => Form::Weekdays { hour, minute }, "0,6" | "6,0" => Form::Weekend { hour, minute }, _ => Form::Other }
        }
        (m, "*", "*", "*", "*") if num(m).is_some() => Form::Hourly { minute: num(m).unwrap_or(0) },
        (m, "*", "*", "*", "*") => step(m, 59).map(|n| Form::EveryMinutes { n }).unwrap_or(Form::Other),
        (m, h, "*", "*", "*") if num(m) == Some(0) => step(h, 23).map(|n| Form::EveryHours { n }).unwrap_or(Form::Other),
        _ => Form::Other,
    }
}

/// Whether the wall clock showed the minute it shows at `t` (unix seconds) within the [`BACK_MIN`] minutes before: the clocks went back
/// in between, and this is that minute a second time — a schedule fires at it once, at the first (agents routines.rs `fires_at`).
pub fn shown_before(t: i64, wall: impl Fn(i64) -> Wall) -> bool {
    let now = wall(t);
    (1..=BACK_MIN).any(|k| t.checked_sub(k * 60).is_some_and(|p| wall(p) == now))
}

/// The wall clock at a unix time for a clock that is `offset_min` minutes ahead of UTC.
pub fn wall_at(unix: i64, offset_min: i32) -> Wall {
    let local = unix.saturating_add(offset_min as i64 * 60);
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    // the civil date of a day number (days since 1970-01-01), proleptic Gregorian: the algorithm of Howard Hinnant's
    // "chrono-Compatible Low-Level Date Algorithms" — the day within its era of 400 years, then the year, the day of the
    // year (from March 1) and the month within it; the year itself a schedule does not look at
    let doe = days.saturating_add(719_468).rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    Wall { minute: ((secs % 3_600) / 60) as u32, hour: (secs / 3_600) as u32, day: day as u32, month: month as u32, weekday: (days.rem_euclid(7) + 4).rem_euclid(7) as u32 }
}

/// A zone's offsets from UTC over a stretch of time: `(from unix seconds, minutes ahead of UTC)`, in the order of time.
/// The first entry also answers for every moment before it. The service fills it from its time-zone database for the
/// horizon a schedule is looked ahead (`agents/src/routines.rs zone_offsets`) — usually one entry, two when the clocks
/// change within it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Offsets(pub Vec<(i64, i32)>);

impl Offsets {
    /// The offset at a moment; UTC when the table is empty.
    pub fn at(&self, unix: i64) -> i32 {
        let mut off = match self.0.first() { Some(first) => first.1, None => return 0 };
        for (from, o) in &self.0 { if *from <= unix { off = *o } else { break } }
        off
    }
    pub fn wall(&self, unix: i64) -> Wall { wall_at(unix, self.at(unix)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unix seconds of a UTC date and time (days from civil, the inverse of the algorithm in `wall_at`).
    fn utc(y: i64, m: i64, d: i64, h: i64, mi: i64) -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        (era * 146_097 + doe - 719_468) * 86_400 + h * 3_600 + mi * 60
    }
    fn w(minute: u32, hour: u32, day: u32, month: u32, weekday: u32) -> Wall { Wall { minute, hour, day, month, weekday } }

    #[test]
    fn fields_and_matching() {
        let c = Cron::parse("0 3 * * *").unwrap();
        assert!(c.matches(&w(0, 3, 28, 9, 1)) && !c.matches(&w(1, 3, 28, 9, 1)));
        let wd = Cron::parse("30 9 * * 1-5").unwrap();
        assert!(wd.matches(&w(30, 9, 28, 9, 1)) && !wd.matches(&w(30, 9, 27, 9, 0)));
        let every = Cron::parse("*/15 * * * *").unwrap();
        assert!(every.matches(&w(45, 12, 1, 1, 4)) && !every.matches(&w(50, 12, 1, 1, 4)));
        assert!(Cron::parse("0 7 * * 7").unwrap().matches(&w(0, 7, 27, 9, 0)), "7 is Sunday too");
        for bad in ["a b c d e", "0 25 * * *", "0 3 * *", "0 3 * * * *", "", "60 * * * *", "* * 0 * *", "* * * 13 *", "* * * * 8", "5-1 * * * *", "*/0 * * * *", "1,,2 * * * *", "-1 * * * *", "1.5 * * * *"] {
            assert!(Cron::parse(bad).is_none(), "{bad:?} is not a schedule");
        }
        // day of month OR weekday when both are set
        let both = Cron::parse("0 0 1 * 1").unwrap();
        assert!(both.matches(&w(0, 0, 1, 10, 4)) && both.matches(&w(0, 0, 28, 9, 1)) && !both.matches(&w(0, 0, 29, 9, 2)));
        // lists, ranges with a step, a start with a step
        let mix = Cron::parse("5,10-20/5,50/4 * * * *").unwrap();
        for m in [5, 10, 15, 20, 50, 54, 58] { assert!(mix.matches(&w(m, 0, 1, 1, 0)), "{m}"); }
        for m in [0, 6, 25, 49, 51] { assert!(!mix.matches(&w(m, 0, 1, 1, 0)), "{m}"); }
        // a clock out of its range matches nothing and does not panic; neither does a huge step
        assert!(!c.matches(&w(60, 3, 28, 9, 1)) && !c.matches(&w(0, 24, 28, 9, 1)) && !c.matches(&w(0, 3, 32, 13, 9)));
        assert!(Cron::parse("*/4294967295 * * * *").unwrap().matches(&w(0, 0, 1, 1, 0)));
    }

    #[test]
    fn wall_clock_of_a_moment() {
        assert_eq!(wall_at(0, 0), w(0, 0, 1, 1, 4), "1970-01-01 was a Thursday");
        assert_eq!(wall_at(utc(2026, 9, 28, 23, 0), 240), w(0, 3, 29, 9, 2), "Dubai is four hours ahead: Tuesday");
        assert_eq!(wall_at(utc(2026, 9, 27, 7, 0), 0), w(0, 7, 27, 9, 0), "a Sunday");
        assert_eq!(wall_at(utc(2024, 2, 29, 12, 30), 0), w(30, 12, 29, 2, 4), "a leap day");
        assert_eq!(wall_at(utc(2026, 3, 1, 0, 0), -60), w(0, 23, 28, 2, 6), "behind UTC, the day before; not a leap year");
        assert_eq!(wall_at(utc(2000, 12, 31, 23, 59), 0), w(59, 23, 31, 12, 0));
        assert_eq!(wall_at(utc(2026, 1, 1, 0, 0), 345), w(45, 5, 1, 1, 4), "Kathmandu: a quarter-hour offset");
        assert_eq!(wall_at(-1, 0), w(59, 23, 31, 12, 3), "before 1970");
        // every day of four centuries: the date goes on by one, the weekday by one
        let (mut day, mut month, mut wd) = (1u32, 1u32, 6u32);   // 2000-01-01, a Saturday
        let mut year = 2000i64;
        let start = utc(2000, 1, 1, 0, 0);
        for i in 0..146_097i64 {
            assert_eq!(wall_at(start + i * 86_400, 0), w(0, 0, day, month, wd), "day {i}");
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            let len = match month { 2 => if leap { 29 } else { 28 }, 4 | 6 | 9 | 11 => 30, _ => 31 };
            day += 1; wd = (wd + 1) % 7;
            if day > len { day = 1; month += 1; if month > 12 { month = 1; year += 1; } }
        }
        // the extremes do not panic
        let _ = wall_at(i64::MAX, i32::MAX); let _ = wall_at(i64::MIN, i32::MIN);
    }

    #[test]
    fn next_firing_minute() {
        let c = Cron::parse("0 3 * * *").unwrap();
        let dubai = Offsets(vec![(0, 240)]);
        assert_eq!(c.next_after(utc(2026, 9, 28, 12, 0), |t| dubai.wall(t)), Some(utc(2026, 9, 28, 23, 0)), "three at night in Dubai is 23:00 UTC");
        assert_eq!(c.next_after(utc(2026, 9, 28, 23, 0), |t| dubai.wall(t)), Some(utc(2026, 9, 29, 23, 0)), "strictly after");
        assert_eq!(c.next_after(utc(2026, 9, 28, 22, 59) + 59, |t| dubai.wall(t)), Some(utc(2026, 9, 28, 23, 0)), "seconds are dropped");
        // Berlin over the end of summer time: 2026-10-25 01:00 UTC the clocks go from +2 to +1
        let berlin = Offsets(vec![(utc(2026, 10, 1, 0, 0), 120), (utc(2026, 10, 25, 1, 0), 60)]);
        assert_eq!(c.next_after(utc(2026, 10, 23, 12, 0), |t| berlin.wall(t)), Some(utc(2026, 10, 24, 1, 0)), "summer time, UTC+2");
        assert_eq!(c.next_after(utc(2026, 10, 24, 12, 0), |t| berlin.wall(t)), Some(utc(2026, 10, 25, 2, 0)), "the night of the change: three o'clock comes an hour later by UTC");
        assert_eq!(berlin.at(utc(2026, 9, 1, 0, 0)), 120, "before the table — its first entry");
        // the hour that happens twice fires once: 02:30 on the night the clocks go back is at the first, not again
        let half = Cron::parse("30 2 * * *").unwrap();
        assert_eq!(half.upcoming(utc(2026, 10, 24, 12, 0), 3, |t| berlin.wall(t)), vec![utc(2026, 10, 25, 0, 30), utc(2026, 10, 26, 1, 30), utc(2026, 10, 27, 1, 30)]);
        assert!(shown_before(utc(2026, 10, 25, 1, 30), |t| berlin.wall(t)) && !shown_before(utc(2026, 10, 25, 0, 30), |t| berlin.wall(t)) && !shown_before(utc(2026, 10, 25, 2, 0), |t| berlin.wall(t)));
        // half an hour back (Lord Howe: +11 to +10:30 at 15:00 UTC): 01:45 is shown twice, the second fires not
        let howe = Offsets(vec![(utc(2027, 4, 1, 0, 0), 660), (utc(2027, 4, 3, 15, 0), 630)]);
        assert_eq!(Cron::parse("45 1 * * *").unwrap().upcoming(utc(2027, 4, 3, 12, 0), 2, |t| howe.wall(t)), vec![utc(2027, 4, 3, 14, 45), utc(2027, 4, 4, 15, 15)]);
        // a schedule that never fires: the 30th of February
        let never = Cron::parse("0 0 30 2 *").unwrap();
        assert_eq!(never.next_after(utc(2026, 3, 1, 0, 0), |t| wall_at(t, 0)), None);
        assert!(never.upcoming(utc(2026, 3, 1, 0, 0), 3, |t| wall_at(t, 0)).is_empty());
        // a yearly one outside the horizon is not found, inside — is
        let yearly = Cron::parse("0 9 1 1 *").unwrap();
        assert_eq!(yearly.next_after(utc(2026, 9, 1, 0, 0), |t| wall_at(t, 0)), None);
        assert_eq!(yearly.upcoming(utc(2026, 12, 1, 0, 0), 3, |t| wall_at(t, 0)), vec![utc(2027, 1, 1, 9, 0)]);
        assert_eq!(Cron::parse("*/20 * * * *").unwrap().upcoming(utc(2026, 9, 28, 12, 5), 4, |t| wall_at(t, 0)), vec![utc(2026, 9, 28, 12, 20), utc(2026, 9, 28, 12, 40), utc(2026, 9, 28, 13, 0), utc(2026, 9, 28, 13, 20)]);
        assert!(c.upcoming(0, 0, |t| wall_at(t, 0)).is_empty());
        // a count of any size is safe: a schedule that never fires answers with nothing, at once
        assert!(never.upcoming(utc(2026, 3, 1, 0, 0), usize::MAX, |t| wall_at(t, 0)).is_empty());
        // the far ends of time do not panic
        assert_eq!(c.next_after(i64::MAX, |t| wall_at(t, 0)), None);
        let _ = c.next_after(i64::MIN, |t| wall_at(t, 0));
    }

    #[test]
    fn forms() {
        assert_eq!(form("0 3 * * *"), Form::Daily { hour: 3, minute: 0 });
        assert_eq!(form("  30   9 * * 1-5 "), Form::Weekdays { hour: 9, minute: 30 });
        assert_eq!(form("0 10 * * 0,6"), Form::Weekend { hour: 10, minute: 0 });
        assert_eq!(form("0 10 * * 6,0"), Form::Weekend { hour: 10, minute: 0 });
        assert_eq!(form("15 * * * *"), Form::Hourly { minute: 15 });
        assert_eq!(form("*/10 * * * *"), Form::EveryMinutes { n: 10 });
        assert_eq!(form("0 */6 * * *"), Form::EveryHours { n: 6 });
        assert_eq!(form("30 9 * * 1-5").fields(), ("weekdays", vec![("hour", 9), ("minute", 30)]));
        assert_eq!(form("*/10 * * * *").fields(), ("every_minutes", vec![("n", 10)]));
        assert_eq!(form("5 4 1 * *").fields(), ("other", vec![]));
        // numbers as the fields read them: a sign, leading zeros
        assert_eq!(form("+5 3 * * *"), Form::Daily { hour: 3, minute: 5 });
        assert_eq!(form("005 0012 * * *"), Form::Daily { hour: 12, minute: 5 });
        assert_eq!(form("*/05 * * * *"), Form::EveryMinutes { n: 5 });
        assert_eq!(form("00 */+6 * * *"), Form::EveryHours { n: 6 });
        for other in ["5 4 1 * *", "0 3 * * 1", "*/10 3 * * *", "30 */6 * * *", "0 3 * 6 *", "0 25 * * *", "60 3 * * *", "*/90 * * * *", "*/60 * * * *", "0 */24 * * *", "0 */30 * * *", "*/15,7 * * * *", "0 */6,12 * * *", "*/0 * * * *", "*/x * * * *", "-5 3 * * *", "", "every day"] {
            assert_eq!(form(other), Form::Other, "{other:?}");
        }
    }

    /// A schedule that never fires: a day of the month no month of the field has; a day of the week named fires in every month, as
    /// `matches` reads the two together.
    #[test]
    fn a_schedule_that_never_fires() {
        let ever = |e: &str| Cron::parse(e).unwrap().fires_ever();
        for e in ["0 9 31 2 *", "0 9 30 2 *", "0 9 31 4,6 *", "0 9 30-31 2 *", "0 9 31 4,6,9,11 *"] { assert!(!ever(e), "{e}"); }
        for e in ["0 9 29 2 *", "0 9 31 * *", "0 9 * * *", "0 9 31 2 1", "0 9 * 2 *", "0 9 31 2,3 *", "0 9 1-31 2 *", "0 9 31 2 */1"] { assert!(ever(e), "{e}"); }
        assert!(Cron::parse("0 9 31 2 1").unwrap().matches(&w(0, 9, 1, 2, 1)), "the 31st of February or a Monday: a Monday of February");
    }

    /// The fewest minutes between two firings (a bot's job runs no oftener than every 15 minutes: agents botjobs.rs): within an
    /// hour, across the turn of an hour, across midnight; a schedule that fires once an hour or rarer has none.
    #[test]
    fn the_fewest_minutes_between_two_firings() {
        let gap = |e: &str| Cron::parse(e).unwrap().min_gap();
        for (e, g) in [("*/15 * * * *", Some(15)), ("*/10 * * * *", Some(10)), ("* * * * *", Some(1)), ("0,20,40 9 * * *", Some(20)), ("55,5 9,10 * * *", Some(10)), ("55 23 * * *", None), ("55,5 0,23 * * 1", Some(10)),
            ("0 * * * *", Some(60)), ("0 9 * * *", None), ("0 9,10 * * *", Some(60)), ("30 9 20 1 *", None), ("0,30 */2 * * *", Some(30)), ("50 8,9 * * *", Some(60)), ("10,50 8 * * *", Some(40))] {
            assert_eq!(gap(e), g, "{e}");
        }
    }
}
