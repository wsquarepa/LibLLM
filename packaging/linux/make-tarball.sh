#!/bin/sh
# Usage: make-tarball.sh VERSION TARGET BIN_DIR OUT_DIR
#
# Assembles OUT_DIR/adamantine-VERSION-TARGET.tar.gz from the repository's packaging files and the
# admc and adamantine binaries found in BIN_DIR. Requires GNU tar.
set -eu

if [ "$#" -ne 4 ]; then
    echo "usage: $0 VERSION TARGET BIN_DIR OUT_DIR" >&2
    exit 2
fi
VERSION=$1
TARGET=$2
BIN_DIR=$3
OUT_DIR=$4

REPO=$(cd "$(dirname "$0")/../.." && pwd)
APP_ID=dev.wsquarepa.Adamantine
NAME="adamantine-$VERSION-$TARGET"

for binary in admc adamantine; do
    [ -x "$BIN_DIR/$binary" ] || {
        echo "error: $BIN_DIR/$binary is missing or not executable" >&2
        exit 1
    }
done

STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
PKG="$STAGE/$NAME"
ICONS="$PKG/share/icons/hicolor"

mkdir -p "$PKG/share/applications" "$ICONS/scalable/apps" "$ICONS/256x256/apps" "$ICONS/512x512/apps"
install -m 755 "$BIN_DIR/admc" "$BIN_DIR/adamantine" "$PKG/"
install -m 755 "$REPO/packaging/linux/install.sh" "$PKG/install.sh"
install -m 644 "$REPO/packaging/linux/$APP_ID.desktop" "$PKG/share/applications/$APP_ID.desktop"
install -m 644 "$REPO/packaging/icons/$APP_ID.svg" "$ICONS/scalable/apps/$APP_ID.svg"
install -m 644 "$REPO/packaging/icons/$APP_ID-256.png" "$ICONS/256x256/apps/$APP_ID.png"
install -m 644 "$REPO/packaging/icons/$APP_ID-512.png" "$ICONS/512x512/apps/$APP_ID.png"
install -m 644 "$REPO/LICENSE" "$REPO/README.md" "$PKG/"
install -m 644 "$REPO/packaging/linux/$APP_ID.policy" "$PKG/"
install -m 644 "$REPO/crates/gui/assets/fonts/NotoSans-OFL.txt" "$PKG/"

mkdir -p "$OUT_DIR"
tar --owner=0 --group=0 --sort=name -C "$STAGE" -czf "$OUT_DIR/$NAME.tar.gz" "$NAME"
echo "$OUT_DIR/$NAME.tar.gz"
