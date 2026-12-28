// Answers of background InnerTube requests.
use super::*;
use crate::model::{flat_filter, group_all, library_shelves, SEARCH_FILTERS};
use ytune_core::i18n::{tr, trf};

/// Page actions shown as the first rows of an album / playlist / artist page.
fn page_actions(h: &Value, artist: bool) -> Value {
    let mut items = vec![json!({ "kind": "action", "action": "play", "title": format!("▶ {}", tr("Tocar")) })];
    if !artist || h["shuffleId"].is_string() {
        items.push(json!({ "kind": "action", "action": "shuffle", "title": format!("⤮ {}", tr("Aleatório")) }));
    }
    if h["radioId"].is_string() {
        items.push(json!({ "kind": "action", "action": "radio", "title": "◉ Mix" }));
    }
    json!({ "title": "", "items": items })
}

impl State {
    /// Client mode: signed in, yet YouTube answered as signed out (`loggedIn: false` on a page, no
    /// account on the account menu): the copy of the service's cookies here is stale. They are
    /// asked again in a few seconds, at most once per SIGNED_OUT_REASK_GAP.
    pub fn note_signed_out(&mut self, req: &Req, r: &Result<Value, String>) {
        if !self.remote || !self.logged || self.logged_remembered {
            return;
        }
        let out = match (req, r) {
            (Req::Library { .. } | Req::NavPlaylists | Req::Page { .. }, Ok(v)) => v["loggedIn"] == false,
            (Req::Account, Err(e)) => e == "sem conta",
            _ => false,
        };
        if !out {
            return;
        }
        self.signed_out_seen = true;
        let ask = self.signed_out_ask.is_none_or(|t| t.elapsed() >= SIGNED_OUT_REASK_GAP);
        if ask {
            self.signed_out_ask = Some(Instant::now());
            self.cookies_asked = Instant::now() - COOKIES_REASK + COOKIES_RETRY;
        }
        if ytune_core::diag::on() {
            crate::diag::cookie_flow("tui-signed-out", json!({ "ask": ask, "gen": self.cookie_gen }));
        }
    }

