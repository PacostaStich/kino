#!/usr/bin/env sh
set -eu

SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
REPO_ROOT="$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_SRC="${1:-$REPO_ROOT/target/release/kino}"

if [ ! -x "$BIN_SRC" ]; then
    echo "Binary not found at $BIN_SRC. Run 'cargo build --release' first." >&2
    exit 1
fi

install -Dm755 "$BIN_SRC" "$PREFIX/bin/kino"
install -Dm644 "$SCRIPT_DIR/kino.desktop" "$PREFIX/share/applications/kino.desktop"
install -Dm644 "$REPO_ROOT/assets/kino-icon.png" "$PREFIX/share/icons/hicolor/256x256/apps/kino.png"
install -Dm644 "$REPO_ROOT/assets/kino-icon.svg" "$PREFIX/share/icons/hicolor/scalable/apps/kino.svg"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$PREFIX/share/applications" >/dev/null 2>&1 || true
fi

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$PREFIX/share/icons/hicolor" >/dev/null 2>&1 || true
fi

echo "Installed Kino into $PREFIX"
