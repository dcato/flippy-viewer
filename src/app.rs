//! UI スレッド側。ここではデコードも I/O もしない（ワーカーの結果をテクスチャ化して描くだけ）。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use egui::{Color32, Key, Pos2, Rect, Sense, TextureHandle, TextureOptions, Vec2};

use crate::cache::Lru;
use crate::loader::{Job, Loader};
use crate::source::{self, PageSource};

/// 保持するテクスチャ枚数（表示中 + 先読み + 戻り用）。メモリと相談して調整。
const TEXTURE_CACHE: usize = 8;
/// 先読みするページ（現在ページからの相対位置、優先順）。
const PREFETCH: &[isize] = &[0, 1, 2, -1, 3];
/// ウィンドウサイズ変更が落ち着くまで待つ時間（秒）。
const RESIZE_DEBOUNCE: f64 = 0.15;

type OpenResult = Result<(Arc<dyn PageSource>, usize), String>;

pub struct ViewerApp {
    ctx: egui::Context,
    book: Option<Book>,
    error: Option<String>,
    /// 右綴じ（→キーで前のページ）。日本の漫画向けにデフォルト true。
    rtl: bool,
    show_info: bool,
    pending_open: Option<PathBuf>,
    open_rx: Option<Receiver<OpenResult>>,
}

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
    /// 先読み計画を最後に出した (ページ, 世代)
    planned: Option<(usize, u64)>,
    title_sent_for: Option<usize>,
}

struct PageTex {
    tex: TextureHandle,
    target: [u32; 2],
}

impl ViewerApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        Self {
            ctx: cc.egui_ctx.clone(),
            book: None,
            error: None,
            rtl: true,
            show_info: true,
            pending_open: initial,
            open_rx: None,
        }
    }

    fn open(&mut self, path: PathBuf) {
        let thread_path = path.clone();
        let (tx, rx) = mpsc::channel();
        self.open_rx = Some(rx);
        self.error = None;

        if let Err(error) = thread::Builder::new()
            .name("open-source".to_owned())
            .spawn(move || {
                let result = source::open(&thread_path).map_err(|error| format!("{error:#}"));
                let _ = tx.send(result);
            })
        {
            self.open_rx = None;
            self.error = Some(format!("開けません: {error}"));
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
                self.error = Some("画像が見つかりません".to_owned());
            }
            Ok((src, start)) => {
                log::info!("opened {} ({} pages)", src.title(), src.len());
                self.error = None;
                // 旧 Book（とその Loader）はここで drop され、ワーカーは停止する。
                self.book = Some(Book {
                    loader: Loader::new(Arc::clone(&src), self.ctx.clone()),
                    source: src,
                    page: start,
                    target: [0, 0],
                    generation: 0,
                    pending_target: None,
                    textures: Lru::new(TEXTURE_CACHE),
                    errors: HashMap::new(),
                    planned: None,
                    title_sent_for: None,
                });
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn handle_input(&mut self, ui: &egui::Ui) {
        let (next, prev, first, last, toggle_fs, exit_fs, toggle_rtl, toggle_info, fullscreen) = ui
            .input(|i| {
                let right = i.key_pressed(Key::ArrowRight);
                let left = i.key_pressed(Key::ArrowLeft);
                let fwd = i.key_pressed(Key::Space)
                    || i.key_pressed(Key::PageDown)
                    || i.key_pressed(Key::ArrowDown);
                let back = i.key_pressed(Key::PageUp)
                    || i.key_pressed(Key::Backspace)
                    || i.key_pressed(Key::ArrowUp);
                let (r_next, r_prev) = if self.rtl {
                    (left, right)
                } else {
                    (right, left)
                };
                (
                    r_next || fwd,
                    r_prev || back,
                    i.key_pressed(Key::Home),
                    i.key_pressed(Key::End),
                    i.key_pressed(Key::F) || i.key_pressed(Key::F11),
                    i.key_pressed(Key::Escape),
                    i.key_pressed(Key::R),
                    i.key_pressed(Key::I),
                    i.viewport().fullscreen.unwrap_or(false),
                )
            });

        if toggle_fs {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
        } else if exit_fs && fullscreen {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        if toggle_rtl {
            self.rtl = !self.rtl;
        }
        if toggle_info {
            self.show_info = !self.show_info;
        }

        if let Some(book) = &mut self.book {
            let n = book.source.len();
            if next && book.page + 1 < n {
                book.page += 1;
            }
            if prev && book.page > 0 {
                book.page -= 1;
            }
            if first {
                book.page = 0;
            }
            if last {
                book.page = n.saturating_sub(1);
            }
        }
    }
}

impl eframe::App for ViewerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // ---- ファイルを開く（起動引数 / ドラッグ&ドロップ）
        if let Some(p) = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
            self.pending_open = Some(p);
        }
        if let Some(p) = self.pending_open.take() {
            self.open(p);
        }
        self.poll_open();

        self.handle_input(ui);

        let rtl = self.rtl;
        let show_info = self.show_info;
        let error = self.error.clone();
        let book = self.book.as_mut();

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::BLACK))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                match book {
                    None => draw_empty(ui, rect, error.as_deref()),
                    Some(book) => {
                        let clicked = book.update(ui, rect);
                        if let Some(pos) = clicked {
                            // 画面の左右半分クリックでページ送り（右綴じなら左クリックで次へ）
                            let left_half = pos.x < rect.center().x;
                            let forward = left_half == rtl;
                            let n = book.source.len();
                            if forward && book.page + 1 < n {
                                book.page += 1;
                            } else if !forward && book.page > 0 {
                                book.page -= 1;
                            }
                        }
                        if show_info {
                            draw_info(ui, rect, book, rtl);
                        }
                    }
                }
            });
    }
}

