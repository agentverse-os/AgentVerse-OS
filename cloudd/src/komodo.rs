//! App Runtime v1 — Komodo via the API. Contract: install / upgrade / uninstall / status / logs. Types verified on the
//! stand (Komodo 2.x): CreateStack{name,config{server_id,project_name,file_contents,environment}},
//! DeployStack/DestroyStack{stack}, UpdateStack{id,config}, DeleteStack{id}, ListStacks, ListStackServices, GetStackLog.

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};

#[derive(Clone)]
pub struct Komodo {
    base: String,
    key: String,
    secret: String,
    server: String,
    http: reqwest::Client,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct StackStatus {
    pub state: String,
    pub services: Vec<ServiceStatus>,
}
#[derive(Debug, Clone, serde::Serialize)]
pub struct ServiceStatus {
    pub service: String,
    pub image: String,
    pub container: String,
    pub state: String,
}

impl Komodo {
    pub fn new(base: &str, key: &str, secret: &str, server: &str) -> Self {
        Self { base: base.trim_end_matches('/').to_string(), key: key.to_string(), secret: secret.to_string(), server: server.to_string(), http: reqwest::Client::new() }
    }

    async fn call(&self, kind: &str, ty: &str, params: Value) -> Result<Value> {
        let resp = self
            .http
            .post(format!("{}/{kind}", self.base))
            .header("X-Api-Key", &self.key)
            .header("X-Api-Secret", &self.secret)
            .json(&json!({ "type": ty, "params": params }))
            .send()
            .await
            .with_context(|| format!("komodo {kind}/{ty}"))?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(anyhow!("komodo {ty}: HTTP {status}: {}", text.chars().take(400).collect::<String>()));
        }
        serde_json::from_str(&text).with_context(|| said!("komodo {ty}: not JSON: {}", text.chars().take(200).collect::<String>()))
    }

    pub async fn ping(&self) -> Result<String> {
        let v = self.call("read", "GetVersion", json!({})).await?;
        Ok(v.get("version").and_then(|x| x.as_str()).unwrap_or("?").to_string())
    }

    fn oid(v: &Value) -> Option<String> {
        v.get("_id").and_then(|id| id.get("$oid").and_then(|o| o.as_str()).or_else(|| id.as_str())).map(|s| s.to_string())
    }

