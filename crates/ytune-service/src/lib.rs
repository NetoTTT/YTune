// YTune background service, shared by every front end (the TUI and the desktop app today; a mobile
// client and a Termux build next). It adds only the service process on top of ytune-core: transport,
// protocol, loop, player hosting, the one session behind the protocol (`queue_session`) and the
// integrations next to it (Discord presence, media controls, scrobbling workers). The shared logic
// (InnerTube, covers, Discord, scrobble, i18n, queue helpers) stays in ytune-core.
pub mod client;
pub mod daemon;
pub mod integrations;
pub mod ipc;
pub mod local;
pub mod opus;
pub mod player;
pub mod policy;
pub mod proto;
pub mod queue_session;
pub mod remote;
pub mod server;
pub use ytune_together as together;

pub use server::{ServeOpts, Session, StartError};

/// The one entry point: runs the service with `make`'s session until it asks to stop.
/// `version` is the hosting binary's, reported in the hello.
pub fn run<S: Session>(opts: ServeOpts, version: &'static str, make: impl FnOnce(std::sync::mpsc::Sender<S::Msg>) -> S) -> Result<(), StartError> {
    proto::set_app_version(version);
    server::run(opts, make)
}

/// The service process exactly as every binary hosts it (`ytune on` / `ytune service`,
/// `ytune-lite service`): the one session (`queue_session::QueueSession`) on endpoint `ep`, so the
/// behaviour never depends on which binary started it. With the fake player (`YTUNE_FAKE_PLAYER`,
/// tests) nothing reaches the network, the real integrations or the settings files.
pub fn serve(ep: String, version: &'static str) -> Result<(), StartError> {
    serve_as(ep, version, player::fake_requested())
}

/// `serve` with the fake player chosen by the caller (in-process tests).
pub fn serve_as(ep: String, version: &'static str, fake: bool) -> Result<(), StartError> {
    use queue_session::{QueueOpts, QueueSession};
    // diagnostics: uptime counts from here
    let _ = ytune_core::player::uptime_s();
    let handover = Some(ytune_core::paths::data_dir().join(handover_name(&ep, fake)));
    // a fake-player (test) service never touches the real sign-in memory
    let account_file = (!fake).then(|| ytune_core::paths::data_dir().join(queue_session::ACCOUNT_FILE));
    #[cfg(windows)]
    no_power_throttling();
    run(ServeOpts::local(ep), version, move |tx| {
        let mut s = QueueSession::new(tx, QueueOpts { fake, bare: fake, offline: fake, handover, account_file });
        // a service stopped for an update / restart left its playback state: go on from there
        s.restore_saved();
        s
    })
}

/// The hand-over file of the service on `ep`: a fake-player (test) service keeps its own per
/// endpoint, so it never takes the state a real service left.
pub fn handover_name(ep: &str, fake: bool) -> String {
    if !fake {
        return queue_session::HANDOVER_FILE.to_string();
    }
    let tag: String = ep.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    format!("handover-fake-{tag}.json")
}

/// Whether this process's binary was replaced on disk since it started (a package manager
/// upgrade renames the new file over the old one; the running process keeps the deleted one).
/// Linux only (`/proc/self/exe`); elsewhere the installer stops the service itself.
pub fn exe_replaced() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link("/proc/self/exe").map(|p| p.to_string_lossy().ends_with(" (deleted)")).unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// The service has no foreground window, so Windows may put it (and the player's web processes it
/// starts) in efficiency mode (EcoQoS), which slows the page down. Opt out for this process.
#[cfg(windows)]
fn no_power_throttling() {
    use windows::Win32::System::Threading::{GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE};
    let st = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    unsafe {
        let _ = SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, &st as *const _ as *const _, std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32);
    }
}
