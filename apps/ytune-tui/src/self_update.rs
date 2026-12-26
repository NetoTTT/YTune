// `ytune update [--check]`: updates YTune TUI the way it was installed.
//   Windows: Scoop -> `scoop update ytune-tui`; otherwise the release zip replaces the installed
//            commands (%LOCALAPPDATA%\Programs\YTune TUI) and the running exe.
//   Linux:   pacman / apt packages -> the package manager (sudo asks for the password in this
//            terminal); a .deb installed by hand -> the new .deb through apt; the tarball -> the
//            binary is replaced in place.
use std::path::{Path, PathBuf};
use std::process::Command;

/// Set by the TUI's "install" button: after the terminal is restored, main runs the update.
static REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn request() {
    REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
}

pub fn requested() -> bool {
    REQUESTED.load(std::sync::atomic::Ordering::SeqCst)
}

/// After the TUI closed for an update: install it, restart the background service with the new
/// binary and open the TUI again (same arguments). `exe` is the path captured at startup (on Linux
/// the running file may have been replaced). Returns the exit code.
pub fn after_tui(exe: &Path, args: &[String]) -> i32 {
    println!();
    let code = main(&[]);
    if code != 0 {
        println!("Press Enter to go back to YTune.");
        let _ = std::io::stdin().read_line(&mut String::new());
    } else {
        // the service still runs the old binary: stop it, the new TUI starts it again and it goes
        // on with what played (hand-over; the desktop app waits for it meanwhile)
        let _ = Command::new(exe).args(["off", "--save"]).status();
    }
    // the test driver's keys are not replayed in the new TUI
    let again: Vec<&String> = args.iter().skip(1).filter(|a| !a.starts_with("--keys")).collect();
    match Command::new(exe).args(again).status() {
        Ok(st) => st.code().unwrap_or(0),
        Err(e) => {
            eprintln!("Could not reopen YTune: {e}");
            code
        }
    }
}

const REPO: &str = "https://github.com/NetoTTT/YTune/releases/download";

#[derive(Debug, PartialEq)]
enum Method {
    Scoop,
    Pacman,
    /// from the YTune APT repo (apt upgrade), or a hand-installed .deb (false: install the new .deb)
    Apt { repo: bool },
    /// replace the binary (tarball on Linux, zip / --install copies on Windows)
    Binary,
}

fn exe() -> PathBuf {
    let p = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()).unwrap_or_default();
    // Windows canonical paths carry a \\?\ prefix: drop it for display and comparisons
    match p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(s) => PathBuf::from(s),
        None => p,
    }
}

fn ok(cmd: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(cmd).args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).to_string())
}

fn detect(exe: &Path) -> Method {
    let s = exe.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    if cfg!(windows) {
        return if s.contains("/scoop/") { Method::Scoop } else { Method::Binary };
    }
    if s.starts_with("/usr/") {
        if ok("pacman", &["-Qo", &exe.to_string_lossy()]).is_some() {
            return Method::Pacman;
        }
        if ok("dpkg", &["-S", &exe.to_string_lossy()]).is_some() {
            let repo = std::fs::read_dir("/etc/apt/sources.list.d")
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                .chain(std::fs::read_to_string("/etc/apt/sources.list").ok())
                .any(|t| t.contains("netottt.github.io/ytune-repo"));
            return Method::Apt { repo };
        }
    }
    Method::Binary
}

/// Runs a command with this terminal (sudo can ask for the password).
fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    println!("$ {cmd} {}", args.join(" "));
    let st = Command::new(cmd).args(args).status().map_err(|e| format!("{cmd}: {e}"))?;
    if st.success() { Ok(()) } else { Err(format!("{cmd} failed ({st})")) }
}

/// `v`: the version being downloaded (a 404 right after its release gets a friendly message).
fn download(v: &str, url: &str, to: &Path) -> Result<(), String> {
    println!("Downloading {url}");
    let agent = crate::effects::agent();
    let mut r = agent.get(url).call().map_err(|e| if ytune_core::updater::is_not_found(&e) { ytune_core::updater::just_released(v) } else { format!("{url}: {e}") })?;
    let mut f = std::fs::File::create(to).map_err(|e| format!("{}: {e}", to.display()))?;
    std::io::copy(&mut r.body_mut().as_reader(), &mut f).map_err(|e| e.to_string())?;
    Ok(())
}

