#!/usr/bin/env python3
"""Pixel proof of the one colour source (spec 2026-12-06-theme-single-source-design.md, section 8.3).

Real, isolated debug Sirio instances on a private Xvfb, each started by the chat E2E harness's World (private HOME, XDG
tree, database, control socket and host root, the stub claude first on PATH), drive every surface that the colours of
bezel-theme reach and capture it. Run it on the build before the change and on the build after: each frame of the second
set must equal its frame of the first, pixel for pixel.

  --capture DIR     writes DIR/<base>-<appearance>/<state>.png, DIR/logs/ and DIR/transcript.log; prints
                    THEME PIXELS CAPTURED (<n> frames)
  --compare BEFORE AFTER [--no-masks]
                    compares two such sets frame by frame, exactly (RGBA, no tolerance), outside the named MASKS
                    below. It writes comparison.txt next to AFTER (AFTER/../comparison.txt) and the difference
                    images under AFTER/../diff, and prints THEME PIXELS MATCH (<n> frames), or THEME PIXELS DIFFER and
                    one line per differing frame with the bounding box of the difference. A frame on one side only,
                    or of another size, is a difference. It exits 1 on a difference.

Capture options:
  --bin PATH        the sirio to run (default: the checkout's rust/target/debug/sirio). sirioctl and sirio-host are
                    taken from beside it, so a directory holding a copy of the three is a build of its own: copy them
                    out of rust/target before the change and the before frames never depend on a later build.
  --display :N      the Xvfb this script starts and stops (default :91; never :97, never your own DISPLAY)
  --only NAME,...   captures only these combinations (argilla-dark, argilla-light, notte-dark, notte-light)
  --worlds NAME,... captures only these worlds (chat, files, terminal, settings, history, picker, changes); for working on
                    the script, a set that skips a world is not a set to compare

Each combination is one isolated Sirio whose settings appearance.theme and appearance.baseColor are written into its
database before it starts, the way Scripts/visual-sweep.sh --setting writes them. Argilla has its own text ladder and
Notte does not, so between them every token that differs by base is read.

The states are one per surface of spec 8.3, reached over the control socket, with the X server's keys and pointer, on
fixtures that already exist (the stub claude of Scripts/Tests/stubs/richer and its reply file, a scratch git
repository). A surface that cannot be reached is named in transcript.log as NOT REACHED: <surface> (<why>) and covered by
the nearest reachable surface that draws the same read; it is never skipped silently. A frame is taken only when three
captures in a row are equal; one that never settles is named UNSTABLE in transcript.log and fails the run.

What differs between two runs of the same binary (a clock, a path) is named in MASKS, each with the frames it covers and
why, and applied to both sides; comparison.txt lists them.

The scratch directory is $TMPDIR (default $HOME/.cache/st/theme-tmp), on disk, never /tmp, and its name is fixed
(theme-pixels-run) so that the paths a frame shows are the same in every run; one run at a time. Linux and X11 only.
Needs: python3, Xvfb, xdotool, xwininfo, xprop, xdpyinfo, import, identify, magick, Mesa's lavapipe.
"""
import argparse
import base64
import fcntl
import fnmatch
import hashlib
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import time
import traceback
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
HOME = Path(os.environ["HOME"])
SCRATCH = Path(os.environ.get("TMPDIR") or HOME / ".cache" / "st" / "theme-tmp")
WINDOW_SIZE = "2200x1000"
SCREEN = "2400x1200x24"
LVP_ICD = Path(os.environ.get("SIRIO_CAPTURE_VK_ICD", "/usr/share/vulkan/icd.d/lvp_icd.json"))

# Argilla has its own text ladder (Theme.text equals ely.fg there and nowhere else), Notte is a base without one.
COMBINATIONS = [("argilla", "dark"), ("argilla", "light"), ("notte", "dark"), ("notte", "light")]

# Regions that change between two runs of one binary, painted transparent black on both sides before the compare:
# (frame glob, x, y, width, height, why). The glob is matched against the frame's name, <combination>/<state>. Three
# kinds of region change, and only these three: the time under each chat message, the duration on the tool-call card,
# and the Agents page's header, whose "Refreshed HH:MM:SS" label changes width with its digits: it moves the search
# box beside it by a few pixels and can re-wrap the description under the title.
# Run --compare on two captures of one binary with --no-masks to see them: nothing else differs.
_TIME_UNDER_A_MESSAGE = "the time under a message (HH:MM)"
_TOOL_CALL_DURATION = "how long the tool call took (N ms), measured by each run"
_TIME_LABELS = {
    # frame: the top of each time label, in the window's pixels
    "chat-markdown-code": (779,),
    "chat-sideways-hover": (779,),
    "chat-sideways-drag": (779,),
    "chat-tool-call": (127, 368, 779),
    "chat-thought-open": (100, 341, 779),
    "chat-transcript": (297, 538, 779),
    "chat-turn-rail": (297, 538, 779),
    "chat-scrollbar-hover": (297, 538, 779),
    "chat-scrollbar-drag": (433, 674),
}
_TOOL_DURATIONS = {
    # frame: the top of the duration label on the "Execute ls" card
    "chat-tool-call": (620,),
    "chat-thought-open": (593,),
}
MASKS = [(f"*/{frame}", 1518, top - 2, 44, 13, _TIME_UNDER_A_MESSAGE) for frame, tops in _TIME_LABELS.items() for top in tops]
MASKS += [(f"*/{frame}", 1796, top - 2, 68, 13, _TOOL_CALL_DURATION) for frame, tops in _TOOL_DURATIONS.items() for top in tops]
MASKS.append(("*/settings-agents", 1150, 92, 345, 34,
              "the header of the Agents page: the Refreshed HH:MM:SS clock and the search box that moves with its width"))
