// Icon font setup: which terminal this is, whether the icon font is installed and drawn by it, and
// the edits that make it so (Windows Terminal / VS Code settings). The pure parts take their inputs
// (environment, file text) so they are tested without touching the machine; `probe` reads the real
// ones once at startup.
#![cfg_attr(not(windows), allow(dead_code))] // the Windows Terminal parts
use std::path::{Path, PathBuf};

pub const FONT_NAME: &str = "YTune TUI Icons";
/// Windows Terminal's own default face.
const WT_DEFAULT_FACE: &str = "Cascadia Mono";
/// The "YTune" profile of our fragment (a launcher shortcut with the font as fallback).
pub const PROFILE_GUID: &str = "{6f3a2c1e-7b4d-4e8a-9c21-5d7e0b3a9f10}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Term {
    WindowsTerminal,
    VsCode,
    Kitty,
    Konsole,
    WezTerm,
    ITerm,
    Alacritty,
    Vte,
    /// classic Windows console (no Windows Terminal)
    Conhost,
    /// the Linux text console
    LinuxConsole,
    Dumb,
    Other,
}

/// The terminal, from its environment variables. `windows`: running on Windows.
pub fn detect_terminal(env: &dyn Fn(&str) -> Option<String>, windows: bool) -> Term {
    let has = |k: &str| env(k).map(|v| !v.is_empty()).unwrap_or(false);
    let prog = env("TERM_PROGRAM").unwrap_or_default().to_ascii_lowercase();
    let term = env("TERM").unwrap_or_default().to_ascii_lowercase();
    // VS Code first: started from Windows Terminal it inherits WT_SESSION
    if prog == "vscode" {
        Term::VsCode
    } else if has("WT_SESSION") || has("WT_PROFILE_ID") {
        Term::WindowsTerminal
    } else if has("KITTY_WINDOW_ID") || term == "xterm-kitty" {
        Term::Kitty
    } else if has("KONSOLE_VERSION") {
        Term::Konsole
    } else if prog == "wezterm" {
        Term::WezTerm
    } else if prog == "iterm.app" {
        Term::ITerm
    } else if has("ALACRITTY_WINDOW_ID") || term == "alacritty" {
        Term::Alacritty
    } else if has("VTE_VERSION") {
        Term::Vte
    } else if term == "linux" {
        Term::LinuxConsole
    } else if term == "dumb" {
        Term::Dumb
    } else if windows && term.is_empty() {
        Term::Conhost
    } else {
        Term::Other
    }
}

/// Whether the terminal can draw the font's icons at all (basic ones start in Unicode, silently).
pub fn capable(t: Term, env: &dyn Fn(&str) -> Option<String>) -> bool {
    match t {
        Term::Conhost | Term::LinuxConsole | Term::Dumb => false,
        Term::Other => {
            let ct = env("COLORTERM").unwrap_or_default().to_ascii_lowercase();
            ct.contains("truecolor") || ct.contains("24bit") || env("TERM").unwrap_or_default().contains("256color")
        }
        _ => true,
    }
}

/// A comma separated font list contains the icon font.
pub fn face_has_font(face: &str) -> bool {
    face.split(',').any(|f| f.trim().trim_matches('\'').trim_matches('"').eq_ignore_ascii_case(FONT_NAME))
}

// ---------------- JSONC ----------------

