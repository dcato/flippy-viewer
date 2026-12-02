# CLAUDE.md

このリポジトリで作業する Claude（および人間）向けの開発ガイド。

## プロジェクトの目的

macOS / Windows 向けの **最小機能のコミック（画像）ビューア**。

最優先事項（この順で判断する）:

1. **大きな画像でのページ切り替えの速さ**（めくった瞬間に表示されること）
2. **アプリの安定性**（壊れた画像・巨大画像・異常な zip でも落ちない、固まらない）
3. 実装のシンプルさ

**非目標**（明示的に頼まれない限り手を出さない）: 本棚/ライブラリ管理、サムネイル一覧、メタデータ編集、
クラウド連携、テーマの作り込み、Linux 対応の作り込み、Web(wasm) 対応。

## 技術選定と理由

- **egui / eframe (0.37)** を採用。Tauri・GPUI・iced と比較検討した結果:
  - Tauri: 画像のデコードとキャッシュを WebView に任せることになり、デコード済み画像が勝手に破棄されて
    再デコードが起きるなど、切り替え性能を制御・保証しにくい。IPC 経由のコピーも発生する。
  - GPUI: API がまだ不安定で、Windows 対応も新しい。大きな画像の扱いは自前で作り込むことになる。
  - iced: 画像のキャッシュは描画エンジン内部の管理で、「今のうちに GPU に上げておく」制御が直接的でない。
    バージョン間の API 変更も大きい。
  - egui: `TextureHandle` を自分で持てる＝**どのページを GPU に置いておくかを完全に制御できる**。依存も少ない。
- 画像デコード: `image` 0.25（JPEG は内部で zune-jpeg を使う）。
  - JPEG XL: `jxl`（jxl-rs、Chrome / Firefox と同じ Rust 製デコーダ）。`jxl-image-rs-integration` で
    `image::load_from_memory` に登録している。`jxl` を直接依存に入れているのは SIMD を有効にするため。
  - AVIF: `image` の `avif-native` は C ライブラリの dav1d が必要なので使わず、`avif-decode`
    （rav1d = dav1d の Rust 移植）でデコードする。グリッド（コラージュ）形式の AVIF は未対応。
    x86 / x86_64 では rav1d のアセンブリのビルドに **nasm** が必要（Apple Silicon では不要）。
  - 巨大画像は約 1.34 億ピクセル（`image` の既定のメモリ上限 512MiB 相当）を超えるとエラーにする。
- リサイズ: `fast_image_resize` 6（SIMD、Lanczos3）。巨大なテクスチャを GPU に縮小させるとエイリアシングが出るため、CPU で縮小する。
- アーカイブ: `zip` 8（deflate のみ有効）。

## アーキテクチャ

```
[UIスレッド: app.rs]
  入力処理 / Done の取り込み → TextureHandle 化 → LRU に格納 → 描画
  ページ or 世代が変わったら loader.replace_queue(先読み計画)
        ↑ mpsc で Done (縮小済み RGBA)          ↓ Job {page, target, generation}
[ワーカー x2〜4: loader.rs]
  source.read() → decode::decode_fit() → 送信 → ctx.request_repaint()
        ↑
[source.rs]  DirSource / ZipSource（自然順ソート済みのページ列）
```

