//! Project gate: a Caddy container on the macvlan in `net-<project>`; serves exactly the granted routes
//! `http://<capability>.gate` → `<service>:<port>` in the provider's network, and for external providers (`type:
//! external`) — to their https address with key insertion; everything else — 403 "no grant". An external provider stands
//! there by the addresses the core has resolved (`gateaddr.rs`); an app of the gate's own networks by its name, which
//! Docker keeps for them.

use crate::model::{AppState, Grant};
use anyhow::Result;
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::Path;

pub enum Upstream {
    /// `<service>:<port>` in the app network.
    Internal(String),
    /// External address `https://host[:port]`; the key is inserted into the headers, Host — the
    /// upstream host. `addrs` — where the host is, the one to use first at the front; empty — not known yet: Caddy looks the
    /// name up itself.
    External { url: String, key: Option<String>, addrs: Vec<Ipv4Addr> },
}

pub struct GateRoute<'a> {
    pub capability: &'a str,
    pub upstream: Upstream,
}

/// What every route says of the streams that go through it. A reload — a grant, a revocation, a new address of a provider —
/// must not cut an answer on its way. An answer over plain HTTP, streamed or not, Caddy ends under the configuration it began
/// under, however long it takes: its `grace_period` has no end unless one is set — so none is set here. A connection that was
/// upgraded (WebSocket) it closes as soon as that configuration is gone, unless the route gives it time: an hour.
const STREAMS: &str = "stream_close_delay 1h";

/// Between several addresses of one provider: the first that answers. One that does not take a connection is left alone for
/// ten seconds and the request goes on to the next — with all of them silent it waits for the first to come back, which the
/// longer second time allows. With one address there is nothing to choose, and nothing of this is written.
///
/// How long one connection is waited for (`DIAL`) says how many silent addresses a request gets past before the first of them
/// is no longer left alone and has its turn again: eight, with a second for each. With Caddy's own three seconds it was three,
/// and with five in front of a good one no request ever reached it.
const FAILOVER: [&str; 3] = ["lb_policy first", "lb_try_duration 15s", "fail_duration 10s"];
const DIAL: &str = "dial_timeout 1s";

/// The provider at `url` by its addresses: where Caddy dials, the `Host` it asks for — the same as by name — and what else
/// the route needs: over https the certificate is checked against the name, as before. None — by its name: no address is
/// known, or the owner gave an address himself.
fn by_address(url: &str, addrs: &[Ipv4Addr]) -> Option<(String, String, Vec<String>)> {
    let (host, port) = crate::wsnet::host_port(url)?;
    let name = host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b));
    if addrs.is_empty() || !name || host.parse::<Ipv4Addr>().is_ok() { return None }
    let mut lines: Vec<String> = Vec::new();
    if addrs.len() > 1 { lines.extend(FAILOVER.map(String::from)); }
    // without a scheme Caddy would take port 443 for https
    let https = url.starts_with("https://");
    let mut transport: Vec<String> = Vec::new();
    if https { transport.extend(["tls".to_string(), format!("tls_server_name {host}")]); }
    if addrs.len() > 1 { transport.push(DIAL.into()); }
    if !transport.is_empty() { lines.push("transport http {".into()); lines.extend(transport.iter().map(|l| format!("  {l}"))); lines.push("}".into()); }
    let scheme = if https { "" } else { "http://" };
    Some((addrs.iter().map(|a| format!("{scheme}{a}:{port}")).collect::<Vec<_>>().join(" "), format!("{host}:{port}"), lines))
}

