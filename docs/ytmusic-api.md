# YouTube Music InnerTube API notes

How the Rust workspace talks to YouTube Music, which requests it sends, how it reads the answers,
and what to do when YouTube changes something. Everything here is read from the code; file paths
are relative to the repository root. When a detail is not certain it says so.

## Overview

YouTube Music's website (music.youtube.com) loads all of its data from an internal JSON API
called InnerTube (`POST https://music.youtube.com/youtubei/v1/<endpoint>`). YTune sends the same
requests the website sends, with the same client name and version and, when signed in, the same
cookies and authorization header. There is no API key and no official API involved. Playback itself
is not done through InnerTube: it runs in the real web player inside a hidden web view (see
`crates/ytune-core/assets/player_bridge.js`); InnerTube is only used for browsing, search, queues,
lyrics, likes and playlist edits.

Users:

- YTune Lite (`apps/ytune`): browses with its own `Api`, fed from its web view.
- YTune TUI (`apps/ytune-tui`): browses with its own `Api`, fed by the service (`get_cookies`).
- The service (`crates/ytune-service`): queue, Together and `save_queue_options` / `save_queue`.

Where the code lives:

| File | What |
|---|---|
| `crates/ytune-core/src/innertube/mod.rs` | `Api` (`call`, `call_q`, `call_mobile`), auth header, client version, the high level calls (`home`, `search`, `suggest`, `more`, `page`, `next`, `list_queue`, `lyrics_id`, `lyrics`, `lyrics_for`, `rate`, `account`, `ai_made`, `first_song`) |
| `crates/ytune-core/src/innertube/parse.rs` | Pure parsers: `sections`, `shelves`, `page`, `more`, `simplify`, `suggestions`, `next_info`, `lyrics`, `timed_lyrics`, `lyrics_id`, `ai_made`, `logged_in` |
| `crates/ytune-core/src/innertube/playlist.rs` | Saving to playlists: request bodies and answer parsers (`options_body` / `options`, `add_body` / `add_result`, `create_body` / `created_id`, `delete_body` / `deleted`), `add_new_only`, the `PlaylistApi` trait |
| `crates/ytune-core/src/innertube/diagx.rs` | `it-*` diagnostic events (diag builds only) |
| `crates/ytune-core/src/innertube/fixtures/` | Trimmed captured answers used by the tests |
| `crates/ytune-core/src/lrclib.rs` | LRCLIB lyrics fallback (not InnerTube) |

## Auth

### Cookies

`Api.cookies` is a `HashMap<String, String>` of Google cookies; empty means anonymous. They are
never typed in by the user: they are read from the web view that runs the player, after the user
signed in there.

- Lite: `get_cookies(wv, done)` in `apps/ytune/src/player/windows.rs` (WebView2
  `CookieManager.GetCookies("https://music.youtube.com")`) and `apps/ytune/src/player/linux.rs`;
  called from `apps/ytune/src/app/account.rs`.
- Service: owns the player web view and answers the IPC command `get_cookies` with
  `{cookies, ytcfg: {clientVersion, visitorData}}` (`crates/ytune-service/PROTOCOL.md`). The first
  ask starts the player if it is hibernating; a `session.logged` change tells a front end to ask again.
- TUI (client mode): asks `get_cookies` on connect and then every `COOKIES_REASK` (600 s), because
  Google rotates session cookies and an old copy browses signed out. When the service remembers a
  sign-in but has no cookies yet, it asks again after `COOKIES_RETRY` (3 s) instead of browsing
  signed out (`apps/ytune-tui/src/app/mod.rs`, `apps/ytune-tui/src/app/remote.rs`).

"Signed in" means the jar has `SAPISID` or `__Secure-3PAPISID` (`ytune_core::player::is_logged`).

### Headers sent by `Api::call_q`

When the jar is not empty:

- `Cookie: name=value; ...` (every cookie of the jar).
- `X-Goog-AuthUser: 0` (always the first account of the session; multi-account is not handled).
- `Authorization`, built by `auth_header`:

```
SAPISIDHASH <ts>_<sha1("<ts> <SAPISID> https://music.youtube.com")>
 SAPISID1PHASH <ts>_<sha1("<ts> <__Secure-1PAPISID> https://music.youtube.com")>   (only if present)
 SAPISID3PHASH <ts>_<sha1("<ts> <__Secure-3PAPISID> https://music.youtube.com")>
```

`ts` is Unix seconds, the hash is lowercase hex, the parts are joined by single spaces. If
`SAPISID` is missing the `__Secure-3PAPISID` value is used for the first part as well.
`X-Goog-PageId` is not sent (brand accounts / delegated sessions are not supported).

