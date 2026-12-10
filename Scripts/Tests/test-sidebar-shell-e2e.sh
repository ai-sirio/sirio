#!/bin/bash
set -eEuo pipefail

# End-to-end test of the sidebar in Codex's shell (spec
# docs/superpowers/specs/2026-11-17-sidebar-codex-shell-design.md §3, §6): a
# real, isolated debug Sirio on a real git repository under a private Xvfb,
# driven with real X clicks, wheel turns and keys at the pixels the app reports
# (`surface layout read`'s shellRects) and read back over the control socket
# (`surface attention read`'s `sidebar` object and `projects`). Each step
# asserts, writes its rows to measurements.tsv and captures frames/. It proves,
# in order:
#    1  one repo with two worktrees, added and selected: the title, bell, search,
#       New Chat row and section header are drawn; the project row is 31 px, the
#       one-line card 31, the section header 28, the New Chat row 31
#    2  the redesign of the project row and the guide (spec
#       docs/superpowers/specs/2026-11-20-sidebar-codex-rows-design.md): the folder
#       icon's centre is the New Chat icon's centre (its row pads 6, its icon is 14),
#       the guide is 1 px wide, starts at the project row's bottom and is centred
#       under the folder. The project row draws no band: a crop of it, from 140 px
#       in to 50 px before its right end and its full height (its top and bottom
#       pixel rows included), is one colour, and it is the colour of the section
#       header between its title and its +. On the frame where the first card is
#       selected (its wash is under the line) the guide's column, from its top to
#       the second card's bottom, differs pixel by pixel from the column 3 px to its
#       left, and the 4 rows under that bottom do not (the line stops)
#    3  a click on the project row folds it (its cards and its guide leave the
#       list), another unfolds it; the row and the section header are captured
#       with the pointer on them and off, and the crops of their right ends are
#       asserted to change.
#       The hover-only controls are also judged by pixels, each cropped at its
#       own rect (the app reports them: sidebarSectionAdd, sidebarSectionMenu,
#       sidebarHeaderExpandAll, sidebarHeaderCollapseAll): more than one
#       colour under the pointer, exactly one (uniform) at rest. frames/ keep
#       the by-eye record
#    4  the title menu switches to Sessions (the Projects rows are not drawn) and
#       back, by real clicks on the menu's rows. The menu is captured in both views
#       (title-menu, title-menu-sessions): the check in a row's leading slot is on the
#       current view's row alone, so the slots of the two frames differ
#    5  the pointer on a card: after 500 ms the hover card is open beside the
#       sidebar (its left edge at least left.x + left.w + 4: 4 px past the sidebar's
#       visible right edge, border included), the hover card and the open state
#       agree, the star's rect lies inside the card. The main worktree is the
#       Primary (the served `primary` flag is read): its filled star is in its seat
#       at rest too (its rect holds more than one colour under the pointer and at
#       rest), a plain card shows its outline star and its cross under the pointer
#       (judged by eye in frames/; the cross's own rect, sidebarCardRemove, holds
#       more than one colour under the pointer and one at rest). A click on the
#       Primary's star unsets it (the flag goes true then false, and the same
#       card's star crop differs); a second click restores it
#    6  one session made unread (a codex stub reports running then done while the
#       other worktree is selected): the bell reads "unread"; a click on the bell
#       opens its menu; a click on the entry selects the session's tab and the bell
#       reads nothing. Then the sidebar is widened to 420 px by its grab strip and the
#       bell's menu (empty now) is opened again: its card hangs 6 px under the bell and
#       ends at the bell's right edge, a placement Sirio computes and the 300 px sidebar
#       hides (the window's margin pins the card at x = 8 there); the sidebar goes back
#       to 300 px
#    7  a click on Search shows the filter field (filterShown), Esc hides it
#    8  a click on the centre pane (listFocused false), then on a card
#       (listFocused true), then on the centre pane again (false); the list draws
#       no focus ring, so its left edge is the same focused and unfocused
#    9  a plain folder (no .git) added as a project: its card is named after the
#       folder (the debug read's cards: name, fallback true, missing false, the
#       worktree being the folder's real path). The folder is selected, the app
#       quits, the folder is moved away and the app relaunched: the same card still
#       reads the folder's name (never "main"), and reads missing
#   10  a worktree with many tabs: 8 terminal tabs opened in the selected worktree
#       through the control socket; its card lists 9 pills or more,
#       is still 31 px high and its star's rect lies inside the card (the pill
#       strip is clipped, the seat is not pushed out)
#   11  a third project with 40 worktrees: the list is captured at rest, after a
#       wheel turn with the pointer off the list (idle frame, bar up) and 2.2 s
#       later (bar faded). The list body is the same in the last two (the list had
#       stopped), and the bar is judged by direction: the 14 px strip beside the
#       list's right edge holds, in the visible frame, a vertical run of at least 30
#       px of one colour that is not the strip's ground (the thumb: a status bloom
#       is short), and in the faded frame the same column holds no run of 30 px of
#       that colour. A bar drawn only in the faded frame fails; so does no bar at
#       all. The body differs from the rest frame (the list overflowed and moved).
#       Two judgements follow on the same bar. The view is switched to Sessions and
#       back through the title menu, and the click on the Projects row is followed at
#       once by a burst of bare captures, ended by the first one that finishes 3.5 s
#       after the click once there are 6, or by the 30th: in every frame of it the
#       thumb's column holds no 30 px run of the thumb's colour (the bar does not flash
#       when its list comes back, as Ely's Scrollbar::auto did for about 1.2 s), and the
#       run fails if a frame's scan reads the visible frame's thumb differently (its
#       strip's ground changed, or the crop failed). The check also
#       fails as inconclusive, and never passes, when no frame shows the Projects list again
#       at the offset the wheel left it at, or when two grabs from the click up to the
#       first such frame may lie 850 ms or more apart (two consecutive captures took that
#       long together; a flash could fall between them; the longest span is in the row). Then the pointer rests on the thumb for 2.2 s
#       (longer than the bar's hold and fade), no wheel turned: the strip still holds a
#       run of 30 px or more off the faded frame's ground (the bar stays up under the
#       pointer), no hover card has opened (the bar's track takes the pointer) and the
#       list has not moved
#   12  the sticky project header at interface font 18 (there is no live setting
#       verb: the app is quit, appearance.uiFontSize=18 is written to its database
#       and it is relaunched). A fourth project, a second repository of 40
#       worktrees, is added after the third. A card is drawn 36 px high, and the
#       wheel turns the list to an offset past where Sidebar::sticky_section's row
#       sum (a card counted at 31) already named the fourth project, and short of
#       where the drawn rows bring its header to the top: `surface layout read`'s
#       `sidebarList` names the third project as sticky, not the fourth
# Every step ends with its captures; the run ends with
# SIDEBAR SHELL E2E OK (<appearance>).
#
# The hover card and the bell's reading are polled together with the socket:
# `hoverCardRow` (the hovered worktree's path) can be set a frame before the card
# is drawn, so a wait asks for both to agree. Closed parts read null, not absent.
#
# Two routes are not a hand's: the unread session comes from a codex stub (a
# shell running a script named codex that runs sirioctl notify --status, the
# command every agent hook runs), because no production path registers a spawned
# agent; and the unread session is left by selecting the other worktree over the
# socket (select-workspace). Everything else is a real X click or key.
#
# Isolation: the app starts under env -i with an allowlist (launch_app), from a
# copy of its binary with no sirio-host beside it and SIRIO_HOST_BIN naming a
# missing file. PATH is the notify-send stub, the run's bin (the codex stub),
# then /usr/bin:/bin; HOME, XDG directories, the database, the socket and the
# credentials are the run's own. Every process the app starts carries
# SIRIO_SIDEBAR_E2E_RUN=<run dir>; the last check quits the app and fails if any
# of them is still alive.
#
# --state-only runs with no display: nothing paints, so no rect exists and no
# click can be sent. It checks the control socket answers with the sidebar read
# and ends with SIDEBAR SHELL E2E OK (state only). A framed run needs --display
# :N, a private Xvfb of at least 1600x1000 that this user started (never
# $DISPLAY), Mesa's lavapipe (lvp_icd*.json), import, identify, xwininfo, xprop,
# xdotool and ImageMagick's magick or convert.
#
# The artifact: --out-dir DIR (must be empty; default
# artifacts/sidebar-shell-e2e-<stamp>-<pid>) keeps transcript.log, app.log,
# measurements.tsv (case, key, expected, drawn, ok), reads/ (the decoded rects
# and sidebar state of every successful read), attention-*.json and PID-matched
# window captures in frames/, named <what>-<appearance>.png. Run once with
# --appearance light and once with --appearance dark.
#
# Usage: Scripts/Tests/test-sidebar-shell-e2e.sh --display :N [--state-only]
#          [--appearance light|dark] [--out-dir DIR] [--bin-dir DIR]
#   --bin-dir DIR     run sirio and sirioctl from DIR, copies made out of the build beforehand (no sirio-host
#                     is needed or used: the app always starts from a copy with none beside it): no cargo runs
#                     and no lock is taken. A DIR that is, or reaches into, a cargo target directory (rust/target,
#                     CARGO_TARGET_DIR, any directory with cargo's CACHEDIR.TAG) is refused (exit 2) before anything
#                     is written. Without it the script builds and copies in one hold of the cargo lock (build_and_copy
#                     in the sourced Scripts/Tests/lib/bin-dir.sh, which takes `~/.cache/sirio-wt/.cargo.lock` itself:
#                     never wrap the script in a flock of your own, a nested flock on the same file hangs) and runs the copies
#   Xvfb :93 -screen 0 1720x1000x24 &   # a private display for a framed run

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
. "$ROOT/Scripts/Tests/lib/bin-dir.sh"  # sets TARGET_DIR; in_cargo_target, check_bin_dir, build_and_copy
# BIN is the app and CTL sirioctl: from --bin-dir, else copies of the build (set below).
BIN=""
CTL=""
BIN_DIR=""
WINDOW_W=1600
WINDOW_H=1000
STATE_ONLY=0
OUT_DIR=""
APPEARANCE=""
DISPLAY_TARGET=""
while [ $# -gt 0 ]; do
  case "$1" in
    --state-only) STATE_ONLY=1; shift ;;
    --out-dir) OUT_DIR="$2"; shift 2 ;;
    --display) DISPLAY_TARGET="$2"; shift 2 ;;
    --appearance) APPEARANCE="$2"; shift 2 ;;
    --bin-dir) BIN_DIR="${2:?--bin-dir needs a directory}"; shift 2 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

