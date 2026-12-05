// MPRIS (D-Bus org.mpris.MediaPlayer2.ytune) on Linux: the desktop's sound applet, media keys and
// lock screen see the track and drive play/pause/next/prev. Fed from the same spot as Discord.
use super::*;
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};

thread_local! {
    static CONTROLS: RefCell<Option<MediaControls>> = const { RefCell::new(None) };
}

/// Registers on the session bus; D-Bus calls arrive on souvlaki's thread and hop to the UI thread.
pub(super) fn start() {
    let cfg = PlatformConfig { dbus_name: "ytune", display_name: "YTune", hwnd: None };
    let mut c = match MediaControls::new(cfg) {
        Ok(c) => c,
        Err(e) => return log("mpris", json!({ "ok": false, "e": format!("{e:?}") })),
    };
    let r = c.attach(|ev: MediaControlEvent| {
        let _ = slint::invoke_from_event_loop(move || with_app(|a| a.mpris_event(ev)));
    });
    log("mpris", json!({ "ok": r.is_ok(), "e": r.err().map(|e| format!("{e:?}")) }));
    CONTROLS.with(|x| *x.borrow_mut() = Some(c));
}

pub(super) fn stop() {
    CONTROLS.with(|x| x.borrow_mut().take());
}

/// Current track and play state (called with every presence change: track, play/pause, seek).
pub(super) fn update(p: &Presence) {
    CONTROLS.with(|x| {
        let mut x = x.borrow_mut();
        let Some(c) = x.as_mut() else { return };
        let _ = c.set_metadata(MediaMetadata {
            title: Some(&p.title),
            artist: Some(&p.artist),
            album: None,
            cover_url: (!p.thumb.is_empty()).then_some(p.thumb.as_str()),
            duration: (p.d > 0.0).then(|| Duration::from_secs_f64(p.d)),
        });
        let pos = Some(MediaPosition(Duration::from_secs((discord::now_secs() - p.start).max(0) as u64)));
        let _ = c.set_playback(if p.playing { MediaPlayback::Playing { progress: pos } } else { MediaPlayback::Paused { progress: pos } });
    });
}

impl App {
    fn mpris_event(self: &Rc<Self>, ev: MediaControlEvent) {
        log("mpris-cmd", json!({ "ev": format!("{ev:?}") }));
        let playing = self.st.borrow().playing;
        match ev {
            MediaControlEvent::Toggle => self.toggle(),
            MediaControlEvent::Play if !playing => self.toggle(),
            MediaControlEvent::Pause | MediaControlEvent::Stop if playing => self.toggle(),
            MediaControlEvent::Next => self.step(1),
            MediaControlEvent::Previous => self.prev(),
            MediaControlEvent::SetPosition(MediaPosition(t)) => {
                let d = self.st.borrow().dur;
                if d > 0.0 {
                    self.seek((t.as_secs_f64() / d).clamp(0.0, 1.0) as f32);
                }
            }
            MediaControlEvent::Raise => self.show_window(),
            MediaControlEvent::Quit => quit(),
            _ => {}
        }
    }
}
