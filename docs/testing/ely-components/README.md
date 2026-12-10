# Ely components: evidence

Proof for the design in `docs/superpowers/specs/2026-12-07-ely-components-design.md`: `sirio_ui` stops carrying
code ported from bezel-ui and bezel-motion where a vendored Ely component has the same role. This directory holds
the verdict of the before and after pixel frames, the end-to-end runs of the areas that were touched, the line
counts, and what was kept on purpose and why. The frames themselves stay under `$HOME/.cache/st/ely-pixels/`, as
project 2's did (`docs/testing/theme-single-source/`), because they are machine-dependent: they hold the Mesa
lavapipe build, the fonts and the rust-analyzer toast of the machine that took them. Capture the after frames on the
machine that took the before frames.

## Files

| File | Is |
|---|---|
| `README.md` | This page |
| `comparison.txt` | The output of `--compare` of the before and the after frames, copied from `$HOME/.cache/st/ely-pixels/comparison.txt`. Its only edit is the home directory prefix of the three paths in its header, replaced by `$HOME` |

## Verdict

- **Pixels:** `THEME PIXELS DIFFER` on exactly 12 frames in each of the 4 combinations (48 of 152). The other 104
  (26 frames in each combination) are byte for byte equal outside the masked regions: 10 of those 26 frames carry a
  mask (nine chat and tool-call frames with the time between chat turns, and `settings-agents` with its Refreshed
  clock), and the other 16 are equal over the whole frame. Every one of the 12 is explained below. No line reads
  `MASK WITHOUT EVIDENCE`.
- **End to end:** the five E2Es of the touched areas print their success lines on binaries built at `b397ecc4e`, the
  product tree the final review read. The sidebar-shell E2E was run again on `bin-after` once its restore check changed
  (`42c553526`); see "After the evidence".
- **Code:** at `2d96630cc`, product code is -1,500 / +592 lines, tests are -493 / +1,264, against the design's estimate of
  -1,250 / +215 for product code. See "Line counts", which also gives what the final review's fixes added.
- **Kept on purpose:** two surfaces that the design called for a swap (the Markdown sideways bar failed its keep rule;
  the chat transcript bar passed the rule and was kept on a review finding the rule did not cover), and four menus.
  Each has its evidence below.

## The tree and the binaries

The binaries below were built at `b397ecc4e`. `git diff --stat b397ecc4e..2d96630cc -- rust/` is empty (the commit after
`b397ecc4e`, `ea76806d9`, changed only the capture script, and `b17ddb2fc` and `2d96630cc` only docs and the script's
docstring), so they are the binaries of the product tree that the final review read. The final review's fix wave came after
them and changed `sirio_terminal`, which `sirio` links, so `bin-after/sirio` is the evidence's binary and not the last
tree's: see "After the evidence" for the commits and why no frame or E2E line follows from them.

| Set | Built from | `sirio` | `sirioctl` | `sirio-host` |
|---|---|---|---|---|
| `bin-before/` | `be9249dd1` (its Rust code is that of `dc5f2b605`, the start of the branch; `git diff --stat dc5f2b605 be9249dd1 -- rust` is empty) | `773ce5e6bc3a4622c2d801255956e922e66cd164e10c8a298bcbd56e66efd56e` | `26c6a39edc4f60a5724b387a2efa1dbf222f78fe050d373aba5d1b3e128ca31d` | `1725a1e1b607f2182e3746cd4c55ffee0a362fd2ceef61c10e8edcd2219e9a36` |
| `bin-after/` | `b397ecc4e` | `1779994c286c662253087b30ab37ac96c44a8b3a32ea4eb300622035e6f2688c` | `26c6a39edc4f60a5724b387a2efa1dbf222f78fe050d373aba5d1b3e128ca31d` | `1725a1e1b607f2182e3746cd4c55ffee0a362fd2ceef61c10e8edcd2219e9a36` |

`sirioctl` and `sirio-host` are byte-identical in the two sets: only `sirio` changed. Each set sits under
`$HOME/.cache/st/ely-pixels/` with a `COMMIT` file and a `SHA256SUMS` file, and each capture's `transcript.log` records
the SHA-256 of the `sirio` it ran.

The scroll drag probe is a cargo example, not part of these sets. Its two copies are
`$HOME/.cache/st/ely-pixels/probe-before/scroll_drag_probe` (SHA-256
`69458aad1c72fa94ac54301b0d1e83c60f1964ce963c4956b4ec97bd741055d7`, built before the first swap) and
`$HOME/.cache/st/ely-pixels/probe-after/scroll_drag_probe` (SHA-256
`86018858dd16b5e37e411acbfd1da988b3f9cbcc06493c35dcc7e346fbeff838`, built at `b397ecc4e`). The second was made with
`cargo build -p sirio_ui --example scroll_drag_probe` under the cargo lock, then copied out of `rust/target/debug/examples/`.

## After the evidence

The final review of the whole branch (`dc5f2b605..2d96630cc`) asked for one product fix and a set of corrections, and the
scoped re-review of those fixes found one more product slip (`6ff070d7f`) and some wording. The commits, in order, on top
of `2d96630cc`:

| Commit | Change |
|---|---|
| `7b51c2342` | `sirio_terminal`: the drag of a left press the pane never saw reaches no guest and extends no selection, and a left release outside the pane clears the selection anchor. One test, red before |
| `785d188a2` | Tests: the sidebar bar's grab test is named for what it proves, the Agents empty-state test checks the wrapper's height, the sideways-bar gate a scroll of 20 px, the transcript gate calls `Chat::at_newest_row`; the transcript bar's header comment |
| `e33c83edb` | Comments only: the bar's fade under reduced motion, the popup's press note, the bar drag helper, the pixel script's thumb docstring and one range comment |
| `e8e38712c` | `Scripts/Tests/lib/bin-dir.sh`: the shared lock file is appended to (`9>>`), not truncated |
| `42c553526` | `test-sidebar-shell-e2e.sh`: the restored sidebar width is checked as `abs(w - 300) <= 0.5` |
| `8ada6ef15` | This page, `docs/agents/e2e-tests.md`, `docs/THEME-PROVENANCE.md` and `THIRD_PARTY_NOTICES.md` |
| `6ff070d7f` | `sirio_terminal`: a left release outside the pane also drops the selection's autoscroll task, so a later drag at the pane's edge can arm its own |
| `88b2a7745` and the documentation commits after it | This page's corrections after the re-review, and the sidebar grab test's assert message |

