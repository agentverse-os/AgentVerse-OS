//! Core unit tests: contracts (parsing), renders (gate, edge), storage (SQLite + age).

use crate::caddy::{EdgeCaddy, EdgeInput};
use crate::gate;
use crate::model::*;
use crate::store::{self, Store};

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().expect("tempdir")
}

fn manifest(name: &str, provides: &[&str], mode: RouteMode, port: Option<u16>) -> AppManifest {
    AppManifest {
        login: LoginSpec::default(),
        recommended: None,
        schema: 1,
        name: name.into(),
        title: None,
        description: None,
        i18n: Default::default(),
        external: None,
        icon: None,
        kind: AppKind::App,
        compose: "./compose.yaml".into(),
        provides: provides.iter().map(|s| s.to_string()).collect(),
        requires: vec![],
        route: RouteSpec { mode, prefix: None, port, open: OpenMode::Iframe },
        auth: None,
        env: Default::default(),
        data: vec![],
        health: None,
        endpoint: Endpoint { service: name.into(), port: 80 },
        hooks: Hooks::default(),
        origin: "manual".into(),
        upstream: None,
        settings: vec![],
        host_docker_socket: false,
        notes: vec![],
        gallery: vec![],
        readme: None,
        website: None,
        tags: vec![],
    }
}

fn app_state(m: AppManifest, port: Option<u16>) -> AppState {
    AppState { name: m.name.clone(), manifest: m, port, komodo_stack_id: None, installed_at: store::now() }
}

// ---------- project.yaml ----------

#[test]
fn project_yaml_parses_gib_and_defaults() {
    let y = "schema: 1\nproject: alpha\nworkspace:\n  runtime: incus-nesting\n  cpu: 4\n  memory: 8GiB\n  home: 50GiB\nagents: [claude-code, codex]\ncapabilities: [storage.s3, llm]\n";
    let p: ProjectSpec = serde_yaml_ng::from_str(y).unwrap();
    assert_eq!(p.project, "alpha");
    assert_eq!(p.workspace.runtime, Runtime::IncusNesting);
    assert_eq!(p.workspace.memory, 8);
    assert_eq!(p.workspace.home, 50);
    assert_eq!(p.capabilities, vec!["storage.s3", "llm"]);
    assert!(p.description.is_none(), "the note is optional");
    // numbers without a suffix are accepted too, and serialize back with
    // GiB
    let p2: ProjectSpec = serde_yaml_ng::from_str("project: b\nworkspace: { memory: 4, home: 10 }\n").unwrap();
    assert_eq!(p2.workspace.memory, 4);
    assert_eq!(p2.workspace.runtime, Runtime::IncusNesting, "the default runtime is incus-nesting (3.4)");
    let out = serde_yaml_ng::to_string(&p2).unwrap();
    assert!(out.contains("memory: 4GiB"), "{out}");
    assert!(!out.contains("description"), "without a note the field is not written into project.yaml: {out}");
    let p3: ProjectSpec = serde_yaml_ng::from_str("project: c\ndescription: |\n  the support bot\n  in work: the payment\n").unwrap();
    assert_eq!(p3.description.as_deref(), Some("the support bot\nin work: the payment\n"));
    assert!(serde_yaml_ng::to_string(&p3).unwrap().contains("description:"));
}

#[test]
fn project_description_normalized() {
    use crate::service::normalize_description as n;
    assert_eq!(n(None).unwrap(), None);
    assert_eq!(n(Some("   ".into())).unwrap(), None, "an empty note = no note");
    assert_eq!(n(Some("  a shop on Expo \n".into())).unwrap().as_deref(), Some("a shop on Expo"));
    assert!(n(Some("é".repeat(2000))).is_ok(), "exactly 2000 characters (not bytes) pass");
    assert!(n(Some("é".repeat(2001))).unwrap_err().to_string().contains("2000"));
}

#[test]
fn project_yaml_rejects_bad_runtime() {
    assert!(serde_yaml_ng::from_str::<ProjectSpec>("project: x\nworkspace: { runtime: docker }\n").is_err());
}

#[test]
fn project_state_addressing() {
    let st = ProjectState { name: "alpha".into(), subnet_index: 7, coder_workspace_id: None, spec: serde_yaml_ng::from_str("project: alpha").unwrap(), created_at: store::now() };
    assert_eq!(st.incus_network(), "net-alpha");
    assert_eq!(st.macvlan_network(), "mv-net-alpha");
    assert_eq!(st.gate_name(), "gate-alpha");
    assert_eq!(st.subnet("10.77"), "10.77.7.0/24");
    assert_eq!(st.gateway("10.77"), "10.77.7.1");
    assert_eq!(st.gate_ip("10.77"), "10.77.7.250");
    assert_eq!(st.gate_ip_range("10.77"), "10.77.7.240/28");
}

/// The address Incus reports for a workspace is the container's own word: only one in the project's DHCP range is
/// used — not another project's, not the gateway, not the gate range, not something that is no address.
#[test]
fn a_workspace_address_must_lie_in_its_project_network() {
    use crate::service::workspace_addr_ok as ok;
    for ip in ["10.77.7.2", "10.77.7.10", "10.77.7.239", " 10.77.7.10 "] { assert!(ok(ip, "10.77", 7), "{ip}"); }
    for ip in ["10.77.7.1", "10.77.7.0", "10.77.7.240", "10.77.7.250", "10.77.7.254", "10.77.7.255", "10.77.8.10", "10.78.7.10", "127.0.0.1", "172.17.0.1", "100.64.0.1", "10.77.7", "10.77.7.10.1", "10.77.7.300", "", "::1", "10.77.7.10:7100"] {
        assert!(!ok(ip, "10.77", 7), "{ip}");
    }
    assert!(!ok("10.77.7.10", "not-a-base", 7));
}

/// An app's health check: a success or a redirect (a login page — no longer followed) means a live server.
#[test]
fn a_health_check_counts_a_redirect_as_an_answer() {
    use reqwest::StatusCode as S;
    for s in [S::OK, S::NO_CONTENT, S::FOUND, S::TEMPORARY_REDIRECT] { assert!(crate::service::health_up(s), "{s}"); }
    for s in [S::NOT_FOUND, S::UNAUTHORIZED, S::BAD_GATEWAY, S::SERVICE_UNAVAILABLE] { assert!(!crate::service::health_up(s), "{s}"); }
}

#[test]
fn a_gate_is_recreated_only_when_its_image_is_not_the_current_one() {
    use crate::service::stale_image;
    assert!(stale_image(Some("sha256:old"), "sha256:new"));
    assert!(!stale_image(Some("sha256:new"), "sha256:new"));
    // a gate that does not exist is the watchdog's business, not the image refresh's
    assert!(!stale_image(None, "sha256:new"));
}

#[test]
fn validate_names() {
    use crate::service::validate_name;
    assert!(validate_name("alpha").is_ok());
    assert!(validate_name("my-app-2").is_ok());
    assert!(validate_name("Alpha").is_err());
    assert!(validate_name("-x").is_err());
    assert!(validate_name("").is_err());
    assert!(validate_name("a/b").is_err());
    assert!(validate_name(&"a".repeat(49)).is_err());
}

// ---------- manifest ----------

#[test]
fn manifest_parses_store_whoami() {
    let y = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../store/whoami/manifest.yaml")).unwrap();
    let m: AppManifest = serde_yaml_ng::from_str(&y).unwrap();
    assert_eq!(m.name, "whoami");
    assert_eq!(m.provides, vec!["demo.http"]);
    assert_eq!(m.route.mode, RouteMode::Port);
    assert_eq!(m.endpoint.port, 80);
}

#[test]
fn manifest_env_generate_and_literal() {
    let y = "name: garage\ncompose: ./c.yaml\nroute: { mode: path, prefix: /apps/garage/ }\nendpoint: { service: garage, port: 3900 }\nenv:\n  GARAGE_ADMIN_TOKEN: { generate: token }\n  RPC_SECRET: { generate: password }\n  GARAGE_REGION: garage\n";
    let m: AppManifest = serde_yaml_ng::from_str(y).unwrap();
    assert!(matches!(m.env["GARAGE_ADMIN_TOKEN"], EnvSpec::Generate { generate: GenerateKind::Token }));
    assert!(matches!(m.env["GARAGE_REGION"], EnvSpec::Literal(ref s) if s == "garage"));
    assert_eq!(m.kind, AppKind::App);
}

#[test]
fn generate_secrets_have_expected_shape() {
    let t = store::generate(GenerateKind::Token);
    assert_eq!(t.len(), 32);
    assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
    let p = store::generate(GenerateKind::Password);
    assert_eq!(p.len(), 24);
    assert_ne!(store::generate(GenerateKind::Token), t);
}

// ---------- gate ----------

#[test]
fn gate_caddyfile_routes_and_deny_all() {
    let apps = vec![app_state(manifest("whoami", &["demo.http"], RouteMode::Port, None), Some(8450)), app_state(manifest("garage", &["storage.s3"], RouteMode::Path, None), None)];
    let grants = vec![
        Grant { project: "alpha".into(), capability: "demo.http".into(), app: "whoami".into(), granted_at: store::now() },
        Grant { project: "alpha".into(), capability: "storage.s3".into(), app: "garage".into(), granted_at: store::now() },
        Grant { project: "alpha".into(), capability: "llm".into(), app: "bifrost".into(), granted_at: store::now() }, // the app is not installed → no route
    ];
    let routes = gate::routes_for(&grants, &apps, &Default::default());
    assert_eq!(routes.len(), 2);
    let text = gate::render_caddyfile("alpha", &routes);
    assert!(text.contains("http://demo.http.gate, http://demo.http.gate:80 {\n  reverse_proxy whoami:80"));
    assert!(text.contains("http://storage.s3.gate"));
    assert!(text.contains("reverse_proxy garage:80"));
    assert!(text.contains("admin localhost:2019"), "a reload through admin on the loopback");
    assert!(text.trim_end().ends_with("respond \"no grant\" 403\n}"), "the last block refuses by default");
    assert!(text.find("no grant").unwrap() > text.find("demo.http.gate").unwrap());
}

/// An `llm` route forwards the model paths only (`gate::LLM_MODEL_PATHS`) — the management paths are refused first,
/// everything else after, inside one `route` so that the order is the written one — for both kinds of upstream; other
/// capabilities are proxied whole as before. `CLOUDD_GATE_PATHS=open` brings back the deny-list of the management paths
/// alone.
#[test]
fn gate_llm_route_forwards_only_model_paths() {
    let routes = vec![
        gate::GateRoute { capability: "llm", upstream: gate::Upstream::External { url: "https://p.example".into(), key: Some("k-invented".into()), addrs: vec![] } },
        gate::GateRoute { capability: "storage.s3", upstream: gate::Upstream::Internal("garage:3900".into()) },
    ];
    let text = gate::render_caddyfile_with("alpha", &routes, gate::LlmPaths::Models);
    let block = |text: &str, cap: &str| { let start = text.find(&format!("http://{cap}.gate,")).unwrap(); let end = start + text[start..].find("\n}\n").unwrap(); text[start..end].to_string() };
    let models = "  @management path /v0 /v0/* /v8 /v8/* /management* /v1/tunnel /v1/tunnel/* /v1/realtime/client_secrets /v1/realtime/sessions\n  @models path /v1/* /v1beta/* /v1alpha/* /v1internal* /api/chat /api/generate /api/embed /api/embeddings /api/tags /api/show /api/version /api/ps\n  route {\n    respond @management \"management is not served through the gate\" 403\n";
    let rest = "    respond \"only model paths are served through the gate\" 403\n  }";
    assert_eq!(block(&text, "llm"), format!("http://llm.gate, http://llm.gate:80 {{\n{models}    reverse_proxy @models https://p.example {{\n      header_up Host {{upstream_hostport}}\n      header_up Authorization \"Bearer k-invented\"\n      header_up x-api-key \"k-invented\"\n      header_up x-goog-api-key \"k-invented\"\n      stream_close_delay 1h\n    }}\n{rest}"));
    assert_eq!(block(&text, "storage.s3"), "http://storage.s3.gate, http://storage.s3.gate:80 {\n  reverse_proxy garage:3900 {\n    stream_close_delay 1h\n  }");
    // a local proxy (an Internal upstream) gets the same rule
    let local = [gate::GateRoute { capability: "llm", upstream: gate::Upstream::Internal("litellm:4000".into()) }];
    let text = gate::render_caddyfile_with("beta", &local, gate::LlmPaths::Models);
    assert_eq!(block(&text, "llm"), format!("http://llm.gate, http://llm.gate:80 {{\n{models}    reverse_proxy @models litellm:4000 {{\n      stream_close_delay 1h\n    }}\n{rest}"));
    // what the engines and the service append to a gate address (codex, pi and Oh My Pi to OPENAI_BASE_URL
    // `http://llm.gate/v1`; Claude Code to ANTHROPIC_BASE_URL; agy to GOOGLE_GEMINI_BASE_URL; agentd's model list) is
    // allowed — matched here the way Caddy's `path` matcher does (a trailing `*` — a prefix, else the whole path)
    let allowed = |p: &str| gate::LLM_MODEL_PATHS.iter().any(|m| match m.strip_suffix('*') { Some(prefix) => p.starts_with(prefix), None => p == *m });
    for p in ["/v1/responses", "/v1/models", "/v1/chat/completions", "/v1/messages", "/v1/messages/count_tokens", "/v1beta/models/gemini-3-pro:streamGenerateContent", "/v1beta/models", "/v1alpha/models", "/v1internal:streamGenerateContent", "/v1internal:loadCodeAssist", "/api/chat", "/api/tags", "/api/embed"] { assert!(allowed(p), "{p}"); }
    // the rest of a provider is not: LiteLLM's key minting, Ollama's model management, a proxy's management
    for p in ["/key/generate", "/user/new", "/api/delete", "/api/pull", "/api/push", "/api/create", "/api/copy", "/api/blobs/sha256:x", "/v0/management/config", "/management.html", "/", "/health", "/chat/completions", "/v2/x", "/api/chatx"] { assert!(!allowed(p), "{p}"); }
    // the escape hatch: the previous deny-list
    let deny = "  @management path /v0 /v0/* /v8 /v8/* /management* /v1/tunnel /v1/tunnel/* /v1/realtime/client_secrets /v1/realtime/sessions\n  respond @management \"management is not served through the gate\" 403\n";
    let open = gate::render_caddyfile_with("beta", &local, gate::LlmPaths::Open);
    assert_eq!(block(&open, "llm"), format!("http://llm.gate, http://llm.gate:80 {{\n{deny}  reverse_proxy litellm:4000 {{\n    stream_close_delay 1h\n  }}"));
    assert!(!open.contains("@models"));
    if std::env::var_os("CLOUDD_GATE_PATHS").is_none() { assert_eq!(gate::llm_paths(), gate::LlmPaths::Models, "the allow-list by default"); }
}

#[test]
fn gate_caddyfile_write_reports_change() {
    let d = tmp();
    assert!(gate::write_caddyfile(d.path(), "a").unwrap());
    assert!(!gate::write_caddyfile(d.path(), "a").unwrap(), "no changes — no reload");
    assert!(gate::write_caddyfile(d.path(), "b").unwrap());
}

// ---------- edge ----------

#[test]
fn edge_config_servers_and_tls() {
    let apps = vec![
        app_state(manifest("whoami", &[], RouteMode::Port, None), Some(8450)),
        app_state(manifest("grafana", &[], RouteMode::Path, None), None),
        app_state(manifest("noport", &[], RouteMode::Port, None), None), // without an assigned port — skipped
    ];
    let cfg = EdgeCaddy::render(&EdgeInput { host: "box.example", alt_hosts: &[], cloudd_upstream: "host.docker.internal:7100", agents_upstream: "host.docker.internal:7300", coder_upstream: "coder:7080", coder_port: 8444, agents_port: 8445, apps: &apps, previews: &[], tls_internal: true, admin_listen: "0.0.0.0:2019", deny_ranges: &[], allow_ips: &[], panel_closed: None });
    let servers = cfg["apps"]["http"]["servers"].as_object().unwrap();
    let mut names: Vec<_> = servers.keys().cloned().collect();
    names.sort();
    assert_eq!(names, vec!["agents", "app-whoami", "coder", "desktop"]);
    assert_eq!(servers["coder"]["listen"][0], ":8444");
    // Coder and apps can be framed from Desktop and from "Agents" on its own port
    assert_eq!(servers["coder"]["routes"][0]["handle"][0]["response"]["replace"]["Content-Security-Policy"][0]["replace"], "frame-ancestors 'self' https://box.example https://box.example:8445");
    // "Agents" as a separate app: its own server on :8445, `/` → `/agents/`, the rest — to the service with
    // compression
    assert_eq!(servers["agents"]["listen"][0], ":8445");
    // the first route is the guard against other sites; with no docker networks known there is no network guard
    assert_eq!(servers["agents"]["routes"].as_array().unwrap().len(), 3);
    assert_eq!(servers["agents"]["routes"][0]["handle"][0]["status_code"], 403);
    assert_eq!(servers["agents"]["routes"][1]["match"][0]["path"][0], "/");
    assert_eq!(servers["agents"]["routes"][1]["handle"][0]["status_code"], 302);
    assert_eq!(servers["agents"]["routes"][1]["handle"][0]["headers"]["Location"][0], "/agents/");
    assert_eq!(servers["agents"]["routes"][2]["handle"][0]["handler"], "encode");
    assert_eq!(servers["agents"]["routes"][2]["handle"][1]["upstreams"][0]["dial"], "host.docker.internal:7300");
    assert_eq!(servers["coder"]["routes"][0]["handle"][1]["upstreams"][0]["dial"], "coder:7080");
    assert_eq!(servers["app-whoami"]["listen"][0], ":8450");
    // a path app gets no route: /apps/grafana/ is the panel's like every other path of the host
    let routes = servers["desktop"]["routes"].as_array().unwrap();
    assert_eq!(routes.len(), 4);
    assert!(!serde_json::to_string(&servers).unwrap().contains("/apps/grafana"));
    // the "Agents" service goes first: /agents/* goes to its port, bypassing the core — behind its guard
    assert_eq!(routes[0]["handle"][0]["status_code"], 403);
    assert_eq!(routes[0]["match"][0]["path"][1], "/agents/*");
    assert_eq!(routes[1]["match"][0]["path"][1], "/agents/*");
    assert_eq!(routes[1]["handle"][1]["upstreams"][0]["dial"], "host.docker.internal:7300");
    assert_eq!(routes[2]["handle"][0]["status_code"], 403);
    assert_eq!(routes[2]["match"][0]["host"][0], "box.example");
    assert_eq!(routes[3]["handle"][1]["handler"], "encode"); // API/shell compression before proxying
    assert_eq!(routes[3]["handle"][2]["upstreams"][0]["dial"], "host.docker.internal:7100");
    // Desktop must not be framed; an app with open: iframe only from the Desktop
    // origin
    assert_eq!(routes[3]["handle"][0]["response"]["set"]["X-Frame-Options"][0], "DENY");
    assert_eq!(cfg["admin"]["listen"], "0.0.0.0:2019");
    assert_eq!(servers["app-whoami"]["routes"][0]["handle"][0]["response"]["set"]["Content-Security-Policy"][0], "frame-ancestors 'self' https://box.example https://box.example:8445");
    assert_eq!(cfg["apps"]["tls"]["automation"]["policies"][0]["issuers"][0]["module"], "internal");
    let cfg2 = EdgeCaddy::render(&EdgeInput { host: "box.example", alt_hosts: &[], cloudd_upstream: "x", agents_upstream: "a", coder_upstream: "y", coder_port: 8444, agents_port: 8445, apps: &[], previews: &[], tls_internal: false, admin_listen: "0.0.0.0:2019", deny_ranges: &[], allow_ips: &[], panel_closed: None });
    assert!(cfg2["apps"].get("tls").is_none(), "without the internal CA — Caddy's usual automation");
}

// ---------- store ----------

