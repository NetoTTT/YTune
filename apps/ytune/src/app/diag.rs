// Lite diagnostic events (design catalog 2.5). Every caller checks `ytune_core::diag::on()` first, so
// in a normal build (no `diag` feature, `on()` is a constant false) none of this runs. Payloads hold
// allow-listed fields only: cookie names and a salted hash, never a cookie value, ytcfg value,
// account name, local path or search text. Service events are mirrored per event name with a fixed
// field list, never the raw payload.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use ytune_core::diag::redact;

/// Wall-clock seconds of the last cookie apply (0: never).
static COOKIES_AT: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Who is about to call `apply_cookies` (set right before it; read and cleared inside).
    static CALLER: Cell<&'static str> = const { Cell::new("") };
}

fn now_s() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Seconds since the last cookie apply (None: never applied).
pub(super) fn cookie_age() -> Option<u64> {
    let t = COOKIES_AT.load(Ordering::Relaxed);
    (t != 0).then(|| now_s().saturating_sub(t))
}

/// An error text safe for a log line: masked, cut to 80 characters.
pub(super) fn err_text(e: &str) -> String {
    let m = redact::mask_str(e).unwrap_or_else(|| e.to_string());
    m.chars().take(80).collect()
}

/// Tags the next `apply_cookies` with its caller (probe, service_cookies, account-retry, login...).
pub(super) fn caller(c: &'static str) {
    if ytune_core::diag::on() {
        CALLER.with(|x| x.set(c));
    }
}

/// `lite-cookies-apply`: the jar the InnerTube client is about to use.
pub(super) fn cookies_apply(prev: &HashMap<String, String>, c: &HashMap<String, String>, prev_logged: bool, reload_home: bool) {
    let caller = CALLER.with(|x| x.replace(""));
    let age = cookie_age();
    let lost = ytune_core::player::login_cookies_lost(prev, c);
    if !lost.is_empty() {
        // login cookies gone between two applies: names only
        log("lite-login-cookies-lost", json!({
            "caller": if caller.is_empty() { "other" } else { caller },
            "lost": lost, "prev_n": prev.len(), "n": c.len(),
            "uptime_s": ytune_core::player::uptime_s(), "prev_apply_age_s": age,
            "client_mode": service::client(),
        }));
    }
    COOKIES_AT.store(now_s(), Ordering::Relaxed);
    log("lite-cookies-apply", json!({
        "caller": if caller.is_empty() { "other" } else { caller },
        "jar": redact::cookie_summary(c),
        "prev_logged": prev_logged,
        "reload_home": reload_home,
        "client_mode": service::client(),
        "login_code": service::login_state(),
        "prev_apply_age_s": age,
    }));
}

/// `lite-profile`: this app is about to open the shared web player profile itself (in-process
/// player, probe, login window): mode and whether another process already holds it.
pub(super) fn profile_open(who: &str) {
    if !ytune_core::diag::on() {
        return;
    }
    log("lite-profile", json!({
        "who": who,
        "client_mode": service::client(),
        "fallback": service::fallback(),
        "held_by_other": ytune_core::player::profile_held(&data_dir().join("webview")),
        "uptime_s": ytune_core::player::uptime_s(),
    }));
}

/// `lite-cookie-refresh`: the periodic re-read from the player (after `yt-ready`).
pub(super) fn cookie_refresh(trigger: &str, r: &Result<HashMap<String, String>, String>, applied: bool) {
    let p = match r {
        Ok(c) => json!({ "trigger": trigger, "ok": true, "jar": redact::cookie_summary(c), "applied": applied, "age_s": cookie_age() }),
        Err(e) => json!({ "trigger": trigger, "ok": false, "e": err_text(e), "age_s": cookie_age() }),
    };
    log("lite-cookie-refresh", p);
}

/// `lite-probe`: the saved-session read at startup (own probe or the service's player).
pub(super) fn probe(via: &str, ms: u128, r: &Result<HashMap<String, String>, String>, tries_left: u32, ignored_signed_out: bool) {
    let p = match r {
        Ok(c) => json!({ "via": via, "ms": ms, "ok": true, "jar": redact::cookie_summary(c), "tries_left": tries_left, "ignored_signed_out": ignored_signed_out }),
        Err(e) => json!({ "via": via, "ms": ms, "ok": false, "e": err_text(e), "tries_left": tries_left }),
    };
    log("lite-probe", p);
}

/// `lite-account`: the account chip lookup.
pub(super) fn account(ms: u128, r: &Result<Value, String>, retry: u8) {
    let p = match r {
        Ok(a) => json!({ "ok": true, "ms": ms, "name_empty": a["name"].as_str().map(|n| n.is_empty()).unwrap_or(true),
            "has_photo": a["photo"].as_str().is_some_and(|n| !n.is_empty()), "retry": retry }),
        Err(e) => json!({ "ok": false, "ms": ms, "e": err_text(e), "no_account": e == "sem conta", "retry": retry }),
    };
    log("lite-account", p);
}

/// `lite-service-session`: the service's sign-in changed (on change only).
pub(super) fn service_session(d: &Value, before: u8, after: u8, local_logged: bool, action: &str) {
    let account = d["account"].as_str().unwrap_or("");
    log("lite-service-session", json!({
        "logged": d["logged"].as_bool(),
        "logged_live": d["logged_live"].as_bool(),
        "account_present": !account.is_empty(),
        "login_before": before,
        "login_after": after,
        "local_logged": local_logged,
        "action": action,
    }));
}

