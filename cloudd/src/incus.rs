//! Minimal Incus REST API client over the unix socket: project networks and reading instances.
//! Workspaces are created by Coder (via the lxc/incus provider), the core touches only networks and
//! reads state.

use anyhow::{anyhow, Context, Result};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper_util::client::legacy::Client;
use hyperlocal::{UnixClientExt, UnixConnector, Uri};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::path::PathBuf;

// Caps of `file_pull_max` by what is read from a workspace.
/// `/etc/cloudos/env.sh`, the adapter's unit, token and policy files and other small config.
pub const PULL_CONFIG_MAX: usize = 1 << 20;
/// A sign-in file of an account (`.credentials.json`, `auth.json`, `config.toml`) — the reads in accounts.rs.
pub const PULL_LOGIN_MAX: usize = 256 << 10;
/// The archive of an Antigravity home directory.
pub const PULL_ARCHIVE_MAX: usize = 64 << 20;
/// A workspace file in the Files window.
pub const PULL_FILES_MAX: usize = 256 << 20;
/// The output of a command run inside a workspace by `exec`: directory listings, hook output, checksums.
pub const EXEC_OUTPUT_MAX: usize = 8 << 20;

/// How long one `file_pull_max` may take: 15 s plus a second per MiB of its cap (Incus reads a local dataset — far
/// faster than that; the time is there for a file that never ends).
pub fn pull_timeout(cap: usize) -> std::time::Duration {
    std::time::Duration::from_secs(15 + (cap >> 20) as u64)
}

#[derive(Clone)]
pub struct Incus {
    socket: PathBuf,
    client: Client<UnixConnector, Full<Bytes>>,
}

#[derive(Debug, serde::Deserialize)]
struct Envelope {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    status_code: u16,
    #[serde(default)]
    error: String,
    #[serde(default)]
    metadata: Value,
}

impl Incus {
    pub fn new(socket: PathBuf) -> Self {
        Self { socket, client: Client::unix() }
    }

    /// One request and its answer, an error answer as an error; an async operation is not waited for.
    async fn envelope(&self, method: &str, path: &str, body: Option<Value>) -> Result<Envelope> {
        let uri: hyper::Uri = Uri::new(&self.socket, path).into();
        let req = hyper::Request::builder()
            .method(method)
            .uri(uri)
            .header("Content-Type", "application/json")
            .body(Full::new(Bytes::from(body.map(|b| b.to_string()).unwrap_or_default())))?;
        let resp = self.client.request(req).await.with_context(|| format!("incus {method} {path}"))?;
        let status = resp.status();
        let bytes = resp.into_body().collect().await?.to_bytes();
        let env: Envelope = serde_json::from_slice(&bytes).with_context(|| said!("incus {path}: not JSON: {}", String::from_utf8_lossy(&bytes)))?;
        if env.kind == "error" || status.is_client_error() || status.is_server_error() {
            return Err(anyhow!("incus {method} {path}: {} ({})", env.error, if env.status_code > 0 { env.status_code } else { status.as_u16() }));
        }
        Ok(env)
    }

