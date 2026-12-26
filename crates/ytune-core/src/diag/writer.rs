// The log writer: callers only format a line and push it into a byte-bounded queue (never block,
// never flush); one background thread owns the file. Critical lines go through a small priority
// queue with its own budget, so a flood of noise cannot drop them, and they are flushed at once.
//
// Files: `<logs>/<proc>-<pid>.<n>.log`. The pid keeps two processes with the same role (two
// services during a handover, a remote and a standalone TUI) out of each other's files. Segments
// are never renamed (renaming an open file fails on Windows): at 4 MB the writer just opens
// `<n+1>`, and a short-lived thread gzips the closed segment and prunes. Only this process's
// segments are rotated; the total-size sweep only deletes closed or stale files.
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) const SEGMENT: u64 = 4 << 20;
pub(crate) const KEEP_GZ: usize = 6;
/// Longest line written; longer payloads are cut and marked `trunc`.
pub(crate) const LINE_CAP: usize = 2048;
const QUEUE_BYTES: usize = 1 << 20;
const PRIO_BYTES: usize = 256 << 10;
/// Wake the writer early once this much is queued.
const WAKE_BYTES: usize = 64 << 10;
/// Another process's plain segment this old is treated as closed by the size sweep.
const STALE_SECS: u64 = 6 * 3600;

pub(crate) enum Target {
    /// `--log=path` of the test driver: one file, appended, no rotation.
    Exact(PathBuf),
    Rotating { dir: PathBuf, proc: String, max_total: u64 },
}

struct Q {
    prio: VecDeque<String>,
    norm: VecDeque<String>,
    prio_bytes: usize,
    norm_bytes: usize,
    seq: u64,
    flush: bool,
}

pub(crate) struct Writer {
    q: Mutex<Q>,
    cv: Condvar,
    written: AtomicU64,
    pub(crate) dropped: AtomicU64,
    tid: OnceLock<ThreadId>,
    cur: Mutex<Option<PathBuf>>,
    /// `"proc":..,"pid":..,"v":..,"fl":..,"sess":..` (already JSON).
    common: String,
    t0: Instant,
}

static W: OnceLock<Writer> = OnceLock::new();

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn get() -> Option<&'static Writer> {
    W.get()
}

/// Opens the file and starts the writer thread. False when already started or the file cannot be
/// opened (logging then stays off: nothing is queued).
pub(crate) fn start(target: Target, common: String) -> bool {
    if W.get().is_some() {
        return false;
    }
    let Some(sink) = Sink::open(target) else { return false };
    let cur = sink.path();
    let w = Writer {
        q: Mutex::new(Q { prio: VecDeque::new(), norm: VecDeque::new(), prio_bytes: 0, norm_bytes: 0, seq: 0, flush: false }),
        cv: Condvar::new(),
        written: AtomicU64::new(0),
        dropped: AtomicU64::new(0),
        tid: OnceLock::new(),
        cur: Mutex::new(Some(cur)),
        common,
        t0: Instant::now(),
    };
    if W.set(w).is_err() {
        return false;
    }
    let w = W.get().expect("set above");
    std::thread::Builder::new().name("ytune-log".into()).spawn(move || run(w, sink)).is_ok()
}

impl Writer {
    /// One JSON line with the common fields; payloads past the cap are cut.
    pub(crate) fn line(&self, ev: &str, lvl: &str, p: &serde_json::Value) -> String {
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let el = self.t0.elapsed().as_millis();
        let evj = serde_json::to_string(ev).unwrap_or_else(|_| "\"?\"".into());
        let mut ps = p.to_string();
        let room = LINE_CAP.saturating_sub(self.common.len() + evj.len() + 80);
        if ps.len() > room {
            let n = ps.len();
            let mut cut = room.saturating_sub(60);
            while cut > 0 && !ps.is_char_boundary(cut) {
                cut -= 1;
            }
            ps = serde_json::json!({ "trunc": true, "len": n, "head": &ps[..cut] }).to_string();
            // the escaped head can grow: cut again by chars if it still does not fit
            if ps.len() > room {
                ps = serde_json::json!({ "trunc": true, "len": n }).to_string();
            }
        }
        format!("{{\"ts\":{ts},\"el\":{el},{},\"lvl\":\"{lvl}\",\"ev\":{evj},\"p\":{ps}}}", self.common)
    }

