#!/usr/bin/env bash
set -euo pipefail

SKIP_BUILD=0
SKIP_TESTS=0
QUICK=0
for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;;
    --skip-tests) SKIP_TESTS=1 ;;
    --quick) QUICK=1 ;;
    *) echo "Usage: $0 [--skip-build] [--skip-tests] [--quick]" >&2; exit 1 ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
SAMPLES_DIR="$REPO_ROOT/samples"
DECODE_IMGS_DIR="$SAMPLES_DIR/decode_imgs"
BIN="$REPO_ROOT/target/release/flippy-viewer"

cd "$REPO_ROOT"

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  echo "==> Building flippy-viewer (--release)"
  cargo build --release
fi
if [[ ! -x "$BIN" ]]; then
  echo "error: release binary not found at $BIN" >&2
  exit 1
fi

echo "==> Environment"
echo "OS:     $(sw_vers -productName) $(sw_vers -productVersion) ($(uname -m))"
echo "CPU:    $(sysctl -n machdep.cpu.brand_string 2>/dev/null || uname -p) ($(sysctl -n hw.logicalcpu) logical CPUs)"
echo "Rust:   $(rustc --version)"
echo "Binary: $BIN ($(du -h "$BIN" | awk '{print $1}'))"

if [[ "$SKIP_TESTS" -eq 0 ]]; then
  echo ""
  echo "==> Running cargo test --release"
  cargo test --release
fi

if [[ -d "$DECODE_IMGS_DIR" ]]; then
  echo ""
  echo "==> Running decode_samples microbenchmark (target 1600x2400)"
  FLIPPY_VIEWER_SAMPLES="$DECODE_IMGS_DIR" cargo test --release decode_samples -- --ignored --nocapture
else
  echo "warn: samples/decode_imgs not found; run scripts/bench/setup-corpus.sh first." >&2
fi

send_key() {
  local key_code="$1"
  osascript -e "tell application \"System Events\" to key code $key_code" >/dev/null 2>&1 || true
}

measure_gui() {
  local label="$1"
  local sample="$2"
  local wait_sec="$3"
  local flips="$4"
  local interval_sec="$5"
  local spread="$6"

  local sample_path=""
  if [[ -n "$sample" ]]; then
    sample_path="$SAMPLES_DIR/$sample"
    if [[ ! -f "$sample_path" ]]; then
      echo "warn: skipping '$label' (missing $sample_path)" >&2
      return
    fi
  fi

  local err_log time_log
  err_log="$(mktemp)"
  time_log="$(mktemp)"

  echo "  -> $label..." >&2
  if [[ -n "$sample_path" ]]; then
    RUST_LOG=flippy_viewer=debug /usr/bin/time -l "$BIN" "$sample_path" > /dev/null 2> "$err_log" &
  else
    RUST_LOG=flippy_viewer=debug /usr/bin/time -l "$BIN" > /dev/null 2> "$err_log" &
  fi
  local wrapper_pid=$!

  sleep "$wait_sec"
  local app_pid
  app_pid="$(pgrep -P "$wrapper_pid" flippy-viewer 2>/dev/null || echo "$wrapper_pid")"

  # Focus app window before sending keys (requires Accessibility permission for terminal)
  osascript -e "tell application \"System Events\" to set frontmost of first process whose unix id is $app_pid to true" >/dev/null 2>&1 || true
  sleep 0.3

  if [[ "$spread" -eq 1 ]]; then
    # 'd' key code = 2
    send_key 2
    sleep 0.5
  fi

  for ((i = 0; i < flips; i++)); do
    # Space key code = 49
    send_key 49
    sleep "$interval_sec"
  done

  if [[ "$flips" -gt 0 || "$spread" -eq 1 ]]; then
    sleep 2
  fi

  local final_rss_kb
  final_rss_kb="$(ps -o rss= -p "$app_pid" 2>/dev/null | tr -d ' ' || echo 0)"
  kill -TERM "$app_pid" 2>/dev/null || true
  wait "$wrapper_pid" 2>/dev/null || true

  local peak_rss_bytes
  peak_rss_bytes="$(awk '/maximum resident set size/ {print $1}' "$err_log" | tail -n 1)"
  peak_rss_bytes="${peak_rss_bytes:-0}"

  local final_rss_mb peak_rss_mb
  final_rss_mb="$(awk -v kb="$final_rss_kb" 'BEGIN {printf "%.1f", kb/1024.0}')"
  peak_rss_mb="$(awk -v b="$peak_rss_bytes" 'BEGIN {printf "%.1f", b/1048576.0}')"

  local stats
  stats="$(awk '
    /page [0-9]+ decoded in [0-9.]+ ms/ {
      match($0, /page ([0-9]+) decoded in ([0-9.]+) ms/, m)
      # BSD awk fallback below
    }
  ' /dev/null 2>/dev/null || true)"

  stats="$(sed -nE 's/.*page ([0-9]+) decoded in ([0-9.]+) ms.*/\1 \2/p' "$err_log" | awk '
    BEGIN { count=0; sum=0; min=1e9; max=0; p0="-" }
    {
      if ($1 == 0 && p0 == "-") p0 = sprintf("%.1f", $2)
      sum += $2; count++
      if ($2 < min) min = $2
      if ($2 > max) max = $2
    }
    END {
      if (count > 0) printf "%s|%.1f|%.1f-%.1f|%d", p0, sum/count, min, max, count
      else printf "-|-|-|0"
    }
  ')"

  IFS='|' read -r p0 avg mm cnt <<< "$stats"
  echo "| $label | Metal | $p0 | $avg | $mm | $cnt | $final_rss_mb | $peak_rss_mb |"

  rm -f "$err_log" "$time_log"
}

echo ""
echo "==> Running GUI scenarios (macOS / Metal)"
echo "| Scenario | Backend | Page0 Dec (ms) | Avg Dec (ms) | Min-Max (ms) | Decoded | Final RSS (MB) | Peak RSS (MB) |"
echo "|---|---|---:|---:|---|---:|---:|---:|"

if [[ "$QUICK" -eq 1 ]]; then
  measure_gui "Pepper&Carrot Ep.6 (CBZ)" "peppercarrot_episode06.cbz" 2 5 0.25 0
  measure_gui "Black Jack Vol.1 (CBZ 209p)" "blackjack_ni_yoroshiku_01.cbz" 2 15 0.15 0
  measure_gui "4K JPEG Stored (3840x5400)" "bench_4k_jpeg_stored.cbz" 3 10 0.25 0
else
  measure_gui "Idle" "" 2 0 0.25 0
  measure_gui "Pepper&Carrot Ep.6 (CBZ)" "peppercarrot_episode06.cbz" 2 5 0.25 0
  measure_gui "Black Terror #24 (CBR)" "Black_Terror_024_42p.cbr" 2 8 0.25 0
  measure_gui "Black Jack Vol.1 (CBZ 209p)" "blackjack_ni_yoroshiku_01.cbz" 2 15 0.15 0
  measure_gui "Black Jack Vol.1 (Spread)" "blackjack_ni_yoroshiku_01.cbz" 2 8 0.25 1
  measure_gui "4K JPEG Stored (3840x5400)" "bench_4k_jpeg_stored.cbz" 3 10 0.25 0
  measure_gui "4K JPEG Deflate (3840x5400)" "bench_4k_jpeg_deflate.cbz" 3 10 0.25 0
  measure_gui "4K PNG Stored (3840x5400)" "bench_4k_png_stored.cbz" 3 5 0.35 0
  measure_gui "8K JPEG Stored (6000x8400)" "bench_8k_jpeg_stored.cbz" 4 5 0.50 0
fi
