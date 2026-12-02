# Flippy Viewer — macOS パフォーマンス評価レポート (v0.4.0)

- **計測日**: 2026-12-02
- **対象バージョン**: `flippy-viewer v0.4.0`（`--release`、コミット `f0a1d28` = v0.4.0 + 計測スクリプト）
- **再現手順**: [docs/benchmarks/README.md](./README.md)（`bash scripts/bench/run-macos.sh`、各場面 3 回の中央値）
- **生データ**: [data/macos-v0.4.0-20261202.tsv](./data/macos-v0.4.0-20261202.tsv)（1 回ごとの値）
- **比較対象**: [Windows 11 — v0.4.0 (2026-12-02)](./windows-v0.4.0-20261202.md)
- **改善後**: §6 の改善を入れたあとの計測は [macos-v0.4.0-improved-20261202.md](./macos-v0.4.0-improved-20261202.md)

## 1. 評価サマリー

Apple M4 Max（16 コア / 128GB）の macOS 27.2.1 で、Windows と同じ 10 通りの場面を測った。全 30 回で応答停止・異常終了・デコード失敗はなかった。

- **ページ送りは十分に速い。** 実在の単行本（1414×2000 JPEG）は平均 **20.3 ms/ページ**（Windows 68.8 ms）。150ms 間隔の連続送りでも、届いたページはすべて先読み済みだった。
- **起動から 1 ページ目までが速い。** 1 ページ目のデコード完了まで約 **270 ms**（Windows 約 1,100〜1,400 ms）。Windows で見られた wgpu の初期化の約 0.9 秒は、Metal にはない。
- **重要: 大きな画像のあと、メモリが減らない。** 8K の本では、デコードが終わった後も footprint が **約 2.9 GB** のまま残る（Windows は 185 MB まで戻る）。その大半（2.6 GB）は、解放済みの大きなメモリ領域を macOS の `libmalloc` が持ち続けているもの（`Malloc Large (empty)`）で、リークではない（§5.1）。
- **Deflate の CBZ での遅れは、Windows より大きい。** 4K の同じ画像で、Stored 比で平均 **+31%**、最大 **+84%**（Windows は +14% / +28%）。Windows のレポートの指摘（`ZipSource` の単一 Mutex）を裏付ける（§5.2）。

## 2. 評価環境とテストデータ

### 2.1 ハードウェア・ソフトウェア環境

| 項目 | 内容 |
|---|---|
| OS | macOS 27.2.1 (26B131, arm64) |
| CPU | Apple M4 Max（12 P コア + 4 E コア） |
| メモリ | 128 GB（ユニファイドメモリ。GPU のテクスチャもプロセスの footprint に入る） |
| GPU / バックエンド | M4 Max 内蔵 GPU / wgpu の Metal |
| ディスプレイ | 4K（3840×2160）を 1920×1080 相当で使用（**`pixels_per_point` = 2.0**）× 2 台 |
| ウィンドウ | 約 984×1032 pt = **約 1968×2064 px**（既定の 1000×1400 pt が画面の高さに合わせて縮む） |
| ツールチェイン | `rustc 1.100.1`（Homebrew） |
| バイナリ | 22 MB |
| ワーカー | 4 スレッド（`available_parallelism().clamp(2, 4)`） |
| 単体・UI テスト | `cargo test --release`: **69 passed / 0 failed** |

### 2.2 テストコーパスと Windows との違い

`scripts/bench/setup-corpus.sh` で作った。実在の本は Windows と同じもの（容量も一致）。

**合成した 4K / 8K の本は、Windows のレポートと中身が違う。** 解像度とページ数は同じだが、容量が 1.6 倍ほど大きい（下の表）。
生成ツール（`crates/bench-corpus`）は OS に依存しない決定的なコードなので、Windows のレポートは、commit されたものより前の版の生成ツールで作った本で測ったと考えられる。
このため 4K / 8K の数値は Windows と直接は比べず、画素数あたりの処理速度で参考程度に比べる。