| ファイル | 役割 |
|---|---|
| `src/main.rs` | eframe の起動、ウィンドウ設定 |
| `src/app.rs` | UI スレッド側の全ロジック（入力、テクスチャ管理、先読み計画、描画、複数ウィンドウの管理）。ウィンドウごとに `Viewer` を持ち、2 枚目以降は deferred viewport |
| `src/app/view.rs` | ズームとスクロールの計算（倍率、デコード先の枠、パンの範囲、Space でのスクロール順）。描画や入力からは独立した純粋な関数だけ |
| `src/app/toast.rs` | R / D / W / H / 0 で切り替えたモードを画面中央に一瞬示す表示（アイコンは図形で描く） |
| `src/app/menu.rs` | macOS のメニューバー（`muda`）。操作は `ViewCommand` にして前面のウィンドウの `Viewer::queue` へ渡し、キー操作と同じ `Keys` の処理を通す。File > Open… は `rfd` |
| `src/app/history.rs` | 本ごとの最後のページと表示設定（`Settings`）の記憶。eframe の persistence（`App::save`）で `app.ron` に保存する。初めての本には最後に見ていた本の設定を使う |
| `src/app/controls.rs` | マウス操作用のコントロールパネル（シークバーとページ送りのボタン）。ページ移動は `Nav` を返して `Book::navigate` に任せる（キー・クリックと共通）。ボタンとシークバーはフォーカスを取らない（Space や矢印キーと二重に効くため） |
| `src/loader.rs` | デコードワーカー群、優先度付きキュー（丸ごと差し替え方式） |
| `src/decode.rs` | デコード + 表示サイズへの縮小。同時デコードの画素数の上限と、作業領域のプールもここ |
| `src/source.rs` | フォルダ / zip・cbz / rar・cbr からページ一覧とバイト列を供給（zip は開いた `ZipArchive` をプールで持つ） |
| `src/spread.rs` | 見開きの判定（ページの左右の端の輝度プロファイルを比べる）。プロファイルはデコード時にワーカーで作る |
| `src/cache.rs` | 小容量 LRU（依存なし） |
| `src/natsort.rs` | ファイル名の自然順比較（依存なし） |
| `src/macos_open_files.rs` | Finder / Dock から開かれたファイルを UI スレッドへ渡す（`App::logic` で取り込む） |
| `crates/macos-open-documents` | macOS の Apple Event（`kAEOpenDocuments`）の受信。`objc2` を使うため `unsafe` はこのクレートに隔離 |

### 性能に関する設計ルール（必ず守る）

- **UI スレッドでファイル I/O・デコード・リサイズをしない。** UI スレッドで行うのは
  `load_texture`（GPU への転送の登録）と描画だけ。
- **画面の物理ピクセルサイズ（`論理サイズ × pixels_per_point`）まで縮小してから GPU に送る。**
  4000×6000 の画像は RGBA で約 96MB あるが、縮小すれば十数 MB になる。
- **デコードで使う大きなバッファは使い回す。** macOS の malloc は、解放した大きな領域を OS に返さずに持ち続ける
  （毎回確保していた v0.4.0 では、8K の本のあと 2.9GB 使ったままに見えた）。デコード先と縮小用の作業領域は
  `decode::Scratch` のプール、読み込んだ圧縮データはワーカーごとのバッファ（`PageSource::read_into`）を使う。
  8bit の画像はデコードしたままの形式（RGB など）で縮小し、RGBA にするのは縮小後だけにする（元の大きさの RGBA を作らない）。
  経緯と数値は [docs/benchmarks/macos-v0.4.0-improved-20261202.md](docs/benchmarks/macos-v0.4.0-improved-20261202.md)。
- **同時にデコードする画素数の合計は `decode::MAX_INFLIGHT_PIXELS`（1.2 億画素）まで**（全ウィンドウで共有、待ち始めた順）。
  8K は 2 枚、4K は 4 枚まで同時に走る。デコード時間のログには、この枠を待つ時間も入る。
- zip は、開いた `ZipArchive` をプールで持ち、ワーカーごとに取り出して読む（1 つを Mutex で共有すると Deflate の解凍が直列になる）。
- **先読みは `PREFETCH = [0, 1, 2, -1, 3]` の優先順**（現在のページ → 次 → 次の次 → 前 → …）。
  ページ移動のたびにキューを丸ごと差し替え、古い要求は捨てる。
- 見開きの自動調整: 見開き表示中、送る方向の境目をまたぐ 2 ページがつながっていれば 1 ページだけ送る
  （`app::realign_spread`）。誤判定しても組み合わせがずれるだけで済むよう、判定は「つながっていない」に倒す。
  端のプロファイルは縮小前の画像からワーカーで作り、`Book::edges` に本を閉じるまで持つ（1 ページ約 2KB）。
  判定方式・テスト用の本・既知の限界は [docs/spread-detection.md](docs/spread-detection.md)。
  しきい値を変えたら、そこにある 2 冊で `spread_samples` を流し、検出数と誤判定がないことを確認して表を更新する。
- **ウィンドウサイズが変わったら 150ms のデバウンス後に `generation` を進めて作り直す。**
  新しいサイズのテクスチャが届くまでは、古いテクスチャを拡縮して表示し続ける（画面を空白にしない）。
