// `diag export`: one zip with every log file, versions, OS info, redacted settings and a redaction
// report, saved in Downloads (data folder as fallback). Shared by `ytune-tui diag ...` and
// `ytune-lite diag ...` and by the Settings buttons. Also `diag status|on|off`.
//
// Privacy: log lines were already masked by the writer; plain .log files go through the masking pass
// again (legacy files predate it). account.json, cookies, the webview profile and the updater keys
// are never read. Settings files keep key names and booleans/numbers only; strings become lengths.
use super::{flag, redact};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

/// Result of an export.
#[derive(Debug, Clone)]
pub struct Exported {
    pub path: PathBuf,
    pub files: usize,
    pub bytes: u64,
}

/// Where the zip goes: the user's Downloads folder if it exists, otherwise the data folder.
pub fn default_out_dir() -> PathBuf {
    downloads_dir().filter(|d| d.is_dir()).unwrap_or_else(crate::paths::data_dir)
}

fn downloads_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Downloads"))
    }
    #[cfg(not(windows))]
    {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let cfg = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
        if let Ok(s) = std::fs::read_to_string(cfg.join("user-dirs.dirs")) {
            for l in s.lines() {
                if let Some(v) = l.trim().strip_prefix("XDG_DOWNLOAD_DIR=") {
                    let v = v.trim().trim_matches('"').replace("$HOME", &home.to_string_lossy());
                    if !v.is_empty() {
                        return Some(PathBuf::from(v));
                    }
                }
            }
        }
        Some(home.join("Downloads"))
    }
}

/// Opens the folder holding `file` in the system file manager (file selected where supported).
pub fn reveal(file: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut a = std::ffi::OsString::from("/select,");
        a.push(file.as_os_str());
        let _ = std::process::Command::new("explorer").raw_arg(a).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg("-R").arg(file).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dir = file.parent().unwrap_or(file);
        let _ = std::process::Command::new("xdg-open").arg(dir).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    }
}

/// Makes the zip. `proc`/`version`: the binary doing it. `extra`: more settings files to include
/// redacted (the TUI passes its tui.toml).
pub fn export(proc: &str, version: &str, extra: &[PathBuf], out_dir: Option<PathBuf>) -> std::io::Result<Exported> {
    let data = crate::paths::data_dir();
    let out_dir = out_dir.unwrap_or_else(default_out_dir);
    std::fs::create_dir_all(&out_dir)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let iso = flag::iso(now);
    let stamp = format!("{}{}{}-{}{}", &iso[0..4], &iso[5..7], &iso[8..10], &iso[11..13], &iso[14..16]);
    let name = format!("ytune-diag-{proc}-{stamp}.zip");

    // the export itself goes into the log first, then the writer is flushed so it is in the zip
    crate::log::log("diag-export", json!({ "proc": proc, "dest": redact::path(&out_dir) }));
    crate::log::flush();

    let mut z = Zip::default();
    let mut report = Report::default();

    // logs: logs/*.log(.gz) of all processes, plus the legacy graphics log
    let mut logs: Vec<(PathBuf, String)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(super::logs_dir()) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.ends_with(".log") || n.ends_with(".log.gz") {
                logs.push((e.path(), format!("logs/{n}")));
            }
        }
    }
    // the old service.log predates the masking writer and holds weeks of played titles: left out
    for legacy in ["tui-gfx.log"] {
        let p = data.join(legacy);
        if p.is_file() {
            logs.push((p, format!("legacy/{legacy}")));
        }
    }
    logs.sort_by(|a, b| a.1.cmp(&b.1));
    for (p, zname) in &logs {
        // a file can be rotated or deleted by another process meanwhile: skip it then
        let r = if zname.ends_with(".gz") { std::fs::read(p).map(|b| (b, 0)) } else { remask_file(p) };
        match r {
            Ok((bytes, hits)) => {
                report.log_files += 1;
                report.remasked += hits;
                z.add(zname, &bytes);
            }
            Err(_) => report.skipped += 1,
        }
    }

    // redacted settings
    for (p, zname) in [(data.join("settings.json"), "settings/settings.json"), (data.join("service.json"), "settings/service.json")] {
        if let Ok(s) = std::fs::read_to_string(&p) {
            if let Ok(v) = serde_json::from_str::<Value>(&s) {
                let mut n = 0;
                let v = redact_settings(&v, "", &mut n, 0);
                report.settings_strings += n;
                z.add(zname, serde_json::to_string_pretty(&v).unwrap_or_default().as_bytes());
            }
        }
    }
    for p in extra {
        if let Ok(s) = std::fs::read_to_string(p) {
            let mut n = 0;
            let t = redact_toml(&s, &mut n);
            report.settings_strings += n;
            let fname = p.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| "config".into());
            z.add(&format!("settings/{fname}"), t.as_bytes());
        }
    }

    // info.json
    let flag_v = flag::read().map(|f| json!({ "enabled": f.enabled, "since": f.since, "level": f.level, "max_mb": f.max_mb, "expires": f.expires }));
    let info = json!({
        "created": iso,
        "exported_by": { "proc": proc, "version": version, "flavor": super::FLAVOR },
        "os": std::env::consts::OS,
        "os_version": os_version(),
        "arch": std::env::consts::ARCH,
        "diag_on": super::on(),
        "diagnostic_json": flag_v,
        "masked_this_process": redact::HITS.load(std::sync::atomic::Ordering::Relaxed),
        "log_files": report.log_files,
    });
    z.add("info.json", serde_json::to_string_pretty(&info).unwrap_or_default().as_bytes());
    z.add("redaction-report.txt", report.text().as_bytes());

    let bytes = z.finish();
    let dest = out_dir.join(&name);
    let tmp = out_dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, &bytes)?;
    if let Err(e) = std::fs::rename(&tmp, &dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    crate::log::log("diag-export-done", json!({ "files": report.log_files, "skipped": report.skipped, "kb": bytes.len() / 1024 }));
    Ok(Exported { path: dest, files: report.log_files, bytes: bytes.len() as u64 })
}

