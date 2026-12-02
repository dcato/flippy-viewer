//! `egui_kittest` で、ウィンドウを出さずに [`Viewer`] を動かすテスト。
//!
//! 実際のアプリと同じく、本は別スレッドで開き、ページはワーカーでデコードする。
//! そのため、キーを送るたびにフレームを回しながら、先読みの範囲のページが届くまで待つ（[`settle`]）。
//! 描画結果（ピクセル）は見ない。表示中のページと、見開きで左右どちらに置いたかを、内部の状態から確かめる。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use egui::{Key, Modifiers, Pos2, Rect, Vec2, ViewportId};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use super::controls::SCRUBBER_LABEL;
use super::history::History;
use super::toast::Mode;
use super::view::Zoom;
use super::{Layout, PREFETCH, Settings, Viewer};

/// 見開きが並ぶ横長のウィンドウ（論理 pt）。
const WIDE: Vec2 = Vec2::new(1600.0, 1000.0);
/// 見開きが並ばない縦長のウィンドウ（アプリの既定と同じ）。
const TALL: Vec2 = Vec2::new(1000.0, 1400.0);
/// 1 回の待ちの上限。デコードが遅い環境でも、普通はこの 1/10 もかからない。
const TIMEOUT: Duration = Duration::from_secs(10);

type TestHarness = Harness<'static, Option<Viewer>>;

/// `path` の本を `size` のウィンドウで開き、最初のページの周辺が届くまで待つ。
fn launch(path: &Path, size: Vec2) -> TestHarness {
    // テストには egui の既定のフォントしかなく、エラーメッセージの日本語を描けない。
    // 実際のアプリはシステムのフォントで描くので、ここでは豆腐で描かせる。
    let mut harness = Harness::builder()
        .with_size(size)
        .allow_missing_glyphs()
        .build_ui_state(
            |ui, viewer: &mut Option<Viewer>| {
                if let Some(viewer) = viewer {
                    viewer.ui(ui);
                }
            },
            None,
        );
    // ドロップは使わないので、受け側はすぐ捨ててよい。
    let (drop_tx, _) = mpsc::channel();
    let mut viewer = Viewer::new(
        harness.ctx.clone(),
        ViewportId::ROOT,
        Arc::new(Mutex::new(History::default())),
        drop_tx,
    );
    viewer.open(path.to_path_buf());
    *harness.state_mut() = Some(viewer);
    wait_until(&mut harness, "the book to open", |v| v.book.is_some());
    settle(&mut harness);
    harness
}

fn viewer(harness: &TestHarness) -> &Viewer {
    harness.state().as_ref().expect("viewer")
}

