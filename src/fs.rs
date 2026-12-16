use crate::types::{FileEntry, FileType};
use anyhow::{Context, Result};
use mime_guess::from_path;
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tokio::task;

pub async fn read_dir(path: &Path, show_hidden: bool) -> Result<Vec<FileEntry>> {
    let path = path.to_path_buf();

    task::spawn_blocking(move || {
        let mut entries = Vec::new();

        for entry in fs::read_dir(&path)
            .with_context(|| format!("Failed to read dir: {}", path.display()))?
        {
            let entry = entry?;
            let file_name = entry.file_name();
            let name = file_name.to_string_lossy().to_string();

            if !show_hidden && name.starts_with('.') {
                continue;
            }

            let entry_path = entry.path();
            // One file that cannot be read should not empty the whole
            // folder. It is skipped and the rest is shown.
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let file_type = metadata.file_type();
            let size = metadata.len();
            let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let permissions = metadata.mode() & 0o777;

            let ft = if file_type.is_dir() {
                FileType::Directory
            } else if file_type.is_symlink() {
                FileType::Symlink
            } else if file_type.is_file() {
                FileType::File
            } else if FileTypeExt::is_block_device(&file_type) {
                FileType::BlockDevice
            } else if FileTypeExt::is_char_device(&file_type) {
                FileType::CharDevice
            } else if FileTypeExt::is_fifo(&file_type) {
                FileType::Fifo
            } else if FileTypeExt::is_socket(&file_type) {
                FileType::Socket
            } else {
                FileType::Unknown
            };

            let mime_type = from_path(&entry_path).first_raw().map(|s| s.to_string());

            entries.push(FileEntry {
                path: entry_path,
                name: name.clone(),
                file_type: ft,
                size,
                modified,
                permissions,
                git_status: Default::default(),
                mime_type,
                is_hidden: name.starts_with('.'),
            });
        }

        Ok(entries)
    })
    .await?
}

pub fn sort_entries(
    entries: &mut [FileEntry],
    sort_by: crate::config::SortBy,
    dirs_first: bool,
    reverse: bool,
) {
    entries.sort_by(|a, b| {
        let dir_cmp = if dirs_first {
            b.is_dir().cmp(&a.is_dir())
        } else {
            std::cmp::Ordering::Equal
        };

        if dir_cmp != std::cmp::Ordering::Equal {
            return dir_cmp;
        }

        let cmp = match sort_by {
            crate::config::SortBy::Name => natural_cmp(&a.name, &b.name),
            crate::config::SortBy::Size => a.size.cmp(&b.size),
            crate::config::SortBy::Modified => a.modified.cmp(&b.modified),
            crate::config::SortBy::Extension => a
                .extension()
                .unwrap_or("")
                .cmp(b.extension().unwrap_or(""))
                .then_with(|| natural_cmp(&a.name, &b.name)),
            crate::config::SortBy::Type => type_rank(&a.file_type, dirs_first)
                .cmp(&type_rank(&b.file_type, dirs_first))
                .then_with(|| natural_cmp(&a.name, &b.name)),
        };

        if reverse { cmp.reverse() } else { cmp }
    });
}

/// The place of a kind of file in the order of the "type" sort.
///
/// A folder comes first, then a link, then a plain file. The other kinds
/// are rare and come last. When the folders are put last, they are put
/// last here too, so the setting of the user is always the answer.
fn type_rank(file_type: &FileType, dirs_first: bool) -> u8 {
    match file_type {
        FileType::Directory => {
            if dirs_first {
                0
            } else {
                2
            }
        }
        FileType::Symlink => {
            if dirs_first {
                1
            } else {
                0
            }
        }
        FileType::File => {
            if dirs_first {
                2
            } else {
                1
            }
        }
        _ => 3,
    }
}

/// Compare two names the way a person would read them.
///
/// The digits in a name are read as a number, so "file2" comes before
/// "file10" and not after it.
pub fn natural_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    let mut a = NameChars::new(left);
    let mut b = NameChars::new(right);

    loop {
        let (Some(x), Some(y)) = (a.peek(), b.peek()) else {
            return match (a.peek(), b.peek()) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Less,
                _ => Ordering::Greater,
            };
        };

        if x.is_ascii_digit() && y.is_ascii_digit() {
            // The zeros in front of a number do not make it bigger, so
            // "02" and "2" are the same number.
            while a.peek() == Some('0') {
                a.next();
            }
            while b.peek() == Some('0') {
                b.next();
            }

            // A number with more digits is the bigger one.
            let digits_a = a.count_digits();
            let digits_b = b.count_digits();
            if digits_a != digits_b {
                return digits_a.cmp(&digits_b);
            }

            // The numbers are as long as each other, so the digits are
            // compared one by one.
            for _ in 0..digits_a {
                let (Some(da), Some(db)) = (a.next(), b.next()) else {
                    break;
                };
                if da != db {
                    return da.cmp(&db);
                }
            }
            continue;
        }

        if x != y {
            return x.cmp(&y);
        }
        a.next();
        b.next();
    }
}

/// Walks through a name and gives the characters in small letters.
#[derive(Clone)]
#[allow(clippy::type_complexity)]
struct NameChars<'a> {
    chars: std::iter::Peekable<std::iter::Map<std::str::Chars<'a>, fn(char) -> char>>,
}

impl<'a> NameChars<'a> {
    fn new(name: &'a str) -> Self {
        NameChars {
            chars: name.chars().map(lower_char as fn(char) -> char).peekable(),
        }
    }

