//! The records the persistence layer stores: projects, worktrees, tabs,
//! application settings and sidebar state.
//!
//! These are plain value types, deliberately separate from the domain types
//! in `sirio_project` — exactly as the Swift app keeps `ProjectRecord`
//! separate from `Project`. Ids are opaque strings (the Swift app uses UUID
//! strings; callers own the format). Column names are snake_case; the data
//! mirrors what the Swift `SirioPersistence` package persists.

use crate::agent_ref::AgentRef;
use std::path::Path;

/// Returns the persistent identity for a worktree.
///
/// The project id scopes the identity and the canonical worktree path makes
/// it independent of Git's mutable `worktree list` ordering. FNV-1a is used
/// here because it is deterministic across processes and platforms, matching
/// the existing project-id convention in the application.
pub fn stable_worktree_id(project_id: &str, path: &Path) -> String {
    let canonical_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in canonical_path.to_string_lossy().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{project_id}-wt-{hash:016x}")
}

/// A project the user added, as persisted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectRecord {
    /// Opaque stable id (a UUID string in the Swift app).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Absolute path of the project root.
    pub root_path: String,
    /// Position in the sidebar, 0-based; maintained by the save functions.
    pub order_idx: i64,
    /// Per-project settings the Swift layer keeps.
    pub color_hex: Option<String>,
    pub display_name: Option<String>,
    /// Icon presentation: "avatar" | "icon" | "emoji" (Swift `IconKind`).
    pub icon_kind: String,
    pub icon_value: Option<String>,
    pub avatar_image: Option<Vec<u8>>,
    pub default_worktree_base: Option<String>,
    pub worktree_location_override: Option<String>,
}

impl ProjectRecord {
    /// A project with the default icon presentation ("icon", like Swift's
    /// `IconKind.icon`).
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        root_path: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            root_path: root_path.into(),
            order_idx: 0,
            color_hex: None,
            display_name: None,
            icon_kind: "icon".to_string(),
            icon_value: None,
            avatar_image: None,
            default_worktree_base: None,
            worktree_location_override: None,
        }
    }
}

/// A git worktree of a project, as persisted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeRecord {
    /// Opaque stable id.
    pub id: String,
    /// The project this worktree belongs to.
    pub project_id: String,
    /// Branch label (the Swift app falls back to "main" for the primary
    /// checkout of a detached HEAD).
    pub branch: String,
    /// Absolute path of the checkout.
    pub path: String,
    /// Position within the project's worktree list, 0-based.
    pub order_idx: i64,
    /// Whether this is the primary checkout (git main worktree).
    pub is_primary: bool,
    /// User-authored sidebar note for this worktree.
    pub comment: Option<String>,
    /// Whether this worktree's Secondary centre pane is hidden (v19).
    ///
    /// Stored, not derived: the pane is part of the layout whether or not it
    /// holds tabs, and the one thing that cannot be derived is the user
    /// having hidden it with the keyboard toggle. `false` — visible — is the
    /// default, for a new worktree and for every worktree that predates the
    /// column.
    pub secondary_pane_hidden: bool,
    /// Whether this worktree's Primary centre half is collapsed to the rail
    /// (v25). `false` — expanded — is the default, for a new worktree and for
    /// every worktree that predates the column.
    pub primary_pane_collapsed: bool,
    /// Creation time as Unix milliseconds, when known.
    pub created_at: Option<i64>,
    /// Last update time as Unix milliseconds, when known.
    pub updated_at: Option<i64>,
}

impl WorktreeRecord {
    pub fn new(
        id: impl Into<String>,
        project_id: impl Into<String>,
        branch: impl Into<String>,
        path: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            project_id: project_id.into(),
            branch: branch.into(),
            path: path.into(),
            order_idx: 0,
            is_primary: false,
            comment: None,
            created_at: None,
            updated_at: None,
            secondary_pane_hidden: false,
            primary_pane_collapsed: false,
        }
    }
}

/// A tab's unread mark and whether its session was running, as persisted (v26).
/// Written only by `AppDatabase::set_tab_attention`; a tab that never had one
/// reads as the default (seen, idle).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabAttention {
    /// The session stopped while it was not on screen and has not been seen.
    pub unread: bool,
    /// The session was running when the record was last written.
    pub running: bool,
}