MASKS.append(("*/settings-agents", 840, 124, 312, 66,
              "the description under the Agents title: it wraps differently when the header beside it changes width"))


class Refused(Exception):
    """The run cannot start or cannot go on; the message says why."""


def refuse(message):
    raise Refused(message)


# ---------------------------------------------------------------- compare: exact RGBA, outside the named masks


def frame_names(directory):
    """The frames of a set, by name: the path under the directory without .png (argilla-dark/chat-composer)."""
    return sorted(p.relative_to(directory).with_suffix("").as_posix() for p in Path(directory).rglob("*.png"))


def read_rgba(path):
    """(width, height, bytes) of a PNG as 8-bit RGBA, read by ImageMagick."""
    size = subprocess.run(["identify", "-format", "%w %h", str(path)], capture_output=True, text=True, check=True).stdout.split()
    pixels = subprocess.run(["magick", str(path), "-depth", "8", "-alpha", "on", "RGBA:-"], capture_output=True, check=True).stdout
    width, height = int(size[0]), int(size[1])
    if len(pixels) != width * height * 4:
        refuse(f"{path}: ImageMagick returned {len(pixels)} bytes for {width}x{height} RGBA")
    return width, height, bytearray(pixels)


def mask_out(pixels, width, height, rects):
    """Paints the rectangles transparent black in the buffer: the same on both sides, so what differs inside them
    does not exist. A rectangle past the frame's edge is clipped."""
    for x, y, w, h in rects:
        x0, x1 = max(0, x), min(width, x + w)
        for row in range(max(0, y), min(height, y + h)):
            if x1 > x0:
                pixels[(row * width + x0) * 4:(row * width + x1) * 4] = bytes((x1 - x0) * 4)


def difference(before, after, masks, name):
    """None when the two frames hold the same RGBA outside the masks, else (pixels, bbox, level, note)."""
    bw, bh, b = read_rgba(before)
    aw, ah, a = read_rgba(after)
    if (bw, bh) != (aw, ah):
        return (None, None, None, f"size: before {bw}x{bh}, after {aw}x{ah}")
    rects = [(x, y, w, h) for glob, x, y, w, h, _ in masks if fnmatch.fnmatchcase(name, glob)]
    mask_out(b, bw, bh, rects)
    mask_out(a, aw, ah, rects)
    if a == b:
        return None
    count, level, x_min, x_max, y_min, y_max = 0, 0, bw, -1, bh, -1
    stride = bw * 4
    for row in range(bh):
        row_b, row_a = b[row * stride:(row + 1) * stride], a[row * stride:(row + 1) * stride]
        if row_b == row_a:
            continue
        y_min, y_max = min(y_min, row), max(y_max, row)
        for column in range(bw):
            pixel_b, pixel_a = row_b[column * 4:column * 4 + 4], row_a[column * 4:column * 4 + 4]
            if pixel_b != pixel_a:
                count += 1
                x_min, x_max = min(x_min, column), max(x_max, column)
                level = max(level, max(abs(p - q) for p, q in zip(pixel_b, pixel_a)))
    return (count, (x_min, y_min, x_max - x_min + 1, y_max - y_min + 1), level, "")


def compare_main(before_dir, after_dir, use_masks=True):
    masks = MASKS if use_masks else []
    before_dir, after_dir = Path(before_dir).resolve(), Path(after_dir).resolve()
    for label, directory in (("BEFORE", before_dir), ("AFTER", after_dir)):
        if not directory.is_dir():
            refuse(f"{label} {directory} is not a directory")
    before_names, after_names = frame_names(before_dir), frame_names(after_dir)
    if not before_names:
        refuse(f"BEFORE {before_dir} holds no frame")
    report = after_dir.parent / "comparison.txt"
    diff_dir = after_dir.parent / "diff"
    if diff_dir.exists():
        shutil.rmtree(diff_dir)
    lines = [
        "theme pixels comparison",
        f"before: {before_dir}",
        f"after:  {after_dir}",
        "rule:   every frame equal to its frame, exactly (8-bit RGBA, no tolerance), outside the masks",
        f"masks:  {len(masks)}" + ("" if use_masks else " (--no-masks: the raw difference, to see what the masks hide)"),
    ]
    lines += [f"  {glob}  x={x} y={y} w={w} h={h}  {why}" for glob, x, y, w, h, why in masks]
    problems = []
    compared = 0
    for name in sorted(set(before_names) | set(after_names)):
        if name not in after_names:
            problems.append(f"ONLY IN BEFORE: {name}")
        elif name not in before_names:
            problems.append(f"ONLY IN AFTER: {name}")
        else:
            compared += 1
            found = difference(before_dir / f"{name}.png", after_dir / f"{name}.png", masks, name)
            if found is None:
                continue
            count, bbox, level, note = found
            if note:
                problems.append(f"DIFFERENT SIZE: {name} ({note})")
                continue
            problems.append(f"DIFFERENT: {name} ({count} pixels, largest channel difference {level}, bounding box x={bbox[0]} y={bbox[1]} w={bbox[2]} h={bbox[3]})")
            target = diff_dir / f"{name}.png"
            target.parent.mkdir(parents=True, exist_ok=True)
            subprocess.run(["magick", str(before_dir / f"{name}.png"), str(after_dir / f"{name}.png"), "-compose", "difference",
                            "-composite", "-evaluate", "multiply", "16", str(target)], check=True)
    verdict = f"THEME PIXELS MATCH ({compared} frames)" if not problems and compared else "THEME PIXELS DIFFER"
    lines += problems + [verdict]
    report.write_text("\n".join(lines) + "\n")
    print("\n".join(problems + [verdict]))
    print(f"comparison: {report}")
    return 0 if verdict.startswith("THEME PIXELS MATCH") else 1


