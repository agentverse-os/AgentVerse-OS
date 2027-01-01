//! Which files an answer of a bot hands over: the rule of the page in the service. What stands as tiles under an answer in the app goes behind it into a messenger,
//! and what does not — a source, a setting, a paper of the project — goes nowhere. The page has it in answerFiles.ts (the names in the words, what of them is
//! handed over), answerWhere.ts (which file a name means) and turnFiles.ts (what the calls of the turn wrote); the names have one table of examples for both,
//! agents/ui/src/lib/answerFiles.cases.json. A change of the rule is made in both.
//!
//! Nothing here reads a journal or a disk by itself: the events of the turn are pushed (`Turn::push`), a folder is read by whoever brings `Disk`. Which file a name means is told as far as it can be had cheaply: by the calls of this turn, by where the chat stands, by a whole path that was said, by the words of a
//! worker — what the chat did before is not read for it.
use futures_util::future::BoxFuture;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::LazyLock;

/// By a link, in backticks, in plain words, as a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How { Link, Code, Text, Image }
/// A name of a file in an answer: `/…`, `~/…`, or from a folder that has to be known. `place` — it leads into the file, to a line or a heading; `dir` — it was written as a folder; `more` — it stands in plain words and may have begun earlier: its longer readings, the longest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Name { pub how: How, pub path: String, #[serde(default)] pub place: bool, #[serde(default)] pub dir: bool, #[serde(default)] pub more: Vec<String> }

// ---------- what a file is, by the end of its name ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind { /// a document, a table, a picture, a sound, a video, an archive, an installer, data: made to be taken
    Result, /// a source, a setting
    Code, Other }
const RESULTS: &str = "png jpg jpeg gif webp avif bmp svg ico heic heif tif tiff psd eps xcf ai cdr fig sketch drawio vsdx excalidraw mp3 wav ogg oga opus m4a flac aac aiff mid midi wma m3u mp4 mov mkv webm avi m4v mpg mpeg wmv 3gp zip 7z rar tar gz tgz bz2 tbz2 xz txz zst lz4 html htm mhtml \
pdf doc docx docm odt rtf pages epub mobi azw3 fb2 djvu xps ppt pptx ppsx odp msg xls xlsx xlsm xlsb ods numbers csv tsv parquet feather md markdown txt apk aab ipa exe msi msix dmg pkg deb rpm appimage flatpak snap iso img jar vsix crx xpi \
geojson kml kmz gpx ics vcf eml srt vtt ass sqlite sqlite3 db mdb accdb dbf ipynb h5 npy npz pkl onnx safetensors gguf bin hex stl step stp obj fbx 3mf glb gltf gcode dxf dwg blend ttf otf woff woff2 ovpn torrent patch diff";
const CODE: &str = "ts tsx mts cts js jsx mjs cjs json jsonc json5 jsonl ndjson vue svelte astro css scss sass less styl py pyi pyx rb rs go java kt kts scala groovy gradle c h cc cpp cxx hpp hh m mm swift cs fs vb php pl pm lua r jl dart ex exs erl hs elm clj cljs edn el ml mli nim zig v sv vhd sol asm s wat wasm \
sh bash zsh fish ps1 psm1 bat cmd yml yaml toml ini cfg conf config env properties xml xsl xsd plist sql graphql gql proto thrift prisma tf tfvars hcl nix cmake mk dockerfile lock sum mod log tex bib rst adoc tmpl tpl hbs ejs pug jinja j2 njk mdx service timer socket desktop rules pem crt cer key pub so dll dylib map bak example sample template";
static RESULT_ENDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| RESULTS.split_whitespace().collect());
static CODE_ENDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| CODE.split_whitespace().collect());
macro_rules! re { ($name:ident, $re:expr) => { static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($re).expect("a rule of answerFiles.ts")); } }
// (the files of a project known by their whole name)
re!(NAMES, r"^(?:(?:[Mm]ake|[Dd]ocker|Container|Jenkins|Proc|Gem|Rake|Vagrant|Brew|[Jj]ust|Caddy|Pip)file|LICEN[SC]E|COPYING|NOTICE|README|CHANGELOG|AUTHORS|CODEOWNERS|VERSION|\.(?:env|git\w+|npmrc|nvmrc|editorconfig|prettier\w*|eslint\w*|babelrc|dockerignore|bashrc|zshrc|profile|gitlab-ci)(?:\.[\w.-]+)?)$");
// (the papers of a project: a report is .md or .txt too, these are its settings and its own reading)
re!(PAPERS, r"(?i)^(?:readme|changelog|contributing|license|licence|copying|notice|code_of_conduct|security|authors|maintainers|claude(?:\.local)?|agents|gemini|memory|skill|requirements[\w-]*|constraints|cmakelists|robots|humans|llms(?:-full)?)(?:[._-][a-z-]{2,7})?\.(?:md|markdown|txt)$");

/// The last step of a path.
pub fn last(path: &str) -> &str { path.rsplit('/').find(|s| !s.is_empty()).unwrap_or("") }
/// The end of a name, without its dot; empty — it has none that could be one (`v1.2.3`, `.env`, `2.5`).
fn end_of(name: &str) -> String {
    let Some((stem, e)) = name.rsplit_once('.') else { return String::new() };
    if stem.is_empty() || stem.ends_with('.') || !(1..=10).contains(&e.len()) || !e.bytes().all(|b| b.is_ascii_alphanumeric()) || !e.bytes().any(|b| b.is_ascii_alphabetic()) { String::new() } else { e.to_lowercase() }
}
pub fn kind_of(name: &str) -> Kind { let e = end_of(name); if RESULT_ENDS.contains(e.as_str()) { Kind::Result } else if CODE_ENDS.contains(e.as_str()) || NAMES.is_match(name) || PAPERS.is_match(name) { Kind::Code } else { Kind::Other } }
fn known(name: &str) -> bool { kind_of(name) != Kind::Other }
/// … of a thing that is made to be taken, by its end: no source, no setting, nothing unknown.
pub fn is_result(path: &str) -> bool { kind_of(last(path)) == Kind::Result }
/// … and of one that keeps somebody's data: a base a program writes into as it works, a letter, the cards of people, the profile of a VPN; and a packed copy of one (`app.db.gz`).
pub fn keeps_data(path: &str) -> bool {
    let is = |n: &str| matches!(end_of(n).as_str(), "sqlite" | "sqlite3" | "db" | "mdb" | "accdb" | "dbf" | "eml" | "msg" | "vcf" | "ovpn");
    let name = last(path);
    is(name) || name.rsplit_once('.').is_some_and(|(n, e)| matches!(e.to_lowercase().as_str(), "gz" | "bz2" | "xz" | "zst" | "lz4" | "zip" | "7z" | "rar") && is(n))
}

// ---------- a path, read out of a word ----------

