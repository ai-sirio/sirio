//! Full-window settings surface and its small fixture model.

use crate::caret;
use crate::controls;
use crate::editor_prefs::EditorPrefs;
use crate::loading;
use crate::sidebar::icons::{Icon, IconElement, IconSize};
use crate::status_bar::{UpdateState, UpdateStatus};
use crate::text_selection::selectable_text;
use ely_gpui_component::forms::{Choice, InputEvent, Select, TextInput};
use ely_gpui_component::theme::{
    ControlSize, IconSize as ElyIconSize, TextSize, Theme as ElyTheme,
};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, FontWeight, KeyBinding,
    Hsla, KeyDownEvent, MouseButton, Render, ScrollHandle, Window, actions, div, point, prelude::*,
    px, text,
};
use sirio_agents::{AgentAvailability, DiscoveryError, try_discover_availability};
use sirio_privacy::{PermissionAction, PermissionKind, PermissionStatus};
use sirio_theme::{FontPair, Theme, ThemeMode, spacing};
use sirio_usage::{
    AgentAccountIdentity, CredentialStore, CredentialStoreError, LocalAccountState,
    OllamaCloudUsageFetcher, OpenCodeGoUsageFetcher, UsageProvider, codex_auth_file_path,
    parse_codex_identity,
};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;
use std::{collections::BTreeSet, path::PathBuf};

/// How long an account action error stays visible before it self-dismisses.
const ACCOUNT_ERROR_DISMISS: Duration = Duration::from_secs(4);

// The action bound to Escape while the summarizer picker menu is focused.
// Scoped to the menu's key context so the shell's own Escape handling is
// untouched whenever the menu is not the focused thing.
actions!(settings_summarizer, [CloseSummarizerPicker]);

/// The key context of the Appearance "Font" row. Escape is bound to `NoAction` there, so the
/// shell's global Escape binding does not fire while the row holds focus: Ely's select closes
/// its open list on Escape, and an Escape that reaches the row's wrapper (the list was already
/// closed) closes Settings, see `Settings::render_font_select`.
///
/// Between two bindings at the same depth GPUI runs the one added later, and the shell's global
/// Escape has no context (it counts as the deepest one), so the shell re-adds this binding after
/// its own: see `bind_window_keys`.
pub const FONT_SELECT_CONTEXT: &str = "SettingsFontSelect";

/// Where two controls of the Appearance page were last painted, for the debug layout read: the
/// Font select's trigger and the interface size stepper's increase button. Each is `None`
/// while the page is not drawn.
#[derive(Clone, Copy, Debug, Default)]
pub struct SettingsProbe {
    pub font: Option<gpui::Bounds<gpui::Pixels>>,
    pub font_size_up: Option<gpui::Bounds<gpui::Pixels>>,
}

#[derive(Default)]
struct ProbeRects {
    font: controls::BoundsCell,
    font_size_up: controls::BoundsCell,
}

mod agents_page;
mod editor_page;
mod git_hosting_page;
mod language_servers_page;
mod scaffold;

use editor_page::EditorInputs;
use language_servers_page::ServerStates;
use scaffold::status_dot;

/// The settings content column — the frozen 720px content column of
/// `docs/linux-rewrite/03-visual-bar-and-gpui-patterns.md` (waku
/// `CONTENT_MAX_WIDTH`). It used to be 704, a value nobody recorded; the
/// measured column is 720.
pub(crate) const CONTENT_WIDTH: f32 = 720.0;
const HEADER_HEIGHT: f32 = 40.0;
const CATEGORY_WIDTH: f32 = 200.0;
/// The header's back control: a square target holding the arrow alone. It
/// used to be a 24px-tall strip carrying a chevron and the word "Back";
/// the word is gone and the arrow is the control.
const BACK_CONTROL_SIZE: f32 = 28.0;
const DETAIL_TOP_PADDING: f32 = 15.0;
const DETAIL_BOTTOM_PADDING: f32 = 12.0;
const DETAIL_SECTION_MARGIN: f32 = 20.0;

const SEGMENTED_THEME: &[&str] = &["System", "Light", "Dark"];
/// bezel's five base colours, in its own order, then Sirio's presets: Notte,
/// Onice, and Claude's two palettes, Argilla and Grafite. Text rather than
/// swatches: the five differ by hue at chroma 0.013–0.046, which a 16px pill
/// cannot show, and the names are Tailwind's — a vocabulary a user may
/// already have.
const SEGMENTED_BASE_COLOR: &[&str] = &[
    "Neutral", "Stone", "Zinc", "Gray", "Slate", "Notte", "Onice", "Argilla", "Grafite",
];

/// The segment index of a base colour. `BaseColor::ALL` is the display order,
/// so the index is its position in that array.
fn base_color_segment(base: sirio_theme::BaseColor) -> usize {
    sirio_theme::BaseColor::ALL
        .iter()
        .position(|candidate| *candidate == base)
        .unwrap_or(0)
}

/// A host's per-line report under an install button (Install Skill, Install
/// Hooks): one selectable line per location, in the card's footnote style.
fn install_report_lines(id: &'static str, report: &str, theme: Theme) -> impl IntoElement {
    let mut lines = div()
        .id(id)
        .debug_selector(move || id.into())
        .px(px(spacing::MD))
        .py(px(spacing::XS))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .text_size(theme.typography.footnote)
        .text_color(theme.ely.fg_muted);
    for line in report.lines() {
        lines = lines.child(selectable_text(line.to_string()));
    }
    lines
}

fn settings_section(title: &'static str, card: gpui::Div, theme: Theme) -> impl IntoElement {
    div()
        .id(format!("settings-section-{title}"))
        .w_full()
        .mb(px(DETAIL_SECTION_MARGIN))
        .child(
            div()
                .pl(px(10.0))
                .mb(px(9.0))
                .text_size(theme.typography.headline)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.ely.fg)
                .child(selectable_text(title).id(format!("settings-section-title-{title}"))),
        )
        .child(card)
}

/// Settings categories in the same order as the Swift surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsCategory {
    AiProviders,
    Agents,
    LanguageServers,
    GitHosting,
    General,
    Permissions,
    Appearance,
    Editor,
}

impl SettingsCategory {
    /// The categories offered to the user, in sidebar order.
    ///
    /// Permissions contains the platform-specific privacy controls and the
    /// in-app browser's durable origin grants.
    const ALL: [Self; 8] = [
        Self::AiProviders,
        Self::Agents,
        Self::LanguageServers,
        Self::GitHosting,
        Self::General,
        Self::Permissions,
        Self::Appearance,
        Self::Editor,
    ];

    /// Returns the categories this platform can actually render.
    pub fn all() -> Vec<Self> {
        Self::ALL.to_vec()
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::AiProviders => "AI Providers",
            Self::Agents => "Agents",
            Self::LanguageServers => "Language Servers",
            Self::GitHosting => "Git Hosting",
            Self::General => "General",
            Self::Permissions => "Permissions",
            Self::Appearance => "Appearance",
            Self::Editor => "Editor",
        }
    }

    /// Parses the labels accepted by the settings socket methods.
    pub fn from_title(value: &str) -> Option<Self> {
        let normalized = value
            .trim()
            .chars()
            .map(|character| match character {
                ' ' | '_' => '-',
                character => character.to_ascii_lowercase(),
            })
            .collect::<String>();
        match normalized.as_str() {
            "ai-providers" | "aiproviders" | "providers" => Some(Self::AiProviders),
            "agents" => Some(Self::Agents),
            // The socket's `settings_category_id` writes the title back in
            // this same normalized form, so the label has to parse here.
            "language-servers" | "languageservers" | "language" => Some(Self::LanguageServers),
            "git-hosting" | "githosting" | "git" => Some(Self::GitHosting),
            "general" => Some(Self::General),
            "permissions" => Some(Self::Permissions),
            "appearance" => Some(Self::Appearance),
            "editor" => Some(Self::Editor),
            _ => None,
        }
    }

    fn glyph(self) -> Icon {
        match self {
            Self::AiProviders => Icon::Sparkles,
            Self::Agents => Icon::SquareTerminal,
            Self::LanguageServers => Icon::File,
            Self::GitHosting => Icon::PullRequest,
            Self::General => Icon::Settings,
            Self::Permissions => Icon::Shield,
            Self::Appearance => Icon::SunMoon,
            Self::Editor => Icon::Code,
        }
    }
}

/// The agent used to summarize sessions into short tab titles
/// (F-SET-05's summarizer picker). The choice is one of the five supported
/// agent CLIs; the persisted value is [`SummarizerChoice::id`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SummarizerChoice {
    Claude,
    Codex,
    OpenCode,
    Pi,
    OhMyPi,
}

impl SummarizerChoice {
    /// The choices offered by the picker, in display order.
    pub const ALL: [Self; 5] = [
        Self::Claude,
        Self::Codex,
        Self::OpenCode,
        Self::Pi,
        Self::OhMyPi,
    ];

    /// The stable agent id, used as the persisted value.
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Pi => "pi",
            Self::OhMyPi => "omp",
        }
    }

    /// The user-visible agent name.
    pub fn title(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
            Self::Pi => "Pi",
            Self::OhMyPi => "Oh-My-Pi",
        }
    }

    /// Parses a persisted agent id; anything unknown falls back to the
    /// default summarizer (Claude Code), exactly like the other persisted
    /// settings fall back to their defaults on an unparseable value.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|choice| choice.id() == value)
    }
}

/// A project-icon tint palette (F-PRJ-15). This palette remains available to
/// `project_identity`; it is unrelated to the removed per-agent settings
/// override.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentAccentColor {
    Coral,
    Amber,
    Green,
    Red,
    Blue,
    Purple,
    Gold,
    Slate,
}

impl AgentAccentColor {
    /// The choices offered by the project-icon tint picker, in display order.
    pub const ALL: [Self; 8] = [
        Self::Coral,
        Self::Amber,
        Self::Green,
        Self::Red,
        Self::Blue,
        Self::Purple,
        Self::Gold,
        Self::Slate,
    ];

    /// The stable id, used as the persisted project-icon tint value and as
    /// the picker's per-swatch element id.
    pub fn id(self) -> &'static str {
        match self {
            Self::Coral => "coral",
            Self::Amber => "amber",
            Self::Green => "green",
            Self::Red => "red",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Gold => "gold",
            Self::Slate => "slate",
        }
    }

    /// The `Theme` token this project-icon tint draws with.
    pub fn resolve(self, theme: Theme) -> Hsla {
        match self {
            Self::Coral => theme.sirio.brand_coral,
            Self::Amber => theme.ely.warning,
            Self::Green => theme.ely.success,
            Self::Red => theme.ely.danger,
            Self::Blue => theme.sirio.quantity,
            Self::Purple => theme.sirio.border_strong,
            Self::Gold => theme.ely.warning,
            Self::Slate => theme.sirio.border_strong,
        }
    }

    /// Parses a persisted project-icon tint id; anything unknown falls back
    /// to `Coral`.
    pub fn parse(value: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|choice| choice.id() == value)
            .unwrap_or(Self::Coral)
    }
}

/// The persistence-facing values owned by the settings surface.
///
/// This deliberately contains plain UI data rather than a persistence or
/// database type. The host supplies the initial snapshot and receives a new
/// one through [`Settings::on_change`].
///
/// P58: the snapshot is the *whole* persistence contract — every control
/// that holds a value the user can change flows through here, so nothing
/// the surface draws can be report-only. The five original keys keep their
/// Swift-parity names; the values added in P58 are Linux-rewrite keys (the
/// Swift app has no such settings), named after the settings report's own
/// field names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsSnapshot {
    pub theme: ThemeMode,
    /// The bundled font pair (Appearance → Interface → Font).
    pub font_pair: FontPair,
    pub interface_font_size: i32,
    pub terminal_font_size: i32,
    /// The bezel base colour the greys are tinted with (Appearance → Theme).
    pub base_color: sirio_theme::BaseColor,
    pub control_socket_enabled: bool,
    /// The control socket's resolved path, routed from the host. This is
    /// runtime state (the path the live socket listens on), not a persisted
    /// setting — the host fills it, and the surface only displays it.
    pub socket_path: String,
    /// "Resume agent sessions on launch" (F-SET-04).
    pub resume_agent_sessions: bool,
    /// "Connect Claude Code to Sirio (/ide)": whether Sirio serves Claude Code's IDE protocol.
    pub claude_ide_bridge: bool,
    /// "Auto-rename tabs and agents" (F-SET-05).
    pub auto_naming: bool,
    /// "Limit stored chats" (F-SET-06).
    pub limit_chat_history: bool,
    /// "Keep chats per worktree" (F-SET-06), 5..=500.
    pub chat_retention: i32,
    /// "Limit mounted worktrees" (F-SET-07).
    pub limit_mounted_worktrees: bool,
    /// "Keep mounted" (F-SET-07), 2..=50.
    pub mounted_worktrees: i32,
    /// The summarizer agent picker (F-SET-05), gated on `auto_naming`.
    pub summarizer_agent: SummarizerChoice,
    /// "Show in usage bar" per provider (F-SET-10), consumed by the status
    /// bar's segment visibility.
    pub claude_show_in_bar: bool,
    pub codex_show_in_bar: bool,
    pub opencode_show_in_bar: bool,
    /// "Show in usage bar" for Ollama Cloud (F-SET-13) — same contract as
    /// the three above; its cookie, like OpenCode Go's, is *not* here.
    pub ollama_show_in_bar: bool,
    /// "Refresh interval" in minutes (F-SET-10), consumed by the status
    /// bar's fetch loop.
    pub refresh_interval: i32,
    /// OpenCode Go workspace-ID override (F-SET-12): a `wrk_…` id pasted
    /// from the opencode.ai URL. Empty means the usage fetch discovers the
    /// workspace itself; the status bar routes a non-empty value into
    /// [`OpenCodeGoUsageFetcher::fetch`]. The session cookie is *not*
    /// here — secrets live in [`CredentialStore`], never the settings
    /// database.
    pub opencode_workspace_id_override: String,
    /// The Appearance screen's Translucency toggle (F-SET-20).
    pub translucency: bool,
    /// The languages whose install offer the reader declined ("Don't ask
    /// again"), as plain names. Persisted as a JSON array in one string key
    /// (`lsp.silencedLanguages`); the host owns that spelling, this crate
    /// owns the set. Settings › Language Servers is the one place an entry
    /// comes back out.
    pub lsp_silenced_languages: Vec<String>,
    /// The Markdown Preview's PlantUML server (design §6). Empty means none;
    /// the host trims it. Persisted as `markdown.plantumlServer`.
    pub plantuml_server: String,
    /// The code editor's preferences (`editor.*`). No control on this surface
    /// edits them yet; the value is carried through so a save keeps it.
    pub editor: EditorPrefs,
}

impl Default for SettingsSnapshot {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            font_pair: FontPair::DEFAULT,
            interface_font_size: 13,
            terminal_font_size: 13,
            base_color: sirio_theme::BaseColor::Neutral,
            control_socket_enabled: true,
            socket_path: String::new(),
            resume_agent_sessions: true,
            claude_ide_bridge: true,
            auto_naming: false,
            limit_chat_history: true,
            chat_retention: 100,
            limit_mounted_worktrees: false,
            mounted_worktrees: 6,
            summarizer_agent: SummarizerChoice::Claude,
            claude_show_in_bar: true,
            codex_show_in_bar: true,
            opencode_show_in_bar: false,
            ollama_show_in_bar: false,
            refresh_interval: 5,
            opencode_workspace_id_override: String::new(),
            translucency: false,
            lsp_silenced_languages: Vec::new(),
            plantuml_server: String::new(),
            editor: EditorPrefs::default(),
        }
    }
}

/// One provider row's display data, derived entirely from what discovery
/// actually found on this machine. Nothing here is a literal claim about
/// the environment — the crate answers, the surface reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderRowModel {
    pub id: &'static str,
    pub name: &'static str,
    /// The agent's own brand mark, resolved through the same
    /// [`Icon::for_agent_id`] the tab bar uses.
    pub icon: Icon,
    pub description: String,
    pub status: ProviderStatus,
    /// The resolved launch source behind this row, when known.
    pub launch: Option<sirio_registry::LaunchSource>,
    /// The version this row would launch or install (Task 9).
    pub version: Option<String>,
    /// Which transport a chat for this row opens on, when the machine has
    /// more than one way to reach it (Task 11). Only Claude has two, so
    /// only its row carries a sentence; every other row renders exactly as
    /// it did before the field existed.
    pub transport_note: Option<String>,
}

/// The honest status shown on one AI Provider card: what local credential
/// state exists on this machine, derived — never a mock default. The word
/// "Active" used to sit here and claimed the provider's account worked
/// without anything having checked it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderAccountStatus {
    /// The label next to the dot, from the account state's own wording.
    pub label: &'static str,
    /// Whether real credentials exist: green dot when true, neutral
    /// otherwise. "Not signed in" and "Unknown" are information, not
    /// errors.
    pub signed_in: bool,
    /// A provider-supplied identity, when the local account store exposes one.
    /// This is display data only; Sirio never stores or renders credentials.
    pub identity: Option<String>,
}

impl ProviderAccountStatus {
    /// Derives the card's status from the local account state the usage
    /// crate read off disk.
    pub fn from_account_state(state: LocalAccountState) -> Self {
        Self {
            label: state.label(),
            signed_in: state == LocalAccountState::SignedIn,
            identity: None,
        }
    }

    fn with_identity(state: LocalAccountState, identity: Option<String>) -> Self {
        Self {
            label: state.label(),
            signed_in: state == LocalAccountState::SignedIn,
            identity: identity.filter(|identity| !identity.is_empty()),
        }
    }
}

/// The four provider cards' account states, in card order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderAccountStates {
    pub claude: ProviderAccountStatus,
    pub codex: ProviderAccountStatus,
    pub opencode_go: ProviderAccountStatus,
    pub ollama_cloud: ProviderAccountStatus,
}

impl ProviderAccountStates {
    /// Reads each provider's local credential state from disk (the usage
    /// crate owns the credential files; the surface only reports).
    pub fn discovered() -> Self {
        Self {
            claude: discover_provider_account(UsageProvider::Claude),
            codex: discover_provider_account(UsageProvider::Codex),
            opencode_go: discover_provider_account(UsageProvider::OpenCodeGo),
            ollama_cloud: discover_provider_account(UsageProvider::OllamaCloud),
        }
    }
}

/// The command Sirio delegates to an installed CLI for account management.
/// Keeping this as data makes the mapping testable without spawning a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ProviderLoginCommand {
    program: &'static str,
    args: Vec<&'static str>,
}

/// `None` for Ollama Cloud: the reference card manages it by pasted cookie
/// only — there is no CLI login flow to delegate to, and its card renders
/// no Accounts section (F-SET-13), so the button that would call this
/// never exists for it.
fn provider_login_command(provider: ProviderKind) -> Option<ProviderLoginCommand> {
    match provider {
        ProviderKind::Claude => Some(ProviderLoginCommand {
            program: "claude",
            args: vec!["auth", "login"],
        }),
        ProviderKind::Codex => Some(ProviderLoginCommand {
            program: "codex",
            args: vec!["login"],
        }),
        ProviderKind::OpenCodeGo => Some(ProviderLoginCommand {
            program: "opencode",
            args: vec!["auth", "login"],
        }),
        ProviderKind::OllamaCloud => None,
    }
}

fn format_account_identity(identity: &AgentAccountIdentity) -> String {
    match identity
        .organization
        .as_deref()
        .map(str::trim)
        .filter(|organization| !organization.is_empty())
    {
        Some(organization) => format!("{} · {organization}", identity.email),
        None => identity.email.clone(),
    }
}

fn discover_provider_account(provider: UsageProvider) -> ProviderAccountStatus {
    let state = provider.local_account_state();
    let identity = match (provider, state) {
        (UsageProvider::Claude, LocalAccountState::SignedIn) => discover_claude_identity(),
        (UsageProvider::Codex, LocalAccountState::SignedIn) => discover_codex_identity(),
        _ => None,
    };
    ProviderAccountStatus::with_identity(state, identity)
}

fn discover_claude_identity() -> Option<String> {
    let output = sirio_env::command("claude")
        .args(["auth", "status"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let identity =
        AgentAccountIdentity::parse_claude_json(&String::from_utf8_lossy(&output.stdout))?;
    identity
        .logged_in
        .then(|| format_account_identity(&identity))
}

fn discover_codex_identity() -> Option<String> {
    if !codex_auth_file_path().is_file() {
        return None;
    }
    let output = sirio_env::command("codex")
        .args(["login", "status"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_codex_identity(&String::from_utf8_lossy(&output.stdout))
}

/// The complete state the Settings surface currently holds. The socket
/// reads this from the mounted entity, so provider badges and selected
/// sections cannot drift from what the UI renders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsReport {
    pub category: SettingsCategory,
    pub snapshot: SettingsSnapshot,
    pub provider_availability: Vec<AgentAvailability>,
    pub resume_agent_sessions: bool,
    pub auto_naming: bool,
    pub limit_chat_history: bool,
    pub chat_retention: i32,
    pub limit_mounted_worktrees: bool,
    pub mounted_worktrees: i32,
    pub claude_show_in_bar: bool,
    pub codex_show_in_bar: bool,
    pub opencode_show_in_bar: bool,
    pub ollama_show_in_bar: bool,
    pub refresh_interval: i32,
}

/// The truthful status of one provider's CLI on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProviderStatus {
    /// The CLI is installed; `path` is the resolved executable.
    Installed(PathBuf),
    /// The CLI was not found on `PATH`.
    NotInstalled,
}

/// The brand mark for a discovered agent id.
///
/// This screen used to draw Unicode stand-ins here. A code point is not an
/// asset: the UI face does not carry those marks on every platform, so the
/// column rendered blank or tofu, and where it did resolve it still was not
/// the agent's logo. `Icon::for_agent_id` is the answer the tab bar already
/// uses, so settings uses it too.
fn provider_icon(id: &str) -> Icon {
    Icon::for_agent_id(id).unwrap_or(Icon::Sparkles)
}

/// The colour a discovered agent's brand mark wears, from its published
/// identity — Claude's orange; the monochrome Codex/OpenCode/Pi marks in
/// the foreground they are authored in. Only an id outside the catalog
/// (the Sparkles stand-in) keeps a neutral meta tint: it is nobody's
/// brand, so it must not borrow one.
fn provider_glyph_color(theme: Theme, id: &str) -> Hsla {
    match Icon::for_agent_id(id) {
        Some(icon) => icon
            .agent_mark_color(theme.ely.fg)
            .unwrap_or_else(|| theme.ely.fg_subtle),
        None => theme.ely.fg_subtle,
    }
}

/// Derives the row a settings entry shows from one discovery result.
///
/// The description and status follow the availability data, never a fixed
/// claim: an installed CLI reports the resolved executable, an absent one
/// says so in a way the user can act on. `transport_note` is the host's
/// resolved-transport sentence for this adapter, when it has one.
pub fn provider_row(
    availability: &AgentAvailability,
    source: Option<&sirio_registry::LaunchSource>,
    transport_note: Option<String>,
) -> ProviderRowModel {
    let name = availability.display_name;
    let description = if availability.is_available() {
        format!(
            "Built-in: uses the {} binary on your PATH.",
            availability.id
        )
    } else {
        format!("Not installed — install the {name} CLI to use it.")
    };
    let status = match &availability.executable {
        Some(path) => ProviderStatus::Installed(path.clone()),
        None => ProviderStatus::NotInstalled,
    };
    let launch = source.cloned();
    let version = match source {
        Some(sirio_registry::LaunchSource::Installed(installed)) => Some(installed.version.clone()),
        Some(sirio_registry::LaunchSource::Installable { agent }) => Some(agent.version.clone()),
        _ => None,
    };
    ProviderRowModel {
        id: availability.id,
        name,
        icon: provider_icon(availability.id),
        description,
        status,
        launch,
        version,
        transport_note,
    }
}

/// What an installed agent could not prove about itself, or `None` when it
/// could.
pub(crate) fn installed_integrity_note(
    source: &sirio_registry::LaunchSource,
) -> Option<&'static str> {
    match source {
        sirio_registry::LaunchSource::Installed(agent)
            if agent.integrity == sirio_registry::Integrity::None =>
        {
            Some("no published checksum")
        }
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProviderKind {
    Claude,
    Codex,
    OpenCodeGo,
    OllamaCloud,
}

impl ProviderKind {
    /// The brand mark this card shows.
    ///
    /// Ollama has no mark in the vendored catalog, so the globe stands in —
    /// the same admission the cloud code point used to make, except a globe
    /// is an asset that draws on every platform.
    fn icon(self) -> Icon {
        match self {
            Self::Claude => Icon::ClaudeAccount,
            Self::Codex => Icon::Codex,
            Self::OpenCodeGo => Icon::OpenCode,
            Self::OllamaCloud => Icon::Globe,
        }
    }
}

/// A login command selected from the fixed provider catalog, never user input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountLoginRequest {
    pub id: u64,
    pub program: &'static str,
    pub args: Vec<&'static str>,
}

/// What an Agents-row button asks the host to do. Emitted only — this
/// crate never runs installs: `sirio` owns the installer (Task 8), and
/// `sirio_ui` has no filesystem or network access in this design.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsEvent {
    InstallAgent(String),
    UpdateAgent(String),
    /// The Agents screen opened or its Refresh was pressed: the host
    /// re-fetches the registry document (24 h cache respected) and
    /// recomputes every launch source.
    RefreshAgentSources,
    /// Run the provider CLI in the app's terminal. Settings owns the attempt;
    /// the host owns the PTY and returns its result with the same id.
    StartAccountLogin(AccountLoginRequest),
    /// Credentials changed: refresh the usage bar without waiting for its timer.
    RefreshUsage,
    /// Run the installer for a language's server. Emitted only — `sirio`
    /// owns the installer and the store, and returns its result through
    /// [`Settings::set_install_state`].
    InstallLanguageServer(String),
    /// A forge host's setting or token changed; the host reconnects what reads through it.
    ForgeHostsChanged,
    /// The Permissions screen opened, its Refresh was pressed, or the window
    /// came back to the front: the host re-reads every macOS permission off
    /// the UI thread and returns each through
    /// [`Settings::set_permission_status`].
    RefreshPermissions,
    /// A permission row's Request or Trigger Prompt. The host shows the
    /// prompt — it can wait on the user, so never on the UI thread — then
    /// re-reads that one permission. Open Settings never reaches the host.
    RequestPermission(PermissionKind),
    /// Settings → General → End All Terminal Sessions (SP2 spec §4.2).
    EndAllSessions,
}

impl EventEmitter<SettingsEvent> for Settings {}

/// Where one row's install stands right now. Owned by the host (`sirio`
/// runs the installer), rendered here; success clears the entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallState {
    InFlight,
    /// The installer's own error text — it names the format, the package
    /// or the remedy.
    Failed(String),
}

/// Where sirioctl's stable copy is, and whether the login PATH reaches it, as
/// the sirioctl card says it. The host decides every word; this crate only lays
/// them out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliStatus {
    /// The copy's path, or why there is none.
    pub stable_path: String,
    /// The copy's build in words, or empty when there is no copy to compare.
    /// An empty line is not drawn.
    pub version_line: String,
    /// The PATH link's verdict in words.
    pub path_line: String,
}