None of them changes a frame or the result of the four E2Es that were not run again (the scroll drag probe, the Primary
rail and the two chat scripts), and the 152 frames were not captured again:

- The two terminal changes (`7b51c2342`, `6ff070d7f`) act only on a left drag whose press the pane did not see, and on
  a left release outside the pane: what the pane sends its guest, the selection it extends, the anchor and the autoscroll
  task it drops. No script here (the capture, the five E2Es) turns on mouse tracking in a guest, reads a terminal's
  selection or ends a selection drag outside a terminal, and the capture's terminal-bar drags start on the bar, which
  anchors no selection. No frame and no E2E has run on a binary holding them (`bin-after` predates both, the
  sidebar-shell re-run below included). Their only run evidence is one gpui test,
  `a_drag_whose_press_the_pane_never_saw_sends_no_motion_to_the_guest`, which covers what `7b51c2342` withholds from
  the guest. The selection side of `7b51c2342`, its anchor clear and `6ff070d7f` have no test of their own; they are
  read from the code. (The two earlier guard tests belong to `b397ecc4e`, so they are already in `bin-after`.)
- The other changes are test code, comments and docstrings (the pixel script's code is that of `ea76806d9`; an AST
  comparison with docstrings stripped finds no difference), the lock file's open mode (a build that no `--bin-dir` run
  makes) and one E2E assertion.

`bin-after` is the binary of `b397ecc4e`; the last tree's `sirio` also holds the two terminal changes, which do not
touch the sidebar. The sidebar-shell E2E, whose check changed, was run again on `bin-after` with the final script:

```bash
env -u WAYLAND_DISPLAY Scripts/Tests/test-sidebar-shell-e2e.sh --display :131 --out-dir $P/e2e/sidebar-shell-final --bin-dir $P/bin-after
```

