//! macOS のメニューバー（muda）。
//!
//! メニューの操作は [`MenuAction`] にして UI スレッドの `App::logic` で取り出し、ウィンドウに対する操作は
//! そのとき前面にあるウィンドウの [`Viewer`](super::Viewer) へ [`ViewCommand`] として渡す
//! （キー操作と同じ処理を通る）。チェックや有効・無効は、前面のウィンドウの状態に合わせて毎回更新する。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use muda::accelerator::{Accelerator, Code, Key, KeyAccelerator, Modifiers, NamedKey};
use muda::{
    AboutMetadata, CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuId, MenuItem,
    PredefinedMenuItem, Submenu,
};

use super::view::Zoom;
use super::{MenuState, ViewCommand};

/// 「Open Recent」に並べる本の数。
pub(super) const RECENT_BOOKS: usize = 10;

pub(super) enum MenuAction {
    /// ファイルを開くダイアログ
    Open,
    /// 最近開いた本
    OpenRecent(PathBuf),
    /// 前面のウィンドウに対する操作
    View(ViewCommand),
}

pub(super) struct AppMenu {
    /// メニューの実体。drop すると項目が消えるので持っておく。
    _menu: Menu,
    events: Receiver<MenuEvent>,
    open: MenuId,
    commands: HashMap<MenuId, ViewCommand>,
    /// 状態に合わせてチェックを付け外しする項目
    checks: Vec<Check>,
    /// 本を開いていないときは押せなくする項目
    needs_book: Vec<Item>,
    /// ← / → のショートカットを綴じ方向に合わせて付け替える項目
    arrows: Vec<Arrow>,
    recent_menu: Submenu,
    recent: Vec<(MenuId, PathBuf)>,
    recent_revision: Option<u64>,
    synced: Option<MenuState>,
}

/// チェック付きの項目と、チェックを付ける条件
type Check = (CheckMenuItem, fn(&MenuState) -> bool);

/// ← / → で操作する項目: (項目, 修飾キー, 読み進める方向か)
type Arrow = (MenuItem, Modifiers, bool);

/// 有効・無効を切り替える項目（通常の項目とチェック付きの項目）。
enum Item {
    Normal(MenuItem),
    Check(CheckMenuItem),
}

impl Item {
    fn set_enabled(&self, enabled: bool) {
        match self {
            Item::Normal(item) => item.set_enabled(enabled),
            Item::Check(item) => item.set_enabled(enabled),
        }
    }
}

fn key(mods: Modifiers, code: Code) -> Option<Accelerator> {
    Some(Accelerator::new(mods, code))
}

/// 修飾キーなしの 1 文字のショートカット。
///
/// macOS では、修飾キーなしのショートカットはメニューに表示されるだけで、押してもメニューは反応しない
/// （キーはウィンドウの egui が受け取る）。そのため二重に効いたり、ページ番号の入力欄の数字を
/// 奪ったりはしない。⌘ 付きのもの（⌘O など）だけがメニューから実行される。
fn char_key(c: &str) -> Option<KeyAccelerator> {
    Some(KeyAccelerator::new(
        Modifiers::empty(),
        Key::Character(c.into()),
    ))
}

fn named_key(mods: Modifiers, key: NamedKey) -> Option<KeyAccelerator> {
    Some(KeyAccelerator::new(mods, Key::Named(key)))
}

fn set_shortcut(result: muda::Result<()>) {
    if let Err(error) = result {
        log::warn!("failed to set a menu shortcut: {error}");
    }
}

