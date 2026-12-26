// Starting the service detached from the terminal: this same executable with `service`, no console
// window on Windows, its own session on unix. The service logs into <data>/logs/service-<pid>.<n>.log
// by itself (ytune_core::log::init_auto: rotation and a size cap, nothing is deleted at spawn).
use std::process::{Command, Stdio};

/// Where the service's logs are (a folder: one file set per service process).
pub fn log_path() -> std::path::PathBuf {
    ytune_core::diag::logs_dir()
}

pub fn spawn_detached() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // the player is a (hidden) WebKitGTK window: without a graphical session it never starts and
    // nothing plays, so say it here instead of failing silently (e.g. `ytune play` over SSH)
    if cfg!(target_os = "linux") && std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("YTune: no graphical session (DISPLAY / WAYLAND_DISPLAY not set): the player cannot start, so nothing will play. Run it from the desktop, or set DISPLAY=:0.");
    }
    let _ = std::fs::create_dir_all(ytune_core::paths::data_dir());
    // no --log here: the service picks its own rotating file (an older front end still passing
    // --log=<data>/service.log lands in the same place, see init_auto)
    let mut c = Command::new(exe);
    c.arg("service");
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Ok(e) = std::env::var("YTUNE_IPC") {
        c.env("YTUNE_IPC", e);
    }
    imp::spawn(c)
}

#[cfg(windows)]
mod imp {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    pub fn spawn(mut c: std::process::Command) -> Result<(), String> {
        // out of the terminal's job when allowed, so closing the terminal does not end it
        let base = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
        match c.creation_flags(base | CREATE_BREAKAWAY_FROM_JOB).spawn() {
            Ok(_) => Ok(()),
            Err(_) => c.creation_flags(base).spawn().map(|_| ()).map_err(|e| e.to_string()),
        }
    }
}

#[cfg(unix)]
mod imp {
    use std::os::unix::process::CommandExt;

    pub fn spawn(mut c: std::process::Command) -> Result<(), String> {
        // a new session: no controlling terminal, no SIGHUP when it closes
        unsafe {
            c.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = c.spawn().map_err(|e| e.to_string())?;
        // reaped in the background so it never lingers as a zombie of a long-lived parent
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}
