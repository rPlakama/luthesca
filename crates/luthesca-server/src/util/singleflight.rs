//! Generic async singleflight deduplicator and fire-and-forget claim guard.
//!
//! Coalesces concurrent in-flight work for the same key so expensive CPU,
//! disk, or SQLite operations run once per active burst. Transient errors and
//! cancelled/panicked leaders clean up their map slot on drop so subsequent
//! callers can retry.

use std::fmt;
use std::future::Future;
use std::hash::Hash;
use std::sync::Arc;

use dashmap::DashMap;
use dashmap::mapref::entry::Entry;
use tokio::sync::OnceCell;

/// Cloneable error message shared across coalesced callers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedError(Arc<str>);

impl SharedError {
    /// Creates a new [`SharedError`] from an error message.
    #[must_use]
    pub fn new(message: impl AsRef<str>) -> Self {
        Self(Arc::from(message.as_ref()))
    }

    /// Returns the underlying error message.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SharedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SharedError {}

type Cell<V> = Arc<OnceCell<Result<V, SharedError>>>;

#[derive(Debug)]
struct Inner<K: Eq + Hash, V> {
    inflight: DashMap<K, Cell<V>>,
    claims: DashMap<K, ()>,
}

/// Async singleflight deduplicator keyed by `K` returning `V`.
#[derive(Debug)]
pub struct Singleflight<K: Eq + Hash, V> {
    inner: Arc<Inner<K, V>>,
}

impl<K: Eq + Hash, V> Clone for Singleflight<K, V> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<K: Eq + Hash, V> Default for Singleflight<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Eq + Hash, V> Singleflight<K, V> {
    /// Creates an empty [`Singleflight`] registry.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                inflight: DashMap::new(),
                claims: DashMap::new(),
            }),
        }
    }
}

impl<K: Eq + Hash + Clone, V: Clone> Singleflight<K, V> {
    /// Runs `f` once for all concurrent callers sharing `key`.
    ///
    /// Followers await the leader's [`OnceCell`] and receive a cloned result.
    /// When the leader completes, fails, or is cancelled, the entry is removed
    /// from the map so future callers can re-execute fresh work.
    ///
    /// # Errors
    ///
    /// Returns [`SharedError`] formatted from `E::to_string()` if `f` fails.
    pub async fn do_work<F, Fut, E>(&self, key: K, f: F) -> Result<V, SharedError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<V, E>>,
        E: fmt::Display,
    {
        let cell = {
            let entry = self
                .inner
                .inflight
                .entry(key.clone())
                .or_insert_with(|| Arc::new(OnceCell::new()));
            Arc::clone(entry.value())
        };
        let result = cell
            .get_or_init(|| async {
                let _guard = InflightGuard {
                    map: &self.inner.inflight,
                    key: &key,
                    cell: &cell,
                };
                f().await.map_err(|err| SharedError::new(err.to_string()))
            })
            .await;
        result.clone()
    }

    /// Attempts to claim `key` for a fire-and-forget background job.
    ///
    /// Returns `Some(ClaimGuard)` for the first caller and `None` while that
    /// guard is still alive, allowing followers to return immediately.
    #[must_use]
    pub fn try_claim(&self, key: K) -> Option<ClaimGuard<K, V>> {
        match self.inner.claims.entry(key.clone()) {
            Entry::Occupied(_) => None,
            Entry::Vacant(slot) => {
                slot.insert(());
                Some(ClaimGuard {
                    inner: Arc::clone(&self.inner),
                    key,
                })
            }
        }
    }
}

struct InflightGuard<'a, K: Eq + Hash, V> {
    map: &'a DashMap<K, Cell<V>>,
    key: &'a K,
    cell: &'a Cell<V>,
}

impl<K: Eq + Hash, V> Drop for InflightGuard<'_, K, V> {
    fn drop(&mut self) {
        let _ = self
            .map
            .remove_if(self.key, |_, existing| Arc::ptr_eq(existing, self.cell));
    }
}

/// RAII guard holding an active `try_claim` slot until dropped.
#[derive(Debug)]
pub struct ClaimGuard<K: Eq + Hash, V> {
    inner: Arc<Inner<K, V>>,
    key: K,
}

impl<K: Eq + Hash, V> Drop for ClaimGuard<K, V> {
    fn drop(&mut self) {
        let _ = self.inner.claims.remove(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[tokio::test]
    async fn coalesces_concurrent_callers_to_single_execution() {
        let sf = Arc::new(Singleflight::<String, usize>::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::with_capacity(32);
        for _ in 0..32 {
            let sf = Arc::clone(&sf);
            let calls = Arc::clone(&calls);
            handles.push(tokio::spawn(async move {
                sf.do_work("k1".to_owned(), || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    Ok::<_, &str>(42)
                })
                .await
            }));
        }
        for handle in handles {
            let res = handle.await.expect("task joined");
            assert_eq!(res, Ok(42));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn failure_or_cancellation_cleans_up_slot_for_retry() {
        let sf = Singleflight::<String, usize>::new();
        let err = sf
            .do_work("k1".to_owned(), || async { Err::<usize, &str>("boom") })
            .await;
        assert!(err.is_err());

        let ok = sf
            .do_work("k1".to_owned(), || async { Ok::<_, &str>(7) })
            .await;
        assert_eq!(ok, Ok(7));

        let sf_arc = Arc::new(sf);
        let sf_bg = Arc::clone(&sf_arc);
        let started = Arc::new(tokio::sync::Notify::new());
        let started_bg = Arc::clone(&started);
        let handle = tokio::spawn(async move {
            let _ = sf_bg
                .do_work("k2".to_owned(), || async {
                    started_bg.notify_one();
                    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                    Ok::<_, &str>(1)
                })
                .await;
        });
        started.notified().await;
        handle.abort();
        let _ = handle.await;

        let after_abort = sf_arc
            .do_work("k2".to_owned(), || async { Ok::<_, &str>(99) })
            .await;
        assert_eq!(after_abort, Ok(99));
    }

    #[test]
    fn try_claim_allows_only_one_holder_at_a_time() {
        let sf = Singleflight::<String, ()>::new();
        let guard = sf.try_claim("work-1".to_owned());
        assert!(guard.is_some());
        assert!(sf.try_claim("work-1".to_owned()).is_none());
        drop(guard);
        assert!(sf.try_claim("work-1".to_owned()).is_some());
    }
}
