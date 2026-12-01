//! ズームとスクロール（パン）の計算。描画・入力・デコードからは独立した、純粋な計算だけを置く。
//!
//! 表示は「ページ全体が収まる配置（Fit）」を基準にして、それに倍率を掛け、パンの分だけずらしたもの。
//! パンは、ページ全体（見開きなら 2 ページ）の中心の、表示領域の中心からのずれ（論理 pt）で持つ。
//! ページが表示領域より小さい方向は中央に置き、はみ出す方向だけ動かせる。

use egui::Vec2;

/// 拡大のしかた。
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) enum Zoom {
    /// ページ全体（見開きなら 2 ページ）がウィンドウに収まる大きさ（既定）
    Fit,
    /// 幅をウィンドウに合わせる（縦にはみ出した分はスクロール）
    FitWidth,
    /// 高さをウィンドウに合わせる（横にはみ出した分はスクロール）
    FitHeight,
    /// Fit に対する倍率（1 より大きい）
    Scale(f32),
}

/// + / - キー 1 回あたりの倍率の変化。
pub(super) const ZOOM_STEP: f32 = 1.25;
/// Fit に対する最大の倍率。
pub(super) const MAX_ZOOM: f32 = 8.0;
/// Space / ↓ で 1 回にスクロールする量（表示領域に対する割合）。前の画面と少し重ねる。
const SCROLL_STEP: f32 = 0.85;
/// これより小さいはみ出し・残りは無いものとみなす（丸め誤差で止まらないように）。
const EPSILON: f32 = 0.5;

impl Zoom {
    /// Fit の配置に掛ける倍率。`content` は Fit で配置したときのページ全体の大きさ。
    pub fn scale(self, view: Vec2, content: Vec2) -> f32 {
        let ratio = |v: f32, c: f32| if c > 0.0 { (v / c).max(1.0) } else { 1.0 };
        match self {
            Zoom::Fit => 1.0,
            Zoom::FitWidth => ratio(view.x, content.x),
            Zoom::FitHeight => ratio(view.y, content.y),
            Zoom::Scale(s) => s,
        }
    }

    /// デコード先の枠（物理ピクセル）。ページはこの枠に収まるよう縮小される（拡大はしない）。
    ///
    /// 幅合わせ・高さ合わせでは、合わせない方向を GPU の上限まで空ける。こうすると枠がページごとの
    /// 縦横比によらず一定になり、先読みしたテクスチャをページが変わっても作り直さずに使える。
    pub fn decode_box(self, view_px: [u32; 2], max_side: u32) -> [u32; 2] {
        let max = max_side.max(1);
        let [w, h] = view_px.map(|v| v.clamp(1, max));
        let scaled = |v: u32, s: f32| ((v as f32 * s).round() as u32).clamp(1, max);
        match self {
            Zoom::Fit => [w, h],
            Zoom::FitWidth => [w, max],
            Zoom::FitHeight => [max, h],
            Zoom::Scale(s) => [scaled(view_px[0], s), scaled(view_px[1], s)],
        }
    }

    /// 今の倍率 `current`（Fit に対する）から `factor` 倍にしたもの。
    /// Fit 以下になったら Fit に戻す（Fit より小さくする用途はないため）。
    pub fn scaled_by(current: f32, factor: f32) -> Zoom {
        let s = (current * factor).min(MAX_ZOOM);
        if s <= 1.0 + 1e-3 {
            Zoom::Fit
        } else {
            Zoom::Scale(s)
        }
    }

    /// 情報表示に出す名前。
    pub fn label(self) -> &'static str {
        match self {
            Zoom::Fit => "FIT",
            Zoom::FitWidth => "WIDTH",
            Zoom::FitHeight => "HEIGHT",
            Zoom::Scale(_) => "ZOOM",
        }
    }
}

/// はみ出している量の半分（パンで動かせる範囲）。はみ出していない方向は 0。
fn limit(content: Vec2, view: Vec2) -> Vec2 {
    let over = (content - view) * 0.5;
    Vec2::new(
        if over.x > EPSILON { over.x } else { 0.0 },
        if over.y > EPSILON { over.y } else { 0.0 },
    )
}

