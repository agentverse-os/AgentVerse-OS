//! Secret-looking strings closed before a text is kept in a bot's memory, owner profile or diary (agentd `botmem`). The
//! shapes are those of the notification channels' regular expressions (agents `chanfmt`), written out by hand because
//! this crate takes no dependencies; the channels keep their regular expressions, and a test of the service crate holds
//! the two to the same answers. A safety net, not a guarantee: an unusual secret passes.
//!
//! Each shape is tried at every place of the text from the left, the longest run of its characters is taken, and the
//! shapes are applied one after another, each to what the one before left — as `Regex::replace_all` did them in turn.
//! Every run of characters is looked at a bounded number of times, so the work grows with the length of the text, not
//! with its square: a report of megabytes made to defeat it costs what any report of that size costs.
//!
//! Where it differs from the regular expressions, it closes more, not less: a "word character" is a letter, an ASCII
//! digit or `_` (the regex crate also counts the combining marks and the digits of other scripts, so it sees fewer word
//! edges), and the digits of a Telegram token are ASCII ones.

/// Close what looks like a key or a token: a key of a known shape becomes `mask` whole; a value after a name like
/// `password`, `API_KEY`, `token` becomes `mask` and the name stays. A value of digits alone (`max_token = 200000`) is a
/// number, not a secret.
pub fn mask_secrets(text: &str, mask: &str) -> String {
    let mut out = text.to_string();
    for shape in SHAPES { out = replace(&out, mask, *shape); }
    named(&out, mask)
}

/// Whether a text carries a secret of a well-known shape (a private key, a provider token) — the names with a value are
/// not counted here.
pub fn has_secret(text: &str) -> bool {
    let cs: Vec<char> = text.chars().collect();
    SHAPES.iter().any(|shape| { let mut i = 0; while i < cs.len() { match shape(&cs, i) { Ok(_) => return true, Err(next) => i = next.max(i + 1) } } false })
}

/// A shape at `i`: `Ok(end)` — its match starts here and ends there; `Err(next)` — no match starts anywhere before `next`
/// (at least `i + 1`), so the scan goes on from there.
type Shape = fn(&[char], usize) -> Result<usize, usize>;

const SHAPES: &[Shape] = &[private_key, openai, github, github_pat, gitlab, slack, aws, google, telegram, jwt, tk];

fn word(c: char) -> bool { c.is_alphabetic() || c.is_ascii_digit() || c == '_' }
/// `\b` before a match whose first character is a word character.
fn edge(cs: &[char], i: usize) -> bool { i == 0 || !word(cs[i - 1]) }
fn at(cs: &[char], i: usize, lit: &str) -> bool {
    let mut j = i;
    for c in lit.chars() { if cs.get(j) != Some(&c) { return false } j += 1; }
    true
}
/// The end of the longest run of `class` from `i`.
fn run(cs: &[char], i: usize, class: fn(char) -> bool) -> usize { let mut j = i; while j < cs.len() && class(cs[j]) { j += 1; } j }
const NO: Result<usize, usize> = Err(0);
/// A word-edged literal, then at least `min` characters of `class`. A run too short is skipped whole: every start inside
/// it would end at the same place, shorter still.
fn prefixed(cs: &[char], i: usize, lit: &str, class: fn(char) -> bool, min: usize) -> Result<usize, usize> {
    if !edge(cs, i) || !at(cs, i, lit) { return NO }
    let from = i + lit.chars().count();
    let end = run(cs, from, class);
    if end - from >= min { Ok(end) } else { Err(end) }
}
fn alnum(c: char) -> bool { c.is_ascii_alphanumeric() }
fn alnum_u(c: char) -> bool { c.is_ascii_alphanumeric() || c == '_' }
fn alnum_ud(c: char) -> bool { c.is_ascii_alphanumeric() || c == '_' || c == '-' }
fn alnum_d(c: char) -> bool { c.is_ascii_alphanumeric() || c == '-' }
fn upper_digit(c: char) -> bool { c.is_ascii_uppercase() || c.is_ascii_digit() }
fn lower_digit(c: char) -> bool { c.is_ascii_lowercase() || c.is_ascii_digit() }
fn upper_space(c: char) -> bool { c.is_ascii_uppercase() || c == ' ' }

