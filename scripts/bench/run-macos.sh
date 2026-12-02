#!/usr/bin/env bash
# macOS 向けの一括ベンチマーク。Windows 版（run-windows.ps1 / measure-gui.ps1）と同じ場面・同じ指標を測る。
#
#   bash scripts/bench/run-macos.sh [--skip-build] [--skip-tests] [--quick] [--runs N] [--only <ラベルの一部>]
#
# - 結果は target/bench/macos-<日時>/ に置く（raw.tsv: 1 回ごとの値、summary.md: 場面ごとの中央値、logs/）。
# - 計測中は、キーが前面のアプリに送られるので Mac を操作しないこと。キーを送る直前に毎回アプリが前面に
#   あるかを確かめ、前面でなければその回を中止する（他のアプリにキーを送らない）。
# - 本ごとの記憶（app.ron）は最初に退避し、毎回消してから起動する（右綴じ・単ページ・先頭から始まる）。
#   終了時に元に戻す。他の Flippy Viewer が動いていると記憶を上書きし合うので、そのときは始めない。
# - 必要な権限: 実行するアプリ（ターミナルや VS Code）に「アクセシビリティ」（キー送信）。
set -euo pipefail

SKIP_BUILD=0
SKIP_TESTS=0
QUICK=0
RUNS=3
ONLY=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-build) SKIP_BUILD=1 ;;
    --skip-tests) SKIP_TESTS=1 ;;
    --quick) QUICK=1 ;;
    --runs) RUNS="$2"; shift ;;
    --only) ONLY="$2"; shift ;;
    *) echo "Usage: $0 [--skip-build] [--skip-tests] [--quick] [--runs N] [--only <ラベルの一部>]" >&2; exit 1 ;;
  esac
  shift
done

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
SAMPLES_DIR="$REPO_ROOT/samples"
DECODE_IMGS_DIR="$SAMPLES_DIR/decode_imgs"
BIN="$REPO_ROOT/target/release/flippy-viewer"
OUT="$REPO_ROOT/target/bench/macos-$(date +%Y%m%d-%H%M%S)"
WINWAIT="$REPO_ROOT/target/bench-tools/winwait"
APP_RON="$HOME/Library/Application Support/flippy-viewer/app.ron"

cd "$REPO_ROOT"
mkdir -p "$OUT/logs" "$(dirname "$WINWAIT")"

if pgrep -x flippy-viewer >/dev/null; then
  echo "error: Flippy Viewer が動いている。終了してから実行する（本ごとの記憶を上書きし合うため）" >&2
  exit 1
fi

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  echo "==> Building flippy-viewer (--release)"
  cargo build --release
fi
if [[ ! -x "$BIN" ]]; then
  echo "error: release binary not found at $BIN" >&2
  exit 1
fi
if [[ ! -x "$WINWAIT" || "$SCRIPT_DIR/winwait.swift" -nt "$WINWAIT" ]]; then
  swiftc -O -o "$WINWAIT" "$SCRIPT_DIR/winwait.swift"
fi

# 本ごとの記憶を退避し、終了時に戻す。
if [[ -f "$APP_RON" ]]; then
  cp "$APP_RON" "$OUT/app.ron.backup"
fi
restore_history() {
  if [[ -f "$OUT/app.ron.backup" ]]; then
    cp "$OUT/app.ron.backup" "$APP_RON"
  else
    rm -f "$APP_RON"
  fi
}
trap restore_history EXIT

now_ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time * 1000'; }

{
  echo "==> Environment"
  echo "Date:    $(date '+%Y-%m-%d %H:%M:%S %z')"
  echo "OS:      $(sw_vers -productName) $(sw_vers -productVersion) ($(sw_vers -buildVersion), $(uname -m))"
  echo "CPU:     $(sysctl -n machdep.cpu.brand_string) ($(sysctl -n hw.perflevel0.logicalcpu 2>/dev/null || echo '?')P + $(sysctl -n hw.perflevel1.logicalcpu 2>/dev/null || echo '?')E, $(sysctl -n hw.logicalcpu) logical)"
  echo "Memory:  $(( $(sysctl -n hw.memsize) / 1073741824 )) GB"
  system_profiler SPDisplaysDataType 2>/dev/null | grep -E "Resolution|UI Looks like|Main Display" | sed 's/^ */Display: /'
  echo "Rust:    $(rustc --version)"
  echo "Commit:  $(git rev-parse --short HEAD)$(git diff --quiet HEAD -- src Cargo.toml Cargo.lock || echo ' (dirty)')"
  echo "Binary:  $BIN ($(du -h "$BIN" | awk '{print $1}'))"
} | tee "$OUT/environment.txt"