pub struct Settings {
    category: SettingsCategory,
    detail_scroll: ScrollHandle,
    on_back: Option<Rc<dyn Fn()>>,
    on_change: Option<Rc<dyn Fn(SettingsSnapshot)>>,
    theme_mode: ThemeMode,
    /// The Appearance screen's Translucency toggle (F-SET-20). Part of the
    /// persistence contract — see [`SettingsSnapshot::translucency`].
    translucency: bool,
    font_pair: FontPair,
    interface_font_size: i32,
    terminal_font_size: i32,
    /// Where the Appearance page's probed controls were last painted (debug layout read).
    probe: std::rc::Rc<ProbeRects>,
    base_color: sirio_theme::BaseColor,
    claude_show_in_bar: bool,
    codex_show_in_bar: bool,
    opencode_show_in_bar: bool,
    ollama_show_in_bar: bool,
    refresh_interval: i32,
    resume_agent_sessions: bool,
    claude_ide_bridge: bool,
    auto_naming: bool,
    limit_chat_history: bool,
    chat_retention: i32,
    limit_mounted_worktrees: bool,
    mounted_worktrees: i32,
    /// The agent used to summarize sessions into tab titles, gated on
    /// `auto_naming` (F-SET-05).
    summarizer_agent: SummarizerChoice,
    control_socket_enabled: bool,
    socket_path: String,
    /// The host-supplied app version shown in General settings. The UI crate
    /// deliberately does not depend on `sirio_control` for this fact.
    version: String,
    /// The host-supplied release channel shown next to the version (F-305):
    /// same independence rule as `version`.
    channel: String,
    /// Host-owned update facts rendered in General settings.
    update_state: UpdateState,
    /// Host action used by the confirming update control. The updater itself
    /// remains outside this crate.
    on_apply_update: Option<Rc<dyn Fn()>>,
    /// Host persistence hook for the per-install update opt-out.
    on_update_enabled_change: Option<Rc<dyn Fn(bool)>>,
    /// Whether the summarizer picker's agent menu is open (F-SET-05).
    summarizer_popover_open: bool,
    /// Focus handle for the picker menu, so Escape closes the menu alone:
    /// the menu's own scoped Escape binding beats the shell's global one
    /// while the menu holds focus (GPUI resolves the more specific context
    /// first), so the keystroke never reaches the workspace handler.
    summarizer_focus: gpui::FocusHandle,
    /// Focus handle for the settings surface. The surface must hold focus
    /// while it is open: GPUI dispatches keys and actions along the focus
    /// path, and the shell's Escape handler lives on that path (the
    /// workspace root). With nothing in the surface focused, the fallback
    /// dispatch path is the window's synthetic root, which carries no
    /// handlers — Escape would be dead (F-SET-02). The host requests this
    /// focus through [`Settings::request_surface_focus`] when the surface
    /// opens; the popover requests it again when it closes.
    surface_focus: gpui::FocusHandle,
    /// Set whenever something must take focus back (the surface opening,
    /// the picker menu closing); the next render schedules the focus on
    /// the following frame (focus cannot move during render).
    surface_focus_pending: bool,
    /// Discovery results for every supported agent CLI, from the crate that
    /// owns the catalog. The Agents screen renders only this data.
    provider_availability: Vec<AgentAvailability>,
    /// Renderable failure of the last availability sweep (F-SET-17). `None`
    /// after a successful sweep. While set, the Agents screen shows the
    /// message above the last successful rows — never five false "Not found
    /// on PATH" claims — and the screen's "↻ Refresh" button is the retry.
    agent_registry_error: Option<String>,
    /// When the Agents screen's rows were last populated by a discovery
    /// sweep (F-SET-16) — construction counts as one, and every "↻ Refresh"
    /// click stamps a fresh one, so the render has a real, changing value
    /// to show rather than nothing at all.
    agent_last_refreshed: Option<String>,
    /// Account state for the three AI Provider cards, derived from local
    /// credential files at construction — never a mock default.
    provider_accounts: ProviderAccountStates,
    /// Host callback for the Agent Skill card's Install button (F-SET-09).
    /// The host writes Sirio's skill at the user level for each agent
    /// (`sirio_agents::install_user_skills`), off its own executor, and
    /// answers through [`Settings::set_skill_install_report`]. Unset, the
    /// button renders muted and does not respond to clicks, the same
    /// dead-control avoidance P76's `on_back` seam uses: a click that reaches
    /// nothing is exactly the defect this brief exists to close, so an unwired
    /// button must not look wired.
    on_install_skill: Option<Rc<dyn Fn()>>,
    /// Set the instant Install Skill is clicked and reaches a wired
    /// `on_install_skill`, and cleared by the host's report. The button stays
    /// disabled while it is set, so a second click starts no second job; it
    /// also renders the in-flight line until the report replaces it.
    skill_install_launched: bool,
    /// The host's per-agent outcome for Install Skill, one line per location,
    /// rendered under the button in place of the in-flight line. `None` until
    /// the host answers; cleared by the next click.
    skill_install_report: Option<String>,
    /// Host callback for the Agent Hooks card's Install button — Install
    /// Skill's sibling for the sirioctl lifecycle hooks. The host owns the
    /// home directory (this crate never touches it): it writes each agent's
    /// user-global hook config on its own executor and answers through
    /// [`Settings::set_hooks_install_report`]. Unset, the button renders
    /// muted and inert, exactly like `on_install_skill`.
    on_install_hooks: Option<Rc<dyn Fn()>>,
    /// Set the instant Install Hooks is clicked and reaches a wired
    /// `on_install_hooks`; renders the in-flight line until the host's
    /// report replaces it.
    hooks_install_launched: bool,
    /// The host's per-agent outcome, one line per agent, rendered under
    /// the button in place of the in-flight line. `None` until the host
    /// answers; cleared by the next click.
    hooks_install_report: Option<String>,
    /// The host's diagnostic line (spec §7), set by
    /// [`Settings::set_host_status`]. `None` until `ensure_host` answers,
    /// which renders as "Starting…".
    host_status: Option<String>,
    /// sirioctl's copy and PATH link, from the host's startup job and the
    /// last Install in PATH. `None` until the startup job has reported; the
    /// card shows no CLI rows until then.
    cli_status: Option<CliStatus>,
    /// Host callback for the sirioctl card's Install in PATH button. Unset,
    /// the button renders muted and inert, like the other host callbacks.
    on_install_cli: Option<Rc<dyn Fn()>>,
    /// Set by a click that reaches `on_install_cli`. The button stays
    /// disabled until the host's next [`Settings::set_cli_status`], which is
    /// the job's report.
    cli_install_running: bool,
    /// The resolved launch source per adapter id (Task 9). The Agents
    /// screen's pill, version and Install/Update buttons render from this —
    /// a resolved fact — instead of the compiled claim they replaced.
    launch_sources: Vec<(String, sirio_registry::LaunchSource)>,
    /// The registry's current version per adapter-mapped agent id, when a
    /// registry document has been fetched. Drives the Update button: an
    /// installed version behind it offers an update; equal or absent means
    /// nothing to offer.
    registry_versions: BTreeMap<String, String>,
    /// The host's resolved-transport sentence per adapter id (Task 11),
    /// pushed beside `launch_sources` because the two resolve together.
    /// An adapter with one transport has no entry here and its row renders
    /// exactly as before; nothing in this screen offers a choice of
    /// transport.
    transport_notes: BTreeMap<String, String>,
    /// Live install state per adapter id (Task 9 fix round). `InFlight`
    /// hides the row's action; `Failed` shows the installer's own message
    /// and offers the action again; success removes the entry.
    install_states: BTreeMap<String, InstallState>,
    /// What macOS last said about each permission, as the host read it. A
    /// kind with no entry has not been read yet and shows as being checked.
    permission_statuses: BTreeMap<PermissionKind, PermissionStatus>,
    /// Permissions whose prompt is up. The row hides its action meanwhile:
    /// a second click would stack a second prompt behind the first.
    permission_requests: BTreeSet<PermissionKind>,
    /// Settings › Language Servers: the shipped table, what this machine has
    /// for each entry, and the declined offers. Plain data, so the page's row
    /// model can be built from it in a pure function.
    lsp_servers: ServerStates,
    /// Where Sirio installs language servers, supplied by the host — the
    /// crate never resolves the environment itself, and `None` until a host
    /// says so means nothing has been probed.
    lsp_store_root: Option<PathBuf>,
    /// Settings → Git Hosting: the forge hosts seen this session or
    /// configured, and the transient token fields and outcomes.
    pub(crate) git_hosting: git_hosting_page::GitHosting,
    /// Optional account-management override for embedders.
    on_manage_account: Option<Rc<dyn Fn(&'static str)>>,
    account_action_error: Option<(ProviderKind, String)>,
    account_login_pending: Option<ProviderKind>,
    /// Distinguishes retries, including retries for the same provider.
    account_login_id: u64,
    /// The host supplies a terminal without introducing a terminal dependency
    /// into sirio_ui. Dropping the surface releases and shuts down its PTY.
    account_login_surface: Option<gpui::AnyView>,
    /// The OpenCode Go session cookie being typed (F-SET-12). Transient UI
    /// state: Save moves it into [`CredentialStore`], and the field only
    /// ever renders mask dots — the value is never drawn back or persisted
    /// through the settings contract.
    opencode_cookie_input: String,
    /// Focus handle for the cookie field — the agents search field's
    /// click-to-focus + raw-keystroke pattern.
    opencode_cookie_focus: FocusHandle,
    /// Last failure writing the credential store. A Save that failed must
    /// say so: the one outcome this control may not have is silently
    /// dropping the pasted cookie (the macOS original surfaces "Failed to
    /// update Keychain…" in the same spot).
    opencode_cookie_error: Option<String>,
    /// The Ollama Cloud session cookie being typed (F-SET-13) — same
    /// transient-only rule as [`Self::opencode_cookie_input`].
    ollama_cookie_input: String,
    /// Focus handle for the Ollama cookie field.
    ollama_cookie_focus: FocusHandle,
    /// Last failure writing the Ollama cookie — same forbidden-outcome
    /// rule as [`Self::opencode_cookie_error`].
    ollama_cookie_error: Option<String>,
    /// The workspace-ID override (F-SET-12) — part of the persistence
    /// contract, see [`SettingsSnapshot::opencode_workspace_id_override`].
    opencode_workspace_id_override: String,
    /// Focus handle for the override field.
    opencode_override_focus: FocusHandle,
    /// The PlantUML server being edited — the durable value, like the
    /// workspace-ID override.
    plantuml_server: String,
    /// Focus handle for the server field.
    plantuml_server_focus: FocusHandle,
    /// The code editor's preferences, as the Editor screen shows and edits them.
    editor: EditorPrefs,
    /// The Editor screen's two number fields. A text input needs a window, so
    /// they are made on the first draw of that screen.
    editor_inputs: Option<EditorInputs>,
    /// The local `plantuml`, looked up once when the surface opens.
    plantuml_path: Option<std::path::PathBuf>,
    /// Where the cookie is saved: the app's own on-disk store (macOS uses
    /// the Keychain instead). `None` only when no home directory exists to
    /// place the store — Save then reports the failure instead of
    /// pretending it worked.
    credential_store: Option<CredentialStore>,
    /// Durable grants remembered by the in-app browser. The host seeds this
    /// from its session store and receives revoke callbacks below.
    browser_origins: BTreeSet<String>,
    on_revoke_browser_origin: Option<Rc<dyn Fn(String)>>,
    on_revoke_all_browser_origins: Option<Rc<dyn Fn()>>,
    /// The Agents screen's search field (F-SET-16): an Ely `TextInput`
    /// whose content is the filter query. Transient UI state, not part of
    /// the persistence contract — nothing durable depends on what was last
    /// typed into a filter box.
    agent_search_field: Entity<TextInput>,
    /// Shared blink state for every settings text field's insertion caret
    /// (search, both cookies, workspace override). One is enough: window
    /// focus is unique, so at most one field can show a caret. Computed
    /// visibility is stashed here each render for the field builders.
    field_blink: caret::Blink,
    field_caret_visible: bool,
    /// Where the account-identity cache lives (F-PERSIST-DB-06) — the same
    /// database file `chat.rs`'s transcript persistence opens on demand.
    /// `None` in every UI-only/test construction; the host wires this once
    /// via [`Self::with_database_path`], right after [`Self::with_snapshot`].
    database_path: Option<PathBuf>,
    /// F-SET-15: isolated accounts stored for Claude/Codex — the only two
    /// providers the reference app's own `AgentAccountStore` ever gave
    /// multi-account support (OpenCode Go and Ollama Cloud authenticate
    /// with a single pasted cookie, not a CLI login, so there is nothing
    /// for a second isolated account to mean there). Loaded from the
    /// database alongside the identity cache; empty in every UI-only/test
    /// construction that never called [`Self::with_database_path`].
    claude_accounts: Vec<sirio_persistence::AgentAccountRecord>,
    codex_accounts: Vec<sirio_persistence::AgentAccountRecord>,
    /// The selected account id for each provider, `None` meaning "System
    /// default" (the CLI's own unmodified on-disk login). Persisted under
    /// the same key the Swift app's `AgentAccountStore` used.
    active_claude_account_id: Option<String>,
    active_codex_account_id: Option<String>,
}

/// The display data for one AI Provider card — everything the renderer
/// needs except the entity and theme. Bundled so the render function stays
/// within clippy's argument budget and each card reads as one view model.
#[derive(Clone)]
struct ProviderCardView {
    kind: ProviderKind,
    title: &'static str,
    glyph_color: Hsla,
    status: ProviderAccountStatus,
}

impl ProviderCardView {
    fn new(
        kind: ProviderKind,
        title: &'static str,
        glyph_color: Hsla,
        status: ProviderAccountStatus,
    ) -> Self {
        Self {
            kind,
            title,
            glyph_color,
            status,
        }
    }
}

impl Settings {
    /// Creates the settings model with the persistence contract's defaults.
    ///
    /// The demo constructor remains available for UI-only consumers; the
    /// application host should use [`Settings::with_snapshot`].
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::with_snapshot(cx, SettingsSnapshot::default())
    }

    /// Creates the settings model from the host's durable snapshot.
    pub fn with_snapshot(cx: &mut Context<Self>, initial: SettingsSnapshot) -> Self {
        Self::bind_keys(cx);
        // A sweep that cannot answer (F-SET-17) starts the surface with the
        // error banner and no rows, rather than claiming every agent is
        // absent.
        let (provider_availability, agent_registry_error) = match try_discover_availability() {
            Ok(rows) => (rows, None),
            Err(error) => (Vec::new(), Some(Self::registry_error_message(&error))),
        };
        // F-SET-16: construction just ran the sweep above, successful or
        // not — it stamped the rows (or the error) the Agents screen opens
        // showing, so it is as much a "last refreshed" as a button click.
        let agent_last_refreshed = Some(Self::format_refreshed_stamp());
        Self {
            category: SettingsCategory::Appearance,
            detail_scroll: ScrollHandle::new(),
            on_back: None,
            on_change: None,
            theme_mode: initial.theme,
            translucency: initial.translucency,
            font_pair: initial.font_pair,
            probe: Default::default(),
            interface_font_size: initial.interface_font_size.clamp(12, 18),
            terminal_font_size: initial.terminal_font_size.clamp(12, 18),
            base_color: initial.base_color,
            // A persisted choice from another platform (the database default
            // is the Swift-parity sfSymbols) is clamped to the first set
            // that exists here, so the surface never shows a choice it
            // cannot render.
            control_socket_enabled: initial.control_socket_enabled,
            // The Agents screen reports what discovery finds on this
            // machine — never a fixed list of "Available" claims.
            provider_availability,
            agent_registry_error,
            agent_last_refreshed,
            // The provider cards report what local credential state exists
            // on this machine — never a fixed list of "Active" claims.
            provider_accounts: ProviderAccountStates::discovered(),
            socket_path: initial.socket_path,
            version: String::new(),
            channel: String::new(),
            update_state: UpdateState::default(),
            on_apply_update: None,
            on_update_enabled_change: None,
            summarizer_popover_open: false,
            summarizer_focus: cx.focus_handle(),
            surface_focus: cx.focus_handle(),
            surface_focus_pending: false,
            resume_agent_sessions: initial.resume_agent_sessions,
            claude_ide_bridge: initial.claude_ide_bridge,
            auto_naming: initial.auto_naming,
            limit_chat_history: initial.limit_chat_history,
            chat_retention: initial.chat_retention.clamp(5, 500),
            limit_mounted_worktrees: initial.limit_mounted_worktrees,
            mounted_worktrees: initial.mounted_worktrees.clamp(2, 50),
            summarizer_agent: initial.summarizer_agent,
            claude_show_in_bar: initial.claude_show_in_bar,
            codex_show_in_bar: initial.codex_show_in_bar,
            opencode_show_in_bar: initial.opencode_show_in_bar,
            ollama_show_in_bar: initial.ollama_show_in_bar,
            refresh_interval: initial.refresh_interval.clamp(1, 60),
            on_install_skill: None,
            skill_install_launched: false,
            skill_install_report: None,
            on_install_hooks: None,
            hooks_install_launched: false,
            hooks_install_report: None,
            host_status: None,
            cli_status: None,
            on_install_cli: None,
            cli_install_running: false,
            launch_sources: Vec::new(),
            registry_versions: BTreeMap::new(),
            transport_notes: BTreeMap::new(),
            install_states: BTreeMap::new(),
            permission_statuses: BTreeMap::new(),
            permission_requests: BTreeSet::new(),
            lsp_servers: ServerStates {
                silenced: initial.lsp_silenced_languages.iter().cloned().collect(),
                ..ServerStates::default()
            },
            lsp_store_root: None,
            git_hosting: Default::default(),
            on_manage_account: None,
            account_action_error: None,
            account_login_pending: None,
            account_login_id: 0,
            account_login_surface: None,
            opencode_cookie_input: String::new(),
            opencode_cookie_focus: cx.focus_handle(),
            opencode_cookie_error: None,
            ollama_cookie_input: String::new(),
            ollama_cookie_focus: cx.focus_handle(),
            ollama_cookie_error: None,
            opencode_workspace_id_override: initial.opencode_workspace_id_override,
            opencode_override_focus: cx.focus_handle(),
            plantuml_server: initial.plantuml_server,
            plantuml_server_focus: cx.focus_handle(),
            editor: initial.editor,
            editor_inputs: None,
            plantuml_path: sirio_diagram::find_plantuml(),
            credential_store: CredentialStore::from_env().ok(),
            browser_origins: BTreeSet::new(),
            on_revoke_browser_origin: None,
            on_revoke_all_browser_origins: None,
            agent_search_field: {
                let field = cx.new(|cx| TextInput::detached(cx).placeholder("Search agents"));
                cx.subscribe(&field, |_, _, event: &InputEvent, cx| {
                    if *event == InputEvent::Changed {
                        cx.notify();
                    }
                })
                .detach();
                field
            },
            field_blink: caret::Blink::new(),
            field_caret_visible: false,
            database_path: None,
            claude_accounts: Vec::new(),
            codex_accounts: Vec::new(),
            active_claude_account_id: None,
            active_codex_account_id: None,
        }
    }

