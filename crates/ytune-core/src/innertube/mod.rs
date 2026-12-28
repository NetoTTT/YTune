// Blocking InnerTube client (music.youtube.com/youtubei/v1, WEB_REMIX). Requests carry the cookie
// jar + SAPISIDHASH when signed in.
#[cfg(feature = "diag")]
mod diagx;
pub mod parse;
pub mod playlist;

/// A new diagnostic request id (0 in builds without the `diag` feature).
pub fn diag_next_id() -> u64 {
    #[cfg(feature = "diag")]
    if crate::diag::on() {
        return diagx::next_id();
    }
    0
}

/// Tags every InnerTube request this thread makes from now on with `id` (`it-req` "parent"), so a
/// caller's own event (`svc-fetch`, `tui-fetch`) joins the requests it caused. No-op without `diag`.
pub fn diag_set_parent(id: u64) {
    #[cfg(feature = "diag")]
    diagx::set_parent(id);
    let _ = id;
}

/// Current observed cookie-jar generation (diag builds; 0 otherwise).
pub fn diag_jar_gen() -> u64 {
    #[cfg(feature = "diag")]
    return diagx::jar_gen();
    #[allow(unreachable_code)]
    0
}

use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ORIGIN: &str = "https://music.youtube.com";

// Hard-coded values that age. Review when YouTube starts refusing or degrading requests:
// MOBILE_VERSION (ANDROID_MUSIC client), UA (desktop browser, current stable Edge/Chrome),
// KNOWN_VERSION (WEB_REMIX fallback) and the search filter params in search_params().
const MOBILE_VERSION: &str = "7.27.52";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0";

/// Last WEB_REMIX version known to work: used only when neither the player page, the site nor the
/// saved copy gave one. A made-up version (e.g. today's date) makes YouTube answer signed-in
/// requests (library, liked songs, playlists) with empty pages while anonymous ones still work.
const KNOWN_VERSION: &str = "1.20261213.16.00";
/// Between two failed tries to read the version from the site.
const PROBE_EVERY: Duration = Duration::from_secs(600);
static PROBED: Mutex<Option<Instant>> = Mutex::new(None);
static SAVED: Mutex<Option<String>> = Mutex::new(None);
/// Last WEB (www.youtube.com) version known to work, for `ai_made` when the site gave none.
const KNOWN_WEB_VERSION: &str = "2.20261222.00.00";
/// WEB version read from www.youtube.com and when it was last tried.
static WEB_VERSION: Mutex<(Option<String>, Option<Instant>)> = Mutex::new((None, None));

fn version_file() -> std::path::PathBuf {
    crate::paths::data_dir().join("client_version.txt")
}

/// A WEB_REMIX version as the page reports it: "1.YYYYMMDD.NN.NN".
fn valid_version(v: &str) -> bool {
    valid_version_of(v, "1.")
}

/// A WEB version as the page reports it: "2.YYYYMMDD.NN.NN".
fn valid_web_version(v: &str) -> bool {
    valid_version_of(v, "2.")
}

