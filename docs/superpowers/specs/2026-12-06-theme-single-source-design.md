# One colour source: Sirio's theme without bezel-theme in the UI

**Status:** approved by Enzo, 2026-12-06. Closes sub-project 7 of the bezel → Ely migration
(`docs/superpowers/specs/2026-10-01-sirio-theme-on-ely-palette-design.md`, roadmap).

## Intent

Enzo, 2026-12-06: Sirio's colours come from one source, and the old sub-project 7 (cleanup) closes
with this work. The UI code (`sirio_ui`, `sirio_terminal`) stops reading `bezel_theme`'s
`Theme`, `ink`, `Appearance` and `SyntaxPalette`, and nothing on screen changes, not one pixel.

Why it is worth doing:
- The grey ladders exist twice. `base_color.rs` feeds bezel through `Theme::to_bezel_theme`, and
  `presets.rs` feeds Sirio and Ely. The copies are kept equal by hand, guarded by the test
  `frozen_presets_match_their_bezel_ladders`.
- Two vocabularies describe the same colours. The UI reads `theme.ely.*` and `theme.sirio.*`
  in one place and `bezel_theme.border` or `bezel_theme.text_muted` in the next.
- bezel's `ink` hides global state. The free function `ink(alpha)` has no `cx`. It reads a
  process-wide copy of the light/dark appearance, which `sirio_theme` must push from every path
  that installs a theme. Its radius helpers do the same with a stored base radius.

## Goals

1. `presets.rs` is the only source of every colour the app paints, extended where needed by
   values frozen from what bezel resolves today.
2. `sirio_theme`, `sirio_ui`, `sirio_terminal` and `sirio` neither depend on nor name
   `bezel_theme`. `bezel-theme` stays in the build only as a dependency of `bezel-syntax`, and
   `sirio_syntax` re-exports its `HighlightKind`.
3. No bezel `Theme` is installed as a gpui global, and nothing calls `set_current_appearance`.
   No Sirio code reads bezel's stored radius.
4. Zero pixel change, proven (§8).
5. Sub-project 7 closes. The docs that describe bezel's remains say what is left.

## Non-goals

- Removing `bezel-syntax`, tree-sitter or `rust/vendor/bezel_theme`. Tree-sitter stays (Enzo,
  2026-12-05), and `bezel-syntax` depends on `bezel-theme`.
- Changing any colour, radius, font or size, including known oddities. One example is the
  command palette's inactive rows, probably meant to be `fg_muted`.
- Project 3, porting Sirio's own bezel-era modules (`motion`, `scroll`, `popup`, `combobox`,
  the settings scaffold) to Ely components. It is a separate brainstorm.
- Any change under `rust/vendor`.

## Anti-goals

- **Replacing by name.** The names lie: `bezel.bg` is `sirio.canvas`, not `ely.bg`.
  `bezel.surface` is `ely.bg`, and `bezel.text` is not `ely.fg`, because `ely.fg` is softened
  for most bases. A rename that compiles and changes pixels is a failure even when the tests pass.
- **A Sirio-owned copy of bezel's `Theme` struct** (approach C below). It keeps two vocabularies.
- **A new hidden global** standing in for the appearance mirror.

## Constraints

- Crate boundaries (`docs/agents/architecture/crates.md`): `sirio_theme` stays a leaf whose only
  outside dependency for colours is the vendored `ely-palette`. `sirio_syntax` stays a leaf. Its
  rule about `bezel-syntax` stays as written.
- No agent runs `cargo fmt`/rustfmt on `rust/crates/sirio/src/main.rs`, which has exhausted memory
  before. Format only the files you touch, and never that one.
- Testing (`CLAUDE.md`): proof is end to end and ends in an artifact anyone can re-run. A new
  `#[test]` is written failure-list-first. A test that only asserted bezel's installation goes
  with it.
- `Scripts/ci.sh` runs only when Enzo asks.
- Visual evidence uses isolated runs (private `HOME`, private Xvfb, `TMPDIR` on disk). Never use
  `Scripts/visual-sweep.sh` with the real `HOME`.

## Approaches

| | Approach | Trade-off |
|---|---|---|
| **A (chosen)** | Sirio's presets are the one source. Each bezel read moves to the Sirio/Ely token with the same value; a missing one becomes a new frozen Sirio token. `ink` becomes a method of Sirio's theme. | About 40 files touched, and the name trap needs a value proof, but values and names both end up single. |
| B | bezel's ladders become the source, and the presets are derived from `Theme::branded` at run time. | Fewer reads move, but bezel keeps owning the colours, which reverses sub-project 1's decision (Ely's vocabulary, Sirio's frozen values). |
| C | A `sirio_theme::Paint` with bezel's fields, built from the presets. | A mechanical rename with no value risk, but two vocabularies remain: one source of values, not of names. |

