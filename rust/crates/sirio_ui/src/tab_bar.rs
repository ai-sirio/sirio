//! The centre-pane tab strip and its new-tab menu.

use ely_gpui_component::menus::{Hang, Menu, MenuItem, MenuPanel, layer};
use gpui::{
    Anchor, App, Bounds, Context, FocusHandle, KeyBinding, Pixels, Render, Window, actions,
    canvas, div, point, prelude::*, px, text,
};
use sirio_agents::{AgentAvailability, discover_availability};
use sirio_registry::LaunchSource;
use sirio_theme::Theme;
use std::cell::Cell;
use std::rc::Rc;

use crate::popup::{HANG_GAP, Popup, divider, menu_card, menu_label, menu_row};
use crate::sidebar::icons::{Icon, IconElement, IconSize};

/// The strip's content box: the 32 px strip less its inside hairline.
const HEIGHT: f32 = 31.0;
/// The strip's buttons: the `+`, and the collapse button right of it. Each
/// takes one `titlebar_control_frame` (this plus its 2 px right margin).
const STRIP_BUTTON: f32 = 24.0;
/// The rail's `+`: the same square as the rail's tab buttons above it.
const RAIL_BUTTON: f32 = 30.0;
/// The rail is 40 px wide, so its 30 px buttons sit 5 px in from either
/// side; the `+` keeps the same 5 px from the rail's foot.
const RAIL_INSET: f32 = 5.0;

actions!(new_tab_menu, [DismissMenu]);

/// Where the shell draws the tab bar. The shell draws exactly one placement
/// per frame, so one popup and one anchor serve both.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabBarPlacement {
    /// The Primary half's strip: the `+`, and the collapse button right of
    /// it while [`TabBar::set_collapse_visible`] offers it.
    #[default]
    Strip,
    /// The foot of the rail the collapsed Primary half becomes: only the
    /// `+`, its menu hung above it.
    Rail,
}

/// Actions emitted by the new-tab menu. The owner decides how to handle them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewTabAction {
    NewTerminal,
    NewChanges,
    NewBrowser,
    NewChat,
}

/// Commands exposed by a tab's context menu. The shell owns the transitions;
/// this crate owns their drawn, typed surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabContextAction {
    Dismiss,
    OpenFile,
    ResumeChat,
    Rename,
    Close,
    CloseOthers,
    CloseTabsToRight,
    MoveEarlier,
    MoveLater,
    /// Moves a terminal or chat tab to the other half of the centre split.
    /// F-TAB-12 removed an inert `MoveToCurrentPane` and #319 the N-group
    /// `MoveToPane(usize)`; this is neither — there are exactly two halves,
    /// so "the other one" is the whole destination. Offered only for kinds
    /// that `TabKind::can_move_between_panes`.
    MoveToOtherPane,
    AttachToCurrentTerminal,
}

/// One row in the shell-owned tab context menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabContextItem {
    label: String,
    selector: String,
    action: TabContextAction,
    enabled: bool,
    separator_before: bool,
}

impl TabContextItem {
    pub fn enabled(
        label: impl Into<String>,
        selector: impl Into<String>,
        action: TabContextAction,
    ) -> Self {
        Self {
            label: label.into(),
            selector: selector.into(),
            action,
            enabled: true,
            separator_before: false,
        }
    }

    pub fn disabled(
        label: impl Into<String>,
        selector: impl Into<String>,
        action: TabContextAction,
    ) -> Self {
        Self {
            label: label.into(),
            selector: selector.into(),
            action,
            enabled: false,
            separator_before: false,
        }
    }

    /// The row's drawn text. Read by the shell's tests to assert on what a
    /// menu offers rather than on how many rows it happens to have.
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn separator() -> Self {
        Self {
            label: String::new(),
            selector: String::new(),
            action: TabContextAction::Dismiss,
            enabled: false,
            separator_before: true,
        }
    }
}

/// Draws a tab context menu and emits only actions for enabled rows: Ely's
/// panel takes no press on a disabled one.
pub fn render_tab_context_menu(
    items: Vec<TabContextItem>,
    on_action: Rc<dyn Fn(TabContextAction, &mut Window, &mut App)>,
    theme: Theme,
) -> impl IntoElement {
    let mut menu = Menu::new();
    for item in items {
        if item.separator_before {
            menu = menu.separator();
            continue;
        }
        let (action, callback) = (item.action, on_action.clone());
        menu = menu.item(
            MenuItem::new(item.label)
                .selectors(format!("tab-command-{}", item.selector), None)
                .disabled(!item.enabled)
                .on_click(move |window, cx| callback(action, window, cx)),
        );
    }
    MenuPanel::new("tab-context-menu", menu)
        .selector("tab-context-menu")
        .width(theme.spacing.menu_width)
}

/// Whether an agent whose source resolved to `source` can open a chat
/// today: a Builtin or Installed source. The one gate both New Chat pickers
/// apply, the + menu's and the sidebar worktree menu's, so they never offer
/// different agents.
pub(crate) fn launches_a_chat(source: Option<&LaunchSource>) -> bool {
    matches!(
        source,
        Some(LaunchSource::Builtin { .. } | LaunchSource::Installed(_))
    )
}

/// One agent row of a New Chat picker: the agent's tinted mark and its
/// name, drawn under `selector`. The caller owns the click.
pub(crate) fn chat_agent_row(
    id: &'static str,
    display_name: &'static str,
    selector: String,
    theme: Theme,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let selector_for_debug = selector.clone();
    let label_id = format!("{selector}-label");
    let icon = Icon::for_agent_id(id).unwrap_or(Icon::MessageSquare);
    let mut mark = IconElement::new(icon, IconSize::Small);
    if let Some(tint) = icon.agent_mark_color(theme.ely.fg) {
        mark = mark.text_color(tint);
    }
    menu_row(selector, false, false, cx)
        .debug_selector(move || selector_for_debug.clone())
        .w_full()
        .gap(px(7.0))
        .child(mark)
        .child(text!(id = label_id, display_name))
}