- テクスチャの保持数は**ウィンドウごとに** `TEXTURE_CACHE = 8`。メモリが厳しい場合はこれを減らす。
  あふれたときは**先読みの範囲外のページから**古い順に追い出す（`Lru::insert_keeping`）。先読みの計画は
  ページが変わったときにしか出し直さないので、範囲内のページを追い出すと次に移動するまで読み直されない。
  そのため `TEXTURE_CACHE` は `PREFETCH` の長さより大きくしておく。
- ズーム（`view::Zoom`）は、Fit の配置に倍率を掛けてパンでずらすだけで描く。デコード先の枠は `Zoom::decode_box` で、
  幅合わせ・高さ合わせは合わせない方向を GPU の上限まで空ける（枠がページの縦横比によらず一定になり、
  ページを移っても先読みしたテクスチャをそのまま使える）。ズームの変更はウィンドウサイズの変更と同じく
  150ms のデバウンス後に `generation` を進め、それまでは今のテクスチャを拡縮して見せる。
  拡大で元画像のまま GPU に送らないよう、1 枚のテクスチャは `decode::MAX_OUTPUT_PIXELS`（約 2400 万画素）までに縮める。
- ルーペ（L / 右クリック）は、ON の間だけ表示中のページを `LOUPE_ZOOM` 倍の解像度で別にデコードし
  （`Job::loupe`、保持は `LOUPE_TEXTURES = 2` 枚）、OFF にすると解放する。届くまでは通常のテクスチャを拡大して出す。
- ワーカーや読み込みスレッドからの再描画要求は `request_repaint_of(viewport_id)` で、そのウィンドウだけに送る。
- `[profile.dev.package."*"] opt-level = 3` は消さない（debug ビルドでもデコードの速度を実用レベルに保つため）。
- 性能の評価は必ず `--release` で行う。デコード時間は `RUST_LOG=flippy_viewer=debug` で確認できる。
  Windows / macOS で同じ条件の計測は [docs/benchmarks/README.md](docs/benchmarks/README.md)
  （`scripts/bench/setup-corpus.sh` でテスト用の本を用意し、`scripts/bench/run-macos.sh` で測る。macOS では Mac を操作できなくなる）。

### 安定性に関する設計ルール

- UI 側のコードで `unwrap()` / `expect()` を使わない（clippy の `unwrap_used` で警告が出る）。
- ワーカー内の処理は `catch_unwind` で囲み、panic してもエラーとして返す（既に実装済み）。
- 読み込みに失敗したページは `errors` に記録し、画面にエラーメッセージを表示する。
  そのページは自動で再試行しない。
- `Loader` を drop するときはワーカーを join しない（UI を止めないため）。
- 新しい形式やデコーダを追加するときは、壊れたファイル・0 バイトのファイル・超巨大画像
  （例: 20000×20000）でも落ちないことを確認する。

## egui 0.37 の API に関する注意（学習データより新しい）

- エントリポイントは `eframe::App::ui(&mut self, ui: &mut egui::Ui, frame)`。
  `App::update(ctx, frame)` は 0.34 で非推奨になった。
- `Ui` は `Context` に Deref できる（`ui.input(..)` などが使える）。
- パネルは `CentralPanel::default().show_inside(ui, ..)` を使う。`show(ctx, ..)` と
  `SidePanel` / `TopBottomPanel` は非推奨で、統合された `Panel` に置き換わった。
- `Id::new` は非推奨。`Id::unique` や `IdSalt` 系を使う。
- `default_fonts` は 0.37 で default feature から外れた。ネイティブの eframe はシステムフォントの
  プロバイダ（`egui_system_font_provider`）を使うので、日本語のファイル名も表示できるはず。
  文字化け（豆腐）が出る場合は、`FontDefinitions` で Hiragino（macOS）/ Yu Gothic（Windows）を登録する。

## 雛形の状態（最初にやること）

この雛形は依存クレートをダウンロードできない環境で作成した。そのため、**`cargo build` による全体のビルド確認はまだしていない。**
確認済みなのは、依存のない `natsort.rs` と `cache.rs` の単体テストだけ。

最初のタスク:

