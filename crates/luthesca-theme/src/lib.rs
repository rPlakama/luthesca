//! Shared Material 3 Expressive HCT color engine for Luthesca.
//!
//! T0.1 stub: the palette engine (`material-colors` HCT solver, `Spec::Dms`
//! 2025 variant, `Dominant`/`Colorful` scoring and `PaletteMotion` crossfades)
//! lands in M4. This crate must stay WASM-safe: no filesystem, network,
//! threads or Linux-only dependencies, so it compiles for
//! `wasm32-unknown-unknown` unchanged.

/// Workspace identifier exposed so the server and the WASM client can assert
/// that both were built from the same source tree.
pub const CRATE_NAME: &str = "luthesca-theme";