    pub async fn get_stack(&self, name: &str) -> Result<Option<Value>> {
        match self.call("read", "GetStack", json!({ "stack": name })).await {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.to_string().contains("HTTP 404") || e.to_string().to_lowercase().contains("not found") || e.to_string().contains("Did not find") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// install: CreateStack with the compose content (the network is already created by the core and marked
    /// external) and env from the secret store.
    pub async fn create_stack(&self, name: &str, compose: &str, env: &str) -> Result<String> {
        let v = self
            .call(
                "write",
                "CreateStack",
                // stacks with `build:` (the image is built in place, like pipecat-voice): run_build — otherwise Komodo does not build;
                // auto_pull=false — otherwise `compose pull` tries to download the local image from the registry and fails the deploy.
                // Other stacks keep pull.
                json!({ "name": name, "config": { "server_id": self.server, "project_name": name, "file_contents": compose, "environment": stack_env(env), "run_build": has_build(compose), "auto_pull": !has_build(compose) } }),
            )
            .await?;
        Self::oid(&v).ok_or_else(|| anyhow!(said!("CreateStack: no _id in the answer")))
    }
    pub async fn update_stack(&self, id: &str, compose: &str, env: &str) -> Result<()> {
        self.call("write", "UpdateStack", json!({ "id": id, "config": { "file_contents": compose, "environment": stack_env(env), "run_build": has_build(compose), "auto_pull": !has_build(compose) } })).await?;
        Ok(())
    }
    pub async fn deploy(&self, name: &str) -> Result<()> {
        self.call("execute", "DeployStack", json!({ "stack": name })).await?;
        Ok(())
    }
    pub async fn destroy(&self, name: &str) -> Result<()> {
        self.call("execute", "DestroyStack", json!({ "stack": name })).await?;
        Ok(())
    }
    /// Right after deploy Komodo is still busy with the stack ("Stack busy") — retry
    /// several times.
    pub async fn delete_stack(&self, id: &str) -> Result<()> {
        let mut last = None;
        for _ in 0..10 {
            match self.call("write", "DeleteStack", json!({ "id": id })).await {
                Ok(_) => return Ok(()),
                Err(e) if format!("{e:#}").contains("busy") => {
                    last = Some(e);
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                }
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| anyhow!(said!("DeleteStack: the stack is busy"))))
    }

    /// States of all stacks with one ListStacks: for the app list (otherwise a request per installed app).
    pub async fn states(&self) -> Result<std::collections::HashMap<String, String>> {
        let list = self.call("read", "ListStacks", json!({})).await?;
        Ok(list.as_array().map(|a| a.iter().filter_map(|s| Some((s.get("name")?.as_str()?.to_string(), s.pointer("/info/state").and_then(|x| x.as_str()).unwrap_or("unknown").to_string()))).collect()).unwrap_or_default())
    }

    /// State — from ListStacks/ListStackServices (GetStack.info.state is empty — the
    /// stand).
    pub async fn status(&self, name: &str) -> Result<Option<StackStatus>> {
        let list = self.call("read", "ListStacks", json!({})).await?;
        let Some(st) = list.as_array().and_then(|a| a.iter().find(|s| s.get("name").and_then(|n| n.as_str()) == Some(name))) else {
            return Ok(None);
        };
        let state = st.pointer("/info/state").and_then(|s| s.as_str()).unwrap_or("unknown").to_string();
        let services = self.call("read", "ListStackServices", json!({ "stack": name })).await.unwrap_or(Value::Array(vec![]));
        let services = services
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|s| ServiceStatus {
                        service: s.get("service").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                        image: s.get("image").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                        container: s.pointer("/container/name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                        state: s.pointer("/container/state").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Some(StackStatus { state, services }))
    }

    pub async fn logs(&self, name: &str, services: &[String], tail: u32) -> Result<String> {
        let v = self.call("read", "GetStackLog", json!({ "stack": name, "services": services, "tail": tail })).await?;
        Ok(v.get("stdout").and_then(|s| s.as_str()).unwrap_or("").to_string() + v.get("stderr").and_then(|s| s.as_str()).unwrap_or(""))
    }

    /// Wait until the stack becomes `running` (deploy is asynchronous, answers
    /// "InProgress").
    pub async fn wait_running(&self, name: &str, timeout_s: u64) -> Result<StackStatus> {
        let start = std::time::Instant::now();
        loop {
            if let Some(s) = self.status(name).await? {
                if s.state == "running" {
                    return Ok(s);
                }
                if s.state == "unhealthy" || s.state == "down" && start.elapsed().as_secs() > 20 {
                    return Err(anyhow!(said!("stack {name}: state {}", s.state)));
                }
            }
            if start.elapsed().as_secs() > timeout_s {
                return Err(anyhow!(said!("stack {name}: did not become running in {timeout_s} s")));
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    }
}

/// The stack env when the core has nothing to put there (the compose is handed over fully resolved, nothing is left to
/// interpolate). Not empty on purpose: with an empty environment the installer leaves an `.env` that already lies in the
/// stack directory where it is, and Compose reads it — `COMPOSE_*` options included. One inert variable makes the installer
/// write that file itself on every deploy.
pub const INERT_ENV: &str = "CLOUDOS_STACK=1";
fn stack_env(env: &str) -> &str { if env.trim().is_empty() { INERT_ENV } else { env } }

/// Are there services with `build:` in compose (the image is built on the host): a service's own `build` key, read from the
/// text — the core's hand-over (JSON) or a stack written before (YAML) — not any line that says `build:` (a label key
/// `build` switched pulling off). A text the core cannot read is looked at line by line, as before.
fn has_build(compose: &str) -> bool {
    match crate::hostaccess::read_compose(compose) {
        Ok(v) => v.get("services").and_then(|s| s.as_object()).is_some_and(|s| s.values().any(|svc| svc.get("build").is_some_and(|b| !b.is_null()))),
        Err(_) => compose.lines().map(str::trim_start).any(|l| l.starts_with("build:") || l.starts_with("\"build\":")),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_empty_stack_env_is_never_sent_empty() {
        assert_eq!(super::stack_env(""), super::INERT_ENV);
        assert_eq!(super::stack_env(" \n"), super::INERT_ENV);
        assert_eq!(super::stack_env("A=1"), "A=1");
        assert!(!super::INERT_ENV.contains('$') && !super::INERT_ENV.contains('\'') && !super::INERT_ENV.starts_with("COMPOSE_"));
    }

    use super::*;

    /// The core's hand-over text (JSON) and a text written before (YAML) both tell a stack that builds in place: otherwise
    /// the installer would pull an image that exists only once it is built.
    #[test]
    fn a_build_is_seen_in_the_hand_over_text_and_in_yaml() {
        let built = serde_json::json!({ "services": { "app": { "build": { "context": "." }, "image": "x" } } });
        let pulled = serde_json::json!({ "services": { "app": { "image": "x", "labels": { "note": "build: no", "build": "a label, not a build" } } }, "x-build": { "build": "." } });
        assert!(has_build(&crate::hostaccess::handover_text(&built)));
        assert!(!has_build(&crate::hostaccess::handover_text(&pulled)), "a key `build` that is not a service's (review R3, N5)");
        assert!(has_build("services:\n  app:\n    build: .\n") && !has_build("services:\n  app:\n    image: x\n"));
    }
}
