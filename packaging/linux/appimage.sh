#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
VERSION="${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$REPO_ROOT/Cargo.toml" | head -n 1)}"
ARCH="$(uname -m)"
BIN_SRC="${1:-$REPO_ROOT/target/release/kino}"
DIST_DIR="$REPO_ROOT/dist"

if [[ ! -x "$BIN_SRC" ]]; then
    echo "Binary not found at $BIN_SRC. Run 'cargo build --release' first." >&2
    exit 1
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

APPDIR="$TMP_DIR/Kino.AppDir"
OUT_PATH="$DIST_DIR/Kino-${VERSION}-${ARCH}.AppImage"
ICON_PNG="$TMP_DIR/kino.png"

mkdir -p "$DIST_DIR" "$APPDIR/usr/share/icons/hicolor/scalable/apps"
cp "$REPO_ROOT/assets/kino-icon.png" "$ICON_PNG"

if [[ -n "${LINUXDEPLOY:-}" ]]; then
    LINUXDEPLOY_BIN="$LINUXDEPLOY"
elif command -v linuxdeploy >/dev/null 2>&1; then
    LINUXDEPLOY_BIN="$(command -v linuxdeploy)"
else
    LINUXDEPLOY_BIN="$TMP_DIR/linuxdeploy-${ARCH}.AppImage"
    LINUXDEPLOY_URL="https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-${ARCH}.AppImage"
    echo "Downloading linuxdeploy from $LINUXDEPLOY_URL"
    curl -fsSL "$LINUXDEPLOY_URL" -o "$LINUXDEPLOY_BIN"
    chmod +x "$LINUXDEPLOY_BIN"
fi

export APPIMAGE_EXTRACT_AND_RUN=1
export NO_STRIP=1
export LINUXDEPLOY_OUTPUT_VERSION="$VERSION"
export VERSION
export ARCH
export OUTPUT="$OUT_PATH"
export LDAI_OUTPUT="$OUT_PATH"

rm -f "$OUT_PATH"

(
    cd "$DIST_DIR"
    "$LINUXDEPLOY_BIN" \
        --appdir "$APPDIR" \
        --executable "$BIN_SRC" \
        --desktop-file "$REPO_ROOT/packaging/linux/kino.desktop" \
        --icon-file "$ICON_PNG"

    # Keep the scalable icon for desktop themes while ensuring the top-level
    # icon is PNG (required by appimagetool / AppImage catalog to generate .DirIcon).
    cp "$REPO_ROOT/assets/kino-icon.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/kino.svg"
    if [[ ! -e "$APPDIR/kino.png" ]]; then
        cp "$ICON_PNG" "$APPDIR/kino.png"
    fi
    ln -sf "kino.png" "$APPDIR/.DirIcon"

    "$LINUXDEPLOY_BIN" \
        --appdir "$APPDIR" \
        --output appimage
)

if [[ ! -f "$OUT_PATH" ]]; then
    GENERATED="$(find "$DIST_DIR" -maxdepth 1 -type f -name '*.AppImage' | head -n 1 || true)"
    if [[ -n "$GENERATED" ]]; then
        mv "$GENERATED" "$OUT_PATH"
    else
        echo "Failed to locate generated AppImage in $DIST_DIR" >&2
        exit 1
    fi
fi

chmod +x "$OUT_PATH"
echo "Created $OUT_PATH"
