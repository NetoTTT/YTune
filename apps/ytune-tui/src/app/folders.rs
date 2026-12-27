// Library > Local folders: the folder browser (an overlay) that adds music folders to tui.toml
// (`local_dirs`), the scope of the tab ("Todas as pastas" or one folder) and removing a folder, which
// only takes it out of the config: files are never touched.
use super::*;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use std::path::{Path, PathBuf};
use ytune_core::i18n::{tr, trf};

/// The folder browser: the subfolders of `dir`, hidden and system ones left out.
#[derive(Debug, Default)]
pub struct FolderBrowser {
    /// None: above every drive (Windows only; elsewhere the top is "/")
    pub dir: Option<PathBuf>,
    /// (name, path) of the subfolders, by name
    pub entries: Vec<(String, PathBuf)>,
    /// the cursor over the subfolders, then the songs (`entries.len() + j` is song j)
    pub sel: usize,
    /// first line shown (kept by the drawing; the songs' header is a line too)
    pub off: Cell<usize>,
    /// supported songs right in `dir` (not in its subfolders): file names without extension, by name
    pub songs: Vec<String>,
    pub error: String,
}

/// Clickable parts of the browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderHit {
    /// the box itself (a click there does not close it)
    Modal,
    /// the folder rows (row = off + line)
    Rows,
    Up,
    Add,
    Done,
}

/// Clickable parts of Library > Local: a scope pill (None: every folder), add, remove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalHit {
    Scope(Option<usize>),
    Add,
    Remove,
}

/// The top of the tree: "/" (None on Windows, where the drives are listed instead).
fn top() -> Option<PathBuf> {
    if cfg!(windows) {
        None
    } else {
        Some(PathBuf::from("/"))
    }
}

/// A folder hidden by its name (".config", "$RECYCLE.BIN") or, on Windows, by its attributes.
fn hidden(e: &std::fs::DirEntry) -> bool {
    let name = e.file_name();
    let n = name.to_string_lossy();
    if n.starts_with('.') || n.starts_with('$') {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM
        if e.metadata().is_ok_and(|m| m.file_attributes() & 0x6 != 0) {
            return true;
        }
    }
    false
}

/// The drives there are (A: and B: are not probed: a floppy drive can hang).
fn drives() -> Vec<(String, PathBuf)> {
    if !cfg!(windows) {
        return vec![];
    }
    (b'C'..=b'Z').map(|c| format!("{}:\\", c as char)).filter(|d| Path::new(d).is_dir()).map(|d| (d.clone(), PathBuf::from(d))).collect()
}

impl FolderBrowser {
    pub fn at(dir: Option<PathBuf>) -> FolderBrowser {
        let mut b = FolderBrowser { dir, ..Default::default() };
        b.read();
        b
    }

    /// Opens on the home folder.
    pub fn home() -> FolderBrowser {
        FolderBrowser::at(dirs::home_dir().or_else(top))
    }

    fn read(&mut self) {
        self.entries.clear();
        self.songs.clear();
        self.error.clear();
        self.sel = 0;
        self.off.set(0);
        let Some(d) = &self.dir else {
            self.entries = drives();
            return;
        };
        match std::fs::read_dir(d) {
            Ok(rd) => {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        // a name that is not valid Unicode could not be saved in tui.toml
                        if let (false, Some(n)) = (hidden(&e), e.file_name().to_str()) {
                            self.entries.push((n.to_string(), p));
                        }
                    } else if ytune_service::local::is_song(&p) {
                        if let Some(n) = p.file_stem().map(|n| n.to_string_lossy().into_owned()) {
                            self.songs.push(n);
                        }
                    }
                }
            }
            Err(_) => self.error = tr("Não deu para abrir esta pasta"),
        }
        self.entries.sort_by_cached_key(|(n, _)| ytune_core::item::fold(n));
        self.songs.sort_by_cached_key(|n| ytune_core::item::fold(n));
    }

    /// Rows the cursor goes over: the subfolders, then the songs.
    pub fn rows(&self) -> usize {
        self.entries.len() + self.songs.len()
    }

    /// The line of row `i` in the list (the songs' header sits between folders and songs).
    pub fn line_of(&self, i: usize) -> usize {
        if i < self.entries.len() {
            i
        } else {
            i + 1
        }
    }

    /// The row on line `l`, None for the header.
    pub fn row_at(&self, l: usize) -> Option<usize> {
        let e = self.entries.len();
        match l {
            l if l < e => Some(l),
            l if l == e => None,
            l => Some(l - 1).filter(|i| *i < self.rows()),
        }
    }

    /// Enters the selected folder (a song row: nothing).
    pub fn open(&mut self) {
        if let Some((_, p)) = self.entries.get(self.sel).cloned() {
            self.dir = Some(p);
            self.read();
        }
    }

    /// One level up, on the folder it came from; above home the tree goes on to the top.
    pub fn up(&mut self) {
        let Some(d) = self.dir.clone() else { return };
        let parent = d.parent().map(Path::to_path_buf);
        // "/" has nowhere to go; "C:\" goes to the drives
        if parent.is_none() && top().is_some() {
            return;
        }
        self.dir = parent;
        self.read();
        if let Some(i) = self.entries.iter().position(|(_, p)| *p == d) {
            self.sel = i;
        }
    }

    /// The title line: the folder's path (or "Este computador" above the drives).
    pub fn where_(&self) -> String {
        match &self.dir {
            Some(d) => d.to_string_lossy().into_owned(),
            None => tr("Este computador"),
        }
    }
}

