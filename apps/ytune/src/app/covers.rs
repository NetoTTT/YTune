// Covers and themes.
use super::*;

impl App {
    // ---------------- covers & themes ----------------

    pub fn on_cover(&self, url: &str, px: u32, b: Buf) {
        let img = slint::Image::from_rgba8(b.clone());
        let fill = |m: &VecModel<Item>| {
            for i in 0..m.row_count() {
                let mut r = m.row_data(i).unwrap();
                if r.thumb == url && r.img.size().width != px {
                    r.img = img.clone();
                    m.set_row_data(i, r);
                }
            }
        };
        if px == self.px(HEAD) && self.detail_meta.borrow()["headThumb"].as_str().or(self.detail_meta.borrow()["thumb"].as_str()) == Some(url) {
            self.ui.set_d_img(img.clone());
            self.st.borrow_mut().detail_accents = Some(theme::from_cover(b.as_bytes()));
            self.refresh_cover_theme();
        }
        for (which, page) in [0, 1, LIBRARY, DETAIL].into_iter().zip(self.pages()) {
            let data = page.data.borrow();
            for (si, m) in page.items.borrow().iter().enumerate() {
                let rows = data[si]["type"] == "rows";
                if px == self.px(if rows { ROW } else { self.card_for(which) }) {
                    fill(m);
                }
            }
        }
        if px == self.px(ROW) {
            fill(&self.queue_model);
            // the "Salvar" modal's songs and playlists
            if self.ui.get_save_open() {
                save::fill_cover(&self.ui.get_save_songs(), url, &img);
                save::fill_cover(&self.ui.get_save_playlists(), url, &img);
            }
            // the room page's rows (the host's window, the room queue, suggestions)
            let t = self.together.borrow();
            let shown = t.role != 0 && [&t.up_next, &t.queue, &t.suggestions].iter().any(|l| l.iter().any(|e| e.thumb == url));
            drop(t);
            if shown {
                self.refresh_likers();
            }
        }
        if px == self.px(together::LIKER) && self.together.borrow().room.photos.iter().any(|(_, p)| p == url) {
            self.refresh_likers();
        }
        if px == self.px(AVATAR) && *self.account_photo.borrow() == url {
            self.ui.set_account_img(img.clone());
        }
        let cur = {
            let st = self.st.borrow();
            st.idx.and_then(|i| st.queue.get(i)).map(art_thumb)
                .or_else(|| self.resume.borrow().as_ref().map(art_thumb))
        };
        if cur.as_deref() == Some(url) {
            if px == self.px(BAR) {
                self.ui.set_now_img(img.clone());
                self.cover_theme_from(&b);
            }
            if px == self.px(self.mini_l.get()) {
                if let Some(m) = self.mini.borrow().as_ref() {
                    m.win.set_img(img.clone());
                }
            }
            if px == self.px(self.big_l.get()) {
                // a source smaller than asked for comes back at its own size: the UI caps the cover there
                self.ui.set_big_src(if b.width() < px { b.width() as i32 } else { 0 });
                self.ui.set_big_img(img);
            }
        }
    }

    pub(super) fn apply_cover_theme(&self, thumb: &str) {
        if let Some(b) = self.covers.cached(thumb, self.px(BAR)) {
            self.cover_theme_from(&b);
        }
    }

    pub(super) fn cover_theme_from(&self, b: &Buf) {
        let acc = theme::from_cover(b.as_bytes());
        {
            let mut st = self.st.borrow_mut();
            st.cover_accents = Some(acc);
            st.badge_auto = discord::badge_pick(theme::two_colours(b.as_bytes()));
        }
        self.push_presence();
        self.refresh_cover_theme();
    }

    /// Header picture of the page already in the cache: take its colours now.
    pub(super) fn detail_theme_cached(&self, url: &str) {
        if url.is_empty() {
            return;
        }
        if let Some(b) = self.covers.cached(url, self.px(HEAD)) {
            self.st.borrow_mut().detail_accents = Some(theme::from_cover(b.as_bytes()));
            self.refresh_cover_theme();
        }
    }

    /// "Follow the cover": on an album / playlist / artist page the app takes that page's colours;
    /// anywhere else (or with Now Playing open) it follows the track that is playing. Fixed themes
    /// are left alone.
    pub fn refresh_cover_theme(&self) {
        let acc = {
            let st = self.st.borrow();
            if st.theme != theme::COVER {
                return;
            }
            let on_page = self.ui.get_page() == DETAIL && !self.ui.get_expanded();
            (if on_page { st.detail_accents.or(st.cover_accents) } else { st.cover_accents }).unwrap_or(PRESETS[0].1)
        };
        self.paint(acc);
        log("theme", json!({ "mode": "cover", "accents": acc.iter().map(|c| format!("#{c:06x}")).collect::<Vec<_>>() }));
    }

