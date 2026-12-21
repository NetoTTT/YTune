// Browser extensions on Linux (alpha, declarative tier): WebKitGTK has no extension runtime, so a
// uBlock Origin Lite style package is applied from its precomputed files (ytune_core::ext_decl):
// network rules as compiled WebKit content-rule lists, scriptlets as user scripts (MAIN world =
// the page's, ISOLATED = the "ytune-ubol" script world) and specific cosmetic CSS as user style
// sheets for the player's hosts. Used by BOTH Linux players (the Lite in-process one and the service
// one), right after their own tune_webview, with the same settings as Windows (ext_win.rs):
// settings.json "extensions_enabled" + the registry's enabled entries, decided once per process
// (changes need a player restart, reported through `effective`).
//
// Compiled lists are cached in <profile>/content-filters under "ubol-<hash>-c<ver>-wk<webkit>-<n>"
// (marker file "<key>.n" = number of lists): later starts only load them; a list that no longer loads
// (e.g. WebKitGTK update) is compiled again right away. The first start of a package version loads
// the page before its lists are compiled, so that first page is not network-filtered. Any failure is logged and the player goes
// on without them. Packages the declarative tier cannot use are logged and skipped.
// Dev override: YTUNE_EXT_DIR=<unpacked folder> applies that folder (registry ignored).
use gtk::glib::translate::ToGlibPtr;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use webkit2gtk::WebViewExt;
use ytune_core::ext::Registry;
use ytune_core::ext_decl;

pub fn log(p: Value) {
    ytune_core::log::log("ext", p);
}

/// Dev override: the extension folder from YTUNE_EXT_DIR.
pub fn ext_dir() -> Option<PathBuf> {
    std::env::var_os("YTUNE_EXT_DIR").filter(|v| !v.is_empty()).map(PathBuf::from)
}

static EFFECTIVE: OnceLock<String> = OnceLock::new();

/// Whether this process's players apply extensions (decided once, like the Windows environment).
pub fn env_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = ext_dir().is_some() || ytune_core::ext::active();
        if ext_dir().is_none() {
            let _ = EFFECTIVE.set(ytune_core::ext::state_signature(on, &Registry::load()));
        }
        log(json!({ "step": "env", "enabled": on, "dev": ext_dir().is_some(), "master": ytune_core::ext::master_on(), "tier": "declarative" }));
        on
    })
}

/// What this process's players run with (ytune_core::ext::state_signature); None before the first
/// player (and with the YTUNE_EXT_DIR dev override).
pub fn effective() -> Option<String> {
    EFFECTIVE.get().cloned()
}

/// Can the declarative tier use this unpacked package? Cached per path + folder mtime (the settings
/// UI asks for every row at each refresh).
pub fn usable(path: &Path) -> bool {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, (Option<std::time::SystemTime>, bool)>>> = OnceLock::new();
    let mt = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let c = CACHE.get_or_init(Default::default);
    if let Some((t, ok)) = c.lock().ok().and_then(|m| m.get(path).copied()) {
        if t == mt {
            return ok;
        }
    }
    let ok = ext_decl::detect(path);
    if let Ok(mut m) = c.lock() {
        m.insert(path.to_path_buf(), (mt, ok));
    }
    ok
}

struct Pkg {
    id: String,
    root: PathBuf,
    rulesets: Vec<String>,
    key: String,
}

