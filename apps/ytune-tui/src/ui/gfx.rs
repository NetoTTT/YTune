// Real cover images through the terminal's graphics protocol (Sixel, iTerm2, Kitty), detected once at
// startup. Terminals without one keep the half-block covers (cover.rs).
//
// Sixel / iTerm2 images are NOT part of ratatui's cell diff. During the frame an image's cells are
// only reserved (blank cells marked `skip`, which ratatui never writes); after `terminal.draw`
// returns, `emit` writes the image there (save cursor, move, data, restore). One frame is wrapped
// in a synchronized update (CSI ?2026h … l): text first, then images, nothing after them.
//
// Windows Terminal keeps Sixel pixels as per-row slices of its text buffer: writing any character
// into a cell (spaces too) erases the pixels there. So an image is (re)sent when:
// - it is new, moved, resized or its picture / visible crop changed;
// - any cell of its rect changed between the previous frame and this one (ratatui wrote there);
// - after a clear / resize / layout change (`reset`, or the set of placements changed): all of them.
// An idle screen writes nothing. When an image goes away its cells stop being `skip`, so ratatui
// repaints them, which also erases the old pixels. A placement that is new or moved (a screen
// switch) is not `skip` in its first frame: its cells are written as blanks in the background
// colour, so no text of the previous screen stays under the image; from the next frame on they are
// `skip`. Images are sent opaque (P2=0).
//
// Encoding (crop + scale + quantize) runs on 2 worker threads with a bounded queue; finished
// encodings live in an LRU cache bounded by entries and bytes.
//
// Kitty: the same pass and rules, with its graphics protocol. An encoding is a PNG uploaded once
// under its own image id (a=T), then only placed (a=p) at the cell position with a placement id per
// place; a placement that moves, changes image or goes away is deleted (a=d,d=i). Kitty images stay
// over text, so damage only re-places them.
use image::imageops::FilterType;
use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::Frame;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::Protocol;
use ratatui_image::Resize;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::{mpsc, Arc, Mutex};
use ytune_core::covers::Picture;

/// Encoded images kept (escape data): entry and byte caps, least recently used out first.
pub const ENC_CACHE_ENTRIES: usize = 96;
pub const ENC_CACHE_BYTES: usize = 24 << 20;
/// Encode jobs waiting at most (more wait for a later frame).
const QUEUE_CAP: usize = 16;
const WORKERS: usize = 2;
/// Synchronous mode (tests): encodes per frame.
const ENCODES_PER_FRAME: usize = 4;

/// A box in cells that may stick out above the screen (y < 0) when it is scrolled.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Cut {
    pub x: u16,
    pub y: i32,
    pub w: u16,
    pub h: u16,
}

impl Cut {
    pub fn of(r: Rect) -> Cut {
        Cut { x: r.x, y: r.y as i32, w: r.width, h: r.height }
    }
}

fn is_konsole() -> bool {
    std::env::var("KONSOLE_VERSION").is_ok_and(|v| !v.is_empty())
}

fn debug_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("YTUNE_GFX_DEBUG").map(|v| v == "1").unwrap_or(false))
}

fn gfx_debug(line: &str) {
    if debug_on() {
        gfx_log(line);
    }
}

/// Appends a line to tui-gfx.log (next to tui.toml): the cover pipeline's diagnostics.
pub fn gfx_log(line: &str) {
    if cfg!(test) {
        return;
    }
    let p = crate::config::path().with_file_name("tui-gfx.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let _ = writeln!(f, "{t} {line}");
    }
}

/// What one encoding is: the cover, the box it fills (cells), the visible part of it (offset and
/// size in cells), fill (crop) or fit (square).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct EncKey {
    url: String,
    box_w: u16,
    box_h: u16,
    dx: u16,
    dy: u16,
    w: u16,
    h: u16,
    fill: bool,
    /// the picture's size: a bigger copy of the same cover is a new encoding (and sent again)
    px: u32,
}

/// LRU of encoded escape data, bounded by entries and bytes.
pub struct Lru {
    map: HashMap<EncKey, (Arc<String>, u64)>,
    bytes: usize,
    tick: u64,
    max_entries: usize,
    max_bytes: usize,
}

impl Lru {
    pub fn new(max_entries: usize, max_bytes: usize) -> Lru {
        Lru { map: HashMap::new(), bytes: 0, tick: 0, max_entries, max_bytes }
    }

    pub fn get(&mut self, k: &EncKey) -> Option<Arc<String>> {
        self.tick += 1;
        let t = self.tick;
        self.map.get_mut(k).map(|(v, used)| {
            *used = t;
            v.clone()
        })
    }

