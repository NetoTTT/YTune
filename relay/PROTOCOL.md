# YTune listen-together relay

A Cloudflare Worker with one Durable Object per room. It relays small JSON messages; it never
streams audio. Everyone plays the track on their own official YouTube Music player and account,
so history and Recap count for each person and ads behave as for any listener.

## Rooms

- `POST /room` → `{code}`: a fresh 6-character code (`A-Z` and `2-9`, no `0/O/1/I`).
- `GET /room/<code>` with a WebSocket upgrade, query `role=host|guest` and `name=<display name>`
  (32 characters max).
  - A host joins an empty room (that creates it) or a room whose host left. A second host while
    one is connected gets 409.
  - A guest joins only a room that has a host. Otherwise: 404.
  - At most 12 people per room (403 when full).
- A room ends when its host leaves (guests get `{t:"closed"}` and are disconnected), or when the
  host's heartbeats stopped for 2 minutes (checked every 5 minutes).

## Messages (JSON text frames, 2 KB max)

Relay → client:

| t | fields | when |
|---|---|---|
| `hello` | `id, host, heartbeat` (seconds), `now` (relay ms) | on connect |
| `state` | `vid, pos, playing, rt` (relay ms when received), `title?, artist?, thumb?, dur?` | to guests: on join (last state) and on every host change |
| `members` | `list: [{id, name, host}]` | on every join and leave |
| `suggest` | `from, vid, title?`; v2 adds `id, by, artist?, thumb?, dur?` and `auto: true` when `auto_play` is on | to the host only, for each suggestion in `host` mode |
| `room` | `mode` (`host`\|`requests`), `accept_sends`, `auto_play` | to guests on join; to everyone on change (v2) |
| `queue` | `list: [entry]` (the shared room queue, in play order) | to guests on join; to everyone on change (v2) |
| `suggestions` | `list: [entry]` (pending suggestions in `host` mode) | to guests on join; to everyone on change (v2) |
| `refused` | `what: "send"`, `why` (`sends off`, `host mode`, `queue full`, `suggestions full`, `too many pending`) | to the sender of a refused `send` (v2) |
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