struct Prepared {
    pkgs: Vec<Pkg>,
    /// (world: None = page/MAIN, Some = isolated world, source)
    scripts: Vec<(Option<&'static str>, String)>,
    /// (host, css)
    css: Vec<(String, String)>,
}

fn ui_lang() -> String {
    let s = std::fs::read_to_string(ytune_core::paths::data_dir().join("settings.json")).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or_default();
    let code = ytune_core::i18n::resolve(s["lang"].as_str().unwrap_or("auto"));
    code.chars().take(2).collect()
}

fn prepare() -> Prepared {
    let t = Instant::now();
    let mut dirs: Vec<(String, PathBuf)> = vec![];
    if let Some(d) = ext_dir() {
        dirs.push(("dev".into(), d));
    } else {
        for e in Registry::load().extensions.into_iter().filter(|e| e.enabled) {
            dirs.push((e.id, PathBuf::from(e.path)));
        }
    }
    let lang = ui_lang();
    let mut p = Prepared { pkgs: vec![], scripts: vec![], css: vec![] };
    for (id, dir) in dirs {
        let Some(root) = ytune_core::ext::package_root(&dir).filter(|_| ext_decl::detect(&dir)) else {
            log(json!({ "step": "unsupported", "id": id, "tier": "declarative" }));
            continue;
        };
        let rulesets = ext_decl::default_rulesets(&root, &lang);
        let main = ext_decl::scriptlet_bundle(&root, "MAIN", &rulesets);
        let iso = ext_decl::scriptlet_bundle(&root, "ISOLATED", &rulesets);
        log(json!({
            "step": "linux-scripts", "id": id,
            "main": main.as_ref().map(|m| m.1).unwrap_or(0), "isolated": iso.as_ref().map(|m| m.1).unwrap_or(0),
            "main_kb": main.as_ref().map(|m| m.0.len() / 1024).unwrap_or(0), "isolated_kb": iso.as_ref().map(|m| m.0.len() / 1024).unwrap_or(0),
        }));
        if let Some((s, _)) = main {
            p.scripts.push((None, s));
        }
        if let Some((s, _)) = iso {
            p.scripts.push((Some("ytune-ubol"), s));
        }
        for host in ext_decl::CSS_HOSTS {
            let (css, st) = ext_decl::specific_css(&root, &rulesets, host);
            log(json!({ "step": "linux-css", "id": id, "host": host, "stats": st }));
            if !css.is_empty() {
                p.css.push((host.to_string(), css));
            }
        }
        let key = format!("{}-wk{}", ext_decl::cache_key(&root, &rulesets), webkit_version());
        log(json!({ "step": "linux-pkg", "id": id, "rulesets": rulesets, "key": key, "lang": lang }));
        p.pkgs.push(Pkg { id, root, rulesets, key });
    }
    log(json!({ "step": "linux-prepared", "ms": t.elapsed().as_millis() as u64 }));
    p
}

fn prepared() -> &'static Prepared {
    static P: OnceLock<Prepared> = OnceLock::new();
    P.get_or_init(prepare)
}

// ---------------- WebKit FFI (symbols of libwebkit2gtk, already linked through webkit2gtk-sys) ----------------

type Ptr = *mut c_void;
type Cb = Option<unsafe extern "C" fn(Ptr, Ptr, Ptr)>;

#[repr(C)]
struct GError {
    domain: u32,
    code: c_int,
    message: *mut c_char,
}

#[allow(clashing_extern_declarations)]
extern "C" {
    fn webkit_user_content_filter_store_new(path: *const c_char) -> Ptr;
    fn webkit_user_content_filter_store_save(store: Ptr, id: *const c_char, source: Ptr, cancellable: Ptr, cb: Cb, data: Ptr);
    fn webkit_user_content_filter_store_save_finish(store: Ptr, res: Ptr, err: *mut *mut GError) -> Ptr;
    fn webkit_user_content_filter_store_load(store: Ptr, id: *const c_char, cancellable: Ptr, cb: Cb, data: Ptr);
    fn webkit_user_content_filter_store_load_finish(store: Ptr, res: Ptr, err: *mut *mut GError) -> Ptr;
    fn webkit_user_content_filter_store_remove(store: Ptr, id: *const c_char, cancellable: Ptr, cb: Cb, data: Ptr);
    fn webkit_user_content_filter_unref(f: Ptr);
    fn webkit_user_content_manager_add_filter(m: Ptr, f: Ptr);
    fn webkit_user_script_new(src: *const c_char, frames: c_int, time: c_int, allow: *const *const c_char, block: *const *const c_char) -> Ptr;
    fn webkit_user_script_new_for_world(src: *const c_char, frames: c_int, time: c_int, world: *const c_char, allow: *const *const c_char, block: *const *const c_char) -> Ptr;
    fn webkit_user_script_unref(s: Ptr);
    fn webkit_user_content_manager_add_script(m: Ptr, s: Ptr);
    fn webkit_user_style_sheet_new(src: *const c_char, frames: c_int, level: c_int, allow: *const *const c_char, block: *const *const c_char) -> Ptr;
    fn webkit_user_style_sheet_unref(s: Ptr);
    fn webkit_user_content_manager_add_style_sheet(m: Ptr, s: Ptr);
    fn g_bytes_new(data: *const c_void, size: usize) -> Ptr;
    fn g_bytes_unref(b: Ptr);
    fn g_error_free(e: *mut GError);
    fn webkit_get_major_version() -> u32;
    fn webkit_get_minor_version() -> u32;
    fn webkit_get_micro_version() -> u32;
}