/// `-----<word> [A-Z ]*PRIVATE KEY-----` at `i`: where its last dash ends.
fn key_line(cs: &[char], i: usize, word: &str) -> Option<usize> {
    if !at(cs, i, word) { return None }
    let from = i + word.chars().count();
    let end = run(cs, from, upper_space);
    // `[A-Z ]*` gives back to `PRIVATE KEY`: the run must end with it, and the dashes follow the run
    (end - from >= 11 && at(cs, end - 11, "PRIVATE KEY") && at(cs, end, "-----")).then_some(end + 5)
}
/// A private key: to its END line — or, when the END line is not there (a key cut short, pasted in part), to the end of
/// the text.
fn private_key(cs: &[char], i: usize) -> Result<usize, usize> {
    let Some(body) = key_line(cs, i, "-----BEGIN ") else { return NO };
    Ok((body..cs.len()).find_map(|p| key_line(cs, p, "-----END ")).unwrap_or(cs.len()))
}
fn openai(cs: &[char], i: usize) -> Result<usize, usize> { prefixed(cs, i, "sk-", alnum_ud, 16) }
fn github(cs: &[char], i: usize) -> Result<usize, usize> {
    if !edge(cs, i) || !at(cs, i, "gh") || !matches!(cs.get(i + 2), Some('p' | 'o' | 'u' | 's' | 'r')) || cs.get(i + 3) != Some(&'_') { return NO }
    let end = run(cs, i + 4, alnum);
    if end - (i + 4) >= 20 { Ok(end) } else { Err(end) }
}
fn github_pat(cs: &[char], i: usize) -> Result<usize, usize> { prefixed(cs, i, "github_pat_", alnum_u, 20) }
fn gitlab(cs: &[char], i: usize) -> Result<usize, usize> { prefixed(cs, i, "glpat-", alnum_ud, 16) }
fn slack(cs: &[char], i: usize) -> Result<usize, usize> {
    if !edge(cs, i) || !at(cs, i, "xox") || !matches!(cs.get(i + 3), Some('a' | 'b' | 'p' | 'r' | 's')) || cs.get(i + 4) != Some(&'-') { return NO }
    let end = run(cs, i + 5, alnum_d);
    if end - (i + 5) >= 10 { Ok(end) } else { Err(end) }
}
/// `AKIA` and exactly sixteen more, then the word ends.
fn aws(cs: &[char], i: usize) -> Result<usize, usize> {
    if !edge(cs, i) || !at(cs, i, "AKIA") { return NO }
    let end = i + 20;
    if end <= cs.len() && cs[i + 4..end].iter().all(|c| upper_digit(*c)) && (end == cs.len() || !word(cs[end])) { Ok(end) } else { NO }
}
fn google(cs: &[char], i: usize) -> Result<usize, usize> { prefixed(cs, i, "AIza", alnum_ud, 30) }
/// A Telegram bot token: 8 to 10 digits, `:AA`, at least thirty more.
fn telegram(cs: &[char], i: usize) -> Result<usize, usize> {
    if !edge(cs, i) || !cs.get(i).map(|c| c.is_ascii_digit()).unwrap_or(false) { return NO }
    // a run of digits has a word edge only at its first character: the run is looked at once
    let digits = run(cs, i, |c| c.is_ascii_digit());
    if !(8..=10).contains(&(digits - i)) || !at(cs, digits, ":AA") { return Err(digits) }
    let end = run(cs, digits + 3, alnum_ud);
    // a tail too short: only the digits are passed over — another token may start inside the tail (after a `-`), its
    // own `:AA` at the very place this tail ends
    if end - (digits + 3) >= 30 { Ok(end) } else { Err(digits) }
}
/// A JSON web token: `eyJ` and three dotted parts of at least ten. A start that fails fails for every start in the same
/// first run (it ends at the same place and the same dot is missing), so the scan goes on after it.
fn jwt(cs: &[char], i: usize) -> Result<usize, usize> {
    if !edge(cs, i) || !at(cs, i, "eyJ") { return NO }
    let a = run(cs, i + 3, alnum_ud);
    if a - (i + 3) < 10 || cs.get(a) != Some(&'.') { return Err(a) }
    let b = run(cs, a + 1, alnum_ud);
    if b - (a + 1) < 10 || cs.get(b) != Some(&'.') { return Err(a) }
    let c = run(cs, b + 1, alnum_ud);
    if c - (b + 1) >= 10 { Ok(c) } else { Err(a) }
}
fn tk(cs: &[char], i: usize) -> Result<usize, usize> { prefixed(cs, i, "tk_", lower_digit, 20) }