/// フレームを回しながら `done` になるまで待つ。
fn wait_until(harness: &mut TestHarness, what: &str, done: impl Fn(&Viewer) -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        harness.step();
        if harness.state().as_ref().is_some_and(&done) {
            return;
        }
        if Instant::now() >= deadline {
            let state = harness.state().as_ref().map(describe).unwrap_or_default();
            panic!("timed out waiting for {what}\n{state}");
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// タイムアウトしたときに出す、先読みの範囲のページの状態。
fn describe(v: &Viewer) -> String {
    let Some(book) = &v.book else {
        return format!("no book (error: {:?})", v.error);
    };
    let n = book.source.len() as isize;
    let pages = PREFETCH
        .iter()
        .map(|d| book.page as isize + d)
        .filter(|p| (0..n).contains(p))
        .map(|p| {
            let p = p as usize;
            format!(
                "  page {}: texture={:?} edges={} error={:?}",
                p + 1,
                book.textures.peek(&p).map(|t| t.target),
                book.edges.contains_key(&p),
                book.errors.get(&p)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("page {} target {:?}\n{pages}", book.page + 1, book.target)
}

/// 次の操作の結果を決めるページがそろうまで待つ。
/// - 表示中の 2 ページ（見開きで並べられるかはテクスチャのサイズで決まる）のテクスチャ
/// - 前後のページ送りで見開きの判定に使う、前後 1 ページずつまでの端のプロファイル
///
/// 先読みの範囲すべては待たない。キャッシュ（`TEXTURE_CACHE`）から押し出されたページは、
/// 次にページを移動するまで要求し直されないことがあるため。
fn settle(harness: &mut TestHarness) {
    wait_until(harness, "the pages around the current one", |v| {
        let Some(book) = &v.book else {
            return false;
        };
        let n = book.source.len();
        let near = |range: std::ops::RangeInclusive<isize>| {
            range
                .map(|d| book.page as isize + d)
                .filter(|&p| 0 <= p && (p as usize) < n)
                .map(|p| p as usize)
        };
        let textures = near(0..=1).all(|p| {
            book.errors.contains_key(&p)
                || book
                    .textures
                    .peek(&p)
                    .is_some_and(|t| t.target == book.target)
        });
        let edges =
            near(-1..=2).all(|p| book.errors.contains_key(&p) || book.edges.contains_key(&p));
        textures && edges
    });
}

/// キーを押し、ページが届くまで待つ。
fn press(harness: &mut TestHarness, key: Key) {
    harness.key_press(key);
    harness.step();
    settle(harness);
}

fn press_shift(harness: &mut TestHarness, key: Key) {
    harness.key_press_modifiers(Modifiers::SHIFT, key);
    harness.step();
    settle(harness);
}

fn screen(harness: &TestHarness) -> Rect {
    Rect::from_min_size(Pos2::ZERO, harness.ctx.content_rect().size())
}

/// 表示中のページ（1 始まり）。ウィンドウタイトルと同じ形式で、見開きなら "4-5"。
fn shown(harness: &TestHarness) -> String {
    let book = viewer(harness).book.as_ref().expect("book");
    match book.spread_pair(screen(harness), harness.ctx.pixels_per_point()) {
        Some((first, second)) => format!("{}-{}", first + 1, second + 1),
        None => (book.page + 1).to_string(),
    }
}

/// 画面の左から順に並んでいるページ（1 始まり）。
fn left_to_right(harness: &TestHarness) -> Vec<usize> {
    let v = viewer(harness);
    let book = v.book.as_ref().expect("book");
    let rect = screen(harness);
    let ppp = harness.ctx.pixels_per_point();
    let mut placed = book.place_pages(rect, ppp, v.settings.rtl, book.spread_pair(rect, ppp));
    placed.sort_by(|a, b| a.1.min.x.total_cmp(&b.1.min.x));
    placed.into_iter().map(|(page, _)| page + 1).collect()
}

/// キーを順に押し、押すごとの表示中のページを返す。
fn walk(harness: &mut TestHarness, keys: &[Key]) -> Vec<String> {
    keys.iter()
        .map(|&key| {
            press(harness, key);
            shown(harness)
        })
        .collect()
}

// ---- テスト用の本（合成画像） ----

const PAGE_W: u32 = 300;
const PAGE_H: u32 = 450;

/// `pages` ページの本をフォルダとして作る。`spread` に見開きの最初のページ（0 始まり）を指定すると、
/// そのページと次のページを、1 枚の絵（横 2 ページ分）を左右に分けたものにする。
/// それ以外のページは白い余白で囲んだ、ページごとに違う模様。
fn make_book(dir: &Path, pages: usize, spread: Option<usize>, rtl: bool) -> PathBuf {
    let picture = |x: u32, y: u32| {
        // 縦方向に変化する縞と、横方向のなだらかな変化（継ぎ目で連続する）。
        let stripes = ((y as f32 / PAGE_H as f32 * 23.0).sin() * 80.0) as i32;
        let v = (128 + stripes + (x as i32 * 60 / (2 * PAGE_W) as i32) - 30).clamp(0, 255) as u8;
        [v, v / 2 + 60, 255 - v]
    };
    for page in 0..pages {
        let img = image::RgbImage::from_fn(PAGE_W, PAGE_H, |x, y| {
            let half = match spread {
                // 右綴じでは先のページが右半分。
                Some(first) if page == first => Some(u32::from(rtl)),
                Some(first) if page == first + 1 => Some(u32::from(!rtl)),
                _ => None,
            };
            let rgb = match half {
                Some(half) => picture(x + half * PAGE_W, y),
                None if x < 20 || y < 20 || x >= PAGE_W - 20 || y >= PAGE_H - 20 => [250; 3],
                None => {
                    let cell = 10 + page as u32 * 3;
                    let v = if (x / cell + y / cell).is_multiple_of(2) {
                        40
                    } else {
                        200
                    };
                    [v; 3]
                }
            };
            image::Rgb(rgb)
        });
        img.save(dir.join(format!("{:03}.png", page + 1)))
            .expect("save page");
    }
    dir.to_path_buf()
}

fn temp_book(pages: usize, spread: Option<usize>, rtl: bool) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = make_book(dir.path(), pages, spread, rtl);
    (dir, path)
}

// ---- テスト ----

#[test]
fn rtl_spread_is_realigned_when_moving_forward_and_backward() {
    // 4-5 ページが見開き。右綴じ（既定）なので ← で進む。
    let (_dir, book) = temp_book(8, Some(3), true);
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::D);
    assert_eq!(shown(&h), "1-2");

    let forward = walk(&mut h, &[Key::ArrowLeft, Key::ArrowLeft, Key::ArrowLeft]);
    assert_eq!(forward, ["3-4", "4-5", "6-7"]);

    let backward = walk(&mut h, &[Key::ArrowRight, Key::ArrowRight, Key::ArrowRight]);
    assert_eq!(backward, ["4-5", "2-3", "1-2"]);
}

#[test]
fn rtl_spread_puts_the_earlier_page_on_the_right() {
    let (_dir, book) = temp_book(8, Some(3), true);
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::D);
    walk(&mut h, &[Key::ArrowLeft, Key::ArrowLeft]);
    assert_eq!(shown(&h), "4-5");
    assert_eq!(left_to_right(&h), [5, 4]);
}

#[test]
fn ltr_spread_is_realigned_when_moving_forward_and_backward() {
    // 左綴じ: R で切り替え、→ で進む。
    let (_dir, book) = temp_book(8, Some(3), false);
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::R);
    press(&mut h, Key::D);
    assert_eq!(shown(&h), "1-2");

    let forward = walk(&mut h, &[Key::ArrowRight, Key::ArrowRight, Key::ArrowRight]);
    assert_eq!(forward, ["3-4", "4-5", "6-7"]);
    assert_eq!(left_to_right(&h), [6, 7]);

    let backward = walk(&mut h, &[Key::ArrowLeft, Key::ArrowLeft]);
    assert_eq!(backward, ["4-5", "2-3"]);
}

#[test]
fn ltr_spread_puts_the_earlier_page_on_the_left() {
    let (_dir, book) = temp_book(8, Some(3), false);
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::R);
    press(&mut h, Key::D);
    walk(&mut h, &[Key::ArrowRight, Key::ArrowRight]);
    assert_eq!(shown(&h), "4-5");
    assert_eq!(left_to_right(&h), [4, 5]);
}

#[test]
fn reading_in_the_wrong_direction_does_not_realign() {
    // 右綴じ用に分けた見開きを左綴じで読むと、継ぎ目にならない端同士を比べるので判定しない。
    let (_dir, book) = temp_book(8, Some(3), true);
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::R);
    press(&mut h, Key::D);
    let forward = walk(&mut h, &[Key::ArrowRight, Key::ArrowRight, Key::ArrowRight]);
    assert_eq!(forward, ["3-4", "5-6", "7-8"]);
}

