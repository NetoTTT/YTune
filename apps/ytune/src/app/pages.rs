// Pages: home, search, filling shelves and items.
use super::*;

impl App {
    // ---------------- pages ----------------

    pub(super) fn page(&self, which: i32) -> &Page {
        match which {
            HOME => &self.home,
            SEARCH => &self.search,
            LIBRARY => &self.library,
            _ => &self.detail,
        }
    }

    /// Card picture size for a page: the album page keeps the default, the others follow the setting.
    pub(super) fn card_for(&self, which: i32) -> f32 {
        if which == DETAIL { CARD } else { self.card_l.get() }
    }

    /// Card size changed: re-render the card pictures at the new size (sharp at any size).
    pub fn set_card_size(&self, i: i32) {
        let i = i.clamp(0, 2);
        self.ui.set_card_size(i);
        self.card_l.set([112.0, 144.0, 196.0][i as usize]);
        let l = self.card_l.get();
        for (which, page) in [(0, &self.home), (1, &self.search), (LIBRARY, &self.library)] {
            let _ = which;
            let data = page.data.borrow();
            for (si, m) in page.items.borrow().iter().enumerate() {
                if data.get(si).map(|d| d["type"] == "rows").unwrap_or(true) {
                    continue;
                }
                for k in 0..m.row_count() {
                    let mut r = m.row_data(k).unwrap();
                    let img = self.img(r.thumb.as_str(), l);
                    if img.size().width > 0 {
                        r.img = img;
                        m.set_row_data(k, r);
                    }
                }
            }
        }
    }

    pub(super) fn pages(&self) -> [&Page; 4] {
        [&self.home, &self.search, &self.library, &self.detail]
    }

    pub(super) fn shelf(&self, sh: &Value, m: Rc<VecModel<Item>>) -> Shelf {
        Shelf {
            title: s(&sh["title"]),
            rows: sh["type"] == "rows",
            grid: sh["type"] == "grid",
            more: sh["more"] == true && sh["continuation"].is_string(),
            items: ModelRc::from(m),
        }
    }

    pub(super) fn fill(&self, which: i32, shelves: Vec<Value>) {
        let page = self.page(which);
        let mut models = Vec::new();
        let mut rows = Vec::new();
        for sh in &shelves {
            let size = if sh["type"] == "rows" { ROW } else { self.card_for(which) };
            let items: Vec<Item> = sh["items"].as_array().map(|a| a.iter().map(|x| self.item(x, size)).collect()).unwrap_or_default();
            let m = Rc::new(VecModel::from(items));
            rows.push(self.shelf(sh, m.clone()));
            models.push(m);
        }
        page.gen.set(page.gen.get() + 1);
        *page.items.borrow_mut() = models;
        *page.data.borrow_mut() = shelves;
        page.model.set_vec(rows);
        compact_heap_soon();
        match which {
            HOME => self.ui.set_home_y(0.0),
            SEARCH => self.ui.set_search_y(0.0),
            LIBRARY => self.ui.set_lib_y(0.0),
            _ => self.ui.set_detail_y(0.0),
        }
        self.mark_playing();
    }

    /// "Mostrar mais" under a list: next page through its continuation token.
    pub fn more(self: &Rc<Self>, which: i32, si: usize) {
        let page = self.page(which);
        let Some(tok) = page.data.borrow().get(si).and_then(|sh| sh["continuation"].as_str().map(String::from)) else { return };
        let gen = page.gen.get();
        let endpoint = if which == SEARCH { "search" } else { "browse" };
        let api = self.api.clone();
        log("more-list", json!({ "page": which, "shelf": si }));
        bg(move || api.more(endpoint, &tok), move |app, r| {
            let page = app.page(which);
            if page.gen.get() != gen {
                return;
            }
            match r {
                Ok(m) => {
                    let (thumb, artist) = {
                        let meta = app.detail_meta.borrow();
                        (meta["header"]["thumb"].clone(), meta["header"]["strapline"].clone())
                    };
                    let mut items = m["items"].as_array().cloned().unwrap_or_default();
                    if which == DETAIL {
                        for t in items.iter_mut() {
                            if t["thumb"].is_null() {
                                t["thumb"] = thumb.clone();
                            }
                            if t["artist"].as_str().unwrap_or("").is_empty() && artist.is_string() {
                                t["artist"] = artist.clone();
                            }
                        }
                    }
                    log("more-list-ok", json!({ "page": which, "n": items.len(), "cont": m["continuation"].is_string() }));
                    // the library keeps every page whole; the page gets the search's matches
                    if which == LIBRARY {
                        let mut st = app.st.borrow_mut();
                        if let Some(sh) = st.lib_all.get_mut(si) {
                            if let Some(a) = sh["items"].as_array_mut() {
                                a.extend(items.iter().cloned());
                            }
                            sh["continuation"] = m["continuation"].clone();
                        }
                        let (tab, q) = (st.lib_tab, st.lib_query.clone());
                        drop(st);
                        if tab == 0 {
                            items = super::save::filter_lists(&items, &q).into_iter().map(|i| items[i].clone()).collect();
                        }
                    }
                    let (size, shelf) = {
                        let mut data = page.data.borrow_mut();
                        let Some(sh) = data.get_mut(si) else { return };
                        let mut all = sh["items"].as_array().cloned().unwrap_or_default();
                        all.extend(items.iter().cloned());
                        sh["items"] = json!(all);
                        sh["continuation"] = m["continuation"].clone();
                        (if sh["type"] == "rows" { ROW } else { app.card_for(which) }, sh.clone())
                    };
                    let models = page.items.borrow();
                    if let Some(model) = models.get(si) {
                        for x in &items {
                            model.push(app.item(x, size));
                        }
                        page.model.set_row_data(si, app.shelf(&shelf, model.clone()));
                    }
                    drop(models);
                    app.mark_playing();
                }
                Err(e) => {
                    log("error", json!({ "where": "more-list", "e": e }));
                    app.toast(&tr("Não deu para carregar mais."));
                }
            }
        });
    }

