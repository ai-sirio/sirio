// Ported from bezel-theme 0.1.4 (MIT), `theme/syntax.rs`: the field list of `SyntaxPalette` and
// the assignment of its hues in `SyntaxPalette::dark` and `SyntaxPalette::light`. See
// THIRD_PARTY_NOTICES.md.
//! The colours source code is painted with, in two palettes.
//!
//! Sirio draws code in two places, and the two do not share colours (unifying them would be a
//! visible change, so it is left alone):
//! - the file view paints with [`Theme::syntax_colors`], Zed's One Dark and One Light hues;
//! - the Markdown code blocks (chat, Preview) paint with [`Theme::markdown_code_syntax`], the
//!   palette bezel's branded theme resolves.
//!
//! A token kind picks its colour from a [`SyntaxColors`] in `sirio_ui`, where the highlighter's
//! kinds live.

use gpui::Hsla;

use crate::{Appearance, Theme, opaque_hsla, zed_syntax};

/// One colour per token kind a highlighter can name. The fields are the kinds, in the order
/// bezel's `SyntaxPalette` lists them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyntaxColors {
    pub comment: Hsla,
    pub keyword: Hsla,
    pub string: Hsla,
    pub string_special: Hsla,
    pub escape: Hsla,
    pub number: Hsla,
    pub boolean: Hsla,
    pub type_name: Hsla,
    pub type_builtin: Hsla,
    pub constructor: Hsla,
    pub function: Hsla,
    pub function_builtin: Hsla,
    pub macro_name: Hsla,
    pub property: Hsla,
    pub constant: Hsla,
    pub variable: Hsla,
    pub variable_special: Hsla,
    pub parameter: Hsla,
    pub operator: Hsla,
    pub punctuation: Hsla,
    pub tag: Hsla,
    pub attribute: Hsla,
    pub label: Hsla,
    pub invalid: Hsla,
}

impl Theme {
    /// The palette the file editor paints source tokens with: Zed's One Dark and One Light
    /// hues (see `zed_syntax`), and four entries that stay the theme's own so that the
    /// palette tracks the base colour: `variable` and `parameter` take the body text,
    /// `punctuation` the dimmed text and `invalid` the danger colour.
    pub fn syntax_colors(&self) -> SyntaxColors {
        use zed_syntax::*;
        let dark = self.appearance == Appearance::Dark;
        let pick = |on_dark: u32, on_light: u32| opaque_hsla(if dark { on_dark } else { on_light });
        let red = pick(DARK_RED, LIGHT_RED);
        let orange = pick(DARK_ORANGE, LIGHT_ORANGE);
        let yellow = pick(DARK_YELLOW, LIGHT_YELLOW);
        let green = pick(DARK_GREEN, LIGHT_GREEN);
        let cyan = pick(DARK_CYAN, LIGHT_CYAN);
        let blue = pick(DARK_BLUE, LIGHT_BLUE);
        let purple = pick(DARK_PURPLE, LIGHT_PURPLE);
        let comment = pick(DARK_COMMENT, LIGHT_COMMENT);
        // The theme's own, so a base-colour change still moves the text.
        let text = self.colors.ely.fg;
        let dimmed = self.colors.ely.fg_subtle;

        SyntaxColors {
            comment,
            keyword: purple,
            string: green,
            string_special: cyan,
            escape: cyan,
            number: orange,
            boolean: orange,
            type_name: yellow,
            type_builtin: yellow,
            constructor: yellow,
            function: blue,
            function_builtin: blue,
            macro_name: purple,
            property: red,
            constant: orange,
            variable: text,
            variable_special: red,
            parameter: text,
            operator: cyan,
            // Muted on purpose: brackets and commas are structure, and painting them at full
            // strength is what makes a dense line read as noise.
            punctuation: dimmed,
            tag: red,
            attribute: orange,
            label: orange,
            invalid: self.colors.ely.danger,
        }
    }

    /// The palette Markdown code blocks paint with: five hues (keywords and functions, special
    /// strings and escapes, strings and constants, literals and types, invalid tokens) that
    /// bezel took from its git-graph lanes at 72% saturation, with light-mode values dark
    /// enough to read as text on white.
    ///
    /// bezel's `SyntaxPalette::dark` and `SyntaxPalette::light` assign the same hues to the
    /// same kinds and differ in the values they are fed, so one assignment serves both. The
    /// values are frozen per base colour and appearance in `presets.rs`: the text and the
    /// comment carry the base colour's tint, the four hues and the red do not.
    pub fn markdown_code_syntax(&self) -> SyntaxColors {
        let sirio = &self.colors.sirio;
        let (text, comment) = (sirio.markdown_code_text, sirio.markdown_code_comment);
        let keyword_function = sirio.markdown_code_keyword_function;
        let special_escape = sirio.markdown_code_special_escape;
        let string_constant = sirio.markdown_code_string_constant;
        let literal_type = sirio.markdown_code_literal_type;
        let invalid = sirio.markdown_code_invalid;
        SyntaxColors {
            comment,
            keyword: keyword_function,
            string: string_constant,
            string_special: special_escape,
            escape: special_escape,
            number: literal_type,
            boolean: literal_type,
            type_name: literal_type,
            type_builtin: string_constant,
            constructor: literal_type,
            function: keyword_function,
            function_builtin: special_escape,
            macro_name: special_escape,
            property: literal_type,
            constant: string_constant,
            variable: text,
            variable_special: special_escape,
            parameter: text,
            operator: text,
            punctuation: text,
            tag: special_escape,
            attribute: literal_type,
            label: literal_type,
            invalid,
        }
    }
}
