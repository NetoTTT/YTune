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
    Track { video_id: vid.to_string(), title: x["title"].as_str().unwrap_or("").to_string(), artist, album, duration: parse_dur(x["duration"].as_str().unwrap_or("")), mbid: String::new() }
}

/// Ids of the user's own files (`local_dirs`): "local-" and a hash, never the path, so what a front end
/// does with an id cannot send the path anywhere. The path is the item's `path`.
pub fn is_local_id(vid: &str) -> bool {
    vid.starts_with("local-")
}

/// The id of a local song: "local-" and the first 16 hex digits of the SHA-256 of its path, the
/// same on every machine and in every build (std's hasher is neither).
pub fn local_id(path: &str) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(path.as_bytes());
    format!("local-{}", d[..8].iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// A YouTube video id: exactly 11 of [A-Za-z0-9_-].
pub fn is_yt_id(s: &str) -> bool {
    s.len() == 11 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The video id of the first YouTube link in `text` (youtube.com, music.youtube.com, youtu.be), as
/// yt-dlp writes into tags (comment, purl, description, WOAS). Nothing else is taken.
pub fn yt_id_in(text: &str) -> Option<String> {
    text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '(' | ')' | '[' | ']' | ','))
        .find_map(|tok| {
            // "comment=https://..." too: whatever precedes the scheme is dropped
            let rest = tok.find("https://").map(|i| &tok[i + 8..]).or(tok.find("http://").map(|i| &tok[i + 7..])).unwrap_or(tok);
            let (host, path) = rest.split_once('/')?;
            let host = host.to_ascii_lowercase();
            let id = match host.as_str() {
                "youtu.be" => path.split(['?', '#', '/']).next()?,
                "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
                    let (p, q) = path.split_once('?').unwrap_or((path, ""));
                    match p.split_once('/') {
                        None if p == "watch" => q.split(['&', '#']).find_map(|kv| kv.strip_prefix("v="))?,
                        Some(("shorts" | "embed" | "live" | "v", id)) => id.split(['/', '#']).next()?,
                        _ => return None,
                    }
                }
                _ => return None,
            };
            is_yt_id(id).then(|| id.to_string())
        })
}

/// What a link pasted into a search box points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// A video; `list` is the playlist it was opened from, if any.
    Video { id: String, list: Option<String> },
    /// A playlist id (no "VL" prefix).
    Playlist(String),
    /// A browse id: a channel (UC...) or an album/release (MPRE..., OLAK5uy_... goes through Playlist).
    Browse(String),
}

