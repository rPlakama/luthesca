//! Real-browser shell E2E orchestration (`client/web/tests/shell-e2e.mjs`).
//!
//! The T4.3 harness supports `LUTHESCA_E2E_BASE_URL`: with it set the script
//! skips its local fixture and drives the real zero-bundler client against a
//! live server (the fresh `/setup` card is created by the script itself, so the
//! instance must have zero accounts when it starts). This module launches that
//! script as a child process and captures its PASS/FAIL transcript.

#![allow(dead_code, reason = "shared E2E harness helpers")]

use std::path::Path;
use std::process::Command;

use super::server::Fixture;

/// Result of one real-server shell run.
pub struct BrowserOutcome {
    /// Whether the browser phase ran at all (`LUTHESCA_E2E_BROWSER=1`).
    pub ran: bool,
    pub success: bool,
    /// Full stdout+stderr transcript, printed by the test for evidence.
    pub output: String,
    /// The harness' own summary lines, condensed for the final report.
    pub summary: String,
}

/// Whether the shell E2E is requested for this run (`LUTHESCA_E2E_BROWSER=1`).
pub fn browser_phase_enabled() -> bool {
    std::env::var("LUTHESCA_E2E_BROWSER").is_ok_and(|value| value.trim() == "1")
}

/// Runs `client/web/tests/shell-e2e.mjs` against the fixture's live server.
pub fn run_shell_e2e(fixture: &Fixture) -> BrowserOutcome {
    let repo_root = Fixture::repo_root();
    let script = repo_root.join("client/web/tests/shell-e2e.mjs");
    assert!(
        script.is_file(),
        "browser E2E script missing: {}",
        script.display()
    );
    let node = std::env::var("NODE_BIN").unwrap_or_else(|_| "node".to_owned());
    let chrome = std::env::var("CHROME_BIN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "chromium".to_owned());
    let base_url = fixture.origin();
    println!(
        "browser: {node} {} (LUTHESCA_E2E_BASE_URL={base_url}, CHROME_BIN={chrome})",
        script.display()
    );
    let output = Command::new(&node)
        .arg(&script)
        .current_dir(&repo_root)
        .env("LUTHESCA_E2E_BASE_URL", &base_url)
        .env("CHROME_BIN", &chrome)
        .env("E2E_ADMIN_USER", "admin")
        .env("E2E_ADMIN_PASSWORD", "luthesca-dev")
        .output();
    let output = match output {
        Ok(output) => output,
        Err(error) => {
            return BrowserOutcome {
                ran: true,
                success: false,
                output: format!("failed to launch {node}: {error}"),
                summary: format!("could not launch the browser E2E ({error})"),
            };
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let mut transcript = stdout;
    if !stderr.trim().is_empty() {
        transcript.push_str("\n--- stderr ---\n");
        transcript.push_str(&stderr);
    }

    let summary: String = transcript
        .lines()
        .filter(|line| {
            line.starts_with("shell E2E:")
                || line.starts_with("RESULT:")
                || line.starts_with("target:")
                || line.starts_with("FAILED CHECKS")
        })
        .collect::<Vec<_>>()
        .join("\n");
    BrowserOutcome {
        ran: true,
        success: output.status.success(),
        output: transcript,
        summary: if summary.is_empty() {
            format!("no summary lines (exit {:?})", output.status.code())
        } else {
            summary
        },
    }
}

/// Returns the repository-relative path for evidence logs.
pub fn browser_log_path(fixture: &Fixture) -> std::path::PathBuf {
    fixture.data.join("browser-shell-e2e.log")
}

/// Persists the transcript next to the fixture databases for debugging.
pub fn persist_transcript(fixture: &Fixture, outcome: &BrowserOutcome) {
    let path = browser_log_path(fixture);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        drop(std::fs::create_dir_all(parent));
    }
    write_transcript(&path, &outcome.output);
}

fn write_transcript(path: &Path, output: &str) {
    if let Err(error) = std::fs::write(path, output) {
        println!(
            "browser: could not persist transcript to {}: {error}",
            path.display()
        );
    }
}
