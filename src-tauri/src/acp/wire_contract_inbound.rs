//! Compile-time exhaustive classification of every inbound wire kind across
//! Codex, Claude Code, and Pi.
//!
//! No wildcard `_ =>` arms are allowed here: when an upstream SDK/CLI adds a
//! new notification, `ThreadItem`, `system` subtype, `control_request`,
//! content block, or Pi RPC event and `npm run harness:codegen` regenerates
//! `sage_acp_protocol::wire::*`, this file fails to compile until every new
//! variant is explicitly classified as `Projected`, `Absorbed(reason)`, or
//! `Rejected`.

use sage_acp_protocol::wire::{
    AbsorbReason, WireDisposition,
    claude::{
        CLAUDE_CONTRACT_VERSION, ClaudeContentBlockKind, ClaudeControlRequestSubtype,
        ClaudeInboundType, ClaudeSystemSubtype,
    },
    codex::{
        CODEX_CONTRACT_VERSION, CodexNotificationMethod, CodexServerRequestMethod,
        CodexThreadItemKind,
    },
    pi::{
        PI_CONTRACT_VERSION, PiAssistantMessageEventKind, PiExtensionUiMethod, PiInboundEventKind,
    },
};

use super::contract_for;

fn classify_codex_notification(kind: CodexNotificationMethod) -> WireDisposition {
    use AbsorbReason::{CoveredBySiblingFrame, InternalTelemetry, UnimplementedFeature};
    use CodexNotificationMethod as M;
    use WireDisposition::{Absorbed, Projected};
    match kind {
        M::AccountRateLimitsUpdated
        | M::AccountUpdated
        | M::ConfigWarning
        | M::DeprecationNotice
        | M::Error
        | M::GuardianWarning
        | M::HookCompleted
        | M::HookStarted
        | M::ItemAgentMessageDelta
        | M::ItemAutoApprovalReviewCompleted
        | M::ItemAutoApprovalReviewStarted
        | M::ItemCommandExecutionOutputDelta
        | M::ItemCompleted
        | M::ItemMcpToolCallProgress
        | M::ItemPlanDelta
        | M::ItemReasoningSummaryPartAdded
        | M::ItemReasoningSummaryTextDelta
        | M::ItemStarted
        | M::McpServerOauthLoginCompleted
        | M::McpServerStartupStatusUpdated
        | M::ModelProviderAuthRecoveryCompleted
        | M::ModelProviderAuthRecoveryStarted
        | M::ModelRerouted
        | M::ModelSafetyBufferingUpdated
        | M::ModelVerification
        | M::RemoteControlStatusChanged
        | M::ServerRequestResolved
        | M::SkillsChanged
        | M::ThreadCompacted
        | M::ThreadGoalCleared
        | M::ThreadGoalUpdated
        | M::ThreadNameUpdated
        | M::ThreadSettingsUpdated
        | M::ThreadStarted
        | M::ThreadStatusChanged
        | M::ThreadTokenUsageUpdated
        | M::TurnCompleted
        | M::TurnPlanUpdated
        | M::TurnStarted
        | M::Warning
        | M::WindowsWorldWritableWarning => Projected,
        M::AccountLoginCompleted => Projected,
        M::ItemReasoningTextDelta | M::TurnModerationMetadata => Absorbed(InternalTelemetry),
        M::ItemFileChangeOutputDelta | M::ItemFileChangePatchUpdated | M::TurnDiffUpdated => {
            Absorbed(CoveredBySiblingFrame)
        }
        M::AccountGatewayOauthChanged
        | M::AppListUpdated
        | M::AutoApprovalReviewStrictReviewRequired
        | M::CommandExecOutputDelta
        | M::ExternalAgentConfigImportCompleted
        | M::ExternalAgentConfigImportProgress
        | M::FsChanged
        | M::FuzzyFileSearchSessionCompleted
        | M::FuzzyFileSearchSessionUpdated
        | M::ItemCommandExecutionTerminalInteraction
        | M::McpServerEventStreamNotification
        | M::ProcessExited
        | M::ProcessOutputDelta
        | M::ProjectChanged
        | M::ThreadArchived
        | M::ThreadAttachmentUpdated
        | M::ThreadClosed
        | M::ThreadDeleted
        | M::ThreadEnvironmentConnected
        | M::ThreadEnvironmentDisconnected
        | M::ThreadPredictionUpdated
        | M::ThreadProjectUpdated
        | M::ThreadQueueChanged
        | M::ThreadReadStateChanged
        | M::ThreadRealtimeClosed
        | M::ThreadRealtimeError
        | M::ThreadRealtimeItemAdded
        | M::ThreadRealtimeItemCompleted
        | M::ThreadRealtimeItemStarted
        | M::ThreadRealtimeItemTranscriptDelta
        | M::ThreadRealtimeOutputAudioDelta
        | M::ThreadRealtimeSdp
        | M::ThreadRealtimeStarted
        | M::ThreadRealtimeTranscriptDelta
        | M::ThreadRealtimeTranscriptDone
        | M::ThreadReverted
        | M::ThreadSectionChanged
        | M::ThreadUnarchived
        | M::WindowsSandboxSetupCompleted => Absorbed(UnimplementedFeature),
    }
}

