# YTune for the terminal

YouTube Music in the terminal, played by the official web player (hidden). A background service
owns playback, so music keeps playing with no terminal open; the terminal UI and the quick
commands are its clients.

## Commands

| Command | What it does |
| --- | --- |
| `ytune` | Opens the terminal UI. Starts the service if needed and opens on Now Playing when something plays. Closing the UI never stops the music. |
| `ytune on [--at-login]` | Starts the background service (no window). Does nothing if it is already running; `--at-login` prints nothing. |
| `ytune off` | Stops the service: closes the player and frees its memory. |
| `ytune play "<search>"` | Plays the first song found, followed by its radio. |
| `ytune play` / `pause` / `toggle` / `stop` | Transport. `stop` pauses and goes back to the start. |
| `ytune next` / `prev` | Next / previous track (`prev` restarts the track after 3 s). |
| `ytune like` / `dislike` | Rates the playing track (needs a signed-in session). |
| `ytune vol <0-100\|+N\|-N>` | Volume. |
| `ytune seek <sec\|m:ss\|+N\|-N>` | Seek. |
| `ytune status [--json]` | What is playing. |
| `ytune queue [--json]` | The queue. |
| `ytune login` | Opens the sign-in window from the service. |
| `ytune --standalone` | The terminal UI with its own in-process player (no service), for debugging. |

Exit codes: 0 ok, 1 error, 2 usage, 3 service not running.

## Service

- Windows: named pipe `\\.\pipe\ytune-<user>`. Linux: `$XDG_RUNTIME_DIR/ytune.sock` (else in
  the data folder); a stale socket is removed on start.
- Protocol: one JSON object per line. Requests `{"id", "cmd", "args"}` get
  `{"id", "ok", "data" | "error"}`. `{"cmd": "subscribe"}` answers the hello (with `proto`, the
  protocol version) and then streams events: `state` (full snapshot), then `now`, `time` (at most
  4 per second), `queue`, `session` and `toast`.
- The service log is `service.log` in the data folder. Cookies are kept in memory only and never
  logged; the terminal UI asks for them (`get_cookies`) to browse with the signed-in account.
- Ads play normally. Skip only presses YouTube's own Skip button, after YouTube offers it (on
  request, or automatically with the opt-in setting).
- `YTUNE_FAKE_PLAYER=1` runs a fake player (no web view, no audio) for tests; `YTUNE_IPC`
  overrides the pipe / socket path.
