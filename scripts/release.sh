#!/bin/bash
# macOS 版をリリースする: .app をビルド → ad-hoc 署名 → zip → GitHub Release → tap の Cask を更新。
# Developer ID の署名・公証はしない（Cask の postflight で quarantine を外す）。
#
# 使い方: Cargo.toml の version を上げてコミット・push してから
#   scripts/release.sh
# 必要なもの: cargo-bundle 0.11、gh（dcato でログイン済み）、Apple Silicon の Mac
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

REPO="dcato/flippy-viewer"
TAP_REPO="dcato/homebrew-tap"
APP_NAME="Flippy Viewer"
CASK_TEMPLATE="packaging/homebrew/flippy-viewer.rb"

die() { echo "error: $*" >&2; exit 1; }

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
[[ -n "$VERSION" ]] || die "Cargo.toml から version を読めない"
TAG="v$VERSION"
ARCH="$(uname -m)"
[[ "$ARCH" == "arm64" ]] || die "Apple Silicon の Mac で実行する（Cask は arm64 版のみ）"

# --- 事前の確認 ---
[[ "$(git branch --show-current)" == "main" ]] || die "main ブランチで実行する"
[[ -z "$(git status --porcelain)" ]] || die "未コミットの変更がある"
git fetch -q origin main
[[ "$(git rev-parse HEAD)" == "$(git rev-parse origin/main)" ]] || die "main を push してから実行する"
if git rev-parse -q --verify "refs/tags/$TAG" >/dev/null || gh release view "$TAG" -R "$REPO" >/dev/null 2>&1; then
    die "$TAG は既にある。Cargo.toml の version を上げる"
fi
gh auth status >/dev/null 2>&1 || die "gh auth login を実行する"

# --- ビルドと署名 ---
PATH="$HOME/.cargo/bin:$PATH" cargo bundle --release --format osx
APP="target/release/bundle/osx/$APP_NAME.app"
# 実行ファイルにはリンカーの ad-hoc 署名しか無いので、Info.plist やリソースも含めて .app 全体を ad-hoc 署名する。
codesign --force --deep --sign - "$APP"
codesign --verify --deep --strict "$APP"

DIST="target/release/dist"
ZIP="$DIST/flippy-viewer-$VERSION-arm64.zip"
mkdir -p "$DIST"
rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"
SHA256="$(shasum -a 256 "$ZIP" | cut -d ' ' -f 1)"
echo "zip: $ZIP"
echo "sha256: $SHA256"

# --- GitHub Release ---
git tag -a "$TAG" -m "$TAG"
git push -q origin "$TAG"
gh release create "$TAG" "$ZIP" -R "$REPO" --title "$TAG" --generate-notes

# --- tap の Cask を更新 ---
TAP_DIR="$(mktemp -d)"
trap 'rm -rf "$TAP_DIR"' EXIT
gh repo clone "$TAP_REPO" "$TAP_DIR" -- -q
mkdir -p "$TAP_DIR/Casks"
sed -e "s/^  version \".*\"/  version \"$VERSION\"/" \
    -e "s/^  sha256 \".*\"/  sha256 \"$SHA256\"/" \
    "$CASK_TEMPLATE" >"$TAP_DIR/Casks/flippy-viewer.rb"
git -C "$TAP_DIR" add Casks/flippy-viewer.rb
git -C "$TAP_DIR" commit -q -m "flippy-viewer $VERSION"
git -C "$TAP_DIR" push -q origin HEAD

echo
echo "リリースしました: https://github.com/$REPO/releases/tag/$TAG"
echo "インストール: brew install --cask dcato/tap/flippy-viewer"
echo "更新:         brew update && brew upgrade --cask flippy-viewer"
