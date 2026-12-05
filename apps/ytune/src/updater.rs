// Updates: the feed, verification and download live in ytune_core::updater; the running version and the
// public key are compile-time values of this crate (the key comes from build.rs, keys/updater.pub).
pub use ytune_core::updater::*;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Public key placeholder: filled at build time, empty means "installing disabled".
pub fn pubkey() -> &'static str {
    option_env!("YTUNE_UPDATER_PUBKEY").unwrap_or("")
}

#[cfg(windows)]
pub fn check(agent: &ureq::Agent, url: &str) -> Result<Option<Update>, String> {
    ytune_core::updater::check(agent, url, VERSION)
}

/// Where Linux users get a new version: there is no installer to run, the update only points here.
#[cfg(not(windows))]
pub const DOWNLOAD_PAGE: &str = "https://github.com/NetoTTT/YTune/releases";

/// Linux: only whether the feed has a newer version (its Windows installer is of no use here); the
/// update's url is the download page.
#[cfg(not(windows))]
pub fn check(agent: &ureq::Agent, url: &str) -> Result<Option<Update>, String> {
    use ytune_core::i18n::{tr, trf};
    let mut r = agent.get(url).call().map_err(|e| trf("falha ao buscar {}: {}", &[url, &e.to_string()]))?;
    let j: serde_json::Value = r.body_mut().read_json().map_err(|e| trf("latest.json inválido: {}", &[&e.to_string()]))?;
    let version = j["version"].as_str().ok_or_else(|| tr("latest.json sem \"version\""))?.to_string();
    if !is_newer(&version, VERSION) {
        return Ok(None);
    }
    let notes = j["notes"].as_str().unwrap_or("").to_string();
    Ok(Some(Update { version, notes, url: DOWNLOAD_PAGE.to_string(), signature: String::new() }))
}
