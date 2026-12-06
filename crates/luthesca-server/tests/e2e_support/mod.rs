//! Shared harness for the real-server end-to-end integration suite.
//!
//! Rust does not allow `#[test]` crates to reuse another test crate directly,
//! so the harness lives in this subdirectory module and `tests/integration_e2e.rs`
//! pulls it in with `mod e2e_support;`. Modules:
//!
//! * [`files`] — synthetic EPUB/CBZ/TXT/PDF library fixtures (no checked-in blobs);
//! * [`http`] — minimal blocking HTTP/1.1 client over `std` sockets;
//! * [`server`] — temporary deployment (0600 `env.yaml`, data/cache dirs) and the
//!   real `luthesca-server` child process lifecycle;
//! * [`db`] — direct `library.db` fixture surgery (pinned ids, auth reset, state
//!   injection between the API phase and the real-browser phase);
//! * [`browser`] — `web/tests/shell-e2e.mjs` real-server orchestration.

pub mod browser;
pub mod db;
pub mod files;
pub mod http;
pub mod phase_a;
pub mod server;
