// Lyrics fallback: LRCLIB (https://lrclib.net, free public API, no key) for tracks YouTube Music has
// no lyrics for. Answers use the same shape as Api::lyrics ({synced, lines:[{t, ms}], source}) plus
// "provider": "lrclib", or {instrumental: true, provider: "lrclib"}; Null when nothing was found.
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

const BASE: &str = "https://lrclib.net/api";
const UA: &str = concat!("YTune/", env!("CARGO_PKG_VERSION"), " (https://github.com/NetoTTT/YTune)");
/// Duration tolerance when picking a search result (seconds).
const TOLERANCE: f64 = 3.0;

/// What is searched for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub title: String,
    /// Primary artist.
    pub artist: String,
    /// "" = unknown.
    pub album: String,
    /// Seconds; 0 = unknown.
    pub duration: f64,
}

impl Query {
    pub fn from_track(t: &crate::scrobble::Track) -> Self {
        Query { title: clean_title(&t.title), artist: t.artist.trim().to_string(), album: t.album.trim().to_string(), duration: t.duration }
    }
}

/// Title without video tags: "(Official Video)", "[MV]", "(feat. X)", "ft. X", "- Lyrics"...
pub fn clean_title(s: &str) -> String {
    let mut t = String::new();
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '(' | '[' | '【' => depth += 1,
            ')' | ']' | '】' => depth = (depth - 1).max(0),
            _ if depth == 0 => t.push(c),
            _ => {}
        }
    }
    // "feat. X" / "ft. X" outside brackets: drop it and everything after.
    let low = t.to_lowercase();
    for w in [" feat. ", " feat ", " ft. ", " ft ", " featuring "] {
        if let Some(i) = low.find(w) {
            t.truncate(i);
            break;
        }
    }
    let low = t.to_lowercase();
    for w in [" - official music video", " - official video", " - official audio", " - lyric video", " - lyrics", " | official video"] {
        if let Some(i) = low.find(w) {
            t.truncate(i);
            break;
        }
    }
    let out = t.split_whitespace().collect::<Vec<_>>().join(" ");
    let out = out.trim_matches(|c: char| c == '-' || c == '|' || c.is_whitespace()).to_string();
    if out.is_empty() {
        s.trim().to_string()
    } else {
        out
    }
}

/// LRC text -> [{t, ms}] sorted by time. Metadata tags ([ar:], [ti:], [offset:]...) are skipped,
/// a line with several timestamps is repeated at each, empty lyric lines stay (as gaps).
pub fn parse_lrc(s: &str) -> Vec<Value> {
    let mut out: Vec<(u64, String)> = Vec::new();
    for line in s.lines() {
        let mut rest = line.trim();
        let mut times = Vec::new();
        while let Some(r) = rest.strip_prefix('[') {
            let Some(end) = r.find(']') else { break };
            match parse_stamp(&r[..end]) {
                Some(ms) => times.push(ms),
                None => break,
            }
            rest = &r[end + 1..];
        }
        if times.is_empty() {
            continue;
        }
        let text = rest.trim().to_string();
        for ms in times {
            out.push((ms, text.clone()));
        }
    }
    out.sort_by_key(|(ms, _)| *ms);
    out.into_iter().map(|(ms, t)| json!({ "t": t, "ms": ms })).collect()
}

/// "mm:ss", "mm:ss.xx" or "mm:ss.xxx" -> ms.
fn parse_stamp(s: &str) -> Option<u64> {
    let (m, rest) = s.split_once(':')?;
    let m: u64 = m.trim().parse().ok()?;
    let (sec, frac) = match rest.split_once(['.', ':']) {
        Some((a, b)) => (a, b),
        None => (rest, ""),
    };
    let sec: u64 = sec.trim().parse().ok()?;
    if sec >= 60 || !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let frac_ms = match frac.len() {
        0 => 0,
        1 => frac.parse::<u64>().ok()? * 100,
        2 => frac.parse::<u64>().ok()? * 10,
        _ => frac[..3].parse::<u64>().ok()?,
    };
    Some(m * 60_000 + sec * 1000 + frac_ms)
}

fn has_lyrics(r: &Value) -> bool {
    ["syncedLyrics", "plainLyrics"].iter().any(|k| r[*k].as_str().is_some_and(|s| !s.trim().is_empty()))
}

