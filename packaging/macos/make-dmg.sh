#!/bin/sh
# Usage: make-dmg.sh VERSION TARGET BIN_DIR OUT_DIR
#
# macOS only (needs sips, iconutil and hdiutil). Builds OUT_DIR/Adamantine_Chat-VERSION-TARGET.dmg
# holding "Adamantine Chat.app" and admc. Nothing is signed or notarized.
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

for binary in admc adamantine; do
    [ -x "$BIN_DIR/$binary" ] || {
        echo "error: $BIN_DIR/$binary is missing or not executable" >&2
        exit 1
    }
done

STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
DMG_ROOT="$STAGE/dmg"
APP="$DMG_ROOT/Adamantine Chat.app"
ICONSET="$STAGE/Adamantine.iconset"

make_icns() {
    mkdir -p "$ICONSET"
    for size in 16 32 128 256; do
        sips -z "$size" "$size" "$REPO/packaging/icons/$APP_ID-512.png" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
    done
    for pair in 16:32 32:64 128:256 256:512; do
        base=${pair%%:*}
        double=${pair##*:}
        sips -z "$double" "$double" "$REPO/packaging/icons/$APP_ID-512.png" --out "$ICONSET/icon_${base}x${base}@2x.png" >/dev/null
    done
    cp "$REPO/packaging/icons/$APP_ID-512.png" "$ICONSET/icon_512x512.png"
    iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/Adamantine.icns"
}

mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
install -m 755 "$BIN_DIR/adamantine" "$APP/Contents/MacOS/adamantine"
install -m 644 "$REPO/crates/gui/assets/fonts/NotoSans-OFL.txt" "$APP/Contents/Resources/"
sed "s/@VERSION@/$VERSION/g" "$REPO/packaging/macos/Info.plist" >"$APP/Contents/Info.plist"
make_icns
install -m 755 "$BIN_DIR/admc" "$DMG_ROOT/admc"
ln -s /Applications "$DMG_ROOT/Applications"

mkdir -p "$OUT_DIR"
# hdiutil's own estimate for -srcfolder can leave the image too small for its files. The spare room
# is empty and compresses away.
FILES_MB=$(du -sm "$DMG_ROOT" | cut -f1)
IMAGE_MB=$((FILES_MB * 5 / 4 + 64))
echo "disk image: $FILES_MB MB of files in an image of $IMAGE_MB MB"
df -h "$STAGE" "$OUT_DIR"
hdiutil create -volname "Adamantine Chat" -srcfolder "$DMG_ROOT" -size "${IMAGE_MB}m" -ov -format UDZO \
    "$OUT_DIR/Adamantine_Chat-$VERSION-$TARGET.dmg"
