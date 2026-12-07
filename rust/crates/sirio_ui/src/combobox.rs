// Ported from bezel-ui 0.1.4 (MIT); see THIRD_PARTY_NOTICES.md.
//! [`Combobox`]: a select you can type into. The closed face of a select over
//! an anchored menu whose rows narrow as you search.
//!
//! An entity because it owns the query field. It hangs under a trigger and
//! remembers what was chosen. The query is Ely's [`TextInput`], hosted under
//! the `Combobox` key context so the navigation keys below outrank the
//! field's own Up, Down and Enter (see [`init`]).
//!
//! ```ignore
//! combobox::init(cx);   // once, at startup, after `ely::init`
//! let language = cx.new(|cx| Combobox::new(vec!["Rust".into()], "Language", cx));
//! cx.subscribe(&language, |_, _, event, _| match event {
//!     ComboboxEvent::Selected(index) => { /* item `index` */ }
//! })
//! .detach();
//! ```

use ely_gpui_component::{
    forms::{Input, InputEvent, TextInput},
    primitives::{Icon, IconName},
    theme::{ActiveTheme as _, IconSize},
};
use gpui::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, Pixels,
    SharedString, Window, actions, canvas, div, prelude::*, px,
};

use crate::popup::{Filter, HANG_GAP, Popup, hang_below, menu_card, menu_row, reap_popup};

actions!(
    sirio_combobox,
    [SelectNext, SelectPrevious, Confirm, Dismiss]
);

/// The key context the combobox claims. It wraps the query field's own
/// context, so typing goes to the field while navigation keys fall through.
pub const KEY_CONTEXT: &str = "Combobox";

/// Install the combobox's navigation bindings. Call once, at startup.
///
/// Ely's field binds Up, Down and Enter in its own context, one level deeper
/// than the combobox's. A binding of the same depth registered later wins, so
/// Ely's keys are installed first (`ely::init`, a no-op once done) and the
/// combobox's follow; the query field names this context as its host.
pub fn init(cx: &mut App) {
    crate::ely::init(cx);
    let ctx = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, ctx),
        KeyBinding::new("up", SelectPrevious, ctx),
        KeyBinding::new("enter", Confirm, ctx),
        KeyBinding::new("escape", Dismiss, ctx),
        KeyBinding::new("ctrl-n", SelectNext, ctx),
        KeyBinding::new("ctrl-p", SelectPrevious, ctx),
    ]);
}

/// What the combobox reports. The index is into the ORIGINAL item list, never
/// into the filtered view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComboboxEvent {
    Selected(usize),
}

pub struct Combobox {
    query: Entity<TextInput>,
    filter: Filter,
    menu: Popup<()>,
    chosen: Option<usize>,
    placeholder: SharedString,
    /// The trigger's laid-out width, measured last frame: the menu matches
    /// it. An anchored layer sizes to its own content, so without measuring,
    /// a combobox's menu could not line up with its face.
    trigger_width: Option<Pixels>,
    focus_handle: FocusHandle,
}

impl EventEmitter<ComboboxEvent> for Combobox {}

