// Listening history sync for the YTune Discord bot (our Cloudflare Worker).
// The app only talks to our Worker: it never reads Discord files/tokens nor calls the Discord API.
// The user links by pasting a one-time code from the bot's /vincular command; the Worker answers
// with a sync token (no Discord credential). Listens are queued in the shared data folder and
// uploaded in batches of 50 (about once an hour, plus best effort on close).
// Feature is OFF unless linked: nothing is recorded without a token.
use crate::scrobble::http::{self, Http};
use crate::scrobble::queue::{write_atomic, Lock};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DEFAULT_URL: &str = "https://ytune-bot.foque222.workers.dev";
/// Queue cap: oldest entries are dropped beyond it.
pub const CAP: usize = 3000;
/// Listens per /sync request (the Worker rejects more).
pub const CHUNK: usize = 50;
/// Periodic flush interval.
/// Mirrors the Worker's MAX_BODY (8 KB) with some headroom.
const MAX_BODY: usize = 7900;

pub const EVERY: Duration = Duration::from_secs(3600);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub v: String,
    pub t: String,
    pub a: String,
    pub d: i64,
    pub ts: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub seq: u64,
    /// seq reserved by a request whose answer never came: the retry reuses it.
    #[serde(default)]
    pub inflight: Option<u64>,
    #[serde(default)]
    pub discord_id: String,
    #[serde(default)]
    pub name: String,
    /// Unix seconds before which periodic flushes are skipped (server `backoff_s` hint).
    #[serde(default)]
    pub next_at: i64,
    #[serde(default)]
    pub queue: Vec<Item>,
    /// The recovery code (kept like the token, shown in Settings): moves this history to another
    /// Discord account if this one is lost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub linked: bool,
    pub name: String,
    pub pending: usize,
    pub recovery: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Linked {
    pub name: String,
    pub discord_id: String,
    /// Shown once (only when the Worker created a new account).
    pub recovery_code: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LinkError {
    /// Wrong or expired code.
    BadCode,
    /// That Discord account already has its own history.
    Conflict,
    Network,
    Other,
}

pub fn base_url() -> String {
    std::env::var("YTUNE_BOT_URL").ok().map(|s| s.trim_end_matches('/').to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_URL.into())
}

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn store_path() -> PathBuf {
    crate::paths::data_dir().join("discord-sync.json")
}

impl Store {
    pub fn load(path: &Path) -> Store {
        std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    pub fn save(&self, path: &Path) {
        if let Ok(s) = serde_json::to_vec(self) {
            let _ = write_atomic(path, &s);
        }
    }
    pub fn push(&mut self, it: Item) {
        self.queue.push(it);
        let over = self.queue.len().saturating_sub(CAP);
        self.queue.drain(..over);
    }
}

fn lock(path: &Path) -> Option<Lock> {
    Lock::take(path.with_extension("lock"))
}

/// Cheap file check used by the apps (no network).
pub fn status() -> Status {
    status_at(&store_path())
}

fn status_at(path: &Path) -> Status {
    let s = Store::load(path);
    Status { linked: s.token.is_some(), name: s.name, pending: s.queue.len(), recovery: s.recovery }
}

/// Queues one listen; no-op unless linked.
pub fn record_listen(video_id: &str, title: &str, artist: &str, duration_s: f64, ts: i64) {
    // unit tests of other modules (scrobbler) must not touch the real data folder
    if cfg!(test) {
        return;
    }
    record_at(&store_path(), video_id, title, artist, duration_s, ts)
}

/// The history key of one of the user's own files: "~" and 16 hex digits of the SHA-256 of its
/// tags (artist and title, folded), never of its path. The same song has the same key on every
/// device and for every user, so the Worker's catalog keeps it once.
pub fn local_key(artist: &str, title: &str) -> String {
    use sha2::{Digest, Sha256};
    let norm = |s: &str| crate::item::fold(s).split_whitespace().collect::<Vec<_>>().join(" ");
    let d = Sha256::digest(format!("{}
{}", norm(artist), norm(title)).as_bytes());
    format!("~{}", d[..8].iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// A YouTube video id (11 characters), or a `local_key`.
fn valid_key(v: &str) -> bool {
    let yt = v.len() == 11 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let local = v.len() == 17 && v.starts_with('~') && v[1..].chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
    yt || local
}

fn record_at(path: &Path, video_id: &str, title: &str, artist: &str, duration_s: f64, ts: i64) {
    // a local song needs its tags: the history shows nothing else of it
    if !valid_key(video_id) || (video_id.starts_with('~') && (title.trim().is_empty() || artist.trim().is_empty())) {
        return;
    }
    let Some(_l) = lock(path) else { return };
    let mut s = Store::load(path);
    if s.token.is_none() {
        return;
    }
    let cut = |x: &str| x.chars().take(200).collect::<String>();
    s.push(Item { v: video_id.into(), t: cut(title), a: cut(artist), d: duration_s.max(0.0).round() as i64, ts });
    s.save(path);
}

/// Uploads the queue. `force` ignores the server backoff hint (used on close).
/// Returns how many listens were sent.
pub fn flush(force: bool) -> usize {
    if cfg!(test) {
        return 0;
    }
    flush_with(&http::agent(), &base_url(), &store_path(), force)
}

/// Best-effort flush with a short timeout, for app shutdown.
pub fn flush_on_close() {
    if cfg!(test) {
        return;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(3))).http_status_as_error(false).build().into();
    let path = store_path();
    // skip the lock wait and the request entirely when there is nothing to do
    let s = Store::load(&path);
    if s.token.is_none() || s.queue.is_empty() {
        return;
    }
    flush_with(&agent, &base_url(), &path, true);
}

fn flush_with(h: &dyn Http, base: &str, path: &Path, force: bool) -> usize {
    let Some(_l) = lock(path) else { return 0 };
    let mut s = Store::load(path);
    let Some(tok) = s.token.clone() else { return 0 };
    let now = now_unix();
    if s.queue.is_empty() || (!force && now < s.next_at) {
        return 0;
    }
    let auth = [("Authorization", format!("Bearer {tok}"))];
    let mut sent = 0;
    while !s.queue.is_empty() {
        // the Worker rejects bodies over 8 KB (413), so shrink the chunk until it fits
        let mut n = s.queue.len().min(CHUNK);
        while n > 1 && serde_json::to_vec(&json!({ "seq": u64::MAX, "listens": s.queue[..n] })).map_or(0, |b| b.len()) > MAX_BODY {
            n = (n / 2).max(1);
        }
        // seq follows the clock (other devices of the same account also send), strictly growing;
        // a failed request keeps its seq on retry, so a lost 200 comes back as dup
        let seq = match s.inflight {
            Some(q) => q,
            None => {
                let q = (s.seq + 1).max(now.max(0) as u64);
                s.inflight = Some(q);
                s.save(path);
                q
            }
        };
        let mut body = json!({ "seq": seq, "listens": s.queue[..n] });
        // the time zone name (e.g. "America/Sao_Paulo"): the profile's favorite hour is counted in it
        if let Ok(tz) = iana_time_zone::get_timezone() {
            body["tz"] = json!(tz);
        }
        match h.post_json(&format!("{base}/sync"), &auth, &body) {
            Ok((200, txt)) => {
                s.seq = seq;
                s.inflight = None;
                s.queue.drain(..n);
                sent += n;
                let r: Value = serde_json::from_str(&txt).unwrap_or(Value::Null);
                let back = r["backoff_s"].as_i64().unwrap_or(0).clamp(0, 86400);
                s.next_at = now + back;
            }
            Ok((401 | 403, _)) => {
                // token revoked (/desvincular or /apagar): forget the link and its queue
                crate::log::log("discord-sync-unlinked", json!({}));
                s = Store { seq: s.seq, ..Store::default() };
                break;
            }
            Ok((code, _)) => {
                crate::log::log("discord-sync-fail", json!({ "code": code }));
                break;
            }
            Err(e) => {
                crate::log::log("discord-sync-fail", json!({ "err": e }));
                break;
            }
        }
    }
    s.save(path);
    sent
}

/// Links this app with the code from /vincular. Sends the old token (account transfer) when one exists.
pub fn link(code: &str) -> Result<Linked, LinkError> {
    link_with(&http::agent(), &base_url(), &store_path(), code, None)
}

/// Like [link], plus a recovery code: brings the history of a lost Discord account along.
pub fn link_recover(code: &str, recovery: &str) -> Result<Linked, LinkError> {
    let r = recovery.trim();
    link_with(&http::agent(), &base_url(), &store_path(), code, (!r.is_empty()).then_some(r))
}

/// Asks the Worker for a new recovery code (the old one stops working) and keeps it.
pub fn new_recovery() -> Result<String, LinkError> {
    new_recovery_with(&http::agent(), &base_url(), &store_path())
}

fn new_recovery_with(h: &dyn Http, base: &str, path: &Path) -> Result<String, LinkError> {
    let Some(tok) = Store::load(path).token else { return Err(LinkError::Other) };
    let auth = [("Authorization", format!("Bearer {tok}"))];
    let code = match h.post_json(&format!("{base}/recovery"), &auth, &json!({})) {
        Ok((200, txt)) => serde_json::from_str::<Value>(&txt).ok().and_then(|v| v["recovery_code"].as_str().filter(|c| !c.is_empty()).map(String::from)).ok_or(LinkError::Other)?,
        Ok(_) => return Err(LinkError::Other),
        Err(_) => return Err(LinkError::Network),
    };
    let Some(_l) = lock(path) else { return Err(LinkError::Other) };
    let mut s = Store::load(path);
    s.recovery = Some(code.clone());
    s.save(path);
    Ok(code)
}

fn link_with(h: &dyn Http, base: &str, path: &Path, code: &str, recovery: Option<&str>) -> Result<Linked, LinkError> {
    let code: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_uppercase();
    if code.len() != 6 {
        return Err(LinkError::BadCode);
    }
    let old = Store::load(path).token;
    let mut body = json!({ "code": code });
    if let Some(t) = old {
        body["old_token"] = json!(t);
    }
    if let Some(r) = recovery {
        body["recovery"] = json!(r);
    }
    let r = match h.post_json(&format!("{base}/link"), &[], &body) {
        Ok((200, txt)) => serde_json::from_str::<Value>(&txt).map_err(|_| LinkError::Other)?,
        Ok((400 | 404 | 410, _)) => return Err(LinkError::BadCode),
        Ok((409, _)) => return Err(LinkError::Conflict),
        Ok(_) => return Err(LinkError::Other),
        Err(_) => return Err(LinkError::Network),
    };
    let token = r["token"].as_str().filter(|t| !t.is_empty()).ok_or(LinkError::Other)?.to_string();
    let l = Linked {
        name: r["name"].as_str().unwrap_or("").into(),
        discord_id: r["discord_id"].as_str().unwrap_or("").into(),
        recovery_code: r["recovery_code"].as_str().filter(|c| !c.is_empty()).map(String::from),
    };
    let Some(_l) = lock(path) else { return Err(LinkError::Other) };
    let mut s = Store::load(path);
    s.token = Some(token);
    s.name = l.name.clone();
    s.discord_id = l.discord_id.clone();
    s.next_at = 0;
    // a new account comes with its code; a re-link keeps the one already saved
    if l.recovery_code.is_some() {
        s.recovery = l.recovery_code.clone();
    }
    s.save(path);
    Ok(l)
}

/// Local forget (the bot's /desvincular revokes the token server side).
pub fn unlink() {
    unlink_at(&store_path())
}

fn unlink_at(path: &Path) {
    let _l = lock(path);
    let _ = std::fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scrobble::queue::tests_dir;
    use std::sync::Mutex;

    struct Fake {
        replies: Mutex<Vec<crate::scrobble::http::Resp>>,
        bodies: Mutex<Vec<Value>>,
    }
    impl Fake {
        fn new(r: Vec<crate::scrobble::http::Resp>) -> Fake {
            Fake { replies: Mutex::new(r), bodies: Mutex::new(Vec::new()) }
        }
    }
    impl Http for Fake {
        fn get(&self, _: &str, _: &[(&str, String)]) -> crate::scrobble::http::Resp {
            Err("no".into())
        }
        fn post_json(&self, _: &str, _: &[(&str, String)], b: &Value) -> crate::scrobble::http::Resp {
            self.bodies.lock().unwrap().push(b.clone());
            let mut r = self.replies.lock().unwrap();
            if r.is_empty() { Err("offline".into()) } else { r.remove(0) }
        }
    }

    fn linked(dir: &Path) -> PathBuf {
        let p = dir.join("discord-sync.json");
        Store { token: Some("tok".into()), ..Store::default() }.save(&p);
        p
    }

    #[test]
    fn local_keys_come_from_the_tags_only() {
        let k = local_key("Céu", "Malemolência");
        assert!(k.len() == 17 && k.starts_with('~') && valid_key(&k));
        assert_eq!(k, local_key("  ceu ", "MALEMOLENCIA"), "case, accents and spaces do not matter");
        assert_ne!(k, local_key("Céu", "Lenda"));
        assert!(!valid_key("~XYZ") && valid_key("dQw4w9WgXcQ"));
    }

    #[test]
    fn off_unless_linked_and_capped() {
        let dir = tests_dir("dsync-cap");
        let p = dir.join("discord-sync.json");
        record_at(&p, "abcdefghijk", "T", "A", 200.0, 1);
        assert_eq!(status_at(&p).pending, 0);
        let p = linked(&dir);
        record_at(&p, "short", "T", "A", 200.0, 1);
        record_at(&p, "~0123456789abcdeg", "T", "A", 200.0, 1);
        record_at(&p, &local_key("A", ""), "", "A", 200.0, 1);
        assert_eq!(status_at(&p).pending, 0, "bad ids and untitled local songs are not kept");
        record_at(&p, &local_key("A", "T"), "T", "A", 200.0, 1);
        assert_eq!(Store::load(&p).queue.pop().unwrap().v, local_key("A", "T"));
        std::fs::remove_file(&p).ok();
        let p = linked(&dir);
        for i in 0..(CAP as i64 + 5) {
            record_at(&p, "abcdefghijk", "T", "A", 200.0, i);
        }
        let s = Store::load(&p);
        assert_eq!(s.queue.len(), CAP);
        assert_eq!(s.queue[0].ts, 5);
    }

    #[test]
    fn chunks_and_keeps_on_failure() {
        let dir = tests_dir("dsync-chunk");
        let p = linked(&dir);
        for i in 0..120 {
            record_at(&p, "abcdefghijk", "T", "A", 200.0, i);
        }
        let ok = || Ok((200u16, r#"{"ok":true,"accepted":50,"backoff_s":3600}"#.to_string()));
        // 2 chunks go, the third fails
        let f = Fake::new(vec![ok(), ok(), Err("offline".into())]);
        assert_eq!(flush_with(&f, "http://x", &p, false), 100);
        let s = Store::load(&p);
        assert_eq!(s.queue.len(), 20);
        assert!(s.next_at > 0);
        let b = f.bodies.lock().unwrap();
        assert_eq!(b[0]["listens"].as_array().unwrap().len(), 50);
        let (s1, s2, s3) = (b[0]["seq"].as_u64().unwrap(), b[1]["seq"].as_u64().unwrap(), b[2]["seq"].as_u64().unwrap());
        assert!(s1 < s2 && s2 < s3 && s1 >= now_unix() as u64 - 5);
        assert_eq!((s.seq, s.inflight), (s2, Some(s3)));
        drop(b);
        // backoff respected unless forced; the retry reuses the in-flight seq
        let f = Fake::new(vec![ok()]);
        assert_eq!(flush_with(&f, "http://x", &p, false), 0);
        assert_eq!(flush_with(&f, "http://x", &p, true), 20);
        assert_eq!(f.bodies.lock().unwrap()[0]["seq"].as_u64(), Some(s3));
        assert!(Store::load(&p).queue.is_empty());
    }

    #[test]
    fn revoked_token_unlinks() {
        let dir = tests_dir("dsync-401");
        let p = linked(&dir);
        record_at(&p, "abcdefghijk", "T", "A", 200.0, 1);
        let f = Fake::new(vec![Ok((401, String::new()))]);
        flush_with(&f, "http://x", &p, true);
        assert!(!status_at(&p).linked);
    }

    #[test]
    fn link_sends_old_token() {
        let dir = tests_dir("dsync-link");
        let p = linked(&dir);
        let f = Fake::new(vec![Ok((200, r#"{"token":"new","discord_id":"9","name":"ann","recovery_code":"AAAA-BBBB-CCCC"}"#.into())), Ok((404, String::new()))]);
        let l = link_with(&f, "http://x", &p, "k7p-29q", None).unwrap();
        assert_eq!(l.recovery_code.as_deref(), Some("AAAA-BBBB-CCCC"));
        let b = f.bodies.lock().unwrap()[0].clone();
        assert_eq!((b["code"].as_str(), b["old_token"].as_str()), (Some("K7P29Q"), Some("tok")));
        assert_eq!(Store::load(&p).token.as_deref(), Some("new"));
        assert_eq!(link_with(&f, "http://x", &p, "ZZZZZZ", None), Err(LinkError::BadCode));
        assert_eq!(link_with(&f, "http://x", &p, "abc", None), Err(LinkError::BadCode));
        unlink_at(&p);
        assert!(!status_at(&p).linked);
    }

    #[test]
    fn recovery_code_kept_sent_and_renewed() {
        let dir = tests_dir("dsync-recovery");
        let p = linked(&dir);
        // a new account: its code is kept and shown by status
        let f = Fake::new(vec![Ok((200, r#"{"token":"new","discord_id":"9","name":"ann","recovery_code":"AAAA-BBBB-CCCC"}"#.into()))]);
        link_with(&f, "http://x", &p, "k7p29q", None).unwrap();
        assert_eq!(status_at(&p).recovery.as_deref(), Some("AAAA-BBBB-CCCC"));
        // a re-link without a code keeps it; the recovery code goes in the body
        let f = Fake::new(vec![Ok((200, r#"{"token":"t2","discord_id":"9","name":"ann"}"#.into()))]);
        link_with(&f, "http://x", &p, "k7p29q", Some("DDDD-EEEE-FFFF")).unwrap();
        assert_eq!(f.bodies.lock().unwrap()[0]["recovery"].as_str(), Some("DDDD-EEEE-FFFF"));
        assert_eq!(status_at(&p).recovery.as_deref(), Some("AAAA-BBBB-CCCC"));
        // renewed with the sync token
        let f = Fake::new(vec![Ok((200, r#"{"recovery_code":"GGGG-HHHH-JJJJ"}"#.into()))]);
        assert_eq!(new_recovery_with(&f, "http://x", &p).as_deref(), Ok("GGGG-HHHH-JJJJ"));
        assert_eq!(status_at(&p).recovery.as_deref(), Some("GGGG-HHHH-JJJJ"));
        let f = Fake::new(vec![]);
        assert_eq!(new_recovery_with(&f, "http://x", &p), Err(LinkError::Network));
        unlink_at(&p);
        assert_eq!(new_recovery_with(&f, "http://x", &p), Err(LinkError::Other));
    }
}