/// `s` with comments and trailing commas blanked (same byte offsets, so spans found in it are
/// spans in `s`).
pub fn blank_jsonc(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    let blank = |out: &mut Vec<u8>, a: usize, z: usize| {
        for c in out.iter_mut().take(z).skip(a) {
            if *c != b'\n' && *c != b'\r' {
                *c = b' ';
            }
        }
    };
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let z = b[i..].iter().position(|c| *c == b'\n').map(|p| i + p).unwrap_or(b.len());
                blank(&mut out, i, z);
                i = z;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let z = s[i + 2..].find("*/").map(|p| i + 2 + p + 2).unwrap_or(b.len());
                blank(&mut out, i, z);
                i = z;
            }
            b',' => {
                // trailing comma: only blanks (and comments, already blanked or still ahead) before } or ]
                let mut j = i + 1;
                loop {
                    while j < b.len() && (b[j] as char).is_ascii_whitespace() {
                        j += 1;
                    }
                    if b.get(j) == Some(&b'/') && b.get(j + 1) == Some(&b'/') {
                        j = b[j..].iter().position(|c| *c == b'\n').map(|p| j + p).unwrap_or(b.len());
                    } else if b.get(j) == Some(&b'/') && b.get(j + 1) == Some(&b'*') {
                        j = s[j + 2..].find("*/").map(|p| j + 2 + p + 2).unwrap_or(b.len());
                    } else {
                        break;
                    }
                }
                if matches!(b.get(j), Some(b'}') | Some(b']')) {
                    out[i] = b' ';
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

/// A JSON value with its byte span; objects keep their members in order.
#[derive(Debug)]
pub enum Node {
    Obj(Vec<(String, Node)>, (usize, usize)),
    Arr(Vec<Node>, (usize, usize)),
    Str(String, (usize, usize)),
    Other((usize, usize)),
}

impl Node {
    pub fn span(&self) -> (usize, usize) {
        match self {
            Node::Obj(_, s) | Node::Arr(_, s) | Node::Str(_, s) | Node::Other(s) => *s,
        }
    }

    pub fn get(&self, k: &str) -> Option<&Node> {
        match self {
            Node::Obj(m, _) => m.iter().find(|(n, _)| n == k).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn str(&self) -> Option<&str> {
        match self {
            Node::Str(s, _) => Some(s),
            _ => None,
        }
    }
}

/// Parses JSONC (comments, trailing commas) keeping spans.
pub fn parse_jsonc(s: &str) -> Result<Node, String> {
    let t = blank_jsonc(s);
    let mut p = Parser { s: t.as_bytes(), i: 0, text: &t };
    let n = p.value()?;
    p.ws();
    if p.i != p.s.len() {
        return Err(format!("unexpected text at byte {}", p.i));
    }
    Ok(n)
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    text: &'a str,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && (self.s[self.i] as char).is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn value(&mut self) -> Result<Node, String> {
        self.ws();
        let a = self.i;
        match self.s.get(self.i) {
            Some(b'{') => {
                self.i += 1;
                let mut m = vec![];
                loop {
                    self.ws();
                    if self.s.get(self.i) == Some(&b'}') {
                        self.i += 1;
                        break;
                    }
                    let Node::Str(k, _) = self.value()? else { return Err(format!("key expected at {}", self.i)) };
                    self.ws();
                    if self.s.get(self.i) != Some(&b':') {
                        return Err(format!("':' expected at {}", self.i));
                    }
                    self.i += 1;
                    let v = self.value()?;
                    m.push((k, v));
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {}
                        _ => return Err(format!("',' or '}}' expected at {}", self.i)),
                    }
                }
                Ok(Node::Obj(m, (a, self.i)))
            }
            Some(b'[') => {
                self.i += 1;
                let mut v = vec![];
                loop {
                    self.ws();
                    if self.s.get(self.i) == Some(&b']') {
                        self.i += 1;
                        break;
                    }
                    v.push(self.value()?);
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {}
                        _ => return Err(format!("',' or ']' expected at {}", self.i)),
                    }
                }
                Ok(Node::Arr(v, (a, self.i)))
            }
            Some(b'"') => {
                self.i += 1;
                while self.i < self.s.len() && self.s[self.i] != b'"' {
                    self.i += if self.s[self.i] == b'\\' { 2 } else { 1 };
                }
                self.i += 1;
                let raw = self.text.get(a..self.i).ok_or("bad string")?;
                let v: String = serde_json::from_str(raw).map_err(|e| e.to_string())?;
                Ok(Node::Str(v, (a, self.i)))
            }
            Some(_) => {
                while self.i < self.s.len() && !matches!(self.s[self.i], b',' | b'}' | b']') && !(self.s[self.i] as char).is_ascii_whitespace() {
                    self.i += 1;
                }
                if self.i == a {
                    return Err(format!("value expected at {a}"));
                }
                Ok(Node::Other((a, self.i)))
            }
            None => Err("unexpected end".into()),
        }
    }
}

// ---------------- Windows Terminal ----------------

/// Windows Terminal's settings.json files that exist (packaged, Preview, unpackaged), under
/// %LOCALAPPDATA%.
pub fn wt_settings_paths(local: &Path) -> Vec<PathBuf> {
    [
        r"Packages\Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState\settings.json",
        r"Packages\Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe\LocalState\settings.json",
        r"Microsoft\Windows Terminal\settings.json",
    ]
    .iter()
    .map(|p| local.join(p))
    .filter(|p| p.is_file())
    .collect()
}

fn face_of(profile: &Node) -> Option<String> {
    profile.get("font").and_then(|f| f.get("face")).and_then(Node::str).or(profile.get("fontFace").and_then(Node::str)).map(String::from)
}

fn list_of(settings: &Node) -> Vec<&Node> {
    match settings.get("profiles") {
        Some(Node::Obj(..)) => match settings.get("profiles").and_then(|p| p.get("list")) {
            Some(Node::Arr(v, _)) => v.iter().collect(),
            _ => vec![],
        },
        Some(Node::Arr(v, _)) => v.iter().collect(),
        _ => vec![],
    }
}

/// The font face Windows Terminal uses for profile `guid`: the profile's own font.face, else
/// profiles.defaults, else our fragment's (for the YTune profile), else WT's default. Err when the
/// settings do not parse.
pub fn wt_profile_face(settings: &str, guid: Option<&str>, fragment_face: Option<&str>) -> Result<String, String> {
    let root = parse_jsonc(settings)?;
    let same = |p: &&Node| p.get("guid").and_then(Node::str).zip(guid).map(|(a, b)| a.eq_ignore_ascii_case(b.trim())).unwrap_or(false);
    if let Some(f) = list_of(&root).into_iter().find(same).and_then(face_of) {
        return Ok(f);
    }
    if let Some(f) = root.get("profiles").and_then(|p| p.get("defaults")).and_then(face_of) {
        return Ok(f);
    }
    if guid.map(|g| g.trim().eq_ignore_ascii_case(PROFILE_GUID)).unwrap_or(false) {
        if let Some(f) = fragment_face {
            return Ok(f.to_string());
        }
    }
    Ok(WT_DEFAULT_FACE.to_string())
}

/// One Windows Terminal profile's font, for the `--check-icons` report.
#[derive(Clone, Debug, PartialEq)]
pub struct WtProfileFont {
    pub name: String,
    pub guid: String,
    pub face: String,
    pub has_font: bool,
    pub is_default: bool,
    pub is_current: bool,
}

/// What a Windows Terminal settings.json says about the icon font, profile by profile.
#[derive(Clone, Debug, PartialEq)]
pub struct WtReport {
    /// profiles.defaults' face (None: not set there)
    pub defaults_face: Option<String>,
    /// default profile first, then the others in file order (hidden ones skipped unless default /
    /// current); the "YTune" fragment profile is added when the file does not list it
    pub profiles: Vec<WtProfileFont>,
    /// the current session's profile is in this file
    pub has_current: bool,
}

impl WtReport {
    pub fn default_ok(&self) -> Option<bool> {
        self.profiles.iter().find(|p| p.is_default).map(|p| p.has_font)
    }

    pub fn current_ok(&self) -> Option<bool> {
        self.profiles.iter().find(|p| p.is_current).map(|p| p.has_font)
    }
}

/// Reads every profile's effective font face from a Windows Terminal settings.json (JSONC).
/// `current`: WT_PROFILE_ID of this session; `fragment_face`: our fragment's face for the "YTune"
/// profile.
pub fn wt_report(settings: &str, current: Option<&str>, fragment_face: Option<&str>) -> Result<WtReport, String> {
    let root = parse_jsonc(settings)?;
    let blank = blank_jsonc(settings);
    let eq = |a: &str, b: Option<&str>| b.map(|b| a.trim().eq_ignore_ascii_case(b.trim())).unwrap_or(false);
    let default = root.get("defaultProfile").and_then(Node::str).map(String::from);
    let defaults_face = root.get("profiles").and_then(|p| p.get("defaults")).and_then(face_of);
    let mut profiles = vec![];
    let mut listed_ours = false;
    for p in list_of(&root) {
        let guid = p.get("guid").and_then(Node::str).unwrap_or("").to_string();
        let name = p.get("name").and_then(Node::str).unwrap_or("").to_string();
        if guid.is_empty() && name.is_empty() {
            continue;
        }
        listed_ours |= eq(&guid, Some(PROFILE_GUID));
        // defaultProfile is a guid, or (older files) a name
        let is_default = default.as_deref().map(|d| (!guid.is_empty() && eq(&guid, Some(d))) || eq(&name, Some(d))).unwrap_or(false);
        let is_current = !guid.is_empty() && eq(&guid, current);
        let hidden = p.get("hidden").map(|h| {
            let (a, b) = h.span();
            blank.get(a..b).map(|s| s.trim() == "true").unwrap_or(false)
        });
        if hidden == Some(true) && !is_default && !is_current {
            continue;
        }
        let face = wt_profile_face(settings, (!guid.is_empty()).then_some(guid.as_str()), fragment_face)?;
        let face = if guid.is_empty() { face_of(p).or(defaults_face.clone()).unwrap_or(WT_DEFAULT_FACE.to_string()) } else { face };
        profiles.push(WtProfileFont { has_font: face_has_font(&face), name, guid, face, is_default, is_current });
    }
    if !listed_ours {
        if let Some(f) = fragment_face {
            let face = defaults_face.clone().filter(|d| face_has_font(d)).unwrap_or(f.to_string());
            profiles.push(WtProfileFont {
                name: "YTune".into(),
                guid: PROFILE_GUID.into(),
                has_font: face_has_font(&face),
                face,
                is_default: eq(PROFILE_GUID, default.as_deref()),
                is_current: eq(PROFILE_GUID, current),
            });
        }
    }
    profiles.sort_by_key(|p| !p.is_default);
    let has_current = profiles.iter().any(|p| p.is_current);
    Ok(WtReport { defaults_face, profiles, has_current })
}

pub const FIX_ALL_PROFILES: &str = "ytune-tui --install-icons --wt-all-profiles";

/// The report as text lines ((line, ok) pairs, then advice lines). `in_wt`: this session runs in
/// Windows Terminal.
pub fn wt_report_lines(label: &str, r: &WtReport, in_wt: bool) -> (Vec<(String, bool)>, Vec<String>) {
    let mut lines = vec![];
    match &r.defaults_face {
        Some(f) => lines.push((format!("{label}: profiles.defaults font: {f}"), face_has_font(f))),
        None => lines.push((format!("{label}: profiles.defaults has no font (profiles use {WT_DEFAULT_FACE} unless they set one)"), false)),
    }
    for p in &r.profiles {
        let mut tags = vec![];
        if p.is_default {
            tags.push("default");
        }
        if p.is_current {
            tags.push("this window");
        }
        let tags = if tags.is_empty() { String::new() } else { format!(" ({})", tags.join(", ")) };
        let name = if p.name.is_empty() { p.guid.as_str() } else { p.name.as_str() };
        let verdict = if p.has_font { "icons" } else { "NO icons" };
        lines.push((format!("{label}: profile \"{name}\"{tags}: {} -> {verdict}", p.face), p.has_font));
    }
    let mut advice = vec![];
    let fix = format!("Fix: run  {FIX_ALL_PROFILES}  (adds the font to every profile, a backup of settings.json is kept), then reopen Windows Terminal; or open the \"YTune\" profile from the Windows Terminal menu.");
    let cur = r.current_ok();
    let def = r.default_ok();
    if in_wt && cur == Some(false) {
        advice.push("This window's Windows Terminal profile does NOT use the icon font: icons will show as boxes here.".to_string());
    }
    if def == Some(false) {
        advice.push("Your default Windows Terminal profile does NOT use the icon font: new tabs and windows will show boxes.".to_string());
    }
    if !advice.is_empty() {
        advice.push(fix);
    }
    (lines, advice)
}

fn quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

fn with_font(face: &str) -> String {
    format!("{}, {FONT_NAME}", face.trim().trim_end_matches(','))
}

/// Edits (byte span, replacement), applied from the end.
fn apply(text: &str, mut edits: Vec<((usize, usize), String)>) -> String {
    edits.sort_by_key(|e| std::cmp::Reverse(e.0 .0));
    let mut out = text.to_string();
    for ((a, z), r) in edits {
        out.replace_range(a..z, &r);
    }
    out
}

/// Adds the icon font after the user's font in profiles.defaults and in every profile that sets its
/// own face, as small text edits (comments and layout stay). Ok(None): nothing to change.
pub fn patch_wt(text: &str) -> Result<Option<String>, String> {
    let root = parse_jsonc(text)?;
    let profiles = root.get("profiles").ok_or("no \"profiles\" in settings.json")?;
    let Node::Obj(..) = profiles else {
        return Err("old settings format (profiles is a list): add the font by hand".into());
    };
    let mut edits = vec![];
    // a face string: append the font unless it is there
    let mut face_edit = |n: &Node| {
        if let Node::Str(f, span) = n {
            if !face_has_font(f) {
                edits.push((*span, quote(&with_font(f))));
            }
        }
    };
    for p in list_of(&root) {
        if let Some(n) = p.get("font").and_then(|f| f.get("face")) {
            face_edit(n);
        }
        if let Some(n) = p.get("fontFace") {
            face_edit(n);
        }
    }
    let defaults = profiles.get("defaults");
    match defaults {
        Some(d @ Node::Obj(..)) => match (d.get("font"), d.get("fontFace")) {
            (Some(f @ Node::Obj(..)), _) => match f.get("face") {
                Some(n) => face_edit(n),
                None => {
                    let a = f.span().0 + 1;
                    edits.push(((a, a), format!(" \"face\": {},", quote(&with_font(WT_DEFAULT_FACE)))));
                }
            },
            (_, Some(n)) => face_edit(n),
            _ => {
                let a = d.span().0 + 1;
                edits.push(((a, a), format!(" \"font\": {{ \"face\": {} }},", quote(&with_font(WT_DEFAULT_FACE)))));
            }
        },
        Some(_) => return Err("profiles.defaults is not an object".into()),
        None => {
            let a = profiles.span().0 + 1;
            edits.push(((a, a), format!(" \"defaults\": {{ \"font\": {{ \"face\": {} }} }},", quote(&with_font(WT_DEFAULT_FACE)))));
        }
    }
    if edits.is_empty() {
        return Ok(None);
    }
    let out = apply(text, edits);
    // never write something Windows Terminal would not read
    parse_jsonc(&out).map_err(|e| format!("edit check failed: {e}"))?;
    Ok(Some(out))
}

/// VS Code: terminal.integrated.fontFamily gets the font after the user's (when not set: after the
/// editor's font family, or VS Code's own default "Consolas, 'Courier New', monospace").
pub fn patch_vscode(text: &str) -> Result<Option<String>, String> {
    let text_or = if text.trim().is_empty() { "{}" } else { text };
    let root = parse_jsonc(text_or)?;
    let Node::Obj(..) = root else { return Err("settings.json is not an object".into()) };
    let edit = match root.get("terminal.integrated.fontFamily") {
        Some(Node::Str(f, span)) if !face_has_font(f) => (*span, quote(&with_font(f))),
        Some(_) => return Ok(None),
        None => {
            let base = root.get("editor.fontFamily").and_then(Node::str).unwrap_or("Consolas, 'Courier New', monospace");
            let a = root.span().0 + 1;
            let comma = if matches!(&root, Node::Obj(m, _) if m.is_empty()) { "" } else { "," };
            ((a, a), format!("\n  \"terminal.integrated.fontFamily\": {}{comma}", quote(&with_font(base))))
        }
    };
    let out = apply(text_or, vec![edit]);
    parse_jsonc(&out).map_err(|e| format!("edit check failed: {e}"))?;
    Ok(Some(out))
}

/// The terminal font VS Code uses (None: not set, or no settings file).
pub fn vscode_face(text: &str) -> Option<String> {
    parse_jsonc(text).ok()?.get("terminal.integrated.fontFamily").and_then(Node::str).map(String::from)
}

/// VS Code's user settings.json, when it exists.
pub fn vscode_settings_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let p = PathBuf::from(std::env::var("APPDATA").ok()?).join(r"Code\User\settings.json");
    #[cfg(not(windows))]
    let p = dirs::config_dir()?.join("Code/User/settings.json");
    p.is_file().then_some(p)
}

