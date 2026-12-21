// Browser extensions (alpha, Windows/WebView2 only for now): the store on disk, the YTune catalog and
// installing / removing. No webview code here: the players (Lite in-process and the service) read
// `active()` when they create the shared WebView2 environment and sync the profile from `Registry`.
//
// <data_dir>/extensions/
//   registry.json        {"schema":1,"extensions":[Entry..],"pending_remove":[webview ids]}
//   <id>/<version>/...   unpacked package, never modified after install (WebView2 drops an
//                        extension whose files change)
//
// Catalog: CATALOG_URL, schema 1 (see `Catalog`). Install = HTTPS download (size cap), sha256 check,
// safe unzip (no traversal, absolute paths, drive letters, ADS names or symlinks), manifest.json at
// the root, then the registry entry.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const CATALOG_URL: &str = "https://raw.githubusercontent.com/NetoTTT/ytune-extensions/main/index.json";
/// Biggest package we download or unpack (compressed and unpacked).
pub const MAX_PACKAGE: u64 = 50 << 20;
pub const MAX_UNPACKED: u64 = 200 << 20;
const MAX_ENTRIES: usize = 20_000;

fn log(p: Value) {
    crate::log::log("ext", p);
}

/// <data_dir>/extensions
pub fn root() -> PathBuf {
    crate::paths::data_dir().join("extensions")
}

/// This OS as the catalog names it.
pub fn os_name() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "android") {
        "android"
    } else {
        "other"
    }
}

// ---------------- versions ----------------

/// Compares dotted versions ("2025.1218.1234" vs "2025.1220.0"): numeric parts as numbers, others as
/// text, missing parts count as 0.
pub fn version_cmp(a: &str, b: &str) -> Ordering {
    let parts = |v: &str| -> Vec<String> { v.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).map(String::from).collect() };
    let (pa, pb) = (parts(a), parts(b));
    for i in 0..pa.len().max(pb.len()) {
        let x = pa.get(i).map(String::as_str).unwrap_or("0");
        let y = pb.get(i).map(String::as_str).unwrap_or("0");
        let o = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            _ => x.cmp(y),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    Ordering::Equal
}

// ---------------- sha256 ----------------

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// The data's sha256 matches `want` (hex, case-insensitive).
pub fn sha256_ok(data: &[u8], want: &str) -> bool {
    let w = want.trim().to_ascii_lowercase();
    w.len() == 64 && sha256_hex(data) == w
}