/// One open tab inside a worktree, as persisted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabRecord {
    /// Opaque stable id.
    pub id: String,
    /// The worktree this tab lives in.
    pub worktree_id: String,
    /// The tab's title.
    pub title: String,
    /// Surface kind: "terminal" | "chat" | "browser" | "file" | "diff" | "settings" | "change_request".
    pub kind: String,
    /// Stable agent identity for chat tabs, when one has been recorded.
    //
    // Qualified since v15: `adapter:<id>` / `registry:<id>` (see
    // [`AgentRef`]). The run-time actions that select an agent know their
    // own namespace and produce the right variant; the stored value is
    // decoded once, at the DB boundary, never here.
    pub agent_id: Option<AgentRef>,
    /// The agent-side session this chat tab is continuing, when one has been
    /// recorded (Claude Code's own session id). `None` for every tab that
    /// predates the column — it is never backfilled — and for agents whose
    /// sessions Sirio does not resume.
    pub agent_session_id: Option<String>,
    /// Position in the worktree's tab strip, 0-based.
    pub order_idx: i64,
    /// Whether this tab is the active one in its worktree. At most one tab
    /// per worktree is active; saves normalize this invariant.
    pub is_active: bool,
    /// Unix milliseconds of the tab's last agent event (v20). Written only by
    /// `AppDatabase::touch_tabs`; `save_tab`/`save_tabs` never write it.
    pub last_event_at: Option<i64>,
    /// Unix milliseconds at which a closed chat was archived (v20). `None`
    /// for every open tab; set and cleared only by `archive_tab` /
    /// `unarchive_tab`.
    pub closed_at: Option<i64>,
}

impl TabRecord {
    pub fn new(
        id: impl Into<String>,
        worktree_id: impl Into<String>,
        title: impl Into<String>,
        kind: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            worktree_id: worktree_id.into(),
            title: title.into(),
            kind: kind.into(),
            agent_id: None,
            agent_session_id: None,
            order_idx: 0,
            is_active: false,
            last_event_at: None,
            closed_at: None,
        }
    }

    /// Records which agent owns this tab's chat connection. Takes an
    /// [`AgentRef`] rather than anything string-shaped on purpose: the
    /// caller knows which namespace its id came from, and a blanket
    /// `From<String>` here would silently classify a registry id as an
    /// adapter one — the exact confusion the qualified form exists to
    /// prevent.
    pub fn with_agent_id(mut self, agent_id: AgentRef) -> Self {
        self.agent_id = Some(agent_id);
        self
    }

    /// Records the agent-side session this tab is continuing, so a restart
    /// resumes the conversation rather than starting a new one beside its
    /// own transcript.
    #[must_use]
    pub fn with_agent_session_id(mut self, session_id: impl Into<String>) -> Self {
        self.agent_session_id = Some(session_id.into());
        self
    }
}

/// Opaque per-tab state owned by a surface host. The persistence layer keeps
/// the JSON opaque so the schema can store pane/layout state without knowing
/// about GPUI or terminal types.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabStateRecord {
    pub tab_id: String,
    pub state: String,
}

/// A worktree checked out from a change request (change requests C1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeRequestLinkRecord {
    pub path: String,
    pub forge: String,
    pub host: String,
    pub project: String,
    pub number: u64,
    /// The local branch the worktree was checked out on.
    pub branch: String,
}

/// The agent and surface a project's last change request hand-off used
/// (change requests C2). `agent` is empty for no agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoffChoiceRecord {
    pub project_id: String,
    pub agent: String,
    /// `terminal` or `chat`.
    pub surface: String,
}

/// The file tab's drawer for one worktree (Ely editor panels).
#[derive(Clone, Debug, PartialEq)]
pub struct EditorDrawerRecord {
    /// The worktree's path, as the sidebar spells it.
    pub worktree_path: String,
    pub open: bool,
    pub height: f32,
    /// `problems` or `search`.
    pub tab: String,
    /// Opaque to this crate: the errors the drawer already opened for.
    pub seen_errors: String,
}

/// A stored row removed from active state because its payload could not be
/// materialized. The original bytes remain available for diagnosis or recovery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuarantinedRecord {
    /// Monotonic SQLite id of the quarantine entry.
    pub id: i64,
    /// Source table or logical record kind, such as `tab_state`.
    pub record_type: String,
    /// Stable source identity when it could be decoded, otherwise a row id.
    pub record_id: String,
    /// Original serialized bytes.
    pub payload: Vec<u8>,
    /// Why the row was not materialized.
    pub reason: String,
    /// Quarantine time as Unix milliseconds.
    pub quarantined_at: i64,
}

impl TabStateRecord {
    pub fn new(tab_id: impl Into<String>, state: impl Into<String>) -> Self {
        Self {
            tab_id: tab_id.into(),
            state: state.into(),
        }
    }
}

/// One rendered chat transcript owned by a chat tab.
///
/// This is deliberately independent of ACP wire messages. The chat surface
/// maps settled protocol events into these rendered values before handing a
/// snapshot to persistence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatTranscript {
    /// Stable id of the owning chat tab.
    pub tab_id: String,
    /// Completed turns in display order, oldest first.
    pub turns: Vec<ChatTurn>,
}

/// Summary used by the chat-history browser. The activity value is Unix
/// milliseconds written when the transcript snapshot was saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatSessionSummary {
    /// Stable tab/session identity.
    pub tab_id: String,
    /// The persisted shell-tab title.
    pub title: String,
    /// The agent associated with the chat tab, when known.
    //
    // Qualified since v15: `adapter:<id>` / `registry:<id>` (see
    // [`AgentRef`] and the `TabRecord` field of the same name).
    pub agent_id: Option<AgentRef>,
    /// Number of complete turns currently retained.
    pub turn_count: usize,
    /// Last transcript save time in Unix milliseconds.
    pub last_activity: i64,
}

