// Messages from the hidden player (player_bridge.js).
use super::*;

impl App {
    // ---------------- bridge ----------------

    pub fn bridge(self: &Rc<Self>, v: Value) {
        let ev = v["ev"].as_str().unwrap_or("?");
        let p = &v["p"];
        match ev {
            "process-failed" => {
                if ytune_core::diag::on() {
                    diag::webview("process-failed", p);
                }
                self.recover_player(p)
            }
            // client mode: the sign-in window lives in the service
            "tui-login" => self.service_login_event(p),
            "yt-time" => {
                let (t, d) = (p["t"].as_f64().unwrap_or(0.0), p["d"].as_f64().unwrap_or(0.0));
                let ad = p["ad"].as_bool().unwrap_or(false);
                // right after a seek, ignore ticks that still report the old position (up to 2 s)
                let stale = match self.st.borrow().seek_hold {
                    Some((to, at)) => at.elapsed() < Duration::from_millis(2000) && (t - to).abs() > 2.5,
                    None => false,
                };
                if !stale {
                    self.st.borrow_mut().seek_hold = None;
                }
                if !ad && !stale && p["id"].as_str() == Some(&self.st.borrow().want) {
                    {
                        let mut st = self.st.borrow_mut();
                        st.dur = d;
                        st.t = t;
                        st.t_at = Some(Instant::now());
                    }
                    self.ui.set_progress(if d > 0.0 { (t / d) as f32 } else { 0.0 });
                    self.ui.set_t_text(fmt_t(t).into());
                    if d > 0.0 {
                        self.ui.set_d_text(fmt_t(d).into());
                    }
                }
                self.set_playing(p["s"].as_i64() == Some(1));
                {
                    // listening time for scrobbling: only real playback of the wanted track counts
                    let on_want = p["id"].as_str() == Some(&self.st.borrow().want);
                    let playing = p["s"].as_i64() == Some(1) && on_want && !stale;
                    let (tt, dd) = if on_want && !ad { (t, d) } else { (self.st.borrow().t, self.st.borrow().dur) };
                    if let Some(s) = self.scrobbler.borrow_mut().as_mut() {
                        s.tick(tt, dd, playing, ad);
                    }
                }
                if !ad {
                    self.push_presence();
                    // The ad flag only changes on "yt-ad" edges: a missed edge must not leave the
                    // app (and the queue) in "ad" mode while the track is back.
                    if self.st.borrow().ad {
                        log("ad-clear", json!({ "via": "yt-time" }));
                        self.apply_ad(false, false);
                    }
                    // Track over while the ad flag was up (its state-0 edge was ignored then).
                    let (want, ended_for, fresh) = {
                        let st = self.st.borrow();
                        (st.want.clone(), st.ended_for.clone(), st.started.map(|t| t.elapsed() < Duration::from_secs(3)).unwrap_or(false))
                    };
                    if p["s"].as_i64() == Some(0) && p["id"].as_str() == Some(&want) && ended_for != want && !fresh {
                        self.st.borrow_mut().ended_for = want.clone();
                        log("ended", json!({ "id": want, "via": "yt-time" }));
                        self.ended();
                    }
                }
                self.mini_sync();
            }
            "yt-state" => {
                let state = p["s"].as_i64().unwrap_or(-1);
                self.set_playing(state == 1);
                let id = p["id"].as_str().unwrap_or("").to_string();
                let (ad, want, ended_for, fresh) = {
                    let st = self.st.borrow();
                    (st.ad, st.want.clone(), st.ended_for.clone(), st.started.map(|t| t.elapsed() < Duration::from_secs(3)).unwrap_or(false))
                };
                if state == 0 && !ad && id == want && ended_for != want && !fresh {
                    self.st.borrow_mut().ended_for = want;
                    log("ended", json!({ "id": id, "early": p["early"] }));
                    self.ended();
                }
            }
            "yt-ad" => {
                let ad = p["ad"].as_bool().unwrap_or(false);
                let cd = (p["cd"].as_i64().unwrap_or(-1) as i32, p["left"].as_i64().unwrap_or(-1) as i32);
                if cd != self.ad_cd.get() {
                    self.ad_cd_at.set(Instant::now());
                }
                self.ad_cd.set(cd);
                self.apply_ad(ad, ad && p["skip"].as_bool().unwrap_or(false));
            }
            "yt-ad-stale" => {
                // The bridge's watchdog dropped an ad that looks stale (never a skip). If our track had
                // already reached its end, move on. Otherwise give it 4 s: if the track is not playing
                // and moving by then, reload it to unstick the page.
                self.apply_ad(false, false);
                let (want, t, d, ended_for) = {
                    let st = self.st.borrow();
                    (st.want.clone(), st.t, st.dur, st.ended_for.clone())
                };
                let near_end = d > 0.0 && t >= d - 3.0;
                log("ad-stale", json!({ "why": p["why"], "near_end": near_end, "t": t, "d": d }));
                if near_end && ended_for != want {
                    self.st.borrow_mut().ended_for = want;
                    self.ended();
                } else if !want.is_empty() {
                    let w = Rc::downgrade(self);
                    Timer::single_shot(Duration::from_secs(4), move || {
                        let Some(a) = w.upgrade() else { return };
                        let (same, playing, t2) = {
                            let st = a.st.borrow();
                            (st.want == want, st.playing && !st.ad, st.t)
                        };
                        let moving = playing && (t2 - t).abs() > 1.0;
                        log("ad-stale-check", json!({ "playing": playing, "moving": moving, "reload": same && !moving }));
                        if same && !moving {
                            a.cmd(&format!("{{op:'load',id:{}}}", serde_json::to_string(&want).unwrap()));
                        }
                    });
                }
            }
            // client mode: the service keeps the player on the queue's track
            "yt-foreign" | "yt-media" if service::queue_remote() => {}
            "yt-foreign" => {
                // YouTube Music started its own pick (autoplay): our queue takes over right away.
                let want = self.st.borrow().want.clone();
                if !want.is_empty() && p["id"].as_str() != Some(&want) {
                    self.cmd(&format!("{{op:'load',id:{}}}", serde_json::to_string(&want).unwrap()));
                }
            }
            "yt-ready" => {
                self.refresh_cookies();
                // client mode: the service set the page's volume itself (it owns it)
                if !service::client() {
                    let vol = self.st.borrow().volume;
                    self.set_volume(vol);
                }
                // A track picked while the page was still loading.
                let want = self.st.borrow().want.clone();
                if !want.is_empty() && p["id"].as_str() != Some(&want) && !service::queue_remote() {
                    self.cmd(&format!("{{op:'load',id:{}}}", serde_json::to_string(&want).unwrap()));
                }
            }
            "yt-cfg" => {
                let mut c = self.api.cfg.lock().unwrap();
                c.client_version = p["clientVersion"].as_str().map(String::from).or(c.client_version.take());
                c.visitor_data = p["visitorData"].as_str().map(String::from).or(c.visitor_data.take());
            }
            "yt-error" => {
                let id = p["id"].as_str().unwrap_or("").to_string();
                if ytune_core::diag::on() {
                    diag::bridge_error(ev, p, id == self.st.borrow().want);
                }
                if id == self.st.borrow().want {
                    // The player sometimes reports an error and then plays fine: only skip if the track
                    // really did not move, and never leave the notice on screen.
                    let t0 = self.st.borrow().t;
                    self.ui.set_status(tr("Faixa indisponível, pulando…").into());
                    let w = Rc::downgrade(self);
                    Timer::single_shot(Duration::from_millis(1500), move || {
                        if let Some(a) = w.upgrade() {
                            let (same, moving) = { let st = a.st.borrow(); (st.want == id, st.playing && st.t > t0 + 0.4) };
                            a.ui.set_status("".into());
                            log("yt-error-check", json!({ "id": id, "skip": same && !moving }));
                            if same && !moving {
                                a.step(1);
                            }
                        }
                    });
                }
            }
            "yt-media" => match p.as_str() {
                Some("next") => self.step(1),
                Some("prev") => self.prev(),
                _ => {}
            },
            _ => {}
        }
        // yt-time comes about 4 times a second: every one only for the test driver's --log file
        // (it reads playback progress from it), otherwise once every 30 s
        if ytune_core::log::active() && (ev != "yt-time" || ytune_core::log::verbose() || ytune_core::diag::every!(30_000)) {
            log(ev, p.clone());
        }
    }

