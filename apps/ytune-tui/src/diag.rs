// TUI diagnostic events (design catalog 2.4). Every caller checks `ytune_core::diag::on()` first, so
// in a normal build (no `diag` feature, `on()` is a constant false) none of this runs. Payloads hold
// allow-listed fields only: never cookie values, ytcfg values, account names, search text or rendered
// toast text (the source msgid is looked up instead).
use crate::app::{MoreTarget, PlayerState, Req, State};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use ytune_core::log::log;

/// Wall-clock seconds of the last cookie apply (0: never).
static COOKIES_AT: AtomicU64 = AtomicU64::new(0);
/// Wall-clock seconds of the last periodic re-ask (0: never).
static REASK_AT: AtomicU64 = AtomicU64::new(0);
/// The service's `diag` tag of the cookies answer being applied (critique item 3).
static COOKIE_SRC: Mutex<Option<Value>> = Mutex::new(None);

fn now_s() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn age(at: &AtomicU64) -> Option<u64> {
    let t = at.load(Ordering::Relaxed);
    (t != 0).then(|| now_s().saturating_sub(t))
}

fn player_name(p: &PlayerState) -> &'static str {
    match p {
        PlayerState::Off => "off",
        PlayerState::Starting => "starting",
        PlayerState::Ready => "ready",
        PlayerState::BrowseOnly(_) => "browse",
    }
}

/// An error text safe for a log line: masked, cut to 80 characters.
fn err_text(e: &str) -> String {
    let m = ytune_core::diag::redact::mask_str(e).unwrap_or_else(|| e.to_string());
    m.chars().take(80).collect()
}

/// `tui-mode`: how this TUI runs (written once, right after the mode is known).
pub fn mode(st: &State, standalone: bool) {
    log("tui-mode", json!({
        "mode": if standalone { "standalone" } else { "remote" },
        "remote": st.remote,
        "idle_minutes": st.cfg.idle_minutes,
        "prefer_video": st.cfg.prefer_video,
    }));
}

/// `tui-remote`: one service event, allow-listed fields per `ev`. The chatty ones (time, now,
/// queue, anything unknown) are sampled before any payload is built.
pub fn remote(ev: &str, d: &Value) {
    let session = |s: &Value| {
        let account = s["account"].as_str().unwrap_or("");
        json!({
            "player": s["player"].as_str(),
            "logged": s["logged"].as_bool(),
            "logged_live": s["logged_live"].as_bool(),
            "account_present": !account.is_empty(),
            "account_len": account.chars().count(),
            "login_open": s["login_open"] == true,
        })
    };
    let p = match ev {
        "state" => json!({ "session": session(&d["session"]), "queue_len": d["queue"]["items"].as_array().map(|a| a.len()) }),
        "session" => session(d),
        "cookies" => {
            let c = d["cookies"].as_object();
            json!({
                "count": c.map(|c| c.len()),
                "is_logged": c.is_some_and(|c| c.contains_key("SAPISID") || c.contains_key("__Secure-3PAPISID")),
                "has_ytcfg": !d["ytcfg"].is_null(),
                // service tag: rid / branch / logged scalars only
                "svc": { "rid": d["diag"]["rid"], "branch": d["diag"]["branch"].as_str(), "logged": d["diag"]["logged"].as_bool() },
            })
        }
        "gone" => json!({ "restarting": d["restarting"] == true }),
        "restarting" => json!({}),
        "toast" | "error" => json!({ "msgid": d["text"].as_str().and_then(ytune_core::i18n::msgid_of), "len": d["text"].as_str().map(|t| t.chars().count()), "cmd": d["cmd"].as_str().filter(|c| c.len() <= 32) }),
        "time" if ytune_core::diag::every!(30_000) => json!({}),
        "now" if ytune_core::diag::every!(30_000) => json!({ "has_want": d["want"].as_str().is_some_and(|w| !w.is_empty()) }),
        "queue" if ytune_core::diag::every!(30_000) => json!({ "len": d["items"].as_array().map(|a| a.len()), "idx": d["idx"].as_u64() }),
        "time" | "now" | "queue" => return,
        _ if ytune_core::diag::every!(10_000) => json!({}),
        _ => return,
    };
    log("tui-remote", json!({ "ev": ev.chars().take(32).collect::<String>(), "p": p }));
}

/// `tui-cookies-apply` for an answer the remembered-sign-in guard skipped.
pub fn cookies_skipped(st: &State, d: &Value) {
    log("tui-cookies-apply", json!({
        "skipped_by_guard": true,
        "count": d["cookies"].as_object().map(|c| c.len()),
        "prev_logged": st.logged,
        "logged_remembered": st.logged_remembered,
        "svc": d["diag"].clone(),
    }));
}