/// Patches `path` with `f`: a timestamped backup next to it first. Ok(None): nothing to change.
pub fn patch_file(path: &Path, f: fn(&str) -> Result<Option<String>, String>, stamp: &str) -> Result<Option<PathBuf>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let Some(new) = f(&text)? else { return Ok(None) };
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let backup = path.with_file_name(format!("{name}.ytune-backup-{stamp}"));
    std::fs::write(&backup, &text).map_err(|e| format!("{}: {e}", backup.display()))?;
    std::fs::write(path, new).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(backup))
}

/// "20261205-213000" (UTC), for backup names.
pub fn stamp() -> String {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (days, rem) = (s / 86400, s % 86400);
    // civil from days (Howard Hinnant)
    let z = days as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

// ---------------- decision ----------------

/// What the startup found about the icon font in this terminal.
#[derive(Clone, Debug, PartialEq)]
pub enum FontState {
    /// draw with it
    Active,
    /// a terminal that cannot show it: Unicode, no questions
    Basic,
    NotInstalled,
    /// installed, but this terminal / profile does not use it
    NotInProfile,
    /// cannot tell: ask once whether the icon shows
    Unsure,
}

#[derive(Clone, Debug, Default)]
pub struct Probe {
    pub term: Option<Term>,
    pub capable: bool,
    pub installed: bool,
    /// Windows Terminal: the current profile's face (None: settings not found / unreadable)
    pub wt_face: Option<String>,
    /// Windows Terminal started before the font was installed
    pub wt_before_install: Option<bool>,
    pub vscode_face: Option<String>,
    pub windows: bool,
    /// installed font file's size / time (see icons_install::font_stamp)
    pub font_stamp: String,
}

pub fn decide(p: &Probe) -> FontState {
    if !p.capable {
        return FontState::Basic;
    }
    if !p.installed {
        return FontState::NotInstalled;
    }
    match p.term {
        // the face lists it: active, even in a terminal started before the install (it picks up
        // the font change broadcast). Not listed: the font may still show through a fallback, so ask.
        Some(Term::WindowsTerminal) => match &p.wt_face {
            Some(f) if face_has_font(f) => FontState::Active,
            _ => FontState::Unsure,
        },
        Some(Term::VsCode) => match &p.vscode_face {
            Some(f) if face_has_font(f) => FontState::Active,
            _ => FontState::Unsure,
        },
        // fontconfig falls back to any installed font
        _ if !p.windows => FontState::Active,
        _ => FontState::Unsure,
    }
}

/// Why `decide` chose what it did (for the startup log).
pub fn reason(p: &Probe) -> &'static str {
    match (p.capable, p.installed, p.term) {
        (false, ..) => "terminal-cannot-draw-it",
        (_, false, _) => "font-not-installed",
        (_, _, Some(Term::WindowsTerminal)) => match &p.wt_face {
            Some(f) if face_has_font(f) => "profile-face-has-font",
            Some(_) => "profile-face-lacks-font",
            None => "wt-settings-unreadable",
        },
        (_, _, Some(Term::VsCode)) => match &p.vscode_face {
            Some(f) if face_has_font(f) => "vscode-face-has-font",
            Some(_) => "vscode-face-lacks-font",
            None => "vscode-settings-unreadable",
        },
        _ if !p.windows => "fontconfig-fallback",
        _ => "unknown-terminal",
    }
}

