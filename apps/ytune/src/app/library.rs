// Library tabs.
use super::*;

impl App {
    // ---------------- library ----------------

    pub fn set_lib_tab(self: &Rc<Self>, i: i32) {
        let i = (i.max(0) as usize).min(local::LIB_LOCAL);
        {
            let mut st = self.st.borrow_mut();
            st.lib_tab = i;
            st.lib_query.clear();
        }
        self.ui.set_lib_tab(i as i32);
        self.ui.set_lib_query("".into());
        self.ui.set_local_asking(false);
        self.load_library();
    }

    /// Library tab (signed in only; anonymous shows the sign-in card in the UI).
    pub fn load_library(self: &Rc<Self>) {
        if self.on_local_tab() {
            return self.load_local();
        }
        if !self.st.borrow().logged {
            self.fill(LIBRARY, vec![]);
            log("library", json!({ "logged": false }));
            return;
        }
        let tab = self.st.borrow().lib_tab;
        let (id, grid) = LIB_TABS[tab];
        self.st.borrow_mut().lib_all.clear();
        self.fill(LIBRARY, vec![]);
        self.ui.set_lib_msg(tr("Carregando…").into());
        let api = self.api.clone();
        let t0 = Instant::now();
        let rid = crate::innertube::diag_next_id();
        bg(move || {
            crate::innertube::diag_set_parent(rid);
            api.page(id)
        }, move |app, r| {
            if app.st.borrow().lib_tab != tab {
                return;
            }
            match r {
                Ok(pg) => {
                    let shelves = library_shelves(&pg, grid);
                    let n: usize = shelves.iter().map(|x| x["items"].as_array().map(|a| a.len()).unwrap_or(0)).sum();
                    if ytune_core::diag::on() {
                        let msg = (n == 0).then_some("nothing_saved");
                        diag::page("library", Some(id), rid, t0.elapsed().as_millis(), Ok((shelves.len(), n, pg["loggedIn"].as_bool())), app.st.borrow().logged, msg);
                    }
                    log("library", json!({ "tab": tab, "ms": t0.elapsed().as_millis(), "shelves": shelves.len(), "items": n, "loggedIn": pg["loggedIn"] }));
                    if pg["loggedIn"] == false && app.st.borrow().logged {
                        super::account::SIGNED_OUT_SEEN.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    app.st.borrow_mut().lib_all = shelves;
                    if n == 0 {
                        app.ui.set_lib_msg(tr("Nada salvo aqui ainda.").into());
                        app.fill(LIBRARY, vec![]);
                    } else {
                        app.lib_show();
                    }
                }
                Err(e) => {
                    log("error", json!({ "where": "library", "e": e }));
                    if ytune_core::diag::on() {
                        diag::page("library", Some(id), rid, t0.elapsed().as_millis(), Err(e.as_str()), app.st.borrow().logged, Some("load_failed"));
                    }
                    app.ui.set_lib_msg(tr("Não deu para carregar a biblioteca.").into());
                }
            }
        });
    }

    /// Library > Playlists search typed: the cards are filtered live.
    pub fn lib_filter(self: &Rc<Self>, q: &str) {
        self.st.borrow_mut().lib_query = q.to_string();
        self.lib_show();
    }

    /// Shows the loaded library through the search (Playlists tab only). The page keeps the
    /// filtered items themselves, so a click on a card reaches the right playlist.
    pub(super) fn lib_show(&self) {
        if self.on_local_tab() {
            return self.local_show();
        }
        let shelves = {
            let st = self.st.borrow();
            lib_view(&st.lib_all, st.lib_tab, &st.lib_query)
        };
        let none = shelves.iter().all(|sh| sh["items"].as_array().map(|a| a.is_empty()).unwrap_or(true));
        let searching = !self.st.borrow().lib_query.trim().is_empty();
        self.ui.set_lib_msg(if none && searching { tr("Nenhuma playlist com esse nome").into() } else { "".into() });
        self.fill(LIBRARY, shelves);
    }
}

/// The library page's shelves: `all` filtered by `q` on the Playlists tab (0), as is elsewhere.
pub fn lib_view(all: &[Value], tab: usize, q: &str) -> Vec<Value> {
    if tab == 0 {
        super::save::filter_shelves(all, q)
    } else {
        all.to_vec()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn library_search_filters_playlists_and_keeps_items() {
        let all = vec![json!({ "title": "", "continuation": "T", "items": [
            { "title": "Forró do Sítio", "browseId": "VL1" }, { "title": "Jazz", "browseId": "VL2" }, { "title": "FORRÓ antigo", "browseId": "VL3" },
        ] })];
        let v = super::lib_view(&all, 0, "forro");
        let ids: Vec<&str> = v[0]["items"].as_array().unwrap().iter().map(|x| x["browseId"].as_str().unwrap()).collect();
        // card i of the filtered page is the playlist itself (activate reads page.data[s][i])
        assert_eq!(ids, ["VL1", "VL3"]);
        assert_eq!(v[0]["continuation"], "T");
        assert!(super::lib_view(&all, 0, "zzz")[0]["items"].as_array().unwrap().is_empty());
        assert_eq!(super::lib_view(&all, 0, " ")[0]["items"].as_array().unwrap().len(), 3);
        // other tabs ignore the search
        assert_eq!(super::lib_view(&all, 2, "forro")[0]["items"].as_array().unwrap().len(), 3);
    }
}
