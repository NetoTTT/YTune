// "O que há de novo": release announcements published on the project site (site/news.json, see
// docs/news.md), so news needs no app release. Both apps read it through here: a background fetch
// with a short timeout, the last good copy cached in the data folder, the cache when offline.
use serde_json::Value;
use std::cmp::Ordering;
use std::time::Duration;

/// Where the site publishes the announcements.
pub const NEWS_URL: &str = "https://netottt.github.io/YTune/news.json";
/// Shown when there is nothing to show (offline and no cache).
pub const RELEASES_URL: &str = "https://github.com/NetoTTT/YTune/releases";
/// settings key (both apps) with the last version whose news the user was offered.
pub const SEEN_KEY: &str = "news_seen_version";

/// Which app is reading: entries marked "both" or with the app's own name are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edition {
    Lite,
    Tui,
}

impl Edition {
    fn name(self) -> &'static str {
        match self {
            Edition::Lite => "lite",
            Edition::Tui => "tui",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// a paragraph
    Text(String),
    /// a bullet item
    Item(String),
    /// a picture (https URL) and its description
    Image { url: String, alt: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub version: String,
    pub date: String,
    pub title: String,
    pub blocks: Vec<Block>,
}

/// Compares dotted versions numerically ("0.2.10" > "0.2.9"); a suffix ("-beta") is ignored.
pub fn cmp_version(a: &str, b: &str) -> Ordering {
    let nums = |v: &str| -> Vec<u64> {
        v.trim().trim_start_matches('v').split(['-', '+']).next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect()
    };
    let (x, y) = (nums(a), nums(b));
    for i in 0..x.len().max(y.len()) {
        match x.get(i).unwrap_or(&0).cmp(y.get(i).unwrap_or(&0)) {
            Ordering::Equal => {}
            o => return o,
        }
    }
    Ordering::Equal
}

/// Text in `lang` ("zh_CN" also tries "zh"), else English, else Portuguese, else any; a plain
/// string is used as is.
pub fn pick(v: &Value, lang: &str) -> String {
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    let Some(m) = v.as_object() else { return String::new() };
    let short = lang.split(['_', '-']).next().unwrap_or(lang);
    [lang, short, "en", "pt"]
        .iter()
        .find_map(|k| m.get(*k).and_then(Value::as_str).filter(|s| !s.trim().is_empty()))
        .or_else(|| m.values().find_map(Value::as_str))
        .unwrap_or("")
        .to_string()
}

/// The entries of a news document for `app`, up to `current` (inclusive), newest first, in `lang`.
/// None when the document is not a news document (so a broken download never replaces the cache).
pub fn parse(doc: &str, app: Edition, current: &str, lang: &str) -> Option<Vec<Entry>> {
    let v: Value = serde_json::from_str(doc).ok()?;
    let list = v["entries"].as_array()?;
    let mut out: Vec<Entry> = list
        .iter()
        .filter(|e| matches!(e["app"].as_str().unwrap_or("both"), "both" | "") || e["app"].as_str() == Some(app.name()))
        .filter_map(|e| {
            let version = e["version"].as_str()?.trim().to_string();
            if version.is_empty() || cmp_version(&version, current) == Ordering::Greater {
                return None;
            }
            let blocks = e["blocks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|b| match b["type"].as_str()? {
                    "text" => Some(Block::Text(pick(&b["text"], lang))),
                    "item" => Some(Block::Item(pick(&b["text"], lang))),
                    "image" => {
                        let url = b["url"].as_str()?.trim();
                        url.starts_with("https://").then(|| Block::Image { url: url.to_string(), alt: pick(&b["alt"], lang) })
                    }
                    _ => None,
                })
                .filter(|b| !matches!(b, Block::Text(t) | Block::Item(t) if t.trim().is_empty()))
                .collect();
            Some(Entry { version, date: e["date"].as_str().unwrap_or("").to_string(), title: pick(&e["title"], lang), blocks })
        })
        .collect();
    out.sort_by(|a, b| cmp_version(&b.version, &a.version));
    Some(out)
}

/// What to do at startup with the last version seen: (open the news window, record `current`).
/// Nothing seen: a fresh install records without opening, but an app that was used before
/// (`used_before`: its settings existed before this run) is an update from a version older than the
/// news feature, so it opens once. An older version seen opens once.
pub fn on_start(seen: Option<&str>, current: &str, used_before: bool) -> (bool, bool) {
    match seen.map(str::trim).filter(|s| !s.is_empty()) {
        None => (used_before, true),
        Some(s) => {
            let newer = cmp_version(current, s) == Ordering::Greater;
            (newer, s != current)
        }
    }
}

fn cache_path() -> std::path::PathBuf {
    crate::paths::data_dir().join("news_cache.json")
}

/// The cached document (the last good download), if any.
pub fn cached() -> Option<String> {
    std::fs::read_to_string(cache_path()).ok()
}

/// Downloads the document (blocking, short timeout; run it off the UI thread) and caches it when it
/// is valid. Returns it, or None when offline / invalid.
/// Never online under the fake player (`YTUNE_FAKE_PLAYER`, tests).
pub fn fetch() -> Option<String> {
    if std::env::var_os("YTUNE_FAKE_PLAYER").is_some() {
        return None;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(8))).build().into();
    let body = agent.get(NEWS_URL).call().ok()?.body_mut().read_to_string().ok()?;
    parse(&body, Edition::Lite, "999", "en")?;
    let _ = std::fs::create_dir_all(crate::paths::data_dir());
    let _ = std::fs::write(cache_path(), &body);
    Some(body)
}

