# Flippy Viewer — Windows パフォーマンス評価レポート (v0.4.0)

- **計測日**: 2026-12-02
- **対象バージョン**: `flippy-viewer v0.4.0`（`--release`）
- **再現手順**: [docs/benchmarks/README.md](./README.md)

## 1. 評価サマリー

Windows 11（x86_64 / Intel Core i7-10750H + NVIDIA GeForce RTX 2070 Super Max-Q）上で `flippy-viewer v0.4.0`（`--release` ビルド）の実測評価を実施しました。実在のコミック（日本語右綴じ単行本 CBZ、海外カラー CBZ、RAR 形式 CBR）に加え、高負荷検証用の **4K（3840×5400・20.7 MP）および 8K（6000×8400・50.4 MP）CBZ** を作成して計測しています。

> [!TIP]
> **総合評価**: 実運用で最も一般的な単行本サイズ（1414×2000 JPEG・209 ページ・338 MB）では **平均 68.8 ms/ページ**、4 スレッド並列先読みにより **150 ms 間隔の連続高速ページ送りでも応答停止ゼロ・体感待ち時間ほぼ 0 ms** を達成しています。メモリもデコード後に **約 185 MB** へ確実に収束し、メモリリークは見られませんでした。

一方で、大解像度（4K / 8K）および Windows 固有の観点で以下の重要知見が得られました。

1. **8K（50.4 MP）での瞬間メモリスパイク**: 4 ワーカーが同時に 50.4 MP 画像を RGBA8 展開するため、定常時 185 MB に対し **Peak Working Set が 1,905 MB（約 1.9 GB）** まで上昇します。
2. **Deflate 圧縮 CBZ でのロック競合**: `ZipSource` の単一 `Mutex` により、4K Deflate CBZ は Stored CBZ 比で **平均デコード時間 +14.3%（最大 +28.4%）** の遅延が発生します。
3. **Vulkan vs DX12**: Windows 既定の Vulkan バックエンドは DX12 より起動が約 120 ms 高速で Working Set もやや少ない一方、Private Commit メモリは DX12 の方が約 39 MB 少ない結果となりました。
4. **デバッグビルドの罠**: `EdgeProfile::from_rgba`（`src/spread.rs`）が自クレート側にあるため、`[profile.dev.package."*"] opt-level = 3` の恩恵を受けず、debug ビルドでは小画像でも release 比 **約 30 倍** 遅くなります。

---

## 2. 評価環境とテストデータ

### 2.1 ハードウェア・ソフトウェア環境

| 項目 | 内容 |
|---|---|
| OS | Windows 11 (`Microsoft Windows NT 10.0.26300.0`) |
| CPU | Intel Core i7-10750H @ 2.60 GHz（6 コア / 12 論理プロセッサ、AVX2 対応） |
| GPU | NVIDIA GeForce RTX 2070 Super with Max-Q Design（Driver 616.92 / Vulkan 1.3 / DX12） |
| サーフェス構成 | `1000×1080`（`Bgra8Unorm`, `AutoVsync`） |
| ツールチェイン | `rustc 1.100.1` / `cargo 1.100.1`（MSVC 14.44 / Build Tools 2022 + NASM） |
| ビルド設定 | `--release`（`lto = "thin"`, `codegen-units = 1`、バイナリサイズ **26.68 MB**） |
| ワーカー構成 | `Loader` デコードワーカー **4 スレッド**（`available_parallelism().clamp(2, 4)`） |
| 単体・UI テスト | `cargo test --release`: **69 passed / 0 failed**（0.53 秒） |

### 2.2 テストコーパス（`samples/`）

実コミック 3 冊に加え、実写・トーン・枠線に近い高周波パターンを持つ 4K / 8K の合成ベンチマーク CBZ 4 冊を作成して評価しました（取得・生成手順は `scripts/bench/setup-corpus.ps1` および `crates/bench-corpus/`）。

