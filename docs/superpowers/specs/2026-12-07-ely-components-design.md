# Ely components in place of sirio_ui's bezel ports

**Status:** approved by Enzo, 2026-12-07 15:59 (as written: Ely's `Page` not adopted). Project 3 of the bezel → Ely round of
2026-12-05 (project 1 merged as #860, project 2 as #861). Branch `feature/ely-components` from
`origin/main` dc5f2b605.

## Intent

Enzo, 2026-12-07: "meno codice nostro da mantenere". `sirio_ui` still carries code ported from
bezel-ui and bezel-motion whose role a vendored Ely component already fills. Every Ely sync
brings that component again, and Sirio keeps its own copy anyway. This project deletes the
copies.

The rule of 2026-10-25 ("Aspetto di Ely") applies: where the role is the same, the surface
takes Ely's look. Pixels change, so before/after captures go to Enzo.

## Goals

1. Delete Sirio's own code where vendored Ely has a component with the same role. This covers
   group 1 (same role) and, as far as Ely can carry it, group 2 (the worktree picker and the
   menus).
2. Leave Ely untouched: nothing under `rust/vendor/ely` is edited, and `LOCAL-CHANGES.md`
   gains no row.
3. Show every visible change in before/after captures. Frames that this work does not touch
   must stay pixel-identical.

## Non-goals

- **Group 3 stays Sirio's** (Enzo, 12:38). It covers:
  - the motion clock and the `Painter` lease, the hover `Fade` and `CubicBezier`;
  - `scroll::FollowState`;
  - the orbs, `bloom`/`settled_bloom` and the 3×3 `compact` spinner, with
    `loading::indeterminate` and `thinking_indicator`;
  - the settings rows and cards: `group_box`, `card_row`, `row_title`, `meta_line`,
    `status_dot`;
  - the sidebar's tree keys (`sidebar/tree_keys.rs`), moved here from group 2 by Enzo at
    15:39. Ely's `Tree` hard-codes its keys and has no slot for pills, so switching would
    add code and lose the ←/→ walk between pills.
- **The composer's caret pickers stay Sirio's** (Enzo, 15:39). These are the `/` and `@`
  pickers: `popup::Filter` and `hang_above_at`. Ely has no anchor above a point.
- **Menus that do not use `Popup` today are out of scope:**
  - the file tree context menu (`right_panel/files.rs`);
  - the tab-strip overflow (`main.rs`);
  - `file_view.rs:2331`;
  - the summarizer menu (`settings.rs:3720`);
  - the turn rail's hover card (`TurnPreview`).
- Nothing changes that is not listed under "What the user sees change".

## Anti-goals

- A swap that adds more Sirio lines than it removes.
- A swap that loses a behaviour Sirio owns. These are:
  - the chat's "at the newest row" rule (`chat/jump.rs:44`, project 1), which uses
    `list_scroll::sits_at_scroll_end`;
  - selectable chat text (`docs/agents/architecture/text-selection.md`);
  - the #376 WebView hide;
  - the sidebar's Escape chain and hover-card rule.
- Editing Ely to make a swap fit.

## Approaches

- **A: swap and delete, Ely untouched. Chosen** (proposed 12:38, confirmed by Enzo 15:39).
  Each surface uses Ely's component as it is. A Sirio adapter exists only for what Ely does not
  give, and only if the surface still comes out with fewer lines.
- **B: Ely components drawn to today's look.** Discarded. It keeps the styling code the goal
  wants gone, and it breaks the "Aspetto di Ely" rule.
- **C: teach vendored Ely first, then swap.** Discarded. Each Ely edit is a `LOCAL-CHANGES.md`
  row re-applied at every upstream sync, so the maintenance moves instead of going away.

## Facts the design rests on (read 2026-12-07)

- **Ely's `Scrollbar`** (`ely-core/src/layout/scroll.rs:119-310`):
  - It takes a `ScrollHandle`, a `ListState` or a `ScrollSource::Model`, on either axis.
  - Its track is `2 × scrollbar_thickness` wide, and it blocks presses under it
    (`block_mouse_except_scroll`).
  - The thumb is `fg` at 22% opacity, and 42% on hover. Its only selector is the fixed
    `scrollbar-thumb`.
  - `.auto()` fades after a 900 ms idle, over `motion::SLOW` (320 ms).
  - Sirio's vertical `scroll::bar` already wraps it under a selector of its own. So does
    `scroll::bar_fading`, kept mounted at presence 0.001, which means the sidebar's track
    already blocks presses today.
- **Ely's hosted menus keep their open state to themselves.**
  - Covers `DropdownMenu`, `ContextMenu`, `SearchableMenu` and `menu_under`.
  - `Open` is `pub(crate)` (`menus/menu.rs:78-97`), with no getter and no dismissal
    callback.
  - Sirio reads menu open state in these places:
    - the #376 obscure rule (`main.rs:22417-22428`: `tab_menu_open`,
      `tab_bar.is_menu_open()`, `primary_peek.is_open()`);
    - the sidebar's `hover_card_blocked` (`sidebar/mod.rs:3774`) and its capture-phase
      Escape (`sidebar/mod.rs:5317-5343`);
    - the chat's cancel (`chat/mod.rs:7716`) and `widget_slot.rs:783`;
    - `tab_menu_open` in about 8 places in `main.rs`.
- **Ely's `layer` + `MenuPanel`** (`menus/panel.rs`) leave the open state to the host.
  - `layer` hangs `Above`, `AboveEnd` or `At(point)`. It snaps the menu inside the window
    with an 8 px margin, and it does not flip.
  - `MenuPanel` rows run `on_click` on press.
  - `chat/controls.rs` (model, mode, effort, thinking) and `chat/menus.rs` (composer and
    transcript context menus) already work this way.
- **What is already Ely's:**
  - the thinking block's header (`ThinkingBlock`, `chat/transcript.rs:358`);
  - `loading::progress` (`ProgressBar`);
  - the jump-to-latest disc (`ScrollToBottomButton`, `chat/list_scroll.rs:73`).
- **The pixel tool** `Scripts/Tests/test-theme-pixels-e2e.py` compares two capture sets
  exactly (RGBA, named masks only) and writes `comparison.txt`. Its frames today:
  - chat composer and chips;
  - the markdown sideways bar (`chat-sideways-hover/-drag`);
  - the transcript bar (`chat-scrollbar-hover/-drag`);
  - `chat-thought-open`, `file-view-code`, the terminal bar;
  - the settings pages, `history-loading`;
  - `worktree-picker` and `worktree-picker-open`;
  - the Changes sideways bar.

  No frame shows a sidebar or tab menu, a settings empty state, or the sidebar's fading bar.

The recon behind these facts is in `.superpowers/brainstorm/2026-12-07-*.md` (local,
gitignored).

## The surfaces

Line figures are estimates of product code, tests excluded.

| # | Surface | Today | Becomes | − / + |
|---|---|---|---|---|
| 1 | Horizontal bars (file view, CI log, probe) | `horizontal_scroll.rs`, `scroll::horizontal_bar`, `HorizontalBarState` | `Scrollbar::new(id, &handle, Axis::Horizontal)` | −240 / +50 (with 2) |
| 2 | Changes diff bars (unified, split) | the same bar over custom offsets `unified_x`, `split_left_x` | `Scrollbar` over `ScrollSource::Model` with a small `ScrollModel` on the tab | (in 1) |
| 3 | Markdown sideways bar (fences, tables) | `sideways_bar`, `BarDrag`, `bar_geometry` in `markdown/sideways.rs` | `Scrollbar` over the `Held` handle; `Sideways`, `Held` and `restrict_scroll_to_axis` stay | −130 / +5 |
| 4 | Chat transcript bar | `ListScrollbarState`, `list_scrollbar` in `chat/list_scroll.rs` | `Scrollbar::new("chat-transcript", &list_state, Axis::Vertical)`; `sits_at_scroll_end` and the jump disc stay | −150 / +8 |
| 5 | Sidebar fading bars | `BarActivity`, `bar_fading` and their constants in `scroll.rs` | `Scrollbar::new(..).auto()` | −80 / +6 |
| 6 | Thinking block | header already Ely's; Sirio body; dead `thought_header_label` | dead code deleted; the body stays (see below) | −35 / 0 |
| 7 | Settings empty state | `scaffold::empty_state` | Ely `EmptyState` in a wrapper carrying the old selector | −34 / +6 |
| 8 | Settings page header | `page_header` with a count arm no caller uses | count arm deleted; Ely `Page` not adopted | −8 / 0 |
| 9 | Worktree picker | `combobox.rs` + the picker's render | `SearchableMenu` | −320 / +60 |
| 10 | Menus | `Popup` lifecycle with exit animation, `hang_below*`, hand-drawn rows | slim `Popup` (open state + trigger press), `layer`, `MenuPanel` where it saves lines | about −230 / +80 |

Total: about −1,250 / +215, net about −1,050 lines of product code. Tests whose subject is
deleted go too, which is extra. The first estimate (1,400–1,700) counted the thinking block,
the loaders and the menus' hosted path, which this design does not take (see below).

### 1–2. Horizontal bars

- `horizontal_scroll.rs` goes whole, and so do `scroll::horizontal_bar` and the
  `HorizontalBarState` fields in `file_view.rs`, `ci_log_tab.rs` and `changes.rs`.
- Each handle-backed bar becomes `Scrollbar::new(id, &handle, Axis::Horizontal)`, with
  `.presence(1.0)`, because today's bars are always shown. Next to it goes
  `scroll::request_frame_when_geometry_moves(handle, Axis::Horizontal)`, as `scroll::bar`
  does vertically. Ely draws nothing until the handle has a size.
- `changes.rs` scrolls its diff by its own offsets, not by a handle, so it gets a
  `ScrollModel` over the tab's state (`ely-core/src/layout/scroll/source.rs`).
- The probe in `probes.rs` moves to the same bar.
- These bars get no keep/swap gate (my call). Ely's track blocks presses on its strip along
  the bottom edge, as the vertical bars Sirio already draws with Ely do on the right edge. The
  surfaces under these bars (Preview, CI log, diff) are read-only text that scrolls clear of
  the strip.

### 3. Markdown sideways bar

- Only the bar goes: the constants, `BarDrag`, `bar_geometry` and `sideways_bar`.
- `Sideways` keeps the frame and the `Held` handle that survives culling, and it keeps
  `restrict_scroll_to_axis`. The bar becomes `Scrollbar::new(id, &held.handle,
  Axis::Horizontal)`.
- **Keep/swap rule, checked first.** A press that starts on the bar's track, and the drag after
  it, must move the bar and must not start a text selection in the fence or table under it. If
  either fails, `sideways_bar` stays, and this surface is reported as kept. A selection that
  starts in the text and ends over the track is ordinary selection, not a failure. A gpui test
  that simulates the press and the moves, or an E2E step, is the builder's choice.

### 4. Chat transcript bar

- `ListScrollbarState`, `list_scrollbar` and the two fields in `Chat` go.
- The bar becomes `Scrollbar::new("chat-transcript", &self.list_state, Axis::Vertical)` in a
  wrapper carrying the old selector, 28 px from the top as today.
- `sits_at_scroll_end` stays (`chat/jump.rs:44`), and so does `render_jump_to_latest`.
- Ely sizes the thumb from measured rows instead of gpui's `max_offset_for_scrollbar`. It
  holds the end only at the press, without freezing the content height through a drag.
- **Keep/swap rule, checked first**, on a long restored transcript. Three things must hold:
  - a drag to the bottom lands on the newest row, and follow-tail re-engages;
  - the jump disc's count stays at 0 there (project 1's rule);
  - `Scripts/Tests/test-scroll-drag-probe.sh` passes.

  If any of these fails, `list_scrollbar` stays.