/// はみ出しているか（スクロールできるか）。
pub(super) fn overflows(content: Vec2, view: Vec2) -> bool {
    limit(content, view) != Vec2::ZERO
}

/// パンを動かせる範囲に収める。
pub(super) fn clamp_pan(pan: Vec2, content: Vec2, view: Vec2) -> Vec2 {
    let lim = limit(content, view);
    Vec2::new(pan.x.clamp(-lim.x, lim.x), pan.y.clamp(-lim.y, lim.y))
}

/// ページを開いたときの位置。上端で、横にはみ出す場合は読み始めの側（右綴じなら右端）。
/// `at_end` なら逆に、下端で読み終わりの側（前のページへ戻ったとき用）。
pub(super) fn start_pan(content: Vec2, view: Vec2, rtl: bool, at_end: bool) -> Vec2 {
    let lim = limit(content, view);
    // パンが正 = ページが右・下にずれる = 左端・上端が見える。
    let start = Vec2::new(if rtl { -lim.x } else { lim.x }, lim.y);
    if at_end { -start } else { start }
}

/// 読む方向に 1 画面分進めた位置。上から下へ読み、下端まで来たら次の列（右綴じなら左隣）の上端へ移る。
/// これ以上進めなければ None（次のページへ）。
pub(super) fn scroll_forward(pan: Vec2, content: Vec2, view: Vec2, rtl: bool) -> Option<Vec2> {
    let lim = limit(content, view);
    let step = view * SCROLL_STEP;
    if pan.y > -lim.y + EPSILON {
        return Some(Vec2::new(pan.x, (pan.y - step.y).max(-lim.y)));
    }
    // 横の読み終わりの位置と、そこへ向かう向き（右綴じは左へ読む = ページが右へずれる）
    let (end, dir) = if rtl { (lim.x, 1.0) } else { (-lim.x, -1.0) };
    if (end - pan.x) * dir > EPSILON {
        let x = pan.x + dir * step.x;
        let x = if dir > 0.0 { x.min(end) } else { x.max(end) };
        return Some(Vec2::new(x, lim.y));
    }
    None
}

/// [`scroll_forward`] の逆。これ以上戻れなければ None（前のページへ）。
pub(super) fn scroll_backward(pan: Vec2, content: Vec2, view: Vec2, rtl: bool) -> Option<Vec2> {
    let lim = limit(content, view);
    let step = view * SCROLL_STEP;
    if pan.y < lim.y - EPSILON {
        return Some(Vec2::new(pan.x, (pan.y + step.y).min(lim.y)));
    }
    let (start, dir) = if rtl { (-lim.x, -1.0) } else { (lim.x, 1.0) };
    if (start - pan.x) * dir > EPSILON {
        let x = pan.x + dir * step.x;
        let x = if dir > 0.0 {
            x.min(start)
        } else {
            x.max(start)
        };
        return Some(Vec2::new(x, -lim.y));
    }
    None
}

