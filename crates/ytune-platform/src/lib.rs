// Platform layer: what depends on the operating system's window system and shell, behind small APIs the
// app calls. Each platform folder (windows/, linux/) exposes the same module and function names; this
// file picks one. On Linux chrome/fx are no-ops and X11 does focus, pointer and shortcuts.
#[cfg_attr(windows, path = "windows/mod.rs")]
#[cfg_attr(not(windows), path = "linux/mod.rs")]
mod os;

pub mod hotkeys;
pub use os::{chrome, fx, tray};
#[cfg(not(windows))]
pub use os::x11;

pub use ytune_core::{i18n, log};
