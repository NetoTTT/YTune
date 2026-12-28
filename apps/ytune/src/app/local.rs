// Library > Locais: the user's own songs. The music folders are the service's list (`local_dirs`,
// shared with the TUI, PROTOCOL.md "Local songs"); the songs are scanned here and played by the
// service in a queue of their own. Removing a folder only takes it out of the list: files stay.
use super::*;
use ytune_service::local::{folder_name, Songs};

/// Library > Locais (after the YouTube Music tabs; needs no account).
pub(super) const LIB_LOCAL: usize = LIB_TABS.len();

/// The folders of a `config` answer or event; None when it has none (an older service).
pub fn dirs_of(cfg: &Value) -> Option<Vec<String>> {
    cfg["local_dirs"].as_array().map(|l| l.iter().filter_map(|d| d.as_str().map(String::from)).collect())
}

/// The rows Library > Locais shows: the scope's songs through the search, as one row shelf.
pub fn local_view(songs: &Songs, scope: Option<usize>, q: &str) -> Vec<Value> {
    vec![json!({ "title": "", "type": "rows", "items": songs.search(scope, q) })]
}

/// The message under the rows: nothing found for the search, or no songs in the folders.
pub fn local_msg(shown: usize, searching: bool) -> &'static str {
    match (shown, searching) {
        (0, true) => "Nada encontrado",
        (0, false) => "Nenhuma música nessas pastas",
        _ => "",
    }
}

/// Takes the service's folder list (a `config` answer or event) into the state; true when it changed
/// (the songs are scanned again and the scope goes back to every folder).
fn take_dirs(st: &mut St, cfg: &Value) -> bool {
    let Some(dirs) = dirs_of(cfg) else { return false };
    if dirs == st.local_dirs {
        return false;
    }
    st.local_dirs = dirs;
    st.local_songs = None;
    st.local_scope = None;
    true
}

impl App {
    pub(super) fn on_local_tab(&self) -> bool {
        self.st.borrow().lib_tab == LIB_LOCAL
    }

    /// The tab opened (or the folders changed): scans once, then filters what it has.
    pub(super) fn load_local(self: &Rc<Self>) {
        let dirs = self.st.borrow().local_dirs.clone();
        self.ui.set_local_empty(dirs.is_empty());
        if dirs.is_empty() {
            self.ui.set_lib_msg("".into());
            self.fill(LIBRARY, vec![]);
            return;
        }
        if self.st.borrow().local_songs.is_some() {
            return self.local_show();
        }
        self.fill(LIBRARY, vec![]);
        self.ui.set_lib_msg(tr("Carregando…").into());
        let t0 = Instant::now();
        let want = dirs.clone();
        bg(move || ytune_service::local::scan_all(&dirs), move |app, r| {
            // an answer for folders that changed meanwhile is dropped
            if app.st.borrow().local_dirs != want {
                return;
            }
            match r {
                Ok(v) => {
                    let songs = Songs::from_scan(&v);
                    log("local-scan", json!({ "folders": want.len(), "songs": songs.all.len(), "ms": t0.elapsed().as_millis() }));
                    ytune_core::diag::ev!("lite-local-scan", { "folders": want.len(), "songs": songs.all.len(), "ms": t0.elapsed().as_millis() as u64 });
                    app.st.borrow_mut().local_songs = Some(songs);
                    if app.on_local_tab() {
                        app.local_show();
                    }
                }
                Err(_) => {
                    // the error quotes the folder: only that it failed is logged
                    log("error", json!({ "where": "local-scan", "folders": want.len() }));
                    if app.on_local_tab() {
                        app.ui.set_lib_msg(tr("Não deu para ler as pastas de música").into());
                    }
                }
            }
        });
    }

    /// The scanned songs of the scope through the search.
    pub(super) fn local_show(&self) {
        let (shelves, searching) = {
            let st = self.st.borrow();
            let Some(songs) = st.local_songs.as_ref() else { return };
            (local_view(songs, st.local_scope, &st.lib_query), !st.lib_query.trim().is_empty())
        };
        let n = shelves[0]["items"].as_array().map_or(0, Vec::len);
        let msg = local_msg(n, searching);
        self.ui.set_lib_msg(if msg.is_empty() { "".into() } else { tr(msg).into() });
        self.fill(LIBRARY, if n == 0 { vec![] } else { shelves });
    }

    /// The scope pills: -1 every folder, else one.
    pub fn set_local_scope(self: &Rc<Self>, i: i32) {
        let n = self.st.borrow().local_dirs.len();
        let scope = usize::try_from(i).ok().filter(|i| *i < n);
        self.st.borrow_mut().local_scope = scope;
        self.ui.set_local_scope(scope.map_or(-1, |i| i as i32));
        self.ui.set_local_asking(false);
        self.local_show();
    }

    /// Plays the shown songs from `i` in the service's local queue.
    pub(super) fn play_local(self: &Rc<Self>, songs: Vec<Value>, i: usize) {
        if !service::client() {
            return self.toast(&tr("Músicas locais precisam do serviço do YTune"));
        }
        if self.together.borrow().role != 0 {
            return self.toast(&tr("Saia da sala para tocar músicas locais"));
        }
        log("local-play", json!({ "len": songs.len(), "i": i }));
        self.svc("play_tracks", json!({ "tracks": songs, "i": i }));
    }

