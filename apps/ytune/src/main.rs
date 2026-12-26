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
    let as_service = std::env::args().skip(1).any(|a| a == "service" || a == "--service");
    // --log=path or YTUNE_LITE_LOG=path (test driver); the service always logs to logs/, the app
    // only in a diag build with diagnostic.json on (see ytune_core::log::init_auto)
    log::init_auto(if as_service { "service" } else { "lite" }, env!("CARGO_PKG_VERSION"));
    // the background service (started detached in client mode): no window, no Slint
    if as_service {
        let code = app::service::run_service();
        log::flush();
        std::process::exit(code);
    }
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::args().find_map(|a| a.strip_prefix("--preview-icons=").map(std::path::PathBuf::from)) {
        return preview::run(dir);
    }
    player::select_backend();
    // flag names only: the full argument list can hold paths and deep links
    log::log("start", serde_json::json!({ "pid": std::process::id(), "flags": ytune_core::diag::redact::arg_names(std::env::args()) }));
    app::run();
}
