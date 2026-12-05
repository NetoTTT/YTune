// Updates: the feed, verification and download live in ytune_core::updater; the running version and the
// public key are compile-time values of this crate (the key comes from build.rs, keys/updater.pub).
pub use ytune_core::updater::*;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Public key placeholder: filled at build time, empty means "installing disabled".
pub fn pubkey() -> &'static str {
    option_env!("YTUNE_UPDATER_PUBKEY").unwrap_or("")
}

/// Update check: the feed's installer on Windows, only the newer version on Linux (see os::check_update).
pub use crate::os::check_update as check;