fn caddy_quote(v: &str) -> String {
    format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Paths of a model proxy's management (the Management API under `/v0/management`, its panel
/// `/management.html`) that the `llm` route answers 403 itself: a workspace gets the models, never the proxy's settings,
/// sign-ins or keys. The core reaches the management API directly (`gateauth.rs`), not through a gate. Caddy's `path`
/// matcher compares case-insensitively against the cleaned, unescaped path, so `//v0/…`, `/V0/…` and `/v1/../v0/…` are
/// caught as well. Refused with them since the proxy grew: its v8 Management API (`/v8/…`, one of whose routes takes no
/// key at all); its WebSocket tunnel (`/v1/tunnel`) — every client of one key lands in one
/// group, and all projects share the key the gate inserts, so the tunnel would be a channel between projects and to
/// whatever else the owner runs under that key; and the two routes that make the proxy mint temporary keys of its own
/// (`/v1/realtime/client_secrets`, `/v1/realtime/sessions`) — a key a workspace could then use past the gate.
const LLM_MANAGEMENT_DENY: &str = "  @management path /v0 /v0/* /v8 /v8/* /management* /v1/tunnel /v1/tunnel/* /v1/realtime/client_secrets /v1/realtime/sessions\n  respond @management \"management is not served through the gate\" 403\n";

/// The only paths of an `llm` route that reach the provider: the gate puts the real key on every request it forwards, so
/// any other path of the provider would be served to a workspace with that key — LiteLLM mints keys with its master key
/// (`/key/generate`), Ollama deletes and pulls models (`/api/delete`, `/api/pull`), a proxy of subscriptions has its Management
/// API. Allowed: the model APIs of OpenAI and Anthropic (`/v1/…`: `/v1/responses`, `/v1/chat/completions`,
/// `/v1/messages`, `/v1/models`), Gemini (`/v1beta/…`, `/v1alpha/…`, `/v1internal:…` of Code Assist) and the reading and
/// generating endpoints of the native Ollama API. Caddy's `path` matcher compares against the cleaned, unescaped path,
/// so `/v1/../api/delete` is refused as `/api/delete`.
pub const LLM_MODEL_PATHS: &[&str] = &["/v1/*", "/v1beta/*", "/v1alpha/*", "/v1internal*", "/api/chat", "/api/generate", "/api/embed", "/api/embeddings", "/api/tags", "/api/show", "/api/version", "/api/ps"];

/// Which paths an `llm` route forwards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LlmPaths {
    /// `LLM_MODEL_PATHS` only; the management paths are refused first, everything else after.
    Models,
    /// Everything but the management paths (`LLM_MANAGEMENT_DENY`) — the escape hatch `CLOUDD_GATE_PATHS=open` in the
    /// core's environment. The allow-list has not been tried against live engines yet: should one of them need a path
    /// outside it, this brings the previous rule back until the list is fixed.
    Open,
}

/// `LlmPaths` from the core's environment: `Open` with `CLOUDD_GATE_PATHS=open`, else `Models`.
pub fn llm_paths() -> LlmPaths {
    match std::env::var("CLOUDD_GATE_PATHS") { Ok(v) if v.trim() == "open" => LlmPaths::Open, _ => LlmPaths::Models }
}