### 5. Sidebar fading bars

- These go: `BarActivity`, `bar_fading`, `BAR_IDLE`, `BAR_FADE`, `fade_presence`,
  `REST_PRESENCE`, `BAR_HOVER_STRIP`, and the two fields in the sidebar.
- The two bars become `Scrollbar::new(..).auto()`.
- The test `a_fading_bar_is_absent_before_any_movement_and_after_the_fade` goes with its
  subject.

### 6. Thinking block

- The header is already Ely's `ThinkingBlock`.
- The body stays Sirio's: the 160 px well, the top fade, the `FollowState` pin and selectable
  text. Ely's default body is an unbounded `StreamingText` that cannot be selected, so taking
  it would lose behaviour Sirio owns.
- Only dead code goes: `thought_header_label` and its test `the_label_follows_the_state`,
  and `loading::thought_label` if that function was its only caller.

### 7–8. Settings

- `scaffold::empty_state` becomes Ely's `EmptyState::new(id, icon, title).body(hint)`. A
  wrapper `div` keeps the selector `settings-agents-empty`, which the tests use.
- `page_header` loses its count arm, because all three callers pass `None`. The page frame stays
  Sirio's: Ely's `Page` is not adopted (decided on approval).
- The rows and cards stay Sirio's (group 3).

