// YTune native MVP: Slint UI (software renderer) + hidden official YouTube Music player (WebView2).
// Args: --log=path.jsonl --script="..." --vol=0..1
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app;
mod covers;
mod i18n;
mod mini;
#[cfg_attr(target_os = "linux", path = "player_linux.rs")]
mod player;
mod theme;
mod updater;

slint::include_modules!();

pub use ytune_core::{discord, innertube, log};
pub use ytune_platform::{chrome, fx, hotkeys, tray};
#[cfg(not(windows))]
pub use ytune_platform::x11;

fn main() {
    i18n::init();
    log::init(&log::arg("log", ""));
    #[cfg(target_os = "linux")]
    player::init();
    #[cfg(not(target_os = "linux"))]
    slint::BackendSelector::new().renderer_name("software".into()).select().ok();
    #[cfg(target_os = "linux")]
    slint::BackendSelector::new().renderer_name("software".into()).with_winit_window_attributes_hook(player::window_attrs).select().ok();
    log::log("start", serde_json::json!({ "pid": std::process::id(), "args": std::env::args().collect::<Vec<_>>() }));
    app::run();
}
