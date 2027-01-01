//! One-to-one proxy to the core API: `/agents/api/core/<path>` → `cloudd /api/<path>` with the same method, query, body and
//! main headers; WebSockets (session journals, terminals) are relayed in both directions. That way the "Agents" web app
//! works with the core through its own origin and port, while the core remains the sole owner of workspaces and agentd.
//!
//! The core answers on its loopback port only to the install key, so what the proxy forwards shows this service's key
//! (main.rs `App::core_request_as`) — never the `x-cloudos-internal` a browser sent, which is not among the headers passed
//! on. That makes `upstream` the only thing between a browser and the core's internal routes, which want the same key. The
//! key is lent only to a request that came through the socket or showed the key itself on the loopback port (loopback.rs
//! `Came`): a keyless one, which `report` lets through here, reaches the core keyless.
use crate::{App, ApiError};
use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Path, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use std::sync::Arc;
use tokio_tungstenite::tungstenite::protocol::Message as TMsg;

const MAX_BODY: usize = 256 * 1024 * 1024;
const PASS_REQ: &[&str] = &["content-type", "accept", "x-desktop-presence", "content-disposition"];
/// `x-content-type-options` and `content-security-policy`: the core sets them on a workspace's files
/// (`nosniff` and `sandbox`), and they must reach the browser
const PASS_RESP: &[&str] = &["content-type", "content-disposition", "cache-control", "location", "x-content-type-options", "content-security-policy"];

/// Where in the core a browser's request goes — or nothing, when the path is not for a browser.
///
/// The core has routes for the services of its own host (the secrets of the notification channels), and this service
/// reaches the core over loopback, where those routes live: without a check here the proxy would hand them to anyone
/// who can open the app. What is judged is the address after parsing — the very one that will be asked. A path that
/// reads one way as text and another way as an address must not pass by looking harmless: the parser drops tabs and line
/// breaks from inside a word (`in<tab>ternal` becomes `internal`), folds dot segments, and an encoded character is a
/// plain one to whoever decodes it again. Such a path is not passed on at all.
fn upstream(base: &str, path: &str, query: &str) -> Option<reqwest::Url> {
    let path = path.trim_start_matches('/');
    if path.chars().any(|c| c.is_control() || matches!(c, '\\' | '%' | '#' | '?')) || query.chars().any(|c| c.is_control() || c == '#') { return None }
    // no dot segments, and an empty segment only as a trailing slash
    let asked: Vec<&str> = path.split('/').collect();
    if path.is_empty() || asked.iter().enumerate().any(|(i, seg)| *seg == "." || *seg == ".." || (seg.is_empty() && i + 1 != asked.len())) { return None }
    let want = format!("/api/{path}");
    let (u, b) = (reqwest::Url::parse(&format!("{base}{want}{query}")).ok()?, reqwest::Url::parse(base).ok()?);
    if u.origin() != b.origin() { return None }
    // the parser has had its say: the path must still be the one that was asked for, segment by segment
    let got: Vec<&str> = u.path().split('/').collect();
    if got.len() != want.split('/').count() || got.get(1) != Some(&"api") { return None }
    if got.iter().skip(1).any(|seg| *seg == "." || *seg == ".." || seg.contains("%2e") || seg.contains("%2E") || seg.contains("%2f") || seg.contains("%2F") || seg.contains("%5c") || seg.contains("%5C")) { return None }
    if got.get(2).map(|seg| seg.eq_ignore_ascii_case("internal")).unwrap_or(true) { return None }
    Some(u)
}

