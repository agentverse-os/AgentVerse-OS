//! The edge CA's public root for apps. An app that has to trust the certificates the edge issues — a bot that calls
//! another app of this server by its https address — used to mount the edge's whole data volume to read one file, and got
//! the CA's private keys and the keys of the server's certificates with it. The core keeps a directory instead that holds
//! that one file, `root.crt`, and names it to every stack as `${EDGE_CA_DIR}`; an app mounts it read-only. The passport
//! lets exactly that through (`hostaccess::Ctx::edge_ca_dir`): the same directory writable or with any further mount
//! option, through a named volume, a file inside it or anything else of the core stays danger.

use crate::model::AppManifest;
use crate::service::Service;
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// The directory under the core's state directory, and the one file in it.
pub const DIR: &str = "edge-ca";
pub const FILE: &str = "root.crt";

/// The certificates of a PEM text and nothing else, written anew: every `BEGIN CERTIFICATE` … `END CERTIFICATE` block with
/// its lines of base64. What tools put around the blocks — a byte-order mark, `subject=` and `issuer=` lines, bag
/// attributes, blanks — is dropped, so nothing but certificate blocks can reach the published file. None — there is no
/// certificate, or the text marks any other kind of block anywhere (a key above all; also run together with a
/// certificate's marker on one line, as in a file joined without a line break): then nothing of it is published.
pub fn certificates_only(pem: &[u8]) -> Option<String> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let text = std::str::from_utf8(pem).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let base64 = |l: &str| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
    let (mut out, mut block): (String, Option<Vec<&str>>) = (String::new(), None);
    for line in text.lines().map(str::trim) {
        match block.take() {
            // outside a block: a marker of anything but a certificate refuses the file, the rest is a tool's note
            None => match line {
                BEGIN => block = Some(vec![]),
                l if l.contains("-----BEGIN") || l.contains("-----END") => return None,
                _ => {}
            },
            // inside a block: base64 until its end, nothing else
            Some(mut body) => match line {
                END if !body.is_empty() => {
                    out.push_str(BEGIN);
                    out.push('\n');
                    for l in &body { out.push_str(l); out.push('\n'); }
                    out.push_str(END);
                    out.push('\n');
                }
                l if base64(l) => { body.push(l); block = Some(body); }
                _ => return None,
            },
        }
    }
    (block.is_none() && !out.is_empty()).then_some(out)
}

impl Service {
    /// `${EDGE_CA_DIR}` of every stack.
    pub(crate) fn edge_ca_dir(&self) -> PathBuf { self.cfg.state_dir.join(DIR) }

    /// The root certificate of the edge's internal CA: the copy the installer left in the state directory, or the edge's
    /// volume itself (`CLOUDD_EDGE_CA_PATH`). None — the edge has no CA of its own (certificates of a public one).
    pub(crate) fn edge_ca_pem(&self) -> Option<Vec<u8>> { self.edge_ca_source().map(|(_, pem)| pem) }

    /// The same, with the file it was read from.
    fn edge_ca_source(&self) -> Option<(PathBuf, Vec<u8>)> {
        let candidates = [self.cfg.state_dir.join("ca.crt"), PathBuf::from(std::env::var("CLOUDD_EDGE_CA_PATH").unwrap_or_else(|_| "/var/lib/docker/volumes/03-edge_caddy-data/_data/caddy/pki/authorities/local/root.crt".into()))];
        candidates.into_iter().find_map(|p| std::fs::read(&p).ok().map(|pem| (p, pem)))
    }

    /// What a stack must find on the host when its containers start: the CA's root, if it mounts it, and its view of Docker,
    /// if it reads Docker (`docker_view_prepare`). `compose` is the text about to be handed over. The root is brought up to
    /// date before every deploy — the text may name the directory in a way a search does not find (through another variable,
    /// with `..` in the path); a failure stops only the deploy of a stack that visibly mounts it. A link put in the
    /// directory's place is the passport's to refuse (`hostaccess::Ctx::edge_ca_dir`), before this is reached.
    pub(crate) async fn deploy_prepare(&self, m: &AppManifest, compose: &str) -> Result<()> {
        if let Err(e) = self.edge_ca_publish() {
            if compose.contains("EDGE_CA_DIR") || compose.contains(&*self.edge_ca_dir().to_string_lossy()) { return Err(e.context(said!("{}: the edge root certificate for the app was not prepared — the deployment is cancelled", m.name))) }
            tracing::warn!("the edge root certificate for apps was not prepared: {e:#}");
        }
        self.docker_view_prepare(m, compose).await
    }

