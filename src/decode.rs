//! デコード + 表示サイズへの縮小。ワーカースレッドから呼ばれる（UI スレッドでは呼ばない）。

use std::sync::Once;

use anyhow::{Context as _, Result};
use fast_image_resize as fir;

use crate::spread::EdgeProfile;

/// GPU へ送る直前の、縮小済み RGBA8 画像。
pub struct Decoded {
    /// [幅, 高さ]（ピクセル）
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
    /// 元画像のサイズ（ズーム率の表示に使う）
    pub source_size: [u32; 2],
    /// 見開きの判定に使う、元画像の左右の端のプロファイル（作れなければ None）。
    pub edges: Option<EdgeProfile>,
}

/// `image` に標準では入っていない形式のデコーダを登録する（最初の 1 回だけ）。
fn register_extra_decoders() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // JPEG XL: 以降 image::load_from_memory が JXL も判定・デコードできるようになる。
        jxl_image_rs_integration::register_image_decoding_hook();
    });
}

/// デコードを許す最大ピクセル数。`image` の既定のメモリ上限（512MiB）を RGBA8 に換算した値に合わせる。
/// それを超える JPEG / PNG / JXL などは `image` 側が "Memory limit exceeded" で断る。
const MAX_DECODE_PIXELS: u64 = 512 * 1024 * 1024 / 4;

/// 縮小後の画像（= 1 枚のテクスチャ）の最大ピクセル数。RGBA8 で約 100MB（4000x6000 がちょうど入る）。
/// 通常の表示では画面の大きさまで縮めるので届かないが、大きく拡大したときに元画像のまま GPU に
/// 送らないようにする（テクスチャはウィンドウごとに `TEXTURE_CACHE` 枚まで持つ）。
/// 上限で縮めた分は GPU が拡大して表示する。
const MAX_OUTPUT_PIXELS: u64 = 24_000_000;

/// 形式を判定して RGBA8 にデコードする。
fn decode_rgba8(bytes: &[u8]) -> Result<image::RgbaImage> {
    // AVIF は image の標準のデコーダ（C ライブラリの dav1d が必要）を使わず、avif-decode で読む。
    if image::guess_format(bytes).ok() == Some(image::ImageFormat::Avif) {
        return decode_avif(bytes).context("AVIF のデコードに失敗");
    }
    register_extra_decoders();
    Ok(image::load_from_memory(bytes)
        .context("画像のデコードに失敗")?
        .into_rgba8())
}

/// AVIF → RGBA8。10/12bit は上位 8bit に落とし、透過がなければ不透明にする。
fn decode_avif(bytes: &[u8]) -> Result<image::RgbaImage> {
    use avif_decode::Image;

    // 巨大な画像は、デコード前に寸法だけ見て断る（20000x20000 だとデコード中に数 GB 使う）。
    let meta = avif_parse::read_avif(&mut &bytes[..])?.primary_item_metadata()?;
    let (w, h) = (meta.max_frame_width.get(), meta.max_frame_height.get());
    if u64::from(w) * u64::from(h) > MAX_DECODE_PIXELS {
        anyhow::bail!("画像が大きすぎます（{w}x{h}）");
    }

    let image = avif_decode::Decoder::from_avif(bytes)?.to_image()?;
    let (width, height) = match &image {
        Image::Rgb8(i) => (i.width(), i.height()),
        Image::Rgb16(i) => (i.width(), i.height()),
        Image::Rgba8(i) => (i.width(), i.height()),
        Image::Rgba16(i) => (i.width(), i.height()),
        Image::Gray8(i) => (i.width(), i.height()),
        Image::Gray16(i) => (i.width(), i.height()),
    };
    let mut out = Vec::new();
    out.try_reserve_exact(width * height * 4)
        .context("メモリを確保できません")?;
    let hi = |v: u16| (v >> 8) as u8;
    match &image {
        Image::Rgb8(i) => i
            .pixels()
            .for_each(|p| out.extend_from_slice(&[p.r, p.g, p.b, 255])),
        Image::Rgb16(i) => i
            .pixels()
            .for_each(|p| out.extend_from_slice(&[hi(p.r), hi(p.g), hi(p.b), 255])),
        Image::Rgba8(i) => i
            .pixels()
            .for_each(|p| out.extend_from_slice(&[p.r, p.g, p.b, p.a])),
        Image::Rgba16(i) => i
            .pixels()
            .for_each(|p| out.extend_from_slice(&[hi(p.r), hi(p.g), hi(p.b), hi(p.a)])),
        Image::Gray8(i) => i.pixels().for_each(|p| {
            let v = p.value();
            out.extend_from_slice(&[v, v, v, 255]);
        }),
        Image::Gray16(i) => i.pixels().for_each(|p| {
            let v = hi(p.value());
            out.extend_from_slice(&[v, v, v, 255]);
        }),
    }
    image::RgbaImage::from_raw(width as u32, height as u32, out)
        .context("AVIF のピクセル数が合いません")
}

