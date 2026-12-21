// Browser extensions in the WebView2 players (alpha, Windows only). Used by BOTH the Lite in-process
// player (apps/ytune/src/player/windows.rs) and the service player (win.rs): they share one WebView2
// user-data folder, and whichever process creates the browser first fixes the environment options,
// so both decide the same way, from the same files.
//
// - Environment: AreBrowserExtensionsEnabled is set only on the builder that creates the shared
//   environment, when settings.json "extensions_enabled" is on and the registry has an enabled
//   extension (ytune_core::ext::active), decided once per process. Changing it needs a player restart.
// - Profile sync, once per process on the first web view: extensions YTune installed and that are now
//   disabled/uninstalled are removed; enabled ones missing from the profile (or added from an older
//   version folder) are added. Extensions YTune did not add (Edge built-ins such as Microsoft
//   Clipboard Extension / Microsoft Edge PDF Viewer) are never touched, except a copy with the same
//   name as one of ours (left by the M0 test builds), which would run twice.
// - Dev override: YTUNE_EXT_DIR=<unpacked folder> enables the environment and adds that folder
//   (registry ignored, nothing removed).
// Known alpha limitation: extensions live in the profile, so the login window gets them too.
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2, ICoreWebView2BrowserExtension, ICoreWebView2BrowserExtensionList, ICoreWebView2Profile7, ICoreWebView2_13};
use webview2_com::{BrowserExtensionRemoveCompletedHandler, ProfileAddBrowserExtensionCompletedHandler, ProfileGetBrowserExtensionsCompletedHandler};
use windows_core::{Interface, BOOL, HSTRING, PWSTR};
use ytune_core::ext::Registry;

pub fn log(p: serde_json::Value) {
    ytune_core::log::log("ext", p);
}

/// Dev override: the extension folder from YTUNE_EXT_DIR.
pub fn ext_dir() -> Option<PathBuf> {
    std::env::var_os("YTUNE_EXT_DIR").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Whether this process creates the shared environment with extensions enabled (decided once).
pub fn env_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = ext_dir().is_some() || ytune_core::ext::active();
        if ext_dir().is_none() {
            let _ = EFFECTIVE.set(ytune_core::ext::state_signature(on, &Registry::load()));
        }
        log(json!({ "step": "env", "enabled": on, "dev": ext_dir().is_some(), "master": ytune_core::ext::master_on() }));
        on
    })
}

static EFFECTIVE: OnceLock<String> = OnceLock::new();

/// What this process's players run with (ytune_core::ext::state_signature), once the environment
/// options were decided; None before that (and with the YTUNE_EXT_DIR dev override).
pub fn effective() -> Option<String> {
    EFFECTIVE.get().cloned()
}

