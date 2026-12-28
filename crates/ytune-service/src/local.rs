// The user's own songs (`local_dirs` of a front end): the folder scan, search, embedded covers and the
// audio player. The player speaks the web player's protocol (PCmd in, `{ev, p}` out), so the
// session drives both the same way; its ids are the files' paths.
use crate::player::fake::{num_after, op_of};
use crate::player::{Emit, PCmd, PlayerHandle};
use lofty::config::ParseOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::ItemKey;
use rodio::Source;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

/// What plays here: rodio's decoders, and Opus through `crate::opus`.
const EXTS: [&str; 7] = ["mp3", "m4a", "flac", "ogg", "opus", "wav", "aac"];
/// Pictures next to the songs taken as the album's cover (lower case, without extension), in order.
const FOLDER_ART: [&str; 4] = ["cover", "folder", "front", "album"];
const ART_EXTS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

/// "Buscar capas na internet" (`local_art`): songs with no cover of their own get one from
/// MusicBrainz / the Cover Art Archive (only their tags are sent). Each process sets it from its
/// settings.
static ONLINE_ART: AtomicBool = AtomicBool::new(true);

pub fn set_online_art(on: bool) {
    ONLINE_ART.store(on, Ordering::Relaxed);
}

pub fn online_art() -> bool {
    ONLINE_ART.load(Ordering::Relaxed)
}
/// Cover "URLs" of local songs: this, then the song's path.
pub const COVER: &str = "local:";

/// A music folder as a path ("~/" is the home folder).
pub fn expand(dir: &str) -> PathBuf {
    match (dir.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(dir),
    }
}

/// Whether the service may play `path`: an existing song file (one of `EXTS`) whose real path
/// (links and `..` resolved) is inside the real path of one of `dirs`. Anything else a front end sends
/// as a local song is refused, so the service never opens a file outside the user's music folders.
pub fn inside<S: AsRef<str>>(path: &str, dirs: &[S]) -> bool {
    if path.is_empty() {
        return false;
    }
    let Ok(p) = std::fs::canonicalize(path) else { return false };
    if !(is_song(&p) && p.is_file()) {
        return false;
    }
    dirs.iter().map(|d| d.as_ref().trim()).filter(|d| !d.is_empty()).any(|d| std::fs::canonicalize(expand(d)).is_ok_and(|d| p.starts_with(&d)))
}

/// One of the formats played here (`EXTS`), by its extension.
pub fn is_song(p: &Path) -> bool {
    p.extension().and_then(|x| x.to_str()).is_some_and(|x| EXTS.contains(&x.to_lowercase().as_str()))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)?.flatten() {
        let p = e.path();
        // file_type does not follow links: a linked folder is skipped, so there are no loops
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = walk(&p, out);
        } else if is_song(&p) {
            out.push(p);
        }
    }
    Ok(())
}

/// The songs under `dir` as queue items, by artist then title. Blocking.
pub fn scan(dir: &str) -> Result<Value, String> {
    let mut files = vec![];
    walk(&expand(dir), &mut files).map_err(|e| format!("{dir}: {e}"))?;
    // reading tags is mostly waiting for the disk
    let size = files.len().div_ceil(8).max(1);
    let mut songs: Vec<Value> = std::thread::scope(|s| {
        let jobs: Vec<_> = files.chunks(size).map(|c| s.spawn(move || c.iter().filter_map(|p| song(p)).collect::<Vec<_>>())).collect();
        jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect()
    });
    let key = |x: &Value, k: &str| ytune_core::item::fold(x[k].as_str().unwrap_or(""));
    songs.sort_by_cached_key(|x| (key(x, "artist"), key(x, "title"), key(x, "path")));
    Ok(Value::Array(songs))
}

