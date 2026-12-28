// Response parsing. Defensive: renderers are
// collected recursively and unknown shapes are ignored.
#![allow(dead_code)]
use serde_json::{json, Value};

fn text_runs(v: &Value) -> Vec<String> {
    if let Some(s) = v["simpleText"].as_str() {
        return vec![s.to_string()];
    }
    v.get("runs")
        .and_then(|r| r.as_array())
        .map(|a| a.iter().filter_map(|x| x["text"].as_str().map(String::from)).collect())
        .unwrap_or_default()
}

fn joined(v: &Value) -> String {
    text_runs(v).join("")
}

fn last_thumb(v: &Value) -> Option<String> {
    v.as_array()?.last()?["url"].as_str().map(String::from)
}

fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m.get(key).or_else(|| m.values().find_map(|x| find_key(x, key))),
        Value::Array(a) => a.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

/// Any thumbnail list below `v` (header and list-item shapes differ a lot).
fn any_thumb(v: &Value) -> Option<String> {
    find_key(v, "thumbnails").and_then(last_thumb)
}

/// album | artist | playlist | list, from a browse endpoint's page type.
fn kind_of(browse: &Value) -> &'static str {
    let pt = browse["browseEndpointContextSupportedConfigs"]["browseEndpointContextMusicConfig"]["pageType"]
        .as_str()
        .unwrap_or("");
    let id = browse["browseId"].as_str().unwrap_or("");
    match pt {
        "MUSIC_PAGE_TYPE_ALBUM" | "MUSIC_PAGE_TYPE_AUDIOBOOK" => "album",
        "MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL" | "MUSIC_PAGE_TYPE_LIBRARY_ARTIST" => "artist",
        "MUSIC_PAGE_TYPE_PLAYLIST" => "playlist",
        _ if id.starts_with("MPREb") => "album",
        _ if id.starts_with("UC") || id.starts_with("MPLAUC") => "artist",
        _ if id.starts_with("VL") => "playlist",
        _ => "list",
    }
}

/// Playlist to queue when a card/row is played directly (its play overlay / buttons).
fn play_playlist(v: &Value) -> Option<String> {
    find_key(v, "watchPlaylistEndpoint")
        .or_else(|| find_key(v, "watchEndpoint"))
        .and_then(|w| w["playlistId"].as_str())
        .map(String::from)
}

fn run_link(v: &Value, want: &str) -> Option<String> {
    v["runs"].as_array()?.iter().find_map(|r| {
        let b = &r["navigationEndpoint"]["browseEndpoint"];
        if kind_of(b) == want {
            b["browseId"].as_str().map(String::from)
        } else {
            None
        }
    })
}

/// First run of `v` that links to an artist page.
fn artist_id(v: &Value) -> Option<String> {
    run_link(v, "artist")
}

/// Type words YouTube Music puts first in a row byline ("Música • Artista • 3:05").
/// Covers every `hl` the app sends (pt en es de fr it zh-CN ja).
const TYPE_WORDS: [&str; 61] = [
    "Song", "Video", "Episode", "Album", "Single", "EP", "Artist", "Playlist", "Profile", "Podcast", "Música", "Vídeo",
    "Episódio", "Álbum", "Artista", "Perfil", "Canção", "Audiobook", "Audiolivro", "Station",
    "Canción", "Sencillo", "Episodio", "Lista de reproducción", "Pódcast", "Titel", "Künstler", "Folge", "Profil", "Hörbuch",
    "Titre", "Chanson", "Vidéo", "Artiste", "Épisode", "Livre audio", "Brano", "Singolo", "Profilo", "Audiolibro", "Lied",
    "歌曲", "视频", "专辑", "单曲", "艺人", "播放列表", "个人资料", "播客", "单集", "有声读物",
    "曲", "動画", "アルバム", "シングル", "アーティスト", "プレイリスト", "プロフィール", "ポッドキャスト", "エピソード", "オーディオブック",
];

