//! What a workspace names is not trusted. An id that came from a workspace goes into an address of the core only when it
//! is plain, and every address the service sends to the core is checked once more before it leaves: the HTTP client
//! folds dot segments, so `/projects/ws/sessions/../../other?/prompt` would reach another project.
use serde_json::Value;

/// An id that came from a workspace (a conversation, a request) and goes into an address of the core: plain characters only.
pub(crate) fn plain_id(s: &str) -> bool { !s.is_empty() && s.len() <= 120 && s != "." && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':')) && !s.contains("..") }

/// A model's name that came from a workspace — the core's expense ledger takes it from the usage records the workspaces
/// write — and is about to become a row of the service's price table, a file of every bot and a line on the screens: the
/// length of an id and the characters a model's id is written with (`anthropic/claude-opus-5.5`, `gpt-6.2-sol:batch`,
/// `claude-fable-5-2[1m]`, `claude-3-5-sonnet@20240620`), nothing else. The same rule as `plain_model` of the core
/// (cloudd/src/agentd.rs), which keeps such a name out of the ledger; a core from before that rule still gives them.
pub(crate) fn model_name(s: &str) -> bool { !s.is_empty() && s.len() <= 120 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/' | '@' | '[' | ']')) }

/// The refusal when an adapter answers with the id of a conversation that is not plain.
pub(crate) const BAD_SESSION_ID: crate::i18n::Text = text!("the adapter returned a bad chat id");

/// The id of the conversation the core answered with (`{"id": …}` of a session it made), only when it is plain. Nothing
/// is to be called with the other kind: not even a DELETE to clean it up.
pub(crate) fn session_id(v: &Value) -> anyhow::Result<String> {
    let id = v.get("id").and_then(|i| i.as_str()).unwrap_or("");
    if plain_id(id) { return Ok(id.to_string()) }
    tracing::warn!("{BAD_SESSION_ID}: {:?}", id.chars().take(120).collect::<String>());
    anyhow::bail!(BAD_SESSION_ID)
}

fn hex(c: u8) -> Option<u8> { (c as char).to_digit(16).map(|d| d as u8) }
/// `%XX` decoded once; a `%` that does not start an escape stays as it is.
fn percent_decoded(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 3 <= b.len() { if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) { out.push(h * 16 + l); i += 3; continue } }
        out.push(b[i]); i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A path to the core (`/projects/…`, a query allowed after `?`) that stays at the place it names. The part before the
/// query is decoded once (the client takes `%2e` for a dot); no segment of it may be empty (but the leading one), `.` or
/// `..`; no backslash (a slash for the client), control character or whitespace (the client drops tabs and line breaks:
/// `.\t.` is `..`); no encoded slash or backslash. A `#` anywhere is refused too: what follows it is never sent.
pub(crate) fn core_path_ok(path: &str) -> bool {
    if path.contains('#') { return false }
    let raw = path.split('?').next().unwrap_or("");
    if !raw.starts_with('/') { return false }
    let lower = raw.to_ascii_lowercase();
    if lower.contains("%2f") || lower.contains("%5c") { return false }
    let decoded = percent_decoded(raw);
    if decoded.chars().any(|c| c == '\\' || c.is_control() || c.is_whitespace()) { return false }
    decoded.split('/').skip(1).all(|s| !s.is_empty() && s != "." && s != "..")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::App;
    use axum::http::{Method, Uri};
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    /// A core that writes down every request it gets ("METHOD /path?query") and answers it as told (`{"ok": true}` when
    /// nothing was told for that method and path).
    #[derive(Default)]
    pub(crate) struct Recorder { hits: Mutex<Vec<String>>, answers: Mutex<Vec<(String, Value)>> }
    impl Recorder {
        pub fn seen(&self) -> Vec<String> { self.hits.lock().unwrap().clone() }
        /// `what` — "METHOD /api/path", without the query
        pub fn answer(&self, what: &str, v: Value) { self.answers.lock().unwrap().insert(0, (what.to_string(), v)); }
        fn reply(&self, m: &Method, u: &Uri) -> Value {
            let what = format!("{m} {}", u.path());
            self.answers.lock().unwrap().iter().find(|(w, _)| *w == what).map(|(_, v)| v.clone()).unwrap_or_else(|| json!({ "ok": true }))
        }
    }

    /// The service over a recording core.
    pub(crate) async fn app_over_a_recorder() -> (Arc<App>, Arc<Recorder>, std::path::PathBuf) {
        let rec = Arc::new(Recorder::default());
        let r2 = rec.clone();
        let router = axum::Router::new().fallback(move |m: Method, u: Uri| { let r = r2.clone(); async move { r.hits.lock().unwrap().push(format!("{m} {u}")); axum::Json(r.reply(&m, &u)) } });
        let (app, dir) = app_over(router).await;
        (app, rec, dir)
    }

    /// The service over a core made of `router`, on a loopback port.
    pub(crate) async fn app_over(router: axum::Router) -> (Arc<App>, std::path::PathBuf) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, router).await.unwrap(); });
        app_at(format!("http://{addr}"))
    }
    /// The service over a core at `cloudd` (a test that puts something in front of its core: botwake.rs, one that stops
    /// answering).
    pub(crate) fn app_at(cloudd: String) -> (Arc<App>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("agents-ids-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
        let app = Arc::new(App { http: reqwest::Client::new(), core_http: crate::core_client().unwrap(), cloudd, store: crate::store::Store::open(&dir).unwrap(), data: dir.clone(), chat: Default::default(), runs: Default::default(), scratch_busy: Default::default(), scratch_error: Default::default(),
            hub: Default::default(), voice_streams: Arc::new(tokio::sync::Semaphore::new(1)), push: Default::default(), share: Default::default(), channels: Default::default(), bots: Default::default(), csp: Default::default(), mcp_id: Default::default(), loopback: Default::default(), talk: Default::default(), read: Default::default() });
        // never the key file of the machine the tests run on: no key, unless a test gives one (`give_key`)
        *app.channels.key_file.lock().unwrap() = dir.join("no-key-here");
        (app, dir)
    }

    /// The service started anew over the store and the core of `app` (a restart: nothing of its memory is left).
    pub(crate) fn reopen(app: &App) -> Arc<App> {
        let dir = app.data.clone();
        let again = Arc::new(App { http: reqwest::Client::new(), core_http: crate::core_client().unwrap(), cloudd: app.cloudd.clone(), store: crate::store::Store::open(&dir).unwrap(), data: dir.clone(), chat: Default::default(), runs: Default::default(), scratch_busy: Default::default(), scratch_error: Default::default(),
            hub: Default::default(), voice_streams: Arc::new(tokio::sync::Semaphore::new(1)), push: Default::default(), share: Default::default(), channels: Default::default(), bots: Default::default(), csp: Default::default(), mcp_id: Default::default(), loopback: Default::default(), talk: Default::default(), read: Default::default() });
        *again.channels.key_file.lock().unwrap() = dir.join("no-key-here");
        again
    }

    /// An invented install key the tests give the service.
    pub(crate) const TEST_KEY: &str = "7e57c0de7e57c0de7e57c0de7e57c0de7e57c0de7e57c0de7e57c0de7e57c0de";
    /// A key file in `dir` holding `key`, made the service's.
    pub(crate) fn give_key(app: &App, dir: &std::path::Path, key: &str) -> std::path::PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let f = dir.join("internal.token");
        std::fs::write(&f, key).unwrap();
        *app.channels.key_file.lock().unwrap() = f.clone();
        f
    }
    /// What a core was shown as the install key, request by request: ("METHOD /path", the key, or "-" for none).
    #[derive(Default)]
    pub(crate) struct KeyLog(Mutex<Vec<(String, String)>>);
    impl KeyLog {
        pub fn seen(&self) -> Vec<(String, String)> { self.0.lock().unwrap().clone() }
        pub fn paths(&self) -> Vec<String> { self.seen().into_iter().map(|(p, _)| p).collect() }
        /// The requests that did not show `TEST_KEY` — the key itself is never printed. Something must have come.
        pub fn unkeyed(&self) -> Vec<String> {
            let s = self.seen();
            assert!(!s.is_empty(), "nothing reached the core");
            s.into_iter().filter(|(_, k)| k != TEST_KEY).map(|(p, k)| format!("{p} ← {}", if k == "-" { "no key" } else { "another key" })).collect()
        }
    }
    /// `router`, writing down every request it gets with the key it showed.
    pub(crate) fn keys_of(router: axum::Router) -> (axum::Router, Arc<KeyLog>) {
        let log = Arc::new(KeyLog::default());
        let l = log.clone();
        let router = router.layer(axum::middleware::from_fn(move |req: axum::extract::Request, next: axum::middleware::Next| {
            let l = l.clone();
            async move {
                // every value the header came with: a second one passed on from a browser is seen
                let k = req.headers().get_all(crate::channels::INTERNAL_KEY_HEADER).iter().map(|v| v.to_str().unwrap_or("?")).collect::<Vec<_>>().join(",");
                l.0.lock().unwrap().push((format!("{} {}", req.method(), req.uri().path()), if k.is_empty() { "-".into() } else { k }));
                next.run(req).await
            }
        }));
        (router, log)
    }
    /// The service with `TEST_KEY` in its key file, over a core made of `router` that writes down the keys it is shown.
    pub(crate) async fn app_over_keyed(router: axum::Router) -> (Arc<App>, Arc<KeyLog>, std::path::PathBuf) {
        let (router, log) = keys_of(router);
        let (app, dir) = app_over(router).await;
        give_key(&app, &dir, TEST_KEY);
        (app, log, dir)
    }
    /// A core that answers every request with `{"ok": true}` and every WebSocket with a socket that stays open.
    pub(crate) fn any_core() -> axum::Router { axum::Router::new().fallback(answer_any) }
    pub(crate) async fn answer_any(req: axum::extract::Request) -> axum::response::Response {
        use axum::extract::{ws::WebSocketUpgrade, FromRequestParts};
        let (mut parts, _) = req.into_parts();
        match <WebSocketUpgrade as FromRequestParts<()>>::from_request_parts(&mut parts, &()).await {
            Ok(ws) => ws.on_upgrade(|mut s| async move { while let Some(Ok(_)) = s.recv().await {} }),
            Err(_) => axum::response::IntoResponse::into_response(axum::Json(json!({ "ok": true }))),
        }
    }

    #[test]
    fn plain_ids_and_paths_that_stay_in_place() {
        for bad in ["../internal", "a/b", "ws\tx", "", "a..b", "ws?x=1", ".", "a b", "a%2e"] { assert!(!plain_id(bad), "{bad:?}"); }
        for good in ["northwind", "3349b1e1-b3f7-4883-ad1c-bca20eb68e5b", "rt_3a2e8e18", "toolu_01ABC", "call:1", "v1.2"] { assert!(plain_id(good), "{good}"); }
        for good in ["/projects?all=1", "/usage?days=1", "/projects/ws/sessions/abc/events?since=3&limit=400", "/projects/ws/search?q=a%20b%2F..&limit=5", "/status", "/projects/ws/fs/file?path=../x"] { assert!(core_path_ok(good), "{good}"); }
        for bad in ["/projects/ws/sessions/../../victim?/prompt", "/projects/ws/sessions/%2e%2e/%2E%2e/victim", "/projects/ws/sessions/..%2fvictim", "/projects/ws/sessions/..%5Cvictim",
            "/projects/ws/sessions/a\\b", "/projects/ws/sessions/x y/prompt", "/projects/ws/sessions/.\t./x", "/projects/ws/sessions/./prompt", "/projects/ws/sessions//prompt",
            "/projects/ws/sessions/x#/prompt", "/projects/ws/sessions/x%0a/prompt", "/projects/ws/", "projects/ws", "", "/projects/ws/sessions/%2e"] {
            assert!(!core_path_ok(bad), "{bad:?}");
        }
        assert_eq!(session_id(&json!({ "id": "5e550001" })).unwrap(), "5e550001");
        for bad in [json!({ "id": "../../victim?" }), json!({ "id": "" }), json!({}), json!({ "id": 7 })] { assert_eq!(session_id(&bad).unwrap_err().to_string(), BAD_SESSION_ID); }
    }

    /// An adapter answers with `../../victim?` for the id of a conversation: the "send the task" that follows and the
    /// cleanup after it would be a POST and a DELETE of another project. Neither leaves the service; plain paths still go.
    #[tokio::test]
    async fn the_core_never_gets_a_path_that_leaves_its_place() {
        let (app, rec, dir) = app_over_a_recorder().await;
        let (ws, sid) = ("ws", "../../victim?");
        let e = app.core_post(&format!("/projects/{}/sessions/{sid}/prompt", ws), &json!({ "content": "x" })).await.unwrap_err();
        assert_eq!(format!("{e:#}"), "a bad path to the core");
        assert!(app.core_delete(&format!("/projects/{}/sessions/{sid}", ws)).await.is_err());
        assert!(app.core_get(&format!("/projects/{ws}/sessions/{sid}")).await.is_err());
        for sid in ["%2e%2e/%2e%2e/victim", "..%2Fvictim", "a\\..\\..\\victim", ".\t."] {
            assert!(app.core_call(reqwest::Method::DELETE, &format!("/projects/{ws}/sessions/{sid}"), None).await.is_err(), "{sid:?}");
        }
        assert!(rec.seen().is_empty(), "nothing reached the core: {:?}", rec.seen());
        // ordinary paths, a query with dots in it included
        app.core_get("/projects?all=1").await.unwrap();
        app.core_post("/projects/ws/sessions/5e550001/prompt", &json!({})).await.unwrap();
        app.core_get("/projects/ws/fs/file?path=../notes.md").await.unwrap();
        assert_eq!(rec.seen(), ["GET /api/projects?all=1", "POST /api/projects/ws/sessions/5e550001/prompt", "GET /api/projects/ws/fs/file?path=../notes.md"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Every way to the core shows the install key: the JSON calls, a request built by hand, a WebSocket.
    #[tokio::test]
    async fn every_way_to_the_core_shows_the_key() {
        let (app, log, dir) = app_over_keyed(any_core()).await;
        app.core_get("/projects?all=1").await.unwrap();
        app.core_post("/projects/ws/sessions/5e550001/prompt", &json!({})).await.unwrap();
        app.core_delete("/projects/ws/sessions/5e550001").await.unwrap();
        app.core_call(reqwest::Method::PUT, "/agents/budgets", Some(&json!([]))).await.unwrap();
        let r = app.core_send(app.core_request(reqwest::Method::PUT, "/projects/ws/fs/file").unwrap().query(&[("path", "a.md")]).body("x")).await.unwrap();
        assert!(r.status().is_success());
        drop(app.core_ws("/projects/ws/events", None).await.unwrap());
        assert_eq!(log.paths(), ["GET /api/projects", "POST /api/projects/ws/sessions/5e550001/prompt", "DELETE /api/projects/ws/sessions/5e550001", "PUT /api/agents/budgets", "PUT /api/projects/ws/fs/file", "GET /api/projects/ws/events"]);
        assert!(log.unkeyed().is_empty(), "{:?}", log.unkeyed());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The key is put only on a request to the core's own origin — the client that carries it also talks to price
    /// sources, search, voice and push services.
    #[tokio::test]
    async fn the_key_is_never_put_on_a_request_elsewhere() {
        let (app, log, dir) = app_over_keyed(any_core()).await;
        let (other, olog) = keys_of(any_core());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, other).await.unwrap(); });
        let core = reqwest::Url::parse(&app.cloudd).unwrap();
        let core_port = core.port().unwrap();
        for u in [format!("http://127.0.0.1:{port}/api/projects"), format!("https://127.0.0.1:{core_port}/api/projects"), format!("http://localhost:{core_port}/api/projects"), format!("http://user@127.0.0.1:{core_port}/api/projects"), "https://api.tavily.com/search".to_string()] {
            assert!(app.core_request_to(reqwest::Method::GET, reqwest::Url::parse(&u).unwrap()).is_err(), "{u}");
            let ws = reqwest::Url::parse(&u.replacen("http", "ws", 1)).unwrap();
            assert!(app.core_ws_to(ws, None).await.is_err(), "{u}");
        }
        // the shared client itself shows nothing: what goes elsewhere through it goes without the key
        app.core_get("/status").await.unwrap();
        app.http.get(format!("http://127.0.0.1:{port}/v1/voices")).send().await.unwrap();
        assert_eq!(olog.seen(), [("GET /v1/voices".to_string(), "-".to_string())]);
        assert!(log.unkeyed().is_empty());
        // the core's own address in its `ws` spelling is the core
        app.core_ws_to(reqwest::Url::parse(&format!("ws://127.0.0.1:{core_port}/api/projects/ws/events")).unwrap(), None).await.unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The core answers 401: it was installed again with a new key. The key file is read once more and the request goes
    /// once more with the new key; with the key unchanged it is not repeated.
    #[tokio::test]
    async fn a_401_reads_the_key_again_and_retries_once() {
        let file = Arc::new(Mutex::new(std::path::PathBuf::new()));
        let refuse = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (f2, r2) = (file.clone(), refuse.clone());
        // the core takes the key that is in the file right now (or none at all, when told to refuse)
        let core = axum::Router::new().fallback(move |req: axum::extract::Request| {
            let (f, refuse) = (f2.clone(), r2.clone());
            async move {
                let want = if refuse.load(std::sync::atomic::Ordering::Relaxed) { "refused".to_string() } else { std::fs::read_to_string(&*f.lock().unwrap()).unwrap_or_default() };
                let shown = req.headers().get(crate::channels::INTERNAL_KEY_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("");
                if shown == want.trim() { return answer_any(req).await }
                axum::response::IntoResponse::into_response((axum::http::StatusCode::UNAUTHORIZED, axum::Json(json!({ "error": "the install key is needed" }))))
            }
        });
        let (core, log) = keys_of(core);
        let (app, dir) = app_over(core).await;
        *file.lock().unwrap() = give_key(&app, &dir, TEST_KEY);
        app.core_get("/status").await.unwrap();
        // a new key in the file; the service still holds the old one
        let fresh = "f".repeat(64);
        std::fs::write(&*file.lock().unwrap(), &fresh).unwrap();
        app.core_post("/projects/ws/sessions/s1/prompt", &json!({ "content": "x" })).await.unwrap();
        let seen = log.seen();
        assert_eq!(seen.iter().map(|(p, k)| (p.as_str(), k == TEST_KEY, *k == fresh)).collect::<Vec<_>>(),
            [("GET /api/status", true, false), ("POST /api/projects/ws/sessions/s1/prompt", true, false), ("POST /api/projects/ws/sessions/s1/prompt", false, true)]);
        // the WebSocket the same way
        std::fs::write(&*file.lock().unwrap(), TEST_KEY).unwrap();
        drop(app.core_ws("/projects/ws/events", None).await.unwrap());
        assert_eq!(log.seen()[3..].iter().map(|(_, k)| k == TEST_KEY).collect::<Vec<_>>(), [false, true]);
        // a core that takes no key: with the file unchanged, one request and the 401 is the answer…
        refuse.store(true, std::sync::atomic::Ordering::Relaxed);
        let n = log.seen().len();
        let e = app.core_get("/status").await.unwrap_err();
        assert!(format!("{e:#}").starts_with("core 401"), "{e:#}");
        assert_eq!(log.seen().len(), n + 1, "the same key read again: not repeated");
        assert!(app.core_ws("/projects/ws/events", None).await.is_err());
        assert_eq!(log.seen().len(), n + 2);
        // …with a new key in the file, once more — and no more than that
        std::fs::write(&*file.lock().unwrap(), "0".repeat(64)).unwrap();
        assert!(app.core_get("/status").await.is_err());
        assert_eq!(log.seen().len(), n + 4);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// No key file (tests, development): the request goes without the key, and that is told once.
    #[tokio::test]
    async fn without_a_key_file_requests_go_bare() {
        let (core, log) = keys_of(any_core());
        let (app, dir) = app_over(core).await;
        assert!(!app.channels.key_missing_told.load(std::sync::atomic::Ordering::Relaxed));
        app.core_get("/status").await.unwrap();
        drop(app.core_ws("/projects/ws/events", None).await.unwrap());
        assert_eq!(log.seen(), [("GET /api/status".to_string(), "-".to_string()), ("GET /api/projects/ws/events".to_string(), "-".to_string())]);
        assert!(app.channels.key_missing_told.load(std::sync::atomic::Ordering::Relaxed));
        let _ = std::fs::remove_dir_all(dir);
    }
}
