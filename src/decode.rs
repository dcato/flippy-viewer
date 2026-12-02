//! デコード + 表示サイズへの縮小。ワーカースレッドから呼ばれる（UI スレッドでは呼ばない）。

use std::io::Cursor;
use std::sync::{Condvar, Mutex, Once, PoisonError};

use anyhow::{Context as _, Result};
use fast_image_resize as fir;
use image::ImageDecoder as _;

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
/// デコードの前に寸法だけ見て、これを超える画像は断る。
const MAX_DECODE_PIXELS: u64 = 512 * 1024 * 1024 / 4;

/// 縮小後の画像（= 1 枚のテクスチャ）の最大ピクセル数。RGBA8 で約 100MB（4000x6000 がちょうど入る）。
/// 通常の表示では画面の大きさまで縮めるので届かないが、大きく拡大したときに元画像のまま GPU に
/// 送らないようにする（テクスチャはウィンドウごとに `TEXTURE_CACHE` 枚まで持つ）。
/// 上限で縮めた分は GPU が拡大して表示する。
const MAX_OUTPUT_PIXELS: u64 = 24_000_000;

/// 同時にデコードしてよい画素数の合計（全ウィンドウ・全ワーカーで共有）。デコード中のメモリは
/// 画素数にほぼ比例するので、これでピークを抑える。8K（6000x8400 = 5040 万画素）は 2 枚まで、
/// 4K（3840x5400 = 2074 万画素）は 4 枚まで（= ワーカーの数）同時に走る。
/// 1 枚でこれを超える画像は、ほかに何もデコードしていなければ走らせる。
const MAX_INFLIGHT_PIXELS: u64 = 120_000_000;

/// プールに残しておく作業領域（`Scratch`）の数。ワーカーの数（ウィンドウあたり最大 4）に合わせる。
const MAX_POOLED_SCRATCH: usize = 4;

struct PixelBudget {
    state: Mutex<BudgetState>,
    cv: Condvar,
}

struct BudgetState {
    /// 同時にデコードしてよい画素数の合計（`MAX_INFLIGHT_PIXELS`）
    limit: u64,
    /// デコード中の画素数の合計
    in_flight: u64,
    /// 次に待ち始めるものに渡す整理券
    next_ticket: u64,
    /// 枠が空けば次に入れる整理券。待ち始めた順に入れる（Condvar で起きる順は決まっていないので、
    /// 整理券がないと、先に待っていた表示中のページを後から来た先読みのページが追い越すことがある）。
    serving: u64,
}

static BUDGET: PixelBudget = PixelBudget::new(MAX_INFLIGHT_PIXELS);

impl PixelBudget {
    const fn new(limit: u64) -> Self {
        Self {
            state: Mutex::new(BudgetState {
                limit,
                in_flight: 0,
                next_ticket: 0,
                serving: 0,
            }),
            cv: Condvar::new(),
        }
    }

    /// `pixels` 画素分の枠が空くまで待つ。待ち始めた順に入る。
    fn acquire(&'static self, pixels: u64) -> BudgetGuard {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let ticket = st.next_ticket;
        st.next_ticket += 1;
        while st.serving != ticket || (st.in_flight > 0 && st.in_flight + pixels > st.limit) {
            st = self.cv.wait(st).unwrap_or_else(PoisonError::into_inner);
        }
        st.in_flight += pixels;
        st.serving += 1;
        drop(st);
        // 次の整理券の人が入れるかもしれない。
        self.cv.notify_all();
        BudgetGuard {
            budget: self,
            pixels,
        }
    }
}

/// デコードの枠。drop すると枠を返す（panic したときも返る）。
struct BudgetGuard {
    budget: &'static PixelBudget,
    pixels: u64,
}

impl Drop for BudgetGuard {
    fn drop(&mut self) {
        let mut st = self
            .budget
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        st.in_flight = st.in_flight.saturating_sub(self.pixels);
        drop(st);
        self.budget.cv.notify_all();
    }
}

