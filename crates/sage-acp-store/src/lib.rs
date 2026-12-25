mod chat_title;
mod db;
mod migration;
mod persisted_limits;
mod project_migration;
mod project_seed;
mod projection;
mod recovery;
mod session_config;
mod store;
#[cfg(any(test, feature = "test-support"))]
pub mod store_fixtures;
#[cfg(any(test, feature = "test-support"))]
pub mod test_database;

pub use chat_title::auto_title::auto_title_first_prompt_in;
pub use chat_title::title_source::{apply_harness_title_in, clear_harness_title_in};
pub use db::{
    chat_is_temporary, load_ended_head, load_pending_thread_rewind, load_project_pause,
    load_rewind_target, load_stored_session_config_choices, load_unstarted_continuation,
    open_migrated_database, remember_start_session_config_choice, store_session_config_choice,
};
#[cfg(all(any(test, feature = "test-support"), not(windows)))]
pub use migration::complete_v4_upgrade_for_test;
#[cfg(any(test, feature = "test-support"))]
pub use migration::fingerprint::CURRENT_SCHEMA_VERSION;
#[cfg(all(any(test, feature = "test-support"), windows, feature = "fixture"))]
pub use migration::fixture_observation::{
    FIXTURE_RETIREMENT_FAILPOINTS, FixtureBackupFailpointObservation, FixtureRetirementObservation,
    fixture_backup_failpoint_observation, fixture_retirement_observation,
};
#[cfg(any(test, feature = "test-support"))]
pub use migration::fixture_observation::{
    FixtureInsufficientSpaceObservation, fixture_insufficient_space_observation,
};
#[cfg(any(test, feature = "test-support"))]
pub use migration::legacy_binding_digest;
pub use migration::open_or_migrate;
pub use migration::opened::{LivePathAnchor, OpenedDatabase};
pub use migration::schema_upgrade::item_kind::apply_through_v18;
#[cfg(any(test, feature = "test-support"))]
pub use migration::test_schema::{create_v4, rollback_to_version};
pub use persisted_limits::{
    MAX_DIRTY_BUFFERS, MAX_RESTORED_TABS, MAX_TOTAL_DIRTY_BYTES, MAX_TOTAL_DIRTY_METADATA_BYTES,
};
#[cfg(any(test, feature = "test-support"))]
pub use project_migration::{migrate_projects, recorded_root_identity};
pub use project_seed::{
    active_project_in, insert_chat_records, insert_project_row, insert_root, seed_chat_in,
    seed_empty_project,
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
    TurnUsageSnapshotCommand,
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
pub use store::chat_fork::{ForkSource, fork_source, install_fork, is_temporary};
pub use store::chat_fork_lineage::{
    ForkLineage, chat_exists, fork_lineage_for_child, rebind_fork_external_session,
    resolve_fork_lineage_chat,
};
pub use store::child_transcript::live::{persist_live_item_in, persist_turn_status_in};
pub use store::child_transcript::project_child_item_content;
pub use store::child_transcript::settled::settle_lost_children;
pub use store::child_transcript::{
    ChildTranscriptScope, ChildTranscriptStoreError, SpawnModel, child_projection_epoch,
    load_earlier_snapshot, load_snapshot, load_spawn_model, persist_snapshot,
    verify_current_binding,
};
pub use store::commands::sign_in_evidence::{RefusalCommand, command_terminal_at};
#[cfg(any(test, feature = "test-support"))]
pub use store::commands::{PrepareTurnStore, prepare_turn};
pub use store::database_store::DatabaseAcpStore;
pub use store::edit_disposition::{
    AgentEditDisposition, AgentEditDispositionState, record_agent_edit_disposition_in,
};
pub use store::facts::{append_fact_payload, hex_digest};
pub use store::file_edits::{
    FileEdit, SavedEdit, chat_file_edits, file_edits, last_edit_of_each_file,
};
pub use store::harness_turn::open_harness_turn;
pub use store::history::{load_chat_page_reserving, load_fork_history};
pub use store::history_sessions::permission_requests_supported;
pub use store::item_ingress::{
    EncodedItemPayload, ItemIngressCommand, ItemIngressMutation, apply_item_ingress,
};
#[cfg(any(test, feature = "test-support"))]
pub use store::kept_answers::read_for_tests as kept_answers_for_tests;
pub use store::legacy_welcome::{SIMULATOR_ID, turn_id as legacy_welcome_turn_id};
pub use store::mutations::{StoreMutation, StoreMutationResult};
pub use store::native_import::{
    HELD_THREADS, ImportedSession, held_threads, import_lister, imported_session, imported_threads,
    install_import,
};
pub use store::open_requests::{OpenRequest, load_open_requests};
pub use store::projection_decode::decode_payload;
pub use store::projection_delta::{
    ProjectionDeltaTracker, ProjectionDeltaV1, ProjectionItemAppendV1,
};
pub use store::prompt_images::{SentPicture, pictures_sent_with_message};
pub use store::prompt_metadata::{PromptMetadata, load_prompt_metadata};
pub use store::queries::{
    ChatStatus, TurnStatus, background_output_session_and_activity, background_output_tool_payload,
    child_thread_parent_id, delegated_subthread_lineage, latest_active_turn_for_chat,
    load_chat_status, load_chat_statuses, session_binding_id, session_binding_ids,
    session_capabilities_json, session_is_live, tool_output_spill_digest, turn_client_intent_id,
    undoable_turn_capabilities,
};
pub use store::repository_pause::{
    RepositoryLeaseOutcome, RepositoryPause, TURN_BLOCKED, acquire_repository_lease,
    clear_repository_lease, mark_repository_lease_kept, project_pause, registered_project_roots,
};
pub use store::request_terminal::apply_request_state;
#[cfg(any(test, feature = "test-support"))]
pub use store::requests::{DenyOnlyPermissionJournal, PermissionDecisionJournal};
pub use store::residency::{ParkSessionCommand, park_session_after_zero_process};
pub use store::rewind::{
    has_identity as rewind_has_identity, record_native_turn, suffix as rewind_suffix,
    target as rewind_target,
};
pub use store::send::parse_turn_state;
#[cfg(any(test, feature = "test-support"))]
pub use store::send::{begin_send, record_send_observation};
pub use store::service_queries::session::{
    ColdRewindPlan, DurableSessionRow, chat_intent_snapshot_row, chat_projection_revision,
    durable_session_row, external_session_capabilities_json, load_cold_rewind_plan,
    pending_permission_payload_json, retry_origin_row, session_binding_and_external,
    session_capabilities_by_id, session_max_runtime_epoch, session_runtime_has_completed_turn,
};
pub use store::service_queries::{
    browser_mcp_session_state_row, browser_turn_is_live, current_browser_owner_row,
    load_cut_off_turn_texts, load_texts_missed_by_agent, probe_child_transcript,
    read_file_snapshot, server_request_kind, visible_text_item_payload,
};
pub use store::session_close::{
    FinalizeCloseCommand, close_session, finalize_close_after_zero_process,
};
pub use store::session_head::{
    ChatSession, EndedHead, current_or_last_session, ended_head, forgets_earlier_messages,
    preceding_session, runs_next_send, session_chat_and_binding,
};
pub use store::session_notice::{
    SessionNoticeCommand, clear_own_notices, record_session_notice, store_session_notice,
};
pub use store::session_restart::{RestartSessionCommand, restart_undone_session};
pub use store::session_resume::{
    ResumeEarlierSessionCommand, link_resumed_session, unstarted_continuation,
};
pub use store::session_surface::{
    SessionEventCommand, activity_id as session_activity_id, chat_view as session_chat_view,
    is_undoable_turn, runs_background_work, view as session_surface_view,
};
pub use store::session_switch::{ReplaceSessionHeadCommand, replace_session_head};
pub use store::sessions::{
    ActivateSessionCommand, CloseSessionCommand, PENDING_CAPABILITIES_JSON, SessionMutation,
    StartSessionCommand, activate_session, start_session,
};
pub use store::snapshots::FilePairCommand;
pub use store::snapshots::read::read_snapshot;
pub use store::store_error::StoreError;
pub use store::terminal::{apply_session_terminal, apply_turn_terminal};
#[cfg(any(test, feature = "test-support"))]
pub use store::test_fixtures;
pub use store::threads::{
    ListedThread, ThreadChat, ThreadMember, list_threads, load_first_and_latest_prompts,
    load_thread, load_thread_members, turn_started_since,
};
pub use store::title_attempt::{
    ClaimTiming, TitleAttempt, TitleClaim, apply as apply_title_attempt,
    apply_existing as apply_existing_title, claim as claim_title_attempt,
    claim_started as claim_started_title, next_completion as next_title_completion,
    preempt as preempt_title_attempt, valid as valid_title_attempt,
};
pub use store::turn_undo::intent::{
    PENDING_SQL as TURN_UNDO_PENDING_SQL, ensure_settled as ensure_turn_undo_settled,
    rollback as rollback_turn_undo_intent, start as start_turn_undo_intent,
};
pub use store::turn_undo::recovery::{
    RECOVER_PARKED_SQL as TURN_UNDO_RECOVER_PARKED_SQL, recover_parked as recover_parked_turn_undos,
};
pub use store::turn_undo::{
    RecordedUndo, ThreadRewind, TurnUndoneCommand, UndoneThread, pending_thread_rewind,
    record_turn_undone, undo_withheld,
};
pub use store::workspace_queries::{
    ActiveWorkspaceCapture, PendingWorkspaceCaptureRow, TurnEditScopeInputs,
    discard_terminal_workspace_staging_scopes, load_turn_workspace_context,
    pending_workspace_captures, pending_workspace_captures_for_active_turn,
    save_terminal_workspace_json, turn_edit_scope_inputs,
};
pub use store::workspace_settle::{
    MAX_ACTIVE_BASELINES, TurnWorkspaceChange, TurnWorkspaceChanges, TurnWorkspaceOperation,
    forget_unprepared, invalidate_active, load_workspace_changes, publish_baseline_failure,
    publish_baseline_serialized, remember_serialized, settle_terminal,
};
pub use store::{
    AcpStore, BeginCancelCommand, EntityMutation, MutationDisposition, PrepareTurnCommand,
    PreparedTurn, RecoverRuntimeCommand, RequestStateCommand, SendObservation,
    SessionTerminalCommand, StoreCommit, TurnMutation, TurnMutationCommand, load_chat_page,
};
