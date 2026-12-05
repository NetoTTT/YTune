// Where the apps keep their data. The GUI and the terminal edition share one data folder (and so one
// web player profile and Google session).
use std::path::PathBuf;

/// Application id; also the data folder name.
pub const APP_ID: &str = "io.github.netottt.ytune-lite";

/// Shared data folder: %LOCALAPPDATA%\<APP_ID> on Windows, $XDG_DATA_HOME/<APP_ID> (or
/// ~/.local/share/<APP_ID>) elsewhere.
pub fn data_dir() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    base.unwrap_or_else(|| PathBuf::from(".")).join(APP_ID)
}

/// Web player profile inside the data folder.
pub fn webview_dir() -> PathBuf {
    data_dir().join("webview")
}
