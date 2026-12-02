//! UI スレッド側。ここではデコードも I/O もしない（ワーカーの結果をテクスチャ化して描くだけ）。
//!
//! ウィンドウごとに [`Viewer`] を 1 つ持つ。最初のウィンドウ（ルート）は [`ViewerApp`] が直接持ち、
//! 追加のウィンドウは egui の deferred viewport として、それぞれ独立に再描画される。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;

use egui::{
    Color32, Key, Pos2, Rect, Sense, TextureHandle, TextureOptions, Vec2, ViewportBuilder,
    ViewportCommand, ViewportId,
};

use crate::cache::Lru;
use crate::loader::{Job, Loader};
use crate::macos_open_files::DockOpenFiles;
use crate::source::{self, PageSource};
use crate::spread::{self, EdgeProfile};

use history::History;
use toast::Toast;
use view::Zoom;

/// 保持するテクスチャ枚数（表示中 + 先読み + 戻り用）。ウィンドウごと。メモリと相談して調整。
const TEXTURE_CACHE: usize = 8;
/// 先読みするページ（現在ページからの相対位置、優先順）。
const PREFETCH: &[isize] = &[0, 1, 2, -1, 3];
/// ルーペの倍率。
const LOUPE_ZOOM: f32 = 2.0;
/// ルーペ用の高解像度テクスチャの保持数（表示中のページ = 見開きで最大 2 枚）。
const LOUPE_TEXTURES: usize = 2;
/// ウィンドウサイズ変更が落ち着くまで待つ時間（秒）。
const RESIZE_DEBOUNCE: f64 = 0.15;
const APP_TITLE: &str = "Flippy Viewer";
const DEFAULT_WINDOW_SIZE: Vec2 = Vec2::new(1000.0, 1400.0);
/// 新しいウィンドウを前のウィンドウから少しずらして出す量（論理 pt）。
const CASCADE_OFFSET: f32 = 28.0;

type OpenResult = Result<(Arc<dyn PageSource>, usize), String>;

/// ウィンドウの初期設定（ルートと追加ウィンドウで共通）。
pub fn window_builder() -> ViewportBuilder {
    let builder = ViewportBuilder::default()
        .with_title(APP_TITLE)
        .with_inner_size(DEFAULT_WINDOW_SIZE)
        .with_min_inner_size([320.0, 240.0])
        .with_drag_and_drop(true);
    match app_icon() {
        Some(icon) => builder.with_icon(icon),
        None => builder,
    }
}

/// アプリのアイコン（assets/generate-icon.swift で生成したもの）。
///
/// eframe はアイコンが指定されていないと egui のロゴを使い、macOS では起動時に
/// Dock のアイコンまでそれで上書きしてしまう（.app の .icns より優先される）。
/// 同じ画像を渡して、.app の外で動かしたとき（`cargo run`）も同じアイコンにする。
fn app_icon() -> Option<Arc<egui::IconData>> {
    static ICON: OnceLock<Option<Arc<egui::IconData>>> = OnceLock::new();
    ICON.get_or_init(|| {
        eframe::icon_data::from_png_bytes(include_bytes!("../assets/flippy-viewer.png"))
            .map(Arc::new)
            .inspect_err(|error| log::warn!("failed to load the app icon: {error}"))
            .ok()
    })
    .clone()
}

pub struct ViewerApp {
    ctx: egui::Context,
    /// 最初のウィンドウ。
    root: Viewer,
    /// ほかのウィンドウが残っている間にルートが閉じられた場合、アプリを終了せず隠しておく。
    root_hidden: bool,
    windows: Vec<ChildWindow>,
    next_window: u64,
    dock_open_files: DockOpenFiles,
    /// 各ウィンドウへのドロップ。振り分け（既存ウィンドウを前面に出すか）はルートの logic で行う。
    drop_tx: Sender<(ViewportId, PathBuf)>,
    drop_rx: Receiver<(ViewportId, PathBuf)>,
    history: Arc<Mutex<History>>,
    #[cfg(target_os = "macos")]
    menu: menu::AppMenu,
    #[cfg(target_os = "windows")]
    win_app_tx: Sender<WinAppEvent>,
    #[cfg(target_os = "windows")]
    win_app_rx: Receiver<WinAppEvent>,
}

/// Windows メニューからアプリ全体（`ViewerApp`）へ送る要求。
#[cfg(target_os = "windows")]
enum WinAppEvent {
    Open(PathBuf),
    Exit,
}

/// ファイルを開く要求の出どころ。
#[derive(Clone, Copy)]
enum OpenOrigin {
    /// Finder / Dock（起動引数も含む）
    Dock,
    /// このウィンドウへのドラッグ&ドロップ
    Drop(ViewportId),
}

/// 追加のウィンドウ。描画は deferred viewport のコールバック（メインスレッド）で行う。
struct ChildWindow {
    id: ViewportId,
    /// 毎フレーム同じものを渡す（変えると egui がウィンドウの位置やサイズを変更しにいく）。
    builder: ViewportBuilder,
    viewer: Arc<Mutex<Viewer>>,
    closed: Arc<AtomicBool>,
}

/// 1 ウィンドウ分の状態。
struct Viewer {
    ctx: egui::Context,
    viewport_id: ViewportId,
    book: Option<Book>,
    error: Option<String>,
    settings: Settings,
    open_rx: Option<Receiver<OpenResult>>,
    /// 表示中（または読み込み中）の本のパス（[`source::book_location`] の本の部分）。
    /// 同じ本が再度開かれたときに、このウィンドウを探すため。
    book_path: Option<PathBuf>,
    /// 読み込み中に「このページを表示して」と頼まれたときのページ名。読み込み完了時に適用する。
    goto_page: Option<String>,
    drop_tx: Sender<(ViewportId, PathBuf)>,
    /// J キーで開く「ページへ移動」ダイアログ。開いている間は通常のキー操作を止める。
    jump: Option<JumpDialog>,
    /// コントロールパネルをドラッグで動かした位置（ウィンドウに対する割合）。
    /// None なら下端の中央。ウィンドウの大きさが変わっても、同じ割合の位置に置く。
    controls_at: Option<Vec2>,
    /// 本ごとのページと設定の記憶（全ウィンドウで共有）。
    history: Arc<Mutex<History>>,
    /// 最後に `history` へ記録した (本, ページ, 設定)。変わったときだけ記録し直す。
    recorded: Option<(PathBuf, usize, Settings)>,
    /// R / D / W / H / 0 で切り替えたモードを、画面中央に一瞬だけ示す表示。
    toast: Option<Toast>,
    /// メニューから届いた操作。次の描画でキー入力と一緒に処理する。
    commands: Vec<ViewCommand>,
    /// 前面にあるとき、最後にメニューへ知らせた状態（前面でなければ None）。
    menu_state_sent: Option<MenuState>,
    /// Windows メニューからアプリ全体への要求（ファイルを開く・終了）。
    #[cfg(target_os = "windows")]
    win_app_tx: Option<Sender<WinAppEvent>>,
    /// Windows メニューの「Open Recent」キャッシュ（`history.revision()` が変わったときだけ更新）。
    #[cfg(target_os = "windows")]
    recent_cache: (Option<u64>, Vec<PathBuf>),
}

/// 「ページへ移動」ダイアログの入力状態。
#[derive(Default)]
struct JumpDialog {
    text: String,
    /// 開いた直後に入力欄へフォーカスを移す
    focus_pending: bool,
}

/// キー操作で切り替える表示設定。本ごとに記憶し（[`history`]）、初めての本と新しいウィンドウには
/// 最後に表示していた本の設定を使う。項目を足したときに古い保存データも読めるよう、足りない項目は既定値にする。
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Settings {
    /// 右綴じ（→キーで前のページ）。日本の漫画向けにデフォルト true。
    rtl: bool,
    show_info: bool,
    spread_mode: bool,
    /// マウス操作用のコントロールパネル（C キーで切り替え）
    show_controls: bool,
    /// Windows のメニューバー表示（M キーで切り替え。macOS では使わない）。
    show_menu: bool,
    /// ズーム（W / H / 0 / + / - キー、ピンチ）。ページを移っても保つ。
    zoom: Zoom,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            rtl: true,
            show_info: true,
            spread_mode: false,
            show_controls: true,
            show_menu: true,
            zoom: Zoom::Fit,
        }
    }
}

/// ページ移動の操作。キー・クリック・コントロールパネルで共通に使う（[`Book::navigate`]）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Nav {
    /// 次へ。見開き表示中は 2 ページ（見開きの絵が分かれてしまう場合は 1 ページ）。
    Next,
    Prev,
    /// 1 ページだけ進む / 戻る（見開きの組み合わせをずらす）。
    ShiftNext,
    ShiftPrev,
    /// [`SKIP_PAGES`] ページ進む / 戻る。本の端を越える場合は端で止まる。
    SkipNext,
    SkipPrev,
    First,
    Last,
    /// 指定のページ（0 始まり）へ。
    To(usize),
}

/// Ctrl + ← / → とコントロールパネルの ▶▶ で進む・戻るページ数。
const SKIP_PAGES: usize = 10;

