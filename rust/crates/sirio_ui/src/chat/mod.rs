//! The chat transcript and composer, driven by real ACP events.
//!
//! This first Rust implementation owns a linear transcript and one live ACP
//! session, same scope as `Sidebar`'s fixture model: the connection lifecycle
//! and view model live here so the transcript renderer stays deterministic.

use gpui::{
    AnyElement, App, BorderStyle, Bounds, ClipboardItem, Context, CursorStyle, DispatchPhase,
    Edges, Element, ElementId, Entity, EventEmitter, ExternalPaths, FocusHandle, Focusable,
    FollowMode, FontWeight, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId,
    KeyBinding, KeyDownEvent, LayoutId, ListAlignment, ListSizingBehavior, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, ScrollHandle, SharedString,
    StyledText, Task, Window, actions, canvas, div, list, point, prelude::*, px, quad, relative,
    transparent_black,
};
use sirio_chat::{
    AgentCommand, AgentMode, AvailableCommandInfo, ChatClient, ChatError, ContextUsage,
    EffortOption, FastMode, ImageAttachment, LaunchSpec, ModeCatalog, ModelCatalog, ModelOption,
    SessionNotice, THINKING_DISPLAYS, ThinkingDisplay, ToolCallContentInfo, ToolCallDiff,
    ToolCallLocationInfo, TraceEvent,
};
use sirio_git::{GitActions, status as git_status};
use sirio_persistence::{
    AppDatabase, ChatEntry, ChatPermissionOption, ChatPermissionOutcome, ChatPlanEntry,
    ChatSessionSummary, ChatToolLocation, ChatTranscript, ChatTurn,
};
use sirio_theme::Theme;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::caret;
use crate::composer_prefs::ComposerPrefs;
use crate::markdown::{
    self, FileLinkInputs, MarkdownBlocks, Policy, SelectionHost, StreamingDoc, Surface, ViewFlags,
    markdown_view,
};
use crate::popup::{Filter, Popup, reap_popup};
use crate::sidebar::icons::{Icon, IconElement, IconSize};

#[cfg(test)]
mod band_tests;
#[cfg(test)]
mod ely_tests;
#[cfg(test)]
mod markdown_tests;
#[cfg(test)]
mod retry_tests;
pub(crate) mod identity;
mod agent_title;
mod background;
pub use background::{BackgroundEntry, tail_lines};
pub(crate) mod background_view;
mod bypass;
mod composer_height;
mod composer_row;
mod composer_view;
mod controls;
pub(crate) mod file_links;
use file_links::file_link_target;
mod history;
mod jump;
mod limit_card;
mod limit_notice;
pub(crate) mod list_scroll;
mod menus;
mod message_actions;
mod mode_cycle;
mod prompt_history;
pub use prompt_history::PromptRecord;
mod question_dock;
mod quote;
mod retry;
mod reply_meta;
use reply_meta::{ReplyMeta, reply_model};
mod reveal;
mod visible_text;
mod session_panel;
mod shell_block;
mod usage_card;
mod widget_asks;
pub(crate) use widget_asks::WIDGET_ASK_BASE;
use widget_asks::WidgetAsks;
mod widget_lookup;
mod widget_slot;
mod status_line;
mod thought;
mod tool_calls;
pub mod trace;
mod transcript;
mod turn_rail;
use ely_gpui_component::forms::{InputEvent, TextInput};
pub use composer_row::ComposerSnapshot;
pub use session_panel::{
    RowSnapshot, SectionSnapshot, SessionPanelAction, SessionPanelSnapshot,
};
use composer_view::{
    TokenPopup, assemble_prompt, effort_target, mention_token, normalized_record, slash_token,
    starts_on_high,
};
pub use question_dock::ElicitationAct;
use question_dock::{DockCancel, DockConfirm, DockNext, DockPrevious};
use trace::{RevealTarget, TraceStore};

/// Boots the Ely theme the chat draws with. Code blocks are highlighted by the Markdown code
/// hook (`markdown::code`), which needs no registration.
pub fn init(cx: &mut App) {
    crate::ely::init(cx);
}

/// The opener of a link in a reply or in a subagent's text. Only the view calls it, and only for a
/// left click with nothing dragged or selected (`markdown::ClickGate`): a file the response named
/// opens in Sirio's editor, a web address in the system's, and nothing else is opened (the
/// build's allowlist leaves no other link, and a `#anchor` of a table of contents is inert here).
fn reply_links(chat: Entity<Chat>) -> markdown::LinkHandler {
    Rc::new(move |url, _window, cx| {
        chat.update(cx, |chat, cx| chat.open_reply_link(url, cx));
    })
}

/// A right press on a body leaves the link under it for the transcript's own handler, which
/// opens the menu: the body hears the press first.
fn remember_pressed_link(chat: Entity<Chat>) -> markdown::MenuHandler {
    Rc::new(move |press, _, cx| {
        chat.update(cx, |chat, _| chat.pressed_link = Some((press.position, press.link)));
    })
}

/// A transcript reply: part of the chat's one selection, so a drag across it selects its
/// visible text. Copy reads that text from the transcript's text (`document`), except for a drag
/// that ends in a reply being revealed, which copies the blocks last drawn (`reveal.rs`). Where
/// the last paint drew its links is reported to the control socket, and a right press leaves the
/// link under it for the transcript's menu.
fn reply_body(
    document: &MarkdownBlocks,
    interaction: TranscriptInteraction,
    source_start: usize,
) -> impl IntoElement {
    let chat = interaction.chat.clone();
    let view = markdown_view(
        document,
        SelectionHost::Transcript {
            source_start,
            interaction,
        },
        reply_links(chat.clone()),
        ViewFlags {
            web_pictures: true,
            sections: None,
            cull: true,
        },
    )
    .on_menu(remember_pressed_link(chat.clone()));
    let layouts = view.layouts();
    // Painted after the view: it only notes whose layouts this frame filled (a handle, no
    // arithmetic); the rows are made from them when someone reads them.
    let report = canvas(
        |_, _, _| (),
        move |_, _, _, cx| {
            let painted = chat.read(cx).transcript_links.clone();
            painted.borrow_mut().push(layouts.clone());
        },
    )
    .absolute()
    .size(px(0.0));
    div().w_full().child(view).child(report)
}

/// A subagent card's text: not part of the transcript selection, but a file it names still
/// opens in Sirio. `key` names this body among the others on screen, the same on every frame.
fn card_body(document: &MarkdownBlocks, chat: Entity<Chat>, key: String) -> impl IntoElement {
    let menu = remember_pressed_link(chat.clone());
    div().w_full().debug_selector(move || key).child(
        markdown_view(
            document,
            SelectionHost::None,
            reply_links(chat),
            ViewFlags {
                web_pictures: true,
                sections: None,
                cull: false,
            },
        )
        .on_menu(menu),
    )
}

/// The rows for every link the last painted frame drew, body by body in paint order.
fn transcript_link_rows(painted: &[markdown::BodyLayouts]) -> Vec<BTreeMap<String, String>> {
    let mut rows = Vec::new();
    for layouts in painted {
        record_links(layouts, &mut rows);
    }
    rows
}

/// Debug builds only: every text the last painted frame drew, with the box `x`, `y`, `w`, `h` in
/// window pixels, body by body in paint order. An E2E reads it to see that what a jump drew
/// covers the transcript's viewport.
#[cfg(debug_assertions)]
fn transcript_text_row_boxes(painted: &[markdown::BodyLayouts]) -> Vec<BTreeMap<String, String>> {
    painted
        .iter()
        .flat_map(|layouts| layouts.text_rows())
        .map(|(bounds, text)| {
            BTreeMap::from([
                ("text".to_string(), text),
                ("x".to_string(), format!("{:.1}", f32::from(bounds.left()))),
                ("y".to_string(), format!("{:.1}", f32::from(bounds.top()))),
                ("w".to_string(), format!("{:.1}", f32::from(bounds.size.width))),
                ("h".to_string(), format!("{:.1}", f32::from(bounds.size.height))),
            ])
        })
        .collect()
}

/// Adds a row to `out` for every link the last paint of a body drew, in window pixels: the
/// `kind` (`file` for a file link, `web` otherwise), the `label` as written, the `target`, the
/// point `x`, `y` a few pixels into the label at its vertical middle, and `w`, how wide the
/// label painted (its first line, when it wraps).
fn record_links(layouts: &markdown::BodyLayouts, out: &mut Vec<BTreeMap<String, String>>) {
    for link in layouts.links() {
        let inset = px(4.0).min(link.width / 2.0);
        let kind = if file_link_target(&link.url).is_some() {
            "file"
        } else {
            "web"
        };
        out.push(BTreeMap::from([
            ("kind".to_string(), kind.to_string()),
            ("label".to_string(), link.label),
            ("target".to_string(), link.url),
            (
                "x".to_string(),
                format!("{:.1}", f32::from(link.start.x + inset)),
            ),
            (
                "y".to_string(),
                format!("{:.1}", f32::from(link.start.y + link.line_height / 2.0)),
            ),
            ("w".to_string(), format!("{:.1}", f32::from(link.width))),
        ]));
    }
}

/// The Ely chat reading column at the default Sirio scale.
pub(crate) const TRANSCRIPT_WIDTH: f32 = 760.0;
pub(crate) const CARD_H_PADDING: f32 = 14.0;
/// The tallest the queue's entry list grows before it scrolls (D-CHAT-03):
/// about five rows, Zed's `max_h_40`, so a long queue never pushes the
/// composer card off the pane.
pub(crate) const QUEUE_MAX_HEIGHT: f32 = 160.0;
pub(crate) const CARD_V_PADDING: f32 = 10.0;

pub(crate) const TURN_BOTTOM_PADDING: f32 = 28.0;

/// Ten megabytes: past this point a stray drop or paste would stall a turn
/// (base64 costs about a third more than the file) instead of enriching it
/// — the same cap as the Swift original's `FileDrop`.
pub(crate) const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;

/// Caps the model picker's result list at roughly 8 rows before it scrolls,
/// so an agent advertising dozens of models (`github-copilot/*`, `nvidia/*`)
/// renders a popover instead of a window-filling one.
const MODEL_PICKER_LIST_MAX_H: f32 = 260.0;

/// A reply as the chat shows it, before the files it names are looked up: what a restored
/// entry and a test hold until `parse_linked_markdown` has the worktree.
fn parse_chat_markdown(source: &str) -> MarkdownBlocks {
    let _perf = sirio_perf::span("Chat.parse_markdown", source.len() as u64);
    markdown::build(
        source,
        &mut Policy {
            surface: Surface::Chat,
            base: None,
            diagrams: None,
            file_links: None,
        },
    )
}

/// What a reply in the chat lets through: the files it names are links. The one Policy of a
/// whole build and of a streamed one, so the two cannot read a reply differently.
fn with_linked_policy<R>(
    cwd: &Path,
    memo: &mut file_links::FileLinkMemo,
    read: impl FnOnce(&mut Policy<'_>) -> R,
) -> R {
    let home = std::env::home_dir();
    read(&mut Policy {
        surface: Surface::Chat,
        base: Some(cwd),
        diagrams: None,
        file_links: Some(FileLinkInputs {
            worktree: cwd,
            home: home.as_deref(),
            memo,
        }),
    })
}

/// [`with_linked_policy`] for what a frame draws of a live reply: the files it names are looked
/// up in `memo`, which the build of the received text filled, and the disk is never asked, so a
/// frame never waits for it. A candidate the memo has not seen is plain text.
fn with_lookup_policy<R>(
    cwd: &Path,
    memo: &mut file_links::FileLinkMemo,
    read: impl FnOnce(&mut Policy<'_>) -> R,
) -> R {
    memo.lookup_only(true);
    let made = with_linked_policy(cwd, &mut *memo, read);
    memo.lookup_only(false);
    made
}

/// Whether `entry` is news about the session that sits below a reply without ending it: a chunk
/// that arrives after it still grows the reply (`Chat::streamed_entry`), and the reply stays live.
fn is_aside(entry: &Entry) -> bool {
    matches!(
        entry,
        Entry::Notice {
            kind: NoticeKind::Compaction | NoticeKind::BackgroundTask | NoticeKind::Warning,
            ..
        } | Entry::Shell(_)
    )
}

/// What the list draws on a row because of the limit card (`Chat::limit_card_role`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LimitCardRole {
    /// The card itself, on the warning notice's row.
    Card,
    /// Nothing: the error row the card stands in for.
    Covered,
}

/// An assistant response's document with the files it names marked as links.
/// The disk is asked here, while the document is built, and never while it
/// paints; `memo` answers a candidate already seen in this response.
fn parse_linked_markdown(
    source: &str,
    cwd: &Path,
    memo: &mut file_links::FileLinkMemo,
) -> MarkdownBlocks {
    let _perf = sirio_perf::span("Chat.parse_markdown", source.len() as u64);
    with_linked_policy(cwd, memo, |policy| markdown::build(source, policy))
}

/// The same document, for a reply that is still arriving: `source` is the reply so far, and
/// `stream` parses only the part of it that can still change.
fn stream_linked_markdown(
    stream: &mut StreamingDoc,
    source: &str,
    cwd: &Path,
    memo: &mut file_links::FileLinkMemo,
) -> MarkdownBlocks {
    let _perf = sirio_perf::span("Chat.parse_markdown", source.len() as u64);
    with_linked_policy(cwd, memo, |policy| stream.update(source, policy))
}

actions!(
    chat_composer,
    [
        Send,
        Cancel,
        CopyTranscript,
        /// Paste into the composer: a picture on the clipboard becomes an
        /// attachment; anything else falls through to the field's own paste.
        PasteComposer,
        PopupPrevious,
        PopupNext,
        PopupAccept,
        /// Shift+Tab: the next permission mode, as the mode menu lists them.
        CycleMode,
        /// The catalogue popups (model, mode, thinking): the keys mark a row
        /// and Enter chooses it.
        PickerPrevious,
        PickerNext,
        PickerChoose
    ]
);

actions!(
    chat_question_answer,
    [SendAnswer, CancelAnswer, LeaveAnswer]
);

/// One option offered by an open question, drawn as a row of the dock.
#[derive(Clone, Debug, PartialEq, Eq)]
struct AnswerOption {
    /// Protocol option id sent back to the agent.
    id: String,
    /// Human-readable label.
    label: String,
    /// What choosing it means, shown under the label. Only a native
    /// `AskUserQuestion` option carries one; never persisted.
    description: Option<String>,
    /// Whether the option declines the request.
    is_rejection: bool,
}

/// Free-text input offered on a question card.
#[derive(Clone, Debug, PartialEq, Eq)]
struct AnswerTextInput {
    /// Placeholder shown in the empty field.
    placeholder: Option<String>,
    /// Text prefilled into the field.
    prefill: Option<String>,
}

impl AnswerTextInput {
    /// The declared placeholder; otherwise one that says where the field
    /// sits — below listed answers it is the way to say something else.
    fn placeholder(&self, after_options: bool) -> String {
        self.placeholder.clone().unwrap_or_else(|| {
            if after_options {
                "Type something else…".into()
            } else {
                "Type an answer".into()
            }
        })
    }
}

/// One row of the agent's plan, as rendered on the Plan card.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PlanEntryRow {
    /// Human-readable description of the task.
    content: String,
    /// Wire status: `pending`, `in_progress`, or `completed`.
    status: String,
}

/// A pending approval attached to the Plan card (F-CHAT-24).
#[derive(Clone, Debug, PartialEq, Eq)]
struct PlanApproval {
    /// Handle passed to [`ChatClient::respond_permission`]..
    request_id: u64,
    /// Title of the tool asking for approval.
    title: String,
    /// Offered choices.
    options: Vec<AnswerOption>,
    /// Chosen option label, once answered.
    resolved: Option<String>,
    /// No longer answerable.
    expired: bool,
    /// The agent took the request back; `expired` is set too, and the card
    /// says so rather than that the turn ended.
    withdrawn: bool,
}

/// F-CHAT-25: the live state of the question-card answer field — which
/// request's field owns focus, and its draft text. One field can be focused
/// at a time, so the state is a single slot rather than a map.
#[derive(Clone, Debug, PartialEq, Eq)]
struct QuestionAnswerState {
    /// Focus handle of the answer field.
    focus: FocusHandle,
    /// Draft text of the focused answer field.
    draft: String,
    /// The request whose answer field currently holds focus.
    for_request: Option<u64>,
}

/// The question dock's own state: its focus, the row the keyboard is on,
/// and the request that row belongs to, so a new question starts on its
/// first row.
#[derive(Clone, Debug)]
struct QuestionDockState {
    /// Focus handle of the dock.
    focus: FocusHandle,
    /// The selected row, clamped to the open question's rows when read.
    selected: usize,
    /// The request and step `selected` belongs to: a form's next field is a
    /// new question, so it starts on its own row and is armed afresh.
    for_request: Option<(u64, usize)>,
    /// When the current request first appeared in the dock.
    shown_at: Option<std::time::Instant>,
    /// Where each row was last painted, in window pixels, by row index.
    row_bounds: Rc<RefCell<BTreeMap<usize, Bounds<Pixels>>>>,
    /// The scroll of the question's body, to know whether its end has been seen.
    body_scroll: ScrollHandle,
    /// The last mouse press on a row of the dock: request, step, row and when it began. A
    /// widget's card counts a click only if its press began after the dock armed.
    press: Option<(u64, usize, usize, std::time::Instant)>,
}

/// A tool call nested inside a subagent task card.
#[derive(Clone, Debug)]
struct SubagentToolCall {
    id: String,
    title: String,
    status: String,
    kind: String,
    content: Vec<ToolCallContentInfo>,
    locations: Vec<ToolCallLocationInfo>,
    expanded: bool,
    duration_ms: Option<u64>,
    /// The subagent that made the call, when it is not the card's own.
    agent: Option<String>,
}

/// One piece of a subagent card, in the order it happened.
#[derive(Clone, Debug)]
enum SubagentPart {
    /// What the subagent was asked to do.
    Prompt { text: String },
    /// A call the subagent made.
    Call(SubagentToolCall),
    /// What the subagent said.
    Text {
        agent: Option<String>,
        text: String,
        document: MarkdownBlocks,
    },
    /// What the subagent thought; `open` is the reader's say, folded at first.
    Thought {
        agent: Option<String>,
        text: String,
        open: bool,
    },
}

/// One rendered element of the transcript.
#[derive(Clone, Debug)]
enum Entry {
    /// The user's own turn, shown as the gallery's right-aligned raised pill.
    User {
        text: String,
        at: Option<chrono::DateTime<chrono::Local>>,
    },
    /// A streamed assistant reply, grown in place as chunks arrive.
    ///
    /// The parsed tree is updated at ingestion time rather than during
    /// rendering, so a redraw never reparses the entire reply.
    ///
    /// `stream` is what builds the tree while the reply arrives. It is `Some` only while a turn
    /// streams: the first chunk of a reply starts it only if `Chat::streaming` is set, and
    /// `Chat::finish_reply` ends it (with a full build) at the turn's end, at Stop and when the
    /// client is lost. A reply restored, made whole, or arriving outside a streaming turn has none,
    /// and each of its chunks is a full build.
    Assistant {
        text: String,
        document: MarkdownBlocks,
        stream: Option<Box<StreamingDoc>>,
        /// What the reply's header says: when it began and which model answered.
        meta: ReplyMeta,
    },
    /// A streamed reasoning chunk, visually distinct from the reply.
    ///
    /// `open` is the reader's say over the body (`thought::Takeover`): until
    /// they press the header it follows the run — open while the thought
    /// streams, folded once it settles. `started` is view state (the first
    /// chunk's instant); `duration_ms` is what the settling entry stored and
    /// what persists. A restored thought has neither `started` nor a live
    /// run, so it opens closed as before (F-CHAT-21).
    Thought {
        text: String,
        open: thought::Takeover,
        started: Option<std::time::Instant>,
        duration_ms: Option<u64>,
    },
    /// A tool call, tracked by protocol id so later updates can patch it.
    ///
    /// `kind`, `content`, `locations`, `raw_input` and `raw_output` are the
    /// protocol's widened tool-call surface (F-CHAT-23/-31/-32) — a diff or
    /// text result, the files touched, and the raw input/output the agent
    /// reported, when it reported them. `expanded` starts `false`, same as
    /// `Thought` (F-CHAT-21): the card renders as one line until the reader
    /// opts in.
    ToolCall {
        id: String,
        title: String,
        status: String,
        kind: String,
        content: Vec<ToolCallContentInfo>,
        locations: Vec<ToolCallLocationInfo>,
        raw_input: Option<String>,
        raw_output: Option<String>,
        expanded: bool,
        duration_ms: Option<u64>,
    },
    /// A Task/dispatch tool call whose following live calls are presented as
    /// the child agent's work. ACP v1/v2 carry no parent-child relation, so
    /// this is deliberately a conservative presentation grouping based on
    /// the parent tool's title/input and its in-progress lifetime.
    ///
    /// A native Claude card (`by_parent`) is not a guess: its parts came from
    /// the CLI tagged with this card's id, and its status is the subagent's.
    SubagentTask {
        id: String,
        title: String,
        status: String,
        parts: Vec<SubagentPart>,
        expanded: bool,
        by_parent: bool,
        duration_ms: Option<u64>,
    },
    /// A question the agent put to the user, answered in place (F-CHAT-25).
    /// `resolved` is the recorded answer once one is chosen or typed;
    /// `expired` means the turn ended and the card is no longer answerable.
    Permission {
        request_id: u64,
        /// Tool title naming the asker.
        title: String,
        /// Structured question body; empty for plain permission gates.
        prompt: String,
        options: Vec<AnswerOption>,
        /// Free-text input when the question offers one.
        text_input: Option<AnswerTextInput>,
        /// Whether the request carried a structured question rather than a
        /// plain tool gate: a Pi question (prompt blanked because it repeats
        /// its header) and a permission (no prompt) look alike otherwise.
        is_question: bool,
        resolved: Option<String>,
        expired: bool,
        /// The user dismissed an unrenderable request; distinct from denial.
        dismissed: bool,
        /// The agent took the request back; `expired` is set too.
        withdrawn: bool,
        /// What the CLI said about the ask beyond its title. `None` for ACP,
        /// a restored card and a structured question.
        detail: Option<sirio_chat::PermissionDetail>,
    },
    /// An MCP server's request for input: a form walked one field at a
    /// time, or a link to open. Answered from the question dock, and never
    /// persisted: it is a live request, not part of the conversation.
    Elicitation {
        request_id: u64,
        server: String,
        message: String,
        prompt: sirio_chat::ElicitationPrompt,
        /// The field the dock is on; `fields.len()` is the review.
        step: usize,
        /// The answers so far, by field name, in the order they were given.
        values: serde_json::Map<String, serde_json::Value>,
        /// Why the current step did not take the typed answer.
        error: Option<String>,
        /// What the user answered: `accepted`, `declined` or `cancelled`.
        resolved: Option<&'static str>,
        /// The turn ended with no answer.
        expired: bool,
        /// `expired` because Sirio's own timer ran out, not because the turn
        /// ended: the turn goes on and the CLI was told `cancel`.
        timed_out: bool,
        /// The agent took the request back.
        withdrawn: bool,
        /// The server said the page flow finished.
        completed: bool,
    },
    /// The agent's execution plan (F-CHAT-24). Replaced in place as entries
    /// advance; a pending approval attaches its option buttons to the card.
    Plan {
        entries: Vec<PlanEntryRow>,
        approval: Option<PlanApproval>,
    },
    /// The muted timestamp/rule footer closing out one completed turn.
    TurnFooter(String),
    /// A note about the session itself, placed where it happened: the
    /// context was compacted, a background task ended, the plan ran out.
    /// Sentence already written at ingestion, the way `TurnFooter` stores
    /// its own rendered text.
    Notice { text: String, kind: NoticeKind },
    /// A file-restore preview for one user turn: the dry-run answer, or
    /// the agent's refusal sentence when it cannot rewind. Never
    /// persisted — it describes a filesystem state, not a conversation.
    RewindPreview {
        files: Vec<String>,
        insertions: u64,
        deletions: u64,
        /// Some when the agent refused: the reason, and no Confirm button.
        error: Option<String>,
    },
    /// A file restore that ran: what came back. Never persisted, same
    /// reason as the preview.
    RewindReport {
        files: Vec<String>,
        insertions: u64,
        deletions: u64,
        skipped_links: u64,
    },
    /// What the CLI answered to a command it ran itself (`/usage`): the
    /// command's name and its text, already cleaned for display. Never
    /// persisted: it states the account as it is right now. With a `report`
    /// (a `/usage` that carried the CLI's `usage_report`) the card is drawn
    /// and copied instead of the text.
    CommandOutput {
        command: String,
        text: String,
        report: Option<sirio_chat::UsageReport>,
    },
    /// A shell command the user ran from the composer with a `!` draft: its output and how it
    /// ended. An aside, like a notice: a reply that is streaming keeps joining its own entry
    /// past it.
    Shell(shell_block::ShellBlock),
    /// A transport failure, surfaced instead of silently doing nothing.
    Error {
        message: String,
        retryable: bool,
        kind: ErrorKind,
    },
}

/// What a chat says about its own progress, for the shell's activity
/// indicators.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChatClaim {
    Running,
    NeedsInput,
    Done,
}

/// A socket-safe projection of the one chat entity that GPUI renders.
///
/// The shell owns protocol encoding; this type keeps the UI independent of
/// the control transport while making the rendered state observable there.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatControlSnapshot {
    pub status: String,
    pub composer_text: String,
    /// The front of the queue — what sends when the running turn ends.
    /// Kept as a flat string for the `surface.chat.read` readers that
    /// predate the multi-entry queue.
    pub queued_text: String,
    /// The whole queue, front first.
    pub queued: Vec<String>,
    /// The queue is held after a failed turn: nothing in it is sent until a turn ends well.
    pub queue_held: bool,
    /// The line drawn under the held queue, `None` while it is not shown.
    pub queue_held_line: Option<String>,
    pub transcript: Vec<BTreeMap<String, String>>,
    /// The session panel's column: whether it is open, whether it is drawn
    /// at this width, and each section's rows.
    pub session_panel: SessionPanelSnapshot,
    /// The composer band: its layout, where it and its parts were laid out,
    /// what the layout moved into the overflow menu and the permission icon.
    pub composer: ComposerSnapshot,
    /// The transcript row at the top of the list: where a reveal landed.
    pub first_visible_entry: usize,
    /// The last transcript row the list drew, from what it laid out. A row that is the
    /// transcript's last cannot reach the top of a list that fills its pane, so a reveal of
    /// it is read as `first_visible_entry <= row <= last_visible_entry`.
    pub last_visible_entry: usize,
    /// The links the transcript's last paint drew: `kind` (`file` or `web`),
    /// `label`, `target`, `x`, `y` (window pixels, a few px into the label at
    /// its vertical middle) and `w` (the label's painted width).
    pub transcript_links: Vec<BTreeMap<String, String>>,
    /// The whole transcript as the selection's offset space reads it. Debug builds only: it
    /// copies the transcript, and an E2E reads it.
    #[cfg(debug_assertions)]
    pub transcript_text: String,
    /// Debug builds only: the boxes of the texts the last paint drew (`x`, `y`, `w`, `h`).
    #[cfg(debug_assertions)]
    pub transcript_text_rows: Vec<BTreeMap<String, String>>,
    /// Debug builds only: the day separators the transcript draws, one row each. `kind` is
    /// `daySeparator`, `entry` the user entry the separator sits above, `label` Ely's words for
    /// its day seen from today. Not rows of `transcript`: those are the entries in order, and a
    /// row between them would move every position the readouts and `retry { entry }` name.
    #[cfg(debug_assertions)]
    pub day_separators: Vec<BTreeMap<String, String>>,
    /// Debug builds only: what Continue does now (`RetryAction::wire`, `none` when it has no
    /// button), and the transcript row that carries it, `None` when none does.
    #[cfg(debug_assertions)]
    pub continue_action: String,
    #[cfg(debug_assertions)]
    pub continue_row: Option<usize>,
    /// Debug builds only: the text of the quote held for the next prompt, `None` when none is.
    #[cfg(debug_assertions)]
    pub composer_quote: Option<String>,
    /// Debug builds only: where the last paint drew the composer's quote card, as
    /// `[x, y, width, height]` in window pixels; `None` while none is drawn. The card's ✕ is Ely's
    /// and cannot be measured on its own: it is the last part of this box, at its right edge.
    #[cfg(debug_assertions)]
    pub composer_quote_bounds: Option<[f32; 4]>,
    /// Debug builds only: the number the last frame drew on the jump-to-latest button (`0` reads
    /// "Latest"), `None` when it drew none: the reader was at the newest row.
    #[cfg(debug_assertions)]
    pub jump_fresh: Option<usize>,
    /// Debug builds only: whether the list follows its tail now, which gpui settles at a frame's
    /// layout, after the render that decided the button: a scroll that landed on the newest row
    /// has been laid out once this is true.
    #[cfg(debug_assertions)]
    pub tail_following: bool,
    /// Debug builds only: whether the chat's one read of the user's git name has returned, with a
    /// name or without one (`Chat::name_read`).
    #[cfg(debug_assertions)]
    pub name_read: bool,
    /// The effort level in force, by its wire value: what the chip names and the list
    /// marks. `None` when the session advertised no effort, or no level is reported.
    pub effort: Option<String>,
    /// The CLI's own session state: `""` before one arrives, then `running`,
    /// `idle` or `requires_action`.
    pub session_state: String,
    /// The background tasks of the session, as `surface.chat.read` gives them:
    /// a JSON array of `{taskId, toolUseId, kind, description, live, outcome,
    /// stopping, tail, tailNote}`.
    pub background_tasks: String,
    /// The CLI refused to read task output: no tail is shown this session.
    pub task_output_retired: bool,
    /// The title Sirio asked the native Claude session to carry: `""` until a
    /// manual rename, then a JSON object `{title, state[, error]}`.
    pub agent_title: String,
    /// The question dock as it is painted: `""` when no question is open,
    /// otherwise the JSON `{caption, body, details, options, selected, digits}`.
    pub question_dock: String,
    /// The line above the composer: `""` when nothing shows, otherwise the JSON
    /// `{source, text, tone, held}` of a retry or `{source, key, text, priority, tone, held}`
    /// of a notification.
    pub status_line: String,
    /// The widgets of MCP Apps calls, in call order, one row of string values each: see
    /// `widget_slot::Chat::widget_rows`.
    pub mcp_widgets: Vec<BTreeMap<String, String>>,
}

/// What the debug control verb does to the transcript.
#[derive(Clone, Debug, PartialEq)]
pub enum TranscriptAction {
    /// Scrolls the list by this many pixels (`ListState::scroll_by`). A scroll up that asks for
    /// more than the measured rows hold above the view goes to the top of the transcript.
    ScrollBy(f32),
    /// Folds or unfolds the closed turn whose footer is at this entry index.
    ToggleTurn(usize),
    /// Presses the Retry of the error row at this entry index. Refused when the row has none.
    Retry(usize),
    /// Presses Show all / Show less on the shell block at this entry index. Refused when the entry
    /// is not a block, or the block draws no such control.
    ToggleShell(usize),
    /// Presses Continue, which sits on no row of the caller's choosing: refused when the last
    /// turn did not stop short, or Continue is hidden for the agent's state.
    Continue,
    /// Presses Copy on the message row at this entry index: puts on the clipboard what the row's
    /// Copy takes. Refused when the row draws no action row.
    Copy(usize),
    /// Presses Quote on the message row at this entry index, as a click does. Refused when the row
    /// draws no action row.
    Quote(usize),
    /// Picks Quote selection from the transcript's menu: quotes what is selected. Refused, with the
    /// reason, when the menu would not offer it.
    QuoteSelection,
}

/// What the debug control verb does to the effort chip's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EffortListAction {
    /// Opens the list, as a press on the chip does when it is closed.
    Open,
    /// Closes it, as Esc does.
    Close,
    /// Picks the level with this wire value, by the path a press on its row takes.
    Choose(String),
}

impl Entry {
    /// A copy to draw a row from. A reply's stream builds its tree and is never drawn, and its
    /// frozen text and segments are as long as the reply: a row is drawn at the reveal's pace, so
    /// the copy leaves the stream out.
    fn clone_for_draw(&self) -> Self {
        match self {
            Self::Assistant {
                text,
                document,
                meta,
                ..
            } => Self::Assistant {
                text: text.clone(),
                document: document.clone(),
                stream: None,
                meta: meta.clone(),
            },
            other => other.clone(),
        }
    }

    fn plain_text(&self) -> String {
        match self {
            Self::User { text, .. } => text.clone(),
            Self::Thought { text, .. } => text.clone(),
            // The page's text, not the markdown source: it is what the
            // reader sees, selects and copies (`reply_body`).
            // The row's Copy button is the way to the source.
            Self::Assistant { document, .. } => document.text.text.clone(),
            Self::ToolCall {
                title,
                status,
                content,
                locations,
                raw_input,
                raw_output,
                ..
            } => tool_call_plain_text(
                title,
                status,
                &project_tool_content(content, raw_input.as_deref(), raw_output.as_deref()),
                locations,
            )
            .text(),
            Self::SubagentTask {
                title,
                status,
                parts,
                ..
            } => {
                let mut lines = vec![format!("Subagent: {title}\n{status}")];
                lines.extend(parts.iter().map(|part| match part {
                    SubagentPart::Prompt { text } => text.clone(),
                    SubagentPart::Call(call) => format!("{}\n{}", call.title, call.status),
                    SubagentPart::Text { text, .. } | SubagentPart::Thought { text, .. } => {
                        text.clone()
                    }
                }));
                lines.join("\n")
            }
            Self::Permission {
                options, resolved, ..
            } => resolved.clone().unwrap_or_else(|| {
                options
                    .iter()
                    .map(|option| option.label.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ")
            }),
            Self::Elicitation {
                server, message, ..
            } => format!(
                "{} asks: {}",
                question_dock::clean_line(server),
                question_dock::clean_text(message)
            ),
            Self::Plan { entries, .. } => entries
                .iter()
                .map(|entry| format!("{} · {}", entry.status, entry.content))
                .collect::<Vec<_>>()
                .join("\n"),
            Self::TurnFooter(text) => text.clone(),
            Self::Notice { text, .. } => text.clone(),
            Self::RewindPreview {
                files,
                insertions,
                deletions,
                error,
            } => rewind_preview_text(files, *insertions, *deletions, error),
            Self::RewindReport {
                files,
                insertions,
                deletions,
                skipped_links,
            } => rewind_report_text(files, *insertions, *deletions, *skipped_links),
            Self::CommandOutput {
                report: Some(report),
                ..
            } => usage_card::plain_text(report),
            Self::CommandOutput { command, text, .. } => {
                format!("{}\n{text}", command_label(command))
            }
            Self::Shell(block) => block.plain_text(),
            Self::Error { message, .. } => message.clone(),
        }
    }
}

/// The line over a local command's output: the command as the reader typed it.
fn command_label(command: &str) -> String {
    format!("/{command}")
}

/// The answer to one `rewind_files` call, reduced to what the surface
/// renders. Mirrors `sirio_claude::RewindOutcome` without naming that
/// crate, which this one does not depend on.
#[derive(Clone, Debug)]
struct RewindAnswer {
    can_rewind: bool,
    files: Vec<String>,
    insertions: u64,
    deletions: u64,
    skipped_links: u64,
    error: Option<String>,
}

/// A preview the reader has not confirmed yet: the turn it would restore.
#[derive(Clone, Debug)]
struct PendingRewind {
    user_message_id: String,
}

fn file_count_noun(count: usize) -> &'static str {
    if count == 1 { "file" } else { "files" }
}

fn rewind_preview_text(
    files: &[String],
    insertions: u64,
    deletions: u64,
    error: &Option<String>,
) -> String {
    if let Some(reason) = error {
        return reason.clone();
    }
    let mut text = format!(
        "Would restore {} {} (+{} -{})",
        files.len(),
        file_count_noun(files.len()),
        insertions,
        deletions
    );
    for file in files {
        text.push('\n');
        text.push_str(file);
    }
    text
}

fn rewind_report_text(
    files: &[String],
    insertions: u64,
    deletions: u64,
    skipped_links: u64,
) -> String {
    let mut text = format!(
        "Restored {} {} (+{} -{})",
        files.len(),
        file_count_noun(files.len()),
        insertions,
        deletions
    );
    for file in files {
        text.push('\n');
        text.push_str(file);
    }
    if skipped_links > 0 {
        text.push_str(&format!(
            "\nSkipped {} {}",
            skipped_links,
            file_count_noun(skipped_links as usize)
        ));
    }
    text
}

/// Whether a stored entry is part of a turn's conversation (what the user said, what the agent
/// did), as opposed to a note beside it: an error row, a notice, a shell block.
fn belongs_to_a_turn(entry: &ChatEntry) -> bool {
    matches!(
        entry,
        ChatEntry::UserMessage { .. }
            | ChatEntry::AssistantMessage { .. }
            | ChatEntry::Thought { .. }
            | ChatEntry::ToolCall { .. }
            | ChatEntry::Permission { .. }
            | ChatEntry::Plan { .. }
    )
}

/// Whether restored entries hold a turn. A group of shell blocks alone is not one: the chat it
/// came from had run commands and no turn, and reads idle, as it did before the restart.
fn holds_a_turn(entries: &[Entry]) -> bool {
    entries.iter().any(|entry| !matches!(entry, Entry::Shell(_)))
}

/// The stored `kind` of a shell block's notice (spec 5.6).
const SHELL_NOTICE_KIND: &str = "shell";

fn persisted_entry(entry: &Entry) -> Option<ChatEntry> {
    match entry {
        Entry::User { text, at } => Some(ChatEntry::UserMessage {
            text: text.clone(),
            at: at.map(|at| at.timestamp()),
        }),
        Entry::Assistant { text, meta, .. } => Some(ChatEntry::AssistantMessage {
            text: text.clone(),
            at: meta.at.map(|at| at.timestamp()),
            model: meta.model.clone(),
        }),
        Entry::Thought {
            text, duration_ms, ..
        } => Some(ChatEntry::Thought {
            text: text.clone(),
            duration_ms: *duration_ms,
        }),
        Entry::ToolCall {
            id,
            title,
            status,
            kind,
            locations,
            duration_ms,
            ..
        } => Some(ChatEntry::ToolCall {
            id: id.clone(),
            title: title.clone(),
            status: status.clone(),
            // #168: the `..` used to drop both of these, so a restored row
            // named neither its tool nor the file it touched.
            kind: Some(kind.clone()),
            locations: locations
                .iter()
                .map(|location| ChatToolLocation {
                    path: location.path.to_string_lossy().into_owned(),
                    line: location.line,
                })
                .collect(),
            duration_ms: *duration_ms,
        }),
        // An ACP card carries neither a tool kind nor file locations, so it
        // stores what it has and restores exactly as it did before #168. A
        // native card is stored as the `Think` call it was, with its time:
        // the stored row has no content, so what it said is not kept.
        Entry::SubagentTask {
            id,
            title,
            status,
            by_parent,
            duration_ms,
            ..
        } => Some(ChatEntry::ToolCall {
            id: id.clone(),
            title: title.clone(),
            status: status.clone(),
            kind: by_parent.then(|| "Think".to_string()),
            locations: Vec::new(),
            duration_ms: if *by_parent { *duration_ms } else { None },
        }),
        // A widget's ask is a live request of this session, never part of the conversation.
        Entry::Permission { request_id, .. } if *request_id >= WIDGET_ASK_BASE => None,
        Entry::Permission {
            request_id,
            title,
            options,
            resolved,
            expired,
            dismissed,
            ..
        } => {
            let options = options
                .iter()
                .map(|option| ChatPermissionOption {
                    id: option.id.clone(),
                    name: option.label.clone(),
                    kind: if option.is_rejection {
                        "reject".into()
                    } else {
                        "allow".into()
                    },
                })
                .collect::<Vec<_>>();
            let outcome = if *dismissed {
                ChatPermissionOutcome::Cancelled
            } else {
                match (resolved, expired) {
                    (Some(label), _) => ChatPermissionOutcome::Selected {
                        option_id: options
                            .iter()
                            .find(|option| option.name == *label)
                            .map(|option| option.id.clone())
                            .unwrap_or_default(),
                        label: label.clone(),
                    },
                    (None, true) => ChatPermissionOutcome::Expired,
                    (None, false) => ChatPermissionOutcome::Pending,
                }
            };
            Some(ChatEntry::Permission {
                request_id: *request_id,
                title: title.clone(),
                options,
                outcome,
            })
        }
        Entry::Plan { entries, .. } => Some(ChatEntry::Plan {
            entries: entries
                .iter()
                .map(|entry| ChatPlanEntry {
                    content: entry.content.clone(),
                    status: entry.status.clone(),
                })
                .collect(),
        }),
        Entry::TurnFooter(text) => Some(ChatEntry::TurnFooter { text: text.clone() }),
        // A warning describes the account as it is right now, not the
        // conversation. Restoring "the plan ran out" into a transcript
        // reopened tomorrow would state something that is no longer true —
        // the same reason a rewind card is not persisted either.
        Entry::Notice {
            kind: NoticeKind::Warning,
            ..
        } => None,
        Entry::Notice { text, kind } => Some(ChatEntry::Notice {
            text: text.clone(),
            kind: kind.stored().to_string(),
            shell: None,
        }),
        // A rewind card describes a filesystem state at a moment in time,
        // not the conversation: restoring it later would present a stale
        // restore as a live one.
        Entry::RewindPreview { .. } | Entry::RewindReport { .. } => None,
        // The account's state at a moment in time, like a warning: restored
        // later it would state numbers that are no longer true.
        Entry::CommandOutput { .. } => None,
        // A block is a notice older builds can read (spec 5.6): `text` is what they draw, `shell`
        // the run a newer build restores. One that still runs has no exit to store: it is saved
        // when it finishes.
        Entry::Shell(block) => {
            let run = block.stored()?;
            Some(ChatEntry::Notice {
                text: shell_block::ShellBlock::fallback_text(&run),
                kind: SHELL_NOTICE_KIND.to_string(),
                shell: Some(run),
            })
        }
        // A live request: restored tomorrow it would offer an answer to a
        // server that is no longer waiting.
        Entry::Elicitation { .. } => None,
        Entry::Error {
            message, retryable, ..
        } => Some(ChatEntry::Error {
            message: message.clone(),
            retryable: *retryable,
        }),
    }
}

/// Token counts, short enough to sit in a one-line rule. Rounded rather
/// than truncated: the number is context to a reader, not an accounting.
fn thousands(tokens: u64) -> String {
    if tokens < 1_000 {
        return tokens.to_string();
    }
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let thousands = (tokens as f64 / 1_000.0).round() as u64;
    format!("{thousands}k")
}

/// The text items of a call's content, one per line.
fn content_text(content: &[ToolCallContentInfo]) -> String {
    content
        .iter()
        .filter_map(|item| match item {
            ToolCallContentInfo::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A call's content with the CLI's text cleaned for what is drawn.
fn clean_content(content: Vec<ToolCallContentInfo>) -> Vec<ToolCallContentInfo> {
    content
        .into_iter()
        .map(|item| match item {
            ToolCallContentInfo::Text(text) => {
                ToolCallContentInfo::Text(visible_text::visible_text(&text, true))
            }
            other => other,
        })
        .collect()
}

/// A card that ended leaves no call of its own looking at work.
fn settle_running_calls(parts: &mut [SubagentPart]) {
    for part in parts {
        if let SubagentPart::Call(call) = part
            && !is_terminal_tool_status(&call.status)
        {
            call.status = "Cancelled".into();
        }
    }
}

fn is_terminal_tool_status(status: &str) -> bool {
    matches!(
        status.to_ascii_lowercase().as_str(),
        "completed" | "failed" | "cancelled" | "canceled"
    )
}

/// ACP does not identify subagents or parent tool calls. These are the
/// observable names used by the installed ACP adapters; the raw-input check
/// is only a second signal for adapters that title the call generically.
fn is_subagent_tool_call(title: &str, raw_input: Option<&str>) -> bool {
    let title = title.trim().to_ascii_lowercase();
    title == "task"
        || title.contains("subagent")
        || title.contains("dispatch")
        || title.contains("spawn")
        || raw_input.is_some_and(|input| {
            let input = input.to_ascii_lowercase();
            input.contains("\"subagent_type\"") || input.contains("\"agent_type\"")
        })
}

/// Revert the live worktree change for one ACP-reported path. ACP adapters
/// may report a path relative to their cwd or absolute beneath it; git's
/// status model uses the relative spelling, so normalize at the seam.
fn discard_edited_path(repo: &Path, reported_path: &Path) -> Result<(), String> {
    let path = reported_path.strip_prefix(repo).unwrap_or(reported_path);
    let snapshot = git_status(repo).map_err(|error| error.to_string())?;
    let entry = snapshot
        .entries
        .iter()
        .find(|entry| entry.path == path)
        .cloned()
        .ok_or_else(|| format!("No changes to revert for {}.", path.display()))?;
    if entry.is_untracked() {
        GitActions::discard_untracked(repo, &[entry]).map_err(|error| error.to_string())
    } else {
        GitActions::discard_changes(repo, &[entry]).map_err(|error| error.to_string())
    }
}

/// A stored moment (Unix seconds) as the local time the transcript shows it.
fn local_time(secs: Option<i64>) -> Option<chrono::DateTime<chrono::Local>> {
    secs.and_then(|secs| chrono::DateTime::from_timestamp(secs, 0))
        .map(|utc| utc.with_timezone(&chrono::Local))
}

/// A stored entry as the transcript holds it, its reply parsed without the worktree.
#[cfg(test)]
fn restored_entry(entry: ChatEntry) -> Entry {
    restored_entry_with(entry, parse_chat_markdown)
}

/// A stored entry as the transcript holds it; `parse` reads a reply's Markdown.
fn restored_entry_with(
    entry: ChatEntry,
    parse: impl FnOnce(&str) -> MarkdownBlocks,
) -> Entry {
    match entry {
        ChatEntry::UserMessage { text, at } => Entry::User {
            text,
            at: local_time(at),
        },
        ChatEntry::AssistantMessage { text, at, model } => Entry::Assistant {
            document: parse(&text),
            text,
            stream: None,
            meta: ReplyMeta {
                at: local_time(at),
                model,
            },
        },
        ChatEntry::Thought { text, duration_ms } => Entry::Thought {
            text,
            open: Default::default(),
            started: None,
            duration_ms,
        },
        ChatEntry::ToolCall {
            id,
            title,
            status,
            kind,
            locations,
            duration_ms,
        } => Entry::ToolCall {
            id,
            title,
            status,
            // A row stored before #168 carries neither, and restores as the
            // generic label and the empty location list it always did.
            kind: kind.unwrap_or_else(|| "tool".into()),
            content: Vec::new(),
            locations: locations
                .into_iter()
                .map(|location| ToolCallLocationInfo {
                    path: PathBuf::from(location.path),
                    line: location.line,
                })
                .collect(),
            raw_input: None,
            raw_output: None,
            expanded: false,
            duration_ms,
        },
        ChatEntry::Permission {
            request_id,
            title,
            options,
            outcome,
        } => {
            let expired = matches!(
                &outcome,
                ChatPermissionOutcome::Cancelled
                    | ChatPermissionOutcome::TimedOut
                    | ChatPermissionOutcome::Expired
            );
            let dismissed = matches!(&outcome, ChatPermissionOutcome::Cancelled);
            let resolved = match outcome {
                ChatPermissionOutcome::Selected { label, .. } => Some(label),
                ChatPermissionOutcome::Cancelled => Some("Cancelled".into()),
                ChatPermissionOutcome::TimedOut => Some("Timed out".into()),
                ChatPermissionOutcome::Expired => Some("Expired".into()),
                ChatPermissionOutcome::Pending => None,
            };
            Entry::Permission {
                request_id,
                title,
                prompt: String::new(),
                options: options
                    .into_iter()
                    .map(|option| AnswerOption {
                        is_rejection: option.kind == "reject",
                        id: option.id,
                        label: option.name,
                        description: None,
                    })
                    .collect(),
                text_input: None,
                is_question: false,
                resolved,
                expired,
                dismissed,
                withdrawn: false,
                detail: None,
            }
        }
        ChatEntry::Plan { entries } => Entry::Plan {
            entries: entries
                .into_iter()
                .map(|entry| PlanEntryRow {
                    content: entry.content,
                    status: entry.status,
                })
                .collect(),
            approval: None,
        },
        ChatEntry::TurnFooter { text } => Entry::TurnFooter(text),
        // A block restores as itself, folded, with what it kept. One with no run (a build that
        // re-saved it as a plain note) restores as that note.
        ChatEntry::Notice {
            kind,
            shell: Some(run),
            ..
        } if kind == SHELL_NOTICE_KIND => Entry::Shell(shell_block::ShellBlock::restored(run)),
        ChatEntry::Notice { text, kind, .. } => Entry::Notice {
            text,
            // A kind written by a newer build restores as the plainest of
            // the five rather than refusing the transcript around it.
            kind: match kind.as_str() {
                "compaction" => NoticeKind::Compaction,
                "warning" => NoticeKind::Warning,
                "info" => NoticeKind::Info,
                "info-warning" => NoticeKind::InfoWarning,
                _ => NoticeKind::BackgroundTask,
            },
        },
        ChatEntry::Error { message, retryable } => Entry::Error {
            message,
            retryable,
            kind: ErrorKind::Connection,
        },
    }
}

/// How a [`Entry::Notice`] draws, and whether it is worth keeping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NoticeKind {
    /// The context window was compacted: a rule across the transcript,
    /// because everything above it is no longer fully in the session.
    Compaction,
    /// A background task reached its end: a muted line.
    BackgroundTask,
    /// Something is wrong right now — the plan ran out of room. Drawn in
    /// the warning colour and, unlike the other two, never persisted.
    Warning,
    /// What the CLI said about its own session: a refusal, a fallback, an
    /// informational line. Drawn like a finished task, and kept: it happened
    /// to this conversation.
    Info,
    /// The CLI's informational line at level `warning`. Drawn in the warning
    /// colour and kept, unlike the rate limit's [`Self::Warning`].
    InfoWarning,
}

impl NoticeKind {
    /// The stored spelling. Round-trips through
    /// [`sirio_persistence::ChatEntry::Notice`].
    fn stored(self) -> &'static str {
        match self {
            Self::Compaction => "compaction",
            Self::BackgroundTask => "task",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::InfoWarning => "info-warning",
        }
    }

    /// The selector half naming this kind, for tests and for the row.
    fn selector(self) -> &'static str {
        match self {
            Self::Compaction => "notice-compaction",
            Self::BackgroundTask => "notice-task",
            Self::Warning => "notice-warning",
            Self::Info => "notice-info",
            Self::InfoWarning => "notice-info-warning",
        }
    }
}

/// Whether an error describes the live connection or belongs permanently in
/// the transcript. Connection errors are removed when a later retry recovers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ErrorKind {
    Connection,
    /// The turn failed and the agent is still up: its error result, or a refused prompt. The
    /// client stays, so Retry sends the same prompt again on it (`retry::retry_action`).
    TurnFailed,
    /// The agent rejected launch or a mid-session request with ACP's
    /// `auth_required` error (F-CHAT-02) — distinct from a generic
    /// connection failure because the fix isn't "retry", it's "sign in out
    /// of band, then retry": the agent has already exited by the time this
    /// reaches the caller, so there is no live prompt to authenticate on.
    AuthRequired,
    /// The agent's own process is gone — the ACP event channel closed with
    /// no terminal event, whether that happened mid-turn or while idle
    /// (F-CHAT-03; Swift's `ChatController.ChatState.disconnected`, set by
    /// the same "process terminated" observation). Distinct from
    /// `Connection`: the fix here is offered as "Restart agent" rather than
    /// "Retry" because there is no live prompt or request left to retry —
    /// the whole process is gone and the only way back is a fresh one,
    /// which is exactly what `Chat::retry` already does (it re-launches via
    /// `AcpClient::launch` either way; the two labels name the same call by
    /// what it does for each situation, not two different mechanisms).
    Disconnected,
    /// An MCP-configuration-flavored stderr line observed during the turn
    /// (F-CHAT-33) — informational, not a transport failure: the session is
    /// still live, so this is never retryable and never clears the client.
    McpWarning,
    /// The chat's agent cannot be launched on this machine at all — not
    /// installed, nothing published for this platform, or no ACP server
    /// known for it. Distinct from every other kind because nothing here
    /// failed: there is no request to retry and no process to restart, only
    /// a source to acquire, so the box offers Settings and withholds both
    /// Retry and the "OK to dismiss" every other error carries. Dismissing
    /// is the wrong affordance when this row IS the tab's whole content.
    Unavailable,
}

impl ErrorKind {
    /// The socket's spelling, an error row's `errorKind`. Debug builds only, like the readout.
    #[cfg(debug_assertions)]
    fn wire(self) -> &'static str {
        match self {
            Self::TurnFailed => "turnFailed",
            Self::Connection => "connection",
            Self::Disconnected => "disconnected",
            Self::AuthRequired => "authRequired",
            Self::Unavailable => "unavailable",
            Self::McpWarning => "mcpWarning",
        }
    }
}

/// What the transcript says when the agent's process is gone and no event
/// said why.
const DISCONNECTED_MESSAGE: &str = "Agent disconnected — the process has terminated.";

/// How many times Sirio asks an agent for an effort level on its own account
/// (the starting High, or the user's level after a model switch) before it
/// stops. An agent's reports never buy more: only a new process, a new
/// conversation or the user choosing a model do.
const EFFORT_AUTO_REQUESTS: u8 = 2;

/// A mid-session `TransportError` never carries the typed `ChatError` that
/// caused it — the ACP layer folds it to a plain `String` before it crosses
/// the crate boundary (`sirio_chat::ChatEvent::TransportError`'s own doc comment: "a
/// mid-session request rejected with ACP's `auth_required` error... arrives
/// here rather than as its own variant... `ChatError::AuthRequired`'s
/// `Display` renders the same auth-guidance text `AcpClient::launch` uses
/// for a startup failure, so the message string alone still carries it").
/// This is the one place both the launch-failure and mid-session paths
/// converge on that string convention to recover the distinction
/// (F-CHAT-02): a dedicated banner and CLI-login guidance instead of the
/// generic "retry the connection" card.
fn classify_connection_error(message: String) -> (String, ErrorKind) {
    if message.contains("requires authentication") {
        (
            format!(
                "{message}\n\nSign in from a terminal using this agent's own CLI \
                 (for example, its `login` subcommand), then Retry — Sirio cannot \
                 complete authentication on the agent's behalf."
            ),
            ErrorKind::AuthRequired,
        )
    } else if message.to_ascii_lowercase().contains("transport closed") {
        // F-CHAT-03: this substring is `sirio_acp`'s own wording for a
        // genuinely dead transport, in two shapes — its worker's own
        // end-of-connection cleanup ("ACP transport closed unexpectedly"),
        // and, more commonly, whatever request happened to be in flight
        // when the process actually died, wrapped by that request's own
        // label ("prompt failed: Incoming transport closed: ..." — a real
        // agent killed mid-turn lands exactly here, not in the worker's own
        // cleanup, because the read loop resolves the pending request with
        // the transport error before the connection future itself
        // resolves). Both shapes mean the OS process is gone, unlike a
        // same-shaped-message business rejection ("set mode failed: no such
        // mode") that carries a JSON-RPC error, not a transport one, and
        // leaves the agent alive — those keep the generic Retry treatment.
        (message, ErrorKind::Disconnected)
    } else {
        (message, ErrorKind::Connection)
    }
}

struct ChatPersistence {
    database_path: PathBuf,
    tab_id: String,
    /// F-CHAT-34: the worktree this tab's transcripts are scoped to, so the
    /// Chat History menu can list every past chat in the worktree, not just
    /// this one tab's own transcript.
    worktree_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TranscriptSelection {
    anchor: usize,
    head: usize,
    /// Made by Select All (`select_all_transcript`), and by nothing else: a press or a drag makes a
    /// selection of its own. Select All is of the transcript's text, the document of a live reply
    /// included; a drag over a live reply is of what its body drew (`reveal.rs`), and its offsets
    /// are the drawn text's, which can run past the document's.
    whole: bool,
    /// The entries the anchor and the head were placed in, by the press and the move that made
    /// them (`None` for Select All). An end is of the live reply while its entry is the live reply
    /// (`reveal.rs`): its offset is then a place in the text drawn for the reply, a text that
    /// changes under it, which the entries below the reply, placed by the document's lengths, do
    /// not measure. So an end is told to belong to the reply by its entry and never by its offset,
    /// and the ends are put in order by their entries first. When the reply stops being revealed
    /// (it ends, or it goes on as its document: `drop_selection_in`), a selection with an end in it
    /// goes: its drawn offsets do not map onto the document.
    anchor_entry: Option<usize>,
    head_entry: Option<usize>,
}

/// The composer's secondary-click menu, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ComposerContextItem {
    Cut,
    Copy,
    Paste,
}

impl ComposerContextItem {
    const ALL: [Self; 3] = [Self::Cut, Self::Copy, Self::Paste];

    fn label(self) -> &'static str {
        match self {
            Self::Cut => "Cut",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
        }
    }

    fn selector(self) -> &'static str {
        match self {
            Self::Cut => "cut",
            Self::Copy => "copy",
            Self::Paste => "paste",
        }
    }
}

/// The transcript's secondary-click menu, in display order: Copy reads the
/// current transcript selection (a no-op when nothing is selected), Select
/// All selects the whole transcript so a following Copy always has
/// something to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TranscriptContextItem {
    Copy,
    SelectAll,
    /// Over a selection that lies in one message: holds it as the quote of the next prompt.
    /// Offered by `quote_selection_available`, so it is not in `ALL`.
    QuoteSelection,
    /// Over a link of a reply: opens it as a click would.
    OpenLink,
    /// Over a link of a reply: puts its address on the clipboard.
    CopyLink,
}

impl TranscriptContextItem {
    const ALL: [Self; 2] = [Self::Copy, Self::SelectAll];
    /// The rows a link adds below the others.
    const LINK: [Self; 2] = [Self::OpenLink, Self::CopyLink];

    fn label(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::SelectAll => "Select All",
            Self::QuoteSelection => "Quote selection",
            Self::OpenLink => "Open link",
            Self::CopyLink => "Copy link address",
        }
    }

    fn selector(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::SelectAll => "select-all",
            Self::QuoteSelection => "quote-selection",
            Self::OpenLink => "open-link",
            Self::CopyLink => "copy-link",
        }
    }
}

/// A host-owned action requested by an edit-summary card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatEvent {
    OpenFile(PathBuf),
    /// Follow Edited Files: the location a tool call reported. The
    /// workspace opens it the way it opens `OpenFile`, except that the user
    /// did not ask for it: while a peek of the collapsed Primary half is
    /// open, the file lands under it instead of closing it.
    FollowFile(PathBuf),
    /// A file named in an assistant response was clicked: the file, and the
    /// line (and column) the agent wrote after it, 1-based as written.
    OpenFileAt {
        path: PathBuf,
        line: Option<usize>,
        column: Option<usize>,
    },
    /// F-BRW-09: a plain click on an HTTP(S) link in the transcript. The
    /// workspace owns tab creation, so it decides whether to open Sirio's
    /// internal browser tab; the human Cmd+Shift bypass to the system
    /// browser is handled locally (see [`TranscriptSelectableText`]'s mouse
    /// handler) and never reaches this event.
    OpenLink(String),
    /// F-CORE-DOM-07: a turn just finished settling into the transcript
    /// (`sirio_chat::ChatEvent::TurnEnded` already handled -- footer pushed, streaming
    /// cleared, transcript persisted). This is the completion signal
    /// `request_auto_rename` needs and that no `ChatEvent` variant used to
    /// provide, so an ACP-hosted chat tab could never be auto-renamed: the
    /// throttle type was tested in isolation but nothing ever asked it a
    /// question. The workspace resolves which pane this chat lives in and
    /// synthesizes the running->done `Transition` `request_auto_rename`
    /// expects.
    TurnEnded,
    /// The native Claude session identified itself: the agent-side id a
    /// later restart passes back as `--resume`. The workspace persists it
    /// at once, so the id survives a restart that comes before any other
    /// save.
    SessionIdentified(String),
    /// The Unavailable box's action. The workspace owns the Settings
    /// surface, so the chat states the problem and asks; it does not reach
    /// across and open a window itself.
    OpenSettings,
    /// The session panel's column opened or closed: the workspace saves the
    /// layout, which records it.
    SessionPanelToggled,
    /// The session panel's change request card was clicked: the workspace
    /// opens (or focuses) that change request's tab.
    OpenChangeRequest {
        reference: sirio_forge::ChangeRef,
        title: String,
    },
    /// The session panel's Trace card asked for the full trace: the
    /// workspace opens (or focuses) this chat's Trace tab.
    OpenTrace,
    /// What the chat's trace shows changed: a span or wait moved, a turn
    /// opened, was named or ended, or the store was emptied. The Trace tab
    /// listens to this rather than observing the chat, which notifies on
    /// every streamed chunk; the workspace ignores it.
    TraceChanged,
    /// A drag of the composer's top edge ended on a new maximum: the
    /// workspace saves it (every chat already follows the published value).
    ComposerMaxRowsChanged(usize),
    /// A background task changed: the registry took a line of the CLI's, a
    /// tail or its note was read, Stop was pressed, or the registry emptied.
    /// The Trace tab repaints on it.
    BackgroundChanged,
}

/// Per-tool-call state for the post-turn edited-files summary (F-CHAT-32).
#[derive(Clone, Debug, Default)]
pub(crate) struct EditSummaryState {
    confirming_path: Option<PathBuf>,
    reverted_paths: Vec<PathBuf>,
    revert_error: Option<String>,
    reverting_path: Option<PathBuf>,
}

impl TranscriptSelection {
    fn range(&self) -> Range<usize> {
        if self.anchor <= self.head {
            self.anchor..self.head
        } else {
            self.head..self.anchor
        }
    }

    /// Whether the two ends are one place, so that nothing is selected. Ends placed in two entries
    /// are two places whatever their offsets, the comparison that puts them in order (`ends`, in
    /// `reveal.rs`): an offset in the live reply is a place in its drawn text, which can run past
    /// the document's row into the numbers of the rows below.
    fn is_empty(&self) -> bool {
        match (self.anchor_entry, self.head_entry) {
            (Some(anchor), Some(head)) if anchor != head => false,
            _ => self.anchor == self.head,
        }
    }
}

/// What the bodies of one entry's row share to take part in the transcript's selection.
#[derive(Clone)]
pub(crate) struct TranscriptInteraction {
    chat: Entity<Chat>,
    focus: FocusHandle,
    /// The entry the row was painted for, and where its row started in the transcript's offset
    /// space on that frame. A mouse event goes to the listeners of the frame already drawn, and
    /// the transcript may have changed since (a chunk grew the reply above): the entry an end is
    /// placed in is the painted one, never one looked up by an offset of that frame in the rows
    /// as they are now, and the offset moves with its row (`place`).
    entry: usize,
    painted: usize,
}

impl TranscriptInteraction {
    /// Moves the drag's head, and the focus into the transcript once the drag
    /// has selected something — the rule `text_selection::extend` follows.
    /// Focus taken at the press does not hold: the pane's own press handler
    /// runs after it and hands focus to the composer (`select_pane`), which is
    /// where a plain click on the transcript is meant to leave it.
    /// `head` is an offset of the frame this row was painted on, placed in this row's entry.
    pub(crate) fn extend_selection(&self, head: usize, window: &mut Window, cx: &mut App) {
        let selecting = self.chat.update(cx, |chat, cx| {
            cx.notify();
            let ([head], entry) = self.place([head], chat);
            chat.transcript_selection.as_mut().is_some_and(|selection| {
                selection.head = head;
                selection.head_entry = entry;
                selection.whole = false;
                !selection.is_empty()
            })
        });
        if selecting && !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
    }
}

impl TranscriptInteraction {
    /// Where the ends the pointer put at `at`, offsets of the frame this row was painted on, are
    /// in the transcript as it is now, and the entry they are in: this row's. An offset moves by
    /// as much as the row has since that frame (a chunk that grew the reply above a notice moved
    /// the notice), so an end stays on the character under the pointer. A row whose entry is gone
    /// (a new conversation since the frame) places an end in no entry.
    fn place<const N: usize>(&self, at: [usize; N], chat: &Chat) -> ([usize; N], Option<usize>) {
        match chat.transcript_entry_ranges().get(self.entry) {
            Some(row) => (
                at.map(|at| at.saturating_sub(self.painted) + row.start),
                Some(self.entry),
            ),
            None => (at, None),
        }
    }

    /// The part of the selection a body of `len` bytes that starts at `start` in the transcript's
    /// offset space holds, as the body's own bytes: what it highlights, and what its menu copies.
    pub(crate) fn selected_in(&self, start: usize, len: usize, cx: &App) -> Option<Range<usize>> {
        self.chat.read(cx).selection_in_body(start, len)
    }

    /// Starts a selection at `anchor..head`, offsets of the frame this row was painted on, in
    /// this row's entry. The focus goes into the transcript only when the press selected
    /// something (a double or triple click): a caret is not a selection, and a plain click leaves
    /// the composer focused (`extend_selection` takes it when a drag selects).
    pub(crate) fn begin_selection(
        &self,
        (anchor, head): (usize, usize),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.chat.update(cx, |chat, cx| {
            let ([anchor, head], entry) = self.place([anchor, head], chat);
            chat.transcript_selection = Some(TranscriptSelection {
                anchor,
                head,
                anchor_entry: entry,
                head_entry: entry,
                ..TranscriptSelection::default()
            });
            chat.transcript_dragging = true;
            cx.notify();
        });
        if anchor != head {
            window.focus(&self.focus, cx);
        }
    }

    /// Whether a drag of the transcript's selection is in progress.
    pub(crate) fn is_dragging(&self, cx: &App) -> bool {
        self.chat.read(cx).transcript_dragging
    }

    /// Ends the drag, when one is live (a release elsewhere in the window must not wake the
    /// chat); whether a selection remains.
    pub(crate) fn end_drag(&self, cx: &mut App) -> bool {
        if self.is_dragging(cx) {
            self.chat.update(cx, |chat, cx| {
                chat.transcript_dragging = false;
                cx.notify();
            });
        }
        (self.chat.read(cx).transcript_selection.as_ref())
            .is_some_and(|selection| !selection.is_empty())
    }
}

/// A styled text run whose selection range is anchored in the complete
/// transcript rather than in the currently mounted virtualized row.
struct TranscriptSelectableText {
    id: ElementId,
    text: StyledText,
    source_range: Range<usize>,
    interaction: TranscriptInteraction,
    selection_fill: Hsla,
    links: Vec<(Range<usize>, String)>,
    pressed_index: Rc<Cell<Option<usize>>>,
}

impl TranscriptSelectableText {
    fn new(
        id: impl Into<ElementId>,
        text: StyledText,
        source_range: Range<usize>,
        interaction: TranscriptInteraction,
        selection_fill: Hsla,
        links: Vec<(Range<usize>, String)>,
    ) -> Self {
        Self {
            id: id.into(),
            text,
            source_range,
            interaction,
            selection_fill,
            links,
            pressed_index: Rc::new(Cell::new(None)),
        }
    }

    fn paint_selection(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let _perf = sirio_perf::span(
            "TranscriptText.paint_selection",
            window.current_view().as_u64(),
        );
        let Some(selected) = self
            .interaction
            .chat
            .read(cx)
            .selection_in_body(self.source_range.start, self.source_range.len())
        else {
            return;
        };
        paint_wrapped_span(
            self.text.layout(),
            bounds,
            selected,
            self.selection_fill,
            window,
            |_| {},
        );
    }
}

/// Shades the byte range `span` of a laid-out `StyledText` that may have
/// wrapped: one quad per visual line — from the span's start to the right
/// edge, full-width for every line in between, and from the left edge to the
/// span's end — so a selection reads as one continuous highlight however the
/// text broke. `on_quad` sees each quad's bounds as it is painted.
pub(crate) fn paint_wrapped_span(
    layout: &gpui::TextLayout,
    bounds: Bounds<Pixels>,
    span: Range<usize>,
    color: Hsla,
    window: &mut Window,
    mut on_quad: impl FnMut(Bounds<Pixels>),
) {
    if span.start >= span.end {
        return;
    }
    let line_height = layout.line_height();
    let start_position = layout
        .position_for_index(span.start)
        .unwrap_or(bounds.origin);
    let end_position = layout
        .position_for_index(span.end)
        .unwrap_or(point(bounds.right(), bounds.bottom() - line_height));
    let mut paint_line = |y: Pixels, left: Pixels, right: Pixels| {
        if right > left {
            let quad_bounds = Bounds::from_corners(
                point(left, y),
                point(right, (y + line_height).min(bounds.bottom())),
            );
            window.paint_quad(quad(
                quad_bounds,
                px(0.0),
                color,
                Edges::default(),
                transparent_black(),
                BorderStyle::default(),
            ));
            on_quad(quad_bounds);
        }
    };

    if start_position.y == end_position.y {
        paint_line(start_position.y, start_position.x, end_position.x);
    } else {
        paint_line(start_position.y, start_position.x, bounds.right());
        let mut y = start_position.y + line_height;
        while y < end_position.y {
            paint_line(y, bounds.left(), bounds.right());
            y += line_height;
        }
        paint_line(end_position.y, bounds.left(), end_position.x);
    }
}

impl Element for TranscriptSelectableText {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let _perf = sirio_perf::span(
            "TranscriptText.request_layout",
            window.current_view().as_u64(),
        );
        self.text.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let _perf = sirio_perf::span("TranscriptText.prepaint", window.current_view().as_u64());
        self.text
            .prepaint(id, inspector_id, bounds, state, window, cx);
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let _perf = sirio_perf::span("TranscriptText.paint", window.current_view().as_u64());
        let input_perf = sirio_perf::span(
            "TranscriptText.prepare_input",
            window.current_view().as_u64(),
        );
        let layout = self.text.layout().clone();
        self.paint_selection(bounds, window, cx);
        window.set_cursor_style(CursorStyle::IBeam, hitbox);

        let source_range = self.source_range.clone();
        let interaction = self.interaction.clone();
        let pressed_index = self.pressed_index.clone();
        let hitbox_for_down = hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && hitbox_for_down.is_hovered(window)
            {
                let index = match layout.index_for_position(event.position) {
                    Ok(index) | Err(index) => index.min(source_range.len()),
                };
                pressed_index.set(Some(index));
                interaction.chat.update(cx, |chat, cx| {
                    let ([position], entry) =
                        interaction.place([source_range.start + index], chat);
                    chat.transcript_selection = Some(TranscriptSelection {
                        anchor: position,
                        head: position,
                        anchor_entry: entry,
                        head_entry: entry,
                        ..TranscriptSelection::default()
                    });
                    chat.transcript_dragging = true;
                    cx.notify();
                });
                window.focus(&interaction.focus, cx);
                window.prevent_default();
            }
        });

        let source_range = self.source_range.clone();
        let interaction = self.interaction.clone();
        let hitbox_for_move = hitbox.clone();
        let layout_for_move = self.text.layout().clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && event.dragging()
                && hitbox_for_move.is_hovered(window)
                && interaction.chat.read(cx).transcript_dragging
            {
                let index = match layout_for_move.index_for_position(event.position) {
                    Ok(index) | Err(index) => index.min(source_range.len()),
                };
                interaction.extend_selection(source_range.start + index, window, cx);
            }
        });

        let source_range = self.source_range.clone();
        let interaction = self.interaction.clone();
        let links = self.links.clone();
        let pressed_index_for_up = self.pressed_index.clone();
        let hitbox_for_up = hitbox.clone();
        let layout_for_up = self.text.layout().clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && hitbox_for_up.is_hovered(window)
            {
                if let Some(index) = pressed_index_for_up.take() {
                    let up = match layout_for_up.index_for_position(event.position) {
                        Ok(index) | Err(index) => index.min(source_range.len()),
                    };
                    if index == up
                        && let Some((_, target)) =
                            links.iter().find(|(range, _)| range.contains(&index))
                    {
                        // F-BRW-09: the human Cmd+Shift chord bypasses
                        // Sirio's internal browser and opens the link in
                        // the system browser directly; a plain click routes
                        // through ChatEvent::OpenLink so the workspace can
                        // open it in an internal browser tab instead.
                        if event.modifiers.platform && event.modifiers.shift {
                            cx.open_url(target);
                        } else {
                            let target = target.clone();
                            interaction.chat.update(cx, |_, cx| {
                                cx.emit(ChatEvent::OpenLink(target));
                            });
                        }
                    }
                }
                interaction.chat.update(cx, |chat, cx| {
                    chat.transcript_dragging = false;
                    cx.notify();
                });
                window.prevent_default();
            }
        });

        drop(input_perf);
        let _styled_perf = sirio_perf::span(
            "TranscriptText.paint_styled",
            window.current_view().as_u64(),
        );
        self.text
            .paint(id, inspector_id, bounds, state, &mut (), window, cx);
    }
}

impl IntoElement for TranscriptSelectableText {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// A chat surface wired to one live [`ChatClient`] session.
pub struct Chat {
    client: Option<ChatClient>,
    /// `None` when there is nothing to launch — see [`Chat::unavailable`].
    agent_launch: Option<LaunchSpec>,
    /// Display name shown in the empty composer placeholder when known.
    transcript_generation: u64,
    agent_id: Option<String>,
    agent_name: Option<String>,
    /// The user's git `user.name`, read once when the chat opens: what the header of their own
    /// messages calls them. `None` until it is read, and for good when git has none to give;
    /// `user_display_name` is the one place that falls back.
    user_name: Option<String>,
    /// Debug builds only: whether the read of `user_name` has returned, with a name or without
    /// one. Until it has, "You" on a user row is only what the row shows while git has not
    /// answered, and a readout of the name judges nothing.
    #[cfg(debug_assertions)]
    name_read: bool,
    agent_cwd: PathBuf,
    /// The column docked beside the transcript.
    session_panel: session_panel::SessionPanel,
    /// What the control row and the chat-width probe tell each other.
    composer_row: Rc<composer_row::RowFrame>,
    /// A press on the composer's top edge, from the press until the release.
    composer_drag: Option<composer_height::ComposerDrag>,
    entries: Vec<Entry>,
    /// One slot per entry in `entries`: the checkpoint id of a user turn
    /// sent on this connection, `None` everywhere else — restored turns,
    /// assistant rows, and turns whose send never reached the worker. Kept
    /// in step with `entries` at every site that pushes or removes one.
    turn_message_ids: Vec<Option<String>>,
    /// A preview the reader has not confirmed yet. One slot: confirming
    /// always answers the latest preview.
    pending_rewind: Option<PendingRewind>,
    /// MCP Apps widgets: the lookup, the slots, and where the sweep places them.
    widgets: widget_slot::Widgets,
    /// The draft, in Ely's field: IME, selection, undo, wrapping and scroll
    /// are its job. `Chat` observes it and reads `text()`/`cursor()` into
    /// `draft`/`draft_caret` on every change — the popups and Send read the
    /// cached pair rather than borrowing the entity mid-render.
    composer_field: Entity<TextInput>,
    draft: SharedString,
    draft_caret: usize,
    /// File paths accepted from the `@` picker while their `@path` token is
    /// still in the draft. Lifted into the prompt's mention paths on send;
    /// cleared on send and on `control_compose`.
    accepted_mentions: Vec<String>,
    /// The prompts this chat has sent, newest first, at most
    /// `prompt_history::HISTORY_CAP`: what ↑ and ↓ walk through. Saved with
    /// the tab like the draft.
    prompt_history: Vec<PromptRecord>,
    /// The position in `prompt_history` ↑ last put in the composer. It counts
    /// only while the draft is still exactly that prompt (`recall_shown`);
    /// an edit makes the text an ordinary draft again.
    recall_at: Option<usize>,
    /// Images attached through the picker or a drop, drawn as a strip above
    /// the field. Not persisted, as before.
    attachments: Vec<ImageAttachment>,
    /// View state for the same-verb folds of a tool run, keyed by the fold's
    /// first entry index. Not persisted; a fold starts closed.
    open_verb_folds: HashSet<usize>,
    /// The placeholder last pushed into the field, so render pushes a new
    /// one only when the state it names changed.
    composer_placeholder_shown: String,
    /// F-CHAT-25: the question answer field (focus, draft, owner request).
    question_answer: QuestionAnswerState,
    /// The question dock above the composer (focus, selected row).
    question_dock: QuestionDockState,
    /// The answer field's own caret. It lives on Chat rather than inside
    /// QuestionAnswerState so there is one surface, one Blink, one timer.
    answer_blink: caret::Blink,
    answer_caret_visible: bool,
    /// The model picker's search row: a real Ely field (one line),
    /// focused while the picker is open; typing filters, Backspace edits,
    /// and none of it touches the composer's draft.
    model_search_field: Entity<TextInput>,
    streaming: bool,
    /// How far the one live reply has been revealed (`reveal.rs`). `Some` from the reply's first
    /// chunk, while its entry holds a stream, to the turn's end: `finish_reply` clears it.
    reveal: Option<reveal::Reveal>,
    /// Retired with the rotating streaming border: Sirio's `crate::motion`
    /// clock drives the reasoning header now, so this stays permanently `false`.
    /// Kept as a regression guard — a repaint timer reappearing here would
    /// mean a Chat-owned animation crept back in. Read only by that guard
    /// test, hence the lint allowance.
    #[allow(dead_code)]
    streaming_border_timer_pending: bool,
    /// D-CHAT-03: the drafts committed (Enter) while a turn streams, front
    /// first. Each turn end sends exactly one — the front — so the rest
    /// wait for the turn that send starts. Empty when nothing is queued.
    queue: VecDeque<String>,
    /// Whether the queue block above the composer shows its entries or
    /// only its counting header. Starts unfolded; the reader's toggle
    /// holds for the life of the surface and is not persisted.
    queue_expanded: bool,
    /// The queue waits on the user after a failed turn: its items are not sent until a turn ends
    /// well, so the next one cannot replace `last_prompt` and make Retry send the wrong text.
    /// Set by `TurnFailed`, cleared when any prompt is sent.
    queue_held: bool,
    /// The usage limit the CLI last rejected with a reset time: drawn as a card on the warning
    /// notice's row, covering the error row of the turn that failed with it. In memory only.
    limit_card: Option<limit_card::LimitCard>,
    /// The prompt of the turn in flight, or of the one that failed, for Retry. In memory only.
    /// Set by every send, cleared by the end of the turn it started and by Stop; a failure or a
    /// lost client leaves it.
    last_prompt: Option<retry::LastPrompt>,
    /// Why the last turn stopped short, when Continue can pick it up (token limit, turn limit, a
    /// Stop). Set by the turn's end (`settle_turn`); cleared by a failure, by the next prompt, by
    /// a new process and by a new or opened conversation. In memory only: a restored chat has none.
    continue_reason: Option<retry::ContinueReason>,
    /// The message the user chose to quote, held for the next prompt (`quote_message`). The
    /// transcript's Quote button sets it, replacing any held; a new or opened conversation clears
    /// it. In memory only.
    quote: Option<quote::Quote>,
    /// The shell commands this chat is running (`!cmd` drafts), by their block's id. A run that is
    /// dropped kills its whole session, which is how a closed tab, a new conversation and the
    /// app's quit end a command: the chat's release and `on_app_quit` clear this map.
    shell_runs: HashMap<u64, sirio_chat::shell::ShellRun>,
    /// Quoting asks for the composer's focus, which only a render can give: the press and the
    /// control socket's verb have no window. Read, and cleared, by the next render.
    composer_focus_wanted: bool,
    /// Debug builds only: where the last paint drew each action button, by transcript row and
    /// button (`copy`, `quote` or `continue`, and `row` for the action row's own place, painted
    /// even when the row is hidden), as `[x, y, width, height]` in window pixels.
    /// Cleared as the chat renders and refilled by each button painted, like `transcript_links`.
    #[cfg(debug_assertions)]
    action_bounds: Rc<RefCell<BTreeMap<(usize, &'static str), [f32; 4]>>>,
    /// Stop ended a turn whose own end has not arrived yet. Set by `cancel_turn`, settled by the
    /// next turn end (`TurnEnded` or `TurnFailed`) and by a new process or conversation. While it
    /// is set, a `TurnFailed` with no turn of ours streaming is ACP's error answer to the prompt
    /// Stop cancelled, and `fail_turn` drops it; without it, such a failure is a real one.
    stop_end_pending: bool,
    /// What the relaunch Retry started does when it connects.
    after_connect: Option<retry::AfterConnect>,
    connecting: bool,
    /// A message handed over while the agent was not yet connected and idle
    /// (`send_when_ready`). Sent when the connection comes up, or put back in
    /// the composer if it fails.
    pending_send: Option<String>,
    has_completed_turn: bool,
    /// The CLI's own last `session_state_changed`, `None` until one arrives.
    cli_state: Option<sirio_chat::CliState>,
    /// The CLI's `running` began a turn of its own (a Monitor event, a
    /// background shell's end): it arrived with no prompt streaming and after
    /// `idle` or nothing. The claim and the Trace card read it as `idle` while
    /// it lasts, because the stop policy has no debounce and each such turn
    /// would be a stop and a desktop notification. Ended by any other CLI
    /// state, a prompt (`streaming`) and every clear of `cli_state`. The
    /// clears are defensive: the flag only matters while `cli_state` is
    /// `Running`, and the one place that sets that also recomputes it.
    cli_unprompted: bool,
    /// The session's background tasks (A3), in start order; emptied with the
    /// connection they belonged to.
    background: background::BackgroundRegistry,
    /// The tail poll's loop. One field, so a new loop replaces the old.
    background_poll: Option<Task<()>>,
    /// Whether that loop is running: it ends itself when no task could be read.
    background_poll_active: bool,
    /// Counts the connections: a read's answer from an earlier one is dropped.
    connection_generation: u64,
    /// A test's stand-in for the connection's task calls.
    #[cfg(test)]
    task_source_override: Option<std::sync::Arc<dyn background::TaskSource>>,
    /// How many of `ChatClient::mcp_warnings()` have already been seen.
    /// `mcp_warnings()` returns the whole running list each call (it doesn't
    /// drain), so this is the cursor that keeps the list from growing
    /// unboundedly in the client's eyes. MCP failures are deliberately never
    /// surfaced as transcript entries: a broken user server must not banner
    /// the chat on any transport.
    mcp_warnings_shown: usize,
    available_models: Vec<ModelOption>,
    model_config_id: Option<String>,
    selected_model: Option<String>,
    /// The model the agent said answers the message it is on (`ChatEvent::ReplyModel`): each
    /// reply that message opens takes it for its header. It is the turn's: every turn's end
    /// clears it, so a reply whose message names no model falls back to the selection
    /// (`sent_model`, else `selected_model`).
    said_model: Option<String>,
    /// The model selected when the turn's prompt was sent (`submit_prompt`; a queued prompt, when
    /// it is sent): a reply whose message names no model falls back to it, so a model picked while
    /// the turn runs does not relabel the rest of it. Cleared with `said_model` at every turn's
    /// end. A turn the CLI started with no send of ours, or a send made before any model was
    /// selected, has none: its replies fall back to the live selection.
    sent_model: Option<String>,
    model_picker_open: bool,
    /// Scroll position of the model picker's result list, kept across
    /// re-renders the way `settings.rs`'s `detail_scroll` is.
    model_picker_scroll: ScrollHandle,
    /// The row the keys have marked in the open catalogue popup.
    picker_cursor: Option<usize>,
    /// ⋯'s rows as they were when the cursor last moved, so the mark can follow its
    /// row when the rows change under it. Empty for every other popup.
    picker_cursor_rows: Vec<controls::OverflowRow>,
    /// The model search the cursor was last placed for, so a changed query
    /// restarts it on the first match and a moved caret does not.
    picker_query: String,
    /// F-CHAT-16: the model picker's own search query — live in the field,
    /// read from it at render time. Matches `ModelPickerFilter`'s Swift
    /// semantics — trimmed, case-insensitive substring match against
    /// name/id/description, order preserved, empty query keeps every model.
    /// F-CHAT-15: the session-mode selector (ask/plan/auto, entirely
    /// agent-defined), re-read from `ChatClient::mode_catalog` on connect and
    /// after every event since the wire only pushes mode changes as an
    /// untyped `CurrentModeUpdate` the ACP layer folds into that live cell
    /// rather than a discrete event. `None` when the agent never advertised
    /// `modes` — most ACP agents today don't, so the pill stays a plain
    /// status readout exactly as before this row.
    mode_catalog: Option<ModeCatalog>,
    mode_picker_open: bool,
    /// Bypass permissions, picked and not yet confirmed (`bypass.rs`).
    bypass_ask: Option<AgentMode>,
    context_popover_open: bool,
    /// The background-task popover (A3), hung from the composer's task chip. It
    /// lists the live tasks and never outlives them: `background_changed` closes it.
    background_popover_open: bool,
    background_popover_focus: FocusHandle,
    /// The popover closed while it may have held the keyboard: the next render hands it
    /// back to the composer (`settle_background_popover`).
    background_focus_return: bool,
    /// The effort list, anchored to the effort chip. Its own popover rather
    /// than a section of the model picker: effort is a scale of the agent's
    /// own levels, not one more model.
    effort_picker_open: bool,
    mode_picker_focus: FocusHandle,
    context_popover_focus: FocusHandle,
    effort_picker_focus: FocusHandle,
    /// The agent-side session this tab continues across restarts: the one
    /// it was restored with, then the one the agent names. Read live at
    /// session-save time, so the tab-strip save carries what the last flush
    /// wrote rather than a stale copy.
    agent_session_id: Option<String>,
    /// The chat was launched to continue a stored agent session (a
    /// restored native Claude chat, with resuming on), so a relaunch
    /// continues the one it holds: see [`Self::continue_on_relaunch`].
    continues_agent_session: bool,
    transcript_focus: FocusHandle,
    context_usage: Option<ContextUsage>,
    list_state: ListState,
    /// How many rows the transcript held when the reader scrolled away from its tail: the
    /// replies from this row on are what the jump-to-latest button counts. `None` while the
    /// reader is at the newest row (`Chat::at_newest_row`). Kept by `Render for Chat` (see
    /// `jump::reconcile`).
    left_tail_at: Option<usize>,
    /// Debug builds only: the number the last frame drew on the jump-to-latest button, `None` when
    /// it drew none. Set where the button is, or is not, drawn.
    #[cfg(debug_assertions)]
    jump_drawn: Cell<Option<usize>>,
    /// The transcript scrollbar's grab state (Sirio's own bar over the list).
    transcript_bar: list_scroll::ListScrollbarState,
    transcript_selection: Option<TranscriptSelection>,
    transcript_dragging: bool,
    /// Where the last right press fell on a reply's text, and the link it fell on: the body
    /// hears the press first and leaves this for the transcript's own handler, which opens
    /// the menu. A press elsewhere leaves it stale, which its position tells.
    pressed_link: Option<(gpui::Point<Pixels>, Option<String>)>,
    /// The link the open transcript menu was opened over.
    transcript_menu_link: Option<String>,
    /// Which candidate paths exist, for the assistant entry being built: one
    /// disk lookup per distinct candidate, not one per streamed chunk. Reset
    /// whenever a new assistant entry starts.
    file_link_memo: file_links::FileLinkMemo,
    /// Every link the transcript's last paint drew, for the control socket.
    /// Cleared as the chat renders and refilled by each response painted.
    /// The bodies the last painted frame drew, in paint order: where their links are read.
    transcript_links: Rc<RefCell<Vec<markdown::BodyLayouts>>>,
    /// F-CHAT-22, turn half: turns the reader has explicitly folded, keyed
    /// by the entry index of the [`Entry::TurnFooter`] that closes each one.
    /// Nothing is ever added here except by the reader's click: a turn is
    /// drawn in full until then, however many newer turns follow it.
    ///
    /// An index is a safe identity only because entries are otherwise
    /// append-only; the two paths that do remove entries
    /// ([`Self::clear_recovered_connection_errors`] and the two resets) empty
    /// this set as well, rather than leave keys pointing at whatever slid
    /// into their place.
    folded_turns: BTreeSet<usize>,
    /// What the native Claude transport reported of each turn: the Trace
    /// card and tab draw from it, and it is empty for every other agent.
    trace: TraceStore,
    /// The user message each trace turn answers, as its place among the
    /// transcript's [`Entry::User`] entries, by the trace turn's index. Read
    /// when the turn starts, because the message the turn answers is then the
    /// latest one, and counting from the start of the transcript would be
    /// wrong for a chat restored with turns the trace never saw. Dropped with
    /// the entries it counts.
    trace_users: BTreeMap<usize, usize>,
    edit_summaries: BTreeMap<usize, EditSummaryState>,
    /// When each live tool call started, by protocol id, so its first
    /// terminal status can store the elapsed time on the entry. Consumed on
    /// that status; a call that never settles simply leaves its start here
    /// until the chat is dropped.
    tool_started: HashMap<String, std::time::Instant>,
    /// What a native subagent card's items did before the card was drawn,
    /// by card id. The CLI's line that opens a card reaches the chat before
    /// the call's own start does, so a card `Opened` named has an entry here
    /// until its call arrives, and the items that came first wait in it.
    pending_subagents: HashMap<String, Vec<sirio_chat::SubagentUpdate>>,
    /// The card a background task belongs to, by task id: such a card goes on
    /// working after its call returned, until the task ends.
    background_cards: HashMap<String, String>,
    /// Per-entry scroll state for open thought bodies, keyed by entry index.
    /// Not persisted; created the first time a thought's body is drawn,
    /// cleared with the entries.
    thought_scroll: HashMap<usize, thought::ThoughtScroll>,
    /// Per-output scroll state for capped Execute wells, keyed by the
    /// output element id (`tool-output-{entry}-{ord}` /
    /// `subagent-tool-output-{entry}-{child}-{ord}`). Senza handle
    /// persistente la wheel interna ribollirebbe anche alla lista esterna
    /// (doppio scroll); con l'handle la well può trattenere la wheel
    /// finché ha ancora corsa (edge-aware chaining).
    tool_output_scroll: HashMap<String, ScrollHandle>,
    persistence: Option<ChatPersistence>,
    _event_task: Option<Task<()>>,
    // --- Composer popups and attachments (F-CHAT-09/10/11/12/14/17/19) ---
    /// Slash commands advertised by the agent over ACP.
    available_commands: Vec<AvailableCommandInfo>,
    /// What the session says about fast mode, re-read from the client after
    /// every event the way `mode_catalog` is. `None` on a transport that
    /// has no such thing, which is how the chip is told not to draw.
    fast_mode: Option<FastMode>,
    /// How many background tasks the session says are running, re-read the
    /// same way. The list the CLI sends drains as each task ends — and it
    /// drains *before* the notice announcing the end — so this counts what
    /// is still running and says nothing about what finished.
    background_tasks: usize,
    /// The name Sirio asked the native Claude session to carry.
    agent_title: agent_title::AgentTitle,
    /// How much of the model's reasoning this session receives. Unlike
    /// every other picker's state this is never read back from the agent —
    /// nothing reports it — so it holds only what this chat has chosen.
    thinking_display: Option<ThinkingDisplay>,
    thinking_picker_open: bool,
    thinking_picker_focus: FocusHandle,
    /// The slash popup was dismissed for the current `/token`.
    slash_dismissed: bool,
    /// The `/token` the popup state (dismissal, selection) belongs to; any
    /// change resets both.
    last_slash_token: Option<String>,
    /// Ranked views over `available_commands` and `mention_candidates`, with
    /// the keyboard's active row (`crate::popup::Filter`).
    slash_filter: Filter,
    mention_filter: Filter,
    /// File-mention candidates for the current `@token`.
    mention_candidates: Vec<String>,
    /// The `@token` the in-flight candidate walk was started for.
    mention_query: Option<String>,
    /// In-flight candidate walk.
    mention_task: Option<Task<()>>,
    /// Transient attachment rejection message, e.g. an unsupported file.
    attach_error: Option<String>,
    /// The line above the composer: the CLI's retry of a request and its notifications.
    status_line: status_line::StatusLine,
    /// In-flight native file picker.
    attach_task: Option<Task<()>>,
    /// The composer's secondary-click Cut / Copy / Paste menu, at the
    /// window point it was opened from.
    composer_context_menu: Popup<gpui::Point<Pixels>>,
    /// The transcript's secondary-click Copy / Select All menu, at the
    /// window point it was opened from. The transcript previously had no
    /// secondary-click handling at all, so agent output could only be
    /// copied through a message's Copy button or the Ctrl/Cmd-C chord.
    transcript_context_menu: Popup<gpui::Point<Pixels>>,
    /// Overflow menu (Follow Edited Files / New Conversation / Chat History).
    overflow_open: bool,
    overflow_focus: FocusHandle,
    /// F-CHAT-34/35: the Chat History popover — every persisted session in
    /// this tab's worktree, loaded on open. `None` renders "No past chats"
    /// (F-CHAT-35). `history_open` gates rendering; `history_delete_confirm`
    /// holds the tab_id awaiting a second click before it is really deleted.
    history_open: bool,
    history_sessions: Vec<ChatSessionSummary>,
    history_delete_confirm: Option<String>,
    history_focus: FocusHandle,
    /// Follow Edited Files toggle state.
    following_edited_files: bool,
    /// F-CHAT-14: throttles `maybe_follow_location` the same 500ms window
    /// as the Swift original's `followThrottle`, so a burst of location
    /// patches on one tool call doesn't open the same file repeatedly.
    last_follow_at: Option<std::time::Instant>,
    /// Effort-level selector advertised by the session.
    effort: Option<EffortOption>,
    /// The level the user last picked from the effort list. It holds for
    /// this chat only: a new conversation clears it, a reconnect of the same
    /// chat keeps it, and a model that offers the level keeps the chat on it.
    effort_user_choice: Option<String>,
    /// The ladder (the choices' values) and the level the agent reported when
    /// Sirio last asked for one on its own account. An agent that answers
    /// with the same report is not asked again, because each answer is itself
    /// an effort report. It is cleared when a report brings a different
    /// ladder, when a report needs no request, and when a new agent process
    /// starts.
    effort_auto_attempt: Option<(Vec<String>, Option<String>)>,
    /// What is left of `EFFORT_AUTO_REQUESTS`. The guard above stops an agent
    /// that answers a request with the report that prompted it; this stops
    /// one that answers with a different report each time. The user's own
    /// picks neither spend it nor need it.
    effort_auto_budget: u8,
    /// Test seam: paths handed to the attach control instead of the native
    /// file picker (never set outside `#[cfg(test)]`).
    #[cfg(test)]
    attach_test_paths: Vec<PathBuf>,
    /// Test seam: canned `rewind_files` answers, preview then confirm, so
    /// rewind tests need no subprocess (never set outside `#[cfg(test)]`).
    #[cfg(test)]
    test_rewind_preview_answer: Option<Result<RewindAnswer, String>>,
    /// Test seam: the confirm half of the above.
    #[cfg(test)]
    test_rewind_confirm_answer: Option<Result<RewindAnswer, String>>,
}

impl EventEmitter<ChatEvent> for Chat {}

impl Chat {
    /// Launches a real ACP agent from the command the caller resolved.
    ///
    /// There is deliberately no default: a hardcoded `npx …@latest` here
    /// meant every chat tab could start a network fetch before it could say
    /// anything, and silently connected a tab to Claude's server whatever
    /// agent the user picked. `SIRIO_ACP_PROGRAM` stays as a test escape
    /// hatch, because integration tests need one.
    pub fn launch_from_env(cx: &mut Context<Self>) -> Option<Self> {
        let command = std::env::var_os("SIRIO_ACP_PROGRAM")
            .map(PathBuf::from)
            .map(|program| LaunchSpec::Acp(AgentCommand::new(program)))?;
        Some(Self::launch_with_command(command, default_agent_cwd(), cx))
    }

    /// Launches a real agent from an explicit launch spec and returns a
    /// `Chat` wired to its event stream.
    ///
    /// This is the picker's door: the caller resolves the chosen adapter's
    /// launch source (Task 8) and converts it with `agent_launch_for`, so
    /// the tab connects to the source the user actually has rather than a
    /// hard-coded default.
    pub fn launch_with_command(launch: LaunchSpec, cwd: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut chat = Self::new(Some(launch), cwd, cx);
        chat.start_connection(cx);

        chat
    }

    /// Sets the agent display name used by the empty composer placeholder.
    pub fn set_agent_name(&mut self, name: impl Into<String>) {
        self.agent_name = Some(name.into());
    }

    /// Sets identity independently of the selected model.
    pub fn set_agent_identity(&mut self, agent_id: Option<String>, display_name: Option<String>) {
        self.agent_id = agent_id;
        self.agent_name = display_name;
    }

    /// The agent's display name, `None` when the chat's agent is unknowable (a
    /// restored chat whose banner says so). A notification names the agent
    /// with this and falls back to the tab's title.
    pub fn agent_display_name(&self) -> Option<&str> {
        self.agent_name.as_deref()
    }

    /// What the composer's agent badge shows (#206).
    ///
    /// It names the *agent*, so it reads `agent_name` -- not
    /// `selected_model_name`, whose fallback is the literal "Claude Code".
    /// Reading the model there named the wrong agent for every agent that
    /// is not Claude Code until models arrived, and named an agent at all
    /// for a restored chat whose banner says the agent is unknowable.
    /// `agent_name` is `None` in exactly that case.
    fn agent_badge_name(&self) -> String {
        self.agent_name
            .clone()
            .unwrap_or_else(|| "Unknown agent".into())
    }

    /// What the header of the user's own messages calls them: their git `user.name`, else "You".
    fn user_display_name(&self) -> &str {
        self.user_name.as_deref().unwrap_or("You")
    }

    fn default_placeholder(&self) -> String {
        // The gallery's sentence with Sirio's tokens. The agent's name is
        // not spelled out here — the pill and the model chip in the toolbar
        // above the card already name it.
        if self.available_commands.is_empty() {
            "Ask anything, or @ to attach a file".into()
        } else {
            "Ask anything, / for commands, or @ to attach a file".into()
        }
    }

    /// Launches a chat whose completed turns are restored and saved in
    /// the durable transcript owned by its shell tab.
    pub fn launch_with_command_and_persistence(
        launch: LaunchSpec,
        cwd: PathBuf,
        database_path: PathBuf,
        tab_id: String,
        worktree_id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut chat = Self::new(Some(launch), cwd, cx);
        chat.persistence = Some(ChatPersistence {
            database_path,
            tab_id,
            worktree_id,
        });
        chat.restore_persisted_transcript();
        chat.start_connection(cx);
        chat
    }

    /// [`Self::launch_from_env`] with persistence: the same env-provided
    /// command, wired to save/restore its transcript and to browse the
    /// worktree's Chat History (F-CHAT-34). `None` when no command is set.
    pub fn launch_with_persistence(
        database_path: PathBuf,
        tab_id: String,
        worktree_id: String,
        cx: &mut Context<Self>,
    ) -> Option<Self> {
        let cwd = default_agent_cwd();
        let command = std::env::var_os("SIRIO_ACP_PROGRAM")
            .map(PathBuf::from)
            .map(|program| LaunchSpec::Acp(AgentCommand::new(program)))?;
        Some(Self::launch_with_command_and_persistence(
            command,
            cwd,
            database_path,
            tab_id,
            worktree_id,
            cx,
        ))
    }

    /// `launch` is `None` for a chat that has nothing to launch — see
    /// [`Chat::unavailable`]. Storing a placeholder command instead would
    /// reintroduce, in miniature, the exact lie this crate spent a branch
    /// removing: a command that names something nobody verified exists.
    fn new(launch: Option<LaunchSpec>, cwd: PathBuf, cx: &mut Context<Self>) -> Self {
        Self::bind_keys(cx);
        let list_state = ListState::new(0, ListAlignment::Top, px(2048.0));
        list_state.set_follow_mode(FollowMode::Tail);
        // F-CHAT-20: scrolling away from the tail mid-stream (a real
        // GPUI `ScrollEvent`, not this app's code) already flips
        // `FollowMode` off inside `ListState::scroll` — that half needed no
        // fix. But nothing ever turned it back on, so once a user scrolled
        // away the transcript stayed pinned to that spot forever, even after
        // manually scrolling back down to the last entry — there was no way
        // to "re-pin". Re-enable Tail-follow whenever a scroll leaves the
        // list sitting exactly at its end.
        //
        // Must `cx.defer`: the scroll handler runs while `ListState`'s own
        // `RefCell` is still mutably borrowed inside `scroll()`, so calling
        // `set_follow_mode` (which borrows it again) from here directly
        // would double-borrow and panic.
        let scroll_list_state = list_state.clone();
        list_state.set_scroll_handler(move |_event, _window, cx| {
            let list_state = scroll_list_state.clone();
            cx.defer(move |_cx| {
                if list_state.is_scrolled_to_end() == Some(true) {
                    list_state.set_follow_mode(FollowMode::Tail);
                }
            });
        });

        let model_search_field = cx.new(|cx| {
            TextInput::detached(cx)
                .placeholder("Search models\u{2026}")
                .host_context("ChatModelSearch")
        });
        cx.subscribe(
            &model_search_field,
            |chat: &mut Self, field, event: &InputEvent, cx| {
                if *event != InputEvent::Changed {
                    return;
                }
                let query = field.read(cx).text().to_owned();
                if query != chat.picker_query {
                    chat.picker_query = query;
                    chat.picker_cursor = Some(0);
                }
                cx.notify();
            },
        )
        .detach();

        let composer_row = Rc::<composer_row::RowFrame>::default();
        composer_row
            .stored_max_rows
            .set(ComposerPrefs::current(cx).max_rows);
        // The field's first maximum is `drawn_max_rows` before any paint, so a
        // stored value under the minimum cannot trip the field's assert.
        let first_max = composer_row
            .stored_max_rows
            .get()
            .min(composer_height::DEFAULT_MAX_ROWS)
            .max(composer_height::MIN_ROWS);
        let composer_field = cx.new(|cx| {
            TextInput::detached(cx)
                .multi_line(composer_height::MIN_ROWS, first_max)
                .host_context("ChatComposer")
        });
        // Both text and caret changes notify, and the mention behind the
        // caret changes when either does: this is an observer, not a
        // subscription to `Changed`. The blink's notifies reach it too, and
        // cost one comparison (`reread_composer`).
        cx.observe(&composer_field, |chat: &mut Self, _, cx| {
            chat.reread_composer(cx)
        })
        .detach();
        cx.observe_global::<ComposerPrefs>(|chat: &mut Self, cx| chat.sync_composer_rows(cx))
            .detach();
        // Every way of closing a chat comes to its release: no widget outlives it with an ask
        // open.
        cx.on_release(|chat: &mut Self, cx| {
            chat.release_widgets(cx);
            // A command does not outlive the chat it was run in.
            chat.kill_shell_runs();
        })
        .detach();
        // A quit does not release every entity, so the release above would not end the commands
        // of a chat that is still open.
        cx.on_app_quit(|chat: &mut Self, _| {
            chat.kill_shell_runs();
            std::future::ready(())
        })
        .detach();

        // A restored native chat holds the session it resumes from the
        // start: the tab strip's save reads it, and a CLI that names its
        // session only on the first turn would otherwise have it saved as
        // none, so an unused tab lost it at the next restart.
        let resumed_session = match &launch {
            Some(LaunchSpec::Claude(claude)) => claude.resume.clone(),
            _ => None,
        };
        let continues_agent_session = resumed_session.is_some();
        // The user's name, read once and off the draw path (git is a process): it lands in
        // `user_name` and nowhere else, neither logged nor labelled. Not by a unit test's chat: the
        // machine's own git configuration would decide what the suite draws, and with the read in
        // place eight tests that start a real agent connection failed with "your test is not
        // deterministic" (a wake from the agent's thread); without it they pass.
        #[cfg(not(test))]
        {
            let name_dir = cwd.clone();
            cx.spawn(async move |this, cx| {
                let name = cx
                    .background_executor()
                    .spawn(async move { sirio_git::user_name(&name_dir) })
                    .await;
                let _ = this.update(cx, |chat, cx| {
                    #[cfg(debug_assertions)]
                    {
                        chat.name_read = true;
                    }
                    // Nothing to redraw for a name git does not have.
                    if let Some(name) = name {
                        chat.user_name = Some(name);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        Self {
            client: None,
            agent_launch: launch,
            transcript_generation: 0,
            agent_id: None,
            agent_name: None,
            user_name: None,
            #[cfg(debug_assertions)]
            name_read: false,
            agent_cwd: cwd,
            session_panel: session_panel::SessionPanel::new(),
            widgets: widget_slot::Widgets::default(),
            composer_row,
            composer_drag: None,
            entries: Vec::new(),
            turn_message_ids: Vec::new(),
            pending_rewind: None,
            composer_field,
            draft: SharedString::default(),
            draft_caret: 0,
            accepted_mentions: Vec::new(),
            prompt_history: Vec::new(),
            recall_at: None,
            attachments: Vec::new(),
            open_verb_folds: HashSet::new(),
            composer_placeholder_shown: String::new(),
            answer_blink: caret::Blink::new(),
            answer_caret_visible: false,
            model_search_field,
            question_answer: QuestionAnswerState {
                focus: cx.focus_handle().tab_stop(true),
                draft: String::new(),
                for_request: None,
            },
            question_dock: QuestionDockState {
                focus: cx.focus_handle().tab_stop(true),
                selected: 0,
                for_request: None,
                shown_at: None,
                row_bounds: Rc::default(),
                body_scroll: ScrollHandle::new(),
                press: None,
            },
            mode_picker_focus: cx.focus_handle().tab_stop(true),
            context_popover_focus: cx.focus_handle().tab_stop(true),
            background_popover_focus: cx.focus_handle().tab_stop(true),
            background_focus_return: false,
            effort_picker_focus: cx.focus_handle().tab_stop(true),
            overflow_focus: cx.focus_handle().tab_stop(true),
            transcript_focus: cx.focus_handle().tab_stop(false),
            streaming: false,
            reveal: None,
            streaming_border_timer_pending: false,
            queue: VecDeque::new(),
            queue_expanded: true,
            queue_held: false,
            limit_card: None,
            last_prompt: None,
            continue_reason: None,
            quote: None,
            shell_runs: HashMap::new(),
            composer_focus_wanted: false,
            #[cfg(debug_assertions)]
            action_bounds: Rc::default(),
            stop_end_pending: false,
            after_connect: None,
            connecting: false,
            pending_send: None,
            has_completed_turn: false,
            cli_state: None,
            cli_unprompted: false,
            background: background::BackgroundRegistry::default(),
            background_poll: None,
            background_poll_active: false,
            connection_generation: 0,
            #[cfg(test)]
            task_source_override: None,
            mcp_warnings_shown: 0,
            available_models: Vec::new(),
            model_config_id: None,
            selected_model: None,
            said_model: None,
            sent_model: None,
            model_picker_open: false,
            model_picker_scroll: ScrollHandle::new(),
            picker_cursor: None,
            picker_cursor_rows: Vec::new(),
            picker_query: String::new(),
            mode_catalog: None,
            mode_picker_open: false,
            bypass_ask: None,
            context_popover_open: false,
            background_popover_open: false,
            effort_picker_open: false,
            agent_session_id: resumed_session,
            continues_agent_session,
            context_usage: None,
            list_state,
            left_tail_at: None,
            #[cfg(debug_assertions)]
            jump_drawn: Cell::new(None),
            transcript_bar: list_scroll::ListScrollbarState::new(crate::motion::Painter::of(cx)),
            transcript_selection: None,
            transcript_dragging: false,
            pressed_link: None,
            transcript_menu_link: None,
            file_link_memo: file_links::FileLinkMemo::default(),
            transcript_links: Rc::default(),
            folded_turns: BTreeSet::new(),
            trace: TraceStore::default(),
            trace_users: BTreeMap::new(),
            edit_summaries: BTreeMap::new(),
            tool_started: HashMap::new(),
            pending_subagents: HashMap::new(),
            background_cards: HashMap::new(),
            thought_scroll: HashMap::new(),
            tool_output_scroll: HashMap::new(),
            persistence: None,
            _event_task: None,
            available_commands: Vec::new(),
            fast_mode: None,
            background_tasks: 0,
            agent_title: agent_title::AgentTitle::new(),
            thinking_display: None,
            thinking_picker_open: false,
            thinking_picker_focus: cx.focus_handle().tab_stop(true),
            slash_dismissed: false,
            last_slash_token: None,
            slash_filter: Filter::new(Vec::new()),
            mention_candidates: Vec::new(),
            mention_query: None,
            mention_filter: Filter::new(Vec::new()),
            mention_task: None,
            attach_error: None,
            status_line: status_line::StatusLine::default(),
            attach_task: None,
            composer_context_menu: Popup::default(),
            transcript_context_menu: Popup::default(),
            overflow_open: false,
            history_open: false,
            history_sessions: Vec::new(),
            history_delete_confirm: None,
            history_focus: cx.focus_handle().tab_stop(true),
            following_edited_files: false,
            last_follow_at: None,
            effort: None,
            effort_user_choice: None,
            effort_auto_attempt: None,
            effort_auto_budget: EFFORT_AUTO_REQUESTS,
            #[cfg(test)]
            attach_test_paths: Vec::new(),
            #[cfg(test)]
            test_rewind_preview_answer: None,
            #[cfg(test)]
            test_rewind_confirm_answer: None,
        }
    }

    /// When each live tool call started, by protocol id, so its first
    /// terminal status can store the elapsed time on the entry. Consumed on
    /// that status; a call that never settles simply leaves its start here
    /// until the chat is dropped.
    fn note_tool_started(&mut self, id: &str) {
        self.tool_started
            .insert(id.to_string(), std::time::Instant::now());
    }

    /// The elapsed time for `id` if `status` is terminal and the call's start
    /// is known; `None` otherwise. Consumes the start.
    fn tool_duration_on(&mut self, id: &str, status: &str) -> Option<u64> {
        if !is_terminal_tool_status(status) {
            return None;
        }
        self.tool_started
            .remove(id)
            .map(|started| started.elapsed().as_millis() as u64)
    }

    /// The row a streamed chunk may still grow: the last one that is not a
    /// notice. A notice is news about the session, not a turn of the
    /// conversation, so one that lands while a reply streams sits below it
    /// and the reply's next chunk still joins it. Split there, each half
    /// would be parsed on its own, and a backtick or a link in the second
    /// would pair with the wrong one. The CLI's own `Info` and `InfoWarning`
    /// rows are the exception: a refusal ends the text above it, so the
    /// answer that follows opens a row below it instead of growing the
    /// refused one.
    fn streamed_entry(&self) -> Option<usize> {
        self.entries.iter().rposition(|entry| !is_aside(entry))
    }

    /// Ends the streaming build of every reply that still has one: its tree is built whole from
    /// its text, the streaming state is dropped, and so is the reveal (the reply is drawn whole,
    /// with no caret, from the next frame). Called wherever a turn ends or the client
    /// goes while a reply streams, and when the next reply of the turn begins. Safe to call when
    /// nothing streams: it does nothing then.
    ///
    /// The streamed tree is meant to be the same, so this is the net under it: whatever it
    /// would have got wrong does not outlive the turn, and what is stored or restored is built
    /// whole. A row is remeasured and the selection kept in bounds, as after a chunk. A reply the
    /// reader panicked on is the exception: its stream ends, but it stays plain text until a turn
    /// end reaches it (`TurnEnded` or `TurnFailed`, through `settle_turn` to
    /// `reread_plain_replies`, which reads it once).
    fn finish_reply(&mut self) {
        // A drag with an end in the reply being revealed goes with the reveal: that end is a
        // place in the text drawn for the reply (`reveal.rs`). A reply that had stopped being
        // revealed lost such drags when it did (`stop_revealing`), so an end placed in it since
        // is a place in its document, which this rebuilds the same: that drag stays.
        if let Some(revealed) = self.live_entry() {
            self.drop_selection_in(revealed);
        }
        // The reveal ends with the stream: what is shown next is `document`, whole.
        self.reveal = None;
        let mut finished = Vec::new();
        for (index, entry) in self.entries.iter_mut().enumerate() {
            if let Entry::Assistant {
                text,
                document,
                stream,
                ..
            } = entry
                && stream.take().is_some()
            {
                // The reader panicked on this reply while it streamed: it stays plain text until
                // a turn end reaches it (`reread_plain_replies` asks once). After a lost client,
                // a relaunch in mid-turn, or a Stop whose end never comes, it stays plain. It is
                // not parsed here, so the turn end's read is the only one after the panic.
                if document.reader_panicked {
                    continue;
                }
                *document = parse_linked_markdown(text, &self.agent_cwd, &mut self.file_link_memo);
                finished.push(index);
            }
        }
        if finished.is_empty() {
            return;
        }
        for index in finished {
            self.remeasure_entry(index);
        }
        self.clamp_transcript_selection();
    }

    /// The reply of this turn that Ely's reader panicked on while it streamed gets one read of
    /// its whole text now, since the panic may have come of a text cut short. If the reader
    /// panics again it stays plain text. Earlier turns' replies are not asked again.
    fn reread_plain_replies(&mut self) {
        for index in (0..self.entries.len()).rev() {
            match &mut self.entries[index] {
                Entry::User { .. } | Entry::TurnFooter(_) => break,
                Entry::Assistant {
                    text,
                    document,
                    stream,
                    ..
                } if document.reader_panicked => {
                    self.file_link_memo.clear();
                    *document = parse_linked_markdown(text, &self.agent_cwd, &mut self.file_link_memo);
                    // Read whole, so no streaming state remains for it, and `finish_reply` has
                    // nothing left to read again.
                    *stream = None;
                    self.remeasure_entry(index);
                    self.clamp_transcript_selection();
                }
                _ => {}
            }
        }
    }

    /// Turns one notice into the row, or the status line, it belongs in, at
    /// the point in the transcript where it arrived.
    fn apply_notice(&mut self, notice: SessionNotice, cx: &mut Context<Self>) {
        // A rejected limit that says when it resets: the notice below is drawn as a card.
        let mut rejected_limit = None;
        let entry = match notice {
            SessionNotice::Compacted {
                trigger,
                pre_tokens,
                post_tokens,
            } => {
                let headline = if trigger.as_deref() == Some("manual") {
                    "Context compacted"
                } else {
                    // An automatic compaction is something that happened
                    // *to* the conversation, so it is worth naming as such.
                    "Context compacted automatically"
                };
                let text = match (pre_tokens, post_tokens) {
                    (Some(before), Some(after)) => {
                        format!("{headline} · {} → {}", thousands(before), thousands(after))
                    }
                    _ => headline.to_string(),
                };
                Entry::Notice {
                    text,
                    kind: NoticeKind::Compaction,
                }
            }
            // Already a sentence written for a reader. Rewording it could
            // only make it say something the task did not do.
            SessionNotice::BackgroundTaskEnded { summary } => Entry::Notice {
                text: summary,
                kind: NoticeKind::BackgroundTask,
            },
            SessionNotice::RateLimited {
                status,
                window,
                resets_at,
                used_percent,
                limit_scope,
            } => {
                let now = chrono::Local::now();
                let resets_at = resets_at
                    .and_then(|secs| chrono::DateTime::from_timestamp(secs, 0))
                    .map(|at| at.with_timezone(&chrono::Local));
                let text = limit_notice::rate_limit_sentence(
                    &status,
                    window.as_deref(),
                    used_percent,
                    resets_at,
                    limit_scope.as_deref(),
                    &now,
                );
                if status == "rejected"
                    && let Some(at) = resets_at
                {
                    rejected_limit = Some((at, text.clone()));
                }
                Entry::Notice {
                    text,
                    kind: NoticeKind::Warning,
                }
            }
            SessionNotice::Retrying {
                attempt,
                max_retries,
                retry_delay_ms,
                error,
                error_status,
                no_response,
            } => {
                let text = status_line::retry_text(
                    attempt,
                    max_retries,
                    retry_delay_ms,
                    error.as_deref(),
                    error_status,
                    no_response,
                );
                let number = self.status_line.set_retry(text);
                // A retry line the CLI never follows with content or an end
                // must still go. The number keeps a later retry's line safe.
                let expiry = retry_delay_ms
                    .saturating_add(status_line::RETRY_SAFETY_MS)
                    .min(status_line::MAX_TIMER_MS);
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(expiry))
                        .await;
                    let _ = this.update(cx, |chat, cx| {
                        if chat.status_line.expire_retry(number) {
                            cx.notify();
                        }
                    });
                })
                .detach();
                return;
            }
            SessionNotice::Notification {
                key,
                text,
                priority,
                color,
                timeout_ms,
            } => {
                let text = visible_text::visible_text(&text, false);
                let timer_key = key.clone();
                let number = self.status_line.hold(key, text, priority, color.as_deref());
                let kept = timeout_ms
                    .unwrap_or(status_line::DEFAULT_NOTIFICATION_MS)
                    .min(status_line::MAX_TIMER_MS);
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(kept))
                        .await;
                    let _ = this.update(cx, |chat, cx| {
                        if chat.status_line.expire_notification(&timer_key, number) {
                            cx.notify();
                        }
                    });
                })
                .detach();
                return;
            }
            // What the CLI answered to a command it ran itself. The text is
            // the CLI's, so it is cleaned here, once, for what is drawn,
            // copied and read back.
            SessionNotice::LocalCommandOutput {
                command,
                text,
                report,
            } => {
                // As the `CliNotice` arm does; `push_entry` would settle it too.
                self.settle_open_thought();
                Entry::CommandOutput {
                    command: visible_text::visible_text(&command, false),
                    text: visible_text::visible_text(&text, true),
                    // An unreadable report falls back to the text.
                    report: report.as_ref().and_then(sirio_chat::UsageReport::parse),
                }
            }
            // The CLI's own words: a refusal, a fallback, an informational line.
            // Nothing is added for an empty one.
            SessionNotice::CliNotice { text, warning } => {
                if text.is_empty() {
                    return;
                }
                // `push_entry` leaves a thought open across a notice, and
                // `streamed_entry` stops at this row, so nothing after it
                // would reach that thought to settle it.
                self.settle_open_thought();
                Entry::Notice {
                    text: visible_text::visible_text(&text, true),
                    kind: if warning {
                        NoticeKind::InfoWarning
                    } else {
                        NoticeKind::Info
                    },
                }
            }
            // A subagent's work goes into its card, or waits for it; it is
            // never a row of its own, and it leaves an open thought alone.
            SessionNotice::Subagent(update) => {
                self.apply_subagent_notice(update);
                cx.notify();
                return;
            }
            // A widget's call: the tool row it belongs to is already in the transcript, and
            // gets a slot under it when the call's tool names a UI.
            SessionNotice::McpTool(update) => {
                self.apply_mcp_tool(update, cx);
                return;
            }
        };
        self.push_entry(entry);
        if let Some((resets_at, sentence)) = rejected_limit {
            self.start_limit_card(self.entries.len() - 1, resets_at, sentence, cx);
        }
    }

    /// A rejected usage limit: the notice just pushed at `entry` becomes a card counting down to
    /// `resets_at`, and replaces the card of an earlier limit, whose rows go back to being what
    /// they are (a warning line, an error row). One timer wakes the chat when the count ends.
    fn start_limit_card(
        &mut self,
        entry: usize,
        resets_at: chrono::DateTime<chrono::Local>,
        sentence: String,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = limit_card::LimitCard::new(
            entry,
            resets_at,
            chrono::Local::now(),
            cx.background_executor().now(),
            sentence,
        ) else {
            return;
        };
        self.drop_limit_card();
        self.limit_card = Some(card);
        // The countdown wakes the row each second while it is drawn; this wakes the chat at the
        // reset whether it is drawn or not, so the phase flips without input. The wall clock says
        // when: each wake reads it again, and none sleeps longer than `WAKE_EVERY`, so a machine
        // that slept through the reset is at most that late (a week-long timer would be a week
        // late, and a platform timer takes less than a week). The card owns the task, so a card
        // that is replaced or dropped, or a chat that is closed, stops the loop.
        let wake = cx.spawn(async move |this, cx| {
            loop {
                let left = resets_at
                    .signed_duration_since(chrono::Local::now())
                    .to_std()
                    .unwrap_or_default();
                if left.is_zero() {
                    break;
                }
                cx.background_executor()
                    .timer(left.min(limit_card::WAKE_EVERY))
                    .await;
            }
            let _ = this.update(cx, |chat, cx| {
                if chat
                    .limit_card
                    .as_ref()
                    .is_some_and(|card| card.resets_at == resets_at)
                {
                    chat.remeasure_limit_card();
                    cx.notify();
                }
            });
        });
        if let Some(card) = self.limit_card.as_mut() {
            card.wake = Some(wake);
        }
    }

    /// Lets go of the limit card: its rows are drawn as what they are again.
    fn drop_limit_card(&mut self) {
        if let Some(card) = &self.limit_card {
            // The row it covered is drawn and copied again: every offset below it moves, and a
            // selection is of the offsets of the text it was made on (as when a row is removed).
            if card.failed_entry.is_some() {
                self.transcript_selection = None;
            }
            self.remeasure_limit_card();
        }
        self.limit_card = None;
    }

    /// The card's row and the row it covers have a new height to measure.
    fn remeasure_limit_card(&self) {
        let Some(card) = &self.limit_card else {
            return;
        };
        for index in std::iter::once(card.entry).chain(card.failed_entry) {
            if index < self.entries.len() {
                self.remeasure_entry(index);
            }
        }
    }

    /// The error row just pushed at `row` ends the turn the limit card arrived in: the card
    /// covers it. A later turn's failure is not the card's, whatever its text.
    fn cover_with_limit_card(&mut self, row: usize) {
        let Some(card) = self.limit_card.as_mut() else {
            return;
        };
        let own_turn = self.entries.get(card.entry..).is_some_and(|rest| {
            !rest
                .iter()
                .any(|entry| matches!(entry, Entry::User { .. }))
        });
        if own_turn && card.failed_entry.is_none() {
            card.failed_entry = Some(row);
            self.remeasure_limit_card();
        }
    }

    /// What a Retry pressed on row `entry` does when the limit card owns that row (its own, or
    /// the error row it covers): the failed row to retry once the limit is over, or why it is not
    /// that time. `None` when the card does not own the row.
    fn limit_card_retry(
        &self,
        entry: usize,
        now: chrono::DateTime<chrono::Local>,
    ) -> Option<Result<usize, &'static str>> {
        let card = self.limit_card.as_ref()?;
        if entry != card.entry && card.failed_entry != Some(entry) {
            return None;
        }
        Some(match (limit_card::phase(card, now), card.failed_entry) {
            (limit_card::LimitPhase::Retry, Some(row)) => Ok(row),
            (limit_card::LimitPhase::Counting, _) => Err("the usage limit has not lifted yet"),
            _ => Err("entry has no Retry"),
        })
    }

    /// The card's Try again: the Retry of the turn that failed with the limit.
    fn retry_limit_card(&mut self, cx: &mut Context<Self>) {
        let Some(card) = &self.limit_card else {
            return;
        };
        if let Some(Ok(row)) = self.limit_card_retry(card.entry, chrono::Local::now()) {
            self.retry(row, cx);
        }
    }

    /// The card's phase for a frame drawn now, and where its countdown counts to: the wall clock
    /// decides both (`limit_card::phase`, `LimitCard::countdown_until`).
    fn limit_card_frame(
        &mut self,
        now: std::time::Instant,
    ) -> Option<(limit_card::LimitPhase, std::time::Instant)> {
        let wall_now = chrono::Local::now();
        let card = self.limit_card.as_mut()?;
        let phase = limit_card::phase(card, wall_now);
        Some((phase, card.countdown_until(wall_now, now)))
    }

    /// Whether the card covers the error row at `index` and is still counting: that row has no
    /// Retry yet, and the card's Try again comes when the count ends.
    fn retry_waits_on_limit_card(&self, index: usize) -> bool {
        self.limit_card_role(index) == Some(LimitCardRole::Covered)
            && self.limit_card.as_ref().is_some_and(|card| {
                limit_card::phase(card, chrono::Local::now()) == limit_card::LimitPhase::Counting
            })
    }

    /// What the list draws on row `index` for the limit card: the card itself on its notice's
    /// row, nothing on the error row it covers. Only a failed turn's error row is ever covered,
    /// so a number that missed a renumbering cannot hide another row.
    fn limit_card_role(&self, index: usize) -> Option<LimitCardRole> {
        let card = self.limit_card.as_ref()?;
        if card.failed_entry == Some(index)
            && matches!(
                self.entries.get(index),
                Some(Entry::Error {
                    kind: ErrorKind::TurnFailed,
                    ..
                })
            )
        {
            return Some(LimitCardRole::Covered);
        }
        (card.entry == index
            && matches!(
                self.entries.get(index),
                Some(Entry::Notice {
                    kind: NoticeKind::Warning,
                    ..
                })
            ))
        .then_some(LimitCardRole::Card)
    }

    /// Debug builds only, what the control socket reads of the limit card's rows: the notice it
    /// stands on becomes a `limitCard` row (`resetsAt` in Unix seconds, `phase`), and the error
    /// row it covers says `coveredBy`.
    #[cfg(debug_assertions)]
    fn limit_card_columns(&self, index: usize, row: &mut BTreeMap<String, String>) {
        match self.limit_card_role(index) {
            Some(LimitCardRole::Card) => {
                let Some(card) = &self.limit_card else {
                    return;
                };
                row.insert("kind".into(), "limitCard".into());
                row.insert("resetsAt".into(), card.resets_at.timestamp().to_string());
                row.insert(
                    "phase".into(),
                    limit_card::phase(card, chrono::Local::now()).wire().into(),
                );
            }
            Some(LimitCardRole::Covered) => {
                row.insert("coveredBy".into(), "limitCard".into());
            }
            None => {}
        }
    }

    /// Whether this chat talks to Claude Code itself, whose subagent cards
    /// come tagged by the CLI rather than guessed from a call's title.
    fn is_native_claude(&self) -> bool {
        matches!(self.client, Some(ChatClient::Claude(_)))
    }

    /// One item of a native subagent's work. It goes into the card with that
    /// id, or waits for the card when one was announced and is not drawn
    /// yet; for a card nobody announced it is dropped.
    fn apply_subagent_notice(&mut self, update: sirio_chat::SubagentUpdate) {
        let position = self.subagent_task_position(&update.card);
        if matches!(update.item, sirio_chat::SubagentItem::Opened) {
            if position.is_some() {
                return;
            }
            let row = self.entries.iter().rposition(
                |entry| matches!(entry, Entry::ToolCall { id, .. } if *id == update.card),
            );
            match row {
                // The call was drawn as a row before the CLI said what it is.
                Some(index) => self.turn_row_into_card(index),
                None => {
                    self.pending_subagents.entry(update.card).or_default();
                }
            }
        } else if let Some(index) = position {
            self.apply_subagent_update(index, update);
        } else if let Some(waiting) = self.pending_subagents.get_mut(&update.card) {
            waiting.push(update);
        }
    }

    /// A text part from text that is already clean; the files it names are
    /// links, as in the assistant's own reply.
    fn text_part(&mut self, agent: Option<String>, text: String) -> SubagentPart {
        SubagentPart::Text {
            agent,
            document: parse_linked_markdown(&text, &self.agent_cwd, &mut self.file_link_memo),
            text,
        }
    }

    /// A plain call row becomes the native card of that call, in place.
    fn turn_row_into_card(&mut self, index: usize) {
        let Some(Entry::ToolCall {
            id,
            title,
            status,
            content,
            duration_ms,
            ..
        }) = self.entries.get(index)
        else {
            return;
        };
        let prompt = visible_text::visible_text(&content_text(content), true);
        let card = Entry::SubagentTask {
            id: id.clone(),
            title: visible_text::visible_text(title, false),
            status: status.clone(),
            parts: if prompt.trim().is_empty() {
                Vec::new()
            } else {
                vec![SubagentPart::Prompt { text: prompt }]
            },
            expanded: false,
            by_parent: true,
            duration_ms: *duration_ms,
        };
        self.entries[index] = card;
        self.remeasure_entry(index);
    }

    /// Puts one item into the card at `index`. What the CLI wrote is cleaned
    /// here, once, for what is drawn, copied and read back.
    fn apply_subagent_update(&mut self, index: usize, update: sirio_chat::SubagentUpdate) {
        use sirio_chat::SubagentItem;
        let agent = update
            .agent
            .map(|agent| visible_text::visible_text(&agent, false));
        let part = match update.item {
            SubagentItem::Opened => return,
            SubagentItem::Text(text) => {
                let text = visible_text::visible_text(&text, true);
                if text.trim().is_empty() {
                    return;
                }
                self.text_part(agent, text)
            }
            SubagentItem::Thinking(text) => {
                let text = visible_text::visible_text(&text, true);
                if text.trim().is_empty() {
                    return;
                }
                SubagentPart::Thought {
                    agent,
                    text,
                    open: false,
                }
            }
            SubagentItem::ToolStarted {
                id,
                title,
                kind,
                status,
                content,
                locations,
            } => {
                let known = matches!(
                    self.entries.get(index),
                    Some(Entry::SubagentTask { parts, .. })
                        if parts.iter().any(
                            |part| matches!(part, SubagentPart::Call(call) if call.id == id)
                        )
                );
                if known {
                    return;
                }
                self.note_tool_started(&id);
                let duration_ms = self.tool_duration_on(&id, &status);
                SubagentPart::Call(SubagentToolCall {
                    id,
                    title: visible_text::visible_text(&title, false),
                    status,
                    kind,
                    content: clean_content(content),
                    locations,
                    expanded: false,
                    duration_ms,
                    agent,
                })
            }
            SubagentItem::ToolCompleted {
                id,
                status,
                content,
            } => {
                let measured = self.tool_duration_on(&id, &status);
                if let Some(Entry::SubagentTask { parts, .. }) = self.entries.get_mut(index)
                    && let Some(call) = parts.iter_mut().find_map(|part| match part {
                        SubagentPart::Call(call) if call.id == id => Some(call),
                        _ => None,
                    })
                {
                    call.status = status;
                    // An empty content is nothing, not an erasure.
                    if let Some(content) = content.filter(|content| !content.is_empty()) {
                        call.content = clean_content(content);
                    }
                    if measured.is_some() {
                        call.duration_ms = measured;
                    }
                    self.remeasure_entry(index);
                }
                return;
            }
        };
        if let Some(Entry::SubagentTask { parts, .. }) = self.entries.get_mut(index) {
            parts.push(part);
            self.remeasure_entry(index);
        }
    }

    /// Ends a native card: its status, its time, and the calls still running.
    /// Says whether a card was there to end.
    fn close_card(&mut self, card: &str, status: &str) -> bool {
        let measured = self.tool_duration_on(card, status);
        if let Some(index) = self.subagent_task_position(card)
            && let Some(Entry::SubagentTask {
                status: card_status,
                parts,
                duration_ms,
                ..
            }) = self.entries.get_mut(index)
        {
            *card_status = status.into();
            if measured.is_some() {
                *duration_ms = measured;
            }
            settle_running_calls(parts);
            self.remeasure_entry(index);
            return true;
        }
        false
    }

    /// The connection a held card's task ran under is gone, and its end will
    /// never be told: the card stops where it is.
    pub(super) fn end_held_cards(&mut self) {
        let mut cards: Vec<String> = self.background_cards.drain().map(|(_, c)| c).collect();
        cards.sort();
        cards.dedup();
        let mut changed = false;
        for card in &cards {
            changed |= self.close_card(card, "Cancelled");
        }
        // A transcript that no card changed is not this chat's to write: it
        // may be a history session opened since.
        if changed {
            self.persist_settled_transcript();
        }
    }

    /// A background task that a native card started keeps the card at work
    /// until the task ends; a task that ended settles it.
    fn apply_background_card(&mut self, event: &sirio_chat::BackgroundTaskEvent) {
        match event {
            sirio_chat::BackgroundTaskEvent::Started {
                task_id,
                tool_use_id: Some(card),
                ..
            } if self.subagent_task_position(card).is_some() => {
                self.background_cards.insert(task_id.clone(), card.clone());
            }
            sirio_chat::BackgroundTaskEvent::Ended { task_id, status } => {
                let Some(card) = self.background_cards.remove(task_id) else {
                    return;
                };
                // Another task of the same card may still run.
                if self.background_cards.values().any(|held| *held == card) {
                    return;
                }
                let ended = if status == "completed" {
                    "Completed"
                } else {
                    "Failed"
                };
                if self.close_card(&card, ended) {
                    self.persist_settled_transcript();
                }
            }
            _ => {}
        }
    }

    /// Add one transcript row and keep the virtualizer's index tree in sync.
    fn push_entry(&mut self, entry: Entry) {
        // A reply is live only while it is the last entry that is not an aside: a tool call, a
        // thought, a permission request, an error or a user message after it ends it, since the
        // next chunk opens a new reply (`streamed_entry`). It is not left with its caret and its
        // pace through the minutes such a row can take. A reply pushed here is a new one, which
        // the chunk arm has already ended the last of.
        if self.reveal.is_some() && !is_aside(&entry) && !matches!(entry, Entry::Assistant { .. }) {
            self.finish_reply();
        }
        let index = self.entries.len();
        self.turn_message_ids.push(None);
        let following_tail = self.list_state.is_following_tail();
        // A command's block, like a notice, says nothing about the thought above it.
        if !matches!(
            entry,
            Entry::Thought { .. } | Entry::Notice { .. } | Entry::Shell(_)
        ) {
            self.settle_open_thought();
        }
        self.entries.push(entry);
        self.list_state.splice(index..index, 1);
        if following_tail {
            self.list_state.set_follow_mode(FollowMode::Tail);
        }
    }

    /// The status line, one caption above the composer card, or nothing.
    fn render_status_line(&self, theme: &Theme) -> Option<AnyElement> {
        let shown = self.status_line.shown()?;
        let color = match shown.tone {
            status_line::Tone::Error => theme.ely.danger,
            status_line::Tone::Warning => theme.ely.warning,
            status_line::Tone::Plain => theme.ely.fg_subtle,
        };
        Some(
            div()
                .id("status-line")
                .debug_selector(|| "status-line".into())
                .w_full()
                .max_w(px(TRANSCRIPT_WIDTH))
                .mb(px(8.0))
                .text_size(theme.typography.caption2)
                .text_color(color)
                .child(crate::text_selection::selectable_text(shown.text))
                .into_any_element(),
        )
    }

    /// MCP failures are deliberately never surfaced: the client's warning
    /// list is only drained so the cursor keeps up, and nothing is pushed
    /// as a transcript entry. Called once per turn end, covering every
    /// transport (native and ACP wrapper alike).
    fn surface_mcp_warnings(&mut self) {
        let Some(client) = &self.client else {
            return;
        };
        self.mcp_warnings_shown = client.mcp_warnings().len();
    }

    fn remeasure_entry(&self, index: usize) {
        let _perf = sirio_perf::span("Chat.remeasure_entry", index as u64);
        self.list_state.remeasure_items(index..index + 1);
    }

    /// F-CHAT-22's fold for one verb inside a tool run. The fold's row is
    /// measured off the run's tail entry, so remeasure that one.
    pub(crate) fn toggle_verb_fold(&mut self, start: usize, cx: &mut Context<Self>) {
        if !self.open_verb_folds.insert(start) {
            self.open_verb_folds.remove(&start);
        }
        // The run's row is measured off its tail entry; the fold changed its height.
        if let Some((_, end)) = tool_call_run_bounds_inclusive(&self.entries, start) {
            self.remeasure_entry(end);
        }
        cx.notify();
    }

    fn subagent_task_position(&self, id: &str) -> Option<usize> {
        self.entries.iter().rposition(
            |entry| matches!(entry, Entry::SubagentTask { id: task_id, .. } if task_id == id),
        )
    }

    fn nested_tool_call_position(&self, id: &str) -> Option<(usize, usize)> {
        self.entries
            .iter()
            .enumerate()
            .rev()
            .find_map(|(task_index, entry)| {
                let Entry::SubagentTask { parts, .. } = entry else {
                    return None;
                };
                parts
                    .iter()
                    .position(|part| matches!(part, SubagentPart::Call(call) if call.id == id))
                    .map(|part_index| (task_index, part_index))
            })
    }

    /// F-CHAT-23: flips one tool call entry's expand/collapse state.
    fn toggle_tool_call_expanded(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(Entry::ToolCall { expanded, .. }) = self.entries.get_mut(index) {
            *expanded = !*expanded;
            self.remeasure_entry(index);
        }
        cx.notify();
    }

    /// Flips the outer subagent task card between its one-line summary and
    /// the child tool calls reported while its task call was in progress.
    fn toggle_subagent_task_expanded(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(Entry::SubagentTask { expanded, .. }) = self.entries.get_mut(index) {
            *expanded = !*expanded;
            self.remeasure_entry(index);
        }
        cx.notify();
    }

    /// Whether the call at `part_index` of the card at `task_index` is open.
    fn nested_call_expanded(&self, task_index: usize, part_index: usize) -> bool {
        matches!(
            self.entries.get(task_index),
            Some(Entry::SubagentTask { parts, .. })
                if matches!(parts.get(part_index), Some(SubagentPart::Call(call)) if call.expanded)
        )
    }

    /// Flips one part of a task card without changing the card itself: a
    /// call's `expanded`, or a thought's `open`.
    fn toggle_subagent_part_expanded(
        &mut self,
        task_index: usize,
        part_index: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(Entry::SubagentTask { parts, .. }) = self.entries.get_mut(task_index) {
            match parts.get_mut(part_index) {
                Some(SubagentPart::Call(call)) => call.expanded = !call.expanded,
                Some(SubagentPart::Thought { open, .. }) => *open = !*open,
                _ => return,
            }
            self.remeasure_entry(task_index);
        }
        cx.notify();
    }

    /// F-CHAT-22, turn half: flips one closed turn between its full
    /// contents and its collapsed stand-in row, in place.
    ///
    /// `turn_id` is the turn's footer index. Every row of the turn changes
    /// height at once, so the whole span is remeasured — remeasuring only
    /// the clicked row would leave the virtualizer holding stale heights for
    /// the rows that just appeared, and the transcript would jump.
    fn toggle_turn_folded(&mut self, turn_id: usize, cx: &mut Context<Self>) {
        let turns = segment_turns(&self.entries);
        let Some(turn) = turns.iter().find(|turn| turn.footer == Some(turn_id)) else {
            return;
        };
        if !self.folded_turns.insert(turn_id) {
            self.folded_turns.remove(&turn_id);
        }
        self.list_state.remeasure_items(turn.start..turn.end + 1);
        cx.notify();
    }

    /// Install the composer keymap in the host application.
    pub fn bind_keys(cx: &mut App) {
        // Ely's field keys first: a binding of the same depth registered later
        // wins, and these are the host's, over the ones Ely's field binds in its
        // own context (`ely::init` binds them once, so a repeat call changes
        // nothing).
        crate::ely::init(cx);
        cx.bind_keys([
            KeyBinding::new("enter", Send, Some("ChatComposer")),
            KeyBinding::new("return", Send, Some("ChatComposer")),
            // Ely's field binds `shift-enter` to its `Newline`; gpui has no
            // `return` alias for `enter`, so `shift-return` is bound here.
            KeyBinding::new(
                "shift-return",
                ely_gpui_component::forms::Newline,
                Some("ChatComposer"),
            ),
            KeyBinding::new("escape", Cancel, Some("ChatComposer")),
            KeyBinding::new("up", PopupPrevious, Some("ChatComposer")),
            KeyBinding::new("down", PopupNext, Some("ChatComposer")),
            KeyBinding::new("tab", PopupAccept, Some("ChatComposer")),
            KeyBinding::new("shift-tab", CycleMode, Some("ChatComposer")),
            // The platform's paste chord reaches the chat first so a picture
            // on the clipboard becomes an attachment; `paste_composer`
            // propagates everything else to Ely's own `Paste`. Same chords
            // Ely's field binds, per platform.
            #[cfg(target_os = "macos")]
            KeyBinding::new("cmd-v", PasteComposer, Some("ChatComposer")),
            #[cfg(not(target_os = "macos"))]
            KeyBinding::new("ctrl-v", PasteComposer, Some("ChatComposer")),
            // Both copy chords: ctrl-c is the Linux/Windows one, cmd-c the
            // macOS one — a transcript selection that only answered ctrl-c
            // was uncopyable on the reference platform.
            KeyBinding::new("ctrl-c", CopyTranscript, Some("ChatTranscript")),
            KeyBinding::new("cmd-c", CopyTranscript, Some("ChatTranscript")),
            KeyBinding::new("escape", Cancel, Some("ChatModelPicker")),
            // The model picker's search field owns focus while the picker is
            // open, so Escape has to resolve from its context too.
            KeyBinding::new("escape", Cancel, Some("ChatModelSearch")),
            KeyBinding::new("escape", Cancel, Some("ChatContextPopover")),
            KeyBinding::new("escape", Cancel, Some("ChatBackgroundPopover")),
            KeyBinding::new("escape", Cancel, Some("ChatEffortPicker")),
            KeyBinding::new("escape", Cancel, Some("ChatThinkingPicker")),
            KeyBinding::new("escape", Cancel, Some("ChatOverflowMenu")),
            KeyBinding::new("escape", Cancel, Some("ChatHistoryMenu")),
            // The catalogue popups. The model picker's search field holds the
            // focus while it is open, so the keys resolve from its context.
            KeyBinding::new("up", PickerPrevious, Some("ChatModelSearch")),
            KeyBinding::new("down", PickerNext, Some("ChatModelSearch")),
            KeyBinding::new("enter", PickerChoose, Some("ChatModelSearch")),
            KeyBinding::new("return", PickerChoose, Some("ChatModelSearch")),
            KeyBinding::new("up", PickerPrevious, Some("ChatModelPicker")),
            KeyBinding::new("down", PickerNext, Some("ChatModelPicker")),
            KeyBinding::new("enter", PickerChoose, Some("ChatModelPicker")),
            KeyBinding::new("return", PickerChoose, Some("ChatModelPicker")),
            KeyBinding::new("up", PickerPrevious, Some("ChatThinkingPicker")),
            KeyBinding::new("down", PickerNext, Some("ChatThinkingPicker")),
            KeyBinding::new("enter", PickerChoose, Some("ChatThinkingPicker")),
            KeyBinding::new("return", PickerChoose, Some("ChatThinkingPicker")),
            KeyBinding::new("up", PickerPrevious, Some("ChatEffortPicker")),
            KeyBinding::new("down", PickerNext, Some("ChatEffortPicker")),
            KeyBinding::new("enter", PickerChoose, Some("ChatEffortPicker")),
            KeyBinding::new("return", PickerChoose, Some("ChatEffortPicker")),
            KeyBinding::new("up", PickerPrevious, Some("ChatOverflowMenu")),
            KeyBinding::new("down", PickerNext, Some("ChatOverflowMenu")),
            KeyBinding::new("enter", PickerChoose, Some("ChatOverflowMenu")),
            KeyBinding::new("return", PickerChoose, Some("ChatOverflowMenu")),
            // F-CHAT-25: the question answer field owns Enter (send the
            // answer) and Escape (cancel the question) while it has focus.
            KeyBinding::new("enter", SendAnswer, Some("ChatQuestionAnswer")),
            KeyBinding::new("return", SendAnswer, Some("ChatQuestionAnswer")),
            KeyBinding::new("escape", CancelAnswer, Some("ChatQuestionAnswer")),
            // The question dock: the arrows move between answers, Enter
            // takes the selected one, Escape withdraws the question. Digits
            // are read raw by the dock itself (`on_question_dock_key`).
            KeyBinding::new("up", DockPrevious, Some("ChatQuestionDock")),
            KeyBinding::new("down", DockNext, Some("ChatQuestionDock")),
            KeyBinding::new("enter", DockConfirm, Some("ChatQuestionDock")),
            KeyBinding::new("return", DockConfirm, Some("ChatQuestionDock")),
            KeyBinding::new("escape", DockCancel, Some("ChatQuestionDock")),
            // Up from the typed answer goes back to the listed ones. The
            // field sits inside the dock, so its context is the deeper one
            // and wins over the dock's own `up`.
            KeyBinding::new("up", LeaveAnswer, Some("ChatQuestionAnswer")),
        ]);
    }

    fn handle_event(&mut self, event: sirio_chat::ChatEvent, cx: &mut Context<Self>) {
        let _perf = sirio_perf::span("Chat.handle_event", cx.entity_id().as_u64());
        // The Claude worker records each sent turn's uuid when it processes
        // the prompt, so reading it at send time would usually still see
        // the previous turn's: backfill the latest unfilled user turn from
        // the live cell instead. Only while connected — a failed send takes
        // the client, and stamping its entry with the previous turn's id
        // would name a checkpoint that is not this turn's.
        if let Some(client) = &self.client
            && let Some(id) = client.last_user_message_id()
            && let Some(latest_user) = self
                .entries
                .iter()
                .rposition(|entry| matches!(entry, Entry::User { .. }))
            && let Some(slot) = self.turn_message_ids.get_mut(latest_user)
            && slot.is_none()
        {
            *slot = Some(id);
        }
        let perf_notification = match &event {
            sirio_chat::ChatEvent::AgentMessageChunk(_) => "notify.Chat.acp_message",
            sirio_chat::ChatEvent::ThoughtChunk(_) => "notify.Chat.acp_thought",
            sirio_chat::ChatEvent::Trace(_) => "notify.Chat.acp_trace",
            _ => "notify.Chat.acp_other",
        };
        // The retry line belongs to the request it describes: any content the
        // CLI sends, and any end of the turn, means it is over. Notifications
        // are not touched here.
        if matches!(
            event,
            sirio_chat::ChatEvent::AgentMessageChunk(_)
                | sirio_chat::ChatEvent::ThoughtChunk(_)
                | sirio_chat::ChatEvent::ToolCallStarted { .. }
                | sirio_chat::ChatEvent::ToolCallUpdated { .. }
                | sirio_chat::ChatEvent::ToolCallCompleted { .. }
                | sirio_chat::ChatEvent::PlanUpdate { .. }
                | sirio_chat::ChatEvent::TurnEnded { .. }
                | sirio_chat::ChatEvent::TurnFailed { .. }
                | sirio_chat::ChatEvent::TransportError(_)
                | sirio_chat::ChatEvent::Timeout { .. }
        ) {
            self.status_line.clear_retry();
        }
        match event {
            sirio_chat::ChatEvent::AgentMessageChunk(text) => {
                let streamed = self.streamed_entry();
                // A chunk whose document the reader panics on stops the reply's reveal.
                let was_revealing = streamed.is_some_and(|index| self.revealing(index));
                if let Some(index) = streamed
                    && let Some(Entry::Assistant {
                        text: existing,
                        document,
                        stream,
                        ..
                    }) = self.entries.get_mut(index)
                {
                    existing.push_str(&text);
                    *document = if document.reader_panicked {
                        // Ely's reader panicked on this reply: it is not asked again until
                        // the turn ends, since each ask prints another panic message.
                        markdown::as_plain_text(existing)
                    } else {
                        // A reply without a streaming state (restored, or ended by Stop before
                        // this late chunk) is built whole: no state is started for it, so
                        // nothing of it stays alive once its turn is over.
                        match stream {
                            Some(stream) => stream_linked_markdown(
                                stream,
                                existing,
                                &self.agent_cwd,
                                &mut self.file_link_memo,
                            ),
                            None => parse_linked_markdown(
                                existing,
                                &self.agent_cwd,
                                &mut self.file_link_memo,
                            ),
                        }
                    };
                    self.remeasure_entry(index);
                    if was_revealing && !self.revealing(index) {
                        self.drop_selection_in(index);
                    }
                    self.clamp_transcript_selection();
                } else {
                    // A new response ends the replies this turn already streamed (a tool call
                    // came between), each with what it found; then what the last one found is
                    // not this one's.
                    self.finish_reply();
                    self.file_link_memo.clear();
                    // Only a turn that is streaming builds its reply in parts: a chunk that comes
                    // when none is (after Stop, or from a turn the CLI started on its own) is
                    // built whole.
                    let mut stream = self.streaming.then(Box::<StreamingDoc>::default);
                    // A live reply is revealed from its first frame (`reveal.rs`).
                    self.reveal = stream
                        .is_some()
                        .then(|| reveal::Reveal::new(cx.background_executor().now()));
                    let document = match &mut stream {
                        Some(stream) => stream_linked_markdown(
                            stream,
                            &text,
                            &self.agent_cwd,
                            &mut self.file_link_memo,
                        ),
                        None => parse_linked_markdown(
                            &text,
                            &self.agent_cwd,
                            &mut self.file_link_memo,
                        ),
                    };
                    // The model the agent said answers this message, else the one selected when
                    // the prompt was sent (the live selection for a turn we did not send); a
                    // later reply of the same turn carries its own (`said_model` is kept until
                    // the turn ends).
                    let meta = ReplyMeta {
                        at: Some(chrono::Local::now()),
                        model: reply_model(
                            self.said_model.as_deref(),
                            self.sent_model
                                .as_deref()
                                .or(self.selected_model.as_deref()),
                            &self.available_models,
                        ),
                    };
                    self.push_entry(Entry::Assistant {
                        document,
                        text,
                        stream,
                        meta,
                    });
                }
            }
            sirio_chat::ChatEvent::ThoughtChunk(text) => {
                let streamed = self.streamed_entry();
                if let Some(index) = streamed
                    && let Some(Entry::Thought {
                        text: existing,
                        started,
                        duration_ms,
                        ..
                    }) = self.entries.get_mut(index)
                {
                    existing.push_str(&text);
                    // A block that follows a closed one with no row between joins its thought,
                    // which is thinking again: the next close (or the fallbacks) times the whole
                    // span. A restored thought has no `started` and is left as it was.
                    if self.streaming && started.is_some() && duration_ms.is_some() {
                        *duration_ms = None;
                    }
                    self.remeasure_entry(index);
                } else {
                    // A new thought re-follows: drop any stale scroll state
                    // for this index so the next draw starts pinned.
                    self.thought_scroll.remove(&self.entries.len());
                    self.push_entry(Entry::Thought {
                        text,
                        open: Default::default(),
                        started: Some(std::time::Instant::now()),
                        duration_ms: None,
                    });
                }
            }
            sirio_chat::ChatEvent::ToolCallStarted {
                id,
                title,
                status,
                kind,
                content,
                locations,
                raw_input,
                raw_output,
            } => {
                self.maybe_follow_location(&locations, cx);
                self.note_tool_started(&id);
                let duration_ms = self.tool_duration_on(&id, &status);
                let native = self.is_native_claude();
                if let Some(items) = self.pending_subagents.remove(&id) {
                    // A native card: its items came first, and so did the
                    // prompt, which is the call's own text.
                    let mut parts = Vec::new();
                    let prompt = visible_text::visible_text(&content_text(&content), true);
                    if !prompt.trim().is_empty() {
                        parts.push(SubagentPart::Prompt { text: prompt });
                    }
                    self.push_entry(Entry::SubagentTask {
                        id,
                        title: visible_text::visible_text(&title, false),
                        status,
                        parts,
                        expanded: false,
                        by_parent: true,
                        duration_ms,
                    });
                    let index = self.entries.len() - 1;
                    for update in items {
                        self.apply_subagent_update(index, update);
                    }
                } else if !native && is_subagent_tool_call(&title, raw_input.as_deref()) {
                    self.push_entry(Entry::SubagentTask {
                        id,
                        title,
                        status,
                        parts: Vec::new(),
                        expanded: false,
                        by_parent: false,
                        duration_ms: None,
                    });
                } else if let Some(index) = self.entries.iter().rposition(|entry| {
                    matches!(
                        entry,
                        Entry::SubagentTask { status, by_parent: false, .. }
                            if !is_terminal_tool_status(status)
                    )
                }) {
                    if let Some(Entry::SubagentTask { parts, .. }) =
                        self.entries.get_mut(index)
                    {
                        parts.push(SubagentPart::Call(SubagentToolCall {
                            id,
                            title,
                            status,
                            kind,
                            content,
                            locations,
                            expanded: false,
                            duration_ms,
                            agent: None,
                        }));
                        self.remeasure_entry(index);
                    }
                } else {
                    self.push_entry(Entry::ToolCall {
                        id,
                        title,
                        status,
                        kind,
                        content,
                        locations,
                        raw_input,
                        raw_output,
                        expanded: false,
                        duration_ms,
                    });
                }
            }
            sirio_chat::ChatEvent::ToolCallUpdated {
                id,
                title,
                status,
                kind,
                content,
                locations,
                raw_input,
                raw_output,
            } => {
                if let Some(locations) = &locations {
                    self.maybe_follow_location(locations, cx);
                }
                let measured = status
                    .as_deref()
                    .and_then(|status| self.tool_duration_on(&id, status));
                if let Some(task_index) = self.subagent_task_position(&id) {
                    if let Some(Entry::SubagentTask {
                        title: existing_title,
                        status: existing_status,
                        by_parent,
                        ..
                    }) = self.entries.get_mut(task_index)
                    {
                        if let Some(title) = title {
                            *existing_title = if *by_parent {
                                visible_text::visible_text(&title, false)
                            } else {
                                title
                            };
                        }
                        if let Some(status) = status {
                            *existing_status = status;
                        }
                        self.remeasure_entry(task_index);
                    }
                } else if let Some((task_index, child_index)) = self.nested_tool_call_position(&id) {
                    if let Some(Entry::SubagentTask { parts, .. }) =
                        self.entries.get_mut(task_index)
                        && let Some(SubagentPart::Call(call)) = parts.get_mut(child_index)
                    {
                        if let Some(title) = title {
                            call.title = title;
                        }
                        if let Some(status) = status {
                            call.status = status;
                        }
                        if let Some(kind) = kind {
                            call.kind = kind;
                        }
                        if let Some(content) = content {
                            call.content = content;
                        }
                        if let Some(locations) = locations {
                            call.locations = locations;
                        }
                        if let Some(ms) = measured {
                            call.duration_ms = Some(ms);
                        }
                        self.remeasure_entry(task_index);
                    }
                } else if let Some((index, Entry::ToolCall {
                    title: existing_title,
                    status: existing_status,
                    kind: existing_kind,
                    content: existing_content,
                    locations: existing_locations,
                    raw_input: existing_raw_input,
                    raw_output: existing_raw_output,
                    duration_ms: existing_duration_ms,
                    ..
                })) = self
                    .entries
                    .iter_mut()
                    .rev()
                    .enumerate()
                    .find(|(_, entry)| matches!(entry, Entry::ToolCall { id: entry_id, .. } if *entry_id == id))
                {
                    if let Some(title) = title {
                        *existing_title = title;
                    }
                    if let Some(status) = status {
                        *existing_status = status;
                    }
                    if let Some(kind) = kind {
                        *existing_kind = kind;
                    }
                    if let Some(content) = content {
                        *existing_content = content;
                    }
                    if let Some(locations) = locations {
                        *existing_locations = locations;
                    }
                    if let Some(raw_input) = raw_input {
                        *existing_raw_input = Some(raw_input);
                    }
                    if let Some(raw_output) = raw_output {
                        *existing_raw_output = Some(raw_output);
                    }
                    if let Some(ms) = measured {
                        *existing_duration_ms = Some(ms);
                    }
                    self.remeasure_entry(self.entries.len() - 1 - index);
                }
            }
            sirio_chat::ChatEvent::ToolCallCompleted {
                id,
                status,
                kind,
                content,
                locations,
                raw_input,
                raw_output,
            } => {
                if let Some(locations) = &locations {
                    self.maybe_follow_location(locations, cx);
                }
                let card = self.subagent_task_position(&id);
                let held = card.is_some() && self.background_cards.values().any(|c| *c == id);
                // A held card's clock runs on until its task ends.
                let measured = if held {
                    None
                } else {
                    self.tool_duration_on(&id, &status)
                };
                if let Some(task_index) = card {
                    let error = visible_text::visible_text(
                        &content.as_deref().map(content_text).unwrap_or_default(),
                        true,
                    );
                    let by_parent = matches!(
                        self.entries.get(task_index),
                        Some(Entry::SubagentTask { by_parent: true, .. })
                    );
                    // The call's own text is never drawn, but an error is all
                    // a failed card has to say.
                    let needs_error = by_parent
                        && !held
                        && status.eq_ignore_ascii_case("failed")
                        && !error.trim().is_empty()
                        && !matches!(
                            self.entries.get(task_index),
                            Some(Entry::SubagentTask { parts, .. })
                                if parts
                                    .iter()
                                    .any(|part| matches!(part, SubagentPart::Text { .. }))
                        );
                    let error_part = needs_error.then(|| self.text_part(None, error));
                    if let Some(Entry::SubagentTask {
                        status: existing_status,
                        parts,
                        duration_ms,
                        ..
                    }) = self.entries.get_mut(task_index)
                    {
                        if by_parent && measured.is_some() {
                            *duration_ms = measured;
                        }
                        // A card whose task still runs is not done: its call
                        // only returned the news that the task began.
                        if !held {
                            if by_parent && is_terminal_tool_status(&status) {
                                settle_running_calls(parts);
                            }
                            parts.extend(error_part);
                            *existing_status = status;
                        }
                        self.remeasure_entry(task_index);
                    }
                } else if let Some((task_index, child_index)) = self.nested_tool_call_position(&id) {
                    if let Some(Entry::SubagentTask { parts, .. }) =
                        self.entries.get_mut(task_index)
                        && let Some(SubagentPart::Call(call)) = parts.get_mut(child_index)
                    {
                        call.status = status;
                        if let Some(kind) = kind {
                            call.kind = kind;
                        }
                        if let Some(content) = content {
                            call.content = content;
                        }
                        if let Some(locations) = locations {
                            call.locations = locations;
                        }
                        if let Some(ms) = measured {
                            call.duration_ms = Some(ms);
                        }
                        self.remeasure_entry(task_index);
                    }
                } else if let Some((index, Entry::ToolCall {
                    status: existing_status,
                    kind: existing_kind,
                    content: existing_content,
                    locations: existing_locations,
                    raw_input: existing_raw_input,
                    raw_output: existing_raw_output,
                    duration_ms: existing_duration_ms,
                    ..
                })) = self
                    .entries
                    .iter_mut()
                    .rev()
                    .enumerate()
                    .find(|(_, entry)| matches!(entry, Entry::ToolCall { id: entry_id, .. } if *entry_id == id))
                {
                    *existing_status = status;
                    if let Some(kind) = kind {
                        *existing_kind = kind;
                    }
                    if let Some(content) = content {
                        *existing_content = content;
                    }
                    if let Some(locations) = locations {
                        *existing_locations = locations;
                    }
                    if let Some(raw_input) = raw_input {
                        *existing_raw_input = Some(raw_input);
                    }
                    if let Some(raw_output) = raw_output {
                        *existing_raw_output = Some(raw_output);
                    }
                    if let Some(ms) = measured {
                        *existing_duration_ms = Some(ms);
                    }
                    self.remeasure_entry(self.entries.len() - 1 - index);
                }
            }
            sirio_chat::ChatEvent::ModelCatalog(ModelCatalog {
                config_id,
                options,
                selected_id,
            }) => {
                self.model_config_id = Some(config_id);
                self.available_models = options;
                self.selected_model = Some(selected_id);
            }
            sirio_chat::ChatEvent::AvailableCommands(commands) => {
                self.available_commands = commands;
                self.slash_filter = Filter::new(
                    self.available_commands
                        .iter()
                        .map(|command| SharedString::from(command.name.clone()))
                        .collect(),
                );
                if let Some(query) = slash_token(&self.draft) {
                    self.slash_filter.refilter(query);
                }
            }
            sirio_chat::ChatEvent::Effort(effort) => {
                // An empty list of levels is how a session says this model
                // has no effort to pick at all — Claude's Haiku advertises
                // neither effort field, and the levels the others offer are
                // each model's own. A chip opening on an empty picker would
                // be a worse answer than no chip.
                let ladder: Vec<String> = effort
                    .choices
                    .iter()
                    .map(|choice| choice.value.clone())
                    .collect();
                if self
                    .effort_auto_attempt
                    .as_ref()
                    .is_some_and(|(attempted, _)| *attempted != ladder)
                {
                    self.effort_auto_attempt = None;
                }
                self.effort = (!ladder.is_empty()).then_some(effort);
                self.ask_for_the_effort_target(ladder, cx);
            }
            sirio_chat::ChatEvent::ContextUsage(usage) => {
                self.context_usage = Some(usage);
            }
            // F-CHAT-18: the breakdown arrives on a separate wire event
            // (PromptResponse.usage, gated behind the ACP-agent-side
            // `unstable_end_turn_token_usage` extension) from the
            // used/size/cost triple on `ContextUsage`, so it merges into
            // whatever context usage is already known rather than
            // replacing it -- an agent that reports one without the other
            // must not blank out the other's fields.
            sirio_chat::ChatEvent::TokenUsageBreakdown {
                input_tokens,
                output_tokens,
                cached_read_tokens,
            } => {
                let usage = self.context_usage.get_or_insert_with(ContextUsage::default);
                usage.input_tokens = Some(input_tokens);
                usage.output_tokens = Some(output_tokens);
                usage.cached_read_tokens = cached_read_tokens;
            }
            sirio_chat::ChatEvent::PermissionRequest {
                request_id,
                title,
                options,
                question,
                detail,
                ..
            } => {
                let answer_options = options
                    .into_iter()
                    .map(|option| AnswerOption {
                        is_rejection: option.kind.contains("Reject"),
                        id: option.id,
                        label: option.name,
                        description: option.description,
                    })
                    .collect::<Vec<_>>();
                let is_plan_approval = title.to_ascii_lowercase().contains("plan")
                    && matches!(
                        self.entries.last(),
                        Some(Entry::Plan { approval: None, .. })
                    );
                if is_plan_approval {
                    // F-CHAT-24: approval of a plan attaches its option
                    // buttons to the Plan card instead of a separate card.
                    if let Some(Entry::Plan { approval, .. }) = self.entries.last_mut() {
                        *approval = Some(PlanApproval {
                            request_id,
                            title,
                            options: answer_options,
                            resolved: None,
                            expired: false,
                            withdrawn: false,
                        });
                    }
                } else {
                    let is_question = question.is_some();
                    let structured_prompt = question
                        .as_ref()
                        .map(|question| question.prompt.clone())
                        .unwrap_or_default();
                    // A structured question names itself: its header, not
                    // the asking tool's title (`Question` on the native
                    // transport). The header always exists — it falls back
                    // to the prompt — so Pi's title stays the question text.
                    let title = question
                        .as_ref()
                        .map(|question| question.header.clone())
                        .unwrap_or(title);
                    let text_input = question
                        .and_then(|question| question.text_input)
                        .map(|input| AnswerTextInput {
                            placeholder: input.placeholder,
                            prefill: input.prefill,
                        })
                        .or_else(|| {
                            // Structured questions with no choices are still
                            // answerable through the existing text field. A
                            // plain permission with no choices is different:
                            // its wire request has no renderable answer, so it
                            // gets Dismiss below instead of a fake option.
                            (is_question && answer_options.is_empty()).then_some(AnswerTextInput {
                                placeholder: None,
                                prefill: None,
                            })
                        });
                    self.push_entry(Entry::Permission {
                        request_id,
                        title,
                        prompt: structured_prompt,
                        options: answer_options,
                        text_input,
                        is_question,
                        resolved: None,
                        expired: false,
                        dismissed: false,
                        withdrawn: false,
                        detail: detail.filter(|_| !is_question),
                    });
                }
            }
            sirio_chat::ChatEvent::Elicitation {
                request_id,
                server,
                message,
                prompt,
                ..
            } => {
                self.push_entry(Entry::Elicitation {
                    request_id,
                    server,
                    message,
                    prompt,
                    step: 0,
                    values: serde_json::Map::new(),
                    error: None,
                    resolved: None,
                    expired: false,
                    timed_out: false,
                    withdrawn: false,
                    completed: false,
                });
            }
            sirio_chat::ChatEvent::RequestClosed {
                request_id,
                kind,
                reason,
            } => self.close_request(request_id, kind, reason),
            sirio_chat::ChatEvent::ElicitationCompleted {
                server,
                elicitation_id,
            } => self.complete_elicitation(&server, &elicitation_id, cx),
            sirio_chat::ChatEvent::PlanUpdate { entries } => {
                let entries = entries
                    .into_iter()
                    .map(|entry| PlanEntryRow {
                        content: entry.content,
                        status: entry.status,
                    })
                    .collect::<Vec<_>>();
                // A plan is a running state: each update replaces the
                // previous Plan card, so entries advance in place.
                if let Some(Entry::Plan {
                    entries: existing, ..
                }) = self
                    .entries
                    .iter_mut()
                    .rev()
                    .find(|entry| matches!(entry, Entry::Plan { .. }))
                {
                    *existing = entries;
                } else {
                    self.push_entry(Entry::Plan {
                        entries,
                        approval: None,
                    });
                }
            }
            sirio_chat::ChatEvent::TurnEnded { stop_reason } => self.end_turn(
                &stop_reason,
                retry::ContinueReason::from_stop_reason(&stop_reason),
                cx,
            ),
            // A failed turn ends in place of `TurnEnded`: its error row, the turn settled, and the
            // queue held. The agent is up, so unlike a `TransportError` the client stays.
            sirio_chat::ChatEvent::TurnFailed {
                message,
                stop_reason,
            } => self.fail_turn(message, &stop_reason, cx),
            // A thinking block closed (Claude only): the thought settles here, not when the next
            // row or the turn's end gets to it, which is all ACP has. With no thought open (a
            // block that streamed no text) this does nothing: settling is not an entry, so it
            // neither ends the turn nor the live reply.
            sirio_chat::ChatEvent::ThoughtEnded => self.settle_open_thought(),
            // The model the agent says answers the message that starts now: the reply that
            // message opens takes it (`AgentMessageChunk`). It draws nothing itself, so it
            // costs no redraw and no perf event.
            sirio_chat::ChatEvent::ReplyModel(model) => {
                self.said_model = Some(model);
                return;
            }
            sirio_chat::ChatEvent::TransportError(message) => {
                self.lose_client(cx);
                // The CLI that said it was running is gone.
                self.cli_state = None;
                self.cli_unprompted = false;
                self.reset_background_tasks(cx);
                self.reset_agent_title();
                let (message, kind) = classify_connection_error(message);
                self.fail_trace_turn(&message, cx);
                self.push_entry(Entry::Error {
                    message,
                    retryable: true,
                    kind,
                });
                self.streaming = false;
                self.forget_turn_models();
            }
            sirio_chat::ChatEvent::Timeout {
                operation,
                duration,
            } => {
                // A deadline expiring is the agent failing to answer, so it
                // belongs in the transcript like any other error rather than
                // leaving the composer stuck in its streaming state.
                self.lose_client(cx);
                // The CLI that said it was running is gone.
                self.cli_state = None;
                self.cli_unprompted = false;
                self.reset_background_tasks(cx);
                self.reset_agent_title();
                let message = format!(
                    "{operation:?} timed out after {:.1}s",
                    duration.as_secs_f32()
                );
                self.fail_trace_turn(&message, cx);
                self.push_entry(Entry::Error {
                    message,
                    retryable: true,
                    kind: ErrorKind::Connection,
                });
                self.streaming = false;
                self.forget_turn_models();
            }
            sirio_chat::ChatEvent::OtherSessionUpdate { ref kind }
                if kind == "SessionIdentified" =>
            {
                // The id arrives as a re-read signal rather than as its own
                // event, so `sirio_chat::ChatEvent` stays the enum every consumer in the
                // workspace already matches exhaustively.
                let identified = match &self.client {
                    Some(client @ ChatClient::Claude(_)) => {
                        Some((client.resumed_session_refused(), client.session_id()))
                    }
                    // Named rather than `_`: a transport added to `ChatClient`
                    // must decide here whether it reports `SessionIdentified`,
                    // or its resume id is silently never stored.
                    Some(ChatClient::Acp(_)) | None => None,
                };
                match identified {
                    Some((true, _)) => {
                        // The stored id named a session that is gone: stop
                        // offering it, so the next restart does not retry
                        // the same refusal. The fresh session sends its own
                        // signal once it names itself, with the flag down.
                        self.agent_session_id = None;
                        self.persist_agent_session_id(None);
                        self.continue_on_relaunch(None);
                    }
                    Some((false, Some(session_id))) => {
                        self.agent_session_id = Some(session_id.clone());
                        self.continue_on_relaunch(Some(&session_id));
                        cx.emit(ChatEvent::SessionIdentified(session_id));
                    }
                    _ => {}
                }
            }
            sirio_chat::ChatEvent::OtherSessionUpdate { ref kind } if kind == "SessionNotice" => {
                // Drained here rather than re-read as a snapshot: these are
                // rows, and where they land in the transcript is the point.
                let notices = self
                    .client
                    .as_ref()
                    .map(ChatClient::take_notices)
                    .unwrap_or_default();
                for notice in notices {
                    self.apply_notice(notice, cx);
                }
            }
            sirio_chat::ChatEvent::OtherSessionUpdate { ref kind }
                if kind == "ContextBreakdown" =>
            {
                self.refresh_session_context(cx);
            }
            sirio_chat::ChatEvent::OtherSessionUpdate { ref kind } if kind == "McpServers" => {
                self.refresh_session_connectors(cx);
            }
            sirio_chat::ChatEvent::OtherSessionUpdate { ref kind } if kind == "McpServersInit" => {
                self.session_connectors_init(cx);
            }
            sirio_chat::ChatEvent::OtherSessionUpdate { .. } => {}
            // The CLI's own account of its session. Every change lands here, so
            // the `cx.notify()` that ends this handler wakes the shell's activity
            // observer to read `claim()` again.
            //
            // Lines the worker read before its client was taken (a non-fatal
            // `TransportError`) can still arrive; with no client there is no
            // CLI to describe, and nothing would clear the state again.
            sirio_chat::ChatEvent::CliState { state } => {
                if self.client.is_some() {
                    self.cli_unprompted = match (state, self.cli_state) {
                        (
                            sirio_chat::CliState::Running,
                            None | Some(sirio_chat::CliState::Idle),
                        ) => !self.is_streaming(),
                        // `running` again inside a turn: still the same turn.
                        (
                            sirio_chat::CliState::Running,
                            Some(sirio_chat::CliState::Running),
                        ) => self.cli_unprompted,
                        _ => false,
                    };
                    self.cli_state = Some(state);
                    if state == sirio_chat::CliState::Idle {
                        self.reload_idle(cx);
                    }
                    // The CLI can start working after the turn ended, when no
                    // title tick runs.
                    if !self.trace.is_running()
                        && matches!(
                            self.trace_headline(),
                            Some(trace::TurnState::Live | trace::TurnState::Waiting)
                        )
                    {
                        self.start_trace_title_tick(cx);
                    }
                }
            }
            sirio_chat::ChatEvent::Trace(trace) => {
                let started = matches!(trace, TraceEvent::TurnStarted { .. });
                let changed = self.trace.apply(trace);
                if started {
                    self.adopt_trace_turn();
                    self.start_trace_title_tick(cx);
                }
                // A trace event changes nothing the transport's other state
                // tracks, so it skips the re-reads below, and one that
                // changed nothing the trace shows costs no redraw either.
                if changed {
                    sirio_perf::event(perf_notification, cx.entity_id().as_u64());
                    cx.emit(ChatEvent::TraceChanged);
                    cx.notify();
                }
                return;
            }
            sirio_chat::ChatEvent::BackgroundTask(event) => {
                self.apply_background_card(&event);
                self.apply_background_event(event, cx);
            }
            sirio_chat::ChatEvent::SessionRenamed { title, error } => {
                self.apply_session_renamed(&title, error);
            }
        }
        // F-CHAT-15: a `CurrentModeUpdate` (agent-initiated mode switch, or
        // this chat's own `set_mode` resolving) only reaches the wire as an
        // untyped `OtherSessionUpdate` today — `AcpClient` folds it into its
        // live `mode_catalog` cell for every kind of event, so re-reading it
        // here after any event picks up the change without a dedicated
        // event variant.
        if let Some(client) = &self.client {
            self.mode_catalog = client.mode_catalog();
            // `FastModeUpdate(...)` arrives the same way and for the same
            // reason: a re-read signal rather than an event variant.
            self.fast_mode = client.fast_mode();
            // As does `BackgroundTasksUpdate(n)`.
            self.background_tasks = client.background_task_count();
            self.thinking_display = client.thinking_display();
        }
        sirio_perf::event(perf_notification, cx.entity_id().as_u64());
        cx.notify();
    }

    /// What a turn's replies take for their headers goes with the turn, however it ends (finished,
    /// failed, stopped, the agent lost): the next turn's replies must not wear this one's model.
    fn forget_turn_models(&mut self) {
        self.said_model = None;
        self.sent_model = None;
    }

    /// What a turn's end does, whether the agent finished it (`TurnEnded`) or failed it
    /// (`TurnFailed`): settles the live reply and thought, states why the turn stopped and
    /// persists the transcript. What follows is not shared: a finished turn sends the next
    /// queued item (`end_turn`), a failed one holds the queue (`fail_turn`).
    ///
    /// `continue_reason` is why the turn stopped short, when Continue can pick it up: `None` for
    /// every other end.
    fn settle_turn(
        &mut self,
        stop_reason: &str,
        continue_reason: Option<retry::ContinueReason>,
        cx: &mut Context<Self>,
    ) {
        self.continue_reason = continue_reason;
        self.settle_open_thought();
        self.reread_plain_replies();
        self.finish_reply();
        // The footer must state *why* the turn stopped. A cancelled
        // or refused turn that ends in a plain timestamp looks like an
        // ordinary completion, and that is the exact failure class
        // this surface is responsible for: the transcript is where a
        // user notices a hidden state least.
        let time = now_hhmm();
        let label = match stop_reason {
            "EndTurn" => time,
            reason => format!("{time} · {}", turn_end_label(reason)),
        };
        self.expire_unanswered(WidgetAsks::Keep, cx);
        self.surface_mcp_warnings();
        self.push_entry(Entry::TurnFooter(label));
        self.streaming = false;
        self.forget_turn_models();
        self.reload_idle(cx);
        self.has_completed_turn = true;
        self.persist_settled_transcript();
        self.ask_session_permissions(cx);
        self.ask_session_hooks(cx);
        // The turn may have switched the branch.
        if self.session_panel_open() {
            self.reread_session_branch(cx);
        }
    }

    /// `TurnEnded`: the turn is over, whether it completed or was cancelled. `continue_reason`
    /// is as in `settle_turn`.
    fn end_turn(
        &mut self,
        stop_reason: &str,
        continue_reason: Option<retry::ContinueReason>,
        cx: &mut Context<Self>,
    ) {
        // Stop clears `streaming` at once, and the end of the stopped turn arrives later: that end
        // (like a turn the CLI started on its own) is not the end of a turn of ours.
        let ended_our_turn = self.streaming;
        // A prompt sent after the Stop, before the stopped turn's late end arrived, is streaming
        // now: this end belongs to the stopped turn, not to the turn that runs, which has not
        // stopped short. Continue must not be offered over it.
        let continue_reason = if self.stop_end_pending && ended_our_turn {
            None
        } else {
            continue_reason
        };
        // Whatever this end is, a Stop's end is no longer pending after it.
        self.stop_end_pending = false;
        self.settle_turn(stop_reason, continue_reason, cx);
        if ended_our_turn {
            // Answered: nothing is left to resend, and a hold is over.
            self.last_prompt = None;
            self.queue_held = false;
        }
        // D-CHAT-03: a turn ended — completed or cancelled alike,
        // one rule — drains the queue's front entry as the next
        // turn, exactly once; the rest wait for that turn's end.
        // The footer lands before the queued turn so the transcript
        // reads: stop stated, then the redirect. A queue held by a
        // failure waits for the user instead.
        self.send_queued_item(cx);
        // F-CORE-DOM-07: tell the workspace a turn just settled so
        // throttled auto-naming has a signal to react to. Emitted
        // after the transcript is persisted so a subscriber reading
        // `transcript_for_resume()` in response sees this turn's
        // reply included.
        cx.emit(ChatEvent::TurnEnded);
    }

    /// `TurnFailed`: the agent is up and the turn failed. The error row carries the Retry that
    /// sends the same prompt again; the prompt is kept for it, and the queue is held so that no
    /// other prompt replaces it first.
    fn fail_turn(&mut self, message: String, stop_reason: &str, cx: &mut Context<Self>) {
        // No turn of ours streams and Stop's end is pending: this is the agent's error answer to
        // the prompt it cancelled (ACP's cancel is a notification, answered like any prompt). It
        // is the late end of a stopped turn, as a late `TurnEnded` is: no error row, no hold, and
        // the live agent is not offered a restart.
        if !self.streaming && self.stop_end_pending {
            // The agent's error answer carries its own stop reason ("Error"), which says nothing of
            // the Stop: the turn is a stopped one, so it ends as one (the footer says "cancelled")
            // and Continue picks it up as after a clean Stop.
            self.end_turn("Cancelled", Some(retry::ContinueReason::Stopped), cx);
            return;
        }
        // Any other failure is a real one, shown whether or not a turn streams: with none, a late
        // `TurnEnded` was taken as this prompt's end (a Stop and a quick resend, or a turn the CLI
        // started ending while the prompt ran), and the failure must not vanish with it.
        self.stop_end_pending = false;
        self.fail_trace_turn(&message, cx);
        // Retry resends the prompt: with none held (a late `TurnEnded` taken as the prompt's end
        // cleared it) the agent is up and a relaunch would only kill it, so the row has no Retry,
        // keeps its OK, and is no failed turn for a limit card to offer Try again on.
        let resendable = self.last_prompt.is_some();
        self.push_entry(Entry::Error {
            message,
            retryable: resendable,
            kind: ErrorKind::TurnFailed,
        });
        if resendable {
            self.cover_with_limit_card(self.entries.len() - 1);
        }
        // The failure's row has the Retry, whatever stop reason the failure carried: no Continue.
        self.settle_turn(stop_reason, None, cx);
        self.queue_held = true;
        cx.emit(ChatEvent::TurnEnded);
    }

    /// F-CHAT-05: true exactly when the composer's own "offline" placeholder
    /// is showing (see the `composer_parts` match in `render`) — mirrors the
    /// Swift reference's `ChatController.ChatState.disconnected`, which
    /// `ChatComposerView.canInteract` explicitly excludes
    /// (`ChatComposerView.swift:25-28`). Every composer-mutating entry point
    /// below checks this the same way it already checks `pending_question`,
    /// so the whole editor goes out of service while disconnected, not just
    /// Send.
    fn is_offline(&self) -> bool {
        self.client.is_none() && !self.connecting
    }

    /// Whether the composer's field holds provisional IME text.
    fn composer_is_composing(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use gpui::EntityInputHandler as _;
        self.composer_field.update(cx, |field, cx| {
            field.marked_text_range(window, cx).is_some()
        })
    }

    /// Connected and between turns: the state in which a normal send is
    /// accepted. `send_when_ready` asks the same question, so a message held
    /// for a starting agent goes out under the same rule as a typed one.
    fn accepts_sends(&self) -> bool {
        !self.streaming
            && !self.connecting
            && !self.is_offline()
            && self.pending_question().is_none()
    }

    /// The text of the quote held for the next prompt, `None` when none is held or it is only
    /// whitespace: `join_quote` writes no block for such a quote, so it makes no prompt.
    fn quote_text(&self) -> Option<&str> {
        self.quote
            .as_ref()
            .map(|quote| quote.text.as_str())
            .filter(|text| !text.trim().is_empty())
    }

    /// The held quote for a prompt whose typed text is `typed`. `None` for a slash command
    /// (`quote::is_slash_command`; a path that starts with `/` is text): the agent reads a command
    /// at the head of the prompt, and a block there would make it a message. The command goes as
    /// it is typed and the quote stays held for the next prompt.
    fn quote_for(&self, typed: &str) -> Option<&str> {
        if quote::is_slash_command(typed) {
            None
        } else {
            self.quote_text()
        }
    }

    fn can_send(&self) -> bool {
        // F-CHAT-05: an unresolved permission/plan question must block Send
        // in its own right, not merely ride along with `streaming` (a
        // permission request always arrives mid-turn today, so the two
        // happen to coincide, but the check must name its real reason —
        // future non-streaming question types must not slip through). The
        // offline check is the same rule applied to the other half of the
        // same contract row: the reference disables Send while disconnected
        // too, it just never needed a separate flag for it because
        // `.disabled(!canInteract)` covers the whole editor at once.
        self.accepts_sends()
            && (!self.draft.trim().is_empty()
                || !self.attachments.is_empty()
                || self.quote_text().is_some())
    }

    /// Whether the row at `index` has text in the transcript's copy: the error row a limit card
    /// covers is not drawn, so it adds nothing to what a drag or Select All copies.
    fn is_copied(&self, index: usize) -> bool {
        self.limit_card_role(index) != Some(LimitCardRole::Covered)
    }

    fn transcript_entry_ranges(&self) -> Vec<Range<usize>> {
        let last = (0..self.entries.len())
            .rev()
            .find(|&index| self.is_copied(index));
        let mut offset = 0;
        self.entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                if !self.is_copied(index) {
                    return offset..offset;
                }
                // A reply's length is read off its parsed text: no walk, no copy, per frame.
                let length = match entry {
                    Entry::Assistant { document, .. } => document.text.text.len(),
                    // The block's text is worked out when its output changes, not per frame.
                    Entry::Shell(block) => block.plain_len(),
                    _ => entry.plain_text().len(),
                };
                let range = offset..offset + length;
                offset += length;
                if Some(index) != last {
                    offset += 2;
                }
                range
            })
            .collect()
    }

    fn transcript_text(&self) -> String {
        self.entries
            .iter()
            .enumerate()
            .filter(|(index, _)| self.is_copied(*index))
            .map(|(_, entry)| entry.plain_text())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Converts rendered entries into the durable format, retaining only
    /// turns closed by a footer. A partially streamed tail is deliberately
    /// omitted so a relaunch never presents an unfinished answer as settled.
    /// A card in `held` is one whose background task still runs: it is stored
    /// as its launch left it, Completed, because nothing restored would ever
    /// end it (the live card keeps its own status until the task ends).
    ///
    /// What follows the last footer is saved as far as the user's shell blocks go (spec 5.6
    /// Grouping): every finished block run since is kept as a group of its own, whatever stands
    /// between them (an error row, a notice, the rows of a turn that died). Only a turn still in
    /// flight (`turn_in_flight`) holds its blocks back: those that sit behind its user row are
    /// saved with the turn, at its footer.
    fn transcript_from_entries(
        tab_id: &str,
        entries: &[Entry],
        held: &[&str],
        turn_in_flight: bool,
    ) -> ChatTranscript {
        let mut turns = Vec::new();
        let mut current = Vec::new();
        for entry in entries {
            if let Some(mut entry) = persisted_entry(entry) {
                if let ChatEntry::ToolCall { id, status, .. } = &mut entry {
                    if held.contains(&id.as_str()) && !is_terminal_tool_status(status) {
                        *status = "Completed".into();
                    }
                }
                let is_footer = matches!(entry, ChatEntry::TurnFooter { .. });
                current.push(entry);
                if is_footer {
                    turns.push(ChatTurn { entries: current });
                    current = Vec::new();
                }
            }
        }
        // `current` is what follows the last footer: a turn that never closed is dropped, and the
        // blocks are kept. A block that still runs is not in it yet.
        let scanned = if turn_in_flight {
            // The in-flight turn starts at its user row (the last one: an earlier one belongs to a
            // turn that died), or, for a turn the CLI began on its own, at its first entry.
            current
                .iter()
                .rposition(|entry| matches!(entry, ChatEntry::UserMessage { .. }))
                .or_else(|| current.iter().position(belongs_to_a_turn))
                .unwrap_or(current.len())
        } else {
            current.len()
        };
        // One row of its own for each block: a group is kept or dropped whole when the store is over
        // its cap, so the blocks of a long session are never lost together.
        for block in current
            .drain(..scanned)
            .filter(|entry| matches!(entry, ChatEntry::Notice { shell: Some(_), .. }))
        {
            turns.push(ChatTurn {
                entries: vec![block],
            });
        }
        ChatTranscript {
            tab_id: tab_id.to_string(),
            turns,
        }
    }

    /// The cards whose background task has not ended.
    fn held_card_ids(&self) -> Vec<&str> {
        self.background_cards.values().map(String::as_str).collect()
    }

    /// Returns the settled transcript for callers that need to inspect the
    /// persistence seam without exposing the internal Entry model.
    pub fn persisted_transcript(&self) -> Option<ChatTranscript> {
        let persistence = self.persistence.as_ref()?;
        let held = self.held_card_ids();
        let transcript = Self::transcript_from_entries(
            &persistence.tab_id,
            &self.entries,
            &held,
            self.streaming,
        );
        (!transcript.turns.is_empty()).then_some(transcript)
    }

    /// The composer's current unsent draft text — F-CORE-WSP-08's
    /// persistence seam. Read live at session-save time (mirrors how a
    /// terminal pane's scrollback is captured fresh from the live view
    /// rather than tracked incrementally) and pushed back through
    /// [`Self::control_compose`] on restore.
    pub fn draft_text(&self) -> String {
        self.draft.to_string()
    }

    /// The prompts ↑ walks through, newest first. Read live at save time
    /// like [`Self::draft_text`] and pushed back through
    /// [`Self::restore_prompt_history`].
    pub fn prompt_history(&self) -> Vec<PromptRecord> {
        self.prompt_history.clone()
    }

    /// Puts a saved history back. An empty one changes nothing, so a chat
    /// saved before the history existed keeps the one its transcript seeded.
    pub fn restore_prompt_history(&mut self, records: Vec<PromptRecord>) {
        if records.is_empty() {
            return;
        }
        // Oldest first into `remember`, which keeps the cap and the order.
        let mut history = Vec::new();
        for record in records.into_iter().rev() {
            prompt_history::remember(&mut history, normalized_record(record));
        }
        self.prompt_history = history;
        self.recall_at = None;
    }

    /// The agent-side session this tab continues: the one it was restored
    /// with, then the one the agent names. Read live at session-save time,
    /// the same pattern as [`Self::draft_text`].
    pub fn agent_session_id(&self) -> Option<String> {
        self.agent_session_id.clone()
    }

    /// Points this chat's relaunches (Retry, Restart agent) at the session
    /// it holds now: `session_id`, or a fresh session when a refused resume
    /// has not named its replacement yet. They reuse `agent_launch`, whose
    /// `--resume` of the id the tab was restored with would be refused all
    /// over again. A chat that did not continue a stored session keeps
    /// starting fresh.
    fn continue_on_relaunch(&mut self, session_id: Option<&str>) {
        if self.continues_agent_session
            && let Some(LaunchSpec::Claude(launch)) = &mut self.agent_launch
        {
            launch.resume = session_id.map(str::to_string);
        }
    }

    /// Clears a stale agent session id from this tab's own row at once — a
    /// hook write, like the workspace's save on [`ChatEvent::SessionIdentified`],
    /// never batched with the tab-strip save. Only clearing writes from
    /// here (a refused resume, a new conversation): a newly identified id
    /// goes through the event so the workspace stays the one place saves
    /// originate.
    fn persist_agent_session_id(&self, session_id: Option<&str>) {
        let Some(persistence) = self.persistence.as_ref() else {
            return;
        };
        let database = match AppDatabase::open(&persistence.database_path) {
            Ok(database) => database,
            Err(error) => {
                eprintln!(
                    "[chat] failed to open transcript database {}: {error}",
                    persistence.database_path.display()
                );
                return;
            }
        };
        let mut tabs = match database.tabs_of_worktree(&persistence.worktree_id) {
            Ok(tabs) => tabs,
            Err(error) => {
                eprintln!("[chat] failed to read tabs for session save: {error}");
                return;
            }
        };
        let Some(tab) = tabs.iter_mut().find(|tab| tab.id == persistence.tab_id) else {
            return;
        };
        tab.agent_session_id = session_id.map(str::to_string);
        if let Err(error) = database.save_tabs(&persistence.worktree_id, &tabs) {
            eprintln!("[chat] failed to save agent session id: {error}");
        }
    }

    /// Replaces the visible composer's plain-text draft through the control
    /// socket route. Attachments deliberately remain a pointer-only concern.
    pub fn control_compose(&mut self, text: &str, cx: &mut Context<Self>) {
        self.accepted_mentions.clear();
        self.recall_at = None;
        self.attachments.clear();
        self.reset_composer_popups();
        self.set_composer_text(text.to_string(), cx);
        cx.notify();
    }

    /// Adds text to the end of the visible composer's draft, keeping
    /// mentions, attachments and everything already typed — the route a code
    /// snippet takes, where [`Self::control_compose`] would discard a
    /// half-written prompt. The two are separated by a blank line unless the
    /// draft already ends in one.
    pub fn control_append(&mut self, text: &str, cx: &mut Context<Self>) {
        let draft = self.draft_text();
        let combined = if draft.is_empty() || draft.ends_with("\n\n") {
            format!("{draft}{text}")
        } else if draft.ends_with('\n') {
            format!("{draft}\n{text}")
        } else {
            format!("{draft}\n\n{text}")
        };
        self.set_composer_text(combined, cx);
        cx.notify();
    }

    /// Sends exactly as the rendered Send control does, after replacing the
    /// visible composer with the socket request's text.
    pub fn control_send(&mut self, text: &str, cx: &mut Context<Self>) {
        self.control_compose(text, cx);
        self.send(cx);
    }

    /// Sends `text` as a turn once the agent is connected and idle, the same
    /// as a typed send. While the agent is still starting it is held in
    /// `pending_send` and goes out when the connection comes up. If the
    /// connection already failed, or the chat is not connecting at all, there
    /// is nothing to wait for: the text goes to the composer so it is not lost.
    pub fn send_when_ready(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.trim().is_empty() {
            return;
        }
        if self.accepts_sends() {
            // Straight to the turn, not through the composer: the user may be
            // typing in it, and that draft must survive the message.
            self.submit_turn(text.to_string(), Vec::new(), Vec::new(), cx);
        } else if self.connecting {
            self.pending_send = Some(text.to_string());
        } else if self.client.is_some() && self.streaming {
            // A turn is running: queue it like a Send during a turn, so it
            // goes out when that turn ends.
            self.queue.push_back(text.to_string());
            cx.notify();
        } else {
            self.restore_held_text(text, cx);
        }
    }

    /// Puts a message that could not be sent back in the composer. Whatever
    /// the user has typed stays, below the message. A quote at the head of the
    /// message goes back to the composer's quote card, unless the composer holds
    /// one already: that one stays, and the message keeps its block in the field,
    /// so neither is lost.
    fn restore_held_text(&mut self, held: &str, cx: &mut Context<Self>) {
        let typed = self.draft_text();
        let (quote, held) = if self.quote_text().is_none() {
            quote::split_quote(held)
        } else {
            (None, held)
        };
        // A message that was a quote alone has nothing to put above what was typed.
        let text = if held.is_empty() {
            typed
        } else if typed.trim().is_empty() {
            held.to_string()
        } else {
            format!("{held}\n\n{typed}")
        };
        if let Some(text) = quote {
            self.quote = Some(quote::Quote {
                author: quote::READ_BACK_AUTHOR.to_string(),
                text,
            });
        }
        self.set_composer_text(text, cx);
        cx.notify();
    }

    /// Resolves a rendered permission option by its protocol id and sends the
    /// answer through the same path used by the card's buttons.
    pub fn control_permission(
        &mut self,
        request_id: u64,
        option_id: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let option = self.entries.iter().rev().find_map(|entry| match entry {
            Entry::Permission {
                request_id: id,
                options,
                ..
            } if *id == request_id => options
                .iter()
                .find(|option| option.id == option_id)
                .cloned(),
            Entry::Plan {
                approval: Some(approval),
                ..
            } if approval.request_id == request_id => approval
                .options
                .iter()
                .find(|option| option.id == option_id)
                .cloned(),
            _ => None,
        });
        let Some(option) = option else {
            return Err(format!("unknown chat permission option: {option_id}"));
        };
        // Only a click approves a widget's call; the control surface can only reject it.
        if request_id >= WIDGET_ASK_BASE && !option.is_rejection {
            return Err("a widget's card is approved only by a click".to_owned());
        }
        self.respond_permission(request_id, &option, cx);
        Ok(())
    }

    /// Stops the rendered turn. It is intentionally a no-op while idle,
    /// matching the visible Stop affordance.
    pub fn control_stop(&mut self, cx: &mut Context<Self>) {
        self.cancel_turn(cx);
    }

    /// What the native Claude transport reported of this chat's turns.
    pub fn trace(&self) -> &TraceStore {
        &self.trace
    }

    /// A trace turn just opened for the prompt this chat sent: it takes the
    /// prompt's first line as its title, and remembers which user message it
    /// answers, as that message's place among the transcript's user messages
    /// (the turn rail's tick). Read now rather than when revealing, because
    /// now the message is the latest one whatever the transcript held before
    /// the trace began, and a chat restored from disk holds turns the trace
    /// never saw.
    fn adopt_trace_turn(&mut self) {
        let Some(turn) = self.trace.latest().map(trace::Turn::index) else {
            return;
        };
        let mut prompts = self.entries.iter().filter_map(|entry| match entry {
            Entry::User { text, .. } => Some(text.as_str()),
            _ => None,
        });
        let Some(latest) = prompts.next_back() else {
            return;
        };
        let latest = latest.to_string();
        let place = prompts.count();
        self.trace.set_latest_title(&latest);
        self.trace_users.insert(turn, place);
        // The store lets go of its oldest turn past its cap; so does this.
        let oldest = *self.trace.turn_indices().start();
        self.trace_users.retain(|turn, _| *turn >= oldest);
    }

    /// The transport died, or a deadline ran out, with no `result` to end the
    /// turn: it ends failed, for the reason the transcript states.
    fn fail_trace_turn(&mut self, reason: &str, cx: &mut Context<Self>) {
        if !self.trace.has_open_turn() {
            return;
        }
        self.trace.fail_open_turn(reason, std::time::Instant::now());
        cx.emit(ChatEvent::TraceChanged);
    }

    /// The transcript row of the user message trace turn `turn` answers.
    /// Falls back to the latest message when the chat no longer holds it,
    /// as after the transcript was replaced.
    fn user_entry_of_trace_turn(&self, turn: usize) -> Option<usize> {
        let users: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| matches!(entry, Entry::User { .. }))
            .map(|(index, _)| index)
            .collect();
        self.trace_users
            .get(&turn)
            .and_then(|place| users.get(*place))
            .or(users.last())
            .copied()
    }

    /// The transcript row `target` names, if the transcript has one.
    fn entry_of_reveal_target(&self, target: &RevealTarget) -> Option<usize> {
        match target {
            RevealTarget::ToolRow(id) => self
                .entries
                .iter()
                .rposition(|entry| {
                    matches!(
                        entry,
                        Entry::ToolCall { id: row, .. } | Entry::SubagentTask { id: row, .. }
                            if row == id
                    )
                })
                // The transcript nests some main-thread calls in the task
                // card of the subagent running beside them.
                .or_else(|| self.nested_tool_call_position(id).map(|(task, _)| task)),
            // A request id can come round again in a later process, so the
            // latest card with it is the one asked.
            RevealTarget::Permission(request_id) => self.entries.iter().rposition(|entry| {
                matches!(entry, Entry::Permission { request_id: id, .. } if id == request_id)
            }),
            RevealTarget::UserMessage => None,
        }
    }

    /// Scrolls the transcript to the entry a span of trace turn `turn`
    /// belongs to, and stops following the tail. A span the transcript has no
    /// row for reaches the turn's user message, and a transcript with no
    /// message for it, its last row: a reveal always lands somewhere.
    pub fn reveal_span(&mut self, turn: usize, span: &str, cx: &mut Context<Self>) {
        let target = self
            .trace
            .turn(turn)
            .map_or(RevealTarget::UserMessage, |turn| turn.reveal_target(span));
        let entry = self
            .entry_of_reveal_target(&target)
            .or_else(|| self.user_entry_of_trace_turn(turn))
            .or_else(|| self.entries.len().checked_sub(1));
        if let Some(entry) = entry {
            self.reveal_entry(entry, cx);
        }
    }

    /// Scrolls the transcript to the permission request `request_id`. When
    /// the transcript holds no card for it, to the latest turn's user
    /// message: a wait is asked in the turn that is running.
    pub fn reveal_wait(&mut self, request_id: u64, cx: &mut Context<Self>) {
        let latest = self.trace.latest().map_or(0, trace::Turn::index);
        let entry = self
            .entry_of_reveal_target(&RevealTarget::Permission(request_id))
            .or_else(|| self.user_entry_of_trace_turn(latest))
            .or_else(|| self.entries.len().checked_sub(1));
        if let Some(entry) = entry {
            self.reveal_entry(entry, cx);
        }
    }

    /// Scrolls the transcript list to `index` and leaves the tail: the list
    /// would otherwise take the reader straight back down on the next line.
    /// A row inside a turn the reader folded away is zero-height, so that
    /// turn opens first.
    fn reveal_entry(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(last) = self.entries.len().checked_sub(1) else {
            return;
        };
        // A run of tool calls is one box, drawn at the run's last entry; the
        // rest of its rows are empty. A call hidden in a collapsed fold of
        // the box stays there: the box is what the transcript draws for it.
        let index = index.min(last);
        let index = tool_call_run_bounds_inclusive(&self.entries, index)
            .map_or(index, |(_, end)| end);
        let folded_footer = segment_turns(&self.entries)
            .into_iter()
            .find(|turn| turn.start <= index && index <= turn.end)
            .and_then(|turn| turn.footer)
            .filter(|footer| self.folded_turns.contains(footer));
        if let Some(footer) = folded_footer {
            self.toggle_turn_folded(footer, cx);
        }
        self.list_state.scroll_to(gpui::ListOffset {
            item_ix: index,
            offset_in_item: px(0.0),
        });
        cx.notify();
    }

    /// Produces the control API's read model from the entity that owns the
    /// composer and transcript on screen.
    pub fn control_snapshot(&self) -> ChatControlSnapshot {
        let status = if self.streaming {
            "streaming"
        } else if self.connecting {
            "connecting"
        } else if self.has_completed_turn {
            "completed"
        } else {
            "idle"
        };
        // What each row draws as actions, decided once for the whole readout.
        #[cfg(debug_assertions)]
        let (actions_frame, turn_roles) = (
            self.actions_frame(),
            turn_row_roles(&self.entries, &self.folded_turns),
        );
        ChatControlSnapshot {
            status: status.to_string(),
            composer_text: self.draft.to_string(),
            queued_text: self.queue.front().cloned().unwrap_or_default(),
            queued: self.queue.iter().cloned().collect(),
            queue_held: self.queue_held,
            queue_held_line: self.queue_held_line(),
            transcript: self
                .entries
                .iter()
                .enumerate()
                .map(|(index, entry)| {
                    #[allow(unused_mut)]
                    let mut row = control_entry_row(entry);
                    #[cfg(debug_assertions)]
                    self.error_columns(index, &mut row);
                    #[cfg(debug_assertions)]
                    self.limit_card_columns(index, &mut row);
                    #[cfg(debug_assertions)]
                    self.reveal_columns(index, &mut row);
                    #[cfg(debug_assertions)]
                    self.action_columns(index, &actions_frame, &turn_roles, &mut row);
                    #[cfg(debug_assertions)]
                    entry_time_columns(entry, &mut row);
                    // A user row's `name`: the one its header draws.
                    #[cfg(debug_assertions)]
                    {
                        if matches!(entry, Entry::User { .. }) {
                            row.insert("name".into(), self.user_display_name().to_owned());
                        }
                    }
                    #[cfg(not(debug_assertions))]
                    let _ = index;
                    row
                })
                .collect(),
            session_panel: self.session_panel_snapshot(),
            composer: self.composer_snapshot(),
            first_visible_entry: self.list_state.logical_scroll_top().item_ix,
            last_visible_entry: self.last_visible_entry(),
            transcript_links: transcript_link_rows(&self.transcript_links.borrow()),
            #[cfg(debug_assertions)]
            transcript_text: self.transcript_text(),
            #[cfg(debug_assertions)]
            transcript_text_rows: transcript_text_row_boxes(&self.transcript_links.borrow()),
            #[cfg(debug_assertions)]
            day_separators: self.day_separator_rows(),
            #[cfg(debug_assertions)]
            continue_action: self.continue_action_now().wire().to_string(),
            #[cfg(debug_assertions)]
            continue_row: self.continue_row(),
            #[cfg(debug_assertions)]
            composer_quote: self.quote.as_ref().map(|quote| quote.text.clone()),
            #[cfg(debug_assertions)]
            composer_quote_bounds: self
                .action_bounds
                .borrow()
                .get(&(message_actions::COMPOSER_QUOTE, "composerQuote"))
                .copied(),
            #[cfg(debug_assertions)]
            jump_fresh: self.jump_drawn.get(),
            #[cfg(debug_assertions)]
            tail_following: self.list_state.is_following_tail(),
            #[cfg(debug_assertions)]
            name_read: self.name_read,
            effort: self
                .effort
                .as_ref()
                .and_then(|effort| effort.current_value.clone()),
            session_state: self
                .cli_state
                .map(|state| state.as_str().to_string())
                .unwrap_or_default(),
            background_tasks: self.background_tasks_json(),
            task_output_retired: self.background.output_retired(),
            agent_title: self.agent_title_json(),
            question_dock: self.question_dock_json(),
            status_line: self.status_line.snapshot(),
            mcp_widgets: self.widget_rows(),
        }
    }

    /// What the debug control verb does to the effort list, through the same controller steps a
    /// press takes but without needing the chip or a row to be drawn. `Open` works with or
    /// without a drawn chip and is refused only when the session offers no effort. `Close` never
    /// fails. `Choose` works with the list closed, and is refused only for a level the session
    /// does not offer.
    pub fn effort_act(
        &mut self,
        action: EffortListAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match action {
            EffortListAction::Open => {
                if !self.effort_picker_open {
                    self.toggle_effort_picker(window, cx);
                }
                if !self.effort_picker_open {
                    return Err("the session offers no effort".to_string());
                }
            }
            EffortListAction::Close => {
                if self.effort_picker_open {
                    self.cancel(&Cancel, window, cx);
                }
            }
            EffortListAction::Choose(value) => {
                let offered = self.effort.as_ref().is_some_and(|effort| {
                    effort.choices.iter().any(|choice| choice.value == value)
                });
                if !offered {
                    return Err(format!("the session does not offer effort {value}"));
                }
                self.choose_picker_row(controls::PickerRow::Effort(value), window, cx);
            }
        }
        Ok(())
    }

    /// What the debug control verb does to the transcript: what the wheel and a turn's fold row
    /// do, without needing a pointer. A turn that is not closed, or has nothing to fold, is
    /// refused.
    pub fn transcript_act(
        &mut self,
        action: TranscriptAction,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match action {
            TranscriptAction::ScrollBy(pixels) => {
                if !pixels.is_finite() {
                    return Err("pixels is not a number".to_string());
                }
                // gpui's `scroll_by` stops at the first row the list has measured: a row that was
                // never drawn has no height yet, and a restored chat has only its last rows
                // measured, so a scroll up past them would end on the first of them. A scroll that
                // asks for more than the measured rows hold above the view goes to the very top.
                let above = -f32::from(self.list_state.scroll_px_offset_for_scrollbar().y);
                if pixels < 0.0 && -pixels >= above {
                    self.list_state.scroll_to(gpui::ListOffset::default());
                } else {
                    self.list_state.scroll_by(px(pixels));
                }
                cx.notify();
            }
            TranscriptAction::ToggleTurn(turn) => {
                let turns = segment_turns(&self.entries);
                let foldable = turns
                    .iter()
                    .position(|segment| segment.footer == Some(turn))
                    .is_some_and(|position| turn_is_foldable(&turns, position));
                if !foldable {
                    return Err("no closed turn has that footer".to_string());
                }
                self.toggle_turn_folded(turn, cx);
            }
            TranscriptAction::Retry(entry) => {
                // The limit card owns its row and the error row it covers: a press there is its
                // Try again, which waits for the limit to lift.
                let entry = match self.limit_card_retry(entry, chrono::Local::now()) {
                    Some(Ok(failed_row)) => failed_row,
                    Some(Err(why)) => {
                        return Err(format!("surface.chat.transcript retry: {why}"));
                    }
                    None => entry,
                };
                // The socket answers what happened: a click that `retry` would ignore is an
                // error here, not a success.
                let refusal = match self.retry_action_at(entry) {
                    None => Some("entry has no Retry"),
                    Some(action) => self.retry_refusal(action),
                };
                if let Some(why) = refusal {
                    return Err(format!("surface.chat.transcript retry: {why}"));
                }
                self.retry(entry, cx);
            }
            TranscriptAction::ToggleShell(entry) => {
                if !matches!(self.entries.get(entry), Some(Entry::Shell(_))) {
                    return Err("surface.chat.transcript toggleShell: entry is not a shell block"
                        .to_string());
                }
                if !self.toggle_shell(entry, cx) {
                    return Err(
                        "surface.chat.transcript toggleShell: the block has no Show all or Show less"
                            .to_string(),
                    );
                }
            }
            TranscriptAction::Continue => {
                if self.continue_action_now() == retry::RetryAction::None {
                    return Err(format!(
                        "surface.chat.transcript continue: {}",
                        self.continue_refusal()
                    ));
                }
                // The same row the readout reads: a button the user cannot see is not pressed.
                if !self.continue_drawn() {
                    return Err("surface.chat.transcript continue: the turn is folded".to_string());
                }
                self.continue_turn(cx);
            }
            TranscriptAction::Copy(entry) => {
                self.require_message_row("copy", entry)?;
                // What Ely's Copy writes when pressed, from the text it was given.
                let text = self.message_text(entry).unwrap_or_default().to_string();
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            TranscriptAction::Quote(entry) => {
                self.require_message_row("quote", entry)?;
                self.quote_message(entry, cx);
            }
            TranscriptAction::QuoteSelection => {
                // The menu's own rule: a verb that quotes what the menu would not offer is a lie.
                if !self.quote_selection_available() {
                    return Err("surface.chat.transcript quoteSelection: nothing is selected \
                         within one entry"
                        .to_string());
                }
                self.quote_selection(cx);
            }
        }
        Ok(())
    }

    /// The last transcript row the list drew: the last one from the top row down that the
    /// list measured and that starts above the viewport's bottom edge. A list that was never
    /// laid out measured nothing, so it has drawn only the row at its top.
    fn last_visible_entry(&self) -> usize {
        let first = self.list_state.logical_scroll_top().item_ix;
        let bottom = self.list_state.viewport_bounds().bottom();
        let mut last = first;
        for row in first..self.entries.len() {
            match self.list_state.bounds_for_item(row) {
                Some(bounds) if bounds.top() < bottom => last = row,
                _ => break,
            }
        }
        last
    }

    /// A stored entry as the transcript shows it: an assistant response
    /// comes back with the files it names marked as links, since its
    /// Markdown source is kept. (`restore_transcript` does not do this: its
    /// one flattened entry mixes user, thought and tool text, spec §2.)
    fn restore_entry(&mut self, entry: ChatEntry) -> Entry {
        if matches!(entry, ChatEntry::AssistantMessage { .. }) {
            self.file_link_memo.clear();
        }
        let cwd = &self.agent_cwd;
        let memo = &mut self.file_link_memo;
        restored_entry_with(entry, |text| parse_linked_markdown(text, cwd, memo))
    }

    fn restore_persisted_transcript(&mut self) {
        let Some(persistence) = self.persistence.as_ref() else {
            return;
        };
        let database = match AppDatabase::open(&persistence.database_path) {
            Ok(database) => database,
            Err(error) => {
                eprintln!(
                    "[chat] failed to open transcript database {}: {error}",
                    persistence.database_path.display()
                );
                return;
            }
        };
        let transcript = match database.load_chat_transcript(&persistence.tab_id) {
            Ok(Some(transcript)) => transcript,
            Ok(None) => return,
            Err(error) => {
                eprintln!("[chat] failed to load transcript: {error}");
                return;
            }
        };
        for turn in transcript.turns {
            for entry in turn.entries {
                let entry = self.restore_entry(entry);
                self.push_entry(entry);
            }
        }
        self.has_completed_turn = holds_a_turn(&self.entries);
        self.seed_prompt_history();
    }

    /// F-CHAT-34: toggles the Chat History popover, loading every persisted
    /// session in this tab's worktree from the durable database on open.
    /// A tab with no persistence (never launched with a database/tab_id, or
    /// the DB failed to open) still opens the popover so F-CHAT-35's "No
    /// past chats" empty state is reachable rather than the control
    /// silently doing nothing.
    fn toggle_chat_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overflow_open = false;
        self.history_open = !self.history_open;
        self.history_delete_confirm = None;
        if self.history_open {
            self.history_sessions = self.load_chat_history();
            let focus = self.history_focus.clone();
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn load_chat_history(&self) -> Vec<ChatSessionSummary> {
        let Some(persistence) = self.persistence.as_ref() else {
            return Vec::new();
        };
        let database = match AppDatabase::open(&persistence.database_path) {
            Ok(database) => database,
            Err(error) => {
                eprintln!(
                    "[chat] failed to open transcript database {}: {error}",
                    persistence.database_path.display()
                );
                return Vec::new();
            }
        };
        match database.chat_sessions(&persistence.worktree_id) {
            Ok(sessions) => sessions,
            Err(error) => {
                eprintln!("[chat] failed to list chat sessions: {error}");
                Vec::new()
            }
        }
    }

    /// Opens a past session into this tab: loads its transcript from the
    /// database, replaces the live entries with it, and repoints this tab's
    /// own persistence at the opened session so a new turn appends there
    /// rather than silently writing back into the tab the popover was
    /// opened from.
    fn open_chat_history_session(&mut self, tab_id: String, cx: &mut Context<Self>) {
        let Some(persistence) = self.persistence.as_mut() else {
            return;
        };
        let database = match AppDatabase::open(&persistence.database_path) {
            Ok(database) => database,
            Err(error) => {
                eprintln!(
                    "[chat] failed to open transcript database {}: {error}",
                    persistence.database_path.display()
                );
                return;
            }
        };
        let transcript = match database.load_chat_transcript(&tab_id) {
            Ok(Some(transcript)) => transcript,
            Ok(None) => return,
            Err(error) => {
                eprintln!("[chat] failed to load transcript: {error}");
                return;
            }
        };
        persistence.tab_id = tab_id;
        self.transcript_generation = self.transcript_generation.wrapping_add(1);
        let old_count = self.entries.len();
        // The widgets go, and their asks are denied, before the cards are cleared with the rest.
        self.close_widgets(cx);
        // A command's block goes with the entries, and so does the command behind it: nothing
        // would be left to stop it.
        self.kill_shell_runs();
        self.entries.clear();
        self.left_tail_at = None;
        self.limit_card = None;
        self.reveal = None;
        self.transcript_selection = None;
        self.turn_message_ids.clear();
        // F-CHAT-22: `folded_turns` is keyed by entry index, so anything
        // that renumbers entries must drop it rather than let a key point at
        // whatever slid into its place.
        self.folded_turns.clear();
        // The turns the trace holds answer messages of the transcript that
        // was just dropped, so there is nothing left for them to reveal.
        self.trace = TraceStore::default();
        self.trace_users.clear();
        cx.emit(ChatEvent::TraceChanged);
        self.thought_scroll.clear();
        self.tool_output_scroll.clear();
        // The list has a row per entry: let go of the old rows before the
        // restored ones are pushed in.
        self.list_state.splice(0..old_count, 0);
        for turn in transcript.turns {
            for entry in turn.entries {
                let entry = self.restore_entry(entry);
                self.push_entry(entry);
            }
        }
        self.has_completed_turn = holds_a_turn(&self.entries);
        // A past session's transcript is a restored one: it has no Continue, and the message held
        // for quoting belonged to the one that went.
        self.continue_reason = None;
        self.quote = None;
        self.composer_focus_wanted = false;
        self.history_open = false;
        cx.notify();
    }

    /// F-CHAT-34's delete-with-confirmation half: the first click arms
    /// `history_delete_confirm`; a second click on the same row's Confirm
    /// control actually removes the transcript and drops it from the
    /// visible list.
    fn request_delete_chat_session(&mut self, tab_id: String, cx: &mut Context<Self>) {
        self.history_delete_confirm = Some(tab_id);
        cx.notify();
    }

    fn confirm_delete_chat_session(&mut self, tab_id: String, cx: &mut Context<Self>) {
        self.history_delete_confirm = None;
        let Some(persistence) = self.persistence.as_ref() else {
            return;
        };
        let database = match AppDatabase::open(&persistence.database_path) {
            Ok(database) => database,
            Err(error) => {
                eprintln!(
                    "[chat] failed to open transcript database {}: {error}",
                    persistence.database_path.display()
                );
                return;
            }
        };
        if let Err(error) = database.delete_chat_session(&tab_id) {
            eprintln!("[chat] failed to delete chat session: {error}");
            return;
        }
        self.history_sessions
            .retain(|session| session.tab_id != tab_id);
        cx.notify();
    }

    fn cancel_delete_chat_session(&mut self, cx: &mut Context<Self>) {
        self.history_delete_confirm = None;
        cx.notify();
    }

    fn persist_settled_transcript(&self) {
        let Some(persistence) = self.persistence.as_ref() else {
            return;
        };
        let database = match AppDatabase::open(&persistence.database_path) {
            Ok(database) => database,
            Err(error) => {
                eprintln!("[chat] failed to open transcript database: {error}");
                return;
            }
        };
        let held = self.held_card_ids();
        let transcript = Self::transcript_from_entries(
            &persistence.tab_id,
            &self.entries,
            &held,
            self.streaming,
        );
        if let Err(error) = database.save_chat_transcript(&transcript) {
            eprintln!("[chat] failed to save transcript: {error}");
        }
    }

    fn clear_persisted_transcript(&self) {
        let Some(persistence) = self.persistence.as_ref() else {
            return;
        };
        let Ok(database) = AppDatabase::open(&persistence.database_path) else {
            return;
        };
        let empty = ChatTranscript {
            tab_id: persistence.tab_id.clone(),
            turns: Vec::new(),
        };
        if let Err(error) = database.save_chat_transcript(&empty) {
            eprintln!("[chat] failed to clear transcript: {error}");
        }
    }

    /// Returns the plain transcript retained by the shell when a chat tab is
    /// closed. The shell persists the opaque string, not ACP implementation
    /// details, so a later Resume Chat action can reconstruct visible history
    /// even when the original transport is gone.
    pub fn transcript_for_resume(&self) -> String {
        self.transcript_text()
    }

    /// The first thing the user actually asked, for naming the session.
    ///
    /// Read from the entries rather than parsed out of `transcript_text`,
    /// because the transcript is prose: "the first line" is the agent's
    /// words, or a tool call, depending on where the session was cut.
    ///
    /// The entries are the reliable source across both restore paths, but
    /// not an identical one. A chat reloaded from the database keeps its
    /// real user turns (`restored_entry` maps `ChatEntry::UserMessage` back
    /// to `Entry::User`), so this finds the original prompt. A chat brought
    /// back through `restore_transcript` -- flat retained text, no structure
    /// -- becomes a single *assistant* entry, and this correctly returns
    /// `None` rather than offering the agent's words as the user's.
    pub fn first_user_prompt(&self) -> Option<String> {
        self.entries.iter().find_map(|entry| match entry {
            // A prompt that opens with a quote is named by what was typed after it, or by the
            // quote when nothing was.
            Entry::User { text, .. } if !text.trim().is_empty() => {
                let (quoted, rest) = quote::split_quote(text);
                match quoted {
                    Some(quoted) if rest.trim().is_empty() => Some(quoted),
                    _ => Some(rest.to_string()),
                }
            }
            _ => None,
        })
    }

    /// Restores retained transcript text into a fresh chat surface. It is
    /// intentionally rendered as one historical assistant entry: preserving
    /// the exact visible transcript is more important than pretending the
    /// ACP event boundaries survived after the session was retained.
    pub fn restore_transcript(&mut self, transcript: &str, cx: &mut Context<Self>) {
        self.transcript_generation = self.transcript_generation.wrapping_add(1);
        if transcript.is_empty() {
            return;
        }
        self.push_entry(Entry::Assistant {
            text: transcript.to_string(),
            // Not linked: this flattened text mixes user, thought and tool text (spec §2).
            document: parse_chat_markdown(transcript),
            stream: None,
            meta: ReplyMeta::default(),
        });
        self.has_completed_turn = true;
        cx.notify();
    }

    fn selected_transcript_text(&self) -> Option<String> {
        let made = self.transcript_selection.as_ref()?;
        if made.is_empty() {
            return None;
        }
        let copied = match self.copy_from_live_reply(made) {
            // A drag that ends in the reply being revealed copies what is on the screen.
            Some(on_screen) => on_screen,
            None => self.transcript_text().get(made.range())?.to_owned(),
        };
        (!copied.is_empty()).then_some(copied)
    }

    fn copy_transcript(&mut self, _: &CopyTranscript, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(selected) = self.selected_transcript_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(selected));
        }
    }

    fn request_edit_revert(&mut self, entry: usize, path: PathBuf, cx: &mut Context<Self>) {
        let state = self.edit_summaries.entry(entry).or_default();
        state.confirming_path = Some(path);
        state.revert_error = None;
        cx.notify();
    }

    fn cancel_edit_revert(&mut self, entry: usize, cx: &mut Context<Self>) {
        if let Some(state) = self.edit_summaries.get_mut(&entry) {
            state.confirming_path = None;
        }
        cx.notify();
    }

    fn confirm_edit_revert(&mut self, entry: usize, path: PathBuf, cx: &mut Context<Self>) {
        let state = self.edit_summaries.entry(entry).or_default();
        state.confirming_path = None;
        state.revert_error = None;
        state.reverting_path = Some(path.clone());
        let repo = self.agent_cwd.clone();
        let revert_path = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { discard_edited_path(&repo, &revert_path) })
                .await;
            let _ = this.update(cx, |chat, cx| {
                let state = chat.edit_summaries.entry(entry).or_default();
                state.reverting_path = None;
                match result {
                    Ok(()) => state.reverted_paths.push(path),
                    Err(error) => state.revert_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn on_transcript_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.keystroke.modifiers;
        if event.keystroke.key == "c" && (modifiers.control || modifiers.platform) {
            self.copy_transcript(&CopyTranscript, window, cx);
        }
    }

    fn clear_recovered_connection_errors(&mut self) {
        let old_count = self.entries.len();
        let old_ids = std::mem::take(&mut self.turn_message_ids);
        let mut kept_ids = Vec::with_capacity(old_count);
        let mut ids = old_ids.into_iter();
        let mut removed = Vec::new();
        let mut position = 0;
        self.entries.retain(|entry| {
            let index = position;
            position += 1;
            let id = ids.next().unwrap_or(None);
            let keep = !matches!(
                entry,
                Entry::Error {
                    kind: ErrorKind::Connection | ErrorKind::AuthRequired | ErrorKind::Disconnected,
                    ..
                }
            );
            if keep {
                kept_ids.push(id);
            } else {
                removed.push(index);
            }
            keep
        });
        self.turn_message_ids = kept_ids;
        if self.entries.len() != old_count {
            self.limit_card_rows_removed(&removed);
            // The jump count's place is a row number too: rows before it that went move it back.
            self.left_tail_at = jump::shift_place(self.left_tail_at, &removed);
            // The selection's ends name their entries (`TranscriptSelection`), which this renumbers.
            self.transcript_selection = None;
            self.folded_turns.clear();
            self.thought_scroll.clear();
            self.tool_output_scroll.clear();
            self.list_state.splice(0..old_count, self.entries.len());
        }
    }

    fn toggle_model_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context_popover_open = false;
        self.effort_picker_open = false;
        self.model_picker_open = !self.model_picker_open;
        if self.model_picker_open {
            // F-CHAT-16: a fresh search every time the picker opens, same as
            // Swift's `@State private var query` starting blank each time
            // the popover view is recreated.
            self.model_search_field
                .update(cx, |field, cx| field.reset_text("", cx));
            self.picker_query.clear();
            self.start_picker_cursor(cx);
            let focus = self.model_search_field.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        }
        cx.notify();
    }

    fn toggle_context_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.model_picker_open = false;
        self.effort_picker_open = false;
        self.context_popover_open = !self.context_popover_open;
        if self.context_popover_open {
            let focus = self.context_popover_focus.clone();
            window.focus(&focus, cx);
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |window, cx| window.focus(&focus, cx));
            });
        }
        cx.notify();
    }

    fn select_model(&mut self, option: ModelOption, cx: &mut Context<Self>) {
        if let (Some(client), Some(config_id)) = (&self.client, &self.model_config_id) {
            let _ = client.set_model(config_id.clone(), option.id.clone());
        }
        self.selected_model = Some(option.id);
        self.model_picker_open = false;
        // The model's own levels come next, and the chat asks for the one it
        // wants again.
        self.effort_auto_budget = EFFORT_AUTO_REQUESTS;
        cx.notify();
    }

    /// F-CHAT-15: opens the session-mode picker anchored to the status
    /// pill. A no-op when the agent never advertised `modes` — the pill has
    /// no chevron and no click handler in that case (mirrors the model
    /// chip's degrade-to-badge rule, F-CHAT-36).
    fn toggle_mode_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode_catalog.is_none() {
            return;
        }
        self.model_picker_open = false;
        self.context_popover_open = false;
        self.effort_picker_open = false;
        self.mode_picker_open = !self.mode_picker_open;
        if self.mode_picker_open {
            self.start_picker_cursor(cx);
            let focus = self.mode_picker_focus.clone();
            window.focus(&focus, cx);
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |window, cx| window.focus(&focus, cx));
            });
        }
        cx.notify();
    }

    /// Opens the effort list anchored to the effort chip. A no-op when the
    /// session advertised no effort at all — the chip is not drawn in that
    /// case, so nothing can reach this.
    fn toggle_effort_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.effort.is_none() {
            return;
        }
        self.model_picker_open = false;
        self.mode_picker_open = false;
        self.thinking_picker_open = false;
        self.context_popover_open = false;
        self.effort_picker_open = !self.effort_picker_open;
        if self.effort_picker_open {
            self.start_picker_cursor(cx);
            let focus = self.effort_picker_focus.clone();
            window.focus(&focus, cx);
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |window, cx| window.focus(&focus, cx));
            });
        }
        cx.notify();
    }

    /// F-CHAT-15: asks the live agent to switch session mode, then
    /// optimistically reflects the choice as `current_id` so the pill label
    /// updates immediately rather than waiting on the round-trip
    /// `CurrentModeUpdate`/`set_mode` confirmation. Bypass permissions is
    /// asked about first, unless it is already the mode.
    fn select_mode(&mut self, mode: AgentMode, cx: &mut Context<Self>) {
        let current = self
            .mode_catalog
            .as_ref()
            .map(|catalog| catalog.current_id.as_str());
        if mode_cycle::needs_confirmation(&mode.id) && current != Some(BYPASS_PERMISSIONS_MODE) {
            self.ask_before_bypass(mode, cx);
            return;
        }
        self.apply_mode(mode, cx);
    }

    fn apply_mode(&mut self, mode: AgentMode, cx: &mut Context<Self>) {
        if let Some(client) = &self.client {
            // #136: a mode can reach us by either of two wires, and they are
            // not interchangeable. ACP's own session-modes API answers
            // `session/set_mode`; a mode advertised as a `configOptions`
            // select (OpenCode's route, tagged `category: "mode"`) answers
            // `session/set_config_option` and ignores the former — picking
            // the wrong one leaves the picker looking live while changing
            // nothing, which is worse than the bug this fixed.
            match self
                .mode_catalog
                .as_ref()
                .and_then(|catalog| catalog.config_option_id.clone())
            {
                Some(option_id) => {
                    let _ = client.set_config_option(option_id, mode.id.clone());
                }
                None => {
                    let _ = client.set_mode(mode.id.clone());
                }
            }
        }
        if let Some(catalog) = &mut self.mode_catalog {
            catalog.current_id = mode.id;
        }
        self.mode_picker_open = false;
        cx.notify();
    }

    /// #136: whether the mode pill is a control the user can act on. Gated
    /// on the catalog alone, never on `has_completed_turn`: the mode arrives
    /// with `session/new`, before a token is exchanged, and "will this edit
    /// my repo without asking me" is the first question a fresh chat has to
    /// answer — not one it earns by replying once.
    fn mode_selectable(&self) -> bool {
        self.mode_catalog.is_some()
    }

    /// #136's twin for the model selector: offered as soon as the agent has
    /// named models, which `Chat::launch` reads off `ChatClient::model_catalog`
    /// before consuming a single event.
    fn model_control_visible(&self) -> bool {
        !self.available_models.is_empty()
    }

    // --- Slash-command popup (F-CHAT-09) ---

    /// The popup's candidate list: the filter's ranked view, resolved back
    /// to their commands, capped at ten rows like the reference
    /// `slashCandidates`. The filter also ranks substring matches, but the
    /// slash popup's contract is prefix-only, so those are dropped here.
    fn slash_candidates(&self) -> Vec<&AvailableCommandInfo> {
        let Some(query) = slash_token(&self.draft) else {
            return Vec::new();
        };
        let query = query.to_lowercase();
        self.slash_filter
            .filtered()
            .iter()
            .take(10)
            .filter_map(|&item| {
                let name = self.slash_filter.items()[item].as_ref();
                let command = self
                    .available_commands
                    .iter()
                    .find(|command| command.name == name)?;
                let matches = query.is_empty() || command.name.to_lowercase().starts_with(&query);
                matches.then_some(command)
            })
            .collect()
    }

    fn slash_popup_visible(&self) -> bool {
        !self.slash_candidates().is_empty() && !self.slash_dismissed && !self.recall_shown()
    }

    fn accept_slash_command(&mut self, name: &str, cx: &mut Context<Self>) {
        self.slash_dismissed = true;
        self.set_composer_text(format!("/{name} "), cx);
    }

    /// Opens the thinking picker anchored to its chip.
    fn toggle_thinking_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.model_picker_open = false;
        self.mode_picker_open = false;
        self.effort_picker_open = false;
        self.context_popover_open = false;
        self.thinking_picker_open = !self.thinking_picker_open;
        if self.thinking_picker_open {
            self.start_picker_cursor(cx);
            let focus = self.thinking_picker_focus.clone();
            window.focus(&focus, cx);
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |window, cx| window.focus(&focus, cx));
            });
        }
        cx.notify();
    }

    /// Chooses how much reasoning to receive. `None` hands the question
    /// back to the agent. The chip follows the client's cell, which moves
    /// when the CLI agrees, not here.
    fn select_thinking_display(&mut self, display: Option<String>, cx: &mut Context<Self>) {
        self.thinking_picker_open = false;
        if let Some(client) = &self.client {
            let _ = client.set_thinking_display(display);
        }
        cx.notify();
    }

    /// Flips fast mode. The chip does not move here — it moves when the
    /// client's cell does, which is when the CLI has agreed.
    fn toggle_fast_mode(&mut self, cx: &mut Context<Self>) {
        let Some(fast) = self.fast_mode.clone() else {
            return;
        };
        if fast.blocked_by.is_some() {
            return;
        }
        if let Some(client) = &self.client {
            let _ = client.set_fast_mode(!fast.enabled);
        }
        cx.notify();
    }

    // --- @ file mentions (F-CHAT-10) ---

    /// Starts the bounded filesystem walk for the current mention token. The
    /// result is dropped when the token changed while the walk ran — the
    /// same staleness guard the reference `refreshMentionCandidates` uses.
    fn schedule_mention_walk(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self.mention_query.clone() else {
            self.mention_task.take();
            return;
        };
        let cwd = self.agent_cwd.clone();
        self.mention_task = Some(cx.spawn(async move |this, cx| {
            let walk_query = query.clone();
            let hits = cx
                .background_executor()
                .spawn(async move { mention_candidates_on_disk(&cwd, &walk_query) })
                .await;
            let _ = this.update(cx, |chat, cx| {
                if chat.mention_query.as_deref() == Some(query.as_str()) {
                    chat.mention_candidates = hits;
                    chat.mention_filter = Filter::new(
                        chat.mention_candidates
                            .iter()
                            .map(|path| SharedString::from(path.clone()))
                            .collect(),
                    );
                    cx.notify();
                }
            });
        }));
    }

    fn accept_mention(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some((at, _)) = mention_token(&self.draft, self.draft_caret) else {
            return;
        };
        let caret = self.draft_caret.min(self.draft.len());
        let text = format!("{}@{path} {}", &self.draft[..at], &self.draft[caret..]);
        if !self.accepted_mentions.iter().any(|known| known == path) {
            self.accepted_mentions.push(path.to_string());
        }
        self.mention_candidates.clear();
        self.mention_filter = Filter::new(Vec::new());
        self.set_composer_text(text, cx);
    }

    // --- Attachments (F-CHAT-11 / F-CHAT-12) ---

    /// Opens the image picker and inserts the chosen image as a chip.
    /// `multiple` is off and only PNG/JPEG are accepted, so an unsupported
    /// choice is impossible in the picker itself; whatever the picker (or
    /// the test seam) returns is still validated here.
    fn attach_image(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(test)]
        if !self.attach_test_paths.is_empty() {
            let paths = std::mem::take(&mut self.attach_test_paths);
            self.apply_attached_paths(paths, cx);
            return;
        }
        let options = gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Attach image".into()),
        };
        let receiver = cx.prompt_for_paths(options);
        self.attach_task = Some(cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update(cx, |chat, cx| match result {
                Ok(Ok(Some(paths))) => chat.apply_attached_paths(paths, cx),
                Ok(Ok(None)) => {}
                Ok(Err(_)) | Err(_) => {
                    chat.show_attach_error("Could not open the file picker.".to_string(), cx)
                }
            });
        }));
    }

    /// Validates picker results and inserts image chips. Anything that is
    /// not exactly one PNG/JPEG file is rejected with a transient message.
    fn apply_attached_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.len() != 1 {
            self.show_attach_error("Only one image can be attached at a time.".to_string(), cx);
            return;
        }
        let path = &paths[0];
        let extension = path
            .extension()
            .map(|extension| extension.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let mime = match extension.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            _ => {
                self.show_attach_error("Only PNG and JPEG images can be attached.".to_string(), cx);
                return;
            }
        };
        let Ok(bytes) = std::fs::read(path) else {
            self.show_attach_error("The image could not be read.".to_string(), cx);
            return;
        };
        use base64::Engine as _;
        let base64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        self.attachments.push(ImageAttachment {
            mime_type: mime.to_string(),
            base64_data: base64,
        });
        cx.notify();
    }

    /// Shows the transient rejection message and schedules its dismissal.
    fn show_attach_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.attach_error = Some(message);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            let _ = this.update(cx, |chat, cx| {
                chat.attach_error = None;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // --- Paste, and the composer's context menu ---

    /// The platform paste chord, ahead of Ely's field: a picture on the
    /// clipboard becomes an attachment exactly like the "+" picker's. With
    /// no picture the action propagates, so the field's own `Paste` inserts
    /// the text.
    fn paste_composer(&mut self, _: &PasteComposer, _: &mut Window, cx: &mut Context<Self>) {
        if !self.paste_clipboard_image(cx) {
            cx.propagate();
        }
    }

    /// `true` when the clipboard carried a picture and this consumed it —
    /// attached, or rejected with the transient message. A composer that
    /// cannot accept a drop cannot accept a pasted picture either, and
    /// swallows it the same way (`can_accept_drop`).
    fn paste_clipboard_image(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        // A screenshot before its text: a clipboard carrying both carries a
        // file name for the picture, which is not the picture.
        let Some(image) = item.entries().iter().find_map(|entry| match entry {
            gpui::ClipboardEntry::Image(image) => Some(image),
            _ => None,
        }) else {
            return false;
        };
        if !self.can_accept_drop() {
            return true;
        }
        let mime = match image.format() {
            gpui::ImageFormat::Png => "image/png",
            gpui::ImageFormat::Jpeg => "image/jpeg",
            gpui::ImageFormat::Gif => "image/gif",
            gpui::ImageFormat::Webp => "image/webp",
            _ => {
                self.show_attach_error(
                    "Only PNG, JPEG, GIF and WebP images can be pasted.".to_string(),
                    cx,
                );
                return true;
            }
        };
        if image.bytes().len() as u64 > MAX_IMAGE_BYTES {
            self.show_attach_error("The pasted image is too large (max 10 MB).".to_string(), cx);
            return true;
        }
        use base64::Engine as _;
        let base64 = base64::engine::general_purpose::STANDARD.encode(image.bytes());
        self.attachments.push(ImageAttachment {
            mime_type: mime.to_string(),
            base64_data: base64,
        });
        cx.notify();
        true
    }

    /// Secondary click on the field: the Cut / Copy / Paste menu at the
    /// pointer. The field takes focus so every item acts on it, and keeps
    /// whatever it had selected — the field only listens to the left
    /// button.
    fn open_composer_context_menu(
        &mut self,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_transcript_context_menu(cx);
        self.composer_field
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        self.composer_context_menu.open(position);
        cx.notify();
    }

    fn close_composer_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.composer_context_menu.begin_close() {
            reap_popup(cx, |chat| &mut chat.composer_context_menu);
            cx.notify();
        }
    }

    /// One chosen item: Ely's own field action for Cut and Copy, and for
    /// Paste the same picture-first path as the chord, so a screenshot
    /// attaches from the menu exactly as it does from Cmd+V.
    fn composer_context_action(
        &mut self,
        item: ComposerContextItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_composer_context_menu(cx);
        let field = self.composer_field.read(cx).focus_handle(cx);
        field.focus(window, cx);
        match item {
            ComposerContextItem::Cut => {
                field.dispatch_action(&ely_gpui_component::forms::Cut, window, cx)
            }
            ComposerContextItem::Copy => {
                field.dispatch_action(&ely_gpui_component::forms::Copy, window, cx)
            }
            ComposerContextItem::Paste => {
                if !self.paste_clipboard_image(cx) {
                    field.dispatch_action(&ely_gpui_component::forms::Paste, window, cx);
                }
            }
        }
    }

    // --- Transcript context menu (right-click Copy / Select All) ---

    /// Secondary click on the transcript: the Copy / Select All menu at the
    /// pointer. The transcript takes focus so the Ctrl/Cmd-C chord keeps
    /// working after the click, and whatever is already selected is kept —
    /// a right-click must never clear a drag selection the menu is about
    /// to copy.
    fn open_transcript_context_menu(
        &mut self,
        position: gpui::Point<Pixels>,
        link: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_composer_context_menu(cx);
        self.transcript_focus.focus(window, cx);
        self.transcript_menu_link = link;
        self.transcript_context_menu.open(position);
        cx.notify();
    }

    fn close_transcript_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.transcript_context_menu.begin_close() {
            reap_popup(cx, |chat| &mut chat.transcript_context_menu);
            cx.notify();
        }
    }

    /// Selects the whole transcript, so a following Copy always has
    /// something to read even when the drag never started one.
    fn select_all_transcript(&mut self, cx: &mut Context<Self>) {
        let len = self.transcript_text().len();
        if len > 0 {
            self.transcript_selection = Some(TranscriptSelection {
                anchor: 0,
                head: len,
                whole: true,
                ..TranscriptSelection::default()
            });
        }
        cx.notify();
    }

    /// One chosen item: Copy reads the current transcript selection through
    /// the same path as the Ctrl/Cmd-C chord; Select All selects everything.
    fn transcript_context_action(
        &mut self,
        item: TranscriptContextItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_transcript_context_menu(cx);
        self.transcript_focus.focus(window, cx);
        match item {
            TranscriptContextItem::Copy => self.copy_transcript(&CopyTranscript, window, cx),
            TranscriptContextItem::SelectAll => self.select_all_transcript(cx),
            TranscriptContextItem::QuoteSelection => self.quote_selection(cx),
            TranscriptContextItem::OpenLink => {
                if let Some(link) = self.transcript_menu_link.take() {
                    self.open_reply_link(&link, cx);
                }
            }
            TranscriptContextItem::CopyLink => {
                if let Some(link) = self.transcript_menu_link.take() {
                    cx.write_to_clipboard(ClipboardItem::new_string(link));
                }
            }
        }
    }

    /// Opens a link of a reply, the one way a click and the menu's Open link both do: a file
    /// the response named in Sirio's editor (if it is still a file, `may_open_on_click`), a
    /// web address in the system's opener, anything else not at all.
    fn open_reply_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if let Some(target) = file_link_target(url) {
            if file_links::may_open_on_click(&target.path) {
                cx.emit(ChatEvent::OpenFileAt {
                    path: target.path.clone(),
                    line: target.line,
                    column: target.column,
                });
            }
        } else if file_links::is_web_target(url) {
            cx.open_url(url);
        }
    }

    /// Brings the transcript's selection back inside the transcript. A streamed reply can
    /// get shorter between two chunks (a closed mark drops its glyphs), and a selection made
    /// over the text as it was would end past the text as it is, or inside a glyph. An end of a
    /// drag that was placed in the live reply is held to the text drawn for it, which can be longer
    /// than the document's (`reveal.rs`); every other end, and Select All, to the document's.
    fn clamp_transcript_selection(&mut self) {
        if self.transcript_selection.is_none() {
            return;
        }
        let text = self.transcript_text();
        let live = self.live_row();
        let Some(selection) = self.transcript_selection.as_mut() else {
            return;
        };
        let live_entry = live.as_ref().map(|live| live.entry());
        let (anchor_live, head_live) = match selection.whole {
            true => (false, false),
            false => (
                live_entry.is_some() && selection.anchor_entry == live_entry,
                live_entry.is_some() && selection.head_entry == live_entry,
            ),
        };
        for (end, in_live) in [
            (&mut selection.anchor, anchor_live),
            (&mut selection.head, head_live),
        ] {
            if let Some(live) = live.as_ref().filter(|_| in_live) {
                *end = live.clamp(*end);
                continue;
            }
            *end = (*end).min(text.len());
            while !text.is_char_boundary(*end) {
                *end -= 1;
            }
        }
    }

    // --- File drop (F-CHAT-13) ---

    /// Mirrors F-CHAT-05's rule for typed input: a composer that cannot
    /// accept a keystroke must not quietly accumulate chips from a drop
    /// either. Matches Swift's `ChatPaneView.canAcceptDrop`, which excludes
    /// `.disconnected` the same way `canInteract` does
    /// (`ChatPaneView.swift:153-157`).
    fn can_accept_drop(&self) -> bool {
        self.pending_question().is_none() && !self.is_offline()
    }

    /// The whole chat pane is the drop target for files dragged in from
    /// outside the app (the desktop file manager), matching the Swift
    /// original's `.onDrop(of: [.fileURL])` on `ChatPaneView` + `FileDrop`.
    /// A recognized image extension becomes an attachment chip exactly like
    /// the "+" picker, just with the drop path's wider format list; anything
    /// else becomes a `@`-style file chip; anything unreadable or oversized
    /// is rejected through the same transient-message path as
    /// `apply_attached_paths`, one message per rejected item.
    fn drop_external_paths(
        &mut self,
        paths: &ExternalPaths,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_accept_drop() {
            return;
        }
        let paths = paths.paths().to_vec();
        if paths.is_empty() {
            return;
        }
        fn image_mime(path: &Path) -> Option<&'static str> {
            let extension = path
                .extension()
                .map(|extension| extension.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            match extension.as_str() {
                "png" => Some("image/png"),
                "jpg" | "jpeg" => Some("image/jpeg"),
                "gif" => Some("image/gif"),
                "webp" => Some("image/webp"),
                _ => None,
            }
        }
        let mut rejections: Vec<String> = Vec::new();
        for path in &paths {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            if let Some(mime) = image_mime(path) {
                match std::fs::metadata(path) {
                    Ok(meta) if meta.len() > MAX_IMAGE_BYTES => {
                        rejections.push(format!("{name} is too large (max 10 MB)"));
                        continue;
                    }
                    Err(_) => {
                        rejections.push(format!("Couldn't read {name}"));
                        continue;
                    }
                    _ => {}
                }
                let Ok(bytes) = std::fs::read(path) else {
                    rejections.push(format!("Couldn't read {name}"));
                    continue;
                };
                use base64::Engine as _;
                let base64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                self.attachments.push(ImageAttachment {
                    mime_type: mime.to_string(),
                    base64_data: base64,
                });
            } else {
                // Relative to the worktree when the file lives inside it
                // (matching the `@`-mention chip's own path convention),
                // absolute otherwise.
                let chip_path = path
                    .strip_prefix(&self.agent_cwd)
                    .map(|relative| relative.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| path.display().to_string());
                // A file drop becomes a `@path ` mention token in the draft,
                // the same thing the `@` picker inserts — no chip model any
                // more, just text plus the recorded path.
                let caret = self.draft_caret.min(self.draft.len());
                let text = format!(
                    "{}@{} {}",
                    &self.draft[..caret],
                    chip_path,
                    &self.draft[caret..]
                );
                if !self.accepted_mentions.contains(&chip_path) {
                    self.accepted_mentions.push(chip_path);
                }
                self.set_composer_text(text, cx);
            }
        }
        self.refresh_token_popups(cx);
        if !rejections.is_empty() {
            self.show_attach_error(rejections.join("; "), cx);
        }
        cx.notify();
    }

    // --- Overflow menu (F-CHAT-14) ---

    /// The toggle's other half: while Follow Edited Files is on, the most
    /// recent location a tool call reports is opened: it emits
    /// `ChatEvent::FollowFile`, which the host opens as a file tab the way
    /// it opens the edit-summary card's own "open" link, `ChatEvent::OpenFile`
    /// (`Workspace::bind_chat`), except under an open peek, which it leaves
    /// open. Throttled 500ms, same
    /// as the Swift original's `followThrottle`, so a burst of location
    /// patches on one tool call doesn't reopen the same file repeatedly.
    fn maybe_follow_location(
        &mut self,
        locations: &[ToolCallLocationInfo],
        cx: &mut Context<Self>,
    ) {
        if !self.following_edited_files {
            return;
        }
        let Some(location) = locations.last() else {
            return;
        };
        const FOLLOW_THROTTLE: std::time::Duration = std::time::Duration::from_millis(500);
        let now = std::time::Instant::now();
        if let Some(last) = self.last_follow_at
            && now.duration_since(last) < FOLLOW_THROTTLE
        {
            return;
        }
        self.last_follow_at = Some(now);
        cx.emit(ChatEvent::FollowFile(location.path.clone()));
    }

    fn toggle_overflow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overflow_open = !self.overflow_open;
        if self.overflow_open {
            self.start_picker_cursor(cx);
            let focus = self.overflow_focus.clone();
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Resets the composer and transcript to a brand-new chat: every entry
    /// is dropped and the ACP session is relaunched.
    fn new_conversation(&mut self, cx: &mut Context<Self>) {
        let old_count = self.entries.len();
        self.transcript_generation = self.transcript_generation.wrapping_add(1);
        self.close_widgets(cx);
        // The blocks go with the entries, and so do the commands behind them.
        self.kill_shell_runs();
        self.entries.clear();
        self.left_tail_at = None;
        self.limit_card = None;
        self.reveal = None;
        self.turn_message_ids.clear();
        self.pending_rewind = None;
        self.folded_turns.clear();
        // The agent that ran the old turns is dropped without a word: its
        // trace goes with it, rather than showing a turn that never ends.
        self.trace = TraceStore::default();
        self.trace_users.clear();
        cx.emit(ChatEvent::TraceChanged);
        self.thought_scroll.clear();
        self.tool_output_scroll.clear();
        self.list_state.splice(0..old_count, 0);
        self.accepted_mentions.clear();
        self.recall_at = None;
        self.attachments.clear();
        self.set_composer_text("", cx);
        self.reset_composer_popups();
        self.overflow_open = false;
        self.streaming = false;
        self.forget_turn_models();
        // The old conversation's prompt and hold are not the new one's: a resend must never reach it.
        self.last_prompt = None;
        self.continue_reason = None;
        self.quote = None;
        self.composer_focus_wanted = false;
        self.stop_end_pending = false;
        self.queue_held = false;
        self.after_connect = None;
        self.has_completed_turn = false;
        self.transcript_selection = None;
        self.clear_persisted_transcript();
        // The next conversation starts again where its agent starts (High,
        // for the agents that start there), whatever this one chose, and its
        // agent is asked afresh.
        self.effort_user_choice = None;
        self.effort_auto_attempt = None;
        self.effort_auto_budget = EFFORT_AUTO_REQUESTS;
        // A brand-new chat continues no session: not the one the tab was
        // restored with, nor the one it holds now. The tab's row drops it at
        // once, as a refused resume does, so a quit before the new session
        // names itself does not resume the old one under an empty transcript;
        // a chat that holds none has nothing to drop and skips the write.
        if self.agent_session_id.take().is_some() {
            self.persist_agent_session_id(None);
        }
        self.continue_on_relaunch(None);
        // A launch still connecting belongs to the conversation being
        // dropped: replacing its task abandons it, along with the session it
        // would name, and the relaunch below is not skipped as a duplicate.
        self.connecting = false;
        self.start_connection(cx);
        cx.notify();
    }

    // --- Effort levels (F-CHAT-17) ---

    /// Asks the agent for the level this chat should be on, when it is not
    /// on it: the user's own pick if the agent offers it, else High for the
    /// agents that start there (`starts_on_high`; the others are left on the
    /// level they report). Every automatic request goes through
    /// `effort_auto_attempt`, so an agent that answers with the report that
    /// prompted the request is asked once and then left where it is, and
    /// spends `effort_auto_budget`, so one that answers with a new report
    /// each time is left after a few.
    fn ask_for_the_effort_target(&mut self, ladder: Vec<String>, cx: &mut Context<Self>) {
        let Some(effort) = &self.effort else {
            return;
        };
        let current = effort.current_value.clone();
        let Some(target) = effort_target(
            current.as_deref(),
            &effort.choices,
            self.effort_user_choice.as_deref(),
            starts_on_high(self.agent_id.as_deref()),
        ) else {
            // The agent is where the chat wants it, so what moves it away
            // later is a new event and gets its own request. An agent that
            // refuses never gets here: its answer still has a target.
            self.effort_auto_attempt = None;
            return;
        };
        let attempt = (ladder, current);
        if self.effort_auto_attempt.as_ref() == Some(&attempt) || self.effort_auto_budget == 0 {
            return;
        }
        self.effort_auto_budget -= 1;
        self.effort_auto_attempt = Some(attempt);
        self.select_effort_by_default(target, cx);
    }

    /// The user's pick from the effort list. It is also the level the chat
    /// asks a later model for, where that model offers it, until a new
    /// conversation. Optimistic like `select_model`: the picker reflects the
    /// choice immediately and reverts when the agent rejects it.
    fn select_effort(&mut self, value: String, cx: &mut Context<Self>) {
        self.effort_user_choice = Some(value.clone());
        self.select_effort_by_default(value, cx);
    }

    /// The same request as `select_effort`, for a level Sirio chose rather
    /// than the user: it leaves the user's choice alone.
    fn select_effort_by_default(&mut self, value: String, cx: &mut Context<Self>) {
        let Some(effort) = &mut self.effort else {
            return;
        };
        let previous = effort.current_value.clone();
        effort.current_value = Some(value.clone());
        if let Some(client) = &self.client
            && let Err(_error) = client.set_config_option(effort.option_id.clone(), value.clone())
        {
            effort.current_value = previous;
        }
        cx.notify();
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        // F-CHAT-05: an unresolved permission/plan question takes the
        // composer out of service entirely — no send, no queueing — until
        // it is answered from its own card in the transcript.
        if self.pending_question().is_some() {
            return;
        }
        // A draft that starts with `!` is a command, whatever the agent is doing: it never
        // queues, never waits for `can_send` and never reaches the agent as a prompt.
        if shell_block::shell_mode(&self.draft) {
            self.run_shell_draft(cx);
            return;
        }
        // D-CHAT-03: Enter while a turn runs queues the draft for the next
        // turn instead of starting a second turn.
        if self.streaming {
            self.commit_queued_item(cx);
            return;
        }
        // F-CHAT-05: `can_send` already excludes the offline state, so this
        // is the last line of defense, not the primary guard — mirrors the
        // Swift reference, whose `.disabled(!canInteract)` disables the
        // whole editor while `.disconnected` rather than letting Send retry
        // the connection. An earlier revision here did the opposite (an
        // offline Send silently reconnected and resent), on the theory that
        // was a deliberate UX improvement over the contract's wording; a
        // wave-I critic checked that against `ChatController.swift` and
        // found no such feature in the reference, only a disabled composer.
        // Reconnecting is now only ever explicit — the transcript's own
        // retryable-error "Retry" button (`chat.retry`) — never an implicit
        // side effect of Send. Whatever the reason `can_send` said no, this
        // must still never touch `self.composer`: a typed draft must survive
        // untouched. See `offline_enter_never_discards_the_typed_draft`.
        if !self.can_send() {
            return;
        }
        // Only the typed part is read for mentions: the quote is not typed text, and an `@path` in
        // it stays the words that were quoted. It goes ahead of what is lifted. `draft` is what a
        // hand-back puts back: the block and the field as typed. A slash command takes no quote
        // (`quote_for`), and the quote stays held.
        let (typed, mention_paths) = assemble_prompt(&self.draft, &self.accepted_mentions);
        let quote = self.quote_for(&typed);
        let text = quote::join_quote(quote, &typed);
        let draft = quote::join_quote(quote, &self.draft);
        let quoted = quote.is_some();
        let mentions = self.accepted_mentions.clone();
        self.remember_prompt();
        let images = std::mem::take(&mut self.attachments);
        self.accepted_mentions.clear();
        self.reset_composer_popups();
        self.set_composer_text("", cx);
        // The quote is in the prompt now: it is not the next one's.
        if quoted {
            self.quote = None;
        }
        // The commands that finished since the last prompt go ahead of it, unless it is a slash
        // command. Decided on what was typed: the quote is not part of it.
        let shell = self.carry_shell_context(&typed);
        self.submit_prompt(
            retry::LastPrompt {
                text,
                mention_paths,
                images,
                draft,
                mentions,
                shell,
            },
            cx,
        );
    }

    /// [`Self::submit_prompt`] for a prompt that has no composer side: a queued item, a message
    /// handed over by the shell. Its draft is what was sent.
    fn submit_turn(
        &mut self,
        text: String,
        mention_paths: Vec<String>,
        images: Vec<ImageAttachment>,
        cx: &mut Context<Self>,
    ) {
        let shell = self.carry_shell_context(&text);
        self.submit_prompt(
            retry::LastPrompt {
                draft: text.clone(),
                text,
                mention_paths,
                images,
                mentions: Vec::new(),
                shell,
            },
            cx,
        );
    }

    /// Pushes the user turn into the transcript and sends it to the live
    /// client. Shared by the normal send path, the queued-item drain and
    /// Retry, so every turn takes the same wire path. The prompt is kept as
    /// `last_prompt` until its turn ends: Retry sends it again.
    fn submit_prompt(&mut self, last: retry::LastPrompt, cx: &mut Context<Self>) {
        // A failed turn's row is Retry for that turn only: with another prompt in flight it would
        // send the wrong one.
        self.retire_failed_turn_retries();
        // The user's row and everything that reads what was typed see `last.text`; only the agent
        // is told of the commands, ahead of it and set off by an empty line.
        let (text, mention_paths, images) = (
            last.text.clone(),
            last.mention_paths.clone(),
            last.images.clone(),
        );
        let wire = match &last.shell {
            Some(carry) => format!("{}\n\n{text}", carry.text),
            None => text.clone(),
        };
        self.last_prompt = Some(last);
        // The model selected now answers this turn, whatever is picked while it runs.
        self.sent_model = self.selected_model.clone();
        // Any prompt is the user's move after a failure: the queue waits on this turn instead.
        self.queue_held = false;
        // The next turn is under way: the one that stopped short is no longer the last.
        self.continue_reason = None;
        self.push_entry(Entry::User {
            text: text.clone(),
            at: Some(chrono::Local::now()),
        });
        self.streaming = true;
        self.cli_unprompted = false;
        self.drop_ended_background_tasks(cx);
        // A new prompt ends an idle CLI's rest, and the CLI has not said
        // so yet. A running or waiting CLI stays so: it does not say it twice.
        if self.cli_state == Some(sirio_chat::CliState::Idle) {
            self.cli_state = None;
        }
        if let Some(client) = &self.client
            && let Err(error) =
                client.prompt_content(wire, mention_paths, images, self.agent_cwd.clone())
        {
            self.lose_client(cx);
            // The CLI that said it was running is gone.
            self.cli_state = None;
            self.cli_unprompted = false;
            self.reset_background_tasks(cx);
            self.reset_agent_title();
            let message = format!("send failed: {error:#}");
            self.fail_trace_turn(&message, cx);
            self.push_entry(Entry::Error {
                message,
                retryable: true,
                kind: ErrorKind::Connection,
            });
            self.streaming = false;
            self.forget_turn_models();
        }
        cx.notify();
    }

    /// Takes the Retry button off every failed turn's row. The rows stay, with their OK.
    fn retire_failed_turn_retries(&mut self) {
        let retired: Vec<usize> = self
            .entries
            .iter_mut()
            .enumerate()
            .filter_map(|(index, entry)| match entry {
                Entry::Error {
                    kind: ErrorKind::TurnFailed,
                    retryable,
                    ..
                } if *retryable => {
                    *retryable = false;
                    Some(index)
                }
                _ => None,
            })
            .collect();
        // A card offers Try again for its failed row only while that row has a Retry.
        if let Some(card) = self.limit_card.as_mut()
            && card.failed_entry.is_some_and(|row| retired.contains(&row))
        {
            card.failed_entry = None;
            // The row is copied again, which moves every offset below it: see `drop_limit_card`.
            self.transcript_selection = None;
            self.remeasure_limit_card();
        }
        for index in retired {
            self.remeasure_entry(index);
        }
    }

    /// D-CHAT-03: while a turn streams, a send commits the draft as a new
    /// entry at the back of the queue. Mirrors `send`'s consumption of the
    /// composer, the held quote included; an empty draft with no quote
    /// commits nothing and leaves the queue as it was.
    fn commit_queued_item(&mut self, cx: &mut Context<Self>) {
        if self.draft.trim().is_empty()
            && self.attachments.is_empty()
            && self.quote_text().is_none()
        {
            return;
        }
        // As in `send`: the quote joins the typed part after the mentions are lifted from it, and a
        // slash command goes without it, the quote still held.
        let (typed, _) = assemble_prompt(&self.draft, &self.accepted_mentions);
        let quote = self.quote_for(&typed);
        let text = quote::join_quote(quote, &typed);
        let quoted = quote.is_some();
        self.remember_prompt();
        self.accepted_mentions.clear();
        self.reset_composer_popups();
        self.set_composer_text("", cx);
        if quoted {
            self.quote = None;
        }
        self.queue.push_back(text);
        cx.notify();
    }

    /// D-CHAT-03: the ✕ on one entry. That entry is dropped; the others
    /// keep their order.
    fn remove_queued_entry(&mut self, index: usize, cx: &mut Context<Self>) {
        self.queue.remove(index);
        // An emptied queue holds nothing back.
        if self.queue.is_empty() {
            self.queue_held = false;
        }
        cx.notify();
    }

    /// "Clear all" in the queue header: nothing sends when the turn ends.
    fn clear_queue(&mut self, cx: &mut Context<Self>) {
        self.queue.clear();
        self.queue_held = false;
        cx.notify();
    }

    /// The queue header's disclosure: folds the entries away or unfolds
    /// them. The counting header stays either way.
    fn toggle_queue_folded(&mut self, cx: &mut Context<Self>) {
        self.queue_expanded = !self.queue_expanded;
        cx.notify();
    }

    /// "Send now" on one entry. The entry jumps to the front and the
    /// running turn is cancelled, so the cancelled turn's end sends it
    /// through the one turn-end rule — the same redirect a stop with a
    /// queued entry already is, with no second send path to keep in step.
    /// With no turn running (a queue that outlived its turn because the
    /// transport died) it sends straight away.
    fn send_queued_entry_now(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(text) = self.queue.remove(index) else {
            return;
        };
        self.queue.push_front(text);
        if self.streaming {
            self.cancel_turn(cx);
        } else {
            // The user's own send, so a hold after a failure does not stop it.
            self.send_front_of_queue(cx);
        }
        cx.notify();
    }

    /// D-CHAT-03: drains the front entry as the next user turn. Only the
    /// turn-end path calls this — completed and cancelled alike — so each
    /// entry sends exactly once, and the next waits for this turn's end.
    /// A turn end without a client is a transport death: the queue stays
    /// as it is rather than firing nowhere.
    fn send_queued_item(&mut self, cx: &mut Context<Self>) {
        // A queue held by a failure sends nothing on its own: a queued item would replace the
        // prompt Retry sends.
        if self.queue_held {
            return;
        }
        self.send_front_of_queue(cx);
    }

    /// Sends the front entry as a turn, if there is a client to send it to.
    fn send_front_of_queue(&mut self, cx: &mut Context<Self>) {
        if self.client.is_none() {
            return;
        }
        let Some(text) = self.queue.pop_front() else {
            return;
        };
        self.submit_turn(text, Vec::new(), Vec::new(), cx);
    }

    /// Closes every popup that belongs to a specific draft token or state:
    /// the slash and mention popups track tokens, the attach rejection is a
    /// transient event, and the pickers/menu are one-shot surfaces.
    fn reset_composer_popups(&mut self) {
        self.slash_dismissed = false;
        self.last_slash_token = None;
        self.mention_candidates.clear();
        self.mention_query = None;
        self.mention_filter = Filter::new(Vec::new());
        self.attach_error = None;
    }

    fn respond_permission(
        &mut self,
        request_id: u64,
        option: &AnswerOption,
        cx: &mut Context<Self>,
    ) {
        if request_id >= WIDGET_ASK_BASE {
            self.widget_card_chosen(request_id, option, cx);
            return;
        }
        if let Some(index) = self.dock_entry_index(request_id) {
            // From the dock: the entry the dock is on, never another one that
            // shares the id (ids restart after "Restart agent").
            match &mut self.entries[index] {
                Entry::Permission { resolved, .. } => *resolved = Some(option.label.clone()),
                Entry::Plan {
                    approval: Some(approval),
                    ..
                } => approval.resolved = Some(option.label.clone()),
                _ => {}
            }
            self.remeasure_entry(index);
        } else if let Some((index, entry)) = self
            .entries
            .iter_mut()
            .enumerate()
            .rev()
            .find(|(_, entry)| matches!(entry, Entry::Permission { request_id: id, .. } if *id == request_id))
        {
            let Entry::Permission { resolved, .. } = entry else {
                unreachable!()
            };
            *resolved = Some(option.label.clone());
            self.remeasure_entry(index);
        } else if let Some((index, Entry::Plan { approval: Some(approval), .. })) = self
            .entries
            .iter_mut()
            .enumerate()
            .rev()
            .find(|(_, entry)| {
                matches!(
                    entry,
                    Entry::Plan {
                        approval: Some(PlanApproval {
                            request_id: id,
                            ..
                        }),
                        ..
                    } if *id == request_id
                )
            })
        {
            approval.resolved = Some(option.label.clone());
            self.remeasure_entry(index);
        }
        if let Some(client) = &self.client {
            let _ = client.respond_permission(request_id, option.id.clone());
        }
        // Always allow adds a rule: the card reads it now, not at the turn's
        // end. The ask follows the answer on the same channel.
        if option.id == "allow_always" {
            self.ask_session_permissions(cx);
        }
        self.clear_question_answer_focus();
        cx.notify();
    }

    /// F-CHAT-25: submits the typed answer to a pending question. The text
    /// rides the selected-option channel; the transcript records it as the
    /// answer, and the pending state ends.
    fn answer_question_text(&mut self, request_id: u64, text: &str, cx: &mut Context<Self>) {
        // A widget's card has no text row, and its answers never go to the CLI as a permission.
        if request_id >= WIDGET_ASK_BASE {
            return;
        }
        if self.open_elicitation_index(request_id).is_some() {
            self.answer_elicitation_text(request_id, text, cx);
            return;
        }
        let answer = text.trim().to_string();
        if answer.is_empty() {
            return;
        }
        let mut answered = false;
        let target = self.dock_entry_index(request_id);
        if let Some((index, Entry::Permission {
            resolved, expired, ..
        })) = self
            .entries
            .iter_mut()
            .enumerate()
            .rev()
            .find(|(index, entry)| match target {
                Some(target) => *index == target,
                None => matches!(entry, Entry::Permission { request_id: id, .. } if *id == request_id),
            })
            && resolved.is_none()
            && !*expired
        {
            *resolved = Some(answer.clone());
            self.remeasure_entry(index);
            answered = true;
        }
        if answered && let Some(client) = &self.client {
            let _ = client.respond_permission(request_id, answer);
        }
        self.clear_question_answer_focus();
        cx.notify();
    }

    /// F-CHAT-25: withdraws a pending question without choosing. The card
    /// reads as no longer answerable; the agent is told the decision was
    /// cancelled.
    fn cancel_question(&mut self, request_id: u64, cx: &mut Context<Self>) {
        if request_id >= WIDGET_ASK_BASE {
            self.deny_widget_ask(request_id, cx);
            return;
        }
        if self.open_elicitation_index(request_id).is_some() {
            self.respond_elicitation(request_id, sirio_chat::ElicitationAction::Cancel, cx);
            return;
        }
        let mut cancelled = false;
        if let Some(index) = self.dock_entry_index(request_id) {
            match &mut self.entries[index] {
                Entry::Permission { expired, .. } => {
                    *expired = true;
                    cancelled = true;
                }
                Entry::Plan {
                    approval: Some(approval),
                    ..
                } => {
                    approval.expired = true;
                    cancelled = true;
                }
                _ => {}
            }
            self.remeasure_entry(index);
        } else if let Some((index, entry)) = self
            .entries
            .iter_mut()
            .enumerate()
            .rev()
            .find(|(_, entry)| matches!(entry, Entry::Permission { request_id: id, .. } if *id == request_id))
        {
            let Entry::Permission { expired, .. } = entry else {
                unreachable!()
            };
            if !*expired {
                *expired = true;
                self.remeasure_entry(index);
                cancelled = true;
            }
        } else if let Some((index, Entry::Plan {
            approval: Some(approval),
            ..
        })) = self
            .entries
            .iter_mut()
            .enumerate()
            .rev()
            .find(|(_, entry)| {
                matches!(
                    entry,
                    Entry::Plan {
                        approval: Some(PlanApproval {
                            request_id: id,
                            ..
                        }),
                        ..
                    } if *id == request_id
                )
            })
            && !approval.expired
        {
            approval.expired = true;
            self.remeasure_entry(index);
            cancelled = true;
        }
        if cancelled && let Some(client) = &self.client {
            let _ = client.cancel_permission(request_id);
        }
        self.clear_question_answer_focus();
        cx.notify();
    }

    /// Dismisses a permission request that has no renderable answer. ACP has
    /// no `dismissed` outcome, so the wire response is explicitly Cancelled;
    /// it is never mapped to a rejection option.
    fn dismiss_permission(&mut self, request_id: u64, cx: &mut Context<Self>) {
        if request_id >= WIDGET_ASK_BASE {
            self.deny_widget_ask(request_id, cx);
            return;
        }
        let mut dismissed = false;
        if let Some((
            index,
            Entry::Permission {
                expired,
                dismissed: was_dismissed,
                resolved,
                ..
            },
        )) = self
            .entries
            .iter_mut()
            .enumerate()
            .rev()
            .find(|(_, entry)| {
                matches!(
                    entry,
                    Entry::Permission {
                        request_id: id,
                        resolved: None,
                        expired: false,
                        ..
                    } if *id == request_id
                )
            })
            && resolved.is_none()
        {
            *expired = true;
            *was_dismissed = true;
            self.remeasure_entry(index);
            dismissed = true;
        }
        if dismissed && let Some(client) = &self.client {
            let _ = client.cancel_permission(request_id);
        }
        self.clear_question_answer_focus();
        cx.notify();
    }

    /// F-CHAT-27: a finished turn (or a dead transport) leaves every
    /// unanswered question permanently unanswerable, so the surface never
    /// sits in a wait nothing can resolve.
    fn expire_unanswered(&mut self, widget_asks: WidgetAsks, cx: &mut Context<Self>) {
        if widget_asks == WidgetAsks::Deny {
            self.deny_all_widget_asks(cx);
        }
        for entry in &mut self.entries {
            match entry {
                // A model turn's end does not touch a widget's own ask.
                Entry::Permission { request_id, .. }
                    if *request_id >= WIDGET_ASK_BASE && widget_asks == WidgetAsks::Keep => {}
                Entry::Permission {
                    resolved: None,
                    expired,
                    ..
                } => *expired = true,
                Entry::Plan {
                    approval:
                        Some(PlanApproval {
                            resolved: None,
                            expired,
                            ..
                        }),
                    ..
                } => *expired = true,
                Entry::Elicitation {
                    resolved: None,
                    withdrawn: false,
                    expired,
                    ..
                } => *expired = true,
                _ => {}
            }
        }
        self.clear_question_answer_focus();
    }

    /// The first unanswered question in the transcript, with its entry
    /// index. Found through `question_dock::is_open`, the predicate the dock
    /// uses, so the disabled composer and the dock agree by construction.
    fn pending_question(&self) -> Option<(usize, String)> {
        let (index, entry) = self
            .entries
            .iter()
            .enumerate()
            .find(|(_, entry)| question_dock::is_open(entry))?;
        match entry {
            Entry::Permission { title, .. } => Some((index, title.clone())),
            Entry::Plan {
                approval: Some(approval),
                ..
            } => Some((index, approval.title.clone())),
            Entry::Elicitation { server, .. } => Some((index, server.clone())),
            _ => None,
        }
    }

    fn clear_question_answer_focus(&mut self) {
        self.question_answer.draft.clear();
        self.question_answer.for_request = None;
    }

    /// F-CHAT-25: gives the answer field focus for `request_id`, seeding an
    /// empty draft from the question's prefill the first time.
    fn focus_question_answer(
        &mut self,
        request_id: u64,
        prefill: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.question_answer.focus.focus(window, cx);
        if self.question_answer.for_request != Some(request_id) {
            self.question_answer.for_request = Some(request_id);
            if self.question_answer.draft.is_empty()
                && let Some(prefill) = prefill
            {
                self.question_answer.draft = prefill;
            }
            cx.notify();
        }
    }

    fn send_action(&mut self, _: &Send, window: &mut Window, cx: &mut Context<Self>) {
        // A marked composition owns Enter: it confirms the IME candidate,
        // and a send here would submit the half-written draft with it.
        if self.composer_is_composing(window, cx) {
            return;
        }
        if self.accept_active_popup_row(cx) {
            cx.notify();
            return;
        }
        self.send(cx);
    }

    fn cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer_context_menu.is_open() {
            self.close_composer_context_menu(cx);
        } else if self.model_picker_open
            || self.mode_picker_open
            || self.thinking_picker_open
            || self.context_popover_open
            || self.background_popover_visible()
            || self.effort_picker_open
            || self.overflow_open
            || self.history_open
        {
            // Every popup the controls open takes the focus; closing one
            // returns it to the composer it came from.
            self.model_picker_open = false;
            self.mode_picker_open = false;
            self.thinking_picker_open = false;
            self.context_popover_open = false;
            self.background_popover_open = false;
            self.effort_picker_open = false;
            self.overflow_open = false;
            self.history_open = false;
            self.picker_cursor = None;
            self.focus_composer(window, cx);
            cx.notify();
        } else if self.open_token_popup() != TokenPopup::None {
            self.slash_dismissed = true;
            self.mention_candidates.clear();
            self.mention_filter = Filter::new(Vec::new());
            cx.notify();
        } else if !self.stop_running_shells(cx) {
            // The first Escape ends the commands and leaves a turn that is streaming alone; the
            // next one, with no command running, ends the turn.
            self.cancel_turn(cx);
        }
    }

    /// Recomputes the token-driven popup state after any edit: the slash
    /// token resets its dismissal/selection, the mention token starts or
    /// cancels its candidate walk.
    fn refresh_token_popups(&mut self, cx: &mut Context<Self>) {
        let slash = slash_token(&self.draft).map(str::to_string);
        if slash != self.last_slash_token {
            self.slash_dismissed = false;
            if let Some(query) = &slash {
                self.slash_filter.refilter(query);
            }
            self.last_slash_token = slash;
        }
        // A prompt ↑ brought back opens no popup: its tokens are history. Nor does a command
        // (`!git log @{u}`): it is not a prompt, and no path is lifted from it.
        let mention = if self.recall_shown() || shell_block::shell_mode(&self.draft) {
            None
        } else {
            mention_token(&self.draft, self.draft_caret).map(|(_, token)| token.to_string())
        };
        if mention != self.mention_query {
            self.mention_candidates.clear();
            self.mention_filter = Filter::new(Vec::new());
            self.mention_query = mention;
            self.schedule_mention_walk(cx);
        }
    }

    /// Cancels a streaming turn: asks the ACP client to stop, returns the
    /// composer to its idle state, and leaves the transcript showing what
    /// had already arrived. Safe to call when nothing is streaming — it
    /// still clears the retry line, and does nothing else then.
    fn cancel_turn(&mut self, cx: &mut Context<Self>) {
        if self.status_line.clear_retry() {
            cx.notify();
        }
        if self.streaming {
            if let Some(client) = &self.client {
                let _ = client.cancel();
            }
            self.streaming = false;
            self.forget_turn_models();
            // The agent has yet to answer the cancelled prompt: its end is not a failure of ours.
            self.stop_end_pending = true;
            // The user ended this turn: a later death must not send it again.
            self.last_prompt = None;
            self.finish_reply();
            cx.notify();
        }
    }

    fn start_connection(&mut self, cx: &mut Context<Self>) {
        self.connect(self.agent_launch.clone(), None, cx);
    }

    /// Starts a process on `launch` and, once it is connected, does `after`. The launch is a
    /// parameter so that Retry can resume a session without writing that into the chat's own
    /// launch: a later plain relaunch is as it was.
    fn connect(
        &mut self,
        launch: Option<LaunchSpec>,
        after: Option<retry::AfterConnect>,
        cx: &mut Context<Self>,
    ) {
        if self.connecting {
            return;
        }

        let Some(launch) = launch else {
            // An unavailable chat has no command by construction, so there
            // is nothing to spawn and no failure to report either.
            return;
        };
        self.after_connect = after;
        // The process that was asked to stop a turn is replaced: its answer never comes.
        self.stop_end_pending = false;
        // A new process is a new session as far as Continue goes: an ACP restart has no
        // conversation to continue. Continue's own resume passes here too, and is spent by it: the
        // prompt it resends is already held (`continue_turn`).
        self.continue_reason = None;

        // The client and the pump that read it are replaced below, so a turn
        // still open here would never hear of its end.
        self.fail_trace_turn(DISCONNECTED_MESSAGE, cx);
        self.client.take();
        self.finish_reply();
        // The widgets belong to the session that is replaced: none is built into the new one.
        self.close_session_widgets(widget_slot::SESSION_RESTARTED, cx);
        // A new process has said nothing yet; retry, a new conversation,
        // launch and a failed launch all pass here.
        self.cli_state = None;
        self.cli_unprompted = false;
        // A new process has raised none of the notifications, nor retried anything.
        self.status_line.clear_all();
        // A new process has no tasks, and an answer of the old one's is stale.
        self.connection_generation += 1;
        self.reset_background_tasks(cx);
        self.reset_agent_title();
        // A new process is a new agent to ask: the guard only stops one
        // process answering one report in a loop, and what the last process
        // answered says nothing of this one.
        self.effort_auto_attempt = None;
        self.effort_auto_budget = EFFORT_AUTO_REQUESTS;
        self.session_panel.clear_session();
        // A new process is a new session: the old one's tool list answers nothing.
        self.widgets.reset_lookups();
        self.connecting = true;
        let cwd = self.agent_cwd.clone();
        self._event_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { ChatClient::launch(launch, cwd) })
                .await;

            match result {
                Ok((client, events)) => {
                    let initial_catalog = client.model_catalog();
                    let initial_mode_catalog = client.mode_catalog();
                    let _ = this.update(cx, |chat, cx| {
                        chat.clear_recovered_connection_errors();
                        chat.client = Some(client);
                        if let Some(ModelCatalog {
                            config_id,
                            options,
                            selected_id,
                        }) = initial_catalog
                        {
                            chat.model_config_id = Some(config_id);
                            chat.available_models = options;
                            chat.selected_model = Some(selected_id);
                        }
                        chat.mode_catalog = initial_mode_catalog;
                        chat.connecting = false;
                        chat.send_title_on_ready();
                        chat.finish_retry(cx);
                        if let Some(text) = chat.pending_send.take() {
                            if chat.streaming {
                                // Retry's resend is running: this goes out behind it, as a
                                // send during a turn does.
                                chat.queue.push_back(text);
                            } else {
                                chat.submit_turn(text, Vec::new(), Vec::new(), cx);
                            }
                        }
                        chat.ensure_session_context();
                        chat.refresh_session_connectors(cx);
                        chat.ask_session_permissions(cx);
                        chat.ask_session_hooks(cx);
                    });

                    while let Ok(event) = events.recv().await {
                        if this
                            .update(cx, |chat, cx| chat.handle_event(event, cx))
                            .is_err()
                        {
                            break;
                        }
                    }

                    // The event source closed without a terminal event — a
                    // worker crash, or a transport death that skipped the
                    // error path — mid-turn or, just as often, while
                    // sitting idle: the composer must never keep offering
                    // Send against a process that is simply gone, so this
                    // fires either way, not only while streaming
                    // (F-CHAT-03). `chat.client` still being `Some` here is
                    // what tells the two apart from an already-handled
                    // `TransportError`/`Timeout`, both of which already took
                    // it — this only runs when nothing else has.
                    let _ = this.update(cx, |chat, cx| chat.event_source_closed(cx));
                }
                Err(error) => {
                    // The text the CLI could not start with (A7) is shown with no prefix
                    // and is never run through `classify_connection_error`, since the CLI's own
                    // errors could contain "requires authentication".
                    let (message, kind) = match error.downcast_ref::<ChatError>() {
                        Some(ChatError::Startup(text)) => {
                            (visible_text::visible_text(text, true), ErrorKind::Connection)
                        }
                        _ => classify_connection_error(format!(
                            "could not launch ACP agent: {error:#}"
                        )),
                    };
                    let _ = this.update(cx, |chat, cx| {
                        chat.connecting = false;
                        chat.client = None;
                        chat.streaming = false;
                        chat.forget_turn_models();
                        // The launch Retry waited on failed: its error row has a Retry of its own.
                        chat.after_connect = None;
                        if let Some(text) = chat.pending_send.take() {
                            chat.restore_held_text(&text, cx);
                        }
                        chat.push_entry(Entry::Error {
                            message,
                            retryable: true,
                            kind,
                        });
                        cx.notify();
                    });
                }
            }
        }));
    }

    /// The CLI went away under a live chat: a transport error, a deadline, or a prompt that
    /// failed to send. With no CLI behind them, widget asks are denied, their cards expire and
    /// the widgets close. A closed event stream (`event_source_closed`) and a new connection
    /// (`start_connection`) drop the client on their own paths and close the widgets there.
    fn lose_client(&mut self, cx: &mut Context<Self>) {
        self.client.take();
        self.finish_reply();
        self.expire_unanswered(WidgetAsks::Deny, cx);
        self.close_session_widgets(widget_slot::SESSION_ENDED, cx);
    }

    /// The event source closed with no terminal event: see the call site in
    /// `start_connection`. `client` still being `Some` is what tells this
    /// from an already-handled `TransportError`/`Timeout`.
    fn event_source_closed(&mut self, cx: &mut Context<Self>) {
        // A send that failed already dropped the client, and its widgets were closed then; the
        // teardown here is for whatever opened since, and costs nothing when there is none.
        self.close_session_widgets(widget_slot::SESSION_ENDED, cx);
        if self.client.is_none() {
            return;
        }
        self.client.take();
        self.finish_reply();
        self.status_line.clear_retry();
        // The CLI is gone, whatever it last said.
        self.cli_state = None;
        self.cli_unprompted = false;
        self.reset_background_tasks(cx);
        self.reset_agent_title();
        if self.streaming {
            self.expire_unanswered(WidgetAsks::Deny, cx);
        }
        self.fail_trace_turn(DISCONNECTED_MESSAGE, cx);
        self.push_entry(Entry::Error {
            message: DISCONNECTED_MESSAGE.to_string(),
            // Restarting is exactly the right response here, so offer it
            // rather than dead-ending (rendered as "Restart agent", not
            // "Retry" — F-CHAT-03).
            retryable: true,
            kind: ErrorKind::Disconnected,
        });
        self.streaming = false;
        self.forget_turn_models();
        cx.notify();
    }

    pub(crate) const REWIND_ACTION_LABEL: &'static str = "Restore files to this message";
    /// The turn rail's restore action. It restores the filesystem, so the
    /// label says files: a wording that implied the turn itself was undone
    /// would promise something this cannot do.
    fn rewind_action_label(&self) -> &'static str {
        Self::REWIND_ACTION_LABEL
    }

    /// Whether the turn rail may offer a restore for `entry_index`: the
    /// transport speaks rewind, no turn is in flight, and this connection
    /// sent the turn — a restored turn's checkpoints belong to a process
    /// that is gone. An ACP chat shows no button rather than one that
    /// errors when pressed.
    fn rewind_available_for_turn(&self, entry_index: usize) -> bool {
        if self.streaming {
            return false;
        }
        let transport_ok = match &self.agent_launch {
            Some(launch) => ChatClient::supports_rewind_for(launch),
            None => self
                .client
                .as_ref()
                .is_some_and(|client| client.supports_rewind()),
        };
        transport_ok
            && self
                .turn_message_ids
                .get(entry_index)
                .is_some_and(|id| id.is_some())
    }

    /// Whether a preview is waiting for its confirm.
    #[cfg(test)]
    fn has_pending_rewind(&self) -> bool {
        self.pending_rewind.is_some()
    }

    /// The transcript's last row as text, for tests.
    #[cfg(test)]
    fn last_entry_text(&self) -> String {
        self.entries
            .last()
            .map(Entry::plain_text)
            .unwrap_or_default()
    }

    /// Runs one `rewind_files` round trip. Synchronous: the answer is a
    /// local file listing that arrives in milliseconds, and the client
    /// owns no handle this surface could await off-thread.
    fn run_rewind(&self, user_message_id: &str, dry_run: bool) -> Result<RewindAnswer, String> {
        #[cfg(test)]
        {
            let stub = if dry_run {
                &self.test_rewind_preview_answer
            } else {
                &self.test_rewind_confirm_answer
            };
            if let Some(answer) = stub {
                return answer.clone();
            }
        }
        let Some(client) = &self.client else {
            return Err("the agent is no longer connected".to_string());
        };
        client
            .rewind_files(user_message_id, dry_run)
            .map(|outcome| RewindAnswer {
                can_rewind: outcome.can_rewind,
                files: outcome.files_changed,
                insertions: outcome.insertions,
                deletions: outcome.deletions,
                skipped_links: outcome.skipped_links,
                error: outcome.error,
            })
            .map_err(|error| format!("{error:#}"))
    }

    /// Asks what restoring this turn would touch and shows the answer as a
    /// confirmation card — or the agent's refusal sentence, with nothing to
    /// confirm. A no-op where the action is unavailable.
    fn request_rewind_preview(&mut self, entry_index: usize, cx: &mut Context<Self>) {
        if !self.rewind_available_for_turn(entry_index) {
            return;
        }
        let Some(user_message_id) = self.turn_message_ids.get(entry_index).cloned().flatten()
        else {
            return;
        };
        match self.run_rewind(&user_message_id, true) {
            Ok(answer) if answer.can_rewind => {
                self.pending_rewind = Some(PendingRewind { user_message_id });
                self.push_entry(Entry::RewindPreview {
                    files: answer.files,
                    insertions: answer.insertions,
                    deletions: answer.deletions,
                    error: None,
                });
            }
            Ok(answer) => {
                self.push_entry(Entry::RewindPreview {
                    files: Vec::new(),
                    insertions: 0,
                    deletions: 0,
                    error: Some(answer.error.unwrap_or_else(|| {
                        "the agent cannot restore files to this message".to_string()
                    })),
                });
            }
            Err(error) => {
                self.push_entry(Entry::RewindPreview {
                    files: Vec::new(),
                    insertions: 0,
                    deletions: 0,
                    error: Some(error),
                });
            }
        }
        cx.notify();
    }

    /// Restores the pending preview's turn and reports what came back. A
    /// no-op with nothing pending — confirming twice restores once.
    fn confirm_rewind(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_rewind.take() else {
            return;
        };
        match self.run_rewind(&pending.user_message_id, false) {
            Ok(answer) => {
                self.push_entry(Entry::RewindReport {
                    files: answer.files,
                    insertions: answer.insertions,
                    deletions: answer.deletions,
                    skipped_links: answer.skipped_links,
                });
            }
            Err(error) => {
                self.push_entry(Entry::RewindPreview {
                    files: Vec::new(),
                    insertions: 0,
                    deletions: 0,
                    error: Some(error),
                });
            }
        }
        cx.notify();
    }

    /// The Retry (or Restart agent) of the error row at `index`: see [`retry::retry_action`] for
    /// what it does. A stale index (the row is gone: a double click, a click racing a redraw) is a
    /// no-op, and so is a row with no Retry.
    fn retry(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(action) = self.retry_action_at(index) else {
            return;
        };
        if self.retry_refusal(action).is_some() {
            return;
        }
        // Retry on a failed turn's row consumes it; the rows of a lost client go when the new
        // process connects (`clear_recovered_connection_errors`).
        let failed_turn_row = matches!(
            self.entries.get(index),
            Some(Entry::Error {
                kind: ErrorKind::TurnFailed,
                ..
            })
        );
        match action {
            retry::RetryAction::None => {}
            retry::RetryAction::Relaunch => self.start_connection(cx),
            retry::RetryAction::Resend => {
                self.dismiss_error(index, cx);
                self.dispatch_resend(action, cx);
            }
            retry::RetryAction::ResumeThenResend | retry::RetryAction::RelaunchToComposer => {
                if failed_turn_row {
                    self.dismiss_error(index, cx);
                }
                self.dispatch_resend(action, cx);
            }
        }
    }

    /// Sends the held prompt again, the way `action` says (see [`retry::retry_action`]): on the
    /// same client (`Resend`), on a relaunch that resumes the conversation (`ResumeThenResend`) or
    /// on one that hands the prompt back to the composer (`RelaunchToComposer`). The one dispatch
    /// Retry and Continue share. Any other action sends nothing.
    fn dispatch_resend(&mut self, action: retry::RetryAction, cx: &mut Context<Self>) {
        match action {
            retry::RetryAction::Resend => self.resend_last_prompt(cx),
            retry::RetryAction::ResumeThenResend | retry::RetryAction::RelaunchToComposer => {
                let resume = match (action, &self.agent_session_id) {
                    (retry::RetryAction::ResumeThenResend, Some(session)) => Some(session.clone()),
                    _ => None,
                };
                let launch = self.agent_launch.clone().map(|launch| match (launch, &resume) {
                    (LaunchSpec::Claude(mut claude), Some(session)) => {
                        claude.resume = Some(session.clone());
                        LaunchSpec::Claude(claude)
                    }
                    (launch, _) => launch,
                });
                let after = match resume {
                    Some(session) => retry::AfterConnect::Resend { session },
                    None => retry::AfterConnect::Composer,
                };
                self.connect(launch, Some(after), cx);
            }
            retry::RetryAction::None | retry::RetryAction::Relaunch => {}
        }
    }

    /// Continue: sends `Continue` as the next turn of a chat whose last turn stopped short, by
    /// the path Retry takes for the same state (`continue_action_now`). Does nothing when there is
    /// nothing to continue.
    fn continue_turn(&mut self, cx: &mut Context<Self>) {
        let action = self.continue_action_now();
        if action == retry::RetryAction::None {
            return;
        }
        // Continue is a fresh prompt: the commands that finished since the last one go with it. A
        // Retry that replays it sends exactly this, and a hand-back puts them back in pending.
        let mut last = retry::LastPrompt::continue_prompt();
        last.shell = self.carry_shell_context(retry::CONTINUE_PROMPT);
        self.last_prompt = Some(last);
        self.dispatch_resend(action, cx);
    }

    /// Whether the client a turn ran on is still there. Retry reads a failed turn's row as a loss
    /// when it is not (`retry_action_at`), and Continue reads a cut-short turn the same way
    /// (`continue_action_raw`): one rule, so a change to it moves both.
    fn retry_client_up(&self) -> bool {
        self.client.is_some()
    }

    /// What Continue would do on the live state, before any refusal: `retry::continue_action`.
    fn continue_action_raw(&self) -> retry::RetryAction {
        retry::continue_action(
            self.continue_reason,
            self.retry_client_up(),
            self.agent_launch
                .as_ref()
                .is_some_and(LaunchSpec::resumes_on_retry),
            self.agent_session_id.is_some(),
        )
    }

    /// What Continue does now; `None` when it has no button. That is when `retry_refusal` would
    /// refuse the action (a turn is running, the agent is connecting) and when the queue is held.
    fn continue_action_now(&self) -> retry::RetryAction {
        let action = self.continue_action_raw();
        if self.queue_held || self.retry_refusal(action).is_some() {
            retry::RetryAction::None
        } else {
            action
        }
    }

    /// Why Continue does nothing now, for the socket: the state that stops it, in Retry's words
    /// where it has them, else that there is no turn to continue. The state is read first and on
    /// its own: a running turn, a connecting agent and a held queue have no reason to continue
    /// (`submit_prompt` and `fail_turn` clear it), and the cause is still the thing to say.
    fn continue_refusal(&self) -> &'static str {
        if self.streaming {
            retry::TURN_RUNNING
        } else if self.connecting {
            retry::CONNECTING
        } else if self.queue_held {
            retry::QUEUE_HELD
        } else if self.continue_reason.is_some()
            && self.continue_action_raw() == retry::RetryAction::None
        {
            // A turn stopped short, and the agent is gone with no relaunch that resumes it (ACP).
            retry::NOT_CONNECTED
        } else {
            "no turn to continue"
        }
    }

    /// The transcript row that carries Continue: the last reply of the last turn, or, when that
    /// turn has none (it stopped during a tool call), the last turn's footer. `None` when Continue
    /// has no button.
    fn continue_row(&self) -> Option<usize> {
        if self.continue_action_now() == retry::RetryAction::None {
            return None;
        }
        let turn_start = self
            .entries
            .iter()
            .rposition(|entry| matches!(entry, Entry::User { .. }))
            .map_or(0, |user| user + 1);
        self.entries[turn_start..]
            .iter()
            .rposition(|entry| matches!(entry, Entry::Assistant { .. }))
            .map(|reply| turn_start + reply)
            .or_else(|| {
                self.entries
                    .iter()
                    .rposition(|entry| matches!(entry, Entry::TurnFooter(_)))
            })
    }

    /// Why Retry would do nothing on a row whose action is `action`, `None` when it acts. A resend
    /// while a turn runs would be a second prompt at once; a relaunch while one connects is
    /// refused by `connect`.
    fn retry_refusal(&self, action: retry::RetryAction) -> Option<&'static str> {
        match action {
            retry::RetryAction::None => Some("entry has no Retry"),
            retry::RetryAction::Resend if self.streaming => Some(retry::TURN_RUNNING),
            retry::RetryAction::Resend if !self.retry_client_up() => Some(retry::NOT_CONNECTED),
            retry::RetryAction::Relaunch
            | retry::RetryAction::ResumeThenResend
            | retry::RetryAction::RelaunchToComposer
                if self.connecting =>
            {
                Some(retry::CONNECTING)
            }
            _ => None,
        }
    }

    /// Sends the prompt that failed, or was in flight when the client was lost, as a new turn.
    fn resend_last_prompt(&mut self, cx: &mut Context<Self>) {
        if let Some(last) = self.last_prompt.clone() {
            self.submit_prompt(last, cx);
        }
    }

    /// What Retry's relaunch does once the new process is connected: resends the prompt on the
    /// resumed conversation, or, when the conversation did not come back, hands the prompt back.
    fn finish_retry(&mut self, cx: &mut Context<Self>) {
        let Some(after) = self.after_connect.take() else {
            // A plain relaunch (an AuthRequired row's Retry, a Restart agent with nothing in
            // flight) connected and sends nothing: a prompt still held would be resumed and sent
            // by a later idle death. It carried commands that no agent has now: they are pending
            // again, as in a hand-back, for the next prompt.
            if let Some(last) = self.last_prompt.take()
                && let Some(carry) = &last.shell
            {
                self.release_shell_carry(carry);
            }
            // The prompt is gone from Retry's reach: a failed turn's row would read as a plain
            // relaunch of an agent that is up.
            self.retire_failed_turn_retries();
            return;
        };
        match after {
            retry::AfterConnect::Resend { session } => {
                // The worker falls back to a fresh session itself when the CLI refuses the id. The
                // flag is already down if that session named itself before the launch returned,
                // and then its id is not the one that was asked for.
                let resumed = self.client.as_ref().is_some_and(|client| {
                    !client.resumed_session_refused()
                        && client.session_id().is_none_or(|named| named == session)
                });
                if resumed {
                    self.resend_last_prompt(cx);
                } else {
                    self.hand_prompt_back(cx);
                }
            }
            retry::AfterConnect::Composer => self.hand_prompt_back(cx),
        }
    }

    /// The agent restarted without the conversation: puts the prompt back in the composer if the
    /// composer is empty, and says so either way.
    fn hand_prompt_back(&mut self, cx: &mut Context<Self>) {
        let Some(last) = self.last_prompt.take() else {
            return;
        };
        // The context it carried never reached an agent that has the conversation: its blocks are
        // pending again, with their caption, for the next prompt from the composer. Whether the
        // prompt itself comes back below or not.
        if let Some(carry) = &last.shell {
            self.release_shell_carry(carry);
        }
        // The prompt is gone from Retry's reach: a failed turn's row would read as a plain
        // relaunch of an agent that is up.
        self.retire_failed_turn_retries();
        // A held quote is the user's composing, as a typed draft is: the prompt does not go over it.
        let text = if self.draft.trim().is_empty()
            && self.attachments.is_empty()
            && self.quote_text().is_none()
        {
            // The block at the head of the draft goes back as the quote card, the rest in the field.
            let (quoted, rest) = quote::split_quote(&last.draft);
            let rest = rest.to_string();
            self.quote = quoted.map(|text| quote::Quote {
                author: quote::READ_BACK_AUTHOR.to_string(),
                text,
            });
            self.set_composer_text(rest, cx);
            self.reset_composer_popups();
            self.accepted_mentions = last.mentions;
            self.attachments = last.images;
            retry::RESTARTED_MESSAGE_BACK
        } else {
            retry::RESTARTED
        };
        self.push_entry(Entry::Notice {
            text: text.to_string(),
            kind: NoticeKind::Info,
        });
        cx.notify();
    }

    /// What Retry does on the row at `index` now; `None` when that is not an error row.
    fn retry_action_at(&self, index: usize) -> Option<retry::RetryAction> {
        let Some(Entry::Error {
            kind, retryable, ..
        }) = self.entries.get(index)
        else {
            return None;
        };
        // The row a counting limit card covers has no Retry yet: the card offers Try again when
        // the count ends, and the socket refuses the row until then.
        if self.retry_waits_on_limit_card(index) {
            return Some(retry::RetryAction::None);
        }
        // A resend needs the client the turn failed on: a failed turn's row whose client has
        // gone since is a loss like any other.
        let kind = if *kind == ErrorKind::TurnFailed && !self.retry_client_up() {
            ErrorKind::Connection
        } else {
            *kind
        };
        Some(retry::retry_action(
            kind,
            self.last_prompt.is_some(),
            self.agent_launch
                .as_ref()
                .is_some_and(LaunchSpec::resumes_on_retry),
            self.agent_session_id.is_some(),
            *retryable,
        ))
    }

    /// Debug builds only, the control socket's two readouts of an error row: `errorKind`, and
    /// `retry`, what its Retry does now (from state the row alone does not carry).
    #[cfg(debug_assertions)]
    fn error_columns(&self, index: usize, row: &mut BTreeMap<String, String>) {
        if let Some(Entry::Error { kind, .. }) = self.entries.get(index) {
            row.insert("errorKind".into(), kind.wire().into());
        }
        if let Some(action) = self.retry_action_at(index) {
            row.insert("retry".into(), action.wire().into());
        }
    }

    /// Debug builds only: one row per separator the transcript draws (`day_separators`). The
    /// label is Ely's own `day_name`, so Sirio keeps no copy of its words.
    #[cfg(debug_assertions)]
    fn day_separator_rows(&self) -> Vec<BTreeMap<String, String>> {
        let Some(today) = transcript::civil_day(chrono::Local::now()) else {
            return Vec::new();
        };
        (0..self.entries.len())
            .filter_map(|index| {
                let day = transcript::heading_for(&self.entries, index)?;
                Some(BTreeMap::from([
                    ("kind".to_string(), "daySeparator".to_string()),
                    ("entry".to_string(), index.to_string()),
                    (
                        "label".to_string(),
                        ely_gpui_component::chat::day_name(day, today),
                    ),
                ]))
            })
            .collect()
    }

    /// The line under a held queue; `None` when the queue is not held or holds nothing. It names
    /// Retry only while some row still has one.
    fn queue_held_line(&self) -> Option<String> {
        if !self.queue_held || self.queue.is_empty() {
            return None;
        }
        let retry_left = (0..self.entries.len()).any(|index| {
            self.retry_action_at(index)
                .is_some_and(|action| action != retry::RetryAction::None)
        });
        Some(
            if retry_left {
                retry::QUEUE_HELD_LINE
            } else {
                retry::QUEUE_HELD_LINE_NO_RETRY
            }
            .to_string(),
        )
    }

    /// F-CHAT-33: the "OK to dismiss" affordance the VERIFY clause and the
    /// Swift reference both require (`ChatPaneView.swift:177-192`'s
    /// `promptError`/`mcpWarning` banners, each with `actionTitle: "OK"`
    /// clearing the flag and nothing else). This port keeps errors as
    /// permanent transcript rows rather than Swift's transient bottom
    /// overlay, so the closest equivalent of "clear the banner without
    /// touching the transcript" is removing exactly this one row and
    /// leaving every other entry untouched -- unlike `retry`, which
    /// re-launches the agent, this never does anything but acknowledge.
    /// A stale `entry_index` (the entry already gone, e.g. a double click
    /// racing a re-render) is a no-op rather than panicking or removing the
    /// wrong row.
    fn dismiss_error(&mut self, index: usize, cx: &mut Context<Self>) {
        if !matches!(self.entries.get(index), Some(Entry::Error { .. })) {
            return;
        }
        self.entries.remove(index);
        self.turn_message_ids.remove(index);
        // The jump count's place is a row number too: a row before it that went moves it back.
        self.left_tail_at = jump::shift_place(self.left_tail_at, &[index]);
        // The selection's ends name their entries (`TranscriptSelection`), which this renumbers.
        self.transcript_selection = None;
        self.list_state.splice(index..index + 1, 0);
        self.limit_card_rows_removed(&[index]);
        cx.notify();
    }

    /// The rows at `removed` (their numbers before the removal, ascending) are gone from
    /// `entries`: the limit card's numbers follow the rows, and the card goes with its own row.
    fn limit_card_rows_removed(&mut self, removed: &[usize]) {
        let Some(card) = self.limit_card.as_mut() else {
            return;
        };
        let kept = removed
            .iter()
            .rev()
            .fold(true, |kept, &index| card.entry_removed(index) && kept);
        if kept {
            self.remeasure_limit_card();
        } else {
            self.limit_card = None;
        }
    }

    /// A chat that states why it cannot run and never starts anything.
    ///
    /// `reason` is the caller's already-user-facing prose — the same text
    /// the Agents screen renders as its pill — so this method neither
    /// invents wording nor knows about launch sources.
    pub fn unavailable(reason: String, cwd: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut chat = Self::new(None, cwd, cx);
        chat.push_entry(Entry::Error {
            message: reason,
            retryable: false,
            kind: ErrorKind::Unavailable,
        });
        chat
    }

    #[cfg(test)]
    fn from_test_command(launch: LaunchSpec, cwd: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut chat = Self::new(Some(launch), cwd, cx);
        chat.start_connection(cx);
        chat
    }

    fn on_composer_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The bypass dialog holds the keyboard: a key bubbling out of it is
        // not the composer's, nor an open question's.
        if self.bypass_ask.is_some() {
            return;
        }
        // F-CHAT-25: while a question answer field holds focus, every key
        // belongs to the draft — Enter sends the answer, Escape cancels the
        // question, printable characters type. This mirrors the composer's
        // own fallback handling below for hosts without the keymap.
        if let Some(request_id) = self.question_answer.for_request {
            self.answer_blink.wake();
            if matches!(event.keystroke.key.as_str(), "enter" | "return") {
                self.submit_answer_field(request_id, cx);
            } else if event.keystroke.key == "escape" {
                self.cancel_question(request_id, cx);
            } else if event.keystroke.key == "backspace" {
                self.question_answer.draft.pop();
                cx.notify();
            } else if let Some(character) = event.keystroke.key_char.as_deref()
                && !event.keystroke.modifiers.platform
                && !event.keystroke.modifiers.control
                && character != "\n"
            {
                self.question_answer.draft.push_str(character);
                cx.notify();
            }
            return;
        }
        // F-CHAT-16: the model picker's search is a real text field — typing,
        // Backspace and Escape are the field's own job; no raw-key redirect
        // lives here any more.
        if event.keystroke.key == "c"
            && event.keystroke.modifiers.control
            && self.transcript_selection.is_some()
        {
            self.copy_transcript(&CopyTranscript, _window, cx);
        }
    }

    /// F-CHAT-25: the keymap path for Enter while the answer field is
    /// focused (the raw-key fallback lives in `on_composer_key`).
    fn send_answer_action(&mut self, _: &SendAnswer, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(request_id) = self.question_answer.for_request {
            self.submit_answer_field(request_id, cx);
        }
        cx.notify();
    }

    /// F-CHAT-25: the keymap path for Escape while the answer field is
    /// focused.
    fn cancel_answer_action(&mut self, _: &CancelAnswer, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(request_id) = self.question_answer.for_request {
            self.cancel_question(request_id, cx);
        }
        cx.notify();
    }

    /// F-CHAT-25: the typed-answer field of a question, drawn in the dock's
    /// free-text row. Enter sends and Escape withdraws (the
    /// `ChatQuestionAnswer` key context and `on_composer_key`); there are no
    /// buttons.
    fn render_question_answer_row(
        request_id: u64,
        placeholder: String,
        prefill: Option<String>,
        theme: &Theme,
        entity: Entity<Self>,
        question_answer: &QuestionAnswerState,
        caret_visible: bool,
    ) -> AnyElement {
        let typography = theme.typography;
        // The bar always occupies layout, so the answer text does not shift
        // by two pixels every half second as it blinks. An empty field
        // carries it at the placeholder's start (`caret::field_placeholder`,
        // the text-field convention), a draft after its last character.
        let answer_caret = || {
            div()
                .debug_selector(|| "question-answer-caret".into())
                .child(caret::bar(
                    typography.body_line_height,
                    theme.ely.fg,
                    caret_visible,
                ))
                .into_any_element()
        };

        // The field is a display of `question_draft` while it owns focus;
        // clicking it seeds the draft from the declared prefill when
        // nothing has been typed yet.
        div()
            .id(("question-answer-input", request_id))
            .debug_selector(|| "question-answer-input".into())
            .key_context("ChatQuestionAnswer")
            .track_focus(&question_answer.focus)
            .px(px(8.0))
            .py(px(5.0))
            .flex_1()
            .min_w_0()
            .rounded(theme.radii.control)
            .bg(theme.ely.surface)
            .border_1()
            .border_color(if question_answer.for_request == Some(request_id) {
                theme.ely.fg
            } else {
                theme.ely.border
            })
            .text_size(typography.headline)
            .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                let prefill = prefill.clone();
                entity.update(cx, |chat, cx| {
                    chat.focus_question_answer(request_id, prefill, window, cx);
                });
            })
            .flex()
            .items_center()
            // A long answer is clipped from the start, so the tail
            // being typed stays in view (`caret::field_value`); the
            // placeholder keeps its start (`caret::field_placeholder`).
            .overflow_hidden()
            .child(
                if question_answer.draft.is_empty() {
                    caret::field_placeholder(
                        div().text_color(theme.ely.fg_subtle).child(placeholder),
                        Some(answer_caret()),
                    )
                } else {
                    caret::field_value(
                        div()
                            .text_color(theme.ely.fg)
                            .child(question_answer.draft.clone()),
                    )
                }
                .debug_selector(|| "question-answer-text".into()),
            )
            .children((!question_answer.draft.is_empty()).then(answer_caret))
            .into_any_element()
    }

    fn render_plain_text(
        text: String,
        theme: &Theme,
        id: String,
        source_start: usize,
        interaction: Option<&TranscriptInteraction>,
    ) -> AnyElement {
        let styled = StyledText::new(text.clone());
        if let Some(interaction) = interaction {
            TranscriptSelectableText::new(
                ElementId::Name(id.into()),
                styled,
                source_start..source_start + text.len(),
                interaction.clone(),
                theme.ely.active,
                Vec::new(),
            )
            .into_any_element()
        } else {
            styled.into_any_element()
        }
    }

    /// F-CHAT-31: a diff preview for a tool call that changed a file —
    /// removed lines then added lines at each point of divergence, capped
    /// so one huge rewrite cannot make the transcript unusable.
    ///
    /// Each row carries the line number of the file it belongs to, the way
    /// Swift's `ChatDiffPreviewView.row` leads with `String(format: "%3d",
    /// row.lineNumber)`; the header path is a real control that opens the
    /// file, where Swift puts a `Button` calling `openFileReference`; and
    /// the row text is selectable through the transcript's own selection
    /// mechanism, standing in for Swift's `.textSelection(.enabled)`.
    fn render_tool_diff(
        diff: &ToolCallDiff,
        theme: &Theme,
        context: DiffPreviewContext,
    ) -> AnyElement {
        let typography = theme.typography;
        let lines = diff_preview_lines(diff.old_text.as_deref(), &diff.new_text);
        let total = lines.len();
        let added = lines
            .iter()
            .filter(|line| matches!(line, DiffLine::Added { .. }))
            .count();
        let removed = lines
            .iter()
            .filter(|line| matches!(line, DiffLine::Removed { .. }))
            .count();
        let shown = lines
            .into_iter()
            .take(DIFF_PREVIEW_MAX_LINES)
            .collect::<Vec<_>>();
        let DiffPreviewContext {
            id_prefix,
            entity,
            selection,
            scroll: scroll_handle,
        } = context;
        let open_path = diff.path.clone();
        let open_entity = entity.clone();
        let header_id = format!("{id_prefix}-open");
        let header_selector = header_id.clone();
        let counts_selector = format!("{id_prefix}-counts");
        let scroll_id = format!("{id_prefix}-scroll");
        let mut scroll = div()
            .id(SharedString::from(scroll_id))
            .w_full()
            .overflow_x_scroll()
            // A vertical wheel over a diff keeps scrolling the transcript
            // instead of being remapped onto the x-only container.
            .restrict_scroll_to_axis()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.0));
        let overflowing = scroll_handle
            .as_ref()
            .is_some_and(|handle| handle.max_offset().x > Pixels::ZERO);
        if let Some(handle) = &scroll_handle {
            // The overlay bar sits in this bottom room, not over the last
            // row. Reserved whether or not the rows overflow: overflow is
            // known only a frame late, and a row of the virtualized
            // transcript that grew then would make the list jump.
            scroll = scroll
                .track_scroll(handle)
                .pb(px(DIFF_HBAR_HEIGHT - 2.0));
        }
        for (index, line) in shown.iter().enumerate() {
            // Bezel's gallery diff uses a 10% success/danger wash, not the
            // 12% `VEIL_MID` `sirio_theme::diff_*_background` tokens (those
            // stay theme-wide and out of this task's `chat.rs`-only scope),
            // so the wash is built locally from the same solid colour.
            let (prefix, text_color, background) = match line {
                DiffLine::Context { .. } => (" ", theme.ely.fg, None),
                DiffLine::Removed { .. } => (
                    "-",
                    theme.sirio.diff_del,
                    Some(Hsla {
                        a: 0.10,
                        ..theme.sirio.diff_del
                    }),
                ),
                DiffLine::Added { .. } => (
                    "+",
                    theme.sirio.diff_add,
                    Some(Hsla {
                        a: 0.10,
                        ..theme.sirio.diff_add
                    }),
                ),
            };
            // The lockstep diff keeps `old_index`/`new_index` in sync at
            // every `Context` line, so its single stored `number` is both
            // columns there; `Removed`/`Added` exist on only one side.
            let (old_number, new_number) = match line {
                DiffLine::Context { number, .. } => (number.to_string(), number.to_string()),
                DiffLine::Removed { number, .. } => (number.to_string(), String::new()),
                DiffLine::Added { number, .. } => (String::new(), number.to_string()),
            };
            let text = line.text().to_string();
            let body = match selection
                .as_ref()
                .and_then(|selection| selection.line_starts.get(index).copied())
            {
                // The transcript's own selection element, not a second
                // mechanism: the range is expressed in `transcript_text`
                // coordinates, so a drag started on assistant prose and
                // ended on a diff row produces one continuous selection and
                // one Ctrl+C.
                Some(start) => TranscriptSelectableText::new(
                    ElementId::Name(SharedString::from(format!("{id_prefix}-text-{index}"))),
                    StyledText::new(text.clone()),
                    start..start + text.len(),
                    selection
                        .as_ref()
                        .expect("selection present in this arm")
                        .interaction
                        .clone(),
                    theme.ely.active,
                    Vec::new(),
                )
                .into_any_element(),
                None => div().child(text).into_any_element(),
            };
            let row_selector = format!("{id_prefix}-line-{index}");
            let number_selector = format!("{id_prefix}-number-{index}");
            let text_selector = format!("{id_prefix}-text-{index}");
            let mut row = div()
                .id(SharedString::from(row_selector.clone()))
                .debug_selector(move || row_selector.clone())
                .flex()
                .items_start()
                .min_w_full()
                .px(px(10.0))
                .py(px(1.0))
                .font_family(typography.code_family)
                .text_size(typography.scaled(12.0))
                .line_height(typography.scaled(18.0))
                .text_color(text_color)
                .child(
                    // One debug selector spans both columns: existing
                    // callers (F-CHAT-31) address a row's gutter as a
                    // single element, and that selector should not have to
                    // change just because the gutter now has two fields.
                    div()
                        .debug_selector(move || number_selector.clone())
                        .flex_none()
                        .flex()
                        .child(
                            DiffNumberCell {
                                number: old_number,
                                padding: 4.0,
                                theme: *theme,
                            },
                        )
                        .child(
                            DiffNumberCell {
                                number: new_number,
                                padding: 8.0,
                                theme: *theme,
                            },
                        ),
                )
                .child(div().flex_none().w(px(12.0)).child(prefix))
                .child(
                    div()
                        .debug_selector(move || text_selector.clone())
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .child(body),
                );
            if let Some(background) = background {
                row = row.bg(background);
            }
            scroll = scroll.child(row);
        }
        if total > DIFF_PREVIEW_MAX_LINES {
            scroll = scroll.child(
                div()
                    .min_w_full()
                    .text_size(typography.caption2)
                    .text_color(theme.ely.fg_subtle)
                    .px(px(10.0))
                    .child(format!("… {} more lines", total - DIFF_PREVIEW_MAX_LINES)),
            );
        }
        div()
            .w_full()
            // Never the standalone gallery's 760 -- the diff takes the
            // transcript's own width, per `diff_column_width`.
            .max_w(px(diff_column_width(TRANSCRIPT_WIDTH)))
            .flex()
            .flex_col()
            .rounded(theme.radii.code_block)
            .bg(theme.ely.sunken)
            .py(px(6.0))
            .child(
                div()
                    .id(SharedString::from(header_id))
                    .debug_selector(move || header_selector.clone())
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(typography.footnote)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.ely.link)
                    .cursor(CursorStyle::PointingHand)
                    .hover(|style| style.text_color(theme.ely.fg))
                    .px(px(10.0))
                    .pb(px(4.0))
                    .on_click(move |_, _, cx| {
                        open_entity.update(cx, |_, cx| {
                            cx.emit(ChatEvent::OpenFile(open_path.clone()));
                        });
                    })
                    .child(
                        IconElement::new(Icon::File, IconSize::Small).text_color(theme.ely.link),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(diff.path.display().to_string()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(counts_selector.clone()))
                            .debug_selector(move || counts_selector.clone())
                            .flex()
                            .flex_shrink_0()
                            .gap(px(6.0))
                            .child(div().text_color(theme.sirio.diff_add).child(format!("+{added}")))
                            .child(
                                div()
                                    .text_color(theme.sirio.diff_del)
                                    .child(format!("-{removed}")),
                            ),
                    ),
            )
            .child(match scroll_handle {
                None => scroll.into_any_element(),
                Some(handle) => {
                    let bar_id = format!("{id_prefix}-hbar");
                    let mut frame = div().relative().w_full().child(scroll);
                    if overflowing {
                        // Ely's track is absolute along the bottom of its
                        // positioned parent; this wrapper is that parent,
                        // and its press never reaches the diff rows under
                        // it (it would start a transcript selection).
                        frame = frame.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(DIFF_HBAR_HEIGHT))
                                .debug_selector({
                                    let bar_id = bar_id.clone();
                                    move || bar_id.clone()
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .child(ely_gpui_component::layout::Scrollbar::new(
                                    SharedString::from(format!("{bar_id}-track")),
                                    &handle,
                                    gpui::Axis::Horizontal,
                                )),
                        );
                    }
                    // Ely's bar reads last frame's geometry: ask for the
                    // frame that draws it once the rows first lay out wider
                    // than the box, and for the one that redraws it when the
                    // box or its rows change width. Self-limiting.
                    frame = frame.child(crate::scroll::request_frame_when_geometry_moves(
                        &handle,
                        gpui::Axis::Horizontal,
                    ));
                    frame.into_any_element()
                }
            })
            .into_any_element()
    }

    /// F-CHAT-32: an edit tool call ends with an actionable file summary.
    /// The diff remains available above it; this card is the post-hoc path
    /// for opening the file or deliberately discarding the reported change.
    fn render_edit_summary(
        entry: usize,
        diffs: Vec<ToolCallDiff>,
        state: EditSummaryState,
        theme: &Theme,
        entity: Entity<Self>,
    ) -> AnyElement {
        let typography = theme.typography;
        let mut card = div()
            .id(("edit-summary", entry))
            .debug_selector(move || format!("edit-summary-{entry}"))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .rounded(theme.radii.code_block)
            .bg(theme.ely.surface)
            .px(px(CARD_H_PADDING))
            .py(px(CARD_V_PADDING))
            .child(
                div()
                    .text_size(typography.footnote)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.ely.fg_muted)
                    .child(if diffs.len() == 1 {
                        "1 file changed".to_string()
                    } else {
                        format!("{} files changed", diffs.len())
                    }),
            );
        for (index, diff) in diffs.into_iter().enumerate() {
            let path = diff.path;
            let open_path = path.clone();
            let request_path = path.clone();
            let confirm_path = path.clone();
            let reverted = state.reverted_paths.contains(&path);
            let confirming = state.confirming_path.as_ref() == Some(&path);
            let reverting = state.reverting_path.as_ref() == Some(&path);
            let open_entity = entity.clone();
            let request_entity = entity.clone();
            let confirm_entity = entity.clone();
            let cancel_entity = entity.clone();
            let mut row = div().flex().items_center().gap(px(8.0)).child(
                div()
                    .id(format!("edit-summary-open-{entry}-{index}"))
                    .debug_selector(move || format!("edit-summary-open-{entry}-{index}"))
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(typography.footnote)
                    .text_color(theme.ely.link)
                    .cursor(CursorStyle::PointingHand)
                    .hover(|style| style.text_color(theme.ely.fg))
                    .on_click(move |_, _, cx| {
                        open_entity.update(cx, |_, cx| {
                            cx.emit(ChatEvent::OpenFile(open_path.clone()));
                        });
                    })
                    .child(path.display().to_string()),
            );
            if reverted {
                row = row.child(
                    div()
                        .id(format!("edit-summary-reverted-{entry}-{index}"))
                        .debug_selector(move || format!("edit-summary-reverted-{entry}-{index}"))
                        .flex_shrink_0()
                        .text_size(typography.caption2)
                        .text_color(theme.ely.fg_subtle)
                        .child("reverted"),
                );
            } else if confirming {
                row = row
                    .child(
                        div()
                            .id(format!("edit-summary-confirm-{entry}-{index}"))
                            .debug_selector(move || format!("edit-summary-confirm-{entry}-{index}"))
                            .flex_shrink_0()
                            .px(px(7.0))
                            .py(px(4.0))
                            .rounded(theme.radii.control)
                            .text_size(typography.footnote)
                            .text_color(theme.ely.danger)
                            .hover(|style| style.bg(theme.sirio.overlay))
                            .on_click(move |_, _, cx| {
                                confirm_entity.update(cx, |chat, cx| {
                                    chat.confirm_edit_revert(entry, confirm_path.clone(), cx);
                                });
                            })
                            .child("Confirm Revert"),
                    )
                    .child(
                        div()
                            .id(format!("edit-summary-cancel-{entry}-{index}"))
                            .debug_selector(move || format!("edit-summary-cancel-{entry}-{index}"))
                            .flex_shrink_0()
                            .px(px(7.0))
                            .py(px(4.0))
                            .rounded(theme.radii.control)
                            .text_size(typography.footnote)
                            .text_color(theme.ely.fg_subtle)
                            .hover(|style| style.bg(theme.sirio.overlay))
                            .on_click(move |_, _, cx| {
                                cancel_entity.update(cx, |chat, cx| {
                                    chat.cancel_edit_revert(entry, cx);
                                });
                            })
                            .child("Cancel"),
                    );
            } else {
                row = row.child(
                    div()
                        .id(format!("edit-summary-revert-{entry}-{index}"))
                        .debug_selector(move || format!("edit-summary-revert-{entry}-{index}"))
                        .flex_shrink_0()
                        .px(px(7.0))
                        .py(px(4.0))
                        .rounded(theme.radii.control)
                        .text_size(typography.footnote)
                        .text_color(if reverting {
                            theme.ely.fg_subtle
                        } else {
                            theme.ely.danger
                        })
                        .hover(|style| style.bg(theme.sirio.overlay))
                        .on_click(move |_, _, cx| {
                            if !reverting {
                                request_entity.update(cx, |chat, cx| {
                                    chat.request_edit_revert(entry, request_path.clone(), cx);
                                });
                            }
                        })
                        .child(if reverting { "Reverting…" } else { "Revert" }),
                );
            }
            card = card.child(row);
        }
        if let Some(error) = state.revert_error {
            card = card.child(
                div()
                    .id(("edit-summary-error", entry))
                    .debug_selector(move || format!("edit-summary-error-{entry}"))
                    .text_size(typography.caption2)
                    .text_color(theme.ely.danger)
                    .child(error),
            );
        }
        card.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    /// F-CHAT-22, turn half: the single row a folded turn collapses to.
    ///
    /// Swift's `TurnFoldRow` — a chevron, `Turn: <label>`, the turn's clock
    /// time pushed to the right, on a quiet rounded plate — and, as there,
    /// the whole row is the control: clicking anywhere on it re-opens the
    /// turn in place.
    fn render_turn_fold_row(
        turn_id: usize,
        label: String,
        at: String,
        theme: &Theme,
        entity: gpui::Entity<Self>,
    ) -> AnyElement {
        let typography = theme.typography;
        let at_selector = format!("turn-fold-{turn_id}-at");
        div()
            .id(("turn-fold", turn_id))
            .debug_selector(move || format!("turn-fold-{turn_id}"))
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(8.0))
            .py(px(6.0))
            .rounded(theme.radii.code_block)
            .bg(theme.ely.surface)
            .cursor(CursorStyle::PointingHand)
            .hover(|style| style.bg(theme.sirio.overlay))
            .on_click(move |_, _, cx| {
                entity.update(cx, |chat, cx| {
                    chat.toggle_turn_folded(turn_id, cx);
                });
            })
            .child(
                IconElement::new(Icon::ChevronRight, IconSize::XSmall).text_color(theme.ely.fg_subtle),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(typography.footnote)
                    .text_color(theme.ely.fg_muted)
                    .child(format!("Turn: {label}")),
            )
            .child(
                div()
                    .id(SharedString::from(at_selector.clone()))
                    .debug_selector(move || at_selector.clone())
                    .flex_shrink_0()
                    .text_size(typography.caption2)
                    .text_color(theme.ely.fg_subtle)
                    .child(at),
            )
            .into_any_element()
    }

    /// Blink timer tick for the question answer field's caret.
    fn flip_answer_blink(&mut self, cx: &mut Context<Self>) {
        self.answer_blink.flip();
        cx.notify();
    }
}

/// One part of a subagent card as the read row lists it.
fn subagent_part_item(part: &SubagentPart) -> serde_json::Value {
    let mut item = serde_json::Map::new();
    let agent = match part {
        SubagentPart::Prompt { text } => {
            item.insert("kind".into(), "prompt".into());
            item.insert("text".into(), text.clone().into());
            None
        }
        SubagentPart::Call(call) => {
            item.insert("kind".into(), "tool".into());
            item.insert("text".into(), call.title.clone().into());
            item.insert("id".into(), call.id.clone().into());
            item.insert("status".into(), call.status.clone().into());
            let content = visible_text::visible_text(&content_text(&call.content), true);
            if !content.is_empty() {
                item.insert("content".into(), content.into());
            }
            call.agent.as_ref()
        }
        SubagentPart::Text { agent, text, .. } => {
            item.insert("kind".into(), "text".into());
            item.insert("text".into(), text.clone().into());
            agent.as_ref()
        }
        SubagentPart::Thought { agent, text, open } => {
            item.insert("kind".into(), "thought".into());
            item.insert("text".into(), text.clone().into());
            item.insert("open".into(), (*open).into());
            agent.as_ref()
        }
    };
    if let Some(agent) = agent {
        item.insert("agent".into(), agent.clone().into());
    }
    serde_json::Value::Object(item)
}

/// Debug builds only, the control socket's readouts of when a row happened. A `user` row has
/// `at`, Unix seconds, when the turn was asked; an `assistant` row has `at`, when the reply
/// began, and `model`, the one its header names; a `thought` row has `durationMs`, once it has
/// ended. A value that is not known is not in the row: rows hold strings, so its absence is how
/// the socket says null.
#[cfg(debug_assertions)]
fn entry_time_columns(entry: &Entry, row: &mut BTreeMap<String, String>) {
    match entry {
        Entry::User { at: Some(at), .. } => {
            row.insert("at".into(), at.timestamp().to_string());
        }
        Entry::Assistant { meta, .. } => {
            if let Some(at) = meta.at {
                row.insert("at".into(), at.timestamp().to_string());
            }
            if let Some(model) = &meta.model {
                row.insert("model".into(), model.clone());
            }
        }
        Entry::Thought {
            duration_ms: Some(duration_ms),
            ..
        } => {
            row.insert("durationMs".into(), duration_ms.to_string());
        }
        _ => {}
    }
}

fn control_entry_row(entry: &Entry) -> BTreeMap<String, String> {
    let mut row = BTreeMap::new();
    match entry {
        Entry::User { text, .. } => {
            row.insert("kind".into(), "user".into());
            row.insert("text".into(), text.clone());
        }
        Entry::Assistant { text, .. } => {
            row.insert("kind".into(), "assistant".into());
            row.insert("text".into(), text.clone());
        }
        Entry::Thought { text, .. } => {
            row.insert("kind".into(), "thought".into());
            row.insert("text".into(), text.clone());
        }
        Entry::ToolCall {
            id,
            title,
            status,
            expanded,
            ..
        } => {
            row.insert("kind".into(), "tool".into());
            row.insert("id".into(), id.clone());
            row.insert("text".into(), title.clone());
            row.insert("status".into(), status.clone());
            row.insert("expanded".into(), expanded.to_string());
        }
        Entry::SubagentTask {
            id,
            title,
            status,
            expanded,
            parts,
            ..
        } => {
            row.insert("kind".into(), "tool".into());
            row.insert("id".into(), id.clone());
            row.insert("text".into(), title.clone());
            row.insert("status".into(), status.clone());
            row.insert("expanded".into(), expanded.to_string());
            let items: Vec<serde_json::Value> = parts.iter().map(subagent_part_item).collect();
            row.insert(
                "items".into(),
                serde_json::to_string(&items).unwrap_or_else(|_| "[]".into()),
            );
        }
        Entry::Permission {
            request_id,
            resolved,
            expired,
            dismissed,
            withdrawn,
            ..
        } => {
            row.insert("kind".into(), "permission".into());
            row.insert("id".into(), request_id.to_string());
            row.insert(
                "status".into(),
                if *dismissed {
                    "cancelled".into()
                } else if *withdrawn {
                    "withdrawn".into()
                } else if *expired {
                    "expired".into()
                } else if resolved.is_some() {
                    "selected".into()
                } else {
                    "pending".into()
                },
            );
        }
        Entry::Plan { entries, approval } => {
            row.insert("kind".into(), "plan".into());
            row.insert(
                "text".into(),
                entries
                    .iter()
                    .map(|entry| format!("{} · {}", entry.status, entry.content))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            // The approval a plan waits on is a request like any other: its
            // handle and its state, so a control client can answer it
            // (`surface.chat.permission`) without guessing.
            if let Some(approval) = approval {
                row.insert("id".into(), approval.request_id.to_string());
                row.insert(
                    "status".into(),
                    if approval.withdrawn {
                        "withdrawn".into()
                    } else if approval.expired {
                        "expired".into()
                    } else if approval.resolved.is_some() {
                        "selected".into()
                    } else {
                        "pending".into()
                    },
                );
            }
        }
        Entry::Elicitation { request_id, .. } => {
            row.insert("kind".into(), "elicitation".into());
            row.insert("id".into(), request_id.to_string());
            question_dock::elicitation_control_row(entry, &mut row);
        }
        Entry::TurnFooter(text) => {
            row.insert("kind".into(), "turn".into());
            row.insert("text".into(), text.clone());
        }
        Entry::Notice { text, kind } => {
            row.insert("kind".into(), kind.stored().into());
            row.insert("text".into(), text.clone());
        }
        Entry::RewindPreview { .. } => {
            row.insert("kind".into(), "rewind-preview".into());
        }
        Entry::RewindReport { .. } => {
            row.insert("kind".into(), "rewind-report".into());
        }
        Entry::CommandOutput {
            command,
            text,
            report,
        } => {
            row.insert("kind".into(), "command-output".into());
            row.insert("command".into(), command.clone());
            row.insert("text".into(), text.clone());
            if let Some(report) = report {
                let now = chrono::Local::now();
                row.insert(
                    "card".into(),
                    usage_card::card_lines(report, &now).join("\n"),
                );
                row.insert("headline".into(), usage_card::headline(report, &now));
            }
        }
        Entry::Shell(block) => {
            row.insert("kind".into(), "shell".into());
            row.insert("command".into(), block.command.clone());
            row.insert("status".into(), block.status().into());
            if let Some(exit) = block.exit() {
                row.insert("exit".into(), exit.to_string());
            }
            row.insert("sent".into(), block.sent.to_string());
            if let Some(caption) = block.caption() {
                row.insert("caption".into(), caption.into());
            }
            row.insert("lines".into(), block.total_lines().to_string());
            if let Some(control) = block.fold_control() {
                row.insert("control".into(), control);
            }
            if let Some(note) = block.note() {
                row.insert("note".into(), note);
            }
            row.insert("expanded".into(), block.expanded.to_string());
            row.insert("output".into(), block.drawn_output().to_string());
        }
        Entry::Error { message, .. } => {
            row.insert("kind".into(), "error".into());
            row.insert("text".into(), message.clone());
        }
    }
    row
}

impl Chat {
    // --- Read-only status, for the shell's activity indicators (sidebar
    // dot / tab checkmark / Sessions view) — P28. Added at the end of this
    // impl block, touching no existing line, so it stays out of the way of
    // whatever else is in flight here. The shell polls these fresh every
    // render, the same as it does `Theme::get(cx)`; nothing is cached.

    /// Whether a turn is currently streaming in.
    pub fn is_streaming(&self) -> bool {
        self.streaming
    }

    /// Whether at least one turn has completed.
    pub fn has_completed_turn(&self) -> bool {
        self.has_completed_turn
    }

    /// Whether the transcript holds a question nobody has answered: the one the
    /// dock draws. A turn that asks stays streaming until the answer comes, so
    /// this is what tells a chat waiting on the user from one that is working.
    pub fn awaits_user(&self) -> bool {
        self.entries.iter().any(question_dock::is_open)
    }

    /// The CLI state the claim and the Trace card read: the raw one, except
    /// that a turn the CLI started on its own reads as `idle`, or as
    /// `requires_action` while a card is open (it gets no trace wait of its
    /// own, so `running` would draw the user's old turn as Live).
    fn deciding_cli_state(&self) -> Option<sirio_chat::CliState> {
        match self.cli_state {
            Some(sirio_chat::CliState::Running) if self.cli_unprompted => Some(if self.awaits_user() {
                sirio_chat::CliState::RequiresAction
            } else {
                sirio_chat::CliState::Idle
            }),
            state => state,
        }
    }

    /// The CLI's own account of its session, once it has sent one.
    pub fn cli_state(&self) -> Option<sirio_chat::CliState> {
        self.cli_state
    }

    /// The state the Trace card's title and pill show: the latest turn's, under
    /// the CLI's own (`trace::headline_state`). `None` before any turn.
    pub fn trace_headline(&self) -> Option<trace::TurnState> {
        self.trace
            .latest()
            .map(|turn| trace::headline_state(turn.state(), self.deciding_cli_state()))
    }

    /// What the chat claims about itself. The chat derives it from its turns:
    /// waiting on the user while a streaming turn holds an open question,
    /// running while the turn streams, done once a turn has completed,
    /// nothing before that. The CLI's own state overrides that only when it
    /// says more than the turns do: `running` (a background agent works past
    /// the turn's `result`) and `requires_action` (the CLI waits on something
    /// the turn does not show). `idle` overrides nothing: it can arrive before
    /// the turn's held `TurnEnded`, or from a turn already over while a queued
    /// one streams, and the turns then decide, so the status never reads Done
    /// between two Running stretches. An open card outranks `running`: the
    /// user is still asked, whatever else the CLI is doing.
    ///
    /// A turn the CLI began on its own (`cli_unprompted`) does not count: it
    /// reads as before the CLI's states, so a Monitor's every event is no stop.
    pub fn claim(&self) -> Option<ChatClaim> {
        match self.deciding_cli_state() {
            None | Some(sirio_chat::CliState::Idle) => {
                if self.is_streaming() {
                    Some(if self.awaits_user() {
                        ChatClaim::NeedsInput
                    } else {
                        ChatClaim::Running
                    })
                } else if self.has_completed_turn() {
                    Some(ChatClaim::Done)
                } else {
                    None
                }
            }
            Some(sirio_chat::CliState::Running) => Some(if self.awaits_user() {
                ChatClaim::NeedsInput
            } else {
                ChatClaim::Running
            }),
            Some(sirio_chat::CliState::RequiresAction) => Some(ChatClaim::NeedsInput),
        }
    }
}

impl Focusable for Chat {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.composer_field.read(cx).focus_handle(cx)
    }
}

/// The tooltip a command row carries: its description, trimmed, or nothing
/// when the agent published none — an empty tooltip is a blank card that
/// pops up for no reason.
/// The rows the thinking picker offers: the agent's own answer first, then
/// the CLI's own three, in the order it names them. The list is
/// [`THINKING_DISPLAYS`] rather than a copy of it, so a CLI that grows a
/// fourth grows a row here and not a silent gap.
fn thinking_rows() -> impl Iterator<Item = Option<&'static str>> {
    std::iter::once(None).chain(THINKING_DISPLAYS.iter().map(|value| Some(*value)))
}

/// A wire value as the picker spells it. A value this build has not met is
/// shown as the CLI spells it rather than dropped: an odd row beats a gap.
fn thinking_display_name(value: &str) -> &str {
    match value {
        "summarized" => "Summarized",
        "highlights" => "Highlights",
        "omitted" => "Hidden",
        other => other,
    }
}

fn slash_option_tooltip(description: &str) -> Option<SharedString> {
    let description = description.trim();
    (!description.is_empty()).then(|| SharedString::from(description.to_owned()))
}

/// The mode that runs every tool without asking — Claude Code's spelling,
/// on both of its transports. The one mode confirmed before it applies.
const BYPASS_PERMISSIONS_MODE: &str = "bypassPermissions";

impl Render for Chat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ely::sync_theme_if_changed(cx);
        let _perf = sirio_perf::span("Chat.render", cx.entity_id().as_u64());
        self.widgets.note_window(window.window_handle());
        if self.widgets.has_waiting_read() {
            // A page was read before this chat had a window. `McpWidget::new` needs `&mut
            // Window` and this render holds the chat, so the build runs after it.
            let chat = cx.entity();
            window.defer(cx, move |window, cx| {
                chat.update(cx, |chat, cx| chat.build_waiting_widgets(window, cx));
            });
        }
        self.settle_background_popover(window, cx);
        // Read before any loader renews this view's lease.
        if sirio_perf::enabled() && crate::motion::Painter::of(cx).woken(cx) {
            sirio_perf::event("motion.Chat.woken", cx.entity_id().as_u64());
        }
        sirio_perf::event("Chat.entries", self.entries.len() as u64);
        // Where the reader left the tail, for the jump button's count. Only a field is updated:
        // no notify and no frame requested, so a chat nobody touches costs nothing more. A count
        // that changes is drawn with the rows that change it.
        self.left_tail_at =
            jump::reconcile(self.left_tail_at, self.at_newest_row(), self.entries.len());
        // A drag that ended with no drop and no release reaching the composer (a
        // capture listener swallowed the release, or a button other than Left came
        // up, which clears the drag) would leave the field pinned.
        if self.composer_drag.as_ref().is_some_and(|drag| drag.dragged) && !cx.has_active_drag() {
            cx.defer_in(window, |chat, _, cx| chat.finish_composer_drag(cx));
        }
        // The responses painted from here on refill it.
        self.transcript_links.borrow_mut().clear();
        // So do the action buttons.
        #[cfg(debug_assertions)]
        self.action_bounds.borrow_mut().clear();
        // Quoting asked for the composer's focus: this render has the window to give it in.
        if std::mem::take(&mut self.composer_focus_wanted) {
            cx.defer_in(window, |chat, window, cx| chat.focus_composer(window, cx));
        }
        // Fetched fresh every frame from the global, so a change of
        // appearance is picked up without the chat surface holding a stale
        // copy — never `Theme::dark()`, never a field.
        let theme = *Theme::get(cx);
        let transcript_theme = theme;
        // Built before the element tree borrows `cx`: the Cluster orb leases
        // the shared animation clock through the view being rendered.
        let generating_orb = self
            .streaming
            .then(|| crate::loading::thinking_indicator("chat-generating-orb", &theme, window, cx));
        // The row processor outlives this frame, so it owns a copy of the theme
        // (`transcript_theme`); the transient spinner above borrows the original.
        let entity = cx.entity();
        let transcript_ranges = self.transcript_entry_ranges();
        // F-CHAT-22, turn half: resolved once per frame, not once per drawn
        // row — segmenting the transcript is O(entries), and the virtualizer
        // calls its row processor separately for every visible index.
        let turn_roles = turn_row_roles(&self.entries, &self.folded_turns);
        // Likewise which rows draw an action row, and the one that draws it always.
        let actions_frame = self.actions_frame();
        let transcript_focus = self.transcript_focus.clone();
        // The answer field's caret, resolved before the tree is built so the
        // card and the composer agree within one frame.
        let answer_focused = self.question_answer.focus.is_focused(window);
        caret::schedule(
            &mut self.answer_blink,
            answer_focused,
            Self::flip_answer_blink,
            cx,
        );
        self.answer_caret_visible = answer_focused && self.answer_blink.visible();
        // The open question's dock, drawn above the queue and the composer;
        // its selection and focus follow the question first.
        let question_view = question_dock::question_view(&self.entries);
        self.sync_question_dock(question_view.as_ref(), window, cx);
        let dock = question_view.map(|view| self.render_question_dock(view, &theme, cx));
        // F-CHAT-13: captured once per render, same as Swift's `canAcceptDrop`
        // — a permission-wait that starts mid-drag simply means the next
        // render (the composer disabling itself already forces one) stops
        // offering the drop target.
        let can_accept_drop = self.can_accept_drop();
        let transcript_context_menu = self
            .transcript_context_menu
            .get()
            .map(|_| self.render_transcript_context_menu(cx));
        let bypass_dialog = self.render_bypass_dialog(cx);
        let session_placement = self.session_panel_placement();
        let docked_panel = matches!(session_placement, Some(session_panel::Placement::Docked))
            .then(|| self.render_session_panel(&session_panel::Placement::Docked, &theme, cx));
        let overlaid_panel = match &session_placement {
            Some(placement @ session_panel::Placement::Overlay(_)) => {
                Some(self.render_session_panel(placement, &theme, cx))
            }
            _ => None,
        };

        div()
            .id("chat-root")
            .debug_selector(|| "chat-root".into())
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .bg(theme.ely.surface)
            .on_action(cx.listener(Self::send_action))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::copy_transcript))
            .on_action(cx.listener(Self::paste_composer))
            .on_action(cx.listener(Self::popup_previous))
            .on_action(cx.listener(Self::popup_next))
            .on_action(cx.listener(Self::cycle_mode))
            .on_action(cx.listener(Self::popup_accept))
            .on_action(cx.listener(Self::send_answer_action))
            .on_action(cx.listener(Self::cancel_answer_action))
            .on_action(cx.listener(Self::leave_answer_action))
            .on_key_down(cx.listener(Self::on_composer_key))
            .when(can_accept_drop, |this| {
                this.on_drop(cx.listener(Self::drop_external_paths))
            })
            .child(div().w_full().flex_1().min_h_0().flex().flex_row().child(div().flex_1().min_w_0().h_full().child(
                ely_gpui_component::chat::ChatContainer::new(
div().size_full().min_h_0().relative().flex().flex_col().items_center()
                .child(
                div()
                    .id("chat-transcript")
                    .debug_selector(|| "chat-transcript".into())
                    .w_full()
                    .max_w(px(TRANSCRIPT_WIDTH))
                    .px(px(composer_row::TRANSCRIPT_PAD_X))
                    .py(px(28.0))
                    .flex_1()
                    .flex()
                    // The jump-to-latest disc is laid inside, over the list.
                    .relative()
                    .key_context("ChatTranscript")
                    .track_focus(&self.transcript_focus)
                    .on_action(cx.listener(Self::copy_transcript))
                    .on_key_down(cx.listener(Self::on_transcript_key))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            // The reply under the pointer heard the press first.
                            let link = this
                                .pressed_link
                                .take()
                                .filter(|(at, _)| *at == event.position)
                                .and_then(|(_, link)| link);
                            this.open_transcript_context_menu(event.position, link, window, cx);
                        }),
                    )
                    .child(
                        list(
                            self.list_state.clone(),
                            cx.processor(move |this, entry_index: usize, window, cx| {
                                // The body's follow pin + scrollbar need per-entry state;
                                // created on first draw so a restored chat pays nothing
                                // until a thought is opened.
                                if let Some(Entry::Thought { open, .. }) =
                                    this.entries.get(entry_index)
                                {
                                    let streaming = this.thought_is_streaming(entry_index);
                                    if open.get(streaming) {
                                        this.thought_scroll
                                            .entry(entry_index)
                                            .or_insert_with(thought::ThoughtScroll::new);
                                    }
                                }
                                // Execute wells: handle persistente per isolare
                                // la wheel interna dalla lista esterna.
                                this.ensure_tool_output_scroll_for_entry(entry_index);
                                // F-CHAT-22, turn half: a turn the reader
                                // folded stands in for itself with one row. Resolved before
                                // the tool-call grouping below, because a
                                // folded turn hides its tool calls too.
                                match turn_roles
                                    .get(entry_index)
                                    .cloned()
                                    .unwrap_or(TurnRowRole::Normal)
                                {
                                    TurnRowRole::Hidden => {
                                        return div()
                                            .id(this.row_id(entry_index, cx))
                                            .into_any_element();
                                    }
                                    TurnRowRole::Fold { turn_id, label, at } => {
                                        return div()
                                            .id(this.row_id(entry_index, cx))
                                            .w_full()
                                            .max_w(px(TRANSCRIPT_WIDTH))
                                            .pb(px(TURN_BOTTOM_PADDING))
                                            .child(Chat::render_turn_fold_row(
                                                turn_id,
                                                label,
                                                at,
                                                &transcript_theme,
                                                entity.clone(),
                                            ))
                                            .into_any_element();
                                    }
                                    // The footer of a closed turn keeps its
                                    // hairline-and-timestamp look and is the
                                    // way to fold it; the fold row is the
                                    // way back.
                                    TurnRowRole::Refoldable { turn_id } => {
                                        let refold_entity = entity.clone();
                                        let source_start = transcript_ranges
                                            .get(entry_index)
                                            .map(|range| range.start)
                                            .unwrap_or(0);
                                        return div()
                                            .id(this.row_id(entry_index, cx))
                                            .w_full()
                                            .max_w(px(TRANSCRIPT_WIDTH))
                                            .pb(px(TURN_BOTTOM_PADDING))
                                            .child(
                                                div()
                                                    .id(("turn-refold", turn_id))
                                                    .debug_selector(move || {
                                                        format!("turn-refold-{turn_id}")
                                                    })
                                                    .w_full()
                                                    .cursor(CursorStyle::PointingHand)
                                                    .on_click(move |_, _, cx| {
                                                        refold_entity.update(cx, |chat, cx| {
                                                            chat.toggle_turn_folded(turn_id, cx);
                                                        });
                                                    })
                                                    .children(
                                                        this.entries.get(entry_index).cloned().map(
                                                            |entry| {
                                                                Chat::render_entry(entry, transcript::TranscriptRowContext {
    index: entry_index, id: this.row_id(entry_index, cx), chat: entity.clone(),
    focus: transcript_focus.clone(), source_start,
    actions: this.entries.get(entry_index).and_then(|real| actions_frame.row(entry_index, real)),
    edit_summary: None, thought_streaming: this.thought_is_streaming(entry_index),
    thought_scroll: &this.thought_scroll, tool_output_scroll: &this.tool_output_scroll,
    day_heading: None, agent_id: this.agent_id.as_deref(), agent_name: &this.agent_badge_name(),
    user_name: this.user_display_name(),
    drawn: None,
}, &transcript_theme, &mut *window, &mut *cx)
                                                            },
                                                        ),
                                                    ),
                                            )
                                            .into_any_element();
                                    }
                                    TurnRowRole::Normal => {}
                                }
                                // The limit card stands on its warning notice's row, and the error
                                // row of the turn that failed with it is not drawn.
                                if let Some(role) = this.limit_card_role(entry_index) {
                                    let row_id = this.row_id(entry_index, cx);
                                    if role == LimitCardRole::Covered {
                                        return div().id(row_id).into_any_element();
                                    }
                                    let Some((phase, until)) =
                                        this.limit_card_frame(cx.background_executor().now())
                                    else {
                                        return div().id(row_id).into_any_element();
                                    };
                                    let source_start = transcript_ranges
                                        .get(entry_index)
                                        .map(|range| range.start)
                                        .unwrap_or(0);
                                    let interaction = TranscriptInteraction {
                                        chat: entity.clone(),
                                        focus: transcript_focus.clone(),
                                        entry: entry_index,
                                        painted: source_start,
                                    };
                                    let words = this
                                        .limit_card
                                        .as_ref()
                                        .map(|card| card.sentence.clone())
                                        .unwrap_or_default();
                                    let name = limit_card::accessible_name(&words);
                                    let sentence = Chat::render_plain_text(
                                        words,
                                        &transcript_theme,
                                        format!("limit-card-text-{entry_index}"),
                                        source_start,
                                        Some(&interaction),
                                    );
                                    let retry_entity = entity.clone();
                                    return div()
                                        .id(row_id.clone())
                                        .w_full()
                                        .max_w(px(TRANSCRIPT_WIDTH))
                                        .pb(px(10.0))
                                        .child(limit_card::render(
                                            phase,
                                            until,
                                            name,
                                            sentence,
                                            row_id,
                                            move |_, cx| {
                                                retry_entity
                                                    .update(cx, |chat, cx| chat.retry_limit_card(cx))
                                            },
                                            &transcript_theme,
                                        ))
                                        .into_any_element();
                                }
                                // F-CHAT-22: a run of consecutive tool
                                // calls renders as one bordered box, keyed
                                // to the run's last index. Every other
                                // index in that run is "swallowed" — an
                                // empty row — since the list requires one
                                // measured row per index but the box lives
                                // only at the tail. A lone call is its own
                                // box with one row (the gallery's rule),
                                // and consecutive same-verb calls fold.
                                if let Some((start, end)) =
                                    tool_call_run_bounds_inclusive(&this.entries, entry_index)
                                {
                                    if entry_index != end {
                                        return div()
                                            .id(this.row_id(entry_index, cx))
                                            .into_any_element();
                                    }
                                    let members: Vec<(usize, usize, Entry)> = (start..=end)
                                        .filter_map(|index| {
                                            this.entries.get(index).cloned().map(|entry| {
                                                let source_start = transcript_ranges
                                                    .get(index)
                                                    .map(|range| range.start)
                                                    .unwrap_or(0);
                                                (index, source_start, entry)
                                            })
                                        })
                                        .collect();
                                    for (member_index, _, _) in &members {
                                        this.ensure_tool_output_scroll_for_entry(*member_index);
                                    }
                                    // Bezel Transcript pattern §2: a tool
                                    // run sits 8px from the prose that
                                    // follows it, tighter than the 10px
                                    // between turns elsewhere in the list.
                                    let run = this.render_tool_run(
                                        members,
                                        transcript_focus.clone(),
                                        &transcript_theme,
                                        entity.clone(),
                                    );
                                    // A slot's prepaint reports its place inside this item, and
                                    // this probe is where the item begins.
                                    let probe = this.widget_item_probe(start, end);
                                    return div()
                                        .id(this.row_id(entry_index, cx))
                                        .w_full()
                                        .max_w(px(TRANSCRIPT_WIDTH))
                                        .pb(px(8.0))
                                        .children(probe)
                                        .child(run)
                                        .into_any_element();
                                }
                                let source_start = transcript_ranges
                                    .get(entry_index)
                                    .map(|range| range.start)
                                    .unwrap_or(0);
                                // A live reply draws what its reveal has come to, and asks for
                                // the next frame while it is behind: `None` draws `document`.
                                let drawn = this.reveal_row(entry_index, window, cx);
                                this.entries
                                    .get(entry_index)
                                    .map(Entry::clone_for_draw)
                                    .map(|entry| {
                                        let bottom_padding =
                                            if matches!(entry, Entry::TurnFooter(_)) {
                                                TURN_BOTTOM_PADDING
                                            } else {
                                                10.0
                                            };
                                        // The heading is the processor's to
                                        // pass in: it holds `&this.entries`.
                                        let day_heading = match this.entries.get(entry_index) {
                                            Some(Entry::User { .. }) => {
                                                transcript::heading_for(&this.entries, entry_index)
                                            }
                                            _ => None,
                                        };
                                        let body = Chat::render_entry(entry, transcript::TranscriptRowContext {
    index: entry_index, id: this.row_id(entry_index, cx), chat: entity.clone(),
    focus: transcript_focus.clone(), source_start,
    actions: this.entries.get(entry_index).and_then(|real| actions_frame.row(entry_index, real)),
    edit_summary: this.edit_summaries.get(&entry_index).cloned(), thought_streaming: this.thought_is_streaming(entry_index),
    thought_scroll: &this.thought_scroll, tool_output_scroll: &this.tool_output_scroll,
    day_heading, agent_id: this.agent_id.as_deref(), agent_name: &this.agent_badge_name(),
    user_name: this.user_display_name(),
    drawn,
}, &transcript_theme, &mut *window, &mut *cx)
                                        .into_any_element();
                                        div()
                                            .id(this.row_id(entry_index, cx))
                                            .w_full()
                                            .max_w(px(TRANSCRIPT_WIDTH))
                                            .pb(px(bottom_padding))
                                            .child(body)
                                            .into_any_element()
                                    })
                                    .unwrap_or_else(|| div().into_any_element())
                            }),
                        )
                        .with_sizing_behavior(ListSizingBehavior::Auto)
                        .flex_grow_1(),
                    )
                    .child(self.render_jump_to_latest(cx))
                    // After the list and its disc, so both have prepainted: places the
                    // widgets, which are separate X windows over the rows.
                    .child(self.widget_sweep(cx)),
            )
            // #239: the generating spinner, transient by construction. It is a
            // sibling of the transcript rather than an entry in it: the list is
            // virtualized off `entries.len()`, so a pseudo-entry would have to
            // be spliced in and out every turn and could be persisted or
            // duplicated. Living outside the list makes "never part of the
            // transcript" structural instead of a rule to maintain.
            .when_some(generating_orb, |this, orb| {
                this.child(
                    div()
                        .id("chat-generating-spinner")
                        .debug_selector(|| "chat-generating-spinner".into())
                        .w_full()
                        .max_w(px(TRANSCRIPT_WIDTH))
                        // Four pixels in from the transcript column's left edge,
                        // short of the text, which is padded further in, and
                        // lifted off the band's top rule: it reads as the run's
                        // status, not as the start of the next transcript row.
                        .pl(px(4.0))
                        .pt(px(6.0))
                        .pb(px(8.0))
                        // The transient row is the thought header's indicator —
                        // orb, `Thinking` — so a run in progress has one shape
                        // whether or not a thought has arrived.
                        .child(
                            div()
                                .self_start()
                                .debug_selector(|| "chat-generating-indicator".into())
                                .child(
                                    ely_gpui_component::chat::ThinkingIndicator::new(
                                        "chat-generating-indicator",
                                    )
                                    .glyph(orb),
                                ),
                        ),
                )
            })

            // Sirio's own scrollbar over the list, on the root's right edge and
            // as tall as the list's viewport (the transcript's own top
            // padding below the root's top edge).
            .child(list_scroll::list_scrollbar(
                "chat-transcript",
                px(28.0),
                &self.list_state,
                &self.transcript_bar,
                &theme,
            ))
            // The turn rail, over the root's left margin; last, so it sits
            // above everything it is laid over.
            .child(self.render_turn_rail(&theme, cx))
            // A narrow chat's session column, over the transcript's right
            // edge and above the composer, which this area ends above.
            .children(overlaid_panel)

                ).composer_full_bleed().composer(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    // The dock and the queue are cards in the reading column,
                    // above the band: the slot no longer pads its sides (the
                    // band must run edge to edge), so they keep the band's own
                    // side padding, each with its 8px above the band.
                    .child(
                        div()
                            .w_full()
                            .px(px(composer_row::BAND_PAD_X))
                            .flex()
                            .flex_col()
                            .items_center()
                            // F-CHAT-26: the question dock. It exists exactly while
                            // a question is open and is the one place it is answered.
                            .children(dock)
                            // #159: nothing is drawn between the composer card and
                            // the bottom of the pane. The working directory used to
                            // sit here as a centred caption, duplicating what the
                            // worktree selection already says — the same chrome #151
                            // dropped from the sidebar rows. `agent_cwd` itself stays:
                            // it is load-bearing for prompt content, mention
                            // resolution and the ACP client's launch directory.
                            //
                            // D-CHAT-03: the queue sits between the transcript and
                            // the card, where Zed keeps its queued messages — what
                            // sends next reads above what is being typed, not
                            // tucked under it. Drawn only while something is queued.
                            .when(!self.queue.is_empty(), |this| {
                                this.child(self.render_queue(&theme, cx))
                            })
                            // The CLI's retry of a request or its newest notification:
                            // after the queue, directly above the composer card.
                            .children(self.render_status_line(&theme)),
                    )
                    .child(self.render_composer(&theme, window, cx)),
            )
            ))
            .children(docked_panel))
            // Measures the chat's width; paints nothing.
            .child(self.render_session_panel_probe(cx))
            .child({
                // F-CHAT-13: the "Drop files to attach" overlay, matching
                // Swift's `ChatPaneView` — invisible by default, revealed by
                // gpui's own `drag_over` style refinement while an
                // `ExternalPaths` drag sits over the pane. Not drawn at all
                // while the composer can't accept input, matching the
                // top-level `on_drop` binding just above.
                let marker = theme.ely.fg;
                let overlay = div()
                    .id("chat-drop-overlay")
                    .debug_selector(|| "chat-drop-overlay".into())
                    .invisible()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme.radii.composer)
                    .border_1()
                    .border_color(marker)
                    .bg(theme.sirio.overlay)
                    .child(
                        div()
                            .id("chat-drop-overlay-label")
                            .debug_selector(|| "chat-drop-overlay-label".into())
                            .text_color(theme.ely.fg)
                            .child("Drop files to attach"),
                    );
                if can_accept_drop {
                    overlay.drag_over::<ExternalPaths>(|style, _, _, _| style.visible())
                } else {
                    overlay
                }
            })
            .children(transcript_context_menu)
            .children(bypass_dialog)
    }
}

fn now_hhmm() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

/// F-CHAT-16: the model picker's search predicate — trimmed, lowercased,
/// substring match against name/id/description; matches Swift's
/// `ModelPickerFilter.filter` exactly (order-preserving, pure, an empty
/// query keeps every model).
fn model_query_matches(option: &ModelOption, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    option.name.to_lowercase().contains(&query)
        || option.id.to_lowercase().contains(&query)
        || option
            .description
            .as_deref()
            .is_some_and(|description| description.to_lowercase().contains(&query))
}

/// Human label for a non-`EndTurn` stop reason, stated in the turn footer so
/// an abnormal end never reads as an ordinary completion. The protocol's own
/// Debug strings are "Cancelled", "Refusal", "MaxTokens", "MaxTurnRequests".
fn turn_end_label(reason: &str) -> &'static str {
    match reason {
        "Cancelled" => "cancelled",
        "Refusal" => "refused to continue",
        "MaxTokens" => "stopped at the token limit",
        "MaxTurnRequests" => "stopped at the turn-request limit",
        _ => "ended",
    }
}

fn default_agent_cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir())
}

/// The reference `FileMentionIndex`: a synchronous, capped filesystem walk
/// over the chat's working directory. Hidden files and the usual noise
/// directories are skipped; the query is a case-insensitive substring match;
/// basename-prefix matches rank first; the result is capped at 8 paths.
fn mention_candidates_on_disk(cwd: &Path, query: &str) -> Vec<String> {
    const SCAN_CAP: usize = 5000;
    const IGNORED_DIRECTORIES: [&str; 4] = [".git", "node_modules", ".build", "DerivedData"];

    let mut relative_paths = Vec::new();
    let mut scanned = 0;
    let mut stack: Vec<PathBuf> = vec![cwd.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            scanned += 1;
            if scanned > SCAN_CAP {
                return finish_mention_matches(relative_paths, query);
            }
            let path = entry.path();
            let file_name = entry.file_name();
            let name = file_name.to_string_lossy();
            let is_hidden = name.starts_with('.');
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                if is_hidden || IGNORED_DIRECTORIES.contains(&name.as_ref()) {
                    continue;
                }
                stack.push(path);
            } else if file_type.is_file()
                && !is_hidden
                && let Ok(relative) = path.strip_prefix(cwd)
            {
                // Mention paths are `@`-token text and agent-side references,
                // so they always use forward slashes regardless of the host
                // filesystem's separator.
                relative_paths.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    finish_mention_matches(relative_paths, query)
}

fn finish_mention_matches(mut relative_paths: Vec<String>, query: &str) -> Vec<String> {
    let lowered = query.to_lowercase();
    let matches: Vec<String> = relative_paths
        .drain(..)
        .filter(|path| lowered.is_empty() || path.to_lowercase().contains(&lowered))
        .collect();
    let mut ranked = matches;
    ranked.sort_by(|a, b| {
        let a_prefix = a
            .rsplit('/')
            .next()
            .unwrap_or(a)
            .to_lowercase()
            .starts_with(&lowered);
        let b_prefix = b
            .rsplit('/')
            .next()
            .unwrap_or(b)
            .to_lowercase()
            .starts_with(&lowered);
        b_prefix.cmp(&a_prefix).then_with(|| a.cmp(b))
    });
    ranked.truncate(8);
    ranked
}

/// F-CHAT-22: the `[start, end]` bounds (inclusive) of the consecutive run
/// of `Entry::ToolCall` entries that `index` belongs to — `(index, index)`
/// for a lone call. Returns `None` only for an index that isn't a tool call
/// at all.
fn tool_call_run_bounds_inclusive(entries: &[Entry], index: usize) -> Option<(usize, usize)> {
    if !matches!(entries.get(index), Some(Entry::ToolCall { .. })) {
        return None;
    }
    let mut start = index;
    while start > 0 && matches!(entries.get(start - 1), Some(Entry::ToolCall { .. })) {
        start -= 1;
    }
    let mut end = index;
    while matches!(entries.get(end + 1), Some(Entry::ToolCall { .. })) {
        end += 1;
    }
    Some((start, end))
}

/// F-CHAT-22: the fold row's label is the turn's opening question, clipped.
/// Swift's `Turn.label` takes `String(line.prefix(60))`.
const TURN_LABEL_MAX_CHARS: usize = 60;

/// F-CHAT-22: one segmented turn — the contiguous entries between two turn
/// footers. `footer` is `None` for the trailing, still-open turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TurnSegment {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) footer: Option<usize>,
}

impl TurnSegment {
    /// Swift's `!turn.items.isEmpty`: a turn whose only entry is its own
    /// footer has nothing to fold away.
    fn has_body(&self) -> bool {
        self.footer != Some(self.start)
    }
}

/// Splits the transcript into turns at each [`Entry::TurnFooter`], the way
/// Swift's `TimelineBuilder.segment` splits at each `.turnDivider`. The
/// footer belongs to the turn it closes; a trailing run with no footer is
/// the open turn, and is only recorded when it actually has entries.
fn segment_turns(entries: &[Entry]) -> Vec<TurnSegment> {
    let mut turns = Vec::new();
    let mut start = 0usize;
    for (index, entry) in entries.iter().enumerate() {
        if matches!(entry, Entry::TurnFooter(_)) {
            turns.push(TurnSegment {
                start,
                end: index,
                footer: Some(index),
            });
            start = index + 1;
        }
    }
    if start < entries.len() {
        turns.push(TurnSegment {
            start,
            end: entries.len() - 1,
            footer: None,
        });
    }
    turns
}

/// F-CHAT-22's fold POLICY: which turns the reader may fold. Nothing folds
/// by itself — Swift's `TimelineBuilder` folded every turn older than the
/// last two, so sending a prompt closed the conversation above it; here a
/// turn folds only when the reader clicks its footer.
///
/// A turn may be folded when it is *closed* (it has a footer — a turn still
/// being answered is never taken away from the reader) and when it has a
/// body worth hiding.
fn turn_is_foldable(turns: &[TurnSegment], position: usize) -> bool {
    turns.get(position).is_some_and(|turn| {
        turn.footer.is_some() && turn.has_body()
    })
}

/// The fold row's label: the first line of the turn's first user message,
/// clipped to [`TURN_LABEL_MAX_CHARS`]. Swift's `Turn.label`, including its
/// `"Turn"` fallback for a turn that opened without one.
fn turn_label(entries: &[Entry], turn: &TurnSegment) -> String {
    for index in turn.start..=turn.end {
        if let Some(Entry::User { text, .. }) = entries.get(index) {
            // A prompt that opens with a quote is labelled by what was typed after it, or by the
            // quote's first line when nothing was: not by the block's `>` markers.
            return quote::headline(text)
                .chars()
                .take(TURN_LABEL_MAX_CHARS)
                .collect();
        }
    }
    "Turn".to_string()
}

/// F-CHAT-22: what the virtualized transcript list should draw at one entry
/// index once turn folding is applied.
///
/// The list keeps exactly one row per entry, so a folded turn cannot delete
/// rows; it draws its stand-in at the turn's first index and reports every
/// other index as [`Self::Hidden`] — the same trick the tool-call group
/// already uses for a run's non-tail members.
#[derive(Clone, Debug, PartialEq, Eq)]
enum TurnRowRole {
    Normal,
    Hidden,
    /// The collapsed stand-in for a turn the reader folded. `turn_id` is the
    /// turn's footer index, its identity in `folded_turns`.
    Fold {
        turn_id: usize,
        label: String,
        at: String,
    },
    /// The footer of a closed turn drawn in full: clicking it folds the
    /// turn.
    Refoldable {
        turn_id: usize,
    },
}

/// One [`TurnRowRole`] per entry, computed once per frame.
fn turn_row_roles(entries: &[Entry], folded: &BTreeSet<usize>) -> Vec<TurnRowRole> {
    let turns = segment_turns(entries);
    let mut roles = vec![TurnRowRole::Normal; entries.len()];
    for (position, turn) in turns.iter().enumerate() {
        if !turn_is_foldable(&turns, position) {
            continue;
        }
        let turn_id = turn.end;
        if !folded.contains(&turn_id) {
            roles[turn_id] = TurnRowRole::Refoldable { turn_id };
            continue;
        }
        let label = turn_label(entries, turn);
        let at = match entries.get(turn_id) {
            Some(Entry::TurnFooter(text)) => text.clone(),
            _ => String::new(),
        };
        for role in &mut roles[turn.start..=turn.end] {
            *role = TurnRowRole::Hidden;
        }
        roles[turn.start] = TurnRowRole::Fold { turn_id, label, at };
    }
    roles
}

/// F-CHAT-31: one line of a diff preview.
///
/// `number` is the line's position in the file it belongs to — the *new*
/// file for context and added lines, the *old* file for removed ones —
/// exactly as Swift's `ChatDiffPreviewRow.lineNumber` is assigned
/// (`newIndex + 1` / `oldIndex + 1`) before `ChatDiffPreviewView.row` prints
/// it with `String(format: "%3d", …)`. Without it a reader has no way to
/// say *where* in the file a proposed change lands.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DiffLine {
    Context { number: usize, text: String },
    Removed { number: usize, text: String },
    Added { number: usize, text: String },
}

impl DiffLine {
    fn text(&self) -> &str {
        match self {
            Self::Context { text, .. } | Self::Removed { text, .. } | Self::Added { text, .. } => {
                text
            }
        }
    }
}

/// Caps the number of diff lines rendered in the transcript; a full-file
/// rewrite should not make the transcript unusable.
const DIFF_PREVIEW_MAX_LINES: usize = 60;

/// The floor of each of a diff preview's two line-number columns (old, then
/// new). Swift reserves 30pt for a `%3d` field plus 8pt of trailing padding;
/// four digits is the realistic worst case in a file this preview would
/// ever show. The width drawn is [`DiffNumberCell`]'s: four digits measured
/// in the current code family and size, plus the cell's own padding, never
/// under this.
const DIFF_GUTTER_WIDTH: f32 = 34.0;

/// One line-number cell of a diff preview. A component rather than a plain
/// `div` so that it can measure its digits with the window's text system when
/// it is laid out: the column follows the font pair and the interface size
/// instead of assuming Geist Mono's advances.
#[derive(IntoElement)]
struct DiffNumberCell {
    number: String,
    /// The cell's trailing padding, counted in its width.
    padding: f32,
    theme: Theme,
}

impl RenderOnce for DiffNumberCell {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let typography = self.theme.typography;
        let digits = window
            .text_system()
            .layout_line(
                "0000",
                typography.scaled(12.0),
                &[gpui::TextRun {
                    len: 4,
                    font: gpui::font(typography.code_family),
                    color: self.theme.ely.fg,
                    ..Default::default()
                }],
                None,
            )
            .width;
        let width = (f32::from(digits).ceil() + self.padding).max(DIFF_GUTTER_WIDTH);
        div()
            .w(px(width))
            .pr(px(self.padding))
            .flex()
            .justify_end()
            .whitespace_nowrap()
            .text_color(self.theme.ely.fg_subtle)
            .child(self.number)
    }
}

/// The gallery's standalone Diff pattern is drawn at 760. Recorded so the
/// number in the spec has a home in the code, and so the rule below can say
/// what it is *not* doing. Read only by the regression test guarding that
/// rule, hence the lint allowance.
#[allow(dead_code)]
const DIFF_STANDALONE_REFERENCE: f32 = 760.0;

/// A diff inside the transcript uses the width it is given. It never forces
/// the standalone 760 -- the transcript column is narrower, and a diff that
/// overflowed it would scroll the whole turn sideways.
fn diff_column_width(available: f32) -> f32 {
    available
}

/// Height of the diff preview's horizontal scrollbar track: twice Ely's
/// `scrollbar_thickness` (6 px), which is how tall its track is.
const DIFF_HBAR_HEIGHT: f32 = 12.0;

/// Everything a drawn diff preview needs beyond the diff itself (F-CHAT-31).
struct DiffPreviewContext {
    /// Stable prefix for this preview's interactive element ids, unique
    /// across the transcript so two previews never collide.
    id_prefix: String,
    /// The chat the header's open-file click emits through.
    entity: Entity<Chat>,
    /// `Some` when this diff belongs to a top-level transcript entry, whose
    /// [`ToolCallPlainText`] projection defines the selection coordinate
    /// space its rows live in. The nested subagent card passes `None`: its
    /// entry's `plain_text` arm lists only child titles and statuses, so
    /// there is no honest offset to anchor a selection at, and inventing one
    /// would make Ctrl+C copy text that is not what the highlight covers.
    selection: Option<DiffPreviewSelection>,
    /// Persistent horizontal scroll state; `Some` draws a visible scrollbar.
    scroll: Option<ScrollHandle>,
}

struct DiffPreviewSelection {
    interaction: TranscriptInteraction,
    /// Absolute transcript offset of each drawn preview line, in order.
    line_starts: Vec<usize>,
}

/// The plain-text projection of one tool-call entry, kept as lines rather
/// than one string so a caller can address a single line inside it.
///
/// [`Entry::plain_text`] joins these with `"\n"` to contribute this entry's
/// slice of the transcript's global selection coordinate space, and
/// [`Chat::render_tool_diff`] reads `diff_starts` to anchor each *drawn*
/// diff row in that same space (F-CHAT-31). One producer for both is the
/// whole point: a selection highlight painted over a diff row and the text
/// `selected_transcript_text` copies for that highlight cannot drift apart
/// if neither side is allowed its own idea of what the text is.
struct ToolCallPlainText {
    lines: Vec<String>,
    /// Index into `lines` of the first *preview* line (i.e. past the
    /// `diff: <path>` header line) of each diff, in `content` order.
    diff_starts: Vec<usize>,
}

impl ToolCallPlainText {
    fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Byte offset of `lines[index]` within [`Self::text`].
    fn offset_of(&self, index: usize) -> usize {
        self.lines[..index.min(self.lines.len())]
            .iter()
            .map(|line| line.len() + 1)
            .sum()
    }

    /// Absolute transcript offsets of the `ordinal`-th diff's drawn preview
    /// lines, given where this entry starts in the transcript.
    fn diff_line_starts(&self, ordinal: usize, entry_start: usize, count: usize) -> Vec<usize> {
        let Some(first) = self.diff_starts.get(ordinal).copied() else {
            return Vec::new();
        };
        (0..count)
            .map(|offset| entry_start + self.offset_of(first + offset))
            .collect()
    }
}

/// The same reported data feeds painting and Unicode selection offsets.
fn project_tool_content(
    content: &[ToolCallContentInfo],
    raw_input: Option<&str>,
    raw_output: Option<&str>,
) -> Vec<ToolCallContentInfo> {
    let mut projected = Vec::with_capacity(content.len() + 2);
    if let Some(arguments) = raw_input.filter(|text| !text.is_empty()) {
        projected.push(ToolCallContentInfo::Text(arguments.to_owned()));
    }
    projected.extend_from_slice(content);
    if let Some(result) = raw_output.filter(|text| !text.is_empty())
        && !content
            .iter()
            .any(|item| matches!(item, ToolCallContentInfo::Text(text) if text == result))
    {
        projected.push(ToolCallContentInfo::Text(result.to_owned()));
    }
    projected
}

fn tool_call_plain_text(
    title: &str,
    status: &str,
    content: &[ToolCallContentInfo],
    locations: &[ToolCallLocationInfo],
) -> ToolCallPlainText {
    let mut lines = vec![format!("{title}\n{status}")];
    let mut diff_starts = Vec::new();
    for item in content {
        match item {
            ToolCallContentInfo::Text(text) => lines.push(text.clone()),
            ToolCallContentInfo::Diff(diff) => {
                lines.push(format!("diff: {}", diff.path.to_string_lossy()));
                diff_starts.push(lines.len());
                lines.extend(
                    diff_preview_lines(diff.old_text.as_deref(), &diff.new_text)
                        .into_iter()
                        .take(DIFF_PREVIEW_MAX_LINES)
                        .map(|line| line.text().to_string()),
                );
            }
            ToolCallContentInfo::Other => {}
        }
    }
    for location in locations {
        lines.push(location.path.to_string_lossy().into_owned());
    }
    ToolCallPlainText { lines, diff_starts }
}

/// Builds a readable diff preview without a full LCS diff: matching lines
/// stay in context, a mismatch emits the old line then the new line at the
/// point where the two texts diverge.
fn diff_preview_lines(old_text: Option<&str>, new_text: &str) -> Vec<DiffLine> {
    let old_lines = split_diff_lines(old_text.unwrap_or(""));
    let new_lines = split_diff_lines(new_text);
    let mut rows = Vec::new();
    let mut old_index = 0;
    let mut new_index = 0;
    while old_index < old_lines.len() || new_index < new_lines.len() {
        if old_index < old_lines.len()
            && new_index < new_lines.len()
            && old_lines[old_index] == new_lines[new_index]
        {
            rows.push(DiffLine::Context {
                number: new_index + 1,
                text: old_lines[old_index].clone(),
            });
            old_index += 1;
            new_index += 1;
        } else {
            if old_index < old_lines.len() {
                rows.push(DiffLine::Removed {
                    number: old_index + 1,
                    text: old_lines[old_index].clone(),
                });
                old_index += 1;
            }
            if new_index < new_lines.len() {
                rows.push(DiffLine::Added {
                    number: new_index + 1,
                    text: new_lines[new_index].clone(),
                });
                new_index += 1;
            }
        }
    }
    rows
}

fn split_diff_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// The chevron for the composer's picker chips (mode, model, effort).
///
/// The shared `ChevronDown` SVG rather than the old `⌄` text glyph: a text
/// glyph rides the font baseline and sat low next to its label, while the
/// icon paints from its own centered box, so it sits on the row's optical
/// center beside the text.
fn picker_chevron(theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .child(IconElement::new(Icon::ChevronDown, IconSize::XSmall).text_color(theme.ely.fg_subtle))
}

/// What a test elsewhere in this crate needs to stand a chat up, give it a
/// transcript and feed it the agent's trace: `Chat::new`, `handle_event` and
/// the transcript's rows are private to this module.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use gpui::TestAppContext;

    /// The globals a drawn chat reads.
    pub(crate) fn prepare(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
    }

    /// A chat that never connects, so no subprocess runs and nothing expires.
    pub(crate) fn offline_chat(cx: &mut Context<Chat>) -> Chat {
        Chat::new(
            Some(LaunchSpec::Acp(AgentCommand::new(
                "/definitely/missing/sirio-acp-agent",
            ))),
            std::env::temp_dir(),
            cx,
        )
    }

    /// The agent reports `event`, as the transport does.
    pub(crate) fn feed(chat: &mut Chat, event: TraceEvent, cx: &mut Context<Chat>) {
        chat.handle_event(sirio_chat::ChatEvent::Trace(event), cx);
    }

    /// The user sends `text`: a user message and a turn on its way.
    pub(crate) fn submit(chat: &mut Chat, text: &str, cx: &mut Context<Chat>) {
        chat.submit_turn(text.to_string(), Vec::new(), Vec::new(), cx);
    }

    /// `count` assistant lines, so a reveal has somewhere to scroll.
    pub(crate) fn answers(chat: &mut Chat, count: usize) {
        for line in 0..count {
            let text = format!("answer line {line}");
            chat.push_entry(Entry::Assistant {
                document: parse_chat_markdown(&text),
                text,
                stream: None,
                meta: ReplyMeta::default(),
            });
        }
    }

    /// The transcript row of a subagent's `Agent` call; returns its index.
    pub(crate) fn agent_row(chat: &mut Chat, id: &str, title: &str) -> usize {
        chat.push_entry(Entry::SubagentTask {
            id: id.into(),
            title: title.into(),
            status: "Completed".into(),
            parts: Vec::new(),
            expanded: false,
            by_parent: false,
            duration_ms: None,
        });
        chat.entries.len() - 1
    }

    /// A new conversation: the chat forgets its transcript and its trace.
    pub(crate) fn new_conversation(chat: &mut Chat, cx: &mut Context<Chat>) {
        chat.new_conversation(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{FileDropEvent, Modifiers, TestAppContext, VisualTestContext, size};
    use sirio_chat::{EffortChoice, SpanKind, TimeoutOperation, TurnOutcome};
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    #[gpui::test]
    async fn acp_redraw_trace_names_notifications_without_recording_content(
        cx: &mut TestAppContext,
    ) {
        use std::time::Duration;
        const CHILD: &str = "SIRIO_PERF_ACP_TRACE_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let directory = std::env::temp_dir().join(format!(
                "sirio-acp-trace-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
            ));
            std::fs::create_dir(&directory).unwrap();
            let path = directory.join("events.tsv");
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "chat::tests::acp_redraw_trace_names_notifications_without_recording_content",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("SIRIO_PERF_TRACE", &path)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let trace = std::fs::read_to_string(path).unwrap();
            assert_eq!(
                trace.matches("\tevent\tnotify.Chat.acp_message\t").count(),
                2
            );
            assert_eq!(
                trace.matches("\tevent\tnotify.Chat.acp_thought\t").count(),
                2
            );
            // Ely indicators use GPUI animations, not a Painter lease; the
            // redraw/content contract below does not depend on an indicator
            // engine.
            assert_eq!(
                trace
                    .matches("\tevent\trequest_frame.Chat.thought_follow\t")
                    .count(),
                1,
                "the initial overflow needs one correction; stable frames need none"
            );
            assert!(!trace.contains("private-fixture-content"));
            for name in [
                "TranscriptText.request_layout",
                "TranscriptText.prepaint",
                "TranscriptText.paint",
                "TranscriptText.paint_selection",
                "TranscriptText.prepare_input",
                "TranscriptText.paint_styled",
                "Chat.render_entry",
            ] {
                assert!(
                    trace.contains(&format!("\tspan\t{name}\t")),
                    "missing {name}"
                );
            }
            return;
        }
        sirio_perf::init();
        let (chat, cx) = spinner_test_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::AgentMessageChunk("private-fixture-content".into()),
                cx,
            );
            chat.handle_event(
                sirio_chat::ChatEvent::ThoughtChunk("private-fixture-content".into()),
                cx,
            );
            chat.handle_event(
                sirio_chat::ChatEvent::AgentMessageChunk("private-fixture-content".into()),
                cx,
            );
            chat.streaming = true;
            chat.handle_event(
                sirio_chat::ChatEvent::ThoughtChunk("private-fixture-content\n".repeat(100)),
                cx,
            );
        });
        refresh_frame(cx);
        cx.executor().advance_clock(Duration::from_millis(40));
        cx.run_until_parked();
        refresh_frame(cx);
        sirio_perf::event("test.acp_trace.complete", 0);
        let path = std::env::var_os("SIRIO_PERF_TRACE").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if std::fs::read_to_string(&path)
                .unwrap_or_default()
                .contains("test.acp_trace.complete")
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "trace writer did not flush"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A model that offers no effort retires the selector rather than
    /// opening an empty one. The levels are the model's own, so this is a
    /// state a plain model switch reaches (Claude's Haiku advertises no
    /// effort at all), not an edge case only a broken agent produces.
    #[gpui::test]
    async fn a_selector_with_no_levels_is_no_selector(cx: &mut TestAppContext) {
        let (chat, cx) = spinner_test_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::Effort(EffortOption {
                    option_id: "effort".into(),
                    name: Some("Effort".into()),
                    current_value: Some("xhigh".into()),
                    choices: vec![EffortChoice {
                        value: "xhigh".into(),
                        name: "Extra high".into(),
                    }],
                }),
                cx,
            );
            assert!(chat.effort.is_some(), "a model with a level has a picker");
            chat.handle_event(
                sirio_chat::ChatEvent::Effort(EffortOption {
                    option_id: "effort".into(),
                    name: Some("Effort".into()),
                    current_value: Some("default".into()),
                    choices: Vec::new(),
                }),
                cx,
            );
            assert!(chat.effort.is_none(), "a model with no level has none");
        });
    }

    fn spinner_test_chat(cx: &mut TestAppContext) -> (Entity<Chat>, &mut VisualTestContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            );
            chat.has_completed_turn = true;
            chat
        });
        cx.update(|window, _| window.refresh());
        (chat, cx)
    }

    /// #239 piece 2: the spinner must leave when a turn *completes*, driven
    /// through the real fixture agent rather than by setting the flag — the
    /// flag is what the earlier tests pin, and a flag can be right while the
    /// path that clears it is not.
    #[gpui::test]
    async fn the_spinner_leaves_when_a_real_turn_completes(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let fixture_dir = dir.0.to_str().expect("fixture dir is utf-8").to_string();
        let (chat, cx) = chat_view(cx, &["staged", &fixture_dir]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "hello");
        cx.simulate_keystrokes("enter");
        pump_chat_until(cx, &chat, |chat| chat.streaming);
        refresh_frame(cx);

        assert!(
            cx.debug_bounds("chat-generating-spinner").is_some(),
            "the spinner is up as soon as the turn starts"
        );

        std::fs::write(dir.0.join("go"), "go").expect("write go file");
        pump_chat_until(cx, &chat, |chat| !chat.streaming);
        refresh_frame(cx);

        assert!(
            cx.debug_bounds("chat-generating-spinner").is_none(),
            "and gone once the turn has ended"
        );
    }

    pub(super) const CHAT_FIXTURE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/chat_fixture.py"
    );

    /// Scratch directory shared between a test and the fixture subprocess;
    /// removed when the test finishes.
    pub(super) struct TempDir(pub(super) PathBuf);

    impl TempDir {
        pub(super) fn new() -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let unique = COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("sirio-chat-test-{}-{unique}", std::process::id()));
            std::fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Pumps both executors — with real sleeps, virtual-clock advances, and
    /// `run_until_parked` — until `condition` holds over the chat's own
    /// state, or the budget is exhausted. A drawn test that skips this loop
    /// can pass on timing luck; every test below goes through it.
    pub(super) fn pump_chat_until(
        cx: &VisualTestContext,
        chat: &gpui::Entity<Chat>,
        condition: impl FnMut(&Chat) -> bool,
    ) {
        pump_chat_until_within(cx, chat, 600, condition);
    }

    /// [`pump_chat_until`] with a budget of its own: `rounds` rounds of at
    /// least 10 ms of real time each, for a wait on a real process that a
    /// loaded machine is slow to start.
    pub(super) fn pump_chat_until_within(
        cx: &VisualTestContext,
        chat: &gpui::Entity<Chat>,
        rounds: usize,
        mut condition: impl FnMut(&Chat) -> bool,
    ) {
        cx.cx.executor().allow_parking();
        for _ in 0..rounds {
            if chat.read_with(&cx.cx, |chat, _| condition(chat)) {
                return;
            }
            cx.cx
                .executor()
                .advance_clock(std::time::Duration::from_secs(1));
            std::thread::sleep(std::time::Duration::from_millis(10));
            cx.cx.run_until_parked();
        }
        let summary = chat.read_with(&cx.cx, |chat, _| {
            let entries = chat
                .entries
                .iter()
                .map(|entry| match entry {
                    Entry::Error { message, .. } => format!("Error({message})"),
                    other => format!("{other:?}"),
                })
                .collect::<Vec<_>>()
                .join(" | ");
            format!(
                "client={} streaming={} connecting={} entries=[{entries}]",
                chat.client.is_some(),
                chat.streaming,
                chat.connecting
            )
        });
        panic!("chat condition never became true within the pump budget: {summary}");
    }

    /// A freshly drawn frame, so `debug_bounds` reads state that actually
    /// rendered rather than the last stale frame.
    pub(super) fn refresh_frame(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    }

    pub(super) fn chat_view<'a>(
        cx: &'a mut TestAppContext,
        fixture_args: &[&str],
    ) -> (gpui::Entity<Chat>, &'a mut VisualTestContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        let args = fixture_args.to_vec();
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut command = AgentCommand::new("python3").arg(CHAT_FIXTURE);
            for arg in &args {
                command = command.arg(*arg);
            }
            Chat::from_test_command(LaunchSpec::Acp(command), std::env::temp_dir(), cx)
        });
        (chat, cx)
    }

    /// A chat on the given transport that never connects: state-only, so
    /// rewind tests need no subprocess. `Chat::new` without
    /// `start_connection` leaves `client` empty, which is exactly the
    /// "before it connects" surface the affordance check must handle.
    fn chat_with_transport(launch: LaunchSpec, cx: &mut TestAppContext) -> Entity<Chat> {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, _) =
            cx.add_window_view(|_, cx| Chat::new(Some(launch), std::env::temp_dir(), cx));
        chat
    }

    /// A drawn chat that never connects: no subprocess, so nothing expires
    /// the questions a test pushes and no connection error lands in the
    /// transcript.
    pub(super) fn offline_chat_view(
        cx: &mut TestAppContext,
    ) -> (Entity<Chat>, &mut VisualTestContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        cx.add_window_view(|_, cx| {
            Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            )
        })
    }

    pub(super) fn focus_composer(chat: &Entity<Chat>, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            let handle = chat.read(cx).composer_field.read(cx).focus_handle(cx);
            handle.focus(window, cx);
        });
        cx.run_until_parked();
    }

    fn dock_is_focused(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| chat.read(cx).question_dock.focus.is_focused(window))
    }

    pub(super) fn composer_is_focused(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| {
            chat.read(cx)
                .composer_field
                .read(cx)
                .focus_handle(cx)
                .contains_focused(window, cx)
        })
    }

    /// A question with listed answers and a typed one.
    pub(super) fn open_question_with_free_text(request_id: u64) -> Entry {
        Entry::Permission {
            request_id,
            title: "Which color?".into(),
            prompt: "Which color should the button be?".into(),
            options: question_dock::answer_options(&["Blue", "Green"]),
            text_input: Some(AnswerTextInput {
                placeholder: None,
                prefill: None,
            }),
            is_question: true,
            resolved: None,
            expired: false,
            dismissed: false,
            withdrawn: false,
            detail: None,
        }
    }

    /// A native chat with one sent turn: a user entry whose checkpoint id
    /// came from the current connection, plus canned answers for the
    /// preview and the confirm calls `request_rewind_preview` /
    /// `confirm_rewind` make.
    fn native_chat_with_one_turn(cx: &mut TestAppContext) -> Entity<Chat> {
        let chat = chat_with_transport(
            LaunchSpec::Claude(sirio_chat::ClaudeLaunch::new("claude")),
            cx,
        );
        chat.update(cx, |chat, _| {
            chat.push_entry(Entry::User {
                text: "fix the bug".into(),
                at: None,
            });
            if let Some(slot) = chat.turn_message_ids.last_mut() {
                *slot = Some("uuid-1".into());
            }
            let answer = Ok(RewindAnswer {
                can_rewind: true,
                files: vec!["/repo/a.rs".into(), "/repo/b.rs".into()],
                insertions: 12,
                deletions: 4,
                skipped_links: 0,
                error: None,
            });
            chat.test_rewind_preview_answer = Some(answer.clone());
            chat.test_rewind_confirm_answer = Some(answer);
        });
        chat
    }

    /// A native chat whose one turn came from the database, not this
    /// connection: the entry is there but no checkpoint id names it.
    fn native_chat_with_restored_transcript(cx: &mut TestAppContext) -> Entity<Chat> {
        let chat = chat_with_transport(
            LaunchSpec::Claude(sirio_chat::ClaudeLaunch::new("claude")),
            cx,
        );
        chat.update(cx, |chat, _| {
            chat.push_entry(Entry::User {
                text: "fix the bug".into(),
                at: None,
            });
        });
        chat
    }

    /// A native chat whose agent answers the preview with `canRewind:
    /// false`: checkpointing is off, so there is nothing to confirm.
    fn native_chat_that_refuses_rewind(cx: &mut TestAppContext) -> Entity<Chat> {
        let chat = chat_with_transport(
            LaunchSpec::Claude(sirio_chat::ClaudeLaunch::new("claude")),
            cx,
        );
        chat.update(cx, |chat, _| {
            chat.push_entry(Entry::User {
                text: "fix the bug".into(),
                at: None,
            });
            if let Some(slot) = chat.turn_message_ids.last_mut() {
                *slot = Some("uuid-1".into());
            }
            chat.test_rewind_preview_answer = Some(Ok(RewindAnswer {
                can_rewind: false,
                files: Vec::new(),
                insertions: 0,
                deletions: 0,
                skipped_links: 0,
                error: Some("File checkpointing is not enabled".into()),
            }));
        });
        chat
    }

    #[gpui::test]
    async fn the_rewind_action_appears_only_where_it_can_work(cx: &mut TestAppContext) {
        // Three conditions, each its own reason to hide it: a transport
        // that cannot rewind, a turn from a previous connection whose
        // checkpoints this process never took, and a turn in flight.
        let acp = chat_with_transport(LaunchSpec::Acp(AgentCommand::new("x")), cx);
        assert!(!acp.read_with(cx, |chat, _| chat.rewind_available_for_turn(0)));

        let native = native_chat_with_one_turn(cx);
        assert!(native.read_with(cx, |chat, _| chat.rewind_available_for_turn(0)));

        native.update(cx, |chat, _| chat.streaming = true);
        assert!(
            !native.read_with(cx, |chat, _| chat.rewind_available_for_turn(0)),
            "a turn in flight is writing the files a rewind would restore"
        );

        let restored = native_chat_with_restored_transcript(cx);
        assert!(
            !restored.read_with(cx, |chat, _| chat.rewind_available_for_turn(0)),
            "a turn this connection never sent has no checkpoint to name"
        );
    }

    #[gpui::test]
    async fn confirming_a_preview_reports_what_was_restored(cx: &mut TestAppContext) {
        let chat = native_chat_with_one_turn(cx);
        chat.update(cx, |chat, cx| chat.request_rewind_preview(0, cx));
        cx.run_until_parked();
        let preview = chat.read_with(cx, |chat, _| chat.last_entry_text());
        assert!(
            preview.contains("2 files"),
            "the preview counts them: {preview}"
        );
        assert!(preview.contains("+12"), "and the lines: {preview}");

        chat.update(cx, |chat, cx| chat.confirm_rewind(cx));
        cx.run_until_parked();
        let report = chat.read_with(cx, |chat, _| chat.last_entry_text());
        assert!(report.contains("Restored 2 files"), "{report}");
        assert!(
            report.contains("/repo/a.rs"),
            "the report names them, so the reader can check: {report}"
        );
    }

    #[gpui::test]
    async fn a_refusal_states_the_reason_and_offers_nothing(cx: &mut TestAppContext) {
        let chat = native_chat_that_refuses_rewind(cx);
        chat.update(cx, |chat, cx| chat.request_rewind_preview(0, cx));
        cx.run_until_parked();
        let entry = chat.read_with(cx, |chat, _| chat.last_entry_text());
        assert!(
            entry.contains("File checkpointing is not enabled"),
            "{entry}"
        );
        assert!(
            !chat.read_with(cx, |chat, _| chat.has_pending_rewind()),
            "nothing to confirm"
        );
    }

    /// `up`/`down` drive a picker while one is open and are the field's own
    /// vertical motion otherwise — the handlers propagate when no popup is
    /// on screen, so gpui reaches the field's binding next.
    #[gpui::test]
    async fn arrows_move_the_caret_when_no_popup_is_open(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        focus_and_type(cx, "one");
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("two");
        cx.run_until_parked();
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "one
two"
        );
        let end = chat.read_with(&cx.cx, |chat, _| chat.draft_caret);
        cx.simulate_keystrokes("up");
        cx.run_until_parked();
        let moved = chat.read_with(&cx.cx, |chat, _| chat.draft_caret);
        assert!(
            moved < end,
            "up without a popup moves the caret to the first row ({moved} < {end})"
        );
        assert!(chat.read_with(&cx.cx, |chat, _| chat.entries.is_empty()));
    }

    pub(super) fn focus_and_type(cx: &mut VisualTestContext, text: &str) {
        let composer = cx.debug_bounds("composer").expect("the composer is drawn");
        cx.simulate_click(composer.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input(text);
    }

    /// A draft longer than the composer is wide must wrap onto a second line
    /// inside the card, not run out past its right border. Every draft text
    /// run is a flex item in the wrapping `composer-input` row, and a flex
    /// item's default `min-width: auto` pins it to its own max-content width
    /// — one unbroken sentence measures far wider than the card and simply
    /// overflows it, taking the caret with it onto a line of its own.
    #[gpui::test]
    async fn a_long_draft_wraps_inside_the_composer_instead_of_overflowing_it(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        // The app's real captured running size, the width the overflow was
        // reported at.
        cx.simulate_resize(size(px(1715.0), px(972.0)));
        refresh_frame(cx);

        focus_and_type(
            cx,
            "Correggi un bug che si presenta nell'editor: il cursore di battitura \
             non lampeggia e non si muove",
        );
        refresh_frame(cx);

        let card = cx
            .debug_bounds("composer")
            .expect("the composer card is drawn");
        let input = cx
            .debug_bounds("composer-input")
            .expect("the composer input row is drawn");
        let idle_height = input.size.height;

        assert!(
            input.origin.x + input.size.width <= card.origin.x + card.size.width,
            "the field must stay inside the composer card, not spill past its              right edge: input={input:?} card={card:?}"
        );

        focus_and_type(cx, &"word ".repeat(200));
        refresh_frame(cx);
        let input = cx
            .debug_bounds("composer-input")
            .expect("the composer input row is drawn");
        assert!(
            input.size.height > idle_height,
            "typing 200 words grows the field: before={idle_height:?} after={input:?}"
        );
    }

    /// The insertion caret marks the exact character position, so it must sit
    /// flush against the character it follows. The draft used to be split
    /// into flex items around the caret (`composer-input` carried a 4px
    /// `gap_x` for chips, and flex gap applies between *every* adjacent
    /// pair), which pushed the bar a phantom space away from the last typed
    /// character. Now one `ComposerText` element paints the bar itself, at
    /// the text layout's own position for the caret index; the headless text
    /// system stubs every glyph at one width (see `conformance.rs`), so this
    /// checks the layout contract — the bar ends where the run ends — and
    /// not glyph-level alignment, which only a screenshot can.
    /// A draft that wraps keeps its caret on the text: the end-of-draft bar
    /// used to be a separate flex item after the text run, and a wrapped
    /// item in a `flex_wrap` row lands on a row of its own — the bar dropped
    /// to an empty third line below the draft. The bar is now painted by the
    /// text element at the layout position of its last character, so it sits
    /// inside the run's bounds on the last wrapped line, and a caret moved
    /// back into the run sits on the first line.
    /// The composer has always *had* a selection — `SelectLeft`,
    /// `SelectRight` and `SelectAll` all mutate it, and `delete_selected`
    /// acts on it — but nothing ever drew it. Select-all followed by one
    /// keystroke therefore replaced the entire draft with no on-screen sign
    /// that anything had been selected: a destructive edit with an
    /// invisible precondition. The fill is painted by the text element, one
    /// quad per wrapped line, behind the text it covers.
    /// F-CHAT-25's answer field takes typed characters through
    /// `on_composer_key`, so it is a text field by every measure except the
    /// one the user checks: it drew no insertion bar at all.
    #[gpui::test]
    async fn the_question_answer_field_draws_a_caret_while_it_holds_focus(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["question"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "which color?");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        resolved: None,
                        expired: false,
                        ..
                    }
                )
            })
        });
        refresh_frame(cx);

        let field = cx
            .debug_bounds("question-answer-input")
            .expect("the pending question offers a text answer field");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        refresh_frame(cx);

        assert!(
            cx.debug_bounds("question-answer-caret").is_some(),
            "a field that accepts typing must show where the next character lands"
        );
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.answer_caret_visible),
            "and the bar must be lit while the field holds focus, not merely \
             present in layout"
        );
    }

    /// #159/Task 7: the retired animated border used to be the last
    /// transcript-width element laid out at a *fixed* 720px, holding a
    /// narrow pane open. With the border gone, the composer itself must
    /// still track the narrow pane the same way idle or streaming.
    #[gpui::test]
    async fn a_narrow_pane_draws_no_rotating_border(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &[]);
        cx.simulate_resize(size(px(595.0), px(600.0)));
        refresh_frame(cx);

        let idle_card = cx.debug_bounds("composer").expect("the composer is drawn");
        assert!(
            idle_card.size.width < px(TRANSCRIPT_WIDTH),
            "fixture invariant: the pane must be narrower than the transcript \r
             width for this test to exercise anything: {idle_card:?}"
        );

        chat.update(cx, |chat, cx| {
            chat.streaming = true;
            cx.notify();
        });
        refresh_frame(cx);

        let streaming_card = cx.debug_bounds("composer").expect("the composer is drawn");
        assert_eq!(
            streaming_card, idle_card,
            "the composer's border tracks the narrow pane the same way idle \
             or streaming, not held open at the transcript width: \
             idle={idle_card:?} streaming={streaming_card:?}"
        );
    }

    /// #168: a transcript is the record of what an agent did to a repository,
    /// and reading it back after a restart is exactly when someone is
    /// reconstructing that — so a restored tool row has to keep naming the
    /// file it touched, and the card has to keep its kind. Both used to be
    /// dropped on the way into storage, so #119's target vanished at the
    /// first restart.
    #[test]
    fn a_tool_call_round_trips_its_kind_and_locations() {
        let live = Entry::ToolCall {
            id: "tool-1".into(),
            title: "read".into(),
            status: "Completed".into(),
            kind: "Read".into(),
            content: Vec::new(),
            locations: vec![ToolCallLocationInfo {
                path: PathBuf::from("src").join("main.rs"),
                line: Some(42),
            }],
            raw_input: None,
            raw_output: None,
            expanded: false,
            duration_ms: None,
        };

        let stored = persisted_entry(&live).expect("a tool call is persisted");
        let restored = restored_entry(stored);

        let Entry::ToolCall {
            kind, locations, ..
        } = restored
        else {
            panic!("a stored tool call restores as one");
        };
        assert_eq!(kind, "Read", "the card's kind must survive the round trip");
        assert_eq!(
            locations,
            vec![ToolCallLocationInfo {
                path: PathBuf::from("src").join("main.rs"),
                line: Some(42),
            }],
            "the file the call touched must survive the round trip"
        );
    }

    /// A call's duration is the wall clock between its start and its first
    /// terminal status, and it survives a restart; a call restored from a
    /// database written before the field has none.
    #[gpui::test]
    async fn a_tool_call_measures_its_duration_and_persists_it(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| Chat::new(None, std::env::temp_dir(), cx));
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::ToolCallStarted {
                    id: "t1".into(),
                    title: "cargo test".into(),
                    status: "in_progress".into(),
                    kind: "Execute".into(),
                    content: vec![],
                    locations: vec![],
                    raw_input: None,
                    raw_output: None,
                },
                cx,
            );
            assert!(
                matches!(
                    chat.entries.last(),
                    Some(Entry::ToolCall {
                        duration_ms: None,
                        ..
                    })
                ),
                "no duration while the call runs"
            );
            chat.handle_event(
                sirio_chat::ChatEvent::ToolCallCompleted {
                    id: "t1".into(),
                    status: "completed".into(),
                    kind: None,
                    content: None,
                    locations: None,
                    raw_input: None,
                    raw_output: None,
                },
                cx,
            );
        });
        let duration = chat.read_with(cx, |chat, _| match chat.entries.last() {
            Some(Entry::ToolCall { duration_ms, .. }) => *duration_ms,
            other => panic!("expected a tool call, got {other:?}"),
        });
        assert!(
            duration.is_some(),
            "a terminal status stores the elapsed time"
        );
        assert!(
            chat.read_with(cx, |chat, _| chat.tool_started.is_empty()),
            "the start is consumed once measured"
        );

        let persisted = chat.read_with(cx, |chat, _| persisted_entry(chat.entries.last().unwrap()));
        assert!(
            matches!(
                persisted,
                Some(ChatEntry::ToolCall {
                    duration_ms: Some(_),
                    ..
                })
            ),
            "the duration is written to the persisted entry"
        );
        let restored = restored_entry(ChatEntry::ToolCall {
            id: "old".into(),
            title: "Read".into(),
            status: "completed".into(),
            kind: Some("Read".into()),
            locations: vec![],
            duration_ms: None,
        });
        assert!(matches!(
            restored,
            Entry::ToolCall {
                duration_ms: None,
                ..
            }
        ));
    }

    /// A row written before #168 carries neither field and must restore
    /// exactly as it always did, rather than failing to deserialize.
    #[test]
    fn a_tool_call_stored_before_the_fields_existed_still_restores() {
        let legacy: ChatEntry = serde_json::from_str(
            r#"{"ToolCall":{"id":"tool-1","title":"read","status":"Completed"}}"#,
        )
        .expect("a pre-#168 row still deserializes");

        let Entry::ToolCall {
            kind, locations, ..
        } = restored_entry(legacy)
        else {
            panic!("a stored tool call restores as one");
        };
        assert_eq!(kind, "tool", "the generic label it always showed");
        assert!(locations.is_empty(), "and no target to name");
    }

    /// A thought measures the wall clock from its first chunk to the entry
    /// that settles it, and the duration survives a restart; a thought
    /// restored from a database written before the field has none.
    #[gpui::test]
    async fn a_thought_measures_its_duration_and_persists_it(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| Chat::new(None, std::env::temp_dir(), cx));
        chat.update(cx, |chat, cx| {
            chat.streaming = true;
            chat.handle_event(
                sirio_chat::ChatEvent::ThoughtChunk("weigh the options".into()),
                cx,
            );
            assert!(
                matches!(
                    chat.entries.last(),
                    Some(Entry::Thought {
                        started: Some(_),
                        duration_ms: None,
                        ..
                    })
                ),
                "the first chunk starts the clock"
            );
            assert!(chat.thought_is_streaming(chat.entries.len() - 1));
            chat.handle_event(
                sirio_chat::ChatEvent::AgentMessageChunk("Here is the answer.".into()),
                cx,
            );
        });
        chat.read_with(cx, |chat, _| {
            let thought = chat
                .entries
                .iter()
                .find(|entry| matches!(entry, Entry::Thought { .. }))
                .expect("the thought is still there");
            assert!(
                matches!(
                    thought,
                    Entry::Thought {
                        duration_ms: Some(_),
                        ..
                    }
                ),
                "the answer's first chunk settles the thought: {thought:?}"
            );
            assert!(!chat.thought_is_streaming(0));
            assert!(
                matches!(
                    persisted_entry(thought),
                    Some(ChatEntry::Thought {
                        duration_ms: Some(_),
                        ..
                    })
                ),
                "the duration is written to the persisted entry"
            );
        });
        let restored = restored_entry(ChatEntry::Thought {
            text: "old".into(),
            duration_ms: None,
        });
        assert!(matches!(
            restored,
            Entry::Thought {
                started: None,
                duration_ms: None,
                ..
            }
        ));
    }

    /// A thought ends when its block closes (`ThoughtEnded`, Claude's `content_block_stop`), not
    /// when whatever follows arrives: a reply whose first text is slow does not lengthen it. A
    /// close that finds no thought open (a block that streamed no text) changes nothing.
    #[gpui::test]
    async fn a_thought_ends_when_its_block_closes(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| Chat::new(None, std::env::temp_dir(), cx));
        let duration_of_first = |chat: &Chat| match chat.entries.first() {
            Some(Entry::Thought { duration_ms, .. }) => *duration_ms,
            other => panic!("the first entry is the thought: {other:?}"),
        };
        let began = std::time::Instant::now();
        chat.update(cx, |chat, cx| {
            chat.streaming = true;
            chat.handle_event(
                sirio_chat::ChatEvent::ThoughtChunk("weigh the options".into()),
                cx,
            );
            chat.handle_event(sirio_chat::ChatEvent::ThoughtEnded, cx);
        });
        let settled = chat.read_with(cx, |chat, _| duration_of_first(chat));
        assert!(settled.is_some(), "the block's close settles the thought");
        // The text is slow to come. A thought reads the real clock, so the wait is real.
        std::thread::sleep(std::time::Duration::from_millis(50));
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::AgentMessageChunk("Here is the answer.".into()),
                cx,
            );
        });
        let elapsed = began.elapsed().as_millis() as u64;
        let after_text = chat.read_with(cx, |chat, _| duration_of_first(chat));
        assert_eq!(
            after_text, settled,
            "the text that follows does not settle it again"
        );
        assert!(
            settled.is_some_and(|ms| ms + 50 <= elapsed),
            "it ended before the 50 ms wait for the text: {settled:?} of {elapsed} ms"
        );
        chat.update(cx, |chat, cx| {
            let entries = chat.entries.len();
            chat.handle_event(sirio_chat::ChatEvent::ThoughtEnded, cx);
            assert_eq!(
                chat.entries.len(),
                entries,
                "a close with no thought pushes no entry"
            );
            assert!(chat.streaming, "it ends no turn");
            assert!(
                matches!(
                    chat.entries.last(),
                    Some(Entry::Assistant {
                        stream: Some(_),
                        ..
                    })
                ),
                "and it finishes no live reply"
            );
        });
    }

    /// A thinking block that follows a closed one with no row between joins its thought, and the
    /// thought is open again: the next close times the whole span, not just the first block.
    #[gpui::test]
    async fn a_second_block_reopens_the_thought_it_joins(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| Chat::new(None, std::env::temp_dir(), cx));
        let began = std::time::Instant::now();
        chat.update(cx, |chat, cx| {
            chat.streaming = true;
            chat.handle_event(sirio_chat::ChatEvent::ThoughtChunk("first block".into()), cx);
            chat.handle_event(sirio_chat::ChatEvent::ThoughtEnded, cx);
            assert!(
                !chat.thought_is_streaming(0),
                "the first close settles the thought"
            );
            chat.handle_event(sirio_chat::ChatEvent::ThoughtChunk(" second block".into()), cx);
            assert_eq!(chat.entries.len(), 1, "the second block joins the thought");
            assert!(
                chat.thought_is_streaming(0),
                "and the thought is thinking again"
            );
        });
        // The second block takes a while. A thought reads the real clock, so the wait is real.
        std::thread::sleep(std::time::Duration::from_millis(50));
        chat.update(cx, |chat, cx| {
            chat.handle_event(sirio_chat::ChatEvent::ThoughtEnded, cx);
        });
        let elapsed = began.elapsed().as_millis() as u64;
        chat.read_with(cx, |chat, _| {
            let Some(Entry::Thought { duration_ms, .. }) = chat.entries.first() else {
                panic!("the first entry is the thought");
            };
            assert!(
                duration_ms.is_some_and(|ms| (50..=elapsed).contains(&ms)),
                "the second close times the whole span, first block to second close: \
                 {duration_ms:?} of {elapsed} ms"
            );
            assert!(!chat.thought_is_streaming(0));
        });
    }

    /// The turn's end settles a thought that no answer followed.
    #[gpui::test]
    async fn a_turn_end_settles_a_trailing_thought(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| Chat::new(None, std::env::temp_dir(), cx));
        chat.update(cx, |chat, cx| {
            chat.streaming = true;
            chat.handle_event(sirio_chat::ChatEvent::ThoughtChunk("…".into()), cx);
            chat.handle_event(
                sirio_chat::ChatEvent::TurnEnded {
                    stop_reason: "end_turn".into(),
                },
                cx,
            );
        });
        chat.read_with(cx, |chat, _| {
            assert!(
                chat.entries.iter().any(|entry| matches!(
                    entry,
                    Entry::Thought {
                        duration_ms: Some(_),
                        ..
                    }
                )),
                "the trailing thought settled on turn end"
            );
        });
    }

    /// A pre-field row restores with no duration rather than failing to
    /// deserialize.
    #[test]
    fn a_thought_row_written_before_the_duration_field_restores() {
        let json = r#"{"Thought":{"text":"hmm"}}"#;
        let entry: ChatEntry = serde_json::from_str(json).expect("deserializes");
        assert!(matches!(
            entry,
            ChatEntry::Thought {
                duration_ms: None,
                ..
            }
        ));
    }

    /// The body follows the run until the reader presses the header: open
    /// while the thought streams, folded once it settles, and the reader's
    /// press holds from then on — `thought::Takeover`.
    #[gpui::test]
    async fn a_live_thought_opens_while_streaming_folds_on_settle_and_obeys_a_press(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| Chat::new(None, std::env::temp_dir(), cx));
        cx.update(|_window, cx| init(cx));
        chat.update(cx, |chat, cx| {
            chat.streaming = true;
            chat.handle_event(
                sirio_chat::ChatEvent::ThoughtChunk("first, look at the tests".into()),
                cx,
            );
        });
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("thought-streaming-0").is_some(),
            "the header shows the orb"
        );
        assert!(
            cx.debug_bounds("thought-body-0").is_some(),
            "a live thought is open"
        );

        chat.update(cx, |chat, cx| {
            chat.handle_event(sirio_chat::ChatEvent::AgentMessageChunk("Done.".into()), cx);
        });
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("thought-settled-0").is_some(),
            "the header shows the chevron"
        );
        assert!(
            cx.debug_bounds("thought-took-0").is_some(),
            "a measured thought says how long"
        );
        assert!(
            cx.debug_bounds("thought-body-0").is_none(),
            "a settled thought folds"
        );

        let header = cx.debug_bounds("thought-toggle-0").expect("header");
        cx.simulate_click(header.center(), Modifiers::none());
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("thought-body-0").is_some(),
            "a press opens it"
        );

        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::TurnEnded {
                    stop_reason: "end_turn".into(),
                },
                cx,
            );
        });
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("thought-body-0").is_some(),
            "the reader's choice holds across later events"
        );
    }

    /// A restored thought opens closed and its header carries no clock.
    #[gpui::test]
    async fn a_restored_thought_opens_closed(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(None, std::env::temp_dir(), cx);
            chat.push_entry(restored_entry(ChatEntry::Thought {
                text: "old reasoning".into(),
                duration_ms: None,
            }));
            chat
        });
        cx.update(|_window, cx| init(cx));
        refresh_frame(cx);
        assert!(cx.debug_bounds("thought-settled-0").is_some());
        assert!(
            cx.debug_bounds("thought-took-0").is_none(),
            "no clock to offer"
        );
        assert!(cx.debug_bounds("thought-body-0").is_none());
    }

    /// Execute espanso: la well è cappata a 256px e ha un handle persistente
    /// che isola la wheel dalla lista (niente doppio scroll).
    #[gpui::test]
    async fn an_expanded_execute_output_is_a_capped_well_with_scroll_state(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let long: String = (0..120).map(|i| format!("line {i}\n")).collect();
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(None, std::env::temp_dir(), cx);
            chat.push_entry(Entry::ToolCall {
                id: "tool-1".into(),
                title: "grep -rn".into(),
                status: "Completed".into(),
                kind: "Execute".into(),
                content: vec![ToolCallContentInfo::Text(long)],
                locations: vec![],
                raw_input: None,
                raw_output: None,
                expanded: true,
                duration_ms: Some(142),
            });
            chat
        });
        cx.update(|_window, cx| init(cx));
        refresh_frame(cx);
        let well = cx
            .debug_bounds("tool-output-0-0")
            .expect("expanded: the output well");
        assert!(
            well.size.height <= px(256.0),
            "the well is capped at 256: {well:?}"
        );
        chat.read_with(cx, |chat, _| {
            assert!(
                chat.tool_output_scroll.contains_key("tool-output-0-0"),
                "scroll state was created on first draw so the wheel can be isolated"
            );
        });
    }

    /// A command's output is the text a chat is most often opened for. It
    /// was drawn by bezel as a plain string, so a stack trace could be read
    /// but not copied out of the well it sits in.
    #[gpui::test]
    async fn the_output_of_a_tool_call_can_be_selected_and_copied(cx: &mut TestAppContext) {
        cx.update(crate::ely::init);
        let output = "error[E0308]: mismatched types\n  --> src/main.rs:4:9";
        let (_chat, _probes, cx) = crate::text_selection::testing::host(cx, |_, cx| {
            let mut chat = Chat::new(None, std::env::temp_dir(), cx);
            chat.push_entry(Entry::ToolCall {
                id: "tool-1".into(),
                title: "cargo build".into(),
                status: "Failed".into(),
                kind: "Execute".into(),
                content: vec![ToolCallContentInfo::Text(output.to_string())],
                locations: vec![],
                raw_input: None,
                raw_output: None,
                expanded: true,
                duration_ms: Some(900),
            });
            chat
        });
        cx.update(|_window, cx| init(cx));
        refresh_frame(cx);

        assert_eq!(
            crate::text_selection::testing::copy_span(cx, "tool-output-0-0", px(11.0)).as_deref(),
            Some(output)
        );
    }

    /// An error card carries the one string a person needs to paste into a
    /// bug report or a search. It joined the transcript's copy text but was
    /// never drawn as selectable text, so Select All copied words that were
    /// not highlighted and a drag over the card selected nothing.
    #[gpui::test]
    async fn the_message_of_an_error_card_can_be_selected_and_copied(cx: &mut TestAppContext) {
        cx.update(crate::ely::init);
        let message = "connection refused (os error 111)";
        let (_chat, _probes, cx) = crate::text_selection::testing::host(cx, |_, cx| {
            let mut chat = Chat::new(None, std::env::temp_dir(), cx);
            chat.push_entry(Entry::Error {
                message: message.to_string(),
                retryable: false,
                kind: ErrorKind::Connection,
            });
            chat
        });
        cx.update(|_window, cx| init(cx));
        // Narrow, so the message wraps and its text fills the card's width:
        // the transcript selection only follows a drag over its own text.
        cx.simulate_resize(gpui::size(px(230.0), px(600.0)));
        refresh_frame(cx);

        assert_eq!(
            crate::text_selection::testing::copy_span(cx, "chat-error-message-0", px(1.0))
                .as_deref(),
            Some(message)
        );
    }

    /// #173: a user message longer than the pane must wrap inside it. The
    /// bubble is end-justified, so when it refuses to shrink below its
    /// content width the overflow goes off the *left* edge — off screen,
    /// with nothing to scroll it back. `max_w(USER_PILL_MAX_WIDTH)` does not
    /// save it: the pane is already narrower than that cap.
    #[gpui::test]
    async fn a_long_user_message_wraps_inside_a_narrow_pane(cx: &mut TestAppContext) {
        let message = "Count slowly from 1 to 40, one number per line, nothing else, \r
                       and do not stop until you reach the very end of the list."
            .to_owned();
        let (chat, cx) = chat_view(cx, &[]);
        chat.update(cx, |chat, cx| {
            chat.push_entry(Entry::User {
                text: message,
                at: None,
            });
            cx.notify();
        });
        cx.simulate_resize(size(px(420.0), px(600.0)));
        refresh_frame(cx);

        let bubble = (0..8)
            .find_map(|index| {
                let selector: &'static str =
                    Box::leak(format!("user-bubble-{index}").into_boxed_str());
                cx.debug_bounds(selector)
            })
            .expect("the user's message is drawn");
        assert!(
            bubble.left() >= px(0.0),
            "the bubble must wrap inside the pane rather than spill off its \r
             left edge, where nothing can scroll to it: {bubble:?}"
        );
        assert!(
            bubble.size.width <= px(420.0),
            "the bubble must be no wider than the pane it lives in: {bubble:?}"
        );
    }

    /// The turn rail: one tick per user message along the transcript's left
    /// edge, and a click on a tick scrolls the list to that message.
    #[gpui::test]
    async fn the_turn_rail_draws_a_tick_per_user_message_and_jumps_on_click(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = chat_view(cx, &[]);
        chat.update(cx, |chat, cx| {
            for turn in 0..3 {
                chat.push_entry(Entry::User {
                    text: format!("question {turn}"),
                    at: None,
                });
                // Tall enough that three turns overflow a 300px pane, so a
                // jump has somewhere to go.
                let body = (0..12).map(|_| "line").collect::<Vec<_>>().join("\n\n");
                chat.push_entry(Entry::Assistant {
                    document: parse_chat_markdown(&body),
                    text: body,
                    stream: None,
                    meta: ReplyMeta::default(),
                });
            }
            cx.notify();
        });
        cx.simulate_resize(size(px(600.0), px(300.0)));
        refresh_frame(cx);

        let transcript = cx.debug_bounds("chat-transcript").expect("transcript");
        let ticks: Vec<_> = (0..3)
            .map(|index| {
                let selector: &'static str =
                    Box::leak(format!("turn-tick-{index}").into_boxed_str());
                cx.debug_bounds(selector)
                    .unwrap_or_else(|| panic!("tick {index} is drawn"))
            })
            .collect();
        assert!(
            cx.debug_bounds("turn-tick-3").is_none(),
            "no tick beyond the last user message"
        );
        for tick in &ticks {
            assert!(
                tick.right() <= transcript.left() + px(24.0),
                "ticks sit in the left margin, not over the prose: {tick:?} vs {transcript:?}"
            );
        }
        assert!(
            ticks[0].top() < ticks[1].top() && ticks[1].top() < ticks[2].top(),
            "ticks follow transcript order top to bottom"
        );

        // The fixture opens with a status entry of its own, so the target
        // index is read off the entries rather than assumed.
        let second_user = chat.read_with(cx, |chat, _| {
            chat.entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| matches!(entry, Entry::User { .. }))
                .nth(1)
                .map(|(index, _)| index)
                .expect("three user messages were pushed")
        });
        cx.simulate_click(ticks[1].center(), Modifiers::none());
        refresh_frame(cx);
        chat.read_with(cx, |chat, _| {
            assert_eq!(
                chat.list_state.logical_scroll_top().item_ix,
                second_user,
                "the second tick scrolls the list to the second user message"
            );
        });
    }

    #[gpui::test]
    async fn the_turn_rail_marks_the_latest_turn_at_the_bottom(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &[]);
        push_overflowing_turns(&chat, cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(Entry::User {
                text: "last question".into(),
                at: None,
            });
            chat.push_entry(Entry::Assistant {
                document: parse_chat_markdown("short answer"),
                text: "short answer".into(),
                stream: None,
                meta: ReplyMeta::default(),
            });
            cx.notify();
        });
        cx.simulate_resize(size(px(600.0), px(600.0)));
        refresh_frame(cx);
        hover_turn_rail(cx);
        chat.read_with(cx, |chat, _| {
            assert_eq!(chat.list_state.is_scrolled_to_end(), Some(true));
            let ticks = turn_rail::turn_ticks(&chat.entries);
            assert!(chat.list_state.logical_scroll_top().item_ix < ticks[3].entry_index);
        });
        assert_eq!(
            cx.debug_bounds("turn-tick-line-3").unwrap().size.width,
            turn_rail::ACTIVE_TICK,
            "at the bottom the latest turn must be highlighted"
        );
        assert_eq!(
            cx.debug_bounds("turn-tick-line-2").unwrap().size.width,
            turn_rail::TICK
        );
        chat.update(cx, |chat, cx| {
            let ticks = turn_rail::turn_ticks(&chat.entries);
            chat.list_state.scroll_to(gpui::ListOffset {
                item_ix: ticks[1].entry_index,
                offset_in_item: px(0.0),
            });
            cx.notify();
        });
        refresh_frame(cx);
        assert_eq!(
            cx.debug_bounds("turn-tick-line-1").unwrap().size.width,
            turn_rail::ACTIVE_TICK
        );
        assert_eq!(
            cx.debug_bounds("turn-tick-line-3").unwrap().size.width,
            turn_rail::TICK
        );
    }

    #[gpui::test]
    async fn the_turn_rail_marks_the_latest_turn_when_content_fits(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            for text in ["first", "second", "latest"] {
                chat.push_entry(Entry::User {
                    text: text.into(),
                    at: None,
                });
            }
            cx.notify();
        });
        cx.simulate_resize(size(px(600.0), px(600.0)));
        refresh_frame(cx);
        hover_turn_rail(cx);
        chat.read_with(cx, |chat, _| {
            assert!(chat.list_state.is_following_tail());
            assert_eq!(chat.list_state.is_scrolled_to_end(), None);
        });
        assert_eq!(
            cx.debug_bounds("turn-tick-line-2").unwrap().size.width,
            turn_rail::ACTIVE_TICK
        );
    }

    /// Puts the pointer on the turn rail's strip with reduced motion on, so
    /// the reveal lands whole on the next frame instead of 150ms of wall
    /// time later.
    fn hover_turn_rail(cx: &mut VisualTestContext) {
        cx.update(|_, cx| cx.set_reduce_motion(true));
        let strip = cx
            .debug_bounds("turn-rail")
            .expect("the rail's strip is laid out");
        cx.simulate_mouse_move(strip.center(), None, Modifiers::none());
        refresh_frame(cx);
    }

    /// Three tall turns for a 300px pane: enough to overflow the transcript.
    fn push_overflowing_turns(chat: &gpui::Entity<Chat>, cx: &mut VisualTestContext) {
        chat.update(cx, |chat, cx| {
            for turn in 0..3 {
                chat.push_entry(Entry::User {
                    text: format!("question {turn}"),
                    at: None,
                });
                let body = (0..12).map(|_| "line").collect::<Vec<_>>().join("\n\n");
                chat.push_entry(Entry::Assistant {
                    document: parse_chat_markdown(&body),
                    text: body,
                    stream: None,
                    meta: ReplyMeta::default(),
                });
            }
            cx.notify();
        });
    }

    /// The transcript's scrollbar: `list_scroll`'s bar laid over the list.
    /// Nothing is drawn while the content fits; once it overflows the thumb
    /// hugs the root's right edge and travels with the list.
    #[gpui::test]
    async fn the_transcript_scrollbar_appears_on_overflow_and_tracks_the_list(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = chat_view(cx, &[]);
        // Tall enough that the fixture's opening status entry fits.
        cx.simulate_resize(size(px(600.0), px(700.0)));
        refresh_frame(cx);
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("chat-transcript-thumb").is_none(),
            "nothing to scroll: no thumb"
        );

        // The bottom region (composer, hint) leaves a 13px viewport at 300px.
        cx.simulate_resize(size(px(600.0), px(420.0)));
        push_overflowing_turns(&chat, cx);
        // The bar reads the list's geometry as the last frame left it.
        refresh_frame(cx);
        refresh_frame(cx);
        let root = cx.debug_bounds("chat-root").expect("root");
        let viewport = chat.read_with(cx, |chat, _| chat.list_state.viewport_bounds());
        let thumb = cx
            .debug_bounds("chat-transcript-thumb")
            .expect("overflow: the thumb is drawn");
        assert!(
            thumb.right() <= root.right() && thumb.right() >= root.right() - px(12.0),
            "the thumb sits on the root's right edge: {thumb:?} vs {root:?}"
        );
        assert!(
            thumb.size.height < viewport.size.height,
            "the thumb is shorter than the viewport it reports on: {thumb:?} vs {viewport:?}"
        );
        assert!(
            thumb.top() >= viewport.top() && thumb.bottom() <= viewport.bottom() + px(1.0),
            "the track spans the list's viewport: {thumb:?} vs {viewport:?}"
        );

        // Following the tail, the thumb rests at the bottom; scrolling the
        // list back to its first row moves the thumb up.
        let at_tail = thumb.top();
        chat.update(cx, |chat, cx| {
            chat.list_state.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(0.0),
            });
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);
        let at_top = cx
            .debug_bounds("chat-transcript-thumb")
            .expect("still overflowing")
            .top();
        assert!(
            at_top < at_tail,
            "the thumb travels with the list: tail {at_tail:?}, top {at_top:?}"
        );
    }

    /// The transcript's bar, dragged to the end on a long restored transcript: a thumb dragged
    /// to past the track's end lands on the newest row (`Chat::at_newest_row`: the list
    /// follows its tail again, or its offset is at the scroll maximum, which gpui engages the
    /// tail from at its next layout) and the jump disc has no count to show. The press and the
    /// drag start no text selection in the transcript: the pointer wanders over the replies'
    /// text on its way down, as a hand does, and a press that a reply had heard would select
    /// from where it landed to there. Written as the gate of a swap to Ely's bar, which this
    /// bar kept.
    #[gpui::test]
    async fn dragging_the_transcript_thumb_to_the_end_lands_on_the_newest_row(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = chat_view(cx, &[]);
        cx.simulate_resize(size(px(600.0), px(700.0)));
        chat.update(cx, |chat, cx| {
            for turn in 0..80 {
                chat.push_entry(Entry::User {
                    text: format!("question {turn}"),
                    at: None,
                });
                // Replies of different heights, so the rows are not all one size.
                let body = (0..1 + turn % 5)
                    .map(|paragraph| format!("reply {turn}, paragraph {paragraph}"))
                    .collect::<Vec<_>>()
                    .join("\n\n");
                chat.push_entry(Entry::Assistant {
                    document: parse_chat_markdown(&body),
                    text: body,
                    stream: None,
                    meta: ReplyMeta::default(),
                });
            }
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);
        chat.update(cx, |chat, cx| {
            chat.list_state.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(0.0),
            });
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);
        let at_newest_row = |chat: &Chat| {
            chat.list_state.is_following_tail() || list_scroll::sits_at_scroll_end(&chat.list_state)
        };
        chat.read_with(cx, |chat, _| {
            assert!(
                !at_newest_row(chat),
                "the reader starts away from the newest row"
            );
        });

        // The thumb at rest sits at the start of its track.
        let track = cx
            .debug_bounds("chat-transcript-track")
            .expect("the transcript overflows: its track is drawn");
        let viewport = chat.read_with(cx, |chat, _| chat.list_state.viewport_bounds());
        let from = gpui::point(track.left() + px(3.0), track.top() + px(3.0));
        let past_the_end = viewport.bottom() + px(30.0);
        let over_text = viewport.left() + px(120.0);
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::none());
        // 3 px start the drag; the 1 px after it is the move whose drag event a bar takes its
        // grab from, so the pointer's travel is counted from there.
        let grab = gpui::point(from.x, from.y + px(4.0));
        for to in [gpui::point(from.x, from.y + px(3.0)), grab] {
            cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::none());
        }
        // Six moves from there down to past the track's end; the middle ones are over the text.
        let mut last = grab;
        for step in 1..=6 {
            let y = grab.y + (past_the_end - grab.y) * (step as f32 / 6.0);
            let x = if (3..=5).contains(&step) {
                over_text
            } else {
                from.x
            };
            last = gpui::point(x, y);
            cx.simulate_mouse_move(last, gpui::MouseButton::Left, Modifiers::none());
            if step == 3 {
                chat.read_with(cx, |chat, _| {
                    assert!(
                        chat.list_state.logical_scroll_top().item_ix > 0,
                        "half way down the track the list has left its first row"
                    );
                });
            }
        }
        cx.simulate_mouse_up(last, gpui::MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        refresh_frame(cx);
        refresh_frame(cx);

        chat.read_with(cx, |chat, _| {
            assert!(
                at_newest_row(chat),
                "a drag to the end of the track lands on the newest row: top {:?}, following {}",
                chat.list_state.logical_scroll_top(),
                chat.list_state.is_following_tail(),
            );
        });
        // One more frame, for the disc to read where the list now stands.
        refresh_frame(cx);
        chat.read_with(cx, |chat, _| {
            assert_eq!(
                chat.jump_drawn.get(),
                None,
                "at the newest row the jump disc has no count"
            );
            assert!(
                chat.transcript_selection.is_none(),
                "a drag on the thumb started a text selection"
            );
        });
        assert!(
            cx.debug_bounds("chat-jump-latest").is_none(),
            "no disc at the newest row"
        );

        // The canary: a drag that starts in a reply's text does select, or the silence above
        // proves nothing.
        let last = chat.read_with(cx, |chat, _| chat.entries.len() - 1);
        let newest = cx
            .debug_bounds(Box::leak(
                format!("assistant-response-{last}").into_boxed_str(),
            ))
            .expect("the newest reply is drawn");
        let line = newest.top() + px(10.0);
        crate::text_selection::testing::drag(
            cx,
            gpui::point(newest.left() + px(2.0), line),
            gpui::point(newest.left() + px(60.0), line),
        );
        chat.read_with(cx, |chat, _| {
            assert!(
                chat.transcript_selection.is_some(),
                "a drag in the text selects it: the check above is live"
            );
        });
    }

    /// A thumb dragged up across tall replies moves the list up and never back down: from one
    /// pointer step to the next, the list's top (row, offset in the row) never grows. This is
    /// what keeps the bar off Ely's `Scrollbar`: its list source takes the height of the row
    /// it scrolls to from `ListState::bounds_for_item`, which answers for the top row and the
    /// rows below it and not for a row above the top, so on a step up across a row boundary
    /// the list jumps to the start of the row above and, on the next step, back down to the
    /// pointer's place in it (on replies a few thousand pixels tall, a visible jump at every
    /// boundary). The drag starts at the bar's start, goes down to the middle of the track and
    /// then up a pixel at a time, a frame after each step.
    #[gpui::test]
    async fn dragging_the_transcript_thumb_up_across_tall_replies_never_jumps_back(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = chat_view(cx, &[]);
        cx.simulate_resize(size(px(600.0), px(700.0)));
        chat.update(cx, |chat, cx| {
            for turn in 0..60 {
                chat.push_entry(Entry::User {
                    text: format!("question {turn}"),
                    at: None,
                });
                // Tall: a dozen paragraphs, several hundred pixels a reply.
                let body = (0..12)
                    .map(|paragraph| format!("reply {turn}, paragraph {paragraph}"))
                    .collect::<Vec<_>>()
                    .join("\n\n");
                chat.push_entry(Entry::Assistant {
                    document: parse_chat_markdown(&body),
                    text: body,
                    stream: None,
                    meta: ReplyMeta::default(),
                });
            }
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);
        chat.update(cx, |chat, cx| {
            chat.list_state.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(0.0),
            });
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);

        let bar = cx
            .debug_bounds("chat-transcript-track")
            .expect("the transcript overflows: its bar is drawn");
        let viewport = chat.read_with(cx, |chat, _| chat.list_state.viewport_bounds());
        let top = |chat: &gpui::Entity<Chat>, cx: &mut VisualTestContext| {
            chat.read_with(cx, |chat, _| chat.list_state.logical_scroll_top())
        };
        let from = gpui::point(bar.left() + px(3.0), bar.top() + px(3.0));
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::none());
        // 3 px start the drag and the 1 px after it is the move the bar takes its grab from.
        let grab = gpui::point(from.x, from.y + px(4.0));
        for to in [gpui::point(from.x, from.y + px(3.0)), grab] {
            cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::none());
        }
        // Down to the middle of the track in six moves, a frame after each.
        let middle = grab.y + viewport.size.height / 2.0;
        let mut y = grab.y;
        for step in 1..=6 {
            y = grab.y + (middle - grab.y) * (step as f32 / 6.0);
            cx.simulate_mouse_move(
                gpui::point(from.x, y),
                gpui::MouseButton::Left,
                Modifiers::none(),
            );
            refresh_frame(cx);
        }
        // One more move to the same place: a row the list had not measured yet when the pointer
        // got to it has its height by now, which the bar needs to put the list inside the row.
        cx.simulate_mouse_move(
            gpui::point(from.x, y),
            gpui::MouseButton::Left,
            Modifiers::none(),
        );
        refresh_frame(cx);
        let mut previous = top(&chat, cx);
        assert!(
            previous.item_ix > 0,
            "the drag down moved the list: {previous:?}"
        );
        let started = previous.item_ix;

        // Then up, a pixel and a frame at a time, across many rows.
        for step in 1..=60 {
            y -= px(1.0);
            cx.simulate_mouse_move(
                gpui::point(from.x, y),
                gpui::MouseButton::Left,
                Modifiers::none(),
            );
            refresh_frame(cx);
            let now = top(&chat, cx);
            let not_below = now.item_ix < previous.item_ix
                || (now.item_ix == previous.item_ix
                    && now.offset_in_item <= previous.offset_in_item + px(1.0));
            assert!(
                not_below,
                "up step {step}: the list went back down: {previous:?} then {now:?}"
            );
            previous = now;
        }
        cx.simulate_mouse_up(
            gpui::point(from.x, y),
            gpui::MouseButton::Left,
            Modifiers::none(),
        );
        refresh_frame(cx);
        assert!(
            previous.item_ix + 3 <= started,
            "the drag up crossed too few rows to mean anything: from row {started} to {previous:?}"
        );
    }

    /// The jump-to-latest disc: nothing while the list follows its tail,
    /// a centred disc over the transcript's bottom edge once the reader
    /// scrolls away, and a click that re-pins the transcript.
    #[gpui::test]
    async fn the_jump_to_latest_disc_appears_when_the_reader_leaves_the_tail(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = chat_view(cx, &[]);
        cx.simulate_resize(size(px(600.0), px(300.0)));
        push_overflowing_turns(&chat, cx);
        refresh_frame(cx);
        refresh_frame(cx);
        chat.read_with(cx, |chat, _| {
            assert!(
                chat.list_state.is_following_tail(),
                "a fresh push follows the tail"
            );
        });
        assert!(
            cx.debug_bounds("chat-jump-latest").is_none(),
            "following the tail: no disc"
        );

        chat.update(cx, |chat, cx| {
            chat.list_state.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(0.0),
            });
            cx.notify();
        });
        refresh_frame(cx);
        let disc = cx
            .debug_bounds("chat-jump-latest")
            .expect("scrolled away: the disc is drawn");
        let transcript = cx.debug_bounds("chat-transcript").expect("transcript");
        assert!(
            (disc.center().x - transcript.center().x).abs() <= px(1.0),
            "the disc is centred on the transcript: {disc:?} vs {transcript:?}"
        );
        assert!(
            disc.bottom() <= transcript.bottom() && disc.top() >= transcript.top(),
            "the disc floats inside the transcript's bottom edge: {disc:?} vs {transcript:?}"
        );

        cx.simulate_click(disc.center(), Modifiers::none());
        refresh_frame(cx);
        refresh_frame(cx);
        chat.read_with(cx, |chat, _| {
            assert!(
                chat.list_state.is_following_tail(),
                "the click re-pins the transcript to its tail"
            );
        });
        assert!(
            cx.debug_bounds("chat-jump-latest").is_none(),
            "re-pinned: the disc is gone"
        );
    }

    #[test]
    fn persisted_transcript_contains_only_completed_turns() {
        let entries = vec![
            Entry::User {
                text: "inspect".into(),
                at: None,
            },
            Entry::Assistant {
                text: "done".into(),
                document: parse_chat_markdown("done"),
                stream: None,
                meta: ReplyMeta::default(),
            },
            Entry::TurnFooter("12:00".into()),
            Entry::User {
                text: "still streaming".into(),
                at: None,
            },
        ];
        let transcript = Chat::transcript_from_entries("tab-chat", &entries, &[], true);
        assert_eq!(transcript.turns.len(), 1);
        assert_eq!(transcript.turns[0].entries.len(), 3);
    }

    /// Appending is not composing: a snippet must land beside the draft the
    /// user was already writing rather than replace it.
    #[gpui::test]
    async fn appending_a_snippet_keeps_the_half_written_draft(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());

        chat.update(&mut cx.cx, |chat, cx| {
            chat.control_compose("please review ", cx);
            chat.control_append("src/main.rs:2", cx);
        });

        let draft = chat.read_with(&cx.cx, |chat, _| chat.draft_text());
        assert!(
            draft.starts_with("please review "),
            "the half-written draft survives the append: {draft:?}"
        );
        assert!(
            draft.contains("src/main.rs:2"),
            "the appended snippet landed in the composer: {draft:?}"
        );
    }

    /// F-CHAT-04: Return sends; Shift+Return inserts a newline without
    /// sending. Both halves are driven through the real key-dispatch path in
    /// a drawn frame.
    #[gpui::test]
    async fn enter_sends_and_shift_return_inserts_a_newline(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "first");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.entries
                    .iter()
                    .any(|entry| matches!(entry, Entry::User { text, .. } if text == "first"))
            }),
            "Return sends the composed message"
        );
        pump_chat_until(cx, &chat, |chat| chat.has_completed_turn);

        // A completed turn leaves the composer usable for the Shift+Return
        // half.
        focus_and_type(cx, "line one");
        cx.simulate_keystrokes("shift-return");
        cx.simulate_input("line two");
        cx.run_until_parked();
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "line one\nline two",
            "Shift+Return inserts a newline into the composer"
        );
        let user_entries = chat.read_with(&cx.cx, |chat, _| {
            chat.entries
                .iter()
                .filter(|entry| matches!(entry, Entry::User { .. }))
                .count()
        });
        assert_eq!(
            user_entries, 1,
            "Shift+Return must not send a second message"
        );

        cx.simulate_keystrokes("enter");
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(
                |entry| matches!(entry, Entry::User { text, .. } if text == "line one\nline two"),
            ) && chat.has_completed_turn
        });
    }

    /// One chord, pressed in the composer: the draft it starts from, whether the caret first goes
    /// to the start, the keys, what is typed after them and the draft that must result.
    struct Chord {
        draft: &'static str,
        home: bool,
        keys: &'static [&'static str],
        then: &'static str,
        expect: &'static str,
    }

    /// Chords bezel's field answered and a composer on Ely's must still answer, on Windows and
    /// Linux: Ctrl+Delete deletes the next word, Ctrl+Backspace the one before the caret (a
    /// word is its letters and digits, `world.` goes whole), and Ctrl+A is still select-all.
    const OTHER_CHORDS: &[Chord] = &[
        Chord {
            draft: "Hello world.",
            home: false,
            keys: &["ctrl-backspace"],
            then: "",
            expect: "Hello ",
        },
        Chord {
            draft: "one two three",
            home: true,
            keys: &["ctrl-delete"],
            then: "",
            expect: " two three",
        },
        Chord {
            draft: "one two",
            home: false,
            keys: &["ctrl-a"],
            then: "x",
            expect: "x",
        },
    ];

    /// On macOS: Cmd+Backspace deletes to the line's start, Option+Backspace the word before the
    /// caret, Option+Delete the next word, Ctrl+K to the line's end, and Ctrl+A is the emacs line
    /// start (select-all is Cmd+A).
    const MAC_CHORDS: &[Chord] = &[
        Chord {
            draft: "Hello world.",
            home: false,
            keys: &["alt-backspace"],
            then: "",
            expect: "Hello ",
        },
        Chord {
            draft: "one two",
            home: false,
            keys: &["cmd-backspace"],
            then: "",
            expect: "",
        },
        Chord {
            draft: "one two",
            home: true,
            keys: &["alt-delete"],
            then: "",
            expect: " two",
        },
        Chord {
            draft: "one two",
            home: true,
            keys: &["right", "right", "right", "ctrl-k"],
            then: "",
            expect: "one",
        },
        Chord {
            draft: "one two",
            home: false,
            keys: &["ctrl-a"],
            then: "x",
            expect: "xone two",
        },
    ];

    /// The running platform's table. Both compile everywhere; the macOS one runs only on a Mac,
    /// in the release gate.
    const CHORDS: &[Chord] = if cfg!(target_os = "macos") { MAC_CHORDS } else { OTHER_CHORDS };

    /// Goal 3, keys work as they do today: the editing chords of bezel's field that Ely's did not
    /// have, and the word they delete by.
    #[gpui::test]
    async fn the_composer_answers_the_editing_chords_of_its_platform(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        let composer = cx.debug_bounds("composer").expect("the composer is drawn");
        cx.simulate_click(composer.center(), Modifiers::none());
        cx.run_until_parked();

        for case in CHORDS {
            chat.update(cx, |chat, cx| chat.set_composer_text(case.draft, cx));
            cx.run_until_parked();
            if case.home {
                cx.simulate_keystrokes("home");
            }
            for key in case.keys {
                cx.simulate_keystrokes(key);
            }
            if !case.then.is_empty() {
                cx.simulate_input(case.then);
            }
            cx.run_until_parked();
            assert_eq!(
                chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
                case.expect,
                "{:?} from {:?}, then {:?}, must leave {:?}",
                case.keys,
                case.draft,
                case.then,
                case.expect
            );
        }
    }

    /// The keys that move the caret a row in a multi-line field: Ctrl+N and Ctrl+P on macOS, where
    /// bezel's field bound them, the arrows elsewhere. In the composer these are Ely's caret
    /// motion, not the host's Up and Down (history, popups).
    const NEXT_ROW: &str = if cfg!(target_os = "macos") { "ctrl-n" } else { "down" };
    const PREVIOUS_ROW: &str = if cfg!(target_os = "macos") { "ctrl-p" } else { "up" };

    #[gpui::test]
    async fn the_composer_moves_the_caret_a_row_with_its_platforms_keys(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "a");
        cx.simulate_keystrokes("shift-return");
        cx.simulate_input("b");
        let draft = |cx: &mut VisualTestContext| chat.read_with(&cx.cx, |chat, _| chat.draft_text());
        assert_eq!(draft(cx), "a\nb", "the draft is two rows, the caret at its end");

        cx.simulate_keystrokes(PREVIOUS_ROW);
        cx.simulate_input("x");
        assert_eq!(draft(cx), "ax\nb", "{PREVIOUS_ROW} moved the caret up a row");
        cx.simulate_keystrokes(NEXT_ROW);
        cx.simulate_input("y");
        assert_eq!(draft(cx), "ax\nby", "{NEXT_ROW} moved the caret down a row");
    }

    /// F-CORE-DOM-07: before this pass `ChatEvent` had exactly two variants
    /// (`OpenFile`, `OpenLink`) and `sirio_chat::ChatEvent::TurnEnded`'s handler -- which
    /// already flips `has_completed_turn`, pushes the footer, and persists
    /// the transcript -- never told an outside subscriber a turn had
    /// settled. That is the half of the wiring gap that lives in this
    /// crate: the workspace's `request_auto_rename` (sirio/src/main.rs)
    /// is fully ported and unit-tested, but nothing could ever call it for
    /// a chat pane because no event existed to call it *from*. This drives
    /// a real turn through the real `chat_fixture.py` ACP agent -- the same
    /// production path every other test in this file uses, not a
    /// hand-constructed `sirio_chat::ChatEvent` -- and asserts an outside subscriber
    /// (standing in for `SirioWorkspace::bind_chat`) observes
    /// `ChatEvent::TurnEnded` by the time `has_completed_turn` flips.
    #[gpui::test]
    async fn a_completed_turn_emits_chat_event_turn_ended(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());

        let turn_ended = Rc::new(RefCell::new(false));
        let turn_ended_write = turn_ended.clone();
        cx.update(|_, app_cx| {
            app_cx
                .subscribe(&chat, move |_chat, event: &ChatEvent, _cx| {
                    if matches!(event, ChatEvent::TurnEnded) {
                        *turn_ended_write.borrow_mut() = true;
                    }
                })
                .detach();
        });

        focus_and_type(cx, "first");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| chat.has_completed_turn);

        assert!(
            *turn_ended.borrow(),
            "sirio_chat::ChatEvent::TurnEnded must also emit ChatEvent::TurnEnded -- on the \
             unfixed tree this assertion is the failure: has_completed_turn flips \
             true (the turn genuinely ended) but no ChatEvent ever reaches a \
             subscriber, which is exactly why request_auto_rename was structurally \
             unreachable from a real chat turn"
        );
    }

    /// C2: a hand-off opens a chat and hands it the launch prompt at once,
    /// while the agent is still starting. The prompt must become the first
    /// turn, not be dropped by `can_send`'s `connecting` guard.
    #[gpui::test]
    async fn a_message_sent_while_connecting_is_the_first_turn(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let command = AgentCommand::new("python3").arg(CHAT_FIXTURE).arg("plain");
            Chat::new(Some(LaunchSpec::Acp(command)), std::env::temp_dir(), cx)
        });
        // Start and send in one update: the launch has not run yet, so the
        // message is handed over while the agent is still connecting.
        chat.update_in(cx, |chat, _, cx| {
            chat.start_connection(cx);
            chat.send_when_ready("Read the file.", cx);
        });
        pump_chat_until(cx, &chat, |chat| {
            chat.has_completed_turn
                && chat.entries.iter().any(|entry| {
                    matches!(entry, Entry::User { text, .. } if text == "Read the file.")
                })
        });
    }

    /// C2: when the agent never comes up, the prompt waits in the composer
    /// for the user rather than vanishing.
    #[gpui::test]
    async fn a_message_for_an_agent_that_fails_to_start_stays_in_the_composer(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/nonexistent/sirio-handoff-agent",
                ))),
                std::env::temp_dir(),
                cx,
            )
        });
        chat.update_in(cx, |chat, _, cx| {
            chat.start_connection(cx);
            chat.send_when_ready("Read the file.", cx);
        });
        pump_chat_until(cx, &chat, |chat| !chat.connecting && chat.client.is_none());
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "Read the file."
        );
    }

    /// C2 fix: the composer is editable while the agent connects, so a note
    /// typed then must survive the first message going out.
    #[gpui::test]
    async fn a_draft_typed_while_connecting_survives_the_first_message(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let command = AgentCommand::new("python3").arg(CHAT_FIXTURE).arg("plain");
            Chat::new(Some(LaunchSpec::Acp(command)), std::env::temp_dir(), cx)
        });
        chat.update_in(cx, |chat, _, cx| {
            chat.start_connection(cx);
            chat.send_when_ready("Read the file.", cx);
            chat.set_composer_text("my note", cx);
        });
        pump_chat_until(cx, &chat, |chat| {
            chat.has_completed_turn
                && chat.entries.iter().any(|entry| {
                    matches!(entry, Entry::User { text, .. } if text == "Read the file.")
                })
        });
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "my note",
            "the first message must not overwrite what the user typed"
        );
    }

    /// C2 fix: when the connection fails, the held message and the typed
    /// draft are both kept in the composer, the message first.
    #[gpui::test]
    async fn a_failed_connection_keeps_both_the_message_and_the_typed_draft(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/nonexistent/sirio-handoff-agent",
                ))),
                std::env::temp_dir(),
                cx,
            )
        });
        chat.update_in(cx, |chat, _, cx| {
            chat.start_connection(cx);
            chat.send_when_ready("Read the file.", cx);
            chat.set_composer_text("my note", cx);
        });
        pump_chat_until(cx, &chat, |chat| !chat.connecting && chat.client.is_none());
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "Read the file.\n\nmy note"
        );
    }

    /// F-CHAT-01 + F-CHAT-23 + F-CHAT-18: one streamed turn renders as a
    /// user pill, an assistant reply that grows in place, a thought, a tool
    /// call card, a live usage update, and the turn footer. The fixture's
    /// go-file gate makes the in-place growth assertion deterministic.
    #[gpui::test]
    async fn a_streamed_reply_grows_one_entry_with_thought_tool_and_usage(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let fixture_dir = dir.0.to_str().expect("fixture dir is utf-8").to_string();
        let (chat, cx) = chat_view(cx, &["staged", &fixture_dir]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "hello");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        // Chunk one arrives and the fixture blocks on the go-file, so the
        // transcript must be mid-growth here: one Assistant entry holding
        // "first " and nothing after it, with the turn still streaming.
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.len() == 2
                && matches!(
                    chat.entries.last(),
                    Some(Entry::Assistant { text, .. }) if text == "first "
                )
        });
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.streaming),
            "Enter starts a streaming turn that stays active until the agent ends it"
        );
        let assistant_count = chat.read_with(&cx.cx, |chat, _| {
            chat.entries
                .iter()
                .filter(|entry| matches!(entry, Entry::Assistant { .. }))
                .count()
        });
        assert_eq!(
            assistant_count, 1,
            "the reply grows one entry in place, not one entry per chunk"
        );

        // Release the rest of the turn.
        std::fs::write(dir.0.join("go"), "go").expect("write go file");
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.len() == 5 && matches!(chat.entries.last(), Some(Entry::TurnFooter(_)))
        });

        let (assistant, thought, tool, usage, completed) = chat.read_with(&cx.cx, |chat, _| {
            let assistant = chat
                .entries
                .iter()
                .find_map(|entry| match entry {
                    Entry::Assistant { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .expect("assistant reply");
            let thought = chat
                .entries
                .iter()
                .find_map(|entry| match entry {
                    Entry::Thought { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .expect("thought chunk");
            let tool = chat
                .entries
                .iter()
                .find_map(|entry| match entry {
                    Entry::ToolCall { title, status, .. } => Some((title.clone(), status.clone())),
                    _ => None,
                })
                .expect("tool call card");
            (
                assistant,
                thought,
                tool,
                chat.context_usage.clone(),
                chat.has_completed_turn,
            )
        });
        assert_eq!(
            assistant, "first streamed",
            "both chunks land in the same growing entry"
        );
        assert_eq!(thought, "thinking hard");
        assert_eq!(tool, ("write nonce".into(), "Completed".into()));
        assert_eq!(
            usage,
            Some(ContextUsage {
                used: 53_000,
                size: 200_000,
                cost: None,
                ..Default::default()
            })
        );
        assert!(completed, "the turn completes with a footer");

        // The drawn transcript laid out the footer and the composer is back
        // to its post-turn state.
        refresh_frame(cx);
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.list_state.bounds_for_item(4).is_some()
            }),
            "the turn footer is laid out in the drawn transcript"
        );
        assert!(cx.debug_bounds("chat-status").is_some());
    }

    /// F-CHAT-30: a fenced code block exposes a local Copy control whose
    /// acknowledgement belongs to that block, not the surrounding response.
    #[gpui::test]
    async fn code_block_copy_writes_code_and_confirms(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.push_entry(Entry::Assistant {
                text: "```rust\nlet answer = 42;\n```".into(),
                document: parse_chat_markdown("```rust\nlet answer = 42;\n```"),
                stream: None,
                meta: ReplyMeta::default(),
            });
            chat
        });
        refresh_frame(cx);

        let response = cx
            .debug_bounds("assistant-response-0")
            .expect("the fenced code response is drawn");
        // The code block's copy control is positioned 5px from the
        // block's right edge and 3px from its top. Its stable element id is
        // intentionally not a GPUI debug selector, so exercise its actual hit
        // target relative to the single-block response rather than duplicating
        // the control in Sirio just for test instrumentation.
        cx.simulate_click(
            point(response.right() - px(24.0), response.top() + px(13.0)),
            Modifiers::none(),
        );
        cx.run_until_parked();

        assert_eq!(
            cx.cx.read_from_clipboard().and_then(|item| item.text()),
            Some("let answer = 42;".into()),
            "code-block Copy writes raw code, without the fence or language label"
        );
        let _ = chat;
    }

    /// F-CHAT-32: ACP diffs render an edited-files summary. Its Open action
    /// is host-routed, and each Revert passes through confirmation before the
    /// card reports either the real git result or the real failure.
    #[gpui::test]
    async fn edit_summary_opens_and_reports_revert_success_or_error(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        for args in [
            ["init"].as_slice(),
            ["config", "user.email", "test@example.invalid"].as_slice(),
            ["config", "user.name", "Sirio Test"].as_slice(),
        ] {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(&dir.0)
                    .status()
                    .expect("run git setup")
                    .success()
            );
        }
        std::fs::write(dir.0.join("edited.rs"), "old\n").expect("seed tracked file");
        assert!(
            std::process::Command::new("git")
                .args(["add", "edited.rs"])
                .current_dir(&dir.0)
                .status()
                .expect("stage seed file")
                .success()
        );
        assert!(
            std::process::Command::new("git")
                .args(["commit", "-m", "seed"])
                .current_dir(&dir.0)
                .status()
                .expect("commit seed file")
                .success()
        );
        std::fs::write(dir.0.join("edited.rs"), "new\n").expect("modify tracked file");

        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                dir.0.clone(),
                cx,
            );
            let diff = |path: &str| {
                ToolCallContentInfo::Diff(ToolCallDiff {
                    path: PathBuf::from(path),
                    old_text: Some("old\n".into()),
                    new_text: "new\n".into(),
                })
            };
            chat.push_entry(Entry::ToolCall {
                id: "edit-ok".into(),
                title: "Edit file".into(),
                status: "Completed".into(),
                kind: "Edit".into(),
                content: vec![diff("edited.rs")],
                locations: vec![],
                raw_input: None,
                raw_output: None,
                expanded: true,
                duration_ms: None,
            });
            chat.push_entry(Entry::Assistant {
                text: "done".into(),
                document: parse_chat_markdown("done"),
                stream: None,
                meta: ReplyMeta::default(),
            });
            chat.push_entry(Entry::ToolCall {
                id: "edit-stale".into(),
                title: "Edit missing file".into(),
                status: "Completed".into(),
                kind: "Edit".into(),
                content: vec![diff("missing.rs")],
                locations: vec![],
                raw_input: None,
                raw_output: None,
                expanded: true,
                duration_ms: None,
            });
            // The expanded rows live inside the zone; the turn streams so
            // it opens by itself.
            chat.streaming = true;
            chat
        });
        let opened = Rc::new(std::cell::RefCell::new(Vec::new()));
        let opened_events = opened.clone();
        cx.update(|_, cx| {
            cx.subscribe(&chat, move |_, event: &ChatEvent, _| {
                if let ChatEvent::OpenFile(path) = event {
                    opened_events.borrow_mut().push(path.clone());
                }
            })
            .detach();
        });
        refresh_frame(cx);

        let open = cx
            .debug_bounds("edit-summary-open-0-0")
            .expect("Open file is drawn");
        cx.simulate_click(open.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(opened.borrow().as_slice(), [PathBuf::from("edited.rs")]);

        let revert = cx
            .debug_bounds("edit-summary-revert-0-0")
            .expect("Revert is drawn");
        cx.simulate_click(revert.center(), Modifiers::none());
        cx.run_until_parked();
        let confirm = cx
            .debug_bounds("edit-summary-confirm-0-0")
            .expect("Revert requires confirmation");
        cx.simulate_click(confirm.center(), Modifiers::none());
        pump_chat_until(cx, &chat, |chat| {
            chat.edit_summaries
                .get(&0)
                .is_some_and(|state| !state.reverted_paths.is_empty())
        });
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("edit-summary-reverted-0-0").is_some(),
            "successful git discard is shown as reverted"
        );

        let revert = cx
            .debug_bounds("edit-summary-revert-2-0")
            .expect("second Revert is drawn");
        cx.simulate_click(revert.center(), Modifiers::none());
        cx.run_until_parked();
        let confirm = cx
            .debug_bounds("edit-summary-confirm-2-0")
            .expect("stale Revert also requires confirmation");
        cx.simulate_click(confirm.center(), Modifiers::none());
        pump_chat_until(cx, &chat, |chat| {
            chat.edit_summaries
                .get(&2)
                .is_some_and(|state| state.revert_error.is_some())
        });
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("edit-summary-error-2").is_some(),
            "failed git discard is shown on the card"
        );
    }

    /// F-CHAT-28: a protocol Task tool call becomes a subagent card; its
    /// following tool call is nested under the card and keeps its own
    /// expand/collapse control.
    #[gpui::test]
    async fn a_subagent_task_card_expands_nested_tool_calls(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["subagent"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        focus_and_type(cx, "inspect the transcript");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::SubagentTask {
                        parts,
                        status,
                        ..
                    } if status == "Completed" && !parts.is_empty()
                )
            })
        });
        refresh_frame(cx);

        assert!(
            cx.debug_bounds("subagent-task-toggle-1").is_some(),
            "the subagent task card is drawn"
        );
        // The task is its own run box, and its header row sits inside it.
        let run = cx
            .debug_bounds("tool-run-1")
            .expect("the task is a run box");
        let task_toggle = cx
            .debug_bounds("subagent-task-toggle-1")
            .expect("subagent task toggle");
        assert!(
            run.left() <= task_toggle.left()
                && task_toggle.right() <= run.right()
                && run.top() <= task_toggle.top()
                && task_toggle.bottom() <= run.bottom(),
            "the task header sits inside its run box: run={run:?} toggle={task_toggle:?}"
        );
        assert!(
            cx.debug_bounds("subagent-tool-call-toggle-1-0").is_none(),
            "nested tool calls stay collapsed with their parent card"
        );

        let task_toggle = cx
            .debug_bounds("subagent-task-toggle-1")
            .expect("subagent task toggle");
        cx.simulate_click(task_toggle.center(), Modifiers::none());
        cx.run_until_parked();
        let child = cx
            .debug_bounds("subagent-tool-call-toggle-1-0")
            .expect("expanding the task reveals its nested tool call");
        assert!(
            child.left() > task_toggle.left(),
            "a nested call is indented under the task header: child={child:?} header={task_toggle:?}"
        );

        let child_toggle = cx
            .debug_bounds("subagent-tool-call-toggle-1-0")
            .expect("nested tool call toggle");
        cx.simulate_click(child_toggle.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                matches!(
                    chat.entries.get(1),
                    Some(Entry::SubagentTask { parts, .. })
                        if matches!(parts.first(), Some(SubagentPart::Call(call)) if call.expanded)
                )
            }),
            "the nested tool call expands independently"
        );
    }

    // Ways a native subagent card can fail, and a test for each below:
    // - items that came before the card's `ToolCallStarted` are lost;
    // - a native child attaches by position, not by its card;
    // - a main call beside an open native card goes into it;
    // - a late `Opened` leaves a plain row;
    // - an item for an unknown card panics or draws a row;
    // - a background card says Completed while it works;
    // - a card ends with children still running;
    // - the ACP card stops grouping (the test above);
    // - a native `Bash` titled "spawn" becomes a card;
    // - the call's own result text is drawn in its card;
    // - the CLI's control or bidi characters reach what the card draws;
    // - a card whose connection ended keeps working, its children "running";
    // - a held card carries the launch's duration, or an ACP card gets a duration.


    fn notice(chat: &mut Chat, card: &str, item: sirio_chat::SubagentItem, cx: &mut Context<Chat>) {
        chat.apply_notice(
            sirio_chat::SessionNotice::Subagent(sirio_chat::SubagentUpdate {
                card: card.into(),
                agent: None,
                item,
            }),
            cx,
        );
    }

    fn started(id: &str, title: &str, prompt: Option<&str>) -> sirio_chat::ChatEvent {
        sirio_chat::ChatEvent::ToolCallStarted {
            id: id.into(),
            title: title.into(),
            status: "InProgress".into(),
            kind: "Think".into(),
            content: prompt
                .map(|text| vec![ToolCallContentInfo::Text(text.into())])
                .unwrap_or_default(),
            locations: vec![],
            raw_input: None,
            raw_output: None,
        }
    }

    fn completed(
        id: &str,
        status: &str,
        content: Option<Vec<ToolCallContentInfo>>,
    ) -> sirio_chat::ChatEvent {
        sirio_chat::ChatEvent::ToolCallCompleted {
            id: id.into(),
            status: status.into(),
            kind: None,
            content,
            locations: None,
            raw_input: None,
            raw_output: None,
        }
    }

    fn child_started(id: &str) -> sirio_chat::SubagentItem {
        sirio_chat::SubagentItem::ToolStarted {
            id: id.into(),
            title: "ls".into(),
            kind: "Execute".into(),
            status: "InProgress".into(),
            content: vec![],
            locations: vec![],
        }
    }

    fn card_parts(chat: &Chat, index: usize) -> &[SubagentPart] {
        match chat.entries.get(index) {
            Some(Entry::SubagentTask { parts, .. }) => parts,
            _ => panic!("entry {index} is not a card"),
        }
    }

    fn card_status(chat: &Chat, index: usize) -> String {
        match chat.entries.get(index) {
            Some(Entry::SubagentTask { status, .. }) => status.clone(),
            _ => panic!("entry {index} is not a card"),
        }
    }

    // Ways a card's file link could fail the reader:
    // - a link in a later Text part is dead because an earlier body cleared
    //   the shared press record on its own release;
    // - a press on plain text released over a link opens it;
    // - a release that ends a drag (or an OS drop) opens it;
    // - a plain click opens nothing, or the system opener is handed the URL.
    fn card_with_two_texts(
        cx: &mut TestAppContext,
    ) -> (Entity<Chat>, &mut VisualTestContext, Rc<RefCell<Vec<PathBuf>>>, TempDir) {
        let dir = TempDir::new();
        for name in ["first.rs", "second.rs"] {
            std::fs::write(dir.0.join(name), "fn main() {}\n").expect("write fixture");
        }
        let (chat, cx) = offline_chat_view(cx);
        let cwd = dir.0.clone();
        chat.update(cx, |chat, cx| {
            chat.agent_cwd = cwd;
            notice(chat, "a", sirio_chat::SubagentItem::Opened, cx);
            chat.handle_event(started("a", "Explore", None), cx);
            let text = |t: &str| sirio_chat::SubagentItem::Text(t.into());
            notice(chat, "a", text("`first.rs` then a long run of plain words after it"), cx);
            notice(chat, "a", child_started("c1"), cx);
            notice(chat, "a", text("`second.rs` then a long run of plain words after it"), cx);
            let at = chat.entries.len() - 1;
            chat.toggle_subagent_task_expanded(at, cx);
        });
        let opened = Rc::new(RefCell::new(Vec::new()));
        let seen = opened.clone();
        cx.update(|_, app| {
            app.subscribe(&chat, move |_, event: &ChatEvent, _| {
                if let ChatEvent::OpenFileAt { path, .. } = event {
                    seen.borrow_mut().push(path.clone());
                }
            })
            .detach();
        });
        cx.simulate_resize(size(px(900.0), px(700.0)));
        refresh_frame(cx);
        (chat, cx, opened, dir)
    }

    fn card_event(
        cx: &mut VisualTestContext,
        position: gpui::Point<Pixels>,
        down: bool,
        button: MouseButton,
    ) {
        if down {
            cx.simulate_event(gpui::MouseDownEvent {
                position,
                modifiers: Modifiers::none(),
                button,
                click_count: 1,
                first_mouse: false,
            });
        } else {
            cx.simulate_event(gpui::MouseUpEvent {
                position,
                modifiers: Modifiers::none(),
                button,
                click_count: 1,
            });
        }
    }

    fn text_part_point(
        cx: &mut VisualTestContext,
        part: usize,
        dx: f32,
    ) -> gpui::Point<Pixels> {
        let selector = match part {
            0 => "subagent-text-0-0",
            _ => "subagent-text-0-2",
        };
        let bounds = cx.debug_bounds(selector).expect("the card's text is drawn");
        point(bounds.left() + px(dx), bounds.top() + px(8.0))
    }

    #[gpui::test]
    async fn a_file_link_in_any_text_part_of_a_card_opens_on_a_click(cx: &mut TestAppContext) {
        let (_chat, cx, opened, dir) = card_with_two_texts(cx);
        for (part, name) in [(0, "first.rs"), (2, "second.rs")] {
            let on_link = text_part_point(cx, part, 4.0);
            card_event(cx, on_link, true, MouseButton::Left);
            card_event(cx, on_link, false, MouseButton::Left);
            cx.run_until_parked();
            let last_is_the_file = opened.borrow().last() == Some(&dir.0.join(name));
            assert!(last_is_the_file, "part {part} opens its own file");
        }
        assert_eq!(opened.borrow().len(), 2, "one open per click");
        let system_opener_used = cx.cx.opened_url().is_some();
        assert!(!system_opener_used, "the system opener is never handed a file");
    }

    // Ways a card's link could open without a click:
    // - a press on plain text and a release over the link (a drag's end) opens it;
    // - a release with no press at all (an OS drop's synthetic release) opens it.
    // Removing the press-record match (`pressed == Some(url)`) makes both open.
    #[gpui::test]
    async fn a_press_off_the_link_or_no_press_at_all_opens_nothing(cx: &mut TestAppContext) {
        let (_chat, cx, opened, _dir) = card_with_two_texts(cx);
        let on_link = text_part_point(cx, 2, 4.0);
        let on_plain = text_part_point(cx, 2, 200.0);
        card_event(cx, on_plain, true, MouseButton::Left);
        card_event(cx, on_link, false, MouseButton::Left);
        card_event(cx, on_link, false, MouseButton::Left);
        cx.run_until_parked();
        assert!(opened.borrow().is_empty(), "no click, no open");
        let system_opener_used = cx.cx.opened_url().is_some();
        assert!(!system_opener_used, "the system opener is never handed a file");
    }

    // Ways a right release could open a card's link: the release handler skips any
    // button but the left one; without that, a left press on the link followed by a
    // right release over it opens the file. (A right press would open the transcript
    // menu, which swallows what follows, so the right button is the release here.)
    #[gpui::test]
    async fn a_right_release_on_a_pressed_link_opens_nothing(cx: &mut TestAppContext) {
        let (_chat, cx, opened, _dir) = card_with_two_texts(cx);
        let on_link = text_part_point(cx, 2, 4.0);
        card_event(cx, on_link, true, MouseButton::Left);
        card_event(cx, on_link, false, MouseButton::Right);
        cx.run_until_parked();
        assert!(opened.borrow().is_empty(), "a right release is not a click");
    }

    // Ways a drop could open a card's link: a left press on the link, then an OS
    // file drop onto it, whose release is not a click. Removing the
    // `has_active_drag` return makes the dropped release open the file.
    #[gpui::test]
    async fn a_file_drop_on_a_pressed_link_opens_nothing(cx: &mut TestAppContext) {
        let (_chat, cx, opened, _dir) = card_with_two_texts(cx);
        let on_link = text_part_point(cx, 2, 4.0);
        card_event(cx, on_link, true, MouseButton::Left);
        cx.simulate_event(gpui::FileDropEvent::Entered {
            position: on_link,
            paths: gpui::ExternalPaths(Default::default()),
        });
        cx.simulate_event(gpui::FileDropEvent::Submit { position: on_link });
        cx.simulate_event(gpui::FileDropEvent::Exited);
        cx.run_until_parked();
        assert!(opened.borrow().is_empty(), "a drop is not a click");
        let system_opener_used = cx.cx.opened_url().is_some();
        assert!(!system_opener_used, "the system opener is never handed a file");
    }

    // The menu is on every Markdown body (spec 5.6): a right press on a link in a card's text
    // offers the link's two rows, and Open link opens as a click on it does.
    #[gpui::test]
    async fn a_right_press_on_a_card_link_offers_the_link_items(cx: &mut TestAppContext) {
        let (_chat, cx, opened, dir) = card_with_two_texts(cx);
        let on_link = text_part_point(cx, 2, 4.0);
        right_click(cx, on_link);
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("transcript-context-open-link").is_some(),
            "Open link over a link in a card"
        );
        assert!(cx.debug_bounds("transcript-context-copy-link").is_some());
        choose_composer_context_item(cx, "transcript-context-open-link");
        assert_eq!(opened.borrow().as_slice(), [dir.0.join("second.rs")]);
    }

    #[gpui::test]
    async fn items_before_the_card_are_kept(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            notice(chat, "a", sirio_chat::SubagentItem::Opened, cx);
            notice(chat, "a", sirio_chat::SubagentItem::Text("Hi.".into()), cx);
            notice(chat, "a", sirio_chat::SubagentItem::Thinking("Hm.".into()), cx);
            assert!(chat.entries.is_empty(), "nothing is drawn before the card");
            chat.handle_event(started("a", "Explore", Some("Go.")), cx);
            let Some(Entry::SubagentTask {
                by_parent,
                expanded,
                parts,
                ..
            }) = chat.entries.last()
            else {
                panic!("the call became a card");
            };
            assert!(*by_parent && !*expanded);
            assert!(matches!(parts.as_slice(), [
                SubagentPart::Prompt { text: p },
                SubagentPart::Text { text: t, .. },
                SubagentPart::Thought { text: h, open: false, .. },
            ] if p == "Go." && t == "Hi." && h == "Hm."));
        });
    }

    #[gpui::test]
    async fn a_native_child_goes_to_its_own_card_not_the_latest(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            for card in ["a", "b"] {
                notice(chat, card, sirio_chat::SubagentItem::Opened, cx);
                chat.handle_event(started(card, "Explore", None), cx);
            }
            notice(chat, "a", child_started("c1"), cx);
            assert!(matches!(card_parts(chat, 0), [SubagentPart::Call(call)] if call.id == "c1"));
            assert!(card_parts(chat, 1).is_empty());
        });
    }

    #[gpui::test]
    async fn a_main_call_beside_an_open_native_card_stays_top_level(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            notice(chat, "a", sirio_chat::SubagentItem::Opened, cx);
            chat.handle_event(started("a", "Explore", None), cx);
            chat.handle_event(started("ls", "ls", None), cx);
            assert!(matches!(chat.entries.last(), Some(Entry::ToolCall { id, .. }) if id == "ls"));
            assert!(card_parts(chat, 0).is_empty());
            let before = chat.entries.len();
            notice(chat, "missing", sirio_chat::SubagentItem::Text("x".into()), cx);
            assert_eq!(chat.entries.len(), before, "an unknown card adds no row");
            assert!(card_parts(chat, 0).is_empty());
        });
    }

    #[gpui::test]
    async fn a_late_open_turns_the_row_into_a_card(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.handle_event(started("a", "Explore", Some("Go.")), cx);
            assert!(matches!(chat.entries.last(), Some(Entry::ToolCall { .. })));
            notice(chat, "a", sirio_chat::SubagentItem::Opened, cx);
            notice(chat, "a", sirio_chat::SubagentItem::Text("Hi.".into()), cx);
            assert_eq!(chat.entries.len(), 1, "turned in place");
            assert!(matches!(card_parts(chat, 0), [
                SubagentPart::Prompt { text: p },
                SubagentPart::Text { text: t, .. },
            ] if p == "Go." && t == "Hi."));
        });
    }

    #[gpui::test]
    async fn a_background_card_runs_until_its_task_ends(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            notice(chat, "a", sirio_chat::SubagentItem::Opened, cx);
            chat.handle_event(started("a", "Explore", None), cx);
            notice(chat, "a", child_started("c1"), cx);
            chat.handle_event(
                sirio_chat::ChatEvent::BackgroundTask(sirio_chat::BackgroundTaskEvent::Started {
                    task_id: "t".into(),
                    tool_use_id: Some("a".into()),
                    task_type: None,
                    description: "Explore".into(),
                }),
                cx,
            );
            chat.handle_event(completed("a", "Completed", None), cx);
            assert_eq!(card_status(chat, 0), "InProgress");
            notice(chat, "a", sirio_chat::SubagentItem::Text("Later.".into()), cx);
            assert!(matches!(card_parts(chat, 0).last(), Some(SubagentPart::Text { .. })));
            chat.handle_event(
                sirio_chat::ChatEvent::BackgroundTask(sirio_chat::BackgroundTaskEvent::Ended {
                    task_id: "t".into(),
                    status: "completed".into(),
                }),
                cx,
            );
            assert_eq!(card_status(chat, 0), "Completed");
            assert!(matches!(
                chat.entries.first(),
                Some(Entry::SubagentTask { duration_ms: Some(_), .. })
            ), "the end of the task measures the card");
            assert!(card_parts(chat, 0).iter().any(|part| matches!(
                part,
                SubagentPart::Call(call) if call.id == "c1" && call.status == "Cancelled"
            )));
        });
    }

    #[gpui::test]
    async fn a_reset_connection_ends_a_held_card(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            notice(chat, "a", sirio_chat::SubagentItem::Opened, cx);
            chat.handle_event(started("a", "Explore", None), cx);
            notice(chat, "a", child_started("c1"), cx);
            chat.handle_event(
                sirio_chat::ChatEvent::BackgroundTask(sirio_chat::BackgroundTaskEvent::Started {
                    task_id: "t".into(),
                    tool_use_id: Some("a".into()),
                    task_type: None,
                    description: "Explore".into(),
                }),
                cx,
            );
            chat.handle_event(completed("a", "Completed", None), cx);
            assert_eq!(card_status(chat, 0), "InProgress");
            assert!(matches!(
                chat.entries.first(),
                Some(Entry::SubagentTask { duration_ms: None, .. })
            ), "a held card has no duration yet");
            chat.reset_background_tasks(cx);
            assert_eq!(card_status(chat, 0), "Cancelled");
            assert!(matches!(card_parts(chat, 0), [SubagentPart::Call(call)]
                if call.status == "Cancelled"));
            assert!(chat.background_cards.is_empty());
        });
    }

    #[gpui::test]
    async fn a_failed_card_shows_its_error(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            notice(chat, "a", sirio_chat::SubagentItem::Opened, cx);
            chat.handle_event(started("a", "Explore", None), cx);
            chat.handle_event(
                completed(
                    "a",
                    "Failed",
                    Some(vec![ToolCallContentInfo::Text("Agent type not found".into())]),
                ),
                cx,
            );
            assert!(matches!(card_parts(chat, 0), [
                SubagentPart::Text { text, .. }
            ] if text == "Agent type not found"));
        });
    }

    #[gpui::test]
    async fn a_card_never_draws_its_own_result(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            notice(chat, "a", sirio_chat::SubagentItem::Opened, cx);
            chat.handle_event(started("a", "Explore", None), cx);
            notice(chat, "a", sirio_chat::SubagentItem::Text("Done.".into()), cx);
            chat.handle_event(
                completed("a", "Completed", Some(vec![ToolCallContentInfo::Text("Done.".into())])),
                cx,
            );
            assert_eq!(card_parts(chat, 0).len(), 1);
            assert_eq!(card_status(chat, 0), "Completed");
        });
    }

    #[gpui::test]
    async fn a_native_bash_titled_spawn_stays_a_row(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("control.jsonl");
        let (chat, cx) = claude_chat_logging_controls(cx, "effort_ladder", &log);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        chat.update(cx, |chat, cx| {
            chat.handle_event(started("b", "spawn the server", None), cx);
            assert!(matches!(chat.entries.last(), Some(Entry::ToolCall { id, .. }) if id == "b"));
        });
    }

    #[gpui::test]
    async fn text_from_the_cli_is_cleaned_before_the_card_keeps_it(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        // Built at run time: no literal bidi character in the source.
        let bidi = char::from_u32(0x202E).unwrap();
        chat.update(cx, |chat, cx| {
            notice(chat, "a", sirio_chat::SubagentItem::Opened, cx);
            notice(chat, "a", sirio_chat::SubagentItem::Text(format!("a{bidi}b")), cx);
            chat.handle_event(started("a", "Ex\u{1b}[31mplore", Some(&format!("p{bidi}q"))), cx);
            let Some(Entry::SubagentTask { title, parts, .. }) = chat.entries.last() else {
                panic!("a card");
            };
            let shown = format!("{title}{}", parts.iter().map(|part| match part {
                SubagentPart::Prompt { text } | SubagentPart::Text { text, .. } => text.as_str(),
                _ => "",
            }).collect::<String>());
            assert!(!shown.contains(bidi) && !shown.contains('\u{1b}'));
        });
    }

    /// F-CHAT-23: a permission request with no renderable choice is not
    /// silently stranded; Dismiss is drawn and answers ACP with cancellation,
    /// not with a rejection option.
    #[gpui::test]
    async fn an_unrenderable_permission_can_be_dismissed(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["permission-unrenderable"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        focus_and_type(cx, "run the unknown permission");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        options,
                        text_input: None,
                        resolved: None,
                        expired: false,
                        ..
                    } if options.is_empty()
                )
            })
        });
        refresh_frame(cx);

        assert!(
            cx.debug_bounds("question-dock-dismiss").is_some(),
            "the dock offers Dismiss for a request with nothing to choose"
        );
        assert!(
            cx.debug_bounds("permission-option-allow").is_none(),
            "unrenderable permissions do not invent an option button"
        );

        let dismiss = cx
            .debug_bounds("question-dock-dismiss")
            .expect("dismiss control");
        cx.simulate_click(dismiss.center(), Modifiers::none());
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        dismissed: true,
                        resolved: None,
                        expired: true,
                        ..
                    }
                )
            }) && chat.has_completed_turn
        });
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.pending_question().is_some()),
            "dismissing the request clears the pending state"
        );
    }

    /// F-CHAT-23 regression: a finish-line critic reported that dismissing
    /// an unrenderable permission wipes the *entire* transcript to an empty
    /// array, not just the dismissed entry — reproduced (per the critic)
    /// with prior turns already present. This drives exactly that shape:
    /// one turn dismissed and settled, then a second turn's unrenderable
    /// permission dismissed by a real simulated click, and asserts the
    /// first turn's three entries are still there afterwards.
    #[gpui::test]
    async fn dismissing_a_later_permission_does_not_wipe_earlier_turns(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["permission-unrenderable"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        // Turn 1: send, wait for its unrenderable permission, dismiss it.
        focus_and_type(cx, "first");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        resolved: None,
                        expired: false,
                        ..
                    }
                )
            })
        });
        refresh_frame(cx);
        let dismiss1 = cx
            .debug_bounds("question-dock-dismiss")
            .expect("first dismiss control");
        cx.simulate_click(dismiss1.center(), Modifiers::none());
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| chat.has_completed_turn && !chat.streaming);

        let entries_after_turn_one = chat.read_with(&*cx, |chat, _| chat.entries.len());
        assert_eq!(
            entries_after_turn_one, 3,
            "turn 1 should have settled to user + dismissed-permission + turn-footer"
        );

        // Turn 2: send again, wait for its own unrenderable permission,
        // dismiss THAT one, and check turn 1's entries are still present.
        refresh_frame(cx);
        focus_and_type(cx, "second");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        resolved: None,
                        expired: false,
                        ..
                    }
                )
            })
        });
        refresh_frame(cx);
        let dismiss2 = cx
            .debug_bounds("question-dock-dismiss")
            .expect("second dismiss control");
        cx.simulate_click(dismiss2.center(), Modifiers::none());
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| chat.has_completed_turn && !chat.streaming);

        chat.read_with(&cx.cx, |chat, _| {
            assert_eq!(
                chat.entries.len(),
                6,
                "dismissing turn 2's permission must not touch turn 1's three \
                 entries: got {:?}",
                chat.entries
            );
            assert!(
                matches!(chat.entries.first(), Some(Entry::User { text, .. }) if text == "first"),
                "turn 1's user message must survive turn 2's dismiss: {:?}",
                chat.entries.first()
            );
        });
    }

    /// F-CHAT-25 (option answers): a permission prompt renders both option
    /// buttons in the drawn frame and each answer is recorded on the card.
    #[gpui::test]
    async fn a_permission_prompt_answers_both_ways(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["permission"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        let send = |cx: &mut VisualTestContext, text: &str| {
            focus_and_type(cx, text);
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
        };

        // First prompt: answer Allow.
        send(cx, "may I?");
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Permission { resolved: None, .. }))
        });
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.can_send()),
            "the composer cannot send while a permission is pending (F-CHAT-05)"
        );
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("permission-option-allow").is_some()
                && cx.debug_bounds("permission-option-deny").is_some(),
            "both permission answers are drawn as buttons"
        );
        let allow = cx
            .debug_bounds("permission-option-allow")
            .expect("allow button");
        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
        cx.simulate_click(allow.center(), Modifiers::none());
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(entry, Entry::Permission { resolved: Some(choice), .. } if choice == "Allow once")
            }) && chat.has_completed_turn
        });

        // Second prompt: answer Deny against the same connection.
        send(cx, "second?");
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Permission { resolved: None, .. }))
        });
        refresh_frame(cx);
        let deny = cx
            .debug_bounds("permission-option-deny")
            .expect("deny button");
        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
        cx.simulate_click(deny.center(), Modifiers::none());
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(entry, Entry::Permission { resolved: Some(choice), .. } if choice == "Deny once")
            }) && chat
                .entries
                .iter()
                .filter(|entry| matches!(entry, Entry::TurnFooter(_)))
                .count()
                == 2
        });
        let (answered, footers) = chat.read_with(&cx.cx, |chat, _| {
            let answered = chat
                .entries
                .iter()
                .filter_map(|entry| match entry {
                    Entry::Permission {
                        resolved: Some(choice),
                        ..
                    } => Some(choice.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let footers = chat
                .entries
                .iter()
                .filter(|entry| matches!(entry, Entry::TurnFooter(_)))
                .count();
            (answered, footers)
        });
        assert_eq!(answered, vec!["Allow once", "Deny once"]);
        assert_eq!(footers, 2, "both answered turns complete");
    }

    /// F-CHAT-05: a genuinely unresolved permission request takes the whole
    /// composer out of service — its own distinct placeholder, not the
    /// ordinary mid-turn "queue-placeholder", and typed characters/Enter are
    /// refused outright rather than silently queued.
    #[gpui::test]
    async fn permission_wait_disables_the_composer_and_shows_its_own_placeholder(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = chat_view(cx, &["permission"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "may I?");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Permission { resolved: None, .. }))
        });
        refresh_frame(cx);

        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.composer_placeholder()),
            "Waiting for permission response…".to_string(),
            "the permission-wait placeholder replaces the ordinary queue placeholder"
        );

        let entries_before = chat.read_with(&*cx, |chat, _| chat.entries.len());
        focus_and_type(cx, "should not appear");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        refresh_frame(cx);

        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.draft.trim().is_empty()
                && chat.attachments.is_empty()),
            "the disabled editor must refuse typed characters entirely"
        );
        assert_eq!(
            chat.read_with(&*cx, |chat, _| chat.entries.len()),
            entries_before,
            "Enter must not send or queue while a permission is pending"
        );
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.composer_placeholder()),
            "Waiting for permission response…".to_string(),
            "the placeholder survives the blocked keystrokes"
        );
    }

    /// F-CHAT-05 (H5-drive): a wave-G critic live-drove a genuinely offline
    /// agent (Codex ACP, refuses to launch without auth) and reported that,
    /// while the distinct offline placeholder correctly appeared before
    /// typing, pressing Return after typing "silently cleared the draft"
    /// instead of visibly disabling the field. That reading did not
    /// reproduce structurally at the time, and a wave-I critic later live-
    /// drove the disabled-vs-enabled question directly and confirmed the
    /// reference (`ChatComposerView.swift`) genuinely disables the editor
    /// for `.disconnected` — the composer here now matches that. What must
    /// keep holding regardless of *how* the editor is taken out of service:
    /// a draft typed before the connection dropped is never touched by
    /// going offline. The draft is seeded directly (bypassing the now-
    /// disabled `insert_text` path) to model exactly that "already there
    /// when disconnect happened" case, since real timing can't reliably
    /// land a keystroke inside the fleeting `connecting` window before the
    /// missing-binary launch fails.
    #[gpui::test]
    async fn offline_enter_never_discards_the_typed_draft(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            )
        });
        cx.executor().allow_parking();
        cx.run_until_parked();
        chat.read_with(cx, |chat, _| {
            assert!(
                chat.client.is_none(),
                "the missing binary must fail to launch"
            );
        });

        chat.update(cx, |chat, cx| {
            chat.set_composer_text("hello offline test", cx);
        });
        refresh_frame(cx);
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "hello offline test",
            "a draft already in the composer when disconnect happened must render untouched"
        );

        // Further typing must be refused outright — the editor is disabled,
        // not merely "won't send" — and Enter must be equally inert.
        focus_and_type(cx, " more");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        refresh_frame(cx);
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "hello offline test",
            "a disabled offline composer must never silently discard or extend the user's draft"
        );
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.client.is_none() && !chat.connecting),
            "a blocked Enter must not itself start a new connection attempt"
        );
    }

    /// F-CHAT-25: the "listed option" arm -- a structured question with
    /// populated wire options renders clickable pills instead of a
    /// free-text field; clicking one records the choice on the card,
    /// clears the dock, and the agent receives the chosen option id.
    /// Sibling of `a_text_answer_leaves_the_surface_and_clears_the_dock`
    /// below, which drives the text-field arm; this is the arm that was
    /// never re-driven when a later pass touched an unrelated part of the
    /// row.
    #[gpui::test]
    async fn a_listed_option_leaves_the_surface_and_clears_the_dock(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["question-options"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "which color?");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        // The question is pending: option pills are drawn, not a text
        // field, and the dock names the asker.
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        resolved: None,
                        expired: false,
                        ..
                    }
                )
            })
        });
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("question-answer-input").is_none(),
            "populated wire options must render pills, not the text field"
        );
        assert!(
            cx.debug_bounds("permission-option-blue").is_some()
                && cx.debug_bounds("permission-option-green").is_some(),
            "both listed options are drawn as clickable pills"
        );
        assert!(
            cx.debug_bounds("question-dock").is_some(),
            "the dock is drawn while the question is open"
        );
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.pending_question()
                    .is_some_and(|(_, title)| title == "Which color?")
            }),
            "the question is named by its own header, not the asking tool"
        );

        // Click the Blue pill.
        let blue = cx
            .debug_bounds("permission-option-blue")
            .expect("the Blue pill is drawn");
        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
        cx.simulate_click(blue.center(), Modifiers::none());
        cx.run_until_parked();

        // The choice left the surface: the card records it, the dock is
        // gone, and the agent received it (echoed back in the turn).
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        resolved: Some(choice),
                        ..
                    } if choice == "Blue"
                )
            }) && chat.has_completed_turn
        });
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.pending_question().is_some()),
            "clicking a listed option clears the pending state"
        );
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("question-dock").is_none(),
            "the dock is gone after the click"
        );
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.entries.iter().any(|entry| {
                    matches!(
                        entry,
                        Entry::Assistant { text, .. } if text.contains("You picked: blue")
                    )
                })
            }),
            "the agent received the clicked option's id and echoed it back"
        );
    }

    /// F-CHAT-25 + F-CHAT-26: a structured question renders with a free-text
    /// field in the dock; typing an answer and pressing Enter records it on
    /// the card, clears the dock,
    /// and the agent echoes the text back — the answer leaves the surface
    /// end to end.
    #[gpui::test]
    async fn a_text_answer_leaves_the_surface_and_clears_the_dock(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["question"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "which color?");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        // The question is pending: the dock offers the text field and names
        // the asker.
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        resolved: None,
                        expired: false,
                        ..
                    }
                )
            })
        });
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("question-answer-input").is_some(),
            "the pending question offers a text answer field"
        );
        assert!(
            cx.debug_bounds("question-answer-send").is_none()
                && cx.debug_bounds("question-answer-cancel").is_none(),
            "the dock's field answers with Enter and withdraws with Escape; \
             it carries no Send or Cancel buttons"
        );
        assert!(
            cx.debug_bounds("question-dock").is_some(),
            "the dock is drawn while the question is open"
        );
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.pending_question()
                    .is_some_and(|(_, title)| title == "Which color?")
            }),
            "the question is named by its own header, not the asking tool"
        );

        // Focus the field, type the answer, send it with Enter.
        let field = cx
            .debug_bounds("question-answer-input")
            .expect("the answer field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input("Blue");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        // The answer left the surface: the card records it, the dock is
        // gone, and the agent received it (echoed back in the turn).
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        resolved: Some(choice),
                        ..
                    } if choice == "Blue"
                )
            }) && chat.has_completed_turn
        });
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.pending_question().is_some()),
            "answering the question clears the pending state"
        );
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("question-dock").is_none(),
            "the dock is gone after the answer"
        );
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.entries.iter().any(|entry| {
                    matches!(
                        entry,
                        Entry::Assistant { text, .. } if text.contains("You chose: Blue")
                    )
                })
            }),
            "the agent received the typed answer and echoed it back"
        );
    }

    /// F-CHAT-25 (Cancel): withdrawing a pending question marks the card
    /// no longer answerable and clears the dock; the turn still
    /// completes.
    #[gpui::test]
    async fn cancel_on_a_question_closes_it_without_an_answer(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["question"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "which color?");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        resolved: None,
                        expired: false,
                        ..
                    }
                )
            })
        });
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("question-dock").is_some(),
            "the pending bar shows before the cancel"
        );

        let field = cx
            .debug_bounds("question-answer-input")
            .expect("the answer field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();

        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        resolved: None,
                        expired: true,
                        ..
                    }
                )
            }) && chat.has_completed_turn
        });
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.pending_question().is_some()),
            "cancelling the question clears the pending state"
        );
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("question-dock").is_none(),
            "the pending bar is gone after the cancel"
        );
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.entries.iter().any(|entry| {
                    matches!(
                        entry,
                        Entry::Permission {
                            expired: true,
                            resolved: None,
                            ..
                        }
                    )
                })
            }),
            "the cancelled card stays in the transcript as no-longer-answerable"
        );
    }

    /// F-CHAT-27: cancelling the turn while its question is unanswered
    /// expires the card — the transcript says so, the pending state ends,
    /// and the composer is usable again instead of waiting forever.
    #[gpui::test]
    async fn a_question_whose_turn_ends_unanswered_expires_instead_of_waiting(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = chat_view(cx, &["question-expire"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "which color?");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        resolved: None,
                        expired: false,
                        ..
                    }
                )
            })
        });
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("question-dock").is_some(),
            "the pending bar is up while the question is open"
        );

        // Escape from the composer cancels the turn; the dock's own Escape
        // withdraws only the question. Give the keyboard back first.
        let composer = cx.debug_bounds("composer").expect("the composer is drawn");
        cx.simulate_click(composer.center(), Modifiers::none());
        cx.run_until_parked();

        // Escape cancels the turn; the protocol answers the pending
        // permission with `cancelled`, and the card must expire instead of
        // leaving the surface waiting on a decision nothing can deliver.
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        resolved: None,
                        expired: true,
                        ..
                    }
                )
            }) && chat.has_completed_turn
        });
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.pending_question().is_some()),
            "an expired question is no longer pending"
        );
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.streaming),
            "the turn ended; the surface is not stuck streaming"
        );
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("question-dock").is_none(),
            "the pending bar clears when the question expires"
        );
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.entries.iter().any(|entry| {
                    matches!(
                        entry,
                        Entry::Permission {
                            expired: true,
                            resolved: None,
                            ..
                        }
                    )
                })
            }),
            "the expired card stays in the transcript"
        );

        // The composer is usable again: a fresh turn completes.
        focus_and_type(cx, "still alive?");
        cx.simulate_keystrokes("enter");
        pump_chat_until(cx, &chat, |chat| {
            let footers = chat
                .entries
                .iter()
                .filter(|entry| matches!(entry, Entry::TurnFooter(_)))
                .count();
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::User { text, .. } if text == "still alive?"))
                && footers >= 2
        });
    }

    /// F-CHAT-24: a plan renders as a named Plan card with its entries; a
    /// pending approval draws its option buttons in the dock, and the
    /// approved plan advances in place.
    #[gpui::test]
    async fn a_plan_renders_approval_attaches_and_the_plan_advances(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plan"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "plan this");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        // The plan card is up with both entries pending and its approval
        // buttons attached (the permission named the plan tool).
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Plan {
                        entries,
                        approval:
                            Some(PlanApproval {
                                resolved: None,
                                expired: false,
                                ..
                            }),
                    } if entries.len() == 2
                        && entries.iter().all(|row| row.status == "pending")
                )
            })
        });
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.pending_question()
                    .is_some_and(|(_, title)| title == "Exit plan mode")
            }),
            "a pending plan approval counts as the pending question"
        );
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("permission-option-approve").is_some()
                && cx.debug_bounds("permission-option-keep").is_some(),
            "the plan approval renders both decision buttons"
        );
        assert!(
            cx.debug_bounds("question-dock").is_some(),
            "the dock covers the plan approval"
        );
        let dock = cx.debug_bounds("question-dock").expect("the dock is drawn");
        let approve = cx
            .debug_bounds("permission-option-approve")
            .expect("approve is drawn");
        assert!(
            approve.top() >= dock.top() && approve.bottom() <= dock.bottom(),
            "the plan is approved from the dock, not from the Plan card"
        );

        // Approve: the decision leaves the surface, the plan advances.
        let approve = cx
            .debug_bounds("permission-option-approve")
            .expect("approve button");
        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
        cx.simulate_click(approve.center(), Modifiers::none());
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Plan {
                        entries,
                        approval:
                            Some(PlanApproval {
                                resolved: Some(choice),
                                ..
                            }),
                    } if choice == "Approve plan"
                        && entries.iter().any(|row| {
                            row.content == "Read the design" && row.status == "completed"
                        })
                        && entries.iter().any(|row| {
                            row.content == "Implement it" && row.status == "in_progress"
                        })
                )
            }) && chat.has_completed_turn
        });
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.pending_question().is_some()),
            "approving the plan clears the pending state"
        );
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("question-dock").is_none(),
            "the dock clears after the approval"
        );
    }

    /// F-CHAT-03 + the stream-death seam: a transport that dies mid-reply
    /// is the agent's own process going away, not one request being
    /// rejected — the stated error card offers "Restart agent" (not the
    /// generic "Retry"), and clicking it reconnects and completes a later
    /// turn.
    #[gpui::test]
    async fn a_stream_that_dies_mid_reply_states_the_error_and_restart_recovers(
        cx: &mut TestAppContext,
    ) {
        let dir = TempDir::new();
        let fixture_dir = dir.0.to_str().expect("fixture dir is utf-8").to_string();
        let (chat, cx) = chat_view(cx, &["death-then-ok", &fixture_dir]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "hello");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        // The fixture streams "partial" and dies; the transcript must state
        // the death instead of looking like a normal empty reply — and
        // correctly, as the agent's process being gone (F-CHAT-03), not a
        // rejected request (`ErrorKind::Connection`).
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Error {
                        retryable: true,
                        kind: ErrorKind::Disconnected,
                        ..
                    }
                )
            }) && !chat.streaming
        });
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.entries.iter().any(
                    |entry| matches!(entry, Entry::Assistant { text, .. } if text == "partial "),
                )
            }),
            "what arrived before the death stays in the transcript"
        );
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("chat-retry").is_none(),
            "the agent's own process died, so this must not offer the \
             generic Retry"
        );
        let restart = cx
            .debug_bounds("chat-restart-agent")
            .expect("the drawn error card offers Restart agent");

        // Restart relaunches the agent; the second fixture invocation
        // behaves, so the disconnected card is cleared and a later turn
        // completes.
        cx.simulate_click(restart.center(), Modifiers::none());
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.client.is_some()
                && !chat.entries.iter().any(|entry| {
                    matches!(
                        entry,
                        Entry::Error {
                            kind: ErrorKind::Disconnected,
                            ..
                        }
                    )
                })
        });
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.connecting),
            "a recovered chat is no longer connecting"
        );

        // The agent died in the middle of "hello" and an ACP agent cannot resume: the restart
        // says so and hands the message back (spec §5.3), which this turn then replaces.
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "hello",
            "the message that was lost is back in the composer"
        );
        chat.update(cx, |chat, cx| chat.set_composer_text("", cx));

        focus_and_type(cx, "again");
        cx.simulate_keystrokes("enter");
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Assistant { text, .. } if text == "alive "))
                && chat.has_completed_turn
        });
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.entries
                    .iter()
                    .any(|entry| matches!(entry, Entry::User { text, .. } if text == "again"))
            }),
            "the recovered connection takes a new turn"
        );
    }

    /// F-CHAT-07 + the cancelled-request seam: Escape stops a streaming turn
    /// and the transcript footer states the cancellation instead of looking
    /// like an ordinary completion. A later, normally-ended turn stays plain.
    #[gpui::test]
    async fn escape_cancels_the_stream_and_the_transcript_states_it(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["cancel"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "hello");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.streaming
                && chat.entries.iter().any(
                    |entry| matches!(entry, Entry::Assistant { text, .. } if text == "partial "),
                )
        });

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.streaming),
            "Escape immediately stops the streaming turn"
        );

        // The agent answers the cancelled prompt; the footer states it.
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::TurnFooter(text) if text.contains("cancelled")))
        });
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.entries.iter().any(
                    |entry| matches!(entry, Entry::Assistant { text, .. } if text == "partial "),
                )
            }),
            "the partial reply stays visible under the cancelled footer"
        );

        // The composer is usable again; a normal next turn is not marked.
        focus_and_type(cx, "again");
        cx.simulate_keystrokes("enter");
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(
                |entry| matches!(entry, Entry::TurnFooter(text) if !text.contains("cancelled")),
            )
        });
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.has_completed_turn),
            "a later turn completes normally"
        );
    }

    /// D-CHAT-02: while a turn streams, the send control keeps its `"send"`
    /// selector but draws the stop state, and a real click on it cancels
    /// through the same path as Escape — the footer states the cancellation
    /// and the control returns to send afterwards.
    #[gpui::test]
    async fn stop_click_cancels_the_stream_and_the_transcript_states_it(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["cancel"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "hello");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.streaming
                && chat.entries.iter().any(
                    |entry| matches!(entry, Entry::Assistant { text, .. } if text == "partial "),
                )
        });
        refresh_frame(cx);

        // The control is the same `"send"` element, drawn as stop.
        assert!(
            cx.debug_bounds("send").is_some(),
            "the control keeps its send selector while streaming"
        );
        assert!(
            cx.debug_bounds("stop-glyph").is_some(),
            "the stop state is drawn while the turn runs"
        );

        let stop = cx.debug_bounds("send").expect("the stop control is drawn");
        cx.simulate_click(stop.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.streaming),
            "a real click on the control stops the streaming turn"
        );
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("stop-glyph").is_none(),
            "the stop state is gone once the turn is stopped"
        );

        // The agent answers the cancelled prompt; the footer states it.
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::TurnFooter(text) if text.contains("cancelled")))
        });
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.entries.iter().any(
                    |entry| matches!(entry, Entry::Assistant { text, .. } if text == "partial "),
                )
            }),
            "the partial reply stays visible under the cancelled footer"
        );

        // The composer is usable again, with the plain placeholder, and a
        // normal next turn completes unmarked.
        focus_and_type(cx, "again");
        cx.simulate_keystrokes("enter");
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(
                |entry| matches!(entry, Entry::TurnFooter(text) if !text.contains("cancelled")),
            )
        });
        refresh_frame(cx);
        assert!(cx.debug_bounds("stop-glyph").is_none());
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.composer_placeholder())
                != "Type to queue for the next turn…",
            "the idle composer is not queueing"
        );
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.has_completed_turn),
            "the later turn completes normally"
        );
    }

    /// D-CHAT-03, completion half: while a turn streams the composer stays
    /// editable, its placeholder says the next Enter queues, Enter commits
    /// the draft as the queued item, and when the turn completes the queued
    /// item arrives as the next user turn exactly once. Text left
    /// uncommitted at turn end stays in the composer and never auto-sends.
    #[gpui::test]
    async fn enter_during_a_stream_queues_and_the_turn_end_sends_it_exactly_once(
        cx: &mut TestAppContext,
    ) {
        let dir = TempDir::new();
        let fixture_dir = dir.0.to_str().expect("fixture dir is utf-8").to_string();
        let (chat, cx) = chat_view(cx, &["staged", &fixture_dir]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "hello");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.streaming
                && matches!(
                    chat.entries.last(),
                    Some(Entry::Assistant { text, .. }) if text == "first "
                )
        });
        refresh_frame(cx);
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.composer_placeholder()),
            "Type to queue for the next turn…".to_string(),
            "the empty composer shows the queue placeholder while streaming"
        );

        // Enter during the stream commits the queue; the transcript is not
        // touched by the commit itself.
        focus_and_type(cx, "queued msg");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let entries = chat.read_with(&cx.cx, |chat, _| chat.entries.len());
        assert_eq!(
            queue_texts(&chat, cx),
            vec!["queued msg".to_string()],
            "Enter during a stream commits the draft as the queued entry"
        );
        assert_eq!(entries, 2, "queueing does not touch the transcript");
        refresh_frame(cx);
        let queue = cx.debug_bounds("queue").expect("the queue block is drawn");
        let card = cx
            .debug_bounds("composer")
            .expect("the composer card is drawn");
        assert!(
            queue.bottom() <= card.top(),
            "the queue sits above the composer card: queue={queue:?} card={card:?}"
        );
        assert!(
            cx.debug_bounds("queue-text-queued msg").is_some(),
            "the queued text is drawn in its entry"
        );
        assert!(
            cx.debug_bounds("queue-count-1").is_some(),
            "the header counts one queued message"
        );

        // Text typed after the commit stays in the composer (mid-sentence
        // rule): it must not fire when the turn ends.
        let input = cx
            .debug_bounds("composer-input")
            .expect("the composer input is drawn");
        cx.simulate_click(input.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input("half a thought");
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "half a thought",
            "the composer stays editable while streaming"
        );

        // The turn completes; the queued item sends exactly once as a
        // normal turn and is answered.
        std::fs::write(dir.0.join("go"), "go").expect("write go file");
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .filter(|entry| matches!(entry, Entry::User { text, .. } if text == "queued msg"))
                .count()
                == 1
                && chat
                    .entries
                    .iter()
                    .any(|entry| matches!(entry, Entry::Assistant { text, .. } if text == "reply "))
        });
        let (queued_count, uncommitted_sent, composer_text, queue_drained, completed) = chat
            .read_with(&cx.cx, |chat, _| {
                let queued_count = chat
                    .entries
                    .iter()
                    .filter(
                        |entry| matches!(entry, Entry::User { text, .. } if text == "queued msg"),
                    )
                    .count();
                let uncommitted_sent = chat.entries.iter().any(
                    |entry| matches!(entry, Entry::User { text, .. } if text == "half a thought"),
                );
                (
                    queued_count,
                    uncommitted_sent,
                    chat.draft_text(),
                    chat.queue.is_empty(),
                    chat.has_completed_turn,
                )
            });
        assert_eq!(queued_count, 1, "the queued item sends exactly once");
        assert!(!uncommitted_sent, "uncommitted text never auto-sends");
        assert_eq!(
            composer_text, "half a thought",
            "uncommitted text stays in the composer"
        );
        assert!(queue_drained, "the queue is drained into the send");
        assert!(completed, "the queued turn completes like any other");
    }

    /// D-CHAT-03, ✕ half: removing the queued item clears the drawn row,
    /// and nothing sends when the turn ends.
    #[gpui::test]
    async fn removing_the_queued_item_means_nothing_sends_when_the_turn_ends(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = chat_view(cx, &["cancel"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "hello");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.streaming
                && chat.entries.iter().any(
                    |entry| matches!(entry, Entry::Assistant { text, .. } if text == "partial "),
                )
        });
        refresh_frame(cx);

        focus_and_type(cx, "queued msg");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(
            queue_texts(&chat, cx),
            vec!["queued msg".to_string()],
            "the ✕ test starts with the committed entry"
        );
        refresh_frame(cx);
        let remove = cx
            .debug_bounds("queue-remove-0")
            .expect("the entry's remove control is drawn");
        cx.simulate_click(remove.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.queue.is_empty()),
            "the ✕ removes the entry"
        );
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("queue").is_none(),
            "the queue block is gone once nothing is queued"
        );

        // The turn ends (cancelled); the removed item must not send.
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::TurnFooter(text) if text.contains("cancelled")))
        });
        // Settle past any turn-end work, then verify nothing extra arrived.
        cx.cx
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.cx.run_until_parked();
        assert!(
            chat.read_with(&cx.cx, |chat, _| {
                chat.entries
                    .iter()
                    .all(|entry| !matches!(entry, Entry::User { text, .. } if text == "queued msg"))
            }),
            "nothing sends when the queued item was removed"
        );
    }

    /// D-CHAT-03, stop-with-queue half: queue-then-stop is the redirect
    /// gesture — a queued item survives a stop via the control's click, and
    /// the cancelled turn's end sends it exactly once.
    #[gpui::test]
    async fn stopping_via_click_with_a_queued_item_still_sends_it(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["cancel"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "hello");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.streaming
                && chat.entries.iter().any(
                    |entry| matches!(entry, Entry::Assistant { text, .. } if text == "partial "),
                )
        });
        refresh_frame(cx);

        focus_and_type(cx, "queued msg");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(
            queue_texts(&chat, cx),
            vec!["queued msg".to_string()],
            "the stop-with-queue test starts with the committed entry"
        );
        refresh_frame(cx);

        // Stop via a real click on the control, with the item queued.
        let stop = cx.debug_bounds("send").expect("the stop control is drawn");
        cx.simulate_click(stop.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.streaming),
            "the stop click ends the streaming turn"
        );

        // The cancelled turn ends; the queued item still sends, once, and
        // is answered as a normal turn.
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .filter(|entry| matches!(entry, Entry::User { text, .. } if text == "queued msg"))
                .count()
                == 1
                && chat
                    .entries
                    .iter()
                    .any(|entry| matches!(entry, Entry::Assistant { text, .. } if text == "done "))
        });
        let (cancelled_footer, queue_drained, completed) = chat.read_with(&cx.cx, |chat, _| {
            let cancelled_footer = chat.entries.iter().any(
                |entry| matches!(entry, Entry::TurnFooter(text) if text.contains("cancelled")),
            );
            (
                cancelled_footer,
                chat.queue.is_empty(),
                chat.has_completed_turn,
            )
        });
        assert!(cancelled_footer, "the cancelled turn's footer states it");
        assert!(queue_drained, "the queue drained into the send");
        assert!(completed, "the queued turn completes");
    }

    /// The queue's entries, front first, as the composer would send them.
    fn queue_texts(chat: &gpui::Entity<Chat>, cx: &VisualTestContext) -> Vec<String> {
        chat.read_with(&cx.cx, |chat, _| chat.queue.iter().cloned().collect())
    }

    /// How many user turns carrying exactly `text` the transcript holds.
    fn user_turn_count(chat: &Chat, text: &str) -> usize {
        chat.entries
            .iter()
            .filter(|entry| matches!(entry, Entry::User { text: sent, .. } if sent == text))
            .count()
    }

    /// The index of the first user turn carrying exactly `text`.
    fn user_turn_position(chat: &Chat, text: &str) -> Option<usize> {
        chat.entries
            .iter()
            .position(|entry| matches!(entry, Entry::User { text: sent, .. } if sent == text))
    }

    /// Sends "hello" against the `cancel` fixture and waits until its
    /// partial reply is streaming, with a fresh frame drawn.
    fn stream_partial_turn(cx: &mut VisualTestContext, chat: &gpui::Entity<Chat>) {
        pump_chat_until(cx, chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        focus_and_type(cx, "hello");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, chat, |chat| {
            chat.streaming
                && chat.entries.iter().any(
                    |entry| matches!(entry, Entry::Assistant { text, .. } if text == "partial "),
                )
        });
        refresh_frame(cx);
    }

    /// Types `text` and presses Enter while a turn streams, so it lands in
    /// the queue. Redraws first: each queued entry grows the block above
    /// the card, so the card's last-known bounds would be stale.
    fn queue_entry(cx: &mut VisualTestContext, text: &str) {
        refresh_frame(cx);
        focus_and_type(cx, text);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    }

    /// D-CHAT-03, FIFO half: a second Enter during the stream appends a
    /// second entry rather than replacing the first, both are drawn in
    /// order under a header that counts them, and each turn end drains
    /// exactly one entry, front first.
    #[gpui::test]
    async fn a_second_enter_appends_to_the_queue_and_turn_ends_drain_it_in_order(
        cx: &mut TestAppContext,
    ) {
        let dir = TempDir::new();
        let fixture_dir = dir.0.to_str().expect("fixture dir is utf-8").to_string();
        let (chat, cx) = chat_view(cx, &["staged", &fixture_dir]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "hello");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.streaming
                && matches!(
                    chat.entries.last(),
                    Some(Entry::Assistant { text, .. }) if text == "first "
                )
        });

        queue_entry(cx, "first q");
        queue_entry(cx, "second q");
        assert_eq!(
            queue_texts(&chat, cx),
            vec!["first q".to_string(), "second q".to_string()],
            "the second Enter appends behind the first"
        );
        refresh_frame(cx);
        let first = cx
            .debug_bounds("queue-entry-0")
            .expect("the first entry is drawn");
        let second = cx
            .debug_bounds("queue-entry-1")
            .expect("the second entry is drawn");
        assert!(
            first.bottom() <= second.top(),
            "entries are drawn in queue order: first={first:?} second={second:?}"
        );
        assert!(
            cx.debug_bounds("queue-count-2").is_some(),
            "the header counts two queued messages"
        );

        // The turn completes: the front entry sends, its turn end sends the
        // next, and the transcript holds each exactly once in queue order.
        std::fs::write(dir.0.join("go"), "go").expect("write go file");
        pump_chat_until(cx, &chat, |chat| {
            user_turn_count(chat, "second q") == 1 && chat.queue.is_empty() && !chat.streaming
        });
        let (first_count, first_at, second_at) = chat.read_with(&cx.cx, |chat, _| {
            (
                user_turn_count(chat, "first q"),
                user_turn_position(chat, "first q"),
                user_turn_position(chat, "second q"),
            )
        });
        assert_eq!(first_count, 1, "the front entry sends exactly once");
        assert!(
            first_at < second_at,
            "the front entry sends before the one behind it: {first_at:?} {second_at:?}"
        );
    }

    /// The ✕ on one entry removes only that entry; the others keep their
    /// place and their drawn rows renumber from the front.
    #[gpui::test]
    async fn removing_one_entry_keeps_the_others_queued(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["cancel"]);
        stream_partial_turn(cx, &chat);
        queue_entry(cx, "first q");
        queue_entry(cx, "second q");
        refresh_frame(cx);

        let remove = cx
            .debug_bounds("queue-remove-0")
            .expect("the front entry's remove control is drawn");
        cx.simulate_click(remove.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            queue_texts(&chat, cx),
            vec!["second q".to_string()],
            "only the removed entry leaves the queue"
        );
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("queue-text-second q").is_some(),
            "the surviving entry is still drawn"
        );
        assert!(
            cx.debug_bounds("queue-text-first q").is_none(),
            "the removed entry is gone"
        );
        assert!(
            cx.debug_bounds("queue-entry-1").is_none(),
            "the surviving entry moved up to the front row"
        );
    }

    /// "Clear all" in the header empties the queue and takes the block down.
    #[gpui::test]
    async fn clear_all_empties_the_queue(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["cancel"]);
        stream_partial_turn(cx, &chat);
        queue_entry(cx, "first q");
        queue_entry(cx, "second q");
        refresh_frame(cx);

        let clear = cx
            .debug_bounds("queue-clear")
            .expect("the clear-all control is drawn");
        cx.simulate_click(clear.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.queue.is_empty()),
            "clear all empties the queue"
        );
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("queue").is_none(),
            "the queue block is gone once nothing is queued"
        );
    }

    /// The header folds the entries away and unfolds them again; the count
    /// stays visible either way, so a folded queue is never a hidden one.
    #[gpui::test]
    async fn the_queue_header_folds_the_entries_and_keeps_the_count(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["cancel"]);
        stream_partial_turn(cx, &chat);
        queue_entry(cx, "first q");
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("queue-entry-0").is_some(),
            "the queue starts unfolded"
        );

        let toggle = cx
            .debug_bounds("queue-toggle")
            .expect("the header toggle is drawn");
        cx.simulate_click(toggle.center(), Modifiers::none());
        cx.run_until_parked();
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("queue-entry-0").is_none(),
            "folding hides the entries"
        );
        assert!(
            cx.debug_bounds("queue-count-1").is_some(),
            "the folded header still counts the entries"
        );
        assert_eq!(
            queue_texts(&chat, cx),
            vec!["first q".to_string()],
            "folding never touches the queue itself"
        );

        let toggle = cx
            .debug_bounds("queue-toggle")
            .expect("the header toggle is still drawn");
        cx.simulate_click(toggle.center(), Modifiers::none());
        cx.run_until_parked();
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("queue-entry-0").is_some(),
            "unfolding shows the entries again"
        );
    }

    /// "Send now" on a later entry jumps the queue: the running turn is
    /// cancelled, that entry sends as the redirect exactly once, and the
    /// entries ahead of it wait for the next turn end in their old order.
    #[gpui::test]
    async fn send_now_on_a_later_entry_cancels_the_turn_and_sends_that_entry_first(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = chat_view(cx, &["cancel"]);
        stream_partial_turn(cx, &chat);
        queue_entry(cx, "first q");
        queue_entry(cx, "second q");
        refresh_frame(cx);

        let send_now = cx
            .debug_bounds("queue-send-1")
            .expect("the second entry's send-now control is drawn");
        cx.simulate_click(send_now.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.streaming),
            "send now stops the running turn"
        );

        pump_chat_until(cx, &chat, |chat| {
            user_turn_count(chat, "second q") == 1
                && user_turn_count(chat, "first q") == 1
                && chat.queue.is_empty()
                && !chat.streaming
        });
        let (cancelled_at, second_at, first_at) = chat.read_with(&cx.cx, |chat, _| {
            let cancelled_at = chat.entries.iter().position(
                |entry| matches!(entry, Entry::TurnFooter(text) if text.contains("cancelled")),
            );
            (
                cancelled_at,
                user_turn_position(chat, "second q"),
                user_turn_position(chat, "first q"),
            )
        });
        assert!(
            cancelled_at < second_at,
            "the cancelled footer lands before the redirect: {cancelled_at:?} {second_at:?}"
        );
        assert!(
            second_at < first_at,
            "the sent-now entry precedes the one that was ahead of it: {second_at:?} {first_at:?}"
        );
    }

    /// "Send now" with no turn running sends the entry straight away — the
    /// case of a queue that outlived its turn because the transport died.
    #[gpui::test]
    async fn send_now_while_no_turn_runs_sends_the_entry_immediately(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        chat.update(cx, |chat, cx| {
            chat.queue.push_back("late".into());
            cx.notify();
        });
        refresh_frame(cx);

        let send_now = cx
            .debug_bounds("queue-send-0")
            .expect("the entry's send-now control is drawn");
        cx.simulate_click(send_now.center(), Modifiers::none());
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            user_turn_count(chat, "late") == 1
                && chat
                    .entries
                    .iter()
                    .any(|entry| matches!(entry, Entry::Assistant { text, .. } if text == "reply "))
        });
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.queue.is_empty()),
            "the sent entry leaves the queue"
        );
    }

    /// The control snapshot keeps `queued_text` as the front entry for the
    /// existing `surface.chat.read` readers and exposes the whole queue
    /// beside it.
    #[gpui::test]
    async fn the_control_snapshot_exposes_the_whole_queue(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        chat.update(cx, |chat, _| {
            chat.queue.push_back("a".into());
            chat.queue.push_back("b".into());
        });
        let snapshot = chat.read_with(&cx.cx, |chat, _| chat.control_snapshot());
        assert_eq!(snapshot.queued_text, "a", "queued_text is the front entry");
        assert_eq!(
            snapshot.queued,
            vec!["a".to_string(), "b".to_string()],
            "queued is the whole queue, front first"
        );
    }

    pub(super) fn configure_test_chat(chat: &mut Chat) {
        chat.has_completed_turn = true;
        chat.available_models = vec![ModelOption {
            id: "opus".into(),
            name: "Opus".into(),
            description: Some("Highest quality".into()),
        }];
        chat.model_config_id = Some("model".into());
        chat.selected_model = Some("default".into());
        chat.context_usage = Some(ContextUsage {
            used: 25,
            size: 100,
            cost: None,
            ..Default::default()
        });
    }

    /// #206: the composer's agent badge must name the agent it is for.
    ///
    /// It rendered `selected_model_name` instead, whose fallback is a
    /// hardcoded "Claude Code", so a Codex chat badged itself "Claude Code"
    /// until Codex reported its models -- naming a *different* agent, not
    /// merely omitting one.
    #[gpui::test]
    fn the_agent_badge_names_the_chats_own_agent(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(None, std::env::temp_dir(), cx);
            chat.set_agent_name("Codex");
            chat
        });

        assert_eq!(
            chat.read_with(cx, |chat, _| chat.agent_badge_name()),
            "Codex"
        );
    }

    /// #206: and when there is no agent to name, it must not invent one.
    ///
    /// This is the case the restored-chat banner is about -- "saved before
    /// Sirio recorded which agent it belonged to, so there is no way to
    /// tell which one to reopen it with" -- which the badge underneath was
    /// flatly contradicting by printing "Claude Code".
    #[gpui::test]
    fn an_unknown_agent_is_not_silently_named_claude_code(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| Chat::new(None, std::env::temp_dir(), cx));

        let badge = chat.read_with(cx, |chat, _| chat.agent_badge_name());
        assert_ne!(
            badge, "Claude Code",
            "a chat with no recorded agent must not name one -- the banner              above this badge says the agent is unknowable"
        );
        assert_eq!(badge, "Unknown agent");
    }

    /// F-CHAT-31: matching lines stay context; a changed line emits the old
    /// text as `Removed` then the new text as `Added` at the point the two
    /// texts diverge, and a pure addition/deletion needs no counterpart.
    #[test]
    fn diff_preview_lines_marks_context_removed_and_added() {
        let rows = diff_preview_lines(Some("one\ntwo\nthree\n"), "one\nTWO\nthree\nfour\n");
        assert_eq!(
            rows,
            vec![
                DiffLine::Context {
                    number: 1,
                    text: "one".into()
                },
                DiffLine::Removed {
                    number: 2,
                    text: "two".into()
                },
                DiffLine::Added {
                    number: 2,
                    text: "TWO".into()
                },
                DiffLine::Context {
                    number: 3,
                    text: "three".into()
                },
                DiffLine::Added {
                    number: 4,
                    text: "four".into()
                },
            ]
        );
    }

    #[test]
    fn diff_preview_lines_treats_a_missing_old_text_as_a_pure_addition() {
        let rows = diff_preview_lines(None, "brand new\n");
        assert_eq!(
            rows,
            vec![DiffLine::Added {
                number: 1,
                text: "brand new".into()
            }]
        );
    }

    pub(crate) fn test_tool_call(id: &str) -> Entry {
        Entry::ToolCall {
            id: id.into(),
            title: format!("{id} title"),
            status: "Completed".into(),
            kind: "Edit".into(),
            content: vec![],
            locations: vec![],
            raw_input: None,
            raw_output: None,
            expanded: false,
            duration_ms: None,
        }
    }

    /// A sent message carries the moment it was sent, the moment survives a
    /// restart as unix seconds, and a row written before the field restores
    /// with none.
    #[gpui::test]
    async fn a_user_message_is_stamped_and_the_stamp_persists(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| Chat::new(None, std::env::temp_dir(), cx));
        // `send` refuses while offline (no client here), so drive the exact
        // fn the send path uses to push the `User` entry.
        chat.update(cx, |chat, cx| {
            chat.submit_turn("hello".into(), Vec::new(), Vec::new(), cx);
        });
        chat.read_with(cx, |chat, _| {
            let user = chat
                .entries
                .iter()
                .find(|e| matches!(e, Entry::User { .. }))
                .expect("the user entry");
            let Entry::User { at, .. } = user else {
                unreachable!()
            };
            let at = at.as_ref().expect("a sent message is stamped");
            assert!(
                chrono::Local::now()
                    .signed_duration_since(*at)
                    .num_seconds()
                    .abs()
                    < 60
            );
            let persisted = persisted_entry(user).expect("persisted");
            assert!(matches!(
                persisted,
                ChatEntry::UserMessage { at: Some(_), .. }
            ));
        });
        let restored = restored_entry(ChatEntry::UserMessage {
            text: "old".into(),
            at: None,
        });
        assert!(matches!(restored, Entry::User { at: None, .. }));
        let stamped = restored_entry(ChatEntry::UserMessage {
            text: "old".into(),
            at: Some(1_757_000_000),
        });
        assert!(matches!(stamped, Entry::User { at: Some(_), .. }));
    }

    #[test]
    fn a_user_row_written_before_the_stamp_restores() {
        let entry: ChatEntry =
            serde_json::from_str(r#"{"UserMessage":{"text":"hi"}}"#).expect("deserializes");
        assert!(matches!(entry, ChatEntry::UserMessage { at: None, .. }));
    }

    /// A turn's tool run is drawn while it streams and stays drawn once the
    /// turn ends: nothing folds away.
    #[gpui::test]
    async fn a_tool_run_stays_in_view_after_the_turn_ends(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(None, std::env::temp_dir(), cx);
            chat.push_entry(Entry::User {
                text: "q".into(),
                at: None,
            });
            chat.push_entry(test_tool_call("a"));
            chat.streaming = true;
            chat
        });
        cx.update(|_window, cx| init(cx));
        refresh_frame(cx);
        assert!(cx.debug_bounds("work-open-0").is_none(), "no zone to open");
        assert!(cx.debug_bounds("tool-run-1").is_some());
        assert!(
            cx.debug_bounds("chat-generating-spinner").is_some(),
            "the generating spinner is a sibling of the list"
        );
        chat.update(cx, |chat, cx| {
            chat.handle_event(sirio_chat::ChatEvent::AgentMessageChunk("done".into()), cx);
            chat.handle_event(
                sirio_chat::ChatEvent::TurnEnded {
                    stop_reason: "end_turn".into(),
                },
                cx,
            );
        });
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("tool-run-1").is_some(),
            "the run stays in view after the turn ends"
        );
        assert!(cx.debug_bounds("answer-2").is_some());
        assert!(
            cx.debug_bounds("work-toggle-0").is_none(),
            "and no header appears for it"
        );
    }

    #[gpui::test]
    async fn day_headings_are_drawn_above_the_first_question_of_a_day(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        // One reading of the clock. Yesterday is the previous calendar date at noon, which no
        // clock change lands on, not `now` less 24 hours: that is the day before yesterday on
        // the evening after a spring-forward night.
        let now = chrono::Local::now();
        let yesterday = now
            .date_naive()
            .pred_opt()
            .and_then(|day| day.and_hms_opt(12, 0, 0))
            .and_then(|noon| noon.and_local_timezone(chrono::Local).earliest())
            .expect("yesterday at noon exists");
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(None, std::env::temp_dir(), cx);
            chat.push_entry(Entry::User {
                text: "a".into(),
                at: Some(yesterday),
            });
            chat.push_entry(Entry::Assistant {
                text: "x".into(),
                document: parse_chat_markdown("x"),
                stream: None,
                meta: ReplyMeta::default(),
            });
            chat.push_entry(Entry::TurnFooter("t".into()));
            chat.push_entry(Entry::User {
                text: "b".into(),
                at: Some(now),
            });
            chat
        });
        cx.update(|_window, cx| init(cx));
        refresh_frame(cx);
        let heading = cx.debug_bounds("day-heading-0").expect("Yesterday");
        let bubble = cx.debug_bounds("user-bubble-0").expect("bubble");
        assert!(
            heading.bottom() <= bubble.top(),
            "the heading sits above the question"
        );
        assert!(cx.debug_bounds("day-heading-3").is_some(), "Today");
        // Ely draws the separators, with its words for the day.
        assert!(
            cx.debug_bounds("date-separator-Yesterday").is_some(),
            "the first question's day is named Yesterday"
        );
        assert!(
            cx.debug_bounds("date-separator-Today").is_some(),
            "the last question's day is named Today"
        );
    }

    #[test]
    fn tool_call_run_bounds_inclusive_singles_a_lone_call_and_spans_runs() {
        let entries = vec![
            Entry::User {
                text: "hi".into(),
                at: None,
            },
            test_tool_call("tool-1"),
            test_tool_call("tool-2"),
            Entry::User {
                text: "bye".into(),
                at: None,
            },
        ];
        assert_eq!(tool_call_run_bounds_inclusive(&entries, 0), None);
        assert_eq!(tool_call_run_bounds_inclusive(&entries, 1), Some((1, 2)));
        assert_eq!(tool_call_run_bounds_inclusive(&entries, 2), Some((1, 2)));
        assert_eq!(tool_call_run_bounds_inclusive(&entries, 3), None);
    }

    #[gpui::test]
    async fn launch_with_command_wires_the_given_command(cx: &mut TestAppContext) {
        // `launch` keeps its default program; the picker path must be able
        // to pass the chosen adapter's command straight through and still
        // start the connection exactly like `launch` does.
        let chat = cx.new(|cx| {
            Chat::launch_with_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            )
        });

        cx.executor().allow_parking();
        cx.run_until_parked();

        chat.read_with(cx, |chat, _| {
            let Some(LaunchSpec::Acp(command)) = chat.agent_launch.as_ref() else {
                panic!("a launched chat keeps its launch spec");
            };
            assert_eq!(
                command.program,
                PathBuf::from("/definitely/missing/sirio-acp-agent"),
                "the command given to the constructor is the command wired"
            );
            assert!(
                chat.entries.iter().any(|entry| matches!(
                    entry,
                    Entry::Error {
                        retryable: true,
                        ..
                    }
                )),
                "launch_with_command starts the connection like launch does"
            );
        });
    }

    #[gpui::test]
    async fn model_picker_selects_an_agent_advertised_model_and_escape_dismisses(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            );
            configure_test_chat(&mut chat);
            chat
        });
        cx.update(|window, _| window.refresh());

        let chip = cx
            .debug_bounds("model-chip")
            .expect("model chip is rendered");
        cx.simulate_click(chip.center(), Modifiers::none());
        cx.run_until_parked();
        let option = cx
            .debug_bounds("model-option-opus")
            .expect("agent model option is rendered");
        cx.simulate_click(option.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("model-picker").is_none());
        assert!(cx.debug_bounds("model-selection-opus").is_some());

        cx.simulate_click(chip.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("model-picker").is_some());
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("model-picker").is_none());

        cx.simulate_click(chip.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("model-picker").is_some());
        cx.simulate_click(point(px(10.0), px(10.0)), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("model-picker").is_none());
    }

    /// F-CHAT-02: a launch that fails with ACP's `auth_required` error gets
    /// a distinct banner (not the generic connection-failure card) with CLI
    /// login guidance — driven end-to-end against a real (fixture) agent
    /// process that rejects `session/new` with wire code -32000, same
    /// fixture shape as `sirio_acp`'s own
    /// `session_creation_auth_required_error_becomes_typed_auth_required`.
    #[gpui::test]
    async fn auth_required_launch_gets_a_dedicated_banner_with_login_guidance(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let command = LaunchSpec::Acp(
            AgentCommand::new("python3")
                .arg(CHAT_FIXTURE)
                .arg("auth-required"),
        );
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(command, std::env::temp_dir(), cx);
            configure_test_chat(&mut chat);
            chat
        });

        cx.executor().allow_parking();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Error {
                        kind: ErrorKind::AuthRequired,
                        ..
                    }
                )
            })
        });
        cx.update(|window, _| window.refresh());

        assert!(
            cx.debug_bounds("chat-auth-required-banner").is_some(),
            "an auth_required launch failure must render the dedicated banner, not the generic connection card"
        );
        chat.read_with(cx, |chat, _| {
            let auth_entry = chat.entries.iter().find(|entry| {
                matches!(
                    entry,
                    Entry::Error {
                        kind: ErrorKind::AuthRequired,
                        ..
                    }
                )
            });
            let Some(Entry::Error { message, .. }) = auth_entry else {
                panic!(
                    "expected an AuthRequired error entry, got {:?}",
                    chat.entries
                );
            };
            assert!(
                message.contains("Login"),
                "banner must name the agent-advertised login method: {message}"
            );
            assert!(
                message.to_ascii_lowercase().contains("cli") || message.contains("login"),
                "banner must carry CLI login guidance, not just the raw protocol message: {message}"
            );
        });
    }

    /// F-CHAT-02 regression: `retryable: true` alone does not make Retry
    /// reachable — a finish-line critic found the auth banner's message div
    /// had no `min_w_0()`, so at the app's real running width the long
    /// two-paragraph login guidance never shrank/wrapped, overflowed the
    /// row, and clipped Retry out of the visible window at both 1715px and
    /// 2400px. This drives the same real (fixture) auth-failure banner as
    /// `auth_required_launch_gets_a_dedicated_banner_with_login_guidance`,
    /// resizes to the app's own 1715px running width, and asserts the Retry
    /// control's drawn bounds actually sit inside the window — not merely
    /// that it renders somewhere.
    #[gpui::test]
    async fn auth_required_retry_survives_long_guidance_text_at_running_width(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let command = LaunchSpec::Acp(
            AgentCommand::new("python3")
                .arg(CHAT_FIXTURE)
                .arg("auth-required"),
        );
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(command, std::env::temp_dir(), cx);
            configure_test_chat(&mut chat);
            chat
        });

        cx.executor().allow_parking();
        // The app's real captured running size (see wayland-drive.sh's
        // W1xH1) — the exact width the critic reproduced the clip at.
        cx.simulate_resize(gpui::size(px(1715.0), px(972.0)));
        // The fixture is a real subprocess, so the rejection lands whenever
        // the interpreter has started — pump for the typed entry rather
        // than assuming one parked scheduler pass was enough.
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Error {
                        kind: ErrorKind::AuthRequired,
                        ..
                    }
                )
            })
        });
        cx.update(|window, _| window.refresh());

        let banner = cx
            .debug_bounds("chat-auth-required-banner")
            .expect("an auth_required launch failure must render the dedicated banner");
        let window_width = cx.update(|window, _| window.viewport_size().width);

        let retry = cx
            .debug_bounds("chat-retry")
            .expect("retryable:true must draw a Retry control, not just set the flag");
        assert!(
            retry.origin.x + retry.size.width <= window_width,
            "Retry must be reachable inside the window, not clipped past its \
             right edge: retry={retry:?} window_width={window_width:?} \
             banner={banner:?}"
        );
        assert!(
            retry.size.width > px(0.0) && retry.size.height > px(0.0),
            "Retry must have a real, non-zero drawn size: {retry:?}"
        );

        // And the control must actually be clickable where it is drawn, not
        // just present in the layout tree at that position: clicking it
        // must launch a fresh connection attempt. The fixture rejects auth
        // immediately every time, so the observable effect is a second
        // AuthRequired error entry landing in the transcript.
        let entries_before_retry = chat.read_with(&*cx, |chat, _| chat.entries.len());
        cx.simulate_click(retry.center(), Modifiers::none());
        // Retry spawns a second fixture process; wait for its rejection the
        // same way the first one was waited for.
        pump_chat_until(cx, &chat, |chat| chat.entries.len() > entries_before_retry);
        chat.read_with(&cx.cx, |chat, _| {
            assert!(
                chat.entries.len() > entries_before_retry,
                "clicking the reachable Retry must start a new connection \
                 attempt, which lands its own error entry: before={} after={:?}",
                entries_before_retry,
                chat.entries
            );
        });
    }

    /// F-CHAT-03: a `grep -rn "Restart" crates/sirio_ui/src` found zero
    /// matches — the only retry-shaped control anywhere was the generic
    /// `chat.retry`-tied "Retry" button, which is a different, differently
    /// labeled control than a disconnected-agent's "Restart agent" affordance
    /// (`App/Chat/ChatPaneView.swift:82`). This connects an agent
    /// successfully, then breaks the transport itself (a malformed reply
    /// the protocol layer can't parse into any response, so it is the
    /// connection dying, not one request being rejected — the shape that
    /// lands `sirio_acp`'s own "ACP transport closed unexpectedly"
    /// wording, as opposed to a per-request "prompt failed: ..." message
    /// with the agent otherwise still alive) and asserts the dedicated
    /// "Agent disconnected" banner renders with a "Restart agent" (not
    /// "Retry") button that, when clicked, launches a fresh connection.
    #[gpui::test]
    async fn a_disconnected_agent_offers_restart_agent_not_retry(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        // `broken-transport` answers initialize and session/new
        // successfully, then on the first prompt replies with a line the
        // protocol layer cannot parse as a response to anything, and exits
        // — a transport failure, not an answerable request failure.
        let command = LaunchSpec::Acp(
            AgentCommand::new("python3")
                .arg(CHAT_FIXTURE)
                .arg("broken-transport"),
        );
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(command, std::env::temp_dir(), cx);
            configure_test_chat(&mut chat);
            chat
        });

        cx.executor().allow_parking();
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        focus_and_type(cx, "hello");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Error {
                        kind: ErrorKind::Disconnected,
                        ..
                    }
                )
            })
        });
        cx.update(|window, _| window.refresh());

        assert!(
            cx.debug_bounds("chat-disconnected-banner").is_some(),
            "a process that exits while idle must render the dedicated \
             disconnected banner, not the generic connection card"
        );
        chat.read_with(&cx.cx, |chat, _| {
            assert!(
                chat.client.is_none(),
                "a dead process must not leave a stale live client handle behind"
            );
            let disconnected_entry = chat.entries.iter().find(|entry| {
                matches!(
                    entry,
                    Entry::Error {
                        kind: ErrorKind::Disconnected,
                        ..
                    }
                )
            });
            assert!(
                disconnected_entry.is_some(),
                "expected a Disconnected error entry, got {:?}",
                chat.entries
            );
        });

        assert!(
            cx.debug_bounds("chat-retry").is_none(),
            "a disconnected agent must not also draw the generic Retry control"
        );
        let restart = cx
            .debug_bounds("chat-restart-agent")
            .expect("the disconnected banner must offer Restart agent");

        // Clicking Restart agent launches a fresh process (this fixture
        // handles initialize/session/new cleanly on every invocation, so
        // this one succeeds and then just sits idle — no second prompt is
        // sent here). The observable effect is exactly what a successful
        // reconnect always does: a live client again, and the stale
        // disconnected banner cleared rather than left stacking up.
        cx.simulate_click(restart.center(), Modifiers::none());
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        chat.read_with(&cx.cx, |chat, _| {
            assert!(
                !chat.entries.iter().any(|entry| matches!(
                    entry,
                    Entry::Error {
                        kind: ErrorKind::Disconnected,
                        ..
                    }
                )),
                "a successful Restart agent must clear the stale disconnected \
                 banner(s), not leave them behind: {:?}",
                chat.entries
            );
        });
    }

    /// F-CHAT-33: an MCP warning is constructed `retryable: false`
    /// (`surface_mcp_warnings`), so before this fix its banner drew zero
    /// interactive controls at all -- there was no way to acknowledge and
    /// move on. The VERIFY clause (and the Swift reference,
    /// `ChatPaneView.swift:177-192`'s `mcpWarning` banner with
    /// `actionTitle: "OK"`) requires an "OK to dismiss" control here.
    #[gpui::test]
    async fn an_mcp_warning_offers_ok_to_dismiss(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.push_entry(Entry::User {
                text: "earlier turn".into(),
                at: None,
            });
            chat.push_entry(Entry::Error {
                message: "MCP server \"scratch\" failed to start".into(),
                retryable: false,
                kind: ErrorKind::McpWarning,
            });
            chat
        });
        refresh_frame(cx);

        assert!(
            cx.debug_bounds("chat-mcp-warning-banner").is_some(),
            "the MCP warning must render its own banner"
        );
        assert!(
            cx.debug_bounds("chat-retry").is_none(),
            "a non-retryable MCP warning must not offer Retry"
        );
        let ok = cx
            .debug_bounds("chat-error-ok")
            .expect("a non-retryable MCP warning must still offer OK to dismiss");

        cx.simulate_click(ok.center(), Modifiers::none());
        cx.run_until_parked();

        chat.read_with(&cx.cx, |chat, _| {
            assert!(
                !chat
                    .entries
                    .iter()
                    .any(|entry| matches!(entry, Entry::Error { .. })),
                "clicking OK must remove the MCP warning: {:?}",
                chat.entries
            );
            assert!(
                chat.entries.iter().any(
                    |entry| matches!(entry, Entry::User { text, .. } if text == "earlier turn")
                ),
                "dismissing the warning must not touch the rest of the transcript: {:?}",
                chat.entries
            );
        });
    }

    /// F-CHAT-33: a retryable turn error (e.g. a transport timeout) must
    /// offer "OK to dismiss" *alongside* Retry, not instead of it -- Swift's
    /// `promptError` banner's `actionTitle: "OK"` only ever clears the
    /// banner, distinct from any retry mechanism, so dismissing without
    /// retrying has to stay a real, separate choice here too.
    #[gpui::test]
    async fn a_retryable_turn_error_offers_ok_alongside_retry(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.push_entry(Entry::Error {
                message: "prompt timed out after 30.0s".into(),
                retryable: true,
                kind: ErrorKind::Connection,
            });
            chat
        });
        refresh_frame(cx);

        assert!(
            cx.debug_bounds("chat-retry").is_some(),
            "a retryable turn error must still offer Retry"
        );
        let ok = cx
            .debug_bounds("chat-error-ok")
            .expect("a retryable turn error must also offer OK to dismiss");

        cx.simulate_click(ok.center(), Modifiers::none());
        cx.run_until_parked();

        chat.read_with(&cx.cx, |chat, _| {
            assert!(
                !chat
                    .entries
                    .iter()
                    .any(|entry| matches!(entry, Entry::Error { .. })),
                "clicking OK must remove the turn error: {:?}",
                chat.entries
            );
            assert!(
                chat.client.is_none(),
                "OK must only dismiss the banner, never call retry/start_connection \
                 the way the Retry button does"
            );
        });
    }

    /// F-CHAT-15: the session-mode pill opens a picker over the agent's
    /// advertised modes, selecting one calls through to the live
    /// `ChatClient::set_mode` seam and updates the pill label in place —
    /// this was a purely cosmetic 4-way string flip before this row wired
    /// it to `ModeCatalog`.
    #[gpui::test]
    async fn mode_picker_selects_an_agent_advertised_mode_and_updates_the_pill(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            );
            configure_test_chat(&mut chat);
            chat.mode_catalog = Some(ModeCatalog {
                current_id: "ask".into(),
                options: vec![
                    AgentMode {
                        id: "ask".into(),
                        name: "Ask".into(),
                        description: None,
                    },
                    AgentMode {
                        id: "plan".into(),
                        name: "Plan".into(),
                        description: None,
                    },
                ],
                config_option_id: None,
            });
            chat
        });
        cx.update(|window, _| window.refresh());

        let pill = cx
            .debug_bounds("chat-status")
            .expect("status pill is rendered");
        cx.simulate_click(pill.center(), Modifiers::none());
        cx.run_until_parked();
        let option = cx
            .debug_bounds("mode-option-plan")
            .expect("agent mode option is rendered");
        cx.simulate_click(option.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("mode-picker").is_none(),
            "selecting a mode closes the picker"
        );
        _chat.read_with(cx, |chat, _| {
            assert_eq!(
                chat.mode_catalog
                    .as_ref()
                    .map(|catalog| catalog.current_id.as_str()),
                Some("plan"),
                "selecting a mode updates the live catalog's current id"
            );
        });
    }

    /// Bypass permissions is the one mode confirmed before it applies. The
    /// ways that can fail: picking it switches at once; Cancel or Escape
    /// switches anyway or leaves the dialog up; Confirm does not switch, or
    /// the close it triggers swallows the confirm; the picker stays open
    /// behind the dialog; Escape also reaches the chat and stops the turn;
    /// a key pressed in the dialog types into an open question's answer;
    /// the keyboard is left on the picker the dialog replaced instead of
    /// the composer. Any other mode switching without a dialog is
    /// `mode_picker_selects_an_agent_advertised_mode_and_updates_the_pill`.
    #[gpui::test]
    async fn bypass_permissions_applies_only_after_its_confirmation(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            );
            configure_test_chat(&mut chat);
            chat.mode_catalog = Some(ModeCatalog {
                current_id: "default".into(),
                options: vec![
                    AgentMode {
                        id: "default".into(),
                        name: "Ask".into(),
                        description: None,
                    },
                    AgentMode {
                        id: BYPASS_PERMISSIONS_MODE.into(),
                        name: "Bypass permissions".into(),
                        description: None,
                    },
                ],
                config_option_id: None,
            });
            chat
        });
        cx.update(|window, _| window.refresh());
        // A turn in flight: the moment a user reaches for the mode. Set once
        // the failed launch has settled, which clears it.
        cx.run_until_parked();
        chat.update(cx, |chat, _| chat.streaming = true);
        let current = |cx: &mut VisualTestContext| {
            chat.read_with(cx, |chat, _| {
                chat.mode_catalog
                    .as_ref()
                    .map(|catalog| catalog.current_id.clone())
            })
        };
        let pick_bypass = |cx: &mut VisualTestContext| {
            let pill = cx.debug_bounds("chat-status").expect("status pill is rendered");
            cx.simulate_click(pill.center(), Modifiers::none());
            cx.run_until_parked();
            let option = cx
                .debug_bounds("mode-option-bypassPermissions")
                .expect("the bypass option is rendered");
            cx.simulate_click(option.center(), Modifiers::none());
            cx.run_until_parked();
        };

        pick_bypass(cx);
        assert!(cx.debug_bounds("mode-picker").is_none(), "the picker closes");
        assert!(
            cx.debug_bounds("chat-bypass-dialog").is_some(),
            "picking bypass asks first"
        );
        assert_eq!(current(cx).as_deref(), Some("default"), "nothing switched yet");

        let cancel = cx.debug_bounds("chat-bypass-cancel").expect("Cancel is drawn");
        cx.simulate_click(cancel.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("chat-bypass-dialog").is_none(), "Cancel closes it");
        assert_eq!(current(cx).as_deref(), Some("default"), "Cancel keeps the mode");
        assert!(composer_is_focused(&chat, cx), "Cancel hands the keyboard back");

        pick_bypass(cx);
        // An open question whose answer field had the keyboard last.
        chat.update(cx, |chat, _| chat.question_answer.for_request = Some(7));
        cx.simulate_keystrokes("a");
        cx.run_until_parked();
        assert_eq!(
            chat.read_with(cx, |chat, _| chat.question_answer.draft.clone()),
            "",
            "a key pressed in the dialog stays in the dialog"
        );
        chat.update(cx, |chat, _| chat.question_answer.for_request = None);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("chat-bypass-dialog").is_none(), "Escape closes it");
        assert_eq!(current(cx).as_deref(), Some("default"), "Escape keeps the mode");
        assert!(
            chat.read_with(cx, |chat, _| chat.streaming),
            "Escape answers the dialog, not the turn"
        );
        assert!(composer_is_focused(&chat, cx), "Escape hands the keyboard back");

        pick_bypass(cx);
        let confirm = cx.debug_bounds("chat-bypass-confirm").expect("Confirm is drawn");
        cx.simulate_click(confirm.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("chat-bypass-dialog").is_none(), "Confirm closes it");
        assert_eq!(
            current(cx).as_deref(),
            Some(BYPASS_PERMISSIONS_MODE),
            "Confirm switches"
        );
        assert!(composer_is_focused(&chat, cx), "Confirm hands the keyboard back");
    }

    /// F-CHAT-16: the model picker's search field filters the driver's own
    /// list (order preserved, case-insensitive substring match), the
    /// driver's first-listed model carries the "Recommended" badge exactly
    /// while it's in the filtered results, and a query with no matches
    /// shows "No models match" instead of an empty list. Backspace is a
    /// bound action, not a raw key — it has to reach the search field
    /// through its own guard, not the composer's.
    #[gpui::test]
    async fn model_picker_search_filters_and_badges_the_recommended_model(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            );
            chat.has_completed_turn = true;
            chat.available_models = vec![
                ModelOption {
                    id: "opus".into(),
                    name: "Opus".into(),
                    description: None,
                },
                ModelOption {
                    id: "sonnet".into(),
                    name: "Sonnet".into(),
                    description: None,
                },
                ModelOption {
                    id: "haiku".into(),
                    name: "Haiku".into(),
                    description: None,
                },
            ];
            chat
        });
        cx.update(|window, _| window.refresh());

        let chip = cx
            .debug_bounds("model-chip")
            .expect("model chip is rendered");
        cx.simulate_click(chip.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        assert!(cx.debug_bounds("model-search-input").is_some());
        // The search row is a real text field: typing, Backspace and Escape
        // are its own job, and the picker holds focus on it while open.
        let search_focus = chat.read_with(&cx.cx, |chat, cx| {
            chat.model_search_field.read(cx).focus_handle(cx)
        });
        let focused =
            cx.update(|window, app| window.focused(app).is_some_and(|f| f == search_focus));
        assert!(focused, "the open picker focuses its search field");
        assert!(
            cx.debug_bounds("model-option-recommended").is_some(),
            "the driver's first-listed model (opus) is badged Recommended"
        );
        assert!(cx.debug_bounds("model-option-opus").is_some());
        assert!(cx.debug_bounds("model-option-sonnet").is_some());
        assert!(cx.debug_bounds("model-option-haiku").is_some());

        // Typing routes to the search field, not the composer.
        cx.simulate_input("son");
        cx.run_until_parked();
        assert!(cx.debug_bounds("model-option-sonnet").is_some());
        assert!(
            cx.debug_bounds("model-option-opus").is_none(),
            "opus no longer matches \"son\""
        );
        assert!(cx.debug_bounds("model-option-haiku").is_none());
        assert!(
            cx.debug_bounds("model-option-recommended").is_none(),
            "the recommended model is filtered out, so its badge is gone too"
        );
        assert!(cx.debug_bounds("model-picker-no-match").is_none());

        // A query with no matches shows the empty state, not an empty list.
        cx.simulate_input("zzz");
        cx.run_until_parked();
        assert!(cx.debug_bounds("model-option-sonnet").is_none());
        assert!(cx.debug_bounds("model-picker-no-match").is_some());

        // Backspace is a bound action — it must still reach the search
        // field, not silently corrupt the composer's own draft.
        cx.simulate_keystrokes("backspace backspace backspace backspace backspace backspace");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("model-option-opus").is_some(),
            "clearing the query back to \"son\" then to empty restores every model"
        );
        assert!(cx.debug_bounds("model-option-sonnet").is_some());
        assert!(cx.debug_bounds("model-option-haiku").is_some());
        assert!(cx.debug_bounds("model-picker-no-match").is_none());
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.draft.trim().is_empty()
                && chat.attachments.is_empty()),
            "backspace inside the search field must not have eaten composer text"
        );
    }

    /// A long model list must scroll inside a capped-height list, not grow
    /// the popover to the content's full size (which is how it ended up
    /// covering the whole window with dozens of `github-copilot/*` entries).
    #[gpui::test]
    async fn model_picker_list_scrolls_instead_of_growing_unbounded(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            );
            chat.has_completed_turn = true;
            chat.available_models = (0..40)
                .map(|i| ModelOption {
                    id: format!("model-{i}"),
                    name: format!("Model {i}"),
                    description: None,
                })
                .collect();
            chat
        });
        cx.update(|window, _| window.refresh());

        let chip = cx
            .debug_bounds("model-chip")
            .expect("model chip is rendered");
        cx.simulate_click(chip.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });

        let list = cx
            .debug_bounds("model-picker-list")
            .expect("the model list sits in its own scrollable region");
        assert!(
            list.size.height <= px(MODEL_PICKER_LIST_MAX_H),
            "list should stay capped at {MODEL_PICKER_LIST_MAX_H}px and scroll instead of \
             growing with all 40 models (was {}px)",
            f32::from(list.size.height),
        );
    }

    /// The model picker's search is a real field: typing filters, Backspace
    /// edits, Escape closes — and none of it reaches the composer's draft.
    #[gpui::test]
    async fn model_search_is_a_text_field_that_never_touches_the_draft(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        chat.update(cx, |chat, _| {
            configure_test_chat(chat);
            chat.available_models.push(ModelOption {
                id: "sonnet".into(),
                name: "Sonnet".into(),
                description: None,
            });
        });
        refresh_frame(cx);
        focus_and_type(cx, "draft stays");
        let chip = cx.debug_bounds("model-chip").expect("model chip");
        cx.simulate_click(chip.center(), Modifiers::none());
        refresh_frame(cx);
        assert!(cx.debug_bounds("model-picker").is_some());
        cx.simulate_input("son");
        refresh_frame(cx);
        assert!(cx.debug_bounds("model-option-sonnet").is_some());
        assert!(
            cx.debug_bounds("model-option-opus").is_none(),
            "the search narrows the list"
        );
        cx.simulate_keystrokes("backspace backspace backspace");
        refresh_frame(cx);
        assert!(cx.debug_bounds("model-option-opus").is_some());
        cx.simulate_keystrokes("escape");
        refresh_frame(cx);
        assert!(cx.debug_bounds("model-picker").is_none());
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "draft stays"
        );
    }

    /// The model picker's search field holds the focus while the picker is open, and it is still
    /// the picker's arrow keys and Enter that move and choose: the field takes typing and
    /// Backspace and nothing else. A field that bound `down` or `enter` for itself would turn the
    /// list into something the keyboard can no longer drive.
    #[gpui::test]
    async fn the_model_search_answers_down_and_enter_while_its_field_has_focus(
        cx: &mut TestAppContext,
    ) {
        // `offline_chat_view` runs `chat::init`, which installs Ely's bindings (`ely::init`):
        // they are live as they are in the app, and a replacement field may bind keys.
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, _| {
            configure_test_chat(chat);
            chat.available_models = ["first", "second", "third"]
                .into_iter()
                .map(|id| ModelOption {
                    id: id.into(),
                    name: id.into(),
                    description: None,
                })
                .collect();
            chat.selected_model = Some("first".into());
        });
        refresh_frame(cx);
        let chip = cx.debug_bounds("model-chip").expect("model chip");
        cx.simulate_click(chip.center(), Modifiers::none());
        refresh_frame(cx);
        refresh_frame(cx);
        assert!(cx.debug_bounds("model-picker").is_some(), "the picker is open");
        let field_focused = cx.update(|window, cx| {
            chat.read(cx)
                .model_search_field
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        });
        assert!(
            field_focused,
            "the search field holds the focus, so the keys below reach it first"
        );

        cx.simulate_keystrokes("down");
        refresh_frame(cx);
        cx.simulate_keystrokes("enter");
        refresh_frame(cx);
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.selected_model.clone()),
            Some("second".to_string()),
            "Down moved the mark to the second model and Enter chose it"
        );
        assert!(
            cx.debug_bounds("model-picker").is_none(),
            "choosing a model closes the picker"
        );
    }

    /// Ctrl+C (Cmd+C on macOS) in the composer copies what the field has selected. The
    /// transcript's own copy is bound to the same chord in its own context, and a selection held
    /// there must not take the clipboard: the clipboard starts on a sentinel, the transcript holds
    /// a selection of other text, and only the field's text may land.
    #[gpui::test]
    async fn ctrl_c_in_the_composer_copies_its_selection_and_not_the_transcript(
        cx: &mut TestAppContext,
    ) {
        // `chat_view` runs `chat::init`, which installs Ely's bindings (`ely::init`).
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        chat.update(cx, |chat, _| {
            configure_test_chat(chat);
            chat.push_entry(Entry::User {
                text: "transcript words".into(),
                at: None,
            });
        });
        refresh_frame(cx);

        focus_and_type(cx, "hello");
        cx.simulate_keystrokes("secondary-a");
        cx.run_until_parked();
        // After the field is focused: a press on the composer is also a press away from the
        // transcript, which clears its selection.
        chat.update(cx, |chat, _| {
            let ranges = chat.transcript_entry_ranges();
            chat.transcript_selection = Some(TranscriptSelection {
                anchor: ranges[0].start,
                head: ranges[0].end,
                ..TranscriptSelection::default()
            });
            assert!(
                chat.selected_transcript_text()
                    .is_some_and(|text| text.contains("transcript words")),
                "the transcript holds a selection of its own that a wrong copy would write"
            );
        });
        cx.cx
            .write_to_clipboard(ClipboardItem::new_string("sentinel".into()));

        cx.simulate_keystrokes("secondary-c");
        cx.run_until_parked();
        assert_eq!(
            cx.cx.read_from_clipboard().and_then(|item| item.text()),
            Some("hello".into()),
            "Ctrl+C in the composer copies the field's selection, not the transcript's"
        );
    }

    /// A chat holding an effort selector and nothing else it needs: no
    /// subprocess, so the levels under test are exactly the ones written
    /// here rather than whatever a fixture happens to advertise.
    fn effort_chat<'a>(
        cx: &'a mut TestAppContext,
        current: &str,
        levels: &[(&str, &str)],
    ) -> (Entity<Chat>, &'a mut VisualTestContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let current = current.to_string();
        let levels: Vec<(String, String)> = levels
            .iter()
            .map(|(value, name)| ((*value).to_string(), (*name).to_string()))
            .collect();
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            );
            chat.has_completed_turn = true;
            chat.available_models = vec![ModelOption {
                id: "opus".into(),
                name: "Opus".into(),
                description: None,
            }];
            chat.effort = Some(EffortOption {
                option_id: "effort".into(),
                name: Some("Effort".into()),
                current_value: Some(current),
                choices: levels
                    .into_iter()
                    .map(|(value, name)| EffortChoice { value, name })
                    .collect(),
            });
            chat
        });
        cx.update(|window, _| window.refresh());
        (chat, cx)
    }

    fn open_effort_picker(cx: &mut VisualTestContext) {
        let chip = cx
            .debug_bounds("effort-chip")
            .expect("the effort chip is drawn");
        cx.simulate_click(chip.center(), Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
    }

    fn current_effort(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> Option<String> {
        chat.read_with(&cx.cx, |chat, _| {
            chat.effort.as_ref().and_then(|e| e.current_value.clone())
        })
    }

    /// Claude Code's own ladder, the longest one a session offers: the reset
    /// first, the levels, then Ultracode.
    const CLAUDE_LADDER: &[(&str, &str)] = &[
        ("default", "Default"),
        ("low", "Low"),
        ("medium", "Medium"),
        ("high", "High"),
        ("xhigh", "Extra high"),
        ("max", "Max"),
        ("ultracode", "Ultracode"),
    ];

    /// The bounds of `value`'s row in the open effort list.
    fn effort_option(cx: &mut VisualTestContext, value: &str) -> Option<Bounds<Pixels>> {
        let selector: &'static str = Box::leak(format!("effort-option-{value}").into_boxed_str());
        cx.debug_bounds(selector)
    }

    /// Whether `value`'s row drew its stepped bar at `filled` of `total`
    /// steps: the bar names its own state in its selector.
    fn effort_steps_drawn(
        cx: &mut VisualTestContext,
        value: &str,
        filled: usize,
        total: usize,
    ) -> bool {
        let selector: &'static str =
            Box::leak(format!("effort-steps-{value}-{filled}-{total}").into_boxed_str());
        cx.debug_bounds(selector).is_some()
    }

    /// Every level the session offers is a row, each with the step it stands
    /// on out of the levels there are. Ultracode is no step further up the
    /// scale, so it has a note where the bar would be, and the reset is the
    /// last row, below the rest.
    #[gpui::test]
    async fn the_effort_list_offers_every_level_with_its_step_and_the_default_last(
        cx: &mut TestAppContext,
    ) {
        let (_chat, cx) = effort_chat(cx, "high", CLAUDE_LADDER);
        open_effort_picker(cx);

        for (value, _) in CLAUDE_LADDER {
            assert!(
                effort_option(cx, value).is_some(),
                "the list has a row for {value}"
            );
        }
        for (value, filled) in [
            ("low", 1),
            ("medium", 2),
            ("high", 3),
            ("xhigh", 4),
            ("max", 5),
        ] {
            assert!(
                effort_steps_drawn(cx, value, filled, 5),
                "{value} is step {filled} of the five levels"
            );
        }
        // Ultracode counted as a sixth level would show up in a bar of its own
        // and in every other level's total.
        for total in 5..=7 {
            for filled in 1..=7 {
                assert!(
                    !effort_steps_drawn(cx, "ultracode", filled, total),
                    "Ultracode is not a step on the scale, yet it drew {filled} of {total}"
                );
            }
        }
        assert!(
            cx.debug_bounds("effort-note-ultracode").is_some(),
            "Ultracode says what it adds where the other rows have their bar"
        );

        let ultracode = effort_option(cx, "ultracode").expect("the Ultracode row is drawn");
        let reset = effort_option(cx, "default").expect("the reset row is drawn");
        assert!(
            reset.top() >= ultracode.bottom(),
            "the reset comes last: reset top {:?} vs Ultracode bottom {:?}",
            reset.top(),
            ultracode.bottom()
        );
    }

    /// A press on a row picks its level and closes the list, where the slider
    /// stayed open because moving a knob is something you do more than once.
    #[gpui::test]
    async fn choosing_an_effort_row_selects_it_and_closes_the_list(cx: &mut TestAppContext) {
        let (chat, cx) = effort_chat(cx, "high", CLAUDE_LADDER);
        open_effort_picker(cx);

        let low = effort_option(cx, "low").expect("the Low row is drawn");
        cx.simulate_click(low.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("low"));
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("effort-picker").is_none(),
            "choosing a level closes the list it was chosen from"
        );
        // The effort lives in its own labelled pill beside the model's.
        assert!(
            cx.debug_bounds("model-effort-label").is_some(),
            "the effort pill shows the selected effort"
        );
        assert_effort_is_a_peer_of_the_model(cx);
    }

    /// The reset is a row like the others: it answers with its own value and
    /// closes the list.
    #[gpui::test]
    async fn choosing_default_reports_the_reset(cx: &mut TestAppContext) {
        let (chat, cx) = effort_chat(cx, "max", CLAUDE_LADDER);
        open_effort_picker(cx);

        let reset = effort_option(cx, "default").expect("the reset row is drawn");
        cx.simulate_click(reset.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("default"));
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("effort-picker").is_none(),
            "the reset closes the list it answered from"
        );
    }

    /// The list opens with the keys on the level in force, the arrows move
    /// them, Enter picks and Escape leaves the choice as it was.
    #[gpui::test]
    async fn the_effort_list_answers_the_keys(cx: &mut TestAppContext) {
        let (chat, cx) = effort_chat(cx, "high", CLAUDE_LADDER);
        open_effort_picker(cx);

        let (high, marked) = chat.read_with(&cx.cx, |chat, app| {
            let rows = chat.picker_rows(app);
            (
                rows.iter().position(
                    |row| matches!(row, controls::PickerRow::Effort(value) if value == "high"),
                ),
                chat.marked_picker_row(rows.len()),
            )
        });
        assert!(high.is_some(), "High is one of the list's rows");
        assert_eq!(marked, high, "the list opens with its mark on High");

        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        assert_eq!(
            current_effort(&chat, cx).as_deref(),
            Some("xhigh"),
            "down moves the mark one level up the list and enter picks it"
        );
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("effort-picker").is_none(),
            "enter closes the list"
        );

        open_effort_picker(cx);
        assert!(cx.debug_bounds("effort-picker").is_some());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        refresh_frame(cx);
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("xhigh"));
        assert!(
            cx.debug_bounds("effort-picker").is_none(),
            "escape closes the list without choosing"
        );
    }

    /// A model that offers one level still draws a bar, one step of one, and
    /// the level is a row like any other. With no reset on offer there is no
    /// Default row.
    #[gpui::test]
    async fn a_single_level_has_one_full_step(cx: &mut TestAppContext) {
        let (_chat, cx) = effort_chat(cx, "xhigh", &[("xhigh", "Extra high")]);
        open_effort_picker(cx);

        assert!(
            effort_steps_drawn(cx, "xhigh", 1, 1),
            "the only level is the whole scale"
        );
        assert!(
            effort_option(cx, "default").is_none(),
            "Default appears only where the agent offers a reset"
        );
    }

    /// `chat_view` on a fixture that appends every `session/set_config_option`
    /// request it receives to `log`: what the chat asked for, as the agent
    /// heard it, not as the chat's own state shows it. The variable reaches
    /// the fixture alone, through `env`, so tests running side by side keep
    /// to their own logs.
    fn chat_view_logging_config<'a>(
        cx: &'a mut TestAppContext,
        mode: &str,
        log: &Path,
    ) -> (Entity<Chat>, &'a mut VisualTestContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        let command = AgentCommand::new("env")
            .arg(format!("CHAT_FIXTURE_CONFIG_LOG={}", log.display()))
            .arg("python3")
            .arg(CHAT_FIXTURE)
            .arg(mode);
        cx.add_window_view(|_, cx| {
            Chat::from_test_command(LaunchSpec::Acp(command), std::env::temp_dir(), cx)
        })
    }

    /// The `(configId, value)` of every option request the fixture logged,
    /// oldest first, the model's included. A file the fixture has not
    /// created yet holds none.
    fn every_config_request(log: &Path) -> Vec<(String, String)> {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .map(|params| {
                let field = |name: &str| params[name].as_str().unwrap_or_default().to_string();
                (field("configId"), field("value"))
            })
            .collect()
    }

    /// The effort requests among them, oldest first: a request for another
    /// option (the model) is not one.
    fn config_requests(log: &Path) -> Vec<(String, String)> {
        every_config_request(log)
            .into_iter()
            .filter(|(config_id, _)| config_id == "effort")
            .collect()
    }

    /// An effort report as an agent sends it: `current` on a ladder of
    /// `levels`.
    fn effort_report(current: &str, levels: &[&str]) -> sirio_chat::ChatEvent {
        sirio_chat::ChatEvent::Effort(EffortOption {
            option_id: "effort".into(),
            name: Some("Effort".into()),
            current_value: Some(current.into()),
            choices: levels
                .iter()
                .map(|value| EffortChoice {
                    value: (*value).into(),
                    name: (*value).into(),
                })
                .collect(),
        })
    }

    /// The three levels an ACP agent offers.
    const THREE_LEVELS: &[&str] = &["low", "medium", "high"];

    /// Hands the chat an effort report, as the agent's event stream would.
    fn feed_effort_report(
        chat: &Entity<Chat>,
        cx: &mut VisualTestContext,
        current: &str,
        levels: &[&str],
    ) {
        chat.update(cx, |chat, cx| {
            chat.handle_event(effort_report(current, levels), cx)
        });
    }

    /// Gives the fixture's answers time to come back and be handled. A
    /// request that is never repeated shows no sign of it, so a count taken
    /// right after the last event proves nothing; this is the bounded wait
    /// that makes "exactly once" mean it.
    fn let_the_agent_answer(cx: &mut VisualTestContext) {
        cx.cx.executor().allow_parking();
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            cx.cx.run_until_parked();
        }
    }

    /// Picks `value` from the open effort list, the way a click does.
    fn choose_effort_from_the_list(cx: &mut VisualTestContext, value: &str) {
        refresh_frame(cx);
        open_effort_picker(cx);
        let row = effort_option(cx, value).unwrap_or_else(|| panic!("the {value} row is drawn"));
        cx.simulate_click(row.center(), Modifiers::none());
        cx.run_until_parked();
    }

    /// A chat that has just connected to an agent sitting on Medium is moved
    /// to High, and the agent is told so: the request is what the fixture
    /// logged, not the chip's own say-so.
    #[gpui::test]
    async fn a_new_chat_starts_on_high_and_tells_the_agent(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("config.jsonl");
        let (chat, cx) = chat_view_logging_config(cx, "composer", &log);

        pump_chat_until(cx, &chat, |_| !config_requests(&log).is_empty());
        pump_chat_until(cx, &chat, |chat| {
            chat.effort
                .as_ref()
                .is_some_and(|effort| effort.current_value.as_deref() == Some("high"))
        });
        let_the_agent_answer(cx);

        assert_eq!(
            config_requests(&log),
            vec![("effort".to_string(), "high".to_string())],
            "one request for High, and no second one when the agent confirms it"
        );
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("high"));
    }

    /// An agent that answers with the level it had is asked once, not until
    /// it gives in.
    #[gpui::test]
    async fn an_agent_that_keeps_its_own_level_is_asked_once(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("config.jsonl");
        let (chat, cx) = chat_view_logging_config(cx, "effort-stubborn", &log);

        // Medium after a request is the agent's answer: the chip only reads
        // High between the request and that answer.
        pump_chat_until(cx, &chat, |chat| {
            !config_requests(&log).is_empty()
                && chat
                    .effort
                    .as_ref()
                    .is_some_and(|effort| effort.current_value.as_deref() == Some("medium"))
        });
        let_the_agent_answer(cx);

        assert_eq!(
            config_requests(&log),
            vec![("effort".to_string(), "high".to_string())],
            "the agent was asked for High once and left alone after refusing"
        );
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("medium"));
    }

    /// A level picked from the list holds for that chat only: a new
    /// conversation starts on High again.
    #[gpui::test]
    async fn a_new_conversation_starts_on_high_again(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("config.jsonl");
        let (chat, cx) = chat_view_logging_config(cx, "composer", &log);
        pump_chat_until(cx, &chat, |chat| chat.effort.is_some());
        let_the_agent_answer(cx);

        choose_effort_from_the_list(cx, "low");
        pump_chat_until(cx, &chat, |_| {
            config_requests(&log).last().map(|(_, value)| value.as_str()) == Some("low")
        });
        let_the_agent_answer(cx);
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("low"));

        chat.update(cx, |chat, cx| chat.new_conversation(cx));
        pump_chat_until(cx, &chat, |chat| {
            chat.effort
                .as_ref()
                .is_some_and(|effort| effort.current_value.as_deref() == Some("high"))
        });
        let_the_agent_answer(cx);

        assert_eq!(
            config_requests(&log).last(),
            Some(&("effort".to_string(), "high".to_string())),
            "the fresh agent was asked for High, not for the level the last chat chose"
        );
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("high"));
    }

    /// Moving to a model that offers the level the user chose keeps it, even
    /// though the agent reports its own default for the new model.
    #[gpui::test]
    async fn a_users_level_survives_a_model_switch_that_offers_it(cx: &mut TestAppContext) {
        let (chat, cx) = effort_chat(cx, "high", CLAUDE_LADDER);
        choose_effort_from_the_list(cx, "low");
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("low"));

        feed_effort_report(&chat, cx, "default", THREE_LEVELS);
        assert_eq!(
            current_effort(&chat, cx).as_deref(),
            Some("low"),
            "Low is on the new model's list, so the user's choice stands"
        );
    }

    /// A user's level holds across a model switch on the wire, not only in
    /// the chip: the agent's answer to the switch reports the new model's
    /// own level (a real agent resets on a model change, and the fixture
    /// answers with its default, Medium), and the chat asks for the level
    /// the user chose again, after the model request.
    #[gpui::test]
    async fn a_model_switch_keeps_the_users_level_on_the_wire(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("config.jsonl");
        let (chat, cx) = chat_view_logging_config(cx, "composer", &log);
        pump_chat_until(cx, &chat, |chat| {
            !config_requests(&log).is_empty()
                && chat
                    .effort
                    .as_ref()
                    .is_some_and(|effort| effort.current_value.as_deref() == Some("high"))
        });
        let_the_agent_answer(cx);

        choose_effort_from_the_list(cx, "low");
        pump_chat_until(cx, &chat, |_| {
            config_requests(&log).last().map(|(_, value)| value.as_str()) == Some("low")
        });
        let_the_agent_answer(cx);
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("low"));

        chat.update(cx, |chat, cx| {
            chat.select_model(
                ModelOption {
                    id: "opus".into(),
                    name: "Opus".into(),
                    description: None,
                },
                cx,
            );
        });
        pump_chat_until(cx, &chat, |_| {
            every_config_request(&log).iter().any(|(config_id, _)| config_id == "model")
        });
        let_the_agent_answer(cx);

        let requests = every_config_request(&log);
        let model_at = requests
            .iter()
            .position(|(config_id, _)| config_id == "model")
            .expect("the model switch reached the agent");
        assert_eq!(
            requests[model_at..],
            [
                ("model".to_string(), "opus".to_string()),
                ("effort".to_string(), "low".to_string()),
            ],
            "the model request is followed by one request for Low, and nothing else: {requests:?}"
        );
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("low"));
    }

    /// An agent that refuses the level the user picked is not asked for it
    /// again: the pick is the one request, and the refusal comes back as an
    /// effort report that still wants Low. A request per report would never
    /// end.
    #[gpui::test]
    async fn a_refused_level_is_not_asked_for_forever(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("config.jsonl");
        let (chat, cx) = chat_view_logging_config(cx, "effort-stubborn", &log);
        pump_chat_until(cx, &chat, |chat| {
            !config_requests(&log).is_empty()
                && chat
                    .effort
                    .as_ref()
                    .is_some_and(|effort| effort.current_value.as_deref() == Some("medium"))
        });

        choose_effort_from_the_list(cx, "low");
        pump_chat_until(cx, &chat, |chat| {
            config_requests(&log).len() >= 2
                && chat
                    .effort
                    .as_ref()
                    .is_some_and(|effort| effort.current_value.as_deref() == Some("medium"))
        });
        let_the_agent_answer(cx);

        assert_eq!(
            config_requests(&log),
            vec![
                ("effort".to_string(), "high".to_string()),
                ("effort".to_string(), "low".to_string()),
            ],
            "High at the start, Low when the user picked it, and nothing after the refusal"
        );
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("medium"));
    }

    /// Restart agent launches a new process, which reports the level it
    /// starts on, the same report the last process's request was made for.
    /// It is a new agent to ask, so the chat asks it for High again.
    #[gpui::test]
    async fn a_restarted_agent_is_asked_for_high_again(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("config.jsonl");
        let (chat, cx) = chat_view_logging_config(cx, "composer", &log);
        pump_chat_until(cx, &chat, |chat| {
            !config_requests(&log).is_empty()
                && chat
                    .effort
                    .as_ref()
                    .is_some_and(|effort| effort.current_value.as_deref() == Some("high"))
        });
        let_the_agent_answer(cx);
        assert_eq!(config_requests(&log).len(), 1, "the first process is asked once");

        chat.update(cx, |chat, cx| chat.start_connection(cx));
        pump_chat_until(cx, &chat, |_| config_requests(&log).len() >= 2);
        let_the_agent_answer(cx);

        let high = ("effort".to_string(), "high".to_string());
        assert_eq!(
            config_requests(&log),
            vec![high.clone(), high],
            "the restarted process is asked for High as well, once"
        );
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("high"));
    }

    /// The same, for an agent that refused: a new process is not bound by
    /// what the last one answered, so it is asked once, and left alone after.
    #[gpui::test]
    async fn a_restarted_agent_that_kept_its_level_is_asked_once_more(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("config.jsonl");
        let (chat, cx) = chat_view_logging_config(cx, "effort-stubborn", &log);
        pump_chat_until(cx, &chat, |chat| {
            !config_requests(&log).is_empty()
                && chat
                    .effort
                    .as_ref()
                    .is_some_and(|effort| effort.current_value.as_deref() == Some("medium"))
        });
        let_the_agent_answer(cx);
        assert_eq!(config_requests(&log).len(), 1, "the first process is asked once");

        chat.update(cx, |chat, cx| chat.start_connection(cx));
        pump_chat_until(cx, &chat, |chat| {
            config_requests(&log).len() >= 2
                && chat
                    .effort
                    .as_ref()
                    .is_some_and(|effort| effort.current_value.as_deref() == Some("medium"))
        });
        let_the_agent_answer(cx);

        let high = ("effort".to_string(), "high".to_string());
        assert_eq!(
            config_requests(&log),
            vec![high.clone(), high],
            "the new process refused as well, and was asked no more than once"
        );
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("medium"));
    }

    /// An agent that answers a change of effort with a JSON-RPC error is not
    /// a broken connection: the chat stays, the chip goes back to the level
    /// the agent reported, and the agent is not asked again.
    #[gpui::test]
    async fn an_agent_that_refuses_high_with_an_error_stays_connected(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("config.jsonl");
        let (chat, cx) = chat_view_logging_config(cx, "effort-error", &log);
        pump_chat_until(cx, &chat, |_| !config_requests(&log).is_empty());
        let_the_agent_answer(cx);

        chat.read_with(&cx.cx, |chat, _| {
            assert!(chat.client.is_some(), "the refusal did not end the session");
            assert!(
                !chat
                    .entries
                    .iter()
                    .any(|entry| matches!(entry, Entry::Error { .. })),
                "the refusal is no error card: {:?}",
                chat.entries
            );
        });
        assert_eq!(
            current_effort(&chat, cx).as_deref(),
            Some("medium"),
            "the chip returns to what the agent said it was on"
        );
        assert_eq!(
            config_requests(&log),
            vec![("effort".to_string(), "high".to_string())],
            "asked once, and left alone after the refusal"
        );
    }

    /// An agent that reaches High and then moves itself back because of the
    /// request is not chased: automatic requests are few, and an agent's
    /// reports do not buy more.
    #[gpui::test]
    async fn an_agent_that_echoes_then_corrects_is_not_asked_forever(cx: &mut TestAppContext) {
        let (chat, cx) = effort_chat(cx, "high", CLAUDE_LADDER);

        let reports = [
            ("medium", "high"),
            ("high", "high"),
            ("medium", "high"),
            ("high", "high"),
            ("medium", "medium"),
        ];
        for (index, (reported, expected)) in reports.into_iter().enumerate() {
            feed_effort_report(&chat, cx, reported, THREE_LEVELS);
            assert_eq!(
                current_effort(&chat, cx).as_deref(),
                Some(expected),
                "after report {} ({reported})",
                index + 1
            );
        }
    }

    /// The user choosing a model starts the agent's levels over, so the chat
    /// may ask for High again where it had given up.
    #[gpui::test]
    async fn a_model_pick_refills_the_effort_budget(cx: &mut TestAppContext) {
        let (chat, cx) = effort_chat(cx, "high", CLAUDE_LADDER);
        for reported in ["medium", "high", "medium", "high", "medium"] {
            feed_effort_report(&chat, cx, reported, THREE_LEVELS);
        }
        assert_eq!(
            current_effort(&chat, cx).as_deref(),
            Some("medium"),
            "the chat has stopped asking this agent for High"
        );

        chat.update(cx, |chat, cx| {
            chat.select_model(
                ModelOption {
                    id: "opus".into(),
                    name: "Opus".into(),
                    description: None,
                },
                cx,
            );
        });
        feed_effort_report(&chat, cx, "default", &["default", "low", "medium", "high"]);
        assert_eq!(
            current_effort(&chat, cx).as_deref(),
            Some("high"),
            "the new model's levels are asked for High"
        );
    }

    /// An agent that has reached High and then reports Medium again, with the
    /// ladder unchanged, is a new event, not the answer to the last request:
    /// the chat asks for High once more.
    #[gpui::test]
    async fn an_agent_that_drops_back_on_the_same_ladder_is_asked_again(cx: &mut TestAppContext) {
        let (chat, cx) = effort_chat(cx, "high", CLAUDE_LADDER);

        let reports = [("medium", "high"), ("high", "high"), ("medium", "high")];
        for (index, (reported, expected)) in reports.into_iter().enumerate() {
            feed_effort_report(&chat, cx, reported, THREE_LEVELS);
            assert_eq!(
                current_effort(&chat, cx).as_deref(),
                Some(expected),
                "after report {} ({reported})",
                index + 1
            );
        }
    }

    /// The fake `claude` the native transport's chats run against.
    const CLAUDE_FIXTURE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../sirio_chat/tests/fixtures/claude_fixture.py"
    );

    /// A chat on the fake `claude` in `mode`, which appends every control
    /// request it receives to `log`: what the CLI was told, not what the
    /// chat's own state shows. The path goes by launch argument, so tests
    /// running side by side keep to their own logs.
    fn claude_chat_logging_controls<'a>(
        cx: &'a mut TestAppContext,
        mode: &str,
        log: &Path,
    ) -> (Entity<Chat>, &'a mut VisualTestContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        // The CLI's worker thread wakes the chat's event task, which the
        // test scheduler refuses unless it is told real threads are in play.
        cx.executor().allow_parking();
        let launch = sirio_chat::ClaudeLaunch::fixture(
            "python3",
            vec![
                CLAUDE_FIXTURE.to_string(),
                mode.to_string(),
                format!("--fixture-control-log={}", log.display()),
            ],
        );
        cx.add_window_view(|_, cx| {
            Chat::from_test_command(LaunchSpec::Claude(launch), std::env::temp_dir(), cx)
        })
    }

    // Ways an elicitation can fail in a real chat, on the fake `claude`:
    // - a step starts on the row the last step left selected, so Enter picks
    //   Skip or Decline instead of the field;
    // - a typed answer or Esc does not reach the elicitation (or reaches an
    //   old permission with the same id), so the CLI is never told;
    // - a skipped optional field is sent as an empty value, or a field the
    //   user answered is lost;
    // - a rejected value advances the step or reaches the CLI;
    // - a withdrawal closes the wrong entry (one of the other kind or an
    //   old one with the same id), or a withdrawn request still takes an
    //   answer that is then sent;
    // - opening a link sends content with the accept, or never accepts;
    // - a completion before any answer leaves the request waiting, so the CLI
    //   runs out its clock although the user finished the flow;
    // - a completion answering a later card wipes the typed draft of the
    //   question the dock is on, or lands on another card with the same id.

    fn claude_chat_answering_elicitations<'a>(
        cx: &'a mut TestAppContext,
        log: &Path,
    ) -> (Entity<Chat>, &'a mut VisualTestContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        cx.executor().allow_parking();
        let launch = sirio_chat::ClaudeLaunch::fixture(
            "python3",
            vec![
                CLAUDE_FIXTURE.to_string(),
                "elicitation".to_string(),
                format!("--fixture-response-log={}", log.display()),
            ],
        );
        cx.add_window_view(|_, cx| {
            Chat::from_test_command(LaunchSpec::Claude(launch), std::env::temp_dir(), cx)
        })
    }

    // Ways the chat can misread the CLI's own state (A2), on the fake `claude`:
    // - the chat reads Done while the CLI says running (a background agent
    //   still works after the turn's `result`);
    // - a prompt sent mid-agent drops the Running state, so the chat reads
    //   Done at that prompt's TurnEnded while the CLI still runs;
    // - the chat is stuck at Running after the CLI is gone (transport error,
    //   timeout, event source closed);
    // - no claim after an early `idle` (idle before the held TurnEnded, or a
    //   new prompt sent after idle while the CLI has not yet said running);
    // - the state is lost on TurnEnded.

    fn claude_chat_in_session_state_mode<'a>(
        cx: &'a mut TestAppContext,
        gate: &Path,
    ) -> (Entity<Chat>, &'a mut VisualTestContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        cx.executor().allow_parking();
        let launch = sirio_chat::ClaudeLaunch::fixture(
            "python3",
            vec![
                CLAUDE_FIXTURE.to_string(),
                "session_state".to_string(),
                format!("--fixture-gate={}", gate.display()),
            ],
        );
        cx.add_window_view(|_, cx| {
            Chat::from_test_command(LaunchSpec::Claude(launch), std::env::temp_dir(), cx)
        })
    }

    fn send_prompt(chat: &Entity<Chat>, cx: &mut VisualTestContext, prompt: &str) {
        pump_chat_until(cx, chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        focus_and_type(cx, prompt);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    }

    fn turn_ended() -> sirio_chat::ChatEvent {
        sirio_chat::ChatEvent::TurnEnded {
            stop_reason: "EndTurn".into(),
        }
    }

    fn cli_state_event(state: sirio_chat::CliState) -> sirio_chat::ChatEvent {
        sirio_chat::ChatEvent::CliState { state }
    }

    fn claim_and_state(chat: &Entity<Chat>, cx: &VisualTestContext) -> (Option<ChatClaim>, String) {
        chat.read_with(&cx.cx, |chat, _| {
            (chat.claim(), chat.control_snapshot().session_state)
        })
    }

    /// A chat on a live fixture CLI that writes no state lines of its own
    /// (`silent`), so a test applies the CLI's events itself. The chat needs a
    /// client for a `CliState` to count, and a prompt it sends is heard and ignored.
    pub(super) fn silent_state_chat<'a>(
        cx: &'a mut TestAppContext,
    ) -> (Entity<Chat>, &'a mut VisualTestContext) {
        let (chat, cx) = claude_chat_in_session_state_mode(cx, Path::new(""));
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        (chat, cx)
    }

    pub(super) fn submit_silent(chat: &Entity<Chat>, cx: &mut VisualTestContext, text: &str) {
        chat.update(cx, |chat, cx| {
            chat.submit_turn(text.into(), Vec::new(), Vec::new(), cx);
        });
    }

    #[gpui::test]
    async fn a_background_agent_keeps_the_chat_running_until_the_cli_goes_idle(
        cx: &mut TestAppContext,
    ) {
        let dir = TempDir::new();
        let gate = dir.0.join("gate");
        let (chat, cx) = claude_chat_in_session_state_mode(cx, &gate);
        send_prompt(&chat, cx, "background");
        pump_chat_until(cx, &chat, |chat| {
            chat.control_snapshot().status == "completed"
        });
        assert_eq!(
            claim_and_state(&chat, cx),
            (Some(ChatClaim::Running), "running".to_string()),
            "the main result ended the turn but the CLI still runs its agent"
        );

        std::fs::write(&gate, "").unwrap();
        std::fs::write(dir.0.join("gate.2"), "").unwrap();
        pump_chat_until(cx, &chat, |chat| {
            chat.cli_state() == Some(sirio_chat::CliState::Idle) && !chat.is_streaming()
        });
        assert_eq!(
            claim_and_state(&chat, cx),
            (Some(ChatClaim::Done), "idle".to_string())
        );
    }

    #[gpui::test]
    async fn a_prompt_sent_while_the_cli_runs_keeps_the_chat_running(cx: &mut TestAppContext) {
        let (chat, cx) = silent_state_chat(cx);
        submit_silent(&chat, cx, "silent first");
        chat.update(cx, |chat, cx| {
            chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
            chat.handle_event(turn_ended(), cx);
        });
        submit_silent(&chat, cx, "silent second");
        chat.update(cx, |chat, cx| chat.handle_event(turn_ended(), cx));
        assert_eq!(
            claim_and_state(&chat, cx),
            (Some(ChatClaim::Running), "running".to_string())
        );
    }

    #[gpui::test]
    async fn a_new_prompt_after_idle_reads_running_before_the_cli_says_so(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = silent_state_chat(cx);
        submit_silent(&chat, cx, "silent first");
        chat.update(cx, |chat, cx| {
            chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
            chat.handle_event(turn_ended(), cx);
            chat.handle_event(cli_state_event(sirio_chat::CliState::Idle), cx);
        });
        assert_eq!(
            chat.read_with(cx, |chat, _| chat.cli_state()),
            Some(sirio_chat::CliState::Idle)
        );
        submit_silent(&chat, cx, "silent second");
        chat.read_with(cx, |chat, _| {
            assert_eq!(chat.claim(), Some(ChatClaim::Running));
            assert_eq!(chat.cli_state(), None);
        });
    }

    #[gpui::test]
    async fn the_cli_asking_for_action_reads_as_needs_input(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let (chat, cx) = claude_chat_in_session_state_mode(cx, &dir.0.join("gate"));
        send_prompt(&chat, cx, "ask");
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Permission { .. }))
        });
        refresh_frame(cx);
        refresh_frame(cx);
        assert_eq!(
            claim_and_state(&chat, cx),
            (Some(ChatClaim::NeedsInput), "requires_action".to_string())
        );

        arm_dock(cx);
        cx.update(|window, cx| chat.update(cx, |chat, cx| chat.activate_dock_row(0, window, cx)));
        pump_chat_until(cx, &chat, |chat| {
            chat.cli_state() == Some(sirio_chat::CliState::Idle) && !chat.is_streaming()
        });
        assert_eq!(
            claim_and_state(&chat, cx),
            (Some(ChatClaim::Done), "idle".to_string())
        );
    }

    /// A background agent's permission outlives the turn (R3): the turns alone
    /// would say Done.
    #[gpui::test]
    async fn the_cli_asking_for_action_between_turns_reads_as_needs_input(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = silent_state_chat(cx);
        submit_silent(&chat, cx, "silent go");
        chat.update(cx, |chat, cx| {
            chat.handle_event(turn_ended(), cx);
            chat.handle_event(cli_state_event(sirio_chat::CliState::RequiresAction), cx);
        });
        assert_eq!(
            claim_and_state(&chat, cx),
            (Some(ChatClaim::NeedsInput), "requires_action".to_string())
        );
    }

    async fn the_cli_goes_away(cx: &mut TestAppContext, event: sirio_chat::ChatEvent) {
        let (chat, cx) = silent_state_chat(cx);
        submit_silent(&chat, cx, "silent go");
        chat.update(cx, |chat, cx| {
            chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
        });
        assert_eq!(
            claim_and_state(&chat, cx),
            (Some(ChatClaim::Running), "running".to_string())
        );
        chat.update(cx, |chat, cx| chat.handle_event(event, cx));
        chat.read_with(cx, |chat, _| {
            assert_ne!(chat.claim(), Some(ChatClaim::Running));
            assert_eq!(chat.cli_state(), None);
        });
    }

    #[gpui::test]
    async fn a_transport_error_does_not_leave_the_chat_running(cx: &mut TestAppContext) {
        the_cli_goes_away(cx, sirio_chat::ChatEvent::TransportError("died".into())).await;
    }

    #[gpui::test]
    async fn a_timeout_does_not_leave_the_chat_running(cx: &mut TestAppContext) {
        the_cli_goes_away(
            cx,
            sirio_chat::ChatEvent::Timeout {
                operation: TimeoutOperation::Startup,
                duration: std::time::Duration::from_secs(30),
            },
        )
        .await;
    }

    #[gpui::test]
    async fn a_reconnect_does_not_leave_the_chat_running(cx: &mut TestAppContext) {
        let (chat, cx) = silent_state_chat(cx);
        submit_silent(&chat, cx, "silent go");
        chat.update(cx, |chat, cx| {
            chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
        });
        assert_eq!(
            claim_and_state(&chat, cx),
            (Some(ChatClaim::Running), "running".to_string())
        );
        // A new conversation reaches `start_connection`, as retry and launch do.
        chat.update(cx, |chat, cx| chat.new_conversation(cx));
        chat.read_with(cx, |chat, _| {
            assert_eq!(chat.cli_state(), None);
            assert_eq!(chat.claim(), None);
        });
    }

    #[gpui::test]
    async fn state_lines_from_a_client_already_taken_are_ignored(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
        });
        chat.read_with(cx, |chat, _| {
            assert_eq!(chat.cli_state(), None);
            assert_eq!(chat.claim(), None);
        });
    }

    #[gpui::test]
    async fn a_closed_event_source_does_not_leave_the_chat_running(cx: &mut TestAppContext) {
        let (chat, cx) = silent_state_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
            chat.streaming = true;
        });
        assert_eq!(
            chat.read_with(cx, |chat, _| chat.cli_state()),
            Some(sirio_chat::CliState::Running),
            "the CLI said running"
        );
        chat.update(cx, |chat, cx| chat.event_source_closed(cx));
        chat.read_with(cx, |chat, _| {
            assert_ne!(chat.claim(), Some(ChatClaim::Running));
            assert_eq!(chat.cli_state(), None);
        });
    }

    /// The CLI says `running` while a permission card is open (a background
    /// agent's request beside main-thread work): the card outranks it, on the
    /// dot and on the Trace card alike. With no card open `running` still wins.
    #[gpui::test]
    async fn an_open_card_outranks_the_cli_running(cx: &mut TestAppContext) {
        let (chat, cx) = silent_state_chat(cx);
        submit_silent(&chat, cx, "silent go");
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::Trace(sirio_chat::TraceEvent::TurnStarted {
                    at: std::time::Instant::now(),
                }),
                cx,
            );
            chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
        });
        chat.read_with(cx, |chat, _| {
            assert_eq!(chat.claim(), Some(ChatClaim::Running));
            assert_eq!(chat.trace_headline(), Some(trace::TurnState::Live));
        });
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::Trace(sirio_chat::TraceEvent::WaitStarted {
                    span: None,
                    request_id: 9,
                    at: std::time::Instant::now(),
                }),
                cx,
            );
            chat.handle_event(
                sirio_chat::ChatEvent::PermissionRequest {
                    request_id: 9,
                    session_id: "session".into(),
                    title: "Bash".into(),
                    options: vec![sirio_chat::PermissionOption {
                        id: "allow_once".into(),
                        name: "Allow".into(),
                        kind: "AllowOnce".into(),
                        description: None,
                    }],
                    question: None,
                    detail: None,
                },
                cx,
            );
        });
        chat.read_with(cx, |chat, _| {
            assert!(chat.awaits_user(), "the card is open");
            assert_eq!(chat.claim(), Some(ChatClaim::NeedsInput));
            assert_eq!(chat.trace_headline(), Some(trace::TurnState::Waiting));
        });
    }

    // A turn the CLI starts on its own (a Monitor's event, a background shell's
    // end) must not flip the status: the stop policy has no debounce, so each
    // would be a stop and a notification. Ways this could fail:
    //  1. after a user turn ended and the CLI said idle, an unprompted
    //     `running` reads Running, or moves the Trace card off the turn's state;
    //  2. a `requires_action` inside an unprompted turn does not read NeedsInput;
    //  3. (a_background_agent_keeps_the_chat_running_until_the_cli_goes_idle) the
    //     background-agent case stops reading Running;
    //  4. (cannot fail: the flag's only reader needs `Running`, and the only
    //     place that sets `Running` recomputes it, so no test)
    //  5. a prompt sent during an unprompted turn reads anything but Running.

    /// A chat whose user turn ended and whose CLI then said idle.
    async fn ended_idle_chat<'a>(
        cx: &'a mut TestAppContext,
    ) -> (Entity<Chat>, &'a mut VisualTestContext) {
        let (chat, cx) = silent_state_chat(cx);
        submit_silent(&chat, cx, "silent go");
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::Trace(sirio_chat::TraceEvent::TurnStarted {
                    at: std::time::Instant::now(),
                }),
                cx,
            );
            chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
            chat.handle_event(turn_ended(), cx);
            chat.handle_event(cli_state_event(sirio_chat::CliState::Idle), cx);
        });
        assert_eq!(
            claim_and_state(&chat, cx),
            (Some(ChatClaim::Done), "idle".to_string())
        );
        (chat, cx)
    }

    #[gpui::test]
    async fn a_turn_the_cli_starts_on_its_own_does_not_flip_the_status(cx: &mut TestAppContext) {
        let (chat, cx) = ended_idle_chat(cx).await;
        let settled = chat.read_with(cx, |chat, _| chat.trace_headline());
        for _ in 0..3 {
            chat.update(cx, |chat, cx| {
                chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
            });
            assert_eq!(
                claim_and_state(&chat, cx),
                (Some(ChatClaim::Done), "running".to_string()),
                "sessionState stays the CLI's, the claim stays Done"
            );
            assert_eq!(chat.read_with(cx, |chat, _| chat.trace_headline()), settled);
            // `running` again inside the same turn is still that turn.
            chat.update(cx, |chat, cx| {
                chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
            });
            assert_eq!(chat.read_with(cx, |chat, _| chat.claim()), Some(ChatClaim::Done));
            chat.update(cx, |chat, cx| {
                chat.handle_event(cli_state_event(sirio_chat::CliState::Idle), cx);
            });
            assert_eq!(chat.read_with(cx, |chat, _| chat.claim()), Some(ChatClaim::Done));
        }
    }

    #[gpui::test]
    async fn an_unprompted_turn_still_asks_the_user(cx: &mut TestAppContext) {
        let (chat, cx) = ended_idle_chat(cx).await;
        chat.update(cx, |chat, cx| {
            chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
            chat.handle_event(cli_state_event(sirio_chat::CliState::RequiresAction), cx);
        });
        assert_eq!(
            claim_and_state(&chat, cx),
            (Some(ChatClaim::NeedsInput), "requires_action".to_string())
        );
        // Once answered, the next `running` follows `requires_action`: the
        // user took part, so it reads Running.
        chat.update(cx, |chat, cx| {
            chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
        });
        assert_eq!(chat.read_with(cx, |chat, _| chat.claim()), Some(ChatClaim::Running));
    }

    #[gpui::test]
    async fn an_open_card_outranks_an_unprompted_running(cx: &mut TestAppContext) {
        let (chat, cx) = ended_idle_chat(cx).await;
        chat.update(cx, |chat, cx| {
            chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
            chat.handle_event(
                sirio_chat::ChatEvent::PermissionRequest {
                    request_id: 11,
                    session_id: "session".into(),
                    title: "Bash".into(),
                    options: vec![sirio_chat::PermissionOption {
                        id: "allow_once".into(),
                        name: "Allow".into(),
                        kind: "AllowOnce".into(),
                        description: None,
                    }],
                    question: None,
                    detail: None,
                },
                cx,
            );
        });
        assert!(chat.read_with(cx, |chat, _| chat.awaits_user()));
        assert_eq!(chat.read_with(cx, |chat, _| chat.claim()), Some(ChatClaim::NeedsInput));
        assert_eq!(chat.read_with(cx, |chat, _| chat.trace_headline()), Some(trace::TurnState::Waiting));
    }

    #[gpui::test]
    async fn a_prompt_during_an_unprompted_turn_reads_running(cx: &mut TestAppContext) {
        let (chat, cx) = ended_idle_chat(cx).await;
        chat.update(cx, |chat, cx| {
            chat.handle_event(cli_state_event(sirio_chat::CliState::Running), cx);
        });
        assert_eq!(chat.read_with(cx, |chat, _| chat.claim()), Some(ChatClaim::Done));
        submit_silent(&chat, cx, "silent again");
        assert_eq!(chat.read_with(cx, |chat, _| chat.claim()), Some(ChatClaim::Running));
        // The user's turn ends while the CLI still runs: it is the user's now.
        chat.update(cx, |chat, cx| chat.handle_event(turn_ended(), cx));
        assert_eq!(chat.read_with(cx, |chat, _| chat.claim()), Some(ChatClaim::Running));
    }

    #[gpui::test]
    async fn idle_hands_the_claim_back_to_the_turn(cx: &mut TestAppContext) {
        let (chat, cx) = silent_state_chat(cx);
        submit_silent(&chat, cx, "silent go");
        chat.update(cx, |chat, cx| {
            chat.handle_event(cli_state_event(sirio_chat::CliState::Idle), cx);
        });
        assert_eq!(
            claim_and_state(&chat, cx),
            (Some(ChatClaim::Running), "idle".to_string()),
            "idle before the held TurnEnded: the turn still streams"
        );
        chat.update(cx, |chat, cx| chat.handle_event(turn_ended(), cx));
        assert_eq!(
            claim_and_state(&chat, cx),
            (Some(ChatClaim::Done), "idle".to_string()),
            "after the held TurnEnded"
        );
    }

    /// The claim after each event of one prompt's run, with or without a second
    /// prompt queued behind it. `idle_first` is `idle` landing before the held
    /// `TurnEnded` (order B) instead of after it (order A).
    async fn claims_through_a_turn(
        cx: &mut TestAppContext,
        idle_first: bool,
        queued: bool,
    ) -> Vec<Option<ChatClaim>> {
        let (chat, cx) = silent_state_chat(cx);
        let mut seen = Vec::new();
        let mut step = |cx: &mut VisualTestContext, event: Option<sirio_chat::ChatEvent>| {
            chat.update(cx, |chat, cx| {
                if let Some(event) = event {
                    chat.handle_event(event, cx);
                }
            });
            seen.push(chat.read_with(&cx.cx, |chat, _| chat.claim()));
        };
        submit_silent(&chat, cx, "silent first");
        step(cx, None);
        step(cx, Some(cli_state_event(sirio_chat::CliState::Running)));
        if queued {
            chat.update(cx, |chat, _| chat.queue.push_back("silent second".into()));
        }
        let idle = || cli_state_event(sirio_chat::CliState::Idle);
        if idle_first {
            step(cx, Some(idle()));
            step(cx, Some(turn_ended()));
        } else {
            step(cx, Some(turn_ended()));
            step(cx, Some(idle()));
        }
        if queued {
            step(cx, Some(cli_state_event(sirio_chat::CliState::Running)));
        }
        seen
    }

    fn assert_never_done_between_runnings(seen: &[Option<ChatClaim>]) {
        let running = Some(ChatClaim::Running);
        let first = seen.iter().position(|claim| *claim == running);
        let last = seen.iter().rposition(|claim| *claim == running);
        if let (Some(first), Some(last)) = (first, last) {
            assert!(
                !seen[first..=last].contains(&Some(ChatClaim::Done)),
                "Running, Done, Running would read as a stop between two turns: {seen:?}"
            );
        }
    }

    #[gpui::test]
    async fn a_queued_prompt_never_reads_done_between_turns_idle_after_turn_end(
        cx: &mut TestAppContext,
    ) {
        let seen = claims_through_a_turn(cx, false, true).await;
        assert_never_done_between_runnings(&seen);
        assert_eq!(seen.last(), Some(&Some(ChatClaim::Running)), "{seen:?}");
    }

    #[gpui::test]
    async fn a_queued_prompt_never_reads_done_between_turns_idle_before_turn_end(
        cx: &mut TestAppContext,
    ) {
        let seen = claims_through_a_turn(cx, true, true).await;
        assert_never_done_between_runnings(&seen);
        assert_eq!(seen.last(), Some(&Some(ChatClaim::Running)), "{seen:?}");
    }

    #[gpui::test]
    async fn with_nothing_queued_the_turn_ends_done_idle_after_turn_end(
        cx: &mut TestAppContext,
    ) {
        let seen = claims_through_a_turn(cx, false, false).await;
        assert_never_done_between_runnings(&seen);
        assert_eq!(seen.last(), Some(&Some(ChatClaim::Done)), "{seen:?}");
    }

    #[gpui::test]
    async fn with_nothing_queued_the_turn_ends_done_idle_before_turn_end(
        cx: &mut TestAppContext,
    ) {
        let seen = claims_through_a_turn(cx, true, false).await;
        assert_never_done_between_runnings(&seen);
        assert_eq!(seen.last(), Some(&Some(ChatClaim::Done)), "{seen:?}");
    }

    /// What the fake CLI heard the host answer, in order.
    fn elicitation_answers(log: &Path) -> Vec<serde_json::Value> {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter_map(|line| line["response"]["response"].as_object().cloned())
            .map(serde_json::Value::Object)
            .collect()
    }

    /// Asks the fake CLI `prompt` and waits for its elicitation to be drawn.
    fn ask_elicitation(chat: &Entity<Chat>, cx: &mut VisualTestContext, prompt: &str) {
        pump_chat_until(cx, chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        focus_and_type(cx, prompt);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Elicitation { .. }))
        });
        refresh_frame(cx);
        refresh_frame(cx);
    }

    /// Draws the dock for the current step and lets it arm.
    fn arm_dock(cx: &mut VisualTestContext) {
        refresh_frame(cx);
        refresh_frame(cx);
        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
    }

    /// The row labelled `label` on the open question, by the handler a click takes.
    fn activate_dock_label(chat: &Entity<Chat>, cx: &mut VisualTestContext, label: &str) {
        arm_dock(cx);
        let index = chat.read_with(&cx.cx, |chat, _| {
            question_dock::question_view(&chat.entries)
                .expect("a question is open")
                .rows
                .iter()
                .position(|row| row.label() == label)
                .unwrap_or_else(|| panic!("no {label} row"))
        });
        cx.update(|window, cx| chat.update(cx, |chat, cx| chat.activate_dock_row(index, window, cx)));
        cx.run_until_parked();
    }

    fn elicitation_state(
        chat: &Entity<Chat>,
        cx: &VisualTestContext,
    ) -> (usize, serde_json::Value, Option<String>, Option<&'static str>) {
        chat.read_with(&cx.cx, |chat, _| {
            match chat
                .entries
                .iter()
                .rev()
                .find(|entry| matches!(entry, Entry::Elicitation { .. }))
            {
                Some(Entry::Elicitation {
                    step,
                    values,
                    error,
                    resolved,
                    ..
                }) => (
                    *step,
                    serde_json::Value::Object(values.clone()),
                    error.clone(),
                    *resolved,
                ),
                _ => panic!("no elicitation"),
            }
        })
    }

    /// Types into the dock's answer field, which a free-text step focuses
    /// on arrival.
    fn type_into_the_answer(cx: &mut VisualTestContext, text: &str) {
        arm_dock(cx);
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn each_step_starts_on_its_own_row(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("responses.jsonl");
        let (chat, cx) = claude_chat_answering_elicitations(cx, &log);
        ask_elicitation(&chat, cx, "form");

        // Blue is the second row; the count step must not inherit row 1.
        activate_dock_label(&chat, cx, "blue");
        arm_dock(cx);
        chat.read_with(&cx.cx, |chat, _| {
            let view = question_dock::question_view(&chat.entries).unwrap();
            assert_eq!(view.step, 1);
            assert_eq!(chat.question_dock.selected, 0);
            assert_eq!(view.rows[0].label(), "FreeText");
        });
        type_into_the_answer(cx, "2");

        let (step, values, error, resolved) = elicitation_state(&chat, cx);
        assert_eq!(
            (step, values, error, resolved),
            (2, serde_json::json!({"colour": "blue", "count": 2}), None, None),
            "Enter on the count step submitted the typed text, not Skip or Decline"
        );
        assert!(elicitation_answers(&log).is_empty());
    }

    #[gpui::test]
    async fn typed_answers_and_escape_reach_the_elicitation(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("responses.jsonl");
        let (chat, cx) = claude_chat_answering_elicitations(cx, &log);
        ask_elicitation(&chat, cx, "form");
        activate_dock_label(&chat, cx, "blue");
        type_into_the_answer(cx, "2");
        assert_eq!(elicitation_state(&chat, cx).1["count"], 2);

        // Esc inside the typed answer of the note step withdraws the whole form.
        arm_dock(cx);
        cx.simulate_input("x");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |_| !elicitation_answers(&log).is_empty());
        assert_eq!(
            elicitation_answers(&log),
            vec![serde_json::json!({"action": "cancel"})]
        );
        assert_eq!(elicitation_state(&chat, cx).3, Some("cancelled"));
    }

    #[gpui::test]
    async fn an_optional_step_can_be_skipped(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("responses.jsonl");
        let (chat, cx) = claude_chat_answering_elicitations(cx, &log);
        ask_elicitation(&chat, cx, "form");
        activate_dock_label(&chat, cx, "blue");
        for _ in 0..3 {
            activate_dock_label(&chat, cx, "Skip");
        }
        activate_dock_label(&chat, cx, "Accept");
        pump_chat_until(cx, &chat, |_| !elicitation_answers(&log).is_empty());
        assert_eq!(
            elicitation_answers(&log),
            vec![serde_json::json!({"action": "accept", "content": {"colour": "blue"}})]
        );
    }

    #[gpui::test]
    async fn a_rejected_value_keeps_the_step(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("responses.jsonl");
        let (chat, cx) = claude_chat_answering_elicitations(cx, &log);
        ask_elicitation(&chat, cx, "form");
        activate_dock_label(&chat, cx, "blue");
        type_into_the_answer(cx, "abc");

        let (step, _, error, resolved) = elicitation_state(&chat, cx);
        assert_eq!((step, resolved), (1, None));
        assert!(error.is_some_and(|error| error.contains("How many")));
        let_the_agent_answer(cx);
        assert!(elicitation_answers(&log).is_empty());
        refresh_frame(cx);
        assert!(chat.read_with(&cx.cx, |chat, _| {
            question_dock::question_view(&chat.entries).is_some_and(|view| view.step == 1)
        }));
    }

    #[gpui::test]
    async fn a_close_reaches_only_the_open_entry_of_its_kind(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        let mut old = question_dock::open_elicitation(
            1,
            sirio_chat::ElicitationPrompt::Form(Vec::new()),
        );
        if let Entry::Elicitation { resolved, .. } = &mut old {
            *resolved = Some("declined");
        }
        chat.update(cx, |chat, cx| {
            chat.push_entry(old);
            chat.push_entry(question_dock::open_permission(1, "/repo/a.rs", &["Allow"]));
            chat.handle_event(
                sirio_chat::ChatEvent::RequestClosed {
                    request_id: 1,
                    kind: sirio_chat::RequestKind::Elicitation,
                    reason: sirio_chat::CloseReason::Withdrawn,
                },
                cx,
            );
        });
        chat.read_with(&cx.cx, |chat, _| {
            assert!(
                matches!(&chat.entries[0], Entry::Elicitation { withdrawn: false, expired: false, resolved: Some("declined"), .. }),
                "a resolved elicitation is not closed again"
            );
            assert!(
                matches!(&chat.entries[1], Entry::Permission { expired: false, withdrawn: false, .. }),
                "an elicitation's close never reaches a permission"
            );
        });
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::RequestClosed {
                    request_id: 1,
                    kind: sirio_chat::RequestKind::Permission,
                    reason: sirio_chat::CloseReason::Withdrawn,
                },
                cx,
            );
        });
        chat.read_with(&cx.cx, |chat, _| {
            assert!(matches!(
                &chat.entries[0],
                Entry::Elicitation { withdrawn: false, expired: false, resolved: Some("declined"), .. }
            ));
            assert!(matches!(
                &chat.entries[1],
                Entry::Permission { expired: true, withdrawn: true, resolved: None, .. }
            ));
            assert_eq!(control_entry_row(&chat.entries[1])["status"], "withdrawn");
            assert!(chat.pending_question().is_none());
        });
    }

    // Ways a close or an answer can reach the wrong card:
    // - closing another request wipes the draft of the question the dock is on;
    // - after ids restart, an answer or Esc on a Plan approval rewrites an old,
    //   closed permission that shares its id and leaves the approval open.

    #[gpui::test]
    async fn closing_another_request_keeps_the_open_answers_draft(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(open_question_with_free_text(1));
            chat.push_entry(question_dock::open_elicitation(
                2,
                sirio_chat::ElicitationPrompt::Form(Vec::new()),
            ));
            cx.notify();
        });
        refresh_frame(cx);
        let field = cx.debug_bounds("question-answer-input").expect("the field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input("Bl");
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::RequestClosed {
                    request_id: 2,
                    kind: sirio_chat::RequestKind::Elicitation,
                    reason: sirio_chat::CloseReason::Withdrawn,
                },
                cx,
            );
        });
        cx.run_until_parked();
        cx.simulate_input("ue");
        chat.read_with(&cx.cx, |chat, _| {
            assert_eq!(chat.question_answer.draft, "Blue");
            assert_eq!(chat.question_answer.for_request, Some(1));
        });
    }

    fn plan_approval_beside_a_closed_permission() -> (Entry, Entry) {
        let mut old = question_dock::open_permission(1, "/repo/a.rs", &["Allow"]);
        if let Entry::Permission { resolved, .. } = &mut old {
            *resolved = Some("Old".into());
        }
        let plan = Entry::Plan {
            entries: Vec::new(),
            approval: Some(PlanApproval {
                request_id: 1,
                title: "Ready?".into(),
                options: question_dock::answer_options(&["Approve"]),
                resolved: None,
                expired: false,
                withdrawn: false,
            }),
        };
        (old, plan)
    }

    #[gpui::test]
    async fn a_dock_answer_reaches_the_plan_not_an_old_permission_with_its_id(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = offline_chat_view(cx);
        let (old, plan) = plan_approval_beside_a_closed_permission();
        chat.update(cx, |chat, cx| {
            chat.push_entry(old);
            chat.push_entry(plan);
            cx.notify();
        });
        arm_dock(cx);
        cx.update(|window, cx| chat.update(cx, |chat, cx| chat.activate_dock_row(0, window, cx)));
        chat.read_with(&cx.cx, |chat, _| {
            assert!(matches!(&chat.entries[0], Entry::Permission { resolved: Some(r), .. } if r == "Old"));
            assert!(matches!(
                &chat.entries[1],
                Entry::Plan { approval: Some(PlanApproval { resolved: Some(r), .. }), .. } if r == "Approve"
            ));
        });
    }

    #[gpui::test]
    async fn escape_reaches_the_plan_not_an_old_permission_with_its_id(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        let (old, plan) = plan_approval_beside_a_closed_permission();
        chat.update(cx, |chat, cx| {
            chat.push_entry(old);
            chat.push_entry(plan);
            cx.notify();
        });
        arm_dock(cx);
        cx.update(|window, cx| {
            chat.update(cx, |chat, cx| chat.dock_cancel(&DockCancel, window, cx))
        });
        chat.read_with(&cx.cx, |chat, _| {
            assert!(matches!(&chat.entries[0], Entry::Permission { expired: false, .. }));
            assert!(matches!(
                &chat.entries[1],
                Entry::Plan { approval: Some(PlanApproval { expired: true, .. }), .. }
            ));
        });
    }

    #[gpui::test]
    async fn a_withdrawn_elicitation_takes_no_answer(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("responses.jsonl");
        let (chat, cx) = claude_chat_answering_elicitations(cx, &log);
        ask_elicitation(&chat, cx, "withdraw");
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Elicitation { withdrawn: true, .. }))
        });
        arm_dock(cx);
        cx.update(|window, cx| {
            chat.update(cx, |chat, cx| {
                chat.activate_dock_row(0, window, cx);
                chat.respond_elicitation(1, sirio_chat::ElicitationAction::Decline, cx);
                chat.cancel_question(1, cx);
            });
        });
        let_the_agent_answer(cx);
        assert!(elicitation_answers(&log).is_empty(), "nothing is sent for a withdrawn request");
        chat.read_with(&cx.cx, |chat, _| {
            // The card itself takes nothing: the UI guard, not just the worker's.
            assert!(
                chat.entries.iter().any(|entry| matches!(
                    entry,
                    Entry::Elicitation { resolved: None, expired: false, withdrawn: true, .. }
                )),
                "a withdrawn card stays unresolved: {:?}",
                chat.entries
            );
            assert!(question_dock::question_view(&chat.entries).is_none());
            assert!(chat.pending_question().is_none());
            let row = control_entry_row(
                chat.entries
                    .iter()
                    .find(|entry| matches!(entry, Entry::Elicitation { .. }))
                    .unwrap(),
            );
            assert_eq!(row["status"], "withdrawn");
        });
    }

    #[gpui::test]
    async fn a_completion_before_any_answer_accepts_the_request(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("responses.jsonl");
        let (chat, cx) = claude_chat_answering_elicitations(cx, &log);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        focus_and_type(cx, "url early");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Elicitation { completed: true, .. }))
                && chat.has_completed_turn
        });
        assert_eq!(
            elicitation_answers(&log),
            vec![serde_json::json!({"action": "accept"})],
            "the CLI was told, once, what the user already did"
        );
        assert_eq!(cx.cx.opened_url(), None, "nothing was clicked");
        chat.read_with(&cx.cx, |chat, _| {
            let card = chat
                .entries
                .iter()
                .find(|entry| matches!(entry, Entry::Elicitation { .. }))
                .unwrap();
            assert_eq!(control_entry_row(card)["status"], "completed");
            assert!(matches!(card, Entry::Elicitation { resolved: Some("accepted"), .. }));
            assert!(chat.pending_question().is_none());
        });
    }

    // Ways a free-text step of a form can fail in a real chat:
    // - a digit typed into it is taken as a dock row shortcut (3 declines the
    //   whole form, 2 skips the field, 1 opens it and swallows the digit);
    // - an Enter meant for the step before submits an empty answer here and
    //   skips an optional field;
    // - a link completed after it was declined or cancelled reads "completed".

    fn two_optional_integer_fields() -> sirio_chat::ElicitationPrompt {
        let field = |name: &str| sirio_chat::ElicitationField {
            name: name.into(),
            title: name.into(),
            description: None,
            required: false,
            kind: sirio_chat::ElicitationFieldKind::Integer,
            default: None,
        };
        sirio_chat::ElicitationPrompt::Form(vec![field("a"), field("b")])
    }

    /// The reviewer's setup: an open two-step Integer form, drawn and armed.
    fn open_integer_form(cx: &mut TestAppContext) -> (Entity<Chat>, &mut VisualTestContext) {
        let (chat, cx) = offline_chat_view(cx);
        focus_composer(&chat, cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(question_dock::open_elicitation(1, two_optional_integer_fields()));
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);
        cx.executor().advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
        (chat, cx)
    }

    fn integer_form_state(
        chat: &Entity<Chat>,
        cx: &VisualTestContext,
    ) -> (usize, serde_json::Value, Option<&'static str>) {
        chat.read_with(&cx.cx, |chat, _| match &chat.entries[0] {
            Entry::Elicitation { step, values, resolved, .. } => {
                (*step, serde_json::Value::Object(values.clone()), *resolved)
            }
            _ => panic!("no elicitation"),
        })
    }

    #[gpui::test]
    async fn a_digit_typed_on_a_free_text_step_is_text_not_a_row_shortcut(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = open_integer_form(cx);
        cx.simulate_input("3");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let (step, values, resolved) = integer_form_state(&chat, cx);
        assert_eq!(values["a"], 3);
        assert_eq!(step, 1, "the first field is answered, the second is next");
        assert_eq!(resolved, None, "3 is not the Decline row");
    }

    #[gpui::test]
    async fn digits_typed_on_a_free_text_step_all_reach_the_field(cx: &mut TestAppContext) {
        let (chat, cx) = open_integer_form(cx);
        cx.simulate_input("12");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let (_, values, resolved) = integer_form_state(&chat, cx);
        assert_eq!(values["a"], 12);
        assert_eq!(resolved, None);
    }

    #[gpui::test]
    async fn an_enter_before_the_next_step_is_armed_does_not_skip_it(cx: &mut TestAppContext) {
        let (chat, cx) = open_integer_form(cx);
        cx.simulate_input("3");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        // The next step is drawn but its arming delay has not passed.
        refresh_frame(cx);
        refresh_frame(cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let (step, values, resolved) = integer_form_state(&chat, cx);
        assert_eq!(step, 1, "the second field was not skipped");
        assert!(values.get("b").is_none());
        assert_eq!(resolved, None);

        cx.executor().advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
        cx.simulate_input("7");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let (_, values, _) = integer_form_state(&chat, cx);
        assert_eq!(values["b"], 7, "once armed, the next field takes its text");
    }

    #[gpui::test]
    async fn a_form_arriving_mid_message_leaves_the_typed_text_out_of_the_answer(
        cx: &mut TestAppContext,
    ) {
        let dir = TempDir::new();
        let log = dir.0.join("responses.jsonl");
        let (chat, cx) = claude_chat_answering_elicitations(cx, &log);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        // The prompt is sent and the user goes on typing before the CLI's
        // form comes back: the composer holds focus and text on arrival.
        chat.update(cx, |chat, cx| {
            chat.set_composer_text("form", cx);
            chat.send(cx);
            chat.set_composer_text("half a message", cx);
        });
        cx.update(|window, cx| {
            let handle = chat.read(cx).composer_field.read(cx).focus_handle(cx);
            handle.focus(window, cx);
        });
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Elicitation { .. }))
        });
        arm_dock(cx);
        cx.simulate_input("1 more file");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let_the_agent_answer(cx);

        assert!(elicitation_answers(&log).is_empty(), "nothing reached the CLI");
        let (step, values, _, resolved) = elicitation_state(&chat, cx);
        assert_eq!((step, resolved), (0, None), "the form is still open on its first step");
        assert_eq!(values, serde_json::json!({}));
        chat.read_with(&cx.cx, |chat, _| {
            assert_eq!(chat.question_answer.draft, "");
        });
        assert!(!cx.update(|window, cx| chat.read(cx).question_answer.focus.is_focused(window)));
    }

    #[gpui::test]
    async fn escape_on_a_free_text_step_still_cancels_the_form(cx: &mut TestAppContext) {
        let (chat, cx) = open_integer_form(cx);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(integer_form_state(&chat, cx).2, Some("cancelled"));
    }

    #[gpui::test]
    async fn a_sirio_expiry_is_told_apart_from_a_turn_end(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(question_dock::open_elicitation(1, two_optional_integer_fields()));
            chat.push_entry(question_dock::open_elicitation(2, two_optional_integer_fields()));
            chat.handle_event(
                sirio_chat::ChatEvent::RequestClosed {
                    request_id: 1,
                    kind: sirio_chat::RequestKind::Elicitation,
                    reason: sirio_chat::CloseReason::Expired,
                },
                cx,
            );
            chat.expire_unanswered(WidgetAsks::Keep, cx);
        });
        chat.read_with(&cx.cx, |chat, _| {
            assert!(matches!(
                &chat.entries[0],
                Entry::Elicitation { expired: true, timed_out: true, .. }
            ));
            assert!(matches!(
                &chat.entries[1],
                Entry::Elicitation { expired: true, timed_out: false, .. }
            ));
            assert_eq!(control_entry_row(&chat.entries[0])["status"], "expired");
            assert_eq!(control_entry_row(&chat.entries[1])["status"], "expired");
        });
    }

    #[gpui::test]
    async fn the_composer_waits_for_an_answer_to_an_open_form(cx: &mut TestAppContext) {
        let (chat, cx) = open_integer_form(cx);
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.composer_placeholder()),
            "Waiting for your answer to elic…"
        );
    }

    #[gpui::test]
    async fn a_completion_does_not_rewrite_a_declined_link(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(question_dock::open_elicitation(
                2,
                sirio_chat::ElicitationPrompt::Url {
                    url: "https://example.com/a".into(),
                    elicitation_id: Some("el-2".into()),
                },
            ));
            chat.respond_elicitation(2, sirio_chat::ElicitationAction::Decline, cx);
            chat.handle_event(
                sirio_chat::ChatEvent::ElicitationCompleted {
                    server: "elic".into(),
                    elicitation_id: "el-2".into(),
                },
                cx,
            );
        });
        chat.read_with(&cx.cx, |chat, _| {
            assert!(matches!(
                &chat.entries[0],
                Entry::Elicitation { completed: false, resolved: Some("declined"), .. }
            ));
            assert_eq!(control_entry_row(&chat.entries[0])["status"], "declined");
        });
    }

    #[gpui::test]
    async fn a_completion_leaves_the_draft_of_an_earlier_question_alone(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = offline_chat_view(cx);
        let link = |request_id| {
            question_dock::open_elicitation(
                request_id,
                sirio_chat::ElicitationPrompt::Url {
                    url: "https://example.com/a".into(),
                    elicitation_id: Some("el-2".into()),
                },
            )
        };
        chat.update(cx, |chat, cx| {
            chat.push_entry(open_question_with_free_text(1));
            chat.push_entry(link(2));
            cx.notify();
        });
        refresh_frame(cx);
        let field = cx.debug_bounds("question-answer-input").expect("the field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input("Bl");
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::ElicitationCompleted {
                    server: "elic".into(),
                    elicitation_id: "el-2".into(),
                },
                cx,
            );
        });
        cx.run_until_parked();
        cx.simulate_input("ue");
        chat.read_with(&cx.cx, |chat, _| {
            assert_eq!(chat.question_answer.draft, "Blue");
            assert_eq!(chat.question_answer.for_request, Some(1));
            assert!(matches!(
                &chat.entries[1],
                Entry::Elicitation { completed: true, resolved: Some("accepted"), .. }
            ));
            assert_eq!(control_entry_row(&chat.entries[1])["status"], "completed");
            assert!(matches!(&chat.entries[0], Entry::Permission { resolved: None, .. }));
        });
    }

    #[gpui::test]
    async fn opening_a_link_accepts_without_content_and_completes(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("responses.jsonl");
        let (chat, cx) = claude_chat_answering_elicitations(cx, &log);
        ask_elicitation(&chat, cx, "url");
        assert_eq!(cx.cx.opened_url(), None, "nothing opens before the click");
        activate_dock_label(&chat, cx, "Open in browser");
        assert_eq!(cx.cx.opened_url().as_deref(), Some("https://example.com/auth?x=1"));
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Elicitation { completed: true, .. }))
        });
        assert_eq!(
            elicitation_answers(&log),
            vec![serde_json::json!({"action": "accept"})]
        );
        let row = chat.read_with(&cx.cx, |chat, _| {
            control_entry_row(
                chat.entries
                    .iter()
                    .find(|entry| matches!(entry, Entry::Elicitation { .. }))
                    .unwrap(),
            )
        });
        assert_eq!(row["status"], "completed");
    }

    /// The `effortLevel` of every settings change the fake CLI logged that
    /// names one, oldest first. Fast mode and the thinking display are other
    /// requests (or other keys), so they are not here.
    fn native_effort_requests(log: &Path) -> Vec<String> {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|request| request["subtype"] == "apply_flag_settings")
            .filter_map(|request| {
                request["settings"]
                    .get("effortLevel")
                    .map(|level| level.as_str().unwrap_or("null").to_string())
            })
            .collect()
    }

    /// A chat on Claude Code starts on High like every agent that starts
    /// there: the CLI is told `effortLevel: "high"` once, on the wire, and the
    /// chip settles on it.
    #[gpui::test]
    async fn a_native_claude_chat_starts_on_high(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("control.jsonl");
        let (chat, cx) = claude_chat_logging_controls(cx, "effort_ladder", &log);

        pump_chat_until(cx, &chat, |_| !native_effort_requests(&log).is_empty());
        let_the_agent_answer(cx);

        assert_eq!(
            native_effort_requests(&log),
            vec!["high".to_string()],
            "the CLI heard one request for High, and no second one after it answered"
        );
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("high"));
    }

    /// A CLI that refuses the level leaves the session where it was, so the
    /// chip goes back to what the session is on rather than naming a level it
    /// never took, and the chat does not ask again.
    #[gpui::test]
    async fn a_refused_native_effort_reverts_the_chip(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let log = dir.0.join("control.jsonl");
        let (chat, cx) = claude_chat_logging_controls(cx, "effort_refused", &log);

        // The chip reads High between the request and the refusal; Default
        // after it is the session's own level coming back.
        pump_chat_until(cx, &chat, |_| !native_effort_requests(&log).is_empty());
        pump_chat_until(cx, &chat, |chat| {
            chat.effort
                .as_ref()
                .is_some_and(|effort| effort.current_value.as_deref() == Some("default"))
        });
        let_the_agent_answer(cx);

        assert_eq!(
            native_effort_requests(&log),
            vec!["high".to_string()],
            "asked once, and left alone after the refusal"
        );
        assert_eq!(current_effort(&chat, cx).as_deref(), Some("default"));
        chat.read_with(&cx.cx, |chat, _| {
            assert!(chat.client.is_some(), "the refusal did not end the session");
            assert!(
                !chat
                    .entries
                    .iter()
                    .any(|entry| matches!(entry, Entry::Error { .. })),
                "the refusal is no error card: {:?}",
                chat.entries
            );
        });
    }

    /// A restored native chat whose stored session the CLI no longer has
    /// (#696): the dead id leaves the tab's row as soon as the refusal is
    /// known, before anything is typed, and once the fresh session's first
    /// turn names it, that id is the one handed on to be saved, so the next
    /// restart resumes it.
    #[gpui::test]
    async fn a_refused_native_resume_hands_on_the_fresh_sessions_id(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let path = dir.0.join("sessions.sqlite");
        restored_chat_database(&path, "sess-gone");
        let stored = || restored_chat_session_id(&path);
        assert_eq!(stored(), Some(Some("sess-gone".to_string())));

        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        cx.executor().allow_parking();
        let launch = sirio_chat::ClaudeLaunch::fixture(
            "python3",
            vec![CLAUDE_FIXTURE.to_string(), "refuse_resume".to_string()],
        )
        .resuming("sess-gone");
        let database_path = path.clone();
        let (chat, cx) = cx.add_window_view(|_, cx| {
            Chat::launch_with_command_and_persistence(
                LaunchSpec::Claude(launch),
                std::env::temp_dir(),
                database_path,
                "restored-chat".into(),
                "worktree".into(),
                cx,
            )
        });
        let handed_on = Rc::new(RefCell::new(Vec::new()));
        cx.update(|_, cx| {
            let handed_on = handed_on.clone();
            cx.subscribe(&chat, move |_, event: &ChatEvent, _| {
                if let ChatEvent::SessionIdentified(id) = event {
                    handed_on.borrow_mut().push(id.clone());
                }
            })
            .detach();
        });

        // Nothing typed: a quit from here must not keep the dead id.
        pump_chat_until(cx, &chat, |_| stored() == Some(None));

        chat.update(cx, |chat, cx| {
            chat.submit_turn("hello".into(), Vec::new(), Vec::new(), cx)
        });
        pump_chat_until(cx, &chat, |chat| chat.agent_session_id().is_some());
        // The fixture's CLI names its session itself, unlike the id Sirio
        // minted for the retry: the CLI's is the one a `--resume` needs.
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.agent_session_id()).as_deref(),
            Some("fixture-session-1")
        );
        assert_only_handed_on(&handed_on.borrow(), "fixture-session-1");
    }

    /// `expected` was handed on to be saved, and no other id was: a repeat
    /// of the same id is a second save of the same value, harmless.
    fn assert_only_handed_on(handed_on: &[String], expected: &str) {
        assert!(
            !handed_on.is_empty() && handed_on.iter().all(|id| id == expected),
            "expected only {expected:?} handed on, got {handed_on:?}"
        );
    }

    /// A database at `path` whose one chat tab, `restored-chat`, names
    /// `session_id` as the agent session to resume.
    fn restored_chat_database(path: &Path, session_id: &str) {
        database_with_tabs(
            path,
            &[sirio_persistence::TabRecord {
                id: "restored-chat".into(),
                worktree_id: "worktree".into(),
                title: "restored-chat".into(),
                kind: "chat".into(),
                agent_id: None,
                agent_session_id: Some(session_id.into()),
                order_idx: 0,
                is_active: true,
                last_event_at: None,
                closed_at: None,
            }],
        );
    }

    /// `restored-chat`'s row as read back, `None` only when the row cannot
    /// be read: a cleared id must not pass for a missing row.
    fn restored_chat_session_id(path: &Path) -> Option<Option<String>> {
        AppDatabase::open(path)
            .ok()
            .and_then(|db| db.tabs_of_worktree("worktree").ok())
            .and_then(|tabs| tabs.into_iter().find(|tab| tab.id == "restored-chat"))
            .map(|tab| tab.agent_session_id)
    }

    /// The rounds a wait on fixture launches gets: a launch is a python
    /// start-up, two after a refusal, on a machine that may be loaded.
    const SLOW_LAUNCH_ROUNDS: usize = 3000;

    /// The `--resume` of every process launched so far with
    /// `--fixture-launch-log=<log>`, in order, as the CLI heard it; `None`
    /// for a fresh session.
    fn launches_in(log: &Path) -> Vec<Option<String>> {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .map(|line| {
                let launch: serde_json::Value =
                    serde_json::from_str(line).expect("a launch line is JSON");
                launch["resume"].as_str().map(str::to_string)
            })
            .collect()
    }

    /// `restored-chat` reopened as a native Claude chat resuming `resume`,
    /// saving to the database at `path`, on the fixture CLI that knows only
    /// its own session (`refuse_unknown_resume`) and logs every launch to
    /// `launch_log`.
    fn open_restored_native_chat<'a>(
        cx: &'a mut TestAppContext,
        path: &Path,
        resume: &str,
        launch_log: &Path,
    ) -> (gpui::Entity<Chat>, &'a mut VisualTestContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        cx.executor().allow_parking();
        let launch = sirio_chat::ClaudeLaunch::fixture(
            "python3",
            vec![
                CLAUDE_FIXTURE.to_string(),
                "refuse_unknown_resume".to_string(),
                format!("--fixture-launch-log={}", launch_log.display()),
            ],
        )
        .resuming(resume);
        let database_path = path.to_path_buf();
        cx.add_window_view(|_, cx| {
            Chat::launch_with_command_and_persistence(
                LaunchSpec::Claude(launch),
                std::env::temp_dir(),
                database_path,
                "restored-chat".into(),
                "worktree".into(),
                cx,
            )
        })
    }

    /// The chat holds a client, and every process its launch made has
    /// started: the worker's fallback runs before the launch returns.
    fn connected(chat: &Chat) -> bool {
        chat.client.is_some() && !chat.connecting
    }

    /// The same refusal from a CLI that prints its `init` before answering
    /// the handshake: the fresh session has named itself before the chat
    /// is connected, and no turn will name it again, so that early id is
    /// the one kept and handed on.
    #[gpui::test]
    async fn a_refused_native_resume_named_at_startup_keeps_that_id(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        cx.executor().allow_parking();
        let launch = sirio_chat::ClaudeLaunch::fixture(
            "python3",
            vec![
                CLAUDE_FIXTURE.to_string(),
                "refuse_resume_early_init".to_string(),
            ],
        )
        .resuming("sess-gone");
        let (chat, cx) = cx.add_window_view(|_, cx| {
            Chat::new(Some(LaunchSpec::Claude(launch)), std::env::temp_dir(), cx)
        });
        let handed_on = Rc::new(RefCell::new(Vec::new()));
        cx.update(|_, cx| {
            let handed_on = handed_on.clone();
            cx.subscribe(&chat, move |_, event: &ChatEvent, _| {
                if let ChatEvent::SessionIdentified(id) = event {
                    handed_on.borrow_mut().push(id.clone());
                }
            })
            .detach();
        });
        // Connected only once the subscription is in place: this CLI names
        // its session before the chat is even ready.
        chat.update(cx, |chat, cx| chat.start_connection(cx));

        // The chat holds the id it was restored with until then: wait for
        // the session to name itself, not for any id.
        pump_chat_until(cx, &chat, |_| !handed_on.borrow().is_empty());
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.agent_session_id()).as_deref(),
            Some("fixture-session-1")
        );
        assert_only_handed_on(&handed_on.borrow(), "fixture-session-1");
    }

    /// Retry after a refused native resume continues the session the chat
    /// holds, never the dead id the tab was restored with: a fresh session
    /// while the one that replaced the dead id has not named itself, and
    /// that session once it has; a new conversation starts fresh. The
    /// fixture's CLI knows only its own session, so a retry of the dead id
    /// is refused all over again.
    #[gpui::test]
    async fn retry_after_a_refused_native_resume_continues_the_chats_session(
        cx: &mut TestAppContext,
    ) {
        let dir = TempDir::new();
        let path = dir.0.join("sessions.sqlite");
        restored_chat_database(&path, "sess-gone");
        let launch_log = dir.0.join("launches.jsonl");
        let (chat, cx) = open_restored_native_chat(cx, &path, "sess-gone", &launch_log);

        // The refusal reached the chat, and the fresh session has not named
        // itself: Retry has no session to continue.
        pump_chat_until_within(cx, &chat, SLOW_LAUNCH_ROUNDS, |_| {
            restored_chat_session_id(&path) == Some(None)
        });
        chat.update(cx, |chat, cx| chat.start_connection(cx));
        pump_chat_until_within(cx, &chat, SLOW_LAUNCH_ROUNDS, connected);

        // A turn names the session; Retry continues it.
        chat.update(cx, |chat, cx| {
            chat.submit_turn("hello".into(), Vec::new(), Vec::new(), cx)
        });
        pump_chat_until_within(cx, &chat, SLOW_LAUNCH_ROUNDS, |chat| {
            chat.agent_session_id().is_some() && !chat.streaming
        });
        chat.update(cx, |chat, cx| chat.start_connection(cx));
        pump_chat_until_within(cx, &chat, SLOW_LAUNCH_ROUNDS, connected);

        // A new conversation continues nothing.
        chat.update(cx, |chat, cx| chat.new_conversation(cx));
        pump_chat_until_within(cx, &chat, SLOW_LAUNCH_ROUNDS, connected);

        assert_eq!(
            launches_in(&launch_log),
            vec![
                Some("sess-gone".to_string()),
                None,
                None,
                Some("fixture-session-1".to_string()),
                None,
            ],
            "the restore, its fallback, one launch per Retry, then the new conversation"
        );
    }

    /// A restored native chat whose resume is accepted holds the session it
    /// was restored with before any turn names it, which is what the tab
    /// strip's save reads, so an unused tab keeps it for the next restart.
    /// A new conversation drops it from the chat and the tab's row at once:
    /// a quit before the new session names itself must not resume the old
    /// one under an empty transcript.
    #[gpui::test]
    async fn a_restored_native_chat_holds_its_session_until_a_new_conversation(
        cx: &mut TestAppContext,
    ) {
        let dir = TempDir::new();
        let path = dir.0.join("sessions.sqlite");
        restored_chat_database(&path, "fixture-session-1");
        let launch_log = dir.0.join("launches.jsonl");
        let (chat, cx) = open_restored_native_chat(cx, &path, "fixture-session-1", &launch_log);
        pump_chat_until_within(cx, &chat, SLOW_LAUNCH_ROUNDS, connected);
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.agent_session_id()).as_deref(),
            Some("fixture-session-1"),
            "nothing typed, the resume accepted: the session is still the tab's"
        );

        chat.update(cx, |chat, cx| chat.new_conversation(cx));
        pump_chat_until_within(cx, &chat, SLOW_LAUNCH_ROUNDS, connected);
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.agent_session_id()),
            None,
            "the new conversation's session has not named itself"
        );
        assert_eq!(
            restored_chat_session_id(&path),
            Some(None),
            "the tab's row no longer offers the old session"
        );
        assert_eq!(
            launches_in(&launch_log),
            vec![Some("fixture-session-1".to_string()), None],
            "the restore resumed, the new conversation did not"
        );
    }

    /// New conversation while the restored chat is still connecting: the
    /// launch in flight belongs to the conversation being dropped, so the
    /// chat ends up on a fresh process rather than on the session that
    /// launch was resuming. The fixture's `echo_argv` CLI reports its argv
    /// as its version, before the handshake is answered. The test scheduler
    /// runs the launch on this thread, so it cannot land between the two
    /// calls: this proves the relaunch happens and resumes nothing, not that
    /// a launch already finished in the background is discarded.
    #[gpui::test]
    async fn a_new_conversation_while_connecting_starts_fresh(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        cx.executor().allow_parking();
        let launch = sirio_chat::ClaudeLaunch::fixture(
            "python3",
            vec![CLAUDE_FIXTURE.to_string(), "echo_argv".to_string()],
        )
        .resuming("fixture-session-1");
        let (chat, cx) = cx.add_window_view(|_, cx| {
            Chat::new(Some(LaunchSpec::Claude(launch)), std::env::temp_dir(), cx)
        });
        chat.update(cx, |chat, cx| {
            chat.start_connection(cx);
            assert!(chat.connecting, "the restore's launch has not landed");
            chat.new_conversation(cx);
        });

        let argv = |chat: &Chat| match &chat.client {
            Some(ChatClient::Claude(client)) => client.claude_version(),
            _ => None,
        };
        pump_chat_until_within(cx, &chat, SLOW_LAUNCH_ROUNDS, |chat| {
            connected(chat) && argv(chat).is_some()
        });
        let argv = chat.read_with(&cx.cx, |chat, _| argv(chat)).unwrap_or_default();
        assert!(
            !argv.split(' ').any(|arg| arg == "--resume"),
            "the new conversation runs on a process that resumes nothing: {argv}"
        );
    }

    /// A refused rename retires the verb for that connection only: the wanted
    /// title is sent again on the next one (a new conversation here), which
    /// clears the retirement, and the repeated refusal retires it again. No
    /// state-only verb starts a new connection, so the E2E cannot reach this.
    #[gpui::test]
    async fn a_new_connection_sends_the_wanted_title_again_after_a_refusal(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        cx.executor().allow_parking();
        let dir = TempDir::new();
        let control_log = dir.0.join("control.jsonl");
        let launch = sirio_chat::ClaudeLaunch::fixture(
            "python3",
            vec![
                CLAUDE_FIXTURE.to_string(),
                "normal".to_string(),
                "--fixture-rename-error=Unknown control request subtype: rename_session"
                    .to_string(),
                format!("--fixture-control-log={}", control_log.display()),
            ],
        );
        let (chat, cx) = cx.add_window_view(|_, cx| {
            Chat::new(Some(LaunchSpec::Claude(launch)), std::env::temp_dir(), cx)
        });
        let renames = || {
            std::fs::read_to_string(&control_log)
                .unwrap_or_default()
                .lines()
                .filter(|line| line.contains("\"rename_session\""))
                .count()
        };
        let state = |chat: &Chat| chat.agent_title_json();
        chat.update(cx, |chat, cx| chat.start_connection(cx));
        pump_chat_until_within(cx, &chat, SLOW_LAUNCH_ROUNDS, connected);

        chat.update(cx, |chat, cx| chat.rename_agent_session("Second name".into(), cx));
        pump_chat_until(cx, &chat, |chat| state(chat).contains("\"retired\""));
        assert_eq!(renames(), 1);

        chat.update(cx, |chat, cx| chat.new_conversation(cx));
        pump_chat_until_within(cx, &chat, SLOW_LAUNCH_ROUNDS, |chat| {
            connected(chat) && state(chat).contains("\"retired\"") && renames() == 2
        });
        assert!(
            std::fs::read_to_string(&control_log)
                .unwrap_or_default()
                .lines()
                .filter(|line| line.contains("\"rename_session\""))
                .all(|line| line.contains("\"title\":\"Second name\"")),
            "both requests carry the wanted title"
        );
    }

    /// A structured question is named by its own header, not by the asking
    /// tool (the native transport's title for every question is the
    /// constant `Question`), and its options keep their descriptions; a
    /// plain permission keeps the tool's title and is not a question.
    #[gpui::test]
    async fn a_question_is_ingested_with_its_header_and_descriptions(cx: &mut TestAppContext) {
        let chat = chat_with_transport(
            LaunchSpec::Claude(sirio_chat::ClaudeLaunch::new("claude")),
            cx,
        );
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::PermissionRequest {
                    request_id: 7,
                    session_id: "session".into(),
                    title: "Question".into(),
                    options: vec![sirio_chat::PermissionOption {
                        id: "Docked".into(),
                        name: "Docked".into(),
                        kind: "AllowOnce".into(),
                        description: Some("Sits above the composer".into()),
                    }],
                    question: Some(sirio_chat::PermissionQuestion {
                        header: "Approach".into(),
                        prompt: "Which layout should the panel use?".into(),
                        text_input: Some(sirio_chat::PermissionTextInput {
                            placeholder: None,
                            prefill: None,
                        }),
                    }),
                    detail: None,
                },
                cx,
            );
            chat.handle_event(
                sirio_chat::ChatEvent::PermissionRequest {
                    request_id: 8,
                    session_id: "session".into(),
                    title: "/repo/src/main.rs".into(),
                    options: vec![sirio_chat::PermissionOption {
                        id: "allow_once".into(),
                        name: "Allow".into(),
                        kind: "AllowOnce".into(),
                        description: None,
                    }],
                    question: None,
                    detail: None,
                },
                cx,
            );
        });
        chat.read_with(cx, |chat, _| {
            let Some(Entry::Permission {
                title,
                prompt,
                options,
                text_input,
                is_question,
                ..
            }) = chat.entries.first()
            else {
                panic!("the question is recorded: {:?}", chat.entries);
            };
            assert_eq!(title, "Approach");
            assert_eq!(prompt, "Which layout should the panel use?");
            assert!(*is_question);
            assert_eq!(
                options[0].description.as_deref(),
                Some("Sits above the composer")
            );
            assert!(text_input.is_some());

            let Some(Entry::Permission {
                title, is_question, ..
            }) = chat.entries.get(1)
            else {
                panic!("the permission is recorded: {:?}", chat.entries);
            };
            assert_eq!(title, "/repo/src/main.rs");
            assert!(!*is_question);
        });
    }

    /// Pi sends the question itself as the title: the dock draws all of it,
    /// wrapped inside its frame, where the old bar cut it to one line.
    #[gpui::test]
    async fn a_long_question_is_drawn_whole_inside_the_dock(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(Entry::Permission {
                request_id: 1,
                title: "[Scope punto 1] Clic su una worktree B mentre la worktree A ha \
                        harness/agenti in esecuzione: oggi il centro NON cambia (gate di \
                        sicurezza). Cosa vuoi che succeda? Ripeto per sicurezza: cosa vuoi \
                        che succeda quando clicchi su una worktree diversa?"
                    .into(),
                prompt: String::new(),
                options: question_dock::answer_options(&["Switch", "Stay"]),
                text_input: None,
                is_question: true,
                resolved: None,
                expired: false,
                dismissed: false,
                withdrawn: false,
                detail: None,
            });
            cx.notify();
        });
        refresh_frame(cx);

        let dock = cx.debug_bounds("question-dock").expect("the dock is drawn");
        let caption = cx
            .debug_bounds("question-dock-caption")
            .expect("the dock names the kind of question");
        let body = cx
            .debug_bounds("question-dock-body")
            .expect("the dock draws the question");
        assert!(
            body.right() <= dock.right(),
            "the question stays inside the dock: {body:?} vs {dock:?}"
        );
        assert!(
            body.size.height > caption.size.height * 1.5,
            "the whole question wraps onto several lines instead of being cut \
             to one: body {body:?} caption {caption:?}"
        );
    }

    /// ACP labels can be long ("Yes, and do not ask again for this
    /// session"): listed one per row, each still ends inside the dock.
    #[gpui::test]
    async fn long_permission_option_labels_stay_inside_the_dock(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            let mut options = question_dock::answer_options(&[
                "Yes, allow this time only and remember my choice for later",
                "Yes, and do not ask again for this session or any future one",
                "No, never allow this tool call to modify anything in this directory",
            ]);
            options[2].id = "deny".into();
            options[2].is_rejection = true;
            chat.push_entry(Entry::Permission {
                request_id: 1,
                title: "Permission requested".into(),
                prompt: "The agent wants to edit files in the repository.".into(),
                options,
                text_input: None,
                is_question: false,
                resolved: None,
                expired: false,
                dismissed: false,
                withdrawn: false,
                detail: None,
            });
            cx.notify();
        });
        refresh_frame(cx);

        let dock = cx.debug_bounds("question-dock").expect("the dock is drawn");
        let last = cx
            .debug_bounds("permission-option-deny")
            .expect("the last answer is drawn");
        assert!(
            last.right() <= dock.right() && last.bottom() <= dock.bottom(),
            "the last answer overflows the dock: {last:?} vs {dock:?}"
        );
    }

    /// Review focus: a forty-line command must not push the composer off
    /// the pane — the body stops at its cap and scrolls.
    #[gpui::test]
    async fn a_long_command_scrolls_inside_the_dock_instead_of_growing_it(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        let command = (0..40)
            .map(|line| format!("echo line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        chat.update(cx, |chat, cx| {
            chat.push_entry(question_dock::open_permission(
                1,
                &command,
                &["Allow", "Reject"],
            ));
            cx.notify();
        });
        refresh_frame(cx);

        let dock = cx.debug_bounds("question-dock").expect("the dock is drawn");
        let body = cx
            .debug_bounds("question-dock-body")
            .expect("the command is drawn");
        let composer = cx
            .debug_bounds("composer")
            .expect("the composer is still drawn");
        assert!(
            body.size.height <= px(question_dock::DOCK_BODY_MAX_HEIGHT + 0.5),
            "the body is capped: {body:?}"
        );
        assert!(
            composer.top() >= dock.bottom(),
            "the composer sits below the dock, on screen: {composer:?} vs {dock:?}"
        );
    }

    /// A blocked digit neither answers the question nor moves the selection.
    #[gpui::test]
    async fn a_digit_blocked_by_arming_does_not_move_the_selection(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        focus_composer(&chat, cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(question_dock::open_permission(
                1,
                "/repo/a.rs",
                &["Allow", "Always", "Reject"],
            ));
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);

        cx.simulate_keystrokes("2");
        cx.run_until_parked();
        chat.read_with(&cx.cx, |chat, _| {
            assert!(matches!(
                chat.entries.first(),
                Some(Entry::Permission { resolved: None, .. })
            ));
            assert_eq!(chat.question_dock.selected, 0);
        });

        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(chat.read_with(&cx.cx, |chat, _| matches!(
            chat.entries.first(),
            Some(Entry::Permission { resolved: Some(choice), .. }) if choice == "Allow"
        )));
    }

    /// A permission the CLI would rather have refused (`default_to_no`) starts
    /// on its rejection, and a digit key, which answers without looking, picks nothing.
    #[gpui::test]
    async fn a_digit_does_not_answer_a_default_to_no_card(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        focus_composer(&chat, cx);
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::PermissionRequest {
                    request_id: 7,
                    session_id: "s".into(),
                    title: "rm -rf build".into(),
                    options: ["allow_once", "reject_once"]
                        .map(|id| sirio_chat::PermissionOption {
                            id: id.into(),
                            name: if id == "allow_once" { "Allow" } else { "Reject" }.into(),
                            kind: if id == "allow_once" { "AllowOnce" } else { "RejectOnce" }
                                .into(),
                            description: None,
                        })
                        .to_vec(),
                    question: None,
                    detail: Some(sirio_chat::PermissionDetail {
                        default_to_no: true,
                        ..Default::default()
                    }),
                },
                cx,
            );
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);
        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();

        cx.simulate_keystrokes("1");
        cx.run_until_parked();
        chat.read_with(&cx.cx, |chat, _| {
            assert!(
                matches!(chat.entries.first(), Some(Entry::Permission { resolved: None, .. })),
                "a digit answered a default-to-no card"
            );
        });

        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        chat.read_with(&cx.cx, |chat, _| {
            assert!(
                matches!(
                    chat.entries.first(),
                    Some(Entry::Permission { resolved: Some(choice), .. }) if choice == "Reject"
                ),
                "Enter did not answer with the rejection"
            );
        });
    }

    /// A queued question cannot be answered until a frame draws that request.
    #[gpui::test]
    async fn a_queued_question_is_not_armed_before_it_is_drawn(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(question_dock::open_permission(
                1,
                "/repo/a.rs",
                &["Allow", "Reject"],
            ));
            chat.push_entry(question_dock::open_permission(
                2,
                "/repo/b.rs",
                &["Allow", "Reject"],
            ));
            cx.notify();
        });
        refresh_frame(cx);
        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.update(|window, cx| {
            chat.update(cx, |chat, cx| {
                chat.activate_dock_row(0, window, cx);
                chat.activate_dock_row(0, window, cx);
            });
        });
        chat.read_with(&cx.cx, |chat, _| {
            assert!(matches!(
                chat.entries.iter().find(|entry| {
                    matches!(entry, Entry::Permission { request_id: 1, .. })
                }),
                Some(Entry::Permission { resolved: Some(choice), .. }) if choice == "Allow"
            ));
            assert!(matches!(
                chat.entries
                    .iter()
                    .find(|entry| { matches!(entry, Entry::Permission { request_id: 2, .. }) }),
                Some(Entry::Permission { resolved: None, .. })
            ));
            assert_eq!(
                question_dock::question_view(&chat.entries)
                    .unwrap()
                    .request_id,
                2
            );
        });

        refresh_frame(cx);
        refresh_frame(cx);
        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
        cx.update(|window, cx| chat.update(cx, |chat, cx| chat.activate_dock_row(0, window, cx)));
        assert!(chat.read_with(&cx.cx, |chat, _| matches!(
            chat.entries.iter().find(|entry| {
                matches!(entry, Entry::Permission { request_id: 2, .. })
            }),
            Some(Entry::Permission { resolved: Some(choice), .. }) if choice == "Allow"
        )));
    }

    /// A key already in flight cannot answer before the user has seen the dock.
    #[gpui::test]
    async fn an_answer_given_before_the_dock_is_armed_is_ignored(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        focus_composer(&chat, cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(question_dock::open_permission(
                1,
                "/repo/a.rs",
                &["Allow", "Reject"],
            ));
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);

        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(chat.read_with(&cx.cx, |chat, _| matches!(
            chat.entries.first(),
            Some(Entry::Permission { resolved: None, .. })
        )));

        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(chat.read_with(&cx.cx, |chat, _| matches!(
            chat.entries.first(),
            Some(Entry::Permission { resolved: Some(choice), .. }) if choice == "Allow"
        )));
    }

    /// A question asked while the user is in this chat takes the keyboard.
    #[gpui::test]
    async fn the_dock_takes_the_keyboard_from_the_composer(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        focus_composer(&chat, cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(question_dock::open_permission(
                1,
                "/repo/a.rs",
                &["Allow", "Reject"],
            ));
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);
        assert!(dock_is_focused(&chat, cx), "the dock holds the keyboard");
    }

    /// It never takes the keyboard from somewhere else — a terminal in
    /// another pane the user is typing into.
    #[gpui::test]
    async fn the_dock_leaves_the_keyboard_alone_outside_the_chat(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        cx.update(|window, cx| window.blur(cx));
        chat.update(cx, |chat, cx| {
            chat.push_entry(question_dock::open_permission(
                1,
                "/repo/a.rs",
                &["Allow", "Reject"],
            ));
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("question-dock").is_some(),
            "the dock is drawn all the same"
        );
        assert!(
            !dock_is_focused(&chat, cx),
            "but it does not take the keyboard"
        );
    }

    /// Down then Enter answers with the second option, end to end, and the
    /// keyboard goes back to the composer.
    #[gpui::test]
    async fn arrows_and_enter_answer_from_the_dock(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["permission"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        focus_and_type(cx, "may I?");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Permission { resolved: None, .. }))
        });
        refresh_frame(cx);
        refresh_frame(cx);
        assert!(
            dock_is_focused(&chat, cx),
            "the question takes the keyboard"
        );

        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(entry, Entry::Permission { resolved: Some(choice), .. } if choice == "Deny once")
            }) && chat.has_completed_turn
        });
        refresh_frame(cx);
        refresh_frame(cx);
        assert!(
            composer_is_focused(&chat, cx),
            "with the question answered the keyboard goes back to the composer"
        );
    }

    /// A digit answers with its row, end to end.
    #[gpui::test]
    async fn a_digit_answers_its_row(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["question-options"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        focus_and_type(cx, "which color?");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Permission { resolved: None, .. }))
        });
        refresh_frame(cx);
        refresh_frame(cx);

        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
        cx.simulate_keystrokes("2");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(entry, Entry::Assistant { text, .. } if text.contains("You picked: green"))
            })
        });
    }

    /// Escape in the dock withdraws the question — not the turn.
    #[gpui::test]
    async fn escape_in_the_dock_withdraws_the_question(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["question-options"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        focus_and_type(cx, "which color?");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Permission { resolved: None, .. }))
        });
        refresh_frame(cx);
        refresh_frame(cx);
        assert!(dock_is_focused(&chat, cx));

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Permission {
                        resolved: None,
                        expired: true,
                        ..
                    }
                )
            }) && chat.has_completed_turn
        });
    }

    /// Choosing a listed answer discards any typed draft owned by that request.
    #[gpui::test]
    async fn choosing_an_option_clears_the_typed_answer(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(open_question_with_free_text(1));
            cx.notify();
        });
        refresh_frame(cx);
        let field = cx
            .debug_bounds("question-answer-input")
            .expect("the answer field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input("Bl");
        cx.run_until_parked();

        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
        let blue = cx
            .debug_bounds("permission-option-blue")
            .expect("the Blue answer is drawn");
        cx.simulate_click(blue.center(), Modifiers::none());
        cx.run_until_parked();

        chat.read_with(&cx.cx, |chat, _| {
            assert!(matches!(
                chat.entries.first(),
                Some(Entry::Permission { resolved: Some(choice), .. }) if choice == "Blue"
            ));
            assert!(chat.question_answer.draft.is_empty());
            assert_eq!(chat.question_answer.for_request, None);
        });
    }

    /// Backspace removes the last character from the typed answer.
    #[gpui::test]
    async fn backspace_edits_the_typed_answer(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(open_question_with_free_text(1));
            cx.notify();
        });
        refresh_frame(cx);
        let field = cx
            .debug_bounds("question-answer-input")
            .expect("the answer field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input("Blux");
        cx.simulate_keystrokes("backspace");
        cx.simulate_input("e");
        cx.run_until_parked();

        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.question_answer.draft.clone()),
            "Blue"
        );
    }

    /// Review focus: a digit typed into the free-text answer is text.
    #[gpui::test]
    async fn a_digit_typed_in_the_answer_field_is_text_not_a_choice(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(open_question_with_free_text(1));
            cx.notify();
        });
        refresh_frame(cx);
        let field = cx
            .debug_bounds("question-answer-input")
            .expect("the answer field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input("2");
        cx.run_until_parked();
        chat.read_with(&*cx, |chat, _| {
            assert_eq!(chat.question_answer.draft, "2");
            assert!(matches!(
                chat.entries.first(),
                Some(Entry::Permission { resolved: None, .. })
            ));
        });
    }

    /// Up from the typed answer goes back to the last listed answer.
    #[gpui::test]
    async fn up_from_the_answer_field_returns_to_the_listed_answers(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        focus_composer(&chat, cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(open_question_with_free_text(1));
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);
        cx.simulate_keystrokes("3");
        cx.run_until_parked();
        assert!(
            cx.update(|window, cx| chat.read(cx).question_answer.focus.is_focused(window)),
            "the third row is the typed answer"
        );

        cx.simulate_keystrokes("up");
        cx.run_until_parked();
        refresh_frame(cx);
        assert!(dock_is_focused(&chat, cx));
        assert_eq!(
            chat.read_with(&*cx, |chat, _| chat.question_dock.selected),
            1
        );
    }

    /// Review focus: two questions open at once — the second follows the
    /// first in the dock, on its first row, with the keyboard kept.
    #[gpui::test]
    async fn a_second_question_follows_the_first_with_the_keyboard(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        focus_composer(&chat, cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(question_dock::open_permission(
                1,
                "/repo/a.rs",
                &["Allow", "Reject"],
            ));
            chat.push_entry(question_dock::open_permission(
                2,
                "/repo/b.rs",
                &["Allow", "Reject"],
            ));
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);
        cx.executor()
            .advance_clock(question_dock::DOCK_ARMING_DELAY);
        cx.run_until_parked();
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        refresh_frame(cx);
        refresh_frame(cx);
        chat.read_with(&*cx, |chat, _| {
            assert_eq!(
                question_dock::question_view(&chat.entries).map(|view| view.request_id),
                Some(2)
            );
            assert_eq!(
                chat.question_dock.selected, 0,
                "a new question starts on row 1"
            );
        });
        assert!(dock_is_focused(&chat, cx), "the keyboard stays on the dock");
    }

    /// Review focus: the pointer moving onto a row selects it, so only one
    /// row is ever lit.
    #[gpui::test]
    async fn moving_the_pointer_onto_a_row_selects_it(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(question_dock::open_permission(
                1,
                "/repo/a.rs",
                &["Allow", "Always", "Reject"],
            ));
            cx.notify();
        });
        refresh_frame(cx);
        let reject = cx
            .debug_bounds("permission-option-reject")
            .expect("the third answer is drawn");
        cx.simulate_mouse_move(reject.center(), None, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            chat.read_with(&*cx, |chat, _| chat.question_dock.selected),
            2
        );
    }

    /// Review focus: a question closed from outside the dock (the turn
    /// ended) hands the keyboard back to the composer.
    #[gpui::test]
    async fn a_question_closed_elsewhere_hands_the_keyboard_back(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        focus_composer(&chat, cx);
        chat.update(cx, |chat, cx| {
            chat.push_entry(question_dock::open_permission(
                1,
                "/repo/a.rs",
                &["Allow", "Reject"],
            ));
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);
        assert!(dock_is_focused(&chat, cx));

        chat.update(cx, |chat, cx| {
            chat.expire_unanswered(WidgetAsks::Keep, cx);
            cx.notify();
        });
        refresh_frame(cx);
        refresh_frame(cx);
        assert!(cx.debug_bounds("question-dock").is_none());
        assert!(composer_is_focused(&chat, cx));
    }

    /// The edit-summary row's path is external text too: `flex_1` alone
    /// leaves the row at the path's min-content width and pushes Revert
    /// past the card's border.
    #[gpui::test]
    async fn a_long_edit_summary_path_does_not_push_revert_out_of_the_card(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let long_path = format!("src/{}/edited.rs", "deeply-nested-segment/".repeat(20));
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.push_entry(Entry::ToolCall {
                id: "edit-long-path".into(),
                title: "Edit file".into(),
                status: "Completed".into(),
                kind: "Edit".into(),
                content: vec![ToolCallContentInfo::Diff(ToolCallDiff {
                    path: PathBuf::from(long_path),
                    old_text: Some("old\n".into()),
                    new_text: "new\n".into(),
                })],
                locations: vec![],
                raw_input: None,
                raw_output: None,
                expanded: true,
                duration_ms: None,
            });
            chat
        });
        refresh_frame(cx);

        let card = cx
            .debug_bounds("edit-summary-0")
            .expect("the edit summary card is drawn");
        let revert = cx
            .debug_bounds("edit-summary-revert-0-0")
            .expect("the card carries its Revert control");
        assert!(
            revert.right() <= card.right(),
            "Revert overflows the edit summary card: \
             revert right {} vs card right {}",
            revert.right(),
            card.right(),
        );
    }

    /// A chat-history row's title is external text and the menu is only
    /// 260px wide: `flex_1` without `min_w_0` grows the row to the title's
    /// min-content and pushes Delete past the row's border.
    #[gpui::test]
    async fn a_long_chat_history_title_does_not_push_delete_out_of_the_row(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let long_title = "LongSessionTitle".repeat(20);
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.history_open = true;
            chat.history_sessions = vec![ChatSessionSummary {
                tab_id: "long-title-chat".into(),
                title: long_title,
                agent_id: None,
                turn_count: 1,
                last_activity: 0,
            }];
            chat
        });
        refresh_frame(cx);
        refresh_frame(cx);

        let row = cx
            .debug_bounds("chat-history-row-long-title-chat")
            .expect("the chat history row is drawn");
        let delete = cx
            .debug_bounds("chat-history-delete-long-title-chat")
            .expect("the row carries its Delete control");
        assert!(
            delete.right() <= row.right(),
            "Delete overflows the chat history row: \
             delete right {} vs row right {}",
            delete.right(),
            row.right(),
        );
    }

    #[gpui::test]
    async fn context_ring_shows_reported_usage_and_escape_dismisses_popover(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            );
            configure_test_chat(&mut chat);
            chat
        });
        cx.update(|window, _| window.refresh());

        let ring = cx
            .debug_bounds("context-ring")
            .expect("context ring is rendered");
        assert!(cx.debug_bounds("context-ring-progress").is_some());
        cx.simulate_click(ring.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("context-popover").is_some());
        assert!(cx.debug_bounds("context-usage-25-of-100").is_some());
        let context_focus = chat.read_with(cx, |chat, _| chat.context_popover_focus.clone());
        let context_focus_is_active = cx.update(|window, app| {
            window
                .focused(app)
                .is_some_and(|focused| focused == context_focus)
        });
        assert!(context_focus_is_active, "context popover owns focus");
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.simulate_next_frame(cx);
        });
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("context-popover").is_none());

        cx.simulate_click(ring.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("context-popover").is_some());
        cx.simulate_click(point(px(10.0), px(10.0)), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("context-popover").is_none());
    }

    /// F-CHAT-18: `TokenUsageBreakdown` (the wire event carrying
    /// PromptResponse.usage) merges into whatever `ContextUsage` is
    /// already known -- the breakdown rows appear without disturbing the
    /// used/size percent that arrived over the separate `UsageUpdate`
    /// event, and stay absent for an agent that never reports it.
    #[gpui::test]
    async fn context_popover_shows_token_breakdown_when_the_agent_reports_it(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            );
            configure_test_chat(&mut chat);
            chat
        });
        cx.update(|window, _| window.refresh());

        let ring = cx
            .debug_bounds("context-ring")
            .expect("context ring is rendered");
        cx.simulate_click(ring.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("context-usage-breakdown").is_none(),
            "no breakdown rows before the agent ever reports token usage"
        );

        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::TokenUsageBreakdown {
                    input_tokens: 40,
                    output_tokens: 12,
                    cached_read_tokens: Some(8),
                },
                cx,
            );
        });
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        assert!(cx.debug_bounds("context-usage-breakdown").is_some());
        assert!(
            cx.debug_bounds("context-usage-25-of-100").is_some(),
            "the used/size percent from the earlier UsageUpdate survives the merge"
        );
    }

    /// A status-only `ToolCallUpdated` (the common case — a spinner or
    /// status flip with no new content) must not blank out the detail an
    /// earlier update already attached.
    #[gpui::test]
    async fn tool_call_update_merges_widened_fields_and_preserves_the_rest(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.push_entry(Entry::ToolCall {
                id: "tool-1".into(),
                title: "Edit file".into(),
                status: "InProgress".into(),
                kind: "Edit".into(),
                content: vec![ToolCallContentInfo::Text("partial output".into())],
                locations: vec![],
                raw_input: None,
                raw_output: None,
                expanded: false,
                duration_ms: None,
            });
            chat
        });
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::ToolCallUpdated {
                    id: "tool-1".into(),
                    title: None,
                    status: Some("Completed".into()),
                    kind: None,
                    content: None,
                    locations: None,
                    raw_input: None,
                    raw_output: None,
                },
                cx,
            );
        });
        chat.read_with(cx, |chat, _| match chat.entries.last() {
            Some(Entry::ToolCall {
                title,
                status,
                kind,
                content,
                ..
            }) => {
                assert_eq!(
                    title, "Edit file",
                    "an unset update field keeps the old value"
                );
                assert_eq!(status, "Completed");
                assert_eq!(kind, "Edit");
                assert_eq!(
                    content,
                    &vec![ToolCallContentInfo::Text("partial output".into())],
                    "a status-only update must not blank out earlier content"
                );
            }
            other => panic!("expected the patched ToolCall entry, got {other:?}"),
        });
    }

    #[gpui::test]
    async fn tool_call_starts_collapsed_and_toggles_on_click(cx: &mut TestAppContext) {
        // F-CHAT-23: a tool call's detail (kind, content, locations) is
        // hidden until the reader clicks it open, same control as F-CHAT-21.
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.push_entry(Entry::ToolCall {
                id: "tool-1".into(),
                title: "Edit file".into(),
                status: "Completed".into(),
                kind: "Edit".into(),
                content: vec![ToolCallContentInfo::Text("the tool's output".into())],
                locations: vec![],
                raw_input: None,
                raw_output: None,
                expanded: false,
                duration_ms: None,
            });
            chat
        });
        cx.update(|window, _| window.refresh());

        fn is_expanded(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> bool {
            chat.read_with(cx, |chat, _| {
                matches!(chat.entries.last(), Some(Entry::ToolCall { expanded, .. }) if *expanded)
            })
        }
        assert!(!is_expanded(&chat, cx), "a new tool call starts collapsed");

        let toggle = cx
            .debug_bounds("tool-call-toggle-0")
            .expect("tool call toggle is rendered");
        cx.simulate_click(toggle.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            is_expanded(&chat, cx),
            "clicking the toggle expands the tool call"
        );

        let toggle = cx
            .debug_bounds("tool-call-toggle-0")
            .expect("tool call toggle stays rendered while expanded");
        cx.simulate_click(toggle.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(!is_expanded(&chat, cx), "clicking again collapses it back");
    }

    /// A call is one row: icon and verb from its kind, the title as
    /// the truncating detail, the duration (or the status word) pinned right,
    /// and a chevron only when there is something to open.
    #[gpui::test]
    async fn a_tool_call_is_a_step_row_with_a_chevron_only_when_it_has_a_body(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(None, std::env::temp_dir(), cx);
            let mut bare = test_tool_call("bare");
            if let Entry::ToolCall {
                content,
                locations,
                duration_ms,
                ..
            } = &mut bare
            {
                content.clear();
                locations.clear();
                *duration_ms = Some(1412);
            }
            chat.push_entry(bare);
            chat.push_entry(Entry::Assistant {
                text: "x".into(),
                document: parse_chat_markdown("x"),
                stream: None,
                meta: ReplyMeta::default(),
            });
            let mut full = test_tool_call("full");
            if let Entry::ToolCall {
                content,
                locations,
                status,
                duration_ms,
                ..
            } = &mut full
            {
                content.push(ToolCallContentInfo::Text("hello from the tool".into()));
                // A path long enough that the link must clip inside the
                // run box rather than run past it.
                locations.push(ToolCallLocationInfo {
                    path: std::path::PathBuf::from(format!("/{}", "a".repeat(300))),
                    line: None,
                });
                *status = "failed".into();
                *duration_ms = None;
            }
            chat.push_entry(full);
            chat
        });
        cx.update(|_window, cx| init(cx));
        refresh_frame(cx);
        assert!(cx.debug_bounds("tool-call-toggle-0").is_some());
        assert!(
            cx.debug_bounds("tool-call-chevron-0").is_none(),
            "nothing to open, no chevron"
        );
        assert!(
            cx.debug_bounds("tool-call-meta-0-1.4s").is_some(),
            "a measured call shows its duration"
        );
        assert!(
            cx.debug_bounds("tool-call-chevron-2").is_some(),
            "text output opens"
        );
        assert!(
            cx.debug_bounds("tool-call-meta-2-failed").is_some(),
            "unmeasured shows the status word"
        );
        assert!(
            cx.debug_bounds("tool-call-failed-2").is_some(),
            "a failed row is flagged"
        );
        assert!(
            cx.debug_bounds("tool-output-2-0").is_none(),
            "closed until clicked"
        );
        let row = cx.debug_bounds("tool-call-toggle-2").expect("row");
        cx.simulate_click(row.center(), Modifiers::none());
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("tool-output-2-0").is_some(),
            "the row opens onto its output"
        );
        let link = cx.debug_bounds("tool-call-location-2-0").expect("the link");
        let run = cx.debug_bounds("tool-run-2").expect("the lone call's box");
        assert!(
            link.right() <= run.right(),
            "a long path ends in an ellipsis inside the box: link={link:?} run={run:?}"
        );
    }

    /// A run of consecutive calls is one bordered box; inside it, consecutive
    /// calls of the same verb fold under a `Verb · N` header that opens on
    /// click — `chunk_by` twice, the gallery's own finding.
    #[gpui::test]
    async fn a_run_is_one_box_and_same_verb_calls_fold(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(None, std::env::temp_dir(), cx);
            for (id, kind) in [
                ("a", "Read"),
                ("b", "Read"),
                ("c", "Read"),
                ("d", "Execute"),
            ] {
                let mut call = test_tool_call(id);
                if let Entry::ToolCall { kind: k, .. } = &mut call {
                    *k = kind.into();
                }
                chat.push_entry(call);
            }
            chat.push_entry(Entry::Assistant {
                text: "done".into(),
                document: parse_chat_markdown("done"),
                stream: None,
                meta: ReplyMeta::default(),
            });
            chat.push_entry(test_tool_call("e"));
            // Row-level assertions need the rows: the turn streams so the
            // Work zone opens by itself.
            chat.streaming = true;
            chat
        });
        refresh_frame(cx);
        let run = cx
            .debug_bounds("tool-run-0")
            .expect("the four calls share one box");
        assert!(
            cx.debug_bounds("tool-run-5").is_some(),
            "the lone call after the prose is its own box"
        );
        assert!(cx.debug_bounds("tool-run-1").is_none());
        let fold = cx
            .debug_bounds("tool-fold-0")
            .expect("three Reads fold under one header");
        assert!(
            cx.debug_bounds("tool-call-toggle-0").is_none(),
            "folded members are not drawn"
        );
        assert!(
            cx.debug_bounds("tool-call-toggle-3").is_some(),
            "the Execute row stands on its own"
        );
        assert!(
            cx.debug_bounds("tool-fold-3").is_none(),
            "a run of one has no fold header"
        );
        assert!(fold.top() >= run.top() && fold.bottom() <= run.bottom());

        cx.simulate_click(fold.center(), Modifiers::none());
        refresh_frame(cx);
        let member = cx
            .debug_bounds("tool-call-toggle-1")
            .expect("opening the fold draws its members");
        assert!(
            member.left() > fold.left(),
            "members are indented under the header"
        );
        let fold_again = cx
            .debug_bounds("tool-fold-0")
            .expect("fold header persists");
        cx.simulate_click(fold_again.center(), Modifiers::none());
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("tool-call-toggle-1").is_none(),
            "clicking again folds them back"
        );
    }

    /// A title with newlines draws as one truncating line: the row stays the
    /// same height as a single-line title.
    #[gpui::test]
    async fn a_tool_row_with_a_multi_line_title_stays_one_line(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(None, std::env::temp_dir(), cx);
            chat.push_entry(test_tool_call("single"));
            let mut multi = test_tool_call("multi");
            if let Entry::ToolCall { title, kind, .. } = &mut multi {
                *title =
                    "cd /d/Progetti/sirio/sirio && python - <<'EOF'\nimport io\np = 1\nEOF".into();
                *kind = "Execute".into();
            }
            chat.push_entry(multi);
            // The row is the subject, so the turn streams and the zone
            // opens by itself.
            chat.streaming = true;
            chat
        });
        refresh_frame(cx);
        let single = cx.debug_bounds("tool-call-toggle-0").expect("single row");
        let multi = cx.debug_bounds("tool-call-toggle-1").expect("multi row");
        assert_eq!(
            single.size.height, multi.size.height,
            "a multi-line title does not grow the row"
        );
    }

    #[gpui::test]
    async fn transcript_selection_copies_across_entries_from_global_offsets(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.push_entry(Entry::User {
                text: "user question".into(),
                at: None,
            });
            chat.push_entry(Entry::Assistant {
                text: "assistant answer".into(),
                document: parse_chat_markdown("assistant answer"),
                stream: None,
                meta: ReplyMeta::default(),
            });
            chat
        });

        let (start, end, expected) = chat.read_with(cx, |chat, _| {
            let ranges = chat.transcript_entry_ranges();
            let start = ranges[0].start + "user ".len();
            let end = ranges[1].start + "assistant answer".len();
            (start, end, chat.transcript_text()[start..end].to_string())
        });
        chat.update(cx, |chat, _| {
            chat.transcript_selection = Some(TranscriptSelection {
                anchor: start,
                head: end,
                ..TranscriptSelection::default()
            });
            assert_eq!(
                chat.selected_transcript_text().as_deref(),
                Some(expected.as_str())
            );
        });
    }

    #[gpui::test]
    async fn a_retained_transcript_can_be_restored_as_visible_chat_history(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.push_entry(Entry::User {
                text: "question".into(),
                at: None,
            });
            chat.push_entry(Entry::Assistant {
                text: "answer".into(),
                document: parse_chat_markdown("answer"),
                stream: None,
                meta: ReplyMeta::default(),
            });
            chat
        });
        let transcript = chat.read_with(cx, |chat, _| chat.transcript_for_resume());

        let (restored, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.restore_transcript(&transcript, cx);
            chat
        });
        assert_eq!(
            restored.read_with(cx, |chat, _| chat.transcript_for_resume()),
            transcript
        );
    }

    /// F-CHAT-05: a failed launch must leave the transcript's own retryable
    /// error banner as the *only* way back online — an offline Send used to
    /// silently reconnect-and-resend, but a wave-I critic found the
    /// reference (`ChatComposerView.swift`/`ChatController.swift`) has no
    /// such feature, only a disabled editor. This drives the explicit
    /// `chat.retry` path (what the banner's "Retry" control calls) instead,
    /// and confirms an ordinary Send works again once that reconnect lands.
    #[gpui::test]
    async fn failed_launch_can_retry_and_complete(cx: &mut TestAppContext) {
        let cwd = std::env::temp_dir();
        let chat = cx.new(|cx| {
            Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                cwd.clone(),
                cx,
            )
        });

        // ACP owns a real worker thread and subprocess; permit its wakeups to
        // cross the deterministic test scheduler boundary.
        cx.executor().allow_parking();
        cx.run_until_parked();
        chat.update(cx, |chat, cx| {
            chat.set_composer_text("draft that must survive", cx);
        });
        chat.read_with(cx, |chat, _| {
            assert!(
                !chat.can_send(),
                "F-CHAT-05: Send must stay disabled while disconnected, even with a draft present"
            );
            assert!(chat.entries.iter().any(|entry| {
                matches!(
                    entry,
                    Entry::Error {
                        retryable: true,
                        ..
                    }
                )
            }));
        });

        // The only path back online: the transcript error banner's explicit
        // Retry control, not a side effect of a disabled Send.
        chat.update(cx, |chat, cx| {
            chat.agent_launch = Some(LaunchSpec::Acp(
                AgentCommand::new("python3").arg(CHAT_FIXTURE).arg("plain"),
            ));
            let error = chat
                .entries
                .iter()
                .position(|entry| matches!(entry, Entry::Error { retryable: true, .. }))
                .expect("the failed launch left a retryable error row");
            chat.retry(error, cx);
        });

        // A real interpreter has to start before the client exists, so the
        // budget is a deadline polled for the condition, not a fixed number
        // of sleeps: fast where it connects fast, patient on a cold start.
        for _ in 0..240 {
            std::thread::sleep(std::time::Duration::from_millis(25));
            cx.run_until_parked();
            if chat.read_with(cx, |chat, _| chat.client.is_some()) {
                break;
            }
        }
        chat.read_with(cx, |chat, _| {
            assert!(chat.client.is_some(), "retry should establish a client");
            assert!(
                !chat
                    .entries
                    .iter()
                    .any(|entry| matches!(entry, Entry::Error { .. })),
                "a recovered connection must not retain its startup error"
            );
            assert_eq!(
                chat.draft_text(),
                "draft that must survive",
                "reconnecting on its own must not touch the still-unsent draft"
            );
            assert!(chat.can_send(), "Send must re-enable once back online");
        });

        // Now that the composer is enabled again, an ordinary Send goes
        // through exactly as it would have while never disconnected.
        chat.update(cx, |chat, cx| {
            chat.set_composer_text("hello", cx);
            chat.send(cx);
        });

        for _ in 0..240 {
            std::thread::sleep(std::time::Duration::from_millis(25));
            cx.run_until_parked();
            if chat.read_with(cx, |chat, _| chat.has_completed_turn) {
                break;
            }
        }
        chat.read_with(cx, |chat, _| {
            assert!(
                chat.entries
                    .iter()
                    .any(|entry| { matches!(entry, Entry::User { text, .. } if text == "hello") })
            );
            assert!(chat.has_completed_turn, "retry prompt should complete");
        });
    }

    /// F-CHAT-09: typing `/` through the real keystroke path opens the slash
    /// popup fed by the agent's advertised commands; a filter prefix narrows
    /// it; up/down move the keyboard selection; Enter accepts the selected
    /// command into a skill token that survives editing and submission; a
    /// filter that matches nothing closes the popup; clicking a row accepts
    /// it too.
    #[gpui::test]
    async fn slash_popup_filters_and_inserts_a_skill_token(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["composer"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        let composer = cx.debug_bounds("composer").expect("the composer is drawn");
        cx.simulate_click(composer.center(), Modifiers::none());
        cx.run_until_parked();

        cx.simulate_keystrokes("/");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("slash-popup").is_some(),
            "typing / opens the command popup"
        );
        assert!(cx.debug_bounds("slash-option-cr").is_some());
        assert!(cx.debug_bounds("slash-option-create-plan").is_some());
        assert!(cx.debug_bounds("slash-option-research").is_some());

        // The hint rides beside the name, on the row's single line: the
        // description is already the tooltip, and a second line per row
        // would fill the pane (see `..._with_single_line_rows`). A command
        // that takes no arguments draws no hint rather than an empty slot.
        let hint = cx
            .debug_bounds("slash-option-hint-cr")
            .expect("a command with an argument hint shows it");
        let name = cx
            .debug_bounds("slash-option-name-cr")
            .expect("the name is drawn");
        assert!(
            hint.left() >= name.right(),
            "the hint follows the name on the same line: name {name:?}, hint {hint:?}"
        );
        assert!(
            cx.debug_bounds("slash-option-hint-research").is_none(),
            "a command with no argument hint reserves no room for one"
        );

        // A filter prefix narrows the list; a prefix that matches nothing
        // hides the popup entirely.
        cx.simulate_keystrokes("c");
        cx.run_until_parked();
        assert!(cx.debug_bounds("slash-option-cr").is_some());
        assert!(cx.debug_bounds("slash-option-create-plan").is_some());
        assert!(
            cx.debug_bounds("slash-option-research").is_none(),
            "non-matching commands disappear from the popup"
        );
        cx.simulate_keystrokes("z");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("slash-popup").is_none(),
            "a filter that matches nothing closes the popup"
        );

        // Back to a matching prefix; keyboard selection + Enter accepts.
        cx.simulate_keystrokes("backspace");
        cx.run_until_parked();
        assert!(cx.debug_bounds("slash-popup").is_some());
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.slash_filter.active().unwrap_or(0)),
            0
        );
        cx.simulate_keystrokes("down");
        cx.run_until_parked();
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.slash_filter.active().unwrap_or(0)),
            1,
            "down moves the keyboard selection"
        );
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("slash-popup").is_none(),
            "accepting the selection closes the popup"
        );
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "/create-plan ",
            "the accepted command lands as a skill token"
        );

        // The token survives submission: Enter sends it as the /name prefix.
        cx.simulate_keystrokes("enter");
        pump_chat_until(cx, &chat, |chat| chat.has_completed_turn);
        assert!(chat.read_with(&cx.cx, |chat, _| {
            chat.entries.iter().any(
                |entry| matches!(entry, Entry::User { text, .. } if text.trim() == "/create-plan"),
            )
        }));

        // Clicking a row accepts directly.
        focus_and_type(cx, "/");
        refresh_frame(cx);
        assert!(cx.debug_bounds("slash-popup").is_some());
        let row = cx
            .debug_bounds("slash-option-cr")
            .expect("the click target is drawn");
        cx.simulate_click(row.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("slash-popup").is_none());
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "/cr ",
            "clicking a row inserts that command's skill token"
        );
    }

    /// The pickers hang above the token that opened them, not above the
    /// card: as the field grows a row, the menu follows the caret.
    #[gpui::test]
    async fn slash_popup_hangs_above_the_slash_and_steps_with_the_arrows(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["composer"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);
        focus_and_type(cx, "/");
        refresh_frame(cx);
        let popup = cx.debug_bounds("slash-popup").expect("popup");
        let input = cx.debug_bounds("composer-input").expect("field");
        assert!(
            popup.bottom() <= input.top() + px(4.0),
            "the menu opens upward from the token row"
        );
        assert!(
            popup.left() >= input.left() - px(8.0),
            "and starts at the token's column"
        );
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.slash_filter.active()),
            Some(0)
        );
        cx.simulate_keystrokes("down");
        cx.run_until_parked();
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.slash_filter.active()),
            Some(1)
        );
        cx.simulate_keystrokes("up");
        cx.run_until_parked();
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.slash_filter.active()),
            Some(0)
        );
    }

    /// F-CHAT-10: typing `@` opens the mention popup fed by a real bounded
    /// filesystem walk over the chat's working directory; clicking a listed
    /// file inserts a `@path ` mention token at the token's position, the
    /// token survives further typing, and sending carries the path as a
    /// mention rather than text.
    #[gpui::test]
    async fn at_mention_popup_lists_files_and_inserts_a_mention_token(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        std::fs::create_dir_all(dir.0.join("src")).expect("create src dir");
        std::fs::write(dir.0.join("src/main.rs"), "fn main() {}").expect("write main.rs");
        std::fs::write(dir.0.join("README.md"), "# readme").expect("write readme");
        // A relative path long enough that an unconstrained row would paint
        // the card far past its own 360px width.
        let deep = dir.0.join(
            "rust/target/debug/incremental/o1o2o3o4o5/quirky-uid-slug/a-place-for-building-things/very",
        );
        std::fs::create_dir_all(&deep).expect("create deep dir");
        std::fs::write(deep.join("long-incremental-artifact-name.bin"), "artifact")
            .expect("write long-path file");
        let cwd = dir.0.clone();

        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let command =
                LaunchSpec::Acp(AgentCommand::new("python3").args([CHAT_FIXTURE, "plain"]));
            Chat::from_test_command(command, cwd, cx)
        });
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        let composer = cx.debug_bounds("composer").expect("the composer is drawn");
        cx.simulate_click(composer.center(), Modifiers::none());
        cx.run_until_parked();

        cx.simulate_keystrokes("@");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| !chat.mention_candidates.is_empty());
        refresh_frame(cx);
        let popup = cx
            .debug_bounds("mention-popup-card")
            .expect("typing @ opens the mention popup");
        // The card's width is a cap, not a suggestion: a 90+-character path
        // must ellipsize inside it, never stretch the card. Measured on the
        // card itself — the deferred layer's wrapper is zero-size and would
        // prove nothing.
        assert!(
            popup.size.width <= px(372.0),
            "the mention popup is capped at its 360px card (plus border/shadow allowance): {popup:?}"
        );
        let long_row = cx
            .debug_bounds(
                "mention-option-rust/target/debug/incremental/o1o2o3o4o5/quirky-uid-slug/a-place-for-building-things/very/long-incremental-artifact-name.bin",
            )
            .expect("the long-path row is drawn");
        // The row fills the card's inner width (360 − 2×4 card pad) and the
        // path ellipsizes inside it — it never overflows the card.
        assert!(
            long_row.size.width <= px(352.0),
            "the long-path row stays inside the card and ellipsizes: {long_row:?}"
        );
        assert!(cx.debug_bounds("mention-option-README.md").is_some());
        assert!(cx.debug_bounds("mention-option-src/main.rs").is_some());
        // Same anchor as the command popup: a card above the composer, not a
        // list drawn over its input rows.
        assert!(
            popup.bottom() <= composer.top(),
            "the mention popup must float above the composer              (popup bottom {:?}, composer top {:?})",
            popup.bottom(),
            composer.top()
        );

        let row = cx
            .debug_bounds("mention-option-src/main.rs")
            .expect("the file row is drawn");
        cx.simulate_click(row.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("mention-popup-card").is_none(),
            "choosing a file closes the popup"
        );
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "@src/main.rs ",
            "the accepted file lands as a mention token"
        );

        // The token survives editing after it and serializes as a mention
        // path, not text.
        cx.simulate_input(" check");
        cx.run_until_parked();
        let (text, paths) = chat.read_with(&cx.cx, |chat, _| {
            assemble_prompt(&chat.draft, &chat.accepted_mentions)
        });
        assert_eq!(text.trim(), "check");
        assert_eq!(paths, vec!["src/main.rs".to_string()]);

        cx.simulate_keystrokes("enter");
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::User { text, .. } if text.trim() == "check"))
        });
        assert!(
            !chat.read_with(&cx.cx, |chat, _| {
                chat.entries
                    .iter()
                    .any(|entry| matches!(entry, Entry::User { text, .. } if text.contains("src/main.rs")))
            }),
            "the mention path must not leak into the user bubble text"
        );
    }

    /// A completion popup hangs above the caret's row. When the window is too
    /// short for it there, it is kept inside the window, with the margin the
    /// other floating layers keep from its edge: it is not flipped below the
    /// caret, where it would run off the bottom instead.
    #[gpui::test]
    async fn a_mention_popup_on_the_first_line_stays_inside_the_window(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        for name in ["a", "b", "c", "d", "e", "f", "g", "h"] {
            std::fs::write(dir.0.join(format!("{name}.txt")), name).expect("write a file");
        }
        let cwd = dir.0.clone();

        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let command =
                LaunchSpec::Acp(AgentCommand::new("python3").args([CHAT_FIXTURE, "plain"]));
            Chat::from_test_command(command, cwd, cx)
        });
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        cx.simulate_resize(size(px(600.0), px(300.0)));
        refresh_frame(cx);

        focus_and_type(cx, "@");
        pump_chat_until(cx, &chat, |chat| !chat.mention_candidates.is_empty());
        refresh_frame(cx);

        let viewport = cx.update(|window, _| window.viewport_size());
        let popup = cx
            .debug_bounds("mention-popup-card")
            .expect("typing @ opens the mention popup");
        let inset = px(8.0);
        assert!(
            popup.left() >= inset
                && popup.top() >= inset
                && popup.right() <= viewport.width - inset
                && popup.bottom() <= viewport.height - inset,
            "the popup lies inside the window inset by {inset:?}: popup={popup:?}, window={viewport:?}"
        );
    }

    /// F-CHAT-11 + F-CHAT-12: the attach control accepts exactly one PNG or
    /// JPEG as an image chip; an unsupported file and a multiple selection
    /// are rejected with a transient message; the chip's removal control
    /// takes it back out before sending.
    #[gpui::test]
    async fn attach_control_accepts_one_image_and_rejects_the_rest(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let png = dir.0.join("photo.png");
        std::fs::write(
            &png,
            b"not really a png but the type check is extension-based",
        )
        .expect("write png");
        let jpeg = dir.0.join("shot.jpeg");
        std::fs::write(&jpeg, b"jpeg bytes").expect("write jpeg");
        let txt = dir.0.join("notes.txt");
        std::fs::write(&txt, b"text").expect("write txt");

        // F-CHAT-05: attach/chip mechanics are exercised here, not
        // connectivity, so this needs a real connected client rather than
        // the permanently-missing-binary fixture other tests use — once
        // offline disables the whole composer (see the `offline_*` tests
        // above), the final "type right after chip removal" assertion below
        // would be exercising the disabled-editor path instead of the
        // chip-removal focus behavior it's meant to prove.
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        chat.update(cx, |chat, _| configure_test_chat(chat));
        cx.update(|window, _| window.refresh());

        let attach = cx
            .debug_bounds("attach-image")
            .expect("the attach control is drawn");

        // A supported image becomes a chip.
        chat.update(cx, |chat, _| {
            chat.attach_test_paths = vec![png.clone()];
        });
        cx.simulate_click(attach.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("attachment-chip-0").is_some(),
            "a supported image appears as an attachment chip"
        );
        assert!(cx.debug_bounds("attach-error").is_none());
        let (count, mime) = chat.read_with(&cx.cx, |chat, _| {
            (
                chat.attachments.len(),
                chat.attachments[0].mime_type.clone(),
            )
        });
        assert_eq!(count, 1);
        assert_eq!(mime, "image/png");

        // An unsupported file is rejected with a transient message. The
        // chip added above grew the card, which moved the toolbar above it
        // — re-read the attach control's bounds before clicking again.
        chat.update(cx, |chat, _| {
            chat.attach_test_paths = vec![txt.clone()];
        });
        let attach = cx
            .debug_bounds("attach-image")
            .expect("the attach control is drawn");
        cx.simulate_click(attach.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("attach-error").is_some(),
            "an unsupported selection shows the rejection"
        );
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.attachments.len()),
            1,
            "the rejected file adds no chip"
        );
        pump_chat_until(cx, &chat, |chat| chat.attach_error.is_none());

        // A multiple selection is rejected too. Re-read the bounds: the
        // toolbar moved when the card grew.
        chat.update(cx, |chat, _| {
            chat.attach_test_paths = vec![jpeg.clone(), png.clone()];
        });
        let attach = cx
            .debug_bounds("attach-image")
            .expect("the attach control is drawn");
        cx.simulate_click(attach.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("attach-error").is_some(),
            "a multiple selection shows the rejection"
        );
        pump_chat_until(cx, &chat, |chat| chat.attach_error.is_none());

        // F-CHAT-12: the chip's removal control removes it before sending.
        refresh_frame(cx);
        assert!(cx.debug_bounds("attachment-chip-0").is_some());
        let remove = cx
            .debug_bounds("attachment-remove-0")
            .expect("the chip removal control is drawn");
        cx.simulate_click(remove.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("attachment-chip-0").is_none(),
            "removing the chip makes it disappear"
        );
        assert!(chat.read_with(&cx.cx, |chat, _| { chat.attachments.is_empty() }));

        // F-CHAT-12: the × must also re-request composer focus. Type
        // immediately after the click, with no intervening click back into
        // the field — a real user's next gesture — and the keystrokes must
        // land, not vanish into a keyboard-dead composer.
        cx.simulate_input("still here");
        cx.run_until_parked();
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "still here",
            "the composer must accept keystrokes right after chip removal, with no re-click"
        );
    }

    /// F-CHAT-13: dropping files from outside the app (an `ExternalPaths`
    /// drag, the platform's stand-in for a real desktop-file-manager drop)
    /// onto the chat pane attaches a supported image as an image chip, a
    /// non-image file as a `@`-style file chip with a worktree-relative
    /// path, and rejects an oversized image with a transient message —
    /// mirroring Swift's `FileDrop.classify` + `ComposerDropApplier.apply`.
    #[gpui::test]
    async fn dropping_external_files_attaches_chips_and_rejects_the_oversized_one(
        cx: &mut TestAppContext,
    ) {
        let dir = TempDir::new();
        let png = dir.0.join("photo.png");
        std::fs::write(
            &png,
            b"not really a png but the type check is extension-based",
        )
        .expect("write png");
        std::fs::create_dir_all(dir.0.join("src")).expect("create src dir");
        let txt = dir.0.join("src/notes.txt");
        std::fs::write(&txt, b"todo").expect("write txt");
        let huge = dir.0.join("huge.png");
        std::fs::write(&huge, vec![0u8; 10 * 1024 * 1024 + 1]).expect("write huge png");
        let cwd = dir.0.clone();

        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let command =
                LaunchSpec::Acp(AgentCommand::new("python3").args([CHAT_FIXTURE, "plain"]));
            Chat::from_test_command(command, cwd, cx)
        });
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        let composer = cx.debug_bounds("composer").expect("the composer is drawn");
        assert!(
            cx.debug_bounds("chat-drop-overlay").is_some(),
            "the drop target exists (invisibly) whenever the composer can accept input"
        );

        let paths = ExternalPaths(
            vec![png.clone(), txt.clone(), huge.clone()]
                .into_iter()
                .collect(),
        );
        cx.simulate_event(FileDropEvent::Entered {
            position: composer.center(),
            paths,
        });
        cx.simulate_event(FileDropEvent::Submit {
            position: composer.center(),
        });
        cx.run_until_parked();
        refresh_frame(cx);

        assert!(
            cx.debug_bounds("attachment-chip-0").is_some(),
            "the supported image becomes an attachment chip"
        );
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "@src/notes.txt ",
            "the non-image file becomes a @-style mention token"
        );
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.attachments.len()),
            1,
            "only the one valid image attaches"
        );
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| {
                assemble_prompt(&chat.draft, &chat.accepted_mentions).1
            }),
            vec!["src/notes.txt".to_string()],
            "the file token's path is relative to the agent's cwd"
        );
        assert!(
            cx.debug_bounds("attach-error").is_some(),
            "the oversized image is rejected with the transient message"
        );
    }

    /// F-CORE-FILE-03A: dropped item URLs are inserted in the user's drop
    /// order, not re-sorted. `gpui::ExternalPaths` is backed by an ordered
    /// `SmallVec` (`vendor/.../gpui/src/interactive.rs`), and
    /// `drop_external_paths` iterates it with a plain `for path in &paths`
    /// — but that is a claim about the source, and `EVIDENCE-STANDARD.md` is
    /// explicit that reading code proves nothing. Drop BRAVO before ALPHA
    /// (deliberately the reverse of alphabetical) and assert the draft's
    /// `mention_paths` comes back BRAVO-then-ALPHA: if the classify/insert
    /// path ever sorted, deduped-by-BTreeSet, or otherwise lost ordering,
    /// this fails where the earlier attach test above (all-distinct-kinds,
    /// order incidental) could not have caught it.
    #[gpui::test]
    async fn dropping_external_files_preserves_the_drop_order(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let bravo = dir.0.join("BRAVO.txt");
        std::fs::write(&bravo, b"second alphabetically, dropped first").expect("write BRAVO.txt");
        let alpha = dir.0.join("ALPHA.txt");
        std::fs::write(&alpha, b"first alphabetically, dropped second").expect("write ALPHA.txt");
        let cwd = dir.0.clone();

        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let command =
                LaunchSpec::Acp(AgentCommand::new("python3").args([CHAT_FIXTURE, "plain"]));
            Chat::from_test_command(command, cwd, cx)
        });
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        let composer = cx.debug_bounds("composer").expect("the composer is drawn");
        // Literal drop order: BRAVO first, ALPHA second — the reverse of
        // alphabetical, so an accidental sort anywhere in the path would
        // flip this and the assertion below would catch it.
        let paths = ExternalPaths(vec![bravo.clone(), alpha.clone()].into_iter().collect());
        cx.simulate_event(FileDropEvent::Entered {
            position: composer.center(),
            paths,
        });
        cx.simulate_event(FileDropEvent::Submit {
            position: composer.center(),
        });
        cx.run_until_parked();
        refresh_frame(cx);

        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "@BRAVO.txt @ALPHA.txt ",
            "the tokens land in drop order"
        );
        let (text, paths) = chat.read_with(&cx.cx, |chat, _| {
            assemble_prompt(&chat.draft, &chat.accepted_mentions)
        });
        assert_eq!(text, "", "the dropped text files are mentions, not text");
        assert_eq!(
            paths,
            vec!["BRAVO.txt".to_string(), "ALPHA.txt".to_string()],
            "mention_paths must preserve the literal drop order (BRAVO then ALPHA),              not alphabetise to ALPHA-then-BRAVO"
        );
    }

    /// F-CHAT-13 + F-CHAT-05: a drop that arrives while a permission is
    /// pending must be refused outright — no chip, no message — the same
    /// rule `insert_text`/`send` already enforce for the keyboard.
    #[gpui::test]
    async fn dropping_external_files_is_refused_during_permission_wait(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let png = dir.0.join("photo.png");
        std::fs::write(
            &png,
            b"not really a png but the type check is extension-based",
        )
        .expect("write png");
        let cwd = dir.0.clone();

        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let command =
                LaunchSpec::Acp(AgentCommand::new("python3").args([CHAT_FIXTURE, "permission"]));
            Chat::from_test_command(command, cwd, cx)
        });
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        focus_and_type(cx, "may I?");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::Permission { resolved: None, .. }))
        });
        refresh_frame(cx);

        // The same Entered+Submit sequence the happy-path test drives: with
        // `can_accept_drop` false, `chat-root` never chained `.on_drop` this
        // render (the overlay div is still drawn for layout purposes, just
        // permanently `.invisible()` with no `.drag_over`/`.on_drop` bound),
        // so gpui has nothing registered to call — the drop is a silent
        // no-op, not a caught rejection.
        let composer = cx.debug_bounds("composer").expect("the composer is drawn");
        let paths = ExternalPaths(vec![png.clone()].into_iter().collect());
        cx.simulate_event(FileDropEvent::Entered {
            position: composer.center(),
            paths,
        });
        cx.simulate_event(FileDropEvent::Submit {
            position: composer.center(),
        });
        cx.run_until_parked();
        refresh_frame(cx);

        assert!(
            cx.debug_bounds("attachment-chip-0").is_none(),
            "a drop during permission-wait must not add a chip"
        );
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.attachments.is_empty()),
            "a drop during permission-wait must not touch the draft"
        );
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text().is_empty()),
            "a drop during permission-wait must not insert a mention token"
        );
    }

    /// F-CHAT-14: the overflow menu toggles Follow Edited Files on and off,
    /// and New Conversation resets the composer and transcript to a brand
    /// new chat with a relaunched agent session.
    #[gpui::test]
    async fn overflow_menu_toggles_follow_and_resets_to_a_new_conversation(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        refresh_frame(cx);

        // Open the overflow menu.
        let overflow = cx
            .debug_bounds("composer-overflow")
            .expect("the overflow control is drawn");
        cx.simulate_click(overflow.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("composer-overflow-menu").is_some());
        assert!(cx.debug_bounds("overflow-follow").is_some());
        assert!(cx.debug_bounds("overflow-new-conversation").is_some());

        // Toggle Follow Edited Files on, then off.
        let follow = cx
            .debug_bounds("overflow-follow")
            .expect("the follow row is drawn");
        cx.simulate_click(follow.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.following_edited_files),
            "the follow toggle turns on"
        );
        let follow = cx
            .debug_bounds("overflow-follow")
            .expect("the follow row is still drawn");
        cx.simulate_click(follow.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.following_edited_files),
            "the follow toggle turns back off"
        );

        // Build a completed turn and a draft, then reset everything.
        focus_and_type(cx, "hello");
        cx.simulate_keystrokes("enter");
        pump_chat_until(cx, &chat, |chat| chat.has_completed_turn);
        focus_and_type(cx, "draft");
        assert_eq!(chat.read_with(&cx.cx, |chat, _| chat.draft_text()), "draft");
        let overflow = cx
            .debug_bounds("composer-overflow")
            .expect("the overflow control is drawn again");
        cx.simulate_click(overflow.center(), Modifiers::none());
        cx.run_until_parked();
        let new_conversation = cx
            .debug_bounds("overflow-new-conversation")
            .expect("the new-conversation row is drawn");
        cx.simulate_click(new_conversation.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.entries.is_empty()),
            "New Conversation clears the transcript"
        );
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.folded_turns.is_empty()),
            "New Conversation clears the turn fold state"
        );
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.draft.trim().is_empty()
                && chat.attachments.is_empty()),
            "New Conversation clears the composer"
        );
        assert!(
            !chat.read_with(&cx.cx, |chat, _| chat.has_completed_turn),
            "New Conversation forgets the completed turn"
        );
        pump_chat_until(cx, &chat, |chat| chat.client.is_some() && !chat.connecting);

        // The relaunched session takes a new turn.
        focus_and_type(cx, "again");
        cx.simulate_keystrokes("enter");
        pump_chat_until(cx, &chat, |chat| {
            chat.entries
                .iter()
                .any(|entry| matches!(entry, Entry::User { text, .. } if text == "again"))
                && chat.has_completed_turn
        });
    }

    /// F-CHAT-14: the toggle's other half — while Follow Edited Files is
    /// on, a tool call reporting a location emits `ChatEvent::FollowFile`
    /// for it (not the card link's `ChatEvent::OpenFile`; the host opens
    /// both as a file tab); while it's off, the same location never fires
    /// the event. A second location inside the 500ms throttle window is
    /// dropped.
    #[gpui::test]
    async fn following_edited_files_opens_the_tool_calls_reported_location(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            )
        });
        let events = Rc::new(RefCell::new(Vec::new()));
        let collected = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&chat, move |_, event: &ChatEvent, _| {
                collected.borrow_mut().push(event.clone());
            })
            .detach();
        });

        // Off by default: a reported location opens nothing.
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::ToolCallStarted {
                    id: "tool-1".into(),
                    title: "Edit file".into(),
                    status: "InProgress".into(),
                    kind: "Edit".into(),
                    content: vec![],
                    locations: vec![ToolCallLocationInfo {
                        path: PathBuf::from("src/lib.rs"),
                        line: Some(3),
                    }],
                    raw_input: None,
                    raw_output: None,
                },
                cx,
            );
        });
        assert!(
            events.borrow().is_empty(),
            "no follow while the toggle is off"
        );

        // On: the next reported location opens.
        chat.update(cx, |chat, _| chat.following_edited_files = true);
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::ToolCallUpdated {
                    id: "tool-1".into(),
                    title: None,
                    status: None,
                    kind: None,
                    content: None,
                    locations: Some(vec![ToolCallLocationInfo {
                        path: PathBuf::from("src/other.rs"),
                        line: None,
                    }]),
                    raw_input: None,
                    raw_output: None,
                },
                cx,
            );
        });
        assert_eq!(
            events.borrow().as_slice(),
            &[ChatEvent::FollowFile(PathBuf::from("src/other.rs"))],
            "a location reported while following opens that file"
        );

        // Throttled: a second location right after does not refollow.
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::ToolCallUpdated {
                    id: "tool-1".into(),
                    title: None,
                    status: None,
                    kind: None,
                    content: None,
                    locations: Some(vec![ToolCallLocationInfo {
                        path: PathBuf::from("src/third.rs"),
                        line: None,
                    }]),
                    raw_input: None,
                    raw_output: None,
                },
                cx,
            );
        });
        assert_eq!(
            events.borrow().len(),
            1,
            "a second location inside the throttle window does not refollow"
        );
    }

    /// The effort pill sits beside the model pill, not inside it.
    ///
    /// It used to be an uppercased caption with no label and no click target,
    /// tucked in among the model chip's own children, so changing it meant
    /// opening the model picker and already knowing the effort lived in
    /// there. Both pills are peers now, and each says what it is.
    fn assert_effort_is_a_peer_of_the_model(cx: &mut VisualTestContext) {
        let model = cx
            .debug_bounds("model-chip")
            .expect("the model chip is drawn");
        let effort = cx
            .debug_bounds("effort-chip")
            .expect("the effort pill is drawn");
        assert!(
            f32::from(effort.left()) >= f32::from(model.right()),
            "the effort pill must start at or after the model pill ends, not              be nested inside it: effort left {}px vs model right {}px",
            f32::from(effort.left()),
            f32::from(model.right())
        );
    }

    /// The effort control is reachable as a peer, and it names itself.
    #[gpui::test]
    async fn the_thinking_chip_names_no_display_until_one_is_chosen(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["composer"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        cx.run_until_parked();
        refresh_frame(cx);
        // ACP has no such control, and says so with `None`.
        assert!(cx.debug_bounds("thinking-chip").is_none());

        chat.update(cx, |chat, cx| {
            chat.thinking_display = Some(ThinkingDisplay::default());
            cx.notify();
        });
        refresh_frame(cx);
        assert!(cx.debug_bounds("thinking-chip").is_some());
        assert!(
            cx.debug_bounds("thinking-chip-value").is_none(),
            "neither the handshake nor get_settings reports the session's own \
             display, so an unset chip names none rather than guessing one"
        );

        chat.update(cx, |chat, cx| {
            chat.thinking_display = Some(ThinkingDisplay {
                chosen: Some("omitted".into()),
                unsupported: false,
            });
            cx.notify();
        });
        refresh_frame(cx);
        assert!(cx.debug_bounds("thinking-chip-value").is_some());

        // Refused by the CLI: the control is retired, not left as a button
        // that does nothing.
        chat.update(cx, |chat, cx| {
            chat.thinking_display = Some(ThinkingDisplay {
                chosen: None,
                unsupported: true,
            });
            cx.notify();
        });
        refresh_frame(cx);
        assert!(cx.debug_bounds("thinking-chip").is_none());
    }

    #[gpui::test]
    async fn a_compaction_is_drawn_where_it_happened(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["composer"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        cx.run_until_parked();
        refresh_frame(cx);
        assert!(cx.debug_bounds("notice-compaction").is_none());

        chat.update(cx, |chat, cx| {
            chat.apply_notice(SessionNotice::Compacted {
                trigger: Some("auto".into()),
                pre_tokens: Some(43_134),
                post_tokens: Some(11_574),
            }, cx);
            cx.notify();
        });
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("notice-compaction").is_some(),
            "a compaction dropped part of the conversation and must leave a mark"
        );
        let text = chat.read_with(cx, |chat, _| match chat.entries.last() {
            Some(Entry::Notice { text, .. }) => text.clone(),
            other => panic!("expected a notice entry, got {other:?}"),
        });
        // Both sizes, so the reader can see how much went.
        assert!(text.contains("43k"), "{text}");
        assert!(text.contains("12k"), "{text}");
    }

    #[gpui::test]
    async fn a_long_task_notice_wraps_inside_its_row(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["composer"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        cx.run_until_parked();
        // The CLI's summary can be the agent's whole answer, not a sentence.
        let summary = "`src/limiter.ts` holds a TokenBucket class whose `take()` method \
                       refills tokens in proportion to elapsed time "
            .repeat(6);
        chat.update(cx, |chat, cx| {
            chat.apply_notice(SessionNotice::BackgroundTaskEnded { summary }, cx);
            cx.notify();
        });
        refresh_frame(cx);
        let text = cx
            .debug_bounds("notice-task-text")
            .expect("the notice text");
        let column = cx.debug_bounds("composer").expect("the composer");
        // Unwrapped, the text is as wide as the whole summary and centred, so it
        // runs off both sides of the transcript.
        assert!(
            text.left() >= column.left() && text.right() <= column.right(),
            "the notice runs off the column: {text:?} in {column:?}"
        );
    }

    #[gpui::test]
    async fn a_notice_that_lands_inside_a_reply_leaves_it_whole(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["composer"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        cx.run_until_parked();
        chat.update(cx, |chat, cx| {
            chat.streaming = true;
            chat.handle_event(sirio_chat::ChatEvent::ThoughtChunk("first the ".into()), cx);
            chat.apply_notice(SessionNotice::BackgroundTaskEnded {
                summary: "The auth agent finished.".into(),
            }, cx);
            chat.handle_event(sirio_chat::ChatEvent::ThoughtChunk("tests".into()), cx);
            let thought = chat
                .entries
                .iter()
                .position(|entry| matches!(entry, Entry::Thought { .. }));
            assert!(
                thought.is_some_and(|index| chat.thought_is_streaming(index)),
                "a notice does not settle the thought it lands under"
            );
            chat.handle_event(
                sirio_chat::ChatEvent::AgentMessageChunk("The `src/auth.".into()),
                cx,
            );
            // A background agent ends while the reply is still streaming.
            chat.apply_notice(SessionNotice::BackgroundTaskEnded {
                summary: "The server agent finished.".into(),
            }, cx);
            chat.handle_event(
                sirio_chat::ChatEvent::AgentMessageChunk("ts` agent has finished.".into()),
                cx,
            );
        });
        let (thoughts, replies, notices) = chat.read_with(cx, |chat, _| {
            let mut kinds = (Vec::new(), Vec::new(), 0);
            for entry in &chat.entries {
                match entry {
                    Entry::Thought { text, .. } => kinds.0.push(text.clone()),
                    Entry::Assistant { text, .. } => kinds.1.push(text.clone()),
                    Entry::Notice { .. } => kinds.2 += 1,
                    _ => {}
                }
            }
            kinds
        });
        // Split at the notice, each half would be parsed on its own, and the
        // second would open an inline code span on the backtick after `ts`.
        assert_eq!(thoughts, vec!["first the tests".to_owned()]);
        assert_eq!(
            replies,
            vec!["The `src/auth.ts` agent has finished.".to_owned()]
        );
        assert_eq!(notices, 2, "both notices are still in the transcript");

        // A reply the CLI starts after the turn's end is a reply of its own,
        // even with only a notice between the two.
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::TurnEnded {
                    stop_reason: "EndTurn".into(),
                },
                cx,
            );
            chat.apply_notice(SessionNotice::BackgroundTaskEnded {
                summary: "The limiter agent finished.".into(),
            }, cx);
            chat.streaming = true;
            chat.handle_event(
                sirio_chat::ChatEvent::AgentMessageChunk("All three are in.".into()),
                cx,
            );
        });
        let replies = chat.read_with(cx, |chat, _| {
            chat.entries
                .iter()
                .filter_map(|entry| match entry {
                    Entry::Assistant { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(
            replies,
            vec![
                "The `src/auth.ts` agent has finished.".to_owned(),
                "All three are in.".to_owned()
            ]
        );
    }

    #[gpui::test]
    async fn only_what_happened_to_the_conversation_survives_a_reopen(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["composer"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        cx.run_until_parked();
        chat.update(cx, |chat, cx| {
            chat.apply_notice(SessionNotice::Compacted {
                trigger: Some("auto".into()),
                pre_tokens: Some(1_000),
                post_tokens: Some(100),
            }, cx);
            chat.apply_notice(SessionNotice::BackgroundTaskEnded {
                summary: "done".into(),
            }, cx);
            chat.apply_notice(SessionNotice::RateLimited {
                status: "rejected".into(),
                window: None,
                resets_at: None,
                used_percent: None,
                limit_scope: None,
            }, cx);
            chat.apply_notice(SessionNotice::CliNotice {
                text: "Opus 5.5's safeguards stopped the response".into(),
                warning: false,
            }, cx);
            chat.apply_notice(SessionNotice::CliNotice {
                text: "A hook gave no usable answer".into(),
                warning: true,
            }, cx);
        });
        let kept: Vec<bool> = chat.read_with(cx, |chat, _| {
            chat.entries
                .iter()
                .filter(|entry| matches!(entry, Entry::Notice { .. }))
                .map(|entry| persisted_entry(entry).is_some())
                .collect()
        });
        // A compaction and a finished task are things that happened to the
        // conversation. A rate limit is a fact about the account right now,
        // and reopening the tab tomorrow under it would be a lie — the same
        // reason a rewind card is not persisted either.
        assert_eq!(kept, vec![true, true, false, true, true]);
        // The CLI's own notices are stored under their own spellings and come
        // back as the kinds they were: an `info` row is not lost on a reopen,
        // and the rate limit's `warning` is still never stored.
        let stored: Vec<String> = chat.read_with(cx, |chat, _| {
            chat.entries
                .iter()
                .filter_map(persisted_entry)
                .filter_map(|entry| match entry {
                    ChatEntry::Notice { kind, .. } => Some(kind),
                    _ => None,
                })
                .collect()
        });
        assert_eq!(stored, vec!["compaction", "task", "info", "info-warning"]);
        let restored: Vec<NoticeKind> = stored
            .into_iter()
            .map(|kind| {
                match restored_entry(ChatEntry::Notice {
                    text: "x".into(),
                    kind,
                    shell: None,
                }) {
                    Entry::Notice { kind, .. } => kind,
                    _ => unreachable!("a notice restores as a notice"),
                }
            })
            .collect();
        assert_eq!(
            restored,
            vec![
                NoticeKind::Compaction,
                NoticeKind::BackgroundTask,
                NoticeKind::Info,
                NoticeKind::InfoWarning
            ]
        );
    }

    // Failure list for the line above the composer. It is wrong if:
    // - the line is held in state but never drawn (this test reads the painted bounds);
    // - it is drawn below the composer instead of above it;
    // - a notification with no timeout of its own dies early or never goes: the default is 10 s;
    // - its timer is lost when the chat redraws;
    // - a bidi override in its text or its key reaches the snapshot raw instead of shown.
    #[gpui::test]
    async fn the_status_line_is_drawn_above_the_composer(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["composer"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        cx.run_until_parked();
        refresh_frame(cx);
        assert!(cx.debug_bounds("status-line").is_none());

        chat.update(cx, |chat, cx| {
            chat.apply_notice(
                SessionNotice::Notification {
                    key: format!("k{}", char::from_u32(0x202E).unwrap()),
                    text: format!("Stop hook error {}occurred", char::from_u32(0x202E).unwrap()),
                    priority: Some("immediate".into()),
                    color: None,
                    timeout_ms: None,
                },
                cx,
            );
            cx.notify();
        });
        refresh_frame(cx);
        let line = cx
            .debug_bounds("status-line")
            .expect("a held notification is drawn");
        let composer = cx.debug_bounds("composer").expect("the composer is drawn");
        assert!(
            line.bottom() <= composer.top(),
            "the line sits above the composer card"
        );
        let snapshot = chat.read_with(cx, |chat, _| chat.status_line.snapshot());
        let parsed: serde_json::Value = serde_json::from_str(&snapshot).expect("the snapshot is JSON");
        let text = parsed["text"].as_str().expect("the snapshot has a text");
        assert!(
            text.contains("\u{27e8}U+202E\u{27e9}") && !text.contains(char::from_u32(0x202E).unwrap()),
            "the bidi override in the text is shown, not drawn raw"
        );
        let key = parsed["key"].as_str().expect("the snapshot has a key");
        assert!(
            key.contains("\u{27e8}U+202E\u{27e9}") && !key.contains(char::from_u32(0x202E).unwrap()),
            "the bidi override in the key is shown, not stored raw in the snapshot"
        );

        cx.executor().advance_clock(std::time::Duration::from_secs(9));
        cx.run_until_parked();
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("status-line").is_some(),
            "the default timeout is not reached yet"
        );
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(1500));
        cx.run_until_parked();
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("status-line").is_none(),
            "the default timeout removed it"
        );
    }

    // Failure list: a CLI-supplied timeout reaches the platform timer uncapped, so a huge one
    // wraps or panics instead of holding the line for at most a day.
    #[gpui::test]
    async fn a_huge_notification_timeout_is_capped_at_a_day(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["composer"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        cx.run_until_parked();
        chat.update(cx, |chat, cx| {
            chat.apply_notice(
                SessionNotice::Notification {
                    key: "k".into(),
                    text: "held".into(),
                    priority: None,
                    color: None,
                    timeout_ms: Some(u64::MAX),
                },
                cx,
            );
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(23 * 60 * 60));
        cx.run_until_parked();
        assert_ne!(
            chat.read_with(cx, |chat, _| chat.status_line.snapshot()),
            "",
            "the line is still held before the cap"
        );
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(90 * 60 * 1000));
        cx.run_until_parked();
        assert_eq!(
            chat.read_with(cx, |chat, _| chat.status_line.snapshot()),
            "",
            "the cap removed it"
        );
    }

    // Failure list: the retry line is wrong if it outlives content or any end of the turn, if
    // an event that says nothing about the request clears it, if an interrupt leaves it, or
    // if its safety expiry fires early or never.
    #[gpui::test]
    async fn the_retry_line_clears_on_content_and_on_any_end(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["composer"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        cx.run_until_parked();
        let retry = |chat: &mut Chat, cx: &mut Context<Chat>| {
            chat.apply_notice(
                SessionNotice::Retrying {
                    attempt: 1,
                    max_retries: 10,
                    retry_delay_ms: 1000,
                    error: Some("overloaded".into()),
                    error_status: Some(529),
                    no_response: false,
                },
                cx,
            );
        };
        let events = || {
            vec![
                sirio_chat::ChatEvent::AgentMessageChunk("x".into()),
                sirio_chat::ChatEvent::TurnEnded {
                    stop_reason: "EndTurn".into(),
                },
                sirio_chat::ChatEvent::TransportError("gone".into()),
                sirio_chat::ChatEvent::Timeout {
                    operation: TimeoutOperation::Startup,
                    duration: std::time::Duration::from_secs(1),
                },
            ]
        };
        for event in events() {
            chat.update(cx, |chat, cx| {
                retry(chat, cx);
                assert_ne!(chat.status_line.snapshot(), "");
                chat.handle_event(event, cx);
                assert_eq!(chat.status_line.snapshot(), "", "content or an end clears the line");
            });
        }
        chat.update(cx, |chat, cx| {
            retry(chat, cx);
            chat.handle_event(
                sirio_chat::ChatEvent::OtherSessionUpdate { kind: "x".into() },
                cx,
            );
            assert_ne!(chat.status_line.snapshot(), "", "an unrelated event leaves the line");
            chat.cancel_turn(cx);
            assert_eq!(chat.status_line.snapshot(), "", "an interrupt clears the line");
        });
        // The safety expiry: the delay plus 30 s, and not before.
        chat.update(cx, |chat, cx| retry(chat, cx));
        cx.executor().advance_clock(std::time::Duration::from_secs(30));
        cx.run_until_parked();
        assert_ne!(chat.read_with(cx, |chat, _| chat.status_line.snapshot()), "");
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(1500));
        cx.run_until_parked();
        assert_eq!(chat.read_with(cx, |chat, _| chat.status_line.snapshot()), "");
    }

    #[gpui::test]
    async fn the_fast_mode_chip_draws_only_when_the_session_reports_it(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["composer"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        cx.run_until_parked();
        refresh_frame(cx);
        // An ACP session has no fast mode, and `None` is how it says so.
        // An older `claude` says the same by leaving the field out.
        assert!(cx.debug_bounds("fast-mode-chip").is_none());
        assert!(cx.debug_bounds("fast-mode-chip-blocked").is_none());

        chat.update(cx, |chat, cx| {
            chat.fast_mode = Some(FastMode {
                enabled: false,
                blocked_by: None,
            });
            cx.notify();
        });
        refresh_frame(cx);
        assert!(cx.debug_bounds("fast-mode-chip").is_some());

        // Refused: the chip stays, under its own selector, because the
        // CLI's reason needs somewhere to live. Hiding it would leave the
        // user with no answer to "where did Fast go".
        chat.update(cx, |chat, cx| {
            chat.fast_mode = Some(FastMode {
                enabled: false,
                blocked_by: Some("Unknown setting: fastMode".into()),
            });
            cx.notify();
        });
        refresh_frame(cx);
        assert!(cx.debug_bounds("fast-mode-chip-blocked").is_some());
        assert!(
            cx.debug_bounds("fast-mode-chip").is_none(),
            "a blocked chip is not also a live one"
        );
    }

    /// F-CHAT-19: above the 80% threshold the context ring renders its
    /// warning element; at 25% it does not.
    #[gpui::test]
    async fn context_ring_warns_above_eighty_percent(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["composer"]);
        pump_chat_until(cx, &chat, |chat| chat.context_usage.is_some());
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("context-ring-warning").is_some(),
            "85% usage renders the warning ring"
        );
        assert!(cx.debug_bounds("context-ring-progress").is_some());

        // The 25% fixture state renders no warning.
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            );
            configure_test_chat(&mut chat);
            chat
        });
        cx.update(|window, _| window.refresh());
        assert!(
            cx.debug_bounds("context-ring-warning").is_none(),
            "25% usage stays on the calm ring"
        );
        assert!(cx.debug_bounds("context-ring-progress").is_some());
    }

    /// An agent that never reported context usage is not an agent with an
    /// empty context. The chip used to fold "nothing arrived" into `0%`,
    /// which is the reading Pi's ACP adapter (and any adapter that sends no
    /// `usage_update`) always produced.
    ///
    /// The row carries no number at all any more, so the distinction now
    /// lives only where the number does -- in the popover, which this pins.
    #[gpui::test]
    async fn context_chip_says_unknown_rather_than_zero_when_nothing_was_reported(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            );
            chat.has_completed_turn = true;
            chat
        });
        cx.update(|window, _| window.refresh());

        let ring = cx
            .debug_bounds("context-ring")
            .expect("context ring is rendered");
        cx.simulate_click(ring.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("context-popover").is_some());
        assert!(
            cx.debug_bounds("context-usage-never-reported").is_some(),
            "the popover repeats the unknown state"
        );
        assert!(
            cx.debug_bounds("context-usage-0-of-0").is_none(),
            "the popover must not invent a 0-of-0 window"
        );
    }

    /// F-CHAT-18's merge path can produce a `ContextUsage` with token rows
    /// but no window size (the breakdown arrived, the used/size triple never
    /// did). The popover must show those real rows without dressing the
    /// missing fraction up as `0%`.
    #[gpui::test]
    async fn partial_context_usage_without_a_window_size_is_not_zero(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            );
            chat.handle_event(
                sirio_chat::ChatEvent::TokenUsageBreakdown {
                    input_tokens: 40,
                    output_tokens: 12,
                    cached_read_tokens: Some(8),
                },
                cx,
            );
            chat
        });
        cx.update(|window, _| window.refresh());

        let ring = cx
            .debug_bounds("context-ring")
            .expect("context ring is rendered");
        cx.simulate_click(ring.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(cx.debug_bounds("context-usage-unreported").is_some());
        assert!(
            cx.debug_bounds("context-usage-breakdown").is_some(),
            "the real token rows still render"
        );
        assert!(
            cx.debug_bounds("context-usage-0-of-0").is_none(),
            "the popover must not invent a 0-of-0 window"
        );
    }

    /// F-CHAT-36: an agent that exposes no models renders a plain agent
    /// badge instead of the model picker chip, and the badge opens nothing.
    #[gpui::test]
    async fn no_models_fallback_shows_a_plain_agent_badge(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (_chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::from_test_command(
                LaunchSpec::Acp(AgentCommand::new("/definitely/missing/sirio-acp-agent")),
                std::env::temp_dir(),
                cx,
            );
            chat.has_completed_turn = true;
            chat.available_models = Vec::new();
            chat
        });
        cx.update(|window, _| window.refresh());

        assert!(
            cx.debug_bounds("agent-badge").is_some(),
            "no models renders the plain agent badge"
        );
        assert!(
            cx.debug_bounds("model-chip").is_none(),
            "no models renders no picker chip"
        );
        let badge = cx.debug_bounds("agent-badge").expect("the badge is drawn");
        cx.simulate_click(badge.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("model-picker").is_none(),
            "the badge opens no picker"
        );
    }

    // ---------------------------------------------------------------
    // F-CHAT-22 (turn half), F-CHAT-23 (locations), F-CHAT-31 (diff)
    // ---------------------------------------------------------------

    /// The fold POLICY: nothing folds by itself. Every closed turn with a
    /// body is drawn in full and may be folded by the reader; a turn still
    /// being answered, or one with nothing but its own footer, never can.
    #[test]
    fn no_turn_folds_by_itself_and_every_closed_turn_can_be_folded() {
        let entries = vec![
            Entry::User {
                text: "first question".into(),
                at: None,
            },
            Entry::TurnFooter("10:00".into()),
            Entry::User {
                text: "second question".into(),
                at: None,
            },
            Entry::TurnFooter("10:01".into()),
            Entry::TurnFooter("10:02".into()),
            Entry::User {
                text: "fourth question".into(),
                at: None,
            },
        ];
        let turns = segment_turns(&entries);
        assert_eq!(turns.len(), 4, "three closed turns plus the open one");
        let foldable = (0..turns.len())
            .filter(|position| turn_is_foldable(&turns, *position))
            .collect::<Vec<_>>();
        assert_eq!(
            foldable,
            vec![0, 1],
            "the newest closed turn too, but neither the body-less one nor the open one"
        );

        let roles = turn_row_roles(&entries, &BTreeSet::new());
        assert!(
            roles
                .iter()
                .all(|role| matches!(role, TurnRowRole::Normal | TurnRowRole::Refoldable { .. })),
            "with nothing folded by the reader every row is drawn: {roles:?}"
        );
        assert_eq!(roles[1], TurnRowRole::Refoldable { turn_id: 1 });
        assert_eq!(roles[3], TurnRowRole::Refoldable { turn_id: 3 });

        let roles = turn_row_roles(&entries, &BTreeSet::from([3]));
        assert!(
            matches!(roles[2], TurnRowRole::Fold { turn_id: 3, .. }),
            "a turn the reader folded stands in for itself: {roles:?}"
        );
        assert_eq!(roles[3], TurnRowRole::Hidden);
        assert_eq!(roles[1], TurnRowRole::Refoldable { turn_id: 1 });
    }

    /// Swift's `Turn.label`: the first line of the turn's first user
    /// message, clipped to 60 characters, with a `"Turn"` fallback.
    #[test]
    fn a_fold_row_is_labelled_by_the_question_that_opened_the_turn() {
        let entries = vec![
            Entry::Assistant {
                text: "leading note".into(),
                document: parse_chat_markdown("leading note"),
                stream: None,
                meta: ReplyMeta::default(),
            },
            Entry::User {
                text: "what does this do?\nsecond line".into(),
                at: None,
            },
            Entry::TurnFooter("10:00".into()),
        ];
        let turns = segment_turns(&entries);
        assert_eq!(turn_label(&entries, &turns[0]), "what does this do?");

        let long = "x".repeat(100);
        let entries = vec![
            Entry::User {
                text: long,
                at: None,
            },
            Entry::TurnFooter("10:00".into()),
        ];
        let turns = segment_turns(&entries);
        assert_eq!(turn_label(&entries, &turns[0]).chars().count(), 60);

        let entries = vec![
            Entry::Assistant {
                text: "no question here".into(),
                document: parse_chat_markdown("no question here"),
                stream: None,
                meta: ReplyMeta::default(),
            },
            Entry::TurnFooter("10:00".into()),
        ];
        let turns = segment_turns(&entries);
        assert_eq!(turn_label(&entries, &turns[0]), "Turn");
    }

    /// F-CHAT-22, turn half, driven: nothing folds by itself — every closed
    /// turn is drawn in full, however many newer turns follow. A real click
    /// on a turn's footer folds it into one row, and a real click on that
    /// row puts the body back — without moving the rows below it.
    #[gpui::test]
    async fn a_real_click_folds_a_closed_turn_and_unfolds_it_back(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            // 0..=2 first turn, 3..=4 second, 5..=6 third, 7 still open.
            chat.push_entry(Entry::User {
                text: "first question".into(),
                at: None,
            });
            chat.push_entry(test_tool_call("step-one"));
            chat.push_entry(Entry::TurnFooter("10:00".into()));
            chat.push_entry(Entry::User {
                text: "second question".into(),
                at: None,
            });
            chat.push_entry(Entry::TurnFooter("10:01".into()));
            chat.push_entry(Entry::User {
                text: "third question".into(),
                at: None,
            });
            chat.push_entry(Entry::TurnFooter("10:02".into()));
            chat.push_entry(Entry::User {
                text: "fourth question".into(),
                at: None,
            });
            chat
        });
        refresh_frame(cx);

        assert!(
            cx.debug_bounds("turn-fold-2").is_none() && cx.debug_bounds("turn-fold-4").is_none(),
            "no turn folds by itself, however many newer turns follow it"
        );
        assert!(
            cx.debug_bounds("tool-call-toggle-1").is_some(),
            "the oldest turn's contents are drawn"
        );
        let settled_below = cx
            .debug_bounds("turn-refold-4")
            .expect("the second turn's footer is drawn");
        let footer = cx
            .debug_bounds("turn-refold-2")
            .expect("a closed turn's footer is the way to fold it");

        cx.simulate_click(footer.center(), Modifiers::none());
        cx.run_until_parked();
        refresh_frame(cx);
        let fold = cx
            .debug_bounds("turn-fold-2")
            .expect("clicking the footer folds the turn into one row");
        assert!(
            cx.debug_bounds("tool-call-toggle-1").is_none(),
            "and the folded turn's contents are not drawn at all"
        );
        assert_eq!(
            chat.read_with(cx, |chat, _| chat
                .folded_turns
                .iter()
                .copied()
                .collect::<Vec<_>>()),
            vec![2],
            "the folded turn is recorded by its footer index"
        );

        cx.simulate_click(fold.center(), Modifiers::none());
        cx.run_until_parked();
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("tool-call-toggle-1").is_some(),
            "a click on the fold row re-opens the turn in place"
        );
        assert!(
            cx.debug_bounds("turn-fold-2").is_none(),
            "and the stand-in row gives way to the real contents"
        );
        assert_eq!(
            cx.debug_bounds("turn-refold-4").map(|bounds| bounds.origin),
            Some(settled_below.origin),
            "a fold/unfold cycle leaves everything below it exactly where \
             it was -- a fold that scrolls the transcript out from under the \
             reader fails the clause as surely as one that cannot re-open"
        );
    }

    /// F-CHAT-23: a tool call's location is a control that opens the file,
    /// not a label that looks like one. Swift makes each one a
    /// `Button { appModel.openFileReference(...) }`.
    #[gpui::test]
    async fn a_real_click_on_a_tool_call_location_opens_the_file(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.push_entry(Entry::ToolCall {
                id: "read".into(),
                title: "Read lib.rs".into(),
                status: "Completed".into(),
                kind: "Read".into(),
                content: vec![],
                locations: vec![
                    ToolCallLocationInfo {
                        path: PathBuf::from("src/lib.rs"),
                        line: Some(42),
                    },
                    ToolCallLocationInfo {
                        path: PathBuf::from("src/other.rs"),
                        line: None,
                    },
                ],
                raw_input: None,
                raw_output: None,
                expanded: true,
                duration_ms: None,
            });
            chat
        });
        let opened = Rc::new(std::cell::RefCell::new(Vec::new()));
        let opened_events = opened.clone();
        cx.update(|_, cx| {
            cx.subscribe(&chat, move |_, event: &ChatEvent, _| {
                if let ChatEvent::OpenFile(path) = event {
                    opened_events.borrow_mut().push(path.clone());
                }
            })
            .detach();
        });
        refresh_frame(cx);

        let second = cx
            .debug_bounds("tool-call-location-0-1")
            .expect("a location with no line number is drawn too");
        let first = cx
            .debug_bounds("tool-call-location-0-0")
            .expect("the location link is drawn");
        cx.simulate_click(first.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_click(second.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            opened.borrow().as_slice(),
            [PathBuf::from("src/lib.rs"), PathBuf::from("src/other.rs")],
            "each location opens its own file, not the card's first one"
        );
    }

    #[test]
    fn a_diff_in_the_transcript_takes_the_column_rather_than_the_standalone_760() {
        // Ely now uses a 760px reading column; narrower panes still constrain the diff.
        assert_eq!(diff_column_width(TRANSCRIPT_WIDTH), TRANSCRIPT_WIDTH);
        assert_eq!(diff_column_width(400.0), 400.0);
    }

    /// F-CHAT-31: the diff preview's header path opens the file, its rows
    /// carry line numbers, and a real drag across a row selects its text
    /// through the transcript's own selection mechanism.
    #[gpui::test]
    async fn a_diff_preview_opens_its_file_and_its_rows_are_numbered_and_selectable(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.push_entry(Entry::ToolCall {
                id: "edit".into(),
                title: "Edit lib.rs".into(),
                status: "Completed".into(),
                kind: "Edit".into(),
                content: vec![ToolCallContentInfo::Diff(ToolCallDiff {
                    path: PathBuf::from("src/lib.rs"),
                    old_text: Some("alpha\nbravo\n".into()),
                    new_text: "alpha\nCHARLIE\n".into(),
                })],
                locations: vec![],
                raw_input: None,
                raw_output: None,
                expanded: true,
                duration_ms: None,
            });
            chat
        });
        let opened = Rc::new(std::cell::RefCell::new(Vec::new()));
        let opened_events = opened.clone();
        cx.update(|_, cx| {
            cx.subscribe(&chat, move |_, event: &ChatEvent, _| {
                if let ChatEvent::OpenFile(path) = event {
                    opened_events.borrow_mut().push(path.clone());
                }
            })
            .detach();
        });
        refresh_frame(cx);

        // Three rows: one context line, then the removed/added pair.
        for selector in [
            "tool-diff-0-0-number-0",
            "tool-diff-0-0-number-1",
            "tool-diff-0-0-number-2",
        ] {
            assert!(
                cx.debug_bounds(selector).is_some(),
                "{selector} draws a line-number gutter"
            );
        }
        assert!(
            cx.debug_bounds("tool-diff-0-0-number-3").is_none(),
            "and only those three rows exist"
        );

        let header = cx
            .debug_bounds("tool-diff-0-0-open")
            .expect("the preview's header path is drawn");
        cx.simulate_click(header.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            opened.borrow().as_slice(),
            [PathBuf::from("src/lib.rs")],
            "the diff preview's header path opens the file, as Swift's \
             ChatDiffPreviewView header Button does"
        );

        // A real press-drag-release from the removed row into the added one,
        // through the same TranscriptSelectableText element assistant prose
        // uses. Crossing rows is the part that matters: it can only work if
        // both rows are addressed in one transcript-wide coordinate space.
        let from = cx
            .debug_bounds("tool-diff-0-0-text-1")
            .expect("the removed row's text is drawn");
        let to = cx
            .debug_bounds("tool-diff-0-0-text-2")
            .expect("the added row's text is drawn");
        cx.simulate_event(MouseDownEvent {
            position: point(from.left() + px(1.0), from.center().y),
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseMoveEvent {
            position: point(to.left() + px(20.0), to.center().y),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::none(),
        });
        cx.simulate_event(MouseUpEvent {
            position: point(to.left() + px(20.0), to.center().y),
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: 1,
        });
        cx.run_until_parked();

        let selected = chat
            .read_with(cx, |chat, _| chat.selected_transcript_text())
            .expect("dragging across the diff selects text");
        // How far into "CHARLIE" 20px lands depends on the measured glyph
        // advance, which is not the claim; that the selection *crossed the
        // row boundary at all* is, because only a shared transcript-wide
        // coordinate space can express it.
        assert!(
            selected.starts_with("bravo\n") && selected.len() > "bravo\n".len(),
            "the selection runs from the removed row into the added one, in \
             one continuous transcript range -- so Ctrl+C copies exactly what \
             the highlight covers; got {selected:?}"
        );
    }

    /// F-CHAT-31: the projection `Entry::plain_text` publishes and the one
    /// `render_tool_diff` anchors its rows in are the same object. If they
    /// ever diverge a selection highlights one string and copies another.
    #[test]
    fn a_tool_call_diffs_rows_are_addressable_in_the_transcript_text() {
        let entry = Entry::ToolCall {
            id: "edit".into(),
            title: "Edit lib.rs".into(),
            status: "Completed".into(),
            kind: "Edit".into(),
            content: vec![ToolCallContentInfo::Diff(ToolCallDiff {
                path: PathBuf::from("src/lib.rs"),
                old_text: Some("alpha\nbravo\n".into()),
                new_text: "alpha\nCHARLIE\n".into(),
            })],
            locations: vec![],
            raw_input: None,
            raw_output: None,
            expanded: true,
            duration_ms: None,
        };
        let Entry::ToolCall {
            title,
            status,
            content,
            locations,
            ..
        } = &entry
        else {
            unreachable!()
        };
        let plain = tool_call_plain_text(title, status, content, locations);
        assert_eq!(plain.text(), entry.plain_text());
        let starts = plain.diff_line_starts(0, 0, 3);
        let text = plain.text();
        assert_eq!(
            starts
                .iter()
                .map(|start| text[*start..].lines().next().unwrap_or_default())
                .collect::<Vec<_>>(),
            vec!["alpha", "bravo", "CHARLIE"],
            "each drawn diff row can name its own offset in the transcript"
        );
        assert!(
            text.contains("diff: src/lib.rs"),
            "the diff still names its file in the copied transcript"
        );
    }

    /// A restored chat whose agent cannot be launched states why, in the
    /// transcript, and offers the one action that fixes it.
    ///
    /// The tab used to be dropped silently during restore: the reason went
    /// to stderr, which a desktop user never sees, so the tab was simply
    /// gone. It comes back disarmed instead — the safety rule the whole
    /// launch-resolution effort exists for is "never connect to another
    /// agent's server", and showing the tab breaks none of it.
    #[gpui::test]
    async fn an_unavailable_chat_states_the_reason_and_never_connects(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            Chat::unavailable(
                "Codex chat cannot start: it is not installed yet — install it \
                 from Settings → Agents."
                    .to_string(),
                std::env::temp_dir(),
                cx,
            )
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("chat-unavailable-banner").is_some(),
            "the reason is stated in the transcript, not on stderr"
        );
        let events = Rc::new(RefCell::new(Vec::new()));
        let collected = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&chat, move |_, event: &ChatEvent, _| {
                collected.borrow_mut().push(event.clone());
            })
            .detach();
        });
        let button = cx
            .debug_bounds("chat-open-settings")
            .expect("the box carries the way to fix it");
        cx.simulate_click(button.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            matches!(events.borrow().as_slice(), [ChatEvent::OpenSettings]),
            "the button asks the workspace to open Settings, rather than \
             merely existing: {:?}",
            events.borrow()
        );
        assert!(
            cx.debug_bounds("chat-retry").is_none(),
            "an unresolvable source has nothing to retry"
        );
        assert!(
            cx.debug_bounds("chat-error-ok").is_none(),
            "this box is the tab's whole content: dismissing it would leave \
             a chat that explains nothing and does nothing"
        );

        chat.read_with(cx, |chat, _| {
            assert!(
                chat.client.is_none() && chat.agent_launch.is_none(),
                "no process was started and no command was invented to start one"
            );
            assert!(!chat.can_send(), "the composer stays disabled");
        });
    }

    #[gpui::test]
    fn mode_selectable_is_true_with_catalog_before_first_turn(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| Chat::new(None, std::env::temp_dir(), cx));
        chat.update(cx, |chat, _| {
            chat.has_completed_turn = false;
            chat.mode_catalog = Some(ModeCatalog {
                current_id: "build".into(),
                options: vec![
                    AgentMode {
                        id: "build".into(),
                        name: "Build".into(),
                        description: None,
                    },
                    AgentMode {
                        id: "plan".into(),
                        name: "Plan".into(),
                        description: None,
                    },
                ],
                config_option_id: Some("mode".into()),
            });
        });
        assert!(
            chat.read_with(cx, |chat, _| chat.mode_selectable()),
            "mode pill should be selectable on a fresh chat when a mode catalog exists"
        );
        chat.update(cx, |chat, _| {
            chat.mode_catalog = None;
        });
        assert!(
            !chat.read_with(cx, |chat, _| chat.mode_selectable()),
            "mode pill should not be selectable without a catalog"
        );
    }

    #[gpui::test]
    fn model_control_visible_with_models_before_first_turn(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, cx) = cx.add_window_view(|_, cx| Chat::new(None, std::env::temp_dir(), cx));
        chat.update(cx, |chat, _| {
            chat.has_completed_turn = false;
            chat.available_models = vec![ModelOption {
                id: "opencode/big-pickle".into(),
                name: "Big Pickle".into(),
                description: None,
            }];
        });
        assert!(
            chat.read_with(cx, |chat, _| chat.model_control_visible()),
            "model control should be visible on a fresh chat with models"
        );
        chat.update(cx, |chat, _| {
            chat.available_models.clear();
        });
        assert!(
            !chat.read_with(cx, |chat, _| chat.model_control_visible()),
            "model control should be hidden when no models"
        );
    }

    /// The two events a real secondary click delivers, in order — gpui
    /// does not synthesize the up from the down.
    pub(super) fn right_click(cx: &mut VisualTestContext, position: gpui::Point<Pixels>) {
        cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
    }

    /// Chooses a row of the composer's context menu and lets the menu leave.
    /// A closing menu draws nothing (`render_composer_context_menu` returns an
    /// empty element for it), so it is out of the frame and off the pointer at
    /// once; the clock is still moved past the exit timer so the popup state
    /// itself is reaped.
    fn choose_composer_context_item(cx: &mut VisualTestContext, selector: &'static str) {
        let row = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is offered"));
        cx.simulate_click(row.center(), Modifiers::none());
        cx.run_until_parked();
        cx.cx
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        refresh_frame(cx);
    }

    /// The composer's secondary-click menu carries Cut / Copy / Paste, and
    /// each acts on the field: Copy writes the selection, Cut removes it
    /// after writing it, Paste inserts the clipboard at the caret.
    #[gpui::test]
    async fn composer_right_click_menu_offers_cut_copy_paste_on_the_field(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        chat.update(cx, |chat, _| configure_test_chat(chat));
        refresh_frame(cx);

        focus_and_type(cx, "hello menu");
        // Select-all is Ely's own binding, and `ely::init` registers it
        // per platform: cmd-a on macOS, ctrl-a everywhere else. The test has
        // to press the chord this build actually bound — cmd-a on Windows
        // selects nothing, and Ely's `Copy` writes nothing for an empty
        // selection, so the menu would be exercised against no selection at
        // all. Same shape as `file_view.rs`'s Markdown-toolbar test.
        #[cfg(target_os = "macos")]
        cx.simulate_keystrokes("cmd-a");
        #[cfg(not(target_os = "macos"))]
        cx.simulate_keystrokes("ctrl-a");
        cx.run_until_parked();

        let input = cx
            .debug_bounds("composer-input")
            .expect("the field is drawn");
        let click = input.center();
        right_click(cx, click);
        let menu = cx
            .debug_bounds("composer-context-menu")
            .expect("right-click on the composer draws its context menu");
        // At the pointer horizontally; vertically the composer sits at the
        // window's bottom edge, so the popup's snapping inside the window may lift the
        // menu up over the pointer rather than hang it below.
        assert!(
            (menu.left() - click.x).abs() <= px(8.0)
                && menu.top() <= click.y + px(8.0)
                && menu.bottom() >= click.y - px(8.0),
            "the menu opens at the pointer: menu={menu:?} click={click:?}"
        );
        for item in [
            "composer-context-cut",
            "composer-context-copy",
            "composer-context-paste",
        ] {
            assert!(cx.debug_bounds(item).is_some(), "{item} is offered");
        }

        choose_composer_context_item(cx, "composer-context-copy");
        assert_eq!(
            cx.cx.read_from_clipboard().and_then(|item| item.text()),
            Some("hello menu".into()),
            "Copy writes the field's selection"
        );
        assert!(
            cx.debug_bounds("composer-context-menu").is_none(),
            "choosing an item closes the menu"
        );
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "hello menu",
            "Copy leaves the draft alone"
        );

        cx.cx
            .write_to_clipboard(ClipboardItem::new_string("stale".into()));
        right_click(cx, click);
        choose_composer_context_item(cx, "composer-context-cut");
        assert_eq!(
            cx.cx.read_from_clipboard().and_then(|item| item.text()),
            Some("hello menu".into()),
            "Cut writes the selection"
        );
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "",
            "Cut removes the selection from the draft"
        );

        cx.cx
            .write_to_clipboard(ClipboardItem::new_string("pasted text".into()));
        let input = cx
            .debug_bounds("composer-input")
            .expect("the field is drawn");
        right_click(cx, input.center());
        choose_composer_context_item(cx, "composer-context-paste");
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "pasted text",
            "Paste inserts the clipboard text into the draft"
        );
    }

    /// Paste with a picture on the clipboard attaches it exactly like the
    /// "+" picker does, and Send carries that attachment to the agent as an
    /// ACP image block — the fixture names every block it received back.
    #[gpui::test]
    async fn pasting_an_image_into_the_composer_attaches_it_and_sends_it_to_the_agent(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = chat_view(cx, &["echo-blocks"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        chat.update(cx, |chat, _| configure_test_chat(chat));
        refresh_frame(cx);

        let bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        cx.cx
            .write_to_clipboard(ClipboardItem::new_image(&gpui::Image {
                format: gpui::ImageFormat::Png,
                bytes: bytes.clone(),
                id: 7,
            }));
        let composer = cx.debug_bounds("composer").expect("the composer is drawn");
        cx.simulate_click(composer.center(), Modifiers::none());
        cx.run_until_parked();
        // `PasteComposer` is bound per platform in `Chat::bind_keys` (cmd-v
        // on macOS, ctrl-v elsewhere, matching Ely's own `Paste`), so press
        // the chord this build bound: cmd-v resolves to no binding on Windows
        // and the picture never reaches `paste_clipboard_image`.
        #[cfg(target_os = "macos")]
        cx.simulate_keystrokes("cmd-v");
        #[cfg(not(target_os = "macos"))]
        cx.simulate_keystrokes("ctrl-v");
        cx.run_until_parked();
        refresh_frame(cx);

        use base64::Engine as _;
        let expected = base64::engine::general_purpose::STANDARD.encode(&bytes);
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.attachments.clone()),
            vec![ImageAttachment {
                mime_type: "image/png".into(),
                base64_data: expected,
            }],
            "a pasted picture becomes an image attachment"
        );
        assert!(
            cx.debug_bounds("attachment-chip-0").is_some(),
            "the pasted picture is drawn as a chip"
        );
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.draft_text()),
            "",
            "a picture paste inserts no text"
        );

        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        pump_chat_until(cx, &chat, |chat| {
            chat.entries.iter().any(|entry| {
                matches!(entry, Entry::Assistant { text, .. } if text.contains("image(image/png)"))
            })
        });
        assert!(
            chat.read_with(&cx.cx, |chat, _| chat.attachments.is_empty()),
            "Send consumes the pasted attachment"
        );
    }

    /// The assistant's rendered markdown is part of the transcript's one
    /// selection: a drag across it selects its visible text, and the copy
    /// reads that text — not the markdown source, which is what the
    /// message's Copy button is for.
    #[gpui::test]
    async fn dragging_across_an_assistant_response_selects_its_visible_text(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.push_entry(Entry::Assistant {
                text: "hello **bold** world".into(),
                document: parse_chat_markdown("hello **bold** world"),
                stream: None,
                meta: ReplyMeta::default(),
            });
            chat
        });
        refresh_frame(cx);

        let response = cx
            .debug_bounds("assistant-response-0")
            .expect("the response is drawn");
        let y = response.top() + px(8.0);
        let start = point(response.left() + px(1.0), y);
        // Well past the short paragraph's last glyph, on its first line: the
        // action row sits below the reply, out of the drag's way.
        let end = point(response.left() + px(250.0), y);
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.selected_transcript_text()),
            Some("hello bold world".into()),
            "the drag selects the response's visible text"
        );

        cx.simulate_keystrokes("cmd-c");
        cx.run_until_parked();
        assert_eq!(
            cx.cx.read_from_clipboard().and_then(|item| item.text()),
            Some("hello bold world".into()),
            "Cmd+C copies what the drag selected"
        );
    }

    /// Right-click on the transcript draws its Copy / Select All menu, and
    /// each acts on the transcript selection: Copy reads it through the
    /// same path as the chord, Select All selects everything.
    #[gpui::test]
    async fn transcript_right_click_menu_copies_and_selects_all(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        cx.update(init);
        let (chat, cx) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(
                Some(LaunchSpec::Acp(AgentCommand::new(
                    "/definitely/missing/sirio-acp-agent",
                ))),
                std::env::temp_dir(),
                cx,
            );
            chat.push_entry(Entry::Assistant {
                text: "hello **bold** world".into(),
                document: parse_chat_markdown("hello **bold** world"),
                stream: None,
                meta: ReplyMeta::default(),
            });
            chat
        });
        refresh_frame(cx);

        let response = cx
            .debug_bounds("assistant-response-0")
            .expect("the response is drawn");
        let y = response.top() + px(8.0);
        let start = point(response.left() + px(1.0), y);
        let end = point(response.left() + px(250.0), y);
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.selected_transcript_text()),
            Some("hello bold world".into()),
            "the drag selects before the menu is opened"
        );

        right_click(cx, end);
        refresh_frame(cx);
        assert!(
            cx.debug_bounds("transcript-context-menu").is_some(),
            "right-click on the transcript draws its context menu"
        );
        assert!(cx.debug_bounds("transcript-context-copy").is_some());
        assert!(cx.debug_bounds("transcript-context-select-all").is_some());

        choose_composer_context_item(cx, "transcript-context-copy");
        assert_eq!(
            cx.cx.read_from_clipboard().and_then(|item| item.text()),
            Some("hello bold world".into()),
            "Copy writes the transcript selection"
        );
        assert!(
            cx.debug_bounds("transcript-context-menu").is_none(),
            "choosing an item closes the menu"
        );

        // Select All path: clear the selection, then let the menu rebuild it.
        chat.update(cx, |chat, _| {
            chat.transcript_selection = None;
        });
        right_click(cx, end);
        refresh_frame(cx);
        choose_composer_context_item(cx, "transcript-context-select-all");
        let full = chat.read_with(&cx.cx, |chat, _| chat.transcript_text());
        assert_eq!(
            chat.read_with(&cx.cx, |chat, _| chat.selected_transcript_text()),
            Some(full),
            "Select All selects the whole transcript"
        );
    }

    // --- the chat's trace, and revealing the transcript entry of a span ---

    use trace::TurnState;

    fn trace_started() -> sirio_chat::ChatEvent {
        sirio_chat::ChatEvent::Trace(TraceEvent::TurnStarted {
            at: std::time::Instant::now(),
        })
    }

    fn trace_ended() -> sirio_chat::ChatEvent {
        sirio_chat::ChatEvent::Trace(TraceEvent::TurnEnded {
            at: std::time::Instant::now(),
            outcome: TurnOutcome::Done,
            measured_ms: None,
            cost_usd: None,
            tokens: None,
        })
    }

    fn trace_span(id: &str, parent: Option<&str>, kind: SpanKind) -> sirio_chat::ChatEvent {
        sirio_chat::ChatEvent::Trace(TraceEvent::SpanStarted {
            id: id.into(),
            parent: parent.map(str::to_string),
            kind,
            name: id.into(),
            detail: String::new(),
            model: None,
            at: std::time::Instant::now(),
        })
    }

    fn trace_wait(span: &str, request_id: u64) -> sirio_chat::ChatEvent {
        sirio_chat::ChatEvent::Trace(TraceEvent::WaitStarted {
            span: Some(span.into()),
            request_id,
            at: std::time::Instant::now(),
        })
    }

    fn push_answer(chat: &mut Chat, text: &str) {
        chat.push_entry(Entry::Assistant {
            document: parse_chat_markdown(text),
            text: text.into(),
            stream: None,
            meta: ReplyMeta::default(),
        });
    }

    pub(super) fn push_answers(chat: &mut Chat, count: usize) {
        for line in 0..count {
            push_answer(chat, &format!("answer line {line}"));
        }
    }

    /// Lays the chat out in a pane too short for its entries, so a scroll
    /// position means something.
    ///
    /// 250px tall: the composer band takes less of the pane than the card and
    /// its margins did, and the scroll tests were laid out against a transcript
    /// viewport of about one row.
    pub(super) fn lay_out_short(cx: &mut VisualTestContext) {
        cx.simulate_resize(size(px(600.0), px(250.0)));
        refresh_frame(cx);
    }

    pub(super) fn top_entry(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> usize {
        chat.read_with(cx, |chat, _| chat.control_snapshot().first_visible_entry)
    }

    /// The failure line the latest trace turn shows on its root row.
    fn trace_failure(chat: &Chat) -> Option<String> {
        let turn = chat.trace().latest()?;
        assert_eq!(turn.state(), TurnState::Failed);
        let rows = turn.rows(&HashSet::new(), std::time::Instant::now());
        rows.first()?.note.clone()
    }

    fn last_error_message(chat: &Chat) -> String {
        chat.entries
            .iter()
            .rev()
            .find_map(|entry| match entry {
                Entry::Error { message, .. } => Some(message.clone()),
                _ => None,
            })
            .expect("the transcript states the error")
    }

    #[gpui::test]
    async fn trace_events_build_the_chats_trace(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.submit_turn(
                "fix the rounding\nin the invoice total".into(),
                Vec::new(),
                Vec::new(),
                cx,
            );
            chat.handle_event(trace_started(), cx);
            chat.handle_event(trace_span("toolu_edit", None, SpanKind::Tool), cx);
        });
        chat.read_with(cx, |chat, _| {
            let turn = chat.trace().latest().expect("the prompt opened a turn");
            assert_eq!(turn.title(), "fix the rounding");
            assert_eq!(turn.index(), 1);
            assert!(chat.trace().is_running());
            let rows = turn.rows(&HashSet::new(), std::time::Instant::now());
            assert_eq!(rows.len(), 2, "the root and the tool the turn ran");
        });

        chat.update(cx, |chat, cx| {
            chat.handle_event(trace_ended(), cx);
            chat.submit_turn("now the tests".into(), Vec::new(), Vec::new(), cx);
            chat.handle_event(trace_started(), cx);
        });
        chat.read_with(cx, |chat, _| {
            let latest = chat.trace().latest().expect("a second turn");
            assert_eq!((latest.index(), latest.title()), (2, "now the tests"));
            let first = chat.trace().turn(1).expect("the first turn is kept");
            assert_eq!(first.title(), "fix the rounding");
        });
    }

    #[gpui::test]
    async fn a_transport_error_ends_the_running_trace_turn_failed(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.submit_turn("go".into(), Vec::new(), Vec::new(), cx);
            chat.handle_event(trace_started(), cx);
            // The one message the transcript rewrites before it shows it.
            chat.handle_event(
                sirio_chat::ChatEvent::TransportError("claude requires authentication".into()),
                cx,
            );
        });
        chat.read_with(cx, |chat, _| {
            let shown = last_error_message(chat);
            assert!(shown.contains("Sign in from a terminal"), "{shown}");
            assert_eq!(
                trace_failure(chat).as_deref(),
                Some(shown.as_str()),
                "the trace gives the reason the transcript gives"
            );
            assert!(!chat.trace().is_running());
        });
    }

    #[gpui::test]
    async fn a_timeout_ends_the_running_trace_turn_failed(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            chat.submit_turn("go".into(), Vec::new(), Vec::new(), cx);
            chat.handle_event(trace_started(), cx);
            chat.handle_event(
                sirio_chat::ChatEvent::Timeout {
                    operation: TimeoutOperation::Startup,
                    duration: std::time::Duration::from_secs(30),
                },
                cx,
            );
        });
        chat.read_with(cx, |chat, _| {
            let shown = last_error_message(chat);
            assert!(shown.contains("timed out after 30.0s"), "{shown}");
            assert_eq!(trace_failure(chat).as_deref(), Some(shown.as_str()));
        });
    }

    #[gpui::test]
    async fn a_disconnect_ends_the_running_trace_turn_failed(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        chat.update(cx, |chat, cx| {
            chat.streaming = true;
            chat.handle_event(trace_started(), cx);
            // What the event loop does when the channel closes with no
            // terminal event.
            chat.event_source_closed(cx);
        });
        chat.read_with(cx, |chat, _| {
            assert!(chat.client.is_none());
            let shown = last_error_message(chat);
            assert_eq!(shown, DISCONNECTED_MESSAGE);
            assert_eq!(trace_failure(chat).as_deref(), Some(shown.as_str()));
        });
    }

    #[gpui::test]
    async fn revealing_a_span_scrolls_to_its_entry_and_stops_following(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        let row = chat.update(cx, |chat, cx| {
            chat.submit_turn("run the build".into(), Vec::new(), Vec::new(), cx);
            chat.handle_event(trace_started(), cx);
            chat.handle_event(trace_span("toolu_build", None, SpanKind::Tool), cx);
            push_answer(chat, "starting the build");
            // Alone between two replies: a run of tool calls draws as one
            // box at its last entry, which would hide a wrong index.
            chat.push_entry(test_tool_call("toolu_build"));
            let row = chat.entries.len() - 1;
            push_answers(chat, 40);
            cx.notify();
            row
        });
        lay_out_short(cx);
        assert!(chat.read_with(cx, |chat, _| chat.list_state.is_following_tail()));
        assert!(top_entry(&chat, cx) > row, "the tail is far below the row");

        chat.update(cx, |chat, cx| chat.reveal_span(1, "toolu_build", cx));
        refresh_frame(cx);
        assert_eq!(top_entry(&chat, cx), row);
        assert!(
            !chat.read_with(cx, |chat, _| chat.list_state.is_following_tail()),
            "a reveal must not be undone by the next line"
        );
    }

    pub(super) fn bottom_entry(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> usize {
        chat.read_with(cx, |chat, _| chat.control_snapshot().last_visible_entry)
    }

    #[gpui::test]
    async fn the_snapshot_names_the_last_entry_the_list_drew(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        chat.update(cx, |chat, cx| {
            push_answers(chat, 40);
            cx.notify();
        });
        let count = chat.read_with(cx, |chat, _| chat.entries.len());
        // A pane that shows several rows of the forty, and not all of them.
        cx.simulate_resize(size(px(600.0), px(700.0)));
        refresh_frame(cx);
        assert_eq!(
            bottom_entry(&chat, cx),
            count - 1,
            "following the tail, the list draws down to the last row"
        );
        assert!(top_entry(&chat, cx) > 0, "and a short pane has scrolled off the first rows");

        chat.update(cx, |chat, _| {
            chat.list_state.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(0.0),
            });
        });
        refresh_frame(cx);
        let (top, bottom) = (top_entry(&chat, cx), bottom_entry(&chat, cx));
        assert_eq!(top, 0);
        assert!(
            bottom > top && bottom < count - 1,
            "at the top a short pane draws some rows and not the last (drew {top}..={bottom} of {count})"
        );
    }

    #[gpui::test]
    async fn a_revealed_card_at_the_end_is_on_screen_between_the_first_and_last_entry(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = offline_chat_view(cx);
        let permission = chat.update(cx, |chat, cx| {
            chat.submit_turn("deploy it".into(), Vec::new(), Vec::new(), cx);
            chat.handle_event(trace_started(), cx);
            chat.handle_event(trace_span("toolu_deploy", None, SpanKind::Tool), cx);
            chat.handle_event(trace_wait("toolu_deploy", 42), cx);
            push_answers(chat, 40);
            // A permission waiting is the last thing in the transcript.
            chat.push_entry(open_question_with_free_text(42));
            cx.notify();
            chat.entries.len() - 1
        });
        lay_out_short(cx);
        chat.update(cx, |chat, _| {
            chat.list_state.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: px(0.0),
            });
        });
        refresh_frame(cx);
        assert!(
            bottom_entry(&chat, cx) < permission,
            "before the reveal the card is below the list's last row"
        );

        chat.update(cx, |chat, cx| chat.reveal_wait(42, cx));
        refresh_frame(cx);
        let (top, bottom) = (top_entry(&chat, cx), bottom_entry(&chat, cx));
        assert!(
            top <= permission && permission <= bottom,
            "the reveal put the card on screen: drew {top}..={bottom}, the card is entry {permission}"
        );
    }

    #[gpui::test]
    async fn revealing_a_span_nested_in_a_subagent_task_reveals_its_container(
        cx: &mut TestAppContext,
    ) {
        let nested_call = |id: &str| SubagentToolCall {
            id: id.into(),
            title: "grep".into(),
            status: "Completed".into(),
            kind: "Search".into(),
            content: vec![],
            locations: vec![],
            expanded: false,
            duration_ms: None,
            agent: None,
        };
        let task = |id: &str, calls: Vec<SubagentToolCall>| Entry::SubagentTask {
            id: id.into(),
            title: "Explore".into(),
            status: "Completed".into(),
            parts: calls.into_iter().map(SubagentPart::Call).collect(),
            expanded: false,
            by_parent: false,
            duration_ms: None,
        };
        let (chat, cx) = offline_chat_view(cx);
        let (container, agent) = chat.update(cx, |chat, cx| {
            chat.submit_turn("audit the crate".into(), Vec::new(), Vec::new(), cx);
            chat.handle_event(trace_started(), cx);
            // A main-thread tool that the transcript drew inside a task card,
            chat.handle_event(trace_span("toolu_grep", None, SpanKind::Tool), cx);
            // and a subagent with a tool of its own.
            chat.handle_event(trace_span("toolu_agent", None, SpanKind::Subagent), cx);
            chat.handle_event(
                trace_span("toolu_read", Some("toolu_agent"), SpanKind::Tool),
                cx,
            );
            push_answer(chat, "looking around");
            chat.push_entry(task("toolu_other", vec![nested_call("toolu_grep")]));
            let container = chat.entries.len() - 1;
            push_answers(chat, 10);
            chat.push_entry(task("toolu_agent", Vec::new()));
            let agent = chat.entries.len() - 1;
            push_answers(chat, 30);
            cx.notify();
            (container, agent)
        });
        lay_out_short(cx);

        chat.update(cx, |chat, cx| chat.reveal_span(1, "toolu_grep", cx));
        refresh_frame(cx);
        assert_eq!(top_entry(&chat, cx), container);

        chat.update(cx, |chat, cx| chat.reveal_span(1, "toolu_read", cx));
        refresh_frame(cx);
        assert_eq!(top_entry(&chat, cx), agent, "a subagent's tool reaches its Agent row");
    }

    #[gpui::test]
    async fn a_span_with_no_entry_reveals_the_turns_user_message(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        let users = chat.update(cx, |chat, cx| {
            let mut users = Vec::new();
            for (prompt, call) in [("first prompt", "msg_one"), ("second prompt", "msg_two")] {
                chat.submit_turn(prompt.into(), Vec::new(), Vec::new(), cx);
                users.push(chat.entries.len() - 1);
                chat.handle_event(trace_started(), cx);
                chat.handle_event(trace_span(call, None, SpanKind::Llm), cx);
                push_answers(chat, 20);
                chat.handle_event(trace_ended(), cx);
            }
            users
        });
        lay_out_short(cx);

        // A model call has no row of its own, and the latest turn is the one
        // on screen: the first turn's message is what tells the mapping from
        // "the latest message".
        chat.update(cx, |chat, cx| chat.reveal_span(1, "msg_one", cx));
        refresh_frame(cx);
        assert_eq!(top_entry(&chat, cx), users[0]);
        assert!(!chat.read_with(cx, |chat, _| chat.list_state.is_following_tail()));

        chat.update(cx, |chat, cx| chat.reveal_span(2, "msg_two", cx));
        refresh_frame(cx);
        assert_eq!(top_entry(&chat, cx), users[1]);

        chat.update(cx, |chat, cx| chat.reveal_span(1, "toolu_nobody_opened", cx));
        refresh_frame(cx);
        assert_eq!(top_entry(&chat, cx), users[0], "so does a span the turn never held");
    }

    #[gpui::test]
    async fn a_trace_turn_reaches_its_own_message_in_a_restored_chat(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        let fresh = chat.update(cx, |chat, cx| {
            // Three turns the trace never saw: the chat came back from disk.
            for n in 1..=3 {
                chat.push_entry(Entry::User {
                    text: format!("restored question {n}"),
                    at: None,
                });
                push_answers(chat, 8);
            }
            chat.submit_turn("fresh prompt".into(), Vec::new(), Vec::new(), cx);
            let fresh = chat.entries.len() - 1;
            chat.handle_event(trace_started(), cx);
            push_answers(chat, 20);
            fresh
        });
        lay_out_short(cx);

        chat.update(cx, |chat, cx| chat.reveal_span(1, trace::ROOT, cx));
        refresh_frame(cx);
        assert_eq!(
            top_entry(&chat, cx),
            fresh,
            "turn 1 of the trace is the fourth message of the chat"
        );
    }

    #[gpui::test]
    async fn revealing_a_wait_reaches_its_permission_entry(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        let (user, permission) = chat.update(cx, |chat, cx| {
            chat.submit_turn("deploy it".into(), Vec::new(), Vec::new(), cx);
            let user = chat.entries.len() - 1;
            chat.handle_event(trace_started(), cx);
            chat.handle_event(trace_span("toolu_deploy", None, SpanKind::Tool), cx);
            chat.handle_event(trace_wait("toolu_deploy", 42), cx);
            push_answers(chat, 12);
            chat.push_entry(open_question_with_free_text(42));
            let permission = chat.entries.len() - 1;
            push_answers(chat, 30);
            cx.notify();
            (user, permission)
        });
        lay_out_short(cx);

        chat.update(cx, |chat, cx| chat.reveal_wait(42, cx));
        refresh_frame(cx);
        assert_eq!(top_entry(&chat, cx), permission);
        assert!(!chat.read_with(cx, |chat, _| chat.list_state.is_following_tail()));

        // A request the transcript holds no card for lands on the message.
        chat.update(cx, |chat, cx| chat.reveal_wait(7, cx));
        refresh_frame(cx);
        assert_eq!(top_entry(&chat, cx), user);
    }

    #[gpui::test]
    async fn a_failed_send_ends_the_running_trace_turn_failed(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        chat.update(cx, |chat, cx| {
            // Stop listening, so that only the send can find out the agent
            // is gone: the event loop would otherwise take the client first.
            chat._event_task = None;
            chat.handle_event(trace_started(), cx);
            // The worker is gone but the chat still holds its client, as it
            // does in the moment between the death and its report.
            chat.client
                .as_mut()
                .expect("connected")
                .shutdown()
                .expect("the agent shuts down");
            chat.submit_turn("again".into(), Vec::new(), Vec::new(), cx);
        });
        chat.read_with(cx, |chat, _| {
            assert!(chat.client.is_none());
            let shown = last_error_message(chat);
            assert!(shown.starts_with("send failed:"), "{shown}");
            assert_eq!(trace_failure(chat).as_deref(), Some(shown.as_str()));
        });
    }

    /// A database at `path` with one project, its worktree `worktree`, and
    /// `tabs` in that worktree.
    fn database_with_tabs(path: &Path, tabs: &[sirio_persistence::TabRecord]) -> AppDatabase {
        use sirio_persistence::{ProjectRecord, WorktreeRecord};
        let db = AppDatabase::open(path).expect("test database");
        db.save_project(&ProjectRecord {
            id: "project".into(),
            name: "Project".into(),
            root_path: "/tmp/project".into(),
            order_idx: 0,
            color_hex: None,
            display_name: None,
            icon_kind: "icon".into(),
            icon_value: None,
            avatar_image: None,
            default_worktree_base: None,
            worktree_location_override: None,
        })
        .unwrap();
        db.save_worktree(&WorktreeRecord {
            id: "worktree".into(),
            project_id: "project".into(),
            branch: "main".into(),
            path: "/tmp/project".into(),
            order_idx: 0,
            is_primary: true,
            comment: None,
            created_at: None,
            updated_at: None,
            secondary_pane_hidden: false,
            primary_pane_collapsed: false,
        })
        .unwrap();
        db.save_tabs("worktree", tabs).unwrap();
        db
    }

    /// A chat tab with a stored past session to open and a current one.
    fn chat_with_a_past_session(
        cx: &mut TestAppContext,
        dir: &TempDir,
        past_prompts: &[&str],
    ) -> Entity<Chat> {
        use sirio_persistence::TabRecord;
        let path = dir.0.join("history.sqlite");
        let tab = |id: &str| TabRecord {
            id: id.into(),
            worktree_id: "worktree".into(),
            title: id.into(),
            kind: "chat".into(),
            agent_id: None,
            agent_session_id: None,
            order_idx: 0,
            is_active: false,
            last_event_at: None,
            closed_at: None,
        };
        let db = database_with_tabs(&path, &[tab("current-chat"), tab("past-chat")]);
        let turns = past_prompts
            .iter()
            .map(|prompt| ChatTurn {
                entries: vec![
                    ChatEntry::UserMessage {
                        text: (*prompt).into(),
                        at: None,
                    },
                    ChatEntry::TurnFooter {
                        text: "12:00".into(),
                    },
                ],
            })
            .collect();
        db.save_chat_transcript(&ChatTranscript {
            tab_id: "past-chat".into(),
            turns,
        })
        .unwrap();

        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let (chat, _) = cx.add_window_view(|_, cx| {
            let mut chat = Chat::new(None, std::env::temp_dir(), cx);
            chat.persistence = Some(ChatPersistence {
                database_path: path,
                tab_id: "current-chat".into(),
                worktree_id: "worktree".into(),
            });
            chat
        });
        chat
    }

    /// A reset with no held card, and an end for a task no card holds, change
    /// no card and write nothing: the entries may be a history session's.
    #[gpui::test]
    async fn a_reset_or_end_with_no_held_card_writes_nothing(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let chat = chat_with_a_past_session(cx, &dir, &["an older question"]);
        // What the tab holds already, unlike anything this chat would write.
        let path = dir.0.join("history.sqlite");
        let sentinel = ChatTranscript {
            tab_id: "current-chat".into(),
            turns: vec![ChatTurn {
                entries: vec![
                    ChatEntry::UserMessage {
                        text: "stored before".into(),
                        at: None,
                    },
                    ChatEntry::TurnFooter {
                        text: "12:00".into(),
                    },
                ],
            }],
        };
        AppDatabase::open(&path)
            .unwrap()
            .save_chat_transcript(&sentinel)
            .unwrap();
        chat.update(cx, |chat, cx| {
            chat.submit_turn("this session".into(), Vec::new(), Vec::new(), cx);
            notice(chat, "a", sirio_chat::SubagentItem::Opened, cx);
            chat.handle_event(started("a", "Explore", None), cx);
            // A task held for a card this transcript does not have.
            chat.background_cards.insert("gone".into(), "elsewhere".into());
            chat.reset_background_tasks(cx);
            chat.background_cards.insert("gone".into(), "elsewhere".into());
            chat.handle_event(
                sirio_chat::ChatEvent::BackgroundTask(sirio_chat::BackgroundTaskEvent::Ended {
                    task_id: "gone".into(),
                    status: "completed".into(),
                }),
                cx,
            );
            assert_eq!(card_status(chat, 1), "InProgress", "no card was held");
        });
        let stored = AppDatabase::open(&path)
            .unwrap()
            .load_chat_transcript("current-chat")
            .unwrap();
        assert!(stored == Some(sentinel), "the stored transcript was left as it was");
    }

    // Ways a held background card could fail a restored chat:
    // - the transcript saved at the turn's end stores it InProgress, and the restored
    //   row works forever (nothing restored ends its task);
    // - the fix rewrites every card, so a card that is not held loses its own status;
    // - the fix rewrites the live card too, so its task's end finds it already done.
    #[gpui::test]
    async fn a_held_background_card_is_stored_completed_and_stays_live(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let chat = chat_with_a_past_session(cx, &dir, &["an older question"]);
        chat.update(cx, |chat, cx| {
            chat.submit_turn("this session".into(), Vec::new(), Vec::new(), cx);
            notice(chat, "a", sirio_chat::SubagentItem::Opened, cx);
            chat.handle_event(started("a", "Explore", None), cx);
            chat.handle_event(
                sirio_chat::ChatEvent::BackgroundTask(sirio_chat::BackgroundTaskEvent::Started {
                    task_id: "t".into(),
                    tool_use_id: Some("a".into()),
                    task_type: None,
                    description: "Explore".into(),
                }),
                cx,
            );
            chat.handle_event(completed("a", "Completed", None), cx);
            // A card nothing holds, left running by its own launch.
            notice(chat, "b", sirio_chat::SubagentItem::Opened, cx);
            chat.handle_event(started("b", "Explore", None), cx);
            chat.handle_event(
                sirio_chat::ChatEvent::TurnEnded {
                    stop_reason: "EndTurn".into(),
                },
                cx,
            );
            assert_eq!(card_status(chat, 1), "InProgress", "the live card is still held");
        });
        let stored = AppDatabase::open(&dir.0.join("history.sqlite"))
            .unwrap()
            .load_chat_transcript("current-chat")
            .unwrap()
            .expect("the turn's end stored the transcript");
        let status_of = |wanted: &str| {
            stored
                .turns
                .iter()
                .flat_map(|turn| turn.entries.iter())
                .find_map(|entry| match entry {
                    ChatEntry::ToolCall { id, status, .. } if id == wanted => Some(status.clone()),
                    _ => None,
                })
        };
        let held = status_of("a");
        assert!(held.as_deref() == Some("Completed"), "the held card is stored Completed");
        let loose = status_of("b");
        assert!(loose.as_deref() == Some("InProgress"), "an unheld card is stored as it is");
    }

    #[gpui::test]
    async fn opening_a_history_session_clears_the_trace(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let chat = chat_with_a_past_session(cx, &dir, &["an older question"]);
        chat.update(cx, |chat, cx| {
            chat.submit_turn("this session".into(), Vec::new(), Vec::new(), cx);
            chat.handle_event(trace_started(), cx);
            chat.handle_event(trace_span("toolu_edit", None, SpanKind::Tool), cx);
        });
        assert!(chat.read_with(cx, |chat, _| chat.trace().is_running()));

        chat.update(cx, |chat, cx| {
            chat.open_chat_history_session("past-chat".into(), cx)
        });
        chat.read_with(cx, |chat, _| {
            assert!(
                matches!(
                    chat.entries.first(),
                    Some(Entry::User { text, .. }) if text == "an older question"
                ),
                "the past session replaced the transcript"
            );
            assert!(
                chat.trace().is_empty(),
                "the turns the trace holds belong to a transcript that is gone"
            );
        });
    }

    #[gpui::test]
    async fn opening_a_history_session_resyncs_the_list(cx: &mut TestAppContext) {
        let dir = TempDir::new();
        let chat = chat_with_a_past_session(cx, &dir, &["one", "two"]);
        chat.update(cx, |chat, cx| {
            for _ in 0..3 {
                push_answer(chat, "what the tab held before");
            }
            cx.notify();
        });

        chat.update(cx, |chat, cx| {
            chat.open_chat_history_session("past-chat".into(), cx)
        });
        chat.read_with(cx, |chat, _| {
            assert_eq!(chat.entries.len(), 4, "two turns of a message and a footer");
            assert_eq!(
                chat.list_state.item_count(),
                chat.entries.len(),
                "the list has one row per entry"
            );
        });
    }

    #[gpui::test]
    async fn revealing_a_member_of_a_tool_run_reveals_the_runs_box(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        let tail = chat.update(cx, |chat, cx| {
            chat.submit_turn("look around".into(), Vec::new(), Vec::new(), cx);
            chat.handle_event(trace_started(), cx);
            chat.handle_event(trace_span("toolu_a", None, SpanKind::Tool), cx);
            push_answer(chat, "three calls follow");
            // One box, drawn at the last of its calls: the others are empty
            // rows.
            for id in ["toolu_a", "toolu_b", "toolu_c"] {
                chat.push_entry(test_tool_call(id));
            }
            let tail = chat.entries.len() - 1;
            push_answers(chat, 40);
            cx.notify();
            tail
        });
        lay_out_short(cx);

        chat.update(cx, |chat, cx| chat.reveal_span(1, "toolu_a", cx));
        refresh_frame(cx);
        assert_eq!(top_entry(&chat, cx), tail);
    }

    #[gpui::test]
    async fn a_reveal_with_no_user_message_lands_on_the_last_row(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        let last = chat.update(cx, |chat, cx| {
            push_answers(chat, 40);
            // A turn the transcript holds no message for.
            chat.handle_event(trace_started(), cx);
            cx.notify();
            chat.entries.len() - 1
        });
        lay_out_short(cx);
        assert!(chat.read_with(cx, |chat, _| chat.list_state.is_following_tail()));

        chat.update(cx, |chat, cx| chat.reveal_span(1, trace::ROOT, cx));
        refresh_frame(cx);
        assert_eq!(top_entry(&chat, cx), last);
        assert!(
            !chat.read_with(cx, |chat, _| chat.list_state.is_following_tail()),
            "a reveal never does nothing"
        );
    }

    #[gpui::test]
    async fn a_trace_event_that_changes_nothing_does_not_notify(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        // What the chat starts on its own settles before anything is counted.
        refresh_frame(cx);
        let notified = Rc::new(Cell::new(0usize));
        cx.update(|_, cx| {
            let notified = notified.clone();
            cx.observe(&chat, move |_, _| notified.set(notified.get() + 1))
                .detach();
        });

        // Lines of a turn Sirio never started: the store has no turn for them.
        chat.update(cx, |chat, cx| {
            chat.handle_event(trace_span("toolu_stray", None, SpanKind::Tool), cx);
            chat.handle_event(trace_ended(), cx);
        });
        assert_eq!(notified.get(), 0, "nothing the trace shows changed");

        chat.update(cx, |chat, cx| chat.handle_event(trace_started(), cx));
        assert_eq!(notified.get(), 1, "a turn opening redraws the chat");
    }

    #[gpui::test]
    async fn the_chat_says_when_its_trace_changed_and_only_then(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        let said = Rc::new(Cell::new(0usize));
        cx.update(|_, cx| {
            let said = said.clone();
            cx.subscribe(&chat, move |_, event: &ChatEvent, _| {
                if matches!(event, ChatEvent::TraceChanged) {
                    said.set(said.get() + 1);
                }
            })
            .detach();
        });

        // Lines of a turn Sirio never started change nothing.
        chat.update(cx, |chat, cx| chat.handle_event(trace_span("toolu_stray", None, SpanKind::Tool), cx));
        assert_eq!(said.get(), 0);

        chat.update(cx, |chat, cx| chat.handle_event(trace_started(), cx));
        assert_eq!(said.get(), 1, "a turn opens");
        chat.update(cx, |chat, cx| {
            chat.handle_event(trace_span("toolu_run", None, SpanKind::Tool), cx)
        });
        assert_eq!(said.get(), 2, "a span opens");

        // The transport dies with the turn open: no `result` will end it, so
        // the chat does, and says so.
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::TransportError("the agent died".into()),
                cx,
            )
        });
        assert_eq!(said.get(), 3, "the turn ended failed");
        chat.update(cx, |chat, cx| {
            chat.handle_event(
                sirio_chat::ChatEvent::TransportError("and again".into()),
                cx,
            )
        });
        assert_eq!(said.get(), 3, "with no turn open an error changes nothing in the trace");
    }

    #[gpui::test]
    async fn a_new_conversation_forgets_the_trace_of_the_old_one(cx: &mut TestAppContext) {
        let (chat, cx) = chat_view(cx, &["plain"]);
        pump_chat_until(cx, &chat, |chat| chat.client.is_some());
        chat.update(cx, |chat, cx| {
            chat.submit_turn("a long task".into(), Vec::new(), Vec::new(), cx);
            chat.handle_event(trace_started(), cx);
            chat.handle_event(trace_span("toolu_slow", None, SpanKind::Tool), cx);
        });
        assert!(chat.read_with(cx, |chat, _| chat.trace().is_running()));

        // The old agent goes with its turn, and never says it ended.
        chat.update(cx, |chat, cx| chat.new_conversation(cx));
        chat.read_with(cx, |chat, _| {
            assert!(chat.trace().is_empty(), "no turn is left running");
        });
    }

    #[gpui::test]
    async fn a_reveal_near_the_end_stays_off_the_tail_when_the_chat_grows(
        cx: &mut TestAppContext,
    ) {
        let (chat, cx) = offline_chat_view(cx);
        let permission = chat.update(cx, |chat, cx| {
            chat.submit_turn("deploy it".into(), Vec::new(), Vec::new(), cx);
            chat.handle_event(trace_started(), cx);
            chat.handle_event(trace_span("toolu_deploy", None, SpanKind::Tool), cx);
            chat.handle_event(trace_wait("toolu_deploy", 42), cx);
            push_answers(chat, 40);
            // A permission waiting is the last thing in the transcript.
            chat.push_entry(open_question_with_free_text(42));
            let permission = chat.entries.len() - 1;
            push_answer(chat, "waiting on you");
            cx.notify();
            permission
        });
        lay_out_short(cx);

        chat.update(cx, |chat, cx| chat.reveal_wait(42, cx));
        refresh_frame(cx);
        assert_eq!(top_entry(&chat, cx), permission, "the list keeps its logical top");
        assert!(!chat.read_with(cx, |chat, _| chat.list_state.is_following_tail()));

        // The agent keeps writing, as one waiting on its own tool does.
        chat.update(cx, |chat, cx| {
            push_answer(chat, "another line");
            cx.notify();
        });
        refresh_frame(cx);
        assert!(
            !chat.read_with(cx, |chat, _| chat.list_state.is_following_tail()),
            "a new line must not take the reader back down"
        );
        assert!(
            chat.read_with(cx, |chat, _| chat.list_state.bounds_for_item(permission).is_some()),
            "the revealed card is still drawn"
        );
    }

    #[gpui::test]
    async fn revealing_an_entry_of_a_folded_turn_unfolds_that_turn(cx: &mut TestAppContext) {
        let (chat, cx) = offline_chat_view(cx);
        let (footer, row) = chat.update(cx, |chat, cx| {
            chat.submit_turn("the old turn".into(), Vec::new(), Vec::new(), cx);
            chat.handle_event(trace_started(), cx);
            chat.handle_event(trace_span("toolu_old", None, SpanKind::Tool), cx);
            push_answer(chat, "before");
            chat.push_entry(test_tool_call("toolu_old"));
            let row = chat.entries.len() - 1;
            push_answer(chat, "after");
            chat.handle_event(trace_ended(), cx);
            chat.push_entry(Entry::TurnFooter("12:00".into()));
            let footer = chat.entries.len() - 1;
            chat.submit_turn("the later turn".into(), Vec::new(), Vec::new(), cx);
            push_answers(chat, 30);
            // The reader folded the old turn away.
            chat.toggle_turn_folded(footer, cx);
            (footer, row)
        });
        lay_out_short(cx);
        assert!(chat.read_with(cx, |chat, _| chat.folded_turns.contains(&footer)));

        chat.update(cx, |chat, cx| chat.reveal_span(1, "toolu_old", cx));
        refresh_frame(cx);
        assert!(
            chat.read_with(cx, |chat, _| chat.folded_turns.is_empty()),
            "a row folded out of sight cannot be revealed"
        );
        assert_eq!(top_entry(&chat, cx), row);
    }
}
