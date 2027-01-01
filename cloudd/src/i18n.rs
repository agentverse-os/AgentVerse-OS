//! The texts of the core in four languages: `i18n/<language>.json` (how — shared/src/i18n.rs). A page names its language in a cookie with every
//! request, a service of this host in a header; the core hands it on to the adapter of a workspace. What nobody asked for — the log of
//! events, a push — is said in the language the owner used last, kept in the store. So does a command in a terminal, unless
//! AGENTVERSE_LANG names another.
use crate::service::Service;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap};
use axum::middleware::Next;
use axum::response::Response;
use serde_json::{json, Value};
use tracing_subscriber::fmt::{format::{FormatEvent, FormatFields, Writer}, FmtContext};
use tracing_subscriber::registry::LookupSpan;

pub use cloudos_shared::i18n::{form, lang, with, Lang, Said, Text, Words, HEADER};
pub use cloudos_shared::i18n::{owner, within};
use cloudos_shared::i18n::{asked, header_of, known, preferred, set_owner, Asked};
use std::sync::atomic::{AtomicBool, Ordering};

pub static WORDS: Words = Words::new(include_str!("../i18n/ru.json"), include_str!("../i18n/uk.json"), include_str!("../i18n/es.json"));
const KV: &str = "lang";
/// Stands in the store of an installation made since the languages: one of before spoke Russian.
const NEW: &str = "lang.new";

/// The language of the last run, or the one chosen in the Desktop's appearance, or the one it has spoken so far: before anything is said.
pub fn start(svc: &Service) {
    let kept = svc.store.get_kv(KV).ok().flatten().and_then(|v| v.as_str().and_then(Lang::of));
    let chosen = || svc.store.get_kv("desktop.settings").ok().flatten().and_then(|v| v.pointer("/appearance/language").and_then(|l| l.as_str()).and_then(Lang::of));
    if let Some(l) = kept.or_else(chosen).or_else(|| if std::env::var_os("AGENTVERSE_LANG").is_none() { before(svc) } else { None }) { set_owner(l); }
}
/// An installation of before the languages goes on in Russian until the owner opens a page: what it says by itself — a push, the log of events — was in it all along.
fn before(svc: &Service) -> Option<Lang> {
    if svc.store.get_kv(NEW).ok()?.is_some() { return None }
    if !svc.store.recent_events(1).ok()?.is_empty() { return Some(Lang::Ru) }
    if let Err(e) = svc.store.put_kv(NEW, &json!(true)) { tracing::warn!("kv {NEW}: {e:#}"); }
    None
}

fn of(h: &HeaderMap) -> Option<Asked> { let one = |k: &str| h.get(k).and_then(|v| v.to_str().ok()); asked(one(HEADER), one(header::COOKIE.as_str())) }
/// Around everything, the login gate too: an answer is in the language of whoever asks. Who names none — a service by itself — hears which one is the owner's.
pub async fn speak(req: Request, next: Next) -> Response {
    if let Some(l) = of(req.headers()).or_else(|| preferred(req.headers().get(header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()))) { return within(l, next.run(req)).await }
    let mut r = next.run(req).await;
    if let Some(l) = known() { r.headers_mut().insert(HEADER, header::HeaderValue::from_static(header_of(l))); }
    r
}
/// Behind the gate: the owner's own request, or a service's for them, says which language is the owner's. A stranger at the login page
/// says nothing for them: with the login on, a caller with no session reaches the public routes alone.
pub async fn heed(State(svc): State<Service>, req: Request, next: Next) -> Response {
    let owner = match req.extensions().get::<crate::login::Caller>() { Some(crate::login::Caller::Anonymous) => svc.login.mode() != crate::config::PanelLogin::Enforce, Some(_) => true, None => false };
    if let Some((l, true)) = of(req.headers()).filter(|_| owner) { if set_owner(l) { keep(svc.clone()); } }
    next.run(req).await
}
/// Written down once it has stood for a moment: two pages open in two languages change it with every request of theirs.
fn keep(svc: Service) {
    static DUE: AtomicBool = AtomicBool::new(false);
    if DUE.swap(true, Ordering::AcqRel) { return }
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(if cfg!(test) { 30 } else { 5000 })).await;
        DUE.store(false, Ordering::Release);
        if let Err(e) = svc.store.put_kv(KV, &json!(owner().code())) { tracing::warn!("the owner's language is not kept: {e:#}"); }
    });
}
/// What a request to another program is given: the language of the moment, when somebody has named one.
pub fn speaks() -> reqwest::header::HeaderMap { known().map(|l| (reqwest::header::HeaderName::from_static(HEADER), reqwest::header::HeaderValue::from_static(header_of(l)))).into_iter().collect() }

