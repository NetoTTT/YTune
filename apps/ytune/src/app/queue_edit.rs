// Queue editing and playing an index.
use super::*;

impl App {
    // ---------------- queue editing ----------------

    /// Moves queue[from] to `to` (the playing track keeps playing; its index follows it).
    pub fn queue_move(self: &Rc<Self>, from: usize, to: usize) {
        let n = self.st.borrow().queue.len();
        if from >= n || to >= n || from == to {
            return;
        }
        {
            let mut st = self.st.borrow_mut();
            let x = st.queue.remove(from);
            st.queue.insert(to, x);
            if let Some(i) = st.idx {
                st.idx = Some(if i == from {
                    to
                } else if from < i && to >= i {
                    i - 1
                } else if from > i && to <= i {
                    i + 1
                } else {
                    i
                });
            }
        }
        if let Some(row) = self.queue_model.row_data(from) {
            self.queue_model.remove(from);
            self.queue_model.insert(to, row);
        }
        log("queue-move", json!({ "from": from, "to": to, "idx": self.st.borrow().idx }));
        self.mark_playing();
        // client mode: the service applies the same move (Queue::move_item) and its event follows
        if super::service::queue_remote() {
            self.svc("queue_move", json!({ "from": from, "to": to }));
        }
        self.sync_next();
    }

    /// Removes queue[i] (not the playing track).
    pub fn queue_remove(self: &Rc<Self>, i: usize) {
        let removed = {
            let mut st = self.st.borrow_mut();
            if i >= st.queue.len() || st.idx == Some(i) {
                return;
            }
            let x = st.queue.remove(i);
            if let Some(c) = st.idx {
                if i < c {
                    st.idx = Some(c - 1);
                }
            }
            if let Some(u) = st.unshuffled.as_mut() {
                if let Some(p) = u.iter().position(|y| y["videoId"] == x["videoId"]) {
                    u.remove(p);
                }
            }
            x
        };
        self.queue_model.remove(i);
        log("queue-remove", json!({ "i": i, "title": removed["title"], "idx": self.st.borrow().idx, "len": self.st.borrow().queue.len() }));
        self.mark_playing();
        self.push_queue(false);
        self.sync_next();
        self.maybe_more();
    }

    /// Shuffle on: the upcoming tracks get a random order; off: the original order comes back (the
    /// playing track kept, tracks removed meanwhile left out, tracks added meanwhile at the end).
    pub fn toggle_shuffle(self: &Rc<Self>) {
        if self.host_owns() {
            return;
        }
        let on = !self.st.borrow().shuffle;
        self.st.borrow_mut().shuffle = on;
        self.ui.set_shuffle(on);
        let (q, idx, cont, orig) = {
            let st = self.st.borrow();
            (st.queue.clone(), st.idx.unwrap_or(0), st.cont.clone(), st.unshuffled.clone())
        };
        if !q.is_empty() {
            if on {
                let mut nq = q.clone();
                if idx + 1 < nq.len() {
                    shuffle(&mut nq[idx + 1..]);
                }
                self.st.borrow_mut().unshuffled = Some(q);
                self.load_queue(nq, idx, cont);
            } else if let Some(orig) = orig {
                let id = |x: &Value| x["videoId"].as_str().unwrap_or("").to_string();
                let have: HashSet<String> = q.iter().map(id).collect();
                let mut nq: Vec<Value> = orig.into_iter().filter(|x| have.contains(&id(x))).collect();
                let inq: HashSet<String> = nq.iter().map(id).collect();
                nq.extend(q.iter().filter(|x| !inq.contains(&id(x))).cloned());
                let cur = q.get(idx).map(id);
                let ni = cur.and_then(|c| nq.iter().position(|x| id(x) == c)).unwrap_or(0);
                self.st.borrow_mut().unshuffled = None;
                self.load_queue(nq, ni, cont);
            }
            self.mark_playing();
        }
        self.set_setting("shuffle", json!(on));
        log("shuffle", json!({ "on": on, "idx": self.st.borrow().idx,
            "order": self.st.borrow().queue.iter().take(12).map(|x| x["title"].as_str().unwrap_or("").chars().take(18).collect::<String>()).collect::<Vec<_>>() }));
    }

    /// Repeat: off -> all -> one -> off.
    pub fn cycle_repeat(&self) {
        if self.host_owns() {
            return;
        }
        let r = (self.st.borrow().repeat + 1) % 3;
        self.st.borrow_mut().repeat = r;
        self.ui.set_repeat(r as i32);
        self.set_setting("repeat", json!(r));
        if service::queue_remote() {
            self.svc("repeat", json!({ "r": r }));
        }
        self.sync_next();
        let mode = ["off", "all", "one"][r as usize];
        log("repeat", json!({ "mode": mode }));
    }

