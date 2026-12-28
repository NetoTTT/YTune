// Bounded retries for the free metadata services (MusicBrainz, Cover Art Archive, LRCLIB): a busy
// answer (429, 5xx) or a network error is asked again a couple of times, then the key rests for a
// while so a later play asks again instead of hammering a service that is down.
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Waits before the 2nd and 3rd attempt (a Retry-After from the server wins, capped at `MAX_WAIT`).
pub const BACKOFF: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(5)];
const MAX_WAIT: Duration = Duration::from_secs(30);
/// How long a key that kept failing is left alone.
pub const COOLDOWN: Duration = Duration::from_secs(10 * 60);

/// Worth asking again: rate limited or the server is busy / broken.
pub fn transient(code: u16) -> bool {
    code == 429 || code >= 500
}

/// One attempt: Ok((status, body, Retry-After)) or a network error.
pub type Attempt<T> = Result<(u16, T, Option<Duration>), String>;

/// Runs `get` up to `1 + BACKOFF.len()` times while it fails or answers a transient status,
/// calling `pause` in between. Returns the last answer (a transient status is still an Ok).
pub fn run<T>(mut get: impl FnMut() -> Attempt<T>, pause: &dyn Fn(Duration)) -> Result<(u16, T), String> {
    let mut i = 0;
    loop {
        let r = get();
        let after = r.as_ref().ok().and_then(|x| x.2);
        let again = !matches!(&r, Ok(x) if !transient(x.0));
        if !again || i >= BACKOFF.len() {
            return r.map(|(c, b, _)| (c, b));
        }
        pause(after.unwrap_or(BACKOFF[i]).min(MAX_WAIT).max(BACKOFF[i]));
        i += 1;
    }
}

/// The Retry-After header in seconds (the date form is ignored).
pub fn retry_after(v: Option<&str>) -> Option<Duration> {
    v?.trim().parse::<u64>().ok().map(Duration::from_secs)
}

/// Keys that kept failing, per service, for `COOLDOWN`.
pub struct Cooldown(Mutex<BTreeMap<String, Instant>>);

impl Cooldown {
    pub const fn new() -> Self {
        Cooldown(Mutex::new(BTreeMap::new()))
    }

    pub fn resting(&self, k: &str) -> bool {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, t| t.elapsed() < COOLDOWN);
        m.contains_key(k)
    }

    pub fn rest(&self, k: &str) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(k.to_string(), Instant::now());
    }
}

impl Default for Cooldown {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn retries_busy_answers_then_gives_up() {
        let waits = RefCell::new(vec![]);
        let pause = |d: Duration| waits.borrow_mut().push(d);
        let n = RefCell::new(0);
        // 503, network error, then 200
        let r = run(
            || {
                *n.borrow_mut() += 1;
                match *n.borrow() {
                    1 => Ok((503, "busy", Some(Duration::from_secs(7)))),
                    2 => Err("reset".into()),
                    _ => Ok((200, "ok", None)),
                }
            },
            &pause,
        );
        assert_eq!(r, Ok((200, "ok")));
        assert_eq!(*waits.borrow(), [Duration::from_secs(7), BACKOFF[1]], "Retry-After wins over the backoff");
        // always 503: three attempts, the last answer comes back
        waits.borrow_mut().clear();
        *n.borrow_mut() = 0;
        let r = run(|| { *n.borrow_mut() += 1; Ok((503, "busy", Some(Duration::from_secs(999)))) }, &pause);
        assert_eq!((r, *n.borrow()), (Ok((503, "busy")), 3));
        assert_eq!(*waits.borrow(), [MAX_WAIT, MAX_WAIT]);
        // a 404 is an answer, not asked again
        *n.borrow_mut() = 0;
        assert_eq!(run(|| { *n.borrow_mut() += 1; Ok((404, "", None)) }, &pause), Ok((404, "")));
        assert_eq!(*n.borrow(), 1);
        assert_eq!(retry_after(Some(" 12 ")), Some(Duration::from_secs(12)));
        assert_eq!(retry_after(Some("Wed, 21 Oct 2015 07:28:00 GMT")), None);
        let c = Cooldown::new();
        assert!(!c.resting("k"));
        c.rest("k");
        assert!(c.resting("k") && !c.resting("j"));
    }
}