    pub fn insert(&mut self, k: EncKey, v: String) {
        self.tick += 1;
        if let Some((old, _)) = self.map.remove(&k) {
            self.bytes -= old.len();
        }
        self.bytes += v.len();
        self.map.insert(k, (Arc::new(v), self.tick));
        while self.map.len() > self.max_entries || (self.bytes > self.max_bytes && self.map.len() > 1) {
            let Some(oldest) = self.map.iter().min_by_key(|(_, (_, t))| *t).map(|(k, _)| k.clone()) else { break };
            if let Some((v, _)) = self.map.remove(&oldest) {
                self.bytes -= v.len();
            }
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn contains(&self, k: &EncKey) -> bool {
        self.map.contains_key(k)
    }
}

struct Job {
    key: EncKey,
    pic: Arc<Picture>,
    vis: Rect,
}

/// The encoder threads: jobs in through a bounded queue, results out; jobs for images no longer
/// wanted are dropped unencoded.
struct Pool {
    jobs: mpsc::SyncSender<Job>,
    done: mpsc::Receiver<(EncKey, Option<String>)>,
    wanted: Arc<Mutex<HashSet<EncKey>>>,
}

impl Pool {
    fn start(picker: Picker) -> Pool {
        let (jtx, jrx) = mpsc::sync_channel::<Job>(QUEUE_CAP);
        let (dtx, drx) = mpsc::channel();
        let jrx = Arc::new(Mutex::new(jrx));
        let wanted: Arc<Mutex<HashSet<EncKey>>> = Arc::default();
        for _ in 0..WORKERS {
            let (jrx, dtx, wanted, picker) = (jrx.clone(), dtx.clone(), wanted.clone(), picker.clone());
            std::thread::spawn(move || loop {
                let job = match jrx.lock().map(|r| r.recv()) {
                    Ok(Ok(j)) => j,
                    _ => return,
                };
                if !wanted.lock().map(|w| w.contains(&job.key)).unwrap_or(true) {
                    let _ = dtx.send((job.key, None));
                    continue;
                }
                let data = encode_job(&picker, &job);
                if dtx.send((job.key, data)).is_err() {
                    return;
                }
            });
        }
        Pool { jobs: jtx, done: drx, wanted }
    }
}

/// Crop + scale + encode of the visible part of a box (worker side, also the synchronous mode).
fn encode_job(picker: &Picker, job: &Job) -> Option<String> {
    let k = &job.key;
    let (fw, fh) = (picker.font_size().0 as u32, picker.font_size().1 as u32);
    let (pw, ph) = (k.box_w as u32 * fw, k.box_h as u32 * fh);
    let src = if k.fill { crop_to(&job.pic, pw, ph)? } else { square(&job.pic)? };
    // ratatui-image only scales down: scale ourselves to the box's exact pixels
    let src = scale_to(&src, pw, ph);
    let img = image::imageops::crop_imm(&src, k.dx as u32 * fw, k.dy as u32 * fh, k.w as u32 * fw, k.h as u32 * fh).to_image();
    if picker.protocol_type() == ProtocolType::Kitty {
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
        return Some(base64(&png));
    }
    // Sixel paints in bands of 6 pixel rows: a height that is not a multiple of 6 leaves a last band
    // reaching past the image, which the terminal paints (P2=0, background colour: black on a
    // transparent terminal) into the row of cells below, and nothing ever repaints it there. Cut the
    // image to whole bands; the few rows left at the bottom keep the reserved cells' background.
    let img = if picker.protocol_type() == ProtocolType::Sixel && img.height() > 6 && img.height() % 6 != 0 {
        image::imageops::crop_imm(&img, 0, 0, img.width(), img.height() / 6 * 6).to_image()
    } else {
        img
    };
    let r = job.vis;
    let p =picker.new_protocol(image::DynamicImage::ImageRgba8(img), r, Resize::Fit(Some(FilterType::Triangle))).ok()?;
    match p {
        Protocol::Sixel(s) if s.area.width <= r.width && s.area.height <= r.height => Some(sixel_clean(&s.data)),
        Protocol::ITerm2(s) if s.area.width <= r.width && s.area.height <= r.height => Some(s.data),
        _ => None,
    }
}

/// One reserved image: what goes where.
#[derive(Clone, PartialEq, Debug)]
struct Placement {
    key: EncKey,
    rect: Rect,
}

/// Kitty: image ids per encoding (uploaded or not) and placement ids per place.
#[derive(Default)]
struct KittyIds {
    image: HashMap<EncKey, u32>,
    uploaded: HashSet<u32>,
    place: HashMap<String, u32>,
    next: u32,
    /// delete everything (and forget the uploads) at the next emit: after a reset
    wipe: bool,
}

impl KittyIds {
    fn id(&mut self, k: &EncKey) -> u32 {
        if let Some(i) = self.image.get(k) {
            return *i;
        }
        self.next += 1;
        self.image.insert(k.clone(), self.next);
        self.next
    }

    fn pid(&mut self, place: &str) -> u32 {
        let n = self.place.len() as u32 + 1;
        *self.place.entry(place.to_string()).or_insert(n)
    }
}

pub struct Gfx {
    picker: Picker,
    kitty: RefCell<KittyIds>,
    /// finished encodings
    cache: RefCell<Lru>,
    /// encodes in flight (sent to the pool, not back yet)
    queued: RefCell<HashSet<EncKey>>,
    pool: Option<Pool>,
    /// keys asked for in this frame (handed to the pool so stale jobs are skipped)
    want: RefCell<HashSet<EncKey>>,
    /// YTUNE_GFX_DEBUG: last state logged per place
    states: RefCell<HashMap<String, String>>,
    /// placements reserved in this frame / sent to the terminal
    frame: RefCell<HashMap<String, Placement>>,
    shown: RefCell<HashMap<String, Placement>>,
    /// placements whose cells are written as blanks this frame (new or moved)
    blanked: RefCell<HashSet<String>>,
    /// rects whose cells ratatui changed this frame (computed in end_frame from the last buffer)
    damaged: RefCell<HashSet<String>>,
    prev: RefCell<Option<Buffer>>,
    /// images are held back (scrolling, resizing): nothing reserved or sent
    hold: Cell<bool>,
    /// everything on screen is sent again at the next emit
    force: Cell<bool>,
    /// synchronous mode: encodes left this frame
    budget: Cell<usize>,
    more: Cell<bool>,
    /// images sent, by reason: new, moved/changed, reset, damaged
    sends: RefCell<[u64; 4]>,
}

impl Gfx {
    /// Asks the terminal what it supports. Must run in raw mode, before the input thread reads events.
    pub fn detect() -> Option<Gfx> {
        let mut picker = Picker::from_query_stdio().ok()?;
        // ratatui-image turns Kitty off on Konsole (its unicode placeholders are broken there), but
        // this app only uploads (a=T) and places (a=p) by cell position, which Konsole draws fine.
        // Only when the cell size was really answered: the default (10, 20) means no answer.
        if picker.protocol_type() == ProtocolType::Halfblocks && is_konsole() && picker.font_size() != (10, 20) {
            picker.set_protocol_type(ProtocolType::Kitty);
        }
        if picker.protocol_type() == ProtocolType::Halfblocks {
            return None;
        }
        let pool = Some(Pool::start(picker.clone()));
        Some(Gfx::with_picker(picker, pool))
    }

    fn with_picker(picker: Picker, pool: Option<Pool>) -> Gfx {
        Gfx {
            picker,
            kitty: RefCell::default(),
            cache: RefCell::new(Lru::new(ENC_CACHE_ENTRIES, ENC_CACHE_BYTES)),
            queued: RefCell::default(),
            pool,
            want: RefCell::default(),
            states: RefCell::default(),
            frame: RefCell::default(),
            shown: RefCell::default(),
            blanked: RefCell::default(),
            damaged: RefCell::default(),
            prev: RefCell::default(),
            hold: Cell::new(false),
            force: Cell::new(false),
            budget: Cell::new(ENCODES_PER_FRAME),
            more: Cell::new(false),
            sends: RefCell::new([0; 4]),
        }
    }

    /// Encoded images held and their bytes (for the stats line).
    pub fn encoded_len(&self) -> usize {
        self.cache.borrow().len()
    }

    pub fn encoded_bytes(&self) -> usize {
        self.cache.borrow().bytes()
    }

    /// Images sent so far by reason: (new, moved, reset, damaged).
    pub fn sends(&self) -> [u64; 4] {
        *self.sends.borrow()
    }

    /// Encodes in flight.
    pub fn queued_len(&self) -> usize {
        self.queued.borrow().len()
    }

    /// Images placed in the last frame.
    pub fn placed_len(&self) -> usize {
        self.frame.borrow().len()
    }

    /// Another frame is needed: encodes finished, or (synchronous mode) waited for the budget.
    pub fn take_more(&self) -> bool {
        self.collect();
        self.more.replace(false)
    }

    /// Encodes are running: the loop should come back soon (results are picked up by take_more).
    pub fn busy(&self) -> bool {
        !self.queued.borrow().is_empty()
    }

    pub fn font_size(&self) -> (u16, u16) {
        self.picker.font_size()
    }

    pub fn name(&self) -> &'static str {
        match self.picker.protocol_type() {
            ProtocolType::Kitty => "kitty",
            ProtocolType::Sixel => "sixel",
            ProtocolType::Iterm2 => "iterm2",
            ProtocolType::Halfblocks => "halfblocks",
        }
    }

    fn direct(&self) -> bool {
        self.picker.protocol_type() != ProtocolType::Halfblocks
    }

    fn is_kitty(&self) -> bool {
        self.picker.protocol_type() == ProtocolType::Kitty
    }

    /// Largest square (in pixels) that fits `area`: top-aligned, centred horizontally, in cells.
    pub fn fit(&self, area: Rect) -> Rect {
        fit_square(area, self.picker.font_size())
    }

    /// Images held back (scrolling / resizing): frames reserve nothing, emit sends nothing.
    pub fn set_hold(&self, on: bool) {
        self.hold.set(on);
    }

    /// After a full clear or a resize: forget what is on screen, re-send everything (encodings stay:
    /// they are keyed by size, a new size simply asks for new ones).
    pub fn reset(&self) {
        self.kitty.borrow_mut().wipe = true;
        self.frame.borrow_mut().clear();
        self.shown.borrow_mut().clear();
        *self.prev.borrow_mut() = None;
        self.force.set(true);
    }

    /// Finished encodes into the cache.
    fn collect(&self) {
        let Some(pool) = &self.pool else { return };
        let mut got = false;
        while let Ok((k, data)) = pool.done.try_recv() {
            self.queued.borrow_mut().remove(&k);
            if let Some(d) = data {
                gfx_debug(&format!("encoded {}", k.url));
                self.cache.borrow_mut().insert(k, d);
                got = true;
            }
        }
        if got {
            self.more.set(true);
        }
    }

    /// Call before drawing a frame.
    pub fn begin(&self) {
        self.collect();
        self.frame.borrow_mut().clear();
        self.blanked.borrow_mut().clear();
        self.want.borrow_mut().clear();
        self.budget.set(ENCODES_PER_FRAME);
    }

    /// Call after drawing a frame: an image whose reserved cells something drew over is dropped
    /// from the frame; an image whose cells changed since the last frame is marked damaged (sent
    /// again). The buffer is kept for the next comparison.
    pub fn end_frame(&self, buf: &Buffer) {
        if let Some(pool) = &self.pool {
            if let Ok(mut w) = pool.wanted.lock() {
                *w = self.want.borrow().clone();
            }
        }
        let mut frame = self.frame.borrow_mut();
        let covered = |r: &Rect| (r.top()..r.bottom()).any(|y| (r.left()..r.right()).any(|x| buf.cell((x, y)).map(|c| c.diff_option != CellDiffOption::Skip).unwrap_or(true)));
        // blanked this frame: drawn over when anything but a blank is in it
        let dirty = |r: &Rect| (r.top()..r.bottom()).any(|y| (r.left()..r.right()).any(|x| buf.cell((x, y)).map(|c| c.symbol() != " ").unwrap_or(true)));
        let blanked = self.blanked.borrow();
        frame.retain(|p, pl| {
            let ok = if blanked.contains(p) { !dirty(&pl.rect) } else { !covered(&pl.rect) };
            if !ok {
                gfx_debug(&format!("overwritten {p}"));
            }
            ok
        });
        let prev = self.prev.borrow();
        let mut damaged = self.damaged.borrow_mut();
        damaged.clear();
        for (p, pl) in frame.iter() {
            let r = pl.rect;
            let changed = match prev.as_ref() {
                // what is drawn, not whether it is reserved (a blanked first frame, then skip)
                Some(pb) if pb.area == buf.area => (r.top()..r.bottom()).any(|y| {
                    (r.left()..r.right()).any(|x| match (pb.cell((x, y)), buf.cell((x, y))) {
                        (Some(a), Some(b)) => (a.symbol(), a.fg, a.bg, a.modifier) != (b.symbol(), b.fg, b.bg, b.modifier),
                        _ => true,
                    })
                }),
                _ => true,
            };
            if changed {
                damaged.insert(p.clone());
            }
        }
        drop(prev);
        *self.prev.borrow_mut() = Some(buf.clone());
    }

    /// Reserves the image's cells in the frame (direct protocols) or draws it (Kitty).
    pub fn draw(&self, f: &mut Frame, area: Rect, url: &str, place: &str, pic: &Arc<Picture>) {
        let r = self.fit(area);
        self.draw_clipped(f, Cut::of(r), f.area(), url, place, pic, false)
    }

    /// Like `draw`, but the image fills `area` exactly: the cover is cropped (centre) to the
    /// area's pixel shape instead of fitted as a square with gaps. For card and page covers.
    pub fn draw_fill(&self, f: &mut Frame, area: Rect, url: &str, place: &str, pic: &Arc<Picture>) {
        self.draw_clipped(f, Cut::of(area), f.area(), url, place, pic, true)
    }

    /// The encoding key and visible rect of `full` inside `clip` (None: nothing visible).
    fn key_vis(&self, fr: Rect, full: Cut, clip: Rect, url: &str, pic: &Picture, fill: bool) -> Option<(EncKey, Rect)> {
        // never on the last two rows: an image that reaches the bottom makes the terminal scroll
        let limit = fr.bottom().saturating_sub(2) as i32;
        let top = full.y.max(clip.y as i32).max(fr.y as i32);
        let bottom = (full.y + full.h as i32).min(clip.bottom() as i32).min(limit);
        let left = full.x.max(clip.x).max(fr.x);
        let right = (full.x + full.w).min(clip.right()).min(fr.right());
        if top >= bottom || left >= right || pic.side == 0 {
            return None;
        }
        let vis = Rect { x: left, y: top as u16, width: right - left, height: (bottom - top) as u16 };
        let key = EncKey { url: url.to_string(), box_w: full.w, box_h: full.h, dx: vis.x - full.x, dy: (top - full.y) as u16, w: vis.width, h: vis.height, fill, px: pic.side };
        Some((key, vis))
    }

    /// Is this image's encoding ready (it would be sent this frame, not left blank)?
    pub fn ready(&self, f: &Frame, full: Cut, clip: Rect, url: &str, pic: &Picture, fill: bool) -> bool {
        !self.direct() || self.key_vis(f.area(), full, clip, url, pic, fill).is_some_and(|(k, _)| self.cache.borrow().contains(&k))
    }

    /// Encodes this image ahead (nothing placed): an animation's next frames, so none shows blank.
    pub fn prepare(&self, f: &Frame, full: Cut, clip: Rect, url: &str, pic: &Arc<Picture>, fill: bool) {
        if let Some((key, vis)) = self.key_vis(f.area(), full, clip, url, pic, fill) {
            self.want.borrow_mut().insert(key.clone());
            if self.direct() && !self.cache.borrow().contains(&key) {
                self.ensure(Job { key, pic: pic.clone(), vis }, url);
            }
        }
    }

    /// Sends the job to the encoders (or encodes it now in synchronous mode). True: encoded now.
    fn ensure(&self, job: Job, place: &str) -> bool {
        let key = job.key.clone();
        match &self.pool {
            Some(pool) => {
                if !self.queued.borrow().contains(&key) {
                    match pool.jobs.try_send(job) {
                        Ok(()) => {
                            self.queued.borrow_mut().insert(key);
                        }
                        // queue full: asked again by a later frame
                        Err(_) => self.more.set(true),
                    }
                }
                false
            }
            None => {
                if self.budget.get() == 0 {
                    self.more.set(true);
                    return false;
                }
                self.budget.set(self.budget.get() - 1);
                match encode_job(&self.picker, &job) {
                    Some(d) => {
                        self.cache.borrow_mut().insert(key, d);
                        true
                    }
                    None => {
                        gfx_debug(&format!("encode-failed {place} {:?}", job.vis));
                        false
                    }
                }
            }
        }
    }

    /// The image for the whole box `full` (which may stick out of `clip` above or below), but only
    /// its rows inside `clip` (and above the terminal's last two rows) are encoded and placed: a
    /// card half scrolled out shows its visible half.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_clipped(&self, f: &mut Frame, full: Cut, clip: Rect, url: &str, place: &str, pic: &Arc<Picture>, fill: bool) {
        // the hold (scrolling) is for the images that scroll: the list's cards. Static ones (page /
        // search headers, Now Playing, the strip) stay reserved and untouched.
        if self.hold.get() && place.starts_with("card:") {
            return;
        }
        let Some((key, vis)) = self.key_vis(f.area(), full, clip, url, pic, fill) else { return };
        self.want.borrow_mut().insert(key.clone());
        if !self.direct() {
            return;
        }
        if !self.cache.borrow().contains(&key) && !self.ensure(Job { key: key.clone(), pic: pic.clone(), vis }, place) {
            return;
        }
        // first frame of a new / moved placement (or after a reset): blanks that ratatui writes
        let fresh = self.force.get() || self.shown.borrow().get(place).map(|s| s.rect != vis).unwrap_or(true);
        if fresh {
            blank(f.buffer_mut(), vis);
            self.blanked.borrow_mut().insert(place.to_string());
        } else {
            reserve(f.buffer_mut(), vis);
        }
        self.frame.borrow_mut().insert(place.to_string(), Placement { key, rect: vis });
    }