fn valid_version_of(v: &str, major: &str) -> bool {
    v.starts_with(major) && v.len() <= 24 && v.split('.').count() == 4 && v.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// The version inside a page's ytcfg (`"INNERTUBE_CLIENT_VERSION":"1.2026…"`), if `ok` accepts it.
fn version_in_page_by(html: &str, ok: fn(&str) -> bool) -> Option<String> {
    let key = "\"INNERTUBE_CLIENT_VERSION\":\"";
    let at = html.find(key)? + key.len();
    let v = &html[at..at + html[at..].find('"')?];
    ok(v).then(|| v.to_string())
}

/// The WEB_REMIX version inside the music.youtube.com page.
fn version_in_page(html: &str) -> Option<String> {
    version_in_page_by(html, valid_version)
}

/// Client context reported by the player page's `ytcfg` (preferred over the built-in fallback).
#[derive(Default, Clone, Debug)]
pub struct YtCfg {
    pub client_version: Option<String>,
    pub visitor_data: Option<String>,
    pub hl: Option<String>,
    pub gl: Option<String>,
}

/// A language or region code as ytcfg reports it ("pt-BR", "en", "US"): short, alnum, '-' or '_'.
fn valid_code(v: &str) -> bool {
    (2..=12).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl YtCfg {
    /// Takes the fields of a `yt-cfg` message (`clientVersion`, `visitorData`, `hl`, `gl`); a missing
    /// or invalid field keeps the old value.
    pub fn merge(&mut self, p: &Value) {
        let s = |k: &str| p[k].as_str().map(String::from);
        let code = |k: &str| p[k].as_str().filter(|v| valid_code(v)).map(String::from);
        self.client_version = s("clientVersion").or(self.client_version.take());
        self.visitor_data = s("visitorData").or(self.visitor_data.take());
        self.hl = code("hl").or(self.hl.take());
        self.gl = code("gl").or(self.gl.take());
    }

    /// hl and gl for a request: the page's, else the app language and BR.
    pub fn hl_gl(&self) -> (String, String) {
        (self.hl.clone().unwrap_or_else(crate::i18n::hl), self.gl.clone().unwrap_or_else(|| "BR".into()))
    }
}

/// Cheap to clone; shared by worker threads.
#[derive(Clone)]
pub struct Api {
    agent: ureq::Agent,
    pub cfg: Arc<Mutex<YtCfg>>,
    /// Google cookies (name -> value). Empty = anonymous.
    pub cookies: Arc<Mutex<HashMap<String, String>>>,
}

fn hash(ts: u64, sid: &str) -> String {
    hex::encode(Sha1::digest(format!("{ts} {sid} {ORIGIN}").as_bytes()))
}

fn auth_header(c: &HashMap<String, String>) -> Option<String> {
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let s3 = c.get("__Secure-3PAPISID").or(c.get("SAPISID"))?;
    let mut h = format!("SAPISIDHASH {ts}_{}", hash(ts, c.get("SAPISID").unwrap_or(s3)));
    if let Some(s1) = c.get("__Secure-1PAPISID") {
        h += &format!(" SAPISID1PHASH {ts}_{}", hash(ts, s1));
    }
    h += &format!(" SAPISID3PHASH {ts}_{}", hash(ts, s3));
    Some(h)
}

/// Percent-encodes a query value (form style: unreserved bytes kept, the rest as %XX).
fn query_escape(v: &str) -> String {
    let mut o = String::with_capacity(v.len());
    for b in v.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

/// URL part of a continuation request (the token also goes in the body).
fn cont_query(token: &str) -> String {
    let t = query_escape(token);
    format!("&ctoken={t}&continuation={t}&type=next")
}

/// Search params as built by ytmusicapi.
fn search_params(filter: &str) -> Option<&'static str> {
    Some(match filter {
        "songs" => "EgWKAQIIAWoMEA4QChADEAQQCRAF",
        "videos" => "EgWKAQIQAWoMEA4QChADEAQQCRAF",
        "albums" => "EgWKAQIYAWoMEA4QChADEAQQCRAF",
        "artists" => "EgWKAQIgAWoMEA4QChADEAQQCRAF",
        "playlists" => "EgWKAQIoAWoMEA4QChADEAQQCRAF",
        _ => return None,
    })
}

impl Api {
    pub fn new(agent: ureq::Agent) -> Self {
        Api { agent, cfg: Default::default(), cookies: Default::default() }
    }

    /// The page's version when known; else the site's (read once, anonymously), the saved one, or
    /// KNOWN_VERSION. Never a made-up one.
    fn client_version(&self, cfg: &YtCfg) -> String {
        if let Some(v) = cfg.client_version.as_deref().filter(|v| valid_version(v)) {
            Self::save_version(v);
            return v.to_string();
        }
        if let Some(v) = self.probe_version() {
            self.cfg.lock().unwrap().client_version.get_or_insert_with(|| v.clone());
            Self::save_version(&v);
            return v;
        }
        let saved = if cfg!(test) { None } else { std::fs::read_to_string(version_file()).ok() };
        saved.map(|s| s.trim().to_string()).filter(|v| valid_version(v)).unwrap_or_else(|| KNOWN_VERSION.into())
    }

    /// Reads the version from music.youtube.com (no cookies); at most once per PROBE_EVERY.
    fn probe_version(&self) -> Option<String> {
        if cfg!(test) {
            return None;
        }
        {
            let mut at = PROBED.lock().unwrap();
            if at.is_some_and(|t| t.elapsed() < PROBE_EVERY) {
                return None;
            }
            *at = Some(Instant::now());
        }
        let mut resp = self.agent.get(ORIGIN).header("User-Agent", UA).header("Accept-Language", "en").call().ok()?;
        let html = resp.body_mut().with_config().limit(8 << 20).read_to_string().ok()?;
        let v = version_in_page(&html);
        crate::log::log("client-version", json!({ "from": "site", "ok": v.is_some() }));
        v
    }

    /// WEB version for `ai_made`: read once from www.youtube.com (no cookies, retried at most
    /// once per PROBE_EVERY), else KNOWN_WEB_VERSION. Never a made-up one.
    fn web_version(&self) -> String {
        if cfg!(test) {
            return KNOWN_WEB_VERSION.into();
        }
        {
            let mut w = WEB_VERSION.lock().unwrap();
            if let Some(v) = &w.0 {
                return v.clone();
            }
            if w.1.is_some_and(|t| t.elapsed() < PROBE_EVERY) {
                return KNOWN_WEB_VERSION.into();
            }
            w.1 = Some(Instant::now());
        }
        let v = (|| {
            let mut resp = self.agent.get("https://www.youtube.com/").header("User-Agent", UA).header("Accept-Language", "en").call().ok()?;
            let html = resp.body_mut().with_config().limit(8 << 20).read_to_string().ok()?;
            version_in_page_by(&html, valid_web_version)
        })();
        crate::log::log("client-version", json!({ "from": "www", "ok": v.is_some() }));
        match v {
            Some(v) => WEB_VERSION.lock().unwrap().0.insert(v).clone(),
            None => KNOWN_WEB_VERSION.into(),
        }
    }

    /// Keeps the last good version for the next start (written only when it changes).
    fn save_version(v: &str) {
        if cfg!(test) {
            return;
        }
        let mut saved = SAVED.lock().unwrap();
        if saved.as_deref() != Some(v) {
            *saved = Some(v.to_string());
            let _ = std::fs::write(version_file(), v);
        }
    }

    pub fn call(&self, endpoint: &str, body: Value) -> Result<Value, String> {
        self.call_q(endpoint, body, "")
    }

    /// `extra_query` is appended to the URL (legacy continuation tokens go there too).
    pub fn call_q(&self, endpoint: &str, mut body: Value, extra_query: &str) -> Result<Value, String> {
        let cfg = self.cfg.lock().unwrap().clone();
        let mut client = json!({
            "clientName": "WEB_REMIX",
            "clientVersion": self.client_version(&cfg),
            "hl": cfg.hl_gl().0,
            "gl": cfg.hl_gl().1,
        });
        if let Some(v) = &cfg.visitor_data {
            client["visitorData"] = json!(v);
        }
        body["context"] = json!({ "client": client, "user": {} });
        let mut req = self
            .agent
            .post(&format!("{ORIGIN}/youtubei/v1/{endpoint}?alt=json&prettyPrint=false{extra_query}"))
            .header("Origin", ORIGIN)
            .header("X-Origin", ORIGIN)
            .header("User-Agent", UA);
        if let Some(v) = &cfg.visitor_data {
            req = req.header("X-Goog-Visitor-Id", v);
        }
        let cookies = self.cookies.lock().unwrap().clone();
        #[cfg(feature = "diag")]
        let dg = diagx::Req::start(endpoint, "WEB_REMIX", &body, extra_query, &cfg, Some(&cookies));
        if !cookies.is_empty() {
            let c = cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
            req = req.header("Cookie", &c).header("X-Goog-AuthUser", "0");
            if let Some(a) = auth_header(&cookies) {
                req = req.header("Authorization", &a);
            }
        }
        let mut resp = match req.send_json(&body) {
            Ok(r) => r,
            Err(e) => {
                #[cfg(feature = "diag")]
                if let Some(d) = dg {
                    let (st, k) = diagx::err_kind(&e);
                    d.fail(st, k);
                }
                return Err(e.to_string());
            }
        };
        let v: Value = match resp.body_mut().with_config().limit(32 << 20).read_json() {
            Ok(v) => v,
            Err(e) => {
                #[cfg(feature = "diag")]
                if let Some(d) = dg {
                    d.fail(Some(200), if e.to_string().to_ascii_lowercase().contains("limit") { "body-limit" } else { "json" });
                }
                return Err(e.to_string());
            }
        };
        #[cfg(feature = "diag")]
        if let Some(d) = dg {
            d.done(&v);
        }
        // Anonymous continuations come back empty without a visitor id: keep the first one we get.
        if cfg.visitor_data.is_none() {
            if let Some(vd) = v["responseContext"]["visitorData"].as_str() {
                let mut c = self.cfg.lock().unwrap();
                c.visitor_data.get_or_insert_with(|| vd.to_string());
                #[cfg(feature = "diag")]
                diagx::cfg_seen(&c, "response");
            }
        }
        Ok(v)
    }

    /// Home page shelves: [{title, type: cards|rows, items}]. Anonymous home sends only a couple of
    /// shelves per page, so up to `pages` section continuations are followed.
    pub fn home(&self, pages: usize) -> Result<Vec<Value>, String> {
        let raw = self.call("browse", json!({ "browseId": "FEmusic_home" }))?;
        let (mut out, mut tok) = parse::sections(&raw);
        for _page in 0..pages {
            let Some(t) = tok.take() else { break };
            let q = cont_query(&t);
            match self.call_q("browse", json!({ "continuation": t }), &q) {
                Ok(raw) => {
                    let (more, next) = parse::sections(&raw);
                    #[cfg(feature = "diag")]
                    diagx::continuation("browse", _page + 1, &t, more.len(), next.is_some(), None);
                    out.extend(more);
                    tok = next;
                }
                Err(_e) => {
                    #[cfg(feature = "diag")]
                    diagx::continuation("browse", _page + 1, &t, 0, false, Some("err"));
                    break;
                }
            }
        }
        #[cfg(feature = "diag")]
        if out.is_empty() {
            diagx::empty("home", Some("FEmusic_home"), Some(&raw), 0, 0);
        }
        Ok(out)
    }

    /// Search shelves; `filter` = None (all) or songs | videos | albums | artists | playlists.
    pub fn search(&self, q: &str, filter: Option<&str>) -> Result<Vec<Value>, String> {
        let q: String = q.chars().take(200).collect();
        let mut body = json!({ "query": q });
        if let Some(p) = filter.and_then(search_params) {
            body["params"] = json!(p);
        }
        let raw = self.call("search", body)?;
        Ok(arr(parse::shelves(&raw)["shelves"].take()))
    }

    /// Search suggestions for what is being typed (plain strings, up to 8).
    pub fn suggest(&self, q: &str) -> Result<Vec<String>, String> {
        let q: String = q.chars().take(120).collect();
        let raw = self.call("music/get_search_suggestions", json!({ "input": q }))?;
        Ok(parse::suggestions(&raw).as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default())
    }

    /// Next page of a long list (search results, playlist tracks, library grids).
    pub fn more(&self, endpoint: &str, token: &str) -> Result<Value, String> {
        if endpoint != "browse" && endpoint != "search" {
            return Err("invalid endpoint".into());
        }
        let q = cont_query(token);
        let raw = self.call_q(endpoint, json!({ "continuation": token }), &q)?;
        let m = parse::more(&raw);
        #[cfg(feature = "diag")]
        diagx::continuation(endpoint, 0, token, m["items"].as_array().map(|a| a.len()).unwrap_or(0), m["continuation"].is_string() || m["cont"].is_string(), None);
        Ok(m)
    }

    /// Lyrics browse id of a track (the "Letra" tab of `next`), None when it has no lyrics.
    pub fn lyrics_id(&self, video_id: &str) -> Result<Option<String>, String> {
        let raw = self.call("next", json!({ "videoId": video_id, "isAudioOnly": true }))?;
        Ok(parse::lyrics_id(&raw))
    }

    /// Lyrics exactly as YouTube Music returns them: synced lines (mobile client, with cue times)
    /// when available, else plain text. {synced, lines:[{t, ms}], source} or Null.
    pub fn lyrics(&self, browse_id: &str) -> Result<Value, String> {
        if !browse_id.starts_with("MPLYt") {
            return Err("invalid lyrics id".into());
        }
        match self.call_mobile("browse", json!({ "browseId": browse_id })) {
            Ok(raw) => {
                let l = parse::timed_lyrics(&raw);
                if !l.is_null() {
                    return Ok(l);
                }
            }
            Err(e) => crate::log::log("error", json!({ "where": "lyrics-mobile", "e": e })),
        }
        let raw = self.call("browse", json!({ "browseId": browse_id }))?;
        let p = parse::lyrics(&raw);
        if p.is_null() {
            return Ok(Value::Null);
        }
        let lines: Vec<Value> = p["text"].as_str().unwrap_or("").lines().map(|l| json!({ "t": l, "ms": null })).collect();
        Ok(json!({ "synced": false, "lines": lines, "source": p["source"] }))
    }

    /// Lyrics of a track: YouTube Music first; when it has none and `fallback` is on, LRCLIB
    /// (crate::lrclib, cached per video id). A YouTube Music error still tries LRCLIB and is
    /// returned only when LRCLIB has nothing either.
    pub fn lyrics_for(&self, video_id: &str, track: &crate::scrobble::Track, fallback: bool) -> Result<Value, String> {
        let ytm = match self.lyrics_id(video_id) {
            Ok(Some(id)) => self.lyrics(&id),
            Ok(None) => Ok(Value::Null),
            Err(e) => Err(e),
        };
        if !fallback || matches!(&ytm, Ok(v) if !v.is_null()) {
            return ytm;
        }
        match crate::lrclib::fetch(video_id, &crate::lrclib::Query::from_track(track)) {
            Ok(v) if !v.is_null() => Ok(v),
            Ok(_) => ytm,
            Err(e) => {
                crate::log::log("error", json!({ "where": "lyrics-lrclib", "e": e }));
                ytm
            }
        }
    }

    /// Anonymous call as the YouTube Music Android client (the only one that returns lyric cue times).
    fn call_mobile(&self, endpoint: &str, mut body: Value) -> Result<Value, String> {
        let (hl, gl) = self.cfg.lock().unwrap().hl_gl();
        body["context"] = json!({ "client": { "clientName": "ANDROID_MUSIC", "clientVersion": MOBILE_VERSION,
            "androidSdkVersion": 34, "hl": hl, "gl": gl }, "user": {} });
        let ua = format!("com.google.android.apps.youtube.music/{MOBILE_VERSION} (Linux; U; Android 14) gzip");
        #[cfg(feature = "diag")]
        let dg = diagx::Req::start(endpoint, "ANDROID_MUSIC", &body, "", &YtCfg { client_version: Some(MOBILE_VERSION.into()), visitor_data: None, hl: None, gl: None }, None);
        let sent = self.agent.post(&format!("{ORIGIN}/youtubei/v1/{endpoint}?alt=json&prettyPrint=false")).header("User-Agent", &ua).send_json(&body);
        let mut resp = match sent {
            Ok(r) => r,
            Err(e) => {
                #[cfg(feature = "diag")]
                if let Some(d) = dg {
                    let (st, k) = diagx::err_kind(&e);
                    d.fail(st, k);
                }
                return Err(e.to_string());
            }
        };
        let r: Result<Value, String> = resp.body_mut().with_config().limit(32 << 20).read_json().map_err(|e| e.to_string());
        #[cfg(feature = "diag")]
        if let Some(d) = dg {
            match &r {
                Ok(v) => d.done(v),
                Err(_) => d.fail(Some(200), "json"),
            }
        }
        r
    }

    /// Queue from `next`: track radio (RDAMVM<id>) or a playlist. Returns {queue, continuation}.
    pub fn next(&self, video_id: Option<&str>, playlist_id: Option<&str>, cont: Option<&str>) -> Result<Value, String> {
        let mut body = json!({ "isAudioOnly": true, "enablePersistentPlaylistPanel": true });
        match (video_id, playlist_id) {
            (_, Some(pl)) => body["playlistId"] = json!(pl),
            (Some(v), None) => body["playlistId"] = json!(format!("RDAMVM{v}")),
            (None, None) => return Err("videoId or playlistId required".into()),
        }
        if let Some(v) = video_id {
            body["videoId"] = json!(v);
        }
        if let Some(c) = cont {
            body["continuation"] = json!(c);
        }
        let raw = self.call("next", body)?;
        Ok(parse::next_info(&raw))
    }

    /// Whether YouTube labels `video_id` "Made with AI" (see `parse::ai_made`): one anonymous
    /// YouTube (WEB client) `next`, as YouTube Music's own answers carry no such marker.
    pub fn ai_made(&self, video_id: &str) -> Result<bool, String> {
        let hl = self.cfg.lock().unwrap().hl.clone().unwrap_or_else(|| crate::i18n::hl());
        let ver = self.web_version();
        let body = json!({ "videoId": video_id, "context": { "client": {
            "clientName": "WEB", "clientVersion": ver, "hl": hl, "gl": "US" } } });
        #[cfg(feature = "diag")]
        let dg = diagx::Req::start("next", "WEB", &body, "", &YtCfg { client_version: Some(ver.clone()), visitor_data: None, hl: Some(hl.clone()), gl: Some("US".into()) }, None);
        let sent = self.agent.post("https://www.youtube.com/youtubei/v1/next?prettyPrint=false").header("Origin", "https://www.youtube.com").header("User-Agent", UA).send_json(&body);
        let mut resp = match sent {
            Ok(r) => r,
            Err(e) => {
                #[cfg(feature = "diag")]
                if let Some(d) = dg {
                    let (st, k) = diagx::err_kind(&e);
                    d.fail(st, k);
                }
                return Err(e.to_string());
            }
        };
        let v: Value = match resp.body_mut().with_config().limit(32 << 20).read_json() {
            Ok(v) => v,
            Err(e) => {
                #[cfg(feature = "diag")]
                if let Some(d) = dg {
                    d.fail(Some(200), "json");
                }
                return Err(e.to_string());
            }
        };
        #[cfg(feature = "diag")]
        if let Some(d) = dg {
            d.done(&v);
        }
        if v["engagementPanels"].is_null() && v["contents"].is_null() {
            return Err("empty answer".into());
        }
        Ok(parse::ai_made(&v))
    }

    /// like / dislike / removelike (YTM: dislike also takes the track out of recommendations).
    pub fn rate(&self, video_id: &str, action: &str) -> Result<(), String> {
        let ep = match action {
            "like" => "like/like",
            "dislike" => "like/dislike",
            "removelike" => "like/removelike",
            _ => return Err("invalid action".into()),
        };
        self.call(ep, json!({ "target": { "videoId": video_id } })).map(|_| ())
    }

    /// Signed-in account: {name, handle, photo} (Err when anonymous).
    pub fn account(&self) -> Result<Value, String> {
        #[cfg(feature = "diag")]
        let t0 = std::time::Instant::now();
        let raw = match self.call("account/account_menu", json!({})) {
            Ok(r) => r,
            Err(e) => {
                #[cfg(feature = "diag")]
                diagx::account(&Err(e.clone()), None, t0.elapsed().as_millis() as u64);
                return Err(e);
            }
        };
        let r = Self::account_of(&raw);
        #[cfg(feature = "diag")]
        diagx::account(&r, Some(&raw), t0.elapsed().as_millis() as u64);
        r
    }

    fn account_of(raw: &Value) -> Result<Value, String> {
        let h = find_key(raw, "activeAccountHeaderRenderer").ok_or("sem conta")?;
        let text = |v: &Value| -> String {
            v["simpleText"].as_str().map(String::from).unwrap_or_else(|| {
                v["runs"].as_array().map(|a| a.iter().filter_map(|r| r["text"].as_str()).collect::<String>()).unwrap_or_default()
            })
        };
        let photo = h["accountPhoto"]["thumbnails"].as_array().and_then(|a| a.last()).and_then(|t| t["url"].as_str()).unwrap_or("");
        Ok(json!({ "name": text(&h["accountName"]), "handle": text(&h["channelHandle"]), "photo": photo }))
    }

    /// The tracks a list item plays (a playlist, or an album / artist page): {queue, cont}.
    /// Its playlist's `next` queue when it has one, else the page's own songs.
    pub fn list_queue(&self, x: &Value) -> Result<Value, String> {
        let mut pl = x["playlistId"].as_str().map(String::from);
        let mut page_songs = Vec::new();
        if pl.is_none() {
            let id = x["browseId"].as_str().ok_or("no id")?;
            let page = self.page(id)?;
            pl = page["header"]["playlistId"].as_str().map(String::from);
            for sh in page["shelves"].as_array().into_iter().flatten() {
                page_songs.extend(sh["items"].as_array().into_iter().flatten().filter(|i| i["kind"] == "song").cloned());
            }
        }
        if let Some(pl) = pl {
            let info = self.next(None, Some(&pl), None)?;
            let q = info["queue"].as_array().cloned().unwrap_or_default();
            if !q.is_empty() {
                return Ok(json!({ "queue": q, "cont": info["continuation"] }));
            }
        }
        if page_songs.is_empty() {
            #[cfg(feature = "diag")]
            diagx::empty("list_queue", x["browseId"].as_str().or(x["playlistId"].as_str()), None, 0, 0);
            Err("no tracks".into())
        } else {
            Ok(json!({ "queue": page_songs, "cont": null }))
        }
    }

    /// The first song a search for `q` finds (Null when none).
    pub fn first_song(&self, q: &str) -> Result<Value, String> {
        let sh = self.search(q, Some("songs"))?;
        Ok(sh.iter().flat_map(|s| s["items"].as_array().cloned().unwrap_or_default()).find(|x| x["kind"] == "song").unwrap_or(Value::Null))
    }

    /// Album / playlist / artist page: {header, shelves}.
    pub fn page(&self, browse_id: &str) -> Result<Value, String> {
        let raw = self.call("browse", json!({ "browseId": browse_id }))?;
        let p = parse::page(&raw);
        #[cfg(feature = "diag")]
        {
            let sh = p["shelves"].as_array().map(|a| a.len()).unwrap_or(0);
            let items: usize = p["shelves"].as_array().into_iter().flatten().map(|s| s["items"].as_array().map(|a| a.len()).unwrap_or(0)).sum();
            if items == 0 {
                diagx::empty("page", Some(browse_id), Some(&raw), sh, 0);
            }
        }
        Ok(p)
    }
}

fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m.get(key).or_else(|| m.values().find_map(|x| find_key(x, key))),
        Value::Array(a) => a.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

fn arr(v: Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a,
        _ => vec![],
    }
}

#[cfg(test)]
mod version_tests {
    use super::*;

    #[test]
    fn continuation_token_is_percent_encoded_in_the_url() {
        assert_eq!(cont_query("4qmFsgI-_x"), "&ctoken=4qmFsgI-_x&continuation=4qmFsgI-_x&type=next");
        assert_eq!(cont_query("a+b/c=%&d"), "&ctoken=a%2Bb%2Fc%3D%25%26d&continuation=a%2Bb%2Fc%3D%25%26d&type=next");
    }

    #[test]
    fn ytcfg_merge_takes_valid_hl_gl_and_keeps_old_values() {
        let mut c = YtCfg::default();
        assert_eq!(c.hl_gl().1, "BR");
        c.merge(&json!({ "clientVersion": "1.20270101.01.00", "hl": "en-GB", "gl": "GB" }));
        assert_eq!(c.hl_gl(), ("en-GB".to_string(), "GB".to_string()));
        c.merge(&json!({ "hl": "x\"y", "gl": "<script>" }));
        c.merge(&json!({ "gl": "" }));
        assert_eq!((c.hl.as_deref(), c.gl.as_deref()), (Some("en-GB"), Some("GB")));
        assert_eq!(c.client_version.as_deref(), Some("1.20270101.01.00"));
    }

    #[test]
    fn reads_the_page_version_and_rejects_made_up_ones() {
        let page = r#"..ytcfg.set({"INNERTUBE_API_VERSION":"v1","INNERTUBE_CLIENT_VERSION":"1.20261213.16.00","X":1});.."#;
        assert_eq!(version_in_page(page).as_deref(), Some("1.20261213.16.00"));
        assert_eq!(version_in_page("no version here"), None);
        assert_eq!(version_in_page(r#""INNERTUBE_CLIENT_VERSION":"<script>""#), None);
        assert!(valid_version(KNOWN_VERSION));
        assert!(!valid_version("1.2026") && !valid_version("2.20261213.00.00") && !valid_version("1.a.b.c"));
        // without a page version, tests fall back to the known one (no network, no files)
        let api = Api::new(ureq::Agent::new_with_defaults());
        assert_eq!(api.client_version(&YtCfg::default()), KNOWN_VERSION);
        let cfg = YtCfg { client_version: Some("1.20270101.01.00".into()), ..Default::default() };
        assert_eq!(api.client_version(&cfg), "1.20270101.01.00");
    }

    #[test]
    fn reads_the_web_version_apart_from_the_remix_one() {
        let page = r#"..ytcfg.set({"INNERTUBE_CLIENT_NAME":"WEB","INNERTUBE_CLIENT_VERSION":"2.20261222.00.00"});.."#;
        assert_eq!(version_in_page_by(page, valid_web_version).as_deref(), Some("2.20261222.00.00"));
        // a WEB page never passes as WEB_REMIX and the other way round
        assert_eq!(version_in_page(page), None);
        let remix = r#""INNERTUBE_CLIENT_VERSION":"1.20261213.16.00""#;
        assert_eq!(version_in_page_by(remix, valid_web_version), None);
        assert!(valid_web_version(KNOWN_WEB_VERSION));
        assert!(!valid_web_version("2.2026..00") && !valid_web_version("2.20261222.00") && !valid_web_version("2.x.00.00"));
        // tests never touch the network: the known version
        let api = Api::new(ureq::Agent::new_with_defaults());
        assert_eq!(api.web_version(), KNOWN_WEB_VERSION);
    }
}
