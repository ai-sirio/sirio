// The arms of `SyntaxColorsExt::color` are copied from bezel-theme 0.1.4 (MIT),
// `SyntaxPalette::color` in `theme/syntax.rs`. See THIRD_PARTY_NOTICES.md.
//! Which colour of a [`SyntaxColors`] paints a token kind.
//!
//! The colours live in `sirio_theme`, which does not know the highlighter's kinds; this is
//! where the two meet. The method is named `color` so that a call site reads as it did
//! against bezel's `SyntaxPalette`: `colors.color(kind)`.

use gpui::Hsla;
use sirio_syntax::HighlightKind;
use sirio_theme::SyntaxColors;

/// `color(kind)` on [`SyntaxColors`].
pub(crate) trait SyntaxColorsExt {
    /// The colour for a token kind.
    fn color(&self, kind: HighlightKind) -> Hsla;
}

impl SyntaxColorsExt for SyntaxColors {
    fn color(&self, kind: HighlightKind) -> Hsla {
        match kind {
            HighlightKind::Comment => self.comment,
            HighlightKind::Keyword => self.keyword,
            HighlightKind::String => self.string,
            HighlightKind::StringSpecial => self.string_special,
            HighlightKind::Escape => self.escape,
            HighlightKind::Number => self.number,
            HighlightKind::Boolean => self.boolean,
            HighlightKind::TypeName => self.type_name,
            HighlightKind::TypeBuiltin => self.type_builtin,
            HighlightKind::Constructor => self.constructor,
            HighlightKind::Function => self.function,
            HighlightKind::FunctionBuiltin => self.function_builtin,
            HighlightKind::MacroName => self.macro_name,
            HighlightKind::Property => self.property,
            HighlightKind::Constant => self.constant,
            HighlightKind::Variable => self.variable,
            HighlightKind::VariableSpecial => self.variable_special,
            HighlightKind::Parameter => self.parameter,
            HighlightKind::Operator => self.operator,
            HighlightKind::Punctuation => self.punctuation,
            HighlightKind::Tag => self.tag,
            HighlightKind::Attribute => self.attribute,
            HighlightKind::Label => self.label,
            HighlightKind::Invalid => self.invalid,
        }
    }
}