/// One archived chat, as the Sessions view of the sidebar lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosedChatSummary {
    /// The archived tab's id — also its transcript's key.
    pub tab_id: String,
    /// The checkout path of the worktree the chat belongs to.
    pub worktree_path: String,
    /// The tab's title when it was closed.
    pub title: String,
    /// The chat's agent, when one was recorded.
    pub agent_id: Option<AgentRef>,
    /// The agent-side session the chat was continuing, when known.
    pub agent_session_id: Option<String>,
    /// Unix milliseconds at which it was archived.
    pub closed_at: i64,
}

/// One completed rendered chat turn.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatTurn {
    /// Rendered entries in display order, oldest first.
    pub entries: Vec<ChatEntry>,
}

/// A rendered entry that can be restored without replaying ACP traffic.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChatEntry {
    /// The user's submitted prompt.
    UserMessage {
        text: String,
        /// Unix seconds of the moment the message was sent, when known.
        #[serde(default)]
        at: Option<i64>,
    },
    /// Rendered assistant prose (stored as source text, not a parsed view tree).
    AssistantMessage {
        text: String,
        /// Unix seconds of the moment the reply began, when known. Absent when unknown, so a
        /// chat saved without it keeps the shape every earlier build wrote and reads.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<i64>,
        /// The model that answered, as shown on the reply's header, when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// Rendered assistant reasoning text.
    Thought {
        text: String,
        /// Wall-clock milliseconds from the first chunk to the entry that
        /// settled the thought, when this process measured it.
        #[serde(default)]
        duration_ms: Option<u64>,
    },
    /// A tool card, including its terminal status when the turn settled.
    ToolCall {
        id: String,
        title: String,
        status: String,
        /// The tool's category (`Read`, `Edit`, `Execute`, ...), which is
        /// what labels the restored card. `None` predates the field and
        /// restores as the generic `tool` label it always did.
        #[serde(default)]
        kind: Option<String>,
        /// The files this call touched. A transcript is the record of what
        /// an agent did to a repository, and reading it back after a restart
        /// is exactly when someone is reconstructing that — so the row has
        /// to keep naming its target (#168). Empty predates the field and
        /// restores exactly as it did then, naming nothing.
        #[serde(default)]
        locations: Vec<ChatToolLocation>,
        /// Wall-clock milliseconds from the call's start to its terminal
        /// status, when this process measured it. `None` predates the field
        /// or means the call was restored before it settled.
        #[serde(default)]
        duration_ms: Option<u64>,
    },
    /// A permission card and the outcome selected by the user or agent.
    /// `title` names the tool that asked (an empty string predates the
    /// field and renders as the generic label).
    Permission {
        request_id: u64,
        #[serde(default)]
        title: String,
        options: Vec<ChatPermissionOption>,
        outcome: ChatPermissionOutcome,
    },
    /// The agent's execution plan, replaced in place as entries advance.
    Plan { entries: Vec<ChatPlanEntry> },
    /// The rendered footer that closes a completed turn.
    TurnFooter { text: String },
    /// A note about the session itself at the point it happened: a
    /// compaction, or a background task reaching its end. `kind` is the
    /// stored spelling of how it draws, kept as a string so a build that
    /// does not know a newer one restores it as a plain note instead of
    /// refusing the whole transcript.
    ///
    /// A shell block (`kind` `"shell"`) is stored as a notice too, with the
    /// run in `shell` and `text` as the plain text an older build draws in
    /// place of the block: that build ignores the key it does not know.
    Notice {
        text: String,
        kind: String,
        /// The run behind a `"shell"` notice. `None` for every other notice,
        /// and then no `shell` key is written at all.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shell: Option<ChatShellRun>,
    },
    /// A permanent error that belongs in the restored transcript.
    Error { message: String, retryable: bool },
}

/// A shell command the user ran from a chat (`!cmd`) and what came of it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatShellRun {
    /// The command line as typed, without the leading `!`.
    pub command: String,
    /// The retained output, already cut down to what is worth keeping.
    pub output: String,
    /// How many lines the command printed in all, kept or not.
    pub total_lines: u64,
    /// The shell's exit status. `None` only when the command could not start
    /// (`stopped` is then false): a run that started always has one. On Unix
    /// a signal's death is `128 + signal`, as the shell's `$?` reads it; on
    /// Windows, where Stop ends the shell with an exit code of 1, there is no
    /// such number. `-1` means the system could not say how the shell ended
    /// (a Windows exit of `0xFFFFFFFF` reads the same).
    pub exit: Option<i32>,
    /// Whether the user stopped the command.
    pub stopped: bool,
    /// Wall-clock milliseconds the command ran.
    pub duration_ms: u64,
    /// Whether the block went to the agent with a message.
    pub sent: bool,
    /// How many characters the block's output had before `output` was cut to what it holds,
    /// when it was: a block the agent was never given is stored cut to the context budget, and
    /// the text alone says only how much of it the cut removed from the stored text, never how
    /// much the command printed. `None` when `output` is all the block kept, and then no key is
    /// written; a run stored before this field existed has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_chars: Option<u64>,
}