/// A horizontal tab strip with a callback-driven new-tab menu.
pub struct TabBar {
    menu_open: Popup<()>,
    chat_picker_open: bool,
    focus_handle: FocusHandle,
    /// The `+`'s bounds from its last paint, in whichever placement drew it.
    anchor_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    placement: TabBarPlacement,
    collapse_visible: bool,
    /// The collapse button's bounds from its last paint.
    collapse_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The open menu's New Terminal row, from its last paint.
    new_terminal_row_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    on_collapse: Option<Rc<dyn Fn()>>,
    on_new_tab: Option<Rc<dyn Fn(NewTabAction)>>,
    on_chat_agent: Option<Rc<dyn Fn(&'static str)>>,
    /// F-TAB-08: the empty-state "Other agents…" card has nowhere else to
    /// send a click — it is not a chat-agent row, so `on_chat_agent`
    /// doesn't fit. A separate channel mirrors `on_new_tab`/`on_chat_agent`'s
    /// own callback pattern rather than growing either of their payloads.
    on_open_agent_settings: Option<Rc<dyn Fn()>>,
    chat_agents: Vec<AgentAvailability>,
    /// The resolved launch source per adapter id (Task 9). The New Chat
    /// picker offers exactly the adapters whose source can launch a chat
    /// today, instead of asking a compile-time claim.
    chat_launch_sources: std::collections::BTreeMap<String, LaunchSource>,
}

impl TabBar {
    /// Installs the menu-dismissal keymap in the host application. Mirrors
    /// `Chat::bind_keys`: a namespaced `actions!` type bound through GPUI's
    /// action-dispatch system (`zed-ref/crates/ui/context_menu.rs`'s own
    /// `menu::Cancel` pattern), not a hand-rolled raw-key string match — the
    /// hand-rolled version was the bug: Escape fell through past it and hit
    /// the first menu row's own click handling instead of dismissing.
    fn bind_keys(cx: &mut App) {
        // Bind per App. A process-global Once would leave every independent
        // GPUI TestAppContext after the first one without this keymap.
        cx.bind_keys([KeyBinding::new("escape", DismissMenu, Some("NewTabMenu"))]);
    }

    fn dismiss_menu(&mut self, _: &DismissMenu, _: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
    }

    /// Creates the menu-only tab-bar host. The shell owns the open tabs.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::bind_keys(cx);
        Self {
            menu_open: Popup::default(),
            chat_picker_open: false,
            focus_handle: cx.focus_handle(),
            anchor_bounds: Rc::new(Cell::new(None)),
            placement: TabBarPlacement::default(),
            collapse_visible: false,
            collapse_bounds: Rc::new(Cell::new(None)),
            new_terminal_row_bounds: Rc::new(Cell::new(None)),
            on_collapse: None,
            on_new_tab: None,
            on_chat_agent: None,
            on_open_agent_settings: None,
            chat_agents: discover_availability(),
            chat_launch_sources: std::collections::BTreeMap::new(),
        }
    }

    /// Overrides discovery for deterministic callers and headless tests. The
    /// render path still applies the same availability gate as production.
    pub fn with_chat_agents(mut self, agents: Vec<AgentAvailability>) -> Self {
        self.chat_agents = agents;
        self
    }

    /// Pins the launch sources the New Chat picker filters on (Task 9).
    pub fn with_chat_launch_sources(mut self, sources: Vec<(String, LaunchSource)>) -> Self {
        self.chat_launch_sources = sources.into_iter().collect();
        self
    }

    /// Applies a fresh launch-source sweep from the host (Task 8).
    pub fn apply_chat_launch_sources(&mut self, sources: Vec<(String, LaunchSource)>) {
        self.chat_launch_sources = sources.into_iter().collect();
    }

    /// Installs the callback used by every menu action.
    pub fn on_new_tab(mut self, callback: impl Fn(NewTabAction) + 'static) -> Self {
        self.on_new_tab = Some(Rc::new(callback));
        self
    }

    /// Installs the callback used by a selected ACP chat provider. It is a
    /// separate channel so sidebar actions can keep their stable NewChat
    /// enum without growing a cross-surface variant.
    pub fn on_chat_agent(mut self, callback: impl Fn(&'static str) + 'static) -> Self {
        self.on_chat_agent = Some(Rc::new(callback));
        self
    }

    /// F-TAB-08: installs the callback the empty-state "Other agents…" card
    /// fires when clicked, so the New Chat menu can hand the user straight
    /// to the Settings screen's Agents section instead of leaving them with
    /// a dead-end static label.
    pub fn on_open_agent_settings(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_open_agent_settings = Some(Rc::new(callback));
        self
    }

    /// Installs the callback the strip's collapse button fires.
    pub fn on_collapse(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_collapse = Some(Rc::new(callback));
        self
    }

    /// Moves the bar between the Primary strip and the rail. Measured bounds
    /// belong to the placement that painted them, so they are dropped until
    /// the new placement paints.
    pub fn set_placement(&mut self, placement: TabBarPlacement, cx: &mut Context<Self>) {
        if self.placement != placement {
            self.placement = placement;
            self.anchor_bounds.set(None);
            self.collapse_bounds.set(None);
            cx.notify();
        }
    }

    /// Whether the strip draws the collapse button right of the `+`. While
    /// it does, the strip's trailing controls are two `titlebar_control_frame`
    /// widths wide instead of one.
    pub fn set_collapse_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.collapse_visible != visible {
            self.collapse_visible = visible;
            self.collapse_bounds.set(None);
            cx.notify();
        }
    }

    /// The collapse button's window bounds from its last paint; `None` while
    /// it is not drawn (hidden, or the bar is on the rail).
    pub fn collapse_bounds(&self) -> Option<Bounds<Pixels>> {
        if self.placement == TabBarPlacement::Strip && self.collapse_visible {
            self.collapse_bounds.get()
        } else {
            None
        }
    }

    /// The `+`'s window bounds from its last paint, in the current
    /// placement: `new-tab-button` on the strip, `primary-rail-new` on the
    /// rail.
    pub fn new_button_bounds(&self) -> Option<Bounds<Pixels>> {
        self.anchor_bounds.get()
    }

    /// The window bounds of the open menu's New Terminal row from its last
    /// paint, in either placement; `None` while the menu is closed.
    pub fn new_terminal_row_bounds(&self) -> Option<Bounds<Pixels>> {
        if self.menu_open.is_open() {
            self.new_terminal_row_bounds.get()
        } else {
            None
        }
    }

    /// #376: whether the `+` new-tab menu is currently open. The host reads
    /// this every frame to hide the native browser child while the menu is
    /// up: on Windows the WebView2 HWND sits above GPUI's surface, so a GPUI
    /// menu overlapping the page would otherwise paint behind it and stop
    /// being clickable. The menu closes at once, so the page is released in
    /// the frame the menu goes.
    pub fn is_menu_open(&self) -> bool {
        self.menu_open.is_open()
    }