pub async fn core(State(app): State<Arc<App>>, Path(path): Path<String>, req: Request) -> Result<Response, ApiError> {
    let (mut parts, body) = req.into_parts();
    let query = parts.uri.query().map(|q| format!("?{q}")).unwrap_or_default();
    let Some(url) = upstream(&app.cloudd, &path, &query) else { return Err(ApiError(StatusCode::NOT_FOUND, said!("no such address").into())) };
    // the service's key goes with a request that came through the socket (the edge) or showed the key itself on the
    // loopback port; one that did not goes on without it, as it came — the core judges it by its own mode, and `report`
    // here does not open the core's `enforce`. A request no listener marked (it cannot happen) is taken for keyless
    let keyed = matches!(parts.extensions.get::<crate::loopback::Came>(), Some(crate::loopback::Came::Socket | crate::loopback::Came::Keyed));
    let is_ws = parts.headers.get(header::UPGRADE).and_then(|v| v.to_str().ok()).map(|v| v.eq_ignore_ascii_case("websocket")).unwrap_or(false);
    if is_ws {
        let ws = <WebSocketUpgrade as FromRequestParts<()>>::from_request_parts(&mut parts, &()).await.map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("websocket: {e}").into()))?;
        let upstream = app.core_ws_as(url, None, keyed).await.map_err(|e| anyhow::anyhow!(said!("the core does not answer: ws {e:#}")))?;
        // let in on a session (the login enforced): the relay ends with it (panelgate.rs); otherwise as it always was
        let watch = parts.extensions.get::<crate::panelgate::SessionWatch>().cloned();
        return Ok(ws.on_upgrade(move |sock| async move { crate::panelgate::until_ended(watch, relay(sock, upstream)).await; }));
    }
    let bytes = axum::body::to_bytes(body, MAX_BODY).await.map_err(|e| ApiError(StatusCode::PAYLOAD_TOO_LARGE, said!("body of the request: {e}").into()))?;
    // a bot's main chat changes its engine with the bot (botaccount.rs `order_engine`): the app edits the bot
    let engine = crate::reports::engine_target(&path);
    if let Some(why) = engine.and_then(|(project, session)| crate::botaccount::with_the_bot(&app, project, session, &bytes)) { return Err(ApiError(StatusCode::CONFLICT, why.into())) }
    let chosen = engine.is_some() && parts.method == axum::http::Method::POST;
    // a conversation that may hand in reports: the note about its box goes with the owner's next message (reports.rs)
    let told = if parts.method == axum::http::Method::POST { crate::reports::with_intro(&app, &path, &bytes) } else { None };
    let (bytes, told) = match told { Some((b, id)) => (axum::body::Bytes::from(b), Some(id)), None => (bytes, None) };
    // only the listed headers go on: what a browser sends besides them (a key of its own included) never reaches the
    // core through here; the key the request shows, if any, is this service's
    let mut r = app.core_request_as(parts.method.clone(), url, keyed)?;
    for (k, v) in parts.headers.iter() {
        if PASS_REQ.contains(&k.as_str()) { r = r.header(k, v); }
    }
    if !bytes.is_empty() { r = r.body(bytes); }
    let resp = app.core_send(r).await.map_err(|e| anyhow::anyhow!(said!("the core does not answer: {e}")))?;
    let status = resp.status();
    // the core does not send its callers elsewhere: a redirect is not followed by the service, nor handed to a browser
    if status.is_redirection() { return Err(ApiError(StatusCode::BAD_GATEWAY, said!("the core answered with a redirect ({}) — it is not passed on", status.as_u16()).into())) }
    if let (true, Some(id)) = (status.is_success(), told) { crate::reports::intro_delivered(&app, &id).await; }
    let mut headers = HeaderMap::new();
    for (k, v) in resp.headers().iter() {
        if PASS_RESP.contains(&k.as_str()) { headers.insert(k.clone(), v.clone()); }
    }
    let data = resp.bytes().await.map_err(|e| anyhow::anyhow!(said!("core: {e}")))?;
    // the export of a chat says the names of the files that came with a message, not the words about them for the model (chatfiles.rs), and what he replied to or has forwarded in a messenger as quotes (msgtext.rs)
    let data = if parts.method == axum::http::Method::GET && status.is_success() && crate::chatfiles::is_export(&path) {
        let as_json = headers.get(header::CONTENT_TYPE).and_then(|t| t.to_str().ok()).is_some_and(|t| t.contains("json"));
        tokio::task::spawn_blocking(move || { let data = crate::chatfiles::exported(&data, as_json).map(axum::body::Bytes::from).unwrap_or(data); (!as_json).then(|| crate::msgtext::exported(&data)).flatten().map(axum::body::Bytes::from).unwrap_or(data) }).await.map_err(|e| anyhow::anyhow!(said!("export: {e}")))?
    } else { data };
    // … the owner's message to a chat: what was said there before it he has read (readmarks.rs)
    if parts.method == axum::http::Method::POST && status.is_success() { crate::readmarks::passed(&app, &path, &parts.headers, &data); }
    // … another chat's choice of an engine: the note about the report box is to go with its next message again (reports.rs)
    if chosen && status.is_success() { crate::reports::engine_chosen(&app, &path, &data); }
    let mut out = Response::new(Body::from(data));
    *out.status_mut() = status;
    *out.headers_mut() = headers;
    out.headers_mut().entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    Ok(out)
}

