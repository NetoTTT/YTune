// Like / dislike.
use super::*;

impl App {
    // ---------------- like / dislike ----------------

    pub(super) fn set_rating(&self, r: &str) {
        {
            // remembered on the queue item too, so playing it again starts from the new state
            let mut st = self.st.borrow_mut();
            st.rating = r.into();
            if let Some(i) = st.idx {
                if let Some(x) = st.queue.get_mut(i) {
                    x["rating"] = json!(r);
                }
            }
        }
        self.ui.set_rating(r.into());
        if service::queue_remote() {
            self.svc("rating", json!({ "r": r }));
        }
        self.push_presence();
        self.mini_sync();
    }

    pub fn toast(&self, msg: &str) {
        // msgid only (the rendered text can carry a title or a name)
        log("toast", json!({ "msgid": ytune_core::i18n::msgid_of(msg), "len": msg.chars().count() }));
        self.ui.set_toast(msg.into());
        self.toast_t.start(TimerMode::SingleShot, Duration::from_millis(4500), || with_app(|a| a.ui.set_toast("".into())));
    }

    pub fn like(self: &Rc<Self>) {
        let (id, was, ad) = {
            let st = self.st.borrow();
            (st.want.clone(), st.rating.clone(), st.ad)
        };
        if id.is_empty() || ad {
            return;
        }
        let now = if was == "like" { "none" } else { "like" };
        self.set_rating(now);
        let api = self.api.clone();
        let action = if now == "like" { "like" } else { "removelike" };
        log("rate", json!({ "id": id, "action": action }));
        bg(move || api.rate(&id, action).map(|_| id), move |app, r| match r {
            Ok(id) => log("rate-ok", json!({ "id": id, "action": action })),
            Err(e) => {
                log("rate-error", json!({ "action": action, "e": e }));
                app.set_rating(&was);
                app.toast(&rate_error(&e, false));
            }
        });
    }

    /// YTM dislike: takes the track out of recommendations; here it is also banned from future queues
    /// and skipped right away.
    pub fn dislike(self: &Rc<Self>) {
        let (id, ad) = {
            let st = self.st.borrow();
            (st.want.clone(), st.ad)
        };
        if id.is_empty() || ad {
            return;
        }
        let api = self.api.clone();
        log("rate", json!({ "id": id, "action": "dislike" }));
        bg(move || api.rate(&id, "dislike").map(|_| id), move |app, r| match r {
            Ok(id) => {
                log("rate-ok", json!({ "id": id, "action": "dislike" }));
                app.ban(&id);
                app.toast(&tr("Não vamos recomendar mais essa música. Pulando…"));
                if app.st.borrow().want == id {
                    app.step(1);
                }
            }
            Err(e) => {
                log("rate-error", json!({ "action": "dislike", "e": e }));
                app.toast(&rate_error(&e, true));
            }
        });
    }

    pub(super) fn ban(&self, id: &str) {
        {
            let mut st = self.st.borrow_mut();
            st.banned.insert(id.to_string());
        }
        let mut list: Vec<Value> = self.settings.borrow()["banned"].as_array().cloned().unwrap_or_default();
        list.retain(|x| x.as_str() != Some(id));
        list.push(json!(id));
        if list.len() > 1000 {
            list.drain(..list.len() - 1000);
        }
        self.set_setting("banned", json!(list));
        // Drop later copies of it from the queue (the current one is skipped by the caller).
        let (idx, q) = {
            let st = self.st.borrow();
            (st.idx.unwrap_or(0), st.queue.clone())
        };
        let mut keep = Vec::new();
        let mut new_idx = idx;
        for (i, x) in q.into_iter().enumerate() {
            if i > idx && x["videoId"].as_str() == Some(id) {
                continue;
            }
            if i == idx {
                new_idx = keep.len();
            }
            keep.push(x);
        }
        let cont = self.st.borrow().cont.clone();
        if let Some(u) = self.st.borrow_mut().unshuffled.as_mut() {
            u.retain(|x| x["videoId"].as_str() != Some(id));
        }
        self.load_queue(keep, new_idx, cont);
        self.mark_playing();
    }

    /// Startup: the last song of the account history goes to the player bar, paused (cover, colors,
    /// like), so play picks up from there. Skipped when something is already playing.
    pub(super) fn load_resume(self: &Rc<Self>) {
        if !self.st.borrow().want.is_empty() {
            return;
        }
        let api = self.api.clone();
        bg(move || api.page("FEmusic_history"), |app, r| {
            let pg = match r {
                Ok(p) => p,
                Err(e) => return log("error", json!({ "where": "resume", "e": e })),
            };
            let first = pg["shelves"].as_array().into_iter().flatten()
                .flat_map(|sh| sh["items"].as_array().cloned().unwrap_or_default())
                .find(|x| x["videoId"].is_string());
            let Some(x) = first else { return };
            if !app.st.borrow().want.is_empty() {
                return;
            }
            log("resume", json!({ "id": x["videoId"], "title": x["title"] }));
            let thumb = art_thumb(&x);
            app.ui.set_has_track(true);
            app.ui.set_now_title(s(&x["title"]));
            app.ui.set_now_artist(song_sub(&x).into());
            app.ui.set_now_artist_link(x["artistId"].is_string());
            app.ui.set_now_img(app.img(&thumb, BAR));
            app.ui.set_big_src(0);
            app.ui.set_big_img(app.img(&thumb, app.big_l.get()));
            app.ui.set_progress(0.0);
            app.ui.set_t_text("0:00".into());
            app.ui.set_d_text(s(&x["duration"]).to_string().into());
            let rating = x["rating"].as_str().unwrap_or("none").to_string();
            app.st.borrow_mut().rating = rating.clone();
            app.ui.set_rating(rating.as_str().into());
            app.apply_cover_theme(&thumb);
            *app.resume.borrow_mut() = Some(x);
        });
    }
}