/// Sets AreBrowserExtensionsEnabled on a builder (only the builder that creates the shared
/// environment uses it; the others reuse that environment).
pub fn builder(b: wry::WebViewBuilder<'_>) -> wry::WebViewBuilder<'_> {
    use wry::WebViewBuilderExtWindows;
    if env_enabled() {
        b.with_browser_extensions_enabled(true)
    } else {
        b
    }
}

static DONE: AtomicBool = AtomicBool::new(false);

/// Has this process's profile sync started already (the next web views need not wait for it)?
pub fn synced() -> bool {
    DONE.load(Ordering::SeqCst)
}

/// Counts the profile operations in flight; `done(changed)` runs once the last completion handler
/// came back (on the thread that created the web view: WebView2 calls back on it, never blocking it).
struct Track {
    pending: Cell<usize>,
    changed: Cell<usize>,
    done: RefCell<Option<Box<dyn FnOnce(usize)>>>,
}

type T = Rc<Track>;

fn begin(t: &T) {
    t.pending.set(t.pending.get() + 1);
}

fn end(t: &T, changed: bool) {
    if changed {
        t.changed.set(t.changed.get() + 1);
    }
    t.pending.set(t.pending.get().saturating_sub(1));
    if t.pending.get() == 0 {
        let f = t.done.borrow_mut().take();
        if let Some(f) = f {
            f(t.changed.get());
        }
    }
}

/// Once per process, on the first web view: brings the profile in line with the registry. Returns
/// true when `done(changed)` will be called later, after every add/remove completed (the caller
/// keeps the page on about:blank until then); false when nothing is pending (`done` is dropped).
pub fn sync(core: &ICoreWebView2, done: Box<dyn FnOnce(usize)>) -> bool {
    if DONE.swap(true, Ordering::SeqCst) {
        return false;
    }
    let profile = match unsafe { core.cast::<ICoreWebView2_13>().and_then(|c| c.Profile()).and_then(|p| p.cast::<ICoreWebView2Profile7>()) } {
        Ok(p) => p,
        Err(e) => {
            log(json!({ "step": "profile", "e": e.to_string() }));
            return false;
        }
    };
    let t: T = Rc::new(Track { pending: Cell::new(1), changed: Cell::new(0), done: RefCell::new(Some(done)) });
    if let Some(dir) = ext_dir() {
        log(json!({ "step": "start", "dev": true, "dir": dir.display().to_string() }));
        if !dir.join("manifest.json").is_file() {
            log(json!({ "step": "add", "e": "manifest.json not found at the folder root", "dir": dir.display().to_string() }));
        }
        add(&profile, dir, None, &t);
        end(&t, false);
        return true;
    }
    let on = env_enabled();
    ytune_core::ext::gc();
    let reg = Registry::load();
    log(json!({ "step": "start", "enabled": on, "installed": reg.extensions.len(), "active": reg.extensions.iter().filter(|e| e.enabled).count() }));
    let p2 = profile.clone();
    let t2 = t.clone();
    let h = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |res, l: Option<ICoreWebView2BrowserExtensionList>| {
        if let Err(e) = res {
            log(json!({ "step": "list", "e": e.to_string() }));
            end(&t2, false);
            return Ok(());
        }
        let mut items: Vec<(String, String, bool, ICoreWebView2BrowserExtension)> = vec![];
        if let Some(l) = l {
            let mut n = 0u32;
            unsafe { l.Count(&mut n)? };
            for i in 0..n {
                let ext = unsafe { l.GetValueAtIndex(i)? };
                let (id, name, en) = describe(&ext);
                items.push((id, name, en, ext));
            }
        }
        log(json!({ "step": "list", "count": items.len(), "items": items.iter().map(|(id, n, e, _)| json!({ "id": id, "name": n, "enabled": e })).collect::<Vec<_>>() }));
        reconcile(&p2, on, items, &t2);
        end(&t2, false);
        Ok(())
    }));
    if let Err(e) = unsafe { profile.GetBrowserExtensions(&h) } {
        log(json!({ "step": "list", "e": e.to_string() }));
        return false;
    }
    true
}

/// What to do with one profile extension: None keeps it; Some(reason) removes it.
pub fn removal_reason(reg: &Registry, on: bool, id: &str, name: &str) -> Option<&'static str> {
    if reg.pending_remove.iter().any(|p| p == id) {
        return Some("uninstalled");
    }
    if let Some(e) = reg.extensions.iter().find(|e| e.webview_ext_id.as_deref() == Some(id)) {
        if !on {
            return Some("extensions off");
        }
        if !e.enabled {
            return Some("disabled");
        }
        if e.webview_path.as_deref() != Some(e.path.as_str()) {
            return Some("replaced by a new version");
        }
        return None;
    }
    // not added by YTune: only a same-name copy of one of ours (M0 test builds) goes
    if reg.extensions.iter().any(|e| e.name == name) {
        return Some("duplicate of a YTune extension");
    }
    None
}

fn reconcile(profile: &ICoreWebView2Profile7, on: bool, items: Vec<(String, String, bool, ICoreWebView2BrowserExtension)>, t: &T) {
    let mut reg = Registry::load();
    let mut kept: HashSet<String> = HashSet::new();
    for (id, name, _, ext) in &items {
        match removal_reason(&reg, on, id, name) {
            Some(why) => remove(ext, id.clone(), name.clone(), why, t),
            None => {
                kept.insert(id.clone());
            }
        }
    }
    // uninstalled ids not in the profile any more are done
    let in_profile: HashSet<&String> = items.iter().map(|i| &i.0).collect();
    reg.pending_remove.retain(|p| in_profile.contains(p));
    if let Err(e) = reg.save() {
        log(json!({ "step": "registry", "e": e }));
    }
    if !on {
        return;
    }
    for e in reg.extensions.iter().filter(|e| e.enabled) {
        let present = e.webview_ext_id.as_ref().is_some_and(|w| kept.contains(w));
        if !present {
            add(profile, PathBuf::from(&e.path), Some(e.id.clone()), t);
        }
    }
}