/// `lite-page`: home / library / detail page load (counts only, system browse ids clear).
pub(super) fn page(kind: &str, browse: Option<&str>, rid: u64, ms: u128, r: Result<(usize, usize, Option<bool>), &str>, local_logged: bool, msg: Option<&str>) {
    let mut p = json!({
        "kind": kind,
        "browse": browse.map(redact::browse_id),
        "req_id": rid,
        "ms": ms,
        "local_logged": local_logged,
        "age_s": cookie_age(),
        "msg": msg,
    });
    match r {
        Ok((shelves, items, logged_in)) => {
            p["ok"] = json!(true);
            p["shelves"] = json!(shelves);
            p["items"] = json!(items);
            p["resp_logged_in"] = json!(logged_in);
        }
        Err(e) => {
            p["ok"] = json!(false);
            p["e"] = json!(err_text(e));
        }
    }
    log("lite-page", p);
}

/// `lite-link`: service link up / relink / gone / fallback / hello.
pub(super) fn link(what: &str, extra: Value) {
    let mut p = json!({ "what": what, "client_mode": service::client(), "queue_remote": service::queue_remote() });
    if let (Some(o), Value::Object(e)) = (p.as_object_mut(), extra) {
        o.extend(e);
    }
    log("lite-link", p);
}

/// `lite-webview`: player web view died / recovered (the platform files log the raw kind too).
pub(super) fn webview(what: &str, p: &Value) {
    log("lite-webview", json!({
        "what": what,
        "kind": p["kind"],
        "service": p["service"].is_string(),
        "restarting": p["restarting"] == true,
    }));
}

/// `lite-bridge-error`: a player error event (`yt-error`): whether it is the wanted track only.
pub(super) fn bridge_error(ev: &str, p: &Value, is_want: bool) {
    log("lite-bridge-error", json!({ "ev": ev, "is_want": is_want, "code": p["code"].as_i64(), "has_id": p["id"].is_string() }));
}

/// `lite-service-ev`: one service event, allow-listed fields per name. time/now/queue (about once
/// a second) and unknown names are sampled before any payload is built.
pub(super) fn service_ev(ev: &str, d: &Value) {
    let sampled = match ev {
        "time" | "now" | "queue" => Some(ytune_core::diag::every!(60_000)),
        "hello" | "session" | "state" | "cookies" | "gone" | "restarting" | "toast" | "error" | "together" => None,
        _ => Some(ytune_core::diag::every!(10_000)),
    };
    if sampled == Some(false) {
        return;
    }
    let p = match ev {
        "hello" => json!({ "version": d["version"].as_str(), "caps": d["caps"].as_array().map(|a| a.len()), "proto": d["proto"] }),
        "session" => session(d),
        "state" => json!({ "session": session(&d["session"]), "queue_len": d["queue"]["items"].as_array().map(|a| a.len()) }),
        "cookies" => {
            let c = d["cookies"].as_object();
            json!({
                "count": c.map(|c| c.len()),
                "is_logged": c.is_some_and(|c| c.contains_key("SAPISID") || c.contains_key("__Secure-3PAPISID")),
                "has_ytcfg": !d["ytcfg"].is_null(),
                "svc": { "rid": d["diag"]["rid"], "branch": d["diag"]["branch"].as_str(), "logged": d["diag"]["logged"].as_bool() },
            })
        }
        "gone" => json!({ "restarting": d["restarting"] == true }),
        "toast" | "error" => {
            let t = d["msg"].as_str().or(d["e"].as_str()).or(d.as_str()).unwrap_or("");
            json!({ "len": t.chars().count(), "msgid": ytune_core::i18n::msgid_of(t), "cmd": d["cmd"].as_str() })
        }
        "time" => json!({ "playing": d["playing"].as_bool() }),
        "now" => json!({ "has_want": d["want"].as_str().is_some_and(|s| !s.is_empty()), "playing": d["playing"].as_bool() }),
        "queue" => json!({ "len": d["items"].as_array().map(|a| a.len()), "idx": d["idx"] }),
        _ => json!({}),
    };
    log("lite-service-ev", json!({ "ev": ev, "p": p }));
}

fn session(s: &Value) -> Value {
    let account = s["account"].as_str().unwrap_or("");
    json!({
        "player": s["player"].as_str(),
        "logged": s["logged"].as_bool(),
        "logged_live": s["logged_live"].as_bool(),
        "account_present": !account.is_empty(),
        "account_len": account.chars().count(),
        "login_open": s["login_open"] == true,
    })
}

/// `lite-update`: update steps without local paths (only a redacted path where one exists).
pub(super) fn update(stage: &str, path: Option<&std::path::Path>) {
    log("lite-update", json!({ "stage": stage, "path": path.map(redact::path) }));
}

/// Starts the 5 min `diag-heartbeat` (diag builds with diagnostics on only).
pub(super) fn start_heartbeat() {
    if !ytune_core::diag::on() {
        return;
    }
    let t = Timer::default();
    t.start(TimerMode::Repeated, Duration::from_secs(300), || with_app(|a| heartbeat(a)));
    std::mem::forget(t);
}

fn heartbeat(a: &Rc<App>) {
    let st = a.st.borrow();
    log("diag-heartbeat", json!({
        "logged": st.logged,
        "login_code": service::login_state(),
        "account_present": !a.ui.get_account_name().is_empty(),
        "cookie_age_s": cookie_age(),
        "client_mode": service::client(),
        "queue_remote": service::queue_remote(),
        "player": a.player.borrow().is_some(),
        "link": a.link.borrow().is_some(),
        "probe": a.probe.borrow().is_some(),
        "login_open": a.ui.get_login_open(),
        "page": a.ui.get_page(),
        "playing": st.playing,
        "queue_len": st.queue.len(),
    }));
}
