// Linux: X11 key grabs (x11.rs); without an X server nothing is registered and every combination
// reads as free.
use crate::hotkeys::Combo;

/// Ctrl+Alt+Space, Ctrl+Alt+PgDn, Ctrl+Alt+PgUp, Ctrl+Alt+K: Linux desktops use Ctrl+Alt+arrows for
/// workspaces and Ctrl+Alt+L to lock the screen.
pub const DEFAULTS: [Combo; 4] = [Combo::ca(0x20), Combo::ca(0x22), Combo::ca(0x21), Combo::ca(b'K' as u32)];

pub use super::desktop_keys::taken_by_desktop;
pub use super::x11::{apply, is_free, on_press, supported};
