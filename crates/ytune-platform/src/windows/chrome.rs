// Main window without the Windows title bar, keeping the native frame behaviour (resize from the
// edges, Snap, minimize/maximize animations): WM_NCCALCSIZE gives the whole window to the client
// area and WM_NCHITTEST answers the resize edges. The app draws its own minimize / maximize / close
// buttons and the header moves the window (see `drag`).
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

static OLD: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    /// Title-bar rect in client pixels (x, w, h from the top), asked from the UI on each hit test.
    static DRAG: std::cell::RefCell<Option<Box<dyn Fn() -> (i32, i32, i32)>>> = std::cell::RefCell::new(None);
}

pub fn set_drag_area(f: impl Fn() -> (i32, i32, i32) + 'static) {
    DRAG.with(|d| *d.borrow_mut() = Some(Box::new(f)));
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let old: WNDPROC = std::mem::transmute(OLD.load(Ordering::Relaxed));
    match msg {
        WM_NCCALCSIZE if wp.0 != 0 => {
            // maximized windows hang over the screen edge by the frame size: pull the client back in
            if IsZoomed(h).as_bool() {
                let p = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
                let f = GetSystemMetrics(SM_CXSIZEFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER);
                let r = &mut p.rgrc[0];
                r.left += f;
                r.top += f;
                r.right -= f;
                r.bottom -= f;
            }
            LRESULT(0)
        }
        // header press (posted by `drag`): start Windows' move loop only if the button is still held
        // (a quick click must not leave the window glued to the cursor)
        WM_DRAG => {
            crate::log::log("win-drag-proc", serde_json::json!({}));
            use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, VK_LBUTTON};
            if GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000 != 0 {
                let _ = ReleaseCapture();
                return DefWindowProcW(h, WM_SYSCOMMAND, WPARAM((SC_MOVE | HTCAPTION) as usize), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let x = (lp.0 & 0xffff) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xffff) as i16 as i32;
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            // empty header part: the title bar (move, Snap, double click maximizes), maximized too
            let (cx, cy) = (x - r.left, y - r.top);
            let in_drag = DRAG.with(|d| d.try_borrow().ok().and_then(|f| f.as_ref().map(|f| f())))
                .map(|(dx, dw, dh)| cx >= dx && cx < dx + dw && cy < dh)
                .unwrap_or(false);
            if IsZoomed(h).as_bool() {
                return LRESULT(if in_drag { HTCAPTION } else { HTCLIENT } as isize);
            }
            let b = 6 * windows::Win32::UI::HiDpi::GetDpiForWindow(h) as i32 / 96;
            let (l, t, rr, bb) = (x < r.left + b, y < r.top + b, x >= r.right - b, y >= r.bottom - b);
            // thin strip along the top (above the header controls): the native title bar
            let top_strip = y < r.top + 14 * windows::Win32::UI::HiDpi::GetDpiForWindow(h) as i32 / 96;
            let ht = match (l, t, rr, bb) {
                (true, true, _, _) => HTTOPLEFT,
                (_, true, true, _) => HTTOPRIGHT,
                (true, _, _, true) => HTBOTTOMLEFT,
                (_, _, true, true) => HTBOTTOMRIGHT,
                (true, ..) => HTLEFT,
                (_, true, ..) => HTTOP,
                (_, _, true, _) => HTRIGHT,
                (.., true) => HTBOTTOM,
                _ if top_strip || in_drag => HTCAPTION,
                _ => HTCLIENT,
            };
            LRESULT(ht as isize)
        }
        _ => CallWindowProcW(old, h, msg, wp, lp),
    }
}

/// Removes the title bar of the main window (once).
pub fn install(h: HWND) {
    if OLD.load(Ordering::Relaxed) != 0 {
        return;
    }
    unsafe {
        let prev = SetWindowLongPtrW(h, GWLP_WNDPROC, proc as *const () as usize as isize);
        OLD.store(prev, Ordering::Relaxed);
        let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

const WM_DRAG: u32 = WM_APP + 41;

/// Press on the header: Windows' own move loop (Snap, drag down from maximized), started from the
/// window procedure on the next message (not from inside Slint's event handler).
pub fn drag(h: HWND) {
    unsafe {
        let _ = PostMessageW(Some(h), WM_DRAG, WPARAM(0), LPARAM(0));
    }
}

/// Brings the window to the front with the focus.
pub fn activate(h: HWND) {
    unsafe {
        let _ = SetForegroundWindow(h);
    }
}