struct Book {
    source: Arc<dyn PageSource>,
    loader: Loader,
    page: usize,
    /// 現在の縮小先サイズ（物理ピクセル）
    target: [u32; 2],
    generation: u64,
    /// サイズ変更検知: (新サイズ, 変化を最初に見た時刻)
    pending_target: Option<([u32; 2], f64)>,
    textures: Lru<usize, PageTex>,
    errors: HashMap<usize, String>,
    /// 先読み計画を最後に出した (ページ, 世代, 見開き, ルーペ)
    planned: Option<(usize, u64, bool, bool)>,
    /// ルーペ（L キー / 右クリックで切り替え）
    loupe: bool,
    /// ルーペ用に、表示中のページを通常の `LOUPE_ZOOM` 倍の解像度でデコードしたもの。
    /// 届くまでは通常のテクスチャを拡大して見せる。
    loupe_textures: Lru<usize, PageTex>,
    title_sent_for: Option<(usize, Option<usize>, bool, bool)>,
    spread_mode: bool,
    /// 見開きの判定用の、ページの端のプロファイル。小さい（1 ページ数 KB）ので本を閉じるまで持つ。
    edges: HashMap<usize, EdgeProfile>,
    /// スクロール位置（[`view`] を参照）。ページが変わると、そのページの読み始めの位置に戻す。
    pan: Vec2,
    /// `pan` がどのページのためのものか。`page` と違えば、次の描画で読み始めの位置に置き直す。
    pan_for: Option<usize>,
    /// 次にページを置き直すとき、読み終わりの位置（下端）に置く（↑ で前のページへ戻ったとき）。
    land_at_end: bool,
    /// 直前の描画での配置。キー入力（Space でのスクロールなど）は、これを見て判断する。
    layout: Option<Layout>,
}

/// 描画したときのページ全体の配置。
#[derive(Clone, Copy, Debug)]
struct Layout {
    /// Fit の配置に掛けた倍率
    scale: f32,
    /// ページ全体（見開きなら 2 ページ）の、表示上の大きさ（論理 pt）
    content: Vec2,
    /// 表示領域
    view: Rect,
    /// 表示中の（見開きなら最初の）ページの、元画像に対する表示倍率（物理ピクセル比）
    actual: Option<f32>,
}

struct PageTex {
    tex: TextureHandle,
    target: [u32; 2],
    /// 元画像の大きさ（ズーム率の表示に使う）
    source_size: [u32; 2],
}

/// ページ表示領域でのクリックやジェスチャー。
struct PageClicks {
    /// 左クリックの位置（ページ送り）
    primary: Option<Pos2>,
    /// 右クリック（ルーペの切り替え）
    secondary: bool,
    /// ピンチ / ⌘ + ホイール（Windows は Ctrl）でのズーム: (倍率の変化, 中心にする位置)
    zoom: Option<(f32, Pos2)>,
}

#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
/// メニューから 1 つのウィンドウに対して行う操作。キーと同じ処理に流す（[`Keys::apply`]）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewCommand {
    ToggleRtl,
    ToggleSpread,
    FitPage,
    FitWidth,
    FitHeight,
    ZoomIn,
    ZoomOut,
    ToggleInfo,
    ToggleControls,
    ToggleLoupe,
    /// 次のページ（綴じ方向によらず、読み進める方向）
    Next,
    Prev,
    ShiftNext,
    ShiftPrev,
    SkipNext,
    SkipPrev,
    First,
    Last,
    /// 「ページへ移動」ダイアログを開く
    GoTo,
}

#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
/// メニューの表示（チェックと有効・無効）に使う、ウィンドウの状態。
#[derive(Clone, Copy, Debug, PartialEq)]
struct MenuState {
    settings: Settings,
    loupe: bool,
    has_book: bool,
}

/// 1 フレーム分のキー入力。
#[derive(Default)]
struct Keys {
    open_jump: bool,
    toggle_loupe: bool,
    /// ← / → でのページ送り（右綴じなら ← が次）
    next: bool,
    prev: bool,
    /// Shift + ← / →
    shift_next: bool,
    shift_prev: bool,
    /// Ctrl + ← / →
    skip_next: bool,
    skip_prev: bool,
    /// Space / PageDown / ↓（はみ出していればスクロール、そうでなければ次のページ）
    scroll_forward: bool,
    /// PageUp / Backspace / ↑
    scroll_backward: bool,
    first: bool,
    last: bool,
    toggle_fs: bool,
    exit_fs: bool,
    toggle_rtl: bool,
    toggle_info: bool,
    toggle_spread: bool,
    toggle_controls: bool,
    #[cfg(target_os = "windows")]
    toggle_menu: bool,
    #[cfg(target_os = "windows")]
    open_files: bool,
    #[cfg(target_os = "windows")]
    open_folder: bool,
    #[cfg(target_os = "windows")]
    close_window: bool,
    zoom_in: bool,
    zoom_out: bool,
    zoom_fit: bool,
    fit_width: bool,
    fit_height: bool,
    fullscreen: bool,
}

impl Keys {
    /// メニューの操作を、対応するキーが押されたものとして足す。
    fn apply(&mut self, command: ViewCommand) {
        let flag = match command {
            ViewCommand::ToggleRtl => &mut self.toggle_rtl,
            ViewCommand::ToggleSpread => &mut self.toggle_spread,
            ViewCommand::FitPage => &mut self.zoom_fit,
            ViewCommand::FitWidth => &mut self.fit_width,
            ViewCommand::FitHeight => &mut self.fit_height,
            ViewCommand::ZoomIn => &mut self.zoom_in,
            ViewCommand::ZoomOut => &mut self.zoom_out,
            ViewCommand::ToggleInfo => &mut self.toggle_info,
            ViewCommand::ToggleControls => &mut self.toggle_controls,
            ViewCommand::ToggleLoupe => &mut self.toggle_loupe,
            ViewCommand::Next => &mut self.next,
            ViewCommand::Prev => &mut self.prev,
            ViewCommand::ShiftNext => &mut self.shift_next,
            ViewCommand::ShiftPrev => &mut self.shift_prev,
            ViewCommand::SkipNext => &mut self.skip_next,
            ViewCommand::SkipPrev => &mut self.skip_prev,
            ViewCommand::First => &mut self.first,
            ViewCommand::Last => &mut self.last,
            ViewCommand::GoTo => &mut self.open_jump,
        };
        *flag = true;
    }

    fn read(i: &egui::InputState, rtl: bool) -> Self {
        let right = i.key_pressed(Key::ArrowRight);
        let left = i.key_pressed(Key::ArrowLeft);
        let (r_next, r_prev) = if rtl { (left, right) } else { (right, left) };
        let shift = i.modifiers.shift;
        // Ctrl + ← / → は 10 ページ。通常のページ送りとしては扱わない。
        let ctrl = i.modifiers.ctrl;
        let (step_next, step_prev) = (r_next && !ctrl, r_prev && !ctrl);
        // ⌘ / Ctrl 付きの + / - / 0 は egui が UI の拡大縮小に使うので、ここでは修飾キーなしだけを見る。
        let plain = !i.modifiers.command && !i.modifiers.ctrl;
        Self {
            open_jump: i.key_pressed(Key::J),
            toggle_loupe: i.key_pressed(Key::L),
            next: step_next && !shift,
            prev: step_prev && !shift,
            shift_next: step_next && shift,
            shift_prev: step_prev && shift,
            skip_next: r_next && ctrl,
            skip_prev: r_prev && ctrl,
            scroll_forward: i.key_pressed(Key::Space)
                || i.key_pressed(Key::PageDown)
                || i.key_pressed(Key::ArrowDown),
            scroll_backward: i.key_pressed(Key::PageUp)
                || i.key_pressed(Key::Backspace)
                || i.key_pressed(Key::ArrowUp),
            first: i.key_pressed(Key::Home),
            last: i.key_pressed(Key::End),
            toggle_fs: i.key_pressed(Key::F) || i.key_pressed(Key::F11),
            exit_fs: i.key_pressed(Key::Escape),
            toggle_rtl: i.key_pressed(Key::R),
            toggle_info: i.key_pressed(Key::I),
            toggle_spread: i.key_pressed(Key::D),
            toggle_controls: i.key_pressed(Key::C),
            #[cfg(target_os = "windows")]
            toggle_menu: plain && !i.modifiers.alt && i.key_pressed(Key::M),
            #[cfg(target_os = "windows")]
            open_files: ctrl && !shift && !i.modifiers.alt && i.key_pressed(Key::O),
            #[cfg(target_os = "windows")]
            open_folder: ctrl && shift && !i.modifiers.alt && i.key_pressed(Key::O),
            #[cfg(target_os = "windows")]
            close_window: ctrl && !shift && !i.modifiers.alt && i.key_pressed(Key::W),
            zoom_in: plain && (i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals)),
            zoom_out: plain && i.key_pressed(Key::Minus),
            zoom_fit: plain && i.key_pressed(Key::Num0),
            fit_width: plain && i.key_pressed(Key::W),
            fit_height: plain && i.key_pressed(Key::H),
            fullscreen: i.viewport().fullscreen.unwrap_or(false),
        }
    }
}

