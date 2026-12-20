//! Temporary deployment fixture and real-binary process harness for the E2E.
//!
//! The fixture owns a `tempfile` root containing three library roots (manga,
//! novels, and an API-only "extras" root), the private 0600 `env.yaml`, the
//! data/cache directories and the child process log. `env!("CARGO_BIN_EXE_…")`
//! resolves the binary cargo just built, so the suite always drives the real
//! `luthesca-server` entry point (config load, SQLite open, migrations, asset
//! embedding and the ordered SIGTERM drain).

#![allow(dead_code, reason = "shared E2E harness helpers")]

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use tempfile::TempDir;

use super::files::{self, ChapterSpec};
use super::http;

/// Generous bound for migrations, scanning, the scrypt bootstrap and drain.
pub const TIMEOUT: Duration = Duration::from_secs(180);

/// A catalog work whose id is pinned before the first scan, so the T4.3 shell
/// contract (hardcoded `w0001`/`w0002`/… routes) can be exercised against the
/// real catalog. The row is written directly into `library.db` with a stale
/// stat fingerprint: the scanner then re-extracts the file and keeps the id
/// because `existing_ids` maps by canonical `fs_path`.
pub struct AliasWork {
    pub id: &'static str,
    pub path: PathBuf,
    pub library_id: &'static str,
    pub media_type: &'static str,
    pub format: &'static str,
    pub render_pipeline: &'static str,
    pub title: &'static str,
}

/// One temporary deployment plus the generated synthetic catalog.
pub struct Fixture {
    temp: Option<TempDir>,
    keep: bool,
    pub library_root: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
    pub config: PathBuf,
    pub log: PathBuf,
    pub port: u16,
    aliases: Vec<AliasWork>,
}

