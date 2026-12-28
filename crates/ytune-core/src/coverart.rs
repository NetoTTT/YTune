// Covers of the user's own songs that have none in the file or its folder: MusicBrainz (search by
// artist and album, or artist and title) then the Cover Art Archive. Free, no key. Only the tags
// (artist, album, title, MusicBrainz ids) are sent, never a path. Answers are kept on disk in the
// data folder under a hash of the tags (misses too, for a month), so each album is asked once.
// MusicBrainz allows one request per second per client with a meaningful User-Agent: every lookup
// goes through one lock and waits its turn.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MB: &str = "https://musicbrainz.org/ws/2";
const CAA: &str = "https://coverartarchive.org";
const UA: &str = concat!("YTune/", env!("CARGO_PKG_VERSION"), " ( https://github.com/NetoTTT/YTune )");
/// A miss is asked again after this long (the archive grows).
const MISS_TTL: i64 = 30 * 24 * 3600;
/// MusicBrainz search results under this score are other songs.
const MIN_SCORE: i64 = 90;
const GAP: Duration = Duration::from_millis(1100);

/// What is looked up: a local song's tags.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Want {
    pub artist: String,
    pub album: String,
    pub title: String,
    /// MusicBrainz release id (tag MUSICBRAINZ_ALBUMID), "" = none
    pub release: String,
    /// MusicBrainz release group id (tag MUSICBRAINZ_RELEASEGROUPID), "" = none
    pub group: String,
}

impl Want {
    /// Enough to ask: an artist and an album or a title, or a MusicBrainz id.
    pub fn usable(&self) -> bool {
        is_id(&self.release) || is_id(&self.group) || (!self.artist.trim().is_empty() && !(self.album.trim().is_empty() && self.title.trim().is_empty()))
    }

    /// The cache name: a hash of what identifies the cover (the album, else the song).
    pub fn key(&self) -> String {
        use sha2::{Digest, Sha256};
        let n = |s: &str| crate::item::fold(s).split_whitespace().collect::<Vec<_>>().join(" ");
        let k = if is_id(&self.group) {
            format!("rg\n{}", self.group)
        } else if is_id(&self.release) {
            format!("r\n{}", self.release)
        } else if !self.album.trim().is_empty() {
            format!("a\n{}\n{}", n(&self.artist), n(&self.album))
        } else {
            format!("t\n{}\n{}", n(&self.artist), n(&self.title))
        };
        Sha256::digest(k.as_bytes())[..16].iter().map(|b| format!("{b:02x}")).collect()
    }
}

fn is_id(s: &str) -> bool {
    crate::scrobble::listenbrainz::is_mbid(s)
}

/// A found cover: its image and its public https address (for Discord).
#[derive(Clone, Debug, PartialEq)]
pub struct Art {
    pub bytes: Vec<u8>,
    pub url: String,
}

