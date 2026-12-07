# Sirio's theme on Ely's palette — design

**Date:** 2026-10-01

**Status:** design approved in conversation on 2026-10-01; written spec awaiting review

**Scope:** sub-project 1 of 7 in migrating Sirio's UI components from bezel
to Ely GPUI Components. This document specifies sub-project 1 only.

## §0 The migration and this sub-project

The user wants a single component library across the app. PR #598 drew the
agent chat with Ely, vendored at `rust/vendor/ely-gpui-component`; everything
else is still drawn with bezel. The migration moves the rest of the app's
widgets to Ely while keeping Sirio's visual identity.

Decisions confirmed in the conversation:

| Item | Decision |
|---|---|
| Perimeter | Migrate `bezel::ui`, `bezel::motion` and theme ownership. `bezel-syntax`/`HighlightKind`, `bezel-markdown` (selection) and the `bezel-gpui` fork stay. `bezel-editor` is removed: only its `init` is called, for key contexts no element uses. |
| Appearance | Sirio's identity on Ely: Sirio's palettes, Geist, Sirio's UI scale and radii. Controls change shape and motion, not colour or type. |
| Delivery | Seven sub-projects, one spec, plan and PR each. `main` stays releasable; bezel and Ely coexist on different surfaces for a few cycles. |
| Vendoring | Extend the vendored closure per sub-project, copying only the needed upstream modules from `e17e31a` (whose `src/` is byte-identical to upstream HEAD `567ab6f` as of 2026-10-01), and record every addition and adaptation in `LOCAL-CHANGES.md`. |
| Theme source (this sub-project) | Ely's `Palette` vocabulary becomes the source of Sirio's colours. The values are Sirio's, frozen from today's tree. |
| Visual change (this sub-project) | None. Where the chat's Ely adapter and a Sirio token of the same meaning disagree, the Ely field keeps today's value and the Sirio token stays in a Sirio extension. |

### Roadmap

