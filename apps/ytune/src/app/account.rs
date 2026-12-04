// Account and session.
use super::*;

impl App {
    // ---------------- account ----------------

    /// Puts the profile's Google cookies into the InnerTube client (empty map = anonymous) and refreshes
    /// what depends on the session (account chip, home).
    pub(super) fn apply_cookies(self: &Rc<Self>, c: HashMap<String, String>, reload_home: bool) {
        let logged = pl::is_logged(&c);
        log("auth", json!({ "logged": logged, "cookies": c.len() }));
        *self.api.cookies.lock().unwrap() = if logged { c } else { HashMap::new() };
        self.st.borrow_mut().logged = logged;
        self.ui.set_logged(logged);
        self.set_setting("logged", json!(logged));
        if logged {
            let api = self.api.clone();
            bg(move || api.account(), |app, r| match r {
                Ok(a) => {
                    log("account", json!({ "has_name": a["name"].as_str().map(|n| !n.is_empty()), "has_photo": a["photo"].as_str().map(|n| !n.is_empty()) }));
                    app.ui.set_account_name(s(&a["name"]));
                    app.ui.set_account_handle(s(&a["handle"]));
                    let photo = a["photo"].as_str().unwrap_or("").to_string();
                    *app.account_photo.borrow_mut() = photo.clone();
                    app.ui.set_account_img(app.img(&photo, AVATAR));
                }
                Err(e) => log("error", json!({ "where": "account", "e": e })),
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

    /// Startup with a saved session: reads the cookies through a short-lived hidden WebView2 (the
    /// player only exists after the first play), then drops it.
    pub(super) fn probe_cookies(self: &Rc<Self>) {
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
                        // Never destroy a WebView2 inside one of its own callbacks.
                        let p = a.probe.borrow_mut().take();
                        Timer::single_shot(Duration::from_millis(200), move || drop(p));
                        match r {
                            Ok(c) => a.apply_cookies(c, true),
                            Err(e) => {
                                log("error", json!({ "where": "probe", "e": e }));
                                a.load_home();
                            }
                        }
                    })
                });
            })
        });
        match Probe::new(&data_dir().join("webview"), ready) {
            Ok(p) => *self.probe.borrow_mut() = Some(p),
            Err(e) => {
                log("error", json!({ "where": "probe", "e": e }));
                self.load_home();
            }
        }
    }

    /// Opens the Google sign-in window (the user types their credentials there, never the app).
    pub fn login(self: &Rc<Self>) {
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
    pub(super) fn recover_player(self: &Rc<Self>) {
        let Some(old) = self.player.borrow_mut().take() else { return };
        pl::reset_env();
        self.set_playing(false);
        Timer::single_shot(Duration::from_millis(200), move || drop(old));
        let (want, t) = { let st = self.st.borrow(); (st.want.clone(), st.t) };
        log("player-recover", json!({ "id": want, "t": t }));
        if want.is_empty() {
            return;
        }
        let Some(m) = self.on_msg.borrow().clone() else { return };
        let me = self.clone();
        // resume where it stopped (watch URL &t=)
        let first = if t >= 2.0 { format!("{want}&t={}s", t as u64) } else { want };
        Timer::single_shot(Duration::from_millis(600), move || {
            if me.player.borrow().is_none() {
                *me.player.borrow_mut() = Some(Player::start(data_dir().join("webview"), &first, m));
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
            match Probe::new(&data_dir().join("webview"), ready) {
                Ok(p) => *self.probe.borrow_mut() = Some(p),
                Err(e) => log("error", json!({ "where": "logout", "e": e })),
            }
        }
        self.api.cfg.lock().unwrap().visitor_data = None;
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
