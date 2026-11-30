#!/bin/sh
# Installs Chippy's file-type icons and music mime types, and the desktop
# entry and app icon, for the current user (into ~/.local/share), or for
# everyone when run as root with PREFIX=/usr.  Run it from the unpacked
# release folder.   Usage: ./install.sh   [or PREFIX=/usr sudo ./install.sh]
set -e
here=$(cd "$(dirname "$0")" && pwd)
if [ -n "$PREFIX" ]; then share="$PREFIX/share"; else share="${XDG_DATA_HOME:-$HOME/.local/share}"; fi
mkdir -p "$share/mime/packages" "$share/applications" "$share/icons/hicolor/scalable/apps"
cp "$here/chippy-music.xml" "$share/mime/packages/"
# older versions had an icon per extension
rm -f "$share/icons/hicolor/scalable/mimetypes/chippy-"*.svg
cp -r "$here/icons/." "$share/icons/"
cp "$here/chippy.desktop" "$share/applications/"
[ -f "$here/chippy-icon.svg" ] && cp "$here/chippy-icon.svg" "$share/icons/hicolor/scalable/apps/chippy.svg"
command -v update-mime-database >/dev/null && update-mime-database "$share/mime"
command -v update-desktop-database >/dev/null && update-desktop-database "$share/applications" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t -f "$share/icons/hicolor" 2>/dev/null || true
echo "Installed into $share"
