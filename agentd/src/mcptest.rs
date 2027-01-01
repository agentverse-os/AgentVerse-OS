//! Test kit for the MCP layout (mcp.rs): a temp workspace home with fake `claude` and `codex` called by absolute path —
//! the real CLIs are never started. The fakes keep their MCP lists where the real ones do and in their formats (Claude:
//! `$CLAUDE_CONFIG_DIR/.claude.json`, else `~/.claude.json`; Codex: `$CODEX_HOME/config.toml`, else
//! `~/.codex/config.toml`), so a profile is a separate state, and they log every call with
//! the config directory it ran in. They refuse to run unless HOME is a marked test home and every config directory
//! variable points inside it: a caller that forgot to isolate them gets a refusal, never a changed real config.
use std::path::{Path, PathBuf};

const FAKE: &str = r#"
import json, os, sys
engine, args = sys.argv[1], sys.argv[2:]
home = os.environ.get("HOME", "")
def inside(p): return os.path.realpath(p).startswith(os.path.realpath(home) + os.sep)
if not home or not os.path.exists(os.path.join(home, ".fake-test-home")): print("fake %s: HOME is not a test home, refusing" % engine, file=sys.stderr); sys.exit(3)
for var in ("CLAUDE_CONFIG_DIR", "CODEX_HOME", "XDG_CONFIG_HOME"):
    if os.environ.get(var) and not inside(os.environ[var]): print("fake %s: %s points outside the test home, refusing" % (engine, var), file=sys.stderr); sys.exit(3)
cdir = os.environ.get("CLAUDE_CONFIG_DIR", "") if engine == "claude" else os.environ.get("CODEX_HOME", "") if engine == "codex" else ""
open(os.path.join(home, "fake-calls.log"), "a").write("%s\t%s\t%s\n" % (engine, cdir or "-", " ".join(args)))
def jpath(): return os.path.join(cdir or home, ".claude.json")
def tpath(): return os.path.join(cdir or os.path.join(home, ".codex"), "config.toml")
def jload():
    try: return json.load(open(jpath()))
    except FileNotFoundError: return {}
def jsave(v): os.makedirs(os.path.dirname(jpath()), exist_ok=True); json.dump(v, open(jpath(), "w"), indent=2)
def q(s): return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'
def tload():
    try: text = open(tpath()).read()
    except FileNotFoundError: return {}
    out, cur = {}, None
    for l in text.splitlines():
        l = l.strip()
        if l.startswith("[mcp_servers.") and l.endswith("]"):
            n = l[len("[mcp_servers."):-1]
            cur = None if n.endswith(".env") else n
            if cur: out[cur] = []
        elif cur is not None and l: out[cur].append(l)
    return out
def tsave(t):
    os.makedirs(os.path.dirname(tpath()), exist_ok=True)
    open(tpath(), "w").write("".join("[mcp_servers.%s]\n%s\n" % (n, "\n".join(lines)) for n, lines in t.items()))
def parse_add(a):
    t, env, hd, pos, rest, url, i = "stdio", {}, {}, [], [], "", 0
    while i < len(a):
        x = a[i]
        if x == "--": rest = a[i + 1:]; break
        if x in ("-s", "--scope"): i += 2; continue
        if x in ("-t", "--transport"): t = a[i + 1]; i += 2; continue
        if x in ("-e", "--env"): k, v = a[i + 1].split("=", 1); env[k] = v; i += 2; continue
        if x in ("-H", "--header"): k, v = a[i + 1].split(":", 1); hd[k.strip()] = v.strip(); i += 2; continue
        if x == "--url": url = a[i + 1]; t = "http"; i += 2; continue
        pos.append(x); i += 1
    return t, env, hd, pos, rest, url
sub = args[:2]
if sub == ["mcp", "add"]:
    t, env, hd, pos, rest, url = parse_add(args[2:])
    name = pos[0]
    if os.path.exists(os.path.join(home, "fake-fail-%s-%s" % (engine, name))): print("boom: cannot add %s" % name); sys.exit(1)
    if os.path.exists(os.path.join(home, "fake-hang-%s" % engine)):
        import time; open(os.path.join(home, "fake-hang-pid"), "w").write(str(os.getpid())); time.sleep(600)
    if engine == "codex":
        d = tload()
        if t == "stdio": d[name] = ["command = " + q(rest[0]), "args = [" + ", ".join(q(x) for x in rest[1:]) + "]"] + (["[mcp_servers.%s.env]" % name] + ["%s = %s" % (k, q(v)) for k, v in env.items()] if env else [])
        else: d[name] = ["url = " + q(url)]
        tsave(d)
    else:
        if t == "stdio": cmd, cargs = rest[0], rest[1:]
        e = {"type": "stdio", "command": cmd, "args": cargs, "env": env} if t == "stdio" else {"type": t, "url": pos[1], "headers": hd}
        v = jload(); v.setdefault("mcpServers", {})[name] = e; jsave(v)
    hn = os.path.join(home, "fake-hang-after-%s" % engine)
    if os.path.exists(hn):
        cf = os.path.join(home, "fake-add-count-%s" % engine)
        n = (int(open(cf).read()) if os.path.exists(cf) else 0) + 1
        open(cf, "w").write(str(n))
        if n >= int(open(hn).read().strip() or "1"):
            import time; open(os.path.join(home, "fake-hang-pid"), "w").write(str(os.getpid())); time.sleep(600)
    print("Added MCP server %s" % name)
