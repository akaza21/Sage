export type {
  AcpChatPage,
  AcpItem,
  AgentEditDisposition,
  AgentEditDispositionState,
  AgentSessionProjection,
  FileChangeProjection,
  HarnessActivityProjection,
  SafeResourceLocation,
  ToolPresentation,
  TurnProjection,
  TurnSessionActivity,
} from "./acp/acpProjection";
import type { AcpChatPage, AcpItem } from "./acp/acpProjection";
import type { AcpSessionAction } from "./acp/acpSessionAction";
import type { AttachedContext } from "./attachedContext";
export type { AcpReviewTarget, AcpSessionAction } from "./acp/acpSessionAction";

export type {
  AnswerUserInputRequest,
  AnswerUserInputResponse,
  PermissionDecision,
  PermissionState,
  ResolvePermissionDecisionRequest,
  ResolvePermissionDecisionResponse,
  UserInputAnswer,
  UserInputQuestion,
  UserInputRequest,
} from "./acp/acpPermission";

export type {
  AcpCapabilitySet,
  AcpItemIdentity,
  AcpPageCursor,
  ClientIntentId,
  CuratedBindingId,
  CuratedModelId,
  EntityRevision,
  ProjectGeneration,
  ProjectionRevision,
  RuntimeEpoch,
  SageAgentSessionId,
  SageChatId,
  SageItemId,
  SagePermissionRequestId,
  SageProjectId,
  SageRootId,
  SageTurnId,
  ToolState,
  TurnState,
  TurnTerminalReason,
} from "./acp/acpPrimitives";
export {
  ITEM_LIFECYCLES,
  TERMINAL_ITEM_LIFECYCLES,
  TERMINAL_TURN_STATES,
  TURN_STATES,
} from "./acp/acpPrimitives";
import type {
  AcpPageCursor,
  ClientIntentId,
  CuratedBindingId,
  CuratedModelId,
  EntityRevision,
  ProjectGeneration,
  ProjectionRevision,
  RuntimeEpoch,
  SageAgentSessionId,
  SageChatId,
  SageItemId,
  SageProjectId,
  SageTurnId,
  TurnState,
} from "./acp/acpPrimitives";
import type { AcpConfigValue } from "./acp/acpSessionConfig";
export type {
  AcpSessionConfig,
  AcpSessionConfigChangedV1,
  AcpConfigOption,
  AcpConfigValue,
} from "./acp/acpSessionConfig";
export interface SetAcpSessionModeRequest extends AcpSessionMutationIntent {
  expectedConfigRevision: string;
  modeId: string;
}
export interface SetAcpSessionConfigOptionRequest extends AcpSessionMutationIntent {
  expectedConfigRevision: string;
  configId: string;
  value: AcpConfigValue;
}
/** Stores the choice; the session applies it before its next prompt. */
export interface QueueAcpSessionConfigChoiceRequest {
  projectId: SageProjectId;
  projectGeneration: ProjectGeneration;
  chatId: SageChatId;
  expectedProjectionRevision: ProjectionRevision;
  sessionId: SageAgentSessionId;
  choice: { modeId: string } | { configId: string; value: AcpConfigValue };
}

export interface GetAcpChatPageRequest {
  projectId: SageProjectId;
  projectGeneration: ProjectGeneration;
  chatId: SageChatId;
  cursor: AcpPageCursor | null;
  forkHistoryFor?: SageChatId;
}

export interface GetCodexDiscoveryRequest {
  refresh?: boolean;
  projectId: SageProjectId;
  projectGeneration: ProjectGeneration;
  bindingId: CuratedBindingId;
}

export interface CodexDiscoveryModel {
  id: CuratedModelId;
  name: string;
  isDefault: boolean;
  /** The thinking levels the model takes, as its session will offer them. */
  effortLevels?: readonly string[];
}

export type CodexAccount =
  "managedChatgpt" | "apiKey" | "providerManaged" | "signedOut";

export interface CodexDiscoveryResponse {
  projectId: SageProjectId;
  projectGeneration: ProjectGeneration;
  rootId: string;
  bindingId: CuratedBindingId;
  runtimeEpoch: RuntimeEpoch;
  account: CodexAccount;
  accountReadStartedAt: number;
  models: readonly CodexDiscoveryModel[];
  defaultModelId: CuratedModelId | null;
}

export interface CodexAuthScope {
  projectId: SageProjectId;
  projectGeneration: ProjectGeneration;
  bindingId: CuratedBindingId;
}

export type CodexAuthPhase = "signedOut" | "waiting" | "recovery" | "signedIn";

export interface CodexAuthResponse extends CodexAuthScope {
  phase: CodexAuthPhase;
  revision: string;
}