fn classify_codex_server_request(kind: CodexServerRequestMethod) -> WireDisposition {
    use CodexServerRequestMethod as R;
    use WireDisposition::{Projected, Rejected};
    match kind {
        R::CurrentTimeRead
        | R::ItemCommandExecutionRequestApproval
        | R::ItemFileChangeRequestApproval
        | R::ItemPermissionsRequestApproval
        | R::ItemToolCall
        | R::ItemToolRequestUserInput
        | R::McpServerElicitationRequest => Projected,
        R::AccountChatgptAuthTokensRefresh
        | R::ApplyPatchApproval
        | R::AttestationGenerate
        | R::ExecCommandApproval => Rejected,
    }
}

fn classify_codex_thread_item(kind: CodexThreadItemKind) -> WireDisposition {
    use AbsorbReason::{TransportOrEcho, UnimplementedFeature};
    use CodexThreadItemKind as I;
    use WireDisposition::{Absorbed, Projected};
    match kind {
        I::AgentMessage
        | I::CollabAgentToolCall
        | I::CommandExecution
        | I::ContextCompaction
        | I::DynamicToolCall
        | I::EnteredReviewMode
        | I::ExitedReviewMode
        | I::FileChange
        | I::FunctionCallOutput
        | I::HookPrompt
        | I::ImageGeneration
        | I::ImageView
        | I::McpToolCall
        | I::Plan
        | I::Reasoning
        | I::Sleep
        | I::SubAgentActivity
        | I::WebSearch => Projected,
        I::UserMessage => Absorbed(TransportOrEcho),
        I::BemItemPromoted
        | I::RealtimeSessionClosed
        | I::RealtimeSessionStarted
        | I::TranscriptSegment => Absorbed(UnimplementedFeature),
    }
}

fn classify_claude_inbound(kind: ClaudeInboundType) -> WireDisposition {
    use AbsorbReason::{TransportOrEcho, UnimplementedFeature};
    use ClaudeInboundType as T;
    use WireDisposition::{Absorbed, Projected};
    match kind {
        T::ActiveGoal
        | T::Assistant
        | T::AuthStatus
        | T::ControlCancelRequest
        | T::ControlRequest
        | T::ControlResponse
        | T::RateLimitEvent
        | T::Result
        | T::StreamEvent
        | T::System
        | T::ToolProgress
        | T::User => Projected,
        T::KeepAlive => Absorbed(TransportOrEcho),
        T::ConversationReset | T::PromptSuggestion | T::ToolUseSummary => {
            Absorbed(UnimplementedFeature)
        }
    }
}

