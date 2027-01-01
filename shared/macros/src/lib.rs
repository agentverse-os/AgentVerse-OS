//! `t!("workspace {name} is not running")` — the text in the language of whoever reads it. It is written in English, as `format!` takes
//! it, and the English text is the key of its translations: `i18n/<language>.json` of the crate that says it (shared/src/i18n.rs).
//!
//! * With nothing to put in it is a `&'static str`, with something — a `String`. What is put in goes as in `format!`: by the name of a
//!   variable, by a name given (`n = list.len()`) or in order; with any of its formats. A translation names the same pieces, in
//!   the order its language needs; those in order are `{0}`, `{1}` there.
//! * `text!("…")` is the same text for a constant: what it says is looked up each time it is read.
//! * `said!("…")` is the text of an error (`bail!(said!("…"))`, `.context(said!("…"))`): it is kept in English as well, for the log
//!   and for the code that has to know it.
use proc_macro::{Delimiter, Group, Literal, Punct, Spacing, TokenStream, TokenTree};

#[proc_macro]
pub fn t(input: TokenStream) -> TokenStream {
    match text_and_args(input).and_then(|(key, args)| call(&key, args, false)) { Ok(out) => out, Err(why) => refuse(&why) }
}

#[proc_macro]
pub fn said(input: TokenStream) -> TokenStream {
    match text_and_args(input).and_then(|(key, args)| call(&key, args, true)) { Ok(out) => out, Err(why) => refuse(&why) }
}

#[proc_macro]
pub fn text(input: TokenStream) -> TokenStream {
    match text_and_args(input) {
        Ok((key, args)) if args.is_empty() && matches!(pieces(&key), Ok(p) if p.is_empty()) => format!("::cloudos_shared::i18n::Text {{ words: &crate::i18n::WORDS, key: {} }}", Literal::string(&key)).parse().unwrap(),
        Ok(_) => refuse("a constant text has nothing put in: use t! where it is said"),
        Err(why) => refuse(&why),
    }
}

fn refuse(why: &str) -> TokenStream { format!("::core::compile_error!({})", Literal::string(why)).parse().unwrap() }

struct Arg { name: Option<String>, value: TokenStream }

fn text_and_args(input: TokenStream) -> Result<(String, Vec<Arg>), String> {
    let mut it = input.into_iter().peekable();
    let first = it.next().ok_or("a text is needed")?;
    let key = literal(&first)?;
    match it.next() { None => return Ok((key, Vec::new())), Some(TokenTree::Punct(p)) if p.as_char() == ',' => {} Some(x) => return Err(format!("a comma is needed before `{x}`")) }
    let (mut args, mut cur) = (Vec::new(), Vec::new());
    for x in it {
        if matches!(&x, TokenTree::Punct(p) if p.as_char() == ',') { args.push(arg(std::mem::take(&mut cur))?); } else { cur.push(x); }
    }
    if !cur.is_empty() { args.push(arg(cur)?); }
    Ok((key, args))
}

/// The text of a string literal; a macro may hand it over in a group of no marks.
fn literal(x: &TokenTree) -> Result<String, String> {
    match x {
        TokenTree::Group(g) if g.delimiter() == Delimiter::None => { let mut i = g.stream().into_iter(); match (i.next(), i.next()) { (Some(one), None) => literal(&one), _ => Err("the text is a string literal".into()) } }
        TokenTree::Literal(l) => unquote(&l.to_string()).ok_or_else(|| "the text is a string literal".into()),
        _ => Err("the text is a string literal".into()),
    }
}

fn unquote(s: &str) -> Option<String> {
    if let Some(r) = s.strip_prefix('r') { let n = r.chars().take_while(|c| *c == '#').count(); return Some(r.get(n + 1..r.len().checked_sub(n + 1)?)?.to_string()) }
    let body = s.strip_prefix('"')?.strip_suffix('"')?;
    let (mut out, mut it) = (String::new(), body.chars().peekable());
    while let Some(c) = it.next() {
        if c != '\\' { out.push(c); continue }
        match it.next()? {
            'n' => out.push('\n'), 't' => out.push('\t'), 'r' => out.push('\r'), '0' => out.push('\0'), '\\' => out.push('\\'), '"' => out.push('"'), '\'' => out.push('\''),
            'x' => { let h: String = [it.next()?, it.next()?].iter().collect(); out.push(u8::from_str_radix(&h, 16).ok()? as char) }
            'u' => { it.next()?; let mut h = String::new(); loop { match it.next()? { '}' => break, '_' => {} d => h.push(d) } } out.push(char::from_u32(u32::from_str_radix(&h, 16).ok()?)?) }
            '\n' => while it.peek().is_some_and(|c| c.is_whitespace()) { it.next(); },
            _ => return None,
        }
    }
    Some(out)
}

