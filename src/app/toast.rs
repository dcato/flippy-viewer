//! R / D / W / H / 0 キーでモードを切り替えたとき、画面中央に変更後のモードを一瞬だけ示す表示。
//!
//! アイコンはフォントに頼らず図形で描く（日本語や記号のグリフが無い環境でも豆腐にならない）。
//! ラベルは UI の固定文言なので英語。

use egui::{Color32, CornerRadius, Pos2, Rect, Stroke, StrokeKind, Vec2, pos2, vec2};

/// 表示している時間（秒）。最後の `FADE` 秒で消えていく。
const DURATION: f64 = 0.9;
const FADE: f64 = 0.3;
/// 背景の角丸の四角の一辺（論理 pt）
const SIZE: f32 = 132.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    RightToLeft,
    LeftToRight,
    Spread,
    Single,
    FitPage,
    FitWidth,
    FitHeight,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::RightToLeft => "Right to left",
            Mode::LeftToRight => "Left to right",
            Mode::Spread => "Two pages",
            Mode::Single => "Single page",
            Mode::FitPage => "Fit page",
            Mode::FitWidth => "Fit width",
            Mode::FitHeight => "Fit height",
        }
    }
}

pub(super) struct Toast {
    pub mode: Mode,
    /// 表示を始めた時刻（`InputState::time`）
    shown_at: f64,
}

impl Toast {
    pub fn new(mode: Mode, now: f64) -> Self {
        Self {
            mode,
            shown_at: now,
        }
    }

    /// 不透明度（0〜1）。表示を終えていれば None。
    fn opacity(&self, now: f64) -> Option<f32> {
        let elapsed = now - self.shown_at;
        if !(0.0..DURATION).contains(&elapsed) {
            return None;
        }
        Some(((DURATION - elapsed) / FADE).min(1.0) as f32)
    }
}

/// `area` の中央にトーストを描く。表示を終えたら `toast` を None にする。
pub(super) fn show(ui: &egui::Ui, area: Rect, toast: &mut Option<Toast>) {
    let Some(current) = toast else {
        return;
    };
    let now = ui.input(|i| i.time);
    let Some(opacity) = current.opacity(now) else {
        *toast = None;
        return;
    };
    // 消えるまでのアニメーションのために描き直し続ける。
    ui.ctx().request_repaint();

    let painter = ui.painter();
    let fade = |c: Color32| c.gamma_multiply(opacity);
    let rect = Rect::from_center_size(area.center(), Vec2::splat(SIZE));
    painter.rect_filled(
        rect,
        CornerRadius::same(16),
        fade(Color32::from_black_alpha(170)),
    );

    let icon = Rect::from_center_size(rect.center() - vec2(0.0, 14.0), Vec2::splat(64.0));
    draw_icon(painter, icon, current.mode, fade(Color32::WHITE));

    painter.text(
        pos2(rect.center().x, rect.bottom() - 22.0),
        egui::Align2::CENTER_CENTER,
        current.mode.label(),
        egui::FontId::proportional(15.0),
        fade(Color32::WHITE),
    );
}

fn draw_icon(painter: &egui::Painter, icon: Rect, mode: Mode, color: Color32) {
    let stroke = Stroke::new(3.0, color);
    let thin = Stroke::new(2.0, color.gamma_multiply(0.55));
    let page = |rect: Rect| {
        painter.rect_stroke(rect, CornerRadius::same(2), stroke, StrokeKind::Middle);
    };
    // 縦長のページ 1 枚分の大きさ
    let page_size = vec2(30.0, 42.0);
    let c = icon.center();

    match mode {
        Mode::RightToLeft | Mode::LeftToRight => {
            // 見開きのページと、読み進める向きの矢印。
            let small = page_size * 0.8;
            let gap = 2.0;
            let left = Rect::from_center_size(c - vec2((small.x + gap) / 2.0, 8.0), small);
            page(left);
            page(left.translate(vec2(small.x + gap, 0.0)));
            let y = icon.bottom() - 2.0;
            let (from, to) = if mode == Mode::RightToLeft {
                (pos2(icon.right() - 4.0, y), pos2(icon.left() + 4.0, y))
            } else {
                (pos2(icon.left() + 4.0, y), pos2(icon.right() - 4.0, y))
            };
            arrow(painter, from, to, stroke, false);
        }
        Mode::Spread => {
            let gap = 2.0;
            let left = Rect::from_center_size(c - vec2((page_size.x + gap) / 2.0, 0.0), page_size);
            page(left);
            page(left.translate(vec2(page_size.x + gap, 0.0)));
        }
        Mode::Single => page(Rect::from_center_size(c, page_size)),
        Mode::FitPage => {
            // ウィンドウ（細い枠）の高さいっぱいにページが収まっている。
            let screen = Rect::from_center_size(c, vec2(60.0, 46.0));
            painter.rect_stroke(screen, CornerRadius::same(3), thin, StrokeKind::Middle);
            page(Rect::from_center_size(c, vec2(30.0, 40.0)));
        }
        Mode::FitWidth => {
            let screen = Rect::from_center_size(c, vec2(60.0, 46.0));
            painter.rect_stroke(screen, CornerRadius::same(3), thin, StrokeKind::Middle);
            let (l, r) = (screen.left() + 6.0, screen.right() - 6.0);
            arrow(painter, pos2(l, c.y), pos2(r, c.y), stroke, true);
            bar(painter, l - 1.0, c.y, true, stroke);
            bar(painter, r + 1.0, c.y, true, stroke);
        }
        Mode::FitHeight => {
            let screen = Rect::from_center_size(c, vec2(60.0, 46.0));
            painter.rect_stroke(screen, CornerRadius::same(3), thin, StrokeKind::Middle);
            let (t, b) = (screen.top() + 5.0, screen.bottom() - 5.0);
            arrow(painter, pos2(c.x, t), pos2(c.x, b), stroke, true);
            bar(painter, c.x, t - 1.0, false, stroke);
            bar(painter, c.x, b + 1.0, false, stroke);
        }
    }
}

/// `from` から `to` への矢印。`both` なら両端に矢じりを付ける。
fn arrow(painter: &egui::Painter, from: Pos2, to: Pos2, stroke: Stroke, both: bool) {
    painter.line_segment([from, to], stroke);
    let head = |tip: Pos2, dir: Vec2| {
        let back = tip - dir * 8.0;
        let side = dir.rot90() * 6.0;
        painter.line_segment([tip, back + side], stroke);
        painter.line_segment([tip, back - side], stroke);
    };
    let dir = (to - from).normalized();
    head(to, dir);
    if both {
        head(from, -dir);
    }
}

/// 矢印の端の止め線（横向きの矢印なら縦線）。
fn bar(painter: &egui::Painter, x: f32, y: f32, vertical: bool, stroke: Stroke) {
    let half = 9.0;
    let ends = if vertical {
        [pos2(x, y - half), pos2(x, y + half)]
    } else {
        [pos2(x - half, y), pos2(x + half, y)]
    };
    painter.line_segment(ends, stroke);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fades_out_and_ends() {
        let toast = Toast::new(Mode::Spread, 10.0);
        assert_eq!(toast.opacity(10.0), Some(1.0));
        let fading = toast.opacity(10.0 + DURATION - FADE / 2.0).expect("fading");
        assert!((fading - 0.5).abs() < 1e-3);
        assert_eq!(toast.opacity(10.0 + DURATION), None);
    }
}
