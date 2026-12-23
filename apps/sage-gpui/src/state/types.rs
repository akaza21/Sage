//! Public state types and bounded-capacity constants for `WorkbenchState`.

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_store::AcpChatPage;
use sage_domain::resource::ResourceRef;
use sage_ui_model::{ChatViewModel, ChatViewModelCache};
use sage_workbench_store::EditorPlace;

use crate::runtime::VoiceProgressDto;

#[path = "subagent_types.rs"]
mod subagent_types;
pub use subagent_types::*;

pub const MAX_TOASTS: usize = 5;
pub const MAX_EDITOR_TABS: usize = 32;
pub const MAX_QUEUED_PROMPTS: usize = 16;
pub const MAX_QUEUED_CHATS: usize = 32;
pub const MAX_CONTEXT_CHIPS: usize = 8;
pub const MAX_CHAT_SELECTIONS: usize = 64;

/// Grouped Settings pages (`General` / `Agent` / `Editor`) shared across Settings, Composer, and Sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    Surface,
    Shortcuts,
    Resources,
    Data,
    Harnesses,
    Chats,
    Voice,
    Browser,
    Passwords,
    Editor,
}

/// Specific sub-destination when opening `SettingsSection::Browser` from the browser menu (`P3-7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserSettingsTarget {
    General,
    History,
    ClearData,
}

/// Per-chat harness, model, thinking effort, and access mode selection (prevents split-pane
/// and chat-switch clobbering across concurrent chats).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatComposerSelection {
    pub harness_id: Option<String>,
    pub model_id: Option<String>,
    pub effort: Option<String>,
    pub access_mode: Option<SessionAccessMode>,
}

/// Original raw draft + attachments held while an async prompt send is in flight so
/// `SendFailed` restores the user's exact draft and images intact.
#[derive(Debug, Clone)]
pub struct PendingSendSnapshot {
    pub raw_draft: String,
    pub attachments: Vec<ComposerAttachment>,
    pub chips: Vec<ComposerContextChip>,
}

/// Reactive offline voice download and live dictation status projected into Settings and Composer.
#[derive(Debug, Clone, Default)]
pub struct VoiceUiState {
    pub downloading: bool,
    pub progress: Option<VoiceProgressDto>,
    pub error: Option<String>,
    pub dictating_chat_id: Option<String>,
    pub partial_text: String,
    pub stable_partial_text: String,
    pub unstable_tail_text: String,
    pub stopping: bool,
    pub status_rev: u64,
}

/// Command queued by interactive harness sign-in for Sage's integrated Terminal dock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingTerminalCommand {
    pub command: String,
    pub hint: String,
}

/// Left 48px icon rail active destination (`Sidebar.dc.html`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarRailTab {
    #[default]
    Home,
    Recent,
    Projects,
    Archived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SurfacePage {
    #[default]
    Now,
    Threads,
    Projects,
    Recents,
    Archive,
    Apps,
    Settings,
}

/// Sidebar chat grouping mode (`S09`, `S11`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarGroupBy {
    #[default]
    Project,
    Status,
    None,
}

/// Sidebar chat ordering mode (`S09`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarSortBy {
    #[default]
    LastUpdated,
    Manual,
}

/// Orders sidebar chats according to `sort_by` (`LastUpdated`: newest first;
/// `Manual`: persisted `position` ascending with recency tie-breaker).
pub fn sort_rail_chats<T>(
    items: &mut [T],
    sort_by: SidebarSortBy,
    chat_of: impl Fn(&T) -> &sage_domain::project::AgentRailChat,
) {
    match sort_by {
        SidebarSortBy::LastUpdated => {
            items.sort_by_key(|item| std::cmp::Reverse(chat_of(item).updated_at));
        }
        SidebarSortBy::Manual => {
            items.sort_by_key(|item| {
                let chat = chat_of(item);
                (chat.position, std::cmp::Reverse(chat.updated_at))
            });
        }
    }
}

/// Target artifact to focus when opening the Right Pane Artifacts lens from an inline card or event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingArtifactFocus {
    Id(String),
    DiagramSource(String),
}

