// YTune native MVP: Slint UI (software renderer) + hidden official YouTube Music player (WebView2).
// Args: --log=path.jsonl --script="..." --vol=0..1
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app;
mod covers;
#[cfg(all(test, windows))]
mod fontcheck;
mod i18n;
mod mini;
mod os;
mod player;
#[cfg(debug_assertions)]
mod preview;
mod theme;
mod updater;
#[cfg(test)]
mod uitest;

slint::include_modules!();

pub use ytune_core::{discord, innertube, log};
pub use ytune_platform::{chrome, fx, hotkeys, tray};

fn main() {
    i18n::init();
    // which YTune joins listen-together rooms (the service runs in this binary too)
    ytune_service::together::set_app("lite");
    // --log=path, or YTUNE_LITE_LOG=path (a developer's own machine: nothing is logged otherwise)
    log::init(&log::arg("log", &std::env::var("YTUNE_LITE_LOG").unwrap_or_default()));
    // the background service (started detached in client mode): no window, no Slint
    if std::env::args().skip(1).any(|a| a == "service" || a == "--service") {
        std::process::exit(app::service::run_service());
    }
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::args().find_map(|a| a.strip_prefix("--preview-icons=").map(std::path::PathBuf::from)) {
        return preview::run(dir);
    }
    player::select_backend();
    log::log("start", serde_json::json!({ "pid": std::process::id(), "args": std::env::args().collect::<Vec<_>>() }));
    app::run();
}