/// None: a broken file (an unfinished download), or a path that is not valid Unicode (it could not
/// be sent as JSON).
/// Lowercase extension of a path, for logs (never the path itself).
pub fn ext(path: &str) -> String {
    Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// Drops the path and the bare file name from an error text.
pub fn scrub(e: &str, path: &str) -> String {
    let e = e.replace(path, "<file>");
    match Path::new(path).file_name().and_then(|n| n.to_str()) {
        Some(n) if !n.is_empty() => e.replace(n, "<file>"),
        _ => e,
    }
}

fn song(p: &Path) -> Option<Value> {
    let path = p.to_str()?;
    let mut x = json!({ "kind": "song", "videoId": ytune_core::item::local_id(path), "path": path, "title": p.file_stem()?.to_str()?, "artist": "", "thumb": format!("{COVER}{path}") });
    let f = match Probe::open(p).map_err(|e| e.to_string()).and_then(|f| f.options(ParseOptions::new().read_cover_art(false)).read().map_err(|e| e.to_string())) {
        Ok(f) => f,
        Err(e) => {
            // never log paths or names: the extension is enough
            ytune_core::log::log("local-skip", json!({ "ext": ext(path), "e": scrub(&e, path) }));
            return None;
        }
    };
    let secs = f.properties().duration().as_secs_f64();
    if secs > 0.0 {
        x["duration"] = json!(format!("{}:{:02}", secs as u64 / 60, secs as u64 % 60));
    }
    if let Some(id) = yt_of(&f) {
        x["yt"] = json!(id);
    }
    if let Some(t) = f.primary_tag().or(f.first_tag()) {
        // both tags are there: it may be scrobbled and shown on Discord (item::listen_of)
        x["tagged"] = json!([ItemKey::TrackTitle, ItemKey::TrackArtist].iter().all(|k| t.get_string(*k).is_some_and(|v| !v.trim().is_empty())));
        for (k, tag) in [("title", ItemKey::TrackTitle), ("artist", ItemKey::TrackArtist), ("album", ItemKey::AlbumTitle), ("mbid", ItemKey::MusicBrainzRecordingId)] {
            if let Some(v) = t.get_string(tag).map(str::trim).filter(|v| !v.is_empty()) {
                x[k] = json!(v);
            }
        }
    }
    Some(x)
}

/// The songs of each music folder, one list per folder (what front ends show in Library > Local). A
/// folder that cannot be read gives no songs; only when none of them can is it an error. Blocking.
pub fn scan_all<S: AsRef<str>>(dirs: &[S]) -> Result<Value, String> {
    let mut err = None;
    let lists: Vec<Value> = dirs
        .iter()
        .map(|d| {
            scan(d.as_ref()).unwrap_or_else(|e| {
                err.get_or_insert(e);
                json!([])
            })
        })
        .collect();
    match err {
        Some(e) if lists.iter().all(|l| l.as_array().is_some_and(Vec::is_empty)) => Err(e),
        _ => Ok(Value::Array(lists)),
    }
}

/// What a folder is called on a scope pill: its last part ("~/Música" is "Música").
pub fn folder_name(d: &str) -> String {
    let p = Path::new(d.trim_end_matches(['/', '\\']));
    p.file_name().and_then(|n| n.to_str()).map(String::from).unwrap_or_else(|| d.to_string())
}

/// The scanned songs of the folders (`scan_all`), by folder and all together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Songs {
    /// per folder, in `local_dirs` order
    pub by_dir: Vec<Vec<Value>>,
    /// every folder together, by artist then title, each file once (folders may hold each other)
    pub all: Vec<Value>,
}

impl Songs {
    /// From `scan_all`'s answer: one list per folder.
    pub fn from_scan(v: &Value) -> Songs {
        let by_dir: Vec<Vec<Value>> = v.as_array().map(|a| a.iter().map(|d| d.as_array().cloned().unwrap_or_default()).collect()).unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        let mut all: Vec<Value> = by_dir.iter().flatten().filter(|x| seen.insert(x["videoId"].as_str().unwrap_or("").to_string())).cloned().collect();
        let key = |x: &Value, k: &str| ytune_core::item::fold(x[k].as_str().unwrap_or(""));
        all.sort_by_cached_key(|x| (key(x, "artist"), key(x, "title"), key(x, "path")));
        Songs { by_dir, all }
    }

    /// The songs of a scope (None: every folder).
    pub fn of(&self, scope: Option<usize>) -> &[Value] {
        match scope {
            Some(i) => self.by_dir.get(i).map(Vec::as_slice).unwrap_or(&[]),
            None => &self.all,
        }
    }

    /// The songs of a scope through the search (`rank`): whole-word matches first, else in order.
    pub fn search(&self, scope: Option<usize>, q: &str) -> Vec<Value> {
        let mut found: Vec<_> = self.of(scope).iter().filter_map(|x| Some((rank(x, q)?, x))).collect();
        found.sort_by_key(|(inside, _)| *inside);
        found.into_iter().map(|(_, x)| x.clone()).collect()
    }
}

