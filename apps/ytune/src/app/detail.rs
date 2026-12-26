// Album / playlist / artist page.
use super::*;

impl App {
    // ---------------- album / playlist / artist page ----------------

    /// Opens the page of `x` ({browseId, kind, title, thumb}); `push` remembers where we came from.
    pub fn open_page(self: &Rc<Self>, x: Value, push: bool) {
        let Some(id) = x["browseId"].as_str().map(String::from) else { return };
        if push {
            let here = if self.ui.get_page() == DETAIL { Loc::Detail(self.detail_meta.borrow().clone()) } else { Loc::Page(self.ui.get_page()) };
            self.nav.borrow_mut().push(here);
        }
        let kind = x["kind"].as_str().unwrap_or("list").to_string();
        let artist = kind == "artist" || id.starts_with("UC") || id.starts_with("MPLAUC");
        *self.detail_meta.borrow_mut() = json!({ "browseId": id, "kind": kind, "title": x["title"], "thumb": x["thumb"], "tracks": -1 });
        self.ui.set_expanded(false);
        self.ui.set_page(DETAIL);
        self.ui.set_can_back(!self.nav.borrow().is_empty());
        self.fill(DETAIL, vec![]);
        self.ui.set_d_title(s(&x["title"]));
        self.ui.set_d_label(kind_label(&kind, artist).into());
        self.ui.set_d_round(artist);
        self.ui.set_d_artist(artist);
        self.ui.set_d_mix(false);
        self.ui.set_d_can_play(false);
        for f in [AppWindow::set_d_line1, AppWindow::set_d_line2, AppWindow::set_d_line3, AppWindow::set_d_desc] {
            f(&self.ui, "".into());
        }
        self.ui.set_d_msg(tr("Carregando…").into());
        self.st.borrow_mut().detail_accents = None;
        let t0 = x["thumb"].as_str().unwrap_or("").to_string();
        self.ui.set_d_img(self.img(&t0, HEAD));
        self.detail_theme_cached(&t0);
        self.ui.set_loading(true);
        let api = self.api.clone();
        let t0 = Instant::now();
        let id2 = id.clone();
        let rid = crate::innertube::diag_next_id();
        bg(move || {
            crate::innertube::diag_set_parent(rid);
            api.page(&id2)
        }, move |app, r| {
            if app.detail_meta.borrow()["browseId"].as_str() != Some(&id) {
                return;
            }
            app.ui.set_loading(false);
            if ytune_core::diag::on() {
                let res = match &r {
                    Ok(pg) => {
                        let sh = pg["shelves"].as_array();
                        let items = sh.map(|a| a.iter().map(|x| x["items"].as_array().map(|i| i.len()).unwrap_or(0)).sum()).unwrap_or(0);
                        Ok((sh.map(|a| a.len()).unwrap_or(0), items, pg["loggedIn"].as_bool()))
                    }
                    Err(e) => Err(e.as_str()),
                };
                diag::page("detail", Some(id.as_str()), rid, t0.elapsed().as_millis(), res, app.st.borrow().logged, None);
            }
            match r {
                Ok(pg) => app.show_page(pg, artist, t0),
                Err(e) => {
                    log("error", json!({ "where": "page", "e": e }));
                    app.ui.set_d_msg(tr("Não deu para abrir esta página.").into());
                }
            }
        });
    }

    pub(super) fn show_page(self: &Rc<Self>, pg: Value, artist: bool, t0: Instant) {
        let h = pg["header"].clone();
        let mut shelves = pg["shelves"].as_array().cloned().unwrap_or_default();
        // Albums / playlists: the track list (first song list) goes first, with the page's art and artist.
        let mut tracks = -1i64;
        if !artist {
            if let Some(ti) = shelves.iter().position(|sh| sh["type"] == "rows" && sh["items"].as_array().map(|a| a.iter().any(|x| x["kind"] == "song")).unwrap_or(false)) {
                let mut sh = shelves.remove(ti);
                let is_album = self.detail_meta.borrow()["kind"] == "album";
                if let Some(a) = sh["items"].as_array_mut() {
                    for t in a.iter_mut() {
                        if t["thumb"].is_null() {
                            t["thumb"] = h["thumb"].clone();
                        }
                        if t["artist"].as_str().unwrap_or("").is_empty() {
                            t["artist"] = h["strapline"].clone();
                        }
                        // Album rows: the album is the page itself.
                        if is_album {
                            t["album"] = Value::Null;
                        }
                    }
                }
                sh["title"] = json!("");
                sh["more"] = json!(true);
                shelves.insert(0, sh);
                tracks = 0;
            }
        }
        let n_songs: usize = shelves.iter().map(|sh| sh["items"].as_array().map(|a| a.iter().filter(|x| x["kind"] == "song").count()).unwrap_or(0)).sum();
        {
            let mut meta = self.detail_meta.borrow_mut();
            meta["header"] = h.clone();
            meta["tracks"] = json!(tracks);
        }
        let title = h["title"].as_str().filter(|t| !t.is_empty()).map(String::from).or_else(|| self.detail_meta.borrow()["title"].as_str().map(String::from));
        self.ui.set_d_title(title.unwrap_or_default().into());
        if artist {
            let mut l2 = vec![];
            for k in ["listeners", "subs"] {
                if let Some(v) = h[k].as_str().filter(|v| !v.is_empty()) {
                    l2.push(if k == "subs" { format!("{v} inscritos") } else { v.to_string() });
                }
            }
            self.ui.set_d_line1("".into());
            self.ui.set_d_line2(l2.join(" • ").into());
            self.ui.set_d_line3("".into());
            self.ui.set_d_mix(h["radioId"].is_string());
        } else {
            self.ui.set_d_line1(s(&h["strapline"]));
            self.ui.set_d_line2(s(&h["subtitle"]));
            self.ui.set_d_line3(s(&h["second"]));
            self.ui.set_d_mix(false);
        }
        let desc: String = h["description"].as_str().unwrap_or("").split("\n").next().unwrap_or("").chars().take(260).collect();
        self.ui.set_d_desc(desc.into());
        let thumb = h["thumb"].as_str().map(String::from).or_else(|| self.detail_meta.borrow()["thumb"].as_str().map(String::from)).unwrap_or_default();
        self.detail_meta.borrow_mut()["headThumb"] = json!(thumb);
        let img = self.img(&thumb, HEAD);
        if img.size().width > 0 || !thumb.is_empty() {
            self.ui.set_d_img(img);
        }
        self.detail_theme_cached(&thumb);
        self.ui.set_d_can_play(n_songs > 0 || h["playlistId"].is_string() || h["shuffleId"].is_string());
        self.ui.set_d_msg(if shelves.is_empty() { tr("Nada por aqui.").into() } else { "".into() });
        log("page", json!({ "ms": t0.elapsed().as_millis(), "kind": self.detail_meta.borrow()["kind"], "title": h["title"],
            "shelves": shelves.iter().map(|x| format!("{}:{}", x["title"].as_str().unwrap_or(""), x["items"].as_array().map(|a| a.len()).unwrap_or(0))).collect::<Vec<_>>(),
            "songs": n_songs, "playlistId": h["playlistId"], "shuffleId": h["shuffleId"], "radioId": h["radioId"] }));
        self.fill(DETAIL, shelves);
    }

