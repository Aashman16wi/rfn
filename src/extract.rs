//! Unpacking archives into a new folder.
//!
//! The rules that are kept here:
//!
//! * The content of an archive never lands in the place the archive is. It
//!   goes into a new folder next to it, so nothing that is already there is
//!   touched.
//! * A folder that is already there is never filled up. The user is told,
//!   so nothing of theirs is thrown away.
//! * A path inside the archive may not leave the new folder. An archive
//!   with a path like `../../etc/passwd` is refused.

use std::fs::File;
use std::path::{Path, PathBuf};

/// The kind of archive a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Zip,
    Tar,
    TarGz,
    TarXz,
    TarBz2,
    TarZst,
}

/// What kind of archive is this file?
///
/// A file that is not an archive that can be unpacked gives nothing.
pub fn kind_of(path: &Path) -> Option<Kind> {
    let name = path.file_name()?.to_str()?.to_lowercase();
    if name.ends_with(".zip") {
        Some(Kind::Zip)
    } else if name.ends_with(".tar") {
        Some(Kind::Tar)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Some(Kind::TarGz)
    } else if name.ends_with(".tar.xz") || name.ends_with(".txz") {
        Some(Kind::TarXz)
    } else if name.ends_with(".tar.bz2") || name.ends_with(".tbz2") {
        Some(Kind::TarBz2)
    } else if name.ends_with(".tar.zst") || name.ends_with(".tar.zstd") || name.ends_with(".tzst") {
        Some(Kind::TarZst)
    } else {
        None
    }
}

/// The folder the content of the archive goes into.
///
/// The name of the archive without its ending, next to the archive itself.
/// `photos.tar.gz` becomes `photos` in the same folder.
pub fn target_for(archive: &Path) -> Option<PathBuf> {
    let name = archive.file_name()?.to_str()?;
    let suffix = suffix_len(name);
    let stem = &name[..name.len() - suffix];
    let stem = if stem.is_empty() { "archive" } else { stem };
    Some(archive.parent().unwrap_or(Path::new(".")).join(stem))
}

/// How many characters the ending of the name has.
///
/// Only the letters of the name are made lower, so the length of the name
/// stays the same. That keeps the cut on the edge of a character, even for
/// a name with letters outside of ASCII.
fn suffix_len(name: &str) -> usize {
    let lower = name.to_ascii_lowercase();
    // The longest endings come first, so `.tar.gz` is not read as `.gz`.
    for suffix in [
        ".tar.gz",
        ".tar.xz",
        ".tar.bz2",
        ".tar.zstd",
        ".tar.zst",
        ".tgz",
        ".txz",
        ".tbz2",
        ".tzst",
        ".zip",
        ".tar",
    ] {
        if lower.ends_with(suffix) {
            return suffix.len();
        }
    }
    0
}

/// Unpack the archive into a new folder.
///
/// The folder that is made is given back, so the user can go there.
pub fn extract(archive: &Path) -> Result<PathBuf, String> {
    let kind = kind_of(archive)
        .ok_or_else(|| "this is not an archive that can be unpacked".to_string())?;
    let target = target_for(archive).ok_or_else(|| "the archive has no name".to_string())?;

    // A folder that is already there is never filled up. Nothing of the
    // user is touched without being asked.
    if target.exists() {
        return Err(format!(
            "{} is already there — move it or take it away first",
            target.display()
        ));
    }

    std::fs::create_dir_all(&target)
        .map_err(|error| format!("cannot make {}: {error}", target.display()))?;

    let result = match kind {
        Kind::Zip => extract_zip(archive, &target),
        Kind::Tar => extract_tar(archive, &target),
        Kind::TarGz => {
            let file = open(archive)?;
            extract_tar_reader(flate2::read::GzDecoder::new(file), &target)
        }
        Kind::TarXz => {
            let file = open(archive)?;
            extract_tar_reader(xz2::read::XzDecoder::new(file), &target)
        }
        Kind::TarBz2 => {
            let file = open(archive)?;
            extract_tar_reader(bzip2::read::BzDecoder::new(file), &target)
        }
        Kind::TarZst => {
            let file = open(archive)?;
            match zstd::stream::Decoder::new(file) {
                Ok(decoder) => extract_tar_reader(decoder, &target),
                Err(error) => Err(format!("cannot read the archive: {error}")),
            }
        }
    };

    if let Err(error) = result {
        // A half unpacked archive is not left behind.
        let _ = std::fs::remove_dir_all(&target);
        return Err(error);
    }

    Ok(target)
}