/// Longer than this nothing is a path of a file.
const LONG: usize = 1024;
// (`:12`, `:12-40`, `#L12`, `app.ts(12,5)`, `…md#heading`: a place in the file, no part of its name)
re!(LINE, r"(?i):l?\d+(?:[:,.]\d+)*(?:[-–—]l?\d+(?:[:.]\d+)?)?$");
re!(MARK, r"(?i)#l?\d+(?:[c:.]\d+)?(?:[-–—]l?\d+(?:[c:.]\d+)?)?$");
re!(CELL, r"(?i)(\.[a-z]\w{0,9})\(\d+(?:, ?\d+)?\)$");
re!(HEADING, r"(?i)(\.[a-z][a-z\d]{0,9})#[^/#]*$");
// (a command in backticks: its last word may well be a file, all of it is none)
re!(COMMAND, r"^(?:\$|[\w.-]*(?:python|node|php|ruby|perl)[\d.]*|sudo|cat|cd|ls|cp|mv|rm|mkdir|touch|git|gh|npm|npx|pnpm|yarn|bun|bunx|deno|pip3?|uv|cargo|rustc|go|make|cmake|docker|podman|kubectl|bash|sh|zsh|curl|wget|open|xdg-open|code|vim?|nano|less|head|tail|e?grep|rg|sed|awk|find|tar|unzip|zip|chmod|chown|source|export|echo|pytest|java|ssh|scp|rsync|systemctl|ffmpeg|convert|magick|pandoc|diff|wc|du|df|import|from|const|let|return|new|await|SELECT|select)\s");
re!(DOMAIN, r"(?i)^(?:[\w-]+\.)+(?:com|org|net|io|dev|ru|ua|es|app|ai|co|me|info|edu|gov|cloud|site|online|tech|xyz|gg|sh|uk|de|fr|eu|su|local|рф)(?::\d+)?(?:/|$)");
re!(ROOTS, r"^/(?:app|bin|boot|data|etc|home|lib|media|mnt|opt|root|run|srv|tmp|usr|var|work|workspace)/?$");
re!(ROUTES, r"(?i)^/(?:api|v\d+|rest|graphql|webhooks?|\.well-known)(?:/|$)");
re!(PHRASES, r"(?i)^(?:n/a|and/or|или/и|и/или|w/o|y/n|yes/no|on/off|i/o|r/w|read/write|tcp/ip|ci/cd|ui/ux|ux/ui|a/b|true/false|client/server|he/she|s/he|або/і|і/або|o/y|y/o|км/ч|км/год|km/h)$");
re!(QUOTED, r#"^(?:"([^"]+)"|'([^']+)'|«([^»]+)»|“([^”]+)”)$"#);
re!(NOWHERE, r"^(?:/(?:dev|proc|sys)(?:/|$)|~[^/]|~/?$|[sy]/.*/[gimx]*$|\$\w+/)");
re!(MASKS, r"^[\d.,:/-]+$");
re!(PACKAGE, r"^@[\w.-]+(?:/|$)");
re!(SCHEME, r"(?i)^[a-z][a-z\d+.-]*:");
re!(TYPES, r"^(?:(?:application|audio|font|image|message|model|multipart|text|video)/[\w.+-]+|(?:origin|upstream|refs|remotes)/.*)$");
re!(CALLS, r"^(?:-|\w+=|this\.|(?:console|Math|logger)\.log$|process\.env$)");
re!(OPTION, r"\s--?\w|&&|\(\)|=>");
re!(LISTED, r"[,;]\s");
re!(DOUBTS, r"[,;:]\s");
re!(ANY_END, r"(?i)[^.]\.[a-z]\w{0,15}$");
re!(ONE_STEP, r"^/[^/]+/?$");
re!(PERCENT, r"(?i)(?:%[\da-f]{2})+");

/// A name in backticks its end alone speaks for (`Estimate, version 2.xlsx`, and `mv a.pdf b.pdf` as well): it is looked for where the chat stands, and nowhere
/// else.
fn doubtful(path: &str) -> bool { COMMAND.is_match(path) || DOUBTS.is_match(path) }
/// What a link, or a `file://`, writes as `%20`; a `%` of the name itself stays.
fn decode(s: &str) -> String {
    PERCENT.replace_all(s, |c: &regex::Captures| { let b: Vec<u8> = c[0].split('%').skip(1).filter_map(|h| u8::from_str_radix(h, 16).ok()).collect(); String::from_utf8(b).unwrap_or_else(|_| c[0].to_string()) }).into_owned()
}
/// `.`, empty segments and `..` are resolved; None — it climbs out of the root or of home, or nothing is left of it. (No name is longer than 255 bytes.)
pub fn tidy(p: &str) -> Option<String> {
    let from = if p.starts_with("~/") { "~/" } else if p.starts_with('/') { "/" } else { "" };
    let mut out: Vec<&str> = Vec::new();
    for s in p[from.len()..].split('/').filter(|s| !s.is_empty() && *s != ".") {
        if s.len() > 255 { return None }
        if s != ".." { out.push(s); } else if out.last().is_some_and(|l| *l != "..") { out.pop(); } else if !from.is_empty() { return None } else { out.push(s); }
    }
    (out.last().is_some_and(|l| *l != "..")).then(|| format!("{from}{}", out.join("/")))
}
fn many(s: &str, c: char) -> usize { s.chars().filter(|x| *x == c).count() }
/// Without what stands behind a path and is no part of it: the end of a sentence, a bracket that was opened before it.
fn bare(mut s: &str) -> &str {
    loop {
        let Some(c) = s.chars().next_back() else { return s };
        let open = match c { ')' => '(', ']' => '[', '}' => '{', '»' => '«', '”' => '“', '’' => '‘', _ => '\0' };
        let off = matches!(c, ',' | ';' | ':' | '!' | '?' | '…') || c == '.' && !matches!(s.rsplit('/').next(), Some("." | "..")) || open != '\0' && many(s, open) < many(s, c) || matches!(c, '"' | '\'') && many(s, c) % 2 == 1;
        if !off { return s }
        s = &s[..s.len() - c.len_utf8()];
    }
}
/// `file:///…`, and `sandbox:/…`, `computer:///…` — how the models of the chats with a workshop of their own were taught to hand a file over: the absolute path behind it.
fn schemed(s: &str) -> Option<&str> {
    let (scheme, rest) = s.split_once(':')?;
    if !["file", "sandbox", "computer"].iter().any(|x| scheme.eq_ignore_ascii_case(x)) { return None }
    let two = rest.strip_prefix("//");
    [two.and_then(|r| r.get(..9).filter(|h| h.eq_ignore_ascii_case("localhost")).map(|_| &r[9..])), two, Some(rest)].into_iter().flatten().find(|r| r.starts_with('/') || r.starts_with("~/"))
}
fn never(s: &str) -> bool { s.contains(|c: char| matches!(c, '\\' | '*' | '?' | '<' | '>' | '|' | '`' | '^' | '{' | '}' | '…' | '\u{7f}') || c < ' ') || ["...", "$(", "::"].iter().any(|x| s.contains(x)) }
fn own(s: &str) -> bool { s.starts_with('/') || s.starts_with("~/") }

/// What is written so, when all of it is a path (answerFiles.ts `named`).
fn named(raw: &str, how: How) -> Option<Name> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().count() > LONG { return None }
    let quoted = QUOTED.captures(raw).and_then(|c| c.iter().skip(1).flatten().next().map(|m| m.as_str().trim()));
    let s = quoted.unwrap_or(raw);
    let file = schemed(s);
    let (mut s, link, mut place) = (file.unwrap_or(s).to_string(), matches!(how, How::Link | How::Image), false);
    if link || file.is_some() { let cut = s.find(['?', '#']); place = cut.is_some_and(|i| s[i..].starts_with('#')); if let Some(i) = cut { s.truncate(i); } s = decode(&s); }
    let mut s = bare(&s).to_string();
    let line = [LINE.find(&s).map(|m| m.start()), MARK.find(&s).map(|m| m.start()), CELL.captures(&s).map(|c| c.get(1).unwrap().end()), HEADING.captures(&s).map(|c| c.get(1).unwrap().end())].into_iter().flatten().min();
    if let Some(i) = line { place = true; s = bare(&s[..i]).to_string(); }
    for h in ["$HOME/", "${HOME}/"] { if let Some(r) = s.strip_prefix(h) { s = format!("~/{r}"); break } }
    if s.is_empty() || never(&s) || s.starts_with("//") { return None }
    let (own, name) = (own(&s), last(&s).to_string());
    // (in backticks, with no folder before it, what ends as a result does is a name whatever it looks like: `new report.pdf`, `Report:
    // totals.pdf`)
    let sure = how == How::Code && !s.contains('/') && is_result(&name);
    let root = s.strip_prefix('/').map(|r| r.split('/').next().unwrap_or(""));
    if NOWHERE.is_match(&s) || root.is_some_and(|r| r.is_empty() || !r.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ' ' | '-'))) || ROUTES.is_match(&s) || PHRASES.is_match(&s) { return None }
    if !own {
        // (a time, a ratio, a version, a date, an address with a mask; what has a scheme, or a port behind its host; the packages of npm)
        if MASKS.is_match(&s) || PACKAGE.is_match(&s) || !sure && if link { SCHEME.is_match(&s) } else { s.contains(':') } || DOMAIN.is_match(&s) && !(known(&name) && !s.contains('/') && how != How::Text) { return None }
        if !known(&name) && TYPES.is_match(&s) { return None }
    }
    let spaced = |t: &str| t.contains(char::is_whitespace);
    if !link {
        if CALLS.is_match(&s) || OPTION.is_match(&s) || !sure && (LISTED.is_match(&s) || COMMAND.is_match(&s)) { return None }
        // (a name of several words is a file when its end says so. In backticks a word alone may have any end)
        let first = || { let from = s.char_indices().nth(2).map_or(s.len(), |x| x.0); s[from..].find('/').map_or(s.as_str(), |i| &s[..from + i + 1]) };
        if spaced(&s) && !(known(&name) || s.ends_with('/') || own && how == How::Code && !spaced(first())) { return None }
        if !own && !s.contains('/') && !known(&name) && !(how == How::Code && ANY_END.is_match(&s)) { return None }
        if ONE_STEP.is_match(&s) && !known(&name) && !(how == How::Code && ROOTS.is_match(&s)) { return None }
        if s.split('/').any(|x| many(x, '(') != many(x, ')') || many(x, '[') != many(x, ']')) { return None }
    }
    let path = tidy(&s).filter(|p| p != "~" && p != "/")?;
    Some(Name { how, path, place, dir: s.ends_with('/'), more: vec![] })
}
/// The target of a link, or of a picture; None — it is an address, a place on the page, or nothing.
fn linked(href: &str, how: How) -> Option<Name> { let h = href.trim_start(); if h.starts_with(['?', '#']) || h.starts_with("//") { None } else { named(href, how) } }

// ---------- … out of plain words ----------