# ---------------------------------------------------------------- capture


class Tee:
    """stdout and stderr to the console and to DIR/transcript.log."""

    def __init__(self, stream, path):
        self.stream, self.file = stream, open(path, "a", buffering=1)

    def write(self, text):
        self.stream.write(text)
        self.file.write(text)
        return len(text)

    def flush(self):
        self.stream.flush()
        self.file.flush()


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def start_xvfb(display, log_path):
    number = display[1:]
    if not re.fullmatch(r":\d+", display) or number == "97":
        refuse(f"--display must be :N and never :97 (got {display})")
    if display == os.environ.get("DISPLAY"):
        refuse(f"--display {display} is your own DISPLAY")
    if Path(f"/tmp/.X11-unix/X{number}").exists() or Path(f"/tmp/.X{number}-lock").exists():
        refuse(f"display {display} is taken")
    process = subprocess.Popen(["Xvfb", display, "-screen", "0", SCREEN, "-nolisten", "tcp"],
                               stdout=open(log_path, "w"), stderr=subprocess.STDOUT)
    for _ in range(50):
        if process.poll() is not None:
            refuse(f"Xvfb exited ({process.returncode}) on {display}; see {log_path}")
        if subprocess.run(["xdpyinfo", "-display", display], capture_output=True).returncode == 0:
            return process
        time.sleep(0.1)
    process.kill()
    refuse(f"Xvfb did not start on {display}")


def stop_process(process):
    process.terminate()
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


# The git of the isolated worlds, ahead of the real one on the app's PATH: it holds a "git log" while the gate file
# exists, which is how the History view is kept in its loading state for a frame. With no gate it only runs git.
GIT_SHIM = """#!/bin/sh
case " $* " in
  *" log "*) while [ -e "$SIRIO_THEME_GIT_GATE" ]; do sleep 0.1; done ;;
esac
exec /usr/bin/git "$@"
"""

# What the Agents page reads from the network (the ACP registry, 24 h cache): written into each world before it
# starts, so that its rows say the same today and next month, and so that no world reaches the network for it.
REGISTRY = """{"version": "1.0.0", "agents": [
 {"id": "claude-acp", "name": "Claude Agent", "version": "0.115.0", "distribution": {"npx": {"package": "@agentclientprotocol/claude-agent-acp@0.115.0"}}},
 {"id": "codex-acp", "name": "Codex", "version": "2.13.0", "distribution": {"npx": {"package": "@agentclientprotocol/codex-acp@2.13.0"}}},
 {"id": "pi-acp", "name": "pi ACP", "version": "0.0.35", "distribution": {"npx": {"package": "pi-acp@0.0.35"}}}]}
"""

LIB_RS = """//! A small library.
use std::collections::HashMap;

/// A point on the plane.
#[derive(Debug, Clone, PartialEq)]
pub struct Point<'a> {
    pub name: &'a str,
    pub x: f64,
    pub y: f64,
}

pub const LIMIT: usize = 42;

impl<'a> Point<'a> {
    pub fn new(name: &'a str, x: f64, y: f64) -> Self {
        Self { name, x, y }
    }

    pub fn norm(&self) -> f64 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
}

pub fn index(points: &[Point]) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for (i, p) in points.iter().enumerate() {
        if p.norm() > 1.5 && !p.name.is_empty() {
            map.insert(p.name.to_string(), i);
        }
    }
    println!("indexed {} points\\n, ok = {}", map.len(), true);
    map
}
"""

MARKDOWN_REPLY = '''Here is a **Rust** example, then the other languages.

~~~rust
#[derive(Debug)]
struct Point<'a> { name: &'a str, x: f64 }

fn main() {
    // a comment
    let greeting: &str = "hello\\n";
    let count = 42u32;
    if count > 3 && greeting.len() == 5 {
        println!("{greeting} {count} {}", true);
    }
}
~~~

A very wide line, for the sideways bar:

~~~text
0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789
~~~

~~~python
@decorator
def f(x: int) -> str:
    """doc"""
    return f"{x}" if x else None  # c
~~~

~~~html
<div class="a" id="b">text &amp; more</div>
~~~

~~~json
{"name": "sirio", "count": 3, "ok": true, "none": null}
~~~
'''.replace("~~~", chr(96) * 3)