/// One file a persisted tool call touched.
///
/// A storage-side twin of `sirio_chat::ToolCallLocationInfo`, spelled with a
/// `String` path because this crate is a dependency-free leaf and must not
/// reach for the chat types — the same reason its sibling display helpers are
/// duplicated rather than shared.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatToolLocation {
    /// The file path the call named, stored as written.
    pub path: String,
    /// Line within that file, when the agent reported one.
    #[serde(default)]
    pub line: Option<u32>,
}

/// One option rendered in a permission card.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatPermissionOption {
    /// Protocol option id used when answering the live request.
    pub id: String,
    /// Human-readable option label.
    pub name: String,
    /// Protocol-defined permission kind.
    pub kind: String,
}

/// The durable outcome of a rendered permission card.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChatPermissionOutcome {
    /// The card was persisted before the live request was answered.
    Pending,
    /// The user selected one of the offered options.
    Selected { option_id: String, label: String },
    /// The request was cancelled rather than selected.
    Cancelled,
    /// The agent or client timed out while waiting for a choice.
    TimedOut,
    /// The turn ended while the request was still unanswered, so the card
    /// is no longer answerable (F-CHAT-27).
    Expired,
}

/// One rendered row of an agent plan (F-CHAT-24).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatPlanEntry {
    /// Human-readable description of what this task aims to accomplish.
    pub content: String,
    /// Wire status: `pending`, `in_progress`, or `completed`.
    pub status: String,
}

/// Maximum sum of serialized `ChatTurn` payload bytes retained for one tab.
pub const MAX_CHAT_TRANSCRIPT_BYTES: usize = 1_048_576;

/// The app appearance, mirroring Swift's `AppAppearance` raw values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppearanceMode {
    System,
    Light,
    Dark,
}

impl AppearanceMode {
    pub fn raw(self) -> &'static str {
        match self {
            AppearanceMode::System => "system",
            AppearanceMode::Light => "light",
            AppearanceMode::Dark => "dark",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "system" => Some(AppearanceMode::System),
            "light" => Some(AppearanceMode::Light),
            "dark" => Some(AppearanceMode::Dark),
            _ => None,
        }
    }
}

/// Which view the left sidebar shows ("appearance.sidebarView").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarView {
    /// Projects, their worktrees and the worktrees' tabs.
    #[default]
    Projects,
    /// Every agent session, newest event first.
    Sessions,
}

impl SidebarView {
    pub fn raw(self) -> &'static str {
        match self {
            Self::Projects => "projects",
            Self::Sessions => "sessions",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "projects" => Some(Self::Projects),
            "sessions" => Some(Self::Sessions),
            _ => None,
        }
    }
}

/// The bezel base colour the palette's greys are tinted with. The serde
/// half of `sirio_theme::BaseColor`, kept here for the same reason
/// `AppearanceMode` is: this crate carries the storage contract and must not
/// depend on the theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BaseColor {
    #[default]
    Neutral,
    Stone,
    Zinc,
    Gray,
    Slate,
    /// Sirio's own preset: bezel's greys in a cool hue, on a lighter dark
    /// surface ladder. Not one of bezel's five, so it sits last.
    Notte,
    /// Sirio's darkest preset: no hue, and a grey ladder from pure black.
    Onice,
    /// Claude's desktop app, warm palette.
    Argilla,
    /// Claude's desktop app, `cds` palette.
    Grafite,
}

impl BaseColor {
    pub fn raw(self) -> &'static str {
        match self {
            BaseColor::Neutral => "neutral",
            BaseColor::Stone => "stone",
            BaseColor::Zinc => "zinc",
            BaseColor::Gray => "gray",
            BaseColor::Slate => "slate",
            BaseColor::Notte => "notte",
            BaseColor::Onice => "onice",
            BaseColor::Argilla => "argilla",
            BaseColor::Grafite => "grafite",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "neutral" => Some(BaseColor::Neutral),
            "stone" => Some(BaseColor::Stone),
            "zinc" => Some(BaseColor::Zinc),
            "gray" => Some(BaseColor::Gray),
            "slate" => Some(BaseColor::Slate),
            "notte" => Some(BaseColor::Notte),
            "onice" => Some(BaseColor::Onice),
            "argilla" => Some(BaseColor::Argilla),
            "grafite" => Some(BaseColor::Grafite),
            _ => None,
        }
    }
}

/// How the code editor numbers its lines. The serde half of Ely's
/// `LineNumbers`, kept here for the same reason as `BaseColor`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorLineNumbers {
    #[default]
    Absolute,
    /// Distances from the cursor's line, which shows its own number.
    Relative,
    Hidden,
}

