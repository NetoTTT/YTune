// The TUI as a client of the service: events and command errors become Msg::Remote for the app loop.
use crate::app::Msg;
use serde_json::Value;
use std::sync::mpsc::Sender;

fn sink(app: Sender<Msg>) -> ytune_service::client::Sink {
    Box::new(move |v| app.send(Msg::Remote(v)).is_ok())
}

/// Commands go out in order on a worker thread; answers that matter come back as events.
pub struct Link(ytune_service::client::Link);

impl Link {
    pub fn start(ep: String, app: Sender<Msg>) -> Link {
        Link(ytune_service::client::Link::start(ep, sink(app)))
    }

    pub fn send(&self, v: Value) {
        self.0.send(v)
    }
}

/// Subscribes and forwards every event; `gone` when the service stops, then the TUI links up again
/// by itself as soon as a service answers (after an update's restart: the same track, same second).
pub fn subscribe(ep: &str, app: Sender<Msg>) -> Result<Value, String> {
    ytune_service::client::subscribe_auto(ep, NEEDS, Some(Box::new(super::daemon::spawn_detached)), sink(app))
}

/// What the TUI needs from the service (it mirrors the queue and has the service build lists).
pub const NEEDS: &[&str] = &[super::proto::CAP_QUEUE, super::proto::CAP_LISTS, super::proto::CAP_TOGETHER_V5, super::proto::CAP_SAVE_QUEUE, super::proto::CAP_LOCAL];

/// The tui.toml settings the service acts on, for its `config` command (PROTOCOL.md).
pub fn service_config(c: &crate::config::Config) -> Value {
    serde_json::json!({
        "discord": c.discord_presence,
        "discord_bar": c.discord_bar,
        "badge": [c.discord_badge[0], c.discord_badge[1]],
        "scrobble": c.scrobble,
        "auto_skip_ads": c.auto_skip_ads,
        "idle_minutes": c.idle_minutes,
        "media_controls": c.media_controls,
        "prefer_video": c.prefer_video,
        "language": c.language,
        "room_likes": c.room_likes,
        "skip_ai": c.skip_ai,
        "ai_scan": c.ai_scan,
        "local_share": c.local_share,
        "local_art": c.local_art,
        // tui.toml's music folders, for a service that has none yet (it owns the shared list)
        "local_dirs_seed": c.local_dirs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_reach_the_service() {
        let c = crate::config::Config { discord_presence: false, scrobble: true, idle_minutes: 30, auto_skip_ads: false, ..Default::default() };
        let v = service_config(&c);
        assert_eq!((v["discord"].clone(), v["scrobble"].clone(), v["idle_minutes"].clone(), v["auto_skip_ads"].clone()), (serde_json::json!(false), serde_json::json!(true), serde_json::json!(30), serde_json::json!(false)));
        // the service accepts every key it gets
        let mut cfg = ytune_service::queue_session::QueueCfg::default();
        cfg.apply(&v).unwrap();
        assert_eq!(cfg.idle_minutes, 30);
        assert!(!cfg.discord);
        let v = service_config(&crate::config::Config { local_dirs: vec!["~/Music".into(), "/mnt/b".into()], ..Default::default() });
        cfg.apply(&v).unwrap();
        assert_eq!(cfg.local_dirs, ["~/Music", "/mnt/b"]);
    }
}
