// Extension spike (M0, Windows only, test builds): with YTUNE_EXT_DIR set, the shared WebView2
// environment is created with AreBrowserExtensionsEnabled and the unpacked extension in that folder
// (e.g. the uBOL Chromium build) is added to the profile. Without it nothing changes, except that
// extensions a previous test left in the profile are removed (AddBrowserExtension is persistent).
// Known issue: the extension lives in the profile, so the login window gets it too.
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2, ICoreWebView2BrowserExtensionList, ICoreWebView2Profile7, ICoreWebView2_13};
use webview2_com::{BrowserExtensionRemoveCompletedHandler, ProfileAddBrowserExtensionCompletedHandler, ProfileGetBrowserExtensionsCompletedHandler};
use windows_core::{Interface, BOOL, HSTRING, PWSTR};

fn log(p: serde_json::Value) {
    ytune_core::log::log("ext", p);
}

/// The extension folder from YTUNE_EXT_DIR (unset or empty: extensions stay off).
pub fn ext_dir() -> Option<PathBuf> {
    std::env::var_os("YTUNE_EXT_DIR").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Sets AreBrowserExtensionsEnabled on a builder when YTUNE_EXT_DIR is set (only the builder that
/// creates the shared environment uses it; the others reuse that environment).
pub fn builder(b: wry::WebViewBuilder<'_>) -> wry::WebViewBuilder<'_> {
    use wry::WebViewBuilderExtWindows;
    if ext_dir().is_some() {
        b.with_browser_extensions_enabled(true)
    } else {
        b
    }
}

static DONE: AtomicBool = AtomicBool::new(false);

/// Once per process, on the first WebView: add the extension (YTUNE_EXT_DIR set) or remove every
/// extension left in the profile (unset). Everything is logged as `ext` events.
pub fn sync(core: &ICoreWebView2) {
    if DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    let dir = ext_dir();
    log(json!({ "step": "start", "enabled": dir.is_some(), "dir": dir.as_ref().map(|d| d.display().to_string()) }));
    let profile = match unsafe { core.cast::<ICoreWebView2_13>().and_then(|c| c.Profile()).and_then(|p| p.cast::<ICoreWebView2Profile7>()) } {
        Ok(p) => p,
        Err(e) => return log(json!({ "step": "profile", "e": e.to_string() })),
    };
    match dir {
        Some(dir) => {
            if !dir.join("manifest.json").is_file() {
                log(json!({ "step": "add", "e": "manifest.json not found at the folder root", "dir": dir.display().to_string() }));
            }
            let p2 = profile.clone();
            let h = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |res, ext| {
                match (res, ext) {
                    (Ok(()), Some(ext)) => {
                        let (id, name, on) = describe(&ext);
                        log(json!({ "step": "added", "id": id, "name": name, "enabled": on }));
                    }
                    (Ok(()), None) => log(json!({ "step": "added", "e": "no extension returned" })),
                    (Err(e), _) => log(json!({ "step": "add", "e": e.to_string() })),
                }
                list(&p2, false);
                Ok(())
            }));
            if let Err(e) = unsafe { profile.AddBrowserExtension(&HSTRING::from(dir.as_path()), &h) } {
                log(json!({ "step": "add", "e": e.to_string() }));
            }
        }
        None => list(&profile, true),
    }
}

fn describe(ext: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2BrowserExtension) -> (String, String, bool) {
    unsafe {
        let (mut id, mut name, mut on) = (PWSTR::null(), PWSTR::null(), BOOL(0));
        let _ = ext.Id(&mut id);
        let _ = ext.Name(&mut name);
        let _ = ext.IsEnabled(&mut on);
        (webview2_com::take_pwstr(id), webview2_com::take_pwstr(name), on.as_bool())
    }
}

/// Logs the profile's extensions; `remove`: removes each one too.
fn list(profile: &ICoreWebView2Profile7, remove: bool) {
    let h = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |res, l: Option<ICoreWebView2BrowserExtensionList>| {
        if let Err(e) = res {
            log(json!({ "step": "list", "e": e.to_string() }));
            return Ok(());
        }
        let mut items = Vec::new();
        if let Some(l) = l {
            let mut n = 0u32;
            unsafe { l.Count(&mut n)? };
            for i in 0..n {
                let ext = unsafe { l.GetValueAtIndex(i)? };
                let (id, name, on) = describe(&ext);
                items.push(json!({ "id": id, "name": name, "enabled": on }));
                if remove {
                    let h = BrowserExtensionRemoveCompletedHandler::create(Box::new(move |r| {
                        log(json!({ "step": "removed", "id": id, "ok": r.is_ok(), "e": r.err().map(|e| e.to_string()) }));
                        Ok(())
                    }));
                    if let Err(e) = unsafe { ext.Remove(&h) } {
                        log(json!({ "step": "remove", "e": e.to_string() }));
                    }
                }
            }
        }
        log(json!({ "step": "list", "count": items.len(), "items": items, "cleanup": remove }));
        Ok(())
    }));
    if let Err(e) = unsafe { profile.GetBrowserExtensions(&h) } {
        log(json!({ "step": "list", "e": e.to_string() }));
    }
}
