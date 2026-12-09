#!/bin/sh
# Builds a portable x86_64 AppImage that bundles every library it needs,
# including glibc, so it runs on old and new distributions alike.
#
# Runs as root inside an Arch Linux container (the bundling tool expects
# Arch's library layout). From the repository root:
#
#   podman run --rm -v "$PWD":/src:Z -w /src docker.io/library/archlinux:latest \
#       sh build-aux/appimage.sh
#
# The AppImage is written to dist/.
set -eu

ARCH="$(uname -m)"
# Pinned so releases are reproducible; bump deliberately.
TOOLS_REV="03ff3b547f7d5f5f0ba6939b48f0021399998011"
TOOLS="https://raw.githubusercontent.com/pkgforge-dev/Anylinux-AppImages/$TOOLS_REV/useful-tools"
APP_ID="io.github.basileferi.Bluesync"
SRC="$(pwd)"
WORK="$(mktemp -d)"

echo "Installing build dependencies..."
pacman -Syu --noconfirm --needed \
    base-devel cargo meson gettext desktop-file-utils appstream \
    gtk4 libadwaita libpulse adwaita-icon-theme \
    patchelf wget strace xorg-server-xvfb

# Smaller builds of common libraries (Mesa, etc.). Must run after the
# last pacman call, which would otherwise replace them.
wget -q --retry-connrefused --tries=30 "$TOOLS/get-debloated-pkgs.sh" -O "$WORK/get-debloated-pkgs.sh"
sh "$WORK/get-debloated-pkgs.sh" --add-common --prefer-nano

echo "Building Bluesync..."
meson setup "$WORK/build" --prefix=/usr --buildtype=release
meson compile -C "$WORK/build"
meson install -C "$WORK/build"

echo "Bundling AppImage..."
wget -q --retry-connrefused --tries=30 "$TOOLS/quick-sharun.sh" -O "$WORK/quick-sharun"
chmod +x "$WORK/quick-sharun"

VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
export VERSION
export APPDIR="$WORK/AppDir"
export OUTPATH="$SRC/dist"
export OUTNAME="Bluesync-$ARCH.AppImage"
export DESKTOP="/usr/share/applications/$APP_ID.desktop"
export ICON="/usr/share/icons/hicolor/scalable/apps/$APP_ID.svg"
export UPINFO="gh-releases-zsync|basileferi|bluesync|latest|Bluesync-$ARCH.AppImage.zsync"
export GTK_FIX_NONSENSE=1

mkdir -p "$OUTPATH"
"$WORK/quick-sharun" /usr/bin/bluesync
# The interface uses Adwaita symbolic icons, which desktops other than
# GNOME may not have.
mkdir -p "$APPDIR/share/icons"
cp -r /usr/share/icons/Adwaita "$APPDIR/share/icons/"
"$WORK/quick-sharun" --make-appimage

# Make sure the result starts.
"$WORK/quick-sharun" --test "$OUTPATH/$OUTNAME"

ls -lh "$OUTPATH"
