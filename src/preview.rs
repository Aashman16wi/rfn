use crate::icons::get_icon;
use crate::types::{FileEntry, FileType, PreviewContent};
use anyhow::Result;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;
use tar::Archive;
use tokio::io::AsyncReadExt;

const MAX_TEXT_LINES: usize = 200;
const MAX_ARCHIVE_ENTRIES: usize = 100;
const MAX_DIR_ENTRIES: usize = 200;
/// How much of a text file is read for the preview. The preview shows the
/// first lines, so more than this is not needed.
const MAX_TEXT_BYTES: usize = 64 * 1024;
/// How many bytes of a binary file are shown as a list of bytes.
const MAX_HEX_BYTES: usize = 8 * 1024;

pub async fn generate_preview(
    entry: &FileEntry,
    max_size: u64,
    show_images: bool,
    show_icons: bool,
    start_line: usize,
) -> Result<PreviewContent> {
    if entry.is_dir() {
        return Ok(read_dir_preview(&entry.path, show_icons).await);
    }

    if entry.size > max_size {
        return Ok(PreviewContent::text(format!(
            "File is too large to preview\n\n{} (limit: {})",
            format_size(entry.size),
            format_size(max_size)
        )));
    }

    let mime = entry.mime_type.as_deref().unwrap_or("");
    let ext = entry.extension().unwrap_or("").to_lowercase();
    let name = entry.name.to_lowercase();

    // SVG is text to the image crate, so rasterize it first.
    if show_images && (ext == "svg" || mime == "image/svg+xml") {
        if let Some(thumb) = make_thumbnail(&entry.path, ThumbKind::Svg).await {
            return Ok(PreviewContent::image(thumb));
        }
        return read_text_preview(&entry.path, start_line).await;
    }

    if show_images && is_image(mime, &ext) {
        return Ok(PreviewContent::image(entry.path.clone()));
    }

    if ext == "pdf" || mime == "application/pdf" {
        if show_images && let Some(thumb) = make_thumbnail(&entry.path, ThumbKind::Pdf).await {
            return Ok(PreviewContent::image(thumb));
        }
        return Ok(read_pdf_text(&entry.path).await);
    }

    if is_archive(&name, &ext, mime) {
        return Ok(read_archive_preview(&entry.path).await);
    }

    if is_text(mime, &ext) {
        return read_text_preview(&entry.path, start_line).await;
    }

    Ok(read_hex_preview(&entry.path).await)
}

/// The bytes of a file that cannot be shown as text.
///
/// Every row holds the place of the bytes in the file, the bytes
/// themselves and the letters behind them.
async fn read_hex_preview(path: &Path) -> PreviewContent {
    let path = path.to_path_buf();
    let bytes = tokio::task::spawn_blocking(move || {
        let Ok(mut file) = std::fs::File::open(&path) else {
            return Vec::new();
        };
        let mut bytes = Vec::with_capacity(MAX_HEX_BYTES);
        use std::io::Read;
        let _ = file
            .by_ref()
            .take(MAX_HEX_BYTES as u64)
            .read_to_end(&mut bytes);
        bytes
    })
    .await
    .unwrap_or_default();

    if bytes.is_empty() {
        return PreviewContent::binary();
    }
    PreviewContent::hex(hex_dump(&bytes))
}

/// The list of bytes of a file.
///
/// Every row has the place of the bytes in the file, the sixteen bytes
/// themselves and the letters behind them. A byte that cannot be printed
/// is shown as a dot.
pub fn hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let offset = row * 16;
        out.push_str(&format!("{offset:08x}  "));

        for index in 0..16 {
            if index == 8 {
                // A space in the middle, so the eye can find the second
                // half of the row.
                out.push(' ');
            }
            match chunk.get(index) {
                Some(byte) => out.push_str(&format!("{byte:02x} ")),
                None => out.push_str("   "),
            }
        }

        out.push_str(" |");
        for byte in chunk {
            let letter = if (0x20..0x7f).contains(byte) {
                *byte as char
            } else {
                '.'
            };
            out.push(letter);
        }
        out.push_str("|\n");
    }
    out
}

fn is_image(mime: &str, ext: &str) -> bool {
    mime.starts_with("image/")
        || matches!(
            ext,
            "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "bmp"
                | "webp"
                | "ico"
                | "avif"
                | "tiff"
                | "tif"
                | "heic"
                | "jxl"
                | "qoi"
        )
}

