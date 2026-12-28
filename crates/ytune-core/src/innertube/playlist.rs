// Saving tracks into the account's playlists (YouTube Music's "Salvar" / "Salvar na playlist").
// Request bodies and response parsing are pure functions (tested on trimmed fixtures captured from
// the web player on 2026-12-14, see docs/src/dev/ytmusic-api.md); the `Api` methods only send them.
// All of these need a signed-in session (cookies + SAPISIDHASH, see `Api::call_q`).
use super::Api;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// One of the account's playlists the tracks can be added to (`get_add_to_playlist`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaylistOption {
    pub id: String,
    pub title: String,
    /// "4 itens" / "1.078 músicas" as YouTube words it (may be empty)
    pub count_text: String,
    pub thumb: Option<String>,
}

/// What `browse/edit_playlist` said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddResult {
    Added,
    /// STATUS_FAILED with a confirm dialog: one or more tracks already are in the playlist and
    /// nothing was added. Ask, then call again with `skip_duplicates` (DEDUPE_OPTION_SKIP).
    Duplicates,
}

/// Privacy of a new playlist (`playlist/create`'s `privacyStatus`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Privacy {
    #[default]
    Private,
    Unlisted,
    Public,
}

impl Privacy {
    pub fn as_str(self) -> &'static str {
        match self {
            Privacy::Private => "PRIVATE",
            Privacy::Unlisted => "UNLISTED",
            Privacy::Public => "PUBLIC",
        }
    }

    /// PRIVATE / UNLISTED / PUBLIC (any case); anything else is private.
    pub fn parse(s: &str) -> Privacy {
        match s.to_ascii_uppercase().as_str() {
            "UNLISTED" => Privacy::Unlisted,
            "PUBLIC" => Privacy::Public,
            _ => Privacy::Private,
        }
    }
}

/// Playlists the add dialog never lists here: Liked music (a like, not a playlist edit) and
/// Watch Later.
const SKIPPED: [&str; 2] = ["LM", "WL"];

/// Most tracks sent in one request (the web player sends the whole played part; this only keeps a
/// runaway queue from building a huge body).
pub const MAX_IDS: usize = 500;

fn text(v: &Value) -> String {
    if let Some(s) = v["simpleText"].as_str() {
        return s.to_string();
    }
    v["runs"].as_array().map(|a| a.iter().filter_map(|r| r["text"].as_str()).collect::<String>()).unwrap_or_default()
}

fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m.get(key).or_else(|| m.values().find_map(|x| find_key(x, key))),
        Value::Array(a) => a.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

fn ids(video_ids: &[String]) -> Vec<&str> {
    video_ids.iter().map(String::as_str).filter(|s| !s.is_empty()).take(MAX_IDS).collect()
}

/// Body of `playlist/get_add_to_playlist`.
pub fn options_body(video_ids: &[String]) -> Value {
    json!({ "videoIds": ids(video_ids), "excludeWatchLater": false })
}

/// The playlists of a `get_add_to_playlist` answer, in YouTube's order (most recent first),
/// without Liked music / Watch Later and entries that cannot take tracks.
pub fn options(raw: &Value) -> Vec<PlaylistOption> {
    let Some(list) = find_key(raw, "addToPlaylistRenderer").and_then(|r| r["playlists"].as_array()) else {
        return vec![];
    };
    list.iter()
        .filter_map(|p| p.get("playlistAddToOptionRenderer"))
        .filter_map(|r| {
            let id = r["playlistId"].as_str()?.to_string();
            if id.is_empty() || SKIPPED.contains(&id.as_str()) {
                return None;
            }
            // Liked music is added with a likeEndpoint: only playlist edits are real playlists here
            let ep = &r["addToPlaylistServiceEndpoint"];
            if !ep.is_null() && ep.get("playlistEditEndpoint").is_none() {
                return None;
            }
            let thumb = find_key(&r["thumbnailRenderer"], "thumbnails")
                .and_then(|t| t.as_array())
                .and_then(|a| a.last())
                .and_then(|t| t["url"].as_str())
                .map(String::from);
            Some(PlaylistOption { title: text(&r["title"]), count_text: text(&r["shortBylineText"]), thumb, id })
        })
        .collect()
}

