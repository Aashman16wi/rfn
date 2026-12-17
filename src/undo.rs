//! The things rfn can take back.
//!
//! Every step of the undo stack says what happened and how to make it not
//! happen again. A step that cannot be made safe refuses itself instead of
//! throwing away something the user has changed since.
//!
//! The steps that throw something away (the copy, the new file, the new
//! folder) only do so when the thing is still exactly as it was when it was
//! made. Everything else moves a file back to where it was, which cannot
//! lose anything.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// How many steps are kept.
///
/// The stack is not endless: fifty steps is more than a person undoes in
/// one go, and the room it needs stays small.
pub const MAX_STEPS: usize = 50;

/// One thing that can be taken back.
#[derive(Debug, Clone)]
pub enum Step {
    /// A file was renamed. It gets its old name back.
    Rename { from: PathBuf, to: PathBuf },
    /// A file was moved to the trash. It comes back out.
    Trashed { item: trash::TrashItem },
    /// A copy was made. The copy is removed again.
    Copied { dst: PathBuf, mark: Mark },
    /// A file was moved to another folder. It goes back.
    Moved { from: PathBuf, to: PathBuf },
    /// A new file was made. It is removed again.
    NewFile { path: PathBuf },
    /// A new folder was made. It is removed again.
    NewFolder { path: PathBuf },
    /// A link was made. The link is removed again.
    Symlink { path: PathBuf, target: PathBuf },
}

/// A step of the undo stack.
#[derive(Debug, Clone)]
pub struct Entry {
    pub step: Step,
}

/// What a copy looked like when it was made.
///
/// The copy is only removed again when it is still the same. If the user
/// changed something inside it, the undo refuses, so nothing they made is
/// thrown away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// The files under the path: the way to them, their size and the time
    /// they were changed the last time.
    entries: Vec<(PathBuf, u64, Option<SystemTime>)>,
}

impl Mark {
    /// What is under the path right now.
    pub fn of(path: &Path) -> Mark {
        let mut entries = Vec::new();
        collect(path, Path::new(""), &mut entries);
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        Mark { entries }
    }

    /// Is the path still the same as it was?
    pub fn still_the_same(&self, path: &Path) -> bool {
        Mark::of(path) == *self
    }
}

/// Write down what is under the path.
///
/// A link is looked at as a link and is never followed, so a link that
/// points outside does not pull a whole disk into the list.
fn collect(path: &Path, relative: &Path, out: &mut Vec<(PathBuf, u64, Option<SystemTime>)>) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    let size = if meta.is_dir() { 0 } else { meta.len() };
    out.push((relative.to_path_buf(), size, meta.modified().ok()));
    if meta.is_dir() {
        let Ok(children) = std::fs::read_dir(path) else {
            return;
        };
        for child in children.flatten() {
            let child_relative = relative.join(child.file_name());
            collect(&child.path(), &child_relative, out);
        }
    }
}

/// Is there something at the path?
///
/// A link that points to nothing is still something, so the link itself is
/// looked at and not the place it points to.
fn there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// The name of a path, for the notice.
fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string())
}

