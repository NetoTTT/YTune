// App language. Portuguese is the source text; the other languages come from the same .po files that
// Slint bundles for @tr (translations/<lang>/LC_MESSAGES/ytune-lite.po), embedded here for Rust strings.
// Setting "lang": "auto" (Windows UI language) or one of LANGS.
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

/// Codes in Settings order (after "Automático"); also the catalog folder names. InnerTube's `hl`: see `hl`.
pub const LANGS: [&str; 8] = ["pt", "en", "es", "de", "fr", "it", "zh_CN", "ja"];
/// .po sources for LANGS[1..], handed in by the app at startup (`load`).
static PO: OnceLock<Vec<&'static str>> = OnceLock::new();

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

/// The .po sources of LANGS[1..] (en, es, de, fr, it, zh_CN, ja), in that order. Call once, before any `tr`.
pub fn load(po: &[&'static str]) {
    let _ = PO.set(po.to_vec());
}

/// Code of the system UI language when it is one of ours; English for any other.
#[cfg(windows)]
pub fn system() -> &'static str {
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    win_ui_lang(id).unwrap_or("en")
}

/// Code of the system UI language (LC_ALL / LC_MESSAGES / LANG, e.g. "pt_BR.UTF-8").
#[cfg(not(windows))]
pub fn system() -> &'static str {
    lang_of(&env_locale().unwrap_or_default())
}

/// A Windows LANGID (GetUserDefaultUILanguage) -> one of LANGS, None for a language we do not ship.
pub fn win_ui_lang(id: u16) -> Option<&'static str> {
    Some(match id & 0x3ff {
        0x16 => "pt",
        0x09 => "en",
        0x0a => "es",
        0x07 => "de",
        0x0c => "fr",
        0x10 => "it",
        0x04 => "zh_CN", // every Chinese (zh-*): Simplified is the only Chinese catalog
        0x11 => "ja",
        _ => return None,
    })
}

/// The terminal's locale (LC_ALL / LC_MESSAGES / LANG), skipping empty, "C" and "POSIX".
fn env_locale() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|k| std::env::var(k).ok()).find(|v| !v.is_empty() && !matches!(v.split('.').next(), Some("C" | "POSIX")))
}

/// The terminal front ends' "auto": the terminal's locale when set; else (Windows terminals
/// rarely set LANG) the Windows UI language when we ship it and it is not English, else the
/// user's locale (e.g. "pt-BR" with an English UI), else that UI language, else English.
pub fn terminal_lang(env: Option<&str>, win_ui: Option<u16>, win_locale: &str) -> &'static str {
    if let Some(v) = env.filter(|v| !v.is_empty()) {
        return lang_of(v);
    }
    let ui = win_ui.and_then(win_ui_lang);
    if let Some(l) = ui.filter(|l| *l != "en") {
        return l;
    }
    if !win_locale.is_empty() {
        let l = lang_of(win_locale);
        if l != "en" || win_locale.starts_with("en") {
            return l;
        }
    }
    ui.unwrap_or("en")
}

/// What "auto" means in a terminal (see terminal_lang).
pub fn system_terminal() -> &'static str {
    let env = env_locale();
    #[cfg(windows)]
    let (ui, loc) = {
        let ui = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
        let mut buf = [0u16; 85];
        let n = unsafe { windows::Win32::Globalization::GetUserDefaultLocaleName(&mut buf) };
        let loc = if n > 1 { String::from_utf16_lossy(&buf[..n as usize - 1]) } else { String::new() };
        (Some(ui), loc)
    };
    #[cfg(not(windows))]
    let (ui, loc): (Option<u16>, String) = (None, String::new());
    terminal_lang(env.as_deref(), ui, &loc)
}

/// "auto" or a code -> the code in use, for the terminal front ends (TUI and its commands).
pub fn resolve_terminal(setting: &str) -> &'static str {
    LANGS.iter().find(|l| **l == setting).copied().unwrap_or_else(system_terminal)
}

/// A locale name ("pt_BR.UTF-8", "zh_TW", "ja-JP") -> one of LANGS; any Chinese -> zh_CN; else "en".
pub fn lang_of(v: &str) -> &'static str {
    LANGS.iter().find(|l| v.starts_with(&l[..2])).copied().unwrap_or("en")
}