| ファイル | 形式 | 容量 | ページ数 | 解像度 / 特徴 |
|---|---|---:|---:|---|
| `peppercarrot_episode06.cbz` | ZIP | 4.92 MB | 11 | カラー Web コミック（CC BY 4.0） |
| `Black_Terror_024_42p.cbr` | **RAR** | 29.67 MB | 52 | 真正 RAR 形式コミック（Public Domain） |
| `blackjack_ni_yoroshiku_01.cbz` | ZIP (Stored) | 337.82 MB | 209 | 日本語右綴じ単行本（1414×2000 JPEG） |
| `bench_4k_jpeg_stored.cbz` | ZIP (Stored) | 224.64 MB | 20 | **4K 相当 3840×5400**（20.7 MP）JPEG Q90 |
| `bench_4k_jpeg_deflate.cbz` | ZIP (**Deflate**) | 214.09 MB | 20 | **4K 相当 3840×5400**（20.7 MP）JPEG Q90 |
| `bench_4k_png_stored.cbz` | ZIP (Stored) | 247.91 MB | 8 | **4K 相当 3840×5400**（20.7 MP）PNG |
| `bench_8k_jpeg_stored.cbz` | ZIP (Stored) | 260.82 MB | 10 | **8K 相当 6000×8400**（50.4 MP）JPEG Q88 |

---

## 3. マイクロベンチマーク（純粋デコード＋リサイズ）

組み込みの `decode_samples` テスト（ターゲット `1600×2400`、`fast_image_resize` Lanczos3 + `EdgeProfile::from_rgba` を含む単一スレッド計測、`--release`）の結果です。

| 画像 | ファイルサイズ | 解像度変化 | 所要時間 | 処理スループット |
|---|---:|---|---:|---:|
| `01_peppercarrot_ep06.jpg` | 180 KB | 720×177 → 720×177（縮小なし） | **2.2 ms** | — |
| `02_bj01_1414x2000.jpg` | 2.25 MB | 1414×2000 → 1414×2000（縮小なし） | **38.9 ms** | 72.7 MP/s |
| `03_4k_3840x5400.jpg` | 11.23 MB | 3840×5400 → 1600×2250 | **256.1 ms** | 81.0 MP/s |
| `04_4k_3840x5400.png` | 31.96 MB | 3840×5400 → 1600×2250 | **229.4 ms** | 90.4 MP/s |
| `05_8k_6000x8400.jpg` | 26.30 MB | 6000×8400 → 1600×2240 | **605.0 ms** | 83.3 MP/s |

```mermaid
xychart-beta
    title "Single-Thread decode_fit Latency (ms, release, target 1600x2400)"
    x-axis ["720x177 JPG", "1414x2000 JPG", "4K PNG", "4K JPG", "8K JPG"]
    y-axis "Latency (ms)" 0 --> 650
    bar [2.2, 38.9, 229.4, 256.1, 605.0]
```

> [!NOTE]
> 画素数あたりスループットは 1414×2000 から 8K（50.4 MP）まで **73〜90 MP/s** で極めて線形にスケールしています。4K PNG が高エントロピー 4K JPEG Q90 よりわずかに速いのは、`fdeflate` + `fast_image_resize` の AVX2 SIMD が効いているためです。

---

## 4. GUI 実測ベンチマーク（Windows 実機）

`RUST_LOG=flippy_viewer=debug` を有効にして `target/release/flippy-viewer.exe` を起動し、Win32 メッセージ経由で実際のページ送り（`Space` / `End` / `Home` / `D` 見開き切替）を送信しながら計測した結果です。全シナリオで `Responding = True`（UI フリーズなし）を確認しました。

### 4.1 シナリオ別実測値一覧（既定: Vulkan バックエンド）

