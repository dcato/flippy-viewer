//! 見開きの判定: 隣り合う 2 ページが、1 枚の絵を左右に分けたものかどうか。
//!
//! デコード時（ワーカー）に、ページの左右の端を細い帯として 1 次元の輝度プロファイルにしておき
//! （[`EdgeProfile`]）、UI スレッドではそれを比べるだけにする（数百個の数値の比較）。
//!
//! 継ぎ目の両側について、次をすべて満たすときだけ「つながっている」とする。
//! 1. 元画像の高さがほぼ同じで、どちらも縦長
//! 2. 端が余白（ほぼ単色）ではない
//! 3. 継ぎ目をまたぐ差が、各ページの端の内側での自然な変化と同程度
//! 4. 端のプロファイルの形が一致する（縦の小さなずれは許す）
//!
//! 判定できない場合や迷う場合は「つながっていない」に倒す。間違えても、見開き表示の
//! ページ送りがいつもの 2 ページになるだけで済むようにするため。

/// プロファイルの縦方向の分割数。
const BINS: usize = 128;
/// 端の帯の幅（画像の幅に対する割合）。
const BAND_RATIO: f32 = 0.005;
/// 端の帯の最小幅（px）。
const BAND_MIN: u32 = 2;
/// 2 ページの元画像の高さの差として許す割合。
const MAX_HEIGHT_DIFF: f32 = 0.02;
/// これより変化の少ない端は余白（または単色）とみなして判定しない（輝度 0〜255 の標準偏差）。
const MIN_EDGE_STDDEV: f32 = 10.0;
/// 縦のずれの探索範囲（分割数）。128 分割の ±3 で高さの約 ±2.3%。
const MAX_SHIFT: isize = 3;
/// 形の一致（正規化相互相関）の下限。
const MIN_CORRELATION: f32 = 0.8;
/// 継ぎ目をまたぐ差は、端の内側での変化のこの倍までなら連続とみなす。
const SEAM_TOLERANCE: f32 = 2.0;
/// 上の比較の遊び（輝度）。ほぼ変化のない絵でも内側の変化が 0 にならないように。
const SEAM_SLACK: f32 = 4.0;

/// 片側の端: 外側の帯（端から k 列）と、そのすぐ内側の帯（次の k 列）の輝度プロファイル。
#[derive(Clone)]
struct Edge {
    outer: [f32; BINS],
    inner: [f32; BINS],
}

/// ページの左右の端のプロファイル。元画像から 1 回だけ作り、ウィンドウサイズには依存しない。
#[derive(Clone)]
pub struct EdgeProfile {
    /// 元画像のサイズ [幅, 高さ]
    size: [u32; 2],
    left: Edge,
    right: Edge,
}

impl EdgeProfile {
    /// RGBA8 の画像（行優先、`width * height * 4` バイト）から作る。サイズが合わなければ None。
    #[cfg(test)]
    pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Self> {
        Self::from_pixels(width, height, 4, rgba)
    }

    /// 1 画素 `channels` バイト（1: グレー、2: グレー + α、3: RGB、4: RGBA）の 8bit の画像
    /// （行優先）から作る。デコードしたままの形式で作れるので、RGBA に変換しなくてよい。
    /// サイズやチャンネル数が合わなければ None。
    pub fn from_pixels(width: u32, height: u32, channels: usize, pixels: &[u8]) -> Option<Self> {
        let (w, h) = (width as usize, height as usize);
        if w < 2 || h < 2 || !(1..=4).contains(&channels) || pixels.len() != w * h * channels {
            return None;
        }
        let band = ((width as f32 * BAND_RATIO).round() as u32)
            .max(BAND_MIN)
            .min(width / 2) as usize;
        // 各帯の列範囲: 左端の外側・内側、右端の外側・内側
        let ranges = [
            (0, band),
            (band, 2 * band),
            (w - band, w),
            (w - 2 * band, w - band),
        ];
        let mut sums = [[0f64; BINS]; 4];
        let mut counts = [0u32; BINS];

        for y in 0..h {
            let bin = y * BINS / h;
            counts[bin] += 1;
            let row = &pixels[y * w * channels..(y + 1) * w * channels];
            for (sum, &(x0, x1)) in sums.iter_mut().zip(&ranges) {
                let band = &row[x0 * channels..x1 * channels];
                let total: u32 = match channels {
                    3 => band
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .map(|&[r, g, b]| luma(r, g, b))
                        .sum(),
                    4 => band
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|&[r, g, b, _]| luma(r, g, b))
                        .sum(),
                    // グレー（+ α）は先頭のバイトがそのまま輝度
                    _ => band.iter().step_by(channels).map(|&v| u32::from(v)).sum(),
                };
                sum[bin] += f64::from(total) / (x1 - x0) as f64;
            }
        }

