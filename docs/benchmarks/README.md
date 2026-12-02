# Flippy Viewer パフォーマンス計測手順書（Windows / macOS 共通）

Flippy Viewer のデコード速度・ページ送り応答性・メモリ使用量を、Windows と macOS の両環境で再現性高く計測するための手順書です。

## 構成

| パス | 役割 |
|---|---|
| `crates/bench-corpus/` | OS 非依存の補助ツール（4K/8K 合成 CBZ の決定論的生成、PDF→CBZ 無劣化抽出、`decode_imgs` 抽出、`corpus.json` の SHA-256 との照合） |
| `scripts/bench/corpus.json` | テストコーパス定義（ダウンロード元 URL・ライセンス・合成仕様） |
| `scripts/bench/setup-corpus.ps1` / `.sh` | `/samples/` にテストコーパスを構築するスクリプト（Windows / macOS） |
| `scripts/bench/run-windows.ps1` | Windows 向け一括ベンチマーク（テスト・`decode_samples`・全 11 GUI シナリオ・Vulkan/DX12 比較） |
| `scripts/bench/measure-gui.ps1` | Windows 向け 1 シナリオ GUI 計測ヘルパー |
| `scripts/bench/run-macos.sh` | macOS 向け一括ベンチマーク（テスト・`decode_samples`・Windows と同じ 10 の GUI シナリオ × 3 回） |
| `scripts/bench/winwait.swift` | `run-macos.sh` が使う、ウィンドウが画面に出た時刻を取る補助（初回に `target/bench-tools/` へビルド） |
| `docs/benchmarks/<os>-v<ver>-<yyyymmdd>.md` | 計測レポートのアーカイブ |

> **テストコーパスを Git / Git LFS に入れない理由**: 合計約 1.33 GB あるため GitHub Free の LFS 無料枠（1 GB）を超過します。代わりに `setup-corpus` スクリプト＋決定論的生成ツールで `/samples/`（`.gitignore` 対象）に毎回同一条件を再構築します。

---

## 前提条件

### Windows
- Rust ツールチェイン（`rust-toolchain.toml` に準拠）
- Visual Studio 2022 Build Tools（C++ によるデスクトップ開発 / MSVC `link.exe`）
- **NASM**（`rav1d` の x86_64 アセンブリビルドに必要。`PATH` に通っていること）
- `curl.exe`（Windows 10/11 標準搭載）

### macOS
- Rust ツールチェイン + Xcode Command Line Tools
- `curl`（macOS 標準搭載）
- GUI 計測時の自動キー送信（`osascript`）を使う場合、実行するターミナルに **システム設定 → プライバシーとセキュリティ → アクセシビリティ** の許可が必要

---

## 実行手順

### 1. テストコーパスの構築（初回のみ）

**Windows (PowerShell):**
```powershell
powershell -ExecutionPolicy Bypass -File scripts/bench/setup-corpus.ps1
```

**macOS (Terminal):**
```sh
bash scripts/bench/setup-corpus.sh
```

- 既に `samples/` に存在するファイルはスキップされます（作り直す場合は `-Force` / `--force` を付与）。
- 最後に `bench-corpus verify` で、全ファイルを `corpus.json` の SHA-256 と照合します。合成の本や抽出した画像が合わない場合は失敗します（生成ツールの版が違うので、記録済みのレポートとは比べられません）。
- オフラインで合成 4K/8K CBZ だけ生成したい場合は `-SkipDownloads` / `--skip-downloads` を指定します。

### 2. ベンチマークの実行

**Windows (PowerShell):**
```powershell
# フル計測（リリースビルド + 単体テスト + decode_samples + 全11 GUIシナリオ）
powershell -ExecutionPolicy Bypass -File scripts/bench/run-windows.ps1

# 既にビルド済みで短時間に確認したい場合（代表3シナリオのみ）
powershell -ExecutionPolicy Bypass -File scripts/bench/run-windows.ps1 -SkipBuild -SkipTests -Quick
```

