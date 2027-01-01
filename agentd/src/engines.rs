//! Engine catalog: which agents agentd can run, how to detect them in a workspace and how to install them. Claude Code
//! and Codex are native adapters (session.rs, codex.rs), Antigravity has its own (agy.rs); the rest go through ACP
//! (acp.rs): pi through the `pi-acp` adapter on top of `pi --mode rpc`, Oh My Pi through its own `omp acp`, DeepSeek
//! Harness through its `dsh --profile acp` (what is the harness's own is in dsh.rs). A new agent from the ACP registry is
//! one more entry here, no code. An engine taken out of the catalog goes to `RETIRED`: its conversations stay readable,
//! nothing runs it again.
use serde_json::{json, Value};
use std::process::Stdio;

#[derive(Clone, Debug)]
pub struct Engine {
    pub id: &'static str,
    pub title: &'static str,
    /// Binary on the PATH of the login shell
    pub bin: &'static str,
    /// Other binaries the engine cannot work without (pi-acp for pi)
    pub extra_bins: &'static [&'static str],
    /// npm packages to install (`npm install -g …`)
    pub npm: &'static [&'static str],
    /// `claude` | `codex` | `acp`
    pub protocol: &'static str,
    /// ACP agent command (empty for native
    /// adapters)
    pub acp: &'static [&'static str],
    /// Native TUI command (empty — the engine has no terminal interface of its own: DeepSeek Harness)
    pub tui: &'static [&'static str],
    /// Model flag on the command line (ACP and
    /// TUI)
    pub model_flag: Option<&'static str>,
    pub icon: &'static str,
    /// How to sign in to the subscription without a browser (UI
    /// hint)
    pub login_hint: crate::i18n::Text,
    /// Install not from npm: shell command before `npm install` (the Antigravity binary is installed by
    /// Google's script)
    pub install_sh: &'static str,
    /// What to do in the same tab after the install instead of "you can close this tab" (Antigravity: Google sign-in in agy
    /// right away)
    pub post_install: crate::i18n::Text,
}

pub const ENGINES: &[Engine] = &[
    Engine { id: "claude", title: "Claude Code", bin: "claude", extra_bins: &[], npm: &["@anthropic-ai/claude-code"], protocol: "claude", acp: &[], tui: &["claude"], model_flag: Some("--model"), icon: "claude", login_hint: text!("sign-in by link (OAuth) in “Settings → Accounts”"), install_sh: "", post_install: crate::i18n::NOTHING },
    Engine { id: "codex", title: "Codex", bin: "codex", extra_bins: &[], npm: &["@openai/codex"], protocol: "codex", acp: &[], tui: &["codex"], model_flag: Some("-m"), icon: "codex", login_hint: text!("sign-in by link (OAuth) in “Settings → Accounts”"), install_sh: "", post_install: crate::i18n::NOTHING },
    Engine { id: "pi", title: "pi", bin: "pi", extra_bins: &["pi-acp"], npm: &["@earendil-works/pi-coding-agent", "pi-acp"], protocol: "acp", acp: &["pi-acp"], tui: &["pi"], model_flag: Some("--model"), icon: "pi", login_hint: text!("works at once through the project gate; subscriptions — /login in the CLI tab"), install_sh: "", post_install: crate::i18n::NOTHING },
    // Oh My Pi (`omp`): a pi fork with its own ACP (`omp acp`); the npm package needs Bun, so the prebuilt binary is
    // installed by the omp.sh script (--binary) into ~/.local/bin; the gate provider goes into ~/.omp/agent/models.json
    // (acp.rs omp_ensure_gate)
    Engine { id: "omp", title: "Oh My Pi", bin: "omp", extra_bins: &[], npm: &[], protocol: "acp", acp: &["omp", "acp"], tui: &["omp"], model_flag: Some("--model"), icon: "omp",
        login_hint: text!("works at once through the project gate (the provider agentverse-gate in ~/.omp/agent/models.json); your own keys and OAuth — `omp login` in the CLI tab"),
        install_sh: "curl -fsSL https://omp.sh/install | sh -s -- --binary && export PATH=\"$HOME/.local/bin:$PATH\" && omp --version", post_install: crate::i18n::NOTHING },
    // Antigravity CLI (`agy`): Google's closed binary installed by its script into ~/.local/bin; it speaks ACP through the
    // google-antigravity-acp adapter on top of agy's headless mode (stream-json); sign-in is Google OAuth inside agy itself (TUI in the
    // CLI tab)
    Engine { id: "antigravity", title: "Antigravity", bin: "agy", extra_bins: &[], npm: &[], protocol: "agy", acp: &[], tui: &["agy"], model_flag: Some("-m"), icon: "antigravity",
        login_hint: text!("works at once through the project gate (the Gemini API key mode of agy); without the gate — a Google sign-in in the agy terminal (menu “+” → “Antigravity TUI”, the item Google OAuth, the link)"),
        install_sh: "curl -fsSL https://antigravity.google/cli/install.sh | bash && export PATH=\"$HOME/.local/bin:$PATH\" && agy --version",
        post_install: text!("Google sign-in: agy starts now — choose “Google OAuth”, open the link in a browser and finish the sign-in. Then close agy or this tab: “Chat with Antigravity” will appear in the menu “+”.") },
    // DeepSeek Harness (`dsh`): DeepSeek's open agent, MIT, a developer preview. ACP of its own (`dsh --profile acp`) with
    // an overlay of ours at every start (dsh.rs: its route, its model, and every channel of its own out closed); no
    // terminal interface (the official one was removed, the ones around are third parties'). It needs Node 24.22.3+, so
    // the install brings a Node of its own and the pinned release (dsh.rs `INSTALL_SH`), no `npm -g`
    Engine { id: "dsh", title: "DeepSeek Harness", bin: "dsh", extra_bins: &[], npm: &[], protocol: "acp", acp: &["dsh", "--profile", "acp"], tui: &[], model_flag: None, icon: "dsh",
        login_hint: text!("works at once through the project gate; your own DeepSeek key — a key account in “Settings → Accounts” (DEEPSEEK_API_KEY=…), chosen in the chat"),
        install_sh: crate::dsh::INSTALL_SH, post_install: crate::i18n::NOTHING },
];

