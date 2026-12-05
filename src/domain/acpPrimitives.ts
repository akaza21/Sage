import type { AcpGoalCapabilities } from "./acpGoal";

type Brand<Value, Name extends string> = Value & {
  readonly __sageBrand: Name;
};

export type SageProjectId = Brand<string, "SageProjectId">;
export type SageRootId = Brand<string, "SageRootId">;
export type SageChatId = Brand<string, "SageChatId">;
export type SageAgentSessionId = Brand<string, "SageAgentSessionId">;
export type SageTurnId = Brand<string, "SageTurnId">;
export type SageItemId = Brand<string, "SageItemId">;
export type SageActivityId = Brand<string, "SageActivityId">;
export type SagePermissionRequestId = Brand<string, "SagePermissionRequestId">;
export type ClientIntentId = Brand<string, "ClientIntentId">;
export type CuratedBindingId = Brand<string, "CuratedBindingId">;
export type CuratedModelId = Brand<string, "CuratedModelId">;
export type AcpPageCursor = Brand<string, "AcpPageCursor">;
export type ProjectionRevision = Brand<string, "ProjectionRevision">;
export type ProjectGeneration = Brand<string, "ProjectGeneration">;
export type RuntimeEpoch = Brand<string, "RuntimeEpoch">;
export type EntityRevision = Brand<string, "EntityRevision">;

export type AgentSessionState =
  | "created"
  | "starting"
  | "ready"
  | "active"
  | "recovering"
  | "closing"
  | "closed"
  | "failed"
  | "incompatible";

export type SessionResidency = "hot" | "cold";

export const TURN_STATES = [
  "queued",
  "sending",
  "running",
  "waitingModel",
  "waitingTool",
  "waitingApproval",
  "waitingUser",
  "cancelling",
  "completed",
  "interrupted",
  "cancelled",
  "failed",
  "deliveryUnknown",
] as const;

export type TurnState = (typeof TURN_STATES)[number];

export const TERMINAL_TURN_STATES: ReadonlySet<TurnState> = new Set([
  "completed",
  "interrupted",
  "cancelled",
  "failed",
  "deliveryUnknown",
]);

export type TurnTerminalReason =
  | "authRequired"
  | "harnessExited"
  | "protocolError"
  | "cancelledByUser"
  | "refusedVersion"
  | "timeout"
  | "usageLimit"
  | "other";

export const ITEM_LIFECYCLES = [
  "started",
  "streaming",
  "completed",
  "failed",
  "cancelled",
  "unsupported",
] as const;

export type ItemLifecycle = (typeof ITEM_LIFECYCLES)[number];

export const TERMINAL_ITEM_LIFECYCLES: ReadonlySet<ItemLifecycle> = new Set([
  "completed",
  "failed",
  "cancelled",
  "unsupported",
]);

export interface AcpItemIdentity {
  id: SageItemId;
  projectId: SageProjectId;
  chatId: SageChatId;
  sessionId: SageAgentSessionId;
  turnId: SageTurnId;
  runtimeEpoch: RuntimeEpoch;
  ordinal: number;
  origin: "primary" | "harnessActivity";
  activityId: SageActivityId | null;
  lifecycle: ItemLifecycle;
  revision: EntityRevision;
  createdAt: number;
  updatedAt: number;
  terminalAt: number | null;
}

export type ToolState =
  | "pending"
  | "inProgress"
  | "waitingForApproval"
  | "completed"
  | "failed"
  | "declined"
  | "cancelled";

export type ActivityState =
  "observed" | "active" | "completed" | "failed" | "cancelled" | "unsupported";

interface AcpRewindEffects {
  conversation: boolean;
  files: boolean;
  /** Not decoded: the rewind dialog asks the native side for its preview. */
  filePreview?: boolean;
}

interface AcpRewindCapability {
  effects: AcpRewindEffects;
  targets: "latestTurn" | "anyTurn" | "anyUserMessage";
  forkAt: boolean;
  onResume: boolean;
  runtimeCheckpoint?: boolean;
  /** Forks only through the latest turn, whatever `targets` admits. */
  forkLatest?: boolean;
}

export interface AcpCapabilitySet {
  schemaVersion: 1;
  protocolVersion: string;
  newSession: boolean;
  resumeSession: boolean;
  loadSession: boolean;
  closeSession: boolean;
  prompt: boolean;
  /** Absent in older sessions; native admission treats absence as unsupported. */
  promptResources?: boolean;
  /** Standard ACP `promptCapabilities.image`; absent means unsupported. */
  promptImages?: boolean;
  cancel: boolean;
  rewind?: AcpRewindCapability;
  nativeSessionImport?: boolean;
  nativeSessionCompact?: boolean;
  nativeReview?: boolean;
  nativeBackgroundTerminals?: boolean;
  /** Sage reads one background task's output, a bounded tail at a time. */
  backgroundTaskOutputRead?: boolean;
  goal?: AcpGoalCapabilities;
  activeTurnSteer: boolean;
  childConversationProjection: boolean;
  childTranscriptRead: boolean;
  /** The harness takes a written reason with a refusal; absent means not. */
  permissionRejectReason?: boolean;
  /** The model may be picked while a turn runs; it applies from the next
   * turn. Absent means not. */
  modelChangeDuringTurn?: boolean;
  collaborationEventProjection: boolean;
  multiRootExtensionSchemaId: string | null;
  modelCount: number;
  configCount: number;
}
