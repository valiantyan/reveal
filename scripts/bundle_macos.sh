#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="Reveal.app"
BUILD_DIR="$ROOT_DIR/target/release"
APP_DIR="$BUILD_DIR/$APP_NAME"

echo "正在构建 Reveal (release)..."
cargo build --release --manifest-path "$ROOT_DIR/Cargo.toml"

echo "正在组装 $APP_DIR ..."
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BUILD_DIR/reveal" "$APP_DIR/Contents/MacOS/reveal"
cp "$ROOT_DIR/assets/Info.plist" "$APP_DIR/Contents/Info.plist"
if [ -f "$ROOT_DIR/assets/AppIcon.icns" ]; then
    cp "$ROOT_DIR/assets/AppIcon.icns" "$APP_DIR/Contents/Resources/AppIcon.icns"
fi
chmod +x "$APP_DIR/Contents/MacOS/reveal"
touch "$APP_DIR"

echo "打包完成：$APP_DIR"
echo "可直接运行：open \"$APP_DIR\""