def make_world_class(H):
    class PixelWorld(H.World):
        """A harness World whose app finds the gated git first, with its settings and registry written before it starts."""

        def __init__(self, scenario, name, theme, base):
            self.gate = None
            super().__init__(scenario, name, extra_env={"SIRIO_REDUCED_MOTION": "1"})
            self.gate = self.dir / "git-gate"
            self.extra_env["SIRIO_THEME_GIT_GATE"] = str(self.gate)
            shim = self.dir / "shim"
            shim.mkdir(exist_ok=True)
            (shim / "git").write_text(GIT_SHIM)
            (shim / "git").chmod(0o755)
            self.shim = shim
            self.seed_settings(theme, base)
            registry = self.dir / "data" / "sirio"
            registry.mkdir(parents=True, exist_ok=True)
            (registry / "registry.json").write_text(REGISTRY)

        def send(self, text, queued=False):
            super().send(text, queued)
            # When a message was sent: its header reads "just now" for 45 s, so this and the time of a frame say how close a frame came.
            print(f"SENT: {text!r} at {time.time():.1f}", flush=True)

        def env(self):
            pairs = super().env()
            pairs["PATH"] = f"{self.shim}:{pairs['PATH']}"
            return pairs

        def seed_settings(self, theme, base):
            """appearance.theme and appearance.baseColor into the database before launch, as visual-sweep.sh --setting does."""
            database = sqlite3.connect(str(self.dir / "session.sqlite"))
            database.execute("CREATE TABLE IF NOT EXISTS setting (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            for key, value in (("appearance.theme", theme), ("appearance.baseColor", base)):
                database.execute("INSERT OR REPLACE INTO setting (key, value) VALUES (?, ?)", (key, value))
            database.commit()
            database.close()

    return PixelWorld


class Failure(Exception):
    """A state was not reached, or a capture could not be taken: the run fails with this message."""


class Ctx:
    """One isolated Sirio and the frames taken from it."""

    def __init__(self, H, world, combo, out_dir, display):
        self.H, self.w, self.combo, self.out, self.display = H, world, combo, out_dir, display
        self.taken = []
        self.unstable = []
        self.last = None

    # -- what the pointer does: always inside the window, so that gpui sees it move

    def park(self, spot=(700, 150)):
        """A neutral spot with no hover style under it, reached by two moves so that the app sees the pointer arrive."""
        self.H.move(self.w.window, spot[0], spot[1])
        time.sleep(0.15)
        self.H.move(self.w.window, spot[0] + 2, spot[1] + 2)
        time.sleep(0.3)

    def hover(self, spot, wait=0.8):
        self.H.move(self.w.window, spot[0] - 2, spot[1] - 2)
        time.sleep(0.15)
        self.H.move(self.w.window, spot[0], spot[1])
        time.sleep(wait)

    def hover_until(self, spot, rect, before, what, attempts=3):
        """Hovers a spot and checks that the rectangle left the look "before". A move the app did not take as the pointer
        arriving (seen once in a capture) is repeated from a parked pointer; no frame is taken until it shows."""
        for _ in range(attempts):
            self.hover(spot)
            if self.crop(rect) != before:
                return
            self.park()
        raise Failure(f"{self.combo}: {what}: the window did not change after {attempts} hovers")

    # -- what the window shows

    def _grab(self, destination):
        subprocess.run(["import", "-display", self.display, "-window", self.w.window, str(destination)], check=True, timeout=30)

    def crop(self, rect):
        """The RGBA bytes of a rectangle of the window as it is now."""
        x, y, width, height = (int(v) for v in rect)
        return subprocess.run(["import", "-display", self.display, "-window", self.w.window, "-crop", f"{width}x{height}+{x}+{y}",
                               "+repage", "-depth", "8", "RGBA:-"], capture_output=True, check=True, timeout=30).stdout

    @staticmethod
    def crop_of(path, rect):
        x, y, width, height = (int(v) for v in rect)
        return subprocess.run(["magick", str(path), "-crop", f"{width}x{height}+{x}+{y}", "+repage", "-depth", "8", "RGBA:-"],
                              capture_output=True, check=True).stdout

    def wait_crop_changed(self, rect, before, what, timeout=15):
        """Waits until the rectangle differs from "before" and has stopped changing: the state the step asked for."""
        deadline, last, equal = time.time() + timeout, None, 0
        while time.time() < deadline:
            now = self.crop(rect)
            equal = equal + 1 if now == last else 1
            last = now
            if now != before and equal >= 3:
                return
            time.sleep(0.4)
        raise Failure(f"{self.combo}: {what}: the window did not change within {timeout} s")

    def frame(self, state, previous=None, rect=None, what=None):
        """A PID-matched capture of the window, taken once three captures in a row are equal. With previous (a state
        name) and rect, the frame must differ from that one inside the rectangle: the evidence that the step did
        something, not only that the same thing was drawn twice."""
        destination = self.out / self.combo / f"{state}.png"
        destination.parent.mkdir(parents=True, exist_ok=True)
        scratch = self.out / self.combo / f".{state}.png"
        time.sleep(0.8)
        last, equal, captures = None, 0, 0
        while captures < 14:
            self._grab(scratch)
            data = scratch.read_bytes()
            captures += 1
            equal = equal + 1 if data == last else 1
            last = data
            if equal >= 3:
                break
            time.sleep(0.45)
        scratch.replace(destination)
        colours = int(subprocess.run(["identify", "-format", "%k", str(destination)], capture_output=True, text=True, check=True).stdout)
        if colours < 200:
            raise Failure(f"{self.combo}/{state}: blank frame ({colours} colours)")
        settled = equal >= 3
        if not settled:
            self.unstable.append(f"{self.combo}/{state}")
        print(f"{'FRAME' if settled else 'UNSTABLE'}: {self.combo}/{state} ({colours} colours, {captures} captures, pid {self.w.proc.pid}, at {time.time():.1f})", flush=True)
        if previous is not None:
            other = self.out / self.combo / f"{previous}.png"
            if self.crop_of(other, rect) == self.crop_of(destination, rect):
                raise Failure(f"{self.combo}/{state}: {what or 'the step'} changed nothing inside {rect} against {previous}")
        self.taken.append(state)
        self.last = state

    def need(self, condition, what, detail=""):
        if not condition:
            raise Failure(f"{self.combo}: {what}" + (f" ({detail})" if detail else ""))
        print(f"OK: {self.combo}: {what}", flush=True)

    @staticmethod
    def not_reached(surface, why):
        print(f"NOT REACHED: {surface} ({why})", flush=True)


# The transcript's scrollbar thumb once the chat holds the Markdown reply and two short turns, and where a drag takes it.
THUMB_AT, THUMB_TO = (1946, 740), (1946, 640)


def thumb_states(c, state, previous, grab_at, drag_to, rect, what):
    """A scrollbar thumb hovered, then dragged by the pointer: the other two alphas of the thumb's ink (the first frame
    of the bar, at rest, is taken by the caller). The pointer is released and parked afterwards."""
    H, w = c.H, c.w
    c.hover(grab_at)
    c.frame(f"{state}-hover", previous, rect, f"hovering the {what}")
    previous = f"{state}-hover"
    H.x("mousedown", "1")
    time.sleep(0.3)
    for step in range(1, 7):
        H.move(w.window, grab_at[0] + (drag_to[0] - grab_at[0]) * step / 6, grab_at[1] + (drag_to[1] - grab_at[1]) * step / 6)
        time.sleep(0.15)
    time.sleep(0.5)
    c.frame(f"{state}-drag", previous, rect, f"dragging the {what}")
    H.x("mouseup", "1")
    time.sleep(0.3)
    c.park()


def remeasure(c):
    """The transcript sizes its scrollbar thumb from estimates for the rows it has not measured, and which rows are
    measured when a frame is taken depends on timing. Scrolling to the top and back to the end draws every row once,
    so the thumb is the same in every run."""
    for pixels in (-1000000, 1000000):
        c.H.scroll(c.w, pixels)
        time.sleep(0.8)
    c.park()


def settle_chat(c):
    c.w.wait("the chat is idle", lambda r: r["status"] in ("idle", "completed"), timeout=40)
    remeasure(c)


def project_added(c):
    """A project with its worktree selected, no chat: the app's default tabs (Chat, Terminal) in the Primary half."""
    c.w.start()
    c.w.ctl("project", "add", str(c.w.repo))
    for _ in range(40):
        tabs = c.w.ctl("surface", "tabs", "read", check=False)
        if tabs.returncode == 0 and '"count":"0"' not in tabs.stdout and "tab.1" in tabs.stdout:
            break
        time.sleep(0.3)
    else:
        raise Failure(f"{c.combo}: the project's tabs never appeared")
    time.sleep(1.0)


def chat_world(c):
    """The chat, its composer chips, a Markdown reply, a tool call and a thought, the turn rail: in the Secondary
    half, with the Primary half's pane launcher beside it, under the titlebar."""
    w, H = c.w, c.H
    w.start()
    w.open_chat("claude")
    row = w.read()["composerRow"]
    c.need(row["layout"] == "full", "the composer is in its Full layout, where Fast, Thinking and Context are chips", row["layout"])
    chips = row["chips"]
    chips_rect = (chips[0] - 60, chips[1] - 4, chips[2] + 70, chips[3] + 8)
    fast = (chips[0] + chips[2] - 172, chips[1] + chips[3] / 2)
    thinking = (chips[0] + chips[2] - 117, chips[1] + chips[3] / 2)
    c.park()
    c.frame("chat-composer")
    before = c.crop(chips_rect)
    H.press(w.window, fast[0], fast[1])
    c.park()
    c.wait_crop_changed(chips_rect, before, "the Fast chip turned on")
    c.frame("chat-fast-on", "chat-composer", chips_rect, "pressing Fast")
    c.hover(thinking)
    c.frame("chat-chip-hover", "chat-fast-on", chips_rect, "hovering the Thinking chip")
    c.hover((21, 16))
    c.frame("titlebar-button-hover", "chat-fast-on", (0, 0, 120, 34), "hovering the sidebar button of the titlebar")
    c.park()

    w.reply_file.write_text(MARKDOWN_REPLY)
    w.send("replyfile")
    settle_chat(c)
    c.need("greeting" in w.read()["transcript_text"], "the Markdown reply is in the transcript")
    c.park()
    c.frame("chat-markdown-code")
    thumb_states(c, "chat-sideways", "chat-markdown-code", (1400, 410), (1640, 410), (1224, 396, 700, 28), "sideways bar of a code block")

    # Two short turns, so that the transcript scrolls and its turn rail has ticks.
    w.send("ok")
    settle_chat(c)
    w.send("ok")
    settle_chat(c)
    c.park()
    c.frame("chat-transcript")
    # Above the ticks: on a tick the rail opens a card that names the turn and the time it was sent.
    rail = (row["root"][0], 300, 24, 300)
    c.hover_until((row["root"][0] + 7, 330), rail, c.crop(rail), "hovering the left margin of the transcript")
    c.frame("chat-turn-rail", "chat-transcript", rail, "hovering the left margin of the transcript")
    c.park()
    thumb_states(c, "chat-scrollbar", "chat-transcript", THUMB_AT, THUMB_TO, (1930, 100, 30, 750), "transcript's scrollbar")

    # The turn with the tool call and the thought goes last: a message reads "just now" for 45 seconds and "1 minute
    # ago" after, so no frame may show a row sent long before it.
    w.send("two replies")
    settle_chat(c)
    painted = {r["text"]: r for r in w.read()["painted"]}
    c.park()
    c.frame("chat-tool-call")
    second = float(painted["second reply"]["y"])
    first = float(painted["first reply"]["y"])
    H.press(w.window, row["root"][0] + 70, second - 47)
    c.park()
    # The transcript is anchored to its bottom, so the thought's body pushes the text above it up and leaves the last
    # reply where it was.
    moved = float({r["text"]: r for r in w.wait("the thought opened", lambda r: any(p["text"] == "first reply" and float(p["y"]) < first - 20 for p in r["painted"]))["painted"]}["first reply"]["y"])
    c.need(moved < first, "the thought opened: the text above it moved up", f"{first} -> {moved}")
    remeasure(c)
    c.frame("chat-thought-open")


def files_world(c):
    """The file view with highlighted Rust, and the horizontal bar along its bottom."""
    w = c.w
    (w.repo / "src").mkdir(exist_ok=True)
    (w.repo / "src" / "lib.rs").write_text(LIB_RS)
    subprocess.run(["git", "add", "-A"], cwd=w.repo, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "add the library"], cwd=w.repo, check=True)
    project_added(c)
    w.ctl("surface", "editor", "open", "--path", str(w.repo / "src" / "lib.rs"))
    for _ in range(50):
        state = json_of(w.ctl("surface", "editor", "state", check=False).stdout)
        if state.get("language"):
            break
        time.sleep(0.3)
    c.need(state.get("language") == "Rust", "the file view holds src/lib.rs as Rust", state.get("language"))
    c.park()
    # No language server starts in the isolated world, and the file view says so in a toast over its lower right corner.
    # It comes a moment after the file, so wait for it (the region is one colour until it does) and let it settle.
    toast = (1525, 840, 395, 40)
    for _ in range(50):
        if len(set(zip(*[iter(c.crop(toast))] * 4))) > 1:
            break
        time.sleep(0.3)
    else:
        print(f"NOTE: {c.combo}: no language-server toast came within 15 s", flush=True)
    time.sleep(1.0)
    c.frame("file-view-code")