impl ViewerApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        initial: Option<PathBuf>,
        dock_open_files: DockOpenFiles,
    ) -> Self {
        dock_open_files.set_context(&cc.egui_ctx);
        let (drop_tx, drop_rx) = mpsc::channel();
        #[cfg(target_os = "windows")]
        let (win_app_tx, win_app_rx) = mpsc::channel();
        let history: History = cc
            .storage
            .and_then(|storage| eframe::get_value(storage, history::STORAGE_KEY))
            .unwrap_or_default();
        let history = Arc::new(Mutex::new(history));
        let mut root = Viewer::new(
            cc.egui_ctx.clone(),
            ViewportId::ROOT,
            Arc::clone(&history),
            drop_tx.clone(),
        );
        #[cfg(target_os = "windows")]
        root.set_win_app_tx(win_app_tx.clone());
        if let Some(path) = initial {
            root.open(path);
        }
        Self {
            ctx: cc.egui_ctx.clone(),
            root,
            root_hidden: false,
            windows: Vec::new(),
            next_window: 0,
            dock_open_files,
            drop_tx,
            drop_rx,
            history,
            #[cfg(target_os = "macos")]
            menu: menu::AppMenu::install(&cc.egui_ctx),
            #[cfg(target_os = "windows")]
            win_app_tx,
            #[cfg(target_os = "windows")]
            win_app_rx,
        }
    }

    /// 前面にあるウィンドウ（どれも前面になければルート）。
    #[cfg(target_os = "macos")]
    fn focused_window(&self, ctx: &egui::Context) -> ViewportId {
        self.live_windows()
            .map(|w| w.id)
            .find(|&id| ctx.input_for(id, |i| i.viewport().focused == Some(true)))
            .unwrap_or(ViewportId::ROOT)
    }

    /// メニューの操作を処理し、メニューのチェックなどを前面のウィンドウに合わせる。
    #[cfg(target_os = "macos")]
    fn handle_menu(&mut self, ctx: &egui::Context) {
        let focused = self.focused_window(ctx);
        for action in self.menu.poll() {
            match action {
                menu::MenuAction::Open => {
                    let picked = rfd::FileDialog::new()
                        .set_title("Open")
                        .add_filter(
                            "Images and archives",
                            &source::openable_extensions().collect::<Vec<_>>(),
                        )
                        .pick_files_or_folders();
                    for path in picked.into_iter().flatten() {
                        self.route_open(ctx, path, OpenOrigin::Dock);
                    }
                }
                menu::MenuAction::OpenRecent(path) => {
                    self.route_open(ctx, path, OpenOrigin::Dock);
                }
                menu::MenuAction::View(command) => {
                    log::debug!("menu: {command:?}");
                    self.with_viewer(focused, |viewer| viewer.queue(command));
                }
            }
        }

        let mut state = None;
        self.with_viewer(focused, |viewer| state = Some(viewer.menu_state()));
        if let Some(state) = state {
            self.menu.sync(state);
        }
        let history = lock(&self.history);
        self.menu
            .sync_recent(history.revision(), || history.recent(menu::RECENT_BOOKS));
    }

    #[cfg(target_os = "windows")]
    fn handle_win_app_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.win_app_rx.try_recv() {
            match event {
                WinAppEvent::Open(path) => self.route_open(ctx, path, OpenOrigin::Dock),
                WinAppEvent::Exit => {
                    self.windows.clear();
                    self.root_hidden = false;
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
                }
            }
        }
    }

    /// ファイルを開く要求の振り分け:
    /// - その本を既にどこかのウィンドウで開いていれば（読み込み中を含む）、そのウィンドウを前面に
    ///   出す。本の中の画像ファイルが指定されていれば、そのページへ移動する。
    /// - Finder / Dock からなら、ルートがまだ何も開いていなければルートで、そうでなければ新しい
    ///   ウィンドウで開く。
    /// - ドロップなら、ドロップされたウィンドウで開き直す。
    fn route_open(&mut self, ctx: &egui::Context, path: PathBuf, origin: OpenOrigin) {
        let (book_path, page) = source::book_location(&normalize_path(&path));
        if let Some(id) = self.window_showing(&book_path) {
            log::info!("{} is already open; focusing its window", path.display());
            if let Some(name) = page {
                self.with_viewer(id, |viewer| viewer.show_page_named(name));
            }
            ctx.send_viewport_cmd_to(id, ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(id, ViewportCommand::Focus);
            request_root_pass(ctx);
            return;
        }

        match origin {
            OpenOrigin::Dock if self.root.is_empty() => {
                self.root.open(path);
                if self.root_hidden {
                    self.root_hidden = false;
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
                }
            }
            OpenOrigin::Dock => self.spawn_window(ctx, path),
            // ドロップ先のウィンドウが既に閉じられていれば何もしない。
            OpenOrigin::Drop(id) => self.with_viewer(id, |viewer| viewer.open(path)),
        }
    }

    /// `book_path` の本を表示しているウィンドウ。閉じられた追加ウィンドウは除く。
    fn window_showing(&self, book_path: &Path) -> Option<ViewportId> {
        if self.root.book_path.as_deref() == Some(book_path) {
            return Some(ViewportId::ROOT);
        }
        self.live_windows()
            .find(|w| {
                w.viewer
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .book_path
                    .as_deref()
                    == Some(book_path)
            })
            .map(|w| w.id)
    }

    /// `id` のウィンドウの Viewer に対して `f` を実行する（閉じられていれば何もしない）。
    fn with_viewer(&mut self, id: ViewportId, f: impl FnOnce(&mut Viewer)) {
        if id == ViewportId::ROOT {
            f(&mut self.root);
        } else if let Some(window) = self.live_windows().find(|w| w.id == id) {
            f(&mut window.viewer.lock().unwrap_or_else(PoisonError::into_inner));
        }
    }

    fn live_windows(&self) -> impl Iterator<Item = &ChildWindow> {
        self.windows
            .iter()
            .filter(|w| !w.closed.load(Ordering::Relaxed))
    }

    fn spawn_window(&mut self, ctx: &egui::Context, path: PathBuf) {
        let id = ViewportId::from_hash_of(("viewer-window", self.next_window));
        self.next_window += 1;

        log::info!("opening {} in a new window", path.display());
        let mut viewer = Viewer::new(
            self.ctx.clone(),
            id,
            Arc::clone(&self.history),
            self.drop_tx.clone(),
        );
        #[cfg(target_os = "windows")]
        viewer.set_win_app_tx(self.win_app_tx.clone());
        viewer.open(path);

        // ルートの位置を基準に、開いているウィンドウ数に応じて右下へずらす。
        let (outer, inner) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect));
        let mut builder = window_builder();
        if let Some(inner) = inner {
            builder = builder.with_inner_size(inner.size());
        }
        if let Some(outer) = outer {
            let steps = (self.windows.len() % 8 + 1) as f32;
            builder = builder.with_position(outer.min + Vec2::splat(CASCADE_OFFSET * steps));
        }

        self.windows.push(ChildWindow {
            id,
            builder,
            viewer: Arc::new(Mutex::new(viewer)),
            closed: Arc::new(AtomicBool::new(false)),
        });
        // 新しいウィンドウは ui パスの show_viewport_deferred で作られるので、
        // ルートが隠れていても ui を走らせる。
        request_root_pass(ctx);
    }
}

/// ダイアログに入力された 1 始まりのページ番号を、0 始まりのページ番号にする。
/// 範囲外は端に寄せる（0 → 最初のページ、全ページ数より大きい → 最後のページ）。
/// 数字が入力されていなければ `None`。
fn parse_page_number(text: &str, total: usize) -> Option<usize> {
    let digits = text.trim();
    if total == 0 || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // usize に収まらないほど大きな数も「最後のページ」として扱う。
    let page = digits.parse::<usize>().unwrap_or(usize::MAX);
    Some(page.clamp(1, total) - 1)
}

/// ページ名（ファイル名）からページ番号を探す。
fn find_page(source: &dyn PageSource, name: &str) -> Option<usize> {
    (0..source.len()).find(|&i| source.page_name(i) == name)
}