    pub fn on_loaded(&mut self, req: Req, r: Result<Value, String>) -> Vec<Effect> {
        self.note_signed_out(&req, &r);
        let mut fx = vec![];
        match req {
            Req::Home => match r {
                Ok(v) => {
                    let shelves = v.as_array().cloned().unwrap_or_default();
                    // a showcase: up to 8 rows per section, then "Ver todos"; a song shelf shown as a
                    // song carousel keeps all its songs (it scrolls sideways)
                    let mode = self.cfg.song_shelves.as_str();
                    let mut carousels = 0;
                    let shelves = shelves
                        .into_iter()
                        .flat_map(|sh| {
                            let items = sh["items"].as_array().map(|a| a.as_slice()).unwrap_or(&[]);
                            let keep = crate::model::song_shelf(items) && match mode {
                                "off" | "list" => false,
                                "grid_all" | "all" => true,
                                _ => carousels == 0,
                            };
                            if keep {
                                carousels += 1;
                                vec![sh]
                            } else {
                                crate::model::showcase(vec![sh], 8, |_| None)
                            }
                        })
                        .collect();
                    self.home.set(shelves);
                    self.home.msg.clear();
                }
                Err(e) => {
                    self.home.loading = false;
                    self.home.msg = trf("Erro ao carregar o início: {}", &[&e]);
                }
            },
            Req::Search { seq, filter, .. } => {
                if seq != self.search.seq {
                    return fx;
                }
                match r {
                    Ok(v) => {
                        let sh = v.as_array().cloned().unwrap_or_default();
                        self.search.top = None;
                        let sh = if filter == 0 {
                            // "Tudo": up to 5 per section; "Ver todos" switches to that filter
                            let mut sh = crate::model::showcase(group_all(sh), 5, |t| SEARCH_FILTERS.iter().position(|(_, l)| tr(l) == t).filter(|i| *i > 0));
                            // the top result becomes the header: its buttons are the first rows
                            if sh.first().map(|s| s["title"] == tr("Melhor resultado")).unwrap_or(false) {
                                let mut first = sh.remove(0);
                                let mut items = first["items"].as_array().cloned().unwrap_or_default();
                                if !items.is_empty() {
                                    let top = items.remove(0);
                                    let acts: Vec<(&str, String)> = match top["kind"].as_str().unwrap_or("") {
                                        "artist" => vec![("top_radio", format!("▶ {}", tr("Rádio"))), ("top_shuffle", format!("⤮ {}", tr("Aleatório"))), ("top_open", format!("{} ›", tr("Abrir artista")))],
                                        "song" => vec![("top_play", format!("▶ {}", tr("Tocar")))],
                                        _ => vec![("top_play", format!("▶ {}", tr("Tocar"))), ("top_open", format!("{} ›", tr("Abrir")))],
                                    };
                                    let rows: Vec<Value> = acts.into_iter().map(|(a, t)| json!({ "kind": "action", "action": a, "title": t, "target": top.clone() })).collect();
                                    let thumb = crate::model::art_thumb(&top);
                                    fx.extend(self.want_cover(&thumb, crate::app::COVER_PX));
                                    self.search.top = Some(top);
                                    first["items"] = json!(items);
                                    let rest = !items.is_empty();
                                    if rest {
                                        sh.insert(0, first);
                                    }
                                    sh.insert(0, json!({ "title": "", "items": rows }));
                                }
                            }
                            sh
                        } else {
                            flat_filter(sh, &tr(SEARCH_FILTERS[filter].1))
                        };
                        self.search.list.set(sh);
                        self.search.list.msg = if self.search.list.is_empty() { tr("Nada encontrado") } else { String::new() };
                    }
                    Err(e) => {
                        self.search.list.loading = false;
                        self.search.list.msg = trf("Erro na busca: {}", &[&e]);
                    }
                }
            }
            Req::Suggest { seq, .. } => {
                if seq == self.search.sugg_seq && self.search.editing {
                    self.search.suggestions = r.ok().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
                    self.search.sugg_sel = None;
                }
            }
            Req::Page { seq, x } => {
                let Some(pv) = self.pages.iter_mut().find(|p| p.seq == seq) else { return fx };
                match r {
                    Ok(pg) => {
                        let artist = pv.x["kind"] == "artist";
                        let mut shelves = vec![page_actions(&pg["header"], artist)];
                        shelves.extend(pg["shelves"].as_array().cloned().unwrap_or_default());
                        let songs = |sh: &Value| sh["type"] == "rows" && sh["items"].as_array().map(|a| a.iter().any(|x| x["kind"] == "song")).unwrap_or(false);
                        // a track list that is only a continuation (its first page still to fetch)
                        let pending = |sh: &Value| sh["type"] == "rows" && sh["items"].as_array().map(|a| a.is_empty()).unwrap_or(true) && sh["continuation"].is_string();
                        pv.tracks = shelves.iter().position(songs).or_else(|| shelves.iter().position(pending));
                        let tracks_pending = pv.tracks.map(|t| pending(&shelves[t])).unwrap_or(false);
                        ytune_core::log::log("page", json!({
                            "browseId": x["browseId"],
                            "shelves": shelves.len() - 1,
                            "tracks": pv.tracks.map(|t| shelves[t]["items"].as_array().map(|a| a.len()).unwrap_or(0)),
                            "has_continuation": shelves.last().map(|s| s["continuation"].is_string()).unwrap_or(false),
                            "has_thumb": pg["header"]["thumb"].is_string(),
                            "playlistId": pg["header"]["playlistId"].is_string(),
                        }));
                        pv.header = pg["header"].clone();
                        pv.list.set(shelves);
                        pv.list.msg.clear();
                        let kind = pv.x["kind"].as_str().unwrap_or("");
                        if tracks_pending && pv.tracks == Some(pv.list.shelves.len() - 1) {
                            // fetch the first page now (not only once the user scrolls)
                            if let Some(token) = pv.list.more.clone() {
                                pv.list.more_loading = true;
                                pv.list.msg = tr("Carregando faixas…");
                                fx.push(Effect::Fetch(Req::ListMore { target: MoreTarget::Page(seq), endpoint: "browse", token }));
                            }
                        } else if pv.tracks.is_none() && pv.list.more.is_none() && matches!(kind, "album" | "single" | "ep" | "playlist" | "mix") && pv.list.shelves.len() == 1 {
                            pv.list.msg = tr("Esta página não tem faixas.");
                        }
                        let auto = pv.auto.take();
                        // the header's big cover (also the page's theme)
                        let thumb = pv.header["thumb"].as_str().unwrap_or("").to_string();
                        fx.extend(self.want_cover(&thumb, crate::app::COVER_PX));
                        // a button pressed on the search's top result (Rádio / Aleatório of an artist)
                        if let Some(act) = auto {
                            fx.extend(self.page_action_pub(&act));
                        }
                    }
                    Err(e) => {
                        ytune_core::log::log("error", json!({ "where": "page", "browseId": x["browseId"], "e": e }));
                        pv.list.loading = false;
                        pv.list.msg = trf("Não deu para abrir: {}", &[&e]);
                    }
                }
            }
            Req::ListMore { target, .. } => {
                // the library keeps every page unfiltered in `all` and shows it through the search
                if let (MoreTarget::Library(tab), Ok(v)) = (&target, &r) {
                    if *tab == self.library.tab {
                        let items = v["items"].as_array().cloned().unwrap_or_default();
                        if let Some(sh) = self.library.all.last_mut() {
                            if let Some(a) = sh["items"].as_array_mut() {
                                let key = |x: &Value| x["videoId"].as_str().or(x["browseId"].as_str()).unwrap_or("").to_string();
                                let have: std::collections::HashSet<String> = a.iter().map(key).collect();
                                a.extend(items.into_iter().filter(|x| !key(x).is_empty() && !have.contains(&key(x))));
                            }
                            sh["continuation"] = v["continuation"].clone();
                        }
                        let (sel, off) = (self.library.list.sel, self.library.list.offset.get());
                        self.lib_refilter();
                        let l = &mut self.library.list;
                        if sel < l.rows.len() && matches!(l.rows[sel], crate::model::Row::Item { .. }) {
                            l.sel = sel;
                            l.offset.set(off);
                        }
                        return fx;
                    }
                }
                if let MoreTarget::Page(seq) = &target {
                    if let Some(p) = self.pages.iter_mut().find(|p| p.seq == *seq) {
                        let n = r.as_ref().ok().and_then(|v| v["items"].as_array()).map(|a| a.len());
                        let cont = r.as_ref().map(|v| v["continuation"].is_string()).unwrap_or(false);
                        ytune_core::log::log("page-more", json!({ "items": n, "continuation": cont, "e": r.as_ref().err() }));
                        // the track list's first page: empty (a stale session) -> once more after a
                        // short pause, then a message instead of a blank page
                        let first = p.tracks.map(|t| p.list.shelf_items(t).is_empty()).unwrap_or(false);
                        if first {
                            p.list.more_loading = false;
                            if n.unwrap_or(0) > 0 {
                                p.list.msg.clear();
                            } else if !p.retried {
                                p.retried = true;
                                p.list.more_loading = true;
                                p.retry_at = Some(std::time::Instant::now() + std::time::Duration::from_millis(1500));
                                if ytune_core::diag::on() {
                                    crate::diag::page_retry(p.seq, "scheduled", Some(1500));
                                }
                                return fx;
                            } else {
                                if ytune_core::diag::on() {
                                    crate::diag::page_retry(p.seq, "failed", None);
                                }
                                p.list.more = None;
                                p.list.msg = tr("Não foi possível carregar as faixas — volte (Esc) e abra de novo.");
                                return fx;
                            }
                        }
                    }
                }
                let list = match &target {
                    MoreTarget::Search(seq) if *seq == self.search.seq => Some(&mut self.search.list),
                    MoreTarget::Library(tab) if *tab == self.library.tab => Some(&mut self.library.list),
                    MoreTarget::Page(seq) => self.pages.iter_mut().find(|p| p.seq == *seq).map(|p| &mut p.list),
                    _ => None,
                };
                if let Some(l) = list {
                    match r {
                        Ok(v) => {
                            let items = v["items"].as_array().cloned().unwrap_or_default();
                            l.append(items, v["continuation"].as_str().map(String::from));
                        }
                        // a failed page: stop asking
                        Err(_) => {
                            l.more_loading = false;
                            l.more = None;
                        }
                    }
                }
            }
            // an answer for folders that changed meanwhile is dropped (another scan is on its way)
            Req::Local { dirs } if dirs != self.cfg.local_dirs => {}
            Req::Local { .. } => match r {
                Ok(v) => {
                    self.local_songs = Some(LocalSongs::from_scan(&v));
                    if self.on_local_tab() {
                        self.library.loaded_for = None;
                        fx.extend(self.load_library());
                    }
                }
                Err(e) if self.on_local_tab() => {
                    self.library.list.loading = false;
                    self.library.loaded_for = None;
                    self.library.list.msg = e;
                }
                Err(_) => {}
            },
            Req::Library { tab } => {
                if tab != self.library.tab {
                    return fx;
                }
                if ytune_core::diag::on() {
                    crate::diag::library(tab, &r, r.as_ref().map(|pg| library_shelves(pg).len()).unwrap_or(0));
                }
                match r {
                    Ok(pg) => {
                        self.library.all = library_shelves(&pg);
                        if self.library.all.is_empty() {
                            self.library.list.set(vec![]);
                            self.library.list.msg = tr("Nada salvo aqui ainda.");
                        } else {
                            self.lib_refilter();
                        }
                    }
                    Err(_) => {
                        self.library.list.loading = false;
                        self.library.loaded_for = None;
                        self.library.list.msg = tr("Não deu para carregar a biblioteca.");
                    }
                }
            }
            Req::Radio { gen, song } => {
                if gen != self.queue.gen {
                    return fx;
                }
                let Ok(info) = r else { return fx };
                let mut q = info["queue"].as_array().cloned().unwrap_or_default();
                let same = q.iter().position(|x| x["videoId"] == song["videoId"]).map(|p| q.remove(p));
                let mut first = song.clone();
                let bare = first["title"] == first["videoId"];
                if bare {
                    if let Some(s) = same {
                        first = s;
                    }
                }
                if first["thumb"].is_null() {
                    first["thumb"] = q.first().map(|x| x["thumb"].clone()).unwrap_or(Value::Null);
                }
                let mut q = self.queue.prep(q, std::slice::from_ref(&first));
                q.insert(0, first.clone());
                if let Some(r) = info["rating"].as_str() {
                    if self.now.want == song["videoId"].as_str().unwrap_or("") {
                        self.now.rating = r.into();
                    }
                }
                // the playing track keeps playing; only the queue around it changes
                self.queue.set(q, 0, info["continuation"].as_str().map(String::from));
                if bare {
                    let thumb = crate::model::art_thumb(&first);
                    if !thumb.is_empty() && thumb != self.cover_url {
                        self.cover_url = thumb.clone();
                        fx.extend(self.want_cover(&thumb, crate::app::HIRES_PX));
                    }
                    if self.now.dur == 0.0 {
                        self.now.dur = crate::model::parse_t(first["duration"].as_str().unwrap_or("")).unwrap_or(0.0);
                    }
                }
                fx.extend(self.sync_next());
            }
            Req::List { gen, x } => {
                if gen != self.queue.gen {
                    return fx;
                }
                match r {
                    Ok(v) => {
                        let mut q = v["queue"].as_array().cloned().unwrap_or_default();
                        for t in q.iter_mut() {
                            if t["thumb"].is_null() {
                                t["thumb"] = x["thumb"].clone();
                            }
                        }
                        let q = self.queue.prep(q, &[]);
                        if q.is_empty() {
                            self.toast(tr("Nada para tocar aqui"));
                            return fx;
                        }
                        self.toast = None;
                        self.queue.set(q, 0, v["cont"].as_str().map(String::from));
                        fx.extend(self.play_index(0));
                    }
                    Err(e) => self.toast(trf("Não deu para abrir: {}", &[&e])),
                }
            }
            Req::More { gen, .. } => {
                if gen != self.queue.gen {
                    return fx;
                }
                match r {
                    Ok(info) => {
                        let q = info["queue"].as_array().cloned().unwrap_or_default();
                        self.queue.append(q, info["continuation"].as_str().map(String::from));
                        fx.extend(self.sync_next());
                    }
                    Err(_) => self.queue.loading_more = false,
                }
            }
            Req::Lyrics { vid, fallback, .. } => {
                if self.lyrics.vid != vid {
                    return fx;
                }
                match r {
                    Ok(l) if l["instrumental"] == true => self.lyrics.msg = tr("Instrumental"),
                    Ok(l) if !l.is_null() => {
                        self.lyrics.lines = l["lines"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|x| (x["t"].as_str().unwrap_or("").trim().to_string(), x["ms"].as_u64()))
                            .collect();
                        self.lyrics.synced = l["synced"] == true;
                        self.lyrics.source = if l["provider"] == "lrclib" { tr("Letra: LRCLIB") } else { l["source"].as_str().unwrap_or("").to_string() };
                        self.lyrics.msg.clear();
                        self.lyrics.scroll.set(0);
                        self.lyrics.manual = false;
                    }
                    Ok(_) => self.lyrics.msg = tr(if fallback { "Não encontramos a letra desta música." } else { "Esta música não tem letra no YouTube Music." }),
                    Err(_) => {
                        self.lyrics.vid.clear();
                        self.lyrics.msg = tr("Não deu para carregar a letra.");
                    }
                }
            }
            Req::Rating { vid } => {
                if let Ok(info) = r {
                    let keep_row = info["rating"] == "none" && self.now.rating != "none";
                    if let (Some(rt), false) = (info["rating"].as_str(), keep_row) {
                        if self.now.want == vid {
                            self.now.rating = rt.into();
                        }
                    }
                }
            }
            Req::Rate { vid, action, undo } => {
                if let Err(e) = r {
                    if self.now.want == vid {
                        self.now.rating = undo;
                    }
                    self.toast(rate_error(&e, action == "dislike"));
                } else if action == "dislike" {
                    self.toast(ytune_core::i18n::tr("Não curti: removida das suas recomendações"));
                }
            }
            Req::NavPlaylists => {
                if ytune_core::diag::on() {
                    let n = r.as_ref().map(|pg| library_shelves(pg).iter().map(|sh| sh["items"].as_array().map_or(0, |a| a.len())).sum()).unwrap_or(0);
                    crate::diag::nav_playlists(r.is_ok(), n);
                }
                if let Ok(pg) = r {
                    self.nav_playlists = library_shelves(&pg)
                        .iter()
                        .flat_map(|sh| sh["items"].as_array().cloned().unwrap_or_default())
                        .filter(|x| x["browseId"].is_string())
                        .collect();
                }
            }
            Req::Account => {
                if ytune_core::diag::on() {
                    crate::diag::account(self, &r);
                }
                if let Ok(a) = r {
                    self.account = a["name"].as_str().unwrap_or("").to_string();
                }
            }
            Req::PlayQuery { gen, q } => {
                if gen != self.queue.gen {
                    return fx;
                }
                match r {
                    Ok(song) if song.is_object() => fx.extend(self.start_radio(song)),
                    _ => self.toast(format!("{}: {q}", tr("Nada encontrado"))),
                }
            }
        }
        fx
    }