#[test]
fn book_without_spreads_moves_two_pages_at_a_time() {
    let (_dir, book) = temp_book(8, None, true);
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::D);
    let forward = walk(&mut h, &[Key::ArrowLeft, Key::ArrowLeft, Key::ArrowLeft]);
    assert_eq!(forward, ["3-4", "5-6", "7-8"]);
    let backward = walk(&mut h, &[Key::ArrowRight, Key::ArrowRight, Key::ArrowRight]);
    assert_eq!(backward, ["5-6", "3-4", "1-2"]);
}

#[test]
fn shift_still_moves_one_page_in_spread_mode() {
    let (_dir, book) = temp_book(8, None, true);
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::D);
    press_shift(&mut h, Key::ArrowLeft);
    assert_eq!(shown(&h), "2-3");
    press_shift(&mut h, Key::ArrowRight);
    assert_eq!(shown(&h), "1-2");
}

#[test]
fn narrow_window_shows_single_pages_and_moves_one_page() {
    // 見開きモードでも、2 ページが並ばない幅なら単ページ表示で 1 ページずつ進む。
    let (_dir, book) = temp_book(8, Some(3), true);
    let mut h = launch(&book, TALL);
    press(&mut h, Key::D);
    let forward = walk(&mut h, &[Key::ArrowLeft, Key::ArrowLeft, Key::ArrowLeft]);
    assert_eq!(forward, ["2", "3", "4"]);
}

#[test]
fn broken_page_does_not_stop_navigation() {
    // 2 ページ目が壊れた画像。エラーとして記録し、ページ送りは続けられる。
    let (dir, book) = temp_book(6, None, true);
    std::fs::write(dir.path().join("002.png"), b"not a png").expect("write");
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::D);
    let book_state = viewer(&h).book.as_ref().expect("book");
    assert!(book_state.errors.contains_key(&1));
    // 1 ページ目と 2 ページ目は並べられないので単ページ表示のまま、1 ページずつ進む。
    let forward = walk(&mut h, &[Key::ArrowLeft, Key::ArrowLeft, Key::ArrowLeft]);
    assert_eq!(forward, ["2", "3-4", "5-6"]);
}

/// 先読みの範囲のページがすべて、今のサイズでキャッシュに入っているか。
fn prefetch_window_is_cached(v: &Viewer) -> bool {
    let Some(book) = &v.book else {
        return false;
    };
    let n = book.source.len() as isize;
    PREFETCH
        .iter()
        .map(|d| book.page as isize + d)
        .filter(|p| (0..n).contains(p))
        .all(|p| {
            book.textures
                .peek(&(p as usize))
                .is_some_and(|t| t.target == book.target)
        })
}

#[test]
fn going_back_keeps_the_prefetched_pages_cached() {
    // キャッシュ（TEXTURE_CACHE = 8 枚）より多くのページを読んでから戻っても、
    // 先読みの範囲のページはキャッシュに残り、戻った先ですぐ表示できる。
    // （以前は、戻った先で読み直したページが、先読みの範囲の別のページを押し出していた）
    let (_dir, book) = temp_book(14, Some(3), true);
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::D);
    // 1-2 → 3-4 → 4-5 → 6-7 → 4-5 → 2-3 → 1-2
    let keys = [
        Key::ArrowLeft,
        Key::ArrowLeft,
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::ArrowRight,
        Key::ArrowRight,
    ];
    for key in keys {
        press(&mut h, key);
        // デコードが終わるまでは待つが、先読みの範囲のページが追い出されたままなら時間切れになる。
        wait_until(
            &mut h,
            "the prefetch window to be cached",
            prefetch_window_is_cached,
        );
    }
    assert_eq!(shown(&h), "1-2");
}

// ---- コントロールパネル ----

/// パネルのボタン（アクセシビリティ上の名前で探す）を押し、ページが届くまで待つ。
fn click(harness: &mut TestHarness, label: &str) {
    harness.get_by_label(label).click();
    harness.step();
    settle(harness);
}

fn widget_rect(harness: &TestHarness, label: &str) -> Rect {
    harness.get_by_label(label).rect()
}

/// シークバーの、左端から `t`（0.0〜1.0）の位置をクリックする。
fn click_scrubber(harness: &mut TestHarness, t: f32) {
    let bar = widget_rect(harness, SCRUBBER_LABEL);
    let pos = Pos2::new(bar.left() + bar.width() * t, bar.center().y);
    harness.hover_at(pos);
    harness.step();
    harness.drag_at(pos);
    harness.step();
    harness.drop_at(pos);
    harness.step();
    settle(harness);
}

/// パネルのボタンが、画面の左からこの順に並んでいること。
fn assert_left_to_right(harness: &TestHarness, labels: &[&str]) {
    let xs: Vec<f32> = labels
        .iter()
        .map(|label| widget_rect(harness, label).center().x)
        .collect();
    assert!(
        xs.windows(2).all(|w| w[0] < w[1]),
        "buttons are not in this order from the left: {labels:?} (x = {xs:?})"
    );
}

#[test]
fn rtl_controls_put_the_next_page_on_the_left() {
    let (_dir, book) = temp_book(8, None, true);
    let mut h = launch(&book, TALL);
    // 右綴じ: 左から [最後] [10 次] [次] [1 ページ次] … [1 ページ前] [前] [10 前] [最初]
    assert_left_to_right(
        &h,
        &[
            "Last page",
            "Forward 10 pages",
            "Next page",
            "Shift one page forward",
            "Shift one page back",
            "Previous page",
            "Back 10 pages",
            "First page",
        ],
    );

    click(&mut h, "Next page");
    click(&mut h, "Next page");
    assert_eq!(shown(&h), "3");
    click(&mut h, "Previous page");
    assert_eq!(shown(&h), "2");
    click(&mut h, "Last page");
    assert_eq!(shown(&h), "8");
    click(&mut h, "First page");
    assert_eq!(shown(&h), "1");
}