impl EditorLineNumbers {
    pub fn raw(self) -> &'static str {
        match self {
            EditorLineNumbers::Absolute => "absolute",
            EditorLineNumbers::Relative => "relative",
            EditorLineNumbers::Hidden => "hidden",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "absolute" => Some(EditorLineNumbers::Absolute),
            "relative" => Some(EditorLineNumbers::Relative),
            "hidden" => Some(EditorLineNumbers::Hidden),
            _ => None,
        }
    }
}

/// The code editor's cursor. The serde half of Ely's `CursorShape`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorCursorShape {
    #[default]
    Line,
    Block,
    Underline,
}

impl EditorCursorShape {
    pub fn raw(self) -> &'static str {
        match self {
            EditorCursorShape::Line => "line",
            EditorCursorShape::Block => "block",
            EditorCursorShape::Underline => "underline",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "line" => Some(EditorCursorShape::Line),
            "block" => Some(EditorCursorShape::Block),
            "underline" => Some(EditorCursorShape::Underline),
            _ => None,
        }
    }
}

/// The application settings the Swift app keeps in UserDefaults, persisted
/// here as key-value rows under the *exact* Swift key names. Loading applies
/// the Swift defaults for keys that were never written, and clamps font
/// sizes into the Swift ranges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppSettings {
    /// "appearance.theme" — default: system.
    pub appearance: AppearanceMode,
    /// "appearance.uiFontSize" — default 13, clamped to 10...20.
    pub ui_font_size: i64,
    /// "appearance.fontPair" — the font pair's id, default "atkinson". Stored as written;
    /// the host maps an empty or unknown id to the default pair.
    pub font_pair: String,
    /// "appearance.terminalFontSize" — default 13, clamped to 9...24.
    pub terminal_font_size: i64,
    /// "appearance.baseColor" — default: neutral.
    pub base_color: BaseColor,
    /// "controlSocket.enabled" — default: true.
    pub control_socket_enabled: bool,
    /// "updates.enabled" — default: true. A real per-install opt-out: when
    /// false, the host does not poll, download, or show its update indicator.
    pub updates_enabled: bool,
    /// "session.resumeAgentSessions" — default: true.
    pub resume_agent_sessions: bool,
    /// "claude.ideBridge" — default: true. Whether Sirio serves Claude Code's `/ide`.
    pub claude_ide_bridge: bool,
    /// "general.autoNaming" — default: false.
    pub auto_naming: bool,
    /// "chat.limitHistory" — default: true.
    pub limit_chat_history: bool,
    /// "chat.retentionCount" — default 100, clamped to 5...500.
    pub chat_retention: i64,
    /// "worktrees.limitMounted" — default: false.
    pub limit_mounted_worktrees: bool,
    /// "worktrees.mountedCount" — default 6, clamped to 2...50.
    pub mounted_worktrees: i64,
    /// "general.summarizerAgent" — default: claude.
    pub summarizer_agent: String,
    /// "usage.claudeVisible" — default: true.
    pub claude_show_in_bar: bool,
    /// "usage.codexVisible" — default: true.
    pub codex_show_in_bar: bool,
    /// "usage.opencodeVisible" — default: false.
    pub opencode_show_in_bar: bool,
    /// "usage.ollamaVisible" — default: false.
    pub ollama_show_in_bar: bool,
    /// "usage.refreshIntervalMin" — default 5, clamped to 1...60.
    pub refresh_interval_min: i64,
    /// "usage.opencodeGo.workspaceIdOverride" — default: empty (the
    /// fetcher discovers the workspace from `/_server`). Free text, no
    /// clamp: the Swift `@AppStorage` field it mirrors is unvalidated.
    pub opencode_workspace_id_override: String,
    /// "appearance.translucency" — default: false. A Linux-rewrite-only
    /// key (F-SET-20); there is no Swift-parity `@AppStorage` field for it.
    pub translucency: bool,
    /// "appearance.sidebarWidth" — default 300, clamped to 220...480. A
    /// Linux-rewrite-only key: the Swift app's sidebar was a fixed width, so
    /// unlike every other key here this one has no `@AppStorage` antecedent.
    pub sidebar_width: i64,
    /// "appearance.rightPanelWidth" — default 240, clamped to 220...640.
    /// Linux-rewrite-only for the same reason as `sidebar_width`.
    pub right_panel_width: i64,
    /// "appearance.centerSplitRatio" — default 500, clamped to 100...900.
    /// How the centre column is shared between its two panes, in
    /// thousandths. Thousandths and not a float because `AppSettings` has no
    /// float anywhere, and `PaneEvent::SetRatio { ratio_millis }` is the
    /// in-repo precedent for this exact quantity.
    ///
    /// The range is a safety net, not the constraint: it stops a corrupt or
    /// hand-edited value driving a pane to zero width. What actually governs
    /// the split is the 320px per-pane floor applied at render.
    pub center_split_ratio: i64,
    /// "chat.composerMaxRows" — default 12, clamped to 3...120.
    pub composer_max_rows: i64,
    /// "lsp.silencedLanguages" — default: `[]`. A JSON array of language
    /// names whose install offer has been declined for good.
    ///
    /// One key holding a list rather than twenty-one booleans, and not a
    /// table of its own: for a set bounded at twenty-one short names, a
    /// migration costs more than it returns. `sirio`'s `session.rs` already
    /// stores values through `serde_json::to_string`.
    ///
    /// A stored value that does not parse as a JSON array of strings reads
    /// back as `[]`: the cost of being wrong is one more offer, where a
    /// value that cannot be read at all would poison the whole settings
    /// load.
    pub lsp_silenced_languages: String,
    /// "markdown.plantumlServer" — default: empty (off). The PlantUML server
    /// the Markdown Preview sends diagram source to when `plantuml` is not
    /// installed (design §6). Free text: the host trims it.
    pub markdown_plantuml_server: String,
    /// "forge.hosts" — default `[]`. A JSON array of `{host, forge, means}`
    /// the user decided in Settings → Git hosting or in the change request
    /// view (spec §5.2, step 1). Owned by the host's `ForgeHub`, not by the
    /// Settings snapshot: a Settings save re-applies the stored value.
    pub forge_hosts: String,
    /// "editor.minimap" — default: true.
    pub editor_minimap: bool,
    /// "editor.stickyScroll" — default: true.
    pub editor_sticky_scroll: bool,
    /// "editor.indentGuides" — default: true.
    pub editor_indent_guides: bool,
    /// "editor.rainbowBrackets" — default: true.
    pub editor_rainbow_brackets: bool,
    /// "editor.codeLens" — default: true.
    pub editor_code_lens: bool,
    /// "editor.inlayHints" — default: true.
    pub editor_inlay_hints: bool,
    /// "editor.whitespace" — default: false (whitespace is not drawn).
    pub editor_whitespace: bool,
    /// "editor.ruler" — default: false.
    pub editor_ruler: bool,
    /// "editor.rulerColumn" — default 100, clamped to 20...400.
    pub editor_ruler_column: i64,
    /// "editor.lineNumbers" — default: absolute. An unknown stored value
    /// reads back as the default.
    pub editor_line_numbers: EditorLineNumbers,
    /// "editor.cursorShape" — default: line. An unknown stored value reads
    /// back as the default.
    pub editor_cursor_shape: EditorCursorShape,
    /// "editor.tabSize" — default 4, clamped to 1...16.
    pub editor_tab_size: i64,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            appearance: AppearanceMode::System,
            ui_font_size: 13,
            font_pair: "atkinson".to_string(),
            terminal_font_size: 13,
            base_color: BaseColor::Neutral,
            control_socket_enabled: true,
            updates_enabled: true,
            resume_agent_sessions: true,
            claude_ide_bridge: true,
            auto_naming: false,
            limit_chat_history: true,
            chat_retention: 100,
            limit_mounted_worktrees: false,
            mounted_worktrees: 6,
            summarizer_agent: "claude".to_owned(),
            claude_show_in_bar: true,
            codex_show_in_bar: true,
            opencode_show_in_bar: false,
            ollama_show_in_bar: false,
            refresh_interval_min: 5,
            opencode_workspace_id_override: String::new(),
            translucency: false,
            sidebar_width: 300,
            right_panel_width: 240,
            center_split_ratio: 500,
            composer_max_rows: 12,
            lsp_silenced_languages: "[]".to_string(),
            markdown_plantuml_server: String::new(),
            forge_hosts: "[]".to_string(),
            editor_minimap: true,
            editor_sticky_scroll: true,
            editor_indent_guides: true,
            editor_rainbow_brackets: true,
            editor_code_lens: true,
            editor_inlay_hints: true,
            editor_whitespace: false,
            editor_ruler: false,
            editor_ruler_column: 100,
            editor_line_numbers: EditorLineNumbers::Absolute,
            editor_cursor_shape: EditorCursorShape::Line,
            editor_tab_size: 4,
        }
    }
}

