# Flippy Viewer

大きな画像のページ切り替え速度と安定性を最優先にした、macOS / Windows 向けの最小構成コミックビューア（Rust + egui）。

## インストール（macOS、Apple Silicon）

```sh
brew install --cask dcato/tap/flippy-viewer
brew update && brew upgrade --cask flippy-viewer   # 新しい版が出たとき
```

Apple の Developer ID による署名と公証はしていません（ad-hoc 署名のみ）。Homebrew でインストールすると
quarantine 属性を外すので、そのまま起動できます。GitHub Release から zip を直接ダウンロードした場合は、
展開後に `xattr -dr com.apple.quarantine "Flippy Viewer.app"` を実行してから開いてください。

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
| Space / PageDown / ↓ | 次のページ |
| PageUp / Backspace / ↑ | 前のページ |
| Home / End | 最初 / 最後 |
| J | ページ番号を指定して移動（ダイアログに全ページ数を表示） |
| L / 右クリック | ルーペ（カーソル位置を円形に 2 倍で拡大）の ON / OFF |
| 画面の左右クリック | ページ送り |
| F / F11 | フルスクリーン切替（Esc で解除） |
| R | 右綴じ / 左綴じ 切替 |
| D | 単ページ / 見開きモード切替 |
| Shift + ← / → | 見開き表示を1ページずらす |
| I | 情報表示 切替 |

見開きモードでは、ページを送った先で 1 枚の見開きの絵が 2 回に分かれてしまう場合、自動で 1 ページだけ送って
組み合わせをずらします（ページの端の絵がつながっているかで判定）。判定できない場合は通常どおり 2 ページ送ります。
仕組みと限界は [docs/spread-detection.md](./docs/spread-detection.md) を参照。

ファイルやフォルダはウィンドウへのドラッグ&ドロップでも開けます（そのウィンドウで開き直します）。macOS の `.app` は、対応する画像・ZIP/CBZ・RAR/CBR ファイルを Dock アイコンにドロップして開けます。最初のウィンドウがまだ何も開いていなければそこで、そうでなければ新しいウィンドウで開きます。

開発方針は [CLAUDE.md](./CLAUDE.md) を参照。
