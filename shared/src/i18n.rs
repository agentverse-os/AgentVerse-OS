//! The texts of the services in the language of whoever reads them. A service writes a text in English — `t!("workspace {name} is not
//! running")`, `text!("…")` for a constant — and says it in the language of the request it answers; what nobody asked for (a message
//! to a phone, to Telegram) — in the language the owner used last.
//!
//! * The dictionaries are `i18n/<language>.json` of each service: the English text — its translation. A test of each (`check`)
//!   holds them whole: every text has its translations, with the same pieces put in.
//! * The language comes with a request: the pages keep the one chosen in the cookie `COOKIE`, the services hand it on to
//!   each other in the header `HEADER`. The one a page of the owner names is the owner's from then on; `ru;once` is of one answer alone.
//! * An error (`said!`) is kept in English too: the log is written in it, and the code that has to know an error by its words looks
//!   there (`told`, `opened`: a service of before gave no English and spoke Russian). A phrase another program may say as well — "not found" —
//!   is looked for in our own texts alone, never in what was put into them (`ours`). Where only what was said once is left (a store), `says`,
//!   `after` and `before` know a phrase in every language; `check` holds that the phrase is in the same texts in each of them.
//! * A word after a number is its forms in one text, `form(n, t!("file|files"))`: two of them in English and Spanish, three in
//!   Russian and Ukrainian.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt::{Display, Write};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;
use std::task::{Context, Poll};

pub use cloudos_i18n_macros::{said, t, text};

/// The language of a request between the services; the pages' cookie.
pub const HEADER: &str = "x-agentverse-lang";
pub const COOKIE: &str = "agentverse_lang";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Lang { En = 0, Ru = 1, Uk = 2, Es = 3 }
impl Lang {
    pub const ALL: [Lang; 4] = [Lang::En, Lang::Ru, Lang::Uk, Lang::Es];
    pub fn code(self) -> &'static str { match self { Lang::En => "en", Lang::Ru => "ru", Lang::Uk => "uk", Lang::Es => "es" } }
    /// `ru`, `ru-RU`, `ru_RU.UTF-8`; None — a language with no dictionary.
    pub fn of(s: &str) -> Option<Lang> {
        let s = s.trim();
        let end = s.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(s.len());
        Lang::ALL.into_iter().find(|l| s[..end].eq_ignore_ascii_case(l.code()))
    }
}

/// A language a request names, and whether it is the owner's word: what nobody asks for is said in it from then on. A script's, and one guessed
/// by the browser, are of their answer alone.
pub type Asked = (Lang, bool);
/// The language a request asks for: the header of a service, else the cookie of a page (`cookies` — the whole header).
pub fn asked(header: Option<&str>, cookies: Option<&str>) -> Option<Asked> {
    let of = |s: &str| Some((Lang::of(s)?, !s.contains(';')));
    header.and_then(of).or_else(|| cookies?.split(';').find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('=')).and_then(of))
}
/// … as the header names it to the next service.
pub fn header_of((l, own): Asked) -> &'static str {
    match (l, own) { (Lang::En, false) => "en;once", (Lang::Ru, false) => "ru;once", (Lang::Uk, false) => "uk;once", (Lang::Es, false) => "es;once", (l, true) => l.code() }
}

/// … and the one a browser prefers (`Accept-Language`), while the owner has used none yet: a page of before the languages names none.
pub fn preferred(accept: Option<&str>) -> Option<Asked> { if last().is_some() { return None } accept?.split(',').find_map(|p| Lang::of(p.split(';').next().unwrap_or(""))).map(|l| (l, false)) }