fn is_duration(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && s.contains(':') && s.split(':').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// A row byline split on its " • " runs. `kind`: the leading type word (if any); `artist`: the
/// artist part exactly as written ("A e B", "A, B & C"); `album`: the album part; `info`: the rest
/// (plays, views, year, subscribers...); `duration` when the byline carries it.
struct Byline {
    kind: Option<String>,
    artist: String,
    artist_id: Option<String>,
    album: Option<String>,
    info: Vec<String>,
    duration: Option<String>,
}

fn byline(v: &Value) -> Byline {
    let runs = v["runs"].as_array().cloned().unwrap_or_default();
    // Segments of runs between the " • " separators.
    let mut segs: Vec<Vec<&Value>> = vec![vec![]];
    for r in &runs {
        if r["text"].as_str().map(|t| t.trim() == "•").unwrap_or(false) {
            segs.push(vec![]);
        } else {
            segs.last_mut().unwrap().push(r);
        }
    }
    let text = |seg: &Vec<&Value>| -> String {
        let t: String = seg.iter().filter_map(|r| r["text"].as_str()).collect();
        t.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let links = |seg: &Vec<&Value>, want: &str| seg.iter().any(|r| kind_of(&r["navigationEndpoint"]["browseEndpoint"]) == want);
    let mut b = Byline { kind: None, artist: String::new(), artist_id: artist_id(v), album: None, info: vec![], duration: None };
    let mut segs: Vec<Vec<&Value>> = segs.into_iter().filter(|s| !text(s).is_empty()).collect();
    if let Some(first) = segs.first() {
        let t = text(first);
        if TYPE_WORDS.contains(&t.as_str()) && !links(first, "artist") {
            b.kind = Some(t);
            segs.remove(0);
        }
    }
    // The artist part: the one linking to an artist page, else the first plain one.
    let ai = segs.iter().position(|s| links(s, "artist")).or_else(|| {
        segs.iter().position(|s| {
            let t = text(s);
            !is_duration(&t) && !links(s, "album") && !t.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false)
        })
    });
    for (i, sg) in segs.iter().enumerate() {
        let t = text(sg);
        if Some(i) == ai {
            b.artist = t;
        } else if is_duration(&t) {
            b.duration = Some(t);
        } else if links(sg, "album") && b.album.is_none() {
            b.album = Some(t);
        } else {
            b.info.push(t);
        }
    }
    b
}

fn list_item(r: &Value) -> Option<Value> {
    let cols = r["flexColumns"].as_array()?;
    let null = Value::Null;
    let col = |i: usize| -> &Value {
        cols.get(i).map(|c| &c["musicResponsiveListItemFlexColumnRenderer"]["text"]).unwrap_or(&null)
    };
    let title = text_runs(col(0)).join("");
    let title = if title.is_empty() { None } else { Some(title) };
    let thumb = any_thumb(&r["thumbnail"]);
    let by = byline(col(1));
    // Further columns: plays ("Tocou 6 mi vezes") or the album on some layouts.
    let extra = (2..cols.len()).map(|i| joined(col(i))).filter(|t| !t.trim().is_empty()).collect::<Vec<_>>();
    let vid = r["playlistItemData"]["videoId"]
        .as_str()
        .or_else(|| find_key(&col(0)["runs"], "watchEndpoint").and_then(|w| w["videoId"].as_str()))
        .or_else(|| find_key(&r["overlay"], "watchEndpoint").and_then(|w| w["videoId"].as_str()));
    let b = &r["navigationEndpoint"]["browseEndpoint"];
    // A row that browses somewhere (podcast, profile...) is a page even if its overlay can play.
    let is_page = b["browseId"].is_string() && (kind_of(b) != "list" || matches!(by.kind.as_deref(), Some("Podcast")));
    if let (Some(vid), false) = (vid, is_page) {
        let duration = text_runs(&r["fixedColumns"][0]["musicResponsiveListItemFixedColumnRenderer"]["text"])
            .first()
            .cloned()
            .or(by.duration.clone());
        let album_id = (1..cols.len()).find_map(|i| run_link(col(i), "album"));
        let album_name = by.album.clone().or_else(|| (2..cols.len()).find(|&i| run_link(col(i), "album").is_some()).map(|i| joined(col(i))));
        return Some(json!({
            "kind": "song",
            "type": by.kind,
            "title": title,
            "artist": by.artist,
            "artistId": by.artist_id,
            "album": album_name,
            "albumId": album_id,
            "info": by.info.first().cloned().or_else(|| extra.iter().find(|e| Some(*e) != album_name.as_ref()).cloned()),
            "videoId": vid,
            "thumb": thumb,
            "duration": duration,
            "mvt": video_type(&r["overlay"]).or_else(|| video_type(&col(0)["runs"])),
            // the row's like button: on "Liked music" it says LIKE even where the player's answer for
            // this exact video id does not (the like sits on its song / clip counterpart)
            "rating": find_key(&r["menu"], "likeStatus").and_then(|s| s.as_str()).map(|s| match s {
                "LIKE" => "like",
                "DISLIKE" => "dislike",
                _ => "none",
            }),
        }));
    }
    let id = b["browseId"].as_str()?;
    let mut sub = vec![];
    if !by.artist.is_empty() {
        sub.push(by.artist.clone());
    }
    sub.extend(by.info.iter().cloned());
    Some(json!({
        "kind": kind_of(b),
        "type": by.kind,
        "title": title,
        "subtitle": sub.join(" • "),
        "artist": by.artist,
        "browseId": id,
        "playlistId": play_playlist(&r["overlay"]),
        "thumb": thumb,
    }))
}

/// ATV (song audio) / OMV (official clip) / UGC ..., from any watch endpoint below `v`.
fn video_type(v: &Value) -> Option<&str> {
    find_key(v, "musicVideoType").and_then(|x| x.as_str()).map(|s| s.trim_start_matches("MUSIC_VIDEO_TYPE_"))
}

fn song_from_panel(p: &Value) -> Option<Value> {
    let byline = text_runs(&p["longBylineText"]);
    Some(json!({
        "mvt": video_type(&p["navigationEndpoint"]),
        "kind": "song",
        "title": text_runs(&p["title"]).first(),
        "artist": byline.first(),
        "artistId": artist_id(&p["longBylineText"]),
        "videoId": p["videoId"].as_str()?,
        "thumb": last_thumb(&p["thumbnail"]["thumbnails"]),
        "duration": text_runs(&p["lengthText"]).first(),
    }))
}

fn tile(t: &Value) -> Option<Value> {
    let title = text_runs(&t["title"]).first().cloned();
    let subtitle = joined(&t["subtitle"]).split_whitespace().collect::<Vec<_>>().join(" ");
    let thumb = any_thumb(&t["thumbnailRenderer"]);
    let nav = &t["navigationEndpoint"];
    if let Some(id) = nav["browseEndpoint"]["browseId"].as_str() {
        return Some(json!({
            "kind": kind_of(&nav["browseEndpoint"]),
            "title": title,
            "subtitle": subtitle,
            "browseId": id,
            "playlistId": play_playlist(&t["thumbnailOverlay"]),
            "thumb": thumb,
        }));
    }
    // Tiles that play a single song/video directly.
    let vid = nav["watchEndpoint"]["videoId"].as_str()?;
    Some(json!({"kind":"song","title":title,"artist":subtitle,"artistId":artist_id(&t["subtitle"]),"videoId":vid,"thumb":thumb,"mvt":video_type(nav)}))
}

fn walk(v: &Value, out: &mut Vec<Value>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                let got = match k.as_str() {
                    "musicResponsiveListItemRenderer" => list_item(x),
                    "playlistPanelVideoRenderer" => song_from_panel(x),
                    // Song with its other version (ATV <-> OMV): the primary, carrying the counterpart in "alt".
                    "playlistPanelVideoWrapperRenderer" => find_key(&x["primaryRenderer"], "playlistPanelVideoRenderer")
                        .and_then(song_from_panel)
                        .map(|mut s| {
                            if let Some(c) = find_key(&x["counterpart"], "playlistPanelVideoRenderer").and_then(song_from_panel) {
                                s["alt"] = c;
                            }
                            s
                        }),
                    "musicTwoRowItemRenderer" => tile(x),
                    _ => {
                        walk(x, out);
                        continue;
                    }
                };
                if let Some(g) = got {
                    out.push(g);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
        _ => {}
    }
}

pub(crate) fn logged_in(raw: &Value) -> Option<bool> {
    raw["responseContext"]["serviceTrackingParams"]
        .as_array()?
        .iter()
        .flat_map(|s| s["params"].as_array().into_iter().flatten())
        .find(|p| p["key"] == "logged_in")
        .and_then(|p| p["value"].as_str().map(|x| x == "1"))
}

/// Continuation token below `v`, in either the legacy or the current shape.
fn continuation(v: &Value) -> Option<String> {
    find_key(v, "nextContinuationData")
        .or_else(|| find_key(v, "nextRadioContinuationData"))
        .and_then(|c| c["continuation"].as_str())
        .or_else(|| find_key(v, "continuationCommand").and_then(|c| c["token"].as_str()))
        .map(String::from)
}

/// Flat list of every recognised item plus the logged_in flag.
pub fn simplify(raw: &Value) -> Value {
    let mut items = Vec::new();
    walk(&raw["contents"], &mut items);
    walk(&raw["continuationContents"], &mut items);
    json!({ "loggedIn": logged_in(raw), "items": items })
}

const SHELVES: [(&str, &str); 6] = [
    ("musicCarouselShelfRenderer", "contents"),
    ("musicShelfRenderer", "contents"),
    ("musicPlaylistShelfRenderer", "contents"),
    ("gridRenderer", "items"),
    ("musicCardShelfRenderer", "contents"),
    // Unfiltered search returns each result in its own itemSectionRenderer.
    ("itemSectionRenderer", "contents"),
];

fn shelf_title(x: &Value) -> String {
    for h in [
        &x["header"]["musicCarouselShelfBasicHeaderRenderer"]["title"],
        &x["header"]["gridHeaderRenderer"]["title"],
        &x["title"],
    ] {
        let t = joined(h);
        if !t.is_empty() {
            return t;
        }
    }
    String::new()
}

/// Search "top result" card.
fn top_card(x: &Value) -> Option<Value> {
    let nav = &x["title"]["runs"][0]["navigationEndpoint"];
    if let Some(vid) = nav["watchEndpoint"]["videoId"].as_str() {
        let by = byline(&x["subtitle"]);
        return Some(json!({"kind":"song","type":by.kind,"title":joined(&x["title"]),"artist":by.artist,"album":by.album,
            "info":by.info.first(),"duration":by.duration,"artistId":by.artist_id,"videoId":vid,"thumb":any_thumb(&x["thumbnail"]),
            "mvt":video_type(nav)}));
    }
    let id = nav["browseEndpoint"]["browseId"].as_str()?;
    let by = byline(&x["subtitle"]);
    let mut sub = vec![];
    if !by.artist.is_empty() {
        sub.push(by.artist.clone());
    }
    sub.extend(by.info.iter().cloned());
    Some(json!({
        "kind": kind_of(&nav["browseEndpoint"]), "type": by.kind, "title": joined(&x["title"]),
        "subtitle": sub.join(" • "), "browseId": id,
        "playlistId": play_playlist(&x["buttons"]), "thumb": any_thumb(&x["thumbnail"])}))
}

/// Shelves (carousels, lists, grids) of a browse/search page, in page order.
fn collect_shelves(v: &Value, out: &mut Vec<Value>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if let Some((_, field)) = SHELVES.iter().find(|(n, _)| n == k) {
                    let mut items = Vec::new();
                    let card = if k == "musicCardShelfRenderer" { top_card(x) } else { None };
                    walk(&x[*field], &mut items);
                    if let Some(c) = card {
                        // Songs under an artist's top card leave the artist out of their byline.
                        if c["kind"] == "artist" {
                            for it in items.iter_mut() {
                                if it["kind"] == "song" && it["artist"].as_str().unwrap_or("").is_empty() {
                                    it["artist"] = c["title"].clone();
                                    it["artistId"] = c["browseId"].clone();
                                }
                            }
                        }
                        items.insert(0, c);
                    }
                    let cont = continuation(&x["continuations"]).or_else(|| continuation(&x[*field]));
                    // A track list whose first page came back as only a continuation (seen on
                    // playlists with a stale session) is kept, so the client fetches that page.
                    let track_list = k == "musicPlaylistShelfRenderer" || k == "musicShelfRenderer";
                    if !items.is_empty() || (track_list && cont.is_some()) {
                        let cards = k == "musicCarouselShelfRenderer" || k == "gridRenderer";
                        out.push(json!({
                            "title": shelf_title(x),
                            "type": if cards { "cards" } else { "rows" },
                            "items": items,
                            "continuation": cont,
                            "card": k == "musicCardShelfRenderer",
                        }));
                    }
                } else {
                    collect_shelves(x, out);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_shelves(x, out)),
        _ => {}
    }
}

