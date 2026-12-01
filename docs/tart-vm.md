# Tart で開発用の macOS VM を作る

[Tart](https://tart.run)（[openai/tart](https://github.com/openai/tart)。2026 年 11 月に Cirrus Labs から移管）で、このプロジェクト用の macOS VM を作る手順。

**VM を使う用途:**
- **実物を操作する確認（`verify-app`）を VM の中で行う。** キー送信やスクリーンショットが手元の作業とぶつからない。
- **まっさらな macOS で、Homebrew からのインストールと初回起動を確かめる。**

**VM を使わない用途（実機で行う）:** ページ切り替えの性能の測定、Retina / 5K での見た目の最終確認。
VM の GPU は仮想化されていて、速さも画面の倍率も実機と違う。

> この手順は Tart 2.42 と Cirrus Labs の公開イメージ（`ghcr.io/cirruslabs/...`。移管後も置き場所は同じ）を前提にしている。
> イメージの名前は macOS の版ごとに変わるので、使う前に
> [macos-image-templates](https://github.com/cirruslabs/macos-image-templates) で最新の名前を確かめること。

## 0. 前提

- Apple Silicon の Mac。macOS 27 のイメージ（ASIF 形式のディスク）を使うなら、ホストは macOS 26 以降。
- 空き容量 100GB 以上（イメージ 30GB 前後 + Rust のツールチェインと `target/`）。
- macOS の使用許諾により、同時に動かせる macOS の VM は 1 台の Mac につき 2 台まで。
- Tart のライセンスは FSL-1.1-ALv2（Fair Source。個人・小規模の利用なら無料で、組織での大規模利用には条件がある）。
  移管で変わる可能性もあるので、[openai/tart](https://github.com/openai/tart) で確かめる。

## 1. Tart を入れる

```sh
brew install openai/tools/tart
```

以前の `cirruslabs/cli/tart` は使えない（`No available formula` になる）。そのとき追加された `cirruslabs/cli` の tap は
不要なら `brew untap cirruslabs/cli` で外す。

## 2. イメージを取得して VM を作る

`-base` のイメージには Homebrew とコマンドラインツールが入っている（`-vanilla` は素の macOS）。

```sh
# macOS 26 (Tahoe)
tart clone ghcr.io/cirruslabs/macos-tahoe-base:latest flippy-dev
# macOS 27 (Golden Gate) の場合
# tart clone ghcr.io/cirruslabs/macos-golden-gate-base:latest flippy-dev
```

CPU・メモリ・ディスク・画面の大きさを設定する（ホストに合わせて調整する。下は 16 コア / 128GB の Mac の例）。

```sh
tart set flippy-dev --cpu 8 --memory 16384 --disk-size 150 --display 1920x1200
```

## 3. 起動してログインする

手元の `samples/`（git に入っていないテスト用の本）を、読み取り専用で VM に見せる。

```sh
cd ~/Documents/flippy-viewer
tart run flippy-dev --dir=samples:"$PWD/samples":ro &
```

VM の画面が開き、ユーザー `admin`（パスワード `admin`）で自動ログインする。共有したフォルダは、VM の中では
`/Volumes/My Shared Files/samples` に見える。

ホストからのコマンドの実行は `tart exec` が手軽（`-base` のイメージには Tart Guest Agent が入っているので、
SSH の鍵もパスワードも要らない）。コマンドは VM のログイン中のユーザー（`admin`）で動く。

```sh
tart exec flippy-dev sw_vers
tart exec flippy-dev sh -c 'cd ~/flippy-viewer && git pull'
```

SSH を使う場合は、最初にパスワードを変え、鍵でログインできるようにしておく。

```sh
ssh-copy-id admin@"$(tart ip flippy-dev)"
ssh admin@"$(tart ip flippy-dev)"
passwd                       # VM の中で。admin のままにしない
```

## 4. 開発ツールを入れる（VM の中で）

`tart exec flippy-dev sh -c '...'` で実行するか、VM の画面のターミナルで実行する。

```sh
xcode-select -p || xcode-select --install          # base イメージなら入っている
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source ~/.cargo/env

git clone https://github.com/dcato/flippy-viewer.git ~/flippy-viewer
cd ~/flippy-viewer
ln -s "/Volumes/My Shared Files/samples" samples   # 手元の samples/ を使う

cargo build --release        # rust-toolchain.toml に従ってツールチェインが入る。初回は 1〜2 分（8 コアの VM）
cargo test
cargo install cargo-bundle --version 0.11.0 --locked   # .app を作る確認もする場合
```

`target/` は共有フォルダに置かない（ビルドが遅くなる）。ソースは VM の中に clone し、ホストの変更は
`git push` / `git pull` でやり取りする。

## 5. 実物での確認（verify-app）の準備

`drive.sh` はキー送信に AppleScript（System Events）、撮影に `screencapture` を使うので、VM の中で権限を与える。
VM の画面で「システム設定 → プライバシーとセキュリティ」を開き、次の 2 つに追加する。

| 項目 | 追加するもの |
|---|---|
| アクセシビリティ | `drive.sh` を動かすもの: `tart exec` なら `tart-guest-agent`、SSH なら `/usr/libexec/sshd-keygen-wrapper`、VM の画面ならターミナル |
| 画面収録 | 同上 |

`tart exec` で初めて `screencapture` や AppleScript を動かすと、VM の画面に許可を求めるダイアログ
（「"tart-guest-agent" is requesting to bypass the system private window picker…」や
「"tart-guest-agent" wants access to control "System Events"」）が出て、許可するまでコマンドが止まる
（AppleScript は `AppleEvent timed out (-1712)` で失敗する）。VM の画面で Allow / OK を押す。

VM の中の画面の解像度は、`tart set --display` を指定しても 1024×768（4:3）のままになっている。4:3 では縦長のページを
2 枚、縮めずに並べられないので、フルスクリーンでも見開きにならない（アプリの仕様どおり）。見開きを確かめるために、
VM の中で横長の解像度にしておく（システム設定 → ディスプレイでもよい）。

```sh
brew install displayplacer
displayplacer list                                   # Persistent screen id と、1920x1200 の mode 番号を見る
displayplacer "id:<Persistent screen id> mode:<番号>"
```

画面がスリープ・ロックすると、キーが届かずスクリーンショットも撮れないので止めておく。

```sh
sudo pmset -a displaysleep 0 sleep 0
defaults -currentHost write com.apple.screensaver idleTime 0
```

ホストから VM の中の確認を動かし、スクリーンショットを取ってくる。`tart exec` はログインシェルを通らないので、
`drive.sh start`（中で `cargo build` する）の前に `~/.cargo/env` を読み込む。

```sh
tart exec flippy-dev sh -c '. ~/.cargo/env; cd ~/flippy-viewer && export CV_STATE=/tmp/verify &&
  D=.claude/skills/verify-app/drive.sh &&
  $D start "samples/rtl/Black Jack ni Yoroshiku v01.cbz" && $D key d f left left && $D shot /tmp/verify/spread.png; $D stop'
tart exec flippy-dev cat /tmp/verify/spread.png > spread.png
```

本ごとの記憶（`~/Library/Application Support/flippy-viewer/app.ron`）が VM の中にも残るので、2 回目以降は前回の設定
（見開きなど）で開く。手順を毎回同じ状態から始めたい場合は、`start` の前にこのファイルを消す。

確認中もホストの Mac は普通に使える（キーは VM の中のアプリにだけ届く）。

## 6. 準備ができた状態を保存する

Tart にはスナップショットの機能がないので、止めてから複製しておく（APFS の複製なので容量はほとんど増えない）。

```sh
tart stop flippy-dev
tart clone flippy-dev flippy-dev-ready
```

壊したら作り直す。

```sh
tart delete flippy-dev
tart clone flippy-dev-ready flippy-dev
```

## 7. まっさらな macOS で Homebrew からのインストールを確かめる

開発用とは別に、取得したイメージから使い捨ての VM を作る（開発ツールや過去の許可が残っていない状態で試すため）。

```sh
tart clone ghcr.io/cirruslabs/macos-tahoe-base:latest flippy-install-test
tart run flippy-install-test &
ssh admin@"$(tart ip flippy-install-test)"   # パスワード admin
```

Cirrus Labs のイメージは **Gatekeeper が無効になっている**（`spctl --status` が `assessments disabled`）ので、
そのままでは「新しい Mac で警告なしに起動できるか」を確かめられない。先に有効に戻す。

VM の中で（`tart exec flippy-install-test sh -c '...'` でもよい。その場合は先に
`eval "$(/opt/homebrew/bin/brew shellenv)"` を実行する）:

```sh
echo admin | sudo -S spctl --global-enable
spctl --status                                # assessments enabled

brew install --cask dcato/tap/flippy-viewer
xattr "/Applications/Flippy Viewer.app"      # 何も出ない（com.apple.quarantine が無い）こと
spctl -a -vv "/Applications/Flippy Viewer.app"   # rejected になる（公証していないので想定どおり）
open "/Applications/Flippy Viewer.app"       # VM の画面で、警告なしに起動すること
```

`spctl -a` の `rejected` は、公証していない ad-hoc 署名なので想定どおり。quarantine 属性が無ければ、起動時の
Gatekeeper の検査は行われないので起動できる。インストール直後は `open -a "Flippy Viewer"` では見つからない
ことがある（Launch Services への登録が済んでいない）ので、パスで開く。

確かめたら捨てる。

```sh
tart stop flippy-install-test && tart delete flippy-install-test
```

## 8. Claude Code を VM の中で動かす（任意）

VM の中なら、Claude Code の自動許可の範囲を広げても、ホストのファイルや認証情報に影響しない。VM の中で
Claude Code を入れてログインし、`~/flippy-viewer` で起動する。

- `gh` のログインなど、リリースに使う認証情報は VM に入れない（`scripts/release.sh` はホストで実行する）。
- 実物での確認は VM の画面で行われるので、確認中もホストの Mac を使える。

## 片付け

```sh
tart list                    # VM とキャッシュしたイメージの一覧
tart delete <name>
tart prune --entries=caches  # 取得したイメージのキャッシュを消す
```
