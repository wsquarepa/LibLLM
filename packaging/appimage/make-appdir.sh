#!/bin/sh
# Usage: make-appdir.sh BIN_DIR APPDIR
#
# Lays out an AppDir around the adamantine binary found in BIN_DIR. Turn it into an AppImage with
# `ARCH=<arch> appimagetool APPDIR OUTPUT.AppImage`. System libraries (graphics, windowing, fonts) are
# deliberately not bundled; docs/install.md lists what the host must provide.
set -eu

if [ "$#" -ne 2 ]; then
    echo "usage: $0 BIN_DIR APPDIR" >&2
    exit 2
fi
BIN_DIR=$1
APPDIR=$2

REPO=$(cd "$(dirname "$0")/../.." && pwd)
APP_ID=dev.wsquarepa.Adamantine
ICONS="$APPDIR/usr/share/icons/hicolor"

[ -x "$BIN_DIR/adamantine" ] || {
    echo "error: $BIN_DIR/adamantine is missing or not executable" >&2
    exit 1
}

mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$ICONS/scalable/apps" "$ICONS/256x256/apps" "$ICONS/512x512/apps"
install -m 755 "$BIN_DIR/adamantine" "$APPDIR/usr/bin/adamantine"
install -Dm644 "$REPO/crates/gui/assets/fonts/NotoSans-OFL.txt" "$APPDIR/usr/share/licenses/adamantine-chat/NotoSans-OFL.txt"
install -m 755 "$REPO/packaging/appimage/AppRun" "$APPDIR/AppRun"
install -m 644 "$REPO/packaging/linux/$APP_ID.desktop" "$APPDIR/$APP_ID.desktop"
install -m 644 "$REPO/packaging/linux/$APP_ID.desktop" "$APPDIR/usr/share/applications/$APP_ID.desktop"
install -m 644 "$REPO/packaging/icons/$APP_ID.svg" "$ICONS/scalable/apps/$APP_ID.svg"
install -m 644 "$REPO/packaging/icons/$APP_ID-256.png" "$ICONS/256x256/apps/$APP_ID.png"
install -m 644 "$REPO/packaging/icons/$APP_ID-512.png" "$ICONS/512x512/apps/$APP_ID.png"
install -m 644 "$REPO/packaging/icons/$APP_ID-512.png" "$APPDIR/$APP_ID.png"
install -m 644 "$REPO/packaging/icons/$APP_ID-512.png" "$APPDIR/.DirIcon"