/// Animated GIFs: at most this many frames...
pub const GIF_MAX_FRAMES: usize = 150;
/// ...and this many bytes once decoded and scaled (all frames, RGBA); past either, the first frame only.
pub const GIF_MAX_BYTES: usize = 8 << 20;
/// A frame delay below this (0 or a few ms, common in GIFs) plays at 100 ms, as browsers do.
const GIF_MIN_DELAY_MS: u32 = 20;
const GIF_DEFAULT_DELAY_MS: u32 = 100;

/// A decoded news picture, scaled: one frame for still pictures, several for an animated GIF.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// (RGBA, how long it stays in ms); the delay of a still picture is 0
    pub frames: Vec<(Vec<u8>, u32)>,
}

impl Picture {
    pub fn animated(&self) -> bool {
        self.frames.len() > 1
    }
}

/// Downloads a news picture (any size) scaled to at most `max_w` pixels wide, keeping its shape.
pub fn fetch_image(url: &str, max_w: u32) -> Option<Picture> {
    if std::env::var_os("YTUNE_FAKE_PLAYER").is_some() {
        return None;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).build().into();
    let bytes = agent.get(url).call().ok()?.body_mut().with_config().limit(8 << 20).read_to_vec().ok()?;
    decode_image(&bytes, url.to_ascii_lowercase().split(['?', '#']).next().unwrap_or("").ends_with(".gif"), max_w)
}

fn scale(img: image::DynamicImage, max_w: u32) -> image::RgbaImage {
    let img = if img.width() > max_w.max(1) { img.resize(max_w, u32::MAX, image::imageops::FilterType::Triangle) } else { img };
    img.to_rgba8()
}

/// Decodes a picture (`gif_hint`: the URL ends in .gif; the content is sniffed too). A GIF with
/// more than one frame keeps them all (scaled like still pictures, with their delays) unless it
/// passes GIF_MAX_FRAMES / GIF_MAX_BYTES, then only its first frame is kept.
pub fn decode_image(bytes: &[u8], gif_hint: bool, max_w: u32) -> Option<Picture> {
    let is_gif = bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a");
    if is_gif || gif_hint {
        if let Some(p) = decode_gif(bytes, max_w, GIF_MAX_FRAMES, GIF_MAX_BYTES) {
            return Some(p);
        }
    }
    let rgba = scale(image::load_from_memory(bytes).ok()?, max_w);
    Some(Picture { width: rgba.width(), height: rgba.height(), frames: vec![(rgba.into_raw(), 0)] })
}

fn decode_gif(bytes: &[u8], max_w: u32, max_frames: usize, max_bytes: usize) -> Option<Picture> {
    use image::AnimationDecoder;
    let dec = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let mut frames: Vec<(Vec<u8>, u32)> = Vec::new();
    let (mut w, mut h, mut total) = (0, 0, 0usize);
    let mut first: Option<image::RgbaImage> = None;
    for f in dec.into_frames() {
        let f = f.ok()?;
        let (n, d) = f.delay().numer_denom_ms();
        let ms = if d == 0 { 0 } else { n / d };
        let ms = if ms < GIF_MIN_DELAY_MS { GIF_DEFAULT_DELAY_MS } else { ms };
        let rgba = scale(image::DynamicImage::ImageRgba8(f.into_buffer()), max_w);
        if first.is_none() {
            first = Some(rgba.clone());
        }
        total += rgba.as_raw().len();
        if frames.len() >= max_frames || total > max_bytes {
            // too long or too big to keep in memory: a still picture
            let f = first?;
            return Some(Picture { width: f.width(), height: f.height(), frames: vec![(f.into_raw(), 0)] });
        }
        (w, h) = (rgba.width(), rgba.height());
        frames.push((rgba.into_raw(), ms));
    }
    if frames.is_empty() {
        return None;
    }
    if frames.len() == 1 {
        frames[0].1 = 0;
    }
    Some(Picture { width: w, height: h, frames })
}

