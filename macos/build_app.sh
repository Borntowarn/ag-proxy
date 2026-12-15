#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

UNIVERSAL=0
if [[ "${1:-}" == "--universal" ]]; then
  UNIVERSAL=1
fi

if ! command -v cargo >/dev/null 2>&1; then
  echo "Ошибка: cargo не найден. Установите Rust: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
  exit 1
fi

APP_NAME="Antigravity Proxy.app"
DIST_DIR="$ROOT/dist"
APP_DIR="$DIST_DIR/$APP_NAME"
CONTENTS="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS/MacOS"
RES_DIR="$CONTENTS/Resources"

echo "[1/4] Сборка release-бинарника..."
if [[ "$UNIVERSAL" -eq 1 ]]; then
  rustup target add aarch64-apple-darwin x86_64-apple-darwin
  cargo build --release --target aarch64-apple-darwin
  cargo build --release --target x86_64-apple-darwin
  BIN_ARM="$ROOT/target/aarch64-apple-darwin/release/ag_proxy"
  BIN_X64="$ROOT/target/x86_64-apple-darwin/release/ag_proxy"
  mkdir -p "$ROOT/target/universal-release"
  BIN_SRC="$ROOT/target/universal-release/ag_proxy"
  lipo -create "$BIN_ARM" "$BIN_X64" -output "$BIN_SRC"
else
  cargo build --release
  BIN_SRC="$ROOT/target/release/ag_proxy"
fi

echo "[2/4] Формирование структуры .app..."
rm -rf "$APP_DIR"
mkdir -p "$MACOS_DIR" "$RES_DIR"
cp "$BIN_SRC" "$MACOS_DIR/ag_proxy"
chmod 0755 "$MACOS_DIR/ag_proxy"

ICON_SRC="$ROOT/assets/icon_macos.png"
ICONSET_DIR="$(mktemp -d)"
trap 'rm -rf "$ICONSET_DIR"' EXIT
ICONSET="$ICONSET_DIR/AppIcon.iconset"
mkdir -p "$ICONSET"

if [[ -f "$ICON_SRC" ]] && command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
  echo "[3/4] Генерация AppIcon.icns..."
  for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$RES_DIR/AppIcon.icns"
fi

cat >"$CONTENTS/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>ru</string>
  <key>CFBundleDisplayName</key>
  <string>Antigravity Proxy</string>
  <key>CFBundleExecutable</key>
  <string>ag_proxy</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleIdentifier</key>
  <string>com.agproxy.app</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Antigravity Proxy</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>0.1.0</string>
  <key>CFBundleVersion</key>
  <string>1</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
PLIST

echo "[4/4] Снятие карантина и ad-hoc подпись..."
/usr/bin/xattr -dr com.apple.quarantine "$APP_DIR" 2>/dev/null || true
/usr/bin/codesign --force --deep --sign - "$APP_DIR"

echo "Готово: $APP_DIR"
