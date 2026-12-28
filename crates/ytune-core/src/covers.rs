// Cover pictures: CDN URLs at the display size, download, decode, crop to square, resize. Returns plain
// RGBA; the UI keeps its own cache in its own buffer type (Slint: SharedPixelBuffer, see the app).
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

/// Square RGBA picture of `side` x `side` pixels.
pub struct Picture {
    pub rgba: Vec<u8>,
    pub side: u32,
}

/// Tries each candidate URL in turn (see `candidates`).
pub fn fetch(agent: &ureq::Agent, url: &str, px: u32) -> Result<Picture, String> {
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

fn fetch_one(agent: &ureq::Agent, url: &str, px: u32) -> Result<Picture, String> {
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
    let img = if url.contains("i.ytimg.com") { unbox(img) } else { img };
    Ok(square(img, px))
}

/// 4:3 ytimg thumbs (hqdefault) are 16:9 video with black bars: keep only the 16:9 band.
fn unbox(img: image::DynamicImage) -> image::DynamicImage {
    if img.width() * 3 == img.height() * 4 {
        let bh = img.width() * 9 / 16;
        img.crop_imm(0, (img.height() - bh) / 2, img.width(), bh)
    } else {
        img
    }
}

/// A YouTube video thumbnail already downloaded (i.ytimg.com bytes): bars cropped, squared.
pub fn from_thumb_bytes(bytes: &[u8], px: u32) -> Result<Picture, String> {
    image::load_from_memory(bytes).map(|img| square(unbox(img), px)).map_err(|e| e.to_string())
}

/// A picture that did not come from the CDN (the cover inside an audio file).
pub fn from_bytes(bytes: &[u8], px: u32) -> Result<Picture, String> {
    image::load_from_memory(bytes).map(|img| square(img, px)).map_err(|e| e.to_string())
}

/// Center-crop to square, then resize to the display size.
fn square(img: image::DynamicImage, px: u32) -> Picture {
    let (w, h) = (img.width(), img.height());
    let s = w.min(h);
    let sq = img.crop_imm((w - s) / 2, (h - s) / 2, s, s);
    // Big covers: Lanczos for sharpness; small ones: Triangle (cheap).
    let filter = if px >= HI_RES_PX { image::imageops::FilterType::Lanczos3 } else { image::imageops::FilterType::Triangle };
    // never upscale a big cover: a smaller source stays at its own size (the UI shows it at that size)
    let side = if px >= HI_RES_PX { px.min(s) } else { px };
    let rgba = sq.resize_exact(side, side, filter).to_rgba8();
    Picture { rgba: rgba.into_raw(), side }
}