Enzo chose A on 2026-12-06.

## §1 What exists today

- `sirio_theme::Theme` holds `colors: ThemeColors { ely: ely_palette::Palette, sirio: SirioColors }`
  (values in `presets.rs`), plus typography and radii.
- `Theme::to_bezel_theme()` derives bezel's 72-field `Theme` from
  `bezel_theme_for(base_color, appearance)`, the branded theme plus `base_color.rs`'s ladders.
  It then copies Sirio's font families in. Translucency does not enter it.
- `install_into_bezel` installs that theme with `install_custom` and calls `sync_appearance`,
  which pushes `set_current_appearance`.
- The installers are:
  - `sirio_theme`: `install` and the portal follower;
  - `sirio_ui::ely::sync_theme_if_changed`;
  - `sirio/src/main.rs`;
  - several test set-ups in `sirio_ui` (sidebar, project settings, file view).
- `sirio_theme::Theme::syntax_palette()` is already Sirio's, built from the `zed_syntax`
  constants. It returns bezel's `SyntaxPalette` struct.

## §2 What the UI reads from bezel

The categories are below. The site-by-site list is the builder's to derive (`rg bezel_theme`,
about 280 lines in about 38 files of `sirio_ui`, one in `sirio_terminal`). Most of those lines are
plumbing: a `bezel_theme: &bezel_theme::Theme` parameter passed down, or `Theme::of(cx).clone()`
taken at the top of a render (`chat/mod.rs`, `chat/controls.rs`, `chat/composer_view.rs`) or
`theme.to_bezel_theme()` (settings pages, `pane_launcher.rs`, `chat/transcript.rs`).

| Category | What is read | Where (main sites) |
|---|---|---|
| Colours | `border`, `element_hover`, `text_muted`, `text`, `bg`, `surface`, `success`, `danger`, `solid`, `on_solid` | settings pages, `controls.rs`, `chat/tool_calls.rs`, `chat/controls.rs`, `project_identity.rs`, `modal.rs`, `combobox.rs`, `titlebar.rs` |
| Ink | free `ink(α)` (mirror) and method `Theme::ink(&self, α)` | `sirio_terminal/src/scrollbar.rs`, `horizontal_scroll.rs`, `chat/list_scroll.rs`, `chat/turn_rail.rs`, `markdown/sideways.rs`, `loading.rs`, `settings/scaffold.rs`, `pane_launcher.rs`, `settings/agents_page.rs` |
| Radii | `BezelTheme::BASE_RADIUS * 0.5` (4 px), `panel_radius()` (base × 1.25), `control_radius()` (base × 0.75), base 8.0 | `titlebar.rs`, `pane_launcher.rs`, `settings/agents_page.rs`, `chat/tool_calls.rs`, `loading.rs` |
| Markdown code colours | `bezel_theme::Theme::of(cx).syntax`, the branded theme's palette | `markdown/code.rs` |
| File-view code colours | `sirio_theme::Theme::syntax_palette()`, a bezel `SyntaxPalette` struct | `file_view.rs`, `file_view/code_surface.rs`, `change_request_style.rs` |
| Highlight kinds | `bezel_theme::HighlightKind` | `markdown/code.rs`, `file_view.rs` |
| Settings recipes | the `Scaffolding` trait (`page_header`, `page_subtitle`, `row_title`, …) implemented on bezel's `Theme` | `settings/scaffold.rs` and the settings pages |
| Fonts | `font_sans`, `font_mono`, `font_sans_fallback` in `sirio_ui::ely::font_families` (debug readout keys `bezelSans`, `bezelMono`, `bezelSansFallback`) | `ely.rs`, `sirio/src/main.rs`, `Scripts/Tests/test-font-setting-e2e.sh` |
| Installation and its tests | `install_into_bezel`, `to_bezel_theme`, `lock_appearance`, `current_appearance`, `Theme::of` comparisons | `ely.rs` (+ tests), `conformance.rs`, `chat/ely_tests.rs` |

## §3 The mapping rule

Every bezel value a UI site reads is replaced by the Sirio token whose value is **identical in
every combination**, after the conversion to what reaches the screen. That means 8-bit sRGB per
channel and the same alpha. There are 36 combinations: the 9 bases of `BaseColor::ALL` ×
dark/light × opaque/translucent. If no existing token qualifies, add one to `SirioColors` (or to `Radii` for a
radius), name it for what it paints rather than after bezel, and freeze it at today's value by hand in
`presets.rs`, from the pre-change dump. `Scripts/theme/freeze-presets.py` is a one-time 2026-10
generator that would rewrite `presets.rs` and knows nothing of Argilla and Grafite, so it is not
used (call taken while writing this design).

