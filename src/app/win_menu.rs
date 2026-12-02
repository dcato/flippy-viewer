//! Windows 向けのメニューバー（egui 描画、`unsafe` 不要）。
//!
//! M キーで表示 / 非表示を切り替える。項目と機能は macOS 版（`src/app/menu.rs`）を踏襲し、
//! ウィンドウ内の操作は [`ViewCommand`] としてキー操作と同じ処理経路へ渡す。

use std::path::PathBuf;

use egui::{Button, Color32, Frame, Margin, MenuBar, Panel, Stroke, Ui, ViewportId};

use super::view::Zoom;
use super::{MenuState, ViewCommand};

/// 「Open Recent」に並べる本の数（macOS 版と同じ）。
pub(super) const RECENT_BOOKS: usize = 10;

/// Windows メニューバーから返される操作。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum WinMenuAction {
    /// File > Open…（画像・アーカイブの選択ダイアログ）
    OpenFiles,
    /// File > Open Folder…（フォルダ選択ダイアログ）
    OpenFolder,
    /// File > Open Recent > …
    OpenRecent(PathBuf),
    /// File > Close Window
    CloseWindow,
    /// File > Exit
    ExitApp,
    /// View > Show Menu Bar（M キーと同じ）
    ToggleMenu,
    /// View > Full Screen
    ToggleFullscreen,
    /// Window > Minimize
    Minimize,
    /// Window > Maximize
    ToggleMaximize,
    /// その他の表示・移動操作（キー操作と共通）
    View(ViewCommand),
}

