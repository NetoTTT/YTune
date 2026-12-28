# Install and update

Downloads are on the [homepage](https://netottt.github.io/YTune/#baixar) and the
[releases page](https://github.com/NetoTTT/YTune/releases). Both editions support Windows 10 / 11
and 64-bit Linux.

## YTune Lite

| System | Download | Notes |
| --- | --- | --- |
| Windows | `ytune-lite_<version>_x64-setup.exe` | NSIS installer. |
| Linux | `.deb` (Debian, Ubuntu, Mint) or `.tar.gz` | The `.deb` pulls the player libraries. |

YTune Lite updates itself: it checks the GitHub releases and installs signed update packages from
there. After an update a "What's new" window shows the changes once.

## YTune TUI

| System | Download | Notes |
| --- | --- | --- |
| Windows | `.zip` with `ytune-tui.exe` | Run `ytune-tui.exe --install` once. |
| Linux | `.deb` or `.tar.gz` | The `.deb` installs `ytune-tui` plus the `ytune` and `yt` aliases. |

- **Windows:** `ytune-tui --install` copies the program to `%LOCALAPPDATA%\Programs\YTune TUI` as
  `ytune.exe`, `yt.exe` (skipped when `yt` is already a command) and `ytune-tui.exe`, and adds that
  folder to your user `PATH`. Open a new terminal afterwards. The first run of a downloaded exe
  offers to do this for you. `ytune-tui --uninstall` removes the copies and the `PATH` entry.
- **Linux tarball:** extract it and run `./install.sh` (copies the binary to `~/.local/bin` and
  links `ytune` and `yt`).
- **Icon font:** `ytune-tui --install-icons` installs the YTune TUI icon font (and, on Windows, a
  Windows Terminal "YTune" profile). See [Icons](tui.md#icons).
- **Update:** `ytune update` (or `:update` in the palette) installs the newer release and starts
  again.

## Package managers

Windows, with Scoop:

```powershell
scoop bucket add ytune https://github.com/NetoTTT/scoop-ytune
scoop install ytune/ytune-tui   # terminal app
scoop install ytune/ytune       # desktop app
```

Any Linux distribution (x86_64), both apps for your user:

```sh
curl -fsSL https://netottt.github.io/YTune/install.sh | sh
```

Add `-s -- tui` or `-s -- lite` for one app, `-s -- uninstall` to remove. Run it again to update.
APT (Debian / Ubuntu / Mint) and pacman (Arch) repositories are described in the
[README](https://github.com/NetoTTT/YTune#install) and at
<https://netottt.github.io/ytune-repo/>.

## `ytune://` links

Songs shared from YTune open a share page with an "Open in YTune" button. That button uses a
`ytune://` link, which plays the song in whichever YTune app registered it last: YTune Lite
registers it on start, the TUI on `--install` (Windows) and on every start. From a terminal:
`ytune open <link>`.

## SmartScreen and antivirus warnings

New releases of small open-source projects have little download reputation, so Windows SmartScreen
or an antivirus may warn about them. The source is public and you can build it yourself. Only
download YTune from the official GitHub releases page.
