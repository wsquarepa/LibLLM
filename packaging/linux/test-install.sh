#!/bin/sh
# Builds the Linux tarball from stub binaries, then checks the user installer in a throwaway HOME:
# install, XDG_DATA_HOME handling, cache-tool tolerance, idempotence and manifest-driven uninstall.
set -eu

HERE=$(cd "$(dirname "$0")" && pwd)
VERSION=0.0.0-test
TARGET=x86_64-unknown-linux-gnu
APP_ID=dev.wsquarepa.Adamantine

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

assert_file() {
    [ -f "$1" ] || fail "missing file $1"
}

assert_absent() {
    [ ! -e "$1" ] || fail "still present: $1"
}

stage_tarball() {
    mkdir -p "$WORK/bin" "$WORK/dist" "$WORK/unpacked"
    printf '#!/bin/sh\necho admc-stub\n' >"$WORK/bin/admc"
    printf '#!/bin/sh\necho adamantine-stub\n' >"$WORK/bin/adamantine"
    chmod +x "$WORK/bin/admc" "$WORK/bin/adamantine"
    "$HERE/make-tarball.sh" "$VERSION" "$TARGET" "$WORK/bin" "$WORK/dist"  >/dev/null
    tar -xzf "$WORK/dist/adamantine-$VERSION-$TARGET.tar.gz" -C "$WORK/unpacked"
    PKG="$WORK/unpacked/adamantine-$VERSION-$TARGET"
}

check_tarball_contents() {
    for f in admc adamantine install.sh LICENSE NotoSans-OFL.txt README.md "$APP_ID.policy" \
        "share/applications/$APP_ID.desktop" \
        "share/icons/hicolor/scalable/apps/$APP_ID.svg" \
        "share/icons/hicolor/256x256/apps/$APP_ID.png" \
        "share/icons/hicolor/512x512/apps/$APP_ID.png"; do
        assert_file "$PKG/$f"
    done
    [ -x "$PKG/install.sh" ] || fail "install.sh is not executable"
}

check_installed_tree() {
    data=$1
    bin=$2
    [ -x "$bin/admc" ] || fail "admc not installed in $bin"
    [ -x "$bin/adamantine" ] || fail "adamantine not installed in $bin"
    assert_file "$data/applications/$APP_ID.desktop"
    cmp "$PKG/NotoSans-OFL.txt" "$data/licenses/adamantine-chat/NotoSans-OFL.txt" ||
        fail "Noto Sans license was not installed"
    assert_file "$data/icons/hicolor/scalable/apps/$APP_ID.svg"
    assert_file "$data/icons/hicolor/256x256/apps/$APP_ID.png"
    assert_file "$data/icons/hicolor/512x512/apps/$APP_ID.png"
    grep -qx "Exec=\"$bin/adamantine\"" "$data/applications/$APP_ID.desktop" ||
        fail "desktop Exec does not point at $bin/adamantine"
}

check_default_home_install() {
    home="$WORK/home-default"
    mkdir -p "$home"
    env -i HOME="$home" PATH="/usr/bin:/bin" "$PKG/install.sh" >"$WORK/install.log" 2>&1 ||
        fail "install failed: $(cat "$WORK/install.log")"
    check_installed_tree "$home/.local/share" "$home/.local/bin"
    env -i HOME="$home" PATH="/usr/bin:/bin" "$PKG/install.sh" >/dev/null 2>&1 ||
        fail "second install (idempotence) failed"
    [ -z "$(sort "$home/.local/share/adamantine-chat/install-manifest" | uniq -d)" ] ||
        fail "reinstall duplicated manifest entries"
    env -i HOME="$home" PATH="/usr/bin:/bin" "$PKG/install.sh" --uninstall >"$WORK/uninstall.log" 2>&1 ||
        fail "uninstall failed: $(cat "$WORK/uninstall.log")"
    grep -q "Noto Sans license" "$WORK/uninstall.log" || fail "uninstall did not mention the license"
    for f in "$home/.local/bin/admc" "$home/.local/bin/adamantine" \
        "$home/.local/share/applications/$APP_ID.desktop" \
        "$home/.local/share/licenses/adamantine-chat" \
        "$home/.local/share/icons/hicolor/scalable/apps/$APP_ID.svg" \
        "$home/.local/share/icons/hicolor/256x256/apps/$APP_ID.png" \
        "$home/.local/share/icons/hicolor/512x512/apps/$APP_ID.png" \
        "$home/.local/share/adamantine-chat"; do
        assert_absent "$f"
    done
    env -i HOME="$home" PATH="/usr/bin:/bin" "$PKG/install.sh" --uninstall >/dev/null 2>&1 ||
        fail "uninstall of an absent install must succeed"
}

