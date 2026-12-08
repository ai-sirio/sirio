// Ported from bezel-ui 0.1.4 (MIT); see THIRD_PARTY_NOTICES.md.
//! A popup menu: the open state behind it, the searchable list a picker shows,
//! and the pieces every Sirio menu is drawn from.
//!
//! The state decides *whether* a popup is mounted and which row is active.
//! The drawing is Ely's: [`menu_card`] is its card, [`menu_row`] the frame of
//! a row, [`divider`] its separator, and [`hang_below`] / [`hang_above_at`]
//! float a card the way Ely's `menus::layer` does. The rows keep their own
//! children. A menu closes at once: the frame after `close` it is not mounted,
//! and there is no exit to play.

use ely_gpui_component::{
    menus::{panel_surface, row_frame},
    motion as ely_motion,
    primitives::{Raised, raise},
    theme::ActiveTheme as _,
};
use gpui::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, Div, ElementId, Pixels, Point,
    SharedString, Stateful, anchored, div, prelude::*, px,
};

// ---------------------------------------------------------------------------
// Popup — the open state
// ---------------------------------------------------------------------------

/// Whether a popup is open, and the state it carries while it is. Ely hosts
/// its own menus and keeps their open state to itself; Sirio reads this one
/// from several places (the native browser is hidden while a menu is up), so
/// it stays Sirio's. The popup closes at once: [`Self::close`] unmounts it,
/// and [`Self::is_open`], [`Self::get`] and [`Self::open_mut`] all read the
/// same thing.
pub struct Popup<T> {
    inner: Option<T>,
    /// Whether the popup was open when the current trigger press began — see
    /// [`Self::note_trigger_press`].
    pressed_while_open: bool,
}

impl<T> Default for Popup<T> {
    fn default() -> Self {
        Self {
            inner: None,
            pressed_while_open: false,
        }
    }
}

impl<T> Popup<T> {
    pub fn open(&mut self, value: T) {
        self.inner = Some(value);
    }

    pub fn is_open(&self) -> bool {
        self.inner.is_some()
    }

    /// The state while open: what a render path draws from.
    pub fn get(&self) -> Option<&T> {
        self.inner.as_ref()
    }

    pub fn open_mut(&mut self) -> Option<&mut T> {
        self.inner.as_mut()
    }

    /// Unmount now.
    pub fn close(&mut self) {
        self.inner = None;
    }

    /// Record, from the trigger's `capture_any_mouse_down`, whether this popup
    /// is open. The card's `on_mouse_down_out` runs in the capture phase of
    /// that same press and closes the popup, so a bubble listener on the
    /// trigger would find it already closed, and by click (mouse-up) time the
    /// click handler cannot tell "this press dismissed it; stay closed" from
    /// "open fresh": a plain toggle closes and reopens it. The trigger is
    /// painted before the card it hangs, so its capture listener runs before
    /// the card's.
    ///
    /// Call it for a left press only: gpui pairs a click with the left button
    /// alone, so another button's note would wait for a click that never
    /// comes. A keyboard activation (Enter or Space on a focused trigger) is a
    /// click with no press before it, so it finds no note and opens the popup.
    /// A left press released off its trigger makes no click either, and its
    /// note waits for the next left press on the trigger.
    pub fn note_trigger_press(&mut self) {
        self.pressed_while_open = self.inner.is_some();
    }

    /// Consume the press note: `true` when the press that produced the
    /// current click found the popup open — the click should leave it closed
    /// rather than reopen it.
    pub fn take_press_was_open(&mut self) -> bool {
        std::mem::take(&mut self.pressed_while_open)
    }
}

// ---------------------------------------------------------------------------
// Drawing — Ely's card, row frame and separator
// ---------------------------------------------------------------------------