/// デコード先のバッファと、縮小用の作業領域（`Resizer` が内部に持つ）。
///
/// 8K の画像では 1 枚で 150MB 以上になる。デコードのたびに確保・解放すると、macOS の malloc は
/// 解放した大きな領域を OS に返さずに持ち続け、8K の本のあとは 2.9GB 使ったままに見える
/// （docs/benchmarks/macos-v0.4.0-20261202.md §5.1）。プールに戻して使い回す。
struct Scratch {
    pixels: Vec<u8>,
    resizer: fir::Resizer,
}

static SCRATCH_POOL: Mutex<Vec<Scratch>> = Mutex::new(Vec::new());

impl Scratch {
    /// プールから `len` バイトに使うものを取り出す（`pick_scratch`）。足りなければ広げて使う。
    /// プールが空なら新しく作る。
    fn take(len: usize) -> Self {
        let mut pool = SCRATCH_POOL.lock().unwrap_or_else(PoisonError::into_inner);
        let capacities: Vec<usize> = pool.iter().map(|s| s.pixels.capacity()).collect();
        match pick_scratch(&capacities, len) {
            Some(i) => pool.swap_remove(i),
            None => Self {
                pixels: Vec::new(),
                resizer: fir::Resizer::new(),
            },
        }
    }

    fn give_back(self) {
        let mut pool = SCRATCH_POOL.lock().unwrap_or_else(PoisonError::into_inner);
        if pool.len() < MAX_POOLED_SCRATCH {
            pool.push(self);
        }
    }

    /// 長さ `len` の `pixels` を返す。中身は不定（デコーダが全体を上書きする）。
    /// 一度広げた長さは縮めないので、同じかより小さい画像ではゼロ埋めも再確保も起きない。
    fn pixels(&mut self, len: usize) -> &mut [u8] {
        if self.pixels.len() < len {
            self.pixels.resize(len, 0);
        }
        &mut self.pixels[..len]
    }
}

/// 容量が `capacities` の作業領域から、`len` バイトに使うものを選ぶ。足りるものの中でいちばん小さいもの、
/// なければいちばん大きいもの（小さい画像が大きな領域を取ると、次の大きな画像が新しく確保することになるため）。
fn pick_scratch(capacities: &[usize], len: usize) -> Option<usize> {
    let indexed = || capacities.iter().copied().enumerate();
    indexed()
        .filter(|&(_, c)| c >= len)
        .min_by_key(|&(_, c)| c)
        .or_else(|| indexed().max_by_key(|&(_, c)| c))
        .map(|(i, _)| i)
}

/// `bytes` をデコードし、`max` = [幅, 高さ]（物理ピクセル）に収まるよう縮小する。
/// 拡大はしない（拡大表示は GPU の線形補間に任せる）。
///
/// 8bit のグレー / RGB / RGBA（JPEG・PNG・WebP などのほとんど）は、デコードしたままの形式で縮小し、
/// 縮小後の小さな画像だけを RGBA にする（元の大きさの RGBA を作らない）。
pub fn decode_fit(bytes: &[u8], max: [u32; 2]) -> Result<Decoded> {
    // AVIF は image の標準のデコーダ（C ライブラリの dav1d が必要）を使わず、avif-decode で読む。
    if image::guess_format(bytes).ok() == Some(image::ImageFormat::Avif) {
        let [w, h] = avif_dimensions(bytes).context("AVIF のデコードに失敗")?;
        let _budget = BUDGET.acquire(u64::from(w) * u64::from(h));
        let rgba = decode_avif(bytes).context("AVIF のデコードに失敗")?;
        let (w, h) = rgba.dimensions();
        return fit(w, h, 4, rgba.as_raw(), max, &mut fir::Resizer::new());
    }

    register_extra_decoders();
    let decoder = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .context("画像のデコードに失敗")?
        .into_decoder()
        .context("画像のデコードに失敗")?;
    let (w, h) = decoder.dimensions();
    let pixels = u64::from(w) * u64::from(h);
    if pixels > MAX_DECODE_PIXELS {
        anyhow::bail!("画像が大きすぎます（{w}x{h}）");
    }
    let _budget = BUDGET.acquire(pixels);

    let channels = match decoder.color_type() {
        image::ColorType::L8 => 1,
        image::ColorType::La8 => 2,
        image::ColorType::Rgb8 => 3,
        image::ColorType::Rgba8 => 4,
        _ => {
            // 16bit・浮動小数点は RGBA8 に変換してから縮小する（まれなので使い回しはしない）。
            let rgba = image::DynamicImage::from_decoder(decoder)
                .context("画像のデコードに失敗")?
                .into_rgba8();
            return fit(w, h, 4, rgba.as_raw(), max, &mut fir::Resizer::new());
        }
    };
    let len = usize::try_from(decoder.total_bytes()).context("画像が大きすぎます")?;
    let mut scratch = Scratch::take(len);
    let result = decoder
        .read_image(scratch.pixels(len))
        .context("画像のデコードに失敗")
        .and_then(|()| {
            let Scratch { pixels, resizer } = &mut scratch;
            fit(w, h, channels, &pixels[..len], max, resizer)
        });
    scratch.give_back();
    result
}

