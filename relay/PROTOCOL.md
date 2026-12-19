# YTune listen-together relay

A Cloudflare Worker with one Durable Object per room. It relays small JSON messages; it never
streams audio. Everyone plays the track on their own official YouTube Music player and account,
so history and Recap count for each person and ads behave as for any listener.

## Rooms

- `POST /room` → `{code}`: a fresh 6-character code (`A-Z` and `2-9`, no `0/O/1/I`).
- `GET /room/<code>` with a WebSocket upgrade, query `role=host|guest` and `name=<display name>`
  (32 characters max); v6: optional `app=lite|tui|android` (which YTune the member runs; other
  values are dropped).
  - A host joins an empty room (that creates it) or a room whose host left. A second host while
    one is connected gets 409.
  - A guest joins only a room that has a host. Otherwise: 404.
  - At most 12 people per room (403 when full).
- A room ends when its host leaves (guests get `{t:"closed"}` and are disconnected), or when the
  host's heartbeats stopped for 2 minutes (checked every 5 minutes).

## Messages (JSON text frames, 2 KB max; the host's `upcoming` up to 16 KB)

Relay → client:

| t | fields | when |
|---|---|---|
| `hello` | `v` (relay protocol version: 6; 5 / 4 / 3 on older relays, absent on v1/v2 relays), `id, host, heartbeat` (seconds), `now` (relay ms) | on connect. Clients send v3-only messages (`upcoming`, over 2 KB) only when `v >= 3`, v4-only ones (`upcoming` with `cur`, `ctl` `jump`) only when `v >= 4`, and `likes` only when `v >= 5` |
| `state` | `vid, pos, playing, rt` (relay ms when received), `title?, artist?, thumb?, dur?` | to guests: on join (last state) and on every host change |
| `members` | `list: [{id, name, host}]`; v3 adds `dj: true` for a DJ; v5 adds `likes: [vid]` (when not empty) and `photo` (when the member sent a valid one); v6 adds `app` (when the member sent a known one) | on every join and leave, when the DJ role changes (v3) and when a member's likes / photo change (v5) |
| `suggest` | `from, vid, title?`; v2 adds `id, by, artist?, thumb?, dur?` and `auto: true` when `auto_play` is on | to the host only, for each suggestion in `host` mode |
| `room` | `mode` (`host`\|`requests`), `accept_sends`, `auto_play` | to guests on join; to everyone on change (v2) |
| `queue` | `list: [entry]` (the shared room queue, in play order) | to guests on join; to everyone on change (v2) |
| `suggestions` | `list: [entry]` (pending suggestions in `host` mode) | to guests on join; to everyone on change (v2) |
| `refused` | `what: "send"`, `why` (`sends off`, `host mode`, `queue full`, `suggestions full`, `too many pending`); v3: `what: "ctl"`, `why: "not dj"` | to the sender of a refused `send` (v2) or `ctl` (v3) |
| `upcoming` | `list: [{vid, title?, artist?, thumb?, dur?, by?, from?}]` (the host's next tracks); v4: `cur` (index of the host's playing track in `list`) and `at` (the host queue index of `list[0]`) when the host sent a window | to guests on join; to guests when the host's list changes (v3) |
| `ctl` | `op`, `from`, `by` (the DJ's name and id), plus `vid, title?, artist?, thumb?, dur?, next?` for `add`, `qop, id?, to?` for `queue_op` and `vid, id?` for `jump` (v4), `pos` for `seek` (v6) | to the host only, from a DJ (v3) |
| `pong` | (exactly `{"t":"pong"}`) | automatic answer to the heartbeat |
| `sync` | `at` (echoed), `now` (relay ms) | answer to `sync` |
| `closed` | `why` | the room ended (host left or silent) |

Client → relay:

| t | who | fields |
|---|---|---|
| `state` | host | `vid` (11-char video id), `pos` (s, read just before sending), `playing`, optional `title, artist, thumb (ytimg/googleusercontent/ggpht https URL), dur`. Other fields are dropped. Send on changes only (track, play/pause, seek). |
| `ping` | anyone | exactly `{"t":"ping"}` every `heartbeat` seconds: answered by the runtime, free, keeps the connection and the host alive |
| `sync` | anyone | `at` (client ms), once after joining: clock offset to the relay |
| `suggest` | guest | `vid`, `title?` (v1; handled as `send`) |
| `send` | anyone | `vid`, `title?, artist?, thumb?, dur?` (validated like `state`). Only when `accept_sends` (the host may always send in `requests` mode). `requests` mode: appended to the room queue (arrival order). `host` mode: a guest's send becomes a suggestion (or, with `auto_play`, goes straight to the host as `suggest` with `auto: true`). |
| `room` | host | `mode?, accept_sends?, auto_play?` (missing fields keep their value) |
| `queue_op` | host | `op`: `remove` (`id`), `move` (`id`, `to` = new index), `clear`, `pop` (the host took the head to play; optional `id` must match the head) |
| `upcoming` | host | `list` (at most 31 used since v4, 20 on v3; each validated like `state`, title / artist trimmed to 100; since v5 an item may carry `by` (member id, `[A-Za-z0-9-]{1,16}`) and `from` (name, trimmed to 32): who added it to the host's queue, dropped when invalid), v4: `cur?` (integer index into `list`; dropped when out of range or when an item was invalid) and `at?` (integer >= 0). Send only when it changes (v3) |
| `role` | host | `id` (member id), `dj` (bool): grants / revokes the temporary DJ role (v3) |
| `ctl` | DJ | `op`: `next`, `prev`, `play`, `pause`, `add` (+ a track like `send`, `next: true` for "play next"), `queue_op` (`qop`: `remove`\|`move`\|`clear`, `id?`, `to?`), v4: `jump` (`vid` 11 chars, `id?` a room queue entry id, `[A-Za-z0-9-]{1,16}`; dropped when invalid), v6: `seek` (`pos` seconds >= 0, capped at 86400; dropped when invalid). Forwarded to the host only when the sender is DJ; other ops are dropped (v3) |
| `likes` | anyone | v5: `vids` (the room songs this member's account liked: 11-char ids, deduplicated, at most 60 kept, invalid ones dropped; `[]` clears them) and `photo?` (the account's profile photo: `https://` on `*.googleusercontent.com` / `*.ggpht.com`, 400 characters max, else dropped). Kept on the member's socket, shared in `members`. Unchanged messages are not broadcast |
| `sugg_op` | host | `op`: `accept` / `dismiss` (`id`; accepting only removes it from the list, the host adds it to its own queue), `clear` |

An `entry` is `{id, vid, title?, artist?, thumb?, dur?, from, by}`: `from` is the sender's display
name, `by` its member id (compare with your `hello.id` to spot your own entries).

## Room settings and queue (v2)

Defaults: `mode: "host"`, `accept_sends: true`, `auto_play: false` (exactly v1 behavior).

- `host` mode: the host plays its own queue/playlist. Guests send suggestions, listed for everyone
  with the sender; the host accepts (adds to its own queue) or dismisses. With `auto_play` the
  host client adds each one to its queue directly.
- `requests` mode: the room plays only sent songs. Every send (guests and host) enters the shared
  room queue in arrival order; the host's player plays the head and sends `queue_op pop`.
- Limits: 100 queue entries, 50 suggestions, 10 pending entries per member (per list).
- A new host starts with empty lists; the lists are dropped when the host leaves.

## Upcoming list and DJ (v3)

- `upcoming`: the host shares its own next tracks so guests in `host` mode see what comes next.
  It is kept in the host socket's attachment when it fits the 2 KB attachment, otherwise in the
  stored lists (written only when the list changes). Unchanged lists are not broadcast. A new host
  starts with none; it is dropped with the room.
- DJ: a temporary role the host gives a member for this connection only (kept in that member's
  socket attachment, never in storage): it ends when the member leaves and is not restored on
  rejoin. A DJ's `send` skips `accept_sends` and the per-member cap. Everything else a DJ does goes
  to the host as `ctl`; the host's client validates and runs it, so the host stays the single
  source of truth. v2 clients ignore `upcoming`, `ctl` and the `dj` member field.

## Queue window and jump (v4)

- `upcoming` may be a window of the host's queue: up to 10 tracks it already played, the playing
  one (`cur`) and up to 20 next ones, `at` = the host queue index of the first item, so guests show
  it like the host's own queue. `cur` / `at` are kept with the list (attachment or storage, same
  rules) and a change of `cur` alone is a change. Clients still send the whole message under 16 KB
  (trimming titles, dropping thumbs). A v3 guest ignores `cur` / `at`; v4 hosts send a window only
  to a relay whose `hello.v >= 4` (to a v3 relay, only the next tracks).
- `ctl` `jump {vid, id?}`: a DJ asks the host to play a listed track now. In `host` mode the host
  plays that `vid` from its own queue (the first one after its current track, else anywhere); in
  `requests` mode it plays the room queue entry `id` at once and removes it (`queue_op remove`).
  Clients send it only when `hello.v >= 4`; the host checks it like any `ctl`.

## Likes in the room (v5)

- Each client works out which of the songs in the room's shared lists (the host's window and the
  room queue, at most 60) its own account liked and sends `likes {vids, photo?}`; the relay never
  sees the rest of a library. A client that turned sharing off sends `vids: []`.