if [[ "$SKIP_TESTS" -eq 0 ]]; then
  echo ""
  echo "==> Running cargo test --release"
  cargo test --release 2>&1 | tee "$OUT/cargo-test.txt" | grep -E "^test result"
fi

if [[ -d "$DECODE_IMGS_DIR" ]]; then
  echo ""
  echo "==> Running decode_samples microbenchmark (target 1600x2400)"
  FLIPPY_VIEWER_SAMPLES="$DECODE_IMGS_DIR" cargo test --release decode_samples -- --ignored --nocapture 2>&1 \
    | tee "$OUT/decode-samples.txt" | grep -vE "^\s*(Compiling|Finished|Running)"
else
  echo "warn: samples/decode_imgs not found; run scripts/bench/setup-corpus.sh first." >&2
fi

# app_pid の前面化と、キー送信を 1 つの AppleScript で行う（1 キーごとに osascript を起動すると
# 1 回 50〜100ms かかり、150ms 間隔の送りが再現できないため）。キーの直前に毎回前面かを確かめる。
# 引数: pid、"キーコード:送った後の待ち秒" の並び。実際にかかった ms を出力する。
send_keys() {
  local pid="$1"; shift
  local items=""
  for k in "$@"; do
    items+="{${k%%:*}, ${k##*:}}, "
  done
  items="{${items%, }}"
  osascript - <<EOF
tell application "System Events"
  set proc to first process whose unix id is $pid
  set frontmost of proc to true
  delay 0.3
  repeat with k in $items
    if frontmost of proc is false then error "not frontmost"
    key code (item 1 of k)
    delay (item 2 of k)
  end repeat
end tell
EOF
}

