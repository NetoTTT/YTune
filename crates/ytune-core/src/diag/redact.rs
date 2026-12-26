// Privacy. Two layers:
// 1. Helpers that event sites use so secrets never reach a payload (h8 hashes, lengths, cookie
//    summaries with names and booleans only, URLs without query, paths with ~ / %DATA%).
// 2. A masking pass the writer runs over EVERY line (diag events and the old `log()` sites alike):
//    denied keys are replaced, and string values that look like cookies, auth headers, tokens,
//    URL queries or local paths are masked. Hits are counted.
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

/// Masked so far in this process (reported by the export and the heartbeat).
pub static HITS: AtomicU64 = AtomicU64::new(0);

pub const MASK: &str = "[R]";

/// Google / YouTube cookie names: as keys their string values are never written, and `NAME=` in
/// any string masks it.
pub const COOKIE_NAMES: &[&str] = &[
    "SID",
    "HSID",
    "SSID",
    "APISID",
    "SAPISID",
    "SIDCC",
    "LOGIN_INFO",
    "NID",
    "YSC",
    "VISITOR_INFO1_LIVE",
    "VISITOR_PRIVACY_METADATA",
    "__Secure-1PSID",
    "__Secure-3PSID",
    "__Secure-1PAPISID",
    "__Secure-3PAPISID",
    "__Secure-1PSIDTS",
    "__Secure-3PSIDTS",
    "__Secure-1PSIDCC",
    "__Secure-3PSIDCC",
    "__Secure-ROLLOUT_TOKEN",
    "__Secure-YEC",
];

/// ytcfg fields that are secrets or identify the session.
pub const YTCFG_SECRETS: &[&str] = &["INNERTUBE_API_KEY", "VISITOR_DATA", "DELEGATED_SESSION_ID", "ID_TOKEN", "SESSION_INDEX", "DATASYNC_ID", "USER_SESSION_ID"];

/// Exact keys whose string values are personal (account name, typed text, Discord ids, args).
const PERSONAL_KEYS: &[&str] = &["account", "account_name", "email", "handle", "username", "user", "photo", "query", "q", "search", "text_typed", "discord_id", "user_id", "lastfm_user", "session_key", "pageId", "page_id_raw", "args", "argv", "room", "code"];

/// Display keys of the older `log()` sites that carry titles and names (tracks, playlists, pages,
/// and the user's own playlists or uploads, whose titles and artist/author can be the account
/// name). Their string values become `h:<h8>` (equal titles stay comparable within one log) unless
/// the explicit `--log` test driver is writing (`crate::log::verbose()`), which reads them back.
/// "artist"/"author"/"channel"/"owner"/"subtitle" are included because on user uploads and user
/// playlists they are the account's own display name.
const HASHED_KEYS: &[&str] = &["title", "name", "artist", "artists", "author", "channel", "owner", "subtitle", "album", "playlist_title", "page_title",
    // the Discord presence line logs the playing track as "set"
    "set"];

/// Keys holding a local file (PR #9 local songs): never written in clear, not even for `--log`.
const FILE_KEYS: &[&str] = &["file", "filename", "file_path", "local_file"];

/// A key whose string/array/object value must not be written.
pub fn key_denied(k: &str) -> bool {
    if COOKIE_NAMES.contains(&k) || YTCFG_SECRETS.contains(&k) || PERSONAL_KEYS.contains(&k) {
        return true;
    }
    if k.starts_with("__Secure-") || k.starts_with("__Host-") {
        return true;
    }
    let l = k.to_ascii_lowercase();
    l.ends_with("cookie")
        || l.ends_with("cookies")
        || l.ends_with("sapisid")
        || l.ends_with("token")
        || l.ends_with("visitor_data")
        || l.ends_with("visitordata")
        || l.ends_with("ytcfg")
        || l.contains("authorization")
        || l.contains("password")
        || l.contains("secret")
        || l == "auth_header"
        || l == "headers"
}