/// Remembers the service's tag of the cookies answer about to be applied.
pub fn note_cookie_src(tag: &Value) {
    *COOKIE_SRC.lock().unwrap_or_else(|e| e.into_inner()) = (!tag.is_null()).then(|| tag.clone());
}

/// `tui-cookies-apply` for an applied jar (called from `apply_cookies`, before the state changes).
pub fn cookies_applied(st: &State, c: &ytune_core::player::Cookies) {
    let logged = ytune_core::player::is_logged(c);
    let was = st.logged && !st.logged_remembered;
    let svc = COOKIE_SRC.lock().unwrap_or_else(|e| e.into_inner()).take();
    let prev_age = age(&COOKIES_AT);
    COOKIES_AT.store(now_s(), Ordering::Relaxed);
    log("tui-cookies-apply", json!({
        "skipped_by_guard": false,
        "source": if st.remote { "remote" } else { "player" },
        "count": c.len(),
        "is_logged": logged,
        "prev_logged": st.logged,
        "logged_remembered_taken": st.logged_remembered,
        "cleared_account": !logged && !st.account.is_empty(),
        "cleared_nav_playlists": !logged && !st.nav_playlists.is_empty(),
        "reload": logged != was,
        "prev_apply_age_s": prev_age,
        "since_reask_s": age(&REASK_AT),
        "svc": svc,
    }));
}

/// The cookie refresh path (`tui-cookies-changed`, `tui-cookies-jar`, `tui-signed-out`): counts,
/// generations and booleans only.
pub fn cookie_flow(ev: &'static str, p: serde_json::Value) {
    log(ev, p);
}

/// `tui-cookies-reask`: the periodic get_cookies.
pub fn reask(st: &State) {
    let since = age(&REASK_AT);
    REASK_AT.store(now_s(), Ordering::Relaxed);
    log("tui-cookies-reask", json!({ "since_last_s": since, "logged": st.logged }));
}

/// `tui-set-cookies`: the TUI's own InnerTube jar replaced.
pub fn set_cookies(old: &ytune_core::player::Cookies, new: &ytune_core::player::Cookies) {
    let (was, now) = (ytune_core::player::is_logged(old), ytune_core::player::is_logged(new));
    log("tui-set-cookies", json!({
        "is_logged": now,
        "count": new.len(),
        "prev_logged": was,
        "replaced_logged_with_empty": was && new.is_empty(),
        "jar_gen": ytune_core::innertube::diag_jar_gen(),
    }));
}

/// `tui-set-cookies` companion: which ytcfg fields arrived (presence only).
pub fn ytcfg(p: &Value) {
    log("tui-ytcfg", json!({ "client_version": p["clientVersion"].is_string(), "visitor": p["visitorData"].is_string(), "hl": p["hl"].is_string(), "gl": p["gl"].is_string() }));
}

/// A short kind tag for a request: no query text, user ids hashed.
fn req_kind(req: &Req) -> Value {
    match req {
        Req::Home => json!("Home"),
        Req::Search { filter, .. } => json!({ "k": "Search", "filter": filter }),
        Req::Suggest { .. } => json!("Suggest"),
        Req::Page { x, .. } => json!({ "k": "Page", "id": x["browseId"].as_str().map(ytune_core::diag::redact::browse_id) }),
        Req::Library { tab } => json!({ "k": "Library", "tab": crate::model::LIB_TABS.get(*tab).map(|t| t.0) }),
        Req::Radio { .. } => json!("Radio"),
        Req::List { .. } => json!("List"),
        Req::More { .. } => json!("More"),
        Req::ListMore { target, endpoint, token } => json!({
            "k": "ListMore",
            "target": match target { MoreTarget::Search(_) => "search", MoreTarget::Library(_) => "library", MoreTarget::Page(_) => "page" },
            "seq": match target { MoreTarget::Search(s) | MoreTarget::Page(s) => *s, MoreTarget::Library(t) => *t as u64 },
            "endpoint": endpoint,
            "token": ytune_core::diag::redact::token(token),
        }),
        Req::Lyrics { fallback, .. } => json!({ "k": "Lyrics", "fallback": fallback }),
        Req::Rating { .. } => json!("Rating"),
        Req::Rate { action, .. } => json!({ "k": "Rate", "action": action.chars().take(16).collect::<String>() }),
        Req::Account => json!("Account"),
        Req::NavPlaylists => json!("NavPlaylists"),
        Req::PlayQuery { .. } => json!("PlayQuery"),
        // the local folder scan: never the folder path
        Req::Local { .. } => json!("Local"),
    }
}

