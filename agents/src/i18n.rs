//! The texts of this service in four languages: `i18n/<language>.json` (how — shared/src/i18n.rs). A page names its language in a cookie with
//! every request, and the service hands it on to the core. What nobody asked for — a push, a message to Telegram or Slack — is said in
//! the language the owner used last, kept in the store.
use crate::App;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap};
use axum::middleware::Next;
use axum::response::Response;
use serde_json::{json, Value};
use tracing_subscriber::fmt::{format::{FormatEvent, FormatFields, Writer}, FmtContext};
use tracing_subscriber::registry::LookupSpan;
use std::sync::Arc;

pub use cloudos_shared::i18n::{form, lang, with, Lang, Said, Text, Words, HEADER};
use cloudos_shared::i18n::{asked, header_of, named, owner, preferred, set_owner, within, Asked};
use std::sync::atomic::{AtomicBool, Ordering};

pub static WORDS: Words = Words::new(include_str!("../i18n/ru.json"), include_str!("../i18n/uk.json"), include_str!("../i18n/es.json"));
const KV: &str = "lang";
/// A name in the quotation marks of the language.
pub fn quoted(name: &str) -> String { t!("“{}”", name) }

/// The language of the last run, before anything is said. A service that has none yet asks the core for the owner's: until the owner opens a page, a
/// message to their phone is to be in it too.
pub fn start(app: &Arc<App>) {
    let kept = |app: &App| app.store.get_kv(KV).ok().flatten().and_then(|v| v.as_str().and_then(Lang::of));
    if let Some(l) = kept(app) { set_owner(l); return }
    let app = app.clone();
    tokio::spawn(async move {
        for _ in 0..60 {
            if app.core_get(ASKED).await.is_ok() { return }   // (`told` has heard which one it is)
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    });
}
/// What the core is asked when all that matters is the language: a small answer.
const ASKED: &str = "/settings/desktop";
/// What goes with a request to the core: the language of the page that is answered; nothing — the service asks by itself.
pub fn header_now() -> Option<reqwest::header::HeaderValue> { named().map(|l| reqwest::header::HeaderValue::from_static(header_of(l))) }
/// The core has answered a request that named no language, and says which one is the owner's: the Desktop, which never comes to this service, may have changed it.
pub fn told(app: &App, h: &reqwest::header::HeaderMap) {
    let Some((l, true)) = h.get(HEADER).and_then(|v| v.to_str().ok()).and_then(|v| asked(Some(v), None)) else { return };
    if set_owner(l) { write(app); }
}
/// Written down once it has stood for a moment: two pages open in two languages change it with every request of theirs.
fn keep(app: Arc<App>) {
    static DUE: AtomicBool = AtomicBool::new(false);
    if DUE.swap(true, Ordering::AcqRel) { return }
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(if cfg!(test) { 30 } else { 5000 })).await;
        DUE.store(false, Ordering::Release);
        write(&app);
    });
}
fn write(app: &App) { if let Err(e) = app.store.put_kv(KV, &json!(owner().code())) { tracing::warn!("the owner's language is not kept: {e:#}"); } }

fn of(h: &HeaderMap) -> Option<Asked> { let one = |k: &str| h.get(k).and_then(|v| v.to_str().ok()); asked(one(HEADER), one(header::COOKIE.as_str())) }
/// Around everything, the gate too: an answer is in the language of whoever asks.
pub async fn speak(req: Request, next: Next) -> Response { match of(req.headers()).or_else(|| preferred(req.headers().get(header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()))) { Some(l) => within(l, next.run(req)).await, None => next.run(req).await } }
/// Behind the gate: the owner's own request says which language is the owner's, and the core hears of it at once. A stranger at the login page says nothing for them.
pub async fn heed(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    if let Some((l, true)) = of(req.headers()).filter(|_| !crate::panelgate::stranger(req.extensions().get())) {
        if set_owner(l) { keep(app.clone()); let app = app.clone(); tokio::spawn(within((l, true), async move { let _ = app.core_get(ASKED).await; })); }
    }
    next.run(req).await
}