### 9. Worktree picker

- `combobox.rs` goes.
- `WorktreePicker` renders `SearchableMenu::new("worktree-picker", <current worktree name>,
  menu)`. The label is rebuilt on each render, so the face shows the current choice.
- Each item's `on_click` captures its path and emits `WorktreePickerEvent::Selected(path)`
  through a `WeakEntity`. `main.rs` keeps its subscription unchanged.
- Nothing reads the picker's open state: it is not in the #376 rule, and only `combobox.rs`
  reads it, internally. So the hosted menu's hidden state costs nothing here.
- Tests:
  - `a_selection_reports_the_path_of_the_row_chosen` and
    `set_choices_rebuilds_only_when_the_list_changed` keep their subject.
  - `the_worktree_combobox_answers_its_keys_while_its_search_field_has_focus` pins Sirio's
    focus model, which goes away. It is rewritten to the behaviour that remains: typing
    filters, and Enter (press then release) picks. A gpui test can send the release, as Ely's
    own menu tests do (`ely-core/src/menus/tests/mod.rs:109-120`).

### 10. Menus

No menu moves to an Ely hosted menu, because their open state is hidden and Sirio reads it
(see the facts above). Every menu instead follows the pattern `chat/controls.rs` already uses:
Sirio owns whether the menu is open, and Ely draws it.

