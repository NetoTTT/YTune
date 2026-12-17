// "O que há de novo": release announcements from the project site (ytune_core::news, docs/news.md).
// Opens once after an update (never on a fresh install), and from Configurações › Sobre ("Ver
// novidades" or a click on the version line). Every entry in one scrolling timeline, newest first.
// Pictures keep their shape, so they are fetched here (ytune_core::news::fetch_image) instead of
// through the cover loader, which crops to squares. Animated GIFs play: their frames are decoded
// once (capped, see ytune_core::news) and a timer steps them only while the window is open.
use super::*;
use crate::NewsBlock;
use ytune_core::news::{self, Block, Edition, Entry};

/// Logical width the pictures are decoded at (the modal is at most 640 px wide).
const IMG_W: f32 = 600.0;

thread_local! {
    /// the document shown (the download, else the cache)
    static DOC: RefCell<Option<String>> = const { RefCell::new(None) };
    /// pictures already decoded, by URL (None: being fetched or failed)
    static IMAGES: RefCell<HashMap<String, Option<Pic>>> = RefCell::new(HashMap::new());
    /// the rows shown, so the animation can swap frames in place
    static ROWS: RefCell<Option<Rc<VecModel<NewsBlock>>>> = const { RefCell::new(None) };
    /// steps the GIFs shown (stopped when the window closes)
    static ANIM: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

/// How often the animation looks for a frame change (GIF delays are 10 ms steps, 20 ms at least).
const ANIM_TICK_MS: u64 = 20;

/// A decoded picture: one frame, or an animation's frames with their delays (ms).
#[derive(Clone)]
struct Pic {
    frames: Vec<slint::Image>,
    delays: Vec<u32>,
}

/// The rows (by index) whose frame must change at `t_ms`: (row, frame). `shown[i]` is the frame row
/// i shows now; `anims[i]` its animation's delays (None: not animated).
pub fn frame_changes(anims: &[Option<Vec<u32>>], shown: &[usize], t_ms: u64) -> Vec<(usize, usize)> {
    anims
        .iter()
        .enumerate()
        .filter_map(|(i, a)| {
            let f = news::frame_at(a.as_deref()?, t_ms);
            (shown.get(i) != Some(&f)).then_some((i, f))
        })
        .collect()
}

/// At startup, from the settings: (open the window once the news arrives, the version to record).
/// `settings` is settings.json as it was on disk before this run: any other key in it means the app
/// was used before, so a missing SEEN_KEY is an update from a version without news (opens once).
pub fn start_decision(settings: &Value, current: &str) -> (bool, Option<String>) {
    let used_before = settings.as_object().is_some_and(|m| m.keys().any(|k| k != news::SEEN_KEY));
    let (open, record) = news::on_start(settings[news::SEEN_KEY].as_str(), current, used_before);
    (open, record.then(|| current.to_string()))
}

/// One row of the timeline.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Row {
    /// 0 paragraph, 1 bullet, 2 picture, 3 an entry's title
    pub kind: i32,
    pub text: String,
    pub url: String,
    /// on title rows: the entry's version and date
    pub ver: String,
    pub date: String,
    /// the timeline's first and last rows; `end`: an entry's last row
    pub first: bool,
    pub last: bool,
    pub end: bool,
}

/// The timeline's rows: each entry's title (with its version and date), then its blocks.
pub fn timeline_rows(entries: &[Entry]) -> Vec<Row> {
    let mut rows = vec![];
    for e in entries {
        rows.push(Row { kind: 3, text: e.title.clone(), ver: e.version.clone(), date: e.date.clone(), ..Default::default() });
        rows.extend(e.blocks.iter().map(|b| match b {
            Block::Text(t) => Row { kind: 0, text: t.clone(), ..Default::default() },
            Block::Item(t) => Row { kind: 1, text: t.clone(), ..Default::default() },
            Block::Image { url, alt } => Row { kind: 2, text: alt.clone(), url: url.clone(), ..Default::default() },
        }));
        if let Some(r) = rows.last_mut() {
            r.end = true;
        }
    }
    if let Some(r) = rows.first_mut() {
        r.first = true;
    }
    if let Some(r) = rows.last_mut() {
        r.last = true;
    }
    rows
}

/// The entries of a document for this app and version, in the app language.
fn entries_of(doc: &str) -> Vec<Entry> {
    news::parse(doc, Edition::Lite, crate::updater::VERSION, ytune_core::i18n::lang()).unwrap_or_default()
}