    /// The track ended by itself: local mode moves on here; in client mode the service does
    /// (its `now` event brings the next track).
    fn ended(self: &Rc<Self>) {
        if !service::queue_remote() {
            self.advance();
        }
    }

    pub(super) fn apply_ad(self: &Rc<Self>, ad: bool, skip: bool) {
        if self.st.borrow().ad != ad {
            log("ad", json!({ "ad": ad, "can_skip": skip }));
        }
        self.st.borrow_mut().ad = ad;
        self.push_presence();
        self.ui.set_ad(ad);
        self.ui.set_can_skip(skip);
        if let Some(pl) = self.player.borrow().as_ref() {
            pl.set_ad(ad);
        }
        self.mini_sync();
        self.toast_sync();
    }

    /// Settings language picker: 0 = Windows language, then crate::i18n::LANGS.
    pub fn set_lang(self: &Rc<Self>, i: i32) {
        let i = i.clamp(0, crate::i18n::LANGS.len() as i32);
        let setting = if i == 0 { "auto" } else { crate::i18n::LANGS[i as usize - 1] };
        let code = crate::i18n::resolve(setting);
        let changed = code != crate::i18n::current();
        crate::i18n::set(code);
        self.ui.set_lang_index(i);
        self.set_setting("lang", json!(setting));
        log("lang", json!({ "setting": setting, "code": code }));
        if !changed {
            return;
        }
        self.put_font();
        if let Some(t) = self.tray.borrow().as_ref() {
            t.relabel();
        }
        let opts = self.ui.get_theme_opts();
        for (r, name) in theme_names().into_iter().enumerate() {
            if let Some(mut o) = opts.row_data(r) {
                o.name = name.into();
                opts.set_row_data(r, o);
            }
        }
        // Texts computed in Rust are not re-rendered; YouTube's own shelf titles follow `hl` on reload.
        self.ui.set_status("".into());
        self.load_home();
    }