fn classify_claude_system_subtype(kind: ClaudeSystemSubtype) -> WireDisposition {
    use AbsorbReason::{InternalTelemetry, UnimplementedFeature};
    use ClaudeSystemSubtype as S;
    use WireDisposition::{Absorbed, Projected};
    match kind {
        S::ApiRetry
        | S::BackgroundTasksChanged
        | S::CommandsChanged
        | S::CompactBoundary
        | S::HookProgress
        | S::HookResponse
        | S::HookStarted
        | S::Informational
        | S::Init
        | S::LocalCommandOutput
        | S::ModelRefusalFallback
        | S::ModelRefusalNoFallback
        | S::Notification
        | S::PermissionDenied
        | S::SessionWritesLost
        | S::Status
        | S::TaskNotification
        | S::TaskProgress
        | S::TaskStarted
        | S::TaskUpdated => Projected,
        S::ControlRequestProgress | S::ThinkingTokens => Absorbed(InternalTelemetry),
        S::ElicitationComplete
        | S::FilesPersisted
        | S::MemoryRecall
        | S::MirrorError
        | S::PluginInstall
        | S::SessionStateChanged
        | S::WorkerShuttingDown => Absorbed(UnimplementedFeature),
    }
}

fn classify_claude_content_block(kind: ClaudeContentBlockKind) -> WireDisposition {
    use AbsorbReason::{CoveredBySiblingFrame, InternalTelemetry, UnimplementedFeature};
    use ClaudeContentBlockKind as B;
    use WireDisposition::{Absorbed, Projected};
    match kind {
        B::BashCodeExecutionToolResult
        | B::CodeExecutionToolResult
        | B::McpToolResult
        | B::McpToolUse
        | B::ServerToolUse
        | B::Text
        | B::TextEditorCodeExecutionToolResult
        | B::Thinking
        | B::ToolUse
        | B::WebFetchToolResult
        | B::WebSearchToolResult => Projected,
        B::Compaction => Absorbed(CoveredBySiblingFrame),
        B::RedactedThinking => Absorbed(InternalTelemetry),
        B::AdvisorToolResult
        | B::ContainerUpload
        | B::Fallback
        | B::McpToolListing
        | B::ToolSearchToolResult => Absorbed(UnimplementedFeature),
    }
}

fn classify_pi_event(kind: PiInboundEventKind) -> WireDisposition {
    use AbsorbReason::{CoveredBySiblingFrame, TransportOrEcho};
    use PiInboundEventKind as E;
    use WireDisposition::{Absorbed, Projected};
    match kind {
        E::AgentEnd
        | E::AgentSettled
        | E::AgentStart
        | E::AutoRetryEnd
        | E::AutoRetryStart
        | E::CompactionEnd
        | E::CompactionStart
        | E::MessageEnd
        | E::MessageStart
        | E::MessageUpdate
        | E::SessionInfoChanged
        | E::SummarizationRetryScheduled
        | E::ThinkingLevelChanged
        | E::ToolExecutionEnd
        | E::ToolExecutionStart
        | E::ToolExecutionUpdate => Projected,
        E::BashExecutionUpdate
        | E::EntryAppended
        | E::QueueUpdate
        | E::SummarizationRetryAttemptStart
        | E::SummarizationRetryFinished
        | E::TurnEnd
        | E::TurnStart => Absorbed(if matches!(kind, E::TurnStart | E::TurnEnd) {
            CoveredBySiblingFrame
        } else {
            TransportOrEcho
        }),
    }
}

fn classify_pi_assistant_event(kind: PiAssistantMessageEventKind) -> WireDisposition {
    use AbsorbReason::CoveredBySiblingFrame;
    use PiAssistantMessageEventKind as A;
    use WireDisposition::{Absorbed, Projected};
    match kind {
        A::TextDelta | A::ThinkingDelta | A::ThinkingEnd | A::ThinkingStart => Projected,
        A::Done
        | A::Error
        | A::Start
        | A::TextEnd
        | A::TextStart
        | A::ToolcallDelta
        | A::ToolcallEnd
        | A::ToolcallStart => Absorbed(CoveredBySiblingFrame),
    }
}

