#!/bin/sh
# YTune installer for Linux (x86_64), for the current user:
#   curl -fsSL https://netottt.github.io/YTune/install.sh | sh                 # both apps
#   curl -fsSL https://netottt.github.io/YTune/install.sh | sh -s -- tui       # only YTune TUI
#   curl -fsSL https://netottt.github.io/YTune/install.sh | sh -s -- lite      # only YTune (desktop)
#   curl -fsSL https://netottt.github.io/YTune/install.sh | sh -s -- uninstall
# Installs the player's system libraries with your package manager (asks for sudo; skip with
# --no-deps), downloads the latest releases from GitHub and installs them under ~/.local
# (binaries in ~/.local/bin, the desktop app's menu entry and icons in ~/.local/share).
# Nothing else is touched. Run it again to update.
set -eu

REPO="NetoTTT/YTune"
BIN="$HOME/.local/bin"
SHARE="$HOME/.local/share"

say() { printf '\033[1;35m==>\033[0m %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

want_tui=0 want_lite=0 deps=1 uninstall=0
for a in "$@"; do
    case "$a" in
        tui) want_tui=1 ;;
        lite | desktop) want_lite=1 ;;
        all) want_tui=1 want_lite=1 ;;
        uninstall) uninstall=1 ;;
        --no-deps) deps=0 ;;
        -h | --help) sed -n '2,10p' "$0" 2>/dev/null || true; exit 0 ;;
        *) die "unknown option '$a' (tui, lite, all, uninstall, --no-deps)" ;;
    esac
done
[ $want_tui = 1 ] || [ $want_lite = 1 ] || { want_tui=1; want_lite=1; }

if [ $uninstall = 1 ]; then
    if [ $want_tui = 1 ]; then
        for f in ytune-tui ytune yt; do
            # only our own links / binary
            if [ "$f" = ytune-tui ] || [ "$(readlink "$BIN/$f" 2>/dev/null)" = ytune-tui ]; then rm -f "$BIN/$f"; fi
        done
        say "YTune TUI removed"
    fi
    if [ $want_lite = 1 ]; then
        rm -f "$BIN/ytune-lite" "$SHARE/applications/ytune-lite.desktop"
        for s in 32x32 128x128 256x256; do rm -f "$SHARE/icons/hicolor/$s/apps/ytune-lite.png"; done
        say "YTune (desktop) removed"
    fi
    say "your settings and sign-in stay in ~/.local/share/io.github.netottt.ytune-lite (delete it to remove them)"
    exit 0
fi

[ "$(uname -s)" = "Linux" ] || die "this installer is for Linux (Windows: see the releases page)"
[ "$(uname -m)" = "x86_64" ] || die "only x86_64 builds exist for now"
command -v curl >/dev/null || die "curl is needed"
command -v tar >/dev/null || die "tar is needed"

if [ $deps = 1 ]; then
    SUDO=""
    [ "$(id -u)" -eq 0 ] || SUDO="sudo"
    # the player (WebKitGTK), audio codecs (GStreamer); the desktop app also uses the tray (AppIndicator)
    if command -v apt-get >/dev/null; then
        say "installing libraries (apt)"
        pk="libwebkit2gtk-4.1-0 libgtk-3-0 gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav"
        # ALSA (the TUI's local songs): renamed in Debian 13 / Ubuntu 24.04
        if apt-cache show libasound2t64 >/dev/null 2>&1; then pk="$pk libasound2t64"; else pk="$pk libasound2"; fi
        [ $want_lite = 1 ] && pk="$pk libayatana-appindicator3-1"
        $SUDO apt-get install -y $pk
    elif command -v dnf >/dev/null; then
        say "installing libraries (dnf)"
        pk="webkit2gtk4.1 gtk3 gstreamer1-plugins-good gstreamer1-plugins-bad-free gstreamer1-plugin-libav alsa-lib"
        [ $want_lite = 1 ] && pk="$pk libayatana-appindicator-gtk3"
        $SUDO dnf install -y $pk
    elif command -v pacman >/dev/null; then
        say "installing libraries (pacman)"
        pk="webkit2gtk-4.1 gtk3 gst-plugins-good gst-plugins-bad gst-libav alsa-lib"
        [ $want_lite = 1 ] && pk="$pk libayatana-appindicator"
        $SUDO pacman -S --needed --noconfirm $pk
    elif command -v zypper >/dev/null; then
        say "installing libraries (zypper)"
        pk="libwebkit2gtk-4_1-0 gtk3 gstreamer-plugins-good gstreamer-plugins-bad gstreamer-plugins-libav libasound2"
        [ $want_lite = 1 ] && pk="$pk libayatana-appindicator3-1"
        $SUDO zypper --non-interactive install $pk
    else
        say "unknown package manager: install WebKitGTK 4.1, GTK 3 and the GStreamer good/bad/libav plugins yourself"
    fi
