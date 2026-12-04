fn main() {
    slint_build::compile("ui/app.slint").unwrap();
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
