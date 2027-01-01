//! The texts of the adapter in four languages: `i18n/<language>.json` (how — shared/src/i18n.rs). The core names the language with every
//! request; what the adapter says by itself — a note in a chat, a line of a diary's date — is in the one named last, kept beside its
//! data. What a model reads is in English.
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use serde_json::{json, Value};
use tracing_subscriber::fmt::{format::{FormatEvent, FormatFields, Writer}, FmtContext};
use tracing_subscriber::registry::LookupSpan;
use std::path::PathBuf;
use std::sync::OnceLock;

pub use cloudos_shared::i18n::{form, lang, with, Lang, Said, Text, Words, HEADER};
use cloudos_shared::i18n::{asked, owner, set_owner, within};
use std::sync::atomic::{AtomicBool, Ordering};

pub static WORDS: Words = Words::new(include_str!("../i18n/ru.json"), include_str!("../i18n/uk.json"), include_str!("../i18n/es.json"));
/// A text that is the same in every language, where a translated one may stand.
pub const fn plain(key: &'static str) -> Text { Text { words: &WORDS, key } }
pub const NOTHING: Text = plain("");
static FILE: OnceLock<PathBuf> = OnceLock::new();

/// The language of the last run, before anything is said. An adapter laid over one of before the languages goes on in Russian until the core names
/// another: the chats it takes up are told of its restart in the language they were told everything in.
pub fn start(data: &std::path::Path) {
    let f = data.join("lang");
    let before = || std::env::var_os("AGENTVERSE_LANG").is_none() && std::fs::read_dir(data.join("sessions")).is_ok_and(|mut d| d.next().is_some());
    if let Some(l) = std::fs::read_to_string(&f).ok().and_then(|s| Lang::of(&s)).or_else(|| before().then_some(Lang::Ru)) { set_owner(l); }
    let _ = FILE.set(f);
}
/// A request of the core, behind the check of its token: answered in its language, which is the owner's from now on when the core says so.
pub async fn speak(req: Request, next: Next) -> Response {
    let Some(l) = asked(req.headers().get(HEADER).and_then(|v| v.to_str().ok()), None) else { return next.run(req).await };
    if l.1 && set_owner(l.0) { keep(); }
    within(l, next.run(req)).await
}
/// Written down once it has stood for a moment: two pages open in two languages change it with every request of theirs.
fn keep() {
    static DUE: AtomicBool = AtomicBool::new(false);
    let Some(f) = FILE.get() else { return };
    if DUE.swap(true, Ordering::AcqRel) { return }
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(if cfg!(test) { 30 } else { 5000 })).await;
        DUE.store(false, Ordering::Release);
        if let Err(e) = std::fs::write(f, owner().code()) { tracing::warn!("the owner's language is not kept: {e}"); }
    });
}

/// What another service said in its answer: `error`, and `en` — the same in English when it was said in another language.
pub fn heard(v: &Value) -> Option<Said> { let words = v.get("error")?.as_str()?; Some(Said::heard(words.into(), v.get("en").and_then(|e| e.as_str()).map(str::to_string))) }
/// The body of a refusal: what it says, and its English beside it — who has to know an error by its words looks there.
pub fn body(s: &Said) -> Value { let mut v = json!({ "error": s.now() }); if let Some(e) = s.beside() { v["en"] = json!(e); } v }
/// An error in English, whole: for the code that has to know it.
pub fn en(e: &anyhow::Error) -> String { with(Lang::En, || format!("{e:#}")) }
/// … and as a text of two languages.
pub fn said(e: &anyhow::Error) -> Said { Said::of(|| format!("{e:#}")) }

/// The log is in English, whatever language a text in it was said in.
pub struct English<F>(pub F);
impl<S, N, F> FormatEvent<S, N> for English<F>
where S: tracing::Subscriber + for<'a> LookupSpan<'a>, N: for<'a> FormatFields<'a> + 'static, F: FormatEvent<S, N> {
    fn format_event(&self, ctx: &FmtContext<'_, S, N>, w: Writer<'_>, ev: &tracing::Event<'_>) -> std::fmt::Result { with(Lang::En, || self.0.format_event(ctx, w, ev)) }
}

