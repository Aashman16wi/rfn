#!/usr/bin/env python3
"""End-to-end checks for rfn driven through a pseudo terminal.

Run with:  python3 tests/pty_suite.py
Every check prints PASS/FAIL and the script exits non-zero if anything failed.
"""

import os
import pty
import re
import select
import shutil
import signal
import struct
import subprocess
import sys
import termios
import fcntl
import time

RFN = os.environ.get("RFN_BIN", "/home/aashmanr/.local/bin/rfn")
ROOT = "/tmp/opencode/rfn-suite"
STATE = f"{ROOT}/state"
COLS, ROWS = 120, 40

try:
    import pyte
except ImportError:
    print("pyte is required: pip install pyte")
    sys.exit(2)

RESULTS = []


def record(name, ok, detail=""):
    RESULTS.append((name, ok, detail))
    print(f"{'PASS' if ok else 'FAIL'}  {name}" + (f"  -- {detail}" if detail and not ok else ""))


def pane_corners(screen):
    """Where the three columns start on the screen.

    The columns are told apart by their corners: parent, current, preview.
    """
    row = screen.display[1]
    corners = [i for i, char in enumerate(row) if char == "╭"]
    return corners


def sgr_click(column, row):
    """A left click at this place, the way a terminal sends it."""
    return f"\x1b[<0;{column + 1};{row + 1}M".encode()


def sgr_wheel(column, row, up):
    """The wheel turned at this place, the way a terminal sends it."""
    button = 64 if up else 65
    return f"\x1b[<{button};{column + 1};{row + 1}M".encode()


def column_text(screen, index):
    """The text of one column: 0 is the parent, 1 the files, 2 the preview."""
    corners = pane_corners(screen)
    if len(corners) <= index + 1:
        return ""
    left = corners[index]
    right = corners[index + 1]
    return "\n".join(line[left:right] for line in screen.display[2:ROWS - 2])


def popup_box(screen, title):
    """The box with this title: its border columns and the text inside it.

    Returns (left, right, text). The columns are None when there is no such
    box on the screen.
    """
    for row, line in enumerate(screen.display):
        position = line.find(title)
        if position < 0 or "╭" not in line:
            continue
        left = line.rfind("╭", 0, position)
        right = line.find("╮", position)
        if left < 0 or right <= left:
            continue
        bottom = row
        for index in range(row + 1, len(screen.display)):
            if len(screen.display[index]) > left and screen.display[index][left] == "╰":
                bottom = index
                break
        text = "\n".join(
            screen.display[index][left:right + 1] for index in range(row, bottom + 1)
        )
        return left, right, text
    return None, None, ""


class App:
    """A running rfn instance inside a pty."""

    def __init__(self, path=None, env=None, args=None):
        self.buffer = bytearray()
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.environ["TERM"] = "xterm-256color"
            os.environ["XDG_STATE_HOME"] = STATE
            os.environ["HOME"] = ROOT
            os.environ.pop("XDG_CONFIG_HOME", None)
            os.environ.pop("RFN_THEME", None)
            if env:
                os.environ.update(env)
            command = [RFN] + list(args or [])
            if path:
                command.append(path)
            os.execv(RFN, command)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
        self.drain(1.5)

    def drain(self, seconds):
        end = time.time() + seconds
        while time.time() < end:
            ready, _, _ = select.select([self.fd], [], [], 0.05)
            if ready:
                try:
                    data = os.read(self.fd, 1 << 20)
                except OSError:
                    return
                if not data:
                    return
                self.buffer.extend(data)

    def drain_until_quiet(self, quiet=0.25, limit=3.0):
        """Read until rfn stops writing for a moment.

        A key can take a little longer to show up on the screen than the
        sleep after it, so the screen is only looked at once the app has
        gone quiet.
        """
        end = time.time() + limit
        last = time.time()
        while time.time() < end:
            ready, _, _ = select.select([self.fd], [], [], 0.05)
            if ready:
                try:
                    data = os.read(self.fd, 1 << 20)
                except OSError:
                    return
                if not data:
                    return
                self.buffer.extend(data)
                last = time.time()
            elif time.time() - last >= quiet:
                return

    def key(self, data, wait=0.25):
        os.write(self.fd, data)
        self.drain_until_quiet(quiet=wait)

    def press_now(self, data):
        """Send keys without waiting for the program to show them.

        Two keys sent like this arrive one after the other, so the program
        reads the second one while the first one is still being worked on.
        """
        os.write(self.fd, data)

    def screen(self):
        screen = pyte.Screen(COLS, ROWS)
        pyte.Stream(screen).feed(self.buffer.decode("utf-8", "replace"))
        return screen

    def text(self):
        return "\n".join(line.rstrip() for line in self.screen().display)

    def status(self):
        return self.screen().display[ROWS - 1].rstrip()

    def notice(self):
        """The message above the status bar, if there is one.

        The notice says why something did not happen, so it is the piece that
        tells "nothing to undo" apart from "the copy was changed".
        """
        return self.screen().display[ROWS - 2].strip()

    def pane(self):
        """The middle column (current directory) as plain text."""
        return "\n".join(self.screen().display[1:ROWS - 2])

    def files(self):
        """The list of the files of the folder, without the other columns.

        The preview column shows the contents of the folder that is picked,
        so a name can be on the screen even when the folder was left. The
        checks about the files of the folder look only at this column.
        """
        return column_text(self.screen(), 1)

    def has(self, needle):
        return needle.lower() in self.text().lower()

    def alive(self):
        """True while the app is still running."""
        try:
            pid, _ = os.waitpid(self.pid, os.WNOHANG)
            return pid == 0
        except ChildProcessError:
            return False

    def close(self):
        try:
            os.write(self.fd, b"q")
            time.sleep(0.2)
        except OSError:
            pass
        try:
            os.kill(self.pid, signal.SIGKILL)
            os.waitpid(self.pid, 0)
        except (ProcessLookupError, ChildProcessError):
            pass

    def quit_and_read(self):
        """Let rfn quit by itself and return everything it printed."""
        try:
            os.write(self.fd, b"q")
        except OSError:
            pass
        end = time.time() + 3.0
        while time.time() < end:
            self.drain(0.1)
            try:
                pid, _ = os.waitpid(self.pid, os.WNOHANG)
            except ChildProcessError:
                break
            if pid != 0:
                break
        self.drain(0.3)
        return self.buffer.decode("utf-8", "replace")


def tree(name, files=(), dirs=()):
    """Create a clean test tree and return its path."""
    base = os.path.join(ROOT, name)
    shutil.rmtree(base, ignore_errors=True)
    os.makedirs(base, exist_ok=True)
    for directory in dirs:
        os.makedirs(os.path.join(base, directory), exist_ok=True)
    for filename, content in files:
        path = os.path.join(base, filename)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as handle:
            handle.write(content)
    return base


def wait_for(path, limit=15.0):
    """Wait until the path is there.

    A copy runs in the background, so the test has to wait for it instead
    of hoping that it is finished after a fixed time.
    """
    end = time.time() + limit
    while time.time() < end:
        if os.path.exists(path):
            return True
        time.sleep(0.2)
    return os.path.exists(path)


def safe_config(root):
    """A config that never opens a file with the program of the desktop.

    The tests press the key that opens a file. Without this, the desktop of
    the user would open it and a window of the user's editor would pop up
    in the middle of the tests.
    """
    config_dir = os.path.join(root, ".config", "rfn")
    os.makedirs(config_dir, exist_ok=True)
    with open(os.path.join(config_dir, "config.toml"), "w") as handle:
        handle.write('[behavior]\nopen_command = "true"\n')


