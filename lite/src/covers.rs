// Cover loader: download + decode + resize on worker threads, small LRU of display-sized RGBA buffers.
// Results are delivered on the Slint event loop via `invoke_from_event_loop`.
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

pub type Buf = SharedPixelBuffer<Rgba8Pixel>;

/// Byte budget of the cache (decoded RGBA); buffers still shown stay alive through their models.
const LRU_BYTES: usize = 6 << 20;

struct Lru {
    cap: usize,
    bytes: usize,
    map: HashMap<String, Buf>,
    order: VecDeque<String>,
}

impl Lru {
    fn get(&mut self, k: &str) -> Option<Buf> {
        let v = self.map.get(k)?.clone();
        if let Some(p) = self.order.iter().position(|x| x == k) {
            let key = self.order.remove(p).unwrap();
            self.order.push_back(key);
        }
        Some(v)
    }
    fn put(&mut self, k: String, v: Buf) {
        let size = v.as_bytes().len();
        match self.map.insert(k.clone(), v) {
            None => self.order.push_back(k),
            Some(old) => self.bytes -= old.as_bytes().len(),
        }
        self.bytes += size;
        while self.order.len() > 1 && (self.order.len() > self.cap || self.bytes > LRU_BYTES) {
            if let Some(old) = self.order.pop_front() {
                if let Some(b) = self.map.remove(&old) {
                    self.bytes -= b.as_bytes().len();
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct Covers {
    tx: Sender<(String, u32)>,
    lru: Arc<Mutex<Lru>>,
}

/// Display sizes at or above this are "big" (Now Playing): fetched at the CDN's max quality.
pub const HI_RES_PX: u32 = 400;

/// Asks the CDN for an image close to the display size (lh3 / yt3 URLs carry a size suffix:
/// "=w120-h120-l90-rj", "=s226"...). Big covers ask for at least 1200 px (up to 2400 on high-DPI
/// screens) at the best JPEG quality.
pub fn sized_url(url: &str, px: u32) -> String {
    if url.contains("googleusercontent.com") || url.contains("ggpht.com") {
        if let Some(i) = url.rfind('=') {
            return if px >= HI_RES_PX {
                let n = px.clamp(1200, 2400);
                format!("{}=w{n}-h{n}-l100-rj", &url[..i])
            } else {
                format!("{}=w{px}-h{px}-l90-rj", &url[..i])
            };
        }
    }
    url.to_string()
}

/// Candidate URLs, best first. i.ytimg.com video thumbs: maxresdefault, then sddefault/hqdefault,
/// then the original URL (maxres does not exist for every video).
pub fn candidates(url: &str, px: u32) -> Vec<String> {
    let mut v = Vec::new();
    if px >= HI_RES_PX && url.contains("i.ytimg.com/vi") {
        if let Some(i) = url.rfind('/') {
            let base = url[..i].replace("/vi_webp/", "/vi/");
            for name in ["maxresdefault.jpg", "hqdefault.jpg"] {
                v.push(format!("{base}/{name}"));
            }
        }
    }
    v.push(sized_url(url, px.max(120)));
    if !v.contains(&url.to_string()) {
        v.push(url.to_string());
    }
    v
}

impl Covers {
    /// `deliver(url, size, buffer)` runs on a worker thread; it must hop to the UI thread itself.
    pub fn new(agent: ureq::Agent, cap: usize, workers: usize, deliver: impl Fn(String, u32, Buf) + Send + Sync + 'static) -> Self {
        let (tx, rx) = channel::<(String, u32)>();
        let rx = Arc::new(Mutex::new(rx));
        let lru = Arc::new(Mutex::new(Lru { cap, bytes: 0, map: HashMap::new(), order: VecDeque::new() }));
        let deliver = Arc::new(deliver);
        for _ in 0..workers {
            let (rx, lru, deliver, agent) = (rx.clone(), lru.clone(), deliver.clone(), agent.clone());
            std::thread::spawn(move || loop {
                let Ok((url, px)) = rx.lock().unwrap().recv() else { return };
                let key = format!("{px}|{url}");
                if let Some(b) = lru.lock().unwrap().get(&key) {
                    deliver(url, px, b);
                    continue;
                }
                match fetch(&agent, &url, px) {
                    Ok(b) => {
                        lru.lock().unwrap().put(key, b.clone());
                        deliver(url, px, b);
                    }
                    Err(e) => eprintln!("cover {url}: {e}"),
                }
            });
        }
        Covers { tx, lru }
    }

    /// Cached buffer, if any (UI thread fast path).
    pub fn cached(&self, url: &str, px: u32) -> Option<Buf> {
        self.lru.lock().unwrap().get(&format!("{px}|{url}"))
    }

    pub fn request(&self, url: &str, px: u32) {
        let _ = self.tx.send((url.to_string(), px));
    }
}

fn fetch(agent: &ureq::Agent, url: &str, px: u32) -> Result<Buf, String> {
    let mut last = String::new();
    for u in candidates(url, px) {
        match fetch_one(agent, &u, px) {
            Ok(b) => {
                if px >= HI_RES_PX {
                    crate::log::log("cover-hires", serde_json::json!({ "url": u, "px": px }));
                }
                return Ok(b);
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn fetch_one(agent: &ureq::Agent, url: &str, px: u32) -> Result<Buf, String> {
    let bytes = agent
        .get(url)
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .with_config()
        .limit(8 << 20)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    // hqdefault/sddefault are 4:3 with black letterbox bars; maxres placeholders are 120x90.
    if img.width() < 200 && px >= HI_RES_PX && url.contains("i.ytimg.com") {
        return Err("placeholder".into());
    }
    // Center-crop to square (ytimg video thumbs are 16:9), then resize to the display size.
    // 4:3 ytimg thumbs (hqdefault) are 16:9 video with black bars: keep only the 16:9 band.
    let img = if url.contains("i.ytimg.com") && img.width() * 3 == img.height() * 4 {
        let bh = img.width() * 9 / 16;
        img.crop_imm(0, (img.height() - bh) / 2, img.width(), bh)
    } else {
        img
    };
    let (w, h) = (img.width(), img.height());
    let s = w.min(h);
    let sq = img.crop_imm((w - s) / 2, (h - s) / 2, s, s);
    // Big covers: Lanczos for sharpness; small ones: Triangle (cheap).
    let filter = if px >= HI_RES_PX { image::imageops::FilterType::Lanczos3 } else { image::imageops::FilterType::Triangle };
    // never upscale a big cover: a smaller source stays at its own size (the UI shows it at that size)
    let side = if px >= HI_RES_PX { px.min(s) } else { px };
    let rgba = sq.resize_exact(side, side, filter).to_rgba8();
    Ok(SharedPixelBuffer::clone_from_slice(rgba.as_raw(), side, side))
}
