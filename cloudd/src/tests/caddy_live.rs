//! The edge's configuration against the real Caddy — the authority; the unit tests only pin the JSON shape. The
//! configuration comes from `EdgeCaddy::render`; only what a local run needs is rewritten (`localize`). Real requests go
//! through `caddy run` over HTTP/1.1 and HTTP/2 (`curl`) and WebSocket handshakes (`reqwest`, HTTP/1.1); upstreams in
//! this process on 127.0.0.1 report what reached them.
//!
//! Skipped, with the reason printed, unless `CADDY_BIN` names the binary: the release build runs `cargo test` without it.
//! `CADDY_BIN=/path/to/caddy cargo test caddy_live -- --nocapture` prints the table of cases. `CURL_BIN` overrides
//! `/usr/bin/curl` (a shell wrapper named `curl` is never used).

use super::{app_state, manifest, without_cookie_filters};
use crate::caddy::{EdgeCaddy, EdgeInput, PreviewRoute, BLOCKED_SET_COOKIE};
use crate::model::{Endpoint, RouteMode};
use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::http::{header, HeaderMap, HeaderValue, Uri};
use axum::response::IntoResponse;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The edge's host name in the render; curl and reqwest resolve it to 127.0.0.1 themselves (`--resolve`), nothing else does.
const HOST: &str = "edge.test";

/// What every upstream answers on `…/set-cookie`, one header line each: (line, neutralised for an app or a preview,
/// neutralised for Coder). Names are matched exactly, case included.
const SET_COOKIES: [(&str, bool, bool); 14] = [
    ("own=1; Path=/", false, false),
    ("coder_session_token=evil; Path=/; HttpOnly", true, false),
    ("__Host-cloudos-session=evil; Path=/; Secure; HttpOnly", true, true),
    // another case is another cookie: neither Coder (Go) nor the panel reads it
    ("CODER_Session_Token=evil; Path=/", false, false),
    ("__HOST-Cloudos-SESSION=evil; Path=/; Secure", false, false),
    // nameless: the browser sends it back as its bare value — `coder_session_token=evil`, which Go reads as Coder's
    ("=coder_session_token=evil; Path=/", true, false),
    ("__Host-cloudos-session =evil; Path=/; Secure", true, true),
    ("xcoder_a=1; Path=/", false, false),
    ("a=coder_session_token; Path=/", false, false),
    ("__Host-cloudos-sessionX=1; Path=/; Secure", false, false),
    ("my__Host-cloudos-session=1; Path=/", false, false),
    ("other=2; Path=/", false, false),
    // passes on purpose: stored nameless with the value `=coder_session_token=evil`, sent back as that — Go finds no name
    // in it, so it is nobody's session
    ("==coder_session_token=evil; Path=/", false, false),
    // passes on purpose: stored under the name `"coder_session_token"`, quotes included — not a valid cookie name for Go
    ("\"coder_session_token\"=evil; Path=/", false, false),
];

/// What a WebSocket upstream puts on its 101.
const WS_SET_COOKIES: [(&str, bool, bool); 3] = [("coder_session_token=evil; Path=/", true, false), ("__Host-cloudos-session=evil; Path=/; Secure", true, true), ("ws=1; Path=/", false, false)];

/// An upstream on 127.0.0.1 that answers with what reached it — its role, the path and every `Cookie` line in order; on
/// `…/set-cookie` it adds `SET_COOKIES`; on `…/ws` it takes the WebSocket (its 101 carrying `WS_SET_COOKIES`) and sends
/// the same report as its first message. Counts the requests it gets.
async fn upstream(role: &'static str) -> (u16, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = move |uri: &Uri, headers: &HeaderMap| json!({ "role": role, "path": uri.path(), "cookie": headers.get_all(header::COOKIE).iter().map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned()).collect::<Vec<_>>() });
    let h = hits.clone();
    let ws = move |up: WebSocketUpgrade, uri: Uri, headers: HeaderMap| { h.fetch_add(1, SeqCst); async move {
        let first = seen(&uri, &headers).to_string();
        let mut r = up.on_upgrade(move |mut s| async move { let _ = s.send(Message::Text(first.into())).await; let _ = s.recv().await; }).into_response();
        for (line, _, _) in WS_SET_COOKIES { r.headers_mut().append(header::SET_COOKIE, HeaderValue::from_static(line)); }
        r
    } };
    let h = hits.clone();
    let any = move |uri: Uri, headers: HeaderMap| { h.fetch_add(1, SeqCst); async move {
        let mut r = axum::Json(seen(&uri, &headers)).into_response();
        if uri.path().ends_with("/set-cookie") { for (line, _, _) in SET_COOKIES { r.headers_mut().append(header::SET_COOKIE, HeaderValue::from_static(line)); } }
        r
    } };
    let app = axum::Router::new().route("/ws", axum::routing::get(ws)).fallback(any);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
    (port, hits)
}