fn is_archive(name: &str, ext: &str, mime: &str) -> bool {
    name.ends_with(".tar.gz")
        || name.ends_with(".tar.xz")
        || name.ends_with(".tar.bz2")
        || name.ends_with(".tar.zst")
        || name.ends_with(".tar.zstd")
        || matches!(
            ext,
            "zip" | "tar" | "tgz" | "gz" | "xz" | "bz2" | "zst" | "zstd" | "7z" | "rar"
        )
        || mime.contains("zip")
        || mime.contains("gzip")
        || mime.contains("x-tar")
}

/// Is this a file that a text editor can show?
pub fn is_text(mime: &str, ext: &str) -> bool {
    mime.starts_with("text/")
        || matches!(
            mime,
            "application/json"
                | "application/xml"
                | "application/x-yaml"
                | "application/toml"
                | "application/javascript"
                | "application/x-shellscript"
        )
        || matches!(
            ext,
            "rs" | "py"
                | "js"
                | "ts"
                | "jsx"
                | "tsx"
                | "go"
                | "java"
                | "kt"
                | "cpp"
                | "cc"
                | "c"
                | "h"
                | "hpp"
                | "cs"
                | "php"
                | "rb"
                | "lua"
                | "pl"
                | "sh"
                | "bash"
                | "zsh"
                | "fish"
                | "ps1"
                | "bat"
                | "cmd"
                | "html"
                | "htm"
                | "css"
                | "scss"
                | "sass"
                | "less"
                | "xml"
                | "svg"
                | "json"
                | "yaml"
                | "yml"
                | "toml"
                | "ini"
                | "cfg"
                | "conf"
                | "md"
                | "rst"
                | "txt"
                | "log"
                | "sql"
                | "dockerfile"
                | "lock"
                | "env"
                | "gitignore"
                | "gitconfig"
        )
}

/// Read a text file for the preview.
///
/// `start_line` says which line should be the first one on the screen. It
/// is used when the user comes from a search and wants to see the place
/// where the text was found.
async fn read_text_preview(path: &Path, start_line: usize) -> Result<PreviewContent> {
    // Only the head of the file is read. The preview shows the first lines
    // only, so reading a file of ten megabytes would be wasted work.
    // When a line further down is wanted, more of the file has to be read
    // to get there.
    let limit = if start_line == 0 {
        MAX_TEXT_BYTES
    } else {
        MAX_TEXT_BYTES.saturating_mul(16)
    };
    let mut file = tokio::fs::File::open(path).await?;
    let mut bytes = Vec::with_capacity(limit);
    tokio::io::AsyncReadExt::take(&mut file, limit as u64)
        .read_to_end(&mut bytes)
        .await?;
    let complete = bytes.len() < limit;

    if bytes.iter().take(8192).any(|b| *b == 0) {
        // The file holds bytes that are not text, so it is shown as a
        // list of bytes.
        let shown = &bytes[..bytes.len().min(MAX_HEX_BYTES)];
        return Ok(PreviewContent::hex(hex_dump(shown)));
    }

    let content = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = content.lines().collect();

    // The lines before the one that is wanted are thrown away.
    if start_line > 0 {
        if start_line >= lines.len() {
            return Ok(PreviewContent::text(
                "[the line is not in the preview]".to_string(),
            ));
        }
        lines.drain(..start_line);
    }

    let truncated = lines.len() > MAX_TEXT_LINES;
    lines.truncate(MAX_TEXT_LINES);

    let mut text = lines.join("\n");
    if truncated {
        text.push_str("\n\n… truncated");
    } else if !complete {
        text.push_str("\n\n… more of the file");
    }
    if text.is_empty() {
        text.push_str("[empty file]");
    }

    Ok(PreviewContent::text(text))
}