Known starting points come from `frozen_presets_match_their_bezel_ladders`. Each must still pass
the 36-combination check:

| bezel | Sirio candidate | Watch for |
|---|---|---|
| `bg` | `sirio.canvas` | |
| `surface` | `ely.bg` | `ely.bg` fades when translucent; bezel's does not |
| `surface_raised` | `ely.surface` | same fade |
| `input_bg` | `ely.sunken` | same fade |
| `element_hover` | `ely.hover` | |
| `border` | `ely.border` | |
| `text_muted` | `ely.fg_muted` | |
| `text_faint` | `ely.fg_subtle` | |
| `text_dim` | `sirio.text_dim` | |
| `text` | none: `ely.fg` is softened except for Argilla and Grafite | likely a new token |
| `solid`, `on_solid` | `sirio.solid`, `sirio.on_solid` | |
| `success`, `danger` | Ely's status colours | check |

A pair that matches only in opaque combinations is not a match. A translucent window would change.

## §4 Ink

Add `Theme::ink(&self, alpha: f32) -> Hsla` to `sirio_theme`, with bezel's formula copied
verbatim from `paint.rs`'s `ink_for`:
- dark: `hsla(0, 0, 1, α)`;
- light: `hsla(0, 0, 0, α × INK_FILL_SCALE)`, where `INK_FILL_SCALE` is 1.0.

The appearance comes from the theme being painted. Every free `ink(α)` and every
`bezel_theme.ink(α)` call site moves to it. The alphas at the call sites do not change.

`sirio_terminal`'s scrollbar reads Sirio's `Theme` global for it. `sirio_terminal` already
depends on `sirio_theme`.

In steady state the result is identical. The only moment it can differ today is the window
between a theme swap and the mirror's push, when the mirror is stale. After this change the
mirror is gone.

## §5 Radii

Replace `BASE_RADIUS * 0.5`, `panel_radius()` and `control_radius()` with `sirio_theme` radii of
the same pixel value. Sirio's branded base radius is bezel's default 8.0, so the values are 4, 10
and 6 px. The builder confirms them from the installed brand. Reuse an existing `Radii` field only when its
meaning matches as well as its value: `control` (6 px, "the default control radius") replaces
`control_radius()`. A coincidence of value is not enough: `toast` is 10 px but does not round panels.
Such a site gets a new field named for what it rounds, so tuning one cannot move the other (call taken
while writing this design).

## §6 Syntax colours

Today there are two code palettes, and both stay, with today's values:
- `markdown/code.rs` colours Markdown code blocks (chat, Preview) from bezel's branded
  `Theme::of(cx).syntax`;
- the file view and the change-request state colour use `sirio_theme::Theme::syntax_palette()`
  (`zed_syntax`).

Unifying them would change pixels. It is listed as a follow-up for Enzo, not done here.

- `sirio_theme` gains `SyntaxColors`, one `Hsla` field per bezel `SyntaxPalette` field, with no
  bezel type. `Theme::syntax_palette()` returns it with unchanged values.
- A second accessor, named for Markdown code, returns the palette `markdown/code.rs` reads today,
  frozen per combination like any other token.
- The `HighlightKind` → colour mapping moves into `sirio_ui` as a function on `SyntaxColors`.
  Its arms are copied verbatim from bezel's `SyntaxPalette::color`.
- `sirio_ui` names `HighlightKind` through `sirio_syntax::HighlightKind`, which is already
  re-exported.

## §6b Bezel types Sirio re-exports

- `sirio_theme` re-exports bezel's `AppearanceMode` as `ThemeMode`
  (`pub use bezel_theme::appearance::AppearanceMode as ThemeMode`), and about 100 lines across
  `sirio_ui`, `sirio` and the examples use it. It becomes a Sirio-owned enum with the same name,
  variants, labels and `resolve_system` behaviour, copied from bezel. `sirio/src/main.rs`'s
  conversion to `sirio_persistence`'s enum keeps working unchanged.
- `BaseColor::tint()` returns `bezel_theme::Tint`. If its only consumer is the ladder derivation
  that §7 removes, it goes with it. Otherwise it returns a Sirio type.

## §7 What goes, what moves

- **Goes:**
  - `bezel_theme_for`, `to_bezel_theme`, `install_into_bezel`, `sync_appearance`;
  - every call to them;
  - the ladder data in `base_color.rs` whose only consumer was `bezel_theme_for`. `BaseColor`
    itself stays;
  - `frozen_presets_match_their_bezel_ladders`: with one source there is nothing left to compare;
  - the `bezel_theme` dependency of `sirio_theme`, `sirio_ui` and `sirio_terminal`;
  - the tests whose subject is bezel's installation: `conformance.rs`'s
    `install_into_bezel_makes_theme_of_return_the_branded_palette`, `ely.rs`'s `bezel_holds`
    assertions, `chat/ely_tests.rs`'s bezel comparisons. A test that also checks Ely's side keeps
    that side.