#[derive(Default)]
struct Report {
    log_files: usize,
    skipped: usize,
    remasked: u64,
    settings_strings: u64,
}

impl Report {
    fn text(&self) -> String {
        format!(
            "YTune diagnostic export: redaction report\n\n\
             Never included: account.json, cookies, the web player profile, updater keys.\n\
             Log lines are masked when written (cookie values, auth headers, tokens, ytcfg secrets,\n\
             URL queries, local paths, account names, search text). Plain .log files were masked\n\
             again while exporting.\n\n\
             log files: {}\nlog files skipped (rotated or unreadable): {}\n\
             values masked again during export: {}\n\
             settings strings replaced by their length: {}\n",
            self.log_files, self.skipped, self.remasked, self.settings_strings
        )
    }
}

/// A plain log file with every line through the masking pass again. Returns the bytes and how many
/// values were masked now.
fn remask_file(p: &Path) -> std::io::Result<(Vec<u8>, u64)> {
    let f = std::fs::File::open(p)?;
    let mut out = Vec::new();
    let mut hits = 0;
    for line in std::io::BufReader::new(f).split(b'\n') {
        let line = line?;
        let s = String::from_utf8_lossy(&line);
        let s = s.trim_end_matches('\r');
        if s.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(s) {
            Ok(mut v) => {
                hits += redact::mask_value(&mut v);
                out.extend_from_slice(v.to_string().as_bytes());
            }
            Err(_) => match redact::mask_str(s) {
                Some(m) => {
                    hits += 1;
                    out.extend_from_slice(m.as_bytes());
                }
                None => out.extend_from_slice(s.as_bytes()),
            },
        }
        out.push(b'\n');
    }
    Ok((out, hits))
}

/// Short enum-like settings values that are safe and useful (theme, language...).
fn safe_enum(s: &str) -> bool {
    s.len() <= 24 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

const ENUM_KEYS: &[&str] = &["language", "lang", "theme", "accent", "backend", "mode", "quality", "renderer", "layout", "repeat", "density", "variant", "style", "channel", "flavor", "version", "last_version", "news_seen"];

fn redact_settings(v: &Value, key: &str, n: &mut u64, depth: usize) -> Value {
    match v {
        Value::Object(m) if depth < 6 => Value::Object(m.iter().map(|(k, v)| (k.clone(), redact_settings(v, k, n, depth + 1))).collect()),
        Value::Object(m) => json!(format!("<object {}>", m.len())),
        Value::Array(a) => json!(format!("<array {}>", a.len())),
        Value::String(s) if !redact::key_denied(key) && ENUM_KEYS.contains(&key) && safe_enum(s) => v.clone(),
        Value::String(s) => {
            *n += 1;
            json!(format!("<str {}>", s.chars().count()))
        }
        _ => v.clone(),
    }
}

fn redact_toml(s: &str, n: &mut u64) -> String {
    let mut out = String::new();
    for l in s.lines() {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.starts_with('[') {
            out.push_str(t);
        } else if let Some((k, v)) = t.split_once('=') {
            let (k, v) = (k.trim(), v.split('#').next().unwrap_or("").trim());
            let keep = v == "true" || v == "false" || v.parse::<f64>().is_ok() || (ENUM_KEYS.contains(&k) && safe_enum(v.trim_matches('"')));
            if keep {
                out.push_str(&format!("{k} = {v}"));
            } else {
                *n += 1;
                out.push_str(&format!("{k} = \"<len {}>\"", v.chars().count()));
            }
        } else {
            continue;
        }
        out.push('\n');
    }
    out
}

fn os_version() -> String {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("cmd")
            .args(["/C", "ver"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string())))
            .unwrap_or_default()
    }
}

/// Minimal zip writer (deflate, no zip64: diag exports are a few MB).
#[derive(Default)]
struct Zip {
    buf: Vec<u8>,
    central: Vec<u8>,
    count: u16,
}