/// Body of `browse/edit_playlist` adding `video_ids` (DEDUPE_OPTION_CHECK, or DEDUPE_OPTION_SKIP
/// when the user already confirmed the duplicate dialog).
pub fn add_body(playlist_id: &str, video_ids: &[String], skip_duplicates: bool) -> Value {
    let dedupe = if skip_duplicates { "DEDUPE_OPTION_SKIP" } else { "DEDUPE_OPTION_CHECK" };
    let actions: Vec<Value> = ids(video_ids)
        .into_iter()
        .map(|v| json!({ "addedVideoId": v, "action": "ACTION_ADD_VIDEO", "dedupeOption": dedupe }))
        .collect();
    json!({ "playlistId": playlist_id, "actions": actions })
}

/// Reads an `edit_playlist` answer.
pub fn add_result(raw: &Value) -> Result<AddResult, String> {
    match raw["status"].as_str() {
        Some("STATUS_SUCCEEDED") => Ok(AddResult::Added),
        Some("STATUS_FAILED") if find_key(&raw["actions"], "confirmDialogEndpoint").is_some() => Ok(AddResult::Duplicates),
        Some(s) => Err(format!("edit_playlist: {s}")),
        None => Err("edit_playlist: no status".into()),
    }
}

/// Body of `playlist/create` (the documented `privacyStatus` form, also accepted by the web).
pub fn create_body(title: &str, privacy: Privacy, video_ids: &[String]) -> Value {
    let title: String = title.trim().chars().take(150).collect();
    let mut b = json!({ "title": title, "description": "", "privacyStatus": privacy.as_str() });
    let v = ids(video_ids);
    if !v.is_empty() {
        b["videoIds"] = json!(v);
    }
    b
}

/// The new playlist's id from a `playlist/create` answer (without the "VL" browse prefix).
pub fn created_id(raw: &Value) -> Option<String> {
    if let Some(id) = raw["playlistId"].as_str().filter(|s| !s.is_empty()) {
        return Some(id.to_string());
    }
    let b = find_key(&raw["actions"], "browseEndpoint")?["browseId"].as_str()?;
    Some(b.strip_prefix("VL").unwrap_or(b).to_string()).filter(|s| !s.is_empty())
}

/// Body of `playlist/delete`.
pub fn delete_body(playlist_id: &str) -> Value {
    json!({ "playlistId": playlist_id })
}

/// Whether a `playlist/delete` answer says it worked: no `error`, and no `status` other than
/// `STATUS_SUCCEEDED`. The site usually adds `handlePlaylistDeletionCommand`, but a bare 200 is not
/// proof of failure (ytmusicapi treats `status` as optional), and a false "failed" would make the
/// user retry a delete that already happened.
pub fn deleted(raw: &Value) -> bool {
    if raw.get("error").is_some() {
        return false;
    }
    match raw["status"].as_str() {
        Some(s) => s == "STATUS_SUCCEEDED",
        None => true,
    }
}

/// The video ids already in a playlist page (and its continuations), for "skip the repeated ones".
fn page_ids(page: &Value, out: &mut Vec<String>) -> Option<String> {
    let mut cont = None;
    for sh in page["shelves"].as_array().into_iter().flatten() {
        for it in sh["items"].as_array().into_iter().flatten() {
            if let Some(v) = it["videoId"].as_str() {
                out.push(v.to_string());
            }
        }
        if cont.is_none() {
            cont = sh["continuation"].as_str().map(String::from);
        }
    }
    cont
}

/// Splits `video_ids` into (new, already there) against a playlist's current ids, keeping order.
pub fn split_new(video_ids: &[String], existing: &[String]) -> (Vec<String>, Vec<String>) {
    let have: std::collections::HashSet<&str> = existing.iter().map(String::as_str).collect();
    video_ids.iter().cloned().partition(|v| !have.contains(v.as_str()))
}

/// What `add_new_only` did: how many tracks went in and how many were already there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    pub added: usize,
    pub skipped: usize,
}

/// The playlist calls a save needs, so the save flow can run on a mock in tests.
pub trait PlaylistApi {
    fn add_to_playlist_options(&self, video_ids: &[String]) -> Result<Vec<PlaylistOption>, String>;
    fn add_to_playlist(&self, playlist_id: &str, video_ids: &[String], skip_duplicates: bool) -> Result<AddResult, String>;
    fn create_playlist(&self, title: &str, privacy: Privacy, video_ids: &[String]) -> Result<String, String>;
    fn playlist_video_ids(&self, playlist_id: &str, pages: usize) -> Result<Vec<String>, String>;
}