    /// Debug log of a card's cover state (YTUNE_GFX_DEBUG=1), once per change.
    pub fn note(&self, place: &str, state: &str) {
        if !debug_on() {
            return;
        }
        let mut m = self.states.borrow_mut();
        if m.get(place).map(|s| s != state).unwrap_or(true) {
            m.insert(place.to_string(), state.to_string());
            gfx_debug(&format!("state {place} {state}"));
        }
    }

    /// After `terminal.draw`: writes the images that are new, changed or damaged; all of them when
    /// the set of placements changed (a layout change) or after a reset. Returns whether anything
    /// was written. `bg`: the theme background, current while the image is written.
    pub fn emit(&self, out: &mut impl Write, bg: Option<(u8, u8, u8)>) -> std::io::Result<bool> {
        if !self.direct() {
            return Ok(false);
        }
        let held = self.hold.get();
        let frame = self.frame.borrow().clone();
        let mut shown = self.shown.borrow_mut();
        let damaged = self.damaged.borrow();
        // each image on its own: another image appearing or moving never re-sends this one
        let all = self.force.replace(false);
        let mut cache = self.cache.borrow_mut();
        let mut wrote = false;
        let kitty = self.is_kitty();
        let mut ids = self.kitty.borrow_mut();
        if kitty {
            if std::mem::take(&mut ids.wipe) {
                write!(out, "\x1b_Ga=d,d=A,q=2\x1b\\")?;
                ids.uploaded.clear();
                wrote = true;
            } else {
                // placements that went away, moved or show another image
                for (place, old) in shown.iter() {
                    if frame.get(place).map(|n| n != old).unwrap_or(true) {
                        let (i, p) = (ids.id(&old.key), ids.pid(place));
                        write!(out, "\x1b_Ga=d,d=i,i={i},p={p},q=2\x1b\\")?;
                        wrote = true;
                    }
                }
            }
        }
        for (place, pl) in &frame {
            if held && place.starts_with("card:") {
                continue;
            }
            let reason = if all {
                2
            } else {
                match shown.get(place) {
                    None => 0,
                    Some(old) if old != pl => 1,
                    _ if damaged.contains(place) => 3,
                    _ => continue,
                }
            };
            let Some(data) = cache.get(&pl.key) else { continue };
            write!(out, "\x1b7")?;
            if let Some((r, g, b)) = bg {
                write!(out, "\x1b[48;2;{r};{g};{b}m")?;
            }
            write!(out, "\x1b[{};{}H", pl.rect.y + 1, pl.rect.x + 1)?;
            if kitty {
                let (i, p) = (ids.id(&pl.key), ids.pid(place));
                let (c, r) = (pl.rect.width, pl.rect.height);
                if ids.uploaded.insert(i) {
                    kitty_upload(out, &data, &format!("a=T,f=100,i={i},p={p},q=2,C=1,c={c},r={r}"))?;
                } else {
                    write!(out, "\x1b_Ga=p,i={i},p={p},q=2,C=1,c={c},r={r}\x1b\\")?;
                }
            } else {
                write!(out, "{data}")?;
            }
            write!(out, "\x1b[0m\x1b8")?;
            self.sends.borrow_mut()[reason] += 1;
            wrote = true;
        }
        *shown = frame;
        if wrote {
            out.flush()?;
        }
        Ok(wrote)
    }
}