/// 同じファイルかどうかの比較用に絶対パスにする。UI スレッドで呼ぶので、
/// ファイルシステムに触る `canonicalize` は使わない（シンボリックリンクは区別したまま）。
fn normalize_path(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// ルートの ui パスを必ず走らせる（ウィンドウの追加・削除は ui パスでしか反映されない）。
/// panic で毒された Mutex でも中身を使う（記憶が壊れても表示は続ける）。
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn request_root_pass(ctx: &egui::Context) {
    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
    ctx.request_repaint_of(ViewportId::ROOT);
}

impl Viewer {
    fn new(
        ctx: egui::Context,
        viewport_id: ViewportId,
        history: Arc<Mutex<History>>,
        drop_tx: Sender<(ViewportId, PathBuf)>,
    ) -> Self {
        let settings = lock(&history).last_settings();
        Self {
            ctx,
            viewport_id,
            book: None,
            error: None,
            settings,
            open_rx: None,
            book_path: None,
            goto_page: None,
            drop_tx,
            jump: None,
            controls_at: None,
            history,
            recorded: None,
            toast: None,
            commands: Vec::new(),
            menu_state_sent: None,
            #[cfg(target_os = "windows")]
            win_app_tx: None,
            #[cfg(target_os = "windows")]
            recent_cache: (None, Vec::new()),
        }
    }

    #[cfg(target_os = "windows")]
    fn set_win_app_tx(&mut self, tx: Sender<WinAppEvent>) {
        self.win_app_tx = Some(tx);
    }

    /// 何も表示しておらず、読み込み中でもない。
    fn is_empty(&self) -> bool {
        self.book.is_none() && self.open_rx.is_none()
    }

    /// 開いている本を閉じる（テクスチャとローダーを解放する）。
    fn reset(&mut self) {
        self.book = None;
        self.error = None;
        self.open_rx = None;
        self.book_path = None;
        self.goto_page = None;
        self.jump = None;
        self.ctx.send_viewport_cmd_to(
            self.viewport_id,
            ViewportCommand::Title(APP_TITLE.to_owned()),
        );
    }

    /// 読み込み中のものがあれば捨てて、`path` を開き直す。
    fn open(&mut self, path: PathBuf) {
        let thread_path = path.clone();
        let (book_path, page) = source::book_location(&normalize_path(&path));
        self.book_path = Some(book_path);
        // 本の中の画像ファイルが指定されたら、記憶しているページよりそちらを優先する。
        self.goto_page = page;
        let ctx = self.ctx.clone();
        let viewport_id = self.viewport_id;
        let (tx, rx) = mpsc::channel();
        self.open_rx = Some(rx);
        self.error = None;

        if let Err(error) = thread::Builder::new()
            .name("open-source".to_owned())
            .spawn(move || {
                let result = source::open(&thread_path).map_err(|error| format!("{error:#}"));
                let _ = tx.send(result);
                // 結果を取り込むフレーム（ルートが隠れていれば logic）を起こす。
                ctx.request_repaint_of(viewport_id);
            })
        {
            self.open_rx = None;
            self.book_path = None;
            self.error = Some(format!("開けません: {error}"));
        }
    }

    /// 表示中の本のページ `name` へ移動する。読み込み中なら、読み込み完了時に移動する。
    fn show_page_named(&mut self, name: String) {
        match &mut self.book {
            Some(book) if self.open_rx.is_none() => {
                if let Some(page) = find_page(book.source.as_ref(), &name) {
                    log::debug!("jump to page {} ({name})", page + 1);
                    book.page = page;
                    self.ctx.request_repaint_of(self.viewport_id);
                }
            }
            _ => self.goto_page = Some(name),
        }
    }

    fn poll_open(&mut self) {
        let result = self.open_rx.as_ref().and_then(|rx| match rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("読み込み処理が終了しました".to_owned())),
        });
        if let Some(result) = result {
            self.open_rx = None;
            self.finish_open(result);
        }
    }

    fn finish_open(&mut self, result: OpenResult) {
        match result {
            Ok((src, _)) if src.len() == 0 => {
                self.book_path = None;
                self.error = Some("画像が見つかりません".to_owned());
            }
            Ok((src, start)) => {
                log::info!("opened {} ({} pages)", src.title(), src.len());
                // 前回開いたときのページと設定。初めての本なら、最後に見ていた本の設定で先頭から。
                let remembered = self
                    .book_path
                    .as_deref()
                    .and_then(|p| lock(&self.history).get(p));
                self.settings = match &remembered {
                    Some(state) => state.settings,
                    None => lock(&self.history).last_settings(),
                };
                let start = self
                    .goto_page
                    .take()
                    .and_then(|name| find_page(src.as_ref(), &name))
                    .or_else(|| {
                        let state = remembered?;
                        find_page(src.as_ref(), &state.page_name)
                            .or(Some(state.page.min(src.len() - 1)))
                    })
                    .unwrap_or(start);
                self.error = None;
                // 旧 Book（とその Loader）はここで drop され、ワーカーは停止する。
                self.book = Some(Book {
                    loader: Loader::new(Arc::clone(&src), self.ctx.clone(), self.viewport_id),
                    source: src,
                    page: start,
                    target: [0, 0],
                    generation: 0,
                    pending_target: None,
                    textures: Lru::new(TEXTURE_CACHE),
                    errors: HashMap::new(),
                    planned: None,
                    loupe: false,
                    loupe_textures: Lru::new(LOUPE_TEXTURES),
                    title_sent_for: None,
                    spread_mode: self.settings.spread_mode,
                    edges: HashMap::new(),
                    pan: Vec2::ZERO,
                    pan_for: None,
                    land_at_end: false,
                    layout: None,
                });
            }
            Err(error) => {
                self.book_path = None;
                self.error = Some(error);
            }
        }
    }

    /// メニューの操作を受け取る。次の描画で処理する。
    #[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
    fn queue(&mut self, command: ViewCommand) {
        self.commands.push(command);
        self.ctx.request_repaint_of(self.viewport_id);
    }

    #[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
    fn menu_state(&self) -> MenuState {
        MenuState {
            settings: self.settings,
            loupe: self.book.as_ref().is_some_and(|b| b.loupe),
            has_book: self.book.is_some(),
        }
    }

    fn handle_input(&mut self, ui: &egui::Ui, rect: Rect) {
        let commands = std::mem::take(&mut self.commands);
        // ダイアログの入力中は、数字や Backspace / Esc をページ送りなどに使わない。
        if self.jump.is_some() {
            return;
        }
        let rtl = self.settings.rtl;
        let mut keys = ui.input(|i| Keys::read(i, rtl));
        for command in commands {
            keys.apply(command);
        }

        if keys.open_jump && self.book.is_some() {
            self.jump = Some(JumpDialog {
                focus_pending: true,
                ..JumpDialog::default()
            });
            return;
        }
        if keys.toggle_loupe
            && let Some(book) = &mut self.book
        {
            book.toggle_loupe();
        }
        if keys.toggle_fs {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!keys.fullscreen));
        } else if keys.exit_fs && keys.fullscreen {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        let now = ui.input(|i| i.time);
        if keys.toggle_rtl {
            self.settings.rtl = !self.settings.rtl;
            let mode = if self.settings.rtl {
                toast::Mode::RightToLeft
            } else {
                toast::Mode::LeftToRight
            };
            self.toast = Some(Toast::new(mode, now));
        }
        if keys.toggle_info {
            self.settings.show_info = !self.settings.show_info;
        }
        if keys.toggle_controls {
            self.settings.show_controls = !self.settings.show_controls;
        }
        #[cfg(target_os = "windows")]
        {
            if keys.toggle_menu {
                self.settings.show_menu = !self.settings.show_menu;
            }
            if keys.open_files {
                self.open_win_files_dialog();
            }
            if keys.open_folder {
                self.open_win_folder_dialog();
            }
            if keys.close_window {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
        }
        if keys.toggle_spread {
            self.settings.spread_mode = !self.settings.spread_mode;
            let mode = if self.settings.spread_mode {
                toast::Mode::Spread
            } else {
                toast::Mode::Single
            };
            self.toast = Some(Toast::new(mode, now));
            if let Some(book) = &mut self.book {
                book.spread_mode = self.settings.spread_mode;
                if book.spread_mode && book.source.len() > 1 && book.page + 1 == book.source.len() {
                    book.page -= 1;
                }
                book.planned = None;
                book.title_sent_for = None;
            }
        }

        // ---- ズーム
        let current = self.book.as_ref().map_or(1.0, Book::current_scale);
        let toggle = |zoom: Zoom, mode: Zoom| if zoom == mode { Zoom::Fit } else { mode };
        let new_zoom = if keys.zoom_fit {
            Some(Zoom::Fit)
        } else if keys.fit_width {
            Some(toggle(self.settings.zoom, Zoom::FitWidth))
        } else if keys.fit_height {
            Some(toggle(self.settings.zoom, Zoom::FitHeight))
        } else if keys.zoom_in {
            Some(Zoom::scaled_by(current, view::ZOOM_STEP))
        } else if keys.zoom_out {
            Some(Zoom::scaled_by(current, 1.0 / view::ZOOM_STEP))
        } else {
            None
        };
        if let Some(new) = new_zoom {
            match &mut self.book {
                Some(book) => book.set_zoom(&mut self.settings.zoom, new, None),
                None => self.settings.zoom = new,
            }
        }
        // + / - は倍率が右下の情報表示に出るので、トーストは幅・高さ・全体に合わせたときだけ。
        if keys.zoom_fit || keys.fit_width || keys.fit_height {
            let mode = match self.settings.zoom {
                Zoom::FitWidth => toast::Mode::FitWidth,
                Zoom::FitHeight => toast::Mode::FitHeight,
                Zoom::Fit | Zoom::Scale(_) => toast::Mode::FitPage,
            };
            self.toast = Some(Toast::new(mode, now));
        }

        let Some(book) = &mut self.book else {
            return;
        };
        let ppp = ui.ctx().pixels_per_point();
        let rtl = self.settings.rtl;
        // Space / ↓ / ↑ は、はみ出していればまずスクロールし、端まで来てからページを移る。
        if keys.scroll_forward && !book.scroll_page(true, rtl) {
            book.navigate(Nav::Next, rect, ppp, rtl);
        }
        if keys.scroll_backward && !book.scroll_page(false, rtl) {
            let before = book.page;
            book.navigate(Nav::Prev, rect, ppp, rtl);
            // 前のページは読み終わりの位置（下端）から見せる。
            book.land_at_end = book.page != before;
        }
        let navs = [
            keys.next.then_some(Nav::Next),
            keys.shift_next.then_some(Nav::ShiftNext),
            keys.prev.then_some(Nav::Prev),
            keys.shift_prev.then_some(Nav::ShiftPrev),
            keys.skip_next.then_some(Nav::SkipNext),
            keys.skip_prev.then_some(Nav::SkipPrev),
            keys.first.then_some(Nav::First),
            keys.last.then_some(Nav::Last),
        ];
        for nav in navs.into_iter().flatten() {
            book.navigate(nav, rect, ppp, rtl);
        }
    }

    /// 1 ウィンドウ分の描画。ルートは `App::ui` から、追加ウィンドウは deferred viewport から呼ばれる。
    fn ui(&mut self, ui: &mut egui::Ui) {
        // ---- ドラッグ&ドロップ: 振り分け（既に開いているウィンドウを前面に出すか、
        //      このウィンドウで開き直すか）はルートの logic で行う。
        if let Some(p) = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()))
            && self.drop_tx.send((self.viewport_id, p)).is_ok()
        {
            self.ctx.request_repaint_of(ViewportId::ROOT);
        }
        self.poll_open();

        #[cfg(target_os = "windows")]
        if self.settings.show_menu {
            let (rev, recent) = {
                let history = lock(&self.history);
                let rev = history.revision();
                if self.recent_cache.0 == Some(rev) {
                    (rev, None)
                } else {
                    (rev, Some(history.recent(win_menu::RECENT_BOOKS)))
                }
            };
            if let Some(books) = recent {
                self.recent_cache = (Some(rev), books);
            }
            let (fullscreen, maximized) = ui.input(|i| {
                (
                    i.viewport().fullscreen.unwrap_or(false),
                    i.viewport().maximized.unwrap_or(false),
                )
            });
            let state = self.menu_state();
            if let Some(action) = win_menu::show(
                ui,
                self.viewport_id,
                state,
                &self.recent_cache.1,
                fullscreen,
                maximized,
            ) {
                self.handle_win_menu_action(ui, action, fullscreen, maximized);
            }
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::BLACK))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                self.handle_input(ui, rect);

                let rtl = self.settings.rtl;
                let show_info = self.settings.show_info;
                let show_controls = self.settings.show_controls;
                let zoom = self.settings.zoom;
                let error = self.error.clone();
                match self.book.as_mut() {
                    None => draw_empty(ui, rect, error.as_deref(), self.open_rx.is_some()),
                    Some(book) => {
                        let clicks = book.update(ui, rect, rtl, zoom);
                        if clicks.secondary && self.jump.is_none() {
                            book.toggle_loupe();
                        }
                        if let Some((factor, anchor)) = clicks.zoom.filter(|_| self.jump.is_none())
                        {
                            let new = Zoom::scaled_by(book.current_scale(), factor);
                            book.set_zoom(&mut self.settings.zoom, new, Some(anchor));
                            ui.ctx().request_repaint();
                        }
                        let ppp = ui.ctx().pixels_per_point();
                        if let Some(pos) = clicks.primary.filter(|_| self.jump.is_none()) {
                            // 画面の左右半分クリックでページ送り（右綴じなら左クリックで次へ）
                            let left_half = pos.x < rect.center().x;
                            let nav = if left_half == rtl {
                                Nav::Next
                            } else {
                                Nav::Prev
                            };
                            book.navigate(nav, rect, ppp, rtl);
                        }
                        let spread_pair = book.spread_pair(rect, ppp);
                        if show_info {
                            draw_info(ui, rect, book, rtl, spread_pair.is_some(), zoom);
                        }
                        if show_controls
                            && let Some(nav) = controls::show(
                                ui,
                                self.viewport_id,
                                rect,
                                &mut self.controls_at,
                                book,
                                rtl,
                                spread_pair,
                            )
                        {
                            book.navigate(nav, rect, ppp, rtl);
                            ui.ctx().request_repaint();
                        }
                    }
                }
                toast::show(ui, rect, &mut self.toast);
            });

        self.show_jump_dialog(ui);
        self.remember();

        // 前面のウィンドウの状態が変わったら、メニューのチェックを合わせるためにルートの logic を起こす。
        let state = ui
            .input(|i| i.viewport().focused == Some(true))
            .then(|| self.menu_state());
        if state.is_some() && state != self.menu_state_sent && self.viewport_id != ViewportId::ROOT
        {
            request_root_pass(&self.ctx);
        }
        self.menu_state_sent = state;
    }

    /// 表示中の本のページと設定が変わっていれば `history` に記録する（保存は `App::save` で）。
    fn remember(&mut self) {
        let (Some(book), Some(path), None) = (&self.book, &self.book_path, &self.open_rx) else {
            return;
        };
        let state = (path.clone(), book.page, self.settings);
        if self.recorded.as_ref() == Some(&state) {
            return;
        }
        let name = book.source.page_name(book.page).to_owned();
        lock(&self.history).record(path, book.page, name, self.settings);
        self.recorded = Some(state);
    }

    #[cfg(target_os = "windows")]
    fn handle_win_menu_action(
        &mut self,
        ui: &egui::Ui,
        action: win_menu::WinMenuAction,
        fullscreen: bool,
        maximized: bool,
    ) {
        match action {
            win_menu::WinMenuAction::OpenFiles => self.open_win_files_dialog(),
            win_menu::WinMenuAction::OpenFolder => self.open_win_folder_dialog(),
            win_menu::WinMenuAction::OpenRecent(path) => self.request_win_open(path),
            win_menu::WinMenuAction::CloseWindow => {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
            win_menu::WinMenuAction::ExitApp => {
                if let Some(tx) = &self.win_app_tx {
                    let _ = tx.send(WinAppEvent::Exit);
                    request_root_pass(&self.ctx);
                } else {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
            }
            win_menu::WinMenuAction::ToggleMenu => {
                self.settings.show_menu = !self.settings.show_menu;
            }
            win_menu::WinMenuAction::ToggleFullscreen => {
                ui.ctx()
                    .send_viewport_cmd(ViewportCommand::Fullscreen(!fullscreen));
            }
            win_menu::WinMenuAction::Minimize => {
                ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            win_menu::WinMenuAction::ToggleMaximize => {
                ui.ctx()
                    .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
            }
            win_menu::WinMenuAction::View(command) => {
                log::debug!("menu: {command:?}");
                self.queue(command);
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn request_win_open(&mut self, path: PathBuf) {
        if let Some(tx) = &self.win_app_tx {
            if tx.send(WinAppEvent::Open(path)).is_ok() {
                request_root_pass(&self.ctx);
            }
        } else {
            self.open(path);
        }
    }

    #[cfg(target_os = "windows")]
    fn open_win_files_dialog(&self) {
        let Some(tx) = self.win_app_tx.clone() else {
            return;
        };
        let ctx = self.ctx.clone();
        let exts: Vec<&'static str> = source::openable_extensions().collect();
        let _ = thread::Builder::new()
            .name("open-files-dialog".to_owned())
            .spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title("Open")
                    .add_filter("Images and archives", &exts)
                    .pick_files();
                let mut sent = false;
                for path in picked.into_iter().flatten() {
                    if tx.send(WinAppEvent::Open(path)).is_ok() {
                        sent = true;
                    }
                }
                if sent {
                    request_root_pass(&ctx);
                }
            });
    }

    #[cfg(target_os = "windows")]
    fn open_win_folder_dialog(&self) {
        let Some(tx) = self.win_app_tx.clone() else {
            return;
        };
        let ctx = self.ctx.clone();
        let _ = thread::Builder::new()
            .name("open-folder-dialog".to_owned())
            .spawn(move || {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Open Folder")
                    .pick_folder()
                    && tx.send(WinAppEvent::Open(path)).is_ok()
                {
                    request_root_pass(&ctx);
                }
            });
    }

    /// 「ページへ移動」ダイアログ。Enter / Go で移動（空欄なら何もせず閉じる）、
    /// Esc / Cancel / 外側クリックで閉じる。
    fn show_jump_dialog(&mut self, ui: &egui::Ui) {
        let (Some(dialog), Some(book)) = (&mut self.jump, &mut self.book) else {
            self.jump = None;
            return;
        };
        let total = book.source.len();
        let current = book.page + 1;

        let modal = egui::Modal::new(egui::Id::unique(("jump-to-page", self.viewport_id))).show(
            ui.ctx(),
            |ui| {
                ui.set_width(168.0);
                ui.heading("Go to page");
                ui.add_space(6.0);

                let mut submit = false;
                ui.horizontal(|ui| {
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut dialog.text)
                            .hint_text(current.to_string())
                            .char_limit(total.to_string().len())
                            .desired_width(72.0)
                            .align(egui::Align2::RIGHT_CENTER),
                    );
                    if dialog.focus_pending {
                        edit.request_focus();
                        dialog.focus_pending = false;
                    }
                    // 開いたときの J キーの文字などが入らないよう、数字以外は捨てる。
                    dialog.text.retain(|c| c.is_ascii_digit());
                    ui.label(format!("/ {total}"));
                    submit = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                });
                ui.add_space(6.0);
                let mut cancel = false;
                ui.horizontal(|ui| {
                    submit |= ui.button("Go").clicked();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        cancel = ui.button("Cancel").clicked();
                    });
                });
                (submit, cancel)
            },
        );

        let (submit, cancel) = modal.inner;
        if submit && let Some(page) = parse_page_number(&dialog.text, total) {
            book.page = page;
        }
        if submit || cancel || modal.should_close() {
            self.jump = None;
        }
    }
}