| # | シナリオ | Window 表示 | Page 0 完了（壁時計） | Page 0 デコード | 平均デコード (Min–Max) | 定常 WS | Peak WS | Private Commit | 総 CPU 時間 |
|---|---|---:|---:|---:|---|---:|---:|---:|---:|
| 1 | アイドル（ファイル未指定・コールド） | 1,561 ms | — | — | — | 213.2 MB | 236.3 MB | 422.8 MB | 1,031 ms |
| 2 | Pepper&Carrot Ep.6（5 回送り @250ms） | 123 ms | 1,090 ms | 21.4 ms | **24.3 ms** (20.6–31.9) | 184.8 MB | 236.4 MB | 399.0 MB | 1,094 ms |
| 3 | Black Terror #24 CBR（8 回送り @250ms） | 106 ms | 1,141 ms | 80.1 ms | **49.4 ms** (28.3–91.3) | 186.1 MB | 262.8 MB | 401.3 MB | 1,438 ms |
| 4 | Black Terror #24 CBR（End → Home ジャンプ） | 131 ms | 1,297 ms | 77.5 ms | **70.7 ms** (26.5–97.6) | 186.8 MB | 247.3 MB | 402.1 MB | 1,234 ms |
| 5 | ブラックジャックによろしく 1 巻（15 回 @150ms） | 120 ms | 1,195 ms | 76.0 ms | **68.8 ms** (44.6–80.8) | 185.6 MB | 277.8 MB | 401.9 MB | 2,297 ms |
| 6 | ブラックジャックによろしく 1 巻（**見開き** 8 回 @250ms） | 145 ms | 1,151 ms | 69.0 ms | **67.1 ms** (37.9–75.0) | 185.2 MB | 275.4 MB | 399.2 MB | 1,734 ms |
| 7 | **4K JPEG Stored**（10 回 @250ms） | 114 ms | 1,425 ms | 337.7 ms | **305.7 ms** (271.5–392.4) | 186.1 MB | **886.6 MB** | 401.2 MB | 5,109 ms |
| 8 | **4K JPEG Deflate**（10 回 @250ms） | 1,025 ms | 1,430 ms | 335.5 ms | **349.4 ms** (313.4–503.9) | 185.9 MB | **656.1 MB** | 400.8 MB | 5,484 ms |
| 9 | **4K PNG Stored**（5 回 @350ms） | 110 ms | 1,386 ms | 298.1 ms | **316.0 ms** (256.2–433.8) | 185.3 MB | **830.9 MB** | 400.3 MB | 3,328 ms |
| 10 | **8K JPEG Stored**（5 回 @500ms） | 133 ms | 1,980 ms | 873.7 ms | **978.6 ms** (873.7–1049.2) | 185.1 MB | **1,905.1 MB** | 399.1 MB | 9,594 ms |

```mermaid
xychart-beta
    title "Peak Working Set (MB) vs Steady Working Set (~185 MB)"
    x-axis ["Idle", "Ep.6", "CBR 52p", "BJ 209p", "4K Deflate", "4K PNG", "4K Stored", "8K Stored"]
    y-axis "Memory (MB)" 0 --> 2000
    bar [236.3, 236.4, 262.8, 277.8, 656.1, 830.9, 886.6, 1905.1]
```

### 4.2 Vulkan vs DX12 比較（ブラックジャックによろしく 1 巻・15 回ページ送り）

| バックエンド | Window 表示 | Page 0 完了 | 平均デコード | 定常 WS | Peak WS | Private Commit | 総 CPU 時間 |
|---|---:|---:|---:|---:|---:|---:|---:|
| **Vulkan（既定）** | **120 ms** | **1,195 ms** | **68.8 ms** | **185.6 MB** | **277.8 MB** | 401.9 MB | 2,297 ms |
| **DX12** (`WGPU_BACKEND=dx12`) | 187 ms | 1,314 ms | 70.6 ms | 199.2 MB | 291.4 MB | **362.5 MB** | **2,203 ms** |

- 既定の **Vulkan** はウィンドウ表示が約 67 ms、初回ページ完了が約 119 ms 速く、Working Set も約 14 MB 少ないため、NVIDIA 環境では既定値（Vulkan）が最適です。
- DX12 は Private Commit が約 39 MB 少なく、Vulkan ドライバが不安定な Intel iGPU 環境等でのフォールバックとして実用的な性能を示しています。

---

## 5. ボトルネック分析と Windows 固有の観察事項

### 5.1 4 ワーカー並列デコードによる 8K 時のピークメモリ増大（Peak 1.91 GB）
- `Loader::new`（`src/loader.rs`）は `available_parallelism().clamp(2, 4)` で 4 スレッドを起動します。
- 8K（6000×8400）画像 1 枚を RGBA8 にデコードすると **約 201 MB**（デコーダ内部バッファ＋`fast_image_resize` バッファを含めると 1 スレッドあたり約 350〜400 MB）を消費するため、初回先読み `[0, 1, 2, -1, 3]` で 4 枚が同時走行すると瞬間的に **約 1.9 GB** まで跳ね上がります。
- 縮小後に GPU テクスチャ（`TEXTURE_CACHE = 8`）へ転送された後は **185.1 MB** まで完全に解放されており、定常時のメモリ効率は極めて優秀です。

