// Desktop statics are embedded with rust-embed at compile time: without this cargo does not notice a new build in
// static/. The cloudos-agentd binary (the ../agentd crate) is embedded too: cloudd itself places it into
// workspaces, so one release artifact = core + adapter. If agentd is not built, an empty file is embedded and the
// deployment is silently skipped.
fn main() {
    println!("cargo:rerun-if-changed=static");
    for e in walk("static") {
        println!("cargo:rerun-if-changed={e}");
    }
    embed("../agentd/target/release/cloudos-agentd", "cloudos-agentd", "agentd is not built: cloudd will not be able to put cloudos-agentd into workspaces");
    // the same adapter linked statically (musl): goes to owner's servers, whose glibc may be older than the build
    // machine's; without it the servers get the workspace build
    embed("../agentd/target/x86_64-unknown-linux-musl/release/cloudos-agentd", "cloudos-agentd-musl", "agentd for musl is not built: the owner's servers will get the build for the glibc of the build host");
    // the "Agents" service (the ../agents crate): the core installs it on the host as a systemd unit — one
    // update package for everything
    embed("../agents/target/release/cloudos-agents", "cloudos-agents", "the service “Agents” is not built: cloudd will not install cloudos-agents on the host");
}
fn embed(src: &str, name: &str, warn: &str) {
    let src = std::path::Path::new(src);
    let dst = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join(name);
    println!("cargo:rerun-if-changed={}", src.display());
    match std::fs::read(src) {
        Ok(bytes) => std::fs::write(&dst, bytes).unwrap(),
        Err(_) => {
            println!("cargo:warning={warn} ({})", src.display());
            std::fs::write(&dst, []).unwrap();
        }
    }
}
fn walk(dir: &str) -> Vec<String> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() { out.extend(walk(p.to_str().unwrap())); } else { out.push(p.to_string_lossy().to_string()); }
        }
    }
    out
}