/// Every match of `shape` in `text` replaced with `mask`, left to right.
fn replace(text: &str, mask: &str, shape: Shape) -> String {
    let cs: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < cs.len() {
        match shape(&cs, i) {
            Ok(end) if end > i => { out.push_str(mask); i = end; }
            Ok(_) => { out.push(cs[i]); i += 1; }
            Err(next) => { let next = next.max(i + 1).min(cs.len()); out.extend(&cs[i..next]); i = next; }
        }
    }
    out
}

/// The words a name of a secret is made around (the hyphen ones are `api-key`, `access-key`).
const KEYWORDS: &[&str] = &["password", "passwd", "secret", "token", "apikey", "api_key", "api-key", "accesskey", "access_key", "access-key"];

/// `[a-z0-9_]*_` before the word, `_[a-z0-9_]+` after it, both optional: `db_password`, `token_value` — not a longer word
/// ("tokens" is a count). `n` is in lower case and holds only `[a-z0-9_-]`, so a part is "plain" when no hyphen is in it:
/// where the first and the last hyphen are is found once, and each place of a keyword is judged by them.
fn secret_name(n: &str) -> bool {
    let (first_dash, last_dash) = (n.find('-'), n.rfind('-'));
    KEYWORDS.iter().any(|kw| n.match_indices(kw).any(|(k, _)| {
        let j = k + kw.len();
        let pre_ok = k == 0 || (n.as_bytes()[k - 1] == b'_' && first_dash.map(|d| d >= k).unwrap_or(true));
        let post_ok = j == n.len() || (n.len() - j >= 2 && n.as_bytes()[j] == b'_' && last_dash.map(|d| d < j).unwrap_or(true));
        pre_ok && post_ok
    }))
}

/// A character of a name, as `(?i)[a-z0-9_]` (with `-` of `api-key`) takes it: the regex crate folds `ſ` to `s` and the
/// Kelvin sign to `k`, so they are taken for those letters.
fn name_char(c: char) -> Option<char> {
    match c { 'ſ' => Some('s'), '\u{212A}' => Some('k'), c if c.is_ascii_alphanumeric() || c == '_' || c == '-' => Some(c.to_ascii_lowercase()), _ => None }
}

/// Where a name of a secret that starts at `i` may end: the word that starts there, and — for `api-key`, `access-key` —
/// the word after its hyphen as well (`token_api-key`: "token_api" is a name too, but no value follows it). Each word is
/// looked at as the start of a name once and as its second half once.
fn name_ends(cs: &[char], i: usize) -> [Option<usize>; 2] {
    if !edge(cs, i) || !cs.get(i).and_then(|c| name_char(*c)).map(|c| c != '-').unwrap_or(false) { return [None, None] }
    let named_so = |a: usize, b: usize| cs[a..b].iter().map(|c| name_char(*c)).collect::<Option<String>>().map(|n| secret_name(&n)).unwrap_or(false);
    let w = run(cs, i, word);
    let first = named_so(i, w).then_some(w);
    let second = (cs.get(w) == Some(&'-')).then(|| run(cs, w + 1, word)).filter(|w2| *w2 > w + 1 && named_so(i, *w2));
    [first, second]
}

