// Cover art as half blocks: each cell shows two pixels (upper half = fg, lower half = bg). Works in
// every terminal, SSH and conhost included.
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ytune_core::covers::Picture;

/// Largest square (in pixels: cols x 2*rows) that fits `area`: top-aligned, centred horizontally.
/// Returns the cell rect used.
pub fn fit(area: Rect) -> Rect {
    let side = area.width.min(area.height * 2);
    let rows = side / 2;
    let side = rows * 2;
    Rect { x: area.x + (area.width - side) / 2, y: area.y, width: side, height: rows }
}

pub fn draw(buf: &mut Buffer, area: Rect, pic: &Picture, truecolor: bool) {
    paint(buf, fit(area), pic, truecolor)
}

/// Fills all of `area` (cropping the square cover at the centre to its shape): no gap at the edges.
pub fn draw_fill(buf: &mut Buffer, area: Rect, pic: &Picture, truecolor: bool) {
    paint(buf, area, pic, truecolor)
}

fn paint(buf: &mut Buffer, r: Rect, pic: &Picture, truecolor: bool) {
    if r.width == 0 || r.height == 0 || pic.side == 0 {
        return;
    }
    let side = pic.side as usize;
    // source window: the centre crop with the target's shape (w x 2h pixels)
    let (w, h) = (r.width as usize, (r.height * 2) as usize);
    let (sw, sh) = if w >= h { (side, (side * h / w).max(1)) } else { ((side * w / h).max(1), side) };
    let (ox, oy) = ((side - sw) / 2, (side - sh) / 2);
    let px = |x: u16, y: u16| -> Color {
        // box-average the source pixels that fall in this cell half
        let (x0, x1) = (ox + x as usize * sw / w, ox + ((x as usize + 1) * sw / w).max(x as usize * sw / w + 1));
        let (y0, y1) = (oy + y as usize * sh / h, oy + ((y as usize + 1) * sh / h).max(y as usize * sh / h + 1));
        let (mut s, mut n) = ([0u32; 3], 0u32);
        for yy in y0..y1.min(side) {
            for xx in x0..x1.min(side) {
                let i = (yy * side + xx) * 4;
                s[0] += pic.rgba[i] as u32;
                s[1] += pic.rgba[i + 1] as u32;
                s[2] += pic.rgba[i + 2] as u32;
                n += 1;
            }
        }
        let n = n.max(1);
        let c = [(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8];
        if truecolor {
            Color::Rgb(c[0], c[1], c[2])
        } else {
            let q = |v: u8| ((v as u16 * 5 + 127) / 255) as u8;
            Color::Indexed(16 + 36 * q(c[0]) + 6 * q(c[1]) + q(c[2]))
        }
    };
    for cy in 0..r.height {
        for cx in 0..r.width {
            if let Some(cell) = buf.cell_mut((r.x + cx, r.y + cy)) {
                cell.set_char('▀').set_fg(px(cx, cy * 2)).set_bg(px(cx, cy * 2 + 1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_square() {
        let r = fit(Rect::new(0, 0, 40, 10));
        assert_eq!((r.width, r.height), (20, 10));
        let r = fit(Rect::new(0, 0, 10, 40));
        assert_eq!((r.width, r.height), (10, 5));
    }

    #[test]
    fn draws_halfblocks() {
        let side = 4;
        let rgba: Vec<u8> = (0..side * side).flat_map(|i| if i < 8 { [255u8, 0, 0, 255] } else { [0, 0, 255, 255] }).collect();
        let pic = Picture { rgba, side: side as u32 };
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 2));
        draw(&mut buf, Rect::new(0, 0, 4, 2), &pic, true);
        let c = &buf[(0, 0)];
        assert_eq!(c.symbol(), "▀");
        assert_eq!(c.fg, Color::Rgb(255, 0, 0));
        assert_eq!(buf[(0, 1)].bg, Color::Rgb(0, 0, 255));
    }
}