/// Runtime WebKitGTK version: compiled lists are tied to it.
fn webkit_version() -> String {
    unsafe { format!("{}.{}.{}", webkit_get_major_version(), webkit_get_minor_version(), webkit_get_micro_version()) }
}

/// Pages the scriptlets run in: the player's hosts only (not every ad / third-party frame).
fn script_allow() -> Vec<CString> {
    let mut v: Vec<CString> = vec![];
    for h in ext_decl::HOSTS {
        let p = cstr(&format!("https://{h}/*"));
        if !v.contains(&p) {
            v.push(p);
        }
    }
    v
}

const ALL_FRAMES: c_int = 0; // WEBKIT_USER_CONTENT_INJECT_ALL_FRAMES
const AT_START: c_int = 0; // WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START
const LEVEL_USER: c_int = 0; // WEBKIT_USER_STYLE_LEVEL_USER

unsafe fn take_err(e: *mut GError) -> String {
    if e.is_null() {
        return "unknown".into();
    }
    let m = if (*e).message.is_null() { String::new() } else { CStr::from_ptr((*e).message).to_string_lossy().to_string() };
    g_error_free(e);
    m
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

thread_local! {
    static STORE: Cell<Ptr> = const { Cell::new(std::ptr::null_mut()) };
    /// Content managers waiting for lists being compiled now, per cache key.
    static WAITING: RefCell<Vec<(String, webkit2gtk::UserContentManager)>> = const { RefCell::new(vec![]) };
    static COMPILING: RefCell<Vec<String>> = const { RefCell::new(vec![]) };
}

fn filters_dir(profile: &Path) -> PathBuf {
    profile.join("content-filters")
}

fn store(profile: &Path) -> Ptr {
    STORE.with(|s| {
        if s.get().is_null() {
            let p = cstr(&filters_dir(profile).to_string_lossy());
            s.set(unsafe { webkit_user_content_filter_store_new(p.as_ptr()) });
        }
        s.get()
    })
}

fn ucm_ptr(m: &webkit2gtk::UserContentManager) -> Ptr {
    let p: *mut webkit2gtk::ffi::WebKitUserContentManager = m.to_glib_none().0;
    p as Ptr
}

/// Applies the enabled declarative packages to a new web view (no-op when extensions are off).
pub fn apply(wv: &webkit2gtk::WebView, profile: &Path) {
    if !env_enabled() {
        return;
    }
    let p = prepared();
    if p.pkgs.is_empty() {
        return;
    }
    let Some(ucm) = wv.user_content_manager() else { return };
    let m = ucm_ptr(&ucm);
    let allow_c = script_allow();
    let mut allow: Vec<*const c_char> = allow_c.iter().map(|c| c.as_ptr()).collect();
    allow.push(std::ptr::null());
    unsafe {
        for (world, src) in &p.scripts {
            let s = cstr(src);
            let us = match world {
                None => webkit_user_script_new(s.as_ptr(), ALL_FRAMES, AT_START, allow.as_ptr(), std::ptr::null()),
                Some(w) => {
                    let w = cstr(w);
                    webkit_user_script_new_for_world(s.as_ptr(), ALL_FRAMES, AT_START, w.as_ptr(), allow.as_ptr(), std::ptr::null())
                }
            };
            if !us.is_null() {
                webkit_user_content_manager_add_script(m, us);
                webkit_user_script_unref(us);
            }
        }
        for (host, css) in &p.css {
            let s = cstr(css);
            let a = cstr(&format!("https://{host}/*"));
            let allow = [a.as_ptr(), std::ptr::null()];
            let ss = webkit_user_style_sheet_new(s.as_ptr(), ALL_FRAMES, LEVEL_USER, allow.as_ptr(), std::ptr::null());
            if !ss.is_null() {
                webkit_user_content_manager_add_style_sheet(m, ss);
                webkit_user_style_sheet_unref(ss);
            }
        }
    }
    for pkg in &p.pkgs {
        filters(&ucm, profile, pkg);
    }
}

fn marker(profile: &Path, key: &str) -> PathBuf {
    filters_dir(profile).join(format!("{key}.n"))
}

fn filters(ucm: &webkit2gtk::UserContentManager, profile: &Path, pkg: &Pkg) {
    let n: Option<usize> = std::fs::read_to_string(marker(profile, &pkg.key)).ok().and_then(|s| s.trim().parse().ok());
    if let Some(n) = n {
        return load(ucm, profile, &pkg.key, n);
    }
    compile(ucm, profile, pkg);
}

/// Converts + compiles the lists of `pkg`, adding them to `ucm` (and every other manager waiting on the
/// same key) as each list is saved. Lists keep their ids, so re-adding one replaces it.
fn compile(ucm: &webkit2gtk::UserContentManager, profile: &Path, pkg: &Pkg) {
    WAITING.with(|w| w.borrow_mut().push((pkg.key.clone(), ucm.clone())));
    if COMPILING.with(|c| c.borrow().contains(&pkg.key)) {
        return;
    }
    COMPILING.with(|c| c.borrow_mut().push(pkg.key.clone()));
    let keep: Vec<String> = prepared().pkgs.iter().map(|p| p.key.clone()).collect();
    remove_old(profile, &keep);
    // conversion off the GTK thread; WebKit compiles the lists on its own work queue
    let (tx, rx) = std::sync::mpsc::channel();
    let (root, rulesets, id) = (pkg.root.clone(), pkg.rulesets.clone(), pkg.id.clone());
    std::thread::spawn(move || {
        let t = Instant::now();
        let rules = ext_decl::load_rules(&root, &rulesets);
        let (out, st) = ext_decl::convert_out(&rules);
        let _ = tx.send((ext_decl::chunks(&out), st, t.elapsed().as_millis() as u64));
    });
    let key = pkg.key.clone();
    let profile = profile.to_path_buf();
    gtk::glib::timeout_add_local(Duration::from_millis(50), move || match rx.try_recv() {
        Ok((chunks, st, ms)) => {
            log(json!({ "step": "linux-filter-compiled", "id": id, "key": key, "rules_in": st.rules_in, "rules_out": st.rules_out, "dropped": st.dropped(), "stats": st, "lists": chunks.len(), "ms": ms }));
            save_all(&profile, &key, chunks);
            gtk::glib::ControlFlow::Break
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
        Err(_) => {
            log(json!({ "step": "linux-filter-error", "key": key, "e": "converter thread died" }));
            gtk::glib::ControlFlow::Break
        }
    });
}

struct SaveData {
    key: String,
    profile: PathBuf,
    total: usize,
    left: Rc<Cell<usize>>,
    ok: Rc<Cell<bool>>,
    started: Instant,
}

use std::rc::Rc;

fn save_all(profile: &Path, key: &str, chunks: Vec<String>) {
    let total = chunks.len();
    let left = Rc::new(Cell::new(total));
    let ok = Rc::new(Cell::new(true));
    let started = Instant::now();
    let st = store(profile);
    for (i, c) in chunks.into_iter().enumerate() {
        let id = cstr(&format!("{key}-{i}"));
        let d = Box::new(SaveData { key: key.to_string(), profile: profile.to_path_buf(), total, left: left.clone(), ok: ok.clone(), started });
        unsafe {
            let bytes = g_bytes_new(c.as_ptr() as *const c_void, c.len());
            webkit_user_content_filter_store_save(st, id.as_ptr(), bytes, std::ptr::null_mut(), Some(saved), Box::into_raw(d) as Ptr);
            g_bytes_unref(bytes);
        }
    }
}

unsafe extern "C" fn saved(src: Ptr, res: Ptr, data: Ptr) {
    let d = Box::from_raw(data as *mut SaveData);
    let mut err: *mut GError = std::ptr::null_mut();
    let f = webkit_user_content_filter_store_save_finish(src, res, &mut err);
    if f.is_null() {
        d.ok.set(false);
        log(json!({ "step": "linux-filter-error", "key": d.key, "e": take_err(err) }));
    } else {
        add_to_waiting(&d.key, f);
        webkit_user_content_filter_unref(f);
    }
    d.left.set(d.left.get().saturating_sub(1));
    if d.left.get() == 0 {
        WAITING.with(|w| w.borrow_mut().retain(|(k, _)| *k != d.key));
        COMPILING.with(|c| c.borrow_mut().retain(|k| *k != d.key));
        if d.ok.get() {
            let _ = std::fs::write(marker(&d.profile, &d.key), d.total.to_string());
        }
        log(json!({ "step": "linux-filter-saved", "key": d.key, "lists": d.total, "ok": d.ok.get(), "ms": d.started.elapsed().as_millis() as u64 }));
    }
}

fn add_to_waiting(key: &str, f: Ptr) {
    WAITING.with(|w| {
        for (k, m) in w.borrow().iter() {
            if k == key {
                unsafe { webkit_user_content_manager_add_filter(ucm_ptr(m), f) };
            }
        }
    });
}

struct LoadData {
    ucm: webkit2gtk::UserContentManager,
    key: String,
    profile: PathBuf,
    i: usize,
    n: usize,
    started: Instant,
}

fn load(ucm: &webkit2gtk::UserContentManager, profile: &Path, key: &str, n: usize) {
    let st = store(profile);
    let started = Instant::now();
    for i in 0..n {
        let id = cstr(&format!("{key}-{i}"));
        let d = Box::new(LoadData { ucm: ucm.clone(), key: key.to_string(), profile: profile.to_path_buf(), i, n, started });
        unsafe { webkit_user_content_filter_store_load(st, id.as_ptr(), std::ptr::null_mut(), Some(loaded), Box::into_raw(d) as Ptr) };
    }
}

unsafe extern "C" fn loaded(src: Ptr, res: Ptr, data: Ptr) {
    let d = Box::from_raw(data as *mut LoadData);
    let mut err: *mut GError = std::ptr::null_mut();
    let f = webkit_user_content_filter_store_load_finish(src, res, &mut err);
    if f.is_null() {
        // stale cache (store format changed, file gone): compile now, this session stays filtered
        let _ = std::fs::remove_file(marker(&d.profile, &d.key));
        log(json!({ "step": "linux-filter-error", "key": d.key, "list": d.i, "e": take_err(err), "recompile": true }));
        if let Some(pkg) = prepared().pkgs.iter().find(|p| p.key == d.key) {
            compile(&d.ucm, &d.profile, pkg);
        }
        return;
    }
    webkit_user_content_manager_add_filter(ucm_ptr(&d.ucm), f);
    webkit_user_content_filter_unref(f);
    if d.i + 1 == d.n {
        log(json!({ "step": "linux-filter-loaded", "key": d.key, "lists": d.n, "cached": true, "ms": d.started.elapsed().as_millis() as u64 }));
    }
}

/// Removes lists of keys no enabled package uses (another package version, converter or WebKit) from
/// the store. Best effort.
fn remove_old(profile: &Path, keep: &[String]) {
    let Ok(rd) = std::fs::read_dir(filters_dir(profile)) else { return };
    let st = store(profile);
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(old) = name.strip_suffix(".n").filter(|k| k.starts_with("ubol-") && !keep.iter().any(|x| x == k)) else { continue };
        let n: usize = std::fs::read_to_string(e.path()).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        for i in 0..n {
            let id = cstr(&format!("{old}-{i}"));
            unsafe { webkit_user_content_filter_store_remove(st, id.as_ptr(), std::ptr::null_mut(), None, std::ptr::null_mut()) };
        }
        let _ = std::fs::remove_file(e.path());
        log(json!({ "step": "linux-filter-removed", "key": old, "lists": n }));
    }
}
