# Flippy Viewer

大きな画像のページ切り替え速度と安定性を最優先にした、macOS / Windows 向けの最小構成コミックビューア（Rust + egui）。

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

生成物は未署名です。Gatekeeper の警告が出る場合、ローカルで試すときは Finder でアプリを Control クリックして「開く」を選んでください。配布する場合は Developer ID 署名と notarization が別途必要です。第三者ライセンス通知はアプリ内の `Contents/Resources/THIRD_PARTY_NOTICES.md` に含まれます。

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
