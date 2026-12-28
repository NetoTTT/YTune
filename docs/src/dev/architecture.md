# Architecture

The repository is one Cargo workspace plus a few web parts.

## Apps

| Path | Package | What it is |
| --- | --- | --- |
| `apps/ytune` | `ytune-lite` | YTune Lite, the desktop app (Slint UI, `ui/*.slint`, translations in `translations/`) |
| `apps/ytune-tui` | `ytune-tui` | YTune TUI (ratatui): UI, key map, palette, `tui.toml`, the `ytune` quick commands |
| `apps/android` | | YTune Together for Android (Kotlin, with the Rust side from `ytune-mobile`) |
| `old/` | | The original Tauri + Svelte app, kept for reference only |

## Crates

| Crate | Role |
| --- | --- |
| `ytune-core` | YouTube Music (InnerTube) client and parsers, i18n, colors, Discord presence, updater, diagnostics. No UI, no window system. |
| `ytune-service` | The background service: local IPC, the front-end neutral protocol, the service loop, the hidden official web player and its integrations (Discord, media controls, scrobbling). |
| `ytune-platform` | Window chrome and effects, global shortcuts, tray, for Windows and Linux. |
| `ytune-media` | System media controls: SMTC on Windows, MPRIS on Linux. |
| `ytune-together` | Listen together relay client (WebSocket worker, heartbeat, clock offset, reconnects). |
| `ytune-mobile` | The Rust side of the Android app, exposed to Kotlin through UniFFI. |

## Service and IPC

There is **one service and one session** per user. Every front end starts it the same way
(`ytune on`, or `ytune-lite service`), and whichever binary started it, every front end uses it, so
only one hidden player ever runs. A second service never starts while one answers on the endpoint.

- Transport: newline-delimited JSON over a named pipe `\.\pipe\ytune-<user>` (Windows) or a unix
  socket `$XDG_RUNTIME_DIR/ytune.sock` (Linux). `YTUNE_IPC` overrides the endpoint.
- Requests `{"id", "cmd", "args"}` get `{"id", "ok", "data" | "error"}`. `subscribe` answers a
  hello (protocol version and caps) and then streams events: `state`, `now`, `time`, `queue`,
  `session`, `toast`.
- Compatibility goes by protocol version and caps, not an exact match: a client accepts a service
  at or above its minimum version that lists the caps it needs; a service that is too old is asked
  to shut down and started again.
- Cookies stay in memory in the service and are never logged; the TUI asks for them
  (`get_cookies`) to browse with the signed-in account.
- `YTUNE_FAKE_PLAYER=1` runs a fake player (no web view, no audio) for tests.

The full reference is [Service protocol](protocol.md). How the apps talk to YouTube Music is in
[YouTube Music InnerTube API](ytmusic-api.md).

## Web parts

| Path | What it is |
| --- | --- |
| `site/` | The homepage, changelog, share, profile and privacy pages (GitHub Pages, `site/build.mjs`) |
| `docs/` | This book (mdBook), published at `/YTune/docs/` |
| `relay/` | The listen together relay (Cloudflare Worker, see `relay/PROTOCOL.md`) |
| `workers/bot` | The Discord bot and web profiles backend (Cloudflare Worker) |