#[test]
fn agents_state_survives_restart_without_stale_entries() {
    let d = tmp();
    let s = Store::open(&d.path().join("db"), &d.path().join("age.key")).unwrap();
    let now = crate::agents::now_ms() / 1000;
    let mut blocked = std::collections::HashMap::new();
    blocked.insert("acc-live".to_string(), now + 600); blocked.insert("acc-expired".to_string(), now - 5);
    crate::agents::save_map(&s, crate::agents::KV_BLOCKED, &blocked);
    let mut seen = std::collections::HashMap::new();
    seen.insert("p:fresh".to_string(), now - 60); seen.insert("p:old".to_string(), now - crate::agents::LIMIT_SEEN_TTL_SECS - 1);
    // a hit stamped in the future by an adapter: never old, so it is not loaded either
    seen.insert("p:future".to_string(), now + 365 * 86_400);
    crate::agents::save_map(&s, crate::agents::KV_LIMIT_SEEN, &seen);
    let mut warned = std::collections::HashMap::new(); warned.insert("total".to_string(), 123_u64);
    crate::agents::save_map(&s, crate::agents::KV_BUDGET_WARNED, &warned);
    let st = crate::agents::AgentsState::load(&s);
    let b = st.blocked.read().unwrap();
    assert_eq!(b.get("acc-live"), Some(&(now + 600)), "a live block is restored");
    assert!(!b.contains_key("acc-expired"), "an expired block is not loaded");
    let l = st.limit_seen.read().unwrap();
    assert!(l.contains_key("p:fresh") && !l.contains_key("p:old"), "strikes older than a week are dropped: {l:?}");
    assert!(!l.contains_key("p:future"), "a strike from the future is not loaded: {l:?}");
    assert_eq!(crate::agents::load_map(&s, crate::agents::KV_BUDGET_WARNED).get("total"), Some(&123));
    assert!(crate::agents::load_map(&s, "agents.nothing").is_empty(), "a missing key is an empty map");
}

#[test]
fn store_llm_usage_ledger_dedupes_and_summarizes() {
    let d = tmp();
    let s = Store::open(&d.path().join("db"), &d.path().join("age.key")).unwrap();
    let row = |project: &str, session: &str, seq: u64, ts: u64, model: &str, cost: f64| UsageRow {
        project: project.into(), session: session.into(), seq, ts, agent: "claude".into(), model: Some(model.into()),
        input: 10, output: 5, cache_read: 100, cache_create: 0, cost_usd: cost, duration_ms: Some(1000), num_turns: Some(1), source: "agentd".into(),
    };
    assert!(s.insert_usage(&row("alpha", "s1", 1, 1_000_000, "claude-fable-5-1", 0.10)).unwrap());
    assert!(!s.insert_usage(&row("alpha", "s1", 1, 1_000_000, "claude-fable-5-1", 0.10)).unwrap(), "asking again does not double the line");
    assert!(s.insert_usage(&row("alpha", "s1", 2, 2_000_000, "claude-fable-5-1", 0.20)).unwrap());
    assert!(s.insert_usage(&row("beta", "s2", 1, 3_000_000, "gpt-6", 0.05)).unwrap());
    assert_eq!(s.usage_last_ts("alpha").unwrap(), 2_000_000);
    assert_eq!(s.usage_last_ts("nope").unwrap(), 0);
    let sum = s.usage_summary(0).unwrap();
    assert!((sum.total.cost_usd - 0.35).abs() < 1e-9);
    assert_eq!((sum.total.turns, sum.total.input, sum.total.cache_read), (3, 30, 300));
    assert_eq!(sum.by_project[0].key, "alpha", "the dearest project comes first");
    assert!((sum.by_project[0].totals.cost_usd - 0.30).abs() < 1e-9);
    assert_eq!(sum.by_model.iter().map(|b| b.key.as_str()).collect::<Vec<_>>(), vec!["claude-fable-5-1", "gpt-6"]);
    assert_eq!(sum.by_day.len(), 1, "all three records are of one day, 1970-01-01");
    let recent = s.usage_summary(2_500_000).unwrap();
    assert_eq!(recent.total.turns, 1, "since cuts off the old records");
}

#[test]
fn store_roundtrip_projects_apps_grants() {
    let d = tmp();
    let s = Store::open(&d.path().join("db"), &d.path().join("age.key")).unwrap();
    assert_eq!(s.next_subnet_index().unwrap(), 1);
    let spec: ProjectSpec = serde_yaml_ng::from_str("project: alpha\ncapabilities: [demo.http]\ndescription: the first project of the server").unwrap();
    s.upsert_project(&ProjectState { name: "alpha".into(), subnet_index: 1, coder_workspace_id: None, spec, created_at: store::now() }).unwrap();
    assert_eq!(s.next_subnet_index().unwrap(), 2);
    let a = app_state(manifest("whoami", &["demo.http"], RouteMode::Port, None), Some(8450));
    s.upsert_app(&a).unwrap();
    assert_eq!(s.used_ports().unwrap(), vec![8450]);
    s.put_grant(&Grant { project: "alpha".into(), capability: "demo.http".into(), app: "whoami".into(), granted_at: store::now() }).unwrap();
    assert_eq!(s.list_grants(Some("alpha")).unwrap().len(), 1);
    let p = s.get_project("alpha").unwrap().unwrap();
    assert_eq!(p.spec.capabilities, vec!["demo.http"]);
    assert_eq!(p.spec.description.as_deref(), Some("the first project of the server"), "the note survives the store");
    let mut p2 = p.clone();
    p2.coder_workspace_id = Some(uuid::Uuid::new_v4());
    s.upsert_project(&p2).unwrap();
    assert_eq!(s.get_project("alpha").unwrap().unwrap().coder_workspace_id, p2.coder_workspace_id);
    s.delete_app("whoami").unwrap();
    assert!(s.list_grants(None).unwrap().is_empty(), "deleting an app takes its grants away");
    s.delete_project("alpha").unwrap();
    assert!(s.list_projects().unwrap().is_empty());
}