pub fn render_caddyfile(project: &str, routes: &[GateRoute<'_>]) -> String {
    render(project, routes, llm_paths(), false)
}

#[cfg(test)]
pub fn render_caddyfile_with(project: &str, routes: &[GateRoute<'_>], llm: LlmPaths) -> String { render(project, routes, llm, false) }

/// The file as it was before the providers stood in it by address: their names, nothing about streams. For a Caddy that does
/// not take the other one (`Service::write_gate`).
pub fn render_plain(project: &str, routes: &[GateRoute<'_>]) -> String { render(project, routes, llm_paths(), true) }

fn render(project: &str, routes: &[GateRoute<'_>], llm: LlmPaths, plain: bool) -> String {
    let mut out = format!(
        "# gate of project {project} — rendered by cloudd from the grants; edits made by hand will be overwritten\n{{\n  auto_https off\n  admin localhost:2019\n}}\n\n"
    );
    for r in routes {
        let cap = r.capability;
        let (up, mut block): (String, Vec<String>) = match &r.upstream {
            Upstream::Internal(up) => (up.clone(), Vec::new()),
            Upstream::External { url, key, addrs } => {
                let (up, host, more) = by_address(url, addrs).filter(|_| !plain).unwrap_or_else(|| (url.clone(), "{upstream_hostport}".into(), Vec::new()));
                let mut b = vec![format!("header_up Host {host}")];
                if let Some(k) = key {
                    b.push(format!("header_up Authorization {}", caddy_quote(&format!("Bearer {k}"))));
                    b.extend(["x-api-key", "x-goog-api-key"].map(|h| format!("header_up {h} {}", caddy_quote(k))));
                }
                b.extend(more);
                (up, b)
            }
        };
        if !plain { block.push(STREAMS.into()); }
        // `reverse_proxy <matcher> <where>` with its block, `pad` deep
        let proxy = |pad: &str, matcher: &str| match block.as_slice() {
            [] => format!("{pad}reverse_proxy {matcher}{up}\n"),
            b => format!("{pad}reverse_proxy {matcher}{up} {{\n{}{pad}}}\n", b.iter().map(|l| format!("{pad}  {l}\n")).collect::<String>()),
        };
        out.push_str(&format!("http://{cap}.gate, http://{cap}.gate:80 {{\n"));
        match (cap == "llm", llm) {
            // `route` keeps the order as written: the management paths are refused first, then only the model paths are
            // proxied, and whatever is left is refused at the gate
            (true, LlmPaths::Models) => {
                out.push_str(&format!("  @management path /v0 /v0/* /v8 /v8/* /management* /v1/tunnel /v1/tunnel/* /v1/realtime/client_secrets /v1/realtime/sessions\n  @models path {}\n  route {{\n", LLM_MODEL_PATHS.join(" ")));
                out.push_str("    respond @management \"management is not served through the gate\" 403\n");
                out.push_str(&proxy("    ", "@models "));
                out.push_str("    respond \"only model paths are served through the gate\" 403\n  }\n");
            }
            // `respond` precedes `reverse_proxy` in Caddy's directive order: a matched request never reaches the provider
            (is_llm, _) => {
                if is_llm { out.push_str(LLM_MANAGEMENT_DENY); }
                out.push_str(&proxy("  ", ""));
            }
        }
        out.push_str("}\n\n");
    }
    out.push_str("http:// {\n  respond \"no grant\" 403\n}\n");
    out
}

/// Routes from grants: capability → the app that provides it → the endpoint in `<app>-net`, or an external
/// address (`externals`: app name → (url, key, addresses) for `type: external`).
pub fn routes_for<'a>(grants: &'a [Grant], apps: &'a [AppState], externals: &HashMap<String, (String, Option<String>, Vec<Ipv4Addr>)>) -> Vec<GateRoute<'a>> {
    grants
        .iter()
        .filter_map(|g| {
            let app = apps.iter().find(|a| a.name == g.app)?;
            let upstream = match externals.get(&g.app) {
                Some((url, key, addrs)) => Upstream::External { url: url.clone(), key: key.clone(), addrs: addrs.clone() },
                None => Upstream::Internal(format!("{}:{}", app.manifest.endpoint.service, app.manifest.endpoint.port)),
            };
            Some(GateRoute { capability: &g.capability, upstream })
        })
        .collect()
}

/// The file in its place when it is not the same already (true): whole at every moment — the gate may be reading it —, with
/// the rights of the one before (the providers' keys are in it).
pub fn write_caddyfile(dir: &Path, content: &str) -> Result<bool> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("Caddyfile");
    let changed = std::fs::read_to_string(&path).map(|old| old != content).unwrap_or(true);
    if changed {
        crate::setup::replace_file(&path, content, std::fs::metadata(&path).ok().as_ref())?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn external(url: &str, key: Option<&str>, addrs: &[&str]) -> GateRoute<'static> {
        GateRoute { capability: "llm", upstream: Upstream::External { url: url.into(), key: key.map(String::from), addrs: addrs.iter().map(|a| a.parse().unwrap()).collect() } }
    }
    /// The `reverse_proxy` of the `llm` route, its block with it.
    fn proxy(text: &str) -> String {
        let start = text.find("    reverse_proxy @models ").unwrap();
        text[start..start + text[start..].find("\n    }\n").unwrap() + 7].to_string()
    }

    #[test]
    fn a_provider_stands_by_its_addresses_and_is_checked_by_its_name() {
        // two addresses: the first that answers; the certificate, the server name and the Host are those of the name
        let two = render_caddyfile_with("alpha", &[external("https://p.example", Some("k-invented"), &["203.0.113.7", "203.0.113.9"])], LlmPaths::Models);
        assert_eq!(proxy(&two), "    reverse_proxy @models 203.0.113.7:443 203.0.113.9:443 {
      header_up Host p.example:443
      header_up Authorization \"Bearer k-invented\"
      header_up x-api-key \"k-invented\"
      header_up x-goog-api-key \"k-invented\"
      lb_policy first
      lb_try_duration 15s
      fail_duration 10s
      transport http {
        tls
        tls_server_name p.example
        dial_timeout 1s
      }
      stream_close_delay 1h
    }
");
        // one, on a port of its own: nothing to choose from
        let one = render_caddyfile_with("alpha", &[external("https://p.example:8443", None, &["203.0.113.7"])], LlmPaths::Models);
        assert_eq!(proxy(&one), "    reverse_proxy @models 203.0.113.7:8443 {\n      header_up Host p.example:8443\n      transport http {\n        tls\n        tls_server_name p.example\n      }\n      stream_close_delay 1h\n    }\n");
        // over plain http likewise, without a certificate
        let http = render_caddyfile_with("alpha", &[external("http://ollama.lan:11434", None, &["192.168.1.5"])], LlmPaths::Models);
        assert_eq!(proxy(&http), "    reverse_proxy @models http://192.168.1.5:11434 {\n      header_up Host ollama.lan:11434\n      stream_close_delay 1h\n    }\n");
        // no address yet: by its name, as before
        let none = render_caddyfile_with("alpha", &[external("https://p.example", None, &[])], LlmPaths::Models);
        assert_eq!(proxy(&none), "    reverse_proxy @models https://p.example {\n      header_up Host {upstream_hostport}\n      stream_close_delay 1h\n    }\n");
        // an address the owner gave is there already
        for url in ["https://203.0.113.7", "http://10.0.0.5:11434"] {
            let text = render_caddyfile_with("alpha", &[external(url, None, &["203.0.113.7"])], LlmPaths::Models);
            assert!(proxy(&text).starts_with(&format!("    reverse_proxy @models {url} {{\n      header_up Host {{upstream_hostport}}\n")), "{text}");
        }
        // the certificate is never left unchecked
        for text in [two, one, http, none] { assert!(!text.contains("insecure"), "{text}"); }
    }

    #[test]
    fn every_route_gives_a_stream_time_and_nothing_ends_a_plain_answer() {
        let routes = || [external("https://p.example", Some("k"), &["203.0.113.7", "203.0.113.9"]), GateRoute { capability: "git", upstream: Upstream::Internal("gitea:3000".into()) }];
        for llm in [LlmPaths::Models, LlmPaths::Open] {
            let text = render_caddyfile_with("alpha", &routes(), llm);
            // the apps of the gate's own networks are found by their names
            assert!(text.contains("  reverse_proxy gitea:3000 {\n    stream_close_delay 1h\n  }\n"), "{text}");
            assert_eq!((text.matches("reverse_proxy ").count(), text.matches("stream_close_delay 1h\n").count()), (2, 2), "{text}");
            assert!(!text.contains("grace_period"), "Caddy's own has no end: {text}");
            assert_eq!(text.matches('{').count(), text.matches('}').count());
        }
        // the file as it was before: the names, nothing about streams
        let plain = render_plain("alpha", &routes());
        assert!(plain.contains(" https://p.example {\n") && plain.contains("  reverse_proxy gitea:3000\n") && plain.contains("header_up Host {upstream_hostport}\n"), "{plain}");
        for word in ["203.0.113", "stream_close", "lb_", "transport", "fail_"] { assert!(!plain.contains(word), "{word}: {plain}"); }
    }

    /// The files as Caddy itself reads them, where there is a `caddy`: the core puts nothing into a gate that it does not
    /// take, but a gate should not have to say so.
    #[test]
    fn caddy_takes_the_files_when_there_is_one() {
        let d = tempfile::tempdir().unwrap();
        for (n, addrs) in [vec![], vec!["203.0.113.7"], vec!["203.0.113.7", "203.0.113.9"]].iter().enumerate() {
            for (m, (url, llm)) in [("https://p.example", LlmPaths::Models), ("http://ollama.lan:11434", LlmPaths::Models), ("https://p.example:8443", LlmPaths::Open)].into_iter().enumerate() {
                let text = render_caddyfile_with("alpha", &[external(url, Some("k\"1"), addrs), GateRoute { capability: "git", upstream: Upstream::Internal("gitea:3000".into()) }], llm);
                let file = d.path().join(format!("Caddyfile-{n}-{m}"));
                std::fs::write(&file, &text).unwrap();
                match std::process::Command::new("caddy").args(["validate", "--adapter", "caddyfile", "--config"]).arg(&file).env("HOME", d.path()).output() {
                    Ok(o) => assert!(o.status.success(), "{}\n{text}", String::from_utf8_lossy(&o.stderr)),
                    Err(e) => return eprintln!("no caddy here ({e}): the files were not tried"),
                }
            }
        }
    }

    /// The file is whole at every moment and keeps the rights it had.
    #[test]
    fn the_file_is_replaced_whole_with_the_rights_it_had() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("Caddyfile");
        assert!(write_caddyfile(d.path(), "one").unwrap());
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        // whoever has the old one open goes on reading it
        let open = std::fs::File::open(&file).unwrap();
        assert!(write_caddyfile(d.path(), "two").unwrap() && !write_caddyfile(d.path(), "two").unwrap());
        assert_eq!((std::io::read_to_string(open).unwrap().as_str(), std::fs::read_to_string(&file).unwrap().as_str()), ("one", "two"));
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o7777, 0o600);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1, "nothing is left beside it");
    }

    /// A load balancer answers with up to eight addresses, and they may go silent together: one request has to get past seven of
    /// them within the time it tries — and before the first of them is no longer left alone, for then that one has its turn
    /// again. (A silent address costs the time of a dial, three seconds unless the file says another, and a quarter of a second
    /// until the next. A real Caddy 2.11.9 with three seconds: behind three silent addresses the good one answered after 9.8 s;
    /// behind five every request ended in 502 after 16 s. With one second: behind eight, after 10 s.)
    #[test]
    fn a_request_gets_past_as_many_silent_addresses_as_an_answer_brings() {
        let secs = |text: &str, what: &str| text.lines().find_map(|l| l.trim().strip_prefix(what)?.trim().strip_suffix('s')?.parse::<f64>().ok());
        let addrs: Vec<String> = (1..=8).map(|n| format!("203.0.113.{n}")).collect();
        for url in ["https://p.example", "http://ollama.lan:11434"] {
            let text = render_caddyfile_with("alpha", &[external(url, None, &addrs.iter().map(String::as_str).collect::<Vec<_>>())], LlmPaths::Models);
            let (dial, tries, alone) = (secs(&text, "dial_timeout ").unwrap_or(3.0), secs(&text, "lb_try_duration ").unwrap(), secs(&text, "fail_duration ").unwrap());
            assert!(7.0 * (dial + 0.25) < tries.min(alone), "seven silent ones take {} s, a request tries for {tries} s, one is left alone for {alone} s: {text}", 7.0 * (dial + 0.25));
        }
        // one address: nothing to go on to, and nothing is hurried
        assert_eq!(secs(&render_caddyfile_with("alpha", &[external("https://p.example", None, &["203.0.113.7"])], LlmPaths::Models), "dial_timeout "), None);
    }
}
