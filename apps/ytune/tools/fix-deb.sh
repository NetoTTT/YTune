#!/usr/bin/env bash
# Rewrites the control file of the .deb made by cargo-packager, which names the package after
# product-name ("y-tune") and leaves Maintainer out. The result is package "ytune-lite" with a
# Maintainer and a Description, and it takes over an installed "y-tune" (Replaces/Conflicts/Provides),
# so `apt install ./ytune-lite_X_amd64.deb` upgrades an old install in place.
# Usage: tools/fix-deb.sh <in.deb> <out.deb>
set -euo pipefail
in="$1"; out="$2"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
dpkg-deb -R "$in" "$work/pkg"
ctl="$work/pkg/DEBIAN/control"
# drop the fields we own, keep everything else (Version, Architecture, Depends, Installed-Size...)
grep -v -E '^(Package|Maintainer|Description|Replaces|Conflicts|Provides|Homepage):|^ ' "$ctl" > "$work/control" || true
{
  echo "Package: ytune-lite"
  cat "$work/control"
  echo "Maintainer: NetoTTT <netottt@users.noreply.github.com>"
  echo "Homepage: https://github.com/NetoTTT/YTune"
  echo "Replaces: y-tune"
  echo "Conflicts: y-tune"
  echo "Provides: y-tune"
  echo "Description: Lightweight YouTube Music player"
  echo " YTune Lite plays YouTube Music through the official web player in a hidden"
  echo " window, with a native interface, tray icon, MPRIS media keys, Discord status"
  echo " and Last.fm scrobbling."
} > "$ctl"
# ytune://play?v=ID links (share page): the desktop entry handles the scheme and gets the URL (%u)
for desk in "$work"/pkg/usr/share/applications/*.desktop; do
  [ -f "$desk" ] || continue
  sed -i -E '/^Exec=/{/%[uUfF]/!s/$/ %u/}' "$desk"
  sed -i '/^MimeType=/d' "$desk"
  echo "MimeType=x-scheme-handler/ytune;" >> "$desk"
done
dpkg-deb --root-owner-group -b "$work/pkg" "$out" >/dev/null
dpkg-deb -f "$out" Package Version Maintainer Replaces