/// Header of an album / playlist / artist page.
fn header(raw: &Value) -> Value {
    const KEYS: [&str; 5] = [
        "musicResponsiveHeaderRenderer",
        "musicDetailHeaderRenderer",
        "musicImmersiveHeaderRenderer",
        "musicVisualHeaderRenderer",
        "musicHeaderRenderer",
    ];
    let Some(h) = KEYS.iter().find_map(|k| find_key(raw, k)) else {
        return Value::Null;
    };
    let desc = find_key(&h["description"], "description").map(joined).unwrap_or_else(|| joined(&h["description"]));
    json!({
        "title": joined(&h["title"]),
        "subtitle": joined(&h["subtitle"]),
        "second": joined(&h["secondSubtitle"]),
        "strapline": joined(&h["straplineTextOne"]),
        "artistId": artist_id(&h["straplineTextOne"]).or_else(|| artist_id(&h["subtitle"])),
        "description": desc,
        "thumb": any_thumb(&h["thumbnail"]).or_else(|| any_thumb(&h["foregroundThumbnail"])),
        "playlistId": play_playlist(&h["buttons"])
            .or_else(|| play_playlist(&h["startRadioButton"]))
            .or_else(|| play_playlist(&h["playButton"])),
        // Artist pages: "Aleatório" (shuffle playlist) and "Mix" (radio) buttons, listeners.
        "shuffleId": play_playlist(&h["playButton"]),
        "radioId": play_playlist(&h["startRadioButton"]),
        "listeners": joined(&h["monthlyListenerCount"]),
        "subs": find_key(&h["subscriptionButton"], "subscriberCountText").map(joined),
    })
}

