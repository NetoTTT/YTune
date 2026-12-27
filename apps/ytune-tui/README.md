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
| `ytune version` / `--version` | Prints the version, without needing the service. |
| `ytune login` | Opens the sign-in window from the service. |
| `ytune --check-icons` | Checks the icon font: installed, used by this terminal and, on Windows, by every Windows Terminal profile (default profile first). Prints the fix when a profile lacks it. |
| `ytune --install-icons [--wt-all-profiles]` | Installs the icon font and a Windows Terminal "YTune" profile; `--wt-all-profiles` also adds it to every profile (a backup of settings.json is kept). `--uninstall-icons` removes it. |
| `ytune --standalone` | The terminal UI with its own in-process player (no service), for debugging. |

Exit codes: 0 ok, 1 error, 2 usage, 3 service not running.

## Local songs

Library > **Local** plays the mp3, m4a, flac, ogg (Vorbis), wav and aac files of your music folders
and their subfolders. No account is needed. With no folder yet the tab shows **Configurar pastas**
(Enter or click), a folder browser that starts at your home folder: Enter opens a folder, Backspace
goes up (above home: `/`, or the drives on Windows), `a` adds the folder you are in, Esc finishes.
Hidden folders are not listed.

In the tab, `e` (or a click on the pills) switches between **Todas as pastas** and one folder;
Enter plays the list as shown, Ctrl+F searches title, artist and album. `c` adds another folder,
`x` removes the folder shown from the list (after a y/n; its files are not touched). The folders are
saved in `tui.toml` as `local_dirs` (an older `local_dir` is moved there). With the background
service the list is shared with YTune Lite (Biblioteca > Locais): the service keeps it, and a folder
added or removed in either app shows in the other.

- Local songs have their own queue. YouTube Music pauses while they play and comes back, paused, when
  the local queue ends; playing something from it stops the local songs.
- They play in the service, so they go on after the terminal closes, and `ytune` commands and media
  keys control them. `--standalone` does not play them.
- ListenBrainz and the Discord presence get the title, artist and album of songs that have at least a
  title and an artist in their tags. The file's name and path are never sent.
- No likes, lyrics, radio or listen together. The folder is read once per run; `:reload` on the tab
  reads it again.

## Service

- Windows: named pipe `\\.\pipe\ytune-<user>`. Linux: `$XDG_RUNTIME_DIR/ytune.sock` (else in
  the data folder); a stale socket is removed on start.
- Protocol: one JSON object per line. Requests `{"id", "cmd", "args"}` get
  `{"id", "ok", "data" | "error"}`. `{"cmd": "subscribe"}` answers the hello (with `proto`, the
  protocol version) and then streams events: `state` (full snapshot), then `now`, `time` (at most
  4 per second), `queue`, `session` and `toast`.
- The service log is `logs/service-*.log` in the data folder. Cookies are kept in memory only and never
  logged; the terminal UI asks for them (`get_cookies`) to browse with the signed-in account.
- Ads play normally. Skip only presses YouTube's own Skip button, after YouTube offers it (on
  request, or automatically with the opt-in setting).
- `YTUNE_FAKE_PLAYER=1` runs a fake player (no web view, no audio) for tests; `YTUNE_IPC`
  overrides the pipe / socket path.

## Windows commands

`ytune-tui --install` copies the running exe to `%LOCALAPPDATA%\Programs\YTune TUI` as
`ytune.exe`, `yt.exe` (skipped when `yt` is already a command on `PATH`) and `ytune-tui.exe`, and
adds that folder to the user `PATH` (new terminals pick it up). The icon font setup screen offers it
once. The Windows Terminal "YTune" profile then starts the installed `ytune.exe`.
`ytune-tui --uninstall` removes the copies and the `PATH` entry.

## Linux

The player is WebKitGTK (the same engine and profile folder as the desktop app on Linux, so a
sign-in made in either one is shared). It runs in its own GTK thread inside the service, in an
off-screen window that is never shown.

**Runtime dependencies** (Debian / Ubuntu / Mint names):
`libwebkit2gtk-4.1-0 libgtk-3-0 gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav libasound2`

**Install**

- `.deb`: `sudo apt install ./ytune-tui_<version>_amd64.deb` (pulls the dependencies; installs
  `/usr/bin/ytune-tui` and the `ytune` / `yt` aliases).
- Tarball: extract it and run `./install.sh` (copies the binary to `~/.local/bin` and links
  `ytune` and `yt` to it; `yt` is skipped when another command has that name), or copy
  `ytune-tui` anywhere on your `PATH`.

**Build from source**: `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libasound2-dev`, then
`cargo build --release -p ytune-tui`.

**Use**: `ytune on` starts the service, `ytune off` stops it; `ytune` opens the terminal UI. The
data folder is `~/.local/share/io.github.netottt.ytune-lite/` (`logs/`, `webview/`), the
socket `$XDG_RUNTIME_DIR/ytune.sock`.

**Icon font**: `ytune-tui --install-icons` copies the font to `~/.local/share/fonts/` and runs
`fc-cache`; fontconfig then uses it as a fallback in any terminal (restart the terminal once).
`ytune-tui --uninstall-icons` removes it, `ytune-tui --check-icons` checks it (fontconfig sees it, this
terminal can draw it). Covers are drawn with Sixel / Kitty / iTerm2 graphics
when the terminal supports them, else with half blocks.

**Known limits**

- Playback needs a graphical session (X11 or Wayland): the service must be started from it, or
  with `DISPLAY` / `WAYLAND_DISPLAY` (and `XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS`) set. From a
  plain SSH shell the service starts but the player fails (`tui-player-error` in `logs/service-*.log`);
  browsing still works.
- Audio goes through GStreamer: without the plugins above, tracks load but stay silent or stall.
- Running the desktop app and the service at the same time plays two players on one profile; stop
  one of them.