interface AcpMutationIntent {
  projectId: SageProjectId;
  projectGeneration: ProjectGeneration;
  chatId: SageChatId;
  expectedProjectionRevision: ProjectionRevision;
  clientIntentId: ClientIntentId;
}

export interface AcpSessionMutationIntent extends AcpMutationIntent {
  sessionId: SageAgentSessionId;
  runtimeEpoch: RuntimeEpoch;
}

export interface RunAcpSessionActionRequest extends AcpSessionMutationIntent {
  action: AcpSessionAction;
}

export interface StartAcpSessionRequest extends AcpMutationIntent {
  bindingId: CuratedBindingId;
  modelId: CuratedModelId | null;
  effort?: string;
  replaceHead?: boolean;
  carryContext?: boolean;
}

interface AcpTurnContent {
  prompt: string;
  attachedContext?: readonly AttachedContext[];
}

/**
 * Native refuses a Retry whose files are no longer held rather than sending it
 * without them.
 */
export type StagedSelection = { revision: string } | { retryOf: SageTurnId };

export type SendAcpTurnRequest =
  | (AcpSessionMutationIntent &
      AcpTurnContent & { target: "session"; staged?: StagedSelection })
  | (AcpMutationIntent &
      AcpTurnContent & {
        target: "newSession";
        bindingId: CuratedBindingId;
        modelId: CuratedModelId | null;
      });

export interface CancelAcpTurnRequest extends AcpSessionMutationIntent {
  turnId: SageTurnId;
  expectedTurnState: TurnState;
  expectedTurnRevision: EntityRevision;
}

export interface SteerAcpTurnRequest extends AcpSessionMutationIntent {
  turnId: SageTurnId;
  expectedTurnRevision: EntityRevision;
  prompt: string;
  attachedContext?: readonly AttachedContext[];
}

export type ActivateAcpSessionRequest = AcpSessionMutationIntent;
export type CloseAcpSessionRequest = AcpSessionMutationIntent;
export type EndAcpSessionRequest = AcpSessionMutationIntent;

export interface AcpMutationResult {
  projection: AcpChatPage;
}

export interface AcpProjectionChangedEvent {
  projectId: SageProjectId;
  chatId: SageChatId;
  sessionId: SageAgentSessionId;
  projectionRevision: ProjectionRevision;
}

export interface AcpProjectionItemAppend {
  itemId: SageItemId;
  revision: EntityRevision;
  field: "text" | "summary";
  offset: number;
  appendText: string;
  updatedAt: number;
}

export interface AcpProjectionDeltaEvent {
  projectId: SageProjectId;
  chatId: SageChatId;
  sessionId: SageAgentSessionId;
  projectionRevision: ProjectionRevision;
  turnId: SageTurnId;
  turnRevision?: EntityRevision;
  items: readonly AcpItem[];
  itemAppends?: readonly AcpProjectionItemAppend[];
}

type AcpCommandFailureDetail =
  | {
      kind: "unavailable";
      reason:
        | "desktopRuntimeUnavailable"
        | "bindingUnavailable"
        | "capabilityUnavailable"
        | "platformUnsupported"
        | "sessionUnavailable"
        | "imageInputUnsupported";
      message: string;
    }
  | {
      kind: "conflict";
      resource:
        | "projectGeneration"
        | "configRevision"
        | "projectionRevision"
        | "session"
        | "runtimeEpoch"
        | "turnState"
        | "turnRevision"
        | "clientIntent"
        | "steerOutcomeUnknown";
      message: string;
    }
  | {
      kind: "capacity";
      resource:
        | "activeTurn"
        | "liveTree"
        | "history"
        | "pageRead"
        | "storage"
        | "queue";
      limit: number;
      message: string;
    }
  | { kind: "invalidRequest"; message: string }
  | { kind: "signInRequired"; message: string }
  | { kind: "rejected"; message: string }
  | { kind: "recoveryRequired"; message: string }
  | { kind: "internal"; message: string };

export type AcpCommandFailure = AcpCommandFailureDetail & {
  promptDispatch?: "notStarted" | "unknown";
  terminalAt?: number;
  accountReadStartedAt?: number;
};

interface AcpChatRailStatus {
  status: "idle" | "working" | "waiting" | "recovering" | "complete" | "failed";
  attention?: "approval" | "input" | "signIn";
  label: string;
  live: boolean;
}

export interface AcpChatStatus {
  projectId: SageProjectId;
  chatId: SageChatId;
  title: string;
  latestTurn: {
    state: TurnState;
    updatedAt: number;
    createdAt: number;
    terminalAt: number | null;
    /** The turn failed because the harness needs a sign-in. */
    signIn?: true;
    /** The settled turn's session still runs background work. */
    background?: true;
  } | null;
  /** Rust-projected rail status & attention (`sage_ui_model::ChatRailStatusViewModel`). */
  rail: AcpChatRailStatus;
}