- **`Popup<T>` becomes an open-state holder.**
  - It keeps `open`, `close`, `get`, `open_mut`, `is_open`, and the trigger-press
    toggle (`note_trigger_press`/`take_press_was_open`). The toggle stays because a press on
    the trigger is also a press outside the menu: without it, the click that should close the
    menu opens it again.
  - These go: `begin_close`, `is_closing`, `closing_since`, `reap_popup`,
    `exit_progress`, `leaving`, `motion::MENU_OUT`/`menu_out`, and the closing plumbing
    at every site. `hang_above_at` loses its `closing` argument.
  - `primary_peek` keeps the slim `Popup` (it is not a menu, and only uses the open state).
  - Dismissal does not move. `Popup` has never handled an outside press or Escape: each site
    wires its own today (the sidebar's capture-phase Escape chain, `on_mouse_down_out` and
    the like), and keeps it.
- **Placement.**
  - `hang_below` gives way to `layer(id, Hang::At(point), ..)` at sites that already know
    their trigger's bounds.
  - `hang_below_end` stays only while the bell needs a right-aligned card under its button.
    If the bell's card has a fixed width, it moves to `Hang::At` and `hang_below_end` goes.
- **Rows.**
  - A site moves its rows to `MenuPanel` when its rows are plain menu items and the move saves
    lines.
  - Rows with Sirio-specific content stay on `menu_card`/`menu_row`. These are the bell's
    two-line entries and the New Chat menu's tinted agent marks: Ely's `MenuItem` has one line
    and an `IconName`, not a host mark.
  - The composer and transcript context menus are already `MenuPanel`. They only lose
    `Popup`'s dead closing branch.
- **`popup.rs` after the work** (about 483 → about 280 lines): the slim `Popup`, `Filter`,
  `hang_above_at`, `menu_card`, `menu_row`, `menu_label`, `divider`, `HANG_GAP`, and
  `hang_below_end` if the bell keeps it.
- **Sites:**
  - the sidebar's six menus (context, worktree close, add project, view, bell, New Chat);
  - the tab bar's "+" menu;
  - the tab context menu in `main.rs`, edited by hand only (no rustfmt on that file);
  - the chat's two context menus.
- **The worktree-close menu** opens from an "x" that is invisible until its row is hovered. It
  must be drawn from the sidebar's root, not inside the "x", or it vanishes with the hover.
  This is already the case today.

