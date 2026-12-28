# YTune service protocol

Front-end neutral: plain JSON, no UI-toolkit types. Any front end (TUI, desktop, mobile, Termux)
talks to the background service with it. Current version: `PROTO_VERSION = 4` (`src/proto.rs`).

There is **one service and one session**: `queue_session::QueueSession`, hosted the same way by
every binary through `ytune_service::serve` (`ytune on` / `ytune service` of the TUI,
`ytune-lite service` of the desktop app). Whichever binary started it, every front end uses it, so
there is only ever one hidden player. A binary never starts a second service while one answers on
the endpoint (the second one exits with `AlreadyRunning`).

## Compatibility

A client accepts any service whose `hello.proto` is at or above its minimum (`client::MIN_PROTO`,
2 today) **and** that lists the caps it needs (`client::check_hello`); there is no exact-version
match: newer versions only add commands, fields and caps.

| front end | needs |
|---|---|
| desktop (client mode) | `player` (`queue` decides whether it mirrors the queue) |
| TUI (client mode), quick commands | `queue`, `lists`, `local` |

`client::ensure_service(ep, spawn, caps)` links up: it starts the service when none answers, and a
service too old for the front end (a leftover of a previous release without those caps) is asked to
`shutdown` and started again, so there is never a second service next to it.

