//! RAII single-flight claims for cover and thumbnail jobs.
//!
//! Ported from `references/musika/src/covers.rs` (`Claim`, lines 56-98): a
//! repeated page load while a cover is still being decoded must not start the
//! same work again, and a cancelled/panicked task must release its key instead
//! of leaking it forever. The registry locks are only ever held for a `HashSet`
//! insert/remove, never across an `.await`.

use std::collections::HashSet;
use std::sync::LazyLock;

use parking_lot::Mutex;

// RAII single-flight claims
// ---------------------------------------------------------------------------

/// In-flight registry: cover jobs keyed by source/work id.
static IN_FLIGHT_COVERS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);
/// In-flight registry: thumbnail jobs keyed by thumbnail file name.
static IN_FLIGHT_THUMBS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// Owned claim on one registry key; the key is released on drop, so a panicked
/// or cancelled task cannot leak it.
#[derive(Debug)]
pub struct Claim {
    registry: &'static Mutex<HashSet<String>>,
    key: String,
}

impl Claim {
    /// The claimed key.
    pub fn key(&self) -> &str {
        &self.key
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.registry.lock().remove(&self.key);
    }
}

/// Claims a cover job for `key`, or `None` when another task owns it.
pub fn claim_cover(key: &str) -> Option<Claim> {
    claim(&IN_FLIGHT_COVERS, key)
}

/// Claims a thumbnail job for `name`, or `None` when another task owns it.
pub fn claim_thumbnail(name: &str) -> Option<Claim> {
    claim(&IN_FLIGHT_THUMBS, name)
}

/// Whether a cover job for `key` is currently in flight.
pub fn cover_in_flight(key: &str) -> bool {
    IN_FLIGHT_COVERS.lock().contains(key)
}

/// Whether a thumbnail job for `name` is currently in flight.
pub fn thumbnail_in_flight(name: &str) -> bool {
    IN_FLIGHT_THUMBS.lock().contains(name)
}

fn claim(registry: &'static Mutex<HashSet<String>>, key: &str) -> Option<Claim> {
    if !registry.lock().insert(key.to_string()) {
        return None;
    }
    Some(Claim {
        registry,
        key: key.to_string(),
    })
}

// ---------------------------------------------------------------------------
// Async bounded pipeline
// ---------------------------------------------------------------------------