/// InnerTube's `hl` for the current language (BCP 47: "zh-CN", not the folder name "zh_CN").
pub fn hl() -> String {
    current().replace('_', "-")
}

/// "auto" or a code -> the code in use.
pub fn resolve(setting: &str) -> &'static str {
    LANGS.iter().find(|l| **l == setting).copied().unwrap_or_else(system)
}

/// Switches the Rust strings (UIs switch their own texts too, see the app's i18n).
pub fn set(code: &str) {
    let i = LANGS.iter().position(|l| *l == code).unwrap_or(1);
    CUR.store(i, Ordering::Relaxed);
}

pub fn current() -> &'static str {
    LANGS[CUR.load(Ordering::Relaxed)]
}

thread_local! {
    /// Per-thread language (tests render several languages side by side); None = the global one.
    static THREAD: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Sets (or clears) a language for the calling thread only. For tests.
pub fn set_thread(code: Option<&str>) {
    let i = code.map(|c| LANGS.iter().position(|l| *l == c).unwrap_or(1));
    THREAD.with(|t| t.set(i));
}

/// The language `tr` uses on this thread (the thread's own in tests, else the global one).
pub fn lang() -> &'static str {
    LANGS[THREAD.with(|t| t.get()).unwrap_or_else(|| CUR.load(Ordering::Relaxed))]
}

pub fn tr(pt: &str) -> String {
    let i = THREAD.with(|t| t.get()).unwrap_or_else(|| CUR.load(Ordering::Relaxed));
    if i == 0 {
        return pt.to_string();
    }
    let cats = CATALOGS.get_or_init(|| PO.get().map(|v| v.iter().map(|p| parse(p)).collect()).unwrap_or_default());
    cats.get(i - 1).and_then(|c| c.get(pt)).cloned().unwrap_or_else(|| pt.to_string())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cjk_locales_map_to_their_catalogs() {
        assert_eq!(lang_of("zh_CN.UTF-8"), "zh_CN");
        assert_eq!(lang_of("zh_TW"), "zh_CN");
        assert_eq!(lang_of("zh-HK"), "zh_CN");
        assert_eq!(lang_of("ja_JP.UTF-8"), "ja");
        assert_eq!(lang_of("pt_BR.UTF-8"), "pt");
        assert_eq!(lang_of("ko_KR"), "en");
        assert_eq!(resolve("zh_CN"), "zh_CN");
        assert_eq!(resolve("ja"), "ja");
    }

    #[test]
    fn terminal_auto_falls_back_to_windows() {
        // the terminal's locale wins when set
        assert_eq!(terminal_lang(Some("de_DE.UTF-8"), Some(0x0416), "pt-BR"), "de");
        // no LANG: the Windows UI language (pt-BR 0x0416, es-ES 0x0c0a, ja 0x0411, zh-TW 0x0404)
        assert_eq!(terminal_lang(None, Some(0x0416), "pt-BR"), "pt");
        assert_eq!(terminal_lang(None, Some(0x0c0a), ""), "es");
        assert_eq!(terminal_lang(None, Some(0x0411), "ja-JP"), "ja");
        assert_eq!(terminal_lang(None, Some(0x0404), "zh-TW"), "zh_CN");
        assert_eq!(terminal_lang(None, Some(0x0407), ""), "de");
        assert_eq!(terminal_lang(None, Some(0x040c), ""), "fr");
        assert_eq!(terminal_lang(None, Some(0x0410), ""), "it");
        // an English UI with a Portuguese locale: the locale
        assert_eq!(terminal_lang(None, Some(0x0409), "pt-BR"), "pt");
        assert_eq!(terminal_lang(None, Some(0x0409), "en-US"), "en");
        // a language we do not ship: the locale, else English
        assert_eq!(terminal_lang(None, Some(0x0412), "ko-KR"), "en");
        assert_eq!(terminal_lang(None, Some(0x0419), "fr-FR"), "fr");
        assert_eq!(terminal_lang(None, None, ""), "en");
        assert_eq!(terminal_lang(Some(""), None, "it-IT"), "it");
        assert_eq!(win_ui_lang(0x0416), Some("pt"));
        assert_eq!(win_ui_lang(0x0412), None);
    }
}