/// What the visual check's answer depends on: re-asked when the font file or the profile changes.
pub fn check_key(p: &Probe) -> String {
    format!("{:?}|{}|{}|{}", p.term, p.wt_face.as_deref().or(p.vscode_face.as_deref()).unwrap_or(""), std::env::var("WT_PROFILE_ID").unwrap_or_default(), p.font_stamp)
}

/// `decide` plus the remembered visual check (`icons_check` = "yes:<key>" / "no:<key>"):
/// (state, reason for the log).
pub fn resolve(p: &Probe, icons_check: &str, key: &str) -> (FontState, String) {
    let state = decide(p);
    let why = reason(p).to_string();
    if state != FontState::Unsure {
        return (state, why);
    }
    match icons_check.split_once(':') {
        Some(("yes", k)) if k == key => (FontState::Active, format!("{why}; check said yes")),
        Some(("no", k)) if k == key => (FontState::NotInProfile, format!("{why}; check said no")),
        _ if !icons_check.is_empty() => (FontState::Unsure, format!("{why}; font or profile changed, ask again")),
        _ => (FontState::Unsure, format!("{why}; ask")),
    }
}

/// The real machine: environment, font registration, terminal settings.
pub fn probe() -> Probe {
    let env = |k: &str| std::env::var(k).ok();
    let windows = cfg!(windows);
    let term = detect_terminal(&env, windows);
    let mut p = Probe { term: Some(term), capable: capable(term, &env), installed: crate::icons_install::installed(), windows, ..Default::default() };
    if p.installed {
        p.font_stamp = crate::icons_install::font_stamp();
    }
    if !p.capable || !p.installed {
        return p;
    }
    match term {
        #[cfg(windows)]
        Term::WindowsTerminal => {
            let frag_face = fragment_face();
            let guid = std::env::var("WT_PROFILE_ID").ok();
            let texts: Vec<String> = wt_settings_paths(&local_appdata()).iter().filter_map(|path| std::fs::read_to_string(path).ok()).collect();
            // the install whose settings list this session's profile (several WT installs can coexist)
            let mine = texts.iter().find(|t| wt_report(t, guid.as_deref(), None).map(|r| r.has_current).unwrap_or(false)).or(texts.first());
            p.wt_face = mine.and_then(|t| wt_profile_face(t, guid.as_deref(), frag_face.as_deref()).ok());
            p.wt_before_install = crate::icons_install::wt_started_before_install();
        }
        Term::VsCode => p.vscode_face = vscode_settings_path().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| vscode_face(&t)),
        _ => {}
    }
    p
}

