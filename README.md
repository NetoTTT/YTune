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

## Download

Installers are available on the [Releases](https://github.com/NetoTTT/YTune/releases) page.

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

## Discord Rich Presence

Works out of the box when the Discord desktop app is running. To use your own Discord application, replace `DISCORD_CLIENT_ID` in `src-tauri/src/discord.rs`.

## Tech stack

| Layer | Technology |
|-------|-----------|
| Shell | Tauri 2 (Rust) |
| Frontend | Svelte 5 + SvelteKit |
| Bundler | Vite |
| Discord RPC | discord-rich-presence |

## Code signing policy

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

Only release binaries built by the project's GitHub Actions workflow ([`publish.yml`](.github/workflows/publish.yml)) from the source code in this repository are signed. Locally built binaries are never signed or published.

Team roles:

- **Committers and reviewers:** [NetoTTT](https://github.com/NetoTTT)
- **Approvers:** [NetoTTT](https://github.com/NetoTTT)

All team members use multi-factor authentication on GitHub and SignPath.

## Privacy policy

YTune does not collect, store or send any personal data or telemetry to the project or its developers. It has no servers of its own.

The program connects only to the following services, and only to provide its features:

- **YouTube Music** (`music.youtube.com` and related Google domains): the official website is loaded in the app window. Your login and session stay in the local WebView2/WebKit profile on your computer and are governed by [Google's Privacy Policy](https://policies.google.com/privacy).
- **Discord** (local IPC only, optional): when Discord Rich Presence is enabled, the current track title, artist, artwork and a link to the song are sent to the Discord client running on your computer, which shows them on your profile under [Discord's Privacy Policy](https://discord.com/privacy). It can be turned off in the YTune menu.
- **GitHub** (`github.com`): the app checks the project's Releases page for updates and downloads signed update packages from there.

Settings (such as popup position and preferences) are stored only locally on your computer.

## License

[GPL-3.0](LICENSE)

## Credits

Developed with assistance from [Claude](https://claude.ai) (Anthropic).
