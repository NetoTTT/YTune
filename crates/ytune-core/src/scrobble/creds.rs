// Scrobbling secrets (data_dir()/scrobble.json, user-only on unix): Last.fm session key and ListenBrainz
// token. Only the scrobble worker reads or writes it. Never logged.
use super::queue::write_atomic;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LastfmCred {
    pub sk: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LbCred {
    pub token: String,
    pub user: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Creds {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lastfm: Option<LastfmCred>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listenbrainz: Option<LbCred>,
}

impl Creds {
    pub fn load(path: &Path) -> Creds {
        std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    pub fn save(&self, path: &Path) {
        if self.lastfm.is_none() && self.listenbrainz.is_none() {
            let _ = std::fs::remove_file(path);
        } else if let Ok(s) = serde_json::to_vec_pretty(self) {
            let _ = write_atomic(path, &s);
        }
    }
}

pub fn default_path() -> PathBuf {
    crate::paths::data_dir().join("scrobble.json")
}