/// Make the step happen again in the other way.
///
/// The answer is the words that go into the notice: the good news when it
/// worked and the reason when it did not.
pub async fn take_back(step: &Step) -> Result<String, String> {
    match step {
        Step::Rename { from, to } => {
            if !there(to) {
                return Err("The file is not there any more".to_string());
            }
            if there(from) {
                return Err("The old name is taken, so the rename cannot be taken back".to_string());
            }
            tokio::fs::rename(to, from)
                .await
                .map_err(|error| format!("Could not rename it back: {error}"))?;
            Ok(format!("Put \"{}\" back", name_of(from)))
        }

        Step::Trashed { item } => {
            use trash::os_limited::restore_all;
            restore_all(std::iter::once(item.clone()))
                .map_err(|error| format!("Could not put it back: {error}"))?;
            Ok(format!("Restored \"{}\"", item.name.to_string_lossy()))
        }

        Step::Copied { dst, mark } => {
            if !there(dst) {
                return Err("The copy is not there any more".to_string());
            }
            if !mark.still_the_same(dst) {
                return Err(
                    "The copy was changed after it was made, so it is not removed".to_string(),
                );
            }
            crate::transfer::remove_path(dst)
                .await
                .map_err(|error| format!("Could not remove the copy: {error}"))?;
            Ok(format!("Removed the copy \"{}\"", name_of(dst)))
        }

        Step::Moved { from, to } => {
            if !there(to) {
                return Err("The file is not there any more".to_string());
            }
            if there(from) {
                return Err("Something is in the way, so the file cannot be moved back".to_string());
            }
            move_back(to, from).await?;
            Ok(format!("Moved \"{}\" back", name_of(from)))
        }

        Step::NewFile { path } => {
            if !there(path) {
                return Err("The file is not there any more".to_string());
            }
            let size = std::fs::symlink_metadata(path)
                .map(|meta| meta.len())
                .unwrap_or(0);
            if size != 0 {
                return Err("The new file has something in it, so it is not removed".to_string());
            }
            tokio::fs::remove_file(path)
                .await
                .map_err(|error| format!("Could not remove the file: {error}"))?;
            Ok(format!("Removed the new file \"{}\"", name_of(path)))
        }

        Step::NewFolder { path } => {
            if !there(path) {
                return Err("The folder is not there any more".to_string());
            }
            let empty = std::fs::read_dir(path)
                .map(|mut children| children.next().is_none())
                .unwrap_or(false);
            if !empty {
                return Err("The new folder is not empty, so it is not removed".to_string());
            }
            tokio::fs::remove_dir(path)
                .await
                .map_err(|error| format!("Could not remove the folder: {error}"))?;
            Ok(format!("Removed the new folder \"{}\"", name_of(path)))
        }

        Step::Symlink { path, target } => {
            if !there(path) {
                return Err("The link is not there any more".to_string());
            }
            // The link must still point to the same place. A link that the
            // user pointed somewhere else is kept.
            let points_to = std::fs::read_link(path).ok();
            let same = match points_to {
                Some(point) => {
                    // The link may point at the file with the full path or
                    // with the name of the file, when it is in the same
                    // folder.
                    let beside = path
                        .parent()
                        .map(|folder| folder.join(&point) == *target)
                        .unwrap_or(false);
                    point == *target || beside
                }
                None => false,
            };
            if !same {
                return Err("The link points somewhere else now, so it is not removed".to_string());
            }
            tokio::fs::remove_file(path)
                .await
                .map_err(|error| format!("Could not remove the link: {error}"))?;
            Ok(format!("Removed the link \"{}\"", name_of(path)))
        }
    }
}