const WHAT: Text = text!("AgentVerse OS: the agents and the desktop of your server");
const SHORTCUTS: [(&str, Text, Text, Text); 4] = [
    ("/agents/?new=1", text!("New chat"), text!("New"), text!("A chat with an agent in a workspace")),
    ("/agents/?section=inbox", text!("Inbox"), text!("Inbox"), text!("Permission requests and finished turns")),
    ("/agents/?section=chat", text!("Chat"), text!("Chat"), text!("A simple chat with a model")),
    ("/?src=shortcut", text!("Desktop"), text!("Desktop"), text!("Projects, apps and settings of the server")),
];
/// The manifest of the app, which is in English in the build, in the owner's language: what a phone shows of it — the description and the shortcuts.
/// (A browser asks for a manifest without the cookies of the page, so it is the language the owner used last.)
pub(crate) fn manifest(src: &[u8]) -> Option<Vec<u8>> {
    let mut v: serde_json::Value = serde_json::from_slice(src).ok()?;
    v["lang"] = lang().code().into();
    v["description"] = WHAT.now().into();
    for s in v["shortcuts"].as_array_mut()? {
        let Some((_, name, short, about)) = SHORTCUTS.iter().find(|x| s["url"] == x.0) else { continue };
        s["name"] = name.now().into(); s["short_name"] = short.now().into(); s["description"] = about.now().into();
    }
    serde_json::to_vec(&v).ok()
}

