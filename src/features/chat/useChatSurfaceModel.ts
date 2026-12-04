import { useCallback, useEffect, useMemo, useRef, type FormEvent } from "react";

import type { HarnessDiscoveryPhase } from "../../app/harnessSlice";
import { openAgentArtifact } from "../../app/openAgentArtifact";
import { useSessionAccessSelection } from "../../app/useSessionAccessSelection";
import type {
  AcpChatPage,
  AcpCommandFailure,
  CuratedBindingId,
  CuratedModelId,
  TurnProjection,
} from "../../domain/acp";
import type { AgentDiffRef } from "../../domain/agentDiff";
import type { AttachedContext } from "../../domain/attachedContext";
import { MAX_QUEUED_CHAT_PROMPTS } from "../../domain/chatOwnership";
import type { HarnessDefinition } from "../../domain/harness";
import type { ResourceRef } from "../../domain/workbench";
import { terminalTurnStates, type OpenResourceTarget } from "./acp";
import { currentChatUsage } from "./acp/chatUsage";
import { currentNonterminalTurn } from "./acp/currentNonterminalTurn";
import { currentSession, liveTurnStates } from "./acp/acpTurnState";
import {
  SESSION_PROMPT_REFUSAL,
  composerDisabledReason,
  sizeReason,
} from "./composerDisabledReason";
import { composerImageAvailability } from "./useComposerImageInput";

type SurfaceHarness = Pick<
  HarnessDefinition,
  | "id"
  | "transport"
  | "bindingId"
  | "installState"
  | "source"
  | "name"
  | "signIn"
  | "accessModes"
>;

const discoveryStatus: Partial<Record<HarnessDiscoveryPhase, string>> = {
  checking: "Checking",
  signInRequired: "Sign in required",
  consent: "Sign-in consent",
  waiting: "Waiting for sign in",
  error: "Unavailable",
};

