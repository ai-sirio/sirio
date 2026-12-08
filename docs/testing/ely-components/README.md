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
  (26 frames in each combination) are byte for byte equal. Every one of the 12 is explained below. No line reads
  `MASK WITHOUT EVIDENCE`.
- **End to end:** the five E2Es of the touched areas print their success lines on the final binaries.
- **Code:** product code is -1,500 / +592 lines, tests are -493 / +1,264, against the design's estimate of
  -1,250 / +215 for product code. See "Line counts".
- **Kept on purpose:** two surfaces that the design called for a swap (the Markdown sideways bar failed its keep rule;
  the chat transcript bar passed the rule and was kept on a review finding the rule did not cover), and four menus.
  Each has its evidence below.

## The tree and the binaries

The binaries below were built at `b397ecc4e`. `git diff --stat b397ecc4e..HEAD -- rust/` is empty (the commit after it,
`ea76806d9`, changed only the capture script, and this one changes only docs and the script's docstring), so they are
the binaries of the final product tree.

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

## Re-run

Build, copy out of `rust/target`, capture the before set twice and the after set once, compare. A capture of the 152
frames takes about 18 minutes (four combinations) and needs a free display; `:131` is arbitrary, the script refuses `:97` and your
own `$DISPLAY`. It runs the copy it is given and refuses a path inside `rust/target`.

```bash
cd rust && CARGO_BUILD_JOBS=4 flock ~/.cache/sirio-wt/.cargo.lock cargo build -p sirio -p sirio_control -p sirio_host --bin sirio --bin sirioctl --bin sirio-host
# copy target/debug/{sirio,sirioctl,sirio-host} to $HOME/.cache/st/ely-pixels/bin-after/ with COMMIT and SHA256SUMS
# bin-before/ is the same build of be9249dd1, taken before the first swap
cd .. && export TMPDIR=$HOME/.cache/st/theme-tmp P=$HOME/.cache/st/ely-pixels
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --capture $P/before-a --bin $P/bin-before/sirio --display :131
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --capture $P/before-b --bin $P/bin-before/sirio --display :131
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --capture $P/after --bin $P/bin-after/sirio --display :131
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --compare $P/before-a $P/before-b --mask-evidence $P/before-b
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --compare $P/before-a $P/after --mask-evidence $P/before-b
```

Each capture printed `THEME PIXELS CAPTURED (152 frames)` with no `UNSTABLE`, `FAIL` or `NOTE` line (the after capture
printed one `NOT REACHED`, the translucent settings card of macOS and Windows, as the before captures do). The compare of the
two before sets, which says whether the machine drifts, printed `THEME PIXELS MATCH (152 frames)`, with 14 masks (each a
clock) each differing in 4 of 4 frames between the two. The compare of the before set with the after set wrote
`comparison.txt` and the difference images under `$P/diff/`, and printed `THEME PIXELS DIFFER` (exit 1). The two files
`comparison-ab-t12.txt` and `comparison-ab-t12-evidence.txt` in `$P` are the two compares of the before sets.

The capture script is `Scripts/Tests/test-theme-pixels-e2e.py` of `ea76806d9` (the transcripts do not record its hash; see
Follow-ups). This commit changes only its module docstring (five lines of prose that still called the Changes and Preview
bars Sirio's own); the code did not move. `ea76806d9` added the two frames `sidebar-add-project-menu` and `sidebar-worktree-close-menu`, and a linked
worktree `other` in the menus world's repository, so that a card has the cross that opens the closure menu. Every frame of
the menus world shows that second card. The before sets were taken again with that script, so they are not the sets of
earlier runs. It is 152 frames: 38 in each combination.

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

`changes-diff` is the one frame that the design's list of expected differences did not name. It is expected all the same:
the swapped Changes bar is drawn at rest, and the 25 by 12 px box is that bar. Nothing else in the frame differs.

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
| 1-2 | Horizontal bars: the file view's Preview, the CI log, the scroll drag probe's pane 3, the Changes diff (unified, split left and right) | Swapped to Ely's `Scrollbar`. `horizontal_scroll.rs` is gone. The Changes bar scrolls through a small `DiffBarModel` | `changes-*`, `file-preview-sideways`. Each bar has a test that a press on its thumb, and a drag that wanders over the text, scroll and select nothing; each test goes red when the paint order is mutated. The CI log's bar has no pixel frame: its gpui test covers it, and the probe's pane 3 draws the same kind of bar |
| 3 | Markdown sideways bar (fences, tables) | **Kept** | `chat-sideways-*` match |
| 4 | Chat transcript bar | **Kept** | `chat-scrollbar-*` match |
| 5 | Sidebar fading bars | Swapped to `Scrollbar::auto()` | `sidebar-scrollbar-drag` matches (timing only); a gpui test and `test-sidebar-shell-e2e.sh` |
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
stayed at 0, and `test-scroll-drag-probe.sh` passed. The review of that swap then found what the rule did not cover.
Ely's list source jumps on an upward thumb drag across row boundaries: `bounds_for_item` is `None` above the top row, so
the offset inside the item falls to 0, and a drag up over tall replies moves the list to the wrong place. A test of the
upward drag failed on Ely's bar, so the bar went back to Sirio's `list_scrollbar` and stays.

Two gate tests in `rust/crates/sirio_ui/src/chat/mod.rs` pin it:
`dragging_the_transcript_thumb_to_the_end_lands_on_the_newest_row` and
`dragging_the_transcript_thumb_up_across_tall_replies_never_jumps_back`. The second one failed on Ely's bar at its step 4
(the list offset went to `{61, 0 px}` and then `{61, 65.6 px}`) and passes on the kept bar.

### Kept menus

- **The "+" new-tab menu** stays on Sirio's rows. Its `menuTerminal` rectangle, which `test-primary-rail-e2e.sh` reads, cannot
  be measured from a `MenuItem` in a running app, and its 113-line inline chat picker sits between its rows, where
  `MenuPanel` has no slot. It is hung by Ely's `layer`, as before.
- **The sidebar's context menu** stays: it carries an inline agent list between its rows.
- **The sidebar's New Chat menu** stays: its rows carry tinted agent marks, and Ely's `MenuItem` is one line and an icon name.
- **The bell's rows** stay Sirio's two-line entries. Only the placement moved to `layer`.
- **The chat's two context menus** were already `MenuPanel`. They only lost the dead closing branch of `Popup`.

How the menus are hung, so that rows and placement are not confused. Rows on Ely's `MenuPanel`: the view, add project, worktree
close and tab context menus. Hung by Ely's `layer`: the worktree close menu, the sidebar's context menu, the bell and the "+"
menu. Hung by Sirio's own `hang_below`, which stays with four callers: the view menu, the add project menu, the tab context
menu (in `main.rs`) and the New Chat menu.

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
- **Pick on press**: a row of a converted menu runs when the button goes down, not when it comes up.
- **Menus close at once**, with no 100 ms fade, and near the window's edge they shift to stay inside instead of opening the
  other way. A still frame cannot show either.

## Known behaviour differences

These change what a user sees or does and are not in the frames. The final review of the whole branch may still fix
some of them.

- **The sidebar's bar** flashes for about 1.2 s when its list reappears (switching Projects and Sessions, showing the
  sidebar again), because Ely's activity lives per element and frame. It vanishes at once, with no fade, when the pointer
  leaves its track after more than 1.22 s idle. A drag that is not the bar's (a card being reordered) no longer holds it up.
  Its hover zone is 12 px, not 14.
- **Ctrl+N and Ctrl+P** no longer move between the rows of the worktree picker (they were the old combobox's bindings).
- **Escape in the worktree picker** is now handled by a bubbling key handler behind the window's capture phase. It is low
  risk and was not run.
- **Ely's track takes presses in its bottom 12 px strip** of a surface that overflows sideways. That covers the last
  visible row, and the strip's corner covers the last 12 px of the vertical thumb. The vertical bars Sirio already drew with
  Ely had the same property on the right edge.
- **The Changes sideways drag** leaves the code about 108 px away from where Sirio's bar left it for the same 40 px drag
  (`changes-sideways-drag`). It is Ely's geometry, not a defect of the diff model: the thumb slid 27 px (Sirio's: 28 px),
  the track is 64 px of travel (Sirio's: 63 px), the content agrees with the thumb in both builds, and both bars lag the
  pointer by 12 to 13 px from the first steps of the harness's hold.

## The terminal guard

The converted menus pick on press and close at once, so the lone left release of that press landed on the terminal pane
under the menu. The pane then sent a Release report to a guest that had asked for mouse tracking, though the guest never
heard of the press. That breaks Sirio's own rule that a release follows its press. It was found by the review of the tab
context menu, and the fix is in `sirio_terminal`, not in the menu: `left_press_seen` is set by a press the pane saw,
consumed by the release, and cleared by a release outside the pane. A release the pane saw no press of is not the guest's.
It covers every cause: the pick-on-press menus over a terminal, and a drag that began elsewhere and ended over the pane.

Two tests in `rust/crates/sirio_terminal/src/lib.rs` pin it, each red before the guard:
`a_left_release_with_no_press_before_it_is_not_reported_to_the_guest` and
`a_press_released_outside_the_pane_does_not_pass_a_later_lone_release`. A first click, whose press and release both reach
the guest, is the positive control of the first one, so a guard that drops every release fails there. The fix round's recorded run of the
crate's suite under nextest: 146 passed, 1 skipped (not re-run for this page).

Two gaps remain. During the same lone gesture (a row press, then the pointer over the pane with the
button held) `on_link_hover_move` still sends motion reports with Left held to a 1002 or 1003 guest. And
`left_press_seen` means that the press reached the pane, not that the guest was told: Shift held at the press and let go
before the button, or tracking switched on in the middle of a gesture, still sends an unpaired Release. The first is
reached through the new pick-on-press path; the second already existed before this project.

## End to end

Each script ran on a copy of the final binaries (`--bin-dir`), one at a time, with `TMPDIR=$HOME/.cache/st/theme-tmp`,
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

The probe, the sidebar and the rail script need an Xvfb already running on their display, of the geometry above; a
wrapper started it and stopped it after each run (`Xvfb :132 -screen 0 1280x800x24`, `:133` at 1720x1000x24, `:134` at
1920x1200x24). The two chat scripts start their own. The scripts take the cargo lock themselves, so none was wrapped in
another `flock`.

| E2E | After, on `bin-after` | Baseline, on `bin-before` |
|---|---|---|
| `test-scroll-drag-probe.sh` (the three bars; the probe is `probe-after`) | `SCROLL DRAG PROBE OK (3 bars)` | `SCROLL DRAG PROBE OK (3 bars)` (on `probe-before`) |
| `test-sidebar-shell-e2e.sh` (the view menu's offsets, the bell's place) | `SIDEBAR SHELL E2E OK (default)`, 93 `OK` lines | `SIDEBAR SHELL E2E OK (default)`, 84 `OK` lines |
| `test-primary-rail-e2e.sh` (the "+" menu's `menuTerminal` rectangle) | `PRIMARY RAIL E2E OK`, 92 `OK` lines | `PRIMARY RAIL E2E OK`, 92 `OK` lines |
| `test-chat-message-actions-e2e.sh` (the transcript menu, rows at 18, 46 and 74 px; 11 scenarios) | `MESSAGE ACTIONS E2E OK (100 checks)` | `MESSAGE ACTIONS E2E OK (100 checks)` |
| `test-chat-richer-messages-e2e.sh` (all 10 scenarios, `headers` included) | `CHAT RICHER MESSAGES E2E OK (123 checks)` | `CHAT RICHER MESSAGES E2E OK (123 checks)` |

No log holds a `FAIL:` line, and the two chat scripts printed `mise config unchanged` with the same hash in both runs. Each
log names the SHA-256 of the binary it ran, which is the one in the tables above (the probe's log names the probe's).

The scripts are not the ones of the baselines. After the baselines, `test-scroll-drag-probe.sh` was changed for the
probe's pane 3 (Ely's bar, grabbed 9 px in), and `test-sidebar-shell-e2e.sh` gained the checks of the view menu's check
mark in its lead slot (the title menu is now captured in both views) and of the bell's card placement in a 420 px sidebar,
and had two comments updated for the bar's 320 ms fade. The comparison of success lines is therefore of the final scripts
on the final binary against the first scripts on the first binary. The probe's measurements (the lines that begin with
`bar`, `drag` and `appearance`) are the same text in both runs.

### Not run, and why

- `Scripts/Tests/test-surfaces-probe.sh` was **not run**: it executes the probe out of `rust/target`, which this project
  forbids. Its tab-menu frame is expected to change (the tab context menu is now Ely's `MenuPanel`); its own checks
  (at least 200 colours, the window's size) should hold.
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

`git diff --stat dc5f2b605..HEAD -- rust/crates`: 33 files changed, 1,860 insertions, 1,996 deletions. Split by rule, the
parts add up to those two totals (1,500 + 493 + 3 = 1,996 and 592 + 1,264 + 4 = 1,860).

| Part | Deleted | Added | Net |
|---|---|---|---|
| Product code (`sirio_ui`, `sirio_theme`, `sirio`, `sirio_terminal`) | 1,500 | 592 | -908 |
| Tests (and the helpers only tests use) | 493 | 1,264 | +771 |
| The two examples (`scroll_drag_probe`, `surfaces_probe`) | 3 | 4 | +1 |
| Design estimate, product code (its table's total) | 1,250 | 215 | -1,035 (the design says about -1,050; its rows add up to -1,227 / +215, net -1,012) |

How the lines were counted: a changed line is a test line when its file is a test file (under `tests/`, named
`*_tests.rs`, `tests.rs` or `testing.rs`, or declared as an out-of-line `#[cfg(test)] mod`) or when it lies inside a
`#[cfg(test)]` item (a module, a function, a field, a statement), found by brace matching on both sides of the diff. Every
other line of `rust/crates/**/src` is product. The counting script is not committed. No `#[test]`, `#[gpui::test]` or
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