/// `password = …`, `API_KEY: …`, `token=…`: the name, `:` or `=` with spaces around, a quote — all stay; the value of at
/// least six characters is closed.
fn named(text: &str, mask: &str) -> String {
    let cs: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < cs.len() {
        if let Some((value_from, value_to)) = name_ends(&cs, i).into_iter().flatten().find_map(|e| value_after(&cs, e)) {
            let value: String = cs[value_from..value_to].iter().collect();
            // a value that is the mask already stays. It is looked for at the value's start too: a mask with a space in it
            // ends the value's run before it ends itself, and the text would grow by the mask's tail with every pass
            let closed = mask.chars().enumerate().all(|(k, c)| cs.get(value_from + k) == Some(&c));
            if closed || value.contains(mask) || value.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '_')) { out.extend(&cs[i..value_to]); }
            else { out.extend(&cs[i..value_from]); out.push_str(mask); }
            i = value_to;
            continue;
        }
        out.push(cs[i]);
        i += 1;
    }
    out
}

/// After a name: spaces, `:` or `=`, spaces, an optional quote, then the value — at least six characters that are not a
/// space, a quote, a backtick, a comma or a semicolon. Where the value starts and ends.
fn value_after(cs: &[char], e: usize) -> Option<(usize, usize)> {
    let mut p = run(cs, e, char::is_whitespace);
    if !matches!(cs.get(p), Some(':' | '=')) { return None }
    p = run(cs, p + 1, char::is_whitespace);
    if matches!(cs.get(p), Some('"' | '\'')) { p += 1; }
    let end = run(cs, p, |c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '`' | ',' | ';'));
    (end - p >= 6).then_some((p, end))
}

#[cfg(test)]
mod tests {
    use super::*;
    const M: &str = "[hidden]";

    /// A text closed once is not changed by closing it again — whatever the mask is: one with a space in it once grew by
    /// its tail with every pass ("password=[secret hidden] hidden]"), and a key after a name got it at the first.
    #[test]
    fn closing_twice_changes_nothing() {
        for mask in ["[secret hidden]", M, "“hidden”", "x x x"] {
            for text in ["key password=Zx81kkQ0q", "token: sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "API_KEY=\"abcdef123456\" and more", "password = 'hunter2hunter2', token=abcdef99", "max_token = 200000", "nothing here"] {
                let once = mask_secrets(text, mask);
                assert_eq!(mask_secrets(&once, mask), once, "{mask:?}: {text:?}");
                assert!(once.matches(mask).count() <= 2 && !once.contains("Zx81kkQ0q") && !once.contains("sk-ant-api03") && !once.contains("abcdef123456") && !once.contains("hunter2hunter2"), "{mask:?}: {once:?}");
            }
            assert_eq!(mask_secrets("token: sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", mask), format!("token: {mask}"), "a key after a name is closed once");
            assert_eq!(mask_secrets("key password=Zx81kkQ0q, go on", mask), format!("key password={mask}, go on"));
        }
    }

    #[test]
    fn known_shapes_are_closed_whole() {
        let gh = format!("ghp_{}", "a".repeat(36));
        assert_eq!(mask_secrets(&format!("key {gh} end"), M), "key [hidden] end");
        assert_eq!(mask_secrets("sk-abcdefghijklmnop1234 and further", M), "[hidden] and further");
        assert_eq!(mask_secrets("sk-short", M), "sk-short", "too short for a key");
        assert_eq!(mask_secrets("ask-abcdefghijklmnop1234", M), "ask-abcdefghijklmnop1234", "inside a word");
        assert_eq!(mask_secrets("AKIAABCDEFGHIJKLMNOP", M), M);
        assert_eq!(mask_secrets("AKIAABCDEFGHIJKLMNOPQ", M), "AKIAABCDEFGHIJKLMNOPQ", "seventeen is not an AWS key");
        assert_eq!(mask_secrets("bot 123456789:AAbcdefghijklmnopqrstuvwxyz0123456789 ok", M), "bot [hidden] ok");
        assert_eq!(mask_secrets("12345678901:AAbcdefghijklmnopqrstuvwxyz0123456789", M), "12345678901:AAbcdefghijklmnopqrstuvwxyz0123456789", "eleven digits");
        assert_eq!(mask_secrets("12345678:AAx-123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw", M), "12345678:AAx-[hidden]", "a second token inside the first one's short tail");
        assert!(has_secret("12345678:AAx-123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw"));
        assert_eq!(mask_secrets("t eyJhbGciOiJIUzI1.eyJzdWIiOiIxMjM0.SflKxwRJSMeKKF2QT4", M), "t [hidden]");
        assert_eq!(mask_secrets("eyJ-eyJhbGciOiJIUzI1.eyJzdWIiOiIxMjM0.SflKxwRJSMeKKF2QT4", M), M, "a start inside a run that has the dots");
        let key = "-----BEGIN RSA PRIVATE KEY-----\nMIIE\nabc\n-----END RSA PRIVATE KEY-----";
        assert_eq!(mask_secrets(&format!("here:\n{key}\nthe end"), M), "here:\n[hidden]\nthe end");
        assert_eq!(mask_secrets("here is the key:\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3Blbn", M), "here is the key:\n[hidden]", "cut short — to the end");
        assert!(has_secret(&gh) && has_secret(key) && !has_secret("password = hunter22") && !has_secret("an ordinary text"));
        // next to a sign that is no word character for the regular expressions either
        assert_eq!(mask_secrets(&format!("²{gh} ①sk-abcdefghijklmnop1234"), M), "²[hidden] ①[hidden]");
    }

