//! Process-level durability test: real `luthesca-server` + real `SIGTERM`.
//!
//! T1.2 review gate (InitialIMPL.md §3.1): spawn the actual binary with a
//! temporary, 0600 `env.yaml` and a long `write_batch.fsync_interval_secs`,
//! commit mutations through the binary's own startup path, send a real
//! `SIGTERM`, and assert:
//!
//! 1. the process exits `0`;
//! 2. both `-wal` files are 0 bytes after the graceful shutdown
//!    (`PRAGMA wal_checkpoint(TRUNCATE)` on `library.db` + `media.db`);
//! 3. restarting the binary against the same data directory observes every
//!    committed row (0 lost writes).
//!
//! The mutations are performed through the hidden `--test-write` /
//! `--test-count` hooks documented in `src/main.rs`: they exist only in debug
//! builds (`debug_assertions`), are never reachable through `env.yaml`, and do
//! nothing in a release binary. They let the test exercise the production
//! startup, WAL and shutdown code instead of reimplementing it.
//!
//! The test deliberately blocks on filesystem markers and process exit rather
//! than on log parsing, so a chatty `RUST_LOG` cannot make it flaky.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

/// Marker written by `--test-write` once both WALs hold the fixture commits.
const WRITE_READY_FILE: &str = "luthesca-test-write-ready";
/// Marker containing the row count observed by the `--test-count` restart.
const COUNT_FILE: &str = "luthesca-test-count";
/// Rows committed by the first process; none of them may be lost.
const WRITES: u64 = 128;
/// Generous bound for migrations, writes and the shutdown drain on CI.
const TIMEOUT: Duration = Duration::from_secs(120);

/// Temporary deployment: config, data directory, cache directory and log.
struct Fixture {
    _temp: TempDir,
    data: PathBuf,
    cache: PathBuf,
    config: PathBuf,
    log: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("create temp deployment root");
        let data = temp.path().join("data");
        let cache = temp.path().join("cache");
        fs::create_dir_all(&data).expect("create data dir");
        fs::create_dir_all(&cache).expect("create cache dir");

        let fixture = Self {
            config: temp.path().join("env.yaml"),
            log: temp.path().join("server.log"),
            data,
            cache,
            _temp: temp,
        };
        fixture.write_config();
        fixture
    }

    /// Writes the minimal valid `env.yaml` with owner-private mode 0600.
    fn write_config(&self) {
        let yaml = format!(
            "# Temporary integration-test configuration (S5: mode 0600).\n\
             server:\n\
             \x20 bind: \"127.0.0.1\"\n\
             \x20 port: 18088\n\
             \x20 base_url: \"http://127.0.0.1:18088\"\n\
             storage:\n\
             \x20 data_dir: \"{data}\"\n\
             \x20 cache_dir: \"{cache}\"\n\
             \x20 key_file: \"{data}/key\"\n\
             \x20 covers_dir: \"{cache}/covers\"\n\
             database:\n\
             \x20 library_db: \"{data}/library.db\"\n\
             \x20 media_db: \"{data}/media.db\"\n\
             write_batch:\n\
             \x20 enabled: true\n\
             \x20 fsync_interval_secs: 5\n\
             \x20 max_wal_mib: 1\n\
             \x20 checkpoint_on_shutdown: true\n\
             \x20 idle_skip_checkpoint: true\n\
             scanner:\n\
             \x20 libraries: []\n",
            data = self.data.display(),
            cache = self.cache.display(),
        );
        fs::write(&self.config, yaml).expect("write integration-test env.yaml");
        let mut permissions = fs::metadata(&self.config)
            .expect("stat integration-test env.yaml")
            .permissions();
        permissions.set_mode(0o600);
        fs::set_permissions(&self.config, permissions).expect("chmod 0600 env.yaml");
    }

    /// Size in bytes of `<database>-wal`; an absent WAL is 0 bytes.
    fn wal_size(&self, database: &str) -> u64 {
        let mut raw = self.data.join(database).into_os_string();
        raw.push("-wal");
        fs::metadata(PathBuf::from(raw)).map_or(0, |metadata| metadata.len())
    }

    fn log_contents(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_else(|error| format!("<cannot read log: {error}>"))
    }
}

/// A spawned server that is killed and reaped if the test fails mid-way.
struct ServerProcess {
    child: Option<Child>,
}