        let profile = |sum: &[f64; BINS]| {
            let mut out = [0f32; BINS];
            for ((o, &s), &c) in out.iter_mut().zip(sum).zip(&counts) {
                // 高さが BINS 未満だと空の区間ができるので、直前の値で埋める。
                *o = if c > 0 {
                    (s / f64::from(c)) as f32
                } else {
                    f32::NAN
                };
            }
            fill_gaps(&mut out);
            out
        };
        Some(Self {
            size: [width, height],
            left: Edge {
                outer: profile(&sums[0]),
                inner: profile(&sums[1]),
            },
            right: Edge {
                outer: profile(&sums[2]),
                inner: profile(&sums[3]),
            },
        })
    }
}

/// 輝度（0〜255）。
fn luma(r: u8, g: u8, b: u8) -> u32 {
    (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000
}

fn fill_gaps(values: &mut [f32; BINS]) {
    let mut last = values.iter().copied().find(|v| !v.is_nan()).unwrap_or(0.0);
    for v in values.iter_mut() {
        if v.is_nan() {
            *v = last;
        } else {
            last = *v;
        }
    }
}

/// 判定の途中経過（チューニング用に、テストやログで見る）。
#[derive(Debug, Clone, Copy)]
pub struct Score {
    /// 端の変化の小さい方（標準偏差）
    pub edge_stddev: f32,
    /// 縦のずれを探した中での最大の相関
    pub correlation: f32,
    /// そのずれでの、継ぎ目をまたぐ差
    pub seam_diff: f32,
    /// 端の内側での自然な変化
    pub inner_diff: f32,
    pub joined: bool,
}

/// `first` の直後のページが `second` のとき、2 ページが 1 枚の絵の左右かどうか。
///
/// 右綴じ（`rtl`）では `first` が右側のページなので、`first` の左端と `second` の右端が継ぎ目。
/// 左綴じではその逆。
pub fn is_joined(first: &EdgeProfile, second: &EdgeProfile, rtl: bool) -> bool {
    let Some(s) = score(first, second, rtl) else {
        return false;
    };
    log::debug!(
        "spread: joined={} stddev={:.1} corr={:.3} seam={:.1} inner={:.1}",
        s.joined,
        s.edge_stddev,
        s.correlation,
        s.seam_diff,
        s.inner_diff
    );
    s.joined
}

/// [`is_joined`] の中身。サイズが合わないなど、端を比べるまでもない場合は None。
pub fn score(first: &EdgeProfile, second: &EdgeProfile, rtl: bool) -> Option<Score> {
    let portrait = |p: &EdgeProfile| p.size[0] < p.size[1];
    let (h1, h2) = (first.size[1] as f32, second.size[1] as f32);
    if !portrait(first) || !portrait(second) || (h1 - h2).abs() > h1.max(h2) * MAX_HEIGHT_DIFF {
        return None;
    }
    let (a, b) = if rtl {
        (&first.left, &second.right)
    } else {
        (&first.right, &second.left)
    };

    let edge_stddev = stddev(&a.outer).min(stddev(&b.outer));
    let inner_diff =
        (mean_abs_diff(&a.outer, &a.inner, 0) + mean_abs_diff(&b.outer, &b.inner, 0)) / 2.0;
    let (correlation, shift) = (-MAX_SHIFT..=MAX_SHIFT)
        .map(|s| (correlation(&a.outer, &b.outer, s), s))
        .fold(
            (f32::MIN, 0),
            |best, cur| if cur.0 > best.0 { cur } else { best },
        );
    let seam_diff = mean_abs_diff(&a.outer, &b.outer, shift);

    let joined = edge_stddev >= MIN_EDGE_STDDEV
        && correlation >= MIN_CORRELATION
        && seam_diff <= SEAM_TOLERANCE * inner_diff + SEAM_SLACK;
    Some(Score {
        edge_stddev,
        correlation,
        seam_diff,
        inner_diff,
        joined,
    })
}

fn stddev(v: &[f32; BINS]) -> f32 {
    let mean = v.iter().sum::<f32>() / BINS as f32;
    (v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / BINS as f32).sqrt()
}

/// `a[i]` と `b[i + shift]` の重なる範囲での比較対象の組。
fn overlapping<'a>(
    a: &'a [f32; BINS],
    b: &'a [f32; BINS],
    shift: isize,
) -> impl Iterator<Item = (f32, f32)> + 'a {
    let skip = shift.unsigned_abs();
    let (a, b) = if shift >= 0 {
        (&a[..BINS - skip], &b[skip..])
    } else {
        (&a[skip..], &b[..BINS - skip])
    };
    a.iter().copied().zip(b.iter().copied())
}