    pub(super) fn append_queue(&self, more: Vec<Value>, cont: Option<String>) {
        let existing = self.st.borrow().queue.clone();
        let more = self.prep_queue(more, &existing);
        for x in &more {
            self.queue_model.push(self.item(x, ROW));
        }
        {
            let mut st = self.st.borrow_mut();
            if let Some(u) = st.unshuffled.as_mut() {
                u.extend(more.iter().cloned());
            }
            st.queue.extend(more);
            st.cont = cont;
            st.loading_more = false;
        }
        self.push_queue(false);
        self.sync_next();
    }

    /// Plays a song now and replaces the queue with its radio when `next` answers.
    pub fn start_radio(self: &Rc<Self>, song: Value) {
        // listening together as a guest: the host picks (the clicks became suggestions already)
        if self.following() {
            return;
        }
        let Some(vid) = song["videoId"].as_str().map(String::from) else { return };
        let gen = {
            let mut st = self.st.borrow_mut();
            st.gen += 1;
            st.gen
        };
        self.set_queue(vec![song.clone()], 0, None);
        self.play_index(0);
        let api = self.api.clone();
        let vid2 = vid.clone();
        bg(move || api.next(Some(&vid), None, None), move |app, r| {
            if app.st.borrow().gen != gen {
                return;
            }
            match r {
                Ok(info) => {
                    let mut q = info["queue"].as_array().cloned().unwrap_or_default();
                    // Keep the song that is already playing at the top (the radio usually starts with it).
                    let same = q.iter().position(|x| x["videoId"] == song["videoId"]).map(|p| q.remove(p));
                    let mut first = song.clone();
                    // started from a bare id (link / test driver): take title, artist and cover from the radio
                    let bare = first["title"] == first["videoId"];
                    if bare {
                        if let Some(s) = same {
                            first = s;
                        }
                    }
                    if first["thumb"].is_null() {
                        first["thumb"] = q.first().map(|x| x["thumb"].clone()).unwrap_or(Value::Null);
                    }
                    let mut q = app.prep_queue(q, std::slice::from_ref(&first));
                    q.insert(0, first);
                    log("radio", json!({ "len": q.len(), "cont": info["continuation"].is_string(), "rating": info["rating"] }));
                    if let Some(r) = info["rating"].as_str() {
                        if app.st.borrow().want == vid2 {
                            app.set_rating(r);
                        }
                    }
                    app.set_queue(q, 0, info["continuation"].as_str().map(String::from));
                    app.mark_playing();
                    if bare {
                        if let Some(x) = app.st.borrow().queue.first().cloned() {
                            app.ui.set_now_title(s(&x["title"]));
                            app.ui.set_now_artist(song_sub(&x).into());
                        }
                        app.push_presence();
                        app.mini_sync();
                    }
                }
                Err(e) => log("error", json!({ "where": "radio", "e": e })),
            }
        });
    }

    /// Album / playlist / artist: queue from its playlist (`next`), resolving the id via its page if needed.
    pub fn play_list(self: &Rc<Self>, x: Value) {
        if self.host_owns() {
            return;
        }
        let gen = {
            let mut st = self.st.borrow_mut();
            st.gen += 1;
            st.gen
        };
        self.ui.set_status(trf("Abrindo {}…", &[x["title"].as_str().unwrap_or("")]).into());
        let api = self.api.clone();
        let x2 = x.clone();
        bg(
            move || -> Result<(Vec<Value>, Option<String>), String> {
                let mut pl = x2["playlistId"].as_str().map(String::from);
                let mut page_songs = Vec::new();
                if pl.is_none() {
                    let id = x2["browseId"].as_str().ok_or("no id")?;
                    let page = api.page(id)?;
                    pl = page["header"]["playlistId"].as_str().map(String::from);
                    for sh in page["shelves"].as_array().into_iter().flatten() {
                        page_songs.extend(sh["items"].as_array().into_iter().flatten().filter(|i| i["kind"] == "song").cloned());
                    }
                }
                if let Some(pl) = pl {
                    let info = api.next(None, Some(&pl), None)?;
                    let q = info["queue"].as_array().cloned().unwrap_or_default();
                    if !q.is_empty() {
                        return Ok((q, info["continuation"].as_str().map(String::from)));
                    }
                }
                if page_songs.is_empty() { Err("sem faixas".into()) } else { Ok((page_songs, None)) }
            },
            move |app, r| {
                if app.st.borrow().gen != gen {
                    return;
                }
                match r {
                    Ok((mut q, cont)) => {
                        for t in q.iter_mut() {
                            if t["thumb"].is_null() {
                                t["thumb"] = x["thumb"].clone();
                            }
                        }
                        let q = app.prep_queue(q, &[]);
                        if q.is_empty() {
                            app.ui.set_status(tr("Nada para tocar aqui").into());
                            return;
                        }
                        log("list", json!({ "title": x["title"], "len": q.len() }));
                        app.ui.set_status("".into());
                        app.set_queue(q, 0, cont);
                        app.play_index(0);
                    }
                    Err(e) => {
                        log("error", json!({ "where": "list", "e": e }));
                        app.ui.set_status(trf("Não deu para abrir: {}", &[&e]).into());
                    }
                }
            },
        );
    }

