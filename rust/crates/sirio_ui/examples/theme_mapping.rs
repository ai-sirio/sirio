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
//! - a `sirio` name does not resolve, unless the row is `pending` or the name starts with
//!   `new:`: a token the migration has yet to add counts as pending, not as a failure. A `new:`
//!   prefix is stripped before the name is looked up, so a token that exists is compared whatever
//!   the row says;
//! - a `sirio` name is in a namespace whose members are fixed, and is not one of them (`ely.` is
//!   checked against Ely's `Palette::NAMES`, `spacing::` against its four steps, `syntax_colors.`
//!   and `markdown_code_syntax.` against the 24 token kinds), or is in no namespace this file knows:
//!   that is a typo, and a pending row does not excuse it;
//! - a row has other than five columns, or a kind or status outside those each allows;
//! - the kind says one thing and a side evaluates to another (a colour for a radius, say);
//! - the table has no rows at all.
//!
//! The bezel side is evaluated on `Theme::to_bezel_theme()` for fields and methods, and through
//! the process-wide mirrors for what has no `cx`: the free `ink(alpha)` follows the appearance
//! that `Theme::sync_appearance` pushes, and the radius helpers follow bezel's stored base radius
//! (never set by Sirio, so bezel's default, 8 px). The mirror is process-wide, so the run holds
//! `bezel_theme::lock_appearance()` throughout and leaves it on Dark.
//!
//! The code-palette rows go through the function the UI calls: `color(kind)`, on bezel's
//! `SyntaxPalette` for the bezel side and `sirio_ui::syntax_color::SyntaxColorsExt::color` for
//! the Sirio side, once for each of the 24 token kinds, so that an arm of either that returns the
//! wrong field goes red. `Theme.syntax.<field>` is the Markdown code palette (against
//! `markdown_code_syntax.<field>`); `SyntaxPalette(file).<field>` evaluates
//! `Theme::syntax_palette()`, which is what the file view reads today (against
//! `syntax_colors.<field>`).
//!
//! The settings card's fill depends on the platform on the bezel side (`card_glass_bg()` takes its
//! frosted branch on macOS only), so both branches are written out and the proof gives the same
//! verdict on every host: `Theme.card_glass_bg()@opaque` and `Theme.card_glass_bg()@macos`, against
//! `settings_card_fill(false)` and `settings_card_fill(true)`.
//!
//! Evidence for docs/testing/theme-single-source/README.md.
//!
//!     cargo run -p sirio_ui --example theme_mapping -- <mapping.tsv>

use std::fmt;
use std::process::ExitCode;

use ely_gpui_component::theme::Palette;
use gpui::{Hsla, WindowAppearance};
use sirio_syntax::HighlightKind;
use sirio_theme::{BaseColor, Theme, ThemeMode, spacing};
use sirio_ui::syntax_color::SyntaxColorsExt;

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

/// Every token kind, which a code-palette row names by its field: `type_name` is
/// `HighlightKind::TypeName`. The match in `SyntaxColorsExt::color` is exhaustive, so a kind
/// missing from this list is a row that cannot be evaluated, not a kind that passes unseen.
const KINDS: [HighlightKind; 24] = [
    HighlightKind::Comment,
    HighlightKind::Keyword,
    HighlightKind::String,
    HighlightKind::StringSpecial,
    HighlightKind::Escape,
    HighlightKind::Number,
    HighlightKind::Boolean,
    HighlightKind::TypeName,
    HighlightKind::TypeBuiltin,
    HighlightKind::Constructor,
    HighlightKind::Function,
    HighlightKind::FunctionBuiltin,
    HighlightKind::MacroName,
    HighlightKind::Property,
    HighlightKind::Constant,
    HighlightKind::Variable,
    HighlightKind::VariableSpecial,
    HighlightKind::Parameter,
    HighlightKind::Operator,
    HighlightKind::Punctuation,
    HighlightKind::Tag,
    HighlightKind::Attribute,
    HighlightKind::Label,
    HighlightKind::Invalid,
];

/// The kind a code-palette row's field names: the kind's own name in snake case, so that no table
/// of this file can pair a field with the wrong kind.
fn kind_of(field: &str) -> Option<HighlightKind> {
    KINDS
        .into_iter()
        .find(|kind| snake_case(&format!("{kind:?}")) == field)
}

fn snake_case(camel: &str) -> String {
    let mut out = String::new();
    for (index, ch) in camel.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if index > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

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
        return Some(Value::Colour(combo.bezel.syntax.color(kind_of(field)?)));
    }
    if let Some(field) = name.strip_prefix("SyntaxPalette(file).") {
        return Some(Value::Colour(
            combo.sirio.syntax_palette().color(kind_of(field)?),
        ));
    }
    if let Some(alpha) = call_argument(name, "Theme.ink(") {
        return Some(Value::Colour(combo.bezel.ink(alpha?)));
    }
    if let Some(alpha) = call_argument(name, "ink(") {
        return Some(Value::Colour(bezel_theme::ink(alpha?)));
    }
    // `card_glass_bg()` takes one branch where `is_glass()` holds and another where it does not
    // (rust/vendor/bezel_theme/src/theme/glass.rs:104-110), and `is_glass()` follows the platform:
    // bezel's frost alpha is `Theme::GLASS_ALPHA`, 0.80 on macOS and 1.0 elsewhere (layout.rs:41),
    // and only bezel's own `Theme::install` changes it, which Sirio never calls. Calling it here
    // would give a different answer on each host, so both branches are written out.
    if name == "Theme.card_glass_bg()@opaque" {
        // `else { self.surface }`.
        return Some(Value::Colour(combo.bezel.surface));
    }
    if name == "Theme.card_glass_bg()@macos" {
        // `if self.is_glass() { self.surface.opacity(0.40) }`: on macOS `is_glass()` holds in every
        // combination, translucent or not.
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
    Some(call_argument_text(name, prefix)?.parse().ok())
}