    /// The next character, without taking it.
    fn peek(&mut self) -> Option<char> {
        self.chars.peek().copied()
    }

    /// The next character, and it is taken.
    fn next(&mut self) -> Option<char> {
        self.chars.next()
    }

    /// How many digits come next, without taking them.
    fn count_digits(&self) -> usize {
        let mut copy = self.clone();
        let mut count = 0;
        while copy
            .peek()
            .is_some_and(|character| character.is_ascii_digit())
        {
            copy.next();
            count += 1;
        }
        count
    }
}

/// A letter in small letters. Only the first letter of a letter that turns
/// into more than one is used, which happens very rarely.
fn lower_char(character: char) -> char {
    if character.is_ascii() {
        character.to_ascii_lowercase()
    } else {
        character.to_lowercase().next().unwrap_or(character)
    }
}

#[cfg(test)]
mod tests {
    use super::natural_cmp;

    #[test]
    fn a_number_is_read_as_a_number() {
        assert!(natural_cmp("file2", "file10").is_lt());
        assert!(natural_cmp("file10", "file2").is_gt());
        assert!(natural_cmp("file2", "file2").is_eq());
    }

    #[test]
    fn a_number_with_leading_zeros_stays_in_the_right_place() {
        assert!(natural_cmp("file02", "file10").is_lt());
        assert!(natural_cmp("file02", "file2").is_eq());
    }

    #[test]
    fn letters_are_compared_without_the_case() {
        assert!(natural_cmp("Apple", "banana").is_lt());
        assert!(natural_cmp("apple", "Apple").is_eq());
    }

    #[test]
    fn a_name_with_no_number_still_works() {
        assert!(natural_cmp("abc", "abd").is_lt());
        assert!(natural_cmp("abc", "abcd").is_lt());
        assert!(natural_cmp("", "a").is_lt());
    }

    #[test]
    fn a_number_of_zero_is_the_smallest_number() {
        assert!(natural_cmp("file0", "file1").is_lt());
        assert!(natural_cmp("file00", "file1").is_lt());
        assert!(natural_cmp("file0", "file0").is_eq());
        assert!(natural_cmp("file0", "file00").is_eq());
    }

    #[test]
    fn a_number_in_the_middle_of_a_name_is_read_as_a_number() {
        assert!(natural_cmp("part2of10", "part10of2").is_lt());
        assert!(natural_cmp("a1b2", "a1b10").is_lt());
    }

    #[test]
    fn a_name_that_ends_with_a_number_is_not_the_same_as_a_longer_one() {
        assert!(natural_cmp("file2", "file2a").is_lt());
        assert!(natural_cmp("file2a", "file2").is_gt());
    }
}

pub async fn get_git_status(repo_path: &Path) -> Result<Vec<(PathBuf, crate::types::GitStatus)>> {
    let repo_path = repo_path.to_path_buf();
    task::spawn_blocking(move || {
        let mut statuses = Vec::new();
        let repo = match git2::Repository::open(&repo_path) {
            Ok(r) => r,
            Err(_) => return Ok(statuses),
        };

        let mut opts = git2::StatusOptions::new();
        opts.include_untracked(true);
        opts.include_ignored(false);
        opts.include_unmodified(false);

        let statuses_list = match repo.statuses(Some(&mut opts)) {
            Ok(s) => s,
            Err(_) => return Ok(statuses),
        };

        for entry in statuses_list.iter() {
            let path = entry.path().map(|p| repo_path.join(p));
            if let Some(path) = path {
                let status = entry.status();
                let gs = if status.contains(git2::Status::INDEX_NEW) {
                    crate::types::GitStatus::Added
                } else if status.contains(git2::Status::INDEX_MODIFIED) {
                    crate::types::GitStatus::Modified
                } else if status.contains(git2::Status::INDEX_DELETED) {
                    crate::types::GitStatus::Deleted
                } else if status.contains(git2::Status::INDEX_RENAMED) {
                    crate::types::GitStatus::Renamed
                } else if status.contains(git2::Status::INDEX_TYPECHANGE) {
                    crate::types::GitStatus::Modified
                } else if status.contains(git2::Status::WT_NEW) {
                    crate::types::GitStatus::Untracked
                } else if status.contains(git2::Status::WT_MODIFIED) {
                    crate::types::GitStatus::Modified
                } else if status.contains(git2::Status::WT_DELETED) {
                    crate::types::GitStatus::Deleted
                } else if status.contains(git2::Status::WT_RENAMED) {
                    crate::types::GitStatus::Renamed
                } else if status.contains(git2::Status::WT_TYPECHANGE) {
                    crate::types::GitStatus::Modified
                } else if status.contains(git2::Status::IGNORED) {
                    crate::types::GitStatus::Ignored
                } else if status.contains(git2::Status::CONFLICTED) {
                    crate::types::GitStatus::Conflicted
                } else {
                    crate::types::GitStatus::Unmodified
                };
                statuses.push((path, gs));
            }
        }

        Ok(statuses)
    })
    .await?
}

pub fn apply_git_status(
    entries: &mut [FileEntry],
    statuses: &[(PathBuf, crate::types::GitStatus)],
) {
    for (path, gs) in statuses {
        for entry in entries.iter_mut() {
            if &entry.path == path {
                entry.git_status = *gs;
            }
        }
    }
}

pub fn find_git_root(path: &Path) -> Option<PathBuf> {
    let mut current = path.to_path_buf();
    loop {
        if current.join(".git").exists() {
            return Some(current);
        }
        if !current.pop() {
            break;
        }
    }
    None
}