Caps (hello `caps`): `badge`, `config`, `hibernate`, `scrobble`, `player`, `queue`, `lists`, `together`, `together_v2`, `together_v3`, `together_v4`, `together_v5` (room likes and who-added stamps, pick `how: next`, AI scan; front ends require it so an older service is replaced), `save_queue` (`save_queue_options` / `save_queue`; front ends require it too), `local` (songs from the user's own files; the TUI requires it).

Version history: 2 = `badge` command, service-side covers; 3 = `config` command, hibernation, `caps`;
4 = one session for every binary (queue host + player link + lists built by the service, cap `lists`).

## Transport

Newline-delimited JSON over a byte stream. One message per line, never a raw newline inside.

- Local (default, `ipc::Local`): a named pipe `\\.\pipe\ytune-<user>` on Windows, a unix socket
  `$XDG_RUNTIME_DIR/ytune.sock` (else the data folder) elsewhere. `YTUNE_IPC` overrides the
  endpoint. One endpoint name for every binary.
- Other transports (TCP/WebSocket for mobile or Termux) implement `ipc::Transport`
  (`bind`, `connect`, `cleanup`) over any `ipc::Conn`; the server and protocol stay the same.

A connection is used one direction at a time: request then response, or events only after
`subscribe`. Use one connection for commands and another for events.

## Messages

    request    {"id": 1, "cmd": "next", "args": {...}}
    response   {"id": 1, "ok": true, "data": ...}  |  {"id": 1, "ok": false, "error": "..."}
    subscribe  {"id": 1, "cmd": "subscribe", "args": {"pid": 1234, "client": "tui"}}  ->  {"id": 1, "ok": true, "data": <hello>}, then events
    event      {"ev": "<name>", "data": ...}

`hello`: `{"app": "ytune", "proto": 4, "caps": [...], "version": "<host binary version>", "pid": 1234}`

Subscribe args are optional: `pid` (the client's process id, sent by `ipc::Client::subscribe`) and
`client` (a free label). The built-in `clients` command lists them.

## Events

On subscribe the service sends `state` (all four parts), then only what changed:

- `state`: `{"now", "time", "queue", "session"}`
- `now`: `want` (video id playing), `idx` (its queue index), `title`, `artist`, `cover` (thumbnail
  URL), `rating` (`like` / `dislike` / `none`), `ai` (YouTube labels the playing track "made with AI"; asked with one anonymous YouTube WEB `next`, the `howThisWasMadeSectionViewModel` of its description), `ai_ids` (video ids known to carry that label, for row badges), `ad`, `can_skip`, `ad_cd` [countdown, left],
  `ad_pos` [seconds in, length], `volume` (see Volume below),
  `muted`
- `time`: `t`, `dur`, `playing` (at most every 250 ms, at once on play state changes and jumps)
- `queue`: `items` (InnerTube item objects), `idx`, `shuffle`, `repeat` (0 off, 1 all, 2 one), `gen`
  (bumped on every new list, not on edits). Sent whole when any of these changed, `idx` included
  (front ends read the playing index from it). The service keeps the last one it built and builds
  it again only when the queue changed (`ytune_core::queue::Queue::rev`, plus `idx`), so an
  unchanged queue costs nothing per loop however long it is.
- `session`: `player` (`off` | `starting` | `ready` | `hibernating`; the player starts on demand, a
  front end may treat `off` and `hibernating` as `ready`), `reason`, `host: "queue"`, `ended` (the
  queue ran out and no radio could follow), `idle_minutes`, `login_open`, `logged` (signed in: what the
  player read, else the service's memory of the last sign-in kept in `account.json` in the data
  folder; null only when neither is known), `logged_live` (what the player read; null while it has
  not read the cookies, e.g. off or hibernating: `logged` is then remembered and `get_cookies` may
  still answer empty), `account` (signed-in name, also remembered), `scrobble` (`{lb, pending}`: ListenBrainz status),
  `restored` (this run resumed a hand-over, see "Hand-over"), `together` (see "Listen together")
- `toast`: `{"text": "..."}` (already translated, in the service's `language`)
- `player`: `{ev, p}`, a raw bridge event (see "Player link")
- `config`: every setting (as the `config` answer), sent when the music folders (`local_dirs`)
  change; the front-end link also turns its own `config` answers into this event
- `scrobble`: the integrations payloads (`{k: "lb_ok", name}`, `{k: "failed", svc, code}`,
  `{k: "disconnected"}`, `{k: "status", lb, pending}`); a status is sent after every change and
  when a front end subscribes

- `cookies_changed`: `{gen, logged}`, sent when a cookie read on the service's player left a jar
  unlike the last one (fingerprint of names and values; the values are never sent or logged here):
  the page finished loading after a blank start, a refresh, a sign-in or sign-out, Google rotated
  a session cookie. `gen` counts those changes (also in the `get_cookies` answer); a front end
  that browses with the service's cookies asks `get_cookies` again when it differs from the copy
  it holds. The same jar read again sends nothing. Older front ends ignore it (unknown event)

- `ping`: `{}`, written when the service checks the subscription is still open (e.g. before it
  answers `clients`); front ends ignore it, as any unknown event

- `restarting`: `{handover}`, sent just before the stream ends when the service stops to be
  replaced (`restart`, `shutdown {save: true}`): front ends wait for the next service instead of
  recovering on their own

The stream simply ends when the service stops.

## Commands

Most commands answer with the `state` snapshot. Errors come back as `ok: false`.

| cmd | args |
|---|---|
| `hello` | answers the hello |
| `status` | snapshot |
| `queue` | answers the `queue` part |
| `clients` | built into the loop: `{count, clients: [{pid, client}]}`, the current subscribers (each one is probed with a `ping` first, so a front end that just closed its connection is not listed) |
| `get_cookies` | `{cookies, ytcfg: {clientVersion, visitorData, hl, gl}, gen, refreshing?}` for a front end's own InnerTube browsing (never logged; the first ask starts the player to read them, a `session.logged` change or a `cookies_changed` event tells when to ask again). When the player is hibernated and the copy is older than 5 minutes, a blank player starts only to read them again (and closes after the read if nothing plays): the answer is the old copy with `refreshing: true`, and `cookies_changed` follows when the fresh jar differs |
| `next` | next track; at the end with repeat off a fresh radio from the last track |
| `back` | previous track (repeat all wraps) |
| `prev` | back to the start when past 3 s, else the previous track |
| `toggle`, `play`, `pause`, `stop` | `play` / `toggle` also wake a hibernating player on the same track and position |
| `seek` | `t` (seconds) or `rel` (+/- seconds) |
| `vol` | `v` (0-100) or `rel` |
| `mute` | `on` (bool, optional: toggles) |
| `shuffle` | `on` (optional: toggles): everything after the playing track is shuffled; off restores the order |
| `repeat` | `r` (0 off, 1 all, 2 one; optional: cycles) |
| `play_tracks` | `tracks` (items), `i` (start), `shuffled` (optional: shuffle the whole list and start at its top) |
| `queue_set` | `tracks`, `idx` (hint), `shuffle`, `new`: the front end edited the list it built (more tracks, reorder, shuffle); the playing track keeps playing, its index follows its id |
| `play_index` | `i` |
| `queue_add`, `queue_next` | `x` (item with `videoId`): at the end / after the playing track (an empty queue plays it) |
| `queue_remove` | `i` (never the playing track) |
| `queue_move` | `from`, `to` |
| `queue_clear` | |
| `radio` | `song` (item with `videoId`): plays it now, its radio fills the queue (cap `lists`) |
| `play_list` | `x` (item with `playlistId` or `browseId`): its tracks replace the queue (cap `lists`) |
| `play_query` | `q`: the first song a search finds, with its radio (cap `lists`) |
| `like`, `unlike`, `dislike` | the playing track, signed in only (else a toast); dislike also skips it and keeps it out of later lists |
| `rate` | `action` (`like` / `dislike` / `removelike`) |
| `rating` | `r` (`like` / `dislike` / `none`): a front end rated the track itself (for the presence badge) |
| `skip_ad` | presses YouTube's own Skip only when YouTube offers it (else a toast); ads are never skipped by policy |
| `login` | opens the Google sign-in window next to the service's player (the one web view on the profile; a front end never opens its own while the service owns it). Player events `tui-login` `{state: open / closed / error}`; on close the service reads the cookies and reloads the playing track |
| `logout` | deletes the profile's cookies on the service's player and reloads the playing track |
| `reload` | reloads the playing track on the page (same position) |
| `badge` | `url`, `hue`: the badge colour a front end picked from the cover it shows (used while that cover plays) |
| `scrobble` | ListenBrainz operation: `{op:"lb_connect", token}` or `{op:"lb_disconnect"}` (`integrations::ScrobbleOp::from_remote`) |
| `save_queue_options` | answered when YouTube answers (cap `save_queue`): `{signed_in, songs: [{videoId, title, artist, thumb}], playlists: [{id, title, count_text, thumb}]}`. `songs` = what `save_queue` saves: the queue up to and including the playing track, in order, each video once. Signed out (or nothing played yet): answered at once with `playlists: []` and no request. Liked music (`LM`) and Watch Later (`WL`) are never listed. See "Save the queue" |
| `save_queue` | `playlist_id` + `title` (for the answer) **or** `new: {title, privacy: PRIVATE (default) / UNLISTED / PUBLIC}`; `add_duplicates` (bool, default false). Answered when done: `{status: saved / all_present / created, playlist_id, title, added, skipped}`. Errors: `signed_out`, `nothing to save`, `playlist_id or new required`, `empty title`, or YouTube's |
| `config` | see below |
| `reload_config` | accepted and ignored (older TUI clients; settings now come with `config`) |
| `player` | the player link, see below |
| `shutdown` | stops the service; `{save: true}` (updaters, installers, replacing an older service) hands the playback over first, as `restart` |
| `restart` | writes the hand-over and stops; the caller (or a waiting front end) starts the next service, which resumes it |

### `config`

Any of `discord` (bool), `discord_bar` (`full` / `elapsed` / `none`), `badge` ([style 0-1, colour:
0 follows the cover, else hue + 1]), `badge_hue` (the hue the UI picked from the cover), `scrobble`
(bool), `auto_skip_ads` (bool: press YouTube's Skip once offered, never anything else),
`idle_minutes` (0..1440, 0 = never hibernate), `media_controls` (bool), `prefer_video` (bool: lists
built by the service prefer the clip over the song version), `language` (code of the service's own
texts; empty = the system's), `together_relay` (http(s) base URL of the listen-together relay), `room_likes` (bool, default true: share which of a room's songs this account liked, v5), `skip_ai` (bool, default false: when the queue or radio moves on by itself onto a track YouTube labels "made with AI", it is skipped; at most 30 in a row; a picked track always plays), `ai_scan` (bool, default false, alpha: checks each track for the "made with AI" label; off = no such requests, `ai` false, `ai_ids` empty, nothing skipped; turning it off forgets the ids found), `local_dirs` (list of text, default empty: the front end's music folders, "~/" is the home folder; the only folders local songs are played from, see Local songs; blank entries and repeats are dropped, at most 64), `local_dir` (text: one folder, for older front ends; it replaces the list with that folder, or empties it when blank; `local_dirs` wins when both come), `local_dirs_add` / `local_dirs_remove` (text: one folder into or out of the list; front ends edit the shared list with these, so two of them never undo each other), `local_dirs_seed` (list of text: a front end's own older list, e.g. tui.toml's; taken only while `local_dirs_set` is false and the list is not empty), `local_share` (bool, default true: tagged local songs go to Discord, ListenBrainz and the bot history), `local_art` (bool, default true: online covers for local songs, see Local songs). `config` answers with `local_dirs` and `local_dirs_set` (true once any of the folder keys set the list; saved with it). Absent keys stay; no args only reads; a bad value changes nothing.
Answers every setting. Persisted in `service.json` in the data folder (shared by every binary).
Front ends push theirs when they link up and when the user changes one (desktop: from
settings.json; TUI: from tui.toml); with two front ends open the last change wins.

Volume, shuffle and repeat are remembered between runs in `service_state.json`.

## Lists (cap `lists`)

The service builds lists itself with ytune-core's InnerTube client, on worker threads: `radio`,
`play_list`, `play_query`. A newer list request wins over an older one still on its way. A radio
loads more tracks as the queue nears its end (the continuation of the radio it built; a list handed
over with `queue_set` `new` is the front end's own business). When the queue runs out with repeat
off (or `next` at the end), a fresh radio starts from the last track; only when that is impossible
does `session.ended` turn true. Lists are prepared like the front ends do (`ytune_core::queue::prep`:
preferred song / clip version, disliked tracks out, duplicates out).

A front end may still build lists itself and hand them over (`play_tracks`, `queue_set`): the
desktop does, so its pages and queue editing stay its own.

## Player link (cap `player`)

For a front end that reads the raw bridge events (ad countdown, page state, cookies) and runs page
scripts (likes, lyrics clock), as the desktop does through `remote::RemotePlayer`:

| `player` `op` | args |
|---|---|
| `load` | `id` (may carry `&t=Ns`): a raw load (e.g. a login check); the queue keeps choosing tracks |
| `cmd` | `c`: bridge command, e.g. `{op:'pauseVideo'}` |
| `eval` | `js` |
| `reload` | `id` |
| `set_ad` | `on` |
| `skip_ad` | YouTube's own Skip, only when offered |
| `cookies` | answered by a `tui-cookies` player event |
| `delete_cookies` | |
| `close` | ignored: the player is shared; it is freed by hibernation or `shutdown` |

Event `player`: `{ev, p}`, the bridge event exactly as `player_bridge.js` reports it (`yt-time`,
`yt-state`, `yt-ad`, `yt-ready`, `yt-cfg`, `tui-skip`, `tui-cookies`, `tui-login`...). A crashed
browser process is rebuilt by the service on the same track.

A mirroring front end does no auto-advance of its own: it shows the track the `now` event names
(`want`, `idx`) and replaces its list when the `queue` event's ids differ from its own.

## Resource policy

While nothing plays (paused, stopped or nothing loaded) the service frees what it can
(`src/policy.rs`):

- after 60 s it clears the Discord presence; it comes back when playback resumes;
- after `idle_minutes` (default 10, 0 = never) it hibernates: the hidden web player is dropped
  (its memory freed) and only the IPC process stays. `session.player` becomes `hibernating`.
  Every command keeps working; the next play / resume recreates the player and restores the track
  and position.

With no front end subscribed the service picks the Discord badge colour itself from a small copy of
the playing cover; with one, the front end sends it (`badge` / `config` `badge_hue`).

## Front end lifecycle (client mode)

- Start: `client::ensure_service` (see Compatibility); local mode (desktop setting
  "player_service": false, `YTUNE_PLAYER=local`, TUI `--standalone`) plays in-process instead.
- Quit: the desktop asks `clients`; when no subscriber of another process is left it sends
  `shutdown`, else it only closes (another client, e.g. the TUI, keeps the music). A desktop
  setting keeps the service playing after quitting ("Continuar tocando ao sair", off by default).
  The TUI leaves the service playing (`ytune off` stops it). Shared helpers: `policy::quit_action`,
  `client::quit_service`, `client::other_clients`.
- Reconnect: when the event stream ends the front end links up again on its own as soon as a
  service answers (`client::subscribe_auto`: polls every 500 ms; the desktop's `await_service`),
  with no command or track change needed. After a `restarting` notice it waits about 2.5 s for the
  next service before starting one itself (which then resumes the hand-over); with no notice, about
  3 s. Several front ends may start one at once: only one process binds the endpoint, the others
  exit (`AlreadyRunning`) and everyone links up with the winner.
- Service died (it came back empty, no hand-over): the front end hands back its mirrored queue and
  position with the commands of `client::resume_plan` (`queue_set`, `play_index`, `seek`), only
  when the service's first `queue` is empty (one that resumed a hand-over already has it).
- Service unusable (cannot be reached or started): a front end that can embed the player plays
  in-process and runs its own integrations (Discord, scrobbling, media controls) meanwhile. It
  keeps probing with `hello` (never starting a service itself) and, once one answers with cap
  `player`, stops its integrations first and hands back at the next track (or at once when idle),
  so presence and scrobbles never come from both. A service that resumed a hand-over and plays
  (`session.restored`, `time.playing`) is taken back at once, the in-process player paused first,
  so two players never play together.

## Volume

One unit on the wire: an integer percent 0-100, exactly what a front end's slider shows (`vol {v}`,
`now.volume`, `handover.json`'s `volume`, `service_state.json`). It is perceptual: the service
alone converts it for the YouTube page, which gets `round((v/100)^2 * 100)` (linear 0-100); a
volume the page reports back is converted the other way. Front ends never send `setVolume` to the
page in client mode; they send `vol` and show `now.volume` as it comes (a 0..1 slider divides by
100). A fresh page's own startup default is ignored until it has taken the volume the service set,
so a hand-over or a restart keeps the exact percent.

## Hand-over

A service stopped to be replaced (`restart`, or `shutdown {save: true}` from an updater, the TUI's
`--install` / `ytune off --save`, or `client::ensure_service` replacing an older service) writes its
playback state to `handover.json` in the data folder: `{v: 1, at (unix seconds), items, idx, want,
t, dur, playing, volume, shuffle, repeat, cont, unshuffled, rating}`. The next service that binds
the endpoint reads it once (and deletes it), only if it is at most 2 minutes old, and resumes: the
same queue and track at the same second, playing if it played; paused, it stays on that track and
position with no player until `play` (`session.player` = `hibernating`). A fake-player service
(tests) uses its own file per endpoint. Then `session.restored` is true.

## Updates

Before an installer replaces the binaries, a front end calls `shutdown {save: true}` and waits
until the endpoint is gone (`client::stop_for_update`): the service may run from the very
executable being replaced. The state goes to the hand-over file; the relaunched front end starts a
service, which resumes it. On Linux a package upgrade (`.deb`) replaces the file under a running
service: an idle service (player off or hibernating, nothing playing) notices within a minute that
its binary was replaced and stops the same way (clients see `restarting`, then start the new
version); while it plays it keeps the old binary until it goes idle or is stopped.

## Listen together (cap `together`)

The service is a client of the listen-together relay (`relay/PROTOCOL.md`; a Cloudflare Worker that
only relays small JSON messages). Everyone plays the track on their own hidden official player and
account, so history and Recap count for each person and ads behave as for any listener. The relay
base URL is the `config` key `together_relay` (default `https://ytune-relay.foque222.workers.dev`).
The link runs on a worker thread (`src/together.rs`: WebSocket over rustls, heartbeat, reconnect
with backoff 1 s, 2 s, 4 s ... 30 s); the follow math is front-end neutral in `ytune_core::together`.

Commands (all answer the snapshot, like the other commands):

| cmd | args | who |
|---|---|---|
| `together_create` | `name?` | becomes host: asks the relay for a room code (`POST /room`) and joins it as host |
| `together_join` | `code` (6 chars, case ignored), `name?` | becomes guest of that room |
| `together_leave` | | leaves (a host leaving ends the room for everyone) |
| `together_send` | `vid` (11 chars), `title?, artist?, thumb?, dur?` | anyone in a room (v2, see below); `together_suggest` is its v1 name |
| `together_settings` | `mode?` (`host`\|`requests`), `accept_sends?`, `auto_play?` | host (v2): missing fields keep their value |
| `together_queue_op` | `op` (`remove`\|`move`\|`clear`), `id`, `to?` (new index for `move`) | host (v2): edits the shared room queue |
| `together_accept` | `id` (or `vid`) | host: plays that suggestion next (`queue_next`) and drops it from the list |
| `together_dismiss` | `id` (or `vid`) | host: drops a suggestion |
| `together_dj` | `id` (member id), `on` (default true) | host (v3): grants / revokes the temporary DJ role |
| `together_host_pick` | `x` (a song, or a playlist / album item), `how` (`now`\|`next`\|`queue`), `cmd?` + `args?` (for `now`: the refused `play_tracks` / `play_list` / `radio` to replay) | host or DJ: what was clicked while in a room, see below |
| `together_jump` | `vid` (11 chars), `id?` (a room queue entry) | host, or a DJ through a v4 relay (v4): play that listed track now, see below |

`session.together`: `{role: "none" | "host" | "guest", code, me (this member's id), members: [{id, name, host}],
connected, last_error (translated, e.g. the reconnect countdown), settings: {mode, accept_sends, auto_play},
room_queue: [entry], suggestions: [entry], can_send, status, my_role, can_control, host_upcoming, host_cur, host_at}` (v4
`host_cur`: the index of the host's playing track in `host_upcoming` or null, `host_at`: the host
queue index of `host_upcoming[0]`; the
last three v3: `my_role` `"none" | "host" | "dj" | "guest"`, `can_control` true for the host and a
connected DJ, `host_upcoming` see below; `members` entries carry `dj: true` for a DJ, and with a v5 relay `likes: [vid]` and `photo` as the relay sent them). An `entry` is `{id, vid, title?, artist?,
thumb?, dur?, from, by}` (`from`: the sender's name, `by`: its member id, compare with `me`).
`can_send` is what a front end uses to show a "send to the room" action on songs: connected, and
the host, or the room accepts sends. `status` is empty while in a room; after one ends it says why (translated: the host
ended it, room not found, full, ...) until the next room. A room ending also sends a `toast`.

Host: sends `state` (`vid, pos, playing, title, artist, thumb?, dur?`) on real changes only: track
change, play/pause (an ad counts as paused), a jump of more than 2.5 s from where the clock says it
should be, and once on every (re)connection. Never on the clock alone. Heartbeat: exactly
`{"t":"ping"}` every `hello.heartbeat` seconds.

Guest: on joining its own queue is set aside (restored on leave or when the room ends: same queue,
track and position, playing if it was). It sends one `sync` after each connection to measure the
clock offset, then follows the host: loads `vid` when it changes, mirrors play/pause, seeks when
more than 2 s off the host's estimated position (`pos + (relay_now - rt) / 1000` while playing).
Ads are never skipped automatically for a guest (even with `auto_skip_ads`): it catches up when the
ad ends. While following, playback and queue commands (`next`, `seek`, `play_tracks`, `pause`,
`queue_*`, ...) answer an error; volume and mute stay the guest's own. A track ending on the guest
waits for the host's next one.

### Room settings and the room queue (cap `together_v2`)

The host sets the room rules with `together_settings`; the relay shares them with everyone
(`settings`). Defaults `{mode: "host", accept_sends: true, auto_play: false}` are v1 behavior.

- `host` mode: the host plays their own queue/playlist. A guest's `together_send` becomes a
  suggestion, listed for everyone in `suggestions` with its sender; the host accepts (played next)
  or dismisses. With `auto_play` the song goes straight to the end of the host's queue instead.
  The host's own `together_send` adds to its own queue.
- `requests` mode: the room plays only sent songs. Every send (guests and host) enters the shared
  `room_queue` in arrival order. The host's player plays the room queue: when the current track
  ends (or nothing plays: nothing loaded, or the room queue had run out), it takes the head
  (relay `queue_op pop`) and plays it; guests follow as usual. `next` by hand on the host takes
  the next room song (error when the room queue is empty). Switching to `requests` lets the
  host's current track finish first.
- `accept_sends: false`: guests cannot send (`can_send` false; `together_send` answers a translated
  error); the host still can.
- Only the host edits the room queue (`together_queue_op`) and the settings; guests get an error.
- A send the relay refuses (sends off, queue full, too many pending for one member) comes back as
  a translated `toast`.
- The lists live on the relay with the host's connection: when the host reconnects, the room
  starts with empty lists and the host restates its settings.

Front ends: both have an "Ouvir junto" screen in the main navigation (code, status, members, the
room rules, the room queue or the suggestions with each sender; the host's controls) and a "send to
the room" action on songs while `can_send` (desktop: a button on track rows; TUI: `t` in lists and
`:send [id]`; `:suggest` is its v1 name). The TUI also has `:together [create|join CODE|leave]`.
A front end may build the `together_send` arguments from a page item with
`ytune_core::together::send_args` and read the part with `ytune_core::together::RoomView`. Both only send the
commands above and draw `session.together`; the shared player link (`remote.rs`) turns a refused
`together_*` command into a `toast` so a front end can show why.

### Host's upcoming list, DJ and the host's pick (cap `together_v3`)

- Upcoming: in `host` mode the host shares its next tracks (up to 20 queue items after the
  playing one, `{vid, title?, artist?, thumb?, dur?}`) with the relay `upcoming` message, only when
  the list changed and stayed the same for 1 s (and again after a reconnection). In `requests`
  mode it shares an empty list (the room queue is what comes next). A guest gets it as
  `session.together.host_upcoming`, and its `queue` part becomes the host's track followed by
  those tracks (read-only: queue commands still answer an error; its player never moves on by
  itself, it waits for the host).
- DJ: the host makes a member DJ for this session with `together_dj` (relay `role`; never saved;
  it ends when that member leaves, and rejoining does not bring it back). A DJ's `next`, `prev` /
  `back`, `play`, `pause`, `toggle` and `queue_add` / `queue_next` are not refused: they go to the
  host as relay `ctl` messages, and the host's service runs them as its own commands (the host
  stays the single source of truth; everyone follows its state). A DJ's `together_send` in `host`
  mode goes straight to the host's queue (no suggestion step); in `requests` mode it enters the
  room queue directly, even with `accept_sends` off and with no pending cap. `together_queue_op`
  (`remove`, `move`, `clear`) from a DJ is run by the host. The relay forwards `ctl` only from a
  current DJ (anyone else gets a `refused`, shown as a translated `toast`), and the host checks the
  sender against its members list too.
- Pick: while in a room, `play_tracks` and `play_list` from the host's (either mode) or a DJ's
  front end answer the error `room_pick_needed` instead of replacing what the room hears. The
  front end asks and sends `together_host_pick {x, how, cmd?, args?}`. Host: `now` replays `cmd` /
  `args` (the click's own command: a page's whole list from the clicked song, a radio, a list;
  `requests` mode plays just `x`), everyone follows; `next` puts the song (a list: up to 50 of its
  tracks, in order) right after the current track (`host` mode); `queue` adds it at the end of the
  host's queue (`host` mode) or of the room queue (`requests` mode; `next` acts as `queue` there).
  DJ: `queue` / `next` become `ctl add` (with `next: true`; a relay that predates it drops the flag
  and the song goes at the end), or a `send` in `requests` mode; `now` adds it and then asks the
  host to `jump` to it (a `ctl` cannot load a list: a list's tracks, up to 50, are added and the
  first is jumped to; a list's `next` from a DJ is added at the end). Clicks on the queue itself
  (`play_index`, `together_jump`) are never asked.

### Queue window and jump (cap `together_v4`)

- Window: with a v4 relay the host shares a window of its queue instead of only the next tracks:
  up to 10 played tracks, the playing one (`cur`) and up to 20 next ones (`at` = the host queue
  index of the first; `ytune_core::together::upcoming_window`), under 14 KB (titles trimmed, thumbs
  dropped when needed). It is sent again (debounced 1 s) whenever it changes: the host's queue
  edited (add, move, remove, radio continuation) or its current track advancing. A guest gets it as
  `host_upcoming` + `host_cur` / `host_at`, and its `queue` part becomes that window with `idx` on
  the host's track (so any front end draws it like the host's own queue). From an older host (no
  `cur`) the guest's queue is the host's track followed by the list, as in v3.
- Jump: `together_jump {vid, id?}` plays a listed track now. The host runs it itself: in `host`
  mode the first `vid` after its current track in its own queue (else anywhere); in `requests` mode
  the room queue entry `id` (else the first with `vid`), removed from the room queue. A DJ's
  `together_jump`, and a DJ's `play_index` on its mirrored queue, go to the host as relay `ctl`
  `jump` (only with a relay `hello.v >= 4`; otherwise a translated error). A plain guest gets an
  error. Front ends (v4): a guest's "up next" dims the played rows, highlights the host's track,
  scrolls to it and numbers rows like the host's queue (`RoomView::guest_rows`); a DJ's click /
  Enter on a row sends the jump (`RoomView::guest_rows_jump`), and the host or a DJ can play a room
  queue entry now (`RoomView::room_queue_jumps`).

### Likes in the room (relay v5)

With a relay `hello.v >= 5` the service sends the relay `likes {vids, photo?}`: which songs of the
room's shared lists (its window / the host's window it mirrors, and the room queue; at most 60,
`ytune_core::together::room_vids`) this account liked, and the account photo (only Google image
hosts, `valid_photo`). Whether a song is liked comes from, in order: a like / unlike made this run
(the front end's `rating` or the service's own `like` / `unlike`), the playing track's rating, the
`rating` InnerTube gave a queue item, else the first 4 pages of the account's "Liked music" (`LM`),
read on entering such a room and again every 4 minutes. It is sent again (2 s debounce) when the
lists or likes change and after a reconnect. With `room_likes` off (or signed out) it sends
`vids: []`. Front ends read `RoomView::likers(vid)` (this member included) to show who liked a row.

Front ends (v3): a guest's "up next" view shows `host_upcoming` (host mode) or `room_queue`
(requests mode) read-only (`RoomView::guest_up_next`); the host's members list has a per-member DJ
switch (`together_dj`) and DJs get a badge; a DJ's transport buttons stay enabled, its "send" action
reads "add to the room queue", and it gets the room queue's reorder / remove controls. The host
(and a DJ) is asked "play now / play next (host mode) / add to the (room) queue" before a song or
list plays
(`RoomView::asks_pick`; also on a `room_pick_needed` answer, `ytune_core::together::pick_item` finds
what it was about). The front-end link's `error` event carries the refused `cmd` and `args`.

## Local songs (cap `local`)

Songs from the user's own files play in the service too (`src/local.rs`), so every command and the
media keys work on them. An item is `{kind: "song", videoId: "local-<hash of the path>", path,
thumb: "local:<path>", title, artist, album, duration, tagged, mbid?}` (`mbid`: the MusicBrainz
recording id in the file's tags, when there is one).

- `videoId` is `local-` and the first 16 hex digits of the SHA-256 of `path` (stable across
  machines and builds; `ytune_core::item::local_id`).
- Only files inside one of the `local_dirs` a front end set with `config` play: the service resolves
  `path` (links, `..`) and each folder and refuses a song that is not a file of a known kind inside
  one of them, with the toast "Arquivo fora da pasta de músicas locais", skipping it like a broken
  file. A front end that never sends a folder key cannot play local songs on a newer service. Paths
  are never logged.
- The folder list belongs to the service (saved in `service.json`), shared by every front end: they
  read it from the `config` answer (the link forwards it as a `config` event), change it with
  `local_dirs_add` / `local_dirs_remove`, and every change is broadcast as a `config` event with the
  whole settings. The TUI also sends its tui.toml list as `local_dirs_seed` with every `config` (for
  a service that never had one) and writes the service's list back to tui.toml.
- They have their own queue. `play_tracks` with a local song at `i` keeps only the local songs of the
  list and sets the YouTube Music queue aside, paused. Meanwhile the web player is closed (it
  hibernates; `session.player` reports the local songs' player; the cookies stay with the service, `logged` does not
  change; a sign-in or a `get_cookies` that needs a read starts it, and it closes again once the
  cookies are read). That queue is back, still paused on the same track and second, when the local
  one ends or with `queue_clear`, and is loaded again on play; playing anything from YouTube Music
  also ends the local songs.
- Logs never hold a path: it goes under a `file` key, which the log writes hashed.
- `queue_add` / `queue_next` put an item into the queue of its kind.
- Errors: `radio`, `rate`, likes and saving the queue for a local song; local songs in a room.
- The path never leaves the computer. ListenBrainz, the Discord presence and the bot history get
  title, artist and album (ListenBrainz also `recording_mbid` from the tags, never an
  `origin_url`), and only when the file has a title and an artist (`tagged`,
  `ytune_core::item::listen_of`) and `local_share` is on. Files without those tags are never sent
  (the file name could tell more than the user meant). The bot history keys a local song by
  `discord_sync::local_key` ("~" and a hash of its artist and title).
- `.opus` files and `.ogg` files holding Opus play through `ytune_service::opus` (pure Rust).
- Covers (`local::cover`, used by the front ends for `local:` thumbs): the picture in the file, else
  `cover|folder|front|album.(jpg|jpeg|png|webp)` in its folder, else, with `local_art` on, MusicBrainz
  + Cover Art Archive for its tags (`ytune_core::coverart`, cached on disk under a hash of the
  tags, misses for 30 days, one MusicBrainz request a second). With `discord` and `local_art` on,
  the service looks up the playing song's online cover and shows its https address on Discord;
  otherwise Discord shows the YTune logo.
- Lyrics (`local::lyrics`, run by the front end): the lyrics tag (LRC is synced), else LRCLIB for
  the tags when the front end's "other sources" option is on; YouTube Music is never asked.

## Save the queue

YouTube Music's "Salvar" on its queue panel, as two commands (cap `save_queue`). Both are
answered later: the service runs the InnerTube requests on a worker and replies when they are back
(`server::Session::handle_deferred`); the loop keeps serving meanwhile (the client's 30 s answer
timeout applies).

1. `save_queue_options`: the songs and the account's playlists (`playlist/get_add_to_playlist`
   with the songs' ids). A front end shows both, plus "Nova playlist" (title + privacy).
2. `save_queue`:
   - existing playlist, `add_duplicates` false (the default and the normal path, the user's
     choice): the service reads the playlist's ids (`browse VL<id>` + up to 20 continuations),
     sends only the songs it does not have (`browse/edit_playlist`, `DEDUPE_OPTION_CHECK`) and,
     should YouTube still answer its duplicates dialog (a longer playlist), sends that filtered
     list again with `DEDUPE_OPTION_SKIP`. Nothing is sent when every song is there:
     `status: all_present`. `skipped` counts the songs left out.
   - `add_duplicates` true ("Adicionar mesmo assim", a secondary option): every song with
     `DEDUPE_OPTION_SKIP` (what the web's confirm button sends; it seems to add repeats).
   - `new`: `playlist/create` with the songs (`privacyStatus`), `status: created`.

A guest of a "Ouvir junto" room may save too: it saves its own mirrored list's played part into its
own account. Toasts are the front end's (`"Salvo em <playlist>"`, `"Playlist criada: <nome>"`, ...).
Requests and answers: docs/src/dev/ytmusic-api.md.