    #[test]
    fn names_keep_the_name_and_close_the_value() {
        assert_eq!(mask_secrets("db_password=Zx81kkQ0 token_value: abcdef99", M), "db_password=[hidden] token_value: [hidden]");
        assert_eq!(mask_secrets("API_KEY: 'k3y-v4lue-x'", M), "API_KEY: '[hidden]'");
        assert_eq!(mask_secrets("my_api-key = s3cr3tv4l", M), "my_api-key = [hidden]");
        assert_eq!(mask_secrets("token_api-key=abcdefgh", M), "token_api-key=[hidden]");
        assert_eq!(mask_secrets("max_tokens = 200000, tokens: 12345678", M), "max_tokens = 200000, tokens: 12345678");
        assert_eq!(mask_secrets("token = 1.2.3_4567", M), "token = 1.2.3_4567", "digits alone are a number");
        assert_eq!(mask_secrets("password: abc", M), "password: abc", "too short to be one");
        assert_eq!(mask_secrets("secret=[hidden]x", M), "secret=[hidden]x", "closed already");
        assert_eq!(mask_secrets("Contraseña: qwerty123 password=qwerty123", M), "Contraseña: qwerty123 password=[hidden]");
        // the folds of the regex crate's (?i)
        assert_eq!(mask_secrets("paſsword=qwerty123 \u{212A}EY_token=qwerty123", M), "paſsword=[hidden] \u{212A}EY_token=[hidden]");
    }

    #[test]
    fn any_input_is_taken() {
        for s in ["", "-", "-----BEGIN ", "-----BEGIN PRIVATE KEY-----", "ghp_", "AKIA", "eyJ.", "123456789:AA", "token=", "api-", "é\u{301}", "🤖 sk-🤖", "-token=abcdefg"] {
            let _ = mask_secrets(s, M);
            let _ = has_secret(s);
        }
        assert_eq!(mask_secrets("-----BEGIN PRIVATE KEY-----", M), M);
    }

    /// Texts made to defeat it: each shape that could look at a run again and again, a megabyte of it, within a bound
    /// that a quadratic scan would miss by hours.
    #[test]
    fn a_megabyte_made_to_defeat_it_costs_what_a_megabyte_costs() {
        let big = |piece: &str| piece.repeat(1 << 20 >> piece.len().ilog2());
        for (what, text) in [("jwt without dots", big("eyJ-")), ("names inside one word", big("a_token")), ("keys too short", big("sk-x ")), ("digits and colons", big("12345678:A ")),
            ("headers without a key", big("-----BEGIN RSA ")), ("names with hyphens", big("api-key-")), ("spaces after a name", format!("token{}", " ".repeat(1 << 20)))] {
            let t = std::time::Instant::now();
            let masked = mask_secrets(&text, M);
            let found = has_secret(&text);
            let took = t.elapsed();
            assert!(took < std::time::Duration::from_secs(20), "{what}: {took:?}");
            assert!(!found && masked.len() >= text.len() / 2, "{what}");
        }
    }
}
