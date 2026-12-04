<h1 align="center">
  <img src="src-tauri/icons/icon.png" width="128" height="128" /><br>
  YTune
</h1>

<p align="center">
  YouTube Music desktop client with Discord Rich Presence and system tray controls.<br>
  Built with Tauri 2 and Svelte.
</p>

<p align="center">
  <a href="https://netottt.github.io/YTune/"><b>Homepage</b></a> ·
  <a href="https://github.com/NetoTTT/YTune/releases/latest">Download</a>
</p>

> **Unofficial project.** YTune is not affiliated with, endorsed by, or sponsored by Google LLC, YouTube or Discord. "YouTube" and "YouTube Music" are trademarks of Google LLC. YTune only loads the official music.youtube.com website in a desktop window; it does not download, modify or redistribute any content.

## Features

- Loads YouTube Music in a native window — no Electron, significantly lower memory usage
- System tray icon: click to open a mini control popup without switching to the full window
- Mini popup shows current song, progress bar (seekable), and playback controls
- Playlist queue visible directly in the popup when a playlist is playing
- Discord Rich Presence updates automatically with the current track
- Minimizes to tray instead of closing
- Single instance enforcement — reopening the app brings the existing window to focus
- Works on Windows and Linux

## YTune Lite (beta)

A second, lighter app in this repository (`lite/`): its own native interface (Rust + Slint) with the official YouTube Music player running hidden behind it, so ads and YouTube Music Premium work as usual. It uses about 150-200 MB less memory than YTune.

- Home, search, library, albums, artists and playlists in a native UI that follows the cover colors
- Now Playing with synced lyrics, tray mini player with three sizes
- Optional notice for skippable ads (or skip automatically once YouTube offers it)
- Discord Rich Presence, start with Windows, in-app updates
- Windows 10 / 11 only for now

Lite releases are tagged `lite-v*` and published as pre-releases.

## Download

- **YTune:** [latest release](https://github.com/NetoTTT/YTune/releases/latest) (Windows, macOS, Linux)
- **YTune Lite:** [releases page](https://github.com/NetoTTT/YTune/releases), look for "YTune Lite" (Windows)

Both are also linked on the [homepage](https://netottt.github.io/YTune/).

## Building from source

### Requirements

- [Rust](https://rustup.rs/) (1.70+)
- [Node.js](https://nodejs.org/) (18+)
- On Linux: `libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`

### Steps

```bash
git clone https://github.com/NetoTTT/YTune.git
cd YTune
npm install
npm run tauri build
```

The installer will be at `src-tauri/target/release/bundle/`.

For development with hot-reload:

```bash
npm run tauri dev
```

### YTune Lite

Only Rust is needed (no Node). On Windows:

```bash
cd lite
cargo run --release          # run it
cargo install cargo-packager --locked
cargo packager --release -f nsis -c Packager.toml   # installer in lite/target/packages/
```

From the repository root the same is available as `npm run run:lite` and `npm run build:lite`. Each app builds on its own; building one never compiles the other.

## Discord Rich Presence

Works out of the box when the Discord desktop app is running. To use your own Discord application, replace `DISCORD_CLIENT_ID` in `src-tauri/src/discord.rs`.

## Tech stack

| Layer | Technology |
|-------|-----------|
| Shell | Tauri 2 (Rust) |
| Frontend | Svelte 5 + SvelteKit |
| Bundler | Vite |
| Discord RPC | discord-rich-presence |

## Privacy policy

YTune does not collect, store or send any personal data or telemetry to the project or its developers. It has no servers of its own.

The program connects only to the following services, and only to provide its features:

- **YouTube Music** (`music.youtube.com` and related Google domains): the official website is loaded in the app window. Your login and session stay in the local WebView2/WebKit profile on your computer and are governed by [Google's Privacy Policy](https://policies.google.com/privacy).
- **Discord** (local IPC only, optional): when Discord Rich Presence is enabled, the current track title, artist, artwork and a link to the song are sent to the Discord client running on your computer, which shows them on your profile under [Discord's Privacy Policy](https://discord.com/privacy). It can be turned off in the YTune menu.
- **GitHub** (`github.com`): the app checks the project's Releases page for updates and downloads signed update packages from there.

YTune Lite also calls YouTube Music's own web API (the same requests the website makes) to show home, search, library and lyrics, and loads cover images from Google's image servers.

Settings (such as popup position and preferences) are stored only locally on your computer.

## License

[GPL-3.0](LICENSE)

## Credits

Developed with assistance from [Claude](https://claude.ai) (Anthropic).
