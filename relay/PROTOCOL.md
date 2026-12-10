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
| `suggest` | `from, vid, title?` | to the host only |
| `pong` | (exactly `{"t":"pong"}`) | automatic answer to the heartbeat |
| `sync` | `at` (echoed), `now` (relay ms) | answer to `sync` |
| `closed` | `why` | the room ended (host left or silent) |

Client → relay:

| t | who | fields |
|---|---|---|
| `state` | host | `vid` (11-char video id), `pos` (s, read just before sending), `playing`, optional `title, artist, thumb (ytimg/googleusercontent/ggpht https URL), dur`. Other fields are dropped. Send on changes only (track, play/pause, seek). |
| `ping` | anyone | exactly `{"t":"ping"}` every `heartbeat` seconds: answered by the runtime, free, keeps the connection and the host alive |
| `sync` | anyone | `at` (client ms), once after joining: clock offset to the relay |
| `suggest` | guest | `vid`, `title?` |

## Following the host (client side)

A guest estimates the host position as `pos + (relay_now - rt) / 1000` while `playing`, with
`relay_now` = its own clock + the offset measured once with `sync` (half the round trip added). It loads `vid`
when it changes, seeks when its own position is more than ~2 s off, and mirrors play/pause. Ads
are never skipped automatically: a guest in an ad catches up when the ad ends.

## Cost on the free plan

- WebSockets use the Hibernation API: idle rooms are not kept in memory.
- Heartbeats are answered by the runtime's auto-response: they never wake the room and are not
  billed. Host liveness is read from the auto-response timestamp.
- No storage writes per message: the shared state lives in the host socket's attachment. The only
  storage use is one alarm per room every 5 minutes.
- Billed traffic is only real changes (a few state messages per track, counted at 20 messages per
  request) plus the alarm: a room playing for a whole day costs a few hundred requests out of the
  100 000/day of the free plan.
