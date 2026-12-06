//! Luthesca server entry point.
//!
//! T0.1 stub: the typed `env.yaml` loader (T0.2), the Linux kernel primitives
//! (T0.3), the dual SQLite engine (M1), OpenSSL auth (M2) and the Axum router
//! (M2+) are wired in by later tasks.

// Luthesca is Linux-only by design (InitialIMPL.md §0.1). Fail the build with
// a readable diagnostic instead of producing a binary that cannot work.
#[cfg(not(target_os = "linux"))]
compile_error!("luthesca-server only supports target_os = \"linux\"");

fn main() {
    // Replaced by the real startup sequence in T0.2.
}
