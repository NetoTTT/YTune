// Background service: `ytune on` starts it detached; it owns the hidden player, the queue and the
// session, and keeps playing with no terminal open. The TUI, the quick commands and the desktop app
// are its clients. It is ytune-service's one session (`ytune_service::serve`), the same one
// `ytune-lite service` hosts, so whichever binary started it every front end shares it.
pub mod cli;
pub mod client;
pub mod ext_cli;
pub mod proto;
pub mod server;
pub use ytune_service::{daemon, ipc};
