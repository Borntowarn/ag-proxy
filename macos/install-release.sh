#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
SRC_APP="$SCRIPT_DIR/Antigravity Proxy.app"
DEST_DIR="$HOME/Applications"
DEST_APP="$DEST_DIR/Antigravity Proxy.app"
CLI_DIR="$HOME/.local/bin"

if [[ ! -d "$SRC_APP" ]]; then
  echo "Ошибка: рядом со скриптом не найдено приложение 'Antigravity Proxy.app'." >&2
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

echo "Готово! Установлено:"
echo "  GUI: $DEST_APP"
echo "  CLI: $CLI_DIR/ag-proxy"
echo ""
echo "Запустить приложение:"
echo "  open \"$DEST_APP\""
echo ""
echo "Если команда ag-proxy ещё не находится в терминале, добавьте в ~/.zshrc:"
echo "  export PATH=\"\$HOME/.local/bin:\$PATH\""