fn local_appdata() -> PathBuf {
    PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default())
}

/// The face of our fragment's "YTune" profile, when the fragment is installed.
#[cfg(windows)]
fn fragment_face() -> Option<String> {
    let frag = std::fs::read_to_string(crate::icons_install::fragment_path()).ok()?;
    let n = parse_jsonc(&frag).ok()?;
    list_of(&n).first().and_then(|p| face_of(p))
}

/// Which Windows Terminal install a settings.json belongs to.
pub fn wt_label(path: &Path) -> &'static str {
    let s = path.to_string_lossy();
    if s.contains("WindowsTerminalPreview") {
        "Windows Terminal Preview"
    } else if s.contains("Packages") {
        "Windows Terminal"
    } else {
        "Windows Terminal (unpackaged)"
    }
}

/// OSC 52: puts `text` on the clipboard through the terminal.
pub fn osc52(text: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let b = text.as_bytes();
    let mut out = String::new();
    for ch in b.chunks(3) {
        let n = (ch[0] as u32) << 16 | (*ch.get(1).unwrap_or(&0) as u32) << 8 | *ch.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= ch.len() {
                out.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    format!("\x1b]52;c;{out}\x07")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k: &str| pairs.iter().find(|(a, _)| *a == k).map(|(_, v)| v.to_string())
    }

    #[test]
    fn terminal_detection_matrix() {
        let cases: &[(&[(&str, &str)], bool, Term, bool)] = &[
            (&[("WT_SESSION", "x")], true, Term::WindowsTerminal, true),
            (&[("WT_PROFILE_ID", "{g}")], true, Term::WindowsTerminal, true),
            (&[("WT_SESSION", "x"), ("TERM_PROGRAM", "vscode")], true, Term::VsCode, true),
            (&[], true, Term::Conhost, false),
            (&[("TERM", "linux")], false, Term::LinuxConsole, false),
            (&[("TERM", "dumb")], false, Term::Dumb, false),
            (&[("KITTY_WINDOW_ID", "1"), ("TERM", "xterm-kitty")], false, Term::Kitty, true),
            (&[("KONSOLE_VERSION", "230804")], false, Term::Konsole, true),
            (&[("TERM_PROGRAM", "WezTerm")], false, Term::WezTerm, true),
            (&[("VTE_VERSION", "7600"), ("TERM", "xterm-256color")], false, Term::Vte, true),
            (&[("TERM", "xterm")], false, Term::Other, false),
            (&[("TERM", "xterm"), ("COLORTERM", "truecolor")], false, Term::Other, true),
        ];
        for (pairs, win, want, cap) in cases {
            let env = |k: &str| pairs.iter().find(|(a, _)| *a == k).map(|(_, v)| v.to_string());
            let t = detect_terminal(&env, *win);
            assert_eq!(t, *want, "{pairs:?}");
            assert_eq!(capable(t, &env), *cap, "{pairs:?}");
        }
        let _ = env_of(&[]);
    }

    const WT: &str = r#"// This file was initially generated by Windows Terminal
{
    "$schema": "https://aka.ms/terminal-profiles-schema",
    "defaultProfile": "{a}",
    "profiles": {
        "defaults": {
            /* every profile */
            "font": { "face": "Fira Code" },
        },
        "list": [
            { "guid": "{a}", "name": "PowerShell" },
            { "guid": "{b}", "name": "Ubuntu", "font": { "face": "JetBrains Mono", "size": 11 } }, // own font
            { "guid": "{c}", "name": "Old", "fontFace": "Consolas" },
        ]
    }
}
"#;

    #[test]
    fn wt_face_per_profile_and_defaults() {
        assert_eq!(wt_profile_face(WT, Some("{a}"), None).unwrap(), "Fira Code", "defaults");
        assert_eq!(wt_profile_face(WT, Some("{B}"), None).unwrap(), "JetBrains Mono", "own face (guid case)");
        assert_eq!(wt_profile_face(WT, Some("{c}"), None).unwrap(), "Consolas", "legacy fontFace");
        let bare = r#"{ "profiles": { "list": [ { "guid": "{a}" } ] } }"#;
        assert_eq!(wt_profile_face(bare, Some("{a}"), None).unwrap(), "Cascadia Mono", "WT default");
        assert_eq!(wt_profile_face(bare, Some(PROFILE_GUID), Some("Cascadia Mono, YTune TUI Icons")).unwrap(), "Cascadia Mono, YTune TUI Icons", "the fragment");
        assert!(wt_profile_face("{ nope", None, None).is_err());
        assert!(wt_settings_paths(Path::new("Z:/does/not/exist")).is_empty(), "missing files");
        assert!(face_has_font("Fira Code, YTune TUI Icons") && face_has_font("'YTune TUI Icons'") && !face_has_font("Fira Code"));
    }

    #[test]
    fn wt_patch_keeps_comments_and_user_fonts_and_is_idempotent() {
        let out = patch_wt(WT).unwrap().expect("changed");
        assert!(out.contains("// This file was initially generated") && out.contains("/* every profile */") && out.contains("// own font"), "comments kept");
        assert_eq!(wt_profile_face(&out, Some("{a}"), None).unwrap(), "Fira Code, YTune TUI Icons", "user font first");
        assert_eq!(wt_profile_face(&out, Some("{b}"), None).unwrap(), "JetBrains Mono, YTune TUI Icons");
        assert_eq!(wt_profile_face(&out, Some("{c}"), None).unwrap(), "Consolas, YTune TUI Icons");
        assert!(out.contains("\"size\": 11"));
        assert_eq!(patch_wt(&out).unwrap(), None, "idempotent");
        // no defaults / no font in defaults: added with WT's default face
        let bare = "{\n  \"profiles\": {\n    \"list\": []\n  }\n}\n";
        let out = patch_wt(bare).unwrap().unwrap();
        assert_eq!(wt_profile_face(&out, Some("{x}"), None).unwrap(), "Cascadia Mono, YTune TUI Icons");
        let d = "{ \"profiles\": { \"defaults\": {}, \"list\": [] } }";
        assert_eq!(wt_profile_face(&patch_wt(d).unwrap().unwrap(), None, None).unwrap(), "Cascadia Mono, YTune TUI Icons");
        let d = "{ \"profiles\": { \"defaults\": { \"font\": { \"size\": 12 } }, \"list\": [] } }";
        assert_eq!(wt_profile_face(&patch_wt(d).unwrap().unwrap(), None, None).unwrap(), "Cascadia Mono, YTune TUI Icons");
        // the old list format: not touched
        assert!(patch_wt("{ \"profiles\": [] }").is_err());
    }

    #[test]
    fn patch_file_writes_a_backup() {
        let dir = std::env::temp_dir().join(format!("ytune-fontsetup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("settings.json");
        std::fs::write(&p, WT).unwrap();
        let b = patch_file(&p, patch_wt, "20260101-000000").unwrap().expect("backup");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), WT, "the backup is the old file");
        assert!(face_has_font(&wt_profile_face(&std::fs::read_to_string(&p).unwrap(), Some("{a}"), None).unwrap()));
        assert_eq!(patch_file(&p, patch_wt, "20260101-000001").unwrap(), None, "nothing to do the second time");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(stamp().len(), 15);
    }

    #[test]
    fn vscode_patch() {
        let s = "{\n  // mine\n  \"editor.fontFamily\": \"Fira Code\",\n}\n";
        let out = patch_vscode(s).unwrap().unwrap();
        assert_eq!(vscode_face(&out).unwrap(), "Fira Code, YTune TUI Icons");
        assert!(out.contains("// mine"));
        assert_eq!(patch_vscode(&out).unwrap(), None);
        let out = patch_vscode("{ \"terminal.integrated.fontFamily\": \"Hack\" }").unwrap().unwrap();
        assert_eq!(vscode_face(&out).unwrap(), "Hack, YTune TUI Icons");
        assert_eq!(vscode_face(&patch_vscode("").unwrap().unwrap()).unwrap(), "Consolas, 'Courier New', monospace, YTune TUI Icons");
    }

    #[test]
    fn decisions() {
        let base = Probe { term: Some(Term::WindowsTerminal), capable: true, installed: true, windows: true, ..Default::default() };
        assert_eq!(decide(&Probe { capable: false, ..base.clone() }), FontState::Basic);
        assert_eq!(decide(&Probe { installed: false, ..base.clone() }), FontState::NotInstalled);
        assert_eq!(decide(&Probe { wt_face: Some("Cascadia Mono".into()), ..base.clone() }), FontState::Unsure, "not in the face: ask, it may still show");
        assert_eq!(decide(&Probe { wt_face: Some("Cascadia Mono, YTune TUI Icons".into()), wt_before_install: Some(true), ..base.clone() }), FontState::Active, "started before the install: still active");
        assert_eq!(decide(&Probe { wt_face: Some("Cascadia Mono, YTune TUI Icons".into()), wt_before_install: Some(false), ..base.clone() }), FontState::Active);
        assert_eq!(decide(&base), FontState::Unsure, "settings not found");
        assert_eq!(decide(&Probe { term: Some(Term::Kitty), windows: false, ..base.clone() }), FontState::Active, "fontconfig");
        assert_eq!(decide(&Probe { term: Some(Term::VsCode), vscode_face: Some("Hack".into()), ..base.clone() }), FontState::Unsure);
        assert_eq!(decide(&Probe { term: Some(Term::Other), ..base.clone() }), FontState::Unsure);
    }

    #[test]
    fn remembered_check() {
        let p = Probe { term: Some(Term::WindowsTerminal), capable: true, installed: true, windows: true, wt_face: Some("Cascadia Mono".into()), font_stamp: "100-1".into(), ..Default::default() };
        let key = check_key(&p);
        assert_eq!(resolve(&p, "", &key).0, FontState::Unsure);
        assert_eq!(resolve(&p, &format!("yes:{key}"), &key).0, FontState::Active);
        assert_eq!(resolve(&p, &format!("no:{key}"), &key).0, FontState::NotInProfile);
        // a reinstalled font or another profile face: ask again
        let p2 = Probe { font_stamp: "200-2".into(), ..p.clone() };
        let (st, why) = resolve(&p2, &format!("yes:{key}"), &check_key(&p2));
        assert_eq!(st, FontState::Unsure);
        assert!(why.contains("ask again"));
        assert_ne!(check_key(&Probe { wt_face: Some("Hack".into()), ..p.clone() }), key);
        // a face with the font never asks
        let p3 = Probe { wt_face: Some("Cascadia Mono, YTune TUI Icons".into()), ..p };
        assert_eq!(resolve(&p3, &format!("no:{key}"), &check_key(&p3)), (FontState::Active, "profile-face-has-font".to_string()));
        assert_eq!(resolve(&Probe { installed: false, ..p3 }, "", "").1, "font-not-installed");
    }

    #[test]
    fn wt_report_per_profile() {
        // the tester's case: only our "YTune" profile has the font, the default profile does not
        let st = r#"// generated
{
    "defaultProfile": "{a}",
    "profiles": {
        "defaults": { /* none */ },
        "list": [
            { "guid": "{a}", "name": "PowerShell" },
            { "guid": "{h}", "name": "Azure", "hidden": true },
            { "guid": "{b}", "name": "Ubuntu", "font": { "face": "Fira Code, YTune TUI Icons" } },
            { "guid": "{6F3A2C1E-7B4D-4E8A-9C21-5D7E0B3A9F10}", "name": "YTune", "source": "YTune" },
        ]
    }
}"#;
        let frag = Some("Cascadia Mono, YTune TUI Icons");
        let r = wt_report(st, Some("{a}"), frag).unwrap();
        let names: Vec<&str> = r.profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["PowerShell", "Ubuntu", "YTune"], "default first, hidden skipped");
        assert_eq!(r.defaults_face, None);
        assert_eq!((r.default_ok(), r.current_ok(), r.has_current), (Some(false), Some(false), true));
        assert!(r.profiles[2].has_font && r.profiles[1].has_font);
        let (lines, advice) = wt_report_lines("Windows Terminal", &r, true);
        assert!(lines[1].0.contains("\"PowerShell\" (default, this window): Cascadia Mono -> NO icons") && !lines[1].1, "{lines:?}");
        assert!(advice.iter().any(|a| a.contains(FIX_ALL_PROFILES)) && advice.iter().any(|a| a.contains("This window")), "{advice:?}");
        // inside the YTune profile: this window is fine, the default still is not
        let r = wt_report(st, Some(PROFILE_GUID), frag).unwrap();
        assert_eq!((r.default_ok(), r.current_ok()), (Some(false), Some(true)));
        let (_, advice) = wt_report_lines("WT", &r, true);
        assert!(!advice.iter().any(|a| a.contains("This window")) && advice.iter().any(|a| a.contains("default")));
        // after --wt-all-profiles: every profile has the font, no advice
        let patched = patch_wt(st).unwrap().expect("changed");
        let r = wt_report(&patched, Some("{a}"), frag).unwrap();
        assert!(r.profiles.iter().all(|p| p.has_font), "{r:?}");
        assert!(wt_report_lines("WT", &r, true).1.is_empty());
        // the fragment profile is appended when the file does not list it; defaultProfile by name
        let bare = r#"{ "defaultProfile": "PowerShell", "profiles": [ { "guid": "{a}", "name": "PowerShell" } ] }"#;
        let r = wt_report(bare, None, frag).unwrap();
        assert_eq!(r.profiles.len(), 2);
        assert!(r.profiles[0].is_default);
        assert_eq!(r.current_ok(), None);
        assert!(wt_report("{ nope", None, None).is_err());
        assert_eq!(wt_label(Path::new(r"C:\x\Packages\Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe\LocalState\settings.json")), "Windows Terminal Preview");
    }

    #[test]
    fn clipboard_escape() {
        assert_eq!(osc52("ytune-tui --install-icons"), "\x1b]52;c;eXR1bmUtdHVpIC0taW5zdGFsbC1pY29ucw==\x07");
    }
}

