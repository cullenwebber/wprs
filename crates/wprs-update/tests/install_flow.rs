//! The install, rollback and rollback-on-failure paths against a temporary
//! install: a signed feed and bundles served over local HTTP, and small
//! Python stand-ins for the wprs binary (they answer `update version`,
//! `update migrate` and `serve` with /__wprs/health on a SO_REUSEPORT
//! socket, like the real one).

#![cfg(unix)]

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wprs_update::archive;
use wprs_update::feed::{self, Feed, Release};
use wprs_update::health;
use wprs_update::install::{
    self, Host, Journal, Layout, Options, Restart, RollbackOptions, ServeArgs,
};
use wprs_update::keys::{PublicKey, SecretKey};
use wprs_update::status::{self, State};
use wprs_update::version::Version;

const TARGET: &str = "x86_64-unknown-linux-gnu";

/// A fake wprs. `migrate` sets the "database" (a file next to the config)
/// to DB_VERSION; BROKEN servers exit before listening.
fn fake_binary(version: &str, db_version: u32, broken: bool) -> Vec<u8> {
    format!(
        r#"#!/usr/bin/env python3
import json, os, signal, socket, sys
from http.server import BaseHTTPRequestHandler, HTTPServer
VERSION = "{version}"
DB_VERSION = {db_version}
BROKEN = {broken}
args = sys.argv[1:]
def opt(name):
    return args[args.index(name) + 1] if name in args else None
if args[:2] == ["update", "version"]:
    print(VERSION); sys.exit(0)
if args[:2] == ["update", "migrate"]:
    db = os.path.join(os.path.dirname(opt("--config")), "db_version")
    if int(open(db).read()) < DB_VERSION:
        open(db, "w").write(str(DB_VERSION)); print("Migrated to wprs_db_version %d." % DB_VERSION)
    sys.exit(0)
if args[:1] == ["serve"]:
    if BROKEN:
        sys.exit(3)
    host, port = opt("--listen").rsplit(":", 1)
    class H(BaseHTTPRequestHandler):
        def do_GET(self):
            body = json.dumps({{"service": "wprs", "status": "ok", "version": VERSION, "pid": os.getpid()}}).encode()
            self.send_response(200); self.send_header("content-length", str(len(body))); self.end_headers(); self.wfile.write(body)
        def log_message(self, *a):
            pass
    class S(HTTPServer):
        def server_bind(self):
            self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEPORT, 1)
            super().server_bind()
    server = S((host, int(port)), H)
    signal.signal(signal.SIGTERM, lambda *a: os._exit(0))
    server.serve_forever()
sys.exit(2)
"#,
        broken = if broken { "True" } else { "False" }
    )
    .into_bytes()
}

/// Serves fixed paths over HTTP/1.1 until the test ends.
struct FileServer {
    addr: SocketAddr,
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl FileServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let files: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let shared = Arc::clone(&files);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let files = Arc::clone(&shared);
                std::thread::spawn(move || serve_one(stream, &files));
            }
        });
        Self { addr, files }
    }

    fn put(&self, path: &str, bytes: Vec<u8>) -> String {
        self.files.lock().unwrap().insert(path.into(), bytes);
        format!("http://{}{path}", self.addr)
    }
}

fn serve_one(mut stream: TcpStream, files: &Mutex<HashMap<String, Vec<u8>>>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let head = String::from_utf8_lossy(&buf).into_owned();
    let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
    let body = files.lock().unwrap().get(&path).cloned();
    let _ = match body {
        Some(body) => {
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(&body)
        }
        None => stream
            .write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"),
    };
}

/// GET over plain HTTP (the runtime's host uses wprs's HTTP client).
fn http_get(url: &str) -> Result<Vec<u8>, String> {
    let rest = url.strip_prefix("http://").ok_or("http only")?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let mut s = TcpStream::connect(host).map_err(|e| e.to_string())?;
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )
    .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    s.read_to_end(&mut out).map_err(|e| e.to_string())?;
    let split = out.windows(4).position(|w| w == b"\r\n\r\n").ok_or("bad")?;
    if !out.starts_with(b"HTTP/1.1 200") {
        return Err(String::from_utf8_lossy(&out[..split]).into_owned());
    }
    Ok(out[split + 4..].to_vec())
}

/// The "database" is a file holding wprs_db_version; a backup is a copy.
struct TestHost {
    db: PathBuf,
    seen: i64,
}

