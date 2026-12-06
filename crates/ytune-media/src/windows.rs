// SMTC (System Media Transport Controls): media keys and the volume flyout's media panel. No window
// needed: a MediaPlayer that never plays lends us its controls (its own command manager is off, so
// the buttons only reach us). Button events arrive on WinRT threadpool threads.
use crate::{Config, MediaCmd, MediaInfo};
use std::sync::Arc;
use std::time::Duration;
use windows::core::{Ref, HSTRING};
use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::Playback::MediaPlayer;
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs, SystemMediaTransportControls, SystemMediaTransportControlsButton,
    SystemMediaTransportControlsButtonPressedEventArgs, SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::RandomAccessStreamReference;

pub struct Controls {
    _player: MediaPlayer,
    smtc: SystemMediaTransportControls,
    cover: String,
}

fn ts(secs: f64) -> TimeSpan {
    TimeSpan { Duration: (secs.max(0.0) * 10_000_000.0) as i64 }
}

impl Controls {
    pub fn start(_cfg: Config, on_cmd: Box<dyn Fn(MediaCmd) + Send + Sync>) -> Result<Controls, String> {
        let e = |e: windows::core::Error| format!("smtc: {e}");
        // already initialised (either way) is fine: WinRT only needs some apartment on this thread
        unsafe {
            let _ = windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED);
        }
        let player = MediaPlayer::new().map_err(e)?;
        player.CommandManager().and_then(|m| m.SetIsEnabled(false)).map_err(e)?;
        let smtc = player.SystemMediaTransportControls().map_err(e)?;
        smtc.SetIsEnabled(true).map_err(e)?;
        smtc.SetIsPlayEnabled(true).map_err(e)?;
        smtc.SetIsPauseEnabled(true).map_err(e)?;
        smtc.SetIsStopEnabled(true).map_err(e)?;
        smtc.SetIsNextEnabled(true).map_err(e)?;
        smtc.SetIsPreviousEnabled(true).map_err(e)?;
        let on_cmd: Arc<dyn Fn(MediaCmd) + Send + Sync> = Arc::from(on_cmd);
        let f = on_cmd.clone();
        smtc.ButtonPressed(&TypedEventHandler::new(move |_: Ref<SystemMediaTransportControls>, a: Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
            let cmd = match a.ok()?.Button()? {
                SystemMediaTransportControlsButton::Play => MediaCmd::Play,
                SystemMediaTransportControlsButton::Pause => MediaCmd::Pause,
                SystemMediaTransportControlsButton::Stop => MediaCmd::Stop,
                SystemMediaTransportControlsButton::Next => MediaCmd::Next,
                SystemMediaTransportControlsButton::Previous => MediaCmd::Prev,
                _ => return Ok(()),
            };
            f(cmd);
            Ok(())
        }))
        .map_err(e)?;
        let f = on_cmd;
        smtc.PlaybackPositionChangeRequested(&TypedEventHandler::new(move |_: Ref<SystemMediaTransportControls>, a: Ref<PlaybackPositionChangeRequestedEventArgs>| {
            let t = a.ok()?.RequestedPlaybackPosition()?.Duration.max(0) as u64;
            f(MediaCmd::SetPosition(Duration::from_nanos(t * 100)));
            Ok(())
        }))
        .map_err(e)?;
        smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed).map_err(e)?;
        Ok(Controls { _player: player, smtc, cover: String::new() })
    }

    fn push(&mut self, m: &MediaInfo) -> windows::core::Result<()> {
        let du = self.smtc.DisplayUpdater()?;
        du.SetType(MediaPlaybackType::Music)?;
        let mp = du.MusicProperties()?;
        mp.SetTitle(&HSTRING::from(m.title.as_str()))?;
        mp.SetArtist(&HSTRING::from(m.artist.as_str()))?;
        mp.SetAlbumTitle(&HSTRING::from(m.album.as_deref().unwrap_or("")))?;
        if m.cover_url != self.cover {
            if m.cover_url.is_empty() {
                du.SetThumbnail(None)?;
            } else {
                let uri = Uri::CreateUri(&HSTRING::from(m.cover_url.as_str()))?;
                du.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&uri)?)?;
            }
            self.cover = m.cover_url.clone();
        }
        du.Update()?;
        self.smtc.SetPlaybackStatus(if m.playing { MediaPlaybackStatus::Playing } else { MediaPlaybackStatus::Paused })?;
        let tl = SystemMediaTransportControlsTimelineProperties::new()?;
        let end = m.duration.max(0.0);
        tl.SetStartTime(ts(0.0))?;
        tl.SetMinSeekTime(ts(0.0))?;
        tl.SetEndTime(ts(end))?;
        tl.SetMaxSeekTime(ts(end))?;
        tl.SetPosition(ts(if end > 0.0 { m.position.min(end) } else { m.position }))?;
        self.smtc.UpdateTimelineProperties(&tl)
    }

    pub fn update(&mut self, m: &MediaInfo) {
        let _ = self.push(m);
    }

    pub fn clear(&mut self) {
        if let Ok(du) = self.smtc.DisplayUpdater() {
            let _ = du.ClearAll();
            let _ = du.Update();
        }
        self.cover.clear();
        let _ = self.smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Registers with the real SMTC (no window, no audio) and pushes a track.
    #[test]
    fn smtc_registers_headless() {
        let mut c = Controls::start(Config { dbus_name: "ytune_test", display_name: "YTune test" }, Box::new(|_| {})).expect("smtc");
        let m = MediaInfo { track_id: "x".into(), title: "Title".into(), artist: "Artist".into(), duration: 100.0, playing: true, position: 5.0, ..Default::default() };
        c.push(&m).expect("push");
        assert_eq!(c.smtc.PlaybackStatus().unwrap(), MediaPlaybackStatus::Playing);
        assert_eq!(c.smtc.DisplayUpdater().unwrap().MusicProperties().unwrap().Title().unwrap(), "Title");
        c.clear();
    }
}
