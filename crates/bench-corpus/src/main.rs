//! Cross-platform benchmark corpus generator and PDF-to-CBZ converter for flippy-viewer.
//!
//! Subcommands:
//!   bench-corpus generate <samples_dir> [--force]
//!   bench-corpus pdf-zip-to-cbz <input.zip> <output.cbz>
//!   bench-corpus extract-decode-samples <samples_dir> <out_dir>
//!   bench-corpus verify <samples_dir> <corpus.json>

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Cursor, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use flate2::read::ZlibDecoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ColorType, ImageEncoder};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        print_usage();
        bail!("missing subcommand");
    };

    match cmd {
        "generate" => {
            let dir = args
                .get(1)
                .map(PathBuf::from)
                .ok_or_else(|| anyhow!("usage: bench-corpus generate <samples_dir> [--force]"))?;
            let force = args.iter().any(|a| a == "--force");
            cmd_generate(&dir, force)
        }
        "pdf-zip-to-cbz" => {
            let input = args.get(1).map(PathBuf::from).ok_or_else(|| {
                anyhow!("usage: bench-corpus pdf-zip-to-cbz <input.zip> <output.cbz>")
            })?;
            let output = args.get(2).map(PathBuf::from).ok_or_else(|| {
                anyhow!("usage: bench-corpus pdf-zip-to-cbz <input.zip> <output.cbz>")
            })?;
            cmd_pdf_zip_to_cbz(&input, &output)
        }
        "extract-decode-samples" => {
            let samples_dir = args.get(1).map(PathBuf::from).ok_or_else(|| {
                anyhow!("usage: bench-corpus extract-decode-samples <samples_dir> <out_dir>")
            })?;
            let out_dir = args.get(2).map(PathBuf::from).ok_or_else(|| {
                anyhow!("usage: bench-corpus extract-decode-samples <samples_dir> <out_dir>")
            })?;
            cmd_extract_decode_samples(&samples_dir, &out_dir)
        }
        "verify" => {
            let usage = || anyhow!("usage: bench-corpus verify <samples_dir> <corpus.json>");
            let samples_dir = args.get(1).map(PathBuf::from).ok_or_else(usage)?;
            let corpus = args.get(2).map(PathBuf::from).ok_or_else(usage)?;
            cmd_verify(&samples_dir, &corpus)
        }
        _ => {
            print_usage();
            bail!("unknown subcommand: {cmd}");
        }
    }
}

fn print_usage() {
    eprintln!(
        "Usage:\n  bench-corpus generate <samples_dir> [--force]\n  bench-corpus pdf-zip-to-cbz <input.zip> <output.cbz>\n  bench-corpus extract-decode-samples <samples_dir> <out_dir>\n  bench-corpus verify <samples_dir> <corpus.json>"
    );
}

// ---------------------------------------------------------------------------
// 1. Deterministic 4K / 8K synthetic CBZ generator
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum ImgFormat {
    Jpeg(u8),
    Png,
}

struct SyntheticSpec {
    filename: &'static str,
    width: u32,
    height: u32,
    pages: usize,
    format: ImgFormat,
    compression: CompressionMethod,
}

const SYNTHETIC_SPECS: &[SyntheticSpec] = &[
    SyntheticSpec {
        filename: "bench_4k_jpeg_stored.cbz",
        width: 3840,
        height: 5400,
        pages: 20,
        format: ImgFormat::Jpeg(90),
        compression: CompressionMethod::Stored,
    },
    SyntheticSpec {
        filename: "bench_4k_jpeg_deflate.cbz",
        width: 3840,
        height: 5400,
        pages: 20,
        format: ImgFormat::Jpeg(90),
        compression: CompressionMethod::Deflated,
    },
    SyntheticSpec {
        filename: "bench_4k_png_stored.cbz",
        width: 3840,
        height: 5400,
        pages: 8,
        format: ImgFormat::Png,
        compression: CompressionMethod::Stored,
    },
    SyntheticSpec {
        filename: "bench_8k_jpeg_stored.cbz",
        width: 6000,
        height: 8400,
        pages: 10,
        format: ImgFormat::Jpeg(88),
        compression: CompressionMethod::Stored,
    },
];

