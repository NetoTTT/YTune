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
const PERSONAL_KEYS: &[&str] = &["account", "account_name", "email", "handle", "username", "user", "photo", "query", "q", "search", "text_typed", "discord_id", "user_id", "lastfm_user", "session_key", "args", "argv", "room", "code"];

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

/// Data folder -> `%DATA%`, home -> `~`, and the user name inside path-like strings.
fn mask_paths(s: &str) -> String {
    let p = places();
    let mut out = s.to_string();
    for d in &p.data {
        if out.contains(d.as_str()) {
            out = out.replace(d.as_str(), "%DATA%");
        }
    }
    for h in &p.home {
        if out.contains(h.as_str()) {
            out = out.replace(h.as_str(), "~");
        }
    }
    if let Some(u) = &p.user {
        if (out.contains('\\') || out.contains('/') || out.contains("pipe")) && out.contains(u.as_str()) {
            out = out.replace(u.as_str(), "<user>");
        }
    }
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

/// A browse id: system ids (FEmusic_*, LM, VLLM...) clear, user playlist ids hashed.
pub fn browse_id(id: &str) -> String {
    let system = id.starts_with("FE") || id == "LM" || id == "VLLM" || id.starts_with("VLRDCLAK") || id.starts_with("RDCLAK") || id.starts_with("MPRE") || id.starts_with("UC");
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
    }
}