/// A fetch in flight: its id (the parent of its `it-req` lines), start and the jar state at send.
pub struct Fetch {
    pub id: u64,
    t0: std::time::Instant,
    logged: bool,
}

/// Starts a `tui-fetch`; None when this request is not logged (suggestions are sampled).
pub fn fetch_start(api: &ytune_core::innertube::Api, req: &Req) -> Option<Fetch> {
    if matches!(req, Req::Suggest { .. }) && !ytune_core::diag::every!(10_000) {
        return None;
    }
    let logged = ytune_core::player::is_logged(&api.cookies.lock().unwrap_or_else(|e| e.into_inner()));
    Some(Fetch { id: ytune_core::innertube::diag_next_id(), t0: std::time::Instant::now(), logged })
}

/// `tui-fetch`: the answer's shape (counts only).
pub fn fetch_done(f: Fetch, req: &Req, r: &Result<Value, String>) {
    let (mut items, mut shelves, mut cont) = (None, None, None);
    if let Ok(v) = r {
        if let Some(a) = v.as_array() {
            shelves = Some(a.len());
            items = Some(a.iter().map(|s| s["items"].as_array().map_or(0, |i| i.len())).sum::<usize>());
        } else if matches!(req, Req::Library { .. } | Req::NavPlaylists) {
            let sh = crate::model::library_shelves(v);
            shelves = Some(sh.len());
            items = Some(sh.iter().map(|s| s["items"].as_array().map_or(0, |i| i.len())).sum::<usize>());
            cont = Some(v["continuation"].is_string());
        } else if v.is_object() {
            items = v["items"].as_array().map(|a| a.len());
            cont = Some(v["continuation"].is_string());
        }
    }
    log("tui-fetch", json!({
        "req_id": f.id,
        "kind": req_kind(req),
        "ok": r.is_ok(),
        "err": r.as_ref().err().map(|e| err_text(e)),
        "items": items,
        "shelves": shelves,
        "cont": cont,
        "ms": f.t0.elapsed().as_millis() as u64,
        "logged_at_send": f.logged,
    }));
}

/// `tui-account`.
pub fn account(st: &State, r: &Result<Value, String>) {
    log("tui-account", json!({
        "ok": r.is_ok(),
        "err": r.as_ref().err().map(|e| err_text(e)),
        "name_empty": r.as_ref().ok().map(|a| a["name"].as_str().unwrap_or("").is_empty()),
        "prev_account_present": !st.account.is_empty(),
    }));
}

/// `tui-navplaylists`.
pub fn nav_playlists(ok: bool, count: usize) {
    log("tui-navplaylists", json!({ "ok": ok, "count": count }));
}

/// `tui-library`.
pub fn library(tab: usize, r: &Result<Value, String>, shelves: usize) {
    log("tui-library", json!({
        "tab": crate::model::LIB_TABS.get(tab).map(|t| t.0),
        "ok": r.is_ok(),
        "err": r.as_ref().err().map(|e| err_text(e)),
        "shelves": shelves,
        "nothing_saved_shown": r.is_ok() && shelves == 0,
    }));
}

/// `tui-page-retry`: what = scheduled / fired / failed.
pub fn page_retry(seq: u64, what: &str, retry_in_ms: Option<u64>) {
    log("tui-page-retry", json!({ "seq": seq, "what": what, "retry_in_ms": retry_in_ms }));
}

/// `tui-screen`.
pub fn screen(st: &State, to: crate::app::Screen) {
    log("tui-screen", json!({ "from": format!("{:?}", st.screen), "to": format!("{to:?}") }));
}

/// `tui-toast`: the source msgid when the text is a catalog string, never the rendered text.
pub fn toast(text: &str) {
    if ytune_core::diag::every!(500) {
        log("tui-toast", json!({ "msgid": ytune_core::i18n::msgid_of(text), "len": text.chars().count() }));
    }
}

/// `diag-heartbeat` (every 5 minutes, from the tick).
pub fn heartbeat(st: &State) {
    log("diag-heartbeat", json!({
        "logged": st.logged,
        "logged_remembered": st.logged_remembered,
        "account_present": !st.account.is_empty(),
        "cookie_age_s": age(&COOKIES_AT),
        "remote": st.remote,
        "player": player_name(&st.player),
        "login_open": st.login_open,
        "screen": format!("{:?}", st.screen),
        "nav_playlists": st.nav_playlists.len(),
        "queue_len": st.queue.items.len(),
    }));
}