#[test]
fn store_secrets_encrypted_at_rest_and_key_reused() {
    let d = tmp();
    let db = d.path().join("db");
    let key = d.path().join("age.key");
    {
        let s = Store::open(&db, &key).unwrap();
        s.put_secret("app:garage", "GARAGE_ADMIN_TOKEN", "s3cr3t-value").unwrap();
        assert_eq!(s.get_secret("app:garage", "GARAGE_ADMIN_TOKEN").unwrap().as_deref(), Some("s3cr3t-value"));
        assert_eq!(s.get_secret("app:garage", "NOPE").unwrap(), None);
        assert_eq!(s.list_secret_keys("app:garage").unwrap(), vec!["GARAGE_ADMIN_TOKEN"]);
    }
    // no plaintext in the DB file
    let raw = std::fs::read(&db).unwrap();
    assert!(!raw.windows(12).any(|w| w == b"s3cr3t-value"), "the secret lies in SQLite as plain text");
    // reopening — the same key, the secret is readable
    let s = Store::open(&db, &key).unwrap();
    assert_eq!(s.get_secret("app:garage", "GARAGE_ADMIN_TOKEN").unwrap().as_deref(), Some("s3cr3t-value"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn store_events_recent_first() {
    let d = tmp();
    let s = Store::open(&d.path().join("db"), &d.path().join("k")).unwrap();
    s.event("project", "alpha", "one").unwrap();
    s.event("grant", "alpha", "two").unwrap();
    let ev = s.recent_events(10).unwrap();
    assert_eq!(ev.len(), 2);
    assert_eq!(ev[0].message, "two");
}

// ---------- coder status ----------

#[test]
fn coder_status_mapping() {
    let ws = |status: &str| crate::coder::Workspace {
        id: uuid::Uuid::nil(),
        name: "a".into(),
        owner_name: "admin".into(),
        latest_build: crate::coder::Build { id: uuid::Uuid::nil(), transition: "start".into(), status: status.into(), job: Default::default(), resources: vec![] },
        outdated: false,
        template_active_version_id: None,
    };
    assert_eq!(ws("running").simple_status(), "running");
    assert_eq!(ws("stopped").simple_status(), "stopped");
    assert_eq!(ws("canceled").simple_status(), "failed");
    assert_eq!(ws("starting").simple_status(), "starting");
}

// ---------- hooks ----------

#[test]
fn hook_output_parsing_and_env_prefix() {
    use crate::service::{env_prefix, parse_env};
    let out = "# a comment\nS3_ENDPOINT=http://storage.s3.gate\nS3_SECRET_KEY=\"abc=def\"\nnot a pair\nBAD-KEY=1\n\n";
    let env = parse_env(out);
    assert_eq!(env, vec![("S3_ENDPOINT".to_string(), "http://storage.s3.gate".to_string()), ("S3_SECRET_KEY".to_string(), "abc=def".to_string())]);
    assert_eq!(env_prefix("storage.s3"), "STORAGE_S3");
    assert_eq!(env_prefix("llm"), "LLM");
}

#[test]
fn garage_manifest_has_hooks_and_generated_secrets() {
    let y = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../store/garage/manifest.yaml")).unwrap();
    let m: AppManifest = serde_yaml_ng::from_str(&y).unwrap();
    assert_eq!(m.provides, vec!["storage.s3"]);
    assert_eq!(m.kind, AppKind::System);
    assert_eq!(m.hooks.on_grant.as_deref(), Some("./hooks/grant.sh"));
    assert!(matches!(m.env["GARAGE_ADMIN_TOKEN"], EnvSpec::Generate { generate: GenerateKind::Token }));
    assert_eq!(m.endpoint.port, 3900);
}

#[test]
fn all_store_manifests_parse_and_are_consistent() {
    let dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../store"));
    let mut n = 0;
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let mp = p.join("manifest.yaml");
        if !mp.exists() { continue; }
        let m: AppManifest = serde_yaml_ng::from_str(&std::fs::read_to_string(&mp).unwrap()).unwrap_or_else(|err| panic!("{}: {err}", mp.display()));
        assert_eq!(Some(m.name.as_str()), p.file_name().and_then(|f| f.to_str()), "{}", mp.display());
        if m.kind == AppKind::External {
            // external provider: no compose and endpoint, but with an external section and its settings
            // in env
            let ext = m.external.as_ref().unwrap_or_else(|| panic!("{}: type external without external", m.name));
            assert!(m.compose.is_empty() && m.env.contains_key(&ext.url_env), "{}: external.url_env has to be declared in env", m.name);
        } else {
            assert!(p.join(&m.compose).exists(), "{}: the compose file {} is missing", m.name, m.compose);
            assert!(m.endpoint.port > 0, "{}: endpoint.port", m.name);
        }
        if let Some(icon) = &m.icon { if icon.starts_with("./") { assert!(p.join(icon).exists(), "{}: the icon {icon}", m.name); } }
        // no app of the catalog is served under the panel's address: nobody loses an app to the refusal
        crate::service::refuse_path_route(&m).unwrap_or_else(|e| panic!("{e}"));
        for h in [&m.hooks.on_grant, &m.hooks.on_revoke].into_iter().flatten() { assert!(p.join(h).exists(), "{}: the hook {h}", m.name); }
        // login: with mode=generated the password is a variable from env; the login — a variable from
        // env or a literal
        if m.login.mode == LoginMode::Generated {
            let pw = m.login.password.as_deref().unwrap_or_else(|| panic!("{}: login.mode=generated without password", m.name));
            assert!(m.env.contains_key(pw), "{}: login.password {pw} is not declared in env", m.name);
        }
        n += 1;
    }
    assert!(n >= 200, "store should hold the imported catalog, found {n}");
}

#[test]
fn data_subdirs_from_compose() {
    let c = "volumes:\n  - ${APP_DATA_DIR}/data/gitea:/data\n  - ${APP_DATA_DIR}/torrc:/etc/tor/torrc:ro\n  - ${APP_DATA_DIR}/config.yaml:/c.yaml\nvolumes:\n  x:\n    driver_opts: { device: \"${APP_DATA_DIR}/hermes-home\" }\n";
    assert_eq!(crate::service::data_subdirs(c), vec!["data/gitea", "hermes-home", "torrc"]);
}

#[test]
fn derive_login_coolify_pairs_and_infra_excluded() {
    use serde_json::{json, Map};
    let mut env = Map::new();
    env.insert("SERVICE_USER_LINKDING".into(), json!({ "generate": "password" }));
    env.insert("SERVICE_PASSWORD_LINKDING".into(), json!({ "generate": "password" }));
    env.insert("SERVICE_PASSWORD_POSTGRES".into(), json!({ "generate": "password" }));
    env.insert("SERVICE_URL_LINKDING_9090".into(), json!("https://${APP_DOMAIN}"));
    let l = crate::importer::derive_login(&env, None, None, "linkding", "LD_SUPERUSER_NAME=${SERVICE_USER_LINKDING}\nLD_SUPERUSER_PASSWORD=${SERVICE_PASSWORD_LINKDING}\nPOSTGRES_PASSWORD: ${SERVICE_PASSWORD_POSTGRES}");
    assert_eq!(l["mode"], "generated");
    assert_eq!(l["user"], "SERVICE_USER_LINKDING");
    assert_eq!(l["password"], "SERVICE_PASSWORD_LINKDING");
    // infrastructure secrets only — the sign-in is set up in the app
    let mut env = Map::new();
    env.insert("SERVICE_PASSWORD_JWTSECRET".into(), json!({ "generate": "password" }));
    env.insert("SERVICE_PASSWORD_POSTGRES".into(), json!({ "generate": "password" }));
    env.insert("SERVICE_PASSWORD_64_MASTERKEY".into(), json!({ "generate": "hex64" }));
    let l = crate::importer::derive_login(&env, None, None, "app", "");
    assert_eq!(l["mode"], "app");
    assert!(l["password"].is_null());
    // a password without a pair: the login from a literal catalog variable
    // (GOTIFY_USERNAME=admin)
    let mut env = Map::new();
    env.insert("SERVICE_PASSWORD_GOTIFY".into(), json!({ "generate": "password" }));
    env.insert("GOTIFY_USERNAME".into(), json!("admin"));
    env.insert("GITLAB_SMTP_USER_NAME".into(), json!("x"));
    let l = crate::importer::derive_login(&env, None, None, "gotify", "GOTIFY_DEFAULTUSER_NAME=${GOTIFY_USERNAME:-admin}\nGOTIFY_DEFAULTUSER_PASS=${SERVICE_PASSWORD_GOTIFY}");
    assert_eq!(l["password"], "SERVICE_PASSWORD_GOTIFY");
    assert_eq!(l["user"], "GOTIFY_USERNAME");
}

#[test]
fn derive_login_umbrel_defaults_and_runtipi_fields() {
    use serde_json::{json, Map};
    let mut env = Map::new();
    env.insert("APP_PASSWORD".into(), json!({ "generate": "password" }));
    let l = crate::importer::derive_login(&env, Some("admin".into()), None, "web", "FLATNOTES_PASSWORD: ${APP_PASSWORD}");
    assert_eq!(l["mode"], "generated");
    assert_eq!(l["user"], "admin");
    assert_eq!(l["password"], "APP_PASSWORD");
    let l = crate::importer::derive_login(&Map::new(), Some("umbrel@umbrel.local".into()), Some("changeme".into()), "web", "");
    assert_eq!(l["mode"], "default");
    assert_eq!(l["password"], "changeme");
    assert!(l["note"].as_str().unwrap().contains("default password"));
    let mut env = Map::new();
    env.insert("DAILYTXT_ADMIN_PASSWORD".into(), json!({ "generate": "password" }));
    env.insert("DB_PASSWORD".into(), json!({ "generate": "token" }));
    env.insert("SMTP_PASSWORD".into(), json!(""));
    let l = crate::importer::derive_login(&env, None, None, "dailytxt", "");
    assert_eq!(l["password"], "DAILYTXT_ADMIN_PASSWORD");
    // an empty literal — a password the user will set in the settings: the core will know it, mode
    // generated
    let mut env = Map::new();
    env.insert("ADMIN_PASSWORD".into(), json!(""));
    let l = crate::importer::derive_login(&env, None, None, "x", "");
    assert_eq!(l["mode"], "generated");
    assert_eq!(l["password"], "ADMIN_PASSWORD");
    // usage in compose matters more than the name: SERVICE_PASSWORD_N8N goes into *_AUTH_TOKEN → not a sign-in password; GRAFANA → GF_SECURITY_ADMIN_PASSWORD → a password, the login —
    // the literal of the neighbouring variable
    let mut env = Map::new();
    env.insert("SERVICE_PASSWORD_N8N".into(), json!({ "generate": "password" }));
    assert_eq!(crate::importer::derive_login(&env, None, None, "n8n", "N8N_RUNNERS_AUTH_TOKEN=${SERVICE_PASSWORD_N8N}")["mode"], "app");
    let mut env = Map::new();
    env.insert("SERVICE_PASSWORD_GRAFANA".into(), json!({ "generate": "password" }));
    let l = crate::importer::derive_login(&env, None, None, "grafana", "      - GF_SECURITY_ADMIN_USER=admin\n      - GF_SECURITY_ADMIN_PASSWORD=${SERVICE_PASSWORD_GRAFANA}\n");
    assert_eq!(l["password"], "SERVICE_PASSWORD_GRAFANA");
    assert_eq!(l["user"], "admin");
    let mut env = Map::new();
    env.insert("SERVICE_PASSWORD_POSTGRES".into(), json!({ "generate": "password" }));
    env.insert("SERVICE_USER_POSTGRES".into(), json!({ "generate": "password" }));
    assert_eq!(crate::importer::derive_login(&env, None, None, "immich", "POSTGRES_PASSWORD: ${SERVICE_PASSWORD_POSTGRES}\nDB_PASSWORD=$SERVICE_PASSWORD_POSTGRES")["mode"], "app");
    // a manifest with a login.yaml-compatible section
    // parses
    let m: AppManifest = serde_yaml_ng::from_str("name: x\ncompose: ./c.yaml\nroute: { mode: port }\nendpoint: { service: web, port: 80 }\nlogin: { mode: none }\n").unwrap();
    assert_eq!(m.login.mode, LoginMode::None);
}

#[test]
fn recommended_list_names_exist_in_store() {
    let dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../store"));
    let l: crate::service::RecommendedList = serde_yaml_ng::from_str(&std::fs::read_to_string(dir.join("recommended.yaml")).unwrap()).unwrap();
    assert!(l.items.len() >= 5);
    for it in &l.items {
        assert!(dir.join(&it.app).join("manifest.yaml").exists(), "recommended.yaml: no app {}", it.app);
        assert!(!it.reason.trim().is_empty(), "recommended.yaml: {} without a reason", it.app);
    }
    assert_eq!(l.items[0].app, "pipecat-voice");
}

#[test]
fn garage_manifest_provides_storage_s3_with_hooks() {
    let y = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../store/garage/manifest.yaml")).unwrap();
    let m: AppManifest = serde_yaml_ng::from_str(&y).unwrap();
    assert_eq!(m.provides, vec!["storage.s3"]);
    assert!(m.hooks.on_grant.is_some() && m.hooks.on_revoke.is_some());
    assert_eq!(m.login.mode, LoginMode::None);
    assert!(matches!(m.env.get("GARAGE_ADMIN_TOKEN"), Some(EnvSpec::Generate { .. })));
}

#[test]
fn edge_alt_hosts_share_routes_and_certificate() {
    let cfg = EdgeCaddy::render(&EdgeInput { host: "box.example", alt_hosts: &["100.64.0.9".to_string()], cloudd_upstream: "x", agents_upstream: "a", coder_upstream: "y", coder_port: 8444, agents_port: 8445, apps: &[], previews: &[], tls_internal: true, admin_listen: "0.0.0.0:2019", deny_ranges: &[], allow_ips: &[], panel_closed: None });
    let text = serde_json::to_string(&cfg).unwrap();
    assert!(text.contains(r#"["box.example","100.64.0.9"]"#), "the host matchers and the subjects have to have the IP: {text}");
    assert!(text.contains("frame-ancestors 'self' https://box.example https://box.example:8445 https://100.64.0.9 https://100.64.0.9:8445"));
}

#[test]
fn inject_links_networks_env_and_shared_alias() {
    let compose = "services:\n  app:\n    image: x\n    networks: [appnet]\n    environment:\n      - A=1\n      - OPENAI_API_KEY=${OPENAI_API_KEY}\n  db:\n    image: pg\n    networks:\n      appnet:\n        aliases: [database]\n    environment:\n      PGDATA: /x\n  host:\n    image: h\n    network_mode: host\nnetworks:\n  appnet:\n    external: true\n    name: ${APP_NET}\n";
    let mut v: serde_json::Value = serde_yaml_ng::from_str(compose).unwrap();
    crate::service::inject_links(&mut v, "hermes", "app", &[("litellm".into(), "litellm-net".into())], true, &["LITELLM_URL".into(), "OPENAI_API_KEY".into(), "OPENAI_BASE_URL".into()]);
    // networks: the provider and the shared
    // one — external
    assert_eq!(v["networks"]["link_litellm"]["name"], "litellm-net");
    assert_eq!(v["networks"]["cloudos_shared"]["name"], crate::service::SHARED_NET);
    // the network list is turned into a map, the alias <app>.apps — only on the main
    // service
    assert!(v["services"]["app"]["networks"]["appnet"].is_object());
    assert!(v["services"]["app"]["networks"]["link_litellm"].is_object());
    assert_eq!(v["services"]["app"]["networks"]["cloudos_shared"]["aliases"][0], "hermes.apps");
    assert!(v["services"]["db"]["networks"]["cloudos_shared"]["aliases"].is_null());
    assert_eq!(v["services"]["db"]["networks"]["appnet"]["aliases"][0], "database");
    // environment: a list — only the missing ones are added, as ${VAR}; a map — likewise
    let env: Vec<&str> = v["services"]["app"]["environment"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(env.contains(&"LITELLM_URL=${LITELLM_URL}") && env.contains(&"OPENAI_BASE_URL=${OPENAI_BASE_URL}"));
    assert_eq!(env.iter().filter(|e| e.starts_with("OPENAI_API_KEY=")).count(), 1);
    assert_eq!(v["services"]["db"]["environment"]["OPENAI_BASE_URL"], "${OPENAI_BASE_URL}");
    // a service in the host network is
    // untouched
    assert!(v["services"]["host"].get("networks").is_none());
    assert!(v["services"]["host"].get("environment").is_none());
}

#[test]
fn store_delete_app_keeps_secrets_for_reinstall() {
    let dir = tmp();
    let st = crate::store::Store::open(&dir.path().join("db.sqlite"), &dir.path().join("age.key")).unwrap();
    st.upsert_app(&app_state(manifest("x", &[], RouteMode::Port, None), Some(8500))).unwrap();
    st.put_secret("app:x", "PASSWORD", "p1").unwrap();
    st.delete_app("x").unwrap();
    assert!(st.get_app("x").unwrap().is_none());
    assert_eq!(st.get_secret("app:x", "PASSWORD").unwrap().as_deref(), Some("p1"), "an ordinary deletion has to keep the passwords");
    st.delete_secrets("app:x").unwrap();
    assert!(st.get_secret("app:x", "PASSWORD").unwrap().is_none());
}

#[test]
fn generate_rotation_yields_new_value_of_same_shape() {
    for k in [GenerateKind::Token, GenerateKind::Password, GenerateKind::Hex64] {
        let a = crate::store::generate(k);
        let b = crate::store::generate(k);
        assert_ne!(a, b);
        assert_eq!(a.len(), b.len());
    }
}

#[test]
fn edge_no_h3_and_compresses_api() {
    let cfg = EdgeCaddy::render(&EdgeInput { host: "box.example", alt_hosts: &[], cloudd_upstream: "x", agents_upstream: "a", coder_upstream: "y", coder_port: 8444, agents_port: 8445, apps: &[], previews: &[], tls_internal: true, admin_listen: "0.0.0.0:2019", deny_ranges: &[], allow_ips: &[], panel_closed: None });
    let text = serde_json::to_string(&cfg).unwrap();
    assert!(text.contains(r#""protocols":["h1","h2"]"#));
    assert!(text.contains(r#""handler":"encode""#));
}

#[test]
fn edge_app_servers_have_friendly_error_page() {
    let apps = vec![app_state(manifest("whoami", &[], RouteMode::Port, Some(8450)), Some(8450))];
    let cfg = EdgeCaddy::render(&EdgeInput { host: "box.example", alt_hosts: &[], cloudd_upstream: "x", agents_upstream: "a", coder_upstream: "y", coder_port: 8444, agents_port: 8445, apps: &apps, previews: &[], tls_internal: true, admin_listen: "0.0.0.0:2019", deny_ranges: &[], allow_ips: &[], panel_closed: None });
    let errs = &cfg["apps"]["http"]["servers"]["app-whoami"]["errors"]["routes"][0]["handle"];
    assert_eq!(errs[1]["handler"], "static_response");
    assert!(errs[1]["body"].as_str().unwrap().contains("#app=whoami"));
}

#[test]
fn appdata_mounts_expand_and_owner_from_compose() {
    use crate::appdata::*;
    use std::collections::HashMap;
    let c: serde_json::Value = serde_yaml_ng::from_str(
        "services:\n  app:\n    image: x\n    user: \"${PUID:-927}:927\"\n    volumes:\n      - ${APP_DATA_DIR}/data:/data\n      - ${APP_DATA_DIR}/data/sub:/home/sub\n      - type: bind\n        source: ${APP_DATA_DIR}/cfg\n        target: /cfg\n      - ${APP_DATA_DIR}/cfg/app.json:/app.json:ro\n      - named:/var/lib/x\n  db:\n    image: y\n    user: 1000\n    environment:\n      - PUID=999\n      - PGID=${PGID:-998}\n    volumes: [\"${APP_DATA_DIR}:/var/lib/db\"]\n  web:\n    image: z\n    environment:\n      PUID: 1500\n    volumes: [\"${APP_DATA_DIR}/web:/w\"]\nvolumes:\n  named: {driver: local, driver_opts: {type: none, o: bind, device: \"${APP_DATA_DIR}/named\"}}\n").unwrap();
    let m = data_mounts(&c);
    assert_eq!(m.iter().map(|x| x.subdir.as_str()).collect::<Vec<_>>(), vec!["", "cfg", "web", "data", "data/sub"], "bind mounts without files and named volumes, parents before children");
    assert_eq!(m[3].service, "app"); assert_eq!(m[3].target, "/data");
    let env: HashMap<String, String> = HashMap::new();
    let o = owner_from_compose(&c["services"]["app"], &env).unwrap();
    assert_eq!((o.uid, o.gid, o.strong), (927, 927, true), "{}", o.why);
    let o = owner_from_compose(&c["services"]["db"], &env).unwrap();
    assert_eq!((o.uid, o.gid), (1000, 1000), "a number in user: goes before PUID");
    let o = owner_from_compose(&c["services"]["web"], &env).unwrap();
    assert_eq!((o.uid, o.gid), (1500, 1500));
    assert!(owner_from_compose(&serde_json::json!({"image": "q"}), &env).is_none());
    let e: HashMap<String, String> = HashMap::from([("B".to_string(), "7".to_string())]);
    assert_eq!(expand("${A:-5}:${B}", &e), Some("5:7".into()));
    assert_eq!(expand("${A}", &e), None);
    assert_eq!(expand("$B-x", &e), Some("7-x".into()));
    assert_eq!(parse_ids("\"1000:1000\""), Some((1000, Some(1000))));
    assert_eq!(parse_ids("node"), None);
    assert_eq!(resolve_name("nginx:nginx", "root:x:0:0:root:/root:/bin/sh\nnginx:x:101:101:nginx:/nonexistent:/bin/false\n"), Some((101, 101)));
    assert_eq!(resolve_name("1500:0", ""), Some((1500, 0)));
    assert_eq!(service_of("openclaw-umbrel", "openclaw-umbrel-openclaw-1"), "openclaw");
    assert!(perm_error("Error: EACCES: permission denied, mkdir '/data/.openclaw'"));
    assert!(!perm_error("Setup server listening on port 18789"));
}

#[test]
fn edge_tailscale_mode_leaves_ts_net_host_to_caddy_and_keeps_internal_ca_for_alt_hosts() {
    let apps = vec![app_state(manifest("whoami", &[], RouteMode::Port, Some(8450)), Some(8450))];
    let alts = vec!["100.101.102.103".to_string()];
    let cfg = EdgeCaddy::render(&EdgeInput { host: "box.tail1234.ts.net", alt_hosts: &alts, cloudd_upstream: "x", agents_upstream: "a", coder_upstream: "y", coder_port: 8444, agents_port: 8445, apps: &apps, previews: &[], tls_internal: false, admin_listen: "0.0.0.0:2019", deny_ranges: &[], allow_ips: &[], panel_closed: None });
    let policies = cfg["apps"]["tls"]["automation"]["policies"].as_array().unwrap();
    assert_eq!(policies.len(), 1);
    assert_eq!(policies[0]["subjects"], serde_json::json!(["100.101.102.103"]));
    assert_eq!(policies[0]["issuers"][0]["module"], "internal");
    let no_alts = EdgeCaddy::render(&EdgeInput { host: "box.tail1234.ts.net", alt_hosts: &[], cloudd_upstream: "x", agents_upstream: "a", coder_upstream: "y", coder_port: 8444, agents_port: 8445, apps: &apps, previews: &[], tls_internal: false, admin_listen: "0.0.0.0:2019", deny_ranges: &[], allow_ips: &[], panel_closed: None });
    assert!(no_alts["apps"].get("tls").is_none(), "without spare names no TLS policies are needed — Caddy serves .ts.net itself");
}

#[test]
fn backup_snapshot_names_and_prune_plan() {
    use crate::backup::*;
    assert_eq!(kind_of("cloudos-hourly-20260906-0300").as_deref(), Some("hourly"));
    assert_eq!(kind_of("cloudos-pre-remove-n8n-coolify-20260906-0300").as_deref(), Some("pre"));
    assert_eq!(kind_of("readonly"), None);
    let t = time::OffsetDateTime::from_unix_timestamp(1_788_670_800).unwrap(); // 2026-09-06 05:00 UTC
    assert_eq!(stamp(t), "20260906-050000");
    let mk = |ds: &str, kind: &str, i: i64| SnapshotInfo { dataset: ds.into(), name: format!("cloudos-{kind}-{i}"), kind: kind.into(), created: i, used: 0 };
    let mut snaps: Vec<SnapshotInfo> = (0..30).map(|i| mk("tank/apps", "hourly", i)).collect();
    snaps.extend((0..12).map(|i| mk("tank/apps", "pre", i)));
    snaps.extend((0..3).map(|i| mk("tank/apps", "manual", i)));
    snaps.extend((0..5).map(|i| mk("tank/workspaces/containers/ws-a", "hourly", i))); // a child dataset is not planned separately
    let cfg = BackupConfig { hourly: 24, ..Default::default() };
    let plan = prune_plan(&snaps, &cfg);
    let hourly: Vec<&(String, String)> = plan.iter().filter(|(_, n)| n.contains("-hourly-")).collect();
    assert_eq!(hourly.len(), 6, "30 hourly − 24 = the 6 oldest");
    assert!(hourly.iter().all(|(ds, n)| ds == "tank/apps" && (0..6).any(|i| *n == format!("cloudos-hourly-{i}"))));
    assert_eq!(plan.iter().filter(|(_, n)| n.contains("-pre-")).count(), 2, "12 pre − 10");
    assert!(plan.iter().all(|(_, n)| !n.contains("-manual-")), "manual ones are not deleted");
}

#[test]
fn a_full_pool_keeps_snapshots_turning_over_instead_of_freezing_them() {
    use crate::backup::*;
    assert_eq!((pool_level(84), pool_level(85), pool_level(94), pool_level(95)), (PoolLevel::Ok, PoolLevel::Full, PoolLevel::Full, PoolLevel::Critical));
    let mk = |ds: &str, kind: &str, i: i64| SnapshotInfo { dataset: ds.into(), name: format!("cloudos-{kind}-{i}"), kind: kind.into(), created: i, used: 0 };
    let cfg = BackupConfig { hourly: 6, daily: 3, weekly: 1, ..Default::default() };
    // as it was on a live server: six hourly, three daily, one weekly — every kind at its cap, the pool at
    // 90 %
    let mut before: Vec<SnapshotInfo> = (0..6).map(|i| mk("tank/apps", "hourly", i)).collect();
    before.extend((0..3).map(|i| mk("tank/apps", "daily", i)));
    before.push(mk("tank/apps", "weekly", 0));
    before.extend((0..2).map(|i| mk("tank/apps", "manual", i)));
    before.extend((0..3).map(|i| mk("tank/apps", "pre", i)));
    // the cycle takes its hourly snapshot and the oldest one goes: the set turns over, nothing is skipped
    let mut now = before.clone(); now.push(mk("tank/apps", "hourly", 6));
    let plan = prune_plan_at(PoolLevel::Full, "hourly", &before, &now, &cfg);
    assert_eq!(plan, vec![("tank/apps".to_string(), "cloudos-hourly-0".to_string())], "one out for the one taken; daily, weekly, manual and pre untouched");
    // a history that is still growing (three of the six the policy allows) stops growing at the limit…
    let young: Vec<SnapshotInfo> = (0..3).map(|i| mk("tank/core", "hourly", i)).collect();
    let mut now = young.clone(); now.push(mk("tank/core", "hourly", 3));
    assert_eq!(prune_plan_at(PoolLevel::Full, "hourly", &young, &now, &cfg), vec![("tank/core".to_string(), "cloudos-hourly-0".to_string())]);
    // …and grows as the policy says below it
    assert!(prune_plan_at(PoolLevel::Ok, "hourly", &young, &now, &cfg).is_empty());
    // the first snapshot of a kind is kept even at the limit: a dataset is never left without the one just taken
    assert!(prune_plan_at(PoolLevel::Full, "weekly", &[], &[mk("tank/postgres", "weekly", 0)], &cfg).is_empty());
    assert_eq!((keep_at(PoolLevel::Full, 6, 0, true), keep_at(PoolLevel::Full, 6, 9, true), keep_at(PoolLevel::Full, 6, 2, false)), (1, 6, 6));
    // the critical level: nothing new, one of each scheduled kind stays, the owner's manual and pre-operation ones all stay
    let plan = prune_plan_at(PoolLevel::Critical, "hourly", &before, &before, &cfg);
    let left: Vec<&SnapshotInfo> = before.iter().filter(|s| !plan.iter().any(|(d, n)| *d == s.dataset && *n == s.name)).collect();
    let count = |k: &str| left.iter().filter(|s| s.kind == k).count();
    assert_eq!((count("hourly"), count("daily"), count("weekly"), count("manual"), count("pre")), (1, 1, 1, 2, 3));
    assert!(left.iter().any(|s| s.name == "cloudos-hourly-5") && left.iter().any(|s| s.name == "cloudos-daily-2"), "the newest of a kind is the one that stays");
    // a policy that keeps none of a kind keeps none at any level
    assert_eq!(keep_at(PoolLevel::Critical, 0, 4, false), 0);
}

// ---------------------------------------------------------------------------------------------------------------------
// first run and updates (setup.rs, updates.rs)
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn tailscale_status_running_parsed() {
    let j = r#"{"Version":"1.102.3-t9329c3677-ga522f65e9","BackendState":"Running","AuthURL":"","MagicDNSSuffix":"tail1234.ts.net",
        "CertDomains":["box.tail1234.ts.net"],"Health":[],"Self":{"HostName":"box","DNSName":"box.tail1234.ts.net.","TailscaleIPs":["100.64.0.9","fd7a:115c:a1e0::ea2e:3023"],"Online":true},
        "CurrentTailnet":{"Name":"x.github","MagicDNSSuffix":"tail1234.ts.net","MagicDNSEnabled":true}}"#;
    let t = crate::setup::parse_status(j);
    assert_eq!(t.state, "Running");
    assert_eq!(t.dns_name.as_deref(), Some("box.tail1234.ts.net"));
    assert_eq!(t.ips, vec!["100.64.0.9", "fd7a:115c:a1e0::ea2e:3023"]);
    assert!(t.https_certs && t.magic_dns && t.installed);
    assert_eq!(t.version.as_deref(), Some("1.102.3"));
    assert_eq!(t.tailnet.as_deref(), Some("tail1234.ts.net"));
    assert!(t.auth_url.is_none());
}

#[test]
fn tailscale_status_needs_login_and_garbage() {
    let t = crate::setup::parse_status(r#"{"BackendState":"NeedsLogin","AuthURL":"https://login.tailscale.com/a/abc","Self":{"DNSName":""}}"#);
    assert_eq!(t.state, "NeedsLogin");
    assert_eq!(t.auth_url.as_deref(), Some("https://login.tailscale.com/a/abc"));
    assert!(t.dns_name.is_none() && !t.https_certs);
    let e = crate::setup::parse_status("not json");
    assert_eq!(e.state, "Error");
    assert!(e.error.is_some());
}

#[test]
fn env_file_set_replaces_and_appends() {
    let src = "# a comment\nCLOUDD_EDGE_HOST=10.0.0.5\nCLOUDD_TLS_INTERNAL=true\nCLOUDOS_ADMIN_EMAIL=a@b\n";
    let out = crate::setup::env_file_set(src, &[("CLOUDD_EDGE_HOST", "box.tail.ts.net"), ("CLOUDD_TLS_INTERNAL", "false"), ("CLOUDD_EDGE_ALT_HOSTS", "10.0.0.5,100.1.2.3")]);
    assert_eq!(out, "# a comment\nCLOUDD_EDGE_HOST=box.tail.ts.net\nCLOUDD_TLS_INTERNAL=false\nCLOUDOS_ADMIN_EMAIL=a@b\nCLOUDD_EDGE_ALT_HOSTS=10.0.0.5,100.1.2.3\n");
    // a key that is a prefix of another key is
    // not affected
    let out2 = crate::setup::env_file_set("CLOUDD_EDGE_HOSTS_X=1\n", &[("CLOUDD_EDGE_HOST", "h")]);
    assert_eq!(out2, "CLOUDD_EDGE_HOSTS_X=1\nCLOUDD_EDGE_HOST=h\n");
    // every other line stays byte for byte — another line end, spaces, a comment that names the key —, and a last line
    // without its end gets one only when something follows it
    let odd = "A=1\r\n  B = 2 \n# K=old\n; K=old\n K = old\r\n\n\tC=\"x=K\"";
    assert_eq!(crate::setup::env_file_set(odd, &[("K", "new")]), "A=1\r\n  B = 2 \n# K=old\n; K=old\nK=new\r\n\n\tC=\"x=K\"");
    assert_eq!(crate::setup::env_file_set("A=1", &[("K", "new")]), "A=1\nK=new\n");
    assert_eq!(crate::setup::env_file_set("", &[("K", "new")]), "K=new\n");
    // a key given twice (a line appended by hand): one line is left, in the place of the first — a later one would win
    let out3 = crate::setup::env_file_set("CLOUDD_EDGE_HOST=a\nX=1\nCLOUDD_EDGE_HOST=b\n# end\nCLOUDD_EDGE_HOST=c\n", &[("CLOUDD_EDGE_HOST", "h")]);
    assert_eq!(out3, "CLOUDD_EDGE_HOST=h\nX=1\n# end\n");
}

#[test]
fn version_cmp_orders_semver() {
    use crate::updates::version_cmp;
    use std::cmp::Ordering::*;
    assert_eq!(version_cmp("0.2.0", "0.1.9"), Greater);
    assert_eq!(version_cmp("0.10.0", "0.9.1"), Greater);
    assert_eq!(version_cmp("1.0.0", "1.0"), Equal);
    assert_eq!(version_cmp("v1.2.3", "1.2.3"), Equal);
    assert_eq!(version_cmp("1.2.3-rc1", "1.2.3"), Less);
    assert_eq!(version_cmp("1.2.3+build5", "1.2.3"), Less); // build metadata counts as "pre-release"
    assert_eq!(version_cmp("2", "1.99.99"), Greater);
}

#[test]
fn channel_manifest_picks_arch_asset() {
    let j = r#"{"version":"0.3.0","published":"2026-09-07","notes":"n","assets":{"x86_64-unknown-linux-gnu":{"url":"https://u/x.tar.gz","sha256":"ABCD","size":10},"aarch64":{"url":"https://u/a.tar.gz"}}}"#;
    let x = crate::updates::parse_channel(j, "x86_64").unwrap();
    assert_eq!((x.version.as_str(), x.url.as_deref(), x.sha256.as_deref(), x.size), ("0.3.0", Some("https://u/x.tar.gz"), Some("abcd"), Some(10)));
    let a = crate::updates::parse_channel(j, "aarch64").unwrap();
    assert_eq!(a.url.as_deref(), Some("https://u/a.tar.gz"));
    let r = crate::updates::parse_channel(j, "riscv64").unwrap();
    assert!(r.url.is_none(), "no asset — there is a version, there is no link");
    assert!(crate::updates::parse_channel(r#"{"notes":"x"}"#, "x86_64").is_err());
}

#[test]
fn floating_tags_from_compose() {
    let c = "services:\n  a:\n    image: traefik/whoami:latest\n  b:\n    image: ghcr.io/x/y:1.2.3\n  c:\n    image: postgres\n  d:\n    image: registry:5000/img:main\n  e:\n    image: ${IMG}\n  f:\n    image: nginx:1.25@sha256:abc\n";
    let f = crate::updates::floating_tags(c);
    assert_eq!(f, vec!["traefik/whoami:latest", "postgres", "registry:5000/img:main"]);
    assert!(crate::updates::floating_tags("nonsense: [").is_empty());
}

#[test]
fn a_major_or_minor_line_is_a_floating_tag_too() {
    use crate::updates::exact_tag;
    // one build: a full version, a date, a build number
    for t in ["1.2.3", "v2.15.0", "v2026.8.31", "0.9.0-rc.1-cpu", "1.8.0.0", "2024.10.22-7ca5933", "RELEASE.2023-03-20T20-16-18Z", "2024-10-22", "20241022", "1.109.1"] {
        assert!(exact_tag(t), "{t} names one build");
    }
    // a line that keeps moving: the patch releases of a major or minor, a channel name
    for t in ["2", "v8", "16-alpine", "7-alpine", "1.25", "v1.11", "2.11", "main-stable", "lts", "latest", "nightly"] {
        assert!(!exact_tag(t), "{t} moves with the releases");
    }
    let c = "services:\n  app:\n    image: louislam/uptime-kuma:2\n  db:\n    image: postgres:16-alpine\n  log:\n    image: amir20/dozzle:v8\n  pinned:\n    image: caddy:2@sha256:abc\n  exact:\n    image: n8nio/n8n:2.47.7\n";
    assert_eq!(crate::updates::floating_tags(c), vec!["louislam/uptime-kuma:2", "postgres:16-alpine", "amir20/dozzle:v8"]);
}

#[test]
fn component_titles_and_file_names() {
    use crate::updates::{component_title, safe_file_name};
    assert_eq!(component_title("03-edge", "cloudos-edge"), "Edge (Caddy)");
    assert_eq!(component_title("01-coder-incus", "01-coder-incus-postgres-1"), "Coder + PostgreSQL");
    assert_eq!(component_title("komodo", "komodo-ferretdb-1"), "Komodo (App Runtime)");
    assert_eq!(component_title("cloudos-docker-proxy", "cloudos-docker-ro"), "Docker proxy (read-only)");
    assert_eq!(component_title("mything", "mything-web-1"), "mything");
    assert!(safe_file_name("../x.tar.gz").is_err() && safe_file_name("a/b").is_err() && safe_file_name(".hidden").is_err());
    assert_eq!(safe_file_name(" agentverse-os-0.2.0-x86_64.tar.gz ").unwrap(), "agentverse-os-0.2.0-x86_64.tar.gz");
}

fn make_package(dir: &std::path::Path, version: &str, sha_ok: bool) -> std::path::PathBuf {
    use sha2::Digest;
    let bin = b"#!/bin/sh\necho cloudd 9.9.9\n".to_vec();
    let sha = format!("{:x}", sha2::Sha256::digest(&bin));
    let manifest = serde_json::json!({ "name": "agentverse-os", "version": version, "build": "20260907-abc", "arch": "x86_64-unknown-linux-gnu", "cloudd_sha256": if sha_ok { sha } else { "00".repeat(32) } }).to_string();
    let path = dir.join(format!("agentverse-os-{version}-x86_64.tar.gz"));
    let f = std::fs::File::create(&path).unwrap();
    let enc = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
    let mut ar = tar::Builder::new(enc);
    let mut h = tar::Header::new_gnu();
    for (name, data) in [("manifest.json", manifest.as_bytes().to_vec()), ("cloudd", bin), ("store/hermes-agent/manifest.yaml", b"name: hermes-agent\n".to_vec()), ("store/hermes-agent/compose.yaml", b"services: {}\n".to_vec()), ("store/recommended.yaml", b"[]\n".to_vec())] {
        h.set_size(data.len() as u64); h.set_mode(0o644); h.set_cksum();
        ar.append_data(&mut h, name, &data[..]).unwrap();
    }
    ar.into_inner().unwrap().finish().unwrap();
    path
}

#[test]
fn package_inspect_verifies_sha_and_lists_store() {
    let d = tmp();
    let ok = make_package(d.path(), "0.3.0", true);
    let (m, apps, size, file_sha) = crate::updates::inspect_package(&ok).unwrap();
    assert_eq!((m.version.as_str(), m.arch.as_deref(), apps.as_slice()), ("0.3.0", Some("x86_64-unknown-linux-gnu"), &["hermes-agent".to_string()][..]));
    assert!(size > 0 && file_sha.len() == 64);
    let bad = make_package(d.path(), "0.3.1", false);
    let e = crate::updates::inspect_package(&bad).unwrap_err().to_string();
    assert!(e.contains("sha256"), "{e}");
}

#[test]
fn update_packages_are_pruned_to_the_newest_and_inspected_once() {
    let d = tmp();
    let dir = d.path().join("updates"); std::fs::create_dir_all(&dir).unwrap();
    // eight packages a minute apart, a staging directory and a foreign file
    let base = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_794_000_000);
    for i in 0..8u64 {
        let p = dir.join(format!("upload-{i}-agentverse-os-0.2.0-x86_64.tar.gz")); std::fs::write(&p, b"x").unwrap();
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(base + std::time::Duration::from_secs(i * 60)).unwrap();
    }
    std::fs::create_dir_all(dir.join("stage-0.2.0")).unwrap(); std::fs::write(dir.join("notes.txt"), b"keep").unwrap();
    assert_eq!(crate::updates::prune_dir(&dir, crate::updates::KEEP_PACKAGES), 3);
    let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect(); left.sort();
    assert_eq!(left, ["notes.txt", "stage-0.2.0", "upload-3-agentverse-os-0.2.0-x86_64.tar.gz", "upload-4-agentverse-os-0.2.0-x86_64.tar.gz", "upload-5-agentverse-os-0.2.0-x86_64.tar.gz", "upload-6-agentverse-os-0.2.0-x86_64.tar.gz", "upload-7-agentverse-os-0.2.0-x86_64.tar.gz"], "the five newest stay, other files are not touched");
    assert_eq!(crate::updates::prune_dir(&dir, crate::updates::KEEP_PACKAGES), 0, "nothing more to delete");
    // a package that does not read as an archive is an error every time, not a cached answer
    assert!(crate::updates::inspect_cached(&dir.join("upload-7-agentverse-os-0.2.0-x86_64.tar.gz")).is_err());
}

/// Stand-ins on a PATH of their own: `sh` texts by name, executable.
pub(crate) fn stand_ins(dir: &std::path::Path, scripts: &[(&str, &str)]) -> String {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    for (name, text) in scripts {
        std::fs::write(dir.join(name), format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    format!("{}:/usr/bin:/bin", dir.display())
}

/// The restart script of an update, run by `sh` with stand-ins for `systemctl`, `curl` and `sleep` in a directory with a space
/// and a quote in its name; the log lies beside the mark, as in `updates/`. `answers` — the paths the core answers at. Returns
/// what was called, with the binary that lay in its place at every `systemctl`.
fn run_restart_script(d: &std::path::Path, answers: &str, mark: &std::path::Path) -> Vec<String> {
    use crate::updates::{restart_script, Watchdog};
    let bin = d.join("the core");
    let path = stand_ins(&d.join("bin"), &[
        ("systemctl", "echo \"$* [$(cat \"$T/the core\" 2>&1)]\" >> \"$T/calls\""),
        ("curl", "for a; do :; done; echo \"curl ${a#http://core}\" >> \"$T/calls\"; case \" $ANSWERS \" in *\" ${a#http://core} \"*) exit 0;; esac; exit 22"),
        ("sleep", "echo \"sleep $1\" >> \"$T/calls\""),
    ]);
    let probes = crate::updates::PROBES.map(|p| format!("http://core{p}"));
    let script = restart_script(&mark.with_file_name("restart log"), Some(&Watchdog { bin: &bin, mark, probes: &probes, looks: 2, pause: 1 }));
    // systemd expands `${name}` wherever it stands; dash ends the whole script when `: > file` cannot be opened
    assert!(!script.contains("${") && !script.contains(": >"), "{script}");
    let out = std::process::Command::new("sh").args(["-c", &script]).env_clear().env("PATH", path).env("T", d).env("ANSWERS", answers).output().unwrap();
    assert!(!String::from_utf8_lossy(&out.stderr).contains("yntax error"), "{}", String::from_utf8_lossy(&out.stderr));
    std::fs::read_to_string(d.join("calls")).unwrap().lines().map(String::from).collect()
}

/// An update whose core stays silent is taken back: the core is stopped, the previous binary is moved into its place, the mark
/// is left for the one that comes back, the core is started.
#[test]
fn a_silent_core_is_taken_back_and_an_answering_one_stays() {
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).ok();
    let setup = |prev: bool| {
        let t = tmp(); let d = t.path().join("it's the state"); std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("the core"), "new").unwrap();
        if prev { std::fs::write(d.join("the core.prev"), "old").unwrap(); }
        (t, d)
    };
    let silent = |look: &str| vec![look.to_string(), "curl /login".into(), "curl /api/status".into()];
    let start = || vec!["sleep 2".to_string(), "restart cloudd [new]".into()];

    let (_t, d) = setup(true);
    let calls = run_restart_script(&d, "", &d.join("mark"));
    let ends = |back: &str| vec!["stop cloudd [new]".to_string(), format!("start cloudd [{back}]")];
    assert_eq!(calls, [start(), silent("sleep 1"), silent("sleep 1"), ends("old")].concat());
    assert_eq!((read(d.join("the core")).as_deref(), read(d.join("the core.failed")).as_deref(), read(d.join("the core.prev"))), (Some("old"), Some("new"), None));
    let at: u64 = read(d.join("mark")).unwrap().trim().parse().unwrap();
    assert!(crate::failover::now_secs().abs_diff(at) < 60, "{at}");
    let log = read(d.join("restart log")).unwrap();
    assert!(log.contains("restarting cloudd") && log.contains("the core answered none of 2 requests") && log.contains("the former build is in place"), "{log}");

    // an answer at either address ends the watch at the first look: nothing is moved and nothing marked
    for (answers, asked) in [("/login", vec!["curl /login"]), ("/api/status", vec!["curl /login", "curl /api/status"])] {
        let (_t, d) = setup(true);
        let calls = run_restart_script(&d, answers, &d.join("mark"));
        assert_eq!(calls, [start(), vec!["sleep 1".to_string()], asked.into_iter().map(String::from).collect()].concat());
        assert_eq!((read(d.join("the core")).as_deref(), read(d.join("the core.prev")).as_deref(), read(d.join("the core.failed")), read(d.join("mark"))), (Some("new"), Some("old"), None, None));
        assert!(read(d.join("restart log")).unwrap().contains("the core answers"));
    }

    // no previous binary: the new one goes back to its place and is started, and there is no mark to lie about it
    let (_t, d) = setup(false);
    std::fs::write(d.join("the core.failed"), "of an earlier update").unwrap();
    let calls = run_restart_script(&d, "", &d.join("mark"));
    assert_eq!(calls[calls.len() - 2..], ends("new"));
    assert_eq!((read(d.join("the core")).as_deref(), read(d.join("the core.failed")), read(d.join("mark"))), (Some("new"), None, None));

    // neither the mark nor the log can be written: the previous core is started all the same
    let (_t, d) = setup(true);
    let calls = run_restart_script(&d, "", &d.join("no such directory/mark"));
    assert_eq!(calls[calls.len() - 2..], ends("old"));
    assert_eq!(read(d.join("the core")).as_deref(), Some("old"));
}

/// Between the replacement and the restart the core runs from a file that is gone: Linux says `<path> (deleted)` of it, and
/// the path handed on must be the one the new binary lies at.
#[test]
fn the_path_of_a_replaced_binary_is_where_the_new_one_lies() {
    let d = tmp();
    let core = d.path().join("the core");
    std::fs::copy("/bin/sh", &core).unwrap();
    let mut old = loop {
        match std::process::Command::new(&core).args(["-c", "read x"]).stdin(std::process::Stdio::piped()).spawn() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => std::thread::sleep(std::time::Duration::from_millis(20)),   // another test forked while the copy was open
            r => break r.unwrap(),
        }
    };
    std::fs::write(d.path().join("the core.new"), "new").unwrap();
    std::fs::rename(d.path().join("the core.new"), &core).unwrap();
    let exe = std::fs::read_link(format!("/proc/{}/exe", old.id())).unwrap();
    drop(old.stdin.take()); old.wait().unwrap();
    assert!(exe.to_string_lossy().ends_with(" (deleted)"), "{}", exe.display());
    assert_eq!(crate::updates::on_disk(exe), core.canonicalize().unwrap());
    assert_eq!(crate::updates::on_disk("/no/such/cloudd (deleted)".into()), std::path::PathBuf::from("/no/such/cloudd"));
}

/// How an update ended, by its record, the watchdog's mark and the build that runs. "ok" is written by a new core as soon as it
/// starts, so the mark outweighs it; the owner's own return is never touched.
#[test]
fn the_end_of_an_update_is_told_by_the_build_that_runs() {
    use serde_json::json;
    let end = |rec: serde_json::Value, mark: Option<u64>, version: &str, build: &str| crate::updates::update_outcome(Some(rec), mark, version, build);
    let applied = |build: serde_json::Value| json!({ "from": "0.2.0", "to": "0.2.0", "build": build, "at": "2026-12-26T10:00:00Z", "pending": true });
    let ours = || applied(json!("20261226-abc"));
    let result = |r: &Option<(serde_json::Value, String)>| r.as_ref().map(|(r, _)| (r["result"].as_str().unwrap().to_string(), r["pending"].clone(), r["running_build"].clone(), r["taken_back"].clone()));
    let ok = Some(("ok".to_string(), json!(false), json!(null), json!(null)));
    let missed = |runs: &str, back: serde_json::Value| Some(("version_mismatch".to_string(), json!(false), json!(runs), back));

    let r = end(ours(), None, "0.2.0", "20261226-abc");
    assert_eq!(result(&r), ok);
    assert_eq!(r.unwrap().1, "the update is applied: 0.2.0 (build 20261226-abc) is running");
    // packed after midnight UTC: the day differs, the commit is the same
    assert_eq!(result(&end(applied(json!("20261227-abc")), None, "0.2.0", "20261226-abc")), ok);
    // nothing to compare: a package without a build, a core of a developer
    for (package, runs) in [(json!(null), "20261226-abc"), (json!(""), "20261226-abc"), (json!("20261226-abc"), "dev")] { assert_eq!(result(&end(applied(package), None, "0.2.0", runs)), ok); }
    // the same version and another build: not applied, though the version is the expected one
    let r = end(ours(), None, "0.2.0", "20261225-old");
    assert_eq!(result(&r), missed("20261225-old", json!(null)));
    assert_eq!(r.unwrap().1, "the update was not applied: 0.2.0 (build 20261226-abc) was being installed, 0.2.0 (build 20261225-old) is running");
    assert_eq!(result(&end(ours(), None, "0.1.9", "dev")), missed("dev", json!(null)));

    // taken back before the new core wrote anything, and after it wrote "ok" and fell silent
    let mut wrote_ok = ours(); wrote_ok["pending"] = json!(false); wrote_ok["result"] = json!("ok");
    for rec in [ours(), wrote_ok.clone()] {
        let r = end(rec, Some(1_798_279_200), "0.2.0", "20261225-old");
        assert_eq!(result(&r), missed("20261225-old", json!(1_798_279_200u64)));
        let (rec, line) = r.unwrap();
        assert_eq!((rec["build"].as_str(), rec["at"].as_str()), (Some("20261226-abc"), Some("2026-12-26T10:00:00Z")), "the rest of the record stays");
        assert_eq!(line, "the update to 0.2.0 (build 20261226-abc) was not applied: the core did not answer, the watchdog brought back the former build — 0.2.0 (build 20261225-old) is running");
    }
    // nothing to add: an update long settled, no update at all, the owner's own return — a mark or not
    assert!(end(wrote_ok, None, "0.2.0", "20261225-old").is_none() && crate::updates::update_outcome(None, None, "0.2.0", "x").is_none());
    let back = json!({ "rolled_back": true, "from": "0.2.0", "to": "0.2.0", "at": "2026-12-26T10:00:00Z" });
    assert!(end(back.clone(), None, "0.2.0", "x").is_none() && end(back, Some(1), "0.2.0", "x").is_none());
}

/// The mark on the disk: read at the start of the core, gone once the record is saved, and never carried over to the next
/// update or to the owner's return.
#[tokio::test]
async fn the_watchdogs_mark_is_read_once_and_only_for_its_own_update() {
    use serde_json::json;
    let d = tmp();
    let s = test_service(d.path(), fake_incus(d.path(), Default::default()).await);
    let (mark, key) = (s.rollback_mark(), crate::updates::APPLIED_KEY);
    std::fs::create_dir_all(mark.parent().unwrap()).unwrap();
    let applied = json!({ "from": "0.2.0", "to": crate::updates::VERSION, "build": "20261226-abc", "at": store::now(), "pending": true });
    // an empty mark (the disk had no room for the number) counts, with the time of the start
    for (text, at) in [("1798279200\n", Some(1_798_279_200)), ("", None)] {
        s.record_applied(&applied).unwrap();
        std::fs::write(&mark, text).unwrap();
        s.finish_pending_update();
        let rec = s.store.get_kv(key).unwrap().unwrap();
        assert_eq!((rec["result"].as_str(), rec["pending"].clone(), rec["running_build"].as_str()), (Some("version_mismatch"), json!(false), Some(crate::updates::build_id())));
        assert!(rec["taken_back"].as_u64().unwrap().abs_diff(at.unwrap_or_else(crate::failover::now_secs)) < 60, "{rec}");
        assert!(!mark.exists(), "read once");
        s.finish_pending_update();
        assert_eq!(s.store.get_kv(key).unwrap().unwrap(), rec, "the next start adds nothing");
    }
    assert_eq!(s.store.recent_events(10).unwrap().iter().filter(|e| e.message.contains("the watchdog brought back the former build")).count(), 2);
    // a mark that could not be read in its time does not speak of the update after it
    std::fs::write(&mark, "1798279200\n").unwrap();
    let mut applied = applied; applied["build"] = json!(crate::updates::build_id());
    s.record_applied(&applied).unwrap();
    s.finish_pending_update();
    let rec = s.store.get_kv(key).unwrap().unwrap();
    assert_eq!((rec["result"].as_str(), rec["taken_back"].clone()), (Some("ok"), json!(null)));
}

#[test]
fn compose_differs_is_semantic() {
    use crate::updates::compose_differs;
    assert!(!compose_differs("# a\nservices:\n  x:\n    image: i:1\n", "# another comment\nservices:\n  x:\n    image:   i:1\n\n"));
    assert!(compose_differs("services:\n  x:\n    image: i:1\n", "services:\n  x:\n    image: i:2\n"));
    assert!(compose_differs("services:\n  x:\n    networks:\n    - appnet\n", "services:\n  x:\n    networks:\n      appnet:\n        aliases: [a]\n"));
    assert!(!compose_differs("plain text", "plain text\n"));
}

#[test]
fn external_provider_manifest_and_gate() {
    // type: external — without compose/route/endpoint, with an
    // external section
    let m: AppManifest = serde_yaml_ng::from_str("name: x\ntype: external\nprovides: [llm]\nexternal: { url_env: U, key_env: K }\nenv: { U: '', K: '' }\n").unwrap();
    assert_eq!(m.kind, AppKind::External);
    assert!(m.compose.is_empty());
    assert_eq!(m.external.as_ref().unwrap().url_env, "U");
    // address: scheme and host only, a path is
    // forbidden
    assert_eq!(crate::service::normalize_external_url("https://llm.example.ts.net/").unwrap(), "https://llm.example.ts.net");
    assert_eq!(crate::service::normalize_external_url(" http://10.0.0.5:11434 ").unwrap(), "http://10.0.0.5:11434");
    assert!(crate::service::normalize_external_url("https://openrouter.ai/api/v1").is_err());
    assert!(crate::service::normalize_external_url("ftp://x").is_err());
    assert!(crate::service::normalize_external_url("not a url").is_err());
    // gate: an external upstream with Host and key substitution (the key is escaped), an internal one
    // — as before
    let routes = vec![
        gate::GateRoute { capability: "llm", upstream: gate::Upstream::External { url: "https://p.example".into(), key: Some("k\"1".into()), addrs: vec![] } },
        gate::GateRoute { capability: "notify", upstream: gate::Upstream::Internal("ntfy:80".into()) },
    ];
    let text = gate::render_caddyfile_with("alpha", &routes, gate::LlmPaths::Models);
    assert!(text.contains("    reverse_proxy @models https://p.example {\n      header_up Host {upstream_hostport}\n"), "{text}");
    assert!(text.contains("header_up Authorization \"Bearer k\\\"1\"\n"), "{text}");
    assert!(text.contains("header_up x-api-key \"k\\\"1\"\n"), "{text}");
    assert!(text.contains("  reverse_proxy ntfy:80 {\n    stream_close_delay 1h\n  }\n"), "{text}");
    // with the escape hatch: the previous deny-list
    let open = gate::render_caddyfile_with("alpha", &routes, gate::LlmPaths::Open);
    assert!(open.contains("http://llm.gate, http://llm.gate:80 {\n  @management path /v0 /v0/* /v8 /v8/* /management* /v1/tunnel /v1/tunnel/* /v1/realtime/client_secrets /v1/realtime/sessions\n  respond @management \"management is not served through the gate\" 403\n  reverse_proxy https://p.example {\n    header_up Host {upstream_hostport}\n"), "{open}");
    // without a key the headers are not
    // inserted
    for llm in [gate::LlmPaths::Models, gate::LlmPaths::Open] {
        let text = gate::render_caddyfile_with("beta", &[gate::GateRoute { capability: "llm", upstream: gate::Upstream::External { url: "http://ollama:11434".into(), key: None, addrs: vec![] } }], llm);
        assert!(text.contains("reverse_proxy @models http://ollama:11434 {") || llm == gate::LlmPaths::Open, "{text}");
        assert!(text.contains("reverse_proxy http://ollama:11434 {") || llm == gate::LlmPaths::Models, "{text}");
        assert!(!text.contains("Authorization"), "{text}");
    }
    // routes_for: an external provider takes the address from the externals map, a
    // regular one — the endpoint
    let ext = manifest("llm-external", &["llm"], RouteMode::Port, None);
    let apps = vec![AppState { name: "llm-external".into(), manifest: AppManifest { kind: AppKind::External, ..ext }, port: None, komodo_stack_id: None, installed_at: "t".into() }];
    let grants = vec![Grant { project: "alpha".into(), capability: "llm".into(), app: "llm-external".into(), granted_at: "t".into() }];
    let externals = std::collections::HashMap::from([("llm-external".to_string(), ("https://p.example".to_string(), Some("k".to_string()), vec![]))]);
    let routes = gate::routes_for(&grants, &apps, &externals);
    assert!(matches!(routes[0].upstream, gate::Upstream::External { ref url, .. } if url == "https://p.example"));
    // the manifest in the catalog
    let y = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../store/llm-external/manifest.yaml")).unwrap();
    let m: AppManifest = serde_yaml_ng::from_str(&y).unwrap();
    assert_eq!(m.kind, AppKind::External);
    assert_eq!(m.provides, vec!["llm"]);
    assert!(m.hooks.on_grant.is_some() && m.external.as_ref().unwrap().key_env.as_deref() == Some("LLM_EXTERNAL_KEY"));
}

#[test]
fn copy_store_keeps_hooks_and_skips_user_files() {
    let tmp = std::env::temp_dir().join(format!("cloudd-copy-store-{}", std::process::id()));
    let src = tmp.join("src/app1"); let dst = tmp.join("dst");
    std::fs::create_dir_all(src.join("hooks")).unwrap();
    std::fs::write(src.join("manifest.yaml"), "name: app1\n").unwrap();
    std::fs::write(src.join("hooks/grant.sh"), "#!/bin/sh\n").unwrap();
    std::fs::write(src.join("compose.override.yaml"), "user").unwrap();
    std::fs::write(src.join("login.yaml"), "user").unwrap();
    std::fs::write(tmp.join("src/recommended.yaml"), "items: []\n").unwrap();
    let n = crate::updates::copy_store(&tmp.join("src"), &dst).unwrap();
    assert_eq!(n, 1);
    assert!(dst.join("app1/hooks/grant.sh").exists(), "hooks/ has to get into the catalog");
    assert!(dst.join("recommended.yaml").exists());
    assert!(!dst.join("app1/compose.override.yaml").exists() && !dst.join("app1/login.yaml").exists(), "the files of an installation are not copied");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn edge_renders_preview_routes_like_port_apps() {
    use crate::caddy::PreviewRoute;
    let pv = vec![
        PreviewRoute { project: "northwind".into(), port: 3000, edge_port: 8451, upstream: Some("10.77.7.10:3000".into()) },
        PreviewRoute { project: "alpha".into(), port: 5173, edge_port: 8452, upstream: None },
    ];
    let cfg = EdgeCaddy::render(&EdgeInput { host: "box.example", alt_hosts: &[], cloudd_upstream: "x", agents_upstream: "y", coder_upstream: "z", coder_port: 8444, agents_port: 8445, apps: &[], previews: &pv, tls_internal: true, admin_listen: "0.0.0.0:2019", deny_ranges: &[], allow_ips: &[], panel_closed: None });
    let servers = &cfg["apps"]["http"]["servers"];
    let s1 = &servers["preview-northwind-3000"];
    assert_eq!(s1["listen"][0], ":8451");
    let handle = &s1["routes"][0]["handle"];
    assert!(handle[0]["response"]["set"]["Content-Security-Policy"][0].as_str().unwrap().contains("frame-ancestors 'self' https://box.example"), "a preview is embedded into the Desktop and “Agents”");
    assert_eq!(handle[1]["upstreams"][0]["dial"], "10.77.7.10:3000");
    assert!(s1["errors"]["routes"][0]["handle"][1]["body"].as_str().unwrap().contains("preview northwind :3000"));
    // the workspace is not running — the server exists, a stub upstream, the error
    // page explains
    assert_eq!(servers["preview-alpha-5173"]["listen"][0], ":8452");
    assert_eq!(servers["preview-alpha-5173"]["routes"][0]["handle"][1]["upstreams"][0]["dial"], "127.0.0.1:9");
}

// ---------- perimeter ----------

#[test]
fn edge_guards_refuse_other_sites_and_app_networks() {
    let apps = vec![app_state(manifest("grafana", &[], RouteMode::Path, None), None)];
    let deny = vec!["10.200.1.0/24".to_string(), "10.200.9.0/24".to_string()];
    let allow = vec!["10.200.1.1/32".to_string()];
    let cfg = EdgeCaddy::render(&EdgeInput { host: "box.example", alt_hosts: &["100.64.0.9".to_string()], cloudd_upstream: "unix//run/cloudos-edge/cloudd.sock", agents_upstream: "unix//run/cloudos-edge/agents.sock", coder_upstream: "coder:7080", coder_port: 8444, agents_port: 8445, apps: &apps, previews: &[], tls_internal: true, admin_listen: "unix//run/cloudos-edge/admin.sock", deny_ranges: &deny, allow_ips: &allow, panel_closed: None });
    // the admin API and both upstreams are sockets in the shared directory: nothing of them is on a docker network
    assert_eq!(cfg["admin"]["listen"], "unix//run/cloudos-edge/admin.sock");
    let servers = &cfg["apps"]["http"]["servers"];
    let d = servers["desktop"]["routes"].as_array().unwrap();
    // guards for /agents (two), the service, guards for the core (two), the core; the path app gets no route: the core's
    // guards, scoped by host alone, stand over /apps/grafana/ like over every other path
    assert_eq!(d.len(), 6);
    assert_eq!(d[2]["handle"][1]["upstreams"][0]["dial"], "unix//run/cloudos-edge/agents.sock");
    assert_eq!(d[5]["handle"][2]["upstreams"][0]["dial"], "unix//run/cloudos-edge/cloudd.sock");
    assert!(d[3..].iter().all(|r| r["match"][0].get("path").is_none()), "the core's guards and route cover every path");

    // 1. another site: a state-changing method or a WebSocket with an Origin that is not ours
    for (g, scope) in [(&d[0], "path"), (&d[3], "host")] {
        assert_eq!(g["terminal"], true);
        assert_eq!(g["handle"][0]["status_code"], 403);
        let sets = g["match"].as_array().unwrap();
        assert_eq!(sets.len(), 2);
        for s in sets {
            assert!(s.get(scope).is_some(), "the guard is matched together with the route it guards: {s}");
            assert_eq!(s["header"]["Origin"], serde_json::json!(["*"]), "only when there is an Origin: curl and the server's installer pass");
            assert_eq!(s["not"][0]["header"]["Origin"], serde_json::json!(["https://box.example", "https://box.example:8445", "https://100.64.0.9", "https://100.64.0.9:8445"]));
            // the system share sheet of a phone posts into the installed app without a page behind it: `Origin: null`, this path only
            assert_eq!(s["not"][1], serde_json::json!({ "path": ["/agents/share"], "header": { "Origin": ["null"] } }));
            assert_eq!(s["not"].as_array().unwrap().len(), 2);
        }
        assert_eq!(sets[0]["method"], serde_json::json!(["POST", "PUT", "PATCH", "DELETE", "CONNECT"]));
        assert!(sets[0]["header"].get("Upgrade").is_none());
        assert_eq!(sets[1]["header"]["Upgrade"][0], "websocket");
        assert!(sets[1].get("method").is_none(), "a WebSocket is opened with a GET");
    }
    // 2. a container that shares a docker network with the edge; the NAT gateway is let through
    for g in [&d[1], &d[4]] {
        assert_eq!(g["handle"][0]["status_code"], 403);
        assert_eq!(g["match"][0]["remote_ip"]["ranges"], serde_json::json!(["10.200.1.0/24", "10.200.9.0/24"]));
        assert_eq!(g["match"][0]["not"][0]["remote_ip"]["ranges"], serde_json::json!(["10.200.1.1/32"]));
    }
    // the same guards on the separate "Agents" origin; Coder, apps and previews keep their own doors
    let a = servers["agents"]["routes"].as_array().unwrap();
    assert_eq!(a.len(), 4);
    assert_eq!(a[0]["handle"][0]["status_code"], 403);
    assert_eq!(a[1]["match"][0]["remote_ip"]["ranges"][0], "10.200.1.0/24");
    assert_eq!(a[3]["handle"][1]["upstreams"][0]["dial"], "unix//run/cloudos-edge/agents.sock");
    assert_eq!(servers["coder"]["routes"].as_array().unwrap().len(), 1);
}

/// The panel guard: while the core keeps the panel closed, every control-plane route answers 503 with the owner's text,
/// before every other guard and for everyone; the port app, the preview and Coder are not touched. Served, the render is
/// byte for byte what it was before the guard existed: the fingerprints below were taken from older renders (`plain`,
/// and `open`, with the path app left out of the inputs) — two things changed since: the cookie filters, taken out here,
/// and no route for a path app, which this render is given and ignores.
#[test]
fn edge_with_the_panel_closed_answers_503_on_the_control_plane_only() {
    use serde_json::{json, Value};
    use sha2::Digest;
    // (the words of the answers are another matter than the routes: they are read in four languages, and change with a translation)
    fn wordless(v: &mut Value) { match v { Value::Object(o) => for (k, x) in o.iter_mut() { if k == "body" { *x = "…".into() } else { wordless(x) } }, Value::Array(l) => l.iter_mut().for_each(wordless), _ => {} } }
    let fingerprint = |v: &Value| { let mut v = v.clone(); wordless(&mut v); let t = serde_json::to_string(&v).unwrap(); (sha2::Sha256::digest(t.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>(), t.len()) };
    let apps = vec![app_state(manifest("grafana", &[], RouteMode::Path, None), None), app_state(manifest("gitea", &[], RouteMode::Port, None), Some(8452))];
    let pv = vec![crate::caddy::PreviewRoute { project: "alpha".into(), port: 5173, edge_port: 8460, upstream: Some("10.77.3.17:5173".into()) }];
    let deny = vec!["10.200.1.0/24".to_string(), "10.200.9.0/24".to_string()];
    let allow = vec!["10.200.1.1/32".to_string()];
    let alt = vec!["100.64.0.9".to_string()];
    let render = |closed: Option<&str>| EdgeCaddy::render(&EdgeInput { host: "box.example", alt_hosts: &alt, cloudd_upstream: "unix//run/cloudos-edge/cloudd.sock", agents_upstream: "unix//run/cloudos-edge/agents.sock", coder_upstream: "coder:7080", coder_port: 8444, agents_port: 8445, apps: &apps, previews: &pv, tls_internal: true, admin_listen: "unix//run/cloudos-edge/admin.sock", deny_ranges: &deny, allow_ips: &allow, panel_closed: closed });
    let open = render(None);
    assert_eq!(fingerprint(&without_cookie_filters(&open)), ("fadaecdaad5a0acb715325181561020e9e4f8fa919e87ca7f22992cbbccf40f1".to_string(), 7159), "served: the render of main for the same inputs without the path app");
    let plain = EdgeCaddy::render(&EdgeInput { host: "box.example", alt_hosts: &[], cloudd_upstream: "x", agents_upstream: "y", coder_upstream: "z", coder_port: 8444, agents_port: 8445, apps: &[], previews: &[], tls_internal: false, admin_listen: "0.0.0.0:2019", deny_ranges: &[], allow_ips: &[], panel_closed: None });
    assert_eq!(fingerprint(&without_cookie_filters(&plain)), ("2bef66739f794d2f9bb22add30d640cb13198c03062ca3590229406bd68f033f".to_string(), 3814), "no guard ranges, no apps: the render as it was");

    let reason = "the firewall rules are not in place: there is no DOCKER-USER chain; there has been no check from the network of a workspace yet";
    let text = crate::panelguard::closed_text(&crate::panelguard::Closed { causes: vec![crate::panelguard::Cause::Unconfirmed], reason: reason.into() });
    let closed = render(Some(&text));
    let answer = json!([{ "handler": "static_response", "status_code": 503, "headers": { "Content-Type": ["text/plain; charset=utf-8"], "Cache-Control": ["no-store"] }, "body": text }]);
    let is_503 = |r: &Value| r["handle"][0]["status_code"] == 503;
    let servers = &closed["apps"]["http"]["servers"];
    let hosts = json!(["box.example", "100.64.0.9"]);
    // Desktop: the "Agents" path and the core's host scope, each led by the 503; the other guards follow. The path app has
    // no route: under the host scope, /apps/grafana/ answers the 503 like every panel path
    let d = servers["desktop"]["routes"].as_array().unwrap();
    assert_eq!(d.len(), open["apps"]["http"]["servers"]["desktop"]["routes"].as_array().unwrap().len() + 2);
    assert_eq!(d.len(), 8);
    for (i, scope) in [(0, json!({ "path": ["/agents", "/agents/*"] })), (4, json!({ "host": hosts }))] {
        assert_eq!((&d[i]["match"], &d[i]["handle"], &d[i]["terminal"]), (&json!([scope]), &answer, &json!(true)), "route {i}");
        assert_eq!((d[i + 1]["handle"][0]["status_code"].clone(), d[i + 2]["handle"][0]["status_code"].clone()), (json!(403), json!(403)), "the Origin and app-network guards follow");
    }
    assert!(!serde_json::to_string(&closed).unwrap().contains("/apps/grafana"), "the path app is not served");
    // "Agents" on its own port: the 503 first
    let a = servers["agents"]["routes"].as_array().unwrap();
    assert_eq!((&a[0]["match"], &a[0]["handle"]), (&json!([{ "host": hosts }]), &answer));
    assert_eq!(a.iter().filter(|r| is_503(r)).count(), 1);
    // nothing else: the app on its port, the preview, Coder are as served
    for name in ["coder", "app-gitea", "preview-alpha-5173"] {
        assert!(servers[name].is_object(), "{name}");
        assert_eq!(servers[name], open["apps"]["http"]["servers"][name], "{name}");
    }
    assert_eq!(closed["apps"]["http"]["servers"].as_object().unwrap().values().flat_map(|s| s["routes"].as_array().unwrap().iter()).filter(|r| is_503(r)).count(), 3);
    // the fast close makes the same from the served configuration alone, server by server, and puts nothing twice
    for (name, srv) in open["apps"]["http"]["servers"].as_object().unwrap() {
        let routes = srv["routes"].as_array().unwrap();
        let fast = crate::caddy::close_routes(routes, &text);
        assert_eq!(serde_json::Value::Array(fast.clone()), closed["apps"]["http"]["servers"][name]["routes"], "{name}");
        assert_eq!(crate::caddy::close_routes(&fast, &text), fast, "{name}: idempotent");
    }
    // take the 503s away and what is left is the served render
    let mut stripped = closed.clone();
    for (_, srv) in stripped["apps"]["http"]["servers"].as_object_mut().unwrap() { srv["routes"].as_array_mut().unwrap().retain(|r| !is_503(r)); }
    assert_eq!(stripped, open);
    // the owner's text: who closed it, why, and the two ways out on the server
    for part in ["the core has closed the control panel", reason, "sudo cloudd firewall", "CLOUDD_PANEL_GUARD=report", "/etc/cloudos/cloudd.env", "sudo systemctl restart cloudd"] { assert!(text.contains(part), "{part}: {text}"); }
}

// ---------- no foreign session cookie for apps, previews and Coder ----------

/// The real Caddy binary against the render (`CADDY_BIN`; skipped without it).
mod caddy_live;

/// An edge render with the cookie filters taken out: for inputs without a path app, what `main` rendered before (the
/// panel-guard test proves it byte for byte against fingerprints of `main`); the real-Caddy test runs it as the "before".
fn without_cookie_filters(cfg: &serde_json::Value) -> serde_json::Value {
    let mut cfg = cfg.clone();
    let take = |h: &mut serde_json::Value, side: &str, field: &str| {
        let Some(ops) = h.get_mut(side).and_then(|s| s.as_object_mut()) else { return };
        if let Some(replace) = ops.get_mut("replace").and_then(|r| r.as_object_mut()) {
            replace.remove(field);
            if replace.is_empty() { ops.remove("replace"); }
        }
        if ops.is_empty() { h.as_object_mut().unwrap().remove(side); }
    };
    for (_, srv) in cfg["apps"]["http"]["servers"].as_object_mut().unwrap() {
        for route in srv["routes"].as_array_mut().unwrap() {
            for h in route["handle"].as_array_mut().unwrap() {
                if h["handler"] != "headers" { continue }
                take(h, "request", "Cookie");
                take(h, "response", "Set-Cookie");
            }
        }
    }
    cfg
}

/// The cookie filters stand in every app and preview route and in Coder's, nowhere else; a path app has no route at all;
/// the regexps are pinned here, names in their exact case (what they do is proved by `caddy_live` against the real
/// binary); the guards and the panel guard see the render as before.
#[test]
fn edge_keeps_foreign_session_cookies_from_apps_previews_and_coder() {
    use serde_json::{json, Value};
    assert_eq!((crate::caddy::PANEL_COOKIE, crate::caddy::CODER_COOKIE_PREFIX), ("__Host-cloudos-session", "coder_"));
    let apps = vec![app_state(manifest("grafana", &[], RouteMode::Path, None), None), app_state(manifest("gitea", &[], RouteMode::Port, None), Some(8452)), app_state(manifest("whoami", &[], RouteMode::Port, None), Some(8453))];
    let pv = vec![
        crate::caddy::PreviewRoute { project: "northwind".into(), port: 3000, edge_port: 8460, upstream: Some("10.77.7.10:3000".into()) },
        crate::caddy::PreviewRoute { project: "alpha".into(), port: 5173, edge_port: 8461, upstream: None },
    ];
    let deny = vec!["10.200.1.0/24".to_string()];
    let allow = vec!["10.200.1.1/32".to_string()];
    let alt = vec!["100.64.0.9".to_string()];
    let render = |closed: Option<&str>| EdgeCaddy::render(&EdgeInput { host: "box.example", alt_hosts: &alt, cloudd_upstream: "unix//run/cloudos-edge/cloudd.sock", agents_upstream: "unix//run/cloudos-edge/agents.sock", coder_upstream: "coder:7080", coder_port: 8444, agents_port: 8445, apps: &apps, previews: &pv, tls_internal: true, admin_listen: "unix//run/cloudos-edge/admin.sock", deny_ranges: &deny, allow_ips: &allow, panel_closed: closed });
    let cfg = render(None);
    let servers = &cfg["apps"]["http"]["servers"];

    let coder = "coder_";
    let panel = "__Host-cloudos-session";
    let cookie_ops = |pair: &str| json!([
        { "search_regexp": format!(r";[ \t]*(?:{pair})"), "replace": "" },
        { "search_regexp": format!(r"^[ \t]*(?:{pair})(?:;[ \t]*)?"), "replace": "" }
    ]);
    let set_cookie_ops = |name: &str| json!([{ "search_regexp": format!(r"^[ \t]*(?:=[ \t]*)?(?:{name}).*"), "replace": "cloudos-blocked=; Max-Age=0; Path=/" }]);
    let foreign = (cookie_ops(&format!(r"{coder}[^;]*|{panel}[ \t]*=[^;]*")), set_cookie_ops(&format!(r"{coder}|{panel}[ \t]*(?:[=;]|$)")));
    let panel_only = (cookie_ops(&format!(r"{panel}[ \t]*=[^;]*")), set_cookie_ops(&format!(r"{panel}[ \t]*(?:[=;]|$)")));
    assert_eq!(foreign.1[0]["replace"], crate::caddy::BLOCKED_SET_COOKIE);
    // RE2: no look-around, no back-references; names case-sensitive, so no `(?i)` and no `[xX]` classes either
    for re in serde_json::to_string(&(&foreign, &panel_only)).unwrap().split("search_regexp").skip(1) { assert!(!re.contains("(?=") && !re.contains("(?!") && !re.contains("(?<") && !re.contains("(?i") && !re.contains("[cC]") && !re.contains("[hH]"), "{re}"); }

    // the path app: no route anywhere
    assert!(!serde_json::to_string(&cfg).unwrap().contains("/apps/grafana"));
    // every untrusted route: one `headers` handler (framing + cookies) and the proxy — the shape the routes had
    let untrusted = [("app-gitea", &servers["app-gitea"]["routes"][0]), ("app-whoami", &servers["app-whoami"]["routes"][0]), ("preview-northwind-3000", &servers["preview-northwind-3000"]["routes"][0]), ("preview-alpha-5173", &servers["preview-alpha-5173"]["routes"][0])];
    for (name, r) in untrusted {
        let h = r["handle"].as_array().unwrap();
        assert_eq!((h.len(), &h[0]["handler"], &h[1]["handler"]), (2, &json!("headers"), &json!("reverse_proxy")), "{name}");
        assert_eq!(h[0]["request"], json!({ "replace": { "Cookie": foreign.0 } }), "{name}: only the Cookie line, on the way in");
        assert_eq!(h[0]["response"]["deferred"], true, "{name}: Set-Cookie exists only once the upstream answers");
        assert_eq!(h[0]["response"]["replace"], json!({ "Set-Cookie": foreign.1 }), "{name}");
        // the framing rewrite is as it was
        assert_eq!(h[0]["response"]["delete"], json!(["X-Frame-Options"]), "{name}");
        assert_eq!(h[0]["response"]["set"]["Content-Security-Policy"][0], "frame-ancestors 'self' https://box.example https://box.example:8445 https://100.64.0.9 https://100.64.0.9:8445", "{name}");
    }
    // Coder: its own cookies pass both ways, the panel's does not
    let c = servers["coder"]["routes"][0]["handle"].as_array().unwrap();
    assert_eq!((c.len(), &c[1]["upstreams"][0]["dial"]), (2, &json!("coder:7080")));
    assert_eq!(c[0]["request"], json!({ "replace": { "Cookie": panel_only.0 } }));
    assert_eq!(c[0]["response"]["replace"]["Set-Cookie"], panel_only.1);
    assert_eq!(c[0]["response"]["replace"]["Content-Security-Policy"][0]["search_regexp"], "frame-ancestors 'self'", "the framing rewrite is as it was");
    assert_eq!(c[0]["response"]["deferred"], true);
    // nowhere else: the core, "Agents" on 443 and on its own port get every cookie as before (the panel needs its own)
    let filtered = |r: &Value| r["handle"].as_array().unwrap().iter().any(|h| h.get("request").is_some() || h["response"]["replace"].get("Set-Cookie").is_some());
    let all: Vec<(&String, &Value)> = servers.as_object().unwrap().iter().flat_map(|(n, s)| s["routes"].as_array().unwrap().iter().map(move |r| (n, r))).collect();
    assert_eq!(all.iter().filter(|(_, r)| filtered(r)).count(), untrusted.len() + 1);
    for (name, r) in &all {
        let control = name.as_str() == "agents" || name.as_str() == "desktop";
        if control { assert!(!filtered(r) && !serde_json::to_string(r).unwrap().contains("Cookie"), "{name}: {r}"); }
    }
    // the filters are the whole difference: taken out, nothing about cookies is left
    assert!(!serde_json::to_string(&without_cookie_filters(&cfg)).unwrap().contains("Cookie"));

    // the guards and the panel guard: their groups are found as before, the fast close equals the render's
    let text = "closed for now";
    let closed = render(Some(text));
    assert_eq!(crate::caddy::closed_everywhere(&closed["apps"]["http"]["servers"]), Some(text.to_string()));
    assert_eq!(crate::caddy::closed_everywhere(servers), None);
    for (name, srv) in servers.as_object().unwrap() {
        assert_eq!(Value::Array(crate::caddy::close_routes(srv["routes"].as_array().unwrap(), text)), closed["apps"]["http"]["servers"][name]["routes"], "{name}");
    }
    for name in ["coder", "app-gitea", "app-whoami", "preview-northwind-3000", "preview-alpha-5173"] { assert_eq!(closed["apps"]["http"]["servers"][name], servers[name], "{name}: the panel guard does not touch it"); }
}

/// An app with `route.mode: path` would be served on the panel's own address. Install and update refuse such a manifest
/// before anything is created or recorded; the importer never writes one; an app installed with it before (a hand-written
/// manifest) offers no address — its old one opens the panel.
#[tokio::test]
async fn a_path_app_is_refused_at_install_and_update_and_an_installed_one_offers_no_address() {
    let d = tmp();
    let s = test_service(d.path(), d.path().join("incus.sock"));
    let put = |name: &str, mode: &str| {
        let dir = s.cfg.store_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.yaml"), format!("name: {name}\ncompose: ./compose.yaml\norigin: manual\nroute: {{ mode: {mode}, prefix: /apps/{name}/ }}\nendpoint: {{ service: app, port: 80 }}\n")).unwrap();
        std::fs::write(dir.join("compose.yaml"), "services:\n  app:\n    image: nginx\n").unwrap();
    };
    let refused = |e: anyhow::Error| { let e = format!("{e:#}"); assert!(e.contains("route.mode: path is not supported") && e.contains("the address of the control panel itself") && e.contains("route.mode: port"), "{e}"); };
    // install (the API's POST /apps/{name}/install and `cloudd app install` both come here)
    put("grafana", "path");
    refused(s.app_install("grafana").await.unwrap_err());
    assert!(s.store.get_app("grafana").unwrap().is_none(), "nothing is recorded");
    assert!(s.store.recent_events(100).unwrap().iter().all(|e| e.subject != "grafana"), "nothing was started");
    // update: installed on its port, then the catalog entry turns into path — the app keeps what it had
    put("gitea", "port");
    s.store.upsert_app(&AppState { name: "gitea".into(), manifest: s.manifest("gitea").unwrap(), port: Some(8452), komodo_stack_id: None, installed_at: store::now() }).unwrap();
    put("gitea", "path");
    refused(s.app_update("gitea").await.unwrap_err());
    let st = s.store.get_app("gitea").unwrap().unwrap();
    assert_eq!((st.manifest.route.mode, st.port), (RouteMode::Port, Some(8452)), "the stored manifest is untouched");
    assert_eq!(s.app_url(&st).as_deref(), Some("https://box.example:8452/"));
    // the importer writes `port`, whatever the source
    let imp = tmp();
    crate::importer::write_app(imp.path(), crate::importer::Imported { id: "x".into(), title: "X".into(), description: None, compose: serde_json::json!({ "services": { "web": { "image": "nginx" } } }), main_service: "web".into(), main_port: 80, env: Default::default(), settings: vec![], notes: vec![], host_docker: false, uses_docker_ro: false, icon_file: None, icon_url: None, gallery: vec![], readme: None, website: None, tags: vec![], categories: vec![], upstream: serde_json::json!({}), origin: "umbrel", login_hints: (None, None) }).unwrap();
    let m = crate::service::load_manifest(&imp.path().join("x/manifest.yaml")).unwrap();
    assert_eq!(m.route.mode, RouteMode::Port);
    crate::service::refuse_path_route(&m).unwrap();
    // installed with path before: the stored manifest still parses, and the app has no address to offer
    let legacy = AppState { name: "grafana".into(), manifest: s.manifest("grafana").unwrap(), port: None, komodo_stack_id: None, installed_at: store::now() };
    s.store.upsert_app(&legacy).unwrap();
    let back = s.store.get_app("grafana").unwrap().unwrap();
    assert_eq!(back.manifest.route.mode, RouteMode::Path);
    assert_eq!(s.app_url(&back), None);
}

#[test]
fn share_target_path_matches_the_app_manifest() {
    let m: serde_json::Value = serde_json::from_str(include_str!("../../agents/ui/public/manifest.webmanifest")).unwrap();
    assert_eq!(m["share_target"]["action"], "/agents/share", "the guard of edge lets the phone's share sheet through by this very path");
    assert_eq!(m["share_target"]["method"], "POST");
}

#[test]
fn edge_upstreams_follow_the_container() {
    std::env::set_var("CLOUDD_EDGE_HOST", "box.example");
    std::env::set_var("CLOUDD_ENV_FILE", "/nonexistent/cloudd.env");
    for k in ["CLOUDD_LISTEN", "CLOUDD_EDGE_RUN_DIR", "CLOUDD_EDGE_CLOUDD_UPSTREAM", "CLOUDD_EDGE_AGENTS_UPSTREAM"] { std::env::remove_var(k); }
    let cfg = crate::config::Config::load().unwrap();
    assert_eq!(cfg.listen, vec!["127.0.0.1:7100"], "the Docker bridge is not listened on by default");
    // a container with the shared directory: sockets everywhere
    assert_eq!(cfg.edge_upstreams(true), ("unix//run/cloudos-edge/cloudd.sock".to_string(), "unix//run/cloudos-edge/agents.sock".to_string(), "unix//run/cloudos-edge/admin.sock".to_string()));
    // an older one: the docker bridge and the TCP admin API, as it was
    assert_eq!(cfg.edge_upstreams(false), ("host.docker.internal:7100".to_string(), "host.docker.internal:7300".to_string(), "0.0.0.0:2019".to_string()));
    assert_eq!(cfg.edge_bridge_listen, "172.17.0.1:7100");
}

// ---------- Secrets out of reach of a workspace ----------

#[test]
fn the_model_key_is_replaced_in_hook_output_and_only_where_it_equals_the_key() {
    let out = crate::service::parse_env("OPENAI_BASE_URL=http://llm.gate/v1\nOPENAI_API_KEY=k-invented-1\nANTHROPIC_AUTH_TOKEN=k-invented-1\nGEMINI_API_KEY=k-invented-1\nLLM_API_KEY=k-invented-1\nOTHER=k-invented-12\n");
    let masked = crate::service::mask_gate_key(out.clone(), Some("k-invented-1"));
    let get = |k: &str| masked.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    for k in ["OPENAI_API_KEY", "ANTHROPIC_AUTH_TOKEN", "GEMINI_API_KEY", "LLM_API_KEY"] { assert_eq!(get(k), Some(crate::service::GATE_KEY_PLACEHOLDER), "{k}"); }
    assert_eq!(get("OPENAI_BASE_URL"), Some("http://llm.gate/v1"));
    assert_eq!(get("OTHER"), Some("k-invented-12"), "only a value equal to the key");
    assert!(!crate::service::GATE_KEY_PLACEHOLDER.is_empty(), "clients need a non-empty key");
    // no key (Ollama), an empty key — the hook's output as it is ("none" is the hook's own placeholder)
    assert_eq!(crate::service::mask_gate_key(out.clone(), None), out);
    assert_eq!(crate::service::mask_gate_key(out.clone(), Some(" ")), out);
}

#[test]
fn the_key_migration_touches_workspace_projects_of_keyed_external_providers_only() {
    let g = |project: &str, cap: &str, app: &str| Grant { project: project.into(), capability: cap.into(), app: app.into(), granted_at: "t".into() };
    let grants = vec![g("alpha", "llm", "llm-external"), g("beta", "llm", "litellm-coolify"), g("srv", "llm", "llm-external"), g("gamma", "llm", "llm-ollama"), g("alpha", "storage.s3", "garage")];
    let keys = std::collections::HashMap::from([("llm-external".to_string(), "k-invented-1".to_string()), ("llm-ollama".to_string(), String::new())]);
    let stored = |scope: &str| -> Vec<(String, String)> {
        let kv = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        match scope {
            "project:alpha:llm" => kv(&[("LLM_URL", "http://llm.gate"), ("OPENAI_API_KEY", "k-invented-1"), ("LLM_API_KEY", "k-invented-1"), ("ANTHROPIC_AUTH_TOKEN", "gate")]),
            "project:beta:llm" => kv(&[("OPENAI_API_KEY", "k-invented-1")]),
            "project:srv:llm" => kv(&[("OPENAI_API_KEY", "k-invented-1")]),
            "project:gamma:llm" => kv(&[("OPENAI_API_KEY", "none")]),
            "project:alpha:storage.s3" => kv(&[("S3_SECRET", "k-invented-1")]),
            _ => Vec::new(),
        }
    };
    // `srv` is an owner's server: no gate there, it keeps the real key
    let rewrites = crate::service::gate_key_rewrites(&grants, &keys, &|p| p != "srv", &stored);
    assert_eq!(rewrites, vec![("alpha".to_string(), "project:alpha:llm".to_string(), "OPENAI_API_KEY".to_string()), ("alpha".into(), "project:alpha:llm".into(), "LLM_API_KEY".into())]);
}

/// A fake Incus on a unix socket for the core's paths into a workspace: the instance list, files (pull and push) and
/// `exec` (`ls` answers from `listings`, everything else succeeds silently; every command in an instance of
/// `exec_fails` exits with 2). `instances_fail` — the instance list answers 500; `push_delay_ms` — a file push takes
/// that long.
#[derive(Default)]
pub(crate) struct FakeIncus {
    pub running: Vec<String>,
    pub files: std::collections::HashMap<(String, String), Vec<u8>>,
    pub listings: std::collections::HashMap<String, String>,
    pub pushed: Vec<(String, String, Vec<u8>)>,
    pub execs: Vec<(String, Vec<String>)>,
    pub exec_fails: std::collections::HashSet<String>,
    pub instances_fail: bool,
    pub push_delay_ms: u64,
    /// By instance: how long a command, or the reading of a file, takes (ms)
    pub exec_delay: std::collections::HashMap<String, u64>,
    pub pull_delay: std::collections::HashMap<String, u64>,
    /// Instances whose files cannot be read now, and those whose commands never end; how many such commands were cancelled
    pub pull_fails: std::collections::HashSet<String>,
    pub hang: std::collections::HashSet<String>,
    pub cancelled: usize,
    /// Interfaces of the host Incus lists but does not manage (`managed: false`).
    pub unmanaged: Vec<String>,
    /// What a command prints, by words of its line — the first that fits
    pub says: Vec<(String, String)>,
}

pub(crate) async fn fake_incus(dir: &std::path::Path, state: std::sync::Arc<std::sync::Mutex<FakeIncus>>) -> std::path::PathBuf {
    use axum::body::Bytes;
    use axum::response::IntoResponse;
    let sock = dir.join("incus.sock");
    let l = tokio::net::UnixListener::bind(&sock).unwrap();
    let app = axum::Router::new().fallback(move |method: axum::http::Method, uri: axum::http::Uri, body: Bytes| { let st = state.clone(); async move {
        let ok = |metadata: serde_json::Value| axum::Json(serde_json::json!({ "type": "sync", "status_code": 200, "metadata": metadata })).into_response();
        let missing = || (axum::http::StatusCode::NOT_FOUND, axum::Json(serde_json::json!({ "type": "error", "error": "not found", "error_code": 404 }))).into_response();
        let query_path = uri.query().and_then(|q| q.strip_prefix("path=")).map(|p| urlencoding::decode(p).unwrap().into_owned()).unwrap_or_default();
        let parts: Vec<&str> = uri.path().trim_start_matches('/').split('/').collect();
        let delay = st.lock().unwrap().push_delay_ms;
        if delay > 0 && method == axum::http::Method::POST && parts.last() == Some(&"files") { tokio::time::sleep(std::time::Duration::from_millis(delay)).await; }
        let slow = { let st = st.lock().unwrap(); match (method.as_str(), parts.as_slice()) { ("POST", [_, _, n, "exec"]) => st.exec_delay.get(*n).copied(), ("GET", [_, _, n, "files"]) => st.pull_delay.get(*n).copied(), _ => None } };
        if let Some(ms) = slow { tokio::time::sleep(std::time::Duration::from_millis(ms)).await; }
        let mut st = st.lock().unwrap();
        match (method.as_str(), parts.as_slice()) {
            ("GET", ["1.0", "instances"]) if st.instances_fail => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, axum::Json(serde_json::json!({ "type": "error", "error": "invented failure", "error_code": 500 }))).into_response(),
            ("GET", ["1.0", "instances"]) => ok(serde_json::Value::Array(st.running.iter().map(|n| serde_json::json!({ "name": n, "status": "Running" })).collect())),
            ("GET", ["1.0", "instances", n]) => if st.running.iter().any(|r| r.as_str() == *n) { ok(serde_json::json!({ "name": n, "status": "Running" })) } else { missing() },
            ("GET", ["1.0", "instances", n, "files"]) if st.pull_fails.contains(*n) => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, axum::Json(serde_json::json!({ "type": "error", "error": "invented failure", "error_code": 500 }))).into_response(),
            // a command that never ends: its operation runs still when the wait for it is over
            ("POST", ["1.0", "instances", n, "exec"]) if st.hang.contains(*n) => axum::Json(serde_json::json!({ "type": "async", "status_code": 100, "metadata": { "id": "op-1" } })).into_response(),
            ("GET", ["1.0", "operations", _, "wait"]) => ok(serde_json::json!({ "status": "Running" })),
            ("DELETE", ["1.0", "operations", _]) => { st.cancelled += 1; ok(serde_json::json!({})) }
            ("GET", ["1.0", "instances", n, "files"]) => match st.files.get(&(n.to_string(), query_path)) { Some(b) => b.clone().into_response(), None => missing() },
            ("POST", ["1.0", "instances", n, "files"]) => { st.files.insert((n.to_string(), query_path.clone()), body.to_vec()); st.pushed.push((n.to_string(), query_path, body.to_vec())); ok(serde_json::json!({})) }
            ("POST", ["1.0", "instances", n, "exec"]) => {
                let cmd: Vec<String> = serde_json::from_slice::<serde_json::Value>(&body).ok().and_then(|v| v.get("command").cloned()).and_then(|c| serde_json::from_value(c).ok()).unwrap_or_default();
                st.execs.push((n.to_string(), cmd.clone()));
                let listing = cmd.first().map(String::as_str) == Some("ls") || cmd.iter().any(|c| c.contains("ls -1A"));
                // a new copy put in place of the one that was read (signins.rs `SWAP`), as the shell does it
                if let Some([path, spare, read]) = cmd.get(4..).filter(|_| cmd.get(2).is_some_and(|c| c.contains("sha256sum"))) {
                    let key = |p: &String| (n.to_string(), p.clone());
                    let new = st.files.remove(&key(spare)).unwrap_or_default();
                    let same = st.files.get(&key(path)).map(|b| crate::agentd::sha256(b)).unwrap_or_default() == *read;
                    if same { st.files.insert(key(path), new); st.listings.insert(format!("{n}~swap"), "ok\n".into()); }
                    return ok(serde_json::json!({ "metadata": { "return": 0, "output": if same { serde_json::json!({ "1": format!("/fake/out/{n}~swap") }) } else { serde_json::json!({}) } } }));
                }
                if let Some(at) = st.says.iter().position(|(words, _)| cmd.iter().any(|c| c.contains(words.as_str()))) {
                    let said = st.says[at].1.clone();
                    st.listings.insert(format!("said-{at}"), said);
                    return ok(serde_json::json!({ "metadata": { "return": 0, "output": { "1": format!("/fake/out/said-{at}") } } }));
                }
                let output = if listing { serde_json::json!({ "1": format!("/fake/out/{n}") }) } else { serde_json::json!({}) };
                let code = if st.exec_fails.contains(*n) { 2 } else { 0 };
                ok(serde_json::json!({ "metadata": { "return": code, "output": output } }))
            }
            ("GET", ["fake", "out", n]) => st.listings.get(*n).cloned().unwrap_or_default().into_response(),
            // project networks: made and patched (wsnet's test of a project applied from its spec)
            ("GET", ["1.0", "networks", n]) => ok(serde_json::json!({ "name": n, "config": {}, "managed": !st.unmanaged.iter().any(|u| u.as_str() == *n) })),
            ("POST", ["1.0", "networks"]) | ("PATCH", ["1.0", "networks", _]) | ("PUT", ["1.0", "networks", _]) | ("DELETE", ["1.0", "networks", _]) => { st.execs.push(("network".into(), vec![method.to_string(), uri.path().to_string()])); ok(serde_json::json!({})) }
            _ => missing(),
        }
    } });
    tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
    sock
}

/// A core over a fresh state directory and the fake Incus; Docker, Coder and Komodo point nowhere (no Coder token:
/// workspaces are `ws-admin-<project>`).
pub(crate) fn test_service(dir: &std::path::Path, incus_socket: std::path::PathBuf) -> crate::service::Service {
    let nowhere = "http://127.0.0.1:9".to_string();
    // bollard wants the socket path to exist; nothing dials it here unless a test put a fake Docker there (`fake_docker`)
    if !dir.join("docker.sock").exists() { std::fs::write(dir.join("docker.sock"), b"").unwrap(); }
    crate::service::Service::new(crate::config::Config {
        env_file: dir.join("cloudd.env"), repo_dir: dir.join("repo"), state_dir: dir.join("state"), listen: vec![], edge_run_dir: dir.join("run"), edge_bridge_listen: String::new(), edge_agents_bridge_listen: String::new(),
        edge_host: "box.example".into(), caddy_admin: nowhere.clone(), coder_url: nowhere.clone(), coder_port: 8444, agents_port: 8445, coder_pg_container: String::new(),
        coder_token: String::new(), coder_template: String::new(), coder_org: String::new(), komodo_url: nowhere, komodo_key: String::new(), komodo_secret: String::new(), komodo_server: String::new(),
        incus_socket, docker_socket: dir.join("docker.sock"), project_subnet_base: "10.77".into(), apps_data_dir: dir.join("apps"), incus_pool: "default".into(), workspace_image: String::new(),
        app_port_range: (8450, 8499), edge_alt_hosts: vec![], edge_container: "cloudos-edge".into(), edge_cloudd_upstream: String::new(), edge_agents_upstream: String::new(),
        edge_upstreams_pinned: false, edge_coder_upstream: String::new(), tls_internal: true, admin_email: String::new(), admin_password: None,
        loopback_key: crate::config::LoopbackKey::Report, ws_net: None, panel_guard: crate::config::PanelGuard::Off, panel_login: None,
    }).unwrap()
}

pub(crate) fn add_project(s: &crate::service::Service, name: &str, index: u8) {
    s.store.upsert_project(&ProjectState { name: name.into(), subnet_index: index, coder_workspace_id: None, spec: serde_yaml_ng::from_str(&format!("project: {name}")).unwrap(), created_at: store::now() }).unwrap();
}

/// The map of where an account went is seeded once from the running workspaces, grows with every session start, and a
/// fresher sign-in copy is taken only from those workspaces — the replaced one kept as `.prev`.
#[tokio::test]
async fn sign_in_copies_come_back_only_from_workspaces_the_account_was_handed_to() {
    let d = tmp();
    let fake = std::sync::Arc::new(std::sync::Mutex::new(FakeIncus::default()));
    let s = test_service(d.path(), fake_incus(d.path(), fake.clone()).await);
    s.set_test_provider_base(&crate::limits::tests::provider(Default::default()).await);
    for (i, p) in ["alpha", "beta", "gamma"].iter().enumerate() { add_project(&s, p, i as u8 + 1); }
    let now = crate::failover::now_secs();
    let codex = |refreshed: u64, exp: u64| {
        let jwt = |p: serde_json::Value| format!("eyJhbGciOiJub25lIn0.{}.sig", crate::accounts::b64std(&serde_json::to_vec(&p).unwrap()).trim_end_matches('=').replace('+', "-").replace('/', "_"));
        serde_json::json!({ "auth_mode": "chatgpt", "OPENAI_API_KEY": null, "tokens": { "id_token": jwt(serde_json::json!({ "https://api.openai.com/auth": { "chatgpt_account_id": "acc-1" } })), "access_token": jwt(serde_json::json!({ "exp": exp })), "refresh_token": format!("rt-{refreshed}-invented"), "account_id": "acc-1" }, "last_refresh": crate::accounts::rfc3339_utc(refreshed) }).to_string()
    };
    let stored = codex(now - 7200, now - 3600);
    let a = s.account_create(crate::accounts::AccountCreate { provider: "codex".into(), kind: "subscription".into(), label: "t".into(), env: Default::default(), files: [("auth.json".to_string(), stored.clone())].into() }).unwrap();
    let path = format!("{}/{}/auth.json", crate::accounts::WS_DIR, a.id);
    let (in_alpha, in_beta, in_gamma) = (codex(now - 600, now + 1800), codex(now - 60, now + 3000), codex(now - 30, now + 3300));
    {
        let mut f = fake.lock().unwrap();
        f.running = vec!["ws-admin-alpha".into(), "ws-admin-beta".into(), "ws-admin-gamma".into()];
        // at the upgrade alpha holds the account (the seed finds its directory); beta and gamma hold fresher copies they
        // were never handed — planted
        f.listings.insert("ws-admin-alpha".into(), format!("{}\nother\n", a.id));
        f.listings.insert("ws-admin-gamma".into(), "codex-unknown\n".into());
        for (inst, text) in [("ws-admin-alpha", &in_alpha), ("ws-admin-beta", &in_beta), ("ws-admin-gamma", &in_gamma)] { f.files.insert((inst.into(), path.clone()), text.as_bytes().to_vec()); }
    }
    assert_eq!(s.freshest_login_file(&a, "auth.json").await.unwrap(), in_alpha, "the seed recorded alpha; beta and gamma are not asked");
    assert_eq!(s.accounts_handed().await.get(&a.id).cloned(), Some(vec!["alpha".to_string()]));
    let scope = format!("account:{}", a.id);
    assert_eq!(s.store.get_secret(&scope, "file:auth.json").unwrap().as_deref(), Some(in_alpha.as_str()));
    assert_eq!(s.store.get_secret(&scope, "file:auth.json.prev").unwrap().as_deref(), Some(stored.as_str()), "the replaced copy is kept");
    // a session in beta: recorded before anything else, so beta's own fresher copy is the one placed there
    s.account_session_env("beta", &a.id).await.unwrap();
    assert_eq!(s.accounts_handed().await.get(&a.id).cloned(), Some(vec!["alpha".to_string(), "beta".to_string()]));
    let there = |inst: &str| String::from_utf8(fake.lock().unwrap().files[&(inst.to_string(), path.clone())].clone()).unwrap();
    assert_eq!((there("ws-admin-beta"), there("ws-admin-gamma")), (in_beta.clone(), in_gamma.clone()));
    // gamma was never handed it: its copy is never taken, however fresh
    assert_eq!(s.freshest_login_file(&a, "auth.json").await.unwrap(), in_beta);
    // a fresher copy in a handed workspace, padded past the 256 KiB of a sign-in file, is not read
    let mut padded: serde_json::Value = serde_json::from_str(&codex(now - 10, now + 3500)).unwrap();
    padded["pad"] = serde_json::json!("x".repeat(300 << 10));
    fake.lock().unwrap().files.insert(("ws-admin-alpha".into(), path.clone()), padded.to_string().into_bytes());
    assert_eq!(s.freshest_login_file(&a, "auth.json").await.unwrap(), in_beta);
    // the seed runs once: a later listing changes nothing
    fake.lock().unwrap().listings.insert("ws-admin-gamma".into(), format!("{}\n", a.id));
    assert!(!s.accounts_handed().await[&a.id].contains(&"gamma".to_string()));
    // deleting the account forgets where it went
    s.account_delete(&a.id).unwrap();
    assert!(!s.accounts_handed().await.contains_key(&a.id));
}

/// The stored env of a workspace project loses the key of its External llm provider; an owner's server keeps it; the
/// URL and other values stay.
#[tokio::test]
async fn the_key_migration_rewrites_stored_project_env_but_not_an_owners_server() {
    let d = tmp();
    let fake = std::sync::Arc::new(std::sync::Mutex::new(FakeIncus::default()));
    let s = test_service(d.path(), fake_incus(d.path(), fake.clone()).await);
    let y = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../store/llm-external/manifest.yaml")).unwrap();
    s.store.upsert_app(&AppState { name: "llm-external".into(), manifest: serde_yaml_ng::from_str(&y).unwrap(), port: None, komodo_stack_id: None, installed_at: "t".into() }).unwrap();
    s.store.put_secret("app:llm-external", "LLM_EXTERNAL_URL", "https://llm.example").unwrap();
    s.store.put_secret("app:llm-external", "LLM_EXTERNAL_KEY", "k-invented-1").unwrap();
    add_project(&s, "alpha", 1);
    s.store.put_host(&serde_json::from_value(serde_json::json!({ "name": "srv", "created_at": "t" })).unwrap()).unwrap();
    for p in ["alpha", "srv"] {
        s.store.put_grant(&Grant { project: p.into(), capability: "llm".into(), app: "llm-external".into(), granted_at: "t".into() }).unwrap();
        for (k, v) in [("LLM_URL", "http://llm.gate"), ("OPENAI_API_KEY", "k-invented-1"), ("GEMINI_API_KEY", "k-invented-1")] { s.store.put_secret(&format!("project:{p}:llm"), k, v).unwrap(); }
    }
    assert_eq!(s.mask_gate_keys().await.unwrap(), vec!["alpha".to_string()]);
    let get = |scope: &str, k: &str| s.store.get_secret(scope, k).unwrap().unwrap();
    assert_eq!((get("project:alpha:llm", "OPENAI_API_KEY"), get("project:alpha:llm", "GEMINI_API_KEY"), get("project:alpha:llm", "LLM_URL")), ("gate".to_string(), "gate".to_string(), "http://llm.gate".to_string()));
    assert_eq!(get("project:srv:llm", "OPENAI_API_KEY"), "k-invented-1", "an owner's server has no gate");
    assert!(s.mask_gate_keys().await.unwrap().is_empty(), "the second run finds nothing");
}

/// An Antigravity archive stored before the allow-list carries the whole `.gemini` of some workspace — what is pushed
/// into a workspace is the cleaned one, unpacked without the archive's owners and modes.
#[tokio::test]
async fn an_antigravity_archive_is_cleaned_before_every_push() {
    let d = tmp();
    let fake = std::sync::Arc::new(std::sync::Mutex::new(FakeIncus::default()));
    let s = test_service(d.path(), fake_incus(d.path(), fake.clone()).await);
    add_project(&s, "alpha", 1);
    fake.lock().unwrap().running = vec!["ws-admin-alpha".into()];
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (p, data, mode) in [(".gemini/antigravity-cli/antigravity-oauth-token", &b"tok-invented"[..], 0o644), (".gemini/antigravity-cli/bin/language_server", b"\x7fELF", 0o755), (".gemini/antigravity-cli/installation_id", b"id-1", 0o644)] {
        let mut h = tar::Header::new_gnu(); h.set_mode(mode); h.set_size(data.len() as u64); h.set_uid(0); h.set_gid(0); h.set_mtime(1_790_000_000);
        b.append_data(&mut h, p, data).unwrap();
    }
    let dirty = b.into_inner().unwrap().finish().unwrap();
    let a = s.account_create(crate::accounts::AccountCreate { provider: "antigravity".into(), kind: "subscription".into(), label: "t".into(), env: Default::default(), files: [("home.tgz".to_string(), crate::accounts::b64std(&dirty))].into() }).unwrap();
    s.account_session_env("alpha", &a.id).await.unwrap();
    let f = fake.lock().unwrap();
    let (_, _, pushed) = f.pushed.iter().find(|(i, p, _)| i == "ws-admin-alpha" && p.ends_with("/home.tgz")).expect("the archive is pushed");
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(&pushed[..]));
    let names: Vec<String> = ar.entries().unwrap().map(|e| String::from_utf8_lossy(&e.unwrap().path_bytes()).to_string()).collect();
    assert_eq!(names, vec![".gemini/", ".gemini/antigravity-cli/", ".gemini/antigravity-cli/antigravity-oauth-token", ".gemini/antigravity-cli/installation_id"]);
    let unpack = f.execs.iter().map(|(_, c)| c.join(" ")).find(|c| c.contains("tar -xzf")).unwrap();
    assert!(unpack.contains("--no-same-owner --no-same-permissions") && unpack.contains("ln -sfn /home/coder/.gemini/config") && unpack.contains("chown -R 1000:1000"), "{unpack}");
}

// ---------- Findings of the independent review ----------

/// A fake Docker on `dir/docker.sock` (made before `test_service`) that knows no container and no network: enough for
/// the core to delete a project whose gate and networks are gone.
pub(crate) async fn fake_docker(dir: &std::path::Path) {
    use axum::response::IntoResponse;
    let l = tokio::net::UnixListener::bind(dir.join("docker.sock")).unwrap();
    let app = axum::Router::new().fallback(|| async { (axum::http::StatusCode::NOT_FOUND, axum::Json(serde_json::json!({ "message": "not found" }))).into_response() });
    tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
}

/// A Codex `auth.json` of ChatGPT account `account`, refreshed at `refreshed`, its access token expiring at `exp`.
fn codex_auth(account: &str, refreshed: u64, exp: u64) -> String {
    let jwt = |p: serde_json::Value| format!("eyJhbGciOiJub25lIn0.{}.sig", crate::accounts::b64std(&serde_json::to_vec(&p).unwrap()).trim_end_matches('=').replace('+', "-").replace('/', "_"));
    serde_json::json!({ "auth_mode": "chatgpt", "OPENAI_API_KEY": null, "tokens": { "id_token": jwt(serde_json::json!({ "https://api.openai.com/auth": { "chatgpt_account_id": account } })), "access_token": jwt(serde_json::json!({ "exp": exp })), "refresh_token": format!("rt-{refreshed}-invented"), "account_id": account }, "last_refresh": crate::accounts::rfc3339_utc(refreshed) }).to_string()
}

fn codex_account(s: &crate::service::Service, stored: &str) -> crate::accounts::Account {
    s.account_create(crate::accounts::AccountCreate { provider: "codex".into(), kind: "subscription".into(), label: "t".into(), env: Default::default(), files: [("auth.json".to_string(), stored.to_string())].into() }).unwrap()
}

/// The seed is per project: a workspace stopped when the map was first used is read the first time it is seen running
/// (its adapter resumed its conversations and refreshed the sign-in there by itself); a listing that fails seeds nothing
/// and is read again later; a workspace read once is not read again; a deleted project is forgotten everywhere, and one
/// made again under its name starts clean.
#[tokio::test]
async fn a_workspace_is_seeded_the_first_time_it_is_seen_running() {
    let d = tmp();
    fake_docker(d.path()).await;
    let fake = std::sync::Arc::new(std::sync::Mutex::new(FakeIncus::default()));
    let s = test_service(d.path(), fake_incus(d.path(), fake.clone()).await);
    s.set_test_provider_base(&crate::limits::tests::provider(Default::default()).await);
    for (i, p) in ["alpha", "beta", "gamma"].iter().enumerate() { add_project(&s, p, i as u8 + 1); }
    let now = crate::failover::now_secs();
    let stored = codex_auth("acc-1", now - 7200, now - 3600);
    let a = codex_account(&s, &stored);
    let path = format!("{}/{}/auth.json", crate::accounts::WS_DIR, a.id);
    let in_beta = codex_auth("acc-1", now - 60, now + 3000);
    {
        let mut f = fake.lock().unwrap();
        // at the first use only alpha runs; beta and gamma hold the account from before the upgrade
        f.running = vec!["ws-admin-alpha".into()];
        for inst in ["ws-admin-beta", "ws-admin-gamma"] { f.listings.insert(inst.into(), format!("{}\nother\n", a.id)); }
        f.files.insert(("ws-admin-beta".into(), path.clone()), in_beta.as_bytes().to_vec());
    }
    let handed = |p: &[&str]| p.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(s.freshest_login_file(&a, "auth.json").await.unwrap(), stored);
    assert!(s.accounts_handed().await.is_empty());
    assert_eq!(s.handed_seeded().unwrap(), std::collections::HashSet::from(["alpha".to_string()]));
    // beta starts: the first question after it reads its account directory, and its refreshed copy comes back
    fake.lock().unwrap().running.push("ws-admin-beta".into());
    assert_eq!(s.freshest_login_file(&a, "auth.json").await.unwrap(), in_beta);
    assert_eq!(s.accounts_handed().await.get(&a.id), Some(&handed(&["beta"])));
    // gamma starts, but its listing fails: not seeded, nothing recorded
    { let mut f = fake.lock().unwrap(); f.running.push("ws-admin-gamma".into()); f.exec_fails.insert("ws-admin-gamma".into()); }
    assert_eq!(s.accounts_handed().await.get(&a.id), Some(&handed(&["beta"])));
    assert!(!s.handed_seeded().unwrap().contains("gamma"));
    // read again once it answers, no sooner than HANDED_SEED_RETRY
    fake.lock().unwrap().exec_fails.clear();
    assert_eq!(s.accounts_handed().await.get(&a.id), Some(&handed(&["beta"])));
    s.handed_seed_retry_now();
    assert_eq!(s.accounts_handed().await.get(&a.id), Some(&handed(&["beta", "gamma"])));
    assert!(s.handed_seeded().unwrap().contains("gamma"));
    // every running project is seeded: no listing at all, whatever the workspaces list now
    fake.lock().unwrap().listings.insert("ws-admin-alpha".into(), format!("{}\n", a.id));
    let execs = fake.lock().unwrap().execs.len();
    assert_eq!(s.accounts_handed().await.get(&a.id), Some(&handed(&["beta", "gamma"])));
    assert_eq!(fake.lock().unwrap().execs.len(), execs);
    // deleting beta forgets it everywhere; made again under its name, its new workspace is read anew
    s.project_delete("beta").await.unwrap();
    assert_eq!(s.accounts_handed().await.get(&a.id), Some(&handed(&["gamma"])));
    assert!(!s.handed_seeded().unwrap().contains("beta"));
    add_project(&s, "beta", 2);
    fake.lock().unwrap().listings.insert("ws-admin-beta".into(), String::new());
    assert_eq!(s.accounts_handed().await.get(&a.id), Some(&handed(&["gamma"])));
    assert!(s.handed_seeded().unwrap().contains("beta"));
}

/// The flag of the one-time seed (before the seed was per project): the projects in the map then count as seeded — and
/// are written down at once — while any other project is read the first time its workspace is seen running.
#[tokio::test]
async fn the_flag_of_the_one_time_seed_counts_the_projects_in_the_map() {
    let d = tmp();
    let fake = std::sync::Arc::new(std::sync::Mutex::new(FakeIncus::default()));
    let s = test_service(d.path(), fake_incus(d.path(), fake.clone()).await);
    for (i, p) in ["alpha", "beta"].iter().enumerate() { add_project(&s, p, i as u8 + 1); }
    let now = crate::failover::now_secs();
    let (a, b) = (codex_account(&s, &codex_auth("acc-1", now, now)), codex_account(&s, &codex_auth("acc-2", now, now)));
    s.store.put_kv(crate::accounts::HANDED_KEY, &serde_json::json!({ a.id.clone(): ["alpha"] })).unwrap();
    s.store.put_kv(crate::accounts::HANDED_SEEDED_KEY, &serde_json::json!(true)).unwrap();
    {
        let mut f = fake.lock().unwrap();
        f.running = vec!["ws-admin-alpha".into(), "ws-admin-beta".into()];
        // alpha was read by the one-time seed: what it lists now is not believed
        f.listings.insert("ws-admin-alpha".into(), format!("{}\n{}\n", a.id, b.id));
        f.listings.insert("ws-admin-beta".into(), format!("{}\n", a.id));
    }
    let handed = s.accounts_handed().await;
    assert_eq!(handed.get(&a.id), Some(&vec!["alpha".to_string(), "beta".to_string()]));
    assert!(!handed.contains_key(&b.id), "{handed:?}");
    assert_eq!(s.store.get_kv(crate::accounts::HANDED_SEEDED_PROJECTS_KEY).unwrap(), Some(serde_json::json!(["alpha", "beta"])));
}

/// D: a map of handed accounts that cannot be read is unknown to its readers — "handed nowhere" — and an error to its
/// writers: a session start, the forgetting of a deleted project and the seed write nothing over it, an account deletion
/// goes on and leaves it as it is.
#[tokio::test]
async fn a_map_of_handed_accounts_that_cannot_be_read_is_never_written_over() {
    let d = tmp();
    let fake = std::sync::Arc::new(std::sync::Mutex::new(FakeIncus::default()));
    let s = test_service(d.path(), fake_incus(d.path(), fake.clone()).await);
    for (i, p) in ["alpha", "beta"].iter().enumerate() { add_project(&s, p, i as u8 + 1); }
    let now = crate::failover::now_secs();
    let a = codex_account(&s, &codex_auth("acc-1", now, now));
    // a list of projects was expected; the flag of the one-time seed makes the seed read the map too
    let bad = serde_json::json!({ a.id.clone(): "alpha" });
    s.store.put_kv(crate::accounts::HANDED_KEY, &bad).unwrap();
    s.store.put_kv(crate::accounts::HANDED_SEEDED_KEY, &serde_json::json!(true)).unwrap();
    {
        let mut f = fake.lock().unwrap();
        f.running = vec!["ws-admin-alpha".into(), "ws-admin-beta".into()];
        f.listings.insert("ws-admin-beta".into(), format!("{}\n", a.id));
    }
    assert!(s.accounts_handed().await.is_empty(), "unknown is handed nowhere");
    assert!(s.account_session_env("beta", &a.id).await.is_err());
    assert!(s.handed_forget_project("alpha").is_err());
    assert!(s.handed_seeded().is_err());
    assert_eq!(s.store.get_kv(crate::accounts::HANDED_KEY).unwrap(), Some(bad.clone()));
    assert_eq!(s.store.get_kv(crate::accounts::HANDED_SEEDED_PROJECTS_KEY).unwrap(), None, "nothing counted as seeded");
    s.account_delete(&a.id).unwrap();
    assert!(s.account(&a.id).is_err());
    assert_eq!(s.store.get_kv(crate::accounts::HANDED_KEY).unwrap(), Some(bad));
}

/// An Antigravity archive stored before the allow-list may carry the CLI's `bin/` past the cap of a pulled archive: it is
/// cleaned all the same, and the cleaned one is written back into the store once — not as a replaced copy, so the store
/// no longer holds the executables — and not again.
#[tokio::test]
async fn a_stored_antigravity_archive_is_cleaned_and_written_back_once() {
    let d = tmp();
    let fake = std::sync::Arc::new(std::sync::Mutex::new(FakeIncus::default()));
    let s = test_service(d.path(), fake_incus(d.path(), fake.clone()).await);
    add_project(&s, "alpha", 1);
    fake.lock().unwrap().running = vec!["ws-admin-alpha".into()];
    let dirty = crate::accounts::copied_sign_in_tests::agy_archive_with_bin(70 << 20);
    let a = s.account_create(crate::accounts::AccountCreate { provider: "antigravity".into(), kind: "subscription".into(), label: "t".into(), env: Default::default(), files: [("home.tgz".to_string(), crate::accounts::b64std(&dirty))].into() }).unwrap();
    let scope = format!("account:{}", a.id);
    let cleanings = || s.store.recent_events(500).unwrap().iter().filter(|e| e.message.contains("in the storage was cleaned")).count();
    s.account_session_env("alpha", &a.id).await.unwrap();
    let stored = s.store.get_secret(&scope, "file:home.tgz").unwrap().unwrap();
    let cleaned = crate::accounts::b64std_decode(&stored).unwrap();
    assert!(cleaned.len() < 4 << 10, "{}", cleaned.len());
    let names: Vec<String> = tar::Archive::new(flate2::read::GzDecoder::new(&cleaned[..])).entries().unwrap().map(|e| String::from_utf8_lossy(&e.unwrap().path_bytes()).to_string()).collect();
    assert_eq!(names, vec![".gemini/", ".gemini/antigravity-cli/", ".gemini/antigravity-cli/antigravity-oauth-token", ".gemini/antigravity-cli/installation_id"]);
    assert_eq!(fake.lock().unwrap().pushed.last().map(|p| p.2.clone()), Some(cleaned.clone()), "the cleaned archive is what goes into the workspace");
    assert!(s.store.get_secret(&scope, "file:home.tgz.prev").unwrap().is_none());
    assert_eq!(cleanings(), 1);
    s.account_session_env("alpha", &a.id).await.unwrap();
    assert_eq!((cleanings(), s.store.get_secret(&scope, "file:home.tgz").unwrap().unwrap()), (1, stored), "written back once, not again");
}

/// An account made from a project gate copied the project's `llm` variables, the provider's real key among them: the
/// migration puts the placeholder there too, a new import gets it at once, and an import from an owner's server (no
/// gate there: the provider's own address and key) is refused. An account of another provider, and a `gate` account
/// that points straight at a provider, are not touched; a second run changes nothing.
#[tokio::test]
async fn accounts_made_from_a_gate_lose_the_provider_key() {
    let d = tmp();
    let fake = std::sync::Arc::new(std::sync::Mutex::new(FakeIncus::default()));
    let s = test_service(d.path(), fake_incus(d.path(), fake.clone()).await);
    let y = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../store/llm-external/manifest.yaml")).unwrap();
    s.store.upsert_app(&AppState { name: "llm-external".into(), manifest: serde_yaml_ng::from_str(&y).unwrap(), port: None, komodo_stack_id: None, installed_at: "t".into() }).unwrap();
    s.store.put_secret("app:llm-external", "LLM_EXTERNAL_URL", "https://llm.example").unwrap();
    s.store.put_secret("app:llm-external", "LLM_EXTERNAL_KEY", "k-invented-1").unwrap();
    add_project(&s, "alpha", 1);
    s.store.put_host(&serde_json::from_value(serde_json::json!({ "name": "srv", "created_at": "t" })).unwrap()).unwrap();
    let gate_env = [("LLM_URL", "http://llm.gate"), ("OPENAI_BASE_URL", "http://llm.gate/v1"), ("OPENAI_API_KEY", "k-invented-1"), ("ANTHROPIC_AUTH_TOKEN", "k-invented-1")];
    for (k, v) in gate_env { s.store.put_secret("project:alpha:llm", k, v).unwrap(); }
    for (k, v) in [("OPENAI_BASE_URL", "https://llm.example/v1"), ("OPENAI_API_KEY", "k-invented-1")] { s.store.put_secret("project:srv:llm", k, v).unwrap(); }
    let create = |provider: &str, kind: &str, env: &[(&str, &str)]| s.account_create(crate::accounts::AccountCreate { provider: provider.into(), kind: kind.into(), label: "t".into(), env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), files: Default::default() }).unwrap();
    // made before the placeholder: the project's variables as they were
    let old = create("gate", "proxy", &gate_env);
    let direct = create("gate", "proxy", &[("OPENAI_BASE_URL", "https://llm.example/v1"), ("OPENAI_API_KEY", "k-invented-1")]);
    let own = create("openai", "api_key", &[("OPENAI_API_KEY", "k-invented-1")]);
    let get = |id: &str, k: &str| s.store.get_secret(&format!("account:{id}"), k).unwrap().unwrap();
    let placeholder = crate::service::GATE_KEY_PLACEHOLDER;
    // a new import from a project whose stored variables still hold the key
    let new = s.account_import(crate::accounts::AccountImport { provider: "gate".into(), project: "alpha".into(), label: None, dir: None, pty: None }).await.unwrap();
    assert_eq!((get(&new.id, "OPENAI_API_KEY"), get(&new.id, "ANTHROPIC_AUTH_TOKEN"), get(&new.id, "OPENAI_BASE_URL")), (placeholder.to_string(), placeholder.to_string(), "http://llm.gate/v1".to_string()));
    assert!(s.account_import(crate::accounts::AccountImport { provider: "gate".into(), project: "srv".into(), label: None, dir: None, pty: None }).await.unwrap_err().to_string().contains("has no gate"));
    // the migration
    s.mask_gate_keys().await.unwrap();
    assert_eq!((get(&old.id, "OPENAI_API_KEY"), get(&old.id, "ANTHROPIC_AUTH_TOKEN"), get(&old.id, "LLM_URL")), (placeholder.to_string(), placeholder.to_string(), "http://llm.gate".to_string()));
    assert_eq!(get(&direct.id, "OPENAI_API_KEY"), "k-invented-1", "points straight at a provider");
    assert_eq!(get(&own.id, "OPENAI_API_KEY"), "k-invented-1", "another provider's account");
    let (env, _) = s.account_session_env("alpha", &old.id).await.unwrap();
    assert_eq!(env.get("OPENAI_API_KEY").map(String::as_str), Some(placeholder), "what a session gets");
    let masked = || s.store.recent_events(500).unwrap().iter().filter(|e| e.message.contains("in the gate account was replaced")).count();
    assert_eq!(masked(), 1);
    assert!(s.mask_gate_keys().await.unwrap().is_empty());
    assert_eq!(masked(), 1, "the second run finds nothing");
}

/// A provider key that is the placeholder itself rewrites nothing: before, the migration rewrote it on every start.
#[test]
fn a_provider_key_equal_to_the_placeholder_rewrites_nothing() {
    let placeholder = crate::service::GATE_KEY_PLACEHOLDER;
    let grants = vec![Grant { project: "alpha".into(), capability: "llm".into(), app: "llm-external".into(), granted_at: "t".into() }];
    let keys = std::collections::HashMap::from([("llm-external".to_string(), placeholder.to_string())]);
    let stored = |_: &str| vec![("OPENAI_API_KEY".to_string(), placeholder.to_string()), ("OPENAI_BASE_URL".to_string(), "http://llm.gate/v1".to_string())];
    assert!(crate::service::gate_key_rewrites(&grants, &keys, &|_| true, &stored).is_empty());
    let a: crate::accounts::Account = serde_json::from_value(serde_json::json!({ "id": "gate-1", "provider": "gate", "kind": "proxy", "label": "t", "created_at": "t" })).unwrap();
    assert_eq!(crate::service::gate_account_rewrites(&[a.clone()], &keys, &stored), (vec![], vec![]));
    // with a real key: the account's key variable, the URL left
    let keys = std::collections::HashMap::from([("llm-external".to_string(), "k-invented-1".to_string())]);
    let stored = |_: &str| vec![("OPENAI_API_KEY".to_string(), "k-invented-1".to_string()), ("OPENAI_BASE_URL".to_string(), "http://llm.gate/v1".to_string())];
    assert_eq!(crate::service::gate_account_rewrites(&[a], &keys, &stored), (vec![("gate-1".to_string(), "OPENAI_API_KEY".to_string())], vec![]));
}

/// The three most recent replaced copies of a sign-in file are kept (`.prev`, `.prev2`, `.prev3`) and the oldest goes;
/// the same for the Antigravity archive.
#[tokio::test]
async fn the_last_three_replaced_sign_in_copies_are_kept() {
    let d = tmp();
    let fake = std::sync::Arc::new(std::sync::Mutex::new(FakeIncus::default()));
    let s = test_service(d.path(), fake_incus(d.path(), fake.clone()).await);
    s.set_test_provider_base(&crate::limits::tests::provider(Default::default()).await);
    add_project(&s, "alpha", 1);
    fake.lock().unwrap().running = vec!["ws-admin-alpha".into()];
    let now = crate::failover::now_secs();
    let copies: Vec<String> = (0..5).map(|i| codex_auth("acc-1", now - 7200 + i * 60, now + 7200 + i * 60)).collect();
    let a = codex_account(&s, &copies[0]);
    s.account_session_env("alpha", &a.id).await.unwrap();
    let path = format!("{}/{}/auth.json", crate::accounts::WS_DIR, a.id);
    for c in &copies[1..] {
        fake.lock().unwrap().files.insert(("ws-admin-alpha".into(), path.clone()), c.as_bytes().to_vec());
        assert_eq!(&s.freshest_login_file(&a, "auth.json").await.unwrap(), c);
    }
    let scope = format!("account:{}", a.id);
    let get = |k: &str| s.store.get_secret(&scope, k).unwrap();
    assert_eq!((get("file:auth.json.prev"), get("file:auth.json.prev2"), get("file:auth.json.prev3")), (Some(copies[3].clone()), Some(copies[2].clone()), Some(copies[1].clone())));
    let keys = s.store.list_secret_keys(&scope).unwrap();
    assert!(!keys.iter().any(|k| k.contains("prev4")) && !keys.iter().any(|k| get(k).as_deref() == Some(copies[0].as_str())), "{keys:?}");
    for v in ["h1", "h2", "h3", "h4"] { s.keep_replaced(&scope, "home.tgz", v).unwrap(); }
    assert_eq!((get("file:home.tgz.prev"), get("file:home.tgz.prev2"), get("file:home.tgz.prev3")), (Some("h4".into()), Some("h3".into()), Some("h2".into())));
}

/// A sign-in copy from a workspace is parsed within a small value budget: one padded with a flood of values is not taken,
/// however fresh; one within the budget is.
#[tokio::test]
async fn a_sign_in_copy_over_the_value_budget_is_not_taken() {
    let d = tmp();
    let fake = std::sync::Arc::new(std::sync::Mutex::new(FakeIncus::default()));
    let s = test_service(d.path(), fake_incus(d.path(), fake.clone()).await);
    s.set_test_provider_base(&crate::limits::tests::provider(std::sync::Arc::new(std::sync::Mutex::new(crate::limits::tests::Fake { people: true, ..Default::default() }))).await);
    add_project(&s, "alpha", 1);
    fake.lock().unwrap().running = vec!["ws-admin-alpha".into()];
    let now = crate::failover::now_secs();
    let creds = |expires: u64, pad: usize| serde_json::json!({ "claudeAiOauth": { "accessToken": format!("at-{pad}-invented"), "refreshToken": format!("rt-{pad}-invented"), "expiresAt": expires * 1000, "scopes": ["user:inference"] }, "pad": vec![0; pad] }).to_string();
    let stored = creds(now + 3600, 0);
    let a = s.account_create(crate::accounts::AccountCreate { provider: "claude".into(), kind: "subscription".into(), label: "t".into(), env: Default::default(), files: [(".credentials.json".to_string(), stored.clone())].into() }).unwrap();
    s.account_session_env("alpha", &a.id).await.unwrap();
    let path = format!("{}/{}/.credentials.json", crate::accounts::WS_DIR, a.id);
    let flood = creds(now + 7200, crate::accounts::LOGIN_JSON_NODES_MAX);
    assert!(flood.len() < crate::incus::PULL_LOGIN_MAX);
    fake.lock().unwrap().files.insert(("ws-admin-alpha".into(), path.clone()), flood.into_bytes());
    assert_eq!(s.freshest_login_file(&a, ".credentials.json").await.unwrap(), stored);
    let fits = creds(now + 7200, 1000);
    fake.lock().unwrap().files.insert(("ws-admin-alpha".into(), path), fits.clone().into_bytes());
    // (of the file only the sign-in itself is taken: signins.rs `login_for`)
    let only: serde_json::Value = serde_json::from_str(&fits).unwrap();
    assert_eq!(s.freshest_login_file(&a, ".credentials.json").await.unwrap(), serde_json::json!({ "claudeAiOauth": only["claudeAiOauth"] }).to_string());
}


/// What two processes of the core share in kv: a change of one is never lost under the other's, and what one hands the
/// other is taken once.
#[test]
fn a_document_of_kv_is_changed_whole_and_taken_once() {
    use std::collections::BTreeMap;
    let d = tmp();
    let open = || Store::open(&d.path().join("cloudd.db"), &d.path().join("age.key")).unwrap();
    let stores: Vec<Store> = (0..4).map(|_| open()).collect();
    std::thread::scope(|sc| for (i, s) in stores.iter().enumerate() {
        // a busy disk makes one writer wait for the others longer than SQLite does (five seconds): then nothing was changed, and it asks again
        sc.spawn(move || for n in 0..25 { while let Err(e) = s.update_kv("doc", |v: &mut BTreeMap<String, u32>| { v.insert(format!("{i}-{n}"), n); }) { assert!(format!("{e:#}").contains("locked"), "{e:#}"); } });
    });
    let s = open();
    assert_eq!(s.update_kv("doc", |v: &mut BTreeMap<String, u32>| v.len()).unwrap(), 100);
    // nothing changed: nothing is written
    let at = s.kv_changed_at("doc").unwrap();
    s.update_kv("doc", |v: &mut BTreeMap<String, u32>| { v.remove("no such"); }).unwrap();
    assert_eq!(s.kv_changed_at("doc").unwrap(), at);
    // emptied: gone; unreadable: begun anew
    s.update_kv("one", |v: &mut Option<u32>| *v = Some(1)).unwrap();
    s.update_kv("one", |v: &mut Option<u32>| *v = None).unwrap();
    assert_eq!(s.get_kv_raw("one").unwrap(), None);
    s.put_kv("doc", &serde_json::json!("words")).unwrap();
    assert_eq!(s.update_kv("doc", |v: &mut BTreeMap<String, u32>| v.len()).unwrap(), 0);
    // taken only as it is, by one of those who try, however its keys were written
    let v = serde_json::json!({ "b": 1, "a": [2] });
    s.put_kv("ask", &v).unwrap();
    assert!(!s.delete_kv_if("ask", &serde_json::json!({ "b": 1 })).unwrap() && s.get_kv("ask").unwrap().is_some());
    let took: usize = std::thread::scope(|sc| stores.iter().map(|s| { let v = v.clone(); sc.spawn(move || s.delete_kv_if("ask", &v).unwrap() as usize) }).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).sum());
    assert_eq!((took, s.get_kv("ask").unwrap()), (1, None));
}

/// `cloudd ws-net …`: a mode is only ever tried for a time that is given; without words — `show`.
#[test]
fn the_commands_of_a_trial() {
    use clap::Parser;
    let parse = |line: &str| crate::Cli::try_parse_from(line.split(' ')).map(|c| match c.cmd {
        crate::Cmd::WsNet { cmd } => match cmd {
            None | Some(crate::WsNetCmd::Show { mode: None }) => "show".to_string(),
            Some(crate::WsNetCmd::Enforce { time }) => format!("enforce {time}"),
            Some(crate::WsNetCmd::Report { time }) => format!("report {time}"),
            Some(crate::WsNetCmd::Off { time }) => format!("off {time}"),
            Some(crate::WsNetCmd::Keep) => "keep".into(),
            Some(crate::WsNetCmd::Back) => "back".into(),
            _ => "other".into(),
        },
        _ => "another command".into(),
    }).ok();
    for (line, is) in [("cloudd ws-net", "show"), ("cloudd ws-net show", "show"), ("cloudd ws-net enforce --for 15m", "enforce 15m"), ("cloudd ws-net report --for 2h", "report 2h"), ("cloudd ws-net off --for 90s", "off 90s"), ("cloudd ws-net keep", "keep"), ("cloudd ws-net back", "back"), ("cloudd ws-net remove", "other")] { assert_eq!(parse(line).as_deref(), Some(is), "{line}"); }
    for line in ["cloudd ws-net enforce", "cloudd ws-net enforce 15m", "cloudd ws-net off", "cloudd ws-net keep --for 15m"] { assert_eq!(parse(line), None, "{line}"); }
    for (w, secs) in [("15m", Some(900)), ("1h30m", Some(5400)), ("90s", Some(90)), ("24h", Some(86_400)), ("15", Some(900)), ("soon", None), ("", None)] { assert_eq!(crate::login_api::parse_ttl(w), secs, "{w}"); }
}