/// AVIF の画像サイズ。巨大な画像は、デコード前に寸法だけ見て断る（20000x20000 だとデコード中に数 GB 使う）。
fn avif_dimensions(bytes: &[u8]) -> Result<[u32; 2]> {
    let meta = avif_parse::read_avif(&mut &bytes[..])?.primary_item_metadata()?;
    let (w, h) = (meta.max_frame_width.get(), meta.max_frame_height.get());
    if u64::from(w) * u64::from(h) > MAX_DECODE_PIXELS {
        anyhow::bail!("画像が大きすぎます（{w}x{h}）");
    }
    Ok([w, h])
}

/// AVIF → RGBA8。10/12bit は上位 8bit に落とし、透過がなければ不透明にする。
fn decode_avif(bytes: &[u8]) -> Result<image::RgbaImage> {
    use avif_decode::Image;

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

/// 1 画素 `channels` バイトの 8bit の画像を、`max` に収まるよう縮小して RGBA8 にする。
fn fit(
    w: u32,
    h: u32,
    channels: usize,
    pixels: &[u8],
    max: [u32; 2],
    resizer: &mut fir::Resizer,
) -> Result<Decoded> {
    let source_size = [w, h];
    // 縮小前の画像から作る（縮小後だとウィンドウサイズで結果が変わり、端もぼやける）。
    let edges = EdgeProfile::from_pixels(w, h, channels, pixels);

    let scale = (max[0] as f64 / w as f64)
        .min(max[1] as f64 / h as f64)
        .min((MAX_OUTPUT_PIXELS as f64 / (w as f64 * h as f64)).sqrt())
        .min(1.0);

    if scale >= 0.999 {
        return Ok(Decoded {
            size: [w as usize, h as usize],
            rgba: to_rgba(channels, pixels),
            source_size,
            edges,
        });
    }

    let dw = ((w as f64 * scale).round() as u32).max(1);
    let dh = ((h as f64 * scale).round() as u32).max(1);
    let pixel_type = match channels {
        1 => fir::PixelType::U8,
        2 => fir::PixelType::U8x2,
        3 => fir::PixelType::U8x3,
        _ => fir::PixelType::U8x4,
    };
    let src = fir::images::ImageRef::new(w, h, pixels, pixel_type)
        .context("リサイズ元バッファの作成に失敗")?;
    let mut dst = fir::images::Image::new(dw, dh, pixel_type);

    // Lanczos3: 縮小品質重視。速度が足りなければ CatmullRom に下げる。
    let opts = fir::ResizeOptions::new()
        .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::Lanczos3));
    resizer
        .resize(&src, &mut dst, &opts)
        .context("リサイズに失敗")?;

    let rgba = if channels == 4 {
        dst.into_vec()
    } else {
        to_rgba(channels, dst.buffer())
    };
    Ok(Decoded {
        size: [dw as usize, dh as usize],
        rgba,
        source_size,
        edges,
    })
}