fn classify_pi_ui_method(kind: PiExtensionUiMethod) -> WireDisposition {
    use PiExtensionUiMethod as U;
    match kind {
        U::Confirm
        | U::Editor
        | U::Input
        | U::Notify
        | U::Select
        | U::SetEditorText
        | U::SetStatus
        | U::SetTitle
        | U::SetWidget => WireDisposition::Projected,
    }
}

#[test]
fn every_contract_inbound_kind_parses_into_generated_wire_enums() {
    let codex = contract_for("codex", CODEX_CONTRACT_VERSION).expect("codex contract");
    for kind in codex["in"].as_object().expect("codex in").keys() {
        if let Some(rest) = kind.strip_prefix("notify:") {
            if let Some((method, item)) = rest.split_once(':') {
                let parsed_method =
                    CodexNotificationMethod::parse(method).unwrap_or_else(|| panic!("{method}"));
                let parsed_item =
                    CodexThreadItemKind::parse(item).unwrap_or_else(|| panic!("{item}"));
                let _ = classify_codex_notification(parsed_method);
                let _ = classify_codex_thread_item(parsed_item);
            } else {
                let parsed =
                    CodexNotificationMethod::parse(rest).unwrap_or_else(|| panic!("{rest}"));
                let _ = classify_codex_notification(parsed);
            }
        } else if let Some(method) = kind.strip_prefix("request:") {
            let parsed =
                CodexServerRequestMethod::parse(method).unwrap_or_else(|| panic!("{method}"));
            let _ = classify_codex_server_request(parsed);
        }
    }

    let claude = contract_for("claude", CLAUDE_CONTRACT_VERSION).expect("claude contract");
    for kind in claude["in"].as_object().expect("claude in").keys() {
        let parts: Vec<&str> = kind.split('/').collect();
        let top = ClaudeInboundType::parse(parts[0]).unwrap_or_else(|| panic!("{}", parts[0]));
        let _ = classify_claude_inbound(top);
        if parts[0] == "system" && parts.len() > 1 {
            let sub =
                ClaudeSystemSubtype::parse(parts[1]).unwrap_or_else(|| panic!("{}", parts[1]));
            let _ = classify_claude_system_subtype(sub);
        }
        if parts[0] == "control_request" && parts.len() > 1 {
            assert!(
                ClaudeControlRequestSubtype::parse(parts[1]).is_some(),
                "missing claude control_request subtype {}",
                parts[1]
            );
        }
        if parts.len() >= 3 && parts[0] == "stream_event" && parts[1] == "content_block_start" {
            let block =
                ClaudeContentBlockKind::parse(parts[2]).unwrap_or_else(|| panic!("{}", parts[2]));
            let _ = classify_claude_content_block(block);
        }
    }

    let pi = contract_for("pi", PI_CONTRACT_VERSION).expect("pi contract");
    for kind in pi["in"].as_object().expect("pi in").keys() {
        if kind.starts_with("response/") {
            continue;
        }
        if let Some(method) = kind.strip_prefix("request:") {
            let parsed = PiExtensionUiMethod::parse(method).unwrap_or_else(|| panic!("{method}"));
            let _ = classify_pi_ui_method(parsed);
        } else if let Some(sub) = kind.strip_prefix("message_update/") {
            let parsed = PiAssistantMessageEventKind::parse(sub).unwrap_or_else(|| panic!("{sub}"));
            let _ = classify_pi_assistant_event(parsed);
        } else {
            let parsed = PiInboundEventKind::parse(kind).unwrap_or_else(|| panic!("{kind}"));
            let _ = classify_pi_event(parsed);
        }
    }
}
