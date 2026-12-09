#!/bin/sh
# Builds Bluesync.app and Bluesync-macOS-arm64.dmg into dist/, on an Apple
# Silicon Mac with Homebrew. From the repository root:
#
#   brew install gtk4 libadwaita gettext meson pkgconf librsvg \
#       adwaita-icon-theme dylibbundler
#   sh build-aux/macos-bundle.sh
#
# The app carries every library it needs, so it runs on Macs without
# Homebrew. It is signed ad hoc, not notarized: the first time, macOS asks
# to allow it in System Settings > Privacy & Security.
set -eu

SRC="$(pwd)"
BREW="$(brew --prefix)"
WORK="$(mktemp -d)"
PREFIX="$WORK/prefix"
OUT="$SRC/dist"
APP="$OUT/Bluesync.app"
CONTENTS="$APP/Contents"
RES="$CONTENTS/Resources"
LOADERS="lib/gdk-pixbuf-2.0/2.10.0"
VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
export GETTEXT_DIR="${GETTEXT_DIR:-$BREW/opt/gettext}"

echo "Building Bluesync $VERSION..."
meson setup "$WORK/build" --prefix="$PREFIX" --buildtype=release
meson compile -C "$WORK/build"
meson install -C "$WORK/build"

echo "Creating Bluesync.app..."
rm -rf "$APP"
mkdir -p "$CONTENTS/MacOS" "$CONTENTS/Frameworks" "$RES/share/icons" \
    "$RES/share/glib-2.0" "$RES/$LOADERS/loaders"
cp "$PREFIX/bin/bluesync" "$CONTENTS/MacOS/bluesync"
sed "s/@VERSION@/$VERSION/g" build-aux/macos/Info.plist.in > "$CONTENTS/Info.plist"
cp -RL build-aux/macos/en.lproj build-aux/macos/fr.lproj "$RES/"

# Translations: Bluesync's own, plus GTK's and libadwaita's.
cp -RL "$PREFIX/share/locale" "$RES/share/"
for lang in $(grep -v '^#' po/LINGUAS); do
    for domain in gtk40 libadwaita; do
        mo="$BREW/share/locale/$lang/LC_MESSAGES/$domain.mo"
        if [ -f "$mo" ]; then
            cp "$mo" "$RES/share/locale/$lang/LC_MESSAGES/"
        fi
    done
done

# Icons: the app icon and the Adwaita symbolic icons of the interface.
cp -RL "$PREFIX/share/icons/hicolor" "$RES/share/icons/"
cp "$BREW/share/icons/hicolor/index.theme" "$RES/share/icons/hicolor/"
cp -RL "$BREW/share/icons/Adwaita" "$RES/share/icons/"
gtk4-update-icon-cache -q -t -f "$RES/share/icons/hicolor"
gtk4-update-icon-cache -q -t -f "$RES/share/icons/Adwaita"

# GSettings schemas GTK looks up.
cp -RL "$BREW/share/glib-2.0/schemas" "$RES/share/glib-2.0/"
glib-compile-schemas "$RES/share/glib-2.0/schemas"

# The SVG image loader, for the icons. Its cache lists absolute paths, so
# store a template that Bluesync fills in at startup.
svg_loader="$(find "$BREW/lib/gdk-pixbuf-2.0" "$BREW/opt/librsvg/lib" \
    -name '*pixbufloader*svg*.so' 2>/dev/null | head -n 1)"
if [ -z "$svg_loader" ]; then
    echo "error: the librsvg image loader was not found" >&2
    exit 1
fi
cp "$svg_loader" "$RES/$LOADERS/loaders/"
# The loader's own install name still points to Homebrew.
for loader in "$RES/$LOADERS/loaders/"*.so; do
    chmod u+w "$loader"
    install_name_tool -id "@loader_path/$(basename "$loader")" "$loader"
done
gdk-pixbuf-query-loaders "$RES/$LOADERS/loaders/"*.so \
    | sed "s|$RES|@RESOURCES@|g" > "$RES/$LOADERS/loaders.cache.in"

# App icon.
iconset="$WORK/Bluesync.iconset"
mkdir -p "$iconset"
svg="data/icons/hicolor/scalable/apps/io.github.basileferi.Bluesync.svg"
for size in 16 32 128 256 512; do
    rsvg-convert -w $size -h $size "$svg" -o "$iconset/icon_${size}x${size}.png"
    rsvg-convert -w $((size * 2)) -h $((size * 2)) "$svg" \
        -o "$iconset/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$iconset" -o "$RES/Bluesync.icns"

echo "Bundling libraries..."
set -- -x "$CONTENTS/MacOS/bluesync"
for loader in "$RES/$LOADERS/loaders/"*.so; do
    set -- "$@" -x "$loader"
done
for dir in "$BREW/lib" "$BREW"/opt/*/lib; do
    set -- "$@" -s "$dir"
done
dylibbundler -of -cd -b -ns "$@" -d "$CONTENTS/Frameworks/" \
    -p @executable_path/../Frameworks/ < /dev/null

# Nothing may still point to Homebrew, which the user's Mac may not have.
leaks="$(find "$CONTENTS" -type f \( -perm -u+x -o -name '*.dylib' -o -name '*.so' \) \
    -exec otool -L {} \; | grep "$BREW" || true)"
if [ -n "$leaks" ]; then
    echo "error: libraries still linked from Homebrew:" >&2
    echo "$leaks" >&2
    exit 1
fi

# The bundle must hold real files, not links into Homebrew.
dangling="$(find "$APP" -type l ! -exec test -e {} \; -print)"
if [ -n "$dangling" ]; then
    echo "error: broken links in the bundle:" >&2
    echo "$dangling" >&2
    exit 1
fi

echo "Signing..."
find "$CONTENTS/Frameworks" "$RES/$LOADERS/loaders" -type f \
    -exec codesign --force --sign - {} \;
codesign --force --sign - "$APP"
codesign --verify --strict --verbose=2 "$APP"

echo "Checking that the app starts..."
"$CONTENTS/MacOS/bluesync" --help > /dev/null

echo "Creating the disk image..."
stage="$WORK/dmg"
mkdir -p "$stage"
ditto "$APP" "$stage/Bluesync.app"
ln -s /Applications "$stage/Applications"
rm -f "$OUT/Bluesync-macOS-arm64.dmg"
hdiutil create -volname Bluesync -srcfolder "$stage" -ov -format UDZO \
    "$OUT/Bluesync-macOS-arm64.dmg"

ls -lh "$OUT"
