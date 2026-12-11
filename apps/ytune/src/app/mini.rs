// Tray mini player.
use super::*;

impl App {
    // ---------------- tray mini player ----------------

    /// Tray click: opens the mini player at the icon, or closes it. A click right after it closed by
    /// losing the focus is that same click (the tray took the focus), so it does not reopen it.
    pub fn toggle_mini(self: &Rc<Self>, anchor: Option<(i32, i32)>) {
        if self.mini.borrow().is_some() {
            return self.close_mini("toggle");
        }
        if let Some(t) = self.mini_closed_at.get() {
            if t.elapsed() < Duration::from_millis(350) {
                log("mini", json!({ "ignored": "just closed" }));
                return;
            }
        }
        let on_lost = || {
            with_app(|a| {
                if !a.mini_pinned.get() {
                    a.close_mini("focus");
                }
            })
        };
        match Mini::open(&data_dir(), anchor, on_lost) {
            Ok(m) => {
                m.win.set_pinned(self.mini_pinned.get());
                m.win.global::<Theme>().set_font(crate::i18n::ui_font(crate::i18n::current()).into());
                let w = Rc::downgrade(self);
                m.win.on_act(move |op| {
                    if let Some(a) = w.upgrade() {
                        a.mini_act(op.as_str());
                    }
                });
                let w = Rc::downgrade(self);
                m.win.on_seek(move |f| {
                    if let Some(a) = w.upgrade() {
                        a.seek(f);
                    }
                });
                let w = Rc::downgrade(self);
                m.win.on_drag(move || {
                    if let Some(a) = w.upgrade() {
                        if let Some(m) = a.mini.borrow().as_ref() {
                            m.drag();
                        }
                    }
                });
                let w = Rc::downgrade(self);
                m.win.on_resize(move |ht| {
                    if let Some(a) = w.upgrade() {
                        if let Some(m) = a.mini.borrow().as_ref() {
                            m.resize(ht);
                        }
                    }
                });
                let w = Rc::downgrade(self);
                m.win.on_set_volume(move |f| {
                    if let Some(a) = w.upgrade() {
                        a.set_volume(f);
                    }
                });
                let w = Rc::downgrade(self);
                m.win.on_cover_size(move |l| {
                    if let Some(a) = w.upgrade() {
                        a.mini_cover(l);
                    }
                });
                // the init cover-size fired before the handler existed: take the real size now
                let l = m.win.get_cover();
                self.mini_l.set(((l / 8.0).round() * 8.0).clamp(64.0, 520.0));
                if let Some(h) = crate::player::hwnd_of(m.win.window()) {
                    crate::fx::apply(h, self.ui.get_fx_mini());
                }
                *self.mini.borrow_mut() = Some(m);
                let shown = self.st.borrow().shown;
                if let Some(p) = shown {
                    self.put_palette(&p);
                }
                self.mini_sync();
            }
            Err(e) => log("error", json!({ "where": "mini", "e": e })),
        }
    }

    /// The mini player's cover changed size (window resized): render the picture at that size.
    pub(super) fn mini_cover(&self, l: f32) {
        let l = ((l / 8.0).round() * 8.0).clamp(64.0, 520.0);
        if (l - self.mini_l.get()).abs() < 1.0 {
            return;
        }
        self.mini_l.set(l);
        let thumb = { let st = self.st.borrow(); st.idx.and_then(|i| st.queue.get(i)).map(art_thumb) };
        if let (Some(t), Some(m)) = (thumb, self.mini.borrow().as_ref()) {
            let img = self.img(&t, l);
            if img.size().width > 0 {
                m.win.set_img(img);
            }
        }
    }

    /// Deferred drop: this can run inside the mini window's own callbacks / timer.
    pub fn close_mini(&self, why: &str) {
        let m = self.mini.borrow_mut().take();
        if let Some(m) = m {
            m.save_pos(&data_dir());
            let _ = m.win.hide();
            self.mini_closed_at.set(Some(Instant::now()));
            log("mini", json!({ "closed": why }));
            Timer::single_shot(Duration::from_millis(50), move || drop(m));
            compact_heap_soon();
        }
    }

    pub(super) fn mini_act(self: &Rc<Self>, op: &str) {
        log("mini-act", json!({ "op": op }));
        match op {
            "prev" => self.prev(),
            "next" => self.step(1),
            "toggle" => self.toggle(),
            "like" => self.like(),
            "dislike" => self.dislike(),
            "open" => {
                self.close_mini("open");
                self.show_window();
            }
            "close" => self.close_mini("esc"),
            "skip" => self.skip_ad(),
            "pin" => {
                let on = !self.mini_pinned.get();
                self.mini_pinned.set(on);
                let _ = std::fs::write(data_dir().join("mini_pin"), if on { "1" } else { "0" });
                if let Some(m) = self.mini.borrow().as_ref() {
                    m.win.set_pinned(on);
                }
            }
            _ => {}
        }
    }

    /// Pushes the current state to the mini player (no-op while it is closed).
    pub(super) fn mini_sync(&self) {
        let m = self.mini.borrow();
        let Some(m) = m.as_ref() else { return };
        let w = &m.win;
        let st = self.st.borrow();
        let x = st.idx.and_then(|i| st.queue.get(i));
        w.set_has_track(x.is_some());
        if let Some(x) = x {
            let thumb_s = art_thumb(x);
            let thumb = thumb_s.as_str();
            if w.get_track_title() != s(&x["title"]) || w.get_thumb() != thumb {
                w.set_track_title(s(&x["title"]));
                w.set_artist(song_sub(x).into());
                w.set_thumb(thumb.into());
                w.set_img(self.img(thumb, self.mini_l.get()));
            }
        }
        w.set_playing(st.playing);
        w.set_ad(st.ad || FAKE_MINI_AD.load(std::sync::atomic::Ordering::Relaxed));
        w.set_can_skip(self.ui.get_can_skip());
        w.set_volume(st.volume);
        w.set_rating(st.rating.as_str().into());
        w.set_progress(if st.dur > 0.0 { (st.t / st.dur) as f32 } else { 0.0 });
    }

    pub(super) fn set_playing(&self, playing: bool) {
        if self.st.borrow().playing != playing || self.ui.get_playing() != playing {
            self.st.borrow_mut().playing = playing;
            self.ui.set_playing(playing);
            if let Some(t) = self.tray.borrow().as_ref() {
                t.set_playing(playing);
            }
            self.push_presence();
            self.mini_sync();
        }
    }
}
