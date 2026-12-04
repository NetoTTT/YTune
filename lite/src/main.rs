// YTune native MVP: Slint UI (software renderer) + hidden official YouTube Music player (WebView2).
// Modules:
//   app        state, actions, bridge events, test script
//   innertube  anonymous InnerTube client (cookie-ready) + response parsing from YTune Lite
//   player     hidden WebView2 player host, skip-ad trusted click
//   covers     cover download/decode/resize workers + LRU
//   theme      presets and follow-the-cover palette
//   tray       system tray icon and menu
//   mini       tray mini player window
//   log        JSON-lines test log and CLI args
// Args: --log=path.jsonl --script="..." --vol=0..1
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app;
mod chrome;
mod covers;
mod discord;
mod fx;
mod innertube;
mod log;
mod mini;
mod player;
mod theme;
mod tray;
mod updater;

slint::include_modules!();

fn main() {
    log::init(&log::arg("log", ""));
    slint::BackendSelector::new().renderer_name("software".into()).select().ok();
    log::log("start", serde_json::json!({ "pid": std::process::id(), "args": std::env::args().collect::<Vec<_>>() }));
    app::run();
}
