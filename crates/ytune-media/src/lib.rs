//! System media controls (media keys, the OS media panel / sound applet): SMTC on Windows, MPRIS
//! (D-Bus) on Linux. One small API for both apps: start with a name and a command callback, then
//! push the track and play state with `update`. Dropping the `Media` unregisters it.
use std::time::Duration;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use crate::windows as imp;
#[cfg(not(windows))]
mod mpris;
#[cfg(not(windows))]
use crate::mpris as imp;

/// A command from the OS. Called on a platform thread (D-Bus / WinRT threadpool): hop to your own loop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MediaCmd {
    Toggle,
    Play,
    Pause,
    Stop,
    Next,
    Prev,
    SetPosition(Duration),
    Raise,
    Quit,
}

/// What the OS shows. Durations in seconds; `duration <= 0` = unknown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaInfo {
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub cover_url: String,
    pub duration: f64,
    pub playing: bool,
    pub position: f64,
}

impl MediaInfo {
    /// Worth pushing again: another track or state, or the position drifted (a seek).
    pub fn differs(&self, o: &MediaInfo) -> bool {
        let base = |m: &MediaInfo| (m.track_id.clone(), m.title.clone(), m.artist.clone(), m.album.clone(), m.cover_url.clone(), m.playing);
        if base(self) != base(o) || (self.duration - o.duration).abs() >= 1.5 {
            return true;
        }
        // a playing track moves by itself; only a jump counts. `o` is the older one.
        (self.position - o.position).abs() > 3.0 && (!self.playing || (self.position - o.position) < 0.0 || (self.position - o.position) > 20.0)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// MPRIS: org.mpris.MediaPlayer2.<dbus_name>
    pub dbus_name: &'static str,
    /// MPRIS Identity
    pub display_name: &'static str,
}

pub struct Media {
    inner: imp::Controls,
    last: Option<MediaInfo>,
}

impl Media {
    pub fn start(cfg: Config, on_cmd: impl Fn(MediaCmd) + Send + Sync + 'static) -> Result<Media, String> {
        Ok(Media { inner: imp::Controls::start(cfg, Box::new(on_cmd))?, last: None })
    }

    /// Pushes `m` (always; see `update_if_changed` for the deduped form).
    pub fn update(&mut self, m: &MediaInfo) {
        self.inner.update(m);
        self.last = Some(m.clone());
    }

    /// Pushes `m` only when `MediaInfo::differs` from the last one pushed.
    pub fn update_if_changed(&mut self, m: &MediaInfo) -> bool {
        if self.last.as_ref().is_some_and(|l| !m.differs(l)) {
            return false;
        }
        self.update(m);
        true
    }

    /// Nothing playing: the OS hides the track.
    pub fn clear(&mut self) {
        if self.last.take().is_some() {
            self.inner.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(t: f64, playing: bool) -> MediaInfo {
        MediaInfo { track_id: "a".into(), title: "T".into(), artist: "A".into(), duration: 200.0, playing, position: t, ..Default::default() }
    }

    #[test]
    fn differs_only_on_real_changes() {
        assert!(!m(15.0, true).differs(&m(10.0, true)), "playing moves by itself");
        assert!(m(80.0, true).differs(&m(10.0, true)), "seek forward");
        assert!(m(2.0, true).differs(&m(10.0, true)), "seek back");
        assert!(m(10.0, false).differs(&m(10.0, true)), "paused");
        assert!(m(50.0, false).differs(&m(10.0, false)), "seek while paused");
        let mut other = m(10.0, true);
        other.track_id = "b".into();
        assert!(other.differs(&m(10.0, true)));
    }
}