    /// Supplies the host's compiled app version for the General settings row.
    /// The host owns the value so this UI crate stays independent of
    /// `sirio_control`.
    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = version.into();
        self
    }

    /// Supplies the host's compiled release channel for the General settings
    /// row. Same host-owns-the-value rule as [`Self::with_version`].
    pub fn with_channel(mut self, channel: impl Into<String>) -> Self {
        self.channel = channel.into();
        self
    }

    /// Supplies the host-owned update facts for General settings.
    pub fn with_update_state(mut self, state: UpdateState) -> Self {
        self.update_state = state;
        self
    }

    /// Installs the host callback for the platform-specific update action.
    pub fn on_apply_update(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_apply_update = Some(Rc::new(callback));
        self
    }

    /// Installs the host callback that persists the per-install opt-out.
    pub fn on_update_enabled_change(mut self, callback: impl Fn(bool) + 'static) -> Self {
        self.on_update_enabled_change = Some(Rc::new(callback));
        self
    }

    /// Replaces the host-owned update facts without starting updater work.
    pub fn apply_update_state(&mut self, state: UpdateState, cx: &mut Context<Self>) {
        self.update_state = state;
        cx.notify();
    }

    /// The current host-owned update facts, for the host and tests.
    pub fn update_state(&self) -> &UpdateState {
        &self.update_state
    }

    /// Wires the durable account-identity cache (F-PERSIST-DB-06). Call
    /// once, right after construction: a provider whose live discovery
    /// already failed by then (offline, or the CLI binary transiently
    /// unavailable) falls back to the last cached identity immediately, and
    /// every later discovery sweep (Refresh, or a completed login) has a
    /// database to persist a fresh success into.
    pub fn with_database_path(mut self, path: PathBuf) -> Self {
        self.database_path = Some(path);
        self.sync_account_identity_cache();
        self.sync_agent_accounts();
        self
    }

    /// F-SET-15: (re)loads the isolated Claude/Codex account lists and each
    /// provider's current selection from the database. A no-op until
    /// [`Self::with_database_path`] has been called, same as the identity
    /// cache above.
    fn sync_agent_accounts(&mut self) {
        let Some(path) = self.database_path.clone() else {
            return;
        };
        let Ok(db) = sirio_persistence::AppDatabase::open(&path) else {
            return;
        };
        self.claude_accounts = db.agent_accounts("claude").unwrap_or_default();
        self.codex_accounts = db.agent_accounts("codex").unwrap_or_default();
        self.active_claude_account_id = db.active_agent_account_id("claude").unwrap_or(None);
        self.active_codex_account_id = db.active_agent_account_id("codex").unwrap_or(None);
    }

    /// Selects the active account for `provider_id` (`"claude"` |
    /// `"codex"`) — `None` returns to "System default". Persists to the
    /// database (a no-op provider, or a database not yet wired, still
    /// updates the in-memory badge so tests and previews work without a
    /// database) and moves the "Active" badge on the next render.
    pub fn select_agent_account(
        &mut self,
        provider_id: &str,
        account_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if provider_id != "claude" && provider_id != "codex" {
            return;
        }
        if let Some(path) = self.database_path.clone()
            && let Ok(db) = sirio_persistence::AppDatabase::open(&path)
        {
            let _ = db.set_active_agent_account_id(provider_id, account_id.as_deref());
        }
        match provider_id {
            "claude" => self.active_claude_account_id = account_id,
            "codex" => self.active_codex_account_id = account_id,
            _ => unreachable!("checked above"),
        }
        cx.notify();
    }

    /// Registers a new isolated account for `provider_id` (`"claude"` |
    /// `"codex"`) and makes it the active selection. `config_dir_path` is
    /// the isolated directory this account's CLI invocations should be
    /// pointed at (`CLAUDE_CONFIG_DIR`/`CODEX_HOME`-style); `None` creates a
    /// fresh, empty one (mirrors the Swift store's `newAccountConfigDir`),
    /// for a caller that has not set one up. This does not move any
    /// credentials into the directory or complete a login — that remains
    /// the CLI's own job, the same as it always was for "System default".
    /// Returns the new account's id.
    pub fn add_agent_account(
        &mut self,
        provider_id: &str,
        label: String,
        config_dir_path: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if provider_id != "claude" && provider_id != "codex" {
            return None;
        }
        let path = self.database_path.clone()?;
        let db = sirio_persistence::AppDatabase::open(&path).ok()?;
        let id = format!(
            "acct-{}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or_default(),
            self.claude_accounts.len() + self.codex_accounts.len()
        );
        // Mirrors the Swift store's `newAccountConfigDir`: a caller may
        // register an already-existing directory it set up out of band
        // (e.g. a pre-authenticated `CODEX_HOME` copied in by a script);
        // otherwise a fresh, empty isolated directory is created here,
        // alongside the app's own database rather than in a fixed OS
        // location, since this rewrite has no `Application Support`
        // equivalent path threaded through yet.
        let config_dir_path = match config_dir_path {
            Some(explicit) => explicit,
            None => {
                let dir = path
                    .parent()
                    .unwrap_or(std::path::Path::new("."))
                    .join("agent-accounts")
                    .join(provider_id)
                    .join(&id);
                std::fs::create_dir_all(&dir).ok()?;
                dir.to_string_lossy().into_owned()
            }
        };
        let record = sirio_persistence::AgentAccountRecord {
            id: id.clone(),
            provider: provider_id.to_string(),
            label,
            config_dir_path,
            created_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or_default(),
        };
        db.save_agent_account(&record).ok()?;
        let _ = db.set_active_agent_account_id(provider_id, Some(&id));
        match provider_id {
            "claude" => {
                self.claude_accounts.push(record);
                self.active_claude_account_id = Some(id.clone());
            }
            "codex" => {
                self.codex_accounts.push(record);
                self.active_codex_account_id = Some(id.clone());
            }
            _ => unreachable!("checked above"),
        }
        cx.notify();
        Some(id)
    }

    /// Reconciles the just-discovered Claude/Codex account states against
    /// the durable cache: a fresh identity is saved for next time, and a
    /// provider that is locally signed in but whose live query for a
    /// display identity failed this time (rather than never having signed
    /// in) falls back to the last successfully cached one instead of
    /// showing no identity at all. A no-op until [`Self::with_database_path`]
    /// has been called.
    fn sync_account_identity_cache(&mut self) {
        let Some(path) = self.database_path.clone() else {
            return;
        };
        let Ok(db) = sirio_persistence::AppDatabase::open(&path) else {
            return;
        };
        Self::sync_one_account_identity("claude", &db, &mut self.provider_accounts.claude);
        Self::sync_one_account_identity("codex", &db, &mut self.provider_accounts.codex);
    }

    fn sync_one_account_identity(
        provider_id: &str,
        db: &sirio_persistence::AppDatabase,
        status: &mut ProviderAccountStatus,
    ) {
        if let Some(identity) = &status.identity {
            let _ = db.save_account_identity(provider_id, identity);
        } else if status.signed_in
            && let Ok(Some((cached, _detected_at))) = db.account_identity(provider_id)
        {
            status.identity = Some(cached);
        }
    }

    /// Installs the Escape binding that closes the summarizer picker menu.
    /// The binding is scoped to the menu's key context, so it consumes the
    /// keystroke only while the menu is focused — the shell's own Escape
    /// handling (P58, F-SET-02) keeps closing the settings surface when the
    /// menu is not the focused thing.
    fn bind_keys(cx: &mut App) {
        // The Agents search and the git hosting tokens are Ely's fields, which need Ely's theme
        // and keys: bound once (a repeat call changes nothing), and before this page's own.
        crate::ely::init(cx);
        cx.bind_keys([KeyBinding::new(
            "escape",
            CloseSummarizerPicker,
            Some("SettingsSummarizerPopover"),
        )]);
        // The Font select's own Escape: held back from the shell's global binding, see
        // `FONT_SELECT_CONTEXT`.
        cx.bind_keys([KeyBinding::new(
            "escape",
            gpui::NoAction,
            Some(FONT_SELECT_CONTEXT),
        )]);
    }

    /// The painted bounds of the Appearance page's probed controls, for the debug layout read.
    pub fn probe_bounds(&self) -> SettingsProbe {
        SettingsProbe {
            font: self.probe.font.get(),
            font_size_up: self.probe.font_size_up.get(),
        }
    }

    /// Pins the provider cards' account states to explicit values.
    ///
    /// Production code always reads real credential state; this seam
    /// exists for tests and previews that must exercise the surface
    /// without touching the machine's actual auth files.
    pub fn with_account_states(mut self, states: ProviderAccountStates) -> Self {
        self.provider_accounts = states;
        self
    }

    /// Pins the provider list to explicit discovery results.
    ///
    /// Production code always gets live discovery; this seam exists for
    /// tests and previews that must exercise the surface against a
    /// controlled environment without touching the real `PATH`.
    pub fn with_availability(mut self, availability: Vec<AgentAvailability>) -> Self {
        self.provider_availability = availability;
        self
    }

    /// Pins the credential store to an explicit location (F-SET-12).
    ///
    /// Production code resolves the store from the environment; this seam
    /// exists for tests that must exercise Save/Clear against a fixture
    /// file without touching the user's real store.
    pub fn with_credential_store(mut self, store: CredentialStore) -> Self {
        self.credential_store = Some(store);
        self
    }

    /// Installs the host callback used to return from the full-window
    /// settings surface to the host's main surface.
    pub fn on_back(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_back = Some(Rc::new(callback));
        self
    }

    /// Installs the host callback invoked after a persisted setting changes.
    pub fn on_change(mut self, callback: impl Fn(SettingsSnapshot) + 'static) -> Self {
        self.on_change = Some(Rc::new(callback));
        self
    }

    /// Installs the host callback that writes Sirio's skill at the user level
    /// (F-SET-09). Unset, the Install Skill button renders muted and inert —
    /// see the field doc on [`Settings::on_install_skill`].
    pub fn on_install_skill(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_install_skill = Some(Rc::new(callback));
        self
    }

    /// The host's answer to an Install Skill click: one line per location,
    /// where the copy went or why it did not. Replaces the in-flight line;
    /// `None` clears the card back to its idle state.
    pub fn set_skill_install_report(&mut self, report: Option<String>, cx: &mut Context<Self>) {
        self.skill_install_report = report;
        self.skill_install_launched = false;
        cx.notify();
    }

    /// Installs the host callback that writes the user-global sirioctl
    /// hooks (Settings → Install Hooks). Unset, the Install Hooks button
    /// renders muted and inert — see [`Settings::on_install_hooks`].
    pub fn on_install_hooks(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_install_hooks = Some(Rc::new(callback));
        self
    }

    /// The host's answer to an Install Hooks click: one line per agent
    /// (where its hooks went, or why they did not). Replaces the in-flight
    /// line; `None` clears the card back to its idle state.
    pub fn set_hooks_install_report(&mut self, report: Option<String>, cx: &mut Context<Self>) {
        self.hooks_install_report = report;
        self.hooks_install_launched = false;
        cx.notify();
    }

    /// The host's diagnostic line (spec §7): version, pid, mode and verdict,
    /// or why there is no host. Runtime state, not a setting — the app
    /// fills it once `ensure_host` answers.
    pub fn set_host_status(&mut self, status: Option<String>, cx: &mut Context<Self>) {
        self.host_status = status;
        cx.notify();
    }

    /// Installs the host callback that makes sirioctl's stable copy and puts
    /// it on the user's PATH (the sirioctl card's Install in PATH button).
    /// Unset, the button renders muted and inert — see
    /// [`Settings::on_install_cli`].
    pub fn on_install_cli(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_install_cli = Some(Rc::new(callback));
        self
    }

    /// The host's report on sirioctl's copy and PATH link. `None` clears the
    /// card back to having no CLI rows. Every push ends an Install in PATH in
    /// progress, so the button is enabled again.
    pub fn set_cli_status(&mut self, status: Option<CliStatus>, cx: &mut Context<Self>) {
        self.cli_status = status;
        self.cli_install_running = false;
        cx.notify();
    }

    /// Installs the host callback that runs an agent row's Install command
    /// (F-SET-18). Unset, an agent with a known install command still
    /// renders the button muted and inert — see the field doc on
    /// [`Settings::on_install_agent`].
    /// Pins the launch sources used by the Agents screen (Task 9).
    pub fn with_launch_sources(
        mut self,
        sources: Vec<(String, sirio_registry::LaunchSource)>,
    ) -> Self {
        self.launch_sources = sources;
        self
    }

    /// Applies a fresh launch-source sweep plus the registry's current
    /// versions. Called by the host whenever Task 8 recomputes.
    pub fn apply_launch_sources(
        &mut self,
        sources: Vec<(String, sirio_registry::LaunchSource)>,
        registry_versions: BTreeMap<String, String>,
    ) {
        self.launch_sources = sources;
        self.registry_versions = registry_versions;
    }

    /// Pins the resolved-transport sentence each Agents row shows, keyed by
    /// adapter id. Only the host can resolve a transport — it owns the
    /// filesystem and the process table — so this is pushed the same way
    /// the launch sources are.
    pub fn with_transport_notes(mut self, notes: Vec<(String, String)>) -> Self {
        self.apply_transport_notes(notes);
        self
    }

    /// [`Self::with_transport_notes`] for a live refresh. A row whose
    /// adapter is absent here shows no sentence.
    pub fn apply_transport_notes(&mut self, notes: Vec<(String, String)>) {
        self.transport_notes = notes.into_iter().collect();
    }

    /// Sets (or clears, on `None`) one row's live install state. Callers
    /// notify afterwards. Keyed by adapter id for the Agents screen and by
    /// language for the Language Servers screen — the two share the map
    /// because the two id spaces cannot collide.
    pub fn set_install_state(&mut self, id: &str, state: Option<InstallState>) {
        match state {
            Some(state) => {
                self.install_states.insert(id.to_string(), state);
            }
            None => {
                self.install_states.remove(id);
            }
        }
    }

    /// Records what macOS says about one permission, and ends that row's
    /// wait on its prompt if one was up. Callers notify afterwards.
    pub fn set_permission_status(&mut self, kind: PermissionKind, status: PermissionStatus) {
        self.permission_statuses.insert(kind, status);
        self.permission_requests.remove(&kind);
    }

    fn request_permission(&mut self, kind: PermissionKind, cx: &mut Context<Self>) {
        if self.permission_requests.insert(kind) {
            cx.emit(SettingsEvent::RequestPermission(kind));
            cx.notify();
        }
    }

    /// Tells the page where Sirio installs language servers and probes the
    /// machine against it. The host owns the path — it resolves the
    /// environment once at startup — and this is the crate's only read of it.
    pub fn set_lsp_store_root(&mut self, root: PathBuf) {
        self.lsp_store_root = Some(root);
        self.refresh_language_servers();
    }

    /// Re-reads what this machine has for every language the shipped table
    /// names: the reader's `PATH` first, then Sirio's store. The declined
    /// set is the reader's, not the machine's, so it survives the refresh.
    pub fn refresh_language_servers(&mut self) {
        let silenced = std::mem::take(&mut self.lsp_servers.silenced);
        self.lsp_servers = match &self.lsp_store_root {
            Some(root) => {
                ServerStates::discover(root, &std::env::var_os("PATH").unwrap_or_default())
            }
            None => ServerStates::default(),
        };
        self.lsp_servers.silenced = silenced;
    }

    /// Syncs the declined-offer set from the host's stored value. This is the
    /// surface opening, not an edit: nothing is persisted back, and the
    /// install offer's own "Don't ask again" writes the store directly.
    pub fn set_lsp_silenced_languages(&mut self, languages: impl IntoIterator<Item = String>) {
        self.lsp_servers.silenced = languages.into_iter().collect();
    }

    /// Declines or takes back one language's install offer. The page's only
    /// edit, and it goes through `on_change` like every other control.
    pub fn set_language_silenced(&mut self, language: &str, silenced: bool, cx: &mut Context<Self>) {
        if silenced {
            self.lsp_servers.silenced.insert(language.to_owned());
        } else {
            self.lsp_servers.silenced.remove(language);
        }
        self.changed();
        cx.notify();
    }

    /// Overrides account management for embedders. By default the host
    /// handles `SettingsEvent::StartAccountLogin` with an integrated terminal.
    pub fn on_manage_account(mut self, callback: impl Fn(&'static str) + 'static) -> Self {
        self.on_manage_account = Some(Rc::new(callback));
        self
    }

    /// Seeds the Permissions screen from the host's durable browser grants.
    pub fn with_browser_origins(mut self, origins: impl IntoIterator<Item = String>) -> Self {
        self.browser_origins = origins.into_iter().collect();
        self
    }

    /// Installs the host callback used when one browser origin is revoked.
    pub fn on_revoke_browser_origin(mut self, callback: impl Fn(String) + 'static) -> Self {
        self.on_revoke_browser_origin = Some(Rc::new(callback));
        self
    }

    /// Installs the host callback used when all browser origins are revoked.
    pub fn on_revoke_all_browser_origins(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_revoke_all_browser_origins = Some(Rc::new(callback));
        self
    }

    /// Replaces the browser-grant snapshot when the host observes a grant in
    /// a browser surface or a grant was revoked elsewhere.
    pub fn set_browser_origins(
        &mut self,
        origins: impl IntoIterator<Item = String>,
        cx: &mut Context<Self>,
    ) {
        self.browser_origins = origins.into_iter().collect();
        cx.notify();
    }

    /// Returns the browser-grant snapshot currently shown in Permissions.
    pub fn browser_origins(&self) -> impl Iterator<Item = &str> {
        self.browser_origins.iter().map(String::as_str)
    }

    fn revoke_browser_origin(&mut self, origin: String, cx: &mut Context<Self>) {
        if !self.browser_origins.remove(&origin) {
            return;
        }
        if let Some(callback) = self.on_revoke_browser_origin.clone() {
            callback(origin);
        }
        cx.notify();
    }

    fn revoke_all_browser_origins(&mut self, cx: &mut Context<Self>) {
        if self.browser_origins.is_empty() {
            return;
        }
        self.browser_origins.clear();
        if let Some(callback) = self.on_revoke_all_browser_origins.clone() {
            callback();
        }
        cx.notify();
    }

    /// Returns the current values that belong to the persistence contract.
    pub fn snapshot(&self) -> SettingsSnapshot {
        SettingsSnapshot {
            theme: self.theme_mode,
            font_pair: self.font_pair,
            interface_font_size: self.interface_font_size,
            terminal_font_size: self.terminal_font_size,
            base_color: self.base_color,
            control_socket_enabled: self.control_socket_enabled,
            socket_path: self.socket_path.clone(),
            resume_agent_sessions: self.resume_agent_sessions,
            claude_ide_bridge: self.claude_ide_bridge,
            auto_naming: self.auto_naming,
            limit_chat_history: self.limit_chat_history,
            chat_retention: self.chat_retention,
            limit_mounted_worktrees: self.limit_mounted_worktrees,
            mounted_worktrees: self.mounted_worktrees,
            summarizer_agent: self.summarizer_agent,
            claude_show_in_bar: self.claude_show_in_bar,
            codex_show_in_bar: self.codex_show_in_bar,
            opencode_show_in_bar: self.opencode_show_in_bar,
            ollama_show_in_bar: self.ollama_show_in_bar,
            refresh_interval: self.refresh_interval,
            opencode_workspace_id_override: self.opencode_workspace_id_override.clone(),
            translucency: self.translucency,
            lsp_silenced_languages: self.lsp_servers.silenced.iter().cloned().collect(),
            plantuml_server: self.plantuml_server.clone(),
            editor: self.editor.clone(),
        }
    }

    /// Returns the complete state currently shown by the Settings surface.
    pub fn report(&self) -> SettingsReport {
        SettingsReport {
            category: self.category,
            snapshot: self.snapshot(),
            provider_availability: self.provider_availability.clone(),
            resume_agent_sessions: self.resume_agent_sessions,
            auto_naming: self.auto_naming,
            limit_chat_history: self.limit_chat_history,
            chat_retention: self.chat_retention,
            limit_mounted_worktrees: self.limit_mounted_worktrees,
            mounted_worktrees: self.mounted_worktrees,
            claude_show_in_bar: self.claude_show_in_bar,
            codex_show_in_bar: self.codex_show_in_bar,
            opencode_show_in_bar: self.opencode_show_in_bar,
            ollama_show_in_bar: self.ollama_show_in_bar,
            refresh_interval: self.refresh_interval,
        }
    }

    fn changed(&self) {
        if let Some(callback) = &self.on_change {
            callback(self.snapshot());
        }
    }

    /// Selects the category shown in the detail column. Both the sidebar
    /// click and the control socket call this function.
    /// The screen on show.
    pub fn category(&self) -> SettingsCategory {
        self.category
    }

    pub fn select_category(&mut self, category: SettingsCategory, cx: &mut Context<Self>) {
        if self.category != category {
            self.detail_scroll.set_offset(point(px(0.0), px(0.0)));
        }
        // Entering the Agents screen asks the host to re-check the launch
        // sources (registry fetch respecting its cache + recompute).
        let entering_agents =
            category == SettingsCategory::Agents && self.category != SettingsCategory::Agents;
        // Entering the Language Servers screen re-reads this machine: an
        // install that finished while the reader was elsewhere has to show
        // up without a restart.
        let entering_language_servers = category == SettingsCategory::LanguageServers
            && self.category != SettingsCategory::LanguageServers;
        // Entering the Git Hosting screen re-reads the hosts: a token saved
        // or a means pinned elsewhere has to show up without a restart.
        let entering_git_hosting = category == SettingsCategory::GitHosting
            && self.category != SettingsCategory::GitHosting;
        // Entering the Permissions screen re-reads macOS: a switch flipped
        // in System Settings has to show up here without a restart.
        let entering_permissions = category == SettingsCategory::Permissions
            && self.category != SettingsCategory::Permissions;
        self.category = category;
        if entering_agents {
            cx.emit(SettingsEvent::RefreshAgentSources);
        }
        if entering_permissions {
            cx.emit(SettingsEvent::RefreshPermissions);
        }
        if entering_language_servers {
            self.refresh_language_servers();
        }
        if entering_git_hosting {
            self.refresh_git_hosts(cx);
        }
        cx.notify();
    }

    fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.theme_mode = mode;
        Theme::set_mode(mode, cx);
        // Repaint every mounted surface, including the shell behind this
        // full-window view. Theme is a GPUI global, so existing entities read
        // the new palette on their next render without owning a stale copy.
        cx.refresh_windows();
        self.changed();
        cx.notify();
    }

    fn set_base_color(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(base) = sirio_theme::BaseColor::ALL.get(index).copied() else {
            return;
        };
        self.base_color = base;
        Theme::set_base_color(base, cx);
        // Same reason as set_theme_mode: Theme is a GPUI global, so every
        // mounted surface repaints from the new palette on its next render.
        cx.refresh_windows();
        self.changed();
        cx.notify();
    }

    fn set_translucency(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.translucency = enabled;
        self.changed();
        cx.notify();
    }

    fn set_font_pair(&mut self, pair: FontPair, cx: &mut Context<Self>) {
        self.font_pair = pair;
        Theme::set_font_pair(pair, cx);
        cx.refresh_windows();
        self.changed();
        cx.notify();
    }

    fn set_interface_font_size(&mut self, value: i32, cx: &mut Context<Self>) {
        self.interface_font_size = value.clamp(12, 18);
        Theme::set_interface_font_size(self.interface_font_size, cx);
        cx.refresh_windows();
        self.changed();
        cx.notify();
    }

    fn set_terminal_font_size(&mut self, value: i32, cx: &mut Context<Self>) {
        self.terminal_font_size = value.clamp(12, 18);
        self.changed();
        cx.notify();
    }

    /// Replaces the code editor's preferences. Every Editor control writes
    /// through here, so the host's `on_change` callback saves and applies the
    /// whole set the same way it does for every other setting.
    pub fn set_editor_prefs(&mut self, prefs: EditorPrefs, cx: &mut Context<Self>) {
        self.editor = prefs;
        if let Some(inputs) = &self.editor_inputs {
            // A field drawn before this call still shows its old number, and
            // its next Blur would commit that number back over the change.
            let ruler_on = self.editor.ruler;
            let ruler_column = self.editor.ruler_column.to_string();
            let tab_size = self.editor.tab_size.to_string();
            inputs.ruler_column.update(cx, |input, cx| {
                input.set_disabled(!ruler_on, cx);
                if input.text() != ruler_column {
                    input.set_text(ruler_column, cx);
                }
            });
            inputs.tab_size.update(cx, |input, cx| {
                if input.text() != tab_size {
                    input.set_text(tab_size, cx);
                }
            });
        }
        self.changed();
        cx.notify();
    }

    fn set_control_socket_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.control_socket_enabled = enabled;
        self.changed();
        cx.notify();
    }

    fn set_updates_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.update_state.enabled = enabled;
        if let Some(callback) = &self.on_update_enabled_change {
            callback(enabled);
        }
        cx.notify();
    }

    fn theme_segment(mode: ThemeMode) -> usize {
        match mode {
            ThemeMode::System => 0,
            ThemeMode::Light => 1,
            ThemeMode::Dark => 2,
        }
    }

    fn set_provider_visibility(
        &mut self,
        provider: ProviderKind,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        match provider {
            ProviderKind::Claude => self.claude_show_in_bar = enabled,
            ProviderKind::Codex => self.codex_show_in_bar = enabled,
            ProviderKind::OpenCodeGo => self.opencode_show_in_bar = enabled,
            ProviderKind::OllamaCloud => self.ollama_show_in_bar = enabled,
        }
        self.changed();
        cx.notify();
    }

    fn provider_visibility(&self, provider: ProviderKind) -> bool {
        match provider {
            ProviderKind::Claude => self.claude_show_in_bar,
            ProviderKind::Codex => self.codex_show_in_bar,
            ProviderKind::OpenCodeGo => self.opencode_show_in_bar,
            ProviderKind::OllamaCloud => self.ollama_show_in_bar,
        }
    }

    fn set_refresh_interval(&mut self, value: i32, cx: &mut Context<Self>) {
        self.refresh_interval = value.clamp(1, 60);
        self.changed();
        cx.notify();
    }

    fn set_claude_ide_bridge(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.claude_ide_bridge = enabled;
        self.changed();
        cx.notify();
    }

    /// The switch changed somewhere other than this screen (the control socket): show it
    /// without telling the host again, which already acted.
    pub fn apply_claude_ide_bridge(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.claude_ide_bridge != enabled {
            self.claude_ide_bridge = enabled;
            cx.notify();
        }
    }

    fn set_resume_agent_sessions(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.resume_agent_sessions = enabled;
        self.changed();
        cx.notify();
    }

    fn set_auto_naming(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.auto_naming = enabled;
        self.changed();
        cx.notify();
    }

    fn set_limit_chat_history(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.limit_chat_history = enabled;
        self.changed();
        cx.notify();
    }

    fn set_chat_retention(&mut self, value: i32, cx: &mut Context<Self>) {
        self.chat_retention = value.clamp(5, 500);
        self.changed();
        cx.notify();
    }

    fn set_limit_mounted_worktrees(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.limit_mounted_worktrees = enabled;
        self.changed();
        cx.notify();
    }

    fn set_mounted_worktrees(&mut self, value: i32, cx: &mut Context<Self>) {
        self.mounted_worktrees = value.clamp(2, 50);
        self.changed();
        cx.notify();
    }

    fn set_summarizer_agent(&mut self, choice: SummarizerChoice, cx: &mut Context<Self>) {
        self.summarizer_agent = choice;
        self.close_summarizer_picker(cx);
        self.changed();
        cx.notify();
    }

    /// Re-reads the provider cards' account states from disk. This is what
    /// "Refresh now" means on this surface: the cards show local credential
    /// state, so a refresh is a fresh read — a user who just ran
    /// `claude login` in a terminal gets the card to match without a
    /// relaunch (F-SET-10).
    /// Handles the Agent Skill card's Install button (F-SET-09): hands the
    /// install to the host and shows the in-flight line (a previous report is
    /// cleared so the screen never shows a stale outcome next to a new
    /// attempt). A click while the install runs is refused, so it starts once.
    fn install_skill_clicked(&mut self, cx: &mut Context<Self>) {
        if self.skill_install_launched {
            return;
        }
        self.skill_install_launched = true;
        self.skill_install_report = None;
        cx.notify();
        if let Some(handler) = self.on_install_skill.clone() {
            handler();
        }
    }

    /// Handles the Agent Hooks card's Install button: hands the install to
    /// the host and shows the in-flight line (a previous report is cleared
    /// so the screen never shows a stale outcome next to a new attempt).
    fn install_hooks_clicked(&mut self, cx: &mut Context<Self>) {
        self.hooks_install_launched = true;
        self.hooks_install_report = None;
        cx.notify();
        if let Some(handler) = self.on_install_hooks.clone() {
            handler();
        }
    }

    /// Handles the sirioctl card's Install in PATH button: hands the job to
    /// the host and disables the button until the host reports back. A click
    /// while the job runs is refused, so the job starts once.
    fn install_cli_clicked(&mut self, cx: &mut Context<Self>) {
        if self.cli_install_running {
            return;
        }
        self.cli_install_running = true;
        cx.notify();
        if let Some(handler) = self.on_install_cli.clone() {
            handler();
        }
    }

    /// The sirioctl card's rows once the host has reported: where the copy is
    /// and which build it is, then the login PATH's verdict with Install in
    /// PATH beside it. The read-only words are selectable and sit outside the
    /// button, which is clickable.
    fn cli_card_rows(&self, status: &CliStatus, entity: Entity<Self>, theme: Theme) -> gpui::Div {
        let place_label = div()
            .flex()
            .flex_col()
            .justify_center()
            .flex_1()
            .text_size(theme.typography.headline)
            .text_color(theme.ely.fg)
            .child(selectable_text("sirioctl").id("settings-cli-title"))
            .child(
                div()
                    .debug_selector(|| "settings-cli-path".into())
                    .mt(px(2.0))
                    .text_size(theme.typography.footnote)
                    .text_color(theme.ely.fg_muted)
                    .child(selectable_text(status.stable_path.clone()).id("settings-cli-path-text"))
                    .when(!status.version_line.is_empty(), |caption| {
                        caption.child(
                            selectable_text(status.version_line.clone()).id("settings-cli-version"),
                        )
                    }),
            );
        let install_entity = entity.clone();
        let install_handler =
            (self.on_install_cli.is_some() && !self.cli_install_running).then(|| {
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                    install_entity.update(cx, |settings, cx| settings.install_cli_clicked(cx));
                }
            });
        let link_label = div()
            .flex()
            .flex_col()
            .justify_center()
            .flex_1()
            .text_size(theme.typography.headline)
            .text_color(theme.ely.fg)
            .child(selectable_text("PATH").id("settings-cli-link-title"))
            .child(
                div()
                    .debug_selector(|| "settings-cli-link".into())
                    .mt(px(2.0))
                    .text_size(theme.typography.footnote)
                    .text_color(theme.ely.fg_muted)
                    .child(selectable_text(status.path_line.clone()).id("settings-cli-link-text")),
            );
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(
                controls::row_view(place_label, div(), theme)
                    .id("settings-cli-path-row")
                    .debug_selector(|| "settings-cli-path-row".into()),
            )
            .child(controls::separator(theme))
            .child(
                controls::row_view(
                    link_label,
                    controls::button_maybe(
                        "general-install-cli",
                        "Install in PATH",
                        theme,
                        install_handler,
                    ),
                    theme,
                )
                .id("settings-cli-link-row")
                .debug_selector(|| "settings-cli-link-row".into()),
            )
    }

    fn refresh_provider_accounts(&mut self, cx: &mut Context<Self>) {
        self.provider_accounts = ProviderAccountStates::discovered();
        self.sync_account_identity_cache();
        self.sync_agent_accounts();
        cx.notify();
    }

    /// Requests an app-owned terminal on every supported desktop platform.
    fn launch_account_login(&mut self, provider: ProviderKind, cx: &mut Context<Self>) {
        if self.account_login_pending.is_some() {
            return;
        }
        let Some(login) = provider_login_command(provider) else {
            return;
        };
        self.account_action_error = None;
        self.account_login_id += 1;
        self.account_login_pending = Some(provider);
        cx.emit(SettingsEvent::StartAccountLogin(AccountLoginRequest {
            id: self.account_login_id,
            program: login.program,
            args: login.args,
        }));
        cx.notify();
    }

    pub fn is_account_login_current(&self, id: u64) -> bool {
        self.account_login_pending.is_some() && self.account_login_id == id
    }

    pub fn set_account_login_surface(
        &mut self,
        id: u64,
        surface: gpui::AnyView,
        cx: &mut Context<Self>,
    ) {
        if self.is_account_login_current(id) {
            self.account_login_surface = Some(surface);
            cx.notify();
        }
    }

    /// Late exits from canceled attempts cannot clear a newer login or its error.
    pub fn complete_account_login(
        &mut self,
        id: u64,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if !self.is_account_login_current(id) {
            return;
        }
        let provider = self.account_login_pending.take().expect("current login");
        self.account_login_surface = None;
        let succeeded = result.is_ok();
        self.account_action_error = result.err().map(|message| (provider, message));
        if self.account_action_error.is_some() {
            self.schedule_account_error_dismissal(id, cx);
        }
        self.refresh_provider_accounts(cx);
        if succeeded {
            cx.emit(SettingsEvent::RefreshUsage);
        }
    }

    pub fn cancel_account_login(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.account_login_pending.take() else {
            return;
        };
        self.account_login_surface = None;
        self.account_action_error = Some((provider, "Sign-in canceled".to_string()));
        self.schedule_account_error_dismissal(self.account_login_id, cx);
        cx.notify();
    }

    /// Clears `account_action_error` after a delay, unless a newer login
    /// attempt already took its place — same dismissal shape as
    /// `chat::ChatView::show_attach_error`.
    fn schedule_account_error_dismissal(&mut self, id: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(ACCOUNT_ERROR_DISMISS)
                .await;
            let _ = this.update(cx, |settings, cx| {
                if settings.account_login_id == id {
                    settings.account_action_error = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Re-runs agent discovery for the Agents screen's "↻ Refresh" button
    /// (F-SET-16), the same re-read-from-disk meaning "Refresh now" already
    /// has on the AI Providers screen: an agent installed or removed since
    /// launch shows up without a relaunch. This button doubles as the
    /// registry error state's retry (F-SET-17).
    ///
    /// Also stamps [`Self::agent_last_refreshed`] — Search and Refresh were
    /// both genuinely wired before this row; what was missing was a
    /// rendered sign the click did anything, which a byte-identical capture
    /// (a Refresh with nothing new to discover) then read as "absent".
    fn refresh_agent_availability(&mut self, cx: &mut Context<Self>) {
        self.apply_agent_discovery(try_discover_availability());
        self.agent_last_refreshed = Some(Self::format_refreshed_stamp());
        // The PATH sweep above is local; the registry document itself is
        // the host's to re-fetch (24 h cache respected) — Task 9's promise,
        // wired here.
        cx.emit(SettingsEvent::RefreshAgentSources);
        cx.notify();
    }

    /// The Agents screen's "Refreshed …" stamp (F-SET-16), local time to
    /// the second — the same clock and precision `chat.rs`'s message
    /// timestamps already use.
    fn format_refreshed_stamp() -> String {
        chrono::Local::now().format("%H:%M:%S").to_string()
    }

    /// The registry failure message, shaped like the Swift original's
    /// `AcpAgentCenter.registryError`.
    fn registry_error_message(error: &DiscoveryError) -> String {
        format!("Could not load the agent registry: {error}")
    }

    /// Applies one discovery sweep's outcome (F-SET-17): success replaces
    /// the rows and clears the banner; failure keeps the previous rows on
    /// screen — the last good list stays visible under the error, exactly
    /// as the Swift registry keeps its rows from the last successful fetch
    /// — and records the renderable message.
    fn apply_agent_discovery(&mut self, outcome: Result<Vec<AgentAvailability>, DiscoveryError>) {
        match outcome {
            Ok(rows) => {
                self.provider_availability = rows;
                self.agent_registry_error = None;
            }
            Err(error) => {
                self.agent_registry_error = Some(Self::registry_error_message(&error));
            }
        }
    }

    /// The clipboard text a paste into one of these single-line fields
    /// inserts. A DevTools or URL-bar copy usually carries a trailing
    /// newline, which would corrupt the stored cookie header and the
    /// persisted workspace id — so it is trimmed here, once, for every
    /// field that pastes.
    fn pasted_field_text(cx: &App) -> Option<String> {
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    }

    /// Blink timer tick shared by every settings text field's caret.
    fn flip_field_blink(&mut self, cx: &mut Context<Self>) {
        self.field_blink.flip();
        cx.notify();
    }

    /// Raw-keystroke handling for the OpenCode Go cookie field (F-SET-12),
    /// the agents search field's backspace/character pattern. The typed
    /// text stays transient — Save moves it into the credential store.
    /// A cookie is pasted, never typed: ctrl-v/cmd-v insert the clipboard
    /// text, which the character branch below must not also swallow.
    fn on_opencode_cookie_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.field_blink.wake();
        let key = event.keystroke.key.as_str();
        if key == "v" && (event.keystroke.modifiers.platform || event.keystroke.modifiers.control) {
            if let Some(text) = Self::pasted_field_text(cx) {
                self.opencode_cookie_input.push_str(&text);
            }
        } else if key == "backspace" || key == "delete" {
            self.opencode_cookie_input.pop();
        } else if let Some(character) = event.keystroke.key_char.as_deref()
            && !event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.control
        {
            self.opencode_cookie_input.push_str(character);
        }
        cx.notify();
    }

    /// Raw-keystroke handling for the workspace-ID override (F-SET-12).
    /// Unlike the cookie this *is* the durable value, so every edit goes
    /// through the persistence contract — the macOS original binds the
    /// same field to `@AppStorage` and refreshes usage on change, which
    /// here falls out of the host routing the changed snapshot into the
    /// status bar's preferences.
    fn on_opencode_override_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.field_blink.wake();
        let key = event.keystroke.key.as_str();
        if key == "v" && (event.keystroke.modifiers.platform || event.keystroke.modifiers.control) {
            if let Some(text) = Self::pasted_field_text(cx) {
                self.opencode_workspace_id_override.push_str(&text);
            }
        } else if key == "backspace" || key == "delete" {
            self.opencode_workspace_id_override.pop();
        } else if let Some(character) = event.keystroke.key_char.as_deref()
            && !event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.control
        {
            self.opencode_workspace_id_override.push_str(character);
        }
        self.changed();
        cx.notify();
    }

    /// Saves the typed cookie into the credential store (F-SET-12). On
    /// success the input clears, the account state flips to signed in and
    /// the provider's usage bar segment turns on through the persistence
    /// contract — the macOS Save button's exact side effects (its
    /// `showInBar = true` + `refreshOpencodeGo` pair rides the existing
    /// visibility plumbing: `changed()` → host persists → the status bar
    /// re-derives its preferences and refetches). On failure the input is
    /// *kept* alongside a visible error: this control's one forbidden
    /// outcome is dropping the pasted value silently.
    fn save_opencode_cookie(&mut self, cx: &mut Context<Self>) {
        let cookie = self.opencode_cookie_input.trim().to_string();
        if cookie.is_empty() {
            return;
        }
        let outcome = match &self.credential_store {
            Some(store) => store.set(OpenCodeGoUsageFetcher::COOKIE_KEY, &cookie),
            None => Err(CredentialStoreError::NoHome),
        };
        match outcome {
            Ok(()) => {
                self.opencode_cookie_input.clear();
                self.opencode_cookie_error = None;
                // Presence in the store we just wrote is known — no disk
                // re-read needed, and none would say more (presence, not
                // validity, is the account-state contract).
                self.provider_accounts.opencode_go =
                    ProviderAccountStatus::from_account_state(LocalAccountState::SignedIn);
                self.set_provider_visibility(ProviderKind::OpenCodeGo, true, cx);
            }
            Err(error) => {
                self.opencode_cookie_error =
                    Some(format!("Failed to update the credential store — {error}"));
                cx.notify();
            }
        }
    }

    /// Deletes the stored cookie (F-SET-12): the account state flips to
    /// not signed in and the provider leaves the usage bar, mirroring the
    /// macOS Clear button.
    fn clear_opencode_cookie(&mut self, cx: &mut Context<Self>) {
        let outcome = match &self.credential_store {
            Some(store) => store.delete(OpenCodeGoUsageFetcher::COOKIE_KEY),
            None => Err(CredentialStoreError::NoHome),
        };
        match outcome {
            Ok(()) => {
                self.opencode_cookie_error = None;
                self.provider_accounts.opencode_go =
                    ProviderAccountStatus::from_account_state(LocalAccountState::SignedOut);
                self.set_provider_visibility(ProviderKind::OpenCodeGo, false, cx);
            }
            Err(error) => {
                self.opencode_cookie_error =
                    Some(format!("Failed to update the credential store — {error}"));
                cx.notify();
            }
        }
    }

    /// Clears the workspace-ID override back to discovery (F-SET-12).
    fn clear_opencode_override(&mut self, cx: &mut Context<Self>) {
        self.opencode_workspace_id_override.clear();
        self.changed();
        cx.notify();
    }

    /// Raw-keystroke handling for the PlantUML server field — every edit is
    /// durable, as for the workspace-ID override.
    fn on_plantuml_server_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.field_blink.wake();
        let key = event.keystroke.key.as_str();
        if key == "v" && (event.keystroke.modifiers.platform || event.keystroke.modifiers.control) {
            if let Some(text) = Self::pasted_field_text(cx) {
                self.plantuml_server.push_str(&text);
            }
        } else if key == "backspace" || key == "delete" {
            self.plantuml_server.pop();
        } else if let Some(character) = event.keystroke.key_char.as_deref()
            && !event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.control
        {
            self.plantuml_server.push_str(character);
        }
        self.changed();
        cx.notify();
    }

    fn clear_plantuml_server(&mut self, cx: &mut Context<Self>) {
        self.plantuml_server.clear();
        self.changed();
        cx.notify();
    }

    /// Raw-keystroke handling for the Ollama Cloud cookie (F-SET-13) —
    /// transient like [`Self::on_opencode_cookie_key`]: nothing durable
    /// happens until Save. Paste lands the same way, for the same reason.
    fn on_ollama_cookie_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.field_blink.wake();
        let key = event.keystroke.key.as_str();
        if key == "v" && (event.keystroke.modifiers.platform || event.keystroke.modifiers.control) {
            if let Some(text) = Self::pasted_field_text(cx) {
                self.ollama_cookie_input.push_str(&text);
            }
        } else if key == "backspace" || key == "delete" {
            self.ollama_cookie_input.pop();
        } else if let Some(character) = event.keystroke.key_char.as_deref()
            && !event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.control
        {
            self.ollama_cookie_input.push_str(character);
        }
        cx.notify();
    }

    /// Saves the typed Ollama Cloud cookie (F-SET-13) — the macOS Save
    /// button's exact side effects, same shape as
    /// [`Self::save_opencode_cookie`]: on success the input clears, the
    /// account state flips to signed in and the bar segment turns on
    /// through the persistence contract (the status bar refetches from its
    /// re-derived preferences). On failure the input is *kept* alongside a
    /// visible error — never a silently dropped paste.
    fn save_ollama_cookie(&mut self, cx: &mut Context<Self>) {
        let cookie = self.ollama_cookie_input.trim().to_string();
        if cookie.is_empty() {
            return;
        }
        let outcome = match &self.credential_store {
            Some(store) => store.set(OllamaCloudUsageFetcher::COOKIE_KEY, &cookie),
            None => Err(CredentialStoreError::NoHome),
        };
        match outcome {
            Ok(()) => {
                self.ollama_cookie_input.clear();
                self.ollama_cookie_error = None;
                self.provider_accounts.ollama_cloud =
                    ProviderAccountStatus::from_account_state(LocalAccountState::SignedIn);
                self.set_provider_visibility(ProviderKind::OllamaCloud, true, cx);
            }
            Err(error) => {
                self.ollama_cookie_error =
                    Some(format!("Failed to update the credential store — {error}"));
                cx.notify();
            }
        }
    }

    /// Deletes the stored Ollama Cloud cookie (F-SET-13): the account
    /// state flips to not signed in and the provider leaves the usage bar,
    /// mirroring the macOS Clear button.
    fn clear_ollama_cookie(&mut self, cx: &mut Context<Self>) {
        let outcome = match &self.credential_store {
            Some(store) => store.delete(OllamaCloudUsageFetcher::COOKIE_KEY),
            None => Err(CredentialStoreError::NoHome),
        };
        match outcome {
            Ok(()) => {
                self.ollama_cookie_error = None;
                self.provider_accounts.ollama_cloud =
                    ProviderAccountStatus::from_account_state(LocalAccountState::SignedOut);
                self.set_provider_visibility(ProviderKind::OllamaCloud, false, cx);
            }
            Err(error) => {
                self.ollama_cookie_error =
                    Some(format!("Failed to update the credential store — {error}"));
                cx.notify();
            }
        }
    }

    /// Tells the surface to take focus on its next render. Called by the
    /// host when the settings surface opens, so the shell's Escape handler
    /// (attached to the workspace root, which the focused surface's dispatch
    /// path includes) can receive the keystroke (F-SET-02).
    pub fn request_surface_focus(&mut self) {
        self.surface_focus_pending = true;
    }

    /// Whether the summarizer picker may open: the picker chooses the agent
    /// that auto-renames tabs, so it is disabled while auto-naming is off
    /// (F-SET-05's VERIFY clause: "the summarizer picker is disabled when
    /// off and enabled when on").
    fn summarizer_picker_enabled(&self) -> bool {
        self.auto_naming
    }

    fn toggle_summarizer_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.summarizer_picker_enabled() {
            return;
        }
        self.summarizer_popover_open = !self.summarizer_popover_open;
        if self.summarizer_popover_open {
            let focus = self.summarizer_focus.clone();
            window.focus(&focus, cx);
        } else {
            self.surface_focus_pending = true;
        }
        cx.notify();
    }

    fn close_summarizer_picker(&mut self, cx: &mut Context<Self>) {
        if !self.summarizer_popover_open {
            return;
        }
        self.summarizer_popover_open = false;
        // The menu held focus; hand it back to the surface so the shell's
        // Escape keeps closing settings rather than dying on the stale
        // focus the closed menu left behind.
        self.surface_focus_pending = true;
        cx.notify();
    }

    fn render_header(&self, theme: Theme) -> impl IntoElement {
        let back = self.on_back.clone();
        div()
            .h(px(HEADER_HEIGHT))
            .w_full()
            .px(px(12.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .bg(theme.ely.bg)
            .child(
                // The arrow is the control: no word beside it, and sized
                // off `large_title` so it still tracks the interface font
                // size rather than freezing at one pixel count.
                div()
                    .id("settings-back")
                    .debug_selector(|| "settings-back".into())
                    .w(px(BACK_CONTROL_SIZE))
                    .h(px(BACK_CONTROL_SIZE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme.radii.chip_active)
                    .text_color(theme.ely.fg)
                    .hover(|style| style.bg(theme.ely.hover))
                    .on_click(move |_, _, _| {
                        if let Some(callback) = &back {
                            callback();
                        }
                    })
                    .child(
                        IconElement::new(
                            Icon::ChevronLeft,
                            IconSize::Custom(theme.typography.large_title),
                        )
                        .text_color(theme.ely.fg),
                    ),
            )
            .child(
                div()
                    .text_size(theme.typography.title3)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.ely.fg)
                    .child(selectable_text("Settings")),
            )
    }

    fn render_categories(&self, theme: Theme, entity: Entity<Self>) -> impl IntoElement {
        let mut list = div()
            .w(theme.typography.proportional(CATEGORY_WIDTH))
            .h_full()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .bg(theme.ely.bg);

        for (category_index, category) in SettingsCategory::ALL.into_iter().enumerate() {
            let selected = self.category == category;
            let entity = entity.clone();
            list = list.child(
                div()
                    .id(format!("settings-category-{:?}", category))
                    .debug_selector(move || format!("settings-category-{:?}", category))
                    .w_full()
                    .h(theme.typography.scaled(30.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .rounded(theme.radii.control)
                    .text_size(theme.typography.headline)
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if selected {
                        theme.ely.fg
                    } else {
                        theme.ely.fg_muted
                    })
                    .when(selected, |this| this.bg(theme.ely.active))
                    .hover(|style| style.bg(theme.ely.hover))
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |this, cx| this.select_category(category, cx));
                    })
                    .child(
                        div()
                            .w(px(16.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                IconElement::new(category.glyph(), IconSize::Small).text_color(
                                    if selected {
                                        theme.ely.fg
                                    } else {
                                        theme.ely.fg_muted
                                    },
                                ),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("settings-category-title-{category:?}"))
                            .child(text!(
                                id = ("settings-category-title", category_index),
                                category.title()
                            )),
                    ),
            );
        }

        list.child(div().flex_1())
    }

    /// The width of the Font select: the widest pair title, laid out in the family and at the
    /// size the trigger draws its value in, plus the trigger's chrome, rounded up. Every number
    /// is read from where Ely's `Select` trigger takes it (vendor/ely/crates/ely-core/src/forms/
    /// select.rs, `field_button` and `Select::render`), so the title never ellipsises:
    /// - text size: `ElyTheme::text_size(TextSize::Base)`, what `input::text_size` gives a
    ///   `ControlSize::Md` select (the default); Sirio's `ThemeMetrics` makes it `base_size`.
    /// - family: the trigger sets none, so it inherits the shell frame's `ui_family`.
    /// - padding: `ElyTheme::control_padding(ControlSize::Md)` on each side (`.px`).
    /// - border: 1 px on each side (`.border_1()`).
    /// - gap: `.gap_2()`, 0.5 rem, between the value and the icon.
    /// - icon: `ElyTheme::icon_size(IconSize::Xs)`, the `ChevronsUpDown` after the value.
    /// - 1 px of slack: gpui rounds each border to whole device pixels (2 dp, 1.14 px a side at
    ///   175%) and floors a `.w()` to the half pixel, together up to about 0.6 px.
    fn font_select_width(window: &mut Window, cx: &App) -> f32 {
        let ely = cx.global::<ElyTheme>();
        let rem = window.rem_size();
        let text_size = ely.text_size(TextSize::Base).to_pixels(rem);
        let padding = ely.control_padding(ControlSize::Md).to_pixels(rem);
        let icon = ely.icon_size(ElyIconSize::Xs).to_pixels(rem);
        let gap = gpui::rems(0.5).to_pixels(rem);
        let border = px(1.0);
        let family = Theme::get(cx).typography.ui_family;
        let widest = FontPair::ALL
            .into_iter()
            .map(|pair| {
                let title = pair.title();
                let line = window.text_system().layout_line(
                    title,
                    text_size,
                    &[gpui::TextRun {
                        len: title.len(),
                        font: gpui::font(family),
                        color: Hsla::default(),
                        ..Default::default()
                    }],
                    None,
                );
                f32::from(line.width)
            })
            .fold(0.0_f32, f32::max);
        let chrome = f32::from(padding * 2.0 + border * 2.0 + gap + icon);
        (widest + chrome).ceil() + 1.0
    }

    /// The Font row's control: Ely's select over the bundled pairs, titled in plain labels. It
    /// sits in its own key context, where Escape is bound to nothing, so the shell's global
    /// Escape does not close Settings while the list is open: Ely's trigger closes the list and
    /// stops the key. An Escape that bubbles up to this wrapper met a closed list, and closes
    /// Settings like the global binding would have. The wrapper is as wide as the widest title
    /// needs at the current family and size, see [`Self::font_select_width`].
    fn render_font_select(
        &self,
        entity: Entity<Self>,
        window: &mut Window,
        cx: &App,
    ) -> impl IntoElement {
        let width = Self::font_select_width(window, cx);
        let choices = FontPair::ALL
            .into_iter()
            .map(|pair| Choice::new(pair.id(), pair.title()));
        let select = Select::new("appearance-font-select", choices)
            .label("Font")
            .selected(self.font_pair.id())
            .on_change(move |value, _, cx| {
                let pair = FontPair::from_id(value);
                entity.update(cx, |this, cx| this.set_font_pair(pair, cx));
            });
        let back = self.on_back.clone();
        div()
            .id("appearance-font")
            .debug_selector(|| "appearance-font".into())
            .key_context(FONT_SELECT_CONTEXT)
            .w(px(width))
            .on_key_down(move |event, _, cx| {
                let keystroke = &event.keystroke;
                if keystroke.key == "escape"
                    && !keystroke.modifiers.modified()
                    && let Some(back) = &back
                {
                    cx.stop_propagation();
                    back();
                }
            })
            .child(select)
            .children(
                cfg!(debug_assertions).then(|| controls::probe_canvas(&self.probe.font)),
            )
    }

    fn render_appearance(
        &self,
        theme: Theme,
        mode: ThemeMode,
        entity: Entity<Self>,
        window: &mut Window,
        cx: &App,
    ) -> gpui::Div {
        let theme_entity = entity.clone();
        let theme_control = controls::segmented(
            "appearance-theme",
            SEGMENTED_THEME,
            Self::theme_segment(mode),
            theme,
            move |index, cx| {
                let mode = match index {
                    1 => ThemeMode::Light,
                    2 => ThemeMode::Dark,
                    _ => ThemeMode::System,
                };
                theme_entity.update(cx, |this, cx| this.set_theme_mode(mode, cx));
            },
        );
        let base_entity = entity.clone();
        let base_control = controls::segmented(
            "appearance-base-color",
            SEGMENTED_BASE_COLOR,
            base_color_segment(self.base_color),
            theme,
            move |index, cx| {
                base_entity.update(cx, |this, cx| this.set_base_color(index, cx));
            },
        );
        let translucency_entity = entity.clone();
        let translucency = controls::toggle(
            "appearance-translucency",
            self.translucency,
            theme,
            move |_, _, cx| {
                translucency_entity
                    .update(cx, |this, cx| this.set_translucency(!this.translucency, cx));
            },
        );

        let mut theme_card = controls::card(theme)
            .child(
                div()
                    .id("settings-appearance-theme-row")
                    .child(controls::row("Appearance", None, theme_control, theme)),
            )
            .child(controls::separator(theme));
        theme_card = theme_card
            .child(
                div()
                    .id("settings-appearance-base-color-row")
                    .debug_selector(|| "settings-appearance-base-color-row".into())
                    .child(controls::row_wrapping("Base color", base_control, theme)),
            )
            .child(controls::separator(theme));
        theme_card = theme_card.child(
            div()
                .id("settings-appearance-translucency-row")
                .child(controls::row("Translucency", None, translucency, theme)),
        );

        let interface_entity = entity.clone();
        let interface_stepper = controls::stepper_probed(
            "interface-font-size",
            self.interface_font_size,
            "pt",
            theme,
            Some(&self.probe.font_size_up),
            move |value, cx| {
                interface_entity.update(cx, |this, cx| this.set_interface_font_size(value, cx));
            },
        );
        let terminal_entity = entity.clone();
        let terminal_stepper = controls::stepper(
            "terminal-font-size",
            self.terminal_font_size,
            "pt",
            theme,
            move |value, cx| {
                terminal_entity.update(cx, |this, cx| this.set_terminal_font_size(value, cx));
            },
        );

        let interface_card = controls::card(theme)
            .child(
                div()
                    .id("settings-interface-font-row")
                    .child(controls::row(
                        "Font",
                        None,
                        self.render_font_select(entity.clone(), window, cx),
                        theme,
                    )),
            )
            .child(controls::separator(theme))
            .child(div().id("settings-interface-font-size-row").child(
                // #201: no subtitle. `controls::stepper` is given the
                // value *and* the unit, so it already reads "13 pt"; a
                // subtitle repeating it left the row saying the number
                // twice and saying nothing about the setting. The
                // comparable stepper row, "Keep chats per worktree",
                // passes `None` here for the same reason.
                controls::row("Font size", None, interface_stepper, theme),
            ));
        let terminal_card =
            controls::card(theme).child(div().id("settings-terminal-font-size-row").child(
                // #201: see the interface row above.
                controls::row("Font size", None, terminal_stepper, theme),
            ));

        div()
            .w(px(CONTENT_WIDTH))
            .pt(px(DETAIL_TOP_PADDING))
            .pb(px(DETAIL_BOTTOM_PADDING))
            .child(settings_section("Theme", theme_card, theme))
            .child(settings_section("Interface", interface_card, theme))
            .child(settings_section("Terminal", terminal_card, theme))
    }

    fn render_provider_card(
        &self,
        view: ProviderCardView,
        entity: Entity<Self>,
        theme: Theme,
        window: &Window,
    ) -> gpui::Div {
        let ProviderCardView {
            kind: provider,
            title,
            glyph_color,
            status,
        } = view;
        let status_label = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(theme.typography.headline)
            .text_color(theme.ely.fg)
            .child(
                div()
                    .w(px(18.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        IconElement::new(provider.icon(), IconSize::Medium).text_color(glyph_color),
                    ),
            )
            .child(selectable_text("Status").id(format!("settings-provider-status-label-{title}")));
        // The status value is the derived account state — signed in, not
        // signed in, or honestly unknown — never a hardcoded "Active" that
        // claimed a working account without checking. Green only when real
        // credentials exist; "Not signed in" and "Unknown" are neutral,
        // informational states.
        let mut status_value = div()
            .id(format!("settings-provider-account-status-{title}"))
            .debug_selector(move || format!("settings-provider-account-status-{title}"))
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(theme.typography.callout)
            .text_color(theme.ely.fg)
            .child(
                div()
                    .w(px(8.0))
                    .h(px(8.0))
                    .rounded(px(4.0))
                    .bg(if status.signed_in {
                        theme.ely.success
                    } else {
                        theme.ely.fg_subtle
                    }),
            )
            .child(selectable_text(status.label));
        if let Some(identity) = status.identity.clone() {
            status_value = status_value.child(
                div()
                    .id(format!("settings-provider-account-identity-{title}"))
                    .debug_selector(move || format!("settings-provider-account-identity-{title}"))
                    .text_size(theme.typography.footnote)
                    .text_color(theme.ely.fg_muted)
                    .child(selectable_text(identity)),
            );
        }

        let visibility_entity = entity.clone();
        let visibility = controls::toggle(
            match provider {
                ProviderKind::Claude => "provider-claude-visibility",
                ProviderKind::Codex => "provider-codex-visibility",
                ProviderKind::OpenCodeGo => "provider-opencode-visibility",
                ProviderKind::OllamaCloud => "provider-ollama-visibility",
            },
            self.provider_visibility(provider),
            theme,
            move |_, _, cx| {
                visibility_entity.update(cx, |this, cx| {
                    let enabled = !this.provider_visibility(provider);
                    this.set_provider_visibility(provider, enabled, cx);
                });
            },
        );

        let refresh_entity = entity.clone();
        let refresh_stepper = controls::stepper(
            match provider {
                ProviderKind::Claude => "provider-claude-refresh",
                ProviderKind::Codex => "provider-codex-refresh",
                ProviderKind::OpenCodeGo => "provider-opencode-refresh",
                ProviderKind::OllamaCloud => "provider-ollama-refresh",
            },
            self.refresh_interval,
            "min",
            theme,
            move |value, cx| {
                refresh_entity.update(cx, |this, cx| this.set_refresh_interval(value, cx));
            },
        );
        let refresh_now_entity = entity.clone();
        let refresh_now = controls::button(
            match provider {
                ProviderKind::Claude => "refresh-claude-now",
                ProviderKind::Codex => "refresh-codex-now",
                ProviderKind::OpenCodeGo => "refresh-opencode-now",
                ProviderKind::OllamaCloud => "refresh-ollama-now",
            },
            "Refresh now",
            theme,
            move |_, _, cx| {
                refresh_now_entity.update(cx, |this, cx| this.refresh_provider_accounts(cx));
            },
        );

        let mut card = controls::card(theme)
            .child(controls::row_view(status_label, status_value, theme))
            .child(controls::separator(theme))
            .child(controls::row("Show in usage bar", None, visibility, theme))
            .child(controls::separator(theme))
            .child(controls::row(
                "Refresh interval",
                None,
                refresh_stepper,
                theme,
            ))
            .child(controls::separator(theme))
            .child(controls::action_row(refresh_now, theme))
            .child(controls::separator(theme));

        // Claude Code's `/ide`: Sirio serves the IDE protocol its terminals connect to.
        if provider == ProviderKind::Claude {
            let ide_entity = entity.clone();
            let ide_bridge = controls::toggle(
                "provider-claude-ide-bridge",
                self.claude_ide_bridge,
                theme,
                move |_, _, cx| {
                    ide_entity.update(cx, |this, cx| {
                        this.set_claude_ide_bridge(!this.claude_ide_bridge, cx);
                    });
                },
            );
            card = card
                .child(controls::row(
                    "Connect Claude Code to Sirio (/ide)",
                    None,
                    ide_bridge,
                    theme,
                ))
                .child(controls::separator(theme));
        }

        // F-SET-12/F-SET-13: OpenCode Go and Ollama Cloud authenticate
        // with a pasted web cookie — Claude and Codex read the credential
        // files their own CLIs write, so their cards have no equivalent
        // rows.
        if provider == ProviderKind::OpenCodeGo {
            card = self.opencode_cookie_section(card, entity.clone(), theme, window);
        }
        if provider == ProviderKind::OllamaCloud {
            card = self.ollama_cookie_section(card, entity.clone(), theme, window);
        }

        // F-SET-13: the Ollama Cloud card ends at its cookie section — the
        // reference card has no Accounts list, no System default row and no
        // login flow (its only credential is the pasted cookie above), so
        // none of the account rows below exist for it.
        if provider == ProviderKind::OllamaCloud {
            return card;
        }

        // F-SET-14: this app never holds its own per-provider credentials
        // (see the "System default" row's comment below), so "Add Account"
        // cannot open an isolated in-app account the way the macOS original
        // does — it delegates to the provider CLI's own login flow rather
        // than inventing a Sirio-owned account store. The optional host
        // callback remains an override for embedding and tests.
        let provider_id = match provider {
            ProviderKind::Claude => "claude",
            ProviderKind::Codex => "codex",
            ProviderKind::OpenCodeGo => "opencode",
            ProviderKind::OllamaCloud => "ollama",
        };
        let manage_account_entity = entity.clone();
        let host_manage_account = self.on_manage_account.clone();
        let manage_account_handler = self.account_login_pending.is_none().then_some(
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                if let Some(handler) = host_manage_account.as_ref() {
                    handler(provider_id);
                } else {
                    manage_account_entity.update(cx, |settings, cx| {
                        settings.launch_account_login(provider, cx)
                    });
                }
            },
        );
        if let Some((error_provider, error)) = self.account_action_error.as_ref()
            && *error_provider == provider
        {
            card = card.child(
                div()
                    .id(format!("provider-account-error-{title}"))
                    .debug_selector(move || format!("provider-account-error-{title}"))
                    .px(px(spacing::MD))
                    .py(px(spacing::XS))
                    .text_size(theme.typography.footnote)
                    .text_color(theme.ely.danger)
                    .child(selectable_text(error.clone())),
            );
        }
        // F-SET-14: while this card's login is spawned and being waited on,
        // "Add Account" is replaced by a "Signing in…" indicator and a
        // Cancel button — a click that already reached a real subprocess
        // must not look like nothing happened, and a login that will not
        // finish (a wrong password, a login the user no longer wants) must
        // be escapable from the provider card.
        let account_action: AnyElement = if self.account_login_pending == Some(provider) {
            let cancel_entity = entity.clone();
            div()
                .flex()
                .items_center()
                .gap(px(spacing::MD))
                .child(
                    div()
                        .id(format!("account-login-pending-{title}"))
                        .debug_selector(move || format!("account-login-pending-{title}"))
                        .text_size(theme.typography.footnote)
                        .text_color(theme.ely.fg_muted)
                        .child(selectable_text("Signing in…")),
                )
                .child(controls::button(
                    match provider {
                        ProviderKind::Claude => "cancel-claude-account",
                        ProviderKind::Codex => "cancel-codex-account",
                        ProviderKind::OpenCodeGo => "cancel-opencode-account",
                        // Unreachable: the Ollama card returned above.
                        ProviderKind::OllamaCloud => "cancel-ollama-account",
                    },
                    "Cancel",
                    theme,
                    move |_, _, cx| {
                        cancel_entity.update(cx, |settings, cx| settings.cancel_account_login(cx));
                    },
                ))
                .into_any_element()
        } else {
            controls::button_maybe(
                match provider {
                    ProviderKind::Claude => "add-claude-account",
                    ProviderKind::Codex => "add-codex-account",
                    ProviderKind::OpenCodeGo => "add-opencode-account",
                    // Unreachable: the Ollama card returned above.
                    ProviderKind::OllamaCloud => "add-ollama-account",
                },
                "Add Account",
                theme,
                manage_account_handler,
            )
            .into_any_element()
        };
        // F-SET-15: the "System default" row's "Active" badge is a
        // selection marker among however many accounts exist for this
        // provider, not a hardcoded claim — it is active exactly when no
        // isolated account is selected. Claude/Codex may have any number of
        // additional isolated accounts (from `add_agent_account`); every
        // other provider keeps exactly the one always-active row it always
        // had, since the reference app never gave them multi-account
        // support either (see the comment above `account_action`).
        let (accounts, active_account_id) = match provider {
            ProviderKind::Claude => (
                self.claude_accounts.as_slice(),
                &self.active_claude_account_id,
            ),
            ProviderKind::Codex => (
                self.codex_accounts.as_slice(),
                &self.active_codex_account_id,
            ),
            ProviderKind::OpenCodeGo | ProviderKind::OllamaCloud => (&[][..], &None),
        };
        let select_entity = entity.clone();
        let select_provider_id = provider_id;
        card = card.child(controls::subsection_header(
            "Accounts",
            "Showing accounts for this device. New accounts are added there.",
            account_action,
            theme,
        ));
        if self.account_login_pending == Some(provider)
            && let Some(surface) = self.account_login_surface.as_ref()
        {
            card = card.child(
                div()
                    .id("account-login-terminal")
                    .debug_selector(|| "account-login-terminal".into())
                    .w_full()
                    .h(px(320.0))
                    .overflow_hidden()
                    .child(surface.clone()),
            );
        }
        card = card.child(controls::account_row(
            format!("system-default-{select_provider_id}"),
            "System default".to_string(),
            "Use your current CLI login on this device.".to_string(),
            active_account_id.is_none(),
            theme,
            {
                let entity = select_entity.clone();
                let provider_id = select_provider_id;
                move |_, _, cx| {
                    entity.update(cx, |settings, cx| {
                        settings.select_agent_account(provider_id, None, cx)
                    });
                }
            },
        ));
        for account in accounts {
            let is_active = active_account_id.as_deref() == Some(account.id.as_str());
            let account_id = account.id.clone();
            card = card.child(controls::account_row(
                format!("account-{}", account.id),
                account.label.clone(),
                account.config_dir_path.clone(),
                is_active,
                theme,
                {
                    let entity = select_entity.clone();
                    let provider_id = select_provider_id;
                    move |_, _, cx| {
                        entity.update(cx, |settings, cx| {
                            settings.select_agent_account(provider_id, Some(account_id.clone()), cx)
                        });
                    }
                },
            ));
        }
        card
    }

    /// One text-entry row for the OpenCode Go section (F-SET-12): the
    /// agents search field's click-to-focus + raw-keystroke shape, reused
    /// for the cookie (masked) and the workspace override (plain).
    #[allow(clippy::too_many_arguments)]
    fn opencode_text_field(
        id: &'static str,
        display_text: String,
        placeholder: &'static str,
        is_empty: bool,
        focus: FocusHandle,
        is_focused: bool,
        caret_visible: bool,
        theme: Theme,
        on_focus: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        on_key: impl Fn(&mut Self, &KeyDownEvent, &mut Window, &mut Context<Self>) + 'static,
        entity: Entity<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let click_entity = entity.clone();
        let key_entity = entity;
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .track_focus(&focus)
            .w(px(300.0))
            .h(px(28.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .rounded(theme.radii.control)
            .bg(theme.ely.sunken)
            .border_1()
            .border_color(if is_focused { theme.sirio.ring } else { theme.ely.border })
            .cursor(gpui::CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                click_entity.update(cx, |this, cx| on_focus(this, window, cx));
            })
            .on_key_down(move |event, window, cx| {
                key_entity.update(cx, |this, cx| on_key(this, event, window, cx));
            })
            .text_size(theme.typography.callout)
            .text_color(if is_empty {
                theme.ely.fg_subtle
            } else {
                theme.ely.fg
            })
            // #212: clip inside the field rather than drawing past its
            // border. Must shrink without growing: `flex_1` would push
            // the end-of-text caret to the far right.
            .overflow_hidden()
            .child(
                if is_empty {
                    // Empty and focused: the bar at the hint's start, the
                    // way Ely's `TextInput` paints an empty field.
                    caret::field_placeholder(
                        text!(placeholder.to_string()),
                        is_focused.then(|| caret::bar(px(16.0), theme.ely.fg, caret_visible)),
                    )
                } else {
                    caret::field_value(text!(display_text))
                }
                .id("settings-text-field-text")
                .debug_selector(|| "settings-text-field-text".to_owned()),
            )
            // The field's insertion caret: end-of-text, since these compact
            // single-line fields always append. Drawn only while focused,
            // and after a value; an empty field carries it at the hint's
            // start above.
            .when(is_focused && !is_empty, |this| {
                this.child(caret::bar(px(16.0), theme.ely.fg, caret_visible))
            })
    }

    /// A caption line under a cookie-section row, the same footnote tone
    /// `controls::row` uses for descriptions.
    fn opencode_caption(
        id: &'static str,
        caption: &'static str,
        theme: Theme,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .px(px(spacing::MD))
            .pb(px(spacing::XS))
            .text_size(theme.typography.footnote)
            .text_color(theme.ely.fg_muted)
            .child(selectable_text(caption))
    }

    /// The OpenCode Go card's session-cookie and workspace-override rows
    /// (F-SET-12), between the usage controls and the Accounts subsection.
    fn opencode_cookie_section(
        &self,
        mut card: gpui::Div,
        entity: Entity<Self>,
        theme: Theme,
        window: &Window,
    ) -> gpui::Div {
        let cookie_text = self.opencode_cookie_input.clone();
        let cookie_is_empty = cookie_text.is_empty();
        // The cookie renders as mask dots only — the real value is never
        // drawn, matching the macOS SecureField.
        let masked = "•".repeat(cookie_text.chars().count());
        let cookie_field = Self::opencode_text_field(
            "provider-opencode-cookie-field",
            masked,
            "Session cookie",
            cookie_is_empty,
            self.opencode_cookie_focus.clone(),
            self.opencode_cookie_focus.is_focused(window),
            self.field_caret_visible,
            theme,
            |this, window, cx| this.opencode_cookie_focus.focus(window, cx),
            |this, event, window, cx| this.on_opencode_cookie_key(event, window, cx),
            entity.clone(),
        );

        // Save is inert while the trimmed input is empty — the same
        // muted "not wired" rendering every unwirable control here uses,
        // and the macOS Save button's own disabled condition.
        let save_entity = entity.clone();
        let save_handler = if cookie_text.trim().is_empty() {
            None
        } else {
            Some(move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                save_entity.update(cx, |this, cx| this.save_opencode_cookie(cx));
            })
        };
        let clear_cookie_entity = entity.clone();

        card = card
            .child(
                div()
                    .w_full()
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(cookie_field)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(controls::button_maybe(
                                "save-opencode-cookie",
                                "Save",
                                theme,
                                save_handler,
                            ))
                            .child(controls::button(
                                "clear-opencode-cookie",
                                "Clear",
                                theme,
                                move |_, _, cx| {
                                    clear_cookie_entity
                                        .update(cx, |this, cx| this.clear_opencode_cookie(cx));
                                },
                            )),
                    ),
            )
            .child(Self::opencode_caption(
                "provider-opencode-cookie-caption",
                "Paste either the raw token value (e.g. Fe26.2**…) or the full cookie \
                 header (e.g. auth=Fe26.2**…). Find it in your browser's DevTools → \
                 Network → any opencode.ai request → Cookie header.",
                theme,
            ));
        if let Some(error) = self.opencode_cookie_error.clone() {
            card = card.child(
                div()
                    .id("provider-opencode-cookie-error")
                    .debug_selector(|| "provider-opencode-cookie-error".to_string())
                    .px(px(spacing::MD))
                    .py(px(spacing::XS))
                    .text_size(theme.typography.footnote)
                    .text_color(theme.ely.danger)
                    .child(selectable_text(error)),
            );
        }
        card = card.child(controls::separator(theme));

        let override_text = self.opencode_workspace_id_override.clone();
        let override_is_empty = override_text.is_empty();
        let override_field = Self::opencode_text_field(
            "provider-opencode-workspace-override",
            override_text.clone(),
            "Workspace ID override",
            override_is_empty,
            self.opencode_override_focus.clone(),
            self.opencode_override_focus.is_focused(window),
            self.field_caret_visible,
            theme,
            |this, window, cx| this.opencode_override_focus.focus(window, cx),
            |this, event, window, cx| this.on_opencode_override_key(event, window, cx),
            entity.clone(),
        );
        let clear_override_entity = entity;
        let clear_override_handler = if override_is_empty {
            None
        } else {
            Some(move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                clear_override_entity.update(cx, |this, cx| this.clear_opencode_override(cx));
            })
        };
        card.child(
            div()
                .w_full()
                .px(px(spacing::MD))
                .py(px(spacing::SM))
                .flex()
                .items_center()
                .justify_between()
                .child(override_field)
                .child(controls::button_maybe(
                    "clear-opencode-workspace-override",
                    "Clear",
                    theme,
                    clear_override_handler,
                )),
        )
        .child(Self::opencode_caption(
            "provider-opencode-workspace-caption",
            "Find this in the URL after logging into opencode.ai \
             (e.g. opencode.ai/workspace/wrk_…/go).",
            theme,
        ))
        .child(controls::separator(theme))
    }

    /// The Ollama Cloud card's cookie rows (F-SET-13): the OpenCode Go
    /// section's masked-field/Save/Clear shape, minus the workspace
    /// override the Ollama fetch has no equivalent of.
    fn ollama_cookie_section(
        &self,
        mut card: gpui::Div,
        entity: Entity<Self>,
        theme: Theme,
        window: &Window,
    ) -> gpui::Div {
        let cookie_text = self.ollama_cookie_input.clone();
        let cookie_is_empty = cookie_text.is_empty();
        // Mask dots only — the real value is never drawn, matching the
        // macOS SecureField.
        let masked = "•".repeat(cookie_text.chars().count());
        let cookie_field = Self::opencode_text_field(
            "provider-ollama-cookie-field",
            masked,
            "Session cookie",
            cookie_is_empty,
            self.ollama_cookie_focus.clone(),
            self.ollama_cookie_focus.is_focused(window),
            self.field_caret_visible,
            theme,
            |this, window, cx| this.ollama_cookie_focus.focus(window, cx),
            |this, event, window, cx| this.on_ollama_cookie_key(event, window, cx),
            entity.clone(),
        );

        // Save is inert while the trimmed input is empty — the muted
        // "not wired" rendering, and the macOS Save's disabled condition.
        let save_entity = entity.clone();
        let save_handler = if cookie_text.trim().is_empty() {
            None
        } else {
            Some(move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                save_entity.update(cx, |this, cx| this.save_ollama_cookie(cx));
            })
        };
        let clear_cookie_entity = entity;

        card = card
            .child(
                div()
                    .w_full()
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(cookie_field)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(controls::button_maybe(
                                "save-ollama-cookie",
                                "Save",
                                theme,
                                save_handler,
                            ))
                            .child(controls::button(
                                "clear-ollama-cookie",
                                "Clear",
                                theme,
                                move |_, _, cx| {
                                    clear_cookie_entity
                                        .update(cx, |this, cx| this.clear_ollama_cookie(cx));
                                },
                            )),
                    ),
            )
            .child(Self::opencode_caption(
                "provider-ollama-cookie-caption",
                "Paste the raw token value or the full cookie header from \
                 ollama.com. Find it in your browser's DevTools → Network → \
                 any ollama.com request → Cookie header.",
                theme,
            ));
        if let Some(error) = self.ollama_cookie_error.clone() {
            card = card.child(
                div()
                    .id("provider-ollama-cookie-error")
                    .debug_selector(|| "provider-ollama-cookie-error".to_string())
                    .px(px(spacing::MD))
                    .py(px(spacing::XS))
                    .text_size(theme.typography.footnote)
                    .text_color(theme.ely.danger)
                    .child(selectable_text(error)),
            );
        }
        card.child(controls::separator(theme))
    }

    fn render_ai_providers(
        &self,
        theme: Theme,
        entity: Entity<Self>,
        window: &Window,
    ) -> gpui::Div {
        let accounts = self.provider_accounts.clone();
        let claude_mark = Icon::ClaudeAccount
            .agent_mark_color(theme.ely.fg)
            .unwrap_or_else(|| theme.ely.fg);
        let monochrome_mark = theme.ely.fg;
        let cards = [
            ProviderCardView::new(
                ProviderKind::Claude,
                "Claude Code",
                claude_mark,
                accounts.claude,
            ),
            ProviderCardView::new(
                ProviderKind::Codex,
                "Codex",
                monochrome_mark,
                accounts.codex,
            ),
            ProviderCardView::new(
                ProviderKind::OpenCodeGo,
                "OpenCode Go",
                monochrome_mark,
                accounts.opencode_go,
            ),
            // F-SET-13: the fourth reference card. No Ollama brand mark
            // exists in the vendored catalog — the globe is a declared
            // stand-in, not a silent leftover.
            ProviderCardView::new(
                ProviderKind::OllamaCloud,
                "Ollama Cloud",
                theme.ely.fg_muted,
                accounts.ollama_cloud,
            ),
        ];
        let mut page = div()
            .w(px(CONTENT_WIDTH))
            .pt(px(DETAIL_TOP_PADDING))
            .pb(px(DETAIL_BOTTOM_PADDING));
        for card in cards {
            page = page.child(settings_section(
                card.title,
                self.render_provider_card(card, entity.clone(), theme, window),
                theme,
            ));
        }
        page
    }

    /// Resolves one adapter row's source from the last applied sweep.
    /// Rows without a known source resolve honestly to NotInRegistry.
    fn launch_source_for_row(&self, id: &str) -> sirio_registry::LaunchSource {
        self.launch_sources
            .iter()
            .find(|(agent_id, _)| agent_id == id)
            .map(|(_, source)| source.clone())
            .unwrap_or_else(|| {
                sirio_registry::LaunchSource::Unavailable(
                    sirio_registry::UnavailableReason::NotInRegistry,
                )
            })
    }

    /// The summarizer agent trigger (F-SET-05): a button showing the
    /// current choice. The menu itself is rendered at the surface level
    /// (see [`Settings::render_summarizer_menu`]) — a card's `overflow_hidden`
    /// would clip its hitboxes, making the options unclickable. The menu is
    /// disabled — drawn muted, unopenable — while auto-naming is off, per
    /// the row's VERIFY clause; the choice itself persists through the
    /// snapshot contract like every other control here.
    fn render_summarizer_trigger(&self, theme: Theme, entity: Entity<Self>) -> impl IntoElement {
        let enabled = self.summarizer_picker_enabled();
        let selected = self.summarizer_agent;
        let toggle_entity = entity.clone();
        div()
            .id("general-summarizer")
            .debug_selector(|| "general-summarizer".into())
            .h(px(28.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded(theme.radii.control)
            .text_size(theme.typography.callout)
            .text_color(if enabled {
                theme.ely.fg
            } else {
                theme.ely.fg_subtle
            })
            .bg(theme.ely.surface)
            .when(enabled, |this| {
                this.hover(|style| style.bg(theme.ely.hover))
            })
            .on_click(move |_, window, cx| {
                toggle_entity.update(cx, |this, cx| this.toggle_summarizer_picker(window, cx));
            })
            .child(text!(selected.title()))
            .child(
                IconElement::new(Icon::ChevronDown, IconSize::XSmall).text_color(if enabled {
                    theme.ely.fg
                } else {
                    theme.ely.border
                }),
            )
    }

    /// The summarizer picker menu, rendered at the settings surface root —
    /// outside any card, so no `overflow_hidden` clips its hitboxes. It
    /// floats bottom-right of the surface, the same anchoring the chat
    /// model picker uses (a real anchor under the trigger needs layout
    /// information GPUI does not expose at render time).
    fn render_summarizer_menu(
        &self,
        theme: Theme,
        entity: Entity<Self>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.summarizer_agent;
        let mut menu = div()
            .id("summarizer-popover")
            .debug_selector(|| "summarizer-popover".into())
            .key_context("SettingsSummarizerPopover")
            .track_focus(&self.summarizer_focus)
            .on_action(cx.listener(|this, _: &CloseSummarizerPicker, _, cx| {
                this.close_summarizer_picker(cx);
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_summarizer_picker(cx)))
            .absolute()
            .right(px(24.0))
            .bottom(px(24.0))
            .w(px(200.0))
            .p(px(4.0))
            .rounded(theme.radii.user_pill)
            .border_1()
            .border_color(theme.ely.border)
            .bg(theme.sirio.floating_surface)
            .shadow_lg();
        for choice in SummarizerChoice::ALL {
            let is_selected = choice == selected;
            let choice_entity = entity.clone();
            menu = menu.child(
                div()
                    .id(format!("summarizer-option-{}", choice.id()))
                    .debug_selector(move || format!("summarizer-option-{}", choice.id()))
                    .h(px(28.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(theme.radii.control)
                    .text_size(theme.typography.callout)
                    .text_color(if is_selected { theme.ely.fg } else { theme.ely.fg })
                    .when(is_selected, |this| this.bg(theme.ely.active))
                    .hover(|style| style.bg(theme.ely.hover))
                    .on_click(move |_, _, cx| {
                        choice_entity.update(cx, |this, cx| {
                            this.set_summarizer_agent(choice, cx);
                        });
                    })
                    .child(text!(choice.title()))
                    .when(is_selected, |this| {
                        this.child(
                            div()
                                .text_size(theme.typography.scaled(12.0))
                                .text_color(theme.ely.fg)
                                .child(text!("✓")),
                        )
                    }),
            );
        }
        menu
    }

    fn update_channel(&self) -> &str {
        let state_channel = self.update_state.channel.trim();
        if state_channel.is_empty() {
            self.channel.trim()
        } else {
            state_channel
        }
    }

    fn update_status_text(&self) -> Option<String> {
        if !self.update_state.enabled {
            return Some("Updates are off".into());
        }
        match &self.update_state.status {
            UpdateStatus::Disabled => Some("Updates are off".into()),
            UpdateStatus::NotDue => self
                .update_state
                .last_checked
                .as_ref()
                .map(|stamp| format!("Checked {stamp}")),
            UpdateStatus::Checking => Some("Checking for updates…".into()),
            UpdateStatus::UpToDate => Some(
                self.update_state
                    .last_checked
                    .as_ref()
                    .map_or_else(|| "Up to date".into(), |stamp| format!("Checked {stamp}")),
            ),
            UpdateStatus::Available { version, .. } => {
                Some(self.update_state.last_checked.as_ref().map_or_else(
                    || format!("Update available: {version}"),
                    |stamp| format!("Checked {stamp} · update available: {version}"),
                ))
            }
            UpdateStatus::Ready { version, .. } => {
                Some(self.update_state.last_checked.as_ref().map_or_else(
                    || format!("Update ready: {version}"),
                    |stamp| format!("Checked {stamp} · update ready: {version}"),
                ))
            }
            UpdateStatus::Downloading { version } => Some(format!("Downloading {version}…")),
            UpdateStatus::Installing { version } => Some(format!("Installing {version}…")),
            UpdateStatus::Installed { version } => {
                Some(format!("{version} installed — restart to use it"))
            }
            UpdateStatus::ApplyFailed { message, .. } => {
                if message.trim().is_empty() {
                    Some("Update failed".into())
                } else {
                    Some(format!("Update failed: {message}"))
                }
            }
            UpdateStatus::Failed { message } => {
                let mut text = "Could not check for updates".to_string();
                if let Some(stamp) = &self.update_state.last_checked {
                    text.push_str(" · ");
                    text.push_str(stamp);
                }
                if !message.trim().is_empty() {
                    text.push_str(": ");
                    text.push_str(message);
                }
                Some(text)
            }
        }
    }

    fn update_action_label() -> &'static str {
        if cfg!(target_os = "windows") {
            "Update and restart Sirio"
        } else {
            "Update and keep working"
        }
    }

    fn render_general(&self, theme: Theme, entity: Entity<Self>, window: &Window) -> gpui::Div {
        let resume_entity = entity.clone();
        let auto_entity = entity.clone();
        let history_entity = entity.clone();
        let mounted_entity = entity.clone();
        let socket_entity = entity.clone();
        let updates_entity = entity.clone();
        let resume = controls::toggle(
            "general-resume-sessions",
            self.resume_agent_sessions,
            theme,
            move |_, _, cx| {
                resume_entity.update(cx, |this, cx| {
                    this.set_resume_agent_sessions(!this.resume_agent_sessions, cx);
                });
            },
        );
        let auto = controls::toggle(
            "general-auto-naming",
            self.auto_naming,
            theme,
            move |_, _, cx| {
                auto_entity.update(cx, |this, cx| this.set_auto_naming(!this.auto_naming, cx));
            },
        );
        let history = controls::toggle(
            "general-chat-history",
            self.limit_chat_history,
            theme,
            move |_, _, cx| {
                history_entity.update(cx, |this, cx| {
                    this.set_limit_chat_history(!this.limit_chat_history, cx);
                });
            },
        );
        let mounted = controls::toggle(
            "general-mounted-worktrees",
            self.limit_mounted_worktrees,
            theme,
            move |_, _, cx| {
                mounted_entity.update(cx, |this, cx| {
                    this.set_limit_mounted_worktrees(!this.limit_mounted_worktrees, cx);
                });
            },
        );
        let socket = controls::toggle(
            "general-control-socket",
            self.control_socket_enabled,
            theme,
            move |_, _, cx| {
                socket_entity.update(cx, |this, cx| {
                    this.set_control_socket_enabled(!this.control_socket_enabled, cx);
                });
            },
        );
        let updates_enabled = controls::toggle(
            "general-updates-enabled",
            self.update_state.enabled,
            theme,
            move |_, _, cx| {
                updates_entity.update(cx, |this, cx| {
                    this.set_updates_enabled(!this.update_state.enabled, cx);
                });
            },
        );
        // The About card states the version and the last check result. The
        // updater itself is host-owned; this surface only displays its facts.
        let mut about = controls::card(theme)
            .child(controls::row(
                "Version",
                None,
                div()
                    .debug_selector(|| "settings-version".into())
                    .text_size(theme.typography.callout)
                    .text_color(theme.ely.fg_muted)
                    .child(selectable_text(self.version.clone())),
                theme,
            ))
            .child(controls::row(
                "Channel",
                None,
                div()
                    .debug_selector(|| "settings-channel".into())
                    .text_size(theme.typography.callout)
                    .text_color(theme.ely.fg_muted)
                    .child(selectable_text(self.channel.clone())),
                theme,
            ));
        if let Some(status) = self.update_status_text() {
            about = about.child(controls::row(
                "Update status",
                None,
                div()
                    .debug_selector(|| "settings-update-last-checked".into())
                    .text_size(theme.typography.callout)
                    .text_color(theme.ely.fg_muted)
                    .child(
                        div()
                            .debug_selector(|| "settings-update-status".into())
                            .child(selectable_text(status)),
                    ),
                theme,
            ));
        }

        let agents = controls::card(theme).child(controls::row(
            "Resume agent sessions on launch",
            Some(
                "Relaunch supported agents with their previous conversation after Sirio restarts."
                    .into(),
            ),
            resume,
            theme,
        ));
        let automation = controls::card(theme)
            .child(controls::row(
                "Auto-rename tabs and agents",
                Some(
                    "Names each session after your first prompt, then shortens it with the selected agent."
                        .into(),
                ),
                auto,
                theme,
            ))
            .child(controls::separator(theme))
            .child(controls::row(
                "Summarizer agent",
                Some("Falls back to the session's own agent when it fails.".into()),
                self.render_summarizer_trigger(theme, entity.clone()),
                theme,
            ));
        let history_card = controls::card(theme)
            .child(controls::row(
                "Limit stored chats",
                Some("Keeps only the most recent conversations per worktree.".into()),
                history,
                theme,
            ))
            .child(controls::separator(theme));
        let history_stepper_entity = entity.clone();
        let history_stepper = controls::stepper(
            "general-chat-retention",
            self.chat_retention,
            "",
            theme,
            move |value, cx| {
                history_stepper_entity.update(cx, |this, cx| this.set_chat_retention(value, cx));
            },
        );
        let history_card = history_card.child(controls::row(
            "Keep chats per worktree",
            None,
            history_stepper,
            theme,
        ));
        let mounted_stepper_entity = entity.clone();
        let mounted_stepper = controls::stepper(
            "general-mounted-count",
            self.mounted_worktrees,
            "",
            theme,
            move |value, cx| {
                mounted_stepper_entity.update(cx, |this, cx| this.set_mounted_worktrees(value, cx));
            },
        );
        let performance = controls::card(theme)
            .child(controls::row(
                "Limit mounted worktrees",
                Some("Frees terminal RAM by unmounting idle worktrees beyond this count.".into()),
                mounted,
                theme,
            ))
            .child(controls::separator(theme))
            .child(controls::row("Keep mounted", None, mounted_stepper, theme));
        // The socket row must display the *resolved* path (the one the live
        // socket listens on), not a template — a user needs to find the
        // socket to talk to it. The host routes it through the snapshot.
        #[cfg(windows)]
        let socket_kind = "Named pipe";
        #[cfg(not(windows))]
        let socket_kind = "Socket path";
        let socket_label = div()
            .flex()
            .flex_col()
            .justify_center()
            .flex_1()
            .text_size(theme.typography.headline)
            .text_color(theme.ely.fg)
            .child(selectable_text("Control socket").id("settings-control-socket-title"))
            .child(
                div()
                    .debug_selector(|| "settings-control-socket-path".into())
                    .mt(px(2.0))
                    .text_size(theme.typography.footnote)
                    .text_color(theme.ely.fg_muted)
                    .child(selectable_text(format!("{socket_kind}: {}", self.socket_path))),
            );
        // The host's diagnostic line (spec §7) sits under its title, like the
        // socket path above: a "not available" line carries the paths it
        // looked in, and only the label column wraps — as a row's control it
        // would squeeze the title to nothing and run past the card.
        let host_label = div()
            .flex()
            .flex_col()
            .justify_center()
            .flex_1()
            .text_size(theme.typography.headline)
            .text_color(theme.ely.fg)
            .child(selectable_text("Host").id("settings-host-title"))
            .child(
                div()
                    .debug_selector(|| "settings-host-status".into())
                    .mt(px(2.0))
                    .text_size(theme.typography.footnote)
                    .text_color(theme.ely.fg_muted)
                    .child(
                        selectable_text(
                            self.host_status
                                .clone()
                                .unwrap_or_else(|| "Starting…".into()),
                        )
                        .id("settings-host-status-text"),
                    ),
            );
        // The sirioctl card is the CLI's status: where the copy is and whether
        // the PATH reaches it are the host's report, shown only once it has
        // made one. "Copy install command" is not offered: no install mechanism
        // exists on this platform (F-CTRL-CLI-02 is its own absent row), so
        // there is no real command to copy — a button that copied a made-up one
        // would lie (P58, F-SET-08).
        let cli_rows = self
            .cli_status
            .as_ref()
            .map(|status| self.cli_card_rows(status, entity.clone(), theme));
        let control = controls::card(theme)
            .child(
                controls::row_view(socket_label, socket, theme)
                    .id("settings-control-socket-row")
                    .debug_selector(|| "settings-control-socket-row".into()),
            )
            .child(controls::separator(theme))
            .when_some(cli_rows, |card, rows| {
                card.child(rows).child(controls::separator(theme))
            })
            .child(controls::row_view(
                host_label,
                {
                    let end_all_entity = entity.clone();
                    let host_live = self
                        .host_status
                        .as_ref()
                        .is_some_and(|line| line.starts_with("Live"));
                    controls::button_maybe(
                        "settings-host-end-all",
                        "End All Terminal Sessions",
                        theme,
                        host_live.then(|| {
                            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                                end_all_entity.update(cx, |_, cx| {
                                    cx.emit(SettingsEvent::EndAllSessions)
                                });
                            }
                        }),
                    )
                },
                theme,
            ));
        // F-SET-09: this button's job is only to hand the click to whoever the
        // host wires as `on_install_skill`, which writes the user-level copies.
        // Disabled while that job runs, like Install in PATH.
        let install_skill_entity = entity.clone();
        let install_skill_handler = (self.on_install_skill.is_some()
            && !self.skill_install_launched)
            .then(|| {
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                    install_skill_entity
                        .update(cx, |settings, cx| settings.install_skill_clicked(cx));
                }
            });
        let mut skill = controls::card(theme).child(controls::action_row(
            controls::button_maybe(
                "general-install-skill",
                "Install Skill",
                theme,
                install_skill_handler,
            ),
            theme,
        ));
        // F-SET-09: a visible trace that the click reached the host, then the
        // host's per-location outcome in place of it.
        if let Some(report) = &self.skill_install_report {
            skill = skill.child(install_report_lines(
                "general-install-skill-report",
                report,
                theme,
            ));
        } else if self.skill_install_launched {
            skill = skill.child(
                div()
                    .id("general-install-skill-status")
                    .debug_selector(|| "general-install-skill-status".into())
                    .px(px(spacing::MD))
                    .py(px(spacing::XS))
                    .text_size(theme.typography.footnote)
                    .text_color(theme.ely.fg_muted)
                    .child(selectable_text(
                        "Installing… writing Sirio's skill for each agent.",
                    )),
            );
        }

        // Install Hooks: Install Skill's sibling for the sirioctl lifecycle
        // hooks. The host owns the home directory — this crate never touches
        // it — so the click only reaches `on_install_hooks`; the host writes
        // each agent's user-global config and answers through
        // `set_hooks_install_report`.
        let install_hooks_entity = entity.clone();
        let install_hooks_handler = self.on_install_hooks.clone().map(|_| {
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                install_hooks_entity.update(cx, |settings, cx| settings.install_hooks_clicked(cx));
            }
        });
        let mut hooks = controls::card(theme)
            .child(controls::action_row(
                controls::button_maybe(
                    "general-install-hooks",
                    "Install Hooks",
                    theme,
                    install_hooks_handler,
                ),
                theme,
            ))
            .child(
                div()
                    .id("general-install-hooks-caption")
                    .px(px(spacing::MD))
                    .py(px(spacing::XS))
                    .text_size(theme.typography.footnote)
                    .text_color(theme.ely.fg_muted)
                    .child(selectable_text(
                        "Adds Sirio's sirioctl lifecycle hooks to each agent's user-level config, \
                         for agents you start yourself inside a Sirio terminal.",
                    )),
            );
        if let Some(report) = &self.hooks_install_report {
            hooks = hooks.child(install_report_lines(
                "general-install-hooks-report",
                report,
                theme,
            ));
        } else if self.hooks_install_launched {
            hooks = hooks.child(
                div()
                    .id("general-install-hooks-status")
                    .debug_selector(|| "general-install-hooks-status".into())
                    .px(px(spacing::MD))
                    .py(px(spacing::XS))
                    .text_size(theme.typography.footnote)
                    .text_color(theme.ely.fg_muted)
                    .child(selectable_text(
                        "Installing… writing each agent's user-level hook config.",
                    )),
            );
        }

        let apply_update_handler = self
            .on_apply_update
            .clone()
            .map(|callback| move |_: &gpui::ClickEvent, _: &mut Window, _: &mut App| callback());
        let mut updates = controls::card(theme).child(controls::row(
            "Automatic updates",
            Some("Check for and download updates in the background.".into()),
            updates_enabled,
            theme,
        ));
        if self.update_state.enabled {
            match &self.update_state.status {
                UpdateStatus::Available { version, notes }
                | UpdateStatus::Ready { version, notes } => {
                    let update_label =
                        if matches!(&self.update_state.status, UpdateStatus::Ready { .. }) {
                            "Ready to install"
                        } else {
                            "Available version"
                        };
                    updates = updates
                        .child(controls::separator(theme))
                        .child(controls::row(
                            update_label,
                            None,
                            div()
                                .debug_selector(|| "settings-update-version".into())
                                .text_size(theme.typography.callout)
                                .text_color(theme.ely.fg_muted)
                                .child(selectable_text(version.clone())),
                            theme,
                        ));
                    if self.update_channel().eq_ignore_ascii_case("nightly") {
                        updates = updates.child(
                            div()
                                .id("settings-update-notes")
                                .debug_selector(|| "settings-update-notes".into())
                                .px(px(spacing::MD))
                                .py(px(spacing::SM))
                                .text_size(theme.typography.footnote)
                                .text_color(theme.ely.fg_muted)
                                .child(selectable_text("Nightly builds track main")),
                        );
                    } else if !notes.trim().is_empty() {
                        updates = updates.child(
                            div()
                                .id("settings-update-notes")
                                .debug_selector(|| "settings-update-notes".into())
                                .px(px(spacing::MD))
                                .py(px(spacing::SM))
                                .text_size(theme.typography.footnote)
                                .text_color(theme.ely.fg_muted)
                                .child(selectable_text(notes.clone())),
                        );
                    }
                    updates = updates.child(controls::action_row(
                        controls::button_maybe(
                            "general-apply-update",
                            Self::update_action_label(),
                            theme,
                            apply_update_handler,
                        ),
                        theme,
                    ));
                }
                UpdateStatus::Disabled
                | UpdateStatus::NotDue
                | UpdateStatus::Checking
                | UpdateStatus::UpToDate
                | UpdateStatus::Failed { .. }
                | UpdateStatus::Downloading { .. }
                | UpdateStatus::Installing { .. }
                | UpdateStatus::Installed { .. }
                | UpdateStatus::ApplyFailed { .. } => {}
            }
        }

        let plantuml_status = match &self.plantuml_path {
            Some(path) => format!("`plantuml` found at {}", path.display()),
            None => "`plantuml` is not on PATH".to_string(),
        };
        let server_text = self.plantuml_server.clone();
        let server_is_empty = server_text.is_empty();
        let server_field = Self::opencode_text_field(
            "settings-plantuml-server",
            server_text,
            "PlantUML server URL",
            server_is_empty,
            self.plantuml_server_focus.clone(),
            self.plantuml_server_focus.is_focused(window),
            self.field_caret_visible,
            theme,
            |this, window, cx| this.plantuml_server_focus.focus(window, cx),
            |this, event, window, cx| this.on_plantuml_server_key(event, window, cx),
            entity.clone(),
        );
        let clear_server_entity = entity.clone();
        let clear_server_handler = if server_is_empty {
            None
        } else {
            Some(move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                clear_server_entity.update(cx, |this, cx| this.clear_plantuml_server(cx));
            })
        };
        let markdown_preview = controls::card(theme)
            .child(controls::row(
                "Local PlantUML",
                None,
                div()
                    .debug_selector(|| "settings-plantuml-status".into())
                    .text_size(theme.typography.footnote)
                    .text_color(theme.ely.fg_muted)
                    .child(selectable_text(plantuml_status)),
                theme,
            ))
            .child(controls::separator(theme))
            .child(
                div()
                    .w_full()
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(server_field)
                    .child(controls::button_maybe(
                        "clear-plantuml-server",
                        "Clear",
                        theme,
                        clear_server_handler,
                    )),
            )
            .child(Self::opencode_caption(
                "settings-plantuml-server-caption",
                "When `plantuml` is not installed, diagram source is sent to this server.",
                theme,
            ));

        div()
            .w(px(CONTENT_WIDTH))
            .pt(px(DETAIL_TOP_PADDING))
            .pb(px(DETAIL_BOTTOM_PADDING))
            .child(settings_section("About", about, theme))
            .child(settings_section("Updates", updates, theme))
            .child(settings_section("Agents", agents, theme))
            .child(settings_section("Automation", automation, theme))
            .child(settings_section("Chat history", history_card, theme))
            .child(settings_section("Performance", performance, theme))
            .child(settings_section("Markdown preview", markdown_preview, theme))
            .child(settings_section("sirioctl", control, theme))
            .child(settings_section("Agent Skill", skill, theme))
            .child(settings_section("Agent Hooks", hooks, theme))
    }

    /// One permission: what it is, what macOS says, and the one thing to do
    /// about it. Built on every platform so every platform compiles it; only
    /// macOS puts it on screen.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn render_permission_row(
        &self,
        kind: PermissionKind,
        theme: Theme,
        entity: Entity<Self>,
    ) -> impl IntoElement {
        let slug = kind.slug();
        let status = self.permission_statuses.get(&kind).copied();
        let asking = self.permission_requests.contains(&kind);
        let label = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .text_size(theme.typography.headline)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.ely.fg)
                    .child(
                        selectable_text(kind.title())
                            .id(format!("settings-permission-title-{slug}")),
                    ),
            )
            .child(
                div()
                    .text_size(theme.typography.footnote)
                    .text_color(theme.ely.fg_muted)
                    .child(
                        selectable_text(kind.detail())
                            .id(format!("settings-permission-description-{slug}")),
                    ),
            );

        // The bead and the quiet word the Language Servers rows carry for
        // theirs, rather than a filled capital-letter pill no other screen
        // uses. Colour is kept for the two answers macOS gave; everything
        // short of an answer stays neutral.
        let (tone, word) = match (asking, status) {
            (true, _) => (theme.ely.fg_subtle, "asking…"),
            (false, Some(PermissionStatus::Granted)) => {
                (theme.ely.success, PermissionStatus::Granted.label())
            }
            (false, Some(PermissionStatus::Denied)) => {
                (theme.ely.danger, PermissionStatus::Denied.label())
            }
            (false, Some(other)) => (theme.ely.fg_subtle, other.label()),
            (false, None) => (theme.ely.fg_subtle, "checking…"),
        };
        let status_view = div()
            .id(format!("settings-permission-status-{slug}"))
            .debug_selector(move || format!("settings-permission-status-{slug}"))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(status_dot(tone))
            .child(
                div()
                    .text_size(theme.typography.scaled(12.0))
                    .text_color(theme.ely.fg_muted)
                    .child(selectable_text(word).id(format!("settings-permission-state-{slug}"))),
            );

        let mut tail = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(status_view);
        if !asking {
            let action = sirio_privacy::action_for(
                kind,
                status.unwrap_or(PermissionStatus::CheckManually),
            );
            tail = tail.child(controls::button(
                permission_button_id(kind),
                action.label(),
                theme,
                move |_, _, cx| match action {
                    PermissionAction::OpenSettings => cx.open_url(kind.settings_url()),
                    PermissionAction::Request | PermissionAction::TriggerPrompt => {
                        entity.update(cx, |settings, cx| settings.request_permission(kind, cx));
                    }
                },
            ));
        }
        controls::row_view(label, tail, theme).id(format!("settings-permission-row-{slug}"))
    }

    fn render_browser_grants(&self, theme: Theme, entity: Entity<Self>) -> gpui::Div {
        let origins = self.browser_origins.iter().cloned().collect::<Vec<_>>();
        let revoke_all_entity = entity.clone();
        let revoke_all = div()
            .id("settings-revoke-all-browser-origins")
            .debug_selector(|| "settings-revoke-all-browser-origins".into())
            .px(px(spacing::MD))
            .py(px(spacing::XS))
            .rounded(theme.radii.control)
            .text_size(theme.typography.callout)
            .text_color(if origins.is_empty() {
                theme.ely.fg_subtle
            } else {
                theme.ely.fg
            })
            .bg(theme.ely.surface)
            .child(text!("Revoke all"));
        let revoke_all = revoke_all.when(!origins.is_empty(), move |this| {
            this.hover(|style| style.bg(theme.ely.hover))
                .on_click(move |_, _, cx| {
                    revoke_all_entity
                        .update(cx, |settings, cx| settings.revoke_all_browser_origins(cx));
                })
        });

        let mut card = controls::card(theme).child(controls::row(
            "Granted browser origins",
            Some("Origins allowed by the browser agent permission prompt.".into()),
            revoke_all,
            theme,
        ));
        if origins.is_empty() {
            return card.child(
                div()
                    .id("settings-browser-grants-empty")
                    .debug_selector(|| "settings-browser-grants-empty".into())
                    .min_h(px(44.0))
                    .w_full()
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .flex()
                    .items_center()
                    .text_size(theme.typography.callout)
                    .text_color(theme.ely.fg_muted)
                    .child(selectable_text("No browser origins have been granted.")),
            );
        }

        for (index, origin) in origins.into_iter().enumerate() {
            let origin_entity = entity.clone();
            if index > 0 {
                card = card.child(controls::separator(theme));
            }
            let display_origin = origin.clone();
            let revoke = div()
                .id(format!("settings-revoke-browser-origin-{index}"))
                .debug_selector(move || format!("settings-revoke-browser-origin-{index}"))
                .px(px(spacing::MD))
                .py(px(spacing::XS))
                .rounded(theme.radii.control)
                .text_size(theme.typography.callout)
                .text_color(theme.ely.fg)
                .bg(theme.ely.surface)
                .hover(|style| style.bg(theme.ely.hover))
                .on_click(move |_, _, cx| {
                    origin_entity.update(cx, |settings, cx| {
                        settings.revoke_browser_origin(origin.clone(), cx)
                    });
                })
                .child(text!("Revoke"));
            card = card.child(
                div()
                    .id(format!("settings-browser-grant-{index}"))
                    .debug_selector(move || format!("settings-browser-grant-{index}"))
                    .min_h(px(44.0))
                    .w_full()
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .text_size(theme.typography.callout)
                            .text_color(theme.ely.fg)
                            .child(
                                selectable_text(display_origin)
                                    .id(("settings-browser-origin", index)),
                            ),
                    )
                    .child(revoke),
            );
        }
        card
    }

    fn render_permissions(&self, theme: Theme, entity: Entity<Self>) -> gpui::Div {
        #[allow(unused_mut)]
        let mut surface = div()
            .w(px(CONTENT_WIDTH))
            .pt(px(DETAIL_TOP_PADDING))
            .pb(px(DETAIL_BOTTOM_PADDING));
        #[cfg(target_os = "macos")]
        {
            surface = surface.child(self.render_macos_permissions(theme, entity.clone()));
        }
        surface.child(settings_section(
            "Browser origin grants",
            self.render_browser_grants(theme, entity),
            theme,
        ))
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn render_macos_permissions(&self, theme: Theme, entity: Entity<Self>) -> gpui::Div {
        let mut rows = controls::card(theme);
        for (index, kind) in PermissionKind::ALL.into_iter().enumerate() {
            if index > 0 {
                rows = rows.child(controls::separator(theme));
            }
            rows = rows.child(self.render_permission_row(kind, theme, entity.clone()));
        }
        div()
            .child(controls::card(theme).child(controls::row(
                "Terminal tools inherit Sirio's macOS privacy envelope.",
                Some("Use these controls when a CLI or agent in a pane needs macOS privacy access. Sirio does not ask at startup.".into()),
                controls::button("refresh-permissions", "Refresh", theme, move |_, _, cx| {
                    entity.update(cx, |_, cx| cx.emit(SettingsEvent::RefreshPermissions));
                }),
                theme,
            )))
            .child(
                div()
                    .mt(px(8.0))
                    .child(settings_section("macOS Permissions", rows, theme)),
            )
    }
}

