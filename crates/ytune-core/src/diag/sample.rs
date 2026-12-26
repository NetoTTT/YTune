// Per-call-site sampling: a static atomic per site, no map and no lock on the caller's path.
// Decide with these BEFORE building a payload.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

fn now_ms() -> u64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    // +1 so a fresh sampler (last = 0) always lets the first call through
    T0.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// At most one `true` per interval.
pub struct Sampler {
    last: AtomicU64,
    skipped: AtomicU64,
}

impl Sampler {
    pub const fn new() -> Self {
        Sampler { last: AtomicU64::new(0), skipped: AtomicU64::new(0) }
    }

    /// True when `ms` milliseconds passed since the last `true` (the first call is always true).
    pub fn ready(&self, ms: u64) -> bool {
        let now = now_ms();
        let last = self.last.load(Ordering::Relaxed);
        if last != 0 && now.saturating_sub(last) < ms {
            self.skipped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        // one winner when threads race
        self.last.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_ok()
    }

    /// Calls suppressed since the last time this was read.
    pub fn take_skipped(&self) -> u64 {
        self.skipped.swap(0, Ordering::Relaxed)
    }
}

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

/// Collapses repeated identical content: `check(key)` returns `Some(repeats)` when the content
/// changed (or `every_ms` passed), with how many identical calls were skipped before it.
pub struct Dedup {
    key: AtomicU64,
    repeats: AtomicU64,
    at: AtomicU64,
}

impl Dedup {
    pub const fn new() -> Self {
        Dedup { key: AtomicU64::new(0), repeats: AtomicU64::new(0), at: AtomicU64::new(0) }
    }

    pub fn check(&self, key: u64, every_ms: u64) -> Option<u64> {
        let now = now_ms();
        let old = self.key.swap(key, Ordering::Relaxed);
        let at = self.at.load(Ordering::Relaxed);
        if old == key && at != 0 && now.saturating_sub(at) < every_ms {
            self.repeats.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        self.at.store(now, Ordering::Relaxed);
        Some(self.repeats.swap(0, Ordering::Relaxed))
    }
}

impl Default for Dedup {
    fn default() -> Self {
        Self::new()
    }
}

/// A cheap content key for `Dedup` (not for privacy: use `redact::h8` for that).
pub fn key_of(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish() | 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampler_first_then_quiet() {
        let s = Sampler::new();
        assert!(s.ready(60_000));
        assert!(!s.ready(60_000));
        assert!(!s.ready(60_000));
        assert_eq!(s.take_skipped(), 2);
        assert!(s.ready(0));
    }

    #[test]
    fn dedup_counts_repeats() {
        let d = Dedup::new();
        assert_eq!(d.check(key_of("a"), 60_000), Some(0));
        assert_eq!(d.check(key_of("a"), 60_000), None);
        assert_eq!(d.check(key_of("a"), 60_000), None);
        assert_eq!(d.check(key_of("b"), 60_000), Some(2));
    }
}