/// Durable metadata for one project-scoped right-pane browser tab (`BP-0`), retained across
/// freeze, unload, project switches, and app restarts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BrowserTabMeta {
    pub id: u64,
    pub project_id: Option<String>,
    pub url: Option<String>,
    pub title: Option<String>,
    pub pinned_app_id: Option<String>,
    pub lifecycle_state: crate::browser::lifecycle::BrowserTabState,
    pub audible: bool,
    pub muted: bool,
    pub loading: bool,
    pub is_active: bool,
}

#[derive(Default)]
pub struct BrowserTabMetaPatch {
    pub url: Option<String>,
    pub title: Option<String>,
    pub pinned_app_id: Option<Option<String>>,
    pub audible: Option<bool>,
    pub muted: Option<bool>,
    pub loading: Option<bool>,
    pub lifecycle_state: Option<crate::browser::BrowserTabState>,
}

/// Active hovered pinned-app icon in the left icon rail (`T1.5` cycle-free hover signal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoveredRailPinnedApp {
    pub app_id: String,
    pub url: String,
    pub origin: String,
    pub scope: sage_workbench_store::PinnedAppScope,
}

/// Right-pane disposable lens in Agent mode (`R01–R12`, never a workbench tab kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RightPaneLens {
    #[default]
    Changes,
    Files,
    Browser(u64),
    Artifacts,
    Terminal,
    NewTab,
    /// Read-only subagent transcript tab keyed into `WorkbenchState::right_pane_subagents`.
    Subagent(u64),
}

/// Origin surface of a staged composer citation chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CitationSource {
    Transcript,
    Artifact,
}

/// Structured metadata for a highlighted quote and optional comment staged in the composer.
#[derive(Debug, Clone, PartialEq)]
pub struct ComposerCitationMeta {
    pub source: CitationSource,
    pub quote: String,
    pub comment: Option<String>,
    pub source_label: Option<String>,
    /// Scoped transcript item/segment key (`item_id` or `item_id#sN`) so Blue marks and dedupe
    /// never collide across distinct assistant messages.
    pub message_id: Option<String>,
    /// Source artifact ID for `CitationSource::Artifact` chips so clicking focuses the artifact.
    pub artifact_id: Option<String>,
    pub occurrence: usize,
    pub anchor_pos: Option<(f32, f32)>,
    /// Transcript scroll offset when `anchor_pos` was captured (used to detect stale coordinates).
    pub anchor_scroll_y: Option<f32>,
}

/// Inline context chip attached to a chat's composer (`C02`, `R04` diff comments, `N5` annotations).
#[derive(Debug, Clone)]
pub struct ComposerContextChip {
    pub id: String,
    pub label: String,
    pub payload: String,
    pub details: Vec<String>,
    pub images: Vec<(sage_acp_protocol::intent::ImageMediaType, Vec<u8>)>,
    pub thumbnails: Vec<std::sync::Arc<gpui::RenderImage>>,
    pub expanded: bool,
    pub citation: Option<ComposerCitationMeta>,
    pub dedupe_key: Option<String>,
}

/// Composer attachment tile (`C16`: real raster image with thumbnail/bytes, file, or pasted text).
#[derive(Debug, Clone)]
pub struct ComposerAttachment {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub content: String,
    pub byte_len: usize,
    pub image_media_type: Option<sage_acp_protocol::intent::ImageMediaType>,
    pub image_bytes: Option<Vec<u8>>,
    pub image_preview: Option<std::sync::Arc<gpui::Image>>,
}

/// Stable-ID pending follow-up prompt waiting to be read by the active turn (`C08`),
/// snapshotting the plan/access mode, harness/model/effort, and attached images.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedPrompt {
    pub id: u64,
    pub text: String,
    pub plan_mode: bool,
    pub access_mode: SessionAccessMode,
    pub harness_id: Option<String>,
    pub model_id: Option<String>,
    pub effort: Option<String>,
    pub images: Vec<(sage_acp_protocol::intent::ImageMediaType, Vec<u8>)>,
    pub steering: bool,
    pub held: bool,
}

/// Undo state for a recently archived chat (`S06`).
#[derive(Debug, Clone)]
pub struct ArchivedUndo {
    pub project_id: String,
    pub chat_id: String,
    pub title: String,
}