/// `controls::button` takes a `&'static` id, so each row's is spelled out.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn permission_button_id(kind: PermissionKind) -> &'static str {
    match kind {
        PermissionKind::Notifications => "permission-notifications",
        PermissionKind::ScreenRecording => "permission-screen-recording",
        PermissionKind::Accessibility => "permission-accessibility",
        PermissionKind::FullDiskAccess => "permission-full-disk",
        PermissionKind::Automation => "permission-automation",
        PermissionKind::LocalNetwork => "permission-local-network",
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let mode = Theme::get(cx).mode;
        let entity = cx.entity();
        // Every settings text field shares one blink: window focus is
        // unique, so at most one caret is ever visible. The computed bar
        // visibility is stashed for this frame's field builders.
        let field_focused = [
            &self.opencode_cookie_focus,
            &self.ollama_cookie_focus,
            &self.opencode_override_focus,
            &self.plantuml_server_focus,
        ]
        .iter()
        .any(|focus| focus.is_focused(window));
        caret::schedule(
            &mut self.field_blink,
            field_focused,
            Self::flip_field_blink,
            cx,
        );
        self.field_caret_visible = field_focused && self.field_blink.visible();
        // The probed controls are repainted by this frame, or not drawn at all.
        self.probe.font.set(None);
        self.probe.font_size_up.set(None);
        // The detail is built before the sidebar, which borrows `self` for as
        // long as it lives, so the Editor screen can make its fields here.
        let detail = match self.category {
            SettingsCategory::AiProviders => {
                self.render_ai_providers(theme, entity.clone(), window)
            }
            SettingsCategory::Agents => self.render_agents(theme, entity.clone(), window, cx),
            SettingsCategory::LanguageServers => {
                self.render_language_servers(theme, entity.clone())
            }
            SettingsCategory::GitHosting => self.render_git_hosting(theme, entity.clone()),
            SettingsCategory::General => self.render_general(theme, entity.clone(), window),
            SettingsCategory::Permissions => self.render_permissions(theme, entity.clone()),
            SettingsCategory::Appearance => {
                self.render_appearance(theme, mode, entity.clone(), window, cx)
            }
            SettingsCategory::Editor => {
                let fields = self.editor_fields(window, cx);
                self.render_editor(theme, entity.clone(), fields)
            }
        };
        let category_sidebar = self.render_categories(theme, entity.clone());

        let mut surface = div()
            .id("settings-surface")
            .track_focus(&self.surface_focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.ely.bg)
            .child(self.render_header(theme))
            .child(div().h(px(1.0)).w_full().bg(theme.ely.border))
            .child(
                // `min_h(0)` is what lets this row be shorter than what it
                // holds. A column flex item takes its content height as its
                // automatic minimum, so without this the row grew to the
                // full height of the settings page (measured: 1572px inside
                // a 600px window) and every viewport nested in it grew with
                // it — which is why no scroller here could ever have
                // anything to scroll. Same guard `changes-list` carries.
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .flex()
                    .child(category_sidebar)
                    .child(div().w(px(1.0)).h_full().bg(theme.ely.border))
                    .child(
                        // A column, not a row. GPUI derives a scroller's
                        // `content_size` from its children's laid-out bounds,
                        // and a row stretches its child to the viewport's
                        // height — so the page was always exactly as tall as
                        // the viewport, `scroll_max` was zero, and the wheel
                        // moved nothing. Scrolling down a page means the page
                        // must be free to be taller than what shows it:
                        // `flex_col` puts the overflow on the scrolled axis,
                        // `items_center` keeps the 720px column centred the
                        // way `justify_center` used to, and `flex_none` stops
                        // the page being shrunk back to the viewport.
                        div()
                            .id("settings-detail-scroll")
                            .debug_selector(|| "settings-detail-scroll".into())
                            .flex_1()
                            .h_full()
                            .min_h(px(0.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .overflow_y_scroll()
                            .track_scroll(&self.detail_scroll)
                            .child(
                                div()
                                    .id("settings-detail-page")
                                    .debug_selector(|| "settings-detail-page".into())
                                    .flex_none()
                                    .child(detail),
                            ),
                    ),
            );
        // The summarizer menu floats above the whole surface — outside the
        // cards, so no `overflow_hidden` clips its hitboxes.
        surface = surface.when(self.summarizer_popover_open, |surface| {
            surface.child(self.render_summarizer_menu(theme, entity, cx))
        });
        // Take focus on the next frame when something requested it (the
        // host opening the surface, or the picker menu closing). Focus
        // cannot move during render; the deferred focus lands before the
        // next frame's input dispatch.
        if self.surface_focus_pending {
            self.surface_focus_pending = false;
            let focus = self.surface_focus.clone();
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        }
        surface
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_base_colour_has_a_segment_labelled_with_its_own_title() {
        let titles: Vec<&str> = sirio_theme::BaseColor::ALL
            .iter()
            .map(|base| base.title())
            .collect();
        assert_eq!(
            SEGMENTED_BASE_COLOR,
            titles.as_slice(),
            "a base colour without a segment cannot be picked, and a segment's index is its position in ALL"
        );
    }

    use super::*;
    use gpui::{Modifiers, VisualTestContext};
    use sirio_persistence::{EditorCursorShape, EditorLineNumbers};
    use std::cell::{Cell, RefCell};

    #[gpui::test]
    async fn account_login_cancel_and_retry_ignore_old_completion(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let settings = cx.new(Settings::new);
        let refreshes = Rc::new(Cell::new(0));
        let observed = refreshes.clone();
        cx.update(|cx| {
            cx.subscribe(&settings, move |_, event: &SettingsEvent, _| {
                if matches!(event, SettingsEvent::RefreshUsage) {
                    observed.set(observed.get() + 1);
                }
            })
            .detach();
        });
        settings.update(cx, |settings, cx| {
            settings.launch_account_login(ProviderKind::Claude, cx);
            let old = settings.account_login_id;
            settings.launch_account_login(ProviderKind::Codex, cx);
            assert_eq!(settings.account_login_pending, Some(ProviderKind::Claude));
            assert_eq!(
                settings.account_login_id, old,
                "only one login may run at a time"
            );
            settings.cancel_account_login(cx);
            settings.complete_account_login(old, Err("late failure".into()), cx);
            assert_eq!(
                settings.account_action_error.as_ref().unwrap().1,
                "Sign-in canceled"
            );

            settings.launch_account_login(ProviderKind::Claude, cx);
            let current = settings.account_login_id;
            assert_ne!(old, current);
            settings.complete_account_login(old, Ok(()), cx);
            assert!(settings.is_account_login_current(current));
            settings.complete_account_login(current, Err("login failed".into()), cx);
            assert!(!settings.is_account_login_current(current));
            assert_eq!(
                settings.account_action_error.as_ref().unwrap().1,
                "login failed"
            );

            settings.launch_account_login(ProviderKind::Codex, cx);
            settings.complete_account_login(settings.account_login_id, Ok(()), cx);
            assert!(settings.account_login_pending.is_none());
            assert!(settings.account_action_error.is_none());
        });
        cx.run_until_parked();
        assert_eq!(
            refreshes.get(),
            1,
            "only the current successful login refreshes usage"
        );
    }

    #[gpui::test]
    async fn a_newer_account_error_survives_a_stale_dismissal_timer(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let settings = cx.new(Settings::new);
        settings.update(cx, |settings, cx| {
            settings.launch_account_login(ProviderKind::Claude, cx);
            let first = settings.account_login_id;
            settings.complete_account_login(first, Err("first failure".into()), cx);
        });
        cx.run_until_parked();

        cx.executor().advance_clock(ACCOUNT_ERROR_DISMISS / 2);
        cx.run_until_parked();

        settings.update(cx, |settings, cx| {
            settings.launch_account_login(ProviderKind::Codex, cx);
            let second = settings.account_login_id;
            settings.complete_account_login(second, Err("second failure".into()), cx);
        });
        cx.run_until_parked();

        // The stale timer from the first failure fires here; the guard on
        // `account_login_id` must keep it from wiping the second error.
        cx.executor().advance_clock(ACCOUNT_ERROR_DISMISS / 2);
        cx.run_until_parked();
        settings.read_with(cx, |settings, _| {
            assert_eq!(
                settings.account_action_error.as_ref().unwrap().1,
                "second failure",
                "a stale dismissal must not clear a newer error"
            );
        });

        cx.executor().advance_clock(ACCOUNT_ERROR_DISMISS / 2);
        cx.run_until_parked();
        settings.read_with(cx, |settings, _| {
            assert!(settings.account_action_error.is_none());
        });
    }

    #[gpui::test]
    async fn account_login_cancel_releases_the_terminal_surface(cx: &mut gpui::TestAppContext) {
        struct LoginSurface;
        impl Render for LoginSurface {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        cx.update(Theme::init);
        let settings = cx.new(Settings::new);
        let released = Rc::new(Cell::new(false));
        let observed = released.clone();
        let surface = cx.new(|cx| {
            cx.on_release(move |_: &mut LoginSurface, _| observed.set(true))
                .detach();
            LoginSurface
        });
        settings.update(cx, |settings, cx| {
            settings.launch_account_login(ProviderKind::Claude, cx);
            settings.set_account_login_surface(settings.account_login_id, surface.into(), cx);
            assert!(settings.account_login_surface.is_some());
            settings.cancel_account_login(cx);
        });
        cx.run_until_parked();
        assert!(
            released.get(),
            "Cancel must release the view that owns the PTY"
        );
    }

    #[gpui::test]
    async fn account_login_emits_each_providers_cli_command(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let settings = cx.new(Settings::new);
        let requests = Rc::new(RefCell::new(Vec::new()));
        let observed = requests.clone();
        cx.update(|cx| {
            cx.subscribe(&settings, move |_, event: &SettingsEvent, _| {
                if let SettingsEvent::StartAccountLogin(request) = event {
                    observed.borrow_mut().push(request.clone());
                }
            })
            .detach();
        });
        for provider in [
            ProviderKind::Claude,
            ProviderKind::Codex,
            ProviderKind::OpenCodeGo,
        ] {
            settings.update(cx, |settings, cx| {
                settings.launch_account_login(provider, cx)
            });
            cx.run_until_parked();
            settings.update(cx, |settings, cx| settings.cancel_account_login(cx));
        }
        let requests = requests.borrow();
        let commands: Vec<_> = requests
            .iter()
            .map(|r| (r.program, r.args.clone()))
            .collect();
        assert_eq!(
            commands,
            vec![
                ("claude", vec!["auth", "login"]),
                ("codex", vec!["login"]),
                ("opencode", vec!["auth", "login"]),
            ]
        );
        assert!(requests.windows(2).all(|pair| pair[0].id < pair[1].id));
    }

    #[test]
    fn account_identity_cache_saves_a_fresh_identity_and_falls_back_when_absent() {
        // F-PERSIST-DB-06: discover_claude_identity/discover_codex_identity
        // had nowhere to persist a successful shell-out, so the display line
        // could not survive the live query failing later (offline, or the
        // CLI binary transiently unavailable). Drives sync_one_account_identity
        // directly against a real database file rather than through the live
        // shell-out, which this environment cannot make succeed or fail on
        // demand.
        let path = std::env::temp_dir().join(format!(
            "sirio-settings-account-identity-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let db = sirio_persistence::AppDatabase::open(&path).expect("open database");

        // A fresh, successfully discovered identity is cached for later.
        let mut signed_in_with_identity = ProviderAccountStatus {
            label: "Signed in",
            signed_in: true,
            identity: Some("dev@example.com".to_string()),
        };
        Settings::sync_one_account_identity("claude", &db, &mut signed_in_with_identity);
        assert_eq!(
            db.account_identity("claude")
                .expect("query claude identity")
                .map(|(identity, _)| identity),
            Some("dev@example.com".to_string())
        );

        // Locally signed in, but this live query came back empty (offline,
        // slow CLI, transient binary absence) — falls back to the cache
        // rather than showing no identity for a provider that is signed in.
        let mut signed_in_without_identity = ProviderAccountStatus {
            label: "Signed in",
            signed_in: true,
            identity: None,
        };
        Settings::sync_one_account_identity("claude", &db, &mut signed_in_without_identity);
        assert_eq!(
            signed_in_without_identity.identity,
            Some("dev@example.com".to_string()),
            "falls back to the cached identity when the live shell-out fails"
        );

        // Never signed in: no identity is fabricated, cached or otherwise.
        let mut not_signed_in = ProviderAccountStatus {
            label: "Not signed in",
            signed_in: false,
            identity: None,
        };
        Settings::sync_one_account_identity("codex", &db, &mut not_signed_in);
        assert_eq!(not_signed_in.identity, None);

        let _ = std::fs::remove_file(&path);
    }

    /// The control socket's `settings.section` parses a category by the
    /// label it is written with: `settings_category_id` lower-cases the
    /// title and hyphenates it, and `from_title` has to parse that same
    /// spelling back. A category that does not round-trip through its own
    /// label is reachable from the sidebar and from nowhere else.
    #[test]
    fn the_language_servers_category_round_trips_through_its_socket_label() {
        assert!(
            SettingsCategory::all().contains(&SettingsCategory::LanguageServers),
            "every platform offers the language-server screen"
        );
        assert_eq!(
            SettingsCategory::from_title("language-servers"),
            Some(SettingsCategory::LanguageServers)
        );
        assert_eq!(
            SettingsCategory::from_title(SettingsCategory::LanguageServers.title()),
            Some(SettingsCategory::LanguageServers),
            "the title has to parse back under the spelling the report writes"
        );
    }

    /// The Editor screen is reached by the socket label `editor`, which is
    /// what `settings_category_id` writes for its title. It fails if the
    /// variant is missing from `ALL` (the sidebar and the socket both read
    /// it), if `from_title` does not accept `editor`, or if the title does not
    /// parse back to the same category.
    #[test]
    fn the_editor_category_round_trips_through_its_socket_label() {
        assert!(
            SettingsCategory::all().contains(&SettingsCategory::Editor),
            "every platform offers the editor screen"
        );
        assert_eq!(
            SettingsCategory::from_title("editor"),
            Some(SettingsCategory::Editor)
        );
        assert_eq!(
            SettingsCategory::from_title(SettingsCategory::Editor.title()),
            Some(SettingsCategory::Editor),
            "the title has to parse back under the spelling the report writes"
        );
    }

    #[gpui::test]
    async fn the_refresh_button_asks_the_host_to_recheck_launch_sources(
        cx: &mut gpui::TestAppContext,
    ) {
        use sirio_registry::LaunchSource;
        cx.update(Theme::init);
        let sources = vec![(
            "codex".to_string(),
            LaunchSource::Builtin {
                program: "codex-acp".into(),
                args: vec![],
            },
        )];
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default()).with_launch_sources(sources)
        });
        let events = Rc::new(RefCell::new(Vec::<String>::new()));
        let recorder = events.clone();
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let settings = cx.update(|window, app| {
            let settings_entity = window.root::<Settings>().flatten().expect("settings root");
            let subscription = app.subscribe(
                &settings_entity,
                move |_entity, event: &SettingsEvent, _app| {
                    if let SettingsEvent::RefreshAgentSources = event {
                        recorder.borrow_mut().push("recheck".to_string());
                    }
                },
            );
            // The subscription must outlive this update scope for the whole
            // test; forgetting it pins it to the entities' lifetimes.
            std::mem::forget(subscription);
            settings_entity
        });

        settings.update(&mut cx, |settings, cx| {
            settings.select_category(SettingsCategory::Agents, cx);
        });
        cx.run_until_parked();
        let opened = events.borrow().len();
        assert_eq!(opened, 1, "entering Agents emits exactly one recheck");

        let refresh = cx
            .debug_bounds("refresh-agents")
            .expect("the Refresh button is drawn");
        cx.simulate_click(refresh.center(), Modifiers::none());
        cx.run_until_parked();

        assert_eq!(
            events.borrow().len(),
            2,
            "pressing ↻ Refresh asks the host to recheck again"
        );
    }

    /// F-SET-16: the Agents screen's "Refresh" button re-runs agent
    /// discovery, the same re-read-from-disk meaning "Refresh now" already
    /// has on the AI Providers screen — a pinned fixture is replaced by a
    /// fresh read.
    #[gpui::test]
    async fn refresh_agents_re_runs_agent_discovery(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let pinned = vec![AgentAvailability {
            id: "not-a-real-agent",
            display_name: "Not A Real Agent",
            executable: None,
        }];
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default()).with_availability(pinned)
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let agents = cx
            .debug_bounds("settings-category-Agents")
            .expect("Agents category is offered");
        cx.simulate_click(agents.center(), Modifiers::none());
        cx.run_until_parked();

        let refresh = cx
            .debug_bounds("refresh-agents")
            .expect("Refresh renders on the Agents screen");
        cx.simulate_click(refresh.center(), Modifiers::none());
        cx.run_until_parked();

        let rendered = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .provider_availability
                .clone()
        });
        assert_eq!(
            rendered,
            try_discover_availability().expect("this machine's PATH discovers cleanly"),
            "Refresh replaces the pinned fixture with a fresh discovery read"
        );
    }

    /// F-SET-16: Refresh was already genuinely wired (the row above pins
    /// that); what a byte-identical before/after capture read as "absent"
    /// was the other conjunct — a rendered last-refreshed stamp. Clears the
    /// stamp construction itself set, so the assertion below proves the
    /// button populates it rather than merely inheriting it from startup.
    #[gpui::test]
    async fn refresh_agents_renders_a_last_refreshed_timestamp(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let window =
            cx.add_window(|_window, cx| Settings::with_snapshot(cx, SettingsSnapshot::default()));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        cx.update(|window, cx| {
            let settings = window.root::<Settings>().flatten().expect("settings root");
            settings.update(cx, |this, cx| {
                this.agent_last_refreshed = None;
                cx.notify();
            });
        });

        let agents = cx
            .debug_bounds("settings-category-Agents")
            .expect("Agents category is offered");
        cx.simulate_click(agents.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("agents-last-refreshed").is_none(),
            "no timestamp renders before the first refresh"
        );

        let refresh = cx
            .debug_bounds("refresh-agents")
            .expect("Refresh renders on the Agents screen");
        cx.simulate_click(refresh.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("agents-last-refreshed").is_some(),
            "Refresh renders the last-refreshed stamp the byte-identical capture never found"
        );
        let stamp = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .agent_last_refreshed
                .clone()
        });
        assert!(
            stamp.is_some(),
            "the field backing the render is populated by the click"
        );
    }

    #[test]
    fn an_unverified_install_says_so_after_the_fact() {
        use sirio_registry::{InstalledAgent, Integrity, LaunchSource};

        let installed = InstalledAgent {
            id: "cursor".into(),
            version: "1.0.0".into(),
            executable: "/data/cursor".into(),
            args: vec![],
            integrity: Integrity::None,
        };
        assert_eq!(
            installed_integrity_note(&LaunchSource::Installed(installed)),
            Some("no published checksum"),
            "9 of 18 binary agents publish at least one unhashed artifact; that stays visible"
        );
    }

    #[gpui::test]
    async fn control_socket_row_shows_resolved_path_and_toggles(cx: &mut gpui::TestAppContext) {
        // The General screen must display the *resolved* path (the one the
        // live socket listens on), and the row must reflect both the
        // enabled and disabled states.
        cx.update(Theme::init);
        let snapshot = SettingsSnapshot {
            socket_path: "/run/user/1000/Sirio/control.sock".into(),
            ..Default::default()
        };
        let window = cx.add_window(|_window, cx| Settings::with_snapshot(cx, snapshot));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();

        let general = cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("settings-control-socket-row").is_some(),
            "the Control socket row renders"
        );
        assert!(
            cx.debug_bounds("settings-control-socket-path").is_some(),
            "the resolved path line renders"
        );

        let snapshot = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .snapshot()
        });
        assert_eq!(snapshot.socket_path, "/run/user/1000/Sirio/control.sock");
        assert!(snapshot.control_socket_enabled);

        let toggle = cx
            .debug_bounds("general-control-socket")
            .expect("socket toggle renders");
        cx.simulate_click(toggle.center(), Modifiers::none());
        cx.run_until_parked();

        let snapshot = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .snapshot()
        });
        assert!(
            !snapshot.control_socket_enabled,
            "the row reflects the disabled state"
        );
        assert_eq!(
            snapshot.socket_path, "/run/user/1000/Sirio/control.sock",
            "the path stays resolved in both states"
        );
    }

    fn cookie_test_states() -> ProviderAccountStates {
        ProviderAccountStates {
            claude: ProviderAccountStatus::from_account_state(LocalAccountState::SignedOut),
            codex: ProviderAccountStatus::from_account_state(LocalAccountState::SignedOut),
            opencode_go: ProviderAccountStatus::from_account_state(LocalAccountState::SignedOut),
            ollama_cloud: ProviderAccountStatus::from_account_state(LocalAccountState::SignedOut),
        }
    }

    /// F-SET-12: typing a cookie and clicking Save writes the credential
    /// store, clears the input, signs the provider in and turns its usage
    /// bar segment on through the persistence contract — the macOS Save
    /// button's exact side effects, driven through the real click/key path.
    #[gpui::test]
    async fn opencode_cookie_save_stores_signs_in_and_shows_in_bar(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let dir =
            std::env::temp_dir().join(format!("sirio-settings-cookie-save-{}", std::process::id()));
        let store_path = dir.join("credentials.json");
        let saved: Rc<RefCell<Vec<SettingsSnapshot>>> = Rc::new(RefCell::new(Vec::new()));
        let observed = saved.clone();
        let window = cx.add_window({
            let store_path = store_path.clone();
            move |_window, cx| {
                Settings::with_snapshot(cx, SettingsSnapshot::default())
                    .with_credential_store(CredentialStore::at(&store_path))
                    .with_account_states(cookie_test_states())
                    .on_change(move |snapshot| observed.borrow_mut().push(snapshot))
            }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        // Empty input: Save is inert — clicking it must write nothing.
        let save = cx
            .debug_bounds("save-opencode-cookie")
            .expect("the Save button is drawn");
        cx.simulate_click(save.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            CredentialStore::at(&store_path)
                .get(OpenCodeGoUsageFetcher::COOKIE_KEY)
                .is_none(),
            "an inert Save writes nothing"
        );

        // Focus the field the way a user does, type, save.
        let field = cx
            .debug_bounds("provider-opencode-cookie-field")
            .expect("the cookie field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input("Fe26demo");
        cx.run_until_parked();
        let save = cx
            .debug_bounds("save-opencode-cookie")
            .expect("Save stays drawn with text in the field");
        cx.simulate_click(save.center(), Modifiers::none());
        cx.run_until_parked();

        assert_eq!(
            CredentialStore::at(&store_path).get(OpenCodeGoUsageFetcher::COOKIE_KEY),
            Some("Fe26demo".to_string()),
            "Save writes the typed cookie into the store"
        );
        assert!(
            cx.debug_bounds("provider-opencode-cookie-error").is_none(),
            "a successful Save shows no error"
        );
        let (input, signed_in, show_in_bar) = cx.update(|window, cx| {
            let settings = window.root::<Settings>().flatten().expect("settings root");
            let settings = settings.read(cx);
            (
                settings.opencode_cookie_input.clone(),
                settings.provider_accounts.opencode_go.signed_in,
                settings.opencode_show_in_bar,
            )
        });
        assert!(input.is_empty(), "a saved cookie clears the input");
        assert!(signed_in, "the account state flips to signed in");
        assert!(show_in_bar, "Save turns the usage bar segment on");
        let last = saved
            .borrow()
            .last()
            .cloned()
            .expect("Save routed a snapshot through on_change");
        assert!(
            last.opencode_show_in_bar,
            "the persisted snapshot carries the visibility for the status bar"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F-SET-12: a cookie is pasted, never typed — a `Fe26.2**…` token is
    /// an opaque blob copied out of the browser's DevTools. Ctrl-V into the
    /// focused field must insert the clipboard text (with the trailing
    /// newline a DevTools copy usually carries trimmed away), so the
    /// placeholder clears and Save has something to store. Regression:
    /// the raw-keystroke handler rejected every modified key, silently
    /// dropping the paste.
    #[gpui::test]
    async fn opencode_cookie_paste_feeds_the_save_flow(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let dir = std::env::temp_dir().join(format!(
            "sirio-settings-cookie-paste-{}",
            std::process::id()
        ));
        let store_path = dir.join("credentials.json");
        let saved: Rc<RefCell<Vec<SettingsSnapshot>>> = Rc::new(RefCell::new(Vec::new()));
        let observed = saved.clone();
        let window = cx.add_window({
            let store_path = store_path.clone();
            move |_window, cx| {
                Settings::with_snapshot(cx, SettingsSnapshot::default())
                    .with_credential_store(CredentialStore::at(&store_path))
                    .with_account_states(cookie_test_states())
                    .on_change(move |snapshot| observed.borrow_mut().push(snapshot))
            }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        cx.update(|_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("Fe26pasted\n".to_string()));
        });

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();
        let field = cx
            .debug_bounds("provider-opencode-cookie-field")
            .expect("the cookie field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-v");
        cx.run_until_parked();

        let (input, signed_in) = cx.update(|window, cx| {
            let settings = window.root::<Settings>().flatten().expect("settings root");
            let settings = settings.read(cx);
            (
                settings.opencode_cookie_input.clone(),
                settings.provider_accounts.opencode_go.signed_in,
            )
        });
        assert_eq!(
            input, "Fe26pasted",
            "the paste lands in the field, trailing newline trimmed"
        );
        assert!(!signed_in, "pasting alone does not sign in — Save does");

        let save = cx
            .debug_bounds("save-opencode-cookie")
            .expect("Save is live once a cookie is pasted");
        cx.simulate_click(save.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            CredentialStore::at(&store_path).get(OpenCodeGoUsageFetcher::COOKIE_KEY),
            Some("Fe26pasted".to_string()),
            "the pasted cookie reaches the credential store through Save"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F-SET-12: the workspace-ID override is pasted from the opencode.ai
    /// URL the same way. Ctrl-V must insert it — and because this field
    /// *is* the durable value, the paste must route through the
    /// persistence contract like every keystroke does.
    #[gpui::test]
    async fn opencode_workspace_override_paste_persists(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let dir = std::env::temp_dir().join(format!(
            "sirio-settings-override-paste-{}",
            std::process::id()
        ));
        let store_path = dir.join("credentials.json");
        let saved: Rc<RefCell<Vec<SettingsSnapshot>>> = Rc::new(RefCell::new(Vec::new()));
        let observed = saved.clone();
        let window = cx.add_window({
            let store_path = store_path.clone();
            move |_window, cx| {
                Settings::with_snapshot(cx, SettingsSnapshot::default())
                    .with_credential_store(CredentialStore::at(&store_path))
                    .with_account_states(cookie_test_states())
                    .on_change(move |snapshot| observed.borrow_mut().push(snapshot))
            }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();

        cx.update(|_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("wrkpasted".to_string()));
        });

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();
        let field = cx
            .debug_bounds("provider-opencode-workspace-override")
            .expect("the override field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-v");
        cx.run_until_parked();

        let snapshot = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .snapshot()
        });
        assert_eq!(
            snapshot.opencode_workspace_id_override, "wrkpasted",
            "the pasted workspace id reaches the persistence contract"
        );
        assert_eq!(
            saved
                .borrow()
                .last()
                .map(|s| s.opencode_workspace_id_override.clone()),
            Some("wrkpasted".to_string()),
            "the paste routed a snapshot through on_change"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn plantuml_server_paste_persists(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let saved: Rc<RefCell<Vec<SettingsSnapshot>>> = Rc::new(RefCell::new(Vec::new()));
        let observed = saved.clone();
        let window = cx.add_window(move |_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default())
                .on_change(move |snapshot| observed.borrow_mut().push(snapshot))
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();
        cx.update(|_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("http://localhost:8080".to_string()));
        });

        let general = cx
            .debug_bounds("settings-category-General")
            .expect("the General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("settings-plantuml-status").is_some(),
            "the section reports the local plantuml"
        );
        let field = cx
            .debug_bounds("settings-plantuml-server")
            .expect("the server field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-v");
        cx.run_until_parked();

        let snapshot = cx.update(|window, cx| {
            window.root::<Settings>().flatten().expect("settings root").read(cx).snapshot()
        });
        assert_eq!(snapshot.plantuml_server, "http://localhost:8080");
        assert_eq!(
            saved.borrow().last().map(|s| s.plantuml_server.clone()),
            Some("http://localhost:8080".to_string()),
            "the paste routed a snapshot through on_change"
        );
    }

    /// F-SET-12: Clear deletes the stored cookie, signs the provider out
    /// and removes it from the usage bar — the macOS Clear button's side
    /// effects. The masked field never echoed the stored value, so there
    /// is nothing to blank.
    #[gpui::test]
    async fn opencode_cookie_clear_deletes_and_signs_out(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let dir = std::env::temp_dir().join(format!(
            "sirio-settings-cookie-clear-{}",
            std::process::id()
        ));
        let store_path = dir.join("credentials.json");
        let store = CredentialStore::at(&store_path);
        store
            .set(OpenCodeGoUsageFetcher::COOKIE_KEY, "auth-seeded")
            .expect("seed the stored cookie");

        let saved: Rc<RefCell<Vec<SettingsSnapshot>>> = Rc::new(RefCell::new(Vec::new()));
        let observed = saved.clone();
        let window = cx.add_window({
            let store_path = store_path.clone();
            move |_window, cx| {
                let mut states = cookie_test_states();
                states.opencode_go =
                    ProviderAccountStatus::from_account_state(LocalAccountState::SignedIn);
                let snapshot = SettingsSnapshot {
                    opencode_show_in_bar: true,
                    ..Default::default()
                };
                Settings::with_snapshot(cx, snapshot)
                    .with_credential_store(CredentialStore::at(&store_path))
                    .with_account_states(states)
                    .on_change(move |snapshot| observed.borrow_mut().push(snapshot))
            }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        let clear = cx
            .debug_bounds("clear-opencode-cookie")
            .expect("the Clear button is drawn");
        cx.simulate_click(clear.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            store.get(OpenCodeGoUsageFetcher::COOKIE_KEY).is_none(),
            "Clear deletes the stored cookie"
        );
        let (signed_in, show_in_bar) = cx.update(|window, cx| {
            let settings = window.root::<Settings>().flatten().expect("settings root");
            let settings = settings.read(cx);
            (
                settings.provider_accounts.opencode_go.signed_in,
                settings.opencode_show_in_bar,
            )
        });
        assert!(!signed_in, "clearing the cookie signs the provider out");
        assert!(
            !show_in_bar,
            "Clear removes the provider from the usage bar"
        );
        let last = saved
            .borrow()
            .last()
            .cloned()
            .expect("Clear routed a snapshot through on_change");
        assert!(!last.opencode_show_in_bar);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F-SET-12's forbidden outcome, inverted into a test: a Save that
    /// cannot write the store must keep the typed value and show the
    /// failure — never silently drop the cookie.
    #[gpui::test]
    async fn opencode_cookie_save_failure_keeps_the_input_and_reports(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        // The store path's parent is a regular *file*, so creating the
        // store directory fails deterministically — no chmod games, no
        // root special-casing.
        let dir =
            std::env::temp_dir().join(format!("sirio-settings-cookie-fail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create fixture dir");
        std::fs::write(dir.join("blocker"), b"").expect("create blocking file");
        let store_path = dir.join("blocker").join("credentials.json");

        let saved: Rc<RefCell<Vec<SettingsSnapshot>>> = Rc::new(RefCell::new(Vec::new()));
        let observed = saved.clone();
        let window = cx.add_window({
            let store_path = store_path.clone();
            move |_window, cx| {
                Settings::with_snapshot(cx, SettingsSnapshot::default())
                    .with_credential_store(CredentialStore::at(&store_path))
                    .with_account_states(cookie_test_states())
                    .on_change(move |snapshot| observed.borrow_mut().push(snapshot))
            }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        let field = cx
            .debug_bounds("provider-opencode-cookie-field")
            .expect("the cookie field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input("Fe26demo");
        cx.run_until_parked();
        let save = cx
            .debug_bounds("save-opencode-cookie")
            .expect("the Save button is drawn");
        cx.simulate_click(save.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("provider-opencode-cookie-error").is_some(),
            "a failed Save is visible"
        );
        let (input, signed_in, show_in_bar, error) = cx.update(|window, cx| {
            let settings = window.root::<Settings>().flatten().expect("settings root");
            let settings = settings.read(cx);
            (
                settings.opencode_cookie_input.clone(),
                settings.provider_accounts.opencode_go.signed_in,
                settings.opencode_show_in_bar,
                settings.opencode_cookie_error.clone(),
            )
        });
        assert_eq!(
            input, "Fe26demo",
            "a failed Save keeps the typed cookie — dropping it silently is the defect"
        );
        assert!(
            !signed_in,
            "a failed Save must not claim the provider signed in"
        );
        assert!(
            !show_in_bar,
            "a failed Save must not turn the bar segment on"
        );
        let error = error.expect("the failure message is held");
        assert!(
            error.starts_with("Failed to update the credential store —"),
            "the message names the store, not a Keychain this platform lacks: {error}"
        );
        assert!(
            saved.borrow().is_empty(),
            "a failed Save persists nothing through on_change"
        );
        assert!(
            !store_path.exists(),
            "no store file appears behind the failure"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F-SET-12: the workspace override is a durable settings value —
    /// every edit flows through the persistence contract, and Clear
    /// resets it to discovery.
    #[gpui::test]
    async fn opencode_workspace_override_edits_persist_and_clear(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let dir =
            std::env::temp_dir().join(format!("sirio-settings-override-{}", std::process::id()));
        let store_path = dir.join("credentials.json");
        let saved: Rc<RefCell<Vec<SettingsSnapshot>>> = Rc::new(RefCell::new(Vec::new()));
        let observed = saved.clone();
        let window = cx.add_window({
            let store_path = store_path.clone();
            move |_window, cx| {
                Settings::with_snapshot(cx, SettingsSnapshot::default())
                    .with_credential_store(CredentialStore::at(&store_path))
                    .with_account_states(cookie_test_states())
                    .on_change(move |snapshot| observed.borrow_mut().push(snapshot))
            }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        // Same reason as the Ollama cookie tests above: the override
        // field sits on the third card, below the fold at the default test
        // window height, so the click that should focus it lands outside
        // the detail column and the keystrokes go to no one. This test used
        // to clear the 1080px fold by a hair; the app-wide +1px type scale
        // grew the rows above it past that margin, and the detail column is
        // now a real viewport that clips rather than a surface that grew to
        // fit. A user reaches it by scrolling; the test grows the window.
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        let field = cx
            .debug_bounds("provider-opencode-workspace-override")
            .expect("the override field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input("wrkdemo");
        cx.run_until_parked();

        let snapshot = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .snapshot()
        });
        assert_eq!(
            snapshot.opencode_workspace_id_override, "wrkdemo",
            "the keystrokes reached the persistence contract"
        );
        assert_eq!(
            saved
                .borrow()
                .last()
                .expect("edits routed through on_change")
                .opencode_workspace_id_override,
            "wrkdemo"
        );

        let clear = cx
            .debug_bounds("clear-opencode-workspace-override")
            .expect("the override Clear button is drawn");
        cx.simulate_click(clear.center(), Modifiers::none());
        cx.run_until_parked();
        let snapshot = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .snapshot()
        });
        assert_eq!(
            snapshot.opencode_workspace_id_override, "",
            "Clear resets the override to discovery"
        );
        assert_eq!(
            saved
                .borrow()
                .last()
                .expect("Clear routed a snapshot through on_change")
                .opencode_workspace_id_override,
            ""
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F-SET-13: the Ollama Cloud Save is the macOS button's exact side
    /// effects — store write, cleared input, signed in, bar segment on —
    /// driven through the real click/key path like the OpenCode Go test.
    #[gpui::test]
    async fn ollama_cookie_save_stores_signs_in_and_shows_in_bar(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let dir =
            std::env::temp_dir().join(format!("sirio-settings-ollama-save-{}", std::process::id()));
        let store_path = dir.join("credentials.json");
        let saved: Rc<RefCell<Vec<SettingsSnapshot>>> = Rc::new(RefCell::new(Vec::new()));
        let observed = saved.clone();
        let window = cx.add_window({
            let store_path = store_path.clone();
            move |_window, cx| {
                Settings::with_snapshot(cx, SettingsSnapshot::default())
                    .with_credential_store(CredentialStore::at(&store_path))
                    .with_account_states(cookie_test_states())
                    .on_change(move |snapshot| observed.borrow_mut().push(snapshot))
            }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        // The Ollama Cloud card is the fourth: at the default test window
        // size its controls paint (debug_bounds sees them) but sit outside
        // the window's hit-test bounds, so clicks would land on nothing.
        // A user reaches them by scrolling; the test grows the window.
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        // Empty input: Save is inert — clicking it must write nothing.
        let save = cx
            .debug_bounds("save-ollama-cookie")
            .expect("the Save button is drawn");
        cx.simulate_click(save.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            CredentialStore::at(&store_path)
                .get(OllamaCloudUsageFetcher::COOKIE_KEY)
                .is_none(),
            "an inert Save writes nothing"
        );

        // Focus the field the way a user does, type, save.
        let field = cx
            .debug_bounds("provider-ollama-cookie-field")
            .expect("the cookie field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input("sessdemo");
        cx.run_until_parked();
        let save = cx
            .debug_bounds("save-ollama-cookie")
            .expect("Save stays drawn with text in the field");
        cx.simulate_click(save.center(), Modifiers::none());
        cx.run_until_parked();

        assert_eq!(
            CredentialStore::at(&store_path).get(OllamaCloudUsageFetcher::COOKIE_KEY),
            Some("sessdemo".to_string()),
            "Save writes the typed cookie into the store"
        );
        assert!(
            cx.debug_bounds("provider-ollama-cookie-error").is_none(),
            "a successful Save shows no error"
        );
        let (input, signed_in, show_in_bar) = cx.update(|window, cx| {
            let settings = window.root::<Settings>().flatten().expect("settings root");
            let settings = settings.read(cx);
            (
                settings.ollama_cookie_input.clone(),
                settings.provider_accounts.ollama_cloud.signed_in,
                settings.ollama_show_in_bar,
            )
        });
        assert!(input.is_empty(), "a saved cookie clears the input");
        assert!(signed_in, "the account state flips to signed in");
        assert!(show_in_bar, "Save turns the usage bar segment on");
        let last = saved
            .borrow()
            .last()
            .cloned()
            .expect("Save routed a snapshot through on_change");
        assert!(last.ollama_show_in_bar);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F-SET-13: the Ollama cookie is pasted like its OpenCode sibling —
    /// ctrl-v into the focused field must land the clipboard text in the
    /// input, so Save has the session cookie to store.
    #[gpui::test]
    async fn ollama_cookie_paste_feeds_the_save_flow(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let dir = std::env::temp_dir().join(format!(
            "sirio-settings-ollama-paste-{}",
            std::process::id()
        ));
        let store_path = dir.join("credentials.json");
        let saved: Rc<RefCell<Vec<SettingsSnapshot>>> = Rc::new(RefCell::new(Vec::new()));
        let observed = saved.clone();
        let window = cx.add_window({
            let store_path = store_path.clone();
            move |_window, cx| {
                Settings::with_snapshot(cx, SettingsSnapshot::default())
                    .with_credential_store(CredentialStore::at(&store_path))
                    .with_account_states(cookie_test_states())
                    .on_change(move |snapshot| observed.borrow_mut().push(snapshot))
            }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();

        cx.update(|_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("sesspasted".to_string()));
        });

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();
        let field = cx
            .debug_bounds("provider-ollama-cookie-field")
            .expect("the cookie field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-v");
        cx.run_until_parked();

        let input = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .ollama_cookie_input
                .clone()
        });
        assert_eq!(
            input, "sesspasted",
            "the paste lands in the Ollama cookie field"
        );

        let save = cx
            .debug_bounds("save-ollama-cookie")
            .expect("Save is live once a cookie is pasted");
        cx.simulate_click(save.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            CredentialStore::at(&store_path).get(OllamaCloudUsageFetcher::COOKIE_KEY),
            Some("sesspasted".to_string()),
            "the pasted Ollama cookie reaches the credential store through Save"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F-SET-13: Clear deletes the stored Ollama cookie, signs the
    /// provider out and removes its bar segment — the macOS Clear button.
    #[gpui::test]
    async fn ollama_cookie_clear_deletes_and_signs_out(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let dir = std::env::temp_dir().join(format!(
            "sirio-settings-ollama-clear-{}",
            std::process::id()
        ));
        let store_path = dir.join("credentials.json");
        let store = CredentialStore::at(&store_path);
        store
            .set(OllamaCloudUsageFetcher::COOKIE_KEY, "sess-seeded")
            .expect("seed the stored cookie");

        let saved: Rc<RefCell<Vec<SettingsSnapshot>>> = Rc::new(RefCell::new(Vec::new()));
        let observed = saved.clone();
        let window = cx.add_window({
            let store_path = store_path.clone();
            move |_window, cx| {
                let mut states = cookie_test_states();
                states.ollama_cloud =
                    ProviderAccountStatus::from_account_state(LocalAccountState::SignedIn);
                let snapshot = SettingsSnapshot {
                    ollama_show_in_bar: true,
                    ..Default::default()
                };
                Settings::with_snapshot(cx, snapshot)
                    .with_credential_store(CredentialStore::at(&store_path))
                    .with_account_states(states)
                    .on_change(move |snapshot| observed.borrow_mut().push(snapshot))
            }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        // The Ollama Cloud card is the fourth: at the default test window
        // size its controls paint (debug_bounds sees them) but sit outside
        // the window's hit-test bounds, so clicks would land on nothing.
        // A user reaches them by scrolling; the test grows the window.
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        let clear = cx
            .debug_bounds("clear-ollama-cookie")
            .expect("the Clear button is drawn");
        cx.simulate_click(clear.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            store.get(OllamaCloudUsageFetcher::COOKIE_KEY).is_none(),
            "Clear deletes the stored cookie"
        );
        let (signed_in, show_in_bar) = cx.update(|window, cx| {
            let settings = window.root::<Settings>().flatten().expect("settings root");
            let settings = settings.read(cx);
            (
                settings.provider_accounts.ollama_cloud.signed_in,
                settings.ollama_show_in_bar,
            )
        });
        assert!(!signed_in, "clearing the cookie signs the provider out");
        assert!(
            !show_in_bar,
            "Clear removes the provider from the usage bar"
        );
        let last = saved
            .borrow()
            .last()
            .cloned()
            .expect("Clear routed a snapshot through on_change");
        assert!(!last.ollama_show_in_bar);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F-SET-13's forbidden outcome, inverted into a test: a Save that
    /// cannot write the store must keep the typed value and show the
    /// failure — same contract as the OpenCode Go field.
    #[gpui::test]
    async fn ollama_cookie_save_failure_keeps_the_input_and_reports(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        // The store path's parent is a regular *file*, so creating the
        // store directory fails deterministically.
        let dir =
            std::env::temp_dir().join(format!("sirio-settings-ollama-fail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create fixture dir");
        std::fs::write(dir.join("blocker"), b"").expect("create blocking file");
        let store_path = dir.join("blocker").join("credentials.json");

        let saved: Rc<RefCell<Vec<SettingsSnapshot>>> = Rc::new(RefCell::new(Vec::new()));
        let observed = saved.clone();
        let window = cx.add_window({
            let store_path = store_path.clone();
            move |_window, cx| {
                Settings::with_snapshot(cx, SettingsSnapshot::default())
                    .with_credential_store(CredentialStore::at(&store_path))
                    .with_account_states(cookie_test_states())
                    .on_change(move |snapshot| observed.borrow_mut().push(snapshot))
            }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        // The Ollama Cloud card is the fourth: at the default test window
        // size its controls paint (debug_bounds sees them) but sit outside
        // the window's hit-test bounds, so clicks would land on nothing.
        // A user reaches them by scrolling; the test grows the window.
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        let field = cx
            .debug_bounds("provider-ollama-cookie-field")
            .expect("the cookie field is drawn");
        cx.simulate_click(field.center(), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_input("sessdemo");
        cx.run_until_parked();
        let save = cx
            .debug_bounds("save-ollama-cookie")
            .expect("the Save button is drawn");
        cx.simulate_click(save.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("provider-ollama-cookie-error").is_some(),
            "a failed Save is visible"
        );
        let (input, signed_in, show_in_bar, error) = cx.update(|window, cx| {
            let settings = window.root::<Settings>().flatten().expect("settings root");
            let settings = settings.read(cx);
            (
                settings.ollama_cookie_input.clone(),
                settings.provider_accounts.ollama_cloud.signed_in,
                settings.ollama_show_in_bar,
                settings.ollama_cookie_error.clone(),
            )
        });
        assert_eq!(
            input, "sessdemo",
            "a failed Save keeps the typed cookie — dropping it silently is the defect"
        );
        assert!(
            !signed_in,
            "a failed Save must not claim the provider signed in"
        );
        assert!(
            !show_in_bar,
            "a failed Save must not turn the bar segment on"
        );
        let error = error.expect("the failure message is held");
        assert!(
            error.starts_with("Failed to update the credential store —"),
            "the message names the store, not a Keychain this platform lacks: {error}"
        );
        assert!(
            saved.borrow().is_empty(),
            "a failed Save persists nothing through on_change"
        );
        assert!(
            !store_path.exists(),
            "no store file appears behind the failure"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn provider_cards_render_the_derived_status(cx: &mut gpui::TestAppContext) {
        // The AI Providers cards render one derived status row per card —
        // the same seam a host uses to pin the states, exercised here with
        // explicit values so the test never depends on this machine's real
        // auth files.
        cx.update(Theme::init);
        let states = ProviderAccountStates {
            claude: ProviderAccountStatus::with_identity(
                LocalAccountState::SignedIn,
                Some("user@example.com · Acme".into()),
            ),
            codex: ProviderAccountStatus::from_account_state(LocalAccountState::SignedOut),
            opencode_go: ProviderAccountStatus::from_account_state(LocalAccountState::NoLocalStore),
            ollama_cloud: ProviderAccountStatus::from_account_state(LocalAccountState::SignedOut),
        };
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default())
                .with_account_states(states.clone())
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        // The three cards render one derived status row each. The ids are
        // static strings (the titles are fixed), so each is addressable by
        // its debug selector.
        for status_id in [
            "settings-provider-account-status-Claude Code",
            "settings-provider-account-status-Codex",
            "settings-provider-account-status-OpenCode Go",
        ] {
            assert!(
                cx.debug_bounds(status_id).is_some(),
                "{status_id} renders its derived account status"
            );
        }

        assert!(
            cx.debug_bounds("settings-provider-account-identity-Claude Code")
                .is_some(),
            "a parsed provider identity renders on the provider card"
        );

        let rendered = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .provider_accounts
                .clone()
        });
        assert_eq!(rendered, states);
        assert_eq!(
            rendered.claude.label, "Signed in",
            "the card reports the pinned signed-in state"
        );
        assert_eq!(
            rendered.opencode_go.label, "Unknown",
            "a provider without a local store reports Unknown, not a guess"
        );
    }

    /// F-SET-15: `account_row` used to take no click callback, and
    /// `settings.rs` had exactly one hardcoded `account_row("System
    /// default", ..., true, ...)` call with zero selection state — a second
    /// account could never exist, let alone be selected. A second Claude
    /// account is seeded straight into the database (the same seam
    /// `with_account_states` uses to avoid touching this machine's real
    /// auth files), then the test clicks its drawn row like a user would
    /// and asserts the "Active" badge really moved: both in the persisted
    /// selection state and in a re-opened database handle, proving this is
    /// a real write, not an in-memory-only toggle.
    #[gpui::test]
    async fn clicking_a_second_account_row_moves_the_active_badge(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let dir = std::env::temp_dir().join(format!(
            "sirio-settings-account-row-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).expect("create test dir");
        let db_path = dir.join("sirio.sqlite");
        {
            let db = sirio_persistence::AppDatabase::open(&db_path).expect("open db");
            db.save_agent_account(&sirio_persistence::AgentAccountRecord {
                id: "acct-work".to_string(),
                provider: "claude".to_string(),
                label: "Work".to_string(),
                config_dir_path: "/tmp/sirio-agent-accounts/claude/acct-work".to_string(),
                created_at: 1,
            })
            .expect("seed a second account");
        }

        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default())
                .with_account_states(ProviderAccountStates {
                    claude: ProviderAccountStatus::from_account_state(LocalAccountState::SignedIn),
                    ..ProviderAccountStates::discovered()
                })
                .with_database_path(db_path.clone())
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        // Sanity: before any click, System default is active and the seeded
        // account is not — otherwise the click below could pass vacuously.
        let active_before = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .active_claude_account_id
                .clone()
        });
        assert_eq!(
            active_before, None,
            "sanity: System default starts active, nothing selected yet"
        );

        let work_row = cx
            .debug_bounds("account-acct-work")
            .expect("the seeded second account renders its own drawn row");
        cx.simulate_click(work_row.center(), Modifiers::none());
        cx.run_until_parked();

        let active_after = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .active_claude_account_id
                .clone()
        });
        assert_eq!(
            active_after,
            Some("acct-work".to_string()),
            "clicking the second account row must move the active selection to it"
        );

        // The write must be real, not in-memory-only: a fresh handle on the
        // same file sees the same selection.
        let reopened = sirio_persistence::AppDatabase::open(&db_path).expect("reopen db");
        assert_eq!(
            reopened.active_agent_account_id("claude").expect("read"),
            Some("acct-work".to_string()),
            "the moved selection must be durable, not just an in-process toggle"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    async fn browser_origin_grants_render_empty_and_revoke_actions(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default()).with_browser_origins([
                "https://agent.example".to_owned(),
                "https://docs.example".to_owned(),
            ])
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let permissions = cx
            .debug_bounds("settings-category-Permissions")
            .expect("Permissions is offered for browser grants");
        cx.simulate_click(permissions.center(), Modifiers::none());
        cx.run_until_parked();

        let settings =
            cx.update(|window, _| window.root::<Settings>().flatten().expect("settings root"));
        assert_eq!(
            settings.read_with(&cx.cx, |settings, _| {
                settings
                    .browser_origins()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            }),
            vec!["https://agent.example", "https://docs.example"]
        );

        let revoke = cx
            .debug_bounds("settings-revoke-browser-origin-0")
            .expect("each origin has a revoke action");
        cx.simulate_click(revoke.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            settings.read_with(&cx.cx, |settings, _| {
                settings
                    .browser_origins()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            }),
            vec!["https://docs.example"]
        );

        let revoke_all = cx
            .debug_bounds("settings-revoke-all-browser-origins")
            .expect("the card has a revoke-all action");
        cx.simulate_click(revoke_all.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("settings-browser-grants-empty").is_some(),
            "revoking all origins leaves an explicit empty state"
        );
    }

    /// P58, F-SET-08: controls whose feature is host-owned must still expose
    /// their state without making the UI crate perform the work. The update
    /// toggle is present even when no update is available; the action itself
    /// is only rendered for an available host-supplied update.
    #[gpui::test]
    async fn general_settings_state_the_version_and_no_dead_controls(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default())
                .with_version("test-version")
                .with_channel("dev")
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let general = cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();

        // Probe validation: the mechanism finds present controls.
        assert!(
            cx.debug_bounds("settings-version").is_some(),
            "the app version is stated in General settings"
        );
        let version = cx.update(|window, app| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(app)
                .version
                .clone()
        });
        assert_eq!(version, "test-version");
        assert!(
            cx.debug_bounds("settings-channel").is_some(),
            "the release channel is stated in General settings"
        );
        let channel = cx.update(|window, app| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(app)
                .channel
                .clone()
        });
        assert_eq!(channel, "dev");
        assert!(
            cx.debug_bounds("settings-control-socket-row").is_some(),
            "the sirioctl card renders"
        );

        assert!(
            cx.debug_bounds("general-updates-enabled").is_some(),
            "the host-owned update opt-out is rendered"
        );
        assert!(
            cx.debug_bounds("settings-update-status").is_none(),
            "no check result means no fake update status"
        );
    }

    /// Ticket #316: an available update is rendered as a non-modal detail and
    /// both user actions cross host callbacks; this UI never starts a check,
    /// download, or install itself.
    #[gpui::test]
    async fn available_update_renders_details_and_emits_host_intents(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let apply_calls = Rc::new(RefCell::new(0));
        let enabled_changes = Rc::new(RefCell::new(Vec::new()));
        let apply_spy = apply_calls.clone();
        let enabled_spy = enabled_changes.clone();
        let update = UpdateState {
            enabled: true,
            channel: "stable".into(),
            status: UpdateStatus::Available {
                version: "0.7.0".into(),
                notes: "Security and reliability fixes".into(),
            },
            last_checked: Some("14 minutes ago".into()),
        };
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default())
                .with_version("0.6.0")
                .with_update_state(update)
                .on_apply_update(move || *apply_spy.borrow_mut() += 1)
                .on_update_enabled_change(move |enabled| enabled_spy.borrow_mut().push(enabled))
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        // The update detail follows the existing General sections, just as a
        // user reaches it by scrolling. Grow this fixture so the click test
        // exercises the real button rather than a point outside the viewport.
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();

        let general = cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(cx.debug_bounds("settings-update-status").is_some());
        assert!(cx.debug_bounds("settings-update-last-checked").is_some());
        assert!(cx.debug_bounds("settings-update-version").is_some());
        assert!(cx.debug_bounds("settings-update-notes").is_some());
        let apply = cx
            .debug_bounds("general-apply-update")
            .expect("available update has a confirming control");
        cx.simulate_click(apply.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(*apply_calls.borrow(), 1, "apply is host-owned");

        let enabled = cx
            .debug_bounds("general-updates-enabled")
            .expect("the opt-out toggle renders")
            .center();
        cx.simulate_click(enabled, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(enabled_changes.borrow().as_slice(), &[false]);
        assert!(
            cx.debug_bounds("general-apply-update").is_none(),
            "turning updates off hides the update action"
        );
    }

    /// Ticket #316: Stable only renders non-empty manifest notes; Nightly
    /// uses the one honest fixed explanation instead of daily release notes.
    #[gpui::test]
    async fn update_notes_follow_the_host_channel_and_manifest(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let stable_without_notes = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default()).with_update_state(
                UpdateState {
                    enabled: true,
                    channel: "stable".into(),
                    status: UpdateStatus::Available {
                        version: "0.7.0".into(),
                        notes: String::new(),
                    },
                    last_checked: None,
                },
            )
        });
        let mut stable_cx = VisualTestContext::from_window(stable_without_notes.into(), cx);
        stable_cx.run_until_parked();
        let general = stable_cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        stable_cx.simulate_click(general.center(), Modifiers::none());
        stable_cx.run_until_parked();
        assert!(
            stable_cx.debug_bounds("settings-update-notes").is_none(),
            "an absent notes field renders no placeholder"
        );

        let nightly = stable_cx.cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default()).with_update_state(
                UpdateState {
                    enabled: true,
                    channel: "nightly".into(),
                    status: UpdateStatus::Available {
                        version: "0.7.0-nightly".into(),
                        notes: "ignored for nightly".into(),
                    },
                    last_checked: None,
                },
            )
        });
        let mut nightly_cx = VisualTestContext::from_window(nightly.into(), &mut stable_cx.cx);
        nightly_cx.run_until_parked();
        let general = nightly_cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        nightly_cx.simulate_click(general.center(), Modifiers::none());
        nightly_cx.run_until_parked();
        assert!(
            nightly_cx.debug_bounds("settings-update-notes").is_some(),
            "nightly has the fixed main-tracking explanation"
        );
    }

    /// F-SET-09: clicking Install Skill reaches the wired host callback
    /// once. The host writes Sirio's skill at the user level for each agent;
    /// this crate's job is only to hand the click off.
    #[gpui::test]
    async fn install_skill_click_reaches_the_wired_host_callback(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let calls = Rc::new(Cell::new(0usize));
        let recorder = calls.clone();
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default())
                .on_install_skill(move || recorder.set(recorder.get() + 1))
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        // The new Updates section sits above Agent Skill; reach the lower
        // existing control through the same scrollable surface a user uses.
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();

        let general = cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();

        let install = cx
            .debug_bounds("general-install-skill")
            .expect("Install Skill renders");
        cx.simulate_click(install.center(), Modifiers::none());
        cx.run_until_parked();

        assert_eq!(calls.get(), 1, "the click reaches the host once");

        // F-SET-09: the click must also leave a visible trace on this
        // screen — a confirmation line, not just a callback nobody watching
        // the settings surface can see fired.
        assert!(
            cx.debug_bounds("general-install-skill-status").is_some(),
            "a confirmation line appears once the install is handed off"
        );
    }

    /// Install Skill starts one job per click that the host hears, and a click
    /// while that job runs starts none: the button is disabled then, and the
    /// handler refuses too, so a click that races the redraw cannot start a
    /// second job.
    #[gpui::test]
    async fn install_skill_click_while_running_starts_one_job(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let starts = Rc::new(Cell::new(0usize));
        let recorder = starts.clone();
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default())
                .on_install_skill(move || recorder.set(recorder.get() + 1))
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();
        let settings =
            cx.update(|window, _| window.root::<Settings>().flatten().expect("settings root"));

        settings.update(&mut cx, |settings, cx| settings.install_skill_clicked(cx));
        settings.update(&mut cx, |settings, cx| settings.install_skill_clicked(cx));
        cx.run_until_parked();
        assert_eq!(
            starts.get(),
            1,
            "a second click while the job runs is ignored"
        );

        settings.update(&mut cx, |settings, cx| {
            settings.set_skill_install_report(None, cx);
            settings.install_skill_clicked(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            starts.get(),
            2,
            "once the host has reported, a click starts a job"
        );
    }

    /// The host's per-agent outcome replaces Install Skill's in-flight line,
    /// the way Install Hooks' report does: the user reads where each copy
    /// went, not a permanent "installing…".
    #[gpui::test]
    async fn install_skill_report_replaces_the_in_flight_line(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default()).on_install_skill(|| {})
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();
        let settings =
            cx.update(|window, _| window.root::<Settings>().flatten().expect("settings root"));

        let general = cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();
        let install = cx
            .debug_bounds("general-install-skill")
            .expect("Install Skill renders");
        cx.simulate_click(install.center(), Modifiers::none());
        cx.run_until_parked();

        settings.update(&mut cx, |settings, cx| {
            settings.set_skill_install_report(
                Some("Claude Code: /home/me/.claude/skills/sirio/SKILL.md".into()),
                cx,
            );
        });
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("general-install-skill-report").is_some(),
            "the host's report renders under the button"
        );
        assert!(
            cx.debug_bounds("general-install-skill-status").is_none(),
            "the in-flight line is gone once the host has answered"
        );
    }

    /// Install Hooks is Install Skill's sibling: the click reaches the wired
    /// host callback (the host writes the user-global hook files — this
    /// crate never touches the home directory) and leaves an in-flight line
    /// under the button until the host reports back.
    #[gpui::test]
    async fn install_hooks_click_reaches_the_wired_host_callback(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let calls = Rc::new(RefCell::new(0usize));
        let recorder = calls.clone();
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default())
                .on_install_hooks(move || *recorder.borrow_mut() += 1)
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();

        let general = cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();

        let install = cx
            .debug_bounds("general-install-hooks")
            .expect("Install Hooks renders");
        cx.simulate_click(install.center(), Modifiers::none());
        cx.run_until_parked();

        assert_eq!(*calls.borrow(), 1, "the click reaches the host once");
        assert!(
            cx.debug_bounds("general-install-hooks-status").is_some(),
            "an in-flight line appears once the install is handed off"
        );
        assert!(
            cx.debug_bounds("general-install-hooks-report").is_none(),
            "no report yet — the host has not answered"
        );
    }

    /// Unwired, Install Hooks must not look wired — muted and inert, the
    /// same dead-control-avoidance convention Install Skill follows.
    #[gpui::test]
    async fn install_hooks_renders_muted_and_inert_when_unwired(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let window =
            cx.add_window(|_window, cx| Settings::with_snapshot(cx, SettingsSnapshot::default()));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();

        let general = cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();

        let install = cx
            .debug_bounds("general-install-hooks")
            .expect("Install Hooks still renders, muted");
        cx.simulate_click(install.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("general-install-hooks-status").is_none(),
            "an unwired click hands nothing off, so it claims nothing"
        );
    }

    /// The host's per-agent outcome replaces the in-flight line: the user
    /// reads where each agent's hooks went (or why they did not), not a
    /// permanent "installing…".
    #[gpui::test]
    async fn install_hooks_report_replaces_the_in_flight_line(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default()).on_install_hooks(|| {})
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();
        let settings =
            cx.update(|window, _| window.root::<Settings>().flatten().expect("settings root"));

        let general = cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();
        let install = cx
            .debug_bounds("general-install-hooks")
            .expect("Install Hooks renders");
        cx.simulate_click(install.center(), Modifiers::none());
        cx.run_until_parked();

        settings.update(&mut cx, |settings, cx| {
            settings.set_hooks_install_report(
                Some("Claude Code: /home/me/.claude/settings.json".into()),
                cx,
            );
        });
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("general-install-hooks-report").is_some(),
            "the host's report renders under the button"
        );
        assert!(
            cx.debug_bounds("general-install-hooks-status").is_none(),
            "the in-flight line is gone once the host has answered"
        );
    }

    /// The sirioctl card, once the host has reported: the copy's place, the
    /// login PATH's verdict as words, and Install in PATH, which hands the
    /// job to the host once. The verdict is read back through the clipboard,
    /// the way every selectable row is proven.
    #[gpui::test]
    async fn cli_card_reports_a_link_off_the_login_path(cx: &mut gpui::TestAppContext) {
        let installs = Rc::new(Cell::new(0usize));
        let recorder = installs.clone();
        let (settings, _, cx) = crate::text_selection::testing::host(cx, move |_, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default())
                .on_install_cli(move || recorder.set(recorder.get() + 1))
        });
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();

        let path_line = "Linked at /home/me/.local/bin/sirioctl, but your login shell does not \
                         search /home/me/.local/bin";
        settings.update(cx, |settings, cx| {
            settings.set_cli_status(
                Some(CliStatus {
                    stable_path: "/home/me/.local/share/Sirio/bin/sirioctl".into(),
                    version_line: "Same build as Sirio".into(),
                    path_line: path_line.into(),
                }),
                cx,
            );
        });
        cx.run_until_parked();

        let general = cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();

        assert_eq!(
            crate::text_selection::testing::copy_span(cx, "settings-cli-link", px(1.0)).as_deref(),
            Some(path_line),
            "the link row says where the link is and why the login shell will not find it"
        );

        let install = cx
            .debug_bounds("general-install-cli")
            .expect("Install in PATH renders");
        cx.simulate_click(install.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(installs.get(), 1, "the click reaches the host once");
    }

    /// Install in PATH starts one job per click that the host hears, and a
    /// click while that job runs starts none: the button is disabled then, and
    /// the handler refuses too, so a click that races the redraw cannot start
    /// a second job.
    #[gpui::test]
    async fn cli_install_click_while_running_starts_one_job(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let starts = Rc::new(Cell::new(0usize));
        let recorder = starts.clone();
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default())
                .on_install_cli(move || recorder.set(recorder.get() + 1))
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();
        let settings =
            cx.update(|window, _| window.root::<Settings>().flatten().expect("settings root"));

        settings.update(&mut cx, |settings, cx| settings.install_cli_clicked(cx));
        settings.update(&mut cx, |settings, cx| settings.install_cli_clicked(cx));
        cx.run_until_parked();
        assert_eq!(
            starts.get(),
            1,
            "a second click while the job runs is ignored"
        );

        settings.update(&mut cx, |settings, cx| {
            settings.set_cli_status(None, cx);
            settings.install_cli_clicked(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            starts.get(),
            2,
            "once the host has reported, a click starts a job"
        );
    }

    /// F-SET-14: clicking a provider card's Add Account button hands the
    /// host that provider's stable id — the seam this app can honestly
    /// offer, since it never holds isolated per-provider credentials of
    /// its own (see [`Settings::on_manage_account`]'s field doc).
    #[gpui::test]
    async fn manage_account_click_reaches_the_wired_host_callback_with_the_providers_id(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let calls = Rc::new(RefCell::new(Vec::<&'static str>::new()));
        let recorder = calls.clone();
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default())
                .on_manage_account(move |provider_id| recorder.borrow_mut().push(provider_id))
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        let add_codex = cx
            .debug_bounds("add-codex-account")
            .expect("Codex card's Add Account renders");
        cx.simulate_click(add_codex.center(), Modifiers::none());
        cx.run_until_parked();

        assert_eq!(
            calls.borrow().as_slice(),
            ["codex"],
            "the click hands the host the Codex card's own stable id, not another card's"
        );
    }

    /// The pending login renders a Cancel action which clears the surface.
    #[gpui::test]
    async fn add_account_in_flight_renders_signing_in_and_cancel(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let window =
            cx.add_window(|_window, cx| Settings::with_snapshot(cx, SettingsSnapshot::default()));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("cancel-claude-account").is_none(),
            "no Cancel renders before any login starts"
        );

        let settings_entity =
            cx.update(|window, _cx| window.root::<Settings>().flatten().expect("settings root"));
        cx.update(|window, cx| {
            let settings = window.root::<Settings>().flatten().expect("settings root");
            settings.update(cx, |this, cx| {
                this.account_login_pending = Some(ProviderKind::Claude);
                cx.notify();
            });
        });
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("add-claude-account").is_none(),
            "Add Account is replaced while a login is pending"
        );
        assert!(
            cx.debug_bounds("account-login-pending-Claude Code")
                .is_some(),
            "the Signing in… indicator renders"
        );
        let cancel = cx
            .debug_bounds("cancel-claude-account")
            .expect("Cancel renders while a login is pending");

        cx.simulate_click(cancel.center(), Modifiers::none());
        cx.run_until_parked();

        assert!(
            cx.debug_bounds("cancel-claude-account").is_none(),
            "Cancel clears the pending state"
        );
        assert!(
            cx.debug_bounds("add-claude-account").is_some(),
            "Add Account re-renders once the login is canceled"
        );
        let message =
            cx.update(|_window, cx| settings_entity.read(cx).account_action_error.clone());
        assert_eq!(
            message,
            Some((ProviderKind::Claude, "Sign-in canceled".to_string())),
            "the card explains why sign-in stopped"
        );
    }

    /// P58, F-SET-04/05/06/07: every General-screen control must flow into
    /// the persistence contract — the snapshot the host saves on `on_change`.
    /// Before P58 these values were drawn, clamped, and dropped on quit;
    /// this test proves each toggle and stepper lands in the snapshot and
    /// reaches the host callback with the flipped value.
    #[gpui::test]
    async fn general_surface_settings_flow_into_the_persistence_contract(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let changes = Rc::new(RefCell::new(Vec::<SettingsSnapshot>::new()));
        let recorder = changes.clone();
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default())
                .on_change(move |snapshot| recorder.borrow_mut().push(snapshot))
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let general = cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();

        // Resume agent sessions: on by default, flip it off.
        let target = cx
            .debug_bounds("general-resume-sessions")
            .expect("resume toggle renders")
            .center();
        cx.simulate_click(target, Modifiers::none());
        cx.run_until_parked();
        // Auto-rename tabs: off by default, flip it on.
        let target = cx
            .debug_bounds("general-auto-naming")
            .expect("auto-naming toggle renders")
            .center();
        cx.simulate_click(target, Modifiers::none());
        cx.run_until_parked();
        // Limit stored chats: on by default, flip it off.
        let target = cx
            .debug_bounds("general-chat-history")
            .expect("chat-history toggle renders")
            .center();
        cx.simulate_click(target, Modifiers::none());
        cx.run_until_parked();
        // Limit mounted worktrees: off by default, flip it on.
        let target = cx
            .debug_bounds("general-mounted-worktrees")
            .expect("mounted-worktrees toggle renders")
            .center();
        cx.simulate_click(target, Modifiers::none());
        cx.run_until_parked();
        // Steppers: retention 100 -> 101, mounted 6 -> 7.
        let target = cx
            .debug_bounds("general-chat-retention-increment")
            .expect("retention stepper renders")
            .center();
        cx.simulate_click(target, Modifiers::none());
        cx.run_until_parked();
        let target = cx
            .debug_bounds("general-mounted-count-increment")
            .expect("mounted stepper renders")
            .center();
        cx.simulate_click(target, Modifiers::none());
        cx.run_until_parked();

        let snapshot = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .snapshot()
        });
        assert!(!snapshot.resume_agent_sessions);
        assert!(snapshot.auto_naming);
        assert!(!snapshot.limit_chat_history);
        assert_eq!(snapshot.chat_retention, 101);
        assert!(snapshot.limit_mounted_worktrees);
        assert_eq!(snapshot.mounted_worktrees, 7);

        // The host callback received every change with the same values the
        // surface shows — nothing is report-only anymore.
        let recorded = changes.borrow();
        assert_eq!(recorded.len(), 6, "one on_change per control");
        assert!(!recorded[0].resume_agent_sessions);
        assert!(recorded[1].auto_naming);
        assert!(!recorded[2].limit_chat_history);
        assert!(recorded[3].limit_mounted_worktrees);
        assert_eq!(recorded[4].chat_retention, 101);
        assert_eq!(recorded[5].mounted_worktrees, 7);
    }

    /// P58, F-SET-05: the summarizer picker is disabled while auto-naming
    /// is off and enabled once it is on, and a chosen agent lands in the
    /// persistence contract. Before P58 the button was a literal no-op.
    #[gpui::test]
    async fn summarizer_picker_is_gated_on_auto_naming_and_selects(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let window =
            cx.add_window(|_window, cx| Settings::with_snapshot(cx, SettingsSnapshot::default()));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let general = cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();

        // Auto-naming is off: the trigger draws muted and refuses to open.
        let trigger = cx
            .debug_bounds("general-summarizer")
            .expect("the summarizer trigger renders");
        cx.simulate_click(trigger.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("summarizer-popover").is_none(),
            "the picker does not open while auto-naming is off"
        );

        // Enable auto-naming; the trigger now opens the menu with all five
        // agents.
        let target = cx
            .debug_bounds("general-auto-naming")
            .expect("auto-naming toggle renders")
            .center();
        cx.simulate_click(target, Modifiers::none());
        cx.run_until_parked();
        let target = cx
            .debug_bounds("general-summarizer")
            .expect("summarizer trigger renders")
            .center();
        cx.simulate_click(target, Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("summarizer-popover").is_some(),
            "the picker opens while auto-naming is on"
        );
        for option_id in [
            "summarizer-option-claude",
            "summarizer-option-codex",
            "summarizer-option-opencode",
            "summarizer-option-pi",
            "summarizer-option-omp",
        ] {
            assert!(
                cx.debug_bounds(option_id).is_some(),
                "{option_id} is offered"
            );
        }

        // Choose Codex: the selection lands in the snapshot and the menu
        // closes.
        let target = cx
            .debug_bounds("summarizer-option-codex")
            .expect("codex option renders")
            .center();
        cx.simulate_click(target, Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("summarizer-popover").is_none(),
            "choosing an agent closes the menu"
        );
        let snapshot = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .snapshot()
        });
        assert_eq!(snapshot.summarizer_agent, SummarizerChoice::Codex);

        // Reopen the menu and dismiss it with Escape: the menu's own key
        // binding consumes the keystroke (it is focused), and the surface
        // asks for focus back so the shell's Escape keeps working after the
        // menu is gone.
        let target = cx
            .debug_bounds("general-summarizer")
            .expect("summarizer trigger renders")
            .center();
        cx.simulate_click(target, Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("summarizer-popover").is_some(),
            "the picker reopens"
        );
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("summarizer-popover").is_none(),
            "Escape closes the picker menu — the menu's scoped binding beats
            the shell's global one while it holds focus"
        );
    }

    /// P58, F-SET-10: "Refresh now" re-runs provider discovery — the cards
    /// re-read the local credential files instead of keeping whatever they
    /// were pinned to. A pinned, obviously-wrong state is replaced by a
    /// fresh read, which is exactly what the button's handler must do.
    #[gpui::test]
    async fn refresh_now_re_runs_provider_discovery(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let pinned = ProviderAccountStates {
            claude: ProviderAccountStatus::from_account_state(LocalAccountState::SignedIn),
            codex: ProviderAccountStatus::from_account_state(LocalAccountState::SignedIn),
            opencode_go: ProviderAccountStatus::from_account_state(LocalAccountState::SignedIn),
            ollama_cloud: ProviderAccountStatus::from_account_state(LocalAccountState::SignedIn),
        };
        let window = cx.add_window(|_window, cx| {
            Settings::with_snapshot(cx, SettingsSnapshot::default()).with_account_states(pinned)
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        let refresh = cx
            .debug_bounds("refresh-claude-now")
            .expect("Refresh now renders on the Claude card");
        cx.simulate_click(refresh.center(), Modifiers::none());
        cx.run_until_parked();

        let rendered = cx.update(|window, cx| {
            window
                .root::<Settings>()
                .flatten()
                .expect("settings root")
                .read(cx)
                .provider_accounts
                .clone()
        });
        assert_eq!(
            rendered,
            ProviderAccountStates::discovered(),
            "Refresh now replaces the shown states with a fresh disk read"
        );
    }

    /// F-SET-19 / F-SET-20: the Appearance screen's real controls drive
    /// the snapshot — clicking the Light segment flips the theme mode,
    /// the translucency toggle flips the flag, and the interface font
    /// stepper increments the persisted value.
    #[gpui::test]
    async fn appearance_controls_drive_theme_translucency_and_font_size(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let window =
            cx.add_window(|_window, cx| Settings::with_snapshot(cx, SettingsSnapshot::default()));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();

        let settings =
            cx.update(|window, _| window.root::<Settings>().flatten().expect("settings root"));

        // Open the Appearance section the way a user does.
        let appearance = cx
            .debug_bounds("settings-category-Appearance")
            .expect("Appearance is offered as a category");
        cx.simulate_click(appearance.center(), Modifiers::none());
        cx.run_until_parked();

        // Light: the second segment of the theme control.
        let light = cx
            .debug_bounds("appearance-theme-1")
            .expect("the theme segment control offers three choices");
        cx.simulate_click(light.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            settings.read_with(&cx.cx, |settings, _| settings.snapshot().theme),
            ThemeMode::Light,
            "clicking the Light segment flips the theme mode"
        );

        // Translucency: the toggle flips from its default.
        let toggle = cx
            .debug_bounds("appearance-translucency")
            .expect("the translucency toggle is drawn");
        cx.simulate_click(toggle.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            settings.read_with(&cx.cx, |settings, _| settings.translucency),
            "clicking the toggle turns translucency on"
        );
        // F-SET-20: the flag must also leave the surface — SettingsSnapshot
        // now has a `translucency` field, so the emitted payload carries it
        // rather than trapping the value inside this view.
        assert!(
            settings.read_with(&cx.cx, |settings, _| settings.snapshot().translucency),
            "the emitted snapshot carries the translucency flag, not just the internal field"
        );

        // Interface font size: the stepper increments 13 to 14.
        let increment = cx
            .debug_bounds("interface-font-size-increment")
            .expect("the interface font stepper is drawn");
        cx.simulate_click(increment.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            settings.read_with(&cx.cx, |settings, _| settings
                .snapshot()
                .interface_font_size),
            14,
            "the + half of the stepper raises the interface font size"
        );
        assert_eq!(
            cx.update(|_, cx| Theme::get(cx).typography.ui_size),
            px(14.0),
            "the interface font size updates the shared typography"
        );
    }

    /// A debug selector built at run time; the test process is short-lived.
    fn leak(selector: String) -> &'static str {
        Box::leak(selector.into_boxed_str())
    }

    /// Sets the interface font size through the method the Appearance
    /// stepper calls, and draws the settings window again at it.
    fn set_interface_size(cx: &mut VisualTestContext, settings: &Entity<Settings>, size: i32) {
        settings.update(&mut cx.cx, |settings, cx| {
            settings.set_interface_font_size(size, cx)
        });
        cx.run_until_parked();
    }

    /// As the interface font grows the "Base color" label keeps its one line,
    /// at 12, 13 and 18. At 12 and 13 the last swatch also stays inside the
    /// row: in the test font the nine swatches alone fit the row there but
    /// the label and the swatches do not, so without wrapping the swatches
    /// would be pushed out of it. At 18 the test font makes the swatches
    /// wider than the row, so only the label is checked; the screenshot
    /// sweep covers the real font.
    #[gpui::test]
    async fn base_color_label_stays_on_one_line_as_the_interface_font_grows(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let window =
            cx.add_window(|_window, cx| Settings::with_snapshot(cx, SettingsSnapshot::default()));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1000.0), px(700.0)));
        cx.run_until_parked();
        let settings =
            cx.update(|window, _| window.root::<Settings>().flatten().expect("settings root"));
        let appearance = cx
            .debug_bounds("settings-category-Appearance")
            .expect("Appearance is offered as a category");
        cx.simulate_click(appearance.center(), Modifiers::none());
        cx.run_until_parked();

        for size in [12, 13, 18] {
            set_interface_size(&mut cx, &settings, size);
            // "Appearance" is one short word in the same row style: its
            // label height is what one line measures at this size.
            let one_line = cx
                .debug_bounds("settings-row-label-Appearance")
                .expect("the theme row label is drawn")
                .size
                .height;
            let label = cx
                .debug_bounds("settings-row-label-Base color")
                .expect("the Base color label is drawn");
            assert!(
                label.size.height < one_line * 1.5,
                "size {size}: the Base color label is {:?} tall, one line is {one_line:?}",
                label.size.height
            );
            if size <= 13 {
                let row = cx
                    .debug_bounds("settings-appearance-base-color-row")
                    .expect("the Base color row is drawn");
                let last = cx
                    .debug_bounds(leak(format!(
                        "appearance-base-color-{}",
                        SEGMENTED_BASE_COLOR.len() - 1
                    )))
                    .expect("the last base colour swatch is drawn");
                assert!(
                    last.right() <= row.right() && last.bottom() <= row.bottom(),
                    "size {size}: the last swatch {last:?} sticks out of its row {row:?}"
                );
            }
        }
    }

    /// Every settings category title ends inside its item, left of the item's
    /// horizontal padding, as the interface font grows.
    #[gpui::test]
    async fn category_titles_fit_their_column_as_the_interface_font_grows(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        let window =
            cx.add_window(|_window, cx| Settings::with_snapshot(cx, SettingsSnapshot::default()));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1000.0), px(700.0)));
        cx.run_until_parked();
        let settings =
            cx.update(|window, _| window.root::<Settings>().flatten().expect("settings root"));

        // The item's own horizontal padding, `.px(px(10.0))` in
        // `render_categories`.
        let item_padding = px(10.0);
        // 13 is left out: the test font is wider than any installed one, and
        // "Language Servers" does not fit the default column in it (it does
        // in the real one). 12 shares the default's column, 18 is the case
        // that overflowed.
        for size in [12, 18] {
            set_interface_size(&mut cx, &settings, size);
            for category in SettingsCategory::ALL {
                let item = cx
                    .debug_bounds(leak(format!("settings-category-{category:?}")))
                    .expect("the category item is drawn");
                let title = cx
                    .debug_bounds(leak(format!("settings-category-title-{category:?}")))
                    .expect("the category title is drawn");
                assert!(
                    title.right() <= item.right() - item_padding,
                    "size {size}: {category:?} title {title:?} overflows its item {item:?}"
                );
            }
        }
    }

    /// The Editor screen's controls drive every `EditorPrefs` field: eight
    /// switches, the line-number and cursor-shape groups, and the ruler
    /// column and tab size fields. A number field is clamped into its range
    /// on Enter, and it takes no typing while the ruler is off.
    #[gpui::test]
    async fn the_editor_page_changes_every_preference_through_its_controls(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            Theme::init(cx);
            crate::ely::init(cx);
        });
        let window =
            cx.add_window(|_window, cx| Settings::with_snapshot(cx, SettingsSnapshot::default()));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        // The page is taller than the default test window; a control outside
        // the window's hit-test bounds takes no click, so the test grows it.
        cx.simulate_resize(gpui::size(px(1100.0), px(3200.0)));
        cx.run_until_parked();

        let settings =
            cx.update(|window, _| window.root::<Settings>().flatten().expect("settings root"));
        click_editor_control(&mut cx, "settings-category-Editor");

        let mut expected = editor_prefs(&settings, &mut cx);
        click_editor_control(&mut cx, "settings-editor-ruler-column");
        cx.simulate_keystrokes(SELECT_ALL);
        cx.simulate_input("120");
        cx.simulate_keystrokes("enter");
        assert_eq!(
            editor_prefs(&settings, &mut cx),
            expected,
            "the ruler column takes no typing while the ruler is off"
        );

        let switches: [(&str, EditorFlag); 8] = [
            ("settings-editor-minimap", |prefs| &mut prefs.minimap),
            ("settings-editor-sticky-scroll", |prefs| &mut prefs.sticky_scroll),
            ("settings-editor-indent-guides", |prefs| &mut prefs.indent_guides),
            ("settings-editor-rainbow-brackets", |prefs| &mut prefs.rainbow_brackets),
            ("settings-editor-code-lens", |prefs| &mut prefs.code_lens),
            ("settings-editor-inlay-hints", |prefs| &mut prefs.inlay_hints),
            ("settings-editor-whitespace", |prefs| &mut prefs.whitespace),
            ("settings-editor-ruler", |prefs| &mut prefs.ruler),
        ];
        for (selector, flag) in switches {
            let turned = !*flag(&mut expected);
            click_editor_control(&mut cx, selector);
            *flag(&mut expected) = turned;
            assert_eq!(
                editor_prefs(&settings, &mut cx),
                expected,
                "{selector} flips its own preference and nothing else"
            );
        }

        click_editor_control(&mut cx, "toggle relative");
        expected.line_numbers = EditorLineNumbers::Relative;
        click_editor_control(&mut cx, "toggle block");
        expected.cursor_shape = EditorCursorShape::Block;
        assert_eq!(editor_prefs(&settings, &mut cx), expected);

        click_editor_control(&mut cx, "settings-editor-ruler-column");
        cx.simulate_keystrokes(SELECT_ALL);
        cx.simulate_input("120");
        cx.simulate_keystrokes("enter");
        expected.ruler_column = 120;
        assert_eq!(editor_prefs(&settings, &mut cx), expected);

        click_editor_control(&mut cx, "settings-editor-tab-size");
        cx.simulate_keystrokes(SELECT_ALL);
        cx.simulate_input("99");
        cx.simulate_keystrokes("enter");
        expected.tab_size = 16;
        assert_eq!(
            editor_prefs(&settings, &mut cx),
            expected,
            "a tab size above its range is clamped to the top of it"
        );
        cx.simulate_keystrokes(SELECT_ALL);
        cx.simulate_input("2");
        cx.simulate_keystrokes("enter");
        expected.tab_size = 2;
        assert_eq!(editor_prefs(&settings, &mut cx), expected);
    }

    /// The Editor page's switches, each with the flag it writes.
    type EditorFlag = fn(&mut EditorPrefs) -> &mut bool;

    /// Select-all as the platform spells it, to replace a number field's text.
    const SELECT_ALL: &str = if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    };

    fn click_editor_control(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("the editor page draws {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }

    fn editor_prefs(settings: &Entity<Settings>, cx: &mut VisualTestContext) -> EditorPrefs {
        settings.read_with(&cx.cx, |settings, _| settings.snapshot().editor)
    }

    // The shell's Escape contract (F-SET-02), tested with a faithful host
    // instead of the real workspace: the real shell's harness cannot run in
    // this test scheduler (its control poll loop does real filesystem work,
    // which the deterministic scheduler flags — the quarantined palette-test
    // family). This host replicates exactly the workspace's three pieces:
    // the global `escape` binding, an action handler on the host root, and
    // requesting the surface's focus when it opens.
    actions!(settings_escape_harness, [EscapeClosesSurface]);

    struct EscapeHost {
        settings: Entity<Settings>,
        closed: Rc<Cell<bool>>,
    }

    impl Render for EscapeHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let closed = self.closed.clone();
            div()
                .size_full()
                .on_action(move |_: &EscapeClosesSurface, _, _| {
                    closed.set(true);
                })
                .child(self.settings.clone())
        }
    }

    #[gpui::test]
    async fn shell_escape_closes_settings_through_the_focused_surface(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(|cx| {
            cx.bind_keys([KeyBinding::new("escape", EscapeClosesSurface, None)]);
        });
        let closed = Rc::new(Cell::new(false));
        let host_closed = closed.clone();
        let window = cx.add_window(|_window, cx| {
            let settings = cx.new(|cx| Settings::with_snapshot(cx, SettingsSnapshot::default()));
            EscapeHost {
                settings,
                closed: host_closed,
            }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let host = cx.update(|window, _| {
            window
                .root::<EscapeHost>()
                .flatten()
                .expect("escape host root")
        });

        // Without the surface focused, the global binding has no handler on
        // its dispatch path (the fallback path is the window's synthetic
        // root) — Escape is a no-op, exactly the defect F-SET-02 named.
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(
            !closed.get(),
            "before the surface is focused the action has no handler on the dispatch path"
        );

        // The host opens settings the way the workspace does: request the
        // surface's focus, then let the next frame land it.
        host.update(&mut cx, |host, cx| {
            host.settings.update(cx, |settings, cx| {
                settings.request_surface_focus();
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        let surface_focused = cx.update(|window, app| {
            host.read(app)
                .settings
                .read(app)
                .surface_focus
                .is_focused(window)
        });
        assert!(surface_focused, "the surface holds focus after the request");

        // Escape now reaches the host's handler through the focused
        // surface's dispatch path.
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(
            closed.get(),
            "with the surface focused, Escape dispatches the close action to the host"
        );
    }

    #[gpui::test]
    async fn shell_escape_does_not_close_while_the_picker_menu_is_focused(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(Theme::init);
        cx.update(|cx| {
            cx.bind_keys([KeyBinding::new("escape", EscapeClosesSurface, None)]);
        });
        let closed = Rc::new(Cell::new(false));
        let host_closed = closed.clone();
        let window = cx.add_window(|_window, cx| {
            let settings = cx.new(|cx| Settings::with_snapshot(cx, SettingsSnapshot::default()));
            EscapeHost {
                settings,
                closed: host_closed,
            }
        });
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let host = cx.update(|window, _| {
            window
                .root::<EscapeHost>()
                .flatten()
                .expect("escape host root")
        });
        host.update(&mut cx, |host, cx| {
            host.settings.update(cx, |settings, cx| {
                settings.request_surface_focus();
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();

        // Open the picker menu (auto-naming on first): the menu takes
        // focus, and its own scoped Escape binding resolves before the
        // shell's global one.
        let general = cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();
        let target = cx
            .debug_bounds("general-auto-naming")
            .expect("auto-naming toggle renders")
            .center();
        cx.simulate_click(target, Modifiers::none());
        cx.run_until_parked();
        let target = cx
            .debug_bounds("general-summarizer")
            .expect("summarizer trigger renders")
            .center();
        cx.simulate_click(target, Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("summarizer-popover").is_some(),
            "the picker menu is open"
        );

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("summarizer-popover").is_none(),
            "Escape closes the menu"
        );
        assert!(
            !closed.get(),
            "the menu's scoped binding consumed Escape — settings stays open"
        );

        // The menu handed focus back to the surface; the next Escape closes
        // settings through the host.
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(
            closed.get(),
            "after the menu closes, Escape reaches the shell's handler again"
        );
    }

    /// The detail column must scroll under the wheel.
    ///
    /// It did not. The column was a flex *row*, so the page it holds was
    /// stretched to the viewport's height by the default `align-items:
    /// stretch`; GPUI derives a scroller's `content_size` from its
    /// children's laid-out bounds (`div.rs`), so a page exactly as tall as
    /// the viewport yields `scroll_max == 0` and the wheel moves nothing.
    /// Everything below the fold was unreachable — which is why three
    /// tests in this file grow the window to click a control instead of
    /// scrolling to it.
    #[gpui::test]
    async fn the_detail_column_scrolls_under_the_wheel(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let window =
            cx.add_window(|_window, cx| Settings::with_snapshot(cx, SettingsSnapshot::default()));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        // Deliberately shorter than the AI Providers page: the four cards
        // do not fit, so there is something to scroll to.
        cx.simulate_resize(gpui::size(px(1100.0), px(600.0)));
        cx.run_until_parked();

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        let viewport = cx
            .debug_bounds("settings-detail-scroll")
            .expect("the scroll viewport is drawn");
        let page = cx
            .debug_bounds("settings-detail-page")
            .expect("the page is drawn");
        // Stated first because it is the failure that hides behind a dead
        // wheel: if the viewport is as tall as the page, nothing overflows
        // and there is no scrolling to test.
        assert!(
            viewport.size.height < page.size.height,
            "the viewport must be shorter than the page it shows: viewport              {:?}, page {:?}",
            viewport.size.height,
            page.size.height
        );
        let before = cx
            .debug_bounds("settings-provider-account-status-Claude Code")
            .expect("the first card is drawn");

        // A point over the detail column, clear of the category rail.
        let over = gpui::point(px(CATEGORY_WIDTH + 260.0), px(300.0));
        cx.simulate_mouse_move(over, None, Modifiers::none());
        cx.simulate_event(gpui::ScrollEvent {
            position: over,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-200.0))),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.run_until_parked();

        let after = cx
            .debug_bounds("settings-provider-account-status-Claude Code")
            .expect("the first card stays drawn after scrolling");
        assert!(
            after.origin.y < before.origin.y - px(50.0),
            "the wheel must move the detail column: the first card sat at \
             {:?} before the wheel and {:?} after",
            before.origin.y,
            after.origin.y
        );
    }

    #[gpui::test]
    async fn switching_settings_category_resets_the_detail_scroll(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        let window =
            cx.add_window(|_window, cx| Settings::with_snapshot(cx, SettingsSnapshot::default()));
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1100.0), px(600.0)));
        cx.run_until_parked();

        let general = cx
            .debug_bounds("settings-category-General")
            .expect("General category is offered");
        cx.simulate_click(general.center(), Modifiers::none());
        cx.run_until_parked();

        let viewport = cx
            .debug_bounds("settings-detail-scroll")
            .expect("the scroll viewport is drawn");
        let before = cx
            .debug_bounds("settings-version")
            .expect("the top of General is drawn");
        let over = gpui::point(px(CATEGORY_WIDTH + 260.0), px(300.0));
        cx.simulate_mouse_move(over, None, Modifiers::none());
        cx.simulate_event(gpui::ScrollEvent {
            position: over,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-200.0))),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.run_until_parked();
        let after = cx
            .debug_bounds("settings-version")
            .expect("the General content remains drawn after scrolling");
        assert!(
            after.origin.y < before.origin.y - px(50.0),
            "scrolling General must move its content: before {:?}, after {:?}",
            before.origin.y,
            after.origin.y
        );

        let providers = cx
            .debug_bounds("settings-category-AiProviders")
            .expect("AI Providers category is offered");
        cx.simulate_click(providers.center(), Modifiers::none());
        cx.run_until_parked();

        let first_provider = cx
            .debug_bounds("settings-provider-account-status-Claude Code")
            .expect("the first AI Provider card is drawn");
        assert!(
            first_provider.origin.y >= viewport.origin.y,
            "switching categories must return the detail column to its top: viewport {:?}, first provider {:?}",
            viewport.origin.y,
            first_provider.origin.y
        );
    }

    /// Presses at `press`, moves to `release` and lets go there, drawing a frame after each
    /// step as a display does: a list that shut on the press shows so before the release.
    fn press_and_release(
        cx: &mut VisualTestContext,
        press: gpui::Point<gpui::Pixels>,
        release: gpui::Point<gpui::Pixels>,
    ) {
        let frame = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        };
        cx.simulate_mouse_move(press, None, Modifiers::none());
        cx.simulate_mouse_down(press, gpui::MouseButton::Left, Modifiers::none());
        frame(cx);
        if release != press {
            cx.simulate_mouse_move(release, gpui::MouseButton::Left, Modifiers::none());
            frame(cx);
        }
        cx.simulate_mouse_up(release, gpui::MouseButton::Left, Modifiers::none());
        frame(cx);
    }

    /// The Font list picks on a click, as every menu does: a press on a row that slides off and
    /// lets go elsewhere, or over another row, picks nothing and leaves the list open, and the
    /// same row clicked near the list's right edge picks. (The list closes on an outside press
    /// through its own painted box, so no host box narrower than the list can steal that click.)
    #[gpui::test]
    async fn a_font_picks_on_a_click_not_on_a_press(cx: &mut gpui::TestAppContext) {
        cx.update(Theme::init);
        cx.update(crate::ely::init);
        let window =
            cx.add_window(|_window, cx| Settings::with_snapshot(cx, SettingsSnapshot::default()));
        let settings = window.root(cx).expect("the settings view");
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(1100.0), px(600.0)));
        cx.run_until_parked();
        let appearance = cx
            .debug_bounds("settings-category-Appearance")
            .expect("Appearance category is offered");
        cx.simulate_click(appearance.center(), Modifiers::none());
        cx.run_until_parked();

        let trigger = cx
            .debug_bounds("appearance-font")
            .expect("the Font select is drawn");
        press_and_release(&mut cx, trigger.center(), trigger.center());
        let list = cx
            .debug_bounds("option-list")
            .expect("a click on the trigger opens the list");
        let last = *FontPair::ALL.last().expect("the pairs");
        assert_ne!(last, FontPair::DEFAULT, "the last row is a change of font");
        let row = gpui::point(list.right() - px(6.0), list.bottom() - px(10.0));
        let corner = gpui::point(px(1090.0), px(590.0));

        press_and_release(&mut cx, row, corner);
        assert_eq!(
            settings.read_with(&cx, |settings, _| settings.font_pair),
            FontPair::DEFAULT,
            "a press that let go away from the row picked it"
        );
        assert!(
            cx.debug_bounds("option-list").is_some(),
            "the list stays open after a press that let go elsewhere"
        );

        let middle = gpui::point(list.right() - px(6.0), list.center().y);
        press_and_release(&mut cx, row, middle);
        assert_eq!(
            settings.read_with(&cx, |settings, _| settings.font_pair),
            FontPair::DEFAULT,
            "a press on one row that let go over another picked one of them"
        );
        assert!(
            cx.debug_bounds("option-list").is_some(),
            "the list stays open after a press that let go over another row"
        );

        press_and_release(&mut cx, row, row);
        assert_eq!(
            settings.read_with(&cx, |settings, _| settings.font_pair),
            last,
            "a click on the row picks it"
        );
        assert!(
            cx.debug_bounds("option-list").is_none(),
            "the list closes on the pick"
        );
    }
}