/// Two-way relay of frames between the browser and the core; closing either side ends both.
async fn relay(client: WebSocket, upstream: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>) {
    let (mut up_tx, mut up_rx) = upstream.split();
    let (mut cl_tx, mut cl_rx) = client.split();
    let to_core = async {
        while let Some(Ok(m)) = cl_rx.next().await {
            let out = match m {
                Message::Text(t) => TMsg::Text(t.as_str().into()),
                Message::Binary(b) => TMsg::Binary(b),
                Message::Ping(p) => TMsg::Ping(p),
                Message::Pong(p) => TMsg::Pong(p),
                Message::Close(_) => break,
            };
            if up_tx.send(out).await.is_err() { break; }
        }
    };
    let to_client = async {
        while let Some(Ok(m)) = up_rx.next().await {
            let out = match m {
                TMsg::Text(t) => Message::Text(t.as_str().into()),
                TMsg::Binary(b) => Message::Binary(b),
                TMsg::Ping(p) => Message::Ping(p),
                TMsg::Pong(p) => Message::Pong(p),
                TMsg::Close(_) => break,
                TMsg::Frame(_) => continue,
            };
            if cl_tx.send(out).await.is_err() { break; }
        }
    };
    tokio::select! { _ = to_core => {}, _ = to_client => {} }
    let _ = cl_tx.close().await;
}

#[allow(dead_code)]
fn _unused(_: &dyn IntoResponse) {}

#[cfg(test)]
mod tests {
    use super::upstream;
    const BASE: &str = "http://127.0.0.1:7100";

    /// The core's routes for local services never pass through the proxy, however the path is spelled — judged by the
    /// address that would really be asked, not by how the text looks.
    #[test]
    fn internal_routes_are_hidden_from_the_browser() {
        for p in ["internal/secrets/notify:ch_1/token", "/internal/secrets/notify:ch_1", "INTERNAL/secrets/x/y", "internal", "Internal/",
            // dot segments and doubled slashes, plain and encoded
            "projects/../internal/secrets/a/b", "projects/%2e%2e/internal/secrets/a/b", "projects//internal/x", "x/..%2finternal/secrets/a/b", "a\\..\\internal", "../internal/secrets/a/b", "projects/ws/..", "./internal/secrets/a/b",
            // what the address parser silently drops from inside a word: a tab, a line feed, a carriage return
            "in\ternal/secrets/notify:ch_1/token", "in\nternal/secrets/notify:ch_1/token", "inter\rnal/secrets/a/b", "x/.\t./internal/secrets/a/b", "\tinternal/secrets/a/b", "internal\t/secrets/a/b",
            // an encoded letter is a plain one to whoever decodes it again; a fragment or a second query would cut the path
            "%69nternal/secrets/a/b", "int%65rnal/secrets/a/b", "projects#/../internal/secrets/a/b", "projects?x=/../internal",
            // nothing at all, and a NUL
            "", "/", "internal\0/secrets/a/b"] {
            assert!(upstream(BASE, p, "").is_none(), "{p:?} must not pass");
        }
        for (p, q, want) in [("projects/ws/sessions/s1/prompt", "", "/api/projects/ws/sessions/s1/prompt"), ("status", "", "/api/status"), ("projects/ws/fs/file", "?path=%7E%2F.cloudos%2Fx%20y.md", "/api/projects/ws/fs/file"),
            ("agents/budgets/state", "", "/api/agents/budgets/state"), ("projects/internal-tools/sessions", "?all=1", "/api/projects/internal-tools/sessions"), ("updates/packages/agentverse-os-0.2.0-x86_64.tar.gz", "", "/api/updates/packages/agentverse-os-0.2.0-x86_64.tar.gz"),
            ("projects/ws/sessions/3349b1e1-b3f7-4883-ad1c-bca20eb68e5b/ws", "?since=12", "/api/projects/ws/sessions/3349b1e1-b3f7-4883-ad1c-bca20eb68e5b/ws"), ("hosts/mon été/probe", "", "/api/hosts/mon%20%C3%A9t%C3%A9/probe")] {
            let u = upstream(BASE, p, q).unwrap_or_else(|| panic!("{p:?} must pass"));
            assert_eq!(u.path(), want); assert_eq!(u.origin(), reqwest::Url::parse(BASE).unwrap().origin());
            assert_eq!(u.query().map(|x| format!("?{x}")).unwrap_or_default(), q);
        }
        // the query is the caller's own and may carry anything printable — but no control character and no fragment
        assert!(upstream(BASE, "status", "?a=1\n").is_none() && upstream(BASE, "status", "?a=1#x").is_none());
    }