/// `bytes` をデコードし、`max` = [幅, 高さ]（物理ピクセル）に収まるよう縮小する。
/// 拡大はしない（拡大表示は GPU の線形補間に任せる）。
pub fn decode_fit(bytes: &[u8], max: [u32; 2]) -> Result<Decoded> {
    let rgba = decode_rgba8(bytes)?;
    let (w, h) = rgba.dimensions();
    let source_size = [w, h];
    // 縮小前の画像から作る（縮小後だとウィンドウサイズで結果が変わり、端もぼやける）。
    let edges = EdgeProfile::from_rgba(w, h, rgba.as_raw());

    let scale = (max[0] as f64 / w as f64)
        .min(max[1] as f64 / h as f64)
        .min((MAX_OUTPUT_PIXELS as f64 / (w as f64 * h as f64)).sqrt())
        .min(1.0);

    if scale >= 0.999 {
        return Ok(Decoded {
            size: [w as usize, h as usize],
            rgba: rgba.into_raw(),
            source_size,
            edges,
        });
    }

    let dw = ((w as f64 * scale).round() as u32).max(1);
    let dh = ((h as f64 * scale).round() as u32).max(1);

    let src = fir::images::Image::from_vec_u8(w, h, rgba.into_raw(), fir::PixelType::U8x4)
        .context("リサイズ元バッファの作成に失敗")?;
    let mut dst = fir::images::Image::new(dw, dh, fir::PixelType::U8x4);

    // Lanczos3: 縮小品質重視。速度が足りなければ CatmullRom に下げる。
    let opts = fir::ResizeOptions::new()
        .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::Lanczos3));
    fir::Resizer::new()
        .resize(&src, &mut dst, &opts)
        .context("リサイズに失敗")?;

    Ok(Decoded {
        size: [dw as usize, dh as usize],
        rgba: dst.into_vec(),
        source_size,
        edges,
    })
}

#[cfg(test)]
mod tests {
    use super::{MAX_OUTPUT_PIXELS, decode_fit};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for path in entries.filter_map(|e| e.ok().map(|e| e.path())) {
            if path.is_dir() {
                collect_files(&path, out);
            } else {
                out.push(path);
            }
        }
    }

    #[test]
    fn large_zoom_targets_are_capped_by_the_pixel_limit() {
        // 2500 万画素の画像を、拡大用の大きな枠でデコードしても、上限まで縮める（縦横比は保つ）。
        let img = image::RgbImage::from_pixel(5000, 5000, image::Rgb([200, 120, 40]));
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("encode");
        let d = decode_fit(&png, [16384, 16384]).expect("decode");
        let pixels = (d.size[0] * d.size[1]) as u64;
        // 縦横をピクセルに丸める分（1 行・1 列ぶん）は超えうる。
        assert!(pixels <= MAX_OUTPUT_PIXELS + 2 * 5000, "{:?}", d.size);
        assert!(pixels > MAX_OUTPUT_PIXELS * 99 / 100, "{:?}", d.size);
        assert_eq!(d.size[0], d.size[1]);
        assert_eq!(d.source_size, [5000, 5000]);
    }

    /// 手元のサンプル画像で、デコード時間と「落ちない」ことを確認する（通常の `cargo test` では動かない）。
    ///
    /// `FLIPPY_VIEWER_SAMPLES=<dir> cargo test --release decode_samples -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn decode_samples() {
        let Some(dir) = std::env::var_os("FLIPPY_VIEWER_SAMPLES") else {
            return;
        };
        let mut files = Vec::new();
        collect_files(Path::new(&dir), &mut files);
        files.sort();
        for path in files {
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let started = Instant::now();
            let result = catch_unwind(AssertUnwindSafe(|| decode_fit(&bytes, [1600, 2400])));
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            let outcome = match result {
                Ok(Ok(d)) => {
                    // FLIPPY_VIEWER_SAMPLES_OUT を指定すると、目視確認用に PNG で書き出す。
                    if let (Some(out), Some(name)) = (
                        std::env::var_os("FLIPPY_VIEWER_SAMPLES_OUT"),
                        path.file_name(),
                    ) && let Some(img) =
                        image::RgbaImage::from_raw(d.size[0] as u32, d.size[1] as u32, d.rgba)
                    {
                        let mut file = PathBuf::from(out).join(name);
                        file.set_extension("png");
                        let _ = img.save(file);
                    }
                    format!(
                        "ok   {}x{} -> {}x{}",
                        d.source_size[0], d.source_size[1], d.size[0], d.size[1]
                    )
                }
                Ok(Err(e)) => format!("err  {e:#}"),
                Err(_) => "PANIC".to_owned(),
            };
            println!(
                "{ms:8.1} ms  {:>9} B  {}  {outcome}",
                bytes.len(),
                path.strip_prefix(&dir).unwrap_or(&path).display()
            );
        }
    }
}
