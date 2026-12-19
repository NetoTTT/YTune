// One YTune Lite per user. The first copy listens on its own local endpoint (the service's, plus
// "-lite"); a copy started while one runs (the Start menu while the window sits in the tray) asks
// it to show its window and quits, instead of adding a second tray icon, hotkeys and player link.
// YTUNE_MULTI=1 lets copies run side by side (development).
use std::io::{BufRead, BufReader, Write};
use ytune_service::ipc;

pub fn endpoint() -> String {
    format!("{}-lite", ipc::endpoint())
}

/// Takes the endpoint: each connection then calls `on_show`. False: another copy holds it.
/// (Any other failure lets this copy run unguarded rather than not start.)
pub fn claim(ep: &str, on_show: impl Fn() + Send + 'static) -> bool {
    let mut l = match ipc::Listener::bind(ep) {
        Ok(l) => l,
        Err(ipc::BindError::InUse) => return false,
        Err(ipc::BindError::Other(e)) => {
            crate::log::log("instance", serde_json::json!({ "bind": e }));
            return true;
        }
    };
    std::thread::spawn(move || loop {
        match l.accept() {
            Ok(mut s) => {
                let mut line = String::new();
                let _ = BufReader::new(&mut s).read_line(&mut line);
                if line.trim() == "show" {
                    on_show();
                }
                // the answer keeps the caller connected until the request was read (a pipe whose
                // client is gone may drop what it wrote)
                let _ = s.write_all(b"ok\n").and_then(|_| s.flush());
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
        }
    });
    true
}

/// Asks the running copy to show its window. False: none answered.
pub fn hand_over(ep: &str) -> bool {
    let Ok(mut s) = ipc::connect(ep) else { return false };
    // the copy the user just started may bring a window to the front; let the running one do it
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    if s.write_all(b"show\n").and_then(|_| s.flush()).is_err() {
        return false;
    }
    let mut ok = String::new();
    let _ = BufReader::new(&mut s).read_line(&mut ok);
    ok.trim() == "ok"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_second_copy_shows_the_first_one() {
        let ep = ipc::test_endpoint("lite-instance");
        let shown = Arc::new(Mutex::new(0));
        let s = shown.clone();
        assert!(claim(&ep, move || *s.lock().unwrap() += 1), "the first copy takes it");
        assert!(!claim(&ep, || {}), "a second copy finds it taken");
        assert!(hand_over(&ep));
        assert!(ipc::wait_until(|| *shown.lock().unwrap() == 1, std::time::Duration::from_secs(5)));
        assert!(!hand_over(&ipc::test_endpoint("lite-instance-none")), "nobody to hand over to");
    }
}
