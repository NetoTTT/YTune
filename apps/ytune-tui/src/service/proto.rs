// The wire protocol, front-end neutral (crates/ytune-service/PROTOCOL.md). The TUI only mirrors the
// parts (app/remote.rs); the session that builds them is ytune-service's.
pub use ytune_service::proto::*;