/// The language the owner used last; of the environment before there was one.
static OWNER: AtomicU8 = AtomicU8::new(u8::MAX);
static ENV: OnceLock<Lang> = OnceLock::new();
fn last() -> Option<Lang> { Some(OWNER.load(Ordering::Relaxed)).filter(|n| *n != u8::MAX).map(|n| Lang::ALL[n as usize & 3]) }
pub fn owner() -> Lang { last().unwrap_or_else(|| *ENV.get_or_init(of_env)) }
/// True — it was another one, or none yet.
pub fn set_owner(l: Lang) -> bool { OWNER.swap(l as u8, Ordering::Relaxed) != l as u8 }
/// The language of the environment: `AGENTVERSE_LANG`, then the system's own for a command in a terminal.
fn of_env() -> Lang { ["AGENTVERSE_LANG", "LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())).and_then(|v| Lang::of(&v)).unwrap_or(Lang::En) }

thread_local! { static NOW: Cell<Option<Asked>> = const { Cell::new(None) }; }
/// The language a text is said in now.
pub fn lang() -> Lang { NOW.with(Cell::get).map_or_else(owner, |n| n.0) }
/// The language of the request that is answered now: what a service names to the one it asks for it. None — it asks by itself, and nobody's
/// language is meant.
pub fn named() -> Option<Asked> { NOW.with(Cell::get) }
/// … else the owner's, for one that knows it from here alone.
pub fn known() -> Option<Asked> { named().or_else(|| last().map(|l| (l, true))) }
struct Back(Option<Asked>);
impl Drop for Back { fn drop(&mut self) { NOW.with(|n| n.set(self.0)); } }
/// `f` with its texts in `l`.
pub fn with<R>(l: Lang, f: impl FnOnce() -> R) -> R { set((l, false), f) }
fn set<R>(l: Asked, f: impl FnOnce() -> R) -> R { let _back = Back(NOW.with(|n| n.replace(Some(l)))); f() }
/// A future whose texts are in one language, on whatever thread it goes on. What it spawns speaks the owner's.
pub struct Within<F> { l: Asked, f: Pin<Box<F>> }
impl<F: Future> Future for Within<F> {
    type Output = F::Output;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> { let l = self.l; set(l, || self.f.as_mut().poll(cx)) }
}
pub fn within<F: Future>(l: Asked, f: F) -> Within<F> { Within { l, f: Box::pin(f) } }

type Map = HashMap<&'static str, &'static str>;
/// The dictionaries of a service, each read when its language is first spoken.
pub struct Words { src: [&'static str; 3], map: [OnceLock<Map>; 3] }
impl Words {
    pub const fn new(ru: &'static str, uk: &'static str, es: &'static str) -> Self { Words { src: [ru, uk, es], map: [OnceLock::new(), OnceLock::new(), OnceLock::new()] } }
    fn map(&self, l: Lang) -> Option<&Map> { let i = (l as usize).checked_sub(1)?; Some(self.map[i].get_or_init(|| pairs(self.src[i]).unwrap_or_default().into_iter().collect())) }
    /// The translation of `key`; itself — in English, or when it has none.
    pub fn get(&self, l: Lang, key: &'static str) -> &'static str { self.map(l).and_then(|m| m.get(key).copied()).unwrap_or(key) }
    /// A shell script — a constant `…_SH` — in the language of the moment: the lines it prints stand in it in English, as `«…»`.
    pub fn shell(&self, sh: &'static str) -> String {
        let (mut out, mut rest) = (String::with_capacity(sh.len()), sh);
        while let Some((before, (say, after))) = rest.split_once('«').and_then(|(b, r)| Some((b, r.split_once('»')?))) { out.push_str(before); out.push_str(self.get(lang(), say)); rest = after; }
        out + rest
    }
    /// Whether `text` holds the phrase, in whichever language it was said.
    pub fn says(&self, text: &str, phrase: &'static str) -> bool { Lang::ALL.into_iter().any(|l| text.contains(self.get(l, phrase))) }
    /// … a word of another service's text, or one too short to be held to the same texts.
    pub fn mentions(&self, text: &str, word: &'static str) -> bool { self.says(text, word) }
    /// … begins with it; what follows.
    pub fn after<'a>(&self, text: &'a str, phrase: &'static str) -> Option<&'a str> { Lang::ALL.into_iter().find_map(|l| text.strip_prefix(self.get(l, phrase))) }
    /// … ends with it; what is before.
    pub fn before<'a>(&self, text: &'a str, phrase: &'static str) -> Option<&'a str> { Lang::ALL.into_iter().find_map(|l| text.strip_suffix(self.get(l, phrase))) }
    /// Whether a refusal says the phrase, by its English; a service of before gave none, and spoke Russian.
    pub fn told(&self, en: &str, phrase: &'static str) -> bool { en.contains(phrase) || en.contains(self.get(Lang::Ru, phrase)) }
    /// … by one of our own texts it is made of, whatever was put into them: for a phrase another program may say as well.
    pub fn ours(&self, e: &Said, phrase: &'static str) -> bool { let ru = self.get(Lang::Ru, phrase); e.keys.iter().any(|k| k.contains(phrase)) || ru != phrase && e.en().contains(ru) }
    pub fn ours_any(&self, e: &Said, phrases: &[&'static str]) -> bool { phrases.iter().any(|p| self.ours(e, p)) }
    /// … begins with it.
    pub fn opened(&self, en: &str, phrase: &'static str) -> bool { en.starts_with(phrase) || en.starts_with(self.get(Lang::Ru, phrase)) }
    /// … is it and no more.
    pub fn is(&self, text: &str, phrase: &'static str) -> bool { Lang::ALL.into_iter().any(|l| text == self.get(l, phrase)) }
}

/// The form of a word after the number `n`: `forms` — `one|more`, or `one|few|many` where a language has three (1, 21 | 2–4, 22 | 5–20).
pub fn form(n: u64, forms: &str) -> &str {
    let i = match (forms.split('|').count(), n % 10, n % 100) { (3, 1, x) if x != 11 => 0, (3, 2..=4, x) if !(12..=14).contains(&x) => 1, (3, ..) => 2, _ => (n != 1) as usize };
    forms.split('|').nth(i).unwrap_or(forms)
}

pub fn tr(w: &Words, key: &'static str) -> &'static str { noted(key); w.get(lang(), key) }

// Which of our texts are said while somebody listens: an error is made of them, and what was put into them is another's.
thread_local! { static KEYS: RefCell<Option<Vec<&'static str>>> = const { RefCell::new(None) }; }
fn noted(key: &'static str) { KEYS.with(|k| if let Some(l) = k.borrow_mut().as_mut() { if !l.contains(&key) { l.push(key); } }) }
fn keyed<R>(f: impl FnOnce() -> R) -> (R, Vec<&'static str>) {
    let was = KEYS.with(|k| k.replace(Some(Vec::new())));
    let r = f();
    (r, KEYS.with(|k| k.replace(was)).unwrap_or_default())
}

/// A text with its pieces put in: `args` — in the order the English one names them.
pub fn fill(w: &Words, key: &'static str, args: &[&dyn Display]) -> String {
    noted(key);
    let l = lang();
    let tpl = w.get(l, key);
    let mut out = String::with_capacity(tpl.len() + args.len() * 12);
    let names = if l == Lang::En { Vec::new() } else { names(key) };
    let mut next = 0;
    each(tpl, |p| match p {
        Part::Text(s) => out.push_str(s),
        Part::Put(name) => {
            let at = if l == Lang::En || name.is_empty() { next += 1; next - 1 } else { place(&names, name) };
            if let Some(a) = args.get(at) { let _ = write!(out, "{a}"); }
        }
    });
    out
}
/// Which argument piece `name` of a translation is: by its name, or by its number among those in order.
fn place(names: &[&str], name: &str) -> usize {
    let bare = |s: &str| s.split(':').next().unwrap_or("").trim().to_string();
    if let Some(i) = names.iter().position(|n| *n == name) { return i }
    let b = bare(name);
    if let Some(i) = names.iter().position(|x| bare(x) == b) { return i }
    b.parse::<usize>().ok().and_then(|n| names.iter().enumerate().filter(|(_, x)| bare(x).is_empty()).nth(n)).map_or(usize::MAX, |(i, _)| i)
}
enum Part<'a> { Text(&'a str), Put(&'a str) }
fn each<'a>(s: &'a str, mut f: impl FnMut(Part<'a>)) {
    let mut rest = s;
    while let Some(i) = rest.find(['{', '}']) {
        if i > 0 { f(Part::Text(&rest[..i])); }
        let tail = &rest[i..];
        if tail.starts_with("{{") || tail.starts_with("}}") { f(Part::Text(&tail[..1])); rest = &tail[2..]; continue }
        match tail.find('}') {
            Some(j) if j > 0 => { f(Part::Put(&tail[1..j])); rest = &tail[j + 1..]; }
            _ => { f(Part::Text(&tail[..1])); rest = &tail[1..]; }
        }
    }
    if !rest.is_empty() { f(Part::Text(rest)); }
}
/// What is put into `s`, in order, with the formats.
pub fn names(s: &str) -> Vec<&str> { let mut v = Vec::new(); each(s, |p| if let Part::Put(n) = p { v.push(n) }); v }

/// The text of an error: in the language it was said in, and in English. It is shown in English where English is spoken — the log —, else
/// as it was said.
#[derive(Clone, Default)]
pub struct Said { now: String, en: Option<String>, keys: Vec<&'static str> }
impl Said {
    /// `f` says the text, in the language of the moment.
    pub fn of(f: impl Fn() -> String) -> Said {
        if lang() == Lang::En { let (now, keys) = keyed(&f); return Said { now, en: None, keys } }
        let now = f();
        let (en, keys) = keyed(|| with(Lang::En, &f));
        let en = Some(en).filter(|e| *e != now);
        Said { now, en, keys }
    }
    /// What another service said, with its English when it gave it.
    pub fn heard(now: String, en: Option<String>) -> Said { let en = en.filter(|e| *e != now); Said { now, en, keys: Vec::new() } }
    pub fn en(&self) -> &str { self.en.as_deref().unwrap_or(&self.now) }
    pub fn now(&self) -> &str { if lang() == Lang::En { self.en() } else { &self.now } }
    /// The same done to both: a prefix taken off, a text cut short.
    pub fn each(&self, f: impl Fn(&str) -> String) -> Said { Said { keys: self.keys.clone(), ..Said::heard(f(&self.now), self.en.as_deref().map(&f)) } }
    /// The English beside it, when that is another text.
    pub fn beside(&self) -> Option<&str> { self.en.as_deref() }
}
/// Two are the same when they say the same.
impl PartialEq for Said { fn eq(&self, o: &Said) -> bool { self.now() == o.now() } }
impl Eq for Said {}
impl Display for Said { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.keys.iter().for_each(|k| noted(k)); f.pad(self.now()) } }
impl std::fmt::Debug for Said { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { std::fmt::Debug::fmt(self.now(), f) } }
/// What is shown is this (a test's way to read a refusal; the code that has to know one looks at `en`).
impl PartialEq<str> for Said { fn eq(&self, s: &str) -> bool { self.now() == s } }
impl PartialEq<&str> for Said { fn eq(&self, s: &&str) -> bool { self.now() == *s } }
impl PartialEq<String> for Said { fn eq(&self, s: &String) -> bool { self.now() == s } }
impl From<String> for Said { fn from(now: String) -> Said { Said { now, en: None, keys: Vec::new() } } }
impl From<&str> for Said { fn from(s: &str) -> Said { s.to_string().into() } }
impl From<Text> for Said { fn from(t: Text) -> Said { Said::of(|| t.now().to_string()) } }
impl From<Said> for String { fn from(s: Said) -> String { if s.en.is_some() && lang() == Lang::En { s.en.unwrap_or_default() } else { s.now } } }

/// A text of a constant: what it says is looked up when it is read.
#[derive(Clone, Copy)]
pub struct Text { pub words: &'static Words, pub key: &'static str }
impl Text {
    pub fn now(self) -> &'static str { tr(self.words, self.key) }
    /// Whether `s` is this text, in whichever language it was said.
    pub fn is(self, s: &str) -> bool { self.words.is(s, self.key) }
    /// … is in it.
    pub fn within(self, s: &str) -> bool { self.words.says(s, self.key) }
}
impl std::ops::Deref for Text { type Target = str; fn deref(&self) -> &str { self.now() } }
impl AsRef<str> for Text { fn as_ref(&self) -> &str { self.now() } }
impl Display for Text { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.pad(self.now()) } }
impl std::fmt::Debug for Text { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { std::fmt::Debug::fmt(self.now(), f) } }
impl PartialEq<Text> for String { fn eq(&self, t: &Text) -> bool { t.is(self) } }
impl PartialEq<Text> for &str { fn eq(&self, t: &Text) -> bool { t.is(self) } }
impl PartialEq<Text> for str { fn eq(&self, t: &Text) -> bool { t.is(self) } }
impl PartialEq<Text> for Said { fn eq(&self, t: &Text) -> bool { self.en() == t.key || t.is(&self.now) } }
impl From<Text> for String { fn from(t: Text) -> String { t.now().to_string() } }
impl From<Text> for &'static str { fn from(t: Text) -> &'static str { t.now() } }

/// A flat JSON object of strings; None — it is not one.
fn pairs(src: &'static str) -> Option<Vec<(&'static str, &'static str)>> {
    let mut p = Reader { s: src, i: 0 };
    let mut out = Vec::new();
    p.take(b'{')?;
    if p.take(b'}').is_some() { return Some(out) }
    loop {
        let k = p.string()?;
        p.take(b':')?;
        out.push((k, p.string()?));
        if p.take(b',').is_none() { p.take(b'}')?; return Some(out) }
    }
}
struct Reader { s: &'static str, i: usize }
impl Reader {
    fn take(&mut self, c: u8) -> Option<()> {
        while self.s.as_bytes().get(self.i).is_some_and(u8::is_ascii_whitespace) { self.i += 1; }
        (self.s.as_bytes().get(self.i) == Some(&c)).then(|| self.i += 1)
    }
    fn string(&mut self) -> Option<&'static str> {
        self.take(b'"')?;
        let from = self.i;
        let end = from + self.s[from..].find(['"', '\\'])?;
        if self.s.as_bytes()[end] == b'"' { self.i = end + 1; return Some(&self.s[from..end]) }
        let (mut out, mut it) = (String::from(&self.s[from..end]), self.s[end..].char_indices());
        while let Some((at, c)) = it.next() {
            match c {
                '"' => { self.i = end + at + 1; return Some(Box::leak(out.into_boxed_str())) }
                '\\' => match it.next()?.1 {
                    'n' => out.push('\n'), 't' => out.push('\t'), 'r' => out.push('\r'), 'b' => out.push('\u{8}'), 'f' => out.push('\u{c}'),
                    'u' => { let h: String = (0..4).filter_map(|_| it.next()).map(|(_, c)| c).collect(); out.push(char::from_u32(u32::from_str_radix(&h, 16).ok()?)?) }
                    c => out.push(c),
                },
                c => out.push(c),
            }
        }
        None
    }
}

/// What a test of a service holds of its dictionaries: `sources` — every source file of it, `dicts` — the three files. What is wrong, a line each.
pub fn check(sources: &[String], dicts: [&'static str; 3]) -> Vec<String> {
    let mut bad = Vec::new();
    let mut all: [Vec<String>; 6] = Default::default();
    for s in sources { for (k, kind) in used(s) { let l = &mut all[kind as usize]; if !l.contains(&k) { l.push(k); } } }
    let lines: Vec<String> = sources.iter().flat_map(|s| printed(s)).collect();
    for l in &lines { if !all[0].contains(l) { all[0].push(l.clone()); } }
    let vars = |s: &str| { let mut v: Vec<String> = s.split('$').skip(1).map(|p| p.chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '(' | '{')).collect()).collect(); v.sort(); v };
    let [texts, says, whole, told, first, last] = all;
    let phrases: Vec<(String, u8)> = says.into_iter().map(|p| (p, 1)).chain(first.into_iter().map(|p| (p, 4))).chain(last.into_iter().map(|p| (p, 5))).collect();
    let there = |t: &str, p: &str, kind: u8| match kind { 4 => t.starts_with(p), 5 => t.ends_with(p), _ => t.contains(p) };
    for (i, src) in dicts.into_iter().enumerate() {
        let code = Lang::ALL[i + 1].code();
        let Some(ps) = pairs(src) else { bad.push(format!("{code}.json is not an object of strings")); continue };
        let map: HashMap<&str, &str> = ps.iter().copied().collect();
        if map.len() != ps.len() { bad.push(format!("{code}.json says something twice")); }
        for k in texts.iter().chain(phrases.iter().map(|p| &p.0)).chain(&whole).chain(told.iter().filter(|_| code == "ru")) {
            let Some(v) = map.get(k.as_str()) else { bad.push(format!("{code}: no translation of {k:?}")); continue };
            let (a, b) = (names(k), names(v));
            let plain = |l: &[&str]| { let mut n = 0; let mut o: Vec<String> = l.iter().map(|x| { let b = x.split(':').next().unwrap_or("").trim(); if b.is_empty() { n += 1; (n - 1).to_string() } else { b.to_string() } }).collect(); o.sort(); o.dedup(); o };
            if plain(&a) != plain(&b) { bad.push(format!("{code}: {k:?} puts in {a:?}, its translation {b:?}")); }
            if lines.contains(k) && (v.contains(['\'', '"', '`', '\\', '«', '»']) || vars(k) != vars(v)) { bad.push(format!("{code}: {k:?} is a line of a script, and {v:?} has quotes or other variables in it")); }
            let (f, g) = (k.matches('|').count(), v.matches('|').count());
            if f == 1 && !k.contains(" |") && g != if code == "es" { 1 } else { 2 } { bad.push(format!("{code}: {k:?} has the forms {v:?}")); }
        }
        for (k, _) in &ps { if !texts.iter().chain(phrases.iter().map(|p| &p.0)).chain(&whole).chain(&told).any(|t| t == k) { bad.push(format!("{code}: nothing says {k:?}")); } }
        // a phrase the code knows a text by is in the same texts in every language
        for (p, kind) in &phrases {
            let Some(pl) = map.get(p.as_str()) else { continue };
            for t in &texts {
                let Some(tl) = map.get(t.as_str()) else { continue };
                let (a, b) = (there(t, p, *kind), there(tl, pl, *kind));
                if a != b { bad.push(format!("{code}: {p:?} is {} {t:?} and {} {tl:?}", if a { "in" } else { "not in" }, if b { "in" } else { "not in" })); }
            }
        }
    }
    bad
}
/// The lines the scripts of a source print (`shell`).
fn printed(src: &str) -> Vec<String> {
    src.split("_SH: &str = r#\"").skip(1).filter_map(|s| s.split_once("\"#;")).flat_map(|(sh, _)| sh.split('«').skip(1).filter_map(|t| t.split_once('»')).map(|(say, _)| say.to_string()).collect::<Vec<_>>()).collect()
}
/// The texts a source says (`t!`, `text!`, `said!`: 0) and the phrases it looks for: in a text of any language (`says` of `WORDS`: 1; its beginning,
/// `after`: 4; its end, `before`: 5), as the whole of it or as a word of somebody else's text (`is`, `mentions`: 2), in a refusal (`told`, `ours`, `opened`: 3; a list of them, `ours_any`: 6 here, 3 in what comes of it).
fn used(src: &str) -> Vec<(String, u8)> {
    let mut out = Vec::new();
    let b = src.as_bytes();
    let name = |i: usize| i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
    for (mark, kind) in [("t!(", 0), ("text!(", 0), ("said!(", 0), ("WORDS.says(", 1), ("WORDS.after(", 4), ("WORDS.before(", 5), ("WORDS.is(", 2), ("WORDS.mentions(", 2), ("WORDS.told(", 3), ("WORDS.ours(", 3), ("WORDS.ours_any(", 6), ("WORDS.opened(", 3)] {
        for (i, _) in src.match_indices(mark) {
            if name(i) { continue }
            let mut at = i + mark.len();
            if kind > 0 && b.get(at) != Some(&b'"') {
                // the phrase is the second argument: past a comma of this call
                let mut d = 0;
                loop { match b.get(at) { None => break, Some(b'(' | b'[' | b'{') => d += 1, Some(b')' | b']' | b'}') => d -= 1, Some(b',') if d == 0 => { at += 1; break } Some(b'"') => { at += 1; while at < b.len() && b[at] != b'"' { at += if b[at] == b'\\' { 2 } else { 1 }; } } _ => {} } at += 1; }
            }
            while b.get(at).is_some_and(|c| c.is_ascii_whitespace() || kind == 6 && matches!(c, b'&' | b'[')) { at += 1; }
            if b.get(at) != Some(&b'"') { continue }
            let (mut k, mut it) = (String::new(), src[at + 1..].chars().peekable());
            while let Some(c) = it.next() {
                match c {
                    // (a list of them: to the end of it)
                    '"' if kind == 6 => { out.push((std::mem::take(&mut k), 3)); while it.peek().is_some_and(|c| c.is_whitespace() || *c == ',') { it.next(); } if it.next() != Some('"') { break } }
                    '"' => { out.push((k, kind)); break }
                    '\\' => match it.next() {
                        Some('n') => k.push('\n'), Some('t') => k.push('\t'), Some('r') => k.push('\r'), Some('0') => k.push('\0'),
                        Some('u') => { it.next(); let h: String = std::iter::from_fn(|| it.next().filter(|c| *c != '}')).collect(); k.extend(u32::from_str_radix(&h, 16).ok().and_then(char::from_u32)) }
                        Some('\n') => while it.peek().is_some_and(|c| c.is_whitespace()) { it.next(); },
                        Some(c) => k.push(c), None => break,
                    },
                    c => k.push(c),
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    static W: Words = Words::new(
        r#"{ "none": "нет", "{n} of {total:.2} in {place}": "в {place}: {n} из {total:.2}", "{} then {}": "{1} после {0}", "{1} of {0:.1}": "из {0} — {1}", "file|files": "файл|файла|файлов", "a \"{x}\"\nline": "строка\n\u00ab{x}\u00bb", "core {code}: {words}": "ядро {code}: {words}", "core {code}": "ядро {code}" }"#,
        r#"{ "none": "немає" }"#, "not a dictionary");

    #[test]
    fn a_text_is_said_in_the_language_it_is_read_in() {
        let say = || (tr(&W, "none"), fill(&W, "{n} of {total:.2} in {place}", &[&3, &format_args!("{:.2}", 4.5), &"here"]), fill(&W, "{} then {}", &[&"a", &"b"]));
        assert_eq!(with(Lang::En, say), ("none", "3 of 4.50 in here".into(), "a then b".into()));
        assert_eq!(with(Lang::Ru, say), ("нет", "в here: 3 из 4.50".into(), "b после a".into()));
        assert_eq!(with(Lang::Uk, say).0, "немає");
        assert_eq!([Lang::En, Lang::Ru].map(|l| with(l, || fill(&W, "{1} of {0:.1}", &[&"b", &format_args!("{:.1}", 4.0)]))), ["b of 4.0", "из 4.0 — b"], "by their numbers");
        assert_eq!(with(Lang::Uk, say).1, "3 of 4.50 in here", "no translation: the English one");
        assert_eq!(with(Lang::Es, say).0, "none", "a dictionary that is none");
        assert_eq!(with(Lang::Ru, || fill(&W, "a \"{x}\"\nline", &[&"{n}"])), "строка\n«{n}»", "what is put in is not looked into");
    }

    #[test]
    fn a_word_has_the_form_its_number_asks_for() {
        let of = |l, ns: &[u64]| ns.iter().map(|n| with(l, || form(*n, tr(&W, "file|files")).to_string())).collect::<Vec<_>>().join(" ");
        assert_eq!(of(Lang::Ru, &[1, 2, 5, 11, 12, 21, 22, 25, 111, 0]), "файл файла файлов файлов файлов файл файла файлов файлов файлов");
        assert_eq!(of(Lang::En, &[1, 2, 21, 0]), "file files files files");
    }

    #[test]
    fn a_script_prints_its_lines_in_the_language() {
        const A_SH: &str = "if [ -z \"$x\" ]; then echo '«none»'; fi; echo \"«what: $x»\" > f";
        assert_eq!(with(Lang::Ru, || W.shell(A_SH)), "if [ -z \"$x\" ]; then echo 'нет'; fi; echo \"what: $x\" > f");
        let bad = check(&["const A_SH: &str = r#\"echo '«no file of $name»'\"#;".to_string()], [r#"{ "no file of $name": "нет файла $name" }"#, r#"{ "no file of $name": "немає файла" }"#, r#"{ "no file of $name": "no hay 'archivo' $name" }"#]);
        assert!(bad.len() == 2 && bad[0].starts_with("uk:") && bad[1].starts_with("es:"), "{bad:?}");
    }

    #[test]
    fn a_language_holds_within_its_own_and_goes_back() {
        with(Lang::Ru, || { assert_eq!(lang(), Lang::Ru); with(Lang::Es, || assert_eq!(lang(), Lang::Es)); assert_eq!(lang(), Lang::Ru); });
        let (a, b) = (std::cell::RefCell::new(Vec::new()), std::cell::Cell::new(false));
        // a future that waits once: another one speaks in between, on the same thread
        let once = std::future::poll_fn(|cx| if b.replace(true) { Poll::Ready(()) } else { cx.waker().wake_by_ref(); Poll::Pending });
        let mut f = Box::pin(within((Lang::Uk, true), async { a.borrow_mut().push(lang()); once.await; a.borrow_mut().push(lang()); }));
        let mut cx = Context::from_waker(std::task::Waker::noop());
        with(Lang::Es, || { assert!(f.as_mut().poll(&mut cx).is_pending()); assert_eq!(lang(), Lang::Es); assert!(f.as_mut().poll(&mut cx).is_ready()); assert_eq!(lang(), Lang::Es); });
        assert_eq!(*a.borrow(), [Lang::Uk, Lang::Uk]);
    }

    #[test]
    fn an_error_is_known_by_its_english() {
        let inner = with(Lang::Ru, || Said::of(|| tr(&W, "none").to_string()));
        let outer = with(Lang::Ru, || Said::of(|| fill(&W, "core {code}: {words}", &[&404, &format_args!("{inner}")])));
        assert_eq!((outer.en(), outer.beside(), with(Lang::Ru, || outer.to_string()), with(Lang::En, || format!("{outer}"))), ("core 404: none", Some("core 404: none"), "ядро 404: нет".into(), "core 404: none".into()));
        assert_eq!(with(Lang::Uk, || outer.to_string()), "ядро 404: нет", "as it was said");
        let plain = with(Lang::En, || Said::of(|| tr(&W, "none").to_string()));
        assert_eq!((plain.beside(), plain.en(), with(Lang::Ru, || String::from(plain.clone()))), (None, "none", "none".into()));
        static T: Text = Text { words: &W, key: "none" };
        assert!(inner == T && *"немає" == T && String::from("none") == T && !(outer == T), "a text of a constant is known in every language");
        assert_eq!(Said::heard("нет".into(), Some("none".into())).en(), "none");
    }

    /// "not found" of a text of ours is known; the same words of another program, put into a text of ours, are not. A service of before spoke Russian.
    #[test]
    fn our_texts_are_told_from_what_is_put_into_them() {
        static O: Words = Words::new(r#"{ "project {name} not found": "проект {name} не найден", "it failed: {why}": "не вышло: {why}", "not found": "не найден" }"#, "{}", "{}");
        for l in Lang::ALL {
            with(l, || {
                let (name, why) = ("x", "claude: command not found");
                let (ours, theirs) = (Said::of(|| fill(&O, "project {name} not found", &[&name])), Said::of(|| fill(&O, "it failed: {why}", &[&why])));
                assert!(O.ours(&ours, "not found") && !O.ours(&theirs, "not found") && theirs.en().contains("not found"), "{l:?}");
                // … in an error around it, and cut short on its way
                let around = Said::of(|| fill(&O, "it failed: {why}", &[&ours]));
                assert!(O.ours(&around, "not found") && O.ours(&around.each(|t| t.chars().take(9).collect()), "not found"), "{l:?}");
                assert!(!O.ours(&Said::from("command not found"), "not found") && O.ours(&Said::from("agentd: 500 — чат не найден"), "not found"));
            });
        }
    }

    #[test]
    fn a_request_names_its_language() {
        assert_eq!(asked(None, Some("a=b; agentverse_lang=uk; c=d")), Some((Lang::Uk, true)));
        assert_eq!(asked(Some("es"), Some("agentverse_lang=uk")), Some((Lang::Es, true)), "a service's word first");
        assert_eq!(asked(Some("es;once"), Some("agentverse_lang=uk")), Some((Lang::Es, false)), "of this answer alone");
        for l in Lang::ALL { for own in [true, false] { assert_eq!(asked(Some(header_of((l, own))), None), Some((l, own)), "as it is handed on"); } }
        assert_eq!(asked(Some("de"), None), None);
        assert_eq!([Some("de-DE, uk;q=0.8, en;q=0.5"), Some("fr"), None].map(preferred), [Some((Lang::Uk, false)), None, None], "what a browser prefers, while nobody has named any");
        assert_eq!(asked(None, Some("x_agentverse_lang=uk; agentverse_language=ru")), None);
        assert_eq!(["ru", "ru-RU", "ru_RU.UTF-8", "RU", "C.UTF-8", "", "rus"].map(Lang::of), [Some(Lang::Ru), Some(Lang::Ru), Some(Lang::Ru), Some(Lang::Ru), None, None, None]);
    }

    #[test]
    fn a_phrase_is_known_in_every_language() {
        for l in [Lang::En, Lang::Ru] {
            let t = with(l, || fill(&W, "core {code}: {words}", &[&404, &"x"]));
            assert!(W.says(&t, "core {code}") || t.contains("404"));
        }
        assert!(W.says("ответа нет", "none") && W.says("there is none", "none") && W.says("немає", "none") && !W.says("да", "none"));
        assert_eq!((W.after("нет: почему", "none"), W.before("совсем нет", "none"), W.is("немає", "none"), W.is("нету", "none")), (Some(": почему"), Some("совсем "), true, false));
    }

    #[test]
    fn a_dictionary_is_held_to_its_texts() {
        let src = vec![r#"let a = t!("none"); let b = t!("{n} of {total:.2} in {place}", n = f(1, 2)); format!("{x}"); const C: Text = text!("a \"{x}\"\nline"); if WORDS.says(&g(x, "y"), "core {code}") {}"#.to_string()];
        let d = [W.src[0], r#"{ "none": "немає", "{n} of {total:.2} in {place}": "{n} {total}", "a \"{x}\"\nline": "{x}", "core {code}": "ядро {code}" }"#, r#"{ "none": "no" }"#];
        let bad = check(&src, d).join("\n");
        for w in ["ru: nothing says \"{} then {}\"", "ru: nothing says \"core {code}: {words}\"", "uk: \"{n} of {total:.2} in {place}\" puts in", "es: no translation of \"a \\\"{x}\\\"\\nline\""] { assert!(bad.contains(w), "{w}\n{bad}"); }
        assert!(!bad.contains("\"none\""), "{bad}");
        let bad = check(&[r#"t!("the bot is paused"); t!("the chat is paused"); WORDS.says(w, "is paused")"#.to_string()],
            [r#"{ "the bot is paused": "бот на паузе", "the chat is paused": "чат приостановлен", "is paused": "на паузе" }"#, "{}", "{}"]).join("\n");
        let bad_list = check(&[r#"if WORDS.ours_any(&said, &["one thing",
                "another"]) {}"#.to_string()], [r#"{ "one thing": "одно" }"#, "{}", "{}"]);
        assert_eq!(bad_list, [r#"ru: no translation of "another""#], "every phrase of a list");
        assert!(bad.contains("ru: \"is paused\" is in \"the chat is paused\" and not in \"чат приостановлен\"") && !bad.contains("the bot is paused\" and not in"), "{bad}");
    }
}
