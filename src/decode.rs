//! デコード + 表示サイズへの縮小。ワーカースレッドから呼ばれる（UI スレッドでは呼ばない）。

use anyhow::{Context as _, Result};
use fast_image_resize as fir;

/// GPU へ送る直前の、縮小済み RGBA8 画像。
pub struct Decoded {
    /// [幅, 高さ]（ピクセル）
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
    /// 元画像のサイズ。見開き判定やズーム時の再生成に使う。
    #[allow(dead_code)]
    pub source_size: [u32; 2],
}

/// `bytes` をデコードし、`max` = [幅, 高さ]（物理ピクセル）に収まるよう縮小する。
/// 拡大はしない（拡大表示は GPU の線形補間に任せる）。
pub fn decode_fit(bytes: &[u8], max: [u32; 2]) -> Result<Decoded> {
    let img = image::load_from_memory(bytes).context("画像のデコードに失敗")?;
    let rgba = img.into_rgba8();
    let (w, h) = rgba.dimensions();
    let source_size = [w, h];

    let scale = (max[0] as f64 / w as f64)
        .min(max[1] as f64 / h as f64)
        .min(1.0);

    if scale >= 0.999 {
        return Ok(Decoded {
            size: [w as usize, h as usize],
            rgba: rgba.into_raw(),
            source_size,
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
    })
}
