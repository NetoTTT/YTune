// "Listen together": the front-end neutral math every client of the relay shares (the service today,
// a mobile front end that embeds the player later). Clock offset to the relay, the host position a
// guest estimates, and what a guest does to follow the host. No network and no player here.
use std::time::{SystemTime, UNIX_EPOCH};

/// A guest seeks when its position is further than this from the host's (seconds).
pub const DRIFT_SECS: f64 = 2.0;

/// The default relay (a Cloudflare Worker; spec in relay/PROTOCOL.md).
pub const DEFAULT_RELAY: &str = "https://ytune-relay.foque222.workers.dev";

/// This machine's clock in ms since the epoch.
pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// The offset to add to the local clock to get the relay's, from one `sync` round trip: the request
/// left at `at` (local ms), the relay stamped `relay_now`, the answer came back at `recv` (local ms).
/// The relay stamped it about half the round trip before the answer arrived.
pub fn clock_offset(at: i64, relay_now: i64, recv: i64) -> i64 {
    let rtt = (recv - at).max(0);
    relay_now + rtt / 2 - recv
}

/// The host's last `state` as a guest keeps it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostState {
    pub vid: String,
    /// seconds, when the host sent it
    pub pos: f64,
    pub playing: bool,
    /// relay ms when the relay received it
    pub rt: i64,
    pub title: String,
    pub artist: String,
    pub thumb: String,
    pub dur: f64,
}

impl HostState {
    /// From a relay `state` message; None without a video id.
    pub fn from_msg(m: &serde_json::Value) -> Option<HostState> {
        let vid = m["vid"].as_str().filter(|v| !v.is_empty())?.to_string();
        let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
        Some(HostState {
            vid,
            pos: m["pos"].as_f64().unwrap_or(0.0).max(0.0),
            playing: m["playing"] == true,
            rt: m["rt"].as_i64().unwrap_or(0),
            title: s("title"),
            artist: s("artist"),
            thumb: s("thumb"),
            dur: m["dur"].as_f64().unwrap_or(0.0),
        })
    }

    /// Where the host is now: `pos` plus the time since the relay got it while playing, never past
    /// the end. `relay_now`: the local clock plus the measured offset.
    pub fn estimate(&self, relay_now: i64) -> f64 {
        let mut t = self.pos;
        if self.playing {
            t += (relay_now - self.rt).max(0) as f64 / 1000.0;
        }
        if self.dur > 0.0 {
            t = t.min(self.dur);
        }
        t
    }
}

/// What the guest's own player is doing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mine {
    pub want: String,
    pub t: f64,
    pub playing: bool,
    /// an ad is playing: never skipped, the guest catches up once it ends
    pub ad: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Follow {
    Stay,
    /// load the host's track at this position
    Load(String, f64),
    Seek(f64),
    Play,
    Pause,
}

/// The one step a guest takes to follow the host (`est`: the host position now).
pub fn follow(me: &Mine, host: &HostState, est: f64) -> Follow {
    if me.ad {
        // the ad plays out (never skipped); it only needs to run while the host plays
        return if host.playing && !me.playing { Follow::Play } else { Follow::Stay };
    }
    if me.want != host.vid {
        return Follow::Load(host.vid.clone(), est);
    }
    if host.playing != me.playing {
        return if host.playing { Follow::Play } else { Follow::Pause };
    }
    if (me.t - est).abs() > DRIFT_SECS {
        return Follow::Seek(est);
    }
    Follow::Stay
}

/// A room code as the relay makes them: 6 of `A-Z` and `2-9` without `0/O/1/I` (typed codes are
/// upper-cased first).
pub fn valid_code(c: &str) -> bool {
    c.len() == 6 && c.chars().all(|ch| (ch.is_ascii_uppercase() && ch != 'O' && ch != 'I') || ('2'..='9').contains(&ch))
}

/// A cover URL the relay accepts in `thumb` (https on YouTube's image hosts); else empty.
pub fn relay_thumb(url: &str) -> String {
    let ok = url.strip_prefix("https://").and_then(|r| r.split('/').next()).is_some_and(|h| {
        let h = h.to_ascii_lowercase();
        ["ytimg.com", "googleusercontent.com", "ggpht.com"].iter().any(|d| h == *d || h.ends_with(&format!(".{d}")))
    });
    if ok { url.to_string() } else { String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn offset_takes_half_the_round_trip() {
        // sent at 1000, relay at 5050 (its clock is 4000 ahead), back at 1100
        assert_eq!(clock_offset(1000, 5050, 1100), 4000);
        assert_eq!(clock_offset(1000, 900, 1000), -100);
    }

    #[test]
    fn estimate_and_follow() {
        let h = HostState::from_msg(&json!({ "vid": "a0000000000", "pos": 10.0, "playing": true, "rt": 50_000, "dur": 180 })).unwrap();
        assert_eq!(h.estimate(53_000), 13.0);
        assert_eq!(h.estimate(49_000), 10.0, "never before it was sent");
        assert_eq!(h.estimate(500_000), 180.0, "never past the end");
        let paused = HostState { playing: false, ..h.clone() };
        assert_eq!(paused.estimate(90_000), 10.0);
        let mut me = Mine { want: "b0000000000".into(), t: 0.0, playing: true, ad: false };
        assert_eq!(follow(&me, &h, 13.0), Follow::Load("a0000000000".into(), 13.0));
        me.want = h.vid.clone();
        me.t = 12.0;
        assert_eq!(follow(&me, &h, 13.0), Follow::Stay, "1 s off is fine");
        me.t = 9.0;
        assert_eq!(follow(&me, &h, 13.0), Follow::Seek(13.0));
        me.ad = true;
        assert_eq!(follow(&me, &h, 13.0), Follow::Stay, "never during an ad");
        me.playing = false;
        assert_eq!(follow(&me, &h, 13.0), Follow::Play, "a paused ad runs again once the host plays");
        me.playing = true;
        me.ad = false;
        assert_eq!(follow(&me, &paused, 10.0), Follow::Pause);
        me.playing = false;
        me.t = 10.0;
        assert_eq!(follow(&me, &paused, 10.0), Follow::Stay);
        assert_eq!(follow(&me, &h, 13.0), Follow::Play);
        assert!(HostState::from_msg(&json!({ "vid": "" })).is_none());
    }

    #[test]
    fn codes_and_thumbs() {
        assert!(valid_code("AB23XY"));
        assert!(!valid_code("AB01XY") && !valid_code("ABC") && !valid_code("abcdef"));
        assert_eq!(relay_thumb("https://i.ytimg.com/vi/x/hq.jpg"), "https://i.ytimg.com/vi/x/hq.jpg");
        assert_eq!(relay_thumb("https://lh3.googleusercontent.com/a"), "https://lh3.googleusercontent.com/a");
        assert_eq!(relay_thumb("http://i.ytimg.com/x"), "");
        assert_eq!(relay_thumb("https://evil.com/ytimg.com"), "");
    }
}