/// 追加ウィンドウの deferred viewport コールバックの中身。
fn child_window_ui(ui: &mut egui::Ui, viewer: &Mutex<Viewer>, closed: &AtomicBool) {
    if closed.load(Ordering::Relaxed) {
        return; // ルートの次の ui パスで取り除かれる
    }
    if ui.input(|i| i.viewport().close_requested()) {
        // ルート以外の viewport は自動では閉じないので、ルートの次のパスで show をやめて閉じる。
        closed.store(true, Ordering::Relaxed);
        request_root_pass(ui.ctx());
        return;
    }
    viewer.lock().unwrap_or_else(PoisonError::into_inner).ui(ui);
}

impl eframe::App for ViewerApp {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, history::STORAGE_KEY, &*lock(&self.history));
    }

    /// egui のメモリ（パネルの位置など）は保存しない。記憶するのは `history` だけ。
    fn persist_egui_memory(&self) -> bool {
        false
    }

    /// `ui` の直前に毎回呼ばれ、ルートが他のウィンドウに隠れていたり非表示にしていて `ui` が
    /// 呼ばれないときも `request_repaint` で呼ばれる。Finder / Dock から開いたファイルを
    /// 取りこぼさないよう、その振り分けはここで行う（描画はしない）。
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // ---- ルートを閉じる操作: ほかのウィンドウが残っていれば、終了せずに空にして隠す
        if ctx.input(|i| i.viewport().close_requested()) && !self.windows.is_empty() {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::CancelClose);
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(false));
            self.root.reset();
            self.root_hidden = true;
        }

        // ---- 閉じられた追加ウィンドウを取り除く（Viewer とテクスチャは viewport と一緒に解放される）
        let before = self.windows.len();
        self.windows.retain(|w| !w.closed.load(Ordering::Relaxed));
        if self.windows.len() != before {
            request_root_pass(ctx);
        }
        // 隠れたルートしか残っていなければ終了する。
        if self.root_hidden && self.windows.is_empty() {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
        }

        while let Some(path) = self.dock_open_files.try_recv() {
            self.route_open(ctx, path, OpenOrigin::Dock);
        }
        while let Ok((id, path)) = self.drop_rx.try_recv() {
            self.route_open(ctx, path, OpenOrigin::Drop(id));
        }
        self.root.poll_open();
        #[cfg(target_os = "macos")]
        self.handle_menu(ctx);
        #[cfg(target_os = "windows")]
        self.handle_win_app_events(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // 追加ウィンドウは、ルートの ui パスで毎回 show し続けている間だけ存在する。
        for window in &self.windows {
            let viewer = Arc::clone(&window.viewer);
            let closed = Arc::clone(&window.closed);
            ui.ctx().show_viewport_deferred(
                window.id,
                window.builder.clone(),
                move |ui, _class| {
                    child_window_ui(ui, &viewer, &closed);
                },
            );
        }

        self.root.ui(ui);
    }
}

