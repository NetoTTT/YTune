// Library tabs.
use super::*;

impl App {
    // ---------------- library ----------------

    pub fn set_lib_tab(self: &Rc<Self>, i: i32) {
        let i = (i.max(0) as usize).min(LIB_TABS.len() - 1);
        self.st.borrow_mut().lib_tab = i;
        self.ui.set_lib_tab(i as i32);
        self.load_library();
    }

    /// Library tab (signed in only; anonymous shows the sign-in card in the UI).
    pub fn load_library(self: &Rc<Self>) {
        if !self.st.borrow().logged {
            self.fill(LIBRARY, vec![]);
            log("library", json!({ "logged": false }));
            return;
        }
        let tab = self.st.borrow().lib_tab;
        let (id, grid) = LIB_TABS[tab];
        self.fill(LIBRARY, vec![]);
        self.ui.set_lib_msg(tr("Carregando…").into());
        let api = self.api.clone();
        let t0 = Instant::now();
        bg(move || api.page(id), move |app, r| {
            if app.st.borrow().lib_tab != tab {
                return;
            }
            match r {
                Ok(pg) => {
                    let shelves = library_shelves(&pg, grid);
                    let n: usize = shelves.iter().map(|x| x["items"].as_array().map(|a| a.len()).unwrap_or(0)).sum();
                    log("library", json!({ "tab": tab, "ms": t0.elapsed().as_millis(), "shelves": shelves.len(), "items": n, "loggedIn": pg["loggedIn"] }));
                    app.ui.set_lib_msg(if n == 0 { tr("Nada salvo aqui ainda.").into() } else { "".into() });
                    app.fill(LIBRARY, shelves);
                }
                Err(e) => {
                    log("error", json!({ "where": "library", "e": e }));
                    app.ui.set_lib_msg(tr("Não deu para carregar a biblioteca.").into());
                }
            }
        });
    }
}