const CLOSE: [(char, char); 6] = [('«', '»'), ('“', '”'), ('„', '“'), ('"', '"'), ('\'', '\''), ('‘', '’')];
/// What ends a word of a name in plain words.
const ENDS: &str = r##"\s~<>"«»“”„|*?`,;:!()\[\]"##;
static BEFORE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("[^{ENDS}/]+$")).unwrap());
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r##"(?:^|[\s(«“„"‘'])([^{ENDS}]*[^{ENDS}.…] )$"##)).unwrap());
re!(NEXT, r#"^ [^\s/~<>"«»“”„|*?`][^\s<>"«»“”„|*?`]*"#);
re!(PATHS, r"\[([^\[\]\n]{1,300})\]\(((?:[^()\n]|\([^()\n]*\)){1,1000})\)|(?:(?:file|sandbox|computer):(?://(?:localhost)?)?)?(?:~|\$HOME)?/");
re!(FAR, r"(?i)^\s*[a-z][a-z\d+.-]*://");
re!(TITLED, r#"\s+"[^"]*"$"#);
/// `n` characters before byte `at` of `t`.
fn back(t: &str, at: usize, n: usize) -> usize { t[..at].char_indices().rev().take(n).last().map_or(at, |x| x.0) }
/// A piece of plain words that is a path: from where to where, and — `whole` — the same with the words behind it, which may be the rest of its name; `named` — it was a link Markdown has left as it is written.
struct Piece { from: usize, to: usize, name: Name, whole: Option<(usize, Name)> }

/// The names in a text without marks (answerFiles.ts `textNames`), in their order. `alone` — it stands in bold by itself: it may be one name.
fn in_words(t: &str, alone: bool) -> Vec<Name> {
    let paths = paths_in(t);
    let mut out: Vec<(usize, Vec<Name>)> = paths.iter().map(|p| (p.from, std::iter::once(p.name.clone()).chain(p.whole.clone().map(|w| w.1)).collect())).collect();
    let (mut past, mut k) = (0, 0);
    for (from, to) in plain(t) {
        while k < paths.len() && paths[k].from < to { past = past.max(paths[k].whole.as_ref().map_or(paths[k].to, |w| w.0)); k += 1; }
        if past > from { continue }
        if let Some(mut n) = named(&t[from..to], How::Text) {
            n.more = longer_of(t, from, to, past, alone);
            let next: Vec<char> = t[to..].chars().take(2).collect();
            n.place = next.first() == Some(&'#') || next.first() == Some(&':') && next.get(1).is_some_and(char::is_ascii_digit);
            out.push((from, vec![n]));
        }
        past = to;
    }
    out.sort_by_key(|x| x.0);
    out.into_iter().flat_map(|x| x.1).collect()
}
/// The words, and the relative paths, that end as a result does: from where to where. (Not behind a sign that makes one the middle of an address or of a path.)
fn plain(t: &str) -> Vec<(usize, usize)> {
    let first = |c: char| c.is_alphanumeric() || c == '_';
    let (mut out, mut at) = (Vec::new(), 0);
    while let Some(c) = t[at..].chars().next() {
        let before = t[..at].chars().next_back();
        if !first(c) || before.is_some_and(|b| first(b) || matches!(b, '.' | '/' | '~' | '@' | ':' | '\\' | '-')) { at += c.len_utf8(); continue }
        // (as far as it goes on: steps of letters, digits, `_`, `.`, `-`, a stroke between two of them)
        let mut end = at;
        loop {
            end += t[end..].find(|c: char| !(first(c) || matches!(c, '.' | '-'))).unwrap_or(t.len() - end);
            if !(t[end..].starts_with('/') && t[end + 1..].chars().next().is_some_and(first)) { break }
            end += 1;
        }
        let good = |e: usize| {
            let (s, mut next) = (&t[at..e], t[e..].chars());
            let n = next.next();
            !n.is_some_and(|c| first(c) || c == '/') && !(n == Some('.') && next.next().is_some_and(char::is_alphanumeric)) && last(s).rsplit_once('.').is_some_and(|(stem, x)| !stem.is_empty() && !s.ends_with('/') && RESULT_ENDS.contains(x.to_lowercase().as_str()))
        };
        // (the longest reading that ends so)
        let e = std::iter::once(end).chain(t[at..end].char_indices().rev().map(|x| at + x.0)).filter(|e| *e > at).find(|e| good(*e));
        match e { Some(e) => { out.push((at, e)); at = e; } None => at = end }
    }
    out
}
/// Its longer readings, the longest first: a name in plain words may have spaces, and where it begins the folder it lies in knows — with what is written together with it, with one word before it, two, … to the beginning of the clause; and all that stands with it in quotes, or in bold.
fn longer_of(t: &str, from: usize, to: usize, past: usize, alone: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let add = |n: Option<Name>, out: &mut Vec<String>| if let Some(n) = n { if !out.contains(&n.path) { out.push(n.path); } };
    let mut at = from;
    for i in 0..7 {
        let slice = &t[past.max(back(t, at, 80)).min(at)..at];
        let more = if i == 0 { BEFORE.find(slice).map_or("", |m| m.as_str()) } else { WORD.captures(slice).map_or("", |c| c.get(1).unwrap().as_str()) };
        if i > 0 && (more.is_empty() || more.starts_with(['-', '–', '—'])) { break }
        at -= more.len();
        if !more.is_empty() { add(named(&t[at..to], How::Text), &mut out); }
        if more.contains('/') { break }
    }
    let shut = t[to..].chars().next();
    let open = CLOSE.iter().filter(|q| Some(q.1) == shut).find_map(|q| t[..from].rfind(q.0).filter(|i| *i >= past.max(back(t, from, 200))).map(|i| i + q.0.len_utf8()));
    let all = open.unwrap_or(if alone && bare(t).len() == to { 0 } else { from });
    if all < from && !t[all..to].contains('\n') { add(named(&t[all..to], How::Code), &mut out); }
    out.reverse();
    out
}
/// The paths of their own: `/…`, `~/…`, `file:///…`; and a link whose target has a space, which Markdown leaves as it is written.
fn paths_in(t: &str) -> Vec<Piece> {
    let (mut out, mut past, mut from) = (Vec::new(), 0, 0);
    while let Some(c) = PATHS.captures_at(t, from) {
        let (m, at) = (c.get(0).unwrap(), c.get(0).unwrap().start());
        from = m.end();
        // (a stroke leads somewhere when something stands behind it)
        if c.get(2).is_none() && t[m.end()..].chars().next().is_none_or(|c| c == '/' || c.is_whitespace()) { from = at + t[at..].chars().next().map_or(1, char::len_utf8); continue }
        if at < past { continue }
        if let Some(target) = c.get(2).map(|g| g.as_str()) {
            let x = target.trim();
            let far = FAR.find(target).is_some_and(|f| !target[f.end()..].starts_with('/'));
            let x = x.strip_prefix('<').and_then(|x| x.strip_suffix('>')).unwrap_or(x);
            let name = if target.trim().contains(char::is_whitespace) && !far { linked(&TITLED.replace(x, ""), How::Link) } else { None };
            if let Some(name) = name.filter(|n| !end_of(&n.path).is_empty() || n.dir) { past = m.end(); out.push(Piece { from: at, to: m.end(), name, whole: None }); }
            continue
        }
        // (not behind a letter, a digit or a mark that makes it the middle of something: `and/or`, `</div>`, `https://…`)
        let before = t[..at].chars().next_back();
        if before.is_some_and(|b| !(b.is_whitespace() || matches!(b, '(' | '[' | '{' | '«' | '“' | '„' | '"' | '\'' | '‘' | '—' | '–' | ',' | ';' | '|'))) { continue }
        // in quotes it may have spaces, and ends with them; else with the first space
        let shut = before.and_then(|b| CLOSE.iter().find(|q| q.0 == b)).and_then(|q| t[at..].find(q.1)).filter(|i| *i > 0 && *i <= LONG && !t[at..at + i].contains('\n')).map(|i| at + i);
        let (mut name, mut to) = (shut.and_then(|s| named(&t[at..s], How::Text)), shut.unwrap_or(at));
        let in_quotes = name.is_some();
        if name.is_none() {
            let mut end = t.len();
            let mut l = t[at..].char_indices().peekable();
            while let Some((i, c)) = l.next() { if c.is_whitespace() || matches!(c, '<' | '>' | '"' | '«' | '»' | '“' | '”' | '„' | '|' | '*' | '?' | '`') || matches!(c, ',' | ';') && l.peek().is_some_and(|n| matches!(n.1, '~' | '/')) || i >= LONG { end = at + i; break } }
            let s = bare(&t[at..end]);
            (name, to) = (named(s, How::Text), at + s.len());
        }
        let Some(name) = name else { continue };
        let whole = if in_quotes { None } else { longer(t, at, to, &name) };
        past = whole.as_ref().map_or(to, |w| w.0);
        out.push(Piece { from: at, to, name, whole });
    }
    out
}
/// … to the first of the next words that ends as a file does; a comma or a point between them ends the name.
fn longer(t: &str, at: usize, to: usize, short: &Name) -> Option<(usize, Name)> {
    if short.dir || short.place || known(last(&short.path)) { return None }
    let mut end = to;
    for _ in 0..7 {
        let w = NEXT.find(&t[end..])?.as_str();
        let stop = end + bare(w).len();
        if let Some(n) = named(&t[at..stop], How::Text).filter(|n| known(last(&n.path))) { return Some((stop, n)) }
        if bare(w) != w { return None }
        end += w.len();
    }
    None
}

// ---------- an answer ----------

re!(ADDRESS, r"(?i)^\s*(?:https?:|mailto:|//)");
re!(FETCHED, r"(?i)^\s*(?:https?:|data:|blob:|//)");
re!(TAG_A, r#"(?i)^<a\s[^>]*?href\s*=\s*"([^"]*)""#);
re!(TAG_IMG, r#"(?i)^<img\s[^>]*?src\s*=\s*"([^"]*)""#);
/// The end of a source, in plain words. (`Next.js` is a product; one letter — `main.c`, "U.S." — says nothing there.)
static SOURCE: LazyLock<Regex> = LazyLock::new(|| {
    let ends: Vec<&str> = CODE.split_whitespace().filter(|e| e.len() > 1 && !["js", "desktop", "service", "key", "rules", "log", "example", "sample", "template"].contains(e)).collect();
    Regex::new(&format!(r"(?i)([\p{{L}}\p{{N}}_-]+)\.(?:{}|(js))(?:[^\p{{L}}\p{{N}}_]|$)", ends.join("|"))).unwrap()
});
fn of_source(t: &str) -> bool {
    let mut at = 0;
    while let Some(c) = SOURCE.captures_at(t, at) {
        let word = c.get(1).unwrap();
        if c.get(2).is_none() || !["node", "next", "vue", "nuxt", "three", "express", "react", "nest", "chart", "d3"].contains(&word.as_str().rsplit('-').next().unwrap_or("").to_lowercase().as_str()) { return true }
        at = word.end() + 1;
    }
    false
}
/// The names of files in the answer `md`, in their order; and whether it tells of the work on a program: it names a source, in backticks, by a link or in plain words.
pub fn names(md: &str) -> (Vec<Name>, bool) {
    const OPTIONS: Options = Options::ENABLE_TABLES.union(Options::ENABLE_STRIKETHROUGH).union(Options::ENABLE_TASKLISTS);
    let (mut out, mut all): (Vec<Name>, String) = Default::default();
    // the words that stand together; whether they began right behind the beginning of bold; how deep in what is skipped: the words of a link, of a picture, of a block of code
    let (mut words, mut bold, mut deep, mut opened) = (String::new(), false, 0usize, false);
    // (what every link and picture that is open does: whether its words are skipped)
    let mut skips: Vec<bool> = Vec::new();
    let mut raw = 0usize;
    let flush = |words: &mut String, alone: bool, skip: bool, out: &mut Vec<Name>| { if !skip && !words.is_empty() { out.extend(in_words(words, alone)); } words.clear(); };
    for e in Parser::new_ext(md, OPTIONS) {
        match e {
            Event::Text(t) => { if words.is_empty() { bold = opened; } words.push_str(&t); all.push_str(&t); }
            Event::SoftBreak => { words.push('\n'); all.push('\n'); }
            Event::End(TagEnd::Strong | TagEnd::Emphasis) => flush(&mut words, bold, deep + raw > 0, &mut out),
            e => {
                flush(&mut words, false, deep + raw > 0, &mut out);
                all.push(' ');
                match e {
                    Event::Code(c) => { if deep + raw == 0 { out.extend(named(&c, How::Code)); } all.push_str(&c); }
                    Event::Start(Tag::Link { dest_url, .. }) => { let n = if ADDRESS.is_match(&dest_url) { None } else { Some(linked(&dest_url, How::Link)) }; let skip = !matches!(n, Some(None)); if deep + raw == 0 { out.extend(n.flatten()); } skips.push(skip); deep += skip as usize; }
                    Event::Start(Tag::Image { dest_url, .. }) => { if deep + raw == 0 && !FETCHED.is_match(&dest_url) { out.extend(linked(&dest_url, How::Image)); } skips.push(true); deep += 1; }
                    Event::End(TagEnd::Link | TagEnd::Image) => deep -= skips.pop().unwrap_or(false) as usize,
                    Event::Start(Tag::CodeBlock(_)) => deep += 1,
                    Event::End(TagEnd::CodeBlock) => deep -= 1,
                    Event::InlineHtml(t) => {
                        if let Some(c) = TAG_A.captures(&t) { let h = &c[1]; if ADDRESS.is_match(h) { raw = 1; } else if let Some(n) = linked(h, How::Link) { if deep + raw == 0 { out.push(n); } raw = 1; } }
                        else if t.to_lowercase().starts_with("</a") { raw = 0; }
                        else if let Some(c) = TAG_IMG.captures(&t) { if deep + raw == 0 && !FETCHED.is_match(&c[1]) { out.extend(linked(&c[1], How::Image)); } }
                    }
                    Event::Start(Tag::Strong | Tag::Emphasis) => { opened = true; continue }
                    _ => {}
                }
            }
        }
        opened = false;
    }
    flush(&mut words, false, deep + raw > 0, &mut out);
    let work = out.iter().any(|n| kind_of(last(&n.path)) == Kind::Code) || of_source(&all);
    (out, work)
}

// ---------- the turn it stands in ----------

/// What is kept of a long turn: of what its commands wrote back, of what was said; its last steps.
const TOLD: usize = 200_000;
const SAID: usize = 100_000;
const STEPS: usize = 4_000;
/// What the calls of a turn say of the files (turnFiles.ts), its events pushed one after another.
#[derive(Default)]
pub struct Turn { /// where the chat stands; the folders of its bot's workers, by their ids
    pub dir: String, pub copies: HashMap<String, String>, /// when it began and ended, ms by the workspace's clock; 0 — not known
    pub from: i64, pub till: i64, /// it has done something: a file older than it may not be the one it means
    pub worked: bool, calls: Vec<Call>, back: HashMap<String, (String, bool)>, steps: VecDeque<Step> }
struct Call { id: String, name: String, input: Value }
enum Step { Told(String), Said(String), At(Vec<String>, Vec<String>), Worker(String, String) }
/// … read: the files its calls made or wrote whole, those they only corrected; those they name, the latest first, the folders they ran in; the commands with what they wrote back, the words; what the workers said, and the folder of each.
#[derive(Debug, Default)]
pub struct Trail { pub made: Vec<String>, pub fixed: Vec<String>, files: Vec<String>, folders: Vec<String>, told: String, said: String, workers: Vec<(String, String)> }
fn text_of(c: &Value) -> String { match c { Value::String(s) => s.clone(), Value::Array(l) => l.iter().map(|b| text_of(if b.get("text").is_some_and(|t| !t.is_null()) { &b["text"] } else { &b["content"] })).collect::<Vec<_>>().join("\n"), _ => String::new() } }
fn ms(e: &Value) -> i64 { match e["ts"].as_i64() { Some(t) if t > 0 => if t < 100_000_000_000 { t * 1000 } else { t }, _ => 0 } }
re!(WENT, r#"(?:^|&&|;|\n|\()\s*cd\s+(?:"([^"]+)"|'([^']+)'|([^\s;&|)]+))"#);
re!(HOME, r"^(?:/home/[^/]+|/root)$");
impl Turn {
    pub fn new(dir: String, copies: HashMap<String, String>) -> Turn { Turn { dir, copies, ..Default::default() } }
    fn whole(&self, p: Option<&str>) -> Option<String> { let p = p.filter(|p| !p.is_empty())?; if own(p) { tidy(p) } else if self.dir.is_empty() { None } else { tidy(&format!("{}/{p}", self.dir)) } }
    fn step(&mut self, s: Step) { if self.steps.len() >= STEPS { self.steps.pop_front(); } self.steps.push_back(s); }
    pub fn push(&mut self, e: &Value) {
        let at = ms(e);
        if at > 0 { if self.from == 0 { self.from = at; } self.till = at; }
        match e["kind"].as_str().unwrap_or("") {
            "tool_result" => for b in e["content"].as_array().into_iter().flatten() {
                let t = text_of(&b["content"]);
                if let Some(id) = b["tool_use_id"].as_str().filter(|_| b["type"] == "tool_result") { self.back.insert(id.into(), (t.chars().take(8_192).collect(), b["is_error"] == true)); }
                self.step(Step::Told(t));
            },
            "user" => {
                let t = text_of(&e["content"]);
                if let Some(dir) = e.pointer("/bot_event/worker").and_then(Value::as_str).and_then(|w| self.copies.get(w).cloned()) { self.worked = true; self.step(Step::Worker(dir, t.clone())); } else if e.pointer("/bot_event/worker").is_some() { self.worked = true; }
                self.step(Step::Said(t));
            }
            "assistant" => for b in e["content"].as_array().into_iter().flatten() {
                if b["type"] == "text" { self.step(Step::Said(text_of(&b["text"]))); }
                if b["type"] != "tool_use" { continue }
                self.worked = true;
                let i = &b["input"];
                let command = i["command"].as_str();
                if let Some(c) = command { self.step(Step::Told(c.to_string())); }
                let lists = ["changes", "locations"].iter().flat_map(|k| i[*k].as_array().into_iter().flatten()).map(|c| c["path"].as_str().or(c.as_str()));
                let files: Vec<String> = ["file_path", "path", "filePath", "notebook_path"].iter().map(|k| i[*k].as_str()).chain(lists).filter_map(|p| self.whole(p)).collect();
                // (a chat that stands in home: the folder of home its files lie in)
                let mut folders: Vec<String> = Vec::new();
                if HOME.is_match(&self.dir) { for f in &files { if let Some(r) = f.strip_prefix(&format!("{}/", self.dir)) { if let Some((first, _)) = r.split_once('/').filter(|x| !x.0.starts_with('.')) { folders.push(format!("{}/{first}", self.dir)); } } } }
                let cwd = self.whole(i["cwd"].as_str());
                let mut here = cwd.clone().unwrap_or_else(|| self.dir.clone());
                folders.extend(cwd);
                for c in command.into_iter().flat_map(|c| WENT.captures_iter(c)) {
                    let p = c.iter().skip(1).flatten().next().map_or("", |m| m.as_str());
                    if let Some(d) = if own(p) { tidy(p) } else if here.is_empty() { None } else { tidy(&format!("{here}/{p}")) } { here = d; }
                    if !here.is_empty() { folders.push(here.clone()); }
                }
                self.step(Step::At(files, folders));
                if let (Some(id), Some(name)) = (b["id"].as_str(), b["name"].as_str().filter(|n| matches!(*n, "Write" | "Edit" | "MultiEdit" | "NotebookEdit"))) { self.calls.push(Call { id: id.into(), name: name.into(), input: i.clone() }); }
            },
            _ => {}
        }
    }
    /// What the calls wrote, by the inputs each engine gives them and by what they came back with (turnFiles.ts `wroteIn`).
    fn wrote(&self) -> (Vec<String>, Vec<String>) {
        let (mut made, mut fixed): (Vec<String>, Vec<String>) = Default::default();
        for c in &self.calls {
            let (i, back) = (&c.input, self.back.get(&c.id));
            if back.is_some_and(|b| b.1) { continue }
            let text = back.map_or("", |b| b.0.as_str());
            let patch = i["changes"].as_array();
            // (a patch of Codex shows a new file whole, a corrected one by pieces; "has been updated" — Claude Code, of a file that was there)
            let whole = match (patch, c.name.as_str()) { (Some(_), _) => back.is_some() && !text.lines().any(|l| l.starts_with("@@ ")), (None, "Write") => ![" has been updated", " has been overwritten"].iter().any(|w| text.contains(w)), (None, "Edit") => i["content"].is_string() && ["old_string", "oldText", "old_str", "edits"].iter().all(|k| i.get(*k).is_none()), _ => false };
            let paths: Vec<Option<&str>> = match patch { Some(l) => l.iter().map(|c| c["path"].as_str().or(c.as_str())).collect(), None => vec![["file_path", "path", "filePath", "notebook_path"].iter().find_map(|k| i[*k].as_str())] };
            for p in paths { if let Some(p) = self.whole(p) { let l = if whole { &mut made } else { &mut fixed }; if !l.contains(&p) { l.push(p); } } }
        }
        fixed.retain(|p| !made.contains(p));
        (made, fixed)
    }
    pub fn trail(&self) -> Trail {
        let (made, fixed) = self.wrote();
        let mut t = Trail { made, fixed, ..Default::default() };
        let more = |to: &mut String, s: &str, most: usize| { let left = most.saturating_sub(to.len()); if left == 0 || s.is_empty() { return } if !to.is_empty() { to.push('\n'); } to.extend(s.chars().scan(0, |n, c| { *n += c.len_utf8(); (*n <= left).then_some(c) })); };
        for s in self.steps.iter().rev() {
            match s {
                Step::Told(s) => more(&mut t.told, s, TOLD), Step::Said(s) => more(&mut t.said, s, SAID),
                Step::At(files, folders) => { for f in files { if t.files.len() < 60 && !t.files.contains(f) { t.files.push(f.clone()); } } for f in folders.iter().rev() { if t.folders.len() < 4 && !t.folders.contains(f) { t.folders.push(f.clone()); } } }
                Step::Worker(dir, said) => { if t.workers.len() < 8 { t.workers.push((dir.clone(), said.clone())); } if t.folders.len() < 4 && !t.folders.contains(dir) { t.folders.push(dir.clone()); } }
            }
        }
        t
    }
}

// ---------- where a name leads ----------

/// What lies somewhere: `mtime` — seconds; `link` — it stands for something else, and nobody here knows for what.
#[derive(Debug, Clone, PartialEq)]
pub struct There { pub path: String, pub name: String, pub dir: bool, pub link: bool, pub size: i64, pub mtime: i64 }
/// What a folder says: what is in it; None — there is no such folder; an error — nobody has said.
pub type Folder = Result<Option<Vec<There>>, ()>;
/// The disk of the workspace, a folder at a time and each once: `list` reads one, `left` more may be read. `silent` — somebody did not say what is there: it is to be asked again.
pub struct Disk<'a> { list: Box<dyn FnMut(String) -> BoxFuture<'a, Folder> + Send + 'a>, had: HashMap<String, Folder>, left: usize, home: String, pub silent: bool }
#[derive(Debug, Clone, PartialEq)]
enum Look { Is(There), Not }
impl<'a> Disk<'a> {
    pub fn new(home: &str, most: usize, list: impl FnMut(String) -> BoxFuture<'a, Folder> + Send + 'a) -> Disk<'a> { Disk { list: Box::new(list), had: HashMap::new(), left: most, home: home.into(), silent: false } }
    fn whole(&self, p: &str) -> String { p.strip_prefix("~/").map_or_else(|| p.to_string(), |r| format!("{}/{r}", self.home)) }
    async fn folder(&mut self, dir: &str) -> Folder {
        let dir = self.whole(dir);
        if let Some(l) = self.had.get(&dir) { return l.clone() }
        if self.left == 0 { return Err(()) }
        self.left -= 1;
        let l = (self.list)(dir.clone()).await;
        self.silent |= l.is_err();
        self.had.insert(dir, l.clone());
        l
    }
    async fn at(&mut self, path: &str) -> Look {
        let path = self.whole(path);
        let Some((dir, name)) = path.rsplit_once('/') else { return Look::Not };
        match self.folder(if dir.is_empty() { "/" } else { dir }).await { Ok(Some(l)) => l.into_iter().find(|x| x.name == name).map_or(Look::Not, |x| Look::Is(There { path: path.clone(), ..x })), _ => Look::Not }
    }
    /// The file at `path`, when one is there still.
    pub async fn file(&mut self, path: &str) -> Option<There> { self.left = self.left.max(1); match self.at(path).await { Look::Is(x) if !x.dir => Some(x), _ => None } }
    /// Whether nothing on the way to `path` — from home on, when it lies there —, nor it itself, is a link: where one leads the workspace does not say, and what lies outside of it is never read. None — it is not told.
    pub async fn plain(&mut self, path: &str) -> Option<bool> {
        let path = self.whole(path);
        // (what has been found may be looked at, however much was asked before)
        self.left = self.left.max(8);
        let from = if path.starts_with(&format!("{}/", self.home)) { self.home.len() } else { 0 };
        for (i, _) in path.match_indices('/').chain([(path.len(), "")]).filter(|x| x.0 > from) { match self.at(&path[..i]).await { Look::Is(x) if x.link => return Some(false), Look::Is(_) => {} Look::Not => return None } }
        Some(true)
    }
}
/// Whether a text has the name by itself, with no folder before it: `clean.py data.csv out/data.csv` has `data.csv` so.
fn alone_in(name: &str, t: &str) -> bool {
    t.match_indices(name).take(100).any(|(i, _)| { let mut next = t[i + name.len()..].chars(); let (a, b) = (next.next(), next.next()); let w = |c: char| c.is_alphanumeric() || c == '_'; !t[..i].chars().next_back().is_some_and(|c| w(c) || matches!(c, '.' | '/' | '~' | '@' | '-')) && !a.is_some_and(|c| w(c) || matches!(c, '/' | '-')) && !(a == Some('.') && b.is_some_and(|b| b.is_ascii_alphanumeric() || b == '_')) })
}
/// The paths a text has for a name: `out/report.pdf` of "Saved to out/report.pdf" for `report.pdf`. (What follows `https:` is none.)
fn paths_for(name: &str, t: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, _) in t.match_indices(name).take(100) {
        if out.len() >= 3 { break }
        let from = back(t, i, 300);
        let up = t[from..i].rfind(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '=' | ':' | '(' | ')' | '[' | ']' | '|' | ';' | '&' | '<' | '>' | ',' | '«' | '»' | '\\')).map_or(from, |k| from + k + t[from + k..].chars().next().map_or(0, char::len_utf8));
        let (up, next) = (&t[up..i], t[i + name.len()..].chars().next());
        let p = format!("{up}{name}");
        if up.ends_with('/') && !up.starts_with("//") && !next.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-')) && !out.contains(&p) { out.push(p); }
    }
    out
}
/// A device and what the kernel tells are never asked of, however the way there is written.
fn no_device(p: String) -> Option<String> { (!["/dev", "/proc", "/sys"].iter().any(|d| p == *d || p.starts_with(&format!("{d}/")))).then_some(p) }
/// Where a name leads: a path of its own — there alone; any other — from the folder of the chat.
fn place_of(path: &str, dir: &str) -> Option<String> { if own(path) { no_device(path.into()) } else if dir.is_empty() { None } else { tidy(&format!("{dir}/{path}")).and_then(no_device) } }
/// … and where else, when nothing is there, the likeliest first (answerFiles.ts `elsewhere`); and the folders to look in.
fn elsewhere(path: &str, dir: &str, t: &Trail, near: &[String]) -> (Vec<String>, Vec<String>) {
    if own(path) || path.starts_with("../") { return Default::default() }
    let same: Vec<&String> = t.files.iter().filter(|f| f.ends_with(&format!("/{path}"))).collect();
    let step = path.split_once('/').map(|x| format!("/{}/", x.0));
    let beside: Vec<String> = step.iter().flat_map(|s| t.files.iter().filter_map(move |f| { let skip = if f.starts_with(&format!("{dir}/")) { dir.len() } else { 0 }; f[skip..].find(s.as_str()).map(|i| i + skip).filter(|i| *i > 0).map(|i| f[..i].to_string()) })).collect();
    let mut bases: Vec<String> = Vec::new();
    for b in beside.iter().chain(&t.folders).chain(near) { if b != dir && !bases.contains(b) && bases.len() < 5 { bases.push(b.clone()); } }
    let mut out: Vec<Option<String>> = if same.len() == 1 { vec![Some(same[0].clone())] } else { vec![] };
    for p in paths_for(path, &t.told).into_iter().chain(paths_for(path, &t.said)) { if own(&p) { out.push(tidy(&p)); } else { for b in std::iter::once(&dir.to_string()).chain(&t.folders).filter(|b| !b.is_empty()) { out.push(tidy(&format!("{b}/{p}"))); } } }
    out.extend(bases.iter().map(|b| tidy(&format!("{b}/{path}"))));
    // (without the `a/` or `b/` of a diff)
    if !dir.is_empty() && (path.starts_with("a/") || path.starts_with("b/")) { out.push(tidy(&format!("{dir}/{}", &path[2..]))); }
    let mut paths: Vec<String> = Vec::new();
    for p in out.into_iter().flatten().filter_map(no_device) { if !paths.contains(&p) { paths.push(p); } }
    (paths, bases)
}
/// How a file stands to the turn: 2 — it was written in it, 1 — after it, 0 — before it. (The clocks of a file and of the feed differ by a second or two.)
fn when(f: &There, t: &Turn) -> u8 { let at = f.mtime * 1000; if at < t.from - 2_000 { 0 } else if at <= t.till + 2_000 { 2 } else { 1 } }
re!(OUT, r"(?i)^(?:out|outputs?|dist|build|reports?|results?|exports?|artifacts)$");
re!(NOT, r"^(?:\..*|node_modules|__pycache__|venv)$");

/// By the numbers of the names: the file each means (answerWhere.ts `whereTo`); None — there is none, or nobody has said (`Disk::silent`). Only what is a result by its end is looked for. Of several files of one name it is the first of these that is there: the one the calls of this turn have written; the one where the
/// chat stands, when it was written in this turn; the one a worker tells of; any other written in this turn — the calls told of it, it lies where they ran, or a step deeper —; the one this turn has read, or said by its whole path; the one where the chat stands. A turn that has done nothing has no time that says anything.
pub async fn where_to(names: &[Name], turn: &Turn, t: &Trail, disk: &mut Disk<'_>) -> Vec<Option<There>> {
    let dir = turn.dir.as_str();
    let mut found: Vec<Option<There>> = vec![None; names.len()];
    let timed = turn.from > 0 && turn.worked;
    let mut wrote: Vec<&String> = Vec::new();
    for p in t.made.iter().chain(&t.fixed) { if !wrote.contains(&p) { wrote.push(p); } }
    // one answer may name two files of one name: "Cleaned `data.csv`, the result is `out/data.csv`": the file `p` is said there by more of its path
    // …
    let said = |p: &str, path: &str| names.iter().any(|m| m.path.len() > path.len() && m.path.ends_with(&format!("/{path}")) && (m.path == p || p.ends_with(&format!("/{}", m.path.trim_start_matches('~').trim_start_matches('/')))));
    // … and the calls name the one where the chat stands too: `clean.py data.csv out/data.csv`
    let apart = |p: &str, path: &str| said(p, path) && (place_of(path, dir).is_some_and(|x| t.files.contains(&x)) || alone_in(path, &t.told));
    let home = disk.home.clone();
    // the files this turn names by their whole path, in its calls and in its words
    let whole = |path: &str| -> Vec<String> { let mut l: Vec<String> = t.files.clone(); for p in paths_for(path, &t.told).into_iter().chain(paths_for(path, &t.said)).filter(|p| own(p)).filter_map(|p| tidy(&p)) { l.push(p); } for p in &mut l { if let Some(r) = p.strip_prefix("~/") { *p = format!("{home}/{r}"); } } l.sort(); l.dedup(); l };
    let one = |l: &[String], by: &str, at: &Option<String>| { let x: Vec<&String> = l.iter().filter(|p| p.ends_with(&format!("/{by}"))).collect(); if x.len() == 1 && Some(x[0]) != at.as_ref() { Some(x[0].clone()) } else { None } };
    let wrote: Vec<String> = wrote.into_iter().cloned().collect();
    struct Left { i: usize, paths: Vec<String>, here: Option<There>, read: Option<There> }
    let mut left: Vec<Left> = Vec::new();
    'names: for (i, n) in names.iter().enumerate() {
        if n.dir || !is_result(&n.path) { continue }
        let file = |l: Look| match l { Look::Is(x) if !x.dir => Some(x), _ => None };
        if own(&n.path) { if let Some(p) = place_of(&n.path, dir) { found[i] = file(disk.at(&p).await); } continue }
        if dir.is_empty() { continue }
        let readings: Vec<&String> = n.more.iter().chain([&n.path]).collect();
        let (mut by, mut here, mut read) = (&n.path, None, None);
        for r in &readings {
            by = r;
            let at = place_of(by, dir);
            let w = one(&wrote, by, &at);
            if let Some(w) = w.as_ref().filter(|w| !apart(w, by)) { if let Some(f) = file(disk.at(w).await) { found[i] = Some(f); continue 'names } }
            if let Some(at) = &at { here = file(disk.at(at).await); }
            if w.is_none() { if let Some(r) = one(&whole(by), by, &at).filter(|r| !(here.is_some() && alone_in(by, &t.told)) && !(timed && said(r, by))) { read = file(disk.at(&r).await); } }
            if here.is_some() || read.is_some() { break }
        }
        if timed && here.as_ref().is_some_and(|h| when(h, turn) == 2) { found[i] = here; continue }
        // a worker names files from the folder he works in, often a copy of the chat's own: the newer of the two
        for (copy, words) in &t.workers {
            for path in &readings {
                if !words.contains(last(path)) { continue }
                for p in paths_for(path, words).into_iter().chain([path.to_string()]) {
                    let Some(at) = tidy(&if own(&p) { p } else { format!("{copy}/{p}") }).and_then(no_device) else { continue };
                    if let Some(f) = file(disk.at(&at).await) { if here.as_ref().is_none_or(|h| f.mtime > h.mtime) { found[i] = Some(f); continue 'names } }
                }
            }
        }
        let near = read.clone().or(here.clone());
        if near.is_some() && !timed { found[i] = near; continue }
        left.push(Left { i, paths: if near.is_some() { vec![by.clone()] } else { readings.into_iter().cloned().collect::<Vec<_>>() }.into_iter().filter(|p| !doubtful(p)).collect(), here, read });
    }
    if left.is_empty() { return found }
    // the folders the answer itself names
    let mut near: Vec<String> = Vec::new();
    for f in found.iter().flatten().chain(left.iter().filter_map(|x| x.read.as_ref().or(x.here.as_ref()))) { let d = f.path.rsplit_once('/').map_or("", |x| x.0).to_string(); if !d.is_empty() && !near.contains(&d) && near.len() < 4 { near.push(d); } }
    for n in names.iter().filter(|n| n.dir) { if let Some(d) = place_of(&n.path, dir) { if !near.contains(&d) && near.len() < 4 { near.push(d); } } }
    'left: for x in left {
        let (mut anew, mut other) = (None, None);
        for path in &x.paths {
            for p in elsewhere(path, dir, t, &near).0 {
                if x.here.as_ref().is_some_and(|h| h.path == p) || x.read.as_ref().is_some_and(|r| r.path == p) || apart(&p, path) { continue }
                let Look::Is(f) = disk.at(&p).await else { continue };
                if f.dir { continue }
                let w = if timed { when(&f, turn) } else { 2 };
                if w == 2 { found[x.i] = Some(f); continue 'left }
                // (one the answer names besides by its whole path, and an old one, is not taken for the new one that is not found)
                if w == 1 && anew.is_none() { anew = Some(f.clone()); }
                if other.is_none() && (w == 1 || !said(&p, path)) { other = Some(f); }
            }
        }
        // the command was silent and the answer gives the name alone: it lies one step deeper, in a folder something has come to in this turn, or where results are put
        if timed {
            for path in x.paths.iter().filter(|p| !p.contains('/')) {
                let bases = elsewhere(path, dir, t, &near).1;
                let mut deeper: Vec<String> = Vec::new();
                for b in std::iter::once(dir.to_string()).chain(bases).take(3) { if let Ok(Some(l)) = disk.folder(&b).await { for d in l.into_iter().filter(|d| d.dir && !NOT.is_match(&d.name) && (when(d, turn) == 2 || OUT.is_match(&d.name))) { if deeper.len() < 4 { deeper.push(format!("{}/{}", b.trim_end_matches('/'), d.name)); } } } }
                for d in deeper { if let Look::Is(f) = disk.at(&format!("{d}/{path}")).await { if !f.dir && when(&f, turn) == 2 && !apart(&f.path, path) { found[x.i] = Some(f); continue 'left } } }
            }
        }
        found[x.i] = anew.or(x.read).or(x.here).or(other);
    }
    found
}

// ---------- what of them is handed over ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shelf { /// a hidden folder, packages
    Tools, /// a program with what it needs: `tests/fixtures/invoice.pdf`, `public/hero.jpg`
    Sources, /// the papers and the pages of a project
    Project, None }
re!(TOOLS, r"^(?:\..+|node_modules|__pycache__|venv)$");
re!(SOURCES, r"(?i)^(?:src|tests?|__tests__|specs?|fixtures|testdata|public|static|assets)$");
re!(PROJECT, r"(?i)^(?:docs?|lib|app|templates?|components|pages|views|examples?)$");
/// Where a file lies, as it is told from the chat's folder, or from home. (A copy of a worker, `.worktrees/…`, is a folder of a chat as any other.)
fn shelf_of(path: &str, dir: &str, home: &str) -> Shelf {
    let base = [dir, home].into_iter().find(|d| !d.is_empty() && path.starts_with(&format!("{d}/"))).unwrap_or("");
    let up: Vec<&str> = path[base.len()..].split('/').collect();
    let up = &up[..up.len().saturating_sub(1)];
    let any = |r: &Regex| up.iter().any(|s| r.is_match(s) && *s != ".worktrees");
    if any(&TOOLS) { Shelf::Tools } else if any(&SOURCES) { Shelf::Sources } else if any(&PROJECT) { Shelf::Project } else { Shelf::None }
}
/// The files the answer hands over, what this turn has written first (answerFiles.ts `handed`, of an answer that is the last word of its turn): results alone. `found` — by the numbers of `names`.
pub fn handed(names: &[Name], found: &[Option<There>], work: bool, turn: &Turn, t: &Trail, home: &str) -> Vec<There> {
    struct Seen { f: There, linked: bool, place: bool, made: bool, fixed: bool, shelf: Shelf }
    let mut all: Vec<Seen> = Vec::new();
    for (n, f) in names.iter().zip(found) {
        let Some(f) = f.as_ref().filter(|f| !f.dir) else { continue };
        let linked = n.how == How::Link;
        if let Some(s) = all.iter_mut().find(|s| s.f.path == f.path) { s.linked |= linked; s.place &= n.place; continue }
        let fixed = t.fixed.contains(&f.path);
        // (what a command wrote no call names: it is told by its time)
        let made = t.made.contains(&f.path) || !fixed && turn.from > 0 && when(f, turn) == 2;
        all.push(Seen { linked, place: n.place, made, fixed, shelf: shelf_of(&f.path, &turn.dir, home), f: f.clone() });
    }
    // a text, a page, a drawing is of the work too when it lies among the sources and the papers of the project — but for one the turn has made —, and where a line of it is meant; a page and a drawing corrected together with sources as well
    let inside = |s: &Seen| { let e = end_of(&s.f.name); let drawn = matches!(e.as_str(), "html" | "htm" | "svg"); s.shelf == Shelf::Tools || PAPERS.is_match(&s.f.name) || (drawn || matches!(e.as_str(), "md" | "markdown" | "txt")) && (s.place || !s.made && (s.shelf != Shelf::None || s.fixed && work && drawn)) };
    // (many links to sources point into the work)
    let links = all.iter().filter(|s| s.linked && !s.place && inside(s)).count() + names.iter().filter(|n| n.how == How::Link && !n.place && kind_of(last(&n.path)) == Kind::Code).count();
    let gives = |s: &Seen| {
        let given = s.linked && !s.place;
        if inside(s) { return given && (s.made || links < 3 && (!s.fixed || !PAPERS.is_match(&s.f.name))) }
        !(work && s.shelf == Shelf::Sources && !s.made && !given)
    };
    let (mut first, rest): (Vec<&Seen>, Vec<&Seen>) = all.iter().filter(|s| gives(s)).partition(|s| s.made || s.fixed);
    first.extend(rest);
    first.into_iter().map(|s| s.f.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn long(s: &str) -> String { s.replace("TOOLONG", &"ñ".repeat(300)).replace("LONG", &"ñ".repeat(120)) }
    fn shown(n: &Name) -> String { format!("{} {}{}{}", match n.how { How::Link => "link", How::Code => "code", How::Text => "text", How::Image => "image" }, n.path, if n.place { " @" } else { "" }, if n.dir { " /" } else { "" }) }

    /// One table of examples for the page and for the service: answerFiles.cases.json.
    #[test]
    fn the_names_are_those_the_page_finds() {
        let table: Value = serde_json::from_str(include_str!("../ui/src/lib/answerFiles.cases.json")).unwrap();
        let cases = table["cases"].as_array().unwrap();
        assert!(cases.len() >= 60);
        let mut bad = Vec::new();
        for c in cases {
            let text = long(c["text"].as_str().unwrap());
            let got: Vec<String> = names(&text).0.iter().map(shown).collect();
            let want: Vec<String> = c["names"].as_array().unwrap().iter().map(|n| long(n.as_str().unwrap())).collect();
            if got != want { bad.push(format!("{}: {text}\n   {got:?}\n   {want:?}", c["from"])); }
        }
        assert!(bad.is_empty(), "{} of {}\n{}", bad.len(), cases.len(), bad.join("\n"));
    }

    /// A name in plain words may have begun earlier: its longer readings, the longest first.
    #[test]
    fn a_name_in_plain_words_may_have_begun_earlier() {
        let more = |t: &str, alone: bool| in_words(t, alone).into_iter().map(|n| std::iter::once(n.path).chain(n.more).collect::<Vec<_>>()).collect::<Vec<_>>();
        assert_eq!(more("Put together Commercial offer.docx — three pages", false), [["offer.docx", "Put together Commercial offer.docx", "together Commercial offer.docx", "Commercial offer.docx"]]);
        assert_eq!(more("Done. See report.pdf, it is in out/Report for December.pdf; № 5 — see №5.docx", false), [vec!["report.pdf", "See report.pdf"], vec!["December.pdf", "out/Report for December.pdf", "for December.pdf"], vec!["5.docx", "see №5.docx", "№5.docx"]]);
        assert_eq!(more("“Estimate, version 2.xlsx”", false), [["2.xlsx", "Estimate, version 2.xlsx", "version 2.xlsx"]]);
        assert_eq!((more("Report: results.pdf", true), more("Report: results.pdf", false)), (vec![vec!["results.pdf".to_string(), "Report: results.pdf".into()]], vec![vec!["results.pdf".to_string()]]));
        // (a path of its own has two readings, and both are names)
        assert_eq!(more("a.pdf b.pdf /tmp/c d.pdf e.pdf", false), [["a.pdf"], ["b.pdf"], ["/tmp/c"], ["/tmp/c d.pdf"], ["e.pdf"]]);
        assert_eq!(names("**Estimate, version 2.xlsx**").0[0].more, ["Estimate, version 2.xlsx", "version 2.xlsx"], "alone in bold");
    }

    /// Whatever stands there — half a mark, a letter of two bytes at the very end —, it is read without a fall.
    #[test]
    fn any_text_is_read() {
        let mut x = 88_172_645_463_325_252u64;
        let mut die = move |n: usize| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 11) as usize % n };
        let bits = ["`", "**", "[", "](", ")", "<", ">", "«", "»", "/", "~/", "out/", "report", ".pdf", ".", ":12", "#", " ", "\n", "%d0", "%", "file://", "…", "\"", "a", "🙂", "|", "$HOME/", "—", "../", "<a href=\"", "№", "'", "sandbox:", "(", ",", "https://x.example/"];
        for _ in 0..60_000 { let t: String = (0..1 + die(12)).map(|_| bits[die(bits.len())]).collect(); for n in names(&t).0 { assert!(!n.path.is_empty() && !n.path.split('/').any(|s| s == "."), "{t:?} → {n:?}"); } }
    }

    const APP: &str = "/home/coder/app";
    const HOMES: &str = "/home/coder";
    const FROM: i64 = 1_800_000_000;
    /// A made-up disk: a path and when it was written — long ago, before the turn, in it, after it.
    fn at(t: &str) -> i64 { match t { "old" => 1_700_000_000, "before" => FROM - 60, "now" => FROM + 1, _ => FROM + 7_200 } }
    fn disk(files: &[(&str, &str)]) -> Disk<'static> {
        let all: Vec<(String, i64)> = files.iter().map(|(p, t)| (p.to_string(), at(t))).collect();
        Disk::new(HOMES, 40, move |dir: String| {
            let mut out: Vec<There> = Vec::new();
            for (p, mtime) in &all {
                let Some(r) = p.strip_prefix(&format!("{}/", dir.trim_end_matches('/'))) else { continue };
                let (name, deep) = r.split_once('/').map_or((r, false), |x| (x.0, true));
                if !out.iter().any(|x| x.name == name) { out.push(There { path: format!("{dir}/{name}"), name: name.into(), dir: deep, link: name.starts_with("link"), size: 5, mtime: if deep { at("old") } else { *mtime } }); }
            }
            Box::pin(async move { Ok((!out.is_empty()).then_some(out)) })
        })
    }
    fn call(name: &str, input: Value, back: &str) -> Vec<Value> { let id = format!("t{}", crate::bots::content_hash(format!("{name}{input}").as_bytes())); vec![json!({ "kind": "assistant", "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] }), json!({ "kind": "tool_result", "content": [{ "type": "tool_result", "tool_use_id": id, "content": back }] })] }
    fn run(c: &str, back: &str) -> Vec<Value> { call("Bash", json!({ "command": c }), back) }
    fn it(t: &str) -> Vec<Value> { vec![json!({ "kind": "assistant", "content": [{ "type": "text", "text": t }] })] }
    fn turn(dir: &str, steps: Vec<Vec<Value>>) -> Turn {
        let mut t = Turn { dir: dir.into(), copies: HashMap::from([("w1".to_string(), format!("{APP}/.worktrees/table"))]), ..Default::default() };
        let mut all = vec![json!({ "kind": "user", "content": "x" })];
        all.extend(steps.into_iter().flatten());
        all.push(json!({ "kind": "result", "text": "" }));
        let n = all.len();
        for (i, mut e) in all.into_iter().enumerate() { e["ts"] = json!(FROM * 1000 + if i + 1 == n { 5_000 } else { 0 }); t.push(&e); }
        t
    }
    /// What the names of the last words mean, and what of it is handed over, from home.
    async fn meant(dir: &str, steps: Vec<Vec<Value>>, files: &[(&str, &str)]) -> (Vec<String>, Vec<String>) {
        let said = steps.last().unwrap()[0]["content"][0]["text"].as_str().unwrap().to_string();
        let t = turn(dir, steps);
        let (l, work) = names(&said);
        let trail = t.trail();
        let mut d = disk(files);
        let found = where_to(&l, &t, &trail, &mut d).await;
        let short = |f: &There| f.path.replacen(HOMES, "~", 1);
        (found.iter().map(|f| f.as_ref().map_or("-".into(), short)).collect(), handed(&l, &found, work, &t, &trail, HOMES).iter().map(short).collect())
    }

    /// Which file a name means — never last week's of the same name (as far as this turn alone tells).
    #[tokio::test]
    async fn which_file_a_name_means() {
        let (h, a) = (|p: &str| format!("{HOMES}/{p}"), |p: &str| format!("{APP}/{p}"));
        let make = "cd ~/shop && python3 make.py";
        let done = || it("Done, the fresh report is `report.pdf`.");
        macro_rules! is { ($dir:expr, [$($s:expr),*], [$(($p:expr, $t:expr)),*], $want:expr, $($what:tt)+) => {{ let l: Vec<(String, &str)> = vec![$(($p.to_string(), $t)),*]; let l: Vec<(&str, &str)> = l.iter().map(|x| (x.0.as_str(), x.1)).collect(); assert_eq!(meant($dir, vec![$($s),*], &l).await.0, $want, $($what)+); }} }
        is!(HOMES, [run(make, "Saved: /home/coder/shop/out/report.pdf (999 KB)"), done()], [(h("report.pdf"), "old"), (h("shop/out/report.pdf"), "now")], ["~/shop/out/report.pdf"], "the command said where");
        is!(HOMES, [run(make, ""), done()], [(h("report.pdf"), "old"), (h("shop/out/report.pdf"), "now")], ["~/shop/out/report.pdf"], "the command was silent: a step deeper, where results are put");
        is!(HOMES, [run(make, ""), it("Ready — `out/report.pdf`.")], [(h("out/report.pdf"), "old"), (h("shop/out/report.pdf"), "now")], ["~/shop/out/report.pdf"], "where the command ran");
        is!(HOMES, [call("Write", json!({ "file_path": h("shop/out/report.pdf"), "content": "x" }), "File created successfully"), it("Ready: `out/report.pdf`.")], [(h("out/report.pdf"), "old"), (h("shop/out/report.pdf"), "now")], ["~/shop/out/report.pdf"], "the turn's own call");
        is!(APP, [run("cd tools && ls", "out"), it("Here it is: `out/report.pdf`.")], [(a("out/report.pdf"), "old"), (a("tools/out/report.pdf"), "old")], ["~/app/out/report.pdf"], "what is asked for, not made: the one that lies there, however old");
        is!(APP, [run("make", ""), it("`report.pdf`")], [(a("report.pdf"), "now"), (a("out/report.pdf"), "now")], ["~/app/report.pdf"], "the one of this turn where the chat stands");
        is!(APP, [call("Read", json!({ "file_path": a("x/data.csv") }), ""), it("`data.csv` has 312 rows.")], [(a("data.csv"), "old"), (a("x/data.csv"), "old")], ["~/app/x/data.csv"], "the one it has read");
        is!(HOMES, [run("cd ~/shop && wget x", "saved to /home/coder/shop/report.pdf"), done()], [(h("report.pdf"), "old"), (h("shop/report.pdf"), "old")], ["~/shop/report.pdf"], "what is downloaded has the time it had on its server");
        is!(HOMES, [run("cp report.pdf ~/shop/report.pdf", ""), it("Copied `report.pdf`.")], [(h("report.pdf"), "old"), (h("shop/report.pdf"), "old")], ["~/report.pdf"], "both are named");
        is!(APP, [run("python3 clean.py data.csv out/data.csv", ""), it("Cleaned `data.csv`, the result is `out/data.csv`.")], [(a("data.csv"), "old"), (a("out/data.csv"), "now")], ["~/app/data.csv", "~/app/out/data.csv"], "what went in and what came out have one name");
        is!(APP, [run("make", ""), it("The new one is `report.pdf`, the old one is `old/report.pdf`.")], [(a("old/report.pdf"), "old")], ["-", "~/app/old/report.pdf"], "the old one is not taken for the new one");
        is!(APP, [run("make", ""), it("Put together Commercial offer.docx — three pages, and “Estimate, version 2.xlsx”.")], [(a("Commercial offer.docx"), "now"), (a("Estimate, version 2.xlsx"), "now")], ["~/app/Commercial offer.docx", "~/app/Estimate, version 2.xlsx"], "a name of several words");
        is!(APP, [it("It lies in `/etc/../dev/zero`, `../../dev/a.pdf`, `~/x.pdf`, /tmp/y.pdf")], [(h("x.pdf"), "old"), ("/tmp/y.pdf", "old"), ("/dev/a.pdf", "old")], ["-", "-", "~/x.pdf", "/tmp/y.pdf"], "by its whole path; a device is nowhere");
        is!("", [it("`report.pdf`")], [(h("report.pdf"), "old")], ["-"], "nobody knows where the chat stands");
        // a bot tells of what its worker has made in a copy
        let event = vec![json!({ "kind": "user", "content": [{ "type": "text", "text": "worker: Table\nresult:\nThe table is `out/table.xlsx`, 312 rows." }], "bot_event": { "type": "worker_done", "worker": "w1" } })];
        let ready = || it("Done: the worker has put together the table of prices — `out/table.xlsx`, 312 rows.");
        is!(APP, [event.clone(), ready()], [(a(".worktrees/table/out/table.xlsx"), "before"), (a("out/table.xlsx"), "old")], ["~/app/.worktrees/table/out/table.xlsx"], "not the old one of the chat's own folder");
        is!(APP, [event.clone(), ready()], [(a(".worktrees/table/out/table.xlsx"), "before"), (a("out/table.xlsx"), "now")], ["~/app/out/table.xlsx"], "taken over since: the newer one");
        is!("/home/coder/.agentverse/bots/pilot", [event, ready()], [(a(".worktrees/table/out/table.xlsx"), "before")], ["~/app/.worktrees/table/out/table.xlsx"], "the bot stands in a folder of its own");
    }

    /// What of the files goes: results alone, what this turn has written first; no source, no setting, no paper of the project, no fixture of a talk about a bug.
    #[tokio::test]
    async fn what_is_handed_over() {
        let a = |p: &str| format!("{APP}/{p}");
        let all: Vec<String> = ["orders.csv", "report.pdf", "a.png", "README.md", "CLAUDE.md", "app.ts", ".env", "config.yml", "docs/guide.md", "tests/fixtures/invoice.pdf", "node_modules/x/a.png", "results.md", "landing.html", "index.html", "requirements.txt"].iter().map(|p| a(p)).collect();
        let old: Vec<(&str, &str)> = all.iter().map(|p| (p.as_str(), "old")).collect();
        let gives = |t: &'static str, now: &'static [&'static str]| { let mut l = old.clone(); for x in l.iter_mut() { if now.iter().any(|n| x.0.ends_with(&format!("/{n}"))) { x.1 = "now"; } } let l: Vec<(String, &'static str)> = l.into_iter().map(|x| (x.0.to_string(), x.1)).collect(); async move { let l: Vec<(&str, &str)> = l.iter().map(|x| (x.0.as_str(), x.1)).collect(); meant(APP, vec![run("make", ""), it(t)], &l).await.1.into_iter().map(|p| p.replacen("~/app/", "", 1)).collect::<Vec<_>>() } };
        assert_eq!(gives("From `orders.csv` put together `report.pdf`, the chart is `a.png`, the results are `results.md`", &["report.pdf", "results.md"]).await, ["report.pdf", "results.md", "orders.csv", "a.png"], "what this turn has written stands first");
        assert_eq!(gives("Fixed `README.md`, `CLAUDE.md`, `app.ts`, `.env`, `config.yml`, `docs/guide.md`, `requirements.txt`, `node_modules/x/a.png`", &["README.md"]).await, Vec::<String>::new());
        assert_eq!(gives("An error in `app.ts`: see `tests/fixtures/invoice.pdf`", &[]).await, Vec::<String>::new(), "a talk about a bug");
        assert_eq!(gives("Here is the invoice: `tests/fixtures/invoice.pdf`", &[]).await, ["tests/fixtures/invoice.pdf"], "no work on a program is told of");
        assert_eq!(gives("[The guide](docs/guide.md), [the contract](orders.csv), `results.md#conclusions`", &[]).await, ["docs/guide.md", "orders.csv"], "by a link; a line of a text is no handing over");
        assert_eq!(gives("`report.pdf`, once more `./report.pdf` and [the same one](/home/coder/app/report.pdf); `none.pdf`", &[]).await, ["report.pdf"], "each once, and what is not there is not");
        assert_eq!(gives("The landing page: `landing.html`, corrected `index.html` as well, and `style.css`", &["landing.html"]).await, ["landing.html", "index.html"]);
        // (a picture the answer shows itself is a link in a messenger: it goes as well)
        assert_eq!(gives("![the chart](a.png)", &[]).await, ["a.png"]);
    }

    /// A link is not followed, wherever on the way it stands; and a disk that is asked too much, or does not answer, says so.
    #[tokio::test]
    async fn no_link_is_followed_and_little_is_asked() {
        let mut d = disk(&[("/home/coder/app/out/a.pdf", "old"), ("/home/coder/app/link/a.pdf", "old"), ("/home/coder/app/link.pdf", "old")]);
        assert_eq!([d.plain("/home/coder/app/out/a.pdf").await, d.plain("~/app/link/a.pdf").await, d.plain("/home/coder/app/link.pdf").await, d.plain("/home/coder/app/none.pdf").await], [Some(true), Some(false), Some(false), None]);
        let mut d = Disk::new(HOMES, 2, |_| Box::pin(async { Ok(None) }));
        for p in ["/a/x.pdf", "/a/y.pdf", "/b/x.pdf", "/a/z.pdf", "/c/x.pdf"] { d.at(p).await; }
        assert!(!d.silent && d.left == 0 && d.had.len() == 2, "no more was asked, and each folder once");
        let mut d = Disk::new(HOMES, 2, |_| Box::pin(async { Err(()) }));
        d.at("/a/x.pdf").await;
        assert!(d.silent);
    }

    /// What the calls of a turn wrote, by the engines.
    #[test]
    fn what_a_turn_wrote() {
        let wrote = |l: Vec<Vec<Value>>| turn(APP, l).wrote();
        let l = |v: &[&str]| v.iter().map(|p| format!("{APP}/{p}")).collect::<Vec<_>>();
        assert_eq!(wrote(vec![call("Write", json!({ "file_path": format!("{APP}/a.md"), "content": "x" }), "File created successfully")]), (l(&["a.md"]), vec![]), "Claude Code");
        assert_eq!(wrote(vec![call("Write", json!({ "file_path": "a.md", "content": "x" }), "The file a.md has been updated successfully.")]), (vec![], l(&["a.md"])));
        assert_eq!(wrote(vec![call("Write", json!({ "file_path": "a.md", "content": "x" }), ""), call("Edit", json!({ "file_path": "a.md", "old_string": "x" }), "")]), (l(&["a.md"]), vec![]), "made, then corrected");
        assert_eq!(wrote(vec![call("Edit", json!({ "file_path": "a.csv", "changes": ["a.csv"] }), "a;b\n1;2")]), (l(&["a.csv"]), vec![]), "Codex: a new file");
        assert_eq!(wrote(vec![call("Edit", json!({ "changes": [{ "path": "a.ts" }] }), "@@ -1 +1 @@\n-a\n+b")]), (vec![], l(&["a.ts"])), "Codex: a correction");
        assert_eq!(wrote(vec![call("Edit", json!({ "path": "out/a.md", "content": "x" }), "")]), (l(&["out/a.md"]), vec![]), "pi");
        let mut bad = call("Write", json!({ "file_path": "no.md", "content": "x" }), "");
        bad[1]["content"][0]["is_error"] = json!(true);
        assert_eq!(wrote(vec![bad, run("rm a.md", ""), call("Read", json!({ "file_path": "b.md" }), "")]), (vec![], vec![]));
        let t = turn(HOMES, vec![call("Read", json!({ "file_path": "/home/coder/shop/src/a.ts" }), ""), run("cd shop/api && npm test; cd \"../my docs\"", ""), call("Bash", json!({ "command": "ls", "cwd": "/srv/x" }), "")]).trail();
        assert_eq!((t.files, t.folders), (vec!["/home/coder/shop/src/a.ts".to_string()], vec!["/srv/x".to_string(), "/home/coder/shop/my docs".into(), "/home/coder/shop/api".into(), "/home/coder/shop".into()]));
    }
}
