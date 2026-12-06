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
| `before/` | A fresh `theme_dump` of the tree before the change, all 9 bases (`sirio.tsv`, `ely.tsv`, `bezel.txt`, `theme.txt`) |

`rust/crates/sirio_ui/examples/theme_mapping.rs` is the proof. It is deleted in Task 6 of the plan, the
output stays.

## Re-run

```bash
cd rust && cargo run -p sirio_ui --example theme_mapping -- ../docs/testing/theme-single-source/mapping.tsv | tee ../docs/testing/theme-single-source/mapping-proof.txt
cd rust && cargo run -p sirio_ui --example theme_dump -- ../docs/testing/theme-single-source/before
```

`before/` was written on `0f01cf80e` with `theme_dump` unchanged. That command reproduces it only on the
tree before the migration: it is the reference the later dumps are compared with, so do not regenerate it
after a read has moved. It has 36 combinations: `sirio.tsv` has 36 distinct first columns and `bezel.txt` 36 `== <combination>`
headers.

The last line of the proof is `THEME MAPPING HOLDS (<rows> rows × 36 combinations, <p> pending)`, or
`THEME MAPPING BROKEN` after one `BROKEN` line per failing row and combination, and the process
exits non-zero. On this tree: `THEME MAPPING HOLDS (84 rows × 36 combinations, 75 pending)`.

## How a row reads