/// A text in every language, one after another: for what stays where it was put — a configuration that followed the language of whoever asked
/// last would be written again each time.
pub fn in_all(f: impl Fn() -> String) -> String { Lang::ALL.iter().map(|l| with(*l, &f)).collect() }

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

    /// The script a server is connected by and the command of a sign-in terminal are shell in every language.
    #[test]
    fn the_scripts_are_whole_in_every_language() {
        for l in super::Lang::ALL {
            let mut cmds: Vec<String> = super::with(l, || ["claude", "codex", "antigravity"].iter().map(|p| crate::accounts::login_terminal_cmd(p, "/home/coder/it's here").unwrap()).collect());
            cmds.push(super::with(l, || super::WORDS.shell(crate::hosts::INSTALL_SH)));
            for c in cmds {
                assert!(!c.contains('«') || l != super::Lang::En, "{l:?}: {c}");
                let out = std::process::Command::new("bash").args(["-n", "-c", &c]).output().unwrap();
                assert!(out.status.success(), "{l:?}: {}\n{c}", String::from_utf8_lossy(&out.stderr));
            }
        }
    }

    /// What the core makes of a refusal — the code of its answer, and the English beside the words — is the same whoever asks: an adapter's words handed on, a
    /// refusal put together of constants, one that is a constant.
    #[test]
    fn a_refusal_is_known_in_every_language() {
        use axum::response::IntoResponse;
        use futures_util::FutureExt;
        use http_body_util::BodyExt;
        let answer = |l: super::Lang, e: &dyn Fn() -> anyhow::Error| super::with(l, || {
            let r = crate::api::ApiError::from(e()).into_response();
            let code = r.status().as_u16();
            (code, serde_json::from_slice::<serde_json::Value>(&r.into_body().collect().now_or_never().unwrap().unwrap().to_bytes()).unwrap())
        });
        let adapter = |code: u16, en: &'static str, es: &'static str| move || crate::agentd::refused(code, &serde_json::json!({ "error": if super::lang() == super::Lang::Es { es } else { en }, "en": en }));
        let bad = crate::model::NetException { to: "169.254.1.1".into(), port: None, note: String::new() };
        let cases: [(u16, Box<dyn Fn() -> anyhow::Error>); 5] = [
            (409, Box::new(adapter(409, "number 7 is taken by another message — nothing was changed", "el número 7 lo ocupa otro mensaje — no se ha cambiado nada"))),
            (404, Box::new(adapter(404, "not found", "no encontrado"))),
            (400, Box::new(adapter(400, "the mode is unknown", "modo desconocido"))),
            (400, Box::new(move || crate::wsnet::normalize_exceptions(vec![bad.clone()], "10.77").unwrap_err())),
            (500, Box::new(|| anyhow::anyhow!(crate::limits::MSG_SHARED))),
        ];
        for (code, e) in &cases {
            let (got, en) = answer(super::Lang::En, e);
            assert!(got == *code && en.get("en").is_none(), "{got}: {en}");
            let (got, es) = answer(super::Lang::Es, e);
            assert!(got == *code && es["en"] == en["error"] && es["error"] != en["error"], "{got}: {es}");
        }
    }

    /// An installation of before the languages spoke Russian and goes on so; a new one — and one that was new with them — does not.
    #[test]
    fn an_installation_of_before_goes_on_in_russian() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        assert!(s.store.recent_events(1).unwrap().is_empty() && super::before(&s).is_none());
        s.store.event("core", "-", "started").unwrap();
        assert_eq!(super::before(&s), None, "it was new at its first start");
        s.store.delete_kv(super::NEW).unwrap();
        assert_eq!((super::before(&s), s.store.get_kv(super::NEW).unwrap()), (Some(super::Lang::Ru), None));
    }

    /// A test in a process of its own: the owner's language is one for the whole process, and the other tests read theirs there.
    fn alone(name: &str) {
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args([name, "--exact", "--ignored", "--nocapture", "--test-threads=1"]).output().unwrap();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn an_answer_is_in_the_language_of_whoever_asks() { alone("i18n::tests::helper_whoever_asks") }
    #[tokio::test]
    #[ignore = "run by the test above"]
    async fn helper_whoever_asks() {
        use super::{owner, Lang};
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        let d = tempfile::tempdir().unwrap();
        let s = crate::tests::test_service(d.path(), d.path().join("incus.sock"));
        let app = crate::api::router(s.clone());
        let ask = |k: &'static str, v: &'static str| { let app = app.clone(); async move {
            let r = app.oneshot(axum::http::Request::get("/api/projects/nowhere").header(k, v).body(axum::body::Body::empty()).unwrap()).await.unwrap();
            let code = r.status().as_u16();
            let v: serde_json::Value = serde_json::from_slice(&r.into_body().collect().await.unwrap().to_bytes()).unwrap();
            (code, v["error"].as_str().unwrap().to_string(), v["en"].as_str().map(str::to_string))
        } };
        // (nobody has named a language yet: a page of before is answered in the browser's, and that is no word of the owner)
        let first = ask("accept-language", "es-ES,es;q=0.9,en;q=0.8").await;
        assert_eq!(s.store.get_kv("lang").unwrap(), None);
        let en = ask("cookie", "x=1; agentverse_lang=en").await;
        assert_eq!((en.0, en.2, owner()), (404, None, Lang::En));
        assert_eq!(ask("accept-language", "es").await.1, en.1, "… the owner's from then on");
        let es = ask("cookie", "agentverse_lang=es").await;
        assert_eq!(first.1, es.1);
        assert!(es.0 == 404 && es.1 != en.1 && es.2.as_deref() == Some(en.1.as_str()), "{es:?}");
        assert_eq!(owner(), Lang::Es, "the language the owner used last");
        for _ in 0..100 { if s.store.get_kv("lang").unwrap() == Some("es".into()) { break } tokio::time::sleep(std::time::Duration::from_millis(20)).await; }
        assert_eq!(s.store.get_kv("lang").unwrap(), Some("es".into()), "… kept");
        // one of a single answer — a script's, a guess of the browser's handed on by a service — is not the owner's
        assert_ne!(ask("x-agentverse-lang", "uk;once").await.1, es.1);
        assert_eq!(owner(), Lang::Es);
        // a service of this host names it in a header; a language there is no dictionary for changes nothing
        assert_ne!(ask("x-agentverse-lang", "uk").await.1, es.1);
        assert_eq!((ask("x-agentverse-lang", "de").await.0, owner()), (404, Lang::Uk));
        // … and the core hands it on to the adapter: the owner's, or the one of the answer alone
        assert_eq!((super::speaks().get(super::HEADER).unwrap(), super::with(Lang::Ru, super::speaks).get(super::HEADER).unwrap()), (&axum::http::HeaderValue::from_static("uk"), &axum::http::HeaderValue::from_static("ru;once")));
        // who names none hears which one is the owner's
        let r = app.clone().oneshot(axum::http::Request::get("/api/projects/nowhere").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.headers().get(super::HEADER).unwrap(), "uk");
    }
}