    /// Plays queue[i]: updates the now-playing UI and loads it in the hidden player (client mode:
    /// asks the service, which owns the queue, to play it).
    pub fn play_index(self: &Rc<Self>, i: usize) {
        if self.host_owns() {
            return;
        }
        // fallback with the service back: this track already goes to the service
        if self.st.borrow().queue.get(i).is_some() {
            self.hand_back_before_track();
        }
        if !self.show_index(i) {
            return;
        }
        let vid = self.st.borrow().want.clone();
        if service::queue_remote() {
            if self.link.borrow().is_none() {
                self.spawn_player("");
                self.push_queue(true);
            }
            self.svc("play_index", json!({ "i": i }));
        } else {
            let existing = self.player.borrow().clone();
            match existing {
                Some(p) => p.load(&vid),
                None => self.spawn_player(&vid),
            }
        }
        self.maybe_more();
        self.sync_next();
    }

    /// Shows queue[i] as the playing track (state, now-playing UI, rating, lyrics); also what the
    /// client mode does when the service moved on by itself. False when there is no such track.
    pub(super) fn show_index(self: &Rc<Self>, i: usize) -> bool {
        let Some(x) = self.st.borrow().queue.get(i).cloned() else { return false };
        let Some(vid) = x["videoId"].as_str().map(String::from) else { return false };
        self.resume.borrow_mut().take();
        {
            let mut st = self.st.borrow_mut();
            st.idx = Some(i);
            st.want = vid.clone();
            // A new start of a track (also the same one again: repeat one, end of queue) can end again.
            st.ended_for.clear();
            st.started = Some(Instant::now());
            st.dur = 0.0;
            st.t = 0.0;
        }
        if let Some(s) = self.scrobbler.borrow_mut().as_mut() {
            s.track_start(scrobble::track_of(&vid, &x));
        }
        let thumb_s = art_thumb(&x);
        let thumb = thumb_s.as_str();
        self.ui.set_has_track(true);
        self.ui.set_now_title(s(&x["title"]));
        self.ui.set_now_artist(song_sub(&x).into());
        self.ui.set_now_artist_link(x["artistId"].is_string());
        self.ui.set_now_img(self.img(thumb, BAR));
        self.ui.set_big_src(0);
        self.ui.set_big_img(self.img(thumb, self.big_l.get()));
        self.ui.set_progress(0.0);
        self.ui.set_t_text("0:00".into());
        self.ui.set_d_text(s(&x["duration"]).to_string().into());
        self.apply_cover_theme(thumb);
        self.mark_playing();
        if let Some(t) = self.tray.borrow().as_ref() {
            t.set_tooltip(&format!("{} — {}", x["title"].as_str().unwrap_or(""), song_sub(&x)));
        }
        // the list row's own like state first (if it has one); the account check below may confirm it
        let row_rating = x["rating"].as_str().unwrap_or("none").to_string();
        self.st.borrow_mut().rating = row_rating.clone();
        self.ui.set_rating(row_rating.as_str().into());
        // like state of this track from the account (queue items do not carry it)
        if self.ui.get_logged() {
            let (api, v2, v3) = (self.api.clone(), vid.clone(), vid.clone());
            bg(move || api.next(Some(&v2), None, None), move |app, r| {
                let info = match r {
                    Ok(i) => i,
                    Err(e) => return log("rating", json!({ "id": v3, "e": e })),
                };
                log("rating", json!({ "id": v3, "rating": info["rating"], "want": app.st.borrow().want }));
                // "none" from the player does not undo a like the row reported (see parse::list_item)
                let keep_row = info["rating"] == "none" && app.st.borrow().rating != "none";
                if let (Some(r), false) = (info["rating"].as_str(), keep_row) {
                    if app.st.borrow().want == v3 {
                        app.set_rating(r);
                    }
                }
            });
        }
        log("play", json!({ "i": i, "id": vid, "title": x["title"], "mvt": x["mvt"], "row_rating": x["rating"] }));
        self.push_presence();
        self.mini_sync();
        if self.ui.get_np_tab() == 1 {
            self.load_lyrics();
        }
        true
    }