    fn toggle_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open.take_press_was_open() {
            self.close_menu(cx);
            return;
        }
        self.menu_open.open(());
        // The row's last measurement is from the previous opening, possibly
        // in the other placement: none until this opening paints it.
        self.new_terminal_row_bounds.set(None);
        self.chat_picker_open = false;
        if self.menu_open.is_open() {
            // The menu is painted through `deferred(...)`, which links its
            // subtree into the window's dispatch tree only after its own
            // (later) paint pass runs — see the identical comment on
            // `show_menu` in `zed-ref/crates/ui/src/components/popover_menu.rs`.
            // Focusing synchronously here targets a handle that dispatch
            // doesn't consider linked yet, so `on_action` bindings scoped to
            // it never match. Waiting two frames, exactly as that reference
            // does, focuses it only once the deferred pass has actually run.
            let focus_handle = self.focus_handle.clone();
            window.on_next_frame(move |window, _cx| {
                window.on_next_frame(move |window, cx| {
                    window.focus(&focus_handle, cx);
                });
            });
        }
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu_open.is_open() || self.chat_picker_open {
            self.menu_open.close();
            self.chat_picker_open = false;
            cx.notify();
        }
    }

    fn emit(&mut self, action: NewTabAction, cx: &mut Context<Self>) {
        self.close_menu(cx);
        if let Some(callback) = &self.on_new_tab {
            callback(action);
        }
    }

    fn emit_chat_agent(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.close_menu(cx);
        if let Some(callback) = &self.on_chat_agent {
            callback(id);
        }
    }

    fn emit_collapse(&self) {
        if let Some(callback) = &self.on_collapse {
            callback();
        }
    }

    fn emit_open_agent_settings(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        if let Some(callback) = &self.on_open_agent_settings {
            callback();
        }
    }

    fn toggle_chat_picker(&mut self, cx: &mut Context<Self>) {
        self.chat_picker_open = !self.chat_picker_open;
        cx.notify();
    }

    fn render_menu_item(
        label: &'static str,
        action: NewTabAction,
        entity: gpui::Entity<Self>,
        theme: Theme,
        cx: &App,
        chevron: bool,
    ) -> gpui::Stateful<gpui::Div> {
        let (icon, glyph_color) = match label {
            "New Terminal" => (Icon::SquareTerminal, theme.ely.fg_subtle),
            "Changes" => (Icon::File, theme.ely.fg_subtle),
            "New Browser" => (Icon::Browser, theme.ely.fg_subtle),
            "New Chat" => (Icon::MessageSquare, theme.ely.fg_subtle),
            _ => (Icon::File, theme.ely.fg_subtle),
        };

        menu_row(label, false, false, cx)
            .debug_selector(move || format!("new-tab-item-{}", menu_selector(label)))
            .w_full()
            .justify_between()
            .on_click(move |_, _, cx| entity.update(cx, |this, cx| this.emit(action, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(px(7.0))
                    .child(
                        div()
                            .w(px(14.0))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(IconElement::new(icon, IconSize::Small).text_color(glyph_color)),
                    )
                    .child(text!(id = format!("new-tab-label-{label}"), label)),
            )
            .when(chevron, |this| {
                this.child(
                    div().text_color(theme.ely.fg_subtle).child(
                        IconElement::new(Icon::ChevronRight, IconSize::XSmall)
                            .text_color(theme.ely.fg_subtle),
                    ),
                )
            })
    }

    fn separator(cx: &App) -> impl IntoElement {
        divider(cx)
    }

    fn render_new_chat_item(
        entity: gpui::Entity<Self>,
        theme: Theme,
        cx: &App,
        expanded: bool,
    ) -> impl IntoElement {
        menu_row("New Chat", false, false, cx)
            .debug_selector(|| "new-tab-item-new-chat".to_owned())
            .w_full()
            .justify_between()
            .on_click(move |_, _, cx| entity.update(cx, |this, cx| this.toggle_chat_picker(cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(
                        div()
                            .w(px(14.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                IconElement::new(Icon::MessageSquare, IconSize::Small)
                                    .text_color(theme.ely.fg),
                            ),
                    )
                    .child(text!(id = "new-tab-label-New Chat", "New Chat")),
            )
            .child(div().text_color(theme.ely.fg_subtle).child(IconElement::new(
                if expanded {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                IconSize::XSmall,
            )))
    }

    fn render_chat_agent_item(
        agent: &AgentAvailability,
        entity: gpui::Entity<Self>,
        theme: Theme,
        cx: &App,
    ) -> impl IntoElement {
        let id = agent.id;
        chat_agent_row(
            id,
            agent.display_name,
            format!("new-tab-chat-agent-{id}"),
            theme,
            cx,
        )
        .on_click(move |_, _, cx| entity.update(cx, |this, cx| this.emit_chat_agent(id, cx)))
    }

    /// F-TAB-08: this was a bare static label with no `entity`/`cx` capture
    /// and no `.on_click` -- it could not emit an event to open Settings
    /// even in principle. `entity` (already in scope at the render-time call
    /// site, mirroring `render_chat_agent_item`'s identical parameter) lets
    /// a click route through the same `on_open_agent_settings` callback
    /// channel every other TabBar action uses.
    fn render_chat_empty(
        entity: gpui::Entity<Self>,
        theme: Theme,
        cx: &App,
    ) -> impl IntoElement {
        menu_row("new-chat-empty", false, false, cx)
            .debug_selector(|| "new-chat-empty".to_owned())
            .w_full()
            // Two lines, so not the one-line height of the frame.
            .h_auto()
            .py_1p5()
            .flex_col()
            .gap(theme.spacing.titlebar_control_spacing)
            .text_color(theme.ely.fg_subtle)
            .on_click(move |_, _, cx| {
                entity.update(cx, |this, cx| this.emit_open_agent_settings(cx))
            })
            .child("Other agents…")
            .child(
                div()
                    .text_size(theme.typography.caption2)
                    .text_color(theme.ely.fg_subtle)
                    .child("No supported agent found on PATH"),
            )
    }
}

impl TabBar {
    /// The standing route to the agent registry, shown under the agents that
    /// *are* available.
    ///
    /// Deliberately quieter than an agent row -- meta text, no icon -- because
    /// it is chrome, not a choice among the agents above it. It shares the
    /// empty state's destination, and carries no "nothing found" caption:
    /// something was found, which is why this variant exists.
    fn render_other_agents_link(
        entity: gpui::Entity<Self>,
        theme: Theme,
        cx: &App,
    ) -> impl IntoElement {
        menu_row("new-chat-other-agents", false, false, cx)
            .debug_selector(|| "new-chat-other-agents".to_owned())
            .w_full()
            .mt(theme.spacing.titlebar_control_spacing)
            .border_t_1()
            .border_color(theme.ely.border)
            .text_color(theme.ely.fg_subtle)
            .on_click(move |_, _, cx| {
                entity.update(cx, |this, cx| this.emit_open_agent_settings(cx))
            })
            .child(menu_label("Other agents…"))
    }
}

impl Render for TabBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _perf = sirio_perf::span("TabBar.render", cx.entity_id().as_u64());
        let theme = *Theme::get(cx);
        let entity = cx.entity();
        let menu_open = self.menu_open.is_open();
        let chat_picker_open = self.chat_picker_open;
        let anchor_bounds = self.anchor_bounds.clone();

        // The picker offers exactly the adapters whose resolved source can
        // launch a chat today (Task 9): a Builtin or Installed source.
        // Before the host pushes sources, nothing is offered — hiding beats
        // guessing from a compile-time claim.
        let available_chat_agents = self
            .chat_agents
            .iter()
            .filter(|agent| launches_a_chat(self.chat_launch_sources.get(agent.id)))
            .collect::<Vec<_>>();
        let mut chat_agent_menu = div()
            .id("new-chat-agent-menu")
            .debug_selector(|| "new-chat-agent-menu".to_owned())
            .w_full()
            .mt(theme.spacing.titlebar_control_spacing)
            .pl(theme.spacing.titlebar_control_spacing)
            .flex()
            .flex_col()
            .gap(theme.spacing.titlebar_control_spacing);
        if available_chat_agents.is_empty() {
            chat_agent_menu =
                chat_agent_menu.child(Self::render_chat_empty(entity.clone(), theme, cx));
        } else {
            // The way to install another agent used to live ONLY in the empty
            // state above: it appeared when nothing was available and vanished
            // the moment one agent worked. That is the empty-state trap --
            // offered when it is least likely to be wanted, hidden from the
            // user who already has a working setup and is the one most likely
            // to want a second agent.
            //
            // A blind review of this menu, seeing only the populated case,
            // reported "no path at all: the menu is a closed list; a user with
            // an unlisted agent gets no hint where to go". It was right about
            // what it could see, and what it could see is what a user sees.
            //
            // Same destination as the empty state (`emit_open_agent_settings`);
            // it just no longer disappears once it has company.
            for agent in available_chat_agents {
                chat_agent_menu = chat_agent_menu.child(Self::render_chat_agent_item(
                    agent,
                    entity.clone(),
                    theme,
                    cx,
                ));
            }
            chat_agent_menu = chat_agent_menu.child(Self::render_other_agents_link(
                entity.clone(),
                theme,
                cx,
            ));
        }

        let new_terminal_row_bounds = self.new_terminal_row_bounds.clone();
        let menu = menu_card("new-tab-menu", cx)
            .debug_selector(|| "new-tab-menu".to_owned())
            // #205 widened this from 170px for the "Not found on PATH" note the
            // agent rows carried. Those rows are gone; the width stays because
            // the chat picker draws inside this card and was laid out for it.
            .w(px(250.0))
            .child(
                Self::render_menu_item(
                    "New Terminal",
                    NewTabAction::NewTerminal,
                    entity.clone(),
                    theme,
                    cx,
                    false,
                )
                .child(
                    // Pinned to the row's corner: with no inset, an absolute
                    // child sits inside the row's padding, 8 px off.
                    canvas(
                        move |bounds, _, _| new_terminal_row_bounds.set(Some(bounds)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                ),
            )
            .child(Self::render_menu_item(
                "Changes",
                NewTabAction::NewChanges,
                entity.clone(),
                theme,
                cx,
                false,
            ))
            .child(Self::render_menu_item(
                "New Browser",
                NewTabAction::NewBrowser,
                entity.clone(),
                theme,
                cx,
                false,
            ))
            .child(Self::separator(cx))
            .child(Self::render_new_chat_item(
                entity,
                theme,
                cx,
                chat_picker_open,
            ))
            .when(chat_picker_open, |this| this.child(chat_agent_menu));

        let menu = menu.on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_menu(cx)));

        let placement = self.placement;
        let (new_button_id, new_button_size, new_button_margin) = match placement {
            TabBarPlacement::Strip => ("new-tab-button", STRIP_BUTTON, 2.0),
            TabBarPlacement::Rail => ("primary-rail-new", RAIL_BUTTON, 0.0),
        };
        let mut new_tab_button = div()
            .id(new_button_id)
            .debug_selector(move || new_button_id.to_owned())
            .size(px(new_button_size))
            .mr(px(new_button_margin))
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme.radii.control)
            .text_size(theme.typography.scaled(14.0))
            .text_color(theme.ely.fg_subtle)
            .hover(|style| style.bg(theme.ely.hover))
            // Recorded in the capture phase, ahead of the card's own
            // `on_mouse_down_out`: that one closes the menu on this same press,
            // and a bubble listener would find it already closed.
            .capture_any_mouse_down(cx.listener(|this, event: &gpui::MouseDownEvent, _, _| {
                if event.button == gpui::MouseButton::Left {
                    this.menu_open.note_trigger_press();
                }
            }))
            // Swallowing mouse-down here would stop GPUI ever pairing it
            // with the mouse-up into a click, so the menu never opened.
            // Stop propagation inside the click instead.
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.toggle_menu(window, cx)
            }))
            .child(
                canvas(
                    // `render()` reads `anchor_bounds` synchronously, one full
                    // render pass BEFORE this prepaint callback can update it
                    // with the button's bounds for the frame being built now
                    // -- so the deferred menu below is always positioned from
                    // last frame's measurement. Invisible while the button's
                    // position never changes frame to frame, but a window
                    // resize while the menu is open does move it, and with
                    // nothing forcing a follow-up render the menu stayed
                    // pinned to the button's PRE-resize spot forever
                    // (PLUS-MENU-INVESTIGATION.md). `Window::refresh` is a
                    // no-op here -- prepaint runs mid-draw
                    // (`invalidator.not_drawing()` is false), exactly the
                    // guard that stops a redraw from re-triggering itself
                    // inside its own frame. Deferring through `on_next_frame`
                    // (the same "wait for the real next frame" primitive
                    // `toggle_menu` already uses below, for the same reason:
                    // deferred/anchored content settles one frame late) calls
                    // `refresh` from OUTSIDE any draw, where it actually
                    // marks the window dirty -- so the next frame renders
                    // with the corrected position instead of never catching
                    // up.
                    move |bounds, window, _| {
                        if anchor_bounds.get() != Some(bounds) {
                            anchor_bounds.set(Some(bounds));
                            window.on_next_frame(|window, _cx| window.refresh());
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(IconElement::new(Icon::Plus, IconSize::Small).text_color(theme.ely.fg));

        if menu_open {
            new_tab_button = new_tab_button.child(match placement {
                TabBarPlacement::Strip => {
                    let anchor = self
                        .anchor_bounds
                        .get()
                        .map(|bounds| bounds.corner(Anchor::BottomLeft))
                        .unwrap_or_default();
                    layer(
                        "new-tab-menu-layer",
                        Hang::At(point(anchor.x + px(6.0), anchor.y + px(3.0))),
                        menu,
                        cx,
                    )
                }
                // The rail's `+` sits at the foot of the window: the card
                // opens upward, its left edge on the button's, and grows
                // upward when the chat picker unfolds. Laid out from the
                // button itself, so no measured anchor can lag behind it.
                TabBarPlacement::Rail => layer(
                    "new-tab-menu-layer",
                    Hang::Above,
                    div().pb(HANG_GAP).child(menu),
                    cx,
                ),
            });
        }

        let collapse_button =
            (placement == TabBarPlacement::Strip && self.collapse_visible).then(|| {
                let collapse_bounds = self.collapse_bounds.clone();
                div()
                    .id("primary-collapse-button")
                    .debug_selector(|| "primary-collapse-button".to_owned())
                    .size(px(STRIP_BUTTON))
                    .mr(px(2.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme.radii.control)
                    .text_color(theme.ely.fg_subtle)
                    .hover(|style| style.bg(theme.ely.hover))
                    .tooltip(crate::controls::tooltip("Collapse Pane"))
                    // No `note_trigger_press`: this button is not the menu's
                    // trigger, and a press on it must never toggle the menu.
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.emit_collapse();
                    }))
                    .child(
                        canvas(
                            move |bounds, _, _| collapse_bounds.set(Some(bounds)),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        IconElement::new(Icon::PanelLeftClose, IconSize::Small)
                            .text_color(theme.ely.fg),
                    )
            });

        let root = div()
            .key_context("NewTabMenu")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::dismiss_menu));
        match placement {
            TabBarPlacement::Strip => root
                .relative()
                .w_full()
                .h(px(HEIGHT))
                .flex()
                .items_center()
                .bg(theme.ely.bg)
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .flex()
                        .items_start()
                        .gap(px(1.0))
                        .pl(px(5.0)),
                )
                .child(new_tab_button)
                .children(collapse_button),
            TabBarPlacement::Rail => root
                .w_full()
                .flex()
                .justify_center()
                .py(px(RAIL_INSET))
                .child(new_tab_button),
        }
    }
}

