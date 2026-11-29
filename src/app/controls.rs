//! マウス操作用のコントロールパネル（動画プレイヤーのコントロールに近いもの）。C キーで表示を切り替える。
//!
//! ページの位置を示すシークバーと、ページ送りのボタンを、ページの上に浮かべて表示する。
//! パネルの余白（ボタン以外の部分）をドラッグすると移動できる。位置はウィンドウに対する割合で
//! `Viewer::controls_at` に持つ（[`show`] を参照）。
//! 右綴じでは「次へ」が左なので、ボタンの並びもシークバーの向きも左右を反転させる。
//!
//! ボタンとシークバーはキーボードのフォーカスを取らない（`Sense::CLICK` / `Sense::DRAG` だけで、
//! `FOCUSABLE` を付けない）。フォーカスを持つと、Space でボタンが押されたり、矢印キーでフォーカスが
//! 移ったりして、キーでのページ送りと二重に効いてしまうため。

use egui::{Align2, Color32, CornerRadius, Margin, Pos2, Rect, Sense, Stroke, Vec2, ViewportId};

use super::{Book, Nav};

const MAX_WIDTH: f32 = 460.0;
const PANEL_MARGIN: f32 = 10.0;
const BUTTON: Vec2 = Vec2::new(32.0, 28.0);
const LABEL_WIDTH: f32 = 96.0;
const SPACING: f32 = 4.0;
const SCRUBBER_HEIGHT: f32 = 20.0;
const THUMB_RADIUS: f32 = 7.0;
/// 初期位置: ウィンドウの下端からパネルの下端まで。右下のページ情報と重ならないように空ける。
const BOTTOM_MARGIN: f32 = 44.0;
const ACCENT: Color32 = Color32::from_rgb(90, 160, 255);

/// シークバーの、アクセシビリティ上の名前（UI テストでもこれで探す）。
pub(super) const SCRUBBER_LABEL: &str = "Page position";

/// ボタンのアイコン。右向きのときの形で書く（左向きは左右反転）。
#[derive(Clone, Copy)]
enum Icon {
    /// ページ送り "▶"（動画の再生ボタン）
    Step,
    /// 1 ページずらす "▶|"
    Shift,
    /// 10 ページ進む / 戻る "▶▶"
    Skip,
    /// 最初 / 最後へ "▶▶|"
    End,
}

/// コントロールパネルを描き、押された操作を返す。
///
/// `placed_at` はパネルの下端中央の位置（ウィンドウに対する割合）で、ドラッグで動かすと更新する。
/// egui の `Area` は位置を絶対座標で覚えるので、そのままだとウィンドウの大きさを変えたり
/// フルスクリーンにしたりしたときにパネルが元の座標に取り残される。割合で持って毎フレーム置き直す。
pub(super) fn show(
    ui: &egui::Ui,
    viewport_id: ViewportId,
    rect: Rect,
    placed_at: &mut Option<Vec2>,
    book: &Book,
    rtl: bool,
    spread_pair: Option<(usize, usize)>,
) -> Option<Nav> {
    let n = book.source.len();
    if n == 0 {
        return None;
    }
    // 狭いウィンドウでは、10 ページ送りのボタンを省いて 1 列に収める。
    let compact = rect.width() - 24.0 < row_width(false);
    let width = (rect.width() - 24.0).clamp(row_width(compact), MAX_WIDTH);
    let pivot = match *placed_at {
        Some(t) => rect.min + t * rect.size(),
        None => Pos2::new(rect.center().x, rect.bottom() - BOTTOM_MARGIN),
    };
    let mut nav = None;
    let area = egui::Area::new(egui::Id::unique(("controls", viewport_id)))
        .order(egui::Order::Foreground)
        .movable(true)
        .pivot(Align2::CENTER_BOTTOM)
        .current_pos(pivot)
        .constrain_to(rect)
        .show(ui.ctx(), |ui| {
            egui::Frame::NONE
                .fill(Color32::from_black_alpha(190))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(PANEL_MARGIN as i8))
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = Vec2::new(SPACING, 6.0);
                    let scrub = scrubber(ui, width, book.page, n, rtl);
                    let button = buttons(ui, width, book.page, n, rtl, spread_pair, compact);
                    nav = button.or(scrub);
                });
        });
    // ドラッグした結果（ウィンドウの外に出ないよう押し戻された後の位置）を割合で覚える。
    if area.response.dragged() && rect.width() > 0.0 && rect.height() > 0.0 {
        let moved = area.response.rect.center_bottom();
        *placed_at = Some((moved - rect.min) / rect.size());
    }
    nav
}

