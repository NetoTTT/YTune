// Background service: `ytune on` starts it detached; it owns the hidden player, the queue and the
// session, and keeps playing with no terminal open. The TUI and the quick commands are its clients.
pub mod cli;
pub mod client;
pub mod daemon;
pub mod ipc;
pub mod proto;
pub mod server;
pub mod session;
