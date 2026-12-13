# rfn

A terminal file manager written in Rust, with a yazi-ish three-pane layout and
previews for as many file types as I could wire up.

![rfn demo](rfn.gif)

This is a personal project and a work in progress. Prebuilt binaries are
available on the [releases page](https://github.com/Aashman16wi/rfn/releases).

```text
 rfn  ~ › projects › rfn                                                        12 items
╭ projects ─────────────╮ ╭ rfn ──────────────────────────────────╮ ╭ Preview ───────────────────────────────╮
│  󰉋 dotfiles/          │ │▍  Cargo.toml                    1.3K | │ [package]                              │
│  󰉋 notes/             │ │  󰍔 README.md                     2.1K │ │ name = "rfn"                           │
│  󰉋 scratch/           │ │  󰉋 src/                               │ │ version = "0.1.0"                      │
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
- Delete moves files to the system trash by default; trash browser (`T`) for restore.
- Persistent copy/move queue (`Q`) for background operations.
- Preview scroll (`J`/`K`), image zoom (`=`/`-`) and reset (`0`).
- Bookmarks (`m`/`M`): `m` marks the current directory, `M` opens the bookmark list.
- Mark every file (`a`), turn the marks around (`A`), file info (`i`).
- Run a command in the current directory (`;`) and put a path on the clipboard (`Y`).
- The program that opens a file can be chosen, and it can run in the terminal
  (so `nvim` works without fighting over the screen). Text files go to that
  program, pictures and the rest go to the desktop.
- The status bar shows the free room on the disk.
- The terminal is told which folder rfn is in (OSC 7), and `--print-path`
  prints the path of the entry that was on the screen (or writes it to a
  file, so a shell can use it).
- Directories load in the background, so a big folder never freezes the interface.
- Hidden-file toggle and sort by name/size/time/extension. Names are read the
  way a person reads them, so `file2` comes before `file10`.
- Every folder keeps its own sort order and its own hidden-file setting, and
  it keeps them when rfn is closed and opened again.
- Plugins: small programs in any language that hear about events and can
  notify, change folder, move the cursor, run a command or take a key.
- Nerd Font icons; sixteen built-in themes: `tokyo-night` (default),
  `tokyo-night-storm`, `catppuccin-mocha`, `catppuccin-latte`,
  `catppuccin-frappe`, `catppuccin-macchiato`, `gruvbox-dark`, `gruvbox-light`,
  `nord`, `dracula`, `rose-pine`, `ayu-dark`, `ayu-light`, `everforest-dark`,
  `kanagawa`, `solarized-dark`, plus `custom` for your own colors. Use
  `rfn --themes` to list them, `Ctrl+t` to switch inside the app.

## Requirements

- Linux (it may work on macOS; I have not tested it).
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

## Build and run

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

To put it on your PATH manually:

```bash
install -Dm755 target/release/rfn ~/.local/bin/rfn
```

For a minimal build without preview features, use `cargo build --release --no-default-features`.

Run `rfn /some/path` to start elsewhere. With no argument it opens your home
directory.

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
| `Home` / `G` / `End` | Top / bottom |
| `Ctrl+u` / `Ctrl+d` | Page up / down |
| `n` / `N` | New file / directory |
| `r` | Rename |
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
| `g` | Toggle git status |
| `R` / `Ctrl+r` | Refresh |
| `s` / `S` | Cycle sort / reverse |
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
copy can be retried later.

A copy is careful with your files: a link stays a link, two folders are merged
instead of one replacing the other, and a folder is never put inside itself.
A file is not put over a folder either — rfn says so instead of throwing the
folder away.

### Running a command

`;` opens a prompt. The command runs in the folder that is on the screen and
the screen is given to it, so the output is visible. The commands that were run
before can be called again with the arrow keys.

### Trash browser

`T` opens the list of files that are in the system trash:

| Key | Action in trash |
|-----|-----------------|
| `j` / `k` | Move selection |
| `Enter` | Go to the folder the file was deleted from |
| `r` | Restore the file |
| `d` / `Delete` | Delete it forever (asks first) |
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
- Renaming or creating a file never overwrites an existing one: rfn refuses
  and tells you, instead of replacing the old file.
- The UI is designed for terminals at least 100 columns wide; narrower
  terminals hide the parent column first.
- Only Linux is tested.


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

## License

MIT OR Apache-2.0.