const WHAT: Text = text!("The agents of AgentVerse OS: chats, routines, models and spending");
const SHORTCUTS: [(&str, Text, Text, Text); 3] = [
    ("/agents/?new=1", text!("New chat"), text!("New"), text!("A chat with an agent in a workspace")),
    ("/agents/?section=inbox", text!("Inbox"), text!("Inbox"), text!("Permission requests and finished turns")),
    ("/agents/?section=chat", text!("Chat"), text!("Chat"), text!("A simple chat with a model")),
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

    /// A test in a process of its own: the owner's language is one for the whole process, and the other tests read theirs there.
    fn alone(name: &str) {
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args([name, "--exact", "--ignored", "--nocapture", "--test-threads=1"]).output().unwrap();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn the_core_is_asked_in_the_language_of_the_page() { alone("i18n::tests::helper_the_core_is_asked") }
    #[tokio::test]
    #[ignore = "run by the test above"]
    async fn helper_the_core_is_asked() {
        use super::Lang;
        use axum::response::IntoResponse;
        use cloudos_shared::i18n::owner;
        use std::sync::{Arc, Mutex};
        // (a core: what it is asked in, and the owner's language as it knows it, which it tells whoever names none)
        let asked: Arc<Mutex<Vec<String>>> = Default::default();
        let owners = Arc::new(Mutex::new("uk".to_string()));
        let (a, o) = (asked.clone(), owners.clone());
        let core = axum::Router::new().fallback(move |u: axum::http::Uri, h: axum::http::HeaderMap| { let (a, o) = (a.clone(), o.clone()); async move {
            let named = h.get(super::HEADER).and_then(|v| v.to_str().ok()).map(str::to_string);
            if let Some(l) = named.as_ref().filter(|l| !l.contains(';')) { *o.lock().unwrap() = l.clone(); }
            let told = [(super::HEADER, o.lock().unwrap().clone())];
            if u.path() == "/api/settings/desktop" { let v = axum::Json(serde_json::json!({})); return if named.is_none() { (told, v).into_response() } else { v.into_response() } }
            a.lock().unwrap().push(named.clone().unwrap_or("-".into()));
            let no = (axum::http::StatusCode::NOT_FOUND, axum::Json(serde_json::json!({ "error": "no existe", "en": "not found" })));
            if named.is_none() { (no.0, told, no.1).into_response() } else { no.into_response() }
        } });
        let (app, dir) = crate::ids::tests::app_over(core).await;
        // nobody has opened a page yet: the one the core knows
        super::start(&app);
        for _ in 0..100 { if owner() == Lang::Uk { break } tokio::time::sleep(std::time::Duration::from_millis(20)).await; }
        assert_eq!(owner(), Lang::Uk);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/agents/api", l.local_addr().unwrap());
        let r = crate::routes(app.clone()).layer(axum::middleware::from_fn(super::speak));
        tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
        let get = |path: &str, lang: &str| { let r = app.http.get(format!("{base}{path}")).header("cookie", format!("agentverse_lang={lang}")); async move { let r = r.send().await.unwrap(); (r.status().as_u16(), r.json::<serde_json::Value>().await.unwrap()) } };
        let (code, v) = get("/bots/000000000000/jobs", "es").await;
        assert!(code == 404 && v["en"].as_str().is_some_and(|e| e.is_ascii()) && v["error"] != v["en"], "{v}");
        assert_eq!(owner(), Lang::Es);
        for _ in 0..100 { if app.store.get_kv("lang").unwrap() == Some("es".into()) && *owners.lock().unwrap() == "es" { break } tokio::time::sleep(std::time::Duration::from_millis(20)).await; }
        assert_eq!((app.store.get_kv("lang").unwrap(), owners.lock().unwrap().as_str()), (Some("es".into()), "es"), "kept, and the core has heard of it");
        asked.lock().unwrap().clear();
        let e = super::with(Lang::Ru, || app.core_request(reqwest::Method::GET, "/projects/ws").unwrap().send()).await.unwrap();
        assert_eq!((e.status().as_u16(), asked.lock().unwrap().clone(), owner()), (404, vec!["ru;once".to_string()], Lang::Es));
        // what the service asks by itself is in nobody's name: the core answers in the owner's, and says which one that is now — the Desktop has changed it
        *owners.lock().unwrap() = "uk".into();
        let _ = app.core_get("/projects/ws").await.unwrap_err();
        assert_eq!((asked.lock().unwrap().last().unwrap().as_str(), owner()), ("-", Lang::Uk));
        let _ = std::fs::remove_dir_all(dir);
    }
}