Always sent: `Origin` and `X-Origin` `https://music.youtube.com`, a desktop Edge `User-Agent`
(`UA` constant), and `X-Goog-Visitor-Id` when the visitor data is known. Query string:
`?alt=json&prettyPrint=false`.

### Client context

Every body gets `context: {client: {...}, user: {}}`:

```json
{ "clientName": "WEB_REMIX", "clientVersion": "1.2026MMDD.NN.NN", "hl": "pt-BR", "gl": "BR", "visitorData": "..." }
```

- `hl` / `gl`: from `YtCfg` when set, else `crate::i18n::hl()` and `"BR"`. Note: the page bridge
  emits `HL` / `GL` in `yt-cfg`, but neither Lite (`apps/ytune/src/app/bridge.rs`) nor the TUI
  (`apps/ytune-tui/src/effects.rs`) copies them into `YtCfg`, so in practice `gl` is always `BR`.
- `clientVersion` (`Api::client_version`) is never made up. In order:
  1. `YtCfg.client_version`, i.e. the page's `INNERTUBE_CLIENT_VERSION` from the player's `ytcfg`
     (emitted as `yt-cfg` by `player_bridge.js`, or the `ytcfg` of `get_cookies`);
  2. a probe: anonymous `GET https://music.youtube.com`, reading `"INNERTUBE_CLIENT_VERSION":"..."`
     from the HTML (`version_in_page`), at most once per `PROBE_EVERY` (600 s);
  3. the last good version saved in `<data_dir>/client_version.txt` (written only when it changes);
  4. `KNOWN_VERSION`, a hard-coded last known good value.

  Only `1.<digits>.<digits>.<digits>` is accepted (`valid_version`). The reason is in the code: a
  made-up version (for example today's date) makes YouTube answer signed-in requests (library, liked
  songs, playlists) with empty pages while anonymous ones still work.
- `visitorData`: from the page's `VISITOR_DATA`; when unknown, the first
  `responseContext.visitorData` of any answer is kept. Anonymous continuations come back empty
  without it. Sign-in / sign-out clears it (`apps/ytune/src/app/account.rs`).

### Other clients

- `call_mobile` (lyrics only): anonymous `ANDROID_MUSIC` client, `MOBILE_VERSION` (7.27.52),
  Android user agent, no cookies. It is the only client that returns lyric cue times.
- `Api::ai_made`: anonymous YouTube `WEB` client on `https://www.youtube.com/youtubei/v1/next`,
  because only that answer carries the "Made with AI" disclosure. Its `clientVersion` is
  `2.<today>.00.00`, a synthesized value (the "never made up" rule above is about `WEB_REMIX`).

### Signed out

Everything except the account and playlist calls works anonymously: home, search, pages, queues,
lyrics. `parse::logged_in` reads `responseContext.serviceTrackingParams[].params[]` key
`logged_in` ("1" or "0"), which the diag build uses to spot "auth sent but not logged in"
(`it-auth-mismatch`). `account` answers `Err` when there is no `activeAccountHeaderRenderer`;
`add_to_playlist_options` answers `Err("no playlists (signed out?)")`; the service answers
`save_queue_options` signed out with `playlists: []` and sends no request.

## Endpoints

All on `music.youtube.com/youtubei/v1/` with `WEB_REMIX` unless noted.