/// The frame of one menu row: Ely's [`row_frame`] and, when the row can be
/// pressed, the hover wash. `current` is the row the keys have marked;
/// `disabled` draws the quiet colour and takes neither hover nor a pointer.
/// The hover snaps, as Ely's own rows do. What the row holds, and what a click
/// does, is the caller's.
pub fn menu_row(
    id: impl Into<ElementId>,
    current: bool,
    disabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let hover = cx.theme().colors.hover;
    row_frame(id, current, disabled, cx)
        .when(!disabled, |row| row.hover(move |style| style.bg(hover)))
}

/// The card a menu's rows sit on: Ely's [`panel_surface`], inset by `p_1` and
/// stacking what it holds. Its text is Ely's `fg`, so a plain child that sets
/// no colour of its own is not drawn in gpui's default black. It clips what it
/// holds to its own bounds, as bezel's card did, so a child too wide for it is
/// cut at the edge instead of painted over the page behind the menu. (Its own
/// shadow is not clipped, and nor is a layer raised from inside it.)
pub fn menu_card(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    panel_surface(id, cx)
        .p_1()
        .flex()
        .flex_col()
        .overflow_hidden()
        .text_color(cx.theme().colors.fg)
}

/// The label of a one-line menu row, treated as Ely's own rows treat theirs:
/// it takes the room the row has left and is cut with an ellipsis when it is
/// wider. A bare string in a flex row does neither, because gpui measures a
/// text's minimum width as its whole unwrapped line, so at a large interface
/// size it would run out of the card. Add a `debug_selector` to the result
/// where a test needs the label's own bounds.
pub fn menu_label(text: impl Into<SharedString>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .child(text.into())
}

/// The hairline between two groups of rows, Ely's separator.
pub fn divider(cx: &App) -> Div {
    div().h_px().my_1().bg(cx.theme().colors.border)
}

/// The gap, in pixels, between a trigger and the card [`hang_below`] opens
/// under it.
pub const HANG_GAP: Pixels = px(6.0);

/// Floats `content` under the `relative` element it is a child of, left-aligned
/// to it, `gap` below its bottom edge.
pub fn hang_below(
    id: impl Into<ElementId>,
    gap: Pixels,
    content: impl IntoElement,
    cx: &App,
) -> AnyElement {
    div()
        .absolute()
        .bottom_0()
        .left_0()
        .size_0()
        .child(hang(id.into(), Anchor::TopLeft, None, gap, content, cx))
        .into_any_element()
}

/// Like [`hang_below`], but right-aligned: the card's right edge is the
/// `relative` parent's right edge. For a trigger at the end of a row.
pub fn hang_below_end(
    id: impl Into<ElementId>,
    gap: Pixels,
    content: impl IntoElement,
    cx: &App,
) -> AnyElement {
    div()
        .absolute()
        .bottom_0()
        .right_0()
        .size_0()
        .child(hang(id.into(), Anchor::TopRight, None, gap, content, cx))
        .into_any_element()
}

/// Floats `content` over the window point `at`, its bottom-left corner there,
/// [`HANG_GAP`] above it: a completion popup over the caret that opened it.
/// `at` is a window point, as a caret measures, not one relative to a parent.
pub fn hang_above_at(
    id: impl Into<ElementId>,
    at: Point<Pixels>,
    content: impl IntoElement,
    cx: &App,
) -> AnyElement {
    hang(
        id.into(),
        Anchor::BottomLeft,
        Some(at),
        HANG_GAP,
        content,
        cx,
    )
    .into_any_element()
}

/// The layer both hang over the page, drawn as Ely's `menus::layer` draws its
/// own: kept inside the window with a margin, occluding what is under it, its
/// opacity easing in, raised over the page by Ely's [`raise`]. `gap` is the
/// room between the anchor corner and the card, on the side facing it. A press
/// outside the card is the host's to handle, on the card.
fn hang(
    id: ElementId,
    anchor: Anchor,
    at: Option<Point<Pixels>>,
    gap: Pixels,
    content: impl IntoElement,
    cx: &App,
) -> Raised {
    let enter = Animation::new(ely_motion::duration(ely_motion::FAST, cx))
        .with_easing(ely_motion::ease_out_cubic);
    let body = div()
        .occlude()
        .map(|body| match anchor {
            Anchor::BottomLeft | Anchor::BottomRight => body.pb(gap),
            _ => body.pt(gap),
        })
        .child(content)
        .with_animation((id.clone(), "in"), enter, |body, t| body.opacity(t));
    let placed = anchored()
        .anchor(anchor)
        .snap_to_window_with_margin(px(8.0))
        .map(|placed| match at {
            Some(at) => placed.position(at),
            None => placed,
        })
        .child(body);
    raise((id, "layer"), placed).with_priority(1)
}