async fn read_dir_preview(path: &Path, show_icons: bool) -> PreviewContent {
    let path = path.to_path_buf();
    let result = tokio::task::spawn_blocking(move || {
        let reader = match std::fs::read_dir(&path) {
            Ok(r) => r,
            Err(e) => return format!("Cannot read directory: {e}"),
        };

        let mut dirs: Vec<(String, String)> = Vec::new();
        let mut files: Vec<(String, String, u64)> = Vec::new();

        for entry in reader.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let file_type = match entry.file_type() {
                Ok(ft) if ft.is_dir() => FileType::Directory,
                Ok(ft) if ft.is_symlink() => FileType::Symlink,
                _ => FileType::File,
            };
            let icon = if show_icons {
                get_icon(&entry.path(), file_type, true).to_string()
            } else {
                String::new()
            };

            if file_type == FileType::Directory {
                dirs.push((icon, name));
            } else {
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                files.push((icon, name, size));
            }
        }

        dirs.sort_by_key(|(_, name)| name.to_lowercase());
        files.sort_by_key(|(_, name, _)| name.to_lowercase());

        let total = dirs.len() + files.len();
        let mut out = String::new();
        out.push_str(&format!("{total} items\n\n"));

        for (icon, name) in dirs.iter().take(MAX_DIR_ENTRIES) {
            if icon.is_empty() {
                out.push_str(&format!("▸ {name}/\n"));
            } else {
                out.push_str(&format!("{icon} {name}/\n"));
            }
        }
        for (icon, name, size) in files
            .iter()
            .take(MAX_DIR_ENTRIES.saturating_sub(dirs.len()))
        {
            if icon.is_empty() {
                out.push_str(&format!("  {name}  {}\n", format_size(*size)));
            } else {
                out.push_str(&format!("{icon} {name}  {}\n", format_size(*size)));
            }
        }

        if total > MAX_DIR_ENTRIES {
            out.push_str(&format!("\n… and {} more", total - MAX_DIR_ENTRIES));
        }

        out
    })
    .await;

    PreviewContent::text(result.unwrap_or_else(|_| "[preview unavailable]".to_string()))
}

async fn read_pdf_text(path: &Path) -> PreviewContent {
    let path = path.to_path_buf();
    let result = tokio::task::spawn_blocking(move || {
        let output = Command::new("pdftotext")
            .args(["-l", "5", "-layout"])
            .arg(&path)
            .arg("-")
            .output();

        match output {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                let mut lines: Vec<&str> = text.lines().collect();
                let truncated = lines.len() > MAX_TEXT_LINES;
                lines.truncate(MAX_TEXT_LINES);
                let mut result = lines.join("\n").trim_end().to_string();

                if result.trim().is_empty() {
                    result = "No extractable text in the first pages.".to_string();
                }
                if truncated {
                    result.push_str("\n\n… truncated (first 5 pages)");
                }
                result
            }
            _ => "[PDF preview needs poppler-utils (pdftotext)]".to_string(),
        }
    })
    .await;

    PreviewContent::text(result.unwrap_or_else(|_| "[preview unavailable]".to_string()))
}

async fn read_archive_preview(path: &Path) -> PreviewContent {
    let path = path.to_path_buf();
    let result = tokio::task::spawn_blocking(move || {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_lowercase();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();

        let mut out = String::new();

        if ext == "zip" {
            out = list_zip(&path);
        } else if name.ends_with(".tar.gz") || ext == "tgz" || ext == "gz" {
            match std::fs::File::open(&path) {
                Ok(file) => out = list_tar(flate2::read::GzDecoder::new(file)),
                Err(e) => out = format!("Cannot open archive: {e}"),
            }
        } else if name.ends_with(".tar.xz") || ext == "xz" {
            match std::fs::File::open(&path) {
                Ok(file) => out = list_tar(xz2::read::XzDecoder::new(file)),
                Err(e) => out = format!("Cannot open archive: {e}"),
            }
        } else if name.ends_with(".tar.bz2") || ext == "bz2" {
            match std::fs::File::open(&path) {
                Ok(file) => out = list_tar(bzip2::read::BzDecoder::new(file)),
                Err(e) => out = format!("Cannot open archive: {e}"),
            }
        } else if name.ends_with(".tar.zst")
            || name.ends_with(".tar.zstd")
            || ext == "zst"
            || ext == "zstd"
        {
            match std::fs::File::open(&path) {
                Ok(file) => match zstd::stream::Decoder::new(file) {
                    Ok(decoder) => out = list_tar(decoder),
                    Err(e) => out = format!("Cannot open archive: {e}"),
                },
                Err(e) => out = format!("Cannot open archive: {e}"),
            }
        } else if ext == "tar" {
            match std::fs::File::open(&path) {
                Ok(file) => out = list_tar(file),
                Err(e) => out = format!("Cannot open archive: {e}"),
            }
        } else if ext == "7z" || ext == "rar" {
            out = format!("[{} archives are not supported]", ext);
        }

        if out.trim().is_empty() {
            out = "Archive is empty".to_string();
        }
        out
    })
    .await;

    PreviewContent::text(result.unwrap_or_else(|_| "[preview unavailable]".to_string()))
}

