#!/bin/sh
# Usage: install-build-deps.sh [--appimage]
#
# Installs the Debian and Ubuntu packages that building the workspace on Linux needs, and is the only
# place CI keeps that list (docs/install.md names the same packages). The set is the smallest that lets
# clippy, the tests and both release binaries build on a stock Ubuntu image: pkg-config and fontconfig
# for the font stack, xcb and xkbcommon for the windowing link. Wayland, Vulkan and ALSA are loaded at
# run time or not used, so their development packages are not needed. --appimage adds `file`, which
# appimagetool requires.
set -eu

PACKAGES="pkg-config libfontconfig-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev"

case "${1-}" in
"") ;;
--appimage) PACKAGES="$PACKAGES file" ;;
*)
    echo "usage: $0 [--appimage]" >&2
    exit 2
    ;;
esac

sudo apt-get update
# shellcheck disable=SC2086
sudo apt-get install -y --no-install-recommends $PACKAGES