    /// Library: shows `library.all` through the Playlists tab's search (other tabs unfiltered).
    pub fn lib_refilter(&mut self) {
        let lib = &mut self.library;
        if lib.tab == crate::model::LIB_LOCAL {
            let songs = self.local_songs.as_ref().map(|s| s.of(lib.local_scope)).unwrap_or(&[]);
            let mut found: Vec<_> = songs.iter().filter_map(|x| Some((ytune_service::local::rank(x, &lib.filter.text)?, x))).collect();
            found.sort_by_key(|(inside, _)| *inside);
            let songs: Vec<Value> = found.into_iter().map(|(_, x)| x.clone()).collect();
            lib.list.set(vec![json!({ "items": songs })]);
            lib.list.msg = if lib.list.is_empty() { tr("Nada encontrado") } else { String::new() };
            return;
        }
        let q = if lib.tab == 0 { lib.filter.text.as_str() } else { "" };
        lib.list.set(crate::app::save::filter_shelves(&lib.all, q));
        lib.list.msg = if lib.list.is_empty() && !q.trim().is_empty() { tr("Nenhuma playlist com esse nome") } else { String::new() };
    }

    pub fn load_library(&mut self) -> Vec<Effect> {
        if self.on_local_tab() {
            if self.library.loaded_for == Some(self.library.tab) {
                return vec![];
            }
            self.library.loaded_for = Some(self.library.tab);
            if self.local_songs.is_some() {
                self.lib_refilter();
                return vec![];
            }
            // no folder yet: the tab shows "Configurar pastas"
            if self.cfg.local_dirs.is_empty() {
                self.library.list = ListView::default();
                return vec![];
            }
            self.library.list = ListView { loading: true, msg: tr("Carregando…"), ..Default::default() };
            return vec![Effect::Fetch(Req::Local { dirs: self.cfg.local_dirs.clone() })];
        }
        if !self.logged {
            self.library.list = ListView::default();
            self.library.loaded_for = None;
            return vec![];
        }
        if self.library.loaded_for == Some(self.library.tab) {
            return vec![];
        }
        self.library.loaded_for = Some(self.library.tab);
        self.library.list = ListView { loading: true, msg: tr("Carregando…"), ..Default::default() };
        vec![Effect::Fetch(Req::Library { tab: self.library.tab })]
    }