fn cmd_generate(samples_dir: &Path, force: bool) -> Result<()> {
    fs::create_dir_all(samples_dir)
        .with_context(|| format!("failed to create {}", samples_dir.display()))?;

    for spec in SYNTHETIC_SPECS {
        let out_path = samples_dir.join(spec.filename);
        if out_path.is_file() && !force {
            let mb = fs::metadata(&out_path)?.len() as f64 / (1024.0 * 1024.0);
            println!("skip  {} ({mb:.2} MB, already exists)", spec.filename);
            continue;
        }
        println!(
            "gen   {} ({}x{}, {} pages)...",
            spec.filename, spec.width, spec.height, spec.pages
        );
        generate_cbz(&out_path, spec)?;
        let mb = fs::metadata(&out_path)?.len() as f64 / (1024.0 * 1024.0);
        println!("done  {} ({mb:.2} MB)", spec.filename);
    }
    Ok(())
}

/// Fixed ZIP entry options so generated CBZs have identical SHA-256 hashes
/// regardless of OS (Windows vs macOS) or wall-clock time.
fn deterministic_zip_options(compression: CompressionMethod) -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(compression)
        .last_modified_time(zip::DateTime::default())
        .system(zip::System::Unix)
        .unix_permissions(0o644)
}

fn generate_cbz(path: &Path, spec: &SyntheticSpec) -> Result<()> {
    let tmp_path = path.with_extension("cbz.tmp");
    let file = File::create(&tmp_path)
        .with_context(|| format!("failed to create {}", tmp_path.display()))?;
    let mut zip = ZipWriter::new(BufWriter::new(file));
    let options = deterministic_zip_options(spec.compression);
    let ext = match spec.format {
        ImgFormat::Jpeg(_) => "jpg",
        ImgFormat::Png => "png",
    };

    let mut rgb = vec![0u8; (spec.width as usize) * (spec.height as usize) * 3];
    for page in 0..spec.pages {
        fill_comic_pattern(&mut rgb, spec.width, spec.height, (page + 1) as u32);
        let encoded = encode_image(&rgb, spec.width, spec.height, spec.format)?;
        let entry_name = format!("page_{:03}.{ext}", page + 1);
        zip.start_file(entry_name, options)?;
        zip.write_all(&encoded)?;
    }

    zip.finish()?;
    fs::rename(&tmp_path, path).with_context(|| {
        format!(
            "failed to rename {} -> {}",
            tmp_path.display(),
            path.display()
        )
    })?;
    Ok(())
}

/// Deterministic high-frequency comic-like texture (panel borders, screentone, gradients, noise)
/// so JPEG/PNG entropy and decode costs reflect realistic manga/illustration pages.
fn fill_comic_pattern(rgb: &mut [u8], width: u32, height: u32, seed: u32) {
    let mut rng = seed.wrapping_mul(2_654_435_761).wrapping_add(1_013_904_223);
    let w = width as usize;
    let h = height as usize;

    for y in 0..h {
        let row_off = y * w * 3;
        let h_border = (y % 900) < 12 || y < 80 || y > h.saturating_sub(80);
        let band = (y / 300 + seed as usize) % 5;

        for x in 0..w {
            let idx = row_off + x * 3;
            let v_border = (x % 900) < 12 || x < 80 || x > w.saturating_sub(80);
            let (r, g, b) = if h_border || v_border {
                (24u8, 24u8, 24u8)
            } else {
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                let tone: i32 = if ((x + y) & 7) == 0 || (x.abs_diff(y) & 15) == 0 {
                    180
                } else {
                    242
                };
                let grad = ((x * 255) / w) as i32;
                let wave = ((x * 7 + y * 13 + (seed as usize) * 31) & 255) as i32;
                if band == 0 {
                    (
                        ((tone + (rng & 31) as i32) & 255) as u8,
                        ((tone + ((rng >> 8) & 31) as i32) & 255) as u8,
                        ((tone + ((rng >> 16) & 31) as i32) & 255) as u8,
                    )
                } else if band == 1 {
                    (
                        ((grad ^ wave) & 255) as u8,
                        (((grad + wave) >> 1) & 255) as u8,
                        ((255 - grad + (rng & 15) as i32) & 255) as u8,
                    )
                } else {
                    let v = (tone - ((wave >> 2) & 63) + (rng & 15) as i32).clamp(0, 255);
                    (v as u8, ((v * 240) >> 8) as u8, ((v * 225) >> 8) as u8)
                }
            };
            rgb[idx] = r;
            rgb[idx + 1] = g;
            rgb[idx + 2] = b;
        }
    }
}

