//! Luthesca server library root.
//!
//! Luthesca is Linux-only by design (InitialIMPL.md §0.1), so the whole crate
//! fails to compile on any other target instead of producing a broken binary.
//! The binary entry point in `main.rs` stays thin; every subsystem lives in a
//! module here so the integration suites under `tests/` can drive it directly.

#[cfg(not(target_os = "linux"))]
compile_error!("luthesca-server only supports target_os = \"linux\"");

pub mod config;
pub mod crypto;
pub mod db;
pub mod formats;
pub mod fsync_batcher;
#[cfg(feature = "io-uring")]
pub mod io_uring_read;
pub mod linux;
pub mod providers;
pub mod scanner;
pub mod search;
pub mod server;
pub mod util;
