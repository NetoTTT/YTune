// Keys, mouse, palette commands -> state changes and effects.
use super::*;
use crate::input::commands::{self, Command, PlayTarget, Rel};
use crate::input::keymap::{Key, Lookup};
use crate::input::Edit;
use crate::model::SEARCH_FILTERS;
use ratatui::crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEventKind};

fn inside(r: &Rect, x: u16, y: u16) -> bool {
    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

/// Screen lines per mouse wheel step (a row of cards is about 10).
pub const WHEEL_LINES: isize = 3;

impl State {
    /// A click on the Now Playing title: "Title - Artist" to the clipboard (OSC 52) and a toast.
    pub fn copy_title(&mut self) -> Vec<Effect> {
        let Some(x) = self.queue.current() else { return vec![] };
        let title = crate::model::clean_text(x["title"].as_str().unwrap_or("")).trim().to_string();
        if title.is_empty() || self.now.ad {
            return vec![];
        }
        let artist = crate::model::song_sub(x);
        let text = if artist.trim().is_empty() { title.clone() } else { format!("{title} - {}", artist.trim()) };
        self.toast(ytune_core::i18n::trf("Copiado: {}", &[title.as_str()]));
        vec![Effect::Clipboard(text)]
    }

    /// `y`: the playing song's YouTube Music link to the clipboard (OSC 52). A local song has one
    /// only when its tags name its YouTube video.
    pub fn copy_link(&mut self) -> Vec<Effect> {
        if self.now.ad {
            return vec![];
        }
        let Some(v) = self.queue.current().and_then(ytune_core::item::link_video_id) else {
            self.toast(ytune_core::i18n::tr("Esta música não tem link"));
            return vec![];
        };
        self.toast(ytune_core::i18n::tr("Link copiado"));
        vec![Effect::Clipboard(format!("https://music.youtube.com/watch?v={v}"))]
    }

    /// The list shown in the center panel (a page on the back stack, else the screen's list).
    pub fn current_list(&self) -> Option<&ListView> {
        if let Some(p) = self.pages.last() {
            return Some(&p.list);
        }
        Some(match self.screen {
            Screen::Home => &self.home,
            Screen::Search => &self.search.list,
            Screen::Library => &self.library.list,
            Screen::Settings | Screen::Together => return None,
        })
    }

    pub fn current_list_mut(&mut self) -> Option<&mut ListView> {
        if let Some(p) = self.pages.last_mut() {
            return Some(&mut p.list);
        }
        Some(match self.screen {
            Screen::Home => &mut self.home,
            Screen::Search => &mut self.search.list,
            Screen::Library => &mut self.library.list,
            Screen::Settings | Screen::Together => return None,
        })
    }

    /// The nav panel's screens ("Ouvir junto" only with the background service).
    pub fn screens(&self) -> &'static [Screen] {
        if self.remote { &SCREENS_REMOTE } else { &SCREENS }
    }

    /// Selected item of the focused panel.
    pub fn selection(&self) -> Option<Value> {
        match self.focus {
            Focus::Queue => self.queue.items.get(self.qsel).cloned(),
            Focus::Lyrics | Focus::Now => self.queue.current().cloned(),
            Focus::Nav => self.nav_sel.checked_sub(self.screens().len()).and_then(|i| self.nav_playlists.get(i)).cloned(),
            Focus::Main => self.current_list().and_then(|l| l.selected().cloned()),
        }
    }

    pub fn nav_len(&self) -> usize {
        self.screens().len() + self.nav_playlists.len()
    }

    pub fn go_screen(&mut self, s: Screen) -> Vec<Effect> {
        if ytune_core::diag::on() && s != self.screen {
            crate::diag::screen(self, s);
        }
        self.view = View::Browse;
        self.pages.clear();
        self.screen = s;
        self.nav_sel = s as usize;
        match s {
            Screen::Library => self.load_library(),
            Screen::Search => {
                if self.search.list.rows.is_empty() {
                    self.search.editing = true;
                }
                vec![]
            }
            Screen::Settings => self.ext_open(),
            Screen::Home | Screen::Together => vec![],
        }
    }

    /// Moves the keyboard focus (the search field stops editing when Main loses it).
    pub fn set_focus(&mut self, f: Focus) -> Vec<Effect> {
        if f != Focus::Main {
            self.search.editing = false;
            self.library.filtering = false;
            self.search.suggestions.clear();
        }
        self.focus = f;
        if matches!(f, Focus::Queue | Focus::Lyrics) {
            self.now_tab = f;
        }
        match f {
            Focus::Queue if self.qsel >= self.queue.items.len() => self.qsel = self.queue.idx.unwrap_or(0),
            Focus::Lyrics => return self.load_lyrics(),
            _ => {}
        }
        vec![]
    }

    /// Enter in the nav panel: a screen, or one of the user's playlists in the center panel.
    fn nav_open(&mut self) -> Vec<Effect> {
        let screens = self.screens();
        if self.nav_sel < screens.len() {
            let mut fx = self.go_screen(screens[self.nav_sel]);
            fx.extend(self.set_focus(Focus::Main));
            return fx;
        }
        let Some(p) = self.nav_playlists.get(self.nav_sel - screens.len()).cloned() else { return vec![] };
        self.pages.clear();
        let sel = self.nav_sel;
        let mut fx = self.open_page(p);
        self.nav_sel = sel;
        fx.extend(self.set_focus(Focus::Main));
        fx
    }

    pub fn on_paste(&mut self, s: &str) -> Vec<Effect> {
        if let Overlay::Palette(inp, _) = &mut self.overlay {
            inp.insert(s);
            return vec![];
        }
        if let Overlay::Save(d) = &mut self.overlay {
            if let Some(f) = &mut d.form {
                f.title.insert(s);
            } else if d.typing {
                d.query.insert(s);
                d.sel = 0;
                d.list_off.set(0);
            }
            return vec![];
        }
        if self.lib_filter_on() && self.library.filtering {
            self.library.filter.insert(s);
            self.lib_refilter();
            return vec![];
        }
        if self.screen == Screen::Search && self.search.editing {
            self.search.input.insert(s);
            self.search.sugg_due = Some(Instant::now());
        }
        vec![]
    }

    pub fn on_key(&mut self, k: KeyEvent) -> Vec<Effect> {
        if self.setup.is_some() {
            return self.setup_key(k);
        }
        // the volume percentage field takes every key while it is being typed
        if self.vol_edit.is_some() {
            return self.vol_edit_key(&k);
        }
        // overlays and text fields take keys first
        match &mut self.overlay {
            Overlay::Palette(inp, sel) => {
                let matches = commands::matches(&inp.text);
                match k.code {
                    KeyCode::Up => *sel = sel.saturating_sub(1),
                    KeyCode::Down => *sel = (*sel + 1).min(matches.len().saturating_sub(1)),
                    KeyCode::Tab => {
                        if let Some(m) = matches.get(*sel) {
                            let rest = inp.text.split_once(char::is_whitespace).map(|x| x.1.to_string()).unwrap_or_default();
                            let line = format!("{} {}", m.0, rest);
                            inp.set(line.trim_end());
                            if rest.is_empty() && !m.1.is_empty() {
                                inp.insert(" ");
                            }
                        }
                    }
                    _ => match inp.key(&k) {
                        Edit::Submit => {
                            let mut line = inp.text.trim().to_string();
                            // a bare partial name runs the selected match
                            if !line.contains(' ') {
                                if let Some(m) = matches.get(*sel) {
                                    if m.1.is_empty() || m.1.starts_with('[') {
                                        line = m.0.to_string();
                                    }
                                }
                            }
                            self.overlay = Overlay::None;
                            return self.run_command_line(&line);
                        }
                        Edit::Cancel => self.overlay = Overlay::None,
                        Edit::Changed => *sel = 0,
                        _ => {}
                    },
                }
                return vec![];
            }
            Overlay::Help(scroll) => {
                match k.code {
                    KeyCode::Char('j') | KeyCode::Down => *scroll += 1,
                    KeyCode::Char('k') | KeyCode::Up => *scroll = scroll.saturating_sub(1),
                    KeyCode::PageDown => *scroll += 10,
                    KeyCode::PageUp => *scroll = scroll.saturating_sub(10),
                    _ => self.overlay = Overlay::None,
                }
                return vec![];
            }
            Overlay::ConfirmQuit => {
                self.overlay = Overlay::None;
                if matches!(k.code, KeyCode::Char('y') | KeyCode::Char('q') | KeyCode::Enter) {
                    self.quit = true;
                }
                return vec![];
            }
            Overlay::ConfirmLogout => {
                self.overlay = Overlay::None;
                if matches!(k.code, KeyCode::Char('y') | KeyCode::Enter) {
                    return self.logout();
                }
                return vec![];
            }
            Overlay::ExtConfirm(_) => {
                let Overlay::ExtConfirm(ask) = std::mem::replace(&mut self.overlay, Overlay::None) else { return vec![] };
                if matches!(k.code, KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter) {
                    return self.ext_confirmed(ask);
                }
                return vec![];
            }
            Overlay::Pick(_) => {
                let Overlay::Pick(p) = std::mem::replace(&mut self.overlay, Overlay::None) else { return vec![] };
                let how = match k.code {
                    KeyCode::Enter => Some("now"),
                    KeyCode::Char(c) => p.choices().into_iter().find(|ch| ch.0 == c).map(|ch| ch.1),
                    _ => None,
                };
                return match how {
                    Some(how) => self.pick_answer(&p, how),
                    // any other key (Esc) cancels
                    None => vec![],
                };
            }
            Overlay::Save(_) => return self.save_key(k),
            Overlay::News(_) => return self.news_key(k),
            Overlay::Folders(_) => return self.folders_key(k),
            Overlay::ConfirmRemoveFolder(i) => {
                let i = *i;
                self.overlay = Overlay::None;
                if matches!(k.code, KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter) {
                    return self.remove_folder(i);
                }
                return vec![];
            }
            Overlay::None => {}
        }
        if self.screen == Screen::Search && self.search.editing && self.pages.is_empty() && self.focus == Focus::Main {
            return self.search_key(k);
        }
        if let Some(fx) = self.local_raw_key(&k) {
            return fx;
        }
        if let Some(fx) = self.lib_filter_key(&k) {
            return fx;
        }
        if self.on_together_screen() && k.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            if let Some(fx) = self.together_raw_key(k.code) {
                return fx;
            }
        }
        match self.keymap.feed(Key::from_event(&k)) {
            Lookup::Action(a) => self.action(a),
            Lookup::Pending => vec![],
            Lookup::None => {
                self.dirty = false;
                vec![]
            }
        }
    }

    /// The Library > Playlists / Local search field applies (that tab on screen, nothing on top of it).
    pub fn lib_filter_on(&self) -> bool {
        self.screen == Screen::Library && self.pages.is_empty() && self.focus == Focus::Main && (self.on_local_tab() || (self.library.tab == 0 && self.logged))
    }

    /// Library > Playlists search: Ctrl+F opens it, typing filters the grid live, Enter opens the
    /// first match, Esc clears it, ↓ goes back to the grid. None: the key is not the field's.
    fn lib_filter_key(&mut self, k: &KeyEvent) -> Option<Vec<Effect>> {
        if !self.lib_filter_on() {
            return None;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let lib = &mut self.library;
        if !lib.filtering {
            return match k.code {
                KeyCode::Char('f') if ctrl => {
                    lib.filtering = true;
                    Some(vec![])
                }
                KeyCode::Esc if !lib.filter.text.is_empty() => {
                    lib.filter.set("");
                    self.lib_refilter();
                    Some(vec![])
                }
                _ => None,
            };
        }
        match k.code {
            KeyCode::Down | KeyCode::Up | KeyCode::Tab | KeyCode::BackTab => lib.filtering = false,
            KeyCode::Enter => {
                lib.filtering = false;
                if lib.list.selected().is_some() {
                    lib.list.sel = lib.list.rows.iter().position(|r| matches!(r, crate::model::Row::Item { .. })).unwrap_or(0);
                    return Some(self.play_or_open());
                }
            }
            KeyCode::Esc => {
                lib.filtering = false;
                lib.filter.set("");
                self.lib_refilter();
            }
            _ => {
                if let Edit::Changed = lib.filter.key(k) {
                    self.lib_refilter();
                }
            }
        }
        Some(vec![])
    }

    fn search_key(&mut self, k: KeyEvent) -> Vec<Effect> {
        let s = &mut self.search;
        match k.code {
            KeyCode::Down if !s.suggestions.is_empty() => {
                s.sugg_sel = Some(s.sugg_sel.map(|i| (i + 1).min(s.suggestions.len() - 1)).unwrap_or(0));
                return vec![];
            }
            KeyCode::Up if s.sugg_sel.is_some() => {
                s.sugg_sel = s.sugg_sel.and_then(|i| i.checked_sub(1));
                return vec![];
            }
            KeyCode::Down => {
                if !s.list.is_empty() {
                    s.editing = false;
                }
                return vec![];
            }
            KeyCode::Tab | KeyCode::BackTab => {
                let n = SEARCH_FILTERS.len();
                s.filter = if k.code == KeyCode::Tab { (s.filter + 1) % n } else { (s.filter + n - 1) % n };
                if s.query.is_empty() {
                    return vec![];
                }
                return self.do_search();
            }
            _ => {}
        }
        match s.input.key(&k) {
            Edit::Submit => {
                if let Some(i) = s.sugg_sel {
                    let t = s.suggestions[i].clone();
                    s.input.set(&t);
                }
                self.do_search()
            }
            Edit::Cancel => {
                s.editing = false;
                s.suggestions.clear();
                s.sugg_due = None;
                vec![]
            }
            Edit::Changed => {
                s.sugg_sel = None;
                if s.input.text.trim().is_empty() {
                    s.suggestions.clear();
                    s.sugg_due = None;
                } else {
                    s.sugg_due = Some(Instant::now());
                }
                vec![]
            }
            _ => vec![],
        }
    }

    fn list_height(&self) -> usize {
        (self.height as usize).saturating_sub(8).max(1)
    }

    pub fn action(&mut self, a: Action) -> Vec<Effect> {
        // a key takes the queue view back from the wheel
        self.queue_free.set(false);
        if self.focus == Focus::Main && self.screen == Screen::Settings && self.pages.is_empty() && self.view == View::Browse {
            if let Some(fx) = self.settings_key(&a) {
                return fx;
            }
        }
        if self.on_together_screen() {
            if let Some(fx) = self.together_action(&a) {
                return fx;
            }
        }
        let half = (self.list_height() / 2).max(1) as isize;
        let page = self.list_height() as isize;
        match a {
            Action::Up => self.move_sel(-1),
            Action::Down => self.move_sel(1),
            Action::Left | Action::Right => {
                let d = if a == Action::Left { -1 } else { 1 };
                if self.focus == Focus::Main && self.current_list_mut().map(|l| l.move_in_carousel(d)).unwrap_or(false) {
                    return vec![];
                }
                self.action(if d < 0 { Action::Back } else { Action::Open })
            }
            Action::HalfDown => self.move_sel(half),
            Action::HalfUp => self.move_sel(-half),
            Action::PageDown => self.move_sel(page),
            Action::PageUp => self.move_sel(-page),
            Action::Top | Action::Bottom if self.focus != Focus::Main => {
                self.move_sel(if a == Action::Top { -100_000 } else { 100_000 })
            }
            Action::Top | Action::Bottom => {
                if let Some(l) = self.current_list_mut() {
                    if a == Action::Top { l.top() } else { l.bottom() }
                }
                vec![]
            }
            Action::Back if self.view == View::Now => {
                self.close_now();
                vec![]
            }
            Action::Back => match self.focus {
                Focus::Main => {
                    if self.pages.pop().is_none() && self.screen == Screen::Search && !self.search.editing {
                        self.search.editing = true;
                    }
                    if self.pages.is_empty() {
                        self.nav_sel = self.screen as usize;
                    }
                    vec![]
                }
                Focus::Nav => vec![],
                _ => self.set_focus(Focus::Main),
            },
            Action::Open => match self.focus {
                Focus::Nav => self.nav_open(),
                Focus::Main => self.play_or_open(),
                Focus::Queue => self.play_index(self.qsel),
                Focus::Lyrics => match self.lyrics.sel.filter(|_| self.lyrics.synced) {
                    Some(i) => self.lyric_seek(i),
                    None => {
                        self.lyrics.manual = false;
                        vec![]
                    }
                },
                Focus::Now if self.view == View::Browse => self.open_now(None),
                Focus::Now => self.toggle(),
            },
            Action::Browse => {
                if self.view == View::Now {
                    self.close_now();
                }
                vec![]
            }
            Action::NowView => {
                if self.view == View::Now {
                    self.close_now();
                    return vec![];
                }
                self.open_now(None)
            }
            // keymap screens: home, search, library, then the Now Playing panels
            Action::Screen(i) if i < 3 => {
                let mut fx = self.go_screen(SCREENS[i]);
                fx.extend(self.set_focus(Focus::Main));
                fx
            }
            Action::Screen(i) => {
                let f = [Focus::Queue, Focus::Lyrics, Focus::Now][(i - 3).min(2)];
                self.open_now(if f == Focus::Now { None } else { Some(f) })
            }
            Action::FocusNext | Action::FocusPrev => {
                let before = self.focus;
                self.cycle_focus(if a == Action::FocusNext { 1 } else { -1 });
                let f = self.focus;
                self.focus = before;
                self.set_focus(f)
            }
            // Fila <-> Letra in the Now Playing view (opens it on Letra while browsing)
            Action::ToggleLyrics => {
                let t = if self.view == View::Now && self.now_tab == Focus::Lyrics { Focus::Queue } else { Focus::Lyrics };
                self.open_now(Some(t))
            }
            Action::FilterNext | Action::FilterPrev => {
                if self.pages.is_empty() && self.screen == Screen::Library {
                    let n = self.lib_tabs().len();
                    return self.go_lib_tab(if a == Action::FilterNext { (self.library.tab + 1) % n } else { (self.library.tab + n - 1) % n });
                }
                let n = SEARCH_FILTERS.len();
                self.search.filter = if a == Action::FilterNext { (self.search.filter + 1) % n } else { (self.search.filter + n - 1) % n };
                if self.screen != Screen::Search || !self.pages.is_empty() {
                    self.pages.clear();
                    self.screen = Screen::Search;
                    self.nav_sel = Screen::Search as usize;
                }
                self.focus = Focus::Main;
                if self.search.query.is_empty() {
                    self.search.editing = true;
                    return vec![];
                }
                self.do_search()
            }
            Action::Search => {
                self.view = View::Browse;
                self.pages.clear();
                self.screen = Screen::Search;
                self.nav_sel = Screen::Search as usize;
                self.focus = Focus::Main;
                self.search.editing = true;
                vec![]
            }
            Action::Palette => {
                self.overlay = Overlay::Palette(TextInput::default(), 0);
                vec![]
            }
            Action::Help => {
                self.overlay = Overlay::Help(0);
                vec![]
            }
            Action::Toggle => self.toggle(),
            Action::Next => self.go(1, false),
            Action::Prev => self.prev(),
            Action::SeekFwd => {
                let t = self.now.pos() + 5.0;
                self.seek_to(t)
            }
            Action::SeekBack => {
                let t = self.now.pos() - 5.0;
                self.seek_to(t)
            }
            Action::VolUp => self.set_volume(self.now.volume as i32 + 5),
            Action::VolDown => self.set_volume(self.now.volume as i32 - 5),
            Action::VolEdit => {
                if self.hits.borrow().vol_pct.is_some() {
                    self.vol_edit = Some((self.now.volume.to_string(), true));
                } else {
                    // no volume on screen: the palette with "vol " typed
                    let mut inp = TextInput::default();
                    inp.set("vol ");
                    self.overlay = Overlay::Palette(inp, 0);
                }
                vec![]
            }
            Action::Mute => self.mute(),
            Action::Shuffle => self.shuffle(),
            Action::Repeat => self.repeat(None),
            Action::Like => {
                let act = if self.now.rating == "like" { "removelike" } else { "like" };
                self.rate(act)
            }
            Action::Dislike => self.rate("dislike"),
            Action::Radio => match self.selection() {
                Some(x) if ytune_core::item::is_local(&x) => self.youtube_only(),
                Some(x) if x["kind"] == "song" => self.start_radio(x),
                Some(x) if x["kind"] != "action" => self.play_list(x),
                _ => vec![],
            },
            Action::Enqueue | Action::PlayNext => {
                let Some(x) = self.selection().filter(|x| x["kind"] == "song") else {
                    self.toast(ytune_core::i18n::tr("Selecione uma música"));
                    return vec![];
                };
                self.enqueue(x, a == Action::PlayNext)
            }
            Action::Remove => {
                if self.focus == Focus::Queue {
                    return self.queue_remove(self.qsel);
                }
                vec![]
            }
            Action::MoveDown | Action::MoveUp => {
                if self.focus == Focus::Queue {
                    let to = if a == Action::MoveDown { self.qsel + 1 } else { self.qsel.wrapping_sub(1) };
                    return self.queue_move(self.qsel, to);
                }
                vec![]
            }
            // `S` on the queue panel saves the queue (an ad playing still gets its Skip)
            Action::SkipAd if self.focus == Focus::Queue && !self.now.ad => self.open_save(),
            Action::SkipAd => self.skip_ad(),
            Action::SaveQueue => self.open_save(),
            Action::CopyLink => self.copy_link(),
            Action::SendToRoom => self.send_to_room(None),
            Action::ToggleSidebar => {
                self.cfg.sidebar = !self.cfg.sidebar;
                vec![self.save_cfg()]
            }
            Action::Redraw => vec![Effect::Clear],
            Action::Quit => {
                // client mode: the service keeps playing after the terminal closes
                if self.now.playing && !self.remote {
                    self.overlay = Overlay::ConfirmQuit;
                } else {
                    self.quit = true;
                }
                vec![]
            }
            Action::Command(c) => self.run_command_line(&c),
        }
    }

    fn move_sel(&mut self, d: isize) -> Vec<Effect> {
        self.move_in(self.focus, d)
    }

    /// Moves the cursor of panel `f` (keys move the focused one, the wheel the one under the mouse).
    fn move_in(&mut self, f: Focus, d: isize) -> Vec<Effect> {
        match f {
            Focus::Nav => {
                let n = self.nav_len() as isize;
                self.nav_sel = (self.nav_sel as isize + d).clamp(0, n - 1) as usize;
                return vec![];
            }
            Focus::Queue => {
                let n = self.queue.items.len();
                if n > 0 {
                    self.qsel = (self.qsel as isize + d).clamp(0, n as isize - 1) as usize;
                }
                return vec![];
            }
            Focus::Lyrics if self.lyrics.synced && !self.lyrics.lines.is_empty() => {
                // synced: ↑/↓ pick a line (from the one being sung), Enter seeks there
                let n = self.lyrics.lines.len() as isize;
                let base = self.lyrics.sel.or(self.lyric_line()).map(|s| s as isize).unwrap_or(-1);
                self.lyrics.sel = Some((base + d).clamp(0, n - 1) as usize);
                self.lyrics.manual = true;
                return vec![];
            }
            Focus::Lyrics => {
                let s = (self.lyrics.scroll.get() as isize + d).max(0) as usize;
                self.lyrics.scroll.set(s.min(self.lyrics.lines.len()));
                self.lyrics.manual = true;
                return vec![];
            }
            // up/down in Tocando: volume
            Focus::Now => return self.set_volume(self.now.volume as i32 - d.signum() as i32 * 5),
            Focus::Main => {}
        }
        if self.pages.is_empty() && self.screen == Screen::Search && d < 0 && self.search.list.sel <= 1 && self.search.list.rows.len() <= 1 {
            self.search.editing = true;
            return vec![];
        }
        if let Some(l) = self.current_list_mut() {
            let before = l.sel;
            l.move_by(d);
            if d < 0 && l.sel == before && self.pages.is_empty() && self.screen == Screen::Search {
                self.search.editing = true;
            }
        }
        vec![]
    }

    /// Enter in the center panel: plays or opens the selection; starting playback switches to the
    /// Now Playing view.
    /// "Ver todos": the search's filter for that section, or the whole section as its own page.
    pub fn open_more(&mut self, x: &Value) -> Vec<Effect> {
        if let Some(f) = x["filter"].as_u64() {
            self.search.filter = f as usize;
            return self.do_search();
        }
        let sec = x["section"].clone();
        let seq = self.next_seq();
        let mut list = ListView::default();
        list.set(vec![sec.clone()]);
        let title = sec["title"].clone();
        self.pages.push(PageView { seq, x: json!({ "kind": "section", "title": title }), header: json!({ "title": title }), list, tracks: Some(0), auto: None, retry_at: None, retried: false });
        vec![]
    }

    pub fn play_or_open(&mut self) -> Vec<Effect> {
        let (want, gen) = (self.now.want.clone(), self.queue.gen);
        let fx = self.activate_selection(false);
        if self.now.want != want || self.queue.gen != gen {
            self.view_wait = true;
            fx.into_iter().chain(self.open_now(None)).collect()
        } else {
            fx
        }
    }

    /// Enter / double click: songs play (a page's track list as a list, else as a radio), other items
    /// open their page; `play` plays albums/playlists without opening them.
    pub fn activate_selection(&mut self, play: bool) -> Vec<Effect> {
        let Some(x) = self.selection() else { return vec![] };
        if x["kind"] == "more" {
            return self.open_more(&x);
        }
        if x["kind"] == "action" {
            let act = x["action"].as_str().unwrap_or("").to_string();
            if let Some(a) = act.strip_prefix("top_") {
                return self.top_action(a, x["target"].clone());
            }
            return self.page_action(&act);
        }
        if ytune_core::item::is_local(&x) {
            // the list as shown (searched or whole) becomes the queue
            let at = self.current_list().and_then(|l| Some((l.shelf_items(l.selected_pos()?.0), l.selected_pos()?.1)));
            return match at.filter(|(songs, i)| songs.get(*i) == Some(&x)) {
                Some((songs, i)) => self.play_local(songs, i),
                None => self.play_local(vec![x], 0),
            };
        }
        if x["kind"] == "song" {
            let from_list = if let Some(p) = self.pages.last() {
                p.list.selected_pos().map(|(si, _)| Some(si) == p.tracks).unwrap_or(false)
            } else {
                self.screen == Screen::Library && self.library.tab == 1
            };
            if from_list {
                let l = self.current_list().unwrap();
                let (si, ii) = l.selected_pos().unwrap();
                let songs = l.shelf_items(si);
                return self.play_tracks(songs, ii, false);
            }
            return self.start_radio(x);
        }
        if x["browseId"].is_string() && !play {
            return self.open_page(x);
        }
        self.play_list(x)
    }

    /// The search's top result buttons: play it, open it, or (artists) open the page and press its
    /// Rádio / Aleatório once it loads.
    fn top_action(&mut self, act: &str, t: Value) -> Vec<Effect> {
        match act {
            "play" if t["kind"] == "song" => self.start_radio(t),
            "play" => self.play_list(t),
            "open" => self.open_page(t),
            "radio" | "shuffle" => {
                let fx = self.open_page(t);
                if let Some(p) = self.pages.last_mut() {
                    p.auto = Some(act.to_string());
                }
                fx
            }
            _ => vec![],
        }
    }

    pub fn page_action_pub(&mut self, act: &str) -> Vec<Effect> {
        self.page_action(act)
    }

    /// Play / Shuffle / Mix rows of a page.
    fn page_action(&mut self, act: &str) -> Vec<Effect> {
        let Some(p) = self.pages.last() else { return vec![] };
        let h = p.header.clone();
        let artist = p.x["kind"] == "artist";
        let vl = p.x["browseId"].as_str().and_then(|b| b.strip_prefix("VL")).filter(|b| !b.is_empty()).map(String::from);
        let list = |id: &Value| json!({ "playlistId": id, "title": h["title"], "thumb": h["thumb"] });
        if act == "radio" {
            return if h["radioId"].is_string() { self.play_list(list(&h["radioId"])) } else { vec![] };
        }
        if artist && act == "shuffle" && h["shuffleId"].is_string() {
            return self.play_list(list(&h["shuffleId"]));
        }
        let songs: Vec<Value> = match p.tracks {
            Some(t) => p.list.shelf_items(t),
            None => vec![],
        };
        if songs.iter().any(|x| x["kind"] == "song") {
            self.play_tracks(songs, 0, act == "shuffle")
        } else if h["playlistId"].is_string() {
            self.play_list(list(&h["playlistId"]))
        } else if let Some(pl) = vl {
            // auto playlists ("Gostei", mixes) may come without a play button: their browse id
            // is the playlist id behind a "VL"
            self.play_list(list(&json!(pl)))
        } else {
            self.toast(ytune_core::i18n::tr("Nada para tocar"));
            vec![]
        }
    }

    pub fn run_command_line(&mut self, line: &str) -> Vec<Effect> {
        match commands::parse(line) {
            Ok(c) => self.run_command(c),
            Err(e) => {
                self.toast(e);
                vec![]
            }
        }
    }

    pub fn run_command(&mut self, c: Command) -> Vec<Effect> {
        match c {
            Command::Play(PlayTarget::Video(id)) => self.start_radio(bare_song(&id)),
            Command::Play(PlayTarget::Playlist(pl)) => self.play_list(json!({ "playlistId": pl, "title": pl })),
            Command::Play(PlayTarget::Query(q)) => self.play_query(q),
            Command::Search(f, q) => {
                self.pages.clear();
                self.screen = Screen::Search;
                self.search.filter = f;
                self.search.input.set(&q);
                self.do_search()
            }
            Command::Radio(None) => self.action(Action::Radio),
            Command::Radio(Some(id)) => self.start_radio(bare_song(&id)),
            Command::Like => self.rate("like"),
            Command::Unlike => self.rate("removelike"),
            Command::Dislike => self.rate("dislike"),
            Command::Vol(Rel::Abs(v)) => self.set_volume(v as i32),
            Command::Vol(Rel::Rel(v)) => self.set_volume(self.now.volume as i32 + v as i32),
            Command::Seek(Rel::Abs(t)) => self.seek_to(t),
            Command::Seek(Rel::Rel(d)) => {
                let t = self.now.pos() + d;
                self.seek_to(t)
            }
            Command::Next => self.go(1, false),
            Command::Prev => self.prev(),
            Command::Pause => {
                if self.now.playing {
                    self.toggle()
                } else {
                    vec![]
                }
            }
            Command::Resume => {
                if !self.now.playing {
                    self.toggle()
                } else {
                    vec![]
                }
            }
            Command::Shuffle => self.shuffle(),
            Command::Repeat(r) => self.repeat(r),
            Command::QueueClear => self.queue_clear(),
            Command::Theme(t) => {
                match t.as_str() {
                    "cover" | "fixed" => self.cfg.theme = t,
                    // Dark and Light are gone: the cover theme (its fallback is the dark palette)
                    "dark" | "light" => self.cfg.theme = "cover".into(),
                    "mono" => {
                        self.cfg.theme = "fixed".into();
                        self.cfg.preset = t;
                    }
                    "terminal" => self.cfg.background = "terminal".into(),
                    o => {
                        self.toast(format!("theme: unknown '{o}'"));
                        return vec![];
                    }
                }
                self.apply_theme();
                vec![self.save_cfg()]
            }
            Command::Lang(code) => {
                if code != "auto" && !ytune_core::i18n::LANGS.contains(&code.as_str()) {
                    self.toast(format!("lang: one of auto, {}", ytune_core::i18n::LANGS.join(", ")));
                    return vec![];
                }
                ytune_core::i18n::set(ytune_core::i18n::resolve_terminal(&code));
                self.cfg.language = code;
                self.home.loading = true;
                vec![self.save_cfg(), Effect::Fetch(Req::Home)]
            }
            Command::Settings => {
                self.focus = Focus::Main;
                self.go_screen(Screen::Settings)
            }
            Command::Update => {
                // the terminal is given back first (sudo may ask for a password), see self_update
                crate::self_update::request();
                self.quit = true;
                vec![]
            }
            Command::Login => self.login(),
            Command::Logout => {
                if self.player != PlayerState::Ready {
                    self.toast(ytune_core::i18n::tr("Sair precisa do player"));
                    return vec![];
                }
                self.overlay = Overlay::ConfirmLogout;
                vec![]
            }
            Command::Skip => self.skip_ad(),
            Command::Save => self.open_save(),
            Command::News => self.open_news(),
            Command::Covers(m) => {
                self.cfg.covers = m;
                vec![self.save_cfg()]
            }
            Command::Reload => self.reload(),
            Command::LbToken(t) => self.lb_token(t),
            Command::Together(a) => self.together(a),
            Command::Send(id) => self.send_to_room(id),
            Command::Icons => {
                self.toast(ytune_core::i18n::tr("Para conferir os ícones em cada perfil, rode fora do app: ytune --check-icons (corrigir: ytune --install-icons --wt-all-profiles)"));
                vec![]
            }
            Command::Help => self.action(Action::Help),
            Command::Quit => self.action(Action::Quit),
        }
    }

    pub fn on_mouse(&mut self, m: MouseEvent) -> Vec<Effect> {
        let (x, y) = (m.column, m.row);
        let hits = self.hits.borrow().clone();
        match m.kind {
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp | MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight => {
                // terminals send a burst of wheel events per notch: one step per frame
                if self.wheel_used {
                    self.dirty = false;
                    return vec![];
                }
                self.wheel_used = true;
                let down = matches!(m.kind, MouseEventKind::ScrollDown | MouseEventKind::ScrollRight);
                let sideways = matches!(m.kind, MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight) || m.modifiers.contains(KeyModifiers::SHIFT);
                let d: isize = if down { WHEEL_LINES } else { -WHEEL_LINES };
                // shift+wheel / horizontal wheel over a row of cards: one card
                if sideways {
                    if let Some((r, off)) = hits.list.filter(|(r, _)| inside(r, x, y)) {
                        if let Some(l) = self.current_list_mut() {
                            l.scroll_carousel_at(off + (y - r.y) as usize, d.signum());
                        }
                    }
                    return vec![];
                }
                if hits.volume.map(|r| inside(&r, x, y)).unwrap_or(false) {
                    return self.set_volume(self.now.volume as i32 - d.signum() as i32 * 5);
                }
                if let Overlay::Help(s) = &mut self.overlay {
                    *s = (*s as isize + d).max(0) as usize;
                    return vec![];
                }
                if matches!(self.overlay, Overlay::Save(_)) {
                    self.save_wheel(&hits.save, x, y, d);
                    return vec![];
                }
                if matches!(self.overlay, Overlay::News(_)) {
                    self.news_wheel(d);
                    return vec![];
                }
                if matches!(self.overlay, Overlay::Folders(_)) {
                    self.folders_wheel(d);
                    return vec![];
                }
                match hits.panels.iter().find(|(r, _)| inside(r, x, y)).map(|(_, f)| *f) {
                    Some(Focus::Main) | None if self.pages.is_empty() && matches!(self.screen, Screen::Settings | Screen::Together) => {
                        // screens without a list: the wheel moves their selection one row per notch
                        let a = if down { Action::Down } else { Action::Up };
                        let fx = if self.screen == Screen::Settings { self.settings_key(&a) } else { self.together_action(&a) };
                        fx.unwrap_or_default()
                    }
                    Some(Focus::Main) | None => {
                        let h = hits.list.map(|(r, _)| r.height as usize).unwrap_or(0);
                        if let Some(l) = self.current_list_mut() {
                            l.scroll_view(d, h);
                        }
                        vec![]
                    }
                    Some(Focus::Queue) => {
                        // the view moves; the cursor only when it would leave it
                        let n = self.queue.items.len();
                        let h = hits.queue.map(|(r, _)| r.height as usize).unwrap_or(0).max(1);
                        let off = (self.qoff.get() as isize + d).clamp(0, n.saturating_sub(h) as isize) as usize;
                        self.qoff.set(off);
                        self.queue_free.set(true);
                        if n > 0 {
                            self.qsel = self.qsel.clamp(off, (off + h).min(n) - 1);
                        }
                        vec![]
                    }
                    Some(Focus::Now) => {
                        self.dirty = false;
                        vec![]
                    }
                    Some(f) => self.move_in(f, d),
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let double = self.last_click.map(|(t, lx, ly)| t.elapsed() < Duration::from_millis(400) && lx == x && ly == y).unwrap_or(false);
                self.last_click = Some((Instant::now(), x, y));
                if matches!(self.overlay, Overlay::Save(_)) {
                    return self.save_click(&hits.save, x, y, double);
                }
                if matches!(self.overlay, Overlay::Folders(_)) {
                    return self.folders_click(&hits.folders, x, y, double);
                }
                if !matches!(self.overlay, Overlay::None) {
                    self.overlay = Overlay::None;
                    return vec![];
                }
                // the search dropdown is drawn over the results (and their buttons): it wins
                if let Some(&(_, i)) = hits.suggestions.iter().find(|(r, _)| inside(r, x, y)) {
                    if let Some(s) = self.search.suggestions.get(i).cloned() {
                        self.search.sugg_sel = Some(i);
                        self.search.input.set(&s);
                        return self.do_search();
                    }
                }
                // typing the volume: a click on its field keeps it, anywhere else cancels
                if self.vol_edit.is_some() {
                    if hits.vol_pct.is_some_and(|r| inside(&r, x, y)) {
                        return vec![];
                    }
                    self.vol_edit = None;
                } else if hits.vol_pct.is_some_and(|r| inside(&r, x, y)) {
                    self.vol_edit = Some((self.now.volume.to_string(), true));
                    return vec![];
                }
                if let Some(r) = hits.progress.filter(|r| inside(r, x, y)) {
                    self.drag = Some("progress");
                    return self.seek_at(&r, x);
                }
                if let Some(r) = hits.volume.filter(|r| inside(r, x, y)) {
                    self.drag = Some("volume");
                    return self.volume_at(&r, x);
                }
                if let Some(&(_, i)) = hits.lyrics.iter().find(|(r, _)| inside(r, x, y)) {
                    return self.lyric_seek(i);
                }
                if let Some((_, a)) = hits.buttons.iter().find(|(r, _)| inside(r, x, y)) {
                    return self.action(a.clone());
                }
                // the Now Playing title: "Title - Artist" to the clipboard
                if hits.now_text.is_some_and(|r| r.y == y && inside(&r, x, y)) {
                    return self.copy_title();
                }
                if let Some((_, h)) = hits.together.iter().find(|(r, _)| inside(r, x, y)) {
                    return self.together_click(*h);
                }
                if let Some((_, row, opt)) = hits.settings.iter().find(|(r, _, _)| inside(r, x, y)) {
                    let (row, opt) = (*row, *opt);
                    self.focus = Focus::Main;
                    return self.settings_set(row, opt);
                }
                if let Some((_, row)) = hits.page_actions.iter().find(|(r, _)| inside(r, x, y)) {
                    let row = *row;
                    self.focus = Focus::Main;
                    if let Some(p) = self.pages.last_mut() {
                        p.list.sel = row;
                    }
                    return self.play_or_open();
                }
                if let Some((_, i)) = hits.nav.iter().find(|(r, _)| inside(r, x, y)) {
                    self.nav_sel = *i;
                    self.focus = Focus::Nav;
                    return self.nav_open();
                }
                if let Some((_, f)) = hits.filters.iter().find(|(r, _)| inside(r, x, y)) {
                    self.search.filter = *f;
                    return if self.search.query.is_empty() { vec![] } else { self.do_search() };
                }
                if let Some((_, t)) = hits.lib_tabs.iter().find(|(r, _)| inside(r, x, y)) {
                    return self.go_lib_tab(*t);
                }
                if let Some((_, h)) = hits.local.iter().find(|(r, _)| inside(r, x, y)) {
                    return self.local_click(*h);
                }
                if hits.lib_filter.map(|r| inside(&r, x, y)).unwrap_or(false) {
                    self.focus = Focus::Main;
                    self.library.filtering = true;
                    return vec![];
                }
                if hits.search_input.map(|r| inside(&r, x, y)).unwrap_or(false) {
                    self.focus = Focus::Main;
                    self.search.editing = true;
                    return vec![];
                }
                if let Some((r, off)) = hits.queue.filter(|(r, _)| inside(r, x, y)) {
                    self.set_focus(Focus::Queue);
                    let row = off + (y - r.y) as usize;
                    if row < self.queue.items.len() {
                        self.qsel = row;
                        if double {
                            return self.play_index(row);
                        }
                    }
                    return vec![];
                }
                if let Some((r, off)) = hits.list.filter(|(r, _)| inside(r, x, y)) {
                    self.focus = Focus::Main;
                    let line = off + (y - r.y) as usize;
                    let hit = self.current_list_mut().map(|l| l.select_at(line, (x - r.x) as usize)).unwrap_or(false);
                    if self.screen == Screen::Search {
                        self.search.editing = false;
                    }
                    self.library.filtering = false;
                    if hit && double {
                        return self.play_or_open();
                    }
                    return vec![];
                }
                if let Some((_, t)) = hits.tabs.iter().find(|(r, _)| inside(r, x, y)) {
                    let t = *t;
                    return self.open_now(Some(t));
                }
                if let Some((_, f)) = hits.panels.iter().find(|(r, _)| inside(r, x, y)) {
                    let f = *f;
                    // the compact strip opens Now Playing
                    if f == Focus::Now && self.view == View::Browse {
                        return self.open_now(None);
                    }
                    return self.set_focus(f);
                }
                vec![]
            }
            MouseEventKind::Drag(MouseButton::Left) => match self.drag {
                Some("volume") => match hits.volume {
                    Some(r) => self.volume_at(&r, x),
                    None => vec![],
                },
                Some("progress") => match hits.progress {
                    Some(r) => self.seek_at(&r, x.clamp(r.x, r.right().saturating_sub(1))),
                    None => vec![],
                },
                _ => {
                    self.dirty = false;
                    vec![]
                }
            },
            MouseEventKind::Up(_) => {
                self.drag = None;
                self.dirty = false;
                vec![]
            }
            _ => {
                self.dirty = false;
                vec![]
            }
        }
    }

    fn seek_at(&mut self, r: &Rect, x: u16) -> Vec<Effect> {
        if self.now.dur <= 0.0 {
            return vec![];
        }
        let f = (x - r.x) as f64 / r.width.max(1) as f64;
        self.seek_to(f * self.now.dur)
    }

    /// A key while the volume percentage is typed: digits (3 at most), Backspace, Enter applies
    /// (0..=100), Esc cancels; every other key is swallowed so no shortcut fires.
    fn vol_edit_key(&mut self, k: &KeyEvent) -> Vec<Effect> {
        let Some((text, fresh)) = self.vol_edit.as_mut() else { return vec![] };
        match k.code {
            KeyCode::Char(c) if c.is_ascii_digit() && !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                if *fresh {
                    text.clear();
                    *fresh = false;
                }
                if text.len() < 3 {
                    text.push(c);
                }
            }
            KeyCode::Backspace => {
                if *fresh {
                    text.clear();
                    *fresh = false;
                }
                text.pop();
            }
            KeyCode::Enter => {
                let v = text.parse::<i32>().ok();
                self.vol_edit = None;
                return match v {
                    Some(v) => self.set_volume(v.clamp(0, 100)),
                    None => vec![],
                };
            }
            KeyCode::Esc => self.vol_edit = None,
            _ => {}
        }
        vec![]
    }

    fn volume_at(&mut self, r: &Rect, x: u16) -> Vec<Effect> {
        let f = (x.saturating_sub(r.x)) as f64 / (r.width.saturating_sub(1)).max(1) as f64;
        self.set_volume((f * 100.0).round() as i32)
    }
}