def json_of(text):
    try:
        value = json.loads(text)
    except ValueError:
        return {}
    return value[0] if isinstance(value, list) and value else {}


def pane_text(w, pane):
    """The screen of a terminal pane, which `panel read` answers in base64."""
    try:
        return base64.b64decode(w.ctl("panel", "read", pane, check=False).stdout.strip()).decode("utf-8", "replace")
    except ValueError:
        return ""


def terminal_world(c):
    """A terminal tab with 400 lines of output (its scrollbar), then the close confirmation of a tab that runs something."""
    w, H = c.w, c.H
    project_added(c)
    pane = json_of(w.ctl("surface", "terminal", "open", "--cmd", "seq 1 400; exec sleep 3600").stdout).get("pane")
    c.need(bool(pane), "a terminal tab opened with a command", pane)
    for _ in range(50):
        if "400" in pane_text(w, pane):
            break
        time.sleep(0.3)
    else:
        raise Failure(f"{c.combo}: the terminal never printed its 400 lines")
    c.park()
    time.sleep(1.0)
    c.frame("terminal-scrollbar")
    positions = w.tab_positions("terminal")
    c.need(bool(positions), "the terminal tab is listed", positions)
    w.ctl("surface", "tabs", "close", str(positions[0]), check=False)
    time.sleep(1.0)
    c.park()
    c.frame("modal-close-dirty-tab", "terminal-scrollbar", (860, 420, 480, 180), "closing a tab that runs something")
    H.press(w.window, 1099, 543)
    time.sleep(0.8)
    # The press that closed the confirmation reached the terminal under it and began a selection: a click in the
    # terminal ends it.
    H.press(w.window, 1500, 300)
    time.sleep(0.5)
    c.park()
    c.need(len(w.tab_positions("terminal")) == len(positions), "Cancel kept the tab")
    modal = (860, 420, 480, 180)
    c.need(c.crop_of(c.out / c.combo / "terminal-scrollbar.png", modal) == c.crop(modal), "the confirmation is gone: its place shows the terminal again")
    thumb_states(c, "terminal-scrollbar", "terminal-scrollbar", (1946, 910), (1946, 700), (1930, 80, 30, 885), "terminal's scrollbar")