/// `--check-icons`: a plain-text report of the icon font setup (and a sample line to look at).
pub fn check_report(images: Option<&str>) -> (String, bool) {
    let p = probe();
    let state = decide(&p);
    let mut out = String::new();
    let mark = |ok: bool| if ok { "[ok]  " } else { "[!!]  " };
    let mut good = true;
    let term = p.term.unwrap_or(Term::Other);
    out += &format!("terminal detected: {}
", term_name(term));
    if let Ok(id) = std::env::var("WT_PROFILE_ID") {
        out += &format!("Windows Terminal profile of this window: {id}
");
    }
    out += &format!("{}terminal can draw the icon font
", mark(p.capable));
    for (line, ok) in crate::icons_install::check_lines() {
        out += &format!("{}{line}
", mark(ok));
        good &= ok;
    }
    if let Some(f) = p.wt_face.as_deref().or(p.vscode_face.as_deref()) {
        out += &format!("{}this window's font: {f}
", mark(face_has_font(f)));
    }
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut advice: Vec<String> = vec![];
    #[cfg(windows)]
    {
        let in_wt = term == Term::WindowsTerminal;
        let current = std::env::var("WT_PROFILE_ID").ok();
        let frag = fragment_face();
        let paths = wt_settings_paths(&local_appdata());
        if paths.is_empty() && in_wt {
            out += "[!!]  Windows Terminal settings.json not found
";
        }
        for path in paths {
            let label = wt_label(&path);
            let rep = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| wt_report(&t, current.as_deref(), frag.as_deref()));
            match rep {
                Ok(r) => {
                    let (lines, adv) = wt_report_lines(label, &r, in_wt);
                    for (l, ok) in lines {
                        out += &format!("{}{l}
", mark(ok));
                    }
                    if in_wt && r.current_ok() == Some(false) {
                        good = false;
                    }
                    if r.default_ok() == Some(false) && (in_wt || term == Term::Conhost) {
                        good = false;
                    }
                    for a in adv {
                        if !advice.contains(&a) {
                            advice.push(a);
                        }
                    }
                }
                Err(e) => out += &format!("[!!]  {label}: cannot read settings.json ({e})
"),
            }
        }
    }
    if let Some(img) = images {
        out += &format!("album art: {img}
");
    }
    out += &format!("result: {:?} ({})
", state, reason(&p));
    let sample: String = (0xe400u32..0xe408).filter_map(char::from_u32).flat_map(|c| [c, ' ']).collect();
    out += &format!("
These should be icons, not boxes or question marks:  {sample}
");
    let ok = good && state == FontState::Active;
    for a in &advice {
        out += &format!("{a}
");
    }
    if advice.is_empty() || state != FontState::Active {
        out += match state {
            FontState::Active => "If they show as boxes, close the terminal (all its windows) and open it again.
",
            FontState::Basic => "This terminal cannot draw the icon font: the app uses plain Unicode icons here.
",
            FontState::NotInstalled => "Fix: run  ytune-tui --install-icons  then reopen the terminal.
",
            FontState::NotInProfile => "Fix: start ytune-tui and accept the font setup, or run  ytune-tui --install-icons --wt-all-profiles
",
            FontState::Unsure => "Cannot tell from settings: look at the line above.
",
        };
    }
    (out, ok)
}

/// A readable terminal name for the report.
pub fn term_name(t: Term) -> &'static str {
    match t {
        Term::WindowsTerminal => "Windows Terminal",
        Term::VsCode => "VS Code terminal",
        Term::Kitty => "kitty",
        Term::Konsole => "Konsole",
        Term::WezTerm => "WezTerm",
        Term::ITerm => "iTerm2",
        Term::Alacritty => "Alacritty",
        Term::Vte => "VTE (GNOME Terminal, Tilix...)",
        Term::Conhost => "Windows console (conhost, not Windows Terminal)",
        Term::LinuxConsole => "Linux text console",
        Term::Dumb => "dumb terminal",
        Term::Other => "unknown",
    }
}