/// The Swift keys each setting is stored under, verbatim from
/// `TillerCore/AppSettings.swift` (plus `appearance.theme` from
/// `AppAppearance`).
pub mod settings_keys {
    pub const APPEARANCE_THEME: &str = "appearance.theme";
    pub const UI_FONT_SIZE: &str = "appearance.uiFontSize";
    pub const FONT_PAIR: &str = "appearance.fontPair";
    pub const TERMINAL_FONT_SIZE: &str = "appearance.terminalFontSize";
    pub const BASE_COLOR: &str = "appearance.baseColor";
    pub const CONTROL_SOCKET_ENABLED: &str = "controlSocket.enabled";
    pub const UPDATES_ENABLED: &str = "updates.enabled";
    pub const RESUME_AGENT_SESSIONS: &str = "session.resumeAgentSessions";
    pub const CLAUDE_IDE_BRIDGE: &str = "claude.ideBridge";
    /// Not a setting of the user's: the endpoint the IDE bridge last served (`ide_bridge_endpoint`).
    pub const IDE_BRIDGE_PORT: &str = "ideBridge.port";
    pub const IDE_BRIDGE_TOKEN: &str = "ideBridge.token";
    pub const AUTO_NAMING: &str = "general.autoNaming";
    pub const LIMIT_CHAT_HISTORY: &str = "chat.limitHistory";
    pub const CHAT_RETENTION: &str = "chat.retentionCount";
    pub const LIMIT_MOUNTED_WORKTREES: &str = "worktrees.limitMounted";
    pub const MOUNTED_WORKTREES: &str = "worktrees.mountedCount";
    pub const SUMMARIZER_AGENT: &str = "general.summarizerAgent";
    pub const CLAUDE_SHOW_IN_BAR: &str = "usage.claudeVisible";
    pub const CODEX_SHOW_IN_BAR: &str = "usage.codexVisible";
    pub const OPENCODE_SHOW_IN_BAR: &str = "usage.opencodeVisible";
    pub const OLLAMA_SHOW_IN_BAR: &str = "usage.ollamaVisible";
    pub const REFRESH_INTERVAL_MIN: &str = "usage.refreshIntervalMin";
    pub const OPENCODE_WORKSPACE_ID_OVERRIDE: &str = "usage.opencodeGo.workspaceIdOverride";
    pub const TRANSLUCENCY: &str = "appearance.translucency";
    /// Linux-rewrite-only: no Swift antecedent (the Swift sidebar was fixed).
    pub const SIDEBAR_WIDTH: &str = "appearance.sidebarWidth";
    /// Linux-rewrite-only: which view the left sidebar shows.
    pub const SIDEBAR_VIEW: &str = "appearance.sidebarView";
    /// Linux-rewrite-only: no Swift antecedent.
    pub const RIGHT_PANEL_WIDTH: &str = "appearance.rightPanelWidth";
    pub const CENTER_SPLIT_RATIO: &str = "appearance.centerSplitRatio";
    pub const CHAT_COMPOSER_MAX_ROWS: &str = "chat.composerMaxRows";
    /// Linux-rewrite-only: no Swift antecedent. Holds a JSON array of
    /// language names, not a scalar — see `AppSettings::lsp_silenced_languages`.
    pub const LSP_SILENCED_LANGUAGES: &str = "lsp.silencedLanguages";
    /// Linux-rewrite-only: no Swift antecedent.
    pub const MARKDOWN_PLANTUML_SERVER: &str = "markdown.plantumlServer";
    /// Linux-rewrite-only: no Swift antecedent.
    pub const FORGE_HOSTS: &str = "forge.hosts";
    /// Linux-rewrite-only: the code editor's preferences, no Swift antecedent.
    pub const EDITOR_MINIMAP: &str = "editor.minimap";
    pub const EDITOR_STICKY_SCROLL: &str = "editor.stickyScroll";
    pub const EDITOR_INDENT_GUIDES: &str = "editor.indentGuides";
    pub const EDITOR_RAINBOW_BRACKETS: &str = "editor.rainbowBrackets";
    pub const EDITOR_CODE_LENS: &str = "editor.codeLens";
    pub const EDITOR_INLAY_HINTS: &str = "editor.inlayHints";
    pub const EDITOR_WHITESPACE: &str = "editor.whitespace";
    pub const EDITOR_RULER: &str = "editor.ruler";
    pub const EDITOR_RULER_COLUMN: &str = "editor.rulerColumn";
    pub const EDITOR_LINE_NUMBERS: &str = "editor.lineNumbers";
    pub const EDITOR_CURSOR_SHAPE: &str = "editor.cursorShape";
    pub const EDITOR_TAB_SIZE: &str = "editor.tabSize";
}