    pub fn do_search(&mut self) -> Vec<Effect> {
        let q = self.search.input.text.trim().to_string();
        if q.is_empty() {
            return vec![];
        }
        self.search.query = q.clone();
        self.search.seq += 1;
        self.search.editing = false;
        self.search.suggestions.clear();
        self.search.sugg_due = None;
        self.search.list = ListView { loading: true, msg: tr("Carregando…"), ..Default::default() };
        vec![Effect::Fetch(Req::Search { seq: self.search.seq, q, filter: self.search.filter })]
    }

    pub fn open_page(&mut self, x: Value) -> Vec<Effect> {
        let Some(_) = x["browseId"].as_str() else { return vec![] };
        let seq = self.next_seq();
        self.pages.push(PageView { seq, x: x.clone(), header: json!({ "title": x["title"] }), list: ListView { loading: true, msg: tr("Carregando…"), ..Default::default() }, tracks: None, auto: None, retry_at: None, retried: false });
        vec![Effect::Fetch(Req::Page { seq, x })]
    }
}

/// Short message for a failed like/dislike (401 = not signed in), as the desktop app words it.
fn rate_error(e: &str, dislike: bool) -> String {
    let l = e.to_lowercase();
    tr(if l.contains("401") || l.contains("unauthenticated") || l.contains("signed in") {
        if dislike { "Entre na sua conta do YouTube Music para marcar como não curti." } else { "Entre na sua conta do YouTube Music para curtir." }
    } else if l.contains("403") {
        if dislike { "O YouTube não permitiu marcar como não curti agora. Tente de novo." } else { "O YouTube não permitiu curtir agora. Tente de novo." }
    } else if dislike {
        "Não deu para marcar como não curti. Verifique sua conexão."
    } else {
        "Não deu para curtir. Verifique sua conexão."
    })
}
