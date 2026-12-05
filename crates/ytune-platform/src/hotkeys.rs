// Global shortcuts: RegisterHotKey on a thread of its own with a message loop, since the winit loop does
// not hand WM_HOTKEY to us. Keys must be registered and released by the thread that owns them, so every
// change is a command sent to that thread (and a new key is tried there, which is how a combination
// taken by another program or by Windows is found).
#[cfg(windows)]
use std::sync::mpsc::{channel, Sender};
#[cfg(windows)]
use std::sync::Mutex;
#[cfg(windows)]
use windows::Win32::Foundation::{LPARAM, WPARAM};
#[cfg(windows)]
use windows::Win32::System::Threading::GetCurrentThreadId;
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, PostThreadMessageW, MSG, WM_APP, WM_HOTKEY};

pub const ACTIONS: [&str; 4] = ["toggle", "next", "prev", "like"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Combo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub vk: u32,
}

impl Combo {
    const fn ca(vk: u32) -> Self {
        Combo { ctrl: true, alt: true, shift: false, vk }
    }
    #[cfg(windows)]
    fn mods(&self) -> HOT_KEY_MODIFIERS {
        let mut m = MOD_NOREPEAT;
        if self.ctrl { m |= MOD_CONTROL; }
        if self.alt { m |= MOD_ALT; }
        if self.shift { m |= MOD_SHIFT; }
        m
    }
    /// Key names for the keycaps ("Left"/"Right"/"Up"/"Down" are drawn as arrows).
    pub fn parts(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.ctrl { v.push("Ctrl".to_string()); }
        if self.alt { v.push("Alt".to_string()); }
        if self.shift { v.push("Shift".to_string()); }
        v.push(key_name(self.vk));
        v
    }
}

/// Ctrl+Alt+Space, Ctrl+Alt+Right, Ctrl+Alt+Left, Ctrl+Alt+L
#[cfg(windows)]
pub const DEFAULTS: [Combo; 4] = [Combo::ca(0x20), Combo::ca(0x27), Combo::ca(0x25), Combo::ca(b'L' as u32)];
/// Ctrl+Alt+Space, Ctrl+Alt+PgDn, Ctrl+Alt+PgUp, Ctrl+Alt+K: Linux desktops use Ctrl+Alt+arrows for
/// workspaces and Ctrl+Alt+L to lock the screen.
#[cfg(not(windows))]
pub const DEFAULTS: [Combo; 4] = [Combo::ca(0x20), Combo::ca(0x22), Combo::ca(0x21), Combo::ca(b'K' as u32)];

/// Windows virtual key from a Slint key event text (letters, digits, space, arrows, F1-F12, nav keys).
pub fn vk_of(text: &str) -> Option<u32> {
    let mut ch = text.chars();
    let c = ch.next()?;
    if ch.next().is_some() {
        return None;
    }
    Some(match c {
        'a'..='z' => c.to_ascii_uppercase() as u32,
        'A'..='Z' | '0'..='9' => c as u32,
        ' ' => 0x20,
        '\u{F702}' => 0x25,
        '\u{F700}' => 0x26,
        '\u{F703}' => 0x27,
        '\u{F701}' => 0x28,
        '\u{F729}' => 0x24, // Home
        '\u{F72B}' => 0x23, // End
        '\u{F72C}' => 0x21, // PageUp
        '\u{F72D}' => 0x22, // PageDown
        '\u{F727}' => 0x2D, // Insert
        '\u{7F}' => 0x2E,   // Delete
        '\u{F704}'..='\u{F70F}' => 0x70 + (c as u32 - 0xF704), // F1-F12
        _ => return None,
    })
}

pub fn key_name(vk: u32) -> String {
    match vk {
        0x20 => crate::i18n::tr("Espaço"),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "PgUp".into(),
        0x22 => "PgDn".into(),
        0x2D => "Ins".into(),
        0x2E => "Del".into(),
        0x70..=0x7B => format!("F{}", vk - 0x6F),
        _ => char::from_u32(vk).map(String::from).unwrap_or_default(),
    }
}

#[cfg(windows)]
enum Cmd {
    /// on/off with the four combinations
    Apply(bool, [Combo; 4]),
    /// Is this combination free in the system? (ignores our own slot `skip`)
    Probe(Combo, usize, Sender<bool>),
}

