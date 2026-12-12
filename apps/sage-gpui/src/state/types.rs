//! Public state types and bounded-capacity constants for `WorkbenchState`.

use sage_acp_store::AcpChatPage;
use sage_domain::resource::ResourceRef;
use sage_ui_model::{ChatViewModel, ChatViewModelCache};

pub const MAX_TOASTS: usize = 5;
pub const MAX_EDITOR_TABS: usize = 32;
pub const MAX_QUEUED_PROMPTS: usize = 16;
pub const MAX_QUEUED_CHATS: usize = 32;
pub const MAX_CONTEXT_CHIPS: usize = 8;
pub const MAX_DONE_CHATS: usize = 200;

/// Left 48px icon rail active destination (`Sidebar.dc.html`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarRailTab {
    #[default]
    Home,
    Recent,
    Projects,
    Archived,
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

/// Right-pane disposable lens in Agent mode (`R01–R12`, never a workbench tab kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RightPaneLens {
    #[default]
    Changes,
    File,
    Preview,
    Artifacts,
    NewTab,
}

/// Inline context chip attached to a chat's composer (`C02`, `R04` diff comments, DOM inspect).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerContextChip {
    pub id: String,
    pub label: String,
    pub payload: String,
}

/// Composer attachment tile (`C16`: image, file, or pasted text block).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerAttachment {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub content: String,
}

/// Stable-ID queued follow-up prompt waiting for the active turn to finish (`C08`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedPrompt {
    pub id: u64,
    pub text: String,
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
        title_suffix: String,
    },
    Settings,
}

#[derive(Debug, Clone)]
pub struct EditorTab {
    pub id: String,
    pub title: String,
    pub kind: EditorTabKind,
}

/// Transient modal overlays owned by the shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveOverlay {
    QuickOpen,
    CommandPalette,
    ChatSearch,
    SettingsModal,
    Overview,
}

#[derive(Debug, Clone)]
pub struct ToastMessage {
    pub id: u64,
    pub message: String,
    pub is_error: bool,
}

/// Cached ACP projection + `sage-ui-model` view-model for a visible chat (bounded to visible panes).
pub struct LoadedChat {
    pub page: AcpChatPage,
    pub cache: ChatViewModelCache,
    pub view: ChatViewModel,
}