#[test]
fn ltr_controls_put_the_next_page_on_the_right() {
    let (_dir, book) = temp_book(8, None, false);
    let mut h = launch(&book, TALL);
    press(&mut h, Key::R);
    assert_left_to_right(
        &h,
        &[
            "First page",
            "Back 10 pages",
            "Previous page",
            "Shift one page back",
            "Shift one page forward",
            "Next page",
            "Forward 10 pages",
            "Last page",
        ],
    );
    click(&mut h, "Next page");
    assert_eq!(shown(&h), "2");
}

fn press_ctrl(harness: &mut TestHarness, key: Key) {
    harness.key_press_modifiers(Modifiers::CTRL, key);
    harness.step();
    settle(harness);
}

#[test]
fn ctrl_arrows_skip_ten_pages_and_stop_at_the_ends() {
    // 右綴じ: Ctrl + ← で 10 ページ進む。
    let (_dir, book) = temp_book(25, None, true);
    let mut h = launch(&book, TALL);
    press_ctrl(&mut h, Key::ArrowLeft);
    assert_eq!(shown(&h), "11");
    press_ctrl(&mut h, Key::ArrowLeft);
    assert_eq!(shown(&h), "21");
    // 最後を越える分は最後のページで止まる。
    press_ctrl(&mut h, Key::ArrowLeft);
    assert_eq!(shown(&h), "25");
    press_ctrl(&mut h, Key::ArrowRight);
    assert_eq!(shown(&h), "15");
    press_ctrl(&mut h, Key::ArrowRight);
    press_ctrl(&mut h, Key::ArrowRight);
    assert_eq!(shown(&h), "1");
}

#[test]
fn ltr_ctrl_right_skips_forward() {
    let (_dir, book) = temp_book(25, None, false);
    let mut h = launch(&book, TALL);
    press(&mut h, Key::R);
    press_ctrl(&mut h, Key::ArrowRight);
    assert_eq!(shown(&h), "11");
    press_ctrl(&mut h, Key::ArrowLeft);
    assert_eq!(shown(&h), "1");
}

#[test]
fn skip_buttons_move_ten_pages_and_keep_spreads() {
    let (_dir, book) = temp_book(25, None, true);
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::D);
    click(&mut h, "Forward 10 pages");
    assert_eq!(shown(&h), "11-12");
    click(&mut h, "Forward 10 pages");
    assert_eq!(shown(&h), "21-22");
    // 見開きでは、最後の 2 ページ（24-25）で止まる。
    click(&mut h, "Forward 10 pages");
    assert_eq!(shown(&h), "24-25");
    click(&mut h, "Back 10 pages");
    assert_eq!(shown(&h), "14-15");
}

#[test]
fn narrow_window_leaves_out_the_skip_buttons() {
    let (_dir, book) = temp_book(25, None, true);
    let mut h = launch(&book, Vec2::new(360.0, 600.0));
    assert!(h.query_by_label("Forward 10 pages").is_none());
    assert!(h.query_by_label("Next page").is_some());
    // パネルはウィンドウからはみ出さない。
    let left = widget_rect(&h, "Last page");
    let right = widget_rect(&h, "First page");
    assert!(
        left.left() >= 0.0 && right.right() <= 360.0,
        "{left:?} {right:?}"
    );
    // Ctrl + ← は使える。
    press_ctrl(&mut h, Key::ArrowLeft);
    assert_eq!(shown(&h), "11");
}

#[test]
fn controls_move_by_spreads_and_shift_by_one_page() {
    let (_dir, book) = temp_book(8, Some(3), true);
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::D);
    // ボタンでも、キーと同じく見開きの自動調整が効く。
    click(&mut h, "Next page");
    assert_eq!(shown(&h), "3-4");
    click(&mut h, "Next page");
    assert_eq!(shown(&h), "4-5");
    click(&mut h, "Shift one page forward");
    assert_eq!(shown(&h), "5-6");
    click(&mut h, "Shift one page back");
    assert_eq!(shown(&h), "4-5");
    click(&mut h, "Last page");
    assert_eq!(shown(&h), "7-8");
}

#[test]
fn rtl_scrubber_starts_at_the_right_end() {
    let (_dir, book) = temp_book(9, None, true);
    let mut h = launch(&book, TALL);
    click_scrubber(&mut h, 0.0);
    assert_eq!(shown(&h), "9");
    click_scrubber(&mut h, 0.5);
    assert_eq!(shown(&h), "5");
    click_scrubber(&mut h, 1.0);
    assert_eq!(shown(&h), "1");
}

#[test]
fn ltr_scrubber_starts_at_the_left_end() {
    let (_dir, book) = temp_book(9, None, false);
    let mut h = launch(&book, TALL);
    press(&mut h, Key::R);
    click_scrubber(&mut h, 1.0);
    assert_eq!(shown(&h), "9");
    click_scrubber(&mut h, 0.25);
    assert_eq!(shown(&h), "3");
}