/// ページの位置を示すシークバー。クリック・ドラッグした位置のページへ移動する。
/// 右綴じでは右端が最初のページ。
fn scrubber(ui: &mut egui::Ui, width: f32, page: usize, n: usize, rtl: bool) -> Option<Nav> {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(width, SCRUBBER_HEIGHT),
        Sense::CLICK | Sense::DRAG,
    );
    response.widget_info(|| egui::WidgetInfo::slider(n > 1, (page + 1) as f64, SCRUBBER_LABEL));

    let track = Rect::from_center_size(
        rect.center(),
        Vec2::new(rect.width() - 2.0 * THUMB_RADIUS, 4.0),
    );
    let last = n.saturating_sub(1).max(1) as f32;
    let x_of = |p: usize| {
        let t = p as f32 / last;
        track.left() + track.width() * if rtl { 1.0 - t } else { t }
    };
    let page_at = |x: f32| {
        let t = ((x - track.left()) / track.width()).clamp(0.0, 1.0);
        let t = if rtl { 1.0 - t } else { t };
        ((t * last).round() as usize).min(n.saturating_sub(1))
    };

    let painter = ui.painter();
    painter.rect_filled(track, 2.0, Color32::from_gray(90));
    // 読み始めの端から現在のページまでを塗る
    let (start, thumb) = (x_of(0), x_of(page));
    let read = Rect::from_x_y_ranges(start.min(thumb)..=start.max(thumb), track.y_range());
    painter.rect_filled(read, 2.0, ACCENT);
    let active = response.hovered() || response.dragged();
    let radius = if active {
        THUMB_RADIUS
    } else {
        THUMB_RADIUS - 1.5
    };
    painter.circle_filled(Pos2::new(thumb, track.center().y), radius, Color32::WHITE);

    let pressed = response.is_pointer_button_down_on() || response.clicked();
    let target = response
        .interact_pointer_pos()
        .filter(|_| pressed)
        .map(|pos| page_at(pos.x));
    if let Some(hover) = response.hover_pos()
        && !response.dragged()
    {
        response.on_hover_text_at_pointer(format!("{}", page_at(hover.x) + 1));
    }
    target.filter(|&t| t != page).map(Nav::To)
}

/// ボタンの列の幅。`compact` では 10 ページ送りのボタンを省く。
fn row_width(compact: bool) -> f32 {
    let buttons = if compact { 6.0 } else { 8.0 };
    buttons * BUTTON.x + LABEL_WIDTH + buttons * SPACING
}

/// ボタンの列: ページ番号の両側に、内側から [ずらす ▶|] [送る ▶] [10 ページ ▶▶] [端 ▶▶|]。
/// 外側ほど大きく動く。左側のボタンは左向きで、右綴じなら「次」、左綴じなら「前」の方向に動かす。
fn buttons(
    ui: &mut egui::Ui,
    width: f32,
    page: usize,
    n: usize,
    rtl: bool,
    spread_pair: Option<(usize, usize)>,
    compact: bool,
) -> Option<Nav> {
    // 見開きで 2 ページ並んでいれば、最後の 2 ページを表示しているときが終わり（`Book::last_page`）。
    let last = if n > 1 && spread_pair.is_some() {
        n - 2
    } else {
        n.saturating_sub(1)
    };
    let enabled = |nav: Nav| match nav {
        Nav::Next | Nav::SkipNext | Nav::Last => page < last,
        Nav::ShiftNext => page + 1 < n,
        Nav::Prev | Nav::ShiftPrev | Nav::SkipPrev | Nav::First => page > 0,
        Nav::To(_) => true,
    };
    // 読む方向に進むボタン（内側から外側へ）と、戻るボタン。
    let forward = [Nav::ShiftNext, Nav::Next, Nav::SkipNext, Nav::Last];
    let backward = [Nav::ShiftPrev, Nav::Prev, Nav::SkipPrev, Nav::First];
    let shown = |navs: [Nav; 4]| {
        navs.into_iter()
            .filter(move |nav| !(compact && matches!(nav, Nav::SkipNext | Nav::SkipPrev)))
    };
    let (left, right) = if rtl {
        (forward, backward)
    } else {
        (backward, forward)
    };
    let page_text = match spread_pair {
        Some((first, second)) => format!("{}-{} / {n}", first + 1, second + 1),
        None => format!("{} / {n}", page + 1),
    };

    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.add_space(((width - row_width(compact)) / 2.0).max(0.0));
        // 左側は外側（左端）から並べる。
        let left: Vec<Nav> = shown(left).collect();
        for &nav in left.iter().rev() {
            if icon_button(ui, nav, true, enabled(nav)) {
                clicked = Some(nav);
            }
        }
        ui.add_sized(
            [LABEL_WIDTH, BUTTON.y],
            egui::Label::new(egui::RichText::new(page_text).color(Color32::from_gray(230)))
                .selectable(false),
        );
        for nav in shown(right) {
            if icon_button(ui, nav, false, enabled(nav)) {
                clicked = Some(nav);
            }
        }
    });
    clicked
}

