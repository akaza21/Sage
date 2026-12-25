mod access_policy;
mod adapter;
pub(crate) mod artifact_types;
mod artifacts;
mod attached_files;
mod background_output;
mod background_terminals;
mod characterisation;
#[cfg(feature = "fixture")]
mod characterization_observation;
mod chat_title;
mod command_list;
mod command_summary;
mod config_channel;
mod custom_agent;
mod device_name;
mod elicitation;
mod elicitation_form;
mod error_format;
mod errors;
mod fixture_selection;
mod goal;
mod harness_discovery;
mod host;
mod host_browse;
mod host_tools;
mod intent_validation;
mod later_permission;
mod mcp;
mod native_launch;
mod native_probe;
mod node_engine;
mod package_manifest;
mod payload;
mod pending_change;
mod process;
mod projection_events;
mod prompt;
mod prompt_images;
mod prompt_secrets;
mod prompt_send;
mod redaction;
mod release_version;
mod resource_mapper;
mod rewind;
mod runtime;
mod sanitize;
mod scope_policy;
mod semantic_ingress;
mod session_action;
mod session_title;
mod shell_classify;
mod system_browser;
mod terminal_detail;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod title_admission;
mod title_process;
mod transport;
pub mod visibility;
mod wire;

pub use access_policy::{
    AccessDowngrade, AccessDowngradeReason, BRIDGE_PI_VERSION, CLAUDE_SDK_ACCESS_MODES,
    CODEX_ASK_NATIVE_APPROVAL_PROVEN, CODEX_ASKING_MODES, CODEX_ASKS_FOR_EDITS,
    CODEX_REFUSES_EDITS, CODEX_REFUSES_EDITS_START, CODEX_REVIEWS_EDITS, HarnessTurnAccessRegistry,
    NativeAccessMode, ResolvedTurnAccess, Unavailable, admitted_modes, asks_for_workspace_edits,
    child_can_use, codex_offers_asking, effective_among, hold_back_codex_asking,
    native_access_modes, plans_in_read_only, resolve_turn_among, session_mode, turn_among,
    usable_saved_mode,
};
pub use adapter::{
    AdapterActivityItem, AdapterBatch, AdapterBatchBuilder, AdapterCommand, AdapterEgress,
    AdapterEvent, AdapterIdentity, AdapterModel, AdapterOptionalEgress, AdapterRuntimeError,
    BATCH_REPLY_EGRESS_BYTES, CompactReport, DenseSchema, EgressResolution, EgressToken,
    HarnessAdapter, HarnessReplyKind, HarnessTurnAuthority, HeldOutput, ItemUpdateMode,
    MAX_HELD_ITEMS, NoResources, OversizedResponseOutcome, PROVISIONAL_TURN_HANDOFF_MILLIS,
    RefusalDetail, ResourceMapper, TOOL_LEDGER_TOMBSTONE_CAPACITY, TRUNCATED_PAYLOAD_SUFFIX,
    ToolInsertOutcome, ToolLedger, ToolLookup, catalog_response_id, compact_dense_frame,
    compact_dense_value, json_bytes, response_id_for_discard, write_bounded_json_preview,
};
pub use artifact_types::{ArtifactKindDto, ArtifactVersionSummaryDto};
pub use artifacts::mcp_tools::{ArtifactMutationEvent, execute_artifact_tool};
pub use artifacts::{
    ARTIFACT_MCP_FRAME_BYTES, ARTIFACT_STREAM_EVENT, ARTIFACT_UPDATED_EVENT, ArtifactAnnotationDto,
    ArtifactRecordDto, ArtifactStreamEventV1, ArtifactStreamTracker, ArtifactSummaryDto,
    ArtifactUpdatedEventV1, artifact_mcp_tools, canonical_artifact_tool_name, is_artifact_tool,
};
pub use attached_files::{attached_file_part, split_attached_files, without_attached_content};
pub use background_output::{
    FileIdentity, OutputChunk, OutputReadError, OutputSource, file_identity, forget_session,
    read_file, read_text, remember, source,
};
pub use background_terminals::{
    BackgroundTerminal, MAX_BACKGROUND_TERMINALS, TERMINAL_COMMAND_BYTES, TerminalAction,
    valid_handle,
};
pub use characterisation::{
    ANTIGRAVITY_TESTED_VERSION, antigravity_characterisation, codex_characterisation,
    opencode_characterisation, valid_numeric_version,
};
#[cfg(feature = "fixture")]
pub use characterization_observation::{
    CharacterizationObservation, CharacterizationObservationEvent, CharacterizationObservationSink,
};
pub use chat_title::{
    CHAT_TITLE_PREFIX, ChatTitleSource, MAX_CHAT_TITLE_BYTES, SIDE_CHAT_ID_PREFIX, TitleCapability,
    TitlePreferences, TitleSettings, canonical_chat_title, chat_display_title, generated_title,
    harness_title, placeholder_chat_title, prompt_title,
};
pub use command_list::placement::{
    CommandPlacement, CommandSection, KnownCommandTable, NativeControl, TerminalHandoff,
    TerminalMetadata, place_commands,
};
pub use command_list::surface::{panel, update_commands};
pub use command_list::{
    AvailableCommand, CommandChannel, CommandDispatch, CommandList, CommandMark, CommandNoticeSink,
    CommandPanel, CommandSource, CommandSourceInfo, CommandState, CommandsChangedV1,
    MAX_COMMAND_BYTES, MAX_COMMANDS, wire_text,
};
pub use command_summary::{
    CommandSummaryError, collapse_windows_path_backslashes, command_with_note,
    escape_hidden_format, hide_piped_secrets, is_hidden_format, rewrite_workspace_command_paths,
    sanitize_command_summary, sanitize_command_summary_with_roots,
    sanitize_permission_command_with_cwd, sanitize_permission_command_with_roots,
    sanitize_permission_cwd,
};
pub use config_channel::{
    ChoiceRecorder, ConfigChannel, ConfigChannelError, NoticeSink, SnapshotRecorder,
};
pub use custom_agent::{CustomAcpAgent, MAX_CUSTOM_ACP_AGENTS, custom_acp_id, custom_acp_number};
pub use device_name::{FALLBACK_DEVICE_NAME, detect_local_device_name, sanitize_device_name};
pub use elicitation::{
    ELICITATION_CREATE, Elicitation, accepted, admit, client_capability, refused,
};
pub use elicitation_form::{display, form_request, plain_options, question_payload, url_request};
pub use error_format::{ErrorCategory, FormattedError, format_provider_error};
pub use errors::SessionControlError;
pub use fixture_selection::is_local_absolute;
pub use fixture_selection::{
    CodexFixtureSelection, FixtureSelection, PROFILE_MARKER_BYTES, PROFILE_MARKER_NAME,
    claim_launch, invalid_profile, overlaps, require_marker, require_plain_directory,
    verify_fixture_artifact,
};
pub use goal::{
    GoalAction, GoalChangedV1, GoalChannel, GoalCommand, GoalNoticeSink, GoalProgress,
    GoalSnapshot, GoalState, GoalStatus, NativeRead, NativeRpcIntent, NativeRpcReply,
    NativeRpcRequest, NativeSessionSummary, NativeSessionsPage, NativeTurnsPage, valid_objective,
};
pub use harness_discovery::claude::node_candidates;
#[cfg(unix)]
pub use harness_discovery::native_claude::target;
#[cfg(any(test, feature = "test-support"))]
pub use harness_discovery::npm_package_bin;
#[cfg(any(windows, test, feature = "test-support"))]
pub use harness_discovery::npm_package_bin_from_manifest;
pub use harness_discovery::validation::authentic_descendant_file;
pub use harness_discovery::version_probe::{
    StreamOutput, VersionCommandOutput, run_bounded_command, run_bounded_command_with_env,
};
pub use harness_discovery::{
    ANTIGRAVITY_LAUNCH_ENV, ANTIGRAVITY_MIN_VERSION, BINARY_PROBE_FAILURE_BACKOFF_MS,
    BinaryFileIdentity, CLAUDE_MIN_VERSION, DiscoveredPiLaunch, DiscoverySource,
    DisplayVersionCache, HarnessExecutable, InstalledHarness, KNOWN_HARNESS_SPECS,
    KnownHarnessSignIn, KnownHarnessSpec, PATH_BYTES_MAX, PI_PACKAGE, PiLaunchDiscovery,
    ProbeLimits, authentic_harness_file, authentic_npm_global_descendant, authentic_regular_file,
    cached_sha256_file, claude_sdk_executable, clean_display_path, complete_search_path,
    discover_installed_harness_presence_with_overrides, discover_nvm_node_bins,
    discover_pi_launch_near, discover_windows_claude_desktop_bundle,
    enrich_installed_harness_versions_each_with_sources, find_local_executable_in_path,
    harness_update_command, is_local_probe_root, known_harness_id_for_binding, known_harness_spec,
    look_for_installed_harnesses, minimum_harness_version, now_epoch_ms,
    path_candidates_for_basename, read_binary_identity, revalidate_harness_version,
    search_path_with, unix_known_install_roots, unix_node_candidate_roots, unix_npm_global_roots,
    validate_override_file, write_json_atomic,
};
#[cfg(any(test, feature = "test-support"))]
pub use harness_discovery::{discover_pi_launch, enrich_installed_harness_versions, sha256_file};
pub use host::{ActivationMode, ActiveTurnIntent, ActivityRole, EgressTransport, PumpIntent};
pub use host_browse::{
    CURATED_BROWSE_TOOL_NAME, MAX_HARNESS_BROWSE_URL_BYTES, admit_browse_url,
    admitted_browse_href_from_tool, browse_tool_summary,
};
pub use host_tools::{
    AGENTS_MCP_SERVER_NAME, AGENTS_TOOL_NAMES, ARTIFACT_TOOL_NAMES, ARTIFACTS_MCP_SERVER_NAME,
    AgentsCapability, AgentsToolError, ArtifactCapability, ArtifactToolError, HELPER_ARGUMENT,
    is_agents_tool,
};
pub use intent_validation::{IntentError, IntentSnapshot, validate_base_intent};
pub use later_permission::{LaterPermissionError, resolve_later_permission};
pub use mcp::inventory::{
    CodexMcpPage, MAX_LISTED_SERVERS, McpActions, McpAuth, McpAuthUrl, McpConnection, McpInventory,
    McpServer,
};
pub use mcp::{
    BrowserStdio, JsonRpcEnvelope, McpAdmission, McpChangedV1, McpChannel, McpDescriptorError,
    McpEnv, McpHeader, McpNoticeSink, McpServerDescriptor,
};
pub use native_launch::{
    MAX_ADDITIONAL_DIRS, agent_environment, contained_launch_spec, digest_identity,
    inherited_environment, set_variable,
};
pub use native_probe::{LineProbe, cache_entry, exchange_lines, lock, profile_directory};
pub use node_engine::{parse_node_version, satisfies};
pub use package_manifest::{
    PackageManifestError, declared_test_commands_for_project, read_bounded_package_manifest,
};
pub use payload::{PayloadMeasurement, PayloadWriter, hex, permission_payload_fits};
pub use pending_change::{push_pending_change, push_pending_patch};
pub use process::EntryPointKind;
#[cfg(any(
    debug_assertions,
    feature = "diagnostics",
    all(windows, feature = "fixture")
))]
pub use process::ProcessIdentityReceipt;
#[cfg(all(windows, feature = "test-support"))]
pub use process::batch_launch_plan_for_test;
pub use process::graceful_exit::{
    EXIT_GRACE, close_all, close_budget, close_budget_ms, end_tree_before,
};
#[cfg(all(any(test, feature = "test-support"), not(windows)))]
pub use process::launch_shell_for_test;
pub use process::output_settle::output_settle_deadline;
pub use process::{
    ArtifactExpectation, BoundedEnvironment, BoundedOsArgs, LaunchFailure, LaunchRecovery,
    LaunchSpec, ManifestExpectation, ManifestGuard, PlatformSupervisor, ProcessDeadlines,
    RequiredContainment, RunningTree, StdinEndpoint, StdoutEndpoint, TreeCapacityLease,
    TreeCapacityPool, TreeControl, TreeExit, TreeLimits, ZeroProcessToken,
};
#[cfg(windows)]
pub use process::{
    PreviewLaunchFailure, PreviewLaunchRecovery, PreviewWindowsProcess, SpawnTimingReceipt,
    monotonic_tick, windows_command_line, windows_environment_block, windows_wide_z,
};
#[cfg(any(test, feature = "test-support"))]
pub use process::{launch_exiting_for_test, launch_fixture_for_test};
#[cfg(all(any(test, feature = "test-support"), windows))]
pub use process::{launch_script_for_test, retained_preview_recovery_with_retry_fault_for_test};
pub use projection_events::{ChildProjectionChangedV1, ProjectionChangedV1};
pub use prompt::{
    Mention, Mentions, Prompt, PromptBlocksError, PromptContext, Resource, Resources,
    is_leading_slash_command, prompt_blocks, prompt_blocks_with_text,
};
pub use prompt_images::{ImagePreview, ImageRefusal, PromptImage, PromptImages, admit_sizes};
pub use prompt_secrets::{is_secret, path_is_secret};
pub use prompt_send::{PromptDispatch, PromptSendError};
#[cfg(any(test, feature = "test-support"))]
pub use redaction::SensitiveBytes;
pub use redaction::text::credentials::redact_token;
pub use redaction::text::home::{HomePrefix, load_folders_beside_home};
pub use redaction::text::paths::{PathKind, absolute_path};
pub use redaction::text::{
    Mode, ReplyStream, clip_display, neutralized, redact, redact_complete_arguments,
    redact_prose_hiding_paths, redact_reply, reply_text,
};
pub use redaction::{
    DiagnosticCode, SafeDiagnostic, SafeStderrDiagnostic, StderrRing, sanitize_diagnostic_text,
};
pub use release_version::{ReleaseVersion, characterise_against, characterise_floor};
#[cfg(all(any(test, feature = "test-support"), feature = "fixture"))]
pub use resource_mapper::validate_native_path_bytes;
pub use resource_mapper::{
    ConfiguredResourceRoot, ContentProbe, ContentState, NativeResourceMapper, ResourceMapError,
    read_diff_text,
};
pub use rewind::OLDER_MESSAGES;
pub use runtime::{
    CatalogLane, ChatRuntimeRelease, LaunchableRuntime, NativeRuntime, NoCatalogLane, NoTitleLane,
    RuntimeFactory, TitleLane,
};
pub use sanitize::{
    bounded_redacted_output, bounded_redacted_safe_text, normalized_label_text, normalized_text,
    sanitized_command_output, sanitized_content_output, sanitized_read_output,
};
pub use scope_policy::ScopePolicy;
pub use semantic_ingress::{SemanticIngressError, validate_models};
#[cfg(feature = "fixture")]
pub use semantic_ingress::{
    decode_capability_token, validate_metadata, validate_permission_payload,
};
pub use session_action::{
    Branch, Instructions, REVIEW_ACCESS_REFUSED, ReviewTarget, SessionAction, Sha,
};
pub use session_title::{harness_title_cleared, harness_title_event};
pub use shell_classify::shell_command_may_mutate;
pub use system_browser::{
    BrowserError, available, open_dev_bridge, open_https, open_local_file, reveal_local_path,
};
pub use terminal_detail::{
    auth_required, harness_exited_with_error, observed_exit, protocol_error, refused_version,
    remediation, runtime_lost, runtime_stopped, sage_closed,
};
pub use title_admission::{ForegroundLease, Lease, TitleAdmission};
pub use title_process::{
    MAX_TITLE_INPUT_BYTES, TITLE_DEADLINE, TITLE_EXIT_GRACE, TITLE_POLL_INTERVAL, TitleExchange,
    TitleOutcome, TitleProcess, TitleReply, TitleStdout,
};
pub use transport::{
    BoundedMethodTag, CommandWirePath, EnvelopeId, EnvelopeKind, EnvelopeReason, EnvelopeScanner,
    EnvelopeSpec, Frame, FrameError, FrameFailure, FrameFailureKind, FrameWriteError,
    FrameWriteOutcome, IncrementalFrameDecoder, OutboundFrame, OutboundFrameClass, QueueError,
    ReservedQueue, ScannedEnvelope, StructuralError, extract_wire_tag, request_payload_digest,
    request_value_digest, scan_envelope,
};
#[cfg(any(test, feature = "test-support"))]
pub use transport::{EgressQueue, FrameReader, validate_structure};
pub use wire::{WireError, decode_frame, decode_frame_with_catalog};
