// Platform layer: what depends on the operating system's window system and shell, behind small APIs the
// app calls. Windows first; on Linux chrome/fx are no-ops and X11 does focus, pointer and shortcuts (linux/).
#[cfg_attr(not(windows), path = "linux/chrome.rs")]
pub mod chrome;
#[cfg_attr(not(windows), path = "linux/fx.rs")]
pub mod fx;
pub mod hotkeys;
#[cfg_attr(not(windows), path = "linux/tray.rs")]
pub mod tray;
#[cfg(not(windows))]
#[path = "linux/x11.rs"]
pub mod x11;
#[cfg(not(windows))]
#[path = "linux/desktop_keys.rs"]
pub mod desktop_keys;

pub use ytune_core::{i18n, log};
