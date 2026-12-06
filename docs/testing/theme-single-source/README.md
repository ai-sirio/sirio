# One colour source — evidence

Proof for the design in `docs/superpowers/specs/2026-12-06-theme-single-source-design.md`: the UI
crates stop reading bezel-theme's `Theme`, `ink` and `SyntaxPalette`, and no pixel changes. This
directory holds the part that is decided before any read moves: which Sirio token stands for each
bezel value the UI reads, proven in all 36 combinations (9 bases × dark/light × opaque/translucent).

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
exits non-zero. On this tree: `THEME MAPPING HOLDS (75 rows × 36 combinations, 41 pending)`.

## How a row reads

- `read` is the bezel expression: `Theme.<field>`, `ink(α)` (the free function, which follows the
  appearance mirror), `Theme.ink(α)` (the method), a radius helper or constant, `Theme.syntax.<field>`
  (the Markdown code palette) or `SyntaxPalette(file).<field>` (the file view's palette).
- `sirio` is the replacing Sirio expression, or `new:<name>` for a token that does not exist yet.
- `sites` are the files that make the read, comma-separated, as paths under `rust/crates`.
- `kind` is `colour` or `radius`. Colours are compared as `round(c × 255)` per sRGB channel and for
  alpha, radii as the exact `f32`. A colour with alpha 0 still compares every channel.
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
  differ. It takes a new token.
- `Theme.solid` and `Theme.on_solid` are `sirio.solid` and `sirio.on_solid` for 7 bases and differ for
  Argilla and Grafite (8 combinations each). They paint the Fast-mode chip when it is on, and take new tokens.
- `Theme.card_glass_bg()` depends on the platform, which no other row does. bezel's `is_glass()` reads a
  frost alpha that `Theme::GLASS_ALPHA` sets to 0.80 on macOS and 1.0 elsewhere, and only bezel's own
  `Theme::install` ever changes it, which Sirio does not call (it uses `install_custom`). So the proof,
  run on Linux, sees `surface` (equal to `sirio.dialog_surface` in all 36 combinations), while on macOS the
  settings card paints `surface` at alpha 0.40 in every combination, translucent or not (read from
  `glass.rs`, not run on a Mac). The row stays `new:` and its token must carry both values.
- bezel's stored base radius is its default 8 px, because only `Theme::install` sets it. So
  `panel_radius()` is 10, `button_radius()` and `BASE_RADIUS` 8, `control_radius()` 6,
  `surface_radius()` 12 and `BASE_RADIUS*0.5` 4. Only `radii.control` and `radii.user_pill` are reused;
  the 4, 8 and 10 px sites would share a value with `chip`, `code_block` and `toast` without sharing a
  meaning, so they take new fields.
- The file view's palette has no bezel value to compare with: `Theme::syntax_palette()` is the code under
  test. Its rows compare it with a reference transcribed from `zed_syntax` into the example. The Markdown
  code palette (bezel's branded `syntax`) waits for the accessor that Sirio adds for it.
- The `ink` rows wait for `Theme::ink`; their bezel side already follows each combination's appearance.

## Not in the table

- Fonts and installation (`to_bezel_theme`, `install_into_bezel`, the `try_global::<bezel_theme::Theme>`
  guards, `lock_appearance`, `current_appearance`).
- The tests whose subject is bezel's installation (`conformance.rs`, `chat/ely_tests.rs`, `ely.rs`).
- `Theme::SPACE_XS/SM/MD/LG` (4, 8, 12 and 16 px): about 88 reads in 7 files and one example. They are
  neither a colour nor a radius, so the table has no kind for them.
