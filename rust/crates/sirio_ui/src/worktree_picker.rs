//! The worktree select the centre shows when no worktree is selected: every
//! worktree of every project, as `project / branch`, searchable.
//!
//! Ely's `SearchableMenu` draws it: a button that opens the rows under a filter
//! field. The picker reports a *path*, not an index, so the host can route the
//! choice down the same selection path a sidebar click takes; each row carries
//! the path of its own choice, so a list that changed since the menu was last
//! drawn cannot send a pick to the wrong worktree.

use ely_gpui_component::menus::{Menu, MenuItem, SearchableMenu};
use gpui::{Context, EventEmitter, SharedString, Window, div, prelude::*};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeChoice {
    pub project: SharedString,
    pub branch: SharedString,
    pub path: PathBuf,
}

impl WorktreeChoice {
    /// The row text: `project / branch`.
    pub fn label(&self) -> SharedString {
        format!("{} / {}", self.project, self.branch).into()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreePickerEvent {
    Selected(PathBuf),
}

pub struct WorktreePicker {
    choices: Vec<WorktreeChoice>,
}

impl EventEmitter<WorktreePickerEvent> for WorktreePicker {}

impl WorktreePicker {
    pub fn new(choices: Vec<WorktreeChoice>, _: &mut Context<Self>) -> Self {
        Self { choices }
    }

    /// Replaces the list. A no-op when nothing changed, so the host may call
    /// it every frame; the menu is built from the list on every draw, so an
    /// open menu follows a changed one.
    pub fn set_choices(&mut self, choices: Vec<WorktreeChoice>, cx: &mut Context<Self>) {
        if choices == self.choices {
            return;
        }
        self.choices = choices;
        cx.notify();
    }

    pub fn choices(&self) -> &[WorktreeChoice] {
        &self.choices
    }
}

impl Render for WorktreePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picker = cx.weak_entity();
        let menu = self.choices.iter().fold(Menu::new(), |menu, choice| {
            let (picker, path) = (picker.clone(), choice.path.clone());
            menu.item(
                MenuItem::new(choice.label())
                    .selectors(
                        format!("worktree-picker-row-{}", choice.path.display()),
                        None,
                    )
                    .on_click(move |_, cx| {
                        picker
                            .update(cx, |_, cx| {
                                cx.emit(WorktreePickerEvent::Selected(path.clone()))
                            })
                            .ok();
                    }),
            )
        });
        div()
            .id("worktree-picker")
            .debug_selector(|| "worktree-picker".to_owned())
            .child(SearchableMenu::new(
                "worktree-picker-menu",
                "Select a worktree",
                menu,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Entity, KeyUpEvent, Keystroke, Modifiers, TestAppContext, VisualTestContext};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    fn choice(project: &str, branch: &str, path: &str) -> WorktreeChoice {
        WorktreeChoice {
            project: project.to_owned().into(),
            branch: branch.to_owned().into(),
            path: PathBuf::from(path),
        }
    }

    /// The page the picker sits in: a column, centred as the centre surface centres it, so the
    /// picker is as wide as its button and a click at its middle is a click on the button.
    struct Page {
        picker: Entity<WorktreePicker>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .child(self.picker.clone())
        }
    }

    type Seen = Rc<RefCell<Vec<WorktreePickerEvent>>>;

    /// A picker over `choices` in a window, and what it emits.
    fn mount(
        choices: Vec<WorktreeChoice>,
        cx: &mut TestAppContext,
    ) -> (Entity<WorktreePicker>, Seen, &mut VisualTestContext) {
        cx.update(|cx| {
            sirio_theme::Theme::init(cx);
            crate::ely::init(cx);
        });
        let picker = cx.new(|cx| WorktreePicker::new(choices, cx));
        let seen = Seen::default();
        let sink = seen.clone();
        cx.update(|cx| {
            cx.subscribe(&picker, move |_, event: &WorktreePickerEvent, _| {
                sink.borrow_mut().push(event.clone())
            })
            .detach()
        });
        let (_, cx) = cx.add_window_view({
            let picker = picker.clone();
            move |_, _| Page { picker }
        });
        settle(cx);
        (picker, seen, cx)
    }

    fn settle(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }

    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        let at = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("`{selector}` is drawn"))
            .center();
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.simulate_click(at, Modifiers::none());
        settle(cx);
    }

    /// Whether a row is drawn, found by Sirio's own selector (`worktree-picker-row-` and the
    /// choice's path), so two choices with one label are still two rows.
    fn drawn(selector: &'static str, cx: &mut VisualTestContext) -> bool {
        cx.debug_bounds(selector).is_some()
    }

    /// Opens the menu with a click on its button.
    fn open(cx: &mut VisualTestContext) {
        click("worktree-picker", cx);
    }

    /// Presses and releases `key`, with a frame in between as on a real keyboard: the menu runs
    /// the row on Enter's release.
    fn press(key: &'static str, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes(key);
        settle(cx);
        cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse(key).expect("a key"),
        });
        settle(cx);
    }

    /// The pick of a row is the pick of the row that was shown: the choices change before the
    /// menu is opened, and the first row of the new list is the one reported, not whatever the
    /// old list held at its place.
    #[gpui::test]
    async fn a_pick_after_the_choices_change_reports_the_new_path(cx: &mut TestAppContext) {
        let a = choice("sirio", "main", "/repos/sirio");
        let b = choice("sirio", "feature", "/repos/sirio-feature");
        let c = choice("other", "dev", "/repos/other");
        let (picker, seen, cx) = mount(vec![a.clone(), b], cx);
        picker.update(cx, |picker, cx| picker.set_choices(vec![c.clone(), a], cx));
        settle(cx);

        open(cx);
        assert!(
            !drawn("worktree-picker-row-/repos/sirio-feature", cx),
            "the row of the dropped choice is gone"
        );
        let first = cx
            .debug_bounds("worktree-picker-row-/repos/other")
            .expect("the new choice is drawn");
        let second = cx
            .debug_bounds("worktree-picker-row-/repos/sirio")
            .expect("the kept choice is drawn");
        assert!(first.top() < second.top(), "the new choice leads the list");
        click("worktree-picker-row-/repos/other", cx);

        assert_eq!(*seen.borrow(), vec![WorktreePickerEvent::Selected(c.path)]);
    }

    #[gpui::test]
    async fn a_selection_reports_the_path_of_the_row_chosen(cx: &mut TestAppContext) {
        let (_, seen, cx) = mount(
            vec![
                choice("sirio", "main", "/repos/sirio"),
                choice("sirio", "feature", "/repos/sirio-feature"),
            ],
            cx,
        );

        open(cx);
        click("worktree-picker-row-/repos/sirio-feature", cx);

        assert_eq!(
            *seen.borrow(),
            vec![WorktreePickerEvent::Selected(PathBuf::from(
                "/repos/sirio-feature"
            ))]
        );
    }

    /// A row is picked when the left button is pressed and released over it. A press that slides
    /// off the row and is let go elsewhere picks nothing and leaves the menu open.
    #[gpui::test]
    async fn a_row_pressed_and_released_elsewhere_picks_nothing(cx: &mut TestAppContext) {
        let (_, seen, cx) = mount(
            vec![
                choice("sirio", "main", "/repos/sirio"),
                choice("sirio", "feature", "/repos/sirio-feature"),
            ],
            cx,
        );

        open(cx);
        let row = cx
            .debug_bounds("worktree-picker-row-/repos/sirio-feature")
            .expect("the row is drawn")
            .center();
        let panel = cx
            .debug_bounds("menu-panel-0")
            .expect("the menu panel is drawn");
        let off = gpui::point(panel.right() + gpui::px(40.0), row.y);
        cx.simulate_mouse_move(row, None, Modifiers::none());
        cx.simulate_mouse_down(row, gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(off, gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(off, gpui::MouseButton::Left, Modifiers::none());
        settle(cx);

        assert!(
            seen.borrow().is_empty(),
            "a press let go off its row picked {:?}",
            seen.borrow()
        );
        assert!(
            drawn("worktree-picker-row-/repos/sirio-feature", cx),
            "the menu is still open"
        );
    }

    #[gpui::test]
    fn set_choices_notifies_only_when_the_list_changed(cx: &mut TestAppContext) {
        let first = vec![choice("sirio", "main", "/repos/sirio")];
        let picker = cx.new(|cx| WorktreePicker::new(first.clone(), cx));
        let notified = Rc::new(Cell::new(0));
        let count = notified.clone();
        cx.update(|cx| {
            cx.observe(&picker, move |_, _| count.set(count.get() + 1))
                .detach()
        });

        picker.update(cx, |picker, cx| picker.set_choices(first.clone(), cx));
        cx.run_until_parked();
        assert_eq!(notified.get(), 0, "the same list is not a change");

        picker.update(cx, |picker, cx| picker.set_choices(Vec::new(), cx));
        cx.run_until_parked();
        assert_eq!(notified.get(), 1, "a different list is");
        assert!(picker.read_with(cx, |picker, _| picker.choices().is_empty()));
    }

    /// The keys of the open menu, with its filter field holding the focus: typing narrows the
    /// rows, Enter picks the one that is left, and Escape closes a reopened menu without
    /// picking anything.
    #[gpui::test]
    async fn the_worktree_menu_filters_as_typed_and_picks_on_enter(cx: &mut TestAppContext) {
        let (_, seen, cx) = mount(
            vec![
                choice("sirio", "main", "/repos/sirio"),
                choice("sirio", "feature", "/repos/sirio-feature"),
                choice("sirio", "hotfix", "/repos/sirio-hotfix"),
            ],
            cx,
        );

        open(cx);
        cx.simulate_input("hot");
        settle(cx);
        assert!(drawn("worktree-picker-row-/repos/sirio-hotfix", cx));
        assert!(
            !drawn("worktree-picker-row-/repos/sirio", cx)
                && !drawn("worktree-picker-row-/repos/sirio-feature", cx),
            "typing narrowed the rows to the one that matches"
        );
        press("enter", cx);
        assert_eq!(
            *seen.borrow(),
            vec![WorktreePickerEvent::Selected(PathBuf::from(
                "/repos/sirio-hotfix"
            ))]
        );
        assert!(
            !drawn("worktree-picker-row-/repos/sirio-hotfix", cx),
            "a picked row closes the menu"
        );

        open(cx);
        assert!(
            drawn("worktree-picker-row-/repos/sirio", cx),
            "reopened, the menu lists every row again"
        );
        press("escape", cx);
        assert!(
            !drawn("worktree-picker-row-/repos/sirio", cx),
            "Escape closes the menu"
        );
        assert_eq!(seen.borrow().len(), 1, "and picks nothing");
    }
}
