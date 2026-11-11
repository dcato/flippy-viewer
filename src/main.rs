//! Comic Viewer — 大きな画像の高速なページ切り替えと安定性を最優先にした最小構成の画像ビューア。
//!
//! 起動: `comic-viewer [フォルダ | 画像ファイル | .zip/.cbz]`
//! ウィンドウへのドラッグ&ドロップでも開ける。

mod app;
mod cache;
mod decode;
mod loader;
mod macos_open_files;
mod natsort;
mod source;

fn main() -> eframe::Result {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("comic_viewer=info"),
    )
    .init();

    let initial = std::env::args_os().nth(1).map(std::path::PathBuf::from);

    // Finder / Dock からの「書類を開く」は起動処理の途中で届くので、run_native より前に登録する。
    let dock_open_files = macos_open_files::DockOpenFiles::install();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Comic Viewer")
            .with_inner_size([1000.0, 1400.0])
            .with_min_inner_size([320.0, 240.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };

    eframe::run_native(
        "comic-viewer",
        options,
        Box::new(move |cc| Ok(Box::new(app::ViewerApp::new(cc, initial, dock_open_files)))),
    )
}
