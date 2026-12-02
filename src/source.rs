//! ページの供給元（フォルダ / zip・cbz / rar・cbr）。ページ順を確定し、画像バイト列を返す。

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::{Context as _, Result, anyhow, bail};

use crate::natsort::natural_cmp;

const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "jxl", "avif",
];
const ARCHIVE_EXTS: &[&str] = &["zip", "cbz"];
const RAR_EXTS: &[&str] = &["rar", "cbr"];
const RAR_CACHE_PAGES: usize = 8;

/// 開けるファイルの拡張子（ファイルを開くダイアログの絞り込みに使う）。
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
pub fn openable_extensions() -> impl Iterator<Item = &'static str> {
    [IMAGE_EXTS, ARCHIVE_EXTS, RAR_EXTS]
        .into_iter()
        .flatten()
        .copied()
}
const MAX_RAR_CACHE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_RAR_IMAGE_BYTES: u64 = MAX_RAR_CACHE_BYTES;

/// ワーカースレッドから並行に呼ばれるので Send + Sync。
pub trait PageSource: Send + Sync {
    fn title(&self) -> &str;
    fn len(&self) -> usize;
    fn page_name(&self, index: usize) -> &str;
    /// `index` ページのバイト列を `buf` に読み込む（`buf` の元の中身は捨てる）。
    /// デコードのワーカーは同じ `buf` を使い回し、ページごとに大きなバッファを確保しない。
    fn read_into(&self, index: usize, buf: &mut Vec<u8>) -> Result<()>;

    /// 1 回だけ読むとき用（テストの見開き判定の集計で使う）。
    #[cfg(test)]
    fn read(&self, index: usize) -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        self.read_into(index, &mut buf)?;
        Ok(buf)
    }
}

/// パスを開いて (ソース, 開始ページ) を返す。
/// 画像ファイルを渡された場合は、そのフォルダを開いてそのファイルから表示する。
pub fn open(path: &Path) -> Result<(Arc<dyn PageSource>, usize)> {
    if path.is_dir() {
        return Ok((Arc::new(DirSource::new(path)?), 0));
    }
    let ext = ext_lower(path);
    if ARCHIVE_EXTS.contains(&ext.as_str()) {
        return Ok((Arc::new(ZipSource::new(path)?), 0));
    }
    if RAR_EXTS.contains(&ext.as_str()) {
        return Ok((Arc::new(RarSource::new(path)?), 0));
    }
    if IMAGE_EXTS.contains(&ext.as_str()) {
        let dir = path
            .parent()
            .ok_or_else(|| anyhow!("親フォルダがありません"))?;
        let src = DirSource::new(dir)?;
        let start = src
            .files
            .iter()
            .position(|p| p.as_path() == path)
            .unwrap_or(0);
        return Ok((Arc::new(src), start));
    }
    bail!("未対応の形式です: {}", path.display())
}

/// 開くパスを「本」（フォルダ / アーカイブ）と、その中のページ名に分ける。
/// 画像ファイルは `open` と同じく親フォルダの本の 1 ページとして扱う。
/// UI スレッドから呼ぶので、ファイルシステムには触らず拡張子だけで判定する。
pub fn book_location(path: &Path) -> (PathBuf, Option<String>) {
    if IMAGE_EXTS.contains(&ext_lower(path).as_str())
        && let (Some(dir), Some(name)) = (path.parent(), path.file_name())
    {
        return (dir.to_path_buf(), Some(name.to_string_lossy().into_owned()));
    }
    (path.to_path_buf(), None)
}

fn ext_lower(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default()
}

fn is_image_name(name: &str) -> bool {
    IMAGE_EXTS.contains(&ext_lower(Path::new(name)).as_str())
}

// ---------------------------------------------------------------- フォルダ

pub struct DirSource {
    title: String,
    files: Vec<PathBuf>,
    names: Vec<String>,
}

