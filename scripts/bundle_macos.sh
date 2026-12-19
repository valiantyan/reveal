#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="Reveal.app"
BUNDLE_ID="com.valiantyan.reveal"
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

# 选择代码签名身份：优先使用外部指定或本地自签证书（保证更新后 macOS TCC 权限不失效），
# 否则使用 ad-hoc Bundle 签名绑定 Info.plist 与 CFBundleIdentifier（避免链接器默认 identifier=reveal 导致 TCC 身份不匹配）
SIGN_IDENTITY="${REVEAL_SIGN_IDENTITY:-}"
if [ -z "$SIGN_IDENTITY" ]; then
    if security find-identity -v -p codesigning 2>/dev/null | grep -Fq '"Reveal Local Dev"'; then
        SIGN_IDENTITY="Reveal Local Dev"
    else
        SIGN_IDENTITY="-"
    fi
fi

echo "正在对 ${APP_DIR} 进行代码签名（身份: ${SIGN_IDENTITY}，标识: ${BUNDLE_ID}）..."
codesign --force --deep --sign "$SIGN_IDENTITY" --identifier "$BUNDLE_ID" "$APP_DIR"
codesign --verify --deep --strict "$APP_DIR"
touch "$APP_DIR"

echo "打包完成：$APP_DIR"
echo "可直接运行：open \"$APP_DIR\""