impl Fixture {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().expect("create temporary deployment root");
        let library_root = temp.path().join("library");
        let data = temp.path().join("data");
        let cache = temp.path().join("cache");
        for directory in [&library_root, &data, &cache] {
            fs::create_dir_all(directory).expect("create fixture directory");
        }
        let keep =
            std::env::var("LUTHESCA_E2E_KEEP_FIXTURE").is_ok_and(|value| value.trim() == "1");
        let mut fixture = Self {
            config: temp.path().join("env.yaml"),
            log: temp.path().join("server.log"),
            temp: Some(temp),
            keep,
            library_root,
            data,
            cache,
            port: free_port(),
            aliases: Vec::new(),
        };
        fixture.generate_catalog();
        fixture.write_config(true);
        fixture
    }

    /// Path to the repository root (used to launch the browser E2E).
    pub fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .expect("crate lives under <repo>/server/crates")
            .to_path_buf()
    }

    fn generate_catalog(&mut self) {
        let manga = self.library_root.join("manga");
        let novels = self.library_root.join("novels");
        let extras = self.library_root.join("extras");
        for directory in [&manga, &novels, &extras] {
            fs::create_dir_all(directory).expect("create library root");
        }

        // --- alias works the T4.3 shell E2E navigates by id -----------------
        let lantern = manga.join("The Lantern Sea.cbz");
        files::write_cbz(&lantern, [[205, 92, 60], [36, 58, 92]]);
        self.aliases.push(AliasWork {
            id: "w0001",
            path: lantern,
            library_id: "manga",
            media_type: "manga",
            format: "cbz",
            render_pipeline: "pages",
            title: "The Lantern Sea",
        });

        let ash = novels.join("Ash and Petal.epub");
        files::write_epub(
            &ash,
            "Ash and Petal",
            "R. Ayama",
            "A cosy re-read of the harbour archive.",
            &[
                ChapterSpec {
                    title: "Chapter 1: Dawn",
                    body: "<p>Dawn pooled across the archive desk.</p>\
                           <p>Lantern light and inventory marks filled the margins.</p>\
                           <p>The first page turned.</p>",
                },
                ChapterSpec {
                    title: "Chapter 2: Rain",
                    body: "<p>Rain stitched the windows shut.</p>\
                           <p>She read the second folio twice.</p>",
                },
                ChapterSpec {
                    title: "Chapter 3: The Letter",
                    body: "<p>A letter arrived with the afternoon post.</p>\
                           <p>It was addressed in an unfamiliar hand.</p>",
                },
            ],
            [188, 58, 96],
        );
        self.aliases.push(AliasWork {
            id: "w0002",
            path: ash,
            library_id: "novels",
            media_type: "novel",
            format: "epub",
            render_pipeline: "text",
            title: "Ash and Petal",
        });

        let quiet = novels.join("Quiet Machines.epub");
        files::write_epub(
            &quiet,
            "Quiet Machines",
            "K. Ostrander",
            "Small engines, long winters.",
            &[
                ChapterSpec {
                    title: "Chapter 1: Gears",
                    body: "<p>The machines were quiet in winter.</p>\
                           <p>Only the smallest gear moved.</p>",
                },
                ChapterSpec {
                    title: "Chapter 2: Spring",
                    body: "<p>Spring restarted the workshop.</p>\
                           <p>Every brass tooth remembered its place.</p>",
                },
            ],
            [56, 106, 32],
        );
        self.aliases.push(AliasWork {
            id: "w0003",
            path: quiet,
            library_id: "novels",
            media_type: "novel",
            format: "epub",
            render_pipeline: "text",
            title: "Quiet Machines",
        });

        let night = novels.join("Night Market Vol. 1.epub");
        files::write_epub(
            &night,
            "Night Market Vol. 1",
            "M. Ferreira",
            "F2 corpus: the chapter body carries literal media paths.",
            &[
                ChapterSpec {
                    title: "Chapter 1: Stalls",
                    body: "<p>This paragraph deliberately mentions /pages/17 and /cover art \
                           so the strict text cache policy rejects persistence and the reader \
                           falls back to an uncached network body.</p>\
                           <p>Night Market Vol. 1</p>",
                },
                ChapterSpec {
                    title: "Chapter 2: Lanterns",
                    body: "<p>Lanterns swung over the night stalls.</p>\
                           <p>The market closed at dawn.</p>",
                },
            ],
            [0, 106, 106],
        );
        self.aliases.push(AliasWork {
            id: "w0005",
            path: night,
            library_id: "novels",
            media_type: "novel",
            format: "epub",
            render_pipeline: "text",
            title: "Night Market Vol. 1",
        });

        // A second "lantern" title so hybrid search returns at least two hits
        // (the shell asserts the `[2/N]` keyboard position).
        let bone_lantern = novels.join("Bone Lantern.epub");
        files::write_epub(
            &bone_lantern,
            "Bone Lantern",
            "S. Okafor",
            "A lantern carved from whalebone.",
            &[
                ChapterSpec {
                    title: "Chapter 1",
                    body: "<p>The lantern was carved from whalebone.</p>",
                },
                ChapterSpec {
                    title: "Chapter 2",
                    body: "<p>It burned with a cold, steady light.</p>",
                },
            ],
            [139, 80, 0],
        );

        // --- bulk catalog: >60 works so keyset pagination has a second page --
        for index in 1..=30 {
            let path = manga.join(format!("Skybound Vol. {index:02}.cbz"));
            let tint = u8::try_from(index % 200).unwrap_or(80);
            files::write_cbz(&path, [[tint, 90, 160], [40, tint, 120]]);
        }
        const NOVEL_TITLES: [&str; 10] = [
            "The Glass Orchard",
            "Paper Tigers",
            "The Cartographer's Daughter",
            "Sleepwalkers",
            "A Field Guide to Clouds",
            "The Last Tea House",
            "Dune Shrine",
            "Moss and Iron",
            "Summer in Saint Arc",
            "The Weight of Small Things",
        ];
        for (index, title) in NOVEL_TITLES.iter().enumerate() {
            let path = novels.join(format!("{title}.epub"));
            let tint = u8::try_from(20 + index * 20).unwrap_or(60);
            // The first bulk novel carries a long chapter (plus a short second
            // one) so the real-browser phase can exercise continuous scroll,
            // content-anchored resume and paginated mode against the real
            // server; the rest stay tiny for catalog/key-set tests.
            let long_chapter = (index == 0).then(|| {
                let mut body = String::new();
                for paragraph in 0..60 {
                    body.push_str(&format!(
                        "<p>Paragraph {paragraph}. The lantern light pooled on the page while the \
                         harbour bell counted the hours and the keeper wrote the tide into the \
                         logbook, one careful entry at a time.</p>"
                    ));
                }
                body
            });
            let short_chapter = "<p>The lantern light pooled on the first page.</p>\
                                 <p>Margins filled with route sketches.</p>";
            let chapter_one = long_chapter.as_deref().unwrap_or(short_chapter);
            files::write_epub(
                &path,
                title,
                "T. Halvorsen",
                "Bulk catalog fixture for keyset pagination and virtualization.",
                &[
                    ChapterSpec {
                        title: "Chapter 1",
                        body: chapter_one,
                    },
                    ChapterSpec {
                        title: "Chapter 2",
                        body: "<p>The second page carried no lantern.</p>",
                    },
                ],
                [200, tint, 110],
            );
        }
        for index in 11..=35 {
            let path = novels.join(format!("Novel Archive Vol. {index:02}.epub"));
            let tint = u8::try_from(10 + index * 3).unwrap_or(50);
            files::write_epub(
                &path,
                &format!("Novel Archive Vol. {index:02}"),
                "T. Halvorsen",
                "Bulk catalog fixture for keyset pagination.",
                &[ChapterSpec {
                    title: "Chapter 1",
                    body: "<p>Archive volume entry. The harbour hummed below.</p>",
                }],
                [90, tint, 200],
            );
        }

        // --- API-only extras root (disabled before the browser shell run) ----
        files::write_txt(
            &extras.join("The Lighthouse Keeper.txt"),
            "The Lighthouse Keeper",
            "Ada Quill",
        );
        files::write_pdf(&extras.join("Sample Document.pdf"));
    }

    /// Writes the owner-private (0600) `env.yaml` for the current port.
    pub fn write_config(&self, include_extras: bool) {
        let mut libraries = String::from(
            "    - id: \"manga\"\n      name: \"Manga shelf\"\n      media_type: manga\n      paths:\n",
        );
        libraries.push_str(&format!(
            "        - \"{}\"\n",
            self.library_root.join("manga").display()
        ));
        libraries.push_str(
            "    - id: \"novels\"\n      name: \"Novels & books\"\n      media_type: novel\n      paths:\n",
        );
        libraries.push_str(&format!(
            "        - \"{}\"\n",
            self.library_root.join("novels").display()
        ));
        if include_extras {
            libraries.push_str(
                "    - id: \"extras\"\n      name: \"API fixtures\"\n      media_type: book\n      paths:\n",
            );
            libraries.push_str(&format!(
                "        - \"{}\"\n",
                self.library_root.join("extras").display()
            ));
        }
        let yaml = format!(
            "# Temporary end-to-end fixture (S5: mode 0600).\n\
             server:\n\
             \x20 bind: \"127.0.0.1\"\n\
             \x20 port: {port}\n\
             \x20 base_url: \"http://127.0.0.1:{port}\"\n\
             \x20 shutdown_drain_secs: 5\n\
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
             \x20 libraries:\n\
             {libraries}",
            port = self.port,
            data = self.data.display(),
            cache = self.cache.display(),
        );
        fs::write(&self.config, yaml).expect("write fixture env.yaml");
        let mut permissions = fs::metadata(&self.config)
            .expect("stat fixture env.yaml")
            .permissions();
        permissions.set_mode(0o600);
        fs::set_permissions(&self.config, permissions).expect("chmod 0600 fixture env.yaml");
    }

    /// Picks a fresh free port and rewrites the config for the next server run.
    pub fn restart_with_new_port(&mut self, include_extras: bool) {
        self.port = free_port();
        self.write_config(include_extras);
    }

    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn aliases(&self) -> &[AliasWork] {
        &self.aliases
    }

    pub fn extras_root(&self) -> PathBuf {
        self.library_root.join("extras")
    }

    pub fn database(&self, name: &str) -> PathBuf {
        self.data.join(name)
    }

    /// Size in bytes of `<database>-wal`; an absent WAL is 0 bytes.
    pub fn wal_size(&self, database: &str) -> u64 {
        let mut raw = self.database(database).into_os_string();
        raw.push("-wal");
        PathBuf::from(raw)
            .metadata()
            .map_or(0, |metadata| metadata.len())
    }

    pub fn log_contents(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_else(|error| format!("<cannot read log: {error}>"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(temp) = self.temp.take()
            && self.keep
        {
            println!("fixture: kept deployment at {}", temp.keep().display());
        }
    }
}

/// Picks a currently free loopback port for the child process.
pub fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind an ephemeral port");
    listener.local_addr().expect("read ephemeral port").port()
}