/// Move a file back to the place it came from.
///
/// A rename is enough when both places are on the same disk. When they are
/// not, the file is copied and the copy is removed, so the move still works.
async fn move_back(to: &Path, from: &Path) -> Result<(), String> {
    if tokio::fs::rename(to, from).await.is_ok() {
        return Ok(());
    }
    let mut no_progress = |_: u64, _: u64| {};
    crate::transfer::copy_path_with_progress(to, from, &mut no_progress)
        .await
        .map_err(|error| format!("Could not move it back: {error}"))?;
    crate::transfer::remove_path(to)
        .await
        .map_err(|error| format!("Could not move it back: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let path = PathBuf::from("/tmp/opencode/rfn-undo-tests").join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the test folder can be made");
        path
    }

    #[test]
    fn a_mark_of_a_file_notices_a_change() {
        let folder = scratch("mark-file");
        let file = folder.join("a.txt");
        std::fs::write(&file, b"one").expect("the file can be made");
        let mark = Mark::of(&file);
        assert!(mark.still_the_same(&file));

        std::fs::write(&file, b"two").expect("the file can be written");
        assert!(!mark.still_the_same(&file));
    }

    #[test]
    fn a_mark_of_a_folder_notices_a_new_file() {
        let folder = scratch("mark-folder");
        let mark = Mark::of(&folder);
        assert!(mark.still_the_same(&folder));

        std::fs::write(folder.join("new.txt"), b"x").expect("the file can be made");
        assert!(!mark.still_the_same(&folder));
    }

    #[test]
    fn a_mark_of_a_folder_notices_a_file_that_changed() {
        let folder = scratch("mark-folder-file");
        let file = folder.join("a.txt");
        std::fs::write(&file, b"one").expect("the file can be made");
        let mark = Mark::of(&folder);
        assert!(mark.still_the_same(&folder));

        std::fs::write(&file, b"two").expect("the file can be written");
        assert!(!mark.still_the_same(&folder));
    }

    #[test]
    fn a_link_is_looked_at_as_a_link() {
        let folder = scratch("mark-link");
        let target = folder.join("target.txt");
        std::fs::write(&target, b"one").expect("the file can be made");
        let link = folder.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).expect("the link can be made");

        let mark = Mark::of(&link);
        // The link itself is in the list, not the file it points to.
        assert_eq!(mark.entries.len(), 1);
        assert_eq!(mark.entries[0].0, PathBuf::from(""));
    }

    #[test]
    fn a_broken_link_is_still_there() {
        let folder = scratch("broken-link");
        let link = folder.join("link.txt");
        std::os::unix::fs::symlink(folder.join("nothing"), &link).expect("the link can be made");
        assert!(there(&link));
    }

    #[tokio::test]
    async fn a_new_file_is_removed_again() {
        let folder = scratch("new-file");
        let file = folder.join("new.txt");
        std::fs::write(&file, b"").expect("the file can be made");

        let step = Step::NewFile { path: file.clone() };
        let message = take_back(&step).await.expect("the file is removed");
        assert!(message.contains("new.txt"));
        assert!(!there(&file));
    }

    #[tokio::test]
    async fn a_new_file_with_something_in_it_is_kept() {
        let folder = scratch("new-file-full");
        let file = folder.join("new.txt");
        std::fs::write(&file, b"hello").expect("the file can be made");

        let step = Step::NewFile { path: file.clone() };
        let error = take_back(&step).await.expect_err("the file is kept");
        assert!(error.contains("something in it"));
        assert!(there(&file));
    }

    #[tokio::test]
    async fn a_new_folder_is_removed_again() {
        let folder = scratch("new-folder");
        let made = folder.join("made");
        std::fs::create_dir(&made).expect("the folder can be made");

        let step = Step::NewFolder { path: made.clone() };
        take_back(&step).await.expect("the folder is removed");
        assert!(!there(&made));
    }

    #[tokio::test]
    async fn a_new_folder_with_something_in_it_is_kept() {
        let folder = scratch("new-folder-full");
        let made = folder.join("made");
        std::fs::create_dir(&made).expect("the folder can be made");
        std::fs::write(made.join("a.txt"), b"x").expect("the file can be made");

        let step = Step::NewFolder { path: made.clone() };
        let error = take_back(&step).await.expect_err("the folder is kept");
        assert!(error.contains("not empty"));
        assert!(there(&made));
    }

    #[tokio::test]
    async fn a_rename_is_taken_back() {
        let folder = scratch("rename");
        let old = folder.join("old.txt");
        let new = folder.join("new.txt");
        std::fs::write(&new, b"x").expect("the file can be made");

        let step = Step::Rename {
            from: old.clone(),
            to: new.clone(),
        };
        take_back(&step).await.expect("the file is renamed back");
        assert!(there(&old));
        assert!(!there(&new));
    }

    #[tokio::test]
    async fn a_rename_is_not_taken_back_when_the_old_name_is_taken() {
        let folder = scratch("rename-taken");
        let old = folder.join("old.txt");
        let new = folder.join("new.txt");
        std::fs::write(&old, b"x").expect("the file can be made");
        std::fs::write(&new, b"x").expect("the file can be made");

        let step = Step::Rename {
            from: old.clone(),
            to: new.clone(),
        };
        let error = take_back(&step).await.expect_err("the rename is kept");
        assert!(error.contains("old name is taken"));
        assert!(there(&old));
        assert!(there(&new));
    }

    #[tokio::test]
    async fn a_copy_is_removed_again_when_it_is_untouched() {
        let folder = scratch("copy");
        let file = folder.join("copy.txt");
        std::fs::write(&file, b"x").expect("the file can be made");
        let mark = Mark::of(&file);

        let step = Step::Copied {
            dst: file.clone(),
            mark,
        };
        take_back(&step).await.expect("the copy is removed");
        assert!(!there(&file));
    }

    #[test]
    fn the_stack_holds_fifty_steps() {
        assert_eq!(MAX_STEPS, 50);
    }

    #[tokio::test]
    async fn a_move_is_taken_back() {
        let folder = scratch("move");
        let from = folder.join("from.txt");
        let to = folder.join("to.txt");
        std::fs::write(&to, b"x").expect("the file can be made");

        let step = Step::Moved {
            from: from.clone(),
            to: to.clone(),
        };
        take_back(&step).await.expect("the file is moved back");
        assert!(there(&from));
        assert!(!there(&to));
    }

    #[tokio::test]
    async fn a_move_is_not_taken_back_when_the_old_place_is_taken() {
        // Something new was made where the file came from. Moving it back
        // would throw that away, so the move is not taken back.
        let folder = scratch("move-taken");
        let from = folder.join("from.txt");
        let to = folder.join("to.txt");
        std::fs::write(&from, b"new").expect("the file can be made");
        std::fs::write(&to, b"x").expect("the file can be made");

        let step = Step::Moved {
            from: from.clone(),
            to: to.clone(),
        };
        let error = take_back(&step).await.expect_err("the move is kept");
        assert!(error.contains("in the way"));
        assert!(there(&from));
        assert!(there(&to));
    }

    #[tokio::test]
    async fn a_link_is_removed_again_when_it_still_points_where_it_did() {
        let folder = scratch("link");
        let target = folder.join("target.txt");
        std::fs::write(&target, b"x").expect("the file can be made");
        let link = folder.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).expect("the link can be made");

        let step = Step::Symlink {
            path: link.clone(),
            target: target.clone(),
        };
        take_back(&step).await.expect("the link is removed");
        assert!(!there(&link));
        assert!(there(&target));
    }

    #[tokio::test]
    async fn a_link_that_points_somewhere_else_is_kept() {
        let folder = scratch("link-changed");
        let target = folder.join("target.txt");
        let other = folder.join("other.txt");
        std::fs::write(&target, b"x").expect("the file can be made");
        std::fs::write(&other, b"x").expect("the file can be made");
        let link = folder.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).expect("the link can be made");

        let step = Step::Symlink {
            path: link.clone(),
            target: target.clone(),
        };
        // The user pointed the link somewhere else.
        std::fs::remove_file(&link).expect("the link can be removed");
        std::os::unix::fs::symlink(&other, &link).expect("the link can be made");

        let error = take_back(&step).await.expect_err("the link is kept");
        assert!(error.contains("points somewhere else"));
        assert!(there(&link));
    }

    #[tokio::test]
    async fn a_copy_that_was_changed_is_kept() {
        let folder = scratch("copy-changed");
        let file = folder.join("copy.txt");
        std::fs::write(&file, b"x").expect("the file can be made");
        let mark = Mark::of(&file);
        std::fs::write(&file, b"changed").expect("the file can be written");

        let step = Step::Copied {
            dst: file.clone(),
            mark,
        };
        let error = take_back(&step).await.expect_err("the copy is kept");
        assert!(error.contains("was changed"));
        assert!(there(&file));
    }
}
