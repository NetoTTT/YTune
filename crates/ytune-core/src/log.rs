// JSON-lines event log. `log(ev, p)` formats a line and queues it; a background thread writes it
// (crate::diag::writer). Every line goes through the masking pass (crate::diag::redact), the old
// call sites included.
//
// Where lines go (decided once by `init_auto` at the start of each process):
// - `--log=path` (the test driver; Lite also reads YTUNE_LITE_LOG): exactly that file, no rotation.
//   `--log=<data>/service.log`, which older front ends pass when they spawn the service, is only a
//   legacy alias for the rotating files below.
// - the service, and any process of a diag build with the switch on: `<data>/logs/<proc>-<pid>.<n>.log`
//   with rotation, gzip and a total size cap.
// - otherwise nothing is written (a normal Lite or TUI, as before).
use crate::diag::{self, flag, redact, writer};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static VERBOSE: AtomicBool = AtomicBool::new(false);

/// Total size cap of `logs/` for normal builds (diag builds use `max_mb` of diagnostic.json).
const NORMAL_MAX_TOTAL: u64 = 20 << 20;

/// Events written and flushed at once, through the priority queue.
fn critical(ev: &str) -> bool {
    matches!(ev, "error" | "panic" | "quit" | "diag-start" | "log-start" | "diag-lost" | "svc-login-change" | "it-auth-state" | "it-auth-mismatch" | "svc-set-cookies") || ev.starts_with("warn")
}

fn level(ev: &str) -> &'static str {
    match ev {
        "error" | "panic" => "e",
        "it-auth-mismatch" | "diag-lost" => "w",
        e if e.starts_with("warn") => "w",
        _ => "i",
    }
}

/// Legacy start: everything into one file (empty = off). Prefer `init_auto`.
pub fn init(path: &str) {
    if path.is_empty() {
        return;
    }
    VERBOSE.store(true, Ordering::Relaxed);
    let _ = writer::start(writer::Target::Exact(path.into()), common("app", "?", &flag::random_hex(8)));
}

fn common(proc: &str, version: &str, sess: &str) -> String {
    let s = |x: &str| serde_json::to_string(x).unwrap_or_else(|_| "\"?\"".into());
    format!("\"proc\":{},\"pid\":{},\"v\":{},\"fl\":\"{}\",\"sess\":\"{sess}\"", s(proc), std::process::id(), s(version), diag::FLAVOR)
}

/// Starts logging for this process. `proc` is "lite", "tui" or "service"; `version` the app's.
pub fn init_auto(proc: &'static str, version: &'static str) {
    let mut explicit = arg("log", "");
    if explicit.is_empty() && proc == "lite" {
        explicit = std::env::var("YTUNE_LITE_LOG").unwrap_or_default();
    }
    let data = crate::paths::data_dir();
    let alias = !explicit.is_empty() && {
        let p = std::path::Path::new(&explicit);
        p.file_name().is_some_and(|n| n == "service.log") && p.parent().is_some_and(|d| d == data.as_path())
    };
    let r = flag::resolve();
    redact::set_salt(r.salt.clone());
    let sess = flag::random_hex(8);
    let max_total = if r.enabled { r.max_mb << 20 } else { NORMAL_MAX_TOTAL };
    let target = if !explicit.is_empty() && !alias {
        VERBOSE.store(true, Ordering::Relaxed);
        writer::Target::Exact(explicit.into())
    } else if r.enabled || proc == "service" {
        writer::Target::Rotating { dir: diag::logs_dir(), proc: proc.into(), max_total }
    } else {
        return;
    };
    if !writer::start(target, common(proc, version, &sess)) {
        return;
    }
    diag::set_on(r.enabled);
    install_panic_hook();
    let start = json!({
        "sch": diag::SCHEMA,
        "version": version,
        "flavor": diag::FLAVOR,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "diag": r.enabled,
        "flag": r.source,
        "legacy_log": alias,
        "flags": redact::arg_names(std::env::args()),
    });
    log(if r.enabled { "diag-start" } else { "log-start" }, start);
    // a normal build replaced the diag build (apt/scoop/self-update): say so in the log
    if !diag::is_diag_build() && r.file_enabled {
        log("diag-lost", json!({}));
    }
}

/// Whether lines are being written at all.
pub fn active() -> bool {
    writer::get().is_some()
}

/// Logging into an explicit `--log` file (the test driver): keep the dense per-second lines it reads.
pub fn verbose() -> bool {
    VERBOSE.load(Ordering::Relaxed)
}

pub fn log(ev: &str, p: Value) {
    let Some(w) = writer::get() else { return };
    let mut p = p;
    redact::mask_value(&mut p);
    let line = w.line(ev, level(ev), &p);
    w.enqueue(line, critical(ev));
}

/// Waits (up to 300 ms) until what was logged so far is on disk: call before `process::exit`.
pub fn flush() {
    if let Some(w) = writer::get() {
        w.flush(Duration::from_millis(300));
    }
}

fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(w) = writer::get() {
            let pl = info.payload();
            let msg = pl.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| pl.downcast_ref::<String>().cloned()).unwrap_or_default();
            let msg: String = msg.chars().take(500).collect();
            let mut p = json!({
                "msg": msg,
                "loc": info.location().map(|l| format!("{}:{}", l.file(), l.line())),
                "thread": std::thread::current().name().unwrap_or("?").to_string(),
            });
            redact::mask_value(&mut p);
            let line = w.line("panic", "e", &p);
            if w.is_writer_thread() {
                // the writer itself panicked: nobody would drain the queue
                w.write_direct(&line);
            } else if let Some(s) = w.enqueue(line, true) {
                w.wait_written(s, Duration::from_millis(500));
            }
        }
        prev(info);
    }));
}

/// `--name=value` command-line argument.
pub fn arg(name: &str, def: &str) -> String {
    let pre = format!("--{name}=");
    std::env::args().find_map(|a| a.strip_prefix(&pre).map(String::from)).unwrap_or_else(|| def.into())
}
