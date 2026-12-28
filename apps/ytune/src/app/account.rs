// Account and session.
use super::*;
use std::sync::atomic::{AtomicU8, Ordering};

/// Re-reads of the cookies after Google answered "no account" to a session that looked signed in.
static ACCOUNT_RETRY: AtomicU8 = AtomicU8::new(0);
/// Client mode: the service's jar generation last asked for (`cookies_changed`).
static COOKIE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Signed in, yet YouTube answered as signed out (no account, an empty library): the next
/// different jar from the service loads home and library again.
pub(super) static SIGNED_OUT_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl App {
    // ---------------- account ----------------

    /// Puts the profile's Google cookies into the InnerTube client (empty map = anonymous) and refreshes
    /// what depends on the session (account chip, home).
    pub(super) fn apply_cookies(self: &Rc<Self>, c: HashMap<String, String>, reload_home: bool) {
        let logged = pl::is_logged(&c);
        log("auth", json!({ "logged": logged, "cookies": c.len() }));
        if ytune_core::diag::on() {
            diag::cookies_apply(&self.api.cookies.lock().unwrap(), &c, self.st.borrow().logged, reload_home);
        }
        *self.api.cookies.lock().unwrap() = if logged { c } else { HashMap::new() };
        self.st.borrow_mut().logged = logged;
        self.ui.set_logged(logged);
        self.set_setting("logged", json!(logged));
        if logged {
            let api = self.api.clone();
            let t0 = Instant::now();
            bg(move || api.account(), move |app, r| {
                if ytune_core::diag::on() {
                    diag::account(t0.elapsed().as_millis(), &r, ACCOUNT_RETRY.load(Ordering::SeqCst));
                }
                match r {
                    Ok(a) => {
                        ACCOUNT_RETRY.store(0, Ordering::SeqCst);
                        log("account", json!({ "has_name": a["name"].as_str().map(|n| !n.is_empty()), "has_photo": a["photo"].as_str().map(|n| !n.is_empty()) }));
                        app.ui.set_account_name(s(&a["name"]));
                        app.ui.set_account_handle(s(&a["handle"]));
                        let photo = a["photo"].as_str().unwrap_or("").to_string();
                        *app.account_photo.borrow_mut() = photo.clone();
                        app.ui.set_account_img(app.img(&photo, AVATAR));
                    }
                    Err(e) => {
                        log("error", json!({ "where": "account", "e": e }));
                        if e == "sem conta" {
                            app.account_missing();
                        }
                    }
                }
            });
            self.load_resume();
        } else {
            self.ui.set_account_name("".into());
            self.ui.set_account_handle("".into());
            self.ui.set_account_img(Default::default());
            self.account_photo.borrow_mut().clear();
        }
        if reload_home {
            self.load_home();
        }
        if self.ui.get_page() == LIBRARY || !self.library.data.borrow().is_empty() {
            self.load_library();
        }
    }

    /// The cookies look signed in but Google answered without an account (e.g. read from a player
    /// that just woke up, before the page rotated them): read them again twice, a few seconds apart;
    /// if there is still no account the session expired, so go back to signed out and say so,
    /// instead of an account chip with no name or photo.
    /// Client mode: the service read a different cookie jar (`cookies_changed {gen}`). Its copy is
    /// asked with `get_cookies` (never starts a read on its player); a jar like the one here
    /// changes nothing, a different one replaces it, and reloads home and library when the session
    /// changed or YouTube had answered signed out meanwhile.
    pub(super) fn service_cookies_changed(self: &Rc<Self>, d: &Value) {
        let g = d["gen"].as_u64().unwrap_or(0);
        let had = COOKIE_GEN.swap(g, Ordering::SeqCst);
        if ytune_core::diag::on() {
            log("lite-cookies-changed", json!({ "gen": g, "had": had, "ask": had != g, "logged": self.st.borrow().logged }));
        }
        if had == g {
            return;
        }
        bg(
            || ytune_service::ipc::Client::connect(&ytune_service::ipc::endpoint()).and_then(|mut c| c.call("get_cookies", json!({}))),
            |a, r| {
                let Ok(v) = r else { return };
                let c: HashMap<String, String> = serde_json::from_value(v["cookies"].clone()).unwrap_or_default();
                if !pl::is_logged(&c) && service::ignore_signed_out_cookies() {
                    return;
                }
                let changed = ytune_core::player::jar_fingerprint(&c) != ytune_core::player::jar_fingerprint(&a.api.cookies.lock().unwrap());
                let session = pl::is_logged(&c) != a.st.borrow().logged;
                let reload = changed && (session || SIGNED_OUT_SEEN.swap(false, Ordering::SeqCst));
                if ytune_core::diag::on() {
                    log("lite-cookies-jar", json!({ "changed": changed, "session": session, "reload": reload, "refreshing": v["refreshing"] == true }));
                }
                if reload {
                    diag::caller("cookies-changed");
                    a.apply_cookies(c, true);
                } else if changed {
                    // the same session, rotated: browsing goes on with the new copy, nothing reloads
                    *a.api.cookies.lock().unwrap() = c;
                }
            },
        );
    }

    fn account_missing(self: &Rc<Self>) {
        SIGNED_OUT_SEEN.store(true, Ordering::SeqCst);
        let n = ACCOUNT_RETRY.fetch_add(1, Ordering::SeqCst);
        log("account-missing", json!({ "try": n }));
        if n >= 2 {
            ACCOUNT_RETRY.store(0, Ordering::SeqCst);
            diag::caller("account-expired");
            self.apply_cookies(HashMap::new(), true);
            self.toast(&tr("Sua sessão expirou. Entre na conta de novo."));
            return;
        }
        Timer::single_shot(Duration::from_secs(4), || {
            with_app(|a| {
                if !a.st.borrow().logged {
                    return;
                }
                if service::client() {
                    return a.service_cookies(1);
                }
                let Some(p) = a.player.borrow().clone() else { return a.probe_cookies() };
                p.cookies(Box::new(|r| {
                    with_app(|a| match r {
                        Ok(c) => {
                            diag::caller("account-retry");
                            a.apply_cookies(c, false)
                        }
                        Err(e) => log("error", json!({ "where": "account-retry", "e": e })),
                    })
                }));
            })
        });
    }

    /// Startup with a saved session: reads the cookies through a short-lived hidden WebView2 (the
    /// player only exists after the first play), then drops it.
    pub(super) fn probe_cookies(self: &Rc<Self>) {
        if service::client() {
            // client mode: the service's player owns the profile; ask it, never open a probe
            return self.service_cookies(1);
        }
        let t0 = Instant::now();
        let ready = Box::new(move || {
            with_app(|a| {
                let slot = match a.probe.borrow().as_ref() {
                    Some(p) => p.wv.clone(),
                    None => return,
                };
                let wv = slot.borrow();
                let Some(wv) = wv.as_ref() else { return };
                pl::get_cookies(wv, move |r| {
                    with_app(|a| {
                        log("probe", json!({ "ms": t0.elapsed().as_millis(), "ok": r.is_ok() }));
                        if ytune_core::diag::on() {
                            diag::probe("probe", t0.elapsed().as_millis(), &r, 0, false);
                        }
                        // Never destroy a WebView2 inside one of its own callbacks.
                        let p = a.probe.borrow_mut().take();
                        Timer::single_shot(Duration::from_millis(200), move || drop(p));
                        match r {
                            Ok(c) => {
                                diag::caller("probe");
                                a.apply_cookies(c, true)
                            }
                            Err(e) => {
                                log("error", json!({ "where": "probe", "e": e }));
                                a.load_home();
                            }
                        }
                    })
                });
            })
        });
        diag::profile_open("probe");
        match Probe::new(&data_dir().join("webview"), ready) {
            Ok(p) => *self.probe.borrow_mut() = Some(p),
            Err(e) => {
                log("error", json!({ "where": "probe", "e": e }));
                self.load_home();
            }
        }
    }

    /// Client mode: reads the saved session through the service's player (`tries` more after a
    /// failure, e.g. a web view still starting), then loads Home.
    pub(super) fn service_cookies(self: &Rc<Self>, tries: u32) {
        self.link_service();
        let Some(p) = self.player.borrow().clone() else { return self.load_home() };
        let t0 = Instant::now();
        p.cookies(Box::new(move |r| {
            with_app(|a| {
                log("probe", json!({ "ms": t0.elapsed().as_millis(), "ok": r.is_ok(), "via": "service" }));
                if ytune_core::diag::on() {
                    let ignored = matches!(&r, Ok(c) if !pl::is_logged(c) && service::ignore_signed_out_cookies());
                    diag::probe("service", t0.elapsed().as_millis(), &r, tries, ignored);
                }
                match r {
                    // the service's player has not read the profile yet but remembers a signed-in
                    // account: keep showing it (the cookies come once `logged_live` turns true)
                    Ok(c) if !pl::is_logged(&c) && service::ignore_signed_out_cookies() => a.load_home(),
                    Ok(c) => {
                        diag::caller("service_cookies");
                        a.apply_cookies(c, true)
                    }
                    Err(e) if tries > 0 => {
                        log("error", json!({ "where": "probe", "e": e, "retry": true }));
                        Timer::single_shot(Duration::from_secs(3), move || with_app(|a| a.service_cookies(tries - 1)));
                    }
                    Err(e) => {
                        log("error", json!({ "where": "probe", "e": e }));
                        a.load_home();
                    }
                }
            })
        }));
    }

    /// Client mode: the service's sign-in window changed state (`tui-login` player event).
    pub(super) fn service_login_event(self: &Rc<Self>, p: &Value) {
        match p["state"].as_str() {
            Some("open") => {
                self.ui.set_login_open(true);
                log("login", json!({ "open": true, "via": "service" }));
            }
            Some("closed") => {
                self.ui.set_login_open(false);
                log("login", json!({ "closed": true, "via": "service" }));
                let Some(pl) = self.player.borrow().clone() else { return };
                // the service already reloaded its page with the new session
                pl.cookies(Box::new(|r| {
                    with_app(|a| match r {
                        Ok(c) if pl::is_logged(&c) && !a.st.borrow().logged => {
                            log("login", json!({ "done": true, "via": "service" }));
                            diag::caller("service-login");
                            a.apply_cookies(c, true);
                            a.toast(&tr("Conectado à sua conta."));
                        }
                        Ok(_) => {}
                        Err(e) => log("error", json!({ "where": "login-cookies", "e": e })),
                    })
                }));
            }
            _ => {
                self.ui.set_login_open(false);
                log("error", json!({ "where": "login", "e": p["e"], "via": "service" }));
                self.toast(&tr("Não deu para abrir a janela de login."));
            }
        }
    }

    /// Opens the Google sign-in window (the user types their credentials there, never the app).
    pub fn login(self: &Rc<Self>) {
        if service::client() {
            // the service owns the profile's web view: its player opens the window
            self.link_service();
            if !self.svc("login", json!({})) {
                self.toast(&tr("Não deu para abrir a janela de login."));
            }
            return;
        }
        if let Some(l) = self.login.borrow().as_ref() {
            let _ = l.host.show();
            log("login", json!({ "focus": true }));
            return;
        }
        let on_page: Rc<dyn Fn(String)> = Rc::new(|url: String| {
            let host = url.split("://").nth(1).and_then(|r| r.split(['/', '?']).next()).unwrap_or("").to_string();
            log("login-page", json!({ "host": host }));
            if host != "music.youtube.com" {
                return;
            }
            with_app(|a| {
                let slot = match a.login.borrow().as_ref() {
                    Some(l) => l.wv.clone(),
                    None => return,
                };
                let wv = slot.borrow();
                let Some(wv) = wv.as_ref() else { return };
                pl::get_cookies(wv, |r| {
                    with_app(|a| match r {
                        Ok(c) if pl::is_logged(&c) => {
                            log("login", json!({ "done": true }));
                            a.close_login();
                            diag::caller("login");
                            a.apply_cookies(c, true);
                            a.reload_player();
                            a.toast(&tr("Conectado à sua conta."));
                        }
                        Ok(_) => log("login", json!({ "on_ytm_without_session": true })),
                        Err(e) => log("error", json!({ "where": "login-cookies", "e": e })),
                    })
                });
            });
        });
        let on_close = || {
            let _ = slint::invoke_from_event_loop(|| with_app(|a| a.close_login()));
        };
        diag::profile_open("login");
        match Login::open(&data_dir().join("webview"), on_page, on_close) {
            Ok(l) => {
                *self.login.borrow_mut() = Some(l);
                self.ui.set_login_open(true);
                log("login", json!({ "open": true, "url": pl::LOGIN_URL }));
            }
            Err(e) => {
                log("error", json!({ "where": "login", "e": e }));
                self.toast(&tr("Não deu para abrir a janela de login."));
            }
        }
    }

    /// Deferred: it can be called from the login WebView2's own callbacks.
    pub fn close_login(&self) {
        let l = self.login.borrow_mut().take();
        self.ui.set_login_open(false);
        if let Some(l) = l {
            let _ = l.host.hide();
            log("login", json!({ "closed": true }));
            // Never destroy the window while its WebView2 is still being created (that build pumps
            // messages, and losing its HWND mid-way took the shared browser process, and the player,
            // down): wait until it exists, or give up waiting after ~10 s.
            let l = RefCell::new(Some(l));
            let n = Cell::new(0);
            let t = Rc::new(Timer::default());
            let t2 = t.clone();
            t.start(TimerMode::Repeated, Duration::from_millis(200), move || {
                n.set(n.get() + 1);
                let built = l.borrow().as_ref().map(|l| l.wv.borrow().is_some()).unwrap_or(true);
                if built || n.get() > 50 {
                    drop(l.borrow_mut().take());
                    t2.stop();
                }
            });
            std::mem::forget(t);
        }
    }

    /// The player's WebView2 died: drop it and start a fresh one on the current track.
    pub(super) fn recover_player(self: &Rc<Self>, p: &Value) {
        // client mode, the service's stream ended: wait for it (an update restarts it and it goes
        // on with the same track) instead of playing here
        if p["service"].is_string() && service::queue_remote() {
            self.await_service(p["restarting"] == true);
            return;
        }
        let Some(old) = self.player.borrow_mut().take() else { return };
        self.ui.set_login_open(false);
        pl::reset_env();
        self.set_playing(false);
        Timer::single_shot(Duration::from_millis(200), move || drop(old));
        let (want, t) = { let st = self.st.borrow(); (st.want.clone(), st.t) };
        log("player-recover", json!({ "id": want, "t": t }));
        if ytune_core::diag::on() {
            diag::webview("recover", p);
        }
        // the service is gone for good: this app plays, with its own integrations
        self.fall_back();
        if want.is_empty() {
            return;
        }
        self.link.borrow_mut().take();
        let me = self.clone();
        // resume where it stopped (watch URL &t=)
        let first = if t >= 2.0 { format!("{want}&t={}s", t as u64) } else { want };
        Timer::single_shot(Duration::from_millis(600), move || {
            if me.player.borrow().is_some() {
                return;
            }
            if service::queue_remote() {
                // the service died: link up again (starting it), and hand it the queue if it
                // comes back empty
                me.relink_service();
            } else {
                me.spawn_player(&first);
            }
        });
    }

    pub(super) fn reload_player(&self) {
        let want = self.st.borrow().want.clone();
        if let Some(p) = self.player.borrow().as_ref() {
            if !want.is_empty() {
                p.reload(&want);
            }
        }
    }

    /// Signs out: deletes the profile's cookies (player WebView2, or a short-lived probe when the player
    /// does not exist), goes back to anonymous.
    pub fn logout(self: &Rc<Self>) {
        if service::client() {
            // the service deletes the cookies on its own player and reloads its page
            self.link_service();
            let sent = self.svc("logout", json!({}));
            log("logout", json!({ "sent": sent, "via": "service" }));
            self.api.cfg.lock().unwrap().visitor_data = None;
            diag::caller("logout");
            self.apply_cookies(HashMap::new(), true);
            self.toast(&tr("Você saiu da conta."));
            return;
        }
        let has_player = self.player.borrow().is_some();
        if has_player {
            let r = self.player.borrow().as_ref().map(|p| p.delete_cookies()).unwrap_or(Ok(()));
            log("logout", json!({ "ok": r.is_ok(), "e": r.err(), "via": "player" }));
        } else {
            let ready = Box::new(|| {
                with_app(|a| {
                    let slot = match a.probe.borrow().as_ref() {
                        Some(p) => p.wv.clone(),
                        None => return,
                    };
                    let r = slot.borrow().as_ref().map(pl::delete_all_cookies).unwrap_or(Ok(()));
                    log("logout", json!({ "ok": r.is_ok(), "e": r.err(), "via": "probe" }));
                    // Let the deletion reach the profile before the probe goes away.
                    Timer::single_shot(Duration::from_millis(1500), || with_app(|a| drop(a.probe.borrow_mut().take())));
                })
            });
            diag::profile_open("probe");
            match Probe::new(&data_dir().join("webview"), ready) {
                Ok(p) => *self.probe.borrow_mut() = Some(p),
                Err(e) => log("error", json!({ "where": "logout", "e": e })),
            }
        }
        self.api.cfg.lock().unwrap().visitor_data = None;
        diag::caller("logout");
        self.apply_cookies(HashMap::new(), true);
        self.reload_player();
        self.toast(&tr("Você saiu da conta."));
    }

    /// Refreshes the cookies from the player (Google rotates some of them) while signed in.
    pub(super) fn refresh_cookies(&self) {
        if !self.st.borrow().logged {
            return;
        }
        if let Some(p) = self.player.borrow().as_ref() {
            p.cookies(Box::new(|r| {
                if ytune_core::diag::on() {
                    let applied = matches!(&r, Ok(c) if pl::is_logged(c));
                    diag::cookie_refresh(if service::client() { "yt-ready-service" } else { "yt-ready" }, &r, applied);
                }
                if let Ok(c) = r {
                    with_app(|a| {
                        if pl::is_logged(&c) {
                            *a.api.cookies.lock().unwrap() = c;
                        }
                    })
                }
            }));
        }
    }
}
