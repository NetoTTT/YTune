// Tray mini player window (320x112, like YTune Lite's popup). Created on demand and dropped when it
// closes, so it costs nothing while hidden. It closes when it loses focus (after having had it), and
// its spot is saved bottom-anchored in physical pixels so it stays glued to the taskbar side.
use crate::log::log;
use crate::MiniPlayer;
use serde_json::json;
use slint::{ComponentHandle, Timer, TimerMode};
use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::*;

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

/// Work area (physical) of the monitor that contains the point (or the primary one).
pub fn work_area(x: i32, y: i32) -> (i32, i32, i32, i32) {
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(m, &mut mi).as_bool() {
            let r = mi.rcWork;
            (r.left, r.top, r.right - r.left, r.bottom - r.top)
        } else {
            (0, 0, 1920, 1040)
        }
    }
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
            let (wx, wy, ww, wh) = work_area(0, 0);
            (wx + ww - w - margin, wy + wh - h - margin, wx + ww - 1, wy + wh - 1)
        }
    };
    let (wx, wy, ww, wh) = work_area(ax, ay);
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
        if let Some(h) = crate::player::hwnd_of(win.window()) {
            unsafe {
                // No taskbar button (tool window), then bring it to the front with the focus.
                let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
                SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_TOOLWINDOW.0 as isize);
                let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, pw, ph, SWP_FRAMECHANGED | SWP_SHOWWINDOW);
                let _ = SetForegroundWindow(h);
            }
        }
        let m = Mini { win, timer: Timer::default(), grab: Cell::new(None) };
        log("mini", json!({ "open": true, "x": x, "y": y, "w": pw, "h": ph, "anchor": anchor, "saved": load_pos(dir).is_some() }));
        // Focus watch (200 ms, only while open): closes once another window takes the focus.
        let weak = m.win.as_weak();
        let had2 = Cell::new(false);
        let was_down = Cell::new(true);   // a press already held when it opens (the tray click) does not count
        m.timer.start(TimerMode::Repeated, Duration::from_millis(200), move || {
            let Some(w) = weak.upgrade() else { return };
            let Some(h) = crate::player::hwnd_of(w.window()) else { return };
            let fg = unsafe { GetForegroundWindow() };
            if fg == h {
                had2.set(true);
            } else if had2.get() {
                on_lost_focus();
                return;
            }
            // a mouse press outside the popup also closes it (it may never have had the focus)
            let (down, inside) = unsafe {
                use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
                let down = (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0 || (GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16 & 0x8000) != 0;
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let mut r = windows::Win32::Foundation::RECT::default();
                let _ = GetWindowRect(h, &mut r);
                (down, pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom)
            };
            let pressed_now = down && !was_down.get();
            was_down.set(down);
            if pressed_now && !inside {
                on_lost_focus();
            }
        });
        Ok(m)
    }

    pub fn hwnd(&self) -> Option<HWND> {
        crate::player::hwnd_of(self.win.window())
    }

    /// Press on the cover / title starts a move (followed by `resize(0)` on every mouse move).
    pub fn drag(&self) {
        self.resize(2);
    }

    /// Edge resize done by hand (a frameless window does not size well through the native loop):
    /// `edge` > 0 starts (HTLEFT..HTBOTTOMRIGHT codes), 0 follows the cursor, -1 ends.
    pub fn resize(&self, edge: i32) {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        if edge > 0 {
            let p = self.win.window().position();
            let sz = self.win.window().size();
            self.grab.set(Some((edge, (pt.x, pt.y), (p.x, p.y, sz.width as i32, sz.height as i32))));
            return;
        }
        if edge < 0 {
            self.grab.set(None);
            return;
        }
        let Some((e, (cx, cy), (x, y, w, h))) = self.grab.get() else { return };
        let (dx, dy) = (pt.x - cx, pt.y - cy);
        if e == 2 {
            // move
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