    async fn call<T: DeserializeOwned>(&self, method: &str, path: &str, body: Option<Value>) -> Result<T> {
        let env = self.envelope(method, path, body).await?;
        if env.kind == "async" {
            // wait for the operation
            let op_id = env.metadata.get("id").and_then(|v| v.as_str()).ok_or_else(|| anyhow!(said!("incus: async without an id")))?.to_string();
            let done: Envelope = self.call_raw("GET", &format!("/1.0/operations/{op_id}/wait?timeout=120")).await?;
            let st = done.metadata.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if st != "Success" {
                return Err(anyhow!("incus operation {op_id}: {} — {}", st, done.metadata.get("err").and_then(|v| v.as_str()).unwrap_or("")));
            }
            return serde_json::from_value(done.metadata).map_err(Into::into);
        }
        serde_json::from_value(env.metadata).map_err(Into::into)
    }
    async fn call_raw(&self, method: &str, path: &str) -> Result<Envelope> {
        let uri: hyper::Uri = Uri::new(&self.socket, path).into();
        let req = hyper::Request::builder().method(method).uri(uri).body(Full::new(Bytes::new()))?;
        let resp = self.client.request(req).await?;
        let bytes = resp.into_body().collect().await?.to_bytes();
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub async fn ping(&self) -> Result<String> {
        let v: Value = self.call("GET", "/1.0", None).await?;
        Ok(v.get("environment").and_then(|e| e.get("server_version")).and_then(|v| v.as_str()).unwrap_or("?").to_string())
    }

    pub async fn network_exists(&self, name: &str) -> Result<bool> {
        match self.call::<Value>("GET", &format!("/1.0/networks/{name}"), None).await {
            Ok(_) => Ok(true),
            Err(e) if e.to_string().contains("(404)") || e.to_string().contains("not found") => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// A network as Incus describes it (`managed`, `config`, …); None — there is none of that name. Incus lists the host's
    /// interfaces it does not manage too (`managed: false`).
    pub async fn network(&self, name: &str) -> Result<Option<Value>> {
        match self.call::<Value>("GET", &format!("/1.0/networks/{name}"), None).await {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.to_string().contains("(404)") || e.to_string().contains("not found") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Managed project bridge: `ipv4.address=<gw>/24`, NAT, no IPv6 (as in the spike).
    pub async fn ensure_network(&self, name: &str, gateway_cidr: &str, dhcp_range: &str) -> Result<()> {
        if self.network_exists(name).await? {
            return Ok(());
        }
        let body = json!({
            "name": name, "type": "bridge",
            "description": "Cloud OS project network (managed by cloudd)",
            "config": {
                "ipv4.address": gateway_cidr, "ipv4.nat": "true", "ipv6.address": "none",
                // the addresses .240–.254 are reserved for the gate (Docker macvlan) — DHCP does
                // not hand them out
                "ipv4.dhcp.ranges": dhcp_range,
            }
        });
        self.call::<Value>("POST", "/1.0/networks", Some(body)).await?;
        Ok(())
    }

    /// PATCH of the network configuration (e.g. `raw.dnsmasq` for
    /// `*.gate`).
    pub async fn patch_network(&self, name: &str, config: Value) -> Result<()> {
        let current: Value = self.call("GET", &format!("/1.0/networks/{name}"), None).await?;
        let mut cfg = current.get("config").cloned().unwrap_or_else(|| json!({}));
        let mut changed = false;
        if let (Some(dst), Some(src)) = (cfg.as_object_mut(), config.as_object()) {
            for (k, v) in src {
                if dst.get(k) != Some(v) {
                    dst.insert(k.clone(), v.clone());
                    changed = true;
                }
            }
        }
        if changed {
            self.call::<Value>("PATCH", &format!("/1.0/networks/{name}"), Some(json!({ "config": cfg }))).await?;
        }
        Ok(())
    }

    pub async fn delete_network(&self, name: &str) -> Result<()> {
        if !self.network_exists(name).await? {
            return Ok(());
        }
        self.call::<Value>("DELETE", &format!("/1.0/networks/{name}"), None).await?;
        Ok(())
    }

    pub async fn instance_running(&self, name: &str) -> Result<bool> {
        match self.call::<Value>("GET", &format!("/1.0/instances/{name}"), None).await {
            Ok(v) => Ok(v.get("status").and_then(|s| s.as_str()) == Some("Running")),
            Err(e) if e.to_string().contains("(404)") || e.to_string().contains("not found") => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Write a file into the instance (`POST /1.0/instances/{name}/files?path=`), creating
    /// directories.
    pub async fn file_push(&self, instance: &str, path: &str, content: &[u8], mode: u32) -> Result<()> {
        if let Some(dir) = std::path::Path::new(path).parent() {
            self.exec(instance, &["mkdir", "-p", &dir.to_string_lossy()]).await?;
        }
        self.file_write(instance, path, content, mode).await
    }

    /// `file_push` into a directory that is there: no command is run in the instance.
    pub(crate) async fn file_write(&self, instance: &str, path: &str, content: &[u8], mode: u32) -> Result<()> {
        let uri: hyper::Uri = Uri::new(&self.socket, &format!("/1.0/instances/{instance}/files?path={}", urlenc(path))).into();
        let req = hyper::Request::builder()
            .method("POST")
            .uri(uri)
            .header("Content-Type", "application/octet-stream")
            .header("X-Incus-type", "file")
            // with a leading zero: Incus parses the header with base auto-detection, and "644" without the zero is decimal 644
            // (= 0o1204)
            .header("X-Incus-mode", format!("{mode:04o}"))
            .header("X-Incus-uid", "0")
            .header("X-Incus-gid", "0")
            .header("X-Incus-write", "overwrite")
            .body(Full::new(Bytes::copy_from_slice(content)))?;
        let resp = self.client.request(req).await.with_context(|| format!("incus file push {instance}:{path}"))?;
        let status = resp.status();
        let bytes = resp.into_body().collect().await?.to_bytes();
        if !status.is_success() {
            return Err(anyhow!("incus file push {instance}:{path}: {} {}", status, String::from_utf8_lossy(&bytes)));
        }
        Ok(())
    }

    /// Read a file from the instance (`GET /1.0/instances/{name}/files?path=`), no larger than `cap` and within
    /// `pull_timeout(cap)`: what lies in a workspace is chosen by whoever holds root in it — a huge file, or a FIFO that
    /// never ends, must not hold the core's memory or its task. A declared `Content-Length` above the cap is refused
    /// before the body is read. A cap above `agentd::BIG_READ_ABOVE` (a file of the Files window, an Antigravity
    /// archive) waits for a permit of the big reads first; the wait does not count against the pull's own time.
    pub async fn file_pull_max(&self, instance: &str, path: &str, cap: usize) -> Result<Vec<u8>> {
        let _permit = crate::agentd::big_read_permit(cap, crate::agentd::BIG_READ_WAIT).await?;
        self.file_pull_within(instance, path, cap, pull_timeout(cap)).await
    }

    async fn file_pull_within(&self, instance: &str, path: &str, cap: usize, limit: std::time::Duration) -> Result<Vec<u8>> {
        match tokio::time::timeout(limit, self.file_pull_inner(instance, path, cap)).await {
            Ok(r) => r,
            Err(_) => Err(anyhow!(said!("incus file pull {instance}:{path}: the file was not read in {:.1} s", limit.as_secs_f32()))),
        }
    }

    async fn file_pull_inner(&self, instance: &str, path: &str, cap: usize) -> Result<Vec<u8>> {
        let uri: hyper::Uri = Uri::new(&self.socket, &format!("/1.0/instances/{instance}/files?path={}", urlenc(path))).into();
        let req = hyper::Request::builder().method("GET").uri(uri).body(Full::new(Bytes::new()))?;
        let resp = self.client.request(req).await.with_context(|| format!("incus file pull {instance}:{path}"))?;
        let status = resp.status();
        let is_dir = resp.headers().get("X-Incus-type").and_then(|v| v.to_str().ok()) == Some("directory");
        let declared = declared_length(resp.headers());
        if status.is_success() && is_dir {
            return Err(anyhow!(said!("{path}: this is a directory")));
        }
        // an error answer is Incus's own JSON: a small cap is enough for its text
        let cap = if status.is_success() { cap } else { cap.min(64 << 10) };
        let bytes = match crate::agentd::collect_capped(resp.into_body().into_data_stream(), declared, cap).await {
            Ok(b) => b,
            Err(crate::agentd::BodyError::TooLarge) => return Err(anyhow!(said!("{path}: the file is over the limit of {}", crate::agentd::cap_text(cap)))),
            Err(crate::agentd::BodyError::Read(e)) => return Err(anyhow!("incus file pull {instance}:{path}: {e}")),
        };
        if !status.is_success() {
            return Err(anyhow!("incus file pull {instance}:{path}: {} {}", status, String::from_utf8_lossy(&bytes)));
        }
        Ok(bytes)
    }

    /// Run a command in the instance without a websocket; returns stdout
    /// (record-output). The output is chosen by whoever holds the workspace, so it is read up to `EXEC_OUTPUT_MAX`:
    /// above that the command fails and the rest stays unread.
    ///
    /// With `record-output` Incus writes the whole stdout and stderr of the command into files on the HOST
    /// (`/1.0/instances/<name>/logs/exec_<operation>.stdout|stderr`), whatever the core reads of them. So after every run —
    /// success, failure, output above the cap — both files are deleted, and a command still running when the wait of
    /// `EXEC_WAIT_SECS` ends has its operation cancelled (`DELETE /1.0/operations/<id>`, which kills it) and its files
    /// deleted too. This is best effort: Incus may refuse to cancel, and a file deleted while the command still writes
    /// keeps its blocks until the command ends. The complete fix is an exec in websocket mode, where the core reads the
    /// streams itself with caps and nothing is written on the host — future work.
    pub async fn exec(&self, instance: &str, cmd: &[&str]) -> Result<String> {
        self.exec_within(instance, cmd, EXEC_WAIT_SECS).await
    }

    /// `exec` with a wait of its own; a command that does not end in it is cancelled.
    pub(crate) async fn exec_within(&self, instance: &str, cmd: &[&str], wait_secs: u64) -> Result<String> {
        let body = json!({ "command": cmd, "wait-for-websocket": false, "record-output": true, "interactive": false });
        let env = self.envelope("POST", &format!("/1.0/instances/{instance}/exec"), Some(body)).await?;
        // the operation of the command: in the answer itself, or (as Incus does it) once waited for
        let (op, op_id) = if env.kind == "async" {
            let op_id = env.metadata.get("id").and_then(|v| v.as_str()).ok_or_else(|| anyhow!(said!("incus: async without an id")))?.to_string();
            let wait_path = format!("/1.0/operations/{op_id}/wait?timeout={wait_secs}");
            let done = match tokio::time::timeout(std::time::Duration::from_secs(wait_secs + 15), self.call_raw("GET", &wait_path)).await { Ok(Ok(d)) if d.kind != "error" => d.metadata, _ => Value::Null };
            match done.get("status").and_then(|v| v.as_str()).unwrap_or("") {
                "Success" => (done, Some(op_id)),
                st @ ("Failure" | "Cancelled") => {
                    self.drop_exec_output(instance, &exec_output_paths(instance, Some(&op_id), &done)).await;
                    return Err(anyhow!("incus operation {op_id}: {st} — {}", cut_output(done.get("err").and_then(|v| v.as_str()).unwrap_or(""))));
                }
                // still running when the wait ended (or the wait itself failed): the command would keep running and
                // writing its output on the host
                _ => {
                    self.cancel_operation(&op_id).await;
                    self.drop_exec_output(instance, &exec_output_paths(instance, Some(&op_id), &Value::Null)).await;
                    return Err(anyhow!(said!("incus exec {instance} {:?}: the command did not end in {wait_secs} s — operation {op_id} was cancelled", cmd)));
                }
            }
        } else {
            (env.metadata, None)
        };
        let read = self.read_exec_output(instance, cmd, &op).await;
        self.drop_exec_output(instance, &exec_output_paths(instance, op_id.as_deref(), &op)).await;
        let out = read?;
        let code = op.pointer("/metadata/return").and_then(|v| v.as_i64()).unwrap_or(0);
        if code != 0 {
            return Err(anyhow!(said!("incus exec {instance} {:?}: code {code}: {}", cmd, cut_output(&out))));
        }
        Ok(out)
    }

    /// The recorded stdout of a finished command, up to `EXEC_OUTPUT_MAX`.
    async fn read_exec_output(&self, instance: &str, cmd: &[&str], op: &Value) -> Result<String> {
        let Some(p) = op.pointer("/metadata/output/1").and_then(|v| v.as_str()) else { return Ok(String::new()) };
        let uri: hyper::Uri = Uri::new(&self.socket, p).into();
        let req = hyper::Request::builder().method("GET").uri(uri).body(Full::new(Bytes::new()))?;
        let resp = self.client.request(req).await?;
        let declared = declared_length(resp.headers());
        match crate::agentd::collect_capped(resp.into_body().into_data_stream(), declared, EXEC_OUTPUT_MAX).await {
            Ok(b) => Ok(String::from_utf8_lossy(&b).into_owned()),
            Err(crate::agentd::BodyError::TooLarge) => Err(anyhow!(said!("incus exec {instance} {:?}: the output of the command is over the limit of {}", cmd, crate::agentd::cap_text(EXEC_OUTPUT_MAX)))),
            Err(crate::agentd::BodyError::Read(e)) => Err(anyhow!(said!("incus exec {instance} {:?}: the output of the command was not read: {e}", cmd))),
        }
    }

    /// Delete the files Incus recorded a command's output in; best effort, each within a few seconds.
    async fn drop_exec_output(&self, instance: &str, paths: &[String]) {
        for p in paths {
            let why = match tokio::time::timeout(std::time::Duration::from_secs(10), self.call_raw("DELETE", p)).await {
                Ok(Ok(e)) if e.kind != "error" => continue,
                Ok(Ok(e)) => e.error,
                Ok(Err(e)) => format!("{e:#}"),
                Err(_) => t!("no answer").to_string(),
            };
            if crate::agentd::now_and_then(&format!("execlog:{instance}"), std::time::Duration::from_secs(600)) {
                tracing::warn!("incus: the record of the command output {p} was not deleted: {why} (repeats: at most once in 10 minutes)");
            }
        }
    }

    /// Cancel an operation (for a command — kill it); best effort.
    async fn cancel_operation(&self, op_id: &str) {
        match tokio::time::timeout(std::time::Duration::from_secs(10), self.call_raw("DELETE", &format!("/1.0/operations/{op_id}"))).await {
            Ok(Ok(e)) if e.kind != "error" => tracing::warn!("incus: the command of operation {op_id} did not end in time — the operation was cancelled"),
            Ok(Ok(e)) => tracing::warn!("incus: operation {op_id} was not cancelled: {}", e.error),
            Ok(Err(e)) => tracing::warn!("incus: operation {op_id} was not cancelled: {e:#}"),
            Err(_) => tracing::warn!("incus: operation {op_id} was not cancelled: no answer"),
        }
    }

    /// Instances with state (recursion=2) — for workspace health.
    pub async fn instances(&self) -> Result<Vec<InstanceInfo>> {
        let v: Vec<Value> = self.call("GET", "/1.0/instances?recursion=2", None).await?;
        Ok(v.into_iter()
            .map(|i| {
                let name = i.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
                let status = i.get("status").and_then(|s| s.as_str()).unwrap_or("").to_string();
                let ip = i
                    .pointer("/state/network/eth0/addresses")
                    .and_then(|a| a.as_array())
                    .and_then(|a| a.iter().find(|x| x.get("family").and_then(|f| f.as_str()) == Some("inet")))
                    .and_then(|x| x.get("address"))
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string());
                let mem = i.pointer("/state/memory/usage").and_then(|m| m.as_u64()).unwrap_or(0);
                let project = i.pointer("/config/user.cloudos.project").and_then(|p| p.as_str()).map(|s| s.to_string());
                InstanceInfo { name, status, ip, memory_bytes: mem, project }
            })
            .collect())
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct InstanceFull {
    pub name: String,
    pub status: String,
    pub memory_bytes: u64,
    pub cpu_usage_ns: u64,
    pub disk_bytes: u64,
    pub processes: i64,
}

impl Incus {
    /// Instances with metrics for the monitor: memory, cpu usage (ns), root disk,
    /// processes.
    pub async fn instances_full(&self) -> Result<Vec<InstanceFull>> {
        let v: Vec<Value> = self.call("GET", "/1.0/instances?recursion=2", None).await?;
        Ok(v.into_iter()
            .map(|i| InstanceFull {
                name: i.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
                status: i.get("status").and_then(|s| s.as_str()).unwrap_or("").to_string(),
                memory_bytes: i.pointer("/state/memory/usage").and_then(|m| m.as_u64()).unwrap_or(0),
                cpu_usage_ns: i.pointer("/state/cpu/usage").and_then(|m| m.as_u64()).unwrap_or(0),
                disk_bytes: i.pointer("/state/disk/root/usage").and_then(|m| m.as_u64()).unwrap_or(0),
                processes: i.pointer("/state/processes").and_then(|m| m.as_i64()).unwrap_or(0),
            })
            .collect())
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct InstanceInfo {
    pub name: String,
    pub status: String,
    pub ip: Option<String>,
    pub memory_bytes: u64,
    pub project: Option<String>,
}

/// How long `exec` waits for a command (the wait of its Incus operation).
pub const EXEC_WAIT_SECS: u64 = 120;
/// The most of a failed command's output that goes into its error: the error is logged and may reach a browser.
pub const EXEC_ERROR_TEXT_MAX: usize = 2000;

/// What of a command's output goes into an error: at most `EXEC_ERROR_TEXT_MAX` characters.
fn cut_output(out: &str) -> String {
    match out.char_indices().nth(EXEC_ERROR_TEXT_MAX) {
        Some((at, _)) => t!("{}… (the output is cut)", &out[..at]),
        None => out.to_string(),
    }
}

/// The files Incus recorded a command's output in: as the operation names them, otherwise — for a command that has not
/// finished — by the operation id (`exec_<id>.stdout|stderr` among the instance's logs, where Incus creates them).
fn exec_output_paths(instance: &str, op_id: Option<&str>, op: &Value) -> Vec<String> {
    let named: Vec<String> = op.pointer("/metadata/output").and_then(|o| o.as_object()).map(|o| o.values().filter_map(|v| v.as_str()).filter(|p| p.starts_with('/')).map(str::to_string).collect()).unwrap_or_default();
    match op_id {
        Some(id) if named.is_empty() => ["stdout", "stderr"].iter().map(|s| format!("/1.0/instances/{instance}/logs/exec_{id}.{s}")).collect(),
        _ => named,
    }
}

/// The body length an answer declares, if it does.
fn declared_length(h: &hyper::HeaderMap) -> Option<u64> {
    h.get(hyper::header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok())
}

fn urlenc(s: &str) -> String {
    s.bytes().map(|b| match b { b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'/' => (b as char).to_string(), _ => format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// What the fake Incus was asked besides reads: `DELETE <path>` and `wait <operation> <query>`.
    type Seen = Arc<std::sync::Mutex<Vec<String>>>;

    async fn fake_incus(made: Arc<AtomicUsize>) -> (Incus, PathBuf) {
        fake_incus_seen(made, Default::default()).await
    }

    /// A fake Incus on a unix socket: `/1.0/instances/ws/files?path=<name>` answers by the name — what a workspace
    /// can put at a path it controls. `exec` of a command named `small`, `exact`, `declared`, `streamed`, `fail` or
    /// `failbig` records an output of that kind as Incus does, at `/1.0/instances/ws/logs/exec_<name>.stdout|stderr`;
    /// `async` runs as an operation that succeeds, `hang` as one still running when the wait ends, `hang2` as one whose
    /// wait itself fails (a newer Incus answers a wait that timed out with an error). A DELETE succeeds and is noted.
    async fn fake_incus_seen(made: Arc<AtomicUsize>, seen: Seen) -> (Incus, PathBuf) {
        let dir = std::env::temp_dir().join(format!("cloudd-incus-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("incus.sock");
        let l = tokio::net::UnixListener::bind(&sock).unwrap();
        let app = axum::Router::new().fallback(move |method: axum::http::Method, uri: axum::http::Uri, q: axum::extract::Query<std::collections::HashMap<String, String>>, body: Bytes| { let (made, seen) = (made.clone(), seen.clone()); async move {
            use axum::response::IntoResponse;
            let piece = Bytes::from(vec![b'x'; 64 << 10]);
            let sync = |m: Value| axum::Json(json!({ "type": "sync", "status_code": 200, "metadata": m })).into_response();
            let path = uri.path().to_string();
            if method == axum::http::Method::DELETE {
                seen.lock().unwrap().push(format!("DELETE {path}"));
                return sync(json!({}));
            }
            if let Some(op) = path.strip_prefix("/1.0/operations/").and_then(|p| p.strip_suffix("/wait")) {
                seen.lock().unwrap().push(format!("wait {op} {}", uri.query().unwrap_or("")));
                return match op {
                    "op-async" => sync(json!({ "id": op, "status": "Success", "metadata": { "return": 0, "output": { "1": "/1.0/instances/ws/logs/exec_op-async.stdout", "2": "/1.0/instances/ws/logs/exec_op-async.stderr" } } })),
                    "op-hang" => sync(json!({ "id": op, "status": "Running", "metadata": null })),
                    _ => (axum::http::StatusCode::GATEWAY_TIMEOUT, axum::Json(json!({ "type": "error", "error": "context deadline exceeded", "error_code": 504 }))).into_response(),
                };
            }
            if path == "/1.0/instances/ws/exec" {
                let cmd = serde_json::from_slice::<Value>(&body).ok().and_then(|v| v["command"][0].as_str().map(String::from)).unwrap_or_default();
                if let Some(op) = match cmd.as_str() { "async" => Some("op-async"), "hang" => Some("op-hang"), "hang2" => Some("op-hang2"), _ => None } {
                    return (axum::http::StatusCode::ACCEPTED, axum::Json(json!({ "type": "async", "status_code": 100, "operation": format!("/1.0/operations/{op}"), "metadata": { "id": op, "status": "Running" } }))).into_response();
                }
                let (code, out) = match cmd.as_str() { "fail" => (1, "small".to_string()), "failbig" => (1, "exact".to_string()), _ => (0, cmd) };
                return sync(json!({ "metadata": { "return": code, "output": { "1": format!("/1.0/instances/ws/logs/exec_{out}.stdout"), "2": format!("/1.0/instances/ws/logs/exec_{out}.stderr") } } }));
            }
            if let Some(out) = path.strip_prefix("/1.0/instances/ws/logs/exec_").and_then(|p| p.strip_suffix(".stdout")) {
                return match out {
                    "small" | "op-async" => "done\n".into_response(),
                    "exact" => vec![b'y'; EXEC_OUTPUT_MAX].into_response(),
                    "declared" => vec![b'y'; EXEC_OUTPUT_MAX + 1].into_response(),
                    // without a length, 64 MiB in pieces: the reader has to stop by itself
                    "streamed" => axum::body::Body::from_stream(futures_util::stream::unfold(0usize, move |n| { let (piece, made) = (piece.clone(), made.clone()); async move {
                        if n >= 64 << 20 { return None }
                        made.fetch_add(piece.len(), Ordering::SeqCst);
                        Some((Ok::<_, std::io::Error>(piece), n + (64 << 10)))
                    } })).into_response(),
                    _ => (axum::http::StatusCode::NOT_FOUND, axum::Json(json!({ "type": "error", "error": "not found", "error_code": 404 }))).into_response(),
                };
            }
            match q.get("path").map(String::as_str).unwrap_or("") {
                "/etc/cloudos/env.sh" => axum::response::Response::new(axum::body::Body::from("export A=1\n")),
                "/big" => axum::response::Response::new(axum::body::Body::from(vec![b'x'; 2 << 20])),
                "/dir" => axum::response::Response::builder().header("X-Incus-type", "directory").body(axum::body::Body::from(vec![b'x'; 2 << 20])).unwrap(),
                "/endless" => axum::response::Response::new(axum::body::Body::from_stream(futures_util::stream::unfold(0usize, move |n| { let (piece, made) = (piece.clone(), made.clone()); async move {
                    if n >= 1 << 30 { return None }
                    made.fetch_add(piece.len(), Ordering::SeqCst);
                    Some((Ok::<_, std::io::Error>(piece), n + (64 << 10)))
                } }))),
                // a FIFO nobody writes to: the headers come, the body never ends
                "/fifo" => axum::response::Response::new(axum::body::Body::from_stream(futures_util::stream::pending::<Result<Bytes, std::io::Error>>())),
                _ => axum::response::Response::builder().status(404).body(axum::body::Body::from(r#"{"type":"error","error":"not found","error_code":404}"#)).unwrap(),
            }
        } });
        tokio::spawn(async move { axum::serve(l, app).await.unwrap(); });
        (Incus::new(sock), dir)
    }

    #[tokio::test]
    async fn a_file_from_a_workspace_is_read_within_its_cap_and_its_time() {
        let made = Arc::new(AtomicUsize::new(0));
        let (incus, dir) = fake_incus(made.clone()).await;
        assert_eq!(incus.file_pull_max("ws", "/etc/cloudos/env.sh", PULL_CONFIG_MAX).await.unwrap(), b"export A=1\n");
        // declared above the cap — refused before the body is read
        assert_eq!(incus.file_pull_max("ws", "/big", PULL_CONFIG_MAX).await.unwrap_err().to_string(), "/big: the file is over the limit of 1 MiB");
        assert_eq!(incus.file_pull_max("ws", "/big", PULL_FILES_MAX).await.unwrap().len(), 2 << 20);
        // streamed without a length: the read stops at the cap, the rest is never produced
        assert_eq!(incus.file_pull_max("ws", "/endless", PULL_CONFIG_MAX).await.unwrap_err().to_string(), "/endless: the file is over the limit of 1 MiB");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(made.load(Ordering::SeqCst) < 32 << 20, "produced {} MiB of 1024", made.load(Ordering::SeqCst) >> 20);
        // a file that never ends: the time limit
        let t0 = std::time::Instant::now();
        let e = tokio::time::timeout(std::time::Duration::from_secs(10), incus.file_pull_within("ws", "/fifo", PULL_CONFIG_MAX, std::time::Duration::from_millis(300))).await.expect("the pull must end by itself").unwrap_err().to_string();
        assert!(e.contains("the file was not read in 0.3 s") && t0.elapsed() < std::time::Duration::from_secs(5), "{e}");
        assert!(incus.file_pull_max("ws", "/dir", PULL_CONFIG_MAX).await.unwrap_err().to_string().contains("this is a directory"));
        assert!(incus.file_pull_max("ws", "/missing", PULL_CONFIG_MAX).await.unwrap_err().to_string().contains("404"));
        assert_eq!(pull_timeout(PULL_CONFIG_MAX).as_secs(), 16);
        assert_eq!(pull_timeout(PULL_FILES_MAX).as_secs(), 271);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What a command run inside a workspace prints is read up to 8 MiB: a declared length above the cap is refused
    /// before the body is read, a streamed output stops at the cap, exactly the cap passes.
    #[tokio::test]
    async fn the_output_of_a_command_in_a_workspace_is_read_within_its_cap() {
        let made = Arc::new(AtomicUsize::new(0));
        let (incus, dir) = fake_incus(made.clone()).await;
        assert_eq!(incus.exec("ws", &["small"]).await.unwrap(), "done\n");
        assert_eq!(incus.exec("ws", &["exact"]).await.unwrap().len(), EXEC_OUTPUT_MAX);
        for cmd in ["declared", "streamed"] {
            let e = incus.exec("ws", &[cmd]).await.unwrap_err().to_string();
            assert!(e.ends_with("the output of the command is over the limit of 8 MiB"), "{cmd}: {}", e.chars().take(200).collect::<String>());
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(made.load(Ordering::SeqCst) < 32 << 20, "produced {} MiB of 64", made.load(Ordering::SeqCst) >> 20);
        // a command that fails still says what it printed
        let e = incus.exec("ws", &["fail"]).await.unwrap_err().to_string();
        assert!(e.ends_with("code 1: done\n"), "{e}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Incus records the whole output of a command on the host: after every run — success, failure, output above the
    /// cap — both files are deleted; a command still running when the wait ends has its operation cancelled and its files
    /// deleted; a failed command's error carries at most 2000 characters of what it printed.
    #[tokio::test]
    async fn the_recorded_output_of_a_command_is_deleted_and_a_command_that_does_not_end_is_cancelled() {
        let seen: Seen = Default::default();
        let (incus, dir) = fake_incus_seen(Arc::new(AtomicUsize::new(0)), seen.clone()).await;
        let take = || { let mut v = std::mem::take(&mut *seen.lock().unwrap()); v.sort(); v };
        let logs = |out: &str| vec![format!("DELETE /1.0/instances/ws/logs/exec_{out}.stderr"), format!("DELETE /1.0/instances/ws/logs/exec_{out}.stdout")];
        assert_eq!(incus.exec("ws", &["small"]).await.unwrap(), "done\n");
        assert_eq!(take(), logs("small"), "a command that succeeded");
        assert!(incus.exec("ws", &["declared"]).await.is_err());
        assert_eq!(take(), logs("declared"), "an output above the cap");
        assert!(incus.exec("ws", &["fail"]).await.is_err());
        assert_eq!(take(), logs("small"), "a command that failed");
        // as Incus answers: an operation, waited for
        assert_eq!(incus.exec("ws", &["async"]).await.unwrap(), "done\n");
        assert_eq!(take(), [logs("op-async"), vec!["wait op-async timeout=120".to_string()]].concat());
        // a command that does not end within the wait: cancelled, its files deleted, whatever the wait answered
        for op in ["hang", "hang2"] {
            let e = incus.exec_within("ws", &[op], 1).await.unwrap_err().to_string();
            assert!(e.contains(&format!("did not end in 1 s — operation op-{op} was cancelled")), "{e}");
            let mut want = logs(&format!("op-{op}"));
            want.push(format!("DELETE /1.0/operations/op-{op}"));
            want.push(format!("wait op-{op} timeout=1"));
            assert_eq!(take(), want, "{op}");
        }
        // a failed command that printed 8 MiB: 2000 characters of it in the error
        let e = incus.exec("ws", &["failbig"]).await.unwrap_err().to_string();
        assert_eq!(e.matches('y').count(), EXEC_ERROR_TEXT_MAX, "{}", e.len());
        assert!(e.ends_with("… (the output is cut)") && e.len() < EXEC_ERROR_TEXT_MAX + 200, "{}", e.len());
        assert_eq!(take(), logs("exact"));
        assert_eq!(cut_output("short enough"), "short enough");
        assert_eq!(cut_output(&"é".repeat(EXEC_ERROR_TEXT_MAX + 1)).chars().filter(|c| *c == 'é').count(), EXEC_ERROR_TEXT_MAX, "cut on characters, not bytes");
        let _ = std::fs::remove_dir_all(dir);
    }
}
