//! Proves, for every colour, ink, radius and spacing step the UI reads from bezel-theme, which
//! Sirio token stands for it.
//!
//! Reads a table (docs/testing/theme-single-source/mapping.tsv): one row per read, with the
//! columns `read`, `sirio`, `kind` (`colour`, `radius` or `length`), `sites` and `status` (`match` or
//! `pending`).
//! Each side of a row is evaluated in all 36 combinations (the 9 bases of `BaseColor::ALL` x dark and
//! light x opaque and translucent) and compared as what reaches the screen: a colour as
//! round(c x 255) on each sRGB channel and on alpha, a radius or a length as the exact `f32`.
//!
//! The run is BROKEN, and exits non-zero, when any of these holds. Each is printed as it is found:
//! - the two sides of a row differ in one combination (the row, the combination, both values);
//! - a `read` name is not in this file's table (a mistyped bezel read proves nothing);
//! - a `sirio` name is not in the table, unless the row is `pending` or the name starts with
//!   `new:`: a token the migration has yet to add counts as pending, not as a failure;
//! - a row has other than five columns, or a kind or status outside those each allows;
//! - the kind says one thing and a side evaluates to another (a colour for a radius, say).
//!
//! The bezel side is evaluated on `Theme::to_bezel_theme()` for fields and methods, and through
//! the process-wide mirrors for what has no `cx`: the free `ink(alpha)` follows the appearance
//! that `Theme::sync_appearance` pushes, and the radius helpers follow bezel's stored base radius
//! (never set by Sirio, so bezel's default, 8 px). The mirror is process-wide, so the run holds
//! `bezel_theme::lock_appearance()` throughout and leaves it on Dark.
//!
//! The file view's palette rows (`SyntaxPalette(file).<field>`) evaluate `Theme::syntax_palette()`
//! on the bezel side, which is what the file view reads today. Their Sirio side,
//! `syntax_colors.<field>`, does not exist yet, so they are pending.
//!
//! Evidence for docs/testing/theme-single-source/README.md.
//!
//!     cargo run -p sirio_ui --example theme_mapping -- <mapping.tsv>

use std::fmt;
use std::process::ExitCode;

use ely_gpui_component::theme::Palette;
use gpui::{Hsla, WindowAppearance};
use sirio_theme::{BaseColor, Theme, ThemeMode};

/// What a row says its two sides are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Colour,
    Radius,
    Length,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Kind::Colour => "colour",
            Kind::Radius => "radius",
            Kind::Length => "length",
        })
    }
}

/// A value as either side evaluates it.
#[derive(Clone, Copy)]
enum Value {
    Colour(Hsla),
    Radius(f32),
    Length(f32),
}

impl Value {
    fn kind(self) -> Kind {
        match self {
            Value::Colour(_) => Kind::Colour,
            Value::Radius(_) => Kind::Radius,
            Value::Length(_) => Kind::Length,
        }
    }

    /// What reaches the screen: 8-bit sRGB and alpha for a colour, the exact float for a radius or
    /// a length.
    fn quantised(self) -> Quantised {
        match self {
            Value::Colour(colour) => {
                let rgba = colour.to_rgb();
                let channel = |c: f32| (c * 255.0).round().clamp(0.0, 255.0) as u8;
                Quantised::Colour([
                    channel(rgba.r),
                    channel(rgba.g),
                    channel(rgba.b),
                    channel(rgba.a),
                ])
            }
            Value::Radius(radius) => Quantised::Length(radius),
            Value::Length(length) => Quantised::Length(length),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Quantised {
    Colour([u8; 4]),
    /// A radius or a length: the exact float.
    Length(f32),
}

impl fmt::Display for Quantised {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Quantised::Colour([r, g, b, a]) => write!(f, "#{r:02x}{g:02x}{b:02x}{a:02x}"),
            Quantised::Length(length) => write!(f, "{length:?}px"),
        }
    }
}

/// One of the 36 combinations, with both sides' themes built.
struct Combo {
    label: String,
    sirio: Theme,
    bezel: bezel_theme::Theme,
}

fn combinations() -> Vec<Combo> {
    let mut combos = Vec::new();
    for base in BaseColor::ALL {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            for translucent in [false, true] {
                let sirio = Theme::for_mode(mode, WindowAppearance::Dark, base)
                    .with_translucency_at(translucent, Theme::surface_opacity(true));
                combos.push(Combo {
                    label: format!(
                        "{}/{mode:?}/{}",
                        base.title(),
                        if translucent { "translucent" } else { "opaque" }
                    ),
                    bezel: sirio.to_bezel_theme(),
                    sirio,
                });
            }
        }
    }
    combos
}

