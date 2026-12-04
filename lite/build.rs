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
