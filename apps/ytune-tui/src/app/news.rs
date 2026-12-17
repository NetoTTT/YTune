// "O que há de novo": release announcements from the project site (ytune_core::news, docs/news.md),
// as a centred overlay. Opens once after an update (never on a fresh install), from Configurações ›
// Novidades and with `:news`. Every entry in one timeline, newest first: ↑/↓ scroll, Esc closes.
// Pictures: through the terminal's graphics protocol when it has one (Sixel / Kitty, like the covers;
// nothing is drawn over this overlay), else in half blocks. GIFs animate, at most ~7 frames a second
// with a protocol (each frame is sent again). "[imagem: alt]" stands in while one downloads.
use super::*;
use ratatui::crossterm::event::KeyCode;
use std::cell::Cell;
use ytune_core::news::{self, Edition, Entry};

#[derive(Debug, Default)]
pub struct NewsView {
    /// newest first; empty = nothing to show (offline and no cache)
    pub entries: Vec<Entry>,
    pub scroll: usize,
    /// the most the text can scroll (kept by the drawing)
    pub max_scroll: Cell<usize>,
}

/// The widest a news picture is decoded (pixels).
pub const PIC_PX: u32 = 600;

/// A downloaded news picture, and each frame as a square (padded top and bottom) for the graphics
/// protocol, whose encoder takes square covers and crops them back to the picture's shape.
#[derive(Clone)]
pub struct NewsPic {
    pub pic: std::sync::Arc<news::Picture>,
    pub squares: Vec<std::sync::Arc<ytune_core::covers::Picture>>,
}

impl std::fmt::Debug for NewsPic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NewsPic({}x{}, {} frames)", self.pic.width, self.pic.height, self.pic.frames.len())
    }
}

impl NewsPic {
    pub fn new(pic: news::Picture) -> NewsPic {
        let (w, h) = (pic.width as usize, pic.height as usize);
        let side = w.max(h);
        let (ox, oy) = ((side - w) / 2, (side - h) / 2);
        let squares = pic
            .frames
            .iter()
            .map(|(rgba, _)| {
                let pad = rgba.get(0..4).map(|p| [p[0], p[1], p[2], 255]).unwrap_or([0, 0, 0, 255]);
                let mut sq = pad.repeat(side * side);
                for y in 0..h {
                    let (s, d) = (y * w * 4, ((y + oy) * side + ox) * 4);
                    if let Some(row) = rgba.get(s..s + w * 4) {
                        sq[d..d + w * 4].copy_from_slice(row);
                    }
                }
                std::sync::Arc::new(ytune_core::covers::Picture { rgba: sq, side: side as u32 })
            })
            .collect();
        NewsPic { pic: std::sync::Arc::new(pic), squares }
    }
}

/// This build's version (a fixed one in tests, so snapshots do not move with releases).
pub fn version() -> &'static str {
    if cfg!(test) {
        "0.2.6"
    } else {
        env!("CARGO_PKG_VERSION")
    }
}

/// The entries of a document for the TUI and this version, in the current language.
pub fn entries_of(doc: &str) -> Vec<Entry> {
    news::parse(doc, Edition::Tui, version(), ytune_core::i18n::lang()).unwrap_or_default()
}

impl State {
    /// Startup: records this version in tui.toml and remembers whether to open the overlay once the
    /// news arrives (an update since the last run; never on a fresh install). No version recorded
    /// but a tui.toml from before this run: an update from a version without news, opens once.
    pub fn news_start(&mut self) -> Vec<Effect> {
        let (open, record) = news::on_start(Some(self.cfg.news_seen.as_str()), version(), self.cfg.existed);
        self.news_pending = open;
        let mut fx = vec![];
        if record {
            self.cfg.news_seen = version().to_string();
            fx.push(self.save_cfg());
        }
        fx.push(Effect::FetchNews);
        fx
    }

    /// The download (else the cache) arrived.
    pub fn on_news(&mut self, doc: Option<String>) -> Vec<Effect> {
        if doc.is_some() {
            self.news_doc = doc;
        }
        let entries = self.news_doc.as_deref().map(entries_of).unwrap_or_default();
        match &mut self.overlay {
            Overlay::News(v) if v.entries.is_empty() => v.entries = entries,
            Overlay::None if std::mem::take(&mut self.news_pending) && !entries.is_empty() => {
                self.overlay = Overlay::News(NewsView { entries, ..Default::default() });
            }
            _ => {}
        }
        self.news_fetch_pics()
    }

    /// `:news`, Configurações › Novidades.
    pub fn open_news(&mut self) -> Vec<Effect> {
        if self.news_doc.is_none() {
            self.news_doc = news::cached();
        }
        let entries = self.news_doc.as_deref().map(entries_of).unwrap_or_default();
        let empty = entries.is_empty();
        self.overlay = Overlay::News(NewsView { entries, ..Default::default() });
        // nothing known yet: try the site again
        if empty {
            vec![Effect::FetchNews]
        } else {
            self.news_fetch_pics()
        }
    }

    /// Downloads the pictures of the open overlay not asked for yet.
    fn news_fetch_pics(&mut self) -> Vec<Effect> {
        let Overlay::News(v) = &self.overlay else { return vec![] };
        let urls: Vec<String> = v
            .entries
            .iter()
            .flat_map(|e| &e.blocks)
            .filter_map(|b| match b {
                news::Block::Image { url, .. } => Some(url.clone()),
                _ => None,
            })
            .collect();
        let mut fx = vec![];
        for u in urls {
            if !self.news_pics.contains_key(&u) {
                self.news_pics.insert(u.clone(), None);
                fx.push(Effect::NewsImage(u));
            }
        }
        fx
    }

