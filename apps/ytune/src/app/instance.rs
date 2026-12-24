// One YTune Lite per user. The first copy listens on its own local endpoint (the service's, plus
// "-lite"); a copy started while one runs (the Start menu while the window sits in the tray) asks
// it to show its window and quits, instead of adding a second tray icon, hotkeys and player link.
// One line per connection: "show", or "play <videoId>" (a ytune:// link opened while it runs).
// YTUNE_MULTI=1 lets copies run side by side (development).
use std::io::{BufRead, BufReader, Write};
use ytune_service::ipc;

pub fn endpoint() -> String {
    format!("{}-lite", ipc::endpoint())
}

/// What a second copy asks the running one.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Show,
    /// Show the window and play this (already validated) video id.
    Play(String),
}

/// One request line; None for anything unknown or an invalid id.
fn parse_request(line: &str) -> Option<Request> {
    let line = line.trim();
    if line == "show" {
        return Some(Request::Show);
    }
    let id = line.strip_prefix("play ")?;
    ytune_core::deeplink::valid_id(id).then(|| Request::Play(id.to_string()))
}

/// Takes the endpoint: each connection then calls `on_request`. False: another copy holds it.
/// (Any other failure lets this copy run unguarded rather than not start.)
pub fn claim(ep: &str, on_request: impl Fn(Request) + Send + 'static) -> bool {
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
                if let Some(r) = parse_request(&line) {
                    on_request(r);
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

/// Asks the running copy to show its window (and play `play`, a valid video id). False: none answered.
pub fn hand_over(ep: &str, play: Option<&str>) -> bool {
    let Ok(mut s) = ipc::connect(ep) else { return false };
    // the copy the user just started may bring a window to the front; let the running one do it
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let line = match play {
        Some(id) => format!("play {id}\n"),
        None => "show\n".to_string(),
    };
    if s.write_all(line.as_bytes()).and_then(|_| s.flush()).is_err() {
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
        let got = Arc::new(Mutex::new(vec![]));
        let g = got.clone();
        assert!(claim(&ep, move |r| g.lock().unwrap().push(r)), "the first copy takes it");
        assert!(!claim(&ep, |_| {}), "a second copy finds it taken");
        assert!(hand_over(&ep, None));
        assert!(hand_over(&ep, Some("dQw4w9WgXcQ")));
        assert!(ipc::wait_until(|| got.lock().unwrap().len() == 2, std::time::Duration::from_secs(5)));
        assert_eq!(*got.lock().unwrap(), vec![Request::Show, Request::Play("dQw4w9WgXcQ".into())]);
        assert!(!hand_over(&ipc::test_endpoint("lite-instance-none"), None), "nobody to hand over to");
    }

    #[test]
    fn requests_are_validated() {
        assert_eq!(parse_request("show\n"), Some(Request::Show));
        assert_eq!(parse_request("play dQw4w9WgXcQ\n"), Some(Request::Play("dQw4w9WgXcQ".into())));
        assert_eq!(parse_request("play abc"), None);
        assert_eq!(parse_request("play dQw4w9WgXcQ&x=1"), None);
        assert_eq!(parse_request("quit"), None);
    }
}