impl Book {
    /// 結果の取り込み → サイズ追従 → 先読み計画 → 描画。クリック位置を返す。
    fn update(&mut self, ui: &mut egui::Ui, rect: Rect) -> Option<Pos2> {
        let now = ui.input(|i| i.time);
        let ppp = ui.ctx().pixels_per_point();

        // ---- 1. ワーカーの結果を取り込む（GPU へのアップロードは egui がフレーム末に行う）
        while let Some(done) = self.loader.try_recv() {
            if done.job.generation != self.generation {
                continue; // 古いサイズ向けの結果は捨てる
            }
            match done.result {
                Ok(img) => {
                    let color = egui::ColorImage::from_rgba_unmultiplied(img.size, &img.rgba);
                    let tex = ui.ctx().load_texture(
                        format!("page-{}", done.job.page),
                        color,
                        TextureOptions::LINEAR,
                    );
                    self.errors.remove(&done.job.page);
                    self.textures.insert(
                        done.job.page,
                        PageTex {
                            tex,
                            target: done.job.target,
                        },
                    );
                }
                Err(e) => {
                    log::warn!("page {} failed: {e}", done.job.page);
                    self.errors.insert(done.job.page, e);
                }
            }
        }

        // ---- 2. 表示領域の物理ピクセルサイズに追従（デバウンス付き）
        let want = [
            (rect.width() * ppp).round().max(1.0) as u32,
            (rect.height() * ppp).round().max(1.0) as u32,
        ];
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
        if self.planned != Some((self.page, self.generation)) {
            self.planned = Some((self.page, self.generation));
            let n = self.source.len() as isize;
            let jobs: Vec<Job> = PREFETCH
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
                })
                .collect();
            self.loader.replace_queue(jobs);
        }

        // ---- 4. ウィンドウタイトル
        if self.title_sent_for != Some(self.page) {
            self.title_sent_for = Some(self.page);
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title(format!(
                    "{} — {}/{}",
                    self.source.title(),
                    self.page + 1,
                    self.source.len()
                )));
        }

        // ---- 5. 描画（古いサイズのテクスチャでも、新しいものが来るまではそれを拡縮して出す）
        let response = ui.allocate_rect(rect, Sense::click());
        if let Some(pt) = self.textures.get(&self.page) {
            let tex_size = pt.tex.size_vec2() / ppp; // 物理px → 論理pt
            let dest = fit_rect(rect, tex_size);
            ui.painter().image(
                pt.tex.id(),
                dest,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else if let Some(err) = self.errors.get(&self.page) {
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

        response
            .clicked()
            .then(|| response.interact_pointer_pos())
            .flatten()
    }
}

/// `size` のアスペクト比を保って `area` に収め、中央寄せした矩形。
fn fit_rect(area: Rect, size: Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return area;
    }
    let scale = (area.width() / size.x).min(area.height() / size.y);
    Rect::from_center_size(area.center(), size * scale)
}

fn draw_empty(ui: &mut egui::Ui, rect: Rect, error: Option<&str>) {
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

fn draw_info(ui: &mut egui::Ui, rect: Rect, book: &Book, rtl: bool) {
    let text = format!(
        "{}  {}/{}  [{}]",
        book.source.page_name(book.page),
        book.page + 1,
        book.source.len(),
        if rtl { "RTL" } else { "LTR" }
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