/// The frame of an animation shown `t_ms` after it started (it loops). `delays` in ms, none 0.
pub fn frame_at(delays: &[u32], t_ms: u64) -> usize {
    let cycle: u64 = delays.iter().map(|&d| d.max(1) as u64).sum();
    if delays.len() < 2 || cycle == 0 {
        return 0;
    }
    let mut t = t_ms % cycle;
    for (i, &d) in delays.iter().enumerate() {
        let d = d.max(1) as u64;
        if t < d {
            return i;
        }
        t -= d;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = r#"{"entries":[
        {"version":"0.2.5","date":"2026-11-01","app":"both","title":{"pt":"Velha","en":"Old"},"blocks":[{"type":"item","text":{"pt":"um"}}]},
        {"version":"0.2.10","date":"2026-12-20","app":"both","title":{"pt":"Futura"},"blocks":[]},
        {"version":"0.2.6","date":"2026-12-15","app":"both","title":{"pt":"Nova","en":"New","es":"Nueva"},"blocks":[
            {"type":"text","text":{"pt":"Olá","en":"Hello"}},
            {"type":"image","url":"https://x/a.png","alt":{"pt":"foto"}},
            {"type":"image","url":"http://insecure/a.png"},
            {"type":"item","text":{"pt":"   "}},
            {"type":"video","url":"https://x"},
            {"type":"item","text":"plain"}]},
        {"version":"0.2.6","app":"tui","title":{"pt":"Só TUI"},"blocks":[]},
        {"version":"0.2.4","app":"lite","title":{"pt":"Só Lite"},"blocks":[]}
    ]}"#;

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(cmp_version("0.2.10", "0.2.9"), Ordering::Greater);
        assert_eq!(cmp_version("0.2.6", "0.2.6"), Ordering::Equal);
        assert_eq!(cmp_version("v0.3", "0.3.0"), Ordering::Equal);
        assert_eq!(cmp_version("0.2.0-beta", "0.2.0"), Ordering::Equal);
        assert_eq!(cmp_version("0.1.9", "0.2"), Ordering::Less);
    }

    #[test]
    fn language_falls_back_to_english_then_portuguese() {
        let v: Value = serde_json::json!({"pt": "Olá", "en": "Hello", "zh": "你好"});
        assert_eq!(pick(&v, "en"), "Hello");
        assert_eq!(pick(&v, "pt"), "Olá");
        assert_eq!(pick(&v, "de"), "Hello");
        assert_eq!(pick(&v, "zh_CN"), "你好");
        assert_eq!(pick(&serde_json::json!({"pt": "Olá"}), "fr"), "Olá");
        assert_eq!(pick(&serde_json::json!({"en": " ", "pt": "Olá"}), "en"), "Olá");
        assert_eq!(pick(&serde_json::json!("x"), "fr"), "x");
        assert_eq!(pick(&Value::Null, "fr"), "");
    }

    #[test]
    fn filters_by_app_and_version_newest_first() {
        let lite = parse(DOC, Edition::Lite, "0.2.6", "en").unwrap();
        assert_eq!(lite.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["New", "Old", "Só Lite"]);
        let tui = parse(DOC, Edition::Tui, "0.2.6", "pt").unwrap();
        let t: Vec<_> = tui.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(t.len(), 3);
        assert!(t.contains(&"Só TUI") && !t.contains(&"Só Lite") && !t.contains(&"Futura"));
        assert_eq!(tui[2].title, "Velha");
        // a newer app sees the newer entry
        assert_eq!(parse(DOC, Edition::Lite, "0.2.10", "pt").unwrap()[0].title, "Futura");
        assert!(parse(DOC, Edition::Lite, "0.1.0", "pt").unwrap().is_empty());
    }

    #[test]
    fn blocks_are_parsed_and_bad_ones_dropped() {
        let e = &parse(DOC, Edition::Lite, "0.2.6", "es").unwrap()[0];
        assert_eq!(e.title, "Nueva");
        assert_eq!(e.date, "2026-12-15");
        assert_eq!(
            e.blocks,
            vec![Block::Text("Hello".into()), Block::Image { url: "https://x/a.png".into(), alt: "foto".into() }, Block::Item("plain".into())]
        );
    }

    #[test]
    fn invalid_documents_are_refused() {
        assert!(parse("<html>404</html>", Edition::Lite, "1", "pt").is_none());
        assert!(parse(r#"{"relay":"x"}"#, Edition::Lite, "1", "pt").is_none());
        assert_eq!(parse(r#"{"entries":[]}"#, Edition::Lite, "1", "pt"), Some(vec![]));
    }

    #[test]
    fn opens_once_after_an_update_never_on_a_fresh_install() {
        assert_eq!(on_start(None, "0.2.6", false), (false, true), "fresh install: record only");
        assert_eq!(on_start(Some(""), "0.2.6", false), (false, true));
        assert_eq!(on_start(None, "0.2.6", true), (true, true), "first update with news: open once");
        assert_eq!(on_start(Some("0.2.5"), "0.2.6", true), (true, true), "updated: open once");
        assert_eq!(on_start(Some("0.2.6"), "0.2.6", true), (false, false), "already seen");
        assert_eq!(on_start(Some("0.2.7"), "0.2.6", true), (false, true), "downgrade: no window");
    }

    /// A GIF of `n` frames of w x h, each a flat colour, with `delay_cs` hundredths of a second.
    fn gif(n: usize, w: u16, h: u16, delay_cs: u16) -> Vec<u8> {
        use image::codecs::gif::{GifEncoder, Repeat};
        use image::{Delay, Frame, Rgba, RgbaImage};
        let mut out = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut out);
            enc.set_repeat(Repeat::Infinite).unwrap();
            for i in 0..n {
                let img = RgbaImage::from_pixel(w as u32, h as u32, Rgba([(i * 40 % 256) as u8, 0, 255 - (i * 40 % 256) as u8, 255]));
                enc.encode_frame(Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(delay_cs as u32 * 10, 1))).unwrap();
            }
        }
        out
    }

    #[test]
    fn gifs_keep_their_frames_and_delays() {
        let p = decode_image(&gif(2, 8, 4, 25), false, 600).unwrap();
        assert!(p.animated());
        assert_eq!((p.width, p.height), (8, 4));
        assert_eq!(p.frames.iter().map(|f| f.1).collect::<Vec<_>>(), [250, 250]);
        assert_ne!(p.frames[0].0, p.frames[1].0);
        // scaled like still pictures, shape kept
        let p = decode_image(&gif(2, 8, 4, 0), true, 4).unwrap();
        assert_eq!((p.width, p.height, p.frames.len()), (4, 2, 2));
        assert_eq!(p.frames[0].0.len(), 4 * 2 * 4);
        assert_eq!(p.frames[0].1, 100, "a 0 delay plays at 100 ms");
        // one frame: a still picture
        assert!(!decode_image(&gif(1, 8, 4, 10), false, 600).unwrap().animated());
    }

    #[test]
    fn too_long_or_too_big_gifs_show_their_first_frame() {
        let p = decode_image(&gif(GIF_MAX_FRAMES + 1, 2, 2, 5), false, 600).unwrap();
        assert_eq!(p.frames.len(), 1);
        assert_eq!(p.frames[0].1, 0);
        // the decoded size cap (counted after scaling): 3 frames of 8 x 4 RGBA = 384 bytes
        let g = gif(3, 8, 4, 5);
        assert_eq!(decode_gif(&g, 600, 150, 383).unwrap().frames.len(), 1);
        assert_eq!(decode_gif(&g, 600, 150, 384).unwrap().frames.len(), 3);
        assert_eq!(decode_gif(&g, 4, 150, 100).unwrap().frames.len(), 3, "scaled first: 3 x 32 bytes");
    }

    #[test]
    fn still_pictures_still_decode() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(10, 5, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        // even behind a .gif URL
        let p = decode_image(&png, true, 4).unwrap();
        assert_eq!((p.width, p.height, p.frames.len()), (4, 2, 1));
        assert!(decode_image(b"nope", true, 4).is_none());
    }

    #[test]
    fn animation_frames_follow_the_delays_and_loop() {
        let d = [100, 50, 200];
        assert_eq!(frame_at(&d, 0), 0);
        assert_eq!(frame_at(&d, 99), 0);
        assert_eq!(frame_at(&d, 100), 1);
        assert_eq!(frame_at(&d, 149), 1);
        assert_eq!(frame_at(&d, 150), 2);
        assert_eq!(frame_at(&d, 350), 0, "loops");
        assert_eq!(frame_at(&d, 350 + 120), 1);
        assert_eq!(frame_at(&[0], 1234), 0);
        assert_eq!(frame_at(&[], 5), 0);
    }

    #[test]
    fn the_site_file_parses() {
        let doc = include_str!("../../../site/news.json");
        let e = parse(doc, Edition::Lite, "0.2.6", "en").unwrap();
        assert!(e.len() >= 2 && e[0].version == "0.2.6" && !e[0].blocks.is_empty());
        assert!(parse(doc, Edition::Tui, "0.2.6", "pt").unwrap().iter().all(|e| !e.title.is_empty()));
    }
}
