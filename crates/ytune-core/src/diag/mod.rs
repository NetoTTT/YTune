// Diagnostic mode. Every build has the rotating writer (writer.rs), the masking pass (redact.rs),
// the flag file reader (flag.rs) and the per-call-site samplers (sample.rs). Only builds with the
// `diag` cargo feature turn the detailed events on: without it `ev!` expands to nothing, so the
// payload expressions are never evaluated and normal users run no extra code.
pub mod export;
pub mod flag;
pub mod redact;
pub mod sample;
pub(crate) mod writer;

pub use sample::{Dedup, Sampler};

use std::sync::atomic::{AtomicBool, Ordering};

/// Version of the line format (written in `diag-start`).
pub const SCHEMA: u32 = 1;

/// "diag" in builds with the `diag` feature, "normal" otherwise.
pub const FLAVOR: &str = if cfg!(feature = "diag") { "diag" } else { "normal" };

static ON: AtomicBool = AtomicBool::new(false);

/// Detailed diagnostic events are being recorded (diag build, flag on, writer running).
#[inline]
pub fn on() -> bool {
    cfg!(feature = "diag") && ON.load(Ordering::Relaxed)
}

pub(crate) fn set_on(v: bool) {
    ON.store(v && cfg!(feature = "diag"), Ordering::Relaxed);
}

/// Whether this binary was built with the `diag` feature.
pub const fn is_diag_build() -> bool {
    cfg!(feature = "diag")
}

/// `<data_dir>/logs`: one file set per process (`<proc>-<pid>.<n>.log`, older ones gzipped).
pub fn logs_dir() -> std::path::PathBuf {
    crate::paths::data_dir().join("logs")
}

#[doc(hidden)]
pub use serde_json::json as __json;

/// A diagnostic event: `ev!("it-req", { "status": 200, "ms": ms })`. Without the `diag` feature it
/// compiles to nothing (the payload is not evaluated); with it, the payload is only built when
/// diagnostics are on. Expensive work (cookie summaries, hashes) belongs inside the payload.
#[cfg(feature = "diag")]
#[macro_export]
macro_rules! diag_ev {
    ($ev:expr, $($p:tt)+) => {
        if $crate::diag::on() {
            $crate::log::log($ev, $crate::diag::__json!($($p)+));
        }
    };
}

/// A diagnostic event (compiled out: this build has no `diag` feature).
#[cfg(not(feature = "diag"))]
#[macro_export]
macro_rules! diag_ev {
    ($($t:tt)*) => {};
}

/// True at most once every `ms` milliseconds for this call site (lock-free, decided before any
/// payload is built). Works in every build: used for the noise fixes too.
#[macro_export]
macro_rules! diag_every {
    ($ms:expr) => {{
        static S: $crate::diag::Sampler = $crate::diag::Sampler::new();
        S.ready($ms)
    }};
}

pub use crate::diag_ev as ev;
pub use crate::diag_every as every;

#[cfg(test)]
mod tests {
    #[test]
    fn macros_expand_in_both_builds() {
        let n = 3;
        // off (no writer started): must not panic, and without the feature must not even evaluate
        crate::diag::ev!("test-ev", { "n": n, "s": "x" });
        // one static per call site: the same site twice in a row lets only the first through
        let hits = (0..3).filter(|_| crate::diag::every!(60_000)).count();
        assert_eq!(hits, 1);
        let _ = n;
    }
}