It printed `SIDEBAR SHELL E2E OK (default)` with 93 `OK` lines (the earlier run's count, and the same set of checks apart
from the restore check's text), among them `ok    the sidebar is 300 px wide again: expected abs(R['left'].w - 300) <= 0.5, drawn
true`. Its transcript names the commit it ran at (`42c553526`), and its log is `$P/e2e/sidebar-shell-final.log`.

## Re-run

Build, copy out of `rust/target`, capture the before set twice and the after set once, compare. A capture of the 152
frames takes about 18 minutes (four combinations); the script starts and stops its own Xvfb on the display it is given
(`:131` is arbitrary: it refuses `:97` and your own `$DISPLAY`). It runs the copy it is given and refuses a path inside
`rust/target`. From the repository root:

```bash
export TMPDIR=$HOME/.cache/st/theme-tmp P=$HOME/.cache/st/ely-pixels
mkdir -p "$TMPDIR" "$P"

# bin-after: the build of the tree being judged (the evidence's is b397ecc4e), copied out of rust/target
(cd rust && CARGO_BUILD_JOBS=4 flock ~/.cache/sirio-wt/.cargo.lock cargo build -p sirio -p sirio_control -p sirio_host --bin sirio --bin sirioctl --bin sirio-host)
mkdir -p "$P/bin-after"
cp rust/target/debug/sirio rust/target/debug/sirioctl rust/target/debug/sirio-host "$P/bin-after/"
git rev-parse HEAD > "$P/bin-after/COMMIT"
(cd "$P/bin-after" && sha256sum sirio sirioctl sirio-host > SHA256SUMS)

# bin-before: the build of be9249dd1 (its rust/ is that of dc5f2b605), in a worktree and a target directory of its own
git worktree add --detach "$P/src-before" be9249dd1
(cd "$P/src-before/rust" && CARGO_TARGET_DIR="$P/target-before" CARGO_BUILD_JOBS=4 flock ~/.cache/sirio-wt/.cargo.lock cargo build -p sirio -p sirio_control -p sirio_host --bin sirio --bin sirioctl --bin sirio-host)
mkdir -p "$P/bin-before"
cp "$P/target-before/debug/sirio" "$P/target-before/debug/sirioctl" "$P/target-before/debug/sirio-host" "$P/bin-before/"
git -C "$P/src-before" rev-parse HEAD > "$P/bin-before/COMMIT"
(cd "$P/bin-before" && sha256sum sirio sirioctl sirio-host > SHA256SUMS)

# the captures: the same script on both binaries, the before set twice
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --capture $P/before-a --bin $P/bin-before/sirio --display :131
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --capture $P/before-b --bin $P/bin-before/sirio --display :131
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --capture $P/after --bin $P/bin-after/sirio --display :131

# the compares: each writes comparison.txt and diff/ next to its second set, so each output is renamed at once
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --compare $P/before-a $P/before-b --mask-evidence $P/before-b | tee $P/compare-ab-evidence.log
mv $P/comparison.txt $P/comparison-ab-evidence.txt
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --compare $P/before-a $P/after --mask-evidence $P/before-b | tee $P/compare-after.log   # DIFFER, exit 1
mv $P/comparison.txt $P/comparison-after.txt
sed "s#$HOME#\$HOME#g" $P/comparison-after.txt > docs/testing/ely-components/comparison.txt
```

A rebuild is not byte for byte the recorded build (a debug binary holds its source paths, so a build in another
directory differs), so a re-run judges its frames by its own compares and not by the hashes in the table above. The `sed`
line makes the committed `comparison.txt` from the compare's output: its only edit is the home directory prefix (run on the
recorded output it gives the committed file back).

Each capture printed `THEME PIXELS CAPTURED (152 frames)` with no `UNSTABLE`, `FAIL` or `NOTE` line (the after capture
printed one `NOT REACHED`, the translucent settings card of macOS and Windows, as the before captures do). The compare of the
two before sets, which says whether the machine drifts, printed `THEME PIXELS MATCH (152 frames)`, with 14 masks (each a
clock) each differing in 4 of 4 frames between the two. The compare of the before set with the after set wrote
`comparison.txt` and the difference images under `$P/diff/`, and printed `THEME PIXELS DIFFER` (exit 1). The recorded run kept
its compares as `comparison-ab-t12.txt` and `comparison-ab-t12-evidence.txt` (the two compares of the before sets) in `$P`,
named by hand.

The capture script is `Scripts/Tests/test-theme-pixels-e2e.py` as of `ea76806d9` (the transcripts do not record its hash; see
Follow-ups). `b17ddb2fc` and `e33c83edb` changed only its docstrings and comments (the former five lines of prose that
still called the Changes and Preview bars Sirio's own, the latter the `thumb_slid` docstring and a range comment); the code did
not move. `ea76806d9` added the two frames `sidebar-add-project-menu` and `sidebar-worktree-close-menu`, and a linked
worktree `other` in the menus world's repository. Only the worktree-close frame needs `other` (a card has the cross that opens
that menu only then), but every frame of the menus world shows that second card. The before sets were taken again with that
script, so they are not the sets of earlier runs. It is 152 frames: 38 in each combination.

Not committed, because they were scratch tools of the run: the implementation plan (`docs/superpowers/plans` is gitignored), the
wrapper that started and stopped the Xvfb of the three E2Es that need one (the commands are under "End to end"), and the script
that split the line counts (the totals below are `git diff --stat` and `--numstat`; its rule is stated under "Line counts").

## The pixel verdict

### Frames that differ (12 in each combination)

The same 12 differ in all four combinations (Argilla and Notte, dark and light). The bounding boxes of the menu frames
differ between dark and light only because Ely's soft shadow is drawn against another background.

| Frame | Surface (design section) | What changed |
|---|---|---|
| `changes-diff` | 1-2, the Changes diff's bar at rest | The thumb at the foot of the diff: Sirio's 10-row pill (rows 955 to 964, 25 px wide) became Ely's 6-row pill (rows 953 to 958, 24 px wide), at the top of its 12 px track. The old bar was drawn at rest too: only its shape, place and colour changed. All 288 differing pixels lie in the 25 by 12 px box of the bar |
| `changes-sideways-hover` | 1-2 | The same thumb, hovered |
| `changes-sideways-drag` | 1-2 | The thumb held: the thinner pill. The code is also left about 108 px away from where Sirio's bar left it for the same 40 px drag; see "Known behaviour differences" |
| `file-preview-sideways` | 1-2, the Preview's page bar | The held bar under the 392 px Preview: Sirio's fat pill became Ely's thin one of about the same length (2,548 pixels, all in the 213 by 12 px box of the bar row) |
| `settings-agents-empty` | 7, the empty state | The "No agents match" state: the plain search icon became an icon on a round badge, with a larger heading and sentence, and the card is taller |
| `settings-git-hosting` | 7 | "No forge hosts yet": the same swap, and the sentence now wraps onto two lines |
| `worktree-picker` | 9, the picker shut | The full-width field "Select a worktree" became a compact Ely button with the same label and a chevron |
| `worktree-picker-open` | 9, the picker open | Ely's searchable menu: a "Filter" field with a search icon, one row `repo / main`, a tighter panel, instead of the bordered "Search..." field and its list |
| `sidebar-view-menu` | 10, converted menu | The check moved from the trailing edge to a leading 22 px slot, the panel is 200 px wide (was 190), Ely's panel shadow |
| `sidebar-add-project-menu` | 10, converted menu (frame added by this project) | Rows pushed right by the 22 px lead slot, the panel 200 px wide (was 190), Ely's shadow. The + button is unchanged |
| `sidebar-worktree-close-menu` | 10, converted menu (frame added by this project) | The heading restyled in Ely's heading style (it was 11 px muted), rows pushed right by the lead slot, still 280 px wide, Ely's shadow |
| `tab-context-menu` | 10, converted menu | Only the labels moved: the first label's left edge went from x=327 to x=349 (the 22 px lead slot), and every row's text with it. The card, its dividers and its shadow are identical |

`changes-diff` is the one frame that the design's list of expected differences did not name. It is expected all the same: the
implementation plan's compare rule expects a difference in "any frame where a swapped bar shows at rest" (the plan is not
committed), the swapped Changes bar is drawn at rest, and the 25 by 12 px box is that bar. Nothing else in the frame differs.

### Frames that match (26 in each combination)

Each is a surface that was kept, left alone, or changed in a way no still frame shows:

- `chat-sideways-hover`, `chat-sideways-drag`, `chat-markdown-code`: surface 3 was kept (below).
- `chat-scrollbar-hover`, `chat-scrollbar-drag`, `chat-transcript`, `chat-turn-rail`: surface 4 was kept (below).
- `sidebar-scrollbar-drag`: surface 5 changes timing only (the sidebar's bar was already Ely's thumb); the tests and
  `test-sidebar-shell-e2e.sh` prove it.
- `settings-agents`, `settings-language-servers`: the page header lost a count arm that no caller used.
- `chat-thought-open`, `chat-tool-call`: the thinking block lost only dead code.
- `sidebar-context-menu`, `sidebar-new-chat-menu`, `new-tab-menu`: kept on Sirio's rows (below).
- `sidebar-bell-menu`: the card is placed by Ely's `layer` now and stays where it was (the sidebar E2E measures it);
  its rows are Sirio's.
- `terminal-scrollbar*`, `modal-close-pane`, `file-view-code`, `history-loading` and the four chat frames of the
  composer: untouched. The terminal guard (below) produces no pixel change.

A match on a frame that should differ would mean its surface was not reached. None of them is in that case.

## What was swapped, and what was kept

| # | Surface | Verdict | Frames and checks |
|---|---|---|---|
| 1-2 | Horizontal bars: the file view's Preview, the CI log, the scroll drag probe's pane 3, the Changes diff (unified, split left and right) | Swapped to Ely's `Scrollbar`. `horizontal_scroll.rs` is gone. The Changes bar scrolls through a small `DiffBarModel` | `changes-*`, `file-preview-sideways`. The file view, the CI log and the Changes diff (unified, split left and split right) each have a test that a press on the thumb, and a drag that wanders over the text, scroll and select nothing; each of those five goes red when the paint order is mutated. The probe's pane 3 has no such test: `test-scroll-drag-probe.sh` proves its thumb follows the pointer, not that no text is selected. The CI log's bar has no pixel frame: its gpui test covers it, and the probe's pane 3 draws the same kind of bar |
| 3 | Markdown sideways bar (fences, tables) | **Kept** | `chat-sideways-*` match |
| 4 | Chat transcript bar | **Kept** | `chat-scrollbar-*` match |
| 5 | Sidebar fading bars | Swapped to `Scrollbar::auto()`, then undone after the merge: Sirio's fade is back (see Known behaviour differences) | `sidebar-scrollbar-drag` matches (timing only); a gpui test and `test-sidebar-shell-e2e.sh` |
| 6 | Thinking block | Dead code deleted (`thought_header_label`, its test); the body stays Sirio's (selection, the 160 px well, the pin) | `chat-thought-open` matches |
| 7 | Settings empty state | Swapped to Ely's `EmptyState` in a wrapper that keeps the selector | `settings-agents-empty`, `settings-git-hosting` differ |
| 8 | Settings page header | The count arm deleted; Ely's `Page` is not adopted | `settings-agents`, `settings-language-servers` match |
| 9 | Worktree picker | Swapped to Ely's `SearchableMenu`. `combobox.rs` is gone, and with it the three theme tokens that only it read (`sirio.select_value_text`, `sirio.field_fill`, `radii.select_trigger`) | `worktree-picker`, `worktree-picker-open` differ |
| 10 | Menus | `Popup` is a slim open-state holder (no exit animation, no closing state); four menus have their rows on Ely's `MenuPanel` (the sidebar's add project, view and worktree close menus and the tab context menu); the worktree close menu is hung by Ely's `layer`, the other three by Sirio's own `hang_below`; the bell keeps Sirio's rows and is hung by `layer` (`hang_below_end` is gone) | the four converted frames differ; the bell's frame matches |

### Kept surface 3: the Markdown sideways bar

The design's keep rule says that a press on the bar's track, and the drag after it, must move the bar and start no text
selection in the fence or table under it. A `MarkdownView` inserts its hitbox after its children, which puts it in front
of Ely's blocking track, so a press reaches the view through the track and a drag on the bar scrolls the fence and
also selects text. The swapped bar failed this rule, so `sideways_bar` stays.

The gate test `a_drag_on_the_sideways_bar_scrolls_and_selects_nothing`
(`rust/crates/sirio_ui/src/markdown/view_tests.rs`) pins it. It passes on the kept bar and failed on the swapped one
(the clipboard held selected text after the drag).

### Kept surface 4: the chat transcript bar

The swapped bar passed the design's keep rule: a drag to the bottom landed on the newest row, the jump disc's count
stayed at 0, and `test-scroll-drag-probe.sh` passed (its pane 2 draws Ely's `Scrollbar` in a panel-sized overlay, not
`render_transcript_bar`, so that pass says nothing about the transcript's own bar). The review of that swap then found what the
rule did not cover.
Ely's list source jumps on an upward thumb drag across row boundaries: `bounds_for_item` is `None` above the top row, so
the offset inside the item falls to 0, and a drag up over tall replies moves the list to the wrong place. A test of the
upward drag failed on Ely's bar, so the bar went back to Sirio's `list_scrollbar` and stays.

Two gate tests in `rust/crates/sirio_ui/src/chat/mod.rs` pin it:
`dragging_the_transcript_thumb_to_the_end_lands_on_the_newest_row` and
`dragging_the_transcript_thumb_up_across_tall_replies_never_jumps_back`. The second one failed on Ely's bar at its step 4
(the list offset went to `{61, 0 px}` and then `{61, 65.6 px}`) and passes on the kept bar.

Two limits of these gates, for whoever swaps the bar later. The first one is a wiring test: a drag to the end of the track
reaches a ratio of 1, which Ely's list source answers with `scroll_to_end` without reading a row, so rows the list has not
measured yet are not exercised. The second is not a full acceptance check for a later Ely swap: a downward drag into rows
that are not measured yet also lands at offset 0 in that source, and no test drags down into such rows.

### Kept menus

- **The "+" new-tab menu** stays on Sirio's rows. Its `menuTerminal` rectangle, which `test-primary-rail-e2e.sh` reads, cannot
  be measured from a `MenuItem` in a running app, and its 113-line inline chat picker sits between its rows, where
  `MenuPanel` has no slot. It is hung by Ely's `layer`, as before.
- **The sidebar's context menu** stays: it carries an inline agent list between its rows.
- **The sidebar's New Chat menu** stays: its rows carry tinted agent marks, and Ely's `MenuItem` is one line and an icon name.
- **The bell's rows** stay Sirio's two-line entries. Only the placement moved to `layer`.
- **The chat's two context menus** were already `MenuPanel`. They only lost the dead closing branch of `Popup`.

How the menus are hung, so that rows and placement are not confused. Rows on Ely's `MenuPanel`: the view, add project, worktree
close and tab context menus, and the chat's two context menus (the composer's and the transcript's). Hung by Ely's `layer`: the
worktree close menu, the sidebar's context menu, the bell, the "+" menu and the chat's two context menus
(`chat/menus.rs:32` and `:79`). Hung by Sirio's own `hang_below`, which stays with four callers: the view menu, the add project
menu, the tab context menu (in `main.rs`) and the New Chat menu.

## Visible changes accepted under the "Aspetto di Ely" rule

Where a surface has the same role as an Ely component, it takes Ely's look (the rule of 2026-10-25). The design records Enzo's
approval of the picker's changes and of the menus' immediate close (2026-12-07). The lead slot, the width and the heading
style of the converted menus were named after that, ruled to be Ely's look for a same-role menu, and are shown in the
frames above.

- **Ely's bars** (the Changes diff, the Preview, the probe): Ely's pill instead of Sirio's, in Ely's colour (`fg` at 22%,
  42% on hover) and place. The pill hugs the top of its 12 px track, which is twice the theme's thickness. A bar that was
  drawn at rest is still drawn at rest. The CI log's horizontal bar is Ely's too; no frame shows it. Frames:
  `changes-diff`, `changes-sideways-hover`, `changes-sideways-drag`, `file-preview-sideways`.
- **The empty state** of a settings page: an icon on a round badge, larger type, more room. Frames:
  `settings-agents-empty`, `settings-git-hosting` (its sentence wraps onto two lines).
- **The worktree picker**: the face is an Ely button with the label "Select a worktree" and a chevron (the picker is drawn
  only while no worktree is selected, and a pick selects one, so the face has no current choice to show). The panel is a
  "Filter" field above the rows. Matching is fuzzy, with the matched letters highlighted. The arrows move focus to the
  rows and typing returns it to the field. Enter picks on release. Nothing replaces "No matches". The width is a minimum
  only, not 280 px, and near the bottom of the window the menu opens above. Frames: `worktree-picker`,
  `worktree-picker-open`.
- **The converted menus**: a 22 px lead slot on every row (the view menu's check lives in it), a minimum width of 200 px,
  the worktree-close menu's header in Ely's heading style, Ely's panel shadow, and the hovered or key-marked row is Ely's.
  Frames: `sidebar-view-menu`, `sidebar-add-project-menu`, `sidebar-worktree-close-menu`, `tab-context-menu`.
- **Pick on click**: as merged, a row of a converted menu ran when the button went down. After the merge every Ely menu
  and option list Sirio draws picks on click, the chat's menus and pickers and the Select of the Font setting and of the
  merge method too, which picked on press before this project (see Known behaviour differences).
- **Menus close at once**, with no 100 ms fade, and near the window's edge they shift to stay inside instead of opening the
  other way. A still frame cannot show either.

## Known behaviour differences

These change what a user sees or does and are not in the frames. The final review of the whole branch sent four product
calls to Enzo (the sidebar's bar, the picker's pick on press, the tab strip, the 12 px track strip). He decided them after
the merge, and the follow-up branch `fix/ely-product-calls` carries the outcomes; each entry says what was decided.

- **The sidebar's bar is Sirio's again.** As merged, the bar flashed for about 1.2 s when its list reappeared (switching
  Projects and Sessions, showing the sidebar again), because Ely's activity lives per element and frame. It vanished at
  once, with no fade, when the pointer left its track after more than 1.22 s idle; a card being reordered no longer held
  it up; its hover zone was 12 px, not 14; and under reduced motion it vanished in 1 ms. Enzo's call: Sirio's fade.
  `0618e3373` brings back `bar_fading` and `BarActivity` as they were before `d53de06e1`: a 900 ms hold and a 300 ms fade,
  held up by any drag and by the pointer on the bar, mounted at a presence of 0.001 so that an idle thumb is still grabbed,
  and the same under reduced motion. `114d8e519` lays the 14 px hover strip over Ely's track: under it, the strip saw the
  pointer on only 2 of its 14 px, so the bar faded under a pointer resting on its thumb (before this project too). Step 11
  of `test-sidebar-shell-e2e.sh` checks both (`9c97d3bc2`, `ca5904f81`): no flash when the list comes back after a view
  switch, red on this project's `bin-after` (built at `b397ecc4e`, whose bar code is the merged one: 5 of 20 frames hold
  the bar, from +172 to +887 ms after the click); and the bar still up 2.2 s after the pointer came to rest on its thumb,
  red on `bin-before` (the binaries from before this project), shown with a scratch copy of the script that skips step 4's
  three checks of the view menu's leading slot, which the old menu cannot pass.
- **Every Ely menu and option list Sirio draws picks on click.** As merged, a row of Ely's menus ran when the button went down: the worktree picker's
  (the old combobox picked on click) and the tab context menu's, Close, Close Others and Close to the Right among them,
  while the "+" menu on the same strip picked on release; the chat's menus and pickers already picked on press. Enzo's
  call: one rule, the click. `bc31beca2` moves the action of `MenuPanel`'s rows, of the rows Ely hosts (the worktree
  picker's among them) and of menu buttons to the click, and keeps the press the menu's: a press slid off a row and let go
  elsewhere, or over another row, runs nothing. Enter is unchanged. A host's outside-press listener runs in the capture
  phase, so its box must cover the whole panel: the chat's composer and transcript menus measured 160 px around a 200 px
  panel and lost the click on a row's right 40 px, and `4e179034f` widens their box. `17de663dc` does the same for the
  option list of Ely's Select (the Font in Settings → Appearance, a change request's merge method), whose rows picked
  on the press; `test-font-setting-e2e.sh` was not run on it, since it runs `sirioctl` out of `rust/target`. Tests, each red before its change:
  `tab_bar::tests::a_tab_command_pressed_and_released_elsewhere_runs_nothing`,
  `worktree_picker::tests::a_row_pressed_and_released_elsewhere_picks_nothing`, ely-core's
  `a_button_pressed_and_released_elsewhere_runs_nothing`, `a_click_near_the_right_edge_of_a_composer_context_row_runs_it`
  and `a_click_near_the_right_edge_of_a_transcript_context_row_runs_it`; and
  `a_press_on_one_composer_context_row_let_go_over_another_runs_neither`, which goes red with a run on the release, and
  `settings::tests::a_font_picks_on_a_click_not_on_a_press`, red on the press and on a run on the release.
  `rust/vendor/ely/LOCAL-CHANGES.md` ("Click, not press") lists what else the click brings with it.
- **Ctrl+N and Ctrl+P** no longer move between the rows of the worktree picker (they were the old combobox's bindings).
- **Escape in the worktree picker** is now handled by a bubbling key handler behind the window's capture phase. It is low
  risk and was not run.
- **The CI log's last row clears Ely's track.** Ely's track takes presses in its bottom 12 px strip of a surface that
  overflows sideways. The design waived a gate on the premise that the text "scrolls clear of the strip". That held for the
  Preview (24 px of padding under its text) and, as merged, not for the CI log: scrolled to its end, the log's last row lay
  under the track, and 6 px of its 18 px row stayed clickable. Enzo's call: clear it. `d19b1be70` ends the log, while it
  overflows sideways, with blank rows of its row height, as many as cover the track, so at its end the last row lies above
  the track; a log already at its end stays there when the bar comes in, and one read in the middle is not moved
  (`f1766e700`). The Changes diff's bars start to the right of its gutter; its bottom padding was not read. The track's
  corner also covers the last 12 px of the vertical thumb, as the vertical bars Sirio already drew with Ely do at the
  right edge.
- **The Changes sideways drag** leaves the code about 108 px away from where Sirio's bar left it for the same 40 px drag
  (`changes-sideways-drag`). It is Ely's geometry, not a defect of the diff model: the thumb slid 27 px (Sirio's: 28 px),
  the track is 64 px of travel (Sirio's: 63 px), the content agrees with the thumb in both builds, and both bars lag the
  pointer by 12 to 13 px from the first steps of the harness's hold.
- **A terminal pane ignores the drag of a left press it never saw.** A press that went to a menu row or to the worktree
  picker, followed by a move over a terminal with the button held, no longer sends motion to a guest that asked for
  button-event tracking, and extends no selection (see "The terminal guard").

## The terminal guard

As merged, the converted menus picked on press and closed at once, so the lone left release of that press landed on the
terminal pane under the menu. The pane then sent a Release report to a guest that had asked for mouse tracking, though the guest never
heard of the press. That breaks Sirio's own rule that a release follows its press. It was found by the review of the tab
context menu, and the fix is in `sirio_terminal`, not in the menu: `left_press_seen` is set by a press the pane saw,
consumed by the release, and cleared by a release outside the pane. A release the pane saw no press of is not the guest's.
It covers every cause: the pick-on-press menus over a terminal as merged, a press on a menu row slid off and let go over
the pane now that menus pick on click, and a drag that began elsewhere and ended over the pane.

Two tests in `rust/crates/sirio_terminal/src/lib.rs` pin it, each red before the guard:
`a_left_release_with_no_press_before_it_is_not_reported_to_the_guest` and
`a_press_released_outside_the_pane_does_not_pass_a_later_lone_release`. A first click, whose press and release both reach
the guest, is the positive control of the first one, so a guard that drops every release fails there.

The final review found the same rule unenforced for motion: during the same lone gesture (a row press, then the pointer over
the pane with the button held) `on_link_hover_move` still sent motion reports with Left held to a 1002 or 1003 guest, and
extended the selection from an anchor an earlier press had left. `7b51c2342` closes it: motion with the left button held
needs a press the pane saw, for the guest and for the selection alike, and a left release outside the pane now clears the
selection anchor (read from the code: the anchor was set by the press and cleared only by a release inside the pane; no test
isolates that clear). The third test, `a_drag_whose_press_the_pane_never_saw_sends_no_motion_to_the_guest`, was red before
the change (one report with the left button held, code 32, reached a 1002 guest: `left: 1, right: 0`) and is green after it.
Its second half is the positive control: a press the pane saw, then a drag, still reports its motion, so a guard that
drops all motion fails there. The crate's suite under nextest after the change: 147 passed, 1 skipped.

Two gaps remain, and both existed before this project. `left_press_seen` means that the press reached the pane, not that
the guest was told: Shift held at the press and let go before the button, or tracking switched on in the middle of a
gesture, still sends an unpaired Release. And a press the guest did hear, released outside the pane, sends it no Release at
all: a program such as vim or tmux keeps the button held until the next press (xterm and alacritty send one).

## End to end

Each script ran on a copy of the binaries built at `b397ecc4e` (`--bin-dir`), one at a time, with `TMPDIR=$HOME/.cache/st/theme-tmp`,
`env -u WAYLAND_DISPLAY` and a private X display that is never `:97`. Logs and artifacts are under
`$HOME/.cache/st/ely-pixels/e2e/` (`<name>.log` beside `<name>/`); the baselines, taken on `bin-before` at the start of
the project, are under `$HOME/.cache/st/ely-pixels/e2e-before/`.

```bash
cd <repository> && export TMPDIR=$HOME/.cache/st/theme-tmp P=$HOME/.cache/st/ely-pixels
env -u WAYLAND_DISPLAY Scripts/Tests/test-scroll-drag-probe.sh --display :132 --out-dir $P/e2e/scroll-drag-probe --bin-dir $P/probe-after
env -u WAYLAND_DISPLAY Scripts/Tests/test-sidebar-shell-e2e.sh --display :133 --out-dir $P/e2e/sidebar-shell --bin-dir $P/bin-after
env -u WAYLAND_DISPLAY Scripts/Tests/test-primary-rail-e2e.sh --display :134 --out-dir $P/e2e/primary-rail --bin-dir $P/bin-after
env -u WAYLAND_DISPLAY Scripts/Tests/test-chat-message-actions-e2e.sh --display :142 --out-dir $P/e2e/chat-message-actions --bin-dir $P/bin-after
env -u WAYLAND_DISPLAY Scripts/Tests/test-chat-richer-messages-e2e.sh --display :143 --out-dir $P/e2e/chat-richer-messages --bin-dir $P/bin-after
```

The probe, the sidebar and the rail script need an Xvfb already running on their display; a wrapper, which is not
committed, started it before each run and stopped it after (`Xvfb :132 -screen 0 1280x800x24 &`, `Xvfb :133 -screen 0
1720x1000x24 &` and `Xvfb :134 -screen 0 1920x1200x24 &`, each followed by a wait for its socket in `/tmp/.X11-unix` and a
`kill` of its pid after the script). The two chat scripts start their own. Under `--bin-dir` the scripts build nothing and
take no lock (their headers say so), which is why no outer `flock` was used; without `--bin-dir` they take the lock
themselves, and a `flock` of your own around them would hang.

| E2E | After, on `bin-after` | Baseline, on `bin-before` |
|---|---|---|
| `test-scroll-drag-probe.sh` (the three bars; the probe is `probe-after`) | `SCROLL DRAG PROBE OK (3 bars)` | `SCROLL DRAG PROBE OK (3 bars)` (on `probe-before`) |
| `test-sidebar-shell-e2e.sh` (the view menu's offsets, the bell's place) | `SIDEBAR SHELL E2E OK (default)`, 93 `OK` lines | `SIDEBAR SHELL E2E OK (default)`, 84 `OK` lines |
| `test-primary-rail-e2e.sh` (the "+" menu's `menuTerminal` rectangle) | `PRIMARY RAIL E2E OK`, 92 `OK` lines | `PRIMARY RAIL E2E OK`, 92 `OK` lines |
| `test-chat-message-actions-e2e.sh` (the transcript menu, rows at 18, 46 and 74 px; 11 scenarios) | `MESSAGE ACTIONS E2E OK (100 checks)` | `MESSAGE ACTIONS E2E OK (100 checks)` |
| `test-chat-richer-messages-e2e.sh` (all 10 scenarios, `headers` included) | `CHAT RICHER MESSAGES E2E OK (123 checks)` | `CHAT RICHER MESSAGES E2E OK (123 checks)` |

No log holds a `FAIL:` line, and the two chat scripts printed `mise config unchanged` with the same hash in both runs. Each
log names the SHA-256 of the binary it ran, which is the one in the tables above (the probe's log names the probe's).

The scripts are not the ones of the baselines. After the baselines, `f0d4e19e7` and `98f41e3a7` (the copied-binary run and its
shared guard, `Scripts/Tests/lib/bin-dir.sh`) changed all five scripts: plumbing only, where the binaries come from and
`--bin-dir`, with no check added or removed, so the counts of the three scripts that changed in nothing else (92, 100 and
123 checks) are those of the baselines. Besides that, `test-scroll-drag-probe.sh` was changed for the probe's pane 3 (Ely's
bar, grabbed 9 px in), and `test-sidebar-shell-e2e.sh` gained the checks of the view menu's check mark in its lead slot (the
title menu is now captured in both views) and of the bell's card placement in a 420 px sidebar, and had two comments
updated for the bar's 320 ms fade. The comparison of success lines is therefore of the scripts as of `ea76806d9` on
`bin-after` (the product of `b397ecc4e`) against the first scripts on `bin-before`. The sidebar-shell script changed
once more at `42c553526`; its re-run on `bin-after` (`e2e/sidebar-shell-final`) prints the same line, with 93 `OK` lines. The probe's measurements (the lines that begin with
`bar`, `drag` and `appearance`) are the same text in both runs.

### After the merge (`fix/ely-product-calls`)

Since `9c97d3bc2` the sidebar-shell script's step 11 checks that the bar does not flash when its list comes back, so the
command above on `bin-after` now fails there, by design. The four scripts that cover the follow-up ran on a copy of the
binaries built at `0250c46b3` (`$HOME/.cache/st/ely-product-calls/bin-head`; the branch's last Rust change is
`17de663dc`'s option list), each on its own private display, with logs under
`$HOME/.cache/st/ely-product-calls/e2e-head/`: `SIDEBAR SHELL E2E OK (default)`, `PRIMARY RAIL E2E OK`,
`MESSAGE ACTIONS E2E OK (100 checks)` and `CHAT RICHER MESSAGES E2E OK (123 checks)`. The same sidebar-shell script,
whose check A is bounded by the span two grabs can lie apart (`123902031`, `0250c46b3`: under 850 ms, inside the
900 ms Ely's bar holds in full colour), fails on `bin-after` at check A (`e2e-head/sidebar-shell-after`: 5 of 20 frames
hold the bar, from +166 ms to +871 ms after the click). An earlier round ran the same four, with the same four lines, on
binaries built at `a9e3031c0`, before the option list changed (`bin-final`, logs under `e2e-final/`).

The suites the option list reaches ran at `0250c46b3` under nextest. `-p sirio -p sirio_ui -p ely-core -p ely-chat
-p ely-documents -p ely-editor -p ely-collab` featureless, as `Scripts/ci.sh` runs them: 3,194 passed and 1 timed out
of 3,195, 13 skipped. The five Ely crates with `--features test-support`: 1,350 passed and 1 failed of 1,351. Both
misses are wall-clock tests that ran under the load of the whole run and pass alone:
`markdown::stream::stream_tests::showcase_matches_a_full_build_at_every_cut` (its 180 s timeout; alone, 34 s) and
ely-documents' `references_and_long_runs_read_as_a_browser_reads_them` (2.1 s against its budget; alone, 0.6 s), the one
`LOCAL-CHANGES.md` already records as red under load. The counts match the earlier runs crate by crate; ely-collab (8
featureless, 13 with `test-support`) had not run on this branch before.

### Not run, and why

- `Scripts/Tests/test-surfaces-probe.sh` was **not run**: it executes the probe out of `rust/target`, which this project
  forbids. Its tab-menu frame is expected to change (the tab context menu is now Ely's `MenuPanel`); its own checks
  (at least 200 colours, the window's size) should hold.
- `Scripts/Tests/test-font-setting-e2e.sh`, the one script that clicks the Font list with real X events, was **not run**
  on the option list's change: it runs `sirioctl` out of `rust/target`. The merge method's list is clicked by no test.
- `Scripts/visual-sweep.sh` and `Scripts/Tests/test-theme-sweep.sh` use the real `$HOME`, and `Scripts/ci.sh` and
  `Scripts/ci-linux.sh` are the user's gate: none was run.
- Every frame is Linux, X11 and lavapipe. macOS, the release platform, and Windows were not captured. The translucent
  settings card of those two platforms is not reachable on Linux (`NOT REACHED`, as in project 2).
- A WebView under a pick-on-press menu was not checked at runtime. The release stays with Sirio's window by the platform's
  implicit grab, which was read in code for Windows and inferred for macOS, X11 and Wayland.
- The host half of the #376 WebView hide (`overlay_obscures_browsers`, `sync_browser_overlay_obscured` in `main.rs`) has
  no test; the new gpui test covers the `Popup` side only.
- A closed menu's exit, and the lifecycle change (menus close at once), do not show in a still frame.

## Line counts

`git diff --stat dc5f2b605..2d96630cc -- rust/crates` (the tree the final review read; HEAD has moved since): 33 files changed,
1,860 insertions, 1,996 deletions. Split by rule, the parts add up to those two totals (1,500 + 493 + 3 = 1,996 and
592 + 1,264 + 4 = 1,860).

| Part | Deleted | Added | Net |
|---|---|---|---|
| Product code (`sirio_ui`, `sirio_theme`, `sirio`, `sirio_terminal`) | 1,500 | 592 | -908 |
| Tests (and the helpers only tests use) | 493 | 1,264 | +771 |
| The two examples (`scroll_drag_probe`, `surfaces_probe`) | 3 | 4 | +1 |
| Design estimate, product code (its table's total) | 1,250 | 215 | -1,035 (the design says about -1,050; its rows add up to -1,227 / +215, net -1,012) |

The final review's fixes are not in that table: `git diff --shortstat 2d96630cc..42c553526 -- rust/crates` is 9 files changed,
142 insertions, 32 deletions. By the rule below, counted by hand from that diff: product +29 / -12 (the terminal handler's
+14 / -2, and comments in `scroll.rs`, `popup.rs` and `list_scroll.rs`), tests +113 / -20 (the new terminal test and its
helper +78 / -2; the other tests and the comments of test helpers +35 / -18). At the branch's last commit,
`git diff --shortstat 2d96630cc..HEAD -- rust/crates` is 9 files changed, 146 insertions, 34 deletions: `6ff070d7f` adds
product +4 / -2 (one line of code and its comment), and `88b2a7745` rewrites the two lines of a test's assert message.

How the lines were counted: a changed line is a test line when its file is a test file (under `tests/`, named
`*_tests.rs`, `tests.rs` or `testing.rs`, or declared as an out-of-line `#[cfg(test)] mod`) or when it lies inside a
`#[cfg(test)]` item (a module, a function, a field, a statement), found by brace matching on both sides of the diff. Every
other line of `rust/crates/**/src` is product. The counting script is not committed (the totals above are `git diff --stat` of the range named; the split is its work). No `#[test]`, `#[gpui::test]` or
`TestAppContext` line was counted as product.

Product code comes out at -908 net. That is 104 lines less saved than the design's rows add up to (-1,012), 127 less than
its table's total (-1,035) and 142 less than its headline (about -1,050). The gap is the two surfaces that were kept, and the
surfaces that were swapped did better than their estimate:

- The design's rows for the swapped surfaces (1-2 and 5-10) add up to -947 / +202, net -745. Its rows for the kept surfaces 3
  and 4 add up to -280 / +13, net -267. Those lines were never written.
- Two pieces of work are outside the design's table: the terminal guard (-1 / +26) and the deletion of three dead theme
  tokens (-53 / +1 in `sirio_theme`). Together they are -54 / +27, net -27.
- Without them the swapped surfaces come to -1,446 / +565, net -881: 136 lines better than their estimate. So the gap is
  267 (the kept surfaces) less 136 (the swaps saved more than estimated) less 27 (the work outside the table), which is 104.
- Deletions and additions both overshot the estimate (-1,446 / +565 against -947 / +202 for the same surfaces) because a
  rewritten line counts on both sides of the stat, as one deletion and one addition. The net is what to compare. The largest
  additions are in `scroll.rs` (+121: the `HorizontalBar` adapter over Ely's bar, with its doc comments, about 90 lines,
  which replaces `horizontal_scroll.rs`, 83 product lines, and the old bar), `sidebar/mod.rs` (+157), `changes.rs` (+107,
  where the bar scrolls through `DiffBarModel`), `popup.rs` (+41) and `worktree_picker.rs` (+35).

Tests are +771: the two keep-rule gates for surfaces 3 and 4 (+58 in `view_tests.rs`, +264 in `chat/mod.rs`), the
no-selection tests of the horizontal bars and their shared helpers (`text_selection.rs` +120, `changes.rs` +194,
`ci_log_tab.rs` +78, `file_view.rs` +51), the menus' tests (`sidebar/mod.rs` +119, `tab_bar.rs` +69), the picker's tests
(+168) and the terminal's (+140). Tests whose subject was deleted went with it (`horizontal_scroll.rs` -80, the thought
label, the fading-bar test).

