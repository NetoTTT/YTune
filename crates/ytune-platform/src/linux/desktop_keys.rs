// Shortcuts the desktop itself owns. Cinnamon, GNOME and KDE handle their bindings in the window
// manager, which an X grab test does not see, so they are read from the desktop's settings instead:
// gsettings key bindings (Cinnamon, GNOME, MATE) and kglobalshortcutsrc (KDE).
use crate::hotkeys::Combo;

const SCHEMAS: [&str; 7] = [
    "org.cinnamon.desktop.keybindings.wm",
    "org.cinnamon.desktop.keybindings.media-keys",
    "org.gnome.desktop.wm.keybindings",
    "org.gnome.settings-daemon.plugins.media-keys",
    "org.gnome.shell.keybindings",
    "org.gnome.mutter.keybindings",
    "org.mate.Marco.global-keybindings",
];

/// Windows virtual key (as in `Combo`) of an X/GTK/Qt key name.
fn vk(name: &str) -> Option<u32> {
    let n = name.to_ascii_lowercase();
    let mut ch = n.chars();
    if let (Some(c), None) = (ch.next(), ch.next()) {
        return match c {
            'a'..='z' => Some(c.to_ascii_uppercase() as u32),
            '0'..='9' => Some(c as u32),
            _ => None,
        };
    }
    Some(match n.as_str() {
        "space" => 0x20,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "home" => 0x24,
        "end" => 0x23,
        "page_up" | "prior" | "pgup" | "pageup" => 0x21,
        "page_down" | "next" | "pgdown" | "pagedown" | "pgdn" => 0x22,
        "insert" | "ins" => 0x2D,
        "delete" | "del" => 0x2E,
        _ => {
            let f: u32 = n.strip_prefix('f')?.parse().ok()?;
            if !(1..=12).contains(&f) {
                return None;
            }
            0x6F + f
        }
    })
}

/// "<Control><Alt>Left" (GTK accelerator). Combinations with Super never match ours.
fn parse_gtk(a: &str) -> Option<Combo> {
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    let mut rest = a.trim();
    while let Some(r) = rest.strip_prefix('<') {
        let (m, after) = r.split_once('>')?;
        match m.to_ascii_lowercase().as_str() {
            "control" | "primary" | "ctrl" => ctrl = true,
            "alt" | "mod1" => alt = true,
            "shift" => shift = true,
            _ => return None,
        }
        rest = after;
    }
    Some(Combo { ctrl, alt, shift, vk: vk(rest)? })
}

/// "Ctrl+Alt+L" (Qt key sequence).
fn parse_qt(a: &str) -> Option<Combo> {
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    let parts: Vec<&str> = a.trim().split('+').collect();
    let (key, mods) = parts.split_last()?;
    for m in mods {
        match m.to_ascii_lowercase().as_str() {
            "ctrl" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            _ => return None,
        }
    }
    Some(Combo { ctrl, alt, shift, vk: vk(key)? })
}

/// Every combination bound by the desktop (empty when none of the known desktops is found).
pub fn bindings() -> Vec<Combo> {
    let mut out = Vec::new();
    for schema in SCHEMAS {
        let Ok(o) = std::process::Command::new("gsettings").args(["list-recursively", schema]).stderr(std::process::Stdio::null()).output() else {
            break; // no gsettings at all
        };
        // "schema key ['<Control><Alt>Left', '<Alt>F1']" or "schema key '<Control><Alt>l'"
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            for (i, q) in line.split('\'').enumerate() {
                if i % 2 == 1 {
                    out.extend(parse_gtk(q));
                }
            }
        }
    }
    let config = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")));
    if let Some(Ok(kde)) = config.map(|h| std::fs::read_to_string(h.join("kglobalshortcutsrc"))) {
        // action=Current\tAlternate,Default,Description
        for line in kde.lines() {
            let Some((_, v)) = line.split_once('=') else { continue };
            let current = v.split(',').next().unwrap_or("");
            out.extend(current.split('\t').filter_map(parse_qt));
        }
    }
    out
}

/// True when the desktop already uses this combination.
pub fn taken_by_desktop(c: Combo) -> bool {
    bindings().contains(&c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert_eq!(parse_gtk("<Control><Alt>Left"), Some(Combo { ctrl: true, alt: true, shift: false, vk: 0x25 }));
        assert_eq!(parse_gtk("<Primary><Alt>l"), Some(Combo { ctrl: true, alt: true, shift: false, vk: b'L' as u32 }));
        assert_eq!(parse_gtk("<Super>l"), None);
        assert_eq!(parse_gtk("XF86ScreenSaver"), None);
        assert_eq!(parse_qt("Ctrl+Alt+PgDown"), Some(Combo { ctrl: true, alt: true, shift: false, vk: 0x22 }));
        assert_eq!(parse_qt("Meta+L"), None);
    }
}
