//! Stages the zero-bundler web client for compile-time embedding (T4.1).
//!
//! §A.1.7 ships the server as a single self-contained executable: the pure
//! HTML/CSS/ES-module shell from `client/web/` and the `wasm-bindgen` package
//! produced by `scripts/build-wasm.sh` (`server/crates/luthesca-wasm/pkg/`) are copied into
//! `$OUT_DIR/assets/` and embedded by `include_dir!` in `src/server/assets.rs`.
//!
//! The staging directory always exists, even before `web/`/`pkg/` are built, so
//! the server keeps compiling while the frontend is still being written; the
//! runtime reports missing required files through `assets::validate()`.
//!
//! # Source overrides (Nix packaging / out-of-tree builds)
//!
//! Both source directories can be overridden from the environment (absolute
//! paths, or paths relative to the server workspace root):
//!
//! - `LUTHESCA_WEB_DIR` — the `client/web/` client root (contains `index.html`,
//!   `css/`, `js/`, …). Default: `<repo>/client/web`.
//! - `LUTHESCA_WASM_PKG_DIR` — the `wasm-bindgen --out-dir` package
//!   (`luthesca_wasm.js`, `luthesca_wasm_bg.wasm`, `manifest.json`). Default:
//!   `<workspace>/crates/luthesca-wasm/pkg`.
//!
//! The overrides only relocate the inputs; the embedded layout is unchanged
//! (`web/` at the URL root, the package under `wasm/`). `Cargo.toml` does not
//! need editing: cargo re-runs this script when either variable changes.
//!
//! Layout written to `$OUT_DIR/assets/`:
//!
//! ```text
//! index.html            client/web/ files at the URL root
//! css/… js/…
//! wasm/luthesca_wasm.js  server/crates/luthesca-wasm/pkg/* files under wasm/
//! wasm/luthesca_wasm_bg.wasm
//! wasm/manifest.json
//! ```

use std::fs;
use std::path::{Path, PathBuf};

fn warn(message: &str) {
    // `cargo:warning=` surfaces in the build log without failing the build.
    println!("cargo:warning=assets: {message}");
}

fn main() {
    let Some(manifest_dir) = std::env::var_os("CARGO_MANIFEST_DIR").map(PathBuf::from) else {
        warn("CARGO_MANIFEST_DIR is not set; embedding no static assets");
        return;
    };
    let Some(workspace) = manifest_dir.parent().and_then(Path::parent) else {
        warn("cannot locate the server workspace root from CARGO_MANIFEST_DIR");
        return;
    };
    let repo_root = workspace.parent().unwrap_or(workspace).to_path_buf();
    let Some(out_assets) = std::env::var_os("OUT_DIR").map(|dir| PathBuf::from(dir).join("assets"))
    else {
        warn("OUT_DIR is not set; embedding no static assets");
        return;
    };

    // Rebuild the server whenever the frontend inputs change. Cargo scans
    // whole directories and re-runs this script when a missing directory
    // appears, so a fresh `scripts/build-wasm.sh` invalidates the embed.
    let web_default = repo_root.join("client").join("web");
    let wasm_pkg_default = workspace.join("crates").join("luthesca-wasm").join("pkg");
    let web = source_dir("LUTHESCA_WEB_DIR", workspace, &web_default);
    let wasm_pkg = source_dir("LUTHESCA_WASM_PKG_DIR", workspace, &wasm_pkg_default);
    println!("cargo:rerun-if-env-changed=LUTHESCA_WEB_DIR");
    println!("cargo:rerun-if-env-changed=LUTHESCA_WASM_PKG_DIR");
    println!("cargo:rerun-if-env-changed=LUTHESCA_GIT_REV");
    let git_rev = std::env::var("LUTHESCA_GIT_REV")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::process::Command::new("git")
                .args(["rev-parse", "--short", "HEAD"])
                .current_dir(workspace)
                .output()
                .ok()
                .filter(|out| out.status.success())
                .and_then(|out| String::from_utf8(out.stdout).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "dev".to_string());
    println!("cargo:rustc-env=LUTHESCA_GIT_REV={git_rev}");
    println!("cargo:rerun-if-changed={}", web.display());
    println!("cargo:rerun-if-changed={}", wasm_pkg.display());
    println!(
        "cargo:rerun-if-changed={}",
        workspace.join("migrations_library").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace.join("migrations_media").display()
    );
    if web != web_default {
        println!(
            "cargo:warning=assets: using LUTHESCA_WEB_DIR={}",
            web.display()
        );
    }
    if wasm_pkg != wasm_pkg_default {
        println!(
            "cargo:warning=assets: using LUTHESCA_WASM_PKG_DIR={}",
            wasm_pkg.display()
        );
    }

    if let Err(error) = fs::remove_dir_all(&out_assets)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        warn(&format!("cannot clear {}: {error}", out_assets.display()));
    }
    if let Err(error) = fs::create_dir_all(&out_assets) {
        warn(&format!(
            "cannot create staging dir {}: {error}",
            out_assets.display()
        ));
        return;
    }

    let mut copied = 0_usize;
    stage(&web, &out_assets, &mut copied);
    stage(&wasm_pkg, &out_assets.join("wasm"), &mut copied);
    println!("cargo:rustc-env=LUTHESCA_EMBEDDED_ASSETS={copied}");
}

/// Resolves `variable` (absolute, or relative to `workspace`) with `default`
/// as the fallback when it is unset or empty.
fn source_dir(variable: &str, workspace: &Path, default: &Path) -> PathBuf {
    match std::env::var_os(variable) {
        Some(value) if !value.is_empty() => {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                workspace.join(path)
            }
        }
        _ => default.to_path_buf(),
    }
}

/// Recursively copies `source` into `target`, preserving relative paths.
fn stage(source: &Path, target: &Path, copied: &mut usize) {
    if !source.is_dir() {
        warn(&format!(
            "{} is missing; the embedded store will omit those files until it exists",
            source.display()
        ));
        return;
    }
    copy_tree(source, source, target, copied);
}

fn copy_tree(root: &Path, dir: &Path, target: &Path, copied: &mut usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        warn(&format!("cannot read {}", dir.display()));
        return;
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .collect();
    children.sort();
    for child in children {
        let Ok(relative) = child.strip_prefix(root) else {
            continue;
        };
        let destination = target.join(relative);
        if child.is_dir() {
            copy_tree(root, &child, target, copied);
        } else if child.is_file() {
            let hidden = child
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with('.'));
            if hidden {
                continue;
            }
            if let Some(parent) = destination.parent()
                && let Err(error) = fs::create_dir_all(parent)
            {
                warn(&format!("cannot create {}: {error}", parent.display()));
                continue;
            }
            match fs::copy(&child, &destination) {
                Ok(_) => *copied += 1,
                Err(error) => warn(&format!("cannot embed {}: {error}", child.display())),
            }
        }
    }
}