## Follow-ups

- **Surface 3 can still be swapped.** A window-level listener of about 14 lines that stops left presses over the bar's
  track would make the swapped bar pass its keep rule, and the swap would then be net about -110 lines. It was tried
  once to prove the point and was **not** kept: the rule of the design is explicit, and a window-level press filter is a
  new design call. The listener stops every left press inside the wrapper's bounds without hit-testing, which is the
  trade-off to weigh. The proof (the swapped file, and the variant with the listener) is not in the repository.
- **An upstream Ely fix** for the list source's upward thumb jump (`bounds_for_item` is `None` above the top row) would
  let surface 4 swap (an estimated -150 / +8 lines). Nothing under `rust/vendor/ely` may be edited here.
- **Project 2's evidence** (`docs/testing/theme-single-source/`) still names the three deleted theme tokens
  (`select_value_text`, `field_fill`, `radii.select_trigger`) and the combobox. It is historical evidence of that
  project and was left as it is. `Scripts/theme/compare-theme-dumps.py` against its `before/` dump now reports those three
  tokens as missing, which is expected.
- **The capture harness**, if its sets are taken again: the Changes bar's gate grabs the last row of Ely's thumb (y=958 has
  no margin; y=957 lies on the full-width rows of both pills), and a capture's transcript does not record the SHA-256 of the
  script that took it.