/// Looks up a field of bezel's `SyntaxPalette` by name; the palette of the Markdown code blocks
/// and the file view's both have these 24.
macro_rules! syntax_fields {
    ($($field:ident),* $(,)?) => {
        fn syntax_field(palette: &bezel_theme::SyntaxPalette, name: &str) -> Option<Hsla> {
            match name {
                $(stringify!($field) => Some(palette.$field),)*
                _ => None,
            }
        }
    };
}

syntax_fields!(
    comment,
    keyword,
    string,
    string_special,
    escape,
    number,
    boolean,
    type_name,
    type_builtin,
    constructor,
    function,
    function_builtin,
    macro_name,
    property,
    constant,
    variable,
    variable_special,
    parameter,
    operator,
    punctuation,
    tag,
    attribute,
    label,
    invalid,
);

/// The colour fields of bezel's `Theme` a row may name, each as `Theme.<field>`.
macro_rules! bezel_colours {
    ($($field:ident),* $(,)?) => {
        fn bezel_colour(theme: &bezel_theme::Theme, name: &str) -> Option<Hsla> {
            match name {
                $(stringify!($field) => Some(theme.$field),)*
                _ => None,
            }
        }
    };
}

bezel_colours!(
    bg,
    surface,
    surface_raised,
    input_bg,
    element_hover,
    border,
    text,
    text_muted,
    text_faint,
    text_dim,
    solid,
    on_solid,
    success,
    danger,
    ring,
);

/// The radius helpers and constants of bezel's `Theme`, evaluated live. The helpers read bezel's
/// stored base radius, which only bezel's own `Theme::install` sets: Sirio never calls it.
fn bezel_radius(name: &str) -> Option<f32> {
    Some(match name {
        "BASE_RADIUS" => bezel_theme::Theme::BASE_RADIUS,
        "BASE_RADIUS*0.5" => bezel_theme::Theme::BASE_RADIUS * 0.5,
        "panel_radius()" => bezel_theme::Theme::panel_radius(),
        "control_radius()" => bezel_theme::Theme::control_radius(),
        "button_radius()" => bezel_theme::Theme::button_radius(),
        "surface_radius()" => bezel_theme::Theme::surface_radius(),
        _ => return None,
    })
}

/// The spacing steps of bezel's `Theme`.
fn bezel_length(name: &str) -> Option<f32> {
    Some(match name {
        "SPACE_XS" => bezel_theme::Theme::SPACE_XS,
        "SPACE_SM" => bezel_theme::Theme::SPACE_SM,
        "SPACE_MD" => bezel_theme::Theme::SPACE_MD,
        "SPACE_LG" => bezel_theme::Theme::SPACE_LG,
        _ => return None,
    })
}