impl DirSource {
    fn new(dir: &Path) -> Result<Self> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .with_context(|| format!("フォルダを読めません: {}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && IMAGE_EXTS.contains(&ext_lower(p).as_str()))
            .collect();
        files.sort_by(|a, b| natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
        let names = files
            .iter()
            .map(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        Ok(Self {
            title: dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| dir.display().to_string()),
            files,
            names,
        })
    }
}

impl PageSource for DirSource {
    fn title(&self) -> &str {
        &self.title
    }
    fn len(&self) -> usize {
        self.files.len()
    }
    fn page_name(&self, index: usize) -> &str {
        self.names.get(index).map(String::as_str).unwrap_or("")
    }
    fn read_into(&self, index: usize, buf: &mut Vec<u8>) -> Result<()> {
        let path = self
            .files
            .get(index)
            .ok_or_else(|| anyhow!("ページ範囲外: {index}"))?;
        let mut read = || -> std::io::Result<()> {
            let mut file = File::open(path)?;
            buf.clear();
            buf.reserve(file.metadata().map(|m| m.len() as usize).unwrap_or(0));
            file.read_to_end(buf)?;
            Ok(())
        };
        read().with_context(|| format!("読み込み失敗: {}", path.display()))
    }
}

// ---------------------------------------------------------------- zip / cbz

type ZipReader = zip::ZipArchive<BufReader<File>>;

pub struct ZipSource {
    title: String,
    path: PathBuf,
    /// 使っていない `ZipArchive`。読み込みのたびに 1 つ取り出し、終わったら戻す。足りなければ
    /// 新しく開く（ワーカーの数まで増える）。1 つの `ZipArchive` を Mutex で共有すると、Deflate の
    /// 解凍がワーカーの間で直列になり、4K の本で平均 3 割遅くなっていた（docs/benchmarks/ の
    /// macos-v0.4.0-20261202.md §5.2）。
    archives: Mutex<Vec<ZipReader>>,
    /// (zip 内インデックス, 表示名) を自然順に並べたもの
    entries: Vec<(usize, String)>,
}

impl ZipSource {
    fn new(path: &Path) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("開けません: {}", path.display()))?;
        let mut archive: ZipReader =
            zip::ZipArchive::new(BufReader::new(file)).context("zip として読めません")?;

        let mut entries = Vec::new();
        for i in 0..archive.len() {
            let f = archive.by_index(i)?;
            if f.is_dir() {
                continue;
            }
            // TODO: Shift_JIS (CP932) のファイル名は CP437 扱いで文字化けする。
            //       並び順と表示名にだけ影響する（読み込みはインデックス指定なので問題なし）。
            let name = f.name().to_owned();
            if name.starts_with("__MACOSX/")
                || name.rsplit('/').next().is_some_and(|b| b.starts_with("._"))
            {
                continue;
            }
            if is_image_name(&name) {
                entries.push((i, name));
            }
        }
        entries.sort_by(|a, b| natural_cmp(&a.1, &b.1));

        Ok(Self {
            title: path
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: path.to_path_buf(),
            archives: Mutex::new(vec![archive]),
            entries,
        })
    }
}

impl PageSource for ZipSource {
    fn title(&self) -> &str {
        &self.title
    }
    fn len(&self) -> usize {
        self.entries.len()
    }
    fn page_name(&self, index: usize) -> &str {
        self.entries.get(index).map(|e| e.1.as_str()).unwrap_or("")
    }
    fn read_into(&self, index: usize, buf: &mut Vec<u8>) -> Result<()> {
        let (zi, _) = self
            .entries
            .get(index)
            .ok_or_else(|| anyhow!("ページ範囲外: {index}"))?;
        let pooled = self
            .archives
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop();
        let mut archive = match pooled {
            Some(archive) => archive,
            None => {
                let file = File::open(&self.path)
                    .with_context(|| format!("開けません: {}", self.path.display()))?;
                zip::ZipArchive::new(BufReader::new(file)).context("zip として読めません")?
            }
        };
        let result = (|| -> Result<()> {
            let mut f = archive.by_index(*zi)?;
            buf.clear();
            buf.reserve(f.size() as usize);
            f.read_to_end(buf)?;
            Ok(())
        })();
        // 読み込みに失敗しても ZipArchive 自体は使える（次の by_index で位置を合わせ直す）。
        self.archives
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(archive);
        result
    }
}

// ---------------------------------------------------------------- rar / cbr

pub struct RarSource {
    title: String,
    entries: Vec<(usize, String, u64)>,
    requests: mpsc::Sender<RarRequest>,
}

struct RarRequest {
    page: usize,
    reply: SyncSender<Result<Vec<u8>, String>>,
}

type RarArchive = unrar::OpenArchive<unrar::Process, unrar::CursorBeforeHeader>;

