//! 本（フォルダ / アーカイブ）ごとの、最後に表示していたページと表示設定の記憶。
//!
//! - 開いたことのある本は、前回のページと設定で開く。
//! - 初めての本は、最後に見ていた本と同じ設定で、先頭（または指定のページ）から開く。
//!
//! 中身は eframe の persistence 機能（`App::save`）で保存する。保存先は macOS なら
//! `~/Library/Application Support/flippy-viewer/app.ron`。UI スレッドで触るのはメモリ上の
//! `HashMap` だけで、ファイルへの書き出しは eframe が行う（終了時と、30 秒ごと）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::Settings;
use super::view::Zoom;

/// eframe の storage でのキー。
pub(super) const STORAGE_KEY: &str = "history";
/// 覚えておく本の数。超えたら、最後に開いたのが古いものから忘れる。
const MAX_BOOKS: usize = 1000;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct History {
    /// 最後に表示していた本の設定。初めての本と、何も開いていないウィンドウに使う。
    last: Settings,
    /// 本のパス → 状態
    books: HashMap<String, BookState>,
    /// 次に記録するときの通し番号（古い本を忘れる順番に使う）
    next_seq: u64,
    /// 記録するたびに増える（保存はしない）。メニューの「最近開いた本」の作り直しの判断に使う。
    #[serde(skip)]
    revision: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct BookState {
    /// 0 始まりのページ番号
    pub page: usize,
    /// ページのファイル名。ページが増減していても同じページを開けるよう、こちらを優先する。
    pub page_name: String,
    pub settings: Settings,
    seq: u64,
}

impl History {
    /// 初めての本を開くときの設定。
    pub fn last_settings(&self) -> Settings {
        sanitize(self.last)
    }

    /// `book` を前回開いたときの状態。
    pub fn get(&self, book: &Path) -> Option<BookState> {
        let mut state = self.books.get(&key(book))?.clone();
        state.settings = sanitize(state.settings);
        Some(state)
    }

    /// 最後に表示したのが新しい順に、`n` 冊までの本のパス。
    pub fn recent(&self, n: usize) -> Vec<PathBuf> {
        let mut books: Vec<_> = self.books.iter().collect();
        books.sort_unstable_by_key(|(_, s)| std::cmp::Reverse(s.seq));
        books
            .into_iter()
            .take(n)
            .map(|(k, _)| PathBuf::from(k))
            .collect()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// `book` を表示中の状態を記録する。最後に見ていた本の設定としても覚える。
    pub fn record(&mut self, book: &Path, page: usize, page_name: String, settings: Settings) {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.revision += 1;
        self.last = settings;
        self.books.insert(
            key(book),
            BookState {
                page,
                page_name,
                settings,
                seq,
            },
        );
        if self.books.len() > MAX_BOOKS
            && let Some(oldest) = self
                .books
                .iter()
                .min_by_key(|(_, s)| s.seq)
                .map(|(k, _)| k.clone())
        {
            self.books.remove(&oldest);
        }
    }
}

fn key(book: &Path) -> String {
    book.to_string_lossy().into_owned()
}

/// 保存したファイルが壊れていたり手で書き換えられていても、おかしな倍率で開かない。
fn sanitize(mut settings: Settings) -> Settings {
    if let Zoom::Scale(s) = settings.zoom {
        settings.zoom = if s.is_nan() {
            Zoom::Fit
        } else {
            Zoom::scaled_by(s, 1.0)
        };
    }
    settings
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spread() -> Settings {
        Settings {
            rtl: false,
            spread_mode: true,
            show_info: false,
            show_controls: false,
            show_menu: false,
            zoom: Zoom::FitWidth,
        }
    }

    #[test]
    fn books_remember_their_page_and_settings_and_new_books_take_the_last_settings() {
        let mut history = History::default();
        let a = PathBuf::from("/comics/a.cbz");
        let b = PathBuf::from("/comics/b");
        assert!(history.get(&a).is_none());

        history.record(&a, 12, "013.jpg".to_owned(), spread());
        history.record(&b, 3, "004.png".to_owned(), Settings::default());

        let state = history.get(&a).expect("a");
        assert_eq!((state.page, state.page_name.as_str()), (12, "013.jpg"));
        assert!(state.settings.spread_mode && !state.settings.rtl);
        // 最後に記録したのは b なので、初めての本は b の設定で開く。
        assert!(history.last_settings().rtl);
        assert_eq!(history.recent(10), [b.clone(), a.clone()]);
        assert_eq!(history.recent(1), [b]);
    }

    #[test]
    fn the_oldest_book_is_forgotten_beyond_the_limit() {
        let mut history = History::default();
        for i in 0..=MAX_BOOKS {
            history.record(Path::new(&format!("/b{i}")), 0, String::new(), spread());
        }
        // 0 番目を開き直すと、最も古いのは 1 番目になる。
        history.record(Path::new("/b0"), 1, String::new(), spread());
        assert_eq!(history.books.len(), MAX_BOOKS);
        assert!(history.get(Path::new("/b0")).is_some());
        assert!(history.get(Path::new("/b1")).is_none());
    }

    #[test]
    fn round_trips_through_ron_and_tolerates_bad_values() {
        let mut history = History::default();
        let mut settings = spread();
        settings.zoom = Zoom::Scale(f32::NAN);
        history.record(Path::new("/a"), 5, "6.jpg".to_owned(), settings);
        let text = ron::to_string(&history).expect("serialize");
        let restored: History = ron::from_str(&text).expect("deserialize");
        let state = restored.get(Path::new("/a")).expect("a");
        assert_eq!(state.page, 5);
        assert_eq!(state.settings.zoom, Zoom::Fit);

        // 項目が足りない（古い版で保存した）ものも、既定値で補って読める。
        let old: History = ron::from_str("(last: (rtl: false))").expect("partial");
        assert!(!old.last_settings().rtl && old.last_settings().show_controls);
    }
}