/// A playlist id: 2..=64 of [A-Za-z0-9_-].
pub fn is_list_id(s: &str) -> bool {
    (2..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A browse id we open as a page: a channel (UC + 22) or an album (MPRE + 5..=60).
pub fn is_browse_id(s: &str) -> bool {
    let ok = |t: &str| t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    match (s.strip_prefix("UC"), s.strip_prefix("MPRE")) {
        (Some(r), _) => r.len() == 22 && ok(r),
        (_, Some(r)) => (5..=60).contains(&r.len()) && ok(r),
        _ => false,
    }
}

/// The target of `text` when the whole of it (trimmed) is one YouTube / YouTube Music link or a
/// `ytune://play?v=` link. Hosts are matched exactly; every id is validated. Anything else is None
/// (and a front end searches it as text).
// Later: Spotify / SoundCloud / Apple Music links, resolved to a YouTube id through song.link,
// would come in here as another arm (they need a network call, so as a separate async step).
pub fn link_target(text: &str) -> Option<LinkTarget> {
    let t = text.trim();
    if t.is_empty() || t.contains(char::is_whitespace) {
        return None;
    }
    if let Some(id) = crate::deeplink::parse(t) {
        return Some(LinkTarget::Video { id, list: None });
    }
    let low = t.get(..8).unwrap_or("").to_ascii_lowercase();
    let rest = if low.starts_with("https://") {
        &t[8..]
    } else if low.starts_with("http://") {
        &t[7..]
    } else if t.contains("://") {
        return None;
    } else {
        t
    };
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let path = path.split('#').next().unwrap_or("");
    let (p, q) = path.split_once('?').unwrap_or((path, ""));
    let p = p.strip_suffix('/').unwrap_or(p);
    let param = |k: &str| q.split('&').find_map(|kv| kv.strip_prefix(k).and_then(|v| v.strip_prefix('=')));
    let list = || param("list").filter(|l| is_list_id(l)).map(String::from);
    let video = |id: &str| is_yt_id(id).then(|| LinkTarget::Video { id: id.to_string(), list: list() });
    match host.as_str() {
        "youtu.be" => if p.contains('/') { None } else { video(p) },
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => match p.split_once('/') {
            None if p == "watch" => video(param("v")?),
            None if p == "playlist" => list().map(LinkTarget::Playlist),
            Some(("shorts" | "embed" | "live" | "v", id)) => video(id),
            Some(("browse", id)) if id.strip_prefix("VL").is_some_and(is_list_id) => Some(LinkTarget::Playlist(id[2..].to_string())),
            Some(("channel" | "browse", id)) => is_browse_id(id).then(|| LinkTarget::Browse(id.to_string())),
            _ => None,
        },
        _ => None,
    }
}

pub fn is_local(x: &Value) -> bool {
    x["videoId"].as_str().is_some_and(is_local_id)
}

/// The YouTube video id a link may point at: the item's own, or for a local song the video its
/// tags name (None without one, so a local id never leaves the computer).
pub fn link_video_id(x: &Value) -> Option<String> {
    if is_local(x) {
        return x["yt"].as_str().filter(|v| is_yt_id(v)).map(str::to_string);
    }
    x["videoId"].as_str().filter(|v| !v.is_empty()).map(str::to_string)
}

/// The metadata of a playing item that may leave the computer (scrobbles, bot history, Discord). A
/// local song only has its tags, with no id; None when they lack the title or the artist (its
/// `title` is then the file name).
pub fn listen_of(vid: &str, x: &Value) -> Option<Track> {
    if !is_local(x) {
        return Some(track_of(vid, x));
    }
    let mbid = x["mbid"].as_str().filter(|m| crate::scrobble::listenbrainz::is_mbid(m)).unwrap_or("").to_string();
    // a file that names its YouTube video (yt-dlp) is shared as that video, tagged or not
    if let Some(yt) = x["yt"].as_str().filter(|v| is_yt_id(v)) {
        return Some(Track { video_id: yt.to_string(), artist: song_sub(x), mbid, ..track_of(yt, x) });
    }
    (x["tagged"] == true).then(|| Track { video_id: String::new(), artist: song_sub(x), mbid, ..track_of(vid, x) })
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
    #[test]
    fn youtube_ids_from_tags() {
        let id = Some("M08QsofXKVk".to_string());
        for t in ["https://www.youtube.com/watch?v=M08QsofXKVk", "comment=https://youtube.com/watch?feature=x&v=M08QsofXKVk#t=3", "see youtu.be/M08QsofXKVk?si=a", "https://music.youtube.com/watch?v=M08QsofXKVk&list=RD", "http://m.youtube.com/shorts/M08QsofXKVk", "(https://www.youtube.com/embed/M08QsofXKVk)"] {
            assert_eq!(yt_id_in(t), id, "{t}");
        }
        for t in ["", "M08QsofXKVk", "https://evil.com/watch?v=M08QsofXKVk", "https://youtube.com.evil.com/watch?v=M08QsofXKVk", "https://notyoutube.com/watch?v=M08QsofXKVk", "https://youtube.com/watch?v=M08QsofXKV", "https://youtube.com/watch?v=M08QsofXKVkk", "https://youtu.be/M08Qs!fXKVk", "https://youtube.com/watch?vv=M08QsofXKVk", "https://youtube.com/channel/UCabcdefghij"] {
            assert_eq!(yt_id_in(t), None, "{t}");
        }
    }

    #[test]
    fn a_local_song_with_its_video_is_shared_as_it() {
        let x = serde_json::json!({ "videoId": "local-0011223344556677", "title": "file name", "artist": "", "yt": "M08QsofXKVk", "path": "/m/a.opus" });
        let t = listen_of("local-0011223344556677", &x).unwrap();
        assert_eq!(t.video_id, "M08QsofXKVk");
        let bad = serde_json::json!({ "videoId": "local-0011223344556677", "title": "f", "yt": "../etc/pass" });
        assert!(listen_of("local-0011223344556677", &bad).is_none(), "untagged, no valid id: not shared");
    }

    use super::*;

    #[test]
    fn local_ids_are_stable_and_hide_the_path() {
        let id = local_id("/home/me/Music/a.mp3");
        // SHA-256("/home/me/Music/a.mp3"), first 8 bytes: fixed forever (saved queues, hand-overs)
        assert_eq!(id, local_id("/home/me/Music/a.mp3"));
        assert!(is_local_id(&id) && id.len() == "local-".len() + 16 && !id.contains("Music"));
        assert!(id["local-".len()..].chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(id, local_id("/home/me/Music/b.mp3"));
        assert_eq!(local_id(""), "local-e3b0c44298fc1c14");
    }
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
        assert!(t.mbid.is_empty());
        f["mbid"] = json!("8f3471b5-7e6a-48da-86a9-c1c07a0f47ae");
        assert_eq!(listen_of("local-1f", &f).unwrap().mbid, "8f3471b5-7e6a-48da-86a9-c1c07a0f47ae");
        f["mbid"] = json!("not-an-id");
        assert!(listen_of("local-1f", &f).unwrap().mbid.is_empty());
        f["tagged"] = json!(false);
        assert!(listen_of("local-1f", &f).is_none());
    }

    #[test]
    fn local_links_use_the_tagged_video() {
        let with = serde_json::json!({ "videoId": "local-0011223344556677", "yt": "M08QsofXKVk" });
        let without = serde_json::json!({ "videoId": "local-0011223344556677" });
        let yt = serde_json::json!({ "videoId": "dQw4w9WgXcQ" });
        assert_eq!(link_video_id(&with).as_deref(), Some("M08QsofXKVk"));
        assert_eq!(link_video_id(&without), None);
        assert_eq!(link_video_id(&yt).as_deref(), Some("dQw4w9WgXcQ"));
    }
    #[test]
    fn link_targets() {
        use LinkTarget::*;
        let v = |id: &str, l: Option<&str>| Some(Video { id: id.into(), list: l.map(String::from) });
        let good = [
            ("https://www.youtube.com/watch?v=dQw4w9WgXcQ", v("dQw4w9WgXcQ", None)),
            ("  youtube.com/watch?v=dQw4w9WgXcQ  ", v("dQw4w9WgXcQ", None)),
            ("http://m.youtube.com/watch?feature=x&v=dQw4w9WgXcQ#t=1", v("dQw4w9WgXcQ", None)),
            ("HTTPS://Music.YouTube.com/watch?v=dQw4w9WgXcQ&list=RDAMVMdQw4w9WgXcQ", v("dQw4w9WgXcQ", Some("RDAMVMdQw4w9WgXcQ"))),
            ("https://youtu.be/dQw4w9WgXcQ?si=abc", v("dQw4w9WgXcQ", None)),
            ("youtu.be/dQw4w9WgXcQ", v("dQw4w9WgXcQ", None)),
            ("https://www.youtube.com/shorts/dQw4w9WgXcQ", v("dQw4w9WgXcQ", None)),
            ("https://www.youtube.com/embed/dQw4w9WgXcQ?start=3", v("dQw4w9WgXcQ", None)),
            ("https://www.youtube.com/live/dQw4w9WgXcQ/", v("dQw4w9WgXcQ", None)),
            ("https://music.youtube.com/playlist?list=PLabc_DEF-123", Some(Playlist("PLabc_DEF-123".into()))),
            ("https://music.youtube.com/browse/VLPLabc123", Some(Playlist("PLabc123".into()))),
            ("https://music.youtube.com/channel/UCuAXFkgsw1L7xaCfnd5JJOw", Some(Browse("UCuAXFkgsw1L7xaCfnd5JJOw".into()))),
            ("https://music.youtube.com/browse/MPREb_abcdefghijk", Some(Browse("MPREb_abcdefghijk".into()))),
            ("ytune://play?v=dQw4w9WgXcQ", v("dQw4w9WgXcQ", None)),
        ];
        for (t, want) in good {
            assert_eq!(link_target(t), want, "{t}");
        }
        let bad = [
            "", "   ", "get lucky", "dQw4w9WgXcQ", "never gonna https://youtu.be/dQw4w9WgXcQ",
            "https://youtube.com.evil.com/watch?v=dQw4w9WgXcQ", "https://evil.com/youtube.com/watch?v=dQw4w9WgXcQ",
            "https://notyoutube.com/watch?v=dQw4w9WgXcQ", "https://youtube.com@evil.com/watch?v=dQw4w9WgXcQ",
            "https://evil.com/?u=youtu.be/dQw4w9WgXcQ", "https://youtu.be.evil.com/dQw4w9WgXcQ",
            "https://www.youtube.com:8080/watch?v=dQw4w9WgXcQ", "ftp://youtube.com/watch?v=dQw4w9WgXcQ",
            "javascript://youtube.com/watch?v=dQw4w9WgXcQ", "https://www.youtube.com/watch?v=dQw4w9WgXc",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQQ", "https://www.youtube.com/watch?v=dQw4w9WgX%3Q",
            "https://www.youtube.com/watch?vv=dQw4w9WgXcQ", "https://youtu.be/dQw4w9WgXcQ/extra",
            "https://www.youtube.com/playlist?list=", "https://www.youtube.com/playlist?list=PL<script>",
            "https://www.youtube.com/channel/UCshort", "https://music.youtube.com/browse/FEmusic_home",
            "https://music.youtube.com/browse/MPRE../../x", "https://www.youtube.com/", "youtube.com",
            "ytune://play?v=dQw4w9WgXcQ&x=1", "https://www.youtube.com/results?search_query=a",
        ];
        for t in bad {
            assert_eq!(link_target(t), None, "{t}");
        }
    }

}
