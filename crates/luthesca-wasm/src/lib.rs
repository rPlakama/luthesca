//! Client-side WebAssembly core for Luthesca.
//!
//! T0.1 stub: the Canvas manga/PDF reader ring prefetcher, the reflowable
//! novel paginator, the virtualized library layout calculator and the
//! `luthesca-theme` bridge land in M4/M5. This crate is compiled for
//! `wasm32-unknown-unknown` and must not depend on server/Linux code.

/// Workspace identifier exposed so the server and the WASM client can assert
/// that both were built from the same source tree.
pub const CRATE_NAME: &str = "luthesca-wasm";
