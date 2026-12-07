import type { FormEvent, ReactNode, RefObject } from "react";
import type { HarnessDefinition } from "../../domain/harness";
import type {
  SessionAccessMode,
  SessionAccessModeCapability,
} from "../../domain/sessionAccessMode";
import type { NoticeSeverity } from "../../ui/Notice";
import type { HarnessDiscoveryPhase } from "../../app/harnessSlice";
import type { AcpGoalCapabilities, AcpGoalState } from "../../domain/acpGoal";
import type {
  AcpConfigValue,
  AcpSessionConfig,
} from "../../domain/acpSessionConfig";
import type { AttachedContext } from "../../domain/attachedContext";
import type { QueuedChatPrompt } from "../../domain/chatOwnership";
import type { ChatUsage } from "./acp/chatUsage";
import type { PasteAttachability } from "./composerPasteText";
import type { EndedPage } from "./endedSession";
import type { AcpUsageRequest } from "../../domain/acpUsage";
import type { AcpChatPage, AcpCommandFailure } from "../../domain/acp";
import type { ACCESS_ICONS } from "./composerAccessIcons";
import type { AvailableAcpCommand } from "../../services/acpCommandsDesktop";
import type { ImageAction } from "./useComposerImageInput";

export interface ComposerAccessTarget {
  bindingId?: string | null;
  draftChatId?: string;
  endedPage?: EndedPage;
}

export interface ChatComposerRegionProps {
  draftPickers?: ControlledDraftPickers;
  /** Kept mounted while an approval holds the slot, so the draft survives. */
  hidden?: boolean;
  approvalSlot?: ReactNode;
  onEditSummaryMount?: (element: HTMLDivElement | null) => void;
  composerRef: RefObject<HTMLTextAreaElement | null>;
  fieldId: string;
  dictationScope: string;
  commandChatId?: string;
  sessionId?: string | null;
  descriptionId: string;
  disabledReasonId: string;
  text: string;
  attachedContext: readonly AttachedContext[];
  pasteSession?: PasteAttachability["session"];
  imagePreviews?: Readonly<Record<string, string>>;
  imageUploading?: boolean;
  enabled: boolean;
  sendBlocked?: boolean;
  actionBusy: boolean;
  activeTurn: boolean;
  queueAvailable?: boolean;
  queuedPrompts?: readonly QueuedChatPrompt[];
  steerAvailable?: boolean;
  projectTransitioning: boolean;
  workbenchError?: ComposerProblem | null;
  chatError: ComposerProblem | null;
  chatAuth?: {
    page: AcpChatPage | null | undefined;
    errorKind: AcpCommandFailure["kind"] | null;
    boundChatId?: string | null;
  };
  accessTarget?: ComposerAccessTarget;
  availableBinding: boolean;
  canPrompt: boolean;
  discoveryPhase: HarnessDiscoveryPhase;
  sessionHarnessId?: string | null;
  sessionModelId?: string | null;
  selectedHarnessId: string | null;
  selectedModelId: string | null;
  sessionPromptUnavailable?: boolean;
  /** The harness takes a model or effort pick while a turn runs. */
  modelChangeDuringTurn?: boolean;
  sessionConfig: AcpSessionConfig | null;
  modePending: boolean;
  modeError?: string | null;
  focused: boolean;
  onSetSessionMode: (modeId: string) => Promise<unknown>;
  onSetSessionConfigOption: (
    configId: string,
    value: AcpConfigValue,
  ) => Promise<unknown>;
  onSelectHarness: (harnessId: string) => Promise<void>;
  onCompact?: () => void;
  onSelectModel: (modelId: string) => void;
  missingBindingNotice: boolean;
  disabledReason: string | null;
  onRetryLoad?: (() => void) | null;
  /** The chat's project; none for a side chat, which cannot switch it. */
  project: { name: string; isInternal?: boolean } | null | undefined;
  newChat?: boolean;
  usage?: ChatUsage | null;
  usageRequest?: AcpUsageRequest | null;
  goal?: AcpGoalState;
  /** Native goal operations of the live session; absent while offline. */
  goalCapabilities?: AcpGoalCapabilities;
  onSubmit: (
    event: FormEvent<HTMLFormElement>,
    stagedRevision?: string | null,
  ) => void;
  onTextChange: (text: string) => void;
  onRemoveContext: (context: AttachedContext) => void;
  imageInputAvailable?: boolean;
  imageInputDisabledReason?: string | null;
  onAddImages?: (files: File[]) => void;
  onCancelTurn?: (() => void) | null;
  /** Stop for a pending first send, enabled even while its action is busy. */
  onStop?: () => void;
  onDeleteQueuedPrompt?: (id: string) => void;
  onRetryQueuedPrompt?: (id: string) => void;
  onSteerQueuedPrompt?: (id: string) => void;
}

