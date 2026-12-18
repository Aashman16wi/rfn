# Changelog

Every version that is made is written down here. The version in `Cargo.toml`
is the one that is released, and the tag that starts the release says the
same version.

## 0.2.0

Published on crates.io on 2026-12-17. The programs for Linux and macOS are
on the releases page.

### New

- Undo (`u` / `Ctrl+z`). The last fifty steps can be taken back: a rename, a
  new file, a new folder, a copy, a move, a link and a file that went to the
  trash. A step that cannot be made safe refuses itself instead of throwing
  away something that has been changed since, and it stays on the stack.
- The folder history (`[` / `]`). Back and forward through the folders you
  were in, the way a browser works. The list holds a hundred folders and is
  kept across a restart. Changing to another tab is not part of the history.
- A link to the file under the cursor (`z`). The name is asked for, the name
  of the file is the start of the answer, and a link never replaces an
  existing file. A link in the same folder points at the file by its name, so
  it keeps working when the folder is moved.
- The drives of the machine (`Ctrl+d`). The parts of the disks are listed with
  their size, their file system and the place they are mounted at; they can
  be mounted and unmounted. On Linux rfn reads `/sys/class/block` and
  `/proc/mounts` and calls `udisksctl`, on macOS it reads the list of
  `mount` and the list of `diskutil` and calls `diskutil`. The system asks
  for the password when it is needed; rfn never becomes root.
- Go to a path (`:`, `Ctrl+p`). A folder is opened, a file brings the folder
  that holds it with the file under the cursor. `~` is the home folder and a
  relative path is looked for in the folder on the screen. A path that is
  not there keeps the prompt open.
- Change the permissions of a file (`C`). The rights are shown in words
  (`rwxr-xr-x`) and the new mode is typed as three or four digits (`755`).
  A mode that is not a mode is refused.
- Unpack an archive (`e`). The content goes into a new folder next to the
  archive; a folder that is already there is never filled up, and a path
  inside the archive that would leave the new folder is refused.
- Sort by type, next to name, size, time and extension. The kind of a file
  is what the sort looks at: folder, link, file.
- Put the folders first or last (`D`). Every folder keeps its own answer,
  also when rfn is closed and opened again.
- Show or hide the column with the parent folder (`Ctrl+b`).
- Empty the whole trash (`E` in the trash browser). The question says how
  many items it holds, and it cannot be undone.
- Binary files are shown as a list of bytes: the place of the bytes in the
  file, the bytes themselves and the letters behind them. The list can be
  scrolled like a text file.
- The transfer queue shows how far a running task is, in percent and in
  bytes, so a copy of 4 GB does not look like a copy of 4 KB.

### Changed

- `Ctrl+d` opens the drives of the machine now. `PageDown` still pages down.
- The boxes all look the same now: the theme picker, the delete question,
  the bookmarks and the info box share one style.
- The delete question counts the files that are really marked, and it does
  not name a file when there is more than one.
- The install script reads `--features` the way it says it does.
- The release workflow builds Linux and macOS. The Windows target is gone,
  because rfn uses the file system calls of Unix and never built there.
- rfn builds on macOS again. The trash browser and the undo of a file that
  went to the trash are not there on macOS: the trash of macOS is a folder
  that the system keeps for itself, and it cannot be read or changed from a
  program. The rest of rfn works the same way there.

## 0.1.0

Published on crates.io on 2026-12-01. This version was published without the
preview features, so `cargo install rfn` gives a smaller program than the
one that is built from the repository.
