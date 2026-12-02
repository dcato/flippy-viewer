#!/usr/bin/env bash
set -euo pipefail

FORCE=0
SKIP_DOWNLOADS=0
for arg in "$@"; do
  case "$arg" in
    --force) FORCE=1 ;;
    --skip-downloads) SKIP_DOWNLOADS=1 ;;
    *) echo "Usage: $0 [--force] [--skip-downloads]" >&2; exit 1 ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
SAMPLES_DIR="$REPO_ROOT/samples"
DECODE_IMGS_DIR="$SAMPLES_DIR/decode_imgs"
mkdir -p "$SAMPLES_DIR"

cd "$REPO_ROOT"

echo "==> Building bench-corpus helper (--release)"
cargo build --release -p bench-corpus
BENCH_BIN="$REPO_ROOT/target/release/bench-corpus"

download_file() {
  local filename="$1"
  local url="$2"
  local dest="$SAMPLES_DIR/$filename"
  if [[ -f "$dest" && "$FORCE" -eq 0 ]]; then
    echo "skip  $filename (already exists)"
    return
  fi
  echo "fetch $url -> $dest"
  curl -fSL -o "$dest" "$url"
}

if [[ "$SKIP_DOWNLOADS" -eq 0 ]]; then
  echo "==> Downloading public-domain / CC / free-use comics into samples/"
  download_file "peppercarrot_episode01.cbz" "https://archive.org/download/peppercarrot-en/peppercarrot_episode01.cbz"
  download_file "peppercarrot_episode06.cbz" "https://archive.org/download/peppercarrot-en/peppercarrot_episode06.cbz"
  download_file "ExcitingComics010.cbz" "https://archive.org/download/ExcitingComics10/ExcitingComics010.cbr"
  download_file "Black_Terror_024_42p.cbr" "https://archive.org/download/black-terror-024-42p_202607/Black_Terror_024_42p.cbr"

  BJ_DEST="$SAMPLES_DIR/blackjack_ni_yoroshiku_01.cbz"
  if [[ -f "$BJ_DEST" && "$FORCE" -eq 0 ]]; then
    echo "skip  blackjack_ni_yoroshiku_01.cbz (already exists)"
  else
    TMP_ZIP="$SAMPLES_DIR/blackjack_ni_yoroshiku_01.cbz.src.zip"
    echo "fetch https://densho810.com/free/dl/001bj.zip -> $TMP_ZIP"
    curl -fSL -o "$TMP_ZIP" "https://densho810.com/free/dl/001bj.zip"
    "$BENCH_BIN" pdf-zip-to-cbz "$TMP_ZIP" "$BJ_DEST"
    rm -f "$TMP_ZIP"
  fi
fi

echo "==> Generating deterministic 4K / 8K synthetic CBZ benchmarks"
if [[ "$FORCE" -eq 1 ]]; then
  "$BENCH_BIN" generate "$SAMPLES_DIR" --force
else
  "$BENCH_BIN" generate "$SAMPLES_DIR"
fi

echo "==> Extracting representative images for decode_samples into samples/decode_imgs/"
"$BENCH_BIN" extract-decode-samples "$SAMPLES_DIR" "$DECODE_IMGS_DIR"

echo "==> Verifying the corpus against scripts/bench/corpus.json (SHA-256)"
"$BENCH_BIN" verify "$SAMPLES_DIR" "$SCRIPT_DIR/corpus.json"

echo "==> Corpus ready:"
ls -lh "$SAMPLES_DIR"