/// 倍率を `ratio` 倍にしたときのパン。`anchor`（表示領域の中心からの位置）の下にある絵が動かないようにする。
pub(super) fn zoom_pan(pan: Vec2, anchor: Vec2, ratio: f32) -> Vec2 {
    anchor - (anchor - pan) * ratio
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Vec2 = Vec2::new(1000.0, 800.0);

    #[test]
    fn fit_modes_scale_up_only_the_side_that_is_not_filled() {
        // 縦長のページ（高さで収まっている）
        let content = Vec2::new(500.0, 800.0);
        assert_eq!(Zoom::Fit.scale(VIEW, content), 1.0);
        assert_eq!(Zoom::FitWidth.scale(VIEW, content), 2.0);
        assert_eq!(Zoom::FitHeight.scale(VIEW, content), 1.0);
        assert_eq!(Zoom::Scale(3.0).scale(VIEW, content), 3.0);
    }

    #[test]
    fn decode_box_leaves_the_other_side_open_and_respects_the_gpu_limit() {
        let view = [2000, 1600];
        assert_eq!(Zoom::Fit.decode_box(view, 8192), [2000, 1600]);
        assert_eq!(Zoom::FitWidth.decode_box(view, 8192), [2000, 8192]);
        assert_eq!(Zoom::FitHeight.decode_box(view, 8192), [8192, 1600]);
        assert_eq!(Zoom::Scale(2.0).decode_box(view, 8192), [4000, 3200]);
        assert_eq!(Zoom::Scale(8.0).decode_box(view, 8192), [8192, 8192]);
    }

    #[test]
    fn zooming_out_below_fit_returns_to_fit() {
        assert_eq!(Zoom::scaled_by(1.0, ZOOM_STEP), Zoom::Scale(1.25));
        assert_eq!(Zoom::scaled_by(1.25, 1.0 / ZOOM_STEP), Zoom::Fit);
        assert_eq!(Zoom::scaled_by(1.1, 0.5), Zoom::Fit);
        assert_eq!(Zoom::scaled_by(7.0, 2.0), Zoom::Scale(MAX_ZOOM));
    }

    #[test]
    fn pan_is_clamped_and_centered_when_the_page_fits() {
        let content = Vec2::new(800.0, 2000.0); // 横は収まり、縦に 1200 はみ出す
        assert_eq!(
            clamp_pan(Vec2::new(300.0, 900.0), content, VIEW),
            Vec2::new(0.0, 600.0)
        );
        assert!(overflows(content, VIEW));
        assert!(!overflows(Vec2::new(1000.0, 800.0), VIEW));
    }

    #[test]
    fn pages_open_at_the_top_on_the_reading_start_side() {
        let content = Vec2::new(1400.0, 1200.0); // 横に 400、縦に 400 はみ出す
        // 右綴じ: 右端（ページを左へずらす）、上端
        assert_eq!(
            start_pan(content, VIEW, true, false),
            Vec2::new(-200.0, 200.0)
        );
        assert_eq!(
            start_pan(content, VIEW, false, false),
            Vec2::new(200.0, 200.0)
        );
        // 戻ったときは下端・読み終わりの側
        assert_eq!(
            start_pan(content, VIEW, true, true),
            Vec2::new(200.0, -200.0)
        );
    }

    #[test]
    fn scrolling_forward_reads_down_then_moves_to_the_next_column() {
        let content = Vec2::new(1400.0, 2000.0); // 縦に 1200、横に 400 はみ出す
        let rtl = true;
        let mut pan = start_pan(content, VIEW, rtl, false);
        let mut stops = vec![pan];
        while let Some(next) = scroll_forward(pan, content, VIEW, rtl) {
            pan = next;
            stops.push(pan);
            assert!(stops.len() < 20, "does not terminate: {stops:?}");
        }
        // 右の列を上から下へ（680 ずつ）、左の列の上端へ移って、また下へ。
        assert_eq!(
            stops,
            [
                Vec2::new(-200.0, 600.0),
                Vec2::new(-200.0, -80.0),
                Vec2::new(-200.0, -600.0),
                Vec2::new(200.0, 600.0),
                Vec2::new(200.0, -80.0),
                Vec2::new(200.0, -600.0),
            ]
        );
        // 戻るときは逆順にたどる（列の移り先は下端）。
        let mut back = vec![pan];
        while let Some(prev) = scroll_backward(pan, content, VIEW, rtl) {
            pan = prev;
            back.push(pan);
        }
        assert_eq!(back.first(), Some(&Vec2::new(200.0, -600.0)));
        assert_eq!(back.last(), Some(&Vec2::new(-200.0, 600.0)));
        assert!(back.contains(&Vec2::new(-200.0, -600.0)));
    }

    #[test]
    fn nothing_to_scroll_when_the_page_fits() {
        let content = Vec2::new(600.0, 800.0);
        assert_eq!(scroll_forward(Vec2::ZERO, content, VIEW, true), None);
        assert_eq!(scroll_backward(Vec2::ZERO, content, VIEW, false), None);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_anchor() {
        // 中心から (100, 50) の位置にある絵は、2 倍にしても同じ場所に見える。
        let pan = Vec2::new(20.0, -10.0);
        let anchor = Vec2::new(100.0, 50.0);
        let point_before = anchor - pan; // ページ中心から見た位置
        let new_pan = zoom_pan(pan, anchor, 2.0);
        assert_eq!(new_pan + point_before * 2.0, anchor);
    }
}
