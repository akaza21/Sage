import type { AttachedContext } from "../attachedContext";
import type { AcpSessionAction } from "./acpSessionAction";
import type { AcpTurnCommand } from "./acpCommand";
import type { AcpImagePayload } from "./acpSessionAction";
import type { AcpGoalState } from "./acpGoal";
import type {
  AcpRestoredSessionConfig,
  AcpSessionConfig,
  AcpSessionConfigNotice,
} from "./acpSessionConfig";
import type { BrowserOperationProjection } from "../browserOperation";
import type { FilePairMetadata } from "../agentDiff";
import type { UserInputAnswer, UserInputRequest } from "./acpPermission";
import type {
  ActivityState,
  AgentSessionState,
  EntityRevision,
  ProjectionRevision,
  RuntimeEpoch,
  SageActivityId,
  SageAgentSessionId,
  SageChatId,
  SageItemId,
  SagePermissionRequestId,
  SageProjectId,
  SageTurnId,
  ToolState,
  TurnState,
  TurnTerminalReason,
  CuratedBindingId,
  CuratedModelId,
  SessionResidency,
  AcpCapabilitySet,
  AcpPageCursor,
  AcpItemIdentity,
} from "./acpPrimitives";
import type { PermissionState } from "./acpPermission";
import type { ResourceRef } from "../resource";

export type SafeResourceLocation =
  | { kind: "resource"; resource: ResourceRef }
  | {
      kind: "unavailable";
      reason:
        | "ambiguousRoot"
        | "foreign"
        | "missing"
        | "noncanonical"
        | "unsupported";
      label: string;
      displayResource?: ResourceRef | null;
    };

/** Byte cap of a running tool's status line; native `TOOL_PROGRESS_BYTES`. */
export const TOOL_PROGRESS_BYTES = 512;

export interface ToolOutputSpillRef {
  digest: string;
  totalBytes: number;
  lines: number;
}

export type ToolPresentation =
  | {
      kind: "read" | "edit" | "delete" | "imageView";
      label: string;
      resources: readonly SafeResourceLocation[];
    }
  /** The query, when supplied, is the item's `inputSummary`. */
  | { kind: "webSearch"; label: string }
  | {
      kind: "move";
      label: string;
      resources: readonly SafeResourceLocation[];
      originalResources: readonly SafeResourceLocation[];
    }
  | {
      kind: "search";
      label: string;
      querySummary: string;
      resources: readonly SafeResourceLocation[];
      matchCount: number | null;
      truncated: boolean;
    }
  | {
      kind: "execute";
      label: string;
      summary: string | null;
      cwd: SafeResourceLocation | null;
      exitCode: number | null;
      outputTail: string | null;
      outputTruncated: boolean;
      outputHead?: string;
      outputTotalBytes?: number;
      outputOmittedBytes?: number;
      outputOmittedLines?: number;
      outputSpill?: ToolOutputSpillRef;
      resources: readonly SafeResourceLocation[];
      activity: "ordinary" | "declaredTest";
    }
  | {
      kind: "fetch";
      label: string;
      url: string | null;
      summary: string | null;
    }
  | { kind: "think"; label: string; summary: string | null }
  | {
      kind: "switchMode";
      label: string;
      modeId: string | null;
      modeLabel: string | null;
    }
  | {
      kind: "mcp";
      label: string;
      serverLabel: string;
      toolLabel: string;
      argumentsSummary: string | null;
      resultSummary: string | null;
      /** Running status only; omitted after the call becomes terminal. */
      progress?: string;
    }
  | {
      kind: "subagent";
      label: string;
      activityId: SageActivityId | null;
      taskLifecycle?: boolean;
    }
  | {
      kind: "other";
      label: string;
      rawKind: string | null;
      summary: string | null;
    };

export type FileOperation = "created" | "updated" | "deleted";

