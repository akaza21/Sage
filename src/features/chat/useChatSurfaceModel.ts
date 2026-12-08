import { useCallback, useEffect, useMemo, useRef, type FormEvent } from "react";

import type { HarnessDiscoveryPhase } from "../harness";
import { useSessionAccessSelection } from "./state/chatAccessDraftPort";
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
import type { ResourceRef } from "../../domain/resource";
import { terminalTurnStates, type OpenResourceTarget } from "./acp";
import { currentChatUsage } from "./acp/projection/chatUsage";
import { currentNonterminalTurn } from "./acp/turns/currentNonterminalTurn";
import { currentSession, liveTurnStates } from "./acp/turns/acpTurnState";
import {
  resolveChatHarnessModel,
  SESSION_PROMPT_REFUSAL,
  composerDisabledReason,
  sizeReason,
  type SurfaceHarness,
} from "./composer/composerDisabledReason";
import { composerImageAvailability } from "./composer/useComposerImageInput";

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
  composerText?: string;
  attachedContext: readonly AttachedContext[];
  imageUploading?: boolean;
  sending: boolean;
  chatError: string | null;
  chatLoadFailed?: boolean;
  projectTransitioning: boolean;
  focused: boolean;
  acpActions: {
    busy: boolean;
    pendingPrompt?: string | null;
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
    const resolved = resolveChatHarnessModel(
      harnesses,
      selectedHarnessId,
      selectedModelId,
      page,
      discoveryPhase,
    );
    return {
      ...resolved,
      sessionModelId: resolved.nativeSession?.modelId ?? null,
      selectedModelId: selectedModelId as CuratedModelId | null,
      imageInput: composerImageAvailability(
        resolved.selectedSession,
        page,
        resolved.bindingId,
      ),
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
    selectedSession?.capabilities?.prompt === false &&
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
    const canClose = !!nativeSession?.capabilities?.closeSession;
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
  const baseSendBlocked =
    queueSavePending ||
    (useNativeAcp && chatLoadFailed) ||
    imageUploading ||
    (attachedContext.some((context) => context.kind === "image") &&
      !model.imageInput.available);
  const sendBlocked = baseSendBlocked || oversize !== null;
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
  const fallbackReason = legacyAttachments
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
            });
  const reason = accessReason ?? oversize ?? fallbackReason;
  const disabledReason =
    reason ?? (queueAvailable || canPrompt ? null : SESSION_PROMPT_REFUSAL);
  // The session's own refusal: it lacks prompts and no other reason applies,
  // so a session or launch error explains it; a local reason never hides.
  const sessionPromptUnavailable =
    !reason && !queueAvailable && sessionRefusesPrompts;
  const submit = useCallback(
    // The composer names the batch it staged; a queued message never does.
    (
      event: FormEvent,
      stagedRevision?: string | null,
      submittedText?: string,
    ) => {
      event.preventDefault();
      const text = submittedText ?? composerText;
      if (baseSendBlocked || sizeReason(text, attachedContext) !== null) return;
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
          text,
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
      baseSendBlocked,
      bindingId,
      composerEnabled,
      composerText,
      legacyAttachments,
      modelId,
      projectTransitioning,
      queueAvailable,
      queuePrompt,
      sendPrompt,
      useNativeAcp,
    ],
  );
  const matchesOrigin = (origin?: {
    projectId: AcpChatPage["projectId"];
    chatId: AcpChatPage["chatId"];
    sessionId: NonNullable<AcpChatPage["currentSessionId"]>;
  }): origin is {
    projectId: AcpChatPage["projectId"];
    chatId: AcpChatPage["chatId"];
    sessionId: NonNullable<AcpChatPage["currentSessionId"]>;
  } => {
    const c = pageRef.current;
    return !!(
      origin &&
      c?.currentSessionId &&
      c.projectId === origin.projectId &&
      c.chatId === origin.chatId &&
      c.currentSessionId === origin.sessionId
    );
  };
  const openTarget = useCallback(
    (
      mode: "pane" | "editor",
      resource: ResourceRef,
      target: OpenResourceTarget,
      origin?: Parameters<typeof matchesOrigin>[0],
      diffRef?: AgentDiffRef,
    ) => {
      if (!matchesOrigin(origin)) return;
      const base = {
        owner: origin,
        target,
        resource,
        ...(diffRef && { diffRef }),
      };
      if (mode === "pane")
        void import("./state/openAgentArtifact").then(({ openAgentArtifact }) =>
          openAgentArtifact(base),
        );
      else
        void import("./state/openAgentInEditor").then(({ openAgentInEditor }) =>
          openAgentInEditor({ kind: "artifact", ...base }),
        );
    },
    [],
  );
  const openResource = useCallback(
    (
      resource: ResourceRef,
      target: OpenResourceTarget,
      origin?: Parameters<typeof matchesOrigin>[0],
      diffRef?: AgentDiffRef,
    ) => openTarget("pane", resource, target, origin, diffRef),
    [openTarget],
  );
  const openResourceInEditor = useCallback(
    (
      resource: ResourceRef,
      target: OpenResourceTarget,
      origin?: Parameters<typeof matchesOrigin>[0],
      diffRef?: AgentDiffRef,
    ) => openTarget("editor", resource, target, origin, diffRef),
    [openTarget],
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
    composerSizing: {
      accessReason,
      baseSendBlocked,
      fallbackReason,
      sessionRefusesPrompts,
    },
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
    openResourceInEditor,
  };
}
