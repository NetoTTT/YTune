// Pure listening-time state machine (no IO). Fed by the apps on every progress tick; decides when to
// send "now playing" and when a listen counts as a scrobble (> 30 s track, half or 4 min of real listening).
use super::{Listen, Track};
use std::time::Instant;

/// Seconds of real listening needed before a track is scrobbled; None = too short to scrobble.
pub fn threshold(dur: f64) -> Option<f64> {
    (dur > 30.0).then(|| (dur / 2.0).min(240.0))
}

#[derive(Clone, Debug, PartialEq)]
pub enum TrackerEv {
    NowPlaying(Track),
    Scrobble(Listen),
}

#[derive(Default)]
pub struct Tracker {
    cur: Option<Track>,
    started_at: i64,
    listened: f64,
    last_t: Option<f64>,
    last_wall: Option<Instant>,
    sent_now: bool,
    scrobbled: bool,
}

impl Tracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// New load of a track. Loading the same id again is a replay: it scrobbles again.
    pub fn start(&mut self, t: Track, now_unix: i64) {
        *self = Tracker { cur: Some(t), started_at: now_unix, ..Tracker::default() };
    }

    /// Forget the current track (playback stopped / queue cleared).
    pub fn stop(&mut self) {
        *self = Tracker::default();
    }

    pub fn listened(&self) -> f64 {
        self.listened
    }

    /// One time report: position `t`, duration `dur` (0 = unknown), playing and ad flags.
    /// Only time that advanced both on the wall clock and in the track while playing (no ad) counts:
    /// pauses add nothing, a seek (position jump) is not counted.
    pub fn tick(&mut self, t: f64, dur: f64, playing: bool, ad: bool, now: Instant) -> Vec<TrackerEv> {
        let mut out = Vec::new();
        let Some(cur) = self.cur.as_mut() else { return out };
        if dur > 0.0 && cur.duration <= 0.0 {
            cur.duration = dur;
        }
        if !playing || ad {
            self.last_t = None;
            self.last_wall = None;
            return out;
        }
        if let (Some(lt), Some(lw)) = (self.last_t, self.last_wall) {
            let dt_pos = t - lt;
            let dt_wall = now.saturating_duration_since(lw).as_secs_f64();
            if dt_pos >= 0.0 && dt_pos <= dt_wall + 1.5 {
                self.listened += dt_pos.min(dt_wall);
            }
        }
        self.last_t = Some(t);
        self.last_wall = Some(now);
        if !self.sent_now {
            self.sent_now = true;
            out.push(TrackerEv::NowPlaying(cur.clone()));
        }
        if !self.scrobbled && threshold(cur.duration).is_some_and(|th| self.listened >= th) {
            self.scrobbled = true;
            out.push(TrackerEv::Scrobble(Listen { track: cur.clone(), started_at: self.started_at }));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tr(dur: f64) -> Track {
        Track { video_id: "abc".into(), title: "T".into(), artist: "A".into(), album: String::new(), duration: dur, ..Default::default() }
    }

    /// Plays from `from` to `to` seconds in 1 s ticks starting at wall offset `w`; returns events.
    fn play(k: &mut Tracker, base: Instant, w: &mut f64, from: f64, to: f64, dur: f64, ad: bool) -> Vec<TrackerEv> {
        let mut ev = Vec::new();
        let mut t = from;
        while t <= to + 1e-9 {
            ev.extend(k.tick(t, dur, true, ad, base + Duration::from_secs_f64(*w)));
            t += 1.0;
            *w += 1.0;
        }
        ev
    }

    fn scrobbles(ev: &[TrackerEv]) -> usize {
        ev.iter().filter(|e| matches!(e, TrackerEv::Scrobble(_))).count()
    }

    #[test]
    fn thresholds() {
        assert_eq!(threshold(30.0), None);
        assert_eq!(threshold(60.0), Some(30.0));
        assert_eq!(threshold(1000.0), Some(240.0));
    }

    #[test]
    fn short_track_never_scrobbles() {
        let (mut k, b, mut w) = (Tracker::new(), Instant::now(), 0.0);
        k.start(tr(25.0), 100);
        let ev = play(&mut k, b, &mut w, 0.0, 25.0, 25.0, false);
        assert!(matches!(ev[0], TrackerEv::NowPlaying(_)));
        assert_eq!(scrobbles(&ev), 0);
    }

    #[test]
    fn half_and_four_minute_cap() {
        let (mut k, b, mut w) = (Tracker::new(), Instant::now(), 0.0);
        k.start(tr(100.0), 100);
        assert_eq!(scrobbles(&play(&mut k, b, &mut w, 0.0, 49.0, 100.0, false)), 0);
        let ev = play(&mut k, b, &mut w, 50.0, 60.0, 100.0, false);
        assert_eq!(scrobbles(&ev), 1);
        if let TrackerEv::Scrobble(l) = &ev[0] {
            assert_eq!(l.started_at, 100);
        }
        // only once
        assert_eq!(scrobbles(&play(&mut k, b, &mut w, 61.0, 100.0, 100.0, false)), 0);
        k.start(tr(0.0), 0); // duration learnt from ticks
        assert_eq!(scrobbles(&play(&mut k, b, &mut w, 0.0, 239.0, 1200.0, false)), 0);
        assert_eq!(scrobbles(&play(&mut k, b, &mut w, 240.0, 241.0, 1200.0, false)), 1);
    }

    #[test]
    fn pause_does_not_count() {
        let (mut k, b, mut w) = (Tracker::new(), Instant::now(), 0.0);
        k.start(tr(100.0), 0);
        play(&mut k, b, &mut w, 0.0, 20.0, 100.0, false);
        for _ in 0..100 {
            k.tick(20.0, 100.0, false, false, b + Duration::from_secs_f64(w));
            w += 1.0;
        }
        // stalled position while "playing" (buffering) also adds nothing
        for _ in 0..10 {
            k.tick(20.0, 100.0, true, false, b + Duration::from_secs_f64(w));
            w += 1.0;
        }
        assert!(k.listened() < 21.0);
        assert_eq!(scrobbles(&play(&mut k, b, &mut w, 21.0, 49.0, 100.0, false)), 0);
    }

    #[test]
    fn forward_seek_not_counted() {
        let (mut k, b, mut w) = (Tracker::new(), Instant::now(), 0.0);
        k.start(tr(100.0), 0);
        play(&mut k, b, &mut w, 0.0, 10.0, 100.0, false);
        let ev = play(&mut k, b, &mut w, 80.0, 100.0, 100.0, false);
        assert_eq!(scrobbles(&ev), 0);
        assert!(k.listened() < 31.0);
    }

    #[test]
    fn ads_never_count_or_announce() {
        let (mut k, b, mut w) = (Tracker::new(), Instant::now(), 0.0);
        k.start(tr(60.0), 0);
        let ev = play(&mut k, b, &mut w, 0.0, 59.0, 60.0, true);
        assert!(ev.is_empty());
        assert_eq!(k.listened(), 0.0);
        let ev = play(&mut k, b, &mut w, 0.0, 31.0, 60.0, false);
        assert!(matches!(ev[0], TrackerEv::NowPlaying(_)));
        assert_eq!(scrobbles(&ev), 1);
    }

    #[test]
    fn replay_scrobbles_again() {
        let (mut k, b, mut w) = (Tracker::new(), Instant::now(), 0.0);
        k.start(tr(60.0), 0);
        assert_eq!(scrobbles(&play(&mut k, b, &mut w, 0.0, 60.0, 60.0, false)), 1);
        k.start(tr(60.0), 60);
        assert_eq!(scrobbles(&play(&mut k, b, &mut w, 0.0, 60.0, 60.0, false)), 1);
    }
}
