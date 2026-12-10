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
| TUI (client mode), quick commands | `queue`, `lists` |

`client::ensure_service(ep, spawn, caps)` links up: it starts the service when none answers, and a
service too old for the front end (a leftover of a previous release without those caps) is asked to
`shutdown` and started again, so there is never a second service next to it.

Caps (hello `caps`): `badge`, `config`, `hibernate`, `scrobble`, `player`, `queue`, `lists`.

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
  URL), `rating` (`like` / `dislike` / `none`), `ad`, `can_skip`, `ad_cd` [countdown, left],
  `ad_pos` [seconds in, length], `volume` (0-100 as front ends show it; the page gets it squared),
  `muted`
- `time`: `t`, `dur`, `playing` (at most every 250 ms, at once on play state changes and jumps)
- `queue`: `items` (InnerTube item objects), `idx`, `shuffle`, `repeat` (0 off, 1 all, 2 one), `gen`
  (bumped on every new list, not on edits)
- `session`: `player` (`off` | `starting` | `ready` | `hibernating`; the player starts on demand, a
  front end may treat `off` and `hibernating` as `ready`), `reason`, `host: "queue"`, `ended` (the
  queue ran out and no radio could follow), `idle_minutes`, `login_open`, `logged` (signed in: what the
  player read, else the service's memory of the last sign-in kept in `account.json` in the data
  folder; null only when neither is known), `logged_live` (what the player read; null while it has
  not read the cookies, e.g. off or hibernating: `logged` is then remembered and `get_cookies` may
  still answer empty), `account` (signed-in name, also remembered), `scrobble` (`{lb, pending}`: ListenBrainz status),
  `restored` (this run resumed a hand-over, see "Hand-over")
- `toast`: `{"text": "..."}` (already translated, in the service's `language`)
- `player`: `{ev, p}`, a raw bridge event (see "Player link")
- `scrobble`: the integrations payloads (`{k: "lb_ok", name}`, `{k: "failed", svc, code}`,
  `{k: "disconnected"}`, `{k: "status", lb, pending}`); a status is sent after every change and
  when a front end subscribes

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
| `get_cookies` | `{cookies, ytcfg: {clientVersion, visitorData}}` for a front end's own InnerTube browsing (never logged; the first ask starts the player to read them, a `session.logged` change tells when to ask again) |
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
texts; empty = the system's). Absent keys stay; no args only reads; a bad value changes nothing.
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
  with no command or track change needed. After a `restarting` notice it waits up to 20 s for the
  next service before starting one itself (which then resumes the hand-over); with no notice, a few
  seconds.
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
