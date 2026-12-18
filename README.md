# rfn

A terminal file manager written in Rust, with a yazi-ish three-pane layout and
previews for as many file types as I could wire up.

![rfn demo](rfn.gif)

This is a personal project and a work in progress. The releases page has the
programs for Linux and macOS: take one from there, build it with Cargo
(below), take the newest code straight from the repository, or install the
published version from crates.io with `cargo install rfn`.

```text
 rfn  ~ › projects › rfn                                                        12 items
╭ projects ─────────────╮ ╭ rfn ──────────────────────────────────╮ ╭ Preview ───────────────────────────────╮
│  󰉋 dotfiles/          │ │▍  Cargo.toml                    1.3K | │ [package]                              │
│  󰉋 notes/             │ │  󰍔 README.md                     2.1K │ │ name = "rfn"                           │
│  󰉋 scratch/           │ │  󰉋 src/                               │ │ version = "0.2.0"                      │
│                       │ │  󰊢 .gitignore                     20B │ │                                        │
│                       │ │   rust-toolchain.toml            42B │ │                                        │
╰───────────────────────╯ ╰───────────────────────────────────────╯ ╰────────────────────────────────────────╯
 NORMAL   Cargo.toml  1.3K  2h  rw-r--r--                    preview   git   name↓   ?  help
```

## Features

- Three columns: parent directory, current directory, preview.
- The mouse works: a click picks a file, a double click opens it, a click
  on a folder in the left column goes to that folder, and the wheel scrolls
  the list or the preview, whichever is under the pointer.
- Vim-style navigation and a fuzzy search filter. The search is quick in big
  folders: the names are worked on as bytes instead of letters, they are
  looked at on all the cores of the computer, and adding a letter only looks
  at the names that still match.
- Search inside the files themselves (`f`), done by ripgrep: the places where
  the text was found are listed, and `Enter` opens the file at that line.
