#!/bin/sh
# Builds Bluesync-x86_64.flatpak, a single-file bundle, into dist/.
#
# Needs flatpak and flatpak-builder. The GNOME SDK and the Rust extension
# are installed from Flathub for the current user if missing.
set -eu

APP_ID="io.github.basileferi.Bluesync"
MANIFEST="build-aux/$APP_ID.json"
WORK="${FLATPAK_WORK_DIR:-.flatpak-work}"

flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo

flatpak-builder --user --install-deps-from=flathub --disable-rofiles-fuse \
    --force-clean --repo="$WORK/repo" "$WORK/build" "$MANIFEST"

mkdir -p dist
flatpak build-bundle "$WORK/repo" dist/Bluesync-x86_64.flatpak "$APP_ID" \
    --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo
ls -lh dist/Bluesync-x86_64.flatpak