impl Book {
    /// 結果の取り込み → サイズ追従 → 先読み計画 → 描画。クリック位置を返す。
    fn update(&mut self, ui: &mut egui::Ui, rect: Rect, rtl: bool, zoom: Zoom) -> PageClicks {
        let (now, max_texture_side) = ui.input(|i| (i.time, i.max_texture_side));
        let ppp = ui.ctx().pixels_per_point();

        // ---- 1. ワーカーの結果を取り込む（GPU へのアップロードは egui がフレーム末に行う）
        while let Some(mut done) = self.loader.try_recv() {
            // 端のプロファイルは元画像だけで決まるので、古いサイズ向けの結果からも取っておく。
            if let Ok(img) = &mut done.result
                && let Some(edges) = img.edges.take()
            {
                self.edges.entry(done.job.page).or_insert(edges);
            }
            if done.job.generation != self.generation {
                continue; // 古いサイズ向けの結果は捨てる
            }
            match done.result {
                Ok(img) if done.job.loupe => {
                    let color = egui::ColorImage::from_rgba_unmultiplied(img.size, &img.rgba);
                    let tex = ui.ctx().load_texture(
                        format!("loupe-{}", done.job.page),
                        color,
                        TextureOptions::LINEAR,
                    );
                    self.loupe_textures.insert(
                        done.job.page,
                        PageTex {
                            tex,
                            target: done.job.target,
                            source_size: img.source_size,
                        },
                    );
                }
                // 高解像度版だけの失敗は、通常の表示には影響させない。
                Err(e) if done.job.loupe => {
                    log::warn!("page {} (loupe) failed: {e}", done.job.page);
                }
                Ok(img) => {
                    let color = egui::ColorImage::from_rgba_unmultiplied(img.size, &img.rgba);
                    let tex = ui.ctx().load_texture(
                        format!("page-{}", done.job.page),
                        color,
                        TextureOptions::LINEAR,
                    );
                    self.errors.remove(&done.job.page);
                    // あふれたときは、先読みの範囲外のページから追い出す。先読みの計画はページが
                    // 変わったときにしか出し直さないので、範囲内のページを追い出すと、次に移動するまで
                    // 読み直されず、めくった瞬間に表示できなくなる。
                    let current = self.page;
                    self.textures.insert_keeping(
                        done.job.page,
                        PageTex {
                            tex,
                            target: done.job.target,
                            source_size: img.source_size,
                        },
                        |&page| in_prefetch_window(current, page),
                    );
                }
                Err(e) => {
                    log::warn!("page {} failed: {e}", done.job.page);
                    self.errors.insert(done.job.page, e);
                }
            }
        }

        // ---- 2. 表示領域の物理ピクセルサイズとズームに追従（デバウンス付き）
        //      ズームを変えている間は今のテクスチャを拡縮して見せ、止まってから作り直す。
        let view_px = [
            (rect.width() * ppp).round().max(1.0) as u32,
            (rect.height() * ppp).round().max(1.0) as u32,
        ];
        let want = zoom.decode_box(view_px, u32::try_from(max_texture_side).unwrap_or(u32::MAX));
        if self.target == [0, 0] {
            self.target = want; // 初回は即決定
        } else if want != self.target {
            match self.pending_target {
                Some((t, since)) if t == want && now - since >= RESIZE_DEBOUNCE => {
                    self.target = want;
                    self.generation += 1;
                    self.pending_target = None;
                }
                Some((t, _)) if t == want => {}
                _ => self.pending_target = Some((want, now)),
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(RESIZE_DEBOUNCE));
        } else {
            self.pending_target = None;
        }

        // ---- 3. 先読み計画（ページか世代が変わったときだけ出し直す）
        let plan_key = (self.page, self.generation, self.spread_mode, self.loupe);
        if self.planned != Some(plan_key) {
            self.planned = Some(plan_key);
            let n = self.source.len() as isize;
            let mut jobs: Vec<Job> = PREFETCH
                .iter()
                .map(|d| self.page as isize + d)
                .filter(|p| (0..n).contains(p))
                .map(|p| p as usize)
                .filter(|p| {
                    !self.errors.contains_key(p)
                        && self
                            .textures
                            .peek(p)
                            .is_none_or(|t| t.target != self.target)
                })
                .map(|page| Job {
                    page,
                    target: self.target,
                    generation: self.generation,
                    loupe: false,
                })
                .collect();
            if self.loupe {
                // 表示中のページの高解像度版を、表示中のページの通常版の直後に割り込ませる。
                let loupe_target = self.loupe_target(max_texture_side);
                let visible: Vec<usize> = [self.page, self.page + 1]
                    .into_iter()
                    .take(if self.spread_mode { 2 } else { 1 })
                    .filter(|&p| p < self.source.len())
                    .collect();
                let at = jobs
                    .iter()
                    .take_while(|j| visible.contains(&j.page))
                    .count();
                let loupe_jobs = visible
                    .iter()
                    .filter(|p| {
                        !self.errors.contains_key(p)
                            && self
                                .loupe_textures
                                .peek(p)
                                .is_none_or(|t| t.target != loupe_target)
                    })
                    .map(|&page| Job {
                        page,
                        target: loupe_target,
                        generation: self.generation,
                        loupe: true,
                    })
                    .collect::<Vec<_>>();
                jobs.splice(at..at, loupe_jobs);
            }
            self.loader.replace_queue(jobs);
        }

        // ---- 4. ウィンドウタイトル
        let spread_pair = self.spread_pair(rect, ppp);
        let title_key = (
            self.page,
            spread_pair.map(|(_, second)| second),
            self.spread_mode,
            rtl,
        );
        if self.title_sent_for != Some(title_key) {
            self.title_sent_for = Some(title_key);
            let page_range = spread_pair
                .map(|(_, second)| format!("{}-{}", self.page + 1, second + 1))
                .unwrap_or_else(|| (self.page + 1).to_string());
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title(format!(
                    "{} — {}/{}{}",
                    self.source.title(),
                    page_range,
                    self.source.len(),
                    if self.spread_mode { " [Spread]" } else { "" }
                )));
        }