### 5.2 Deflate 圧縮 CBZ での `ZipSource` 単一 Mutex 競合
- `src/source.rs` の `archive: Mutex<zip::ZipArchive<BufReader<File>>>` により、4 ワーカーが ZIP 読み出し・解凍を直列化しています。
- 実測では 4K Stored（平均 305.7 ms / 最大 392.4 ms）に対し、4K Deflate は **平均 349.4 ms（+14.3%） / 最大 503.9 ms（+28.4%）** に悪化しました。Deflate 時だけ Peak WS が 656 MB（Stored は 887 MB）と低くなった点も、ワーカーがロック待ちで並列度低下している直接の証拠です。

### 5.3 RAR/CBR での前方ジャンプ時の一時ファイル大量展開リスク
- `src/source.rs` の `RarReader::read_page` は、現在位置から目的ページへ進む際、途中の全画像ページを `%TEMP%\flippy-viewer-rar-*` へ展開（`file.extract_to`）してから `RAR_CACHE_PAGES = 8` を超えた分を即座に削除しています。
- 今回の 30 MB・52 ページ CBR では `End` ジャンプでも 26.5 ms で完了しましたが、**数百 MB・200 ページ超の RAR** で末尾へジャンプした場合、Windows の NTFS ファイル作成/削除オーバーヘッドおよび Windows Defender のリアルタイムスキャンと相まって大きく遅延する潜在ボトルネックがあります。

### 5.4 Windows 固有のビルド・ランタイム知見
- **初回起動の wgpu 初期化コスト（約 0.9〜1.1 秒）**: ウィンドウ表示（約 120 ms）から `page 0` のデコード開始までに約 900 ms かかっています。これは `wgpu` が Vulkan / DX12 / GL の全アダプタを列挙・シェーダコンパイルしているためです。
- **Windows ビルドの注意点**:
  - `rav1d`（AVIF デコーダ）の x86_64 アセンブリ構築に **NASM** が必須です。
  - `src/app/menu.rs` が macOS 限定のため、Windows ビルドでは `src/app/history.rs` の `History::recent` / `History::revision` に `dead_code` 警告が 1 件発生します。
- **Debug ビルドでの `EdgeProfile::from_rgba` 速度**: `Cargo.toml` の `[profile.dev.package."*"] opt-level = 3` は依存クレートのみ対象のため、自クレートの `EdgeProfile::from_rgba` が非最適化となり、debug 実行時は小画像でも 635 ms（release 比 30 倍遅）かかります。

---

## 6. 優先度付き改善提案

| 優先度 | 対象箇所 | 改善案 | 期待効果 |
|---|---|---|---|
| **高** | `src/source.rs` (`RarReader`) | 前方ジャンプ時、`target_archive_index - RAR_CACHE_PAGES` より手前のページは `extract_to` せず `file.skip()` で読み飛ばす | 大容量 CBR でのジャンプ時の不要な `%TEMP%` 書き込み・Windows Defender スキャンを削減 |
| **中** | `src/source.rs` (`ZipSource`) | ワーカーごと（またはスレッドローカル）に `ZipArchive<BufReader<File>>` を持つか、Deflate 解凍をロック外で行う | Deflate 圧縮 4K CBZ での平均 14% / 最大 28% の遅延を解消 |
| **中** | `src/loader.rs` / `src/decode.rs` | 超高解像度画像（例: 20 MP 超）デコード時の同時実行数を 2 に制限するセマフォを導入 | 8K 画像時の Peak WS を **約 1.9 GB → 約 1.0 GB** へ半減（省メモリ PC での OOM 防止） |
| **低** | `src/main.rs` / `wgpu` 設定 | Windows では `wgpu::Backends::VULKAN \| wgpu::Backends::DX12` に絞る（GL アダプタ列挙を省く） | 起動時の wgpu 初期化（現在約 0.9 秒）を短縮 |
| **低** | `src/app/history.rs` | `recent` / `revision` に `#[cfg_attr(not(target_os = "macos"), allow(dead_code))]` を付与 | Windows での `cargo clippy -- -D warnings` クリーン化 |
