// The app's OS specifics behind one API: windows.rs and linux.rs expose the same names (data folder,
// autostart, clipboard, heap trimming, work area and cursor, popup window tweaks, media controls,
// update check), so the rest of the app calls `os::...` without cfg.
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "linux.rs")]
mod imp;
pub use imp::*;

/// A command from the system media controls (MPRIS on Linux).
#[allow(dead_code)] // only built by platforms that have media controls
#[derive(Clone, Copy, Debug)]
pub enum MediaCmd {
    Toggle,
    Play,
    Pause,
    Next,
    Prev,
    SetPosition(std::time::Duration),
    Raise,
    Quit,
}