/// Left tool rail active panel in Editor mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditorRailTab {
    #[default]
    Explorer,
    Search,
    Git,
    Outline,
}

/// Strict Editor tab kinds (`File | Diff | Settings` — zero `review` tab kind per `AGENTS.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorTabKind {
    File {
        project_id: String,
        resource: ResourceRef,
        dirty: bool,
    },
    Diff {
        project_id: String,
        resource: ResourceRef,
    },
    Settings,
}

#[derive(Debug, Clone)]
pub struct EditorTab {
    pub id: String,
    pub title: String,
    pub kind: EditorTabKind,
    pub place: EditorPlace,
}

impl EditorTab {
    pub fn settings() -> Self {
        Self {
            id: "settings".into(),
            title: "Settings".into(),
            kind: EditorTabKind::Settings,
            place: EditorPlace::default(),
        }
    }
}

/// Transient modal overlays owned by the shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveOverlay {
    QuickOpen,
    CommandPalette,
    ChatSearch,
    Onboarding,
    ConfirmQuit,
}

#[derive(Debug, Clone)]
pub struct ToastMessage {
    pub id: u64,
    pub message: String,
    pub is_error: bool,
    pub in_progress: bool,
}

/// Cached ACP projection + `sage-ui-model` view-model for a visible chat (bounded to visible panes).
pub struct LoadedChat {
    pub page: AcpChatPage,
    pub cache: ChatViewModelCache,
    pub view: ChatViewModel,
}

/// Queued transcript jump from Artifacts `"Jump to message"` (`AR1`/`L5`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingChatJump {
    pub chat_id: String,
    pub turn_id: String,
    pub item_anchor_id: Option<String>,
}

/// Responsive Overview placement shared by the owning chat pane and the global toggles:
/// `collapsed` is written by the owning chat pane each frame when its column is too narrow to
/// dock Overview; `popover_open` is the transient floating popover shown under the chat
/// header's Overview toggle while collapsed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OverviewDock {
    pub collapsed: bool,
    pub popover_open: bool,
}

/// Origin Agent chat recorded when opening a file or review in Editor mode (`F1`).
#[derive(Debug, Clone, PartialEq)]
pub struct EditorOriginChat {
    pub project_id: String,
    pub chat_id: String,
    pub chat_title: String,
    pub scroll_y: Option<f32>,
    pub following: bool,
}

/// Item displayed inside the click-to-zoom Image & Diagram Lightbox overlay.
#[derive(Debug, Clone)]
pub struct LightboxImageItem {
    pub label: String,
    pub caption: String,
    pub data_url: Option<String>,
    pub resource: Option<sage_domain::resource::ResourceRef>,
    pub decoded: Option<std::sync::Arc<gpui::Image>>,
    pub render_image: Option<std::sync::Arc<gpui::RenderImage>>,
    /// `(source, is_raw_svg)` when the lightbox item represents a Mermaid or raw SVG diagram.
    pub diagram_source: Option<(String, bool)>,
    pub text_overlay: Option<std::sync::Arc<crate::mermaid::text_extract::DiagramTextOverlay>>,
    pub hit_index: Option<std::sync::Arc<crate::mermaid::hit_index::DiagramHitIndex>>,
}

/// Key identifying a lightbox hi-res raster `(index, source, dark, theme_fp, stage_w_bucket, stage_h_bucket, fit, zoom_q, crop_bucket_x, crop_bucket_y)`.
pub type LightboxHiResKey = (usize, String, bool, u32, u16, u16, bool, u16, i16, i16);

/// Cached hi-res raster for the currently displayed Lightbox diagram (`O1`).
#[derive(Debug, Clone)]
pub struct LightboxHiResDiagram {
    pub key: LightboxHiResKey,
    pub image: std::sync::Arc<gpui::RenderImage>,
    pub width: f32,
    pub height: f32,
    pub crop: Option<(f32, f32, f32, f32)>,
    pub text_overlay: Option<std::sync::Arc<crate::mermaid::text_extract::DiagramTextOverlay>>,
    pub hit_index: Option<std::sync::Arc<crate::mermaid::hit_index::DiagramHitIndex>>,
}

