#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$REPO_ROOT/Cargo.toml" | head -n 1)"
ARCH="$(uname -m)"
BIN_SRC="${1:-$REPO_ROOT/target/release/kino}"
DIST_DIR="$REPO_ROOT/dist"
APP_DIR="$DIST_DIR/Kino.app"
CONTENTS="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS/MacOS"
RES_DIR="$CONTENTS/Resources"
FW_DIR="$CONTENTS/Frameworks"

if [[ ! -x "$BIN_SRC" ]]; then
    echo "Binary not found at $BIN_SRC. Run 'cargo build --release' first." >&2
    exit 1
fi

rm -rf "$APP_DIR"
mkdir -p "$MACOS_DIR" "$RES_DIR" "$FW_DIR"

cp "$BIN_SRC" "$MACOS_DIR/kino"
chmod +x "$MACOS_DIR/kino"
sed "s/@VERSION@/$VERSION/g" "$SCRIPT_DIR/Info.plist" > "$CONTENTS/Info.plist"

# Build .icns from assets/kino-icon.png using native macOS tools
ICONSET="$(mktemp -d)/kino.iconset"
mkdir -p "$ICONSET"
for sz in 16 32 128 256 512; do
    sips -z "$sz" "$sz" "$REPO_ROOT/assets/kino-icon.png" --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -z "$sz2" "$sz2" "$REPO_ROOT/assets/kino-icon.png" --out "$ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$RES_DIR/kino.icns"
rm -rf "$(dirname "$ICONSET")"

# Recursively bundle non-system dylibs (FFmpeg and its dependencies)
bundle_deps() {
    local target="$1"
    local deps
    deps="$(otool -L "$target" | tail -n +2 | awk '{print $1}')"
    for dep in $deps; do
        case "$dep" in
            /System/*|/usr/lib/*|@*) continue ;;
        esac
        if [[ ! -f "$dep" ]]; then
            continue
        fi
        local base
        base="$(basename "$dep")"
        local dest="$FW_DIR/$base"
        if [[ ! -f "$dest" ]]; then
            cp -L "$dep" "$dest"
            chmod 644 "$dest"
            install_name_tool -id "@executable_path/../Frameworks/$base" "$dest"
            bundle_deps "$dest"
        fi
        install_name_tool -change "$dep" "@executable_path/../Frameworks/$base" "$target"
    done
}

bundle_deps "$MACOS_DIR/kino"

# Ad-hoc sign the bundle so macOS accepts the rewritten binaries
codesign --force --deep --sign - "$APP_DIR"

DMG_PATH="$DIST_DIR/Kino-${VERSION}-macos-${ARCH}.dmg"
STAGING="$(mktemp -d)"
cp -R "$APP_DIR" "$STAGING/"
ln -s /Applications "$STAGING/Applications"
rm -f "$DMG_PATH"
hdiutil create -volname "Kino" -srcfolder "$STAGING" -ov -format UDZO "$DMG_PATH" >/dev/null
rm -rf "$STAGING"

echo "Created $APP_DIR and $DMG_PATH"