impl RarSource {
    fn new(path: &Path) -> Result<Self> {
        let archive = unrar::Archive::new(path)
            .open_for_listing()
            .context("RAR として読めません")?;
        let mut entries = Vec::new();
        for (archive_index, entry) in archive.enumerate() {
            let entry = entry.context("RAR 内の一覧を読めません")?;
            if !entry.is_file() {
                continue;
            }
            let name = entry.filename.to_string_lossy().into_owned();
            if name.starts_with("__MACOSX/")
                || name
                    .rsplit('/')
                    .next()
                    .is_some_and(|base| base.starts_with("._"))
            {
                continue;
            }
            if is_image_name(&name) {
                entries.push((archive_index, name, entry.unpacked_size));
            }
        }
        entries.sort_by(|a, b| natural_cmp(&a.1, &b.1));

        let archive_to_page = entries
            .iter()
            .enumerate()
            .map(|(page, (archive_index, _, _))| (*archive_index, page))
            .collect();
        let page_to_archive = entries
            .iter()
            .map(|(archive_index, _, _)| *archive_index)
            .collect();
        let page_sizes = entries
            .iter()
            .map(|(_, _, unpacked_size)| *unpacked_size)
            .collect();
        let temp_dir = tempfile::Builder::new()
            .prefix("flippy-viewer-rar-")
            .tempdir()
            .context("RAR 用の一時フォルダを作れません")?;
        let cache_dir = temp_dir.path().to_path_buf();
        let archive_path = path.to_path_buf();
        let (request_tx, request_rx) = channel();
        let (ready_tx, ready_rx) = sync_channel(1);

        thread::Builder::new()
            .name("rar-extract".to_owned())
            .spawn(move || {
                let _temp_dir = temp_dir;
                let archive = match unrar::Archive::new(&archive_path).open_for_processing() {
                    Ok(archive) => archive,
                    Err(error) => {
                        let _ = ready_tx.send(Err(format!("RAR を開けません: {error}")));
                        return;
                    }
                };
                if ready_tx.send(Ok(())).is_err() {
                    return;
                }
                run_rar_worker(
                    archive,
                    request_rx,
                    archive_to_page,
                    page_to_archive,
                    page_sizes,
                    archive_path,
                    cache_dir,
                );
            })
            .context("RAR 展開ワーカーを起動できません")?;

        ready_rx
            .recv()
            .context("RAR 展開ワーカーが起動しませんでした")?
            .map_err(|error| anyhow!(error))?;

        Ok(Self {
            title: path
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            entries,
            requests: request_tx,
        })
    }
}