/// The text between `<prefix>` and the closing `)`, when the name is a call to `prefix`.
fn call_argument_text<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    name.strip_prefix(prefix)?.strip_suffix(')')
}

/// What a Sirio name came to in one combination.
enum Resolution {
    Value(Value),
    /// A name of Sirio's own that does not exist yet: a row may allow it (`pending`, `new:`).
    NotYet,
    /// A name that cannot exist, so no row excuses it: a typo.
    Invalid(String),
}

/// A Sirio token, evaluated in one combination. A leading `new:` is stripped first: it says the
/// token may not exist yet, and a token that does is compared like any other.
fn sirio_side(name: &str, combo: &Combo) -> Resolution {
    let theme = &combo.sirio;
    let name = name.strip_prefix("new:").unwrap_or(name);
    if let Some(token) = name.strip_prefix("ely.") {
        return if Palette::NAMES.contains(&token) {
            Resolution::Value(Value::Colour(theme.colors.ely.token(token)))
        } else {
            Resolution::Invalid(format!("'{token}' is not a token of Ely's Palette"))
        };
    }
    if let Some(token) = name.strip_prefix("sirio.") {
        return theme
            .colors
            .sirio
            .named()
            .into_iter()
            .find(|(field, _)| *field == token)
            .map_or(Resolution::NotYet, |(_, colour)| {
                Resolution::Value(Value::Colour(colour))
            });
    }
    if let Some(field) = name.strip_prefix("radii.") {
        let radii = &theme.radii;
        return match field {
            "shell_panel" => Some(radii.shell_panel),
            "chip" => Some(radii.chip),
            "chip_active" => Some(radii.chip_active),
            "control" => Some(radii.control),
            "row_card" => Some(radii.row_card),
            "code_block" => Some(radii.code_block),
            "toast" => Some(radii.toast),
            "user_pill" => Some(radii.user_pill),
            "composer" => Some(radii.composer),
            "settings_controls_card" => Some(radii.settings_controls_card),
            "modal_sheet" => Some(radii.modal_sheet),
            "titlebar_button" => Some(radii.titlebar_button),
            "launcher_tile" => Some(radii.launcher_tile),
            "agent_tile" => Some(radii.agent_tile),
            "tool_run_box" => Some(radii.tool_run_box),
            "select_trigger" => Some(radii.select_trigger),
            "settings_card" => Some(radii.settings_card),
            _ => None,
        }
        .map_or(Resolution::NotYet, |radius| {
            Resolution::Value(Value::Radius(radius.as_f32()))
        });
    }
    if let Some(step) = name.strip_prefix("spacing::") {
        return match step {
            "XS" => Resolution::Value(Value::Length(spacing::XS)),
            "SM" => Resolution::Value(Value::Length(spacing::SM)),
            "MD" => Resolution::Value(Value::Length(spacing::MD)),
            "LG" => Resolution::Value(Value::Length(spacing::LG)),
            _ => Resolution::Invalid(format!(
                "'{step}' is not a step of spacing (XS, SM, MD, LG)"
            )),
        };
    }
    if let Some(alpha) = call_argument(name, "ink(") {
        return match alpha {
            Some(alpha) => Resolution::Value(Value::Colour(theme.ink(alpha))),
            None => Resolution::Invalid("the alpha of ink() is not a number".into()),
        };
    }
    if let Some(frosted) = call_argument_text(name, "settings_card_fill(") {
        return match frosted {
            "true" => Resolution::Value(Value::Colour(theme.settings_card_fill(true))),
            "false" => Resolution::Value(Value::Colour(theme.settings_card_fill(false))),
            other => Resolution::Invalid(format!(
                "settings_card_fill takes true or false, not '{other}'"
            )),
        };
    }
    for (namespace, palette) in [
        ("syntax_colors.", Theme::syntax_colors as fn(&Theme) -> _),
        ("markdown_code_syntax.", Theme::markdown_code_syntax),
    ] {
        if let Some(field) = name.strip_prefix(namespace) {
            return match kind_of(field) {
                Some(kind) => Resolution::Value(Value::Colour(palette(theme).color(kind))),
                None => Resolution::Invalid(format!("'{field}' is not one of the 24 token kinds")),
            };
        }
    }
    Resolution::Invalid(format!("'{name}' is in no namespace of Sirio's tokens"))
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
    if rows.is_empty() {
        failures.push("BROKEN: the table has no rows, so nothing was proved".into());
    }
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
            let sirio = match sirio_side(&row.sirio, combo) {
                Resolution::Value(sirio) => sirio,
                Resolution::NotYet => {
                    let allowed = row.status == Status::Pending || row.sirio.starts_with("new:");
                    if allowed {
                        if !matches!(outcomes[index], Outcome::Broken) {
                            outcomes[index] = Outcome::Pending;
                        }
                    } else {
                        if lines.is_empty() {
                            lines.push(format!(
                                "BROKEN {} -> {}: the Sirio name does not resolve",
                                row.read, row.sirio
                            ));
                        }
                        outcomes[index] = Outcome::Broken;
                    }
                    continue;
                }
                Resolution::Invalid(why) => {
                    if lines.is_empty() {
                        lines.push(format!("BROKEN {} -> {}: {why}", row.read, row.sirio));
                    }
                    outcomes[index] = Outcome::Broken;
                    continue;
                }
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
