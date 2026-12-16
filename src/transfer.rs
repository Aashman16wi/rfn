//! Copying and moving files without losing anything.
//!
//! The rules that are kept here:
//!
//! * A symlink is copied as a symlink. It is never followed, so a link
//!   that points back into the tree cannot make the copy run forever.
//! * Two folders are merged. The other content of the destination folder
//!   is not thrown away.
//! * A folder cannot be copied into itself. The copy would walk into the
//!   folder it is writing and never end.
//! * A file is copied to a scratch name first. A copy that fails halfway
//!   can therefore never destroy the file it replaces.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

/// The result of one step of a transfer.
pub type TransferResult = std::result::Result<(), String>;

/// One thing that has to be copied.
enum Job {
    Folder { src: PathBuf, dst: PathBuf },
    File { src: PathBuf, dst: PathBuf },
    Link { src: PathBuf, dst: PathBuf },
}

/// The real path of a path that may not exist yet.
fn real_path(path: &Path) -> PathBuf {
    if let Ok(real) = path.canonicalize() {
        return real;
    }

    // The path itself may not exist. The folder that holds it usually
    // does, so the name is put behind the real path of the parent.
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => match parent.canonicalize() {
            Ok(real) => real.join(name),
            Err(_) => path.to_path_buf(),
        },
        _ => path.to_path_buf(),
    }
}

/// True when `inner` is the same path as `outer` or lies inside it.
pub fn is_inside(inner: &Path, outer: &Path) -> bool {
    let inner = real_path(inner);
    let outer = real_path(outer);
    inner.starts_with(&outer)
}

/// Check that a transfer cannot destroy the files it works on.
///
/// * Copying a folder into itself would copy the copy again and again.
/// * Putting a folder over one of its own parents would throw the
///   source away.
pub fn check_transfer(src: &Path, dst: &Path) -> TransferResult {
    if src == dst {
        return Err("source and destination are the same file".to_string());
    }
    if is_inside(dst, src) {
        return Err(format!("cannot put {} inside itself", src.display()));
    }
    if is_inside(src, dst) {
        return Err(format!(
            "cannot put {} over a folder that holds it",
            src.display()
        ));
    }
    Ok(())
}

/// Copy a file, a folder or a symlink and tell how much is done.
///
/// The callback is told how many bytes are done and how many bytes the
/// whole job has. It is called with (0, total) before the first byte is
/// copied, so the size of the job is known right away.
pub async fn copy_path_with_progress<F>(
    src: &Path,
    dst: &Path,
    on_progress: &mut F,
) -> TransferResult
where
    F: FnMut(u64, u64) + Send,
{
    // The guard belongs here and not only in the layer that starts the
    // transfer. A folder that is copied into itself would copy the copy
    // again and again.
    check_transfer(src, dst)?;

    let total = size_of(src).await;
    on_progress(0, total);

    let job = job_for(src, dst).await?;
    run_jobs(vec![job], false, total, on_progress).await
}

/// Copy the content of `src` into the folder `dst` and tell how much is done.
///
/// Files that are not in the way are added. Files that are in the way are
/// replaced. Folders are merged, so the other content of the folder stays.
pub async fn merge_dir_with_progress<F>(
    src: &Path,
    dst: &Path,
    on_progress: &mut F,
) -> TransferResult
where
    F: FnMut(u64, u64) + Send,
{
    check_transfer(src, dst)?;

    let total = size_of(src).await;
    on_progress(0, total);

    let job = job_for(src, dst).await?;
    run_jobs(vec![job], true, total, on_progress).await
}

/// How many bytes a path holds.
///
/// A folder is measured by the files inside it. A link is not followed, so
/// a link that points back into the tree cannot make this run forever.
async fn size_of(path: &Path) -> u64 {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            return 0;
        };
        if meta.file_type().is_symlink() {
            return 0;
        }
        if meta.is_file() {
            return meta.len();
        }
        if !meta.is_dir() {
            return 0;
        }
        let mut total = 0;
        let Ok(entries) = std::fs::read_dir(&path) else {
            return 0;
        };
        for entry in entries.flatten() {
            total += size_of_blocking(&entry.path());
        }
        total
    })
    .await
    .unwrap_or(0)
}

/// The size of a path, without waiting.
fn size_of_blocking(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let mut total = 0;
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    for entry in entries.flatten() {
        total += size_of_blocking(&entry.path());
    }
    total
}

/// What has to be done with one path.
async fn job_for(src: &Path, dst: &Path) -> Result<Job, String> {
    let meta = tokio::fs::symlink_metadata(src)
        .await
        .map_err(|error| format!("cannot read {}: {error}", src.display()))?;

    if meta.file_type().is_symlink() {
        Ok(Job::Link {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
        })
    } else if meta.is_dir() {
        Ok(Job::Folder {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
        })
    } else if meta.is_file() {
        Ok(Job::File {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
        })
    } else {
        Err(format!(
            "{} is not a normal file and cannot be copied",
            src.display()
        ))
    }
}