/// Active Image Lightbox overlay state (supports Prev/Next, arrow keys, `Esc`, mini-thumb strip).
#[derive(Debug, Clone)]
pub struct ImageLightboxState {
    pub images: Vec<LightboxImageItem>,
    pub active_index: usize,
    pub hi_res_diagram: Option<LightboxHiResDiagram>,
    pub hi_res_gen: u64,
    /// Shared atomic mirror of `hi_res_gen` checked on the background thread before rasterizing
    /// so superseded zoom steps skip unnecessary 32 MB SVG renders (`P3-4`).
    pub hi_res_gen_live: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

/// Single workbench navigation history entry supporting cross-project chats,
/// Agent sidebar rail views, Surface pages, and level switches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavHistoryEntry {
    Surface {
        page: SurfacePage,
    },
    AgentChat {
        project_id: String,
        chat_id: String,
        rail_tab: SidebarRailTab,
    },
    AgentRailView {
        rail_tab: SidebarRailTab,
    },
    Editor {
        project_id: Option<String>,
        tab_id: Option<String>,
    },
}

pub(crate) type DbArtifactsEntry = (
    String,
    String,
    u64,
    Vec<crate::agent::artifact_surface::ChatArtifact>,
    Vec<sage_core::artifacts::ArtifactAnnotation>,
);

/// Single state-owned active-chat artifact store & loader (`R5`/`X5`/`X8`), shared by Overview
/// and the right-pane Artifacts lens with zero duplicate loaders or caches.
#[derive(Default)]
pub(crate) struct OverviewArtifactsState {
    pub db: Option<DbArtifactsEntry>,
    pub older: Option<(
        String,
        String,
        Vec<crate::agent::artifact_surface::ChatArtifact>,
    )>,
    pub older_head_cursor: Option<sage_acp_protocol::intent::PageCursor>,
    pub next_older_cursor: Option<sage_acp_protocol::intent::PageCursor>,
    pub older_loaded_chat: Option<(String, String)>,
    pub older_requested_key: Option<(
        String,
        String,
        Option<sage_acp_protocol::intent::PageCursor>,
    )>,
    pub loading_older: bool,
    pub requested: Option<(String, String, u64)>,
    pub task: Option<gpui::Task<()>>,
    pub older_task: Option<gpui::Task<()>>,
}

impl OverviewArtifactsState {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Coalesced background refresh tasks for sidebar snapshots, git status, and streaming pages.
#[derive(Default)]
pub(super) struct AsyncRefreshState {
    pub last_rail_refresh: Option<std::time::Instant>,
    pub rail_refresh_task: Option<gpui::Task<()>>,
    pub rail_refresh_gen: u64,
    pub rail_refresh_in_flight: bool,
    /// The active project and generation of the Git snapshot held in `repositories`.
    pub repo_project: Option<String>,
    pub repo_generation: u64,
    pub threads: super::threads::Threads,
    pub last_chat_page_refresh: std::collections::HashMap<String, std::time::Instant>,
    pub chat_page_load_gen: std::collections::HashMap<String, u64>,
    pub pending_visible_chat_loads: Vec<(String, String)>,
    pub pending_chat_page_reloads: std::collections::HashMap<String, String>,
    pub chat_page_reload_task: Option<gpui::Task<()>>,
    pub dirty_browser_tab_ids: std::collections::HashSet<u64>,
    pub pending_browser_tab_ops: std::collections::VecDeque<super::browser_tab_writer::PersistOp>,
    pub browser_tab_persist_first_dirty: Option<std::time::Instant>,
    pub browser_tab_persist_task: Option<gpui::Task<()>>,
    pub browser_tab_writer: Option<super::browser_tab_writer::BrowserTabWriter>,
    pub pending_browser_unloads: Vec<u64>,
    pub pending_browser_popups: std::collections::HashMap<u64, crate::browser::AdoptedPopupHandle>,
    pub pruned_removed_project_tabs: bool,
    pub unsent: super::unsent_work::UnsentWork,
}

/// Return pill target when jumping from Overview's `Referenced Threads` to another chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferencedThreadReturn {
    pub project_id: String,
    pub chat_id: String,
    pub target_chat_id: String,
    pub title: String,
}
