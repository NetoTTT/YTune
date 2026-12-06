// The service's playback session: the app State run headless (queue, radio, continuation, ads, likes,
// volume, presence), driven by IPC commands instead of keys. Same rules as the in-process player.
use super::proto;
use crate::app::{Effect, State};
use serde_json::Value;

pub struct Outcome {
    pub result: Result<Value, String>,
    pub fx: Vec<Effect>,
    pub quit: bool,
}

fn idx(a: &Value, k: &str) -> Result<usize, String> {
    a[k].as_u64().map(|v| v as usize).ok_or_else(|| format!("missing '{k}'"))
}

fn song_arg(a: &Value, k: &str) -> Result<Value, String> {
    let x = a[k].clone();
    if x["videoId"].is_string() || x["playlistId"].is_string() || x["browseId"].is_string() {
        Ok(x)
    } else {
        Err(format!("missing '{k}'"))
    }
}

/// `t` (absolute seconds) or `rel` (+/- seconds).
fn target(a: &Value, now: f64, k: &str) -> Result<f64, String> {
    if let Some(v) = a[k].as_f64() {
        Ok(v)
    } else if let Some(d) = a["rel"].as_f64() {
        Ok(now + d)
    } else {
        Err(format!("missing '{k}'"))
    }
}

/// Runs one command. `cookies` answers get_cookies (kept in memory only, never logged).
pub fn handle(st: &mut State, cmd: &str, a: &Value, cookies: &dyn Fn() -> Value) -> Outcome {
    let mut quit = false;
    let fx: Result<Vec<Effect>, String> = (|| {
        Ok(match cmd {
            "status" | "hello" | "queue" | "get_cookies" => vec![],
            "next" => st.go(1, false),
            "back" => st.go(-1, false),
            "prev" => st.prev(),
            "toggle" => st.toggle(),
            "play" => st.set_playing(true),
            "pause" => st.set_playing(false),
            "stop" => {
                let mut fx = st.set_playing(false);
                fx.extend(st.seek_to(0.0));
                fx
            }
            "seek" => {
                if st.now.want.is_empty() {
                    return Err("nothing is playing".into());
                }
                let t = target(a, st.now.pos(), "t")?;
                st.seek_to(t)
            }
            "vol" => {
                let v = target(a, st.now.volume as f64, "v")?;
                st.set_volume(v.round() as i32)
            }
            "mute" => match a["on"].as_bool() {
                Some(on) => st.set_mute(on),
                None => st.mute(),
            },
            "like" => st.rate("like"),
            "unlike" => st.rate("removelike"),
            "dislike" => st.rate("dislike"),
            "rate" => st.rate(a["action"].as_str().unwrap_or("like")),
            "skip_ad" => st.skip_ad(),
            "shuffle" => st.shuffle(),
            "repeat" => st.repeat(a["r"].as_u64().map(|r| r as u8)),
            "radio" => st.start_radio(song_arg(a, "song")?),
            "play_list" => st.play_list(song_arg(a, "x")?),
            "play_tracks" => {
                let tracks = a["tracks"].as_array().cloned().ok_or("missing 'tracks'")?;
                st.play_tracks(tracks, a["i"].as_u64().unwrap_or(0) as usize, a["shuffled"] == true)
            }
            "play_index" => st.play_index(idx(a, "i")?),
            "play_query" => {
                let q = a["q"].as_str().unwrap_or("").trim().to_string();
                if q.is_empty() {
                    return Err("missing 'q'".into());
                }
                st.play_query(q)
            }
            "queue_add" => st.enqueue(song_arg(a, "x")?, false),
            "queue_next" => st.enqueue(song_arg(a, "x")?, true),
            "queue_remove" => st.queue_remove(idx(a, "i")?),
            "queue_move" => st.queue_move(idx(a, "from")?, idx(a, "to")?),
            "queue_clear" => st.queue_clear(),
            "login" => st.login(),
            "logout" => st.logout(),
            "reload" => st.reload(),
            "reload_config" => reload_config(st),
            // the UI picked the badge colour from the cover it shows (the service has no covers)
            "badge" => st.set_badge_hue_for(a["url"].as_str().unwrap_or(""), a["hue"].as_u64().unwrap_or(0) as usize),
            "shutdown" => {
                quit = true;
                vec![]
            }
            o => return Err(format!("unknown command '{o}'")),
        })
    })();
    match fx {
        Ok(fx) => {
            let data = match cmd {
                "hello" => proto::hello(),
                "queue" => proto::queue_part(st),
                "get_cookies" => cookies(),
                _ => proto::snapshot(st),
            };
            Outcome { result: Ok(data), fx, quit }
        }
        Err(e) => Outcome { result: Err(e), fx: vec![], quit },
    }
}