- Preview pane:
  - text and source files (200 lines, only the first 64 KB are read)
  - images (PNG/JPEG/GIF/WebP/… through the terminal's graphics protocol)
  - SVG and PDF first page (rendered to a PNG thumbnail)
  - PDF text extraction when a thumbnail cannot be made
  - archive contents for zip, tar, tar.gz, tar.xz, tar.bz2 and tar.zst
  - binary files as a list of bytes, with the offset and the letters behind
    them
- Previews are made in the background, so a big picture or a slow file never
  freezes the window.
- The window follows the disk: a file that appears or disappears shows up on
  its own, and a file that is changed in another program is previewed again.
- Git status markers per file.
- Tabs, each with its own directory, selection and search; restored across restarts.
- Visual selection for copying, cutting and deleting several files at once.
- Bulk rename through `$EDITOR`.
- Copy, cut, paste (asks before overwriting), rename, create, delete.
- Copying is careful: links stay links, two folders are merged instead of
  replaced, and a folder is never put inside itself.
- Undo (`u` / `Ctrl+z`): the last fifty steps can be taken back — a rename,
  a new file, a new folder, a copy, a move, a link, a file that went to the
  trash. rfn never throws away something that has been changed since.
- The folder history (`[` / `]`): back and forward through the folders you
  were in, kept across restarts.
- Links (`z`): a link to the file under the cursor, made in a moment. It
  never replaces an existing file, and it can be taken back.
- The drives of the machine (`Ctrl+d`): the parts of the disks with their
  size, their file system and the place they are mounted at. They can be
  mounted and unmounted, and the system asks for the password when it is
  needed — rfn never becomes root.
- Delete moves files to the system trash by default; trash browser (`T`) for
  restore, and `E` in the trash browser empties the whole trash (after asking
  how many items it holds).
- Persistent copy/move queue (`Q`) for background operations. The queue shows
  how far a running task is, in bytes and in percent.
- Preview scroll (`J`/`K`), image zoom (`=`/`-`) and reset (`0`).
- Bookmarks (`m`/`M`): `m` marks the current directory, `M` opens the bookmark list.
- Mark every file (`a`), turn the marks around (`A`), file info (`i`).
- Run a command in the current directory (`;`) and put a path on the clipboard (`Y`).
- Go to a path (`:`, `Ctrl+p`): a folder is opened, a file brings the folder
  that holds it with the file under the cursor. `~` is the home folder and a
  relative path is looked for in the folder on the screen.
- Change the permissions of a file (`C`): the rights are shown in words, and
  the new mode is typed as three or four digits, like `755`.
- Unpack an archive (`e`): the content goes into a new folder next to the
  archive. A folder that is already there is never filled up.
- The program that opens a file can be chosen, and it can run in the terminal
  (so `nvim` works without fighting over the screen). Text files go to that
  program, pictures and the rest go to the desktop.
- The status bar shows the free room on the disk.
- The terminal is told which folder rfn is in (OSC 7), and `--print-path`
  prints the path of the entry that was on the screen (or writes it to a
  file, so a shell can use it).
- Directories load in the background, so a big folder never freezes the interface.
- Hidden-file toggle and sort by name/size/time/extension/type. Names are read
  the way a person reads them, so `file2` comes before `file10`.
- Every folder keeps its own sort order and its own hidden-file setting, and
  it keeps them when rfn is closed and opened again.
- The folders can be put first or last (`D`), and the parent column can be
  hidden (`Ctrl+b`). Every folder remembers its own answer.
- Plugins: small programs in any language that hear about events and can
  notify, change folder, move the cursor, run a command or take a key.
- Nerd Font icons; sixteen built-in themes: `tokyo-night` (default),
  `tokyo-night-storm`, `catppuccin-mocha`, `catppuccin-latte`,
  `catppuccin-frappe`, `catppuccin-macchiato`, `gruvbox-dark`, `gruvbox-light`,
  `nord`, `dracula`, `rose-pine`, `ayu-dark`, `ayu-light`, `everforest-dark`,
  `kanagawa`, `solarized-dark`, plus `custom` for your own colors. Use
  `rfn --themes` to list them, `Ctrl+t` to switch inside the app.

## Requirements

- Linux or macOS. rfn uses the file system calls of Unix, so it does not
  build on Windows.
- A Nerd Font in your terminal for the icons.
- Rust and Cargo to build.

Optional tools, used when present:

| Tool | Used for |
|------|----------|
| `rsvg-convert` | SVG thumbnails |
| `pdftoppm`, `pdftotext` | PDF thumbnails and text |
| `rg` (ripgrep) | Searching inside the files |

Image previews use the Kitty, iTerm2 or Sixel protocol, depending on
`preview.image_backend`. On terminals without any of those, rfn falls back to
half-block images. If the preview looks wrong, set `image_backend` explicitly
in the config.

## Install

The releases page has a program for every system that is built:

| System | File |
|--------|------|
| Linux (x86-64) | [rfn-x86_64-unknown-linux-gnu.tar.gz](https://github.com/Aashman16wi/rfn/releases/latest/download/rfn-x86_64-unknown-linux-gnu.tar.gz) |
| macOS (Intel) | [rfn-x86_64-apple-darwin.tar.gz](https://github.com/Aashman16wi/rfn/releases/latest/download/rfn-x86_64-apple-darwin.tar.gz) |
| macOS (Apple silicon) | [rfn-aarch64-apple-darwin.tar.gz](https://github.com/Aashman16wi/rfn/releases/latest/download/rfn-aarch64-apple-darwin.tar.gz) |

Take the program out of the archive and put it on your PATH:

```bash
tar -xzf rfn-x86_64-unknown-linux-gnu.tar.gz
install -Dm755 rfn-x86_64-unknown-linux-gnu/rfn ~/.local/bin/rfn
```

## Build and run

Build it yourself when you want the newest code:

```bash
git clone https://github.com/Aashman16wi/rfn
cd rfn
cargo build --release
./target/release/rfn
```

Or use the install script:

```bash
./install.sh  # builds with all features, installs to ~/.local/bin/rfn
```

Or the makefile, which does the same and can also run the checks:

```bash
make install   # build and put it in ~/.local/bin/rfn
make check     # fmt, clippy, tests and the terminal tests
```

To put it on your PATH manually:

```bash
install -Dm755 target/release/rfn ~/.local/bin/rfn
```

The version on crates.io is 0.2.0 and has the preview features, so
`cargo install rfn` gives the full program. For a minimal build without
preview features, use `cargo build --release --no-default-features`.

Run `rfn /some/path` to start elsewhere. With no argument it opens your home
directory.

## Updating

The program in the repository can be newer than the one on crates.io.

- The newest code, straight from the repository:

  ```bash
  cargo install --git https://github.com/Aashman16wi/rfn rfn
  ```

  The same again later with `cargo install --git ... --force`.

- If you keep the repository: `git pull`, then `make install`.

- `rfn --version` says which one is installed.

## Releases

A version is made in a few steps. Everything that is done is written down in
[CHANGELOG.md](CHANGELOG.md).

```bash
# 1. write what changed in CHANGELOG.md
# 2. put the new version in Cargo.toml
# 3. check everything
make check
# 4. make the tag and push it
scripts/release.sh --push
# 5. the workflow builds the programs for Linux and macOS
```

The tag has to say the same version as `Cargo.toml`, and the checks have to
be green before anything is built. `scripts/release.sh --dry-run` shows
everything the script would do without tagging anything.

### The AUR

The AUR package takes its source from crates.io, so a new version is a new
version on crates.io first. After the version is on crates.io, the package
is updated with one command:

```bash
scripts/aur-update.sh 0.2.0
```

The script writes the version and the checksum of the new file into the
`PKGBUILD`, makes the `.SRCINFO` file that the AUR reads, and says what is
left to do. The package goes to the AUR repository `aur.archlinux.org/rfn.git`,
and an AUR helper such as `yay` installs it with `yay -S rfn` once it is
there.

### The terminal and the shell

While rfn is open it tells the terminal which folder you are in (the OSC 7
code). Terminals that know this show it in the prompt, so the shell does not
forget where you came from.

`rfn --print-path` prints the path of the entry that was on the screen when
rfn was closed — a folder or a file. It is printed after the window is gone.

For a shell to use it, the path is written to a file instead:

```bash
rfn --print-path=/tmp/rfn-path
cd "$(cat /tmp/rfn-path)"   # when a folder was on the screen
```

The file is needed because the screen belongs to rfn while it is open: a
command like `$(rfn --print-path)` would send the window to a pipe, and
nothing would be seen.

## Configuration

rfn reads `~/.config/rfn/config.toml` if it exists. Every value has a default,
so the file is optional.

```bash
mkdir -p ~/.config/rfn
rfn --generate-config > ~/.config/rfn/config.toml
```

Colors accept `#rrggbb` strings. Keys are arrays, for example:

```toml
[ui]
show_icons = true
# The default for every folder that the user has not changed yet.
# Each folder keeps its own setting once it is changed with `.`.
show_hidden = false
show_parent = true
theme = "tokyo-night"  # any built-in theme, or "custom" to use [ui.colors] below

[behavior]
confirm_delete = true
use_trash = true
# The program that opens a file. Empty means the desktop of the system
# (xdg-open), which opens .txt files in a GUI editor.
# A program of the user opens the text files. Pictures and the rest go to
# the desktop, which knows how to show them.
# open_command = "nvim"
# When the program runs in this terminal, rfn gives the terminal to it and
# waits until it is closed. Turn this on for editors like nvim or nano.
# open_in_terminal = true

[preview]
enabled = true
show_images = true
image_backend = "auto" # auto, kitty, iterm, sixel, chafa
max_size = 1048576

[keys]
quit = ["q", "ctrl+c"]
toggle_preview = ["P"]
sort = ["s"]
# Every new key can be changed the same way.
goto_path = [":", "ctrl+p"]
chmod = ["C"]
extract = ["e"]
toggle_dirs_first = ["D"]
toggle_parent = ["ctrl+b"]
```

## Plugins

A plugin is an ordinary program. rfn writes one JSON object per line to its
standard input and reads one JSON object per line from its standard output.
It can be written in any language; it does not need a library.

```toml
[[plugins]]
name = "git-status"
command = "~/.config/rfn/plugins/git-status.py"
args = []                      # optional
events = ["startup", "folder-change"]   # empty or missing means every event
```

The program must be executable and start with a shebang (for example
`#!/usr/bin/env python3`). `command` and `args` may start with `~`.

Every event and action has `"api": 1`. An unknown `api` means rfn speaks a
newer language than the plugin knows.

**Events from rfn**

| Event | When | Fields |
|-------|------|--------|
| `startup` | once, when rfn starts | `cwd` |
| `folder-change` | the open folder changes | `cwd`, `previous` |
| `select` | the cursor moves to another file | `cwd`, `name`, `path` |
| `open` | a file is opened | `cwd`, `name`, `path` |
| `key` | a key the plugin bound is pressed | `cwd`, `key`, `name`/`path` when there is a file, `marked` when files are marked |
| `quit` | rfn is closing | none |

**Actions from the plugin**

| Action | Fields | Meaning |
|--------|--------|---------|
| `notify` | `text` | show a notice above the status bar |
| `cd` | `path` | go to a folder; a relative path starts at the open folder |
| `refresh` | | read the open folder again |
| `select` | `name` | put the cursor on that file |
| `run` | `command`, `args` | run a program in this terminal and wait for it; use `sh -c` for a shell line |
| `bind` | `key` | send this one-character key to the plugin in the normal mode |

A small plugin that says hello and takes the `g` key:

```python
#!/usr/bin/env python3
import json, sys

print(json.dumps({"action": "bind", "key": "g"}), flush=True)

for line in sys.stdin:
    event = json.loads(line)
    if event["event"] == "startup":
        print(json.dumps({"action": "notify", "text": "hello from a plugin"}), flush=True)
    elif event["event"] == "key":
        print(json.dumps({"action": "notify", "text": "g was pressed"}), flush=True)
```

The plugin's standard output is only for these lines. Anything it writes to
standard error goes to `~/.local/state/rfn/plugins.log`, so a broken plugin
does not write over the screen. A plugin that does not close within 300 ms
after `quit` is stopped. Plugins run with the rights of the user and are not
sandboxed; only add programs you trust.

## Keys

| Key | Action |
|-----|--------|
| `j` / `↓` | Move down |
| `k` / `↑` | Move up |
| `h` / `←` | Parent directory |
| `l` / `→` / `Enter` | Enter directory / open file |
| `H` / `Ctrl+h` | Go to parent |
| `~` | Go to home |
| `:` / `Ctrl+p` | Go to a path |
| `[` / `]` | Back / forward through the folders you were in |
| `Home` / `G` / `End` | Top / bottom |
| `Ctrl+u` / `PageDown` | Page up / down |
| `n` / `N` | New file / directory |
| `r` | Rename |
| `z` | Make a link to the file on the screen |
| `u` / `Ctrl+z` | Take the last thing back (see below) |
| `C` | Change the permissions of a file |
| `e` | Unpack an archive into a new folder |
| `d` / `Delete` | Delete (asks first; moves to trash by default) |
| `y` / `x` / `p` | Copy / cut / paste |
| `v` | Start visual selection |
| `Space` | Mark / unmark a file |
| `a` | Mark every file of the folder |
| `A` | Turn the marks around |
| `Esc` | Clear selection or search |
| `b` | Bulk rename marked files in `$EDITOR` |
| `t` / `w` | New tab / close tab |
| `Tab` / `Shift+Tab` | Next / previous tab |
| `1` – `9` | Jump to tab |
| `.` | Toggle hidden files |
| `P` | Toggle preview |
| `Ctrl+b` | Toggle the parent column |
| `g` | Toggle git status |
| `R` / `Ctrl+r` | Refresh |
| `s` / `S` | Cycle sort / reverse |
| `D` | Folders first or last |
| `/` | Search in the names |
| `f` | Search inside the files (needs ripgrep) |
| `?` | Help |
| `q` / `Ctrl+c` | Quit |
| `m` | Bookmark current directory |
| `M` | Open bookmark list |
| `J` / `K` | Preview scroll down / up |
| `=` / `-` | Image zoom in / out |
| `0` | Reset preview (scroll and zoom) |
| `T` | Trash browser |
| `Ctrl+d` | The drives of the machine (mount and unmount) |
| `E` | Empty the whole trash (in the trash browser) |
| `o` | Open with command |
| `;` | Run a command in this folder |
| `Y` | Put the path on the clipboard |
| `i` | What is known about the file |
| `Q` | Transfer queue (see below) |
| `Ctrl+t` | Change theme without restarting |

The mouse works like this:

| What | What happens |
|------|--------------|
| Click on a file | Picks the file |
| Double click on a file | Opens it, the same way `l` does — with your own program if you set one |
| Double click on a folder | Goes into it |
| Click on a folder in the left column | Goes to that folder |
| Wheel over the file list | Scrolls the list |
| Wheel over the preview | Scrolls the preview, the same way `J` and `K` do |

A double click is two clicks on the same row less than 400 ms apart.

### Searching

`/` looks for the text in the *names* of the files. The letters do not have to
be next to each other: `cfg` finds `config.toml`, and the files that match
better come first.

`f` looks for the text *inside* the files. The work is done by ripgrep, so it
is fast and it leaves the files that `.gitignore` names alone. The places
where the text was found are shown in the preview pane:

| Key | Action |
|-----|--------|
| `j` / `k` | Move through the places that were found |
| `Enter` | Open the file, with the preview starting at that line |
| `Esc` | Close the list |

### The drives

`Ctrl+d` opens a box with the drives of the machine. It shows the parts of
the disks — not the disks themselves, because a disk is not a place where
files can be put — with the size, the file system and the place each one is
mounted at.

| Key | Action |
|-----|--------|
| `j` / `k` | Move through the drives |
| `Enter` | Go to the place where the drive is mounted |
| `m` | Mount the drive |
| `u` | Unmount the drive |
| `Esc` | Close |

rfn only looks and asks. On Linux it reads `/sys/class/block` and
`/proc/mounts` and calls `udisksctl`, which asks your desktop for the
password if it needs one — rfn never becomes root. On macOS it reads the
list of `mount` and the list of `diskutil`, and `diskutil` does the work.
When the program that does the work is not installed, rfn says so instead
of pretending.

Nothing on a real drive is ever touched by the tests. The tests read a
folder of their own instead of `/sys` and `/proc`, and the fake `udisksctl`
is the only program on their `PATH`, so the real one cannot be reached even
by accident.

### A link to a file

`z` makes a link to the file under the cursor. It asks for the name first,
and the name of the file is the start of the answer, so only the part that
is different has to be typed. The link points at the file with the full
path, unless the file is in the same folder — then the name of the file is
enough, and the link still works when the folder is moved.

A link never replaces an existing file, and a link can be taken back with
`u`.

### The folder history

`[` goes back to the folder you were in before, `]` goes forward again — the
same way a browser works. The list holds a hundred folders and is kept
across a restart, so the folder you were in this morning is still there.

Going back and then to a new folder drops the way forward, exactly like a
browser does. Changing to another tab is not part of the history: the tabs
are their own way of moving around.

### Undo

`u` (or `Ctrl+z`) takes the last thing back. The stack holds fifty steps, so
there is always something to take back after a slip of the finger.

| What you did | What undo does |
|--------------|----------------|
| Renamed a file | It gets its old name back |
| Moved a file to the trash | It comes back out of the trash |
| Made a new file | The file is removed again |
| Made a new folder | The folder is removed again |
| Copied a file | The copy is removed again |
| Moved a file to another folder | It goes back to where it was |
| Made a link | The link is removed again |

Undo never throws away something you have changed. A copy that you have
edited since it was made is kept, and rfn says so; a new file that has
something in it is kept too. A permanent delete in the trash browser cannot
be taken back, and an overwrite cannot either: the old file is gone before
rfn asks.

### Transfer queue

`y` / `x` yank and cut files, `p` turns them into transfer tasks that run in the
background, and `Q` opens the queue manager:

| Key | Action in queue |
|-----|-----------------|
| `j` / `k` | Move selection |
| `r` | Run pending / failed tasks |
| `c` | Clear finished tasks |
| `d` | Remove selected task |
| `u` / `o` | Move task up / down |
| `Esc` | Close |

Tasks show `PEND`, `RUN`, `DONE` or `FAIL` and survive a restart, so a failed
copy can be retried later. A task that is running also shows how far it is,
in percent and in bytes, so a copy of 4 GB does not look like a copy of 4 KB.

A copy is careful with your files: a link stays a link, two folders are merged
instead of one replacing the other, and a folder is never put inside itself.
A file is not put over a folder either — rfn says so instead of throwing the
folder away.

### Running a command

`;` opens a prompt. The command runs in the folder that is on the screen and
the screen is given to it, so the output is visible. The commands that were run
before can be called again with the arrow keys.

### Going to a path

`:` (or `Ctrl+p`) opens a prompt for a path. `~` is the home folder, and a
path that does not start with `/` is looked for in the folder that is on the
screen.

- A folder is opened.
- A file brings the folder that holds it, with the file under the cursor.
- A path that is not there keeps the prompt open, so the answer can be
  changed.

### Permissions

`C` opens a prompt for the permissions of the file on the screen. The rights
are shown in words (`rwxr-xr-x`) and the new mode is typed as three or four
digits (`755`, or `4755` for the set-user-id bit). A mode that is not a mode
is refused and the prompt stays open.

### Unpacking an archive

`e` unpacks the archive that is on the screen. The content goes into a new
folder next to the archive: `photos.tar.gz` becomes `photos` in the same
folder. A folder that is already there is never filled up, and a path inside
the archive that would leave the new folder is refused.

### Trash browser

`T` opens the list of files that are in the system trash:

| Key | Action in trash |
|-----|-----------------|
| `j` / `k` | Move selection |
| `Enter` | Go to the folder the file was deleted from |
| `r` | Restore the file |
| `d` / `Delete` | Delete it forever (asks first) |
| `E` | Empty the whole trash (asks how many items it holds first) |
| `Esc` | Close |

### Bookmarks

`m` marks the current directory, `M` opens the list of bookmarks:

| Key | Action in bookmark list |
|-----|-------------------------|
| `j` / `k` | Move selection |
| `Enter` | Jump to the bookmark |
| `a` | Bookmark the current directory |
| `d` | Remove the bookmark |
| `Esc` | Close |

### Themes

Sixteen built-in themes ship with rfn: `tokyo-night` (default),
`tokyo-night-storm`, `catppuccin-mocha`, `catppuccin-latte`,
`catppuccin-frappe`, `catppuccin-macchiato`, `gruvbox-dark`, `gruvbox-light`,
`nord`, `dracula`, `rose-pine`, `ayu-dark`, `ayu-light`, `everforest-dark`,
`kanagawa` and `solarized-dark`. On top of that `custom` uses the colors from
`[ui.colors]` in your config, so you can write your own palette.

```bash
rfn --themes           # list themes with color previews, marks the active one
rfn --theme nord       # switch theme and save it to the config
rfn --theme custom     # use the colors from [ui.colors]
rfn --theme            # same as --themes
```

Inside the TUI, `Ctrl+t` opens a picker that applies a theme immediately and
saves the choice. The active theme is shown in the status bar, and the picker
marks it with `(active)`. The picker scrolls, so every theme stays reachable
on a short terminal.

Changing the theme only touches the `theme` line of your config: comments,
spacing and the order of the sections are left alone.

## Limitations

- Two folders that are pasted over each other are merged. Files that are in
  the way are replaced (rfn asks first), but there is no way to rename the
  files that are in the way instead.
- A file is never put over a folder: rfn refuses, because a folder can hold a
  whole tree.
- The search inside the files needs ripgrep. Without it rfn says so; there is
  no built-in replacement. The search does not look inside binary files, and
  it follows `.gitignore` like ripgrep does.
- The mouse has no right click and no drag. A file is picked with one click
  and opened with two.
- The plugins can notify, change the folder, move the cursor, run a command
  and take a key. They cannot read the files of the folder or change the
  way the files are shown.
- Renaming or creating a file never overwrites an existing one: rfn refuses
  and tells you, instead of replacing the old file.
- The UI is designed for terminals at least 100 columns wide; narrower
  terminals hide the parent column first.
- Only Linux is tested. macOS is built by the release workflow, but nobody
  has run rfn there yet.
- The trash browser (`T`) and the undo of a file that went to the trash are
  not there on macOS. The trash of macOS is a folder that the system keeps
  for itself, and it cannot be read or changed from a program. Everywhere
  else both work.


## Comparison

| Feature | rfn | yazi | lf | ranger | nnn |
|---------|-----|------|-----|--------|-----|
| Three-pane layout | ✓ | ✓ | ✗ | ✗ | ✗ |
| Image previews | ✓ | ✓ | ✗ | ✗ | ✗ |
| PDF/SVG previews | ✓ | ✓ | ✗ | ✗ | ✗ |
| Archive previews | ✓ | ✓ | ✗ | ✗ | ✗ |
| Mouse support | ✓ | ✓ | ✓ | ✓ | ✗ |
| Plugin API | ✓ | ✗ | ✗ | ✓ | ✗ |
| Per-folder settings | ✓ | ✓ | ✗ | ✗ | ✗ |
| Vim keybindings | ✓ | ✓ | ✓ | ✓ | ✓ |
| Fuzzy search | ✓ | ✓ | ✓ | ✓ | ✓ |
| Content search (rg) | ✓ | ✓ | ✗ | ✓ | ✗ |
| Git status | ✓ | ✓ | ✗ | ✓ | ✗ |
| Tabs | ✓ | ✓ | ✗ | ✓ | ✗ |
| Trash support | ✓ | ✓ | ✗ | ✓ | ✗ |
| Transfer queue | ✓ | ✗ | ✗ | ✗ | ✗ |
| OSC 7 cwd reporting | ✓ | ✓ | ✗ | ✗ | ✗ |
| Binary size | 4.9 MB | ~15 MB | ~3 MB | N/A | ~1 MB |
| Startup time | ~40 ms | ~80 ms | ~120 ms | ~200 ms | ~30 ms |

All features measured at commit ddfd08f. Binary size is release build with all
features. Startup is median of 10 cold runs on a 2023 laptop.

