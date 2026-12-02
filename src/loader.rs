//! バックグラウンドのデコードワーカー群。
//!
//! - UI スレッドは `replace_queue` で「今欲しいページ」を優先順に丸ごと差し替える。
//!   ページ移動のたびに古い先読み要求は捨てられるので、無駄なデコードが溜まらない。
//! - 実行中のジョブと同じ要求は再投入しない。
//! - ワーカー内の panic は catch_unwind で捕まえてエラーとして返す（アプリを落とさない）。

use std::collections::{HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use crate::decode::{Decoded, decode_fit};
use crate::source::PageSource;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Job {
    pub page: usize,
    /// 表示先の物理ピクセルサイズ [幅, 高さ]
    pub target: [u32; 2],
    /// ウィンドウサイズ変更などで世代が変わると古い結果は捨てられる
    pub generation: u64,
    /// ルーペ用の高解像度版（通常のテクスチャとは別に保持する）
    pub loupe: bool,
}

pub struct Done {
    pub job: Job,
    pub result: Result<Decoded, String>,
}

struct State {
    jobs: VecDeque<Job>,
    running: HashSet<Job>,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    cv: Condvar,
}

pub struct Loader {
    shared: Arc<Shared>,
    rx: Receiver<Done>,
}

impl Loader {
    /// `viewport` はこのローダーの結果を表示するウィンドウ（結果が届いたらそこだけ再描画する）。
    pub fn new(
        source: Arc<dyn PageSource>,
        ctx: egui::Context,
        viewport: egui::ViewportId,
    ) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                jobs: VecDeque::new(),
                running: HashSet::new(),
                shutdown: false,
            }),
            cv: Condvar::new(),
        });
        let (tx, rx) = channel();

        // 先読みは数ページなので、スレッドを増やしすぎてもメモリを食うだけ。
        let threads = thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            .clamp(2, 4);

        for i in 0..threads {
            let shared = Arc::clone(&shared);
            let source = Arc::clone(&source);
            let tx = tx.clone();
            let ctx = ctx.clone();
            let spawned = thread::Builder::new()
                .name(format!("decode-{i}"))
                .spawn(move || worker(shared, source, tx, ctx, viewport));
            if let Err(e) = spawned {
                log::error!("decode thread spawn failed: {e}");
            }
        }

        Self { shared, rx }
    }

    /// 待ち行列を優先順の `jobs` で置き換える（実行中のものは除外）。
    pub fn replace_queue(&self, jobs: impl IntoIterator<Item = Job>) {
        let Ok(mut st) = self.shared.state.lock() else {
            return;
        };
        st.jobs.clear();
        for j in jobs {
            if !st.running.contains(&j) {
                st.jobs.push_back(j);
            }
        }
        drop(st);
        self.shared.cv.notify_all();
    }

    pub fn try_recv(&self) -> Option<Done> {
        self.rx.try_recv().ok()
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        // join はしない：デコード中のジョブを待って UI が固まるのを避ける。
        // ワーカーは現在のジョブを終えたら終了する（送信先が無くても無視）。
        if let Ok(mut st) = self.shared.state.lock() {
            st.shutdown = true;
            st.jobs.clear();
        }
        self.shared.cv.notify_all();
    }
}

fn worker(
    shared: Arc<Shared>,
    source: Arc<dyn PageSource>,
    tx: Sender<Done>,
    ctx: egui::Context,
    viewport: egui::ViewportId,
) {
    // 読み込んだ圧縮データ。ページごとに確保し直さず使い回す（decode.rs の Scratch と同じ理由）。
    let mut bytes = Vec::new();
    loop {
        let job = {
            let Ok(mut st) = shared.state.lock() else {
                return;
            };
            loop {
                if st.shutdown {
                    return;
                }
                if let Some(j) = st.jobs.pop_front() {
                    st.running.insert(j);
                    break j;
                }
                st = match shared.cv.wait(st) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
        };

        let started = std::time::Instant::now();
        let result = catch_unwind(AssertUnwindSafe(|| {
            source
                .read_into(job.page, &mut bytes)
                .map_err(|e| format!("{e:#}"))?;
            decode_fit(&bytes, job.target).map_err(|e| format!("{e:#}"))
        }))
        .unwrap_or_else(|_| Err("デコード中に panic しました".to_owned()));

        log::debug!(
            "page {} decoded in {:.1} ms (ok={})",
            job.page,
            started.elapsed().as_secs_f64() * 1000.0,
            result.is_ok()
        );

        if let Ok(mut st) = shared.state.lock() {
            st.running.remove(&job);
        }
        if tx.send(Done { job, result }).is_err() {
            return; // Loader が drop 済み
        }
        ctx.request_repaint_of(viewport);
    }
}
