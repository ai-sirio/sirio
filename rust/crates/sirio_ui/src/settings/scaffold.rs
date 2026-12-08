// Ported from bezel-ui 0.1.4 (MIT); see THIRD_PARTY_NOTICES.md.
//! The settings page skeleton: the headline and its subtitle, the section
//! card, its rows, and the status dot they share. The rhythm every settings
//! page is drawn in, so a spacing change is a one-file change.
//!
//! Everything returns a plain `Div` (or a refinement) for the page to chain
//! its own ids, selectors and click handlers onto. Hover is the caller's:
//! gpui panics on a second `hover`, so [`card_row_hover`] is the default wash
//! for the caller to hand to `.hover(..)`.

use gpui::{AnyElement, Div, Hsla, SharedString, StyleRefinement, div, prelude::*, px};
use sirio_theme::{Theme, Typography};

pub(crate) trait Scaffolding {
    /// Page headline row: a semibold title (16 px at the default interface font size).
    fn page_header(&self, title: impl Into<SharedString>, typography: &Typography) -> Div;

    /// The subtitle under the headline: 13 px at the default size, muted.
    fn page_subtitle(&self, copy: impl Into<SharedString>, typography: &Typography) -> Div;

    /// The section card: bordered, rounded, and the card tone thinned to a
    /// translucent tint over glass ([`Theme::settings_card_fill`]), so it reads as
    /// frost on macOS instead of a solid slab.
    fn group_box(&self) -> Div;

    /// One card row. Rows past the first draw their own top border.
    fn card_row(&self, first: bool) -> Div;

    /// A row's title: 13.5 px at the default size, medium, truncating.
    fn row_title(&self, title: impl Into<SharedString>, typography: &Typography) -> Div;

    /// The quiet meta line under a row title: 11.5 px at the default size, muted,
    /// its fragments joined by dots.
    fn meta_line(&self, fragments: Vec<AnyElement>, typography: &Typography) -> Div;
}

impl Scaffolding for Theme {
    fn page_header(&self, title: impl Into<SharedString>, typography: &Typography) -> Div {
        div()
            .flex()
            .flex_row()
            .items_baseline()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(typography.scaled(16.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(self.sirio.title_text)
                    .child(title.into()),
            )
    }

    fn page_subtitle(&self, copy: impl Into<SharedString>, typography: &Typography) -> Div {
        div()
            .mt(px(4.0))
            .text_size(typography.scaled(13.0))
            .text_color(self.ely.fg_muted)
            .child(copy.into())
    }

    fn group_box(&self) -> Div {
        div()
            .mt(px(24.0))
            .rounded(self.radii.settings_card)
            .border_1()
            .border_color(self.ely.border)
            .bg(self.settings_card_fill(cfg!(target_os = "macos")))
            .overflow_hidden()
            .flex()
            .flex_col()
    }

    fn card_row(&self, first: bool) -> Div {
        div()
            .px(px(20.0))
            .py(px(14.0))
            .when(!first, |el| el.border_t_1().border_color(self.ely.border))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(14.0))
    }

    fn row_title(&self, title: impl Into<SharedString>, typography: &Typography) -> Div {
        div()
            .min_w_0()
            .truncate()
            .text_size(typography.scaled(13.5))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(self.sirio.title_text)
            .child(title.into())
    }

    fn meta_line(&self, fragments: Vec<AnyElement>, typography: &Typography) -> Div {
        let mut line = div()
            .mt(px(4.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_x(px(8.0))
            .gap_y(px(2.0))
            .text_size(typography.scaled(11.5))
            .text_color(self.ely.fg_muted.opacity(0.65));
        let mut first = true;
        for fragment in fragments {
            if !first {
                line = line.child(
                    div()
                        .text_color(self.ely.fg_muted.opacity(0.3))
                        .child(SharedString::from("·")),
                );
            }
            line = line.child(fragment);
            first = false;
        }
        line
    }
}

/// The default card-row hover wash, for the caller to hand to `.hover(..)`. The wash is the
/// theme's ink, so it follows the theme the row is drawn with.
pub(crate) fn card_row_hover(
    theme: &Theme,
) -> impl Fn(StyleRefinement) -> StyleRefinement + 'static {
    let wash = theme.ink(0.015);
    move |style| style.bg(wash)
}

/// A small state dot, the bead on a row. It takes its tone from the caller, so
/// the meaning stays with the caller's domain.
pub(crate) fn status_dot(tone: Hsla) -> Div {
    div().flex_none().size(px(6.0)).rounded_full().bg(tone)
}
