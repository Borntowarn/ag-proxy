#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC_APP="$ROOT/dist/Antigravity Proxy.app"
DEST_DIR="$HOME/Applications"
DEST_APP="$DEST_DIR/Antigravity Proxy.app"
CLI_DIR="$HOME/.local/bin"

if [[ ! -d "$SRC_APP" ]]; then
  echo "Ошибка: сначала соберите приложение через ./macos/build_app.sh" >&2
  exit 1
fi

mkdir -p "$DEST_DIR"
rm -rf "$DEST_APP"
cp -Rp "$SRC_APP" "$DEST_APP"
chmod 0755 "$DEST_APP/Contents/MacOS/ag_proxy"
/usr/bin/xattr -dr com.apple.quarantine "$DEST_APP" 2>/dev/null || true
/usr/bin/codesign --force --deep --sign - "$DEST_APP"

mkdir -p "$CLI_DIR"
ln -sf "$DEST_APP/Contents/MacOS/ag_proxy" "$CLI_DIR/ag-proxy"

echo "Установлено:"
echo "  GUI/App: $DEST_APP"
echo "  CLI:     $CLI_DIR/ag-proxy"
echo ""
echo "Если ~/.local/bin ещё не в PATH, добавьте в ~/.zshrc:"
echo "  export PATH=\"\$HOME/.local/bin:\$PATH\""
