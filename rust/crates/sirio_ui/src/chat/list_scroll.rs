//! The transcript's list: where it is scrolled to, the bar that moves it and the disc that
//! jumps to its tail.
//!
//! The bar is Ely's `layout::Scrollbar` over the list (`ScrollSource::List`), in a box of the
//! track's own size ([`Chat::render_transcript_bar`]). Ely sizes the thumb from the rows it
//! has measured and, through a drag, holds the end it found at the press; it does not freeze
//! the list's content height as the bar this one replaced did.

use ely_gpui_component::{layout::Scrollbar, theme::ActiveTheme as _};
use gpui::{
    AnyElement, App, Axis, Context, Empty, FollowMode, ListState, Window, div, prelude::*, px,
};

use super::Chat;

/// Whether the list's offset is at its scroll maximum, by the numbers the transcript's scrollbar
/// reads: the inequality gpui's layout uses to engage the tail again (within a pixel of the
/// maximum, with something to scroll), not the whole of its rule. gpui checks it at the layout
/// after a frame's render, once the rows in view are measured, and not while its anchor is
/// provisional (a row not ready to be measured; the transcript registers no readiness hook, so
/// it never is). This reads the maximum the layout before the render left, so it can say yes a
/// frame before gpui does, and it holds where `is_scrolled_to_end` answers `None` (rows never
/// drawn). The list element sets no padding of its own, so the scrollbar's maximum is gpui's
/// scroll maximum.
pub(super) fn sits_at_scroll_end(list: &ListState) -> bool {
    let max = list.max_offset_for_scrollbar().y;
    max > px(0.0) && -list.scroll_px_offset_for_scrollbar().y >= max - px(1.0)
}

impl Chat {
    /// The transcript's scrollbar: Ely's, drawn over the list in a box that is the track's own
    /// size (2 × Ely's scrollbar thickness) on the right edge of what it is laid over, 28 px
    /// below that container's top edge (the transcript's own top padding) and exactly as tall as
    /// the list's viewport. Ely measures the thumb's track from the viewport's height but draws
    /// it from its parent's top to its bottom, so a box that reached past the list (over the
    /// composer) would put the thumb off scale. The box carries the selector
    /// `chat-transcript-bar`: Ely gives every thumb one selector, which gpui keeps for the last
    /// one painted, so a test finds this bar by its box.
    ///
    /// Nothing is drawn while the content fits. The box is read from the list as the last frame
    /// left it, which is all a render pass can see; Ely asks for one more frame when the list's
    /// fresh layout disagrees, so the bar is right on the frame after it first appears.
    pub(super) fn render_transcript_bar(&self, window: &Window, cx: &App) -> AnyElement {
        let track = cx
            .theme()
            .scrollbar_thickness()
            .to_pixels(window.rem_size())
            * 2.0;
        div()
            .debug_selector(|| "chat-transcript-bar".into())
            .absolute()
            .top(px(28.0))
            .right_0()
            .w(track)
            .h(self.list_state.viewport_bounds().size.height)
            // Not `chat-transcript`, the id of the transcript beside it: Ely sets its id on the track,
            // and two elements of one id under one parent share their interaction state.
            .child(Scrollbar::new(
                "chat-transcript-bar",
                &self.list_state,
                Axis::Vertical,
            ))
            .into_any_element()
    }

    /// The "jump to latest" affordance, for a list: nothing while the
    /// reader is at the newest row (`Chat::at_newest_row`), a disc floating over the list's bottom
    /// edge once the reader scrolls away. Laid inside the transcript
    /// container (which is `relative`), so it is centred on the prose column
    /// rather than the pane.
    ///
    /// A click asks the list to follow again — `set_follow_mode(Tail)` both
    /// scrolls to the end and re-pins, the same contract the scroll handler
    /// in `Chat::new` restores when a wheel lands back on the tail.
    pub(crate) fn render_jump_to_latest(&self, cx: &mut Context<Self>) -> AnyElement {
        let fresh = (!self.at_newest_row()).then(|| self.fresh_since_left());
        #[cfg(debug_assertions)]
        self.jump_drawn.set(fresh);
        let Some(fresh) = fresh else {
            return Empty.into_any_element();
        };
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(8.0))
            .flex()
            .justify_center()
            .child(
                div()
                    .id("chat-jump-latest")
                    .debug_selector(|| "chat-jump-latest".into())
                    // Where the disc is, for the widget sweep: a webview may not cover it.
                    .child(self.disc_probe())
                    .child(ely_gpui_component::chat::ScrollToBottomButton::new(
                        "chat-latest-action",
                        fresh,
                        {
                            let chat = cx.entity();
                            move |_, cx| {
                                chat.update(cx, |chat, cx| {
                                    chat.list_state.set_follow_mode(FollowMode::Tail);
                                    cx.notify();
                                })
                            }
                        },
                    )),
            )
            .into_any_element()
    }
}
