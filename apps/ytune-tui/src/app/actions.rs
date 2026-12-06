// Keys, mouse, palette commands -> state changes and effects.
use super::*;
use crate::input::commands::{self, Command, PlayTarget, Rel};
use crate::input::keymap::{Key, Lookup};
use crate::input::Edit;
use crate::model::{LIB_TABS, SEARCH_FILTERS};
use ratatui::crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEventKind};

fn inside(r: &Rect, x: u16, y: u16) -> bool {
    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

/// Screen lines per mouse wheel step (a row of cards is about 10).
pub const WHEEL_LINES: isize = 3;

impl State {
    /// The list shown in the center panel (a page on the back stack, else the screen's list).
    pub fn current_list(&self) -> Option<&ListView> {
        if let Some(p) = self.pages.last() {
            return Some(&p.list);
        }
        Some(match self.screen {
            Screen::Home => &self.home,
            Screen::Search => &self.search.list,
            Screen::Library => &self.library.list,
            Screen::Settings => return None,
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
            Screen::Settings => return None,
        })
    }

    /// Selected item of the focused panel.
    pub fn selection(&self) -> Option<Value> {
        match self.focus {
            Focus::Queue => self.queue.items.get(self.qsel).cloned(),
            Focus::Lyrics | Focus::Now => self.queue.current().cloned(),
            Focus::Nav => self.nav_sel.checked_sub(SCREENS.len()).and_then(|i| self.nav_playlists.get(i)).cloned(),
            Focus::Main => self.current_list().and_then(|l| l.selected().cloned()),
        }
    }

    pub fn nav_len(&self) -> usize {
        SCREENS.len() + self.nav_playlists.len()
    }

    pub fn go_screen(&mut self, s: Screen) -> Vec<Effect> {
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
            Screen::Home | Screen::Settings => vec![],
        }
    }

    /// Moves the keyboard focus (the search field stops editing when Main loses it).
    pub fn set_focus(&mut self, f: Focus) -> Vec<Effect> {
        if f != Focus::Main {
            self.search.editing = false;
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
        if self.nav_sel < SCREENS.len() {
            let mut fx = self.go_screen(SCREENS[self.nav_sel]);
            fx.extend(self.set_focus(Focus::Main));
            return fx;
        }
        let Some(p) = self.nav_playlists.get(self.nav_sel - SCREENS.len()).cloned() else { return vec![] };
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
                    return vec![Effect::Logout];
                }
                return vec![];
            }
            Overlay::None => {}
        }
        if self.screen == Screen::Search && self.search.editing && self.pages.is_empty() && self.focus == Focus::Main {
            return self.search_key(k);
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
                Focus::Lyrics => {
                    self.lyrics.manual = false;
                    vec![]
                }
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
                    let n = LIB_TABS.len();
                    self.library.tab = if a == Action::FilterNext { (self.library.tab + 1) % n } else { (self.library.tab + n - 1) % n };
                    return self.load_library();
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
            Action::Mute => {
                self.now.muted = !self.now.muted;
                vec![Effect::Player(PCmd::Cmd(cmd_str(if self.now.muted { "mute" } else { "unMute" }, "")))]
            }
            Action::Shuffle => {
                self.queue.toggle_shuffle();
                self.toast(format!("{}: {}", ytune_core::i18n::tr("Aleatório"), if self.queue.shuffle { "on" } else { "off" }));
                let mut fx = self.sync_next();
                fx.push(self.save_cfg());
                fx
            }
            Action::Repeat => {
                self.queue.cycle_repeat();
                self.toast(ytune_core::i18n::trf("Repetir: {}", &[&ytune_core::i18n::tr(["não", "todas", "uma"][self.queue.repeat as usize])]));
                let mut fx = self.sync_next();
                fx.push(self.save_cfg());
                fx
            }
            Action::Like => {
                let act = if self.now.rating == "like" { "removelike" } else { "like" };
                self.rate(act)
            }
            Action::Dislike => self.rate("dislike"),
            Action::Radio => match self.selection() {
                Some(x) if x["kind"] == "song" => self.start_radio(x),
                Some(x) if x["kind"] != "action" => self.play_list(x),
                _ => vec![],
            },
            Action::Enqueue | Action::PlayNext => {
                let Some(x) = self.selection().filter(|x| x["kind"] == "song") else {
                    self.toast(ytune_core::i18n::tr("Selecione uma música"));
                    return vec![];
                };
                let title = x["title"].as_str().unwrap_or("").to_string();
                if self.queue.items.is_empty() {
                    return self.start_radio(x);
                }
                if a == Action::Enqueue {
                    if self.queue.push(x) {
                        self.toast(ytune_core::i18n::trf("Adicionada à fila: {}", &[&title]));
                    }
                } else {
                    self.queue.insert_next(x);
                    self.toast(ytune_core::i18n::trf("Toca em seguida: {}", &[&title]));
                }
                self.sync_next()
            }
            Action::Remove => {
                if self.focus == Focus::Queue {
                    if self.queue.remove(self.qsel) {
                        self.qsel = self.qsel.min(self.queue.items.len().saturating_sub(1));
                        let mut fx = self.sync_next();
                        fx.extend(self.maybe_more());
                        return fx;
                    }
                    self.toast(ytune_core::i18n::tr("A música tocando fica na fila"));
                }
                vec![]
            }
            Action::MoveDown | Action::MoveUp => {
                if self.focus == Focus::Queue {
                    let to = if a == Action::MoveDown { self.qsel + 1 } else { self.qsel.wrapping_sub(1) };
                    if self.queue.move_item(self.qsel, to) {
                        self.qsel = to;
                        return self.sync_next();
                    }
                }
                vec![]
            }
            Action::SkipAd => self.skip_ad(),
            Action::ToggleSidebar => {
                self.cfg.sidebar = !self.cfg.sidebar;
                vec![self.save_cfg()]
            }
            Action::Redraw => vec![Effect::Clear],
            Action::Quit => {
                if self.now.playing {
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
        self.pages.push(PageView { seq, x: json!({ "kind": "section", "title": title }), header: json!({ "title": title }), list, tracks: Some(0), auto: None });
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
        } else {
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
            Command::Play(PlayTarget::Query(q)) => {
                self.queue.gen += 1;
                vec![Effect::Fetch(Req::PlayQuery { gen: self.queue.gen, q })]
            }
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
            Command::Shuffle => self.action(Action::Shuffle),
            Command::Repeat(None) => self.action(Action::Repeat),
            Command::Repeat(Some(r)) => {
                self.queue.repeat = r;
                let mut fx = self.sync_next();
                fx.push(self.save_cfg());
                fx
            }
            Command::QueueClear => {
                self.queue.clear();
                self.qsel = 0;
                self.sync_next()
            }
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
                ytune_core::i18n::set(ytune_core::i18n::resolve(&code));
                self.cfg.language = code;
                self.home.loading = true;
                vec![self.save_cfg(), Effect::Fetch(Req::Home)]
            }
            Command::Settings => {
                self.focus = Focus::Main;
                self.go_screen(Screen::Settings)
            }
            Command::Login => {
                if self.player != PlayerState::Ready {
                    self.toast(ytune_core::i18n::tr("Entrar precisa do player"));
                    return vec![];
                }
                vec![Effect::Player(PCmd::Login)]
            }
            Command::Logout => {
                if self.player != PlayerState::Ready {
                    self.toast(ytune_core::i18n::tr("Sair precisa do player"));
                    return vec![];
                }
                self.overlay = Overlay::ConfirmLogout;
                vec![]
            }
            Command::Skip => self.skip_ad(),
            Command::Covers(m) => {
                self.cfg.covers = m;
                vec![self.save_cfg()]
            }
            Command::Reload => {
                if self.now.want.is_empty() {
                    return vec![Effect::Fetch(Req::Home)];
                }
                vec![Effect::Player(PCmd::Reload(self.now.want.clone()))]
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
                match hits.panels.iter().find(|(r, _)| inside(r, x, y)).map(|(_, f)| *f) {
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
                if !matches!(self.overlay, Overlay::None) {
                    self.overlay = Overlay::None;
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
                if let Some((_, a)) = hits.buttons.iter().find(|(r, _)| inside(r, x, y)) {
                    return self.action(a.clone());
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
                    self.library.tab = *t;
                    return self.load_library();
                }
                if let Some((_, i)) = hits.suggestions.iter().find(|(r, _)| inside(r, x, y)) {
                    if let Some(s) = self.search.suggestions.get(*i).cloned() {
                        self.search.input.set(&s);
                        return self.do_search();
                    }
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

    fn volume_at(&mut self, r: &Rect, x: u16) -> Vec<Effect> {
        let f = (x.saturating_sub(r.x)) as f64 / (r.width.saturating_sub(1)).max(1) as f64;
        self.set_volume((f * 100.0).round() as i32)
    }
}