/// What the trailer upstream sends: one `Set-Cookie` in the header, two in the trailer.
const TRAILER_HEADER_COOKIE: &str = "coder_session_token=evil-header; Path=/";
const TRAILER_COOKIES: [&str; 2] = ["coder_session_token=evil-trailer; Path=/", "__Host-cloudos-session=evil-trailer; Path=/; Secure"];

/// An upstream that writes its HTTP/1.1 answer by hand, chunked, with `Set-Cookie` in the trailer: hyper refuses to send
/// that field as a trailer (it is on its list of fields not allowed there). Counts the requests it gets.
async fn trailer_upstream() -> (u16, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let h = hits.clone();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = l.accept().await {
            let h = h.clone();
            tokio::spawn(async move {
                let (mut buf, mut chunk) = (Vec::new(), [0u8; 4096]);
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match c.read(&mut chunk).await { Ok(0) | Err(_) => return, Ok(n) => buf.extend_from_slice(&chunk[..n]) }
                }
                h.fetch_add(1, SeqCst);
                let trailer: String = TRAILER_COOKIES.iter().map(|t| format!("Set-Cookie: {t}\r\n")).collect();
                let answer = format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nTrailer: Set-Cookie\r\nSet-Cookie: {TRAILER_HEADER_COOKIE}\r\nConnection: close\r\n\r\n2\r\nok\r\n0\r\n{trailer}\r\n");
                let _ = c.write_all(answer.as_bytes()).await;
                let _ = c.shutdown().await;
            });
        }
    });
    (port, hits)
}

/// Free 127.0.0.1 ports, all different. They are released before Caddy binds them: another process may take one in
/// between — `start_edge` then starts over once with new ones.
fn free_ports(n: usize) -> Vec<u16> {
    let held: Vec<std::net::TcpListener> = (0..n).map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap()).collect();
    held.iter().map(|l| l.local_addr().unwrap().port()).collect()
}

/// What a local run needs and nothing else: every server on 127.0.0.1 (`:443` — the `desktop` one), no redirect server on
/// :80, the admin API on 127.0.0.1, the internal CA kept out of the system's trust store, Caddy's storage in the temp dir.
fn localize(mut cfg: Value, desktop: u16, admin: u16, dir: &Path) -> Value {
    cfg["admin"] = json!({ "listen": format!("127.0.0.1:{admin}") });
    for (_, srv) in cfg["apps"]["http"]["servers"].as_object_mut().unwrap() {
        let port: u16 = match srv["listen"][0].as_str().unwrap() { ":443" => desktop, l => l.trim_start_matches(':').parse().unwrap() };
        srv["listen"] = json!([format!("127.0.0.1:{port}")]);
        srv["automatic_https"] = json!({ "disable_redirects": true });
    }
    cfg["apps"]["pki"] = json!({ "certificate_authorities": { "local": { "install_trust": false } } });
    cfg["storage"] = json!({ "module": "file_system", "root": dir.join("data") });
    cfg
}

/// `caddy run`, killed by its PID when dropped — whatever the test does.
struct Caddy { child: std::process::Child, log: PathBuf }

impl Caddy {
    fn start(bin: &str, dir: &Path, cfg: &Value) -> Caddy {
        let file = dir.join("caddy.json");
        std::fs::write(&file, serde_json::to_vec_pretty(cfg).unwrap()).unwrap();
        let log = dir.join("caddy.log");
        let out = std::fs::File::create(&log).unwrap();
        let child = std::process::Command::new(bin).arg("run").arg("--config").arg(&file)
            .env_clear().env("HOME", dir.join("home")).env("XDG_DATA_HOME", dir.join("data")).env("XDG_CONFIG_HOME", dir.join("config"))
            .stdin(std::process::Stdio::null()).stdout(out.try_clone().unwrap()).stderr(out)
            .spawn().expect("caddy run");
        Caddy { child, log }
    }
    fn tail(&self) -> String {
        let t = std::fs::read_to_string(&self.log).unwrap_or_default();
        t.lines().rev().take(15).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n")
    }
}