impl App {
    /// Startup: records the version, fetches the news in the background and opens the window when
    /// this start follows an update.
    /// `disk`: settings.json as read at startup.
    pub(super) fn news_start(&self, disk: &Value) {
        let (open, record) = start_decision(disk, crate::updater::VERSION);
        if let Some(v) = record {
            self.set_setting(news::SEEN_KEY, json!(v));
        }
        log("news-start", json!({ "open": open }));
        std::thread::spawn(move || {
            let doc = news::fetch();
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.news_fetched(doc, open)));
        });
    }

    fn news_fetched(&self, doc: Option<String>, open: bool) {
        let doc = doc.or_else(news::cached);
        let n = doc.as_deref().map(entries_of).map_or(0, |e| e.len());
        log("news", json!({ "entries": n, "open": open }));
        DOC.with(|d| *d.borrow_mut() = doc);
        if self.ui.get_news_open() {
            self.news_load();
        } else if open && n > 0 {
            self.news_show();
        }
    }

    /// "Ver novidades": the window, from what is known now (the download, else the cache).
    pub(super) fn news_show(&self) {
        if DOC.with(|d| d.borrow().is_none()) {
            DOC.with(|d| *d.borrow_mut() = news::cached());
        }
        self.ui.set_news_open(true);
        self.news_load();
    }

    /// Re-reads the document (language may have changed) and shows every entry.
    fn news_load(&self) {
        let entries = DOC.with(|d| d.borrow().as_deref().map(entries_of).unwrap_or_default());
        self.ui.set_news_failed(entries.is_empty());
        self.news_render(&entries);
    }

    fn news_render(&self, entries: &[Entry]) {
        self.news_anim_stop();
        let rows: Vec<NewsBlock> = timeline_rows(entries)
            .into_iter()
            .map(|r| {
                let img = if r.kind == 2 { self.news_img(&r.url) } else { Default::default() };
                NewsBlock {
                    kind: r.kind,
                    text: r.text.into(),
                    url: r.url.into(),
                    img,
                    ver: r.ver.into(),
                    date: r.date.into(),
                    first: r.first,
                    last: r.last,
                    end: r.end,
                }
            })
            .collect();
        let model = Rc::new(VecModel::from(rows));
        ROWS.with(|r| *r.borrow_mut() = Some(model.clone()));
        self.ui.set_news_blocks(ModelRc::from(model));
        self.news_anim_start();
    }

    /// The animations of the rows shown (None: not an animated picture).
    fn news_anims(&self) -> Vec<Option<Vec<u32>>> {
        let Some(model) = ROWS.with(|r| r.borrow().clone()) else { return vec![] };
        (0..model.row_count())
            .map(|i| {
                let b = model.row_data(i)?;
                if b.kind != 2 {
                    return None;
                }
                IMAGES.with(|m| m.borrow().get(b.url.as_str()).cloned().flatten()).filter(|p| p.frames.len() > 1).map(|p| p.delays)
            })
            .collect()
    }

    /// Starts stepping the GIFs shown, if there are any and the window is open.
    fn news_anim_start(&self) {
        if !self.ui.get_news_open() || self.news_anims().iter().all(Option::is_none) {
            return;
        }
        let timer = slint::Timer::default();
        let start = std::time::Instant::now();
        let mut shown: Vec<usize> = Vec::new();
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(ANIM_TICK_MS), move || {
            with_app(|a| {
                let Some(model) = ROWS.with(|r| r.borrow().clone()) else { return };
                let anims = a.news_anims();
                shown.resize(anims.len(), 0);
                for (i, f) in frame_changes(&anims, &shown, start.elapsed().as_millis() as u64) {
                    let Some(mut b) = model.row_data(i) else { continue };
                    let frame = IMAGES.with(|m| m.borrow().get(b.url.as_str()).and_then(|p| p.as_ref()?.frames.get(f).cloned()));
                    if let Some(img) = frame {
                        b.img = img;
                        model.set_row_data(i, b);
                        shown[i] = f;
                    }
                }
            });
        });
        ANIM.with(|x| *x.borrow_mut() = Some(timer));
    }

    /// No animation runs with the window closed or for an entry no longer shown.
    fn news_anim_stop(&self) {
        ANIM.with(|x| x.borrow_mut().take());
    }

    fn news_close(&self) {
        self.ui.set_news_open(false);
        self.news_anim_stop();
        ROWS.with(|r| r.borrow_mut().take());
    }

    /// A decoded picture (an animation's first frame), or empty while it downloads (the window
    /// redraws when it arrives).
    fn news_img(&self, url: &str) -> slint::Image {
        if let Some(i) = IMAGES.with(|m| m.borrow().get(url).cloned()) {
            return i.and_then(|p| p.frames.into_iter().next()).unwrap_or_default();
        }
        IMAGES.with(|m| m.borrow_mut().insert(url.to_string(), None));
        let (u, w) = (url.to_string(), self.px(IMG_W));
        std::thread::spawn(move || {
            let pic = news::fetch_image(&u, w);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(p) = pic {
                    let (w, h) = (p.width, p.height);
                    let delays = p.frames.iter().map(|f| f.1).collect();
                    let frames = p
                        .frames
                        .into_iter()
                        .map(|(rgba, _)| slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&rgba, w, h)))
                        .collect();
                    let u2 = u.clone();
                    IMAGES.with(|m| m.borrow_mut().insert(u, Some(Pic { frames, delays })));
                    with_app(|a| a.news_picture_arrived(&u2));
                }
            });
        });
        Default::default()
    }

    /// A picture finished downloading: its rows get the first frame, and the animation starts.
    fn news_picture_arrived(&self, url: &str) {
        let Some(model) = ROWS.with(|r| r.borrow().clone()) else { return };
        let first = IMAGES.with(|m| m.borrow().get(url).and_then(|p| p.as_ref()?.frames.first().cloned()));
        let Some(img) = first else { return };
        for i in 0..model.row_count() {
            if let Some(mut b) = model.row_data(i).filter(|b| b.kind == 2 && b.url == url) {
                b.img = img.clone();
                model.set_row_data(i, b);
            }
        }
        self.news_anim_stop();
        self.news_anim_start();
    }

    pub(super) fn wire_news(self: &Rc<Self>) {
        let ui = &self.ui;
        macro_rules! cb {
            ($on:ident, |$a:ident $(, $x:ident : $t:ty)*| $body:expr) => {{
                let w = Rc::downgrade(self);
                ui.$on(move |$($x: $t),*| { if let Some($a) = w.upgrade() { $body } });
            }};
        }
        cb!(on_news_show, |a| a.news_show());
        cb!(on_news_close, |a| a.news_close());
        cb!(on_news_releases, |a| {
            if !crate::os::open_url(news::RELEASES_URL) {
                a.toast(&tr("Não deu para abrir o navegador"));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_once_after_an_update_and_never_on_a_fresh_install() {
        assert_eq!(start_decision(&json!({}), "0.2.6"), (false, Some("0.2.6".into())), "fresh install: record only");
        assert_eq!(start_decision(&Value::Null, "0.2.6"), (false, Some("0.2.6".into())), "no settings.json");
        // the first update with news: settings from an older version, no SEEN_KEY yet
        assert_eq!(start_decision(&json!({ "volume": 0.5 }), "0.2.6"), (true, Some("0.2.6".into())));
        assert_eq!(start_decision(&json!({ "news_seen_version": "0.2.5" }), "0.2.6"), (true, Some("0.2.6".into())));
        // the next start: already seen
        assert_eq!(start_decision(&json!({ "news_seen_version": "0.2.6" }), "0.2.6"), (false, None));
    }

    #[test]
    fn animated_rows_step_their_frames() {
        let anims = vec![None, Some(vec![100, 100]), Some(vec![50, 50, 50])];
        assert_eq!(frame_changes(&anims, &[0, 0, 0], 0), vec![]);
        assert_eq!(frame_changes(&anims, &[0, 0, 0], 60), vec![(2, 1)]);
        assert_eq!(frame_changes(&anims, &[0, 0, 1], 110), vec![(1, 1), (2, 2)]);
        assert_eq!(frame_changes(&anims, &[0, 1, 2], 160), vec![(2, 0)], "loops");
        assert_eq!(frame_changes(&anims, &[0, 0], 160), vec![(1, 1), (2, 0)], "a row with no frame recorded yet gets one");
    }

    #[test]
    fn timeline_rows_of_the_entries() {
        let doc = r#"{"entries":[{"version":"0.2.6","date":"2026-12-15","app":"lite","title":{"pt":"Nova"},"blocks":[
            {"type":"text","text":{"pt":"Olá"}},{"type":"item","text":{"pt":"um"}},{"type":"image","url":"https://x/a.png","alt":{"pt":"foto"}}]},
            {"version":"0.2.6","app":"tui","title":{"pt":"TUI"},"blocks":[]},
            {"version":"0.2.5","app":"both","title":{"pt":"Antiga"},"blocks":[]}]}"#;
        ytune_core::i18n::set_thread(Some("pt"));
        let e = entries_of(doc);
        ytune_core::i18n::set_thread(None);
        assert_eq!(e.len(), 2, "the TUI-only entry is not shown here");
        let r = timeline_rows(&e);
        let kinds: Vec<_> = r.iter().map(|r| (r.kind, r.text.as_str())).collect();
        assert_eq!(kinds, vec![(3, "Nova"), (0, "Olá"), (1, "um"), (2, "foto"), (3, "Antiga")]);
        assert_eq!((r[0].ver.as_str(), r[0].date.as_str()), ("0.2.6", "2026-12-15"));
        assert_eq!(r[3].url, "https://x/a.png");
        assert!(r[0].first && !r[0].last && !r[0].end);
        assert!(r[3].end && !r[3].last, "the newest entry ends with its picture");
        assert!(r[4].end && r[4].last && r[4].ver == "0.2.5");
        assert!(timeline_rows(&[]).is_empty());
    }
}
