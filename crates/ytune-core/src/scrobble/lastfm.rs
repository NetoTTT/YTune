// Last.fm API 2.0: signed calls, desktop auth, now playing and batch scrobbles.
use super::http::Http;
use super::{Listen, Track, LASTFM_KEY, LASTFM_SECRET};
use md5::{Digest, Md5};
use serde_json::Value;

const API: &str = "https://ws.audioscrobbler.com/2.0/";

#[derive(Clone, Debug, PartialEq)]
pub enum LfmError {
    Net(String),
    Api(u32, String),
}

impl LfmError {
    /// Worth retrying later (network, service offline / temporarily unavailable, rate limit, 5xx).
    pub fn retryable(&self) -> bool {
        matches!(self, LfmError::Net(_) | LfmError::Api(11 | 16 | 29, _))
    }
    pub fn text(&self) -> String {
        match self {
            LfmError::Net(e) => e.clone(),
            LfmError::Api(c, m) => format!("{c}: {m}"),
        }
    }
}

/// api_sig: params sorted by key, concatenated key+value, plus the secret, md5 hex.
/// "format" and "callback" are not signed.
pub fn sign(params: &[(&str, &str)], secret: &str) -> String {
    let mut p: Vec<_> = params.iter().filter(|(k, _)| *k != "format" && *k != "callback").collect();
    p.sort_by(|a, b| a.0.cmp(b.0));
    let mut s = String::new();
    for (k, v) in p {
        s.push_str(k);
        s.push_str(v);
    }
    s.push_str(secret);
    hex::encode(Md5::digest(s.as_bytes()))
}

/// Full signed form for `method` (adds method, api_key, sk, api_sig, format=json).
pub fn form(method: &str, mut params: Vec<(String, String)>, sk: Option<&str>, key: &str, secret: &str) -> Vec<(String, String)> {
    params.push(("method".into(), method.into()));
    params.push(("api_key".into(), key.into()));
    if let Some(sk) = sk {
        params.push(("sk".into(), sk.into()));
    }
    let refs: Vec<(&str, &str)> = params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let sig = sign(&refs, secret);
    params.push(("api_sig".into(), sig));
    params.push(("format".into(), "json".into()));
    params
}

pub fn call(h: &dyn Http, method: &str, params: Vec<(String, String)>, sk: Option<&str>) -> Result<Value, LfmError> {
    let f = form(method, params, sk, LASTFM_KEY, LASTFM_SECRET);
    let (code, body) = h.post_form(API, &f).map_err(LfmError::Net)?;
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if let Some(e) = v.get("error").and_then(Value::as_u64) {
        let msg = v.get("message").and_then(Value::as_str).unwrap_or("").to_string();
        return Err(LfmError::Api(e as u32, msg));
    }
    if code >= 500 || v.is_null() {
        return Err(LfmError::Net(format!("HTTP {code}")));
    }
    if code >= 400 {
        return Err(LfmError::Api(code as u32, String::new()));
    }
    Ok(v)
}

pub fn get_token(h: &dyn Http) -> Result<String, LfmError> {
    let v = call(h, "auth.getToken", vec![], None)?;
    v.get("token").and_then(Value::as_str).map(String::from).ok_or_else(|| LfmError::Api(0, "no token".into()))
}

pub fn auth_url(token: &str) -> String {
    format!("https://www.last.fm/api/auth/?api_key={LASTFM_KEY}&token={token}")
}

/// (session key, user name). Error 14 = the user has not authorised the token yet.
pub fn get_session(h: &dyn Http, token: &str) -> Result<(String, String), LfmError> {
    let v = call(h, "auth.getSession", vec![("token".into(), token.into())], None)?;
    let s = &v["session"];
    match (s["key"].as_str(), s["name"].as_str()) {
        (Some(k), Some(n)) => Ok((k.into(), n.into())),
        _ => Err(LfmError::Api(0, "no session".into())),
    }
}

fn track_params(t: &Track, idx: Option<usize>) -> Vec<(String, String)> {
    let k = |n: &str| match idx {
        Some(i) => format!("{n}[{i}]"),
        None => n.to_string(),
    };
    let mut p = vec![(k("artist"), t.artist.clone()), (k("track"), t.title.clone())];
    if !t.album.is_empty() {
        p.push((k("album"), t.album.clone()));
    }
    if t.duration > 0.0 {
        p.push((k("duration"), (t.duration.round() as i64).to_string()));
    }
    p
}

pub fn now_playing_params(t: &Track) -> Vec<(String, String)> {
    track_params(t, None)
}

pub fn scrobble_params(ls: &[Listen]) -> Vec<(String, String)> {
    let mut p = Vec::new();
    for (i, l) in ls.iter().enumerate() {
        p.extend(track_params(&l.track, Some(i)));
        p.push((format!("timestamp[{i}]"), l.started_at.to_string()));
    }
    p
}

pub fn now_playing(h: &dyn Http, sk: &str, t: &Track) -> Result<(), LfmError> {
    call(h, "track.updateNowPlaying", now_playing_params(t), Some(sk)).map(|_| ())
}

/// Up to 50 listens per call.
pub fn scrobble(h: &dyn Http, sk: &str, ls: &[Listen]) -> Result<(), LfmError> {
    call(h, "track.scrobble", scrobble_params(ls), Some(sk)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_matches_docs_scheme() {
        // md5("api_keyxxxxxxxxmethodauth.getSessiontokenyyyyyy" + "ilovecher"), params unsorted on purpose.
        let s = sign(&[("token", "yyyyyy"), ("method", "auth.getSession"), ("format", "json"), ("api_key", "xxxxxxxx")], "ilovecher");
        assert_eq!(s, "1333ebf6f7dec747486b6ce965cca66b");
    }

    #[test]
    fn signed_form_and_batch() {
        let f = form("track.scrobble", vec![("artist[0]".into(), "A".into())], Some("SK"), "K", "S");
        let get = |k: &str| f.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
        assert_eq!(get("sk").as_deref(), Some("SK"));
        assert_eq!(get("format").as_deref(), Some("json"));
        let expect = sign(&[("artist[0]", "A"), ("method", "track.scrobble"), ("api_key", "K"), ("sk", "SK")], "S");
        assert_eq!(get("api_sig"), Some(expect));
        let t = Track { video_id: "v".into(), title: "T".into(), artist: "A".into(), album: String::new(), duration: 200.4 };
        let p = scrobble_params(&[Listen { track: t.clone(), started_at: 5 }, Listen { track: t, started_at: 9 }]);
        assert!(p.contains(&("timestamp[1]".into(), "9".into())));
        assert!(p.contains(&("duration[0]".into(), "200".into())));
        assert!(!p.iter().any(|(k, _)| k.starts_with("album")));
    }

    #[test]
    fn retryable_codes() {
        assert!(LfmError::Net("x".into()).retryable());
        assert!(LfmError::Api(16, String::new()).retryable());
        assert!(!LfmError::Api(9, String::new()).retryable());
    }
}