export interface ComposerProblem {
  /** Canonical identity built from problem kind and owning resource scope. */
  identity: string;
  /** An attachment problem keeps its own copy when channels merge. */
  subject?: "attachment";
  message: ReactNode;
  severity: NoticeSeverity;
}

export type ComposerStatusNoticeProps = Partial<
  Pick<ChatComposerRegionProps, "workbenchError" | "chatError" | "chatAuth">
> & {
  imageStatus?: ComposerProblem | null;
  /** The composer's own notices around its status: `before` is blocking,
   * `after` is information. */
  before?: ReactNode;
  after?: ReactNode;
  signInHarness?: Pick<HarnessDefinition, "name" | "signIn"> | null;
  authRecovery?: {
    harnessId: string;
    scope: string;
    receivedAt?: number | null;
    onSignedIn: () => void;
  };
};

export interface ControlledDraftPickers {
  access: SessionAccessMode | null;
  effort: string | null;
  onAccessChange: (value: SessionAccessMode) => void;
  onEffortChange: (value: string) => void;
}

export interface AccessView {
  candidates: readonly SessionAccessModeCapability[];
  effective: SessionAccessMode | null;
  defaultMode?: SessionAccessMode | null;
  error?: string | null;
  sessionId?: string;
  onDraft?: (mode: SessionAccessMode) => void;
  icon?: (typeof ACCESS_ICONS)["ask"];
  tone?: string;
}

export interface ComposerAccessControlProps {
  bindingId: string;
  harnessName: string;
  value?: SessionAccessMode | null;
  onChange?: (value: SessionAccessMode) => void;
  /** The mode the access menu opens on confirming, as Plan turning off asks. */
  confirmation?: SessionAccessMode | null;
  /** The chat whose access is drafted; given only while its next send starts a session. */
  chatId?: string;
  /** The chat while it has no head: its last session hands its access on. */
  endedPage?: EndedPage;
  capabilities: readonly SessionAccessModeCapability[] | undefined;
  sessionConfig?: AcpSessionConfig | null;
  disabled: boolean;
  /** A turn is running: access holds until it ends, and the pill says so. */
  busy?: boolean;
  open: boolean;
  onToggle: () => void;
  onDismiss: () => void;
}

export type PlanAccessTarget = Pick<
  ComposerAccessControlProps,
  | "bindingId"
  | "chatId"
  | "endedPage"
  | "sessionConfig"
  | "capabilities"
  | "value"
  | "onChange"
> & {
  /** Opens the access menu, on `confirm`'s confirmation when given. */
  onOpenAccess: (confirm?: SessionAccessMode) => void;
};

export type ComposerAddActionsProps = {
  boundChatId?: string;
  /** The new-chat draft's pickers. Only rows needing no session are offered. */
  draftPickers?: ControlledDraftPickers;
  sessionConfig: AcpSessionConfig | null;
  projectAction?: ReactNode;
  planAccess?: PlanAccessTarget;
  pending: boolean;
  disabled: boolean;
  onAttachFiles?: () => void;
  imageAction?: ImageAction;
  attachRefusalChatId?: string;
  onOpenGoal?: () => void;
  onClearGoal?: () => void;
  goalUnobserved?: boolean;
  harnessName?: string;
  onCompact?: () => void;
  onOpenUsage?: () => void;
  onOpenMcp?: () => void;
  onOpenExtensions?: () => void;
  onPickCommand?: (command: AvailableAcpCommand, input: string) => void;
  onClose: () => void;
  onSetSessionMode: (id: string) => Promise<unknown>;
  onSetSessionConfigOption: (
    id: string,
    value: AcpConfigValue,
  ) => Promise<unknown>;
};

export type ComposerMenuActions = Pick<
  ComposerAddActionsProps,
  | "onAttachFiles"
  | "imageAction"
  | "boundChatId"
  | "attachRefusalChatId"
  | "onOpenGoal"
  | "onClearGoal"
  | "goalUnobserved"
  | "onCompact"
>;

export type ComposerOptionsProps = ComposerAddActionsProps & {
  accessModes?: readonly SessionAccessModeCapability[];
  id: string;
  selectionKey: string;
  focused: boolean;
  onModeRemoved: () => void;
  triggerRef: RefObject<HTMLButtonElement | null>;
  onDismiss: () => void;
};

export interface UnifiedHarnessPickerProps {
  harnesses: readonly HarnessDefinition[];
  selectedHarnessId: string | null;
  selectedHarness: HarnessDefinition | null;
  discoveryPhase?: HarnessDiscoveryPhase;
  attention: boolean;
  canContinueInNewChat?: boolean;
  switchingHarness?: boolean;
  harnessSwitchDisabled: boolean;
  modelsLoading?: boolean;
  onSelectHarness: (harnessId: string, modelId?: string | null) => void;
}
