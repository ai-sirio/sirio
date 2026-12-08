//! The project/worktree/tab sidebar.
//!
//! This first Rust implementation deliberately owns a small fixture model. The
//! real project store will be connected by the integrator; keeping the view
//! model flat here makes filtering and variable-height rendering deterministic.
//!
//! Worktree creation and removal are real: the "+ New Worktree..." row opens
//! a branch-name prompt, creates the worktree with `sirio_git` on the
//! background executor (never the render thread), and inserts the new row
//! without a refresh; a hover "×" on a worktree row removes it. The fixture
//! project "sirio" is backed by the repository given in
//! `SIRIO_SIDEBAR_REPO`; projects without a repository path are not offered
//! a New Worktree row, exactly like non-git projects.

use std::path::{Path, PathBuf};

use ely_gpui_component::menus::{Hang, layer};
use ely_gpui_component::{
    buttons::IconButton as EIconButton,
    data_display::{DotBadge, Tone},
    primitives::{Disclosure, Icon as EIcon, IconName},
    theme::{ControlSize as EControlSize, IconSize as EIconSize},
};
use gpui::{
    App, Bounds, Context, DragMoveEvent, EventEmitter, FocusHandle, Focusable, FontWeight,
    KeyDownEvent, MouseButton, MouseDownEvent, PathPromptOptions, Pixels, Point, PromptLevel,
    Render, Rgba, ScrollHandle, StyleRefinement, Window, div, img, prelude::*, px, rgb,
};
use sirio_git::{
    UpstreamBranch, create_worktree, derive_worktree_path, remove_worktree,
    remove_worktree_and_remote_branch, resolve_parent_directory, upstream_of,
};
use sirio_project::{TabKind, display_absolute_path};
use sirio_registry::LaunchSource;
use sirio_theme::{AgentBrandColor, Theme, Typography};

use crate::caret;
use crate::loading;
use crate::popup::{HANG_GAP, Popup, hang_below, hang_below_end, menu_card, menu_label, menu_row};
use crate::project_forms::{
    CloneForm, CloneFormEvent, CloneJob, CloneJobEvent, CreateForm, CreateFormEvent, CreateJob,
    CreateJobEvent, clone_failure_notice,
};
use crate::project_identity::{AvatarSource, ProjectIcon, ProjectIconValue};
use crate::row_reorder::{ReorderScope, RowDrag, accepts_drop, insertion_index};
use crate::tab_bar::{NewTabAction, chat_agent_row, launches_a_chat};

#[path = "../icons.rs"]
pub mod icons;
pub mod project_settings;

use self::icons::{Icon, IconElement, IconSize};
use crate::status::ActivityStatus;
use crate::text_selection::selectable_text;

mod fade;
mod hover_card;
mod row;
mod section;
mod sessions;
pub mod tree_keys;

pub use sessions::{ClosedSession, SessionList, SessionRow, SessionTarget};
pub use sirio_persistence::SidebarView;
pub use row::RowStatusGlyph;
pub use row::SidebarPill;
use row::{RowInputs, RowView};

/// One agent's brand mark: the silhouette **and** the colour it is drawn in,
/// carried together so the two can never disagree about which agent a row is
/// showing.
///
/// The reference has a single `AgentIcon` view used by the worktree badge,
/// the sidebar tab row and the tab bar alike, so a mark looks the same
/// wherever it appears. This port had drifted into three different tints for
/// the same mark — `theme.text` in the tab bar, `theme.warning` on
/// sidebar tab rows, `theme.text` in the worktree badge — and the
/// last of those is Claude's own brand coral, so every agent's mark was
/// wearing Claude's colour. Pairing the icon with its brand at the type level
/// is what makes one rule enforceable across all three.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentMark {
    /// The silhouette.
    pub icon: Icon,
    /// The brand it is drawn in. Ignored for a chromatic asset that paints
    /// its own colours (`Icon::is_chromatic`, currently only omp's gradient),
    /// exactly as the reference's `OmpShape` ignores any inherited tint.
    pub brand: AgentBrandColor,
}

impl AgentMark {
    /// The mark for an `AgentCatalog` id, or `None` for an id with no brand
    /// silhouette (a plain shell, or an adapter this port has no asset for).
    pub fn for_agent_id(agent_id: &str) -> Option<Self> {
        Some(Self {
            icon: Icon::for_agent_id(agent_id)?,
            brand: AgentBrandColor::for_agent_id(agent_id),
        })
    }
}

/// What the leading status column of a worktree (or collapsed project) row
/// draws — a port of `TillerCore/SidebarGlyph.swift`'s `SidebarGlyphKind`,
/// with the extra `Idle` case the Rust `ActivityStatus` carries folded onto
/// the same `None` the Swift `nil` status maps to.
///
/// The Swift table is the contract, and two of its rows had been inverted
/// here: `Idle` drew the amber needs-input dot, so a worktree with nothing
/// happening was pixel-identical to one waiting on an answer, and `Running`
/// drew nothing at all, so a busy worktree looked empty. Both now follow
/// `SidebarGlyphKind.forStatus`: nothing for no status, the loader for
/// running, a lifecycle dot for the rest.
/// `SidebarRow::id` for a tab row built from real, host-owned tab data is
/// this offset plus the tab's own id. Real tab ids and the fixture/catalog's
/// hand- and index-assigned ids both start low, so without an offset a tab
/// row could collide with — and be toggled by clicking — an unrelated row.
/// The offset is far past anything a session will reach.
pub const TAB_ROW_ID_OFFSET: usize = 1_000_000;

/// Row-id base for parked tab rows, kept clear of both the worktree row ids
/// (`project_index * 1000 + worktree_index + 1`) and the live tab rows above.
/// A parked tab has no `OpenTab::id`, so its row is identified by the
/// worktree it hangs under and its position in that worktree's strip — see
/// [`parked_tab_row_id`].
pub const PARKED_TAB_ROW_ID_OFFSET: usize = 100_000_000;

/// The row id of the `index`-th parked tab under worktree row `worktree_id`.
/// Unique across worktrees, unlike an `OpenTab::id`, which every worktree
/// numbers from zero.
pub fn parked_tab_row_id(worktree_id: usize, index: usize) -> usize {
    PARKED_TAB_ROW_ID_OFFSET + worktree_id * 1000 + index
}

/// What a sidebar tab row stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarTabRef {
    /// A tab in the host's live list: its `OpenTab::id`, the id
    /// [`SidebarEvent::SelectTab`] and [`SidebarEvent::CloseTab`] carry.
    Open(usize),
    /// A tab of a worktree the host has switched away from: it is no longer
    /// mounted, but the host still lists it from the worktree's persisted
    /// strip so the sidebar keeps showing what that worktree holds. The
    /// value is its 0-based position in that strip; a click reports it back
    /// as [`SidebarEvent::SelectParkedTab`].
    Parked(usize),
}

/// One tab, as the host (`main.rs`) knows it. For a live tab this is the
/// same fact the tab bar and Sessions view already render — the sidebar's
/// tab rows are a third view of it, not a second copy. For a parked one it
/// is the persisted strip the host would restore on selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarTab {
    /// Which tab this is: live, or parked with its worktree.
    pub tab: SidebarTabRef,
    /// The tab's title, e.g. "Chat" or "Terminal".
    pub title: String,
    /// Whether this is the workspace's active tab.
    pub selected: bool,
    /// The tab's semantic kind. Icons are derived from this value rather
    /// than guessed from the user-visible title.
    pub kind: TabKind,
    /// The agent's brand mark, when this tab belongs to an agent. A plain
    /// terminal or chat keeps the surface icon instead.
    ///
    /// **This is a live fact, not a spawn-time one.** The host recomputes it
    /// every `sync_activity` from `AgentActivityModel`'s `pane_agents`, so a
    /// pane whose agent is identified *after* it started — by Layer B's OSC
    /// title or Layer D's process walk, which is how every agent Sirio did
    /// not itself spawn gets identified — grows its brand mark here as soon
    /// as it is known. That is exactly what `WorkspaceTabIcon` does in the
    /// reference: it reads `model.agentActivity.paneAgents[paneId]` at
    /// render time and never caches. Taking it from a field fixed at spawn
    /// is what left every tab row under an identified worktree still drawing
    /// the generic terminal glyph.
    pub agent: Option<AgentMark>,
    /// The tab's stable database id (`OpenTab::persistence_id`, or the
    /// persisted strip's `SessionTab::id` for a parked tab). The Sessions
    /// view keys its rows by it.
    pub persistence_id: String,
    /// The tab's own resolved status — host-computed, `None` for a tab of an
    /// unmounted worktree, whose panes are not running.
    pub status: Option<ActivityStatus>,
    /// Unix milliseconds of the tab's last agent event, when known.
    pub last_event_at: Option<i64>,
    /// Whether the session ended a turn out of sight and has not been looked at
    /// since. Host-computed, like `status`: this crate only draws it.
    pub unread: bool,
}

/// Width the sidebar draws itself at until the host says otherwise, and the
/// same number as `AppSettings::sidebar_width`'s default. Every fixture in
/// this file's tests, and the demo sidebar, keep it: only the running shell
/// pushes a different one, through [`Sidebar::set_panel_width`] — the
/// panel's content width, so 298 for the default 300 less the panel's border.
const DEFAULT_SIDEBAR_WIDTH: f32 = 300.0;
const FILTER_LEFT_INSET: f32 = 20.0;
/// The one size of the icons under the title: expand all, collapse
/// all and the `+`.
const HEADER_ICON_SIZE: IconSize = IconSize::Medium;
pub(crate) const ROW_HEIGHT: f32 = 34.0;
/// Horizontal padding of a sidebar row and of a section header (Zed's 6px).
pub(crate) const ROW_PAD_X: f32 = 6.0;
/// A project row's left padding: the folder's centre (13 + 8) is the New Chat
/// icon's centre (8 + 6 + 14 / 2), so the two icons line up in one column.
pub(crate) const PROJECT_PAD_LEFT: f32 = 13.0;
/// The project row's folder icon (Ely's Md icon size).
pub(crate) const FOLDER_ICON: f32 = 16.0;
/// Folder to project name: the name starts at 36, where "New Chat" starts.
pub(crate) const PROJECT_NAME_GAP: f32 = 7.0;
/// A worktree card: one 31 px line, the project row's own height, so the list
/// keeps one rhythm. The 20 px pills fit with 5.5 px to spare.
pub(crate) const WORKTREE_CARD_HEIGHT: f32 = 31.0;
/// How far a worktree card's content sits in from its box, so it lines up
/// with the project name above it (at 36, 15 px clear of the guide line).
const CARD_CONTENT_INDENT: f32 = PROJECT_PAD_LEFT + FOLDER_ICON + PROJECT_NAME_GAP - ROW_PAD_X;
/// The guide line's pixel column, next to the folder's centre (21).
const GUIDE_X: f32 = 20.0;
/// What a card's name keeps before it ellipsises: the pills give way first.
const NAME_MIN_WIDTH: f32 = 40.0;
/// The gap between a card's name and its "(missing)" label.
const MISSING_GAP: f32 = 4.0;
/// The width of a card's trailing seat: the star, 6 px, the cross.
const TRAILING_SLOT_WIDTH: f32 = 38.0;
/// Vertical padding of a Sessions card: 8 + 18 + 8 = 34, and 8 + 18 + 4 + 15 + 8 = 53.
pub(crate) const ROW_PAD_Y: f32 = 8.0;
/// Row title line height: the 13px title's line (the row adds `ROW_PAD_Y` above and below).
pub(crate) const ROW_TITLE_LINE_HEIGHT: f32 = 18.0;
/// Single-line row title size, in the same points every other explicit UI
/// size in this file is written in. It is drawn through
/// [`Typography::scaled`], never as a bare `px`, so Settings -> Appearance ->
/// Interface font size carries the worktree names with the rest of the shell.
pub(crate) const ROW_TITLE_FONT_SIZE: f32 = 13.0;
/// Two-line card context line height (12.5px).
pub(crate) const ROW_SUB_LINE_HEIGHT: f32 = 15.0;
/// Gap between a card's title and context lines.
pub(crate) const ROW_GAP: f32 = 4.0;
/// Vertical seam between row cards in the tree. The hover and selection
/// fills paint across a card's whole box, so cards that touch merge into
/// one highlight block; this keeps them reading as separate cards.
pub(crate) const ROW_V_GAP: f32 = 2.0;

/// Space after the last card of an expanded project, before the next project.
const PROJECT_END_SPACE: f32 = 8.0;

/// Whether `rows[index]` is the last card of an expanded project: a worktree
/// followed by a project row or by nothing.
fn closes_project(rows: &[SidebarRow], index: usize) -> bool {
    rows[index].kind == RowKind::Worktree
        && rows.get(index + 1).is_none_or(|next| next.kind == RowKind::Project)
}
/// Two-line card height: 8 + 18 + 4 + 15 + 8 — Zed's two-line thread row.
/// The Sessions cards use it; a worktree card is one line (`WORKTREE_CARD_HEIGHT`).
pub(crate) const CARD_TWO_LINE_HEIGHT: f32 = 53.0;
/// A visible row in the flattened sidebar tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarRow {
    /// Stable fixture identity used by click handlers.
    pub id: usize,
    /// The row's semantic kind.
    pub kind: RowKind,
    /// Tree depth, where projects are depth zero.
    pub depth: usize,
    /// Display title.
    pub title: String,
    /// Whether this row is selected.
    pub selected: bool,
    /// Whether this project or worktree row's disclosure is open. A project
    /// hides its whole section when closed; a worktree hides its tab rows.
    /// Meaningless for the other kinds.
    pub expanded: bool,
    /// The application-level primary marker for a worktree row.
    pub is_primary: bool,
    /// The worktree's live agent status, driving the small status dot next
    /// to its glyph. Only meaningful for `RowKind::Worktree`; the host
    /// resolves status and pushes it here, this crate never resolves it itself.
    pub agent_status: Option<ActivityStatus>,
    /// Whether this project row is a git repository. Only meaningful for
    /// `RowKind::Project`; the New Worktree row is offered only for git
    /// projects with a repository path.
    pub is_git: bool,
    /// The repository root for a project row, or the checkout path for a
    /// worktree row — the path git operations run against.
    pub path: Option<PathBuf>,
    /// The real `OpenTab::id` this row was built from, for a `RowKind::Tab`
    /// row sourced from [`Sidebar::set_worktree_tabs`] with a
    /// [`SidebarTabRef::Open`]. `None` for every other row, including the
    /// decorative fixture rows: those keep the old local-selection click
    /// behaviour, this doesn't.
    pub tab_id: Option<usize>,
    /// The strip position of a parked tab, for a `RowKind::Tab` row sourced
    /// from a [`SidebarTabRef::Parked`]. Such a row carries its worktree's
    /// checkout path in `path` (the only tab row that does), so its click
    /// can report [`SidebarEvent::SelectParkedTab`] without a lookup.
    /// Exclusive with `tab_id`.
    pub parked_tab: Option<usize>,
    /// The semantic kind for a real tab row. `None` for non-tab rows and
    /// legacy fixture rows that do not represent a host-owned tab.
    pub tab_kind: Option<TabKind>,
    /// The running agent's brand mark for a real tab row, if any. This is
    /// the **tab** row's mark, matching the Swift original, where the agent
    /// brand belongs to the tab and the worktree row keeps its branch
    /// glyph. A worktree row never sets it.
    pub agent_icon: Option<Icon>,
    /// The brand of the agent **this row is about** — one fact with one
    /// drawing job per row kind:
    ///
    /// * `RowKind::Worktree` — F-CORE-ACT-17: the tint of the running
    ///   indicator, and nothing else, mirroring
    ///   `WorktreeStatusGlyph(status:agentId:)`, whose `agentId` argument
    ///   reaches exactly one thing: `RunningDots(color:)`.
    /// * `RowKind::Tab` — the colour of [`Self::agent_icon`]'s brand mark,
    ///   mirroring the `AgentIcon` that `WorkspaceTabIcon` draws.
    pub agent_brand: Option<AgentBrandColor>,
    /// F-SID-11: the worktree's durable comment annotation, carried through
    /// from `SidebarWorktree::comment`. Only meaningful for
    /// `RowKind::Worktree`.
    pub comment: Option<String>,
    /// The worktree's checkout is gone from disk; drawn as "(missing)" after
    /// the name. Only meaningful for `RowKind::Worktree`.
    pub missing: bool,
    /// F-CORE-ACT-18: one brand mark per *distinct agent currently running*
    /// in this worktree, already de-duplicated and in `AgentCatalog` order
    /// by `AgentActivityModel::running_agent_ids`. Only meaningful for
    /// `RowKind::Worktree`; drawn as the row's trailing badge. Empty when
    /// nothing is running — this is strictly the `.running` set, never
    /// done/error/needs-input (those are the leading status dot's job).
    /// The worktree's tabs, live and parked, drawn as pills inside this row.
    /// This replaces the old trailing running-agents badge: a running agent
    /// is a pill with a running status, and drawing it twice was the only
    /// thing the badge added.
    pub pills: Vec<SidebarPill>,
    /// How many of the project's worktrees' tabs are unread, for a project row
    /// whose section is folded: its worktree rows are not drawn, so the count
    /// is the only place the mark can show. Filled by `visible_rows`, never by
    /// the host, and `0` for every other row. Part of the row a view diffs, so
    /// a change repaints the header.
    pub unread_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarProject {
    pub id: String,
    pub name: String,
    /// Whether the project is a git repository — a non-git project has no
    /// worktrees and is not offered the New Worktree row.
    pub is_git: bool,
    /// The project's root on disk, needed to create a worktree from its row.
    pub root_path: PathBuf,
    pub worktrees: Vec<SidebarWorktree>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarWorktree {
    pub branch: String,
    pub path: PathBuf,
    pub is_primary: bool,
    /// F-SID-11: the durable `worktree.comment` annotation (`worktree.set`
    /// over the control socket), already persisted and read by the status
    /// bar — the worktree row itself never rendered it. `None` when no
    /// comment has ever been set for this path.
    pub comment: Option<String>,
    /// The checkout is gone from disk. Drawn as "(missing)" after the name,
    /// so the branch text stays the branch (and an empty one stays empty).
    pub missing: bool,
}

/// Stable target carried by a sidebar context action. Paths and catalog ids
/// are the host's source of truth; row numbers are only drawing identities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarContextTarget {
    Project {
        id: String,
        path: PathBuf,
        is_git: bool,
    },
    Worktree {
        path: PathBuf,
        is_primary: bool,
    },
}

/// The transitions exposed by a project/worktree context menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarContextAction {
    ProjectSettings,
    RefreshProject,
    InitializeGit,
    RevealInFileManager,
    RemoveProject,
    SetPrimary,
    UnsetPrimary,
    /// Remove the checkout and its local branch. Both this item and the
    /// row's hover-x (see `Sidebar::open_worktree_close_menu`) lead to the
    /// same confirmation dialog, `Sidebar::request_remove_worktree`, which
    /// is the only way into `remove_worktree_row`.
    RemoveWorktree,
    /// [`Self::RemoveWorktree`] preceded by deleting the branch on the
    /// remote it tracks; disabled with a reason while the upstream is
    /// unknown or absent.
    RemoveWorktreeAndRemoteBranch,
    NewTab(NewTabAction),
    /// A chat with this agent (its adapter id) in the target worktree: one
    /// of the rows the worktree menu's New Chat expands into.
    NewChatAgent(&'static str),
    /// "Other agents…" under New Chat: Settings, on its Agents screen.
    OpenAgentSettings,
}

/// Typed explanation for an unavailable context-menu command. Only the
/// command palette renders it; the sidebar menus just grey the item out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarDisabledReason {
    AlreadyGitProject,
    /// The branch's upstream is still being looked up.
    ResolvingUpstream,
    /// The branch tracks no remote branch, so there is nothing to delete
    /// remotely.
    NoUpstreamBranch,
}

impl std::fmt::Display for SidebarDisabledReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyGitProject => formatter.write_str("Git is already initialized"),
            Self::ResolvingUpstream => formatter.write_str("Checking the remote…"),
            Self::NoUpstreamBranch => formatter.write_str("No remote branch to delete"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarContextItem {
    pub label: &'static str,
    pub action: SidebarContextAction,
    pub enabled: bool,
    pub disabled_reason: Option<SidebarDisabledReason>,
}

#[derive(Clone)]
struct OpenContextMenu {
    target: SidebarContextTarget,
    position: Point<gpui::Pixels>,
    /// Resolved off the render thread after the menu opens; only read for
    /// a worktree target.
    remote_tracking: RemoteTracking,
    /// Whether New Chat is expanded into its agents.
    chat_picker_open: bool,
    /// The target is git's main checkout: its removals are listed but
    /// disabled, whatever the Primary marker says.
    is_main: bool,
}

/// Whether a worktree's branch tracks a remote branch — resolved off the
/// render thread while a removal menu is open, so the "and remote branch"
/// choice can say why it is unavailable instead of failing on click.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteTracking {
    /// The lookup has not answered yet.
    Resolving,
    /// The branch tracks nothing: there is no remote branch to delete.
    Untracked,
    /// The branch tracks this remote branch.
    Tracks(UpstreamBranch),
}

impl RemoteTracking {
    /// The remote branch to delete, once known.
    pub fn upstream(&self) -> Option<&UpstreamBranch> {
        match self {
            Self::Tracks(upstream) => Some(upstream),
            Self::Resolving | Self::Untracked => None,
        }
    }

    /// Why a remote deletion is unavailable, if it is.
    pub fn disabled_reason(&self) -> Option<SidebarDisabledReason> {
        match self {
            Self::Resolving => Some(SidebarDisabledReason::ResolvingUpstream),
            Self::Untracked => Some(SidebarDisabledReason::NoUpstreamBranch),
            Self::Tracks(_) => None,
        }
    }
}

/// The closure menu the hover-x opens on a worktree row: the same two
/// removals as the context menu's, anchored at the click.
#[derive(Clone)]
struct OpenWorktreeCloseMenu {
    row_id: usize,
    /// The branch, named in the menu heading so the target is explicit at
    /// the moment of choice (#372).
    branch: String,
    position: Point<gpui::Pixels>,
    remote_tracking: RemoteTracking,
}

#[derive(Clone)]
enum ProjectFormSurface {
    Clone(gpui::Entity<CloneForm>),
    Create(gpui::Entity<CreateForm>),
}

/// Which UI path added a project. The workspace reads it to choose how the
/// "Project added" dialog takes focus and whether it carries a notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddOrigin {
    /// A folder that already holds a `.git`, picked in the folder chooser.
    OpenedFolder,
    /// A folder with no `.git`, added as it is.
    AddedWithoutGit,
    /// A folder with no `.git` that Sirio initialized with `git init`.
    InitializedGit,
    /// A repository cloned by the Clone form, also one whose form was
    /// dismissed before git finished (#681). `truncated` is set when the
    /// clone's progress output hit its byte cap; the clone itself completed.
    Cloned { truncated: bool },
    /// A project made by the Create form, also one whose form was dismissed
    /// before its folder was made (#681).
    Created,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarEvent {
    /// Every UI path that adds a project emits this event. The socket's
    /// `project.add` must not, because only this path opens the "Project
    /// added" dialog.
    AddProject { path: PathBuf, origin: AddOrigin },
    /// An add whose form was dismissed failed: a clone, or a Create whose
    /// folder could not be made (#681). The workspace shows the message as the
    /// sidebar notice and, as an add that fails does, as a toast (the sidebar
    /// may be hidden), shown after a failed identity save's toast if one is up.
    AddFailed { message: String },
    /// The not-a-git-repository prompt was answered, whatever the answer
    /// (Cancel included). It lets the host re-render and retry anything it
    /// held back while the prompt was open.
    PromptClosed,
    RemoveProject(String),
    /// Select the open tab with this id (an `OpenTab::id`, not a row id).
    SelectTab(usize),
    /// The user clicked a worktree row. The host owns which worktree is
    /// selected — the sidebar only reports the click, carrying the
    /// worktree's checkout path — and answers with
    /// [`Sidebar::set_selected_worktree`] so the highlight follows the
    /// host's decision, not the other way around.
    SelectWorktree(PathBuf),
    /// The user clicked a parked tab row ([`SidebarTabRef::Parked`]): the
    /// `index`-th tab of the persisted strip of the worktree at `path`,
    /// which is not the selected worktree. The host selects that worktree
    /// (restoring its strip) and then activates the tab at that position;
    /// there is no live tab id to name.
    SelectParkedTab {
        path: PathBuf,
        index: usize,
    },
    /// A worktree was created successfully on disk. The host must refresh
    /// the owning catalog before accepting the new path as selectable.
    WorktreeCreated {
        project_id: String,
        path: PathBuf,
    },
    /// A worktree was removed successfully on disk. The host must refresh
    /// the owning catalog and control state before rebuilding its rows.
    WorktreeRemoved {
        project_id: String,
        path: PathBuf,
    },
    /// The user confirmed "Remove worktree?" and the host has taken over the removal
    /// (`Sidebar::set_host_continues_removal`): it may still ask something, and then calls
    /// `Sidebar::remove_worktree_row(row_id, remote, ..)` (the row found again by `path`, never
    /// by a position that may have moved), which runs git off the UI thread. `path` was read
    /// before the question was asked.
    WorktreeRemovalRequested {
        remote: Option<UpstreamBranch>,
        path: PathBuf,
    },
    /// Close the open tab with this id.
    CloseTab(usize),
    /// The user picked a view on the title menu; the host persists it.
    ViewChanged(SidebarView),
    /// The close button of a live session. Unlike `CloseTab`, the host asks
    /// before closing a tab whose agent is still working.
    CloseSessionTab(usize),
    /// The close button of a session in another worktree's strip.
    CloseParkedTab { path: PathBuf, index: usize },
    /// A click on an archived chat.
    ReopenClosedChat(String),
    /// A confirmed delete of an archived chat.
    DeleteClosedChat(String),
    /// Open the project settings tab for a catalog project. The host owns
    /// the tab; the sidebar only reports the click.
    OpenProjectSettings(String),
    /// A typed project/worktree context-menu transition for the shell.
    ContextAction {
        target: SidebarContextTarget,
        action: SidebarContextAction,
    },
    /// The row order is already updated locally while dragging. The host
    /// receives only the final gesture so it can persist the same order.
    Reorder {
        drag: RowDrag,
        target_id: usize,
        before: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectSettingsUpdate {
    pub id: String,
    pub display_name: Option<String>,
    pub is_git: bool,
    pub icon: ProjectIcon,
    /// F-PRJ-17: the pinned base branch, or `None` to follow the primary
    /// worktree.
    pub default_worktree_base: Option<String>,
    /// F-PRJ-18: the checkout-location override, or `None` for the
    /// project's sibling directory.
    pub worktree_location_override: Option<String>,
}

/// The kinds of rows rendered by [`Sidebar`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// A top-level project.
    Project,
    /// A git worktree or plain folder.
    Worktree,
}

/// Which field of the [`WorktreePrompt`] is receiving keystrokes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorktreePromptField {
    /// The (required) branch-name field.
    Branch,
    /// The optional base-branch override (F-PRJ-17); empty falls back to
    /// the project's pinned default and only then to HEAD (F-CORE-DOM-02).
    Base,
    /// The optional checkout-location override (F-PRJ-18); empty falls back
    /// to the project's pinned default and only then to the sibling
    /// directory `resolve_parent_directory` uses on its own (F-CORE-DOM-02).
    Location,
}

/// The open branch-name prompt for creating a worktree.
#[derive(Clone)]
struct WorktreePrompt {
    /// The project row the new worktree belongs to.
    project_row_id: usize,
    /// The project's display name, used in the derived checkout folder.
    project_name: String,
    /// The repository root to create the worktree in.
    repo_root: PathBuf,
    /// The branch name being typed.
    draft: String,
    /// The optional base-branch override being typed (F-PRJ-17).
    base_draft: String,
    /// The optional checkout-location override being typed (F-PRJ-18).
    location_draft: String,
    /// F-CORE-DOM-02: the project's pinned "Default Worktree Base", snapshot
    /// from `project_worktree_defaults` when the prompt opened. Falls back
    /// to this — not straight to HEAD — when `base_draft` is left blank,
    /// mirroring the Swift app's `WorktreeDefaults.resolveBase` (an explicit
    /// per-project override wins; there is no per-dialog field in Swift at
    /// all, so `base_draft` is this Rust port's own additive one-off
    /// override on top of it).
    default_base: Option<String>,
    /// F-CORE-DOM-02: the project's pinned "Worktree Location", snapshot the
    /// same way. Falls back to this — not straight to the sibling directory
    /// — when `location_draft` is left blank, mirroring
    /// `WorktreeDefaults.resolveParentDirectory`.
    default_location_override: Option<String>,
    /// Which of the three fields above Tab/keystrokes currently target.
    focused_field: WorktreePromptField,
    /// A creation error to show under the field, if the last attempt failed.
    error: Option<String>,
    /// Focus for the prompt's text field.
    focus: FocusHandle,
}

impl WorktreePrompt {
    /// The draft string that keystrokes currently target.
    fn focused_draft_mut(&mut self) -> &mut String {
        match self.focused_field {
            WorktreePromptField::Branch => &mut self.draft,
            WorktreePromptField::Base => &mut self.base_draft,
            WorktreePromptField::Location => &mut self.location_draft,
        }
    }
}

/// The bounds the debug layout read reports for the sidebar, from the latest
/// paint: the shell's own parts, the first project row (with its `+` and
/// three dots), the first worktree card (with its star) and the first
/// removable one (with its cross). `first_*` name the rows that may write, so
/// a row that scrolled into the sticky header or moved down the list cannot
/// leave its rect behind.
#[derive(Default)]
struct ProbeRects {
    first_section: std::cell::Cell<Option<usize>>,
    first_card: std::cell::Cell<Option<usize>>,
    /// The first worktree card a person can remove (not the Primary, not git's
    /// main checkout): the card whose cross `card_remove` records.
    first_removable: std::cell::Cell<Option<usize>>,
    section: ProbeCell,
    /// The first project row's folder icon.
    section_folder: ProbeCell,
    /// The first card's guide-line segment.
    guide: ProbeCell,
    /// The first project row's `+` and three dots.
    section_add: ProbeCell,
    section_menu: ProbeCell,
    card: ProbeCell,
    card_star: ProbeCell,
    card_remove: ProbeCell,
    /// The chrome the sidebar draws itself: cleared at the top of every
    /// render and refilled by the paint, so a part that is not drawn reads
    /// `None`.
    title: ProbeCell,
    bell: ProbeCell,
    search: ProbeCell,
    new_chat: ProbeCell,
    section_header: ProbeCell,
    /// The section header's expand all and collapse all buttons.
    header_expand_all: ProbeCell,
    header_collapse_all: ProbeCell,
    filter: ProbeCell,
    bell_menu: ProbeCell,
    hover_card: ProbeCell,
    /// The project list's top, as of the latest render.
    list: ListProbe,
}

/// The project list's top, as of the latest render: the project the sticky header names, and
/// how far the list has scrolled.
#[derive(Default)]
struct ListProbe {
    sticky: std::cell::RefCell<Option<String>>,
    scrolled: std::cell::Cell<f32>,
}

impl ListProbe {
    fn record(&self, sticky: Option<&str>, scrolled: f32) {
        if self.sticky.borrow().as_deref() != sticky {
            *self.sticky.borrow_mut() = sticky.map(str::to_owned);
        }
        self.scrolled.set(scrolled);
    }
}

/// What the project list showed at its top in its latest render, for the debug layout read.
#[derive(Clone, Debug, PartialEq)]
pub struct SidebarListProbe {
    /// The name the sticky header draws, `None` while there is no sticky header.
    pub sticky: Option<String>,
    /// How far the list is scrolled, in px, positive down.
    pub scrolled: f32,
}

/// Where one part of the sidebar was last painted.
type ProbeCell = std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>;

/// A child that records its parent's painted bounds into `cell`. It spans the
/// parent, so the parent's box is what is recorded.
fn probe_canvas(cell: &ProbeCell) -> impl IntoElement {
    let cell = cell.clone();
    gpui::canvas(move |bounds, _, _| cell.set(Some(bounds)), |_, _, _, _| {})
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

/// The painted bounds of the sidebar's parts, for the debug layout read. Each
/// is `None` while that part is not drawn.
#[derive(Clone, Copy, Debug, Default)]
pub struct SidebarProbe {
    /// The first project row (31 px), not the section header.
    pub section: Option<Bounds<Pixels>>,
    /// The first project row's folder icon.
    pub section_folder: Option<Bounds<Pixels>>,
    /// The first worktree card's guide segment: 1 px wide, from 2 px above
    /// the card to its bottom.
    pub guide: Option<Bounds<Pixels>>,
    /// The first project row's `+` and three dots (hover-only, so drawn or
    /// not they are always located).
    pub section_add: Option<Bounds<Pixels>>,
    pub section_menu: Option<Bounds<Pixels>>,
    pub card: Option<Bounds<Pixels>>,
    pub card_star: Option<Bounds<Pixels>>,
    /// The cross of the first card that can be removed.
    pub card_remove: Option<Bounds<Pixels>>,
    /// The section header's expand all and collapse all buttons.
    pub header_expand_all: Option<Bounds<Pixels>>,
    pub header_collapse_all: Option<Bounds<Pixels>>,
    pub title: Option<Bounds<Pixels>>,
    pub bell: Option<Bounds<Pixels>>,
    pub search: Option<Bounds<Pixels>>,
    pub new_chat: Option<Bounds<Pixels>>,
    pub section_header: Option<Bounds<Pixels>>,
    pub filter: Option<Bounds<Pixels>>,
    pub bell_menu: Option<Bounds<Pixels>>,
    pub hover_card: Option<Bounds<Pixels>>,
}

/// What the debug attention read reports about the sidebar's shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarShellState {
    pub list_focused: bool,
    pub filter_shown: bool,
    /// The worktree path the open hover card is about.
    pub hover_card_worktree: Option<PathBuf>,
    /// The bell's dot: "error", "needs-input" or "unread".
    pub bell: Option<&'static str>,
    /// The card facts (worktree, name, fallback, missing, pill count) for the debug read, one per
    /// worktree row `visible_rows` yields. It reads the rows, not the paint, so a card hidden by
    /// the Sessions view or a folded list is still listed.
    pub cards: Vec<CardFacts>,
}

/// What one worktree card says, for the debug attention read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardFacts {
    pub worktree: PathBuf,
    /// The name the card draws (the folder's name when the branch is empty).
    pub name: String,
    /// The name is the folder's: the worktree has no branch name.
    pub fallback: bool,
    pub missing: bool,
    pub pills: usize,
}

impl ProbeRects {
    fn clear_chrome(&self) {
        for cell in [
            &self.title,
            &self.bell,
            &self.search,
            &self.new_chat,
            &self.section_header,
            &self.header_expand_all,
            &self.header_collapse_all,
            &self.filter,
            &self.bell_menu,
            &self.hover_card,
        ] {
            cell.set(None);
        }
    }

    fn follow(&self, section: Option<usize>, card: Option<usize>, removable: Option<usize>) {
        if self.first_section.replace(section) != section {
            self.section.set(None);
            self.section_folder.set(None);
            self.section_add.set(None);
            self.section_menu.set(None);
        }
        if self.first_card.replace(card) != card {
            self.card.set(None);
            self.guide.set(None);
            self.card_star.set(None);
        }
        if self.first_removable.replace(removable) != removable {
            self.card_remove.set(None);
        }
    }
}

/// A fixture-backed project sidebar.
pub struct Sidebar {
    rows: Vec<SidebarRow>,
    project_ids: std::collections::HashMap<usize, String>,
    project_names: std::collections::HashMap<String, String>,
    project_identities: std::collections::HashMap<String, ProjectIcon>,
    /// F-PRJ-17/F-PRJ-18: persisted per-project worktree defaults
    /// (`default_worktree_base`, `worktree_location_override`), pushed in by
    /// the host the same way `project_identities` is — reset on every
    /// `set_projects` and refilled by `set_project_worktree_defaults`.
    project_worktree_defaults: std::collections::HashMap<String, (Option<String>, Option<String>)>,
    filter: String,
    filter_focus: FocusHandle,
    /// Whether the Search button has shown the filter field.
    filter_shown: bool,
    filter_focus_subscription: Option<gpui::Subscription>,
    tree_cursor: usize,
    pill_cursor: Option<usize>,
    tree_focus: FocusHandle,
    tree_focus_subscription: Option<gpui::Subscription>,
    /// Shared blink state for every sidebar text field's insertion caret
    /// (filter, project-settings card, worktree prompt). One is enough:
    /// window focus is unique. Visibility is recomputed each render.
    field_blink: caret::Blink,
    /// The open worktree-creation prompt, if any.
    prompt: Option<WorktreePrompt>,
    /// A transient error message (failed creation/removal) shown at the
    /// bottom of the sidebar.
    notice: Option<String>,
    context_menu: Popup<OpenContextMenu>,
    context_menu_focus: FocusHandle,
    /// The hover-x's closure menu; shares `context_menu_focus` for Escape.
    worktree_close_menu: Popup<OpenWorktreeCloseMenu>,
    add_project_menu: Popup<()>,
    /// The title's Projects / Sessions menu.
    view_menu: Popup<()>,
    /// The header bell's list of sessions that want the user.
    bell_menu: Popup<()>,
    /// The New Chat row's list of agents for the current worktree.
    new_chat_menu: Popup<SidebarContextTarget>,
    /// The worktree New Chat aims at, by path: the last one the host or a
    /// click selected. Selecting a project row leaves it alone.
    current_worktree: Option<PathBuf>,
    /// When the bell opened (Unix ms): its entries' ages are read at this
    /// instant, so the list does not tick while it is open.
    bell_opened_at_ms: i64,
    /// The bell's drawn bottom edge, window y, from its last paint: the card
    /// hangs under it and is bounded by what is left below.
    bell_bottom: std::rc::Rc<std::cell::Cell<Pixels>>,
    /// The resolved launch source per adapter id, pushed by the host beside
    /// the tab bar's copy, so the worktree menu's New Chat offers exactly
    /// the agents the + menu does.
    chat_launch_sources: std::collections::BTreeMap<String, LaunchSource>,
    project_form: Option<ProjectFormSurface>,
    /// Clones whose form was dismissed while git still ran. Each job is what
    /// learns how its clone ended, and dropping the form would drop it (#681),
    /// so the sidebar holds the job until it finishes. A list: a second clone
    /// can start while a dismissed one still runs.
    clones_in_flight: Vec<gpui::Entity<CloneJob>>,
    /// Creates whose form was dismissed while the folder was still being made.
    /// Same reason as `clones_in_flight`: dropping the form would drop the
    /// job, and with it the project that was never added (#681).
    creates_in_flight: Vec<gpui::Entity<CreateJob>>,
    /// Whether the not-a-git-repository prompt is up. `window.has_active_prompt()`
    /// sees only prompts gpui draws inside the window, and on macOS and
    /// Windows this one is native, so the sidebar tracks it itself.
    prompt_open: bool,
    /// The host asks first (and so continues a confirmed removal itself): a confirmed
    /// "Remove worktree?" emits `WorktreeRemovalRequested` instead of running git.
    host_continues_removal: bool,
    /// Debug builds' stand-in for the not-a-git-repository prompt's reply,
    /// set by `control_add_path` and consumed by the next
    /// `confirm_add_project`: `0` Initialize Git, `1` Add without Git, `2`
    /// Cancel. `None` leaves the real prompt in place.
    debug_prompt_answer: Option<u8>,
    pending_reorder: Option<(RowDrag, usize, bool)>,
    /// The panel's content width (its outer width less the host's panel
    /// border), pushed in by the host each render — the
    /// same arrangement `RightPanel::set_panel_width` uses, and for the same
    /// reason: a view cannot measure its own container, and reading the last
    /// drawn frame would lag a frame behind every drag.
    panel_width: f32,
    /// One view per visible row, keyed by row id, so each row is a cached
    /// subtree of its own: the spinner lease of a running worktree notifies
    /// only that row's view, and the sidebar's own layout becomes a list of
    /// fixed-height leaves gpui replays. Pruned to the visible rows on every
    /// render.
    row_views: std::collections::HashMap<usize, gpui::Entity<RowView>>,
    /// Whether rows are mounted through `Entity::cached`. On in the app; the
    /// host turns it off for drawn tests, whose `debug_bounds` probes are not
    /// carried through a replayed subtree. Only pays off when the host mounts
    /// the sidebar itself *uncached*: gpui re-renders a cached view's whole
    /// subtree with `window.refreshing` set, so a cached sidebar — dirty on
    /// every spinner frame as the spinner's ancestor — would drag every row
    /// along with it.
    cache_rows: bool,
    /// What the debug layout read measures; see [`ProbeRects`].
    probe: std::rc::Rc<ProbeRects>,
    /// The worktree card's hover card; see `hover_card.rs`.
    hover_card: hover_card::HoverCardState,
    /// Where the sidebar was drawn last, for placing the hover card beside it.
    sidebar_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    list_scroll: ScrollHandle,
    /// The section header's chevron: the list under it is hidden. In memory only.
    list_folded: bool,
    view: SidebarView,
    closed_sessions: Vec<sessions::ClosedSession>,
    session_views: std::collections::HashMap<String, gpui::Entity<sessions::SessionRowView>>,
    now_ms: i64,
    sessions_scroll: ScrollHandle,
    closed_expanded: bool,
    armed_delete: Option<String>,
    session_cursor: usize,
    clock: Option<gpui::Task<()>>,
}

/// Space kept between the bell's card and the window's bottom edge.
const BELL_MENU_MARGIN: Pixels = px(8.0);

/// What choosing a session emits, whichever list it was chosen from.
pub(super) fn session_event(target: SessionTarget) -> SidebarEvent {
    match target {
        SessionTarget::Open(id) => SidebarEvent::SelectTab(id),
        SessionTarget::Parked { path, index } => SidebarEvent::SelectParkedTab { path, index },
        SessionTarget::Closed(id) => SidebarEvent::ReopenClosedChat(id),
    }
}

impl Sidebar {
    /// Text for the worktree-location field, which is *not* a label: what it
    /// holds is persisted as the project's worktree base and handed to
    /// `resolve_parent_directory`, which takes it verbatim. So it strips
    /// Windows' verbatim prefix like every other user-facing path, but keeps
    /// the home directory spelled out — `Path::join` would treat a collapsed
    /// "~" as a directory of that name.
    fn worktree_location_text(path: &Path) -> String {
        display_absolute_path(path)
    }

    /// The host pushes the panel's content width (its resolved outer width
    /// less the panel's border) every render; the same every-render push as
    /// `RightPanel::set_panel_width`, which takes the outer width. A no-op when
    /// unchanged, so a drag does not notify more than it must.
    pub fn set_panel_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.panel_width == width {
            return;
        }
        self.panel_width = width;
        cx.notify();
    }

    pub fn view(&self) -> SidebarView {
        self.view
    }

    /// The sidebar's parts as last painted, for the debug layout read. The
    /// row-bound ones (the first project row and its buttons, the first card,
    /// its star, the first removable card's cross) are `None` outside the
    /// Projects view, and a row that stopped being the first one is forgotten
    /// when the sidebar next renders.
    pub fn probe_bounds(&self) -> SidebarProbe {
        let probe = &self.probe;
        SidebarProbe {
            section: probe.section.get(),
            section_folder: probe.section_folder.get(),
            guide: probe.guide.get(),
            section_add: probe.section_add.get(),
            section_menu: probe.section_menu.get(),
            card: probe.card.get(),
            card_star: probe.card_star.get(),
            card_remove: probe.card_remove.get(),
            header_expand_all: probe.header_expand_all.get(),
            header_collapse_all: probe.header_collapse_all.get(),
            title: probe.title.get(),
            bell: probe.bell.get(),
            search: probe.search.get(),
            new_chat: probe.new_chat.get(),
            section_header: probe.section_header.get(),
            filter: probe.filter.get(),
            bell_menu: probe.bell_menu.get(),
            hover_card: probe.hover_card.get(),
        }
    }

    /// The project list's top as last rendered, for the debug layout read.
    pub fn list_probe(&self) -> SidebarListProbe {
        SidebarListProbe {
            sticky: self.probe.list.sticky.borrow().clone(),
            scrolled: self.probe.list.scrolled.get(),
        }
    }

    /// The shell's state for the debug attention read.
    pub fn shell_state(&self, window: &Window) -> SidebarShellState {
        let open = sessions::session_list(&self.rows, &[], "").open;
        let hover_card_worktree = self
            .hover_card
            .row_id
            .filter(|_| self.hover_card.shown)
            .and_then(|id| self.rows.iter().find(|row| row.id == id))
            .and_then(|row| row.path.clone());
        let cards = self
            .visible_rows()
            .iter()
            .filter(|row| row.kind == RowKind::Worktree)
            .filter_map(|row| {
                let (name, fallback) = Self::card_name(row);
                Some(CardFacts {
                    worktree: row.path.clone()?,
                    name,
                    fallback,
                    missing: row.missing,
                    pills: row.pills.len(),
                })
            })
            .collect();
        SidebarShellState {
            list_focused: self.tree_focus.is_focused(window),
            filter_shown: self.filter_shown,
            hover_card_worktree,
            bell: sessions::bell_signal(&open).map(|reason| match reason {
                sessions::BellReason::Error => "error",
                sessions::BellReason::NeedsInput => "needs-input",
                sessions::BellReason::Unread => "unread",
            }),
            cards,
        }
    }

    /// Restores a view without reporting it (the host already knows).
    pub fn set_view(&mut self, view: SidebarView, cx: &mut Context<Self>) {
        if self.view != view {
            self.view = view;
            self.armed_delete = None;
            if view == SidebarView::Sessions {
                self.set_clock(sessions::unix_now_ms(), cx);
            }
            cx.notify();
        }
        self.sync_clock(cx);
    }

    /// A pick on the title menu: switches, clears the filter (a worktree
    /// filter means nothing to the session list and vice versa) and reports.
    fn choose_view(&mut self, view: SidebarView, window: &mut Window, cx: &mut Context<Self>) {
        if self.view == view {
            self.close_view_menu(cx);
            self.focus_list(window, cx);
            return;
        }
        self.view = view;
        self.armed_delete = None;
        self.filter.clear();
        self.filter_shown = false;
        // The title menu took focus; the list is the sensible home.
        self.focus_list(window, cx);
        self.view_menu.close();
        if view == SidebarView::Sessions {
            self.set_clock(sessions::unix_now_ms(), cx);
        }
        cx.emit(SidebarEvent::ViewChanged(view));
        cx.notify();
        self.sync_clock(cx);
    }

    pub fn set_closed_sessions(&mut self, sessions: Vec<ClosedSession>, cx: &mut Context<Self>) {
        if self.closed_sessions != sessions {
            self.closed_sessions = sessions;
            cx.notify();
        }
    }

    /// The wall-clock time the session list's labels are computed against.
    pub fn set_clock(&mut self, now_ms: i64, cx: &mut Context<Self>) {
        if self.now_ms != now_ms {
            self.now_ms = now_ms;
            cx.notify();
        }
    }

    #[doc(hidden)]
    pub fn clock_running(&self) -> bool {
        self.clock.is_some()
    }

    /// Starts or stops the minute clock to match the view.
    fn sync_clock(&mut self, cx: &mut Context<Self>) {
        match (self.view, self.clock.is_some()) {
            (SidebarView::Sessions, false) => {
                self.clock = Some(cx.spawn(async move |this, cx| loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(60))
                        .await;
                    if this
                        .update(cx, |sidebar, cx| sidebar.set_clock(sessions::unix_now_ms(), cx))
                        .is_err()
                    {
                        break;
                    }
                }));
            }
            (SidebarView::Projects, true) => self.clock = None,
            _ => {}
        }
    }

    /// Render counts of the cached session rows, by key. Test-observable only.
    #[doc(hidden)]
    pub fn session_render_counts(&self, cx: &App) -> Vec<(String, u64)> {
        let mut counts: Vec<(String, u64)> = self
            .session_views
            .iter()
            .map(|(key, view)| (key.clone(), view.read(cx).render_count))
            .collect();
        counts.sort();
        counts
    }

    /// The archived chats the host last pushed, by tab id. Test-observable only.
    #[doc(hidden)]
    pub fn closed_session_ids(&self) -> Vec<String> {
        self.closed_sessions
            .iter()
            .map(|session| session.tab_id.clone())
            .collect()
    }

    fn arm_delete(&mut self, tab_id: String, cx: &mut Context<Self>) {
        self.armed_delete = Some(tab_id);
        cx.notify();
    }

    fn confirm_delete(&mut self, tab_id: String, cx: &mut Context<Self>) {
        self.armed_delete = None;
        cx.emit(SidebarEvent::DeleteClosedChat(tab_id));
        cx.notify();
    }

    /// A click on a session row gives the list keyboard focus and drops any
    /// pending delete confirmation.
    fn focus_session(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.session_cursor = index;
        self.armed_delete = None;
        self.tree_focus.focus(window, cx);
        cx.notify();
    }

    /// The rows the keyboard walks: open sessions, then expanded closed ones.
    fn session_walk(&self) -> Vec<SessionRow> {
        let list = sessions::session_list(&self.rows, &self.closed_sessions, &self.filter);
        let mut rows = list.open;
        if self.closed_expanded {
            rows.extend(list.closed);
        }
        rows
    }

    /// Whether the list is folded away with no query reaching into it. Its
    /// keys then act on nothing the user can see, so they do nothing.
    fn list_hidden(&self) -> bool {
        self.list_folded && self.filter.is_empty()
    }

    fn session_step(&mut self, down: bool, cx: &mut Context<Self>) {
        if self.list_hidden() {
            return;
        }
        let count = self.session_walk().len();
        if count == 0 {
            return;
        }
        self.session_cursor = if down {
            (self.session_cursor + 1).min(count - 1)
        } else {
            self.session_cursor.saturating_sub(1)
        };
        cx.notify();
    }

    fn activate_session_cursor(&mut self, cx: &mut Context<Self>) {
        if self.list_hidden() {
            return;
        }
        let Some(row) = self.session_walk().into_iter().nth(self.session_cursor) else {
            return;
        };
        if self.armed_delete.take().is_some() {
            cx.notify();
        }
        cx.emit(session_event(row.target));
    }

    /// Creates the expanded fixture shown by the reference sidebar capture.
    pub fn new_for_demo(cx: &mut Context<Self>) -> Self {
        // The fixture's "sirio" project is backed by the repository the app
        // runs from when provided; without one, no New Worktree row is
        // offered (a project with no repository path behaves like a non-git
        // project).
        let sirio_repo = std::env::var_os("SIRIO_SIDEBAR_REPO").map(PathBuf::from);
        Self::new_with_repo(cx, sirio_repo)
    }

    /// The fixture with an explicit repository path for the "sirio"
    /// project — the test entry point (tests pass their scratch repo
    /// directly instead of racing a process-global env var).
    fn new_with_repo(cx: &mut Context<Self>, sirio_repo: Option<PathBuf>) -> Self {
        fn row(
            id: usize,
            kind: RowKind,
            depth: usize,
            title: &str,
            selected: bool,
            expanded: bool,
            path: Option<PathBuf>,
        ) -> SidebarRow {
            SidebarRow {
                id,
                kind,
                depth,
                title: title.to_string(),
                selected,
                expanded,
                is_primary: false,
                agent_status: None,
                is_git: true,
                path,
                tab_id: None,
                parked_tab: None,
                tab_kind: None,
                agent_icon: None,
                agent_brand: None,
                missing: false,
                comment: None,
                pills: Vec::new(),
                unread_count: 0,
            }
        }

        let worktree_path = sirio_repo.clone();
        let mut rows = vec![
            row(0, RowKind::Project, 0, "sirio", true, true, sirio_repo),
            row(1, RowKind::Worktree, 1, "main", true, true, worktree_path),
            row(3, RowKind::Worktree, 1, "feat/x", false, true, None),
            row(
                4,
                RowKind::Project,
                0,
                "cricchetto-firma-e-digitalizzazione-bff-app",
                false,
                false,
                None,
            ),
            row(5, RowKind::Worktree, 1, "main", false, true, None),
            row(6, RowKind::Worktree, 1, "main", false, true, None),
            row(
                7,
                RowKind::Project,
                0,
                "Project-Tracker",
                false,
                false,
                None,
            ),
            row(8, RowKind::Project, 0, "source", false, false, None),
        ];
        rows[3].pills = vec![SidebarPill {
            tab_id: Some(1),
            parked_tab: None,
            title: "Chat".to_string(),
            icon: Icon::MessageSquare,
            brand: None,
            status: None,
            selected: true,
            kind: TabKind::AgentChat,
            persistence_id: "test-tab-1".into(),
            last_event_at: None,
            unread: false,
        }];
        rows[6].pills = vec![SidebarPill {
            tab_id: Some(2),
            parked_tab: None,
            title: "Terminal".to_string(),
            icon: Icon::SquareTerminal,
            brand: None,
            status: None,
            selected: false,
            kind: TabKind::Terminal,
            persistence_id: "test-tab-2".into(),
            last_event_at: None,
            unread: false,
        }];

        Self {
            rows,
            project_ids: std::collections::HashMap::new(),
            project_names: std::collections::HashMap::new(),
            project_identities: std::collections::HashMap::new(),
            project_worktree_defaults: std::collections::HashMap::new(),
            filter: String::new(),
            filter_focus: cx.focus_handle().tab_stop(true),
            filter_shown: false,
            filter_focus_subscription: None,
            tree_cursor: 0,
            pill_cursor: None,
            tree_focus: cx.focus_handle().tab_stop(true),
            tree_focus_subscription: None,
            field_blink: caret::Blink::new(),
            prompt: None,
            notice: None,
            context_menu: Popup::default(),
            context_menu_focus: cx.focus_handle().tab_stop(true),
            worktree_close_menu: Popup::default(),
            add_project_menu: Popup::default(),
            view_menu: Popup::default(),
            bell_menu: Popup::default(),
            new_chat_menu: Popup::default(),
            current_worktree: None,
            bell_opened_at_ms: 0,
            bell_bottom: Default::default(),
            chat_launch_sources: std::collections::BTreeMap::new(),
            project_form: None,
            clones_in_flight: Vec::new(),
            creates_in_flight: Vec::new(),
            prompt_open: false,
            host_continues_removal: false,
            debug_prompt_answer: None,
            pending_reorder: None,
            panel_width: DEFAULT_SIDEBAR_WIDTH,
            row_views: std::collections::HashMap::new(),
            cache_rows: !cfg!(test),
            probe: Default::default(),
            hover_card: Default::default(),
            sidebar_bounds: Default::default(),
            list_scroll: ScrollHandle::new(),
            list_folded: false,
            view: SidebarView::Projects,
            closed_sessions: Vec::new(),
            session_views: std::collections::HashMap::new(),
            now_ms: sessions::unix_now_ms(),
            sessions_scroll: ScrollHandle::new(),
            closed_expanded: true,
            armed_delete: None,
            session_cursor: 0,
            clock: None,
        }
    }

    pub fn from_projects(projects: Vec<SidebarProject>, cx: &mut Context<Self>) -> Self {
        let mut rows = Vec::new();
        let mut project_ids = std::collections::HashMap::new();
        let mut project_names = std::collections::HashMap::new();
        let mut project_identities = std::collections::HashMap::new();
        for (project_index, project) in projects.into_iter().enumerate() {
            let project_row_id = project_index * 1000;
            project_ids.insert(project_row_id, project.id.clone());
            project_names.insert(project.id.clone(), project.name.clone());
            project_identities.insert(project.id, ProjectIcon::default());
            let project_is_git = project.is_git;
            let project_path = project.root_path.clone();
            rows.push(SidebarRow {
                id: project_row_id,
                kind: RowKind::Project,
                depth: 0,
                title: project.name,
                // Only the first worktree of the first project starts
                // selected: the selected row is one fact, and a project row
                // is a container, not a selection.
                selected: false,
                expanded: true,
                is_primary: false,
                agent_status: None,
                is_git: project_is_git,
                path: Some(project_path),
                tab_id: None,
                parked_tab: None,
                tab_kind: None,
                agent_icon: None,
                agent_brand: None,
                missing: false,
                comment: None,
                pills: Vec::new(),
                unread_count: 0,
            });
            for (worktree_index, worktree) in project.worktrees.into_iter().enumerate() {
                rows.push(SidebarRow {
                    id: project_row_id + worktree_index + 1,
                    kind: RowKind::Worktree,
                    depth: 1,
                    title: worktree.branch,
                    selected: project_index == 0 && worktree_index == 0,
                    expanded: true,
                    is_primary: worktree.is_primary,
                    agent_status: None,
                    // Worktree rows inherit the project's repo-ness; the
                    // worktree actions hang off the project row.
                    is_git: project_is_git,
                    path: Some(worktree.path),
                    tab_id: None,
                    parked_tab: None,
                    tab_kind: None,
                    agent_icon: None,
                    agent_brand: None,
                    comment: worktree.comment,
                    missing: worktree.missing,
                    pills: Vec::new(),
                    unread_count: 0,
                });
            }
        }
        Self {
            rows,
            project_ids,
            project_names,
            project_identities,
            project_worktree_defaults: std::collections::HashMap::new(),
            filter: String::new(),
            filter_focus: cx.focus_handle().tab_stop(true),
            filter_shown: false,
            filter_focus_subscription: None,
            tree_cursor: 0,
            pill_cursor: None,
            tree_focus: cx.focus_handle().tab_stop(true),
            tree_focus_subscription: None,
            field_blink: caret::Blink::new(),
            prompt: None,
            notice: None,
            context_menu: Popup::default(),
            context_menu_focus: cx.focus_handle().tab_stop(true),
            worktree_close_menu: Popup::default(),
            add_project_menu: Popup::default(),
            view_menu: Popup::default(),
            bell_menu: Popup::default(),
            new_chat_menu: Popup::default(),
            current_worktree: None,
            bell_opened_at_ms: 0,
            bell_bottom: Default::default(),
            chat_launch_sources: std::collections::BTreeMap::new(),
            project_form: None,
            clones_in_flight: Vec::new(),
            creates_in_flight: Vec::new(),
            prompt_open: false,
            host_continues_removal: false,
            debug_prompt_answer: None,
            pending_reorder: None,
            panel_width: DEFAULT_SIDEBAR_WIDTH,
            row_views: std::collections::HashMap::new(),
            cache_rows: !cfg!(test),
            probe: Default::default(),
            hover_card: Default::default(),
            sidebar_bounds: Default::default(),
            list_scroll: ScrollHandle::new(),
            list_folded: false,
            view: SidebarView::Projects,
            closed_sessions: Vec::new(),
            session_views: std::collections::HashMap::new(),
            now_ms: sessions::unix_now_ms(),
            sessions_scroll: ScrollHandle::new(),
            closed_expanded: true,
            armed_delete: None,
            session_cursor: 0,
            clock: None,
        }
    }

    /// Which section header belongs at the top of the viewport: the last one
    /// whose own offset has already scrolled past. Heights are known, so this
    /// stays arithmetic over the flattened list rather than requiring a
    /// measurement pass. A worktree card counts at the height it is drawn at
    /// (`row_drawn_height`, which grows with the interface font), a project row
    /// at `SECTION_HEIGHT`.
    fn sticky_section(&self, rows: &[SidebarRow], typography: &Typography) -> Option<SidebarRow> {
        let scrolled = -self.list_scroll.offset().y.as_f32();
        if scrolled <= 0.0 {
            return None;
        }

        let mut offset = 0.0;
        let mut current = None;
        for (index, row) in rows.iter().enumerate() {
            if offset > scrolled {
                break;
            }
            if row.kind == RowKind::Project {
                current = Some(row.clone());
            }
            let height = match row.kind {
                RowKind::Project => section::SECTION_HEIGHT,
                RowKind::Worktree => Self::row_drawn_height(row, typography),
            };
            offset += height + ROW_V_GAP;
            if closes_project(rows, index) {
                offset += PROJECT_END_SPACE;
            }
        }
        current
    }

    pub fn set_projects(&mut self, projects: Vec<SidebarProject>, cx: &mut Context<Self>) {
        let filter = std::mem::take(&mut self.filter);
        // The host hands the catalog over again after every worktree switch,
        // on window focus and when a project is added or reordered, and
        // `from_projects` builds every project open. Which ones the person
        // had folded is carried across by catalog id: row ids are positions,
        // so they would follow the slot rather than the project through a
        // reorder. A project not seen before keeps the open default.
        let folded: std::collections::HashSet<&String> = self
            .rows
            .iter()
            .filter(|row| row.kind == RowKind::Project && !row.expanded)
            .filter_map(|row| self.project_ids.get(&row.id))
            .collect();
        let mut replacement = Self::from_projects(projects, cx);
        for row in &mut replacement.rows {
            if row.kind == RowKind::Project
                && replacement
                    .project_ids
                    .get(&row.id)
                    .is_some_and(|id| folded.contains(id))
            {
                row.expanded = false;
            }
        }
        self.rows = replacement.rows;
        self.project_ids = replacement.project_ids;
        self.project_names = replacement.project_names;
        self.project_identities = replacement.project_identities;
        self.project_worktree_defaults = replacement.project_worktree_defaults;
        self.filter = filter;
        self.pending_reorder = None;
        cx.notify();
    }

    fn reorder_group_for_row(&self, row_id: usize, kind: RowKind) -> Option<usize> {
        let row_index = self.rows.iter().position(|row| row.id == row_id)?;
        match kind {
            RowKind::Project => None,
            RowKind::Worktree => self.rows[..=row_index]
                .iter()
                .rposition(|row| row.kind == RowKind::Project)
                .map(|index| self.rows[index].id),
        }
    }

    fn row_drag(&self, row: &SidebarRow) -> Option<RowDrag> {
        let scope = match row.kind {
            RowKind::Project => ReorderScope::Projects,
            RowKind::Worktree => ReorderScope::Worktrees,
        };
        Some(RowDrag {
            scope,
            id: row.id,
            group: self.reorder_group_for_row(row.id, row.kind),
        })
    }

    fn reorder_rows(&mut self, drag: RowDrag, target_id: usize, before: bool) -> bool {
        let Some(target_index) = self.rows.iter().position(|row| row.id == target_id) else {
            return false;
        };
        let Some(source_index) = self.rows.iter().position(|row| row.id == drag.id) else {
            return false;
        };
        let target_kind = self.rows[target_index].kind;
        if !accepts_drop(
            drag,
            match target_kind {
                RowKind::Project => ReorderScope::Projects,
                RowKind::Worktree => ReorderScope::Worktrees,
            },
            self.reorder_group_for_row(target_id, target_kind),
        ) {
            return false;
        }
        if drag.scope == ReorderScope::Projects {
            if drag.id == target_id {
                return false;
            }
            let source_end = self.rows[source_index + 1..]
                .iter()
                .position(|row| row.kind == RowKind::Project)
                .map_or(self.rows.len(), |offset| source_index + 1 + offset);
            let block: Vec<_> = self.rows.drain(source_index..source_end).collect();
            let Some(target_index) = self.rows.iter().position(|row| row.id == target_id) else {
                return false;
            };
            let target_end = self.rows[target_index + 1..]
                .iter()
                .position(|row| row.kind == RowKind::Project)
                .map_or(self.rows.len(), |offset| target_index + 1 + offset);
            let insert_at = if before { target_index } else { target_end };
            self.rows.splice(insert_at..insert_at, block);
            return true;
        }

        let current_indices: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                row.kind == target_kind
                    && self.reorder_group_for_row(row.id, row.kind)
                        == self.reorder_group_for_row(target_id, target_kind)
            })
            .map(|(index, _)| index)
            .collect();
        let Some(source_position) = current_indices
            .iter()
            .position(|index| *index == source_index)
        else {
            return false;
        };
        let Some(target_position) = current_indices
            .iter()
            .position(|index| *index == target_index)
        else {
            return false;
        };
        let Some(insert_position) = insertion_index(
            current_indices.len(),
            source_position,
            target_position,
            before,
        ) else {
            return false;
        };
        let row = self.rows.remove(source_index);
        let remaining_indices: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, candidate)| {
                candidate.kind == target_kind
                    && self.reorder_group_for_row(candidate.id, candidate.kind)
                        == self.reorder_group_for_row(target_id, target_kind)
            })
            .map(|(index, _)| index)
            .collect();
        // `insert_position == remaining_indices.len()` means "insert after
        // the group's last remaining sibling" -- NOT "insert at the end of
        // `self.rows`". A worktree group is always followed by its
        // project's `NewWorktree` affordance row (and a tab group is
        // followed by whatever row comes after that worktree), so falling
        // back to `self.rows.len()` here used to drop the dragged row past
        // that trailing row instead of right after its new sibling.
        let insert_at = match remaining_indices.get(insert_position) {
            Some(&index) => index,
            None => remaining_indices
                .last()
                .map_or(self.rows.len(), |last| last + 1),
        };
        self.rows.insert(insert_at, row);
        true
    }

    fn preview_reorder(
        &mut self,
        drag: RowDrag,
        target_id: usize,
        before: bool,
        cx: &mut Context<Self>,
    ) {
        if self.reorder_rows(drag, target_id, before) {
            self.pending_reorder = Some((drag, target_id, before));
            cx.notify();
        }
    }

    fn confirm_reorder(&mut self, cx: &mut Context<Self>) {
        let Some((drag, target_id, before)) = self.pending_reorder.take() else {
            return;
        };
        cx.emit(SidebarEvent::Reorder {
            drag,
            target_id,
            before,
        });
    }

    /// Applies a fresh launch-source sweep from the host — the same one the
    /// tab bar receives.
    pub fn apply_chat_launch_sources(&mut self, sources: Vec<(String, LaunchSource)>) {
        self.chat_launch_sources = sources.into_iter().collect();
    }

    /// The agents New Chat expands into, as `(id, display name)`: every
    /// adapter whose resolved source can launch a chat today.
    fn chat_agents(&self) -> Vec<(&'static str, &'static str)> {
        sirio_agents::ALL
            .iter()
            .filter(|adapter| launches_a_chat(self.chat_launch_sources.get(adapter.id())))
            .map(|adapter| (adapter.id(), adapter.display_name()))
            .collect()
    }

    /// New Chat is a heading, not a command: it folds its agents in and
    /// out and leaves the menu open.
    fn toggle_context_chat_picker(&mut self, cx: &mut Context<Self>) {
        if let Some(menu) = self.context_menu.open_mut() {
            menu.chat_picker_open = !menu.chat_picker_open;
            cx.notify();
        }
    }

    /// Returns the complete context menu contract for a project or worktree.
    /// Disabled rows stay visible with their typed reason so the user can
    /// distinguish an unavailable transition from a missing affordance.
    pub fn context_menu_items(
        target: &SidebarContextTarget,
        remote_tracking: &RemoteTracking,
    ) -> Vec<SidebarContextItem> {
        let item = |label, action, enabled, disabled_reason| SidebarContextItem {
            label,
            action,
            enabled,
            disabled_reason,
        };
        match target {
            SidebarContextTarget::Project { is_git, .. } => vec![
                item(
                    "Project Settings",
                    SidebarContextAction::ProjectSettings,
                    true,
                    None,
                ),
                item(
                    "Refresh Project",
                    SidebarContextAction::RefreshProject,
                    true,
                    None,
                ),
                item(
                    "Initialize Git repository",
                    SidebarContextAction::InitializeGit,
                    !is_git,
                    is_git.then_some(SidebarDisabledReason::AlreadyGitProject),
                ),
                item(
                    "Show in File Manager",
                    SidebarContextAction::RevealInFileManager,
                    true,
                    None,
                ),
                item(
                    "Remove Project",
                    SidebarContextAction::RemoveProject,
                    true,
                    None,
                ),
            ],
            SidebarContextTarget::Worktree { is_primary, .. } => {
                let mut items = vec![item(
                    if *is_primary {
                        "Unset Primary"
                    } else {
                        "Set Primary"
                    },
                    if *is_primary {
                        SidebarContextAction::UnsetPrimary
                    } else {
                        SidebarContextAction::SetPrimary
                    },
                    true,
                    None,
                )];
                items.extend([
                    item(
                        "New Terminal",
                        SidebarContextAction::NewTab(NewTabAction::NewTerminal),
                        true,
                        None,
                    ),
                    item(
                        "New Chat",
                        SidebarContextAction::NewTab(NewTabAction::NewChat),
                        true,
                        None,
                    ),
                    // Both removals are listed; each leads to the
                    // confirmation dialog (the hover-x opens the same pair,
                    // see `open_worktree_close_menu`). #372: the primary checkout
                    // cannot be removed — `git worktree remove` refuses the
                    // main worktree and deleting its directory would destroy
                    // the repository — so both stay visible but disabled,
                    // without a reason: the sentence did not fit beside the
                    // label in the menu. The remote variant also needs
                    // a known upstream.
                    item(
                        "Remove Worktree",
                        SidebarContextAction::RemoveWorktree,
                        !is_primary,
                        None,
                    ),
                    item(
                        "Remove Worktree and Remote Branch",
                        SidebarContextAction::RemoveWorktreeAndRemoteBranch,
                        !is_primary && remote_tracking.upstream().is_some(),
                        if *is_primary {
                            None
                        } else {
                            remote_tracking.disabled_reason()
                        },
                    ),
                ]);
                items
            }
        }
    }

    fn context_target(&self, row_id: usize) -> Option<SidebarContextTarget> {
        let row = self.rows.iter().find(|row| row.id == row_id)?;
        match row.kind {
            RowKind::Project => Some(SidebarContextTarget::Project {
                id: self.project_ids.get(&row_id)?.clone(),
                path: row.path.clone()?,
                is_git: row.is_git,
            }),
            RowKind::Worktree => Some(SidebarContextTarget::Worktree {
                path: row.path.clone()?,
                is_primary: row.is_primary,
            }),
        }
    }

    fn open_context_menu(
        &mut self,
        row_id: usize,
        position: Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.context_target(row_id) {
            let worktree_path = match &target {
                SidebarContextTarget::Worktree { path, .. } => Some(path.clone()),
                SidebarContextTarget::Project { .. } => None,
            };
            self.context_menu.open(OpenContextMenu {
                target,
                position,
                remote_tracking: if worktree_path.is_some() {
                    RemoteTracking::Resolving
                } else {
                    RemoteTracking::Untracked
                },
                chat_picker_open: false,
                is_main: self.is_main_checkout(row_id),
            });
            self.worktree_close_menu.close();
            self.context_menu_focus.focus(window, cx);
            cx.notify();
            if let Some(path) = worktree_path {
                self.resolve_remote_tracking(row_id, cx, move |sidebar, tracking, cx| {
                    // Only the menu this lookup was started for takes the
                    // answer; a menu reopened elsewhere runs its own.
                    if let Some(menu) = sidebar.context_menu.open_mut()
                        && matches!(
                            &menu.target,
                            SidebarContextTarget::Worktree { path: open, .. } if *open == path
                        )
                    {
                        menu.remote_tracking = tracking;
                        cx.notify();
                    }
                });
            }
        }
    }

    fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.is_open() {
            self.context_menu.close();
            cx.notify();
        }
    }

    fn dismiss_context_menu(&mut self, cx: &mut Context<Self>) {
        let mut closed = false;
        if self.context_menu.get().is_some() {
            self.context_menu.close();
            closed = true;
        }
        if self.worktree_close_menu.get().is_some() {
            self.worktree_close_menu.close();
            closed = true;
        }
        if closed {
            cx.notify();
        }
    }

    /// Applies the host's persisted project identity to the live sidebar.
    /// This is called after initial construction and after catalog refreshes.
    pub fn set_project_identity(
        &mut self,
        project_id: &str,
        display_name: Option<String>,
        icon: ProjectIcon,
        cx: &mut Context<Self>,
    ) {
        self.project_identities.insert(project_id.to_string(), icon);
        let Some(row_id) = self
            .project_ids
            .iter()
            .find_map(|(row_id, id)| (id == project_id).then_some(*row_id))
        else {
            return;
        };
        if let Some(row) = self.rows.iter_mut().find(|row| row.id == row_id) {
            let base_name = self
                .project_names
                .get(project_id)
                .cloned()
                .unwrap_or_else(|| row.title.clone());
            row.title = display_name
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(base_name);
        }
        cx.notify();
    }

    /// F-PRJ-17/F-PRJ-18: applies the host's persisted worktree-base and
    /// location-override for one project. Called the same way and at the
    /// same call sites as [`Self::set_project_identity`] — after initial
    /// construction and after catalog refreshes — so an already-open
    /// settings sheet's drafts stay in sync with what was actually saved.
    pub fn set_project_worktree_defaults(
        &mut self,
        project_id: &str,
        default_worktree_base: Option<String>,
        worktree_location_override: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.project_worktree_defaults.insert(
            project_id.to_string(),
            (default_worktree_base, worktree_location_override),
        );
        cx.notify();
    }
}

/// What a platform path prompt came back with, reduced to the three cases the
/// surface actually distinguishes.
#[derive(Debug, PartialEq, Eq)]
enum PickedPath {
    /// The user chose a path.
    Chosen(PathBuf),
    /// Nothing to do, and nothing to say: the user cancelled, chose an empty
    /// selection, or the window went away with the prompt still open.
    Nothing,
    /// No chooser could be opened at all. Carries the reason, which must reach
    /// the user.
    Unavailable(String),
}

impl PickedPath {
    /// Classifies a raw prompt outcome.
    ///
    /// The raw type is `Result<Result<Option<Vec<PathBuf>>>, Canceled>`, which
    /// stacks three unrelated failures — the window went away, the platform
    /// could not open a chooser, the user cancelled — into one shape. The terse
    /// way to read it, `let Ok(Ok(Some(paths))) = outcome else { return }`, is
    /// correct for two of those and wrong for the third, and reads as though it
    /// handled all three. That is how `choose_worktree_location` came to
    /// swallow a missing XDG portal in silence while its two siblings reported
    /// it, and it is why this lives in one place now instead of three.
    fn from_prompt<E: std::fmt::Display, C>(
        outcome: Result<Result<Option<Vec<PathBuf>>, E>, C>,
    ) -> Self {
        match outcome {
            // A real selection. `prompt_for_paths` is asked for one directory,
            // so take the last and ignore any surprise extras.
            Ok(Ok(Some(mut paths))) => match paths.pop() {
                Some(path) => Self::Chosen(path),
                // An empty vector is a selection of nothing: same as cancel.
                None => Self::Nothing,
            },
            // Cancelled.
            Ok(Ok(None)) => Self::Nothing,
            // The platform could not open a chooser at all — no XDG portal on
            // this session, for example. Never silent: a control that is drawn,
            // clicked, and then does nothing is indistinguishable from a broken
            // app.
            Ok(Err(error)) => Self::Unavailable(error.to_string()),
            // The prompt was dropped with the window. Nobody is left to tell.
            Err(_) => Self::Nothing,
        }
    }
}

impl Sidebar {
    /// Snapshots everything a [`project_settings::ProjectSettingsView`]
    /// needs to open as a Secondary-pane tab: the row facts (path,
    /// git-ness, primary branch) plus the seeded drafts (display name,
    /// icon, worktree defaults). Returns `None` for an unknown project.
    /// The gear affordance and context menu keep emitting
    /// [`SidebarEvent::OpenProjectSettings`]; the host turns the seed into
    /// a tab.
    pub fn project_settings_seed(
        &self,
        project_id: &str,
    ) -> Option<project_settings::ProjectSettingsSeed> {
        let row_id = self
            .project_ids
            .iter()
            .find_map(|(row_id, id)| (id == project_id).then_some(*row_id))?;
        let row = self.rows.iter().find(|row| row.id == row_id)?;
        let path = row.path.clone()?;
        let row_title = row.title.clone();
        let row_is_git = row.is_git;
        let icon = self
            .project_identities
            .get(project_id)
            .cloned()
            .unwrap_or_default();
        let base_name = self
            .project_names
            .get(project_id)
            .cloned()
            .unwrap_or_else(|| row_title.clone());
        let display_name = if row_title != base_name {
            row_title
        } else {
            Default::default()
        };
        // F-PRJ-17: the primary worktree's branch, for the "Following
        // primary (…)" subtitle — scanned from this project's own child
        // rows, the same `rows[project_index+1..]` traversal
        // `insert_worktree_row` already uses.
        let primary_branch = self
            .rows
            .iter()
            .position(|candidate| candidate.id == row_id)
            .and_then(|project_index| {
                self.rows[project_index + 1..]
                    .iter()
                    .take_while(|candidate| candidate.depth > 0)
                    .find(|candidate| candidate.kind == RowKind::Worktree && candidate.is_primary)
                    .map(|candidate| candidate.title.clone())
            });
        let (default_worktree_base, worktree_location_override) = self
            .project_worktree_defaults
            .get(project_id)
            .cloned()
            .unwrap_or_default();
        Some(project_settings::ProjectSettingsSeed {
            id: project_id.to_string(),
            base_name,
            display_name,
            path,
            is_git: row_is_git,
            icon,
            primary_branch,
            default_worktree_base,
            worktree_location_override,
        })
    }

    /// Whether the project-entry form (clone/create) is open. The shell
    /// uses this for Escape handling even when keyboard focus still
    /// belongs to a terminal outside the sidebar. (Project settings now
    /// live in a Secondary-pane tab, dismissed by closing the tab.)
    pub fn has_open_project_surface(&self) -> bool {
        self.project_form.is_some()
    }

    /// Dismisses the open project-entry form, if any.
    pub fn close_project_surface(&mut self, cx: &mut Context<Self>) {
        if self.replace_project_form(None, cx) {
            cx.notify();
        }
    }

    /// Replaces the open project-entry form (`None` dismisses it). A Clone or
    /// Create form dismissed before its add finished hands its running job to
    /// `clones_in_flight` / `creates_in_flight`, so the project is still added,
    /// or the failure told, when it ends; the form itself drops as usual.
    /// Returns whether a form was open.
    fn replace_project_form(
        &mut self,
        next: Option<ProjectFormSurface>,
        cx: &mut Context<Self>,
    ) -> bool {
        let previous = std::mem::replace(&mut self.project_form, next);
        if let Some(ProjectFormSurface::Clone(form)) = &previous
            && let Some(job) = form.update(cx, |form, _| form.take_running_job())
        {
            cx.subscribe(&job, |sidebar, job, event: &CloneJobEvent, cx| {
                let CloneJobEvent::Finished(result) = event else {
                    return;
                };
                sidebar.clones_in_flight.retain(|held| *held != job);
                match result {
                    Ok((destination, truncated)) => cx.emit(SidebarEvent::AddProject {
                        path: destination.clone(),
                        origin: AddOrigin::Cloned {
                            truncated: *truncated,
                        },
                    }),
                    Err(error) => cx.emit(SidebarEvent::AddFailed {
                        message: clone_failure_notice(job.read(cx).url(), error),
                    }),
                }
                cx.notify();
            })
            .detach();
            self.clones_in_flight.push(job);
        }
        if let Some(ProjectFormSurface::Create(form)) = &previous
            && let Some(job) = form.update(cx, |form, _| form.take_running_job())
        {
            cx.subscribe(&job, |sidebar, job, event: &CreateJobEvent, cx| {
                let CreateJobEvent::Finished(result) = event;
                sidebar.creates_in_flight.retain(|held| *held != job);
                match result {
                    Ok(path) => cx.emit(SidebarEvent::AddProject {
                        path: path.clone(),
                        origin: AddOrigin::Created,
                    }),
                    Err(error) => cx.emit(SidebarEvent::AddFailed {
                        message: error.clone(),
                    }),
                }
                cx.notify();
            })
            .detach();
            self.creates_in_flight.push(job);
        }
        previous.is_some()
    }

    pub fn set_notice(&mut self, notice: impl Into<String>, cx: &mut Context<Self>) {
        self.notice = Some(notice.into());
        cx.notify();
    }

    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    fn dispatch_context_action(
        &mut self,
        target: SidebarContextTarget,
        action: SidebarContextAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The remote branch, if the menu had resolved one, is read before
        // the menu unmounts — the removal below needs it.
        let upstream = self
            .context_menu
            .get()
            .and_then(|menu| menu.remote_tracking.upstream().cloned());
        // A chosen command is a completed transition: the menu is unmounted
        // before the command runs.
        self.context_menu.close();
        self.new_chat_menu.close();
        cx.notify();
        if action == SidebarContextAction::RemoveProject {
            if let SidebarContextTarget::Project { id, .. } = target {
                self.request_remove_project(id, window, cx);
            }
            return;
        }
        if matches!(
            action,
            SidebarContextAction::RemoveWorktree
                | SidebarContextAction::RemoveWorktreeAndRemoteBranch
        ) {
            if let SidebarContextTarget::Worktree { path, .. } = &target
                && let Some(row_id) = self
                    .rows
                    .iter()
                    .find(|row| {
                        row.kind == RowKind::Worktree && row.path.as_deref() == Some(path.as_path())
                    })
                    .map(|row| row.id)
            {
                let remote = if action == SidebarContextAction::RemoveWorktreeAndRemoteBranch {
                    // The item is disabled until an upstream is known, so
                    // reaching here without one is a stale menu: do nothing.
                    let Some(upstream) = upstream else {
                        return;
                    };
                    Some(upstream)
                } else {
                    None
                };
                self.request_remove_worktree(row_id, remote, window, cx);
            }
            return;
        }
        cx.emit(SidebarEvent::ContextAction { target, action });
    }

    fn start_add_project(&mut self, cx: &mut Context<Self>) {
        if !self.add_project_menu.take_press_was_open() {
            self.add_project_menu.open(());
        }
        self.close_context_menu(cx);
        cx.notify();
    }

    fn toggle_view_menu(&mut self, cx: &mut Context<Self>) {
        if !self.view_menu.take_press_was_open() {
            self.view_menu.open(());
            self.bell_menu.close();
            self.new_chat_menu.close();
        }
        self.close_context_menu(cx);
        cx.notify();
    }

    fn toggle_bell_menu(&mut self, cx: &mut Context<Self>) {
        if !self.bell_menu.take_press_was_open() {
            self.bell_opened_at_ms = sessions::unix_now_ms();
            self.bell_menu.open(());
            self.view_menu.close();
            self.new_chat_menu.close();
        }
        self.close_context_menu(cx);
        cx.notify();
    }

    fn toggle_new_chat_menu(&mut self, cx: &mut Context<Self>) {
        if !self.new_chat_menu.take_press_was_open()
            && let Some(target) = self.new_chat_target()
        {
            self.new_chat_menu.open(target);
            self.view_menu.close();
            self.bell_menu.close();
        }
        self.close_context_menu(cx);
        cx.notify();
    }

    fn close_new_chat_menu(&mut self, cx: &mut Context<Self>) {
        if self.new_chat_menu.is_open() {
            self.new_chat_menu.close();
            cx.notify();
        }
    }

    /// The row id of the current worktree, the one New Chat opens in: the
    /// remembered one when it is still listed, else the one the host marks selected.
    fn current_worktree_row(&self) -> Option<usize> {
        let remembered = self.current_worktree.as_deref();
        self.rows
            .iter()
            .find(|row| {
                row.kind == RowKind::Worktree
                    && match remembered {
                        Some(path) => row.path.as_deref() == Some(path),
                        None => row.selected,
                    }
            })
            .map(|row| row.id)
    }

    fn new_chat_target(&self) -> Option<SidebarContextTarget> {
        self.current_worktree_row()
            .and_then(|row_id| self.context_target(row_id))
    }

    fn close_bell_menu(&mut self, cx: &mut Context<Self>) {
        if self.bell_menu.is_open() {
            self.bell_menu.close();
            cx.notify();
        }
    }

    fn close_view_menu(&mut self, cx: &mut Context<Self>) {
        if self.view_menu.is_open() {
            self.view_menu.close();
            cx.notify();
        }
    }

    fn close_add_project_menu(&mut self, cx: &mut Context<Self>) {
        if self.add_project_menu.is_open() {
            self.add_project_menu.close();
            cx.notify();
        }
    }

    /// The host takes a confirmed worktree removal over (see `WorktreeRemovalRequested`).
    pub fn set_host_continues_removal(&mut self, on: bool) {
        self.host_continues_removal = on;
    }

    /// Debug entry point of `surface.ide.act ask_remove_worktree`: the "Remove worktree?" prompt
    /// a context-menu pick or the hover-x opens, for the worktree at `path`, left up for the
    /// caller to answer. `false` when no worktree row has that path.
    pub fn ask_remove_worktree(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(row_id) = self.worktree_row_for(path) else {
            return false;
        };
        self.request_remove_worktree(row_id, None, window, cx);
        true
    }

    /// The row id of the worktree at `path`, for a host that continues a removal itself.
    pub fn worktree_row_for(&self, path: &Path) -> Option<usize> {
        self.rows
            .iter()
            .find(|row| row.kind == RowKind::Worktree && row.path.as_deref() == Some(path))
            .map(|row| row.id)
    }

    /// Whether the not-a-git-repository prompt is waiting for an answer.
    pub fn prompt_open(&self) -> bool {
        self.prompt_open
    }

    /// Which project-entry form is open: `none`, `clone` or `create`. The
    /// debug read verb reports it.
    pub fn project_form_kind(&self) -> &'static str {
        match self.project_form {
            None => "none",
            Some(ProjectFormSurface::Clone(_)) => "clone",
            Some(ProjectFormSurface::Create(_)) => "create",
        }
    }

    /// Debug entry point of `surface.project_add kind=path`: the Open folder
    /// flow on `path`, without the folder chooser. `answer` replaces the
    /// not-a-git-repository prompt's reply (`0` Initialize Git, `1` Add
    /// without Git, `2` Cancel), because that prompt takes clicks only and a
    /// script could not answer it. Present in every build; the verb's arm in
    /// `main.rs` serves it in debug builds only.
    pub fn control_add_path(
        &mut self,
        path: PathBuf,
        answer: Option<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.debug_prompt_answer = answer;
        self.confirm_add_project(path, window, cx);
    }

    /// Debug entry point of `surface.project_add kind=clone|create`: opens the
    /// form, fills its field from `value` (a URL or a folder name), focuses
    /// the field and, with `submit`, submits it. Present in every build; the
    /// verb's arm in `main.rs` serves it in debug builds only.
    pub fn control_project_form(
        &mut self,
        kind: &str,
        value: &str,
        submit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match kind {
            "clone" => {
                self.start_clone_project(cx);
                let Some(ProjectFormSurface::Clone(form)) = self.project_form.clone() else {
                    return Err("the Clone form did not open".to_string());
                };
                form.update(cx, |form, cx| form.set_url(value, cx));
                window.focus(&form.focus_handle(cx), cx);
                if submit {
                    form.update(cx, |form, cx| form.submit(cx));
                }
                Ok(())
            }
            "create" => {
                self.start_create_project(cx);
                let Some(ProjectFormSurface::Create(form)) = self.project_form.clone() else {
                    return Err("the Create form did not open".to_string());
                };
                form.update(cx, |form, cx| form.set_name(value, cx));
                window.focus(&form.focus_handle(cx), cx);
                if submit {
                    form.update(cx, |form, cx| form.submit(cx));
                }
                Ok(())
            }
            other => Err(format!("unknown project form kind {other:?}")),
        }
    }

    /// Opens the folder chooser that starts Add Project. Public so the
    /// centre's no-project state reuses this flow — chooser, the
    /// not-a-git-repository prompt (F-PRJ-03), `SidebarEvent::AddProject` —
    /// rather than a copy of it.
    pub fn start_open_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_project_menu.close();
        // GPUI's platform path prompt is the one mechanism this codebase
        // opens a chooser with: it routes to the XDG portal on Linux and
        // the system open-panel on macOS. The sidebar only turns the picked
        // path into an event; the shell owns what happens next.
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add Project".into()),
        });
        cx.spawn_in(window, async move |sidebar, cx| {
            match PickedPath::from_prompt(receiver.await) {
                // A real selection: a non-git folder gets a confirmation
                // prompt (F-PRJ-03) before it silently becomes a project —
                // adding a plain folder as a project when the user most
                // likely meant to pick their repo checkout is surprising,
                // and a project with no git backing loses worktrees,
                // branches, and every git-driven sidebar affordance.
                PickedPath::Chosen(path) => {
                    let _ = sidebar.update_in(cx, |sidebar, window, cx| {
                        sidebar.confirm_add_project(path, window, cx);
                    });
                }
                PickedPath::Nothing => {}
                PickedPath::Unavailable(reason) => {
                    let _ = sidebar.update(cx, |sidebar, cx| {
                        sidebar.notice =
                            Some(format!("could not open the folder picker: {reason}"));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    /// F-PRJ-03: a folder with no `.git` gets a three-way prompt — Initialize
    /// Git, Add without Git, Cancel — instead of silently becoming a
    /// project. A folder that is already a git checkout (the common case)
    /// is added immediately with no extra click.
    fn confirm_add_project(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // Taken before anything else, so a git folder, which never prompts,
        // cannot leave an answer behind for the next add.
        let answer = self.debug_prompt_answer.take();
        if path.join(".git").exists() {
            cx.emit(SidebarEvent::AddProject {
                path,
                origin: AddOrigin::OpenedFolder,
            });
            return;
        }
        // With a debug answer there is no prompt, so the flag is never set.
        let receiver = if answer.is_none() {
            self.prompt_open = true;
            Some(window.prompt(
                PromptLevel::Info,
                "This folder is not a git repository",
                Some(
                    "Sirio's worktrees, branches, and git-driven sidebar features need a git \
                     repository. You can initialize one here, or add the folder as-is.",
                ),
                &["Initialize Git", "Add without Git", "Cancel"],
                cx,
            ))
        } else {
            None
        };
        cx.spawn_in(window, async move |sidebar, cx| {
            let choice = match receiver {
                Some(receiver) => {
                    let choice = receiver.await.unwrap_or(2);
                    // Clear the flag before any branch emits or returns, so
                    // none leaves it set: a flag left set would stall the
                    // host's queue.
                    let _ = sidebar.update(cx, |sidebar, cx| {
                        sidebar.prompt_open = false;
                        cx.emit(SidebarEvent::PromptClosed);
                    });
                    choice
                }
                None => answer.map_or(2, usize::from),
            };
            if choice == 1 {
                let _ = sidebar.update(cx, |_, cx| {
                    cx.emit(SidebarEvent::AddProject {
                        path,
                        origin: AddOrigin::AddedWithoutGit,
                    })
                });
                return;
            }
            if choice != 0 {
                return;
            }

            let init_path = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    sirio_env::command("git")
                        .arg("init")
                        .arg("--quiet")
                        .current_dir(&init_path)
                        .status()
                })
                .await;
            let _ = sidebar.update(cx, |sidebar, cx| match result {
                Ok(status) if status.success() => cx.emit(SidebarEvent::AddProject {
                    path,
                    origin: AddOrigin::InitializedGit,
                }),
                Ok(status) => {
                    sidebar.notice = Some(format!("git init failed with status {status}"));
                    cx.notify();
                }
                Err(error) => {
                    sidebar.notice = Some(format!("could not run git init: {error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// F-CORE-DOM-03: the Clone/Create forms' starting `parent` is the
    /// deterministic default-project-location proposal — mirrors Swift's
    /// `ProjectDefaults.defaultProjectsRoot()` seeding `CreateNewProjectView`'s
    /// `parentDir` (`App/AddProjectSheet.swift:291`). A user with no
    /// configured default sees `$SIRIO_PROJECTS_DIR`, else
    /// `$XDG_DATA_HOME/Sirio/projects`, else `$HOME/Sirio/projects` —
    /// `sirio_project::default_project_base()` is the single source of
    /// truth for that proposal; forms remain free to override it via
    /// `set_parent` (the folder-picker "Change" affordance).
    fn project_form_parent() -> PathBuf {
        sirio_project::default_project_base()
    }

    fn start_clone_project(&mut self, cx: &mut Context<Self>) {
        self.add_project_menu.close();
        let form = cx.new(|cx| CloneForm::new(Self::project_form_parent(), cx));
        cx.subscribe(
            &form,
            |sidebar, _, event: &CloneFormEvent, cx| match event {
                CloneFormEvent::Cloned {
                    destination,
                    truncated,
                } => {
                    sidebar.replace_project_form(None, cx);
                    cx.emit(SidebarEvent::AddProject {
                        path: destination.clone(),
                        origin: AddOrigin::Cloned {
                            truncated: *truncated,
                        },
                    });
                    cx.notify();
                }
            },
        )
        .detach();
        self.replace_project_form(Some(ProjectFormSurface::Clone(form)), cx);
        cx.notify();
    }

    fn start_create_project(&mut self, cx: &mut Context<Self>) {
        self.add_project_menu.close();
        let form = cx.new(|cx| CreateForm::new(Self::project_form_parent(), cx));
        cx.subscribe(
            &form,
            |sidebar, _, event: &CreateFormEvent, cx| match event {
                CreateFormEvent::Created(path) => {
                    // Through the helper: should the open form be a Clone form
                    // by now, its running clone is kept, not dropped (#681).
                    sidebar.replace_project_form(None, cx);
                    cx.emit(SidebarEvent::AddProject {
                        path: path.clone(),
                        origin: AddOrigin::Created,
                    });
                    cx.notify();
                }
            },
        )
        .detach();
        self.replace_project_form(Some(ProjectFormSurface::Create(form)), cx);
        cx.notify();
    }

    fn request_remove_project(
        &mut self,
        project_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let receiver = window.prompt(
            PromptLevel::Warning,
            "Remove project from Sirio?",
            Some("This only removes the project from Sirio's sidebar. Files on disk will not be deleted."),
            &["Remove from Sirio", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |sidebar, cx| {
            if receiver.await.unwrap_or(1) == 0 {
                let _ =
                    sidebar.update(cx, |_, cx| cx.emit(SidebarEvent::RemoveProject(project_id)));
            }
        })
        .detach();
    }

    /// Mirrors SidebarView.swift: an explicit project colour wins when present;
    /// the fixture has no persisted override, so its stable fallback is the
    /// DJB2 hash of the project name modulo the source palette.
    fn project_color(name: &str) -> Rgba {
        let mut hash = 5381_i64;
        for byte in name.bytes() {
            hash = hash.wrapping_mul(33).wrapping_add(i64::from(byte));
        }
        // TODO(theme): expose the Swift project's semantic accent palette from
        // sirio_theme. These are the source-defined system colours used by
        // SidebarView's stable fallback.
        match hash.unsigned_abs() as usize % 8 {
            0 => rgb(0x007AFF), // blue
            1 => rgb(0xFF9500), // orange
            2 => rgb(0x34C759), // green
            3 => rgb(0xAF52DE), // purple
            4 => rgb(0xFF2D55), // pink
            5 => rgb(0x30B0C7), // teal
            6 => rgb(0x5856D6), // indigo
            _ => rgb(0xFFCC00), // yellow
        }
    }

    /// Blink timer tick shared by every sidebar text field's caret.
    fn flip_field_blink(&mut self, cx: &mut Context<Self>) {
        self.field_blink.flip();
        cx.notify();
    }

    /// Shows the filter field and puts the caret in it.
    fn show_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter_shown = true;
        self.filter_focus.focus(window, cx);
        cx.notify();
    }

    /// The Search button: shows the field; an empty one that has focus is
    /// hidden again, one holding text, or not focused, stays and takes focus.
    fn toggle_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter_shown && self.filter.is_empty() && self.filter_focus.is_focused(window) {
            self.hide_filter(window, cx);
        } else {
            self.show_filter(window, cx);
        }
    }

    /// Clears the filter, hides its field and hands focus to the list.
    fn hide_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.clear();
        self.filter_shown = false;
        self.focus_list(window, cx);
        cx.notify();
    }

    /// Hands focus to the list as a new visit: the keyboard's place on a pill
    /// and an armed delete belong to the visit before, and would otherwise sit
    /// ready for a Backspace that closes a tab nobody is pointing at. Focus
    /// that arrives at the list from elsewhere clears both through the list's
    /// focus subscription in `render`, whatever brought it there; this clears
    /// them as well, for the call that finds the list focused already, where
    /// no focus change happens.
    pub fn focus_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pill_cursor = None;
        self.armed_delete = None;
        self.tree_focus.focus(window, cx);
    }

    /// Gives focus back after something else had it (Settings closing): to the
    /// filter field when it is open, else to the list as a new visit.
    pub fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter_shown {
            self.filter_focus.focus(window, cx);
        } else {
            self.focus_list(window, cx);
        }
    }

    fn on_filter_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.field_blink.wake();
        self.armed_delete = None;
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.hide_filter(window, cx);
            return;
        }
        if key == "backspace" || key == "delete" {
            self.filter.pop();
        } else if let Some(character) = event.keystroke.key_char.as_deref()
            && !event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.control
        {
            self.filter.push_str(character);
        }
        cx.notify();
    }

    /// Whether rows are mounted as cached views. The host turns this off for
    /// drawn tests (see the field's doc); the app leaves it on.
    pub fn set_cache_rows(&mut self, cache: bool) {
        self.cache_rows = cache;
    }

    /// `(row id, kind, render count)` for every row view alive. Test-only:
    /// it lets the host prove that a spinner frame re-renders the running
    /// row and replays the others.
    #[doc(hidden)]
    pub fn row_render_counts(&self, cx: &App) -> Vec<(usize, RowKind, u64)> {
        let mut counts = self
            .row_views
            .iter()
            .map(|(id, view)| {
                let view = view.read(cx);
                (*id, view.inputs.row.kind, view.render_count)
            })
            .collect::<Vec<_>>();
        counts.sort_by_key(|(id, _, _)| *id);
        counts
    }

    /// The pills a worktree row currently holds. Test-observable only.
    #[doc(hidden)]
    pub fn worktree_pills(&self, worktree_id: usize) -> Vec<SidebarPill> {
        self.rows
            .iter()
            .find(|row| row.id == worktree_id && row.kind == RowKind::Worktree)
            .map(|row| row.pills.clone())
            .unwrap_or_default()
    }

    /// One id per pill the worktree carries, in pill order: an open tab by
    /// its [`SidebarTabRef::Open`] id, a parked one by
    /// [`parked_tab_row_id`] — the same identifier its row used before the
    /// tabs became pills. Reporting only `tab_id` would make a worktree
    /// whose chats are all parked indistinguishable from one with no tabs
    /// at all. Test-only compatibility surface for callers that inspect the
    /// row model.
    #[doc(hidden)]
    pub fn worktree_pill_tabs(&self, worktree_id: usize) -> Option<Vec<usize>> {
        let index = self
            .rows
            .iter()
            .position(|row| row.id == worktree_id && row.kind == RowKind::Worktree)?;
        Some(
            self.rows[index]
                .pills
                .iter()
                .filter_map(|pill| {
                    pill.tab_id.or_else(|| {
                        pill.parked_tab
                            .map(|parked| parked_tab_row_id(worktree_id, parked))
                    })
                })
                .collect(),
        )
    }

    fn tree_step(&mut self, direction: tree_keys::Direction, cx: &mut Context<Self>) {
        if self.list_hidden() {
            return;
        }
        let rows = self.visible_rows();
        self.pill_cursor = None;
        if rows.is_empty() {
            self.tree_cursor = 0;
            return;
        }

        let cursor = self.tree_cursor.min(rows.len() - 1);
        self.tree_cursor = tree_keys::step(rows.len(), cursor, direction).unwrap_or(cursor);
        cx.notify();
    }

    fn pill_step(&mut self, direction: tree_keys::Direction, cx: &mut Context<Self>) {
        if self.list_hidden() {
            return;
        }
        let rows = self.visible_rows();
        let Some(row) = rows.get(self.tree_cursor) else {
            self.pill_cursor = None;
            return;
        };
        let pill_count = row.pills.len();
        match direction {
            tree_keys::Direction::Left => {
                self.pill_cursor = self.pill_cursor.and_then(|index| index.checked_sub(1));
            }
            tree_keys::Direction::Right => {
                self.pill_cursor = match self.pill_cursor {
                    None if pill_count > 0 => Some(0),
                    Some(index) if index + 1 < pill_count => Some(index + 1),
                    cursor => cursor,
                };
            }
            tree_keys::Direction::Up | tree_keys::Direction::Down => return,
        }
        cx.notify();
    }

    fn focus_tree_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tree_cursor = index;
        self.pill_cursor = None;
        self.tree_focus.focus(window, cx);
        cx.notify();
    }

    #[cfg(test)]
    fn focus_row_with_pills(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tree_cursor = self
            .visible_rows()
            .iter()
            .position(|row| row.kind == RowKind::Worktree && !row.pills.is_empty())
            .expect("the fixture has a worktree with pills");
        self.pill_cursor = None;
        self.tree_focus.focus(window, cx);
    }

    fn select_row(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.current_worktree.is_none() {
            self.current_worktree = self.current_worktree_row().and_then(|row| {
                self.rows.iter().find(|r| r.id == row).and_then(|r| r.path.clone())
            });
        }
        if let Some(row) = self.rows.iter().find(|row| row.id == id && row.kind == RowKind::Worktree)
            && row.path.is_some()
        {
            self.current_worktree = row.path.clone();
        }
        for row in &mut self.rows {
            row.selected = row.id == id;
        }
        cx.notify();
    }

    /// Host-driven selection: the shell answers a [`SidebarEvent::SelectWorktree`]
    /// by calling this, so the highlight always agrees with what the shell
    /// actually treats as the current worktree.
    pub fn set_selected_worktree(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        self.current_worktree = Some(path.to_path_buf());
        let mut changed = false;
        for row in &mut self.rows {
            let selected = row.kind == RowKind::Worktree && row.path.as_deref() == Some(path);
            if row.selected != selected {
                row.selected = selected;
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// Sets everything a worktree row draws about its live agents. The row
    /// carries three facts and draws them as three distinct things, in the
    /// Swift original's own division of labour:
    ///
    /// * **this is a worktree** — the branch glyph, always drawn beside the
    ///   branch name (`App/SidebarView.swift:361`). Not settable here: it
    ///   is a property of the row, not of the agents in it.
    /// * **what it is doing, and whose** — one leading indicator carrying
    ///   both: `status` picks the shape (a running indicator, a lifecycle
    ///   dot, or nothing), `agent_brand` tints it. That is precisely what
    ///   `WorktreeStatusGlyph(status:agentId:)` does; `agentId` reaches
    ///   nothing but `RunningDots(color:)` there, and reaches nothing but
    ///   the tint here.
    /// * **which agents are running** — the trailing badge
    ///   (`running_agents`, from
    ///   `AgentActivityModel::running_agent_ids`), the only place a brand
    ///   mark appears on a worktree row.
    ///
    /// All of it is host-resolved. This crate deliberately does not depend
    /// on `sirio_activity`: status resolution, urgency ranking and catalog
    /// order live there and are applied by the host, so the sidebar can
    /// never grow a second, disagreeing copy of those rules.
    ///
    /// Called every render (`SirioWorkspace::sync_activity`), so it diffs
    /// before touching a row.
    pub fn set_worktree_activity(
        &mut self,
        id: usize,
        status: Option<ActivityStatus>,
        agent_brand: Option<AgentBrandColor>,
        _running_agents: Vec<AgentMark>,
        cx: &mut Context<Self>,
    ) {
        if let Some(row) = self
            .rows
            .iter_mut()
            .find(|row| row.id == id && row.kind == RowKind::Worktree)
        {
            if row.agent_status == status && row.agent_brand == agent_brand {
                return;
            }
            row.agent_status = status;
            row.agent_brand = agent_brand;
            cx.notify();
        }
    }

    /// F-CORE-ACT-22: applies a host-computed display order to the worktree
    /// rows under `project_row_id`. The host produces `order` (worktree row
    /// ids) by running the project's current row order through
    /// `sirio_activity::AttentionSort::urgent_first`, so a worktree whose
    /// agent is in `error`/`needs-input` floats above its siblings while
    /// every other row keeps exactly the position the user dragged it to.
    ///
    /// A worktree row moves together with the tab rows underneath it. Row
    /// ids are untouched — they are the host's catalog identity, not a
    /// position — so a later drag still resolves to the right worktree.
    /// Returns whether anything actually moved; a no-op when the order is
    /// already correct, which is what makes this safe to call every frame.
    pub fn set_worktree_order(
        &mut self,
        project_row_id: usize,
        order: &[usize],
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(project_index) = self
            .rows
            .iter()
            .position(|row| row.id == project_row_id && row.kind == RowKind::Project)
        else {
            return false;
        };
        let section_end = self.rows[project_index + 1..]
            .iter()
            .position(|row| row.kind == RowKind::Project)
            .map_or(self.rows.len(), |offset| project_index + 1 + offset);

        // Split the project's section into worktree blocks.
        let mut blocks: Vec<(usize, Vec<SidebarRow>)> = Vec::new();
        let mut trailing: Vec<SidebarRow> = Vec::new();
        for row in &self.rows[project_index + 1..section_end] {
            match row.kind {
                RowKind::Worktree => blocks.push((row.id, vec![row.clone()])),
                _ => trailing.push(row.clone()),
            }
        }
        if blocks.len() < 2 {
            return false;
        }
        let current: Vec<usize> = blocks.iter().map(|(id, _)| *id).collect();
        // Only a permutation of exactly this project's worktree rows is a
        // legal order; anything else is a stale snapshot and is ignored.
        let mut wanted = order.to_vec();
        let mut sorted_current = current.clone();
        wanted.sort_unstable();
        sorted_current.sort_unstable();
        if wanted != sorted_current || current.as_slice() == order {
            return false;
        }

        let mut reordered: Vec<SidebarRow> = Vec::new();
        for id in order {
            if let Some(position) = blocks.iter().position(|(block_id, _)| block_id == id) {
                reordered.extend(blocks.remove(position).1);
            }
        }
        reordered.extend(trailing);
        self.rows.splice(project_index + 1..section_end, reordered);
        cx.notify();
        true
    }

    /// Replaces the tab rows under a worktree with the host's real, current
    /// tab list — the same list the tab bar and Sessions view already
    /// render. Called every render (see `SirioWorkspace::sync_activity`),
    /// so this must diff before touching `self.rows` or it would `notify()`
    /// every frame forever.
    ///
    /// A row built here carries `tab_id: Some(tab.id)` and, unlike a fixture
    /// or catalog row, is never locally toggled by a click: `selected`
    /// always comes from the host's `tabs` argument, because the host's
    /// `active_tab` is the one fact "which tab is selected" is allowed to
    /// have.
    pub fn set_worktree_tabs(
        &mut self,
        worktree_id: usize,
        tabs: Vec<SidebarTab>,
        cx: &mut Context<Self>,
    ) {
        let Some(worktree_index) = self
            .rows
            .iter()
            .position(|row| row.id == worktree_id && row.kind == RowKind::Worktree)
        else {
            return;
        };
        let pills: Vec<SidebarPill> = tabs
            .into_iter()
            .map(|tab| {
                let kind = tab.kind;
                SidebarPill {
                    tab_id: match tab.tab {
                        SidebarTabRef::Open(id) => Some(id),
                        SidebarTabRef::Parked(_) => None,
                    },
                    parked_tab: match tab.tab {
                        SidebarTabRef::Parked(index) => Some(index),
                        SidebarTabRef::Open(_) => None,
                    },
                    title: tab.title,
                    icon: tab.agent.map_or_else(
                        || match kind {
                            TabKind::Terminal | TabKind::CiLog => Icon::SquareTerminal,
                            TabKind::Editor
                            | TabKind::Diff
                            | TabKind::Browser
                            | TabKind::ProjectSettings
                            | TabKind::Proposal => Icon::File,
                            TabKind::ChangeRequest => Icon::PullRequest,
                            TabKind::AgentChat => Icon::MessageSquare,
                            TabKind::Trace => Icon::Clock,
                        },
                        |agent| agent.icon,
                    ),
                    brand: tab.agent.map(|agent| agent.brand),
                    status: tab.status,
                    selected: tab.selected,
                    kind,
                    persistence_id: tab.persistence_id,
                    last_event_at: tab.last_event_at,
                    unread: tab.unread,
                }
            })
            .collect();
        if self.rows[worktree_index].pills == pills {
            return;
        }
        self.rows[worktree_index].pills = pills;
        cx.notify();
    }

    fn toggle_project(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(project) = self
            .rows
            .iter_mut()
            .find(|row| row.id == id && row.kind == RowKind::Project)
        {
            project.expanded = !project.expanded;
        }
        self.select_row(id, cx);
    }

    /// The one place a row's `expanded` flag is written. Only a project
    /// discloses: a worktree is a leaf, because its tabs are pills inside the
    /// row rather than children under it.
    fn set_row_expanded(&mut self, id: usize, kind: RowKind, expanded: bool) {
        if kind != RowKind::Project {
            return;
        }
        let Some(row) = self
            .rows
            .iter_mut()
            .find(|row| row.id == id && row.kind == kind)
        else {
            return;
        };
        row.expanded = expanded;
    }

    /// Folds or opens every project at once, for the header's two bulk
    /// controls. Unlike [`Self::toggle_project`] it selects nothing: a person
    /// folding the whole list has not chosen a worktree, and the one they are
    /// working in stays the selected one even while its row is hidden. A
    /// filter still wins over the flags, as it does for a single project.
    fn set_all_projects_expanded(&mut self, expanded: bool, cx: &mut Context<Self>) {
        let to_change: Vec<usize> = self
            .rows
            .iter()
            .filter(|row| row.kind == RowKind::Project && row.expanded != expanded)
            .map(|row| row.id)
            .collect();
        if to_change.is_empty() {
            return;
        }
        for id in to_change {
            self.set_row_expanded(id, RowKind::Project, expanded);
        }
        cx.notify();
    }

    // ------------------------------------------------------------------
    // Worktree creation and removal
    // ------------------------------------------------------------------

    /// The index of the project row enclosing `row_id`, if any.
    fn enclosing_project_index(&self, row_id: usize) -> Option<usize> {
        let row_index = self.rows.iter().position(|row| row.id == row_id)?;
        self.rows[..=row_index]
            .iter()
            .rposition(|row| row.kind == RowKind::Project)
    }

    /// The repository root of the project enclosing `row_id`, if it has one.
    fn project_root(&self, row_id: usize) -> Option<PathBuf> {
        let project_index = self.enclosing_project_index(row_id)?;
        let project = &self.rows[project_index];
        if project.is_git {
            project.path.clone()
        } else {
            None
        }
    }

    /// Whether `row` is git's main checkout of the project whose row sits at
    /// `project_path`. The catalog roots a git project at its main checkout, so
    /// a worktree at that very path is the one `git worktree remove` refuses
    /// (and whose deletion would destroy the repository). This is independent
    /// of the Primary marker, which one click on a star moves or clears.
    fn is_main_checkout_of(project_path: Option<&Path>, row: &SidebarRow) -> bool {
        row.kind == RowKind::Worktree && row.path.is_some() && row.path.as_deref() == project_path
    }

    fn is_main_checkout(&self, row_id: usize) -> bool {
        let Some(project_index) = self.enclosing_project_index(row_id) else {
            return false;
        };
        self.rows
            .iter()
            .find(|row| row.id == row_id)
            .is_some_and(|row| Self::is_main_checkout_of(self.rows[project_index].path.as_deref(), row))
    }

    /// Opens the branch-name prompt for the project whose New Worktree row
    /// was clicked.
    fn begin_worktree_prompt(
        &mut self,
        row_id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project_index) = self.enclosing_project_index(row_id) else {
            return;
        };
        let project = &self.rows[project_index];
        let Some(repo_root) = project.path.clone() else {
            // A project with no repository path (like a non-git project) is
            // never offered the row in the first place.
            return;
        };
        let project_row_id = project.id;
        let project_name = project.title.clone();
        // F-CORE-DOM-02: snapshot the project's pinned base/location so a
        // blank dialog field falls back to them instead of straight to
        // HEAD/the sibling directory — `project_worktree_defaults` is keyed
        // by the durable project id, not this row's own numeric id.
        let (default_base, default_location_override) = self
            .project_ids
            .get(&project_row_id)
            .and_then(|id| self.project_worktree_defaults.get(id))
            .cloned()
            .unwrap_or_default();
        let focus = cx.focus_handle().tab_stop(true);
        focus.focus(window, cx);
        self.prompt = Some(WorktreePrompt {
            project_row_id,
            project_name,
            repo_root,
            draft: String::new(),
            base_draft: String::new(),
            location_draft: String::new(),
            default_base,
            default_location_override,
            focused_field: WorktreePromptField::Branch,
            error: None,
            focus,
        });
        cx.notify();
    }

    /// Cancels the open prompt, if any.
    fn cancel_worktree_prompt(&mut self, cx: &mut Context<Self>) {
        if self.prompt.take().is_some() {
            cx.notify();
        }
    }

    /// Confirms the open prompt: creates the worktree on the background
    /// executor and inserts its row on success.
    fn confirm_worktree_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        let branch = prompt.draft.trim().to_string();
        if branch.is_empty() {
            // Re-open with the reason; the draft is kept for editing.
            self.prompt = Some(WorktreePrompt {
                error: Some("enter a branch name".to_string()),
                ..prompt
            });
            cx.notify();
            return;
        }

        let repo_root = prompt.repo_root.clone();
        let project_name = prompt.project_name.clone();
        let project_row_id = prompt.project_row_id;
        let project_id = self.project_ids.get(&project_row_id).cloned();
        // F-PRJ-17/F-CORE-DOM-02: an explicit base branch, when typed, wins
        // outright (threaded through to `create_worktree`'s `base`
        // argument); left blank, it falls back to the project's *pinned*
        // default (`WorktreeDefaults.resolveBase` in the Swift app) rather
        // than straight to `None` — git's own HEAD fallback only takes over
        // once neither is set.
        let base = {
            let trimmed = prompt.base_draft.trim();
            if !trimmed.is_empty() {
                Some(trimmed.to_string())
            } else {
                prompt.default_base.clone()
            }
        };
        // F-PRJ-18/F-CORE-DOM-02: same layering for the checkout location —
        // an explicit override typed here wins; blank falls back to the
        // project's pinned override (`WorktreeDefaults.resolveParentDirectory`)
        // before `resolve_parent_directory` reaches for the sibling
        // directory default.
        let location_override = {
            let trimmed = prompt.location_draft.trim();
            if !trimmed.is_empty() {
                Some(PathBuf::from(trimmed))
            } else {
                prompt.default_location_override.clone().map(PathBuf::from)
            }
        };
        // The worktree lives next to the project (or at the override
        // above), named `{project}-{branch}` — mirroring the Swift app.
        let path = derive_worktree_path(
            &resolve_parent_directory(&repo_root, location_override.as_deref()),
            &project_name,
            &branch,
        );

        let repo_root_for_task = repo_root.clone();
        let branch_for_task = branch.clone();
        let path_for_task = path.clone();
        let base_for_task = base.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    create_worktree(
                        &repo_root_for_task,
                        &branch_for_task,
                        &path_for_task,
                        base_for_task.as_deref(),
                    )
                })
                .await;
            this.update(cx, |sidebar, cx| match result {
                Ok(()) => {
                    sidebar.insert_worktree_row(project_row_id, &branch, path.clone(), cx);
                    if let Some(project_id) = project_id {
                        cx.emit(SidebarEvent::WorktreeCreated { project_id, path });
                    }
                }
                Err(error) => {
                    sidebar.notice = Some(error.to_string());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Inserts a worktree row for `branch` under the project, before its
    /// New Worktree row, and selects it.
    fn insert_worktree_row(
        &mut self,
        project_row_id: usize,
        branch: &str,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let project_index = self
            .rows
            .iter()
            .position(|row| row.id == project_row_id)
            .expect("project row still present");
        let insert_at = self.rows[project_index + 1..]
            .iter()
            .position(|row| row.kind == RowKind::Project)
            .map_or(self.rows.len(), |offset| project_index + 1 + offset);
        // Excludes tab rows: their ids live at `TAB_ROW_ID_OFFSET` and up
        // (see that constant's doc comment), a separate namespace from
        // hand- and index-assigned rows. Taking the max across both would
        // hand a brand-new worktree row an id inside the tab-row range as
        // soon as any tab was open.
        let id = self
            .rows
            .iter()
            .filter(|row| row.tab_id.is_none())
            .map(|row| row.id)
            .max()
            .unwrap_or(0)
            + 1;

        self.rows.insert(
            insert_at,
            SidebarRow {
                id,
                kind: RowKind::Worktree,
                depth: 1,
                title: branch.to_string(),
                selected: false,
                expanded: false,
                is_primary: false,
                agent_status: None,
                is_git: true,
                path: Some(path),
                tab_id: None,
                parked_tab: None,
                tab_kind: None,
                agent_icon: None,
                agent_brand: None,
                missing: false,
                comment: None,
                pills: Vec::new(),
                unread_count: 0,
            },
        );
        self.select_row(id, cx);
        self.notice = None;
    }

    /// The hover-x's closure menu: two removals — from disk, or from disk
    /// after deleting the remote branch — with the branch named in the
    /// heading (#372). Choosing opens the confirmation dialog
    /// (`request_remove_worktree`); a click outside dismisses without
    /// removing anything.
    fn open_worktree_close_menu(
        &mut self,
        row_id: usize,
        position: Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(branch) = self
            .rows
            .iter()
            .find(|row| row.id == row_id && row.kind == RowKind::Worktree && !row.is_primary)
            .filter(|_| !self.is_main_checkout(row_id))
            .map(Self::removal_branch)
        else {
            // #372: neither the primary nor git's main checkout is removable —
            // the hover-x is not drawn for them, so reaching here means a
            // stale row id.
            return;
        };
        self.worktree_close_menu.open(OpenWorktreeCloseMenu {
            row_id,
            branch,
            position,
            remote_tracking: RemoteTracking::Resolving,
        });
        self.context_menu.close();
        self.context_menu_focus.focus(window, cx);
        cx.notify();
        self.resolve_remote_tracking(row_id, cx, move |sidebar, tracking, cx| {
            if let Some(menu) = sidebar.worktree_close_menu.open_mut()
                && menu.row_id == row_id
            {
                menu.remote_tracking = tracking;
                cx.notify();
            }
        });
    }

    fn close_worktree_close_menu(&mut self, cx: &mut Context<Self>) {
        if self.worktree_close_menu.is_open() {
            self.worktree_close_menu.close();
            cx.notify();
        }
    }

    /// A choice in the closure menu: close the menu at once (a chosen
    /// command is a completed transition, as in `dispatch_context_action`)
    /// and ask for confirmation.
    fn choose_worktree_close(
        &mut self,
        with_remote_branch: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self.worktree_close_menu.get().cloned() else {
            return;
        };
        self.worktree_close_menu.close();
        cx.notify();
        let remote = if with_remote_branch {
            // The row is disabled until an upstream is known.
            let Some(upstream) = menu.remote_tracking.upstream().cloned() else {
                return;
            };
            Some(upstream)
        } else {
            None
        };
        self.request_remove_worktree(menu.row_id, remote, window, cx);
    }

    /// Every worktree removal — context-menu item or hover-x choice — passes
    /// through this dialog. It names the branch and says outright that
    /// uncommitted changes in the checkout are deleted with it: once
    /// confirmed, the removal is forced through (`sirio_git::remove_worktree`),
    /// so this is the one place the user is warned. Cancel is a full retreat.
    fn request_remove_worktree(
        &mut self,
        row_id: usize,
        remote: Option<UpstreamBranch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The worktree is named now, before the question: rows can move while it is up (a catalog
        // refresh, a `workspace.create`), so the answer acts on this path, never on `row_id`.
        let Some((branch, path)) = self
            .rows
            .iter()
            .find(|row| row.id == row_id && row.kind == RowKind::Worktree && !row.is_primary)
            .filter(|_| !self.is_main_checkout(row_id))
            .and_then(|row| row.path.clone().map(|path| (Self::removal_branch(row), path)))
        else {
            return;
        };
        let detail = match &remote {
            Some(upstream) => format!(
                "The checkout and its local branch will be deleted, and '{}' will be deleted \
                 on '{}'. Any uncommitted changes in the checkout will be lost.",
                upstream.branch, upstream.remote
            ),
            None => "The checkout and its local branch will be deleted. Any uncommitted \
                     changes in the checkout will be lost."
                .to_string(),
        };
        let receiver = window.prompt(
            PromptLevel::Warning,
            &format!("Remove worktree '{branch}'?"),
            Some(&detail),
            &["Remove", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |sidebar, cx| {
            if receiver.await.unwrap_or(1) == 0 {
                let _ = sidebar.update(cx, |sidebar, cx| {
                    // Gone while the question was up (removed behind the app's back): nothing
                    // is removed.
                    let Some(row_id) = sidebar.worktree_row_for(&path) else {
                        return;
                    };
                    if sidebar.host_continues_removal {
                        cx.emit(SidebarEvent::WorktreeRemovalRequested { remote, path });
                    } else {
                        sidebar.remove_worktree_row(row_id, remote, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// Looks up, off the render thread, whether the worktree row's branch
    /// tracks a remote branch, then hands the answer to `apply` on the
    /// sidebar — which decides whether the menu it was meant for is still
    /// the one open.
    fn resolve_remote_tracking(
        &mut self,
        row_id: usize,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, RemoteTracking, &mut Context<Self>) + 'static,
    ) {
        let Some(repo_root) = self.project_root(row_id) else {
            return;
        };
        let Some(branch) = self
            .rows
            .iter()
            .find(|row| row.id == row_id && row.kind == RowKind::Worktree)
            .map(Self::removal_branch)
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let tracking = cx
                .background_executor()
                .spawn(async move {
                    match upstream_of(&repo_root, &branch) {
                        Ok(Some(upstream)) => RemoteTracking::Tracks(upstream),
                        Ok(None) => RemoteTracking::Untracked,
                        Err(error) => {
                            eprintln!("[git] failed to read the upstream of '{branch}': {error}");
                            RemoteTracking::Untracked
                        }
                    }
                })
                .await;
            this.update(cx, |sidebar, cx| apply(sidebar, tracking, cx))
                .ok();
        })
        .detach();
    }

    /// The branch name the worktree removal flow asks about, looks up and hands git. A
    /// missing worktree's row used to carry "<branch> (missing)" as its title, so removing it
    /// asked about that name, found no upstream for it, and `git branch -D` refused it:
    /// removing a missing row has always kept its branch. The title is the plain branch now
    /// (the card draws the state itself), and this keeps that behaviour exactly; whether
    /// removing a missing row should delete its branch is a decision of its own, not a side
    /// effect of the one-line card.
    fn removal_branch(row: &SidebarRow) -> String {
        if row.missing {
            format!("{} (missing)", row.title)
        } else {
            row.title.clone()
        }
    }

    /// Removes a worktree on the background executor and drops its rows.
    /// With `remote`, its branch is deleted on that remote first (see
    /// `sirio_git::remove_worktree_and_remote_branch` for why that order).
    ///
    /// Only reached from `request_remove_worktree`, after the user has
    /// confirmed. The rows go and the host is told whether or not git
    /// succeeded: the user's decision was the worktree leaving the sidebar,
    /// and a failure (a locked checkout, a removal killed at its deadline)
    /// is logged rather than shown. The next catalog refresh restores
    /// whatever is genuinely still on disk.
    pub fn remove_worktree_row(
        &mut self,
        row_id: usize,
        remote: Option<UpstreamBranch>,
        cx: &mut Context<Self>,
    ) {
        let Some(repo_root) = self.project_root(row_id) else {
            return;
        };
        let Some((worktree_path, branch, is_primary)) = self
            .rows
            .iter()
            .find(|row| row.id == row_id)
            .and_then(|row| {
                row.path
                    .clone()
                    .map(|path| (path, Self::removal_branch(row), row.is_primary))
            })
        else {
            return;
        };
        // #372: defensive — the primary checkout, and git's main checkout
        // whatever the Primary marker says, must never reach
        // `git worktree remove`; see `open_worktree_close_menu`.
        if is_primary || self.is_main_checkout(row_id) {
            return;
        }
        let project_id = self
            .enclosing_project_index(row_id)
            .and_then(|index| self.project_ids.get(&self.rows[index].id).cloned());

        let repo_root_for_task = repo_root.clone();
        let worktree_path_for_task = worktree_path.clone();
        let branch_for_task = branch.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match remote {
                        Some(upstream) => remove_worktree_and_remote_branch(
                            &repo_root_for_task,
                            &worktree_path_for_task,
                            &branch_for_task,
                            &upstream,
                        ),
                        None => remove_worktree(
                            &repo_root_for_task,
                            &worktree_path_for_task,
                            &branch_for_task,
                        ),
                    }
                })
                .await;
            this.update(cx, |sidebar, cx| {
                if let Err(error) = result {
                    eprintln!(
                        "[git] failed to remove worktree '{branch}' at {}: {error}",
                        worktree_path.display()
                    );
                }
                sidebar.drop_worktree_rows(row_id);
                if let Some(project_id) = project_id {
                    cx.emit(SidebarEvent::WorktreeRemoved {
                        project_id,
                        path: worktree_path,
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Drops a worktree row and its tab rows from the tree.
    fn drop_worktree_rows(&mut self, row_id: usize) {
        let Some(index) = self.rows.iter().position(|row| row.id == row_id) else {
            return;
        };
        self.rows.remove(index);
        self.notice = None;
    }

    // ------------------------------------------------------------------
    // The branch-name prompt
    // ------------------------------------------------------------------

    fn on_prompt_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.field_blink.wake();
        match event.keystroke.key.as_str() {
            "enter" | "return" => self.confirm_worktree_prompt(cx),
            "escape" => self.cancel_worktree_prompt(cx),
            "tab" => {
                if let Some(prompt) = self.prompt.as_mut() {
                    prompt.focused_field = match prompt.focused_field {
                        WorktreePromptField::Branch => WorktreePromptField::Base,
                        WorktreePromptField::Base => WorktreePromptField::Location,
                        WorktreePromptField::Location => WorktreePromptField::Branch,
                    };
                }
                cx.notify();
            }
            "backspace" | "delete" => {
                if let Some(prompt) = self.prompt.as_mut() {
                    prompt.focused_draft_mut().pop();
                }
                cx.notify();
            }
            _ => {
                if let Some(character) = event.keystroke.key_char.as_deref()
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.control
                    && character != "\n"
                {
                    if let Some(prompt) = self.prompt.as_mut() {
                        prompt.focused_draft_mut().push_str(character);
                    }
                    cx.notify();
                }
            }
        }
    }

    /// The one place that decides whether a row answers the filter. Title,
    /// annotation and the names of the agents parked in it: a user typing
    /// "codex" is looking for where Codex is running, not for a worktree
    /// that happens to be spelled that way, and a user typing their own
    /// `worktree.set` annotation is looking for the note they left.
    pub(crate) fn row_matches(row: &SidebarRow, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let matches = |text: &str| text.to_lowercase().contains(query);
        matches(&Self::branch_text(row))
            || row.comment.as_deref().is_some_and(matches)
            || row
                .pills
                .iter()
                .any(|pill| matches(&pill.title) || matches(Self::icon_selector_name(pill.icon)))
    }

    /// How many worktrees a project's header counts.
    ///
    /// It used to count the rows that were *visible*, which was the same
    /// number for as long as a project could not really fold (see
    /// `visible_rows`). Now that folding works, that spelling would make a
    /// folded header read "sirio 0" over an empty section — throwing away
    /// the one number worth having while a project is folded, which is how
    /// much is hidden under it. The count comes from the model instead,
    /// narrowed to what the filter matches when there is one, so a search
    /// still counts its hits.
    fn worktree_count(&self, project_id: usize) -> usize {
        let query = self.filter.trim().to_lowercase();
        self.rows
            .iter()
            .skip_while(|row| !(row.id == project_id && row.kind == RowKind::Project))
            .skip(1)
            .take_while(|row| row.kind != RowKind::Project)
            .filter(|row| row.kind == RowKind::Worktree && Self::row_matches(row, &query))
            .count()
    }

    /// Whether something should keep the hover card shut: a drag, any popup,
    /// a form or prompt, a narrow sidebar, or the list being folded away.
    fn hover_card_blocked(&self, cx: &App) -> bool {
        cx.has_active_drag()
            || self.context_menu.get().is_some()
            || self.worktree_close_menu.get().is_some()
            || self.add_project_menu.get().is_some()
            || self.view_menu.get().is_some()
            || self.bell_menu.get().is_some()
            || self.new_chat_menu.get().is_some()
            || self.project_form.is_some()
            || self.prompt.is_some()
            || self.prompt_open
            || self.panel_width < hover_card::MIN_SIDEBAR_WIDTH
            || self.view != SidebarView::Projects
            || self.list_hidden()
    }

    /// The pointer entered or left a worktree card.
    fn hover_card_hover(
        &mut self,
        row_id: usize,
        bounds: Option<Bounds<Pixels>>,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        if !hovered {
            self.hover_card.leave(row_id, cx);
        } else if let Some(bounds) = bounds
            && !self.hover_card_blocked(cx)
        {
            self.hover_card.scroll_y = self.list_scroll.offset().y;
            self.hover_card.hover(row_id, bounds, cx);
        }
    }

    /// The pointer entered or left the open hover card.
    fn hover_card_pointer(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.hover_card.keep();
        } else {
            self.hover_card.leave_card(cx);
        }
    }

    /// The open hover card, or `None` when it is not open or must close: the
    /// list scrolled, or its worktree left the visible rows.
    fn hover_card_element(
        &mut self,
        rows: &[SidebarRow],
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let row_id = self.hover_card.row_id?;
        let row = rows.iter().find(|row| row.id == row_id && row.kind == RowKind::Worktree);
        let stale = row.is_none()
            || self.hover_card_blocked(cx)
            || self.list_scroll.offset().y != self.hover_card.scroll_y;
        let (Some(row), false) = (row, stale) else {
            self.hover_card.dismiss();
            return None;
        };
        if !self.hover_card.shown {
            return None;
        }
        let row_bounds = self.hover_card.row_bounds?;
        let sidebar_right = self.sidebar_bounds.get()?.right() + px(hover_card::PANEL_BORDER);
        // A window too narrow to hold the card beside the sidebar would put it
        // over the row's own star and cross and eat their clicks: no card.
        if !hover_card::fits(sidebar_right, window.viewport_size().width) {
            self.hover_card.dismiss();
            return None;
        }
        let project_name = self
            .rows
            .iter()
            .take_while(|candidate| candidate.id != row_id)
            .filter(|candidate| candidate.kind == RowKind::Project)
            .last()
            .map(|project| project.title.clone())
            .unwrap_or_default();
        let origin = hover_card::card_origin(row_bounds, sidebar_right);
        let card = hover_card::render_card(
            row,
            &project_name,
            &row.pills,
            self.hover_card.opened_at_ms,
            theme,
        );
        let entity = cx.entity();
        let body = div()
            .id("sidebar-hover-card")
            .debug_selector(|| "sidebar-hover-card".to_owned())
            .child(probe_canvas(&self.probe.hover_card))
            .occlude()
            .on_hover(move |hovered, _, cx| {
                entity.update(cx, |sidebar, cx| sidebar.hover_card_pointer(*hovered, cx));
            })
            .child(card);
        let placed = gpui::anchored()
            .anchor(gpui::Anchor::TopLeft)
            .snap_to_window()
            .position(origin)
            .child(body);
        Some(ely_gpui_component::primitives::raise("sidebar-hover-card-layer", placed).into_any_element())
    }

    fn visible_rows(&self) -> Vec<SidebarRow> {
        let query = self.filter.trim().to_lowercase();
        let searching = !query.is_empty();
        let mut filtered = Vec::new();
        let mut project_index = 0;
        while project_index < self.rows.len() {
            let project = &self.rows[project_index];
            if project.kind != RowKind::Project {
                project_index += 1;
                continue;
            }
            let next_project = self.rows[project_index + 1..]
                .iter()
                .position(|row| row.kind == RowKind::Project)
                .map_or(self.rows.len(), |offset| project_index + 1 + offset);
            let section = &self.rows[project_index + 1..next_project];
            let project_matches = Self::row_matches(project, &query);
            let section_matches = section.iter().any(|row| Self::row_matches(row, &query));

            if project_matches || section_matches {
                // A folded project that the filter opens draws its rows, and a badge
                // counting rows that are on screen would count them twice.
                let rows_hidden = !project.expanded && !(searching && section_matches);
                let mut project_row = project.clone();
                if !project.expanded {
                    project_row.agent_status = Self::collapsed_project_status(section);
                }
                if rows_hidden {
                    project_row.unread_count = Self::unread_pills(section);
                }
                filtered.push(project_row);
                // A collapsed project opens itself when the filter reaches
                // one of its worktrees — but only when there *is* a filter.
                // `row_matches` answers `true` for an empty query, so
                // `section_matches` was unconditionally true while the
                // search field was blank, and this clause then held every
                // project open no matter what `expanded` said. Collapsing a
                // project did nothing whatsoever: not from the header
                // click, not from the context menu, not from the keyboard.
                // The defect was invisible because nothing on the header
                // announced that a project could be folded at all; adding
                // the disclosure chevron is what surfaced it.
                if project.expanded || (searching && section_matches) {
                    filtered.extend(
                        section
                            .iter()
                            .filter(|row| {
                                row.kind == RowKind::Worktree
                                    && (project_matches || Self::row_matches(row, &query))
                            })
                            .cloned(),
                    );
                }
            }
            project_index = next_project;
        }
        filtered
    }

    /// How many unread pills a project's worktree rows hold between them.
    fn unread_pills(children: &[SidebarRow]) -> usize {
        children
            .iter()
            .filter(|row| row.kind == RowKind::Worktree)
            .flat_map(|row| row.pills.iter())
            .filter(|pill| pill.unread)
            .count()
    }

    /// Each project header as the tree draws it: its name, whether its section is
    /// open, and the unread count its folded header's badge is drawn from
    /// (`visible_rows` fills it for a folded section only). What the control
    /// socket's attention read reports as `projects`.
    pub fn project_marks(&self) -> Vec<(String, bool, usize)> {
        self.visible_rows()
            .into_iter()
            .filter(|row| row.kind == RowKind::Project)
            .map(|row| (row.title, row.expanded, row.unread_count))
            .collect()
    }

    /// Each worktree row's checkout path with the number of its pills that are
    /// unread, in tree order. What the control socket's attention read reports
    /// as `rows`: the sidebar's own answer, not the host's.
    pub fn unread_marks(&self) -> Vec<(PathBuf, usize)> {
        self.rows
            .iter()
            .filter(|row| row.kind == RowKind::Worktree)
            .filter_map(|row| {
                let path = row.path.clone()?;
                Some((path, row.pills.iter().filter(|pill| pill.unread).count()))
            })
            .collect()
    }

    /// F-SID-06: a collapsed project hides its worktree rows, so the status
    /// dot they'd otherwise show has nowhere to draw. This picks the single
    /// most urgent status among a project's worktree children so the
    /// collapsed project row can badge it instead — the same "a glyph only
    /// appears for a notable status" rule `render_row` already applies to
    /// an expanded worktree row, just aggregated up one level.
    ///
    /// Only statuses that would actually draw something are candidates:
    /// `Idle` draws nothing (`RowStatusGlyph::for_status`), so aggregating it
    /// would let an idle worktree hide a finished sibling behind a row with
    /// no glyph on it at all.
    fn collapsed_project_status(children: &[SidebarRow]) -> Option<ActivityStatus> {
        fn urgency(status: ActivityStatus) -> u8 {
            match status {
                ActivityStatus::Idle => 0,
                ActivityStatus::Done => 1,
                ActivityStatus::Running => 2,
                ActivityStatus::NeedsInput => 3,
                ActivityStatus::Error => 4,
            }
        }
        children
            .iter()
            .filter(|row| row.kind == RowKind::Worktree)
            .filter_map(|row| row.agent_status)
            .filter(|status| urgency(*status) > 0)
            .max_by_key(|status| urgency(*status))
    }

    fn context_action_selector(action: SidebarContextAction) -> &'static str {
        match action {
            SidebarContextAction::ProjectSettings => "project-settings",
            SidebarContextAction::RefreshProject => "refresh-project",
            SidebarContextAction::InitializeGit => "initialize-git",
            SidebarContextAction::RevealInFileManager => "reveal-in-file-manager",
            SidebarContextAction::RemoveProject => "remove-project",
            SidebarContextAction::SetPrimary => "set-primary",
            SidebarContextAction::UnsetPrimary => "unset-primary",
            SidebarContextAction::RemoveWorktree => "remove-worktree-context",
            SidebarContextAction::RemoveWorktreeAndRemoteBranch => {
                "remove-worktree-and-remote-context"
            }
            SidebarContextAction::NewTab(NewTabAction::NewTerminal) => "new-terminal",
            SidebarContextAction::NewTab(NewTabAction::NewChat) => "new-chat",
            SidebarContextAction::NewTab(NewTabAction::NewChanges)
            | SidebarContextAction::NewTab(NewTabAction::NewBrowser) => "unsupported",
            SidebarContextAction::NewChatAgent(_) => "new-chat-agent",
            SidebarContextAction::OpenAgentSettings => "open-agent-settings",
        }
    }

    /// One text field in the New Worktree prompt: branch, base branch
    /// (F-PRJ-17), or checkout location (F-PRJ-18). The focused field draws
    /// the selection-ring border the single branch field used to own alone;
    /// unfocused fields fall back to a hairline. Both Tab (`on_prompt_key`)
    /// and a direct click switch which field keystrokes target — Tab alone
    /// is not trusted here because GPUI's own tab-stop focus traversal
    /// (every field's `focus` handle is `tab_stop(true)`, matching the
    /// convention `chat.rs`'s composer already flags as host-dependent) can
    /// consume the keypress before `on_prompt_key` ever sees it, stranding
    /// the prompt with no live field at all.
    fn render_worktree_prompt_field(
        id: &'static str,
        placeholder: &str,
        value: &str,
        field: WorktreePromptField,
        focused: bool,
        caret_shown: bool,
        entity: &gpui::Entity<Self>,
        theme: Theme,
    ) -> impl IntoElement {
        let click_entity = entity.clone();
        // The bar exists only while focused; where it goes depends on what
        // the field shows, so it is built once and moved into that slot.
        let bar = focused.then(|| {
            div()
                .flex_shrink_0()
                .debug_selector(move || format!("{id}-caret"))
                .child(caret::bar(px(14.0), theme.ely.fg, caret_shown))
                .into_any_element()
        });
        // The text-field convention: an empty field keeps its hint,
        // focused or not, and the bar stands at the hint's start — offset 0
        // of the empty value — never after it, which read "branch name|" as
        // if the hint had been typed. A value has the bar after its last
        // character.
        let (text, trailing_bar) = if value.is_empty() {
            (
                caret::field_placeholder(
                    div()
                        .debug_selector(move || format!("{id}-placeholder"))
                        .child(placeholder.to_owned()),
                    bar,
                ),
                None,
            )
        } else {
            (
                caret::field_value(
                    div()
                        .debug_selector(move || format!("{id}-run"))
                        .child(value.to_owned()),
                ),
                bar,
            )
        };
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .w_full()
            .h(px(26.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .rounded(theme.radii.control)
            .bg(theme.ely.sunken)
            .border_1()
            .border_color(if focused { theme.sirio.ring } else { theme.ely.border })
            .cursor(gpui::CursorStyle::IBeam)
            .text_size(theme.typography.footnote)
            .text_color(if value.is_empty() {
                theme.ely.fg_subtle
            } else {
                theme.ely.fg
            })
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                click_entity.update(cx, |sidebar, cx| {
                    if let Some(prompt) = sidebar.prompt.as_mut() {
                        prompt.focused_field = field;
                        prompt.focus.focus(window, cx);
                    }
                    cx.notify();
                });
            })
            // #208: the text is clipped rather than laying out at its
            // natural width and spilling past the field's own border. It must shrink *without* growing -- `flex_1` here
            // would stretch a short value to the full width and push the
            // end-of-text caret below to the far right, which is the one
            // thing this row's geometry means.
            //
            // These placeholders are not fixed strings: a pinned location
            // interpolates a filesystem path into
            // "optional -- defaults to the pinned location ({location})",
            // so the overflow is bounded only by how deep the path is.
            //
            // Which end gets clipped depends on what the text is: a value
            // scrolls so its tail stays under the caret (`field_value`), a
            // placeholder keeps its start, the words that say what the
            // field is for (`field_placeholder`).
            //
            // The placeholder is its own element, as in the Filter field:
            // its absence is the renderer's unambiguous representation of
            // a non-empty field.
            .overflow_hidden()
            .child(
                text.id("worktree-prompt-field-text")
                    .debug_selector(move || format!("{id}-text")),
            )
            // End-of-text insertion caret; these compact single-line fields
            // always append. `caret_shown` already folds in the field being
            // focused and the blink phase. The wrapper never shrinks, so the
            // bar keeps its width when the value overflows the field.
            .children(trailing_bar)
    }

    fn render_context_menu(
        popup: &Popup<OpenContextMenu>,
        chat_agents: Vec<(&'static str, &'static str)>,
        entity: gpui::Entity<Self>,
        theme: Theme,
        cx: &App,
    ) -> impl IntoElement {
        let menu = popup.get().expect("mounted context menu").clone();
        let remote_tracking = menu.remote_tracking.clone();
        let chat_picker_open = menu.chat_picker_open;
        let is_main = menu.is_main;
        let target = menu.target;
        let position = menu.position;
        // The hover-x's closure menu is 280px for the same pair of removals;
        // at 240 "Remove Worktree and Remote Branch" did not fit.
        let mut card = menu_card("sidebar-context-menu", cx)
            .debug_selector(|| "sidebar-context-menu".to_owned())
            .text_size(theme.typography.ui_size)
            .w(px(280.0));

        for item in Self::context_menu_items(&target, &remote_tracking) {
            let selector = format!(
                "sidebar-context-item-{}",
                Self::context_action_selector(item.action)
            );
            let removes = matches!(
                item.action,
                SidebarContextAction::RemoveWorktree
                    | SidebarContextAction::RemoveWorktreeAndRemoteBranch
            );
            let enabled = item.enabled && !(is_main && removes);
            let action = item.action;
            let item_target = target.clone();
            let item_entity = entity.clone();
            let mut row = menu_row(selector.clone(), false, !enabled, cx)
                .debug_selector(move || selector.clone())
                .w_full()
                .text_size(theme.typography.ui_size)
                .justify_between();
            let is_new_chat = action == SidebarContextAction::NewTab(NewTabAction::NewChat);
            if enabled && is_new_chat {
                row = row.on_click(move |_, _, cx| {
                    item_entity.update(cx, |sidebar, cx| sidebar.toggle_context_chat_picker(cx));
                });
            } else if enabled {
                row = row.on_click(move |_, window, cx| {
                    item_entity.update(cx, |sidebar, cx| {
                        sidebar.dispatch_context_action(item_target.clone(), action, window, cx)
                    });
                });
            }
            // The disabled reason is not rendered here: it did not fit
            // beside the label in this card. The command palette still
            // shows it.
            row = row.child(menu_label(item.label));
            if is_new_chat {
                row = row.child(
                    IconElement::new(
                        if chat_picker_open {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        IconSize::XSmall,
                    )
                    .text_color(theme.ely.fg_subtle),
                );
            }
            card = card.child(row);
            if is_new_chat && chat_picker_open {
                card = card.child(Self::render_context_chat_agents(
                    &target,
                    &chat_agents,
                    entity.clone(),
                    theme,
                    cx,
                ));
            }
        }
        // F-SID-15: Ely's layer is raised over the page at priority 1, so
        // later sidebar siblings cannot paint over the menu or intercept its
        // rows. Dismissal stays on the card because the layer leaves that
        // listener to the caller.
        let card = card.on_mouse_down_out(move |_, _, cx| {
            entity.update(cx, |sidebar, cx| sidebar.close_context_menu(cx));
        });
        layer("sidebar-context-menu-layer", Hang::At(position), card, cx)
    }

    /// The agents New Chat expands into, indented under it as the + menu
    /// draws its own, then the route to another agent. With no agent able
    /// to launch a chat, only that route, saying why.
    fn render_context_chat_agents(
        target: &SidebarContextTarget,
        agents: &[(&'static str, &'static str)],
        entity: gpui::Entity<Self>,
        theme: Theme,
        cx: &App,
    ) -> impl IntoElement {
        let on_choose = |action: SidebarContextAction| {
            let entity = entity.clone();
            let target = target.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                entity.update(cx, |sidebar, cx| {
                    sidebar.dispatch_context_action(target.clone(), action, window, cx)
                });
            }
        };
        let mut list = div()
            .id("sidebar-context-chat-agents")
            .w_full()
            .pl(theme.spacing.titlebar_control_spacing)
            .flex()
            .flex_col();
        if agents.is_empty() {
            return list.child(
                menu_row("sidebar-context-chat-empty", false, false, cx)
                    .debug_selector(|| "sidebar-context-chat-empty".to_owned())
                    .w_full()
                    // Two lines, so not the one-line height of the frame.
                    .h_auto()
                    .py_1p5()
                    .flex_col()
                    .items_start()
                    .gap(theme.spacing.titlebar_control_spacing)
                    .text_size(theme.typography.ui_size)
                    .text_color(theme.ely.fg_subtle)
                    .on_click(on_choose(SidebarContextAction::OpenAgentSettings))
                    .child("Other agents…")
                    .child(
                        div()
                            .text_size(theme.typography.caption2)
                            .child("No supported agent found on PATH"),
                    ),
            );
        }
        for &(id, display_name) in agents {
            list = list.child(
                chat_agent_row(
                    id,
                    display_name,
                    format!("sidebar-context-chat-agent-{id}"),
                    theme,
                    cx,
                )
                .text_size(theme.typography.ui_size)
                .on_click(on_choose(SidebarContextAction::NewChatAgent(id))),
            );
        }
        list.child(
            menu_row("sidebar-context-chat-other-agents", false, false, cx)
                .debug_selector(|| "sidebar-context-chat-other-agents".to_owned())
                .text_size(theme.typography.ui_size)
                .w_full()
                .text_color(theme.ely.fg_subtle)
                .on_click(on_choose(SidebarContextAction::OpenAgentSettings))
                .child(menu_label("Other agents…")),
        )
    }

    /// The 40 px header: the title that opens the view menu.
    fn render_header(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let view = self.view;
        let entity = cx.entity();
        let menu = self
            .view_menu
            .get()
            .map(|_| Self::render_view_menu(entity, view, *theme, cx).into_any_element());
        div()
            .debug_selector(|| "sidebar-header".to_owned())
            .relative()
            .flex_none()
            .h(px(40.0))
            .w_full()
            .px(px(12.0))
            .flex()
            .items_center()
            .child(
                div()
                    .id("sidebar-title")
                    .debug_selector(|| "sidebar-title".to_owned())
                    .child(probe_canvas(&self.probe.title))
                    .h(px(28.0))
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .rounded(theme.radii.control)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.ely.hover))
                    .text_size(theme.typography.scaled(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.ely.fg)
                    .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, _| {
                        if event.button == MouseButton::Left {
                            this.view_menu.note_trigger_press();
                        }
                    }))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_view_menu(cx)))
                    .child("Sirio")
                    .child(
                        div()
                            .debug_selector(|| "sidebar-title-chevron".to_owned())
                            .flex()
                            .flex_none()
                            .child(
                                EIcon::new(IconName::ChevronDown)
                                    .size(EIconSize::Sm)
                                    .color(theme.ely.fg_subtle),
                            ),
                    ),
            )
            .when_some(menu, |this, menu| this.child(menu))
            .child(div().flex_1())
            .child(self.render_bell(theme, window.viewport_size().height, cx))
            .child(
                div()
                    .id("sidebar-search")
                    .debug_selector(|| "sidebar-search".to_owned())
                    .child(probe_canvas(&self.probe.search))
                    .flex_none()
                    .child(
                        EIconButton::new("sidebar-search-button", IconName::Search)
                            .size(EControlSize::Sm)
                            .tooltip("Search")
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_filter(window, cx))),
                    ),
            )
            .into_any_element()
    }

    /// The 31 px New Chat row under the header: opens the agents that can
    /// launch a chat in the current worktree. Without a current worktree it
    /// is muted, opens nothing and says why in its tooltip.
    fn render_new_chat(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let enabled = self.new_chat_target().is_some();
        let menu = match self.new_chat_menu.get() {
            Some(target) => {
                let outside = cx.entity();
                let card = menu_card("sidebar-new-chat-menu", cx)
                    .debug_selector(|| "sidebar-new-chat-menu".to_owned())
                    .w(px(240.0))
                    .text_size(theme.typography.ui_size)
                    .on_mouse_down_out(move |_, _, cx| {
                        outside.update(cx, |sidebar, cx| sidebar.close_new_chat_menu(cx));
                    })
                    .child(Self::render_context_chat_agents(
                        target,
                        &self.chat_agents(),
                        cx.entity(),
                        *theme,
                        cx,
                    ));
                Some(hang_below(
                    "sidebar-new-chat-menu-layer",
                    HANG_GAP,
                    card,
                    cx,
                ))
            }
            None => None,
        };
        let color = if enabled { theme.ely.fg } else { theme.ely.fg_muted };
        div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(31.0))
            .px(px(8.0))
            .child(
                div()
                    .id("sidebar-new-chat")
                    .debug_selector(|| "sidebar-new-chat".to_owned())
                    .child(probe_canvas(&self.probe.new_chat))
                    .size_full()
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .rounded(theme.radii.control)
                    .text_size(theme.typography.scaled(13.0))
                    .text_color(color)
                    .when(enabled, |row| {
                        row.cursor_pointer()
                            .hover(|style| style.bg(theme.ely.hover))
                            .capture_any_mouse_down(cx.listener(
                                |this, event: &MouseDownEvent, _, _| {
                                    if event.button == MouseButton::Left {
                                        this.new_chat_menu.note_trigger_press();
                                    }
                                },
                            ))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_new_chat_menu(cx)))
                    })
                    .when(!enabled, |row| {
                        row.tooltip(crate::controls::tooltip("Select a worktree first"))
                    })
                    .child(EIcon::new(IconName::SquarePen).size(EIconSize::Sm).color(color))
                    .child(div().when(!enabled, |label| {
                        label.debug_selector(|| "sidebar-new-chat-disabled".to_owned())
                    }).child("New Chat")),
            )
            .when_some(menu, |this, menu| this.child(menu))
            .into_any_element()
    }

    /// The bell: a ghost icon button wearing a dot for the most severe thing
    /// that wants the user, and the list of those sessions under it.
    fn render_bell(&self, theme: &Theme, window_height: Pixels, cx: &mut Context<Self>) -> gpui::AnyElement {
        let open = sessions::session_list(&self.rows, &[], "").open;
        let entries = sessions::bell_entries(&open);
        let signal = sessions::bell_signal(&open);
        let button = EIconButton::new("sidebar-bell-button", IconName::Bell)
            .size(EControlSize::Sm)
            .tooltip("Notifications")
            .on_click(cx.listener(|this, _, _, cx| this.toggle_bell_menu(cx)));
        let dot = signal.map(|reason| {
            let (tone, selector) = match reason {
                sessions::BellReason::Error => (Tone::Danger, "sidebar-bell-dot-error"),
                sessions::BellReason::NeedsInput => {
                    (Tone::Warning, "sidebar-bell-dot-needs-input")
                }
                sessions::BellReason::Unread => (Tone::Info, "sidebar-bell-dot-unread"),
            };
            div()
                .debug_selector(|| selector.to_owned())
                .absolute()
                .top(px(2.0))
                .right(px(2.0))
                .child(DotBadge::new().tone(tone))
        });
        let menu = self.bell_menu.get().map(|_| {
            let rows = entries
                .iter()
                .map(|(reason, row)| (*reason, (*row).clone()))
                .collect::<Vec<_>>();
            Self::render_bell_menu(
                &self.probe.bell_menu,
                cx.entity(),
                rows,
                self.bell_opened_at_ms,
                (window_height - self.bell_bottom.get() - HANG_GAP - BELL_MENU_MARGIN)
                    .max(px(120.0)),
                *theme,
                cx,
            )
            .into_any_element()
        });
        div()
            .id("sidebar-bell")
            .debug_selector(|| "sidebar-bell".to_owned())
            .child(probe_canvas(&self.probe.bell))
            .relative()
            .flex_none()
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, _| {
                if event.button == MouseButton::Left {
                    this.bell_menu.note_trigger_press();
                }
            }))
            // The icon button prevents the default of its mouse-down, so it
            // never takes focus: without this, focus would stay in whatever
            // held it (a terminal running an agent) and Escape, which the
            // root's capture only sees along the sidebar's own dispatch path,
            // would reach that instead of closing the popover.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.context_menu_focus.focus(window, cx)),
            )
            .child(button)
            .child({
                let bottom = self.bell_bottom.clone();
                gpui::canvas(move |bounds, _, _| bottom.set(bounds.bottom()), |_, _, _, _| {})
                    .absolute()
                    .size_full()
            })
            .when_some(dot, |this, dot| this.child(dot))
            .when_some(menu, |this, menu| this.child(menu))
            .into_any_element()
    }

    fn render_bell_menu(
        bell_menu_probe: &ProbeCell,
        entity: gpui::Entity<Self>,
        entries: Vec<(sessions::BellReason, sessions::SessionRow)>,
        opened_at_ms: i64,
        max_height: Pixels,
        theme: Theme,
        cx: &App,
    ) -> impl IntoElement {
        let outside = entity.clone();
        let mut card = menu_card("sidebar-bell-menu", cx)
            .debug_selector(|| "sidebar-bell-menu".to_owned())
            .child(probe_canvas(bell_menu_probe))
            .w(px(280.0))
            .max_h(max_height)
            .overflow_y_scroll()
            .text_size(theme.typography.ui_size)
            .on_mouse_down_out(move |_, _, cx| {
                outside.update(cx, |sidebar, cx| sidebar.close_bell_menu(cx));
            });
        if entries.is_empty() {
            let label = "Nothing needs you";
            card = card.child(
                div()
                    .debug_selector(move || format!("sidebar-bell-empty:{label}"))
                    .px(px(8.0))
                    .py(px(8.0))
                    .text_color(theme.ely.fg_muted)
                    .child(label),
            );
        }
        for (index, (reason, row)) in entries.into_iter().enumerate() {
            let selector = format!("sidebar-bell-entry-{index}");
            let event_row = row.clone();
            let click_entity = entity.clone();
            let reason_color = match reason {
                sessions::BellReason::Error => theme.ely.danger,
                sessions::BellReason::NeedsInput => theme.ely.warning,
                sessions::BellReason::Unread => theme.ely.info,
            };
            let place = format!("{} \u{b7} {}", row.project, row.branch);
            let age = row.at.map(|at| sessions::relative_time(opened_at_ms, at));
            card = card.child(
                menu_row(gpui::SharedString::from(selector.clone()), false, false, cx)
                    .debug_selector(move || selector.clone())
                    .w_full()
                    .h_auto()
                    .py(px(5.0))
                    .flex_col()
                    .items_start()
                    .gap(px(1.0))
                    .on_click(move |_, _, cx| {
                        let target = event_row.target.clone();
                        click_entity.update(cx, |sidebar, cx| {
                            sidebar.close_bell_menu(cx);
                            cx.emit(session_event(target));
                        })
                    })
                    .child(menu_label(row.title.clone()).flex_none().w_full())
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .gap(px(6.0))
                            .text_size(theme.typography.scaled(11.0))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(reason_color)
                                    .child(reason.label()),
                            )
                            .child(
                                menu_label(place).text_color(theme.ely.fg_subtle),
                            )
                            .when_some(age, |this, age| {
                                this.child(
                                    div()
                                        .flex_none()
                                        .text_color(theme.ely.fg_subtle)
                                        .child(age),
                                )
                            }),
                    ),
            );
        }
        hang_below_end("sidebar-bell-menu-layer", HANG_GAP, card, cx)
    }

    fn render_view_menu(
        entity: gpui::Entity<Self>,
        current: SidebarView,
        theme: Theme,
        cx: &App,
    ) -> impl IntoElement {
        let outside = entity.clone();
        let item = |view: SidebarView, label: &'static str, selector: &'static str, check: &'static str| {
            let entity = entity.clone();
            menu_row(selector, false, false, cx)
                .debug_selector(|| selector.to_owned())
                .w_full()
                .gap(px(8.0))
                .text_size(theme.typography.ui_size)
                .on_click(move |_, window, cx| {
                    entity.update(cx, |sidebar, cx| sidebar.choose_view(view, window, cx))
                })
                .child(menu_label(label))
                .when(view == current, |row| {
                    row.child(
                        div()
                            .debug_selector(|| check.to_owned())
                            .flex()
                            .flex_none()
                            .child(
                                EIcon::new(IconName::Check)
                                    .size(EIconSize::Sm)
                                    .color(theme.ely.fg),
                            ),
                    )
                })
        };
        let card = menu_card("sidebar-view-menu", cx)
            .debug_selector(|| "sidebar-view-menu".to_owned())
            .w(px(190.0))
            .child(item(
                SidebarView::Projects,
                "Projects",
                "sidebar-view-menu-projects",
                "sidebar-view-menu-check-projects",
            ))
            .child(item(
                SidebarView::Sessions,
                "Sessions",
                "sidebar-view-menu-sessions",
                "sidebar-view-menu-check-sessions",
            ))
            .on_mouse_down_out(move |_, _, cx| {
                outside.update(cx, |sidebar, cx| sidebar.close_view_menu(cx));
            });
        hang_below("sidebar-view-menu-layer", HANG_GAP, card, cx)
    }

    fn render_add_project_menu(
        entity: gpui::Entity<Self>,
        theme: Theme,
        cx: &App,
    ) -> impl IntoElement {
        let open_entity = entity.clone();
        let clone_entity = entity.clone();
        let create_entity = entity.clone();
        let card = menu_card("add-project-menu", cx)
            .debug_selector(|| "add-project-menu".to_owned())
            .text_size(theme.typography.ui_size)
            .w(px(190.0))
            .child(Self::render_add_project_item(
                entity.clone(),
                "Open Project…",
                "add-project-open",
                theme,
                cx,
                move |_, window, cx| {
                    open_entity.update(cx, |sidebar, cx| sidebar.start_open_project(window, cx))
                },
            ))
            .child(Self::render_add_project_item(
                entity.clone(),
                "Clone Repository…",
                "add-project-clone",
                theme,
                cx,
                move |_, _, cx| {
                    clone_entity.update(cx, |sidebar, cx| sidebar.start_clone_project(cx))
                },
            ))
            .child(Self::render_add_project_item(
                entity.clone(),
                "Create Project…",
                "add-project-create",
                theme,
                cx,
                move |_, _, cx| {
                    create_entity.update(cx, |sidebar, cx| sidebar.start_create_project(cx))
                },
            ))
            .on_mouse_down_out(move |_, _, cx| {
                entity.update(cx, |sidebar, cx| sidebar.close_add_project_menu(cx));
            });
        hang_below("add-project-menu-layer", HANG_GAP, card, cx)
    }

    fn render_add_project_item(
        entity: gpui::Entity<Self>,
        label: &'static str,
        selector: &'static str,
        theme: Theme,
        cx: &App,
        action: impl Fn(gpui::Entity<Self>, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        menu_row(selector, false, false, cx)
            .debug_selector(|| selector.to_owned())
            .w_full()
            .text_size(theme.typography.ui_size)
            .on_click(move |_, window, cx| action(entity.clone(), window, cx))
            .child(menu_label(label))
    }

    fn render_worktree_close_menu(
        popup: &Popup<OpenWorktreeCloseMenu>,
        entity: gpui::Entity<Self>,
        theme: Theme,
        cx: &App,
    ) -> impl IntoElement {
        let menu = popup.get().expect("mounted closure menu").clone();
        let remote_reason = menu.remote_tracking.disabled_reason();
        let disk_entity = entity.clone();
        let remote_entity = entity.clone();

        let disk_row = menu_row("worktree-close-item-remove-disk", false, false, cx)
            .debug_selector(|| "worktree-close-item-remove-disk".to_owned())
            .text_size(theme.typography.ui_size)
            .w_full()
            .on_click(move |_, window, cx| {
                disk_entity.update(cx, |sidebar, cx| {
                    sidebar.choose_worktree_close(false, window, cx)
                });
            })
            .child(menu_label("Remove from disk"));

        let mut remote_row = menu_row(
            "worktree-close-item-remove-remote-and-disk",
            false,
            remote_reason.is_some(),
            cx,
        )
        .debug_selector(|| "worktree-close-item-remove-remote-and-disk".to_owned())
        .text_size(theme.typography.ui_size)
        .w_full()
        .justify_between()
        .child(
            menu_label("Remove from disk and remote branch")
                .debug_selector(|| "worktree-close-item-remove-remote-and-disk-label".to_owned()),
        );
        // Disabled without the reason beside the label: it did not fit
        // the card. The command palette still shows it.
        if remote_reason.is_none() {
            remote_row = remote_row.on_click(move |_, window, cx| {
                remote_entity.update(cx, |sidebar, cx| {
                    sidebar.choose_worktree_close(true, window, cx)
                });
            });
        }

        // The heading names the target at the moment of choice (#372), in
        // the branch's own case — a kebab branch name is unreadable
        // uppercased, so this is a plain muted line rather than a tracked
        // capitals heading.
        let card = menu_card("worktree-close-menu", cx)
            .debug_selector(|| "worktree-close-menu".to_owned())
            .text_size(theme.typography.ui_size)
            .w(px(280.0))
            .child(
                div()
                    .px(px(8.0))
                    .pt(px(6.0))
                    .pb(px(4.0))
                    .text_size(theme.typography.scaled(11.0))
                    .text_color(theme.ely.fg_muted)
                    .child(format!("Remove worktree {}", menu.branch)),
            )
            .child(disk_row)
            .child(remote_row)
            .on_mouse_down_out(move |_, _, cx| {
                entity.update(cx, |sidebar, cx| sidebar.close_worktree_close_menu(cx));
            });
        layer(
            "worktree-close-menu-layer",
            Hang::At(menu.position),
            card,
            cx,
        )
    }

    fn render_project_form(
        form: ProjectFormSurface,
        entity: gpui::Entity<Self>,
        theme: Theme,
    ) -> impl IntoElement {
        let form_view = match form {
            ProjectFormSurface::Clone(form) => div().child(form).into_any_element(),
            ProjectFormSurface::Create(form) => div().child(form).into_any_element(),
        };
        let close_entity = entity.clone();
        let backdrop_close_entity = entity.clone();
        div()
            .id("project-form-overlay")
            .debug_selector(|| "project-form-overlay".to_owned())
            .absolute()
            .left(px(0.0))
            .right(px(0.0))
            .top(px(0.0))
            .bottom(px(0.0))
            .p(px(12.0))
            .bg(rgb(0x000000).alpha(0.35))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("project-form-card")
                    .debug_selector(|| "project-form-card".to_owned())
                    .w(px(300.0))
                    .rounded(theme.radii.toast)
                    .border_1()
                    .border_color(theme.ely.border)
                    .bg(theme.sirio.dialog_surface)
                    .on_mouse_down_out(move |_, _, cx| {
                        backdrop_close_entity.update(cx, |sidebar, cx| {
                            sidebar.close_project_surface(cx);
                        });
                    })
                    .child(form_view)
                    .child(
                        div()
                            .id("close-project-form")
                            .debug_selector(|| "close-project-form".to_owned())
                            .ml(px(16.0))
                            .mb(px(12.0))
                            .w(px(80.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(theme.radii.control)
                            .text_color(theme.ely.fg)
                            .hover(|style| style.bg(theme.ely.hover))
                            .on_click(move |_, _, cx| {
                                close_entity.update(cx, |sidebar, cx| {
                                    sidebar.close_project_surface(cx);
                                });
                            })
                            .child("Cancel"),
                    ),
            )
    }
}

impl Focusable for Sidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        if self.filter_shown {
            self.filter_focus.clone()
        } else {
            self.tree_focus.clone()
        }
    }
}

impl EventEmitter<SidebarEvent> for Sidebar {}

/// A 20px icon control in the row under the title, the size and hover
/// of the `+` beside it. The icon says what it does only by shape, so the words live in
/// the tooltip. The caller attaches the click.
fn header_icon_button(
    id: &'static str,
    icon: Icon,
    tooltip: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .flex_none()
        .w(px(20.0))
        .h(px(20.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|style| style.bg(theme.ely.hover).rounded(theme.radii.control))
        .tooltip(crate::controls::tooltip(tooltip))
        .child(
            div()
                .debug_selector(move || format!("{id}-icon"))
                .flex()
                .flex_none()
                .child(IconElement::new(icon, HEADER_ICON_SIZE).text_color(theme.ely.fg_subtle)),
        )
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _perf = sirio_perf::span("Sidebar.render", cx.entity_id().as_u64());
        let theme = Theme::get(cx).with_sidebar_typography();
        // The header's Ely icons read Ely's theme on every frame; fixtures
        // that set only Sirio's theme get it installed the same lazy way.
        if !cx.has_global::<ely_gpui_component::theme::Theme>() {
            crate::ely::init(cx);
        }
        let rows = self.visible_rows();
        let view = self.view;
        self.probe.clear_chrome();
        // The first card whose cross is drawn, and each worktree's project row
        // path (the rows come project first), for git's main checkout.
        let mut removable_ids = std::collections::HashSet::new();
        let mut first_removable = None;
        {
            let mut project_path: Option<&Path> = None;
            for row in &rows {
                if row.kind == RowKind::Project {
                    project_path = row.path.as_deref();
                } else if row.kind == RowKind::Worktree
                    && !row.is_primary
                    && !Self::is_main_checkout_of(project_path, row)
                {
                    removable_ids.insert(row.id);
                    first_removable.get_or_insert(row.id);
                }
            }
        }
        self.probe.follow(
            (view == SidebarView::Projects)
                .then(|| rows.iter().find(|row| row.kind == RowKind::Project).map(|row| row.id))
                .flatten(),
            (view == SidebarView::Projects)
                .then(|| rows.iter().find(|row| row.kind == RowKind::Worktree).map(|row| row.id))
                .flatten(),
            (view == SidebarView::Projects).then_some(first_removable).flatten(),
        );
        let first_section_probe = self.probe.first_section.get();
        let first_card_probe = self.probe.first_card.get();
        let section_probes = section::SectionProbes {
            row: self.probe.section.clone(),
            folder: self.probe.section_folder.clone(),
            add: self.probe.section_add.clone(),
            menu: self.probe.section_menu.clone(),
        };
        let expand_all_probe = self.probe.header_expand_all.clone();
        let collapse_all_probe = self.probe.header_collapse_all.clone();
        let filter_probe = self.probe.filter.clone();
        let section_header_probe = self.probe.section_header.clone();
        let session_list = sessions::session_list(&self.rows, &self.closed_sessions, &self.filter);
        let sticky_section = self.sticky_section(&rows, &theme.typography);
        // Read off `self` here: the closure that draws the sticky header
        // runs inside the element builder, where `self` is already borrowed.
        let sticky_worktree_count = sticky_section
            .as_ref()
            .map_or(0, |row| self.worktree_count(row.id));
        let hover_card_element = self.hover_card_element(&rows, &theme, window, cx);
        let sidebar_bounds = self.sidebar_bounds.clone();
        let entity = cx.entity();
        // The row list consumes one; the worktree prompt below needs another.
        let prompt_owner = entity.clone();
        let project_ids = self.project_ids.clone();
        let project_identities = self.project_identities.clone();
        let row_drags = rows
            .iter()
            .filter_map(|row| self.row_drag(row).map(|drag| (row.id, drag)))
            .collect::<std::collections::HashMap<_, _>>();
        let filter_focus = self.filter_focus.clone();
        if self.filter_focus_subscription.is_none() {
            let focus = filter_focus.clone();
            self.filter_focus_subscription = Some(cx.on_focus(
                &focus,
                window,
                |sidebar, _window, cx| {
                    if sidebar.armed_delete.take().is_some() {
                        cx.notify();
                    }
                },
            ));
        }
        let tree_focus = self.tree_focus.clone();
        if self.tree_focus_subscription.is_none() {
            // Focus arriving at the list from anywhere (a mouse-down on a row,
            // the palette, the filter) starts a new visit: see `focus_list`.
            self.tree_focus_subscription = Some(cx.on_focus(
                &tree_focus,
                window,
                |sidebar, _window, cx| {
                    let pill_held = sidebar.pill_cursor.take().is_some();
                    let delete_armed = sidebar.armed_delete.take().is_some();
                    if pill_held || delete_armed {
                        cx.notify();
                    }
                },
            ));
        }
        let filter_is_focused = filter_focus.is_focused(window);
        // Sidebar text fields (filter, worktree prompt) share one blink:
        // window focus is unique, so at most one caret is ever visible.
        let prompt_focus_focused = self
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.focus.is_focused(window));
        let field_focused = filter_is_focused || prompt_focus_focused;
        caret::schedule(
            &mut self.field_blink,
            field_focused,
            Self::flip_field_blink,
            cx,
        );
        let field_caret_visible = field_focused && self.field_blink.visible();
        let filter_text = self.filter.clone();
        let filter_is_empty = filter_text.is_empty();
        let show_filter = self.filter_shown || !filter_is_empty;
        // Folding hides the rows, never the element that owns list focus; a
        // query reaches into a folded list the way it opens folded projects.
        let show_list = !self.list_folded || !filter_is_empty;
        // What the list shows at the top, for the debug layout read: the sticky header's name
        // (only while the Projects list is drawn) and how far the list has scrolled.
        self.probe.list.record(
            sticky_section
                .as_ref()
                .filter(|_| show_list && view == SidebarView::Projects)
                .map(|row| row.title.as_str()),
            -self.list_scroll.offset().y.as_f32(),
        );
        let prompt = self.prompt.clone();
        let notice = self.notice.clone();
        let context_menu = self.context_menu.get().map(|_| {
            Self::render_context_menu(
                &self.context_menu,
                self.chat_agents(),
                entity.clone(),
                theme,
                cx,
            )
            .into_any_element()
        });
        let worktree_close_menu = self.worktree_close_menu.get().map(|_| {
            Self::render_worktree_close_menu(
                &self.worktree_close_menu,
                entity.clone(),
                theme,
                cx,
            )
            .into_any_element()
        });
        let add_project_menu = self
            .add_project_menu
            .get()
            .map(|_| Self::render_add_project_menu(entity.clone(), theme, cx).into_any_element());
        let project_form = self.project_form.clone();
        let reorder_drop_entity = entity.clone();
        let panel_width = self.panel_width;
        let tree_cursor = self.tree_cursor.min(rows.len().saturating_sub(1));
        // Each row is its own view (see `RowView`): push this render's inputs
        // in, notify only on change, and mount it cached at the height the
        // row will take, so a still row is replayed rather than laid out
        // again. Views of rows that are no longer visible are dropped.
        //
        // A row whose inputs changed in this render is mounted uncached for
        // this frame. Its notify comes during a draw, which gpui defers to
        // the next frame without scheduling one, so a cached mount would
        // replay the row as it was until some unrelated frame came: a tab
        // closed while nothing else redraws, such as the last Primary tab
        // under the rail, kept its pill. The Sessions cards below follow the
        // same rule, or a card would keep its old status, time or cursor.
        let cache_rows = self.cache_rows;
        let mut rendered_rows = Vec::new();
        if view == SidebarView::Projects {
            let mut row_views = std::mem::take(&mut self.row_views);
            let mut next_views = std::collections::HashMap::with_capacity(rows.len());
            rendered_rows.reserve(rows.len());
            for (index, row) in rows.iter().cloned().enumerate() {
                if row.kind == RowKind::Project {
                    let worktree_count = self.worktree_count(row.id);
                    let probe =
                        (first_section_probe == Some(row.id)).then(|| section_probes.clone());
                    rendered_rows.push(
                        section::render_section(row, worktree_count, entity.clone(), theme, probe)
                            .into_any_element(),
                    );
                    continue;
                }
                let project_id = project_ids.get(&row.id).cloned();
                let project_icon = project_id
                    .as_ref()
                    .and_then(|id| project_identities.get(id).cloned());
                let inputs = RowInputs {
                    drag: row_drags.get(&row.id).copied(),
                    cursor: index == tree_cursor,
                    pill_cursor: (index == tree_cursor).then_some(self.pill_cursor).flatten(),
                    index,
                    project_id,
                    project_icon,
                    first_card: first_card_probe == Some(row.id),
                    removable: removable_ids.contains(&row.id),
                    first_removable: first_removable == Some(row.id),
                    row,
                };
                let row_id = inputs.row.id;
                let row_height = Self::row_drawn_height(&inputs.row, &theme.typography);
                let mut changed = false;
                let view = match row_views.remove(&row_id) {
                    Some(view) => {
                        view.update(cx, |view, cx| {
                            if view.inputs != inputs {
                                view.inputs = inputs;
                                changed = true;
                                cx.notify();
                            }
                        });
                        view
                    }
                    None => cx.new(|_| RowView {
                        sidebar: entity.clone(),
                        inputs,
                        render_count: 0,
                    }),
                };
                let card = if cache_rows && !changed {
                    view.clone()
                        .cached(StyleRefinement::default().w_full().h(px(row_height)))
                        .into_any_element()
                } else {
                    view.clone().into_any_element()
                };
                // The margin sits on a wrapper, not on the cached view, and
                // `sticky_section` adds the same space to its arithmetic.
                rendered_rows.push(if closes_project(&rows, index) {
                    div().mb(px(PROJECT_END_SPACE)).child(card).into_any_element()
                } else {
                    card
                });
                next_views.insert(row_id, view);
            }
            self.row_views = next_views;
        }
        let mut session_elements = Vec::new();
        if view == SidebarView::Sessions {
            let open_count = session_list.open.len();
            let walk_count = open_count
                + if self.closed_expanded {
                    session_list.closed.len()
                } else {
                    0
                };
            self.session_cursor = self.session_cursor.min(walk_count.saturating_sub(1));
            let session_cursor = self.session_cursor;
            let armed_delete = self.armed_delete.clone();
            let mut rendered_sessions: Vec<_> = session_list
                .open
                .iter()
                .cloned()
                .map(|row| (row, false, false))
                .collect();
            if self.closed_expanded {
                rendered_sessions.extend(session_list.closed.iter().cloned().map(|row| {
                    let armed = match &row.target {
                        SessionTarget::Closed(id) => armed_delete.as_deref() == Some(id),
                        _ => false,
                    };
                    (row, true, armed)
                }));
            }
            let card_height = Self::row_drawn_height_for_card(&theme.typography);
            let mut previous = std::mem::take(&mut self.session_views);
            let mut next = std::collections::HashMap::with_capacity(rendered_sessions.len());
            let mut closed_group = (!session_list.closed.is_empty()).then(|| {
                let group_entity = entity.clone();
                div()
                    .id("sidebar-closed-group")
                    .debug_selector(|| "sidebar-closed-group".to_owned())
                    .mt(px(6.0))
                    .h(px(section::SECTION_HEIGHT))
                    .w_full()
                    .px(px(ROW_PAD_X))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .bg(theme.ely.surface)
                    .border_t_1()
                    .border_b_1()
                    .border_color(theme.ely.border)
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        group_entity.update(cx, |sidebar, cx| {
                            sidebar.closed_expanded = !sidebar.closed_expanded;
                            sidebar.armed_delete = None;
                            cx.notify();
                        });
                    })
                    .child(
                        div()
                            .flex_1()
                            .text_size(theme.typography.scaled(13.0))
                            .text_color(theme.ely.fg_muted)
                            .child("Closed"),
                    )
                    .child(
                        div()
                            .text_size(theme.typography.scaled(11.0))
                            .text_color(theme.ely.fg_subtle)
                            .child(session_list.closed.len().to_string()),
                    )
                    .child(
                        IconElement::new(
                            if self.closed_expanded {
                                Icon::ChevronDown
                            } else {
                                Icon::ChevronRight
                            },
                            IconSize::XSmall,
                        )
                        .text_color(theme.ely.fg_subtle),
                    )
                    .into_any_element()
            });
            for walk_index in 0..=rendered_sessions.len() {
                if walk_index == open_count {
                    if let Some(group) = closed_group.take() {
                        session_elements.push(group);
                    }
                }
                let Some((row, closed, armed)) = rendered_sessions.get(walk_index) else {
                    continue;
                };
                let index = if *closed {
                    walk_index - open_count
                } else {
                    walk_index
                };
                let inputs = sessions::SessionRowInputs {
                    time: row
                        .at
                        .map(|at| sessions::relative_time(self.now_ms, at))
                        .unwrap_or_default(),
                    row: row.clone(),
                    index,
                    closed: *closed,
                    armed: *armed,
                    cursor: walk_index == session_cursor,
                };
                let key = inputs.row.key.clone();
                let mut changed = false;
                let view = match previous.remove(&key) {
                    Some(view) => {
                        view.update(cx, |view, cx| {
                            if view.inputs != inputs {
                                view.inputs = inputs;
                                changed = true;
                                cx.notify();
                            }
                        });
                        view
                    }
                    None => cx.new(|_| sessions::SessionRowView {
                        sidebar: entity.clone(),
                        inputs,
                        render_count: 0,
                    }),
                };
                session_elements.push(if cache_rows && !changed {
                    view.clone()
                        .cached(StyleRefinement::default().w_full().h(px(card_height)))
                        .into_any_element()
                } else {
                    view.clone().into_any_element()
                });
                next.insert(key, view);
            }
            self.session_views = next;
        }
        let context_menu_entity = entity.clone();
        let project_surface_entity = entity.clone();
        div()
            .track_focus(&self.context_menu_focus)
            .capture_key_down(move |event, _, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }
                let mut closed = false;
                project_surface_entity.update(cx, |sidebar, cx| {
                    if sidebar.armed_delete.take().is_some() {
                        cx.notify();
                        closed = true;
                    } else if sidebar.view_menu.is_open() {
                        sidebar.close_view_menu(cx);
                        closed = true;
                    } else if sidebar.bell_menu.is_open() {
                        sidebar.close_bell_menu(cx);
                        closed = true;
                    } else if sidebar.new_chat_menu.is_open() {
                        sidebar.close_new_chat_menu(cx);
                        closed = true;
                    } else if sidebar.has_open_project_surface() {
                        sidebar.close_project_surface(cx);
                        closed = true;
                    }
                });
                if closed {
                    cx.stop_propagation();
                }
            })
            .on_key_down(move |event, _, cx| {
                if event.keystroke.key == "escape" {
                    context_menu_entity
                        .update(cx, |sidebar, cx| sidebar.dismiss_context_menu(cx));
                }
            })
            .relative()
            .flex()
            .flex_col()
            .w(px(panel_width))
            .h_full()
            .text_size(theme.typography.scaled(13.0))
            .overflow_hidden()
            .bg(theme.ely.bg)
            .child(
                gpui::canvas(move |bounds, _, _| sidebar_bounds.set(Some(bounds)), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .child(self.render_header(&theme, window, cx))
            .child(self.render_new_chat(&theme, cx))
            .when(show_filter, |this| this.child(
                div()
                    .id("filter-field")
                    .debug_selector(|| "filter-field".to_string())
                    .child(probe_canvas(&filter_probe))
                    .track_focus(&filter_focus)
                    .relative()
                    .mt(px(6.0))
                    .w_full()
                    .h(px(34.0))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    // Flat, like the reference: the field is the top of the
                    // list rather than a control sitting on it, so the only
                    // edge it keeps is the rule that separates the two.
                    .border_b_1()
                    .border_color(if filter_is_focused {
                        theme.sirio.ring
                    } else {
                        theme.ely.border
                    })
                    .cursor(gpui::CursorStyle::IBeam)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.filter_focus.focus(window, cx);
                        }),
                    )
                    .on_key_down(cx.listener(Self::on_filter_key))
                    .child(
                        IconElement::new(Icon::MagnifyingGlass, IconSize::Small)
                            .text_color(theme.ely.fg_subtle),
                    )
                            .min_w_0()
                    .child(
                        div()
                            // A long filter is clipped from the start so the
                            // tail being typed stays in view, and the caret
                            // stays inside the field (`caret::field_value`).
                            .overflow_hidden()
                            .flex_1()
                            .flex()
                            .items_center()
                            .text_size(theme.typography.scaled(12.5))
                            .text_color(if filter_is_empty {
                                theme.ely.fg_subtle
                            } else {
                                theme.ely.fg
                            })
                            // Keep the placeholder as its own conditional
                            // element. Its absence is then the renderer's
                            // unambiguous representation of a non-empty
                            // filter, instead of replacing the contents of
                            // the same text child. While focused it carries
                            // the bar at its start (`caret::field_placeholder`),
                            // the text-field convention.
                            .when(filter_is_empty, |this| {
                                this.child(caret::field_placeholder(
                                    div()
                                        .id("filter-placeholder")
                                        .debug_selector(|| "filter-placeholder".to_owned())
                                        .child(if view == SidebarView::Sessions {
                                            "Search sessions…"
                                        } else {
                                            "Search worktrees…"
                                        }),
                                    filter_is_focused.then(|| {
                                        div()
                                            .debug_selector(|| "filter-caret".to_owned())
                                            .child(caret::bar(
                                                px(12.0),
                                                theme.ely.fg,
                                                field_caret_visible,
                                            ))
                                            .into_any_element()
                                    }),
                                ))
                            })
                            .when(!filter_is_empty, |this| {
                                this.child(
                                    caret::field_value(filter_text)
                                        .debug_selector(|| "filter-text".to_owned()),
                                )
                            })
                            .when(filter_is_focused && !filter_is_empty, |this| {
                                this.child(
                                    div()
                                        .flex_shrink_0()
                                        .debug_selector(|| "filter-caret".to_owned())
                                        .child(caret::bar(
                                            px(12.0),
                                            theme.ely.fg,
                                            field_caret_visible,
                                        )),
                                )
                            }),
                    ),
            ))
            .child({
                // Folds the list under it, whichever list the view shows. The
                // bulk buttons appear on hover; the `+` is always drawn.
                let folded = self.list_folded;
                let title = if view == SidebarView::Projects { "Projects" } else { "Sessions" };
                div()
                    .id("sidebar-section-header")
                    .debug_selector(|| "sidebar-section-header".to_owned())
                    .child(probe_canvas(&section_header_probe))
                    .group("sidebar-section-header")
                    .flex_none()
                    .h(px(28.0))
                    .w_full()
                    .px(px(FILTER_LEFT_INSET))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("sidebar-section-toggle")
                            .debug_selector(|| "sidebar-section-toggle".to_owned())
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .text_color(theme.ely.fg_subtle)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.list_folded = !this.list_folded;
                                this.pill_cursor = None;
                                this.armed_delete = None;
                                cx.notify();
                            }))
                            .child(title)
                            .child(Disclosure::new("sidebar-section-toggle", !folded)),
                    )
                    .when(view == SidebarView::Projects, |this| {
                        this.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(4.0))
                                .child(
                                    header_icon_button(
                                        "sidebar-expand-all",
                                        Icon::SquarePlus,
                                        "Expand all projects",
                                        &theme,
                                    )
                                    .child(probe_canvas(&expand_all_probe))
                                    .opacity(0.0)
                                    .group_hover("sidebar-section-header", |style| style.opacity(1.0))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_all_projects_expanded(true, cx);
                                    })),
                                )
                                .child(
                                    header_icon_button(
                                        "sidebar-collapse-all",
                                        Icon::SquareMinus,
                                        "Collapse all projects",
                                        &theme,
                                    )
                                    .child(probe_canvas(&collapse_all_probe))
                                    .opacity(0.0)
                                    .group_hover("sidebar-section-header", |style| style.opacity(1.0))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_all_projects_expanded(false, cx);
                                    })),
                                )
                                .child(
                                    div()
                                        .id("add-project")
                                        .debug_selector(|| "add-project".to_string())
                                        .flex_none()
                                        .w(px(20.0))
                                        .h(px(20.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .hover(|style| style.bg(theme.ely.hover).rounded(theme.radii.control))
                                        .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, _| {
                                            if event.button == MouseButton::Left {
                                                this.add_project_menu.note_trigger_press();
                                            }
                                        }))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.start_add_project(cx);
                                        }))
                                        .child(
                                            div()
                                                .debug_selector(|| "add-project-icon".to_owned())
                                                .flex()
                                                .flex_none()
                                                .child(
                                                    IconElement::new(Icon::Plus, HEADER_ICON_SIZE)
                                                        .text_color(theme.ely.fg_subtle),
                                                ),
                                        )
                                        .when_some(add_project_menu, |this, menu| this.child(menu)),
                                ),
                        )
                    })
            })
            .when(view == SidebarView::Projects, |this| this.child(
                list_frame(
                    crate::scroll::bar_auto("sidebar-list-bar", &self.list_scroll),
                    div()
                    .id("sidebar-tree")
                    .debug_selector(|| "sidebar-tree".to_owned())
                    .key_context(tree_keys::KEY_CONTEXT)
                    .track_focus(&tree_focus)
                    .on_key_down(cx.listener(|sidebar, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key != "backspace" || sidebar.list_hidden() {
                            return;
                        }
                        let Some(pill_index) = sidebar.pill_cursor else {
                            return;
                        };
                        let Some(tab_id) = sidebar
                            .visible_rows()
                            .get(sidebar.tree_cursor)
                            .and_then(|row| row.pills.get(pill_index))
                            .and_then(|pill| pill.tab_id)
                        else {
                            return;
                        };
                        cx.emit(SidebarEvent::CloseTab(tab_id));
                    }))
                    .on_action(cx.listener(|sidebar, _: &tree_keys::SelectPrevious, _, cx| {
                        sidebar.tree_step(tree_keys::Direction::Up, cx);
                    }))
                    .on_action(cx.listener(|sidebar, _: &tree_keys::SelectNext, _, cx| {
                        sidebar.tree_step(tree_keys::Direction::Down, cx);
                    }))
                    .on_action(cx.listener(|sidebar, _: &tree_keys::Collapse, _, cx| {
                        sidebar.pill_step(tree_keys::Direction::Left, cx);
                    }))
                    .on_action(cx.listener(|sidebar, _: &tree_keys::Expand, _, cx| {
                        sidebar.pill_step(tree_keys::Direction::Right, cx);
                    }))
                    .size_full()
                    .relative()
                    .overflow_y_scroll()
                    .track_scroll(&self.list_scroll)
                    // Rows reorder during the drag, so the row originally
                    // under the pointer may be a different entity by
                    // mouse-up. Commit against this stable drop surface;
                    // `pending_reorder` still contains the typed target
                    // selected by the last drag-move event.
                    .on_drop::<RowDrag>(move |_, _, cx| {
                        reorder_drop_entity.update(cx, |sidebar, cx| sidebar.confirm_reorder(cx));
                    })
                    .when(show_list, |this| this.child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .flex_none()
                            .gap(px(ROW_V_GAP))
                            .children(rendered_rows),
                    ))
                    .when_some(sticky_section.filter(|_| show_list), |this, row| {
                        this.child(
                            div()
                                .debug_selector(|| "sidebar-sticky-section".to_owned())
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(section::SECTION_HEIGHT))
                                // The project row has no band of its own now,
                                // so this is what hides the cards scrolling under it.
                                .bg(theme.ely.bg)
                                .child(section::render_section(
                                    row,
                                    sticky_worktree_count,
                                    entity.clone(),
                                    theme,
                                    None,
                                )),
                        )
                    }),
                ),
            ))
            .when(view == SidebarView::Sessions, |this| {
                let empty = session_list.open.is_empty() && session_list.closed.is_empty();
                this.child(
                    list_frame(
                        crate::scroll::bar_auto("sidebar-sessions-bar", &self.sessions_scroll),
                        div()
                        .id("sidebar-sessions")
                        .debug_selector(|| "sidebar-sessions".to_owned())
                        .key_context(tree_keys::KEY_CONTEXT)
                        .track_focus(&tree_focus)
                        .on_action(cx.listener(|this, _: &tree_keys::SelectPrevious, _, cx| {
                            this.session_step(false, cx);
                        }))
                        .on_action(cx.listener(|this, _: &tree_keys::SelectNext, _, cx| {
                            this.session_step(true, cx);
                        }))
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            if event.keystroke.key == "enter" {
                                this.activate_session_cursor(cx);
                                cx.stop_propagation();
                            }
                        }))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.armed_delete.take().is_some() {
                                cx.notify();
                            }
                        }))
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.sessions_scroll)
                        .when(show_list, |this| this.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(ROW_V_GAP))
                                .children(session_elements),
                        ))
                        .when(empty && show_list, |this| {
                            this.child(
                                div()
                                    .debug_selector(|| "sessions-empty".to_owned())
                                    .pt(px(24.0))
                                    .flex()
                                    .justify_center()
                                    .text_size(theme.typography.footnote)
                                    .text_color(theme.ely.fg_subtle)
                                    .child("No sessions"),
                            )
                        }),
                    ),
                )
            })
            .when(notice.is_some(), |this| {
                this.child(
                    div()
                        .id("sidebar-notice")
                        .w_full()
                        .px(px(FILTER_LEFT_INSET))
                        .py(px(6.0))
                        .text_size(theme.typography.footnote)
                        .text_color(theme.sirio.diff_del)
                        .child(selectable_text(notice.unwrap_or_default())),
                )
            })
            .when(prompt.is_some(), |this| {
                let prompt = prompt.expect("checked above");
                let prompt_entity = prompt_owner.clone();
                this.child(
                    div()
                        .id("worktree-prompt")
                        .absolute()
                        .left(px(0.0))
                        .right(px(0.0))
                        .top(px(0.0))
                        .bottom(px(0.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgb(0x000000).alpha(0.35))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                if let Some(prompt) = &this.prompt {
                                    prompt.focus.focus(window, cx);
                                }
                            }),
                        )
                        .child(
                            div()
                                .id("worktree-prompt-card")
                                .debug_selector(|| "worktree-prompt".to_string())
                                .track_focus(&prompt.focus)
                                .w(px(260.0))
                                .rounded(theme.radii.toast)
                                // A sheet the user is typing into stays
                                // opaque when the shell is translucent.
                                .bg(theme.sirio.dialog_surface)
                                .border_1()
                                .border_color(theme.ely.border)
                                .px(px(14.0))
                                .py(px(12.0))
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .on_key_down(cx.listener(Self::on_prompt_key))
                                .on_click(move |_, window, cx| {
                                    // Keep the card focused when clicked.
                                    let focus = prompt_entity
                                        .read(cx)
                                        .prompt
                                        .as_ref()
                                        .map(|prompt| prompt.focus.clone());
                                    if let Some(focus) = focus {
                                        focus.focus(window, cx);
                                    }
                                })
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(theme.typography.headline)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.ely.fg)
                                                .child(format!(
                                                    "New worktree in {}",
                                                    prompt.project_name
                                                )),
                                        )
                                        .child(
                                            div()
                                                .id("worktree-prompt-close")
                                                .px(px(6.0))
                                                .py(px(2.0))
                                                .rounded(theme.radii.control)
                                                .text_size(theme.typography.headline)
                                                .text_color(theme.ely.fg_muted)
                                                .cursor_pointer()
                                                .hover(|this| this.text_color(theme.ely.fg))
                                                .on_click({
                                                    let close_entity = prompt_owner.clone();
                                                    move |_, _, cx| {
                                                        close_entity.update(cx, |sidebar, cx| {
                                                            sidebar.cancel_worktree_prompt(cx);
                                                        });
                                                    }
                                                })
                                                .child("×"),
                                        ),
                                )
                                .child(Self::render_worktree_prompt_field(
                                    "worktree-prompt-branch",
                                    "branch name",
                                    &prompt.draft,
                                    WorktreePromptField::Branch,
                                    prompt.focused_field == WorktreePromptField::Branch,
                                    prompt.focused_field == WorktreePromptField::Branch
                                        && prompt_focus_focused
                                        && field_caret_visible,
                                    &prompt_owner,
                                    theme,
                                ))
                                .child(Self::render_worktree_prompt_field(
                                    "worktree-prompt-base",
                                    // F-CORE-DOM-02: the placeholder describes
                                    // what blank actually resolves to, which
                                    // is the pinned base once one is set —
                                    // not unconditionally HEAD.
                                    &match &prompt.default_base {
                                        Some(base) => {
                                            format!("optional — defaults to the pinned base ({base})")
                                        }
                                        None => "base branch (optional, defaults to HEAD)".to_string(),
                                    },
                                    &prompt.base_draft,
                                    WorktreePromptField::Base,
                                    prompt.focused_field == WorktreePromptField::Base,
                                    prompt.focused_field == WorktreePromptField::Base
                                        && prompt_focus_focused
                                        && field_caret_visible,
                                    &prompt_owner,
                                    theme,
                                ))
                                .child(Self::render_worktree_prompt_field(
                                    "worktree-prompt-location",
                                    &match &prompt.default_location_override {
                                        Some(location) => {
                                            format!("optional — defaults to the pinned location ({location})")
                                        }
                                        None => {
                                            "location (optional, defaults next to project)".to_string()
                                        }
                                    },
                                    &prompt.location_draft,
                                    WorktreePromptField::Location,
                                    prompt.focused_field == WorktreePromptField::Location,
                                    prompt.focused_field == WorktreePromptField::Location
                                        && prompt_focus_focused
                                        && field_caret_visible,
                                    &prompt_owner,
                                    theme,
                                ))
                                .when(prompt.error.is_some(), |this| {
                                    this.child(
                                        div()
                                            .text_size(theme.typography.footnote)
                                            .text_color(theme.sirio.diff_del)
                                            .child(selectable_text(
                                                prompt.error.clone().unwrap_or_default(),
                                            )),
                                    )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .justify_end()
                                        .child(
                                            div()
                                                .id("worktree-prompt-confirm")
                                                .px(px(12.0))
                                                .py(px(6.0))
                                                .rounded(theme.radii.control)
                                                .bg(theme.ely.active)
                                                .text_size(theme.typography.footnote)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.ely.fg)
                                                .cursor_pointer()
                                                .on_click({
                                                    let confirm_entity = prompt_owner.clone();
                                                    move |_, _, cx| {
                                                        confirm_entity.update(cx, |sidebar, cx| {
                                                            sidebar.confirm_worktree_prompt(cx);
                                                        });
                                                    }
                                                })
                                                .child("Create"),
                                        ),
                                ),
                        ),
                )
            })
            .when_some(context_menu, |this, menu| this.child(menu))
            .when_some(worktree_close_menu, |this, menu| this.child(menu))
            .when_some(project_form, |this, form| {
                this.child(Self::render_project_form(form, entity.clone(), theme))
            })
            .when_some(hover_card_element, |this, card| this.child(card))
    }
}

/// The frame a list scrolls in: a plain box under the list that carries what
/// must not scroll with it, the overlay scrollbar. The list draws no focus
/// ring: a focused list looks the same as an unfocused one.
fn list_frame(bar: gpui::AnyElement, list: impl IntoElement) -> gpui::Div {
    div()
        .mt(px(11.0))
        .flex_1()
        .min_h(px(0.0))
        .relative()
        .child(list)
        .child(bar)
}

#[cfg(test)]
pub(super) mod tests_support {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    pub(super) fn sidebar_with_one_project(cx: &mut Context<Sidebar>) -> Sidebar {
        let mut sidebar = Sidebar::from_projects(
            vec![SidebarProject {
                id: "sirio".to_string(),
                name: "sirio".to_string(),
                is_git: true,
                root_path: PathBuf::from("/tmp/sirio"),
                worktrees: vec![
                    SidebarWorktree {
                        branch: "main".to_string(),
                        path: PathBuf::from("/tmp/sirio"),
                        is_primary: true,
                        missing: false,
                        comment: None,
                    },
                    SidebarWorktree {
                        branch: "feat/x".to_string(),
                        path: PathBuf::from("/tmp/sirio-feat-x"),
                        is_primary: false,
                        missing: false,
                        comment: Some("redesign".to_string()),
                    },
                ],
            }],
            cx,
        );
        sidebar.set_worktree_tabs(
            1,
            vec![
                SidebarTab {
                    tab: SidebarTabRef::Open(1),
                    title: "Chat".to_string(),
                    selected: true,
                    kind: TabKind::AgentChat,
                    agent: AgentMark::for_agent_id("claude"),
                    persistence_id: "test-tab-1".into(),
                    status: None,
                    last_event_at: None,
                    unread: false,
                },
                SidebarTab {
                    tab: SidebarTabRef::Open(2),
                    title: "Terminal".to_string(),
                    selected: false,
                    kind: TabKind::Terminal,
                    agent: None,
                    persistence_id: "test-tab-2".into(),
                    status: None,
                    last_event_at: None,
                    unread: false,
                },
            ],
            cx,
        );
        sidebar
    }

    pub(super) fn collect_events(
        sidebar: &gpui::Entity<Sidebar>,
        cx: &mut gpui::VisualTestContext,
    ) -> Rc<RefCell<Vec<SidebarEvent>>> {
        let events = Rc::new(RefCell::new(Vec::new()));
        let collected = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(sidebar, move |_, event: &SidebarEvent, _| {
                collected.borrow_mut().push(event.clone());
            })
            .detach();
        });
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opens the New Worktree prompt the way a user does. The project row's
    /// `+` is drawn only under the pointer (`group_hover` raising its opacity
    /// from 0), so the row is hovered before the click, as a hand does.
    fn click_section_add(cx: &mut VisualTestContext) {
        let header = cx
            .debug_bounds("sidebar-section-0")
            .expect("the project section header is drawn");
        cx.simulate_mouse_move(header.center(), None, Modifiers::none());
        cx.run_until_parked();
        let add = cx
            .debug_bounds("sidebar-section-add-0")
            .expect("the section add control is located once the row is hovered");
        cx.simulate_click(add.center(), Modifiers::none());
        cx.run_until_parked();
    }

    /// The filter saw titles only, so neither the annotation a person left
    /// on a worktree (`worktree.set`) nor the name of the agent parked in
    /// it could find the row they were looking for. Both are searchable
    /// text now, and one predicate decides it for every branch of
    /// `visible_rows`.
    #[gpui::test]
    async fn the_filter_matches_a_comment_and_an_agent_name(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| tests_support::sidebar_with_one_project(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let (commented, with_pills, agent_query) = window
            .update(&mut cx, |sidebar, _, _| {
                let commented = sidebar
                    .rows
                    .iter()
                    .find(|row| row.comment.is_some())
                    .expect("the fixture annotates one worktree")
                    .title
                    .clone();
                let pilled = sidebar
                    .rows
                    .iter()
                    .find(|row| !row.pills.is_empty())
                    .expect("the fixture parks two tabs in one worktree");
                let agent_query = pilled
                    .pills
                    .iter()
                    .find_map(|pill| pill.brand.map(|_| Sidebar::icon_selector_name(pill.icon)))
                    .expect("one of those tabs carries an agent mark")
                    .to_string();
                (commented, pilled.title.clone(), agent_query)
            })
            .unwrap();

        let visible_worktrees = |sidebar: &mut Sidebar, query: &str| {
            sidebar.filter = query.to_string();
            sidebar
                .visible_rows()
                .iter()
                .filter(|row| row.kind == RowKind::Worktree)
                .map(|row| row.title.clone())
                .collect::<Vec<_>>()
        };

        for (query, expected) in [
            ("redesign", commented.clone()),
            (agent_query.as_str(), with_pills.clone()),
        ] {
            let titles = window
                .update(&mut cx, |sidebar, _, _| visible_worktrees(sidebar, query))
                .unwrap();
            assert_eq!(
                titles,
                vec![expected.clone()],
                "the query {query:?} should reveal exactly one worktree"
            );
        }

        let nothing = window
            .update(&mut cx, |sidebar, _, _| {
                visible_worktrees(sidebar, "nothing here matches")
            })
            .unwrap();
        assert!(
            nothing.is_empty(),
            "an unrelated query still matches nothing"
        );
    }

    /// Left and right used to open and close a nesting level that no longer
    /// exists; they now walk the row's pills, and Backspace closes the one the
    /// keyboard is on.
    #[gpui::test]
    async fn arrow_keys_walk_the_pills_of_the_cursor_row(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(tree_keys::init);
        let window = cx.add_window(|_window, cx| tests_support::sidebar_with_one_project(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        window
            .update(&mut cx, |sidebar, window, cx| {
                sidebar.focus_row_with_pills(window, cx);
            })
            .unwrap();
        cx.simulate_keystrokes("right");
        cx.run_until_parked();

        let pill_cursor = window
            .update(&mut cx, |sidebar, _, _| sidebar.pill_cursor)
            .unwrap();
        assert_eq!(pill_cursor, Some(0), "right lands on the first pill");

        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        let pill_cursor = window
            .update(&mut cx, |sidebar, _, _| sidebar.pill_cursor)
            .unwrap();
        assert_eq!(pill_cursor, Some(1), "and then the second");
    }

    /// A path picker that cannot open must say so, not fail silently.
    ///
    /// The three call sites — add-project, worktree-location, and the icon
    /// chooser — all take the same `Result<Result<Option<Vec<PathBuf>>>, _>`,
    /// and one of them used to read it as `let Ok(Ok(Some(paths))) = outcome
    /// else { return }`. That collapses "no XDG portal on this session" into
    /// the same branch as "the user pressed Cancel", so clicking the control
    /// on a portal-less desktop did nothing at all and explained nothing.
    /// Found by a critic driving the real dialog, not by a test — hence this
    /// one.
    #[test]
    fn a_picker_that_cannot_open_is_never_silent() {
        let unavailable: Result<Result<Option<Vec<PathBuf>>, String>, ()> =
            Ok(Err("no portal".into()));
        assert_eq!(
            PickedPath::from_prompt(unavailable),
            PickedPath::Unavailable("no portal".into()),
            "a platform failure must carry a reason to the surface"
        );
    }

    /// ...and the three ways of choosing nothing stay silent, so the notice
    /// means something when it does appear.
    #[test]
    fn cancelling_a_picker_says_nothing() {
        let cancelled: Result<Result<Option<Vec<PathBuf>>, String>, ()> = Ok(Ok(None));
        let empty: Result<Result<Option<Vec<PathBuf>>, String>, ()> = Ok(Ok(Some(Vec::new())));
        let window_gone: Result<Result<Option<Vec<PathBuf>>, String>, ()> = Err(());
        for (label, outcome) in [
            ("cancelled", cancelled),
            ("empty selection", empty),
            ("window dropped", window_gone),
        ] {
            assert_eq!(
                PickedPath::from_prompt(outcome),
                PickedPath::Nothing,
                "{label} should not raise a notice"
            );
        }
    }

    /// The location field's text round-trips: it is persisted as the
    /// project's worktree base and later joined onto. `display_path` would
    /// collapse a home-relative choice to "~", which `Path::join` treats as a
    /// directory of that name — so this seam must stay absolute.
    #[test]
    fn the_worktree_location_field_keeps_the_home_directory_spelled_out() {
        let Some(home) = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
        else {
            return;
        };
        let text = Sidebar::worktree_location_text(&home.join("code"));
        assert!(
            !text.starts_with('~'),
            "the location field must not collapse the home directory, got {text}"
        );
        assert!(
            text.ends_with("code"),
            "the location field must still name the chosen directory, got {text}"
        );
    }

    use gpui::{
        Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollDelta,
        ScrollEvent, TestAppContext, TouchPhase, VisualTestContext, point, size,
    };
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Creates a throwaway git repo with one commit.
    fn scratch_repo(tag: &str) -> std::path::PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let parent = std::env::temp_dir().join(format!(
            "sirio-sidebar-test-{tag}-{}-{unique}",
            std::process::id()
        ));
        let repo = parent.join("repo");
        std::fs::create_dir_all(&repo).expect("create repo dir");
        // Canonicalize so derived paths match what porcelain reports
        // (macOS /var is a symlink to /private/var).
        let repo = std::fs::canonicalize(&repo).expect("canonicalize repo");
        for args in [
            vec!["init", "-b", "main"],
            vec!["config", "user.email", "test@sirio.dev"],
            vec!["config", "user.name", "Sirio Test"],
        ] {
            assert!(
                Command::new("git")
                    .args(&args)
                    .current_dir(&repo)
                    .status()
                    .expect("git")
                    .success()
            );
        }
        std::fs::write(repo.join("file.txt"), "one\ntwo\nthree\n").expect("write");
        assert!(
            Command::new("git")
                .args(["add", "-A"])
                .current_dir(&repo)
                .status()
                .expect("git")
                .success()
        );
        assert!(
            Command::new("git")
                .args(["commit", "-m", "root"])
                .current_dir(&repo)
                .status()
                .expect("git")
                .success()
        );
        repo
    }

    /// Gives `repo` a bare `origin` with `main` pushed and tracked, so a
    /// branch pushed with `-u` from a worktree has an upstream to delete.
    /// The bare repository lives under the uncanonicalized temp dir on
    /// purpose: git does not take a verbatim-prefixed Windows path (the form
    /// `scratch_repo` canonicalizes to) as a remote URL.
    fn add_bare_origin(repo: &std::path::Path) -> std::path::PathBuf {
        let mut origin_name = repo
            .parent()
            .and_then(|parent| parent.file_name())
            .expect("the scratch repo sits in a named directory")
            .to_os_string();
        origin_name.push("-origin.git");
        let origin = std::env::temp_dir().join(origin_name);
        std::fs::create_dir_all(&origin).expect("create origin dir");
        let origin_arg = origin.to_str().expect("utf-8 path").to_string();
        for (cwd, args) in [
            (origin.as_path(), vec!["init", "-q", "--bare"]),
            (repo, vec!["remote", "add", "origin", origin_arg.as_str()]),
            (repo, vec!["push", "-q", "-u", "origin", "main"]),
        ] {
            assert!(
                Command::new("git")
                    .args(&args)
                    .current_dir(cwd)
                    .status()
                    .expect("git")
                    .success(),
                "git {args:?} failed"
            );
        }
        origin
    }

    /// The branch heads `origin` holds, one `<sha>\t<ref>` line each.
    fn remote_heads(repo: &std::path::Path) -> String {
        let output = Command::new("git")
            .args(["ls-remote", "--heads", "origin"])
            .current_dir(repo)
            .output()
            .expect("git");
        assert!(output.status.success(), "ls-remote fails");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn porcelain(repo: &std::path::Path) -> String {
        let output = Command::new("git")
            .args(["worktree", "list", "--porcelain"])
            .current_dir(repo)
            .output()
            .expect("git");
        assert!(output.status.success());
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// The spelling `git worktree list --porcelain` uses for `path`:
    /// forward slashes and no verbatim prefix (`C:/Users/...`), while
    /// `scratch_repo` canonicalizes and so hands the derived paths around
    /// as `\\?\C:\Users\...`. Comparing porcelain output against
    /// `Path::display` therefore fails on Windows over the spelling alone,
    /// with git and the code under test in complete agreement about the
    /// worktree. The same normalization, for the same reason, as
    /// `porcelain_spelling` in `sirio_git/tests/worktree_integration.rs`;
    /// production strips the prefix itself in `sirio_git::git::path_arg`.
    /// Only the string compared changes — the path itself, and what is
    /// asserted about it, do not.
    fn porcelain_spelling(path: &std::path::Path) -> String {
        let spelling = path.to_string_lossy();
        #[cfg(windows)]
        let spelling = spelling.strip_prefix(r"\\?\").unwrap_or(&spelling);
        spelling.replace('\\', "/")
    }

    #[gpui::test]
    async fn multi_project_worktree_fixture_preserves_project_root_hierarchy(
        cx: &mut gpui::TestAppContext,
    ) {
        let projects = vec![
            SidebarProject {
                id: "first".to_string(),
                name: "First Project".to_string(),
                is_git: true,
                root_path: PathBuf::from("/tmp/first"),
                worktrees: vec![
                    SidebarWorktree {
                        branch: "main".to_string(),
                        path: PathBuf::from("/tmp/first-main"),
                        is_primary: true,
                        missing: false,
                        comment: None,
                    },
                    SidebarWorktree {
                        branch: "feature".to_string(),
                        path: PathBuf::from("/tmp/first-feature"),
                        is_primary: false,
                        missing: false,
                        comment: None,
                    },
                ],
            },
            SidebarProject {
                id: "second".to_string(),
                name: "Second Project".to_string(),
                is_git: true,
                root_path: PathBuf::from("/tmp/second"),
                worktrees: vec![SidebarWorktree {
                    branch: "main".to_string(),
                    path: PathBuf::from("/tmp/second-main"),
                    is_primary: true,
                    missing: false,
                    comment: None,
                }],
            },
        ];

        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| Sidebar::from_projects(projects, cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        // Exercise the exact row-building boundary that feeds rendering.
        let actual = cx.update(|window, cx| {
            window
                .root::<Sidebar>()
                .flatten()
                .expect("sidebar root")
                .update(cx, |sidebar, _| {
                    sidebar
                        .visible_rows()
                        .into_iter()
                        .map(|row| (row.kind, row.depth, row.title))
                        .collect::<Vec<_>>()
                })
        });
        assert_eq!(
            actual,
            vec![
                (RowKind::Project, 0, "First Project".to_string()),
                (RowKind::Worktree, 1, "main".to_string()),
                (RowKind::Worktree, 1, "feature".to_string()),
                (RowKind::Project, 0, "Second Project".to_string()),
                (RowKind::Worktree, 1, "main".to_string()),
            ],
            "row data already contains project roots and depth-one worktree children"
        );
    }

    #[gpui::test]
    async fn a_long_worktree_list_scrolls_inside_the_sidebar_viewport(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let project_root = PathBuf::from("/tmp/sidebar-scroll-project");
        let worktrees = (0..20)
            .map(|index| SidebarWorktree {
                branch: format!("worktree-{index}"),
                path: project_root.join(format!("worktree-{index}")),
                is_primary: index == 0,
                missing: false,
                comment: None,
            })
            .collect();
        let window = cx.open_window(size(px(320.0), px(240.0)), |_window, cx| {
            Sidebar::from_projects(
                vec![SidebarProject {
                    id: "scroll-project".into(),
                    name: "Scroll Project".into(),
                    is_git: true,
                    root_path: project_root.clone(),
                    worktrees,
                }],
                cx,
            )
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        // Far past the end of the list on purpose: the scroll clamps, so a
        // taller row never leaves this short of the last row.
        const WHEEL_PAST_THE_END: f32 = 100_000.0;
        let last_row_before = cx
            .debug_bounds("sidebar-row-20")
            .expect("the last sidebar row is rendered");
        let tree = cx
            .debug_bounds("sidebar-tree")
            .expect("the sidebar tree viewport is rendered");
        assert!(
            tree.bottom() <= px(240.0),
            "the sidebar tree viewport must stay inside the short window: tree={tree:?}"
        );

        cx.simulate_event(ScrollEvent {
            position: point(px(160.0), px(180.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-WHEEL_PAST_THE_END))),
            modifiers: Modifiers::none(),
            touch_phase: TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.run_until_parked();

        let last_row_after = cx
            .debug_bounds("sidebar-row-20")
            .expect("the last sidebar row remains in the scrollable tree");
        assert!(
            last_row_after.top() < last_row_before.top(),
            "scrolling down must move the last row into view: before={last_row_before:?}, \
             after={last_row_after:?}, tree={tree:?}"
        );
        assert!(
            last_row_after.bottom() <= px(240.0),
            "the last row must be reachable inside the short window: row={last_row_after:?}"
        );
        assert!(
            last_row_after.top() >= tree.top() && last_row_after.bottom() <= tree.bottom(),
            "the last row must be visible inside the sidebar viewport: row={last_row_after:?}, \
             tree={tree:?}"
        );
    }

    /// F-SID: Settings -> Appearance -> Interface font size must carry the
    /// sidebar's worktree names with it. The title element named a weight, a
    /// line height and an ellipsis and no size at all, so it fell through to
    /// gpui's default `TextStyle` -- a fixed 16px -- exactly as its colour
    /// once did (see `Sidebar::title_color`). Every other string in the shell
    /// moved with the setting and the branch names stayed where they were.
    #[gpui::test]
    async fn worktree_row_titles_follow_the_interface_font_size(cx: &mut gpui::TestAppContext) {
        let project_root = PathBuf::from("/tmp/sidebar-interface-font");
        cx.update(Theme::init);
        let window = cx.open_window(size(px(320.0), px(240.0)), |_window, cx| {
            Sidebar::from_projects(
                vec![SidebarProject {
                    id: "interface-font".into(),
                    name: "Project".into(),
                    is_git: true,
                    root_path: project_root.clone(),
                    worktrees: vec![SidebarWorktree {
                        branch: "worktree/green-meadow-592b".into(),
                        path: project_root.join("green-meadow"),
                        is_primary: false,
                        missing: false,
                        comment: None,
                    }],
                }],
                cx,
            )
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let default_title = cx
            .debug_bounds("sidebar-row-title-1")
            .expect("the worktree title is drawn at the default interface size");
        let default_row = cx
            .debug_bounds("sidebar-row-1")
            .expect("the worktree row is drawn at the default interface size");

        cx.update(|_, cx| {
            Theme::set_interface_font_size(18, cx);
            cx.refresh_windows();
        });
        cx.run_until_parked();

        let enlarged_title = cx
            .debug_bounds("sidebar-row-title-1")
            .expect("the worktree title is drawn at the enlarged interface size");
        let enlarged_row = cx
            .debug_bounds("sidebar-row-1")
            .expect("the worktree row is drawn at the enlarged interface size");

        assert!(
            enlarged_title.size.height > default_title.size.height,
            "the worktree name must grow with the interface font size: \
             default={default_title:?}, enlarged={enlarged_title:?}"
        );
        assert!(
            enlarged_row.size.height > default_row.size.height,
            "the row must make room for the taller title rather than clip it: \
             default={default_row:?}, enlarged={enlarged_row:?}"
        );
    }

    /// A worktree whose pill matches stays represented by its own card: the
    /// match never promotes a pill into a row of its own.
    #[gpui::test]
    async fn filter_reveals_a_worktree_through_its_matching_pill_only(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let sidebar = cx.new(|cx| Sidebar::new_with_repo(cx, None));
        sidebar.update(cx, |sidebar, cx| {
            sidebar.set_worktree_tabs(
                1,
                vec![SidebarTab {
                    tab: SidebarTabRef::Open(7),
                    title: "Chat".into(),
                    selected: false,
                    kind: TabKind::AgentChat,
                    agent: None,
                    persistence_id: "test-tab-7".into(),
                    status: None,
                    last_event_at: None,
                    unread: false,
                }],
                cx,
            );
            sidebar.filter = "main".to_string();
        });
        sidebar.read_with(cx, |sidebar, _| {
            let ids = sidebar
                .visible_rows()
                .iter()
                .map(|row| row.id)
                .collect::<Vec<_>>();
            assert!(ids.contains(&1), "the worktree itself matches");
            assert!(
                !ids.contains(&2),
                "a non-matching pill does not create a child row under the card"
            );
        });

        sidebar.update(cx, |sidebar, _| sidebar.filter = "chat".to_string());
        sidebar.read_with(cx, |sidebar, _| {
            let visible = sidebar.visible_rows();
            assert!(
                visible.iter().any(|row| row.id == 1),
                "a matching pill reveals its owning worktree card"
            );
            assert!(
                visible.iter().all(|row| row.id < TAB_ROW_ID_OFFSET),
                "matching pills do not create separate child rows"
            );
            assert_eq!(
                visible
                    .iter()
                    .find(|row| row.id == 1)
                    .expect("the matching worktree card is visible")
                    .pills
                    .len(),
                1,
                "the matching pill remains on its collapsed worktree card"
            );
        });
    }

    /// A parked tab is one the host no longer holds live (its worktree was
    /// switched away from) but still lists from the persisted strip. Its
    /// row is drawn under the worktree, offers no ✕ (there is no live tab
    /// to close), and a click asks the host to bring the worktree back with
    /// that pill active rather than naming a tab id that does not exist.
    #[gpui::test]
    async fn parked_tab_rows_report_a_parked_selection_and_offer_no_close(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let repo = PathBuf::from("fixture-repo");
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo.clone())));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let sidebar =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let collected = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&sidebar, move |_, event: &SidebarEvent, _| {
                collected.borrow_mut().push(event.clone());
            })
            .detach();
        });

        sidebar.update(&mut cx, |sidebar, cx| {
            sidebar.set_worktree_tabs(
                1,
                vec![
                    SidebarTab {
                        tab: SidebarTabRef::Parked(0),
                        title: "Old Terminal".into(),
                        selected: false,
                        kind: TabKind::Terminal,
                        agent: None,
                        persistence_id: "test-tab-parked-0".into(),
                        status: None,
                        last_event_at: None,
                        unread: false,
                    },
                    SidebarTab {
                        tab: SidebarTabRef::Parked(1),
                        title: "Old Chat".into(),
                        selected: false,
                        kind: TabKind::AgentChat,
                        agent: AgentMark::for_agent_id("claude"),
                        persistence_id: "test-tab-parked-1".into(),
                        status: None,
                        last_event_at: None,
                        unread: false,
                    },
                ],
                cx,
            );
        });
        cx.run_until_parked();

        let row = cx
            .debug_bounds("sidebar-row-1")
            .expect("the parked tab card is drawn");
        assert!(
            cx.debug_bounds("sidebar-pill-mark-1-1-claude-mark")
                .is_some(),
            "a parked agent tab keeps its brand mark"
        );
        cx.simulate_mouse_move(row.center(), None, Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("sidebar-pill-close-1-1").is_none(),
            "a parked tab has no live tab to close, so no ✕ even on hover"
        );

        let parked_pill = cx
            .debug_bounds("sidebar-pill-1-1")
            .expect("the parked pill is drawn")
            .center();
        cx.simulate_click(parked_pill, Modifiers::none());
        cx.run_until_parked();
        let emitted = events.borrow();
        assert!(
            emitted.iter().any(|event| matches!(
                event,
                SidebarEvent::SelectParkedTab { path, index: 1 } if *path == repo
            )),
            "clicking a parked pill reports the worktree path and the tab's index, got {emitted:?}"
        );
        assert!(
            !emitted
                .iter()
                .any(|event| matches!(event, SidebarEvent::SelectTab(_))),
            "and never a live tab id it does not have"
        );
    }

    /// #372: the primary checkout cannot be `git worktree remove`d, so its
    /// context-menu entries stay visible but disabled — without a reason,
    /// which overflowed the menu — instead of offering the destructive
    /// choice; any other worktree stays enabled, and the remote variant
    /// additionally needs a known upstream.
    #[test]
    fn only_a_non_primary_worktree_offers_removal() {
        let find = |items: &[SidebarContextItem], action: SidebarContextAction| {
            items
                .iter()
                .find(|item| item.action == action)
                .cloned()
                .unwrap_or_else(|| panic!("{action:?} is listed"))
        };
        let tracked = RemoteTracking::Tracks(UpstreamBranch {
            remote: "origin".to_string(),
            branch: "qa-test-wt".to_string(),
        });

        let primary = Sidebar::context_menu_items(
            &SidebarContextTarget::Worktree {
                path: PathBuf::from("/tmp/sirio"),
                is_primary: true,
            },
            &tracked,
        );
        for action in [
            SidebarContextAction::RemoveWorktree,
            SidebarContextAction::RemoveWorktreeAndRemoteBranch,
        ] {
            let item = find(&primary, action);
            assert!(
                !item.enabled,
                "{action:?} must be disabled on the primary checkout"
            );
            assert!(
                item.disabled_reason.is_none(),
                "the disabled primary entry carries no reason: it does not fit the menu (#372)"
            );
        }

        let secondary = SidebarContextTarget::Worktree {
            path: PathBuf::from("/tmp/sirio-qa-test-wt"),
            is_primary: false,
        };
        let untracked = Sidebar::context_menu_items(&secondary, &RemoteTracking::Untracked);
        let disk = find(&untracked, SidebarContextAction::RemoveWorktree);
        assert!(
            disk.enabled && disk.disabled_reason.is_none(),
            "Remove Worktree stays enabled off the primary checkout"
        );
        let remote = find(
            &untracked,
            SidebarContextAction::RemoveWorktreeAndRemoteBranch,
        );
        assert!(!remote.enabled, "no upstream, no remote deletion");
        assert_eq!(
            remote.disabled_reason,
            Some(SidebarDisabledReason::NoUpstreamBranch)
        );

        let resolving = Sidebar::context_menu_items(&secondary, &RemoteTracking::Resolving);
        let remote = find(
            &resolving,
            SidebarContextAction::RemoveWorktreeAndRemoteBranch,
        );
        assert!(!remote.enabled, "unknown upstream, no remote deletion yet");
        assert_eq!(
            remote.disabled_reason,
            Some(SidebarDisabledReason::ResolvingUpstream)
        );

        let with_upstream = Sidebar::context_menu_items(&secondary, &tracked);
        let remote = find(
            &with_upstream,
            SidebarContextAction::RemoveWorktreeAndRemoteBranch,
        );
        assert!(
            remote.enabled && remote.disabled_reason.is_none(),
            "with an upstream the remote variant is live"
        );
    }

    #[test]
    fn sidebar_context_items_explain_git_eligibility_and_list_every_new_surface() {
        let git_project = SidebarContextTarget::Project {
            id: "git".to_string(),
            path: PathBuf::from("/tmp/git"),
            is_git: true,
        };
        let items = Sidebar::context_menu_items(&git_project, &RemoteTracking::Untracked);
        let initialize = items
            .iter()
            .find(|item| item.action == SidebarContextAction::InitializeGit)
            .expect("Git initialization remains visible as a disabled command");
        assert!(!initialize.enabled);
        assert_eq!(
            initialize.disabled_reason,
            Some(SidebarDisabledReason::AlreadyGitProject)
        );

        let worktree = SidebarContextTarget::Worktree {
            path: PathBuf::from("/tmp/git-main"),
            is_primary: false,
        };
        let worktree_items = Sidebar::context_menu_items(&worktree, &RemoteTracking::Untracked);
        assert!(
            worktree_items
                .iter()
                .any(|item| { item.action == SidebarContextAction::SetPrimary && item.enabled })
        );
        for action in [NewTabAction::NewTerminal, NewTabAction::NewChat] {
            assert!(
                worktree_items
                    .iter()
                    .any(|item| item.action == SidebarContextAction::NewTab(action)),
                "context menu lists {action:?}"
            );
        }
    }

    #[gpui::test]
    async fn right_click_context_menu_dispatches_a_typed_worktree_action(
        cx: &mut gpui::TestAppContext,
    ) {
        let repo = scratch_repo("context-menu");
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo.clone())));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let collected = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&sidebar_entity, move |_, event: &SidebarEvent, _| {
                collected.borrow_mut().push(event.clone());
            })
            .detach();
        });

        let row = cx
            .debug_bounds("sidebar-row-1")
            .expect("the worktree row is drawn");
        cx.simulate_event(MouseDownEvent {
            position: row.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: row.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("sidebar-context-menu").is_some(),
            "right-click draws the context menu"
        );

        let terminal = cx
            .debug_bounds("sidebar-context-item-new-terminal")
            .expect("the context menu exposes New Terminal");
        cx.simulate_click(terminal.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(events.borrow().iter().any(|event| matches!(
            event,
            SidebarEvent::ContextAction {
                target: SidebarContextTarget::Worktree { .. },
                action: SidebarContextAction::NewTab(NewTabAction::NewTerminal),
            }
        )));
    }

    /// Right-clicks the drawn row `selector` and settles the menu it opens.
    fn right_click_row(cx: &mut VisualTestContext, selector: &'static str) {
        let row = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        cx.simulate_event(MouseDownEvent {
            position: row.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: row.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();
    }

    /// New Chat in a worktree's context menu used to open a chat with
    /// whichever agent resolved first. It now expands in place into the
    /// agents that can launch a chat — the + menu's gate, a Builtin or
    /// Installed source — and the row clicked names the agent to open.
    #[gpui::test]
    async fn context_menu_new_chat_expands_into_launchable_agents_and_emits_the_chosen_one(
        cx: &mut gpui::TestAppContext,
    ) {
        let repo = scratch_repo("context-menu-chat-agents");
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| {
            let mut sidebar = Sidebar::new_with_repo(cx, Some(repo.clone()));
            sidebar.apply_chat_launch_sources(vec![
                (
                    "codex".to_string(),
                    sirio_registry::LaunchSource::Builtin {
                        program: "codex-acp".into(),
                        args: vec![],
                    },
                ),
                (
                    "pi".to_string(),
                    sirio_registry::LaunchSource::Installed(sirio_registry::InstalledAgent {
                        id: "pi-acp".into(),
                        version: "1.0.0".into(),
                        executable: "/data/pi-acp/bin/pi-acp".into(),
                        args: vec![],
                        integrity: sirio_registry::Integrity::Sha256,
                    }),
                ),
                (
                    "claude".to_string(),
                    sirio_registry::LaunchSource::Unavailable(
                        sirio_registry::UnavailableReason::NotInRegistry,
                    ),
                ),
            ]);
            sidebar
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let events = tests_support::collect_events(&sidebar_entity, &mut cx);

        right_click_row(&mut cx, "sidebar-row-1");
        assert!(
            cx.debug_bounds("sidebar-context-chat-agent-codex")
                .is_none(),
            "the agents stay folded until New Chat is chosen"
        );

        let new_chat = cx
            .debug_bounds("sidebar-context-item-new-chat")
            .expect("the context menu exposes New Chat");
        cx.simulate_click(new_chat.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("sidebar-context-menu").is_some(),
            "New Chat expands the menu instead of closing it"
        );
        assert!(
            !events
                .borrow()
                .iter()
                .any(|event| matches!(event, SidebarEvent::ContextAction { .. })),
            "expanding New Chat opens nothing yet"
        );
        assert!(
            cx.debug_bounds("sidebar-context-chat-agent-codex")
                .is_some()
        );
        assert!(
            cx.debug_bounds("sidebar-context-chat-agent-pi").is_some(),
            "a Sirio-managed install is offered"
        );
        assert!(
            cx.debug_bounds("sidebar-context-chat-agent-claude")
                .is_none(),
            "an agent with no launchable source is not offered"
        );
        assert!(
            cx.debug_bounds("sidebar-context-chat-agent-opencode")
                .is_none(),
            "an agent the host reported nothing for is not offered"
        );
        assert!(
            cx.debug_bounds("sidebar-context-chat-other-agents")
                .is_some(),
            "the route to another agent stays under the ones available"
        );

        let codex = cx
            .debug_bounds("sidebar-context-chat-agent-codex")
            .expect("Codex is drawn");
        cx.simulate_click(codex.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            events.borrow().iter().any(|event| matches!(
                event,
                SidebarEvent::ContextAction {
                    target: SidebarContextTarget::Worktree { path, .. },
                    action: SidebarContextAction::NewChatAgent("codex"),
                } if *path == repo
            )),
            "choosing an agent names it and the right-clicked worktree"
        );
        assert!(
            cx.debug_bounds("sidebar-context-menu").is_none(),
            "a chosen agent closes the menu"
        );
    }

    /// With no agent able to launch a chat, New Chat still expands — to the
    /// "Other agents…" route the + menu offers, which asks the host for
    /// Settings → Agents instead of leaving an empty list.
    #[gpui::test]
    async fn context_menu_new_chat_without_launchable_agents_routes_to_agent_settings(
        cx: &mut gpui::TestAppContext,
    ) {
        let repo = scratch_repo("context-menu-chat-empty");
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo.clone())));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let events = tests_support::collect_events(&sidebar_entity, &mut cx);

        right_click_row(&mut cx, "sidebar-row-1");
        let new_chat = cx
            .debug_bounds("sidebar-context-item-new-chat")
            .expect("the context menu exposes New Chat");
        cx.simulate_click(new_chat.center(), Modifiers::none());
        cx.run_until_parked();

        for selector in [
            "sidebar-context-chat-agent-claude",
            "sidebar-context-chat-agent-codex",
            "sidebar-context-chat-agent-opencode",
            "sidebar-context-chat-agent-pi",
            "sidebar-context-chat-agent-omp",
        ] {
            assert!(
                cx.debug_bounds(selector).is_none(),
                "{selector} is offered with no launch source"
            );
        }
        let empty = cx
            .debug_bounds("sidebar-context-chat-empty")
            .expect("the empty state names the way to another agent");
        cx.simulate_click(empty.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            events.borrow().iter().any(|event| matches!(
                event,
                SidebarEvent::ContextAction {
                    target: SidebarContextTarget::Worktree { .. },
                    action: SidebarContextAction::OpenAgentSettings,
                }
            )),
            "the empty state asks the host for Settings → Agents"
        );
        assert!(
            cx.debug_bounds("sidebar-context-menu").is_none(),
            "leaving for Settings closes the menu"
        );
    }

    #[gpui::test]
    async fn drawn_project_context_menu_offers_refresh_project(cx: &mut gpui::TestAppContext) {
        let repo = scratch_repo("context-menu-refresh-project");
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| {
            Sidebar::from_projects(
                vec![SidebarProject {
                    id: "refresh-project".into(),
                    name: "refresh-project".into(),
                    is_git: true,
                    root_path: repo.clone(),
                    worktrees: vec![SidebarWorktree {
                        branch: "main".into(),
                        path: repo.clone(),
                        is_primary: true,
                        missing: false,
                        comment: None,
                    }],
                }],
                cx,
            )
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let row = cx
            .debug_bounds("sidebar-row-0")
            .expect("the project row is drawn");
        cx.simulate_event(MouseDownEvent {
            position: row.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: row.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("sidebar-context-item-refresh-project")
                .is_some(),
            "the project context menu exposes Refresh Project"
        );
    }

    #[gpui::test]
    async fn right_click_context_menu_follows_pointer_and_escape_dismisses(
        cx: &mut gpui::TestAppContext,
    ) {
        let repo = scratch_repo("context-menu-pointer");
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo.clone())));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let row = cx
            .debug_bounds("sidebar-row-1")
            .expect("the worktree row is drawn");
        let click = point(row.origin.x + px(100.0), row.origin.y + px(10.0));
        cx.simulate_event(MouseDownEvent {
            position: click,
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: click,
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();

        let menu = cx
            .debug_bounds("sidebar-context-menu")
            .expect("right-click draws the context menu");
        assert!(
            menu.left() >= click.x - px(8.0) && menu.left() <= click.x + px(8.0),
            "context menu left edge should follow the pointer: menu={:?}, click={click:?}",
            menu
        );
        assert!(
            menu.top() >= click.y - px(8.0) && menu.top() <= click.y + px(8.0),
            "context menu top edge should follow the pointer: menu={:?}, click={click:?}",
            menu
        );
        let context_menu_focus = cx.update(|window, cx| {
            window
                .root::<Sidebar>()
                .flatten()
                .expect("sidebar root")
                .read(cx)
                .context_menu_focus
                .clone()
        });
        let focused = cx.update(|window, cx| window.focused(cx));
        assert_eq!(
            focused,
            Some(context_menu_focus),
            "the context menu focus handle owns keyboard focus"
        );

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("sidebar-context-menu").is_none(),
            "Escape closes the context menu"
        );
    }

    /// A menu opened where the pointer is must still fit the window: a
    /// right-click a couple of pixels from the bottom-right corner puts the
    /// whole 280px card where the corner cannot hold it, and it is the
    /// layer's window snap that brings it back inside, with the margin
    /// the other floating layers keep from the edge.
    #[gpui::test]
    async fn a_context_menu_opened_at_the_window_corner_stays_inside_the_window(
        cx: &mut gpui::TestAppContext,
    ) {
        let repo = scratch_repo("context-menu-corner");
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo.clone())));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        // The shortened window below must still hold the 150px card inside
        // its margin; the filter's height above the row is what makes it.
        click_control(&mut cx, "sidebar-search");

        // A window that ends 1px past the row's bottom-right corner, so the
        // click that opens the menu lands 2px from the window's corner. The
        // panel is wider than the 280px card, so the card can fit inside the
        // window's margin at all.
        cx.update(|window, cx| {
            let sidebar = window.root::<Sidebar>().flatten().expect("sidebar root");
            sidebar.update(cx, |sidebar, cx| sidebar.set_panel_width(400.0, cx));
        });
        cx.run_until_parked();
        let row = cx
            .debug_bounds("sidebar-row-1")
            .expect("the worktree row is drawn");
        cx.simulate_resize(size(row.right() + px(1.0), row.bottom() + px(1.0)));
        cx.run_until_parked();
        let row = cx
            .debug_bounds("sidebar-row-1")
            .expect("the worktree row is drawn in the smaller window");
        let corner = point(row.right() - px(1.0), row.bottom() - px(1.0));
        let viewport = cx.update(|window, _| window.viewport_size());
        assert!(
            viewport.width - corner.x <= px(2.5) && viewport.height - corner.y <= px(2.5),
            "the click is 2px from the window's corner: {corner:?} in {viewport:?}"
        );
        cx.simulate_event(MouseDownEvent {
            position: corner,
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: corner,
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();

        let menu = cx
            .debug_bounds("sidebar-context-menu")
            .expect("right-click draws the context menu");
        let inset = px(8.0);
        assert!(
            menu.left() >= inset
                && menu.top() >= inset
                && menu.right() <= viewport.width - inset
                && menu.bottom() <= viewport.height - inset,
            "the menu lies inside the window inset by {inset:?}: menu={menu:?}, window={viewport:?}"
        );
    }

    /// The context menu's "Remove Worktree" is a real removal (not just an
    /// event nobody outside sidebar.rs would act on), gated by the same
    /// confirmation dialog as the hover-x.
    #[gpui::test]
    async fn right_click_context_menu_remove_worktree_asks_for_confirmation_then_removes(
        cx: &mut gpui::TestAppContext,
    ) {
        // See remove_button_removes_the_worktree's identical comment: widen
        // the git-call timeout so a loaded machine can't turn this into a
        // flake.
        // SAFETY: test process; the only reader is the crate's per-call
        // `SIRIO_GIT_TIMEOUT_MS` lookup.
        unsafe { std::env::set_var("SIRIO_GIT_TIMEOUT_MS", "120000") };
        let repo = scratch_repo("context-menu-remove");
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo.clone())));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        // The repo's sole (primary) worktree can't be git-worktree-removed;
        // create a second one through the prompt, matching
        // remove_button_removes_the_worktree's setup, and remove that one.
        click_section_add(&mut cx);
        cx.simulate_input("to-remove");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let row_id = sidebar_entity
            .read_with(&cx, |sidebar, _| {
                sidebar
                    .rows
                    .iter()
                    .find(|row| row.kind == RowKind::Worktree && row.title == "to-remove")
                    .map(|row| row.id)
            })
            .expect("the new worktree row exists");
        let row_selector: &'static str =
            Box::leak(format!("sidebar-row-{row_id}").into_boxed_str());

        let row = cx
            .debug_bounds(row_selector)
            .expect("the new worktree row is drawn");
        cx.simulate_event(MouseDownEvent {
            position: row.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: row.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();

        let remove = cx
            .debug_bounds("sidebar-context-item-remove-worktree-context")
            .expect("the context menu exposes Remove Worktree");
        cx.simulate_click(remove.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(cx.has_pending_prompt(), "removal asks for confirmation");
        cx.simulate_prompt_answer("Remove");
        cx.run_until_parked();
        cx.condition(&sidebar_entity, |sidebar, _cx| {
            !sidebar
                .rows
                .iter()
                .any(|row| row.kind == RowKind::Worktree && row.title == "to-remove")
        })
        .await;
    }

    /// An empty prompt field shows its placeholder from the *start*.
    ///
    /// #208 kept the text inside the field, but by routing the placeholder
    /// through `caret::field_value`, which scrolls a value so its tail stays
    /// under the caret. A hint is not being typed into: clipped from the
    /// start, "base branch (optional, defaults to HEAD)" read as "branch
    /// (optional, defaults to HEAD)" and "location (optional, defaults next
    /// to project)" as "ı (optional, defaults next to project)" — the one
    /// word that says what the field is for was the word cut off.
    ///
    /// `-placeholder` is the hint's own run, not the clipped wrapper
    /// `-text` is on: the wrapper always sits inside the field, whichever
    /// end it hides. The branch field opens focused and hides its hint, so
    /// the two unfocused fields are the ones read here.
    #[gpui::test]
    async fn prompt_placeholder_is_read_from_its_start(cx: &mut gpui::TestAppContext) {
        let repo = scratch_repo("placeholder-start");

        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo.clone())));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        click_section_add(&mut cx);

        for (id, run_id) in [
            ("worktree-prompt-base", "worktree-prompt-base-placeholder"),
            (
                "worktree-prompt-location",
                "worktree-prompt-location-placeholder",
            ),
        ] {
            let field = cx
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("the `{id}` field is drawn"));
            let run = cx
                .debug_bounds(run_id)
                .unwrap_or_else(|| panic!("the `{id}` placeholder is drawn"));

            assert!(
                run.left() >= field.left(),
                "`{id}`: the placeholder's start is in view, not scrolled off to the left: run={run:?} field={field:?}"
            );
            assert!(
                run.right() <= field.right(),
                "`{id}`: the placeholder is truncated to the field, not laid out past it: run={run:?} field={field:?}"
            );
        }
    }

    #[gpui::test]
    async fn new_worktree_prompt_creates_a_real_worktree(cx: &mut gpui::TestAppContext) {
        let repo = scratch_repo("create");

        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo.clone())));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        // The New Worktree row is offered for the git project.
        click_section_add(&mut cx);

        // The branch-name prompt opens.
        assert!(
            cx.debug_bounds("worktree-prompt").is_some(),
            "clicking New Worktree opens the prompt"
        );

        // Type the branch (a slash, exercising the nested-directory case)
        // and confirm with Enter.
        cx.simulate_input("feature/login");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        // The worktree row appears in the tree without a refresh.
        let created = cx
            .update(|window, cx| {
                let sidebar = window
                    .root::<Sidebar>()
                    .flatten()
                    .expect("sidebar root")
                    .read(cx);
                sidebar
                    .rows
                    .iter()
                    .find(|row| row.kind == RowKind::Worktree && row.title == "feature/login")
                    .cloned()
            })
            .expect("the new worktree row was inserted");
        assert!(created.selected, "the new row is selected");

        // And the real repository agrees: porcelain reports the worktree on
        // the new branch, at the derived path.
        let derived = derive_worktree_path(
            &resolve_parent_directory(&repo, None),
            "sirio",
            "feature/login",
        );
        let porcelain = porcelain(&repo);
        assert!(
            porcelain.contains(&format!("worktree {}", porcelain_spelling(&derived))),
            "porcelain reports the created worktree at the derived path \
             ({}):\n{porcelain}",
            porcelain_spelling(&derived)
        );
        assert!(
            porcelain.contains("branch refs/heads/feature/login"),
            "porcelain reports the new branch:\n{porcelain}"
        );
    }

    /// F-CORE-DOM-02: a project's pinned "Default Worktree Base" and
    /// "Worktree Location" (pushed in the same way a live host applies them
    /// after a restore — via `set_project_worktree_defaults`, exactly what
    /// `refresh_sidebar` does) must be honoured by "New Worktree…" when its
    /// own one-off Base/Location fields are left blank, mirroring the Swift
    /// app's `WorktreeDefaults.resolveBase`/`resolveParentDirectory`
    /// (explicit per-project override wins; there is no separate per-dialog
    /// field in Swift at all). Before this fix, `begin_worktree_prompt`
    /// never read `project_worktree_defaults`, so the pin had zero effect on
    /// worktree creation: leaving the dialog fields blank always cut the new
    /// branch from HEAD and placed it next to the project, no matter what
    /// was pinned in Project Settings.
    #[gpui::test]
    async fn new_worktree_honours_the_pinned_base_and_location_when_the_dialog_is_left_blank(
        cx: &mut gpui::TestAppContext,
    ) {
        let repo = scratch_repo("pin-base");
        // A second branch carrying a marker file `main` never gets, so the
        // created worktree's contents prove which branch it was actually
        // cut from.
        assert!(
            Command::new("git")
                .args(["checkout", "-b", "release"])
                .current_dir(&repo)
                .status()
                .expect("git")
                .success()
        );
        std::fs::write(repo.join("release-marker.txt"), "release\n").expect("write marker");
        for args in [
            vec!["add", "-A"],
            vec!["commit", "-m", "release marker"],
            vec!["checkout", "main"],
        ] {
            assert!(
                Command::new("git")
                    .args(&args)
                    .current_dir(&repo)
                    .status()
                    .expect("git")
                    .success()
            );
        }

        let location_dir = repo
            .parent()
            .expect("scratch repo has a parent directory")
            .join("pinned-location");
        std::fs::create_dir_all(&location_dir).expect("create pinned location dir");

        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| {
            Sidebar::from_projects(
                vec![SidebarProject {
                    id: "pin-project".into(),
                    name: "pin-project".into(),
                    is_git: true,
                    root_path: repo.clone(),
                    worktrees: vec![SidebarWorktree {
                        branch: "main".into(),
                        path: repo.clone(),
                        is_primary: true,
                        missing: false,
                        comment: None,
                    }],
                }],
                cx,
            )
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));

        // Simulate the host re-applying the persisted pin, the same call
        // `refresh_sidebar` makes after a restore or a settings save.
        cx.update(|_, cx| {
            sidebar.update(cx, |sidebar, cx| {
                sidebar.set_project_worktree_defaults(
                    "pin-project",
                    Some("release".to_string()),
                    Some(location_dir.to_string_lossy().into_owned()),
                    cx,
                );
            });
        });
        cx.run_until_parked();

        click_section_add(&mut cx);

        // Type only the branch name; leave the dialog's own Base and
        // Location fields untouched (its placeholder describes them as
        // optional).
        cx.simulate_input("cleanbase1");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        let expected_path = location_dir.join("pin-project-cleanbase1");
        assert!(
            expected_path.is_dir(),
            "the pinned Worktree Location override placed the new worktree at {} \
             instead of the project's sibling directory",
            expected_path.display()
        );
        assert!(
            expected_path.join("release-marker.txt").is_file(),
            "the new worktree was cut from the pinned Default Worktree Base \
             ('release'), not from HEAD -- the release-only marker file must \
             be present at {}",
            expected_path.display()
        );
    }

    /// The menus' rows follow the interface size, and a label wider than its
    /// row neither wraps nor shrinks: unless the row clips it, it runs out
    /// of the card over whatever is behind the menu. At the largest size the
    /// closure menu's longest label ends inside its card, cut with an
    /// ellipsis if need be.
    #[gpui::test]
    async fn the_closure_menu_keeps_its_longest_label_inside_its_card_at_the_largest_size(
        cx: &mut gpui::TestAppContext,
    ) {
        let project_root = std::env::temp_dir();
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(|cx| Theme::set_interface_font_size(18, cx));
        let window = cx.open_window(size(px(400.0), px(400.0)), |_window, cx| {
            Sidebar::from_projects(
                vec![SidebarProject {
                    id: "closure-menu".into(),
                    name: "Project".into(),
                    is_git: true,
                    root_path: project_root.clone(),
                    worktrees: vec![
                        SidebarWorktree {
                            branch: "main".into(),
                            path: project_root.clone(),
                            is_primary: true,
                            missing: false,
                            comment: None,
                        },
                        SidebarWorktree {
                            branch: "feat/closing".into(),
                            path: project_root.join("closing"),
                            is_primary: false,
                            missing: false,
                            comment: None,
                        },
                    ],
                }],
                cx,
            )
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let row_id = sidebar_entity
            .read_with(&cx, |sidebar, _| {
                sidebar
                    .rows
                    .iter()
                    .find(|row| row.kind == RowKind::Worktree && !row.is_primary)
                    .map(|row| row.id)
            })
            .expect("the removable worktree row exists");
        let row_selector: &'static str =
            Box::leak(format!("sidebar-row-{row_id}").into_boxed_str());
        let remove_selector: &'static str =
            Box::leak(format!("remove-worktree-{row_id}").into_boxed_str());
        let row = cx
            .debug_bounds(row_selector)
            .expect("the worktree row is drawn");
        cx.simulate_mouse_move(row.center(), None, Modifiers::none());
        cx.run_until_parked();
        let remove_button = cx
            .debug_bounds(remove_selector)
            .expect("the hover-x is drawn once the row is hovered");
        cx.simulate_click(remove_button.center(), Modifiers::none());
        cx.run_until_parked();

        let card = cx
            .debug_bounds("worktree-close-menu")
            .expect("the hover-x opens the closure menu");
        let label = cx
            .debug_bounds("worktree-close-item-remove-remote-and-disk-label")
            .expect("the longest label is drawn");
        assert!(
            label.right() <= card.right(),
            "the label ends inside the card: label={label:?}, card={card:?}"
        );
    }

    /// With an upstream, the closure menu's second choice deletes the
    /// branch on the remote and then removes the checkout.
    #[gpui::test]
    async fn remove_button_menu_deletes_the_remote_branch_too(cx: &mut gpui::TestAppContext) {
        // SAFETY: test process; the only reader is the crate's per-call
        // `SIRIO_GIT_TIMEOUT_MS` lookup.
        unsafe { std::env::set_var("SIRIO_GIT_TIMEOUT_MS", "120000") };
        let repo = scratch_repo("closure-remote");
        add_bare_origin(&repo);

        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo.clone())));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        click_section_add(&mut cx);
        cx.simulate_input("to-close");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let (row_id, worktree_path) = sidebar_entity
            .read_with(&cx, |sidebar, _| {
                sidebar
                    .rows
                    .iter()
                    .find(|row| row.kind == RowKind::Worktree && row.title == "to-close")
                    .map(|row| (row.id, row.path.clone().expect("a worktree row has a path")))
            })
            .expect("the new worktree row exists");
        assert!(
            Command::new("git")
                .args(["push", "-q", "-u", "origin", "to-close"])
                .current_dir(&worktree_path)
                .status()
                .expect("git")
                .success(),
            "the fixture pushes the branch so it has an upstream"
        );
        assert!(
            remote_heads(&repo).contains("refs/heads/to-close"),
            "origin holds the branch before the removal"
        );

        let row_selector: &'static str =
            Box::leak(format!("sidebar-row-{row_id}").into_boxed_str());
        let remove_selector: &'static str =
            Box::leak(format!("remove-worktree-{row_id}").into_boxed_str());
        let row = cx
            .debug_bounds(row_selector)
            .expect("the worktree row is drawn");
        cx.simulate_mouse_move(row.center(), None, Modifiers::none());
        cx.run_until_parked();
        let remove_button = cx
            .debug_bounds(remove_selector)
            .expect("the hover-x is drawn once the row is hovered");
        cx.simulate_click(remove_button.center(), Modifiers::none());
        cx.run_until_parked();

        assert_eq!(
            sidebar_entity.read_with(&cx, |sidebar, _| sidebar
                .worktree_close_menu
                .get()
                .map(|menu| menu.remote_tracking.clone())),
            Some(RemoteTracking::Tracks(UpstreamBranch {
                remote: "origin".to_string(),
                branch: "to-close".to_string(),
            })),
            "the menu resolved the branch's upstream"
        );
        let remove_both = cx
            .debug_bounds("worktree-close-item-remove-remote-and-disk")
            .expect("the closure menu offers the remote removal");
        cx.simulate_click(remove_both.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.has_pending_prompt(), "removal asks for confirmation");
        cx.simulate_prompt_answer("Remove");
        cx.run_until_parked();

        cx.condition(&sidebar_entity, |sidebar, _cx| {
            !sidebar
                .rows
                .iter()
                .any(|row| row.kind == RowKind::Worktree && row.title == "to-close")
        })
        .await;
        assert!(
            !remote_heads(&repo).contains("refs/heads/to-close"),
            "the remote branch is gone from origin"
        );
        assert!(!worktree_path.exists(), "the checkout is gone from disk");
    }

    #[gpui::test]
    async fn remove_button_removes_the_worktree(cx: &mut gpui::TestAppContext) {
        // The sidebar's create/remove go through `sirio_git`, whose runner
        // bounds every git invocation with a 10 s deadline so a hung git can
        // never freeze the UI. On a loaded machine (parallel compiles, high
        // load average) a single `git worktree` call on a fixture repo can
        // legitimately exceed that budget, which turns a healthy test into a
        // flake. Widen the budget for this process — the production default
        // is untouched; the override only applies while this variable is set.
        // SAFETY: test process; the only reader is the crate's per-call
        // `SIRIO_GIT_TIMEOUT_MS` lookup, and a wider budget can only turn a
        // would-be timeout into a pass.
        unsafe { std::env::set_var("SIRIO_GIT_TIMEOUT_MS", "120000") };
        let repo = scratch_repo("remove");

        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo.clone())));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        // Create the worktree through the prompt so its row exists.
        click_section_add(&mut cx);
        cx.simulate_input("to-remove");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let row_id = sidebar_entity
            .read_with(&cx, |sidebar, _| {
                sidebar
                    .rows
                    .iter()
                    .find(|row| row.kind == RowKind::Worktree && row.title == "to-remove")
                    .map(|row| row.id)
            })
            .expect("the created worktree row exists");
        let row_selector: &'static str =
            Box::leak(format!("sidebar-row-{row_id}").into_boxed_str());
        let remove_selector: &'static str =
            Box::leak(format!("remove-worktree-{row_id}").into_boxed_str());
        let row = cx
            .debug_bounds(row_selector)
            .expect("the created worktree row is drawn");
        cx.simulate_mouse_move(row.center(), None, Modifiers::none());
        cx.run_until_parked();
        let remove_button = cx
            .debug_bounds(remove_selector)
            .expect("the remove control is drawn")
            .center();
        cx.simulate_click(remove_button, Modifiers::none());
        cx.run_until_parked();

        // The x opens the closure menu; "Remove from disk" leads to the
        // confirmation dialog, which is where the removal is decided.
        let remove_from_disk = cx
            .debug_bounds("worktree-close-item-remove-disk")
            .expect("the closure menu offers removing from disk");
        cx.simulate_click(remove_from_disk.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.has_pending_prompt(), "removal asks for confirmation");
        cx.simulate_prompt_answer("Remove");
        cx.run_until_parked();

        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        cx.condition(&sidebar_entity, |sidebar, _cx| {
            !sidebar
                .rows
                .iter()
                .any(|row| row.kind == RowKind::Worktree && row.title == "to-remove")
        })
        .await;

        // The row is gone from the tree and the repository agrees.
        let remaining = cx.update(|window, cx| {
            let sidebar = window
                .root::<Sidebar>()
                .flatten()
                .expect("sidebar root")
                .read(cx);
            sidebar
                .rows
                .iter()
                .filter(|row| row.kind == RowKind::Worktree)
                .map(|row| row.title.clone())
                .collect::<Vec<_>>()
        });
        assert!(
            !remaining.iter().any(|title| title == "to-remove"),
            "the removed worktree row is gone, remaining: {remaining:?}"
        );
        let porcelain = porcelain(&repo);
        assert!(
            !porcelain.contains("to-remove"),
            "porcelain no longer reports the removed worktree:\n{porcelain}"
        );
    }

    /// Hovers the worktree row titled `title`, clicks its x, and chooses
    /// "Remove from disk" — leaving the confirmation dialog up.
    fn open_remove_from_disk_dialog(cx: &mut VisualTestContext, title: &str) {
        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let row_id = sidebar_entity
            .read_with(cx, |sidebar, _| {
                sidebar
                    .rows
                    .iter()
                    .find(|row| row.kind == RowKind::Worktree && row.title == title)
                    .map(|row| row.id)
            })
            .expect("the worktree row exists");
        let row_selector: &'static str =
            Box::leak(format!("sidebar-row-{row_id}").into_boxed_str());
        let remove_selector: &'static str =
            Box::leak(format!("remove-worktree-{row_id}").into_boxed_str());
        let row = cx
            .debug_bounds(row_selector)
            .expect("the worktree row is drawn");
        cx.simulate_mouse_move(row.center(), None, Modifiers::none());
        cx.run_until_parked();
        let remove_button = cx
            .debug_bounds(remove_selector)
            .expect("the remove control is drawn")
            .center();
        cx.simulate_click(remove_button, Modifiers::none());
        cx.run_until_parked();
        let remove_from_disk = cx
            .debug_bounds("worktree-close-item-remove-disk")
            .expect("the closure menu offers removing from disk");
        cx.simulate_click(remove_from_disk.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.has_pending_prompt(), "removal asks for confirmation");
    }

    /// Cancelling the dialog is a full retreat: the row stays, git is not
    /// touched, nothing is emitted.
    #[gpui::test]
    async fn cancelling_the_removal_dialog_keeps_the_worktree(cx: &mut gpui::TestAppContext) {
        // SAFETY: see remove_button_removes_the_worktree.
        unsafe { std::env::set_var("SIRIO_GIT_TIMEOUT_MS", "120000") };
        let repo = scratch_repo("remove-cancel");
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo.clone())));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        click_section_add(&mut cx);
        cx.simulate_input("kept");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let events = tests_support::collect_events(&sidebar_entity, &mut cx);

        open_remove_from_disk_dialog(&mut cx, "kept");
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();

        let still_listed = sidebar_entity.read_with(&cx, |sidebar, _| {
            sidebar
                .rows
                .iter()
                .any(|row| row.kind == RowKind::Worktree && row.title == "kept")
        });
        assert!(still_listed, "cancelling keeps the worktree row");
        assert!(
            porcelain(&repo).contains("kept"),
            "cancelling leaves the checkout in the repository"
        );
        assert!(
            !events
                .borrow()
                .iter()
                .any(|event| matches!(event, SidebarEvent::WorktreeRemoved { .. })),
            "cancelling emits no removal"
        );
    }

    /// After the user has confirmed, a removal git cannot complete is not
    /// reported back: the row goes, the host is told, and the failure is
    /// only logged. The next catalog refresh is what restores anything
    /// genuinely still on disk.
    #[gpui::test]
    async fn a_failed_removal_stays_silent_and_drops_the_row(cx: &mut gpui::TestAppContext) {
        // SAFETY: see remove_button_removes_the_worktree.
        unsafe { std::env::set_var("SIRIO_GIT_TIMEOUT_MS", "120000") };
        let repo = scratch_repo("remove-fails");
        // A "worktree" whose directory contains the repository: git does not
        // know it, and `sirio_git`'s disk fallback refuses to delete a
        // directory holding the repository, so this removal fails for sure
        // — and deletes nothing.
        let undeletable = repo
            .parent()
            .expect("scratch repo has a parent")
            .to_path_buf();
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo.clone())));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        cx.update(|_, cx| {
            sidebar_entity.update(cx, |sidebar, cx| {
                sidebar.set_projects(
                    vec![SidebarProject {
                        id: "remove-fails".to_string(),
                        name: "remove-fails".to_string(),
                        is_git: true,
                        root_path: repo.clone(),
                        worktrees: vec![
                            SidebarWorktree {
                                branch: "main".to_string(),
                                path: repo.clone(),
                                is_primary: true,
                                missing: false,
                                comment: None,
                            },
                            SidebarWorktree {
                                branch: "doomed".to_string(),
                                path: undeletable.clone(),
                                is_primary: false,
                                missing: false,
                                comment: None,
                            },
                        ],
                    }],
                    cx,
                );
            });
        });
        let events = tests_support::collect_events(&sidebar_entity, &mut cx);
        cx.run_until_parked();

        open_remove_from_disk_dialog(&mut cx, "doomed");
        cx.simulate_prompt_answer("Remove");
        cx.run_until_parked();

        cx.condition(&sidebar_entity, |sidebar, _cx| {
            !sidebar
                .rows
                .iter()
                .any(|row| row.kind == RowKind::Worktree && row.title == "doomed")
        })
        .await;
        assert!(undeletable.exists(), "the guarded directory is untouched");
        sidebar_entity.read_with(&cx, |sidebar, _| {
            assert_eq!(sidebar.notice(), None, "the failure is not shown");
        });
        assert!(
            events.borrow().iter().any(|event| matches!(
                event,
                SidebarEvent::WorktreeRemoved { path, .. } if *path == undeletable
            )),
            "the host is told the worktree is gone"
        );
    }

    /// The shell lets the panel be dragged across its whole range, and the
    /// sidebar did not notice: every row was laid out against a fixed 325
    /// and the panel's `overflow_hidden` cut off the difference. At the
    /// floor of the day — 160, before the rows themselves set it — that read
    /// as a worktree name ending mid-word with no ellipsis: the text was not
    /// overflowing its row, the row was overflowing the panel.
    #[gpui::test]
    async fn rows_follow_the_panel_width(cx: &mut gpui::TestAppContext) {
        let repo = scratch_repo("panel-width");

        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo)));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));

        let wide = cx
            .debug_bounds("sidebar-row-0")
            .expect("the first project row")
            .size
            .width;

        cx.update(|_, cx| {
            sidebar.update(cx, |sidebar, cx| {
                sidebar.set_panel_width(DEFAULT_SIDEBAR_WIDTH - 125.0, cx);
            });
        });
        cx.run_until_parked();

        let narrow = cx
            .debug_bounds("sidebar-row-0")
            .expect("the first project row")
            .size
            .width;

        assert_eq!(
            f32::from(wide) - f32::from(narrow),
            125.0,
            "the row must give back exactly what the panel took"
        );
    }

    #[gpui::test]
    async fn clicking_a_worktree_row_reports_selection_to_the_host(cx: &mut gpui::TestAppContext) {
        let repo = scratch_repo("select");

        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, Some(repo.clone())));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let collected = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&sidebar_entity, move |_, event: &SidebarEvent, _| {
                collected.borrow_mut().push(event.clone());
            })
            .detach();
        });

        // The fixture's worktree rows carry no path; give the first one a
        // real checkout path so the click has something to report.
        let worktree_path = repo.join("sirio-main");
        cx.update(|_, cx| {
            sidebar_entity.update(cx, |sidebar, cx| {
                if let Some(row) = sidebar
                    .rows
                    .iter_mut()
                    .find(|row| row.kind == RowKind::Worktree)
                {
                    row.path = Some(worktree_path.clone());
                }
                cx.notify();
            })
        });
        let row_bounds = cx
            .debug_bounds("sidebar-row-1")
            .expect("the first worktree row is rendered");
        cx.simulate_click(row_bounds.center(), Modifiers::none());
        cx.run_until_parked();

        let emitted = events.borrow();
        assert!(
            emitted
                .iter()
                .any(|event| matches!(event, SidebarEvent::SelectWorktree(path) if *path == worktree_path)),
            "clicking a worktree row must emit SelectWorktree with its path, got {emitted:?}"
        );

        // The host answers by confirming the selection; the highlight agrees.
        sidebar_entity.update(&mut cx, |sidebar, cx| {
            sidebar.set_selected_worktree(&worktree_path, cx);
        });
        let selected = cx.read(|cx| {
            sidebar_entity
                .read(cx)
                .rows
                .iter()
                .filter(|r| r.selected)
                .count()
        });
        assert_eq!(selected, 1, "exactly one row stays selected");
    }

    /// F-PRJ-03: picking a non-git folder through Open Project prompts
    /// before adding it. "Initialize Git" must leave a real `.git` behind
    /// (not just claim to) and then still emit AddProject.
    #[gpui::test]
    async fn open_project_initialize_git_creates_a_real_repo_then_adds(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let picked = std::env::temp_dir().join(format!(
            "sirio-sidebar-test-init-git-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&picked);
        std::fs::create_dir_all(&picked).expect("create the plain (non-git) folder");
        assert!(
            !picked.join(".git").exists(),
            "the fixture folder starts with no .git"
        );

        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, None));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::<SidebarEvent>::new()));
        let collected = events.clone();
        let entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        cx.update(|_, cx| {
            cx.subscribe(&entity, move |_, event: &SidebarEvent, _cx| {
                collected.borrow_mut().push(event.clone());
            })
            .detach();
        });

        let plus_bounds = cx
            .debug_bounds("add-project")
            .expect("the + add-project control is rendered");
        cx.simulate_click(plus_bounds.center(), Modifiers::none());
        cx.run_until_parked();
        let open = cx
            .debug_bounds("add-project-open")
            .expect("open project choice");
        cx.simulate_click(open.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_path_prompt_response(|_| Some(vec![picked.clone()]));
        cx.run_until_parked();

        cx.simulate_prompt_answer("Initialize Git");
        cx.run_until_parked();

        assert!(
            picked.join(".git").is_dir(),
            "Initialize Git must leave a real .git behind, not just claim to"
        );
        let emitted = events.borrow();
        assert!(
            emitted.iter().any(|event| matches!(
                event,
                SidebarEvent::AddProject { path, .. } if *path == picked
            )),
            "after initializing git the folder is still added, got {emitted:?}"
        );

        let _ = std::fs::remove_dir_all(&picked);
    }

    #[gpui::test]
    async fn add_project_menu_open_choice_reports_the_chosen_directory(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, None));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let collected = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&sidebar_entity, move |_, event: &SidebarEvent, _| {
                collected.borrow_mut().push(event.clone());
            })
            .detach();
        });

        let picked = std::env::temp_dir().join("sirio-picked-project");
        let plus_bounds = cx
            .debug_bounds("add-project")
            .expect("the + add-project control is rendered");
        cx.simulate_click(plus_bounds.center(), Modifiers::none());
        cx.run_until_parked();

        for selector in [
            "add-project-open",
            "add-project-clone",
            "add-project-create",
        ] {
            assert!(
                cx.debug_bounds(selector).is_some(),
                "the + menu offers {selector}"
            );
        }
        let open = cx
            .debug_bounds("add-project-open")
            .expect("open project choice");
        cx.simulate_click(open.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.did_prompt_for_paths(),
            "Open Project must open the platform folder picker"
        );

        // The picker is a directory chooser, not a file chooser.
        cx.simulate_path_prompt_response(|options| {
            assert!(
                options.directories && !options.files && !options.multiple,
                "the add-project picker asks for one directory"
            );
            Some(vec![picked.clone()])
        });
        cx.run_until_parked();

        // F-PRJ-03: the picked directory has no `.git`, so it gets the
        // confirmation prompt before being added — answer "Add without Git"
        // to reach the same AddProject outcome this test asserts.
        cx.simulate_prompt_answer("Add without Git");
        cx.run_until_parked();

        let emitted = events.borrow();
        assert!(
            emitted.iter().any(|event| matches!(
                event,
                SidebarEvent::AddProject { path, .. } if *path == picked
            )),
            "the chosen directory must be emitted as AddProject, got {emitted:?}"
        );
    }

    #[gpui::test]
    async fn dragging_project_rows_reorders_the_live_sidebar_block(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let projects = vec![
            SidebarProject {
                id: "first".into(),
                name: "First".into(),
                is_git: false,
                root_path: PathBuf::from("/repo/first"),
                worktrees: vec![SidebarWorktree {
                    branch: "main".into(),
                    path: PathBuf::from("/repo/first"),
                    is_primary: true,
                    missing: false,
                    comment: None,
                }],
            },
            SidebarProject {
                id: "second".into(),
                name: "Second".into(),
                is_git: false,
                root_path: PathBuf::from("/repo/second"),
                worktrees: vec![SidebarWorktree {
                    branch: "main".into(),
                    path: PathBuf::from("/repo/second"),
                    is_primary: true,
                    missing: false,
                    comment: None,
                }],
            },
        ];
        let window = cx.add_window(|_window, cx| Sidebar::from_projects(projects, cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let row_ids = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window
                    .root::<Sidebar>()
                    .flatten()
                    .expect("sidebar root")
                    .read(cx)
                    .rows
                    .iter()
                    .map(|row| row.id)
                    .collect::<Vec<_>>()
            })
        };
        let first = cx.debug_bounds("sidebar-row-0").expect("first project row");
        let second = cx
            .debug_bounds("sidebar-row-1000")
            .expect("second project row");
        cx.simulate_event(MouseDownEvent {
            position: first.center(),
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseMoveEvent {
            position: point(first.center().x + px(30.0), first.center().y),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::none(),
        });
        cx.simulate_event(MouseMoveEvent {
            position: second.center(),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::none(),
        });
        cx.simulate_event(MouseUpEvent {
            position: second.center(),
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();

        let after = row_ids(&mut cx);
        assert_eq!(after.first().copied(), Some(1000));
        assert_eq!(after.get(2).copied(), Some(0));
    }

    /// F-CORE-ACT-17 + F-CORE-ACT-18, drawn: the three facts a worktree row
    /// has to carry read as three separate things, the way the Swift
    /// original divides them.
    ///
    /// * The **branch glyph** stays put whatever the agents are doing —
    ///   `App/SidebarView.swift:361` draws `arrow.triangle.branch` beside
    ///   the branch name unconditionally. The port had been replacing it
    ///   with the agent's brand mark, which erased the git-ness of the row
    ///   and stated the agent twice.
    /// * The **status indicator** is the only thing the agent identity
    ///   touches, and only as a tint — `WorktreeStatusGlyph(status:agentId:)`
    ///   passes `agentId` to nothing but `RunningDots(color:)`.
    /// * The **trailing badge** is the one place a brand mark appears, one
    ///   per running agent, in the order handed over (catalog order).
    #[gpui::test]
    async fn drawn_worktree_row_keeps_its_branch_glyph_and_tints_one_status_indicator(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, None));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("sidebar-worktree-mark-1-git-branch")
                .is_some(),
            "an agent-less worktree row draws the branch glyph"
        );
        assert!(
            cx.debug_bounds("sidebar-running-agents-1").is_none(),
            "no running agents means no trailing badge at all"
        );

        let entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        entity.update(&mut cx, |sidebar, cx| {
            sidebar.set_worktree_activity(
                1,
                Some(ActivityStatus::Running),
                Some(AgentBrandColor::Claude),
                vec![
                    AgentMark {
                        icon: Icon::ClaudeCode,
                        brand: AgentBrandColor::Claude,
                    },
                    AgentMark {
                        icon: Icon::Codex,
                        brand: AgentBrandColor::Codex,
                    },
                ],
                cx,
            );
        });
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("sidebar-worktree-mark-1-git-branch")
                .is_some(),
            "the branch glyph is a property of the row, not of the agents in it"
        );
        assert!(
            cx.debug_bounds("sidebar-worktree-mark-1-claude-mark")
                .is_none(),
            "the agent's brand mark never takes the branch glyph's place"
        );
        assert!(
            cx.debug_bounds("sidebar-status-running-1").is_some(),
            "a running worktree draws the travelling bloom, not nothing"
        );
        assert!(cx.debug_bounds("sidebar-row-1").is_some());

        // The badge is strictly the `.running` set: a worktree that goes
        // quiet loses it, and the travelling bloom stops at full.
        entity.update(&mut cx, |sidebar, cx| {
            sidebar.set_worktree_activity(1, Some(ActivityStatus::Done), None, Vec::new(), cx);
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-row-1").is_some());
        assert!(cx.debug_bounds("sidebar-status-running-1").is_none());
        assert!(cx.debug_bounds("sidebar-status-settled-1").is_some());
        assert!(
            cx.debug_bounds("sidebar-status-dot-1").is_none(),
            "the leading status column is gone: the bloom is the only glyph"
        );
        assert!(
            cx.debug_bounds("sidebar-worktree-mark-1-git-branch")
                .is_some()
        );
    }

    /// A linked worktree has a hover-only close control that the primary
    /// checkout does not. That control must not leave the running-agent badge
    /// inset from the row's trailing edge while it is hidden.
    #[gpui::test]
    async fn running_agent_badges_share_one_trailing_edge_across_worktrees(
        cx: &mut gpui::TestAppContext,
    ) {
        let project_root = PathBuf::from("/tmp/sidebar-running-agent-alignment");
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| {
            Sidebar::from_projects(
                vec![SidebarProject {
                    id: "agent-alignment".into(),
                    name: "Agent Alignment".into(),
                    is_git: true,
                    root_path: project_root.clone(),
                    worktrees: vec![
                        SidebarWorktree {
                            branch: "main".into(),
                            path: project_root.join("main"),
                            is_primary: true,
                            missing: false,
                            comment: None,
                        },
                        SidebarWorktree {
                            branch: "feature".into(),
                            path: project_root.join("feature"),
                            is_primary: false,
                            missing: false,
                            comment: None,
                        },
                    ],
                }],
                cx,
            )
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        let entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        entity.update(&mut cx, |sidebar, cx| {
            for row_id in [1, 2] {
                sidebar.set_worktree_activity(
                    row_id,
                    Some(ActivityStatus::Running),
                    Some(AgentBrandColor::Claude),
                    vec![AgentMark {
                        icon: Icon::ClaudeCode,
                        brand: AgentBrandColor::Claude,
                    }],
                    cx,
                );
            }
        });
        cx.run_until_parked();

        let primary = cx
            .debug_bounds("sidebar-status-running-1")
            .expect("the primary worktree has a running status");
        let linked = cx
            .debug_bounds("sidebar-status-running-2")
            .expect("the linked worktree has a running status");
        assert_eq!(
            linked.right(),
            primary.right(),
            "every worktree's running status keeps the same card alignment"
        );
    }

    /// The seam this port had one level down from the worktree card: a pane
    /// whose agent is identified **after** it started must change the *tab*
    /// row's mark, not only the worktree row's.
    ///
    /// The reference's `WorkspaceTabIcon` reads
    /// `model.agentActivity.paneAgents[paneId]` at render time, so a Claude
    /// the user launched by hand in a plain terminal — identified by Layer B
    /// from its OSC title, or by Layer D from its process name, which is how
    /// every agent Sirio did not spawn gets identified — shows its brand
    /// mark as soon as it is known. This port took the mark from a field
    /// fixed at spawn, so those tab pills kept the generic terminal glyph
    /// forever while the worktree row above them already showed the brand.
    #[gpui::test]
    async fn drawn_tab_row_takes_the_mark_an_agent_earns_after_spawn(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, None));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let plain_terminal = || SidebarTab {
            tab: SidebarTabRef::Open(7),
            title: "Terminal".into(),
            selected: false,
            kind: TabKind::Terminal,
            agent: None,
            persistence_id: "test-tab-7".into(),
            status: None,
            last_event_at: None,
            unread: false,
        };
        entity.update(&mut cx, |sidebar, cx| {
            sidebar.set_worktree_tabs(1, vec![plain_terminal()], cx);
        });
        cx.run_until_parked();

        // `TAB_ROW_ID_OFFSET + 7`, spelled out: `debug_bounds` wants a
        // `&'static str`, and a leaked format! per assertion reads worse
        // than the two constants this test actually needs.
        assert_eq!(TAB_ROW_ID_OFFSET + 7, 1_000_007);
        const GENERIC: &str = "sidebar-pill-mark-1-0-terminal";
        const CLAUDE: &str = "sidebar-pill-mark-1-0-claude-mark";

        assert!(
            cx.debug_bounds(GENERIC).is_some(),
            "an unidentified terminal keeps the generic surface glyph"
        );
        assert!(cx.debug_bounds(CLAUDE).is_none(), "and nothing else");

        // Layer B lands. Everything else about the tab is unchanged — same
        // id, same kind, same title, same selection — which is exactly the
        // case a diff that ignored the mark would swallow.
        entity.update(&mut cx, |sidebar, cx| {
            sidebar.set_worktree_tabs(
                1,
                vec![SidebarTab {
                    agent: AgentMark::for_agent_id("claude"),
                    ..plain_terminal()
                }],
                cx,
            );
        });
        cx.run_until_parked();

        assert!(
            cx.debug_bounds(CLAUDE).is_some(),
            "an agent identified after spawn changes the tab pill's mark on screen"
        );
        assert!(
            cx.debug_bounds(GENERIC).is_none(),
            "the generic glyph gives way rather than being drawn alongside"
        );

        // ...and it goes away again when the identity does, so this is a
        // live read and not a one-way latch.
        entity.update(&mut cx, |sidebar, cx| {
            sidebar.set_worktree_tabs(1, vec![plain_terminal()], cx);
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds(GENERIC).is_some(),
            "losing the identity restores the surface glyph"
        );
    }

    /// The third face of the same collision, and the one that outlived the
    /// first fix: a tab pill with **no** agent.
    ///
    /// `running_tint_never_equals_a_status_colour_and_names_the_agent` pins
    /// the branded half. The unbranded half fell back to `tab_needs_input`,
    /// so a plain terminal row and an agent waiting on an answer were the
    /// same amber — the very thing that test exists to forbid, one branch
    /// over.
    #[test]
    fn a_pill_without_an_agent_never_borrows_the_needs_input_amber() {
        for theme in [Theme::dark(), Theme::light()] {
            let plain = Sidebar::pill_icon_color(None, theme);
            assert_eq!(
                plain, theme.ely.fg_muted,
                "a pill with no agent takes the row grey"
            );
            assert_ne!(
                plain, theme.ely.warning,
                "an idle pill must not wear the colour of one waiting on an answer"
            );
            assert_eq!(
                Sidebar::pill_icon_color(Some(AgentBrandColor::Codex), theme),
                gpui::Hsla::from(AgentBrandColor::Codex.color()),
                "a branded mark is drawn in its brand"
            );
        }
    }

    /// The status table itself. `Idle` and no status both draw nothing --
    /// that half is inherited from `SidebarGlyphKind.forStatus` in
    /// `Packages/TillerCore/Sources/TillerCore/SidebarGlyph.swift`, and both
    /// of its rows had once been inverted, so an idle worktree was
    /// pixel-identical to one waiting on an answer and a busy one looked
    /// empty. The other half is Sirio's: one bloom, travelling or stopped.
    #[test]
    fn the_status_table_is_one_bloom_travelling_or_stopped() {
        let theme = Theme::light();
        assert_eq!(
            RowStatusGlyph::for_status(None, theme),
            RowStatusGlyph::None
        );
        assert_eq!(
            RowStatusGlyph::for_status(Some(ActivityStatus::Idle), theme),
            RowStatusGlyph::None,
            "nil status draws no glyph -- and Idle is the Rust name for it"
        );
        assert_eq!(
            RowStatusGlyph::for_status(Some(ActivityStatus::Running), theme),
            RowStatusGlyph::Running(theme.ely.success)
        );
        assert_eq!(
            RowStatusGlyph::for_status(Some(ActivityStatus::Done), theme),
            RowStatusGlyph::Settled(theme.ely.success)
        );
        assert_eq!(
            RowStatusGlyph::for_status(Some(ActivityStatus::NeedsInput), theme),
            RowStatusGlyph::Settled(theme.ely.warning)
        );
        assert_eq!(
            RowStatusGlyph::for_status(Some(ActivityStatus::Error), theme),
            RowStatusGlyph::Settled(theme.ely.danger)
        );
        assert_ne!(
            RowStatusGlyph::for_status(Some(ActivityStatus::Idle), theme),
            RowStatusGlyph::for_status(Some(ActivityStatus::NeedsInput), theme),
            "an idle worktree must not look like one that needs input"
        );
    }

    /// F-CORE-ACT-22, drawn: the host's urgency order actually moves the
    /// worktree cards on screen, and each card takes its pill group with it.
    #[gpui::test]
    async fn drawn_worktree_order_moves_a_row_with_its_tab_rows(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let project = SidebarProject {
            id: "project".into(),
            name: "Project".into(),
            is_git: true,
            root_path: PathBuf::from("/repo/project"),
            worktrees: (0..3)
                .map(|index| SidebarWorktree {
                    branch: format!("branch-{index}"),
                    path: PathBuf::from(format!("/repo/project-{index}")),
                    is_primary: index == 0,
                    missing: false,
                    comment: None,
                })
                .collect(),
        };
        let window = cx.add_window(|_window, cx| Sidebar::from_projects(vec![project], cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        entity.update(&mut cx, |sidebar, cx| {
            sidebar.set_worktree_tabs(
                3,
                vec![SidebarTab {
                    tab: SidebarTabRef::Open(7),
                    title: "Claude Code".into(),
                    selected: true,
                    kind: TabKind::Terminal,
                    agent: AgentMark::for_agent_id("claude"),
                    persistence_id: "test-tab-7".into(),
                    status: None,
                    last_event_at: None,
                    unread: false,
                }],
                cx,
            );
        });
        cx.run_until_parked();

        let before = cx
            .debug_bounds("sidebar-row-3")
            .expect("third worktree row");
        let first_before = cx
            .debug_bounds("sidebar-row-1")
            .expect("first worktree row");
        assert!(before.origin.y > first_before.origin.y);

        let moved = entity.update(&mut cx, |sidebar, cx| {
            sidebar.set_worktree_order(0, &[3, 1, 2], cx)
        });
        cx.run_until_parked();
        assert!(moved, "a genuine permutation reorders the rows");

        let urgent = cx
            .debug_bounds("sidebar-row-3")
            .expect("third worktree row");
        let first = cx
            .debug_bounds("sidebar-row-1")
            .expect("first worktree row");
        let second = cx
            .debug_bounds("sidebar-row-2")
            .expect("second worktree row");
        let tab_selector = "sidebar-pill-3-0";
        let tab = cx
            .debug_bounds(tab_selector)
            .expect("the moved worktree's pill");
        assert!(
            urgent.origin.y < first.origin.y && urgent.origin.y < second.origin.y,
            "the urgent worktree is drawn above both siblings"
        );
        assert!(
            first.origin.y < second.origin.y,
            "the siblings keep their manual order relative to each other"
        );
        assert!(
            tab.origin.y > urgent.origin.y && tab.origin.y < first.origin.y,
            "the worktree's pill travelled with its card"
        );

        // Idempotent: pushing the same order again changes nothing, which is
        // what makes this safe on every frame.
        let again = entity.update(&mut cx, |sidebar, cx| {
            sidebar.set_worktree_order(0, &[3, 1, 2], cx)
        });
        assert!(!again, "re-pushing the standing order is a no-op");
        // A stale or foreign order is rejected rather than half-applied.
        let stale = entity.update(&mut cx, |sidebar, cx| {
            sidebar.set_worktree_order(0, &[3, 1, 2, 99], cx)
        });
        assert!(
            !stale,
            "an order that is not a permutation of the rows is ignored"
        );
    }

    #[gpui::test]
    async fn dragging_worktree_rows_reorders_only_their_project_group(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let project = SidebarProject {
            id: "project".into(),
            name: "Project".into(),
            is_git: false,
            root_path: PathBuf::from("/repo/project"),
            worktrees: (0..3)
                .map(|index| SidebarWorktree {
                    branch: format!("branch-{index}"),
                    path: PathBuf::from(format!("/repo/project-{index}")),
                    is_primary: index == 0,
                    missing: false,
                    comment: None,
                })
                .collect(),
        };
        let window = cx.add_window(|_window, cx| Sidebar::from_projects(vec![project], cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let source = cx
            .debug_bounds("sidebar-row-1")
            .expect("first worktree row");
        let target = cx
            .debug_bounds("sidebar-row-3")
            .expect("third worktree row");
        cx.simulate_event(MouseDownEvent {
            position: source.center(),
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseMoveEvent {
            position: point(source.center().x + px(30.0), source.center().y),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::none(),
        });
        cx.simulate_event(MouseMoveEvent {
            position: target.center(),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::none(),
        });
        cx.simulate_event(MouseUpEvent {
            position: target.center(),
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();

        let worktrees = cx.update(|window, cx| {
            window
                .root::<Sidebar>()
                .flatten()
                .expect("sidebar root")
                .read(cx)
                .rows
                .iter()
                .filter(|row| row.kind == RowKind::Worktree)
                .map(|row| row.title.clone())
                .collect::<Vec<_>>()
        });
        assert_eq!(worktrees, vec!["branch-1", "branch-2", "branch-0"]);
    }

    #[gpui::test]
    async fn escape_closes_clone_repository_card(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, None));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let plus = cx.debug_bounds("add-project").expect("add project control");
        cx.simulate_click(plus.center(), Modifiers::none());
        cx.run_until_parked();
        let clone = cx
            .debug_bounds("add-project-clone")
            .expect("clone project choice");
        cx.simulate_click(clone.center(), Modifiers::none());
        cx.run_until_parked();
        let field = cx.debug_bounds("clone-url-field").expect("clone URL field");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("project-form-overlay").is_none(),
            "Escape closes the Clone Repository card"
        );
    }

    #[gpui::test]
    async fn escape_closes_create_project_card(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, None));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let plus = cx.debug_bounds("add-project").expect("add project control");
        cx.simulate_click(plus.center(), Modifiers::none());
        cx.run_until_parked();
        let create = cx
            .debug_bounds("add-project-create")
            .expect("create project choice");
        cx.simulate_click(create.center(), Modifiers::none());
        cx.run_until_parked();
        let field = cx
            .debug_bounds("create-name-field")
            .expect("create project name field");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("project-form-overlay").is_none(),
            "Escape closes the Create Project card"
        );
    }

    #[gpui::test]
    async fn backdrop_click_closes_clone_repository_card(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, None));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let plus = cx.debug_bounds("add-project").expect("add project control");
        cx.simulate_click(plus.center(), Modifiers::none());
        cx.run_until_parked();
        let clone = cx
            .debug_bounds("add-project-clone")
            .expect("clone project choice");
        cx.simulate_click(clone.center(), Modifiers::none());
        cx.run_until_parked();
        let card = cx
            .debug_bounds("project-form-card")
            .expect("clone card is drawn");
        cx.simulate_click(
            point(card.left() - px(4.0), card.center().y),
            Modifiers::none(),
        );
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("project-form-overlay").is_none(),
            "clicking outside Clone Repository closes the card"
        );
    }

    fn filter_fixture_window(
        cx: &mut gpui::TestAppContext,
    ) -> (gpui::WindowHandle<Sidebar>, VisualTestContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, None));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        (window, cx)
    }

    /// Moves focus off the filter the way the shell does after a row click.
    fn focus_list(window: &gpui::WindowHandle<Sidebar>, cx: &mut VisualTestContext) {
        window
            .update(cx, |sidebar, window, cx| sidebar.tree_focus.focus(window, cx))
            .unwrap();
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn search_shows_and_focuses_the_filter(cx: &mut gpui::TestAppContext) {
        let (window, mut cx) = filter_fixture_window(cx);
        assert!(cx.debug_bounds("filter-field").is_none(), "hidden until asked");
        click_control(&mut cx, "sidebar-search");
        assert!(cx.debug_bounds("filter-field").is_some());
        let focused = window
            .update(&mut cx, |sidebar, window, _| sidebar.filter_focus.is_focused(window))
            .unwrap();
        assert!(focused, "the filter takes focus");
    }

    #[gpui::test]
    async fn escape_clears_and_hides_the_filter(cx: &mut gpui::TestAppContext) {
        let (window, mut cx) = filter_fixture_window(cx);
        click_control(&mut cx, "sidebar-search");
        cx.simulate_input("ma");
        cx.run_until_parked();
        assert_eq!(window.update(&mut cx, |s, _, _| s.filter.clone()).unwrap(), "ma");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(window.update(&mut cx, |s, _, _| s.filter.clone()).unwrap(), "");
        assert!(cx.debug_bounds("filter-field").is_none(), "the field is gone");
        let list_focused = window
            .update(&mut cx, |s, window, _| s.tree_focus.is_focused(window))
            .unwrap();
        assert!(list_focused, "focus goes to the list");
    }

    #[gpui::test]
    async fn the_filter_stays_while_it_holds_text(cx: &mut gpui::TestAppContext) {
        let (window, mut cx) = filter_fixture_window(cx);
        click_control(&mut cx, "sidebar-search");
        cx.simulate_input("t");
        cx.run_until_parked();
        focus_list(&window, &mut cx);
        assert!(
            cx.debug_bounds("filter-field").is_some(),
            "text keeps the field drawn after focus leaves"
        );
    }

    #[gpui::test]
    async fn search_hides_an_empty_filter_and_keeps_one_with_text(cx: &mut gpui::TestAppContext) {
        let (window, mut cx) = filter_fixture_window(cx);
        click_control(&mut cx, "sidebar-search");
        assert!(cx.debug_bounds("filter-field").is_some());
        click_control(&mut cx, "sidebar-search");
        assert!(cx.debug_bounds("filter-field").is_none(), "empty: hidden again");
        let list_focused = window
            .update(&mut cx, |s, window, _| s.tree_focus.is_focused(window))
            .unwrap();
        assert!(list_focused, "focus goes to the list");

        // Shown, empty and not focused: Search focuses it instead of hiding.
        click_control(&mut cx, "sidebar-search");
        focus_list(&window, &mut cx);
        click_control(&mut cx, "sidebar-search");
        assert!(cx.debug_bounds("filter-field").is_some(), "unfocused empty: kept");
        let focused = window
            .update(&mut cx, |s, window, _| s.filter_focus.is_focused(window))
            .unwrap();
        assert!(focused, "and focused");
        click_control(&mut cx, "sidebar-search");
        assert!(cx.debug_bounds("filter-field").is_none(), "focused empty: hidden");

        click_control(&mut cx, "sidebar-search");
        cx.simulate_input("ma");
        cx.run_until_parked();
        click_control(&mut cx, "sidebar-search");
        assert!(cx.debug_bounds("filter-field").is_some(), "text keeps it drawn");
        let (filter_focused, text) = window
            .update(&mut cx, |s, window, _| (s.filter_focus.is_focused(window), s.filter.clone()))
            .unwrap();
        assert!(filter_focused, "and focused");
        assert_eq!(text, "ma");
    }

    #[gpui::test]
    async fn switching_view_clears_and_hides_the_filter(cx: &mut gpui::TestAppContext) {
        let (window, mut cx) = filter_fixture_window(cx);
        click_control(&mut cx, "sidebar-search");
        cx.simulate_input("ma");
        cx.run_until_parked();
        choose_from_title_menu(&mut cx, "sessions");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(window.update(&mut cx, |s, _, _| s.filter.clone()).unwrap(), "");
        assert!(cx.debug_bounds("filter-field").is_none());
        let list_focused = window
            .update(&mut cx, |s, window, _| s.tree_focus.is_focused(window))
            .unwrap();
        assert!(list_focused, "the list takes focus after the title menu");
    }

    #[gpui::test]
    async fn with_the_filter_hidden_the_sidebar_hands_out_the_list_focus(
        cx: &mut gpui::TestAppContext,
    ) {
        let (window, mut cx) = filter_fixture_window(cx);
        let (before, tree, filter) = window
            .update(&mut cx, |s, _, cx| {
                (
                    Focusable::focus_handle(s, cx),
                    s.tree_focus.clone(),
                    s.filter_focus.clone(),
                )
            })
            .unwrap();
        assert_eq!(before, tree);
        window
            .update(&mut cx, |s, window, cx| s.show_filter(window, cx))
            .unwrap();
        let after = window
            .update(&mut cx, |s, _, cx| Focusable::focus_handle(s, cx))
            .unwrap();
        assert_eq!(after, filter);
    }

    /// F-SID-02: typing in the Filter field narrows the drawn rows to the
    /// matching project, and clearing the filter restores every row.
    #[gpui::test]
    async fn filter_narrows_rows_and_clearing_restores_them(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, None));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        // Show the filter the way a user does: click Search.
        click_control(&mut cx, "sidebar-search");
        let filter = cx
            .debug_bounds("filter-field")
            .expect("the Filter field is drawn");
        cx.simulate_click(filter.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("filter-placeholder").is_some(),
            "an empty filter shows its placeholder"
        );

        // The first character must remove the placeholder immediately.
        cx.simulate_input("t");
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("filter-placeholder").is_none(),
            "the placeholder disappears as soon as the filter receives text"
        );

        // Finish a query matching exactly one project of the four.
        cx.simulate_input("racker");
        cx.run_until_parked();

        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let typed = cx.read(|cx| sidebar_entity.read(cx).filter.clone());
        assert_eq!(typed, "tracker", "the keystrokes reached the filter state");

        // Only Project-Tracker's row remains drawn; every other project row
        // and the first project's expanded children disappear.
        for id in [0, 1, 2, 3, 4, 5, 6, 8] {
            let selector: &'static str = Box::leak(format!("sidebar-row-{id}").into_boxed_str());
            assert!(
                cx.debug_bounds(selector).is_none(),
                "row {id} must be filtered out while the filter reads 'tracker'"
            );
        }
        assert!(
            cx.debug_bounds("sidebar-row-7").is_some(),
            "the matching project row stays drawn"
        );

        // Clearing the filter restores every project row.
        cx.simulate_keystrokes(
            "backspace backspace backspace backspace backspace backspace backspace",
        );
        cx.run_until_parked();
        for id in [0, 4, 7, 8] {
            let selector: &'static str = Box::leak(format!("sidebar-row-{id}").into_boxed_str());
            assert!(
                cx.debug_bounds(selector).is_some(),
                "project row {id} returns after the filter is cleared"
            );
        }
    }

    /// F-SID-06: a collapsed project has no visible worktree row to carry
    /// the status dot, so the project row itself badges the most urgent
    /// status among its (hidden) worktree children; expanding the project
    /// hands the dot back to the worktree row and clears the badge.
    #[gpui::test]
    async fn collapsed_project_badges_the_worst_child_worktree_status(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| Sidebar::new_with_repo(cx, None));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));

        // Project row 4 (the long fixture name) starts collapsed with
        // worktree row 5 as its only child.
        entity.update(&mut cx, |sidebar, cx| {
            sidebar.set_worktree_activity(5, Some(ActivityStatus::Error), None, Vec::new(), cx);
        });
        cx.run_until_parked();

        let project_status = entity.update(&mut cx, |sidebar, _cx| {
            sidebar
                .visible_rows()
                .into_iter()
                .find(|row| row.id == 4)
                .and_then(|row| row.agent_status)
        });
        assert_eq!(
            project_status,
            Some(ActivityStatus::Error),
            "a collapsed project badges its most urgent child worktree status"
        );

        // Expanding the project stops the aggregate badge; the now-visible
        // worktree row carries its own dot instead (render_row's existing
        // RowKind::Worktree gate).
        entity.update(&mut cx, |sidebar, cx| {
            sidebar.toggle_project(4, cx);
        });
        cx.run_until_parked();
        let expanded_status = entity.update(&mut cx, |sidebar, _cx| {
            sidebar
                .visible_rows()
                .into_iter()
                .find(|row| row.id == 4)
                .and_then(|row| row.agent_status)
        });
        assert_eq!(
            expanded_status, None,
            "an expanded project row does not carry the aggregated badge"
        );
    }

    /// Two git projects with two worktrees each: rows 0 and 1000 are the
    /// projects, 1-2 and 1001-1002 their worktrees, and the first worktree
    /// starts selected. The shape the bulk fold buttons are proven against.
    fn fixture_project(id: &str) -> SidebarProject {
        SidebarProject {
            id: id.to_string(),
            name: id.to_string(),
            is_git: true,
            root_path: PathBuf::from(format!("/tmp/{id}")),
            worktrees: vec![
                SidebarWorktree {
                    branch: "main".to_string(),
                    path: PathBuf::from(format!("/tmp/{id}")),
                    is_primary: true,
                    missing: false,
                    comment: None,
                },
                SidebarWorktree {
                    branch: "feat/x".to_string(),
                    path: PathBuf::from(format!("/tmp/{id}-feat-x")),
                    is_primary: false,
                    missing: false,
                    comment: None,
                },
            ],
        }
    }

    fn two_projects(cx: &mut Context<Sidebar>) -> Sidebar {
        Sidebar::from_projects(
            vec![fixture_project("alpha"), fixture_project("beta")],
            cx,
        )
    }

    fn row_drawn(cx: &mut VisualTestContext, id: usize) -> bool {
        let selector: &'static str = Box::leak(format!("sidebar-row-{id}").into_boxed_str());
        cx.debug_bounds(selector).is_some()
    }

    fn click_control(cx: &mut VisualTestContext, selector: &'static str) {
        let control = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        cx.simulate_click(control.center(), Modifiers::none());
        cx.run_until_parked();
    }

    fn card_star_actions(
        cx: &mut TestAppContext,
        primary: bool,
    ) -> Vec<(bool, SidebarContextAction)> {
        let (_window, mut cx) = new_chat_fixture(cx, true);
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        let row_id = sidebar.read_with(&cx, |s, _| {
            s.rows
                .iter()
                .find(|row| row.kind == RowKind::Worktree && row.is_primary == primary)
                .map(|row| row.id)
                .expect("the worktree row exists")
        });
        let row_selector: &'static str =
            Box::leak(format!("sidebar-row-{row_id}").into_boxed_str());
        let star_selector: &'static str =
            Box::leak(format!("sidebar-card-star-{row_id}").into_boxed_str());
        let row = cx.debug_bounds(row_selector).expect("the card is drawn");
        cx.simulate_mouse_move(row.center(), None, Modifiers::none());
        cx.run_until_parked();
        let star = cx
            .debug_bounds(star_selector)
            .expect("the star is drawn once the card is hovered");
        cx.simulate_click(star.center(), Modifiers::none());
        cx.run_until_parked();
        let emitted: Vec<_> = events
            .borrow()
            .iter()
            .filter_map(|event| match event {
                SidebarEvent::ContextAction {
                    target: SidebarContextTarget::Worktree { is_primary, .. },
                    action,
                } => Some((*is_primary, *action)),
                _ => None,
            })
            .collect();
        let selected_by_click = events.borrow().iter().any(|event| {
            matches!(event, SidebarEvent::SelectTab(_) | SidebarEvent::SelectWorktree(_))
        });
        assert!(!selected_by_click, "the star click does not also select the card");
        emitted
    }

    #[gpui::test]
    async fn the_card_star_sets_primary_on_a_worktree(cx: &mut TestAppContext) {
        assert_eq!(
            card_star_actions(cx, false),
            vec![(false, SidebarContextAction::SetPrimary)]
        );
    }

    #[gpui::test]
    async fn the_card_star_unsets_primary_on_the_primary(cx: &mut TestAppContext) {
        assert_eq!(
            card_star_actions(cx, true),
            vec![(true, SidebarContextAction::UnsetPrimary)]
        );
    }

    fn hover_card(cx: &mut VisualTestContext, row_id: usize) {
        let selector: &'static str = Box::leak(format!("sidebar-row-{row_id}").into_boxed_str());
        let row = cx.debug_bounds(selector).expect("the card is drawn");
        cx.simulate_mouse_move(row.center(), None, Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn the_card_buttons_take_the_blooms_place_on_every_card(cx: &mut TestAppContext) {
        let (_window, mut cx) = new_chat_fixture(cx, true);
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let (primary, linked) = sidebar.read_with(&cx, |s, _| {
            let id = |primary: bool| {
                s.rows
                    .iter()
                    .find(|row| row.kind == RowKind::Worktree && row.is_primary == primary)
                    .map(|row| row.id)
                    .expect("the worktree row exists")
            };
            (id(true), id(false))
        });
        sidebar.update(&mut cx, |s, cx| {
            s.set_worktree_activity(
                linked,
                Some(ActivityStatus::Running),
                Some(AgentBrandColor::Claude),
                Vec::new(),
                cx,
            );
        });
        cx.run_until_parked();
        let star = |cx: &mut VisualTestContext, id: usize| {
            hover_card(cx, id);
            let selector: &'static str =
                Box::leak(format!("sidebar-card-star-{id}").into_boxed_str());
            cx.debug_bounds(selector).expect("the star is drawn under the pointer")
        };
        let idle = star(&mut cx, primary);
        let running = star(&mut cx, linked);
        assert_eq!(
            running.right(),
            idle.right(),
            "the star sits at one x on a running card and an idle one"
        );
        let bloom = cx
            .debug_bounds(Box::leak(format!("sidebar-status-running-{linked}").into_boxed_str()))
            .expect("the bloom keeps its box");
        let cross = cx
            .debug_bounds(Box::leak(format!("remove-worktree-{linked}").into_boxed_str()))
            .expect("the cross is drawn under the pointer");
        assert_eq!(
            cross.right(),
            bloom.right(),
            "the cross stands on the bloom's trailing edge: cross={cross:?} bloom={bloom:?}"
        );
    }

    #[gpui::test]
    async fn the_primary_star_is_the_filled_glyph(cx: &mut TestAppContext) {
        let (_window, mut cx) = new_chat_fixture(cx, true);
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let (primary, linked) = sidebar.read_with(&cx, |s, _| {
            let id = |primary: bool| {
                s.rows
                    .iter()
                    .find(|row| row.kind == RowKind::Worktree && row.is_primary == primary)
                    .map(|row| row.id)
                    .expect("the worktree row exists")
            };
            (id(true), id(false))
        });
        hover_card(&mut cx, primary);
        assert!(
            cx.debug_bounds(Box::leak(format!("sidebar-card-star-filled-{primary}").into_boxed_str()))
                .is_some(),
            "the primary draws the filled star glyph"
        );
        hover_card(&mut cx, linked);
        assert!(
            cx.debug_bounds(Box::leak(format!("sidebar-card-star-filled-{linked}").into_boxed_str()))
                .is_none(),
            "a linked worktree keeps the outline star"
        );
    }

    /// A sidebar with 20 worktrees in a 320x240 window, so the list overflows.
    fn long_list_fixture(cx: &mut TestAppContext) -> (gpui::WindowHandle<Sidebar>, VisualTestContext) {
        cx.update(Theme::init);
        let project_root = PathBuf::from("/tmp/sidebar-bar-fade");
        let worktrees = (0..20)
            .map(|index| SidebarWorktree {
                branch: format!("worktree-{index}"),
                path: project_root.join(format!("worktree-{index}")),
                is_primary: index == 0,
                missing: false,
                comment: None,
            })
            .collect();
        let window = cx.open_window(size(px(320.0), px(240.0)), |_window, cx| {
            Sidebar::from_projects(
                vec![SidebarProject {
                    id: "bar-fade".into(),
                    name: "Bar Fade".into(),
                    is_git: true,
                    root_path: project_root.clone(),
                    worktrees,
                }],
                cx,
            )
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        (window, cx)
    }

    /// The point on the list's scrollbar thumb at rest (top of the track).
    fn bar_thumb_point(cx: &mut VisualTestContext) -> gpui::Point<gpui::Pixels> {
        let bar = cx
            .debug_bounds("sidebar-list-bar")
            .expect("the bar stays mounted while the list overflows, so it can be grabbed");
        point(bar.right() - px(8.0), bar.top() + px(6.0))
    }

    #[gpui::test]
    async fn a_faded_scrollbar_can_still_be_grabbed(cx: &mut TestAppContext) {
        let (window, mut cx) = long_list_fixture(cx);
        let grab = bar_thumb_point(&mut cx);
        cx.simulate_mouse_move(grab, None, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_mouse_down(grab, gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(grab + point(px(0.0), px(8.0)), gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(grab + point(px(0.0), px(16.0)), gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(grab + point(px(0.0), px(60.0)), gpui::MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        let offset = window.update(&mut cx, |s, _, _| s.list_scroll.offset().y).unwrap();
        cx.simulate_mouse_up(grab + point(px(0.0), px(60.0)), gpui::MouseButton::Left, Modifiers::none());
        assert!(offset < px(0.0), "dragging the idle bar's thumb scrolls the list: {offset:?}");
    }

    /// The bar's whole idle hold and fade pass after the list last moved, then the pointer
    /// presses where the thumb sits and drags it: the faded bar still takes the grab. Unlike
    /// `a_faded_scrollbar_can_still_be_grabbed`, the list has moved first (the bar showed) and
    /// the clock has run out its hold, so this is the fade finishing, not a bar never shown.
    #[gpui::test]
    async fn the_sidebar_bar_can_be_grabbed_after_it_fades(cx: &mut TestAppContext) {
        let (window, mut cx) = long_list_fixture(cx);
        let offset = |cx: &mut VisualTestContext| {
            window.update(cx, |s, _, _| s.list_scroll.offset().y).unwrap()
        };
        // A short turn over the list: the thumb leaves the top of its track, and the list is
        // nowhere near its end, so a drag down has room to move it.
        cx.simulate_event(ScrollEvent {
            position: point(px(160.0), px(150.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-40.0))),
            modifiers: Modifiers::none(),
            touch_phase: TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.run_until_parked();
        let wheeled = offset(&mut cx);
        assert!(wheeled < px(0.0), "the wheel moved the list: {wheeled:?}");
        // The hold (900 ms) and the fade (320 ms) on the executor's clock, and some slack.
        cx.executor().advance_clock(std::time::Duration::from_millis(900 + 320 + 200));
        cx.run_until_parked();
        // Where the thumb sits now, from the handle's own geometry. A thumb's selector is shared
        // by every Ely bar, so the bar's wrapper and the scroll offsets stand in for it.
        let (viewport, overflow) = window
            .update(&mut cx, |s, _, _| (s.list_scroll.bounds().size.height, s.list_scroll.max_offset().y))
            .unwrap();
        let along = crate::scroll::thumb(viewport, overflow, wheeled, crate::scroll::MIN_THUMB)
            .expect("the list overflows, so the thumb has a place");
        let bar = cx
            .debug_bounds("sidebar-list-bar")
            .expect("the bar stays mounted while the list overflows, so it can be grabbed");
        let grab = point(bar.right() - px(8.0), bar.top() + (along.start + along.end) / 2.0);
        let at = |dy: f32| grab + point(px(0.0), px(dy));
        // No move onto the thumb first: a pointer on the track would hold the bar up.
        cx.simulate_mouse_down(grab, gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(at(8.0), gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(at(16.0), gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(at(80.0), gpui::MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        let dragged = offset(&mut cx);
        cx.simulate_mouse_up(at(80.0), gpui::MouseButton::Left, Modifiers::none());
        assert!(
            wheeled - dragged >= px(20.0),
            "dragging the faded bar's thumb scrolls the list well past where the wheel left it: \
             {wheeled:?} -> {dragged:?}"
        );
    }

    #[gpui::test]
    async fn a_thumb_held_past_the_idle_window_keeps_scrolling(cx: &mut TestAppContext) {
        let (window, mut cx) = long_list_fixture(cx);
        let grab = bar_thumb_point(&mut cx);
        let at = |dy: f32| grab + point(px(0.0), px(dy));
        let offset = |cx: &mut VisualTestContext| {
            window.update(cx, |s, _, _| s.list_scroll.offset().y).unwrap()
        };
        cx.simulate_mouse_move(grab, None, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_mouse_down(grab, gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(at(6.0), gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(at(12.0), gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(at(20.0), gpui::MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        // The bar's idle rule reads the executor's clock: run it past the hold (900 ms) and the
        // fade (320 ms) with the thumb still held.
        cx.executor().advance_clock(std::time::Duration::from_millis(900 + 320 + 200));
        cx.simulate_mouse_move(at(30.0), gpui::MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        let before = offset(&mut cx);
        cx.simulate_mouse_move(at(40.0), gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(at(60.0), gpui::MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        let after = offset(&mut cx);
        cx.simulate_mouse_up(at(60.0), gpui::MouseButton::Left, Modifiers::none());
        assert!(after < before, "the held drag still scrolls after the idle window: {before:?} -> {after:?}");
    }

    #[gpui::test]
    async fn the_zed_card_still_spans_the_panel(cx: &mut TestAppContext) {
        let (window, mut cx) = new_chat_fixture(cx, true);
        let tree = cx.debug_bounds("sidebar-tree").expect("the list is drawn");
        let card = window.update(&mut cx, |s, _, _| s.probe_bounds()).unwrap().card;
        let card = card.expect("the first card is probed");
        assert_eq!(card.left(), tree.left(), "the card starts at the list's edge");
        assert_eq!(card.right(), tree.right(), "the card ends at the list's edge");
    }

    /// Folds or opens one project the way the host restoring a session
    /// does — no click, so no selection rides along with the setup.
    fn set_project_open(
        sidebar: &gpui::Entity<Sidebar>,
        cx: &mut VisualTestContext,
        id: usize,
        open: bool,
    ) {
        sidebar.update(cx, |sidebar, cx| {
            sidebar.set_row_expanded(id, RowKind::Project, open);
            cx.notify();
        });
        cx.run_until_parked();
    }

    /// The header's two bulk controls fold and open every project at once,
    /// whatever mix of open and folded they find — one click each, no
    /// per-project toggling.
    #[gpui::test]
    async fn collapse_all_folds_every_project_and_expand_all_opens_them_again(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| two_projects(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));

        // Mixed start: alpha open, beta folded.
        set_project_open(&sidebar, &mut cx, 1000, false);
        assert!(row_drawn(&mut cx, 1) && !row_drawn(&mut cx, 1001), "the fixture starts mixed");

        click_control(&mut cx, "sidebar-collapse-all");
        for id in [1, 2, 1001, 1002] {
            assert!(!row_drawn(&mut cx, id), "worktree row {id} is hidden once every project is folded");
        }
        for id in [0, 1000] {
            assert!(row_drawn(&mut cx, id), "project row {id} stays drawn while folded");
        }

        // Mixed again the other way round: alpha open, beta still folded.
        set_project_open(&sidebar, &mut cx, 0, true);
        assert!(row_drawn(&mut cx, 1) && !row_drawn(&mut cx, 1001), "the fixture is mixed again");

        click_control(&mut cx, "sidebar-expand-all");
        for id in [1, 2, 1001, 1002] {
            assert!(row_drawn(&mut cx, id), "worktree row {id} is back once every project is open");
        }
    }

    /// Hands the sidebar a fresh catalog, the way the host does after every
    /// worktree switch (the rescan that lands in the background), on window
    /// focus, and when a project is added or reordered.
    fn refresh_catalog(
        sidebar: &gpui::Entity<Sidebar>,
        cx: &mut VisualTestContext,
        ids: &[&str],
    ) {
        let projects = ids.iter().map(|id| fixture_project(id)).collect();
        sidebar.update(cx, |sidebar, cx| sidebar.set_projects(projects, cx));
        cx.run_until_parked();
    }

    /// Rebuilding the rows from the catalog is not a request to fold or open
    /// anything. With every project folded and one opened, clicking a
    /// worktree in it made the host rescan and hand the sidebar the catalog
    /// again — and every folded project sprang open. Each project comes back
    /// as the person left it, tracked by its catalog id (row ids are
    /// positions, so a reorder moves them), and a project the sidebar has
    /// never shown starts open, as it does at boot.
    #[gpui::test]
    async fn a_catalog_refresh_leaves_every_project_as_the_person_left_it(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| two_projects(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));

        // Everything folded, then alpha opened: where the person is standing
        // when they click one of its worktrees.
        set_project_open(&sidebar, &mut cx, 0, false);
        set_project_open(&sidebar, &mut cx, 1000, false);
        set_project_open(&sidebar, &mut cx, 0, true);
        refresh_catalog(&sidebar, &mut cx, &["alpha", "beta"]);
        for id in [1, 2] {
            assert!(row_drawn(&mut cx, id), "alpha stays open: worktree row {id} is drawn");
        }
        for id in [1001, 1002] {
            assert!(
                !row_drawn(&mut cx, id),
                "beta stays folded: worktree row {id} must not spring open"
            );
        }

        // The catalog now lists beta first: the folded state follows the
        // project, not row 0.
        refresh_catalog(&sidebar, &mut cx, &["beta", "alpha"]);
        for id in [1, 2] {
            assert!(!row_drawn(&mut cx, id), "beta, now first, is still folded: row {id} is hidden");
        }
        for id in [1001, 1002] {
            assert!(row_drawn(&mut cx, id), "alpha, now second, is still open: row {id} is drawn");
        }

        // A project the sidebar has never shown opens, and leaves the others be.
        refresh_catalog(&sidebar, &mut cx, &["beta", "alpha", "gamma"]);
        for id in [2001, 2002] {
            assert!(row_drawn(&mut cx, id), "a newly added project starts open: row {id} is drawn");
        }
        for id in [1, 2] {
            assert!(!row_drawn(&mut cx, id), "adding gamma did not open beta: row {id} is hidden");
        }
        for id in [1001, 1002] {
            assert!(row_drawn(&mut cx, id), "adding gamma did not fold alpha: row {id} is drawn");
        }
    }

    /// A bulk fold is not a selection: the worktree a person is working in
    /// stays the selected one, folded away or not, and the host hears
    /// nothing that would switch it.
    #[gpui::test]
    async fn the_bulk_fold_buttons_neither_select_nor_switch_worktree(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| two_projects(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let events = tests_support::collect_events(&sidebar, &mut cx);

        click_control(&mut cx, "sidebar-collapse-all");
        click_control(&mut cx, "sidebar-expand-all");
        click_control(&mut cx, "sidebar-collapse-all");

        assert!(
            !events.borrow().iter().any(|event| matches!(
                event,
                SidebarEvent::SelectWorktree(_)
                    | SidebarEvent::SelectParkedTab { .. }
                    | SidebarEvent::SelectTab(_)
            )),
            "folding must not ask the host to switch anything"
        );
        let selected = cx.read(|cx| {
            sidebar
                .read(cx)
                .rows
                .iter()
                .filter(|row| row.selected)
                .map(|row| row.id)
                .collect::<Vec<_>>()
        });
        assert_eq!(selected, vec![1], "the selected worktree is still the first one");
    }

    /// With a filter typed, the filter decides what is drawn — a fold
    /// underneath it must neither clear it nor be lost: the projects the
    /// filter reaches stay open, and clearing it shows the fold that
    /// happened meanwhile.
    #[gpui::test]
    async fn the_filter_still_decides_what_a_bulk_fold_shows(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| two_projects(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));

        sidebar.update(&mut cx, |sidebar, cx| {
            sidebar.filter = "feat/x".to_string();
            cx.notify();
        });
        cx.run_until_parked();

        click_control(&mut cx, "sidebar-collapse-all");
        assert_eq!(
            cx.read(|cx| sidebar.read(cx).filter.clone()),
            "feat/x",
            "the bulk fold leaves the filter alone"
        );
        for id in [2, 1002] {
            assert!(row_drawn(&mut cx, id), "the filter still opens the project it reaches: row {id}");
        }

        sidebar.update(&mut cx, |sidebar, cx| {
            sidebar.filter.clear();
            cx.notify();
        });
        cx.run_until_parked();
        for id in [1, 2, 1001, 1002] {
            assert!(!row_drawn(&mut cx, id), "the fold happened under the filter: row {id}");
        }
    }

    /// The controls belong to the project list: the Sessions view has no
    /// projects to fold, exactly as it has no `+`.
    #[gpui::test]
    async fn the_bulk_fold_buttons_exist_only_in_the_projects_view(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| two_projects(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));

        for selector in ["sidebar-collapse-all", "sidebar-expand-all"] {
            assert!(cx.debug_bounds(selector).is_some(), "{selector} in the Projects view");
        }

        sidebar.update(&mut cx, |sidebar, cx| sidebar.set_view(SidebarView::Sessions, cx));
        cx.run_until_parked();
        for selector in ["sidebar-collapse-all", "sidebar-expand-all"] {
            assert!(cx.debug_bounds(selector).is_none(), "no {selector} in the Sessions view");
        }
    }

    /// Opens the title menu and picks `item` (`projects` or `sessions`).
    fn choose_from_title_menu(cx: &mut VisualTestContext, item: &'static str) {
        click_control(cx, "sidebar-title");
        let selector = match item {
            "projects" => "sidebar-view-menu-projects",
            _ => "sidebar-view-menu-sessions",
        };
        click_control(cx, selector);
    }

    #[gpui::test]
    async fn the_title_menu_switches_to_sessions_and_back(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| sessions_fixture(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        assert!(cx.debug_bounds("sidebar-view-menu").is_none(), "closed until asked");

        click_control(&mut cx, "sidebar-title");
        assert!(cx.debug_bounds("sidebar-view-menu").is_some(), "the title opens the menu");
        click_control(&mut cx, "sidebar-view-menu-sessions");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(sidebar.read_with(&cx, |sidebar, _| sidebar.view), SidebarView::Sessions);
        assert!(cx.debug_bounds("sidebar-view-menu").is_none(), "choosing closes the menu");
        let changes = events
            .borrow()
            .iter()
            .filter(|event| matches!(event, SidebarEvent::ViewChanged(SidebarView::Sessions)))
            .count();
        assert_eq!(changes, 1, "one ViewChanged(Sessions)");

        choose_from_title_menu(&mut cx, "projects");
        assert_eq!(sidebar.read_with(&cx, |sidebar, _| sidebar.view), SidebarView::Projects);
    }

    #[gpui::test]
    async fn choosing_the_current_view_closes_the_menu_without_a_change(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| sessions_fixture(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        click_control(&mut cx, "sidebar-title");
        assert!(cx.debug_bounds("sidebar-view-menu").is_some());
        click_control(&mut cx, "sidebar-view-menu-projects");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-view-menu").is_none(), "the menu closes");
        assert!(
            !events.borrow().iter().any(|event| matches!(event, SidebarEvent::ViewChanged(_))),
            "no ViewChanged for the view already shown"
        );
        let list_focused = window
            .update(&mut cx, |s, window, _| s.tree_focus.is_focused(window))
            .unwrap();
        assert!(list_focused, "the list takes focus");
    }

    fn new_chat_fixture(
        cx: &mut TestAppContext,
        with_worktree: bool,
    ) -> (gpui::WindowHandle<Sidebar>, VisualTestContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(move |_window, cx| {
            let mut sidebar = if with_worktree {
                tests_support::sidebar_with_one_project(cx)
            } else {
                Sidebar::from_projects(Vec::new(), cx)
            };
            sidebar.apply_chat_launch_sources(vec![(
                "codex".to_string(),
                sirio_registry::LaunchSource::Builtin {
                    program: "codex-acp".into(),
                    args: vec![],
                },
            )]);
            sidebar
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        (window, cx)
    }


    fn hover_ms(cx: &mut VisualTestContext, ms: u64) {
        cx.executor().advance_clock(std::time::Duration::from_millis(ms));
        cx.run_until_parked();
    }

    fn pointer_away(cx: &mut VisualTestContext) {
        cx.simulate_mouse_move(gpui::point(px(1500.0), px(900.0)), None, Modifiers::none());
        cx.run_until_parked();
    }

    fn linked_row(cx: &mut VisualTestContext) -> usize {
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        sidebar.read_with(cx, |s, _| {
            s.rows
                .iter()
                .find(|row| row.kind == RowKind::Worktree && !row.is_primary)
                .map(|row| row.id)
                .expect("the worktree row exists")
        })
    }

    #[gpui::test]
    async fn the_hover_card_opens_after_half_a_second(cx: &mut TestAppContext) {
        let (_window, mut cx) = new_chat_fixture(cx, true);
        let id = linked_row(&mut cx);
        hover_card(&mut cx, id);
        hover_ms(&mut cx, 400);
        assert!(cx.debug_bounds("sidebar-hover-card").is_none(), "not yet at 400 ms");
        hover_ms(&mut cx, 110);
        let card = cx.debug_bounds("sidebar-hover-card").expect("open at 510 ms");
        assert_eq!(
            card.left(),
            px(300.0 + hover_card::PANEL_BORDER + hover_card::GAP),
            "the card sits 4 px past the sidebar's visible right edge, its border included: {card:?}"
        );
    }

    #[gpui::test]
    async fn probe_rects_report_the_new_chrome(cx: &mut TestAppContext) {
        let (window, mut cx) = new_chat_fixture(cx, true);
        let probe = |cx: &mut VisualTestContext| window.update(cx, |s, _, _| s.probe_bounds()).unwrap();
        let rects = probe(&mut cx);
        assert!(rects.title.is_some(), "the title is probed");
        assert!(rects.bell.is_some(), "the bell is probed");
        assert!(rects.search.is_some(), "the search button is probed");
        assert!(rects.new_chat.is_some(), "the New Chat row is probed");
        let header = rects.section_header.expect("the section header is probed");
        assert_eq!(header.size.height, px(28.0), "the header is 28 px");
        let project = rects.section.expect("the first project row is probed");
        assert_eq!(project.size.height, px(31.0), "the project row is 31 px, not the header");
        assert!(rects.card.is_some(), "the first card is probed");
        assert!(rects.card_star.is_some(), "the card's star is probed even while it is invisible");
        assert!(rects.filter.is_none(), "the filter field is absent while hidden");
        assert!(rects.bell_menu.is_none(), "the bell menu is absent while closed");
        assert!(rects.hover_card.is_none(), "no hover card before the pointer rests");

        let id = linked_row(&mut cx);
        hover_card(&mut cx, id);
        hover_ms(&mut cx, 400);
        assert!(probe(&mut cx).hover_card.is_none(), "not yet at 400 ms");
        hover_ms(&mut cx, 110);
        assert!(probe(&mut cx).hover_card.is_some(), "open at 510 ms");
        let state = window.update(&mut cx, |s, w, _| s.shell_state(w)).unwrap();
        assert!(state.hover_card_worktree.is_some(), "the state names the hovered worktree");
        pointer_away(&mut cx);
        hover_ms(&mut cx, 300);
        assert!(probe(&mut cx).hover_card.is_none(), "the rect goes with the card");

        click_control(&mut cx, "sidebar-search");
        assert!(probe(&mut cx).filter.is_some(), "the filter field is probed once shown");
        assert!(window.update(&mut cx, |s, w, _| s.shell_state(w)).unwrap().filter_shown);
        click_control(&mut cx, "sidebar-bell");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(probe(&mut cx).bell_menu.is_some(), "the open bell menu is probed");
    }

    #[gpui::test]
    async fn the_hover_card_lingers_then_closes(cx: &mut TestAppContext) {
        let (_window, mut cx) = new_chat_fixture(cx, true);
        let id = linked_row(&mut cx);
        hover_card(&mut cx, id);
        hover_ms(&mut cx, 510);
        assert!(cx.debug_bounds("sidebar-hover-card").is_some());
        pointer_away(&mut cx);
        hover_ms(&mut cx, 150);
        assert!(cx.debug_bounds("sidebar-hover-card").is_some(), "lingers at 150 ms");
        hover_ms(&mut cx, 100);
        assert!(cx.debug_bounds("sidebar-hover-card").is_none(), "gone at 250 ms");
    }

    fn tabbed_row(cx: &mut VisualTestContext) -> usize {
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        sidebar.read_with(cx, |s, _| {
            s.rows.iter().find(|row| !row.pills.is_empty()).map(|row| row.id).expect("a worktree with tabs")
        })
    }

    /// Opens `menu` while the pointer rests on `id`, waits past the open delay
    /// and says whether the hover card is up.
    fn card_after_opening(
        cx: &mut TestAppContext,
        menu: Option<&str>,
    ) -> bool {
        let (window, mut cx) = new_chat_fixture(cx, true);
        let id = tabbed_row(&mut cx);
        hover_card(&mut cx, id);
        hover_ms(&mut cx, 200);
        if let Some(menu) = menu {
            window
                .update(&mut cx, |s, window, cx| match menu {
                    "context" => s.open_context_menu(id, gpui::point(px(150.0), px(400.0)), window, cx),
                    "bell" => s.toggle_bell_menu(cx),
                    "new_chat" => s.toggle_new_chat_menu(cx),
                    _ => s.toggle_view_menu(cx),
                })
                .unwrap();
            cx.run_until_parked();
        }
        hover_ms(&mut cx, 400);
        cx.debug_bounds("sidebar-hover-card").is_some()
    }

    #[gpui::test]
    async fn the_hover_card_never_opens_while_a_menu_is_open(cx: &mut TestAppContext) {
        assert!(card_after_opening(cx, None), "control: with no menu the same hover opens the card");
        for menu in ["context", "bell", "new_chat", "view"] {
            assert!(!card_after_opening(cx, Some(menu)), "no hover card while the {menu} menu is open");
        }
    }

    #[gpui::test]
    async fn moving_to_the_next_card_keeps_an_open_hover_card_open(cx: &mut TestAppContext) {
        let (_window, mut cx) = new_chat_fixture(cx, true);
        let (a, b) = (tabbed_row(&mut cx), linked_row(&mut cx));
        hover_card(&mut cx, a);
        hover_ms(&mut cx, 510);
        assert!(cx.debug_bounds("sidebar-hover-card").is_some());
        hover_card(&mut cx, b);
        hover_ms(&mut cx, 400);
        assert!(cx.debug_bounds("sidebar-hover-card").is_some(), "still open on the next card");
    }

    #[gpui::test]
    async fn moving_to_the_next_card_before_the_hover_card_opens_still_opens_it(cx: &mut TestAppContext) {
        let (_window, mut cx) = new_chat_fixture(cx, true);
        let (a, b) = (tabbed_row(&mut cx), linked_row(&mut cx));
        hover_card(&mut cx, a);
        hover_ms(&mut cx, 100);
        hover_card(&mut cx, b);
        hover_ms(&mut cx, 510);
        assert!(cx.debug_bounds("sidebar-hover-card").is_some(), "the next card's timer survives");
    }

    #[gpui::test]
    async fn the_hover_card_stays_while_the_pointer_is_on_it(cx: &mut TestAppContext) {
        let (_window, mut cx) = new_chat_fixture(cx, true);
        let id = tabbed_row(&mut cx);
        hover_card(&mut cx, id);
        hover_ms(&mut cx, 510);
        let card = cx.debug_bounds("sidebar-hover-card").expect("open");
        cx.simulate_mouse_move(card.center(), None, Modifiers::none());
        hover_ms(&mut cx, 400);
        assert!(cx.debug_bounds("sidebar-hover-card").is_some(), "open while the pointer is on it");
        pointer_away(&mut cx);
        hover_ms(&mut cx, 250);
        assert!(cx.debug_bounds("sidebar-hover-card").is_none(), "gone after the pointer leaves it");
    }

    #[gpui::test]
    async fn a_hover_card_near_the_bottom_is_lifted_inside_the_window(cx: &mut TestAppContext) {
        let (_window, mut cx) = new_chat_fixture(cx, true);
        cx.simulate_resize(gpui::size(px(1200.0), px(200.0)));
        cx.run_until_parked();
        let id = tabbed_row(&mut cx);
        // A 28-character branch: long enough for any height guess to count two
        // lines for it, while it is drawn on one.
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        sidebar.update(&mut cx, |s, cx| {
            s.rows.iter_mut().find(|row| row.id == id).expect("row").title = "a-branch-name-of-28-chars-x".to_owned();
            cx.notify();
        });
        cx.run_until_parked();
        hover_card(&mut cx, id);
        hover_ms(&mut cx, 510);
        let card = cx.debug_bounds("sidebar-hover-card").expect("open");
        assert!(card.top() >= px(0.0), "{card:?}");
        assert!((card.bottom() - px(200.0)).abs() < px(1.0), "flush with the window bottom: {card:?}");
    }

    #[gpui::test]
    async fn scrolling_or_filtering_closes_the_hover_card(cx: &mut TestAppContext) {
        let (window, mut cx) = new_chat_fixture(cx, true);
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let id = linked_row(&mut cx);
        hover_card(&mut cx, id);
        hover_ms(&mut cx, 510);
        assert!(cx.debug_bounds("sidebar-hover-card").is_some());
        sidebar.update(&mut cx, |s, cx| {
            s.list_scroll.set_offset(gpui::point(px(0.0), px(-40.0)));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-hover-card").is_none(), "scrolling closes it");

        sidebar.update(&mut cx, |s, cx| {
            s.list_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
            cx.notify();
        });
        cx.run_until_parked();
        pointer_away(&mut cx);
        hover_ms(&mut cx, 300);
        hover_card(&mut cx, id);
        hover_ms(&mut cx, 510);
        assert!(cx.debug_bounds("sidebar-hover-card").is_some(), "shown again");
        window
            .update(&mut cx, |s, _, cx| {
                s.filter = "main".to_string();
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-hover-card").is_none(), "a filter that drops the row closes it");
    }

    /// The card sits 4 px past the sidebar; a window too narrow to hold it there
    /// without overlapping the row would put it over the row's own star and
    /// close button and eat their clicks, so it does not open.
    #[gpui::test]
    async fn the_hover_card_stays_off_in_a_window_too_narrow_to_hold_it_beside_the_sidebar(
        cx: &mut TestAppContext,
    ) {
        let (_window, mut cx) = new_chat_fixture(cx, true);
        cx.simulate_resize(gpui::size(px(500.0), px(800.0)));
        cx.run_until_parked();
        let id = linked_row(&mut cx);
        hover_card(&mut cx, id);
        hover_ms(&mut cx, 600);
        assert!(cx.debug_bounds("sidebar-hover-card").is_none(), "no card in a 500 px window");
        // The control: the same pointer opens it once the window is wide enough.
        cx.simulate_resize(gpui::size(px(1200.0), px(800.0)));
        cx.run_until_parked();
        pointer_away(&mut cx);
        hover_ms(&mut cx, 300);
        hover_card(&mut cx, id);
        hover_ms(&mut cx, 510);
        assert!(cx.debug_bounds("sidebar-hover-card").is_some());
    }

    /// The bell's button never takes focus (an Ely icon button prevents the
    /// default of its mouse-down), so Escape would reach whatever held focus:
    /// a terminal running an agent. Opening the bell must move focus into the
    /// sidebar, where Escape closes the popover.
    #[gpui::test]
    async fn opening_the_bell_takes_focus_so_escape_closes_it_instead_of_reaching_a_terminal(
        cx: &mut TestAppContext,
    ) {
        let (window, mut cx) = new_chat_fixture(cx, true);
        let outside = cx.update(|window, cx| {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            handle
        });
        cx.run_until_parked();
        assert!(cx.update(|window, _| outside.is_focused(window)));
        let button = cx.debug_bounds("sidebar-bell").expect("the bell is drawn");
        cx.simulate_click(button.center(), Modifiers::none());
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(window.update(&mut cx, |s, _, _| s.bell_menu.is_open()).unwrap(), "the bell opened");
        assert!(
            !cx.update(|window, _| outside.is_focused(window)),
            "focus left the outside holder for the sidebar"
        );
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(!window.update(&mut cx, |s, _, _| s.bell_menu.is_open()).unwrap(), "Escape closed it");
    }

    /// Only a left press is the press of a trigger's click. A right press on the
    /// bell while its menu is open still closes the menu, but pairs with no
    /// click, so it must leave no note behind: Enter or Space released on the
    /// focused bell is a click with no press at all, and it has to open the menu.
    #[gpui::test]
    async fn a_right_press_on_the_bell_leaves_no_note_for_a_keyboard_activation(
        cx: &mut TestAppContext,
    ) {
        let (window, mut cx) = new_chat_fixture(cx, true);
        click_control(&mut cx, "sidebar-bell");
        assert!(
            window
                .update(&mut cx, |s, _, _| s.bell_menu.is_open())
                .unwrap(),
            "the bell opened"
        );
        let bell = cx.debug_bounds("sidebar-bell").expect("the bell is drawn");
        cx.simulate_mouse_down(bell.center(), MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(bell.center(), MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        assert!(
            !window
                .update(&mut cx, |s, _, _| s.bell_menu.is_open())
                .unwrap(),
            "a press outside the card closes the menu"
        );
        // A keyboard activation reaches the bell's `on_click` handler with no
        // mouse press before it.
        window
            .update(&mut cx, |s, _, cx| s.toggle_bell_menu(cx))
            .unwrap();
        cx.run_until_parked();
        assert!(
            window
                .update(&mut cx, |s, _, _| s.bell_menu.is_open())
                .unwrap(),
            "a keyboard activation opens the menu"
        );
    }

    /// A pill the keyboard is on belongs to one visit to the list: closing
    /// Settings, or Escape in the filter, hands focus back to the list, and a
    /// Backspace there must not close a tab nobody is pointing at.
    #[gpui::test]
    async fn a_pill_cursor_does_not_survive_focus_leaving_and_returning_to_the_list(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(tree_keys::init);
        let window = cx.add_window(|_window, cx| tests_support::sidebar_with_one_project(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        window
            .update(&mut cx, |sidebar, window, cx| sidebar.focus_row_with_pills(window, cx))
            .unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        assert_eq!(window.update(&mut cx, |s, _, _| s.pill_cursor).unwrap(), Some(0));
        // Focus leaves for the filter and comes back by its Escape path.
        window.update(&mut cx, |s, window, cx| s.show_filter(window, cx)).unwrap();
        cx.run_until_parked();
        window.update(&mut cx, |s, window, cx| s.hide_filter(window, cx)).unwrap();
        cx.run_until_parked();
        events.borrow_mut().clear();
        cx.simulate_keystrokes("backspace");
        cx.run_until_parked();
        assert!(
            !events.borrow().iter().any(|event| matches!(event, SidebarEvent::CloseTab(_))),
            "no tab closes on a stale pill: {:?}",
            events.borrow()
        );
    }

    /// The list can gain focus straight from a mouse-down, which never passes
    /// through `focus_list`. A pill the keyboard left selected on the visit
    /// before must not survive that, and a Backspace must not close it.
    #[gpui::test]
    async fn a_pill_cursor_does_not_survive_a_mouse_focus_of_the_list(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(tree_keys::init);
        let window = cx.add_window(|_window, cx| tests_support::sidebar_with_one_project(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        // Focus events reach the list only while its window is active, and a
        // headless test window starts inactive.
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        window
            .update(&mut cx, |sidebar, window, cx| sidebar.focus_row_with_pills(window, cx))
            .unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        assert_eq!(window.update(&mut cx, |s, _, _| s.pill_cursor).unwrap(), Some(0));
        // Control: while the list keeps focus, Backspace closes the pill it is on.
        cx.simulate_keystrokes("backspace");
        cx.run_until_parked();
        assert!(
            events.borrow().iter().any(|event| matches!(event, SidebarEvent::CloseTab(_))),
            "Backspace on a selected pill closes it while the list keeps focus: {:?}",
            events.borrow()
        );
        // Focus leaves for the filter, then the list takes it directly, as a
        // mouse-down on one of its rows does.
        window.update(&mut cx, |s, window, cx| s.show_filter(window, cx)).unwrap();
        cx.run_until_parked();
        window
            .update(&mut cx, |s, window, cx| s.tree_focus.focus(window, cx))
            .unwrap();
        cx.run_until_parked();
        assert!(
            window.update(&mut cx, |s, window, _| s.tree_focus.is_focused(window)).unwrap(),
            "the list holds focus"
        );
        events.borrow_mut().clear();
        cx.simulate_keystrokes("backspace");
        cx.run_until_parked();
        assert_eq!(
            window.update(&mut cx, |s, _, _| s.pill_cursor).unwrap(),
            None,
            "the stale pill cursor is forgotten when the list takes focus"
        );
        assert!(
            !events.borrow().iter().any(|event| matches!(event, SidebarEvent::CloseTab(_))),
            "no tab closes on a pill the list took focus over: {:?}",
            events.borrow()
        );
    }

    /// Git's main checkout can never be removed, whatever the app's Primary
    /// marker says: `git worktree remove` refuses it and the remote branch
    /// deletion that precedes it would still go through. Unsetting the Primary
    /// on it (one click on its star) must not turn its cross on.
    #[gpui::test]
    async fn the_main_checkout_offers_no_removal_even_when_it_is_not_the_primary(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let root = PathBuf::from("/tmp/main-checkout-project");
        let window = cx.add_window({
            let root = root.clone();
            move |_window, cx| {
                Sidebar::from_projects(
                    vec![SidebarProject {
                        id: "p".to_string(),
                        name: "Project".to_string(),
                        is_git: true,
                        root_path: root.clone(),
                        worktrees: vec![
                            SidebarWorktree {
                                branch: "main".into(),
                                path: root.clone(),
                                is_primary: false,
                                missing: false,
                                comment: None,
                            },
                            SidebarWorktree {
                                branch: "feature".into(),
                                path: root.join("feature"),
                                is_primary: true,
                                missing: false,
                                comment: None,
                            },
                            SidebarWorktree {
                                branch: "plain".into(),
                                path: root.join("plain"),
                                is_primary: false,
                                missing: false,
                                comment: None,
                            },
                        ],
                    }],
                    cx,
                )
            }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let id_of = |cx: &VisualTestContext, title: &str| {
            sidebar.read_with(cx, |s, _| {
                s.rows.iter().find(|row| row.title == title).map(|row| row.id).expect("row")
            })
        };
        let (main, plain) = (id_of(&cx, "main"), id_of(&cx, "plain"));

        // The control: an ordinary worktree shows its cross under the pointer.
        hover_card(&mut cx, plain);
        assert!(cx.debug_bounds(Box::leak(format!("remove-worktree-{plain}").into_boxed_str())).is_some());
        pointer_away(&mut cx);

        hover_card(&mut cx, main);
        assert!(
            cx.debug_bounds(Box::leak(format!("remove-worktree-{main}").into_boxed_str())).is_none(),
            "the main checkout has no cross"
        );
        pointer_away(&mut cx);

        // And its context menu cannot start a removal.
        let row = cx
            .debug_bounds(Box::leak(format!("sidebar-row-{main}").into_boxed_str()))
            .expect("the main row is drawn");
        cx.simulate_event(MouseDownEvent {
            position: row.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: row.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();
        for selector in [
            "sidebar-context-item-remove-worktree-context",
            "sidebar-context-item-remove-worktree-and-remote-context",
        ] {
            if let Some(item) = cx.debug_bounds(selector) {
                cx.simulate_click(item.center(), Modifiers::none());
                cx.run_until_parked();
                assert!(!cx.has_pending_prompt(), "{selector} must not ask to remove the main checkout");
                // A click that was ignored leaves the menu open; reopen is not needed.
            }
        }
        sidebar.update(&mut cx, |s, cx| s.remove_worktree_row(main, None, cx));
        cx.run_until_parked();
        assert!(
            sidebar.read_with(&cx, |s, _| s.rows.iter().any(|row| row.id == main)),
            "the removal guard holds below the UI"
        );
    }

    #[gpui::test]
    async fn the_hover_card_stays_off_on_a_narrow_sidebar(cx: &mut TestAppContext) {
        let (window, mut cx) = new_chat_fixture(cx, true);
        window.update(&mut cx, |s, _, cx| s.set_panel_width(190.0, cx)).unwrap();
        cx.run_until_parked();
        let id = linked_row(&mut cx);
        hover_card(&mut cx, id);
        hover_ms(&mut cx, 600);
        assert!(cx.debug_bounds("sidebar-hover-card").is_none());
        // The control: the same pointer opens it once the sidebar is wide enough.
        window.update(&mut cx, |s, _, cx| s.set_panel_width(300.0, cx)).unwrap();
        cx.run_until_parked();
        pointer_away(&mut cx);
        hover_ms(&mut cx, 300);
        hover_card(&mut cx, id);
        hover_ms(&mut cx, 510);
        assert!(cx.debug_bounds("sidebar-hover-card").is_some());
    }

    #[gpui::test]
    async fn the_hover_card_lists_the_worktree_tabs(cx: &mut TestAppContext) {
        let (_window, mut cx) = new_chat_fixture(cx, true);
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let id = sidebar.read_with(&cx, |s, _| {
            s.rows.iter().find(|row| !row.pills.is_empty()).map(|row| row.id).expect("a worktree with tabs")
        });
        hover_card(&mut cx, id);
        hover_ms(&mut cx, 510);
        for selector in [
            "sidebar-hover-card-project-sirio",
            "sidebar-hover-card-tab-Chat",
            "sidebar-hover-card-tab-Terminal",
        ] {
            assert!(cx.debug_bounds(selector).is_some(), "{selector} is drawn in the card");
        }
    }

    #[gpui::test]
    async fn new_chat_offers_the_agents_for_the_selected_worktree(cx: &mut TestAppContext) {
        let (window, mut cx) = new_chat_fixture(cx, true);
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        let expected = window
            .update(&mut cx, |s, _, _| {
                let row = s.current_worktree_row().expect("a current worktree");
                s.context_target(row).expect("its target")
            })
            .unwrap();
        assert!(cx.debug_bounds("sidebar-new-chat-menu").is_none());
        click_control(&mut cx, "sidebar-new-chat");
        assert!(cx.debug_bounds("sidebar-new-chat-menu").is_some(), "the menu is drawn");
        click_control(&mut cx, "sidebar-context-chat-agent-codex");
        let emitted = events.borrow().iter().any(|event| {
            matches!(event, SidebarEvent::ContextAction {
                target,
                action: SidebarContextAction::NewChatAgent("codex"),
            } if *target == expected)
        });
        assert!(emitted, "the agent opens a chat in the selected worktree");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-new-chat-menu").is_none(), "the menu closes");
    }

    fn emitted_new_chat_path(events: &std::rc::Rc<std::cell::RefCell<Vec<SidebarEvent>>>) -> Option<PathBuf> {
        events.borrow().iter().find_map(|event| match event {
            SidebarEvent::ContextAction {
                target: SidebarContextTarget::Worktree { path, .. },
                action: SidebarContextAction::NewChatAgent("codex"),
            } => Some(path.clone()),
            _ => None,
        })
    }

    #[gpui::test]
    async fn new_chat_survives_selecting_a_project_row(cx: &mut TestAppContext) {
        let (_window, mut cx) = new_chat_fixture(cx, true);
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        click_control(&mut cx, "sidebar-row-0");
        assert!(cx.debug_bounds("sidebar-new-chat-disabled").is_none(), "still enabled");
        click_control(&mut cx, "sidebar-new-chat");
        click_control(&mut cx, "sidebar-context-chat-agent-codex");
        assert_eq!(emitted_new_chat_path(&events), Some(PathBuf::from("/tmp/sirio")));
    }

    #[gpui::test]
    async fn new_chat_keeps_the_worktree_the_menu_was_opened_for(cx: &mut TestAppContext) {
        let (window, mut cx) = new_chat_fixture(cx, true);
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        click_control(&mut cx, "sidebar-new-chat");
        window
            .update(&mut cx, |s, _, cx| {
                s.set_selected_worktree(std::path::Path::new("/tmp/sirio-feat-x"), cx)
            })
            .unwrap();
        cx.run_until_parked();
        click_control(&mut cx, "sidebar-context-chat-agent-codex");
        assert_eq!(emitted_new_chat_path(&events), Some(PathBuf::from("/tmp/sirio")));
    }

    #[gpui::test]
    async fn new_chat_is_disabled_without_a_selected_worktree(cx: &mut TestAppContext) {
        let (_window, mut cx) = new_chat_fixture(cx, false);
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        assert!(cx.debug_bounds("sidebar-new-chat-disabled").is_some(), "drawn muted");
        click_control(&mut cx, "sidebar-new-chat");
        assert!(cx.debug_bounds("sidebar-new-chat-menu").is_none(), "no menu");
        assert!(events.borrow().is_empty(), "no event");
    }

    #[gpui::test]
    async fn the_header_menus_close_each_other_and_escape_closes_new_chat(
        cx: &mut TestAppContext,
    ) {
        let (window, mut cx) = new_chat_fixture(cx, true);
        click_control(&mut cx, "sidebar-new-chat");
        click_control(&mut cx, "sidebar-title");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-view-menu").is_some());
        assert!(cx.debug_bounds("sidebar-new-chat-menu").is_none(), "title closes new chat");
        // The open title menu hangs over the row, so open New Chat directly.
        window.update(&mut cx, |s, _, cx| s.toggle_new_chat_menu(cx)).unwrap();
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-view-menu").is_none(), "new chat closes title");
        assert!(cx.debug_bounds("sidebar-new-chat-menu").is_some());
        click_control(&mut cx, "sidebar-bell");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-new-chat-menu").is_none(), "bell closes new chat");
        window.update(&mut cx, |s, _, cx| s.toggle_new_chat_menu(cx)).unwrap();
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-bell-menu").is_none(), "new chat closes bell");
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-new-chat-menu").is_none(), "escape closes it");
    }

    /// The title is the view menu's own trigger: the press that lands on it
    /// while the card is open is also the card's outside press, which closes
    /// the menu. The click that follows must find it closed and leave it so,
    /// not open it again.
    #[gpui::test]
    async fn a_second_press_on_the_sidebar_title_closes_the_view_menu(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| sessions_fixture(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        click_control(&mut cx, "sidebar-title");
        assert!(
            cx.debug_bounds("sidebar-view-menu").is_some(),
            "the first press opens the menu"
        );
        click_control(&mut cx, "sidebar-title");
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(
            !window
                .update(&mut cx, |s, _, _| s.view_menu.is_open())
                .unwrap(),
            "a second press on the title leaves the menu closed"
        );
        assert!(
            cx.debug_bounds("sidebar-view-menu").is_none(),
            "a second press on the title takes the menu away"
        );
    }

    #[gpui::test]
    async fn the_title_menu_marks_the_current_view(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| sessions_fixture(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        window
            .update(&mut cx, |sidebar, _window, cx| sidebar.set_view(SidebarView::Sessions, cx))
            .unwrap();
        cx.run_until_parked();
        click_control(&mut cx, "sidebar-title");
        assert!(cx.debug_bounds("sidebar-view-menu-check-sessions").is_some());
        assert!(cx.debug_bounds("sidebar-view-menu-check-projects").is_none());
    }

    /// The section header's chevron folds the whole list away and back.
    #[gpui::test]
    async fn the_section_header_folds_the_whole_list(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| two_projects(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let header = cx
            .debug_bounds("sidebar-section-header")
            .expect("the section header is drawn");
        assert_eq!(header.size.height, px(28.0), "the section header is 28px");
        assert!(cx.debug_bounds("sidebar-tree").is_some(), "the list starts drawn");
        click_control(&mut cx, "sidebar-section-toggle");
        assert!(!row_drawn(&mut cx, 1), "the rows are folded away");
        assert!(cx.debug_bounds("sidebar-section-header").is_some(), "the header stays");
        click_control(&mut cx, "sidebar-section-toggle");
        assert!(row_drawn(&mut cx, 1), "the list is back");
    }

    /// Folding hides the rows, not the element that owns keyboard focus, so
    /// the host and the filter can still hand focus to it.
    #[gpui::test]
    async fn a_folded_list_keeps_a_drawn_focus_owner(cx: &mut TestAppContext) {
        let (_window, mut cx) = filter_fixture_window(cx);
        click_control(&mut cx, "sidebar-section-toggle");
        assert!(cx.debug_bounds("sidebar-tree").is_some(), "the folded list keeps its focus owner");
    }

    /// Keys that reach a folded list act on rows the user cannot see: Right
    /// then Backspace must not close a tab behind the fold.
    #[gpui::test]
    async fn a_folded_list_ignores_the_tree_keys(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(tree_keys::init);
        let window = cx.add_window(|_window, cx| tests_support::sidebar_with_one_project(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        window
            .update(&mut cx, |sidebar, window, cx| sidebar.focus_row_with_pills(window, cx))
            .unwrap();
        click_control(&mut cx, "sidebar-section-toggle");
        window
            .update(&mut cx, |sidebar, window, cx| sidebar.tree_focus.focus(window, cx))
            .unwrap();
        cx.run_until_parked();
        events.borrow_mut().clear();
        cx.simulate_keystrokes("right");
        cx.simulate_keystrokes("backspace");
        cx.run_until_parked();
        assert!(events.borrow().is_empty(), "no event behind the fold: {:?}", events.borrow());
        let pill = window.update(&mut cx, |sidebar, _, _| sidebar.pill_cursor).unwrap();
        assert_eq!(pill, None, "no pill is selected behind the fold");
    }

    /// The same holds in Sessions: Enter on a folded list opens nothing.
    #[gpui::test]
    async fn a_folded_sessions_list_hides_its_cards_and_ignores_enter(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(tree_keys::init);
        let window = cx.add_window(|_window, cx| sessions_fixture(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        window
            .update(&mut cx, |sidebar, _window, cx| sidebar.set_view(SidebarView::Sessions, cx))
            .unwrap();
        cx.run_until_parked();
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        assert!(cx.debug_bounds("session-status-running-0").is_some(), "cards start drawn");
        click_control(&mut cx, "sidebar-section-toggle");
        assert!(cx.debug_bounds("session-status-running-0").is_none(), "the cards are folded away");
        window
            .update(&mut cx, |sidebar, window, cx| sidebar.tree_focus.focus(window, cx))
            .unwrap();
        cx.run_until_parked();
        events.borrow_mut().clear();
        cx.simulate_keystrokes("down");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(events.borrow().is_empty(), "enter opens nothing: {:?}", events.borrow());
    }

    /// A filter query reaches into a folded list, as it opens folded projects.
    #[gpui::test]
    async fn a_filter_query_shows_a_folded_list(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| two_projects(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        click_control(&mut cx, "sidebar-section-toggle");
        assert!(!row_drawn(&mut cx, 1), "folded: no project row");
        sidebar.update(&mut cx, |sidebar, cx| {
            sidebar.filter = "alpha".to_string();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(row_drawn(&mut cx, 1), "a matching query shows the list");
        sidebar.update(&mut cx, |sidebar, cx| {
            sidebar.filter.clear();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!row_drawn(&mut cx, 1), "clearing the query restores the fold");
    }

    /// At the narrowest sidebar the `+` and both bulk buttons stay whole in
    /// the section header under the filter, at the same size, inside the sidebar.
    #[gpui::test]
    async fn at_the_narrowest_sidebar_the_header_controls_stay_whole(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| two_projects(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        window
            .update(&mut cx, |sidebar, _, cx| sidebar.set_panel_width(220.0, cx))
            .unwrap();
        cx.run_until_parked();

        click_control(&mut cx, "sidebar-search");
        let strip = cx.debug_bounds("sidebar-title").expect("the title");
        let filter_probe = cx.debug_bounds("filter-field").expect("the filter field");
        assert!(strip.right() <= filter_probe.right(), "the title stays inside the sidebar");
        let filter = cx.debug_bounds("filter-field").expect("the filter field");
        let header = cx.debug_bounds("sidebar-header").expect("the header");
        for selector in ["sidebar-bell", "sidebar-search"] {
            let control = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} is drawn"));
            assert!(
                control.left() >= header.left() && control.right() <= header.right(),
                "{selector} stays whole inside the header"
            );
            assert!(
                control.top() >= header.top() && control.bottom() <= header.bottom(),
                "{selector} sits in the header row"
            );
        }
        let section = cx.debug_bounds("sidebar-section-header").expect("the section header");
        for selector in [
            "sidebar-collapse-all",
            "sidebar-expand-all",
            "add-project",
        ] {
            let control = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} is drawn"));
            assert!(
                control.right() <= filter.right(),
                "{selector} ends at {} inside the sidebar ending at {}",
                control.right(),
                filter.right()
            );
            assert!(
                control.top() >= filter.bottom() && control.bottom() <= section.bottom(),
                "{selector} sits in the section header under the filter"
            );
        }
        // The glyphs, not their 20px boxes: the `+` was text and the bulk
        // buttons smaller icons in boxes of one size.
        let glyphs = ["sidebar-expand-all-icon", "sidebar-collapse-all-icon", "add-project-icon"]
            .map(|selector| {
                cx.debug_bounds(selector)
                    .unwrap_or_else(|| panic!("{selector} is drawn"))
                    .size
            });
        assert!(
            glyphs.iter().all(|size| *size == glyphs[0]),
            "the three header glyphs share one size: {glyphs:?}"
        );
    }

    /// F-SID-10: the context menu's Remove Project asks the platform for
    /// confirmation before emitting anything — accepting emits RemoveProject
    /// with the project's id; cancelling emits nothing.
    #[gpui::test]
    async fn remove_project_context_item_confirms_before_emitting(cx: &mut gpui::TestAppContext) {
        let repo = scratch_repo("remove-project");

        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let projects = vec![SidebarProject {
            id: "proj-1".to_string(),
            name: "scratch".to_string(),
            is_git: true,
            root_path: repo.clone(),
            worktrees: vec![],
        }];
        let window = cx.add_window(|_window, cx| Sidebar::from_projects(projects, cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let sidebar_entity =
            cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar root"));
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let collected = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&sidebar_entity, move |_, event: &SidebarEvent, _| {
                collected.borrow_mut().push(event.clone());
            })
            .detach();
        });

        // Open the project's context menu and choose Remove Project.
        let remove_item = cx
            .debug_bounds("sidebar-row-0")
            .expect("the project row is drawn");
        cx.simulate_event(MouseDownEvent {
            position: remove_item.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: remove_item.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();
        let item = cx
            .debug_bounds("sidebar-context-item-remove-project")
            .expect("the context menu exposes Remove Project");
        cx.simulate_click(item.center(), Modifiers::none());
        cx.run_until_parked();

        // The platform prompt is up and nothing has been emitted yet.
        assert!(cx.has_pending_prompt(), "removal asks for confirmation");
        assert!(
            events.borrow().is_empty(),
            "nothing may be emitted before the user answers"
        );

        // Cancelling emits nothing.
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert!(
            events.borrow().is_empty(),
            "cancelling the prompt emits nothing, got {:?}",
            events.borrow()
        );

        // Accepting emits RemoveProject with the project's id.
        cx.simulate_event(MouseDownEvent {
            position: remove_item.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: remove_item.center(),
            button: MouseButton::Right,
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();
        let item = cx
            .debug_bounds("sidebar-context-item-remove-project")
            .expect("the context menu exposes Remove Project again");
        cx.simulate_click(item.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.has_pending_prompt(), "removal asks for confirmation");
        cx.simulate_prompt_answer("Remove from Sirio");
        cx.run_until_parked();
        let emitted = events.borrow();
        assert!(
            emitted
                .iter()
                .any(|event| matches!(event, SidebarEvent::RemoveProject(id) if id == "proj-1")),
            "accepting the prompt emits RemoveProject with the project's id, got {emitted:?}"
        );
    }

    fn sessions_fixture(cx: &mut Context<Sidebar>) -> Sidebar {
        let mut sidebar = tests_support::sidebar_with_one_project(cx);
        sidebar.set_worktree_tabs(
            1,
            vec![
                SidebarTab {
                    tab: SidebarTabRef::Open(1),
                    title: "Older chat".into(),
                    selected: false,
                    kind: TabKind::AgentChat,
                    agent: AgentMark::for_agent_id("claude"),
                    persistence_id: "tab-1".into(),
                    status: Some(ActivityStatus::Done),
                    last_event_at: Some(1_000),
                    unread: false,
                },
                SidebarTab {
                    tab: SidebarTabRef::Open(2),
                    title: "Newer chat".into(),
                    selected: true,
                    kind: TabKind::AgentChat,
                    agent: AgentMark::for_agent_id("codex"),
                    persistence_id: "tab-2".into(),
                    status: Some(ActivityStatus::Running),
                    last_event_at: Some(5_000),
                    unread: false,
                },
            ],
            cx,
        );
        sidebar.set_clock(5_000 + 3 * 60_000, cx);
        sidebar
    }

    #[gpui::test]
    async fn the_switch_shows_sessions_newest_first_and_reports_the_view(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| sessions_fixture(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        assert!(cx.debug_bounds("sidebar-tree").is_some(), "Projects is the default view");

        choose_from_title_menu(&mut cx, "sessions");

        assert!(cx.debug_bounds("sidebar-sessions").is_some());
        assert!(cx.debug_bounds("sidebar-tree").is_none());
        assert!(cx.debug_bounds("add-project").is_none(), "no + in the Sessions view");
        assert!(cx.debug_bounds("session-status-running-0").is_some(), "newest first");
        assert!(cx.debug_bounds("session-status-settled-1").is_some());
        assert!(matches!(
            events.borrow().last(),
            Some(SidebarEvent::ViewChanged(SidebarView::Sessions))
        ));
    }

    #[gpui::test]
    async fn clicking_a_session_selects_its_tab_and_close_asks_the_host(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| sessions_fixture(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        window
            .update(&mut cx, |sidebar, _window, cx| sidebar.set_view(SidebarView::Sessions, cx))
            .unwrap();
        cx.run_until_parked();
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);

        let row = cx.debug_bounds("session-1").expect("the older session");
        cx.simulate_click(row.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(matches!(events.borrow().last(), Some(SidebarEvent::SelectTab(1))));

        cx.simulate_mouse_move(row.center(), None, Modifiers::none());
        let close = cx.debug_bounds("session-close-1").expect("hover shows close");
        cx.simulate_click(close.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(matches!(events.borrow().last(), Some(SidebarEvent::CloseSessionTab(1))));
    }

    fn bell_fixture(status: Option<ActivityStatus>, cx: &mut Context<Sidebar>) -> Sidebar {
        let mut sidebar = tests_support::sidebar_with_one_project(cx);
        sidebar.set_worktree_tabs(
            1,
            vec![SidebarTab {
                tab: SidebarTabRef::Open(7),
                title: "Needs you".into(),
                selected: false,
                kind: TabKind::AgentChat,
                agent: AgentMark::for_agent_id("pi"),
                persistence_id: "tab-7".into(),
                status,
                last_event_at: Some(1_000),
                unread: false,
            }],
            cx,
        );
        sidebar
    }

    #[gpui::test]
    async fn the_bell_carries_the_attention_dot_in_both_views(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window =
            cx.add_window(|_window, cx| bell_fixture(Some(ActivityStatus::NeedsInput), cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-bell").is_some());
        assert!(cx.debug_bounds("sidebar-bell-dot-needs-input").is_some());
        window
            .update(&mut cx, |sidebar, _window, cx| sidebar.set_view(SidebarView::Sessions, cx))
            .unwrap();
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-bell-dot-needs-input").is_some());

        window
            .update(&mut cx, |sidebar, _window, cx| {
                sidebar.set_worktree_tabs(1, Vec::new(), cx)
            })
            .unwrap();
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-bell").is_some());
        assert!(cx.debug_bounds("sidebar-bell-dot-needs-input").is_none());
    }

    #[gpui::test]
    async fn choosing_a_bell_entry_selects_that_session_and_closes_the_menu(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window =
            cx.add_window(|_window, cx| bell_fixture(Some(ActivityStatus::NeedsInput), cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        click_control(&mut cx, "sidebar-bell");
        assert!(cx.debug_bounds("sidebar-bell-menu").is_some());
        click_control(&mut cx, "sidebar-bell-entry-0");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(matches!(events.borrow().last(), Some(SidebarEvent::SelectTab(7))));
        assert!(cx.debug_bounds("sidebar-bell-menu").is_none(), "the menu closes");
    }

    #[gpui::test]
    async fn the_empty_bell_says_nothing_needs_you(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| bell_fixture(Some(ActivityStatus::Done), cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-bell-dot-needs-input").is_none());
        click_control(&mut cx, "sidebar-bell");
        assert!(
            cx.debug_bounds("sidebar-bell-empty:Nothing needs you").is_some(),
            "the empty line draws its label"
        );
        assert!(cx.debug_bounds("sidebar-bell-entry-0").is_none());
    }

    fn bell_tab(id: usize, status: Option<ActivityStatus>, unread: bool) -> SidebarTab {
        SidebarTab {
            tab: SidebarTabRef::Open(id),
            title: format!("Chat {id}"),
            selected: false,
            kind: TabKind::AgentChat,
            agent: AgentMark::for_agent_id("pi"),
            persistence_id: format!("tab-{id}"),
            status,
            last_event_at: Some(1_000),
            unread,
        }
    }

    #[gpui::test]
    async fn an_error_outranks_a_needs_input_session_on_the_bell(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| {
            let mut sidebar = tests_support::sidebar_with_one_project(cx);
            sidebar.set_worktree_tabs(
                1,
                vec![
                    bell_tab(1, Some(ActivityStatus::NeedsInput), false),
                    bell_tab(2, Some(ActivityStatus::Error), false),
                ],
                cx,
            );
            sidebar
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-bell-dot-error").is_some());
        assert!(cx.debug_bounds("sidebar-bell-dot-needs-input").is_none());
    }

    #[gpui::test]
    async fn an_unread_session_alone_gives_the_unread_dot(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| {
            let mut sidebar = tests_support::sidebar_with_one_project(cx);
            sidebar.set_worktree_tabs(
                1,
                vec![bell_tab(1, Some(ActivityStatus::Done), true)],
                cx,
            );
            sidebar
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-bell-dot-unread").is_some());
        assert!(cx.debug_bounds("sidebar-bell-dot-error").is_none());
        assert!(cx.debug_bounds("sidebar-bell-dot-needs-input").is_none());
    }

    #[gpui::test]
    async fn a_running_session_does_not_re_render_its_neighbours(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| {
            let mut sidebar = sessions_fixture(cx);
            sidebar.set_cache_rows(true);
            sidebar.set_view(SidebarView::Sessions, cx);
            sidebar
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        let counts = |cx: &mut VisualTestContext| {
            window
                .update(cx, |sidebar, _window, cx| sidebar.session_render_counts(cx))
                .unwrap()
        };
        let before = counts(&mut cx);
        for _ in 0..10 {
            cx.background_executor.advance_clock(std::time::Duration::from_millis(40));
            cx.run_until_parked();
        }
        let after = counts(&mut cx);
        for ((key, was), (_, now)) in before.iter().zip(after.iter()) {
            if key == "tab-2" {
                assert!(*now >= was + 5, "the running session keeps animating");
            } else {
                assert_eq!(now, was, "session {key} must be replayed, not re-rendered");
            }
        }
    }

    #[gpui::test]
    async fn a_cached_session_row_is_redrawn_in_the_frame_its_status_changes(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        // Nothing animates: a running row's bloom asks for frames of its own,
        // and any frame after the change would hide a stale replay.
        let tab = |id: usize, at: i64, status| SidebarTab {
            tab: SidebarTabRef::Open(id),
            title: format!("Chat {id}"),
            selected: false,
            kind: TabKind::AgentChat,
            agent: AgentMark::for_agent_id("claude"),
            persistence_id: format!("tab-{id}"),
            status: Some(status),
            last_event_at: Some(at),
            unread: false,
        };
        let window = cx.add_window(|_window, cx| {
            let mut sidebar = tests_support::sidebar_with_one_project(cx);
            sidebar.set_worktree_tabs(
                1,
                vec![tab(1, 1_000, ActivityStatus::Done), tab(2, 5_000, ActivityStatus::Done)],
                cx,
            );
            sidebar.set_cache_rows(true);
            sidebar.set_view(SidebarView::Sessions, cx);
            sidebar
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert!(cx.debug_bounds("session-status-settled-1").is_some());
        assert!(cx.debug_bounds("session-idle-1").is_none());

        // The change's own frame is the last one drawn: nothing else asks for
        // another. A row replayed from its cache records no debug bounds, so
        // its new selector proves it was drawn in that frame from its new
        // inputs; a stale replay leaves the row with none.

        window
            .update(&mut cx, |sidebar, _window, cx| {
                sidebar.set_worktree_tabs(
                    1,
                    vec![tab(1, 1_000, ActivityStatus::Idle), tab(2, 5_000, ActivityStatus::Done)],
                    cx,
                )
            })
            .unwrap();
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("session-idle-1").is_some(),
            "the changed row is drawn anew, not replayed from its cache"
        );
    }

    /// An archived chat in worktree row 1 of `sidebar_with_one_project` —
    /// its path read from the fixture, so the projection resolves it.
    fn closed(sidebar: &Sidebar, tab_id: &str, closed_at: i64) -> ClosedSession {
        let worktree_path = sidebar
            .rows
            .iter()
            .find(|row| row.id == 1 && row.kind == RowKind::Worktree)
            .and_then(|row| row.path.clone())
            .expect("worktree row 1 has a path");
        ClosedSession {
            tab_id: tab_id.into(),
            worktree_path,
            title: format!("{tab_id} chat"),
            agent: AgentMark::for_agent_id("claude"),
            closed_at,
        }
    }

    #[gpui::test]
    async fn a_closed_chat_reopens_on_click_and_deletes_only_after_confirmation(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| {
            let mut sidebar = sessions_fixture(cx);
            let archived = vec![closed(&sidebar, "old-chat", 10)];
            sidebar.set_closed_sessions(archived, cx);
            sidebar.set_view(SidebarView::Sessions, cx);
            sidebar
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        assert!(cx.debug_bounds("sidebar-closed-group").is_some());

        let row = cx.debug_bounds("closed-session-0").expect("the closed chat");
        cx.simulate_click(row.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(matches!(
            events.borrow().last(),
            Some(SidebarEvent::ReopenClosedChat(id)) if id == "old-chat"
        ));

        cx.simulate_mouse_move(row.center(), None, Modifiers::none());
        let delete = cx.debug_bounds("closed-session-delete-0").expect("hover shows delete");
        cx.simulate_click(delete.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            !events.borrow().iter().any(|event| matches!(event, SidebarEvent::DeleteClosedChat(_))),
            "the first click only arms"
        );
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("closed-session-confirm-0").is_none(), "escape disarms");

        cx.simulate_mouse_move(row.center(), None, Modifiers::none());
        let delete = cx.debug_bounds("closed-session-delete-0").expect("delete again");
        cx.simulate_click(delete.center(), Modifiers::none());
        cx.run_until_parked();
        let confirm = cx.debug_bounds("closed-session-confirm-0").expect("armed");
        cx.simulate_click(confirm.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(matches!(
            events.borrow().last(),
            Some(SidebarEvent::DeleteClosedChat(id)) if id == "old-chat"
        ));
    }

    #[gpui::test]
    async fn sidebar_view_switches_disarm_pending_closed_delete(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| {
            let mut sidebar = sessions_fixture(cx);
            sidebar.set_closed_sessions(vec![closed(&sidebar, "old-chat", 10)], cx);
            sidebar.set_view(SidebarView::Sessions, cx);
            sidebar
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let row = cx.debug_bounds("closed-session-0").expect("closed chat");
        cx.simulate_mouse_move(row.center(), None, Modifiers::none());
        let delete = cx.debug_bounds("closed-session-delete-0").expect("delete");
        cx.simulate_click(delete.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("closed-session-confirm-0").is_some(), "delete is armed");

        window
            .update(&mut cx, |sidebar, _window, cx| sidebar.set_view(SidebarView::Projects, cx))
            .unwrap();
        window
            .update(&mut cx, |sidebar, _window, cx| sidebar.set_view(SidebarView::Sessions, cx))
            .unwrap();
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("closed-session-confirm-0").is_none(),
            "set_view disarms"
        );

        let row = cx.debug_bounds("closed-session-0").expect("closed chat again");
        cx.simulate_mouse_move(row.center(), None, Modifiers::none());
        let delete = cx.debug_bounds("closed-session-delete-0").expect("delete again");
        cx.simulate_click(delete.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("closed-session-confirm-0").is_some(),
            "delete is re-armed"
        );

        choose_from_title_menu(&mut cx, "projects");
        choose_from_title_menu(&mut cx, "sessions");
        assert!(
            cx.debug_bounds("closed-session-confirm-0").is_none(),
            "view switch disarms"
        );
    }

    #[gpui::test]
    async fn focusing_filter_disarms_pending_closed_delete(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| {
            let mut sidebar = sessions_fixture(cx);
            sidebar.set_closed_sessions(vec![closed(&sidebar, "old-chat", 10)], cx);
            sidebar.set_view(SidebarView::Sessions, cx);
            sidebar
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let row = cx.debug_bounds("closed-session-0").expect("closed chat");
        cx.simulate_mouse_move(row.center(), None, Modifiers::none());
        let delete = cx.debug_bounds("closed-session-delete-0").expect("delete");
        cx.simulate_click(delete.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("closed-session-confirm-0").is_some(), "delete is armed");

        click_control(&mut cx, "sidebar-search");
        assert!(
            cx.debug_bounds("closed-session-confirm-0").is_none(),
            "filter focus disarms"
        );
    }

    #[gpui::test]
    async fn the_closed_group_collapses(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window = cx.add_window(|_window, cx| {
            let mut sidebar = sessions_fixture(cx);
            let archived = vec![closed(&sidebar, "a", 2), closed(&sidebar, "b", 1)];
            sidebar.set_closed_sessions(archived, cx);
            sidebar.set_view(SidebarView::Sessions, cx);
            sidebar
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("closed-session-1").is_some());
        let band = cx.debug_bounds("sidebar-closed-group").expect("band");
        cx.simulate_click(band.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("closed-session-0").is_none());
        assert!(cx.debug_bounds("sidebar-closed-group").is_some(), "the band stays");
    }

    #[gpui::test]
    async fn arrows_and_enter_walk_open_then_closed_sessions(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(tree_keys::init);
        let window = cx.add_window(|_window, cx| {
            let mut sidebar = sessions_fixture(cx);
            let archived = vec![closed(&sidebar, "old-chat", 10)];
            sidebar.set_closed_sessions(archived, cx);
            sidebar.set_view(SidebarView::Sessions, cx);
            sidebar
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);
        let row = cx.debug_bounds("session-0").expect("first session");
        cx.simulate_click(row.center(), Modifiers::none()); // focuses the list, cursor 0
        cx.run_until_parked();

        cx.simulate_keystrokes("down down enter");
        cx.run_until_parked();
        assert!(matches!(
            events.borrow().last(),
            Some(SidebarEvent::ReopenClosedChat(id)) if id == "old-chat"
        ));
    }

    #[gpui::test]
    async fn the_minute_clock_runs_only_in_the_sessions_view(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| sessions_fixture(cx));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let running = |cx: &mut VisualTestContext| {
            window.update(cx, |sidebar, _window, _cx| sidebar.clock_running()).unwrap()
        };
        assert!(!running(&mut cx), "no clock in the Projects view");
        window
            .update(&mut cx, |sidebar, _window, cx| sidebar.set_view(SidebarView::Sessions, cx))
            .unwrap();
        cx.run_until_parked();
        assert!(running(&mut cx));
        window
            .update(&mut cx, |sidebar, _window, cx| sidebar.set_view(SidebarView::Projects, cx))
            .unwrap();
        cx.run_until_parked();
        assert!(!running(&mut cx), "switching away drops the clock");
    }

    #[gpui::test]
    async fn keyboard_activation_disarms_pending_closed_delete(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(tree_keys::init);
        let window = cx.add_window(|_window, cx| {
            let mut sidebar = sessions_fixture(cx);
            let archived = vec![closed(&sidebar, "old-chat", 10)];
            sidebar.set_closed_sessions(archived, cx);
            sidebar.set_view(SidebarView::Sessions, cx);
            sidebar
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        let sidebar = cx.update(|window, _| window.root::<Sidebar>().flatten().expect("sidebar"));
        let events = tests_support::collect_events(&sidebar, &mut cx);

        let open_row = cx.debug_bounds("session-0").expect("first session");
        cx.simulate_click(open_row.center(), Modifiers::none());
        cx.run_until_parked();
        let closed_row = cx.debug_bounds("closed-session-0").expect("closed chat");
        cx.simulate_mouse_move(closed_row.center(), None, Modifiers::none());
        let delete = cx
            .debug_bounds("closed-session-delete-0")
            .expect("hover shows delete");
        cx.simulate_click(delete.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("closed-session-confirm-0").is_some(), "delete is armed");

        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        assert!(cx.debug_bounds("closed-session-confirm-0").is_none(), "Enter disarms delete");
        assert!(matches!(events.borrow().last(), Some(SidebarEvent::SelectTab(1))));
    }
}