/// A Kitty transmission in 4096-byte chunks of the base64 payload (m=1 on all but the last).
fn kitty_upload(out: &mut impl Write, b64: &str, keys: &str) -> std::io::Result<()> {
    let chunks: Vec<&[u8]> = b64.as_bytes().chunks(4096).collect();
    let n = chunks.len().max(1);
    for i in 0..n {
        let part = chunks.get(i).map(|c| std::str::from_utf8(c).unwrap_or("")).unwrap_or("");
        let more = u8::from(i + 1 < n);
        if i == 0 {
            write!(out, "\x1b_G{keys},m={more};{part}\x1b\\")?;
        } else {
            write!(out, "\x1b_Gm={more};{part}\x1b\\")?;
        }
    }
    Ok(())
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= c.len() {
                s.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// One frame as a synchronized update: the terminal shows it all at once (text, then images).
pub fn synced<W: Write>(out: &mut W, body: impl FnOnce(&mut W) -> std::io::Result<()>) -> std::io::Result<()> {
    write!(out, "\x1b[?2026h")?;
    let r = body(out);
    write!(out, "\x1b[?2026l")?;
    out.flush()?;
    r
}

#[cfg(test)]
impl Gfx {
    /// A Sixel Gfx with a 10x20 cell that encodes in the frame (no threads), for tests.
    pub fn sixel_for_test() -> Gfx {
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((10, 20));
        picker.set_protocol_type(ProtocolType::Sixel);
        Gfx::with_picker(picker, None)
    }

    /// A Kitty Gfx with a 10x20 cell that encodes in the frame, for tests.
    pub fn kitty_for_test() -> Gfx {
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((10, 20));
        picker.set_protocol_type(ProtocolType::Kitty);
        Gfx::with_picker(picker, None)
    }

    /// Rects of the images reserved in the last frame.
    pub fn rects(&self) -> Vec<Rect> {
        self.frame.borrow().values().map(|p| p.rect).collect()
    }

    /// Rect of one place in the last frame.
    pub fn rect_of(&self, place: &str) -> Option<Rect> {
        self.frame.borrow().get(place).map(|p| p.rect)
    }

    /// Places reserved in the last frame, sorted.
    pub fn placed(&self) -> Vec<String> {
        let mut v: Vec<String> = self.frame.borrow().keys().cloned().collect();
        v.sort();
        v
    }
}

/// The Sixel as sent: without the erase ratatui-image puts in front (in Windows Terminal a new
/// image replaces the old pixels; an erase would wipe with the default background), and opaque
/// (P2=0: pixels the image does not paint get the background set before it, never what was there).
pub fn sixel_clean(data: &str) -> String {
    let Some(p) = data.find("\x1bP") else { return data.to_string() };
    let Some(q) = data[p..].find('q') else { return data.to_string() };
    let body = &data[p + q..];
    // the encoder ends with a graphics newline: a band past the image's last row that a terminal
    // may paint (in the background colour, P2=0) as a line under the image
    let body = match body.strip_suffix("-\x1b\\") {
        Some(b) => format!("{b}\x1b\\"),
        None => body.to_string(),
    };
    format!("\x1bP0;0;0{body}")
}

/// `img` resized to exactly `w` x `h` pixels (up or down).
pub fn scale_to(img: &image::RgbaImage, w: u32, h: u32) -> image::RgbaImage {
    if (img.width(), img.height()) == (w, h) || w == 0 || h == 0 {
        return img.clone();
    }
    image::imageops::resize(img, w, h, FilterType::CatmullRom)
}

fn square(pic: &Picture) -> Option<image::RgbaImage> {
    image::RgbaImage::from_raw(pic.side, pic.side, pic.rgba.clone())
}

/// The square cover cropped at the centre to the shape `w` x `h` (pixels), so scaling it into a
/// rect of that shape fills it with no gap.
pub fn crop_to(pic: &Picture, w: u32, h: u32) -> Option<image::RgbaImage> {
    let img = square(pic)?;
    let s = pic.side;
    if w == 0 || h == 0 || s == 0 {
        return None;
    }
    let (cw, ch) = if w >= h { (s, ((s as u64 * h as u64 + w as u64 / 2) / w as u64).max(1) as u32) } else { (((s as u64 * w as u64 + h as u64 / 2) / h as u64).max(1) as u32, s) };
    Some(image::imageops::crop_imm(&img, (s - cw) / 2, (s - ch) / 2, cw, ch).to_image())
}

/// Blank cells that ratatui will not write (the image owns them).
fn reserve(buf: &mut Buffer, r: Rect) {
    for y in r.top()..r.bottom() {
        for x in r.left()..r.right() {
            if let Some(c) = buf.cell_mut((x, y)) {
                let bg = c.bg;
                c.reset();
                c.set_bg(bg);
                c.set_diff_option(CellDiffOption::Skip);
            }
        }
    }
}

/// Spaces in the cells' own background (the panel tone), nothing else: what the image covers.
fn blank(buf: &mut Buffer, r: Rect) {
    for y in r.top()..r.bottom() {
        for x in r.left()..r.right() {
            if let Some(c) = buf.cell_mut((x, y)) {
                let bg = c.bg;
                c.reset();
                c.set_bg(bg);
            }
        }
    }
}

/// Largest square in pixels for a cell size `font` (w, h): top-aligned, centred horizontally.
pub fn fit_square(area: Rect, font: (u16, u16)) -> Rect {
    let (fw, fh) = (font.0.max(1) as u32, font.1.max(1) as u32);
    let side = (area.width as u32 * fw).min(area.height as u32 * fh);
    let (w, h) = (((side / fw) as u16).min(area.width), ((side / fh) as u16).min(area.height));
    Rect { x: area.x + (area.width - w) / 2, y: area.y, width: w, height: h }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pic() -> Arc<Picture> {
        Arc::new(Picture { rgba: vec![200; 8 * 8 * 4], side: 8 })
    }

    #[test]
    fn sixel_never_paints_outside_its_rect() {
        // odd cell heights (not a multiple of the 6-pixel sixel band) and clipped cards
        for (fw, fh) in [(10u16, 20u16), (9, 17), (8, 19), (11, 23)] {
            #[allow(deprecated)]
            let mut picker = Picker::from_fontsize((fw, fh));
            picker.set_protocol_type(ProtocolType::Sixel);
            let rgba: Vec<u8> = (0..64 * 64).flat_map(|i| [(i % 256) as u8, 255, 40, 255]).collect();
            let pic = Arc::new(Picture { rgba, side: 64 });
            for (box_w, box_h, dy, h) in [(14u16, 7u16, 0u16, 7u16), (14, 7, 3, 4), (14, 7, 0, 2), (20, 10, 0, 10)] {
                let vis = Rect::new(3, 5, box_w, h);
                let key = EncKey { url: "u".into(), box_w, box_h, dx: 0, dy, w: box_w, h, fill: true, px: 64 };
                let data = encode_job(&picker, &Job { key, pic: pic.clone(), vis }).expect("encoded");
                // raster attributes "Pan;Pad;Ph;Pv: the image's pixels, at most the rect's
                let ra = &data[data.find('"').unwrap() + 1..];
                let nums: Vec<u32> = ra.split(|c: char| !c.is_ascii_digit()).take(4).map(|n| n.parse().unwrap()).collect();
                assert!(nums[2] <= box_w as u32 * fw as u32 && nums[3] <= h as u32 * fh as u32, "{fw}x{fh} {box_w}x{h}: {nums:?}");
                // whole 6-pixel bands only: a last band reaching past the image paints a line (black on a
                // transparent terminal) into the cells below
                assert_eq!(nums[3] % 6, 0, "{fw}x{fh} {box_w}x{h}: {nums:?}");
                let bands = data.matches('-').count() + 1;
                assert!(bands as u32 * 6 <= h as u32 * fh as u32, "{fw}x{fh} {box_w}x{h}: {bands} bands");
            }
        }
    }

    #[test]
    fn square_fits_and_is_top_aligned() {
        let r = fit_square(Rect::new(2, 3, 40, 10), (10, 20));
        assert_eq!((r.y, r.height), (3, 10));
        assert_eq!(r.width, 20);
        assert_eq!(r.x, 2 + 10);
        let r = fit_square(Rect::new(0, 0, 10, 40), (10, 20));
        assert_eq!((r.width, r.height), (10, 5));
    }

    #[test]
    fn sixel_is_written_after_the_frame_once_per_placement() {
        let g = Gfx::sixel_for_test();
        let p = pic();
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 20)).unwrap();
        let mut frame = |r: Rect| {
            t.draw(|f| {
                g.begin();
                g.draw(f, r, "u", "now", &p);
                g.end_frame(f.buffer_mut());
            })
            .unwrap();
            let mut out = Vec::new();
            g.emit(&mut out, None).unwrap();
            String::from_utf8_lossy(&out).to_string()
        };
        let first = frame(Rect::new(2, 1, 20, 6));
        assert!(first.starts_with("\x1b7\x1b[2;"), "{first:?}");
        assert!(first.ends_with("\x1b8"));
        assert!(first.contains("\x1bP0;0;0q"), "sixel data, opaque");
        assert!(!first.contains("X\x1b"), "no erase before the image");
        // same placement: nothing re-sent
        assert!(frame(Rect::new(2, 1, 20, 6)).is_empty());
        // new rect: sent again; near the bottom it is kept off the last two rows
        let moved = frame(Rect::new(2, 10, 20, 10));
        assert!(moved.starts_with("\x1b7\x1b[11;"));
        let r = g.frame.borrow().get("now").unwrap().rect;
        assert!(r.bottom() <= 18, "{r:?}");
    }

    #[test]
    fn reserved_cells_are_skipped_by_the_diff() {
        use ratatui::backend::TestBackend;
        let mut t = ratatui::Terminal::new(TestBackend::new(10, 4)).unwrap();
        t.draw(|f| {
            f.render_widget(ratatui::widgets::Paragraph::new("xxxxxxxxxx\nxxxxxxxxxx"), f.area());
            reserve(f.buffer_mut(), Rect::new(2, 0, 3, 2));
        })
        .unwrap();
        let b = t.backend().buffer().clone();
        // TestBackend applies the diff: skipped cells were never written
        assert_eq!(b[(2, 0)].symbol(), " ");
        assert_eq!(b[(5, 0)].symbol(), "x");
    }

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn kitty_uploads_once_then_places_and_deletes_on_move() {
        let g = Gfx::kitty_for_test();
        let rgba: Vec<u8> = (0..64 * 64).flat_map(|i| [(i * 7 % 256) as u8, (i % 251) as u8, 40, 255]).collect();
        let p = Arc::new(Picture { rgba, side: 64 });
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 30)).unwrap();
        let mut frame = |places: &[(&str, Rect)]| {
            t.draw(|f| {
                g.begin();
                for (pl, r) in places {
                    g.draw_fill(f, *r, "u", pl, &p);
                }
                g.end_frame(f.buffer_mut());
            })
            .unwrap();
            let mut out = Vec::new();
            g.emit(&mut out, None).unwrap();
            String::from_utf8_lossy(&out).to_string()
        };
        let r1 = Rect::new(2, 1, 30, 12);
        let first = frame(&[("a", r1)]);
        assert!(first.starts_with("\x1b7\x1b[2;3H\x1b_Ga=T,f=100,i=1,p=1,q=2,C=1,c=30,r=12,m=1;iVBOR"), "{}", &first[..80]);
        assert!(first.contains("\x1b_Gm=0;") && first.ends_with("\x1b8"), "chunked, last m=0");
        assert!(first.split("\x1b_G").skip(1).all(|c| c.len() <= 4096 + 64));
        assert!(frame(&[("a", r1)]).is_empty(), "idle: nothing");
        // the same encoding at another place: placed, not uploaded again
        let second = frame(&[("a", r1), ("b", Rect::new(2, 14, 30, 12))]);
        assert!(second.contains("\x1b_Ga=p,i=1,p=2,q=2,C=1,c=30,r=12\x1b\\") && !second.contains("a=T"), "{second:?}");
        // b moves (same size, same image): its placement is deleted and placed again
        let moved = frame(&[("a", r1), ("b", Rect::new(20, 14, 30, 12))]);
        assert!(moved.starts_with("\x1b_Ga=d,d=i,i=1,p=2,q=2\x1b\\") && moved.contains("a=p,i=1,p=2"), "{moved:?}");
        // b goes away: deleted only
        assert_eq!(frame(&[("a", r1)]), "\x1b_Ga=d,d=i,i=1,p=2,q=2\x1b\\");
        // a reset wipes everything and uploads again
        g.reset();
        let again = frame(&[("a", r1)]);
        assert!(again.starts_with("\x1b_Ga=d,d=A,q=2\x1b\\") && again.contains("a=T,f=100,i=1"), "{}", &again[..60]);
    }

    fn key(i: usize) -> EncKey {
        EncKey { url: format!("u{i}"), box_w: 1, box_h: 1, dx: 0, dy: 0, w: 1, h: 1, fill: true, px: 1 }
    }

    #[test]
    fn lru_is_bounded_by_entries_and_bytes() {
        let mut l = Lru::new(3, 1000);
        for i in 0..5 {
            l.insert(key(i), "x".repeat(100));
        }
        assert_eq!((l.len(), l.bytes()), (3, 300), "entry cap");
        assert!(!l.contains(&key(0)) && !l.contains(&key(1)) && l.contains(&key(4)));
        // using an entry makes it recent: the next insert evicts the oldest unused one
        assert!(l.get(&key(2)).is_some());
        l.insert(key(5), "x".repeat(100));
        assert!(l.contains(&key(2)) && !l.contains(&key(3)));
        // byte cap: a big entry pushes out older ones until the total fits
        l.insert(key(6), "y".repeat(950));
        assert!(l.bytes() <= 1000, "{}", l.bytes());
        assert!(l.contains(&key(6)));
        assert_eq!(l.len(), 1);
    }

    #[test]
    fn worker_pool_encodes_off_the_frame() {
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((10, 20));
        picker.set_protocol_type(ProtocolType::Sixel);
        let g = Gfx::with_picker(picker.clone(), Some(Pool::start(picker)));
        let p = pic();
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 20)).unwrap();
        let mut draw = || {
            t.draw(|f| {
                g.begin();
                g.draw_fill(f, Rect::new(2, 1, 12, 6), "u", "card", &p);
                g.end_frame(f.buffer_mut());
            })
            .unwrap();
        };
        draw();
        assert_eq!(g.placed_len(), 0, "queued, not placed yet");
        assert!(g.busy());
        let t0 = std::time::Instant::now();
        while !g.take_more() {
            assert!(t0.elapsed().as_secs() < 10);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        draw();
        assert_eq!(g.placed_len(), 1);
        assert!(!g.busy() && g.encoded_len() == 1 && g.encoded_bytes() > 0);
    }
}