/// Masks a payload in place; returns how many values were masked.
pub fn mask_value(v: &mut Value) -> u64 {
    let n = mask_rec(v, 0);
    if n > 0 {
        HITS.fetch_add(n, Ordering::Relaxed);
    }
    n
}

fn mask_rec(v: &mut Value, depth: u32) -> u64 {
    if depth > 32 {
        *v = Value::String(MASK.into());
        return 1;
    }
    match v {
        Value::Object(m) => {
            let mut n = 0;
            for (k, x) in m.iter_mut() {
                // booleans, numbers and null under a denied key are fine ({"SAPISID": true}, counts)
                if key_denied(k) && !(x.is_boolean() || x.is_number() || x.is_null()) {
                    *x = Value::String(MASK.into());
                    n += 1;
                } else if FILE_KEYS.contains(&k.as_str()) && x.is_string() {
                    let f = x.as_str().unwrap_or("");
                    *x = Value::String(if f.is_empty() { String::new() } else { hashed_path(f) });
                    n += 1;
                } else if HASHED_KEYS.contains(&k.as_str()) && !crate::log::verbose() {
                    n += hash_strings(x, depth + 1);
                } else {
                    n += mask_rec(x, depth + 1);
                }
            }
            n
        }
        Value::Array(a) => a.iter_mut().map(|x| mask_rec(x, depth + 1)).sum(),
        Value::String(s) => match mask_str(s) {
            Some(m) => {
                *s = m;
                1
            }
            None => 0,
        },
        _ => 0,
    }
}

/// Every string inside `v` becomes `h:<h8>` (title arrays, `{"name": ..}` objects).
fn hash_strings(v: &mut Value, depth: u32) -> u64 {
    if depth > 32 {
        *v = Value::String(MASK.into());
        return 1;
    }
    match v {
        Value::String(s) if !s.is_empty() => {
            *s = format!("h:{}", h8(s));
            1
        }
        Value::Array(a) => a.iter_mut().map(|x| hash_strings(x, depth + 1)).sum(),
        Value::Object(m) => m.values_mut().map(|x| hash_strings(x, depth + 1)).sum(),
        _ => 0,
    }
}

