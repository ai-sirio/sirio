#!/usr/bin/env python3
"""Pixel proof of two changes, each of which must leave every pixel it does not name as it was: the one colour source
(spec 2026-12-06-theme-single-source-design.md, section 8.3) and the move to Ely components (spec
2026-12-07-ely-components-design.md, section Proof: its worlds are menus and sidebar, with frames added to settings and files).

Real, isolated debug Sirio instances on a private Xvfb, each started by the chat E2E harness's World (private HOME, XDG
tree, database, control socket and host root, the stub claude first on PATH), drive every surface that the colours of
bezel-theme reach, and the menus, empty states and scroll bars that Ely components draw, and capture it. Run it on the
build before the change and on the build after: for the colour source each frame of the second set must equal its frame of
the first, pixel for pixel; for the Ely components the frames of a swapped surface must differ and every other must match.

  --capture DIR --bin PATH
                    writes DIR/<base>-<appearance>/<state>.png, DIR/logs/ and DIR/transcript.log; prints
                    THEME PIXELS CAPTURED (<n> frames). A run removes only what it is about to write: a whole run owns
                    the four combinations, logs/ and transcript.log; a partial one (--only, --worlds) only the frames of
                    its worlds in its combinations, and it writes transcript-partial.log and logs/xvfb-partial.log. A
                    refusal that comes from the arguments or the machine (a display that is :97, your own, or taken; a
                    missing tool) comes before the first removal, so such a refused run leaves an earlier set untouched; an Xvfb
                    that exits or never answers is found only after it, so never aim a trial run at a reference set.
  --compare BEFORE AFTER [--mask-evidence BEFORE2 | --no-masks]
                    compares two such sets frame by frame, exactly (RGBA, no tolerance), outside the named MASKS
                    below. Every frame of the script's own list (WORLD_FRAMES x the four combinations) must exist on both
                    sides: a frame missing on either side, a frame that is not on the list, or one of another size is a
                    difference, so two partial sets cannot match. It writes comparison.txt next to AFTER (AFTER/../
                    comparison.txt) and the difference images under AFTER/../diff (a directory it made, marked by a file;
                    it refuses to replace one it did not make), and prints THEME PIXELS MATCH (<n> frames), or THEME PIXELS
                    DIFFER and one line per difference with the bounding box. It exits 1 on a difference.
                    --mask-evidence BEFORE2 names a second capture of the binary of BEFORE: comparison.txt then says, for
                    every mask, in how many of its frames the masked region differs between BEFORE and BEFORE2, and a mask
                    where it differs in none is a difference (MASK WITHOUT EVIDENCE): a mask stays only while it hides
                    something that changes by itself. --no-masks is the raw difference.

Capture options:
  --bin PATH        required: the sirio to run, a copy made out of rust/target (a path inside rust/target is refused).
                    sirioctl and sirio-host are taken from beside it, so a directory holding a copy of the three is a
                    build of its own and the before frames never depend on a later build.
  --display :N      the Xvfb this script starts and stops (default :91; never :97, never your own DISPLAY)
  --only NAME,...   captures only these combinations (argilla-dark, argilla-light, notte-dark, notte-light)
  --worlds NAME,... captures only these worlds (chat, markdown, transcript, toolcall, files, terminal, settings, history,
                    picker, changes, menus, sidebar); for working on the script, a set that skips a world is not a set to compare

Each combination is one isolated Sirio per world whose settings appearance.theme and appearance.baseColor are written into
its database before it starts, the way Scripts/visual-sweep.sh --setting writes them. Argilla has its own text ladder and
Notte does not, so between them every token that differs by base is read.

The states are one per surface of spec 8.3, reached over the control socket, with the X server's keys and pointer, on
fixtures that already exist (the stub claude of Scripts/Tests/stubs/richer and its reply file, a scratch git
repository). Sirio's own modal is opened with ctrl+alt+w on a terminal (a tab's close from the tab bar goes to the
platform's prompt, which on X11 is gpui's fallback card in colours of its own). A surface that cannot be reached is named in
transcript.log as NOT REACHED: <surface> (<why>) and covered by the nearest reachable surface that draws the same read; it
is never skipped silently. A frame is taken only when three captures in a row are equal; one that never settles is named
UNSTABLE in transcript.log and fails the run. A chat message's header reads "just now" for 45 seconds: the chat is split in
worlds that each take their frames within HEADER_BUDGET of their first message, and a frame refused for being later fails the run.

The Ely components (spec 2026-12-07-ely-components-design.md) add what spec 8.3 had no frame for. The sidebar's and the tab
strip's eight menus (world menus) are each photographed fully open and still: opened, proved open by the pixels of its region,
framed, closed by a press on the empty pane, and the region must come back to what it was before the next menu opens. The Agents
page's empty state (settings) is its search holding a name that no agent has. The file view's Preview (files) is taken in a pane
narrower than its 720 px page, so that the page's own horizontal bar is drawn, and the sidebar (sidebar) holds more projects than
its list is tall. The frames added of a bar are taken held by a drag, never while it fades (the older bar worlds keep their -hover
frames too), and a held drag is framed only if something that only a thumb drag moves did move while it was held: the thumb's own
ink along its strip, as long as it was (the fences, the Changes diff, the terminal), the rows the transcript paints, the Preview's
page, the sidebar's list. A press that missed the thumb, and started a text selection beside it, fails the run. Every bar is
grabbed 7 px inside its edge. The bars of the chat transcript and of the Markdown fences are Sirio's own strips 10 px wide (the
thumb's centre line 5 px from the edge); the bars of the Changes diff and of the file view's Preview were the same before the swap
and are Ely's tracks now, 12 px wide (centre line 9 px); 7 px lies on both, so that one set of grab points serves the build before
and the build after. The sidebar's bar is Ely's in both (its thumb 291..296, the track's end at x=303) and is grabbed at the same
7 px. The terminal's bar stays Sirio's, and so does its point.

What differs between two runs of the same binary (a clock) is named in MASKS, each with the frames it covers and why, and
applied to both sides; comparison.txt lists them.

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

# The frames each world takes, declared once: --compare expects exactly these in every combination (a frame missing on
# either side is a difference, so two partial sets cannot match), a capture asserts that a world took exactly its
# list, and a partial capture removes only the frames of the worlds it runs.
WORLD_FRAMES = {
    "chat": ["chat-composer", "chat-fast-on", "chat-chip-hover", "titlebar-button-hover"],
    "markdown": ["chat-markdown-code", "chat-sideways-hover", "chat-sideways-drag"],
    "transcript": ["chat-transcript", "chat-turn-rail", "chat-scrollbar-hover", "chat-scrollbar-drag"],
    "toolcall": ["chat-tool-call", "chat-thought-open"],
    "files": ["file-view-code", "file-preview-sideways"],
    "terminal": ["terminal-scrollbar", "terminal-scrollbar-hover", "terminal-scrollbar-drag", "modal-close-pane"],
    "settings": ["settings-agents", "settings-language-servers", "settings-git-hosting", "settings-agents-empty"],
    "history": ["history-loading"],
    "picker": ["worktree-picker", "worktree-picker-open"],
    "changes": ["changes-diff", "changes-sideways-hover", "changes-sideways-drag"],
    "menus": ["sidebar-context-menu", "sidebar-view-menu", "sidebar-bell-menu", "sidebar-new-chat-menu", "sidebar-add-project-menu",
              "sidebar-worktree-close-menu", "new-tab-menu", "tab-context-menu"],
    "sidebar": ["sidebar-scrollbar-drag"],
}


def expected_frames():
    return sorted(f"{base}-{appearance}/{frame}" for base, appearance in COMBINATIONS for frames in WORLD_FRAMES.values() for frame in frames)


# A message header reads "just now" for 45 seconds and "1 minute ago" after. A frame is refused when the oldest message
# sent in its world is older than this, so that a slow machine fails the capture instead of capturing a flipped label.
HEADER_BUDGET = 35.0

# Written into a diff/ directory this script makes: --compare removes only a directory that holds it.
DIFF_MARKER = ".written-by-test-theme-pixels"

# Regions that change between two runs of one binary, painted transparent black on both sides before the compare:
# (frame glob, x, y, width, height, why). The glob is matched against the frame's name, <combination>/<state>. A mask stays
# only with evidence: two captures of one binary, kept on disk, in which its region differs. `--compare BEFORE AFTER
# --mask-evidence BEFORE2` lists that evidence per mask in comparison.txt and fails a mask without it. Two kinds of region
# differ by themselves in the frames: the time between chat turns, and the Agents page's header (in both of its frames, the
# plain page and the one whose search matches nothing), whose "Refreshed HH:MM:SS" label changes width with its digits and
# moves the search box beside it by a few pixels.
# Variance that no pair of captures has shown is not masked, and a compare that meets it is a difference to re-capture over:
# the duration on the tool-call card (`0 ms` or `1 ms`: the run measures it, the label near x=1831..1877, y=345..354 of
# chat-tool-call and chat-thought-open) and the wrap of the description under the Agents title (x=840..1152, y=124..190 of
# settings-agents), which follows the width of the header beside it.
_TIME_UNDER_A_MESSAGE = "the time between chat turns (HH:MM)"
_TIME_LABELS = {
    # frame: the top of each time label, in the window's pixels
    "chat-markdown-code": (779,),
    "chat-sideways-hover": (779,),
    "chat-sideways-drag": (779,),
    "chat-transcript": (538, 779),
    "chat-turn-rail": (538, 779),
    "chat-scrollbar-hover": (538, 779),
    "chat-scrollbar-drag": (652,),
    "chat-tool-call": (504,),
    "chat-thought-open": (531,),
}
MASKS = [(f"*/{frame}", 1518, top - 2, 44, 13, _TIME_UNDER_A_MESSAGE) for frame, tops in _TIME_LABELS.items() for top in tops]
for _frame in ("settings-agents", "settings-agents-empty"):
    MASKS.append((f"*/{_frame}", 1150, 92, 345, 34,
                  "the header of the Agents page: the Refreshed HH:MM:SS clock and the search box that moves with its width"))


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
    if Path(before).read_bytes() == Path(after).read_bytes():
        return None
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


def crop_bytes(path, rect):
    """The RGBA bytes of a rectangle of a PNG (clipped at its edges), read by ImageMagick."""
    x, y, w, h = rect
    return subprocess.run(["magick", str(path), "-crop", f"{w}x{h}+{x}+{y}", "+repage", "-depth", "8", "-alpha", "on", "RGBA:-"],
                          capture_output=True, check=True).stdout


def mask_evidence(masks, before_dir, other_dir, names):
    """Per mask, the frames it names whose masked region differs between two captures of one binary: a mask stays only
    while it hides something that changes by itself. Returns [(frames that differ, frames the mask names)]."""
    found = []
    for glob, x, y, w, h, _ in masks:
        named = [name for name in names if fnmatch.fnmatchcase(name, glob)]
        hits = []
        for name in named:
            left, right = before_dir / f"{name}.png", other_dir / f"{name}.png"
            if left.is_file() and right.is_file() and crop_bytes(left, (x, y, w, h)) != crop_bytes(right, (x, y, w, h)):
                hits.append(name)
        found.append((hits, len(named)))
    return found


def compare_main(before_dir, after_dir, use_masks=True, evidence_dir=None):
    masks = MASKS if use_masks else []
    before_dir, after_dir = Path(before_dir).resolve(), Path(after_dir).resolve()
    evidence_dir = Path(evidence_dir).resolve() if evidence_dir else None
    for label, directory in (("BEFORE", before_dir), ("AFTER", after_dir), ("--mask-evidence", evidence_dir)):
        if directory is not None and not directory.is_dir():
            refuse(f"{label} {directory} is not a directory")
    if evidence_dir == before_dir:
        refuse("--mask-evidence must be a second capture of BEFORE's binary, another directory than BEFORE")
    before_names, after_names = frame_names(before_dir), frame_names(after_dir)
    if not before_names:
        refuse(f"BEFORE {before_dir} holds no frame")
    report = after_dir.parent / "comparison.txt"
    if report.exists() and not report.read_text(errors="replace").startswith("theme pixels comparison"):
        refuse(f"{report} exists and is not a comparison this script wrote: move it away")
    diff_dir = after_dir.parent / "diff"
    if diff_dir.exists():
        if not (diff_dir / DIFF_MARKER).is_file():
            refuse(f"{diff_dir} exists and this script did not make it (it holds no {DIFF_MARKER}): move it away")
        shutil.rmtree(diff_dir)
    expected = expected_frames()
    evidence = mask_evidence(masks, before_dir, evidence_dir, expected) if masks and evidence_dir else None
    lines = [
        "theme pixels comparison",
        f"before: {before_dir}",
        f"after:  {after_dir}",
        "rule:   every frame of the script's list equal to its frame, exactly (8-bit RGBA, no tolerance), outside the masks;"
        f" a frame missing on either side is a difference ({len(expected)} frames expected)",
        f"masks:  {len(masks)}" + ("" if use_masks else " (--no-masks: the raw difference, to see what the masks hide)"),
        (f"mask evidence: {evidence_dir} (a second capture of the binary of BEFORE: each mask must hide a region that differs between the two)"
         if evidence_dir else "mask evidence: none given (--mask-evidence BEFORE2)"),
    ]
    problems = []
    for index, (glob, x, y, w, h, why) in enumerate(masks):
        note = ""
        if evidence is not None:
            hits, named = evidence[index]
            note = f"  evidence: differs in {len(hits)} of {named} frames"
            if not hits:
                problems.append(f"MASK WITHOUT EVIDENCE: {glob} x={x} y={y} w={w} h={h} ({why})")
        lines.append(f"  {glob}  x={x} y={y} w={w} h={h}  {why}{note}")
    compared = 0
    for name in expected:
        if name not in before_names:
            problems.append(f"MISSING IN BEFORE: {name}")
        if name not in after_names:
            problems.append(f"MISSING IN AFTER: {name}")
        if name not in before_names or name not in after_names:
            continue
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
        (diff_dir / DIFF_MARKER).write_text("made by test-theme-pixels-e2e.py --compare\n")
        subprocess.run(["magick", str(before_dir / f"{name}.png"), str(after_dir / f"{name}.png"), "-compose", "difference",
                        "-composite", "-evaluate", "multiply", "16", str(target)], check=True)
    for name in sorted((set(before_names) | set(after_names)) - set(expected)):
        where = " and ".join(side for side, names in (("BEFORE", before_names), ("AFTER", after_names)) if name in names)
        problems.append(f"NOT A FRAME OF THIS SCRIPT (in {where}): {name}")
    verdict = f"THEME PIXELS MATCH ({compared} frames)" if not problems and compared == len(expected) else "THEME PIXELS DIFFER"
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


def check_display(display):
    """Refuses a display the run may not use, with no effect on anything. A capture removes the set it replaces, so
    this runs before it does: a refused display must leave an earlier set as it was."""
    number = display[1:]
    if not re.fullmatch(r":\d+", display) or number == "97":
        refuse(f"--display must be :N and never :97 (got {display})")
    if display == os.environ.get("DISPLAY"):
        refuse(f"--display {display} is your own DISPLAY")
    if Path(f"/tmp/.X11-unix/X{number}").exists() or Path(f"/tmp/.X{number}-lock").exists():
        refuse(f"display {display} is taken")


def start_xvfb(display, log_path):
    number = display[1:]
    check_display(display)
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
            self.sent_at = []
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
            self.sent_at.append(time.time())
            print(f"SENT: {text!r} at {self.sent_at[-1]:.1f}", flush=True)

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
        if self.w.sent_at and time.time() - min(self.w.sent_at) > HEADER_BUDGET:
            raise Failure(f"{self.combo}/{state}: the oldest message of this world is {time.time() - min(self.w.sent_at):.0f} s old and its header "
                          f"reads '1 minute ago' from 45 s: the machine is too slow for this capture (budget {HEADER_BUDGET:.0f} s)")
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


# The transcript's scrollbar thumb once the chat holds the Markdown reply and two short turns, and where a drag takes it. Its
# track ends at x=1951 (the border pixel), so 1944 is 7 px inside it: on today's 10 px strip and on Ely's 12 px track.
THUMB_AT, THUMB_TO = (1944, 740), (1944, 640)
# Where the turn rail is hovered: in its strip, above its ticks (on a tick it opens a card with the time of the turn).
RAIL_HOVER_Y = 330


def hold_thumb(c, state, previous, grab_at, drag_to, rect, what, ready=None):
    """The thumb under the pointer (which the caller has moved to grab_at) held and dragged to drag_to, framed as "state"
    while it is held, never while a fading bar fades. "ready" runs while it is held, before the frame. The pointer is
    released and parked afterwards."""
    H, w = c.H, c.w
    H.x("mousedown", "1")
    try:
        time.sleep(0.3)
        for step in range(1, 7):
            H.move(w.window, grab_at[0] + (drag_to[0] - grab_at[0]) * step / 6, grab_at[1] + (drag_to[1] - grab_at[1]) * step / 6)
            time.sleep(0.15)
        time.sleep(0.5)
        if ready:
            ready()
        c.frame(state, previous, rect, what)
    finally:
        # A Failure raised while the thumb is held must not leave the button down for the next world.
        H.x("mouseup", "1")
    time.sleep(0.3)
    c.park()


def thumb_ink(c, vertical, fixed, track):
    """A thumb along the line the pointer grabs it on, as (first, last) in window pixels, or None. The line is one pixel thick,
    at x=fixed (vertical) or y=fixed, from track[0] to track[1]; track[2] is a pixel of it that is bare track, which neither the
    thumb at rest nor the thumb dragged covers. The thumb is the longest run of pixels that are not that pixel's colour."""
    first, last, bare = track
    rect = (fixed, first, 1, last - first) if vertical else (first, fixed, last - first, 1)
    pixels = list(zip(*[iter(c.crop(rect))] * 4))
    track_colour = pixels[bare - first]
    best, start = None, None
    for i, pixel in enumerate(pixels + [track_colour]):
        if pixel != track_colour:
            if start is None:
                start = i
        elif start is not None:
            if best is None or i - start > best[1] - best[0]:
                best = (start, i)
            start = None
    return (first + best[0], first + best[1] - 1) if best and best[1] - best[0] >= 8 else None