impl Drop for Caddy {
    fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); }
}

/// The edge's ports for one start.
#[derive(Clone, Copy)]
struct Ports { desktop: u16, coder: u16, agents: u16, app: u16, preview: u16, trailers: u16, admin: u16 }

/// The upstreams' addresses, fixed for the whole test.
struct Upstreams { app: u16, path_app: u16, preview: u16, coder: u16, core: u16, agents: u16, trailers: u16 }

/// The real render for these ports: a port app, a path app (which gets no route), a second port app in front of the
/// trailer upstream, a preview; Coder, the core and "Agents".
fn render(up: &Upstreams, p: Ports) -> Value {
    let mut gitea = manifest("gitea", &[], RouteMode::Port, None);
    gitea.endpoint = Endpoint { service: "127.0.0.1".into(), port: up.app };
    let mut grafana = manifest("grafana", &[], RouteMode::Path, None);
    grafana.endpoint = Endpoint { service: "127.0.0.1".into(), port: up.path_app };
    let mut trailers = manifest("trailers", &[], RouteMode::Port, None);
    trailers.endpoint = Endpoint { service: "127.0.0.1".into(), port: up.trailers };
    let apps = vec![app_state(grafana, None), app_state(gitea, Some(p.app)), app_state(trailers, Some(p.trailers))];
    let pv = vec![PreviewRoute { project: "alpha".into(), port: 5173, edge_port: p.preview, upstream: Some(format!("127.0.0.1:{}", up.preview)) }];
    let (core, agents, coder) = (format!("127.0.0.1:{}", up.core), format!("127.0.0.1:{}", up.agents), format!("127.0.0.1:{}", up.coder));
    EdgeCaddy::render(&EdgeInput { host: HOST, alt_hosts: &[], cloudd_upstream: &core, agents_upstream: &agents, coder_upstream: &coder, coder_port: p.coder, agents_port: p.agents, apps: &apps, previews: &pv, tls_internal: true, admin_listen: "unix//run/cloudos-edge/admin.sock", deny_ranges: &[], allow_ips: &[], panel_closed: None })
}

/// Caddy up and answering on the app's port. The ports were free a moment ago; if Caddy cannot bind one now (another
/// process took it), it starts over once with new ports.
async fn start_edge(bin: &str, dir: &Path, up: &Upstreams, client: &reqwest::Client) -> (Caddy, Ports, Value) {
    for attempt in 1..=2 {
        let v = free_ports(7);
        let p = Ports { desktop: v[0], coder: v[1], agents: v[2], app: v[3], preview: v[4], trailers: v[5], admin: v[6] };
        let rendered = render(up, p);
        let mut caddy = Caddy::start(bin, dir, &localize(rendered.clone(), p.desktop, p.admin, dir));
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(st) = caddy.child.try_wait().unwrap() {
                let log = std::fs::read_to_string(&caddy.log).unwrap_or_default();
                if attempt == 1 && log.contains("address already in use") { println!("caddy could not bind a port ({st}); starting over with new ports"); break }
                panic!("caddy exited ({st}):\n{}", caddy.tail());
            }
            // bounded: whoever else holds the port may take the connection and never answer
            if let Ok(r) = client.get(format!("https://{HOST}:{}/ready", p.app)).timeout(Duration::from_secs(2)).send().await {
                if r.status() == 200 && r.json::<Value>().await.is_ok_and(|b| b["role"] == "app") { return (caddy, p, rendered) }
            }
            assert!(Instant::now() < deadline, "caddy did not come up:\n{}", caddy.tail());
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        drop(caddy);
    }
    unreachable!("the second attempt returns or panics")
}