fn boundary_before(s: &str, i: usize) -> bool {
    i == 0 || !s[..i].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The masked form of a string, or None when nothing had to change.
pub fn mask_str(s: &str) -> Option<String> {
    if s.len() < 4 {
        return None;
    }
    // auth headers / cookie strings: the whole value goes
    if s.contains("SAPISIDHASH") || s.contains("Bearer ") || s.contains("__Secure-") && s.contains('=') {
        return Some(MASK.into());
    }
    let may_pair = s.contains('=') || s.contains('"');
    for name in COOKIE_NAMES.iter().chain(YTCFG_SECRETS).filter(|_| may_pair) {
        let pat = format!("{name}=");
        let mut from = 0;
        while let Some(i) = s[from..].find(&pat) {
            if boundary_before(s, from + i) {
                return Some(MASK.into());
            }
            from += i + pat.len();
        }
        // ytcfg as JSON text: "INNERTUBE_API_KEY":"..."
        if YTCFG_SECRETS.contains(name) && s.contains(&format!("\"{name}\"")) {
            return Some(MASK.into());
        }
    }
    let mut out = strip_url_queries(s);
    out = mask_paths(&out);
    out = mask_long_tokens(&out);
    (out != s).then_some(out)
}

/// `https://host/path?query` -> `https://host/path`.
fn strip_url_queries(s: &str) -> String {
    if !s.contains("://") {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i);
        out.push_str(head);
        let end = tail.find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '<' || c == '>').unwrap_or(tail.len());
        let url = &tail[..end];
        let cut = url.find(['?', '#']).unwrap_or(url.len());
        out.push_str(&url[..cut]);
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Runs of 40+ token characters (base64, continuation tokens, keys) become `[R]`.
fn mask_long_tokens(s: &str) -> String {
    let tok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '_' | '-' | '=' | '%');
    let mut out = String::with_capacity(s.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        // a long run with only letters and slashes is a path or a word list, not a token
        let digits = run.chars().filter(|c| c.is_ascii_digit()).count();
        if run.len() >= 40 && digits >= 2 && !run.contains("//") {
            out.push_str(MASK);
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in s.chars() {
        if tok(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

struct Places {
    data: Vec<String>,
    home: Vec<String>,
    user: Option<String>,
}

fn places() -> &'static Places {
    static P: OnceLock<Places> = OnceLock::new();
    P.get_or_init(|| {
        let variants = |p: String| {
            let mut v = vec![p.clone()];
            if p.contains('\\') {
                v.push(p.replace('\\', "/"));
                v.push(p.replace('\\', "\\\\"));
            }
            v.retain(|x| x.len() >= 3);
            v
        };
        let data = variants(crate::paths::data_dir().display().to_string());
        let home = std::env::var("HOME").ok().or_else(|| std::env::var("USERPROFILE").ok()).filter(|h| h.len() > 2).map(variants).unwrap_or_default();
        let user = std::env::var("USERNAME").ok().or_else(|| std::env::var("USER").ok()).filter(|u| u.len() >= 3);
        Places { data, home, user }
    })
}

/// Data folder -> `%DATA%`, home -> `~`, the user name inside path-like strings, and any other
/// absolute path -> `[path:<h8>].ext`.
fn mask_paths(s: &str) -> String {
    mask_paths_in(s, places())
}

/// `needle` replaced in `hay`, ASCII case-insensitive when `ci` (Windows paths: `c:\users` is
/// `C:\Users`). ASCII lowercasing keeps byte offsets, so indices map back to `hay`.
fn replace_ci(hay: &str, needle: &str, with: &str, ci: bool) -> String {
    if !ci {
        return hay.replace(needle, with);
    }
    let (lh, ln) = (hay.to_ascii_lowercase(), needle.to_ascii_lowercase());
    let mut out = String::with_capacity(hay.len());
    let mut from = 0;
    while let Some(i) = lh[from..].find(&ln) {
        out.push_str(&hay[from..from + i]);
        out.push_str(with);
        from += i + ln.len();
    }
    out.push_str(&hay[from..]);
    out
}

/// Windows-shaped (drive letter or backslash): compared case-insensitively on every OS.
fn windowsy(p: &str) -> bool {
    cfg!(windows) || p.contains('\\') || p.as_bytes().get(1) == Some(&b':')
}

fn mask_paths_in(s: &str, p: &Places) -> String {
    let mut out = s.to_string();
    for d in &p.data {
        out = replace_ci(&out, d, "%DATA%", windowsy(d));
    }
    for h in &p.home {
        out = replace_ci(&out, h, "~", windowsy(h));
    }
    if let Some(u) = &p.user {
        if out.contains('\\') || out.contains('/') || out.contains("pipe") {
            out = replace_ci(&out, u, "<user>", cfg!(windows));
        }
    }
    mask_abs_paths(&out)
}

/// Where an absolute path starts at byte `i`: `C:\`, `C:/`, `\\server`, or `/a/b` (two segments,
/// so routes like `/watch` and URL paths stay).
fn abs_path_at(b: &[u8], i: usize) -> bool {
    let at_start = i == 0 || matches!(b[i - 1], b' ' | b'\t' | b'\n' | b'"' | b'\'' | b'=' | b'(' | b'[' | b',' | b';' | b'<' | b'>');
    if !at_start {
        return false;
    }
    if b.len() >= i + 3 && b[i].is_ascii_alphabetic() && b[i + 1] == b':' && matches!(b[i + 2], b'\\' | b'/') {
        return !(b.len() > i + 3 && b[i + 3] == b'/'); // not `x://`
    }
    if b.len() >= i + 3 && b[i] == b'\\' && b[i + 1] == b'\\' {
        return !b[i..].starts_with(b"\\\\.\\pipe\\"); // named pipes stay (user name already masked)
    }
    if b[i] == b'/' && b.len() > i + 1 && b[i + 1] != b'/' {
        let end = b[i..].iter().position(|c| c.is_ascii_whitespace() || matches!(c, b'"' | b'\'')).map_or(b.len(), |e| i + e);
        return b[i + 1..end].contains(&b'/');
    }
    false
}

/// `C:\Music\Some Artist\song.flac` -> `[path:1a2b3c4d].flac`: the extension shows the kind of
/// file, the hash shows whether two lines name the same one.
pub fn hashed_path(p: &str) -> String {
    let last = p.rsplit(['/', '\\']).next().unwrap_or(p);
    let ext = last.rsplit_once('.').map(|(_, e)| e).filter(|e| !e.is_empty() && e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()));
    match ext {
        Some(e) => format!("[path:{}].{}", h8(p), e.to_ascii_lowercase()),
        None => format!("[path:{}]", h8(p)),
    }
}

/// Absolute paths left after the `%DATA%` / `~` substitution are hashed. A string that starts with
/// one is a path to its end (`C:\Program Files\..` has spaces); inside free text a path ends at
/// whitespace or a quote.
fn mask_abs_paths(s: &str) -> String {
    let b = s.as_bytes();
    if !b.iter().any(|c| matches!(c, b'/' | b'\\')) {
        return s.to_string();
    }
    if abs_path_at(b, 0) {
        return hashed_path(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut last = 0;
    while i < b.len() {
        if abs_path_at(b, i) {
            let end = b[i..].iter().position(|c| c.is_ascii_whitespace() || matches!(c, b'"' | b'\'' | b',' | b';' | b')' | b']' | b'>')).map_or(b.len(), |e| i + e);
            out.push_str(&s[last..i]);
            out.push_str(&hashed_path(&s[i..end]));
            i = end;
            last = end;
        } else {
            i += 1;
        }
    }
    out.push_str(&s[last..]);
    out
}

static SALT: OnceLock<String> = OnceLock::new();

pub(crate) fn set_salt(s: String) {
    let _ = SALT.set(s);
}

/// First 8 hex chars of sha256(salt || value): shows when a value changes, cannot be matched to it.
pub fn h8(value: &str) -> String {
    use sha2::{Digest, Sha256};
    let salt = SALT.get_or_init(|| super::flag::random_hex(16));
    let mut d = Sha256::new();
    d.update(salt.as_bytes());
    d.update(value.as_bytes());
    hex::encode(d.finalize())[..8].to_string()
}

/// `{"len": n, "h8": ".."}` for tokens, visitor data, continuation tokens.
pub fn token(value: &str) -> Value {
    serde_json::json!({ "len": value.len(), "h8": if value.is_empty() { String::new() } else { h8(value) } })
}

/// Scheme + host + path, no query or fragment.
pub fn url_lite(u: &str) -> String {
    let cut = u.find(['?', '#']).unwrap_or(u.len());
    u[..cut].to_string()
}

/// A local path with the data folder / home replaced.
pub fn path(p: &std::path::Path) -> String {
    mask_paths(&p.display().to_string())
}

/// A browse id: system ids (FEmusic_*, LM, VLLM, RDCLAK*, MPRE*...) clear, user playlists and
/// channels (UC..) hashed.
pub fn browse_id(id: &str) -> String {
    // channel ids (UC..) are hashed too: the user's own channel is one of them
    const SYSTEM: &[&str] = &["FE", "VLRDCLAK", "RDCLAK", "MPRE", "MPLA", "MPSP", "VLOLAK5uy", "OLAK5uy"];
    let system = id == "LM" || id == "VLLM" || SYSTEM.iter().any(|p| id.starts_with(p));
    if system {
        id.to_string()
    } else {
        format!("h:{}", h8(id))
    }
}

/// Command-line flags by name only (`--log=C:\..` -> `--log`); positional words kept only when
/// they are known subcommands.
pub fn arg_names<I: IntoIterator<Item = String>>(args: I) -> Vec<String> {
    const WORDS: &[&str] = &["service", "update", "diag", "status", "on", "off", "export", "play", "pause", "next", "prev", "queue"];
    args.into_iter()
        .skip(1)
        .filter_map(|a| {
            if a.starts_with('-') {
                Some(a.split('=').next().unwrap_or("").to_string())
            } else if WORDS.contains(&a.as_str()) {
                Some(a)
            } else {
                None
            }
        })
        .collect()
}

/// Cookie names and booleans only: never a value. `sapisid_h8` shows rotation.
pub fn cookie_summary(c: &crate::player::Cookies) -> Value {
    let auth: serde_json::Map<String, Value> =
        ["SAPISID", "__Secure-1PAPISID", "__Secure-3PAPISID", "SID", "__Secure-3PSID", "__Secure-1PSIDTS", "__Secure-3PSIDTS", "LOGIN_INFO"].iter().map(|n| (format!("has_{n}"), Value::Bool(c.contains_key(*n)))).collect();
    let mut names: Vec<&str> = c.keys().map(|k| k.as_str()).collect();
    names.sort_unstable();
    serde_json::json!({
        "count": c.len(),
        "is_logged": crate::player::is_logged(c),
        "auth": auth,
        "names": names,
        "sapisid_h8": c.get("SAPISID").or_else(|| c.get("__Secure-3PAPISID")).map(|v| h8(v)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SENTINELS: &[&str] = &["SENTINEL_SAPISID_xyz", "SENTINEL_SID_abc", "SENTINEL_PSIDTS_q", "SENTINEL_LOGIN_INFO_k", "SENTINEL_APIKEY_9", "SENTINEL_VISITOR_7", "SENTINEL_IDTOKEN_5", "SENTINEL_ACCOUNT_Name"];

    fn jar() -> crate::player::Cookies {
        [
            ("SAPISID", "SENTINEL_SAPISID_xyz"),
            ("SID", "SENTINEL_SID_abc"),
            ("__Secure-3PSIDTS", "SENTINEL_PSIDTS_q"),
            ("LOGIN_INFO", "AFmmF2sw:SENTINEL_LOGIN_INFO_k"),
            ("PREF", "f6=40000000"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
    }

    fn assert_clean(v: &Value) {
        let s = v.to_string();
        for x in SENTINELS {
            assert!(!s.contains(x), "{x} leaked in {s}");
        }
    }

    #[test]
    fn diag_redaction_cookie_jar_as_value() {
        let mut v = json!({ "cookies": jar(), "p": { "SAPISID": "SENTINEL_SAPISID_xyz", "nested": [{ "__Secure-3PSIDTS": "SENTINEL_PSIDTS_q" }] } });
        assert!(mask_value(&mut v) >= 2);
        assert_clean(&v);
    }

    #[test]
    fn diag_redaction_cookie_names_as_keys_keep_booleans() {
        let mut v = json!({ "SID": "SENTINEL_SID_abc", "SAPISID": true, "HSID": 3, "LOGIN_INFO": "AFmmF2sw:SENTINEL_LOGIN_INFO_k" });
        mask_value(&mut v);
        assert_clean(&v);
        assert_eq!(v["SAPISID"], true);
        assert_eq!(v["HSID"], 3);
    }

    #[test]
    fn diag_redaction_headers_and_strings() {
        let mut v = json!({
            "h": "SAPISIDHASH 1700000000_SENTINEL_SAPISID_xyz",
            "c": "SID=SENTINEL_SID_abc; __Secure-3PSIDTS=SENTINEL_PSIDTS_q",
            "x": "LOGIN_INFO=AFmmF2sw:SENTINEL_LOGIN_INFO_k",
            "bearer": "Bearer SENTINEL_IDTOKEN_5",
        });
        mask_value(&mut v);
        assert_clean(&v);
    }

    #[test]
    fn diag_redaction_ytcfg() {
        let ytcfg = json!({ "INNERTUBE_API_KEY": "SENTINEL_APIKEY_9", "VISITOR_DATA": "SENTINEL_VISITOR_7", "ID_TOKEN": "SENTINEL_IDTOKEN_5", "DELEGATED_SESSION_ID": "1", "INNERTUBE_CLIENT_VERSION": "1.2" });
        let mut v = json!({ "ev": "cookies", "d": { "ytcfg": ytcfg.clone() } });
        mask_value(&mut v);
        assert_clean(&v);
        // the ytcfg fields by name, even without the wrapper key
        let mut w = ytcfg.clone();
        mask_value(&mut w);
        assert_clean(&w);
        assert_eq!(w["INNERTUBE_CLIENT_VERSION"], "1.2");
        // and as JSON text inside a string
        let mut t = json!({ "raw": ytcfg.to_string() });
        mask_value(&mut t);
        assert_clean(&t);
    }

    #[test]
    fn diag_redaction_personal_and_urls() {
        let mut v = json!({
            "account": "SENTINEL_ACCOUNT_Name",
            "query": "my secret search",
            "url": "https://music.youtube.com/watch?v=abc&list=PLsecret",
            "long": "token CAUQAA0123456789abcdefghijklmnopqrstuvwxyzABCDEFGH end",
        });
        mask_value(&mut v);
        assert_clean(&v);
        let s = v.to_string();
        assert!(!s.contains("my secret search"));
        assert!(!s.contains("PLsecret"));
        assert!(s.contains("https://music.youtube.com/watch"));
        assert!(!s.contains("0123456789abcdefghijklmnopqrstuvwxyz"));
    }

    #[test]
    fn diag_redaction_paths() {
        let d = crate::paths::data_dir().join("logs").join("x.log").display().to_string();
        let mut v = json!({ "where": d });
        mask_value(&mut v);
        assert!(v["where"].as_str().unwrap().starts_with("%DATA%"), "{v}");
    }

    #[test]
    fn diag_redaction_summary_has_no_values() {
        let s = cookie_summary(&jar());
        assert_clean(&s);
        assert_eq!(s["count"], 5);
        assert_eq!(s["is_logged"], true);
        assert_eq!(s["auth"]["has_SAPISID"], true);
        assert_eq!(s["sapisid_h8"].as_str().unwrap().len(), 8);
        // and the summary survives the masking pass with its useful parts
        let mut m = s.clone();
        mask_value(&mut m);
        assert_eq!(m["auth"]["has_SID"], true);
        assert_eq!(m["count"], 5);
    }

    #[test]
    fn diag_redaction_plain_values_untouched() {
        let mut v = json!({ "id": "dQw4w9WgXcQ", "kind": "FEmusic_liked_videos", "ms": 120, "ok": true, "cmd": "play" });
        let before = v.clone();
        assert_eq!(mask_value(&mut v), 0);
        assert_eq!(v, before);
    }

    #[test]
    fn diag_redaction_arg_names() {
        let a = arg_names(["exe", "service", "--log=C:\\Users\\someone\\x.log", "--hidden", "SENTINEL_ACCOUNT_Name"].map(String::from));
        assert_eq!(a, vec!["service", "--log", "--hidden"]);
    }

    #[test]
    fn diag_redaction_browse_ids() {
        assert_eq!(browse_id("FEmusic_liked_videos"), "FEmusic_liked_videos");
        assert!(browse_id("VLPLuserplaylist123").starts_with("h:"));
        assert!(browse_id("UCSENTINELchannel0123456").starts_with("h:"));
        for id in ["LM", "VLLM", "RDCLAKabc", "VLRDCLAKabc", "MPREb_abc", "FEmusic_home"] {
            assert_eq!(browse_id(id), id);
        }
    }

    #[test]
    fn diag_redaction_titles_and_names_hashed() {
        // the older log() sites: page/track/playlist titles and names (crate::log::verbose() is off)
        let mut v = json!({
            "title": "SENTINEL_TITLE_My Playlist",
            "name": "SENTINEL_NAME_Someone",
            "artists": ["SENTINEL_ARTIST_a", "SENTINEL_ARTIST_b"],
            "author": { "name": "SENTINEL_AUTHOR_c" },
            "set": "SENTINEL_SET_Song - Artist",
            "kind": "playlist",
            "len": 3,
        });
        mask_value(&mut v);
        let s = v.to_string();
        assert!(!s.contains("SENTINEL"), "{s}");
        assert!(v["title"].as_str().unwrap().starts_with("h:"));
        assert_eq!(v["kind"], "playlist");
        assert_eq!(v["len"], 3);
        // the same title hashes the same (comparable within a log)
        let mut w = json!({ "title": "SENTINEL_TITLE_My Playlist" });
        mask_value(&mut w);
        assert_eq!(v["title"], w["title"]);
    }

    fn test_places() -> Places {
        Places {
            data: vec!["C:\\Users\\Someone\\AppData\\Local\\ytune".into(), "/home/someone/.local/share/ytune".into()],
            home: vec!["C:\\Users\\Someone".into(), "/home/someone".into()],
            user: Some("Someone".into()),
        }
    }

    #[test]
    fn diag_redaction_windows_paths_case_insensitive() {
        let p = test_places();
        assert_eq!(mask_paths_in("c:\\users\\someone\\appdata\\local\\ytune\\logs\\a.log", &p), "%DATA%\\logs\\a.log");
        assert_eq!(mask_paths_in("C:\\USERS\\SOMEONE\\Desktop\\x.txt", &p), "~\\Desktop\\x.txt");
        let m = mask_paths_in("D:\\Music\\SENTINEL_Artist\\song.FLAC", &p);
        assert!(m.starts_with("[path:") && m.ends_with("].flac") && !m.contains("SENTINEL"), "{m}");
        let m = mask_paths_in("C:\\Program Files\\SENTINEL App\\a.exe", &p);
        assert!(!m.contains("SENTINEL") && m.ends_with(".exe"), "{m}");
        let m = mask_paths_in("open failed: E:/SENTINEL_dir/b.mp3 (denied)", &p);
        assert!(m.starts_with("open failed: [path:") && m.ends_with(".mp3 (denied)"), "{m}");
        let m = mask_paths_in("\\\\server\\SENTINEL_share\\c.ogg", &p);
        assert!(!m.contains("SENTINEL"), "{m}");
        // URLs and named pipes are not file paths
        assert_eq!(mask_paths_in("https://music.youtube.com/watch", &p), "https://music.youtube.com/watch");
        assert_eq!(mask_paths_in("\\\\.\\pipe\\ytune-svc", &p), "\\\\.\\pipe\\ytune-svc");
    }

    #[test]
    fn diag_redaction_linux_paths() {
        let p = test_places();
        assert_eq!(mask_paths_in("/home/someone/.local/share/ytune/logs/a.log", &p), "%DATA%/logs/a.log");
        assert_eq!(mask_paths_in("/home/someone/Music/x.mp3", &p), "~/Music/x.mp3");
        let m = mask_paths_in("/mnt/SENTINEL_disk/songs/y.opus", &p);
        assert!(m.starts_with("[path:") && m.ends_with("].opus"), "{m}");
        let m = mask_paths_in("e=no such file /srv/SENTINEL/z", &p);
        assert!(!m.contains("SENTINEL") && m.starts_with("e=no such file [path:"), "{m}");
        assert_eq!(mask_paths_in("/watch", &p), "/watch");
        assert_eq!(mask_paths_in("a/b and 1/2", &p), "a/b and 1/2");
    }

    #[test]
    fn diag_redaction_file_key_never_clear() {
        // PR #9 local songs: {"file": <path>} is hashed even under the home or data folder
        for f in ["C:\\Users\\x\\Music\\SENTINEL_song.mp3", "/home/x/SENTINEL_song.mp3", "SENTINEL_song.mp3"] {
            let mut v = json!({ "ev": "local-play", "file": f });
            mask_value(&mut v);
            let s = v["file"].as_str().unwrap();
            assert!(!s.contains("SENTINEL") && s.starts_with("[path:") && s.ends_with(".mp3"), "{s}");
        }
    }
}