    /// The directory exists and holds the CA's current root and nothing else. Without a root to publish it stays as it is —
    /// empty on a host whose edge has no CA of its own: the mount then finds a directory, and Docker does not make the path
    /// itself. The core runs as root: nothing here follows a link — a link or a file where the directory should be, or a
    /// directory where the certificate should be, is an error for the owner to look at, never a place to write through.
    pub(crate) fn edge_ca_publish(&self) -> Result<()> {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        // two deploys at once in this process write one after the other
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let dir = self.edge_ca_dir();
        let is_dir = |p: &Path| std::fs::symlink_metadata(p).map(|m| m.file_type().is_dir());
        match is_dir(&dir) {
            Ok(true) => {}
            Ok(false) => bail!(said!("{}: in place of the directory with the root certificate there is something that is not a directory", dir.display())),
            Err(_) => {
                std::fs::create_dir_all(&self.cfg.state_dir).with_context(|| said!("{}: could not create the directory", self.cfg.state_dir.display()))?;
                // made meanwhile by another process of the core (the CLI next to the service): fine, if it is a directory
                if let Err(e) = std::fs::create_dir(&dir) { if !is_dir(&dir).unwrap_or(false) { return Err(e).with_context(|| said!("{}: could not create the directory", dir.display())) } }
            }
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))?;
        let Some((from, source)) = self.edge_ca_source() else { sweep(&dir); return Ok(()) };
        // what is published is built from the certificate blocks of the source, never the source as it is
        let Some(pem) = certificates_only(&source) else {
            tracing::warn!("the edge root certificate was not given to apps: the source file has no certificate, or has something besides certificates (a key?) — check {}", from.display());
            sweep(&dir);
            return Ok(())
        };
        let file = dir.join(FILE);
        match std::fs::symlink_metadata(&file) {
            Ok(m) if m.file_type().is_dir() => bail!(said!("{}: there is a directory in place of the certificate", file.display())),
            Ok(m) if m.file_type().is_file() && std::fs::read(&file).ok().as_deref() == Some(pem.as_bytes()) => { sweep(&dir); return Ok(()) }
            _ => {}
        }
        // a new file moved into place: a container that has the directory mounted reads either the old root or the new one.
        // The new file has a name of its own (another process of the core may be writing its own right now), is made anew
        // (`create_new` refuses a path that exists, a link included), gets its mode on the open file, and the move replaces
        // a link at the target instead of following it
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let new = dir.join(format!(".{FILE}.{}.{stamp}.new", std::process::id()));
        let written = (|| -> Result<()> {
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(&new).with_context(|| said!("{}: could not create", new.display()))?;
            f.write_all(pem.as_bytes()).with_context(|| said!("{}: could not write", new.display()))?;
            f.set_permissions(std::fs::Permissions::from_mode(0o644))?;
            drop(f);
            std::fs::rename(&new, &file).with_context(|| said!("{}: could not write", file.display()))
        })();
        if written.is_err() { let _ = std::fs::remove_file(&new); }
        written?;
        sweep(&dir);
        Ok(())
    }
}