/// One request through the edge with `curl` — a fresh process per request, no config file, no proxy, no redirects followed.
/// `set_cookie` — the header's lines; `trailer_set_cookie` — those curl reports after the header (the trailer).
struct Answer { version: String, status: u16, set_cookie: Vec<String>, trailer_set_cookie: Vec<String>, body: Value }

async fn curl(dir: &Path, port: u16, path: &str, h2: bool, cookies: &[String]) -> Answer {
    let (head, body) = (dir.join("head"), dir.join("body"));
    let _ = std::fs::remove_file(&head);
    let _ = std::fs::remove_file(&body);
    let mut cmd = tokio::process::Command::new(std::env::var("CURL_BIN").unwrap_or_else(|_| "/usr/bin/curl".into()));
    cmd.arg("-q").args(["-sS", "--noproxy", "*", "--max-time", "10", "--max-redirs", "0", "-k", "--resolve"]).arg(format!("{HOST}:{port}:127.0.0.1"))
        .arg(if h2 { "--http2" } else { "--http1.1" }).arg("-D").arg(&head).arg("-o").arg(&body).args(["-w", "%{http_version} %{http_code}"]);
    for c in cookies { cmd.arg("-H").arg(format!("Cookie: {c}")); }
    let out = cmd.arg(format!("https://{HOST}:{port}{path}")).env_clear().output().await.expect("curl");
    let w = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "curl {path}: {w} {}", String::from_utf8_lossy(&out.stderr));
    let (version, status) = w.split_once(' ').unwrap();
    let head = std::fs::read_to_string(&head).unwrap();
    let (header, trailer) = head.split_once("\r\n\r\n").unwrap_or((&head, ""));
    let cookies_of = |block: &str| block.lines().filter_map(|l| l.split_once(':')).filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie")).map(|(_, v)| v.trim().to_string()).collect();
    let body = serde_json::from_slice(&std::fs::read(&body).unwrap()).unwrap_or(Value::Null);
    Answer { version: version.to_string(), status: status.parse().unwrap(), set_cookie: cookies_of(header), trailer_set_cookie: cookies_of(trailer), body }
}

/// A WebSocket handshake through the edge (HTTP/1.1) and its first text frame: (status, `Set-Cookie` lines of the 101,
/// the upstream's report).
async fn websocket(client: &reqwest::Client, port: u16, path: &str, cookie: &str) -> (u16, Vec<String>, Value) {
    let r = client.get(format!("https://{HOST}:{port}{path}"))
        .header("Connection", "Upgrade").header("Upgrade", "websocket").header("Sec-WebSocket-Version", "13").header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
        .header("Cookie", cookie).send().await.unwrap();
    let status = r.status().as_u16();
    let set_cookie = r.headers().get_all("set-cookie").iter().map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned()).collect();
    if status != 101 { return (status, set_cookie, Value::Null) }
    let mut io = r.upgrade().await.unwrap();
    // a server frame is not masked: FIN+text, a length (7 bits or 16), the payload
    let mut h = [0u8; 2];
    io.read_exact(&mut h).await.unwrap();
    assert_eq!(h[0], 0x81, "a final text frame");
    let len = match h[1] & 0x7f { 126 => { let mut b = [0u8; 2]; io.read_exact(&mut b).await.unwrap(); u16::from_be_bytes(b) as usize } 127 => panic!("too long"), n => n as usize };
    let mut p = vec![0u8; len];
    io.read_exact(&mut p).await.unwrap();
    (status, set_cookie, serde_json::from_slice(&p).unwrap())
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Filter { Foreign, Panel, Nothing }

