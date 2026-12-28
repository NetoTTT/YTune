// Cover loader: worker threads fetch pictures (ytune_core::covers: download, decode, resize) into a small
// LRU of display-sized Slint buffers. Results are delivered on the Slint event loop via `invoke_from_event_loop`.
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
                    // a local song's "url" is its path: never printed
                    Err(e) if url.starts_with(ytune_service::local::COVER) => eprintln!("cover (local song): {e}"),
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
    // a local song's picture is inside the file
    let p = match url.strip_prefix(ytune_service::local::COVER) {
        Some(path) => ytune_service::local::cover(path, px)?,
        None => ytune_core::covers::fetch(agent, url, px)?,
    };
    Ok(SharedPixelBuffer::clone_from_slice(&p.rgba, p.side, p.side))
}