fn encode_image(rgb: &[u8], width: u32, height: u32, format: ImgFormat) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    match format {
        ImgFormat::Jpeg(quality) => {
            let mut enc = JpegEncoder::new_with_quality(&mut out, quality);
            enc.encode(rgb, width, height, ColorType::Rgb8.into())?;
        }
        ImgFormat::Png => {
            let enc = PngEncoder::new(Cursor::new(&mut out));
            enc.write_image(rgb, width, height, ColorType::Rgb8.into())?;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 2. Lossless PDF-in-ZIP -> CBZ extractor (for densho810.com 001bj.zip)
// ---------------------------------------------------------------------------

fn cmd_pdf_zip_to_cbz(zip_path: &Path, cbz_path: &Path) -> Result<()> {
    let file =
        File::open(zip_path).with_context(|| format!("failed to open {}", zip_path.display()))?;
    let mut archive = ZipArchive::new(BufReader::new(file))?;
    if archive.is_empty() {
        bail!("ZIP archive is empty: {}", zip_path.display());
    }

    let mut pdf_bytes = Vec::new();
    {
        let mut entry = archive.by_index(0)?;
        pdf_bytes.reserve(entry.size() as usize);
        entry.read_to_end(&mut pdf_bytes)?;
    }

    let pages = extract_pdf_jpegs(&pdf_bytes, cbz_path)?;
    let mb = fs::metadata(cbz_path)?.len() as f64 / (1024.0 * 1024.0);
    println!(
        "converted {} -> {} ({pages} JPEG pages, {mb:.2} MB)",
        zip_path.display(),
        cbz_path.display()
    );
    Ok(())
}

fn extract_pdf_jpegs(data: &[u8], cbz_path: &Path) -> Result<usize> {
    let mut obj_positions: HashMap<usize, usize> = HashMap::new();
    let mut obj_headers: HashMap<usize, String> = HashMap::new();

    // Scan top-level "<num> 0 obj" markers
    let marker = b" 0 obj";
    let mut i = 0;
    while i + marker.len() < data.len() {
        if &data[i..i + marker.len()] == marker {
            let next = data[i + marker.len()];
            if matches!(next, b'\r' | b'\n' | b' ' | b'<') {
                let mut j = i;
                while j > 0 && data[j - 1].is_ascii_digit() {
                    j -= 1;
                }
                if j < i
                    && (j == 0 || matches!(data[j - 1], b'\r' | b'\n' | b' '))
                    && let Ok(num_str) = std::str::from_utf8(&data[j..i])
                    && let Ok(obj_num) = num_str.parse::<usize>()
                {
                    let pos = i + marker.len();
                    obj_positions.insert(obj_num, pos);
                    let end = (pos + 4096).min(data.len());
                    let header = String::from_utf8_lossy(&data[pos..end]);
                    let cut = header
                        .find("stream")
                        .into_iter()
                        .chain(header.find("endobj"))
                        .min()
                        .unwrap_or(header.len());
                    obj_headers.insert(obj_num, header[..cut].to_owned());
                }
            }
        }
        i += 1;
    }

    // Decompress /Type/ObjStm compressed object streams (PDF 1.5+)
    let obj_stm_ids: Vec<usize> = obj_headers
        .iter()
        .filter(|(_, h)| has_type(h, "ObjStm"))
        .map(|(&id, _)| id)
        .collect();

    for stm_id in obj_stm_ids {
        let Some(h) = obj_headers.get(&stm_id).cloned() else {
            continue;
        };
        let (Some(n_objs), Some(first), Some(slen)) = (
            parse_direct_int(&h, "/N"),
            parse_direct_int(&h, "/First"),
            parse_direct_int(&h, "/Length"),
        ) else {
            continue;
        };
        let Some(&pos) = obj_positions.get(&stm_id) else {
            continue;
        };
        let Some(data_start) = find_stream_start(data, pos) else {
            continue;
        };
        if data_start + slen > data.len() {
            continue;
        }
        let mut dec = ZlibDecoder::new(&data[data_start..data_start + slen]);
        let mut decomp = Vec::new();
        if dec.read_to_end(&mut decomp).is_err() || first > decomp.len() {
            continue;
        }
        let header_part = String::from_utf8_lossy(&decomp[..first]);
        let nums: Vec<usize> = header_part
            .split_whitespace()
            .filter_map(|t| t.parse::<usize>().ok())
            .collect();
        let pairs: Vec<(usize, usize)> = nums
            .as_chunks::<2>()
            .0
            .iter()
            .take(n_objs)
            .map(|&[a, b]| (a, b))
            .collect();
        for (idx, &(o_num, rel_off)) in pairs.iter().enumerate() {
            let start = first + rel_off;
            let end = pairs
                .get(idx + 1)
                .map(|&(_, next_off)| first + next_off)
                .unwrap_or(decomp.len());
            if start <= end && end <= decomp.len() {
                obj_headers
                    .entry(o_num)
                    .or_insert_with(|| String::from_utf8_lossy(&decomp[start..end]).into_owned());
            }
        }
    }

    // Locate /Type/Catalog -> /Pages <id> 0 R
    let pages_root = obj_headers
        .values()
        .find(|h| has_type(h, "Catalog"))
        .and_then(|h| parse_obj_ref(h, "/Pages"))
        .ok_or_else(|| anyhow!("could not find /Pages root in PDF"))?;

    let mut page_objs = Vec::new();
    walk_pages(pages_root, &obj_headers, &mut page_objs);
    if page_objs.is_empty() {
        bail!("no pages found in PDF");
    }

    let tmp_path = cbz_path.with_extension("cbz.tmp");
    let out_file = File::create(&tmp_path)
        .with_context(|| format!("failed to create {}", tmp_path.display()))?;
    let mut zip = ZipWriter::new(BufWriter::new(out_file));
    let opts = deterministic_zip_options(CompressionMethod::Stored);

    let mut extracted = 0usize;
    for (p_idx, &page_id) in page_objs.iter().enumerate() {
        let Some(ph) = obj_headers.get(&page_id) else {
            continue;
        };
        let img_obj = find_image_ref(ph).or_else(|| {
            parse_obj_ref(ph, "/XObject")
                .and_then(|xid| obj_headers.get(&xid))
                .and_then(|xh| find_image_ref(xh))
        });
        let Some(img_id) = img_obj else {
            continue;
        };
        let Some(ih) = obj_headers.get(&img_id) else {
            continue;
        };
        if !ih.contains("/DCTDecode") {
            continue;
        }
        let stream_len = parse_direct_int(ih, "/Length").or_else(|| {
            parse_obj_ref(ih, "/Length")
                .and_then(|lid| obj_headers.get(&lid))
                .and_then(|lh| lh.trim().parse::<usize>().ok())
        });
        let (Some(slen), Some(&pos)) = (stream_len, obj_positions.get(&img_id)) else {
            continue;
        };
        let Some(data_start) = find_stream_start(data, pos) else {
            continue;
        };
        if data_start + slen > data.len() {
            continue;
        }
        let slice = &data[data_start..data_start + slen];
        if slice.len() < 2 || slice[0] != 0xFF || slice[1] != 0xD8 {
            continue;
        }
        zip.start_file(format!("{:03}.jpg", p_idx + 1), opts)?;
        zip.write_all(slice)?;
        extracted += 1;
    }

    zip.finish()?;
    fs::rename(&tmp_path, cbz_path)?;
    Ok(extracted)
}

fn walk_pages(node_id: usize, headers: &HashMap<usize, String>, out: &mut Vec<usize>) {
    let Some(h) = headers.get(&node_id) else {
        return;
    };
    if has_type(h, "Pages") {
        if let Some(kids_pos) = h.find("/Kids")
            && let Some(lb) = h[kids_pos..].find('[')
            && let Some(rb) = h[kids_pos + lb..].find(']')
        {
            let inside = &h[kids_pos + lb + 1..kids_pos + lb + rb];
            let tokens: Vec<&str> = inside.split_whitespace().collect();
            let mut k = 0;
            while k + 2 < tokens.len() {
                if tokens[k + 1] == "0"
                    && tokens[k + 2] == "R"
                    && let Ok(kid_id) = tokens[k].parse::<usize>()
                {
                    walk_pages(kid_id, headers, out);
                    k += 3;
                } else {
                    k += 1;
                }
            }
        }
    } else if has_type(h, "Page") {
        out.push(node_id);
    }
}

fn has_type(header: &str, ty: &str) -> bool {
    let mut rest = header;
    while let Some(pos) = rest.find("/Type") {
        let after = rest[pos + 5..].trim_start();
        if let Some(after_slash) = after.strip_prefix('/')
            && let Some(after_ty) = after_slash.strip_prefix(ty)
            && !after_ty.starts_with(|c: char| c.is_ascii_alphanumeric())
        {
            return true;
        }
        rest = &rest[pos + 5..];
    }
    false
}

fn parse_direct_int(header: &str, key: &str) -> Option<usize> {
    let mut rest = header;
    while let Some(pos) = rest.find(key) {
        let after = &rest[pos + key.len()..];
        if after.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            rest = after;
            continue;
        }
        let tokens: Vec<&str> = after.split_whitespace().take(3).collect();
        if let Some(first) = tokens.first() {
            let digits: String = first.chars().take_while(|c| c.is_ascii_digit()).collect();
            let is_ref =
                tokens.get(1) == Some(&"0") && tokens.get(2).is_some_and(|t| t.starts_with('R'));
            if !digits.is_empty() && !is_ref {
                return digits.parse::<usize>().ok();
            }
        }
        rest = after;
    }
    None
}

fn parse_obj_ref(header: &str, key: &str) -> Option<usize> {
    let mut rest = header;
    while let Some(pos) = rest.find(key) {
        let after = &rest[pos + key.len()..];
        if after.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            rest = after;
            continue;
        }
        let tokens: Vec<&str> = after.split_whitespace().take(3).collect();
        if tokens.len() == 3
            && tokens[1] == "0"
            && tokens[2].starts_with('R')
            && let Ok(id) = tokens[0].parse::<usize>()
        {
            return Some(id);
        }
        rest = after;
    }
    None
}

