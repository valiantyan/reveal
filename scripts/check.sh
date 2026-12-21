#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

echo "==> Checking shell scripts syntax"
bash -n scripts/bundle_macos.sh scripts/check.sh scripts/package_dmg.sh

echo "==> Checking rustfmt"
cargo fmt --all -- --check

echo "==> Checking clippy (-D warnings)"
cargo clippy --all-targets -- -D warnings

echo "==> Running unit tests"
cargo test

echo "==> All checks passed"