/// Home and library pages: shelves only.
pub fn shelves(raw: &Value) -> Value {
    let mut out = Vec::new();
    collect_shelves(&raw["contents"], &mut out);
    json!({ "loggedIn": logged_in(raw), "shelves": merge_untitled(out) })
}

/// One-item itemSectionRenderer blocks (unfiltered search) come out as many untitled row shelves;
/// fold each run of them into the shelf before it so the UI shows one list.
fn merge_untitled(shelves: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for sh in shelves {
        let untitled_rows = sh["title"].as_str().unwrap_or("").is_empty() && sh["type"] == "rows";
        if let Some(prev) = out.last_mut() {
            // Never into the top-result card: its rows are that result's own songs.
            if untitled_rows && prev["type"] == "rows" && prev["card"] != true {
                if let (Some(dst), Some(src)) = (prev["items"].as_array_mut().cloned(), sh["items"].as_array()) {
                    let mut merged = dst;
                    merged.extend(src.iter().cloned());
                    prev["items"] = Value::Array(merged);
                    continue;
                }
            }
        }
        out.push(sh);
    }
    out
}

/// Album / playlist / artist page: header plus shelves. Playlist pages put the header in the
/// first column and the tracks in `secondaryContents`; both live under `contents`.
pub fn page(raw: &Value) -> Value {
    let mut out = Vec::new();
    collect_shelves(&raw["contents"], &mut out);
    let mut h = header(&raw["header"]);
    if h.is_null() {
        h = header(&raw["contents"]);
    }
    if h.is_null() {
        h = json!({ "title": "" });
    }
    if h["playlistId"].is_null() {
        // Albums: the audio playlist is also in the microformat / framework data.
        if let Some(p) = find_key(raw, "audioPlaylistId").and_then(|p| p.as_str()) {
            h["playlistId"] = json!(p);
        }
    }
    json!({ "loggedIn": logged_in(raw), "header": h, "shelves": out })
}