// ---------------- catalog ----------------

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Package {
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct CatalogExt {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub description_pt: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub homepage: String,
    #[serde(default)]
    pub source: String,
    pub version: String,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub min_ytune: String,
    /// Per-platform minimum, e.g. {"linux": "0.3.1"}: wins over `min_ytune` for that OS (optional,
    /// schema 1 stays valid; older apps ignore it and keep reading `min_ytune`).
    #[serde(default)]
    pub min_ytune_by_platform: std::collections::BTreeMap<String, String>,
    pub package: Package,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub host_permissions: Vec<String>,
    #[serde(default)]
    pub validated: Value,
    #[serde(default)]
    pub pending_validation: bool,
    /// Per-platform tier, e.g. {"linux": "declarative"} (Linux has no extension runtime: only the
    /// package's static rules, scriptlets and CSS are applied). Absent = the full runtime.
    #[serde(default)]
    pub tiers: std::collections::BTreeMap<String, String>,
}

impl CatalogExt {
    /// The description in the UI language (Portuguese has its own; everything else English).
    pub fn description_for(&self, lang: &str) -> &str {
        if lang == "pt" && !self.description_pt.is_empty() {
            &self.description_pt
        } else {
            &self.description
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Catalog {
    pub schema: u32,
    #[serde(default)]
    pub updated: String,
    #[serde(default)]
    pub extensions: Vec<CatalogExt>,
}

pub fn parse_catalog(text: &str) -> Result<Catalog, String> {
    let c: Catalog = serde_json::from_str(text).map_err(|e| format!("catalog: {e}"))?;
    if c.schema != 1 {
        return Err(format!("catalog: unsupported schema {}", c.schema));
    }
    Ok(c)
}

impl Catalog {
    /// Entries for this OS and app version, without the ones still waiting for validation and
    /// without unusable ids.
    pub fn visible(&self, os: &str, app_version: &str) -> Vec<&CatalogExt> {
        self.extensions
            .iter()
            .filter(|e| !e.pending_validation && valid_id(&e.id))
            .filter(|e| e.platforms.iter().any(|p| p == os))
            .filter(|e| {
                let min = e.min_ytune_by_platform.get(os).unwrap_or(&e.min_ytune);
                min.is_empty() || version_cmp(app_version, min) != Ordering::Less
            })
            .collect()
    }
}

pub fn fetch_catalog(agent: &ureq::Agent) -> Result<Catalog, String> {
    let r = (|| {
        let mut res = agent.get(CATALOG_URL).call().map_err(|e| e.to_string())?;
        let text = res.body_mut().with_config().limit(4 << 20).read_to_string().map_err(|e| e.to_string())?;
        parse_catalog(&text)
    })();
    match &r {
        Ok(c) => log(json!({ "step": "catalog", "ok": true, "count": c.extensions.len(), "updated": c.updated })),
        Err(e) => log(json!({ "step": "catalog", "ok": false, "e": e })),
    }
    r
}

/// Ids become folder names: lowercase letters, digits, '.', '-', '_' (not first), at most 64.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with(['_', '.', '-'])
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_'))
        && !id.contains("..")
}

fn valid_version(v: &str) -> bool {
    !v.is_empty() && v.len() <= 32 && !v.starts_with('.') && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')) && !v.contains("..")
}

// ---------------- registry ----------------

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub version: String,
    /// "catalog" | "manual"
    pub source: String,
    /// Unpacked folder (<root>/<id>/<version>).
    pub path: String,
    pub enabled: bool,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub installed_at: u64,
    /// The id WebView2 gave the extension when it was added to the profile.
    #[serde(default)]
    pub webview_ext_id: Option<String>,
    /// The folder that was added to the profile (a newer version is added again).
    #[serde(default)]
    pub webview_path: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Registry {
    #[serde(default = "one")]
    pub schema: u32,
    #[serde(default)]
    pub extensions: Vec<Entry>,
    /// WebView2 ids of uninstalled extensions still to remove from the profile.
    #[serde(default)]
    pub pending_remove: Vec<String>,
}

fn one() -> u32 {
    1
}

impl Registry {
    pub fn load_from(dir: &Path) -> Registry {
        std::fs::read_to_string(dir.join("registry.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Registry { schema: 1, ..Default::default() })
    }

    pub fn load() -> Registry {
        Self::load_from(&root())
    }

    pub fn save_to(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let tmp = dir.join("registry.json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self).unwrap()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, dir.join("registry.json")).map_err(|e| e.to_string())
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&root())
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.extensions.iter().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Entry> {
        self.extensions.iter_mut().find(|e| e.id == id)
    }

    /// Adds or replaces (same id); a replaced entry keeps its enabled state and profile id.
    pub fn upsert(&mut self, mut e: Entry) {
        if let Some(old) = self.get_mut(&e.id) {
            e.enabled = old.enabled;
            e.webview_ext_id = old.webview_ext_id.take();
            e.webview_path = old.webview_path.take();
            *old = e;
        } else {
            self.extensions.push(e);
        }
    }

    /// Drops the entry; its profile id goes to `pending_remove`.
    pub fn remove(&mut self, id: &str) -> Option<Entry> {
        let i = self.extensions.iter().position(|e| e.id == id)?;
        let e = self.extensions.remove(i);
        if let Some(w) = &e.webview_ext_id {
            if !self.pending_remove.contains(w) {
                self.pending_remove.push(w.clone());
            }
        }
        Some(e)
    }

    pub fn any_enabled(&self) -> bool {
        self.extensions.iter().any(|e| e.enabled)
    }
}

/// settings.json "extensions_enabled" (master switch, off by default).
pub fn master_on() -> bool {
    std::fs::read_to_string(crate::paths::data_dir().join("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v["extensions_enabled"].as_bool())
        .unwrap_or(false)
}

/// Sets settings.json "extensions_enabled", keeping every other key (front ends without the
/// desktop app's settings object: the TUI and the `ytune ext` commands).
pub fn set_master(on: bool) -> Result<(), String> {
    let p = crate::paths::data_dir().join("settings.json");
    let mut v = std::fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    v["extensions_enabled"] = json!(on);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())?;
    log(json!({ "step": "master", "enabled": on }));
    Ok(())
}

/// Should the shared WebView2 environment be created with extensions enabled? Master switch on and at
/// least one extension enabled. Read once, when the environment is created.
pub fn active() -> bool {
    master_on() && Registry::load().any_enabled()
}

/// What a player runs with, as a comparable string: whether the environment has extensions on, and
/// (only then) the enabled extensions with their versions. The players record it when they start
/// (`effective`); the app compares it with `state_signature(desired_env(master, reg), reg)` of the
/// saved state and offers a restart when they differ.
pub fn state_signature(env_on: bool, reg: &Registry) -> String {
    if !env_on {
        return "off".into();
    }
    let mut v: Vec<String> = reg.extensions.iter().filter(|e| e.enabled).map(|e| format!("{}@{}", e.id, e.version)).collect();
    v.sort();
    format!("on|{}", v.join(","))
}

/// The environment option a player would start with now.
pub fn desired_env(master: bool, reg: &Registry) -> bool {
    master && reg.any_enabled()
}

/// Does the running player (`effective`, None when it has not started) differ from the saved state?
pub fn needs_restart(effective: Option<&str>, master: bool, reg: &Registry) -> bool {
    effective.is_some_and(|e| e != state_signature(desired_env(master, reg), reg))
}

/// Deletes version folders no entry points at (old versions after an update, leftovers of
/// uninstalls whose files were busy). Best effort.
pub fn gc() {
    let reg = Registry::load();
    let Ok(ids) = std::fs::read_dir(root()) else { return };
    for d in ids.flatten().filter(|d| d.path().is_dir()) {
        let id = d.file_name().to_string_lossy().to_string();
        let keep = reg.get(&id).map(|e| PathBuf::from(&e.path));
        if keep.is_none() {
            if std::fs::remove_dir_all(d.path()).is_ok() {
                log(json!({ "step": "gc", "removed": d.path().display().to_string() }));
            }
            continue;
        }
        for v in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
            if Some(v.path()) != keep && v.path().is_dir() && std::fs::remove_dir_all(v.path()).is_ok() {
                log(json!({ "step": "gc", "removed": v.path().display().to_string() }));
            }
        }
    }
}

// ---------------- zip ----------------

/// A zip entry name -> a safe relative path, or None (traversal, absolute, drive letter, ADS name,
/// empty). Directory entries end with '/'.
pub fn safe_rel_path(name: &str) -> Option<PathBuf> {
    let n = name.replace('\\', "/");
    if n.starts_with('/') || n.contains(':') || n.contains('\0') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in n.split('/').filter(|p| !p.is_empty()) {
        if part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        let c = Path::new(part).components().next();
        if !matches!(c, Some(Component::Normal(_))) {
            return None;
        }
        out.push(part);
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

struct ZipEntry {
    name: String,
    method: u16,
    comp: u64,
    size: u64,
    offset: u64,
    symlink: bool,
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    b.get(i..i + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    b.get(i..i + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// Central directory of a (non-zip64) zip.
fn zip_entries(b: &[u8]) -> Result<Vec<ZipEntry>, String> {
    let bad = || "zip: damaged archive".to_string();
    let lo = b.len().saturating_sub(22 + 65535);
    let eocd = (lo..b.len().saturating_sub(21)).rev().find(|&i| u32_at(b, i) == Some(0x0605_4b50)).ok_or_else(bad)?;
    let count = u16_at(b, eocd + 10).ok_or_else(bad)? as usize;
    let mut p = u32_at(b, eocd + 16).ok_or_else(bad)? as usize;
    if count == 0xffff || p == 0xffff_ffff {
        return Err("zip: zip64 is not supported".into());
    }
    if count > MAX_ENTRIES {
        return Err("zip: too many files".into());
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if u32_at(b, p) != Some(0x0201_4b50) {
            return Err(bad());
        }
        let flags = u16_at(b, p + 8).ok_or_else(bad)?;
        let method = u16_at(b, p + 10).ok_or_else(bad)?;
        let comp = u32_at(b, p + 20).ok_or_else(bad)? as u64;
        let size = u32_at(b, p + 24).ok_or_else(bad)? as u64;
        let nl = u16_at(b, p + 28).ok_or_else(bad)? as usize;
        let el = u16_at(b, p + 30).ok_or_else(bad)? as usize;
        let cl = u16_at(b, p + 32).ok_or_else(bad)? as usize;
        let made_by = u16_at(b, p + 4).ok_or_else(bad)? >> 8;
        let ext_attr = u32_at(b, p + 38).ok_or_else(bad)?;
        let offset = u32_at(b, p + 42).ok_or_else(bad)? as u64;
        let name = b.get(p + 46..p + 46 + nl).ok_or_else(bad)?;
        if flags & 1 != 0 {
            return Err("zip: encrypted files are not supported".into());
        }
        // unix "made by" with S_IFLNK
        let symlink = made_by == 3 && (ext_attr >> 16) & 0o170000 == 0o120000;
        out.push(ZipEntry { name: String::from_utf8_lossy(name).to_string(), method, comp, size, offset, symlink });
        p += 46 + nl + el + cl;
    }
    Ok(out)
}

/// Unpacks `zip` into `dest` (created). Refuses unsafe names, symlinks, unknown methods and archives
/// that unpack to more than MAX_UNPACKED.
pub fn unzip(zip: &[u8], dest: &Path) -> Result<(), String> {
    let entries = zip_entries(zip)?;
    let total: u64 = entries.iter().map(|e| e.size).sum();
    if total > MAX_UNPACKED {
        return Err("zip: unpacked size too big".into());
    }
    // check everything before writing anything
    let mut plan = Vec::with_capacity(entries.len());
    for e in &entries {
        if e.symlink {
            return Err(format!("zip: symbolic link refused ({})", e.name));
        }
        let rel = safe_rel_path(&e.name).ok_or_else(|| format!("zip: unsafe path refused ({})", e.name))?;
        if e.method != 0 && e.method != 8 {
            return Err(format!("zip: unsupported compression ({})", e.name));
        }
        plan.push((e, rel, e.name.ends_with('/') || e.name.ends_with('\\')));
    }
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    for (e, rel, dir) in plan {
        let path = dest.join(&rel);
        if dir {
            std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            continue;
        }
        let o = e.offset as usize;
        if u32_at(zip, o) != Some(0x0403_4b50) {
            return Err("zip: damaged archive".into());
        }
        let nl = u16_at(zip, o + 26).unwrap_or(0) as usize;
        let el = u16_at(zip, o + 28).unwrap_or(0) as usize;
        let start = o + 30 + nl + el;
        let data = zip.get(start..start + e.comp as usize).ok_or("zip: damaged archive")?;
        let bytes = if e.method == 0 {
            data.to_vec()
        } else {
            let mut out = Vec::with_capacity(e.size as usize);
            flate2::read::DeflateDecoder::new(data).take(e.size + 1).read_to_end(&mut out).map_err(|x| format!("zip: {x}"))?;
            out
        };
        if bytes.len() as u64 != e.size {
            return Err(format!("zip: size mismatch ({})", e.name));
        }
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ---------------- manifest ----------------

/// The folder holding manifest.json: `dir` itself, or its single subfolder (zips made of a folder).
pub fn package_root(dir: &Path) -> Option<PathBuf> {
    if dir.join("manifest.json").is_file() {
        return Some(dir.to_path_buf());
    }
    let subs: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().collect();
    match subs.as_slice() {
        [one] if one.path().join("manifest.json").is_file() => Some(one.path()),
        _ => None,
    }
}

/// (name, version) from an unpacked package; "__MSG_x__" names resolved from _locales.
pub fn read_manifest(dir: &Path) -> Result<(String, String), String> {
    let text = std::fs::read_to_string(dir.join("manifest.json")).map_err(|_| "manifest.json not found at the package root".to_string())?;
    let m: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("manifest.json: {e}"))?;
    if m["manifest_version"].as_u64() != Some(3) {
        return Err("manifest.json: only manifest_version 3 is supported".into());
    }
    let version = m["version"].as_str().ok_or("manifest.json: no version")?.to_string();
    let mut name = m["name"].as_str().ok_or("manifest.json: no name")?.to_string();
    if let Some(key) = name.strip_prefix("__MSG_").and_then(|k| k.strip_suffix("__")) {
        let loc = m["default_locale"].as_str().unwrap_or("en");
        let msgs = std::fs::read_to_string(dir.join("_locales").join(loc).join("messages.json")).ok().and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok());
        if let Some(msgs) = msgs {
            let found = msgs.as_object().and_then(|o| o.iter().find(|(k, _)| k.eq_ignore_ascii_case(key))).and_then(|(_, v)| v["message"].as_str());
            if let Some(n) = found {
                name = n.to_string();
            }
        }
    }
    Ok((name, version))
}

// ---------------- install / uninstall ----------------

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn tmp_dir(root: &Path) -> PathBuf {
    root.join(format!(".tmp-{}-{}", std::process::id(), now()))
}

/// Moves the unpacked package (its manifest root inside `tmp`) to <root>/<id>/<version>.
fn place(root: &Path, tmp: &Path, id: &str, version: &str) -> Result<PathBuf, String> {
    let pkg = package_root(tmp).ok_or("manifest.json not found at the package root")?;
    let dest = root.join(id).join(version);
    if dest.exists() {
        // same version again: the folder may be in use by the player; keep the existing files
        let _ = std::fs::remove_dir_all(tmp);
        return Ok(dest);
    }
    std::fs::create_dir_all(dest.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::rename(&pkg, &dest).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(tmp);
    Ok(dest)
}

/// Checks a downloaded catalog package and installs it under `root` (registry updated).
pub fn install_package(root: &Path, c: &CatalogExt, zip: &[u8]) -> Result<Entry, String> {
    if !valid_id(&c.id) || !valid_version(&c.version) {
        return Err("catalog: invalid id or version".into());
    }
    if zip.len() as u64 > MAX_PACKAGE {
        return Err("package too big".into());
    }
    if !sha256_ok(zip, &c.package.sha256) {
        return Err("sha256 mismatch: download refused".into());
    }
    let tmp = tmp_dir(root);
    let r = unzip(zip, &tmp).and_then(|_| {
        let pkg = package_root(&tmp).ok_or("manifest.json not found at the package root")?;
        read_manifest(&pkg)
    });
    let (name, _) = match r {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
    };
    let dest = place(root, &tmp, &c.id, &c.version)?;
    let e = Entry {
        id: c.id.clone(),
        name: if c.name.is_empty() { name } else { c.name.clone() },
        version: c.version.clone(),
        source: "catalog".into(),
        path: dest.display().to_string(),
        enabled: true,
        sha256: Some(c.package.sha256.to_ascii_lowercase()),
        installed_at: now(),
        webview_ext_id: None,
        webview_path: None,
    };
    let mut reg = Registry::load_from(root);
    reg.upsert(e);
    reg.save_to(root)?;
    Ok(reg.get(&c.id).cloned().unwrap())
}

/// Downloads (HTTPS only, size cap) and installs a catalog entry.
pub fn install_from_catalog(agent: &ureq::Agent, c: &CatalogExt) -> Result<Entry, String> {
    let r = (|| {
        if !c.package.url.starts_with("https://") {
            return Err("package url must be https".to_string());
        }
        if c.package.size > MAX_PACKAGE {
            return Err("package too big".into());
        }
        let mut res = agent.get(&c.package.url).call().map_err(|e| format!("download: {e}"))?;
        let mut data = Vec::new();
        res.body_mut().with_config().limit(MAX_PACKAGE).reader().read_to_end(&mut data).map_err(|e| format!("download: {e}"))?;
        install_package(&root(), c, &data)
    })();
    match &r {
        Ok(e) => log(json!({ "step": "install", "ok": true, "id": e.id, "version": e.version, "source": "catalog" })),
        Err(e) => log(json!({ "step": "install", "ok": false, "id": c.id, "version": c.version, "e": e })),
    }
    r
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').chars().take(48).collect::<String>();
    if out.is_empty() { "extension".into() } else { out }
}

fn copy_dir(from: &Path, to: &Path, budget: &mut u64) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for d in std::fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        let ft = d.file_type().map_err(|e| e.to_string())?;
        if ft.is_symlink() {
            continue; // never follow links out of the package
        }
        let dest = to.join(d.file_name());
        if ft.is_dir() {
            copy_dir(&d.path(), &dest, budget)?;
        } else if ft.is_file() {
            let n = std::fs::copy(d.path(), &dest).map_err(|e| e.to_string())?;
            *budget = budget.checked_sub(n).ok_or("package too big")?;
        }
    }
    Ok(())
}

/// Manual install from a folder with manifest.json or a .zip of one. Not validated by YTune.
pub fn install_manual(root: &Path, src: &Path) -> Result<Entry, String> {
    let tmp = tmp_dir(root);
    let r = (|| {
        if src.is_dir() {
            let pkg = package_root(src).ok_or("manifest.json not found at the folder root")?;
            copy_dir(&pkg, &tmp.join("pkg"), &mut MAX_UNPACKED.clone())?;
        } else {
            let meta = std::fs::metadata(src).map_err(|e| e.to_string())?;
            if meta.len() > MAX_PACKAGE {
                return Err("package too big".into());
            }
            let data = std::fs::read(src).map_err(|e| e.to_string())?;
            unzip(&data, &tmp)?;
        }
        let pkg = package_root(&tmp).ok_or("manifest.json not found at the package root")?;
        read_manifest(&pkg)
    })();
    let (name, version) = match r {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            log(json!({ "step": "install", "ok": false, "source": "manual", "src": src.display().to_string(), "e": e }));
            return Err(e);
        }
    };
    let id = format!("manual.{}", slug(&name));
    let ver = if valid_version(&version) { version.clone() } else { slug(&version) };
    let dest = place(root, &tmp, &id, &ver)?;
    let mut reg = Registry::load_from(root);
    reg.upsert(Entry {
        id: id.clone(),
        name,
        version,
        source: "manual".into(),
        path: dest.display().to_string(),
        enabled: true,
        sha256: None,
        installed_at: now(),
        webview_ext_id: None,
        webview_path: None,
    });
    reg.save_to(root)?;
    let e = reg.get(&id).cloned().unwrap();
    log(json!({ "step": "install", "ok": true, "id": e.id, "version": e.version, "source": "manual" }));
    Ok(e)
}

/// Removes the entry and its files (files a running player still holds are left to `gc`); the
/// profile copy is removed by the player at its next start.
pub fn uninstall(root: &Path, id: &str) -> Result<(), String> {
    let mut reg = Registry::load_from(root);
    let e = reg.remove(id).ok_or("not installed")?;
    reg.save_to(root)?;
    let files = if valid_id(&e.id) { std::fs::remove_dir_all(root.join(&e.id)).map_err(|x| x.to_string()) } else { Ok(()) };
    log(json!({ "step": "uninstall", "id": id, "version": e.version, "files_removed": files.is_ok(), "e": files.err() }));
    Ok(())
}

/// Turns one extension on or off (applies when the player starts again).
pub fn set_enabled(root: &Path, id: &str, on: bool) -> Result<(), String> {
    let mut reg = Registry::load_from(root);
    reg.get_mut(id).ok_or("not installed")?.enabled = on;
    reg.save_to(root)?;
    log(json!({ "step": "toggle", "id": id, "enabled": on }));
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn restart_needed_only_when_saved_state_differs_from_running() {
        use super::*;
        let ent = |id: &str, v: &str, on: bool| Entry { id: id.into(), version: v.into(), enabled: on, ..Default::default() };
        let mut reg = Registry { schema: 1, extensions: vec![ent("ubol", "1", true), ent("x", "2", false)], pending_remove: vec![] };
        let running = state_signature(true, &reg);
        assert_eq!(running, "on|ubol@1");
        assert!(!needs_restart(None, false, &reg), "player not started: nothing to restart");
        assert!(!needs_restart(Some(&running), true, &reg));
        assert!(needs_restart(Some(&running), false, &reg), "master saved off, env still on");
        assert!(needs_restart(Some("off"), true, &reg), "master saved on, env started off");
        assert!(!needs_restart(Some("off"), false, &reg));
        reg.extensions[1].enabled = true;
        assert!(needs_restart(Some(&running), true, &reg), "another extension enabled");
        reg.extensions[1].enabled = false;
        reg.extensions[0].version = "2".into();
        assert!(needs_restart(Some(&running), true, &reg), "updated version");
        reg.extensions[0].enabled = false;
        assert!(!needs_restart(Some("off"), true, &reg), "master on but nothing enabled: env stays off");
        assert!(needs_restart(Some(&running), true, &reg), "only extension disabled");
        reg.extensions.clear();
        assert!(needs_restart(Some(&running), true, &reg), "removed");
    }

    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ytune-ext-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// Minimal zip writer for the tests (stored or deflated entries).
    fn make_zip(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
        use std::io::Write;
        let (mut out, mut cd) = (Vec::new(), Vec::new());
        for (name, data, deflate) in files {
            let body = if *deflate {
                let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(data).unwrap();
                e.finish().unwrap()
            } else {
                data.to_vec()
            };
            let off = out.len() as u32;
            let method: u16 = if *deflate { 8 } else { 0 };
            out.extend(0x0403_4b50u32.to_le_bytes());
            out.extend([20, 0, 0, 0]);
            out.extend(method.to_le_bytes());
            out.extend([0; 8]); // time, date, crc
            out.extend((body.len() as u32).to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(name.as_bytes());
            out.extend(&body);
            cd.extend(0x0201_4b50u32.to_le_bytes());
            cd.extend([20, 0, 20, 0, 0, 0]);
            cd.extend(method.to_le_bytes());
            cd.extend([0; 8]);
            cd.extend((body.len() as u32).to_le_bytes());
            cd.extend((data.len() as u32).to_le_bytes());
            cd.extend((name.len() as u16).to_le_bytes());
            cd.extend([0; 12]); // extra, comment, disk, int attr, ext attr (2+2+2+2+4)
            cd.extend(off.to_le_bytes());
            cd.extend(name.as_bytes());
        }
        let cd_off = out.len() as u32;
        let n = files.len() as u16;
        out.extend(&cd);
        out.extend(0x0605_4b50u32.to_le_bytes());
        out.extend([0; 4]);
        out.extend(n.to_le_bytes());
        out.extend(n.to_le_bytes());
        out.extend((cd.len() as u32).to_le_bytes());
        out.extend(cd_off.to_le_bytes());
        out.extend([0; 2]);
        out
    }

    const MANIFEST: &[u8] = br#"{"manifest_version":3,"name":"__MSG_extName__","version":"2025.1218.1234","default_locale":"en"}"#;
    const MESSAGES: &[u8] = br#"{"extName":{"message":"uBlock Origin Lite"}}"#;

    fn catalog_json(sha: &str) -> String {
        json!({
            "schema": 1, "updated": "2026-12-20",
            "extensions": [
                { "id": "ubol", "name": "uBlock Origin Lite", "description": "Blocker", "description_pt": "Bloqueador",
                  "author": "Raymond Hill", "license": "GPL-3.0", "homepage": "https://x", "source": "https://y",
                  "version": "2025.1218.1234", "platforms": ["windows"], "min_ytune": "0.2.0",
                  "package": { "url": "https://example.com/ubol.zip", "sha256": sha, "size": 10 },
                  "permissions": ["declarativeNetRequest", "scripting"], "host_permissions": ["<all_urls>"],
                  "validated": { "by": "ytune", "date": "2026-12-20" } },
                { "id": "pending", "name": "P", "version": "1", "platforms": ["windows"], "pending_validation": true,
                  "package": { "url": "https://e/p.zip", "sha256": "00" } },
                { "id": "linuxonly", "name": "L", "version": "1", "platforms": ["linux"],
                  "package": { "url": "https://e/l.zip", "sha256": "00" } },
                { "id": "future", "name": "F", "version": "1", "platforms": ["windows"], "min_ytune": "9.0.0",
                  "package": { "url": "https://e/f.zip", "sha256": "00" } },
                { "id": "../evil", "name": "E", "version": "1", "platforms": ["windows"],
                  "package": { "url": "https://e/e.zip", "sha256": "00" } }
            ]
        })
        .to_string()
    }

    #[test]
    fn catalog_parses_and_filters() {
        let c = parse_catalog(&catalog_json("ab")).unwrap();
        assert_eq!(c.extensions.len(), 5);
        let v = c.visible("windows", "0.2.9");
        assert_eq!(v.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["ubol"]);
        assert_eq!(v[0].description_for("pt"), "Bloqueador");
        assert_eq!(v[0].description_for("de"), "Blocker");
        assert_eq!(v[0].package.size, 10);
        assert_eq!(c.visible("linux", "0.2.9").len(), 1);
        assert!(parse_catalog(r#"{"schema":2,"extensions":[]}"#).is_err());
        assert!(parse_catalog("not json").is_err());
    }

    #[test]
    fn min_version_per_platform() {
        // uBOL: Windows since 0.2.0, Linux (declarative tier) only from 0.3.1
        let j = json!({ "schema": 1, "extensions": [
            { "id": "ubol", "name": "U", "version": "1", "platforms": ["windows", "linux"], "min_ytune": "0.2.0",
              "min_ytune_by_platform": { "linux": "0.3.1" }, "tiers": { "windows": "native", "linux": "declarative" },
              "package": { "url": "https://e/u.zip", "sha256": "00" } }
        ] });
        let c = parse_catalog(&j.to_string()).unwrap();
        assert_eq!(c.visible("windows", "0.3.0").len(), 1);
        assert_eq!(c.visible("linux", "0.3.0").len(), 0);
        assert_eq!(c.visible("linux", "0.3.1").len(), 1);
        assert_eq!(c.visible("windows", "0.1.9").len(), 0);
        assert_eq!(c.extensions[0].tiers.get("linux").map(String::as_str), Some("declarative"));
    }

    #[test]
    fn versions_compare() {
        assert_eq!(version_cmp("2025.1218.1234", "2025.1220.0"), Ordering::Less);
        assert_eq!(version_cmp("1.10", "1.9"), Ordering::Greater);
        assert_eq!(version_cmp("1.0", "1"), Ordering::Equal);
        assert_eq!(version_cmp("v0.3.0", "0.2.9"), Ordering::Greater);
    }

    #[test]
    fn sha_is_checked() {
        let h = sha256_hex(b"abc");
        assert_eq!(h, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(sha256_ok(b"abc", &h.to_uppercase()));
        assert!(!sha256_ok(b"abd", &h));
        assert!(!sha256_ok(b"abc", ""));
    }

    #[test]
    fn unsafe_zip_paths_are_refused() {
        for bad in ["../x", "a/../../x", "/etc/x", "\\x", "C:/x", "c:x", "a/b:ads", "..\\x"] {
            assert!(safe_rel_path(bad).is_none(), "{bad}");
        }
        assert_eq!(safe_rel_path("a/./b.js"), Some(PathBuf::from("a").join("b.js")));
        assert_eq!(safe_rel_path("_locales/en/messages.json"), Some(PathBuf::from("_locales/en/messages.json")));
        let d = tmp("trav");
        let z = make_zip(&[("manifest.json", MANIFEST, false), ("../evil.txt", b"x", false)]);
        assert!(unzip(&z, &d).is_err());
        assert!(!d.join("manifest.json").exists(), "nothing written before the check");
        assert!(!d.parent().unwrap().join("evil.txt").exists());
    }

    #[test]
    fn zip_unpacks_stored_and_deflated() {
        let d = tmp("unzip");
        let z = make_zip(&[("manifest.json", MANIFEST, true), ("_locales/en/messages.json", MESSAGES, false), ("js/", b"", false)]);
        unzip(&z, &d).unwrap();
        assert_eq!(std::fs::read(d.join("manifest.json")).unwrap(), MANIFEST);
        assert_eq!(read_manifest(&d).unwrap(), ("uBlock Origin Lite".to_string(), "2025.1218.1234".to_string()));
        assert!(d.join("js").is_dir());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn registry_roundtrip_and_install_uninstall() {
        let root = tmp("reg");
        let z = make_zip(&[("manifest.json", MANIFEST, true), ("_locales/en/messages.json", MESSAGES, true)]);
        let mut c = parse_catalog(&catalog_json(&sha256_hex(&z))).unwrap().extensions.remove(0);
        // wrong hash: refused, nothing installed
        let mut bad = c.clone();
        bad.package.sha256 = sha256_hex(b"other");
        assert!(install_package(&root, &bad, &z).is_err());
        assert!(Registry::load_from(&root).extensions.is_empty());

        let e = install_package(&root, &c, &z).unwrap();
        assert_eq!((e.id.as_str(), e.source.as_str(), e.enabled), ("ubol", "catalog", true));
        assert!(Path::new(&e.path).join("manifest.json").is_file());
        let mut reg = Registry::load_from(&root);
        reg.get_mut("ubol").unwrap().webview_ext_id = Some("abcdef".into());
        reg.save_to(&root).unwrap();
        assert_eq!(Registry::load_from(&root), reg, "roundtrip");

        // update keeps the profile id and the enabled state
        set_enabled(&root, "ubol", false).unwrap();
        c.version = "2025.1220.1".into();
        let e2 = install_package(&root, &c, &z).unwrap();
        assert_eq!(e2.version, "2025.1220.1");
        assert_eq!(e2.webview_ext_id.as_deref(), Some("abcdef"));
        assert!(!e2.enabled);

        uninstall(&root, "ubol").unwrap();
        let reg = Registry::load_from(&root);
        assert!(reg.extensions.is_empty());
        assert_eq!(reg.pending_remove, ["abcdef"]);
        assert!(!root.join("ubol").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn manual_install_from_folder_and_zip() {
        let root = tmp("manual");
        let src = tmp("manual-src");
        std::fs::create_dir_all(src.join("inner")).unwrap();
        std::fs::write(src.join("inner/manifest.json"), br#"{"manifest_version":3,"name":"My Ext!","version":"1.2"}"#).unwrap();
        let e = install_manual(&root, &src).unwrap();
        assert_eq!((e.id.as_str(), e.source.as_str(), e.version.as_str()), ("manual.my-ext", "manual", "1.2"));
        assert!(e.sha256.is_none());
        let zf = src.join("p.zip");
        std::fs::write(&zf, make_zip(&[("manifest.json", br#"{"manifest_version":2,"name":"Old","version":"1"}"#, false)])).unwrap();
        assert!(install_manual(&root, &zf).is_err(), "MV2 refused");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&src);
    }

    #[test]
    fn ids_are_folder_safe() {
        assert!(valid_id("ubol"));
        assert!(valid_id("manual.my-ext"));
        assert!(!valid_id("_x"));
        assert!(!valid_id("../x"));
        assert!(!valid_id("A"));
        assert!(!valid_id(""));
    }
}