/// 1 画素 `channels` バイト（1: グレー、2: グレー + α、3: RGB、4: RGBA）の画像を RGBA8 にする。
fn to_rgba(channels: usize, pixels: &[u8]) -> Vec<u8> {
    if channels == 4 {
        return pixels.to_vec();
    }
    let n = pixels.len() / channels.max(1);
    // 先に全体を確保してから書き込む（1 画素ずつ push するより速い）。
    let mut out = vec![255u8; n * 4];
    let dst = out.as_chunks_mut::<4>().0;
    match channels {
        1 => dst.iter_mut().zip(pixels).for_each(|(d, &v)| {
            d[..3].fill(v);
        }),
        2 => dst
            .iter_mut()
            .zip(pixels.as_chunks::<2>().0)
            .for_each(|(d, &[v, a])| *d = [v, v, v, a]),
        _ => dst
            .iter_mut()
            .zip(pixels.as_chunks::<3>().0)
            .for_each(|(d, &[r, g, b])| *d = [r, g, b, 255]),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{MAX_OUTPUT_PIXELS, PixelBudget, decode_fit, pick_scratch, to_rgba};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn encode(img: image::DynamicImage, format: image::ImageFormat) -> Vec<u8> {
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), format)
            .expect("encode");
        out
    }

    /// 端に向かって明るさが変わる、縦長のテスト画像（縮小と見開き判定の両方で差が出るように）。
    fn gradient(w: u32, h: u32) -> image::RgbaImage {
        image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([
                (x * 255 / w) as u8,
                (y * 255 / h) as u8,
                ((x + y) % 256) as u8,
                200,
            ])
        })
    }

    /// 以前の方式（RGBA8 にしてから縮小）。新しい方式と結果を比べる。
    fn decode_fit_via_rgba(bytes: &[u8], max: [u32; 2]) -> (Vec<u8>, [usize; 2]) {
        use fast_image_resize as fir;
        let rgba = image::load_from_memory(bytes).expect("decode").into_rgba8();
        let (w, h) = rgba.dimensions();
        let scale = (max[0] as f64 / w as f64)
            .min(max[1] as f64 / h as f64)
            .min(1.0);
        if scale >= 0.999 {
            return (rgba.into_raw(), [w as usize, h as usize]);
        }
        let dw = ((w as f64 * scale).round() as u32).max(1);
        let dh = ((h as f64 * scale).round() as u32).max(1);
        let src = fir::images::Image::from_vec_u8(w, h, rgba.into_raw(), fir::PixelType::U8x4)
            .expect("src");
        let mut dst = fir::images::Image::new(dw, dh, fir::PixelType::U8x4);
        let opts = fir::ResizeOptions::new()
            .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::Lanczos3));
        fir::Resizer::new()
            .resize(&src, &mut dst, &opts)
            .expect("resize");
        (dst.into_vec(), [dw as usize, dh as usize])
    }

    #[test]
    fn every_8bit_layout_matches_decoding_via_rgba() {
        // グレー / グレー + α / RGB / RGBA と、RGBA に変換してから縮小する 16bit を、
        // 縮小あり・なしの両方で、以前の方式（RGBA8 にしてから縮小）と比べる。
        let base = image::DynamicImage::ImageRgba8(gradient(240, 360));
        let images = [
            ("L8", image::DynamicImage::ImageLuma8(base.to_luma8())),
            (
                "La8",
                image::DynamicImage::ImageLumaA8(base.to_luma_alpha8()),
            ),
            ("Rgb8", image::DynamicImage::ImageRgb8(base.to_rgb8())),
            ("Rgba8", base.clone()),
            ("Rgb16", image::DynamicImage::ImageRgb16(base.to_rgb16())),
        ];
        for (name, img) in images {
            let png = encode(img, image::ImageFormat::Png);
            for max in [[1000, 1000], [100, 120]] {
                let d = decode_fit(&png, max).expect(name);
                let (expected, size) = decode_fit_via_rgba(&png, max);
                assert_eq!(d.size, size, "{name} {max:?}");
                assert_eq!(d.source_size, [240, 360], "{name}");
                // 縮小の計算順の違いで ±1 はありうる。
                let worst = d
                    .rgba
                    .iter()
                    .zip(&expected)
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap_or(0);
                assert!(worst <= 1, "{name} {max:?}: max diff {worst}");
                assert!(d.edges.is_some(), "{name}");
            }
        }
        // JPEG（RGB / グレー）も同様。
        for img in [
            image::DynamicImage::ImageRgb8(base.to_rgb8()),
            image::DynamicImage::ImageLuma8(base.to_luma8()),
        ] {
            let jpeg = encode(img, image::ImageFormat::Jpeg);
            let d = decode_fit(&jpeg, [100, 120]).expect("jpeg");
            let (expected, size) = decode_fit_via_rgba(&jpeg, [100, 120]);
            assert_eq!(d.size, size);
            let worst = d
                .rgba
                .iter()
                .zip(&expected)
                .map(|(a, b)| a.abs_diff(*b))
                .max();
            assert!(worst <= Some(1), "jpeg: max diff {worst:?}");
        }
    }

    #[test]
    fn broken_empty_and_huge_images_are_errors() {
        assert!(decode_fit(&[], [100, 100]).is_err());
        let png = encode(
            image::DynamicImage::ImageRgba8(gradient(64, 64)),
            image::ImageFormat::Png,
        );
        assert!(decode_fit(&png[..png.len() / 2], [100, 100]).is_err());
        // ヘッダだけ 20000x20000 の PNG。寸法を見た時点で断り、デコード用のメモリを確保しない。
        let huge = png_header_only(20000, 20000);
        let err = decode_fit(&huge, [100, 100]).err().expect("too large");
        assert!(format!("{err:#}").contains("大きすぎ"), "{err:#}");
    }

    /// 寸法だけの PNG（画素データなし）。
    fn png_header_only(w: u32, h: u32) -> Vec<u8> {
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = !0u32;
            for &b in bytes {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }
        let mut ihdr = b"IHDR".to_vec();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8bit RGBA
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(&ihdr);
        png.extend_from_slice(&crc32(&ihdr).to_be_bytes());
        // デコーダは最初の IDAT までヘッダを読むので、空の IDAT を付ける。
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IDAT");
        png.extend_from_slice(&crc32(b"IDAT").to_be_bytes());
        png
    }

    #[test]
    fn to_rgba_expands_every_layout() {
        assert_eq!(to_rgba(1, &[7]), [7, 7, 7, 255]);
        assert_eq!(to_rgba(2, &[7, 9]), [7, 7, 7, 9]);
        assert_eq!(to_rgba(3, &[1, 2, 3]), [1, 2, 3, 255]);
        assert_eq!(to_rgba(4, &[1, 2, 3, 4]), [1, 2, 3, 4]);
    }

    #[test]
    fn scratch_is_the_smallest_that_fits_or_else_the_largest() {
        assert_eq!(pick_scratch(&[], 10), None);
        assert_eq!(pick_scratch(&[50, 20, 30], 25), Some(2));
        assert_eq!(pick_scratch(&[50, 20, 30], 20), Some(1));
        // 足りるものがなければ、いちばん大きいものを広げて使う。
        assert_eq!(pick_scratch(&[50, 20, 30], 80), Some(0));
    }

    #[test]
    fn the_pixel_budget_holds_back_a_decode_that_would_exceed_it() {
        // アプリ全体の枠（BUDGET）を使うと、同時に走るほかのテストのデコードを止めてしまうので、別に作る。
        static TEST_BUDGET: PixelBudget = PixelBudget::new(100);
        // 1 枚で上限を超える画像でも、ほかに何もなければ走れる。
        drop(TEST_BUDGET.acquire(200));

        let first = TEST_BUDGET.acquire(60);
        let (tx, rx) = mpsc::channel();
        let second = std::thread::spawn(move || {
            let guard = TEST_BUDGET.acquire(60);
            tx.send(()).expect("send");
            drop(guard);
        });
        // 合わせると上限を超えるので、1 枚目が終わるまで 2 枚目は待つ。
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
        drop(first);
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
        second.join().expect("join");
    }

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