impl AppMenu {
    /// メニューバーを作って NSApp に設定する。メインスレッドで、イベントループの開始後に呼ぶ。
    pub fn install(ctx: &egui::Context) -> Self {
        let (tx, events) = mpsc::channel();
        let ctx = ctx.clone();
        // メニューの操作はメインスレッドで届く。ルートの logic を起こして取り込ませる。
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            let _ = tx.send(event);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        })));

        let mut builder = Builder::default();
        let menu = Menu::new();
        let cmd = Modifiers::META;

        // ---- アプリ
        let app = Submenu::new("Flippy Viewer", true);
        let about = AboutMetadata {
            name: Some("Flippy Viewer".to_owned()),
            version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            ..AboutMetadata::default()
        };
        append(
            &app,
            &[
                &PredefinedMenuItem::about(None, Some(about)),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::services(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::hide(None),
                &PredefinedMenuItem::hide_others(None),
                &PredefinedMenuItem::show_all(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::quit(None),
            ],
        );

        // ---- File
        let file = Submenu::new("File", true);
        let open = MenuItem::new("Open…", true, key(cmd, Code::KeyO));
        let recent_menu = Submenu::new("Open Recent", true);
        append(
            &file,
            &[
                &open,
                &recent_menu,
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::close_window(None),
            ],
        );

        // ---- View
        let view = Submenu::new("View", true);
        let rtl = builder.check(
            "Right to Left",
            char_key("r"),
            ViewCommand::ToggleRtl,
            |s| s.settings.rtl,
        );
        let spread = builder.check(
            "Two-Page Spread",
            char_key("d"),
            ViewCommand::ToggleSpread,
            |s| s.settings.spread_mode,
        );
        let fit_page = builder.check("Fit Page", char_key("0"), ViewCommand::FitPage, |s| {
            s.settings.zoom == Zoom::Fit
        });
        let fit_width = builder.check("Fit Width", char_key("w"), ViewCommand::FitWidth, |s| {
            s.settings.zoom == Zoom::FitWidth
        });
        let fit_height = builder.check("Fit Height", char_key("h"), ViewCommand::FitHeight, |s| {
            s.settings.zoom == Zoom::FitHeight
        });
        let zoom_in = builder.item("Zoom In", char_key("+"), ViewCommand::ZoomIn, true);
        let zoom_out = builder.item("Zoom Out", char_key("-"), ViewCommand::ZoomOut, true);
        let loupe = builder.check("Loupe", char_key("l"), ViewCommand::ToggleLoupe, |s| {
            s.loupe
        });
        builder.needs_book.push(Item::Check(loupe.clone()));
        let info = builder.check("Show Info", char_key("i"), ViewCommand::ToggleInfo, |s| {
            s.settings.show_info
        });
        let controls = builder.check(
            "Show Controls",
            char_key("c"),
            ViewCommand::ToggleControls,
            |s| s.settings.show_controls,
        );
        append(
            &view,
            &[
                &rtl,
                &spread,
                &PredefinedMenuItem::separator(),
                &fit_page,
                &fit_width,
                &fit_height,
                &zoom_in,
                &zoom_out,
                &PredefinedMenuItem::separator(),
                &loupe,
                &info,
                &controls,
                // この後に macOS が Enter Full Screen を足す。
                &PredefinedMenuItem::separator(),
            ],
        );

        // ---- Go
        let go = Submenu::new("Go", true);
        // ← / → は綴じ方向で意味が変わるので、ショートカットの表示は sync で付ける。
        let mut arrow = |text: &str, command, mods, forward| {
            let item = builder.item(text, None, command, true);
            builder.arrows.push((item.clone(), mods, forward));
            item
        };
        let items = [
            arrow("Next Page", ViewCommand::Next, Modifiers::empty(), true),
            arrow(
                "Previous Page",
                ViewCommand::Prev,
                Modifiers::empty(),
                false,
            ),
            arrow(
                "Shift One Page Forward",
                ViewCommand::ShiftNext,
                Modifiers::SHIFT,
                true,
            ),
            arrow(
                "Shift One Page Back",
                ViewCommand::ShiftPrev,
                Modifiers::SHIFT,
                false,
            ),
            arrow(
                "Forward 10 Pages",
                ViewCommand::SkipNext,
                Modifiers::CONTROL,
                true,
            ),
            arrow(
                "Back 10 Pages",
                ViewCommand::SkipPrev,
                Modifiers::CONTROL,
                false,
            ),
            builder.item(
                "First Page",
                named_key(Modifiers::empty(), NamedKey::Home),
                ViewCommand::First,
                true,
            ),
            builder.item(
                "Last Page",
                named_key(Modifiers::empty(), NamedKey::End),
                ViewCommand::Last,
                true,
            ),
            builder.item("Go to Page…", char_key("j"), ViewCommand::GoTo, true),
        ];
        let separator_after = [1, 3, 5, 7];
        for (i, item) in items.iter().enumerate() {
            append(&go, &[item]);
            if separator_after.contains(&i) {
                append(&go, &[&PredefinedMenuItem::separator()]);
            }
        }

        // ---- Window
        let window = Submenu::new("Window", true);
        append(
            &window,
            &[
                &PredefinedMenuItem::minimize(None),
                &PredefinedMenuItem::maximize(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::bring_all_to_front(None),
            ],
        );

        // macOS が自動で足すタブの項目（View の Show Tab Bar など）は、このアプリでは使わない。
        // フルスクリーンの項目（View の Enter Full Screen、⌃⌘F）は macOS が足すので、自前では作らない。
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            objc2_app_kit::NSWindow::setAllowsAutomaticWindowTabbing(false, mtm);
        }
        append_menu(&menu, &[&app, &file, &view, &go, &window]);
        menu.init_for_nsapp();
        window.set_as_windows_menu_for_nsapp();

        Self {
            _menu: menu,
            events,
            open: open.id().clone(),
            commands: builder.commands,
            checks: builder.checks,
            needs_book: builder.needs_book,
            arrows: builder.arrows,
            recent_menu,
            recent: Vec::new(),
            recent_revision: None,
            synced: None,
        }
    }

    /// 届いたメニューの操作。
    pub fn poll(&self) -> Vec<MenuAction> {
        self.events
            .try_iter()
            .filter_map(|event| {
                if event.id == self.open {
                    Some(MenuAction::Open)
                } else if let Some(&command) = self.commands.get(&event.id) {
                    Some(MenuAction::View(command))
                } else {
                    self.recent
                        .iter()
                        .find(|(id, _)| *id == event.id)
                        .map(|(_, path)| MenuAction::OpenRecent(path.clone()))
                }
            })
            .collect()
    }

    /// チェックと有効・無効を、前面のウィンドウの状態に合わせる（変わったときだけ）。
    pub fn sync(&mut self, state: MenuState) {
        if self.synced == Some(state) {
            return;
        }
        for (item, checked) in &self.checks {
            item.set_checked(checked(&state));
        }
        for item in &self.needs_book {
            item.set_enabled(state.has_book);
        }
        if self
            .synced
            .is_none_or(|s| s.settings.rtl != state.settings.rtl)
        {
            for (item, mods, forward) in &self.arrows {
                // 右綴じでは ← が次のページ。
                let key = if *forward == state.settings.rtl {
                    NamedKey::ArrowLeft
                } else {
                    NamedKey::ArrowRight
                };
                set_shortcut(item.set_key_accelerator(named_key(*mods, key)));
            }
        }
        self.synced = Some(state);
    }

    /// 「Open Recent」を作り直す（`revision` が変わったときだけ）。
    pub fn sync_recent(&mut self, revision: u64, books: impl FnOnce() -> Vec<PathBuf>) {
        if self.recent_revision == Some(revision) {
            return;
        }
        self.recent_revision = Some(revision);
        let books = books();
        if self.recent.iter().map(|(_, p)| p).eq(books.iter()) {
            return;
        }
        while self.recent_menu.remove_at(0).is_some() {}
        self.recent = books
            .into_iter()
            .map(|path| {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.to_string_lossy().into_owned());
                let item = MenuItem::new(name, true, None);
                append(&self.recent_menu, &[&item]);
                (item.id().clone(), path)
            })
            .collect();
        self.recent_menu.set_enabled(!self.recent.is_empty());
    }
}

