// Hidden YouTube Music player: WebView2 on Windows (windows.rs), WebKitGTK on Linux (linux.rs). Both
// expose the same API (Player, Login, Probe, hwnd_of, select_backend...).
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "linux.rs")]
mod imp;
pub use imp::*;