#[test]
fn dragging_the_scrubber_follows_the_pointer() {
    let (_dir, book) = temp_book(9, None, true);
    let mut h = launch(&book, TALL);
    let bar = widget_rect(&h, SCRUBBER_LABEL);
    let at = |t: f32| Pos2::new(bar.left() + bar.width() * t, bar.center().y);
    h.hover_at(at(1.0));
    h.step();
    h.drag_at(at(1.0));
    h.step();
    // 右綴じなので、左へドラッグすると先のページへ進む。
    for (t, page) in [(0.75, "3"), (0.5, "5"), (0.0, "9")] {
        h.hover_at(at(t));
        h.step();
        assert_eq!(shown(&h), page);
    }
    h.drop_at(at(0.0));
    h.step();
    settle(&mut h);
    assert_eq!(shown(&h), "9");
}

#[test]
fn c_toggles_the_controls() {
    let (_dir, book) = temp_book(4, None, true);
    let mut h = launch(&book, TALL);
    assert!(h.query_by_label("Next page").is_some());
    press(&mut h, Key::C);
    assert!(h.query_by_label("Next page").is_none());
    // 非表示でもキーでのページ送りはそのまま。
    press(&mut h, Key::ArrowLeft);
    assert_eq!(shown(&h), "2");
    press(&mut h, Key::C);
    assert!(h.query_by_label("Next page").is_some());
}

#[test]
fn controls_can_be_dragged_by_their_background() {
    let (_dir, book) = temp_book(4, None, true);
    let mut h = launch(&book, TALL);
    let before = widget_rect(&h, SCRUBBER_LABEL);
    // ページ番号の表示はクリックに反応しないので、そこをつかむとパネルが動く。
    // （ボタンやシークバーのすぐ近くは、egui の当たり判定の広げ（interact_radius）でそちらに取られる）
    let grab = widget_rect(&h, "1 / 4").center();
    let delta = Vec2::new(-150.0, -400.0);
    h.hover_at(grab);
    h.step();
    h.drag_at(grab);
    h.step();
    for i in 1..=5 {
        h.hover_at(grab + delta * (i as f32 / 5.0));
        h.step();
    }
    h.drop_at(grab + delta);
    h.step();
    h.step();

    let after = widget_rect(&h, SCRUBBER_LABEL);
    let moved = after.min - before.min;
    assert!(
        (moved - delta).length() < 1.0,
        "the panel moved by {moved:?}, expected {delta:?}"
    );
    // パネルのドラッグでページは変わらない。
    assert_eq!(shown(&h), "1");
}

#[test]
fn controls_follow_the_window_when_it_is_resized() {
    let (_dir, book) = temp_book(4, None, true);
    let mut h = launch(&book, TALL);
    #[cfg(target_os = "windows")]
    press(&mut h, Key::M);
    let panel_center = |h: &TestHarness| widget_rect(h, "1 / 4").center();

    // 動かしていなければ、下端の中央に付いてくる。
    h.set_size(WIDE);
    h.step();
    h.step();
    let at = panel_center(&h);
    assert!((at.x - WIDE.x / 2.0).abs() < 3.0, "{at:?}");
    assert!(at.y > WIDE.y - 120.0, "{at:?}");
    // 位置の割合はパネルの下端中央で覚える。ページ番号の中心からそこまでのずれ。
    let to_anchor = Pos2::new(WIDE.x / 2.0, WIDE.y - 44.0) - at;

    // 動かした後は、ウィンドウに対して同じ割合の位置に残る。
    let grab = panel_center(&h);
    let target = Pos2::new(WIDE.x * 0.25, WIDE.y * 0.5);
    h.hover_at(grab);
    h.step();
    h.drag_at(grab);
    h.step();
    for i in 1..=5 {
        h.hover_at(grab + (target - grab) * (i as f32 / 5.0));
        h.step();
    }
    h.drop_at(target);
    h.step();
    let before = panel_center(&h);
    h.set_size(TALL);
    h.step();
    h.step();
    let after = panel_center(&h);
    let anchor = before + to_anchor;
    let expected = Pos2::new(anchor.x / WIDE.x * TALL.x, anchor.y / WIDE.y * TALL.y) - to_anchor;
    // egui はパネルの位置をピクセルに丸めるので数 pt ずれる。付いてこなければ 150pt 以上ずれる。
    assert!(
        (after - expected).length() < 5.0,
        "after resize the panel is at {after:?}, expected about {expected:?}"
    );
}

// ---- ズームとスクロール ----

fn zoom(harness: &TestHarness) -> Zoom {
    viewer(harness).settings.zoom
}

fn pan(harness: &TestHarness) -> Vec2 {
    viewer(harness).book.as_ref().expect("book").pan
}

fn layout(harness: &TestHarness) -> Layout {
    viewer(harness)
        .book
        .as_ref()
        .and_then(|b| b.layout)
        .expect("layout")
}

fn close(a: Vec2, b: Vec2) -> bool {
    (a - b).length() < 1.0
}

/// ズームを変えたあと、新しい大きさでのデコード（デバウンス後）が終わるまで待つ。
/// （キーを押したフレームで、新しい大きさが `pending_target` に入っている）
fn settle_zoom(harness: &mut TestHarness) {
    wait_until(harness, "the zoomed target", |v| {
        v.book.as_ref().is_some_and(|b| b.pending_target.is_none())
    });
    settle(harness);
}

