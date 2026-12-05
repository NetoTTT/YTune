// Tray mini player window (320x112). Created on demand and dropped when it
// closes, so it costs nothing while hidden. It closes when it loses focus (after having had it), and
// its spot is saved bottom-anchored in physical pixels so it stays glued to the taskbar side.
use crate::log::log;
use crate::MiniPlayer;
use serde_json::json;
use slint::{ComponentHandle, Timer};
use std::cell::Cell;
use std::path::PathBuf;

pub const W: f32 = 320.0;
pub const H: f32 = 112.0;

pub struct Mini {
    pub win: MiniPlayer,
    timer: Timer,
    /// Edge being dragged: (edge code, cursor at press, window rect at press as x, y, w, h).
    grab: Cell<Option<(i32, (i32, i32), (i32, i32, i32, i32))>>,
}

fn pos_path(dir: &std::path::Path) -> PathBuf {
    dir.join("mini_pos")
}

/// Saved spot: left x and bottom y (physical).
fn load_pos(dir: &std::path::Path) -> Option<(i32, i32)> {
    let s = std::fs::read_to_string(pos_path(dir)).ok()?;
    let mut it = s.split(',');
    let x = it.next()?.trim().parse().ok()?;
    let y = it.next()?.trim().parse().ok()?;
    (it.next().map(str::trim) == Some("b")).then_some((x, y))
}

/// Saved size (physical), written after the spot: "x,bottom,b,w,h".
fn load_size(dir: &std::path::Path) -> Option<(i32, i32)> {
    let s = std::fs::read_to_string(pos_path(dir)).ok()?;
    let v: Vec<&str> = s.split(',').map(str::trim).collect();
    Some((v.get(3)?.parse().ok()?, v.get(4)?.parse().ok()?))
}

/// Top-left for a popup of physical size (w, h): the saved spot (clamped to its monitor), or just
/// above the tray icon (taskbar at the bottom) / below it (taskbar at the top).
fn place(dir: &std::path::Path, anchor: Option<(i32, i32)>, w: i32, h: i32) -> (i32, i32) {
    let margin = 8;
    let saved = load_pos(dir);
    let (x, y, ax, ay) = match (saved, anchor) {
        (Some((sx, sb)), _) => (sx, sb - h, sx + w / 2, sb - h / 2),
        (None, Some((cx, cy))) => (cx - w / 2, cy, cx, cy),
        (None, None) => {
            // Menu without an anchor: bottom-right of the primary work area.
            let (wx, wy, ww, wh) = crate::os::work_area(0, 0);
            (wx + ww - w - margin, wy + wh - h - margin, wx + ww - 1, wy + wh - 1)
        }
    };
    let (wx, wy, ww, wh) = crate::os::work_area(ax, ay);
    let mut y = y;
    if saved.is_none() && anchor.is_some() {
        y = if ay > wy + wh / 2 { wy + wh - h - margin } else { wy + margin };
    }
    let x = x.clamp(wx + margin, (wx + ww - w - margin).max(wx));
    let y = y.clamp(wy + margin.min(wh), (wy + wh - h - margin).max(wy));
    (x, y)
}

impl Mini {
    pub fn open(dir: &std::path::Path, anchor: Option<(i32, i32)>, on_lost_focus: impl Fn() + 'static) -> Result<Mini, String> {
        crate::os::next_window(1);
        let win = MiniPlayer::new().map_err(|e| e.to_string())?;
        let scale = win.window().scale_factor();
        // last size the user gave it (clamped to the window's own min/max), else the small player
        let (pw, ph) = load_size(dir)
            .map(|(w, h)| (w.clamp((300.0 * scale) as i32, (520.0 * scale) as i32), h.clamp((112.0 * scale) as i32, (640.0 * scale) as i32)))
            .unwrap_or(((W * scale).round() as i32, (H * scale).round() as i32));
        win.window().set_size(slint::PhysicalSize::new(pw as u32, ph as u32));
        let (x, y) = place(dir, anchor, pw, ph);
        win.window().set_position(slint::PhysicalPosition::new(x, y));
        win.show().map_err(|e| e.to_string())?;
        crate::os::mini_shown(&win, x, y, pw, ph);
        let m = Mini { win, timer: Timer::default(), grab: Cell::new(None) };
        log("mini", json!({ "open": true, "x": x, "y": y, "w": pw, "h": ph, "anchor": anchor, "saved": load_pos(dir).is_some() }));
        // Focus watch (200 ms, only while open): closes once another window takes the focus.
        crate::os::mini_focus_watch(&m.timer, &m.win, on_lost_focus);
        Ok(m)
    }

    /// Press on the cover / title starts a move (followed by `resize(0)` on every mouse move).
    pub fn drag(&self) {
        self.resize(2);
    }

    /// Edge resize done by hand (a frameless window does not size well through the native loop):
    /// `edge` > 0 starts (HTLEFT..HTBOTTOMRIGHT codes), 0 follows the cursor, -1 ends.
    pub fn resize(&self, edge: i32) {
        let pt = crate::os::cursor_pos();
        if edge > 0 {
            let p = self.win.window().position();
            let sz = self.win.window().size();
            self.grab.set(Some((edge, pt, (p.x, p.y, sz.width as i32, sz.height as i32))));
            return;
        }
        if edge < 0 {
            self.grab.set(None);
            return;
        }
        let Some((e, (cx, cy), (x, y, w, h))) = self.grab.get() else { return };
        let (dx, dy) = (pt.0 - cx, pt.1 - cy);
        if e == 2 {
            self.win.window().set_position(slint::PhysicalPosition::new(x + dx, y + dy));
            return;
        }
        let k = self.win.window().scale_factor();
        let (minw, maxw, minh, maxh) = ((300.0 * k) as i32, (520.0 * k) as i32, (112.0 * k) as i32, (640.0 * k) as i32);
        let left = matches!(e, 10 | 13 | 16);
        let right = matches!(e, 11 | 14 | 17);
        let top = matches!(e, 12 | 13 | 14);
        let bottom = matches!(e, 15 | 16 | 17);
        let nw = if left { w - dx } else if right { w + dx } else { w }.clamp(minw, maxw);
        let nh = if top { h - dy } else if bottom { h + dy } else { h }.clamp(minh, maxh);
        // the opposite edge stays put
        let nx = if left { x + w - nw } else { x };
        let ny = if top { y + h - nh } else { y };
        self.win.window().set_position(slint::PhysicalPosition::new(nx, ny));
        self.win.window().set_size(slint::PhysicalSize::new(nw as u32, nh as u32));
    }

    /// Saves the spot (left, bottom) and the size for the next time.
    pub fn save_pos(&self, dir: &std::path::Path) {
        let p = self.win.window().position();
        let s = self.win.window().size();
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(pos_path(dir), format!("{},{},b,{},{}", p.x, p.y + s.height as i32, s.width, s.height));
    }
}

impl Drop for Mini {
    fn drop(&mut self) {
        self.timer.stop();
        let _ = self.win.hide();
    }
}