| Endpoint | Body | Used for | Parser |
|---|---|---|---|
| `browse` | `browseId: "FEmusic_home"` | Home (`Api::home`, follows up to `pages` section continuations) | `parse::sections` |
| `browse` | `browseId: "FEmusic_liked_playlists"`, `"VLLM"` (liked songs), `"FEmusic_liked_albums"`, `"FEmusic_library_corpus_artists"`, `"FEmusic_history"` | Library tabs (lists in `apps/ytune/src/app/mod.rs`, `apps/ytune-tui/src/model.rs`) | `parse::page` |
| `browse` | `browseId: "VL<playlistId>"`, `"MPRE..."` (album), `"UC..."` (artist) | Detail pages (`Api::page`), `playlist_video_ids`, `list_queue` | `parse::page` |
| `browse` | `continuation: <tok>` plus `&ctoken=<tok>&continuation=<tok>&type=next` in the URL | Next page of a list (`Api::more`) or of home sections | `parse::more`, `parse::sections` |
| `browse` | `browseId: "MPLYt..."` | Plain lyrics (fallback) | `parse::lyrics` |
| `browse` (ANDROID_MUSIC) | `browseId: "MPLYt..."` | Synced lyrics | `parse::timed_lyrics` |
| `search` | `query` (max 200 chars), optional `params` (songs / videos / albums / artists / playlists filter strings, as built by ytmusicapi, see `search_params`) | Search, `first_song` | `parse::shelves` |
| `search` | `continuation` (as above) | More results | `parse::more` |
| `music/get_search_suggestions` | `input` (max 120 chars) | Typing suggestions (up to 8) | `parse::suggestions` |
| `next` | `playlistId` (`RDAMVM<videoId>` for a track radio, or a playlist), optional `videoId`, `continuation`, `isAudioOnly: true`, `enablePersistentPlaylistPanel: true` | Queue, like state of the playing track, lyrics id | `parse::next_info` |
| `next` | `videoId`, `isAudioOnly: true` | Lyrics browse id (`lyrics_id`) | `parse::lyrics_id` |
| `next` (www.youtube.com, WEB) | `videoId` | "Made with AI" label | `parse::ai_made` |
| `like/like`, `like/dislike`, `like/removelike` | `target: {videoId}` | Rating (`Api::rate`); answer ignored | none |
| `account/account_menu` | `{}` | Signed-in account name, handle, photo | `Api::account_of` |
| `playlist/get_add_to_playlist` | `videoIds` (max `MAX_IDS` = 500), `excludeWatchLater: false` | Playlists the queue can be saved to | `playlist::options` |
| `browse/edit_playlist` | `playlistId`, `actions: [{addedVideoId, action: "ACTION_ADD_VIDEO", dedupeOption: DEDUPE_OPTION_CHECK or DEDUPE_OPTION_SKIP}]` | Save queue into a playlist | `playlist::add_result` |
| `playlist/create` | `title` (max 150 chars), `description: ""`, `privacyStatus` (PRIVATE / UNLISTED / PUBLIC), optional `videoIds` | Save queue as a new playlist | `playlist::created_id` |
| `playlist/delete` | `playlistId` | Delete a playlist (refuses `LM`, `WL`) | `playlist::deleted` |

Lyrics flow (`lyrics_for`): `next` gives the `MPLYt...` id from a tab of the watch panel, then the
mobile client is tried (synced), then the web client (plain text), then LRCLIB when the fallback
setting is on.

## Parsers

The parsers never index fixed paths from the root. They search for known renderer keys anywhere
below a node (`find_key`, `walk`, `collect_shelves`), so a renderer moving one level deeper usually
does not break them; a renamed renderer does.

Item shapes (`parse::walk`):

- `musicResponsiveListItemRenderer` (rows in search, playlists, library): `list_item`. Title from
  `flexColumns[0]`, byline from `flexColumns[1]` (artist, album, type word, duration; the type words
  are a localized word list `TYPE_WORDS`), duration from `fixedColumns[0]`, video id from
  `playlistItemData.videoId` or a `watchEndpoint` in the title runs or the overlay, the row's like
  state from `menu > ... likeStatus`. A row whose `navigationEndpoint.browseEndpoint` goes somewhere
  is a page item (`kind` from `browseEndpointContextSupportedConfigs` page type, `kind_of`), not a song.
- `musicTwoRowItemRenderer` (cards in carousels and grids): `tile`; `browseEndpoint` = page item,
  `watchEndpoint` = song.
- `playlistPanelVideoRenderer` (queue rows of `next`): `song_from_panel`.
- `playlistPanelVideoWrapperRenderer`: the primary song plus its other version (song audio vs
  official video) in `alt`.
- `musicVideoType` (`MUSIC_VIDEO_TYPE_ATV` / `OMV` / `UGC` ...) becomes `mvt`.

Shelf shapes (`collect_shelves`): `musicCarouselShelfRenderer`, `musicShelfRenderer`,
`musicPlaylistShelfRenderer`, `gridRenderer`, `musicCardShelfRenderer` (search top result, `top_card`),
`itemSectionRenderer` (unfiltered search puts each result in its own; `merge_untitled` joins them).
Page headers (`header`): `musicResponsiveHeaderRenderer`, `musicDetailHeaderRenderer`,
`musicImmersiveHeaderRenderer`, `musicVisualHeaderRenderer`, `musicHeaderRenderer`.

A trimmed row, for orientation only:

```json
{ "musicResponsiveListItemRenderer": {
    "flexColumns": [
      { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Title" }] } } },
      { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Artist" }, { "text": " • " }, { "text": "3:21" }] } } } ],
    "playlistItemData": { "videoId": "xxxxxxxxxxx" } } }
```