    /// Header buttons: 0 Tocar, 1 Aleatório, 2 Mix (artists).
    pub fn detail_play(self: &Rc<Self>, k: i32) {
        let meta = self.detail_meta.borrow().clone();
        // a host whose room plays its queue: play now or add the list to the room queue
        if let Some(x) = detail_pick_item(&meta) {
            if self.ask_pick(x, move |app| app.detail_play_now(k)) {
                return;
            }
        }
        self.detail_play_now(k)
    }

    /// The header buttons' own path (after the host's pick, when asked).
    fn detail_play_now(self: &Rc<Self>, k: i32) {
        let meta = self.detail_meta.borrow().clone();
        let h = &meta["header"];
        log("detail-play", json!({ "k": k, "kind": meta["kind"] }));
        let list = |id: &Value| json!({ "playlistId": id, "title": meta["header"]["title"], "thumb": meta["header"]["thumb"] });
        if k == 2 {
            if h["radioId"].is_string() {
                self.play_list(list(&h["radioId"]));
            }
            return;
        }
        let artist = self.ui.get_d_artist();
        if artist && k == 1 && h["shuffleId"].is_string() {
            return self.play_list(list(&h["shuffleId"]));
        }
        // The page's songs (album/playlist tracks, or an artist's top songs).
        let ti = meta["tracks"].as_i64().unwrap_or(-1);
        let data = self.detail.data.borrow().clone();
        let songs: Vec<Value> = if ti >= 0 {
            data[ti as usize]["items"].as_array().cloned().unwrap_or_default()
        } else {
            data.iter().find(|sh| sh["type"] == "rows").and_then(|sh| sh["items"].as_array().cloned()).unwrap_or_default()
        };
        if songs.iter().any(|x| x["kind"] == "song") {
            self.play_tracks(songs, 0, k == 1);
        } else if let Some(pl) = h["playlistId"].as_str() {
            self.play_list(list(&json!(pl)));
        }
    }

    pub fn back(self: &Rc<Self>) {
        let Some(loc) = self.nav.borrow_mut().pop() else { return };
        log("back", json!({ "to": format!("{loc:?}").chars().take(60).collect::<String>() }));
        match loc {
            Loc::Page(p) => {
                self.ui.set_page(p);
                self.release_detail();
                self.ui.set_can_back(!self.nav.borrow().is_empty());
            }
            Loc::Detail(meta) => {
                let x = json!({ "browseId": meta["browseId"], "kind": meta["kind"], "title": meta["title"], "thumb": meta["thumb"] });
                self.open_page(x, false);
            }
        }
    }

    /// Leaving the album/playlist/artist page: drop its rows and covers (a 300-track playlist holds
    /// a few MB of decoded art). It is reloaded from the network on "Voltar" anyway.
    pub(super) fn release_detail(&self) {
        if !self.detail.data.borrow().is_empty() {
            self.fill(DETAIL, vec![]);
            self.ui.set_d_img(Default::default());
            *self.detail_meta.borrow_mut() = json!({});
            log("detail-release", json!({}));
        }
    }

    pub fn open_artist(self: &Rc<Self>) {
        let x = {
            let st = self.st.borrow();
            st.idx.and_then(|i| st.queue.get(i)).cloned()
        };
        let Some(x) = x else { return };
        let Some(id) = x["artistId"].as_str() else { return };
        log("open-artist", json!({ "id": id }));
        self.open_page(json!({ "browseId": id, "kind": "artist", "title": song_sub(&x).split(',').next().unwrap_or("") }), true);
    }
}

/// What a page's play buttons stand for when the host is asked "play now or add to the room
/// queue": the page's playlist (its tracks go to the room queue), or its first song.
fn detail_pick_item(meta: &Value) -> Option<Value> {
    let h = &meta["header"];
    if let Some(pl) = h["playlistId"].as_str() {
        return Some(json!({ "kind": "playlist", "playlistId": pl, "title": h["title"], "thumb": h["thumb"] }));
    }
    if let Some(b) = meta["browseId"].as_str().or(meta["x"]["browseId"].as_str()) {
        return Some(json!({ "kind": "album", "browseId": b, "title": h["title"], "thumb": h["thumb"] }));
    }
    None
}
