#!/usr/bin/env python3
"""Checks for the list that only draws the rows that are on the screen.

A folder with many files used to cost the same on every key press, because
every file was turned into a row before the window was drawn. These checks
make sure the fast path stays fast and that the scrolling still lands on the
right file.

Run with:  python3 tests/scroll_suite.py
Every check prints PASS/FAIL and the script exits non-zero if anything failed.
"""

import os
import pty
import re
import select
import shutil
import signal
import struct
import sys
import termios
import fcntl
import time

RFN = os.environ.get("RFN_BIN", "/home/aashmanr/.local/bin/rfn")
ROOT = "/tmp/opencode/rfn-scroll"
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


class App:
    """A running rfn instance inside a pty."""

    def __init__(self, path=None, env=None):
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
            args = [RFN]
            if path:
                args.append(path)
            os.execv(RFN, args)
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

    def screen(self):
        screen = pyte.Screen(COLS, ROWS)
        pyte.Stream(screen).feed(self.buffer.decode("utf-8", "replace"))
        return screen

    def text(self):
        return "\n".join(line.rstrip() for line in self.screen().display)

    def status(self):
        return self.screen().display[ROWS - 1].rstrip()

    def pane(self):
        """The middle column (current directory) as plain text."""
        return "\n".join(self.screen().display[1:ROWS - 2])

    def has(self, needle):
        return needle.lower() in self.text().lower()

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


def many_files(name, count):
    """A folder with a lot of files in it."""
    base = os.path.join(ROOT, name)
    shutil.rmtree(base, ignore_errors=True)
    os.makedirs(base, exist_ok=True)
    for i in range(count):
        with open(os.path.join(base, f"file{i:04}.txt"), "w") as handle:
            handle.write("x")
    return base


def pane_geometry(screen):
    """Where the current directory is on the screen.

    The columns are told apart by their corners: parent, current, preview.
    """
    row = screen.display[1]
    corners = [i for i, char in enumerate(row) if char == "╭"]
    if len(corners) < 2:
        return None
    left = corners[1]
    return left, 1  # column of the border, row of the border


def file_rows(screen):
    """The files that are visible in the current column, top to bottom."""
    geometry = pane_geometry(screen)
    if geometry is None:
        return []
    left, top = geometry
    rows = []
    for row in screen.display[top + 1:]:
        # The icon comes before the name, so the name is looked for.
        found = re.search(r"file\d+\.txt", row[left + 1:])
        if found:
            rows.append(found.group(0))
    return rows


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

    # ------------------------------------------------------------ scrolling
    folder = many_files("many", 300)
    app = App(folder)

    record("the big folder is listed", app.has("file0000.txt"))
    record("the cursor starts at the top", "file0000.txt" in app.status(), app.status())

    app.key(b"G")
    record("G jumps to the last file", "file0299.txt" in app.status(), app.status())
    record("the last file is on the screen", app.has("file0299.txt"))

    visible = file_rows(app.screen())
    record("the top of the window moved with the cursor",
           bool(visible) and visible[0] != "file0000.txt",
           f"first visible row is {visible[0] if visible else 'nothing'}")
    record("the window shows the end of the list",
           bool(visible) and visible[-1] == "file0299.txt",
           f"last visible row is {visible[-1] if visible else 'nothing'}")

    app.key(b"\x1b[H")  # Home
    record("Home goes back to the first file", "file0000.txt" in app.status(), app.status())
    record("the window shows the start of the list again",
           bool(file_rows(app.screen())) and file_rows(app.screen())[0] == "file0000.txt")

    app.key(b"\x1b[6~")  # PageDown
    record("PageDown moves a page down", "file0000.txt" not in app.status(), app.status())

    app.key(b"\x1b[5~")  # PageUp
    record("PageUp moves back", "file0000.txt" in app.status(), app.status())

    # k on the first file wraps around to the last one.
    app.key(b"k")
    record("k on the first file goes to the last one", "file0299.txt" in app.status(), app.status())
    app.key(b"j")
    record("j on the last file goes back to the first one",
           "file0000.txt" in app.status(), app.status())

    # ----------------------------------------------------------- the mouse
    # A click has to land on the file that is really under the pointer, even
    # after the list was scrolled.
    app.key(b"G")
    screen = app.screen()
    geometry = pane_geometry(screen)
    visible = file_rows(screen)
    ok = geometry is not None and len(visible) > 3
    record("the rows of the window can be found", ok)
    if ok:
        left, top = geometry
        wanted = visible[2]
        row_on_screen = None
        for offset, line in enumerate(screen.display[top + 1:]):
            if re.search(re.escape(wanted), line[left + 1:]):
                row_on_screen = top + 1 + offset
                break
        record("the wanted file is on a known row", row_on_screen is not None)
        if row_on_screen is not None:
            # SGR mouse: CSI < button ; column ; row M, both 1 based.
            click = f"\x1b[<0;{left + 3};{row_on_screen + 1}M".encode()
            app.key(click)
            record("a click picks the file under the pointer",
                   wanted in app.status(), f"wanted {wanted}, status says {app.status()}")

    app.close()

    # ------------------------------------------------------------- speed
    big = many_files("huge", 5000)
    app = App(big)
    record("the huge folder is listed", app.has("file0000.txt"))

    # The time between the key and the new picture.
    before = app.text()
    start = time.time()
    os.write(app.fd, b"j")
    deadline = start + 5.0
    answer = None
    while time.time() < deadline:
        ready, _, _ = select.select([app.fd], [], [], 0.02)
        if ready:
            try:
                data = os.read(app.fd, 1 << 20)
            except OSError:
                break
            if not data:
                break
            app.buffer.extend(data)
            if app.text() != before:
                answer = time.time() - start
                break
    record("a key is answered quickly in a folder with 5000 files",
           answer is not None and answer < 0.25,
           f"took {answer * 1000:.0f} ms" if answer else "no answer")

    app.close()

    # ----------------------------------------------------------- the count
    folder = many_files("count", 42)
    app = App(folder)
    record("the number of files is right", "42 items" in app.text(), app.text()[:120])
    app.close()

    print()
    print("=" * 60)
    failed = [name for name, ok, _ in RESULTS if not ok]
    print(f"{len(RESULTS) - len(failed)}/{len(RESULTS)} checks passed")
    print("=" * 60)
    if failed:
        for name in failed:
            print(f"  failed: {name}")
        sys.exit(1)


if __name__ == "__main__":
    main()