# The repository-root install.sh also puts admc in ~/.local/bin.
check_uninstall_keeps_files_it_did_not_install() {
    home="$WORK/home-cli-only"
    mkdir -p "$home/.local/bin"
    printf '#!/bin/sh\necho cli-installer-admc\n' >"$home/.local/bin/admc"
    env -i HOME="$home" PATH="/usr/bin:/bin" "$PKG/install.sh" --uninstall >"$WORK/uninstall.log" 2>&1 ||
        fail "uninstall without a manifest failed: $(cat "$WORK/uninstall.log")"
    assert_file "$home/.local/bin/admc"
    grep -q "Nothing removed" "$WORK/uninstall.log" || fail "uninstall did not say it removed nothing"
}

check_uninstall_removes_only_manifest_entries() {
    home="$WORK/home-manifest"
    mkdir -p "$home"
    env -i HOME="$home" PATH="/usr/bin:/bin" "$PKG/install.sh" >/dev/null 2>&1 ||
        fail "install failed"
    manifest="$home/.local/share/adamantine-chat/install-manifest"
    grep -vxF -e "$home/.local/bin/admc" "$manifest" >"$WORK/manifest.trimmed"
    cp "$WORK/manifest.trimmed" "$manifest"
    env -i HOME="$home" PATH="/usr/bin:/bin" "$PKG/install.sh" --uninstall >/dev/null 2>&1 ||
        fail "uninstall failed"
    assert_file "$home/.local/bin/admc"
    assert_absent "$home/.local/bin/adamantine"
}

check_xdg_data_home() {
    home="$WORK/home-xdg"
    xdg="$WORK/custom data"
    mkdir -p "$home"
    env -i HOME="$home" XDG_DATA_HOME="$xdg" PATH="/usr/bin:/bin" "$PKG/install.sh" >/dev/null 2>&1 ||
        fail "install with XDG_DATA_HOME failed"
    check_installed_tree "$xdg" "$home/.local/bin"
    [ ! -e "$home/.local/share" ] || fail "XDG_DATA_HOME was ignored"
}

check_cache_tools_run_when_present() {
    home="$WORK/home-caches"
    stubs="$WORK/stubs"
    mkdir -p "$home" "$stubs"
    for tool in update-desktop-database gtk-update-icon-cache; do
        printf '#!/bin/sh\necho "$0 $*" >>"%s/cache.log"\n' "$WORK" >"$stubs/$tool"
        chmod +x "$stubs/$tool"
    done
    env -i HOME="$home" PATH="$stubs:/usr/bin:/bin" "$PKG/install.sh" >/dev/null 2>&1 ||
        fail "install with cache tools failed"
    grep -q update-desktop-database "$WORK/cache.log" || fail "update-desktop-database was not run"
    grep -q gtk-update-icon-cache "$WORK/cache.log" || fail "gtk-update-icon-cache was not run"
}

check_desktop_entry_valid() {
    if command -v desktop-file-validate >/dev/null 2>&1; then
        desktop-file-validate --no-hints "$PKG/share/applications/$APP_ID.desktop" || fail "desktop entry is invalid"
    fi
}

check_missing_home_is_an_error() {
    if env -i PATH="/usr/bin:/bin" "$PKG/install.sh" >/dev/null 2>&1; then
        fail "install without HOME must fail"
    fi
}

stage_tarball
check_tarball_contents
check_desktop_entry_valid
check_default_home_install
check_uninstall_keeps_files_it_did_not_install
check_uninstall_removes_only_manifest_entries
check_xdg_data_home
check_cache_tools_run_when_present
check_missing_home_is_an_error
echo "packaging install checks passed"