/// A spawned server that is killed and reaped if the test fails mid-way.
pub struct ServerProcess {
    child: Option<Child>,
}

impl ServerProcess {
    pub fn spawn(fixture: &Fixture) -> Self {
        let log = fs::File::create(&fixture.log).expect("create the server log");
        let mut command = Command::new(env!("CARGO_BIN_EXE_luthesca-server"));
        command
            .arg("--config")
            .arg(&fixture.config)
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

    pub fn pid(&self) -> u32 {
        match &self.child {
            Some(child) => child.id(),
            None => panic!("server child is already reaped"),
        }
    }

    pub fn wait_for_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            let child = self.child.as_mut()?;
            match child.try_wait() {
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
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            drop(child.kill());
            drop(child.wait());
        }
    }
}

/// Delivers `SIGTERM` without pulling in an extra crate.
pub fn send_sigterm(pid: u32) -> bool {
    Command::new("kill")
        .arg("-TERM")
        .arg(pid.to_string())
        .status()
        .is_ok_and(|status| status.success())
}

/// Polls `/health` until the child answers 200 or `timeout` expires.
pub fn wait_for_health(fixture: &Fixture, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        match http::request(fixture.port, "GET", "/health", &[], None) {
            Ok(response) if response.status == 200 => return,
            Ok(response) => panic!(
                "/health answered {} instead of 200\n--- server log ---\n{}",
                response.status,
                fixture.log_contents()
            ),
            Err(error) => {
                if Instant::now() >= deadline {
                    panic!(
                        "server did not become healthy within {timeout:?}: {error}\n\
                         --- server log ---\n{}",
                        fixture.log_contents()
                    );
                }
            }
        }
        thread::sleep(Duration::from_millis(25));
    }
}

/// Connects once and reads the `/health` body (used for the readiness print).
pub fn health_body(fixture: &Fixture) -> String {
    http::get(fixture.port, "/health", &[]).text()
}

/// Reads one raw request/response pair, used by the exit-code probes only.
pub fn probe_tcp(port: u16) -> std::io::Result<()> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
    stream.write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")?;
    let mut body = Vec::new();
    stream.read_to_end(&mut body)?;
    Ok(())
}
