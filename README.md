<h1 align="center">
  <img src="apps/ytune/assets/icon-256.png" width="128" height="128" /><br>
  YTune
</h1>

<p align="center">
  YouTube Music for Windows and Linux: a native desktop app and a terminal app,<br>
  both with the official player running hidden behind them.
</p>

<p align="center">
  <a href="https://netottt.github.io/YTune/"><b>Homepage</b></a> ·
  <a href="https://netottt.github.io/YTune/docs/">Docs</a> ·
  <a href="https://github.com/NetoTTT/YTune/releases">Download</a>
</p>

> **Unofficial project.** YTune is not affiliated with, endorsed by, or sponsored by Google LLC, YouTube or Discord. "YouTube" and "YouTube Music" are trademarks of Google LLC. YTune plays music through the official music.youtube.com player; it does not download, modify or redistribute any content.

## YTune

Its own native interface (Rust + Slint) with the official YouTube Music player running hidden behind it, so ads, YouTube Music Premium, your history and your yearly Recap work as usual.

- Home, search, library, albums, artists and playlists in a native UI that follows the cover colors
- Now Playing with synced lyrics, tray mini player with three sizes
- Configurable global shortcuts
- Optional notice for skippable ads (or skip automatically once YouTube offers it)
- Discord Rich Presence, start with the system, in-app updates
- Windows 10 / 11 and Linux (X11)

Releases are tagged `lite-v*`.

## YTune TUI

YouTube Music in the terminal (`apps/ytune-tui`, ratatui), with the same official player behind it.

- Real album covers in the terminal (Sixel, Kitty) and a theme taken from the cover
- Home, search, library, albums, artists, playlists, queue and synced lyrics
- Keyboard first (vim keys, command palette) with mouse support, in 5 languages
- Keeps playing in the background after you close the terminal; quick commands:

```
ytune                    # open the UI
ytune play "daft punk"   # search and play
ytune next | prev | pause | like
ytune vol 40
ytune status --json
ytune off                # stop the background player
```

Releases are tagged `tui-v*`. More in [apps/ytune-tui/README.md](apps/ytune-tui/README.md).

## Install