- `read` is the bezel expression: `Theme.<field>`, `ink(α)` (the free function, which follows the
  appearance mirror), `Theme.ink(α)` (the method), a radius helper or constant, a spacing constant
  (`SPACE_XS`), `Theme.syntax.<field>` (the Markdown code palette) or `SyntaxPalette(file).<field>`
  (the file view's palette, as `Theme::syntax_palette()` returns it today). One read that paints different
  things at different sites has one row per meaning, each with its own `sirio` name and `sites`.
- `sirio` is the replacing Sirio expression, or `new:<name>` for a token that does not exist yet.
- `sites` are the files that make the read, comma-separated, as paths under `rust/crates`.
- `kind` is `colour`, `radius` or `length`. Colours are compared as `round(c × 255)` per sRGB channel and
  for alpha, radii and lengths as the exact `f32`. A colour with alpha 0 still compares every channel. A
  row whose kind differs from what a side evaluates to fails: a length never matches a radius.
- `status` is `match` or `pending`. A Sirio name that resolves is compared whatever the status says.
  One that does not resolve is pending when the status is `pending` or the name starts with `new:`, and
  a failure otherwise. A `read` name the example does not know is always a failure.

## What the run found

Starting from the candidates of the spec's section 3:

- `Theme.bg`, `border`, `element_hover`, `text_muted`, `text_faint`, `ring`, `success` and `danger`
  equal their candidate (`sirio.canvas`, `ely.border`, `ely.hover`, `ely.fg_muted`,
  `ely.fg_subtle`, `sirio.ring`, `ely.success`, `ely.danger`) in all 36 combinations.
- `Theme.input_bg` is `ely.sunken` only when opaque: in the 18 translucent combinations Ely's fades it.
  The same holds for `Theme.surface` against `ely.bg` and `Theme.surface_raised` against
  `ely.surface` (neither is read by the UI, so neither has a row). `input_bg` takes a new token.
- `Theme.text` is `ely.fg` only for Argilla and Grafite (8 of 36 combinations); the other 7 bases
  differ. It takes a new token, and two rows, because it paints two things: the text colour of the settings
  headings, row titles and select trigger, and the fill of the active tick of the turn rail.
- `Theme.solid` and `Theme.on_solid` are `sirio.solid` and `sirio.on_solid` for 7 bases and differ for
  Argilla and Grafite (8 combinations each). They paint the Fast-mode chip when it is on, and take new tokens.
- `Theme.card_glass_bg()` depends on the platform, which no other read does. bezel's `is_glass()` reads a
  frost alpha that `Theme::GLASS_ALPHA` sets to 0.80 on macOS and 1.0 elsewhere (`layout.rs:41`), and only
  bezel's own `Theme::install` changes it (`install.rs:26`, through the `pub(crate)` `set_frost`), which Sirio
  does not call: it installs through `install_custom`. So the proof, run on Linux, sees `surface` (equal to
  `sirio.dialog_surface` in all 36 combinations), while on macOS the settings card paints `surface` at alpha
  0.40 in every combination, translucent or not (`glass.rs:104-110`). Two rows carry the two branches:
  `Theme.card_glass_bg()` (as the running platform computes it) and `Theme.card_glass_bg()@macos` (the 0.40
  branch written out, because it cannot be called here). Both are `new:` rows.
- bezel's stored base radius is its default 8 px, because only `Theme::install` sets it. So
  `panel_radius()` is 10, `button_radius()` and `BASE_RADIUS` 8, `control_radius()` 6,
  `surface_radius()` 12 and `BASE_RADIUS*0.5` 4. A Sirio radius is reused only when its meaning matches as
  well as its value. `radii.control` (6 px) is the one that does: `control_radius()` has one site, the
  skeleton rows of a loading list, and Sirio draws its list rows with `control`. A radius that shares a
  value with `chip`, `code_block`, `toast` or `user_pill` does not share its meaning (a settings card is
  not the chat user pill), so each takes its own `new:` field, one per thing it rounds: `BASE_RADIUS` is
  the settings controls card in `controls.rs` and the modal sheet in `modal.rs`, `panel_radius()` the
  launcher tile, the agent tile and the tool-run box.
- The four spacing steps are lengths: `SPACE_XS/SM/MD/LG` are 4, 8, 12 and 16 px, one
  row each, `spacing::XS` to `spacing::LG` on the Sirio side, all pending.
- The file view's palette rows read `Theme::syntax_palette()` on the bezel side, which is what the file view
  reads today, and `syntax_colors.<field>` on the Sirio side. The Markdown code palette (bezel's branded
  `syntax`) waits for `markdown_code_syntax.<field>`. Both sets of 24 rows are pending.
- The `ink` rows wait for `Theme::ink`; their bezel side already follows each combination's appearance.

## Not in the table

- Fonts and installation (`to_bezel_theme`, `install_into_bezel`, the `try_global::<bezel_theme::Theme>`
  guards, `lock_appearance`, `current_appearance`).
- The tests whose subject is bezel's installation (`conformance.rs`, `chat/ely_tests.rs`, `ely.rs`).
- `sirio_theme`'s own uses of bezel (its spacing constants among them): they go with the removal of the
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
| `before-a-vs-before-b.txt` | the compare of the two with the masks: `THEME PIXELS MATCH (108 frames)`, then `comparison.txt` (24 masks) |
| `before-a-vs-before-b-unmasked.txt` | the same compare with `--no-masks`: 40 differing frames, all of them in the regions the masks name |
| `mutations/` | `mutate-compare.sh` and its `output.txt`: the compare on synthetic sets and on a real frame, eleven cases |

`bin-before/` is `98374a750c507bee807a54d4a5abaef0bc778865` built from `rust/` with
`CARGO_BUILD_JOBS=4 flock ~/.cache/sirio-wt/.cargo.lock cargo build -p sirio -p sirio_control -p sirio_host --bin sirio --bin sirioctl --bin sirio-host`
(`sirio-host` too, because the app looks for it beside its own executable). SHA-256 of the three:

```
e3d6717488765f2af75f872ebe2119867b9f2f6742d34b9e94a4e901852e846d  sirio
26c6a39edc4f60a5724b387a2efa1dbf222f78fe050d373aba5d1b3e128ca31d  sirioctl
1725a1e1b607f2182e3746cd4c55ffee0a362fd2ceef61c10e8edcd2219e9a36  sirio-host
```

### The frames

Four combinations: Argilla (its own text ladder) and Notte (none), each dark and light, written into the
world's database before launch (`appearance.theme`, `appearance.baseColor`). Twenty-seven frames each:

| Spec 8.3 surface | Frames |
|---|---|
| the composer's chips | `chat-composer`, `chat-fast-on` (the Fast chip on), `chat-chip-hover` |
| a tool-call card | `chat-tool-call`, `chat-thought-open` |
| the titlebar | `titlebar-button-hover`, and the top row of every frame |
| the pane launcher | the Primary half of every chat frame (the Terminal and Chat tiles) |
| a modal | `modal-close-dirty-tab` (closing a terminal tab that runs something) |
| the worktree combobox | `worktree-picker`, `worktree-picker-open` |
| a loading state | `history-loading` (the History view while its `git log` is held by a shim) |
| the terminal scrollbar | `terminal-scrollbar`, `terminal-scrollbar-hover`, `terminal-scrollbar-drag` |
| the transcript scrollbar and turn rail | `chat-transcript`, `chat-turn-rail`, `chat-scrollbar-hover`, `chat-scrollbar-drag` |
| a Markdown code block and its sideways bar | `chat-markdown-code`, `chat-sideways-hover`, `chat-sideways-drag` |
| the file view with highlighted code | `file-view-code` (Rust) |
| the settings pages | `settings-agents`, `settings-language-servers`, `settings-git-hosting` |
| beyond the list: a diff and its sideways bar | `changes-diff`, `changes-sideways-hover`, `changes-sideways-drag` |

The thumbs of the three scroll bars have these looks in the frames (read from the PNGs of the Argilla dark set):
the transcript's at rest, hovered and dragged are three different inks; the sideways bars of a code block and of a
diff are at rest and hovered (`horizontal_scroll` has no drag ink, so a drag frame shows the moved thumb at its
rest ink); the terminal's is at rest, hovered and dragged, three different inks.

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

`--compare` is exact: 8-bit RGBA, no tolerance, outside the named `MASKS` at the top of the script. A
frame on one side only, or of another size, is a difference. Three regions change by themselves, and they
are the only masks (24 rectangles):

- the time between chat turns (`21:04`), 44×13 px at x=1518, 20 rectangles in the nine chat frames that show it;
- the duration on the tool-call card (`0 ms`, `1 ms`: the run measures it), 68×13 px at x=1796, in the two frames
  that show the card. It differed in an earlier round (twelve frames, two combinations) and not in the final pair;
- the header of the Agents page: its `Refreshed HH:MM:SS` label changes width with its digits and moves the search
  box beside it by a few pixels (345×34 px at (1150, 92)), and the description under the title beside it can wrap
  one word differently (312×66 px at (840, 124); it did so once, in `notte-light` of an earlier pair, not in the final
  one). That description is `page_subtitle`, which the Language Servers and Git Hosting pages draw too, unmasked, so
  its read is still in `settings-language-servers` and `settings-git-hosting`.

`before-a-vs-before-b-unmasked.txt` is the proof that these change: with `--no-masks` it lists 40 differing
frames (the nine chat frames and `settings-agents` of the four combinations); the masked compare of the same two
sets matches, which is what shows that every one of those differences lies inside a mask. The label `text_muted.opacity(0.65)`
of `Refreshed` is under a mask, so no frame proves that one read; the token itself (`text_muted`) is in the mapping proof.

Two things in the chat world are arranged so that the frames repeat:

- The transcript's scrollbar thumb is sized from estimates for the rows it has not measured. The run scrolls the
  transcript to its top and back to its end (`surface.chat.transcript scrollBy`) after every reply and after the
  thought opens, which draws every row once. The thumb is then the same in every run, so it is not masked.
- A message header reads `just now` for 45 seconds and `1 minute ago` after, and the clock does not stop for a
  capture. The turn with the tool call and the thought goes last, so that no frame shows a header sent long before
  it. The transcript of a capture records when each message was sent (`SENT:`) and when each frame was taken
  (`FRAME: ... at`, seconds since the epoch); over the eight chat worlds of the two final captures the oldest header a
  frame shows was at most 17.6 s old in the Markdown frames, 28.2 s at `chat-scrollbar-drag`, 32.8 s at
  `chat-tool-call` and 38.9 s at `chat-thought-open`: a margin of 6 s under 45 s at the worst. A
  capture of the after build on a machine busy enough to lose that margin would show as a difference in the
  header row of the older `ok` turn, in `chat-tool-call` and `chat-thought-open`: re-capture the after build
  (`before-b` cannot say more than `before-a` does: the two agree).

### Re-run after the change

```bash
cd rust && CARGO_BUILD_JOBS=4 flock ~/.cache/sirio-wt/.cargo.lock cargo build -p sirio -p sirio_control -p sirio_host --bin sirio --bin sirioctl --bin sirio-host
mkdir -p $HOME/.cache/st/theme-pixels/bin-after && cp target/debug/sirio target/debug/sirioctl target/debug/sirio-host $HOME/.cache/st/theme-pixels/bin-after/
cd .. && TMPDIR=$HOME/.cache/st/theme-tmp python3 -I Scripts/Tests/test-theme-pixels-e2e.py --capture $HOME/.cache/st/theme-pixels/after --bin $HOME/.cache/st/theme-pixels/bin-after/sirio
python3 -I Scripts/Tests/test-theme-pixels-e2e.py --compare $HOME/.cache/st/theme-pixels/before-a $HOME/.cache/st/theme-pixels/after
```

A capture takes about 12 minutes (four combinations, 736 s for each of the final two) and needs the display `:91`
free. `--compare` writes `comparison.txt` and `diff/` next to the `after` directory, which is
`$HOME/.cache/st/theme-pixels/`: that overwrites the copy of the before-a-versus-before-b compare there, which is why
`before-a-vs-before-b.txt` is kept apart. The capture needs a debug build (the transcript verbs are debug-only), `Xvfb`,
`xdotool`, ImageMagick, `git` and Mesa's lavapipe. The before frames hold the rust-analyzer toast of this machine
and the paths of its scratch directory: capture the after frames on the same machine.