fn remove(ext: &ICoreWebView2BrowserExtension, id: String, name: String, why: &'static str, t: &T) {
    begin(t);
    let t2 = t.clone();
    let h = BrowserExtensionRemoveCompletedHandler::create(Box::new(move |r| {
        log(json!({ "step": "removed", "id": id, "name": name, "why": why, "ok": r.is_ok(), "e": r.as_ref().err().map(|e| e.to_string()) }));
        end(&t2, r.is_ok());
        Ok(())
    }));
    if let Err(e) = unsafe { ext.Remove(&h) } {
        log(json!({ "step": "remove", "e": e.to_string() }));
        end(t, false);
    }
}

/// Adds an unpacked folder; `reg_id`: the registry entry that gets the WebView2 id and folder.
fn add(profile: &ICoreWebView2Profile7, dir: PathBuf, reg_id: Option<String>, t: &T) {
    let path = dir.display().to_string();
    begin(t);
    let t2 = t.clone();
    let h = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |res, ext| {
        let ok = res.is_ok() && ext.is_some();
        match (res, ext) {
            (Ok(()), Some(ext)) => {
                let (wid, name, on) = describe(&ext);
                log(json!({ "step": "added", "id": wid, "name": name, "enabled": on, "ytune_id": reg_id, "path": path }));
                if let Some(rid) = &reg_id {
                    let mut reg = Registry::load();
                    if let Some(e) = reg.get_mut(rid) {
                        e.webview_ext_id = Some(wid);
                        e.webview_path = Some(path.clone());
                        if let Err(e) = reg.save() {
                            log(json!({ "step": "registry", "e": e }));
                        }
                    }
                }
            }
            (Ok(()), None) => log(json!({ "step": "added", "e": "no extension returned", "path": path })),
            (Err(e), _) => log(json!({ "step": "add", "e": e.to_string(), "ytune_id": reg_id, "path": path })),
        }
        end(&t2, ok);
        Ok(())
    }));
    if let Err(e) = unsafe { profile.AddBrowserExtension(&HSTRING::from(dir.as_path()), &h) } {
        log(json!({ "step": "add", "e": e.to_string() }));
        end(t, false);
    }
}

fn describe(ext: &ICoreWebView2BrowserExtension) -> (String, String, bool) {
    unsafe {
        let (mut id, mut name, mut on) = (PWSTR::null(), PWSTR::null(), BOOL(0));
        let _ = ext.Id(&mut id);
        let _ = ext.Name(&mut name);
        let _ = ext.IsEnabled(&mut on);
        (webview2_com::take_pwstr(id), webview2_com::take_pwstr(name), on.as_bool())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytune_core::ext::Entry;

    fn reg() -> Registry {
        Registry {
            schema: 1,
            extensions: vec![
                Entry { id: "ubol".into(), name: "uBlock Origin Lite".into(), version: "2".into(), source: "catalog".into(), path: "C:/x/ubol/2".into(), enabled: true, webview_ext_id: Some("aaa".into()), webview_path: Some("C:/x/ubol/2".into()), ..Default::default() },
                Entry { id: "off".into(), name: "Off".into(), version: "1".into(), source: "manual".into(), path: "C:/x/off/1".into(), enabled: false, webview_ext_id: Some("bbb".into()), webview_path: Some("C:/x/off/1".into()), ..Default::default() },
                Entry { id: "upd".into(), name: "Upd".into(), version: "3".into(), source: "catalog".into(), path: "C:/x/upd/3".into(), enabled: true, webview_ext_id: Some("ccc".into()), webview_path: Some("C:/x/upd/2".into()), ..Default::default() },
            ],
            pending_remove: vec!["ddd".into()],
        }
    }

    #[test]
    fn built_in_edge_extensions_are_never_removed() {
        let r = reg();
        for on in [true, false] {
            assert_eq!(removal_reason(&r, on, "ijkl", "Microsoft Clipboard Extension"), None);
            assert_eq!(removal_reason(&r, on, "mnop", "Microsoft Edge PDF Viewer"), None);
        }
    }

    #[test]
    fn only_ytune_extensions_are_removed() {
        let r = reg();
        assert_eq!(removal_reason(&r, true, "aaa", "uBlock Origin Lite"), None);
        assert_eq!(removal_reason(&r, false, "aaa", "uBlock Origin Lite"), Some("extensions off"));
        assert_eq!(removal_reason(&r, true, "bbb", "Off"), Some("disabled"));
        assert_eq!(removal_reason(&r, true, "ccc", "Upd"), Some("replaced by a new version"));
        assert_eq!(removal_reason(&r, true, "ddd", "Gone"), Some("uninstalled"));
        // M0 leftover: same name as ours, other id
        assert_eq!(removal_reason(&r, true, "zzz", "uBlock Origin Lite"), Some("duplicate of a YTune extension"));
    }
}