| ファイル | Windows のレポート | この計測 | SHA-256（この計測） |
|---|---:|---:|---|
| `bench_4k_jpeg_stored.cbz` | 224.64 MB | 356.80 MB | `f93ef9cf…4a3f6f` |
| `bench_4k_jpeg_deflate.cbz` | 214.09 MB | 344.91 MB | `cec0120d…ef8760` |
| `bench_4k_png_stored.cbz` | 247.91 MB | 414.66 MB | `004cfc0a…b3468` |
| `bench_8k_jpeg_stored.cbz` | 260.82 MB | 410.42 MB | `47c23779…e6f01` |
| `decode_imgs/03_4k_3840x5400.jpg` | 11.23 MB | 17.52 MB | `409c6b98…5092a` |
| `decode_imgs/04_4k_3840x5400.png` | 31.96 MB | 52.76 MB | `59a4f42b…ed6` |
| `decode_imgs/05_8k_6000x8400.jpg` | 26.30 MB | 40.94 MB | `bb66aa6b…652e` |

完全なハッシュ値:

```
f93ef9cfa9f9720f17a18caccd581da4c37ecb3bca0b625a8bc039480d5d9e6f  bench_4k_jpeg_stored.cbz
cec0120d5c0fefad9359f1125c7d53ea6d5dcba86cedebbc869389d9421f8760  bench_4k_jpeg_deflate.cbz
004cfc0a8f1b0f8eb131edfce8aa00b44279714307feecd48558c63a416b3468  bench_4k_png_stored.cbz
47c2377937fb8f7f9b89a896afde14cda7b92c111c6988883f1dc477b17e6f01  bench_8k_jpeg_stored.cbz
d1d10bd137c9d19027baf368ac51c856d1a50539ebc1518782b0b7e85ef3cc5e  decode_imgs/01_peppercarrot_ep06.jpg
2de9705324b9e8f33d68d6b3650abdf83a5b208ad6f84074e251b1148e94b63c  decode_imgs/02_bj01_1414x2000.jpg
409c6b989838ac81cf5216103b62c549f8ad4b4b2d1ff5f5b110b8e05295092a  decode_imgs/03_4k_3840x5400.jpg
59a4f42b04a8dfb07aad499d8798f4cee9ea0e5223ce022bd7900c7469a23ed6  decode_imgs/04_4k_3840x5400.png
bb66aa6b9f37f47f38e123aecea40fd950b8aaceaa0af3cb695a04b81028652e  decode_imgs/05_8k_6000x8400.jpg
```

## 3. マイクロベンチマーク（`decode_samples`、出力 1600×2400 固定・単一スレッド）

OS の間で条件をそろえて比べられるのはこの表だけ。

| 画像 | 解像度変化 | Windows | macOS | macOS のスループット |
|---|---|---:|---:|---:|
| `01_peppercarrot_ep06.jpg`（同一ファイル） | 720×177（縮小なし） | 2.2 ms | **1.0 ms** | — |
| `02_bj01_1414x2000.jpg`（同一ファイル） | 1414×2000（縮小なし） | 38.9 ms | **23.2 ms** | 121.9 MP/s |
| `03_4k_3840x5400.jpg`（※中身が違う） | → 1600×2250 | 256.1 ms | **210.4 ms** | 98.6 MP/s |
| `04_4k_3840x5400.png`（※中身が違う） | → 1600×2250 | 229.4 ms | **149.3 ms** | 138.9 MP/s |
| `05_8k_6000x8400.jpg`（※中身が違う） | → 1600×2240 | 605.0 ms | **489.9 ms** | 102.9 MP/s |

- 同じファイルどうし（01・02）では、macOS が **約 1.7〜2.2 倍速い**。
- 03〜05 は macOS 側の方が情報量の多い（重い）画像だが、それでも macOS の方が速い。画素数あたりで見ると、Windows（73〜90 MP/s）に対して macOS は 99〜139 MP/s。

## 4. GUI 実測（各場面 3 回の中央値）

`RUST_LOG=flippy_viewer=debug` で起動し、AppleScript（System Events）で実際のキー（Space / End / Home / D）を送って測った。キーを送る直前に毎回アプリが前面かを確かめている。

指標の取り方:
- **Window**: 起動からウィンドウが画面に出るまで（`CGWindowList` を 5ms 間隔で見る）。
- **Page0 Wall**: 起動からログに `page 0 decoded` が出るまで。
- **メモリ**: 定常は送り終えて 2 秒後の値、ピークは終了時の `/usr/bin/time -l` の値。footprint（macOS のメモリ使用量の実態に近い値。アクティビティモニタの「メモリ」）と RSS を併記する。
- 本ごとの記憶（`app.ron`）は毎回消してから起動している（右綴じ・単ページ・先頭から始まる）。

