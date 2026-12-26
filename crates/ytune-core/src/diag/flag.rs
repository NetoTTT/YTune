// The persistent switch: <data_dir>/diagnostic.json. Kept out of settings.json (Lite rewrites it
// whole) and tui.toml (another folder). Installers and `ytune off` never touch the data folder,
// so once a diag build creates it, it survives restarts and updates.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Flag {
    #[serde(default)]
    pub enabled: bool,
    /// ISO-8601 UTC time it was turned on.
    #[serde(default)]
    pub since: String,
    #[serde(default = "def_level")]
    pub level: String,
    /// Random per install: makes `h8` hashes unmatchable to the hashed value. Never exported.
    #[serde(default)]
    pub salt: String,
    #[serde(default = "def_max_mb")]
    pub max_mb: u64,
    #[serde(default)]
    pub expires: Option<String>,
}

fn def_level() -> String {
    "debug".into()
}
fn def_max_mb() -> u64 {
    50
}

impl Flag {
    pub fn new_enabled() -> Self {
        Flag { enabled: true, since: iso_now(), level: def_level(), salt: random_hex(16), max_mb: def_max_mb(), expires: None }
    }
}

pub fn path() -> PathBuf {
    crate::paths::data_dir().join("diagnostic.json")
}

pub fn read() -> Option<Flag> {
    let s = std::fs::read_to_string(path()).ok()?;
    serde_json::from_str(&s).ok()
}

/// Written through a temp file, so a reader never sees half a file.
pub fn write(f: &Flag) -> std::io::Result<()> {
    let p = path();
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(f).unwrap_or_default())?;
    std::fs::rename(&tmp, &p).or_else(|_| {
        // Windows: rename over a file another process has open can fail; write in place then
        let r = std::fs::write(&p, serde_json::to_vec_pretty(f).unwrap_or_default());
        let _ = std::fs::remove_file(&tmp);
        r
    })
}

/// Turns the switch on or off, keeping the salt (and `since` when it stays on).
pub fn set_enabled(on: bool) -> std::io::Result<Flag> {
    let mut f = read().unwrap_or_else(Flag::new_enabled);
    if on && !f.enabled {
        f.since = iso_now();
    }
    f.enabled = on;
    if f.salt.is_empty() {
        f.salt = random_hex(16);
    }
    write(&f)?;
    Ok(f)
}

/// What a process decided at start.
#[derive(Clone, Debug)]
pub struct Resolved {
    /// Detailed events on (always false in a normal build).
    pub enabled: bool,
    /// "env", "file", "created" or "none".
    pub source: &'static str,
    /// The flag file says enabled (also read by normal builds, to note a lost diag build).
    pub file_enabled: bool,
    pub salt: String,
    pub max_mb: u64,
}

/// Precedence: `YTUNE_DIAG=0/1` > diagnostic.json. A diag build creates the file (enabled) when it
/// is missing: installing the diag build is the activation.
pub fn resolve() -> Resolved {
    let mut f = read();
    let mut source = if f.is_some() { "file" } else { "none" };
    if cfg!(feature = "diag") && f.is_none() {
        let n = Flag::new_enabled();
        if write(&n).is_ok() {
            source = "created";
        }
        f = Some(n);
    }
    let file_enabled = f.as_ref().is_some_and(|f| f.enabled && !expired(f));
    let mut enabled = file_enabled;
    match std::env::var("YTUNE_DIAG").ok().as_deref() {
        Some("1") | Some("on") => {
            enabled = true;
            source = "env";
        }
        Some("0") | Some("off") => {
            enabled = false;
            source = "env";
        }
        _ => {}
    }
    let salt = f.as_ref().map(|f| f.salt.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| random_hex(16));
    let max_mb = f.as_ref().map(|f| f.max_mb).unwrap_or(def_max_mb()).clamp(5, 500);
    Resolved { enabled: enabled && cfg!(feature = "diag"), source, file_enabled, salt, max_mb }
}

fn expired(f: &Flag) -> bool {
    // ISO strings of the same shape compare in time order
    f.expires.as_deref().is_some_and(|e| !e.is_empty() && e < iso_now().as_str())
}

/// Hex of `bytes` pseudo-random bytes (std only: the hasher's random keys, the time and the pid).
pub fn random_hex(bytes: usize) -> String {
    use sha2::{Digest, Sha256};
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    let mut i = 0u64;
    while out.len() < bytes * 2 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i);
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let mut d = Sha256::new();
        d.update(h.finish().to_le_bytes());
        d.update(t.to_le_bytes());
        d.update(std::process::id().to_le_bytes());
        d.update(i.to_le_bytes());
        out.push_str(&hex::encode(d.finalize()));
        i += 1;
    }
    out.truncate(bytes * 2);
    out
}

/// Current UTC time as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn iso_now() -> String {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    iso(s)
}

pub fn iso(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_known_dates() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(1_798_243_200), "2026-12-26T00:00:00Z");
    }

    #[test]
    fn random_is_hex_and_varies() {
        let a = random_hex(16);
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, random_hex(16));
    }
}
