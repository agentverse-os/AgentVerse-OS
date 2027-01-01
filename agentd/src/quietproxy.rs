//! The way out of Claude Code's process while a conversation by voice goes on (voicecall.rs).
//!
//! Anthropic switches voice calls on account by account, with feature flags, and Claude Code asks for its flags only while
//! its telemetry is on: `DISABLE_TELEMETRY` and `DO_NOT_TRACK` stop both, and there is no switch for the flags alone (probed
//! on 2.1.357 — flags kept on disk from an earlier fetch are not read either). The owner's word is no telemetry, and for the
//! calls: the request for the flags and the call go out, the metrics do not. So the process of a call runs without the two
//! switches and behind this proxy.
//!
//! A `CONNECT` proxy on the loopback, given to that one process with `HTTPS_PROXY`:
//! - `api.anthropic.com` — its TLS ends here, with a certificate of an authority made when the adapter first needs it
//!   (the process is told of it with `NODE_EXTRA_CA_CERTS`; the authority's key never leaves memory and signs that one name),
//!   because the metrics go to the same host as everything else and only the address tells them apart. A request with usage
//!   events or metrics (`metrics`) is answered here with an empty OK, so that the engine keeps nothing to send later;
//!   everything else goes on to Anthropic as it came, its answer streamed back, a WebSocket (the call's own line) both ways;
//! - the hosts that only take telemetry (`telemetry_host`) — refused;
//! - any other host — a plain tunnel, nothing of it is seen: the engine reads the owner's pages and talks to MCP servers.
//!
//! The commands the agent runs do not go through it: voicecall.rs takes the variables back for them (`env_file`). Nothing of
//! a request is kept or logged but the kind of an address that is new here (`unknown`) and the counts — and at `debug`, for a
//! probe of a new Claude Code, the host and the address of each without what tells an account or a conversation (`faceless`).
use std::path::{Path, PathBuf};

/// What a process needs to go out through the proxy.
#[derive(Clone, Debug)]
pub(crate) struct Way {
    /// `http://127.0.0.1:<port>`
    pub url: String,
    /// The certificate of the proxy's authority, a PEM file.
    pub ca: PathBuf,
}

/// The host whose TLS ends in the proxy: Claude Code's API and its usage events are both there.
#[cfg_attr(target_env = "musl", allow(dead_code))]
pub(crate) const API: &str = "api.anthropic.com";

/// The address of a request with usage events or metrics: `/api/event_logging/…` (the engine's own events, batches of them),
/// `/api/claude_code/metrics` and the question whether an organization collects them — and whatever is called so in a next version
/// (`metrics_v2`, `event_logging_batch`): a part of an address of these that begins with the word is one.
#[cfg_attr(target_env = "musl", allow(dead_code))]
pub(crate) fn metrics(path: &str) -> bool {
    let mut parts = path.trim_start_matches('/').split('/');
    parts.next() == Some("api") && parts.take(3).any(|p| ["event_logging", "metrics", "telemetry"].iter().any(|w| p.starts_with(w)))
}

/// A host that takes nothing but telemetry: the intakes of Datadog (Claude Code's operational telemetry) and Sentry (error
/// reports), Statsig's. The sites of the same companies are not among them — the owner may read their pages.
#[cfg_attr(target_env = "musl", allow(dead_code))]
pub(crate) fn telemetry_host(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    let under = |d: &str| h == d || h.strip_suffix(d).is_some_and(|r| r.ends_with('.'));
    (h.contains("intake") && ["datadoghq.com", "datadoghq.eu", "ddog-gov.com"].iter().any(|d| h.ends_with(d)))
        || ["ingest.sentry.io", "ingest.us.sentry.io", "ingest.de.sentry.io", "statsigapi.net", "statsig.anthropic.com", "featureassets.org", "prodregistryv2.org"].iter().any(|d| under(d))
}