### 4.1 シナリオ別実測値

| # | シナリオ | Window | Page0 Wall | Page0 Dec | 平均デコード (Min–Max) | 実際のキー間隔 | 定常 footprint | ピーク footprint | CPU 時間 |
|---|---|---:|---:|---:|---|---:|---:|---:|---:|
| 1 | アイドル（ファイル未指定） | 253 ms | — | — | — | — | 104 MB | 504 MB | 190 ms |
| 2 | Pepper&Carrot Ep.6（5 回 @250ms） | 247 ms | 262 ms | 7.2 ms | **9.4 ms** (6.2–13.4) | 306 ms | 187 MB | 601 MB | 390 ms |
| 3 | Black Terror #24 CBR（8 回 @250ms） | 255 ms | 269 ms | 12.6 ms | **11.0 ms** (7.0–15.3) | 291 ms | 268 MB | 687 MB | 490 ms |
| 4 | Black Terror #24 CBR（End → Home） | 260 ms | 273 ms | 12.2 ms | **9.5 ms** (6.9–13.1) | — | 252 MB | 672 MB | 380 ms |
| 5 | ブラックジャックによろしく 1 巻（15 回 @150ms） | 249 ms | 262 ms | 22.3 ms | **20.3 ms** (8.3–39.2) | 180 ms | 305 MB | 739 MB | 860 ms |
| 6 | 同（見開き ON、8 回 @250ms）※ | 259 ms | 272 ms | 22.4 ms | **21.0 ms** (8.6–33.6) | 329 ms | 303 MB | 717 MB | 740 ms |
| 7 | 4K JPEG Stored（10 回 @250ms） | 249 ms | 418 ms | 203.5 ms | **193.4 ms** (179.8–218.9) | 286 ms | **1,280 MB** | 1,706 MB | 3,810 ms |
| 8 | 4K JPEG Deflate（10 回 @250ms） | 238 ms | 494 ms | 283.5 ms | **253.5 ms** (222.8–402.3) | 286 ms | **781 MB** | 1,207 MB | 4,590 ms |
| 9 | 4K PNG Stored（5 回 @350ms） | 241 ms | 393 ms | 177.3 ms | **167.4 ms** (152.5–191.7) | 405 ms | **1,336 MB** | 1,750 MB | 2,239 ms |
| 10 | 8K JPEG Stored（5 回 @500ms） | 259 ms | 708 ms | 490.7 ms | **456.6 ms** (422.2–534.1) | 555 ms | **2,899 MB** | 3,314 MB | 6,240 ms |

- 全場面・全回で、最後のタイトルのページ番号が送ったキーの数と一致した（例: 5 は `16/209`）。キーの取りこぼしはない。
- **実際のキー間隔**は、AppleScript でキーごとに前面かを確かめる分、指定より 30〜55ms 長い（150ms 指定が 180ms）。Windows（`PostMessage`）より、少しゆっくり送っている。
- ※ 6（見開き）: ウィンドウがほぼ正方形（984×1032 pt）なので、縦長のページを 2 枚並べられず、見開き ON でも 1 ページずつ表示された（タイトルは `9/209 [Spread]`。アプリの仕様どおり）。Windows（1000×1080）でも同じだったと考えられる。見開きの性能を測るには、横長のウィンドウで測る必要がある。

### 4.2 Windows との比較（実在の本だけ）

macOS はウィンドウが約 2 倍の解像度（約 1968×2064 px と 1000×1080 px）なので、縮小先の画素数は約 4 倍になる。それでも macOS の方が速い。
なお、1414×2000 のページは macOS では縮小せずにそのまま使うので、縮小する Windows とは処理の中身が少し違う。

| シナリオ | Page0 Wall（Win → Mac） | 平均デコード（Win → Mac） |
|---|---|---|
| Pepper&Carrot Ep.6 | 1,090 → **262 ms** | 24.3 → **9.4 ms** |
| Black Terror #24 CBR | 1,141 → **269 ms** | 49.4 → **11.0 ms** |
| Black Terror #24 CBR（End → Home） | 1,297 → **273 ms** | 70.7 → **9.5 ms** |
| ブラックジャックによろしく（15 回 @150ms） | 1,195 → **262 ms** | 68.8 → **20.3 ms** |

メモリは、OS の間で比べない。Windows の Working Set には専用 GPU（VRAM）上のテクスチャが入らないが、macOS のユニファイドメモリでは footprint に入るため。