/// How a music folder is named in the tab: its last part ("Music"), or the whole path for a drive.
pub use ytune_service::local::folder_name;

impl State {
    /// "Configurar pastas" / "Adicionar pasta": the browser, on the home folder.
    pub fn open_folders(&mut self) -> Vec<Effect> {
        self.overlay = Overlay::Folders(FolderBrowser::home());
        vec![]
    }

    pub fn folders_key(&mut self, k: KeyEvent) -> Vec<Effect> {
        let Overlay::Folders(b) = &mut self.overlay else { return vec![] };
        let last = b.rows().saturating_sub(1);
        match k.code {
            KeyCode::Down | KeyCode::Char('j') => b.sel = (b.sel + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => b.sel = b.sel.saturating_sub(1),
            KeyCode::PageDown => b.sel = (b.sel + 10).min(last),
            KeyCode::PageUp => b.sel = b.sel.saturating_sub(10),
            KeyCode::Home => b.sel = 0,
            KeyCode::End => b.sel = last,
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => b.open(),
            KeyCode::Backspace | KeyCode::Left | KeyCode::Char('h') => b.up(),
            KeyCode::Char('a') | KeyCode::Char(' ') => return self.add_folder(),
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = Overlay::None,
            _ => {}
        }
        vec![]
    }

    pub fn folders_wheel(&mut self, d: isize) {
        if let Overlay::Folders(b) = &mut self.overlay {
            b.sel = (b.sel as isize + d.signum()).clamp(0, b.rows().saturating_sub(1) as isize) as usize;
        }
    }

    pub fn folders_click(&mut self, hits: &[(Rect, FolderHit)], x: u16, y: u16, double: bool) -> Vec<Effect> {
        let inside = |r: &Rect| x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
        let hit = hits.iter().filter(|(_, h)| *h != FolderHit::Modal).find(|(r, _)| inside(r)).copied();
        let Overlay::Folders(b) = &mut self.overlay else { return vec![] };
        let Some((r, h)) = hit else {
            if !hits.iter().any(|(r, h)| *h == FolderHit::Modal && inside(r)) {
                self.overlay = Overlay::None;
            }
            return vec![];
        };
        match h {
            FolderHit::Rows => {
                // a click picks, a double click on a folder enters it
                if let Some(row) = b.row_at(b.off.get() + (y - r.y) as usize) {
                    b.sel = row;
                    if double {
                        b.open();
                    }
                }
            }
            FolderHit::Up => b.up(),
            FolderHit::Add => return self.add_folder(),
            FolderHit::Done => self.overlay = Overlay::None,
            FolderHit::Modal => {}
        }
        vec![]
    }

    /// Adds the browser's current folder to `local_dirs`.
    pub fn add_folder(&mut self) -> Vec<Effect> {
        let Overlay::Folders(b) = &self.overlay else { return vec![] };
        let Some(d) = b.dir.as_ref().and_then(|d| d.to_str()).map(String::from) else {
            self.toast(tr("Abra uma pasta para adicionar"));
            return vec![];
        };
        if self.cfg.local_dirs.contains(&d) {
            self.toast(tr("Essa pasta já está na lista"));
            return vec![];
        }
        self.toast(trf("Pasta adicionada: {}", &[&folder_name(&d)]));
        self.cfg.local_dirs.push(d.clone());
        let mut fx = self.local_dirs_changed();
        // the service keeps the list every front end shares
        if self.remote {
            fx.extend(self.rc("config", json!({ "local_dirs_add": d })));
        }
        fx
    }

    /// Asks before taking the folder in scope out of the list.
    pub fn ask_remove_folder(&mut self) -> Vec<Effect> {
        match self.library.local_scope.filter(|i| *i < self.cfg.local_dirs.len()) {
            Some(i) => self.overlay = Overlay::ConfirmRemoveFolder(i),
            None => self.toast(tr("Escolha uma pasta para remover")),
        }
        vec![]
    }

    /// Takes folder `i` out of `local_dirs` (its files stay where they are).
    pub fn remove_folder(&mut self, i: usize) -> Vec<Effect> {
        if i >= self.cfg.local_dirs.len() {
            return vec![];
        }
        let d = self.cfg.local_dirs.remove(i);
        self.toast(trf("Pasta removida da lista: {}", &[&folder_name(&d)]));
        let mut fx = self.local_dirs_changed();
        if self.remote {
            fx.extend(self.rc("config", json!({ "local_dirs_remove": d })));
        }
        fx
    }

    /// The service's folder list (another front end may have changed it): taken, saved to tui.toml and
    /// scanned again when it differs.
    pub fn adopt_local_dirs(&mut self, cfg: &Value) -> Vec<Effect> {
        let Some(l) = cfg["local_dirs"].as_array() else { return vec![] };
        let dirs: Vec<String> = l.iter().filter_map(|d| d.as_str().map(String::from)).collect();
        if dirs == self.cfg.local_dirs {
            return vec![];
        }
        self.cfg.local_dirs = dirs;
        self.local_dirs_changed()
    }

    /// The folders changed: back to "Todas as pastas", saved, and scanned again.
    fn local_dirs_changed(&mut self) -> Vec<Effect> {
        self.library.local_scope = None;
        self.local_songs = None;
        self.library.loaded_for = None;
        let mut fx = vec![self.save_cfg()];
        if self.screen == Screen::Library && self.on_local_tab() {
            fx.extend(self.load_library());
        }
        fx
    }

    /// Shows every folder (None) or one.
    pub fn set_local_scope(&mut self, s: Option<usize>) -> Vec<Effect> {
        self.library.local_scope = s.filter(|i| *i < self.cfg.local_dirs.len());
        if self.local_songs.is_some() {
            self.lib_refilter();
        }
        vec![]
    }

    /// Library > Local's own keys (the tab on screen, nothing typed): Enter with no folder opens the
    /// browser, c adds a folder, e moves through the scopes, x removes the folder in scope.
    pub fn local_raw_key(&mut self, k: &KeyEvent) -> Option<Vec<Effect>> {
        if !(self.lib_filter_on() && self.on_local_tab()) || self.library.filtering || !k.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return None;
        }
        let none = self.cfg.local_dirs.is_empty();
        match k.code {
            KeyCode::Enter if none => Some(self.open_folders()),
            KeyCode::Char('c') => Some(self.open_folders()),
            KeyCode::Char('e') if !none => {
                let n = self.cfg.local_dirs.len();
                let next = match self.library.local_scope {
                    None => Some(0),
                    Some(i) if i + 1 < n => Some(i + 1),
                    Some(_) => None,
                };
                Some(self.set_local_scope(next))
            }
            KeyCode::Char('x') if !none => Some(self.ask_remove_folder()),
            _ => None,
        }
    }