    /// Fetches the next chunk of a radio/playlist when the end of the queue gets close.
    pub(super) fn maybe_more(self: &Rc<Self>) {
        let (cont, near, gen) = {
            let st = self.st.borrow();
            let near = st.idx.map(|i| i + 4 >= st.queue.len()).unwrap_or(false);
            (st.cont.clone(), near && !st.loading_more, st.gen)
        };
        let (Some(c), true) = (cont, near) else { return };
        self.st.borrow_mut().loading_more = true;
        let api = self.api.clone();
        let want = self.st.borrow().want.clone();
        bg(move || api.next(Some(&want), None, Some(&c)), move |app, r| {
            if app.st.borrow().gen != gen {
                return;
            }
            match r {
                Ok(info) => {
                    let q = info["queue"].as_array().cloned().unwrap_or_default();
                    log("more", json!({ "n": q.len() }));
                    app.append_queue(q, info["continuation"].as_str().map(String::from));
                    app.mark_playing();
                }
                Err(e) => {
                    app.st.borrow_mut().loading_more = false;
                    log("error", json!({ "where": "more", "e": e }));
                }
            }
        });
    }

    /// Next (+1) / previous (-1) by the user; repeat all wraps around.
    pub fn step(self: &Rc<Self>, d: isize) {
        // a DJ: the host runs it (the service hands it over)
        if self.dj_transport() {
            self.svc(if d > 0 { "next" } else { "prev" }, json!({}));
            return;
        }
        if self.host_owns() {
            return;
        }
        // client mode: the service picks the track (repeat, shuffle, the room queue of a "listen
        // together" host in requests mode); its `now` event brings it here
        if service::queue_remote() {
            self.svc(if d > 0 { "next" } else { "prev" }, json!({}));
            return;
        }
        self.go(d, false)
    }

    /// The track ended by itself: repeat one plays it again.
    pub(super) fn advance(self: &Rc<Self>) {
        self.go(1, true)
    }

    pub(super) fn go(self: &Rc<Self>, d: isize, auto: bool) {
        let (idx, n, repeat) = {
            let st = self.st.borrow();
            (st.idx, st.queue.len(), st.repeat)
        };
        let Some(i) = idx else { return };
        let j = if d > 0 {
            self.next_index(auto)
        } else if i > 0 {
            Some(i - 1)
        } else if repeat >= 1 && n > 0 {
            Some(n - 1)
        } else {
            None
        };
        match j {
            Some(j) => self.play_index(j),
            None if d > 0 => {
                // End of the queue: a fresh radio from the last track.
                log("queue-end", json!({ "i": i, "n": n, "radio": true }));
                let cur = self.st.borrow().queue.get(i).cloned();
                if let Some(x) = cur {
                    self.start_radio(x);
                }
            }
            None => log("queue-start", json!({ "i": i })),
        }
    }

    pub fn prev(self: &Rc<Self>) {
        if self.dj_transport() {
            return self.step(-1);
        }
        if self.host_owns() {
            return;
        }
        if self.st.borrow().t > 3.0 && !service::queue_remote() {
            self.cmd("{op:'seek',t:0}");
        } else {
            self.step(-1);
        }
    }

    /// Highlights the current track in the queue and in the page rows.
    pub(super) fn mark_playing(&self) {
        let (idx, want) = {
            let st = self.st.borrow();
            (st.idx, st.want.clone())
        };
        for i in 0..self.queue_model.row_count() {
            let mut r = self.queue_model.row_data(i).unwrap();
            let p = Some(i) == idx;
            if r.playing != p {
                r.playing = p;
                self.queue_model.set_row_data(i, r);
            }
        }
        for page in self.pages() {
            let data = page.data.borrow();
            for (si, m) in page.items.borrow().iter().enumerate() {
                for ii in 0..m.row_count() {
                    let p = !want.is_empty() && data[si]["items"][ii]["videoId"].as_str() == Some(&want);
                    let mut r = m.row_data(ii).unwrap();
                    if r.playing != p {
                        r.playing = p;
                        m.set_row_data(ii, r);
                    }
                }
            }
        }
    }
}
