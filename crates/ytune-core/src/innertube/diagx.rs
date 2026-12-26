// Diagnostic events of the InnerTube client (diag builds only: this module is not compiled
// otherwise). Never a cookie value, header, visitor data or token: names, booleans, lengths and
// salted hashes (crate::diag::redact) only.
use super::YtCfg;
use crate::diag::{self, redact};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

static REQ_SEQ: AtomicU64 = AtomicU64::new(0);
/// Observed generation of the cookie jar: bumps every time a request sees a different jar.
static JAR_GEN: AtomicU64 = AtomicU64::new(0);
static JAR_KEY: Mutex<u64> = Mutex::new(0);
static LAST_CFG: Mutex<Option<(String, String, String, String)>> = Mutex::new(None);

thread_local! {
    /// The caller's request id (a service fetch, a TUI fetch): every `it-req` on this thread carries it.
    static PARENT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub fn next_id() -> u64 {
    REQ_SEQ.fetch_add(1, Ordering::Relaxed) + 1
}

pub fn set_parent(id: u64) {
    PARENT.with(|p| p.set(id));
}

pub fn jar_gen() -> u64 {
    JAR_GEN.load(Ordering::Relaxed)
}

/// What the request is for, without user data: system browse ids clear, user ids hashed.
fn kind(endpoint: &str, body: &Value, extra_query: &str) -> String {
    if !body["continuation"].is_null() || extra_query.contains("continuation=") {
        return "continuation".into();
    }
    if let Some(b) = body["browseId"].as_str() {
        return redact::browse_id(b);
    }
    if let Some(p) = body["playlistId"].as_str() {
        return if p == "LM" { "LM".into() } else if p.starts_with("RDAMVM") { "radio".into() } else { redact::browse_id(&format!("VL{p}")) };
    }
    endpoint.to_string()
}

fn auth_bools(c: &HashMap<String, String>) -> Value {
    let m: serde_json::Map<String, Value> = ["SAPISID", "__Secure-1PAPISID", "__Secure-3PAPISID", "SID", "__Secure-3PSID", "__Secure-1PSIDTS", "__Secure-3PSIDTS", "LOGIN_INFO"]
        .iter()
        .map(|n| (n.to_string(), Value::Bool(c.contains_key(*n))))
        .collect();
    Value::Object(m)
}

/// `it-auth-state`, only when the jar the client sends changed (names, SAPISID hash, auth header).
fn auth_state(c: &HashMap<String, String>, header: bool) -> u64 {
    let sap = c.get("SAPISID").or_else(|| c.get("__Secure-3PAPISID")).map(|v| redact::h8(v)).unwrap_or_default();
    let mut names: Vec<&str> = c.keys().map(|k| k.as_str()).collect();
    names.sort_unstable();
    let key = crate::diag::sample::key_of(&format!("{}|{sap}|{header}", names.join(",")));
    let mut last = JAR_KEY.lock().unwrap_or_else(|e| e.into_inner());
    if *last == key {
        return JAR_GEN.load(Ordering::Relaxed);
    }
    *last = key;
    drop(last);
    let gen = JAR_GEN.fetch_add(1, Ordering::Relaxed) + 1;
    crate::log::log(
        "it-auth-state",
        json!({ "jar_empty": c.is_empty(), "is_logged": crate::player::is_logged(c), "count": c.len(), "auth": auth_bools(c),
                "auth_header": header, "sapisid_h8": sap, "jar_gen": gen }),
    );
    gen
}

/// `it-cfg-change`: a field of the client context changed (visitor data as a hash only).
pub fn cfg_seen(cfg: &YtCfg, source: &str) {
    if !diag::on() {
        return;
    }
    let now = (
        cfg.client_version.clone().unwrap_or_default(),
        cfg.visitor_data.as_deref().map(redact::h8).unwrap_or_default(),
        cfg.hl.clone().unwrap_or_default(),
        cfg.gl.clone().unwrap_or_default(),
    );
    let mut last = LAST_CFG.lock().unwrap_or_else(|e| e.into_inner());
    let old = last.replace(now.clone());
    drop(last);
    let old = old.unwrap_or_default();
    for (field, o, n) in [("client_version", &old.0, &now.0), ("visitor_h8", &old.1, &now.1), ("hl", &old.2, &now.2), ("gl", &old.3, &now.3)] {
        if o != n {
            crate::log::log("it-cfg-change", json!({ "field": field, "old": o, "new": n, "source": source }));
        }
    }
}

/// One `it-req` in flight.
pub struct Req {
    id: u64,
    parent: u64,
    t0: Instant,
    p: Value,
    auth: bool,
}

impl Req {
    pub fn start(endpoint: &str, client: &str, body: &Value, extra_query: &str, cfg: &YtCfg, cookies: Option<&HashMap<String, String>>) -> Option<Req> {
        if !diag::on() {
            return None;
        }
        let (mode, count, gen, auth) = match cookies {
            None => ("anon-client", 0, jar_gen(), false),
            Some(c) => {
                let header = c.contains_key("__Secure-3PAPISID") || c.contains_key("SAPISID");
                let gen = auth_state(c, header);
                (if c.is_empty() { "anon" } else if header { "cookie+sapisidhash" } else { "cookie-no-auth" }, c.len(), gen, !c.is_empty())
            }
        };
        let id = next_id();
        let parent = PARENT.with(|p| p.get());
        cfg_seen(cfg, "ytcfg");
        let p = json!({
            "req_id": id, "parent": parent, "endpoint": endpoint, "kind": kind(endpoint, body, extra_query), "client": client,
            "client_version": cfg.client_version, "version_fallback": cfg.client_version.is_none(),
            "hl": cfg.hl, "gl": cfg.gl, "auth_mode": mode, "cookie_count": count, "jar_gen": gen,
            "visitor_h8": cfg.visitor_data.as_deref().map(redact::h8),
            "auth_user": cfg.auth_user.as_deref().unwrap_or("0"), "page_id": cfg.page_id.is_some(),
        });
        Some(Req { id, parent, t0: Instant::now(), p, auth })
    }

    pub fn fail(self, status: Option<u16>, err_kind: &str) {
        let mut p = self.p;
        p["ms"] = json!(self.t0.elapsed().as_millis() as u64);
        p["status"] = json!(status);
        p["err"] = json!(err_kind);
        crate::log::log("it-req", p.clone());
        if self.auth && matches!(status, Some(401) | Some(403)) {
            crate::log::log("it-auth-mismatch", json!({ "req_id": self.id, "parent": self.parent, "endpoint": p["endpoint"], "status": status, "logged_in": null }));
        }
    }

    pub fn done(self, v: &Value) {
        self.done_at(v, None)
    }

    /// `date`: the response's Date header; the gap to this PC's clock is logged (a wrong clock makes
    /// the SAPISIDHASH signature stale, and Google then answers signed out).
    pub fn done_at(self, v: &Value, date: Option<&str>) {
        let mut p = self.p;
        if let Some(skew) = date.and_then(http_date).map(|t| t - now_secs()) {
            p["clock_skew_s"] = json!(skew);
        }
        let li = super::parse::logged_in(v);
        p["ms"] = json!(self.t0.elapsed().as_millis() as u64);
        p["status"] = json!(200);
        p["logged_in"] = json!(li);
        crate::log::log("it-req", p.clone());
        if self.auth && li == Some(false) {
            crate::log::log("it-auth-mismatch", json!({ "req_id": self.id, "parent": self.parent, "endpoint": p["endpoint"], "status": 200, "logged_in": false }));
        }
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// "Fri, 26 Dec 2026 19:00:30 GMT" -> unix seconds.
fn http_date(s: &str) -> Option<i64> {
    let f: Vec<&str> = s.split_whitespace().collect();
    let (d, mon, y, hms) = (f.get(1)?.parse::<i64>().ok()?, *f.get(2)?, f.get(3)?.parse::<i64>().ok()?, *f.get(4)?);
    let m = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].iter().position(|x| *x == mon)? as i64 + 1;
    let t: Vec<i64> = hms.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let (yy, mm) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * mm + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + t.first()? * 3600 + t.get(1)? * 60 + t.get(2)?)
}

#[cfg(test)]
mod date_tests {
    #[test]
    fn parses_http_dates() {
        assert_eq!(super::http_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(super::http_date("Sat, 26 Dec 2026 19:00:30 GMT"), Some(1798311630));
        assert_eq!(super::http_date("garbage"), None);
    }
}

/// ureq error -> (HTTP status, kind) without the message (it may carry the URL).
pub fn err_kind(e: &ureq::Error) -> (Option<u16>, &'static str) {
    if let ureq::Error::StatusCode(s) = e {
        return (Some(*s), "status");
    }
    let l = e.to_string().to_ascii_lowercase();
    let k = if l.contains("timeout") || l.contains("timed out") {
        "timeout"
    } else if l.contains("dns") || l.contains("resolve") || l.contains("host not found") {
        "dns"
    } else if l.contains("tls") || l.contains("certificate") {
        "tls"
    } else if l.contains("connect") {
        "connect"
    } else {
        "transport"
    };
    (None, k)
}

/// Top-level keys of a response (never values) and a short alert text.
fn shape(raw: &Value) -> (Vec<String>, Option<String>) {
    let keys = raw.as_object().map(|m| m.keys().take(12).cloned().collect()).unwrap_or_default();
    let alert = super::find_key(raw, "alertRenderer")
        .or_else(|| super::find_key(raw, "alertWithButtonRenderer"))
        .and_then(|a| {
            let t = &a["text"];
            t["simpleText"].as_str().map(String::from).or_else(|| t["runs"].as_array().map(|r| r.iter().filter_map(|x| x["text"].as_str()).collect()))
        })
        .map(|s: String| s.chars().take(80).collect());
    (keys, alert)
}

/// `it-empty`: an action came back with nothing to show.
pub fn empty(what: &str, browse: Option<&str>, raw: Option<&Value>, shelves: usize, items: usize) {
    if !diag::on() {
        return;
    }
    let (keys, alert) = raw.map(shape).unwrap_or_default();
    crate::log::log(
        "it-empty",
        json!({ "kind": what, "browse": browse.map(redact::browse_id), "shelves": shelves, "items": items,
                "logged_in": raw.and_then(super::parse::logged_in), "keys": keys, "alert": alert,
                "header_found": raw.map(|r| super::find_key(r, "activeAccountHeaderRenderer").is_some()) }),
    );
}

/// `it-account`: the result of `account/account_menu` (no name, no photo url).
pub fn account(r: &Result<Value, String>, raw: Option<&Value>, ms: u64) {
    if !diag::on() {
        return;
    }
    let (name_len, photo) = match r {
        Ok(a) => (a["name"].as_str().map(|s| s.chars().count()).unwrap_or(0), a["photo"].as_str().is_some_and(|p| !p.is_empty())),
        Err(_) => (0, false),
    };
    crate::log::log(
        "it-account",
        json!({ "ok": r.is_ok(), "err": r.as_ref().err().map(|e| e.chars().take(60).collect::<String>()), "logged_in": raw.and_then(super::parse::logged_in),
                "header_found": raw.map(|x| super::find_key(x, "activeAccountHeaderRenderer").is_some()),
                "name_present": name_len > 0, "name_len": name_len, "photo_present": photo, "ms": ms }),
    );
}

/// `it-continuation`: one page of a followed continuation.
pub fn continuation(endpoint: &str, page: usize, tok: &str, items: usize, has_next: bool, stop: Option<&str>) {
    if !diag::on() {
        return;
    }
    crate::log::log(
        "it-continuation",
        json!({ "endpoint": endpoint, "page": page, "tok": redact::token(tok), "items": items, "has_next": has_next, "stop": stop }),
    );
}
