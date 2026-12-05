// X11 helpers for the Linux build: the focused window, the pointer and its buttons, input idle time,
// taskbar hints for popups, and global shortcuts (XGrabKey on a thread with its own connection).
// Everything degrades to "unknown" when there is no X server (a Wayland session without XWayland).
use crate::hotkeys::{Combo, ACTIONS};
use std::cell::RefCell;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, ConnectionExt as _, GrabMode, ModMask};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

thread_local! {
    /// UI-thread connection (opened on first use) and its default root window.
    static CONN: RefCell<Option<Option<(RustConnection, u32)>>> = const { RefCell::new(None) };
}

fn with_conn<T>(f: impl FnOnce(&RustConnection, u32) -> Option<T>) -> Option<T> {
    CONN.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_none() {
            *c = Some(x11rb::connect(None).ok().map(|(cn, s)| {
                let root = cn.setup().roots[s].root;
                (cn, root)
            }));
        }
        let (cn, root) = c.as_ref()?.as_ref()?;
        f(cn, *root)
    })
}

/// Window that has the keyboard focus (None without X or when nothing has it).
pub fn focus() -> Option<u32> {
    with_conn(|c, _| c.get_input_focus().ok()?.reply().ok().map(|r| r.focus).filter(|w| *w > 1))
}

/// Pointer position on the root window (physical pixels) and whether the left or right button is down.
pub fn pointer() -> Option<(i32, i32, bool)> {
    with_conn(|c, root| {
        let r = c.query_pointer(root).ok()?.reply().ok()?;
        let m = u16::from(r.mask);
        let down = m & (u16::from(xproto::KeyButMask::BUTTON1) | u16::from(xproto::KeyButMask::BUTTON3)) != 0;
        Some((r.root_x as i32, r.root_y as i32, down))
    })
}

/// Window rectangle on the root window (x, y, w, h), physical pixels.
pub fn rect(win: u32) -> Option<(i32, i32, i32, i32)> {
    with_conn(|c, root| {
        let g = c.get_geometry(win).ok()?.reply().ok()?;
        let t = c.translate_coordinates(win, root, 0, 0).ok()?.reply().ok()?;
        Some((t.dst_x as i32, t.dst_y as i32, g.width as i32, g.height as i32))
    })
}

/// Milliseconds since the last physical input (MIT-SCREEN-SAVER), if the server has the extension.
pub fn idle_ms() -> Option<u64> {
    use x11rb::protocol::screensaver::ConnectionExt as _;
    with_conn(|c, root| c.screensaver_query_info(root).ok()?.reply().ok().map(|r| r.ms_since_user_input as u64))
}

fn atom(c: &RustConnection, name: &str) -> Option<u32> {
    c.intern_atom(false, name.as_bytes()).ok()?.reply().ok().map(|r| r.atom)
}

/// Popup hints: no taskbar / pager entry and kept above (EWMH _NET_WM_STATE). The property is set
/// for a window not mapped yet and the request is sent for a mapped one; call again once it is mapped.
pub fn popup_hints(win: u32) {
    with_conn(|c, root| {
        let state = atom(c, "_NET_WM_STATE")?;
        let want: Vec<u32> = ["_NET_WM_STATE_SKIP_TASKBAR", "_NET_WM_STATE_SKIP_PAGER", "_NET_WM_STATE_ABOVE"].iter().filter_map(|n| atom(c, n)).collect();
        let attrs = c.get_window_attributes(win).ok()?.reply().ok()?;
        if attrs.map_state == xproto::MapState::UNMAPPED {
            c.change_property32(xproto::PropMode::APPEND, win, state, xproto::AtomEnum::ATOM, &want).ok()?;
            return c.flush().ok();
        }
        for name in ["_NET_WM_STATE_SKIP_TASKBAR", "_NET_WM_STATE_SKIP_PAGER", "_NET_WM_STATE_ABOVE"] {
            let a = atom(c, name)?;
            let ev = xproto::ClientMessageEvent::new(32, win, state, [1, a, 0, 1, 0]);
            let mask = xproto::EventMask::SUBSTRUCTURE_REDIRECT | xproto::EventMask::SUBSTRUCTURE_NOTIFY;
            c.send_event(false, root, mask, ev).ok()?;
        }
        c.flush().ok()
    });
}