fn arg(tokens: Vec<TokenTree>) -> Result<Arg, String> {
    if let [TokenTree::Ident(n), TokenTree::Punct(p), rest @ ..] = tokens.as_slice() {
        if p.as_char() == '=' && p.spacing() == Spacing::Alone && !rest.is_empty() { return Ok(Arg { name: Some(n.to_string()), value: rest.iter().cloned().collect() }) }
    }
    if tokens.is_empty() { return Err("an empty argument".into()) }
    Ok(Arg { name: None, value: tokens.into_iter().collect() })
}

/// What is between the braces of `s`, in order: `("name", ":.2")`. `{{` and `}}` are braces.
fn pieces(s: &str) -> Result<Vec<(String, String)>, String> {
    let (mut out, mut it) = (Vec::new(), s.chars().peekable());
    while let Some(c) = it.next() {
        match c {
            '{' if it.peek() == Some(&'{') => { it.next(); }
            '}' if it.peek() == Some(&'}') => { it.next(); }
            '{' => {
                let mut p = String::new();
                loop { match it.next() { Some('}') => break, Some('{') | None => return Err(format!("a brace is not closed in {s:?}")), Some(x) => p.push(x) } }
                let (name, spec) = match p.find(':') { Some(i) => (p[..i].to_string(), p[i..].to_string()), None => (p, String::new()) };
                if spec.contains('$') || spec.contains('*') { return Err(format!("a width or a precision of an argument is not taken: format it before ({name}{spec})")) }
                out.push((name.trim().to_string(), spec));
            }
            '}' => return Err(format!("a brace is not opened in {s:?}")),
            _ => {}
        }
    }
    Ok(out)
}

/// `both` — in English too (`said!`).
fn call(key: &str, args: Vec<Arg>, both: bool) -> Result<TokenStream, String> {
    let whole = |one: String, text: bool| if both { format!("::cloudos_shared::i18n::Said::of(|| {}({one}))", if text { "::std::string::String::from" } else { "" }) } else { one };
    let ps = pieces(key)?;
    let quoted = Literal::string(key).to_string();
    if ps.is_empty() {
        if !args.is_empty() { return Err("nothing in the text takes the arguments".into()) }
        // (braces alone are to be undone, as `format!` does: a `String` then)
        if key.contains("{{") || key.contains("}}") { return Ok(whole(format!("::cloudos_shared::i18n::fill(&crate::i18n::WORDS, {quoted}, &[])"), false).parse().unwrap()) }
        return Ok(whole(format!("::cloudos_shared::i18n::tr(&crate::i18n::WORDS, {quoted})"), true).parse().unwrap());
    }
    let (mut next, mut used, mut list) = (0usize, vec![false; args.len()], String::new());
    for (name, spec) in &ps {
        let at = if name.is_empty() { next += 1; Some(next - 1) } else if let Ok(n) = name.parse::<usize>() { Some(n) } else { args.iter().position(|a| a.name.as_deref() == Some(name)) };
        let one = match at {
            Some(i) if i < args.len() => { used[i] = true; format!("&::core::format_args!({}, __a.{i})", Literal::string(&format!("{{{spec}}}"))) }
            Some(_) => return Err(format!("no argument for {{{name}{spec}}}")),
            None => format!("&::core::format_args!({})", Literal::string(&format!("{{{name}{spec}}}"))),
        };
        list.push_str(&one); list.push(',');
    }
    if let Some(i) = used.iter().position(|u| !u) { return Err(format!("argument {} is not in the text", args[i].name.clone().unwrap_or_else(|| i.to_string()))) }
    let call = whole(format!("::cloudos_shared::i18n::fill(&crate::i18n::WORDS, {quoted}, &[{list}])"), false);
    // (in a block of its own: what it borrows is let go before an `.await` of the same statement)
    if args.is_empty() { return Ok(format!("{{ let __s = {call}; __s }}").parse().unwrap()) }
    // the arguments once, in their order, as `format!` does
    let mut tuple = TokenStream::new();
    for a in args {
        tuple.extend([TokenTree::Punct(Punct::new('&', Spacing::Alone)), TokenTree::Group(Group::new(Delimiter::Parenthesis, a.value)), TokenTree::Punct(Punct::new(',', Spacing::Alone))]);
    }
    let mut out: TokenStream = "match".parse().unwrap();
    out.extend([TokenTree::Group(Group::new(Delimiter::Parenthesis, tuple))]);
    out.extend(format!("{{ __a => {call} }}").parse::<TokenStream>().unwrap());
    let mut block: TokenStream = "let __s =".parse().unwrap();
    block.extend(out);
    block.extend("; __s".parse::<TokenStream>().unwrap());
    Ok(TokenStream::from(TokenTree::Group(Group::new(Delimiter::Brace, block))))
}