// ---------------------------------------------------------------------------
// Pure reducers
// ---------------------------------------------------------------------------

/// Step the active row of a menu: wraps at both ends; `None` enters at the
/// edge matching the direction. Empty menus stay `None`.
fn menu_step(active: Option<usize>, count: usize, delta: isize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let count_i = count as isize;
    let next = match active {
        None => {
            if delta >= 0 {
                0
            } else {
                count_i - 1
            }
        }
        Some(at) => (at as isize + delta).rem_euclid(count_i),
    };
    Some(next as usize)
}

/// Match rank of a label against a query: `0` prefix match, `1` substring,
/// `None` no match. Case-insensitive; an empty query matches everything at
/// rank 1 (input order preserved).
fn match_rank(query: &str, label: &str) -> Option<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(1);
    }
    let label = label.to_lowercase();
    if label.starts_with(&query) {
        Some(0)
    } else if label.contains(&query) {
        Some(1)
    } else {
        None
    }
}

/// Filter + rank labels for a search query: prefix matches first, then
/// substring matches, stable within each rank. Returns indices into `labels`.
fn filter_indices<S: AsRef<str>>(query: &str, labels: &[S]) -> Vec<usize> {
    let mut ranked: Vec<(usize, usize)> = labels
        .iter()
        .enumerate()
        .filter_map(|(ix, label)| match_rank(query, label.as_ref()).map(|rank| (rank, ix)))
        .collect();
    ranked.sort_by_key(|&(rank, ix)| (rank, ix));
    ranked.into_iter().map(|(_, ix)| ix).collect()
}

/// The state behind a searchable list: the items, the ranked view of them, and
/// which row of that view is active. Shared by every picker — the slash and
/// mention menus — so the mapping below is written once.
pub struct Filter {
    items: Vec<SharedString>,
    /// Indices into `items`, ranked by [`filter_indices`].
    filtered: Vec<usize>,
    /// Position within `filtered`, not within `items`.
    active: Option<usize>,
}

impl Filter {
    pub fn new(items: Vec<SharedString>) -> Self {
        let filtered: Vec<usize> = (0..items.len()).collect();
        let active = (!filtered.is_empty()).then_some(0);
        Self {
            items,
            filtered,
            active,
        }
    }

    pub fn items(&self) -> &[SharedString] {
        &self.items
    }

    /// The ranked view: indices into [`Self::items`], in display order.
    pub fn filtered(&self) -> &[usize] {
        &self.filtered
    }

    /// The highlighted row's position in the FILTERED view — what a renderer
    /// compares each row against.
    pub fn active(&self) -> Option<usize> {
        self.active
    }

    /// Re-rank against `query`, re-entering the list at the top: after
    /// narrowing, the best match should be one Enter away.
    pub fn refilter(&mut self, query: &str) {
        self.filtered = filter_indices(query, &self.items);
        self.active = (!self.filtered.is_empty()).then_some(0);
    }

    pub fn step(&mut self, delta: isize) {
        self.active = menu_step(self.active, self.filtered.len(), delta);
    }

    /// The item confirming right now would pick — an index into
    /// [`Self::items`], never into the filtered view. Confusing the two is the
    /// defining bug of a filtered list: it only appears once a query narrows
    /// the rows, and then every selection picks the wrong thing.
    pub fn active_item(&self) -> Option<usize> {
        self.active
            .and_then(|position| self.filtered.get(position))
            .copied()
    }
}
