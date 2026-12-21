#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

ARCH="$(uname -m)"
if [ "$ARCH" != "arm64" ]; then
    echo "错误：当前仅支持在 Apple Silicon (arm64) 主机打包 .dmg（当前架构: ${ARCH}）" >&2
    exit 1
fi

# 基本发布规则：正式 .dmg 只能在已合并且干净的 main 分支（或 main 上的发布标签）构建
if [ "${GITHUB_ACTIONS:-}" = "true" ]; then
    git fetch --no-tags origin main >/dev/null 2>&1
    if ! git merge-base --is-ancestor HEAD origin/main; then
        echo "错误：CI 发布 .dmg 的提交必须已合并到 origin/main（当前 HEAD: $(git rev-parse --short HEAD)）" >&2
        exit 1
    fi
else
    CURRENT_BRANCH="$(git rev-parse --abbrev-ref HEAD)"
    if [ "$CURRENT_BRANCH" != "main" ]; then
        echo "错误：正式打包 .dmg 必须在 main 分支执行（当前分支: ${CURRENT_BRANCH}）。请先将代码合并到 main。" >&2
        exit 1
    fi
fi

if [ -n "$(git status --porcelain)" ]; then
    echo "错误：工作区存在未提交改动，正式打包 .dmg 必须在干净的 main 分支执行。" >&2
    exit 1
fi

CARGO_VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)"
PLIST_VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' assets/Info.plist)"
if [ -z "$CARGO_VERSION" ] || [ "$CARGO_VERSION" != "$PLIST_VERSION" ]; then
    echo "错误：Cargo.toml (${CARGO_VERSION}) 与 assets/Info.plist (${PLIST_VERSION}) 版本号不一致" >&2
    exit 1
fi

if [ $# -ge 1 ] && [ -n "$1" ]; then
    EXPECTED_VERSION="${1#v}"
    if [ "$EXPECTED_VERSION" != "$CARGO_VERSION" ]; then
        echo "错误：传入发布版本 (${EXPECTED_VERSION}) 与 Cargo.toml (${CARGO_VERSION}) 不一致" >&2
        exit 1
    fi
fi

"$ROOT_DIR/scripts/bundle_macos.sh"

APP_DIR="$ROOT_DIR/target/release/Reveal.app"
DIST_DIR="$ROOT_DIR/target/release/dist"
DMG_NAME="Reveal-${CARGO_VERSION}-macos-arm64.dmg"
DMG_PATH="$DIST_DIR/$DMG_NAME"

mkdir -p "$DIST_DIR"
rm -f "$DMG_PATH" "$DIST_DIR/SHA256SUMS"

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT

echo "正在准备 DMG 镜像内容..."
ditto "$APP_DIR" "$STAGE_DIR/Reveal.app"
ln -s /Applications "$STAGE_DIR/Applications"

echo "正在生成 $DMG_PATH ..."
hdiutil create \
    -volname "Reveal ${CARGO_VERSION}" \
    -srcfolder "$STAGE_DIR" \
    -ov \
    -format UDZO \
    "$DMG_PATH"

echo "正在校验 DMG 镜像完整性..."
hdiutil verify "$DMG_PATH"

(
    cd "$DIST_DIR"
    shasum -a 256 "$DMG_NAME" > SHA256SUMS
    shasum -a 256 -c SHA256SUMS
)

echo "DMG 打包完成：$DMG_PATH"
echo "校验文件：$DIST_DIR/SHA256SUMS"