impl Zip {
    fn add(&mut self, name: &str, data: &[u8]) {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let crc = crc.sum();
        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = enc.write_all(data);
        let comp = enc.finish().unwrap_or_default();
        let (time, date) = dos_now();
        let off = self.buf.len() as u32;
        let nm = name.as_bytes();
        let le16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
        let le32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
        // local header
        let b = &mut self.buf;
        le32(b, 0x0403_4b50);
        le16(b, 20);
        le16(b, 0x0800); // utf-8 names
        le16(b, 8);
        le16(b, time);
        le16(b, date);
        le32(b, crc);
        le32(b, comp.len() as u32);
        le32(b, data.len() as u32);
        le16(b, nm.len() as u16);
        le16(b, 0);
        b.extend_from_slice(nm);
        b.extend_from_slice(&comp);
        // central directory entry
        let c = &mut self.central;
        le32(c, 0x0201_4b50);
        le16(c, 20);
        le16(c, 20);
        le16(c, 0x0800);
        le16(c, 8);
        le16(c, time);
        le16(c, date);
        le32(c, crc);
        le32(c, comp.len() as u32);
        le32(c, data.len() as u32);
        le16(c, nm.len() as u16);
        le16(c, 0);
        le16(c, 0);
        le16(c, 0);
        le16(c, 0);
        le32(c, 0);
        le32(c, off);
        c.extend_from_slice(nm);
        self.count += 1;
    }

    fn finish(mut self) -> Vec<u8> {
        let off = self.buf.len() as u32;
        let len = self.central.len() as u32;
        self.buf.extend_from_slice(&self.central);
        let b = &mut self.buf;
        b.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        b.extend_from_slice(&[0, 0, 0, 0]);
        b.extend_from_slice(&self.count.to_le_bytes());
        b.extend_from_slice(&self.count.to_le_bytes());
        b.extend_from_slice(&len.to_le_bytes());
        b.extend_from_slice(&off.to_le_bytes());
        b.extend_from_slice(&[0, 0]);
        self.buf
    }
}

fn dos_now() -> (u16, u16) {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let i = flag::iso(s);
    let n = |a: usize, b: usize| i[a..b].parse::<u16>().unwrap_or(0);
    let (y, mo, d, h, mi, se) = (n(0, 4), n(5, 7), n(8, 10), n(11, 13), n(14, 16), n(17, 19));
    ((h << 11) | (mi << 5) | (se / 2), (y.saturating_sub(1980) << 9) | (mo << 5) | d)
}

/// `diag status|on|off|export [--out DIR]` from the command line. `args` start after "diag".
/// Returns the exit code. English, like the rest of the CLI help.
pub fn cli(proc: &str, version: &str, args: &[String], extra: &[PathBuf]) -> i32 {
    let sub = args.iter().find(|a| !a.starts_with("--")).map(String::as_str).unwrap_or("status");
    match sub {
        "status" => {
            let f = flag::read();
            println!("build: {}", super::FLAVOR);
            match f {
                Some(f) => println!("diagnostic logging: {} (since {})", if f.enabled { "on" } else { "off" }, f.since),
                None => println!("diagnostic logging: off (no diagnostic.json)"),
            }
            println!("logs: {}", super::logs_dir().display());
            if !super::is_diag_build() {
                println!("note: this is a normal build; detailed events are only recorded by the diagnostic build");
            }
            0
        }
        "on" | "off" => match flag::set_enabled(sub == "on") {
            Ok(_) => {
                println!("diagnostic logging {sub}. Restart YTune for it to take effect.");
                0
            }
            Err(e) => {
                eprintln!("could not write diagnostic.json: {e}");
                1
            }
        },
        "export" => {
            let out = args.iter().position(|a| a == "--out").and_then(|i| args.get(i + 1)).map(PathBuf::from).or_else(|| args.iter().find_map(|a| a.strip_prefix("--out=").map(PathBuf::from)));
            match export(proc, version, extra, out) {
                Ok(x) => {
                    println!("{}", x.path.display());
                    println!("{} log files, {} KB. Send this file to the developer. It contains no passwords or cookies.", x.files, x.bytes / 1024);
                    0
                }
                Err(e) => {
                    eprintln!("export failed: {e}");
                    1
                }
            }
        }
        _ => {
            eprintln!("usage: diag status|on|off|export [--out DIR]");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_has_signatures() {
        let mut z = Zip::default();
        z.add("a.txt", b"hello hello hello");
        let b = z.finish();
        assert_eq!(&b[0..4], &[0x50, 0x4b, 3, 4]);
        assert_eq!(&b[b.len() - 22..b.len() - 18], &[0x50, 0x4b, 5, 6]);
    }

    #[test]
    fn settings_strings_become_lengths() {
        let v = json!({ "theme": "dark", "lastfm_user": "someone", "path": "/home/x/Music", "vol": 0.5, "on": true });
        let mut n = 0;
        let r = redact_settings(&v, "", &mut n, 0);
        assert_eq!(r["theme"], "dark");
        assert_eq!(r["vol"], 0.5);
        assert!(!r.to_string().contains("someone") && !r.to_string().contains("/home/x"));
        assert_eq!(n, 2);
        let t = redact_toml("# c\ntheme = \"dark\"\nlastfm = \"bob\"\ncovers = true\n[keys]\nquit = \"q\"\n", &mut n);
        assert!(t.contains("theme = \"dark\"") && t.contains("covers = true") && !t.contains("bob"));
    }
}