/// The Swift ranges settings values are clamped into.
pub mod settings_ranges {
    /// `AppSettings.uiFontSizeRange` was 10..=20; narrowed to 12..=18 on
    /// 2026-09-05 together with the terminal range so both steppers stop at
    /// the same legible extremes. Stored values outside it are clamped on
    /// load, so an older database keeps working.
    pub const UI_FONT_SIZE: std::ops::RangeInclusive<i64> = 12..=18;
    /// `AppSettings.terminalFontSizeRange` was 9..=24; see `UI_FONT_SIZE`.
    pub const TERMINAL_FONT_SIZE: std::ops::RangeInclusive<i64> = 12..=18;
    pub const CHAT_RETENTION: std::ops::RangeInclusive<i64> = 5..=500;
    pub const MOUNTED_WORKTREES: std::ops::RangeInclusive<i64> = 2..=50;
    pub const REFRESH_INTERVAL_MIN: std::ops::RangeInclusive<i64> = 1..=60;
    /// Linux-rewrite-only; no Swift range to mirror. The floor is 220 and
    /// not lower because that is where the sidebar's own rows stop working:
    /// below it a tab row's indentation plus its fixed marks leave nothing
    /// for the name. See `sidebar::indent_step`.
    pub const SIDEBAR_WIDTH: std::ops::RangeInclusive<i64> = 220..=480;
    /// Linux-rewrite-only; no Swift range to mirror.
    pub const RIGHT_PANEL_WIDTH: std::ops::RangeInclusive<i64> = 220..=640;
    pub const CENTER_SPLIT_RATIO: std::ops::RangeInclusive<i64> = 100..=900;
    pub const CHAT_COMPOSER_MAX_ROWS: std::ops::RangeInclusive<i64> = 3..=120;
    /// Linux-rewrite-only: the ruler's column. 20 is the narrowest a ruler
    /// is still a guide rather than a stripe; 400 is past any screen.
    pub const EDITOR_RULER_COLUMN: std::ops::RangeInclusive<i64> = 20..=400;
    /// Linux-rewrite-only: the tab width in spaces.
    pub const EDITOR_TAB_SIZE: std::ops::RangeInclusive<i64> = 1..=16;
}

