//! Client-side WebAssembly core for Luthesca (§A.1.7).
//!
//! This crate is the *compute* layer of the zero-bundler web client: pure Rust
//! that compiles to `wasm32-unknown-unknown`, bridges to the DOM through
//! `wasm-bindgen`, and stays free of any server/Linux dependency. The document
//! and visual shell remain plain HTML/CSS/ES modules; only the hot paths live
//! here.
//!
//! # Modules
//!
//! - [`theme`] — the Material 3 dynamic color engine: cover-seed → 32
//!   `--md-sys-color-*` CSS custom properties through `luthesca-theme`, plus the
//!   `160 ms` [`PaletteMotion`](luthesca_theme::PaletteMotion) crossfade. This
//!   module is the native-testable core; the wasm-bindgen wrappers live in the
//!   private `bridge` module.
//! - [`manga`] / [`novel`] — leaf modules reserved for the reader engines
//!   (T5.2 manga/PDF canvas and T5.3 reflowable paginator; stubs for now).
//! - [`grid`] — the virtualized library layout calculator: given the item
//!   count, viewport and scroll offset it returns the mounted slice
//!   `[start..end)` plus the `(x, y)` coordinate of every card, so the JS shell
//!   only ever mounts the ~30–50 visible DOM nodes even for 25 000+ works.
//!
//! # JavaScript surface (`wasm32` only)
//!
//! `wasm-bindgen --target web` exposes the classes/functions below from
//! `luthesca_wasm.js`; names are listed as JavaScript identifiers:
//!
//! | Export | Purpose |
//! | --- | --- |
//! | `WasmTheme` | stateful palette engine (`new("dark")`) |
//! | `WasmTheme.size` / `roleNames()` | `32` and the role → name table |
//! | `WasmTheme.setMode`, `setVariant`, `setSpec`, `setSource`, `setContrast`, `setSaturation`, `setReduceMotion` | live settings updates, all crossfaded |
//! | `WasmTheme.applySeedRgba(uint8Array, nowMs, animate)` | cover-adapted scheme from a 112 px RGBA thumbnail |
//! | `WasmTheme.applyArgbs(Uint32Array, Uint32Array, nowMs, animate)` | apply the server-cached `dark_json` / `light_json` role maps (32 ARGB values each, role order from `roleNames()`) |
//! | `WasmTheme.css(nowMs)` | the 32 declarations painted at `nowMs` (call per `requestAnimationFrame` while `isAnimating`) |
//! | `WasmTheme.targetCss()` | the settled target declarations |
//! | `WasmTheme.isAnimating(nowMs)` / `settled(nowMs)` / `durationMs()` | crossfade bookkeeping |
//! | `GridCalculator` / `GridCalculator.layout(...)` | virtualized grid windows |
//! | `prefersReducedMotion()` / `nowMs()` | `matchMedia` + `performance.now()` helpers |
//!
//! The generated package is embedded into `luthesca-server` by
//! `scripts/build-wasm.sh` + `server::assets`; the gzipped bundle gate is
//! `< 350 KiB`.
//!
//! # Example
//!
//! ```
//! use luthesca_wasm::grid::{GridConfig, layout};
//!
//! let window = layout(&GridConfig::default(), 25_000, 1440.0, 900.0, 4_000.0);
//! assert!(window.len() <= 60, "only the visible window is mounted");
//! assert!(window.start() < 25_000 && window.end() <= 25_000);
//! ```

#![forbid(unsafe_code)]

pub mod grid;
pub mod manga;
pub mod novel;
pub mod theme;

#[cfg(target_arch = "wasm32")]
mod bridge;

/// Workspace identifier exposed so the server and the WASM client can assert
/// that both were built from the same source tree.
pub const CRATE_NAME: &str = "luthesca-wasm";

/// Version of this crate, surfaced to the JS shell for the diagnostics view.
pub const CRATE_VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_is_stable() {
        assert_eq!(CRATE_NAME, "luthesca-wasm");
    }

    #[test]
    fn crate_version_matches_manifest() {
        assert_eq!(CRATE_VERSION, env!("CARGO_PKG_VERSION"));
    }
}
