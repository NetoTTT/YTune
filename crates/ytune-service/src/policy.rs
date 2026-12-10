// Service resource policy, front-end neutral: what to let go of while nothing plays. The session
// reports whether playback is active on every tick; the policy answers what to do, once each:
//   - after `PRESENCE_IDLE` paused / stopped: clear the Discord presence (restored on play)
//   - after the configured idle time (0 = never): hibernate, i.e. drop the hidden web player (frees
//     the WebView memory) and keep only the IPC process; the next play recreates it
use std::time::{Duration, Instant};

/// Paused / stopped this long: the Discord presence is cleared.
pub const PRESENCE_IDLE: Duration = Duration::from_secs(60);

/// Default `idle_minutes` before hibernating.
pub const DEFAULT_IDLE_MINUTES: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleAction {
    ClearPresence,
    Hibernate,
}

/// `idle_minutes` as a duration; None = never hibernate.
pub fn hibernate_after(idle_minutes: u32) -> Option<Duration> {
    (idle_minutes > 0).then(|| Duration::from_secs(idle_minutes as u64 * 60))
}

#[derive(Debug, Default)]
pub struct Idle {
    since: Option<Instant>,
    presence_cleared: bool,
    hibernated: bool,
}

impl Idle {
    /// One step: `active` = something plays (or needs the player, e.g. a login window).
    pub fn step(&mut self, active: bool, now: Instant, hibernate_after: Option<Duration>) -> Vec<IdleAction> {
        if active {
            *self = Idle::default();
            return vec![];
        }
        let since = *self.since.get_or_insert(now);
        let idle = now.saturating_duration_since(since);
        let mut out: Vec<IdleAction> = vec![];
        if !self.presence_cleared && idle >= PRESENCE_IDLE {
            self.presence_cleared = true;
            out.push(IdleAction::ClearPresence);
        }
        if !self.hibernated && hibernate_after.is_some_and(|d| idle >= d) {
            self.hibernated = true;
            out.push(IdleAction::Hibernate);
        }
        out
    }

    /// The player was recreated (or the setting changed): count again from now.
    pub fn reset(&mut self) {
        *self = Idle::default();
    }
}

/// What a front end that quits does with the service it was a client of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitAction {
    /// Nobody else uses it: stop the service (the music stops, the player's memory is freed).
    StopService,
    /// Leave it running: another client (e.g. the TUI) is connected, or the user asked to keep
    /// playing after quitting. Only the front end closes.
    Leave,
}

/// `keep_playing`: the front end's "keep playing after quitting" setting. `others`: subscribers
/// of other processes (`client::other_clients`), None when the service could not be asked (then
/// there is nothing to stop: it is gone or busy, and stopping it blindly could cut another client).
pub fn quit_action(keep_playing: bool, others: Option<usize>) -> QuitAction {
    match others {
        _ if keep_playing => QuitAction::Leave,
        Some(0) => QuitAction::StopService,
        _ => QuitAction::Leave,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_stops_only_an_unused_service() {
        assert_eq!(quit_action(false, Some(0)), QuitAction::StopService, "alone: the service stops");
        assert_eq!(quit_action(false, Some(1)), QuitAction::Leave, "the TUI is connected: only the desktop closes");
        assert_eq!(quit_action(true, Some(0)), QuitAction::Leave, "keep playing after quitting");
        assert_eq!(quit_action(true, Some(2)), QuitAction::Leave);
        assert_eq!(quit_action(false, None), QuitAction::Leave, "unreachable: nothing to stop");
    }

    #[test]
    fn presence_then_hibernate_once_each() {
        let t0 = Instant::now();
        let mut i = Idle::default();
        let h = hibernate_after(10);
        assert!(i.step(true, t0, h).is_empty());
        assert!(i.step(false, t0, h).is_empty());
        assert!(i.step(false, t0 + Duration::from_secs(59), h).is_empty());
        assert_eq!(i.step(false, t0 + Duration::from_secs(60), h), [IdleAction::ClearPresence]);
        assert!(i.step(false, t0 + Duration::from_secs(120), h).is_empty(), "once");
        assert_eq!(i.step(false, t0 + Duration::from_secs(600), h), [IdleAction::Hibernate]);
        assert!(i.step(false, t0 + Duration::from_secs(900), h).is_empty(), "once");
        // play again: counts from zero
        assert!(i.step(true, t0 + Duration::from_secs(901), h).is_empty());
        assert!(i.step(false, t0 + Duration::from_secs(902), h).is_empty());
        assert_eq!(i.step(false, t0 + Duration::from_secs(962), h), [IdleAction::ClearPresence]);
    }

    #[test]
    fn zero_never_hibernates() {
        let t0 = Instant::now();
        let mut i = Idle::default();
        assert_eq!(hibernate_after(0), None);
        i.step(false, t0, None);
        let all: Vec<IdleAction> = i.step(false, t0 + Duration::from_secs(86_400), None);
        assert_eq!(all, [IdleAction::ClearPresence]);
    }
}