- **Moves:** the `Scaffolding` trait is implemented on `sirio_theme::Theme` (or a Sirio type the
  settings pages already hold), with the same output.
- **Fonts:** bezel's three font families are copies of Sirio's typography. Ely's readouts
  (`elyUi`, `elyCode`) stay.
  - If no draw site reads bezel's fonts once `ely-documents` draws Markdown, the `bezel*` keys
    leave the debug readout. The font-setting E2E then drops their checks, and
    `docs/agents/e2e-tests.md` says why.
  - If a draw site still reads them, it moves to Sirio's typography, and the italic-fallback rule
    in `to_bezel_theme` moves with it.
- **`sirio_ui::ely::sync_theme_if_changed`** keeps feeding Ely and stops feeding bezel.

## §8 Proof

1. **Mapping proof, run first.** On the tree that still has both sources, a dump checks every
   row of the mapping table (§3, §5, §6) in all 36 combinations. The dump extends
   `sirio_ui`'s `theme_dump` example, and the table is a checked-in file. Every row must print
   equal, and the output ends in one verdict line. The table and the dump are the reviewable
   artifact, and the edits that follow apply the table mechanically.
2. **Value proof, after.** `theme_dump` on the final tree writes the Sirio and Ely tokens. The
   reference is a fresh dump of the pre-change tree, covering all 9 bases. The checked-in
   `docs/testing/theme-ely-palette/before` covers only the 7 bases of 2026-10. Comparing the two gives
   `THEME DUMPS MATCH` for every token that existed before. New tokens
   are listed as additions. `bezel.txt` disappears, and the comparison says so.
3. **Pixel proof.** Capture before/after frames of every surface §2 touches:
   - settings pages (Agents, Language Servers, Git Hosting);
   - the composer's chips;
   - a tool-call card;
   - the titlebar, pane launcher, a modal, the worktree combobox and a loading state;
   - the terminal scrollbar and the transcript's scrollbar and turn rail;
   - a Markdown code block and its sideways bar;
   - the file view with highlighted code.

   Capture each with at least two base colours (one with its own text ladder, Argilla or Grafite,
   and one without) in dark and light, through the isolated E2E harnesses. Each after frame equals
   its before frame pixel for pixel. Any region that changes on its own, such as a clock, must be
   named, cropped the same way on both sides, and shown to change between two before runs too.
   The artifact holds the frames, the diffs and the commands.

   **Translucency (Enzo, 2026-12-06).** The blurred, translucent window exists only on macOS (0.70)
   and Windows. Every Linux capture is opaque. The 18 translucent combinations are therefore proven
   by the value dumps (1 and 2), colour by colour, and the frames prove that each site reads the
   right token, which does not depend on the platform. A look on a Mac before the release is
   welcome, but it does not gate this work.
4. **Neighbour E2Es:** font setting (as adjusted by §7), Ely chat UI, editor, and the settings
   pages' own scenarios.
5. The workspace builds with `bezel_theme` named only under `sirio_syntax`, checked with
   `rg -l bezel_theme rust/crates`.

## §9 Docs

- `CLAUDE.md`, "External references": what remains of bezel, with `bezel-theme` present only
  under `bezel-syntax`.
- `docs/agents/architecture/crates.md`: the leaves note, the `sirio_terminal` line and the
  `sirio_theme` paragraph.
- `docs/THEME-PROVENANCE.md` (if present) and `base_color.rs`'s header: the one source.
- The 2026-10-01 theme spec's roadmap: sub-project 7 is closed by this spec. Its row asks to remove
  "the bezel fonts from the manifests". The Geist faces copied from bezel-ui are Sirio's bundled
  assets now (`rust/assets/fonts`), used by its font pairs, so they stay, and the row is reworded to
  say so (call taken while writing this design).

## §10 Version and delivery

A `refactor:` change with no visible effect. The 0.51.0 cycle is already open, so the version
does not move. One PR, opened only after Enzo asks for `Scripts/ci.sh`.

## Left to the builder

- The site-by-site list and the order of the edits.
- The names of new tokens and of the Markdown-code accessor.
- The dump's file format, and how the mapping table is stored.
- Which E2E harness carries each surface's frames.

## Follow-ups (not in this work)

- Unify the two code palettes (§6). This is a visible change.
- The command palette's inactive rows (`fg_muted`?). This is a visible change.