| # | Sub-project | Surfaces |
|---|---|---|
| **1** | **Sirio's theme on Ely's palette** (this document) | `sirio_theme`, the Ely adapter, fonts, assets, bootstrap |
| 2 | Overlay primitives | Tooltips, popovers and context menus (sidebar, tab bar, right panel, composer menus), icons, loaders and progress, surfaces |
| 3 | Scroll and motion | Scrollbars (terminal, file view, transcript, thought, horizontal), follow-tail, a Sirio helper replacing `Painter`/`hover_t` |
| 4 | Text input | `TextField` → `forms::TextInput` everywhere: IME, clipboard, popup anchoring |
| 5 | Settings pages | bezel card, button and badge recipes → `settings::*`/`buttons::*`; the effort slider |
| 6 | Navigation | Sidebar `ui::tree` → `lists::Tree`; worktree picker → `forms::Combobox` |
| 7 | Cleanup | **Closed by `2026-12-06-theme-single-source-design.md`**: `bezel` and `bezel-editor` are out of the manifests, no UI crate reads a bezel `Theme` any more (`bezel-theme` stays in the build only as `bezel-syntax`'s dependency, named in Sirio only by `sirio_syntax`), and `CLAUDE.md` is updated. The row's "bezel fonts" are not removed: the Geist faces copied from bezel-ui are Sirio's own bundled assets in `rust/assets/fonts`, used by its font pairs, so they stay |

After sub-project 7, `bezel` (the widget crate) is gone, and so are
`bezel-markdown` (Markdown draws with `ely-documents`) and `bezel-gpui` (the
engine is `gpui-pre`). Three bezel pieces remain: `bezel-theme` (vendored,
repointed at `gpui-pre`; it holds the `HighlightKind` that names the token kinds),
`bezel-syntax` and `bezel-zed-http-client-tls`. Nothing paints through them: no
code reads `bezel_theme::Theme::of(cx)`, and `sirio_ui`'s own
`SyntaxColorsExt::color` maps a kind to a colour.

## §1 What exists today

`bezel::theme` is the `bezel-theme` crate, re-exported. `sirio_theme`
builds every colour from `bezel_theme::Theme::branded(Brand { tint })`.
For Neutral and Onice in both appearances, and Notte in dark, it then
overwrites the surfaces with hand-written grey ladders (`base_color.rs`).
It keeps 38 colour tokens in `ThemeColors` and installs the same branded
72-field theme into bezel with `install_into_bezel` and `sync_appearance`.
Those two calls must be repeated from every path that swaps the global,
including `follow_portal`.

The chat's adapter (`sirio_ui/src/chat/ely.rs`) observes Sirio's `Theme`
global. On every change it sets Ely's mode and assigns 27 of `Palette`'s
fields from Sirio tokens. The other fields keep Ely's defaults for the mode,
and the vendored chat components read four of them: `shimmer`, `info`,
`chart` and `syntax`. Spacing and radii derive from `BezelTheme::SPACE_*`
and `BASE_RADIUS`. Geist is registered by `bezel::ui::register_fonts`,
whose five TTFs live in `bezel-ui`. `docs/THEME-PROVENANCE.md` is cited by
`sirio_theme` but does not exist.

## §2 Architecture

### `ely-palette`, a vendored leaf crate

Ely's `src/theme/palette.rs` and `src/theme/syntax.rs` depend only on `gpui`
and `Mode`. Extract them, with `Mode` and the `Mix` trait, into
`rust/vendor/ely-palette`. `ely-gpui-component` depends on it and re-exports
it at the original paths, so `ely_gpui_component::theme::Palette` is the same
type. Record the split in `LOCAL-CHANGES.md`. Upstream's inline tests for
those files move with them.

### `sirio_theme`'s colour model

`sirio_theme` depends on `gpui`, `ely-palette` and `bezel-theme`.
`bezel-theme` is used for `HighlightKind`, `SyntaxPalette`,
`AppearanceMode`, and the `Theme::branded` derivation behind the pure
`Theme::to_bezel_theme` value (§2, "One source, two consumers"). The crate
no longer depends on `bezel`, and it does not
depend on `ely-gpui-component`, so `sirio_terminal` and the other
dependants do not compile Ely's components.

```rust
pub struct ThemeColors {
    /// Ely's vocabulary: every field Ely components read, and what Sirio's
    /// own call sites read wherever the meaning and value coincide.
    pub ely: ely_palette::Palette,
    /// The tokens Ely has no field for, or whose value differs from the Ely
    /// field of the same meaning (§3).
    pub sirio: SirioColors,
}
```

`Theme` keeps its `Deref` to `ThemeColors`, so a call site reads
`theme.ely.fg` or `theme.sirio.terminal_surface`. The 38 old names are
removed.

Every token is a `gpui::Hsla`, `Palette`'s own type, including those in
`SirioColors`. Today's `Rgba` tokens reach the screen as
`Hsla::from(rgba)`, and that conversion carries alpha unchanged, so a
frozen `Hsla::from(rgba)` paints exactly what the `Rgba` painted, faded or
not.

### One source, two consumers

```
Sirio preset (BaseColor × Appearance) ─► Theme { colors: ThemeColors { ely, sirio }, … }   (gpui global)
                                                     │  observed by sirio_ui::ely
                         ┌───────────────────────────┴───────────────────────────┐
     Ely: set_mode_now + palette + metrics + fonts           bezel-theme: inverse adapter
     (every Ely component in the app)                        (bezel-markdown, and bezel widgets
                                                              until sub-project 7)
```

`sirio_ui::chat::ely` moves to `sirio_ui::ely` and is initialised by the host
for the whole app, right after `Theme::init` and before `chat::init`. It
observes the `Theme` global and, on each change:

1. Installs `colors.ely` into Ely with the instant path: no cross-fade,
   because Sirio switches themes instantly today. It also sets the mode,
   `ThemeMetrics` (text sizes and radii, as today), the font families and
   reduced motion.
2. Runs the inverse adapter, `theme.install_into_bezel(cx)`. It installs
   `theme.to_bezel_theme()` with `install_custom`, then calls
   `set_current_appearance`. `to_bezel_theme` is today's derivation,
   unchanged: `branded(tint)` plus the hand-written ladders (§3.3).

`sirio_theme` keeps `to_bezel_theme`, `install_into_bezel` and
`sync_appearance`. They need only `bezel-theme`, and its installers keep
calling them: 46 files of tests build a theme with `Theme::init`/`install`
and render bezel widgets on the strength of it. The observer installs as
well, so a path that swaps the global without an installer — the portal
follower's kind of path — still reaches bezel. A redundant install sets
the same value twice. The render-time fallbacks for isolated fixtures
(`sirio/src/main.rs`, the sidebar, the file view, project settings) are
unchanged. `ChatAssets` becomes
`sirio_ui::ely::AppAssets` with the same namespaces (`ely/`, `sirio-chat/`,
falling back to bezel's icons until sub-project 2).

Effects from `observe_global` are delivered on flush. Validation (§6) reads
consumers after a flush, as a frame does.

## §3 Vocabulary and values

### 3.1 Renaming rule

A Sirio token becomes an Ely field only when both its meaning and its value
coincide with that field's current value (the chat adapter's assignment,
§1). An alias token, whose own documentation defines it as another token,
is replaced by the token it aliases. Every other token moves to
`SirioColors`. As a result, Ely components and Sirio call sites each see
today's values.

### 3.2 The 38 tokens

| Today | After | Reason |
|---|---|---|
| `surface` | `ely.bg` | adapter: `bg ← surface` |
| `surface_raised` | `ely.surface` | adapter: `surface ← surface_raised` |
| `input_bg` | `ely.sunken` | adapter |
| `element_hover` | `ely.hover` | adapter |
| `element_active` | `ely.active` | adapter |
| `border` | `ely.border` | adapter |
| `border_opaque` | `ely.border` | alias of `border` ("kept as a name until phase 3 removes it") |
| `text` | `ely.fg` | adapter |
| `text_muted` | `ely.fg_muted` | adapter |
| `text_faint` | `ely.fg_subtle` | adapter |
| `git_untracked` | `ely.fg_subtle` | alias: assigned `text_faint` |
| `file_link` | `ely.link` | adapter |
| `selection` | `ely.selection` | adapter |
| `success` / `warning` / `danger` | `ely.success` / `ely.warning` / `ely.danger` | adapter |
| `favorite` | `ely.warning` | alias ("a starred row is the warning hue, not a fifth colour") |
| `bg` | `sirio.canvas` | Ely `bg` means the panel surface; this is the opaque fallback behind the shell |
| `frame_surface` | `sirio.frame_surface` | no Ely equivalent |
| `terminal_surface` | `sirio.terminal_surface` | no Ely equivalent |
| `dialog_surface` / `floating_surface` | `sirio.dialog_surface` / `sirio.floating_surface` | opaque twins exempt from translucency |
| `overlay` / `overlay_strong` | `sirio.overlay` / `sirio.overlay_strong` | hover and press washes; Ely's `backdrop` is a scrim |
| `border_strong` | `sirio.border_strong` | value differs from `ely.border_strong` (= `border`) |
| `ring` | `sirio.ring` | value differs from `ely.focus` (= `text`) |
| `text_dim` | `sirio.text_dim` | value differs from `ely.fg_disabled` (= `text_faint`) |
| `danger_muted` | `sirio.danger_muted` | value differs from `ely.danger_subtle` (12% danger) |
| `accent` | `sirio.quantity` | the quantity blue; `ely.accent` is `text` |
| `solid` / `on_solid` | `sirio.solid` / `sirio.on_solid` | value differs from `ely.accent`/`on_accent` |
| `brand_coral` | `sirio.brand_coral` | no Ely equivalent |
| `code_wash` | `sirio.code_wash` | no Ely equivalent |
| `tree_guide` | `sirio.tree_guide` | no Ely equivalent |
| `diff_add`, `diff_add_bg`, `diff_del`, `diff_del_bg` | `sirio.diff_*` | no Ely equivalent |

`SirioColors` therefore holds 21 tokens. Sub-projects 2–6 decide surface by
surface whether a Sirio token converges onto an Ely field. Each convergence
is a visible change and is declared as one.

### 3.3 Ely's fields and where their values come from

Every field of `ely.*` holds a frozen value per preset, equal to what Ely
receives today:

| Ely field | Today's value |
|---|---|
| `bg`, `surface`, `sunken`, `hover`, `active`, `border`, `fg`, `fg_muted`, `fg_subtle`, `link`, `selection`, `success`, `warning`, `danger` | the Sirio token renamed to it (§3.2) |
| `overlay`, `tooltip_bg` | `surface_raised` |
| `border_strong` | `border` |
| `fg_disabled` | `text_faint` |
| `accent`, `focus`, `tooltip_fg` | `text` |
| `accent_hover` | `text_muted` |
| `on_accent` | `surface` |
| `backdrop` | `overlay` |
| `success_subtle`, `warning_subtle`, `danger_subtle` | the hue at 12% opacity |
| `on_media`, `media_backdrop`, `shimmer`, `glass`, `shadow`, `paper`, `ink`, `info`, `info_subtle`, `chart`, `ansi`, `syntax` | Ely's own default for the appearance, retained |

**Amendment to the conversational design.** Section 2 proposed deriving
`syntax` from Sirio's source palette, `ansi` from the terminal and `chart`
from the graph lanes. The vendored chat already reads `shimmer`, `info`,
`chart` and `syntax`, so those rules would change the chat. In this
sub-project, every field the adapter leaves unset keeps Ely's default. The
derivation rules move to the first sub-project that migrates a surface
reading them.

Sirio's own source-code colours stay in the 24-kind
`bezel_theme::SyntaxPalette` returned by `Theme::syntax_palette()`. That is
the highlighting boundary chosen for the migration; Ely's `Syntax` has 13
fields and cannot hold them.

The inverse adapter installs today's derivation and writes no Sirio token
into it. A frozen Sirio token is bezel's `Hsla` converted to `Rgba` and
back, which matches the original on screen but not in its last float
bits. Writing it back would make bezel's installed theme differ from
today's in exactly those bits. Bezel's tokens and Sirio's agree in this
sub-project as they agree today, by construction. Sub-project 7 revisits
the adapter, when `bezel-markdown` is its only reader.

### 3.4 Presets

The values are Sirio data, generated once from today's tree and checked
by §6.1. They split along the axis on which they actually vary:

| Block | Varies by | Holds |
|---|---|---|
| Semantic | appearance | success, warning, danger and their subtle forms, diff, coral, the retained Ely defaults |
| Neutral ladder | base colour × appearance (7 × 2) | surfaces, borders, hover and active, the text ladder, selection, sunken, washes |

Neutral, Notte and Onice are already hand-written ladders. Stone, Zinc, Gray
and Slate become ladders of the same form. A future base colour is a new
ladder. `BaseColor` keeps its public API and persisted keys.

### 3.5 Translucency

`with_translucency_at` fades the same surfaces it fades today, under their
new names: `ely.bg`, `ely.surface`, `ely.sunken` and `sirio.terminal_surface`.
Today Ely receives copies taken *after* fading, so the copies are faded
too: `ely.overlay`, `ely.tooltip_bg` and `ely.on_accent`. The opaque twins
(`sirio.dialog_surface`, `sirio.floating_surface`) and `sirio.frame_surface`
are untouched, as now.

**Amended 2026-10-21.** `ely.overlay`, `ely.tooltip_bg` and `ely.on_accent`
no longer fade. The first two are the surfaces Ely paints every dialog, menu,
popover and tooltip on, and translucency belongs to the main window's
background alone; `on_accent` is text on an accent fill. Held by
`event_opened_surfaces_stay_opaque_when_the_panels_fade` and
`translucency_fades_the_structural_surfaces_ely_receives`.

## §4 Fonts, metrics, bootstrap

- The five Geist TTFs (Regular, Medium, SemiBold, Bold, Mono) move into
  `sirio_theme`'s assets with their OFL licence and provenance, beside the
  bundled terminal font. `sirio_theme::register_ui_fonts` replaces
  `bezel::ui::register_fonts` and still runs before `Theme::init`. The
  workspace turns off bezel's `geist-*` features so the binary does not
  carry two copies.
- `Spacing` and `Radii` defaults become Sirio numbers, the values the
  `BezelTheme::SPACE_*`/`BASE_RADIUS` expressions produce today.
- `ThemeMode` stays the `bezel-theme` `AppearanceMode` re-export; the
  conversion in `sirio`'s `main.rs` is unchanged.
- Bootstrap order: `register_fonts`, `Theme::init`, `sirio_ui::ely::init`,
  then the existing initialisers.

## §5 Call sites

About 1,900 references to colour tokens, in `sirio_ui`, `sirio` and
`sirio_terminal`, are renamed with the table in §3.2. Renaming is driven by
the compiler: remove the old fields, then translate each reported location
with a script. Do not use textual search and replace, because `.text` and
`.bg` are fields of unrelated types. Behaviour, layout and selectors do not
change.

## §6 Validation

### 6.1 Token identity artefact

The branch's first commit adds `sirio_ui/examples/theme_dump.rs`. It lives
in `sirio_ui` because it reads both consumers. It prints every resolved
token for the 14 base × appearance combinations, with and without
translucency, as three files:

- `sirio.tsv`, Sirio's own tokens, each as the exact `Hsla` floats gpui
  paints;
- `ely.tsv`, the `Palette` in Ely's global;
- `bezel.txt`, bezel-theme's installed `Theme`, Debug-printed.

Each value is read after a flush. Run on that commit, the example records
the baseline in today's vocabulary. After the migration it prints the new
vocabulary. `Scripts/theme/compare-theme-dumps.py` maps `sirio.tsv`'s
names with §3.2 (`docs/testing/theme-ely-palette/rename.tsv`) and requires
all three files to be equal; `ely.tsv` and `bezel.txt` must be
byte-identical. The dumps, the comparison output and the commands are
committed under `docs/testing/theme-ely-palette/` so anyone can re-run them.

### 6.2 Visual artefact

`Scripts/Tests/test-theme-sweep.sh` drives `Scripts/visual-sweep.sh` once
per theme (7 bases × light and dark), seeding the persisted
`appearance.theme` and `appearance.baseColor` settings. It runs against
the baseline binary and the migrated one on X11, and the captures are
compared side by side. They are visual evidence for a person to look at,
not a pixel-exact check: spinners and the clock move between runs. The
pixel-exact proof is §6.1. Native macOS and Windows rendering is not
claimed. Their compilation is covered by `macos-check.yml` and the pull
request's CI.

### 6.3 Tests

- `sirio_theme`'s semantic invariants stay, renamed: WCAG contrast, depth
  ladders, coral distinct from every agent brand, selection under its text,
  translucency.
- `dark_palette_comes_from_bezel` and `light_palette_comes_from_bezel` are
  removed. The behaviour they proved ceases to exist by design.
- `conformance.rs`'s bezel installation test stays, because `install_into_bezel`
  stays.
- `ely_theme_change_preserves_chat_state_and_bezel_palette` keeps its intent.
- A theme change must reach both consumers. Write the failure modes of the
  observer first:
  - a portal swap not reaching bezel;
  - a base change reaching Ely but not bezel;
  - translucency missing a copy.

  Only then write the observer.
- Run `cargo nextest` on `sirio_theme`, `ely-palette`, `sirio_ui` and
  `sirio`, plus `cargo build --workspace --all-targets`: renamed public
  fields break other crates' test targets.
- `Scripts/ci.sh` runs only on the user's request.

## §7 Out of scope

- Any widget change (sub-projects 2–6) and any visible change.
- New base colours, high-contrast modes and new settings. Ely's `high_contrast`,
  `color_blind_safe` and `density` stay at their neutral values.
- `bezel-markdown` and `bezel-syntax`.
- The existing gap where chat code fences colour 7 languages rather than 24
  (noted for a separate change).
- The release version. This sub-project is `refactor:`/`docs:` and does not
  move `[workspace.package] version`.

## §8 Documentation

- Write `docs/THEME-PROVENANCE.md`: the frozen origin (`bezel-theme` 0.1.4 at
  the baseline commit), the vocabulary, §3.2–§3.5 and the retained Ely defaults.
- Update `CLAUDE.md`'s theme paragraph, which says `sirio_theme` "holds no
  palette of its own", and the crate graph entry for `sirio_theme`.
- Add `ely-palette` to `LOCAL-CHANGES.md` and the vendor README.

## References

- [Ely agent chat design](2026-09-30-ely-agent-chat-design.md)
- [Vendored Ely local changes](../../../rust/vendor/ely-gpui-component/LOCAL-CHANGES.md)
- [Ely palette at the pinned revision](https://github.com/ZacharyZhang-NY/Ely-GPUI-Components/blob/e17e31a6890c09ebcfa8b61133d7bc7c625edf69/src/theme/palette.rs)