/// Library > Local search: every word is in the title, artist or album. `None` is no match; songs where
/// a word only shows up inside another one ("lose" in "Closet") sort last.
pub fn rank(x: &Value, q: &str) -> Option<bool> {
    let s = |k: &str| x[k].as_str().unwrap_or("");
    let text = ytune_core::item::fold(&format!("{} {} {}", s("title"), s("artist"), s("album")));
    let mut inside = false;
    for w in ytune_core::item::fold(q).split_whitespace() {
        if !text.contains(w) {
            return None;
        }
        inside |= !text.match_indices(w).any(|(i, _)| !text[..i].ends_with(char::is_alphanumeric));
    }
    Some(inside)
}

/// The cover of a song: the picture embedded in it, else a picture in its folder (`FOLDER_ART`),
/// else (with `online_art`) one found online for its tags. Blocking (disk, maybe network).
/// A song with none at all gets the YTune logo (`NO_COVER`); Err only while an online lookup is
/// pending or failed, so the caller asks again later.
pub fn cover(path: &str, px: u32) -> Result<ytune_core::covers::Picture, String> {
    match own_cover(path, px) {
        Ok(Some(p)) => Ok(p),
        Ok(None) => ytune_core::covers::from_bytes(NO_COVER, px),
        Err(e) => Err(e),
    }
}

/// The YTune logo (site/art/logo-sing.svg, 256 px), for local songs without a cover.
pub const NO_COVER: &[u8] = include_bytes!("../assets/no-cover.png");

fn own_cover(path: &str, px: u32) -> Result<Option<ytune_core::covers::Picture>, String> {
    let Ok(f) = lofty::read_from_path(path) else { return Ok(None) };
    if let Some(pic) = f.tags().iter().flat_map(|t| t.pictures()).next() {
        if let Ok(p) = ytune_core::covers::from_bytes(pic.data(), px) {
            return Ok(Some(p));
        }
    }
    if let Some(p) = folder_art(Path::new(path)) {
        if let Ok(p) = std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| ytune_core::covers::from_bytes(&b, px)) {
            return Ok(Some(p));
        }
    }
    if !online_art() {
        return Ok(None);
    }
    // the video it came from, then MusicBrainz / Cover Art Archive
    if let Some(id) = yt_of(&f) {
        match ytune_core::coverart::youtube(&id) {
            Ok(Some(b)) => {
                if let Ok(p) = ytune_core::covers::from_thumb_bytes(&b, px) {
                    return Ok(Some(p));
                }
            }
            Ok(None) => {}
            Err(_) if px < ONLINE_WAIT_PX => return Err("cover pending".into()),
            Err(_) => {}
        }
    }
    let want = want_of(&f);
    let art = match ytune_core::coverart::cached(&want) {
        Some(a) => a,
        // the big cover (the playing song) waits for the answer; list thumbnails come later
        None if !want.usable() => None,
        // offline or failed: the logo for now
        None if px >= ONLINE_WAIT_PX => ytune_core::coverart::lookup(&want).unwrap_or(None),
        None => {
            ytune_core::coverart::lookup_later(want);
            return Err("cover pending".into());
        }
    };
    Ok(art.and_then(|a| ytune_core::covers::from_bytes(&a.bytes, px).ok()))
}

/// Covers this big (or bigger) are looked up online right away; smaller ones in the background.
const ONLINE_WAIT_PX: u32 = 200;

/// A picture next to the song that names the album (cover.jpg, Folder.png...).
pub fn folder_art(song: &Path) -> Option<PathBuf> {
    let dir = song.parent()?;
    let mut found: Vec<(usize, usize, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let p = e.path();
            let stem = p.file_stem()?.to_str()?.to_lowercase();
            let ext = p.extension()?.to_str()?.to_lowercase();
            Some((FOLDER_ART.iter().position(|n| *n == stem)?, ART_EXTS.iter().position(|x| *x == ext)?, p))
        })
        .collect();
    found.sort();
    found.into_iter().next().map(|(_, _, p)| p)
}