pub fn cache_dir() -> PathBuf {
    crate::paths::data_dir().join("cover-art")
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// What the cache knows: Some(Some(art)) found, Some(None) a recent miss, None never asked (or the
/// miss is old).
pub fn cached_in(dir: &Path, w: &Want) -> Option<Option<Art>> {
    let k = w.key();
    let meta: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{k}.json"))).ok()?).ok()?;
    match meta["url"].as_str().filter(|u| u.starts_with("https://")) {
        Some(url) => Some(Some(Art { bytes: std::fs::read(dir.join(format!("{k}.img"))).ok()?, url: url.to_string() })),
        None => (now() - meta["at"].as_i64().unwrap_or(0) < MISS_TTL).then_some(None),
    }
}

/// `cached_in` the data folder (no network).
pub fn cached(w: &Want) -> Option<Option<Art>> {
    cached_in(&cache_dir(), w)
}

/// Looks `w` up on a background thread (one for the process; at most 100 waiting, the newest
/// first): small covers in long lists never hold a caller for MusicBrainz's one request a second.
pub fn lookup_later(w: Want) {
    use std::collections::VecDeque;
    use std::sync::{Condvar, OnceLock};
    static Q: OnceLock<(Mutex<VecDeque<Want>>, Condvar)> = OnceLock::new();
    let mut started = false;
    let q = Q.get_or_init(|| {
        started = true;
        (Mutex::new(VecDeque::new()), Condvar::new())
    });
    if started {
        let _ = std::thread::Builder::new().name("ytune-cover-art".into()).spawn(|| {
            let (m, cv) = Q.get().unwrap();
            loop {
                let w = {
                    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
                    while g.is_empty() {
                        g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
                    }
                    g.pop_back().unwrap()
                };
                let _ = lookup(&w);
            }
        });
    }
    let mut g = q.0.lock().unwrap_or_else(|e| e.into_inner());
    let k = w.key();
    g.retain(|x| x.key() != k);
    g.push_back(w);
    while g.len() > 100 {
        g.pop_front();
    }
    q.1.notify_one();
}

/// The public address of a cover found before (no network): what Discord shows.
pub fn cached_url(w: &Want) -> Option<String> {
    let dir = cache_dir();
    let meta: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{}.json", w.key()))).ok()?).ok()?;
    meta["url"].as_str().filter(|u| u.starts_with("https://")).map(String::from)
}

fn store(dir: &Path, w: &Want, art: Option<&Art>) {
    let _ = std::fs::create_dir_all(dir);
    let k = w.key();
    if let Some(a) = art {
        if crate::scrobble::queue::write_atomic(&dir.join(format!("{k}.img")), &a.bytes).is_err() {
            return;
        }
    }
    let meta = json!({ "url": art.map(|a| a.url.as_str()), "at": now() });
    let _ = crate::scrobble::queue::write_atomic(&dir.join(format!("{k}.json")), meta.to_string().as_bytes());
}

/// Lucene phrase: the text in quotes, its own quotes and backslashes escaped.
pub fn phrase(s: &str) -> String {
    format!("\"{}\"", s.trim().replace('\\', "\\\\").replace('"', "\\\""))
}

/// The MusicBrainz search URL for a song without ids: its album's release group, else the recording.
pub fn search_url(w: &Want) -> String {
    let enc = |s: &str| s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    if !w.album.trim().is_empty() {
        format!("{MB}/release-group?fmt=json&limit=5&query={}", enc(&format!("releasegroup:{} AND artist:{}", phrase(&w.album), phrase(&w.artist))))
    } else {
        format!("{MB}/recording?fmt=json&limit=5&query={}", enc(&format!("recording:{} AND artist:{}", phrase(&w.title), phrase(&w.artist))))
    }
}

/// Release group ids from a search answer, best first (only good matches).
pub fn groups_of(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let good = |x: &Value| x["score"].as_i64().unwrap_or(0) >= MIN_SCORE;
    for g in v["release-groups"].as_array().into_iter().flatten().filter(|x| good(x)) {
        out.extend(g["id"].as_str().map(String::from));
    }
    for r in v["recordings"].as_array().into_iter().flatten().filter(|x| good(x)) {
        for rel in r["releases"].as_array().into_iter().flatten() {
            out.extend(rel["release-group"]["id"].as_str().map(String::from));
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|g| is_id(g) && seen.insert(g.clone()));
    out.truncate(3);
    out
}

/// One GET: status and body. Failing means the network, not a miss.
pub type Get<'a> = &'a dyn Fn(&str) -> Result<(u16, Vec<u8>), String>;

/// The cover of `w`: from the cache, else asked online (and kept). Err only when the network
/// failed (nothing is kept then).
pub fn lookup_in(dir: &Path, get: Get, w: &Want) -> Result<Option<Art>, String> {
    if !w.usable() {
        return Ok(None);
    }
    if let Some(c) = cached_in(dir, w) {
        return Ok(c);
    }
    let mut groups = vec![];
    let mut releases = vec![];
    if is_id(&w.group) {
        groups.push(w.group.clone());
    }
    if is_id(&w.release) {
        releases.push(w.release.clone());
    }
    if groups.is_empty() && releases.is_empty() {
        let (code, body) = get(&search_url(w))?;
        if code != 200 {
            return Err(format!("musicbrainz http {code}"));
        }
        groups = groups_of(&serde_json::from_slice(&body).unwrap_or(Value::Null));
    }
    let urls = releases.iter().map(|r| format!("{CAA}/release/{r}/front-500")).chain(groups.iter().map(|g| format!("{CAA}/release-group/{g}/front-500")));
    for url in urls {
        let (code, body) = get(&url)?;
        if code == 200 && !body.is_empty() && crate::covers::from_bytes(&body, 8).is_ok() {
            let art = Art { bytes: body, url };
            store(dir, w, Some(&art));
            return Ok(Some(art));
        }
        if code != 404 {
            return Err(format!("coverartarchive http {code}"));
        }
    }
    store(dir, w, None);
    Ok(None)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).http_status_as_error(false).build().into()
}

/// `lookup_in` the data folder over the network, one lookup at a time and at most one MusicBrainz
/// request a second. Blocking; call it off the UI thread.
pub fn lookup(w: &Want) -> Result<Option<Art>, String> {
    // a song whose lookup kept failing rests a while (a later play asks again)
    static COOL: crate::retry::Cooldown = crate::retry::Cooldown::new();
    static TURN: Mutex<Option<Instant>> = Mutex::new(None);
    let dir = cache_dir();
    if let Some(c) = cached_in(&dir, w) {
        return Ok(c);
    }
    if COOL.resting(&w.key()) {
        return Err("cover art: resting after errors".into());
    }
    let mut last = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let a = agent();
    let once = |url: &str| -> crate::retry::Attempt<Vec<u8>> {
        if url.starts_with(MB) {
            if let Some(t) = *last {
                std::thread::sleep(GAP.saturating_sub(t.elapsed()));
            }
        }
        let r = a.get(url).header("User-Agent", UA).header("Accept", "application/json").call().map_err(|e| e.to_string());
        let r = r.and_then(|mut r| {
            let after = crate::retry::retry_after(r.headers().get("retry-after").and_then(|v| v.to_str().ok()));
            Ok((r.status().as_u16(), r.body_mut().with_config().limit(8 << 20).read_to_vec().map_err(|e| e.to_string())?, after))
        });
        r
    };
    let r = lookup_in(&dir, &retrying(&once, &std::thread::sleep), w);
    *last = Some(Instant::now());
    if r.is_err() {
        COOL.rest(&w.key());
    }
    crate::log::log("cover-art", json!({ "found": r.as_ref().ok().map(|a| a.is_some()), "err": r.as_ref().err() }));
    r
}

/// The thumbnail of a YouTube video (for a local song that names it), plain https.
pub fn youtube_url(id: &str) -> String {
    format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")
}

/// The thumbnail of video `id`: from the cache dir, else downloaded (and kept). None when YouTube
/// has none; Err only when the network failed.
pub fn youtube_in(dir: &Path, get: Get, id: &str) -> Result<Option<Vec<u8>>, String> {
    if !crate::item::is_yt_id(id) {
        return Ok(None);
    }
    let f = dir.join(format!("yt-{id}.img"));
    if let Ok(b) = std::fs::read(&f) {
        return Ok(Some(b));
    }
    let (code, body) = get(&youtube_url(id))?;
    // ytimg answers a 120x90 placeholder (or 404) for a video without one
    let real = code == 200 && image::load_from_memory(&body).is_ok_and(|i| i.width() >= 200);
    if real {
        let _ = std::fs::create_dir_all(dir);
        let _ = crate::scrobble::queue::write_atomic(&f, &body);
        return Ok(Some(body));
    }
    if code == 404 || code == 200 {
        return Ok(None);
    }
    Err(format!("ytimg http {code}"))
}

/// `youtube_in` the data folder over the network. Blocking.
pub fn youtube(id: &str) -> Result<Option<Vec<u8>>, String> {
    let a = agent();
    let once = |url: &str| -> crate::retry::Attempt<Vec<u8>> {
        let mut r = a.get(url).call().map_err(|e| e.to_string())?;
        Ok((r.status().as_u16(), r.body_mut().with_config().limit(8 << 20).read_to_vec().map_err(|e| e.to_string())?, None))
    };
    let r = youtube_in(&cache_dir(), &retrying(&once, &std::thread::sleep), id);
    r
}

/// `once` asked again on busy answers and network errors (`retry::run`), as a `Get`.
pub fn retrying<'a>(once: &'a dyn Fn(&str) -> crate::retry::Attempt<Vec<u8>>, pause: &'a dyn Fn(Duration)) -> impl Fn(&str) -> Result<(u16, Vec<u8>), String> + 'a {
    move |url: &str| crate::retry::run(|| once(url), pause)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn png() -> Vec<u8> {
        let mut b = vec![];
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 10, 10, 255])).write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Png).unwrap();
        b
    }

    const RG: &str = "0d8e1d3d-4b5f-4b5e-9a3c-1f2e3d4c5b6a";

    #[test]
    fn keys_and_queries_hold_only_the_tags() {
        let w = Want { artist: "Céu".into(), album: "Vagarosa".into(), title: "Cangote".into(), ..Default::default() };
        assert_eq!(w.key(), Want { artist: " ceu".into(), album: "VAGAROSA ".into(), title: "x".into(), ..Default::default() }.key(), "one key per album");
        assert_eq!(w.key().len(), 32);
        let u = search_url(&w);
        assert!(u.starts_with("https://musicbrainz.org/ws/2/release-group?") && u.contains("Vagarosa") && !u.contains("Cangote"));
        let single = Want { album: String::new(), ..w.clone() };
        assert!(search_url(&single).contains("/recording?") && search_url(&single).contains("Cangote"));
        assert_eq!(phrase(r#"a "b" \c"#), r#""a \"b\" \\c""#);
        assert!(!Want { artist: "A".into(), ..Default::default() }.usable() && Want { group: RG.into(), ..Default::default() }.usable());
    }

    #[test]
    fn picks_good_release_groups() {
        let v = json!({ "release-groups": [{ "id": RG, "score": 100 }, { "id": "bad", "score": 100 }, { "id": "1d8e1d3d-4b5f-4b5e-9a3c-1f2e3d4c5b6a", "score": 40 }] });
        assert_eq!(groups_of(&v), [RG]);
        let r = json!({ "recordings": [{ "score": 95, "releases": [{ "release-group": { "id": RG } }, { "release-group": { "id": RG } }] }] });
        assert_eq!(groups_of(&r), [RG]);
    }

    #[test]
    fn looks_up_once_and_keeps_hits_and_misses() {
        let dir = crate::scrobble::queue::tests_dir("coverart");
        let calls = RefCell::new(vec![]);
        let img = png();
        let get = |url: &str| -> Result<(u16, Vec<u8>), String> {
            calls.borrow_mut().push(url.to_string());
            if url.contains("musicbrainz") {
                Ok((200, json!({ "release-groups": [{ "id": RG, "score": 100 }] }).to_string().into_bytes()))
            } else {
                Ok((200, img.clone()))
            }
        };
        let w = Want { artist: "A".into(), album: "B".into(), ..Default::default() };
        let a = lookup_in(&dir, &get, &w).unwrap().unwrap();
        assert_eq!(a.url, format!("https://coverartarchive.org/release-group/{RG}/front-500"));
        assert_eq!(lookup_in(&dir, &get, &w).unwrap().unwrap(), a);
        assert_eq!(calls.borrow().len(), 2, "the second time comes from the disk");
        // no cover: kept as a miss, not asked again
        let none = |url: &str| -> Result<(u16, Vec<u8>), String> {
            calls.borrow_mut().push(url.to_string());
            Ok(if url.contains("musicbrainz") { (200, b"{\"release-groups\":[]}".to_vec()) } else { (404, vec![]) })
        };
        let w2 = Want { artist: "A".into(), title: "C".into(), ..Default::default() };
        assert_eq!(lookup_in(&dir, &none, &w2), Ok(None));
        let n = calls.borrow().len();
        assert_eq!(lookup_in(&dir, &none, &w2), Ok(None));
        assert_eq!(calls.borrow().len(), n);
        // a network failure is not kept
        let down = |_: &str| -> Result<(u16, Vec<u8>), String> { Err("offline".into()) };
        let w3 = Want { artist: "Z".into(), album: "Y".into(), ..Default::default() };
        assert!(lookup_in(&dir, &down, &w3).is_err() && cached_in(&dir, &w3).is_none());
        // a MusicBrainz id in the tags skips the search
        calls.borrow_mut().clear();
        let w4 = Want { artist: "Q".into(), group: RG.into(), ..Default::default() };
        assert!(lookup_in(&dir, &get, &w4).unwrap().is_some());
        assert!(calls.borrow().iter().all(|u| !u.contains("musicbrainz")));
        // nothing of the paths: names are hashes
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            assert!(n.len() <= 32 + 5 && n[..32].chars().all(|c| c.is_ascii_hexdigit()), "{n}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn busy_musicbrainz_is_asked_again() {
        let dir = crate::scrobble::queue::tests_dir("coverart-retry");
        let img = png();
        let mb = RefCell::new(0);
        let once = |url: &str| -> crate::retry::Attempt<Vec<u8>> {
            if url.contains("musicbrainz") {
                *mb.borrow_mut() += 1;
                if *mb.borrow() == 1 {
                    return Ok((503, vec![], None));
                }
                return Ok((200, json!({ "release-groups": [{ "id": RG, "score": 100 }] }).to_string().into_bytes(), None));
            }
            Ok((200, img.clone(), None))
        };
        let waits = RefCell::new(vec![]);
        let pause = |d: Duration| waits.borrow_mut().push(d);
        let w = Want { artist: "A".into(), album: "Busy".into(), ..Default::default() };
        assert!(lookup_in(&dir, &retrying(&once, &pause), &w).unwrap().is_some());
        assert_eq!((*mb.borrow(), waits.borrow().len()), (2, 1));
        // always busy: an error, nothing kept
        let down = |_: &str| -> crate::retry::Attempt<Vec<u8>> { Ok((503, vec![], None)) };
        let w2 = Want { artist: "A".into(), album: "Down".into(), ..Default::default() };
        assert_eq!(lookup_in(&dir, &retrying(&down, &pause), &w2), Err("musicbrainz http 503".into()));
        assert!(cached_in(&dir, &w2).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn youtube_thumbs_are_kept_and_placeholders_are_misses() {
        let dir = crate::scrobble::queue::tests_dir("coverart-yt");
        let big = {
            let mut b = vec![];
            image::RgbaImage::from_pixel(480, 360, image::Rgba([1, 2, 3, 255])).write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Png).unwrap();
            b
        };
        let calls = RefCell::new(vec![]);
        let get = |url: &str| -> Result<(u16, Vec<u8>), String> {
            calls.borrow_mut().push(url.to_string());
            Ok(if url.contains("M08QsofXKVk") { (200, big.clone()) } else { (200, png()) })
        };
        assert_eq!(youtube_in(&dir, &get, "M08QsofXKVk"), Ok(Some(big.clone())));
        assert_eq!(youtube_in(&dir, &get, "M08QsofXKVk"), Ok(Some(big.clone())));
        assert_eq!(*calls.borrow(), ["https://i.ytimg.com/vi/M08QsofXKVk/hqdefault.jpg"], "second time from the disk");
        assert_eq!(youtube_in(&dir, &get, "aaaaaaaaaaa"), Ok(None), "120x90 placeholder");
        assert_eq!(youtube_in(&dir, &get, "../../x"), Ok(None));
        assert_eq!(calls.borrow().len(), 2);
        let pic = crate::covers::from_thumb_bytes(&big, 64).unwrap();
        assert_eq!(pic.side, 64);
        std::fs::remove_dir_all(&dir).ok();
    }
}