## What the user sees change

**Worktree picker** (accepted by Enzo, 15:39):
- the face is Ely's button with a chevron, showing the current worktree;
- matching is fuzzy, with the matched letters highlighted;
- the arrows move focus to the rows, and typing returns it to the field;
- Enter picks on release;
- nothing replaces "No matches";
- the width is Ely's (a minimum only) instead of 280 px;
- near the bottom, the menu opens above.

**Menus:**
- they close at once, with no 100 ms fade (accepted 15:39);
- near the window's edge they shift to stay inside, instead of opening the other way;
- where rows move to `MenuPanel`, they pick on press, the hovered or key-marked row is
  Ely's, and the sidebar's view menu shows Ely's check icon.

**Scroll bars** (horizontal, sideways, transcript, sidebar):
- Ely's thumb and track: `fg` at 22% and 42% on hover, a track twice the theme's thickness;
- the transcript thumb is sized from the measured rows;
- the sidebar bar fades over 320 ms instead of 300 ms, and it counts the pointer as on the bar
  across the whole track, not a 14 px strip.

**Settings empty state:** the icon sits on a soft disc, with Ely's spacing.

**Unchanged:** the thinking block, the loaders, settings rows and cards, the sidebar keys and
the caret pickers.

## Proof

1. **Captures, as the first task.**
   - `test-theme-pixels-e2e.py` gets frames for what it lacks:
     - the sidebar context, view, bell and New Chat menus;
     - the tab bar "+" menu and the tab context menu;
     - the Agents settings page's empty state;
     - the sidebar's bar while scrolling;
     - the CI log's or the file view's horizontal bar, if `file-view-code` does not show
       one.
   - It then captures BEFORE with a build of dc5f2b605.
   - New frames are taken at rest: a menu fully open and still, a bar held by its drag as the
     existing `-drag` frames are, never mid-fade. BEFORE is captured twice, so the script's
     `--mask-evidence` can prove each mask hides something that changes by itself.
   - After the work, AFTER is captured and `--compare BEFORE AFTER` runs.
     - Each frame of a surface that was swapped must DIFFER.
     - A surface kept by its keep/swap rule, or a menu site left on Sirio's rows by the
       net-negative rule, is listed as kept, and its frames must MATCH. A closed menu's
       missing exit does not show in a still frame.
     - Every other frame must MATCH exactly.
     - A frame that matches where it should differ means its surface was not reached, and
       is a failure.
   - Both sets and `comparison.txt` go to Enzo as the before/after.
2. **The keep/swap checks of surfaces 3 and 4** run before those swaps, and their outcome is
   recorded.
3. **The E2Es of the touched areas run**, each ending in its usual artifact:
   - `test-scroll-drag-probe.sh`;
   - `test-sidebar-shell-e2e.sh` (the view menu offsets);
   - `test-primary-rail-e2e.sh` (the `menuTerminal` rectangle of the "+" menu);
   - `chat_message_actions_e2e.py` and `chat_richer_messages_e2e.py` (the transcript menu);
   - the project 1 `headers` scenario (the jump count).
4. **Unit tests follow the project's rule.**
   - A test whose subject is deleted goes with it. Examples: `horizontal_scroll.rs`'s
     `drawn_bar_hides_without_overflow_and_drag_clamps_to_end`, `scroll.rs`'s fading-bar
     test, `the_label_follows_the_state`.
   - A test of behaviour Sirio still owns is re-pointed to a selector Sirio sets (the
     wrappers) or to scroll offsets.
   - No new test re-proves Ely's thumb maths.
5. **`Scripts/ci.sh`** runs only when Enzo asks.

## Constraints

- No edit under `rust/vendor/ely`.
- No rustfmt on `rust/crates/sirio/src/main.rs`.
- **E2E runs:**
  - `TMPDIR=$HOME/.cache/st/theme-tmp`;
  - a private Xvfb display other than `:97`;
  - binaries copied out of `rust/target`, never run in place;
  - never `Scripts/visual-sweep.sh` or `Scripts/Tests/test-theme-sweep.sh`, which use the
    real HOME.
