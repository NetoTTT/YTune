// Global shortcuts: the actions, key combinations and key names shared by every platform. Registering
// them is per platform (windows/hotkeys.rs, linux/hotkeys.rs), re-exported here under the same names.
pub use crate::os::hotkeys::{apply, is_free, on_press, supported, taken_by_desktop, DEFAULTS};

pub const ACTIONS: [&str; 4] = ["toggle", "next", "prev", "like"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Combo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub vk: u32,
}

impl Combo {
    pub(crate) const fn ca(vk: u32) -> Self {
        Combo { ctrl: true, alt: true, shift: false, vk }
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