/// The YouTube video a file came from, when a tag links to it (yt-dlp writes the address into the
/// comment, purl, description or WOAS).
fn yt_of(f: &lofty::file::TaggedFile) -> Option<String> {
    f.tags().iter().flat_map(|t| t.items()).find_map(|i| i.value().text().or(i.value().locator()).and_then(ytune_core::item::yt_id_in))
}

/// What the online lookup sends of a song: its tags only.
fn want_of(f: &lofty::file::TaggedFile) -> ytune_core::coverart::Want {
    let t = f.primary_tag().or(f.first_tag());
    let g = |k: ItemKey| t.and_then(|t| t.get_string(k)).map(|v| v.trim().to_string()).unwrap_or_default();
    ytune_core::coverart::Want {
        artist: { let a = g(ItemKey::AlbumArtist); if a.is_empty() { g(ItemKey::TrackArtist) } else { a } },
        album: g(ItemKey::AlbumTitle),
        title: g(ItemKey::TrackTitle),
        release: g(ItemKey::MusicBrainzReleaseId).to_lowercase(),
        group: g(ItemKey::MusicBrainzReleaseGroupId).to_lowercase(),
    }
}

/// The public address of a song's online cover (for Discord), looking it up when needed: the
/// thumbnail of the YouTube video it names, else MusicBrainz / Cover Art Archive. None without
/// tags or with `online_art` off. Blocking.
pub fn art_url(path: &str) -> Option<String> {
    if !online_art() {
        return None;
    }
    let f = lofty::read_from_path(path).ok()?;
    if let Some(id) = yt_of(&f) {
        return Some(ytune_core::coverart::youtube_url(&id));
    }
    let want = want_of(&f);
    if !want.usable() {
        return None;
    }
    // a cover of its own is what the app shows; the same album's online one is close enough
    ytune_core::coverart::lookup(&want).ok().flatten().map(|a| a.url)
}

/// The lyrics of a local song, in `Api::lyrics`'s shape: the ones in its tags (synced when they
/// are LRC), else LRCLIB for its tags when `fallback` is on. Null when none. Blocking.
pub fn lyrics(x: &Value, fallback: bool) -> Result<Value, String> {
    let path = x["path"].as_str().unwrap_or("");
    if let Ok(f) = Probe::open(path).and_then(|p| p.options(ParseOptions::new().read_cover_art(false)).read()) {
        let text = f.tags().iter().find_map(|t| t.get_string(ItemKey::Lyrics).map(String::from)).unwrap_or_default();
        let l = embedded_lyrics(&text);
        if !l.is_null() {
            return Ok(l);
        }
    }
    let vid = x["videoId"].as_str().unwrap_or("");
    match ytune_core::item::listen_of(vid, x) {
        Some(t) if fallback => ytune_core::lrclib::fetch(vid, &ytune_core::lrclib::Query::from_track(&t)),
        _ => Ok(Value::Null),
    }
}

/// Lyrics text from a tag: LRC (synced) when it has time stamps, else plain lines.
pub fn embedded_lyrics(text: &str) -> Value {
    if text.trim().is_empty() {
        return Value::Null;
    }
    let lines = ytune_core::lrclib::parse_lrc(text);
    if lines.iter().any(|l| !l["t"].as_str().unwrap_or("").is_empty()) {
        return json!({ "synced": true, "lines": lines, "source": "", "provider": "file" });
    }
    let lines: Vec<Value> = text.trim().lines().map(|l| json!({ "t": l.trim_end(), "ms": null })).collect();
    json!({ "synced": false, "lines": lines, "source": "", "provider": "file" })
}

pub fn start(emit: Emit) -> PlayerHandle {
    let (tx, rx) = mpsc::channel::<PCmd>();
    std::thread::Builder::new().name("ytune-local-player".into()).spawn(move || run(rx, emit)).expect("local player thread");
    PlayerHandle::new(Box::new(move |c| tx.send(c).is_ok()))
}

#[derive(Default)]
struct Local {
    out: Option<rodio::MixerDeviceSink>,
    /// the output reported an error: opened again for the next song
    broken: Arc<AtomicBool>,
    song: Option<rodio::Player>,
    id: String,
    dur: f64,
    vol: f32,
    muted: bool,
}