/// Engines taken out of the catalog (id → title): Gemini CLI — the Gemini models stay, through the gate and in Antigravity.
/// A conversation of such an engine is listed, read, searched and exported from our own journal as before; nothing starts,
/// resumes, prompts or forks it, and nothing moves it to another engine.
pub const RETIRED: &[(&str, &str)] = &[("gemini", "Gemini CLI")];

pub fn get(id: &str) -> Option<&'static Engine> { ENGINES.iter().find(|e| e.id == id) }
pub fn is_acp(id: &str) -> bool { get(id).map(|e| e.protocol == "acp").unwrap_or(false) }
/// Antigravity: our own adapter on top of headless `agy` (agy.rs),
/// not ACP
pub fn is_agy(id: &str) -> bool { get(id).map(|e| e.protocol == "agy").unwrap_or(false) }
/// The title of a retired engine; None — the engine is in the catalog or was never known.
pub fn retired(id: &str) -> Option<&'static str> { RETIRED.iter().find(|(r, _)| *r == id).map(|(_, t)| *t) }
/// The one refusal every start, resume, message, fork and terminal of a retired engine's conversation gets.
pub fn retired_error(id: &str) -> Option<String> { retired(id).map(|t| t!("The {t} engine has been retired: this chat can be read and exported, but not continued. Start a new chat on another engine.")) }
pub fn title(id: &str) -> &'static str { get(id).map(|e| e.title).or_else(|| retired(id)).unwrap_or("Agent") }

/// Binary directories the workspace login shell may not know about (`.profile` without `~/.local/bin`): the Antigravity
/// and Oh My Pi installers put their binaries into `~/.local/bin`, npm into `~/.npm-global/bin`. We add them ourselves
/// on detection and when launching engines, so the catalog and sessions do not depend on the owner's profile.
pub const PATH_PREFIX: &str = "export PATH=\"$HOME/.local/bin:$HOME/.npm-global/bin:$HOME/.local/node/bin:$PATH\"; ";