/// メニュー項目を作りながら、操作との対応とチェックの条件を集める。
#[derive(Default)]
struct Builder {
    commands: HashMap<MenuId, ViewCommand>,
    checks: Vec<Check>,
    needs_book: Vec<Item>,
    arrows: Vec<Arrow>,
}

impl Builder {
    fn item(
        &mut self,
        text: &str,
        shortcut: Option<KeyAccelerator>,
        command: ViewCommand,
        needs_book: bool,
    ) -> MenuItem {
        let item = MenuItem::new(text, true, None);
        set_shortcut(item.set_key_accelerator(shortcut));
        self.commands.insert(item.id().clone(), command);
        if needs_book {
            self.needs_book.push(Item::Normal(item.clone()));
        }
        item
    }

    fn check(
        &mut self,
        text: &str,
        shortcut: Option<KeyAccelerator>,
        command: ViewCommand,
        checked: fn(&MenuState) -> bool,
    ) -> CheckMenuItem {
        let item = CheckMenuItem::new(text, true, false, None);
        set_shortcut(item.set_key_accelerator(shortcut));
        self.commands.insert(item.id().clone(), command);
        self.checks.push((item.clone(), checked));
        item
    }
}

fn append(menu: &Submenu, items: &[&dyn IsMenuItem]) {
    if let Err(error) = menu.append_items(items) {
        log::warn!("failed to build the menu: {error}");
    }
}

fn append_menu(menu: &Menu, items: &[&dyn IsMenuItem]) {
    if let Err(error) = menu.append_items(items) {
        log::warn!("failed to build the menu: {error}");
    }
}
