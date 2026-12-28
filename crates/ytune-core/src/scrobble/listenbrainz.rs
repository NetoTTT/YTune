// ListenBrainz API: user token, validate-token and submit-listens.
use super::http::Http;
use super::Listen;
use serde_json::{json, Value};

pub const API: &str = "https://api.listenbrainz.org";

#[derive(Clone, Debug, PartialEq)]
pub enum LbError {
    Net(String),
    /// Token rejected (401) or invalid.
    Auth,
    /// Other 4xx: the payload itself is refused; retrying will not help.
    Rejected(u16, String),
}

impl LbError {
    pub fn retryable(&self) -> bool {
        matches!(self, LbError::Net(_))
    }
    pub fn text(&self) -> String {
        match self {
            LbError::Net(e) => e.clone(),
            LbError::Auth => "invalid token".into(),
            LbError::Rejected(c, m) => format!("{c}: {m}"),
        }
    }
}

fn auth(token: &str) -> [(&'static str, String); 1] {
    [("Authorization", format!("Token {token}"))]
}

fn status(code: u16, body: String) -> Result<String, LbError> {
    match code {
        200..=299 => Ok(body),
        401 => Err(LbError::Auth),
        429 | 500.. => Err(LbError::Net(format!("HTTP {code}"))),
        _ => Err(LbError::Rejected(code, body.chars().take(200).collect())),
    }
}

/// User name of the token.
pub fn validate(h: &dyn Http, token: &str) -> Result<String, LbError> {
    let (code, body) = h.get(&format!("{API}/1/validate-token"), &auth(token)).map_err(LbError::Net)?;
    let v: Value = serde_json::from_str(&status(code, body)?).unwrap_or(Value::Null);
    match (v["valid"].as_bool(), v["user_name"].as_str()) {
        (Some(true), Some(u)) => Ok(u.into()),
        _ => Err(LbError::Auth),
    }
}

/// A MusicBrainz id: a lower-case UUID (8-4-4-4-12 hex).
pub fn is_mbid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12]) && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()))
}

pub fn payload(l: &Listen, with_ts: bool) -> Value {
    let t = &l.track;
    let mut info = json!({
        "submission_client": "YTune",
        "submission_client_version": env!("CARGO_PKG_VERSION"),
    });
    // no id: one of the user's own files
    if !t.video_id.is_empty() {
        info["origin_url"] = json!(format!("https://music.youtube.com/watch?v={}", t.video_id));
        info["music_service"] = json!("music.youtube.com");
    }
    if is_mbid(&t.mbid) {
        info["recording_mbid"] = json!(t.mbid);
    }
    if t.duration > 0.0 {
        info["duration_ms"] = json!((t.duration * 1000.0).round() as i64);
    }
    let mut meta = json!({ "artist_name": t.artist, "track_name": t.title, "additional_info": info });
    if !t.album.is_empty() {
        meta["release_name"] = json!(t.album);
    }
    let mut p = json!({ "track_metadata": meta });
    if with_ts {
        p["listened_at"] = json!(l.started_at);
    }
    p
}

/// `kind`: "playing_now" (one listen, no timestamp), "single" (one) or "import" (many).
pub fn body(kind: &str, ls: &[Listen]) -> Value {
    let ts = kind != "playing_now";
    json!({ "listen_type": kind, "payload": ls.iter().map(|l| payload(l, ts)).collect::<Vec<_>>() })
}

pub fn submit(h: &dyn Http, token: &str, kind: &str, ls: &[Listen]) -> Result<(), LbError> {
    let (code, b) = h.post_json(&format!("{API}/1/submit-listens"), &auth(token), &body(kind, ls)).map_err(LbError::Net)?;
    status(code, b).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scrobble::Track;

    fn l(album: &str) -> Listen {
        Listen { track: Track { video_id: "xyz".into(), title: "T".into(), artist: "A".into(), album: album.into(), duration: 61.0, ..Default::default() }, started_at: 77 }
    }

    #[test]
    fn payload_shape() {
        let b = body("single", &[l("Alb")]);
        assert_eq!(b["listen_type"], "single");
        let p = &b["payload"][0];
        assert_eq!(p["listened_at"], 77);
        assert_eq!(p["track_metadata"]["release_name"], "Alb");
        assert_eq!(p["track_metadata"]["additional_info"]["duration_ms"], 61000);
        assert_eq!(p["track_metadata"]["additional_info"]["origin_url"], "https://music.youtube.com/watch?v=xyz");
        let n = body("playing_now", &[l("")]);
        assert!(n["payload"][0].get("listened_at").is_none());
        assert!(n["payload"][0]["track_metadata"].get("release_name").is_none());
        let mut file = l("");
        file.track.video_id.clear();
        let f = payload(&file, true);
        assert!(f["track_metadata"]["additional_info"].get("origin_url").is_none() && !f.to_string().contains("youtube"));
        assert!(f["track_metadata"]["additional_info"].get("recording_mbid").is_none());
        file.track.mbid = "8f3471b5-7e6a-48da-86a9-c1c07a0f47ae".into();
        assert_eq!(payload(&file, true)["track_metadata"]["additional_info"]["recording_mbid"], "8f3471b5-7e6a-48da-86a9-c1c07a0f47ae");
        file.track.mbid = "8F3471B5-7E6A-48DA-86A9-C1C07A0F47AE".into();
        assert!(payload(&file, true)["track_metadata"]["additional_info"].get("recording_mbid").is_none(), "only a valid id");
        assert!(is_mbid("8f3471b5-7e6a-48da-86a9-c1c07a0f47ae") && !is_mbid("") && !is_mbid("8f3471b5-7e6a-48da-86a9-c1c07a0f47a"));
    }

    #[test]
    fn status_mapping() {
        assert_eq!(status(401, String::new()), Err(LbError::Auth));
        assert!(status(503, String::new()).unwrap_err().retryable());
        assert!(!status(400, "bad".into()).unwrap_err().retryable());
    }
}