/// Adds only the tracks the playlist does not have yet (the default save, "skip repeated"):
/// reads the playlist (up to 20 continuation pages), adds the rest with DEDUPE_OPTION_CHECK and,
/// when YouTube still answers with the duplicates dialog (a playlist longer than what was read),
/// sends the same filtered list again with DEDUPE_OPTION_SKIP. Nothing is sent when every track
/// is already there.
pub fn add_new_only(api: &impl PlaylistApi, playlist_id: &str, video_ids: &[String]) -> Result<Saved, String> {
    let existing = api.playlist_video_ids(playlist_id, 20)?;
    let (new, old) = split_new(video_ids, &existing);
    if new.is_empty() {
        return Ok(Saved { added: 0, skipped: old.len() });
    }
    if api.add_to_playlist(playlist_id, &new, false)? == AddResult::Duplicates {
        api.add_to_playlist(playlist_id, &new, true)?;
    }
    Ok(Saved { added: new.len(), skipped: old.len() })
}

impl PlaylistApi for Api {
    fn add_to_playlist_options(&self, v: &[String]) -> Result<Vec<PlaylistOption>, String> {
        Api::add_to_playlist_options(self, v)
    }
    fn add_to_playlist(&self, p: &str, v: &[String], skip: bool) -> Result<AddResult, String> {
        Api::add_to_playlist(self, p, v, skip)
    }
    fn create_playlist(&self, t: &str, pr: Privacy, v: &[String]) -> Result<String, String> {
        Api::create_playlist(self, t, pr, v)
    }
    fn playlist_video_ids(&self, p: &str, pages: usize) -> Result<Vec<String>, String> {
        Api::playlist_video_ids(self, p, pages)
    }
}

impl Api {
    /// The account's playlists the tracks can be added to (signed in only).
    pub fn add_to_playlist_options(&self, video_ids: &[String]) -> Result<Vec<PlaylistOption>, String> {
        let raw = self.call("playlist/get_add_to_playlist", options_body(video_ids))?;
        if find_key(&raw, "addToPlaylistRenderer").is_none() {
            return Err("no playlists (signed out?)".into());
        }
        Ok(options(&raw))
    }

    /// Adds the tracks to a playlist. `skip_duplicates` = DEDUPE_OPTION_SKIP (what the web's
    /// "Adicionar mesmo assim" sends); without it a playlist that already has one of them answers
    /// `Duplicates` and nothing is added.
    pub fn add_to_playlist(&self, playlist_id: &str, video_ids: &[String], skip_duplicates: bool) -> Result<AddResult, String> {
        if playlist_id.is_empty() || ids(video_ids).is_empty() {
            return Err("nothing to add".into());
        }
        add_result(&self.call("browse/edit_playlist", add_body(playlist_id, video_ids, skip_duplicates))?)
    }

    /// A new playlist with the tracks; answers its id.
    pub fn create_playlist(&self, title: &str, privacy: Privacy, video_ids: &[String]) -> Result<String, String> {
        if title.trim().is_empty() {
            return Err("empty title".into());
        }
        created_id(&self.call("playlist/create", create_body(title, privacy, video_ids))?).ok_or_else(|| "playlist/create: no id".into())
    }

    /// Deletes one of the account's playlists.
    pub fn delete_playlist(&self, playlist_id: &str) -> Result<(), String> {
        if playlist_id.is_empty() || SKIPPED.contains(&playlist_id) {
            return Err("invalid playlist".into());
        }
        if deleted(&self.call("playlist/delete", delete_body(playlist_id))?) {
            Ok(())
        } else {
            Err("playlist/delete failed".into())
        }
    }

