// YTune core: everything that talks to YouTube Music or decides app behaviour without a window system.
// UI crates (Slint today, a terminal UI later) and platform code build on top of it.
pub mod color;
pub mod coverart;
pub mod covers;
pub mod deeplink;
pub mod diag;
pub mod discord;
pub mod discord_sync;
pub mod drag;
pub mod ext;
pub mod ext_decl;
pub mod i18n;
pub mod innertube;
pub mod item;
pub mod log;
pub mod lrclib;
pub mod news;
pub mod paths;
pub mod player;
pub mod queue;
pub mod retry;
pub mod scrobble;
pub mod slim;
pub mod together;
pub mod updater;