    pub fn set_theme(&self, i: usize) {
        let i = i.min(theme::COVER);
        self.st.borrow_mut().theme = i;
        self.ui.set_theme_index(i as i32);
        let acc = if i == theme::COVER { self.st.borrow().cover_accents.unwrap_or(PRESETS[0].1) } else { PRESETS[i].1 };
        self.paint(acc);
        log("theme", json!({ "i": i }));
        self.save_settings();
    }

    /// Animates the theme to `acc` (~350 ms, ease-out) instead of switching instantly.
    pub(super) fn paint(&self, acc: [u32; 3]) {
        if self.st.borrow().target == Some(acc) {
            return;
        }
        self.st.borrow_mut().target = Some(acc);
        if let Some(t) = self.tray.borrow().as_ref() {
            t.set_accents(acc);
        }
        let to = theme::palette(acc);
        let Some(from) = self.st.borrow().shown else {
            self.put_palette(&to);
            return;
        };
        let start = Instant::now();
        let ms = FADE_MS.load(std::sync::atomic::Ordering::Relaxed) as f32;
        self.fade.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            with_app(|a| {
                let k = (start.elapsed().as_secs_f32() * 1000.0 / ms).min(1.0);
                let e = 1.0 - (1.0 - k).powi(3);
                a.put_palette(&theme::lerp(&from, &to, e));
                if k >= 1.0 {
                    a.fade.stop();
                    log("theme-fade", json!({ "ms": start.elapsed().as_millis() }));
                }
            })
        });
    }

    /// UI font of the current language on every open window (CJK need their own system font).
    pub(super) fn put_font(&self) {
        let f: SharedString = crate::i18n::ui_font(crate::i18n::current()).into();
        self.ui.global::<Theme>().set_font(f.clone());
        if let Some(m) = self.mini.borrow().as_ref() {
            m.win.global::<Theme>().set_font(f.clone());
        }
        if let Some(t) = self.toast.borrow().as_ref() {
            t.global::<Theme>().set_font(f);
        }
    }

    pub(super) fn put_palette(&self, p: &theme::Palette) {
        let put = put_theme;
        put(&self.ui.global::<Theme>(), p);
        if let Some(m) = self.mini.borrow().as_ref() {
            put(&m.win.global::<Theme>(), p);
        }
        if let Some(t) = self.toast.borrow().as_ref() {
            put(&t.global::<Theme>(), p);
        }
        self.st.borrow_mut().shown = Some(*p);
        self.apply_glass();
    }

    /// See-through surfaces over the window effect: main window bg/panels, floating card paper.
    pub(super) fn apply_glass(&self) {
        let Some(p) = self.st.borrow().shown else { return };
        let c = |i: usize| theme::color(p[i]);
        let a = if self.ui.get_fx_main() > 0 { self.ui.get_fx_main_alpha() } else { 1.0 };
        let th = self.ui.global::<Theme>();
        th.set_bg(c(3).with_alpha(a));
        th.set_panel(c(4).with_alpha(a));
        th.set_panel2(c(5).with_alpha(a));
        if let Some(m) = self.mini.borrow().as_ref() {
            let a = if self.ui.get_fx_mini() > 0 { self.ui.get_fx_mini_alpha() } else { 1.0 };
            let th = m.win.global::<Theme>();
            th.set_edge(c(13).with_alpha(a));
            th.set_paper(c(6).with_alpha(a));
            th.set_paper2(c(7).with_alpha(a));
        }
    }

    /// Window effect for the main window (0) or the floating player (1).
    pub fn set_fx(&self, which: i32, i: i32) {
        let i = i.clamp(0, 5);
        if which == 0 {
            self.ui.set_fx_main(i);
            self.set_setting("fx_main_v2", json!(i));
            if let Some(h) = crate::player::hwnd_of(self.ui.window()) {
                crate::fx::apply(h, i);
            }
        } else {
            self.ui.set_fx_mini(i);
            self.set_setting("fx_mini_v2", json!(i));
            if let Some(m) = self.mini.borrow().as_ref() {
                if let Some(h) = crate::player::hwnd_of(m.win.window()) {
                    crate::fx::apply(h, i);
                }
            }
        }
        self.apply_glass();
    }

    pub fn set_fx_alpha(&self, which: i32, a: f32) {
        let a = a.clamp(0.0, 1.0);
        if which == 0 {
            self.ui.set_fx_main_alpha(a);
            self.set_setting("fx_main_alpha", json!(a));
        } else {
            self.ui.set_fx_mini_alpha(a);
            self.set_setting("fx_mini_alpha", json!(a));
        }
        self.apply_glass();
    }
}