#[cfg(windows)]
static TX: Mutex<Option<(Sender<Cmd>, u32)>> = Mutex::new(None);
#[cfg(windows)]
/// Called with the action name when a shortcut is pressed, on the shortcut thread (see `on_press`).
static HANDLER: std::sync::OnceLock<Box<dyn Fn(&'static str) + Send + Sync>> = std::sync::OnceLock::new();

#[cfg(windows)]
/// What to do when a shortcut is pressed (set once, before `apply`). It runs on the shortcut thread,
/// so a UI has to hop to its own thread from there.
pub fn on_press(f: impl Fn(&'static str) + Send + Sync + 'static) {
    let _ = HANDLER.set(Box::new(f));
}
#[cfg(windows)]
const WM_WAKE: u32 = WM_APP + 1;

#[cfg(windows)]
fn send(c: Cmd) {
    let mut g = TX.lock().unwrap();
    if g.is_none() {
        let (tx, rx) = channel();
        let (rtx, rrx) = channel();
        std::thread::spawn(move || run(rx, rtx));
        let tid = rrx.recv().unwrap_or(0);
        *g = Some((tx, tid));
    }
    let (tx, tid) = g.as_ref().unwrap();
    let _ = tx.send(c);
    unsafe {
        let _ = PostThreadMessageW(*tid, WM_WAKE, WPARAM(0), LPARAM(0));
    }
}

#[cfg(windows)]
/// Turns the shortcuts on (with these combinations) or off.
pub fn apply(on: bool, keys: [Combo; 4]) {
    send(Cmd::Apply(on, keys));
}

#[cfg(windows)]
/// True when RegisterHotKey accepts the combination (nothing else in the system holds it).
/// Our own slot `skip` does not count as taken.
pub fn is_free(c: Combo, skip: usize) -> bool {
    let (tx, rx) = channel();
    send(Cmd::Probe(c, skip, tx));
    rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or(false)
}

#[cfg(windows)]
fn run(rx: std::sync::mpsc::Receiver<Cmd>, ready: Sender<u32>) {
    unsafe {
        let mut msg = MSG::default();
        // the thread's queue exists after a post to itself; then the id can be handed out
        let _ = PostThreadMessageW(GetCurrentThreadId(), WM_APP, WPARAM(0), LPARAM(0));
        let _ = ready.send(GetCurrentThreadId());
        let mut held: [Option<Combo>; 4] = [None; 4];
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_HOTKEY {
                if let Some(name) = ACTIONS.get((msg.wParam.0).wrapping_sub(1)) {
                    if let Some(h) = HANDLER.get() {
                        h(name);
                    }
                }
                continue;
            }
            while let Ok(c) = rx.try_recv() {
                match c {
                    Cmd::Apply(on, keys) => {
                        let mut taken = Vec::new();
                        for i in 0..4 {
                            let want = on.then_some(keys[i]);
                            if held[i] == want {
                                continue;
                            }
                            if held[i].take().is_some() {
                                let _ = UnregisterHotKey(None, i as i32 + 1);
                            }
                            if let Some(k) = want {
                                if RegisterHotKey(None, i as i32 + 1, k.mods(), k.vk).is_ok() {
                                    held[i] = Some(k);
                                } else {
                                    taken.push(ACTIONS[i]);
                                }
                            }
                        }
                        crate::log::log("hotkeys", serde_json::json!({ "on": on, "taken": taken }));
                    }
                    Cmd::Probe(k, skip, reply) => {
                        let free = if held[skip] == Some(k) {
                            true
                        } else if RegisterHotKey(None, 100, k.mods(), k.vk).is_ok() {
                            let _ = UnregisterHotKey(None, 100);
                            true
                        } else {
                            false
                        };
                        let _ = reply.send(free);
                    }
                }
            }
        }
    }
}

// Linux: X11 key grabs (linux/x11.rs); without an X server nothing is registered and every
// combination reads as free.
#[cfg(not(windows))]
pub use crate::x11::{apply, is_free, on_press, supported};
#[cfg(not(windows))]
pub use crate::desktop_keys::taken_by_desktop;

/// False where global shortcuts cannot work at all (on Linux, a Wayland session).
#[cfg(windows)]
pub fn supported() -> bool {
    true
}
