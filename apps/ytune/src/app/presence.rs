// Discord.
use super::*;

impl App {
    // ---------------- discord ----------------

    /// Sends the current track to the Discord worker when something visible changed (track, play state,
    /// like, duration, or the position jumped more than 2 s from the wall clock, i.e. a seek).
    pub(super) fn push_presence(&self) {
        if service::client() {
            // the service shows the presence: it only needs the badge colour picked from the cover
            let hue = self.st.borrow().badge_auto as u64;
            if self.sent_hue.get() != Some(hue) {
                self.sent_hue.set(Some(hue));
                self.svc("config", json!({ "badge_hue": hue }));
            }
            return;
        }
        let p = {
            let st = self.st.borrow();
            let Some(x) = st.idx.and_then(|i| st.queue.get(i)) else { return };
            Presence {
                video_id: st.want.clone(),
                title: x["title"].as_str().unwrap_or("").into(),
                artist: song_sub(x),
                thumb: art_thumb(x),
                playing: st.playing && !st.ad,
                start: discord::now_secs() - st.t.max(0.0) as i64,
                d: st.dur,
                liked: st.rating == "like",
                badge: self.badge_url(&st),
            }
        };
        let same = self.st.borrow().presence.as_ref().map(|o| {
            o.video_id == p.video_id && o.title == p.title && o.playing == p.playing && o.liked == p.liked && o.badge == p.badge
                && (o.d - p.d).abs() < 1.5 && (!p.playing || (o.start - p.start).abs() <= 2)
        });
        if same == Some(true) {
            return;
        }
        self.st.borrow_mut().presence = Some(p.clone());
        crate::os::media_update(&p);
        if let Some(d) = self.discord.borrow().as_ref() {
            d.update(p);
        }
    }

    /// Liked badge: chosen style, in the chosen hue or (auto) the hue nearest to the current accent.
    pub(super) fn badge_url(&self, st: &St) -> String {
        let style = self.ui.get_badge_style().clamp(0, 1) as usize;
        let c = self.ui.get_badge_color();
        let hue = if c > 0 { (c - 1) as usize } else { st.badge_auto };
        discord::badge_url(style, hue)
    }

    pub fn set_badge(&self, style: i32, color: i32) {
        self.ui.set_badge_style(style.clamp(0, 1));
        self.ui.set_badge_color(color.clamp(0, discord::BADGE_GRADIENTS.len() as i32));
        self.set_setting("discord_badge", json!([style, color]));
        self.push_presence();
    }

    pub(super) fn discord_config(&self) {
        let s = self.settings.borrow();
        let on = s["discord"].as_bool().unwrap_or(true);
        let bar = discord::Bar::from_str(s["discord_bar"].as_str().unwrap_or("full"));
        drop(s);
        self.ui.set_discord_on(on);
        self.ui.set_discord_bar(match bar {
            discord::Bar::Full => 0,
            discord::Bar::Elapsed => 1,
            discord::Bar::None => 2,
        });
        if let Some(d) = self.discord.borrow().as_ref() {
            d.config(on, bar);
        }
        log("discord-config", json!({ "on": on, "bar": bar.as_str() }));
    }

    pub fn set_discord(&self, on: bool) {
        self.set_setting("discord", json!(on));
        self.discord_config();
    }

    pub fn set_discord_bar(&self, i: i32) {
        let b = match i {
            1 => discord::Bar::Elapsed,
            2 => discord::Bar::None,
            _ => discord::Bar::Full,
        };
        self.set_setting("discord_bar", json!(b.as_str()));
        self.discord_config();
    }
}

impl App {
    /// A command from the system media controls (crate::os::media_start), on the UI thread.
    pub(super) fn media_cmd(self: &Rc<Self>, c: crate::os::MediaCmd) {
        use crate::os::MediaCmd;
        let playing = self.st.borrow().playing;
        match c {
            MediaCmd::Toggle => self.toggle(),
            MediaCmd::Play if !playing => self.toggle(),
            MediaCmd::Pause if playing => self.toggle(),
            MediaCmd::Next => self.step(1),
            MediaCmd::Prev => self.prev(),
            MediaCmd::SetPosition(t) => {
                let d = self.st.borrow().dur;
                if d > 0.0 {
                    self.seek((t.as_secs_f64() / d).clamp(0.0, 1.0) as f32);
                }
            }
            MediaCmd::Raise => self.show_window(),
            MediaCmd::Quit => quit(),
            _ => {}
        }
    }
}