1. `cargo build` を実行し、API の差分によるコンパイルエラーを修正する。
   特に以下の部分が怪しい:
   - `fast_image_resize` 6 の `Image::from_vec_u8` / `Resizer::resize` / `ResizeOptions`
   - `zip` 8 の `ZipArchive::by_index` と `ZipFile::size` / `name`
   - eframe 0.37 の `App::ui` のシグネチャ、`egui::Frame::NONE`、`ViewportCommand`
2. `cargo clippy --all-targets -- -D warnings` と `cargo test` が通る状態にする。
3. `cargo run --release -- <大きな画像のフォルダ>` で実際の切り替え速度を確認する。

## コマンド

```sh
cargo run -- <path>                    # デバッグ実行
cargo run --release -- <path>          # 性能確認はこちらで
RUST_LOG=flippy_viewer=debug cargo run --release -- <path>   # デコード時間をログに出す
cargo clippy --all-targets -- -D warnings
cargo test
cargo fmt
# 手元の画像フォルダで、デコード時間と壊れたファイルで落ちないことを確認する
FLIPPY_VIEWER_SAMPLES=<dir> cargo test --release decode_samples -- --ignored --nocapture
# 実際の 2 冊（samples/）で、ウィンドウを出さずに見開きのページ送りを確かめる（UI テスト）
cargo test --release ui_tests::samples_ -- --ignored
# 見開き判定のスコアを隣り合うページの組ごとに表示する（しきい値の調整用。FLIPPY_VIEWER_RTL=0 で左綴じ）
FLIPPY_VIEWER_SPREAD=<本> FLIPPY_VIEWER_RTL=1 cargo test --release spread_samples -- --ignored --nocapture
```

UI の操作の流れは `src/app/ui_tests.rs`（`egui_kittest`）で、ウィンドウを出さずにテストする。
キーを送り、表示中のページや左右の並びを `Viewer` の内部状態から確かめる。ページはワーカーで
デコードされるので、操作のたびに必要なページが届くまでフレームを回して待つ（`settle`）。
画面のピクセルは見ない（見た目の確認は下の `verify-app` で行う）。

実際に起動しての動作確認（キー送信・ウィンドウタイトル・スクリーンショット）は、プロジェクトのスキル
`verify-app`（[.claude/skills/verify-app/SKILL.md](.claude/skills/verify-app/SKILL.md)）で行う。macOS のみ。
手元の作業とぶつけずに確認したい場合や、まっさらな macOS で配布を確かめる場合は、Tart の VM を使う
（[docs/tart-vm.md](docs/tart-vm.md)）。性能の測定は VM では行わない。

## ロードマップ（優先順。上から順に、頼まれたものだけ実装する）

1. ビルドを通し、実際の画像で性能を測る（上の「最初にやること」）
2. 見開き表示（`Decoded::source_size` を使って横長ページを単独で表示、表紙を単独で表示するオプション）
3. ~~ズーム・パン~~（対応済み: 幅合わせ・高さ合わせ・任意の倍率、ドラッグ・ホイール・Space でのスクロール）
4. zip 内の Shift_JIS ファイル名への対応（`name_raw()` + `encoding_rs` で判定）
5. ~~ファイルを開くダイアログ、最近開いたファイル、ページ位置の記憶~~（対応済み: `app/menu.rs`、`app/history.rs`。macOS のみ）
6. Windows でのビルド確認と配布（MSVC ツールチェイン）。macOS は .app 化と Homebrew（自前の tap
   `dcato/homebrew-tap`）での配布まで対応済み。リリースは `scripts/release.sh`（ad-hoc 署名のみで、公証はしない）
7. ~~AVIF / JPEG XL への対応~~（対応済み）

## コーディング規約

- Rust 2024 edition、`cargo fmt` に従う。
- `unsafe` は禁止（`Cargo.toml` の `[lints]` で forbid 済み）。
- コメントとユーザー向けのエラーメッセージは日本語でよい。UI 上の固定文言は、フォントの問題が
  解決するまでは英語にしておく。
- macOS のメニューで、修飾キーなしのショートカット（R、← など）は表示だけで、押してもメニューは反応しない
  （キーはウィンドウの egui が受け取る）。⌘ 付きのものだけがメニューから実行される。キーの処理は `Keys::read` に置き、
  メニューには表示用に同じキーを付ける。
- 新しい依存を追加するときは、上の「優先事項」に照らして本当に必要か判断する。