/// ウィンドウ上部にメニューバーを描画し、選択された操作を返す。
pub(super) fn show(
    ui: &mut Ui,
    viewport_id: ViewportId,
    state: MenuState,
    recent: &[PathBuf],
    fullscreen: bool,
    maximized: bool,
) -> Option<WinMenuAction> {
    let mut action = None;

    let frame = Frame::NONE
        .fill(Color32::from_rgb(28, 28, 30))
        .inner_margin(Margin::symmetric(6, 2))
        .stroke(Stroke::new(1.0, Color32::from_rgb(48, 48, 52)));

    Panel::top(egui::Id::unique(("win_menu", viewport_id)))
        .frame(frame)
        .show(ui, |ui| {
            MenuBar::new().ui(ui, |ui| {
                // ---- File
                ui.menu_button("File", |ui| {
                    if menu_item(ui, "Open…", "Ctrl+O", true) {
                        action = Some(WinMenuAction::OpenFiles);
                        ui.close();
                    }
                    if menu_item(ui, "Open Folder…", "Ctrl+Shift+O", true) {
                        action = Some(WinMenuAction::OpenFolder);
                        ui.close();
                    }
                    ui.add_enabled_ui(!recent.is_empty(), |ui| {
                        ui.menu_button("Open Recent", |ui| {
                            for path in recent {
                                let name = path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| path.to_string_lossy().into_owned());
                                if ui.button(name).clicked() {
                                    action = Some(WinMenuAction::OpenRecent(path.clone()));
                                    ui.close();
                                }
                            }
                        });
                    });
                    ui.separator();
                    if menu_item(ui, "Close Window", "Ctrl+W", true) {
                        action = Some(WinMenuAction::CloseWindow);
                        ui.close();
                    }
                    if menu_item(ui, "Exit", "Alt+F4", true) {
                        action = Some(WinMenuAction::ExitApp);
                        ui.close();
                    }
                });

                // ---- View
                ui.menu_button("View", |ui| {
                    if check_item(ui, "Right to Left", "R", state.settings.rtl, true) {
                        action = Some(WinMenuAction::View(ViewCommand::ToggleRtl));
                        ui.close();
                    }
                    if check_item(ui, "Two-Page Spread", "D", state.settings.spread_mode, true) {
                        action = Some(WinMenuAction::View(ViewCommand::ToggleSpread));
                        ui.close();
                    }
                    ui.separator();
                    if check_item(ui, "Fit Page", "0", state.settings.zoom == Zoom::Fit, true) {
                        action = Some(WinMenuAction::View(ViewCommand::FitPage));
                        ui.close();
                    }
                    if check_item(
                        ui,
                        "Fit Width",
                        "W",
                        state.settings.zoom == Zoom::FitWidth,
                        true,
                    ) {
                        action = Some(WinMenuAction::View(ViewCommand::FitWidth));
                        ui.close();
                    }
                    if check_item(
                        ui,
                        "Fit Height",
                        "H",
                        state.settings.zoom == Zoom::FitHeight,
                        true,
                    ) {
                        action = Some(WinMenuAction::View(ViewCommand::FitHeight));
                        ui.close();
                    }
                    if menu_item(ui, "Zoom In", "+", state.has_book) {
                        action = Some(WinMenuAction::View(ViewCommand::ZoomIn));
                        ui.close();
                    }
                    if menu_item(ui, "Zoom Out", "-", state.has_book) {
                        action = Some(WinMenuAction::View(ViewCommand::ZoomOut));
                        ui.close();
                    }
                    ui.separator();
                    if check_item(ui, "Loupe", "L", state.loupe, state.has_book) {
                        action = Some(WinMenuAction::View(ViewCommand::ToggleLoupe));
                        ui.close();
                    }
                    if check_item(ui, "Show Info", "I", state.settings.show_info, true) {
                        action = Some(WinMenuAction::View(ViewCommand::ToggleInfo));
                        ui.close();
                    }
                    if check_item(ui, "Show Controls", "C", state.settings.show_controls, true) {
                        action = Some(WinMenuAction::View(ViewCommand::ToggleControls));
                        ui.close();
                    }
                    if check_item(ui, "Show Menu Bar", "M", state.settings.show_menu, true) {
                        action = Some(WinMenuAction::ToggleMenu);
                        ui.close();
                    }
                    ui.separator();
                    if check_item(ui, "Full Screen", "F11", fullscreen, true) {
                        action = Some(WinMenuAction::ToggleFullscreen);
                        ui.close();
                    }
                });

                // ---- Go
                ui.menu_button("Go", |ui| {
                    // 右綴じでは ← が次のページ（macOS 版と同じ）。
                    let (fwd, bwd) = if state.settings.rtl {
                        ("←", "→")
                    } else {
                        ("→", "←")
                    };
                    if menu_item(ui, "Next Page", fwd, state.has_book) {
                        action = Some(WinMenuAction::View(ViewCommand::Next));
                        ui.close();
                    }
                    if menu_item(ui, "Previous Page", bwd, state.has_book) {
                        action = Some(WinMenuAction::View(ViewCommand::Prev));
                        ui.close();
                    }
                    ui.separator();
                    if menu_item(
                        ui,
                        "Shift One Page Forward",
                        &format!("Shift+{fwd}"),
                        state.has_book,
                    ) {
                        action = Some(WinMenuAction::View(ViewCommand::ShiftNext));
                        ui.close();
                    }
                    if menu_item(
                        ui,
                        "Shift One Page Back",
                        &format!("Shift+{bwd}"),
                        state.has_book,
                    ) {
                        action = Some(WinMenuAction::View(ViewCommand::ShiftPrev));
                        ui.close();
                    }
                    ui.separator();
                    if menu_item(
                        ui,
                        "Forward 10 Pages",
                        &format!("Ctrl+{fwd}"),
                        state.has_book,
                    ) {
                        action = Some(WinMenuAction::View(ViewCommand::SkipNext));
                        ui.close();
                    }
                    if menu_item(ui, "Back 10 Pages", &format!("Ctrl+{bwd}"), state.has_book) {
                        action = Some(WinMenuAction::View(ViewCommand::SkipPrev));
                        ui.close();
                    }
                    ui.separator();
                    if menu_item(ui, "First Page", "Home", state.has_book) {
                        action = Some(WinMenuAction::View(ViewCommand::First));
                        ui.close();
                    }
                    if menu_item(ui, "Last Page", "End", state.has_book) {
                        action = Some(WinMenuAction::View(ViewCommand::Last));
                        ui.close();
                    }
                    ui.separator();
                    if menu_item(ui, "Go to Page…", "J", state.has_book) {
                        action = Some(WinMenuAction::View(ViewCommand::GoTo));
                        ui.close();
                    }
                });

                // ---- Window
                ui.menu_button("Window", |ui| {
                    if menu_item(ui, "Minimize", "", true) {
                        action = Some(WinMenuAction::Minimize);
                        ui.close();
                    }
                    let max_label = if maximized { "Restore" } else { "Maximize" };
                    if menu_item(ui, max_label, "", true) {
                        action = Some(WinMenuAction::ToggleMaximize);
                        ui.close();
                    }
                });
            });
        });

    action
}

fn menu_item(ui: &mut Ui, label: &str, shortcut: &str, enabled: bool) -> bool {
    let mut btn = Button::new(label);
    if !shortcut.is_empty() {
        btn = btn.shortcut_text(shortcut);
    }
    ui.add_enabled(enabled, btn).clicked()
}

fn check_item(ui: &mut Ui, label: &str, shortcut: &str, checked: bool, enabled: bool) -> bool {
    let text = if checked {
        format!("✓ {label}")
    } else {
        format!("   {label}")
    };
    menu_item(ui, &text, shortcut, enabled)
}