/// Asks the window manager to give the focus to the window (_NET_ACTIVE_WINDOW). Sent as a pager
/// request: focus-stealing prevention drops plain application requests made without a user timestamp
/// (the popup opens from a tray click that reached us over D-Bus, not from an X event).
pub fn activate(win: u32) {
    with_conn(|c, root| {
        let a = atom(c, "_NET_ACTIVE_WINDOW")?;
        let ev = xproto::ClientMessageEvent::new(32, win, a, [2, x11rb::CURRENT_TIME, 0, 0, 0]);
        let mask = xproto::EventMask::SUBSTRUCTURE_REDIRECT | xproto::EventMask::SUBSTRUCTURE_NOTIFY;
        c.send_event(false, root, mask, ev).ok()?;
        c.flush().ok()
    });
}

// ---------------- global shortcuts ----------------

/// X keysym for a Windows virtual key as used by `Combo` (see hotkeys::vk_of).
fn keysym(vk: u32) -> Option<u32> {
    Some(match vk {
        0x41..=0x5A => vk + 0x20, // letters: lowercase keysyms
        0x30..=0x39 | 0x20 => vk,
        0x25 => 0xFF51, // Left
        0x26 => 0xFF52,
        0x27 => 0xFF53,
        0x28 => 0xFF54,
        0x24 => 0xFF50, // Home
        0x23 => 0xFF57, // End
        0x21 => 0xFF55, // PageUp
        0x22 => 0xFF56,
        0x2D => 0xFF63, // Insert
        0x2E => 0xFFFF, // Delete
        0x70..=0x87 => 0xFFBE + (vk - 0x70), // F1-F24
        _ => return None,
    })
}

fn keycode(c: &RustConnection, sym: u32) -> Option<u8> {
    let s = c.setup();
    let (min, max) = (s.min_keycode, s.max_keycode);
    let m = c.get_keyboard_mapping(min, max - min + 1).ok()?.reply().ok()?;
    let per = m.keysyms_per_keycode as usize;
    m.keysyms.chunks(per.max(1)).position(|k| k.contains(&sym)).map(|i| min + i as u8)
}

fn mods(k: &Combo) -> u16 {
    let mut m = 0u16;
    if k.ctrl { m |= u16::from(ModMask::CONTROL); }
    if k.alt { m |= u16::from(ModMask::M1); }
    if k.shift { m |= u16::from(ModMask::SHIFT); }
    m
}

/// Lock-key variants grabbed with every combination (Caps Lock, Num Lock), so they do not block it.
const LOCKS: [u16; 4] = [0, 0x02, 0x10, 0x12];

/// Grabs the combination (every lock variant); false (and nothing left grabbed) when another client
/// holds it.
fn grab(c: &RustConnection, root: u32, k: &Combo) -> bool {
    let Some(code) = keysym(k.vk).and_then(|s| keycode(c, s)) else { return false };
    let m = mods(k);
    for (i, l) in LOCKS.iter().enumerate() {
        let ok = c.grab_key(false, root, ModMask::from(m | l), code, GrabMode::ASYNC, GrabMode::ASYNC).map(|ck| ck.check().is_ok()).unwrap_or(false);
        if !ok {
            for l in &LOCKS[..i] {
                let _ = c.ungrab_key(code, root, ModMask::from(m | l));
            }
            let _ = c.flush();
            return false;
        }
    }
    true
}

fn ungrab(c: &RustConnection, root: u32, k: &Combo) {
    if let Some(code) = keysym(k.vk).and_then(|s| keycode(c, s)) {
        for l in LOCKS {
            let _ = c.ungrab_key(code, root, ModMask::from(mods(k) | l));
        }
        let _ = c.flush();
    }
}

enum Cmd {
    Apply(bool, [Combo; 4]),
    Probe(Combo, usize, Sender<bool>),
}

