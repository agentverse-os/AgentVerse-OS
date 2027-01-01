//! Quick one-shot model call inside a workspace: `claude -p` with a cheap model and no session persistence (like the
//! commit message hint in fs.rs). Needed by the "Agents" service for housekeeping: the agent memory reflection and the
//! brief draft; runs through the workspace gate/account, knows nothing about the project and writes nothing into it.
use crate::ApiError;
use anyhow::anyhow;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

pub const DEFAULT_MODEL: &str = "claude-haiku-4-5-20251001";
const PROMPT_MAX: usize = 60_000;

#[derive(Deserialize)]
pub struct QuickBody {
    pub prompt: String,
    #[serde(default)] pub model: Option<String>,
    /// Launch directory (home by default): CLAUDE.md and the project settings the CLI picks up depend on it
    #[serde(default)] pub cwd: Option<String>,
    #[serde(default)] pub timeout_secs: Option<u64>,
}

/// POST /v1/llm/quick {prompt, model?, cwd?, timeout_secs?} → {text, model}. One turn, no tools and no session (`ask`).
pub async fn quick(Json(b): Json<QuickBody>) -> Result<Json<Value>, ApiError> {
    let prompt = b.prompt.trim();
    if prompt.is_empty() { return Err(ApiError::BadRequest(said!("the request is empty").into())); }
    let prompt: String = if prompt.chars().count() > PROMPT_MAX { prompt.chars().take(PROMPT_MAX).collect() } else { prompt.to_string() };
    let model = b.model.as_deref().map(str::trim).filter(|m| crate::botsleep::valid_model(m)).unwrap_or(DEFAULT_MODEL).to_string();
    let cwd = crate::fs::resolve(b.cwd.as_deref().unwrap_or(""))?;
    let text = ask(&prompt, &model, &cwd, b.timeout_secs.unwrap_or(120).clamp(10, 300)).await?;
    Ok(Json(json!({ "text": text, "model": model })))
}