/// The client saved tui.toml: take the settings the service acts on.
fn reload_config(st: &mut State) -> Vec<Effect> {
    let (c, _) = crate::config::load();
    st.cfg.auto_skip_ads = c.auto_skip_ads;
    st.cfg.prefer_video = c.prefer_video;
    st.queue.prefer_video = c.prefer_video;
    st.cfg.discord_badge = c.discord_badge;
    let discord_changed = st.cfg.discord_presence != c.discord_presence || st.cfg.discord_bar != c.discord_bar;
    st.cfg.discord_presence = c.discord_presence;
    st.cfg.discord_bar = c.discord_bar.clone();
    if st.cfg.language != c.language {
        ytune_core::i18n::set(ytune_core::i18n::resolve(&c.language));
        st.cfg.language = c.language;
    }
    st.now.presence = None;
    let mut fx = vec![];
    if discord_changed {
        fx.push(Effect::DiscordConfig(c.discord_presence, c.discord_bar));
    }
    fx.extend(st.presence_fx(None));
    fx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Msg, PlayerState};
    use crate::player::PCmd;
    use serde_json::json;

    fn song(id: &str) -> Value {
        json!({ "kind": "song", "videoId": id, "title": format!("Song {id}"), "artist": "Artist", "duration": "3:00" })
    }

    fn service_state() -> State {
        let (mut st, _) = State::new(crate::config::Config::default(), None);
        st.headless = true;
        st.player = PlayerState::Ready;
        st
    }

    fn run(st: &mut State, cmd: &str, a: Value) -> Outcome {
        handle(st, cmd, &a, &|| json!({}))
    }

    fn loads(fx: &[Effect]) -> Vec<String> {
        fx.iter().filter_map(|e| if let Effect::Player(PCmd::Load(id)) = e { Some(id.clone()) } else { None }).collect()
    }

    #[test]
    fn play_next_prev_and_queue_edits() {
        let mut st = service_state();
        let o = run(&mut st, "play_tracks", json!({ "tracks": [song("a0000000000"), song("a1111111111"), song("a2222222222")], "i": 0 }));
        assert_eq!(loads(&o.fx), ["a0000000000"]);
        // no covers, lyrics or home in the service
        assert!(!o.fx.iter().any(|e| matches!(e, Effect::Cover(_) | Effect::CoverHi(_) | Effect::Fetch(crate::app::Req::Lyrics { .. }))));
        assert_eq!(o.result.unwrap()["now"]["want"], "a0000000000");
        assert_eq!(loads(&run(&mut st, "next", json!({})).fx), ["a1111111111"]);
        assert_eq!(loads(&run(&mut st, "back", json!({})).fx), ["a0000000000"]);
        run(&mut st, "queue_move", json!({ "from": 2, "to": 1 }));
        assert_eq!(st.queue.items[1]["videoId"], "a2222222222");
        run(&mut st, "queue_add", json!({ "x": song("a3333333333") }));
        assert_eq!(st.queue.items.len(), 4);
        assert!(run(&mut st, "queue_remove", json!({ "i": 0 })).fx.is_empty(), "playing track stays");
        run(&mut st, "queue_remove", json!({ "i": 3 }));
        assert_eq!(st.queue.items.len(), 3);
        let q = run(&mut st, "queue", json!({})).result.unwrap();
        assert_eq!(q["items"].as_array().unwrap().len(), 3);
        assert!(run(&mut st, "nonsense", json!({})).result.is_err());
        assert!(run(&mut st, "shutdown", json!({})).quit);
    }

    #[test]
    fn seek_volume_toggle() {
        let mut st = service_state();
        assert!(run(&mut st, "seek", json!({ "t": 10 })).result.is_err());
        run(&mut st, "play_tracks", json!({ "tracks": [song("a0000000000")] }));
        st.update(Msg::Player(json!({ "ev": "yt-time", "p": { "t": 20.0, "d": 180.0, "s": 1, "ad": false, "id": "a0000000000" } })));
        let o = run(&mut st, "seek", json!({ "rel": 15 }));
        assert!(o.fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Cmd(c)) if c.contains("op:'seek'"))));
        assert!((st.now.t - 35.0).abs() < 1.0);
        run(&mut st, "vol", json!({ "v": 30 }));
        assert_eq!(st.now.volume, 30);
        run(&mut st, "vol", json!({ "rel": -50 }));
        assert_eq!(st.now.volume, 0);
        assert!(st.now.playing);
        let o = run(&mut st, "pause", json!({}));
        assert!(o.fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Cmd(c)) if c.contains("pauseVideo"))));
        assert!(run(&mut st, "pause", json!({})).fx.is_empty(), "already paused");
    }

    #[test]
    fn like_needs_login_and_dislike_skips() {
        let mut st = service_state();
        run(&mut st, "play_tracks", json!({ "tracks": [song("a0000000000"), song("a1111111111")] }));
        assert!(run(&mut st, "like", json!({})).fx.is_empty());
        assert!(st.toast.is_some());
        st.logged = true;
        let o = run(&mut st, "like", json!({}));
        assert!(o.fx.iter().any(|e| matches!(e, Effect::Fetch(crate::app::Req::Rate { action, .. }) if action == "like")));
        assert_eq!(st.now.rating, "like");
        let o = run(&mut st, "dislike", json!({}));
        assert_eq!(loads(&o.fx), ["a1111111111"]);
    }

    #[test]
    fn ad_skip_only_when_youtube_offers_it() {
        let mut st = service_state();
        run(&mut st, "play_tracks", json!({ "tracks": [song("a0000000000")] }));
        let skips = |fx: &[Effect]| fx.iter().filter(|e| matches!(e, Effect::Player(PCmd::SkipAd))).count();
        st.update(Msg::Player(json!({ "ev": "yt-ad", "p": { "ad": true, "skip": false } })));
        assert_eq!(skips(&run(&mut st, "skip_ad", json!({})).fx), 0);
        // auto skip on: still nothing until Skip is offered
        st.cfg.auto_skip_ads = true;
        assert_eq!(skips(&st.update(Msg::Player(json!({ "ev": "yt-ad", "p": { "ad": true, "skip": false } })))), 0);
        assert_eq!(skips(&st.update(Msg::Player(json!({ "ev": "yt-ad", "p": { "ad": true, "skip": true } })))), 1);
        st.cfg.auto_skip_ads = false;
        assert_eq!(skips(&run(&mut st, "skip_ad", json!({})).fx), 1);
        st.update(Msg::Player(json!({ "ev": "yt-ad", "p": { "ad": false } })));
        assert_eq!(skips(&run(&mut st, "skip_ad", json!({})).fx), 0);
    }

    #[test]
    fn track_end_plays_next() {
        let mut st = service_state();
        run(&mut st, "play_tracks", json!({ "tracks": [song("a0000000000"), song("a1111111111")] }));
        st.now.started = None;
        let fx = st.update(Msg::Player(json!({ "ev": "yt-state", "p": { "s": 0, "id": "a0000000000" } })));
        assert_eq!(loads(&fx), ["a1111111111"]);
    }
}
