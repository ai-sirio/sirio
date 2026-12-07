# One colour source — evidence

Proof for the design in `docs/superpowers/specs/2026-12-06-theme-single-source-design.md`: the UI
crates stop reading bezel-theme's `Theme`, `ink` and `SyntaxPalette`, and no pixel changes. This
directory holds the part that is decided before any read moves: which Sirio token stands for each
bezel value the UI reads, proven in all 36 combinations (9 bases × dark/light × opaque/translucent), and, at the
end, where the before and after pixel frames are kept and how they are compared.

## Files

| File | Is |
|---|---|
| `mapping.tsv` | One row per bezel read: `read`, `sirio`, `kind`, `sites`, `status` |
| `mapping-proof.txt` | The output of the proof on `mapping.tsv`: one line per row, then one verdict line |
| `before/` | A fresh `theme_dump` of the tree before the change, all 9 bases (`sirio.tsv`, `ely.tsv`, `bezel.txt`, `theme.txt`). `theme_dump` no longer writes `bezel.txt`; the compare reports it as `removed` |
| `after/` | The same dump of the final tree, written on `8f2866236` and rewritten by the final review's rename of five Markdown code tokens (same values, five names, see below): `sirio.tsv`, `ely.tsv`, `theme.txt`, and no `bezel.txt` |
| `comparison.txt` | The value compare of `after/` with `before/`: `removed: bezel.txt`, the `added:` names and `THEME DUMPS MATCH` |

`rust/crates/sirio_ui/examples/theme_mapping.rs` was the proof, and it can run only at the branch commits from
`bc697aeb9` (the Sirio tokens exist) to `13f2d2cad` (the last one that still has it): the commit `8f2866236`,
`refactor: stop building and installing a bezel theme`, deleted it, because it evaluates the bezel `Theme` that the UI no
longer builds (`Theme::to_bezel_theme` and `Theme::syntax_palette` went with it). `mapping-proof.txt` is its recorded
output (`THEME MAPPING HOLDS (85 rows × 36 combinations, 0 pending)`, from `13f2d2cad`).

`main` is squash-merged, so those commits are not in its history. After the merge they stay reachable through the pull
request's ref, `refs/pull/<N>/head` (`<N>` is the number of the PR that merged this work):

```bash
git fetch origin refs/pull/<N>/head
git show 13f2d2cad:rust/crates/sirio_ui/examples/theme_mapping.rs
# or, from a hash that is no longer known: the parent of the commit that deleted the example (note the ^).
# The log starts at the fetched ref (FETCH_HEAD, right after the fetch): from HEAD it finds nothing once main
# has the squash commit, which never held the example
git show "$(git log FETCH_HEAD --diff-filter=D --format=%H -1 -- rust/crates/sirio_ui/examples/theme_mapping.rs)^:rust/crates/sirio_ui/examples/theme_mapping.rs"
```

To run the proof again, check `13f2d2cad` out (`git worktree add <dir> 13f2d2cad`) and run the proof command below from
there.

## Re-run

The proof, which writes `mapping-proof.txt`; it runs on `13f2d2cad`, not on a tree after the deletion (see above).
`pipefail` matters: without it a broken proof still ends in `tee`'s exit code, 0.

```bash
(set -o pipefail; cd rust && cargo run -p sirio_ui --example theme_mapping -- ../docs/testing/theme-single-source/mapping.tsv | tee ../docs/testing/theme-single-source/mapping-proof.txt)
```

**The next command overwrites `before/`**, the reference of the whole migration. Run it only on the tree before
the migration, and never to refresh the directory after a read has moved:

```bash
cd rust && cargo run -p sirio_ui --example theme_dump -- ../docs/testing/theme-single-source/before
```

`before/` was written on `0f01cf80e` with `theme_dump` unchanged. That command reproduces it only on the
tree before the migration: it is the reference the later dumps are compared with. It has 36 combinations: `sirio.tsv` has 36 distinct first columns and `bezel.txt` 36 `== <combination>`
headers.

The last line of the proof is `THEME MAPPING HOLDS (<rows> rows × 36 combinations, <p> pending)`, or
`THEME MAPPING BROKEN` after one `BROKEN` line per failing row and combination, and the process
exits non-zero. A table with no rows is broken too. At `13f2d2cad`: `THEME MAPPING HOLDS (85 rows × 36 combinations, 0 pending)`.