## 5. ボトルネック分析と macOS 固有の観察事項

### 5.1 大きな画像のあと、解放したメモリが `libmalloc` に残る（定常 2.9 GB）

8K の本を開いて先読みが終わった状態の `footprint` / `vmmap --summary` の内訳:

| 区分 | 量 | 意味 |
|---|---:|---|
| `Malloc Large (empty)` | **2.6 GB** | 解放済みだが OS に返されていない大きな領域 |
| Malloc（実際に確保中） | 19 MB | |
| IOSurface + graphics | 約 83 MB | テクスチャ（`TEXTURE_CACHE = 8`、1 枚約 16 MB） |
| footprint 合計 | 2.8 GB（ピーク 3.2 GB） | |

- デコード時の RGBA のバッファ（8K で 1 枚 201 MB）や縮小用のバッファを解放しても、macOS の `libmalloc` は大きな領域をキャッシュとして持ち続け、footprint から減らない。
  Windows（定常 185 MB に戻る）との違いはこれ。
- 4K Stored（1,280 MB）と 4K Deflate（781 MB）で定常値が違うのも、同時に走ったデコードの数（＝一度に確保した量）の違いがそのまま残るため。
- メモリリークではない（アプリが確保中のメモリは 19 MB だけで、ページを送っても footprint はピークを超えて増えない）。ただ、アクティビティモニタには 2.8 GB と表示され、8〜16 GB の Mac では他のアプリを圧迫する。

### 5.2 Deflate の CBZ での `ZipSource` の単一 Mutex の奪い合い

| 指標 | 4K Stored | 4K Deflate | 差 |
|---|---:|---:|---:|
| 平均デコード | 193.4 ms | 253.5 ms | **+31%** |
| 最大デコード | 218.9 ms | 402.3 ms | **+84%** |
| Page0 Wall | 418 ms | 494 ms | +76 ms |
| 定常 footprint | 1,280 MB | 781 MB | 並列度が下がっている |

- Windows（+14% / +28%）より差が大きい。デコード自体が速い分、ロックの中で行う解凍（逐次処理）の割合が大きくなるためと考えられる。

### 5.3 RAR（CBR）

- End → Home のジャンプでも平均 9.5 ms で、問題は見られなかった（52 ページ・30 MB の本）。
- Windows のレポートの、大きな RAR で途中のページを一時ファイルに展開する問題は、この本の大きさでは確かめられない。

### 5.4 起動

- ウィンドウが出るまで約 250 ms、1 ページ目のデコード完了まで約 270 ms。Windows で 0.9〜1.1 秒かかっていた wgpu の初期化（全アダプタの列挙）にあたる遅れはない。
- ファイルを指定しない起動でも、ピーク footprint は約 500 MB（Metal の初期化の一時的な確保。定常は 104 MB）。

## 6. 優先度付き改善提案

| 優先度 | 対象箇所 | 改善案 | 期待効果 |
|---|---|---|---|
| **高** | `src/loader.rs` / `src/decode.rs` | 大きな画像（例: 20 MP 超）を同時にデコードする数を 1〜2 に制限する。Windows のレポートの提案と同じ | 8K でのピーク footprint を 3.3 GB → 約 1.2 GB に抑え、§5.1 で残る量も減る |
| **高** | メモリの確保 | §5.1 への対策として、次のどちらかを試す。<br>(a) 大きなバッファを使い回す（ワーカーごとにデコード先と縮小用のバッファを持つ）<br>(b) 解放したメモリを OS に返すアロケータ（例: mimalloc）を使う | 定常 footprint を 2.9 GB → 数百 MB に戻す。(b) は依存を増やすので、CLAUDE.md の優先事項に照らして判断する |
| **中** | `src/source.rs` (`ZipSource`) | ワーカーごとに `ZipArchive` を持つか、解凍をロックの外で行う（Windows のレポートと同じ提案） | Deflate の CBZ での +31% / +84% の遅れを解消する |
| **低** | `scripts/bench/` | 合成した本のハッシュを `corpus.json` に記録し、`setup-corpus` で照合する。Windows 側は今の生成ツールで本を作り直して測り直す | OS の間で 4K / 8K の数値を比べられるようにする |
| **低** | `scripts/bench/` | 見開きの場面は、横長のウィンドウ（またはフルスクリーン）で測る | 見開き（2 枚同時のデコード・表示）を実際に測る |