fn open(path: &Path) -> Result<File, String> {
    File::open(path).map_err(|error| format!("cannot open {}: {error}", path.display()))
}

/// Unpack a tar archive that is not compressed.
fn extract_tar(archive: &Path, target: &Path) -> Result<(), String> {
    let file = open(archive)?;
    extract_tar_reader(file, target)
}

/// Unpack a tar archive that is read from any reader.
///
/// The tar crate refuses paths that leave the folder, so an archive with a
/// path like `../../etc/passwd` cannot write outside of it.
fn extract_tar_reader<R: std::io::Read>(reader: R, target: &Path) -> Result<(), String> {
    let mut archive = tar::Archive::new(reader);
    archive
        .unpack(target)
        .map_err(|error| format!("cannot unpack the archive: {error}"))
}

/// Unpack a zip archive.
fn extract_zip(archive: &Path, target: &Path) -> Result<(), String> {
    let file = open(archive)?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|error| format!("cannot read the zip archive: {error}"))?;

    for index in 0..zip.len() {
        let mut entry = zip
            .by_index(index)
            .map_err(|error| format!("cannot read entry {index} of the zip archive: {error}"))?;

        // A path that leaves the folder is refused. The name of the entry
        // is never used as it is.
        let Some(relative) = entry.enclosed_name() else {
            return Err(format!(
                "the archive holds a path that leaves the folder: {}",
                entry.name()
            ));
        };
        let out = target.join(relative);

        if entry.is_dir() {
            std::fs::create_dir_all(&out)
                .map_err(|error| format!("cannot make {}: {error}", out.display()))?;
            continue;
        }

        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot make {}: {error}", parent.display()))?;
        }

        let mut output = std::fs::File::create(&out)
            .map_err(|error| format!("cannot make {}: {error}", out.display()))?;
        std::io::copy(&mut entry, &mut output)
            .map_err(|error| format!("cannot write {}: {error}", out.display()))?;

        // The rights of the file inside the archive are kept, when the
        // archive says what they are.
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kind_of_an_archive_is_found() {
        assert_eq!(kind_of(Path::new("/tmp/a.zip")), Some(Kind::Zip));
        assert_eq!(kind_of(Path::new("/tmp/a.tar")), Some(Kind::Tar));
        assert_eq!(kind_of(Path::new("/tmp/a.tar.gz")), Some(Kind::TarGz));
        assert_eq!(kind_of(Path::new("/tmp/a.tgz")), Some(Kind::TarGz));
        assert_eq!(kind_of(Path::new("/tmp/a.tar.xz")), Some(Kind::TarXz));
        assert_eq!(kind_of(Path::new("/tmp/a.tar.bz2")), Some(Kind::TarBz2));
        assert_eq!(kind_of(Path::new("/tmp/a.tar.zst")), Some(Kind::TarZst));
        assert_eq!(kind_of(Path::new("/tmp/a.txt")), None);
        assert_eq!(kind_of(Path::new("/tmp/a.7z")), None);
    }

    #[test]
    fn the_folder_of_the_content_is_next_to_the_archive() {
        assert_eq!(
            target_for(Path::new("/tmp/photos.tar.gz")),
            Some(PathBuf::from("/tmp/photos"))
        );
        assert_eq!(
            target_for(Path::new("/tmp/photos.zip")),
            Some(PathBuf::from("/tmp/photos"))
        );
        assert_eq!(
            target_for(Path::new("/tmp/photos.tar")),
            Some(PathBuf::from("/tmp/photos"))
        );
    }

    #[test]
    fn the_ending_of_the_name_is_counted_in_full() {
        assert_eq!(suffix_len("photos.tar.gz"), ".tar.gz".len());
        assert_eq!(suffix_len("photos.zip"), ".zip".len());
        assert_eq!(suffix_len("photos"), 0);
    }

    #[test]
    fn a_file_that_is_not_an_archive_is_not_unpacked() {
        let error = extract(Path::new("/tmp/opencode/not-an-archive.txt"));
        assert!(error.is_err());
    }
}