impl PageSource for RarSource {
    fn title(&self) -> &str {
        &self.title
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn page_name(&self, index: usize) -> &str {
        self.entries
            .get(index)
            .map(|entry| entry.1.as_str())
            .unwrap_or("")
    }

    fn read_into(&self, index: usize, buf: &mut Vec<u8>) -> Result<()> {
        if index >= self.entries.len() {
            bail!("ページ範囲外: {index}");
        }
        let (reply_tx, reply_rx) = sync_channel(1);
        self.requests
            .send(RarRequest {
                page: index,
                reply: reply_tx,
            })
            .context("RAR 展開ワーカーが停止しています")?;
        // RAR は展開スレッドから Vec で届くので、使い回さずに差し替える。
        *buf = reply_rx
            .recv()
            .context("RAR 展開ワーカーから応答がありません")?
            .map_err(|error| anyhow!(error))?;
        Ok(())
    }
}

struct RarReader {
    archive: Option<RarArchive>,
    next_archive_index: usize,
    archive_to_page: HashMap<usize, usize>,
    page_to_archive: Vec<usize>,
    page_sizes: Vec<u64>,
    archive_path: PathBuf,
    cache_dir: PathBuf,
    page_errors: HashMap<usize, String>,
    cache: RarCache,
}

impl RarReader {
    fn read_page(&mut self, page: usize) -> Result<Vec<u8>> {
        let cache_path = self.cache_dir.join(format!("{page}.img"));
        if cache_path.is_file() {
            touch_rar_cache(
                page,
                self.page_sizes[page],
                &mut self.cache,
                &self.cache_dir,
            );
            return std::fs::read(&cache_path).context("展開済み画像を読めません");
        }

        if let Some(error) = self.page_errors.get(&page) {
            bail!("{error}");
        }
        let target_archive_index = *self
            .page_to_archive
            .get(page)
            .ok_or_else(|| anyhow!("RAR 内のページが見つかりません: {page}"))?;

        if target_archive_index < self.next_archive_index {
            self.archive = Some(
                unrar::Archive::new(&self.archive_path)
                    .open_for_processing()
                    .context("RAR を再度開けません")?,
            );
            self.next_archive_index = 0;
        }

        while self.next_archive_index <= target_archive_index {
            let current_index = self.next_archive_index;
            let current_archive = self
                .archive
                .take()
                .ok_or_else(|| anyhow!("RAR の読み込みが終了しています"))?;
            let Some(file) = current_archive
                .read_header()
                .context("RAR のヘッダーを読めません")?
            else {
                bail!("RAR 内のページを読み取れません: {}", page + 1);
            };

            let next_archive = if let Some(&entry_page) = self.archive_to_page.get(&current_index) {
                let destination = self.cache_dir.join(format!("{entry_page}.img"));
                if rar_image_too_large(file.entry().unpacked_size) {
                    self.page_errors.insert(
                        entry_page,
                        format!("画像が大きすぎます ({} bytes)", file.entry().unpacked_size),
                    );
                    file.skip().context("大きな画像を読み飛ばせません")?
                } else if destination.is_file() {
                    touch_rar_cache(
                        entry_page,
                        self.page_sizes[entry_page],
                        &mut self.cache,
                        &self.cache_dir,
                    );
                    file.skip().context("RAR 内のファイルを読み飛ばせません")?
                } else {
                    let next = file
                        .extract_to(&destination)
                        .with_context(|| format!("RAR 内の画像を展開できません: {entry_page}"))?;
                    touch_rar_cache(
                        entry_page,
                        self.page_sizes[entry_page],
                        &mut self.cache,
                        &self.cache_dir,
                    );
                    next
                }
            } else {
                file.skip().context("RAR 内のファイルを読み飛ばせません")?
            };
            self.archive = Some(next_archive);
            self.next_archive_index += 1;
        }

        if let Some(error) = self.page_errors.get(&page) {
            bail!("{error}");
        }
        std::fs::read(&cache_path).context("展開済み画像を読めません")
    }
}

fn run_rar_worker(
    archive: RarArchive,
    requests: Receiver<RarRequest>,
    archive_to_page: HashMap<usize, usize>,
    page_to_archive: Vec<usize>,
    page_sizes: Vec<u64>,
    archive_path: PathBuf,
    cache_dir: PathBuf,
) {
    let mut reader = RarReader {
        archive: Some(archive),
        next_archive_index: 0,
        archive_to_page,
        page_to_archive,
        page_sizes,
        archive_path,
        cache_dir,
        page_errors: HashMap::new(),
        cache: RarCache::default(),
    };

    while let Ok(request) = requests.recv() {
        let result = reader
            .read_page(request.page)
            .map_err(|error| format!("{error:#}"));
        let stopped = reader.archive.is_none();
        let _ = request.reply.send(result);
        if stopped {
            break;
        }
    }
}

#[derive(Default)]
struct RarCache {
    order: VecDeque<usize>,
    sizes: HashMap<usize, u64>,
    bytes: u64,
}

fn touch_rar_cache(page: usize, size: u64, cache: &mut RarCache, cache_dir: &Path) {
    if let Some(position) = cache.order.iter().position(|cached| *cached == page) {
        cache.order.remove(position);
    }
    if let Some(old_size) = cache.sizes.remove(&page) {
        cache.bytes -= old_size;
    }
    cache.order.push_back(page);
    cache.sizes.insert(page, size);
    cache.bytes += size;
    while cache.order.len() > RAR_CACHE_PAGES || cache.bytes > MAX_RAR_CACHE_BYTES {
        if let Some(evicted) = cache.order.pop_front() {
            if let Some(size) = cache.sizes.remove(&evicted) {
                cache.bytes -= size;
            }
            let _ = std::fs::remove_file(cache_dir.join(format!("{evicted}.img")));
        }
    }
}

fn rar_image_too_large(size: u64) -> bool {
    size > MAX_RAR_IMAGE_BYTES
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_RAR_CACHE_BYTES, MAX_RAR_IMAGE_BYTES, PageSource, RAR_CACHE_PAGES, RarCache, ZipSource,
        book_location, rar_image_too_large, touch_rar_cache,
    };
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    #[test]
    fn zip_pages_read_in_parallel_come_back_intact() -> anyhow::Result<()> {
        // Deflate と無圧縮が混ざった zip を、4 スレッドから同時に何度も読む。ZipArchive は
        // スレッドごとに取り出して使うので、読み込み位置が混ざらないこと。
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("book.cbz");
        let page = |i: usize| -> Vec<u8> {
            (0..200_000)
                .map(|j| ((i * 31 + j * 7) % 251) as u8)
                .collect()
        };
        {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&path)?);
            for i in 0..12 {
                let method = if i % 2 == 0 {
                    zip::CompressionMethod::Deflated
                } else {
                    zip::CompressionMethod::Stored
                };
                let opts = zip::write::SimpleFileOptions::default().compression_method(method);
                zip.start_file(format!("{i:03}.jpg"), opts)?;
                zip.write_all(&page(i))?;
            }
            zip.finish()?;
        }
        let source = Arc::new(ZipSource::new(&path)?);
        assert_eq!(source.len(), 12);
        let threads: Vec<_> = (0..4)
            .map(|t| {
                let source = Arc::clone(&source);
                std::thread::spawn(move || -> anyhow::Result<()> {
                    let mut buf = Vec::new();
                    for round in 0..10 {
                        let i = (t * 5 + round * 7) % 12;
                        source.read_into(i, &mut buf)?;
                        anyhow::ensure!(buf == page(i), "page {i} differs");
                    }
                    Ok(())
                })
            })
            .collect();
        for t in threads {
            t.join().map_err(|_| anyhow::anyhow!("panic"))??;
        }
        // 開いた ZipArchive はスレッドの数までしか増えない。
        let pooled = source.archives.lock().map(|a| a.len()).unwrap_or(0);
        assert!((1..=4).contains(&pooled), "{pooled}");
        Ok(())
    }

    #[test]
    fn book_location_maps_images_to_their_folder() {
        assert_eq!(
            book_location(Path::new("/books/a/002.JPG")),
            (PathBuf::from("/books/a"), Some("002.JPG".to_owned()))
        );
        assert_eq!(
            book_location(Path::new("/books/a")),
            (PathBuf::from("/books/a"), None)
        );
        assert_eq!(
            book_location(Path::new("/books/b.cbz")),
            (PathBuf::from("/books/b.cbz"), None)
        );
    }

    #[test]
    fn rar_cache_evicts_oldest_page() -> std::io::Result<()> {
        let cache_dir = tempfile::tempdir()?;
        let mut cache = RarCache::default();
        for page in 0..RAR_CACHE_PAGES {
            std::fs::write(cache_dir.path().join(format!("{page}.img")), b"page")?;
            touch_rar_cache(page, 4, &mut cache, cache_dir.path());
        }

        touch_rar_cache(0, 4, &mut cache, cache_dir.path());
        std::fs::write(
            cache_dir.path().join(format!("{RAR_CACHE_PAGES}.img")),
            b"page",
        )?;
        touch_rar_cache(RAR_CACHE_PAGES, 4, &mut cache, cache_dir.path());

        assert!(!cache_dir.path().join("1.img").exists());
        assert!(cache_dir.path().join("0.img").exists());
        assert_eq!(cache.order.len(), RAR_CACHE_PAGES);
        Ok(())
    }

    #[test]
    fn rar_cache_enforces_total_size_limit() -> std::io::Result<()> {
        let cache_dir = tempfile::tempdir()?;
        let mut cache = RarCache::default();
        for page in 0..3 {
            std::fs::write(cache_dir.path().join(format!("{page}.img")), b"page")?;
        }

        let half_limit = MAX_RAR_CACHE_BYTES / 2;
        touch_rar_cache(0, half_limit, &mut cache, cache_dir.path());
        touch_rar_cache(1, half_limit, &mut cache, cache_dir.path());
        touch_rar_cache(2, 1, &mut cache, cache_dir.path());

        assert!(!cache_dir.path().join("0.img").exists());
        assert!(cache_dir.path().join("1.img").exists());
        assert!(cache_dir.path().join("2.img").exists());
        assert!(cache.bytes <= MAX_RAR_CACHE_BYTES);
        Ok(())
    }

    #[test]
    fn rar_image_size_limit_is_inclusive() {
        assert!(!rar_image_too_large(MAX_RAR_IMAGE_BYTES));
        assert!(rar_image_too_large(MAX_RAR_IMAGE_BYTES + 1));
    }
}
