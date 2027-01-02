mod browser_credentials;
mod browser_history;
mod browser_pinned_apps;
mod chat;
mod chat_queries;
mod chat_queue;
mod chat_rows;
mod data_cleanup;
mod data_cleanup_export;
mod data_cleanup_preview;
mod data_cleanup_reconcile;
mod data_cleanup_stale;
mod delegation;
mod editor_persistence;
mod image_artifacts;
mod named;
mod native_session_import;
mod notifications;
mod private_chat;
mod project_registry;
mod settings_store;
mod side_chat_storage;
mod storage_headroom;
mod storage_inventory;
mod thread_summaries;
mod workbench;

#[cfg(test)]
mod test_support;

pub use browser_credentials::{
    CredentialCounts, CredentialDb, CredentialDbError, CredentialRow, CredentialTransaction,
};
pub use browser_history::{
    Cursor, FrequentSite, HistoryDb, HistoryHighlights, MAX_HIGHLIGHTS, MAX_PAGE,
    MAX_PERSISTED_DOWNLOADS, PersistedDownload, Visit, VisitPage, Write as HistoryWrite,
    Writer as HistoryWriter,
};
pub use browser_pinned_apps::PinnedAppError;
pub use browser_pinned_apps::store::PinnedAppStore;
pub use browser_pinned_apps::types::{
    FILE_NAME as PINNED_APPS_FILE_NAME, MAX_PINNED_APPS, PinnedAppAccess, PinnedAppIconKind,
    PinnedAppPatch, PinnedAppRecord, PinnedAppScope, canonical_origin as canonical_app_origin,
    default_access_for_url, is_sensitive_origin, sanitize_title as sanitize_pinned_app_title,
    validate_icon as validate_pinned_app_icon,
};
pub use chat::archive::delete::{
    ArchivedChatDeleteStore, is_archived_chat, is_in_archived_thread, listed_chat_keys,
};
pub use chat::archive::{ArchivedThreadChat, ChatArchiveStore};
pub use chat::fork::{FORK_UNFINISHED, ForkChatError, create_fork_chat};
pub use chat::lifecycle::create::{ChatCreateStore, insert_new_chat};
pub use chat::lifecycle::rename_chat;
pub use chat::move_chat::move_chat;
pub use chat::pin::{set_chat_pinned, toggle_chat_pin};
pub use chat::read_state::mark_read;
pub use chat::search::{
    ProjectChatSearchRequest, ProjectChatSearchResponse, ProjectChatSearchResult,
    READER_BUSY_TIMEOUT, SearchedTexts, catchup_project_chat_search,
    catchup_project_chat_search_to_completion, search_project_chats,
    search_project_chats_cancellable, validate_chat_search_request,
};
pub use chat_queries::{active_turn_chat_ids, chat_is_live_in_active_project, chat_tab_exists};
pub use chat_queue::{
    load_project_queued_prompts_store, replace_chat_queued_prompts_store,
    verify_queued_image_identity,
};
pub use chat_rows::validate_chat_identifier;
pub use data_cleanup::{
    CleanupOptions, CleanupOutcome, CleanupScope, clean_up, clean_up_with_recovery,
};
pub use data_cleanup_export::{
    VerifiedCleanupExport, export_cleanup_scope_verified, verify_cleanup_export,
};
pub use data_cleanup_preview::{CleanupPreview, preview_cleanup, preview_cleanup_across_projects};
pub use data_cleanup_reconcile::{SidecarReconcileReport, reconcile_purged_sidecars};
pub use data_cleanup_stale::{stale_chat_count, stale_projects, stale_scope};
pub use delegation::lifecycle::{
    CancelSubthreadOutcome, SubthreadTransition, cancel_descendants_in_store,
    cancel_subthread_cascade, flush_last_progress_at, mark_descendants_orphaned, move_subthread,
};
pub use delegation::reconcile::{
    ReconcileReport, RedispatchChild, list_queued_redispatch, reconcile_delegation_on_startup,
    reconcile_missing_delegation_parent_bindings,
};
pub use delegation::requests::DelegationRequest;
pub use delegation::store::{
    CreateSubthreadInput, CreateSubthreadOutcome, chat_delegation_depth, create_delegated_subthread,
};
pub use delegation::store_queries::{
    active_delegation_counts, chat_turn_snapshot, get_delegated_subthread,
    is_delegated_child_or_parent, list_delegated_subthreads, list_non_settled_subthreads,
};
pub use delegation::store_read::{
    ReadSubthreadQuery, encode_cursor, read_delegated_subthread_paged,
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
    WaitReason, WakeDeliveryMode, WakeMode, WorkspaceMode,
};
pub use editor_persistence::replace_record::ReplaceRecordStore;
pub use editor_persistence::store::EditorBufferStore;
pub use image_artifacts::verify_image_reference;
pub use native_session_import::ImportChatStore;
pub use notifications::receipts::{
    Event as ReceiptEvent, OpenChat as ReceiptOpenChat, claim as claim_notification_receipt,
    retire_pending as retire_pending_receipts, target as receipt_target,
};
pub use private_chat::{
    cleanup_empty as cleanup_empty_private_chats, create as create_private_chat,
    create_in_background as create_background_private_chat,
    require_user_target as require_user_move_target, set_project as set_private_chat_project,
};
pub use project_registry::create::{ProjectCreateStore, project_name};
pub use project_registry::{
    MAX_BOOTSTRAP_RAIL_ARCHIVED, ProjectRegistryStore, active_project_id, folder_name, root_records,
};
pub use sage_images::{
    ImageHeaderInfo, encode_bgra_png, encode_bgra_snapshot_jpeg, encode_bgra_thumbnail_png,
    encode_image_thumbnail, probe_image_header, probe_media_prefix,
};
pub use settings_store::agent_panel_preferences::{AgentPanelPreferences, SubagentOpenTarget};
pub use settings_store::agent_rail_view::{AgentRailOrdering, AgentRailOrganize, AgentRailView};
pub use settings_store::archived_threads::MAX_REMEMBERED_ARCHIVED_CHATS;
pub use settings_store::artifact_preferences::ArtifactPreferences;
pub use settings_store::browser_preferences::{BrowserPreferences, SearchEngine};
pub use settings_store::browser_tabs::PersistedBrowserTab;
pub use settings_store::chat_access::{ACCESS_CONFIRMATION_MILLIS, forget_removed_chat_access};
pub use settings_store::chat_access_draft::ChatDraftAccessChoice;
pub use settings_store::chat_read_marks::{ChatReadMark, ChatReadMarkWrite, ChatReadMarks};
pub use settings_store::cleanup_journal::PendingSidecarPurge;
pub use settings_store::cross_host_side_threads::{
    CrossHostSideThread, MAX_CROSS_HOST_SIDE_THREADS,
};
pub use settings_store::custom_acp_agents::{CustomAcpAgentDraft, validate_custom_acp_agent};
pub use settings_store::device_preferences::{
    DeviceEntry, DeviceKind, DevicePreferences, MAX_REMOTE_DEVICES,
};
pub use settings_store::editor_open_tabs::{
    CommittedChange, EditorPlace, SavedEditorSide, SavedEditorTab, SavedEditorTabs,
};
pub use settings_store::editor_settings::{EditorSettings, EditorValue, default_editor_settings};
pub use settings_store::harness_overrides::HarnessOverride;
pub use settings_store::new_chat_defaults::NewChatDefaults;
pub use settings_store::notifications::NotificationPreference;
pub use settings_store::pull_requests::{
    PullRequestChecks, PullRequestMergeable, PullRequestRecord, PullRequestReview, PullRequestState,
};
pub use settings_store::remote_hosts::{
    IdleShutdownPolicy, MAX_REMOTE_HOSTS, RemoteHostArch, RemoteHostOsKind, RemoteHostRecord,
    RemoteHostRoute, RemoteHostSshTarget, RemoteHostSummaryCache, RemoteHostsPreferences,
    SharingPreferences, TerminalLocalEchoMode,
};
pub use settings_store::remote_hosts_threads::{MAX_KEPT_THREADS, MAX_KEPT_THREADS_JSON_BYTES};
pub use settings_store::review_snapshots::{
    ChangeAuthorship, ChangeSinceLastReview, CurrentReviewFileState, MAX_REVIEW_CHECKPOINTS,
    MAX_REVIEW_SNAPSHOT_FILE_BYTES, MAX_REVIEW_SNAPSHOT_FILES, MAX_REVIEW_SNAPSHOT_TOTAL_BYTES,
    MarkReviewedResult, ReviewCheckpoint, ReviewSnapshotFile, ReviewSnapshotFileInput,
    TurnFileEditPair, compute_changes_since_last_review, content_sha256_hex,
};
pub use settings_store::right_pane_tabs::{RightPaneTab, RightPaneTabs};
pub use settings_store::saved_thread_views::SavedThreadView;
pub use settings_store::sidebar_enrichment::{SidebarEnrichment, ThreadOrder};
pub use settings_store::surface_preferences::SurfacePreferences;
pub use settings_store::transcript_display::{ToolTurnDisplay, TranscriptDisplayPrefs};
pub use settings_store::ui_appearance::{
    ConversationSteps, ConversationWidth, DEFAULT_UI_ZOOM_PCT, MAX_UI_ZOOM_PCT, MIN_UI_ZOOM_PCT,
    ThemeColors, UI_ZOOM_STEP_PCT, UiAppearance, UiContrast, UiDensity, UiFontFamily, UiTheme,
    step_ui_zoom_pct,
};
pub use settings_store::unsent_work::UnsentWorkRow;
pub use settings_store::voice_preferences::VoicePreferences;
pub use settings_store::window_placement::WindowPlacement;
pub use settings_store::{
    DEFAULT_SETTINGS_READER_DRAIN_TIMEOUT, SettingsShutdownReport, SettingsStore,
    WorkbenchShutdownReport, checkpoint_and_close_workbench_within,
};
pub use side_chat_storage::{main_chat_of, purge_side_chats};
pub use storage_headroom::{
    ProjectStorageHeadroom, QuotaDimension, QuotaMeter, QuotaSeverity, SidecarDbSizes,
    SqliteStoreSize, StorageHeadroomSnapshot, load_storage_headroom,
};
pub use storage_inventory::{
    ExternalStorageBreakdown, MAX_INVENTORY_ENTRIES, StorageInventoryOptions,
    StorageInventorySnapshot, StorageMeasurement, scan_external_storage,
    scan_external_storage_for_database,
};
pub use thread_summaries::{
    ArchivedThreadSummaryItem, ArchivedThreadSummaryPage, MAX_THREAD_SUMMARY_PAGE_SIZE,
    PagedThreadCursor, PagedThreadQuery, PagedThreadScope, PagedThreadSort, PagedThreadSummaries,
    PagedThreadSummaryRow, THREAD_SUMMARY_BACKFILL_BATCH, THREAD_SUMMARY_PAGE_SIZE,
    ThreadSummaryBackfillOutcome, backfill_thread_summaries_step, count_thread_summaries,
    page_archived_threads, page_thread_summaries, sync_dirty_thread_summaries,
};
pub use workbench::persistence::harness_catalog::HarnessCatalogRestore;
pub use workbench::persistence::store::{MAX_BOOTSTRAP_ARCHIVED_CHATS, WorkbenchStore};
pub use workbench::restore::tab_projection::{tab_projection_bytes, validate_tab_projection};
pub use workbench::restore::{MAX_RESOURCE_TABS, MAX_RESTORED_TAB_BYTES};