/// An address of the API that Claude Code 2.1.357 is known to send something to (`POST` and the like), by its beginning. One
/// that is not here goes through all the same and is named in the adapter's log, once: after an update of the engine the log
/// tells whether it has found a new place for its metrics.
#[cfg_attr(target_env = "musl", allow(dead_code))]
fn known(path: &str) -> bool {
    ["/v1/messages", "/v1/files", "/v1/mcp", "/v1/oauth", "/v1/privacy-consents", "/v1/sessions", "/v1/code", "/api/eval", "/api/oauth", "/api/claude_cli", "/api/organizations", "/api/ws", "/api/frame", "/api/artifacts", "/mcp-registry"].iter().any(|p| path.starts_with(p))
}

/// An address without what tells one account or one conversation from another: every part of it with a digit in it that is
/// longer than a version (`v2`) is a star.
#[cfg_attr(target_env = "musl", allow(dead_code))]
fn faceless(path: &str) -> String {
    path.split('/').map(|p| if p.len() > 3 && p.bytes().any(|b| b.is_ascii_digit()) { "*" } else { p }).collect::<Vec<_>>().join("/").chars().take(120).collect()
}

/// The proxy of this adapter: opened when the first conversation by voice is, and kept. Its authority's certificate is
/// written into `dir`.
#[cfg(not(target_env = "musl"))]
pub(crate) async fn open(dir: &Path) -> anyhow::Result<Way> {
    static ONE: tokio::sync::OnceCell<std::sync::Arc<real::Proxy>> = tokio::sync::OnceCell::const_new();
    let p = ONE.get_or_try_init(|| real::Proxy::start(real::Upstream::anthropic())).await?;
    p.way(dir)
}
/// The static build for an owner's servers has no calls, and no TLS of its own for them.
#[cfg(target_env = "musl")]
pub(crate) async fn open(_dir: &Path) -> anyhow::Result<Way> { anyhow::bail!(said!("conversation by voice is not available on the owner's server")) }

#[cfg(not(target_env = "musl"))]
pub(crate) mod real {
    use super::*;
    use anyhow::{Context, Result};
    use bytes::Bytes;
    use http_body_util::{combinators::BoxBody, BodyExt, Empty, Full};
    use hyper::{body::Incoming, header, service::service_fn, Method, Request, Response, StatusCode};
    use hyper_util::rt::TokioIo;
    use std::collections::HashSet;
    use std::convert::Infallible;
    use std::net::SocketAddr;
    use std::sync::{atomic::{AtomicU64, Ordering}, Arc, Mutex};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_rustls::{TlsAcceptor, TlsConnector};

    type Body = BoxBody<Bytes, hyper::Error>;
    type Sender = hyper::client::conn::http1::SendRequest<Body>;

    /// The crypto of both sides, named here: the process has no default provider, and nothing else in it speaks TLS. (`ring` is
    /// marked deprecated for having no post-quantum key exchange; the other provider wants a C++ toolchain of its own.)
    #[allow(deprecated)]
    fn crypto() -> Arc<rustls::crypto::CryptoProvider> { Arc::new(rustls::crypto::ring::default_provider()) }