fn mean_abs_diff(a: &[f32; BINS], b: &[f32; BINS], shift: isize) -> f32 {
    let n = BINS - shift.unsigned_abs();
    overlapping(a, b, shift)
        .map(|(x, y)| (x - y).abs())
        .sum::<f32>()
        / n as f32
}

/// 正規化相互相関（-1〜1）。どちらかが平坦なら 0。
fn correlation(a: &[f32; BINS], b: &[f32; BINS], shift: isize) -> f32 {
    let n = (BINS - shift.unsigned_abs()) as f32;
    let (sa, sb) = overlapping(a, b, shift).fold((0.0, 0.0), |(sa, sb), (x, y)| (sa + x, sb + y));
    let (ma, mb) = (sa / n, sb / n);
    let (mut cov, mut va, mut vb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in overlapping(a, b, shift) {
        cov += (x - ma) * (y - mb);
        va += (x - ma).powi(2);
        vb += (y - mb).powi(2);
    }
    if va <= f32::EPSILON || vb <= f32::EPSILON {
        return 0.0;
    }
    cov / (va * vb).sqrt()
}

#[cfg(test)]
mod tests {
    use super::{EdgeProfile, is_joined};

    /// 横 `w`、縦 `h` の画像を、座標 → 輝度の関数で作る。
    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> u8) -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let v = f(x, y);
                out.extend_from_slice(&[v, v, v, 255]);
            }
        }
        out
    }

    /// 1 枚の絵（横 2w）を左右に分けた 2 ページ。絵は縦方向に変化する縞と、横方向のなだらかな変化。
    fn split_picture(w: u32, h: u32) -> (EdgeProfile, EdgeProfile) {
        let picture = |x: u32, y: u32| {
            let stripes = ((y as f32 / h as f32 * 23.0).sin() * 80.0) as i32;
            (128 + stripes + (x as i32 * 40 / (2 * w) as i32) - 20).clamp(0, 255) as u8
        };
        let left = image(w, h, picture);
        let right = image(w, h, |x, y| picture(x + w, y));
        let profile = |rgba: &[u8]| EdgeProfile::from_rgba(w, h, rgba).expect("profile");
        (profile(&left), profile(&right))
    }

    #[test]
    fn split_picture_is_joined_in_reading_order() {
        let (left, right) = split_picture(300, 450);
        // 左綴じ: 先のページが左。右綴じ: 先のページが右。
        assert!(is_joined(&left, &right, false));
        assert!(is_joined(&right, &left, true));
        // 読む向きが逆だと、継ぎ目でない端（外側）同士を比べることになる。
        assert!(!is_joined(&left, &right, true));
    }

    #[test]
    fn blank_margins_are_never_joined() {
        let white =
            EdgeProfile::from_rgba(300, 450, &image(300, 450, |_, _| 250)).expect("profile");
        assert!(!is_joined(&white, &white, false));
        assert!(!is_joined(&white, &white, true));
    }

    #[test]
    fn unrelated_pages_are_not_joined() {
        let a = EdgeProfile::from_rgba(
            300,
            450,
            &image(300, 450, |_, y| if (y / 40) % 2 == 0 { 30 } else { 220 }),
        )
        .expect("profile");
        let b = EdgeProfile::from_rgba(300, 450, &image(300, 450, |_, y| ((y * 255) / 450) as u8))
            .expect("profile");
        assert!(!is_joined(&a, &b, false));
        assert!(!is_joined(&a, &b, true));
    }

    #[test]
    fn different_heights_or_landscape_pages_are_not_joined() {
        let (left, _) = split_picture(300, 450);
        let (_, short) = split_picture(300, 400);
        assert!(!is_joined(&left, &short, false));
        let (wide_left, wide_right) = split_picture(500, 400);
        assert!(!is_joined(&wide_left, &wide_right, false));
    }

    /// 手元の本で、隣り合うページの組ごとの判定とスコアを表示する（通常の `cargo test` では動かない）。
    /// しきい値の調整に使う。
    ///
    /// `FLIPPY_VIEWER_SPREAD=<本> FLIPPY_VIEWER_RTL=1 cargo test --release spread_samples -- --ignored --nocapture`
    /// （`FLIPPY_VIEWER_RTL=0` で左綴じとして判定する。既定は右綴じ）
    #[test]
    #[ignore]
    fn spread_samples() {
        let Some(path) = std::env::var_os("FLIPPY_VIEWER_SPREAD") else {
            return;
        };
        let rtl = std::env::var("FLIPPY_VIEWER_RTL").map_or(true, |v| v != "0");
        let (source, _) = crate::source::open(std::path::Path::new(&path)).expect("open");
        let edges: Vec<Option<EdgeProfile>> = (0..source.len())
            .map(|i| {
                let bytes = source.read(i).ok()?;
                crate::decode::decode_fit(&bytes, [64, 64]).ok()?.edges
            })
            .collect();
        for i in 0..edges.len().saturating_sub(1) {
            let score = match (&edges[i], &edges[i + 1]) {
                (Some(a), Some(b)) => super::score(a, b, rtl),
                _ => None,
            };
            let text = match score {
                Some(s) => format!(
                    "{} stddev={:5.1} corr={:6.3} seam={:5.1} inner={:5.1}",
                    if s.joined { "JOINED" } else { "      " },
                    s.edge_stddev,
                    s.correlation,
                    s.seam_diff,
                    s.inner_diff
                ),
                None => "(size mismatch or unreadable)".to_owned(),
            };
            println!(
                "{:>4}-{:<4} {:<28} {text}",
                i + 1,
                i + 2,
                source.page_name(i + 1)
            );
        }
    }

    #[test]
    fn tiny_or_malformed_images_do_not_panic() {
        assert!(EdgeProfile::from_rgba(1, 1, &[0; 4]).is_none());
        assert!(EdgeProfile::from_rgba(10, 10, &[0; 12]).is_none());
        let tiny = EdgeProfile::from_rgba(2, 3, &[128; 24]).expect("profile");
        assert!(!is_joined(&tiny, &tiny, false));
    }
}