fn menu_selector(label: &str) -> &'static str {
    match label {
        "New Terminal" => "new-terminal",
        "Changes" => "changes",
        "New Browser" => "new-browser",
        "New Chat" => "new-chat",
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, MouseButton, MouseDownEvent, TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    fn available_agent(id: &'static str, display_name: &'static str) -> AgentAvailability {
        AgentAvailability {
            id,
            display_name,
            executable: Some(PathBuf::from(format!("/usr/bin/{id}"))),
        }
    }

    #[gpui::test]
    async fn drawn_new_tab_menu_dispatches_every_item_action(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let actions = Rc::new(RefCell::new(Vec::new()));
        let collected = actions.clone();
        let window = cx.add_window(|_window, cx| {
            TabBar::new(cx)
                .with_chat_agents(vec![available_agent("codex", "Codex")])
                .with_chat_launch_sources(vec![(
                    "codex".to_string(),
                    LaunchSource::Builtin {
                        program: "codex-acp".into(),
                        args: vec![],
                    },
                )])
                .on_new_tab(move |action| collected.borrow_mut().push(action))
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let entries = [
            ("New Terminal", "new-terminal", NewTabAction::NewTerminal),
            ("Changes", "changes", NewTabAction::NewChanges),
            ("New Browser", "new-browser", NewTabAction::NewBrowser),
        ];

        for (_label, selector, expected) in entries {
            let button = cx
                .debug_bounds("new-tab-button")
                .expect("the plus control is in the drawn frame");
            cx.simulate_click(button.center(), Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, cx| {
                // The menu is deferred and receives focus after two frames.
                window.simulate_next_frame(cx);
                window.simulate_next_frame(cx);
            });
            cx.run_until_parked();

            assert!(
                cx.debug_bounds("new-tab-menu").is_some(),
                "clicking + draws the menu"
            );
            let item_selector = match selector {
                "new-terminal" => "new-tab-item-new-terminal",
                "changes" => "new-tab-item-changes",
                "new-browser" => "new-tab-item-new-browser",
                "new-chat" => "new-tab-item-new-chat",
                _ => unreachable!("test selector is covered above"),
            };
            let item = cx
                .debug_bounds(item_selector)
                .expect("the menu item is laid out in the drawn frame");
            cx.simulate_click(item.center(), Modifiers::none());
            cx.run_until_parked();
            assert!(
                cx.debug_bounds("new-tab-menu").is_none(),
                "selecting an item closes the menu"
            );
            assert_eq!(actions.borrow().last().copied(), Some(expected));
        }
    }

    /// A bare `TabBar` fills the whole test window, so its "+" button always
    /// sits flush against the window's true right edge and the 170px menu
    /// always needs `snap_to_window_with_margin` to pull it back onscreen --
    /// which saturates to the same clamped position regardless of whether
    /// the button moved, masking the staleness this test exists to catch.
    /// The real app never hits that: a Files panel sits to the right of the
    /// tab strip (`RIGHT_PANEL_WIDTH` in `sirio/src/main.rs`), so the menu
    /// has real room to its right. This host reproduces that gutter.
    struct ResizeHost {
        tab_bar: gpui::Entity<TabBar>,
    }

    impl Render for ResizeHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .w_full()
                .h_full()
                .child(div().flex_1().child(self.tab_bar.clone()))
                .child(div().id("files-gutter").w(px(400.0)).h_full())
        }
    }

    /// PLUS-MENU-INVESTIGATION.md: `toggle_menu`'s anchored menu positions
    /// itself from `anchor_bounds`, a `Cell` the "+" button's own `canvas`
    /// only updates during ITS prepaint -- one render pass after the value
    /// is read to build the menu's `anchored().position(...)`. That lag is
    /// invisible while the button never moves, but a window resize while the
    /// menu is open moves it, and nothing forced a follow-up render to pick
    /// up the corrected bounds: the menu stayed pinned to the button's
    /// PRE-resize spot forever. Reproduced live under Wayland (down on a
    /// menu item, a window resize landed in between, up missed every row) --
    /// see the investigation doc for the screenshots. This is the harness's
    /// `shot()` doing that resize as a side effect, but the underlying
    /// staleness is real: any resize while the menu is open reproduces it.
    #[gpui::test]
    async fn drawn_new_tab_menu_tracks_the_button_after_a_window_resize(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let tab_bar_cell: Rc<RefCell<Option<gpui::Entity<TabBar>>>> = Rc::new(RefCell::new(None));
        let tab_bar_cell_for_window = tab_bar_cell.clone();
        let window = cx.add_window(move |_window, cx| {
            let tab_bar = cx.new(TabBar::new);
            *tab_bar_cell_for_window.borrow_mut() = Some(tab_bar.clone());
            ResizeHost { tab_bar }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let tab_bar = tab_bar_cell
            .borrow_mut()
            .take()
            .expect("the window's build closure captured the tab bar entity");

        let plus = cx
            .debug_bounds("new-tab-button")
            .expect("the plus control is in the drawn frame");
        cx.simulate_click(plus.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("new-tab-menu").is_some(),
            "the menu opens before the resize, clear of the window's right edge"
        );

        // A real window resize while the menu stays open.
        cx.simulate_resize(gpui::size(px(1400.0), px(700.0)));
        cx.run_until_parked();

        let plus_mid_resize = cx
            .debug_bounds("new-tab-button")
            .expect("the plus control is still drawn after the resize");
        assert_ne!(
            plus_mid_resize.origin.x, plus.origin.x,
            "the resize must actually have moved the button, or this test proves nothing"
        );

        // Tests have no platform frame loop (see `Window::simulate_next_frame`'s
        // own doc comment): the fix schedules its correction through
        // `on_next_frame`, exactly like `toggle_menu`'s focus dance above,
        // so it needs the one manual pump a real compositor's own next frame
        // callback would already have delivered by itself. Without the fix,
        // nothing is scheduled there and this changes nothing.
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();

        let plus_after = cx
            .debug_bounds("new-tab-button")
            .expect("the plus control is still drawn");
        let menu_after = cx
            .debug_bounds("new-tab-menu")
            .expect("the menu is still drawn");
        let anchor_after = tab_bar.read_with(&cx.cx, |tab_bar, _| tab_bar.anchor_bounds.get());
        assert_eq!(
            anchor_after,
            Some(plus_after),
            "the canvas-measured anchor itself must have caught up with the button's true \
             post-resize bounds by now"
        );
        assert_eq!(
            menu_after.origin.x,
            plus_after.origin.x + px(6.0),
            "the open menu must self-heal onto the button's post-resize position within one \
             more delivered frame, not stay pinned to where the button was before the resize \
             forever: button={plus_after:?} menu={menu_after:?}"
        );
    }

    /// The "+" is the menu's own trigger: the press that lands on it while the
    /// card is open is also the card's outside press, which closes the menu.
    /// The click that follows must find it closed and leave it so, not open it
    /// again, so a second press on the button toggles the menu off.
    #[gpui::test]
    async fn a_second_press_on_the_new_tab_button_closes_its_menu(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let tab_bar_cell: Rc<RefCell<Option<gpui::Entity<TabBar>>>> = Rc::new(RefCell::new(None));
        let tab_bar_cell_for_window = tab_bar_cell.clone();
        let window = cx.add_window(move |_window, cx| {
            let tab_bar = cx.new(TabBar::new);
            *tab_bar_cell_for_window.borrow_mut() = Some(tab_bar.clone());
            ResizeHost { tab_bar }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let tab_bar = tab_bar_cell
            .borrow_mut()
            .take()
            .expect("the window build captured the tab bar entity");

        let plus = cx
            .debug_bounds("new-tab-button")
            .expect("the plus control is drawn");
        cx.simulate_click(plus.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("new-tab-menu").is_some(),
            "the first press opens the menu"
        );

        let plus = cx
            .debug_bounds("new-tab-button")
            .expect("the plus control is still drawn");
        cx.simulate_click(plus.center(), Modifiers::none());
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(
            !tab_bar.read_with(&cx.cx, |bar, _| bar.is_menu_open()),
            "a second press on the button leaves the menu closed"
        );
        assert!(
            cx.debug_bounds("new-tab-menu").is_none(),
            "a second press on the button takes the menu away"
        );
    }

    /// #376 reads `is_menu_open` every frame to take the native browser out of
    /// the way. A menu that a press outside has closed must read closed in that
    /// same frame, with no timer between the press and the page coming back.
    #[gpui::test]
    async fn a_closed_new_tab_menu_releases_the_webview_in_the_same_frame(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let tab_bar_cell: Rc<RefCell<Option<gpui::Entity<TabBar>>>> = Rc::new(RefCell::new(None));
        let tab_bar_cell_for_window = tab_bar_cell.clone();
        let window = cx.add_window(move |_window, cx| {
            let tab_bar = cx.new(TabBar::new);
            *tab_bar_cell_for_window.borrow_mut() = Some(tab_bar.clone());
            ResizeHost { tab_bar }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let tab_bar = tab_bar_cell
            .borrow_mut()
            .take()
            .expect("the window build captured the tab bar entity");

        let plus = cx
            .debug_bounds("new-tab-button")
            .expect("the plus control is drawn");
        cx.simulate_click(plus.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();
        assert!(
            tab_bar.read_with(&cx.cx, |bar, _| bar.is_menu_open()),
            "the page is kept out of the way while the menu is up"
        );

        // The press lands in the gutter beside the tab bar, outside the menu.
        // No timer runs between it and the reads below.
        let viewport = cx.update(|window, _| window.viewport_size());
        cx.simulate_event(MouseDownEvent {
            position: point(viewport.width - px(100.0), px(500.0)),
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.run_until_parked();
        assert!(
            !tab_bar.read_with(&cx.cx, |bar, _| bar.is_menu_open()),
            "a press outside closes the menu in the same frame, so the page is released"
        );
        assert!(
            cx.debug_bounds("new-tab-menu").is_none(),
            "the card is gone with it"
        );
    }

    #[gpui::test]
    async fn new_tab_menu_open_state_tracks_the_drawn_menu(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let tab_bar_cell: Rc<RefCell<Option<gpui::Entity<TabBar>>>> =
            Rc::new(RefCell::new(None));
        let tab_bar_cell_for_window = tab_bar_cell.clone();
        let window = cx.add_window(move |_window, cx| {
            let tab_bar = cx.new(TabBar::new);
            *tab_bar_cell_for_window.borrow_mut() = Some(tab_bar.clone());
            ResizeHost { tab_bar }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let tab_bar = tab_bar_cell
            .borrow_mut()
            .take()
            .expect("the window build captured the tab bar entity");
        assert!(
            !tab_bar.read_with(&cx.cx, |bar, _| bar.is_menu_open()),
            "the menu starts closed"
        );

        let plus = cx
            .debug_bounds("new-tab-button")
            .expect("the plus control is drawn");
        cx.simulate_click(plus.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("new-tab-menu").is_some(),
            "clicking + draws the menu"
        );
        assert!(
            tab_bar.read_with(&cx.cx, |bar, _| bar.is_menu_open()),
            "the mirror must read open while the card is up"
        );

        let item = cx
            .debug_bounds("new-tab-item-new-terminal")
            .expect("the first menu row is drawn");
        cx.simulate_click(item.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("new-tab-menu").is_none(),
            "picking a row closes the menu"
        );
        assert!(
            !tab_bar.read_with(&cx.cx, |bar, _| bar.is_menu_open()),
            "the mirror must read closed again afterwards"
        );
    }

    #[gpui::test]
    async fn drawn_new_chat_picker_gates_unavailable_agents_and_emits_the_selected_id(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let actions = Rc::new(RefCell::new(Vec::new()));
        let collected = actions.clone();
        let selected_agents = Rc::new(RefCell::new(Vec::new()));
        let selected_agents_for_callback = selected_agents.clone();
        let window = cx.add_window(|_window, cx| {
            TabBar::new(cx)
                .with_chat_agents(vec![
                    available_agent("codex", "Codex"),
                    available_agent("pi", "Pi"),
                    AgentAvailability {
                        id: "claude",
                        display_name: "Claude Code",
                        executable: None,
                    },
                ])
                .with_chat_launch_sources(vec![
                    (
                        "codex".to_string(),
                        LaunchSource::Builtin {
                            program: "codex-acp".into(),
                            args: vec![],
                        },
                    ),
                    (
                        "pi".to_string(),
                        LaunchSource::Installed(sirio_registry::InstalledAgent {
                            id: "pi-acp".into(),
                            version: "1.0.0".into(),
                            executable: "/data/pi-acp/bin/pi-acp".into(),
                            args: vec![],
                            integrity: sirio_registry::Integrity::Sha256,
                        }),
                    ),
                    (
                        "claude".to_string(),
                        LaunchSource::Unavailable(sirio_registry::UnavailableReason::NotInRegistry),
                    ),
                ])
                .on_new_tab(move |action| collected.borrow_mut().push(action))
                .on_chat_agent(move |id| selected_agents_for_callback.borrow_mut().push(id))
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let plus = cx.debug_bounds("new-tab-button").expect("plus is drawn");
        cx.simulate_click(plus.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();

        let new_chat = cx
            .debug_bounds("new-tab-item-new-chat")
            .expect("New Chat is drawn");
        cx.simulate_click(new_chat.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(cx.debug_bounds("new-chat-agent-menu").is_some());
        assert!(cx.debug_bounds("new-tab-chat-agent-codex").is_some());
        assert!(
            cx.debug_bounds("new-tab-chat-agent-pi").is_some(),
            "a Sirio-managed install is offered whether or not the CLI is on PATH"
        );
        assert!(
            cx.debug_bounds("new-tab-chat-agent-claude").is_none(),
            "an adapter with no resolvable launch source must not be offered"
        );

        let codex = cx
            .debug_bounds("new-tab-chat-agent-codex")
            .expect("the available adapter is selectable");
        cx.simulate_click(codex.center(), Modifiers::none());
        cx.run_until_parked();

        assert_eq!(
            selected_agents.borrow().as_slice(),
            &["codex"],
            "choosing a chat provider must carry its stable adapter id"
        );
    }

    /// The route to install another agent must survive having agents.
    ///
    /// It used to live only in the empty state: offered when nothing was
    /// available, gone the moment one agent worked -- so the user most likely
    /// to want a second agent was the one who could no longer find the way to
    /// get one. A blind review of the populated menu called it "a closed
    /// list", which is exactly what it was.
    #[gpui::test]
    async fn other_agents_stays_reachable_once_an_agent_is_available(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let opened = std::rc::Rc::new(std::cell::RefCell::new(false));
        let opened_for_callback = opened.clone();
        let window = cx.add_window(|_window, cx| {
            TabBar::new(cx)
                .with_chat_agents(vec![available_agent("codex", "Codex")])
                .with_chat_launch_sources(vec![(
                    "codex".to_string(),
                    LaunchSource::Builtin {
                        program: "codex-acp".into(),
                        args: vec![],
                    },
                )])
                .on_open_agent_settings(move || {
                    *opened_for_callback.borrow_mut() = true;
                })
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let plus = cx.debug_bounds("new-tab-button").expect("plus is drawn");
        cx.simulate_click(plus.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();
        let new_chat = cx
            .debug_bounds("new-tab-item-new-chat")
            .expect("New Chat is drawn");
        cx.simulate_click(new_chat.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("new-tab-chat-agent-codex").is_some(),
            "the populated case: an agent IS offered"
        );
        assert!(
            cx.debug_bounds("new-chat-empty").is_none(),
            "and the empty-state card is correctly absent"
        );
        let other = cx
            .debug_bounds("new-chat-other-agents")
            .expect("the route to more agents survives having one");
        cx.simulate_click(other.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            *opened.borrow(),
            "and it reaches the same destination the empty state did"
        );
    }

    /// F-TAB-08: clicking the "Other agents…" empty-state card, drawn when
    /// no supported agent is on PATH, must reach a real callback rather than
    /// being a dead static label.
    #[gpui::test]
    async fn clicking_the_no_agent_card_opens_agent_settings(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let opened = std::rc::Rc::new(std::cell::RefCell::new(false));
        let opened_for_callback = opened.clone();
        let window = cx.add_window(|_window, cx| {
            TabBar::new(cx)
                .with_chat_agents(vec![AgentAvailability {
                    id: "codex",
                    display_name: "Codex",
                    executable: None,
                }])
                .on_open_agent_settings(move || {
                    *opened_for_callback.borrow_mut() = true;
                })
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let plus = cx.debug_bounds("new-tab-button").expect("plus is drawn");
        cx.simulate_click(plus.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();
        let new_chat = cx
            .debug_bounds("new-tab-item-new-chat")
            .expect("New Chat is drawn");
        cx.simulate_click(new_chat.center(), Modifiers::none());
        cx.run_until_parked();

        let empty_card = cx
            .debug_bounds("new-chat-empty")
            .expect("the no-agent card is drawn");
        assert!(
            !*opened.borrow(),
            "the callback has not fired before the click"
        );
        cx.simulate_click(empty_card.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            *opened.borrow(),
            "clicking the no-agent card reaches on_open_agent_settings"
        );
    }

    #[gpui::test]
    async fn drawn_new_tab_menu_escape_dispatches_through_the_real_key_path(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| TabBar::new(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let button = cx
            .debug_bounds("new-tab-button")
            .expect("the plus control is in the drawn frame");
        cx.simulate_click(button.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        assert!(cx.debug_bounds("new-tab-menu").is_some());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("new-tab-menu").is_none(),
            "Escape closes the drawn menu through GPUI action dispatch"
        );
    }

    /// The collapsed Primary half pins the rail's `+` under its tab icons, at
    /// the bottom of a 40 px column. A bare `TabBar` would fill the window
    /// and put the button at its top, where the window edge rather than the
    /// placement decides where the menu lands.
    struct RailHost {
        tab_bar: gpui::Entity<TabBar>,
    }

    impl Render for RailHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .size_full()
                .child(
                    div()
                        .w(px(40.0))
                        .h_full()
                        .flex()
                        .flex_col()
                        .child(div().flex_1())
                        .child(self.tab_bar.clone()),
                )
                .child(div().id("secondary-gutter").flex_1().h_full())
        }
    }

    /// Failure modes: the rail draws the strip's `+` instead of its own; the
    /// menu hangs below the button, off the bottom of the window, and the
    /// window snap drags it over the button; the bounds accessors report a
    /// button the rail does not draw; the rail drops the menu's key context,
    /// so Escape no longer dismisses it.
    #[gpui::test]
    async fn rail_placement_opens_the_menu_above_the_button(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let tab_bar_cell: Rc<RefCell<Option<gpui::Entity<TabBar>>>> = Rc::new(RefCell::new(None));
        let tab_bar_cell_for_window = tab_bar_cell.clone();
        let window = cx.add_window(move |_window, cx| {
            let tab_bar = cx.new(|cx| {
                let mut bar = TabBar::new(cx);
                bar.set_placement(TabBarPlacement::Rail, cx);
                bar
            });
            *tab_bar_cell_for_window.borrow_mut() = Some(tab_bar.clone());
            RailHost { tab_bar }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let tab_bar = tab_bar_cell
            .borrow_mut()
            .take()
            .expect("the window build captured the tab bar entity");

        assert!(
            cx.debug_bounds("new-tab-button").is_none(),
            "the rail draws its own +, not the strip's"
        );
        let plus = cx
            .debug_bounds("primary-rail-new")
            .expect("the rail + is drawn");
        assert_eq!(
            tab_bar.read_with(&cx.cx, |bar, _| bar.new_button_bounds()),
            Some(plus),
            "new_button_bounds reports the drawn rail +"
        );
        assert_eq!(
            tab_bar.read_with(&cx.cx, |bar, _| bar.collapse_bounds()),
            None,
            "the rail draws no collapse button"
        );
        assert_eq!(
            tab_bar.read_with(&cx.cx, |bar, _| bar.new_terminal_row_bounds()),
            None,
            "no New Terminal row while the menu is closed"
        );

        cx.simulate_click(plus.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();

        let menu = cx
            .debug_bounds("new-tab-menu")
            .expect("clicking the rail + draws the menu");
        assert!(
            menu.bottom() <= plus.top(),
            "the menu hangs above the rail +: menu={menu:?} plus={plus:?}"
        );
        let new_terminal = cx
            .debug_bounds("new-tab-item-new-terminal")
            .expect("the open menu draws its New Terminal row");
        assert_eq!(
            tab_bar.read_with(&cx.cx, |bar, _| bar.new_terminal_row_bounds()),
            Some(new_terminal),
            "new_terminal_row_bounds reports the drawn New Terminal row"
        );

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("new-tab-menu").is_none(),
            "Escape dismisses the rail's menu as it does the strip's"
        );
        assert_eq!(
            tab_bar.read_with(&cx.cx, |bar, _| bar.new_terminal_row_bounds()),
            None,
            "a closed menu reports no New Terminal row"
        );
    }

    /// Failure modes: the click on collapse also counts as a press on the
    /// `+` and opens the menu; the callback fires twice or not at all; the
    /// button is drawn somewhere other than right of the `+`, or at another
    /// size; once hidden, `collapse_bounds` keeps reporting the last paint.
    #[gpui::test]
    async fn collapse_button_calls_back_without_opening_the_menu(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let collapses = Rc::new(Cell::new(0));
        let counted = collapses.clone();
        let tab_bar_cell: Rc<RefCell<Option<gpui::Entity<TabBar>>>> = Rc::new(RefCell::new(None));
        let tab_bar_cell_for_window = tab_bar_cell.clone();
        let window = cx.add_window(move |_window, cx| {
            let tab_bar = cx.new(|cx| {
                let mut bar = TabBar::new(cx).on_collapse(move || counted.set(counted.get() + 1));
                bar.set_collapse_visible(true, cx);
                bar
            });
            *tab_bar_cell_for_window.borrow_mut() = Some(tab_bar.clone());
            ResizeHost { tab_bar }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let tab_bar = tab_bar_cell
            .borrow_mut()
            .take()
            .expect("the window build captured the tab bar entity");

        let plus = cx.debug_bounds("new-tab-button").expect("the + is drawn");
        let collapse = cx
            .debug_bounds("primary-collapse-button")
            .expect("the collapse button is drawn while collapse is visible");
        assert!(
            collapse.left() >= plus.right(),
            "collapse sits right of the +: plus={plus:?} collapse={collapse:?}"
        );
        assert_eq!(collapse.size, plus.size, "collapse is the +'s size");
        assert_eq!(
            tab_bar.read_with(&cx.cx, |bar, _| bar.collapse_bounds()),
            Some(collapse),
            "collapse_bounds reports the drawn button"
        );

        cx.simulate_click(collapse.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();
        assert_eq!(collapses.get(), 1, "one click, one collapse");
        assert!(
            !tab_bar.read_with(&cx.cx, |bar, _| bar.is_menu_open()),
            "a click on collapse never opens the menu"
        );
        assert!(cx.debug_bounds("new-tab-menu").is_none());

        tab_bar.update(&mut cx.cx, |bar, cx| bar.set_collapse_visible(false, cx));
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("primary-collapse-button").is_none(),
            "a hidden collapse button is not drawn"
        );
        assert_eq!(
            tab_bar.read_with(&cx.cx, |bar, _| bar.collapse_bounds()),
            None,
            "a hidden collapse button reports no bounds"
        );
    }

    struct TabContextMenuFixture {
        actions: Rc<RefCell<Vec<TabContextAction>>>,
        items: Vec<TabContextItem>,
    }

    impl Render for TabContextMenuFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let actions = self.actions.clone();
            render_tab_context_menu(
                self.items.clone(),
                Rc::new(move |action, _, _| actions.borrow_mut().push(action)),
                *Theme::get(_cx),
            )
        }
    }

    #[gpui::test]
    async fn drawn_tab_context_menu_dispatches_enabled_actions_and_ignores_disabled_ones(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let actions = Rc::new(RefCell::new(Vec::new()));
        let window = cx.add_window(|_window, _cx| TabContextMenuFixture {
            actions: actions.clone(),
            items: vec![
                TabContextItem::enabled("Rename", "rename", TabContextAction::Rename),
                TabContextItem::separator(),
                TabContextItem::disabled(
                    "Close Tabs to the Right",
                    "close-right",
                    TabContextAction::CloseTabsToRight,
                ),
                TabContextItem::enabled("Close", "close", TabContextAction::Close),
            ],
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        assert!(cx.debug_bounds("tab-context-menu").is_some());
        assert!(cx.debug_bounds("tab-command-close-right").is_some());

        let disabled = cx
            .debug_bounds("tab-command-close-right")
            .expect("the disabled tab command is drawn");
        cx.simulate_click(disabled.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            actions.borrow().is_empty(),
            "a disabled tab command emits no action"
        );

        for (selector, expected) in [
            ("tab-command-rename", TabContextAction::Rename),
            ("tab-command-close", TabContextAction::Close),
        ] {
            let item = cx
                .debug_bounds(selector)
                .expect("the enabled tab command is drawn");
            cx.simulate_click(item.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(actions.borrow().last().copied(), Some(expected));
        }
    }

    /// A tab command runs when the left button is pressed and released over its row. A press
    /// that slides off the row and is let go elsewhere runs nothing, as on the "+" menu.
    #[gpui::test]
    async fn a_tab_command_pressed_and_released_elsewhere_runs_nothing(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let actions = Rc::new(RefCell::new(Vec::new()));
        let window = cx.add_window(|_window, _cx| TabContextMenuFixture {
            actions: actions.clone(),
            items: vec![
                TabContextItem::enabled("Rename", "rename", TabContextAction::Rename),
                TabContextItem::enabled("Close", "close", TabContextAction::Close),
            ],
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let row = cx
            .debug_bounds("tab-command-rename")
            .expect("the tab command is drawn")
            .center();
        let menu = cx
            .debug_bounds("tab-context-menu")
            .expect("the tab context menu is drawn");
        let off = gpui::point(menu.right() + px(40.0), row.y);
        cx.simulate_mouse_move(row, None, Modifiers::none());
        cx.simulate_mouse_down(row, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(off, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(off, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();

        assert!(
            actions.borrow().is_empty(),
            "a press let go off its row ran {:?}",
            actions.borrow()
        );
    }
}