def thumb_slid(track):
    """The proof of a drag for a thumb that is drawn on its strip: where the thumb's ink is with the pointer on it, and the check,
    run while it is held, that the ink slid along the strip in the drag's direction by at least a quarter of the drag and is as long
    as it was. Only a thumb that was taken moves its own ink. A press beside the strip starts a text selection in the content: the
    ink stays, and where the selection is painted under the strip too (the terminal's), it makes the run along the line longer
    than the thumb."""
    def prove(c, what, grab_at, drag_to):
        vertical = drag_to[0] == grab_at[0]
        axis = 1 if vertical else 0
        fixed = grab_at[0] if vertical else grab_at[1]
        drag = drag_to[axis] - grab_at[axis]
        rest = thumb_ink(c, vertical, fixed, track)
        c.need(rest is not None, f"the thumb of the {what} is drawn on the line the pointer grabs it on", f"line {track}")
        # A press on a bare track is not a grab: a track that pages or jumps to the pointer would slide the ink all the same.
        c.need(rest[0] <= grab_at[axis] <= rest[1], f"the pointer grabs the thumb of the {what} at rest", f"thumb {rest}, pointer {grab_at[axis]}")

        def check():
            held = thumb_ink(c, vertical, fixed, track)
            slid = held[0] - rest[0] if held else 0
            length = rest[1] - rest[0]
            same = held is not None and abs((held[1] - held[0]) - length) <= max(6, length // 10)
            print(f"step: the thumb of the {what} was {rest} and is {held} while held: {slid} px for a drag of {drag} px, "
                  f"{'as long as it was' if same else 'NOT as long as it was'}", flush=True)
            c.need(same and slid * drag > 0 and abs(slid) >= max(8, abs(drag) / 4), f"the held thumb of the {what} slid along its strip",
                   f"{rest} -> {held}: {slid} px for a drag of {drag} px")
        return check
    return prove


def rows_scrolled(c, what, grab_at, drag_to):
    """The proof of a drag of the transcript's thumb: the text rows the transcript paints (the control socket's painted rows),
    and the check, run while it is held, that rows moved by more than 20 px or that other rows are painted. A press that missed
    the thumb scrolls nothing, and a selection does not move a painted row."""
    def painted():
        rows = {}
        for row in c.w.read()["painted"]:
            rows.setdefault(row["text"], float(row["y"]))
        return rows
    before = painted()
    c.need(bool(before), f"the transcript of the {what} paints text rows")

    def check():
        now = painted()
        moved = {text: round(y - before[text]) for text, y in now.items() if text in before and abs(y - before[text]) > 20}
        print(f"step: the transcript of the {what} paints {len(before)} rows, {len(now)} while held; moved: {moved}", flush=True)
        c.need(bool(moved) or set(now) != set(before), f"the held thumb scrolled the rows of the {what}")
    return check


def thumb_states(c, state, previous, grab_at, drag_to, rect, what, proof):
    """A scrollbar thumb hovered, then dragged by the pointer: the other two alphas of the thumb's ink (the first frame
    of the bar, at rest, is taken by the caller). The drag is framed only if "proof" (thumb_slid or rows_scrolled, called with the
    pointer on the thumb) finds, while it is held, something that only a thumb drag moves. No frame of the ink proves it (the ink
    changes under a pointer that only hovers), nor does a change in the content (a press beside the bar selects text there). The
    pointer is released and parked afterwards."""
    c.hover(grab_at)
    c.frame(f"{state}-hover", previous, rect, f"hovering the {what}")
    hold_thumb(c, f"{state}-drag", f"{state}-hover", grab_at, drag_to, rect, f"dragging the {what}", ready=proof(c, what, grab_at, drag_to))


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


def open_chat(c):
    """A chat on the stub claude in the Secondary half, the Primary half's pane launcher beside it, under the titlebar.
    Returns the composer's row, which says where the chat's column is."""
    c.w.start()
    c.w.open_chat("claude")
    row = c.w.read()["composerRow"]
    c.need(row["layout"] == "full", "the composer is in its Full layout, where Fast, Thinking and Context are chips", row["layout"])
    return row


# The chat is split in worlds of its own so that no frame is taken long after a message was sent: a header reads "just
# now" for 45 seconds, and every world holds the budget of Ctx.frame.


def chat_world(c):
    """The composer's chips and the titlebar button, in a chat with no message."""
    w, H = c.w, c.H
    row = open_chat(c)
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


def send_markdown_reply(c):
    c.w.reply_file.write_text(MARKDOWN_REPLY)
    c.w.send("replyfile")
    settle_chat(c)
    c.need("greeting" in c.w.read()["transcript_text"], "the Markdown reply is in the transcript")
    c.park()


def markdown_world(c):
    """A Markdown reply with highlighted code blocks, and the sideways bar of a code block."""
    open_chat(c)
    send_markdown_reply(c)
    c.frame("chat-markdown-code")
    # The block's bar ends at y=416 (its border): 409 is 7 px inside it.
    # The thumb rests at the strip's start (x=1224..1575 on y=409, the end inclusive) and the track is bare at x=1860: it slides right by the drag.
    thumb_states(c, "chat-sideways", "chat-markdown-code", (1400, 409), (1640, 409), (1224, 396, 700, 28), "sideways bar of a code block",
                 thumb_slid((1224, 1890, 1860)))


def transcript_world(c):
    """A chat that scrolls (the Markdown reply and a short turn), its turn rail and its scrollbar."""
    w = c.w
    row = open_chat(c)
    send_markdown_reply(c)
    w.send("ok")
    settle_chat(c)
    c.park()
    c.frame("chat-transcript")
    # Above the ticks: on a tick the rail opens a card that names the turn and the time it was sent.
    rail = (row["root"][0], 300, 24, 300)
    c.hover_until((row["root"][0] + 7, RAIL_HOVER_Y), rail, c.crop(rail), "hovering the left margin of the transcript")
    c.frame("chat-turn-rail", "chat-transcript", rail, "hovering the left margin of the transcript")
    c.park()
    thumb_states(c, "chat-scrollbar", "chat-transcript", THUMB_AT, THUMB_TO, (1930, 100, 30, 750), "transcript's scrollbar", rows_scrolled)


def toolcall_world(c):
    """A turn with a tool call and a thought, and the thought opened."""
    w, H = c.w, c.H
    row = open_chat(c)
    w.send("two replies")
    settle_chat(c)
    painted = {r["text"]: r for r in w.read()["painted"]}
    c.park()
    c.frame("chat-tool-call")
    second = float(painted["second reply"]["y"])
    first = float(painted["first reply"]["y"])
    print(f"step: pressing the thought's header at ({row['root'][0] + 70:.0f}, {second - 47:.0f}); first reply y={first:.0f}, second reply y={second:.0f}", flush=True)
    H.press(w.window, row["root"][0] + 70, second - 47)
    c.park()
    # The thought's body opens in the flow, so the rows on one side of it move: down, below it, when the transcript is short
    # and anchored to its top, up, above it, when it fills the window and is anchored to its bottom.
    start = {"first reply": first, "second reply": second}
    moved = w.wait("the thought opened", lambda r: any(p["text"] in start and abs(float(p["y"]) - start[p["text"]]) > 20 for p in r["painted"]))
    print(f"OK: {c.combo}: the thought opened: a row moved by more than 20 px {({p['text']: p['y'] for p in moved['painted'] if p['text'] in start})}", flush=True)
    remeasure(c)
    c.frame("chat-thought-open")


def files_world(c):
    """The file view with highlighted Rust, then a Markdown Preview in a pane narrower than its page, its horizontal bar held."""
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
    # It comes a moment after the file, so wait for it and let it settle. The region is the toast's right end, right of the
    # file view's vertical rule at x=1852 (which is there with the toast and without it): one colour until the toast comes.
    wait_for_toast(c, (1858, 836, 66, 52), "the code view")
    time.sleep(1.0)
    c.frame("file-view-code")
    preview_world(c)


def wait_for_toast(c, region, what):
    """Waits for the language-server toast over a file view's lower right corner. The region must be one colour without the toast
    and hold part of its text: anything else in it (a rule, a line of code) makes it pass at once and prove nothing. The polls it
    took are printed, so that a wait that never waited shows. A toast that never comes is a Failure, not a frame of a file view
    without it."""
    for polls in range(50):
        if len(set(zip(*[iter(c.crop(region))] * 4))) > 1:
            print(f"OK: {c.combo}: {what}: the toast came after {polls} polls of 0.3 s", flush=True)
            return
        time.sleep(0.3)
    raise Failure(f"{c.combo}: {what}: no language-server toast came within 15 s")


# The Preview's page is a fixed 720 px column, so a pane narrower than that scrolls it sideways under a bar of its own. Plain
# prose: a table or a fence would add the Markdown sideways bars, which the chat frames already hold.
PREVIEW_MD = """# A page wider than its pane

The Preview draws a fixed column of 720 px, so a pane that is narrower than the column scrolls the page sideways instead of
rewrapping the prose into a strip, the way the code view never wraps a source line.

A second paragraph, so that the page is more than a heading and a sentence: it has the body of a short note, a few lines of
plain words that make no table, no fence and no link.
"""
# The divider between the Primary and the Secondary half (6 px wide, from x=1128), dragged right to leave the Secondary 392 px wide.
DIVIDER_AT, DIVIDER_TO = (1131, 500), (1560, 500)
# The Preview's bar ends at y=909 (the border pixel under it): 902 is 7 px inside it, on today's 10 px strip and on Ely's 12 px
# track. The thumb starts at the pane's left edge at offset 0; it is grabbed 12 px from there.
PREVIEW_BAR_Y = 902


def drag_divider(c, start, end):
    """The divider between the halves dragged by the pointer, in steps, and the pointer released and parked."""
    H, w = c.H, c.w
    H.move(w.window, start[0] - 1, start[1])
    time.sleep(0.3)
    H.move(w.window, start[0], start[1])
    time.sleep(0.4)
    H.x("mousedown", "1")
    time.sleep(0.3)
    for step in range(1, 9):
        H.move(w.window, start[0] + (end[0] - start[0]) * step / 8, start[1])
        time.sleep(0.12)
    time.sleep(0.4)
    H.x("mouseup", "1")
    time.sleep(0.5)
    c.park()


def preview_world(c):
    """A Markdown file in Preview, in a pane narrower than its page: the page's horizontal bar, held by a drag. Taken after
    file-view-code, in the same file view, with the file left untracked so that the first frame is what it always was."""
    w = c.w
    page = w.repo / "docs" / "preview.md"
    page.parent.mkdir(exist_ok=True)
    page.write_text(PREVIEW_MD)
    w.ctl("surface", "editor", "open", "--path", str(page))
    for _ in range(50):
        state = json_of(w.ctl("surface", "editor", "state", check=False).stdout)
        if state.get("language") == "Markdown" and state.get("mode") == "preview":
            break
        time.sleep(0.3)
    c.need(state.get("language") == "Markdown" and state.get("mode") == "preview", "the file view holds docs/preview.md as a Markdown Preview",
           f"language {state.get('language')}, mode {state.get('mode')}")
    drag_divider(c, DIVIDER_AT, DIVIDER_TO)
    layout = layout_of(c)
    c.need(int(layout["secondaryWidth"]) < 720, "the Secondary half is narrower than the Preview's 720 px column", layout["secondaryWidth"])
    secondary = json.loads(layout["shellRects"])["secondary"]
    # The language-server toast of this file arrives a moment after it, over the pane's lower right corner: wait for it, as for the code view's.
    wait_for_toast(c, (int(secondary[0]) + 140, 830, 240, 50), "the Preview")
    time.sleep(1.0)
    page_top = (int(secondary[0]), 160, int(secondary[2]), 70)
    grab = (int(secondary[0]) + 12, PREVIEW_BAR_Y)
    c.hover(grab)
    before = c.crop(page_top)
    # No frame to compare against: the page moving sideways under the held thumb is what proves the thumb was taken.
    hold_thumb(c, "file-preview-sideways", None, grab, (grab[0] + 130, grab[1]), None, "dragging the Preview's horizontal bar",
               ready=lambda: c.need(c.crop(page_top) != before, "the page moved sideways under the held bar"))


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


# Where Sirio's close confirmation draws (the modal sheet of modal.rs, centred in the window; its card is about 360x140 at
# (920, 430)): the step is checked inside the first rectangle, and the second is the card's inside, which must follow the
# theme (see seeding_check).
MODAL_RECT = (900, 410, 400, 180)
MODAL_CARD = (930, 440, 340, 120)


def terminal_world(c):
    """A terminal tab with 400 lines of output (its scrollbar), then Sirio's own close confirmation."""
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
    # The thumb rests at the strip's end (y=856..965 on x=1946, the pane's border row last: the line stops there, because the status
    # bar below it is not the track's colour in every theme), the track is bare at y=300: the thumb slides up with the drag.
    thumb_states(c, "terminal-scrollbar", "terminal-scrollbar", (1946, 910), (1946, 700), (1930, 80, 30, 885), "terminal's scrollbar",
                 thumb_slid((80, 966, 300)))
    # Sirio's own modal sheet (render_modal): ctrl+alt+w on the focused terminal holds the close of its pane, here of its
    # tab, for confirmation. Closing a tab from the tab bar goes to the platform's prompt instead, which on X11 is gpui's
    # fallback card in colours of its own, so it would prove nothing about modal.rs.
    before = c.crop(MODAL_RECT)
    for _ in range(3):
        H.press(w.window, 1500, 300)
        time.sleep(0.4)
        H.x("key", "ctrl+alt+w")
        time.sleep(1.0)
        if c.crop(MODAL_RECT) != before:
            break
    else:
        raise Failure(f"{c.combo}: ctrl+alt+w did not open the close confirmation")
    c.park((1500, 120))
    c.wait_crop_changed(MODAL_RECT, before, "the close confirmation settled")
    c.frame("modal-close-pane", "terminal-scrollbar-drag", MODAL_RECT, "closing the terminal's pane")


# The Agents page's search field (the window's pixels, its centre).
AGENT_SEARCH = (1269, 108)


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
    # The Agents page again, its search holding a name that no agent has: the empty state. Taken last, so that the three
    # frames above are what they always were.
    w.ctl("surface", "settings", "open", "--section", "agents")
    time.sleep(1.5)
    c.H.press(w.window, AGENT_SEARCH[0], AGENT_SEARCH[1])
    time.sleep(0.6)
    c.H.x("type", "--delay", "40", "zzznomatch")
    time.sleep(0.8)
    # The field blinks its caret while it holds the keys; a click on the page's blank margin takes them away and keeps the query.
    c.H.press(w.window, 2000, 800)
    c.park((2000, 800))
    c.frame("settings-agents-empty", "settings-agents", (400, 200, 1500, 500), "searching the Agents page for a name that no agent has")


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
    """The worktree picker: a project with no worktree selected, the picker closed and open."""
    w, H = c.w, c.H
    project_added(c)
    w.ctl("close-workspace", "--workspace", str(w.repo), check=False)
    time.sleep(1.5)
    c.park()
    c.frame("worktree-picker")
    H.press(w.window, 1130, 599)
    time.sleep(0.8)
    c.frame("worktree-picker-open", "worktree-picker", (900, 560, 460, 260), "opening the picker")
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
    # The diff's bar ends at y=965 (the panel's border): 958 is 7 px inside it. Its thumb (x=2097..2121 on y=958) slides right with
    # the drag; the track is bare at x=1970.
    thumb_states(c, "changes-sideways", "changes-diff", (2110, 958), (2150, 958), (2060, 945, 130, 25), "diff's sideways bar",
                 thumb_slid((1962, 2190, 1970)))


# Where the pointer rests while a menu is photographed (the empty terminal pane: no row, trigger or tooltip under it) and where a
# press closes it (every menu closes on a press outside it).
MENU_PARK = (1100, 600)


def layout_of(c):
    return json_of(c.w.ctl("surface", "layout", "read").stdout)


def shell_rects(c):
    """The drawn rects of the shell and the sidebar, [x, y, w, h] in window pixels (null while one is not drawn)."""
    return json.loads(layout_of(c)["shellRects"])


def centre(rect):
    return rect[0] + rect[2] / 2, rect[1] + rect[3] / 2


def menu_frame(c, state, region, open_it):
    """One menu fully open and still: opened by open_it, proved open by the pixels of the region (a baseline taken with the
    pointer parked, then a crop that differs from it and holds still), framed, and closed by a press on the empty pane. The
    region must come back to the baseline before the next menu opens, so that no frame shows one menu over another."""
    c.park(MENU_PARK)
    idle = c.crop(region)
    open_it()
    c.park(MENU_PARK)
    c.wait_crop_changed(region, idle, f"the {state} menu opened")
    c.frame(state)
    c.H.press(c.w.window, *MENU_PARK)
    c.park(MENU_PARK)
    deadline = time.time() + 8
    while c.crop(region) != idle:
        if time.time() > deadline:
            raise Failure(f"{c.combo}: {state}: the region did not come back to what it was before the menu opened")
        time.sleep(0.3)
    print(f"OK: {c.combo}: the {state} menu closed and its region is what it was before it opened", flush=True)


def menus_world(c):
    """The sidebar's context, view, bell, New Chat, add project and worktree close menus, the tab bar's "+" menu and the tab
    context menu, each fully open and still, one at a time. The bell is empty (Nothing needs you): its entries would carry the
    age of a session. The repository has a second, linked worktree (other) so that a card has the cross that opens the closure
    menu: the primary checkout has none."""
    w, H = c.w, c.H
    subprocess.run(["git", "worktree", "add", "-q", "-b", "other", str(w.dir / "other")], cwd=w.repo, check=True)
    project_added(c)
    # The agents the app has probed (main.rs chat_agents, which also counts Claude on its native transport: the Open list's
    # openListAgents): wait until two reads a second apart agree, and need the two stub agents. This proves the app's agent
    # probes have finished and stopped changing, and the launch sources they produce are what the sidebar is given. It does not
    # read the rows of the sidebar's own New Chat menu, which draws its own chat_agents (every adapter whose source launches a
    # chat: OpenCode here, and Other agents); that menu is proved open by its pixels, and its frame is stable by the three
    # equal captures and by before-a matching before-b.
    previous = None
    for _ in range(40):
        agents = layout_of(c).get("openListAgents")
        if agents and agents == previous:
            break
        previous = agents
        time.sleep(1.0)
    else:
        raise Failure(f"{c.combo}: the agents the Open list offers never settled ({previous})")
    c.need(agents == "claude,opencode", "the Open list offers the two stub agents", agents)
    time.sleep(1.0)
    shell, rail = shell_rects(c), json.loads(layout_of(c)["railRects"])
    title, bell, new_chat, card = shell["sidebarTitle"], shell["sidebarBell"], shell["sidebarNewChat"], shell["sidebarCard"]
    strip, new_tab = shell["primaryStrip"], rail["new"]
    collapse, cross = shell["sidebarHeaderCollapseAll"], shell["sidebarCardRemove"]
    c.need(all((title, bell, new_chat, card, strip, new_tab, collapse, cross)),
           "the sidebar's title, bell, New Chat, card, section header and the cross of a removable card, the tab strip and its + are drawn")
    # The section header's add project button is the last of three 20 px buttons 4 px apart, the first two drawn only under the pointer
    # and located all the same: it sits one gap right of collapse all. It hangs its menu under itself, the menu as wide as the sidebar
    # or more (the region is wider than the sidebar, so that either width and its anchoring are inside it).
    add = (collapse[0] + collapse[2] + 4, collapse[1], 20, 20)
    c.need(add[0] + add[2] <= title[0] + 300, "the add project button is inside the sidebar", add)
    # The sidebar's menus hang under their triggers; the context menu opens at the press; the + menu hangs under its button.
    under = lambda rect, height: (4, int(rect[1] + rect[3]) + 2, 300, height)
    menu_frame(c, "sidebar-context-menu", (int(card[0]) + 90, int(card[1]) + 10, 340, 200),
               lambda: H.press(w.window, card[0] + 95, card[1] + card[3] / 2, button="3"))
    menu_frame(c, "sidebar-view-menu", under(title, 90), lambda: H.press(w.window, *centre(title)))
    menu_frame(c, "sidebar-bell-menu", under(bell, 70), lambda: H.press(w.window, *centre(bell)))
    menu_frame(c, "sidebar-new-chat-menu", under(new_chat, 90), lambda: H.press(w.window, *centre(new_chat)))
    menu_frame(c, "sidebar-add-project-menu", (4, int(add[1] + add[3]) + 2, 560, 120), lambda: H.press(w.window, *centre(add)))

    def close_worktree():
        # The cross is drawn only while the pointer is on its card; the menu opens at the click.
        c.hover(centre(cross))
        H.press(w.window, *centre(cross))
    menu_frame(c, "sidebar-worktree-close-menu", (int(cross[0]) - 20, int(cross[1]) - 10, 330, 170), close_worktree)
    menu_frame(c, "new-tab-menu", (int(new_tab[0]) - 20, int(new_tab[1] + new_tab[3]) + 2, 300, 150), lambda: H.press(w.window, *centre(new_tab)))
    menu_frame(c, "tab-context-menu", (int(strip[0]), int(strip[1] + strip[3]) + 2, 460, 430),
               lambda: H.press(w.window, strip[0] + 40, strip[1] + strip[3] / 2, button="3"))


# More projects than the list is tall: each adds a project row and its worktree row, 74 px in all, and 17 of them fill 1258 px of a
# list 816 px tall.
SIDEBAR_PROJECTS = 16
# The list's bar ends at x=303 (the sidebar's border pixel, its thumb 291..296): 296 is 7 px inside it, on the thumb today and on
# Ely's later. The list starts at y=149 and the thumb at offset 0 starts there; it is grabbed 12 px from there.
SIDEBAR_BAR_X, SIDEBAR_LIST_TOP = 296, 149


def sidebar_world(c):
    """A sidebar that overflows, its bar held by a drag: the bar fades while it idles, so it is framed only while held."""
    w, H = c.w, c.H
    project_added(c)
    for index in range(SIDEBAR_PROJECTS):
        project = w.dir / "projects" / f"project-{index:02d}"
        project.mkdir(parents=True, exist_ok=True)
        for command in (["git", "init", "-q", "-b", "main"], ["git", "config", "user.email", "t@example.com"],
                        ["git", "config", "user.name", "Tester"], ["git", "commit", "-q", "--allow-empty", "-m", "first"]):
            subprocess.run(command, cwd=project, check=True)
        w.ctl("project", "add", str(project))
    for _ in range(50):
        if len(json.loads(w.rpc("project.list")["projects"])) == SIDEBAR_PROJECTS + 1:
            break
        time.sleep(0.3)
    else:
        raise Failure(f"{c.combo}: the sidebar never listed {SIDEBAR_PROJECTS + 1} projects")
    time.sleep(2.0)
    c.park(MENU_PARK)
    top = json.loads(layout_of(c)["sidebarList"])
    c.need(top["scrolled"] is not None and abs(top["scrolled"]) < 1, "the list is scrolled to its top", top)
    grab = (SIDEBAR_BAR_X, SIDEBAR_LIST_TOP + 12)
    # An idle bar is invisible and still grabbable (the pointer resting on it draws nothing): the press takes the thumb where it
    # sits, and the list scrolling under the held thumb is what proves it was taken.
    c.hover(grab)

    def held():
        read = layout_of(c)
        scrolled = json.loads(read["sidebarList"])["scrolled"]
        c.need(scrolled is not None and scrolled > 50, "the held thumb scrolled the list", scrolled)
        c.need(json.loads(read["shellRects"])["sidebarHoverCard"] is None, "no hover card is open over the list")

    hold_thumb(c, "sidebar-scrollbar-drag", None, grab, (grab[0], grab[1] + 200), None, "dragging the sidebar's bar", ready=held)


WORLDS = [("chat", chat_world), ("markdown", markdown_world), ("transcript", transcript_world), ("toolcall", toolcall_world),
          ("files", files_world), ("terminal", terminal_world), ("settings", settings_world), ("history", history_world),
          ("picker", picker_world), ("changes", changes_world), ("menus", menus_world), ("sidebar", sidebar_world)]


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
    binary = Path(args.bin).resolve()
    if binary.is_relative_to(ROOT / "rust" / "target"):
        refuse(f"{binary} is inside rust/target: copy the three binaries out of it and pass the copy (a build in progress would change under the run)")
    control, host = binary.parent / "sirioctl", binary.parent / "sirio-host"
    for path in (binary, control, host):
        if not os.access(path, os.X_OK):
            refuse(f"{path} is not an executable (sirioctl and sirio-host are taken from beside sirio)")
    if not LVP_ICD.is_file():
        refuse(f"Mesa's software Vulkan ({LVP_ICD}) is required; SIRIO_CAPTURE_VK_ICD names another file")
    for tool in ("Xvfb", "xdotool", "xwininfo", "xprop", "xdpyinfo", "import", "identify", "magick", "git"):
        if not shutil.which(tool):
            refuse(f"{tool} is required")
    # Every refusal that depends on the arguments and the machine comes before the first removal below.
    check_display(args.display)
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
    # A run removes what it is about to write and nothing else. A whole run owns the four combinations, logs/ and
    # transcript.log; a partial one (--only, --worlds) only the frames of its worlds in its combinations, and it
    # writes transcript-partial.log and logs/xvfb-partial.log.
    partial = bool(only or chosen)
    if partial:
        for base, appearance in combinations:
            for kind, _ in worlds:
                for frame in WORLD_FRAMES[kind]:
                    (out / f"{base}-{appearance}" / f"{frame}.png").unlink(missing_ok=True)
                    (out / f"{base}-{appearance}" / f".{frame}.png").unlink(missing_ok=True)
        (out / "logs").mkdir(exist_ok=True)
    else:
        for stale in [out / f"{base}-{appearance}" for base, appearance in COMBINATIONS] + [out / "logs", out / "transcript.log"]:
            if stale.is_dir():
                shutil.rmtree(stale)
            elif stale.exists():
                stale.unlink()
        (out / "logs").mkdir()
    sys.stdout = Tee(sys.__stdout__, out / ("transcript-partial.log" if partial else "transcript.log"))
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
    xvfb = start_xvfb(args.display, out / "logs" / ("xvfb-partial.log" if partial else "xvfb.log"))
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
                    if sorted(context.taken) != sorted(WORLD_FRAMES[kind]):
                        raise Failure(f"the {kind} world took {sorted(context.taken)}, not the frames it declares: {sorted(WORLD_FRAMES[kind])}")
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
        failures += seeding_check(out, combinations, [kind for kind, _ in worlds])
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


def seeding_check(out, combinations, kinds):
    """The settings reached the app: a reference frame must differ between bases and between appearances, and Sirio's
    own modal card must follow the appearance (gpui's fallback prompt, which a tab's close from the tab bar opens on X11,
    is drawn in white and grey whatever the theme)."""
    names = [f"{b}-{a}" for b, a in combinations]
    problems = []
    if "terminal" in kinds:
        for left, right in (("argilla-light", "argilla-dark"), ("notte-light", "notte-dark")):
            if left in names and right in names:
                a, b = out / left / "modal-close-pane.png", out / right / "modal-close-pane.png"
                if not a.is_file() or not b.is_file():
                    problems.append(f"seeding check: modal-close-pane is missing for {left} or {right}")
                elif crop_bytes(a, MODAL_CARD) == crop_bytes(b, MODAL_CARD):
                    problems.append(f"seeding check: the card of modal-close-pane is the same in {left} and {right}: it does not follow the theme")
                else:
                    print(f"OK: the card of modal-close-pane differs between {left} and {right}", flush=True)
    pairs = [("argilla-light", "notte-light"), ("argilla-dark", "notte-dark"), ("argilla-light", "argilla-dark"), ("notte-light", "notte-dark")] if "chat" in kinds else []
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
    parser.add_argument("--mask-evidence", metavar="BEFORE2")
    parser.add_argument("--display", default=":91", metavar=":N")
    parser.add_argument("--only", metavar="NAME,...")
    parser.add_argument("--worlds", metavar="NAME,...")
    parser.add_argument("--no-masks", action="store_true")
    args = parser.parse_args()
    if bool(args.capture) == bool(args.compare):
        parser.error("exactly one of --capture and --compare")
    if args.no_masks and not args.compare:
        parser.error("--no-masks belongs to --compare")
    if args.mask_evidence and (not args.compare or args.no_masks):
        parser.error("--mask-evidence belongs to --compare, without --no-masks")
    if args.capture and not args.bin:
        parser.error("--capture needs --bin PATH, a copy of sirio, sirioctl and sirio-host made out of rust/target (there is no default: no run executes a binary out of rust/target)")
    try:
        return capture_main(args) if args.capture else compare_main(*args.compare, use_masks=not args.no_masks, evidence_dir=args.mask_evidence)
    except Refused as why:
        print(f"refused: {why}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