#[test]
fn fit_width_scrolls_down_with_space_before_turning_the_page() {
    // 横長のウィンドウに縦長のページ（300x450）: 幅合わせにすると縦にはみ出す。
    let (_dir, book) = temp_book(4, None, true);
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::W);
    settle_zoom(&mut h);
    assert_eq!(zoom(&h), Zoom::FitWidth);
    let view = layout(&h).view.size();
    let content = Vec2::new(view.x, view.x * PAGE_H as f32 / PAGE_W as f32);
    assert!(close(layout(&h).content, content), "{:?}", layout(&h));
    let top = (content.y - view.y) / 2.0;
    // 上端から読み始める
    assert!(close(pan(&h), Vec2::new(0.0, top)), "{:?}", pan(&h));

    // Space は表示領域の高さの 85% ずつ下へ。下端まで来たら次のページの上端へ。
    let mut expected = top;
    while expected > -top {
        press(&mut h, Key::Space);
        expected = (expected - view.y * 0.85).max(-top);
        assert!(close(pan(&h), Vec2::new(0.0, expected)), "{:?}", pan(&h));
        assert_eq!(shown(&h), "1");
    }
    press(&mut h, Key::Space);
    assert_eq!(shown(&h), "2");
    assert!(close(pan(&h), Vec2::new(0.0, top)), "{:?}", pan(&h));

    // ↑ で上端から戻ると、前のページの下端に出る。
    press(&mut h, Key::ArrowUp);
    assert_eq!(shown(&h), "1");
    assert!(close(pan(&h), Vec2::new(0.0, -top)), "{:?}", pan(&h));
    // ← / → はスクロールせずにページを送る。
    press(&mut h, Key::ArrowLeft);
    assert_eq!(shown(&h), "2");
    assert!(close(pan(&h), Vec2::new(0.0, top)), "{:?}", pan(&h));
}

#[test]
fn zoom_keys_step_and_return_to_fit() {
    let (_dir, book) = temp_book(4, None, true);
    let mut h = launch(&book, TALL);
    assert_eq!(zoom(&h), Zoom::Fit);
    press(&mut h, Key::Equals);
    assert_eq!(zoom(&h), Zoom::Scale(1.25));
    press(&mut h, Key::Plus);
    assert_eq!(zoom(&h), Zoom::Scale(1.5625));
    press(&mut h, Key::Minus);
    assert_eq!(zoom(&h), Zoom::Scale(1.25));
    // Fit より小さくはしない
    press(&mut h, Key::Minus);
    assert_eq!(zoom(&h), Zoom::Fit);
    press(&mut h, Key::Minus);
    assert_eq!(zoom(&h), Zoom::Fit);

    press(&mut h, Key::Plus);
    press(&mut h, Key::Num0);
    assert_eq!(zoom(&h), Zoom::Fit);
    // W / H はもう一度押すと Fit に戻る
    press(&mut h, Key::W);
    assert_eq!(zoom(&h), Zoom::FitWidth);
    press(&mut h, Key::H);
    assert_eq!(zoom(&h), Zoom::FitHeight);
    press(&mut h, Key::H);
    assert_eq!(zoom(&h), Zoom::Fit);
    // 修飾キー付きの + は egui の UI の拡大縮小用なので、ページのズームにはしない。
    h.key_press_modifiers(Modifiers::COMMAND, Key::Plus);
    h.step();
    assert_eq!(zoom(&h), Zoom::Fit);
}

#[test]
fn zoomed_pages_are_decoded_again_at_the_new_size() {
    // 元画像（300x450）より小さいウィンドウで、拡大すると元画像に近い大きさで作り直す。
    let (_dir, book) = temp_book(4, None, true);
    let mut h = launch(&book, Vec2::new(200.0, 200.0));
    let width = |h: &TestHarness| {
        let book = viewer(h).book.as_ref().expect("book");
        book.textures.peek(&0).expect("texture").tex.size()[0]
    };
    let before = width(&h);
    press(&mut h, Key::Plus);
    press(&mut h, Key::Plus);
    settle_zoom(&mut h);
    assert!(width(&h) > before, "{} -> {}", before, width(&h));
}

#[test]
fn dragging_pans_a_zoomed_page_and_clicking_still_turns_it() {
    let (_dir, book) = temp_book(4, None, true);
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::W);
    settle_zoom(&mut h);
    let start = pan(&h);
    let grab = Pos2::new(400.0, 300.0);
    h.hover_at(grab);
    h.step();
    h.drag_at(grab);
    h.step();
    for i in 1..=4 {
        h.hover_at(grab + Vec2::new(0.0, -75.0 * i as f32));
        h.step();
    }
    h.drop_at(grab + Vec2::new(0.0, -300.0));
    h.step();
    assert!(
        close(pan(&h), start + Vec2::new(0.0, -300.0)),
        "{:?}",
        pan(&h)
    );
    assert_eq!(shown(&h), "1", "a drag must not turn the page");

    // 動かさずにクリックすれば、これまでどおりページ送り（右綴じなので左半分で次へ）。
    h.hover_at(grab);
    h.step();
    h.drag_at(grab);
    h.step();
    h.drop_at(grab);
    h.step();
    settle(&mut h);
    assert_eq!(shown(&h), "2");
}

#[test]
fn zoomed_pages_open_at_the_top_of_the_reading_start_side() {
    for rtl in [true, false] {
        let (_dir, book) = temp_book(4, None, rtl);
        let mut h = launch(&book, TALL);
        if !rtl {
            press(&mut h, Key::R);
        }
        press(&mut h, Key::Plus);
        press(&mut h, Key::Plus);
        // 次のページを開くと、右綴じなら右上、左綴じなら左上から見せる。
        // （拡大中の Space はまずスクロールするので、← / → でページを送る）
        press(&mut h, if rtl { Key::ArrowLeft } else { Key::ArrowRight });
        assert_eq!(shown(&h), "2");
        let l = layout(&h);
        let lim = (l.content - l.view.size()) * 0.5;
        assert!(lim.x > 0.0 && lim.y > 0.0, "{l:?}");
        let expected = Vec2::new(if rtl { -lim.x } else { lim.x }, lim.y);
        assert!(close(pan(&h), expected), "rtl={rtl}: {:?}", pan(&h));
    }
}