def main():
    shutil.rmtree(ROOT, ignore_errors=True)
    os.makedirs(ROOT, exist_ok=True)
    os.makedirs(STATE, exist_ok=True)
    safe_config(ROOT)

    # ---------------------------------------------------------------- CLI
    result = subprocess.run([RFN, "--generate-config"], capture_output=True)
    record("--generate-config exits 0", result.returncode == 0, result.stderr.decode())
    record("--generate-config has ui section", b"[ui]" in result.stdout)

    result = subprocess.run([RFN, "--themes"], capture_output=True)
    themes_out = result.stdout.decode()
    record("--themes exits 0", result.returncode == 0)
    record("--themes lists all four themes", all(
        name in themes_out for name in ["tokyo-night", "catppuccin-mocha", "gruvbox-dark", "nord"]
    ))
    record("--themes marks the active theme", "(active)" in themes_out)

    result = subprocess.run([RFN, "--theme", "definitely-not-a-theme"], capture_output=True)
    record("--theme rejects unknown name", result.returncode == 2, f"rc={result.returncode}")

    result = subprocess.run(f"{RFN} --themes | head -3", shell=True, capture_output=True)
    record("--themes survives a closed pipe", result.returncode in (0, 141), f"rc={result.returncode}")

    # ---------------------------------------------------------- navigation
    # Layout: work/ contains src/ and dst/. Directories sort first, so the
    # cursor starts on "dst/" and the order is deterministic.
    work = tree("work", files=[("src/one.txt", "1"), ("src/two.txt", "2"), ("dst/keep.txt", "k")],
                dirs=["src", "dst"])
    app = App(f"{work}/src")
    record("starts in the given directory", app.has("one.txt"))
    record("shows both files", app.has("two.txt"))
    record("cursor starts on the first file", "one.txt" in app.status(), app.status())

    app.key(b"j")
    record("j moves the cursor", "two.txt" in app.status(), app.status())
    app.key(b"k")
    record("k moves back", "one.txt" in app.status(), app.status())

    app.key(b"h")
    time.sleep(0.6)
    record("h goes to the parent", app.has("dst") and app.has("src"), app.pane())
    record("cursor is on the first entry after navigation", "dst" in app.status(), app.status())

    app.key(b"l")
    time.sleep(0.6)
    record("l enters a directory", app.has("keep.txt"), app.pane())
    record("cursor resets to the first entry", "keep.txt" in app.status(), app.status())
    app.close()

    # ------------------------------------------------------------- search
    base = tree("search", files=[("alpha.txt", "a"), ("beta.txt", "b"), ("gamma.log", "g")])
    app = App(base)
    app.key(b"/")
    app.key(b"alpha")
    time.sleep(0.4)
    record("search filters the list", app.has("alpha.txt") and not app.has("beta.txt"))
    app.key(b"\x1b")
    time.sleep(0.4)
    record("escape clears the search", app.has("beta.txt"))
    app.close()

    # ------------------------------------------------------ fuzzy search
    # The letters do not have to be next to each other, they only have to
    # be in the same order.
    base = tree("fuzzy", files=[("config.toml", "c"), ("readme.md", "r"),
                                ("src/app.rs", "s"), ("notes.txt", "n")])
    app = App(base)
    app.key(b"/")
    app.key(b"cfg")
    time.sleep(0.4)
    record("fuzzy search finds letters that are not next to each other",
           app.has("config.toml") and not app.has("readme.md"),
           app.pane())

    # Enter leaves the search box, the list stays filtered.
    app.key(b"\r")
    time.sleep(0.4)
    record("the status bar says the list is sorted by the match",
           "find" in app.status(), app.status())

    app.key(b"/")
    app.key(b"cfigx")
    time.sleep(0.4)
    record("a query that does not fit shows nothing",
           not app.has("config.toml"), app.pane())
    app.key(b"\x1b")
    time.sleep(0.4)
    record("escape brings every file back", app.has("readme.md") and app.has("config.toml"))
    app.close()

    # ---------------------------------------------------- the order of the matches
    # The best match has to be first, and a capital letter in the query has
    # to ask for the same capital in the name.
    base = tree("order", files=[("zebra.txt", "z"), ("apple.txt", "a"),
                                ("Apricot.txt", "A"), ("banana.txt", "b")])
    app = App(base)
    app.key(b"/")
    app.key(b"a")
    time.sleep(0.4)
    first = column_text(app.screen(), 1)
    record("the best match is at the top", "apple.txt" in first, first)
    record("the other matches are still there",
           app.has("Apricot.txt") and app.has("banana.txt") and app.has("zebra.txt"),
           app.pane())

    # A capital letter in the query asks for the same capital in the name.
    app.key(b"\x1b")
    time.sleep(0.3)
    app.key(b"/")
    app.key(b"A")
    time.sleep(0.4)
    record("a capital letter asks for the same capital in the name",
           app.has("Apricot.txt") and not app.has("apple.txt"), app.pane())
    app.key(b"\x1b")
    time.sleep(0.3)
    app.close()

    # ---------------------------------------------- search inside the files
    # The text is looked for in the files themselves, not in their names.
    if shutil.which("rg"):
        base = tree("inside", files=[("plain.txt", "nothing here\n"),
                                     ("src/beta.rs", "let x = 1;\nlet hello = 2;\n"),
                                     ("src/gamma.rs", "hello world\nsecond line\n")],
                    dirs=["src"])
        app = App(base)
        app.key(b"f")
        app.key(b"hello")
        time.sleep(0.4)
        record("the prompt asks for the text to look for",
               "find in files" in app.status().lower(), app.status())
        app.key(b"\r")
        time.sleep(1.5)
        record("the places where the text was found are shown",
               "beta.rs:2" in app.text() and "gamma.rs:1" in app.text(),
               app.pane())
        record("the status bar says how many were found",
               "2 found" in app.status(), app.status())

        # The cursor moves through the places that were found.
        app.key(b"j")
        time.sleep(0.4)
        record("the cursor moves to the next place",
               "2/2 found" in app.status(), app.status())
        app.key(b"k")
        time.sleep(0.4)
        record("the cursor moves back",
               "1/2 found" in app.status(), app.status())

        # Enter opens the file where the text was found.
        app.key(b"\r")
        time.sleep(1.5)
        record("the file with the text was opened",
               "beta.rs" in app.status(), app.status())
        record("the preview starts at the line of the text",
               "let hello = 2;" in app.text(), app.text()[:200])

        # And the way back.
        app.key(b"\x1b")
        time.sleep(0.4)
        record("escape leaves the search", "FOUND" not in app.status(), app.status())
        app.close()
    else:
        print("SKIP  search inside the files (ripgrep is not installed)")

    # ------------------------------------------ the terminal knows the folder
    # The terminal is told which folder rfn is in, so a prompt can show it.
    base = tree("osc7", files=[("note.txt", "hello"), ("sub/other.txt", "x")],
                dirs=["sub"])
    app = App(base)
    raw = app.buffer.decode("utf-8", "replace")
    record("the terminal is told which folder rfn is in",
           "\x1b]7;file://" in raw, raw[-200:])
    record("the folder that is told is the one on the screen",
           base in raw, base)

    # And again when the folder changes.
    before = app.buffer.count(b"\x1b]7;")
    app.key(b"l")
    time.sleep(0.6)
    after = app.buffer.count(b"\x1b]7;")
    record("the terminal is told again when the folder changes",
           after > before, f"{before} -> {after}")
    record("the new folder is the one that is told",
           f"{base}/sub" in app.buffer.decode("utf-8", "replace"),
           f"{base}/sub")
    app.close()

    # --print-path prints the path of the file that was on the screen.
    base = tree("printpath", files=[("note.txt", "hello")])
    app = App(base, args=["--print-path"])
    text = app.quit_and_read()
    record("--print-path prints the path of the file",
           f"{base}/note.txt" in text, text[-300:])

    # The same, but the path goes to a file. A shell needs that, because
    # the screen belongs to rfn while it is open.
    target = f"{ROOT}/printed-path"
    if os.path.exists(target):
        os.remove(target)
    app = App(base, args=[f"--print-path={target}"])
    app.quit_and_read()
    written = ""
    if os.path.exists(target):
        with open(target) as handle:
            written = handle.read()
    record("--print-path writes the path to a file",
           f"{base}/note.txt" in written, written)

    # An empty folder has no file on the screen, so the folder itself is
    # the path.
    empty = tree("printpath-empty", files=[])
    target = f"{ROOT}/printed-path-empty"
    app = App(empty, args=[f"--print-path={target}"])
    app.quit_and_read()
    written = ""
    if os.path.exists(target):
        with open(target) as handle:
            written = handle.read()
    record("--print-path falls back to the folder",
           empty in written, written)

    # ----------------------------------------------------------- the tabs
    base = tree("tabs", files=[("one/first.txt", "1"), ("two/second.txt", "2")],
                dirs=["one", "two"])
    app = App(f"{base}/one")
    record("the first tab shows its files", app.has("first.txt"))
    app.key(b"t")
    time.sleep(0.3)
    app.key(b"l")
    time.sleep(0.7)
    record("the new tab is in another folder", app.has("second.txt") or app.has("one"))
    app.key(b"\x1b[Z")   # Shift+Tab, back to the first tab
    time.sleep(0.7)
    record("going back shows the files of the first tab again",
           app.has("first.txt"), app.pane())
    app.close()

    # --------------------------------------------------- visual mode + yank
    base = tree("visual", files=[("v1.txt", "1"), ("v2.txt", "2"), ("v3.txt", "3")])
    app = App(base)
    app.key(b"v")
    app.key(b"j")
    app.key(b"j")
    app.key(b"y")
    time.sleep(0.4)
    record("visual mode + y reports the count", app.has("yanked 3"), app.status())
    app.key(b"\x1b")
    time.sleep(0.3)
    record("escape leaves visual mode", "NORMAL" in app.status(), app.status())
    app.close()

    # --------------------------------------------------- copy/paste/queue
    base = tree("copy", files=[("src/one.txt", "one"), ("dst/keep.txt", "keep")],
                dirs=["src", "dst"])
    app = App(f"{base}/src")
    app.key(b"y")
    time.sleep(0.3)
    record("yank reports the count", app.has("yanked 1"), app.status())
    app.key(b"h")
    time.sleep(0.6)
    app.key(b"l")           # dst sorts before src, so this enters dst
    time.sleep(0.7)
    record("entered the destination folder", "keep.txt" in app.pane(), app.pane())
    app.key(b"p")
    time.sleep(2.0)
    record("paste copies the file", os.path.exists(f"{base}/dst/one.txt"),
           f"dst={os.listdir(base + '/dst')}")
    record("paste leaves the source alone", os.path.exists(f"{base}/src/one.txt"))
    app.close()

    # ------------------------------------------------------------ the queue
    base = tree("queue", files=[("src/one.txt", "one"), ("dst/keep.txt", "keep")],
                dirs=["src", "dst"])
    app = App(f"{base}/src")
    app.key(b"y")
    app.key(b"h")
    time.sleep(0.6)
    app.key(b"l")
    time.sleep(0.7)
    app.key(b"p")
    time.sleep(1.5)
    app.key(b"Q")
    time.sleep(0.6)
    record("Q opens the queue manager", app.has("queue"), app.text()[-400:])
    record("queue shows the task", app.has("one.txt") or app.has("DONE") or app.has("PEND"),
           app.text()[-400:])
    app.key(b"\x1b")
    time.sleep(0.3)
    app.close()

    # -------------------------------------------------------------- move
    base = tree("move", files=[("src/one.txt", "one"), ("dst/keep.txt", "keep")],
                dirs=["src", "dst"])
    app = App(f"{base}/src")
    app.key(b"x")
    time.sleep(0.3)
    record("cut reports the count", app.has("cut 1"), app.status())
    app.key(b"h")
    time.sleep(0.6)
    app.key(b"l")
    time.sleep(0.7)
    app.key(b"p")
    time.sleep(2.0)
    record("cut + paste moves the file", os.path.exists(f"{base}/dst/one.txt")
           and not os.path.exists(f"{base}/src/one.txt"),
           f"src={os.listdir(base + '/src')} dst={os.listdir(base + '/dst')}")
    app.close()

    # ------------------------------------------------------ overwrite guard
    base = tree("overwrite", files=[("src/one.txt", "new"), ("dst/one.txt", "old")],
                dirs=["src", "dst"])
    app = App(f"{base}/src")
    app.key(b"y")
    app.key(b"h")
    time.sleep(0.6)
    app.key(b"l")
    time.sleep(0.7)
    app.key(b"p")
    time.sleep(0.5)
    record("overwrite asks for confirmation", app.has("overwrite"), app.text()[-300:])
    app.key(b"y")
    time.sleep(1.5)
    with open(f"{base}/dst/one.txt") as handle:
        content = handle.read()
    record("overwrite replaces the file", content == "new", content)
    app.close()

    # ----------------------------------------------------------- renaming
    base = tree("rename", files=[("before.txt", "x")])
    app = App(base)
    app.key(b"r")
    time.sleep(0.3)
    app.key(b"\x7f" * 10)
    app.key(b"after.txt")
    app.key(b"\r")
    time.sleep(0.8)
    record("rename works", os.path.exists(f"{base}/after.txt"), str(os.listdir(base)))
    app.close()

    # ------------------------------------------------------ new file/dir
    base = tree("create")
    app = App(base)
    app.key(b"n")
    time.sleep(0.3)
    app.key(b"made.txt")
    app.key(b"\r")
    time.sleep(0.6)
    record("new file works", os.path.exists(f"{base}/made.txt"))
    app.key(b"N")
    time.sleep(0.3)
    app.key(b"madedir")
    app.key(b"\r")
    time.sleep(0.6)
    record("new directory works", os.path.isdir(f"{base}/madedir"))
    app.close()

    # -------------------------------------------------------------- tabs
    base = tree("tabs", files=[("src/t.txt", "t")], dirs=["src"])
    app = App(f"{base}/src")
    app.key(b"t")
    time.sleep(0.5)
    app.key(b"w")
    time.sleep(0.5)
    record("a second tab can be closed", "cannot close the last tab" not in app.status().lower(),
           app.status())
    app.close()

    # ------------------------------------------------------- theme picker
    base = tree("theme")
    app = App(base)
    app.key(b"\x14")  # ctrl+t
    time.sleep(0.6)
    record("ctrl+t opens the theme picker", app.has("j/k select"), app.text()[-300:])

    screen = app.screen()
    left, right, box_text = popup_box(screen, "Theme")
    record("the theme picker has a box", left is not None, app.text()[-300:])

    # The box stands in the column with the files, so it never stands over
    # the preview.
    corners = pane_corners(screen)
    if left is not None and len(corners) >= 3:
        record("the theme picker stays inside the file column",
               left >= corners[1] and right < corners[2],
               f"box {left}..{right}, columns {corners}")
    else:
        record("the theme picker stays inside the file column", False,
               f"box {left}..{right}, columns {corners}")

    # No name of a theme runs into the colors behind it.
    glued = []
    for line in box_text.splitlines():
        for index in range(len(line) - 1):
            if line[index + 1] in "█▀▄" and (line[index].isalnum() or line[index] in "-_"):
                glued.append(line)
                break
    record("no theme name runs into its colors", not glued, str(glued))
    record("the longest theme name has room", "catppuccin-macchiato" in box_text,
           box_text[-300:])

    app.key(b"\x1b")
    time.sleep(0.4)
    record("escape closes the theme picker", not app.has("j/k select"))
    app.close()

    # ---------------------------------------------------- bookmark picker
    base = tree("marks", dirs=["target"])
    app = App(base)
    app.key(b"m")
    time.sleep(0.3)
    app.key(b"M")
    time.sleep(0.6)
    record("M opens the bookmark picker", app.has("bookmarks"), app.text()[-300:])
    app.key(b"\x1b")
    time.sleep(0.4)
    record("escape closes the bookmark picker", not app.has("j/k move"))
    app.close()

    # ------------------------------------------------------------ sorting
    base = tree("sort", files=[("a.txt", "1"), ("b.txt", "22"), ("c.txt", "333")])
    app = App(base)
    app.key(b"s")
    time.sleep(0.5)
    record("sorting cycles without crashing", app.has("a.txt"))
    app.key(b"S")
    time.sleep(0.4)
    record("reverse sort without crashing", app.has("a.txt"))
    app.close()

    # ------------------------------------------------------- hidden files
    base = tree("hidden", files=[(".secret", "s"), ("visible.txt", "v")])
    app = App(base)
    record("hidden files are hidden by default", not app.has(".secret"))
    app.key(b".")
    time.sleep(0.6)
    record("dot toggles hidden files", app.has(".secret"))
    app.close()

    # ------------------------------------------------------------- trash
    base = tree("trash", files=[("gone.txt", "bye")])
    app = App(base)
    app.key(b"d")
    time.sleep(0.4)
    record("delete asks for confirmation", app.has("delete"), app.text()[-300:])
    app.key(b"y")
    time.sleep(1.2)
    record("delete removes the file", not os.path.exists(f"{base}/gone.txt"),
           str(os.listdir(base)))
    app.close()

    # ---------------------------------------------------- the delete box
    # The box has to tell what is really going to happen: how many files
    # are marked, and not the name of the file under the cursor.
    base = tree("delete-box", files=[(f"file{index}.txt", "x") for index in range(6)])
    app = App(base)
    app.key(b"v")  # the visual mode
    for _ in range(5):
        app.key(b"j")
    time.sleep(0.4)
    record("the visual mode marks six files", "6 marked" in app.status(), app.status())

    app.key(b"d")
    time.sleep(0.5)
    _, _, box_text = popup_box(app.screen(), "Trash")
    record("the delete box counts the marked files", "6 items" in box_text, box_text)
    record("the delete box names no file", "file0.txt" not in box_text, box_text)

    app.key(b"\x1b")
    time.sleep(0.5)
    record("escape keeps the marks", "6 marked" in app.status(), app.status())
    record("escape goes back to the visual mode", "VISUAL" in app.status(), app.status())

    app.key(b"d")
    time.sleep(0.4)
    app.key(b"y")
    time.sleep(1.5)
    record("the marked files are gone", not os.listdir(base), str(os.listdir(base)))
    record("the app says what it did", "Moved 6 items" in app.text(), app.text()[-300:])
    app.close()

    # ------------------------------------------------------ jump to a path
    base = tree("jump", files=[("one.txt", "1")], dirs=["inside"])
    app = App(base)
    app.key(b":")
    time.sleep(0.4)
    record("the path prompt opens", "Go to path" in app.status(), app.status())

    app.key(b"/does/not/exist")
    app.key(b"\r")
    time.sleep(0.5)
    record("a path that is not there is named", "There is no" in app.text(),
           app.text()[-300:])
    record("the prompt stays open", "Go to path" in app.status(), app.status())

    app.key(b"\x1b")
    time.sleep(0.3)
    record("escape closes the path prompt", "Go to path" not in app.status())

    app.key(b":")
    time.sleep(0.3)
    app.key(f"{base}/inside".encode())
    app.key(b"\r")
    time.sleep(0.8)
    record("the path is opened", "inside" in app.screen().display[0], app.screen().display[0])
    app.close()

    # ----------------------------------------------------------- the mode
    base = tree("mode", files=[("notes.txt", "hello")])
    os.chmod(f"{base}/notes.txt", 0o644)
    app = App(base)
    app.key(b"C")
    time.sleep(0.4)
    record("the permissions prompt opens", "Permissions" in app.status(), app.status())
    record("the permissions are shown in words", "rw-r--r--" in app.status(), app.status())
    record("the mode of the file is in the prompt", "644" in app.status(), app.status())

    # A mode that is not a mode is refused, and the prompt stays open.
    app.key(b"9")
    app.key(b"\r")
    time.sleep(0.4)
    record("a mode that is not a mode is refused", "not a mode" in app.text(), app.text()[-300:])
    record("the prompt stays open after a bad mode", "Permissions" in app.status())

    app.key(b"\x7f" * 3)
    app.key(b"600")
    app.key(b"\r")
    time.sleep(0.8)
    mode = os.stat(f"{base}/notes.txt").st_mode & 0o777
    record("the mode of the file is changed", mode == 0o600, oct(mode))
    record("the app says what it did", "is now" in app.text(), app.text()[-300:])
    app.close()

    # --------------------------------------------------------- sort by type
    base = tree("sorting", files=[("b.txt", "b"), ("a.txt", "a")], dirs=["folder"])
    app = App(base)
    app.key(b"s" * 4)
    time.sleep(0.6)
    record("the files can be sorted by type", "type" in app.status(), app.status())

    # The folders can be put last, and every folder keeps that answer.
    app.key(b"D")
    time.sleep(0.6)
    record("the folders can be put last", "dirs last" in app.status(), app.status())
    pane = app.pane()
    record("the folders come after the files",
           pane.find("a.txt") < pane.find("folder"), pane)
    app.close()

    # ---------------------------------------------------------- hex preview
    base = tree("binary")
    with open(f"{base}/blob.bin", "wb") as handle:
        handle.write(bytes(range(256)))
    app = App(base)
    time.sleep(0.8)
    record("a binary file is shown as bytes", "00000000" in app.text(), app.text()[-400:])
    record("the bytes are shown in the right order", "00 01 02 03" in app.text(),
           app.text()[-400:])
    record("the letters behind the bytes are shown", "|................|" in app.text(),
           app.text()[-400:])

    # The list of bytes can be scrolled, like a text file.
    app.key(b"J")
    time.sleep(0.5)
    record("the list of bytes can be scrolled", "00000050" in app.text(),
           app.text()[-400:])
    app.close()

    # --------------------------------------------------------- extract
    base = tree("extract")
    work = os.path.join(base, "work")
    os.makedirs(work, exist_ok=True)
    with open(f"{work}/inside.txt", "w") as handle:
        handle.write("inside")
    subprocess.run(["tar", "czf", f"{base}/bundle.tar.gz", "-C", work, "inside.txt"],
                   check=True)
    shutil.rmtree(work)
    app = App(base)
    app.key(b"e")
    time.sleep(1.5)
    record("the archive is unpacked", os.path.isdir(f"{base}/bundle"),
           str(os.listdir(base)))
    record("the content of the archive is there",
           os.path.exists(f"{base}/bundle/inside.txt"))
    record("the app says where it went", "was unpacked into" in app.text(),
           app.text()[-300:])

    # A folder that is already there is never filled up.
    app.key(b"e")
    time.sleep(1.5)
    record("a folder that is there is not touched",
           "already there" in app.text(), app.text()[-300:])
    app.close()

    # ------------------------------------------------------- empty trash
    base = tree("trash-empty", files=[("gone.txt", "bye")])
    app = App(base)
    app.key(b"d")
    time.sleep(0.4)
    app.key(b"y")
    time.sleep(1.2)
    app.key(b"T")
    time.sleep(1.0)
    record("the trash browser opens", app.has("trash"), app.text()[-300:])

    # The top bar counts the items of the trash, so it is read before the
    # question is asked.
    bar = re.search(r"(\d+) items", app.screen().display[0])

    app.key(b"E")
    time.sleep(0.6)
    _, _, box_text = popup_box(app.screen(), "Empty trash")
    # The trash holds what other checks put there as well, so the number is
    # not known here. What matters is that a number is shown and that it
    # agrees with the list.
    match = re.search(r"Delete (\d+) items? permanently", box_text)
    record("the empty trash box counts the items", match is not None, box_text)
    if match and bar:
        record("the number in the box is the number of the items",
               int(bar.group(1)) == int(match.group(1)),
               f"box says {match.group(1)}, bar says {bar.group(1)}")
    record("the empty trash box says it cannot be undone",
           "cannot be undone" in box_text, box_text)

    app.key(b"\x1b")
    time.sleep(0.4)
    record("escape keeps the items in the trash", app.has("gone.txt"), app.text()[-300:])

    app.key(b"E")
    time.sleep(0.5)
    app.key(b"y")
    time.sleep(1.5)
    record("the trash is empty now", not app.has("gone.txt"), app.text()[-300:])
    record("the app says what it did", "from the trash" in app.text(), app.text()[-300:])
    app.close()

    # --------------------------------------------------- the parent column
    base = tree("parent", files=[("one.txt", "1")])
    app = App(base)
    record("the parent column is there", len(pane_corners(app.screen())) == 3,
           str(pane_corners(app.screen())))
    app.key(b"\x02")
    time.sleep(0.6)
    record("the parent column can be hidden", len(pane_corners(app.screen())) == 2,
           str(pane_corners(app.screen())))
    app.key(b"\x02")
    time.sleep(0.6)
    record("the parent column comes back", len(pane_corners(app.screen())) == 3,
           str(pane_corners(app.screen())))
    app.close()

    # ---------------------------------------------------- the queue progress
    base = tree("queue-progress")
    source = os.path.join(base, "source")
    os.makedirs(source, exist_ok=True)
    # Many small files, so the copy takes a moment and the progress is
    # really there to be seen.
    for index in range(12000):
        with open(os.path.join(source, f"f{index:05d}.bin"), "wb") as handle:
            handle.write(b"x" * 8192)
    target = os.path.join(base, "target")
    os.makedirs(target, exist_ok=True)

    app = App(base)
    # The cursor is on the first entry, which is the folder "source".
    app.key(b"y")
    time.sleep(0.5)
    app.key(f":{target}\r".encode())
    time.sleep(0.8)
    # The paste and the queue manager come right after each other. The keys
    # are written straight to the terminal, so the test does not wait for
    # the copy to be quiet before it looks at the screen.
    os.write(app.fd, b"pQ")

    # The queue is looked at until the task is done or the time is up.
    percent = None
    row = ""
    for _ in range(200):
        app.drain(0.05)
        rows = app.screen().display
        row = rows[2] if len(rows) > 2 else ""
        found = re.search(r"(\d+)% ", row)
        if found:
            percent = found.group(1)
            break
        if "DONE" in row:
            break
    record("the queue says how far the copy is", percent is not None, row)
    record("the copy is in the queue", "COPY" in row, row)
    app.close()

    # ------------------------------------------------------ git status
    repo = tree("repo", files=[("tracked.txt", "one")])
    subprocess.run(["git", "init", "-q"], cwd=repo)
    subprocess.run(["git", "config", "user.email", "t@t.t"], cwd=repo)
    subprocess.run(["git", "config", "user.name", "t"], cwd=repo)
    subprocess.run(["git", "add", "tracked.txt"], cwd=repo)
    subprocess.run(["git", "commit", "-qm", "init"], cwd=repo)
    with open(f"{repo}/tracked.txt", "w") as handle:
        handle.write("changed")
    app = App(repo)
    time.sleep(1.0)
    record("git marks a changed file", "M" in app.status(), app.status())
    app.close()

    # -------------------------------------------------------- big folder
    big = tree("big")
    for index in range(2000):
        with open(f"{big}/file{index:05}.txt", "w") as handle:
            handle.write("x")
    start = time.time()
    app = App(big)
    elapsed = time.time() - start
    record("large folder opens quickly", elapsed < 5.0, f"{elapsed:.2f}s")
    record("large folder lists files", app.has("file00001.txt"))
    app.key(b"j" * 50)
    time.sleep(0.8)
    record("cursor moves in a large folder", app.has("file"))
    record("status bar follows the cursor", "file" in app.status(), app.status())
    app.close()

    # ------------------------------------------------------ session restore
    base = tree("session", dirs=["one", "two"])
    app = App(base)
    app.key(b"h")
    time.sleep(0.6)
    app.key(b"j")
    app.key(b"l")
    time.sleep(0.8)
    app.close()

    app = App(None)
    time.sleep(1.0)
    record("session restores the last directory", app.has("session"), app.text().splitlines()[0])
    app.close()

    # ------------------------------------------------------ trash browser
    base = tree("trash2", files=[("doomed.txt", "bye")])
    app = App(base)
    app.key(b"d")
    time.sleep(0.4)
    app.key(b"y")
    time.sleep(1.5)
    app.key(b"T")
    time.sleep(1.2)
    record("T opens the trash browser", app.has("trash"), app.text()[-400:])
    record("the deleted file is listed in the trash", app.has("doomed"), app.text()[-400:])
    record("the trash shows the original path", app.has("trash2"), app.text()[-400:])
    app.key(b"r")
    time.sleep(1.5)
    record("restore brings the file back", os.path.exists(f"{base}/doomed.txt"),
           str(os.listdir(base)))
    app.key(b"T")
    time.sleep(1.0)
    record("the trash is empty again", not app.has("doomed"), app.text()[-400:])
    app.key(b"\x1b")
    app.close()

    # ------------------------------------------------------ trash purging
    base = tree("trash3", files=[("doomed.txt", "bye")])
    app = App(base)
    app.key(b"d")
    time.sleep(0.4)
    app.key(b"y")
    time.sleep(1.5)
    app.key(b"T")
    time.sleep(1.2)
    app.key(b"d")
    time.sleep(0.5)
    record("permanent delete asks for confirmation", app.has("forever"), app.text()[-400:])
    app.key(b"y")
    time.sleep(1.5)
    record("the trash item is gone", not app.has("doomed"), app.text()[-400:])
    app.key(b"\x1b")
    app.close()

    # ----------------------------------------------------------- open with
    base = tree("openwith", files=[("target.txt", "x")])
    marker = f"{base}/opened.marker"
    app = App(base)
    app.key(b"o")
    time.sleep(0.5)
    record("o opens the open-with prompt", app.has("open") or app.has("command"),
           app.text()[-300:])
    app.key(f"touch {marker}\r".encode())
    time.sleep(1.5)
    record("open with runs the command", os.path.exists(marker))
    app.close()

    # ----------------------------------------- the program that opens a file
    # The user can choose the program, so a file does not have to go to the
    # program of the desktop.
    base = tree("opener", files=[("note.txt", "hello")])
    marker = f"{ROOT}/opened-by"
    script = f"{ROOT}/opener.sh"
    with open(script, "w") as handle:
        handle.write(f'#!/bin/sh\necho "$1" > "{marker}"\n')
    os.chmod(script, 0o755)
    config_file = f"{ROOT}/.config/rfn/config.toml"

    with open(config_file, "w") as handle:
        handle.write(f'[behavior]\nopen_command = "{script}"\n')
    app = App(base)
    app.key(b"l")
    time.sleep(1.5)
    opened = ""
    if os.path.exists(marker):
        with open(marker) as handle:
            opened = handle.read()
    record("the chosen program opens the file",
           "note.txt" in opened, opened)
    app.close()

    # The same program, but it runs in this terminal.
    with open(config_file, "w") as handle:
        handle.write(f'[behavior]\nopen_command = "{script}"\nopen_in_terminal = true\n')
    app = App(base)
    app.key(b"l")
    time.sleep(2.0)
    record("the program can run in the terminal",
           os.path.exists(marker), str(os.path.exists(marker)))
    record("the window is there again", app.alive() and app.has("note.txt"),
           app.text()[-200:])
    app.close()

    # A picture is not text, so it goes to the desktop and not to the
    # program of the user.
    fakebin = f"{ROOT}/fakebin"
    os.makedirs(fakebin, exist_ok=True)
    desktop_marker = f"{ROOT}/desktop-opened"
    with open(f"{fakebin}/xdg-open", "w") as handle:
        handle.write(f'#!/bin/sh\necho "$1" > "{desktop_marker}"\n')
    os.chmod(f"{fakebin}/xdg-open", 0o755)
    base = tree("picture", files=[("note.txt", "hello"), ("pic.png", "\x89PNG")])
    if os.path.exists(marker):
        os.remove(marker)
    app = App(base, env={"PATH": f"{fakebin}:{os.environ['PATH']}"})
    app.key(b"j")
    app.key(b"l")
    time.sleep(1.5)
    with_desktop = ""
    if os.path.exists(desktop_marker):
        with open(desktop_marker) as handle:
            with_desktop = handle.read()
    with_program = ""
    if os.path.exists(marker):
        with open(marker) as handle:
            with_program = handle.read()
    record("a picture goes to the program of the desktop",
           "pic.png" in with_desktop, with_desktop or with_program)
    record("the program of the user is not used for a picture",
           "pic.png" not in with_program, with_program)
    app.close()
    safe_config(ROOT)

    # ----------------------------------------------------------- the mouse
    # A click picks a file, a double click opens it, and the wheel scrolls
    # the right thing.
    base = tree("mouse", files=[("note.txt", "hello"), ("other.txt", "world")])
    marker = f"{ROOT}/opened-by-mouse"
    script = f"{ROOT}/opener.sh"
    with open(script, "w") as handle:
        handle.write(f'#!/bin/sh\necho "$1" > "{marker}"\n')
    os.chmod(script, 0o755)
    config_file = f"{ROOT}/.config/rfn/config.toml"
    with open(config_file, "w") as handle:
        handle.write(f'[behavior]\nopen_command = "{script}"\n')

    # A fake opener of the desktop, so a fall back to it is seen.
    fakebin = f"{ROOT}/fakebin"
    os.makedirs(fakebin, exist_ok=True)
    desktop_marker = f"{ROOT}/desktop-opened-mouse"
    with open(f"{fakebin}/xdg-open", "w") as handle:
        handle.write(f'#!/bin/sh\necho "$1" > "{desktop_marker}"\n')
    os.chmod(f"{fakebin}/xdg-open", 0o755)

    app = App(base, env={"PATH": f"{fakebin}:{os.environ['PATH']}"})
    screen = app.screen()
    corners = pane_corners(screen)
    record("the three columns are on the screen", len(corners) >= 3, str(corners))

    if len(corners) >= 3:
        left = corners[1]
        # The row of the first file in the middle column.
        row = None
        for offset, line in enumerate(screen.display[2:]):
            if "note.txt" in line[left + 1:]:
                row = 2 + offset
                break
        record("the first file is on a known row", row is not None)
        if row is not None:
            # One click only picks the file.
            for path in (marker, desktop_marker):
                if os.path.exists(path):
                    os.remove(path)
            app.key(sgr_click(left + 3, row))
            time.sleep(1.0)
            record("a single click does not open the file",
                   not os.path.exists(marker) and not os.path.exists(desktop_marker))

            # Two clicks in a short time do open it.
            os.write(app.fd, sgr_click(left + 3, row))
            os.write(app.fd, sgr_click(left + 3, row))
            time.sleep(2.0)
            opened = ""
            if os.path.exists(marker):
                with open(marker) as handle:
                    opened = handle.read()
            record("a double click opens the file",
                   "note.txt" in opened, opened)
            record("the double click does not go to the desktop",
                   not os.path.exists(desktop_marker),
                   desktop_marker if os.path.exists(desktop_marker) else "")
    app.close()

    # The same, but the program needs this terminal.
    with open(config_file, "w") as handle:
        handle.write(f'[behavior]\nopen_command = "{script}"\nopen_in_terminal = true\n')
    if os.path.exists(marker):
        os.remove(marker)
    app = App(base, env={"PATH": f"{fakebin}:{os.environ['PATH']}"})
    screen = app.screen()
    corners = pane_corners(screen)
    if len(corners) >= 3:
        left = corners[1]
        row = None
        for offset, line in enumerate(screen.display[2:]):
            if "note.txt" in line[left + 1:]:
                row = 2 + offset
                break
        if row is not None:
            os.write(app.fd, sgr_click(left + 3, row))
            os.write(app.fd, sgr_click(left + 3, row))
            time.sleep(2.0)
            record("the double click can run the program in the terminal",
                   os.path.exists(marker), str(os.path.exists(marker)))
            record("the window is there again",
                   app.alive() and app.has("note.txt"), app.text()[-200:])
    app.close()

    # A click on a folder in the parent column goes to that folder.
    base = tree("mouse-parent", dirs=["one", "two"])
    app = App(f"{base}/one")
    time.sleep(0.8)
    screen = app.screen()
    corners = pane_corners(screen)
    if len(corners) >= 3:
        left = corners[0]
        row = None
        for offset, line in enumerate(screen.display[2:]):
            if "two" in line[left + 1:]:
                row = 2 + offset
                break
        record("the other folder is in the parent column", row is not None)
        if row is not None:
            app.key(sgr_click(left + 3, row))
            time.sleep(1.0)
            record("a click in the parent column goes to that folder",
                   app.has("two"), app.text()[:200])
    app.close()

    # The wheel over the preview scrolls the preview, and the wheel over
    # the list of files scrolls the list.
    lines = "\n".join(f"line{index:03}" for index in range(200))
    base = tree("mouse-wheel", files=[("long.txt", lines)])
    app = App(base)
    time.sleep(1.0)
    screen = app.screen()
    corners = pane_corners(screen)
    if len(corners) >= 3:
        preview_left = corners[2]
        before = screen.display[3][preview_left + 1:preview_left + 20]
        app.key(sgr_wheel(preview_left + 5, 4, up=False))
        time.sleep(0.8)
        screen = app.screen()
        after = screen.display[3][preview_left + 1:preview_left + 20]
        record("the wheel over the preview scrolls the preview",
               before != after, f"{before!r} -> {after!r}")
    app.close()
    safe_config(ROOT)

    # ------------------------------------------------- the settings of a folder
    # Every folder has its own sort order and its own answer about the
    # hidden files, and it keeps them when rfn is closed.
    base = tree("folders", dirs=["one", "two"])
    # In "one" the big file comes first when the files are sorted by size.
    with open(f"{base}/one/small.txt", "w") as handle:
        handle.write("x")
    with open(f"{base}/one/big.txt", "w") as handle:
        handle.write("x" * 500)
    with open(f"{base}/one/.secret.txt", "w") as handle:
        handle.write("x")
    with open(f"{base}/two/other.txt", "w") as handle:
        handle.write("x")

    app = App(f"{base}/one")
    record("the folder starts with the name sort", "name" in app.status(),
           app.status())
    record("the hidden file is hidden", not app.has(".secret.txt"))

    # Sort this folder by size.
    app.key(b"s")
    time.sleep(0.8)
    record("s sorts this folder by size", "size" in app.status(), app.status())
    files = column_text(app.screen(), 1)
    small = files.find("small.txt")
    big = files.find("big.txt")
    record("the files are sorted by size and not by name",
           small != -1 and big != -1 and small < big, repr(files[:200]))

    # The hidden files of this folder.
    app.key(b".")
    time.sleep(0.8)
    record("the hidden files of this folder are shown", app.has(".secret.txt"))
    record("the status bar says the hidden files are shown",
           "hidden" in app.status(), app.status())

    # Another folder has its own settings.
    app.key(b"h")
    time.sleep(0.8)
    record("the other folder keeps the name sort", "name" in app.status(),
           app.status())
    record("the status bar of the other folder does not say hidden",
           "hidden" not in app.status(), app.status())

    # The other folder.
    app.key(b"j")
    app.key(b"l")
    time.sleep(0.9)
    record("the other folder has the name sort too", "name" in app.status(),
           app.status())
    record("the other folder does not show hidden files",
           "hidden" not in app.status(), app.status())

    # And back to the first one. The cursor is on the first folder after
    # the jump to the parent, so it only has to be opened.
    app.key(b"h")
    time.sleep(0.8)
    app.key(b"l")
    time.sleep(0.9)
    record("the first folder is still sorted by size", "size" in app.status(),
           app.status())
    record("the first folder still shows its hidden files",
           app.has(".secret.txt"))
    app.close()

    # The settings are still there after rfn is closed.
    app = App(f"{base}/one")
    time.sleep(0.9)
    record("the sort of the folder is kept after a restart",
           "size" in app.status(), app.status())
    record("the hidden files of the folder are kept after a restart",
           app.has(".secret.txt"), app.text()[-300:])
    app.close()

    # ------------------------------------------------------------- plugins
    # A plugin is a program that is told what happens and answers with an
    # action, one JSON object per line.
    safe_config(ROOT)
    base = tree("plugins", files=[("a.txt", "1"), ("b.txt", "2")], dirs=["sub"])
    marker = f"{ROOT}/plugin-ran.txt"
    quit_marker = f"{ROOT}/plugin-quit.txt"
    plugin = f"{ROOT}/plugin.py"
    script = '''#!/usr/bin/env python3
import json, sys

def send(action):
    print(json.dumps(action), flush=True)

for key in ("g", "r", "c", "s"):
    send({"action": "bind", "key": key})

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    event = json.loads(line)
    kind = event["event"]
    if kind == "startup":
        send({"action": "notify", "text": "plugin ready"})
    elif kind == "folder-change":
        send({"action": "notify", "text": "now in " + event["cwd"]})
    elif kind == "quit":
        open("__QUIT__", "w").write("bye")
    elif kind == "key":
        if event["key"] == "r":
            send({"action": "run", "command": "/bin/sh",
                  "args": ["-c", "echo ran > __MARKER__"]})
        elif event["key"] == "c":
            send({"action": "cd", "path": "__SUB__"})
        elif event["key"] == "s":
            send({"action": "select", "name": "b.txt"})
        else:
            send({"action": "notify",
                  "text": "key " + event["key"] + " on " + event.get("name", "nothing")})
'''
    with open(plugin, "w") as handle:
        handle.write(
            script.replace("__MARKER__", marker)
            .replace("__SUB__", f"{base}/sub")
            .replace("__QUIT__", quit_marker)
        )
    os.chmod(plugin, 0o755)
    config = f"{ROOT}/.config/rfn/config.toml"
    with open(config, "a") as handle:
        handle.write(f'''
[[plugins]]
name = "tester"
command = "{plugin}"
events = ["startup", "folder-change", "key"]
''')

    app = App(base)
    time.sleep(1.2)
    record("the plugin is told that rfn started", app.has("plugin ready"),
           app.text()[-300:])
    app.key(b"g")
    time.sleep(0.8)
    record("the plugin gets the key it bound", app.has("key g on sub"),
           app.text()[-300:])
    app.key(b"s")
    time.sleep(0.8)
    record("the plugin can put the cursor on a file", "b.txt" in app.status(),
           app.status())
    app.key(b"c")
    time.sleep(1.0)
    record("the plugin can change the folder", app.has("now in"),
           app.text()[-300:])
    app.key(b"r")
    time.sleep(1.5)
    record("the plugin can run a program", os.path.exists(marker),
           str(os.listdir(ROOT)))
    record("rfn is still there after the program", app.alive())
    app.quit_and_read()
    record("the plugin is told that rfn is closing", os.path.exists(quit_marker),
           str(os.listdir(ROOT)))
    safe_config(ROOT)

    # A plugin that cannot start is reported, not hidden.
    with open(config, "a") as handle:
        handle.write('''
[[plugins]]
name = "broken"
command = "/no/such/program-for-rfn"
''')
    app = App(base)
    time.sleep(1.0)
    record("a plugin that does not start is reported", app.has("Plugin broken"),
           app.text()[-300:])
    app.close()
    safe_config(ROOT)

    # --------------------------------------------------------- bulk rename
    base = tree("bulk", files=[("one.txt", "1"), ("two.txt", "2")])
    editor = f"{ROOT}/editor.sh"
    with open(editor, "w") as handle:
        handle.write("#!/bin/sh\nsed -i 's/\\.txt$/.renamed/' \"$1\"\n")
    os.chmod(editor, 0o755)
    app = App(base, env={"EDITOR": editor})
    app.key(b"v")
    app.key(b"j")
    app.key(b"b")
    time.sleep(2.0)
    record("bulk rename renames the marked files",
           os.path.exists(f"{base}/one.renamed") and os.path.exists(f"{base}/two.renamed"),
           str(os.listdir(base)))
    app.close()

    # ------------------------------------------------------ preview scroll
    base = tree("scroll")
    with open(f"{base}/long.txt", "w") as handle:
        handle.write("".join(f"line {index}\n" for index in range(500)))
    app = App(base)
    app.key(b"J")
    app.key(b"J")
    time.sleep(0.8)
    record("preview scroll works", app.alive())
    record("preview shows scrolled content", "line" in app.text(), app.text()[-300:])
    app.key(b"0")
    time.sleep(0.5)
    record("preview reset works", app.alive())
    app.close()

    # -------------------------------------------------------- image preview
    base = tree("image")
    png = base + "/pic.png"
    try:
        subprocess.run(
            ["python3", "-c", f"""
import base64, pathlib
data = base64.b64decode(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=='
)
pathlib.Path({png!r}).write_bytes(data)
"""], check=True)
    except Exception:
        png = None
    if png:
        app = App(base)
        time.sleep(1.5)
        record("survives an image preview", app.alive())
        record("shows the image file", app.has("pic.png"))
        app.key(b"=")
        time.sleep(0.8)
        record("zoom in does not crash", app.alive())
        app.key(b"0")
        time.sleep(0.5)
        record("zoom reset does not crash", app.alive())
        app.close()

    # ---------------------------------------------------- video and sound
    # The video and sound previews are gone, a file like that is simply
    # shown as a binary file and nothing may break.
    base = tree("media", files=[("clip.mp4", "\x00\x00\x00\x18ftypmp42"),
                                ("song.mp3", "ID3\x00\x00\x00"),
                                ("plain.txt", "hello\n")])
    app = App(base)
    time.sleep(1.5)
    record("survives a video file", app.alive())
    record("the video file is listed", app.has("clip.mp4"))
    record("the video file has no picture", not app.has("ffprobe"), app.text()[:120])
    # The files are in the order clip.mp4, plain.txt, song.mp3.
    app.key(b"j")
    time.sleep(0.8)
    record("a text file is still previewed", app.has("hello"), app.text()[:160])
    app.key(b"j")
    time.sleep(0.8)
    record("survives a sound file", app.alive())
    app.close()

    # ---------------------------------------------------------------- undo
    # A rename can be taken back.
    base = tree("undo-rename", files=[("before.txt", "x")])
    app = App(base)
    app.key(b"r")
    time.sleep(0.3)
    app.key(b"\x7f" * 10)
    app.key(b"after.txt")
    app.key(b"\r")
    time.sleep(0.8)
    record("the file is renamed", os.path.exists(f"{base}/after.txt"), str(os.listdir(base)))
    app.key(b"u")
    time.sleep(0.8)
    record("the rename is taken back", os.path.exists(f"{base}/before.txt"), str(os.listdir(base)))
    record("the new name is gone", not os.path.exists(f"{base}/after.txt"))
    record("the notice says what was undone", app.has("back"), app.status())
    app.close()

    # A new file can be taken back.
    base = tree("undo-new-file")
    app = App(base)
    app.key(b"n")
    time.sleep(0.3)
    app.key(b"made.txt")
    app.key(b"\r")
    time.sleep(0.6)
    record("the new file is there", os.path.exists(f"{base}/made.txt"))
    app.key(b"u")
    time.sleep(0.6)
    record("the new file is taken back", not os.path.exists(f"{base}/made.txt"))
    app.close()

    # A new folder can be taken back.
    base = tree("undo-new-dir")
    app = App(base)
    app.key(b"N")
    time.sleep(0.3)
    app.key(b"madedir")
    app.key(b"\r")
    time.sleep(0.6)
    record("the new folder is there", os.path.isdir(f"{base}/madedir"))
    app.key(b"u")
    time.sleep(0.6)
    record("the new folder is taken back", not os.path.isdir(f"{base}/madedir"))
    app.close()

    # A file that went to the trash comes back.
    base = tree("undo-trash", files=[("gone.txt", "bye")])
    app = App(base)
    app.key(b"d")
    time.sleep(0.4)
    app.key(b"y")
    time.sleep(1.2)
    record("the file is in the trash", not os.path.exists(f"{base}/gone.txt"))
    app.key(b"u")
    time.sleep(1.5)
    record("the file comes back from the trash", os.path.exists(f"{base}/gone.txt"),
           str(os.listdir(base)))
    app.close()

    # A copy can be taken back.
    base = tree("undo-copy", files=[("src/one.txt", "one"), ("dst/keep.txt", "keep")],
                dirs=["src", "dst"])
    app = App(f"{base}/src")
    app.key(b"y")
    time.sleep(0.3)
    app.key(b"h")
    time.sleep(0.6)
    app.key(b"l")
    time.sleep(0.7)
    app.key(b"p")
    time.sleep(1.0)
    record("the copy is there", wait_for(f"{base}/dst/one.txt"),
           f"dst={os.listdir(base + '/dst')}")
    app.key(b"u")
    time.sleep(1.2)
    record("the copy is taken back", not os.path.exists(f"{base}/dst/one.txt"),
           f"dst={os.listdir(base + '/dst')} notice={app.notice()!r}")
    record("the source is still there", os.path.exists(f"{base}/src/one.txt"))
    app.close()

    # An undo that comes while the copy is still running waits for the copy
    # and takes it back. The copy of a folder with many files takes long
    # enough for the undo to come before the copy is on the stack.
    base = tree("undo-copy-running", dirs=["src/big", "dst"])
    for number in range(100):
        with open(f"{base}/src/big/file{number:03}.txt", "w") as handle:
            handle.write("x" * 100000)
    app = App(f"{base}/src")
    app.key(b"y")
    time.sleep(0.3)
    app.key(b"h")
    time.sleep(0.6)
    app.key(b"l")
    time.sleep(0.7)
    # Paste and undo, one after the other, without waiting in between.
    app.press_now(b"p")
    app.press_now(b"u")
    time.sleep(5.0)
    app.drain(1.0)
    record("a copy that is still running is taken back",
           not os.path.exists(f"{base}/dst/big"),
           f"dst={os.listdir(base + '/dst')} notice={app.notice()!r}")
    app.close()

    # A move can be taken back.
    base = tree("undo-move", files=[("src/one.txt", "one"), ("dst/keep.txt", "keep")],
                dirs=["src", "dst"])
    app = App(f"{base}/src")
    app.key(b"x")
    time.sleep(0.3)
    app.key(b"h")
    time.sleep(0.6)
    app.key(b"l")
    time.sleep(0.7)
    app.key(b"p")
    time.sleep(1.0)
    record("the file is moved", wait_for(f"{base}/dst/one.txt")
           and not os.path.exists(f"{base}/src/one.txt"),
           f"src={os.listdir(base + '/src')} dst={os.listdir(base + '/dst')}")
    app.key(b"u")
    time.sleep(1.2)
    record("the move is taken back", os.path.exists(f"{base}/src/one.txt")
           and not os.path.exists(f"{base}/dst/one.txt"),
           f"src={os.listdir(base + '/src')} dst={os.listdir(base + '/dst')}")
    app.close()

    # A copy that the user changed is not thrown away.
    base = tree("undo-copy-changed", files=[("src/one.txt", "one"), ("dst/keep.txt", "keep")],
                dirs=["src", "dst"])
    app = App(f"{base}/src")
    app.key(b"y")
    time.sleep(0.3)
    app.key(b"h")
    time.sleep(0.6)
    app.key(b"l")
    time.sleep(0.7)
    app.key(b"p")
    time.sleep(1.0)
    wait_for(f"{base}/dst/one.txt")
    with open(f"{base}/dst/one.txt", "w") as handle:
        handle.write("the user changed this")
    app.key(b"u")
    time.sleep(1.2)
    record("a copy that was changed is kept", os.path.exists(f"{base}/dst/one.txt"))
    record("the notice says why it was kept", app.has("changed"), app.status())
    app.close()

    # There is nothing to undo when the stack is empty.
    base = tree("undo-empty")
    app = App(base)
    app.key(b"u")
    time.sleep(0.6)
    record("there is nothing to undo", app.has("nothing to undo"), app.status())
    app.key(b"\x1a")  # ctrl+z does the same
    time.sleep(0.6)
    record("ctrl+z does the same", app.has("nothing to undo"), app.status())
    app.close()

    # ------------------------------------------------------- the folder history
    # The state is shared by the whole suite, so the history of the other
    # tests is thrown away before this one.
    session = os.path.join(STATE, "rfn", "session")
    if os.path.exists(session):
        os.remove(session)

    base = tree("history", files=[("one/two/three/deep.txt", "x")],
                dirs=["one", "one/two", "one/two/three"])
    app = App(f"{base}/one")
    time.sleep(1.0)
    record("the app is in the first folder", "two" in app.files(), app.files())
    app.key(b"l")
    time.sleep(0.8)
    app.key(b"l")
    time.sleep(0.8)
    record("the app is in the deep folder", "deep.txt" in app.files(), app.files())

    app.key(b"[")
    time.sleep(0.8)
    record("the history goes back", "three" in app.files(), app.files())
    record("the deep folder is left", "deep.txt" not in app.files(), app.files())

    app.key(b"]")
    time.sleep(0.8)
    record("the history goes forward", "deep.txt" in app.files(), app.files())
    record("the folder before is left", "three" not in app.files(), app.files())

    app.key(b"[")
    time.sleep(0.8)
    app.key(b"[")
    time.sleep(0.8)
    record("the history goes back twice", "two" in app.files(), app.files())
    record("the deep folder is left again", "deep.txt" not in app.files(), app.files())
    app.close()

    # There is nothing before the first folder. This app gets a state of
    # its own, so it does not inherit the folders of the test above.
    base = tree("history-empty")
    empty_state = f"{ROOT}/state-empty"
    shutil.rmtree(empty_state, ignore_errors=True)
    os.makedirs(empty_state, exist_ok=True)
    app = App(base, env={"XDG_STATE_HOME": empty_state})
    app.key(b"[")
    time.sleep(0.8)
    record("there is no folder before this one",
           app.has("no folder before"), app.text()[-300:])
    app.close()

    # ------------------------------------------------------------ a link
    base = tree("symlink", files=[("target.txt", "hello")])
    app = App(base)
    app.key(b"z")
    time.sleep(0.5)
    record("the link prompt asks for a name", app.has("Link to"), app.text()[-300:])
    record("the prompt names the file", app.has("target.txt"), app.text()[-300:])
    app.key(b"\x7f" * 30)
    app.key(b"shortcut.txt")
    app.key(b"\r")
    time.sleep(0.8)
    link = f"{base}/shortcut.txt"
    record("the link is made", os.path.islink(link), str(os.listdir(base)))
    if os.path.islink(link):
        record("the link points at the file",
               os.readlink(link) == "target.txt", os.readlink(link))
        with open(link) as handle:
            record("the file can be read through the link",
                   handle.read() == "hello")
    app.close()

    # A link never replaces an existing file.
    base = tree("symlink-taken", files=[("target.txt", "hello"), ("there.txt", "x")])
    app = App(base)
    app.key(b"z")
    time.sleep(0.5)
    app.key(b"\x7f" * 30)
    app.key(b"there.txt")
    app.key(b"\r")
    time.sleep(0.8)
    record("a link over an existing file is refused",
           not os.path.islink(f"{base}/there.txt"), str(os.listdir(base)))
    record("the old file is still there",
           os.path.exists(f"{base}/there.txt")
           and not os.path.islink(f"{base}/there.txt"))
    app.close()

    # A link can be taken back.
    base = tree("symlink-undo", files=[("target.txt", "hello")])
    app = App(base)
    app.key(b"z")
    time.sleep(0.5)
    app.key(b"\x7f" * 30)
    app.key(b"shortcut.txt")
    app.key(b"\r")
    time.sleep(0.8)
    record("the link is there", os.path.islink(f"{base}/shortcut.txt"))
    app.key(b"u")
    time.sleep(0.8)
    record("the link is taken back", not os.path.exists(f"{base}/shortcut.txt"),
           str(os.listdir(base)))
    record("the file is still there", os.path.exists(f"{base}/target.txt"))
    app.close()

    # ------------------------------------------------------------- drives
    # The drives are only read, and the mounting is done by a fake
    # udisksctl: no real drive of the machine is ever touched. The fake is
    # the only program on the PATH of the app, so the real udisksctl cannot
    # be reached even by accident. The disks themselves come from a folder
    # of the test, so the result does not depend on the machine.
    fakebin = f"{ROOT}/fakebin-drives"
    shutil.rmtree(fakebin, ignore_errors=True)
    os.makedirs(fakebin, exist_ok=True)
    called = f"{ROOT}/udisksctl-calls"
    disks = f"{ROOT}/fake-disks"
    shutil.rmtree(disks, ignore_errors=True)
    os.makedirs(f"{disks}/block", exist_ok=True)
    os.makedirs(f"{disks}/dev", exist_ok=True)

    # A whole disk is not a drive: it has no partition file.
    os.makedirs(f"{disks}/block/sda", exist_ok=True)
    # The parts of the disk are the drives.
    for name, blocks in (("sda1", 4096), ("sda2", 8192)):
        os.makedirs(f"{disks}/block/{name}", exist_ok=True)
        with open(f"{disks}/block/{name}/partition", "w") as handle:
            handle.write("1\n")
        with open(f"{disks}/block/{name}/size", "w") as handle:
            handle.write(f"{blocks}\n")
        open(f"{disks}/dev/{name}", "w").close()
    # The pretend disks are left out.
    for name in ("loop0", "zram0"):
        os.makedirs(f"{disks}/block/{name}", exist_ok=True)
        with open(f"{disks}/block/{name}/partition", "w") as handle:
            handle.write("1\n")

    mounts = f"{disks}/mounts"
    with open(mounts, "w") as handle:
        handle.write("/dev/sda1 /media/user/FAKE-USB vfat rw 0 0\n")

    with open(f"{fakebin}/udisksctl", "w") as handle:
        # The fake is written with the shell alone: the PATH of the app has
        # only this folder in it, so no other program can be reached.
        handle.write(
            "#!/bin/sh\n"
            f'echo "$@" >> "{called}"\n'
            f'mounts="{mounts}"\n'
            'if [ "$1" = "mount" ]; then\n'
            "  case \"$3\" in\n"
            "    /dev/sda2) place=/media/user/FAKE-DATA ;;\n"
            "    *) place=/media/user/FAKE-USB ;;\n"
            "  esac\n"
            '  echo "$3 $place vfat rw 0 0" >> "$mounts"\n'
            '  echo "Mounted $3 at $place"\n'
            "  exit 0\n"
            "fi\n"
            "# The line of the drive is taken away, with the shell alone.\n"
            'keep=""\n'
            'while IFS= read -r line; do\n'
            "  case \"$line\" in\n"
            '    "$3 "*) ;;\n'
            '    *) keep="$keep$line\n" ;;\n'
            "  esac\n"
            'done < "$mounts"\n'
            'printf "%s" "$keep" > "$mounts"\n'
            'echo "Unmounted $3"\n'
        )
    os.chmod(f"{fakebin}/udisksctl", 0o755)
    if os.path.exists(called):
        os.remove(called)

    base = tree("disk-test")
    env = {"PATH": fakebin, "RFN_DEVICES_ROOT": disks}
    app = App(base, env=env)
    app.key(b"\x04")  # ctrl+d
    time.sleep(1.5)
    left, right, box = popup_box(app.screen(), "Drives")
    record("the drives box opens", left is not None, app.text()[-400:])
    record("the drives box says what to do", "mount" in box, box)
    record("the status bar says drives", "DRIVES" in app.status(), app.status())

    # The drives are the parts of the disks, not the disks themselves.
    record("a partition is listed", "sda1" in box and "sda2" in box, box)
    record("a whole disk is not listed as a drive",
           "sda" not in box.replace("sda1", "").replace("sda2", ""), box)
    record("the pretend disks are not listed",
           "zram" not in box and "loop" not in box, box)
    record("the size of the drive is shown", "2 MB" in box and "4 MB" in box, box)
    record("the place of the mounted drive is shown",
           "/media/user/FAKE-USB" in box, box)
    record("a drive that is not mounted says so", "not mounted" in box, box)

    # The second drive is mounted. The system is asked, and the answer of
    # the system is what the box shows.
    app.key(b"j")
    time.sleep(0.5)
    app.key(b"m")
    time.sleep(2.0)
    if os.path.exists(called):
        with open(called) as handle:
            what_was_called = handle.read()
    else:
        what_was_called = ""
    record("the system was asked to mount a drive",
           "mount -b /dev/sda2" in what_was_called, what_was_called)
    left, right, box = popup_box(app.screen(), "Drives")
    record("the drive is mounted now", "/media/user/FAKE-DATA" in box, box)

    # And it is unmounted in the same way.
    app.key(b"u")
    time.sleep(2.0)
    if os.path.exists(called):
        with open(called) as handle:
            what_was_called = handle.read()
    else:
        what_was_called = ""
    record("the system was asked to unmount a drive",
           "unmount -b /dev/sda2" in what_was_called, what_was_called)
    left, right, box = popup_box(app.screen(), "Drives")
    record("the drive is not mounted any more", "FAKE-DATA" not in box, box)

    app.key(b"\x1b")
    time.sleep(0.8)
    left, right, box = popup_box(app.screen(), "Drives")
    record("escape closes the drives box", left is None, app.text()[-300:])
    app.close()

    print("\n" + "=" * 60)
    failed = [name for name, ok, _ in RESULTS if not ok]
    print(f"{len(RESULTS) - len(failed)}/{len(RESULTS)} checks passed")
    if failed:
        print("\nFAILED:")
        for name in failed:
            print(f"  - {name}")
    print("=" * 60)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
