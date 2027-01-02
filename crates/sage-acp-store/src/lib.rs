mod chat_title;
mod db;
mod migration;
mod persisted_limits;
mod project_seed;
mod projection;
mod recovery;
#[cfg(any(test, feature = "test-support"))]
pub mod scale_fixture;
mod session_config;
mod store;
#[cfg(any(test, feature = "test-support"))]
pub mod test_database;

pub use chat_title::auto_title::auto_title_first_prompt_in;
pub use chat_title::title_source::{apply_harness_title_in, clear_harness_title_in};
pub use db::{
    load_pending_thread_rewind, load_rewind_target, load_stored_session_config_choices,
    load_unapplied_thread_rewind, load_unstarted_continuation, open_migrated_database,
    remember_start_session_config_choice, store_session_config_choice,
};
pub use migration::open_or_migrate;
pub use migration::opened::{LivePathAnchor, OpenedDatabase};
pub use persisted_limits::{
    MAX_DIRTY_BUFFERS, MAX_OPEN_TABS, MAX_RESTORED_TABS, MAX_TOTAL_DIRTY_BYTES,
    MAX_TOTAL_DIRTY_METADATA_BYTES,
};
pub use project_seed::{
    insert_chat_records, insert_project_row, insert_root, seed_chat_in, seed_empty_project,
};
pub use projection::browser_operation::BrowserOperationProjection;
pub use projection::item_roles::{ItemOrigin, TextRole};
pub use projection::permission_source::PermissionRequestSource;
pub use projection::session_activity::TurnSessionActivityProjection;
pub use projection::{
    AcpChatPage, ActivityProjection, FileChangeProjection, FileOperation, FilePairState,
    ItemContent, ItemProjection, PlanEntry, PlanEntryState, SessionProjection,
    SubagentPresentationOrigin, ToolPresentation, TurnProjection, TurnTerminalReasonProjection,
    TurnUsageProjection,
};
pub use recovery::{RecoveryReport, recover_after_restart};
pub use sage_acp_protocol::intent::PageCursor as TurnPageCursor;
pub use session_config::choices::{
    Awaiting, RestoredSessionConfig, get as session_config_choice,
    load as load_session_config_choices, record as record_session_config_choice,
    replace_if_stored as replace_session_config_if_stored, restored as restored_session_config,
    save_snapshot as save_session_config_snapshot, stored_only as stored_session_config_only,
};
pub use session_config::notices::{
    NoticeReason, SessionConfigNotice, clear as clear_session_config_notice,
    load as load_session_config_notices, set as set_session_config_notice,
};
pub use store::activation_outcome::abort::{
    AbortActivationCommand, ActivationAbortCategory, abort_activation,
};
pub use store::activation_outcome::{
    CompleteActivationCommand, FailActivationCommand, complete_activation,
};
pub use store::activity_ingress::{
    ActivityIngressCommand, ActivityIngressMutation, apply_activity_ingress,
};
#[cfg(any(test, feature = "test-support"))]
pub use store::adapter_batch::apply_adapter_inbound_batch;
pub use store::adapter_batch::terminal_reason::TurnTerminalReasonCommand;
pub use store::adapter_batch::usage::TurnSpendCommand;
pub use store::adapter_batch::{
    AdapterActivityItemCommand, AdapterBatchMutation, AdapterInboundBatchCommand,
    AdapterInboundEvent, AdapterStoreOwner, AdapterTurnCursor, ChildLiveItemCommand,
    CommittedStreamText, CommittedStreamTextKind, TurnUsageSnapshotCommand,
};
pub use store::agent_writes::{
    AgentWrites, BetweenTurns, FileKey, HEADROOM_PERCENT, agent_writes,
    record as record_agent_write,
};
pub use store::browser_operations::write::{
    finish as finish_browser_operation, recover_started as recover_started_browser_operations,
    start as start_browser_operation,
};
pub use store::cancel::{begin_cancel, turn_is_terminal};
pub use store::catalog_capabilities::{CatalogRefresh, refresh_catalog_capabilities};
pub use store::chat_change::SessionMutation;
pub use store::chat_fork::{ForkSource, fork_source, install_fork, is_temporary};
pub use store::chat_fork_lineage::{
    ForkLineage, chat_exists, fork_lineage_for_child, rebind_fork_external_session,
    resolve_fork_lineage_chat,
};
pub use store::child_transcript::live::{persist_live_item_in, persist_turn_status_in};
pub use store::child_transcript::project_child_item_content;
pub use store::child_transcript::settled::settle_lost_children;
pub use store::child_transcript::{
    ChildTranscriptScope, ChildTranscriptStoreError, child_projection_epoch, load_earlier_snapshot,
    load_snapshot, persist_snapshot, verify_current_binding,
};
#[cfg(any(test, feature = "test-support"))]
pub use store::commands::{PrepareTurnStore, prepare_turn};
pub use store::database_store::DatabaseAcpStore;
pub use store::earlier_edits::{
    RecordedChildState, load_oldest_turn_edits, turn_child_states, visit_edits_before,
};
pub use store::facts::hex_digest;
pub use store::file_edits::{
    EditedFileTexts, FileEdit, SavedEdit, chat_file_edits, edited_files_of_chat, file_edits,
    last_edit_of_each_file,
};
pub use store::harness_turn::open_harness_turn;
pub use store::history::{
    MeasuredChatPage, PageSizeCache, load_chat_page_measured, load_chat_page_reserving,
    load_fork_history, refresh_chat_page_measured,
};
pub use store::history_sessions::permission_requests_supported;
pub use store::item_ingress::{
    EncodedItemPayload, ItemIngressCommand, ItemIngressMutation, apply_item_ingress,
};
#[cfg(any(test, feature = "test-support"))]
pub use store::kept_answers::read_for_tests as kept_answers_for_tests;
pub use store::legacy_welcome::{
    SIMULATOR_ID, turn_id as legacy_welcome_turn_id, turn_ids_in as legacy_welcome_turn_ids_in,
};
pub use store::mutations::{StoreMutation, StoreMutationResult};
pub use store::native_import::{
    HELD_THREADS, ImportedSession, held_threads, import_lister, imported_session, imported_threads,
    install_import,
};
pub use store::native_import_materialize::*;
pub use store::open_requests::{OpenRequest, load_open_requests};
pub use store::projection_decode::decode_payload;
pub use store::prompt_images::{SentPicture, pictures_sent_with_message};
pub use store::prompt_metadata::{PromptMetadata, load_prompt_metadata};
pub use store::queries::{
    ChatStatus, TurnStatus, background_output_session_and_activity, background_output_tool_payload,
    child_thread_parent_id, latest_active_turn_for_chat, load_chat_status, load_chat_statuses,
    session_binding_id, session_binding_ids, session_capabilities_json, turn_client_intent_id,
    undoable_turn_capabilities,
};
pub use store::repository_pause::{
    RepositoryLeaseOutcome, RepositoryPause, TURN_BLOCKED, acquire_repository_lease,
    clear_repository_lease, mark_repository_lease_kept, project_pause, registered_project_roots,
};
pub use store::request_terminal::apply_request_state;
pub use store::residency::{ParkSessionCommand, park_session_after_zero_process};
pub use store::rewind::{
    has_identity as rewind_has_identity, record_native_turn, suffix as rewind_suffix,
    target as rewind_target,
};
#[cfg(any(test, feature = "test-support"))]
pub use store::send::{begin_send, record_send_observation};
pub use store::sent_messages::{SentMessage, load_sent_messages};
pub use store::service_queries::session::{
    ColdRewindPlan, DurableSessionRow, chat_intent_snapshot_row, chat_projection_revision,
    durable_session_row, external_session_capabilities_json, load_cold_rewind_plan,
    pending_permission_payload_json, session_binding_and_external, session_max_runtime_epoch,
    session_runtime_has_completed_turn,
};
pub use store::service_queries::{
    CutOffText, browser_mcp_session_state_row, browser_turn_is_live, current_browser_owner_row,
    load_cut_off_turn_texts, load_texts_missed_by_agent, probe_child_transcript,
    server_request_kind,
};
pub use store::session_close::{
    FinalizeCloseCommand, close_session, finalize_close_after_zero_process,
};
pub use store::session_head::PENDING_CAPABILITIES_JSON;
pub use store::session_head::{
    ChatSession, EndedHead, current_or_last_session, ended_head, forgets_earlier_messages,
    runs_next_send, session_chat_and_binding,
};
pub use store::session_notice::{
    SessionNoticeCommand, clear_passing_notices, record_session_notice, store_session_notice,
};
pub use store::session_restart::restart_undone_session;
pub use store::session_resume::{
    ReplaceParkedSessionCommand, link_resumed_session, unstarted_continuation,
};
pub use store::session_surface::{
    SessionEventCommand, activity_id as session_activity_id, chat_view as session_chat_view,
    is_undoable_turn, runs_background_work, view as session_surface_view,
};
pub use store::session_switch::{ReplaceSessionHeadCommand, replace_session_head};
pub use store::sessions::{
    ActivateSessionCommand, CloseSessionCommand, StartSessionCommand, activate_session,
    start_session,
};
pub use store::snapshots::FilePairCommand;
pub use store::state::StoredName;
pub use store::store_error::StoreError;
pub use store::terminal::apply_turn_terminal;
#[cfg(any(test, feature = "test-support"))]
pub use store::test_fixtures;
pub use store::thread_summary_page::{
    DEFAULT_SUMMARY_PAGE_SIZE, MAX_SUMMARY_PAGE_SIZE, ThreadSummaryCursor, ThreadSummaryPage,
    ThreadSummaryQuery, ThreadSummaryRow, ThreadSummaryScope, ThreadSummarySort,
    count_thread_summaries, page_thread_summaries, page_thread_summaries_in,
};
pub use store::thread_summary_sync::{
    BackfillStepOutcome, DEFAULT_SUMMARY_BACKFILL_BATCH, backfill_thread_summaries_step,
    backfill_thread_summaries_to_completion, sync_dirty_thread_summaries,
    sync_dirty_thread_summaries_in,
};
pub use store::threads::{
    ListedThread, MAX_THREAD_MEMBERS_BATCH_ROOTS, ThreadChat, ThreadMember, ThreadMembersBatch,
    list_threads, list_threads_in, load_first_and_latest_prompts, load_thread, load_thread_members,
    load_thread_members_batch, load_thread_outcome, turn_started_since,
};
pub use store::title_attempt::{
    ClaimTiming, TitleAttempt, TitleClaim, apply as apply_title_attempt,
    apply_existing as apply_existing_title, claim as claim_title_attempt,
    claim_started as claim_started_title, next_completion as next_title_completion,
    preempt as preempt_title_attempt, valid as valid_title_attempt,
};
pub use store::turn_checkpoints::*;
pub use store::turn_undo::fork_rebind::*;
pub use store::turn_undo::intent::{
    PENDING_SQL as TURN_UNDO_PENDING_SQL, ensure_settled as ensure_turn_undo_settled,
    rollback as rollback_turn_undo_intent, start as start_turn_undo_intent,
};
pub use store::turn_undo::recovery::{
    RECOVER_PARKED_SQL as TURN_UNDO_RECOVER_PARKED_SQL, recover_parked as recover_parked_turn_undos,
};
pub use store::turn_undo::{
    RecordedUndo, ThreadRewind, TurnUndoneCommand, UndoneThread, pending_thread_rewind,
    record_turn_undone, unapplied_thread_rewind, undo_withheld,
};
pub use store::workspace_queries::{
    ActiveWorkspaceCapture, PendingWorkspaceCaptureRow, TurnEditScopeInputs,
    discard_terminal_workspace_staging_scopes, pending_workspace_captures,
    pending_workspace_captures_for_active_turn, save_terminal_workspace_json,
};
pub use store::workspace_settle::{
    TurnWorkspaceChange, TurnWorkspaceChanges, TurnWorkspaceOperation, invalidate_active,
    settle_terminal,
};
pub use store::{
    AcpStore, BeginCancelCommand, EntityMutation, MutationDisposition, PrepareTurnCommand,
    PreparedTurn, RecoverRuntimeCommand, RequestStateCommand, SendObservation, StoreCommit,
    TurnMutation, TurnMutationCommand, load_chat_page,
};