fn run(rx: mpsc::Receiver<PCmd>, emit: Emit) {
    let mut l = Local { vol: 1.0, ..Default::default() };
    loop {
        // paused or nothing loaded: sleep until a command
        let c = if l.song.as_ref().is_some_and(|s| !s.is_paused()) {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Ok(c) => Some(c),
                Err(_) => return,
            }
        } else {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        };
        match c {
            Some(PCmd::Shutdown) => return,
            Some(c) => l.handle(c, &emit),
            None => {}
        }
        if let Some(s) = &l.song {
            let state = if s.empty() { 0 } else if s.is_paused() { 2 } else { 1 };
            let t = if state == 0 { l.dur } else { s.get_pos().as_secs_f64() };
            emit(json!({ "ev": "yt-time", "p": { "id": l.id, "t": t, "d": l.dur, "s": state, "ad": false } }));
        }
    }
}

/// The decoder of a song: Ogg Opus through `crate::opus`, the rest through rodio.
fn decoder(p: &Path) -> Result<Box<dyn Source + Send>, String> {
    if crate::opus::is_ogg_opus(p) {
        return crate::opus::OpusSource::open(p).map(|s| Box::new(s) as Box<dyn Source + Send>);
    }
    let f = std::fs::File::open(p).map_err(|e| e.to_string())?;
    rodio::Decoder::try_from(f).map(|s| Box::new(s) as Box<dyn Source + Send>).map_err(|e| e.to_string())
}

