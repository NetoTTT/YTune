// JSON-lines event log (enabled with --log=path). Used by the test driver; RAM is measured externally.
use serde_json::{json, Value};
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static LOG: OnceLock<(Mutex<Option<std::fs::File>>, Instant)> = OnceLock::new();

pub fn init(path: &str) {
    let file = if path.is_empty() { None } else { std::fs::OpenOptions::new().create(true).append(true).open(path).ok() };
    let _ = LOG.set((Mutex::new(file), Instant::now()));
}

pub fn log(ev: &str, p: Value) {
    let Some((f, t0)) = LOG.get() else { return };
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();
    let line = json!({ "ts": ts, "el": t0.elapsed().as_millis(), "ev": ev, "p": p });
    if let Some(f) = f.lock().unwrap().as_mut() {
        let _ = writeln!(f, "{line}");
        let _ = f.flush();
    }
}

/// `--name=value` command-line argument.
pub fn arg(name: &str, def: &str) -> String {
    let pre = format!("--{name}=");
    std::env::args().find_map(|a| a.strip_prefix(&pre).map(String::from)).unwrap_or_else(|| def.into())
}