- **Housekeeping:**
  - a deleted bezel port drops its line from `THIRD_PARTY_NOTICES.md`;
  - `CLAUDE.md`'s sentence on "Sirio's own `motion`, `scroll`, `popup`, `combobox`
    and `settings::scaffold` modules" drops `combobox`.
- **Delivery:**
  - one branch and one PR, one task per surface;
  - `refactor:` commits, so the version does not move.

## Decided on approval

1. **Ely's `Page` for the settings pages: not adopted** (Enzo approved the design as written, 15:59).
   - Group 1 listed `page_header` → `Page`. Read closely, `Page` is a whole page frame,
     not a header: 40 px of side padding, a rule under the title, and gaps of 24–32 px.
   - Adopting it reframes all three settings pages, and the rows and cards inside stay Sirio's.
     It removes about 50 lines.
   - My proposal is to leave it out and delete only the dead count arm.

## Calls made in this document (Enzo to check)

- **Menus.** No menu moves to an Ely hosted menu, because their open state is hidden. All of
  them keep Sirio's state, and Ely draws them.
- **Kept on purpose:**
  - the thinking block's body (selection, cap, pin);
  - the orb loaders (`indeterminate`);
  - the bell's and New Chat's rows.
- **No keep/swap gate on surfaces 1–2.** They block presses on their strip, as the vertical
  bars already do.
- **The failure condition of the sideways check** (surface 3).
- **Captures.** BEFORE is taken twice, kept surfaces must MATCH, and frames are taken at
  rest.
- **`Page`** is not adopted (decided on approval, 1).

## Amendments from planning (2026-12-07)

- **Worktree picker label.** The picker is drawn only while no worktree is selected, and a pick selects one. So the face keeps today's text, "Select a worktree", rather than showing a current choice.
- **Settings Git Hosting.** The existing `settings-git-hosting` frame shows Git Hosting's empty state, since the isolated world has no forge host. It is expected to differ.
- **Sidebar fading bars.** The change is timing only (the bar is already Ely's thumb), so its still frame is expected to match. The tests and `test-sidebar-shell-e2e.sh` prove it instead.
- **Selectors and grab points.** Each Ely bar sits in a Sirio wrapper with a unique selector, because Ely's `scrollbar-thumb` is one selector shared by every thumb. The pixel script's grab points move to where both thumbs overlap.
- **Menu triggers.** Triggers record their press in gpui's capture phase, so a second press closes a menu that now closes at once.
- **E2E binaries.** The five E2E scripts this work runs gain `--bin-dir` and run copied binaries.

## Left to the builder

- **Per-site menu choices:** whether a site's rows move to `MenuPanel` (the net-negative
  rule), and whether the bell keeps `hang_below_end`.
- The shape of the `ScrollModel` for `changes.rs`.
- **Tests and frames:** how each re-pointed test finds its bar, the names of the new pixel
  frames, and how the E2E replaces the `menuTerminal` rectangle if the "+" menu's rows move to
  `MenuPanel`.
- The order of the tasks after the captures. The two keep/swap checks come before their swaps.

## Decided after the merge (2026-12-10)

The final review sent Enzo four product calls; he decided them after #862 merged, and `fix/ely-product-calls` carries the
outcomes. Where this document says otherwise above, these hold:

- **Surface 5 is undone.** The sidebar's bars are Sirio's `bar_fading` again (900 ms hold, 300 ms fade, held up by any
  drag and by the pointer on the bar), because Ely's `Scrollbar::auto` flashed the bar each time its list came back. Its
  hover strip now lies over Ely's track. The sidebar line of "What the user sees change" no longer holds.
- **Menus pick on click.** Every row and button of an Ely menu, `MenuPanel`'s and the ones Ely hosts, runs on the click,
  not the press; the press stays the menu's. The rows of Ely's forms option list (Select's, in the Font setting and the merge method) pick on the click too. Only
  Ely's pie menu, which Sirio does not draw, still runs on the press. A host's outside-press box must cover the whole panel, since it sees the
  press in the capture phase. "`MenuPanel` rows run `on_click` on press" and "they pick on press" above no longer hold.
- **The CI log clears Ely's track.** While it overflows sideways, the log ends with blank rows that cover the track, so its
  last row lies above it when scrolled to the end.