#[test]
fn pinch_zooms_around_the_pointer() {
    let (_dir, book) = temp_book(4, None, true);
    let mut h = launch(&book, TALL);
    let anchor = Pos2::new(300.0, 400.0);
    // ページ上でのアンカーの位置（ページ全体の中心からの、倍率 1 での位置）
    let on_page = |h: &TestHarness| {
        let l = layout(h);
        (anchor - l.view.center() - pan(h)) / l.scale
    };
    let before = on_page(&h);
    h.hover_at(anchor);
    h.step();
    h.event(egui::Event::Zoom(2.0));
    h.step();
    h.step();
    assert_eq!(zoom(&h), Zoom::Scale(2.0));
    assert!(
        close(on_page(&h), before),
        "{:?} vs {:?}",
        on_page(&h),
        before
    );
}

#[test]
fn mouse_wheel_scrolls_a_zoomed_page() {
    let (_dir, book) = temp_book(4, None, true);
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::W);
    settle_zoom(&mut h);
    let start = pan(&h);
    h.hover_at(Pos2::new(400.0, 300.0));
    h.step();
    // 下へスクロール（内容が上へ動く）
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: Vec2::new(0.0, -200.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    for _ in 0..60 {
        h.step();
    }
    let moved = pan(&h) - start;
    assert!(
        (moved.y + 200.0).abs() < 5.0 && moved.x.abs() < 1.0,
        "{moved:?}"
    );
    assert_eq!(shown(&h), "1");
}

// ---- 手元のサンプルの本（samples/ にある場合だけ。docs/spread-detection.md を参照） ----

fn sample(path: &str) -> Option<PathBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    if path.exists() {
        Some(path)
    } else {
        eprintln!("skip: {} が無い", path.display());
        None
    }
}

/// `cargo test --release samples_ -- --ignored`
#[test]
#[ignore]
fn samples_rtl_book_realigns_at_the_first_spread() {
    let Some(book) = sample("samples/rtl/Black Jack ni Yoroshiku v01.cbz") else {
        return;
    };
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::D);
    assert_eq!(shown(&h), "1-2");
    let forward = walk(&mut h, &[Key::ArrowLeft, Key::ArrowLeft, Key::ArrowLeft]);
    assert_eq!(forward, ["3-4", "4-5", "6-7"]);
    assert_eq!(left_to_right(&h), [7, 6]);
    let backward = walk(&mut h, &[Key::ArrowRight, Key::ArrowRight, Key::ArrowRight]);
    assert_eq!(backward, ["4-5", "2-3", "1-2"]);
}

#[test]
#[ignore]
fn samples_ltr_book_realigns_at_the_spread() {
    let Some(book) = sample("samples/ltr/pepper-carrot-ltr.cbz") else {
        return;
    };
    let mut h = launch(&book, WIDE);
    press(&mut h, Key::R);
    press(&mut h, Key::D);
    let forward = walk(&mut h, &[Key::ArrowRight, Key::ArrowRight, Key::ArrowRight]);
    assert_eq!(forward, ["3-4", "4-5", "6-7"]);
    let backward = walk(&mut h, &[Key::ArrowLeft, Key::ArrowLeft]);
    assert_eq!(backward, ["4-5", "2-3"]);
}

// ---- 本ごとの記憶 ----

/// 同じウィンドウで `path` を開き直し、読み込みが終わるまで待つ。
fn reopen(harness: &mut TestHarness, path: &Path) {
    harness
        .state_mut()
        .as_mut()
        .expect("viewer")
        .open(path.to_path_buf());
    wait_until(harness, "the book to reopen", |v| {
        v.open_rx.is_none() && v.book.is_some()
    });
    settle(harness);
}

fn settings(harness: &TestHarness) -> Settings {
    viewer(harness).settings
}

#[test]
fn each_book_reopens_at_its_last_page_with_its_settings() {
    let (_a_dir, a) = temp_book(8, None, true);
    let (_b_dir, b) = temp_book(8, None, true);
    let mut h = launch(&a, WIDE);
    walk(&mut h, &[Key::ArrowLeft, Key::ArrowLeft, Key::ArrowLeft]);
    for key in [Key::D, Key::R, Key::I, Key::C, Key::W] {
        press(&mut h, key);
    }
    let a_settings = settings(&h);
    assert_eq!(viewer(&h).book.as_ref().map(|b| b.page), Some(3));
    assert!(a_settings.spread_mode && !a_settings.rtl && !a_settings.show_info);
    assert_eq!(a_settings.zoom, Zoom::FitWidth);

    // 初めての本は、最後に見ていた本（a）と同じ設定で、先頭から開く。
    reopen(&mut h, &b);
    assert_eq!(settings(&h), a_settings);
    assert_eq!(viewer(&h).book.as_ref().map(|b| b.page), Some(0));
    assert!(viewer(&h).book.as_ref().is_some_and(|b| b.spread_mode));
    press(&mut h, Key::D); // b だけ単ページに戻す
    press(&mut h, Key::ArrowRight);
    assert!(!settings(&h).spread_mode);

    // a は前回のページと設定で開く（b での変更は a に影響しない）。
    reopen(&mut h, &a);
    assert_eq!(settings(&h), a_settings);
    assert_eq!(viewer(&h).book.as_ref().map(|b| b.page), Some(3));
    assert_eq!(shown(&h), "4-5");

    // b も、自分の設定とページで開く。
    reopen(&mut h, &b);
    assert!(!settings(&h).spread_mode);
    assert_eq!(viewer(&h).book.as_ref().map(|b| b.page), Some(1));
}