/// A bezel read, evaluated in one combination. `None` is a name this table does not know.
fn read_side(name: &str, combo: &Combo) -> Option<Value> {
    if let Some(field) = name.strip_prefix("Theme.syntax.") {
        return syntax_field(&combo.bezel.syntax, field).map(Value::Colour);
    }
    if let Some(field) = name.strip_prefix("SyntaxPalette(file).") {
        return syntax_field(&combo.sirio.syntax_palette(), field).map(Value::Colour);
    }
    if let Some(alpha) = call_argument(name, "Theme.ink(") {
        return Some(Value::Colour(combo.bezel.ink(alpha?)));
    }
    if let Some(alpha) = call_argument(name, "ink(") {
        return Some(Value::Colour(bezel_theme::ink(alpha?)));
    }
    if name == "Theme.card_glass_bg()" {
        return Some(Value::Colour(combo.bezel.card_glass_bg()));
    }
    if name == "Theme.card_glass_bg()@macos" {
        // The branch `card_glass_bg` takes where `is_glass()` holds, transcribed from
        // rust/vendor/bezel_theme/src/theme/glass.rs:104-110: `self.surface.opacity(0.40)`. On macOS
        // `is_glass()` holds in every combination, because bezel's frost alpha stays at
        // `Theme::GLASS_ALPHA` (0.80 there, layout.rs:41) and only `Theme::install` changes it. The
        // proof runs on Linux, where `card_glass_bg()` takes the other branch, so this one is
        // written out instead of called.
        return Some(Value::Colour(combo.bezel.surface.opacity(0.40)));
    }
    if let Some(field) = name.strip_prefix("Theme.") {
        return bezel_colour(&combo.bezel, field).map(Value::Colour);
    }
    if let Some(radius) = bezel_radius(name) {
        return Some(Value::Radius(radius));
    }
    bezel_length(name).map(Value::Length)
}

/// `Some(alpha)` for `<prefix><alpha>)`, `Some(None)` when the alpha is not a number, `None` when
/// the name is not a call to `prefix`.
fn call_argument(name: &str, prefix: &str) -> Option<Option<f32>> {
    let inner = name.strip_prefix(prefix)?.strip_suffix(')')?;
    Some(inner.parse().ok())
}

/// A Sirio token, evaluated in one combination. `None` is a name that does not resolve: not in
/// this table, or not added to `sirio_theme` yet.
fn sirio_side(name: &str, combo: &Combo) -> Option<Value> {
    let theme = &combo.sirio;
    if let Some(token) = name.strip_prefix("ely.") {
        return Palette::NAMES
            .contains(&token)
            .then(|| Value::Colour(theme.colors.ely.token(token)));
    }
    if let Some(token) = name.strip_prefix("sirio.") {
        return theme
            .colors
            .sirio
            .named()
            .into_iter()
            .find(|(field, _)| *field == token)
            .map(|(_, colour)| Value::Colour(colour));
    }
    if let Some(field) = name.strip_prefix("radii.") {
        let radii = &theme.radii;
        return Some(Value::Radius(
            match field {
                "shell_panel" => radii.shell_panel,
                "chip" => radii.chip,
                "chip_active" => radii.chip_active,
                "control" => radii.control,
                "row_card" => radii.row_card,
                "code_block" => radii.code_block,
                "toast" => radii.toast,
                "user_pill" => radii.user_pill,
                "composer" => radii.composer,
                _ => return None,
            }
            .as_f32(),
        ));
    }
    None
}

struct Row {
    line: usize,
    read: String,
    sirio: String,
    kind: Kind,
    status: Status,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Match,
    Pending,
}

/// What a row came to.
enum Outcome {
    /// Both sides resolve and agree everywhere.
    Equal,
    /// The Sirio side does not exist yet, as the row allows.
    Pending,
    Broken,
}

fn parse(table: &str, failures: &mut Vec<String>) -> Vec<Row> {
    let mut rows = Vec::new();
    for (index, text) in table.lines().enumerate() {
        let line = index + 1;
        if text.trim().is_empty() || text.starts_with('#') {
            continue;
        }
        let columns: Vec<&str> = text.split('\t').collect();
        if columns.first() == Some(&"read") && columns.get(1) == Some(&"sirio") {
            continue;
        }
        let [read, sirio, kind, sites, status] = columns[..] else {
            failures.push(format!(
                "BROKEN line {line}: {} columns, expected 5 (read, sirio, kind, sites, status)",
                columns.len()
            ));
            continue;
        };
        let kind = match kind {
            "colour" => Some(Kind::Colour),
            "radius" => Some(Kind::Radius),
            "length" => Some(Kind::Length),
            other => {
                failures.push(format!(
                    "BROKEN line {line} {read}: kind '{other}' is not colour, radius or length"
                ));
                None
            }
        };
        let status = match status {
            "match" => Some(Status::Match),
            "pending" => Some(Status::Pending),
            other => {
                failures.push(format!(
                    "BROKEN line {line} {read}: status '{other}' is not match or pending"
                ));
                None
            }
        };
        if sites.trim().is_empty() {
            failures.push(format!("BROKEN line {line} {read}: no sites"));
        }
        if let (Some(kind), Some(status)) = (kind, status) {
            rows.push(Row {
                line,
                read: read.into(),
                sirio: sirio.into(),
                kind,
                status,
            });
        }
    }
    rows
}