- Clients send it only when `hello.v >= 5`, again when the lists or their own likes change
  (debounced) and after a reconnect. The relay keeps it in the member's socket attachment (no
  storage write); when a host's attachment would no longer fit, its `upcoming` list moves to the
  stored lists (as when it is too big by itself), and as a last resort the likes are cut.
- Older clients ignore `likes` / `photo` in `members`; older relays never get the message.

## Which app (v6)

- One account can be in a room from several apps at once (the desktop app and the phone, or Lite
  and the TUI). Each client says which one it is with the `app` query parameter on connect; the
  relay keeps it in the member's socket attachment and adds it to `members`. Older relays ignore
  the parameter; older clients ignore the field. Clients do not show it yet.
- `ctl` `seek {pos}`: a DJ moves the host's track to `pos` seconds; the host's client runs it
  like its own seek. An older relay drops the op.

## Following the host (client side)

A guest estimates the host position as `pos + (relay_now - rt) / 1000` while `playing`, with
`relay_now` = its own clock + the offset measured once with `sync` (half the round trip added). It loads `vid`
when it changes, seeks when its own position is more than ~2 s off, and mirrors play/pause. Ads
are never skipped automatically: a guest in an ad catches up when the ad ends.

## Cost on the free plan

- WebSockets use the Hibernation API: idle rooms are not kept in memory.
- Heartbeats are answered by the runtime's auto-response: they never wake the room and are not
  billed. Host liveness is read from the auto-response timestamp.
- No storage writes per message: the shared state and room settings live in the host socket's
  attachment. The only storage use is one alarm per room every 5 minutes, plus (v2) one key
  holding the room queue and suggestions, written only when they change (a send or a host edit)
  and read once when the room wakes from hibernation. They do not fit the 2 KB attachment; a
  write per song sent is far below the free plan's storage limits, while writing per state
  message or heartbeat would not be.
- Billed traffic is only real changes (a few state messages per track, counted at 20 messages per
  request) plus the alarm: a room playing for a whole day costs a few hundred requests out of the
  100 000/day of the free plan.