fi

# the latest versions, written in by the site build (site/build.mjs); the GitHub API (rate
# limited) only when they weren't
TUI_VERSION="__TUI_VERSION__"
LITE_VERSION="__YTUNE_VERSION__"
releases=""
latest() {
    case "$1" in tui) v="$TUI_VERSION" ;; *) v="$LITE_VERSION" ;; esac
    case "$v" in __*) ;; *) printf '%s' "$v"; return ;; esac
    [ -n "$releases" ] || releases=$(curl -fsSL "https://api.github.com/repos/$REPO/releases?per_page=40") || die "could not reach GitHub (API limit? try again later)"
    printf '%s' "$releases" | grep -o "\"tag_name\": *\"$1-v[^\"]*\"" | head -n1 | sed "s/.*\"$1-v\([^\"]*\)\"/\1/"
}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$BIN"

# downloads release asset $2 of tag $1 into $tmp and unpacks it; 1 when it isn't there
fetch() {
    url="${YTUNE_ASSETS:-https://github.com/$REPO/releases/download/$1}/$2"
    case "$url" in
        http*) curl -fsSL "$url" -o "$tmp/$2" 2>/dev/null || return 1 ;;
        *) cp "$url" "$tmp/$2" 2>/dev/null || return 1 ;;
    esac
    tar -xzf "$tmp/$2" -C "$tmp"
}

if [ $want_tui = 1 ]; then
    v=$(latest tui)
    [ -n "$v" ] || die "no YTune TUI release found"
    d="ytune-tui_${v}_linux_x86_64"
    say "installing YTune TUI $v"
    fetch "tui-v$v" "$d.tar.gz" || die "download failed: $d.tar.gz"
    install -m755 "$tmp/$d/ytune-tui" "$BIN/ytune-tui"
    ln -sf ytune-tui "$BIN/ytune"
    if command -v yt >/dev/null 2>&1 && [ "$(command -v yt)" != "$BIN/yt" ]; then
        say "skipped the 'yt' command: $(command -v yt) already uses that name"
    else
        ln -sf ytune-tui "$BIN/yt"
    fi
fi

if [ $want_lite = 1 ]; then
    v=$(latest lite)
    [ -n "$v" ] || die "no YTune release found"
    d="ytune-lite_${v}_linux_x86_64"
    say "installing YTune (desktop) $v"
    if fetch "lite-v$v" "$d.tar.gz"; then
        install -m755 "$tmp/$d/usr/bin/ytune-lite" "$BIN/ytune-lite"
        for s in 32x32 128x128 256x256; do
            f="$tmp/$d/usr/share/icons/hicolor/$s/apps/ytune-lite.png"
            [ -f "$f" ] && install -Dm644 "$f" "$SHARE/icons/hicolor/$s/apps/ytune-lite.png"
        done
        # the menu entry, pointing at the binary in ~/.local/bin
        mkdir -p "$SHARE/applications"
        sed "s|^Exec=.*|Exec=$BIN/ytune-lite|" "$tmp/$d/usr/share/applications/ytune-lite.desktop" > "$SHARE/applications/ytune-lite.desktop"
        command -v update-desktop-database >/dev/null && update-desktop-database -q "$SHARE/applications" 2>/dev/null || true
        command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "$SHARE/icons/hicolor" 2>/dev/null || true
    else
        say "YTune $v has no Linux tarball yet (it arrives with the next release); on Debian/Ubuntu/Mint use the .deb"
        [ $want_tui = 1 ] || exit 1
    fi
fi

say "done: $( [ $want_tui = 1 ] && printf 'ytune (terminal) ' )$( [ $want_lite = 1 ] && [ -x "$BIN/ytune-lite" ] && printf 'YTune in your app menu' )"
case ":$PATH:" in *":$BIN:"*) ;; *) say "add $BIN to your PATH, e.g.: echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.bashrc" ;; esac
