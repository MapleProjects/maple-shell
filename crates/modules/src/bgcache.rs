//! Non-blocking background cache for expensive system probes.
//!
//! The settings panel repaints on every pointer move and on every animation
//! frame, so everything its `draw()` needs must be free. Several pages shell
//! out to `nmcli`, `bluetoothctl`, `hyprctl` or `checkupdates`. A single
//! `bluetoothctl --timeout 4 scan on` ran synchronously inside `draw_wifi` and
//! froze the panel for 4.1 s — measured with `MAPLE_PROFILE=1`:
//!
//! ```text
//! [flow] Redraw
//! [mod] 4144799us      <- one frame, opening "Conexiones"
//! ```
//!
//! That is what read as "the menu takes forever to come back": the process was
//! blocked in the fork, not animating. [`BgCache`] keeps the last known value
//! and refreshes it on a worker thread, so `get()` returns immediately with
//! the previous snapshot and the caller notices the new value through
//! [`BgCache::generation`].

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A value that is refreshed off the UI thread.
pub struct BgCache<T: Clone + Send + 'static> {
    inner: Mutex<Inner<T>>,
    /// Bumped every time a background refresh completes.
    generation: AtomicU64,
}

struct Inner<T> {
    value: T,
    at: Option<Instant>,
    running: bool,
}

impl<T: Clone + Send + 'static> BgCache<T> {
    pub fn new(init: T) -> Self {
        BgCache {
            inner: Mutex::new(Inner {
                value: init,
                at: None,
                running: false,
            }),
            generation: AtomicU64::new(0),
        }
    }

    /// Current snapshot. **Never blocks**: when the snapshot is older than
    /// `ttl`, a worker thread starts `refresh` and the stale value is returned
    /// straight away.
    pub fn get<F>(self: &'static Self, ttl: Duration, refresh: F) -> T
    where
        F: FnOnce() -> T + Send + 'static,
    {
        let start = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let stale = g.at.map(|t| t.elapsed() >= ttl).unwrap_or(true);
            if stale && !g.running {
                g.running = true;
                true
            } else {
                false
            }
        };
        if start {
            let spawned = std::thread::Builder::new()
                .name("maple-probe".into())
                .spawn(move || {
                    let fresh = refresh();
                    {
                        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        g.value = fresh;
                        g.at = Some(Instant::now());
                        g.running = false;
                    }
                    self.generation.fetch_add(1, Ordering::Relaxed);
                });
            if spawned.is_err() {
                // Could not spawn: clear the flag so the next frame retries
                // instead of leaving the cache permanently stale.
                let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                g.running = false;
            }
        }
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.value.clone()
    }

    /// Number of completed refreshes. A module that repaints on demand compares
    /// it with the value seen last frame to know when new data landed.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    /// Mark the snapshot stale so the next `get()` refreshes it in the
    /// background. The current value is kept, so the page does not blank.
    pub fn invalidate(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn get_returns_immediately_with_the_stale_value() {
        static CACHE: OnceLock<BgCache<u32>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| BgCache::new(1));
        static DONE: AtomicUsize = AtomicUsize::new(0);

        // The very first call must not wait for the worker: it returns the
        // initial value while the refresh happens in the background.
        let first = cache.get(Duration::from_secs(60), || {
            std::thread::sleep(Duration::from_millis(200));
            DONE.fetch_add(1, Ordering::Relaxed);
            2
        });
        assert_eq!(first, 1, "a stale snapshot must be served, not the new one");

        // Wait for the worker to land, then the next call sees the fresh value
        // without spawning another worker (TTL not expired).
        for _ in 0..50 {
            if DONE.load(Ordering::Relaxed) == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let second = cache.get(Duration::from_secs(60), || 3);
        assert_eq!(second, 2);
        assert_eq!(DONE.load(Ordering::Relaxed), 1, "one refresh only");
    }

    #[test]
    fn invalidate_makes_the_next_get_refresh_again() {
        static CACHE: OnceLock<BgCache<u32>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| BgCache::new(0));
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let before = cache.generation();
        cache.invalidate();
        let _ = cache.get(Duration::from_secs(60), || CALLS.fetch_add(1, Ordering::Relaxed) as u32 + 1);
        for _ in 0..50 {
            if cache.generation() > before {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(cache.generation() > before, "invalidate must trigger a refresh");
    }
}