    /// Queues a line. Never blocks on I/O; drops (and counts) when the budget is used up.
    pub(crate) fn enqueue(&self, line: String, prio: bool) -> Option<u64> {
        let len = line.len();
        let mut q = lock(&self.q);
        let wake;
        if prio {
            if q.prio_bytes + len > PRIO_BYTES {
                drop(q);
                self.dropped.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            q.prio_bytes += len;
            q.prio.push_back(line);
            q.flush = true;
            wake = true;
        } else {
            if q.norm_bytes + len > QUEUE_BYTES {
                drop(q);
                self.dropped.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            q.norm_bytes += len;
            q.norm.push_back(line);
            wake = q.norm_bytes >= WAKE_BYTES;
        }
        q.seq += 1;
        let s = q.seq;
        drop(q);
        if wake {
            self.cv.notify_one();
        }
        Some(s)
    }

    /// Asks for a flush of everything queued so far and waits up to `timeout` for it.
    pub(crate) fn flush(&self, timeout: Duration) {
        if self.is_writer_thread() {
            return;
        }
        let seq = {
            let mut q = lock(&self.q);
            q.flush = true;
            q.seq
        };
        self.cv.notify_one();
        self.wait_written(seq, timeout);
    }

    pub(crate) fn wait_written(&self, seq: u64, timeout: Duration) {
        let t = Instant::now();
        while self.written.load(Ordering::Acquire) < seq && t.elapsed() < timeout {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub(crate) fn is_writer_thread(&self) -> bool {
        self.tid.get().is_some_and(|t| *t == std::thread::current().id())
    }

    /// Panic on the writer thread itself: write straight to the file.
    pub(crate) fn write_direct(&self, line: &str) {
        if let Some(p) = lock(&self.cur).clone() {
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(p) {
                let _ = writeln!(f, "{line}");
            }
        }
    }
}

fn run(w: &'static Writer, mut sink: Sink) {
    let _ = w.tid.set(std::thread::current().id());
    let mut last_flush = Instant::now();
    loop {
        let (norm, prio, flush, seq) = {
            let mut q = lock(&w.q);
            if q.prio.is_empty() && !q.flush && q.norm_bytes < WAKE_BYTES {
                let wait = Duration::from_millis(1000).saturating_sub(last_flush.elapsed()).max(Duration::from_millis(50));
                q = w.cv.wait_timeout(q, wait).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
            }
            let norm = std::mem::take(&mut q.norm);
            let prio = std::mem::take(&mut q.prio);
            q.norm_bytes = 0;
            q.prio_bytes = 0;
            let flush = std::mem::take(&mut q.flush);
            (norm, prio, flush, q.seq)
        };
        let d = w.dropped.swap(0, Ordering::Relaxed);
        if d > 0 {
            sink.write(&w.line("dropped", "w", &serde_json::json!({ "n": d })), w);
        }
        for l in norm.iter().chain(prio.iter()) {
            sink.write(l, w);
        }
        if flush || d > 0 || last_flush.elapsed() >= Duration::from_millis(1000) {
            sink.flush();
            last_flush = Instant::now();
        }
        w.written.store(seq, Ordering::Release);
    }
}

enum Sink {
    Exact(PathBuf, BufWriter<File>),
    Rot(Rot),
}

struct Rot {
    dir: PathBuf,
    prefix: String,
    n: u32,
    f: BufWriter<File>,
    size: u64,
    max_total: u64,
}

fn open_append(p: &Path) -> std::io::Result<BufWriter<File>> {
    OpenOptions::new().create(true).append(true).open(p).map(|f| BufWriter::with_capacity(64 << 10, f))
}

fn seg_path(dir: &Path, prefix: &str, n: u32) -> PathBuf {
    dir.join(format!("{prefix}.{n}.log"))
}

impl Sink {
    fn open(t: Target) -> Option<Sink> {
        match t {
            Target::Exact(p) => {
                if let Some(d) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                    let _ = std::fs::create_dir_all(d);
                }
                let f = open_append(&p).ok()?;
                Some(Sink::Exact(p, f))
            }
            Target::Rotating { dir, proc, max_total } => {
                std::fs::create_dir_all(&dir).ok()?;
                let prefix = format!("{proc}-{}", std::process::id());
                // a reused pid must not append to an old run's segments
                let mut n = 0;
                while seg_path(&dir, &prefix, n).exists() || seg_path(&dir, &prefix, n).with_extension("log.gz").exists() {
                    n += 1;
                }
                let p = seg_path(&dir, &prefix, n);
                let f = open_append(&p).ok()?;
                let (d2, pre2, cur) = (dir.clone(), prefix.clone(), p.clone());
                let _ = std::thread::Builder::new().name("ytune-log-sweep".into()).spawn(move || sweep(&d2, &pre2, max_total, &cur));
                Some(Sink::Rot(Rot { dir, prefix, n, f, size: 0, max_total }))
            }
        }
    }

    fn path(&self) -> PathBuf {
        match self {
            Sink::Exact(p, _) => p.clone(),
            Sink::Rot(r) => seg_path(&r.dir, &r.prefix, r.n),
        }
    }

    fn write(&mut self, line: &str, w: &Writer) {
        match self {
            Sink::Exact(_, f) => {
                let _ = f.write_all(line.as_bytes());
                let _ = f.write_all(b"\n");
            }
            Sink::Rot(r) => {
                let len = line.len() as u64 + 1;
                if r.size > 0 && r.size + len > SEGMENT {
                    r.rotate(w);
                }
                let _ = r.f.write_all(line.as_bytes());
                let _ = r.f.write_all(b"\n");
                r.size += len;
            }
        }
    }

    fn flush(&mut self) {
        let _ = match self {
            Sink::Exact(_, f) => f.flush(),
            Sink::Rot(r) => r.f.flush(),
        };
    }
}

impl Rot {
    fn rotate(&mut self, w: &Writer) {
        let _ = self.f.flush();
        let old = seg_path(&self.dir, &self.prefix, self.n);
        let next = seg_path(&self.dir, &self.prefix, self.n + 1);
        match open_append(&next) {
            Ok(f) => {
                self.f = f; // the old handle closes here
                self.n += 1;
                self.size = 0;
                *lock(&w.cur) = Some(next);
                let (dir, prefix, max_total, cur) = (self.dir.clone(), self.prefix.clone(), self.max_total, seg_path(&self.dir, &self.prefix, self.n));
                let _ = std::thread::Builder::new().name("ytune-log-gzip".into()).spawn(move || {
                    gzip(&old);
                    sweep(&dir, &prefix, max_total, &cur);
                });
            }
            // could not open the next segment (disk full, AV lock): keep this one, try again later
            Err(_) => self.size = SEGMENT * 3 / 4,
        }
    }
}

/// `x.log` -> `x.log.gz` (through a temp name), then the plain file goes.
fn gzip(p: &Path) {
    let gz = p.with_extension("log.gz");
    let tmp = p.with_extension("log.gz.tmp");
    let ok = (|| -> std::io::Result<()> {
        let mut src = File::open(p)?;
        let out = File::create(&tmp)?;
        let mut enc = flate2::write::GzEncoder::new(BufWriter::new(out), flate2::Compression::new(6));
        std::io::copy(&mut src, &mut enc)?;
        enc.finish()?.flush()?;
        std::fs::rename(&tmp, &gz)
    })();
    if ok.is_ok() {
        let _ = std::fs::remove_file(p);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

struct Entry {
    path: PathBuf,
    len: u64,
    age: u64,
    mtime: SystemTime,
    gz: bool,
    mine: bool,
    n: u32,
}

/// Keeps this process's newest KEEP_GZ gz segments, then deletes the oldest files until `logs/` is
/// under `max_total`. Never touches the open segment, this process's pending plain segments, or
/// another process's plain segment written in the last hours (it may still be open).
fn sweep(dir: &Path, prefix: &str, max_total: u64, current: &Path) {
    static ONE: Mutex<()> = Mutex::new(());
    let _g = lock(&ONE);
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    let mut v: Vec<Entry> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let gz = name.ends_with(".log.gz");
            if !gz && !name.ends_with(".log") {
                return None;
            }
            let md = e.metadata().ok()?;
            let mtime = md.modified().unwrap_or(now);
            let stem = name.trim_end_matches(".gz").trim_end_matches(".log");
            let (base, n) = stem.rsplit_once('.').map(|(b, n)| (b, n.parse().unwrap_or(0))).unwrap_or((stem, 0));
            Some(Entry { path: e.path(), len: md.len(), age: now.duration_since(mtime).map(|d| d.as_secs()).unwrap_or(0), mtime, gz, mine: base == prefix, n })
        })
        .collect();
    let mut mine_gz: Vec<usize> = (0..v.len()).filter(|&i| v[i].mine && v[i].gz).collect();
    mine_gz.sort_by_key(|&i| std::cmp::Reverse(v[i].n));
    let mut gone = vec![false; v.len()];
    for &i in mine_gz.iter().skip(KEEP_GZ) {
        if std::fs::remove_file(&v[i].path).is_ok() {
            gone[i] = true;
        }
    }
    let mut total: u64 = (0..v.len()).filter(|&i| !gone[i]).map(|i| v[i].len).sum();
    let mut order: Vec<usize> = (0..v.len()).filter(|&i| !gone[i]).collect();
    order.sort_by_key(|&i| v[i].mtime);
    for i in order {
        if total <= max_total {
            break;
        }
        let e = &v[i];
        let deletable = e.path != current && (e.gz || (!e.mine && e.age > STALE_SECS));
        // on Windows a file another process still has open refuses deletion: skip it
        if deletable && std::fs::remove_file(&e.path).is_ok() {
            total = total.saturating_sub(e.len);
        }
    }
    v.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ytune-logtest-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn writer() -> Writer {
        Writer {
            q: Mutex::new(Q { prio: VecDeque::new(), norm: VecDeque::new(), prio_bytes: 0, norm_bytes: 0, seq: 0, flush: false }),
            cv: Condvar::new(),
            written: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            tid: OnceLock::new(),
            cur: Mutex::new(None),
            common: "\"proc\":\"tui\",\"pid\":1,\"v\":\"0\",\"fl\":\"diag\",\"sess\":\"s\"".into(),
            t0: Instant::now(),
        }
    }

    #[test]
    fn line_is_json_and_capped() {
        let w = writer();
        let l = w.line("x", "i", &serde_json::json!({ "big": "é".repeat(5000) }));
        assert!(l.len() <= LINE_CAP, "{}", l.len());
        let v: serde_json::Value = serde_json::from_str(&l).unwrap();
        assert_eq!(v["p"]["trunc"], true);
        assert_eq!(v["proc"], "tui");
    }

    #[test]
    fn diag_redaction_through_the_line_path() {
        // what log() does: mask, then format (the old call sites take this path too)
        let w = writer();
        let mut p = serde_json::json!({ "ok": true, "cookies": { "SAPISID": "SENTINEL_SAPISID_xyz" }, "e": "SID=SENTINEL_SID_abc" });
        crate::diag::redact::mask_value(&mut p);
        let l = w.line("p:tui-cookies", "i", &p);
        assert!(!l.contains("SENTINEL"), "{l}");
    }

    #[test]
    fn queue_is_byte_bounded_and_prio_has_room() {
        let w = writer();
        let big = "x".repeat(1000);
        let mut n = 0;
        while w.enqueue(big.clone(), false).is_some() {
            n += 1;
        }
        assert!(n <= QUEUE_BYTES / 1000);
        assert!(w.dropped.load(Ordering::Relaxed) >= 1);
        assert!(w.enqueue(big, true).is_some());
    }

    #[test]
    fn gzip_replaces_plain_segment() {
        let d = tmpdir("gz");
        let p = d.join("tui-1.0.log");
        std::fs::write(&p, "line\n".repeat(1000)).unwrap();
        gzip(&p);
        assert!(!p.exists());
        assert!(d.join("tui-1.0.log.gz").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sweep_keeps_own_newest_and_respects_cap() {
        let d = tmpdir("sweep");
        for n in 0..9 {
            std::fs::write(d.join(format!("service-7.{n}.log.gz")), vec![b'x'; 1000]).unwrap();
        }
        // another process's fresh plain segment: never deleted by the sweep
        std::fs::write(d.join("lite-8.0.log"), vec![b'x'; 5000]).unwrap();
        let cur = d.join("service-7.9.log");
        std::fs::write(&cur, b"x").unwrap();
        sweep(&d, "service-7", 1 << 30, &cur);
        let gz = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".gz")).count();
        assert_eq!(gz, KEEP_GZ);
        assert!(d.join("service-7.8.log.gz").exists());
        assert!(!d.join("service-7.0.log.gz").exists());
        sweep(&d, "service-7", 100, &cur);
        assert!(d.join("lite-8.0.log").exists());
        assert!(cur.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