fn find_image_ref(header: &str) -> Option<usize> {
    let mut rest = header;
    while let Some(pos) = rest.find("/Im") {
        let after = &rest[pos + 3..];
        let digits_len = after.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits_len > 0 {
            let tokens: Vec<&str> = after[digits_len..].split_whitespace().take(3).collect();
            if tokens.len() == 3
                && tokens[1] == "0"
                && tokens[2].starts_with('R')
                && let Ok(id) = tokens[0].parse::<usize>()
            {
                return Some(id);
            }
        }
        rest = &rest[pos + 3..];
    }
    None
}

fn find_stream_start(data: &[u8], obj_pos: usize) -> Option<usize> {
    let end = (obj_pos + 4096).min(data.len());
    let chunk = String::from_utf8_lossy(&data[obj_pos..end]);
    let s_idx = chunk.find("stream")?;
    let mut start = obj_pos + s_idx + 6;
    if data.get(start) == Some(&b'\r') && data.get(start + 1) == Some(&b'\n') {
        start += 2;
    } else if matches!(data.get(start), Some(b'\r' | b'\n')) {
        start += 1;
    }
    Some(start)
}

// ---------------------------------------------------------------------------
// 3. Extract 1 representative image per CBZ for `decode_samples`
// ---------------------------------------------------------------------------

