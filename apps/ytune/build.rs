fn main() {
    // @tr strings: Portuguese source, other languages bundled from translations/<lang>/LC_MESSAGES/ytune-lite.po
    // (also embedded by src/i18n.rs for the Rust-side texts). No context, so one msgid serves both.
    let cfg = slint_build::CompilerConfiguration::new()
        .with_bundled_translations("translations")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None)
        // element ids for the UI tests (src/uitest.rs, ElementHandle); debug builds only
        .with_debug_info(std::env::var("PROFILE").as_deref() == Ok("debug"));
    slint_build::compile_with_config("ui/app.slint", cfg).unwrap();
    // Exe icon + version info (Explorer, taskbar pinned, Add/Remove Programs).
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-env-changed=YTUNE_UPDATER_PUBKEY");
    // Without the variable the key comes from keys/updater.pub, found by walking up from this crate (it
    // keeps working when the crate moves inside the repo). No key: a warning locally, a failure in CI,
    // so no published build ends up unable to install updates.
    if std::env::var("YTUNE_UPDATER_PUBKEY").map_or(true, |k| k.trim().is_empty()) {
        let dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
        let file = dir.ancestors().map(|d| d.join("keys/updater.pub")).find(|f| f.is_file());
        match file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
            Some(k) => {
                println!("cargo:rerun-if-changed={}", file.unwrap().display());
                println!("cargo:rustc-env=YTUNE_UPDATER_PUBKEY={k}");
            }
            None if std::env::var("CI").is_ok() => panic!("updater public key not found (keys/updater.pub)"),
            None => println!("cargo:warning=updater public key not found (keys/updater.pub): this build cannot install updates"),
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