/// Node.js for the npm step without root (an owner's server: workspaces get Node from the image). Missing `npm` → the
/// current LTS tarball from nodejs.org into `~/.local/node`; the global npm prefix is moved into the home
/// (`~/.npm-global`, as in workspaces) when it points elsewhere, and both paths go into ~/.profile and ~/.bashrc.
pub const ENSURE_NODE_SH: &str = r#"ensure_node() {
  export PATH="$HOME/.local/bin:$HOME/.npm-global/bin:$HOME/.local/node/bin:$PATH"
  if ! command -v npm >/dev/null 2>&1; then
    echo '«Node.js not found — installing the LTS into ~/.local/node (without root)»'
    case "$(uname -m)" in x86_64) na=x64;; aarch64|arm64) na=arm64;; *) echo "«there is no Node.js build for $(uname -m)»"; exit 1;; esac
    f=$(curl -fsSL https://nodejs.org/dist/latest-v22.x/SHASUMS256.txt | grep -o "node-v22[0-9.]*-linux-$na.tar.gz" | head -1)
    [ -n "$f" ] || { echo '«could not learn the version of Node.js (is nodejs.org unavailable?)»'; exit 1; }
    mkdir -p "$HOME/.local/node" && curl -fsSL "https://nodejs.org/dist/latest-v22.x/$f" | tar -xz --strip-components=1 -C "$HOME/.local/node"
    echo "«Node.js $(node --version) is installed in ~/.local/node»"
  fi
  case "$(npm config get prefix 2>/dev/null)" in "$HOME"/*) ;; *) mkdir -p "$HOME/.npm-global"; npm config set prefix "$HOME/.npm-global" >/dev/null; echo '«npm: global packages go to ~/.npm-global»';; esac
  for rc in "$HOME/.profile" "$HOME/.bashrc"; do [ -f "$rc" ] || : > "$rc"; grep -q 'npm-global' "$rc" || echo 'export PATH="$HOME/.local/bin:$HOME/.npm-global/bin:$HOME/.local/node/bin:$PATH"' >> "$rc"; done
}
ensure_node; "#;

/// What is installed in the workspace: path and version of every binary from the login shell (PATH to ~/.npm-global).
/// Versions are queried in parallel, 25 s overall limit.
pub async fn detect() -> Found {
    let mut script = String::from("set +e\n"); script.push_str(PATH_PREFIX); script.push('\n');
    for e in ENGINES {
        for b in std::iter::once(e.bin).chain(e.extra_bins.iter().copied()) {
            script.push_str(&format!("( p=$(command -v {b} 2>/dev/null); v=''; if [ -n \"$p\" ]; then v=$(timeout 15 {b} --version 2>/dev/null | head -1); fi; printf '%s|%s|%s\\n' '{b}' \"$p\" \"$v\" ) &\n"));
        }
    }
    script.push_str("wait\n");
    let out = tokio::time::timeout(std::time::Duration::from_secs(25), tokio::process::Command::new("bash").args(["-lc", &script]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).output()).await;
    let text = match out { Ok(Ok(o)) => String::from_utf8_lossy(&o.stdout).to_string(), _ => String::new() };
    let mut found = Found::new();
    for line in text.lines() {
        let mut it = line.splitn(3, '|');
        if let (Some(b), Some(p), v) = (it.next(), it.next(), it.next().unwrap_or("")) { found.insert(b.to_string(), (p.to_string(), v.trim().to_string())); }
    }
    found
}
/// A binary — where it is and the line of its version.
pub type Found = std::collections::HashMap<String, (String, String)>;
/// The engines as the app shows them, by what was found.
pub fn catalog(found: &Found) -> Vec<Value> { ENGINES.iter().map(|e| entry(e, found)).collect() }

/// Whether engine `id` is installed here — looked at now, by its binaries alone, as `detect` finds them, and none asked for its version: a chat
/// that is to change its engine asks it at the owner's choice and again when it moves (enginemove.rs), and the catalog may be minutes old. Asked
/// twice within a few seconds — a choice made with a message waiting moves the chat at once —, it looks once. None — the login shell gave no
/// answer in time: nothing is known, and nothing is refused for it.
#[cfg_attr(test, allow(dead_code))]
pub async fn installed(id: &str) -> Option<bool> {
    static LOOKED: std::sync::Mutex<Vec<(String, std::time::Instant, bool)>> = std::sync::Mutex::new(Vec::new());
    let looks = || LOOKED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(known) = { let mut l = looks(); l.retain(|(_, at, _)| at.elapsed() < std::time::Duration::from_secs(10)); l.iter().find(|(e, ..)| e == id).map(|(.., here)| *here) } { return Some(known) }
    let here = installed_with(id, &[]).await?;
    looks().push((id.to_string(), std::time::Instant::now(), here));
    Some(here)
}
/// `installed`, the shell started with these variables besides its own (tests: a home and a path of the test's).
async fn installed_with(id: &str, env: &[(&str, &std::path::Path)]) -> Option<bool> {
    let e = get(id)?;
    let all = std::iter::once(e.bin).chain(e.extra_bins.iter().copied()).map(|b| format!("command -v {b} >/dev/null 2>&1")).collect::<Vec<_>>().join(" && ");
    // (a login shell may say things of its own: the answer is a word nothing else says)
    let script = format!("{PATH_PREFIX}if {all}; then echo cloudos-engine:here; else echo cloudos-engine:none; fi");
    let mut shell = tokio::process::Command::new("bash");
    shell.args(["-lc", &script]).envs(env.iter().copied()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(10), shell.output()).await.ok()?.ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if text.contains("cloudos-engine:here") { Some(true) } else { text.contains("cloudos-engine:none").then_some(false) }
}

/// One engine of the catalog with what detection found (binary → path, version line): whether it has a terminal interface
/// of its own (`tui`), what a bot can be on it (bots.rs `engine_bot`; null — no bot runs on it yet), and what a bot's
/// worker can be there (bots.rs `engine_worker`: an adapter from before gives no `worker`, and its workers run on Claude
/// Code).
fn entry(e: &Engine, found: &Found) -> Value {
    let main = found.get(e.bin).filter(|(p, _)| !p.is_empty());
    let extras_ok = e.extra_bins.iter().all(|b| found.get(*b).map(|(p, _)| !p.is_empty()).unwrap_or(false));
    let missing: Vec<&str> = std::iter::once(e.bin).chain(e.extra_bins.iter().copied()).filter(|b| !found.get(*b).map(|(p, _)| !p.is_empty()).unwrap_or(false)).collect();
    json!({ "id": e.id, "title": e.title, "protocol": e.protocol, "icon": e.icon, "bin": e.bin, "npm": e.npm, "installed": main.is_some() && extras_ok,
        "path": main.map(|(p, _)| p.clone()), "version": main.map(|(_, v)| version_of(v)), "missing": missing, "login_hint": e.login_hint.now(), "model_flag": e.model_flag,
        "tui": !e.tui.is_empty(), "bot": crate::bots::engine_bot(e.id), "worker": crate::bots::engine_worker(e.id) })
}

/// Version from the first line of `--version` ("2.1.284 (Claude Code)", "codex-cli 0.158.0", "0.62.0"): the first
/// number with a dot.
pub(crate) fn version_of(line: &str) -> String {
    line.split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == ',' || c == '/').map(|t| t.trim_start_matches('v')).find(|t| t.contains('.') && t.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false)).unwrap_or(line).to_string()
}

/// "Engine set changed" stamp (relative to $HOME): the install command touches it at the end, and the catalog (main.rs
/// engines_list) is re-read even if its cache was filled while the install was running; otherwise "Chat with …" showed up in
/// the "+" menu only five minutes after "Done".
pub const STAMP: &str = ".cache/cloudos/engines.stamp";

/// Catalog version for the hub: STAMP mtime in seconds (0 means no installs yet)
pub fn stamp_secs() -> u64 {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/coder".into());
    std::fs::metadata(std::path::Path::new(&home).join(STAMP)).and_then(|m| m.modified()).ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)
}

/// Is the stamp newer than `since` (the catalog cache was filled before
/// the install finished)
pub fn stamp_after(since: std::time::SystemTime) -> bool {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/coder".into());
    stamp_after_in(std::path::Path::new(&home), since)
}
fn stamp_after_in(home: &std::path::Path, since: std::time::SystemTime) -> bool {
    std::fs::metadata(home.join(STAMP)).and_then(|m| m.modified()).map(|m| m > since).unwrap_or(false)
}

/// Engine install command (in a terminal, so the owner sees the progress): `npm install -g <packages>`; at the end the STAMP
/// mark and either "you can close this tab" or the engine itself after its post_install words (Antigravity without the gate: Google sign-in in
/// agy). `gate` means the engine will run through the project gate (Antigravity in Gemini API-key mode): no sign-in needed,
/// the tab can be closed.
pub fn install_cmd(e: &Engine, gate: bool) -> Vec<String> {
    let pkgs = e.npm.iter().map(|p| format!("{p}@latest")).collect::<Vec<_>>().join(" ");
    // (DeepSeek Harness is installed by a script of ours — dsh.rs —, the others by their vendors')
    // … and takes its lockfile from this very binary (dsh.rs `write_lock`): the script is told where it is (a binary
    // replaced under a running adapter has no path of its own any more: the script falls back to the installed one)
    let own = if e.id == crate::dsh::ID { std::env::current_exe().ok().filter(|p| p.is_file()).map(|p| format!("export CLOUDOS_AGENTD={}; ", crate::session::shell_quote(&p.to_string_lossy()))).unwrap_or_default() } else { String::new() };
    // (the code of the line is one in every language, and a text goes into it as a word of its own)
    let say = |words: &str| format!("echo {}", crate::session::shell_quote(words));
    let closed = || t!("This tab can be closed.");
    let pre = if e.install_sh.is_empty() { String::new() } else { format!("{}; {own}{}; echo; ", say(&t!("Installing {}: {}", e.title, if e.id == crate::dsh::ID { t!("its own Node.js and a pinned list of packages") } else { t!("the script of its vendor") })), crate::i18n::WORDS.shell(e.install_sh)) };
    let stamp = format!("( mkdir -p \"$HOME/.cache/cloudos\" && touch \"$HOME/{STAMP}\" ) 2>/dev/null || true; ");
    let tail = if e.post_install.is_empty() { format!("{}; exec bash -l", say(closed())) }
        else if gate { format!("{}; exec bash -l", say(&t!("{} will work through the project gate — no Google sign-in is needed. {}", e.title, closed()))) }
        else { format!("{}; sleep 4; exec {}", say(e.post_install.now()), e.bin) };
    // no npm packages (Antigravity: Google's script only) — skip the npm
    // step
    let done = format!("{} && {} --version", say(&t!("Done: {} is installed.", e.title)), e.bin);
    let main = if pkgs.is_empty() { done } else { format!("{}{}; npm install -g {pkgs} && echo && {done}", crate::i18n::WORDS.shell(ENSURE_NODE_SH), say(&t!("Installing {}: {}", e.title, format_args!("npm install -g {pkgs}")))) };
    vec!["bash".into(), "-lc".into(), format!("set -e; {pre}{main}; echo; {stamp}{tail}")]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_engines() {
        // what was found is remembered, the words beside it are of whoever asks
        let said = |l: crate::i18n::Lang| crate::i18n::with(l, || catalog(&Found::new()));
        let (ru, es) = (said(crate::i18n::Lang::Ru), said(crate::i18n::Lang::Es));
        assert!(ru.len() == ENGINES.len() && ru.iter().zip(&es).all(|(a, b)| a["id"] == b["id"] && a["login_hint"] != b["login_hint"]));
        assert!(!serde_json::to_string(&es).unwrap().contains(|c: char| ('\u{400}'..='\u{4ff}').contains(&c)), "{es:?}");
        assert!(is_acp("pi") && !is_acp("claude") && !is_acp("codex") && !is_acp("nope"));
        assert_eq!(title("pi"), "pi"); assert_eq!(title("x"), "Agent");
        // Gemini CLI is retired: out of the catalog (detect, install, the "+" menu, in_cmd), its conversations keep the title
        assert!(get("gemini").is_none() && !is_acp("gemini") && !is_agy("gemini") && !ENGINES.iter().any(|e| e.bin == "gemini" || e.npm.iter().any(|p| p.contains("gemini-cli"))));
        assert_eq!((title("gemini"), retired("gemini"), retired("pi"), retired("nope")), ("Gemini CLI", Some("Gemini CLI"), None, None));
        assert_eq!(retired_error("gemini").as_deref(), Some("The Gemini CLI engine has been retired: this chat can be read and exported, but not continued. Start a new chat on another engine."));
        assert!(retired_error("claude").is_none() && in_cmd(&["bash".into(), "-lic".into(), "exec gemini".into()]).is_none());
        assert_eq!(version_of("2.1.284 (Claude Code)"), "2.1.284"); assert_eq!(version_of("codex-cli 0.158.0"), "0.158.0"); assert_eq!(version_of("0.62.0"), "0.62.0"); assert_eq!(version_of("pi v1.0.0"), "1.0.0"); assert_eq!(version_of("omp/18.12.6"), "18.12.6");
        let c = install_cmd(get("pi").unwrap(), false); assert!(c[2].contains("npm install -g @earendil-works/pi-coding-agent@latest pi-acp@latest") && c[2].contains("ensure_node;") && c[2].contains("nodejs.org/dist/latest-v22.x"));
        let g = install_cmd(get("antigravity").unwrap(), true); assert!(g[2].contains("through the project gate") && g[2].ends_with("exec bash -l") && !g[2].contains("exec agy"), "{}", g[2]);
        let a = install_cmd(get("antigravity").unwrap(), false); assert!(a[2].contains("antigravity.google/cli/install.sh") && !a[2].contains("npm install") && !a[2].contains("ensure_node") && a[2].contains("Done: Antigravity is installed."), "{}", a[2]);
        assert!(a[2].contains(STAMP) && a[2].ends_with("exec agy") && !a[2].contains("exec bash -l") && a[2].find(STAMP).unwrap() < a[2].find("exec agy").unwrap(), "{}", a[2]);
        assert!(c[2].contains(STAMP) && c[2].ends_with("exec bash -l") && c[2].find(STAMP).unwrap() < c[2].find("This tab").unwrap(), "{}", c[2]);
        let dir = std::env::temp_dir().join(format!("agentd-stamp-{}", std::process::id())); let _ = std::fs::remove_dir_all(&dir);
        let before = std::time::SystemTime::now() - std::time::Duration::from_secs(5);
        assert!(!stamp_after_in(&dir, before), "without a stamp the cache holds");
        std::fs::create_dir_all(dir.join(".cache/cloudos")).unwrap(); std::fs::write(dir.join(STAMP), b"").unwrap();
        assert!(stamp_after_in(&dir, before) && !stamp_after_in(&dir, std::time::SystemTime::now() + std::time::Duration::from_secs(5)), "a stamp younger than the cache → read anew, an older one → not");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!is_acp("antigravity") && is_agy("antigravity") && !is_agy("pi"));
        assert!(is_acp("omp") && get("omp").unwrap().acp == &["omp", "acp"] && get("omp").unwrap().npm.is_empty() && get("omp").unwrap().install_sh.contains("omp.sh/install"));
        let o = install_cmd(get("omp").unwrap(), true); assert!(o[2].contains("--binary") && !o[2].contains("npm install") && o[2].ends_with("exec bash -l"), "{}", o[2]);
        assert_eq!(in_cmd(&["bash".into(), "-lic".into(), "exec omp --model x".into()]).map(|e| e.id), Some("omp")); assert!(get("antigravity").unwrap().acp.is_empty() && get("antigravity").unwrap().npm.is_empty());
        assert!(login_help("antigravity", "Internal error: agy process exited before emitting init event (code: 1)").unwrap().contains("Google OAuth"));
        assert!(login_help("antigravity", "spawn ENOENT").is_none() && login_help("pi", "authentication required").is_none());
        // DeepSeek Harness: an ACP engine with no terminal of its own, installed with its own Node at a pinned release
        let d = get("dsh").unwrap();
        assert!(is_acp("dsh") && !is_agy("dsh") && d.acp == &["dsh", "--profile", "acp"] && d.tui.is_empty() && d.npm.is_empty() && title("dsh") == "DeepSeek Harness");
        let i = install_cmd(d, true);
        assert!(i[2].contains(&format!("@deepseek-ai/dsh@{}", crate::dsh::VERSION)) && i[2].contains("its own Node.js and a pinned list of packages") && i[2].contains("export CLOUDOS_AGENTD=") && i[2].contains("npm ci --ignore-scripts") && !i[2].contains("npm install -g") && !i[2].contains("the script of its vendor") && i[2].ends_with("exec bash -l"), "{}", i[2]);
        assert!(i[2].contains(STAMP) && i[2].contains("Done: DeepSeek Harness is installed.") && a[2].contains("the script of its vendor"));
        assert!(in_cmd(&["bash".into(), "-lic".into(), "exec dsh --profile acp".into()]).map(|e| e.id) == Some("dsh"));
        assert!(login_help("dsh", r#"turn failed: llm-deepseek: no API key for provider route "deepseek-official""#).unwrap().contains("DEEPSEEK_API_KEY") && login_help("dsh", "turn failed: overloaded").is_none());
    }

    /// Whether one engine is here is told by its binaries — all of them: pi needs its adapter —, where the catalog looks for them, and none of
    /// them is run. An engine that is none of the catalog's is nowhere.
    #[tokio::test]
    async fn an_engine_is_installed_when_all_its_binaries_are() {
        use std::os::unix::fs::PermissionsExt;
        let home = std::env::temp_dir().join(format!("agentd-engines-{}", uuid::Uuid::new_v4()));
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let put = |name: &str| { let p = bin.join(name); std::fs::write(&p, format!("#!/bin/sh\ntouch '{}'\n", home.join("ran").display())).unwrap(); std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap(); };
        // (a home and a path of the test's own: what this machine has is no engine of the test's)
        let env = [("HOME", home.as_path()), ("PATH", std::path::Path::new("/usr/bin:/bin"))];
        assert_eq!((installed_with("pi", &env).await, installed_with("nope", &env).await), (Some(false), None));
        put("pi");
        assert_eq!(installed_with("pi", &env).await, Some(false), "without its adapter it is of no use");
        put("pi-acp");
        assert_eq!((installed_with("pi", &env).await, home.join("ran").exists()), (Some(true), false));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Each engine of the catalog says what a bot can be on it, installed or not.
    #[test]
    fn the_catalog_says_what_a_bot_can_be_on_each_engine() {
        let found: std::collections::HashMap<String, (String, String)> = [("codex".to_string(), ("/usr/bin/codex".to_string(), "codex-cli 0.163.0".to_string()))].into_iter().collect();
        let codex = entry(get("codex").unwrap(), &found);
        assert_eq!((codex["installed"].as_bool(), codex["version"].as_str(), codex["bot"]["modes"].clone(), codex["bot"]["delivery"].as_str()), (Some(true), Some("0.163.0"), json!(["full"]), Some("instructions")));
        for e in ENGINES {
            let v = entry(e, &Default::default());
            assert_eq!((v["installed"].as_bool(), v["bot"].clone()), (Some(false), crate::bots::engine_bot(e.id)), "{}", e.id);
            // what a worker can be there: every engine of the catalog names it (DeepSeek Harness too)
            assert_eq!(v["worker"], crate::bots::engine_worker(e.id), "{}", e.id);
            assert!(v["worker"]["modes"].is_object(), "{}", e.id);
            // no bot's own chat runs on DeepSeek Harness: its entry says so with a null, the others name a full bot
            if e.id == crate::dsh::ID { assert_eq!((v["bot"].clone(), v["tui"].as_bool()), (Value::Null, Some(false))); continue }
            assert!(v["bot"]["modes"].as_array().map(|m| m.contains(&json!("full"))).unwrap_or(false), "{}", e.id);
            assert_eq!(v["tui"].as_bool(), Some(true), "{}", e.id);
        }
        assert_eq!(entry(get("claude").unwrap(), &Default::default())["bot"]["modes"], json!(["dispatcher", "full"]));
    }
}

/// Sign-in hint from the start-up error text: Antigravity without a Google sign-in — the adapter fails with "agy process exited
/// before emitting init event" / "authentication required"; the other engines sign in through the gate or accounts, no hint
/// needed
pub fn login_help(engine: &str, error: &str) -> Option<String> {
    let e = get(engine)?;
    // DeepSeek Harness names a missing or refused key in its own words (dsh.rs)
    if e.id == crate::dsh::ID { return crate::dsh::login_hint(error) }
    if e.id != "antigravity" { return None }
    let t = error.to_ascii_lowercase();
    if t.contains("before emitting init") || t.contains("authentication") || t.contains("sign in") || t.contains("not signed") {
        let _ = e;
        Some(t!("Antigravity is not signed in to Google — open the agy terminal (menu “+” → “Antigravity TUI”), choose Google OAuth and follow the link; through the project gate no sign-in is needed — check the gate's key and address in the workspace's environment. After signing in send the message again.").to_string())
    } else { None }
}

/// Engine by a PTY command ("bash -lic \"exec pi\"", "agy --model …"): the first word of any argument that matches an
/// ACP engine binary. For a TUI from the "+" menu, so the engine configuration is prepared the same way as before a
/// session.
pub fn in_cmd(cmd: &[String]) -> Option<&'static Engine> {
    for a in cmd {
        for w in a.split_whitespace() {
            let w = w.rsplit('/').next().unwrap_or(w);
            if let Some(e) = ENGINES.iter().find(|e| (e.protocol == "acp" || e.protocol == "agy") && e.bin == w) { return Some(e) }
        }
    }
    None
}