        // ---- 5. 描画（古いサイズのテクスチャでも、新しいものが来るまではそれを拡縮して出す）
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        let fit = self.place_pages(rect, ppp, rtl, spread_pair);
        let placed = self.apply_view(ui, &response, fit, rect, ppp, rtl, zoom);
        for &(page, dest) in &placed {
            if let Some(pt) = self.textures.get(&page) {
                ui.painter().image(
                    pt.tex.id(),
                    dest,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
        if placed.is_empty() {
            if let Some(err) = self.errors.get(&self.page) {
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("Failed to load page {}\n{err}", self.page + 1),
                    egui::FontId::proportional(16.0),
                    Color32::LIGHT_RED,
                );
            } else {
                ui.put(
                    Rect::from_center_size(rect.center(), Vec2::splat(32.0)),
                    egui::Spinner::new(),
                );
            }
        }

        // ---- 6. ルーペ（カーソル位置を中心に拡大した円）
        if self.loupe
            && let Some(center) = response.hover_pos()
        {
            let pages: Vec<(egui::TextureId, Rect)> = placed
                .iter()
                .filter_map(|&(page, dest)| {
                    let tex = self
                        .loupe_textures
                        .peek(&page)
                        .or_else(|| self.textures.peek(&page))?;
                    Some((tex.tex.id(), dest))
                })
                .collect();
            if !pages.is_empty() {
                // ルーペの中心が見えるよう、カーソルは消す。
                ui.ctx().set_cursor_icon(egui::CursorIcon::None);
                draw_loupe(ui, rect, center, &pages);
            }
        }

        // ピンチ / ⌘ + ホイール（egui がまとめて zoom_delta にする）。倍率の変更は呼び出し側が行う。
        let zoom_delta = ui.input(|i| i.zoom_delta());
        let zoom_gesture = response
            .hover_pos()
            .filter(|_| (zoom_delta - 1.0).abs() > 1e-4)
            .map(|pos| (zoom_delta, pos));

        PageClicks {
            primary: response
                .clicked()
                .then(|| response.interact_pointer_pos())
                .flatten(),
            secondary: response.secondary_clicked(),
            zoom: zoom_gesture,
        }
    }

    /// Fit で配置したページに、ズームの倍率とスクロール位置を反映する。
    /// マウスのドラッグとホイール（トラックパッドの 2 本指）でのスクロールもここで受ける。
    #[allow(clippy::too_many_arguments)]
    fn apply_view(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        fit: Vec<(usize, Rect)>,
        rect: Rect,
        ppp: f32,
        rtl: bool,
        zoom: Zoom,
    ) -> Vec<(usize, Rect)> {
        let Some(content_fit) = fit.iter().map(|&(_, r)| r).reduce(|a, b| a.union(b)) else {
            return fit; // テクスチャがまだ無い
        };
        let scale = zoom.scale(rect.size(), content_fit.size());
        let content = content_fit.size() * scale;
        let view_size = rect.size();

        if self.pan_for != Some(self.page) {
            self.pan = view::start_pan(content, view_size, rtl, self.land_at_end);
            self.pan_for = Some(self.page);
            self.land_at_end = false;
        }
        let overflows = view::overflows(content, view_size);
        if overflows {
            if response.dragged() {
                self.pan += response.drag_delta();
            }
            if response.hovered() {
                self.pan += ui.input(|i| i.smooth_scroll_delta);
            }
            if !self.loupe && (response.hovered() || response.dragged()) {
                ui.ctx().set_cursor_icon(if response.dragged() {
                    egui::CursorIcon::Grabbing
                } else {
                    egui::CursorIcon::Grab
                });
            }
        }
        self.pan = view::clamp_pan(self.pan, content, view_size);

        let center = rect.center() + self.pan;
        let placed: Vec<(usize, Rect)> = fit
            .into_iter()
            .map(|(page, r)| {
                let at = center + (r.center() - content_fit.center()) * scale;
                (page, Rect::from_center_size(at, r.size() * scale))
            })
            .collect();
        // 元画像に対する表示倍率（情報表示用）。見開きなら最初のページで代表させる。
        let actual = placed
            .iter()
            .find(|&&(page, _)| page == self.page)
            .and_then(|&(page, dest)| {
                let source = self.textures.peek(&page)?.source_size;
                (source[0] > 0).then(|| dest.width() * ppp / source[0] as f32)
            });
        self.layout = Some(Layout {
            scale,
            content,
            view: rect,
            actual,
        });
        placed
    }

    /// ズームを変える。`anchor`（画面上の位置）の下にある絵が動かないようにパンを合わせる。
    /// Fit / 幅合わせ / 高さ合わせへの切り替えは、読み始めの位置に戻す。
    fn set_zoom(&mut self, zoom: &mut Zoom, new: Zoom, anchor: Option<Pos2>) {
        if *zoom == new {
            return;
        }
        match (new, self.layout) {
            (Zoom::Scale(s), Some(layout)) if layout.scale > 0.0 => {
                let anchor = anchor.unwrap_or(layout.view.center()) - layout.view.center();
                self.pan = view::zoom_pan(self.pan, anchor, s / layout.scale);
            }
            (Zoom::Scale(_), None) => {}
            _ => self.pan_for = None,
        }
        *zoom = new;
    }

    /// 今の倍率（Fit に対する）。まだ描いていなければ 1。
    fn current_scale(&self) -> f32 {
        self.layout.map_or(1.0, |l| l.scale)
    }

    /// Space / ↓ のスクロール。スクロールできれば true（できなければ呼び出し側が次のページへ）。
    fn scroll_page(&mut self, forward: bool, rtl: bool) -> bool {
        let Some(layout) = self.layout else {
            return false;
        };
        let view_size = layout.view.size();
        let next = if forward {
            view::scroll_forward(self.pan, layout.content, view_size, rtl)
        } else {
            view::scroll_backward(self.pan, layout.content, view_size, rtl)
        };
        match next {
            Some(pan) => {
                self.pan = pan;
                true
            }
            None => false,
        }
    }

    /// 表示するページと、その表示先の矩形（論理 pt）。テクスチャが届いていないページは含めない。
    fn place_pages(
        &self,
        rect: Rect,
        ppp: f32,
        rtl: bool,
        spread_pair: Option<(usize, usize)>,
    ) -> Vec<(usize, Rect)> {
        let size_of = |page: usize| {
            self.textures
                .peek(&page)
                .map(|pt| fit_rect(rect, pt.tex.size_vec2() / ppp).size()) // 物理px → 論理pt
        };
        match spread_pair {
            Some((first_page, second_page)) => {
                let (left_page, right_page) = if rtl {
                    (second_page, first_page)
                } else {
                    (first_page, second_page)
                };
                let (Some(left_size), Some(right_size)) = (size_of(left_page), size_of(right_page))
                else {
                    return Vec::new();
                };
                let left_x = rect.center().x - (left_size.x + right_size.x) / 2.0;
                let left = Rect::from_center_size(
                    Pos2::new(left_x + left_size.x / 2.0, rect.center().y),
                    left_size,
                );
                let right = Rect::from_center_size(
                    Pos2::new(left.max.x + right_size.x / 2.0, rect.center().y),
                    right_size,
                );
                vec![(left_page, left), (right_page, right)]
            }
            None => size_of(self.page)
                .map(|size| vec![(self.page, Rect::from_center_size(rect.center(), size))])
                .unwrap_or_default(),
        }
    }

    /// ルーペ用テクスチャの縮小先サイズ。GPU のテクスチャの上限を超えないようにする。
    fn loupe_target(&self, max_texture_side: usize) -> [u32; 2] {
        let max = u32::try_from(max_texture_side).unwrap_or(u32::MAX);
        self.target
            .map(|side| ((side as f32 * LOUPE_ZOOM).round() as u32).clamp(1, max))
    }

    fn toggle_loupe(&mut self) {
        self.loupe = !self.loupe;
        if !self.loupe {
            self.loupe_textures.clear(); // 高解像度版は大きいので、使わないときは持たない
        }
        self.planned = None;
    }

    fn spread_pair(&self, rect: Rect, ppp: f32) -> Option<(usize, usize)> {
        if !self.spread_mode || self.page + 1 >= self.source.len() {
            return None;
        }
        let first = self.textures.peek(&self.page)?;
        let second = self.textures.peek(&(self.page + 1))?;
        let first_size = first.tex.size_vec2() / ppp;
        let second_size = second.tex.size_vec2() / ppp;
        spread_fits(rect, first_size, second_size).then_some((self.page, self.page + 1))
    }

    /// ページを移動する。範囲外へは動かない（最後のページで「次へ」を押しても何もしない）。
    fn navigate(&mut self, nav: Nav, rect: Rect, ppp: f32, rtl: bool) {
        let n = self.source.len();
        match nav {
            Nav::Next | Nav::ShiftNext => {
                let step = self.nav_step(true, nav == Nav::ShiftNext, rect, ppp, rtl);
                if self.page + step < n {
                    self.page += step;
                }
            }
            Nav::Prev | Nav::ShiftPrev => {
                if self.page > 0 {
                    let step = self.nav_step(false, nav == Nav::ShiftPrev, rect, ppp, rtl);
                    self.page = self.page.saturating_sub(step);
                }
            }
            Nav::SkipNext => {
                let last = self.last_page(rect, ppp);
                if self.page < last {
                    self.page = (self.page + SKIP_PAGES).min(last);
                }
            }
            Nav::SkipPrev => self.page = self.page.saturating_sub(SKIP_PAGES),
            Nav::First => self.page = 0,
            Nav::Last => self.page = self.last_page(rect, ppp),
            Nav::To(page) => self.page = page.min(n.saturating_sub(1)),
        }
    }

    /// 最後まで進んだときの `page`。見開きで 2 ページ並んでいれば、最後の 2 ページの 1 ページ目。
    fn last_page(&self, rect: Rect, ppp: f32) -> usize {
        let n = self.source.len();
        if n > 1 && self.spread_pair(rect, ppp).is_some() {
            n - 2
        } else {
            n.saturating_sub(1)
        }
    }

    /// ページ送りの量。見開きで表示中なら通常は 2 ページだが、送った先で見開きの絵が
    /// 2 回に分かれてしまう場合は 1 ページだけ送って組み合わせをずらす（[`realign_spread`]）。
    fn nav_step(&self, forward: bool, shifted: bool, rect: Rect, ppp: f32, rtl: bool) -> usize {
        let spread_visible = self.spread_pair(rect, ppp).is_some();
        let realign = spread_visible
            && !shifted
            && realign_spread(self.page, forward, |first, second| {
                self.is_joined(first, second, rtl)
            });
        if realign {
            log::debug!(
                "realigning the spread at page {} ({})",
                self.page + 1,
                if forward { "forward" } else { "backward" }
            );
        }
        page_step(spread_visible, shifted || realign)
    }

    /// `first` と次のページ `second` が見開きの絵の左右か。端のプロファイルが無いページ
    /// （まだデコードしていない、存在しない、読み込みに失敗した）は「つながっていない」とする。
    fn is_joined(&self, first: usize, second: usize, rtl: bool) -> bool {
        let (Some(a), Some(b)) = (self.edges.get(&first), self.edges.get(&second)) else {
            return false;
        };
        log::debug!("checking pages {}-{} for a spread", first + 1, second + 1);
        spread::is_joined(a, b, rtl)
    }
}

/// `page` が、`current` を表示しているときの先読みの範囲（[`PREFETCH`]）に入っているか。
fn in_prefetch_window(current: usize, page: usize) -> bool {
    PREFETCH
        .iter()
        .any(|&d| current.checked_add_signed(d) == Some(page))
}

/// 見開き表示で (page, page + 1) を表示中に、2 ページではなく 1 ページだけ送るべきか。
///
/// 表示中の 2 ページが見開きならそのまま。そうでなく、送る方向の境目をまたぐ 2 ページ
/// （進むなら page + 1 と page + 2、戻るなら page - 1 と page）が見開きならずらす。
fn realign_spread(page: usize, forward: bool, joined: impl Fn(usize, usize) -> bool) -> bool {
    if joined(page, page + 1) {
        return false;
    }
    if forward {
        joined(page + 1, page + 2)
    } else {
        page > 0 && joined(page - 1, page)
    }
}

/// ルーペを描く。`pages` は (テクスチャ, 通常表示での表示先の矩形)。
///
/// ルーペ内の点 p には、通常表示での点 `center + (p - center) / LOUPE_ZOOM` を映す。
/// egui は円で切り抜けないので、円を多角形にし、各ページの範囲で切り取ってメッシュで描く。
fn draw_loupe(ui: &egui::Ui, area: Rect, center: Pos2, pages: &[(egui::TextureId, Rect)]) {
    const SEGMENTS: usize = 96;
    let radius = (area.width().min(area.height()) * 0.2).clamp(80.0, 220.0);
    // 情報表示より上、ダイアログより下に描く。
    let painter = ui
        .ctx()
        .layer_painter(egui::LayerId::new(
            egui::Order::Middle,
            ui.scope_id().with("loupe"),
        ))
        .with_clip_rect(area);

    painter.circle_filled(
        center + Vec2::new(0.0, 4.0),
        radius + 3.0,
        Color32::from_black_alpha(90),
    );
    painter.circle_filled(center, radius, Color32::BLACK);

    let circle: Vec<Pos2> = (0..SEGMENTS)
        .map(|i| {
            let angle = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
            center + radius * Vec2::angled(angle)
        })
        .collect();
    for &(texture, dest) in pages {
        // このページが拡大後に占める範囲で、円を切り取る。
        let magnified = Rect::from_min_max(
            center + (dest.min - center) * LOUPE_ZOOM,
            center + (dest.max - center) * LOUPE_ZOOM,
        );
        let polygon = clip_polygon_to_rect(&circle, magnified);
        if polygon.len() < 3 {
            continue;
        }
        let mut mesh = egui::Mesh::with_texture(texture);
        for &pos in &polygon {
            let source = center + (pos - center) / LOUPE_ZOOM;
            let uv = Pos2::new(
                (source.x - dest.min.x) / dest.width(),
                (source.y - dest.min.y) / dest.height(),
            );
            mesh.vertices.push(egui::epaint::Vertex {
                pos,
                uv,
                color: Color32::WHITE,
            });
        }
        // 円と矩形の共通部分は凸多角形なので、扇形に三角形分割できる。
        for i in 1..polygon.len() as u32 - 1 {
            mesh.add_triangle(0, i, i + 1);
        }
        painter.add(egui::Shape::mesh(mesh));
    }

    painter.circle_stroke(
        center,
        radius,
        egui::Stroke::new(3.0, Color32::from_gray(25)),
    );
    painter.circle_stroke(
        center,
        radius - 2.0,
        egui::Stroke::new(1.5, Color32::from_white_alpha(170)),
    );
}

/// 凸多角形を矩形で切り取る（Sutherland–Hodgman）。結果も凸多角形。重ならなければ空。
fn clip_polygon_to_rect(polygon: &[Pos2], rect: Rect) -> Vec<Pos2> {
    // (座標軸, 境界値, 境界値以上を残すか)
    let edges = [
        (0, rect.min.x, true),
        (0, rect.max.x, false),
        (1, rect.min.y, true),
        (1, rect.max.y, false),
    ];
    let coord = |p: Pos2, axis: usize| if axis == 0 { p.x } else { p.y };
    let mut out = polygon.to_vec();
    for (axis, bound, keep_greater) in edges {
        let input = std::mem::take(&mut out);
        let inside = |p: Pos2| {
            if keep_greater {
                coord(p, axis) >= bound
            } else {
                coord(p, axis) <= bound
            }
        };
        for (i, &current) in input.iter().enumerate() {
            let previous = input[(i + input.len() - 1) % input.len()];
            if inside(current) != inside(previous) {
                let t = (bound - coord(previous, axis))
                    / (coord(current, axis) - coord(previous, axis));
                out.push(previous + (current - previous) * t);
            }
            if inside(current) {
                out.push(current);
            }
        }
    }
    out
}

/// `size` のアスペクト比を保って `area` に収め、中央寄せした矩形。
fn fit_rect(area: Rect, size: Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return area;
    }
    let scale = (area.width() / size.x).min(area.height() / size.y);
    Rect::from_center_size(area.center(), size * scale)
}