impl Host for TestHost {
    fn fetch(&mut self, url: &str, _limit: usize) -> Result<Vec<u8>, String> {
        http_get(url)
    }
    fn seen_feed(&mut self) -> i64 {
        self.seen
    }
    fn remember_feed(&mut self, feed: &Feed) {
        self.seen = feed.generated_at;
    }
    fn db_version(&mut self) -> Result<u32, String> {
        fs::read_to_string(&self.db)
            .map_err(|e| e.to_string())?
            .trim()
            .parse()
            .map_err(|_| "db".into())
    }
    fn backup_database(&mut self, label: &str) -> Result<Option<PathBuf>, String> {
        let backup = self.db.with_file_name(format!("db_version.backup-{label}"));
        fs::copy(&self.db, &backup).map_err(|e| e.to_string())?;
        Ok(Some(backup))
    }
    fn restore_database(&mut self, backup: &Path) -> Result<(), String> {
        fs::copy(backup, &self.db)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

struct Site {
    dir: PathBuf,
    layout: Layout,
    config: PathBuf,
    listen: SocketAddr,
    server: Option<Child>,
}

impl Site {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("wprs-update-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("site");
        fs::create_dir_all(root.join("wp-admin")).unwrap();
        fs::create_dir_all(root.join("wp-content/themes/twentytwentyfive")).unwrap();
        fs::create_dir_all(root.join("wp-content/uploads")).unwrap();
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(root.join("wp-admin/old.css"), "old").unwrap();
        fs::write(
            root.join("wp-content/themes/twentytwentyfive/style.css"),
            "old theme",
        )
        .unwrap();
        fs::write(root.join("wp-content/uploads/photo.jpg"), "keep me").unwrap();
        let binary = dir.join("bin/wprs");
        fs::write(&binary, fake_binary("1.0.0", 1, false)).unwrap();
        archive::set_mode(&binary, 0o755).unwrap();
        let config = root.join("wprs.toml");
        fs::write(&config, "").unwrap();
        fs::write(root.join("db_version"), "1").unwrap();
        let listen = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        Self {
            dir,
            layout: Layout::new(binary, root),
            config,
            listen,
            server: None,
        }
    }

    fn host(&self) -> TestHost {
        TestHost {
            db: self.layout.root.join("db_version"),
            seen: 0,
        }
    }

    fn serve_args(&self, pid: u32) -> ServeArgs {
        ServeArgs {
            config: self.config.clone(),
            listen: self.listen,
            workers: 1,
            root: self.layout.root.clone(),
            pid_file: None,
            pid,
            binary: self.layout.binary.clone(),
            version: "1.0.0".into(),
            supervisor: None,
        }
    }

    fn start(&mut self) -> u32 {
        let child = Command::new(&self.layout.binary)
            .args(["serve", "--listen", &self.listen.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        self.server = Some(child);
        wait_version(self.listen, "1.0.0");
        pid
    }

    fn options(
        &self,
        feed_url: &str,
        keys: &[PublicKey],
        requested: Option<&str>,
        restart: Restart,
        pid: u32,
    ) -> Options {
        Options {
            layout: self.layout.clone(),
            config: self.config.clone(),
            serve: Some(self.serve_args(pid)),
            restart,
            feed_url: feed_url.into(),
            channel: "stable".into(),
            keys: keys.to_vec(),
            current: Version::parse("1.0.0").unwrap(),
            target: TARGET.into(),
            requested: requested.map(str::to_string),
            health_timeout: Duration::from_secs(10),
            skip_backup: false,
            trigger: "cli".into(),
            echo: false,
        }
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        // Stop every fake server this site started (the old one and any
        // the updater handed off to), by the pids health reports.
        for _ in 0..4 {
            match health::probe(self.listen, Duration::from_millis(300)) {
                Ok(h) => {
                    if let Some(pid) = h.pid {
                        install::signal(pid, "TERM");
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
                Err(_) => break,
            }
        }
        if let Some(mut c) = self.server.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn wait_version(addr: SocketAddr, version: &str) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(h) = health::probe(addr, Duration::from_secs(1))
            && h.version == version
        {
            return h.pid.unwrap();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("{addr} never answered with {version}");
}

fn publish(server: &FileServer, key: &SecretKey, releases: &[(&str, u32, bool)]) -> String {
    let mut list = Vec::new();
    for (version, db_version, broken) in releases {
        let bundle_name = format!("wprs-{version}-linux-x86_64");
        let bin = fake_binary(version, *db_version, *broken);
        let css = format!("new {version}");
        let theme = format!("theme {version}");
        let bytes = archive::pack(
            &bundle_name,
            &[
                ("bin/wprs", &bin, 0o755),
                ("assets/wp-admin/new.css", css.as_bytes(), 0o644),
                (
                    "assets/wp-content/themes/twentytwentyfive/style.css",
                    theme.as_bytes(),
                    0o644,
                ),
            ],
        )
        .unwrap();
        let mut artifact = feed::sign_artifact(key, version, TARGET, &bytes);
        artifact.url = server.put(&format!("/{bundle_name}.tar.gz"), bytes);
        list.push(Release {
            version: version.to_string(),
            released_at: wprs_update::now(),
            notes_url: "https://example.test/notes".into(),
            min_db_version: 1,
            db_version: *db_version,
            security: false,
            artifacts: BTreeMap::from([(TARGET.to_string(), artifact)]),
        });
    }
    let now = wprs_update::now();
    let manifest = Feed {
        channel: "stable".into(),
        generated_at: now,
        expires_at: now + 3600,
        releases: list,
    };
    let envelope = feed::sign(&manifest, key).unwrap();
    server.put("/stable.json", serde_json::to_vec(&envelope).unwrap())
}

#[test]
fn install_then_rollback_with_handoff() {
    let key = SecretKey::generate().unwrap();
    let keys = [key.public()];
    let files = FileServer::start();
    let feed_url = publish(&files, &key, &[("1.0.1", 2, false)]);
    let mut site = Site::new("ok");
    let old_pid = site.start();
    let mut host = site.host();

    let opts = site.options(
        &feed_url,
        &keys,
        None,
        Restart::Handoff { old_pid },
        old_pid,
    );
    let journal: Journal = install::install(&opts, &mut host).expect("install");
    assert_eq!(journal.to, "1.0.1");

    // The new binary and assets are in; the old ones are kept.
    let root = &site.layout.root;
    assert!(
        String::from_utf8(fs::read(&site.layout.binary).unwrap())
            .unwrap()
            .contains("VERSION = \"1.0.1\"")
    );
    assert!(
        String::from_utf8(fs::read(site.layout.previous_binary()).unwrap())
            .unwrap()
            .contains("VERSION = \"1.0.0\"")
    );
    assert_eq!(
        fs::read_to_string(root.join("wp-admin/new.css")).unwrap(),
        "new 1.0.1"
    );
    assert!(!root.join("wp-admin/old.css").exists());
    assert_eq!(
        fs::read_to_string(root.join("wp-content/themes/twentytwentyfive/style.css")).unwrap(),
        "theme 1.0.1"
    );
    assert_eq!(
        fs::read_to_string(root.join("wp-content/uploads/photo.jpg")).unwrap(),
        "keep me"
    );
    // Backed up, migrated, no maintenance left behind.
    let backup = journal.backup.clone().expect("backup");
    assert_eq!(fs::read_to_string(&backup).unwrap(), "1");
    assert_eq!(host.db_version().unwrap(), 2);
    assert!(!site.layout.maintenance().exists());
    // The new server answers; the old one is gone.
    let new_pid = wait_version(site.listen, "1.0.1");
    assert_ne!(new_pid, old_pid);
    let mut old = site.server.take().unwrap();
    assert!(
        old.wait().unwrap().success(),
        "old server stopped gracefully"
    );
    let s = status::read(&site.layout.work).unwrap();
    assert_eq!(s.state, State::Done);
    assert!(s.log.iter().any(|l| l.contains("Backing up the database")));

    // Rollback: old files, old schema (the schema moved, so the backup is
    // restored), the old version serving.
    let rollback = RollbackOptions {
        layout: site.layout.clone(),
        config: site.config.clone(),
        serve: Some(site.serve_args(new_pid)),
        restart: Restart::Handoff { old_pid: new_pid },
        health_timeout: Duration::from_secs(10),
        restore_database: false,
        echo: false,
    };
    install::rollback(&rollback, &mut host).expect("rollback");
    assert!(
        String::from_utf8(fs::read(&site.layout.binary).unwrap())
            .unwrap()
            .contains("VERSION = \"1.0.0\"")
    );
    assert_eq!(
        fs::read_to_string(root.join("wp-admin/old.css")).unwrap(),
        "old"
    );
    assert!(!root.join("wp-admin/new.css").exists());
    assert_eq!(
        fs::read_to_string(root.join("wp-content/themes/twentytwentyfive/style.css")).unwrap(),
        "old theme"
    );
    assert_eq!(host.db_version().unwrap(), 1);
    let back_pid = wait_version(site.listen, "1.0.0");
    assert_ne!(back_pid, new_pid);
    // A second rollback has nothing to do.
    assert!(install::rollback(&rollback, &mut host).is_err());
}

#[test]
fn failed_health_rolls_back() {
    let key = SecretKey::generate().unwrap();
    let keys = [key.public()];
    let files = FileServer::start();
    let feed_url = publish(&files, &key, &[("1.0.2", 2, true)]);
    let mut site = Site::new("broken");
    let old_pid = site.start();
    let mut host = site.host();
    let opts = site.options(
        &feed_url,
        &keys,
        None,
        Restart::Handoff { old_pid },
        old_pid,
    );
    let err = install::install(&opts, &mut host).unwrap_err();
    assert!(err.contains("exited"), "{err}");

    let root = &site.layout.root;
    assert!(
        String::from_utf8(fs::read(&site.layout.binary).unwrap())
            .unwrap()
            .contains("VERSION = \"1.0.0\"")
    );
    assert_eq!(
        fs::read_to_string(root.join("wp-admin/old.css")).unwrap(),
        "old"
    );
    assert!(!root.join("wp-admin/new.css").exists());
    assert_eq!(
        fs::read_to_string(root.join("wp-content/themes/twentytwentyfive/style.css")).unwrap(),
        "old theme"
    );
    // The migration had run: the backup was restored.
    assert_eq!(host.db_version().unwrap(), 1);
    assert!(!site.layout.maintenance().exists());
    // The old server kept serving throughout.
    assert_eq!(wait_version(site.listen, "1.0.0"), old_pid);
    let s = status::read(&site.layout.work).unwrap();
    assert_eq!(s.state, State::RolledBack);
    assert!(s.error.unwrap().contains("wprs 1.0.0 was restored"));
    // Nothing completed, so there is nothing to roll back.
    assert!(Journal::read(&site.layout).is_none_or(|j| j.completed_at == 0));
}

#[test]
fn bad_bundles_and_downgrades_change_nothing() {
    let key = SecretKey::generate().unwrap();
    let keys = [key.public()];
    let files = FileServer::start();
    let feed_url = publish(&files, &key, &[("1.0.3", 1, false), ("0.9.0", 1, false)]);
    let site = Site::new("refused");
    let before = fs::read(&site.layout.binary).unwrap();

    // Downgrade.
    let mut host = site.host();
    let opts = site.options(&feed_url, &keys, Some("0.9.0"), Restart::Standalone, 0);
    let err = install::install(&opts, &mut host).unwrap_err();
    assert!(err.contains("not newer"), "{err}");

    // Tampered bundle: same feed, different bytes at the URL.
    files.put(
        "/wprs-1.0.3-linux-x86_64.tar.gz",
        archive::pack("x", &[("bin/wprs", b"evil", 0o755)]).unwrap(),
    );
    let opts = site.options(&feed_url, &keys, None, Restart::Standalone, 0);
    let err = install::install(&opts, &mut site.host()).unwrap_err();
    assert!(err.contains("bytes") || err.contains("SHA-256"), "{err}");

    // A feed signed by another key.
    let other = SecretKey::generate().unwrap();
    let opts = site.options(&feed_url, &[other.public()], None, Restart::Standalone, 0);
    let err = install::install(&opts, &mut site.host()).unwrap_err();
    assert!(err.contains("does not trust"), "{err}");

    assert_eq!(fs::read(&site.layout.binary).unwrap(), before);
    assert!(!site.layout.previous_binary().exists());
    assert_eq!(
        status::read(&site.layout.work).unwrap().state,
        State::Failed
    );
}

#[test]
fn standalone_install_checks_the_new_binary() {
    let key = SecretKey::generate().unwrap();
    let keys = [key.public()];
    let files = FileServer::start();
    let feed_url = publish(&files, &key, &[("1.1.0", 1, false)]);
    let site = Site::new("standalone");
    let mut host = site.host();
    let mut opts = site.options(&feed_url, &keys, None, Restart::Standalone, 0);
    opts.serve = None;
    let journal = install::install(&opts, &mut host).expect("install");
    assert_eq!(journal.to, "1.1.0");
    // The schema did not move; no maintenance, the database untouched.
    assert_eq!(host.db_version().unwrap(), 1);
    assert!(
        String::from_utf8(fs::read(&site.layout.binary).unwrap())
            .unwrap()
            .contains("VERSION = \"1.1.0\"")
    );
}