    /// The service over `core` (keyed: ids.rs `app_over_keyed`), its routes served as the edge's socket serves them (on a
    /// loopback port, for a TCP client): its address and the core's log.
    async fn proxy_over(core: axum::Router) -> (String, std::sync::Arc<crate::ids::tests::KeyLog>, std::path::PathBuf) {
        let (app, log, dir) = crate::ids::tests::app_over_keyed(core).await;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let r = crate::loopback::from_socket(crate::routes(app));
        tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
        (addr.to_string(), log, dir)
    }

    /// A chat's choice of another engine goes to the core as it is, and so does the way back from it — but a bot's main chat's: that one goes
    /// with the bot, and the core hears nothing. Once the choice is taken, the note of the chat's report box goes with its next message
    /// again: the engine that gets it has not been told; not after a choice that changed nothing, a refusal, or for another chat.
    #[tokio::test]
    async fn a_choice_of_engine_goes_to_the_core_and_renews_the_note_of_the_box() {
        use serde_json::{json, Value};
        let seen: std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>> = Default::default();
        let said = std::sync::Arc::new(std::sync::Mutex::new((200u16, json!({ "switched": "message" }))));
        let (s2, a2) = (seen.clone(), said.clone());
        let core = axum::Router::new().fallback(move |req: axum::extract::Request| { let (seen, said) = (s2.clone(), a2.clone()); async move {
            let what = format!("{} {}", req.method(), req.uri().path());
            let body = axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap();
            seen.lock().unwrap().push((what.clone(), serde_json::from_slice(&body).unwrap_or(Value::Null)));
            let (code, v) = if what.ends_with("/engine") { said.lock().unwrap().clone() } else { (200, json!({ "ok": true })) };
            (axum::http::StatusCode::from_u16(code).unwrap(), axum::Json(v))
        } });
        let (app, _log, dir) = crate::ids::tests::app_over_keyed(core).await;
        app.store.put_kv("bots", &json!([{ "id": "a1b2c3d4e5f6", "workspace": "ws", "name": "Pilot", "chat_session": "s-main", "threads": [{ "session": "s-side", "kind": "chat" }] }])).unwrap();
        let bind = |s: &str| json!({ "id": format!("b-{s}"), "channel": "ch", "scope": "session", "project": "ws", "session": s, "reports": true, "intro_sent": true, "content": "brief" });
        app.store.put_kv("notify.bindings", &json!([bind("s1"), bind("s2")])).unwrap();
        let told = |id: &str| crate::channels::bindings(&app).iter().find(|b| b.session == id).unwrap().intro_sent;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/agents/api/core/projects", l.local_addr().unwrap());
        let r = crate::loopback::from_socket(crate::routes(app.clone()));
        tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
        let c = reqwest::Client::new();
        let choose = |path: &str| c.post(format!("{base}/{path}")).json(&json!({ "agent": "codex", "scope": "chat" })).send();
        // the bot's main chat: neither the choice nor the way back reaches the core
        let r = choose("ws/sessions/s-main/engine").await.unwrap();
        assert_eq!((r.status().as_u16(), r.json::<Value>().await.unwrap()["error"].as_str().unwrap().to_string()), (409, "This is the main chat of the bot “Pilot”: its engine changes together with the bot's engine — nothing was changed".to_string()));
        assert_eq!(c.delete(format!("{base}/ws/sessions/s-main/engine")).send().await.unwrap().status(), 409);
        assert!(seen.lock().unwrap().is_empty());
        // … but "don’t wait" for the choice its bot has made does (the bot of this record is on Claude Code)
        assert_eq!(c.post(format!("{base}/ws/sessions/s-main/engine")).json(&json!({ "agent": "claude", "wait_tasks": false })).send().await.unwrap().status(), 200);
        assert_eq!(std::mem::take(&mut *seen.lock().unwrap()).len(), 1);
        // its side chat, an ordinary one, one of the same id elsewhere: as they are
        for p in ["ws/sessions/s-side/engine", "other/sessions/s-main/engine"] { assert_eq!(choose(p).await.unwrap().json::<Value>().await.unwrap(), json!({ "switched": "message" }), "{p}"); }
        assert_eq!(seen.lock().unwrap()[0], ("POST /api/projects/ws/sessions/s-side/engine".to_string(), json!({ "agent": "codex", "scope": "chat" })));
        // the note of the box: not for a choice that changed nothing, nor a refusal, nor the way back …
        for (code, v) in [(200, json!({ "switched": "same" })), (409, json!({ "error": "x", "switched": "message" }))] { *said.lock().unwrap() = (code, v); assert_eq!(choose("ws/sessions/s1/engine").await.unwrap().status().as_u16(), code); assert!(told("s1")); }
        *said.lock().unwrap() = (200, json!({ "dropped": true }));
        assert_eq!(c.delete(format!("{base}/ws/sessions/s1/engine")).send().await.unwrap().json::<Value>().await.unwrap(), json!({ "dropped": true }));
        assert!(told("s1"));
        // … but for one that takes the next message elsewhere, or has taken the chat there — of that chat alone
        *said.lock().unwrap() = (200, json!({ "switched": "message" }));
        choose("ws/sessions/s1/engine").await.unwrap();
        assert!(!told("s1") && told("s2"));
        *said.lock().unwrap() = (200, json!({ "switched": "now" }));
        choose("ws/sessions/s2/engine").await.unwrap();
        assert!(!told("s2"));
        // the next message carries it
        seen.lock().unwrap().clear();
        c.post(format!("{base}/ws/sessions/s1/prompt")).json(&json!({ "content": "go on" })).send().await.unwrap();
        let sent = seen.lock().unwrap().iter().find(|(p, _)| p.ends_with("/s1/prompt")).unwrap().1["content"].as_str().unwrap().to_string();
        assert!(sent.starts_with("go on\n\n---\n") && sent.contains(crate::reports::INTRO_HEAD), "{sent}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The core answers with a redirect to another listener: the service does not follow it — the install key would go
    /// along — and takes the 3xx for a failure; the browser proxy answers 502 and hands no address on.
    #[tokio::test]
    async fn a_redirect_of_the_core_is_not_followed() {
        use crate::ids::tests::{any_core, keys_of};
        let (other, olog) = keys_of(any_core());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let elsewhere = format!("http://{}/api/elsewhere", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, other).await.unwrap(); });
        let core = axum::Router::new().fallback(move || { let to = elsewhere.clone(); async move { (axum::http::StatusCode::TEMPORARY_REDIRECT, [(axum::http::header::LOCATION, to)]) } });
        let (app, log, dir) = crate::ids::tests::app_over_keyed(core).await;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let r = crate::loopback::from_socket(crate::routes(app.clone()));
        tokio::spawn(async move { axum::serve(l, r).await.unwrap(); });
        // the service's own ways to the core
        assert!(format!("{:#}", app.core_get("/status").await.unwrap_err()).starts_with("core 307"));
        assert!(app.core_post("/projects/ws/sessions/s1/prompt", &serde_json::json!({})).await.is_err());
        // the browser proxy
        let c = reqwest::Client::new();
        let r = c.get(format!("http://{addr}/agents/api/core/projects/ws/fs/file?path=a.md")).send().await.unwrap();
        assert_eq!(r.status(), 502);
        assert!(r.headers().get("location").is_none());
        let r = c.post(format!("http://{addr}/agents/api/core/projects/ws/sessions/s1/prompt")).json(&serde_json::json!({ "content": "x" })).send().await.unwrap();
        assert_eq!(r.status(), 502);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert_eq!(log.paths(), ["GET /api/status", "POST /api/projects/ws/sessions/s1/prompt", "GET /api/projects/ws/fs/file", "POST /api/projects/ws/sessions/s1/prompt"]);
        assert!(olog.seen().is_empty(), "nothing reached the other listener: {:?}", olog.paths());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What the proxy forwards shows this service's install key — over HTTP and WebSocket — and never the one a browser
    /// sent; the headers the core puts on a workspace's file reach the browser.
    #[tokio::test]
    async fn the_core_sees_the_services_key_not_the_browsers() {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let core = axum::Router::new()
            .route("/api/projects/{p}/fs/file", axum::routing::get(|| async { ([("content-type", "text/html"), ("x-content-type-options", "nosniff"), ("content-security-policy", "sandbox"), ("x-other", "no")], "<p>x</p>") }))
            .fallback(crate::ids::tests::answer_any);
        let (addr, log, dir) = proxy_over(core).await;
        let browser = "b".repeat(64);
        let c = reqwest::Client::new();
        let r = c.get(format!("http://{addr}/agents/api/core/projects/ws/fs/file?path=a.html")).header("x-cloudos-internal", &browser).send().await.unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!((r.headers()["x-content-type-options"].to_str().unwrap(), r.headers()["content-security-policy"].to_str().unwrap()), ("nosniff", "sandbox"));
        assert!(r.headers().get("x-other").is_none(), "only the listed headers come back");
        let r = c.post(format!("http://{addr}/agents/api/core/projects/ws/sessions/s1/prompt")).header("x-cloudos-internal", &browser).json(&serde_json::json!({ "content": "x" })).send().await.unwrap();
        assert_eq!(r.status(), 200);
        let mut req = format!("ws://{addr}/agents/api/core/projects/ws/sessions/s1/ws").into_client_request().unwrap();
        req.headers_mut().insert("x-cloudos-internal", browser.parse().unwrap());
        drop(tokio_tungstenite::connect_async(req).await.unwrap());
        assert_eq!(log.paths(), ["GET /api/projects/ws/fs/file", "POST /api/projects/ws/sessions/s1/prompt", "GET /api/projects/ws/sessions/s1/ws"]);
        assert!(log.unkeyed().is_empty(), "{:?}", log.unkeyed());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The internal routes want the same key the proxy now shows: through the proxy they are not reached at all, in any
    /// spelling a browser can send — plain, in another case, encoded once or twice, behind dot segments — and not as a
    /// WebSocket either.
    #[tokio::test]
    async fn the_internal_routes_stay_out_of_reach_of_the_browser() {
        let (addr, log, dir) = proxy_over(crate::ids::tests::any_core()).await;
        let c = reqwest::Client::new();
        for p in ["internal/secrets/notify:ch_1/token", "INTERNAL/secrets/a/b", "Internal/projects/ws/mcp/relay", "/internal/secrets/a/b", "%69nternal/secrets/a/b", "%49NTERNAL/secrets/a/b", "%2569nternal/secrets/a/b",
            "projects/..%2Finternal/secrets/a/b", "projects/%2e%2e/internal/secrets/a/b", "projects/%252e%252e/internal/secrets/a/b", "projects/ws/..%5Cinternal", "in%09ternal/secrets/a/b"] {
            let r = c.get(format!("http://{addr}/agents/api/core/{p}")).header("x-cloudos-internal", "b".repeat(64)).send().await.unwrap();
            assert_eq!(r.status(), 404, "{p}");
        }
        assert!(tokio_tungstenite::connect_async(format!("ws://{addr}/agents/api/core/internal/projects/ws/mcp/relay")).await.is_err());
        assert!(tokio_tungstenite::connect_async(format!("ws://{addr}/agents/api/core/%69nternal/projects/ws/mcp/relay")).await.is_err());
        assert!(log.seen().is_empty(), "nothing reached the core: {:?}", log.paths());
        let _ = std::fs::remove_dir_all(dir);
    }
}
