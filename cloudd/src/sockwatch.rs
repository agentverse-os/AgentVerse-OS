//! Containers that hold a Docker socket nobody listens on any more.
//!
//! Docker on the host runs with live-restore: when the daemon restarts (a package upgrade does that), the containers keep
//! running and `/var/run/docker.sock` is created anew. A container that has the socket bind-mounted keeps the file it was
//! started with, and every call it makes fails with "Cannot connect to the Docker daemon". On a live server this left the
//! app orchestrator (Komodo's periphery) and the read-only socket proxy dead for nine days: every Store app showed
//! "down", and an app update would have failed half-way — after its new manifest was saved. The same story as the edge
//! and the Tailscale socket (`service.rs` `edge_lost_tailscale`).
//!
//! The watch: once a minute every running container with the host's Docker socket bind-mounted is looked at through its
//! own root (`/proc/<pid>/root<destination>`). When the file it sees there is not the host's socket — another device or
//! inode — the container is restarted: it comes up with the socket of today. One container not more often than once in
//! ten minutes: a restart that did not help must not become a loop. What cannot be told (the host's socket is not there,
//! the container's root cannot be read) restarts nothing.
use crate::service::Service;
use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{Duration, Instant};

/// How often the containers are looked at.
const EVERY: Duration = Duration::from_secs(60);
/// One container is not restarted again sooner than this.
const AGAIN: Duration = Duration::from_secs(600);

/// A file as the kernel knows it: (device, inode), links followed. None — it is not there or cannot be read.
pub(crate) fn file_id(p: &Path) -> Option<(u64, u64)> { std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino())) }

/// Where a container has the host's socket: the destinations of its bind mounts whose source is that very file, however
/// the path to it is spelled (`/var/run` is a link to `/run`).
pub(crate) fn socket_mounts(mounts: &[(String, String)], socket: &Path) -> Vec<String> {
    let Some(host) = file_id(socket) else { return Vec::new() };
    mounts.iter().filter(|(src, dst)| dst.starts_with('/') && file_id(Path::new(src)) == Some(host)).map(|(_, dst)| dst.clone()).collect()
}

/// The file a container sees at `dest`, through the root of its process.
pub(crate) fn seen_at(root: &Path, dest: &str) -> Option<(u64, u64)> { file_id(&root.join(dest.trim_start_matches('/'))) }

/// Whether what a container sees is not the host's socket any more. Either side unknown — not stale.
pub(crate) fn stale(host: Option<(u64, u64)>, seen: Option<(u64, u64)>) -> bool { matches!((host, seen), (Some(h), Some(s)) if h != s) }

impl Service {
    /// The watch described at the top of this file.
    pub fn start_docker_sock_watch(&self) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut restarted: HashMap<String, Instant> = HashMap::new();
            loop {
                tokio::time::sleep(EVERY).await;
                let socket = me.cfg.docker_socket.clone();
                let host = file_id(&socket);
                if host.is_none() { continue }
                // Docker itself does not answer — the next pass
                let Ok(holders) = me.docker.socket_holders(&socket).await else { continue };
                restarted.retain(|_, at| at.elapsed() < AGAIN);
                for (name, pid, dests) in holders {
                    if restarted.contains_key(&name) { continue }
                    let root = format!("/proc/{pid}/root");
                    if !dests.iter().any(|d| stale(host, seen_at(Path::new(&root), d))) { continue }
                    tracing::warn!("{name}: holds a Docker socket that is no longer there (the Docker daemon was restarted) — restarting the container");
                    let _ = me.store.event("docker", &name, t!("the container was restarted: after a restart of Docker it held the former socket and could not reach Docker"));
                    if let Err(e) = me.docker.restart_container(&name).await { tracing::warn!("{name}: could not restart it: {e:#}"); }
                    restarted.insert(name, Instant::now());
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("cloudd-sockwatch-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The live server's case, with files for sockets: the daemon restarted, the socket file was made anew, and a
    /// container started before that still sees the old one; a container started after sees today's.
    #[test]
    fn a_container_started_before_the_sockets_file_was_made_anew_holds_a_stale_one() {
        let d = tmp();
        let run = d.join("run"); std::fs::create_dir_all(&run).unwrap();
        // /var/run is a link to /run on the host
        std::fs::create_dir_all(d.join("var")).unwrap();
        std::os::unix::fs::symlink(&run, d.join("var/run")).unwrap();
        let sock = run.join("docker.sock");
        std::fs::write(&sock, b"").unwrap();
        // two containers bind-mount it (a hard link stands for the bind mount: the same file under the container's root)
        let (old, new) = (d.join("old-root"), d.join("new-root"));
        for r in [&old, &new] { std::fs::create_dir_all(r.join("var/run")).unwrap(); }
        std::fs::hard_link(&sock, old.join("var/run/docker.sock")).unwrap();
        let host = file_id(&sock);
        assert!(host.is_some() && !stale(host, seen_at(&old, "/var/run/docker.sock")), "before the daemon restarts both see the socket");
        // the daemon restarts: the file is removed and made anew — another inode at the same path
        std::fs::rename(&sock, run.join("gone")).unwrap();
        std::fs::write(&sock, b"").unwrap();
        std::fs::hard_link(&sock, new.join("var/run/docker.sock")).unwrap();
        let host = file_id(&sock);
        assert!(stale(host, seen_at(&old, "/var/run/docker.sock")), "the container from before the restart holds the old file");
        assert!(!stale(host, seen_at(&new, "/var/run/docker.sock")), "one started after it sees today's");
        // nothing is restarted on a guess: no socket on the host, no file in the container, a root that is not there
        assert!(!stale(None, seen_at(&old, "/var/run/docker.sock")));
        assert!(!stale(host, seen_at(&new, "/var/run/other.sock")));
        assert!(!stale(host, seen_at(&d.join("no-such-root"), "/var/run/docker.sock")));
        // which mounts are the socket: by the file, whichever way its path is spelled; other sources and odd destinations are not
        let spelled = d.join("var/run/docker.sock").to_string_lossy().into_owned();
        let mounts = vec![
            (spelled, "/var/run/docker.sock".to_string()),
            (sock.to_string_lossy().into_owned(), "/run/docker.sock".to_string()),
            (run.join("gone").to_string_lossy().into_owned(), "/old.sock".to_string()),
            (d.join("data").to_string_lossy().into_owned(), "/data".to_string()),
            (sock.to_string_lossy().into_owned(), "relative".to_string()),
        ];
        assert_eq!(socket_mounts(&mounts, &sock), vec!["/var/run/docker.sock".to_string(), "/run/docker.sock".to_string()]);
        assert!(socket_mounts(&mounts, &d.join("no.sock")).is_empty(), "no socket on the host — nothing to compare with");
        let _ = std::fs::remove_dir_all(&d);
    }
}