# 1 回分を測り、raw.tsv に 1 行追加する。
# 引数: ラベル 本 待ち秒 送る回数 間隔秒 見開き(0/1) ジャンプ(0/1) 回
measure_gui() {
  local label="$1" sample="$2" wait_sec="$3" flips="$4" interval="$5" spread="$6" jump="$7" run="$8"
  local sample_path=""
  if [[ -n "$sample" ]]; then
    sample_path="$SAMPLES_DIR/$sample"
    if [[ ! -f "$sample_path" ]]; then
      echo "warn: skipping '$label' (missing $sample_path)" >&2
      return
    fi
  fi

  local log="$OUT/logs/$(printf '%s' "$label" | tr -c 'A-Za-z0-9' '_')-$run.log"
  rm -f "$APP_RON"
  echo "  -> $label (run $run)" >&2

  local t0 wrapper app_pid=""
  t0="$(now_ms)"
  if [[ -n "$sample_path" ]]; then
    RUST_LOG=flippy_viewer=debug /usr/bin/time -l "$BIN" "$sample_path" >/dev/null 2>"$log" &
  else
    RUST_LOG=flippy_viewer=debug /usr/bin/time -l "$BIN" >/dev/null 2>"$log" &
  fi
  wrapper=$!
  for _ in $(seq 1 200); do
    app_pid="$(pgrep -P "$wrapper" 2>/dev/null || true)"
    [[ -n "$app_pid" ]] && break
    sleep 0.005
  done
  if [[ -z "$app_pid" ]]; then
    echo "error: アプリのプロセスが見つからない" >&2
    kill "$wrapper" 2>/dev/null || true
    return
  fi

  # ウィンドウが出るまで
  local win win_ms="-" win_w="-" win_h="-"
  if win="$("$WINWAIT" "$app_pid" 20000)"; then
    read -r win_at win_w win_h <<<"$win"
    win_ms=$((win_at - t0))
  fi

  # page 0 のデコードが終わるまで（ログを見張る）
  local page0_wall="-"
  if [[ -n "$sample_path" ]]; then
    for _ in $(seq 1 2000); do
      if grep -q "page 0 decoded in" "$log" 2>/dev/null; then
        page0_wall=$(($(now_ms) - t0))
        break
      fi
      sleep 0.01
    done
  fi
  sleep "$wait_sec"

  local keys=()
  # 見開きは横長の画面でないと 2 ページ並ばない（初期のウィンドウはほぼ正方形）ので、
  # フルスクリーンにしてから見開きにする。フルスクリーンのアニメーション中のキーは効かないので 3 秒待つ。
  local setup_ms=0
  if [[ "$spread" -eq 1 ]]; then keys+=("3:3.0" "2:0.6"); setup_ms=3600; fi  # f, d
  if [[ "$jump" -eq 1 ]]; then keys+=("119:1.8" "115:1.8"); setup_ms=3600; fi  # End, Home
  for ((i = 0; i < flips; i++)); do keys+=("49:$interval"); done  # Space

  local status="ok" flip_ms="-"
  if [[ ${#keys[@]} -gt 0 ]]; then
    local k0 k1
    k0="$(now_ms)"
    if ! send_keys "$app_pid" "${keys[@]}" >/dev/null 2>"$OUT/osascript.err"; then
      status="aborted"
      echo "     中止: $(cat "$OUT/osascript.err")" >&2
    fi
    k1="$(now_ms)"
    # 前面化の 0.3 秒と、ページ送りの前の操作の待ち時間を除いた、ページ送り 1 回あたりの実際の間隔
    if [[ "$flips" -gt 0 ]]; then
      flip_ms=$(( (k1 - k0 - 300 - setup_ms) / flips ))
    fi
    sleep 2
  fi

  local alive=1 title="" steady_rss="-" steady_fp="-"
  if kill -0 "$app_pid" 2>/dev/null; then
    steady_rss="$(ps -o rss= -p "$app_pid" | awk '{printf "%.1f", $1 / 1024}')"
    steady_fp="$(footprint -p "$app_pid" 2>/dev/null | awk '/Footprint:/ {
        v = $(NF - 5); u = $(NF - 4)
        if (u == "KB") v /= 1024; else if (u == "GB") v *= 1024
        printf "%.1f", v; exit }')"
    title="$(osascript -e "tell application \"System Events\" to get name of every window of (first process whose unix id is $app_pid)" 2>/dev/null || true)"
    kill -TERM "$app_pid" 2>/dev/null || true
  else
    alive=0
  fi
  wait "$wrapper" 2>/dev/null || true

  local peak_rss peak_fp cpu_ms
  peak_rss="$(awk '/maximum resident set size/ {printf "%.1f", $1 / 1048576}' "$log")"
  peak_fp="$(awk '/peak memory footprint/ {printf "%.1f", $1 / 1048576}' "$log")"
  cpu_ms="$(awk '/ real .* user .* sys/ {printf "%d", ($3 + $5) * 1000}' "$log")"

  local stats
  stats="$(sed -nE 's/.*page ([0-9]+) decoded in ([0-9.]+) ms \(ok=(true|false)\).*/\1 \2 \3/p' "$log" | awk '
    BEGIN { n = 0; sum = 0; min = 1e9; max = 0; p0 = "-"; bad = 0 }
    {
      if ($1 == 0 && p0 == "-") p0 = sprintf("%.1f", $2)
      if ($3 == "false") bad++
      sum += $2; n++
      if ($2 < min) min = $2
      if ($2 > max) max = $2
    }
    END {
      if (n > 0) printf "%s\t%.1f\t%.1f\t%.1f\t%d\t%d", p0, sum / n, min, max, n, bad
      else printf "-\t-\t-\t-\t0\t0"
    }')"

  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
    "$label" "$run" "$status" "$win_ms" "${win_w}x${win_h}" "$page0_wall" "$stats" "$flip_ms" \
    "$steady_rss" "${steady_fp:--}" "${peak_rss:--}" "${peak_fp:--}" "${cpu_ms:--}" "$alive" "$title" \
    >>"$OUT/raw.tsv"
}

# ラベル 本 待ち秒 送る回数 間隔秒 見開き ジャンプ（Windows の run-windows.ps1 と同じ）
SCENARIOS_FULL=(
  "Idle (cold)||2|0|0.25|0|0"
  "Pepper&Carrot Ep.6 (CBZ)|peppercarrot_episode06.cbz|2|5|0.25|0|0"
  "Black Terror #24 (CBR)|Black_Terror_024_42p.cbr|2|8|0.25|0|0"
  "Black Terror #24 (CBR End->Home)|Black_Terror_024_42p.cbr|2|0|0.25|0|1"
  "Black Jack Vol.1 (CBZ 209p)|blackjack_ni_yoroshiku_01.cbz|2|15|0.15|0|0"
  "Black Jack Vol.1 (Spread, fullscreen)|blackjack_ni_yoroshiku_01.cbz|2|8|0.25|1|0"
  "4K JPEG Stored (3840x5400)|bench_4k_jpeg_stored.cbz|3|10|0.25|0|0"
  "4K JPEG Deflate (3840x5400)|bench_4k_jpeg_deflate.cbz|3|10|0.25|0|0"
  "4K PNG Stored (3840x5400)|bench_4k_png_stored.cbz|3|5|0.35|0|0"
  "8K JPEG Stored (6000x8400)|bench_8k_jpeg_stored.cbz|4|5|0.50|0|0"
)
SCENARIOS_QUICK=(
  "Pepper&Carrot Ep.6 (CBZ)|peppercarrot_episode06.cbz|2|5|0.25|0|0"
  "Black Jack Vol.1 (CBZ 209p)|blackjack_ni_yoroshiku_01.cbz|2|15|0.15|0|0"
  "4K JPEG Stored (3840x5400)|bench_4k_jpeg_stored.cbz|3|10|0.25|0|0"
)

printf 'label\trun\tstatus\twindow_ms\twindow_pt\tpage0_wall_ms\tpage0_dec_ms\tavg_dec_ms\tmin_dec_ms\tmax_dec_ms\tdecoded\tfailed\tkey_interval_ms\tsteady_rss_mb\tsteady_footprint_mb\tpeak_rss_mb\tpeak_footprint_mb\tcpu_ms\talive\ttitle\n' >"$OUT/raw.tsv"

echo ""
echo "==> Running GUI scenarios (macOS / Metal, $RUNS runs each)"
if [[ "$QUICK" -eq 1 ]]; then
  scenarios=("${SCENARIOS_QUICK[@]}")
else
  scenarios=("${SCENARIOS_FULL[@]}")
fi
for ((r = 1; r <= RUNS; r++)); do
  for s in "${scenarios[@]}"; do
    IFS='|' read -r label sample wait_sec flips interval spread jump <<<"$s"
    if [[ -n "$ONLY" && "$label" != *"$ONLY"* ]]; then continue; fi
    measure_gui "$label" "$sample" "$wait_sec" "$flips" "$interval" "$spread" "$jump" "$r"
  done
done

# 場面ごとの中央値（status が ok の回だけ）
awk -F'\t' '
  function median(key, n,    i, j, t, a) {
    for (i = 1; i <= n; i++) a[i] = vals[key, i]
    for (i = 2; i <= n; i++) { t = a[i]; for (j = i - 1; j >= 1 && a[j] > t; j--) a[j + 1] = a[j]; a[j + 1] = t }
    if (n == 0) return "-"
    return (n % 2) ? a[(n + 1) / 2] : (a[n / 2] + a[n / 2 + 1]) / 2
  }
  NR == 1 { next }
  $3 != "ok" { aborted[$1]++; next }
  {
    if (!($1 in seen)) { seen[$1] = 1; order[++m] = $1 }
    runs[$1]++; win[$1] = $5; title[$1] = $20; alive[$1] += $19
    for (c = 4; c <= 18; c++) if ($c != "-" && c != 5) { k = $1 SUBSEP c; cnt[k]++; vals[k, cnt[k]] = $c + 0 }
  }
  END {
    print "| Scenario | Runs | Window (pt) | Window (ms) | Page0 Wall (ms) | Page0 Dec (ms) | Avg Dec (ms) | Min-Max (ms) | Decoded | Failed | Key interval (ms) | Steady RSS (MB) | Steady Footprint (MB) | Peak RSS (MB) | Peak Footprint (MB) | CPU (ms) | Alive | Last title |"
    print "|---|---:|---|---:|---:|---:|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|"
    for (i = 1; i <= m; i++) {
      l = order[i]
      printf "| %s | %d%s | %s", l, runs[l], (aborted[l] ? " (+" aborted[l] " aborted)" : ""), win[l]
      for (c = 4; c <= 18; c++) {
        if (c == 5) continue
        k = l SUBSEP c
        v = median(k, cnt[k])
        if (c == 9) { lo = v; continue }
        if (c == 10) { printf " | %s-%s", (lo == "-" ? "-" : sprintf("%.1f", lo)), (v == "-" ? "-" : sprintf("%.1f", v)); continue }
        if (v == "-") printf " | -"
        else if (c == 11 || c == 12 || c == 4 || c == 6 || c == 13 || c == 18) printf " | %d", v
        else printf " | %.1f", v
      }
      printf " | %d/%d | %s |\n", alive[l], runs[l], title[l]
    }
  }' "$OUT/raw.tsv" >"$OUT/summary.md"

echo ""
echo "==> Summary (median of $RUNS runs) — $OUT/summary.md"
cat "$OUT/summary.md"