fn icon_of(nav: Nav) -> (Icon, &'static str) {
    match nav {
        Nav::Next => (Icon::Step, "Next page"),
        Nav::Prev => (Icon::Step, "Previous page"),
        Nav::ShiftNext => (Icon::Shift, "Shift one page forward"),
        Nav::ShiftPrev => (Icon::Shift, "Shift one page back"),
        Nav::SkipNext => (Icon::Skip, "Forward 10 pages"),
        Nav::SkipPrev => (Icon::Skip, "Back 10 pages"),
        Nav::First => (Icon::End, "First page"),
        Nav::Last => (Icon::End, "Last page"),
        Nav::To(_) => (Icon::Step, "Go to page"),
    }
}

/// アイコンだけのボタン。押されたら true。
fn icon_button(ui: &mut egui::Ui, nav: Nav, points_left: bool, enabled: bool) -> bool {
    let (icon, label) = icon_of(nav);
    let sense = if enabled {
        Sense::CLICK
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(BUTTON, sense);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, enabled, label));

    let color = if !enabled {
        Color32::from_gray(85)
    } else if response.hovered() {
        Color32::WHITE
    } else {
        Color32::from_gray(205)
    };
    if enabled && response.hovered() {
        ui.painter()
            .rect_filled(rect, 6.0, Color32::from_white_alpha(28));
    }
    paint_icon(ui.painter(), rect.center(), icon, points_left, color);
    enabled && response.on_hover_text(label).clicked()
}

fn paint_icon(
    painter: &egui::Painter,
    center: Pos2,
    icon: Icon,
    points_left: bool,
    color: Color32,
) {
    // アイコンは、同じ向きの三角形を `count` 個並べ、`bar` なら先端に縦棒を付けたもの。
    let (count, bar, half_w, half_h) = match icon {
        Icon::Step => (1, false, 6.0, 7.5),
        Icon::Shift => (1, true, 5.0, 6.5),
        Icon::Skip => (2, false, 4.5, 6.5),
        Icon::End => (2, true, 4.5, 6.5),
    };
    const BAR_WIDTH: f32 = 2.5;
    const BAR_GAP: f32 = 0.5;
    let dir = if points_left { -1.0 } else { 1.0 };
    // 全体の中心が `center` に来るよう、後ろの端から向きに沿って並べる。
    let total = count as f32 * 2.0 * half_w + if bar { BAR_GAP + BAR_WIDTH } else { 0.0 };
    let x_at = |s: f32| center.x + dir * (s - total / 2.0);
    for i in 0..count {
        let back = x_at(i as f32 * 2.0 * half_w);
        let tip = x_at((i + 1) as f32 * 2.0 * half_w);
        painter.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(back, center.y - half_h),
                Pos2::new(tip, center.y),
                Pos2::new(back, center.y + half_h),
            ],
            color,
            Stroke::NONE,
        ));
    }
    if bar {
        let start = count as f32 * 2.0 * half_w + BAR_GAP;
        let (a, b) = (x_at(start), x_at(start + BAR_WIDTH));
        painter.rect_filled(
            Rect::from_x_y_ranges(a.min(b)..=a.max(b), center.y - half_h..=center.y + half_h),
            0.0,
            color,
        );
    }
}
