# Troubleshooting

## Where things are

| | Windows | Linux |
| --- | --- | --- |
| Data folder (logs, web view profile, shared settings) | `%LOCALAPPDATA%\io.github.netottt.ytune-lite` | `~/.local/share/io.github.netottt.ytune-lite` |
| Logs | `logs\` in the data folder | `logs/` in the data folder |
| TUI settings | `%APPDATA%\io.github.netottt.ytune-lite\tui.toml` | `~/.config/ytune/tui.toml` |
| Service endpoint | named pipe `\.\pipe\ytune-<user>` | `$XDG_RUNTIME_DIR/ytune.sock` |

Logs rotate and are size-capped, and mask secrets, account names and file paths.

## Empty library, or signed in but nothing loads

- Update to the latest version first: 0.3.4 and 0.3.5 fixed sessions that showed the account name
  with empty Liked songs, playlists and library.
- Restart the background service: `ytune off`, then `ytune` (or quit and reopen YTune Lite).
- If the session really expired, sign in again (`ytune login`, or Settings › Account). Both
  editions share the same sign-in.

## Music stops, or the service seems stuck

- `ytune status` says whether the service answers (exit code 3: not running).
- `ytune off` stops it and frees the player; the next `ytune` or YTune Lite start brings it back.
- Only one service runs at a time; a service from an older release is replaced automatically.
- After `idle_minutes` with nothing playing the service frees the hidden player; the next play
  brings it back on the same track.

## Linux: no sound or the player does not start

- Install the GStreamer plugins: `gstreamer1.0-plugins-good gstreamer1.0-plugins-bad
  gstreamer1.0-libav` (Debian / Ubuntu / Mint names). Without them tracks load but stay silent.
- Playback needs a graphical session (X11 or Wayland). From a plain SSH shell the service starts
  but the player fails (`tui-player-error` in the service log); browsing still works.
- Do not run YTune Lite standalone and the TUI service at the same time on one profile; stop one.

## Icons look wrong in the terminal

Run `ytune-tui --check-icons` and follow what it prints, or set `icons = "unicode"` in
`tui.toml`. See [Icons](tui.md#icons).

## Diagnostic builds

For hard bugs a developer may ask you to install a **diagnostic build**: a separate pre-release
named `DIAGNOSTIC-DO-NOT-INSTALL-*` that records detailed, privacy-redacted logs. Export them with
`ytune diag export` (or the Settings button) and send the zip. Do not install one unless asked.
Details: [Diagnostic builds](../dev/diag.md).

## Reporting a bug

Open an issue at <https://github.com/NetoTTT/YTune/issues> with your edition, version, system and
what happened. Attach logs only after checking them.