fn list_zip(path: &Path) -> String {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => return format!("Cannot open archive: {e}"),
    };
    let mut archive = match zip::ZipArchive::new(file) {
        Ok(a) => a,
        Err(e) => return format!("Cannot read zip: {e}"),
    };

    let total = archive.len();
    let mut out = format!("{total} entries\n\n");

    for i in 0..total.min(MAX_ARCHIVE_ENTRIES) {
        match archive.by_index(i) {
            Ok(entry) => {
                let name = entry.name().to_string();
                let size = entry.size();
                out.push_str(&format!("{:>8}  {}\n", format_size(size), name));
            }
            Err(_) => continue,
        }
    }

    if total > MAX_ARCHIVE_ENTRIES {
        out.push_str(&format!("\n… and {} more", total - MAX_ARCHIVE_ENTRIES));
    }
    out
}

fn list_tar<R: std::io::Read>(reader: R) -> String {
    let mut archive = Archive::new(reader);
    let entries = match archive.entries() {
        Ok(e) => e,
        Err(e) => return format!("Cannot read tar: {e}"),
    };

    let mut out = String::new();
    for (i, entry) in entries.flatten().enumerate() {
        if i >= MAX_ARCHIVE_ENTRIES {
            out.push_str("\n… truncated");
            break;
        }
        let name = entry
            .path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "?".to_string());
        let size = entry.header().size().ok().unwrap_or(0);
        out.push_str(&format!("{:>8}  {}\n", format_size(size), name));
    }

    if out.is_empty() {
        "[not a tar archive]".to_string()
    } else {
        out
    }
}

fn format_size(size: u64) -> String {
    const UNITS: &[&str] = &["B", "K", "M", "G", "T"];
    let mut value = size as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{}{}", value as u64, UNITS[unit])
    } else {
        format!("{value:.1}{}", UNITS[unit])
    }
}

#[derive(Clone, Copy)]
enum ThumbKind {
    Svg,
    Pdf,
}

async fn make_thumbnail(path: &Path, kind: ThumbKind) -> Option<PathBuf> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || build_thumbnail(&path, kind).ok())
        .await
        .ok()
        .flatten()
}

fn thumb_target(path: &Path, kind: ThumbKind) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    if let Ok(modified) = std::fs::metadata(path).and_then(|meta| meta.modified())
        && let Ok(age) = modified.duration_since(UNIX_EPOCH)
    {
        age.as_secs().hash(&mut hasher);
    }
    let prefix = match kind {
        ThumbKind::Svg => "svg",
        ThumbKind::Pdf => "pdf",
    };
    preview_cache_dir().join(format!("{prefix}-{:016x}.png", hasher.finish()))
}

fn build_thumbnail(path: &Path, kind: ThumbKind) -> Result<PathBuf> {
    let out = thumb_target(path, kind);
    if out.exists() {
        return Ok(out);
    }
    std::fs::create_dir_all(preview_cache_dir())?;

    let status = match kind {
        ThumbKind::Svg => Command::new("rsvg-convert")
            .args(["-w", "1200"])
            .arg(path)
            .arg("-o")
            .arg(&out)
            .status()?,
        ThumbKind::Pdf => Command::new("pdftoppm")
            .args([
                "-f",
                "1",
                "-l",
                "1",
                "-singlefile",
                "-png",
                "-scale-to-x",
                "1200",
                "-scale-to-y",
                "-1",
            ])
            .arg(path)
            .arg(out.with_extension(""))
            .status()?,
    };

    if !status.success() || !out.exists() {
        anyhow::bail!("thumbnail command failed");
    }
    Ok(out)
}

/// Temporary directory for generated previews (PDF pages, SVG).
pub fn preview_cache_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("rfn-previews");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Drop thumbnails older than a week so the cache does not grow forever.
pub fn clean_preview_cache() {
    use std::time::{Duration, SystemTime};

    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(7 * 24 * 60 * 60))
        .unwrap_or(SystemTime::UNIX_EPOCH);

    let Ok(entries) = std::fs::read_dir(preview_cache_dir()) else {
        return;
    };

    for entry in entries.flatten() {
        let stale = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .map(|modified| modified < cutoff)
            .unwrap_or(false);
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
