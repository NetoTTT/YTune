// App language: ytune_core::i18n holds the catalogs and the current code; this also switches the Slint
// @tr strings. The .po files are the same ones Slint bundles (translations/<lang>/LC_MESSAGES/ytune-lite.po).
pub use ytune_core::i18n::*;

/// Hands the catalogs to the core. First thing in main, before any `tr`.
pub fn init() {
    load(&[
        include_str!("../translations/en/LC_MESSAGES/ytune-lite.po"),
        include_str!("../translations/es/LC_MESSAGES/ytune-lite.po"),
        include_str!("../translations/de/LC_MESSAGES/ytune-lite.po"),
        include_str!("../translations/fr/LC_MESSAGES/ytune-lite.po"),
        include_str!("../translations/it/LC_MESSAGES/ytune-lite.po"),
        include_str!("../translations/zh_CN/LC_MESSAGES/ytune-lite.po"),
        include_str!("../translations/ja/LC_MESSAGES/ytune-lite.po"),
    ]);
}

/// Switches Rust strings and the Slint @tr strings (needs the Slint context, so after the first window).
pub fn set(code: &str) {
    ytune_core::i18n::set(code);
    let i = LANGS.iter().position(|l| *l == current()).unwrap_or(1);
    let _ = slint::select_bundled_translation(if i == 0 { "" } else { LANGS[i] });
}

/// UI font family for a language (Theme.font, the windows' default-font-family). Latin languages keep
/// Segoe UI; Chinese and Japanese get the system font every Windows 10/11 ships (no bundled font):
/// Microsoft YaHei UI (msyh.ttc) and Yu Gothic UI (YuGothM.ttc; Meiryo UI where it is missing).
/// Elsewhere fontconfig picks the CJK fallback (e.g. Noto Sans CJK) for the missing Segoe UI.
pub fn ui_font(code: &str) -> &'static str {
    #[cfg(windows)]
    {
        let fonts = std::env::var("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|_| r"C:\Windows".into()).join("Fonts");
        match code {
            "zh_CN" => return "Microsoft YaHei UI",
            "ja" if fonts.join("YuGothM.ttc").is_file() => return "Yu Gothic UI",
            "ja" => return "Meiryo UI",
            _ => {}
        }
    }
    let _ = code;
    "Segoe UI"
}
