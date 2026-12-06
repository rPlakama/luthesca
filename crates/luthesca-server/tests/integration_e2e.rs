//! Real-server end-to-end integration for the assembled Luthesca release.
//!
//! This suite complements `integration_smoke.rs` (which boots the binary with an
//! empty library and proves SPA/auth/CSRF/SIGTERM plumbing) by seeding a *real*
//! catalog and driving the release gates end to end through the real
//! `luthesca-server` binary over real HTTP sockets:
//!
//! **Phase A — real catalog + API**
//! 1. A `tempfile` deployment is created: three library roots holding generated
//!    synthetic media (multi-chapter `.txt` novel, reflowable `.epub` books with
//!    embedded covers, two-page `.cbz` comics, a one-page `.pdf`), a 0600
//!    `env.yaml`, data/cache directories and a fresh free port.
//! 2. The real binary is spawned and the embedded store is asserted over HTTP
//!    (`/`, `/js/app.js`, all eight CSS layers, `/wasm/*`, ETag → 304).
//! 3. `/setup` → `/login` bootstraps the admin; four catalog rows are pinned to
//!    the T4.3 shell contract ids (`w0001`…`w0005`) with stale stat
//!    fingerprints so the first real scan re-extracts the files while keeping
//!    the ids; then `POST /admin/scan` runs the production `fd` pipeline.
//! 4. `/libraries`, `/works` (formats), `/works/{id}` (palette/progress),
//!    sanitized chapters, `/pages/{idx}` bytes + ETag/304, `/pages/{idx}/text`,
//!    hybrid `/search`, `PUT /progress`, `/admin/diagnostics` and
//!    `/admin/flush` are asserted by [`e2e_support::phase_a`].
//! 5. `SIGTERM` → exit 0 with both `-wal` files truncated to 0 bytes.
//!
//! **Phase B — real-browser shell E2E**
//! 6. Auth tables are reset (so `/setup` is open again) and the API-only extras
//!    root is removed; the same binary restarts on a new port.
//! 7. A poller injects the fresh admin's reading progress / collection / history
//!    once the browser creates the account, then `web/tests/shell-e2e.mjs` runs
//!    with `LUTHESCA_E2E_BASE_URL` against the real server.
//! 8. `SIGTERM` again proves the ordered drain after real browser traffic.
//!
//! Run it via `scripts/integration-smoke.sh` (one command; the script sets
//! `LUTHESCA_E2E_BROWSER=1` and provides node/Chromium through the dev shell).

mod e2e_support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use e2e_support::browser::{browser_phase_enabled, persist_transcript, run_shell_e2e};
use e2e_support::db::{DirectDb, spawn_state_injector};
use e2e_support::http;
use e2e_support::phase_a::{
    ADMIN_PASSWORD, ADMIN_USERNAME, Session, assert_admin_diagnostics_and_flush,
    assert_catalog_contract, assert_detail_and_media, assert_embedded_assets, bootstrap_admin,
    get_with_session, graceful_shutdown, pin_contract_ids, trigger_scan, wait_for_scan,
};
use e2e_support::server::{Fixture, ServerProcess, TIMEOUT, health_body, wait_for_health};

use luthesca_server::server::SESSION_COOKIE;

