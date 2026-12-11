// Tests only: renders CJK text offscreen with Slint's software renderer (no window, no player) and checks
// the glyphs are real ones, not tofu: two different strings must not render to the same pixels (every
// missing glyph draws the same .notdef box), and each CJK family must differ from the other (the family
// asked for is the one used). YTUNE_FONT_PNG=<dir> also saves the renders for a look.
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel};
use slint::platform::{Platform, WindowAdapter};
use slint::ComponentHandle;
use std::rc::Rc;

slint::slint! {
    #[edition = "1.19"]
    export component FontProbe inherits Window {
        in property <string> fam;
        in property <string> txt;
        width: 240px; height: 48px;
        background: white;
        default-font-family: fam;
        Text { x: 4px; y: 4px; text: txt; color: black; font-size: 28px; }
    }
}

struct Offscreen(Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

const W: usize = 240;
const H: usize = 48;

fn render(win: &MinimalSoftwareWindow, probe: &FontProbe, fam: &str, txt: &str) -> Vec<u16> {
    probe.set_fam(fam.into());
    probe.set_txt(txt.into());
    win.request_redraw();
    let mut buf = vec![Rgb565Pixel(0xffff); W * H];
    win.draw_if_needed(|r| {
        r.render(&mut buf, W);
    });
    let px: Vec<u16> = buf.iter().map(|p| p.0).collect();
    if let Ok(dir) = std::env::var("YTUNE_FONT_PNG") {
        let name = format!("{}-{}.png", fam.replace(' ', "_"), txt.chars().count());
        let img = image::GrayImage::from_fn(W as u32, H as u32, |x, y| {
            let v = px[y as usize * W + x as usize];
            image::Luma([((v >> 5) & 0x3f) as u8 * 4])
        });
        let _ = img.save(std::path::Path::new(&dir).join(format!("{}-{name}", txt.chars().next().map(|c| c as u32).unwrap_or(0))));
    }
    px
}

fn ink(px: &[u16]) -> usize {
    px.iter().filter(|p| **p != 0xffff).count()
}

#[test]
fn cjk_ui_fonts_render_real_glyphs() {
    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    win.set_size(slint::PhysicalSize::new(W as u32, H as u32));
    slint::platform::set_platform(Box::new(Offscreen(win.clone()))).unwrap();
    let probe = FontProbe::new().unwrap();
    probe.show().unwrap();

    let zh = crate::i18n::ui_font("zh_CN");
    let ja = crate::i18n::ui_font("ja");
    assert_eq!(zh, "Microsoft YaHei UI");
    assert!(ja == "Yu Gothic UI" || ja == "Meiryo UI", "{ja}");
    for l in ["pt", "en", "es", "de", "fr", "it"] {
        assert_eq!(crate::i18n::ui_font(l), "Segoe UI", "Latin UI unchanged ({l})");
    }

    // (family, two strings with no character in common)
    for (fam, a, b) in [(zh, "简体中文", "设置歌词"), (ja, "日本語", "設定歌詞"), ("Segoe UI", "简体中文", "日本語")] {
        let (pa, pb) = (render(&win, &probe, fam, a), render(&win, &probe, fam, b));
        assert!(ink(&pa) > 200 && ink(&pb) > 200, "{fam}: nothing drawn");
        assert_ne!(pa, pb, "{fam}: '{a}' and '{b}' render the same (tofu)");
    }
    // every CJK character of each catalog has a real glyph in its font (not blank, not the .notdef box)
    for (fam, po) in [
        (zh, include_str!("../translations/zh_CN/LC_MESSAGES/ytune-lite.po")),
        (ja, include_str!("../translations/ja/LC_MESSAGES/ytune-lite.po")),
    ] {
        let notdef = render(&win, &probe, fam, "\u{10FFFD}");
        let mut chars: Vec<char> = po.chars().filter(|c| (*c as u32) >= 0x2E80).collect();
        chars.sort();
        chars.dedup();
        assert!(chars.len() > 100, "{fam}: catalog has CJK text");
        let missing: String = chars
            .into_iter()
            .filter(|c| {
                let px = render(&win, &probe, fam, &c.to_string());
                ink(&px) == 0 || px == notdef
            })
            .collect();
        assert!(missing.is_empty(), "{fam}: no glyph for {missing}");
    }
    // the family is really applied: the same Han text differs between the Chinese and Japanese fonts
    assert_ne!(render(&win, &probe, zh, "日本語"), render(&win, &probe, ja, "日本語"), "{zh} vs {ja}");
    // and a Latin text in Segoe UI is not drawn with the CJK font
    assert_ne!(render(&win, &probe, "Segoe UI", "Settings"), render(&win, &probe, zh, "Settings"));
}