export function useChatSurfaceModel({
  harnesses,
  selectedHarnessId,
  selectedModelId,
  page,
  discoveryPhase,
  composerText = "",
  attachedContext = [],
  imageUploading = false,
  sending = false,
  chatError = null,
  chatLoadFailed = false,
  projectTransitioning = false,
  focused = false,
  acpActions,
  sendPrompt,
  queuePrompt,
  queuedPromptCount = 0,
  queueSavePending = false,
}: {
  harnesses: readonly SurfaceHarness[];
  selectedHarnessId: string | null;
  selectedModelId: string | null;
  page: AcpChatPage | null;
  discoveryPhase: HarnessDiscoveryPhase;
  composerText: string;
  attachedContext: readonly AttachedContext[];
  imageUploading?: boolean;
  sending: boolean;
  chatError: string | null;
  chatLoadFailed?: boolean;
  projectTransitioning: boolean;
  focused: boolean;
  acpActions: {
    busy: boolean;
    error: string | null;
    errorKind?: AcpCommandFailure["kind"] | null;
    modeError?: string | null;
    modeChanging?: boolean;
    cancellableTurnId: TurnProjection["id"] | null;
    submit: (
      text: string,
      attachedContext: readonly AttachedContext[],
      bindingId: CuratedBindingId,
      modelId: CuratedModelId | null,
      staged?: { revision: string },
    ) => Promise<unknown>;
    cancel: (turnId: TurnProjection["id"]) => Promise<unknown>;
    close: () => Promise<unknown>;
    end: () => Promise<unknown>;
  };
  sendPrompt: () => Promise<unknown>;
  queuePrompt?: (bindingId: string, modelId: string | null) => Promise<boolean>;
  queuedPromptCount?: number;
  queueSavePending?: boolean;
}) {
  const model = useMemo(() => {
    const selectedHarness = harnesses.find(
      (harness) => harness.id === selectedHarnessId,
    );
    const useNativeAcp = selectedHarness?.transport === "acp";
    const bindingId =
      useNativeAcp && selectedHarness?.bindingId
        ? (selectedHarness.bindingId as CuratedBindingId)
        : null;
    const session = page ? currentSession(page) : null;
    const nativeSession = session && !session.legacy ? session : undefined;
    const sessionHarnessId =
      nativeSession?.runtimeEpoch &&
      !["closed", "failed", "incompatible"].includes(nativeSession.state)
        ? (harnesses.find(
            (harness) =>
              harness.transport === "acp" &&
              harness.bindingId === nativeSession.bindingId,
          )?.id ?? null)
        : null;
    const selectedSession =
      nativeSession &&
      nativeSession.bindingId === bindingId &&
      nativeSession.modelId === selectedModelId
        ? nativeSession
        : null;
    const harnessAvailable = selectedHarness?.installState === "available";
    const availableBinding = !!(useNativeAcp && harnessAvailable && bindingId);
    const harnessStatus = !selectedHarness
      ? "No harness"
      : (discoveryStatus[discoveryPhase] ??
        (selectedHarness.source === "development"
          ? "Test simulator"
          : !harnessAvailable
            ? selectedHarness.installState === "installing"
              ? "Installing"
              : "Unavailable"
            : selectedSession?.state === "active"
              ? "Live"
              : selectedSession
                ? `${selectedSession.state[0].toUpperCase()}${selectedSession.state.slice(1)}`
                : "Ready"));
    return {
      selectedHarness,
      useNativeAcp,
      bindingId,
      nativeSession,
      selectedSession,
      sessionHarnessId,
      sessionModelId: nativeSession?.modelId ?? null,
      selectedModelId: selectedModelId as CuratedModelId | null,
      harnessAvailable,
      availableBinding,
      harnessStatus,
      imageInput: composerImageAvailability(selectedSession, page, bindingId),
    };
  }, [discoveryPhase, harnesses, page, selectedHarnessId, selectedModelId]);
  const {
    selectedHarness,
    useNativeAcp,
    bindingId,
    nativeSession,
    selectedSession,
    harnessAvailable,
    availableBinding,
    selectedModelId: modelId,
  } = model;
  const accessBindingId = selectedSession?.bindingId ?? bindingId;
  const access = useSessionAccessSelection(
    accessBindingId,
    selectedHarness?.accessModes,
  );
  const accessReason = availableBinding ? access.reason : null;
  const pageRef = useRef(page);
  useEffect(() => {
    pageRef.current = page;
  }, [page]);
  // A session the next send starts (a new one, or one whose slow first start
  // was abandoned with the pending capabilities) learns them on that start.
  const sessionRefusesPrompts =
    selectedSession?.capabilities.prompt === false &&
    !selectedSession.nextRuntimeEpoch;
  const turnEligibility = useMemo(() => {
    const activeAcpTurn = useNativeAcp ? currentNonterminalTurn(page) : null;
    const workingTurnCount =
      useNativeAcp && page?.currentSessionId
        ? page.turns.filter(
            (turn) =>
              turn.sessionId === page.currentSessionId &&
              !terminalTurnStates.has(turn.state),
          ).length
        : 0;
    const hasRuntime = !!(useNativeAcp && nativeSession?.runtimeEpoch);
    const canClose = !!nativeSession?.capabilities.closeSession;
    return {
      activeAcpTurn,
      workingTurnCount,
      canCloseSession: hasRuntime && canClose && !activeAcpTurn,
      canEndSession: hasRuntime && !canClose,
      canPrompt: useNativeAcp
        ? !!(
            page &&
            harnessAvailable &&
            bindingId &&
            discoveryPhase === "ready"
          )
        : harnessAvailable,
      usage: useNativeAcp && selectedSession ? currentChatUsage(page) : null,
    };
  }, [
    bindingId,
    discoveryPhase,
    harnessAvailable,
    nativeSession,
    page,
    selectedSession,
    useNativeAcp,
  ]);
  const {
    activeAcpTurn,
    workingTurnCount,
    canCloseSession,
    canEndSession,
    canPrompt: protocolCanPrompt,
    usage,
  } = turnEligibility;
  const canPrompt =
    protocolCanPrompt && !accessReason && !sessionRefusesPrompts;
  const actionBusy = useNativeAcp ? acpActions.busy : sending;
  const legacyAttachments = !useNativeAcp && attachedContext.length > 0;
  const oversize = sizeReason(composerText, attachedContext);
  const sendBlocked =
    queueSavePending ||
    (useNativeAcp && chatLoadFailed) ||
    oversize !== null ||
    imageUploading ||
    (attachedContext.some((context) => context.kind === "image") &&
      !model.imageInput.available);
  const queueAvailable = !!(
    useNativeAcp &&
    activeAcpTurn &&
    liveTurnStates.has(activeAcpTurn.state) &&
    canPrompt &&
    !actionBusy &&
    !projectTransitioning &&
    !queueSavePending &&
    queuedPromptCount < MAX_QUEUED_CHAT_PROMPTS
  );
  const composerEnabled =
    canPrompt && !(useNativeAcp && chatLoadFailed) && !legacyAttachments;
  const reason =
    accessReason ??
    oversize ??
    (legacyAttachments
      ? "Attached context requires an ACP harness. Remove it or select an ACP harness."
      : queueSavePending
        ? "Saving queued message."
        : activeAcpTurn && queuedPromptCount >= MAX_QUEUED_CHAT_PROMPTS
          ? `Queue is full (${MAX_QUEUED_CHAT_PROMPTS} messages).`
          : queueAvailable
            ? null
            : composerDisabledReason({
                ...model,
                actionBusy,
                activeTurn: !!activeAcpTurn,
                chatLoadFailed,
                chatLoading: !page && !chatLoadFailed,
                harnessDiscoveryPhase: discoveryPhase,
                projectTransitioning,
              }));
  const disabledReason =
    reason ?? (queueAvailable || canPrompt ? null : SESSION_PROMPT_REFUSAL);
  // The session's own refusal: it lacks prompts and no other reason applies,
  // so a session or launch error explains it; a local reason never hides.
  const sessionPromptUnavailable =
    !reason && !queueAvailable && sessionRefusesPrompts;
  const submit = useCallback(
    // The composer names the batch it staged; a queued message never does.
    (event: FormEvent, stagedRevision?: string | null) => {
      event.preventDefault();
      if (sendBlocked) return;
      if (activeAcpTurn) {
        if (queueAvailable && bindingId) void queuePrompt?.(bindingId, modelId);
        return;
      }
      if (useNativeAcp) {
        if (
          !bindingId ||
          !composerEnabled ||
          actionBusy ||
          projectTransitioning
        )
          return;
        void acpActions.submit(
          composerText,
          attachedContext,
          bindingId,
          modelId,
          ...(stagedRevision ? [{ revision: stagedRevision }] : []),
        );
        return;
      }
      if (legacyAttachments) return;
      void sendPrompt();
    },
    [
      acpActions,
      activeAcpTurn,
      actionBusy,
      attachedContext,
      bindingId,
      composerEnabled,
      composerText,
      legacyAttachments,
      modelId,
      projectTransitioning,
      queueAvailable,
      queuePrompt,
      sendBlocked,
      sendPrompt,
      useNativeAcp,
    ],
  );
  const openResource = useCallback(
    (
      resource: ResourceRef,
      target: OpenResourceTarget,
      origin?: {
        projectId: AcpChatPage["projectId"];
        chatId: AcpChatPage["chatId"];
        sessionId: NonNullable<AcpChatPage["currentSessionId"]>;
      },
      diffRef?: AgentDiffRef,
    ) => {
      const current = pageRef.current;
      if (
        !origin ||
        !current?.currentSessionId ||
        current.projectId !== origin.projectId ||
        current.chatId !== origin.chatId ||
        current.currentSessionId !== origin.sessionId
      )
        return;
      void openAgentArtifact({
        owner: origin,
        target,
        resource,
        ...(diffRef ? { diffRef } : {}),
      });
    },
    [],
  );
  // A chat with no head session, or one switching harness/model mid-chat:
  // the next send starts a new session, so access and effort draft against
  // the target harness immediately (endedPage stays headless-only).
  const headless = page && !page.currentSessionId ? page : undefined;
  const switching =
    !!(bindingId && nativeSession) &&
    (nativeSession.bindingId !== bindingId ||
      (modelId !== null && nativeSession.modelId !== modelId));
  return {
    ...model,
    accessTarget: {
      bindingId: accessBindingId,
      draftChatId: headless || switching ? page?.chatId : undefined,
      endedPage: headless,
    },
    foregroundError: acpActions.error ?? chatError,
    modeError: useNativeAcp ? (acpActions.modeError ?? null) : null,
    modeChanging: useNativeAcp && (acpActions.modeChanging ?? false),
    actionBusy,
    activeAcpTurn,
    workingTurnCount,
    canCloseSession,
    canEndSession,
    canPrompt,
    sessionPromptUnavailable,
    usage,
    composerEnabled,
    sendBlocked,
    queueAvailable,
    composerHotkeyEnabled:
      focused && composerEnabled && !actionBusy && !projectTransitioning,
    disabledReason,
    submit,
    closeSession: () => void acpActions.close(),
    endSession: () => void acpActions.end(),
    cancelTurn:
      useNativeAcp && acpActions.cancellableTurnId
        ? () => void acpActions.cancel(acpActions.cancellableTurnId!)
        : null,
    steerAvailable: !!(
      useNativeAcp &&
      activeAcpTurn &&
      (page ? currentSession(page) : null)?.capabilities?.activeTurnSteer
    ),
    openResource,
  };
}
