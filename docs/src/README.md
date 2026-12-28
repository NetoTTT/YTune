# YTune

YTune plays YouTube Music on Windows and Linux. It comes in two editions, and both run the
official YouTube Music web player hidden behind their own interface, so ads, YouTube Music
Premium, your history and your yearly Recap work as they do on the website.

- **YTune Lite** (often just "YTune"): a native desktop app (Rust + Slint) with a tray icon, mini
  player, synced lyrics, global shortcuts and media keys. Releases are tagged `lite-v*`.
- **YTune TUI**: the same idea in the terminal (ratatui), with real album covers (Sixel / Kitty),
  vim-style keys, a command palette and quick commands such as `ytune next`. Releases are tagged
  `tui-v*`.

Both editions share one background service and one sign-in, can play your own music files, and
can listen together with friends (also from Android, with YTune Together).

> YTune is an unofficial project. It is not affiliated with, endorsed by or sponsored by Google
> LLC, YouTube or Discord. It does not download, modify or redistribute any content.

## Links

- Homepage: <https://netottt.github.io/YTune/>
- Downloads: <https://github.com/NetoTTT/YTune/releases>
- Changelog: <https://netottt.github.io/YTune/changelog.html>
- Source code: <https://github.com/NetoTTT/YTune> (GPL-3.0)

## Where to start

- New here? [Install and update](guide/install.md).
- Using the desktop app: [YTune Lite](guide/lite.md). Using the terminal: [YTune TUI](guide/tui.md).
- Something is wrong: [Troubleshooting](guide/troubleshooting.md).
- Want to help: [Architecture](dev/architecture.md) and [Contributing](dev/contributing.md).