impl Combobox {
    pub fn new(
        items: Vec<SharedString>,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| {
            TextInput::detached(cx)
                .placeholder("Search\u{2026}")
                .host_context(KEY_CONTEXT)
        });
        cx.subscribe(&query, |combobox, query, event: &InputEvent, cx| {
            if *event != InputEvent::Changed {
                return;
            }
            let query = query.read(cx).text().to_owned();
            combobox.filter.refilter(&query);
            cx.notify();
        })
        .detach();
        Self {
            query,
            filter: Filter::new(items),
            menu: Popup::default(),
            chosen: None,
            placeholder: placeholder.into(),
            trigger_width: None,
            // One stop per combobox: the query field is inside `menu_card`, so
            // it only joins the order while the menu is actually open.
            focus_handle: cx.focus_handle().tab_stop(true),
        }
    }

    /// Preselect an item: the value a form field starts with.
    pub fn with_selection(mut self, item: usize) -> Self {
        self.chosen = (item < self.filter.items().len()).then_some(item);
        self
    }

    pub fn selection(&self) -> Option<usize> {
        self.chosen
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The press note was taken on mouse-down: if the menu was mounted
        // then, this click is the dismissal, not a fresh open.
        if self.menu.take_press_was_open() {
            self.close(cx);
        } else {
            // A stale query would reopen the menu already narrowed.
            self.query
                .update(cx, |query, cx| query.reset_text("", cx));
            self.filter.refilter("");
            self.menu.open(());
            window.focus(&self.query.focus_handle(cx), cx);
            cx.notify();
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.menu.begin_close() {
            reap_popup(cx, |combobox: &mut Self| &mut combobox.menu);
        }
        cx.notify();
    }

    fn choose(&mut self, item: usize, cx: &mut Context<Self>) {
        self.chosen = Some(item);
        cx.emit(ComboboxEvent::Selected(item));
        self.close(cx);
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.filter.step(1);
        cx.notify();
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.filter.step(-1);
        cx.notify();
    }

    fn confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = self.filter.active_item() {
            self.choose(item, cx);
        }
    }

    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        self.close(cx);
    }

    fn card(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let colors = cx.theme().colors;
        let rows: Vec<gpui::AnyElement> = self
            .filter
            .filtered()
            .iter()
            .enumerate()
            .map(|(position, &item)| {
                let chosen = Some(item) == self.chosen;
                menu_row(
                    ("combobox-row", item),
                    Some(position) == self.filter.active(),
                    false,
                    cx,
                )
                .debug_selector(move || format!("combobox-row-{item}"))
                .when(chosen, |row| row.bg(colors.active))
                .on_click(cx.listener(move |combobox, _, _, cx| combobox.choose(item, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(self.filter.items()[item].clone()),
                )
                .into_any_element()
            })
            .collect();

        menu_card("combobox-card", cx)
            .w(self.trigger_width.unwrap_or(px(200.0)))
            .on_mouse_down_out(cx.listener(|combobox, _, _, cx| combobox.close(cx)))
            .child(div().mb_1().child(Input::new(&self.query)))
            .child(if rows.is_empty() {
                div()
                    .debug_selector(|| "combobox-no-matches".to_owned())
                    .px_2()
                    .py_1p5()
                    .text_color(colors.fg_muted)
                    .child("No matches")
                    .into_any_element()
            } else {
                div().flex().flex_col().children(rows).into_any_element()
            })
            .into_any_element()
    }
}

impl Focusable for Combobox {
    /// The query field holds focus while open; this is the context around it.
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Combobox {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *sirio_theme::Theme::get(cx);
        let open = self.menu.is_open() || self.menu.is_closing();
        let label = match self.chosen {
            Some(item) => self.filter.items()[item].clone(),
            None => self.placeholder.clone(),
        };
        let card = open.then(|| self.card(cx));
        let combobox = cx.entity().downgrade();

        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::dismiss))
            .relative()
            .w_full()
            // Records the trigger width for next frame's menu; the trigger is
            // always on screen before the menu opens, so it is never unset
            // when it matters.
            .child(
                canvas(
                    move |bounds, _, cx| {
                        combobox
                            .update(cx, |combobox, _| {
                                combobox.trigger_width = Some(bounds.size.width);
                            })
                            .ok();
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .id("combobox-trigger")
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|combobox, _, _, _| combobox.menu.note_trigger_press()),
                    )
                    .on_click(cx.listener(|combobox, _, window, cx| combobox.toggle(window, cx)))
                    .child(select_trigger(
                        &theme,
                        label,
                        open,
                        theme.typography.scaled(13.0),
                    )),
            )
            .when_some(card, |trigger, card| {
                trigger.child(hang_below(
                    "combobox-menu",
                    HANG_GAP,
                    card,
                    self.menu.closing_since(),
                    cx,
                ))
            })
    }
}

/// The closed face of a select: the current value and a chevron, shaped and
/// toned like a text field so a form of fields and selects reads as one
/// system. Ely has no such trigger, so it is drawn here from Sirio's tokens.
fn select_trigger(
    theme: &sirio_theme::Theme,
    label: SharedString,
    open: bool,
    text_size: gpui::Pixels,
) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(7.0))
        .rounded(theme.radii.select_trigger)
        .bg(theme.sirio.field_fill)
        .border_1()
        .border_color(if open {
            theme.sirio.ring
        } else {
            theme.ely.border
        })
        .text_size(text_size)
        .text_color(theme.sirio.select_value_text)
        .cursor_pointer()
        .child(div().min_w_0().truncate().child(label))
        .child(
            Icon::new(IconName::ChevronDown)
                .size(IconSize::Sm)
                .color(theme.ely.fg_muted),
        )
}