def settings_world(c):
    """Settings: Agents, Language Servers and Git Hosting."""
    w = c.w
    project_added(c)
    previous = None
    for section, state in (("agents", "settings-agents"), ("language-servers", "settings-language-servers"), ("git-hosting", "settings-git-hosting")):
        shown = json_of(w.ctl("surface", "settings", "open", "--section", section).stdout)
        time.sleep(1.5)
        c.park((2000, 800))
        c.frame(state, previous, (400, 90, 1500, 600), f"opening Settings > {section}")
        previous = state


def history_world(c):
    """The History view while its git log is held: the loading orb and the skeleton rows."""
    w = c.w
    project_added(c)
    w.gate.write_text("held")
    try:
        c.H.press(w.window, 2047, 55)
        time.sleep(1.5)
        layout = json_of(w.ctl("surface", "layout", "read").stdout)
        c.need(layout.get("rightPanelView") == "history", "the right panel shows History", layout.get("rightPanelView"))
        c.park()
        c.frame("history-loading")
    finally:
        w.gate.unlink(missing_ok=True)


def picker_world(c):
    """The worktree combobox: a project with no worktree selected, the picker closed and open."""
    w, H = c.w, c.H
    project_added(c)
    w.ctl("close-workspace", "--workspace", str(w.repo), check=False)
    time.sleep(1.5)
    c.park()
    c.frame("worktree-picker")
    H.press(w.window, 1130, 599)
    time.sleep(0.8)
    c.frame("worktree-picker-open", "worktree-picker", (900, 560, 460, 260), "opening the combobox")
    H.x("key", "Escape")
    time.sleep(0.5)