const DECODE_SAMPLE_MAP: &[(&str, &str)] = &[
    ("peppercarrot_episode06.cbz", "01_peppercarrot_ep06.jpg"),
    ("blackjack_ni_yoroshiku_01.cbz", "02_bj01_1414x2000.jpg"),
    ("bench_4k_jpeg_stored.cbz", "03_4k_3840x5400.jpg"),
    ("bench_4k_png_stored.cbz", "04_4k_3840x5400.png"),
    ("bench_8k_jpeg_stored.cbz", "05_8k_6000x8400.jpg"),
];

fn cmd_extract_decode_samples(samples_dir: &Path, out_dir: &Path) -> Result<()> {
    fs::create_dir_all(out_dir)
        .with_context(|| format!("failed to create {}", out_dir.display()))?;

    for &(cbz_name, out_name) in DECODE_SAMPLE_MAP {
        let cbz_path = samples_dir.join(cbz_name);
        if !cbz_path.is_file() {
            eprintln!("warn  missing {}, skipping {out_name}", cbz_path.display());
            continue;
        }
        let file = File::open(&cbz_path)?;
        let mut archive = ZipArchive::new(BufReader::new(file))?;
        let mut extracted = false;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            let name_lower = entry.name().to_ascii_lowercase();
            let is_img = name_lower.ends_with(".jpg")
                || name_lower.ends_with(".jpeg")
                || name_lower.ends_with(".png");
            if is_img && entry.size() > 10_000 {
                let mut buf = Vec::with_capacity(entry.size() as usize);
                entry.read_to_end(&mut buf)?;
                let dest = out_dir.join(out_name);
                fs::write(&dest, &buf)?;
                println!(
                    "out   {} ({:.1} KB)",
                    dest.display(),
                    buf.len() as f64 / 1024.0
                );
                extracted = true;
                break;
            }
        }
        if !extracted {
            eprintln!("warn  no image >10KB found in {cbz_name}");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 4. Verify the corpus against the SHA-256 values in corpus.json
// ---------------------------------------------------------------------------

/// corpus.json の sha256 とファイルを照合する。合成の本や抽出した画像が合わなければ、生成ツールの版が
/// 違うので、ほかの環境の計測結果とは比べられない（エラーで終わる）。ダウンロードする本が無いのは
/// `--skip-downloads` のときなので、警告だけにする。
fn cmd_verify(samples_dir: &Path, corpus: &Path) -> Result<()> {
    use sha2::{Digest, Sha256};

    let text = fs::read_to_string(corpus)
        .with_context(|| format!("failed to read {}", corpus.display()))?;
    let json: serde_json::Value = serde_json::from_str(&text).context("invalid corpus.json")?;
    let sections = [
        ("downloads", samples_dir.to_path_buf(), false),
        ("synthetic", samples_dir.to_path_buf(), true),
        ("decode_samples", samples_dir.join("decode_imgs"), true),
    ];

    let mut mismatches = 0;
    for (section, dir, required) in sections {
        let entries = json[section].as_array().cloned().unwrap_or_default();
        for entry in entries {
            let (Some(name), Some(expected)) =
                (entry["filename"].as_str(), entry["sha256"].as_str())
            else {
                continue;
            };
            let path = dir.join(name);
            let Ok(mut file) = File::open(&path) else {
                if required {
                    println!("MISSING  {section}/{name}");
                    mismatches += 1;
                } else {
                    println!("skip     {section}/{name} (not downloaded)");
                }
                continue;
            };
            let mut hasher = Sha256::new();
            let mut chunk = vec![0u8; 1 << 20];
            loop {
                let n = file.read(&mut chunk)?;
                if n == 0 {
                    break;
                }
                hasher.update(&chunk[..n]);
            }
            let actual: String = hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            if actual == expected {
                println!("ok       {section}/{name}");
            } else {
                println!(
                    "MISMATCH {section}/{name}\n         expected {expected}\n         actual   {actual}"
                );
                mismatches += 1;
            }
        }
    }
    if mismatches > 0 {
        bail!(
            "{mismatches} file(s) differ from corpus.json: results are not comparable with reports made from the recorded corpus"
        );
    }
    Ok(())
}
