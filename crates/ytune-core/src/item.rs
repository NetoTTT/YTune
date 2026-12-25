// Helpers over InnerTube item objects (the JSON every front end and the service pass around):
// byline, cover, duration and scrobble metadata. Shared so the service and every front end read a
// queue item the same way.
use crate::scrobble::Track;
use serde_json::Value;

/// A clip (official video, user upload) rather than the song version.
pub fn is_video(x: &Value) -> bool {
    matches!(x["mvt"].as_str(), Some("OMV") | Some("UGC") | Some("OFFICIAL_SOURCE_MUSIC"))
}

/// Byline for a song row; some rows only carry the duration there ("3:05"), which is hidden.
pub fn song_sub(x: &Value) -> String {
    let a = x["artist"].as_str().or(x["subtitle"].as_str()).unwrap_or("");
    if a.split(':').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
        String::new()
    } else {
        a.to_string()
    }
}

/// Cover to show for a track: a clip uses the album art of its song version when YouTube gave one.
pub fn art_thumb(x: &Value) -> String {
    if is_video(x) {
        if let Some(t) = x["alt"]["thumb"].as_str().filter(|t| !t.is_empty() && !is_video(&x["alt"])) {
            return t.to_string();
        }
    }
    x["thumb"].as_str().unwrap_or("").to_string()
}

/// "3:21" / "1:02:03" -> seconds (0 when unknown).
pub fn parse_dur(s: &str) -> f64 {
    let mut t = 0.0;
    for p in s.trim().split(':') {
        match p.trim().parse::<f64>() {
            Ok(n) => t = t * 60.0 + n,
            Err(_) => return 0.0,
        }
    }
    t
}

/// Dedupe key: title without "(Official Video)" style tags + first artist, alphanumerics only.
pub fn norm_key(x: &Value) -> String {
    let mut t = String::new();
    let mut depth = 0;
    for c in x["title"].as_str().unwrap_or("").to_lowercase().chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => t.push(c),
            _ => {}
        }
    }
    // "Artist - Title" uploads: keep the part after the dash.
    if let Some((_, b)) = t.split_once(" - ") {
        t = b.to_string();
    }
    for w in ["official music video", "official video", "clipe oficial", "videoclipe", "lyric video", "official audio", "ao vivo"] {
        t = t.replace(w, "");
    }
    let a = song_sub(x).to_lowercase();
    let a = a.split([',', '&', '•']).next().unwrap_or("").to_string();
    let keep = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    format!("{}|{}", keep(&t), keep(&a))
}

/// Scrobble metadata of a queue item: primary artist only, album when known.
pub fn track_of(vid: &str, x: &Value) -> Track {
    let artist = x["artists"][0]["name"].as_str().map(String::from).unwrap_or_else(|| {
        let a = song_sub(x);
        let a = a.split(" • ").next().unwrap_or("");
        a.split(", ").next().unwrap_or("").split(" & ").next().unwrap_or("").trim().to_string()
    });
    let album = x["album"]["name"].as_str().or(x["album"].as_str()).unwrap_or("").to_string();
    Track { video_id: vid.to_string(), title: x["title"].as_str().unwrap_or("").to_string(), artist, album, duration: parse_dur(x["duration"].as_str().unwrap_or("")) }
}

/// Ids of the user's own files (`local_dir`): "local-" and a hash, never the path, so what a front end
/// does with an id cannot send the path anywhere. The path is the item's `path`.
pub fn is_local_id(vid: &str) -> bool {
    vid.starts_with("local-")
}

pub fn is_local(x: &Value) -> bool {
    x["videoId"].as_str().is_some_and(is_local_id)
}

/// The metadata of a playing item that may leave the computer (scrobbles, bot history, Discord). A
/// local song only has its tags, with no id; None when they lack the title or the artist (its
/// `title` is then the file name).
pub fn listen_of(vid: &str, x: &Value) -> Option<Track> {
    if !is_local(x) {
        return Some(track_of(vid, x));
    }
    (x["tagged"] == true).then(|| Track { video_id: String::new(), artist: song_sub(x), ..track_of(vid, x) })
}

/// Lower case without accents, for the playlist searches (save-queue dialog, Library > Playlists).
pub fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

/// Indexes of the items whose title contains `q` (case and accents ignored); all when blank.
pub fn filter_lists(lists: &[Value], q: &str) -> Vec<usize> {
    let q = fold(q.trim());
    (0..lists.len()).filter(|&i| q.is_empty() || fold(lists[i]["title"].as_str().unwrap_or("")).contains(&q)).collect()
}

/// Each shelf keeps only the items `filter_lists` matches; the items are kept whole, so a click on
/// a filtered row needs no mapping back. All when `q` is blank.
pub fn filter_shelves(shelves: &[Value], q: &str) -> Vec<Value> {
    shelves
        .iter()
        .map(|sh| {
            let items = sh["items"].as_array().cloned().unwrap_or_default();
            let keep: Vec<Value> = filter_lists(&items, q).into_iter().map(|i| items[i].clone()).collect();
            let mut sh = sh.clone();
            sh["items"] = Value::Array(keep);
            sh
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_items() {
        assert_eq!(parse_dur("3:21"), 201.0);
        assert_eq!(parse_dur("1:02:03"), 3723.0);
        assert_eq!(parse_dur("x"), 0.0);
        assert_eq!(song_sub(&json!({ "subtitle": "3:05" })), "");
        assert_eq!(song_sub(&json!({ "artist": "A" })), "A");
        let clip = json!({ "mvt": "OMV", "thumb": "v", "alt": { "thumb": "s", "mvt": "ATV" } });
        assert_eq!(art_thumb(&clip), "s");
        let t = track_of("id", &json!({ "title": "T", "artist": "A, B • Album", "duration": "3:00" }));
        assert_eq!((t.artist.as_str(), t.duration), ("A", 180.0));
        // a file: its tags only, never an id or the path; without tags nothing
        let mut f = json!({ "videoId": "local-1f", "path": "/home/me/x.mp3", "title": "T", "artist": "A & B", "album": "L", "tagged": true });
        let t = listen_of("local-1f", &f).unwrap();
        assert_eq!((t.video_id.as_str(), t.artist.as_str(), t.album.as_str()), ("", "A & B", "L"));
        f["tagged"] = json!(false);
        assert!(listen_of("local-1f", &f).is_none());
    }
}