**macOS (Terminal):**
```sh
# フル計測
bash scripts/bench/run-macos.sh

# 短時間確認（代表3シナリオのみ）
bash scripts/bench/run-macos.sh --skip-build --skip-tests --quick

# 回数（既定 3。場面ごとに中央値を取る）や、場面の絞り込み（ラベルの一部）
bash scripts/bench/run-macos.sh --runs 5 --only "4K"
```

- 結果は `target/bench/macos-<日時>/` に出力されます（`summary.md`: 場面ごとの中央値、`raw.tsv`: 1 回ごとの値、`logs/`: アプリのログ）。
- **計測中は Mac を操作しないでください。** キーは前面のアプリに送られます。キーを送る直前に毎回 Flippy Viewer が前面にあるかを確かめ、前面でなければその回を中止します（`aborted` として記録され、中央値からは除かれます）。
- 本ごとの記憶（`~/Library/Application Support/flippy-viewer/app.ron`）は最初に退避し、毎回消してから起動します（右綴じ・単ページ・先頭から始まる）。終了時に元に戻します。Flippy Viewer が動いている間は始めません。
- メモリは RSS と footprint（`footprint` / `/usr/bin/time -l` の `peak memory footprint`）の両方を記録します。macOS では footprint がアクティビティモニタの「メモリ」に相当し、GPU のテクスチャも含みます。

---

## 計測結果の見方と OS 間比較の注意点

1. **必ず `--release` で評価する**
   - `Cargo.toml` の `[profile.dev.package."*"] opt-level = 3` は依存クレートのみ対象のため、`debug` ビルドでは自クレート内の `EdgeProfile::from_rgba`（`src/spread.rs`）が非最適化となり極端に遅くなります。
2. **純粋な CPU デコード速度の比較には `decode_samples` を使う**
   - `decode_samples` は出力先を `1600×2400` 固定で計測するため、ディスプレイ解像度や `pixels_per_point` の差を排除して Windows / macOS を比較できます。
3. **GUI 実測で OS 間比較する際はディスプレイ倍率を記録する**
   - `decode_fit` はウィンドウの物理ピクセルサイズ（論理サイズ × `pixels_per_point`）に縮小します。macOS（Retina 2.0x）と Windows（1.0x / 1.25x / 1.5x）では縮小先解像度が異なるため、レポートには OS・解像度・スケール倍率を併記してください。
4. **メモリの値は OS 間で比べない**
   - Windows の Working Set には専用 GPU（VRAM）上のテクスチャが入りませんが、macOS（ユニファイドメモリ）の footprint には入ります。また macOS の `libmalloc` は解放した大きな領域を手放さないため、大きな画像のあとは定常値が下がりません（[macOS のレポート](./macos-v0.4.0-20261202.md) §5.1）。
5. **合成コーパスは、生成ツールの版が同じものどうしで比べる**
   - Windows v0.4.0 のレポートの合成 4K / 8K は、現在の `bench-corpus` が生成するものと容量が異なります（[macOS のレポート](./macos-v0.4.0-20261202.md) §2.2）。現在の値は `corpus.json` に記録してあり、`setup-corpus` が照合します。
6. **レポートの保存規則**
   - 新たに計測した場合は `docs/benchmarks/<windows|macos>-v<version>-<YYYYMMDD>.md` として保存し、下の索引に追記します。

---

## 計測レポート一覧

- [Windows 11 — v0.4.0 (2026-12-02)](./windows-v0.4.0-20261202.md)
- [Windows 11 — v0.4.0 + 改善 (2026-12-02)](./windows-v0.4.0-improved-20261202.md)（改善前との比較）
- [macOS 27 (Apple M4 Max) — v0.4.0 (2026-12-02)](./macos-v0.4.0-20261202.md)（生データ: [data/macos-v0.4.0-20261202.tsv](./data/macos-v0.4.0-20261202.tsv)）
- [macOS 27 (Apple M4 Max) — v0.4.0 + 改善 (2026-12-02)](./macos-v0.4.0-improved-20261202.md)（改善前との比較。生データ: [data/macos-v0.4.0-improved-20261202.tsv](./data/macos-v0.4.0-improved-20261202.tsv)）