static TX: Mutex<Option<Sender<Cmd>>> = Mutex::new(None);
static HANDLER: std::sync::OnceLock<Box<dyn Fn(&'static str) + Send + Sync>> = std::sync::OnceLock::new();

pub fn on_press(f: impl Fn(&'static str) + Send + Sync + 'static) {
    let _ = HANDLER.set(Box::new(f));
}

fn send(c: Cmd) -> bool {
    let mut g = TX.lock().unwrap();
    if g.is_none() {
        let Ok((cn, s)) = x11rb::connect(None) else { return false };
        let root = cn.setup().roots[s].root;
        let (tx, rx) = channel();
        std::thread::Builder::new().name("hotkeys".into()).spawn(move || run(cn, root, rx)).ok();
        *g = Some(tx);
    }
    g.as_ref().map(|t| t.send(c).is_ok()).unwrap_or(false)
}

/// False in a Wayland session: X grabs (through XWayland) only see keys typed into X windows, so
/// global shortcuts are off there.
pub fn supported() -> bool {
    let wayland = std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
        || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    !wayland && std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
}

pub fn apply(on: bool, keys: [Combo; 4]) {
    if !supported() || !send(Cmd::Apply(on, keys)) {
        crate::log::log("hotkeys", serde_json::json!({ "on": on, "taken": [], "supported": false }));
    }
}

pub fn is_free(c: Combo, skip: usize) -> bool {
    if !supported() {
        return true;
    }
    let (tx, rx) = channel();
    if !send(Cmd::Probe(c, skip, tx)) {
        return true;
    }
    rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

fn run(c: RustConnection, root: u32, rx: Receiver<Cmd>) {
    let mut held: [Option<Combo>; 4] = [None; 4];
    let mut codes: [Option<u8>; 4] = [None; 4];
    let mut last: Option<(usize, Instant)> = None;
    let relevant = u16::from(ModMask::CONTROL) | u16::from(ModMask::M1) | u16::from(ModMask::SHIFT);
    loop {
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(Cmd::Apply(on, keys)) => {
                let mut taken = Vec::new();
                // the window manager's own bindings are not X grabs: never take those
                let desk = if on { crate::desktop_keys::bindings() } else { Vec::new() };
                for i in 0..4 {
                    let want = on.then_some(keys[i]);
                    if held[i] == want {
                        continue;
                    }
                    if let Some(k) = held[i].take() {
                        ungrab(&c, root, &k);
                        codes[i] = None;
                    }
                    if let Some(k) = want {
                        if desk.contains(&k) {
                            taken.push(ACTIONS[i]);
                        } else if grab(&c, root, &k) {
                            held[i] = Some(k);
                            codes[i] = keysym(k.vk).and_then(|s| keycode(&c, s));
                        } else {
                            taken.push(ACTIONS[i]);
                        }
                    }
                }
                let _ = c.flush();
                crate::log::log("hotkeys", serde_json::json!({ "on": on, "taken": taken, "x11": true }));
            }
            Ok(Cmd::Probe(k, skip, reply)) => {
                // our own other slot holding it counts as taken (X lets one client grab twice)
                let free = if held[skip] == Some(k) {
                    true
                } else if held.contains(&Some(k)) {
                    false
                } else if grab(&c, root, &k) {
                    ungrab(&c, root, &k);
                    true
                } else {
                    false
                };
                let _ = reply.send(free);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
        while let Ok(Some(ev)) = c.poll_for_event() {
            if let Event::KeyPress(e) = ev {
                let st = u16::from(e.state) & relevant;
                let hit = (0..4).find(|&i| codes[i] == Some(e.detail) && held[i].map(|k| mods(&k)) == Some(st));
                if let Some(i) = hit {
                    // key repeat while held: one action per press
                    if last.is_some_and(|(j, t)| j == i && t.elapsed() < Duration::from_millis(350)) {
                        last = Some((i, Instant::now()));
                        continue;
                    }
                    last = Some((i, Instant::now()));
                    if let Some(h) = HANDLER.get() {
                        h(ACTIONS[i]);
                    }
                }
            }
        }
    }
}
