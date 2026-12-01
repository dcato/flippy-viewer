#!/bin/bash
# Flippy Viewer を実際に起動して外から操作する（macOS 専用）。
#
#   drive.sh start <本のパス>   release ビルドして起動し、本が開くまで待つ（デバッグログ付き）
#   drive.sh title              ウィンドウのタイトル（表示中のページ番号を含む）を表示する
#   drive.sh key <キー>...      キーを順に送り、1 つ送るごとにタイトルを表示する
#   drive.sh shot <出力.png>    このアプリのウィンドウだけを撮る（他のアプリは写らない）
#   drive.sh log [パターン]     アプリのログを表示する（パターンを指定すると grep する）
#   drive.sh stop               start で起動したアプリだけを終了する
#
# キー名: left right up down home end space pageup pagedown esc / shift+left shift+right /
#        英字 1 文字（d f r i j l など）
# 環境変数: CV_WAIT（キーを送ったあと待つ秒数、既定 1.5）、CV_STATE（状態を置くディレクトリ）
#
# 必要な権限（システム設定 → プライバシーとセキュリティ）: このスクリプトを実行するアプリ
# （VS Code やターミナル）に「アクセシビリティ」と「画面収録」。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
STATE="${CV_STATE:-${TMPDIR:-/tmp}/flippy-viewer-verify}"
WAIT="${CV_WAIT:-1.5}"
mkdir -p "$STATE"

pid() {
    local p
    p="$(cat "$STATE/pid" 2>/dev/null || true)"
    if [[ -z "$p" ]] || ! kill -0 "$p" 2>/dev/null; then
        echo "error: start で起動したアプリが動いていない" >&2
        exit 1
    fi
    echo "$p"
}

title() {
    osascript -e "tell application \"System Events\" to get name of every window of (first process whose unix id is $1)" 2>/dev/null || true
}

# キーを送る直前に前面に出し、本当に前面になったかを確かめる（他のアプリにキーを送らないため）。
focus() {
    osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $1) to true" >/dev/null
    sleep 0.3
    local front
    front="$(osascript -e 'tell application "System Events" to get unix id of first process whose frontmost is true')"
    if [[ "$front" != "$1" ]]; then
        echo "error: アプリを前面に出せなかった（前面は pid $front）。キーは送らずに中止する" >&2
        exit 1
    fi
}

send_key() {
    local k="$1" mod=""
    if [[ "$k" == shift+* ]]; then
        mod=" using shift down"
        k="${k#shift+}"
    fi
    local code=""
    case "$k" in
        left) code=123 ;; right) code=124 ;; down) code=125 ;; up) code=126 ;;
        home) code=115 ;; end) code=119 ;; space) code=49 ;; esc) code=53 ;;
        pageup) code=116 ;; pagedown) code=121 ;;
    esac
    if [[ -n "$code" ]]; then
        osascript -e "tell application \"System Events\" to key code $code$mod"
    elif [[ "$k" =~ ^[a-z0-9]$ || "$k" == "+" || "$k" == "-" || "$k" == "=" ]]; then
        osascript -e "tell application \"System Events\" to keystroke \"$k\"$mod"
    else
        echo "error: 不明なキー: $1" >&2
        exit 1
    fi
}

# pid のプロセスの通常ウィンドウの CGWindowID。
window_id() {
    cat > "$STATE/winid.swift" <<'EOF'
import CoreGraphics
import Foundation
let pid = Int32(CommandLine.arguments[1])!
let list = CGWindowListCopyWindowInfo([.optionAll, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
// フルスクリーン時はツールバーなどの小さなウィンドウも同じ pid で並ぶので、いちばん大きいものを選ぶ。
var best: (id: Int, area: Double)? = nil
for w in list where (w[kCGWindowOwnerPID as String] as? Int32) == pid {
    guard let id = w[kCGWindowNumber as String] as? Int,
          let b = w[kCGWindowBounds as String] as? [String: Double] else { continue }
    let area = (b["Width"] ?? 0) * (b["Height"] ?? 0)
    if area > (best?.area ?? 0) { best = (id, area) }
}
if let best { print(best.id) }
EOF
    swift "$STATE/winid.swift" "$1" 2>/dev/null | head -1
}

cmd="${1:-}"
shift || true
case "$cmd" in
    start)
        book="${1:?本のパスを指定する}"
        if [[ -f "$STATE/pid" ]] && kill -0 "$(cat "$STATE/pid")" 2>/dev/null; then
            echo "error: 前回 start したアプリ（pid $(cat "$STATE/pid")）がまだ動いている。先に stop する" >&2
            exit 1
        fi
        (cd "$ROOT" && cargo build --release 2>&1 | tail -1)
        RUST_LOG=flippy_viewer=debug "$ROOT/target/release/flippy-viewer" "$book" >"$STATE/app.log" 2>&1 &
        echo $! >"$STATE/pid"
        p="$(cat "$STATE/pid")"
        for _ in $(seq 1 40); do
            t="$(title "$p")"
            if [[ "$t" == *" — "*/* ]]; then
                echo "started pid $p"
                echo "$t"
                exit 0
            fi
            sleep 0.5
        done
        echo "error: 20 秒待っても本が開かなかった。ログ: $STATE/app.log" >&2
        tail -20 "$STATE/app.log" >&2
        exit 1
        ;;
    title)
        title "$(pid)"
        ;;
    key)
        p="$(pid)"
        for k in "$@"; do
            focus "$p"
            send_key "$k"
            sleep "$WAIT"
            # フルスクリーンの切り替えはアニメーションが終わるまで数秒かかり、その間のキーや
            # ウィンドウサイズは当てにならない。
            if [[ "$k" == f || "$k" == esc ]]; then
                sleep 3
            fi
            printf '%-12s %s\n' "$k" "$(title "$p")"
        done
        ;;
    shot)
        out="${1:?出力先の .png を指定する}"
        p="$(pid)"
        wid="$(window_id "$p")"
        if [[ -z "$wid" ]]; then
            echo "error: ウィンドウが見つからない" >&2
            exit 1
        fi
        screencapture -x -o -l "$wid" "$out"
        # 画像を読む側の負担を減らすため、長辺 1200px に縮める。
        sips -Z 1200 "$out" >/dev/null
        echo "$out"
        ;;
    log)
        if [[ -n "${1:-}" ]]; then
            grep -E -- "$1" "$STATE/app.log" || true
        else
            cat "$STATE/app.log"
        fi
        ;;
    stop)
        p="$(cat "$STATE/pid" 2>/dev/null || true)"
        if [[ -n "$p" ]] && kill -0 "$p" 2>/dev/null; then
            kill "$p"
            echo "stopped pid $p"
        fi
        rm -f "$STATE/pid"
        ;;
    *)
        sed -n '2,16p' "$0"
        exit 1
        ;;
esac
