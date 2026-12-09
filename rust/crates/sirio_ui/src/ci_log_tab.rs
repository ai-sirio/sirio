//! A CI job's log in a read-only Secondary tab (spec B2 §7.4, §8, §15.2):
//! Ely chrome over a gpui `uniform_list` of lines, never wrapped, whose
//! groups fold. The log lives only in this entity: never on disk, never in
//! a trace.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use ely_gpui_component::{
    feedback::Callout,
    motion::Skeleton,
    primitives::{Icon as EIcon, IconName, Severity},
    theme::IconSize as EIconSize,
};
use gpui::{
    AnyElement, ClipboardItem, Context, EventEmitter, FontStyle, FontWeight, HighlightStyle,
    Hsla, IntoElement, ListHorizontalSizingBehavior, ParentElement, Render, Rgba, ScrollStrategy,
    Styled, Task, UnderlineStyle, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use sirio_forge::{ChangeRef, CheckJob, Forge, ForgeClient, ForgeError, LOG_TAIL_BYTES};
use sirio_theme::Theme;

use crate::ansi_log::{self, LogColor, LogDoc, LogFlavor, LogStyle, Mark};
use crate::change_request_tab::Slot;
use crate::ely_ui;
use crate::forge_source;
use crate::text_selection::selectable_text;

/// How often a running job's log is read again while the tab is drawn.
const RELOAD_EVERY: Duration = Duration::from_secs(5);

pub enum CiLogTabEvent {
    Close,
}

pub struct Loaded {
    doc: LogDoc,
    dropped: u64,
    complete: bool,
    published: bool,
}

pub struct CiLogTab {
    reference: ChangeRef,
    job: CheckJob,
    name: String,
    web_url: Option<String>,
    started: bool,
    client: Option<Arc<ForgeClient>>,
    unreachable: Option<String>,
    log: Slot<Loaded>,
    folded: BTreeSet<usize>,
    folds_chosen: bool,
    scroll: UniformListScrollHandle,
    /// How many blank rows the lines ended with in the last frame (see `render_body`).
    blank_rows: Cell<usize>,
    load_task: Option<Task<()>>,
    /// A read is on its way: a tick waits for it rather than starting a
    /// second download of the same log beside it.
    loading: bool,
    connect_task: Option<Task<()>>,
    generation: u64,
    paused_until: Option<i64>,
    renders: u64,
    renders_at_tick: u64,
    ticking: bool,
    copied: usize,
}

impl EventEmitter<CiLogTabEvent> for CiLogTab {}

impl CiLogTab {
    pub fn new(reference: ChangeRef, job: CheckJob, name: String, web_url: Option<String>) -> Self {
        Self {
            reference,
            job,
            name,
            web_url,
            started: false,
            client: None,
            unreachable: None,
            log: Slot::Idle,
            folded: BTreeSet::new(),
            folds_chosen: false,
            scroll: UniformListScrollHandle::new(),
            blank_rows: Cell::new(0),
            load_task: None,
            loading: false,
            connect_task: None,
            generation: 0,
            paused_until: None,
            renders: 0,
            renders_at_tick: 0,
            ticking: false,
            copied: 0,
        }
    }

    pub fn reference(&self) -> &ChangeRef {
        &self.reference
    }

    pub fn job(&self) -> &CheckJob {
        &self.job
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn web_url(&self) -> Option<&str> {
        self.web_url.as_deref()
    }

    /// `test · #101`.
    pub fn tab_title(&self) -> String {
        format!("{} · {}", self.name, self.reference.label())
    }

    /// The tab was shown: the first time, it connects and loads (a restored
    /// tab loads when shown, A §8).
    pub fn on_selected(&mut self, cx: &mut Context<Self>) {
        if !self.started {
            self.connect(cx);
        }
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        self.started = true;
        let Some(source) = forge_source::source(cx) else {
            self.unreachable = Some("Change requests are unavailable in this build.".to_string());
            cx.notify();
            return;
        };
        self.unreachable = None;
        let reference = self.reference.clone();
        self.connect_task = Some(cx.spawn(async move |this, cx| {
            let answer = cx.background_spawn(async move { source.client_for(&reference) }).await;
            let _ = this.update(cx, |tab, cx| match answer {
                Ok(client) => {
                    tab.client = Some(client);
                    tab.load(cx);
                }
                Err(connection) => {
                    tab.unreachable = Some(crate::change_request_tab::unreachable_text(&connection));
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    /// Reads the log again; the parse runs off the UI thread.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            self.connect(cx);
            return;
        };
        if self.rate_paused() {
            return;
        }
        self.generation += 1;
        let generation = self.generation;
        let job = self.job.clone();
        let flavor = match self.reference.forge {
            Forge::GitHub => LogFlavor::GitHub,
            Forge::GitLab => LogFlavor::GitLab,
        };
        self.log.begin();
        self.loading = true;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    client.job_log(&job).map(|log| Loaded {
                        doc: ansi_log::parse(&log.bytes, flavor),
                        dropped: log.dropped,
                        complete: log.complete,
                        published: log.published,
                    })
                })
                .await;
            let _ = this.update(cx, |tab, cx| {
                if tab.generation != generation {
                    return;
                }
                tab.loading = false;
                if let Err(ForgeError::RateLimited { reset_at, .. }) = &result {
                    tab.paused_until = Some(reset_at.unwrap_or_else(|| now_unix() + 60));
                }
                tab.log.finish(result);
                if !tab.folds_chosen
                    && let Some(loaded) = tab.log.value()
                {
                    tab.folded = ansi_log::default_folds(&loaded.doc);
                    tab.folds_chosen = true;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn rate_paused(&self) -> bool {
        self.paused_until.is_some_and(|until| now_unix() < until)
    }

    fn running(&self) -> bool {
        self.log.value().is_some_and(|loaded| !loaded.complete)
    }

    /// While the job runs, a reload every 5 s — only if the tab was drawn
    /// since the last tick (the Changes surface's rule): a hidden tab costs
    /// the forge nothing.
    fn ensure_ticking(&mut self, cx: &mut Context<Self>) {
        if self.ticking || !self.running() {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RELOAD_EVERY).await;
                let carry_on = this.update(cx, |tab, cx| {
                    if !tab.running() {
                        tab.ticking = false;
                        return false;
                    }
                    // The drawn mark is spent only by a read that starts: a
                    // tick during a rate limit leaves it for the first tick
                    // after the reset.
                    if tab.renders != tab.renders_at_tick && !tab.loading && !tab.rate_paused() {
                        tab.renders_at_tick = tab.renders;
                        tab.load(cx);
                    }
                    true
                });
                if !matches!(carry_on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    pub fn toggle(&mut self, group: usize, cx: &mut Context<Self>) {
        if !self.folded.remove(&group) {
            self.folded.insert(group);
        }
        cx.notify();
    }

    /// Unfolds what hides the first error and scrolls it to the top.
    pub fn jump_to_first_error(&mut self, cx: &mut Context<Self>) {
        let Some(loaded) = self.log.value() else { return };
        let Some(line) = loaded.doc.first_error else { return };
        let mut holder = loaded.doc.lines[line].group;
        while let Some(group) = holder {
            self.folded.remove(&group);
            holder = loaded.doc.groups[group].parent;
        }
        let rows = ansi_log::visible_lines(&loaded.doc, &self.folded);
        if let Some(row) = rows.iter().position(|visible| *visible == line) {
            self.scroll.scroll_to_item(row, ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        self.copied = text.len();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    pub fn copy_all(&mut self, cx: &mut Context<Self>) {
        if let Some(loaded) = self.log.value() {
            let text = ansi_log::plain_text(&loaded.doc);
            self.copy(text, cx);
        }
    }

    pub fn copy_group(&mut self, group: usize, cx: &mut Context<Self>) {
        if let Some(loaded) = self.log.value() {
            let text = ansi_log::group_text(&loaded.doc, group);
            self.copy(text, cx);
        }
    }

    /// The socket's way in: the same handlers the toolbar and the chevrons call.
    pub fn control_view(
        &mut self,
        toggle: Option<usize>,
        jump_error: bool,
        refresh: bool,
        copy: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if refresh {
            self.load(cx);
        }
        if let Some(group) = toggle {
            let known = self.log.value().is_some_and(|loaded| group < loaded.doc.groups.len());
            if !known {
                return Err(format!("no group {group}"));
            }
            self.toggle(group, cx);
        }
        if jump_error {
            self.jump_to_first_error(cx);
        }
        match copy {
            None => {}
            Some("all") => self.copy_all(cx),
            Some(group) => {
                let group = group.parse().map_err(|_| format!("copy takes all or a group number, not {group}"))?;
                self.copy_group(group, cx);
            }
        }
        Ok(())
    }

    pub fn report(&self) -> Vec<(String, String)> {
        let state = if self.unreachable.is_some() {
            "unreachable"
        } else {
            match &self.log {
                Slot::Idle => "idle",
                Slot::Loading => "loading",
                Slot::Failed(_) | Slot::Loaded { stale: Some(_), .. } => "error",
                Slot::Loaded { value, .. } if !value.published => "not-published",
                Slot::Loaded { .. } => "loaded",
            }
        };
        let loaded = self.log.value();
        let doc = loaded.map(|loaded| &loaded.doc);
        let visible = doc.map(|doc| ansi_log::visible_lines(doc, &self.folded));
        let scroll = self.scroll.0.borrow();
        let top_index = scroll.deferred_scroll_to_item.as_ref().map_or_else(
            || scroll.base_handle.logical_scroll_top().0,
            |pending| pending.item_index,
        );
        // Lines that all fit leave nothing to scroll: a jump keeps row 0 on
        // top, and the error is on screen anyway.
        let scrollable = scroll.base_handle.max_offset().y > px(0.0);
        let top = visible
            .as_ref()
            .and_then(|rows| rows.get(top_index).copied())
            .map_or("-".to_string(), |line| line.to_string());
        let message = match &self.log {
            Slot::Failed(error) => error.to_string(),
            Slot::Loaded { stale: Some(error), .. } => error.to_string(),
            _ => self.unreachable.clone().unwrap_or_default(),
        };
        vec![
            ("title".into(), self.tab_title()),
            ("state".into(), state.into()),
            (
                "job".into(),
                if loaded.is_some_and(|loaded| loaded.complete) {
                    "complete"
                } else {
                    "running"
                }.into(),
            ),
            ("lines".into(), doc.map_or(0, |doc| doc.lines.len()).to_string()),
            ("visible".into(), visible.as_ref().map_or(0, Vec::len).to_string()),
            ("groups".into(), doc.map_or(0, |doc| doc.groups.len()).to_string()),
            (
                "folded".into(),
                if self.folded.is_empty() {
                    "-".into()
                } else {
                    self.folded.iter().map(usize::to_string).collect::<Vec<_>>().join(",")
                },
            ),
            (
                "first_error".into(),
                doc.and_then(|doc| doc.first_error)
                    .map_or("-".into(), |line| line.to_string()),
            ),
            ("top".into(), top),
            ("scrollable".into(), if scrollable { "yes" } else { "no" }.into()),
            (
                "error_shown".into(),
                match (doc.and_then(|doc| doc.first_error), visible.as_ref()) {
                    (Some(line), Some(rows)) if rows.contains(&line) => "yes",
                    _ => "no",
                }.into(),
            ),
            ("dropped".into(), loaded.map_or(0, |loaded| loaded.dropped).to_string()),
            (
                "truncated".into(),
                if loaded.is_some_and(|loaded| loaded.dropped > 0) {
                    "yes"
                } else {
                    "no"
                }.into(),
            ),
            ("message".into(), message),
            ("copied".into(), self.copied.to_string()),
        ]
    }
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// Every row the same height: the list measures one and trusts it.
const ROW_HEIGHT: f32 = 18.0;

/// `ROW_HEIGHT` at the interface font size, where the line's text is drawn.
fn row_height(theme: &Theme) -> gpui::Pixels {
    theme.typography.scaled(ROW_HEIGHT)
}

fn colour(colour: LogColor, theme: &Theme) -> Hsla {
    match colour {
        LogColor::Ansi(index) => theme.ely.ansi[usize::from(index.min(15))],
        LogColor::Indexed(index) => {
            let (red, green, blue) = ansi_log::indexed_rgb(index);
            rgb_hsla(red, green, blue)
        }
        LogColor::Rgb(red, green, blue) => rgb_hsla(red, green, blue),
    }
}

fn rgb_hsla(red: u8, green: u8, blue: u8) -> Hsla {
    Rgba {
        r: f32::from(red) / 255.0,
        g: f32::from(green) / 255.0,
        b: f32::from(blue) / 255.0,
        a: 1.0,
    }.into()
}

fn highlight(style: &LogStyle, theme: &Theme) -> HighlightStyle {
    HighlightStyle {
        color: style.fg.map(|fg| colour(fg, theme)),
        background_color: style.bg.map(|bg| colour(bg, theme)),
        font_weight: style.bold.then_some(FontWeight::BOLD),
        font_style: style.italic.then_some(FontStyle::Italic),
        underline: style.underline.then_some(UnderlineStyle { thickness: px(1.0), ..Default::default() }),
        fade_out: style.dim.then_some(0.4),
        ..Default::default()
    }
}

impl Render for CiLogTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ely::sync_theme_if_changed(cx);
        if !self.started {
            cx.defer_in(window, |tab, _window, cx| tab.connect(cx));
        }
        self.renders = self.renders.wrapping_add(1);
        self.ensure_ticking(cx);
        let theme = Theme::get(cx).clone();
        let entity = cx.entity();
        div()
            .id("ci-log")
            .debug_selector(|| "ci-log".to_owned())
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.ely.bg)
            .text_color(theme.ely.fg)
            .child(self.render_toolbar(&theme, &entity))
            .child(self.render_body(&theme, &entity, window, cx))
    }
}

impl CiLogTab {
    fn render_toolbar(&self, theme: &Theme, entity: &gpui::Entity<Self>) -> AnyElement {
        let loaded = self.log.value().is_some();
        let has_error = self.log.value().is_some_and(|log| log.doc.first_error.is_some());
        let complete = self.log.value().is_some_and(|log| log.complete);
        div().flex().items_center().px(px(12.0)).py(px(6.0)).gap(px(8.0))
            .border_b_1().border_color(theme.ely.border)
            .child(div().text_size(theme.typography.scaled(14.0)).font_weight(FontWeight::SEMIBOLD).child(self.name.clone()))
            .child(div().text_size(theme.typography.scaled(14.0)).text_color(if complete { theme.ely.fg_subtle } else { theme.ely.warning })
                .child(if complete { "complete" } else { "running" }))
            .child(div().flex_1())
            .child(ely_ui::icon_button("ci-log-refresh", IconName::RefreshCw, "Refresh", true, {
                let entity = entity.clone();
                move |_, cx| entity.update(cx, |tab, cx| tab.load(cx))
            }))
            .child(ely_ui::icon_button("ci-log-jump-error", IconName::CircleAlert, "Jump to first error", has_error, {
                let entity = entity.clone();
                move |_, cx| entity.update(cx, |tab, cx| tab.jump_to_first_error(cx))
            }))
            .child(ely_ui::icon_button("ci-log-copy", IconName::Copy, "Copy log", loaded, {
                let entity = entity.clone();
                move |_, cx| entity.update(cx, |tab, cx| tab.copy_all(cx))
            }))
            .child(ely_ui::icon_button("ci-log-browser", IconName::ExternalLink, "Open in browser", self.web_url.is_some(), {
                let url = self.web_url.clone();
                move |_, cx| if let Some(url) = &url { cx.open_url(url) }
            }))
            .into_any_element()
    }

    fn render_retry(&self, connect: bool, entity: &gpui::Entity<Self>) -> AnyElement {
        let view = entity.clone();
        ely_ui::text_button("ci-log-retry", "Retry", None, ely_ui::ButtonState::IDLE, move |_, cx| {
            view.update(cx, |tab, cx| {
                if connect { tab.connect(cx); } else { tab.load(cx); }
            });
        })
    }

    fn render_close(&self, entity: &gpui::Entity<Self>) -> AnyElement {
        let view = entity.clone();
        ely_ui::text_button("ci-log-close", "Close", None, ely_ui::ButtonState::IDLE, move |_, cx| {
            view.update(cx, |_, cx| cx.emit(CiLogTabEvent::Close));
        })
    }

    fn render_failure(&self, text: String, connect: bool, entity: &gpui::Entity<Self>) -> AnyElement {
        div().p(px(12.0)).flex().flex_col().gap(px(8.0))
            .child(Callout::new(Severity::Danger).title("Log unavailable")
                .child(selectable_text(text)))
            .child(self.render_retry(connect, entity))
            .child(self.render_close(entity))
            .into_any_element()
    }

    fn render_body(
        &self,
        theme: &Theme,
        entity: &gpui::Entity<Self>,
        window: &Window,
        cx: &gpui::App,
    ) -> AnyElement {
        let panel = || div().p(px(12.0)).flex().flex_col().gap(px(8.0));
        if let Some(text) = &self.unreachable {
            return self.render_failure(text.clone(), true, entity);
        }
        if let Slot::Failed(error) = &self.log {
            return self.render_failure(error.to_string(), false, entity);
        }
        let Some(loaded) = self.log.value() else {
            return panel().children((0..12usize).map(|row| {
                Skeleton::new(("ci-log-skeleton", row))
                    .h(px(12.0))
                    .w(gpui::relative([0.60, 0.85, 0.40][row % 3]))
            })).into_any_element();
        };
        if !loaded.published {
            if let Slot::Loaded { stale: Some(error), .. } = &self.log {
                return self.render_failure(error.to_string(), false, entity);
            }
            return panel()
                .child(ely_ui::message(Severity::Info,
                    "The log is not available until the job finishes.".into(), "ci-log-unavailable", theme))
                .child(self.render_retry(false, entity))
                .into_any_element();
        }
        let mut body = div().flex_1().min_h(px(0.0)).flex().flex_col();
        if let Slot::Loaded { stale: Some(error), .. } = &self.log {
            body = body.child(self.render_failure(error.to_string(), false, entity));
        }
        if loaded.dropped > 0 {
            let url = self.web_url.clone();
            body = body.child(panel()
                .child(ely_ui::message(Severity::Info, format!(
                    "Showing the last {} MiB of the log; {} MiB before it are on the forge.",
                    LOG_TAIL_BYTES / (1024 * 1024), (loaded.dropped + 524_288) / 1_048_576,
                ), "ci-log-truncated", theme))
                .child(ely_ui::text_button("ci-log-truncated-browser", "Open in browser", Some(IconName::ExternalLink),
                    ely_ui::ButtonState::enabled(url.is_some()), move |_, cx| {
                        if let Some(url) = &url { cx.open_url(url); }
                    })));
        }
        let rows = ansi_log::visible_lines(&loaded.doc, &self.folded);
        let digits = loaded.doc.lines.len().max(1).to_string().len();
        let longest = rows.iter().enumerate()
            .max_by_key(|(_, line)| loaded.doc.lines[**line].text.len())
            .map(|(row, _)| row);
        let view = entity.clone();
        let handle = self.scroll.0.borrow().base_handle.clone();
        // While the lines overflow sideways their bar's track lies over the bottom of the pane and
        // takes the presses there: the lines end with blank rows, so that scrolled to the end the
        // last line is above the track. The rows are never lines of the log: nothing in them is
        // selected, copied or counted.
        let blank_rows = crate::scroll::rows_below_for_horizontal_bar(
            &handle, row_height(theme), window, cx,
        );
        // A log at its end when the bar comes in stays at its end: the rows that come with it would
        // otherwise leave the last line under the track until the next wheel. Only the frame that
        // adds them asks, and not while a scroll is still pending in it (a jump to the first error
        // made in that same frame). A jump applied in an earlier frame is not remembered: if it
        // left the log at its end and the rows arrive later, the log moves to the new end.
        if blank_rows > self.blank_rows.replace(blank_rows)
            && self.scroll.is_scrolled_to_end() == Some(true)
            && self.scroll.0.borrow().deferred_scroll_to_item.is_none()
        {
            self.scroll.scroll_to_bottom();
        }
        let line_count = rows.len();
        let list = uniform_list("ci-log-lines", line_count + blank_rows, move |range, _window, cx| {
            let tab = view.read(cx);
            let theme = Theme::get(cx).clone();
            let Some(loaded) = tab.log.value() else { return Vec::new() };
            range.map(|row| match rows.get(row) {
                Some(line) => tab.render_line(*line, &loaded.doc, digits, &theme, &view),
                None => div().h(row_height(&theme)).into_any_element(),
            }).collect()
        })
        .debug_selector(|| "ci-log-lines".to_owned())
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .with_width_from_item(longest)
        .track_scroll(&self.scroll)
        .size_full()
        .font_family(theme.typography.code_family)
        .text_size(theme.typography.scaled(12.0))
        .line_height(row_height(theme));
        body.child(div().flex_1().min_h(px(0.0)).relative()
            .child(list)
            .child(crate::scroll::bar("ci-log-bar", &handle))
            .child(crate::scroll::horizontal_bar("ci-log-horizontal-bar", &handle)))
            .into_any_element()
    }

    fn render_line(
        &self,
        line: usize,
        doc: &LogDoc,
        digits: usize,
        theme: &Theme,
        view: &gpui::Entity<Self>,
    ) -> AnyElement {
        let row = &doc.lines[line];
        let mut rendered = div().h(row_height(theme)).flex().items_center().gap(px(12.0)).whitespace_nowrap()
            .child(div().w(px(digits as f32 * 8.0 * f32::from(theme.typography.scaled(12.0)) / 12.0 + 12.0)).flex_none().text_right()
                .text_color(theme.ely.fg_subtle).child((line + 1).to_string()));
        if let Some(group) = row.opens {
            let folded = self.folded.contains(&group);
            let toggle_view = view.clone();
            let copy_view = view.clone();
            rendered = rendered.child(div().id(("ci-log-group", group))
                .debug_selector(move || format!("ci-log-group-{group}"))
                .flex().items_center().gap(px(6.0)).cursor_pointer()
                .on_click(move |_, _, cx| toggle_view.update(cx, |tab, cx| tab.toggle(group, cx)))
                .child(EIcon::new(if folded { IconName::ChevronRight } else { IconName::ChevronDown }).size(EIconSize::Sm))
                .child(div().text_color(theme.ely.fg).font_weight(FontWeight::SEMIBOLD).child(row.text.clone())))
                .child(div().id(("ci-log-group-copy", group)).child(
                    ely_ui::icon_button("ci-log-group-copy", IconName::Copy, "Copy group", true,
                        move |_, cx| copy_view.update(cx, |tab, cx| tab.copy_group(group, cx)))));
        } else {
            let tone = match row.mark {
                Some(Mark::Error) => theme.ely.danger,
                Some(Mark::Warning) => theme.ely.warning,
                Some(Mark::Notice) => theme.ely.info,
                None => theme.ely.fg,
            };
            rendered = rendered.child(div().debug_selector(|| "ci-log-line-text".to_owned()).text_color(tone).child(
                selectable_text(row.text.clone()).id(("ci-log-line", line))
                    .highlights(row.spans.iter().map(|(range, style)| {
                        (range.clone(), highlight(style, theme))
                    }).collect())));
        }
        rendered.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_selection::testing;
    use gpui::{TestAppContext, VisualTestContext};

    /// `count` rows of the same `text` after their number.
    fn rows_of(count: usize, text: &str) -> String {
        (0..count)
            .map(|row| format!("line {row:03} {text}\n"))
            .collect()
    }

    /// Sixty rows, each wider than the pane.
    fn wide_log() -> String {
        rows_of(60, &"x".repeat(300))
    }

    /// Sixty rows that all fit the pane sideways.
    fn narrow_log() -> String {
        rows_of(60, "short")
    }

    /// `log` as a job's loaded, complete log.
    fn loaded(log: &str) -> Loaded {
        Loaded {
            doc: ansi_log::parse(log.as_bytes(), LogFlavor::GitHub),
            dropped: 0,
            complete: true,
            published: true,
        }
    }

    /// Frames until the bars have settled: a bar is drawn from the geometry the frame before
    /// left, so it comes in a frame after the content that needs it.
    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.simulate_next_frame(cx);
            });
        }
        cx.run_until_parked();
    }

    /// A tab holding the loaded, complete `log`, drawn until its bars have settled.
    fn drawn_log(
        cx: &mut TestAppContext,
        log: String,
    ) -> (gpui::Entity<CiLogTab>, &mut VisualTestContext) {
        cx.update(crate::ely::init);
        let (tab, _, cx) = testing::host(cx, move |_, _| {
            let reference = ChangeRef {
                forge: Forge::GitHub,
                host: "github.com".into(),
                project: "owner/repo".into(),
                number: 1,
            };
            let job = CheckJob {
                job_id: 1,
                run_id: None,
                retryable: false,
            };
            let mut tab = CiLogTab::new(reference, job, "test".into(), None);
            // Loaded and complete: the render neither connects nor ticks.
            tab.started = true;
            tab.log.finish(Ok(loaded(&log)));
            tab
        });
        settle(cx);
        (tab, cx)
    }

    /// The height of one row of the log.
    fn one_row(cx: &mut VisualTestContext) -> gpui::Pixels {
        cx.update(|_, cx| row_height(Theme::get(cx)))
    }

    /// The sideways bar's track takes a press in its whole height, so a row lying under it is
    /// clickable only above the track and covered the rest. Scrolled to its end, a log wider
    /// than the pane therefore keeps its last row's text clear of the track, by less than a
    /// row: the room is a blank row's, not more.
    #[gpui::test]
    async fn a_log_wider_than_the_pane_ends_with_its_last_row_above_the_sideways_bar(
        cx: &mut TestAppContext,
    ) {
        let (tab, cx) = drawn_log(cx, wide_log());
        let lines = cx
            .debug_bounds("ci-log-lines")
            .expect("the log's lines are drawn");
        testing::wheel_to_end(cx, lines.center());
        let track = cx
            .debug_bounds("ci-log-horizontal-bar-track")
            .expect("lines wider than the pane show a horizontal bar");
        let text = cx
            .debug_bounds("ci-log-line-text")
            .expect("the last row's text is drawn");
        let row = one_row(cx);

        assert_eq!(
            tab.read_with(&cx.cx, |tab, _| tab.scroll.is_scrolled_to_end()),
            Some(true),
            "the wheel did not take the log to its end, so the row below is not its last"
        );
        assert!(
            text.bottom() <= track.top() + px(0.5),
            "the last row's text {text:?} reaches into the sideways bar's track {track:?}"
        );
        assert!(
            track.top() - text.bottom() < row,
            "the last row ends {:?} above the track, a row ({row:?}) or more: too much room \
             is kept clear",
            track.top() - text.bottom()
        );
    }

    /// Keeping the end of the log clear of the sideways bar must not cost the rows above it
    /// their place: while the log scrolls, its rows are drawn down to the bottom edge of the
    /// lines, even where a row's top lies in the strip the bar's track covers. From one row
    /// back from the end, a few pixels at a time, the lowest drawn line reaches the bottom edge.
    #[gpui::test]
    async fn a_log_wider_than_the_pane_draws_its_rows_to_the_bottom_edge_while_it_scrolls(
        cx: &mut TestAppContext,
    ) {
        let (_tab, cx) = drawn_log(cx, wide_log());
        let lines = cx
            .debug_bounds("ci-log-lines")
            .expect("the log's lines are drawn");
        testing::wheel_to_end(cx, lines.center());
        let row = one_row(cx);
        // The blank row at the end is then off the pane, and the rows above it are what is drawn.
        testing::wheel(cx, lines.center(), row);
        for _ in 0..6 {
            // The line-text selector is registered by every drawn row in index order, so the
            // bounds the context holds are the lowest drawn row's.
            let text = cx
                .debug_bounds("ci-log-line-text")
                .expect("the last row's text is drawn");
            assert!(
                text.bottom() >= lines.bottom() - px(0.5),
                "the lowest drawn line ends at {:?}, above the bottom edge of the lines at {:?}: \
                 a row that starts in the bar's strip is not drawn",
                text.bottom(),
                lines.bottom()
            );
            testing::wheel(cx, lines.center(), px(3.0));
        }
    }

    /// With nothing to scroll sideways no bar is drawn, and nothing is kept clear for it:
    /// scrolled to its end the log has its last row against the bottom edge of its lines.
    #[gpui::test]
    async fn a_log_that_fits_the_pane_sideways_keeps_no_room_clear_at_its_end(
        cx: &mut TestAppContext,
    ) {
        let (tab, cx) = drawn_log(cx, narrow_log());
        let lines = cx
            .debug_bounds("ci-log-lines")
            .expect("the log's lines are drawn");
        testing::wheel_to_end(cx, lines.center());
        let text = cx
            .debug_bounds("ci-log-line-text")
            .expect("the last row's text is drawn");

        assert!(
            cx.debug_bounds("ci-log-horizontal-bar-track").is_none(),
            "the premise: short lines draw no sideways bar"
        );
        assert_eq!(
            tab.read_with(&cx.cx, |tab, _| tab.scroll.is_scrolled_to_end()),
            Some(true),
            "the wheel did not take the log to its end, so the row below is not its last"
        );
        assert!(
            (lines.bottom() - text.bottom()).abs() <= px(0.5),
            "the last row ends {:?} above the bottom edge of the lines: room is kept clear \
             for a bar that is not drawn",
            lines.bottom() - text.bottom()
        );
    }

    /// A log the user has scrolled to its end stays at its end when the sideways bar comes in
    /// under it (a group unfolded that holds the widest row, a pane made narrower): the last
    /// row is not left under the bar's track until the next wheel.
    #[gpui::test]
    async fn a_log_at_its_end_stays_there_when_the_sideways_bar_comes_in(
        cx: &mut TestAppContext,
    ) {
        let (tab, cx) = drawn_log(cx, narrow_log());
        let lines = cx
            .debug_bounds("ci-log-lines")
            .expect("the log's lines are drawn");
        testing::wheel_to_end(cx, lines.center());
        assert!(
            cx.debug_bounds("ci-log-horizontal-bar-track").is_none(),
            "the premise: short lines draw no sideways bar"
        );

        // The same sixty rows, now wider than the pane.
        tab.update(cx, |tab, cx| {
            tab.log.finish(Ok(loaded(&wide_log())));
            cx.notify();
        });
        settle(cx);

        let track = cx
            .debug_bounds("ci-log-horizontal-bar-track")
            .expect("lines wider than the pane show a horizontal bar");
        let text = cx
            .debug_bounds("ci-log-line-text")
            .expect("the last row's text is drawn");
        assert_eq!(
            tab.read_with(&cx.cx, |tab, _| tab.scroll.is_scrolled_to_end()),
            Some(true),
            "the log left its end when the bar came in"
        );
        assert!(
            text.bottom() <= track.top() + px(0.5),
            "the last row's text {text:?} lies under the sideways bar's track {track:?}"
        );
    }

    /// A reader in the middle of the log is not moved when the sideways bar comes in: only a log
    /// at its end is kept there. Two hundred rows leave room to be half way down.
    #[gpui::test]
    async fn a_log_in_the_middle_stays_where_it_is_when_the_sideways_bar_comes_in(
        cx: &mut TestAppContext,
    ) {
        let (tab, cx) = drawn_log(cx, rows_of(200, "short"));
        let lines = cx
            .debug_bounds("ci-log-lines")
            .expect("the log's lines are drawn");
        testing::wheel(cx, lines.center(), px(-900.0));
        let state = |cx: &mut VisualTestContext| {
            tab.read_with(&cx.cx, |tab, _| {
                (
                    tab.scroll.is_scrolled_to_end(),
                    tab.scroll.0.borrow().base_handle.offset().y,
                )
            })
        };
        let (at_end, offset) = state(cx);
        assert_eq!(
            at_end,
            Some(false),
            "the premise: the wheel left the log in the middle, not at either end"
        );
        assert!(
            offset <= px(-800.0),
            "the premise: the log is well below its top, at {offset:?}"
        );

        tab.update(cx, |tab, cx| {
            tab.log.finish(Ok(loaded(&rows_of(200, &"x".repeat(300)))));
            cx.notify();
        });
        settle(cx);

        assert!(
            cx.debug_bounds("ci-log-horizontal-bar-track").is_some(),
            "the premise: the lines are now wider than the pane and show a horizontal bar"
        );
        let (at_end, moved) = state(cx);
        assert_ne!(
            at_end,
            Some(true),
            "the log was taken to its end when the bar came in"
        );
        assert!(
            (moved - offset).abs() <= px(0.5),
            "the log moved from {offset:?} to {moved:?} when the bar came in"
        );
    }

    /// A press that starts on the log's sideways bar, and the drag after it, scroll the lines
    /// and start no text selection: the bar is the track's, never the log's text. The log is
    /// scrolled to where the last row's text lies under the track: the thumb is pressed on a
    /// line of text, and the pointer wanders up over the first line during the drag, as a hand
    /// does.
    #[gpui::test]
    async fn a_drag_on_the_sideways_bar_scrolls_the_log_and_selects_nothing(
        cx: &mut TestAppContext,
    ) {
        let (tab, cx) = drawn_log(cx, wide_log());

        // At its very end the log keeps its last row clear of the track, so the press would land
        // on blank space. A row and a few pixels back from the end, the last row's text lies
        // under the track: it spans from the track's top edge to 6 px below the lines.
        let lines = cx
            .debug_bounds("ci-log-lines")
            .expect("the log's lines are drawn");
        testing::wheel_to_end(cx, lines.center());
        let row = one_row(cx);
        testing::wheel(cx, lines.center(), row + px(6.0));
        let track = cx
            .debug_bounds("ci-log-horizontal-bar-track")
            .expect("lines wider than the pane show a horizontal bar");
        let text = cx
            .debug_bounds("ci-log-line-text")
            .expect("the last row's text is drawn");

        testing::assert_bar_drag_scrolls_and_selects_nothing(
            cx,
            track,
            px(80.0),
            text,
            lines.top() + px(10.0),
            |cx| {
                tab.read_with(&cx.cx, |tab, _| {
                    tab.scroll.0.borrow().base_handle.offset().x
                })
            },
        );
    }
}