    pub fn local_click(&mut self, h: LocalHit) -> Vec<Effect> {
        self.focus = Focus::Main;
        match h {
            LocalHit::Scope(s) => self.set_local_scope(s),
            LocalHit::Add => self.open_folders(),
            LocalHit::Remove => self.ask_remove_folder(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ytune-folders-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn browser_lists_folders_counts_songs_and_goes_up() {
        let d = tmp("browse");
        for f in ["Rock", "jazz", ".hidden", "$trash"] {
            std::fs::create_dir_all(d.join(f).join("in")).unwrap();
        }
        for f in ["a.mp3", "b.FLAC", "c.txt"] {
            std::fs::write(d.join(f), b"x").unwrap();
        }
        let mut b = FolderBrowser::at(Some(d.clone()));
        let names: Vec<&str> = b.entries.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["jazz", "Rock"], "hidden folders left out, by name");
        assert_eq!(b.songs, ["a", "b"], "songs by name, no extension");
        assert_eq!((b.rows(), b.line_of(2), b.row_at(2), b.row_at(3)), (4, 3, None, Some(2)), "the header between");
        // a song row opens nothing
        b.sel = 2;
        b.open();
        assert_eq!(b.dir.as_deref(), Some(d.as_path()));
        b.sel = 1;
        b.open();
        assert_eq!(b.dir.as_deref(), Some(d.join("Rock").as_path()));
        assert_eq!((b.entries.len(), b.songs.len()), (1, 0));
        b.up();
        assert_eq!((b.dir.as_deref(), b.sel), (Some(d.as_path()), 1), "back on the folder it came from");
        // all the way up: the top of the tree, and no further
        for _ in 0..64 {
            b.up();
        }
        if cfg!(windows) {
            assert!(b.dir.is_none() && b.entries.iter().all(|(n, _)| n.ends_with(":\\")));
        } else {
            assert_eq!(b.dir.as_deref(), Some(Path::new("/")));
        }
        let missing = FolderBrowser::at(Some(d.join("nope")));
        assert!(!missing.error.is_empty() && missing.entries.is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn names_of_folders() {
        assert_eq!(folder_name("/home/u/Music/"), "Music");
        assert_eq!(folder_name("~/Música"), "Música");
        assert_eq!(folder_name("/"), "/");
    }
}