elif sub == ["mcp", "remove"]:
    name = [x for x in args[2:] if not x.startswith("-") and x != "user"][0]
    if engine == "codex":
        d = tload()
        if name not in d: print("not found"); sys.exit(1)
        del d[name]; tsave(d)
    else:
        v = jload()
        if name not in v.get("mcpServers", {}): print("No MCP server found with name: %s" % name); sys.exit(1)
        del v["mcpServers"][name]; jsave(v)
else:
    print("fake %s: %s" % (engine, " ".join(args)), file=sys.stderr); sys.exit(2)
"#;

/// A temp workspace home with the fakes; removed when dropped.
pub struct Home { pub env: crate::mcp::Env }
impl Drop for Home { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.env.home); } }

pub fn home() -> Home {
    use std::os::unix::fs::PermissionsExt;
    assert!(std::process::Command::new("python3").arg("--version").output().is_ok(), "the fake CLIs need python3");
    let h = std::env::temp_dir().join(format!("agentd-mcp-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
    let bin = h.join("fake-bin");
    std::fs::create_dir_all(&bin).unwrap(); std::fs::create_dir_all(h.join(".cloudos")).unwrap();
    std::fs::write(h.join(".fake-test-home"), b"").unwrap();
    std::fs::write(bin.join("fake.py"), FAKE).unwrap();
    let mut paths = Vec::new();
    for e in ["claude", "codex"] {
        let p = bin.join(e);
        std::fs::write(&p, format!("#!/bin/bash\nexec python3 -I \"{}\" {e} \"$@\"\n", bin.join("fake.py").display())).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        paths.push(p.to_string_lossy().into_owned());
    }
    Home { env: crate::mcp::Env { home: h.clone(), claude: paths[0].clone(), codex: paths[1].clone(), bridge_exe: "/usr/local/bin/cloudos-agentd".into(), bridge_socket: h.join(".cloudos/agentd/mcp-bridge.sock"), claude_default_dir: None, pi_dir: h.join(".pi/agent"), pi: crate::mcp::Pi::Absent } }
}

impl Home {
    pub fn path(&self) -> &Path { &self.env.home }
    /// A fake CLI called by hand, as the owner would in the workspace: this home, no config directory from the caller
    pub fn cli(&self, engine: &str) -> std::process::Command {
        let mut c = std::process::Command::new(self.env.bin(engine)); c.env("HOME", self.path());
        for v in crate::mcp::CONFIG_VARS { c.env_remove(v); }
        c
    }
    /// An account's config directory, as the core makes it (`claude-…` or `codex-…`)
    pub fn account(&self, id: &str) -> PathBuf { let d = self.env.home.join(".cloudos/accounts").join(id); std::fs::create_dir_all(&d).unwrap(); d }
    /// The calls since the last `clear`: (engine, its config directory or "-", arguments)
    pub fn calls(&self) -> Vec<(String, String, String)> {
        std::fs::read_to_string(self.env.home.join("fake-calls.log")).unwrap_or_default().lines().map(|l| { let mut it = l.splitn(3, '\t'); (it.next().unwrap_or("").into(), it.next().unwrap_or("").into(), it.next().unwrap_or("").into()) }).collect()
    }
    pub fn clear(&self) { let _ = std::fs::remove_file(self.env.home.join("fake-calls.log")); }
    /// Claude's entries in a config directory (None — the default one)
    pub fn claude_entries(&self, dir: Option<&Path>) -> serde_json::Map<String, serde_json::Value> {
        let f = dir.map(|d| d.join(".claude.json")).unwrap_or_else(|| self.env.home.join(".claude.json"));
        let v: serde_json::Value = std::fs::read(f).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        v.get("mcpServers").and_then(|m| m.as_object()).cloned().unwrap_or_default()
    }
    pub fn claude_names(&self, dir: Option<&Path>) -> Vec<String> { let mut n: Vec<String> = self.claude_entries(dir).keys().cloned().collect(); n.sort(); n }
    /// Codex's config text in a CODEX_HOME (None — `~/.codex`)
    pub fn codex_text(&self, dir: Option<&Path>) -> String { std::fs::read_to_string(dir.map(|d| d.join("config.toml")).unwrap_or_else(|| self.env.home.join(".codex/config.toml"))).unwrap_or_default() }
}