/// One request case: the `Cookie` lines sent; what an app or a preview must receive and what Coder must receive over
/// HTTP/1.1 (`*_h2`: over HTTP/2 when it differs — Go joins split `cookie` fields into one line before any handler). The
/// control plane must receive what was sent.
struct Case { name: &'static str, sent: Vec<String>, foreign: Vec<String>, panel: Vec<String>, foreign_h2: Option<Vec<String>>, panel_h2: Option<Vec<String>> }

fn case(name: &'static str, sent: &[&str], foreign: &[&str], panel: &[&str]) -> Case {
    let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    Case { name, sent: v(sent), foreign: v(foreign), panel: v(panel), foreign_h2: None, panel_h2: None }
}

fn cases() -> Vec<Case> {
    let mut out = vec![
        case("middle", &["a=1; coder_x=2; b=3"], &["a=1; b=3"], &["a=1; coder_x=2; b=3"]),
        case("first", &["coder_x=2; b=3"], &["b=3"], &["coder_x=2; b=3"]),
        case("last", &["a=1; coder_x=2"], &["a=1"], &["a=1; coder_x=2"]),
        case("only kept names", &["coder_a=1; coder_b=2"], &[""], &["coder_a=1; coder_b=2"]),
        // the order of the two replacements: the other order leaves `coder_b=2`
        case("first two", &["coder_a=1; coder_b=2; c=3"], &["c=3"], &["coder_a=1; coder_b=2; c=3"]),
        case("browser-like", &["coder_session_token=t0k; __Host-cloudos-session=p4n; theme=dark"], &["theme=dark"], &["coder_session_token=t0k; theme=dark"]),
        case("panel only", &["__Host-cloudos-session=p4n"], &[""], &[""]),
        case("panel in the middle", &["a=1; __Host-cloudos-session=p4n; b=2"], &["a=1; b=2"], &["a=1; b=2"]),
        case("contains, not starts", &["xcoder_a=1; my__Host-cloudos-session=1; __Host-cloudos-sessionX=2"], &["xcoder_a=1; my__Host-cloudos-session=1; __Host-cloudos-sessionX=2"], &["xcoder_a=1; my__Host-cloudos-session=1; __Host-cloudos-sessionX=2"]),
        case("in a value", &["a=coder_session_token=zzz; b=__Host-cloudos-session=y"], &["a=coder_session_token=zzz; b=__Host-cloudos-session=y"], &["a=coder_session_token=zzz; b=__Host-cloudos-session=y"]),
        // another case is another cookie (browsers, Go and the panel core compare names exactly): the app's own, untouched
        case("other case", &["CODER_SESSION_TOKEN=t; a=1; __host-CLOUDOS-Session=p; Coder_X=1"], &["CODER_SESSION_TOKEN=t; a=1; __host-CLOUDOS-Session=p; Coder_X=1"], &["CODER_SESSION_TOKEN=t; a=1; __host-CLOUDOS-Session=p; Coder_X=1"]),
        // a neighbour chosen by an attacker: a quote-aware parser would take the rest for the value of `x`
        case("quote neighbour", &["x=\"; coder_session_token=t; __Host-cloudos-session=p; y=\""], &["x=\"; y=\""], &["x=\"; coder_session_token=t; y=\""]),
        case("spaces and tabs", &["a=1;\tcoder_x=2;  __Host-cloudos-session =3;b=4"], &["a=1;b=4"], &["a=1;\tcoder_x=2;b=4"]),
        // not the panel's name, whatever Unicode folding would say
        case("non-ASCII look-alike", &["__Host-cloudoſ-session=1; coder_x=2"], &["__Host-cloudoſ-session=1"], &["__Host-cloudoſ-session=1; coder_x=2"]),
        // a pair without `=`: Go reads it as a cookie with an empty value; the prefix takes it, the exact name does not
        case("bare names", &["coder_x; a=1; __Host-cloudos-session"], &["a=1; __Host-cloudos-session"], &["coder_x; a=1; __Host-cloudos-session"]),
        // passes on purpose: no browser separates pairs with a comma — whoever sends this already holds the cookie
        case("comma separator", &["a=1, coder_session_token=X"], &["a=1, coder_session_token=X"], &["a=1, coder_session_token=X"]),
        // passes on purpose: no browser puts a no-break space before a name — the sender already holds the cookie
        case("no-break space", &["a=1;\u{a0}coder_session_token=X"], &["a=1;\u{a0}coder_session_token=X"], &["a=1;\u{a0}coder_session_token=X"]),
        case("no Cookie", &[], &[], &[]),
    ];
    let mut lines = case("several lines", &["a=1; coder_session_token=t", "coder_x=1", "b=2; __Host-cloudos-session=p"], &["a=1", "", "b=2"], &["a=1; coder_session_token=t", "coder_x=1", "b=2"]);
    lines.foreign_h2 = Some(vec!["a=1; b=2".into()]);
    lines.panel_h2 = Some(vec!["a=1; coder_session_token=t; coder_x=1; b=2".into()]);
    out.push(lines);
    // 4 KB and more: the kept names first, last, and here and there between 50-byte pairs
    let (mut sent, mut foreign, mut panel) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..80 {
        if i % 10 == 0 { let c = format!("coder_t{i:02}={}", "c".repeat(40)); sent.push(c.clone()); panel.push(c); }
        if i % 15 == 7 { sent.push(format!("__Host-cloudos-session={}", "p".repeat(40))); }
        let kept = format!("k{i:02}={}", "v".repeat(46));
        sent.push(kept.clone()); foreign.push(kept.clone()); panel.push(kept);
    }
    sent.push("coder_last=1".into()); panel.push("coder_last=1".into());
    let big = Case { name: "4 KB", sent: vec![sent.join("; ")], foreign: vec![foreign.join("; ")], panel: vec![panel.join("; ")], foreign_h2: None, panel_h2: None };
    assert!(big.sent[0].len() >= 4096, "{}", big.sent[0].len());
    out.push(big);
    out
}

impl Case {
    fn expected(&self, f: Filter, h2: bool) -> Vec<String> {
        let joined = |v: &Vec<String>| if h2 && v.len() > 1 { vec![v.join("; ")] } else { v.clone() };
        match f {
            Filter::Nothing => joined(&self.sent),
            Filter::Foreign => if h2 { self.foreign_h2.clone().unwrap_or_else(|| self.foreign.clone()) } else { self.foreign.clone() },
            Filter::Panel => if h2 { self.panel_h2.clone().unwrap_or_else(|| self.panel.clone()) } else { self.panel.clone() },
        }
    }
}

fn expected_set_cookie(lines: &[(&str, bool, bool)], f: Filter) -> Vec<String> {
    lines.iter().map(|(l, foreign, panel)| if (f == Filter::Foreign && *foreign) || (f == Filter::Panel && *panel) { BLOCKED_SET_COOKIE.to_string() } else { l.to_string() }).collect()
}

/// A long value shown by its length.
fn show(v: &[String]) -> String {
    let s: Vec<String> = v.iter().map(|x| if x.len() > 90 { format!("<{} bytes>", x.len()) } else { format!("{x:?}") }).collect();
    format!("[{}]", s.join(", "))
}

fn cookies_got(a: &Answer) -> Vec<String> {
    a.body["cookie"].as_array().map(|v| v.iter().map(|x| x.as_str().unwrap().to_string()).collect()).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_real_caddy_keeps_foreign_session_cookies_from_apps_previews_and_coder() {
    let Ok(bin) = std::env::var("CADDY_BIN") else {
        // straight to stderr: the test harness keeps `eprintln!` of a passing test to itself
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "caddy_live: skipped — CADDY_BIN is not set (it names the Caddy binary to run, e.g. CADDY_BIN=/tmp/av147-caddy/bin/caddy)");
        return;
    };
    let version = std::process::Command::new(&bin).arg("version").env_clear().output().expect("caddy version");
    println!("caddy {}", String::from_utf8_lossy(&version.stdout).split_whitespace().next().unwrap_or("?"));
    let dir = tempfile::tempdir().unwrap();
    for d in ["home", "data", "config"] { std::fs::create_dir_all(dir.path().join(d)).unwrap(); }

    let ((up_app, _), (up_path, path_hits), (up_preview, _), (up_coder, _), (up_core, _), (up_agents, _), (up_trailers, trailer_hits)) =
        (upstream("app").await, upstream("path-app").await, upstream("preview").await, upstream("coder").await, upstream("core").await, upstream("agents").await, trailer_upstream().await);
    let up = Upstreams { app: up_app, path_app: up_path, preview: up_preview, coder: up_coder, core: up_core, agents: up_agents, trailers: up_trailers };
    let client = reqwest::Client::builder().danger_accept_invalid_certs(true).resolve(HOST, std::net::SocketAddr::from(([127, 0, 0, 1], 0))).no_proxy().http1_only().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let (mut caddy, p, rendered) = start_edge(&bin, dir.path(), &up, &client).await;

    // (kind, port, path prefix, upstream role, filter). `/apps/grafana` — where the path app used to be: the core's now
    let kinds = [
        ("app", p.app, "", "app", Filter::Foreign),
        ("preview", p.preview, "", "preview", Filter::Foreign),
        ("coder", p.coder, "", "coder", Filter::Panel),
        ("core :443", p.desktop, "", "core", Filter::Nothing),
        ("/apps/x", p.desktop, "/apps/grafana", "core", Filter::Nothing),
        ("/agents", p.desktop, "/agents", "agents", Filter::Nothing),
        ("agents", p.agents, "", "agents", Filter::Nothing),
    ];
    let cases = cases();
    let mut failures: Vec<String> = Vec::new();
    let mut requests = 0;
    for h2 in [false, true] {
        let proto = if h2 { "h2" } else { "h1.1" };
        println!("\n== Cookie → upstream, {proto} ==");
        for (kind, port, prefix, role, filter) in kinds {
            for c in &cases {
                let a = curl(dir.path(), port, &format!("{prefix}/echo"), h2, &c.sent).await;
                requests += 1;
                let got = cookies_got(&a);
                let want = c.expected(filter, h2);
                let ok = a.status == 200 && a.version == (if h2 { "2" } else { "1.1" }) && a.body["role"] == role && a.body["path"] == format!("{prefix}/echo") && got == want;
                println!("{} {kind:<10} {proto:<4} {:<22} sent {} → upstream {}", if ok { "ok  " } else { "FAIL" }, c.name, show(&c.sent), show(&got));
                if !ok { failures.push(format!("{kind} {proto} {}: HTTP/{} {} role {} got {} want {}", c.name, a.version, a.status, a.body["role"], show(&got), show(&want))); }
            }
        }
        println!("\n== Set-Cookie → browser, {proto} ==");
        for (kind, port, prefix, role, filter) in kinds {
            let a = curl(dir.path(), port, &format!("{prefix}/set-cookie"), h2, &[]).await;
            requests += 1;
            let want = expected_set_cookie(&SET_COOKIES, filter);
            let ok = a.status == 200 && a.body["role"] == role && a.set_cookie == want;
            let blocked = a.set_cookie.iter().filter(|l| *l == BLOCKED_SET_COOKIE).count();
            println!("{} {kind:<10} {proto:<4} {} lines, {blocked} neutralised: {}", if ok { "ok  " } else { "FAIL" }, a.set_cookie.len(), show(&a.set_cookie));
            if !ok { failures.push(format!("{kind} {proto} set-cookie: got {} want {}", show(&a.set_cookie), show(&want))); }
        }
        // passes on purpose: a Set-Cookie in the trailer — browsers do not take cookies from trailers (seen in Chromium,
        // navigation and fetch, both protocols); the one in the header is still neutralised
        let a = curl(dir.path(), p.trailers, "/x", h2, &[]).await;
        requests += 1;
        let trailer_passes = TRAILER_COOKIES.iter().all(|t| a.trailer_set_cookie.iter().any(|l| l == t));
        let ok = a.status == 200 && a.set_cookie == vec![BLOCKED_SET_COOKIE.to_string()] && trailer_passes;
        println!("{} trailers   {proto:<4} header Set-Cookie {} · trailer Set-Cookie {}", if ok { "ok  " } else { "FAIL" }, show(&a.set_cookie), show(&a.trailer_set_cookie));
        if !ok { failures.push(format!("trailers {proto}: HTTP {} header {} trailer {}", a.status, show(&a.set_cookie), show(&a.trailer_set_cookie))); }
    }
    println!("\nthe path app's upstream got {} requests; the trailer upstream {}", path_hits.load(SeqCst), trailer_hits.load(SeqCst));
    if path_hits.load(SeqCst) != 0 { failures.push(format!("the path app's upstream was reached {} times", path_hits.load(SeqCst))); }
    if trailer_hits.load(SeqCst) != 2 { failures.push(format!("the trailer upstream got {} requests, not 2", trailer_hits.load(SeqCst))); }

    println!("\n== WebSocket handshake (HTTP/1.1 upgrade) ==");
    let sent = "a=1; coder_session_token=t0k; __Host-cloudos-session=p4n; b=2";
    for (kind, port, prefix, role, filter) in kinds.into_iter().filter(|k| k.4 != Filter::Nothing) {
        let (status, set_cookie, first) = tokio::time::timeout(Duration::from_secs(10), websocket(&client, port, &format!("{prefix}/ws"), sent)).await.expect("websocket in time");
        requests += 1;
        let got: Vec<String> = first["cookie"].as_array().map(|v| v.iter().map(|x| x.as_str().unwrap().to_string()).collect()).unwrap_or_default();
        let want = if filter == Filter::Foreign { vec!["a=1; b=2".to_string()] } else { vec!["a=1; coder_session_token=t0k; b=2".to_string()] };
        let want_set = expected_set_cookie(&WS_SET_COOKIES, filter);
        let ok = status == 101 && first["role"] == role && got == want && set_cookie == want_set;
        println!("{} {kind:<10} 101={} upstream {} · 101 Set-Cookie {}", if ok { "ok  " } else { "FAIL" }, status == 101, show(&got), show(&set_cookie));
        if !ok { failures.push(format!("{kind} websocket: {status} got {} want {}; set-cookie {} want {}", show(&got), show(&want), show(&set_cookie), show(&want_set))); }
    }

    // before: the same render with the filters taken out — for the app's server, what `main` rendered (the panel-guard test
    // proves the render without filters byte for byte against `main`)
    println!("\n== before (render without the filters, loaded through the admin API) / after ==");
    let before = localize(without_cookie_filters(&rendered), p.desktop, p.admin, dir.path());
    let r = client.post(format!("http://127.0.0.1:{}/load", p.admin)).json(&before).timeout(Duration::from_secs(10)).send().await.unwrap();
    assert!(r.status().is_success(), "load: {} {}", r.status(), r.text().await.unwrap_or_default());
    let browser = vec!["coder_session_token=t0k; __Host-cloudos-session=p4n; theme=dark".to_string()];
    for h2 in [false, true] {
        let proto = if h2 { "h2" } else { "h1.1" };
        let a = curl(dir.path(), p.app, "/echo", h2, &browser).await;
        let s = curl(dir.path(), p.app, "/set-cookie", h2, &[]).await;
        requests += 2;
        let got = cookies_got(&a);
        println!("before app {proto:<4} sent {} → upstream {} · Set-Cookie neutralised: {}", show(&browser), show(&got), s.set_cookie.iter().filter(|l| *l == BLOCKED_SET_COOKIE).count());
        if got != browser || s.set_cookie != expected_set_cookie(&SET_COOKIES, Filter::Nothing) { failures.push(format!("before {proto}: the unfiltered render should leak: {}", show(&got))); }
    }
    let r = client.post(format!("http://127.0.0.1:{}/load", p.admin)).json(&localize(rendered.clone(), p.desktop, p.admin, dir.path())).timeout(Duration::from_secs(10)).send().await.unwrap();
    assert!(r.status().is_success(), "load: {}", r.status());
    for h2 in [false, true] {
        let proto = if h2 { "h2" } else { "h1.1" };
        let a = curl(dir.path(), p.app, "/echo", h2, &browser).await;
        let s = curl(dir.path(), p.app, "/set-cookie", h2, &[]).await;
        requests += 2;
        let got = cookies_got(&a);
        println!("after  app {proto:<4} sent {} → upstream {} · Set-Cookie neutralised: {}", show(&browser), show(&got), s.set_cookie.iter().filter(|l| *l == BLOCKED_SET_COOKIE).count());
        if got != vec!["theme=dark".to_string()] || s.set_cookie != expected_set_cookie(&SET_COOKIES, Filter::Foreign) { failures.push(format!("after {proto}: {}", show(&got))); }
    }

    let alive = caddy.child.try_wait().unwrap().is_none();
    let log = std::fs::read_to_string(&caddy.log).unwrap_or_default();
    let loud: Vec<String> = log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|v| v["level"] != "info" && v["level"] != "debug").map(|v| format!("{} {}: {}", v["level"], v["logger"], v["msg"])).collect();
    println!("\ncaddy log: {} lines, not info: {loud:?}", log.lines().count());
    println!("{requests} requests through caddy, {} failed; caddy pid alive to the end: {alive}", failures.len());
    if !failures.is_empty() { println!("caddy log tail:\n{}", caddy.tail()); }
    drop(caddy);
    assert!(failures.is_empty(), "{} failed:\n{}", failures.len(), failures.join("\n"));
    assert!(alive);
}
