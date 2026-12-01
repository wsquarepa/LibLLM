#!/bin/sh
# User-level installer shipped inside the Linux tarball. Never needs root.
#
#   ./install.sh              install admc and adamantine under ~/.local
#   ./install.sh --uninstall  remove everything this script installed
#
# Binaries go to ~/.local/bin. The desktop entry and icons go under $XDG_DATA_HOME (default
# ~/.local/share).
#
# Each installed path is recorded in a manifest, and --uninstall removes only those paths. The
# manifest holds no checksums, because `admc update` replaces admc in place: a recorded file is
# removed even if something else has overwritten it since.
set -eu

APP_ID=dev.wsquarepa.Adamantine
BINARIES="admc adamantine"
ICON_SIZES="scalable 256x256 512x512"

SRC=$(cd "$(dirname "$0")" && pwd)

resolve_dirs() {
    if [ -z "${HOME:-}" ]; then
        echo "error: HOME is not set" >&2
        exit 1
    fi
    BIN_DIR="$HOME/.local/bin"
    case "${XDG_DATA_HOME:-}" in
        /*) DATA_DIR=$XDG_DATA_HOME ;;
        *) DATA_DIR="$HOME/.local/share" ;;
    esac
    DESKTOP_FILE="$DATA_DIR/applications/$APP_ID.desktop"
    FONT_LICENSE="$DATA_DIR/licenses/adamantine-chat/NotoSans-OFL.txt"
    MANIFEST="$DATA_DIR/adamantine-chat/install-manifest"
}

record_installed() {
    grep -qxF -e "$1" "$MANIFEST" || printf '%s\n' "$1" >>"$MANIFEST"
}

install_file() {
    install -m "$1" "$2" "$3"
    record_installed "$3"
}

icon_file() {
    case "$1" in
        scalable) echo "$DATA_DIR/icons/hicolor/scalable/apps/$APP_ID.svg" ;;
        *) echo "$DATA_DIR/icons/hicolor/$1/apps/$APP_ID.png" ;;
    esac
}

source_icon() {
    case "$1" in
        scalable) echo "$SRC/share/icons/hicolor/scalable/apps/$APP_ID.svg" ;;
        *) echo "$SRC/share/icons/hicolor/$1/apps/$APP_ID.png" ;;
    esac
}

require_source_files() {
    for binary in $BINARIES; do
        [ -f "$SRC/$binary" ] || {
            echo "error: $SRC/$binary not found; run install.sh from the extracted tarball" >&2
            exit 1
        }
    done
    [ -f "$SRC/share/applications/$APP_ID.desktop" ] || {
        echo "error: desktop entry missing from $SRC/share/applications" >&2
        exit 1
    }
    [ -f "$SRC/NotoSans-OFL.txt" ] || {
        echo "error: Noto Sans license missing from $SRC" >&2
        exit 1
    }
}

# The launcher resolves a bare Exec name through its own PATH, which often lacks ~/.local/bin, so the
# installed entry points at the absolute path. Exec values are quoted, so those characters need escaping
# that this installer does not attempt.
write_desktop_entry() {
    case "$BIN_DIR" in
        *[\"\\\$\`]*)
            echo "error: HOME contains a character that cannot be used in a desktop entry Exec line: $BIN_DIR" >&2
            exit 1
            ;;
    esac
    mkdir -p "$(dirname "$DESKTOP_FILE")"
    while IFS= read -r line; do
        case "$line" in
            Exec=*) printf 'Exec="%s/adamantine"\n' "$BIN_DIR" ;;
            *) printf '%s\n' "$line" ;;
        esac
    done <"$SRC/share/applications/$APP_ID.desktop" >"$DESKTOP_FILE"
}

rmdir_if_empty() {
    if [ -d "$1" ] && [ -z "$(ls -A "$1")" ]; then
        rmdir "$1"
    fi
}

refresh_caches() {
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$DATA_DIR/applications" ||
            echo "warning: update-desktop-database failed; the launcher may need a restart" >&2
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache --force --ignore-theme-index "$DATA_DIR/icons/hicolor" ||
            echo "warning: gtk-update-icon-cache failed; icons may appear after the next login" >&2
    fi
}

install_all() {
    require_source_files
    mkdir -p "$BIN_DIR" "$(dirname "$MANIFEST")"
    # Entries from an earlier install are kept, so files a newer package no longer ships stay removable.
    touch "$MANIFEST"
    for binary in $BINARIES; do
        install_file 755 "$SRC/$binary" "$BIN_DIR/$binary"
    done
    write_desktop_entry
    record_installed "$DESKTOP_FILE"
    mkdir -p "$(dirname "$FONT_LICENSE")"
    install_file 644 "$SRC/NotoSans-OFL.txt" "$FONT_LICENSE"
    for size in $ICON_SIZES; do
        mkdir -p "$(dirname "$(icon_file "$size")")"
        install_file 644 "$(source_icon "$size")" "$(icon_file "$size")"
    done
    refresh_caches
    echo "Installed admc and adamantine to $BIN_DIR"
    echo "Installed the desktop entry and icons under $DATA_DIR"
    case ":$PATH:" in
        *":$BIN_DIR:"*) ;;
        *) echo "Add $BIN_DIR to your PATH to run admc from a terminal." ;;
    esac
}

uninstall_all() {
    if [ ! -f "$MANIFEST" ]; then
        echo "Nothing removed: no install manifest at $MANIFEST"
        echo "If this installer was run with a different XDG_DATA_HOME, set it to the same value."
        return
    fi
    while IFS= read -r path; do
        case "$path" in
            /*) rm -f -- "$path" ;;
            *)
                echo "error: $MANIFEST has an entry that is not an absolute path: $path" >&2
                exit 1
                ;;
        esac
    done <"$MANIFEST"
    rm -f "$MANIFEST"
    rmdir_if_empty "$(dirname "$MANIFEST")"
    rmdir_if_empty "$(dirname "$FONT_LICENSE")"
    refresh_caches
    echo "Removed admc, adamantine, the desktop entry, the icons and the Noto Sans license"
}

resolve_dirs
case "${1:-}" in
    "") install_all ;;
    --uninstall) uninstall_all ;;
    *)
        echo "usage: $0 [--uninstall]" >&2
        exit 2
        ;;
esac