def changes_world(c):
    """The Changes view: a diff with added and removed lines, and the bar along the bottom of its wide code."""
    w, H = c.w, c.H
    (w.repo / "src").mkdir(exist_ok=True)
    lib = w.repo / "src" / "lib.rs"
    lib.write_text("fn a() {}\nfn b() {}\n")
    subprocess.run(["git", "add", "-A"], cwd=w.repo, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "add the library"], cwd=w.repo, check=True)
    lib.write_text("fn a() {}\nfn b() { let wide = " + " + ".join(str(i) for i in range(120)) + "; }\nfn c() {}\n")
    project_added(c)
    H.press(w.window, 2019, 55)
    time.sleep(2.0)
    layout = json_of(w.ctl("surface", "layout", "read").stdout)
    c.need(layout.get("rightPanelView") == "diff", "the right panel shows the diff view", layout.get("rightPanelView"))
    H.press(w.window, 2050, 172)
    time.sleep(2.0)
    c.park()
    c.frame("changes-diff")
    thumb_states(c, "changes-sideways", "changes-diff", (2110, 959), (2150, 959), (2060, 945, 130, 25), "diff's sideways bar")


WORLDS = [("chat", chat_world), ("files", files_world), ("terminal", terminal_world), ("settings", settings_world),
          ("history", history_world), ("picker", picker_world), ("changes", changes_world)]