Continuations (`parse::continuation`) accept both shapes YouTube uses:
`nextContinuationData.continuation` / `nextRadioContinuationData.continuation` (legacy) and
`continuationCommand.token` (current, inside `continuationItemRenderer`). Section lists
(home) continue through `sectionListContinuation`, queues through `playlistPanelContinuation`.
The token is sent both in the body and in the URL (`ctoken`, `continuation`, `type=next`), as older
and newer web players do.

`next_info` reads the like state of the playing track from
`playerOverlays.playerOverlayRenderer.videoActionBar > ... likeStatusEntity.likeStatus` (current) or
`actions[].likeButtonRenderer.likeStatus` (older), and the lyrics id from a tab whose
`browseEndpoint.browseId` starts with `MPLYt`.

Fragile spots:

- `TYPE_WORDS` and duration detection in bylines depend on the interface language (`hl`).
- The `find_key(raw, "likeButtonRenderer")` fallback in `next_info` can pick a like button that
  belongs to a queue item rather than the playing track if the overlay shape changes.
- `logged_in` relies on `serviceTrackingParams`, which is telemetry, not a documented field.
- `account_of` uses the first `activeAccountHeaderRenderer` found anywhere.
- `playlist::deleted` treats any answer without an `error` key as success.
- The search filter `params` are opaque strings copied from ytmusicapi; if a filter starts
  returning mixed results, re-capture them.
- `KNOWN_VERSION` and `MOBILE_VERSION` are hard-coded and age.
- The continuation token is pasted into the URL without percent-encoding (it is URL-safe base64 in
  practice, not verified for every token).

## When YouTube changes something

Symptoms: a page comes back empty, a list stops at the first page, signed-in tabs are empty while
anonymous ones work, the like state or lyrics disappear.

1. Get a diagnostic log (docs/DIAG.md). Useful events: `it-req` (endpoint, status, loggedIn),
   `it-empty` (which browse id came back with no items and its top-level keys),
   `it-continuation` (page, items, has_next, stop reason), `it-auth-state` and `it-auth-mismatch`
   (auth sent but `logged_in` 0, or 401 / 403), `it-cfg-change` (client version / visitor data
   source), `it-account`, plus `tui-ytcfg` and the cookie events on the front end side.
2. Re-capture the request on the website: open music.youtube.com in a browser, open devtools,
   Network tab, filter `youtubei/v1/`, do the same action (open the tab, scroll, save, like). Copy
   the request payload and the response.
3. Strip it before it goes anywhere: delete the request headers (cookies, `Authorization`), the
   `context` block, `responseContext`, tracking params, thumbnails you do not need, and replace
   names, titles, account data, playlist ids and video ids with test values (`PLtest01xxxx`,
   `Test 01`).
4. Compare the shape with what the parser expects (renderer names and the path to the field). Fix
   the parser in `parse.rs` / `playlist.rs`, keeping the old shape working when it is cheap (see how
   `continuation` and `next_info` accept both).
5. Add or update a fixture in `crates/ytune-core/src/innertube/fixtures/`: a small JSON file with
   only the part the parser reads, loaded in a test with `include_str!("fixtures/<name>.json")`
   (examples: the `fx` helper in `playlist.rs`, `ai_disclosure_from_real_web_next` in `parse.rs`).
   Very small shapes can be written inline with `json!` instead (`page_tests` in `parse.rs`).
6. Run `cargo test -p ytune-core innertube` (and the full `cargo test --workspace` before a
   release). The client version tests are in `innertube/mod.rs`
   (`reads_the_page_version_and_rejects_made_up_ones`).

If signed-in requests suddenly come back empty, first check the client version (`it-cfg-change`,
`client_version.txt`) before touching parsers.

Existing fixtures: `get_add_to_playlist.json`, `edit_playlist_ok.json`,
`edit_playlist_duplicates.json`, `playlist_create.json`, `playlist_delete.json` (captured from
the web player on 2026-12-14 and trimmed), `web_next_ai.json`, `web_next_human.json`.

## Privacy

- Never commit cookies, `Authorization` headers, `ytcfg` secrets (`INNERTUBE_API_KEY`,
  `VISITOR_DATA`, `DELEGATED_SESSION_ID`, `ID_TOKEN`, see `YTCFG_SECRETS` in
  `crates/ytune-core/src/diag/redact.rs`), account names, handles or photos.
- Never commit a captured response as is. Fixtures hold only the fields a test needs, with
  personal data (own playlists, history, liked songs, account header) replaced by test values.
- Do not paste YouTube's own JavaScript or large verbatim answers into the repository or the docs;
  describe shapes with short trimmed snippets.
- The diag build already redacts these (docs/DIAG.md); do not add log lines that bypass it.
