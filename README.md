# Flippy Viewer

大きな画像のページ切り替え速度と安定性を最優先にした、macOS / Windows 向けの最小構成コミックビューア（Rust + egui）。

## インストール（Homebrew）

対応環境: macOS、Apple Silicon（M1 以降）の Mac。[Homebrew](https://brew.sh) が必要です。

### インストール

```sh
brew install --cask dcato/tap/flippy-viewer
```

tap（[dcato/homebrew-tap](https://github.com/dcato/homebrew-tap)）の追加も、このコマンドで自動的に行われます。
アプリは `/Applications/Flippy Viewer.app` に入ります。Launchpad や Spotlight から「Flippy Viewer」で起動するか、
コマンドラインから開きます。

```sh
open -a "Flippy Viewer" ~/Comics/some-book.cbz
```

### 更新

```sh
brew update
brew upgrade --cask flippy-viewer
```

### アンインストール

```sh
brew uninstall --cask flippy-viewer
brew uninstall --zap --cask flippy-viewer   # ウィンドウの状態などの保存データも消す場合
brew untap dcato/tap                        # tap も不要になった場合
```

### 署名について

Apple の Developer ID による署名と公証はしていません（ad-hoc 署名のみ）。Homebrew でインストールすると、
インストール時に quarantine 属性を外すので、そのまま起動できます。

「開けません」「壊れているため開けません」と表示された場合は、quarantine 属性を外してください。

```sh
xattr -dr com.apple.quarantine "/Applications/Flippy Viewer.app"
```

[GitHub Release](https://github.com/dcato/flippy-viewer/releases) から zip を直接ダウンロードした場合も、
展開したアプリに同じコマンドを実行してから開いてください。

## セットアップ（macOS）

```sh
# Rust 未導入なら
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

cargo run -- ~/Comics/some-book.cbr   # フォルダ・画像・zip/cbz/rar/cbr を指定
```

## macOS アプリの作成

```sh
cargo install cargo-bundle --version 0.11.0 --locked
swift assets/generate-icon.swift
PATH="$HOME/.cargo/bin:$PATH" cargo bundle --release --format osx
open "target/release/bundle/osx/Flippy Viewer.app"
```

生成物は未署名です。Gatekeeper の警告が出る場合、ローカルで試すときは Finder でアプリを Control クリックして「開く」を選んでください。第三者ライセンス通知はアプリ内の `Contents/Resources/THIRD_PARTY_NOTICES.md` に含まれます。

## リリース（Homebrew での配布）

`Cargo.toml` の `version` を上げてコミットし、main を push してから `scripts/release.sh` を実行します。
.app のビルドと ad-hoc 署名、zip の作成、GitHub Release の作成、tap（[dcato/homebrew-tap](https://github.com/dcato/homebrew-tap)）の
Cask の更新までを行います。Cask の元は `packaging/homebrew/flippy-viewer.rb` です（`gh` で dcato にログインしておくこと）。

VS Code では推奨拡張（rust-analyzer, CodeLLDB など）を入れ、F5 でデバッグ起動できます。

## 操作

| キー | 動作 |
|---|---|
| ← / → | ページ送り（右綴じ時は ← が次ページ） |
| Space / PageDown / ↓ | 次のページ（拡大してはみ出しているときは、まず 1 画面分スクロール） |
| PageUp / Backspace / ↑ | 前のページ（同上。前のページへ戻ると、その下端から表示） |
| Home / End | 最初 / 最後 |
| J | ページ番号を指定して移動（ダイアログに全ページ数を表示） |
| L / 右クリック | ルーペ（カーソル位置を円形に 2 倍で拡大）の ON / OFF |
| 画面の左右クリック | ページ送り |
| F / F11 | フルスクリーン切替（Esc で解除） |
| R | 右綴じ / 左綴じ 切替 |
| D | 単ページ / 見開きモード切替 |
| Shift + ← / → | 見開き表示を1ページずらす |
| Ctrl + ← / → | 10 ページ進む / 戻る（本の端で止まる）。macOS では「操作スペースの切り替え」と重なるので、使うにはシステム設定 → キーボード → キーボードショートカット → Mission Control で、そのショートカットをオフにする |
| I | 情報表示 切替 |
| C | コントロールパネルの表示 / 非表示 |
| W | 幅に合わせる（もう一度押すと全体表示） |
| H | 高さに合わせる（もう一度押すと全体表示） |
| + / - | 拡大 / 縮小（1.25 倍ずつ。全体表示より小さくはしない） |
| 0 | 全体表示（ページ全体をウィンドウに収める） |
| ピンチ / ⌘ + ホイール（Windows は Ctrl + ホイール） | カーソルの位置を中心に拡大 / 縮小 |
| ドラッグ / ホイール / 2 本指スクロール | はみ出したページをスクロール（Shift + ホイールで横） |

R / D / W / H / 0 でモードを切り替えると、画面の中央に切り替えた後のモード（綴じ方向、見開き / 単ページ、
幅合わせ / 高さ合わせ / 全体表示）をアイコンで一瞬表示します。

### メニュー（macOS）

メニューバーからも同じ操作ができます。

- File: Open…（⌘O。ファイルとフォルダを選べる。複数選ぶとそれぞれ別のウィンドウで開く）、Open Recent（最近開いた 10 冊）、Close Window（⌘W）
- View: 綴じ方向、見開き、Fit Page / Fit Width / Fit Height、Zoom In / Out、ルーペ、情報表示、コントロールパネル、Enter Full Screen
- Go: ページ送り、1 ページずらす、10 ページ進む / 戻る、最初 / 最後、Go to Page…
- Window: 最小化など

チェックは前面のウィンドウの状態を表し、操作も前面のウィンドウに対して行います。メニューに表示している R や ← などの
キーは、上の表のキー操作と同じものです。

### ズームとスクロール

拡大してページがウィンドウからはみ出すと、ドラッグやホイールでスクロールできます。Space / ↓ は上から下へ 1 画面ずつ
スクロールし、下端まで来ると次の列（右綴じなら左隣）の上端へ、ページの終わりまで来ると次のページへ進みます。
ページを開いたときは上端の、読み始めの側（右綴じなら右上）から表示します。ズームの設定はページを移っても保ちます。
右下の情報表示には、ズームの種類と元画像に対する表示倍率（例: `WIDTH 87%`）が出ます。

### 本ごとの記憶

本（フォルダ / zip・cbz / rar・cbr）ごとに、最後に表示していたページと表示設定（綴じ方向、見開き、情報表示、
コントロールパネル、ズーム）を覚えていて、次に開いたときはその状態で開きます。初めて開く本は、最後に見ていた本と
同じ設定で、先頭のページから開きます。本の中の画像ファイルを指定して開いた場合は、そのページを優先します。

記憶は `~/Library/Application Support/flippy-viewer/app.ron` に、アプリの終了時と 30 秒ごとに保存します
（強制終了すると、直前 30 秒の変更は残らないことがあります）。新しい順に 1000 冊まで覚えます。

### コントロールパネル（マウス操作）

画面の下に、動画プレイヤーのようなコントロールパネルを表示します（C キーで表示 / 非表示）。

- シークバー: 現在のページの位置を示します。クリック・ドラッグした位置のページへ移動します。右綴じでは右端が最初のページです。
- ボタン: ページ番号の両側に、内側から「1 ページずらす（▶|）」「ページ送り（▶）」「10 ページ進む / 戻る（▶▶）」「最初 / 最後へ（▶▶|）」。右綴じでは左側のボタンが「次」の方向です。ウィンドウが狭いときは ▶▶ を省きます。
- ページ番号の部分やボタンの左右の余白をドラッグすると、パネルを移動できます。ウィンドウの大きさを変えても、同じ割合の位置に残ります。

見開きモードでは、ページを送った先で 1 枚の見開きの絵が 2 回に分かれてしまう場合、自動で 1 ページだけ送って
組み合わせをずらします（ページの端の絵がつながっているかで判定）。判定できない場合は通常どおり 2 ページ送ります。
仕組みと限界は [docs/spread-detection.md](./docs/spread-detection.md) を参照。

ファイルやフォルダはウィンドウへのドラッグ&ドロップでも開けます（そのウィンドウで開き直します）。macOS の `.app` は、対応する画像・ZIP/CBZ・RAR/CBR ファイルを Dock アイコンにドロップして開けます。最初のウィンドウがまだ何も開いていなければそこで、そうでなければ新しいウィンドウで開きます。

開発方針は [CLAUDE.md](./CLAUDE.md) を参照。