export type FileChangeProjection = FilePairMetadata & {
  resource: SafeResourceLocation;
  operation: FileOperation;
  originalResource: SafeResourceLocation | null;
  summary: string;
  additions: number | null;
  deletions: number | null;
};

export type AgentEditDispositionState = "accepted" | "rejected";

export interface AgentEditDisposition {
  projectId: SageProjectId;
  chatId: SageChatId;
  sessionId: SageAgentSessionId;
  turnId: SageTurnId;
  expectedRevision: EntityRevision;
  state: AgentEditDispositionState;
}

type PlainItem<Kind extends string, Payload> = AcpItemIdentity & {
  kind: Kind;
  toolState: null;
  payload: Payload;
};

type ToolItem<Kind extends string, Payload> = AcpItemIdentity & {
  kind: Kind;
  toolState: ToolState;
  payload: Payload;
};

export type AcpItem =
  | PlainItem<"text", { role: "user" | "assistant" | "system"; text: string }>
  /** A message the user steered into the running Turn, at its place. */
  | PlainItem<"userPrompt", { text: string }>
  /** Decoded where it renders, in the extension message chunk. */
  | PlainItem<"extensionMessage", Record<string, unknown>>
  | PlainItem<"thoughtSummary", { summary: string }>
  | PlainItem<"compactionNotice", Record<string, never>>
  | PlainItem<
      "plan",
      {
        entries: readonly {
          label: string;
          state: "pending" | "inProgress" | "completed" | "failed" | "skipped";
        }[];
      }
    >
  | ToolItem<
      "toolCall",
      {
        presentation: ToolPresentation;
        inputSummary: string | null;
        outputSummary?: string | null;
      }
    >
  | PlainItem<
      "fileChangeDiff",
      { changes: readonly FileChangeProjection[]; truncated: boolean }
    >
  | PlainItem<"image", AcpImagePayload>
  | ToolItem<
      "permissionRequest",
      {
        requestId: SagePermissionRequestId;
        state: PermissionState;
        label: string;
        summary: string;
        /** `browserDeveloper` is a developer-mode card. */
        source?: "harness" | "browser" | "browserDeveloper";
        offeredOptionKinds?: Array<
          "allow_once" | "allow_always" | "reject_once" | "reject_always"
        > | null;
        category?: ToolPresentation["kind"] | "extension";
        reason?: string | null;
        /** The harness takes a reason with a refusal (rendered as a write-in). */
        acceptsDenyReason?: boolean | null;
        /** "Always allow" scopes the harness offers, each its own option. */
        alwaysAllowScopes?: readonly { id: string; label: string }[] | null;
        /** Questions for the user, rather than a request for approval. */
        userInput?: UserInputRequest | null;
        /**
         * The non-secret answers the host kept with a settled question,
         * matched to its questions by `questionId`. Absent on older items:
         * the summary then shows the questions only.
         */
        answers?: readonly UserInputAnswer[] | null;
      }
    >
  | PlainItem<
      "error",
      {
        kind?: "attempt" | "notice";
        code: string;
        message: string;
        recoverable: boolean;
      }
    >
  | PlainItem<
      "unsupported",
      { category: string; summary: string; truncated: boolean }
    >
  | PlainItem<
      "collaboration",
      {
        activityId: SageActivityId | null;
        label: string;
        summary: string;
        receiverLabels: readonly string[];
        operation?: string | null;
        agentKey?: string | null;
        agentKeys?: readonly string[];
        agentStates?: readonly (readonly [string, string])[];
        /** Children settled after this row's turn ended with no known end time. */
        untimedAgents?: readonly string[];
        /** Children shown in their recorded current state, which no other row's earlier report overrides. */
        currentAgents?: readonly string[];
      }
    >;

export interface HarnessActivityProjection {
  id: SageActivityId;
  turnId: SageTurnId;
  parentActivityId: SageActivityId | null;
  parentItemId: SageItemId;
  role: "root" | "fork" | "child" | "unknown";
  lifecycle: ActivityState;
  depth: number;
  provenance: {
    schemaVersion: 1;
    sourceKind: "tool" | "extension" | "collaboration" | "unknown";
    externalKind: string;
    extensionSchemaId: string | null;
    safeLabel: string | null;
  };
  revision: EntityRevision;
}