/// Continuation page of a list (playlist tracks, search results, library grids).
pub fn more(raw: &Value) -> Value {
    let mut items = Vec::new();
    let mut tok = None;
    for root in [&raw["continuationContents"], &raw["onResponseReceivedActions"], &raw["onResponseReceivedCommands"]] {
        if root.is_null() {
            continue;
        }
        walk(root, &mut items);
        if tok.is_none() {
            tok = continuation(root);
        }
    }
    json!({ "items": items, "continuation": tok })
}

/// Search suggestions (plain text).
pub fn suggestions(raw: &Value) -> Value {
    fn go(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                if let Some(s) = m.get("searchSuggestionRenderer") {
                    let t = joined(&s["suggestion"]);
                    if !t.is_empty() {
                        out.push(t);
                    }
                    return;
                }
                m.values().for_each(|x| go(x, out));
            }
            Value::Array(a) => a.iter().for_each(|x| go(x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    go(raw, &mut out);
    out.truncate(8);
    json!(out)
}

/// `next` response: the queue, its continuation, the lyrics browse id and the like status.
pub fn next_info(raw: &Value) -> Value {
    let mut queue = Vec::new();
    let mut cont = None;
    let panel = find_key(&raw["continuationContents"], "playlistPanelContinuation")
        .or_else(|| find_key(raw, "playlistPanelRenderer"));
    if let Some(panel) = panel {
        walk(&panel["contents"], &mut queue);
        cont = continuation(&panel["continuations"]);
    }
    let mut lyrics = None;
    if let Some(tabs) = find_key(raw, "tabs").and_then(|t| t.as_array()) {
        for t in tabs {
            if let Some(id) = t["tabRenderer"]["endpoint"]["browseEndpoint"]["browseId"].as_str() {
                if id.starts_with("MPLYt") {
                    lyrics = Some(id.to_string());
                }
            }
        }
    }
    // like state of the playing track, from the player overlay (other like buttons belong to queue items).
    // Current format: videoActionBar > ... > likeButtonViewModel > likeStatusEntity.likeStatus;
    // older one: actions[] > likeButtonRenderer.likeStatus.
    let overlay = &raw["playerOverlays"]["playerOverlayRenderer"];
    let status = find_key(&overlay["videoActionBar"], "likeStatusEntity")
        .and_then(|e| e["likeStatus"].as_str())
        .or_else(|| {
            overlay["actions"].as_array()
                .and_then(|a| a.iter().find_map(|x| x.get("likeButtonRenderer")))
                .or_else(|| playing_item(raw).and_then(|it| find_key(it, "likeButtonRenderer")))
                .and_then(|l| l["likeStatus"].as_str())
        });
    let rating = status.map(|s| match s {
        "LIKE" => "like",
        "DISLIKE" => "dislike",
        _ => "none",
    });
    json!({ "queue": queue, "continuation": cont, "lyricsId": lyrics, "rating": rating })
}

/// The queue entry of the playing track: the selected playlistPanelVideoRenderer, checked against
/// currentVideoEndpoint's videoId when the answer has one. None rather than another item's.
fn playing_item(raw: &Value) -> Option<&Value> {
    fn go<'a>(v: &'a Value, out: &mut Option<&'a Value>) {
        if out.is_some() {
            return;
        }
        match v {
            Value::Object(m) => {
                if let Some(p) = m.get("playlistPanelVideoRenderer") {
                    if p["selected"].as_bool() == Some(true) {
                        *out = Some(p);
                        return;
                    }
                }
                m.values().for_each(|x| go(x, out));
            }
            Value::Array(a) => a.iter().for_each(|x| go(x, out)),
            _ => {}
        }
    }
    let mut out = None;
    go(raw, &mut out);
    let it = out?;
    match raw["currentVideoEndpoint"]["watchEndpoint"]["videoId"].as_str() {
        Some(id) if it["videoId"].as_str() != Some(id) => None,
        _ => Some(it),
    }
}

/// Plain lyrics text + source line exactly as returned by the API.
pub fn lyrics(raw: &Value) -> Value {
    let Some(shelf) = find_key(raw, "musicDescriptionShelfRenderer") else {
        return Value::Null;
    };
    let text = joined(&shelf["description"]);
    if text.trim().is_empty() {
        return Value::Null;
    }
    json!({ "text": text, "source": joined(&shelf["footer"]) })
}

/// Shelves of a page or of a section-list continuation page, plus the token for the next sections.
pub fn sections(raw: &Value) -> (Vec<Value>, Option<String>) {
    let mut out = Vec::new();
    collect_shelves(&raw["contents"], &mut out);
    collect_shelves(&raw["continuationContents"], &mut out);
    let list = find_key(&raw["contents"], "sectionListRenderer").or_else(|| find_key(&raw["continuationContents"], "sectionListContinuation"));
    let tok = list.and_then(|l| continuation(&l["continuations"]));
    (merge_untitled(out), tok)
}

/// Lyrics from the mobile client's browse(MPLYt...): synced lines when YouTube Music has cue
/// ranges, else the plain lines. {synced, lines:[{t, ms}], source} or Null.
pub fn timed_lyrics(raw: &Value) -> Value {
    let Some(data) = find_key(raw, "timedLyricsData").and_then(|d| d.as_array()) else {
        return Value::Null;
    };
    let src = find_key(raw, "lyricsData").and_then(|d| d["sourceMessage"].as_str()).unwrap_or("").to_string();
    let mut synced = true;
    let lines: Vec<Value> = data
        .iter()
        .map(|l| {
            let ms = l["cueRange"]["startTimeMilliseconds"].as_str().and_then(|x| x.parse::<u64>().ok());
            if ms.is_none() {
                synced = false;
            }
            json!({ "t": l["lyricLine"].as_str().unwrap_or(""), "ms": ms })
        })
        .collect();
    if lines.iter().all(|l| l["t"].as_str().unwrap_or("").trim().is_empty()) {
        return Value::Null;
    }
    // Unsynced text can come as one block with line breaks: one entry per line.
    let synced = synced && !lines.is_empty();
    let lines: Vec<Value> = if synced {
        lines
    } else {
        lines.iter().flat_map(|l| l["t"].as_str().unwrap_or("").split('\n').map(|t| json!({ "t": t, "ms": null })).collect::<Vec<_>>()).collect()
    };
    json!({ "synced": synced, "lines": lines, "source": src })
}

/// Lyrics browse id from a `next` response (the "Letra" tab).
/// "Made with AI" disclosure of one video. YouTube Music's own (WEB_REMIX) search / next / browse
/// carry no marker; the label it shows on the player page comes from the description's "How this
/// was made" section, which only the YouTube (WEB) `next` answer has:
/// engagementPanels[].engagementPanelSectionListRenderer.content.structuredDescriptionContentRenderer
/// .items[].howThisWasMadeSectionViewModel (bodyHeader "Made with AI", support answer 15447836).
pub fn ai_made(raw: &Value) -> bool {
    find_key(&raw["engagementPanels"], "howThisWasMadeSectionViewModel").is_some()
}

pub fn lyrics_id(raw: &Value) -> Option<String> {
    next_info(raw)["lyricsId"].as_str().map(String::from)
}

#[cfg(test)]
mod ai_tests {
    use super::*;

    #[test]
    fn ai_disclosure_from_real_web_next() {
        let ai: Value = serde_json::from_str(include_str!("fixtures/web_next_ai.json")).unwrap();
        let human: Value = serde_json::from_str(include_str!("fixtures/web_next_human.json")).unwrap();
        assert!(ai_made(&ai));
        assert!(!ai_made(&human));
        assert!(!ai_made(&Value::Null));
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;

    fn panel_item(id: &str, selected: bool, like: &str) -> Value {
        json!({ "playlistPanelVideoRenderer": { "videoId": id, "selected": selected,
            "menu": { "menuRenderer": { "topLevelButtons": [{ "likeButtonRenderer": { "likeStatus": like } }] } } } })
    }

    #[test]
    fn like_state_ignores_queue_items() {
        let next = |items: Vec<Value>, cur: &str| json!({
            "currentVideoEndpoint": { "watchEndpoint": { "videoId": cur } },
            "contents": { "playlistPanelRenderer": { "contents": items } }
        });
        // a liked queue item before the playing one must not leak into the rating
        let raw = next(vec![panel_item("q1", false, "LIKE"), panel_item("now", true, "DISLIKE")], "now");
        assert_eq!(next_info(&raw)["rating"], "dislike");
        // playing item has no like button: unknown, not the queue item's
        let raw = next(vec![panel_item("q1", false, "LIKE"),
            json!({ "playlistPanelVideoRenderer": { "videoId": "now", "selected": true } })], "now");
        assert!(next_info(&raw)["rating"].is_null());
        // selected item that is not the current video is not trusted
        let raw = next(vec![panel_item("q1", true, "LIKE")], "now");
        assert!(next_info(&raw)["rating"].is_null());
        // overlay still wins
        let mut raw = next(vec![panel_item("now", true, "DISLIKE")], "now");
        raw["playerOverlays"] = json!({ "playerOverlayRenderer": { "actions": [{ "likeButtonRenderer": { "likeStatus": "LIKE" } }] } });
        assert_eq!(next_info(&raw)["rating"], "like");
    }

    #[test]
    fn playlist_shelf_with_only_a_continuation_is_kept() {
        let raw = json!({
            "header": { "musicResponsiveHeaderRenderer": { "title": { "runs": [{ "text": "Mix" }] } } },
            "contents": { "musicPlaylistShelfRenderer": { "contents": [
                { "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": "TOK" } } } }
            ] } }
        });
        let p = page(&raw);
        let sh = &p["shelves"][0];
        assert_eq!(sh["type"], "rows");
        assert_eq!(sh["items"].as_array().unwrap().len(), 0);
        assert_eq!(sh["continuation"], "TOK");
        // a carousel with nothing but a token is still dropped
        let raw = json!({ "contents": { "musicCarouselShelfRenderer": { "contents": [
            { "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": "T" } } } }
        ] } } });
        assert!(page(&raw)["shelves"].as_array().unwrap().is_empty());
    }
}