The value compare of a dump of the tree after (written into a directory of your own, never into `before/`) with
`before/`:

```bash
cd rust && cargo run -p sirio_ui --example theme_dump -- <after-dir>
python3 Scripts/theme/compare-theme-dumps.py docs/testing/theme-single-source/before <after-dir>
```

It prints `removed: bezel.txt` (the example no longer writes it), one `added: <name>` for each `sirio.*` token and
`Radii.*` field that `before/` lacks (14 tokens and 8 fields on this tree), and `THEME DUMPS MATCH`. Neither a
removed file nor an added name is a mismatch. A value present on both sides that differs, or a token or field that
went missing, is printed instead, and the script exits 1.

## How a row reads

This is how the proof read the table; the example that did is in history (see above).

- `read` is the bezel expression: `Theme.<field>`, `ink(α)` (the free function, which follows the
  appearance mirror), `Theme.ink(α)` (the method), a radius helper or constant, a spacing constant
  (`SPACE_XS`), `Theme.syntax.<field>` (the Markdown code palette) or `SyntaxPalette(file).<field>`
  (the file view's palette, as `Theme::syntax_palette()` returned it before the reads moved), or one of the two branches
  of the settings card's fill, `Theme.card_glass_bg()@opaque` and `Theme.card_glass_bg()@macos`. One read
  that paints different things at different sites has one row per meaning, each with its own `sirio` name
  and `sites`.
- `sirio` is the replacing Sirio expression: `ely.<token>`, `sirio.<token>`, `radii.<field>`,
  `spacing::XS` to `spacing::LG`, `ink(α)`, `settings_card_fill(false)` or `settings_card_fill(true)`,
  `markdown_code_syntax.<kind>` or `syntax_colors.<kind>`. A `new:` in front of a name says the token may
  not exist yet, for a row written before its token; it is stripped before the name is looked up, so a token
  that exists is compared whatever the prefix says, and no `new:` is left once a token is added.
- `sites` are the files that make the read, comma-separated, as paths under `rust/crates`.
- `kind` is `colour`, `radius` or `length`. Colours are compared as `round(c × 255)` per sRGB channel and
  for alpha, radii and lengths as the exact `f32`. A colour with alpha 0 still compares every channel. A
  row whose kind differs from what a side evaluates to fails: a length never matches a radius.
- `status` is `match` or `pending`. A Sirio name that resolves is compared whatever the status says.
  One that does not resolve is pending when the status is `pending` or the name started with `new:`, and
  a failure otherwise. A name in a namespace whose members are fixed is a failure when it is not one of them,
  pending or not: `ely.<token>` is checked against Ely's `Palette::NAMES`, `spacing::<step>` against its
  four steps, and `syntax_colors.<kind>` and `markdown_code_syntax.<kind>` against the 24 token kinds. So is a
  name in no namespace the proof knows. Only `sirio.<token>` and `radii.<field>` can be pending: a token
  that is yet to be added. A `read` name the example does not know is
  always a failure.
- A code-palette row is evaluated through the function the UI calls, `color(kind)`: on bezel's
  `SyntaxPalette` for the bezel side and on `sirio_ui::syntax_color::SyntaxColorsExt` for the Sirio side, for
  the kind a field is named after (`type_name` is `HighlightKind::TypeName`). An arm of either that returns
  the wrong field turns its rows red.

## What the run found

Starting from the candidates of the spec's section 3:

- `Theme.bg`, `border`, `element_hover`, `text_muted`, `text_faint`, `ring`, `success` and `danger`
  equal their candidate (`sirio.canvas`, `ely.border`, `ely.hover`, `ely.fg_muted`,
  `ely.fg_subtle`, `sirio.ring`, `ely.success`, `ely.danger`) in all 36 combinations.
- `Theme.input_bg` is `ely.sunken` only when opaque: in the 18 translucent combinations Ely's fades it.
  The same holds for `Theme.surface` against `ely.bg` and `Theme.surface_raised` against
  `ely.surface` (neither is read by the UI, so neither has a row). `input_bg` takes a new token,
  `sirio.field_fill`.
- `Theme.text` is `ely.fg` only for Argilla and Grafite (8 of 36 combinations); the other 7 bases
  differ. It takes three new tokens, because it paints three things: `sirio.title_text`, the text colour of the
  settings headings and row titles, `sirio.select_value_text`, the value on a select's closed face (the
  worktree picker's), and `sirio.turn_tick_active`, the fill of the active tick of the turn rail. They hold
  one value and are three tokens so that tuning one cannot move another.
- `Theme.solid` and `Theme.on_solid` are `sirio.solid` and `sirio.on_solid` for 7 bases and differ for
  Argilla and Grafite (8 combinations each). They paint the Fast-mode chip when it is on, and take
  `sirio.toggle_on_fill` and `sirio.toggle_on_label`.
- `Theme.card_glass_bg()` depends on the platform, which no other read does. bezel's `is_glass()` reads a
  frost alpha that `Theme::GLASS_ALPHA` sets to 0.80 on macOS and 1.0 elsewhere (`layout.rs:41`), and only
  bezel's own `Theme::install` changes it (`install.rs:26`, through the `pub(crate)` `set_frost`), which Sirio
  does not call: it installs through `install_custom`. So the settings card paints `surface` on Linux and
  Windows, and on macOS `surface` at alpha 0.40 in every combination, translucent or not
  (`glass.rs:104-110`). The proof runs on any host, so it calls neither: `Theme.card_glass_bg()@opaque` writes
  the first branch out and `Theme.card_glass_bg()@macos` the second. The Sirio side is the frozen token
  `sirio.settings_card` (bezel's `surface`) and `Theme::settings_card_fill(frosted)`, which takes the decision
  as an argument: `settings_card_fill(false)` and `settings_card_fill(true)`. Its call site passes
  `cfg!(target_os = "macos")`.
- bezel's stored base radius is its default 8 px, because only `Theme::install` sets it. So
  `panel_radius()` is 10, `button_radius()` and `BASE_RADIUS` 8, `control_radius()` 6,
  `surface_radius()` 12 and `BASE_RADIUS*0.5` 4. A Sirio radius is reused only when its meaning matches as
  well as its value. `radii.control` (6 px) is the one that does: `control_radius()` has one site, the
  skeleton rows of a loading list, and Sirio draws its list rows with `control`. A radius that shares a
  value with `chip`, `code_block`, `toast` or `user_pill` does not share its meaning (a settings card is
  not the chat user pill), so each takes its own field, one per thing it rounds: `BASE_RADIUS` is
  `radii.settings_controls_card` in `controls.rs` and `radii.modal_sheet` in `modal.rs`, `panel_radius()` is
  `radii.launcher_tile`, `radii.agent_tile` and `radii.tool_run_box`, `button_radius()` is
  `radii.select_trigger`, `surface_radius()` is `radii.settings_card` and `BASE_RADIUS*0.5` is
  `radii.titlebar_button`.
- The four spacing steps are lengths: `SPACE_XS/SM/MD/LG` are 4, 8, 12 and 16 px, one
  row each, `spacing::XS` to `spacing::LG` on the Sirio side.
- The file view's palette rows read `Theme::syntax_palette()` on the bezel side, which is what the file view
  read before the reads moved, and `Theme::syntax_colors()` on the Sirio side, written separately from it so that the rows
  compare two bodies.
- The Markdown code palette is not bezel's constructors fed with Sirio tokens, as the first plan had it.
  bezel builds it from three literals (`palettes.rs`: a grey for the text, one for the comment, a red), then
  `Brand::apply` tints every grey slot with the base colour, and the grey ladders of Neutral, Onice, Argilla and
  Grafite never touch it. So `syntax.variable` is `Theme.text` in 14 of the 18 base-and-appearance pairs and
  not for Argilla and Grafite, and the light red is not `Theme.danger`. The four hues and the red do not move with
  the base colour, so they are one value per appearance; the text and the
  comment have 8 values across the 9 bases (Neutral and Onice coincide). All seven are frozen in `presets.rs`
  (`sirio.markdown_code_text`, `markdown_code_comment`, and the five named for the kinds they paint:
  `markdown_code_keyword_function`, `markdown_code_special_escape`, `markdown_code_string_constant`,
  `markdown_code_literal_type`, `markdown_code_invalid`; bezel's local names for them were after their hue, which is
  not a name for what a token paints, so the final review renamed them, and the dump was regenerated: the old and the
  new `after/sirio.tsv` differ only in those five names (180 rows: 5 tokens × 36 combinations), no value; `mapping.tsv` and `mapping-proof.txt` name the
  24 kinds, never these tokens, so they stay as they were), and `Theme::markdown_code_syntax()`
  assigns them to the 24 kinds as bezel's `SyntaxPalette::dark` and `light` do. The 24 rows prove the result.
- The `ink` rows compare `Theme::ink` with bezel's `ink`, which follows each combination's appearance
  through the mirror, and with its method.

## Not in the table

- Fonts and installation (`to_bezel_theme`, `install_into_bezel`, the `try_global::<bezel_theme::Theme>`
  guards, `lock_appearance`, `current_appearance`). All of it is deleted: no draw site reads a bezel font.
- The tests whose subject is bezel's installation (`conformance.rs`, `chat/ely_tests.rs`, `ely.rs`): deleted with
  the installers, the Ely halves of the ones that also checked Ely kept. `conformance.rs` held that one test and
  125 lines of prose: a note on a retired measurement suite, a ledger of where sizes depart from the waku frames
  (partly out of date, as the tab strip it gives as 32 px is 31 px in the tree, and its baseline, `docs/linux-rewrite/`,
  is not in the tree) and a note that the headless text system of `#[gpui::test]` returns one advance for every glyph
  (measured on bezel-gpui in 2026-08, not since). The final review removed the module and did not move the prose,
  because no `docs/agents/architecture/*.md` file concerns UI tests or size baselines; it stays at
  `git show cc565fe58:rust/crates/sirio_ui/src/conformance.rs`.
- `sirio_theme`'s own uses of bezel (its spacing constants among them): they went with the removal of the
  ladders, not with the UI's reads.

## Pixel proof

`Scripts/Tests/test-theme-pixels-e2e.py` drives the surfaces of the spec's section 8.3 in real, isolated
debug Sirios (the chat E2E harness's `World`, a private Xvfb with Mesa's lavapipe and
`SIRIO_REDUCED_MOTION=1`, where a frame repeats byte for byte) and writes one PNG per state. It is run on the
build before the change and on the build after, and `--compare` must print `THEME PIXELS MATCH`.
`docs/agents/e2e-tests.md` has its flags. The frames are not in the repository; they live under
`$HOME/.cache/st/theme-pixels/`:

| Path | Is |
|---|---|
| `bin-before/` | `sirio`, `sirioctl`, `sirio-host` copied out of `rust/target/debug`, `COMMIT`, `SHA256SUMS` |
| `before-a/`, `before-b/` | two captures of that copy: `<base>-<appearance>/<state>.png` (108 frames each), `transcript.log`, `logs/` |
| `before-a-vs-before-b.txt` | the compare of the two with the masks and their evidence: `THEME PIXELS MATCH (108 frames)`, then `comparison.txt` (13 masks, each with the frames where its region differs) |
| `before-a-vs-before-b-unmasked.txt` | the same compare with `--no-masks`: 40 differing frames, every one of them a frame with a mask |
| `mutations/` | `mutate-compare.sh` and its `output.txt` (fifteen cases of the compare on full copies of `before-a`), `partial-run-check.sh` and its `partial-run-output.txt` (a partial capture leaves the rest of a set alone) |

`bin-before/` is `98374a750c507bee807a54d4a5abaef0bc778865` built from `rust/` with
`CARGO_BUILD_JOBS=4 flock ~/.cache/sirio-wt/.cargo.lock cargo build -p sirio -p sirio_control -p sirio_host --bin sirio --bin sirioctl --bin sirio-host`
(`sirio-host` too, because the app looks for it beside its own executable). SHA-256 of the three, which the
header of each `transcript.log` repeats:

```
e3d6717488765f2af75f872ebe2119867b9f2f6742d34b9e94a4e901852e846d  sirio
26c6a39edc4f60a5724b387a2efa1dbf222f78fe050d373aba5d1b3e128ca31d  sirioctl
1725a1e1b607f2182e3746cd4c55ffee0a362fd2ceef61c10e8edcd2219e9a36  sirio-host
```

### The frames

Four combinations: Argilla (its own text ladder) and Notte (none), each dark and light, written into the
world's database before launch (`appearance.theme`, `appearance.baseColor`). Twenty-seven frames each, taken in
ten worlds (the script's `WORLD_FRAMES` declares them, `--compare` expects exactly that list on both sides, and a
capture fails when a world takes another list):

| Spec 8.3 surface | Frames (world) |
|---|---|
| the composer's chips | `chat-composer`, `chat-fast-on` (the Fast chip on), `chat-chip-hover` (chat) |
| a tool-call card | `chat-tool-call`, `chat-thought-open` (toolcall) |
| the titlebar | `titlebar-button-hover` (chat), and the top row of every frame |
| the pane launcher | the Primary half of every chat frame (the Terminal and Chat tiles) |
| a modal | `modal-close-pane` (terminal): Sirio's own close confirmation, the modal sheet of `modal.rs` |
| the worktree combobox | `worktree-picker`, `worktree-picker-open` (picker) |
| a loading state | `history-loading` (history: the History view while its `git log` is held by a shim) |
| the terminal scrollbar | `terminal-scrollbar`, `terminal-scrollbar-hover`, `terminal-scrollbar-drag` (terminal) |
| the transcript scrollbar and turn rail | `chat-transcript`, `chat-turn-rail`, `chat-scrollbar-hover`, `chat-scrollbar-drag` (transcript) |
| a Markdown code block and its sideways bar | `chat-markdown-code`, `chat-sideways-hover`, `chat-sideways-drag` (markdown) |
| the file view with highlighted code | `file-view-code` (files; Rust) |
| the settings pages | `settings-agents`, `settings-language-servers`, `settings-git-hosting` (settings) |
| beyond the list: a diff and its sideways bar | `changes-diff`, `changes-sideways-hover`, `changes-sideways-drag` (changes) |

The modal is Sirio's own: `ctrl+alt+w` on a terminal holds the close of its pane for confirmation
(`request_close_focused_pane`, drawn by `render_pane_close_confirm` through `render_modal`). Closing a tab from the
tab bar, which an earlier version of this driver did, goes to `window.prompt`; on X11 that returns nothing and gpui
draws its fallback card in white and grey of its own, which no theme moves. The run checks that the card follows the
theme: the inside of the card (930, 440, 340, 120) must differ between the light and the dark combination of each
base (`OK: the card of modal-close-pane differs between ...` in `transcript.log`), which the fallback card would not.

The thumbs of the scroll bars have these looks in the frames (read from the PNGs of the Argilla dark set): the
transcript's at rest, hovered and dragged are three different inks (81, 108 and 121 on the grey scale); the
terminal's too (76, 103, 116); the sideways bars of a code block and of a diff are at rest and hovered
(`horizontal_scroll` has no drag ink, so a drag frame shows the moved thumb at its rest ink).

The scratch directory has a fixed name (`$TMPDIR/theme-pixels-run`, `$TMPDIR` being `$HOME/.cache/st/theme-tmp`)
because the status bar shows the worktree's path: run the before and the after captures with the same `TMPDIR`.
The Agents page reads the ACP registry from the network, so each world gets a pinned `registry.json`. Every
step that changes something is checked: the frame must differ from the one before it inside the region the step
touched, so a click that did nothing fails the run. The file view's frame waits for the rust-analyzer toast of
this machine ("rust-analyzer did not start") to be on screen, since it is part of the frame. Nothing is skipped
silently: the one surface this machine cannot show is printed, in the transcript of every capture, as
`NOT REACHED: the translucent settings card of macOS and Windows`: the window is opaque on Linux, and the spec's
translucency ruling covers it with the value dumps.

### What differs between two runs of one binary

`--compare` is exact: 8-bit RGBA, no tolerance, outside the named `MASKS` at the top of the script. A frame
missing on either side, off the script's list or of another size is a difference. Two regions change by
themselves and are the only masks (13 rectangles):

- the time between chat turns (`22:25`), 44×13 px at x=1518, 12 rectangles in the nine chat frames that show it;
- the header of the Agents page: its `Refreshed HH:MM:SS` label changes width with its digits and moves the search
  box beside it by a few pixels (345×34 px at (1150, 92)).

A mask stays only with evidence: two captures of one binary, kept on disk, in which its region differs. The compare
takes that second capture as `--mask-evidence BEFORE2` and writes, for every mask, `evidence: differs in 4 of 4 frames` in
`comparison.txt`; a mask whose region differs in none is a difference (`MASK WITHOUT EVIDENCE`).
`before-a-vs-before-b.txt` is that run on the final pair, and `before-a-vs-before-b-unmasked.txt` the raw
difference (40 frames: the nine chat frames and `settings-agents` of each combination), which the masked compare
matches, and that shows that every difference lies inside a mask. The label `text_muted.opacity(0.65)` of `Refreshed`
is under a mask, so no frame proves that one read; the token itself (`text_muted`) is in the mapping proof.

Two regions varied in earlier captures (which were not kept) and not in the final pair, so they have no mask. If the after capture
differs in one of them and nowhere else, the difference is this variance: re-capture the after build.

- the duration on the tool-call card, `0 ms` or `1 ms` (the run measures it): the label near x=1831 to 1877, y=345 to
  354 of `chat-tool-call` and `chat-thought-open`;
- the wrap of the description under the Agents title, which follows the width of the header beside it: x=840 to 1152,
  y=124 to 190 of `settings-agents`.

Two things are arranged so that the frames repeat:

- The transcript's scrollbar thumb is sized from estimates for the rows it has not measured. The run scrolls the
  transcript to its top and back to its end (`surface.chat.transcript scrollBy`) after every reply and after the
  thought opens, which draws every row once. The thumb is then the same in every run, so it is not masked.
- A message header reads `just now` for 45 seconds and `1 minute ago` after, and the clock does not stop for a
  capture. The chat is split in four worlds (the composer with no message, the Markdown reply, the transcript with
  its rail and bar, the tool call and its thought), each a fresh Sirio, so that every frame is taken within seconds of
  the first message of its world, and `Ctx.frame` refuses a frame when the oldest message sent in its world is older than
  35 s: a machine too slow for the capture fails it instead of capturing a flipped label. The transcript of a capture
  records when each message was sent (`SENT:`) and when each frame was taken (`FRAME: ... at`, seconds since the
  epoch). Over the eight chat worlds of the two final captures the oldest message of a world, at the frame, was
  17.9 s old at most in the Markdown world, 27.5 s in the transcript world (at `chat-scrollbar-drag`) and 12.5 s in the
  tool-call world, counting a message whether or not its header is on screen.

### Re-run after the change

```bash
cd rust && CARGO_BUILD_JOBS=4 flock ~/.cache/sirio-wt/.cargo.lock cargo build -p sirio -p sirio_control -p sirio_host --bin sirio --bin sirioctl --bin sirio-host
mkdir -p $HOME/.cache/st/theme-pixels/bin-after && cp target/debug/sirio target/debug/sirioctl target/debug/sirio-host $HOME/.cache/st/theme-pixels/bin-after/
cd .. && TMPDIR=$HOME/.cache/st/theme-tmp python3 -I Scripts/Tests/test-theme-pixels-e2e.py --capture $HOME/.cache/st/theme-pixels/after --bin $HOME/.cache/st/theme-pixels/bin-after/sirio
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --compare $HOME/.cache/st/theme-pixels/before-a $HOME/.cache/st/theme-pixels/after --mask-evidence $HOME/.cache/st/theme-pixels/before-b
```

`--bin` is required and a path inside `rust/target` is refused: the capture runs the copy. A capture takes about 13
minutes (four combinations, 1597 s for the two final ones) and needs the display `:91` free. `--compare` writes
`comparison.txt` and `diff/` next to the `after` directory, which is `$HOME/.cache/st/theme-pixels/`: that overwrites the
copy of the before-a-versus-before-b compare there, which is why `before-a-vs-before-b.txt` is kept apart (it
replaces only a `comparison.txt` it wrote, and only a `diff/` it marked, and refuses any other). A capture with
`--only` or `--worlds` removes and writes only its own frames and `transcript-partial.log`. The capture needs a debug
build (the transcript verbs are debug-only), `Xvfb`, `xdotool`, ImageMagick, `git` and Mesa's lavapipe. The before frames
hold the rust-analyzer toast of this machine and the paths of its scratch directory: capture the after frames on the same
machine.

## Result

The tree after is `8f2866236`, run on 2026-12-07 on the machine that took the before frames. Every verdict line below is
the output of the command beside it; the frames and logs stay under `$HOME/.cache/st/` (not in the repository).

### Value proof

`cd rust && cargo run -p sirio_ui --example theme_dump -- ../docs/testing/theme-single-source/after` wrote `after/`
(`THEME DUMP OK`), and `python3 Scripts/theme/compare-theme-dumps.py docs/testing/theme-single-source/before
docs/testing/theme-single-source/after` wrote `comparison.txt`: `removed: bezel.txt`, 22 `added:` names (8 `Radii.*`
fields and 14 `sirio.*` tokens), and the verdict

```
THEME DUMPS MATCH
```

The 18 translucent combinations, which no Linux frame can show, are proved by this dump and by the mapping proof (all 36
combinations).

### Pixel proof

```bash
cd rust && CARGO_BUILD_JOBS=4 flock ~/.cache/sirio-wt/.cargo.lock cargo build -p sirio -p sirio_control -p sirio_host --bin sirio --bin sirioctl --bin sirio-host
# copied to $HOME/.cache/st/theme-pixels/bin-after/ with COMMIT (8f2866236cd1712ef6b80ba07b7da1c7caa68137) and SHA256SUMS
cd .. && export TMPDIR=$HOME/.cache/st/theme-tmp P=$HOME/.cache/st/theme-pixels
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --capture $P/before-c --bin $P/bin-before/sirio
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --compare $P/before-a $P/before-c --mask-evidence $P/before-b
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --capture $P/after --bin $P/bin-after/sirio
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --compare $P/before-a $P/after --mask-evidence $P/before-b
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --compare $P/before-c $P/after --mask-evidence $P/before-b
```

`sirio` of `bin-after/` is `56d8d30158c2f34056ac11c7bac658e529eccbf59567ca5c008abefcaeda17aa`; `sirioctl` and
`sirio-host` have the SHA-256 of `bin-before/` (nothing they build from changed).

| Compare | Verdict | Kept at (`$HOME/.cache/st/theme-pixels/`) |
|---|---|---|
| `before-a` against `before-c`, a third capture of the before binary taken right before the after capture (does the machine drift?) | `THEME PIXELS MATCH (108 frames)` | `before-c/`, `before-a-vs-before-c.txt` |
| **`before-a` against `after`** | **`THEME PIXELS MATCH (108 frames)`** | `after/`, `before-a-vs-after.txt` |
| `before-c` against `after` | `THEME PIXELS MATCH (108 frames)` | `before-c-vs-after.txt` |

`before-c` matches `before-a`, so the machine did not drift between the two sets (the frames hold its Mesa lavapipe build,
its language servers and its prompt), and `after` against `before-a` is the verdict. Each compare used the same 13 masks as
`before-a-vs-before-b.txt`, each with its evidence (`differs in 4 of 4 frames`). The capture of `after` printed one
`NOT REACHED` (the translucent settings card of macOS and Windows, as the before captures do), no `UNSTABLE`, and 108
frames. The two regions this README names as variance without a mask (the tool-call card's duration and the Agents
description's wrap) did not differ, so no capture was repeated and no mask was added.

The compare is masked, so a raw check says how much the masks hide: 68 of the 108 `after` frames are byte-identical to
`before-a`, and the 40 that are not are the nine chat frames and `settings-agents` of each combination, exactly the 40 that
`before-a-vs-before-b-unmasked.txt` lists as differing between two captures of the before binary. Every difference lies
under a mask, and every mask is a clock.

### Neighbour E2Es

All with `TMPDIR=$HOME/.cache/st/theme-tmp`, in a private Xvfb (`:92` that the runner started, or the script's own `--xvfb`,
which took `:90`; never `:97`). Logs and artifacts are under `$HOME/.cache/st/theme-neighbours/`.

Each script builds the `sirio` it runs with its own `cargo build` line, from the final tree, so these are not the
binary the pixel proof ran: `bin-after/sirio` (`56d8d301…`) was built before the doc comment of `base_color.rs` that
this commit changes, and the scripts' `-p` sets differ from the one that built it. The two strict font runs ran
`975dd88c…` (the Ely chat UI E2E builds with the same line, and ran before the editor E2E); the build at the start of the
editor E2E (its mtime on `rust/target/debug/sirio` is 04:14) replaced it with `5f3a0970…`, which the two scratch font
runs printed as `binary sha256`. The code behind all three is the same tree.

| E2E | Command (flags) | Result |
|---|---|---|
| Ely chat UI | `Scripts/Tests/test-ely-chat-ui-e2e.py --display :92 --out-dir …/ely-chat` (framed, with the identity lane) | `ELY CHAT UI E2E OK` |
| Editor | `Scripts/Tests/test-editor-e2e.sh --xvfb --out-dir …/editor` (the whole suite, so `context_rows` runs: `PASS context_rows`) | `EDITOR E2E OK (47 scenarios, appearance dark, state-only 0)` |
| Settings pages | `Scripts/Tests/test-surfaces-probe.sh --xvfb --out-dir …/surfaces` (the one entry of `docs/agents/e2e-tests.md` that draws the eight Settings pages and Git Hosting; the pixel driver frames Agents, Language Servers and Git Hosting too, and the font setting E2E drives Appearance) | `SURFACES PROBE OK (34 frames, 3 gaps)` (the three gaps are states the probe cannot reach and says so) |
| Scroll bars (not in the brief; `Theme::ink` moved) | `Scripts/Tests/test-scroll-drag-probe.sh --xvfb` | `SCROLL DRAG PROBE OK (3 bars)` |
| Markdown code and its sideways bar (not in the brief) | `Scripts/Tests/test-markdown-scroll-probe.sh --xvfb` | `MARKDOWN SCROLL PROBE OK` |
| Font setting | `Scripts/Tests/test-font-setting-e2e.sh --display :92 --appearance dark` and `light` | first run **failed, in both** (below); after the final review's fix of the script: `FONT SETTING E2E OK (dark)` and `FONT SETTING E2E OK (light)` |

The font setting E2E failed at step 3 on its first run, in both appearances on the final tree and in dark on the before
binary (`bin-before/sirio`, `e3d67174…`; the script given its `sirio` and `sirioctl` through `CARGO_TARGET_DIR` and a
`cargo` that builds nothing; light was not run with it): `FAIL: step 3: choosing atkinson twice draws the same chat
reply: the crops chat-atkinson-again and chat-atkinson differ`. The two crops differed in one 83×14 px box at (141, 66) of
the chat reply: the message header's time, `just now` in the first crop and `2 minutes ago` in the second, taken minutes
later in the same run (the header reads `just now` for 45 s, as the pixel driver's notes above say).

The cause was the script's, not this change's. `chat_crop` started 110 px below the secondary pane's content top, which
put the reply's header row inside the crop (65 to 79 px into it, in all seven pairs), while its comment said the crop left
the clock line out. The clock it had in mind, the absolute time under the reply, is below the crop's end; the header's
relative time was not. The check compared two frames taken minutes apart, so it failed whenever the header showed a time,
on any build.

It is fixed in the script by narrowing the crop, with no tolerance and no mask: `chat_crop` now starts 194 px below the
pane's content top, between the header row and the first line of prose (200 px or more), and ends where it ended. Run
again on the current build (`sirio` `773ce5e6…`, built from the Rust sources of the final tree; the commits after that
build touch only scripts and docs) with `TMPDIR=$HOME/.cache/st/theme-tmp` and a private Xvfb `:93`:
`Scripts/Tests/test-font-setting-e2e.sh --display :93 --appearance dark --out-dir …/font-dark` ended
`FONT SETTING E2E OK (dark)`, and the same with `--appearance light` ended `FONT SETTING E2E OK (light)`, each with
`rows: 365 ok, 23 limit, 2 skip` (the 363 ok rows of the earlier scratch runs, of a copy of the script with that one line commented
out, plus its two comparisons, `choosing atkinson twice` and `choosing plex twice draws the same chat reply`, both `ok` in each). The
runs are kept under `$HOME/.cache/st/theme-final/font-dark` and `font-light` (`transcript.log`, `measurements.tsv`,
`crops/`, `frames/`).

### The bezel check

`rg -l bezel_theme rust/crates` lists `rust/crates/sirio_syntax/Cargo.toml` and `rust/crates/sirio_syntax/src/lib.rs` and
nothing else. Three more files name `bezel-theme` in the licence line of code ported from it
(`sirio_theme/src/appearance_mode.rs`, `sirio_theme/src/syntax_colors.rs`, `sirio_ui/src/syntax_color.rs`): an attribution,
not a dependency.
