// The Rust side of YTune for Android. The phone only joins rooms (listener or DJ): the official
// YouTube Music app plays, the Kotlin side drives it through Android's media controls, and the room
// logic lives here so it follows the same rules as the desktop apps. Exposed through UniFFI
// (Kotlin package `uniffi.ytune_mobile`).
//
// Proof of concept: the bridge works end to end (version, relay address).
uniffi::setup_scaffolding!();

/// This library's version (shown in the app, proves the bridge works).
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// The published relay index (the app downloads it and hands it here).
#[uniffi::export]
pub fn relay_index_url() -> String {
    ytune_core::together::RELAY_INDEX.to_string()
}

/// The relay to use: the `relay` of the index when it is a plain https URL, else the default.
#[uniffi::export]
pub fn relay_from_index(index_json: String) -> String {
    let v: serde_json::Value = serde_json::from_str(&index_json).unwrap_or_default();
    let u = v["relay"].as_str().unwrap_or("").trim().trim_end_matches('/');
    if u.starts_with("https://") && u.len() > 8 && !u.contains(char::is_whitespace) {
        u.to_string()
    } else {
        ytune_core::together::DEFAULT_RELAY.to_string()
    }
}

/// The video id of a YouTube Music / YouTube link, or the id itself.
#[uniffi::export]
pub fn video_id(input: String) -> Option<String> {
    let s = input.trim();
    let ok = |id: &str| id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok(s) {
        return Some(s.to_string());
    }
    let id = if let Some(i) = s.find("v=") {
        &s[i + 2..]
    } else if let Some(i) = s.find("youtu.be/") {
        &s[i + 9..]
    } else {
        return None;
    };
    let id: String = id.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    ok(&id).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_and_ids() {
        assert_eq!(relay_from_index(r#"{"relay":"https://r.example/"}"#.into()), "https://r.example");
        assert_eq!(relay_from_index("nope".into()), ytune_core::together::DEFAULT_RELAY);
        assert_eq!(video_id("dQw4w9WgXcQ".into()).as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_id("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RD".into()).as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_id("https://youtu.be/dQw4w9WgXcQ?si=x".into()).as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(video_id("hello".into()), None);
    }
}