impl Local {
    fn handle(&mut self, c: PCmd, emit: &Emit) {
        match c {
            PCmd::Load(id) | PCmd::Reload(id) => self.load(id, emit),
            PCmd::Cmd(c) => match op_of(&c) {
                "pauseVideo" => self.song.iter().for_each(|s| s.pause()),
                "playVideo" => self.song.iter().for_each(|s| s.play()),
                "seek" => {
                    if let (Some(s), Some(t)) = (&self.song, num_after(&c, "t:")) {
                        if let Err(e) = s.try_seek(Duration::from_secs_f64(t.max(0.0))) {
                            ytune_core::log::log("error", json!({ "where": "local-seek", "e": e.to_string() }));
                        }
                    }
                }
                "setVolume" => {
                    self.vol = num_after(&c, "args:").unwrap_or(100.0) as f32 / 100.0;
                    self.apply_volume();
                }
                op @ ("mute" | "unMute") => {
                    self.muted = op == "mute";
                    self.apply_volume();
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn apply_volume(&self) {
        if let Some(s) = &self.song {
            s.set_volume(if self.muted { 0.0 } else { self.vol });
        }
    }

    /// `id`: the path, with "&t=<seconds>s" to start there (as the web player's).
    fn load(&mut self, id: String, emit: &Emit) {
        self.song = None;
        let at = id.rsplit_once("&t=").and_then(|(p, t)| Some((p.to_string(), t.strip_suffix('s')?.parse::<u64>().ok()?)));
        let (id, at) = at.unwrap_or((id, 0));
        self.id = id;
        if self.broken.swap(false, Ordering::Relaxed) {
            self.out = None;
        }
        if self.out.is_none() {
            match self.open() {
                Ok(o) => self.out = Some(o),
                Err(e) => return emit(json!({ "ev": "tui-player-error", "p": { "e": e } })),
            }
        }
        let Some(out) = &self.out else { return };
        match decoder(Path::new(&self.id)) {
            Ok(src) => {
                self.dur = src.total_duration().map(|d| d.as_secs_f64()).unwrap_or(0.0);
                let s = rodio::Player::connect_new(out.mixer());
                s.set_volume(if self.muted { 0.0 } else { self.vol });
                s.append(src);
                if at > 0 {
                    let _ = s.try_seek(Duration::from_secs(at));
                }
                self.song = Some(s);
            }
            Err(e) => {
                ytune_core::log::log("error", json!({ "where": "local-load", "ext": ext(&self.id), "e": scrub(&e, &self.id) }));
                emit(json!({ "ev": "yt-error", "p": { "id": self.id } }));
            }
        }
    }

    fn open(&self) -> Result<rodio::MixerDeviceSink, String> {
        let broken = self.broken.clone();
        // rodio's own error callback prints over the terminal UI
        let on_err = move |e: rodio::cpal::Error| {
            ytune_core::log::log("error", json!({ "where": "local-audio", "e": e.to_string() }));
            broken.store(true, Ordering::Relaxed);
        };
        let mut o = rodio::DeviceSinkBuilder::from_default_device().and_then(|b| b.with_error_callback(on_err).open_stream()).map_err(|e| e.to_string())?;
        o.log_on_drop(false);
        Ok(o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn songs_by_scope_search_and_names() {
        let f = |n: &str, a: &str| json!({ "videoId": format!("local-{n}"), "title": n, "artist": a, "path": format!("/m/{n}") });
        let s = Songs::from_scan(&json!([[f("b", "Zed"), f("a", "Ann")], [f("c", "Bo"), f("a", "Ann")], "bad"]));
        let titles = |v: &[Value]| v.iter().map(|x| x["title"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(titles(s.of(None)), ["a", "c", "b"], "each file once, by artist");
        assert_eq!(titles(s.of(Some(1))), ["c", "a"]);
        assert!(s.of(Some(2)).is_empty() && s.of(Some(9)).is_empty());
        assert_eq!(titles(&s.search(None, "ann")), ["a"]);
        assert_eq!(titles(&s.search(Some(0), "")), ["b", "a"]);
        assert!(s.search(Some(1), "zed").is_empty());
        assert_eq!(folder_name("/home/u/Music/"), "Music");
        assert_eq!(folder_name("~/Música"), "Música");
        assert_eq!(folder_name("/"), "/");
    }

    #[test]
    fn opus_is_a_song_and_covers_come_from_the_folder() {
        assert!(is_song(Path::new("/m/a.opus")) && is_song(Path::new("/m/a.OPUS")) && !is_song(Path::new("/m/a.mid")));
        let d = std::env::temp_dir().join(format!("ytune-folderart-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let song = d.join("x.wav");
        std::fs::write(&song, wav()).unwrap();
        assert_eq!(folder_art(&song), None);
        std::fs::write(d.join("notes.jpg"), b"x").unwrap();
        std::fs::write(d.join("Front.PNG"), b"x").unwrap();
        assert_eq!(folder_art(&song).unwrap().file_name().unwrap(), "Front.PNG");
        std::fs::write(d.join("folder.jpg"), b"x").unwrap();
        std::fs::write(d.join("cover.webp"), b"x").unwrap();
        assert_eq!(folder_art(&song).unwrap().file_name().unwrap(), "cover.webp", "cover first");
        // no picture in the file, a broken one in the folder, nothing asked online: the logo
        set_online_art(false);
        let logo = ytune_core::covers::from_bytes(NO_COVER, 64).unwrap();
        assert_eq!(cover(song.to_str().unwrap(), 64).unwrap().rgba, logo.rgba);
        assert_eq!(cover("/no/such/file.mp3", 64).unwrap().rgba, logo.rgba);
        set_online_art(true);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn lyrics_from_the_tags() {
        let l = embedded_lyrics("[00:01.00]one
[00:02.50]two
");
        assert_eq!((l["synced"].clone(), l["lines"][1]["ms"].clone(), l["provider"].clone()), (json!(true), json!(2500), json!("file")));
        let p = embedded_lyrics("first line
second
");
        assert_eq!((p["synced"].clone(), p["lines"].as_array().unwrap().len()), (json!(false), 2));
        assert!(embedded_lyrics("  
").is_null());
        // a file with neither lyrics nor tags: nothing (and nothing asked online)
        let x = json!({ "videoId": "local-00", "path": "/no/such/file.mp3", "title": "file" });
        assert_eq!(lyrics(&x, true), Ok(Value::Null));
    }

    #[test]
    fn scan_all_keeps_folders_apart_and_fails_only_when_none_reads() {
        let d = std::env::temp_dir().join(format!("ytune-scanall-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("x.wav"), wav()).unwrap();
        let ds = d.to_str().unwrap().to_string();
        let v = scan_all(&[ds, "/no/such/dir/ytune".to_string()]).unwrap();
        assert_eq!((v[0].as_array().unwrap().len(), v[1].as_array().unwrap().len()), (1, 0));
        assert!(scan_all(&["/no/such/dir/ytune"]).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// One second of silence: 8 kHz, mono, 8 bit.
    fn wav() -> Vec<u8> {
        let n = 8000u32;
        let mut b = b"RIFF".to_vec();
        b.extend((36 + n).to_le_bytes());
        b.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        b.extend(8000u32.to_le_bytes());
        b.extend(8000u32.to_le_bytes());
        b.extend(b"\x01\0\x08\0data");
        b.extend(n.to_le_bytes());
        b.resize(b.len() + n as usize, 128);
        b
    }

    #[test]
    fn scans_folders_and_searches() {
        let d = std::env::temp_dir().join(format!("ytune-local-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("Beta Canção.wav"), wav()).unwrap();
        std::fs::write(d.join("sub/Alpha.WAV"), wav()).unwrap();
        // a broken song and a file of another kind are left out
        std::fs::write(d.join("Gamma.m4a"), b"nope").unwrap();
        std::fs::write(d.join("cover.jpg"), b"x").unwrap();
        let v = scan(d.to_str().unwrap()).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        let titles: Vec<&str> = v.as_array().unwrap().iter().map(|x| x["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["Alpha", "Beta Canção"]);
        assert_eq!(v[0]["duration"], "0:01");
        assert!(ytune_core::item::is_local(&v[0]) && v[0]["path"].as_str().unwrap().ends_with("Alpha.WAV"));
        assert!(!v[0]["videoId"].as_str().unwrap().contains("Alpha"), "the id never tells the path");
        assert_ne!(v[0]["tagged"], true, "the title is only the file name");
        assert_eq!((rank(&v[1], "cancao BETA"), rank(&v[1], "beta gamma")), (Some(false), None));
        let r = |t: &str, q: &str| rank(&serde_json::json!({ "title": t, "artist": "Eminem" }), q);
        assert_eq!((r("Lose Yourself", "eminem lose"), r("Cleanin' Out My Closet", "eminem lose")), (Some(false), Some(true)));
        assert_eq!(r("恋愛サーキュレーション", "サーキュ"), Some(true));
        assert!(scan("/no/such/folder").is_err());
    }

    #[test]
    fn plays_only_songs_inside_the_folder() {
        let base = std::env::temp_dir().join(format!("ytune-inside-{}", std::process::id()));
        let (music, other) = (base.join("Music"), base.join("Other"));
        std::fs::create_dir_all(music.join("sub")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        for f in [music.join("sub/a.mp3"), music.join("notes.txt"), other.join("b.mp3")] {
            std::fs::write(f, b"x").unwrap();
        }
        let s = |p: &Path| p.to_str().unwrap().to_string();
        let dir = [s(&music)];
        assert!(inside(&s(&music.join("sub/a.mp3")), &dir));
        assert!(inside(&s(&music.join("sub/a.mp3")), &[format!("{}/", dir[0])]), "a trailing slash is the same folder");
        assert!(!inside(&s(&other.join("b.mp3")), &dir), "another folder");
        assert!(!inside(&s(&music.join("sub/../../Other/b.mp3")), &dir), "out through ..");
        assert!(!inside(&s(&music.join("notes.txt")), &dir), "not a song");
        assert!(!inside(&s(&music.join("sub/none.mp3")), &dir), "missing");
        assert!(!inside(&s(&music.join("sub")), &dir), "a folder");
        assert!(!inside(&s(&music.join("sub/a.mp3")), &[] as &[&str]), "no folder: nothing plays");
        // a folder whose name starts like the music folder's is not inside it
        std::fs::create_dir_all(base.join("Music2")).unwrap();
        std::fs::write(base.join("Music2/c.mp3"), b"x").unwrap();
        assert!(!inside(&s(&base.join("Music2/c.mp3")), &dir));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(other.join("b.mp3"), music.join("link.mp3")).unwrap();
            assert!(!inside(&s(&music.join("link.mp3")), &dir), "a link out of the folder");
        }
        // several folders: inside any of them, nothing else
        let two = [s(&music), s(&other)];
        assert!(inside(&s(&other.join("b.mp3")), &two) && inside(&s(&music.join("sub/a.mp3")), &two));
        assert!(!inside(&s(&base.join("Music2/c.mp3")), &two));
        assert!(!inside(&s(&music.join("sub/../../Music2/c.mp3")), &two), "out through .. from either");
        assert!(inside(&s(&other.join("b.mp3")), &["", "  ", s(&other).as_str()]), "blank entries are skipped");
        assert!(!inside(&s(&other.join("b.mp3")), &["/no/such/folder"]));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("Music2"), music.join("linkdir")).unwrap();
            assert!(!inside(&s(&music.join("linkdir/c.mp3")), &two), "a linked folder out of every folder");
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
}