Direct downloads (installer, `.zip`, `.deb`, `.tar.gz`) are on the [homepage](https://netottt.github.io/YTune/) and the [releases page](https://github.com/NetoTTT/YTune/releases). Package managers:

### Windows (Scoop)

```powershell
scoop bucket add ytune https://github.com/NetoTTT/scoop-ytune
scoop install ytune/ytune-tui   # terminal app: ytune-tui / ytune / yt
scoop install ytune/ytune       # desktop app
```

winget packages (`NetoTTT.YTune`, `NetoTTT.YTune.TUI`) are under review.

### Linux, any distro (x86_64)

One command installs both apps for your user (the player libraries come from your package manager; it asks for sudo):

```sh
curl -fsSL https://netottt.github.io/YTune/install.sh | sh
```

Only one app: add `-s -- tui` or `-s -- lite`; remove with `-s -- uninstall`. Run it again to update. It supports apt, dnf, pacman and zypper (tested on Linux Mint; Fedora, Arch and openSUSE are untested). The script is [site/install.sh](site/install.sh).

### Debian / Ubuntu / Mint (amd64)

```sh
curl -fsSL https://netottt.github.io/ytune-repo/key.gpg | sudo gpg --dearmor -o /usr/share/keyrings/ytune.gpg
echo "deb [arch=amd64 signed-by=/usr/share/keyrings/ytune.gpg] https://netottt.github.io/ytune-repo/apt stable main" | sudo tee /etc/apt/sources.list.d/ytune.list
sudo apt update
sudo apt install ytune-tui y-tune   # terminal app, desktop app
```

### Arch Linux (x86_64)

```sh
curl -fsSL https://netottt.github.io/ytune-repo/key.gpg -o /tmp/ytune.gpg
sudo pacman-key --add /tmp/ytune.gpg
sudo pacman-key --lsign-key 1886B311C402E2B245AEEE0483A993B882C5DFB2
```

Add to `/etc/pacman.conf`:

```ini
[ytune]
SigLevel = Required
Server = https://netottt.github.io/ytune-repo/arch/$arch
```

```sh
sudo pacman -Syu ytune-tui-bin ytune-bin
```

The repository signing key fingerprint is `1886B311C402E2B245AEEE0483A993B882C5DFB2`. Details: [netottt.github.io/ytune-repo](https://netottt.github.io/ytune-repo/).

On Windows, the first run of a downloaded `ytune-tui.exe` offers to install it (commands `ytune` / `yt` on the PATH); `ytune-tui --install-icons` installs its icon font (`--wt-all-profiles` adds it to every Windows Terminal profile, not only the "YTune" one) and `ytune-tui --check-icons` checks it, profile by profile.

## Building from source

Only [Rust](https://rustup.rs/) is needed (no Node). The repository is a Cargo workspace: the desktop app is `apps/ytune` (package `ytune-lite`), the terminal app `apps/ytune-tui` (package `ytune-tui`, `cargo run --release -p ytune-tui`), shared code is in `crates/`.

### Windows

```bash
git clone https://github.com/NetoTTT/YTune.git
cd YTune
cargo run --release -p ytune-lite            # run it
```

Installer (NSIS):

```bash
cargo install cargo-packager --locked
cargo build --release -p ytune-lite
cd apps/ytune
cargo packager --release -f nsis -c Packager.toml   # installer in target/packages/
```

### Linux

Packages (Debian, Ubuntu, Mint; use the equivalents on Fedora/Arch):

```bash
sudo apt install build-essential libwebkit2gtk-4.1-dev libgtk-3-dev libasound2-dev gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav
```

Then:

```bash
git clone https://github.com/NetoTTT/YTune.git
cd YTune
cargo run --release -p ytune-lite            # run it (binary: target/release/ytune-lite)
```

`.deb`:

```bash
cargo install cargo-packager --version 0.11.8 --locked
cargo build --release -p ytune-lite
cd apps/ytune
cargo packager --release -c Packager-linux.toml -f deb   # package in target/packages/
```

More details (data folder, differences from Windows) in [apps/ytune/LINUX.md](apps/ytune/LINUX.md).

## YTune Old

The original app, kept in `old/` for reference and no longer distributed: the YouTube Music website in a native window (Tauri 2 + Svelte), with Discord Rich Presence and tray controls.

- Loads YouTube Music in a native window, no Electron
- Tray icon with a mini control popup (current song, seekable progress, controls, playlist queue)
- Discord Rich Presence, minimizes to tray, single instance

### Building

Requires Rust and [Node.js](https://nodejs.org/) 18+ (on Linux also `libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`).

```bash
cd YTune/old
npm install
npm run tauri build     # installer in old/src-tauri/target/release/bundle/
npm run tauri dev       # development with hot-reload
```

## Discord Rich Presence

Works out of the box when the Discord desktop app is running. To use your own Discord application, replace `DISCORD_CLIENT_ID` in `crates/ytune-core/src/discord.rs` (YTune) or `old/src-tauri/src/discord.rs` (YTune Old).

## Tech stack

| | YTune | YTune TUI | YTune Old |
|---|---|---|---|
| Language | Rust | Rust | Rust + TypeScript |
| UI | Slint | ratatui (Sixel / Kitty covers) | Svelte 5 (Tauri 2) |
| Player | Official web player, hidden (WebView2 / WebKitGTK) | Same | Official website in the window |
| Discord RPC | discord-rich-presence | discord-rich-presence | discord-rich-presence |

## Privacy policy

YTune does not collect, store or send any personal data or telemetry to the project or its developers. It has no servers of its own.

The program connects only to the following services, and only to provide its features:

- **YouTube Music** (`music.youtube.com` and related Google domains): the official website is loaded in the app window. Your login and session stay in the local WebView2/WebKit profile on your computer and are governed by [Google's Privacy Policy](https://policies.google.com/privacy).
- **Discord** (local IPC only, optional): when Discord Rich Presence is enabled, the current track title, artist, artwork and a link to the song are sent to the Discord client running on your computer, which shows them on your profile under [Discord's Privacy Policy](https://discord.com/privacy). It can be turned off in the settings.
- **GitHub** (`github.com`): the apps check the project's Releases page for updates; YTune downloads signed update packages from there.

YTune and YTune TUI (not Old) also call YouTube Music's own web API (the same requests the website makes) to show home, search, library and lyrics, and loads cover images from Google's image servers.

Settings (such as popup position and preferences) are stored only locally on your computer.

## Documentation

Guides for both apps (install, key bindings, `tui.toml`, local music, Discord, troubleshooting) and developer notes are at **[netottt.github.io/YTune/docs](https://netottt.github.io/YTune/docs/)**. The sources are in [docs/src](docs/src).

## Development

- [Architecture, building and releasing](https://netottt.github.io/YTune/docs/dev/architecture.html)
- [YouTube Music InnerTube API notes](docs/src/dev/ytmusic-api.md): endpoints, auth and parsers used by the Rust workspace, and how to re-capture them when YouTube changes something.

## Contributors

Thanks to everyone who helps make YTune better.

- [qx5f90](https://github.com/qx5f90): Local file playback in YTune TUI (#9)

Contributors are also on the site's [Crew section](https://netottt.github.io/YTune/#crew). If you open a pull request, you can add yourself to `site/contributors.json` in it.

## License

[GPL-3.0](LICENSE)

## Credits

Developed with assistance from [Claude](https://claude.ai) (Anthropic).