/// Best /api/search result: one within ±3 s of the duration (with lyrics, or instrumental), else the
/// first with lyrics.
pub fn pick(results: &[Value], duration: f64) -> Option<&Value> {
    let usable = |r: &&Value| has_lyrics(r) || r["instrumental"] == true;
    if duration > 0.0 {
        if let Some(r) = results.iter().filter(usable).find(|r| r["duration"].as_f64().is_some_and(|d| (d - duration).abs() <= TOLERANCE)) {
            return Some(r);
        }
    }
    results.iter().find(|r| has_lyrics(r))
}

/// One LRCLIB record -> lyrics value (synced preferred), {instrumental} or Null.
pub fn to_lyrics(r: &Value) -> Value {
    if r["instrumental"] == true {
        return json!({ "instrumental": true, "provider": "lrclib" });
    }
    if let Some(s) = r["syncedLyrics"].as_str() {
        let lines = parse_lrc(s);
        if lines.iter().any(|l| !l["t"].as_str().unwrap_or("").is_empty()) {
            return json!({ "synced": true, "lines": lines, "source": "LRCLIB", "provider": "lrclib" });
        }
    }
    if let Some(p) = r["plainLyrics"].as_str().filter(|p| !p.trim().is_empty()) {
        let lines: Vec<Value> = p.lines().map(|l| json!({ "t": l, "ms": null })).collect();
        return json!({ "synced": false, "lines": lines, "source": "LRCLIB", "provider": "lrclib" });
    }
    Value::Null
}

/// The fallback decision over the two answers: /api/get (None = 404 / failed) first, then the
/// /api/search list (only asked when /api/get gave nothing usable).
pub fn resolve(get: Option<&Value>, search: Option<&[Value]>, duration: f64) -> Value {
    if let Some(r) = get {
        let l = to_lyrics(r);
        if !l.is_null() {
            return l;
        }
    }
    search.and_then(|s| pick(s, duration)).map(to_lyrics).unwrap_or(Value::Null)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(6))).http_status_as_error(false).build().into()
}

fn get_json(agent: &ureq::Agent, path: &str, params: &[(&str, String)]) -> Result<Option<Value>, String> {
    // busy answers and network errors are asked again (retry::run), 1 s apart: lyrics are awaited
    let pause = |d: Duration| std::thread::sleep(d.min(Duration::from_secs(2)) / 2);
    let (code, mut resp) = crate::retry::run(
        || {
            let mut req = agent.get(&format!("{BASE}/{path}")).header("User-Agent", UA);
            for (k, v) in params {
                req = req.query(*k, v);
            }
            let r = req.call().map_err(|e| e.to_string())?;
            let after = crate::retry::retry_after(r.headers().get("retry-after").and_then(|v| v.to_str().ok()));
            Ok((r.status().as_u16(), r, after))
        },
        &pause,
    )?;
    match code {
        200 => resp.body_mut().read_json::<Value>().map(Some).map_err(|e| e.to_string()),
        404 => Ok(None),
        s => Err(format!("lrclib http {s}")),
    }
}

/// Tracks whose lookup kept failing rest a while (`retry::COOLDOWN`).
static COOL: crate::retry::Cooldown = crate::retry::Cooldown::new();

fn session_cache() -> &'static Mutex<HashMap<String, Value>> {
    static C: std::sync::OnceLock<Mutex<HashMap<String, Value>>> = std::sync::OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Looks the track up on LRCLIB (blocking, ~6 s timeout per request; call it off the UI thread).
/// Cached per video id for the session, misses included; network errors are not cached.
pub fn fetch(video_id: &str, q: &Query) -> Result<Value, String> {
    if let Some(v) = session_cache().lock().unwrap().get(video_id) {
        return Ok(v.clone());
    }
    if q.title.is_empty() || q.artist.is_empty() {
        return Ok(Value::Null);
    }
    if COOL.resting(video_id) {
        return Err("lrclib: resting after errors".into());
    }
    let r = ask(video_id, q);
    if r.is_err() {
        COOL.rest(video_id);
    }
    r
}

