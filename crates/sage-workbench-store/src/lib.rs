mod browser_credentials;
mod browser_history;
mod browser_pinned_apps;
mod chat;
mod chat_queries;
mod chat_queue;
mod chat_rows;
mod data_cleanup;
mod data_cleanup_stale;
mod delegation;
mod editor_persistence;
mod file_operations;
mod image_artifacts;
mod native_session_import;
mod notifications;
mod private_chat;
mod project_registry;
mod session_events;
mod settings_store;
mod side_chat_storage;
mod workbench;

#[cfg(test)]
pub(crate) mod test_db;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub use browser_credentials::{
    CredentialCounts, CredentialDb, CredentialDbError, CredentialRow, CredentialTransaction,
};
pub use browser_history::{
    Cursor, FrequentSite, HistoryDb, HistoryHighlights, MAX_HIGHLIGHTS, MAX_PAGE,
    MAX_PERSISTED_DOWNLOADS, MAX_REMOVE, MAX_SEARCH_CHARS, PersistedDownload, Visit, VisitPage,
    Write as HistoryWrite, Writer as HistoryWriter,
};
pub use browser_pinned_apps::PinnedAppError;
pub use browser_pinned_apps::store::PinnedAppStore;
pub use browser_pinned_apps::types::{
    FILE_NAME as PINNED_APPS_FILE_NAME, MAX_PINNED_APPS, PinnedAppAccess, PinnedAppIconKind,
    PinnedAppPatch, PinnedAppRecord, PinnedAppScope, canonical_origin as canonical_app_origin,
    default_access_for_url, is_sensitive_origin, sanitize_title as sanitize_pinned_app_title,
    validate_icon as validate_pinned_app_icon,
};
pub use chat::archive::delete::{ArchivedChatDeleteStore, is_archived_chat};
pub use chat::archive::{ArchivedThreadChat, ChatArchiveStore};
pub use chat::fork::{ChatForkStore, FORK_UNFINISHED, ForkChatError};
pub use chat::lifecycle::ChatRenameStore;
pub use chat::lifecycle::create::{ChatCreateStore, insert_new_chat};
pub use chat::move_chat::ChatMoveStore;
pub use chat::pin::ChatPinStore;
pub use chat::read_state::mark_read;
pub use chat::search::{
    ProjectChatSearchRequest, ProjectChatSearchResponse, ProjectChatSearchResult,
    READER_BUSY_TIMEOUT, search_project_chats, validate_chat_search_request,
};
pub use chat_queries::{
    active_turn_chat_ids, app_preview_session_admitted, chat_exists,
    chat_is_live_in_active_project, chat_tab_attached_at, chat_tab_exists, chat_title,
    missing_chat_ids, project_exists, project_root_ids, session_label_fields,
};
pub use chat_queue::{
    load_project_queued_prompts_store, replace_chat_queued_prompts_store,
    verify_queued_image_identity,
};
pub use chat_rows::validate_chat_identifier;
pub use data_cleanup::{CleanupOutcome, CleanupScope, DataCleanupStore, MAX_RELEASED_CHATS};
pub use data_cleanup_stale::{StaleChatStore, stale_scope};
pub use delegation::lifecycle::{
    CancelSubthreadOutcome, TransitionOutcome, TransitionRequest, acknowledge_subthread_generation,
    cancel_descendants_in_store, cancel_subthread_cascade, flush_last_progress_at,
    mark_descendants_orphaned, transition_subthread_state,
};
pub use delegation::reconcile::{
    ReconcileReport, RedispatchChild, list_queued_redispatch, reconcile_delegation_on_startup,
    reconcile_missing_delegation_parent_bindings,
};
pub use delegation::requests::{lookup_delegation_request, record_delegation_request};
pub use delegation::store::{
    CreateSubthreadInput, CreateSubthreadOutcome, CreatedSubthread, chat_delegation_depth,
    create_delegated_subthread,
};
pub use delegation::store_queries::{
    active_delegation_counts, active_descendant_chat_ids, chat_turn_snapshot,
    get_delegated_subthread, is_delegated_child_or_parent, list_delegated_subthreads,
    list_non_settled_subthreads, verify_parent_owns_child,
};
pub use delegation::store_read::{
    ReadSubthreadQuery, decode_cursor, encode_cursor, read_delegated_subthread_paged,
};
pub use delegation::wake_attach::{commit_attached_updates, peek_pending_attached_updates};
pub use delegation::wakes::{
    ChildGenerationRef, OfferWakeOutcome, OfferedWakeRecord, PendingWakeChild,
    collect_pending_wake_children, find_lost_reofferable_wake, load_deferred_wake,
    mark_wake_accepted, mark_wake_deferred, mark_wake_lost, offer_wake,
};
pub use delegation::{
    ChatTurnSnapshot, DelegatedSubthreadRead, DelegatedSubthreadSummary, DelegationStoreError,
    DelegationToolKind, DeliveryState, MAX_ACTIVE_CHILDREN_PER_PARENT, MAX_ACTIVE_DELEGATED_GLOBAL,
    MAX_DELEGATION_DEPTH, MAX_READ_OUTPUT_BYTES, MAX_SUBTHREADS_PER_PARENT,
    MAX_WAKES_PER_ROOT_LIFETIME, SubthreadAnswer, SubthreadEventSummary, SubthreadState,
    WaitReason, WakeDeliveryMode, WakeMode, WakeRecordState, WorkspaceMode,
};
pub use editor_persistence::replace_record::ReplaceRecordStore;
pub use editor_persistence::store::EditorBufferStore;
pub use file_operations::trash::{
    TrashIntentRecord, admit_trash_request, clear_trash_intent, load_trash_intent, load_trash_root,
    persist_trash_intent, settle_trash_commit, settle_trash_recovery,
};
pub use image_artifacts::{
    ingest_image, read_image_thumbnail, reconcile_image_artifacts, remove_pending_image,
    retire_sent_images, verify_image_reference, verify_image_references,
};
#[cfg(any(test, feature = "test-support"))]
pub use image_artifacts::{ingest_test_image, insert_test_image};
pub use native_session_import::ImportChatStore;
pub use notifications::receipts::{
    Event as ReceiptEvent, OpenChat as ReceiptOpenChat, claim as claim_notification_receipt,
    retire_pending as retire_pending_receipts, target as receipt_target,
};
pub use private_chat::{
    cleanup_empty as cleanup_empty_private_chats, create as create_private_chat,
    create_in_background as create_background_private_chat,
    require_movable_source as require_movable_private_source,
    require_user_target as require_user_move_target, set_project as set_private_chat_project,
};
pub use project_registry::create::{ProjectCreateStore, project_name};
pub use project_registry::{ProjectRegistryStore, active_project_id, folder_name, root_records};
pub use sage_images::encode_bgra_snapshot_jpeg;
pub use session_events::SessionEventStore;
#[cfg(any(test, feature = "test-support"))]
pub use session_events::store::legacy_welcome_fixture::seed_legacy_welcome;
pub use settings_store::SettingsStore;
pub use settings_store::access::SessionAccessModes;
pub use settings_store::agent_panel_preferences::{AgentPanelPreferences, SubagentOpenTarget};
pub use settings_store::agent_rail_view::{AgentRailOrdering, AgentRailOrganize, AgentRailView};
pub use settings_store::artifact_preferences::ArtifactPreferences;
pub use settings_store::browser_preferences::{BrowserPreferences, SearchEngine};
pub use settings_store::browser_tabs::PersistedBrowserTab;
pub use settings_store::chat_access::{ACCESS_CONFIRMATION_MILLIS, forget_removed_chat_access};
pub use settings_store::chat_access_draft::{ChatDraftAccessChoice, DraftSeedOutcome};
pub use settings_store::chat_read_marks::{ChatReadMark, ChatReadMarkWrite, ChatReadMarks};
pub use settings_store::custom_acp_agents::{CustomAcpAgentDraft, validate_custom_acp_agent};
pub use settings_store::device_preferences::{
    DeviceEntry, DeviceKind, DevicePreferences, LOCAL_DEVICE_ID, MAX_REMOTE_DEVICES,
};
pub use settings_store::editor_open_tabs::{
    CommittedChange, EditorPlace, SavedEditorSide, SavedEditorTab, SavedEditorTabs,
};
pub use settings_store::editor_settings::{EditorSettings, EditorValue, default_editor_settings};
pub use settings_store::harness_overrides::HarnessOverride;
pub use settings_store::new_chat_defaults::NewChatDefaults;
pub use settings_store::notifications::NotificationPreference;
pub use settings_store::pull_requests::{
    PullRequestChecks, PullRequestRecord, PullRequestReview, PullRequestState,
};
pub use settings_store::remote_hosts::{
    IdleShutdownPolicy, MAX_REMOTE_HOSTS, RemoteHostArch, RemoteHostOsKind, RemoteHostRecord,
    RemoteHostRoute, RemoteHostSshTarget, RemoteHostSummaryCache, RemoteHostsPreferences,
};
pub use settings_store::review_snapshots::{
    ChangeAuthorship, ChangeSinceLastReview, CurrentReviewFileState, MAX_REVIEW_CHECKPOINTS,
    MAX_REVIEW_SNAPSHOT_FILE_BYTES, MAX_REVIEW_SNAPSHOT_FILES, MAX_REVIEW_SNAPSHOT_TOTAL_BYTES,
    MarkReviewedResult, ReviewCheckpoint, ReviewSnapshotFile, ReviewSnapshotFileInput,
    TurnFileEditPair, compute_changes_since_last_review, content_sha256_hex,
};
pub use settings_store::saved_thread_views::SavedThreadView;
pub use settings_store::sidebar_enrichment::SidebarEnrichment;
pub use settings_store::surface_preferences::SurfacePreferences;
pub use settings_store::transcript_display::{ToolTurnDisplay, TranscriptDisplayPrefs};
pub use settings_store::ui_appearance::{
    ConversationSteps, ConversationWidth, ThemeColors, UiAppearance, UiContrast, UiDensity,
    UiFontFamily, UiTheme,
};
pub use settings_store::unsent_work::UnsentWorkRow;
pub use settings_store::voice_preferences::VoicePreferences;
pub use settings_store::window_placement::WindowPlacement;
pub use side_chat_storage::SideChatStore;
pub use workbench::persistence::bootstrap::BrowserTabNumberStore;
pub use workbench::persistence::harness_catalog::HarnessCatalogRestore;
pub use workbench::persistence::store::WorkbenchStore;
pub use workbench::restore::tab_projection::{tab_projection_bytes, validate_tab_projection};
pub use workbench::restore::{MAX_RESOURCE_TABS, MAX_RESTORED_TAB_BYTES};