    /// The overlay shows an animated picture (the screen redraws for its frames).
    pub fn news_animating(&self) -> bool {
        matches!(self.overlay, Overlay::News(_)) && self.news_pics.values().flatten().any(|p| p.pic.animated())
    }

    pub fn news_key(&mut self, k: KeyEvent) -> Vec<Effect> {
        let Overlay::News(v) = &mut self.overlay else { return vec![] };
        match k.code {
            KeyCode::Down | KeyCode::Char('j') => v.scroll = (v.scroll + 1).min(v.max_scroll.get()),
            KeyCode::Up | KeyCode::Char('k') => v.scroll = v.scroll.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char(' ') => v.scroll = (v.scroll + 10).min(v.max_scroll.get()),
            KeyCode::PageUp => v.scroll = v.scroll.saturating_sub(10),
            KeyCode::Home => v.scroll = 0,
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => self.overlay = Overlay::None,
            _ => {}
        }
        vec![]
    }

    pub fn news_wheel(&mut self, d: isize) {
        if let Overlay::News(v) = &mut self.overlay {
            v.scroll = (v.scroll as isize + d).clamp(0, v.max_scroll.get() as isize) as usize;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;

    pub const DOC: &str = r#"{"entries":[
        {"version":"0.2.6","date":"2026-12-15","app":"both","title":{"pt":"Salve a fila numa playlist","en":"Save the queue"},"blocks":[
            {"type":"text","text":{"pt":"As músicas que já tocaram vão para uma playlist."}},
            {"type":"image","url":"https://x/a.png","alt":{"pt":"o botão Salvar"}},
            {"type":"item","text":{"pt":"S ou :save na fila"}}]},
        {"version":"0.2.6","app":"lite","title":{"pt":"Só no app de desktop"},"blocks":[]},
        {"version":"0.2.5","date":"2026-12-13","app":"tui","title":{"pt":"Ouvir junto"},"blocks":[{"type":"item","text":{"pt":"tocar agora ou a seguir"}}]}
    ]}"#;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn view(st: &State) -> &NewsView {
        match &st.overlay {
            Overlay::News(v) => v,
            o => panic!("no news overlay: {o:?}"),
        }
    }

    #[test]
    fn opens_once_after_an_update_and_never_on_a_fresh_install() {
        ytune_core::i18n::set_thread(Some("pt"));
        // fresh install: version recorded, no overlay even when the news arrives
        let mut st = State::new(Config::default(), None).0;
        let fx = st.news_start();
        assert_eq!(st.cfg.news_seen, "0.2.6");
        assert!(fx.iter().any(|e| matches!(e, Effect::FetchNews)));
        st.on_news(Some(DOC.into()));
        assert!(matches!(st.overlay, Overlay::None));
        // first update with news: tui.toml from an older version, no version recorded
        let mut st = State::new(Config { existed: true, ..Config::default() }, None).0;
        st.news_start();
        assert_eq!(st.cfg.news_seen, "0.2.6");
        st.on_news(Some(DOC.into()));
        assert_eq!(view(&st).entries.len(), 2);
        // updated from 0.2.5: opens once the news arrives
        let mut st = State::new(Config::default(), None).0;
        st.cfg.news_seen = "0.2.5".into();
        st.news_start();
        assert_eq!(st.cfg.news_seen, "0.2.6");
        st.on_news(Some(DOC.into()));
        assert_eq!(view(&st).entries.len(), 2, "the desktop-only entry is not shown");
        // the next start: already seen
        let mut st = State::new(Config::default(), None).0;
        st.cfg.news_seen = "0.2.6".into();
        let fx = st.news_start();
        assert!(!fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
        st.on_news(Some(DOC.into()));
        assert!(matches!(st.overlay, Overlay::None));
        ytune_core::i18n::set_thread(None);
    }

    #[test]
    fn keys_scroll_and_close() {
        ytune_core::i18n::set_thread(Some("pt"));
        let mut st = State::new(Config::default(), None).0;
        st.news_doc = Some(DOC.into());
        st.run_command(crate::input::commands::Command::News);
        assert_eq!(view(&st).entries.len(), 2);
        view(&st).max_scroll.set(3);
        st.on_key(key(KeyCode::Down));
        st.on_key(key(KeyCode::Down));
        assert_eq!(view(&st).scroll, 2);
        st.on_key(key(KeyCode::PageDown));
        assert_eq!(view(&st).scroll, 3, "stops at the end");
        st.on_key(key(KeyCode::Up));
        assert_eq!(view(&st).scroll, 2);
        st.on_key(key(KeyCode::Esc));
        assert!(matches!(st.overlay, Overlay::None));
        ytune_core::i18n::set_thread(None);
    }

    #[test]
    fn nothing_to_show_asks_the_site_again() {
        let mut st = State::new(Config::default(), None).0;
        let fx = st.open_news();
        assert!(view(&st).entries.is_empty());
        assert!(fx.iter().any(|e| matches!(e, Effect::FetchNews)));
        st.on_news(Some(DOC.into()));
        assert!(!view(&st).entries.is_empty(), "the late download fills the open overlay");
    }
}