fn spread_fits(area: Rect, first: Vec2, second: Vec2) -> bool {
    fit_rect(area, first).width() + fit_rect(area, second).width() <= area.width() + 0.5
}

fn page_step(spread_visible: bool, shifted: bool) -> usize {
    if spread_visible && !shifted { 2 } else { 1 }
}

fn draw_empty(ui: &mut egui::Ui, rect: Rect, error: Option<&str>, loading: bool) {
    if loading {
        ui.put(
            Rect::from_center_size(rect.center(), Vec2::splat(32.0)),
            egui::Spinner::new(),
        );
        return;
    }
    let mut text = "Drop a folder, image, or .zip / .cbz / .rar / .cbr here".to_owned();
    if let Some(e) = error {
        text.push_str("\n\n");
        text.push_str(e);
    }
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(18.0),
        Color32::GRAY,
    );
}

fn draw_info(ui: &mut egui::Ui, rect: Rect, book: &Book, rtl: bool, spread: bool, zoom: Zoom) {
    let name = if spread {
        let (left_page, right_page) = if rtl {
            (book.page + 1, book.page)
        } else {
            (book.page, book.page + 1)
        };
        format!(
            "{} | {}",
            book.source.page_name(left_page),
            book.source.page_name(right_page)
        )
    } else {
        book.source.page_name(book.page).to_owned()
    };
    let page_range = if spread {
        format!("{}-{}", book.page + 1, book.page + 2)
    } else {
        (book.page + 1).to_string()
    };
    // ズーム: モードと、元画像に対する表示倍率（例: "WIDTH 87%"）
    let zoom_text = match book.layout.and_then(|l| l.actual) {
        Some(actual) => format!("{} {:.0}%", zoom.label(), actual * 100.0),
        None => zoom.label().to_owned(),
    };
    let text = format!(
        "{}  {}/{}  [{}] [{}] [{}]",
        name,
        page_range,
        book.source.len(),
        if rtl { "RTL" } else { "LTR" },
        if spread { "SPREAD" } else { "SINGLE" },
        zoom_text
    );
    let font = egui::FontId::proportional(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text, font, Color32::from_gray(220));
    let pos = rect.right_bottom() - galley.size() - Vec2::splat(10.0);
    let bg = Rect::from_min_size(pos, galley.size()).expand(5.0);
    ui.painter()
        .rect_filled(bg, 4.0, Color32::from_black_alpha(160));
    ui.painter().galley(pos, galley, Color32::from_gray(220));
}

mod controls;
mod history;
#[cfg(target_os = "macos")]
mod menu;
mod toast;
mod view;
#[cfg(target_os = "windows")]
mod win_menu;

#[cfg(test)]
mod ui_tests;

#[cfg(test)]
mod tests {
    use super::{
        Pos2, Rect, Vec2, clip_polygon_to_rect, in_prefetch_window, page_step, parse_page_number,
        realign_spread, spread_fits,
    };

    fn square(center: Pos2, half: f32) -> Vec<Pos2> {
        vec![
            center + Vec2::new(-half, -half),
            center + Vec2::new(half, -half),
            center + Vec2::new(half, half),
            center + Vec2::new(-half, half),
        ]
    }

    #[test]
    fn clipping_keeps_inside_cuts_partial_and_drops_outside() {
        let area = Rect::from_min_max(Pos2::ZERO, Pos2::new(100.0, 100.0));

        let inside = square(Pos2::new(50.0, 50.0), 10.0);
        assert_eq!(clip_polygon_to_rect(&inside, area), inside);

        let partial = clip_polygon_to_rect(&square(Pos2::new(100.0, 50.0), 10.0), area);
        assert!(partial.len() >= 3);
        assert!(partial.iter().all(|p| area.expand(1e-3).contains(*p)));
        assert!(partial.iter().any(|p| (p.x - 100.0).abs() < 1e-3));

        assert!(clip_polygon_to_rect(&square(Pos2::new(300.0, 50.0), 10.0), area).is_empty());
    }

    #[test]
    fn page_number_is_clamped_into_the_book() {
        assert_eq!(parse_page_number("1", 120), Some(0));
        assert_eq!(parse_page_number(" 120 ", 120), Some(119));
        assert_eq!(parse_page_number("0", 120), Some(0));
        assert_eq!(parse_page_number("121", 120), Some(119));
        assert_eq!(parse_page_number("99999999999999999999999", 120), Some(119));
        assert_eq!(parse_page_number("", 120), None);
        assert_eq!(parse_page_number("-3", 120), None);
        assert_eq!(parse_page_number("5", 0), None);
    }

    #[test]
    fn spread_requires_two_single_page_sizes_to_fit_without_shrinking() {
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 900.0));

        assert!(spread_fits(
            area,
            Vec2::new(600.0, 900.0),
            Vec2::new(600.0, 900.0)
        ));
        assert!(!spread_fits(
            area,
            Vec2::new(601.0, 900.0),
            Vec2::new(601.0, 900.0)
        ));
    }

    #[test]
    fn spread_navigation_moves_two_pages_unless_shifted() {
        assert_eq!(page_step(true, false), 2);
        assert_eq!(page_step(true, true), 1);
        assert_eq!(page_step(false, false), 1);
    }

    #[test]
    fn prefetch_window_follows_the_prefetch_order() {
        // PREFETCH = [0, 1, 2, -1, 3]
        assert!((4..=8).all(|p| in_prefetch_window(5, p)));
        assert!(!in_prefetch_window(5, 3));
        assert!(!in_prefetch_window(5, 9));
        // 先頭では前のページは無い（負にならない）
        assert!(in_prefetch_window(0, 0) && in_prefetch_window(0, 3));
        assert!(!in_prefetch_window(0, usize::MAX));
    }

    #[test]
    fn spread_is_realigned_only_when_the_next_pair_is_a_spread() {
        // 見開きは (3, 4) だけ。
        let joined = |a: usize, b: usize| (a, b) == (3, 4);
        // (2, 3) を表示中: 進むと見開きが割れるので 1 ページだけ進む。戻るのは通常どおり。
        assert!(realign_spread(2, true, joined));
        assert!(!realign_spread(2, false, joined));
        // (4, 5) を表示中: 戻ると見開きが割れるので 1 ページだけ戻る。
        assert!(realign_spread(4, false, joined));
        assert!(!realign_spread(4, true, joined));
        // (3, 4) を表示中: 見開きを表示しているので、どちらにもずらさない。
        assert!(!realign_spread(3, true, joined));
        assert!(!realign_spread(3, false, joined));
        // 表示中のペアも見開きと判定された場合は、表示中のものを優先する。
        let both = |a: usize, b: usize| a + 1 == b && a >= 3;
        assert!(!realign_spread(3, true, both));
        // 先頭ページでは戻る方向を判定しない。
        assert!(!realign_spread(0, false, |_, _| true));
    }
}