    /// The video ids a playlist already has (its page plus up to `pages` continuations).
    pub fn playlist_video_ids(&self, playlist_id: &str, pages: usize) -> Result<Vec<String>, String> {
        let browse = if playlist_id.starts_with("VL") { playlist_id.to_string() } else { format!("VL{playlist_id}") };
        let mut out = Vec::new();
        let mut cont = page_ids(&self.page(&browse)?, &mut out);
        for _ in 0..pages {
            let Some(t) = cont.take() else { break };
            let m = self.more("browse", &t)?;
            for it in m["items"].as_array().into_iter().flatten() {
                if let Some(v) = it["videoId"].as_str() {
                    out.push(v.to_string());
                }
            }
            cont = m["continuation"].as_str().map(String::from);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fx(name: &str) -> Value {
        let s = match name {
            "options" => include_str!("fixtures/get_add_to_playlist.json"),
            "dup" => include_str!("fixtures/edit_playlist_duplicates.json"),
            "ok" => include_str!("fixtures/edit_playlist_ok.json"),
            "create" => include_str!("fixtures/playlist_create.json"),
            "delete" => include_str!("fixtures/playlist_delete.json"),
            _ => unreachable!(),
        };
        serde_json::from_str(s).unwrap()
    }

    fn v(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn options_skip_liked_and_watch_later() {
        let o = options(&fx("options"));
        assert_eq!(o.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["PLtest01xxxx", "PLtest02xxxx"]);
        assert_eq!(o[0].title, "Test 01");
        assert_eq!(o[0].count_text, "4 itens");
        assert_eq!(o[0].thumb.as_deref(), Some("https://i.ytimg.com/b.jpg"));
        // simpleText byline, no thumbnail at all
        assert_eq!(o[1].count_text, "1.078 músicas");
        assert_eq!(o[1].thumb, None);
    }

    #[test]
    fn options_tolerate_missing_fields() {
        assert!(options(&Value::Null).is_empty());
        assert!(options(&json!({ "contents": [{ "addToPlaylistRenderer": {} }] })).is_empty());
        let o = options(&json!({ "contents": [{ "addToPlaylistRenderer": { "playlists": [
            { "playlistAddToOptionRenderer": { "playlistId": "PLx" } },
            { "playlistAddToOptionRenderer": { "title": { "simpleText": "no id" } } },
            { "somethingElse": {} } ] } }] }));
        assert_eq!(o, vec![PlaylistOption { id: "PLx".into(), ..Default::default() }]);
    }

    #[test]
    fn request_bodies() {
        assert_eq!(options_body(&v(&["a", "", "b"])), json!({ "videoIds": ["a", "b"], "excludeWatchLater": false }));
        let b = add_body("PL1", &v(&["a", "b"]), false);
        assert_eq!(b["playlistId"], "PL1");
        assert_eq!(b["actions"][1], json!({ "addedVideoId": "b", "action": "ACTION_ADD_VIDEO", "dedupeOption": "DEDUPE_OPTION_CHECK" }));
        assert_eq!(add_body("PL1", &v(&["a"]), true)["actions"][0]["dedupeOption"], "DEDUPE_OPTION_SKIP");
        let c = create_body("  Mix  ", Privacy::default(), &v(&["a"]));
        assert_eq!(c, json!({ "title": "Mix", "description": "", "privacyStatus": "PRIVATE", "videoIds": ["a"] }));
        assert!(create_body("x", Privacy::Public, &[]).get("videoIds").is_none());
        assert_eq!(create_body("x", Privacy::parse("unlisted"), &[])["privacyStatus"], "UNLISTED");
        assert_eq!(Privacy::parse("??"), Privacy::Private);
        assert_eq!(delete_body("PL1"), json!({ "playlistId": "PL1" }));
        let many: Vec<String> = (0..MAX_IDS + 5).map(|i| format!("v{i}")).collect();
        assert_eq!(add_body("PL1", &many, false)["actions"].as_array().unwrap().len(), MAX_IDS);
    }

    #[test]
    fn edit_results() {
        assert_eq!(add_result(&fx("ok")), Ok(AddResult::Added));
        assert_eq!(add_result(&fx("dup")), Ok(AddResult::Duplicates));
        assert!(add_result(&json!({ "status": "STATUS_FAILED" })).is_err());
        assert!(add_result(&json!({})).is_err());
    }

    #[test]
    fn create_and_delete_answers() {
        assert_eq!(created_id(&fx("create")).as_deref(), Some("PLtestNEWxxx"));
        // no top-level id: the browse endpoint's, without "VL"
        assert_eq!(created_id(&json!({ "actions": [{ "browseEndpoint": { "browseId": "VLPLabc" } }] })).as_deref(), Some("PLabc"));
        assert_eq!(created_id(&json!({})), None);
        assert!(deleted(&fx("delete")));
        assert!(!deleted(&json!({ "error": { "code": 403 } })));
        assert!(deleted(&json!({ "status": "STATUS_SUCCEEDED" })));
        assert!(deleted(&json!({})));
        assert!(deleted(&json!({ "responseContext": {} })));
        assert!(!deleted(&json!({ "status": "STATUS_FAILED" })));
    }

    #[test]
    fn split_keeps_order() {
        let (n, o) = split_new(&v(&["a", "b", "c", "d"]), &v(&["c", "a", "z"]));
        assert_eq!(n, ["b", "d"]);
        assert_eq!(o, ["a", "c"]);
    }

    #[test]
    fn existing_ids_from_a_playlist_page() {
        let page = json!({ "shelves": [{ "items": [{ "videoId": "a" }, { "kind": "x" }, { "videoId": "b" }], "continuation": "C" }] });
        let mut out = vec![];
        assert_eq!(page_ids(&page, &mut out).as_deref(), Some("C"));
        assert_eq!(out, ["a", "b"]);
    }
}