/// Do the work. The jobs are kept in a list, so a deep folder does not
/// need a deep stack.
async fn run_jobs<F>(jobs: Vec<Job>, merge: bool, total: u64, on_progress: &mut F) -> TransferResult
where
    F: FnMut(u64, u64) + Send,
{
    let mut queue: VecDeque<Job> = jobs.into();
    let mut done = 0u64;

    while let Some(job) = queue.pop_front() {
        match job {
            Job::Folder { src, dst } => {
                let existing = tokio::fs::symlink_metadata(&dst).await.ok();

                match existing {
                    // The folder is already there, so it is filled up
                    // instead of being made again.
                    Some(meta) if meta.is_dir() => {
                        if !merge {
                            remove_path(&dst).await.map_err(|error| {
                                format!("cannot replace {}: {error}", dst.display())
                            })?;
                            make_folder(&src, &dst).await?;
                        }
                    }
                    // A file is in the way of a folder, so the file goes.
                    Some(_) => {
                        remove_path(&dst).await.map_err(|error| {
                            format!("cannot replace {}: {error}", dst.display())
                        })?;
                        make_folder(&src, &dst).await?;
                    }
                    None => make_folder(&src, &dst).await?,
                }

                let mut entries = tokio::fs::read_dir(&src)
                    .await
                    .map_err(|error| format!("cannot read {}: {error}", src.display()))?;

                while let Some(entry) = entries
                    .next_entry()
                    .await
                    .map_err(|error| format!("cannot read {}: {error}", src.display()))?
                {
                    let child_src = entry.path();
                    let child_dst = dst.join(entry.file_name());
                    queue.push_back(job_for(&child_src, &child_dst).await?);
                }
            }
            Job::File { src, dst } => {
                // A folder is in the way of a file. The folder is not
                // thrown away, because a folder can hold a whole tree.
                if let Ok(meta) = tokio::fs::symlink_metadata(&dst).await
                    && meta.is_dir()
                {
                    return Err(format!("a folder is in the way of {}", dst.display()));
                }
                copy_file(&src, &dst, &mut done, total, on_progress).await?;
            }
            Job::Link { src, dst } => {
                // A link takes the place of whatever is in the way.
                if tokio::fs::symlink_metadata(&dst).await.is_ok() {
                    remove_path(&dst)
                        .await
                        .map_err(|error| format!("cannot replace {}: {error}", dst.display()))?;
                }
                copy_link(&src, &dst).await?;
            }
        }
    }

    Ok(())
}

/// Make a folder and give it the permissions of the original.
async fn make_folder(src: &Path, dst: &Path) -> TransferResult {
    tokio::fs::create_dir_all(dst)
        .await
        .map_err(|error| format!("cannot make the folder {}: {error}", dst.display()))?;

    // The new folder gets the permissions of the original right away, so
    // a private folder does not lie open while it is filled.
    if let Ok(meta) = tokio::fs::metadata(src).await {
        let _ = tokio::fs::set_permissions(dst, meta.permissions()).await;
    }

    Ok(())
}

/// Make a link that points at the same place as the original one.
///
/// A link with a relative target stays relative, so it still points at the
/// same file when it is copied to another place.
async fn copy_link(src: &Path, dst: &Path) -> TransferResult {
    let target = tokio::fs::read_link(src)
        .await
        .map_err(|error| format!("cannot read the link {}: {error}", src.display()))?;

    std::os::unix::fs::symlink(&target, dst)
        .map_err(|error| format!("cannot make the link {}: {error}", dst.display()))
}

/// Copy one file. The copy is made under a scratch name first, so a copy
/// that fails halfway cannot destroy the file it replaces.
///
/// The file is copied in pieces, so the progress is real and not only a
/// jump from nothing to everything.
async fn copy_file<F>(
    src: &Path,
    dst: &Path,
    done: &mut u64,
    total: u64,
    on_progress: &mut F,
) -> TransferResult
where
    F: FnMut(u64, u64) + Send,
{
    let temp = scratch_name(dst);

    if let Err(error) = copy_stream(src, &temp, done, total, on_progress).await {
        let _ = remove_path(&temp).await;
        return Err(error);
    }

    // The copy keeps the permissions of the original.
    if let Ok(meta) = tokio::fs::metadata(src).await {
        let _ = tokio::fs::set_permissions(&temp, meta.permissions()).await;
    }

    if let Err(error) = tokio::fs::rename(&temp, dst).await {
        let _ = remove_path(&temp).await;
        return Err(format!("cannot put {} in place: {error}", dst.display()));
    }
    Ok(())
}

