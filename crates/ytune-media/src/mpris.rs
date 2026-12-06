// MPRIS over D-Bus (souvlaki + zbus): playerctl, the sound applet, media keys and the lock screen.
// D-Bus calls arrive on souvlaki's own thread.
use crate::{Config, MediaCmd, MediaInfo};
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};
use std::time::Duration;

pub struct Controls {
    c: MediaControls,
}

impl Controls {
    pub fn start(cfg: Config, on_cmd: Box<dyn Fn(MediaCmd) + Send + Sync>) -> Result<Controls, String> {
        let pc = PlatformConfig { dbus_name: cfg.dbus_name, display_name: cfg.display_name, hwnd: None };
        let mut c = MediaControls::new(pc).map_err(|e| format!("{e:?}"))?;
        c.attach(move |ev: MediaControlEvent| {
            let cmd = match ev {
                MediaControlEvent::Toggle => MediaCmd::Toggle,
                MediaControlEvent::Play => MediaCmd::Play,
                MediaControlEvent::Pause => MediaCmd::Pause,
                MediaControlEvent::Stop => MediaCmd::Stop,
                MediaControlEvent::Next => MediaCmd::Next,
                MediaControlEvent::Previous => MediaCmd::Prev,
                MediaControlEvent::SetPosition(MediaPosition(t)) => MediaCmd::SetPosition(t),
                MediaControlEvent::Raise => MediaCmd::Raise,
                MediaControlEvent::Quit => MediaCmd::Quit,
                _ => return,
            };
            on_cmd(cmd);
        })
        .map_err(|e| format!("{e:?}"))?;
        Ok(Controls { c })
    }

    pub fn update(&mut self, m: &MediaInfo) {
        let _ = self.c.set_metadata(MediaMetadata {
            title: Some(&m.title),
            artist: Some(&m.artist),
            album: m.album.as_deref(),
            cover_url: (!m.cover_url.is_empty()).then_some(m.cover_url.as_str()),
            duration: (m.duration > 0.0).then(|| Duration::from_secs_f64(m.duration)),
        });
        let pos = Some(MediaPosition(Duration::from_secs_f64(m.position.max(0.0))));
        let _ = self.c.set_playback(if m.playing { MediaPlayback::Playing { progress: pos } } else { MediaPlayback::Paused { progress: pos } });
    }

    pub fn clear(&mut self) {
        let _ = self.c.set_metadata(MediaMetadata::default());
        let _ = self.c.set_playback(MediaPlayback::Stopped);
    }
}