#[test]
fn an_explicit_page_wins_over_the_remembered_one() {
    let (_dir, book) = temp_book(8, None, true);
    let mut h = launch(&book, TALL);
    walk(&mut h, &[Key::ArrowLeft, Key::ArrowLeft, Key::ArrowLeft]);
    reopen(&mut h, &book.join("002.png"));
    assert_eq!(shown(&h), "2");
}

// ---- モード切り替えのトースト ----

fn toast(harness: &TestHarness) -> Option<Mode> {
    viewer(harness).toast.as_ref().map(|t| t.mode)
}

#[test]
fn mode_keys_show_the_new_mode_briefly() {
    let (_dir, book) = temp_book(4, None, true);
    let mut h = launch(&book, WIDE);
    assert_eq!(toast(&h), None);
    let expected = [
        (Key::R, Mode::LeftToRight),
        (Key::R, Mode::RightToLeft),
        (Key::D, Mode::Spread),
        (Key::D, Mode::Single),
        (Key::W, Mode::FitWidth),
        (Key::W, Mode::FitPage),
        (Key::H, Mode::FitHeight),
        (Key::Num0, Mode::FitPage),
    ];
    for (key, mode) in expected {
        press(&mut h, key);
        assert_eq!(toast(&h), Some(mode), "{key:?}");
    }
    // 少し経つと消える。
    wait_until(&mut h, "the toast to disappear", |v| v.toast.is_none());
    // ページ送りでは出ない。
    press(&mut h, Key::ArrowLeft);
    assert_eq!(toast(&h), None);
}

// ---- メニューの操作 ----

#[test]
fn menu_commands_go_through_the_same_path_as_keys() {
    use super::ViewCommand;
    let (_dir, book) = temp_book(8, None, true);
    let mut h = launch(&book, TALL);
    let run = |h: &mut TestHarness, command| {
        h.state_mut().as_mut().expect("viewer").queue(command);
        h.step();
        settle(h);
    };
    run(&mut h, ViewCommand::Next);
    assert_eq!(shown(&h), "2");
    run(&mut h, ViewCommand::Last);
    assert_eq!(shown(&h), "8");
    run(&mut h, ViewCommand::Prev);
    assert_eq!(shown(&h), "7");
    run(&mut h, ViewCommand::ToggleRtl);
    assert!(!settings(&h).rtl);
    assert_eq!(toast(&h), Some(Mode::LeftToRight));
    run(&mut h, ViewCommand::FitWidth);
    assert_eq!(settings(&h).zoom, Zoom::FitWidth);
    run(&mut h, ViewCommand::GoTo);
    assert!(viewer(&h).jump.is_some());
}

#[cfg(target_os = "windows")]
#[test]
fn m_toggles_the_windows_menu_bar() {
    let (_dir, book) = temp_book(4, None, true);
    let mut h = launch(&book, TALL);

    assert!(settings(&h).show_menu);
    assert!(h.query_by_label("File").is_some());
    assert!(h.query_by_label("View").is_some());
    assert!(h.query_by_label("Go").is_some());
    assert!(h.query_by_label("Window").is_some());

    press(&mut h, Key::M);
    assert!(!settings(&h).show_menu);
    assert!(h.query_by_label("File").is_none());
    assert!(h.query_by_label("View").is_none());

    press(&mut h, Key::M);
    assert!(settings(&h).show_menu);
    assert!(h.query_by_label("File").is_some());
    assert!(h.query_by_label("View").is_some());
}

#[cfg(target_os = "windows")]
#[test]
fn windows_menu_view_and_go_actions_work() {
    let (_dir, book) = temp_book(8, None, true);
    let mut h = launch(&book, TALL);
    assert_eq!(shown(&h), "1");
    assert!(settings(&h).rtl);

    // View > Right to Left
    h.get_by_label("View").click();
    h.run_steps(2);
    h.get_by_label_contains("Right to Left").click();
    h.run_steps(2);
    settle(&mut h);
    assert!(!settings(&h).rtl);
    assert_eq!(toast(&h), Some(Mode::LeftToRight));

    // View > Fit Width
    h.get_by_label("View").click();
    h.run_steps(2);
    h.get_by_label_contains("Fit Width").click();
    h.run_steps(2);
    settle(&mut h);
    assert_eq!(settings(&h).zoom, Zoom::FitWidth);

    // View > Show Menu Bar hides the menu bar
    h.get_by_label("View").click();
    h.run_steps(2);
    h.get_by_label_contains("Show Menu Bar").click();
    h.run_steps(2);
    assert!(!settings(&h).show_menu);
    assert!(h.query_by_label("View").is_none());

    // Bring it back with M, then test Go > Next Page, Last Page, and Go to Page…
    press(&mut h, Key::M);
    assert!(settings(&h).show_menu);

    h.get_by_label("Go").click();
    h.run_steps(2);
    h.get_by_label_contains("Next Page").click();
    h.run_steps(2);
    settle(&mut h);
    assert_eq!(shown(&h), "2");

    h.get_by_label("Go").click();
    h.run_steps(2);
    h.get_by_label_contains("Last Page").click();
    h.run_steps(2);
    settle(&mut h);
    assert_eq!(shown(&h), "8");

    h.get_by_label("Go").click();
    h.run_steps(2);
    h.get_by_label_contains("Go to Page…").click();
    h.run_steps(2);
    assert!(viewer(&h).jump.is_some());
}

#[cfg(target_os = "windows")]
#[test]
fn windows_ctrl_w_does_not_trigger_fit_width() {
    let (_dir, book) = temp_book(4, None, true);
    let mut h = launch(&book, TALL);
    assert_eq!(settings(&h).zoom, Zoom::Fit);

    h.key_press_modifiers(Modifiers::CTRL, Key::W);
    settle(&mut h);
    assert_eq!(settings(&h).zoom, Zoom::Fit);
}