/// Copy the bytes of one file into another one and tell how far it is.
async fn copy_stream<F>(
    src: &Path,
    temp: &Path,
    done: &mut u64,
    total: u64,
    on_progress: &mut F,
) -> TransferResult
where
    F: FnMut(u64, u64) + Send,
{
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut input = tokio::fs::File::open(src)
        .await
        .map_err(|error| format!("cannot read {}: {error}", src.display()))?;
    let mut output = tokio::fs::File::create(temp)
        .await
        .map_err(|error| format!("cannot write {}: {error}", temp.display()))?;

    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = input
            .read(&mut buffer)
            .await
            .map_err(|error| format!("cannot read {}: {error}", src.display()))?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buffer[..read])
            .await
            .map_err(|error| format!("cannot write {}: {error}", temp.display()))?;
        *done += read as u64;
        on_progress(*done, total);
    }

    output
        .flush()
        .await
        .map_err(|error| format!("cannot write {}: {error}", temp.display()))?;
    Ok(())
}

/// Remove a file, a folder or a symlink (symlinks are never followed).
pub async fn remove_path(path: &Path) -> std::io::Result<()> {
    let meta = tokio::fs::symlink_metadata(path).await?;
    if meta.is_dir() {
        tokio::fs::remove_dir_all(path).await
    } else {
        tokio::fs::remove_file(path).await
    }
}

/// A scratch name next to the destination, used while a copy is in flight.
pub fn scratch_name(dst: &Path) -> PathBuf {
    let name = dst
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "task".to_string());
    let temp_name = format!(".{name}.rfn-part");
    match dst.parent() {
        Some(parent) => parent.join(temp_name),
        None => PathBuf::from(temp_name),
    }
}

#[cfg(test)]
mod tests {
    use super::{check_transfer, copy_path_with_progress, is_inside, merge_dir_with_progress};
    use std::path::{Path, PathBuf};

    /// A copy that does not tell anything about the progress.
    async fn copy_path(src: &Path, dst: &Path) -> super::TransferResult {
        let mut no_progress = |_: u64, _: u64| {};
        copy_path_with_progress(src, dst, &mut no_progress).await
    }

    /// A merge that does not tell anything about the progress.
    async fn merge_dir(src: &Path, dst: &Path) -> super::TransferResult {
        let mut no_progress = |_: u64, _: u64| {};
        merge_dir_with_progress(src, dst, &mut no_progress).await
    }

    /// A fresh folder for one test.
    fn test_folder(name: &str) -> PathBuf {
        let path = PathBuf::from("/tmp/opencode/rfn-transfer-tests").join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the test folder can be made");
        path
    }

    #[tokio::test]
    async fn a_link_stays_a_link() {
        let base = test_folder("link");
        let source = base.join("source.txt");
        std::fs::write(&source, "hello").unwrap();
        let link = base.join("link.txt");
        std::os::unix::fs::symlink("source.txt", &link).unwrap();

        let target = base.join("copy.txt");
        copy_path(&link, &target)
            .await
            .expect("the link can be copied");

        let meta = std::fs::symlink_metadata(&target).unwrap();
        assert!(meta.file_type().is_symlink(), "the copy is still a link");
        assert_eq!(
            std::fs::read_link(&target).unwrap(),
            PathBuf::from("source.txt"),
            "the link points at the same place"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "hello");
    }

    #[tokio::test]
    async fn a_link_to_a_folder_stays_a_link() {
        let base = test_folder("link-folder");
        let folder = base.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink("folder", &link).unwrap();

        let target = base.join("copy");
        copy_path(&link, &target)
            .await
            .expect("the link can be copied");

        let meta = std::fs::symlink_metadata(&target).unwrap();
        assert!(meta.file_type().is_symlink(), "the copy is still a link");
    }

    #[tokio::test]
    async fn a_folder_cannot_be_copied_into_itself() {
        let base = test_folder("into-itself");
        let folder = base.join("folder");
        std::fs::create_dir_all(folder.join("inner")).unwrap();
        std::fs::write(folder.join("inner/file.txt"), "hello").unwrap();

        // The place a copy would go to when the folder is pasted into
        // itself.
        let scratch = super::scratch_name(&folder.join("inner"));
        let error = copy_path(&folder, &scratch).await;

        assert!(error.is_err(), "the copy is stopped");
        assert!(
            !scratch.exists(),
            "no folder is made inside the folder that is copied"
        );
    }