fn ask(video_id: &str, q: &Query) -> Result<Value, String> {
    let a = agent();
    let mut p = vec![("track_name", q.title.clone()), ("artist_name", q.artist.clone())];
    if !q.album.is_empty() {
        p.push(("album_name", q.album.clone()));
    }
    if q.duration >= 1.0 {
        p.push(("duration", format!("{}", q.duration.round() as u64)));
    }
    let got = get_json(&a, "get", &p)?;
    let mut v = resolve(got.as_ref(), None, q.duration);
    if v.is_null() {
        let s = get_json(&a, "search", &[("track_name", q.title.clone()), ("artist_name", q.artist.clone())])?;
        let list = s.and_then(|s| s.as_array().cloned()).unwrap_or_default();
        v = resolve(None, Some(&list), q.duration);
    }
    crate::log::log("lyrics-lrclib", json!({ "id": video_id, "found": !v.is_null(), "synced": v["synced"], "instrumental": v["instrumental"] }));
    session_cache().lock().unwrap().insert(video_id.to_string(), v.clone());
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc() {
        let l = parse_lrc("[ar:Someone]\n[ti:Song]\n[offset:+0]\n[00:12.34] first\n[01:02.345]second\n[00:05.00][00:20.5] chorus\n[00:30.00]\nnot a line\n");
        let got: Vec<(u64, &str)> = l.iter().map(|x| (x["ms"].as_u64().unwrap(), x["t"].as_str().unwrap())).collect();
        assert_eq!(got, vec![(5000, "chorus"), (12340, "first"), (20500, "chorus"), (30000, ""), (62345, "second")]);
        assert!(parse_lrc("[ar:x]\n[length:03:20]").is_empty());
    }

    #[test]
    fn picks_by_duration() {
        let r = vec![
            json!({ "id": 1, "duration": 100.0, "plainLyrics": "" }),
            json!({ "id": 2, "duration": 150.0, "plainLyrics": "a" }),
            json!({ "id": 3, "duration": 203.0, "syncedLyrics": "[00:01.00]x" }),
        ];
        assert_eq!(pick(&r, 200.0).unwrap()["id"], 3);
        assert_eq!(pick(&r, 206.0).unwrap()["id"], 3);
        assert_eq!(pick(&r, 207.0).unwrap()["id"], 2, "outside ±3 s: first with lyrics");
        assert_eq!(pick(&r, 0.0).unwrap()["id"], 2);
        assert!(pick(&[json!({ "plainLyrics": null })], 10.0).is_none());
        let inst = vec![json!({ "id": 9, "duration": 60.0, "instrumental": true })];
        assert_eq!(to_lyrics(pick(&inst, 61.0).unwrap()), json!({ "instrumental": true, "provider": "lrclib" }));
    }

    #[test]
    fn prefers_synced_then_plain() {
        let v = to_lyrics(&json!({ "syncedLyrics": "[00:01.50]hi", "plainLyrics": "hi" }));
        assert_eq!(v["synced"], true);
        assert_eq!(v["lines"][0], json!({ "t": "hi", "ms": 1500 }));
        assert_eq!(v["source"], "LRCLIB");
        let v = to_lyrics(&json!({ "syncedLyrics": null, "plainLyrics": "a\n\nb" }));
        assert_eq!((v["synced"].as_bool(), v["lines"].as_array().unwrap().len()), (Some(false), 3));
        assert!(to_lyrics(&json!({ "syncedLyrics": "", "plainLyrics": " " })).is_null());
    }

    #[test]
    fn fallback_decision() {
        let get = json!({ "syncedLyrics": "[00:01.00]g" });
        let search = vec![json!({ "duration": 10.0, "plainLyrics": "s" })];
        assert_eq!(resolve(Some(&get), Some(&search), 10.0)["lines"][0]["t"], "g");
        assert_eq!(resolve(None, Some(&search), 10.0)["lines"][0]["t"], "s");
        assert_eq!(resolve(Some(&json!({ "plainLyrics": "" })), Some(&search), 10.0)["lines"][0]["t"], "s");
        assert!(resolve(None, Some(&[]), 10.0).is_null());
        assert!(resolve(None, None, 10.0).is_null());
        assert_eq!(resolve(Some(&json!({ "instrumental": true })), None, 0.0)["instrumental"], true);
    }

    #[test]
    fn cleans_titles() {
        assert_eq!(clean_title("Song (Official Video)"), "Song");
        assert_eq!(clean_title("Song [MV]"), "Song");
        assert_eq!(clean_title("Song feat. Other"), "Song");
        assert_eq!(clean_title("Song (feat. Other) [Lyric Video]"), "Song");
        assert_eq!(clean_title("Song ft. X - Official Audio"), "Song");
        assert_eq!(clean_title("Song - Lyrics"), "Song");
        assert_eq!(clean_title("Left - Right"), "Left - Right");
        assert_eq!(clean_title("(Intro)"), "(Intro)");
        assert_eq!(clean_title("Featuring"), "Featuring");
    }
}