/**
 * Native `TurnSessionActivityProjection`; a Turn holds at most
 * `SESSION_ACTIVITIES_MAX`.
 */
export interface TurnSessionActivity {
  kind: string;
  label: string;
  state: "running" | "completed" | "failed" | "cancelled";
  progress?: string;
}

export const SESSION_ACTIVITIES_MAX = 16;

export interface TurnProjection {
  conversationTarget?: boolean;
  attachedContext?: readonly AttachedContext[];
  sessionAction?: AcpSessionAction;
  unrecognizedAction?: true;
  command?: AcpTurnCommand;
  id: SageTurnId;
  sessionId: SageAgentSessionId;
  runtimeEpoch: RuntimeEpoch;
  ordinal: number;
  state: TurnState;
  revision: EntityRevision;
  createdAt: number;
  updatedAt: number;
  terminalAt: number | null;
  usage?: {
    inputTokens: number;
    outputTokens: number;
    totalTokens: number;
    contextWindow?: number;
  };
  terminalReason?: {
    kind: TurnTerminalReason;
    message?: string;
    remediation?: string;
    resetsAtMs?: number;
  };
  items: readonly AcpItem[];
  activities: readonly HarnessActivityProjection[];
  browserOperations: readonly BrowserOperationProjection[];
  browserOperationsCollapsed: number;
  sessionActivities?: readonly TurnSessionActivity[];
}

export interface AgentSessionProjection {
  id: SageAgentSessionId;
  ordinal: number;
  bindingId: CuratedBindingId;
  modelId: CuratedModelId | null;
  state: AgentSessionState;
  residency: SessionResidency;
  runtimeEpoch: RuntimeEpoch | null;
  nextRuntimeEpoch: RuntimeEpoch | null;
  capabilities: AcpCapabilitySet;
  permissionRequests: boolean;
  revision: EntityRevision;
  projectionRevision: ProjectionRevision;
  legacy: boolean;
}

/** Most notices one session keeps (Rust `SESSION_NOTICES_MAX`). */
export const SESSION_NOTICES_MAX = 16;

export interface SessionNotice {
  /** Stable problem kind + scope when supplied by the native record. */
  identity?: string;
  level: "info" | "warning" | "error";
  diagnostic?: boolean;
  text: string;
  source: string | null;
  /** A harness usage-limit report; read only by the composer banner. */
  usageLimit?: unknown;
}

export interface AcpChatPage {
  sessionConfig?: AcpSessionConfig | null;
  restoredSessionConfig?: AcpRestoredSessionConfig | null;
  sessionConfigNotice?: AcpSessionConfigNotice | null;
  goal?: AcpGoalState;
  /** The current session's live runtime reports usage limits. */
  usage?: true;
  /** Undecoded; the panel that shows it decodes it (`decodeSessionSurface`). */
  sessionSurface?: unknown;
  projectId: SageProjectId;
  chatId: SageChatId;
  title: string;
  projectionRevision: ProjectionRevision;
  currentSessionId: SageAgentSessionId | null;
  sessions: readonly AgentSessionProjection[];
  turns: readonly TurnProjection[];
  nextCursor: AcpPageCursor | null;
  /** The Chat this one was natively forked from (Rust `chat_lineage`). */
  forkedFrom?: SageChatId;
  /** The parent Turn the fork carries history through, inclusive. */
  forkedFromTurnId?: SageTurnId;
  importedHistory?: true;
  /**
   * Child-transcript invalidation epoch (opaque). It moves without the
   * projection revision, so child activity never stales a user action.
   */
  childProjectionEpoch?: number;
  /** Current session's newest notices, oldest first, at most 16. */
  sessionNotices?: readonly SessionNotice[];
}