    pub fn load_home(self: &Rc<Self>) {
        self.ui.set_loading(true);
        let api = self.api.clone();
        let t0 = Instant::now();
        let rid = crate::innertube::diag_next_id();
        bg(move || {
            crate::innertube::diag_set_parent(rid);
            api.home(4)
        }, move |app, r| {
            app.ui.set_loading(false);
            if ytune_core::diag::on() {
                let res = match &r {
                    Ok(sh) => Ok((sh.len(), sh.iter().map(|x| x["items"].as_array().map(|a| a.len()).unwrap_or(0)).sum::<usize>(), None)),
                    Err(e) => Err(e.as_str()),
                };
                diag::page("home", None, rid, t0.elapsed().as_millis(), res, app.st.borrow().logged, None);
            }
            match r {
                Ok(sh) => {
                    log("home", json!({ "ms": t0.elapsed().as_millis(), "shelves": sh.len(),
                        "items": sh.iter().map(|x| x["items"].as_array().map(|a| a.len()).unwrap_or(0)).sum::<usize>() }));
                    app.fill(0, sh);
                    app.ui.set_status("".into());
                }
                Err(e) => {
                    log("error", json!({ "where": "home", "e": e }));
                    app.ui.set_status(trf("Erro ao carregar o início: {}", &[&e]).into());
                }
            }
        });
    }

    pub fn do_search(self: &Rc<Self>, q: String) {
        let q = q.trim().to_string();
        if q.is_empty() {
            return;
        }
        // a pasted YouTube / YouTube Music / ytune:// link opens instead of being searched
        if let Some(t) = ytune_core::item::link_target(&q) {
            use ytune_core::item::LinkTarget;
            match t {
                LinkTarget::Video { id, .. } => {
                    self.ui.set_status(tr("Tocando o link…").into());
                    self.start_radio(json!({ "kind": "song", "videoId": id, "title": id }));
                }
                LinkTarget::Playlist(l) => self.open_page(json!({ "browseId": format!("VL{l}"), "kind": "playlist", "title": tr("Playlist") }), true),
                LinkTarget::Browse(b) => {
                    let kind = if b.starts_with("UC") { "artist" } else { "album" };
                    self.open_page(json!({ "browseId": b, "kind": kind, "title": tr("Abrindo o link…") }), true)
                }
            }
            return;
        }
        self.ui.set_page(1);
        self.ui.set_loading(true);
        self.st.borrow_mut().query = q.clone();
        let filter = self.st.borrow().filter;
        let api = self.api.clone();
        let t0 = Instant::now();
        let fkey = SEARCH_FILTERS.get(filter as usize).map(|f| f.0).unwrap_or("");
        // Only the latest search may fill the page (a filter click can overtake the previous one).
        self.search.gen.set(self.search.gen.get() + 1);
        let seq = self.search.gen.get();
        bg(move || api.search(&q, if fkey.is_empty() { None } else { Some(fkey) }), move |app, r| {
            if app.search.gen.get() != seq {
                log("search-stale", json!({ "filter": filter }));
                return;
            }
            app.ui.set_loading(false);
            match r {
                Ok(sh) => {
                    let n: usize = sh.iter().map(|x| x["items"].as_array().map(|a| a.len()).unwrap_or(0)).sum();
                    log("search", json!({ "ms": t0.elapsed().as_millis(), "filter": filter, "shelves": sh.len(), "items": n }));
                    app.ui.set_status(if n == 0 { tr("Nada encontrado").into() } else { "".into() });
                    let sh = if filter == 0 {
                        group_all(sh)
                    } else {
                        // One list for a filter: every item as a row, "Mostrar mais" through the token.
                        let items: Vec<Value> = sh.iter().flat_map(|x| x["items"].as_array().cloned().unwrap_or_default()).collect();
                        let cont = sh.iter().find_map(|x| x["continuation"].as_str().map(String::from));
                        vec![json!({ "title": tr(SEARCH_FILTERS[filter as usize].1), "type": "rows", "items": items, "continuation": cont, "more": true })]
                    };
                    log("search-sections", json!({ "sections": sh.iter().map(|x| format!("{}:{}", x["title"].as_str().unwrap_or(""),
                        x["items"].as_array().map(|a| a.len()).unwrap_or(0))).collect::<Vec<_>>() }));
                    app.fill(SEARCH, sh);
                }
                Err(e) => {
                    log("error", json!({ "where": "search", "e": e }));
                    app.ui.set_status(trf("Erro na busca: {}", &[&e]).into());
                }
            }
        });
    }

    pub fn set_filter(self: &Rc<Self>, f: i32) {
        let f = f.clamp(0, SEARCH_FILTERS.len() as i32 - 1);
        self.st.borrow_mut().filter = f;
        self.ui.set_filter(f);
        let q = self.st.borrow().query.clone();
        self.do_search(q);
    }
}