refuse() { echo "refused: $*" >&2; exit 2; }
case "$APPEARANCE" in ""|light|dark) ;; *) refuse "--appearance is light or dark, not $APPEARANCE" ;; esac
# --bin-dir names copies of sirio and sirioctl: check_bin_dir (lib/bin-dir.sh) refuses, exit 2, a directory in a cargo
# target directory and a binary that resolves into one. It comes before anything is created, so a refused run leaves an
# earlier artifact as it was.
[ -z "$BIN_DIR" ] || check_bin_dir "$BIN_DIR" sirio sirioctl
[ "$STATE_ONLY" -eq 0 ] || [ -z "$DISPLAY_TARGET" ] || refuse "--state-only runs with no display; drop --display"
display_number() { # DISPLAY-string
  [[ "$1" =~ ^([A-Za-z0-9._-]*):([0-9]+)(\.[0-9]+)?$ ]] || return 0
  [ -z "${BASH_REMATCH[1]}" ] || [ "${BASH_REMATCH[1]}" = localhost ] || return 0
  echo $((10#${BASH_REMATCH[2]}))
}
IM=""
if [ "$STATE_ONLY" -eq 0 ]; then
  for tool in import identify xwininfo xprop xdotool timeout; do
    command -v "$tool" >/dev/null || refuse "$tool is required for a framed run; pass --state-only to skip the clicks"
  done
  IM=$(command -v magick || command -v convert || true)
  [ -n "$IM" ] || refuse "ImageMagick's magick or convert is required to compare the captures"
  [ -n "$DISPLAY_TARGET" ] || refuse "no --display: the clicks need a display of their own; pass --display :N (a private Xvfb), or --state-only"
  target_number=$(display_number "$DISPLAY_TARGET")
  [ -n "$target_number" ] || refuse "--display takes a local X display such as :93, not '$DISPLAY_TARGET'"
  [ "$target_number" != "$(display_number "${DISPLAY:-}")" ] \
    || refuse "--display $DISPLAY_TARGET is this session's own \$DISPLAY: start a private display (Xvfb :$target_number -screen 0 1720x1000x24) and pass it"
  ps -u "$(id -u)" -o args= | python3 -c 'import re, sys; n = sys.argv[1]; sys.exit(0 if any(re.search(r"(^|/)Xvfb :" + n + r"( |$)", line) for line in sys.stdin) else 1)' "$target_number" \
    || refuse "no Xvfb :$target_number is running as $(id -un): start a private one (Xvfb :$target_number -screen 0 1720x1000x24 &)"
  DISPLAY_TARGET=":$target_number"
  geometry=$(DISPLAY="$DISPLAY_TARGET" timeout 5 xdotool getdisplaygeometry 2>/dev/null || true)
  [ -n "$geometry" ] || refuse "no X server answers on $DISPLAY_TARGET"
  { [ "${geometry% *}" -ge "$WINDOW_W" ] && [ "${geometry#* }" -ge "$WINDOW_H" ]; } \
    || refuse "the display is ${geometry% *}x${geometry#* }, smaller than the ${WINDOW_W}x${WINDOW_H} window: start a larger Xvfb"
fi

[ -n "$OUT_DIR" ] || OUT_DIR="$ROOT/artifacts/sidebar-shell-e2e-$(date +%Y%m%d-%H%M%S)-$$"
if [ -d "$OUT_DIR" ] && [ -n "$(ls -A "$OUT_DIR")" ]; then
  refuse "$OUT_DIR already has content (pass a new --out-dir)"
fi
mkdir -p "$OUT_DIR/frames" "$OUT_DIR/reads"
exec > >(tee "$OUT_DIR/transcript.log") 2>&1

STEP=setup
fail() { echo "FAIL: $STEP: $*" >&2; exit 1; }
trap 'echo "FAIL: $STEP: \`$BASH_COMMAND\` failed (exit $?)" >&2' ERR
step() { # n text
  STEP="step $1"
  echo "step $1: $2"
}
[ "$(uname -s)" = Linux ] || fail "this E2E runs on Linux"
command -v git >/dev/null || fail "git is required"
command -v python3 >/dev/null || fail "python3 is required"
echo "display: ${DISPLAY_TARGET:-none (--state-only)}; appearance: ${APPEARANCE:-default}"
TAG="${APPEARANCE:-default}"

# The seed repositories read no git configuration of the user's.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

# ---- the run's own directory and what must be stopped ---------------------
RUN_DIR=$(mktemp -d "${TMPDIR:-/tmp}/sirio-sidebar-XXXXXX")
APP_PID=""
run_processes() {
  python3 - "$RUN_DIR" <<'PY'
import os, sys
marker = b"SIRIO_SIDEBAR_E2E_RUN=" + sys.argv[1].encode() + b"\0"
for entry in os.listdir("/proc"):
    if not entry.isdigit() or int(entry) == os.getpid():
        continue
    try:
        environ = open(f"/proc/{entry}/environ", "rb").read()
    except OSError:
        continue
    if marker in environ:
        print(entry)
PY
}
stop_run_processes() {
  local pids _
  for _ in $(seq 1 15); do
    pids=$(run_processes)
    [ -n "$pids" ] || return 0
    # shellcheck disable=SC2086 # one pid per word
    kill $pids 2>/dev/null || true
    sleep 0.2
  done
  # shellcheck disable=SC2086 # one pid per word
  kill -9 $(run_processes) 2>/dev/null || true
}
cleanup() {
  [ -z "$APP_PID" ] || { kill "$APP_PID" 2>/dev/null || true; wait "$APP_PID" 2>/dev/null || true; }
  stop_run_processes
  cp "$RUN_DIR"/*.log "$RUN_DIR"/stub/stub.log "$OUT_DIR/" 2>/dev/null || true
  rm -rf --one-file-system "$RUN_DIR"
}
trap cleanup EXIT

if [ -n "$BIN_DIR" ]; then
  BIN="$BIN_DIR/sirio"
  CTL="$BIN_DIR/sirioctl"
  echo "binaries: sirio and sirioctl from $BIN_DIR (--bin-dir, no build)"
else
  # What runs is a copy, made in one hold of the cargo lock: the app in alone/ (below), with no sirio-host beside it,
  # and sirioctl, which this script and the codex stub run.
  BIN="$RUN_DIR/alone/sirio"
  CTL="$RUN_DIR/ctl/sirioctl"
  build_and_copy sirio="$BIN" sirioctl="$CTL" 2>>"$RUN_DIR/build.log" \
    || { tail -n 40 "$RUN_DIR/build.log" >&2; fail "the build failed"; }
fi
[ -x "$BIN" ] || fail "no $BIN"
[ -x "$CTL" ] || fail "no $CTL"
echo "sirioctl: $CTL sha256 $(sha256sum "$CTL" | cut -d' ' -f1)"
dirty=''
git -C "$ROOT" diff --quiet HEAD -- || dirty=' (with uncommitted changes)'
echo "commit: $(git -C "$ROOT" rev-parse HEAD)$dirty"
echo "binary: $BIN sha256 $(sha256sum "$BIN" | cut -d' ' -f1)"

# A copy of the app with no sibling sirio-host.
mkdir -p "$RUN_DIR/alone"
[ "$BIN" = "$RUN_DIR/alone/sirio" ] || cp "$BIN" "$RUN_DIR/alone/sirio"  # the default build copied it there already
APP_BIN="$RUN_DIR/alone/sirio"

# ---- the repository: a main worktree and a second one ---------------------
WT="$RUN_DIR/repo"
OTHER="$RUN_DIR/other"
mkdir -p "$WT"
git -C "$WT" init -q -b main
git -C "$WT" config user.email tester@example.invalid
git -C "$WT" config user.name Tester
printf '# app\n\nThe file the sidebar E2E opens.\n' >"$WT/README.md"
git -C "$WT" add -A
git -C "$WT" commit -q -m first
git -C "$WT" worktree add -q -b other "$OTHER"
# The second project of step 11: a repository with 40 worktrees, so the list overflows.
BIG="$RUN_DIR/big"
mkdir -p "$BIG"
git -C "$BIG" init -q -b main
git -C "$BIG" config user.email tester@example.invalid
git -C "$BIG" config user.name Tester
printf '# big\n' >"$BIG/README.md"
git -C "$BIG" add -A
git -C "$BIG" commit -q -m first
for n in $(seq 1 40); do
  git -C "$BIG" worktree add -q -b "feature-$n" "$RUN_DIR/big-wt-$n"
done
# The fourth project, added in step 12 at interface font 18: a second repository of 40 worktrees, made
# the same way here so that git's work is up front.
BIG2="$RUN_DIR/big2"
mkdir -p "$BIG2"
git -C "$BIG2" init -q -b main
git -C "$BIG2" config user.email tester@example.invalid
git -C "$BIG2" config user.name Tester
printf '# big2\n' >"$BIG2/README.md"
git -C "$BIG2" add -A
git -C "$BIG2" commit -q -m first
for n in $(seq 1 40); do
  git -C "$BIG2" worktree add -q -b "feature-$n" "$RUN_DIR/big2-wt-$n"
done

# ---- stubs ---------------------------------------------------------------
STUB_DIR="$RUN_DIR/stub"
NOTIFY_LOG="$RUN_DIR/notify.log"
mkdir -p "$RUN_DIR/bin" "$STUB_DIR"
: >"$NOTIFY_LOG"
# The status-changing terminal's agent: it waits for go-files and runs
# sirioctl notify --status inside its pane, as an agent's hooks do.
cat >"$RUN_DIR/bin/codex" <<'STUB_EOF'
#!/bin/bash
case "${1:-}" in --version|-V|version) echo "codex-cli 9.9.9 (sidebar e2e stub)"; exit 0 ;; esac
dir=${SIDEBAR_STUB_DIR:?SIDEBAR_STUB_DIR must name the stub directory}
pane=${SIRIO_PANE_ID:?codex must run inside a Sirio pane}
printf '%s\n' "$pane" >"$dir/codex.pane.$$" && mv -f "$dir/codex.pane.$$" "$dir/codex.pane"
echo "sidebar stub in $pane"
while :; do
  for gate in "$dir/go.$pane".*; do
    [ -e "$gate" ] || continue
    what=${gate##*.}
    rm -f "$gate"
    case "$what" in
      status-*)
        status=0
        "$SIDEBAR_SIRIOCTL" notify --session "$pane" --status "${what#status-}" || status=$?
        echo "$pane ${what#status-} exit=$status" >>"$dir/stub.log" ;;
    esac
  done
  sleep 0.2
done
STUB_EOF
chmod +x "$RUN_DIR/bin/codex"
for name in xdg-open browser-stub; do
  printf '#!/bin/sh\nprintf "%%s\\n" "%s $*" >>"%s/browser.log"\n' "$name" "$RUN_DIR" >"$RUN_DIR/bin/$name"
  chmod +x "$RUN_DIR/bin/$name"
done
APP_PATH="$ROOT/Scripts/Tests/stubs/notify-send:$RUN_DIR/bin:/usr/bin:/bin"
[ "$(PATH="$APP_PATH" command -v codex || true)" = "$RUN_DIR/bin/codex" ] || fail "codex does not resolve to this run's stub under the app's PATH"
echo "OK: codex resolves to this run's stub"

# ---- calling the app -----------------------------------------------------
export SIRIO_SOCKET="$RUN_DIR/c.sock"
export SIRIO_DB="$RUN_DIR/session.sqlite"
[ "${#SIRIO_SOCKET}" -lt 108 ] || fail "the control socket path is too long for a unix socket: $SIRIO_SOCKET (point TMPDIR at a shorter directory)"
CALL_TIMEOUT=30
ctl() {
  local status=0
  echo "+ sirioctl $*"
  timeout -k 5 "$CALL_TIMEOUT" "$CTL" "$@" || status=$?
  echo "  -> sirioctl exit $status"
  return "$status"
}
reply() { timeout -k 5 "$CALL_TIMEOUT" "$CTL" "$@" --json 2>/dev/null; }
tsv_row() { # case key expected drawn ok
  printf '%s\t%s\t%s\t%s\t%s\n' "$@" >>"$OUT_DIR/measurements.tsv"
  printf '  %-4s  %s: expected %s, drawn %s\n' "$5" "$2" "$3" "$4"
}
printf 'case\tkey\texpected\tdrawn\tok\n' >"$OUT_DIR/measurements.tsv"

# The reads: the control socket's line-delimited JSON, spoken directly.
cat >"$RUN_DIR/sb.py" <<'PY'
import itertools, json, os, socket, sys, time
from types import SimpleNamespace

TSV = os.environ["SB_TSV"]
READS = os.environ["SB_READS"]
LAST = {}


def rpc(method, params=None):
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(30)
    s.connect(os.environ["SIRIO_SOCKET"])
    s.sendall((json.dumps({"id": "sb", "method": method, "params": params or {}}) + "\n").encode())
    buf = b""
    while not buf.endswith(b"\n"):
        chunk = s.recv(1 << 20)
        if not chunk:
            break
        buf += chunk
    s.close()
    response = json.loads(buf)
    if not response.get("ok"):
        raise RuntimeError(response.get("error") or method)
    return response.get("result") or {}


def list_state(L):
    """The layout read's `sidebarList` ({"sticky": the sticky header's project name or null, "scrolled":
    px scrolled, positive down, or null}). It is no rect, so it is decoded on its own and never enters R;
    None when the app does not report it, so that the steps before 12 do not depend on it."""
    value = L.get("sidebarList")
    if value is None:
        return None
    return json.loads(value) if isinstance(value, str) else value


def read():
    """One read of the layout (shellRects, decoded twice; sidebarList apart) and of the attention read's
    sidebar object and projects. A key the app does not report raises: not yet, never a match."""
    L = rpc("surface.layout.read")
    raw = json.loads(L["shellRects"])
    SL = list_state(L)
    A = rpc("surface.attention.read")
    S = json.loads(A["sidebar"])
    P = json.loads(A["projects"])
    # The served `primary` flag of every worktree, by the last component of its path.
    W = {}
    for project in json.loads(rpc("project.list")["projects"]):
        for wt in json.loads(project["worktrees"]):
            W[os.path.basename(wt["path"].rstrip("/"))] = wt["primary"] == "true"
    LAST["state"] = {"rects": raw, "sidebar": S, "projects": P, "primary": W, "sidebarList": SL}
    rects = {k: (SimpleNamespace(x=v[0], y=v[1], w=v[2], h=v[3]) if v is not None else None) for k, v in raw.items()}
    return {"R": rects, "S": S, "P": P, "L": L, "A": A, "PRIM": W, "SL": SL}


def snapshot():
    return json.dumps(LAST["state"], sort_keys=True)


def save_read(case):
    name, n = case, 1
    while os.path.exists(os.path.join(READS, name + ".json")):
        n += 1
        name = f"{case}-{n}"
    with open(os.path.join(READS, name + ".json"), "w") as f:
        json.dump(LAST["state"], f, indent=1, sort_keys=True)


def row(case, key, expected, drawn, ok):
    with open(TSV, "a") as f:
        f.write("\t".join([case, key, expected, drawn, ok]) + "\n")
    print(f"  {ok:4}  {key}: expected {expected}, drawn {drawn}")


def fmt(v):
    return f"{v:g}" if isinstance(v, (int, float)) and not isinstance(v, bool) else str(v)


def evaluate(expr, ns):
    # The expressions are this script's own (never app or user text), over the app's reads.
    return eval(expr, {"__builtins__": {}}, dict(ns, min=min, max=max, round=round, abs=abs, len=len, any=any, all=all))


def settled(case, seconds=40):
    """Reads until two reads 0.4 s apart agree and the title bar is drawn (the window paints)."""
    deadline = time.time() + seconds
    previous = None
    while True:
        try:
            ns = read()
            snap = snapshot()
            if ns["R"].get("titlebar") is not None and snap == previous:
                return ns
            previous = snap if ns["R"].get("titlebar") is not None else None
        except Exception as e:
            LAST["error"] = repr(e)
        if time.time() > deadline:
            row(case, "settled (drawn, stable)", "two equal reads", f"never; error {LAST.get('error')}", "FAIL")
            print(f"  last read: {json.dumps(LAST.get('state'))}", file=sys.stderr)
            sys.exit(1)
        time.sleep(0.4)


command = sys.argv[1]
if command == "measure":
    # measure CASE SPEC...: settle, then one row per SPEC "label|expr|op|expected".
    # op: == (exact), >= and <= (expected is an expression too). Exits 1 at the first FAIL.
    case = sys.argv[2]
    ns = settled(case)
    save_read(case)
    for spec in sys.argv[3:]:
        label, expr, op, expected = spec.split("|")
        drawn = evaluate(expr, ns)
        want = evaluate(expected, ns)
        if op == "==":
            ok, shown = drawn == want, fmt(want)
        elif op == ">=":
            ok, shown = drawn >= want, f">= {fmt(want)}"
        elif op == "<=":
            ok, shown = drawn <= want, f"<= {fmt(want)}"
        else:
            sys.exit(f"unknown op {op}")
        row(case, label, shown, fmt(drawn), "ok" if ok else "FAIL")
        if not ok:
            print(f"  last read: {json.dumps(LAST['state'])}", file=sys.stderr)
            sys.exit(1)
elif command == "wait":
    # wait CASE SECONDS LABEL EXPR: polls until EXPR is true over two reads 0.4 s apart that agree.
    case, seconds, label, expr = sys.argv[2], float(sys.argv[3]), sys.argv[4], sys.argv[5]
    deadline = time.time() + seconds
    previous = None
    value = None
    while time.time() < deadline:
        try:
            ns = read()
            value = evaluate(expr, ns)
            snap = snapshot()
            if value is True and snap == previous:
                save_read(case)
                row(case, label, expr, "true", "ok")
                sys.exit(0)
            previous = snap if value is True else None
        except Exception as e:
            LAST["error"] = repr(e)
            previous = None
        time.sleep(0.4)
    row(case, label, expr, f"{value} within {seconds:g} s; error {LAST.get('error')}", "FAIL")
    print(f"  last read: {json.dumps(LAST.get('state'))}", file=sys.stderr)
    try:
        print(f"  sessions: {rpc('surface.attention.read')['sessions']}", file=sys.stderr)
    except Exception as e:
        print(f"  sessions: unreadable ({e!r})", file=sys.stderr)
    sys.exit(1)
elif command == "get":
    ns = settled("get")
    print(fmt(evaluate(sys.argv[2], ns)))
elif command == "center":
    # center KEY: the window pixel at the centre of the rect, once drawn.
    deadline = time.time() + 20
    while True:
        try:
            r = read()["R"].get(sys.argv[2])
            if r is not None:
                print(f"{round(r.x + r.w / 2)} {round(r.y + r.h / 2)}")
                break
        except Exception as e:
            LAST["error"] = repr(e)
        if time.time() > deadline:
            sys.exit(f"{sys.argv[2]} was not drawn within 20 s ({LAST.get('error')})")
        time.sleep(0.3)
elif command == "starts":
    # starts CARD_H GROUP...: where the last project's row begins in the list's content, summed over the
    # cards the sidebar draws (S['cards'], in tree order) the way Sidebar::sticky_section sums rows: a project
    # row is 31 (SECTION_HEIGHT), a card CARD_H, every row is followed by 2 (ROW_V_GAP), and the last card of
    # an expanded project by 8 (PROJECT_END_SPACE). Prints "<old> <new> <counts>": the start with every card
    # counted at 31 (what the sum did, whatever the font) and at CARD_H (what is drawn), and how many cards
    # each project draws. A GROUP names a project's cards by the last component of their worktree paths,
    # comma separated: "name" is exact and "prefix*" a prefix; the groups are in the projects' order.
    PROJECT_ROW, ROW_V_GAP, PROJECT_END_SPACE, OLD_CARD = 31, 2, 8, 31
    card_h = int(sys.argv[2])
    groups = [group.split(",") for group in sys.argv[3:]]
    names = [c["worktree"].rstrip("/").rsplit("/", 1)[-1] for c in settled("starts")["S"]["cards"]]

    def owner(name):
        hits = [i for i, group in enumerate(groups)
                if any(name.startswith(spec[:-1]) if spec.endswith("*") else name == spec for spec in group)]
        if len(hits) != 1:
            sys.exit(f"the card {name!r} belongs to {len(hits)} of the {len(groups)} projects")
        return hits[0]

    owners = [owner(name) for name in names]
    if owners != sorted(owners):
        order = [(project, len(list(run))) for project, run in itertools.groupby(owners)]
        sys.exit(f"the cards are not listed project by project, in the projects' order: (project, cards) runs {order}")
    counts = [owners.count(i) for i in range(len(groups))]
    before = counts[:-1]
    fixed = len(before) * (PROJECT_ROW + ROW_V_GAP) + sum(1 for n in before if n) * PROJECT_END_SPACE
    print(fixed + sum(before) * (OLD_CARD + ROW_V_GAP), fixed + sum(before) * (card_h + ROW_V_GAP),
          ",".join(str(n) for n in counts))
elif command == "tabs":
    t = rpc("surface.tabs.read")
    print(t["count"], t["active"], t[f"tab.{t['active']}"].split("|", 2)[2])
elif command == "attn-save":
    A = rpc("surface.attention.read")
    json.dump({"sidebar": json.loads(A["sidebar"]), "projects": json.loads(A["projects"]),
               "sessions": json.loads(A["sessions"])}, open(sys.argv[2], "w"), indent=2)
else:
    sys.exit(f"unknown command {command}")
PY
# The scrollbar's thumb in the raw RGB of two crops of one strip (step 11). Always exits 0 and prints
# "<run px> <x> <y> <colour hex> <faded px, same column> <faded px, any column> <ground hex>": the longest vertical
# run of one colour in the visible crop that is not the strip's ground (the faded crop's most common colour),
# where it is, and the longest run of that colour in the faded crop. The caller judges; the visible crop's
# five longest runs go to stderr, for the transcript. Two colours are "near" when every channel is within 5 levels
# (about the 2% fuzz the markdown E2E's picture scans use).
cat >"$RUN_DIR/strip_runs.py" <<'PY'
import sys
from collections import Counter

visible_path, faded_path, width, height = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
TOLERANCE = 5


def columns(path):
    data = open(path, "rb").read()
    if len(data) != width * height * 3:
        print(f"strip_runs: {path} holds {len(data)} bytes, not {width}x{height} RGB ({width * height * 3})", file=sys.stderr)
        return None
    return [[tuple(data[(y * width + x) * 3:(y * width + x) * 3 + 3]) for y in range(height)] for x in range(width)]


def near(a, b):
    return abs(a[0] - b[0]) <= TOLERANCE and abs(a[1] - b[1]) <= TOLERANCE and abs(a[2] - b[2]) <= TOLERANCE


def hexed(colour):
    return "%02x%02x%02x" % colour


def runs_off_ground(column, ground):
    """(length, top, colour) of each stretch of one colour, the first pixel's, that is not the ground."""
    found, y = [], 0
    while y < len(column):
        seed = column[y]
        if near(seed, ground):
            y += 1
            continue
        end = y + 1
        while end < len(column) and near(column[end], seed):
            end += 1
        found.append((end - y, y, seed))
        y = end
    return found


def longest_run_of(column, colour):
    best = run = 0
    for pixel in column:
        run = run + 1 if near(pixel, colour) else 0
        best = max(best, run)
    return best


visible, faded = columns(visible_path), columns(faded_path)
if visible is None or faded is None:
    print("0 0 0 000000 0 0 000000")
    sys.exit(0)
ground = Counter(pixel for column in faded for pixel in column).most_common(1)[0][0]
candidates = sorted(((length, x, top, colour) for x, column in enumerate(visible)
                     for length, top, colour in runs_off_ground(column, ground)), reverse=True)
for length, x, top, colour in candidates[:5]:
    print(f"  visible strip run: {length} px at x {x}, y {top}, #{hexed(colour)}", file=sys.stderr)
if not candidates:
    print(f"0 0 0 000000 0 0 {hexed(ground)}")
else:
    length, x, top, colour = candidates[0]
    print(length, x, top, hexed(colour), longest_run_of(faded[x], colour),
          max(longest_run_of(column, colour) for column in faded), hexed(ground))
PY
export SB_TSV="$OUT_DIR/measurements.tsv" SB_READS="$OUT_DIR/reads"
SB() { python3 -I "$RUN_DIR/sb.py" "$@"; }
# Polls until EXPR holds. EXPR sees R (rects of the shell, an object with x y w h, or None),
# S (the sidebar's state object), P (the projects), PRIM (the served primary flag of each
# worktree, by the last component of its path), L (the layout read) and SL (its `sidebarList`:
# {"sticky": a project name or None, "scrolled": px or None}, or None when not reported).
wait_for() { # case label expr [seconds]
  SB wait "$1" "${4:-30}" "$2" "$3" || fail "$2"
}
measure() { # case spec...
  SB measure "$@" || fail "measurement of $1 failed"
}
get() { SB get "$1" || fail "could not read $1"; }

# ---- launching an isolated Sirio -----------------------------------------
if [ -n "$APPEARANCE" ]; then
  (cd "$ROOT/rust" && cargo run --quiet -p sirio_persistence --example appearance_seed -- --database "$SIRIO_DB" --appearance "$APPEARANCE") \
    || fail "could not seed the appearance"
fi
VULKAN_ENV=()
if [ "$STATE_ONLY" -eq 0 ]; then
  LVP=$(find /usr/share/vulkan/icd.d -name 'lvp_icd*.json' 2>/dev/null | head -n 1 || true)
  [ -n "$LVP" ] || fail "software Vulkan (lvp_icd*.json in /usr/share/vulkan/icd.d) is required for a framed run on Xvfb; install vulkan-swrast or pass --state-only"
  VULKAN_ENV=("VK_DRIVER_FILES=$LVP" "VK_ICD_FILENAMES=$LVP")
fi
mkdir -p "$RUN_DIR/home" "$RUN_DIR/xdg/config" "$RUN_DIR/xdg/data" "$RUN_DIR/xdg/state" "$RUN_DIR/xdg/cache"
mkdir -m 700 "$RUN_DIR/xdg/runtime"
# env -i and this allowlist, so nothing of the user's reaches the app.
APP_ENV=(
  "PATH=$APP_PATH" "HOME=$RUN_DIR/home" "SHELL=/bin/bash" "TERM=xterm-256color" "LANG=C.UTF-8"
  "XDG_CONFIG_HOME=$RUN_DIR/xdg/config" "XDG_DATA_HOME=$RUN_DIR/xdg/data"
  "XDG_STATE_HOME=$RUN_DIR/xdg/state" "XDG_CACHE_HOME=$RUN_DIR/xdg/cache" "XDG_RUNTIME_DIR=$RUN_DIR/xdg/runtime"
  "BROWSER=$RUN_DIR/bin/browser-stub"
  "SIRIO_SOCKET=$SIRIO_SOCKET" "SIRIO_DB=$SIRIO_DB" "SIRIO_CREDENTIALS=$RUN_DIR/credentials.json"
  "SIRIO_HOST_BIN=$RUN_DIR/no-sirio-host" "NOTIFY_LOG=$NOTIFY_LOG"
  "SIDEBAR_STUB_DIR=$STUB_DIR" "SIDEBAR_SIRIOCTL=$CTL"
  "SIRIO_SIDEBAR_E2E_RUN=$RUN_DIR"
)
if [ "$STATE_ONLY" -eq 0 ]; then
  APP_ENV+=("DISPLAY=$DISPLAY_TARGET" "GPUI_X11_SCALE_FACTOR=1" "${VULKAN_ENV[@]}")
fi

find_window() {
  DISPLAY_TARGET="$DISPLAY_TARGET" APP_PID="$APP_PID" python3 - <<'PY'
import os, re, subprocess
display = os.environ["DISPLAY_TARGET"]
want = int(os.environ["APP_PID"])
listing = subprocess.run(["xwininfo", "-display", display, "-root", "-children"], capture_output=True, text=True, timeout=5).stdout
best = None
for line in listing.splitlines():
    match = re.match(r"\s+(0x[0-9a-fA-F]+).*?\s(\d+)x(\d+)\+", line)
    if not match:
        continue
    window, width, height = match.group(1), int(match.group(2)), int(match.group(3))
    prop = subprocess.run(["xprop", "-display", display, "-id", window, "_NET_WM_PID"], capture_output=True, text=True, timeout=5).stdout
    pid = re.search(r"=\s*(\d+)\s*$", prop)
    if pid and int(pid.group(1)) == want and (best is None or width * height > best[0]):
        best = (width * height, window)
if best:
    print(best[1])
PY
}
app_window() {
  local window="" _
  for _ in $(seq 1 50); do
    window=$(find_window)
    [ -n "$window" ] && break
    sleep 0.2
  done
  [ -n "$window" ] || fail "no window with _NET_WM_PID=$APP_PID"
  echo "$window"
}
launch_app() {
  rm -f "$SIRIO_SOCKET"
  (cd "$WT" && exec env -i "${APP_ENV[@]}" "$APP_BIN" >>"$RUN_DIR/app.log" 2>&1) &
  APP_PID=$!
  for _ in $(seq 1 75); do
    [ -S "$SIRIO_SOCKET" ] && break
    sleep 0.2
  done
  [ -S "$SIRIO_SOCKET" ] || fail "sirio never opened its control socket"
  if [ "$STATE_ONLY" -eq 0 ]; then
    local window
    window=$(app_window)
    DISPLAY="$DISPLAY_TARGET" timeout 5 xdotool windowmove "$window" 0 0 windowsize "$window" "$WINDOW_W" "$WINDOW_H" \
      || fail "could not size the window to ${WINDOW_W}x${WINDOW_H}"
    local _
    for _ in $(seq 1 50); do
      DISPLAY="$DISPLAY_TARGET" timeout 5 xwininfo -id "$window" | grep -q 'Map State: IsViewable' && break
      sleep 0.2
    done
    DISPLAY="$DISPLAY_TARGET" timeout 10 xdotool windowfocus --sync "$window" || fail "could not focus the window"
    sleep 1
  fi
}
app_running() {
  local state
  state=$(ps -o stat= -p "$APP_PID" 2>/dev/null | tr -d ' ') || true
  [ -n "$state" ] && [ "${state#Z}" = "$state" ]
}
quit_app() {
  ctl quit >/dev/null || true
  for _ in $(seq 1 75); do
    app_running || break
    sleep 0.2
  done
  if app_running; then
    kill -9 "$APP_PID" 2>/dev/null || true
    fail "sirio did not quit"
  fi
  wait "$APP_PID" 2>/dev/null || true
  APP_PID=""
}

# ---- real X input at the pixels the app reports ---------------------------
window_origin() { # prints "X Y"
  DISPLAY="$DISPLAY_TARGET" timeout 5 xwininfo -id "$(app_window)" | awk '/Absolute upper-left X/ {x=$NF} /Absolute upper-left Y/ {y=$NF} END {print x, y}'
}
screen_xy() { # "x y" (window pixels) -> "X Y" (screen)
  local origin
  origin=$(window_origin)
  echo "$(( ${1% *} + ${origin% *} )) $(( ${1#* } + ${origin#* } ))"
}
# A press and a release 0.3 s apart, as a hand's are: this window paints in software.
click_window() { # "x y" (window pixels)
  local s
  s=$(screen_xy "$1")
  echo "  click: window pixel $1 (screen $s)"
  DISPLAY="$DISPLAY_TARGET" timeout 5 xdotool mousemove "${s% *}" "${s#* }" mousedown 1 sleep 0.3 mouseup 1 \
    || fail "xdotool could not click at $s"
  sleep 1
}
# click_window without its trailing second, for a state that fades: the release is the last thing it does, so the
# caller's next line is a capture taken at once. The window pixel is turned into a screen one before the press.
click_window_now() { # "x y" (window pixels)
  local s
  s=$(screen_xy "$1")
  echo "  click: window pixel $1 (screen $s), no wait after"
  DISPLAY="$DISPLAY_TARGET" timeout 5 xdotool mousemove "${s% *}" "${s#* }" mousedown 1 sleep 0.3 mouseup 1 \
    || fail "xdotool could not click at $s"
}
# The pointer to a window pixel, in two moves (a hover needs a motion after the first).
move_window() { # "x y"
  local s x y
  s=$(screen_xy "$1")
  x=${s% *}
  y=${s#* }
  echo "  pointer: window pixel $1 (screen $s)"
  DISPLAY="$DISPLAY_TARGET" timeout 5 xdotool mousemove "$((x - 2))" "$((y - 2))" sleep 0.15 mousemove "$x" "$y" \
    || fail "xdotool could not move to $s"
}
# A drag from window pixel "x y" by DX pixels along x: a press, two moves, a release (a drag needs motion after the press).
drag_window() { # "x y" dx
  local s x y
  s=$(screen_xy "$1")
  x=${s% *}
  y=${s#* }
  echo "  drag: window pixel $1 by $2 px (screen $s)"
  DISPLAY="$DISPLAY_TARGET" timeout 10 xdotool mousemove "$x" "$y" mousedown 1 sleep 0.3 \
    mousemove "$((x + $2 / 2))" "$y" sleep 0.3 mousemove "$((x + $2))" "$y" sleep 0.3 mouseup 1 \
    || fail "xdotool could not drag from $s by $2 px"
  sleep 1
}
click_rect() { # key [dx dy]: the centre of the rect, moved by dx dy
  local xy
  xy=$(SB center "$1") || fail "the app drew no $1 rect to click"
  click_window "$(( ${xy% *} + ${2:-0} )) $(( ${xy#* } + ${3:-0} ))"
}
move_rect() { # key [dx dy]
  local xy
  xy=$(SB center "$1") || fail "the app drew no $1 rect to point at"
  move_window "$(( ${xy% *} + ${2:-0} )) $(( ${xy#* } + ${3:-0} ))"
}
# Parks the pointer on the centre pane, off every sidebar part, and waits for the hover to clear.
park_pointer() {
  move_rect center
  sleep 0.6
}
press_key() { # key
  echo "  key: $1"
  DISPLAY="$DISPLAY_TARGET" timeout 5 xdotool key --clearmodifiers "$1" || fail "xdotool could not press $1"
  sleep 1
}

# ---- captures --------------------------------------------------------------
capture_now() { # name: no wait, for a state that fades
  local window colours name="$1-$TAG"
  window=$(app_window)
  timeout -k 5 20 import -display "$DISPLAY_TARGET" -window "$window" "$OUT_DIR/frames/$name.png" || fail "the capture of $name failed"
  colours=$(identify -format '%k' "$OUT_DIR/frames/$name.png")
  [ "$colours" -ge 200 ] || fail "$name is blank ($colours colours)"
  echo "FRAME: $name ($colours colours; pid $APP_PID)"
}
capture() { # name
  sleep 2
  capture_now "$1"
}
# The mean absolute difference, in 1e-5 units of the full scale, of one crop ("WxH+X+Y") of two
# frames of this run.
frame_diff() { # a b crop
  "$IM" \( "$OUT_DIR/frames/$1-$TAG.png" -crop "$3" +repage \) \( "$OUT_DIR/frames/$2-$TAG.png" -crop "$3" +repage \) \
    -compose difference -composite -format '%[fx:round(mean*100000)]' info: || fail "could not compare $1 and $2"
}
# A row of measurements.tsv that two frames differ in a crop: the opacity-only parts are
# judged by their frames (and by these numbers), which no unit test can read.
expect_frames_differ() { # case key a b crop
  local diff
  diff=$(frame_diff "$3" "$4" "$5")
  if [ "$diff" -gt 0 ]; then
    tsv_row "$1" "$2" "$3 differs from $4 in $5" "$diff" ok
  else
    tsv_row "$1" "$2" "$3 differs from $4 in $5" "$diff" FAIL
    fail "$2: the frames $3 and $4 are identical in $5"
  fi
}
rect_crop() { # "x y w h" of a rect with its own size, grown by GROW px on each side
  python3 -c 'import sys
x, y, w, h, g = (float(v) for v in sys.argv[1:6])
print("%dx%d+%d+%d" % (round(w) + 2 * g, round(h) + 2 * g, max(0, round(x) - g), max(0, round(y) - g)))' "$1" "${2:-0}"
}
rect_of() { # key: "x y w h" window pixels of a rect
  get "(R['$1'].x, R['$1'].y, R['$1'].w, R['$1'].h)" | tr -d '(),'
}
# A control's own rect as an ImageMagick crop, 2 px in from each side so that no neighbouring
# edge (a row's rule, the card's wash) rounds into it.
control_crop() { # key
  python3 -c 'import sys
x, y, w, h = (float(v) for v in sys.argv[1:5])
print("%dx%d+%d+%d" % (max(1, round(w) - 4), max(1, round(h) - 4), round(x) + 2, round(y) + 2))' $(rect_of "$1")
}
colours_in() { # frame key: how many distinct colours the control's own rect holds in a frame
  "$IM" "$OUT_DIR/frames/$1-$TAG.png" -crop "$(control_crop "$2")" +repage -format '%k' info: \
    || fail "could not count the colours of $2 in $1"
}
# A hover-only control, judged by its own pixels without eyes: drawn under the pointer (more
# than one colour: its glyph over the ground) and gone at rest (one colour). The by-eye frames
# stay beside these rows.
expect_hover_only() { # case key hover_frame rest_frame
  local shown rest
  shown=$(colours_in "$3" "$2")
  rest=$(colours_in "$4" "$2")
  if [ "$shown" -gt 1 ] && [ "$rest" -eq 1 ]; then
    tsv_row "$1" "$2 is drawn under the pointer and uniform at rest" "> 1 in $3, 1 in $4" "$shown in $3, $rest in $4" ok
  else
    tsv_row "$1" "$2 is drawn under the pointer and uniform at rest" "> 1 in $3, 1 in $4" "$shown in $3, $rest in $4" FAIL
    fail "$2 is not hover-only: $shown colours in $3, $rest in $4"
  fi
}

# The pixel checks of the redesign. A crop is "WxH+X+Y" in window pixels.
crop_colour() { # frame crop: "<number of colours> <hex of the first pixel>"
  "$IM" "$OUT_DIR/frames/$1-$TAG.png" -crop "$2" +repage -format '%k %[hex:p{0,0}]' info: \
    || fail "could not read the colour of $2 in $1"
}
# A crop that holds exactly one colour in a frame, and that colour is the one of another crop
# (of the same or of another frame): "no band" is a row that is the ground's own colour.
expect_one_colour_equal() { # case key frameA cropA frameB cropB
  local a b
  a=$(crop_colour "$3" "$4")
  b=$(crop_colour "$5" "$6")
  if [ "${a%% *}" = 1 ] && [ "${b%% *}" = 1 ] && [ "${a#* }" = "${b#* }" ]; then
    tsv_row "$1" "$2" "one colour in $3 $4, equal to $5 $6" "#${a#* } and #${b#* }" ok
  else
    tsv_row "$1" "$2" "one colour in $3 $4, equal to $5 $6" "${a%% *} colours (#${a#* }) and ${b%% *} colours (#${b#* })" FAIL
    fail "$2: $3 $4 is ${a%% *} colours (#${a#* }), $5 $6 is ${b%% *} colours (#${b#* })"
  fi
}
# The fraction of the pixels of a 1-px-wide column (x, y, h) of a frame that differ from the
# column 3 px to its left, over any channel: 1 when every pixel differs, 0 when none does.
column_diff() { # frame x y h
  "$IM" "$OUT_DIR/frames/$1-$TAG.png" -crop "1x$4+$2+$3" +repage \
    \( "$OUT_DIR/frames/$1-$TAG.png" -crop "1x$4+$(( $2 - 3 ))+$3" +repage \) \
    -compose difference -composite -separate -evaluate-sequence max -threshold 0 -format '%[fx:mean]' info: \
    || fail "could not compare the column at $2 of $1 with the one 3 px to its left"
}
expect_column() { # case key frame x y h all|none
  local frac want=0
  [ "$7" = all ] && want=1
  frac=$(column_diff "$3" "$4" "$5" "$6")
  if [ "$frac" = "$want" ]; then
    tsv_row "$1" "$2" "$7 of the pixels differ from the column 3 px to the left, column ${6}px at $4,$5 of $3" "$frac" ok
  else
    tsv_row "$1" "$2" "$7 of the pixels differ from the column 3 px to the left, column ${6}px at $4,$5 of $3" "$frac" FAIL
    fail "$2: the fraction of differing pixels in the column at $4,$5 (${6}px) of $3 is $frac, not $want"
  fi
}
# A control drawn in two frames: more than one colour in its own rect in both (a glyph over
# the ground), as the Primary's star is at rest and under the pointer.
expect_drawn_in_both() { # case key frameA frameB
  local a b
  a=$(colours_in "$3" "$2")
  b=$(colours_in "$4" "$2")
  if [ "$a" -gt 1 ] && [ "$b" -gt 1 ]; then
    tsv_row "$1" "$2 is drawn in both frames" "> 1 in $3, > 1 in $4" "$a in $3, $b in $4" ok
  else
    tsv_row "$1" "$2 is drawn in both frames" "> 1 in $3, > 1 in $4" "$a in $3, $b in $4" FAIL
    fail "$2 is not drawn in both frames: $a colours in $3, $b in $4"
  fi
}
# The scrollbar's thumb in the strip of two frames (step 11): prints what strip_runs.py prints, for the
# crop STRIP ("WxH+X+Y", window pixels) of the frames $1 and $2 of this run.
strip_runs() { # visible_frame faded_frame
  local width=${STRIP%%x*} rest=${STRIP#*x}
  "$IM" "$OUT_DIR/frames/$1-$TAG.png" -crop "$STRIP" +repage -depth 8 "rgb:$RUN_DIR/strip-visible.rgb" \
    || fail "could not crop the strip of $1"
  "$IM" "$OUT_DIR/frames/$2-$TAG.png" -crop "$STRIP" +repage -depth 8 "rgb:$RUN_DIR/strip-faded.rgb" \
    || fail "could not crop the strip of $2"
  python3 -I "$RUN_DIR/strip_runs.py" "$RUN_DIR/strip-visible.rgb" "$RUN_DIR/strip-faded.rgb" "$width" "${rest%%+*}"
}
# The python expression (over S) that holds when the sidebar lists a card with these facts.
card_expr() { # worktree-path name fallback(True|False) missing(True|False)
  echo "any(c['worktree'] == '$1' and c['name'] == '$2' and c['fallback'] is $3 and c['missing'] is $4 for c in S['cards'])"
}
# The first card's star lies inside the card (the seat never leaves it).
STAR_IN_CARD="R['sidebarCardStar'] is not None and R['sidebarCardStar'].x >= R['sidebarCard'].x and R['sidebarCardStar'].x + R['sidebarCardStar'].w <= R['sidebarCard'].x + R['sidebarCard'].w and R['sidebarCardStar'].y >= R['sidebarCard'].y and R['sidebarCardStar'].y + R['sidebarCardStar'].h <= R['sidebarCard'].y + R['sidebarCard'].h"

# ---- the codex stub's go-files ---------------------------------------------
stub_go() { # pane what
  touch "$STUB_DIR/go.$1.$2"
}
wait_file() { # path seconds
  local _
  for _ in $(seq 1 $(( $2 * 5 ))); do
    [ -s "$1" ] && return 0
    sleep 0.2
  done
  return 1
}
stub_log_lines() { if [ -f "$STUB_DIR/stub.log" ]; then wc -l <"$STUB_DIR/stub.log" | tr -d ' '; else echo 0; fi; }
stub_status() { # pane status
  local before _
  before=$(stub_log_lines)
  stub_go "$1" "status-$2"
  for _ in $(seq 1 75); do
    [ "$(stub_log_lines)" -gt "$before" ] && break
    sleep 0.2
  done
  [ "$(stub_log_lines)" -gt "$before" ] || fail "the codex stub in $1 never ran sirioctl notify --status $2"
  [ "$(tail -n 1 "$STUB_DIR/stub.log")" = "$1 $2 exit=0" ] \
    || fail "sirioctl notify --status $2 in $1 did not succeed: $(tail -n 1 "$STUB_DIR/stub.log")"
}

# =============================================================================
launch_app
ctl project add "$WT" >/dev/null
ctl select-workspace --workspace "$WT" >/dev/null

if [ "$STATE_ONLY" -eq 1 ]; then
  step 1 "state only: the control socket answers with the sidebar's read"
  # Nothing paints, so no rect exists: the read must still carry the sidebar object.
  SB wait state-only 30 "the attention read reports the sidebar's state" \
    'S["bell"] is None and S["filterShown"] is False and S["hoverCardRow"] is None and S["listFocused"] in (True, False)' \
    || fail "the sidebar's state is not reported"
  echo "SKIP: steps 2-12 need a window to paint and click"
  quit_app
  echo "SIDEBAR SHELL E2E OK (state only)"
  exit 0
fi

# ---- step 1 ----------------------------------------------------------------
step 1 "the shell's parts are drawn at their heights"
measure 1 \
  "title is drawn|R['sidebarTitle'] is not None|==|True" \
  "bell is drawn|R['sidebarBell'] is not None|==|True" \
  "search is drawn|R['sidebarSearch'] is not None|==|True" \
  "New Chat row is drawn|R['sidebarNewChat'] is not None|==|True" \
  "section header is drawn|R['sidebarSectionHeader'] is not None|==|True" \
  "section header height|R['sidebarSectionHeader'].h|==|28" \
  "New Chat row height|R['sidebarNewChat'].h|==|31" \
  "project row height|R['sidebarSection'].h|==|31" \
  "card height|R['sidebarCard'].h|==|31" \
  "closed parts read null: hover card|R['sidebarHoverCard'] is None|==|True" \
  "closed parts read null: filter|R['sidebarFilter'] is None|==|True" \
  "closed parts read null: bell menu|R['sidebarBellMenu'] is None|==|True" \
  "the bell is quiet|S['bell'] is None|==|True" \
  "the project is open|P[0]['expanded']|==|True"
park_pointer
capture shell

# ---- step 2 ----------------------------------------------------------------
step 2 "the project row draws no band, its folder is under the New Chat icon, the guide line runs down the cards"
measure 2 \
  "folder is drawn|R['sidebarSectionFolder'] is not None|==|True" \
  "guide is drawn|R['sidebarGuide'] is not None|==|True" \
  "guide is 1 px wide|R['sidebarGuide'].w|==|1" \
  "guide is as tall as its card and the 2 px seam above it|R['sidebarGuide'].h|==|R['sidebarCard'].h + 2" \
  "folder centre is the New Chat icon's centre (its row pads 6, its icon is 14)|abs(R['sidebarSectionFolder'].x + R['sidebarSectionFolder'].w / 2 - (R['sidebarNewChat'].x + 6 + 7))|<=|0.5" \
  "guide starts at the project row's bottom|R['sidebarGuide'].y|==|R['sidebarSection'].y + R['sidebarSection'].h" \
  "guide is centred under the folder|abs(R['sidebarGuide'].x + 0.5 - (R['sidebarSectionFolder'].x + R['sidebarSectionFolder'].w / 2))|<=|1"
# No band: the project row, from 140 px in to 50 px before its right end and its full height (its
# top and bottom pixel rows included), is one colour, and it is the colour of the section header
# between its title and its + (the sidebar's own ground).
BAND_CROP=$(python3 -c 'import sys
x, y, w, h = (float(v) for v in sys.argv[1:5])
print("%dx%d+%d+%d" % (round(w) - 190, round(h), round(x) + 140, round(y)))' $(rect_of sidebarSection))
GROUND_CROP=$(python3 -c 'import sys
x, y, w, h = (float(v) for v in sys.argv[1:5])
print("%dx%d+%d+%d" % (round(w) - 180, round(h) - 8, round(x) + 90, round(y) + 4))' $(rect_of sidebarSectionHeader))
expect_one_colour_equal 2 "the project row is the sidebar's ground, with no band or hairline (its full height)" shell "$BAND_CROP" shell "$GROUND_CROP"
# The guide's pixels, on the frame where the first card is selected (its wash is drawn under the
# line): from the line's top to the second card's bottom every pixel differs from the column 3 px
# to its left; the 4 rows under that bottom do not (the line stops at the last card).
GUIDE_X=$(get "round(R['sidebarGuide'].x)")
GUIDE_Y=$(get "round(R['sidebarGuide'].y)")
GUIDE_BOTTOM=$(get "round(R['sidebarCard'].y + 2 * R['sidebarCard'].h + 2)")
expect_column 2 "the guide is drawn from the project row to the last card's bottom" shell "$GUIDE_X" "$GUIDE_Y" "$((GUIDE_BOTTOM - GUIDE_Y))" all
expect_column 2 "the guide stops at the last card's bottom" shell "$GUIDE_X" "$GUIDE_BOTTOM" 4 none

# ---- step 3 ----------------------------------------------------------------
step 3 "the project row folds and unfolds; the row and the header change under the pointer"
move_rect sidebarSection
sleep 0.5
capture project-row-hover
park_pointer
capture project-row-idle
move_rect sidebarSectionHeader
sleep 0.5
capture section-header-hover
park_pointer
capture section-header-idle
# The row's right end is where its + and its three dots show, and the header's right end holds
# add project (always) and expand all / collapse all (under the pointer). A pixel difference
# cannot tell those buttons from the hover wash the row gets, so the two rows below only say that
# the crop changes under the pointer; each button is judged by its own rect further down
# (expect_hover_only), and by eye in frames/ project-row-hover-* and section-header-hover-*.
ROW=$(rect_of sidebarSection)
HEAD=$(rect_of sidebarSectionHeader)
expect_frames_differ 3 "the project row changes under the pointer (its + and dots: see expect_hover_only below)" project-row-hover project-row-idle \
  "$(python3 -c 'import sys; x, y, w, h = (float(v) for v in sys.argv[1:5]); print("%dx%d+%d+%d" % (64, round(h), round(x + w - 64), round(y)))' $ROW)"
expect_frames_differ 3 "the section header changes under the pointer (its expand all / collapse all: see expect_hover_only below)" section-header-hover section-header-idle \
  "$(python3 -c 'import sys; x, y, w, h = (float(v) for v in sys.argv[1:5]); print("%dx%d+%d+%d" % (90, round(h), round(x + w - 90), round(y)))' $HEAD)"
expect_hover_only 3 sidebarSectionAdd project-row-hover project-row-idle
expect_hover_only 3 sidebarSectionMenu project-row-hover project-row-idle
expect_hover_only 3 sidebarHeaderExpandAll section-header-hover section-header-idle
expect_hover_only 3 sidebarHeaderCollapseAll section-header-hover section-header-idle
click_rect sidebarSection
wait_for 3 "the click folded the project: its cards and its guide leave" "P[0]['expanded'] is False and R['sidebarCard'] is None and R['sidebarGuide'] is None"
park_pointer
capture project-folded
click_rect sidebarSection
wait_for 3 "the second click unfolded it" "P[0]['expanded'] is True and R['sidebarCard'] is not None"
park_pointer
capture project-unfolded

# ---- step 4 ----------------------------------------------------------------
step 4 "the title menu switches to Sessions and back"
# The menu hangs 6 px under the title, inside a 4 px padding; a row is TITLE_ROW_H tall.
TITLE_ROW_H=${TITLE_ROW_H:-30}
TITLE=$(rect_of sidebarTitle)
TITLE_BOTTOM=$(python3 -c 'import sys; x, y, w, h = (float(v) for v in sys.argv[1:5]); print(round(y + h))' $TITLE)
click_rect sidebarTitle
sleep 0.6
capture title-menu
echo "  title menu row offsets: Projects at +$((6 + 4 + TITLE_ROW_H / 2)), Sessions at +$((6 + 4 + TITLE_ROW_H + TITLE_ROW_H / 2)) under the title"
TITLE_X=$(python3 -c 'import sys; x, y, w, h = (float(v) for v in sys.argv[1:5]); print(round(x + 60))' $TITLE)
click_window "$TITLE_X $((TITLE_BOTTOM + 6 + 4 + TITLE_ROW_H + TITLE_ROW_H / 2))"
wait_for 4 "the Sessions view does not draw the Projects rows" "R['sidebarSection'] is None and R['sidebarCard'] is None and R['sidebarSectionHeader'] is not None"
park_pointer
capture sessions-view
click_rect sidebarTitle
sleep 0.6
capture title-menu-sessions
# The check in a row's leading slot names the current view. The slot is Ely's: 14 px square, 13 px in from the
# menu's left edge (1 border, 4 padding, 8 row padding), which is the header's, 12 px left of the title; a row is
# 28 px high under the border and the padding, and the menu hangs 6 px under the 40 px header, 34 px under the
# title's top. VIEW_SLOT_CROP is the 10 px core of the slot of row ROW (0 Projects, 1 Sessions), ROWS rows tall.
view_slot_crop() { # row [rows]
  python3 -c 'import sys
x, y, w, h, row, rows = (float(v) for v in sys.argv[1:7])
print("10x%d+%d+%d" % (10 + 28 * (rows - 1), round(x) + 3, round(y) + 54 + 28 * row))' $TITLE "$1" "${2:-1}"
}
expect_view_checked() { # case frame row: the slot of that row holds the check (more than one colour), the other row's none
  local on off
  on=$(crop_colour "$2" "$(view_slot_crop "$3")")
  off=$(crop_colour "$2" "$(view_slot_crop "$((1 - $3))")")
  if [ "${on%% *}" -gt 1 ] && [ "${off%% *}" -eq 1 ]; then
    tsv_row "$1" "the title menu checks row $3 in $2" "> 1 colour in its slot, 1 in the other row's" "${on%% *} and ${off%% *}" ok
  else
    tsv_row "$1" "the title menu checks row $3 in $2" "> 1 colour in its slot, 1 in the other row's" "${on%% *} and ${off%% *}" FAIL
    fail "the title menu in $2 does not check row $3 alone: its slot holds ${on%% *} colours, the other row's ${off%% *}"
  fi
}
expect_frames_differ 4 "the title menu's leading slots follow the view" title-menu title-menu-sessions "$(view_slot_crop 0 2)"
expect_view_checked 4 title-menu 0
expect_view_checked 4 title-menu-sessions 1
click_window "$TITLE_X $((TITLE_BOTTOM + 6 + 4 + TITLE_ROW_H / 2))"
wait_for 4 "choosing Projects draws the project row and the card again" "R['sidebarSection'] is not None and R['sidebarCard'] is not None"
park_pointer

# ---- step 5 ----------------------------------------------------------------
step 5 "the hover card opens beside the sidebar; a Primary shows a filled star, a plain card its star and cross"
move_rect sidebarCard 0 0
sleep 0.8
wait_for 5 "the hover card is open and the state names its row, both agreeing" \
  "S['hoverCardRow'] is not None and R['sidebarHoverCard'] is not None"
measure 5 \
  "hover card is beside the sidebar: 4 px past its visible right edge|R['sidebarHoverCard'].x|>=|R['left'].x + R['left'].w + 4" \
  "the star's rect lies inside the card (that it is drawn is judged by eye in frames/)|$STAR_IN_CARD|==|True" \
  "the hover card stays inside the window|R['sidebarHoverCard'].y + R['sidebarHoverCard'].h|<=|$WINDOW_H"
# The first card is the repository's main worktree, which Sirio makes the Primary: its star is
# the filled one and it has no cross. The card under it ("other") is a plain worktree.
capture card-hover-primary-star
STAR=$(rect_of sidebarCardStar)
CARD=$(rect_of sidebarCard)
# A crop of 24x24 px about the star's centre.
STAR_CROP=$(python3 -c 'import sys
x, y, w, h = (float(v) for v in sys.argv[1:5])
print("%dx%d+%d+%d" % (24, 24, round(x + w / 2) - 12, round(y + h / 2) - 12))' $STAR)
# Under the pointer, the card under it shows its star (outline) and its cross where the bloom was.
move_window "$(python3 -c 'import sys; print(round(float(sys.argv[1]) + 40), round(float(sys.argv[2]) + float(sys.argv[4]) + 26))' $CARD)"
sleep 0.8
capture card-hover-star-cross
# The card's star (the main worktree's, the Primary's filled one) is drawn at rest too, in its seat
# (project-row-idle: no pointer); the cross of the card under it is drawn under the pointer and
# uniform at rest.
expect_drawn_in_both 5 sidebarCardStar card-hover-primary-star project-row-idle
expect_hover_only 5 sidebarCardRemove card-hover-star-cross project-row-idle
# A click on the Primary's star unsets it (the same action as the menu's Unset Primary): the served
# flag goes true then false, and the same card under the same pointer shows the outline star.
wait_for 5 "the main worktree is the Primary" "PRIM['repo'] is True and PRIM['other'] is False"
park_pointer
move_rect sidebarCardStar
click_rect sidebarCardStar
wait_for 5 "the click on the Primary's star unset it" "PRIM['repo'] is False and PRIM['other'] is False"
park_pointer
move_rect sidebarCard 0 0
sleep 0.8
capture card-hover-unset-primary-star
expect_frames_differ 5 "the Primary's filled star is not the outline star of the same card once unset" \
  card-hover-primary-star card-hover-unset-primary-star "$STAR_CROP"
# The run leaves the Primary as it found it.
click_rect sidebarCardStar
wait_for 5 "a second click on the star made it the Primary again" "PRIM['repo'] is True and PRIM['other'] is False"
park_pointer
wait_for 5 "the hover card closes when the pointer leaves" "S['hoverCardRow'] is None and R['sidebarHoverCard'] is None"

# ---- step 6 ----------------------------------------------------------------
step 6 "a session left unread lights the bell; the bell's menu selects it"
rm -f "$STUB_DIR/codex.pane"
pane=$(reply surface terminal open --agent codex | python3 -c 'import json, sys; print(json.load(sys.stdin)[0]["pane"])') \
  || fail "the codex terminal did not open"
wait_file "$STUB_DIR/codex.pane" 30 || fail "the codex stub never started in $pane"
echo "OK: the codex stub runs in $pane (its tab is titled Codex)"
ctl select-workspace --workspace "$OTHER" >/dev/null
wait_for 6 "the other worktree is shown: the stub's tab is off screen" "S['bell'] is None"
stub_status "$pane" running
stub_status "$pane" done
wait_for 6 "the bell reads unread" "S['bell'] == 'unread'" 30
SB attn-save "$OUT_DIR/attention-unread.json" || fail "could not save the attention read"
park_pointer
capture bell-unread
click_rect sidebarBell
wait_for 6 "the bell's menu is open" "R['sidebarBellMenu'] is not None"
capture bell-menu
BELL=$(rect_of sidebarBellMenu)
click_window "$(python3 -c 'import sys; print(round(float(sys.argv[1]) + float(sys.argv[3]) / 2), round(float(sys.argv[2]) + 24))' $BELL)"
wait_for 6 "the bell's menu closed and the bell is quiet" "R['sidebarBellMenu'] is None and S['bell'] is None"
tabs_now=""
for _ in $(seq 1 25); do
  tabs_now=$(SB tabs)
  [ "${tabs_now#* * }" = "Codex" ] && break
  sleep 0.4
done
[ "${tabs_now#* * }" = "Codex" ] || fail "choosing the entry did not select the session's tab: the active tab reads '$tabs_now', not the Codex tab; $(reply surface tabs read | tr '\n' ' ')"
echo "OK: the session's tab is the active tab ($tabs_now)"
park_pointer
capture bell-chosen
# The bell's card is 280 px wide and hangs from the bell's right edge, 6 px under its bottom. In the 300 px
# sidebar that edge is at 267, so the 8 px margin the window keeps would pin the card at x = 8 whatever Sirio
# asks for. Widen the sidebar by its grab strip (6 px inside its right edge) for these reads, then bring it back,
# so that the frames of the steps after carry the width they always had. The probe is the card inside its 1 px border.
EDGE="$(( $(get "R['left'].x + R['left'].w") - 3 )) $(get "R['left'].y + R['left'].h / 2")"
drag_window "$EDGE" 120
wait_for 6 "the sidebar is 420 px wide" "R['left'].w >= 419"
click_rect sidebarBell
wait_for 6 "the bell's menu is open in the wide sidebar" "R['sidebarBellMenu'] is not None"
capture bell-menu-wide
measure 6 \
  "the bell's card hangs 6 px under the bell|abs(R['sidebarBellMenu'].y - 1 - (R['sidebarBell'].y + R['sidebarBell'].h) - 6)|<=|0.5" \
  "the bell's card ends at the bell's right edge (the window's margin is not in play)|abs(R['sidebarBellMenu'].x + R['sidebarBellMenu'].w + 1 - (R['sidebarBell'].x + R['sidebarBell'].w))|<=|0.5"
press_key Escape
wait_for 6 "Esc closed the bell's menu" "R['sidebarBellMenu'] is None"
EDGE="$(( $(get "R['left'].x + R['left'].w") - 3 )) $(get "R['left'].y + R['left'].h / 2")"
drag_window "$EDGE" -120
wait_for 6 "the sidebar is 300 px wide again" "abs(R['left'].w - 300) <= 0.5"
park_pointer

# ---- step 7 ----------------------------------------------------------------
step 7 "Search shows the filter field; Esc hides it"
click_rect sidebarSearch
wait_for 7 "the filter is shown and drawn" "S['filterShown'] is True and R['sidebarFilter'] is not None"
capture filter-shown
press_key Escape
wait_for 7 "Esc hid the filter" "S['filterShown'] is False and R['sidebarFilter'] is None"
capture filter-hidden

# ---- step 8 ----------------------------------------------------------------
step 8 "a click on a card focuses the list; a click on the centre pane takes the focus away"
CENTER_CLICK=$(python3 -c 'import sys; print(round(float(sys.argv[1]) + float(sys.argv[3]) / 2), round(float(sys.argv[2]) + float(sys.argv[4]) / 2))' $(rect_of center))
# The precondition: the centre pane holds the focus, so the card click below is what moves it.
click_window "$CENTER_CLICK"
wait_for 8 "the centre pane holds the focus before the card is clicked" "S['listFocused'] is False"
move_rect sidebarSection
capture list-focus-off
click_rect sidebarCard 0 0
wait_for 8 "the card click gave the list the keyboard focus" "S['listFocused'] is True"
move_rect sidebarSection
capture list-focus-on
# The list's left edge in the empty lower part of the list (one project, two cards, a 1000 px
# window): a focus ring would draw its left border here, the cards and their selection do not.
EDGE=$(python3 -c 'import sys; x, y, w, h = (float(v) for v in sys.argv[1:5]); print("%dx%d+%d+%d" % (24, round(h * 0.3), round(x), round(y + h * 0.55)))' $(rect_of left))
edge_diff=$(frame_diff list-focus-off list-focus-on "$EDGE")
if [ "$edge_diff" -eq 0 ]; then
  tsv_row 8 "the list's left edge is the same focused and unfocused (no focus ring) in $EDGE" "0" "$edge_diff" ok
else
  tsv_row 8 "the list's left edge is the same focused and unfocused (no focus ring) in $EDGE" "0" "$edge_diff" FAIL
  fail "focusing the list changed its left edge by $edge_diff in $EDGE: a focus ring is drawn"
fi
click_window "$CENTER_CLICK"
wait_for 8 "a click on the centre pane took the focus away again" "S['listFocused'] is False"

# ---- step 9 ----------------------------------------------------------------
step 9 "a plain folder project's card is named after its folder; moved away and relaunched it reads missing"
PLAIN="$RUN_DIR/plain-folder"
mkdir -p "$PLAIN"
PLAIN_REAL=$(realpath "$PLAIN")
ctl project add "$PLAIN" >/dev/null
wait_for 9 "the plain folder's card is named after its folder (fallback, not missing)" \
  "$(card_expr "$PLAIN_REAL" plain-folder True False)" 30
# Selecting it flushes its layout, as on a real machine, so the relaunch restores what was saved.
ctl select-workspace --workspace "$PLAIN" >/dev/null
park_pointer
capture plain-folder
quit_app
mv "$PLAIN_REAL" "$RUN_DIR/plain-folder-away"
launch_app
wait_for 9 "after the relaunch the moved folder's card still reads its folder name, and missing" \
  "$(card_expr "$PLAIN_REAL" plain-folder True True)" 90
park_pointer
capture plain-folder-missing

# ---- step 10 ---------------------------------------------------------------
step 10 "a worktree with many tabs keeps its star inside the one-line card"
WT_REAL=$(realpath "$WT")
ctl select-workspace --workspace "$WT" >/dev/null
wait_for 10 "the repository's card is listed" "any(c['worktree'] == '$WT_REAL' for c in S['cards'])" 30
for _ in $(seq 1 8); do
  ctl surface terminal open --cmd "sleep 600" >/dev/null || fail "a terminal tab did not open"
done
wait_for 10 "the repository's card lists 9 pills or more" "any(c['worktree'] == '$WT_REAL' and c['pills'] >= 9 for c in S['cards'])" 30
move_rect sidebarCard 0 0
sleep 0.8
wait_for 10 "the hover card is open" "S['hoverCardRow'] is not None and R['sidebarHoverCard'] is not None"
measure 10 \
  "the card is 31 px high with the pills on its line|R['sidebarCard'].h|==|31" \
  "the star's rect lies inside the card (its seat is not pushed out by the pills)|$STAR_IN_CARD|==|True"
capture many-tabs-hover
park_pointer

# ---- step 11 ----------------------------------------------------------------
step 11 "the list's scrollbar is up after the list moves and faded once it idles"
ctl project add "$BIG" >/dev/null
wait_for 11 "the third project is listed (after the repo and the plain folder)" "len(P) == 3" 30
# 44 cards of 31 px do not fit in a 1000 px window. The scrollbar is judged on idle frames only,
# with the pointer off the list (no hover wash in the crops): one taken right after the wheel
# stopped, one 2.2 s later (the bar holds 900 ms, then fades over 300 ms). The list body must be
# the same in both (it had stopped moving), and it must differ from a frame taken before the wheel
# (the list overflowed and moved). The bar itself is judged by direction, not by a difference
# (which a bar drawn only in the faded frame, or a status bloom turning in the strip, would also
# make): in the visible frame the strip holds a vertical run of at least 30 px of one colour that
# is not the strip's ground (the faded frame's most common colour): the thumb, where a bloom is
# short; and in the faded frame the same column holds no run of 30 px of that colour. The run is
# found in the visible frame and then asked of the faded one, never the other way round.
LEFT=$(rect_of left)
BODY=$(python3 -c 'import sys; x, y, w, h = (float(v) for v in sys.argv[1:5]); print("%dx%d+%d+%d" % (200, round(h) - 160, round(x + 20), round(y + 120)))' $LEFT)
STRIP=$(python3 -c 'import sys; x, y, w, h = (float(v) for v in sys.argv[1:5]); print("%dx%d+%d+%d" % (14, round(h) - 160, round(x + w - 16), round(y + 120)))' $LEFT)
CENTER_XY=$(python3 -c 'import sys; print(round(float(sys.argv[1]) + float(sys.argv[3]) / 2), round(float(sys.argv[2]) + float(sys.argv[4]) / 2))' $(rect_of center))
park_pointer
capture scroll-rest
bar_seen=0
# The wheel turns over the list itself, 100 px in and 4 px above the panel's bottom. It used to
# turn over the first card, which the first turn scrolls out of the window: a retry then sent its
# turns off-screen and nothing moved. Over the middle of the list, the card under the pointer kept
# its hover wash in the first frame under load (the pointer had left, the repaint had not come):
# 4 px from the bottom, whatever card is under the pointer lies below the BODY and STRIP crops,
# which end 36 px above it (a card is 31 at the default interface font). A retry turns down
# again: a turn up would bring the list back toward the frame taken before the wheel, and the
# list still has room below after two turns.
LIST_XY=$(python3 -c 'import sys; x, y, w, h = (float(v) for v in sys.argv[1:5]); print(round(x + 100), round(y + h - 4))' $LEFT)
for attempt in 1 2 3; do
  move_window "$LIST_XY"
  for _ in 1 2 3; do
    DISPLAY="$DISPLAY_TARGET" timeout 5 xdotool click 5 || fail "xdotool could not turn the wheel"
  done
  # A burst of bare captures right after the wheel, with no work between them: under load the
  # first can still be mid-move, and judging (or counting colours) between captures pushed the
  # settled frame past the bar's hold. The visible frame is the first one the next one matches
  # in the list body: the list had stopped, inside the bar's 900 ms hold (scroll::BAR_IDLE,
  # counted from the last frame that moved). Three notches a turn: less for a loaded debug build
  # to catch up on, and three turns never reach the list's end.
  window=$(app_window)
  for i in 1 2 3 4; do
    timeout -k 5 20 import -display "$DISPLAY_TARGET" -window "$window" "$OUT_DIR/frames/scrollbar-burst-$i-$TAG.png" \
      || fail "the capture of the scrollbar burst failed"
  done
  move_window "$CENTER_XY"
  visible=4
  for i in 1 2 3; do
    # Assigned first: a failed comparison then stops the run instead of reading as "differs".
    burst_diff=$(frame_diff "scrollbar-burst-$i" "scrollbar-burst-$((i + 1))" "$BODY")
    if [ "$burst_diff" -eq 0 ]; then
      visible=$i
      break
    fi
  done
  echo "  attempt $attempt: burst frame $visible is the first the next one matches"
  cp "$OUT_DIR/frames/scrollbar-burst-$visible-$TAG.png" "$OUT_DIR/frames/scrollbar-visible-$TAG.png"
  sleep 2.2
  capture_now scrollbar-faded
  body_diff=$(frame_diff scrollbar-visible scrollbar-faded "$BODY")
  strip_diff=$(frame_diff scrollbar-visible scrollbar-faded "$STRIP")
  # Assigned first, then split: a failed scan stops the run instead of reading as "no bar".
  runs=$(strip_runs scrollbar-visible scrollbar-faded)
  read -r run_len run_x run_y run_colour faded_len faded_any ground <<<"$runs"
  echo "  attempt $attempt: list body differs by $body_diff, bar strip by $strip_diff"
  echo "  attempt $attempt: the visible strip's longest run off the ground (#$ground) is $run_len px of #$run_colour at x $run_x, y $run_y; the faded strip holds $faded_len px of it in that column ($faded_any in any column)"
  if [ "$body_diff" -eq 0 ] && [ "$run_len" -ge 30 ] && [ "$faded_len" -lt 30 ]; then
    bar_seen=1
    break
  fi
done
if [ "$bar_seen" -eq 1 ]; then
  tsv_row 11 "the list body is the same in the visible and the faded frame (it had stopped)" "0" "$body_diff" ok
  tsv_row 11 "the visible frame's strip holds a vertical run of one colour off the strip's ground, the bar's thumb (ground #$ground)" ">= 30 px" "$run_len px of #$run_colour at x $run_x, y $run_y of the strip" ok
  tsv_row 11 "the faded frame's strip holds no run of that colour in that column: the bar is drawn, then gone (never the reverse)" "< 30 px of #$run_colour" "$faded_len px at x $run_x ($faded_any in any column)" ok
else
  tsv_row 11 "the visible strip holds a run of >= 30 px of one colour that the faded strip's same column lacks, the body the same" "body 0, visible run >= 30, faded run < 30" "body $body_diff, visible run $run_len px of #$run_colour, faded $faded_len px" FAIL
  fail "no attempt showed a scrollbar on an idle list: body $body_diff, the visible strip's longest run $run_len px of #$run_colour at x $run_x (ground #$ground), the faded strip $faded_len px of it in that column"
fi
expect_frames_differ 11 "the wheel moved the list (it overflows)" scroll-rest scrollbar-faded "$BODY"
# Two more judgements on the same bar, each from captures and the layout read, in their own rows.
#
# A: the bar does not flash when its list comes back. Ely's Scrollbar::auto kept its idle state per element
# and frame, so the bar was drawn for about 1.2 s each time its list reappeared (the sidebar's view switched
# Projects -> Sessions -> Projects); Sirio's own fade (scroll::bar) draws it only when the list moves, and a
# view switch moves nothing. The view is switched through the title menu as step 4 does, and the click on the
# Projects row is followed at once by a burst of bare captures (click_window_now: the trailing second of
# click_window would be most of a 1.2 s flash; no wait or judging between the captures, and the window is looked
# up before the click). The burst ends at the first capture that finishes 3.5 s or more after the click, once it
# holds 6, or at 30 captures, whichever comes first: the list can take a second to come back on a loaded machine,
# and the flash is to be seen after it does.
# Every frame of the burst is judged, not only the ones that show the Projects list: the thumb's column (run_x of
# the visible frame) must hold no 30 px run of the thumb's colour, as strip_runs of the visible frame and the burst
# frame reports it (its faded_len). A frame of the Sessions view or of the open menu holds no such run in that
# column on this branch's build (the Sessions list does not overflow, the menu hangs at the sidebar's top left), so
# judging it costs nothing, and a flash that fell on a half-drawn or washed Projects frame, whose body differs from
# the faded frame's, is not skipped. strip_runs takes the run, its column and its colour from the visible frame and
# only the ground from the burst frame, so the same reading in every burst frame is a sanity check of the scan (the
# strip's ground unchanged, the crop read), and the run fails without it.
# What the burst proves is bounded, and the check fails as inconclusive, never passes, when it cannot prove it:
#  - at least one frame shows the Projects list again, its body the faded frame's (the offset the wheel left it at);
#  - from the click up to and including the first such frame, no two consecutive grabs can lie 850 ms or more apart.
#    Only the end of an import is stamped and its grab can sit anywhere in it, so the most two grabs can be apart is
#    the span from the end of the capture before the earlier one to the end of the later one (from the click, for
#    the first capture): flash_at[i] - flash_at[i - 2]. Ely's bar holds in full colour for 900 ms from the first frame
#    that draws the list again (what the run scan needs: a bar mid-fade is no run), so under 850 ms, 50 ms short of
#    it for the stamps' own slack, a list that came back after one grab was grabbed again while a flash would still
#    be full, and it cannot have passed unseen. The longest of these spans goes to the row.
# A flash seen is a failure whatever else the burst did.
list_scrolled() { get "round(SL['scrolled']) if SL is not None and SL['scrolled'] is not None else -1"; }
scrolled_before=$(list_scrolled)
click_rect sidebarTitle
sleep 0.6
click_window "$TITLE_X $((TITLE_BOTTOM + 6 + 4 + TITLE_ROW_H + TITLE_ROW_H / 2))"
wait_for 11 "the Sessions view does not draw the Projects rows" "R['sidebarSection'] is None and R['sidebarCard'] is None and R['sidebarSectionHeader'] is not None"
park_pointer
click_rect sidebarTitle
sleep 0.6
window=$(app_window)
click_window_now "$TITLE_X $((TITLE_BOTTOM + 6 + 4 + TITLE_ROW_H / 2))"
flash_t0=$(date +%s%N)
flash_n=0
flash_at=(0)
while :; do
  flash_n=$((flash_n + 1))
  timeout -k 5 20 import -display "$DISPLAY_TARGET" -window "$window" "$OUT_DIR/frames/scrollbar-flash-$flash_n-$TAG.png" \
    || fail "the capture of the burst after the view switch failed"
  flash_at[flash_n]=$(( ($(date +%s%N) - flash_t0) / 1000000 ))
  [ "$flash_n" -ge 30 ] && break
  if [ "$flash_n" -ge 6 ] && [ "${flash_at[$flash_n]}" -ge 3500 ]; then break; fi
done
wait_for 11 "the Projects list is drawn again, at the offset the wheel left it at ($scrolled_before px; -1: not reported)" \
  "R['sidebarCard'] is not None and (SL is None or SL['scrolled'] is None or round(SL['scrolled']) == $scrolled_before)"
flash_shown=0
flash_first_i=""
flash_first=""
flash_last=""
flash_worst=0
flash_hits=0
flash_hit_first=""
flash_hit_last=""
for i in $(seq 1 "$flash_n"); do
  # Assigned first: a failed comparison then stops the run instead of reading as "differs".
  flash_body=$(frame_diff scrollbar-faded "scrollbar-flash-$i" "$BODY")
  runs=$(strip_runs scrollbar-visible "scrollbar-flash-$i" 2>/dev/null)
  read -r f_run_len f_run_x f_run_y f_run_colour f_faded_len f_faded_any f_ground <<<"$runs"
  { [ "$f_run_x" = "$run_x" ] && [ "$f_run_colour" = "$run_colour" ]; } \
    || fail "the scan of burst frame $i read the visible frame's thumb as x $f_run_x of #$f_run_colour, not x $run_x of #$run_colour: the strip's ground changed or the crop failed"
  if [ "$flash_body" -eq 0 ]; then
    flash_kind="the Projects list"
    flash_shown=$((flash_shown + 1))
    [ -n "$flash_first" ] || { flash_first_i=$i; flash_first=${flash_at[$i]}; }
    flash_last=${flash_at[$i]}
  else
    flash_kind="not the Projects list as the wheel left it (the body differs by $flash_body)"
  fi
  echo "  burst frame $i (+${flash_at[$i]} ms): $flash_kind; the thumb's column holds $f_faded_len px of #$run_colour ($f_faded_any in any column)"
  [ "$f_faded_len" -le "$flash_worst" ] || flash_worst=$f_faded_len
  if [ "$f_faded_len" -ge 30 ]; then
    flash_hits=$((flash_hits + 1))
    [ -n "$flash_hit_first" ] || flash_hit_first=${flash_at[$i]}
    flash_hit_last=${flash_at[$i]}
  fi
done
if [ "$flash_worst" -ge 30 ]; then
  tsv_row 11 "no burst frame holds a run of the thumb's colour in the thumb's column: the bar does not flash when its list comes back" "< 30 px of #$run_colour in every frame" "$flash_hits of $flash_n frames hold the bar (at most $flash_worst px at x $run_x; $flash_shown of the frames show the Projects list), from +$flash_hit_first ms to +$flash_hit_last ms after the click" FAIL
  fail "the bar flashed when the Projects list came back: $flash_hits of $flash_n burst frames hold up to $flash_worst px of #$run_colour in the thumb's column (x $run_x), from +$flash_hit_first ms to +$flash_hit_last ms after the click"
fi
if [ "$flash_shown" -eq 0 ]; then
  tsv_row 11 "the burst after the view switch shows the Projects list in at least one frame (else inconclusive)" ">= 1 frame" "0 of $flash_n frames" FAIL
  fail "no frame of the $flash_n captured after the click on the Projects row shows the Projects list: the check is inconclusive"
fi
tsv_row 11 "the burst after the view switch shows the Projects list in at least one frame (else inconclusive)" ">= 1 frame" "$flash_shown of $flash_n frames, from +$flash_first ms to +$flash_last ms after the click (burst ended +${flash_at[$flash_n]} ms)" ok
flash_span=0
flash_span_i=1
for i in $(seq 1 "$flash_first_i"); do
  # The most grab i can lie after the grab before it: from the end of capture i - 2 (the click, for i <= 2) to the
  # end of capture i.
  if [ "$i" -ge 2 ]; then flash_from=${flash_at[$((i - 2))]}; else flash_from=0; fi
  flash_took=$((flash_at[i] - flash_from))
  [ "$flash_took" -le "$flash_span" ] || { flash_span=$flash_took; flash_span_i=$i; }
done
if [ "$flash_span" -ge 850 ]; then
  tsv_row 11 "from the click up to the first frame of the Projects list no two grabs can lie 850 ms apart: no full-colour flash can fall between them (else inconclusive)" "< 850 ms" "longest span $flash_span ms (up to capture $flash_span_i of the first $flash_first_i)" FAIL
  fail "no flash was seen, but grab $flash_span_i of the $flash_first_i up to the first frame of the Projects list may lie $flash_span ms after the grab before it: a flash could have fallen between them, the check is inconclusive (a loaded machine?)"
fi
tsv_row 11 "from the click up to the first frame of the Projects list no two grabs can lie 850 ms apart: no full-colour flash can fall between them (else inconclusive)" "< 850 ms" "longest span $flash_span ms (up to capture $flash_span_i of the first $flash_first_i; the Projects list first at +$flash_first ms)" ok
tsv_row 11 "no burst frame holds a run of the thumb's colour in the thumb's column: the bar does not flash when its list comes back" "< 30 px of #$run_colour in every frame" "at most $flash_worst px at x $run_x over $flash_n frames ($flash_shown of them the Projects list)" ok

# B: the bar stays up while the pointer rests on it (the 14 px hover strip over the bar's right edge, drawn over
# Ely's track: with the strip under the track the bar faded with the pointer resting on it). The pointer goes onto
# the thumb itself (the STRIP crop's own left and top plus the thumb's x and y, 15 px down it, inside its 30+ px
# run) with no wheel turn, so the list does not move; 2.2 s is longer than the hold and the fade together. The hovered frame is judged against the faded one: its strip must hold a run of
# 30 px or more off the faded frame's ground (the thumb, drawn, perhaps in its hover colour: the colour is not
# compared). Then no hover card may be open, which the bar's track guarantees by taking the pointer.
strip_x=${STRIP#*+}
strip_x=${strip_x%%+*}
strip_y=${STRIP##*+}
move_window "$((strip_x + run_x)) $((strip_y + run_y + 15))"
sleep 2.2
capture_now scrollbar-hovered
runs=$(strip_runs scrollbar-hovered scrollbar-faded)
read -r hov_len hov_x hov_y hov_colour hov_faded_len hov_faded_any hov_ground <<<"$runs"
echo "  the hovered strip's longest run off the ground (#$hov_ground) is $hov_len px of #$hov_colour at x $hov_x, y $hov_y"
if [ "$hov_len" -ge 30 ]; then
  tsv_row 11 "the pointer rests on the thumb for 2.2 s and the bar is still drawn: a run off the faded frame's ground in the hovered strip" ">= 30 px" "$hov_len px of #$hov_colour at x $hov_x, y $hov_y of the strip (ground #$hov_ground)" ok
else
  tsv_row 11 "the pointer rests on the thumb for 2.2 s and the bar is still drawn: a run off the faded frame's ground in the hovered strip" ">= 30 px" "$hov_len px of #$hov_colour at x $hov_x, y $hov_y of the strip (ground #$hov_ground)" FAIL
  fail "the bar faded under the resting pointer: the hovered strip's longest run off the ground (#$hov_ground) is $hov_len px"
fi
measure 11 \
  "no hover card is open with the pointer resting on the bar|S['hoverCardRow'] is None and R['sidebarHoverCard'] is None|==|True" \
  "the list has not moved (a -1 offset is not reported)|SL is None or SL['scrolled'] is None or round(SL['scrolled']) == $scrolled_before|==|True"
park_pointer
SB attn-save "$OUT_DIR/attention-final.json" || fail "could not save the attention read"

# ---- step 12 ----------------------------------------------------------------
step 12 "at interface font 18 the sticky header names the project the drawn rows still have at the top"
# Sidebar::sticky_section picks the project whose header has scrolled past the list's top by summing row
# heights rather than measuring: a project row is 31, a card was always counted as 31, every row is
# followed by 2 (ROW_V_GAP), and the last card of an expanded project by 8 (PROJECT_END_SPACE). The
# sticky project is the last one whose start offset is <= the scroll. At interface font 18 a card is
# drawn 36 px (31 plus the 5 the font adds to its title line), so the old sum fell 5 px short per card
# and named a project that many px early for every card above it: with 44 cards above the fourth
# project, 220 px. Between the old sum's start of the fourth project (OLD_START) and the drawn one
# (NEW_START) the old code read the fourth project's name; the drawn rows still have the third
# project's header at the top, and `sidebarList.sticky` must say so. The window exists only at font 18:
# at 13 a card is drawn at the 31 the sum counts and the two starts are the same.
# There is no sirioctl verb that sets the interface font live (surface settings act runs installs
# only), so the app is quit, the setting row is written to its database (only that row: not the schema
# version, which zed-layout's db_seed also sets) and the app is relaunched, as step 9 relaunches.
BIG_NAME=$(get "P[2]['name']")
quit_app
python3 -I - "$SIRIO_DB" <<'PY' || fail "could not write appearance.uiFontSize"
import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
db.execute("INSERT INTO setting (key, value) VALUES ('appearance.uiFontSize', '18') ON CONFLICT(key) DO UPDATE SET value = excluded.value")
db.commit()
print("appearance.uiFontSize =", db.execute("SELECT value FROM setting WHERE key = 'appearance.uiFontSize'").fetchone()[0])
db.close()
PY
launch_app
# Added again, the third project keeps its place when it was restored and takes it if it was not.
ctl project add "$BIG" >/dev/null
wait_for 12 "the relaunch lists the repository, the plain folder and the big project, all open" \
  "len(P) == 3 and P[2]['name'] == '$BIG_NAME' and all(p['expanded'] for p in P)" 90
# The fourth project, after the third.
ctl project add "$BIG2" >/dev/null
wait_for 12 "the fourth project is listed after the big one, all four open" \
  "len(P) == 4 and P[2]['name'] == '$BIG_NAME' and P[3]['name'] != '$BIG_NAME' and all(p['expanded'] for p in P)" 30
BIG2_NAME=$(get "P[3]['name']")
wait_for 12 "the layout read reports sidebarList (sticky and scrolled)" "SL is not None and 'sticky' in SL and 'scrolled' in SL"
# The card is 36 px at font 18 (the zed-layout E2E measures the same), the project row 31.
measure 12 \
  "project row height at font 18|R['sidebarSection'].h|==|31" \
  "card height h at font 18 (31 + 5 for the title line)|R['sidebarCard'].h|==|36"
CARD_H=$(get "round(R['sidebarCard'].h)")
if [ "$BIG_NAME" != "$BIG2_NAME" ]; then
  tsv_row 12 "the third and the fourth project have different names (the sticky name tells them apart)" "different" "$BIG_NAME and $BIG2_NAME" ok
else
  tsv_row 12 "the third and the fourth project have different names (the sticky name tells them apart)" "different" "$BIG_NAME and $BIG2_NAME" FAIL
  fail "the third and the fourth project are both named $BIG_NAME"
fi
# The two starts of the fourth project's row, from the cards the sidebar draws for each project (P
# holds only names and open flags): the repository draws 2 (main and other), the plain folder 1, each
# big project 41 (its main worktree and 40 more); 3 projects and 44 cards lie above the fourth.
starts=$(SB starts "$CARD_H" "repo,other" "plain-folder" "big,big-wt-*" "big2,big2-wt-*") || fail "could not sum the list's rows"
read -r OLD_START NEW_START COUNTS <<<"$starts"
if [ "$COUNTS" = "2,1,41,41" ]; then
  tsv_row 12 "the sidebar draws the cards of the four projects, grouped in the order they are listed (repository, plain folder, big, big2)" "2,1,41,41" "$COUNTS" ok
else
  tsv_row 12 "the sidebar draws the cards of the four projects, grouped in the order they are listed (repository, plain folder, big, big2)" "2,1,41,41" "$COUNTS" FAIL
  fail "the cards per project are $COUNTS, not 2,1,41,41 (repository, plain folder, big, big2)"
fi
tsv_row 12 "$BIG2_NAME's project row starts at this offset with every card counted at 31 (OLD_START: what the old sum read)" "3 project rows, 44 cards at 31, 3 project ends" "$OLD_START" ok
tsv_row 12 "$BIG2_NAME's project row starts at this offset with every card counted at h = $CARD_H (NEW_START: where it is drawn)" "3 project rows, 44 cards at $CARD_H, 3 project ends" "$NEW_START" ok
if [ "$((NEW_START - OLD_START))" -ge 100 ]; then
  tsv_row 12 "the two starts are at least 100 px apart (about 5 px for each of the 44 cards above)" ">= 100" "$((NEW_START - OLD_START))" ok
else
  tsv_row 12 "the two starts are at least 100 px apart (about 5 px for each of the 44 cards above)" ">= 100" "$((NEW_START - OLD_START))" FAIL
  fail "the starts of $BIG2_NAME differ by only $((NEW_START - OLD_START)) px (old $OLD_START, new $NEW_START): no window to read the sticky header in"
fi
# The window: 15 px past the old start, 15 px short of the new one.
WINDOW_LO=$((OLD_START + 15))
WINDOW_HI=$((NEW_START - 15))
sticky_scrolled() { get "round(SL['scrolled']) if SL is not None and SL['scrolled'] is not None else -1"; }
LEFT=$(rect_of left)
LIST_XY=$(python3 -c 'import sys; x, y, w, h = (float(v) for v in sys.argv[1:5]); print(round(x + 100), round(y + h - 4))' $LEFT)
# The wheel turns over the list as in step 11, one notch at a time until a notch's size is known (a
# notch is 3 lines, well under the window's width), then in as many notches as the gap holds; a read
# after each settles the scroll. One notch back after an overshoot, and a bounded number of turns.
move_window "$LIST_XY"
NOTCH_PX=0
scrolled=$(sticky_scrolled)
readings="$scrolled"
reached=0
for attempt in $(seq 1 40); do
  if [ "$scrolled" -ge "$WINDOW_LO" ] && [ "$scrolled" -le "$WINDOW_HI" ]; then
    reached=1
    break
  fi
  if [ "$scrolled" -lt "$WINDOW_LO" ]; then
    button=5
    gap=$((WINDOW_LO - scrolled))
  else
    button=4
    gap=$((scrolled - WINDOW_HI))
  fi
  notches=1
  if [ "$NOTCH_PX" -gt 0 ] && [ "$((gap / NOTCH_PX))" -gt 1 ]; then notches=$((gap / NOTCH_PX)); fi
  [ "$notches" -le 25 ] || notches=25
  echo "  attempt $attempt: scrolled $scrolled, window $WINDOW_LO..$WINDOW_HI: $notches notch(es) of button $button"
  DISPLAY="$DISPLAY_TARGET" timeout 30 xdotool click --repeat "$notches" --delay 30 "$button" || fail "xdotool could not turn the wheel"
  previous=$scrolled
  [ "$previous" -ge 0 ] || previous=0
  scrolled=$(sticky_scrolled)
  readings="$readings $scrolled"
  if [ "$notches" -eq 1 ] && [ "$scrolled" -ne "$previous" ]; then
    NOTCH_PX=$((scrolled > previous ? scrolled - previous : previous - scrolled))
  fi
done
if [ "$reached" -ne 1 ]; then
  tsv_row 12 "the wheel brings the list into the window ($WINDOW_LO..$WINDOW_HI px scrolled) in 40 turns" "$WINDOW_LO..$WINDOW_HI" "readings: $readings (a notch moved $NOTCH_PX px)" FAIL
  fail "the list never reached $WINDOW_LO..$WINDOW_HI px scrolled: readings $readings (a notch moved $NOTCH_PX px)"
fi
echo "  the list is $scrolled px down after the readings:$readings (a notch moves $NOTCH_PX px)"
# One read judges all three: past the old sum's start (where the old code read BIG2's name), short of
# the drawn start, and the sticky header is the third project's.
measure 12 \
  "scrolled is at least 15 px past the old sum's start of $BIG2_NAME ($OLD_START)|SL['scrolled']|>=|$WINDOW_LO" \
  "scrolled is at least 15 px short of $BIG2_NAME's drawn start ($NEW_START)|SL['scrolled']|<=|$WINDOW_HI" \
  "sticky is $BIG_NAME's header, not $BIG2_NAME's (the old sum read $BIG2_NAME here)|SL['sticky']|==|'$BIG_NAME'"
park_pointer
capture sticky-font18
SB attn-save "$OUT_DIR/attention-font18.json" || fail "could not save the attention read"

STEP="the last check"
echo "the last check: quitting leaves no process of this run behind"
quit_app
leftover=""
for _ in $(seq 1 25); do
  leftover=$(run_processes)
  [ -z "$leftover" ] && break
  sleep 0.2
done
[ -z "$leftover" ] || fail "processes of this run survived the quit: $(echo "$leftover" | tr '\n' ' ')"
echo "OK: no process of this run is left"
echo "measurements: $OUT_DIR/measurements.tsv"
if ! awk -F'\t' 'NR > 1 && $5 != "ok" {bad = 1} END {exit bad}' "$OUT_DIR/measurements.tsv"; then
  fail "measurements.tsv holds a row that is not ok"
fi

echo "SIDEBAR SHELL E2E OK (${APPEARANCE:-default})"
