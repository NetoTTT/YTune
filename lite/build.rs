fn main() {
    // @tr strings: Portuguese source, other languages bundled from translations/<lang>/LC_MESSAGES/ytune-lite.po
    // (also embedded by src/i18n.rs for the Rust-side texts). No context, so one msgid serves both.
    let cfg = slint_build::CompilerConfiguration::new()
        .with_bundled_translations("translations")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", cfg).unwrap();
    // Exe icon + version info (Explorer, taskbar pinned, Add/Remove Programs).
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-env-changed=YTUNE_UPDATER_PUBKEY");
    // Local builds without the variable take the same public key YTune ships (src-tauri/tauri.conf.json),
    // so no build ends up unable to install updates.
    if std::env::var("YTUNE_UPDATER_PUBKEY").map_or(true, |k| k.trim().is_empty()) {
        println!("cargo:rerun-if-changed=../src-tauri/tauri.conf.json");
        let conf = std::fs::read_to_string("../src-tauri/tauri.conf.json").unwrap_or_default();
        if let Some(k) = conf.split("\"pubkey\"").nth(1).and_then(|r| r.split('"').nth(1)) {
            println!("cargo:rustc-env=YTUNE_UPDATER_PUBKEY={k}");
        }
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("ProductName", "YTune Lite")
            .set("FileDescription", "YTune Lite")
            .set("CompanyName", "netottt")
            .set("LegalCopyright", "netottt");
        if let Err(e) = res.compile() {
            println!("cargo:warning=icon resource not embedded: {e}");
        }
    }
}
