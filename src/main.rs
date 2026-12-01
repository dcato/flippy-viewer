//! Flippy Viewer — 大きな画像の高速なページ切り替えと安定性を最優先にした最小構成の画像ビューア。
//!
//! 起動: `flippy-viewer [フォルダ | 画像ファイル | .zip/.cbz]`
//! ウィンドウへのドラッグ&ドロップでも開ける。

mod app;
mod cache;
mod decode;
mod loader;
mod macos_open_files;
mod natsort;
mod source;
mod spread;

fn main() -> eframe::Result {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("flippy_viewer=info"),
    )
    .init();

    let initial = std::env::args_os().nth(1).map(std::path::PathBuf::from);

    // Finder / Dock からの「書類を開く」は起動処理の途中で届くので、run_native より前に登録する。
    let dock_open_files = macos_open_files::DockOpenFiles::install();

    let options = eframe::NativeOptions {
        viewport: app::window_builder(),
        // 保存するのは本ごとの記憶（app/history.rs）だけ。ウィンドウの位置と大きさは今までどおり既定値で開く。
        persist_window: false,
        ..Default::default()
    };

    eframe::run_native(
        "flippy-viewer",
        options,
        Box::new(move |cc| Ok(Box::new(app::ViewerApp::new(cc, initial, dock_open_files)))),
    )
}
