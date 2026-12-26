# YTune on Linux

The Linux build uses WebKitGTK for the official YouTube Music player (same `player_bridge.js` as the
WebView2 build), GTK only for that hidden web view, X11 for focus, pointer and global shortcuts, D-Bus
for the tray (StatusNotifierItem) and the media controls (MPRIS).

## Build

Packages (Debian, Ubuntu, Mint):

    sudo apt install build-essential libwebkit2gtk-4.1-dev libgtk-3-dev libasound2-dev \
        gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav

Then, from the repository root:

    cargo build --release -p ytune-lite

The binary is `target/release/ytune-lite`. Data (settings, WebKit profile, cover cache) lives in
`$XDG_DATA_HOME/io.github.netottt.ytune-lite`.

## Packages (not published)

[cargo-packager](https://github.com/crabnebula-dev/cargo-packager) 0.11 builds a `.deb` and an
AppImage from `Packager-linux.toml`:

    cargo install cargo-packager --version 0.11.8 --locked
    cargo build --release -p ytune-lite
    cd apps/ytune
    cargo packager --release -c Packager-linux.toml            # both formats
    cargo packager --release -c Packager-linux.toml -f deb     # only the .deb

Output goes to `target/packages/`. `binaries-dir` and `out-dir` in the config are relative to
`apps/ytune`; with a custom `CARGO_TARGET_DIR`, point them at that folder in a copy of the file (the
command-line flags do not override them). The `.deb` installs `/usr/bin/ytune-lite`, a desktop entry
and the icons, and depends on WebKitGTK 4.1 and the GStreamer plugins YouTube's audio needs. cargo-packager
names the Debian package after `product-name` (`y-tune`) and writes no Maintainer, so the release job
runs `tools/fix-deb.sh <in.deb> <out.deb>`: the package becomes `ytune-lite` with Maintainer and
Description, and `Replaces/Conflicts/Provides: y-tune` lets it upgrade an old `y-tune` install in place.
It also makes the desktop entry the handler of `ytune://` links (`MimeType=x-scheme-handler/ytune;`,
`Exec=... %u`), used by the share page's "Abrir no YTune" button. A portable copy (tar.gz, AppImage)
registers itself at startup instead: `$XDG_DATA_HOME/applications/io.github.netottt.ytune-lite.desktop`
plus `xdg-mime default`, best-effort (needs `xdg-mime` from xdg-utils).

The AppImage format downloads linuxdeploy and bundles WebKitGTK; it has not been tried yet.

## Differences from Windows

- **Title bar**: the desktop's own window decorations; Mica/Acrylic/Tabbed effects are Windows-only and
  their settings rows are hidden. "Player sem GPU" is hidden too (WebKitGTK has no safe equivalent:
  turning hardware acceleration off alone kills its web process).
- **Global shortcuts**: X11 key grabs. Defaults are Ctrl+Alt+Space / PgDn / PgUp / K, because desktops
  use Ctrl+Alt+arrows for workspaces and Ctrl+Alt+L to lock the screen. A combination is refused when
  another program holds the grab or when the desktop binds it (Cinnamon, GNOME and MATE through
  gsettings, KDE through `kglobalshortcutsrc`). In a Wayland session they are off, with a hint in
  Settings.
- **Start with the system**: `$XDG_CONFIG_HOME/autostart/io.github.netottt.ytune-lite.desktop`, started
  with `--minimized` (an AppImage entry points at the AppImage file).
- **Copy link**: GTK clipboard.
- **Updates**: the app checks the same `latest.json` and, when a newer version exists, offers to open
  the release page in the browser. There is no self-install on Linux. Installing a newer `.deb`
  while the background service runs replaces `/usr/bin/ytune-lite` under it (the package has no
  maintainer scripts that stop it): the running service keeps the old binary only while it plays;
  once idle (player off or hibernating) it notices within a minute, saves its state and stops, and
  the next start (the app, the TUI or `ytune-lite service`) runs the new version and resumes.
  Closing the app (with nobody else connected) or `ytune off` also ends it at once.

## Known limitations

- WebKitGTK publishes its own MPRIS player for the hidden page
  (`org.mpris.MediaPlayer2.org.webkit.app-….Sandboxed.instance-N`) next to YTune's
  (`org.mpris.MediaPlayer2.ytune`). WebKitGTK has no public switch for it; turning the page's
  MediaSession feature off does not remove it. Sound applets may list two players.
- Wayland: no global shortcuts; window placement of the floating player depends on the compositor.