/// One isolated agent-CLI account, as persisted (F-SET-15). Mirrors the
/// Swift app's `AgentAccountRecord` (`App/AgentAccountStore.swift`): a
/// named reference to an isolated config directory a provider CLI can be
/// pointed at (`CLAUDE_CONFIG_DIR`/`CODEX_HOME`-style overrides), separate
/// from the "System default" row that always exists and means "use the
/// CLI's own on-disk login, unmodified." Only `claude` and `codex` carry
/// isolated accounts in the Swift app; the Rust rewrite keeps the same
/// scope rather than inventing multi-account support the reference never
/// had for OpenCode Go / Ollama Cloud.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentAccountRecord {
    /// Opaque stable id (a UUID string in the Swift app).
    pub id: String,
    /// `"claude"` | `"codex"`.
    pub provider: String,
    /// User-facing label shown in the account row.
    pub label: String,
    /// Absolute path of this account's isolated config directory.
    pub config_dir_path: String,
    /// Unix millis, for stable oldest-first ordering (matches the Swift
    /// store's `sorted { $0.createdAt < $1.createdAt }`).
    pub created_at: i64,
}

/// Per-worktree UI state for the sidebar: which projects are expanded and
/// which worktree is selected. The Swift app keeps the selected worktree in
/// UserDefaults (`session.selectedWorktreeId`) and does not persist
/// expansion; the Rust rewrite persists both.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SidebarState {
    /// Project ids whose worktree rows are shown in the sidebar.
    pub expanded_project_ids: Vec<String>,
    /// The selected worktree, if any.
    pub selected_worktree_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_keys_match_swift_exactly() {
        assert_eq!(settings_keys::APPEARANCE_THEME, "appearance.theme");
        assert_eq!(settings_keys::UI_FONT_SIZE, "appearance.uiFontSize");
        assert_eq!(
            settings_keys::TERMINAL_FONT_SIZE,
            "appearance.terminalFontSize"
        );
        assert_eq!(
            settings_keys::CONTROL_SOCKET_ENABLED,
            "controlSocket.enabled"
        );
    }

    #[test]
    fn base_colour_round_trips_through_its_raw_value() {
        for base in [
            BaseColor::Neutral,
            BaseColor::Stone,
            BaseColor::Zinc,
            BaseColor::Gray,
            BaseColor::Slate,
            BaseColor::Notte,
            BaseColor::Onice,
            BaseColor::Argilla,
            BaseColor::Grafite,
        ] {
            assert_eq!(BaseColor::parse(base.raw()), Some(base), "{base:?}");
        }
        assert_eq!(
            BaseColor::raw(BaseColor::Neutral),
            "neutral",
            "the raw values are lower-case, like every other enum setting"
        );
        // The presets are stored under the same lower-case rule; an older
        // build reads "notte", "onice", "argilla" or "grafite" as unknown and
        // falls back to Neutral in the loader, which is the downgrade path
        // every unknown string has.
        assert_eq!(BaseColor::Notte.raw(), "notte");
        assert_eq!(BaseColor::Onice.raw(), "onice");
        assert_eq!(BaseColor::Argilla.raw(), "argilla");
        assert_eq!(BaseColor::Grafite.raw(), "grafite");
    }

    #[test]
    fn an_assistant_message_without_metadata_keeps_the_old_shape() {
        let bare = ChatEntry::AssistantMessage {
            text: "x".into(),
            at: None,
            model: None,
        };
        assert_eq!(
            serde_json::to_string(&bare).unwrap(),
            r#"{"AssistantMessage":{"text":"x"}}"#,
            "a build before the metadata reads a chat this build saved without any"
        );
        // A chat saved before the metadata has neither key.
        assert_eq!(
            serde_json::from_str::<ChatEntry>(r#"{"AssistantMessage":{"text":"x"}}"#).unwrap(),
            bare
        );
        assert_eq!(
            serde_json::from_str::<ChatEntry>(
                r#"{"AssistantMessage":{"text":"x","at":5,"model":"m"}}"#
            )
            .unwrap(),
            ChatEntry::AssistantMessage {
                text: "x".into(),
                at: Some(5),
                model: Some("m".into()),
            }
        );
    }
}
