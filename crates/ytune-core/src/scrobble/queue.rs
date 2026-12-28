// Persistent retry queue (data_dir()/scrobble-queue.json). Each entry remembers whether ListenBrainz
// still needs it (older builds also wrote a `lastfm` flag: ignored, such entries are dropped).
// Shared by both apps: writers take a short lock file and re-load before changing it.
use super::Listen;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const CAP: usize = 1000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub listen: Listen,
    #[serde(default)]
    pub lb: bool,
}

pub struct Queue {
    path: PathBuf,
    pub items: Vec<Pending>,
}

/// Atomic write: tmp file then rename. On unix the file is created user-only (0600).
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp)?;
        f.write_all(data)?;
    }
    std::fs::rename(&tmp, path)
}

/// Cross-process lock: lock file created exclusively, removed on drop; stale after 30 s.
pub struct Lock(PathBuf);

impl Lock {
    pub fn take(path: PathBuf) -> Option<Lock> {
        for _ in 0..50 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Some(Lock(path)),
                Err(_) => {
                    let old = std::fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|m| SystemTime::now().duration_since(m).ok())
                        .is_some_and(|age| age > Duration::from_secs(30));
                    if old {
                        let _ = std::fs::remove_file(&path);
                    } else {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
            }
        }
        None
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Queue {
    pub fn load(path: PathBuf) -> Queue {
        let items = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Queue { path, items }
    }
    pub fn reload(&mut self) {
        *self = Queue::load(std::mem::take(&mut self.path));
    }
    pub fn lock(&self) -> Option<Lock> {
        Lock::take(self.path.with_extension("lock"))
    }
    pub fn push(&mut self, p: Pending) {
        self.items.push(p);
        let over = self.items.len().saturating_sub(CAP);
        self.items.drain(..over);
    }
    /// Removes entries ListenBrainz no longer needs, then writes the file (deleted when empty).
    pub fn save(&mut self) {
        self.items.retain(|p| p.lb);
        if self.items.is_empty() {
            let _ = std::fs::remove_file(&self.path);
        } else if let Ok(s) = serde_json::to_vec(&self.items) {
            let _ = write_atomic(&self.path, &s);
        }
    }
}

/// Fresh temp folder for tests.
#[cfg(test)]
pub fn tests_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ytune-scrobble-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scrobble::Track;

    fn p(i: i64) -> Pending {
        let track = Track { video_id: "v".into(), title: "T".into(), artist: "A".into(), album: String::new(), duration: 100.0, ..Default::default() };
        Pending { listen: Listen { track, started_at: i }, lb: true }
    }

    #[test]
    fn roundtrip_cap_and_lock() {
        let d = tests_dir("queue");
        let f = d.join("q.json");
        let mut q = Queue::load(f.clone());
        assert!(q.items.is_empty());
        for i in 0..(CAP as i64 + 5) {
            q.push(p(i));
        }
        q.save();
        let mut q2 = Queue::load(f.clone());
        assert_eq!(q2.items.len(), CAP);
        assert_eq!(q2.items[0].listen.started_at, 5);
        {
            let _l = q2.lock().unwrap();
            assert!(Lock::take(f.with_extension("lock")).is_none());
        }
        assert!(q2.lock().is_some());
        for it in &mut q2.items {
            it.lb = false;
        }
        q2.save();
        assert!(!f.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn reads_files_from_older_builds() {
        let d = tests_dir("old");
        let f = d.join("q.json");
        let l = r#"{"track":{"video_id":"v","title":"T","artist":"A","album":"","duration":100.0},"started_at":1}"#;
        std::fs::write(&f, format!(r#"[{{"listen":{l},"lastfm":true,"lb":true}},{{"listen":{l},"lastfm":true,"lb":false}}]"#)).unwrap();
        let mut q = Queue::load(f.clone());
        assert_eq!(q.items.len(), 2);
        q.save();
        assert_eq!(Queue::load(f.clone()).items.len(), 1);
        let c = d.join("c.json");
        std::fs::write(&c, r#"{"lastfm":{"sk":"SK","name":"bob"},"listenbrainz":{"token":"t","user":"ann"}}"#).unwrap();
        let cr = super::super::creds::Creds::load(&c);
        assert_eq!(cr.listenbrainz.unwrap().user, "ann");
        let _ = std::fs::remove_dir_all(&d);
    }
}