/// Whatever else lies in the directory goes — a file, or a link (the link itself, not what it points to): an app the owner
/// let mount the directory writable could leave anything there, and the next app reads what is there. A new file that
/// another process of the core is writing right now (younger than a minute) stays; a directory is not walked into, it is
/// named in the log for the owner.
fn sweep(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let (name, path) = (e.file_name(), e.path());
        if name == FILE { continue }
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        let being_written = meta.file_type().is_file() && name.to_string_lossy().starts_with(&format!(".{FILE}.")) && meta.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < std::time::Duration::from_secs(60));
        if being_written { continue }
        if meta.file_type().is_dir() { tracing::warn!("{}: a foreign directory lies in the directory with the edge root certificate — remove it", path.display()); continue }
        match std::fs::remove_file(&path) {
            Ok(()) => tracing::warn!("{}: something foreign in the directory with the edge root certificate — removed", path.display()),
            Err(err) => tracing::warn!("{}: something foreign in the directory with the edge root certificate could not be removed: {err}", path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CERT: &str = "-----BEGIN CERTIFICATE-----\nMIIBinvented\n-----END CERTIFICATE-----\n";

    #[test]
    fn only_the_certificate_blocks_of_a_file_are_taken() {
        let take = |s: &str| certificates_only(s.as_bytes());
        assert_eq!(take(CERT).as_deref(), Some(CERT));
        assert_eq!(take(&format!("{CERT}{CERT}")), Some(format!("{CERT}{CERT}")), "a chain");
        // what real files carry around the blocks is dropped: line endings of Windows, a byte-order mark, the lines openssl
        // and a PKCS#12 export put before the block, blanks
        assert_eq!(take(&CERT.replace('\n', "\r\n")).as_deref(), Some(CERT));
        assert_eq!(take(&format!("\u{feff}{CERT}")).as_deref(), Some(CERT));
        assert_eq!(take(&format!("subject=CN = Local Authority\nissuer=CN = Local Authority\n{CERT}")).as_deref(), Some(CERT));
        assert_eq!(take(&format!("Bag Attributes\n    friendlyName: root\nsubject=/CN=x\n\n  {}  \n\n", CERT.trim_end().replace('\n', "  \n  "))).as_deref(), Some(CERT));
        assert_eq!(take(&format!("{}\n# the next one\n{CERT}", CERT.trim_end())), Some(format!("{CERT}{CERT}")));
        assert_eq!(take(""), None);
        assert_eq!(take("not a pem"), None);
        assert_eq!(certificates_only(&[0xff, 0xfe]), None);
        for key in ["PRIVATE KEY", "EC PRIVATE KEY", "RSA PRIVATE KEY", "ENCRYPTED PRIVATE KEY", "OPENSSH PRIVATE KEY", "TRUSTED CERTIFICATE", "CERTIFICATE REQUEST"] {
            let block = format!("-----BEGIN {key}-----\ninvented\n-----END {key}-----\n");
            assert_eq!(take(&format!("{CERT}{block}")), None, "{key} after the certificate");
            assert_eq!(take(&format!("{block}{CERT}")), None, "{key} before the certificate");
            assert_eq!(take(&format!("  -----BEGIN {key}-----  \ninvented\n")), None, "{key} with spaces, without an end");
            // a certificate without a final line break joined to another block: the two markers stand on one line
            assert_eq!(take(&format!("{}{block}", CERT.trim_end())), None, "{key} right next to it");
            assert_eq!(take(&format!("note -----BEGIN {key}-----\n{CERT}")), None, "{key} in the middle of a line");
        }
        // inside a block nothing but base64, and a block must end
        for bad in [CERT.replace("MIIBinvented", "MIIB invented"), CERT.replace("MIIBinvented\n", ""), "-----BEGIN CERTIFICATE-----\nMIIB\n".to_string(), CERT.replace("MIIBinvented", "MIIB\nkey: invented"),
                    CERT.replace("-----END CERTIFICATE-----", "-----END CERTIFICATE----- x"), CERT.replace("MIIBinvented", "MIIB\u{200b}invented"), CERT.replace("MIIBinvented", "MIIB\n\ninvented"),
                    format!("-----BEGIN CERTIFICATE-----\n{CERT}")] {
            assert_eq!(take(&bad), None, "{bad:?}");
        }
    }

    async fn core(d: &Path) -> Service {
        let s = crate::tests::test_service(d, crate::tests::fake_incus(d, Default::default()).await);
        std::fs::create_dir_all(d.join("repo")).unwrap();
        std::os::unix::fs::symlink(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../store")).canonicalize().unwrap(), d.join("repo/store")).unwrap();
        std::fs::create_dir_all(&s.cfg.state_dir).unwrap();
        s
    }
    fn names(dir: &Path) -> Vec<String> { let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect(); v.sort(); v }

    /// The directory the stacks mount: made before any deploy, holds the root and nothing else, follows a new root, is left
    /// alone when the source is not a certificate, and every stack's env names it.
    #[tokio::test]
    async fn the_public_root_is_published_for_the_stacks() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path()).await;
        let (dir, file, src) = (s.edge_ca_dir(), s.edge_ca_dir().join(FILE), s.cfg.state_dir.join("ca.crt"));
        assert_eq!(dir, s.cfg.state_dir.join("edge-ca"));
        let m = s.manifest("pipecat-voice").unwrap();
        let env = s.app_env_dry(&m, Some(8450), None, None).unwrap();
        assert_eq!(env.iter().find(|(k, _)| k == "EDGE_CA_DIR").map(|(_, v)| v.clone()), Some(dir.display().to_string()));
        // no internal CA: an empty directory before any deploy — also of a stack that names it in a way a search of the text
        // does not find — so that the mount finds one and Docker does not make the path itself
        assert!(!dir.exists());
        s.deploy_prepare(&m, "services:\n  app:\n    image: x\n").await.unwrap();
        assert!(dir.is_dir() && names(&dir).is_empty());
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o755);
        // the root appears, written anew from the blocks of the source: what a tool put around them is not published
        std::fs::write(&src, format!("\u{feff}subject=CN = invented\r\n{}", CERT.replace('\n', "\r\n"))).unwrap();
        s.deploy_prepare(&m, &format!("{{\"services\":{{\"app\":{{\"image\":\"x\",\"volumes\":[\"{}:/edge-ca:ro\"]}}}}}}", dir.display())).await.unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), CERT);
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o644);
        assert_eq!(names(&dir), [FILE], "the certificate alone");
        // a new root replaces it
        let other = CERT.replace("invented", "another");
        std::fs::write(&src, &other).unwrap();
        s.edge_ca_publish().unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), other);
        // a source with anything but certificates in it is never published: what was there stays
        std::fs::write(&src, format!("{CERT}-----BEGIN EC PRIVATE KEY-----\ninvented\n-----END EC PRIVATE KEY-----\n")).unwrap();
        s.edge_ca_publish().unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), other);
        assert_eq!(names(&dir), [FILE]);
    }

    /// The core runs as root and writes here before every deploy: nothing is written through a link, whatever was left in
    /// the directory (an app that the owner let mount it writable could leave anything). A link at the certificate's place
    /// is replaced, not followed; what else lies there is removed — a link as a link; a new file another process is writing
    /// stays; a link or a file in the directory's place and a directory in the certificate's place are errors — and stop
    /// only the deploy of a stack that visibly mounts the directory.
    #[tokio::test]
    async fn nothing_is_written_through_a_link_and_nothing_else_stays() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path()).await;
        let m = s.manifest("pipecat-voice").unwrap();
        let (dir, file, state) = (s.edge_ca_dir(), s.edge_ca_dir().join(FILE), s.cfg.state_dir.clone());
        std::fs::write(state.join("ca.crt"), CERT).unwrap();
        let secret = state.join("internal.token");
        std::fs::write(&secret, "invented-token").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let secret_intact = || std::fs::read_to_string(&secret).unwrap() == "invented-token" && std::fs::metadata(&secret).unwrap().permissions().mode() & 0o777 == 0o600;
        s.edge_ca_publish().unwrap();
        // links where a new file used to be made and where the certificate lies, a stray file, a stray link
        std::fs::remove_file(&file).unwrap();
        symlink(&secret, dir.join(format!(".{FILE}.new"))).unwrap();
        symlink(&secret, &file).unwrap();
        symlink(&state, dir.join("up")).unwrap();
        std::fs::write(dir.join("evil.crt"), "invented").unwrap();
        s.edge_ca_publish().unwrap();
        assert!(secret_intact(), "the file the links led to is not touched");
        assert!(std::fs::symlink_metadata(&file).unwrap().file_type().is_file() && std::fs::read_to_string(&file).unwrap() == CERT);
        assert_eq!(names(&dir), [FILE]);
        assert!(state.join("ca.crt").exists(), "a link to a directory is removed as a link");
        // a link to a file with the very same text is no certificate of ours either
        let twin = state.join("twin");
        std::fs::write(&twin, CERT).unwrap();
        std::fs::remove_file(&file).unwrap();
        symlink(&twin, &file).unwrap();
        s.edge_ca_publish().unwrap();
        assert!(std::fs::symlink_metadata(&file).unwrap().file_type().is_file() && twin.exists());
        // a new file of another process, being written right now, is left; a directory is not walked into
        let theirs = dir.join(format!(".{FILE}.1.2.new"));
        std::fs::write(&theirs, "half").unwrap();
        std::fs::create_dir(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/x"), "kept for the owner to look at").unwrap();
        s.edge_ca_publish().unwrap();
        assert_eq!(names(&dir), [theirs.file_name().unwrap().to_string_lossy().into_owned(), FILE.to_string(), "sub".to_string()]);
        std::fs::remove_file(&theirs).unwrap();
        std::fs::remove_dir_all(dir.join("sub")).unwrap();
        // a directory where the certificate should be: an error, and only for a stack that mounts the directory
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(format!("{:#}", s.edge_ca_publish().unwrap_err()).contains("there is a directory in place of"));
        s.deploy_prepare(&m, "services:\n  app:\n    image: x\n").await.unwrap();
        assert!(format!("{:#}", s.deploy_prepare(&m, "services:\n  app:\n    image: x\n    volumes: [\"${EDGE_CA_DIR}:/edge-ca:ro\"]\n").await.unwrap_err()).contains("the deployment is cancelled"));
        // the directory itself replaced by a link to the core's state directory: not followed, its mode untouched
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&state, &dir).unwrap();
        assert!(format!("{:#}", s.edge_ca_publish().unwrap_err()).contains("not a directory"));
        assert_eq!(std::fs::metadata(&state).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(secret_intact() && !state.join(FILE).exists());
    }

    /// A link in the directory's place leads elsewhere — into the rest of the core's state: the passport then takes the
    /// mount for what it leads to and asks, while the same text with the directory in place asks nothing.
    #[tokio::test]
    async fn a_link_in_the_directorys_place_is_no_public_root_for_the_passport() {
        let d = tempfile::tempdir().unwrap();
        let s = core(d.path()).await;
        let m = s.manifest("pipecat-voice").unwrap();
        let (dir, state) = (s.edge_ca_dir(), s.cfg.state_dir.clone());
        let env = s.app_env_dry(&m, Some(8450), None, None).unwrap();
        let ask = |text: &str| -> Vec<String> { s.host_access_judge(&m, text, &env, &[], false).unwrap().1.into_iter().filter(|i| i.level != crate::hostaccess::Level::Info).map(|i| i.key).collect() };
        let forms = ["services:\n  app:\n    image: x\n    volumes: [\"${EDGE_CA_DIR}:/edge-ca:ro\"]\n".to_string(),
                     format!("services:\n  app:\n    image: x\n    volumes: [\"{}//edge-ca:/c:ro\"]\n", state.display()),
                     "services:\n  app:\n    image: x\n    volumes: [{ type: bind, source: \"${EDGE_CA_DIR}\", target: /c, read_only: true }]\n".to_string()];
        // not there yet (it is made before the deploy), then in place
        for f in &forms { assert_eq!(ask(f), Vec::<String>::new(), "the directory is not there yet: {f}"); }
        s.edge_ca_publish().unwrap();
        for f in &forms { assert_eq!(ask(f), Vec::<String>::new(), "the directory is in its place: {f}"); }
        // a link to the state directory in its place
        std::fs::remove_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(&state, &dir).unwrap();
        for f in &forms { assert_eq!(ask(f), vec![format!("host_system_path:{}", dir.display())], "a link in place of the directory: {f}"); }
        // and the catalog's own app, as it is written
        let text = std::fs::read_to_string(s.cfg.store_dir().join("pipecat-voice/compose.yaml")).unwrap();
        assert!(ask(&text).contains(&format!("host_system_path:{}", dir.display())));
        std::fs::remove_file(&dir).unwrap();
        assert_eq!(ask(&text), vec!["host_network".to_string(), "build".to_string()]);
    }
}