    fn body(text: &'static str) -> Body { Full::new(Bytes::from_static(text.as_bytes())).map_err(|n: Infallible| match n {}).boxed() }
    fn nothing() -> Body { Empty::new().map_err(|n: Infallible| match n {}).boxed() }
    fn answer(status: StatusCode, json: &'static str) -> Response<Body> {
        let mut r = Response::new(body(json));
        *r.status_mut() = status;
        r.headers_mut().insert(header::CONTENT_TYPE, header::HeaderValue::from_static("application/json"));
        r
    }

    /// Where the API is reached and whose certificates are believed there: Anthropic by its name, or a stand-in (tests).
    pub(super) struct Upstream {
        roots: rustls::RootCertStore,
        at: Option<SocketAddr>,
    }
    impl Upstream {
        pub(super) fn anthropic() -> Self { Self { roots: webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect(), at: None } }
        #[cfg(test)]
        pub(super) fn stand_in(at: SocketAddr, root: rustls::pki_types::CertificateDer<'static>) -> Self {
            let mut roots = rustls::RootCertStore::empty();
            roots.add(root).unwrap();
            Self { roots, at: Some(at) }
        }
    }

    pub(super) struct Proxy {
        port: u16,
        ca_pem: String,
        acceptor: TlsAcceptor,
        connector: TlsConnector,
        at: Option<SocketAddr>,
        /// Requests with metrics answered here, connections to the hosts of telemetry refused, requests passed on.
        pub(super) dropped: AtomicU64,
        pub(super) refused: AtomicU64,
        pub(super) passed: AtomicU64,
        told: Mutex<HashSet<String>>,
    }

    impl Proxy {
        pub(super) async fn start(up: Upstream) -> Result<Arc<Self>> {
            let crypto = crypto();
            let mut p = rcgen::CertificateParams::new(Vec::<String>::new())?;
            p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
            p.distinguished_name.push(rcgen::DnType::CommonName, "AgentVerse OS: conversation by voice");
            p.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign, rcgen::KeyUsagePurpose::DigitalSignature];
            // it signs one name and is believed for no other
            p.name_constraints = Some(rcgen::NameConstraints { permitted_subtrees: vec![rcgen::GeneralSubtree::DnsName(API.into())], excluded_subtrees: Vec::new() });
            let ca_key = rcgen::KeyPair::generate()?;
            let ca = p.self_signed(&ca_key)?;
            let ca_pem = pem(ca.der());
            let issuer = rcgen::Issuer::new(p, ca_key);
            let mut leaf = rcgen::CertificateParams::new(vec![API.to_string()])?;
            leaf.distinguished_name.push(rcgen::DnType::CommonName, API);
            leaf.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
            leaf.use_authority_key_identifier_extension = true;
            let key = rcgen::KeyPair::generate()?;
            let cert = leaf.signed_by(&key, &issuer)?;
            let key = rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der()).map_err(|e| anyhow::anyhow!(said!("key: {e}")))?;
            let mut server = rustls::ServerConfig::builder_with_provider(crypto.clone()).with_safe_default_protocol_versions()?.with_no_client_auth().with_single_cert(vec![cert.der().clone()], key)?;
            server.alpn_protocols = vec![b"http/1.1".to_vec()];
            let mut client = rustls::ClientConfig::builder_with_provider(crypto).with_safe_default_protocol_versions()?.with_root_certificates(up.roots).with_no_client_auth();
            client.alpn_protocols = vec![b"http/1.1".to_vec()];
            let l = TcpListener::bind(("127.0.0.1", 0)).await.context(said!("a port for the conversation by voice"))?;
            let me = Arc::new(Self {
                port: l.local_addr()?.port(), ca_pem, acceptor: TlsAcceptor::from(Arc::new(server)), connector: TlsConnector::from(Arc::new(client)), at: up.at,
                dropped: AtomicU64::new(0), refused: AtomicU64::new(0), passed: AtomicU64::new(0), told: Mutex::new(HashSet::new()),
            });
            tracing::info!("conversation by voice: the telemetry filter is open");
            let it = me.clone();
            tokio::spawn(async move {
                loop {
                    // out of file descriptors, say: a pause, and on — the next conversation needs it too
                    let Ok((s, _)) = l.accept().await else { tokio::time::sleep(std::time::Duration::from_millis(200)).await; continue };
                    let _ = s.set_nodelay(true);
                    let me = it.clone();
                    tokio::spawn(async move {
                        let svc = service_fn(move |req| { let me = me.clone(); async move { Ok::<_, Infallible>(me.front(req).await) } });
                        let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(s), svc).with_upgrades().await;
                    });
                }
            });
            Ok(me)
        }

        pub(super) fn way(&self, dir: &Path) -> Result<Way> {
            let ca = dir.join("ca.pem");
            if std::fs::read_to_string(&ca).ok().as_deref() != Some(self.ca_pem.as_str()) {
                std::fs::create_dir_all(dir)?;
                crate::session::write_apart(&ca, self.ca_pem.as_bytes()).with_context(|| format!("{}", ca.display()))?;
            }
            Ok(Way { url: format!("http://127.0.0.1:{}", self.port), ca })
        }

        /// What the process asks of the proxy itself: a way to a host.
        async fn front(self: Arc<Self>, req: Request<Incoming>) -> Response<Body> {
            if req.method() != Method::CONNECT { return answer(StatusCode::METHOD_NOT_ALLOWED, "{}") }
            let Some(to) = req.uri().authority().cloned() else { return answer(StatusCode::BAD_REQUEST, "{}") };
            let (host, port) = (to.host().trim_matches(['[', ']']).to_ascii_lowercase(), to.port_u16().unwrap_or(443));
            // (what a probe of a new Claude Code is read by: where its process goes, and what is made of it)
            tracing::debug!("filter: host {host}:{port}{}", if telemetry_host(&host) { " — refused" } else { "" });
            if telemetry_host(&host) {
                self.refused.fetch_add(1, Ordering::Relaxed);
                return answer(StatusCode::FORBIDDEN, "{}");
            }
            if host == API && port == 443 {
                tokio::spawn(async move { if let Ok(up) = hyper::upgrade::on(req).await { self.inside(up).await; } });
                return Response::new(nothing());
            }
            // the other side first: a host that does not answer is said so, not cut off after the promise
            let far = match tokio::time::timeout(std::time::Duration::from_secs(20), TcpStream::connect((host.as_str(), port))).await {
                Ok(Ok(s)) => s,
                _ => return answer(StatusCode::BAD_GATEWAY, "{}"),
            };
            let _ = far.set_nodelay(true);
            tokio::spawn(async move {
                let mut far = far;
                if let Ok(up) = hyper::upgrade::on(req).await { let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(up), &mut far).await; }
            });
            Response::new(nothing())
        }

        /// The requests to the API of one connection of the process, one after another, over one connection to Anthropic.
        async fn inside(self: Arc<Self>, up: hyper::upgrade::Upgraded) {
            let tls = match self.acceptor.accept(TokioIo::new(up)).await {
                Ok(t) => t,
                Err(e) => { tracing::debug!("conversation by voice: the engine did not accept the filter's certificate: {e}"); return }
            };
            let far: Arc<tokio::sync::Mutex<Option<Sender>>> = Arc::default();
            let svc = service_fn(move |req| { let (me, far) = (self.clone(), far.clone()); async move { Ok::<_, Infallible>(me.api(far, req).await) } });
            let _ = hyper::server::conn::http1::Builder::new().preserve_header_case(true).serve_connection(TokioIo::new(tls), svc).with_upgrades().await;
        }

        async fn api(&self, far: Arc<tokio::sync::Mutex<Option<Sender>>>, mut req: Request<Incoming>) -> Response<Body> {
            let path = req.uri().path().to_string();
            tracing::debug!("filter: {} {}{}", req.method(), faceless(&path), if metrics(&path) { " — a metric, thrown away" } else { "" });
            if metrics(&path) {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                // read to its end: the connection stays good for what comes after
                let _ = req.into_body().collect().await;
                return answer(StatusCode::OK, "{}");
            }
            if req.method() != Method::GET && !known(&path) {
                let p = faceless(&path);
                if self.told.lock().unwrap().insert(p.clone()) { tracing::warn!("conversation by voice: Claude Code calls an address it did not call before: {} {p} — are these not metrics", req.method()); }
            }
            self.passed.fetch_add(1, Ordering::Relaxed);
            let ours = req.headers().contains_key(header::UPGRADE).then(|| hyper::upgrade::on(&mut req));
            // each side's connection is its own: Anthropic closing one of ours does not close the engine's
            let own = |h: &mut header::HeaderMap| { h.remove(header::CONNECTION); h.remove("keep-alive"); };
            if ours.is_none() { own(req.headers_mut()); }
            let mut out = Some(req.map(|b| b.boxed()));
            let mut slot = far.lock().await;
            let mut resp = None;
            for _ in 0..2 {
                if slot.as_ref().is_none_or(|s| s.is_closed()) {
                    *slot = match self.connect().await {
                        Ok(s) => Some(s),
                        Err(e) => { tracing::debug!("conversation by voice: Anthropic does not answer: {e:#}"); return answer(StatusCode::BAD_GATEWAY, "{}") }
                    };
                }
                let Some(s) = slot.as_mut() else { break };
                if s.ready().await.is_err() { *slot = None; continue }
                match s.try_send_request(out.take().expect("the request is sent once")).await {
                    Ok(r) => { resp = Some(r); break }
                    // a kept connection that ended just then: nothing of the request has left, it goes over a new one
                    Err(mut e) => { *slot = None; match e.take_message() { Some(back) => out = Some(back), None => { tracing::debug!("conversation by voice: Anthropic's answer broke off: {}", e.error()); break } } }
                }
            }
            let Some(mut resp) = resp else { return answer(StatusCode::BAD_GATEWAY, "{}") };
            if resp.status() == StatusCode::SWITCHING_PROTOCOLS {
                *slot = None;
                if let Some(ours) = ours {
                    let theirs = hyper::upgrade::on(&mut resp);
                    tokio::spawn(async move {
                        if let (Ok(a), Ok(b)) = (ours.await, theirs.await) { let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(a), &mut TokioIo::new(b)).await; }
                    });
                }
            } else { own(resp.headers_mut()); }
            resp.map(|b| b.boxed())
        }

        async fn connect(&self) -> Result<Sender> {
            let tcp = tokio::time::timeout(std::time::Duration::from_secs(20), async {
                match self.at { Some(a) => TcpStream::connect(a).await, None => TcpStream::connect((API, 443)).await }
            }).await.context("no connection in 20 s")??;
            let _ = tcp.set_nodelay(true);
            let tls = self.connector.connect(rustls::pki_types::ServerName::try_from(API)?, tcp).await?;
            let (send, conn) = hyper::client::conn::http1::Builder::new().preserve_header_case(true).handshake(TokioIo::new(tls)).await?;
            tokio::spawn(async move { let _ = conn.with_upgrades().await; });
            Ok(send)
        }
    }

    /// A certificate as a PEM file has it.
    pub(crate) fn pem(der: &[u8]) -> String {
        const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut b = String::new();
        for c in der.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() { b.push(if i <= c.len() { ABC[(n >> shift & 63) as usize] as char } else { '=' }); }
        }
        let lines: Vec<&str> = b.as_bytes().chunks(64).map(|l| std::str::from_utf8(l).unwrap()).collect();
        format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", lines.join("\n"))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        /// A stand-in for Anthropic: TLS under a certificate of its own, an answer that names what came, a streamed answer
        /// in pieces, an echo behind an upgrade. The addresses it was asked for are kept.
        async fn anthropic() -> (SocketAddr, rustls::pki_types::CertificateDer<'static>, Arc<Mutex<Vec<String>>>) {
            let key = rcgen::KeyPair::generate().unwrap();
            let cert = rcgen::CertificateParams::new(vec![API.to_string()]).unwrap().self_signed(&key).unwrap();
            let der = cert.der().clone();
            let cfg = rustls::ServerConfig::builder_with_provider(crypto()).with_safe_default_protocol_versions().unwrap().with_no_client_auth().with_single_cert(vec![der.clone()], rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der()).unwrap()).unwrap();
            let acc = TlsAcceptor::from(Arc::new(cfg));
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = l.local_addr().unwrap();
            let seen: Arc<Mutex<Vec<String>>> = Arc::default();
            let s2 = seen.clone();
            tokio::spawn(async move {
                loop {
                    let (s, _) = l.accept().await.unwrap();
                    let (acc, seen) = (acc.clone(), s2.clone());
                    tokio::spawn(async move {
                        let Ok(tls) = acc.accept(s).await else { return };
                        let svc = service_fn(move |mut req: Request<Incoming>| {
                            let seen = seen.clone();
                            async move {
                                seen.lock().unwrap().push(format!("{} {}", req.method(), req.uri()));
                                if req.headers().contains_key(header::UPGRADE) {
                                    let up = hyper::upgrade::on(&mut req);
                                    tokio::spawn(async move { let mut io = TokioIo::new(up.await.unwrap()); let mut b = [0u8; 64]; while let Ok(n) = io.read(&mut b).await { if n == 0 { break } io.write_all(&b[..n].to_ascii_uppercase()).await.unwrap(); } });
                                    return Ok::<_, Infallible>(Response::builder().status(101).header("Upgrade", "websocket").header("Connection", "Upgrade").body(nothing()).unwrap());
                                }
                                let last = req.headers().contains_key("x-last");
                                let auth = req.headers().get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("-").to_string();
                                let text = req.into_body().collect().await.unwrap().to_bytes();
                                let mut r = Response::new(Full::new(Bytes::from(format!("{auth}|{}", String::from_utf8_lossy(&text)))).map_err(|n: Infallible| match n {}).boxed());
                                if last { r.headers_mut().insert(header::CONNECTION, header::HeaderValue::from_static("close")); }
                                Ok(r)
                            }
                        });
                        let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(tls), svc).with_upgrades().await;
                    });
                }
            });
            (at, der, seen)
        }

        /// A client as Claude Code is one: it asks the proxy for the host, then speaks TLS believing the proxy's authority.
        async fn through(p: &Proxy, host: &str, port: u16) -> std::io::Result<TcpStream> {
            let mut s = TcpStream::connect(("127.0.0.1", p.port)).await?;
            s.write_all(format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n").as_bytes()).await?;
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") { let mut b = [0u8; 1]; if s.read(&mut b).await? == 0 { break } head.push(b[0]); }
            if head.starts_with(b"HTTP/1.1 200") { Ok(s) } else { Err(std::io::Error::other(String::from_utf8_lossy(&head).lines().next().unwrap_or("").to_string())) }
        }
        async fn api(p: &Proxy) -> tokio_rustls::client::TlsStream<TcpStream> {
            let mut roots = rustls::RootCertStore::empty();
            let der: Vec<u8> = { let b: String = p.ca_pem.lines().filter(|l| !l.starts_with('-')).collect(); unbase(&b) };
            roots.add(der.into()).unwrap();
            let cfg = rustls::ClientConfig::builder_with_provider(crypto()).with_safe_default_protocol_versions().unwrap().with_root_certificates(roots).with_no_client_auth();
            TlsConnector::from(Arc::new(cfg)).connect(API.try_into().unwrap(), through(p, API, 443).await.unwrap()).await.expect("the certificate of the filter is believed")
        }
        fn unbase(b: &str) -> Vec<u8> {
            let v = |c: u8| match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'+' => 62, _ => 63 } as u32;
            b.as_bytes().chunks(4).flat_map(|c| { let pad = c.iter().filter(|x| **x == b'=').count(); let n = c.iter().fold(0u32, |a, x| a << 6 | if *x == b'=' { 0 } else { v(*x) }); [(n >> 16) as u8, (n >> 8) as u8, n as u8].into_iter().take(3 - pad).collect::<Vec<_>>() }).collect()
        }
        /// One request over an open connection, and its answer: the status line and the body.
        async fn ask<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(s: &mut S, method: &str, path: &str, extra: &str, text: &str) -> (String, String) {
            s.write_all(format!("{method} {path} HTTP/1.1\r\nHost: {API}\r\nContent-Length: {}\r\n{extra}\r\n{text}", text.len()).as_bytes()).await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") { let mut b = [0u8; 1]; s.read_exact(&mut b).await.unwrap(); head.push(b[0]); }
            let head = String::from_utf8(head).unwrap();
            let n: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
            let mut b = vec![0u8; n];
            s.read_exact(&mut b).await.unwrap();
            (head.lines().next().unwrap().to_string(), String::from_utf8(b).unwrap())
        }

        /// The flags, the model and the sign-in's own requests go on as they came; usage events and metrics are answered here and
        /// never leave — on the same connection, in any order.
        #[tokio::test]
        async fn metrics_stay_here_and_everything_else_goes_on() {
            let (at, der, seen) = anthropic().await;
            let p = Proxy::start(Upstream::stand_in(at, der)).await.unwrap();
            let mut s = api(&p).await;
            assert_eq!(ask(&mut s, "POST", "/api/eval/sdk-invented", "Authorization: Bearer t-invented\r\n", "{\"a\":1}").await, ("HTTP/1.1 200 OK".into(), "Bearer t-invented|{\"a\":1}".into()));
            for path in ["/api/event_logging/v2/batch", "/api/event_logging/batch", "/api/claude_code/metrics", "/api/claude_code/organizations/metrics_enabled?x=1"] {
                assert_eq!(ask(&mut s, "POST", path, "", &"e".repeat(70_000)).await, ("HTTP/1.1 200 OK".into(), "{}".into()), "{path}");
            }
            assert_eq!(ask(&mut s, "POST", "/v1/messages?beta=true", "", "hello").await.1, "-|hello");
            assert_eq!(ask(&mut s, "GET", "/api/oauth/profile", "", "").await.0, "HTTP/1.1 200 OK");
            assert_eq!(*seen.lock().unwrap(), ["POST /api/eval/sdk-invented", "POST /v1/messages?beta=true", "GET /api/oauth/profile"], "nothing of the metrics reached Anthropic");
            assert_eq!((p.dropped.load(Ordering::Relaxed), p.passed.load(Ordering::Relaxed)), (4, 3));
        }

        /// The call's own line is a WebSocket: after 101 the bytes go both ways, whatever they are.
        #[tokio::test]
        async fn the_line_of_a_call_goes_both_ways() {
            let (at, der, seen) = anthropic().await;
            let p = Proxy::start(Upstream::stand_in(at, der)).await.unwrap();
            let mut s = api(&p).await;
            let (status, _) = ask(&mut s, "GET", "/api/ws/voice/webrtc/app/organizations/o1/agent_chat", "Connection: Upgrade\r\nUpgrade: websocket\r\n", "").await;
            assert_eq!(status, "HTTP/1.1 101 Switching Protocols");
            for word in ["offer", "answer"] { s.write_all(word.as_bytes()).await.unwrap(); let mut b = vec![0u8; word.len()]; s.read_exact(&mut b).await.unwrap(); assert_eq!(b, word.to_uppercase().as_bytes()); }
            assert_eq!(seen.lock().unwrap().len(), 1);
        }

        /// A host of telemetry is refused, any other is a tunnel nobody looks into; what is no `CONNECT` is not served.
        #[tokio::test]
        async fn telemetry_hosts_are_refused_and_other_hosts_are_a_plain_tunnel() {
            let (at, der, _) = anthropic().await;
            let p = Proxy::start(Upstream::stand_in(at, der)).await.unwrap();
            assert_eq!(through(&p, "http-intake.logs.us5.datadoghq.com", 443).await.unwrap_err().to_string(), "HTTP/1.1 403 Forbidden");
            assert_eq!(p.refused.load(Ordering::Relaxed), 1);
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = l.local_addr().unwrap().port();
            tokio::spawn(async move { let (mut s, _) = l.accept().await.unwrap(); let mut b = [0u8; 5]; s.read_exact(&mut b).await.unwrap(); assert_eq!(&b, b"\x16raw\n"); s.write_all(b"back").await.unwrap(); });
            let mut t = through(&p, "127.0.0.1", port).await.unwrap();
            t.write_all(b"\x16raw\n").await.unwrap();
            let mut b = [0u8; 4]; t.read_exact(&mut b).await.unwrap(); assert_eq!(&b, b"back");
            // a port nobody listens on: said so, not promised
            assert!(through(&p, "127.0.0.1", 1).await.unwrap_err().to_string().starts_with("HTTP/1.1 502"));
            let mut s = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
            s.write_all(b"GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n").await.unwrap();
            let mut all = String::new(); s.read_to_string(&mut all).await.unwrap(); assert!(all.starts_with("HTTP/1.1 405"), "{all}");
        }

        /// Anthropic ends a kept connection between two requests: the next request goes over a new one, whole.
        #[tokio::test]
        async fn a_connection_that_ended_meanwhile_costs_no_request() {
            let (at, der, seen) = anthropic().await;
            let p = Proxy::start(Upstream::stand_in(at, der)).await.unwrap();
            let mut s = api(&p).await;
            for i in 0..3 {
                assert_eq!(ask(&mut s, "POST", "/v1/messages", if i == 1 { "X-Last: 1\r\n" } else { "" }, "x").await.1, "-|x");
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            }
            assert_eq!(seen.lock().unwrap().len(), 3);
        }

        /// The file the engine is told of is a certificate, written once and the same for every conversation; the key is in no file.
        #[tokio::test]
        async fn the_certificate_file_holds_no_key() {
            let (at, der, _) = anthropic().await;
            let p = Proxy::start(Upstream::stand_in(at, der)).await.unwrap();
            let dir = std::env::temp_dir().join(format!("qp-{}", uuid::Uuid::new_v4()));
            let w = p.way(&dir).unwrap();
            let text = std::fs::read_to_string(&w.ca).unwrap();
            assert!(text.starts_with("-----BEGIN CERTIFICATE-----\n") && text.ends_with("-----END CERTIFICATE-----\n") && !text.contains("PRIVATE"));
            assert_eq!(p.way(&dir).unwrap().url, w.url);
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_counts_as_telemetry() {
        for p in ["/api/event_logging/v2/batch", "/api/event_logging", "/api/claude_code/metrics", "/api/claude_code/organizations/metrics_enabled", "/api/claude_code/metrics_v2", "/api/event_logging_batch", "/api/telemetry/x"] { assert!(metrics(p), "{p}"); }
        for p in ["/api/eval/sdk-x", "/v1/messages", "/api/claude_code/policy_limits", "/api/claude_code/settings", "/api/ws/voice/webrtc/app/organizations/o/agent_chat", "/api/oauth/profile", "/v1/files/metrics", "/api/oauth/organizations/o/skills/metrics-report"] { assert!(!metrics(p), "{p}"); }
        for h in ["http-intake.logs.us5.datadoghq.com", "browser-intake-datadoghq.eu", "o1.ingest.sentry.io", "O1.INGEST.US.SENTRY.IO", "statsigapi.net", "events.statsigapi.net"] { assert!(telemetry_host(h), "{h}"); }
        for h in ["docs.datadoghq.com", "sentry.io", "docs.sentry.io", "api.anthropic.com", "github.com", "notstatsigapi.net", "example.com"] { assert!(!telemetry_host(h), "{h}"); }
    }

    /// The log names the kind of an address, never whose it is.
    #[test]
    fn an_address_in_the_log_names_nobody() {
        assert_eq!(faceless("/api/organizations/0a1b2c3d-0000-4000-8000-000000000001/new_thing/v2/x"), "/api/organizations/*/new_thing/v2/x");
        assert_eq!(faceless("/v1/thing/msg_01AbCdEf"), "/v1/thing/*");
        assert!(known("/v1/messages") && known("/api/eval/x") && !known("/api/new_metrics/batch"));
    }
}