/// An answer without the English beside its words: what a test compares whole.
#[cfg(test)]
pub fn bare(mut v: Value) -> Value {
    match &mut v {
        Value::Object(o) => { if o.contains_key("error") { o.remove("en"); } for x in o.values_mut() { *x = bare(x.take()); } }
        Value::Array(l) => for x in l { *x = bare(x.take()); },
        _ => {}
    }
    v
}

#[cfg(test)]
mod tests {
    /// Every text of this service has its translations, each puts in the same, and nothing in the dictionaries is said no more.
    #[test]
    fn the_dictionaries_are_whole() {
        fn read(d: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() { read(&p, out) } else if p.extension().is_some_and(|x| x == "rs") { out.push(std::fs::read_to_string(p).unwrap()) }
            }
        }
        let mut src = Vec::new();
        read(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut src);
        let bad = cloudos_shared::i18n::check(&src, [include_str!("../i18n/ru.json"), include_str!("../i18n/uk.json"), include_str!("../i18n/es.json")]);
        assert!(bad.is_empty(), "{} to mend:\n{}", bad.len(), bad.iter().take(400).cloned().collect::<Vec<_>>().join("\n"));
    }

    /// The commands of the terminals are shell in every language: nothing a translation says breaks the line it stands in.
    #[test]
    fn the_scripts_are_whole_in_every_language() {
        for l in super::Lang::ALL {
            let mut cmds: Vec<String> = super::with(l, || crate::engines::ENGINES.iter().flat_map(|e| [false, true].map(|gate| crate::engines::install_cmd(e, gate).pop().unwrap())).collect());
            cmds.push(super::with(l, || crate::browser::install_cmd().pop().unwrap()));
            for c in cmds {
                assert!(!c.contains('«') || l != super::Lang::En, "{l:?}: {c}");
                let out = std::process::Command::new("bash").args(["-n", "-c", &c]).output().unwrap();
                assert!(out.status.success(), "{l:?}: {}\n{c}", String::from_utf8_lossy(&out.stderr));
            }
        }
    }

    /// A test in a process of its own: the owner's language is one for the whole process, and the other tests read theirs there.
    fn alone(name: &str) {
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args([name, "--exact", "--ignored", "--nocapture", "--test-threads=1"]).output().unwrap();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn the_core_names_the_language() { alone("i18n::tests::helper_the_core_names") }
    #[tokio::test]
    #[ignore = "run by the test above"]
    async fn helper_the_core_names() {
        use super::{lang, Lang};
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        let d = std::env::temp_dir().join(format!("agentd-lang-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("lang"), "uk").unwrap();
        super::start(&d);
        assert_eq!(lang(), Lang::Uk, "the language of the last run");
        let app: axum::Router = axum::Router::new().route("/x", axum::routing::get(|| async { lang().code() })).layer(axum::middleware::from_fn(super::speak));
        let ask = |l: Option<&'static str>| { let app = app.clone(); async move {
            let mut r = axum::http::Request::get("/x"); if let Some(l) = l { r = r.header(super::HEADER, l); }
            String::from_utf8(app.oneshot(r.body(axum::body::Body::empty()).unwrap()).await.unwrap().into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
        } };
        assert_eq!((ask(None).await, ask(Some("es")).await, ask(None).await), ("uk".into(), "es".into(), "es".into()), "… and of the last request");
        assert_eq!((ask(Some("ru;once")).await, ask(None).await), ("ru".into(), "es".into()), "one of a single answer is not the owner's");
        for _ in 0..100 { if std::fs::read_to_string(d.join("lang")).unwrap() == "es" { break } tokio::time::sleep(std::time::Duration::from_millis(20)).await; }
        assert_eq!(std::fs::read_to_string(d.join("lang")).unwrap(), "es");
        let _ = std::fs::remove_dir_all(&d);
    }
}
