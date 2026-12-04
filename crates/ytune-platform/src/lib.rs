// Platform layer: what depends on the operating system's window system and shell, behind small APIs the
// app calls. Windows only for now; Linux (MPRIS, StatusNotifier, X11/Wayland) comes next to these.
#[cfg(windows)]
pub mod chrome;
#[cfg(windows)]
pub mod fx;
#[cfg(windows)]
pub mod hotkeys;
pub mod tray;

pub use ytune_core::{i18n, log};