def capture_main(args):
    out = Path(args.capture).resolve()
    out.mkdir(parents=True, exist_ok=True)
    only = [name for name in args.only.split(",") if name] if args.only else []
    combinations = [(base, appearance) for base, appearance in COMBINATIONS if not only or f"{base}-{appearance}" in only]
    unknown = [name for name in only if name not in [f"{b}-{a}" for b, a in COMBINATIONS]]
    if unknown or not combinations:
        refuse(f"--only names {unknown or only}; the combinations are {', '.join(f'{b}-{a}' for b, a in COMBINATIONS)}")
    chosen = [name for name in args.worlds.split(",") if name] if args.worlds else []
    worlds = [(kind, function) for kind, function in WORLDS if not chosen or kind in chosen]
    if not worlds or any(name not in [kind for kind, _ in WORLDS] for name in chosen):
        refuse(f"--worlds names {chosen}; the worlds are {', '.join(kind for kind, _ in WORLDS)}")
    binary = Path(args.bin).resolve() if args.bin else ROOT / "rust" / "target" / "debug" / "sirio"
    control, host = binary.parent / "sirioctl", binary.parent / "sirio-host"
    for path in (binary, control, host):
        if not os.access(path, os.X_OK):
            refuse(f"{path} is not an executable (sirioctl and sirio-host are taken from beside sirio)")
    if not LVP_ICD.is_file():
        refuse(f"Mesa's software Vulkan ({LVP_ICD}) is required; SIRIO_CAPTURE_VK_ICD names another file")
    for tool in ("Xvfb", "xdotool", "xwininfo", "xprop", "xdpyinfo", "import", "identify", "magick", "git"):
        if not shutil.which(tool):
            refuse(f"{tool} is required")
    SCRATCH.mkdir(parents=True, exist_ok=True)
    run_dir = SCRATCH / "theme-pixels-run"
    lock = open(SCRATCH / "theme-pixels-run.lock", "w")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        refuse(f"another run of this script holds {SCRATCH / 'theme-pixels-run.lock'}")
    if run_dir.exists():
        shutil.rmtree(run_dir)
    run_dir.mkdir()
    for stale in [out / f"{base}-{appearance}" for base, appearance in COMBINATIONS] + [out / "logs", out / "transcript.log"]:
        if stale.is_dir():
            shutil.rmtree(stale)
        elif stale.exists():
            stale.unlink()
    (out / "logs").mkdir()
    sys.stdout = Tee(sys.__stdout__, out / "transcript.log")
    sys.stderr = sys.stdout
    print(f"theme pixels capture: {len(combinations)} combinations -> {out}")
    print(f"binary: {binary}")
    print(f"sha256: sirio {sha256(binary)}, sirioctl {sha256(control)}, sirio-host {sha256(host)}")
    print(f"display: {args.display}, window {WINDOW_SIZE}, renderer: {LVP_ICD}, scratch: {run_dir}")
    # What no frame of this platform can show, named once, with what covers it.
    Ctx.not_reached("the translucent settings card of macOS and Windows",
                    "this window is opaque on Linux; the colour of every card is proved by the value dumps, and the opaque card is in the settings frames")

    os.environ.update(ROOT=str(ROOT), RUN_DIR=str(run_dir), OUT=str(run_dir / "harness-out"), DISP=args.display, BIN=str(binary),
                      CTL=str(control), WINDOW_SIZE=WINDOW_SIZE, VK_DRIVER_FILES=str(LVP_ICD), VK_ICD_FILENAMES=str(LVP_ICD))
    (run_dir / "harness-out").mkdir()
    sys.path.insert(0, str(HERE))
    import chat_e2e_harness as H
    PixelWorld = make_world_class(H)
    xvfb = start_xvfb(args.display, out / "logs" / "xvfb.log")
    failures, unstable, taken = [], [], 0
    try:
        for base, appearance in combinations:
            combo = f"{base}-{appearance}"
            for kind, world_function in worlds:
                print(f"== {combo}: {kind}", flush=True)
                scenario = H.Scenario(combo)
                world = PixelWorld(scenario, kind, appearance, base)
                context = Ctx(H, world, combo, out, args.display)
                try:
                    world_function(context)
                except (Failure, H.Fail, H.RpcError) as failure:
                    print(f"FAIL: {combo}: {kind}: {failure}", flush=True)
                    failures.append(f"{combo}: {kind}: {failure}")
                except Exception as error:
                    traceback.print_exc()
                    failures.append(f"{combo}: {kind}: {error!r}")
                finally:
                    if (world.dir / "app.log").exists():
                        shutil.copy(world.dir / "app.log", out / "logs" / f"{combo}-{kind}.app.log")
                    world.quit()
                    H.sweep()
                taken += len(context.taken)
                unstable += context.unstable
        print("== the seeded settings took", flush=True)
        if any(kind == "chat" for kind, _ in worlds):
            failures += seeding_check(out, combinations)
    finally:
        stop_process(xvfb)
        shutil.rmtree(run_dir, ignore_errors=True)
    if failures or unstable:
        for line in failures:
            print(f"FAILED: {line}")
        for name in unstable:
            print(f"UNSTABLE: {name} never settled (three equal captures in a row)")
        print(f"THEME PIXELS CAPTURE FAILED ({taken} frames, {len(failures)} failures, {len(unstable)} unstable)")
        return 1
    print(f"THEME PIXELS CAPTURED ({taken} frames)")
    return 0


def seeding_check(out, combinations):
    """The settings reached the app: a reference frame must differ between bases and between appearances."""
    names = [f"{b}-{a}" for b, a in combinations]
    problems = []
    pairs = [("argilla-light", "notte-light"), ("argilla-dark", "notte-dark"), ("argilla-light", "argilla-dark"), ("notte-light", "notte-dark")]
    for left, right in pairs:
        if left in names and right in names:
            a, b = out / left / "chat-composer.png", out / right / "chat-composer.png"
            if not a.is_file() or not b.is_file():
                problems.append(f"seeding check: chat-composer is missing for {left} or {right}")
            elif difference(a, b, [], "") is None:
                problems.append(f"seeding check: chat-composer of {left} equals {right}: the settings did not take")
            else:
                print(f"OK: chat-composer differs between {left} and {right}", flush=True)
    return problems


def main():
    parser = argparse.ArgumentParser(description="Captures and compares the pixels of the surfaces bezel colours reach.")
    parser.add_argument("--capture", metavar="DIR")
    parser.add_argument("--compare", nargs=2, metavar=("BEFORE", "AFTER"))
    parser.add_argument("--bin", metavar="PATH")
    parser.add_argument("--display", default=":91", metavar=":N")
    parser.add_argument("--only", metavar="NAME,...")
    parser.add_argument("--worlds", metavar="NAME,...")
    parser.add_argument("--no-masks", action="store_true")
    args = parser.parse_args()
    if bool(args.capture) == bool(args.compare):
        parser.error("exactly one of --capture and --compare")
    if args.no_masks and not args.compare:
        parser.error("--no-masks belongs to --compare")
    try:
        return capture_main(args) if args.capture else compare_main(*args.compare, use_masks=not args.no_masks)
    except Refused as why:
        print(f"refused: {why}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
