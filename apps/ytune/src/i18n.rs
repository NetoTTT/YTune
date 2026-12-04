// App language. Portuguese is the source text; the other languages come from the same .po files that
// Slint bundles for @tr (translations/<lang>/LC_MESSAGES/ytune-lite.po), embedded here for Rust strings.
// Setting "lang": "auto" (Windows UI language) or one of LANGS.
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

/// Codes in Settings order (after "Automático"); also InnerTube's `hl`.
pub const LANGS: [&str; 6] = ["pt", "en", "es", "de", "fr", "it"];
const PO: [&str; 5] = [
    include_str!("../translations/en/LC_MESSAGES/ytune-lite.po"),
    include_str!("../translations/es/LC_MESSAGES/ytune-lite.po"),
    include_str!("../translations/de/LC_MESSAGES/ytune-lite.po"),
    include_str!("../translations/fr/LC_MESSAGES/ytune-lite.po"),
    include_str!("../translations/it/LC_MESSAGES/ytune-lite.po"),
];

static CUR: AtomicUsize = AtomicUsize::new(0);
static CATALOGS: OnceLock<Vec<HashMap<String, String>>> = OnceLock::new();

fn unquote(s: &str) -> String {
    let s = s.trim();
    let s = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(s);
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Minimal .po reader: msgid/msgstr with continuation lines; no plurals or contexts.
fn parse(po: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let (mut id, mut st, mut in_str) = (String::new(), String::new(), false);
    let mut flush = |id: &mut String, st: &mut String| {
        if !id.is_empty() && !st.is_empty() {
            map.insert(std::mem::take(id), std::mem::take(st));
        }
        id.clear();
        st.clear();
    };
    for l in po.lines() {
        let l = l.trim();
        if let Some(r) = l.strip_prefix("msgid ") {
            flush(&mut id, &mut st);
            id = unquote(r);
            in_str = false;
        } else if let Some(r) = l.strip_prefix("msgstr ") {
            st = unquote(r);
            in_str = true;
        } else if l.starts_with('"') {
            if in_str { st += &unquote(l) } else { id += &unquote(l) }
        }
    }
    flush(&mut id, &mut st);
    map
}

/// Code of the Windows UI language when it is one of ours; English for any other.
pub fn system() -> &'static str {
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3ff;
    match id {
        0x16 => "pt",
        0x0a => "es",
        0x07 => "de",
        0x0c => "fr",
        0x10 => "it",
        _ => "en",
    }
}

/// "auto" or a code -> the code in use.
pub fn resolve(setting: &str) -> &'static str {
    LANGS.iter().find(|l| **l == setting).copied().unwrap_or_else(system)
}

/// Switches Rust strings and the Slint @tr strings (needs the Slint context, so after the first window).
pub fn set(code: &str) {
    let i = LANGS.iter().position(|l| *l == code).unwrap_or(1);
    CUR.store(i, Ordering::Relaxed);
    let _ = slint::select_bundled_translation(if i == 0 { "" } else { LANGS[i] });
}

pub fn current() -> &'static str {
    LANGS[CUR.load(Ordering::Relaxed)]
}

pub fn tr(pt: &str) -> String {
    let i = CUR.load(Ordering::Relaxed);
    if i == 0 {
        return pt.to_string();
    }
    let cats = CATALOGS.get_or_init(|| PO.iter().map(|p| parse(p)).collect());
    cats[i - 1].get(pt).cloned().unwrap_or_else(|| pt.to_string())
}

/// `tr` and then each `{}` filled in order.
pub fn trf(pt: &str, args: &[&str]) -> String {
    let mut s = tr(pt);
    for a in args {
        if let Some(p) = s.find("{}") {
            s.replace_range(p..p + 2, a);
        }
    }
    s
}