#[test]
fn real_server_serves_a_seeded_catalog_and_the_browser_shell() {
    let mut fixture = Fixture::new();
    println!(
        "fixture: {} (library {}, data {}, cache {})",
        Fixture::repo_root().display(),
        fixture.library_root.display(),
        fixture.data.display(),
        fixture.cache.display()
    );

    /* ------------------------- Phase A: real API ------------------------- */
    let mut server = ServerProcess::spawn(&fixture);
    wait_for_health(&fixture, TIMEOUT);
    println!(
        "phase-a: server healthy on port {} (body {:?})",
        fixture.port,
        health_body(&fixture).trim()
    );

    assert_embedded_assets(&fixture);
    let session = bootstrap_admin(&fixture);
    let db = pin_contract_ids(&fixture);
    trigger_scan(&fixture, &session);
    let diagnostics = wait_for_scan(&fixture, &session);
    assert_eq!(diagnostics["scan"]["last"]["errors"], 0, "scan errors");
    assert!(
        diagnostics["scan"]["last"]["updated"].as_u64().unwrap_or(0) >= 72,
        "the scan must catalogue every seeded file: {}",
        diagnostics["scan"]["last"]
    );

    let (items, _by_id) = assert_catalog_contract(&fixture, &session);
    assert_detail_and_media(&fixture, &session, &items);
    assert_admin_diagnostics_and_flush(&fixture, &session);
    // Close the test-side SQLite connection before the drain: an open external
    // reader can make `wal_checkpoint(TRUNCATE)` report busy, defeating the
    // 0-byte -wal release gate.
    drop(db);
    graceful_shutdown(&mut server, &fixture, "phase-a");

    /* ----------------- Phase B: real-browser shell E2E -------------------- */
    let db = DirectDb::open(&fixture.database("library.db"));
    db.reset_accounts();
    db.delete_library("extras");
    let remaining = db.work_count();
    drop(db);
    assert_eq!(
        remaining, 70,
        "phase-b catalog must keep the 70 shell-visible works"
    );
    fixture.restart_with_new_port(false);
    let mut server = ServerProcess::spawn(&fixture);
    wait_for_health(&fixture, TIMEOUT);
    println!(
        "phase-b: restart on port {} with the scanned catalog and zero accounts; {} works visible",
        fixture.port, remaining
    );

    let browser = if browser_phase_enabled() {
        let done = Arc::new(AtomicBool::new(false));
        let injector = spawn_state_injector(
            fixture.database("library.db"),
            Arc::clone(&done),
            Duration::from_secs(240),
        );
        let outcome = run_shell_e2e(&fixture);
        done.store(true, Ordering::Relaxed);
        persist_transcript(&fixture, &outcome);
        let injected = injector
            .join()
            .unwrap_or_else(|_| Err("state injector thread panicked".to_owned()));
        match injected {
            Ok(Some(state)) => println!(
                "browser: injected account state account_id={} progress_rows={} collection_items={}",
                state.account_id, state.progress_rows, state.collection_items
            ),
            Ok(None) => {
                println!("browser: state injector exited before the shell created an account")
            }
            Err(error) => println!("browser: state injector warning: {error}"),
        }
        println!("\n----- real-browser shell E2E transcript begin -----");
        print!("{}", outcome.output);
        println!("----- real-browser shell E2E transcript end -----\n");
        Some(outcome)
    } else {
        println!(
            "browser: skipped (set LUTHESCA_E2E_BROWSER=1; scripts/integration-smoke.sh does this)"
        );
        None
    };

    // Let a scan started by the shell's admin tab finish before the drain, so
    // the SIGTERM assertions observe an idle writer. Only meaningful after the
    // browser phase: in API-only mode the instance still has zero accounts and
    // the shell's `/setup` flow never ran.
    if browser.is_some() {
        let origin = fixture.origin();
        let relogin = http::request(
            fixture.port,
            "POST",
            "/api/v1/auth/login",
            &http::same_origin(&origin, Some("application/json")),
            Some(&format!(
                r#"{{"username":"{ADMIN_USERNAME}","password":"{ADMIN_PASSWORD}"}}"#
            )),
        )
        .unwrap_or_else(|error| {
            panic!(
                "phase-b relogin failed: {error}\n--- server log ---\n{}",
                fixture.log_contents()
            )
        });
        if relogin.status != 200 {
            panic!(
                "phase-b relogin answered {}: {}\n--- server log ---\n{}",
                relogin.status,
                relogin.text(),
                fixture.log_contents()
            );
        }
        let relogin_json = relogin.json();
        let observer = Session {
            cookie: http::session_cookie(
                relogin
                    .header("set-cookie")
                    .unwrap_or_else(|| panic!("relogin must set the session cookie")),
                SESSION_COOKIE,
            ),
            csrf: relogin_json["csrf_token"]
                .as_str()
                .unwrap_or_else(|| panic!("relogin CSRF token: {}", relogin.text()))
                .to_owned(),
            account_id: relogin_json["account"]["id"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        };
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let diagnostics = get_with_session(&fixture, &observer, "/api/v1/admin/diagnostics");
            assert_eq!(diagnostics.status, 200, "phase-b diagnostics");
            if diagnostics.json()["scan"]["running"] == false {
                println!("phase-b: no admin scan running; writer idle before SIGTERM");
                break;
            }
            if Instant::now() >= deadline {
                panic!("phase-b: shell-triggered scan still running after 120s");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    } else {
        println!("phase-b: browser phase skipped; no admin session to observe before SIGTERM");
    }
    graceful_shutdown(&mut server, &fixture, "phase-b");

    /* ------------------------------- Verdict ------------------------------ */
    if let Some(outcome) = browser {
        assert!(
            outcome.success,
            "real-browser shell E2E failed:\n{}\n\nFull transcript: {}",
            outcome.summary,
            e2e_support::browser::browser_log_path(&fixture).display()
        );
        println!(
            "REAL-SERVER E2E: PASS\n  phase-a: embedded store + seeded scan + full API contract\n  phase-b: real-browser shell E2E green against the live binary\n  shutdown: SIGTERM -> exit 0, both -wal truncated\n  browser: {}\n  transcript: {}",
            outcome.summary.replace('\n', " | "),
            e2e_support::browser::browser_log_path(&fixture).display()
        );
    } else {
        println!(
            "REAL-SERVER E2E: PASS (API phase; real-browser phase skipped — run scripts/integration-smoke.sh)"
        );
    }
}