    /// "Adicionar pasta": the system's folder picker, then the service's list.
    pub fn local_add(self: &Rc<Self>) {
        if !service::client() {
            return self.toast(&tr("Músicas locais precisam do serviço do YTune"));
        }
        crate::os::pick_folder(Box::new(|p| {
            let Some(d) = p.and_then(|p| p.to_str().map(String::from)) else { return };
            with_app(|a| a.local_add_dir(d));
        }));
    }

    fn local_add_dir(self: &Rc<Self>, d: String) {
        if self.st.borrow().local_dirs.contains(&d) {
            return self.toast(&tr("Essa pasta já está na lista"));
        }
        self.toast(&trf("Pasta adicionada: {}", &[&folder_name(&d)]));
        // the service answers (and tells every front end) with the new list
        self.svc("config", json!({ "local_dirs_add": d }));
    }

    /// "Remover" after the confirmation: the folder in scope leaves the list (its files stay).
    pub fn local_remove(self: &Rc<Self>) {
        self.ui.set_local_asking(false);
        let Some(d) = ({
            let st = self.st.borrow();
            st.local_scope.and_then(|i| st.local_dirs.get(i).cloned())
        }) else {
            return;
        };
        self.toast(&trf("Pasta removida da lista: {}", &[&folder_name(&d)]));
        self.svc("config", json!({ "local_dirs_remove": d }));
    }

    /// The service's settings (`config` answer or event): its folder list is the one shown.
    pub(super) fn adopt_local_dirs(self: &Rc<Self>, cfg: &Value) {
        let changed = take_dirs(&mut self.st.borrow_mut(), cfg);
        ytune_core::diag::ev!("lite-local-dirs", { "has_list": cfg["local_dirs"].is_array(), "folders": self.st.borrow().local_dirs.len(), "changed": changed, "on_tab": self.on_local_tab() });
        if !changed {
            return;
        }
        log("local-dirs", json!({ "folders": self.st.borrow().local_dirs.len() }));
        let names: Vec<SharedString> = self.st.borrow().local_dirs.iter().map(|d| folder_name(d).into()).collect();
        self.ui.set_local_folders(Rc::new(VecModel::from(names)).into());
        self.ui.set_local_scope(-1);
        self.ui.set_local_asking(false);
        if self.ui.get_page() == LIBRARY && self.on_local_tab() {
            self.load_local();
        } else {
            self.ui.set_local_empty(self.st.borrow().local_dirs.is_empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(n: &str) -> Value {
        json!({ "kind": "song", "videoId": format!("local-{n}"), "title": n, "artist": format!("by {n}"), "path": format!("/m/{n}.mp3") })
    }

    #[test]
    fn the_tab_follows_the_youtube_ones() {
        assert_eq!(LIB_LOCAL, 5);
    }

    #[test]
    fn folders_come_from_the_service_settings() {
        assert_eq!(dirs_of(&json!({ "local_dirs": ["/a", 3, "/b"] })), Some(vec!["/a".to_string(), "/b".to_string()]));
        assert_eq!(dirs_of(&json!({ "local_dirs": [] })), Some(vec![]));
        assert_eq!(dirs_of(&json!({ "discord": true })), None, "an older service: the list stays");
    }

    #[test]
    fn a_service_config_reaches_the_state() {
        // the path of a folder added in either app: the service's `config` (answer or broadcast) as the
        // link hands it over, then the Lite state
        let ev = json!({ "ev": "config", "data": { "local_dirs": ["/m", "/n"], "local_dirs_set": true } });
        let ytune_service::remote::Incoming::Service(v) = ytune_service::remote::map_event(&ev) else { panic!("config dropped by the link") };
        let mut st = St { local_songs: Some(Songs::default()), local_scope: Some(1), ..Default::default() };
        assert!(take_dirs(&mut st, &v["data"]));
        assert_eq!((st.local_dirs.clone(), st.local_songs.is_none(), st.local_scope), (vec!["/m".to_string(), "/n".into()], true, None));
        assert!(!take_dirs(&mut st, &v["data"]), "the same list again");
        assert!(!take_dirs(&mut st, &json!({ "discord": true })) && st.local_dirs.len() == 2);
        assert!(take_dirs(&mut st, &json!({ "local_dirs": [] })) && st.local_dirs.is_empty());
    }

    #[test]
    fn rows_of_a_scope_through_the_search() {
        let s = Songs::from_scan(&json!([[f("b"), f("a")], [f("c")]]));
        let titles = |v: &[Value]| v[0]["items"].as_array().unwrap().iter().map(|x| x["title"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let all = local_view(&s, None, "");
        assert_eq!((all[0]["type"].as_str(), titles(&all)), (Some("rows"), vec!["a".to_string(), "b".into(), "c".into()]));
        assert_eq!(titles(&local_view(&s, Some(0), "")), ["b", "a"]);
        assert_eq!(titles(&local_view(&s, Some(1), "by c")), ["c"]);
        assert!(titles(&local_view(&s, Some(0), "by c")).is_empty());
        assert_eq!(local_msg(0, true), "Nada encontrado");
        assert_eq!(local_msg(0, false), "Nenhuma música nessas pastas");
        assert_eq!(local_msg(2, true), "");
    }
}
