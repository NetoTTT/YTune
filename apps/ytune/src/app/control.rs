// Player control.
use super::*;

impl App {
    // ---------------- player control ----------------

    pub(super) fn cmd(&self, c: &str) {
        if let Some(p) = self.player.borrow().as_ref() {
            p.cmd(c);
        }
    }

    pub fn toggle(self: &Rc<Self>) {
        // a DJ: the host runs it (the service hands it over)
        if self.dj_transport() {
            let playing = self.st.borrow().playing;
            self.svc(if playing { "pause" } else { "play" }, json!({}));
            return;
        }
        if self.host_owns() {
            return;
        }
        let resume = self.resume.borrow_mut().take();
        if let Some(song) = resume {
            log("resume-play", json!({ "id": song["videoId"] }));
            return self.start_radio(song);
        }
        let playing = self.st.borrow().playing;
        log("toggle", json!({ "was_playing": playing }));
        // client mode: the service also wakes a sleeping player on the same track
        if service::queue_remote() && self.svc(if playing { "pause" } else { "play" }, json!({})) {
            return;
        }
        self.cmd(if playing { "{op:'pauseVideo'}" } else { "{op:'playVideo'}" });
    }

    pub fn seek(&self, f: f32) {
        let d = self.st.borrow().dur;
        self.seek_to((d * f as f64).floor());
    }

    /// Seeks to `secs` (clamped to the track). Same rules as the seek bar: nothing during an ad,
    /// and a "Ouvir junto" guest can't move the host's position. Returns whether it seeked.
    pub fn seek_to(&self, secs: f64) -> bool {
        if self.host_owns() {
            return false;
        }
        let d = self.st.borrow().dur;
        if d > 0.0 && !self.st.borrow().ad {
            let t = (secs.clamp(0.0, d) * 1000.0).round() / 1000.0;
            log("seek", json!({ "to": t }));
            if !(service::queue_remote() && self.svc("seek", json!({ "t": t }))) {
                self.cmd(&format!("{{op:'seek',t:{t}}}"));
            }
            // show the new position right away (the player's next tick may still carry the old time)
            {
                let mut st = self.st.borrow_mut();
                st.t = t;
                st.t_at = Some(Instant::now());
                st.seek_hold = Some((t, Instant::now()));
            }
            self.ui.set_progress((t / d) as f32);
            self.ui.set_t_text(fmt_t(t).into());
            return true;
        }
        false
    }

    /// The Now Playing cover changed size on screen: fetch/resize the picture for exactly that size
    /// (rounded up to 24 px steps so a window drag doesn't re-encode on every pixel).
    pub fn big_size(&self, l: f32) {
        let l = l.round().clamp(160.0, BIG);   // the UI already snaps it to 24 px steps
        if (l - self.big_l.get()).abs() < 1.0 {
            return;
        }
        self.big_l.set(l);
        let thumb = { let st = self.st.borrow(); st.idx.and_then(|i| st.queue.get(i)).map(art_thumb) };
        if let Some(t) = thumb {
            let img = self.img(&t, l);
            if img.size().width > 0 {
                self.ui.set_big_img(img);
            }
        }
    }

    /// Text typed in the search box: suggestions after a short pause (200 ms).
    pub fn query_edited(self: &Rc<Self>, q: String) {
        let gen = self.sugg_gen.get() + 1;
        self.sugg_gen.set(gen);
        if q.trim().is_empty() {
            self.ui.set_suggestions(ModelRc::default());
            return;
        }
        let w = Rc::downgrade(self);
        self.sugg_timer.start(TimerMode::SingleShot, Duration::from_millis(200), move || {
            let Some(a) = w.upgrade() else { return };
            if a.sugg_gen.get() != gen {
                return;
            }
            let api = a.api.clone();
            let q2 = q.clone();
            bg(move || api.suggest(&q2), move |app, r| {
                if app.sugg_gen.get() != gen {
                    return;
                }
                let list: Vec<SharedString> = r.unwrap_or_default().into_iter().map(SharedString::from).collect();
                app.ui.set_suggestions(ModelRc::from(Rc::new(VecModel::from(list))));
            });
        });
    }

    pub fn set_volume(&self, f: f32) {
        let f = f.clamp(0.0, 1.0);
        self.show_volume(f);
        // client mode: the service owns the volume (wire unit: percent 0-100) and squares it for
        // the page itself, so every front end shows the same number
        let pct = (f * 100.0).round() as i64;
        if !self.svc("vol", json!({ "v": pct })) {
            // Perceptual curve: YouTube's volume is linear 0..100.
            self.cmd(&format!("{{op:'setVolume',args:[{}]}}", (f * f * 100.0).round()));
        }
    }

    /// The volume on the sliders (main and mini) and in the settings, without touching the player.
    pub(super) fn show_volume(&self, f: f32) {
        let f = f.clamp(0.0, 1.0);
        self.st.borrow_mut().volume = f;
        self.ui.set_volume(f);
        if let Some(m) = self.mini.borrow().as_ref() {
            m.win.set_volume(f);
        }
        self.save_settings();
    }

    /// Only reachable from the "Pular anúncio" button, which only exists while YouTube offers a skip.
    pub fn skip_ad(&self) {
        let can = self.ui.get_can_skip();
        let fake = FAKE_SKIP.load(std::sync::atomic::Ordering::Relaxed);
        // Diagnostics: where the OS cursor is, whether the left button is down and how long ago the
        // last physical input (mouse/keyboard) happened, to tell a real click from anything else.
        let (cursor, lbtn, idle_ms) = crate::os::input_state();
        let wp = self.ui.window().position();
        log("skip-click", json!({ "offered": can, "fake": fake, "cursor": [cursor.0, cursor.1], "win": [wp.x, wp.y],
            "lbtn_down": lbtn, "last_input_ms": idle_ms }));
        if can && !fake {
            if let Some(p) = self.player.borrow().as_ref() {
                p.skip_ad();
            }
        }
    }
}