    #[tokio::test]
    async fn two_folders_are_merged_and_nothing_is_lost() {
        let base = test_folder("merge");
        let source = base.join("source");
        std::fs::create_dir_all(source.join("inner")).unwrap();
        std::fs::write(source.join("inner/new.txt"), "new").unwrap();
        std::fs::write(source.join("same.txt"), "from source").unwrap();

        let target = base.join("target");
        std::fs::create_dir_all(target.join("inner")).unwrap();
        std::fs::write(target.join("inner/old.txt"), "old").unwrap();
        std::fs::write(target.join("same.txt"), "from target").unwrap();

        merge_dir(&source, &target)
            .await
            .expect("the folders are merged");

        assert_eq!(
            std::fs::read_to_string(target.join("inner/old.txt")).unwrap(),
            "old",
            "the file that was only in the target is still there"
        );
        assert_eq!(
            std::fs::read_to_string(target.join("inner/new.txt")).unwrap(),
            "new",
            "the file that was only in the source is there now"
        );
        assert_eq!(
            std::fs::read_to_string(target.join("same.txt")).unwrap(),
            "from source",
            "the file that was in the way was replaced"
        );
    }

    #[tokio::test]
    async fn a_folder_is_not_thrown_away_for_a_file() {
        let base = test_folder("file-over-folder");

        // A file called report.txt in one place and a folder with the same
        // name in another place.
        let source_folder = base.join("source");
        std::fs::create_dir_all(&source_folder).unwrap();
        let source = source_folder.join("report.txt");
        std::fs::write(&source, "the file").unwrap();

        let target_folder = base.join("target");
        std::fs::create_dir_all(&target_folder).unwrap();
        let target = target_folder.join("report.txt");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("inside.txt"), "keep me").unwrap();

        let error = copy_path(&source, &target).await;

        assert!(error.is_err(), "the copy is refused");
        assert!(
            target.join("inside.txt").exists(),
            "the file inside the folder is still there"
        );
    }

    #[test]
    fn a_folder_is_inside_itself() {
        assert!(is_inside(
            Path::new("/tmp/opencode/a"),
            Path::new("/tmp/opencode/a")
        ));
        assert!(is_inside(
            Path::new("/tmp/opencode/a/b"),
            Path::new("/tmp/opencode/a")
        ));
    }

    #[test]
    fn a_folder_is_not_inside_its_brother() {
        assert!(!is_inside(
            Path::new("/tmp/opencode/ab"),
            Path::new("/tmp/opencode/a")
        ));
    }

    #[test]
    fn a_folder_cannot_be_put_inside_itself() {
        let error = check_transfer(Path::new("/tmp/opencode/a"), Path::new("/tmp/opencode/a/b"));
        assert!(error.is_err());
    }

    #[test]
    fn a_folder_cannot_be_put_over_its_own_parent() {
        let error = check_transfer(Path::new("/tmp/opencode/a/b"), Path::new("/tmp/opencode/a"));
        assert!(error.is_err());
    }

    #[test]
    fn two_different_places_are_fine() {
        let error = check_transfer(Path::new("/tmp/opencode/a"), Path::new("/tmp/opencode/b"));
        assert!(error.is_ok());
    }

    #[tokio::test]
    async fn the_progress_tells_how_much_is_done() {
        let base = test_folder("progress");
        let source = base.join("source.bin");
        // A file that is bigger than one piece, so the progress is told
        // more than once.
        let content = vec![7u8; 700 * 1024];
        std::fs::write(&source, &content).unwrap();

        let target = base.join("copy.bin");
        let mut last = (0u64, 0u64);
        let mut calls = 0;
        {
            let mut report = |done: u64, total: u64| {
                calls += 1;
                last = (done, total);
            };
            copy_path_with_progress(&source, &target, &mut report)
                .await
                .expect("the file can be copied");
        }

        assert!(calls > 1, "the progress is told more than once");
        assert_eq!(last.0, content.len() as u64, "all the bytes are done");
        assert_eq!(last.1, content.len() as u64, "the size of the job is right");
        assert_eq!(
            std::fs::read(&target).unwrap().len(),
            content.len(),
            "the copy holds every byte"
        );
    }

    #[tokio::test]
    async fn the_progress_of_a_folder_counts_every_file() {
        let base = test_folder("progress-folder");
        let source = base.join("source");
        std::fs::create_dir_all(source.join("inner")).unwrap();
        std::fs::write(source.join("one.txt"), vec![1u8; 1000]).unwrap();
        std::fs::write(source.join("inner/two.txt"), vec![2u8; 2000]).unwrap();

        let target = base.join("copy");
        let mut total = 0;
        {
            let mut report = |_done: u64, size: u64| {
                total = size;
            };
            copy_path_with_progress(&source, &target, &mut report)
                .await
                .expect("the folder can be copied");
        }

        assert_eq!(
            total, 3000,
            "the size of the folder is the size of its files"
        );
    }
}
