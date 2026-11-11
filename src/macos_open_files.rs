//! Finder / Dock から渡されたファイルを UI スレッドへ届ける。
//!
//! Apple Event の受け取り自体は `macos-open-documents` クレート（unsafe はそちらに隔離）が行う。
//! macOS 以外ではチャネルに何も届かないだけで、呼び出し側のコードは共通。

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, OnceLock};

pub struct DockOpenFiles {
    receiver: Receiver<PathBuf>,
    repaint: Arc<OnceLock<egui::Context>>,
}

impl DockOpenFiles {
    /// Apple Event ハンドラを登録する。メインスレッドで `eframe::run_native` より前に呼ぶ。
    pub fn install() -> Self {
        let (sender, receiver) = mpsc::channel();
        let repaint = Arc::new(OnceLock::<egui::Context>::new());
        let repaint_for_handler = Arc::clone(&repaint);

        let installed = macos_open_documents::install(move |path| {
            log::debug!("open document event: {}", path.display());
            if sender.send(path).is_ok()
                && let Some(ctx) = repaint_for_handler.get()
            {
                // アイドル中でもすぐに開けるよう、ルート（App::logic を持つウィンドウ）を起こす。
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        });
        if cfg!(target_os = "macos") && !installed {
            log::warn!("failed to install the open-documents Apple Event handler");
        }

        Self { receiver, repaint }
    }

    /// 起動前（Context ができる前）に届いたファイルは、最初のフレームで `try_recv` される。
    pub fn set_context(&self, ctx: &egui::Context) {
        let _ = self.repaint.set(ctx.clone());
    }

    pub fn try_recv(&self) -> Option<PathBuf> {
        self.receiver.try_recv().ok()
    }
}