impl ServerProcess {
    fn spawn(fixture: &Fixture, extra_args: &[&str]) -> Self {
        let log = fs::File::create(&fixture.log).expect("create server log file");
        let mut command = Command::new(env!("CARGO_BIN_EXE_luthesca-server"));
        command
            .arg("--config")
            .arg(&fixture.config)
            .args(extra_args)
            .env("RUST_LOG", "info")
            .stdout(Stdio::null())
            .stderr(Stdio::from(log));
        // A developer shell or CI job may export LUTHESCA_* overrides; the
        // fixture must be the only configuration the child sees.
        for (key, _value) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("LUTHESCA_") {
                command.env_remove(key);
            }
        }
        Self {
            child: Some(command.spawn().expect("spawn luthesca-server")),
        }
    }

    fn child(&mut self) -> &mut Child {
        self.child.as_mut().expect("server child is present")
    }

    fn pid(&self) -> u32 {
        self.child.as_ref().expect("server child is present").id()
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child().try_wait() {
                Ok(Some(status)) => {
                    self.child = None;
                    return Some(status);
                }
                Ok(None) => {}
                Err(error) => panic!("try_wait on the server child failed: {error}"),
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn wait_for_file(path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if path.is_file() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    path.is_file()
}

/// Waits until both WAL files grew (commits reached the OS page cache).
fn wait_for_wal_growth(fixture: &Fixture, timeout: Duration) -> (u64, u64) {
    let deadline = Instant::now() + timeout;
    loop {
        let library = fixture.wal_size("library.db");
        let media = fixture.wal_size("media.db");
        if (library > 0 && media > 0) || Instant::now() >= deadline {
            return (library, media);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Delivers `SIGTERM`/`SIGINT`/`SIGHUP` without pulling in an extra crate.
fn send_signal(pid: u32, signal: &str) -> bool {
    Command::new("kill")
        .arg(format!("-{signal}"))
        .arg(pid.to_string())
        .status()
        .is_ok_and(|status| status.success())
}

#[test]
fn sigterm_truncates_wals_and_restart_loses_no_writes() {
    let fixture = Fixture::new();

    // ---- First process: real startup path, writes through the real pools.
    let mut server = ServerProcess::spawn(&fixture, &["--test-write", &WRITES.to_string()]);
    let ready_marker = fixture.data.join(WRITE_READY_FILE);
    assert!(
        wait_for_file(&ready_marker, TIMEOUT),
        "server never committed the fixture writes\n--- server log ---\n{}",
        fixture.log_contents()
    );
    let (library_wal_before, media_wal_before) = wait_for_wal_growth(&fixture, TIMEOUT);
    assert!(
        library_wal_before > 0,
        "library.db-wal must hold un-checkpointed writes before SIGTERM"
    );
    assert!(
        media_wal_before > 0,
        "media.db-wal must hold un-checkpointed writes before SIGTERM"
    );

    // ---- Real SIGTERM: the process must drain, truncate and exit 0.
    assert!(
        send_signal(server.pid(), "TERM"),
        "could not deliver SIGTERM to the server"
    );
    let status = server.wait_for_exit(TIMEOUT).unwrap_or_else(|| {
        panic!(
            "server did not exit within {TIMEOUT:?} after SIGTERM\n--- server log ---\n{}",
            fixture.log_contents()
        )
    });
    assert_eq!(
        status.code(),
        Some(0),
        "graceful SIGTERM shutdown must exit 0, got {status:?}\n--- server log ---\n{}",
        fixture.log_contents()
    );

    let library_wal_after = fixture.wal_size("library.db");
    let media_wal_after = fixture.wal_size("media.db");
    println!(
        "wal sizes: before SIGTERM library={library_wal_before} media={media_wal_before}; \
         after exit library={library_wal_after} media={media_wal_after}"
    );
    // A fully truncated WAL is 0 bytes; SQLite may also unlink it while closing
    // the last connection, which is the same durable state and reports 0 here.
    assert_eq!(
        library_wal_after, 0,
        "library.db-wal must be 0 bytes after SIGTERM, got {library_wal_after}"
    );
    assert_eq!(
        media_wal_after, 0,
        "media.db-wal must be 0 bytes after SIGTERM, got {media_wal_after}"
    );

    // ---- Restart: the same binary must see every committed row.
    let mut restarted = ServerProcess::spawn(&fixture, &["--test-count"]);
    let count_marker = fixture.data.join(COUNT_FILE);
    assert!(
        wait_for_file(&count_marker, TIMEOUT),
        "restarted server never reported the persisted row count\n--- server log ---\n{}",
        fixture.log_contents()
    );
    let observed: u64 = fs::read_to_string(&count_marker)
        .expect("read the persisted row-count marker")
        .trim()
        .parse()
        .expect("row-count marker must be an integer");
    let restart_status = restarted.wait_for_exit(TIMEOUT).unwrap_or_else(|| {
        panic!(
            "restarted server did not exit within {TIMEOUT:?}\n--- server log ---\n{}",
            fixture.log_contents()
        )
    });
    assert_eq!(
        restart_status.code(),
        Some(0),
        "restarted server must exit 0\n--- server log ---\n{}",
        fixture.log_contents()
    );
    assert_eq!(
        observed, WRITES,
        "restart lost writes: committed {WRITES}, observed {observed}"
    );
    assert_eq!(
        fixture.wal_size("library.db"),
        0,
        "clean restart exit must leave a truncated library.db-wal"
    );
    println!("restart observed {observed}/{WRITES} committed rows; 0 lost writes");
}