fn main() -> ExitCode {
    let path = std::env::args()
        .nth(1)
        .expect("usage: theme_mapping <mapping.tsv>");
    let table = std::fs::read_to_string(&path).expect("read the mapping table");
    let mut failures = Vec::new();
    let rows = parse(&table, &mut failures);
    let combos = combinations();

    // Held for the whole run: the free `ink` reads a process-wide appearance.
    let appearance_guard = bezel_theme::lock_appearance();
    let mut outcomes: Vec<Outcome> = rows.iter().map(|_| Outcome::Equal).collect();
    let mut details: Vec<Vec<String>> = rows.iter().map(|_| Vec::new()).collect();
    for combo in &combos {
        combo.sirio.sync_appearance();
        for (index, row) in rows.iter().enumerate() {
            let lines = &mut details[index];
            let Some(read) = read_side(&row.read, combo) else {
                if lines.is_empty() {
                    lines.push(format!(
                        "BROKEN {}: the read name is not in this example's table",
                        row.read
                    ));
                }
                outcomes[index] = Outcome::Broken;
                continue;
            };
            if read.kind() != row.kind {
                if lines.is_empty() {
                    lines.push(format!(
                        "BROKEN {}: the row says {} and the read is {}",
                        row.read,
                        row.kind,
                        read.kind()
                    ));
                }
                outcomes[index] = Outcome::Broken;
                continue;
            }
            let Some(sirio) = sirio_side(&row.sirio, combo) else {
                let allowed = row.status == Status::Pending || row.sirio.starts_with("new:");
                if allowed {
                    if !matches!(outcomes[index], Outcome::Broken) {
                        outcomes[index] = Outcome::Pending;
                    }
                } else {
                    if lines.is_empty() {
                        lines.push(format!(
                            "BROKEN {} -> {}: the Sirio name is not in this example's table",
                            row.read, row.sirio
                        ));
                    }
                    outcomes[index] = Outcome::Broken;
                }
                continue;
            };
            if sirio.kind() != row.kind {
                if lines.is_empty() {
                    lines.push(format!(
                        "BROKEN {} -> {}: the row says {} and the Sirio side is {}",
                        row.read,
                        row.sirio,
                        row.kind,
                        sirio.kind()
                    ));
                }
                outcomes[index] = Outcome::Broken;
                continue;
            }
            let (old, new) = (read.quantised(), sirio.quantised());
            if old != new {
                lines.push(format!(
                    "BROKEN {} -> {} in {}: bezel {old}, sirio {new}",
                    row.read, row.sirio, combo.label
                ));
                outcomes[index] = Outcome::Broken;
            }
        }
    }
    bezel_theme::set_current_appearance(bezel_theme::Appearance::Dark);
    drop(appearance_guard);

    let mut pending = 0;
    for ((row, outcome), lines) in rows.iter().zip(&outcomes).zip(&details) {
        let verdict = match outcome {
            Outcome::Equal => "equal  ",
            Outcome::Pending => {
                pending += 1;
                "pending"
            }
            Outcome::Broken => "BROKEN ",
        };
        println!(
            "{verdict} {} -> {} [{}, line {}]",
            row.read, row.sirio, row.kind, row.line
        );
        for line in lines {
            println!("{line}");
        }
    }
    for failure in &failures {
        println!("{failure}");
    }
    let broken = !failures.is_empty()
        || outcomes
            .iter()
            .any(|outcome| matches!(outcome, Outcome::Broken));
    if broken {
        println!("THEME MAPPING BROKEN");
        return ExitCode::FAILURE;
    }
    println!(
        "THEME MAPPING HOLDS ({} rows × {} combinations, {pending} pending)",
        rows.len(),
        combos.len()
    );
    ExitCode::SUCCESS
}