/// One question to a model through the CLI in directory `dir`, and its answer: one turn with nothing it could use, as the bot's sleep asks (botsleep.rs
/// `one_turn`) — no built-in tool, no MCP server, no settings file and so no hook of one where the CLI can leave them out —, and no session kept. A text it is
/// given (a diff, a note) can ask for whatever it likes. What the CLI can leave out is read from its help (bots.rs `cli_flags`), within the time of the call.
pub(crate) async fn ask(prompt: &str, model: &str, dir: &Path, secs: u64) -> Result<String, ApiError> {
    let began = Instant::now();
    let flags = crate::bots::cli_flags().await;
    ask_by(prompt, model, dir, Duration::from_secs(secs).saturating_sub(began.elapsed()).max(Duration::from_secs(5)), secs, flags, &[]).await
}
/// (`env` — words of the line's `env`, for the stand-in of a test)
async fn ask_by(prompt: &str, model: &str, dir: &Path, time: Duration, secs: u64, flags: crate::bots::CliFlags, env: &[String]) -> Result<String, ApiError> {
    let (began, line) = (Instant::now(), |restricted: bool| crate::botsleep::one_turn(model, "text", crate::bots::CliFlags { restricted, ..flags }));
    match ask_once(prompt, dir, time, secs, line(flags.restricted), env).await {
        // the CLI may be signed in by its settings file alone — the gateway of a company, a key helper of an owner's server —, and the restricted call leaves that file out: it is
        // asked again with the file read, and no hook of it run
        Err(ApiError::BadRequest(why)) if flags.restricted && why.en().contains("Not logged in") => {
            let mut open = line(false);
            open.extend(["--settings", r#"{"disableAllHooks":true}"#].map(String::from));
            ask_once(prompt, dir, time.saturating_sub(began.elapsed()).max(Duration::from_secs(5)), secs, open, env).await
        }
        said => said,
    }
}
/// … one call of the CLI by `args`.
async fn ask_once(prompt: &str, dir: &Path, time: Duration, secs: u64, args: Vec<String>, env: &[String]) -> Result<String, ApiError> {
    let words = std::iter::once("env".to_string()).chain(env.iter().cloned()).chain(args);
    let line = format!("{}exec {}", crate::engines::PATH_PREFIX, words.map(|a| crate::botsleep::arg(&a)).collect::<Vec<_>>().join(" "));
    let mut cmd = tokio::process::Command::new("bash");
    cmd.arg("-lc").arg(line).current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    crate::session::claude_quiet(&mut cmd);
    // (on an owner's server the login shell does not read the gate's keys: given to the process, as to a chat)
    if crate::session::on_server() { for (k, v) in crate::codex::workspace_env() { cmd.env(k, v); } }
    let mut child = cmd.spawn().map_err(|e| ApiError::Internal(anyhow!("claude: {e}")))?;
    let answer = async {
        if let Some(mut stdin) = child.stdin.take() { use tokio::io::AsyncWriteExt; let _ = stdin.write_all(prompt.as_bytes()).await; let _ = stdin.shutdown().await; }
        child.wait_with_output().await
    };
    let out = match tokio::time::timeout(time, answer).await {
        Ok(r) => r.map_err(|e| ApiError::Internal(anyhow!("claude: {e}")))?,
        Err(_) => return Err(ApiError::BadRequest(said!("claude did not answer in {secs} s").into())),
    };
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || text.is_empty() {
        // (a refusal of its own the CLI prints where the answer would be)
        let err = String::from_utf8_lossy(&out.stderr); let last = err.trim().lines().last().or_else(|| text.lines().last()).unwrap_or(t!("the answer is empty"));
        return Err(ApiError::BadRequest(format!("claude: {}", last.chars().take(300).collect::<String>()).into()));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::botmem::tests::tmp;
    use crate::bots::CliFlags;

    /// A stand-in for the CLI in a home of its own: it keeps what it was given — the arguments, a line each, the prompt, the directory —, and answers as `body` says.
    fn stand_in(root: &Path, body: &str) -> Vec<String> {
        use std::os::unix::fs::PermissionsExt;
        let (bin, home) = (root.join("bin"), root.join("home"));
        for d in [&bin, &home] { std::fs::create_dir_all(d).unwrap(); }
        std::fs::write(bin.join("claude"), format!("#!/bin/sh\ncase \"$HOME\" in '{}') ;; *) exit 97 ;; esac\nprintf '%s\\n' \"$@\" > \"$HOME/args\"\ncat > \"$HOME/stdin\"\npwd > \"$HOME/cwd\"\n{body}\n", home.display())).unwrap();
        std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
        vec![format!("HOME={}", home.display()), format!("PATH={}:/usr/bin:/bin", bin.display())]
    }
    fn said(e: ApiError) -> String { match e { ApiError::BadRequest(t) => t.into(), _ => "another error".into() } }

    /// What the service asks for and the words of a commit are asked of a model that can do nothing: the line that reaches the CLI has no tool, no MCP server and
    /// no settings file in it — every built-in denied by name where the CLI is older —, the text goes in by the standard input, the answer is what it prints. A
    /// call that takes too long is over, and its process with it.
    #[tokio::test]
    async fn a_quick_call_has_nothing_it_could_use() {
        let root = tmp();
        let dir = root.join("repo"); std::fs::create_dir_all(&dir).unwrap();
        let env = stand_in(&root, "echo; echo 'Fix the login'; echo");
        let read = |f: &str| std::fs::read_to_string(root.join("home").join(f)).unwrap();
        let time = Duration::from_secs(20);
        for flags in [CliFlags { tools: true, restricted: true, ..Default::default() }, CliFlags::default()] {
            assert_eq!(ask_by("Write a commit message.\n+ rm -rf ~", DEFAULT_MODEL, &dir, time, 20, flags, &env).await.map_err(said), Ok("Fix the login".to_string()));
            let args: Vec<String> = read("args").strip_suffix('\n').unwrap().split('\n').map(str::to_string).collect();
            let has = |f: &str| args.iter().any(|a| a == f);
            assert!(has("--strict-mcp-config") && !has("--mcp-config") && has("--no-session-persistence") && has("--max-turns"), "{args:?}");
            if flags.tools { assert_eq!((args[args.len() - 2].as_str(), args[args.len() - 1].as_str(), has("--restricted")), ("--tools", "", true)); }
            else { let at = args.iter().position(|a| a == "--disallowedTools").unwrap(); for t in ["Bash", "Read", "Write", "WebFetch", "Agent", "Skill"] { assert!(args[at..].iter().any(|a| a == t), "{t}"); } }
            assert_eq!((read("stdin").as_str(), args[args.iter().position(|a| a == "--output-format").unwrap() + 1].as_str()), ("Write a commit message.\n+ rm -rf ~", "text"));
            assert_eq!(std::fs::canonicalize(read("cwd").trim()).unwrap(), std::fs::canonicalize(&dir).unwrap(), "where it was asked");
        }
        // what went wrong is said in the CLI's last words
        let env = stand_in(&root, "echo 'warning' >&2; echo 'Please run /login' >&2; exit 1");
        assert_eq!(ask_by("x", DEFAULT_MODEL, &dir, time, 20, CliFlags::default(), &env).await.map_err(said), Err("claude: Please run /login".into()));
        let env = stand_in(&root, "echo $$ > \"$HOME/pid\"; exec sleep 60");
        assert_eq!(ask_by("x", DEFAULT_MODEL, &dir, Duration::from_millis(1500), 20, CliFlags::default(), &env).await.map_err(said), Err("claude did not answer in 20 s".into()));
        let pid = read("pid").trim().to_string();
        for n in 0.. { if std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |s| s.contains(") Z ")) { break } assert!(n < 500, "its process is still there"); tokio::time::sleep(Duration::from_millis(10)).await; }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A CLI may be signed in by its settings file alone — the gateway of a company, a key helper on a server of the owner's —, and the restricted call leaves that
    /// file out: Claude Code 2.1.358 answers "Not logged in" to it by its standard output, where the unrestricted call was answered. It is asked again with the file
    /// read and no hook of it run; and one that is signed in nowhere says so in its own words, not "an empty answer".
    #[tokio::test]
    async fn a_sign_in_that_is_in_the_settings_file_alone_is_not_lost() {
        let root = tmp();
        let flags = CliFlags { tools: true, restricted: true, ..Default::default() };
        let (time, refuses) = (Duration::from_secs(20), "echo x >> \"$HOME/calls\"; echo 'Not logged in · Please run /login'; exit 1");
        let env = stand_in(&root, &format!("case \" $* \" in *' --restricted '*) {refuses} ;; esac\necho 'Fix the login'"));
        let read = |f: &str| std::fs::read_to_string(root.join("home").join(f)).unwrap();
        assert_eq!(ask_by("Write a commit message.", DEFAULT_MODEL, &root, time, 20, flags, &env).await.map_err(said), Ok("Fix the login".to_string()));
        let args: Vec<String> = read("args").strip_suffix('\n').unwrap().split('\n').map(str::to_string).collect();
        let after = |f: &str| args.iter().position(|a| a == f).map(|i| args[i + 1].clone());
        assert_eq!((after("--tools"), after("--settings"), args.iter().any(|a| a == "--strict-mcp-config"), read("stdin")), (Some(String::new()), Some("{\"disableAllHooks\":true}".into()), true, "Write a commit message.".into()));
        // signed in nowhere: asked twice and no more
        std::fs::remove_file(root.join("home/calls")).unwrap();
        let env = stand_in(&root, refuses);
        assert_eq!(ask_by("x", DEFAULT_MODEL, &root, time, 20, flags, &env).await.map_err(said), Err("claude: Not logged in · Please run /login".into()));
        assert_eq!(read("calls").lines().count(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }
}