    pub fn set_skip_mode(self: &Rc<Self>, m: i32) {
        let m = m.clamp(0, 2);
        self.skip_mode.set(m);
        self.ui.set_skip_mode(m);
        self.set_setting("skip_mode", json!(m));
        self.toast_sync();
    }

    /// Corner notice while an ad plays (skip mode 1/2); with mode 2 it also clicks YouTube's own skip
    /// button once YouTube offers it (at most 3 tries per ad, 1.5 s apart).
    pub(super) fn toast_sync(self: &Rc<Self>) {
        let mode = self.skip_mode.get();
        let fake = FAKE_SKIP.load(std::sync::atomic::Ordering::Relaxed);
        let ad = self.st.borrow().ad || fake;
        let skip = self.ui.get_can_skip();
        if mode == 0 || !ad {
            self.toast_watch.stop();
            // a shown Slint window stays alive on its own: hide it before dropping the handle
            if let Some(t) = self.toast.borrow_mut().take() {
                let _ = t.hide();
            }
            self.auto_skip.set((0, None));
            self.toast_hidden.set(false);
            return;
        }
        let (cd, left) = self.ad_cd.get();
        if self.toast_hidden.get() {
            // the ad flag can linger after a skip: stay hidden until a new ad counts down
            if !skip && cd > 0 {
                self.toast_hidden.set(false);
                self.auto_skip.set((0, None));
            } else {
                return;
            }
        }
        if self.toast.borrow().is_none() {
            crate::os::next_window(2);
            match crate::SkipToast::new() {
                Ok(t) => {
                    t.global::<Theme>().set_font(crate::i18n::ui_font(crate::i18n::current()).into());
                    let w = Rc::downgrade(self);
                    t.on_skip(move || {
                        if let Some(a) = w.upgrade() {
                            a.skip_ad();
                            a.toast_hide_later();
                        }
                    });
                    let w = Rc::downgrade(self);
                    t.on_dismiss(move || {
                        if let Some(a) = w.upgrade() {
                            // hidden for this ad only
                            a.toast_hide();
                        }
                    });
                    if let Some(p) = self.st.borrow().shown {
                        put_theme(&t.global::<Theme>(), &p);
                    }
                    let k = t.window().scale_factor();
                    let (pw, ph) = ((300.0 * k).round() as i32, (64.0 * k).round() as i32);
                    let (wx, wy, ww, wh) = crate::os::work_area(0, 0);
                    let (x, y) = (wx + ww - pw - 16, wy + wh - ph - 16);
                    t.window().set_position(slint::PhysicalPosition::new(x, y));
                    if t.show().is_ok() {
                        crate::os::toast_shown(&t, x, y, pw, ph);
                    }
                    log("skip-toast", json!({ "open": true, "mode": mode }));
                    // The ad flag can linger after the ad ended: once the countdown has not moved for
                    // 2.5 s (a playing ad changes it every second), the notice hides itself.
                    self.ad_cd_at.set(Instant::now());
                    let w = Rc::downgrade(self);
                    self.toast_watch.start(TimerMode::Repeated, Duration::from_millis(500), move || {
                        let Some(a) = w.upgrade() else { return };
                        if a.ad_cd_at.get().elapsed() > Duration::from_millis(2500) && !a.toast_hidden.get()
                            && !FAKE_SKIP.load(std::sync::atomic::Ordering::Relaxed) {
                            log("skip-toast", json!({ "hide": "stalled", "cd": a.ad_cd.get() }));
                            a.toast_hide();
                        }
                    });
                    *self.toast.borrow_mut() = Some(t);
                }
                Err(e) => log("error", json!({ "where": "skip-toast", "e": e.to_string() })),
            }
        }
        if let Some(t) = self.toast.borrow().as_ref() {
            t.set_count(if fake && !skip { 3 } else { cd });
            t.set_left(left);
            t.set_can_skip(skip);
            t.set_auto(mode == 2);
        }
        // client mode: the service presses YouTube's Skip itself ("auto_skip_ads")
        if mode == 2 && skip && !fake && !service::queue_remote() {
            let (n, last) = self.auto_skip.get();
            if n < 3 && last.map(|t| t.elapsed() > Duration::from_millis(1500)).unwrap_or(true) {
                self.auto_skip.set((n + 1, Some(Instant::now())));
                log("auto-skip", json!({ "try": n + 1 }));
                if let Some(p) = self.player.borrow().as_ref() {
                    p.skip_ad();
                }
                self.toast_hide_later();
            }
        }
    }

    /// Hides the notice for the current ad: the window is hidden right away (Win32) and dropped on the
    /// next turn of the event loop (never from inside its own callback).
    pub(super) fn toast_hide(self: &Rc<Self>) {
        self.toast_hidden.set(true);
        self.toast_watch.stop();
        if let Some(t) = self.toast.borrow().as_ref() {
            crate::os::toast_hide(t.window());
        }
        let w = Rc::downgrade(self);
        Timer::single_shot(Duration::from_millis(0), move || {
            if let Some(a) = w.upgrade() {
                if a.toast_hidden.get() {
                    if let Some(t) = a.toast.borrow_mut().take() {
                        let _ = t.hide();
                    }
                }
            }
        });
    }

    /// After a skip was sent: the notice goes away 1.5 s later even if the ad flag is slow to drop.
    pub(super) fn toast_hide_later(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        Timer::single_shot(Duration::from_millis(1500), move || {
            if let Some(a) = w.upgrade() {
                a.toast_hide();
            }
        });
    }
}