fn temp_dir(v: &str) -> Result<PathBuf, String> {
    let d = std::env::temp_dir().join(format!("ytune-tui-update-{v}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    Ok(d)
}

/// Puts `new` where `dst` is, also when `dst` is running (it is moved aside first).
fn replace(new: &Path, dst: &Path) -> Result<(), String> {
    let name = dst.file_name().unwrap_or_default().to_string_lossy().to_string();
    let mut old = dst.with_file_name(format!("{name}.old"));
    // an older process may still run from the previous `.old` (Windows locks a running exe, so it
    // cannot be deleted nor renamed over): leave it and move this one aside under a fresh name
    if std::fs::remove_file(&old).is_err() && old.exists() {
        let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        old = dst.with_file_name(format!("{name}.old-{ts}"));
    }
    // leftovers from earlier updates whose processes have ended since
    if let Some(Ok(rd)) = dst.parent().map(std::fs::read_dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&format!("{name}.old-")) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    if dst.exists() {
        std::fs::rename(dst, &old).map_err(|e| format!("{}: {e}", dst.display()))?;
    }
    if let Err(e) = std::fs::copy(new, dst) {
        let _ = std::fs::rename(&old, dst);
        return Err(format!("{}: {e}", dst.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dst, std::fs::Permissions::from_mode(0o755));
    }
    Ok(())
}

/// The new binary from the release archive, extracted with the system's tar (Windows 10+ has it too).
fn fetch_binary(v: &str) -> Result<PathBuf, String> {
    let d = temp_dir(v)?;
    let (name, bin) = if cfg!(windows) {
        (format!("ytune-tui_{v}_windows_x64"), "ytune-tui.exe")
    } else {
        (format!("ytune-tui_{v}_linux_x86_64"), "ytune-tui")
    };
    let archive = d.join(if cfg!(windows) { format!("{name}.zip") } else { format!("{name}.tar.gz") });
    download(v, &format!("{REPO}/tui-v{v}/{}", archive.file_name().unwrap().to_string_lossy()), &archive)?;
    let st = Command::new("tar").arg("-xf").arg(&archive).arg("-C").arg(&d).status().map_err(|e| format!("tar: {e}"))?;
    if !st.success() {
        return Err(format!("tar could not extract {}", archive.display()));
    }
    let p = d.join(&name).join(bin);
    if p.is_file() { Ok(p) } else { Err(format!("{} not found in the archive", p.display())) }
}

fn update_binary(v: &str, exe: &Path) -> Result<(), String> {
    let new = fetch_binary(v)?;
    let mut done: Vec<PathBuf> = vec![];
    #[cfg(windows)]
    if crate::cmd_install::installed() {
        let d = crate::cmd_install::dir();
        for n in ["ytune-tui.exe", "ytune.exe", "yt.exe"] {
            let p = d.join(n);
            if p.is_file() {
                replace(&new, &p)?;
                done.push(p);
            }
        }
        let _ = std::fs::write(d.join("version.txt"), v);
    }
    let same = |a: &Path, b: &Path| a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy());
    if !done.iter().any(|p| same(p, exe)) {
        replace(&new, exe)?;
        done.push(exe.to_path_buf());
    }
    for p in &done {
        println!("Updated {}", p.display());
    }
    Ok(())
}

pub fn main(args: &[String]) -> i32 {
    let check = args.iter().any(|a| a == "--check");
    if ytune_core::diag::is_diag_build() {
        println!("This is a diagnostic build: it does not update itself. Download the next diagnostic build by hand, or install the normal release to leave diagnostic mode.");
        return 0;
    }
    // YTUNE_UPDATE_FROM: pretend to be an older version (tests the whole update path)
    let from = std::env::var("YTUNE_UPDATE_FROM").ok();
    let cur = from.as_deref().unwrap_or(env!("CARGO_PKG_VERSION"));
    let latest = match crate::effects::tui_latest(&crate::effects::agent()) {
        Ok(Some(v)) => v,
        Ok(None) => {
            eprintln!("Could not find a YTune TUI release.");
            return 1;
        }
        Err(e) => {
            eprintln!("Could not check for updates: {e}");
            return 1;
        }
    };
    if !ytune_core::updater::is_newer(&latest, cur) {
        println!("YTune TUI {cur} is up to date.");
        return 0;
    }
    let exe = exe();
    let method = detect(&exe);
    println!("YTune TUI {latest} is available (this is {cur}).");
    if check {
        return 0;
    }
    let r = match method {
        Method::Scoop => run("scoop", &["update", "ytune-tui"]),
        Method::Pacman => run("sudo", &["pacman", "-Sy", "--needed", "ytune-tui"]),
        Method::Apt { repo: true } => run("sudo", &["apt-get", "update"]).and_then(|_| run("sudo", &["apt-get", "install", "--only-upgrade", "-y", "ytune-tui"])),
        Method::Apt { repo: false } => temp_dir(&latest).and_then(|d| {
            let deb = d.join(format!("ytune-tui_{latest}_amd64.deb"));
            download(&latest, &format!("{REPO}/tui-v{latest}/ytune-tui_{latest}_amd64.deb"), &deb)?;
            run("sudo", &["apt-get", "install", "-y", &deb.to_string_lossy()])
        }),
        Method::Binary => update_binary(&latest, &exe),
    };
    match r {
        Ok(()) => {
            println!("Done.");
            0
        }
        Err(e) if e == ytune_core::updater::just_released(&latest) => {
            eprintln!("{e}");
            1
        }
        Err(e) => {
            eprintln!("Update failed: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoop_and_binary_on_windows() {
        if cfg!(windows) {
            assert_eq!(detect(Path::new(r"C:\Users\x\scoop\apps\ytune-tui\current\ytune-tui.exe")), Method::Scoop);
            assert_eq!(detect(Path::new(r"C:\Users\x\AppData\Local\Programs\YTune TUI\ytune.exe")), Method::Binary);
        } else {
            assert_eq!(detect(Path::new("/home/x/.local/bin/ytune-tui")), Method::Binary);
        }
    }
}
