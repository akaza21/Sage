import { useCallback, useContext, useLayoutEffect, useRef } from "react";
import { useRetainedElement } from "../../ui/useRetainedElement";
import {
  AgentSessionChromeContext,
  usePinnedAgentChatOwner,
} from "../../app/chat/agentChatOwner";
import { useWorkbenchStore } from "../../app/store";
import { composerProblem } from "./composer/ComposerStatusNotices";
import { BoundChatComposerRegion } from "./composer/BoundChatComposerRegion";
import { ChatTranscript } from "./transcript/ChatTranscript";
import { useUsageRequest } from "./acp/projection/useUsageRequest";
import {
  latestRetryPrompt,
  sessionActionAvailable,
  sessionActions,
  useAcpChatActions,
  useAcpChatHistory,
  useAcpChatLoadFailure,
  useAcpRetentionIncomplete,
  useRendererRecreationFocus,
} from "./acp";
import { useComposerFocusHotkey } from "./composer/composerChrome";
import { lazyParts } from "../../ui/lazyPartsFactory";
import { isSideChatId } from "../../shared/state/sideChatState";
import { isNewProjectChat } from "./home/newProjectChat";
import { useAgentSessionChromePublisher } from "./useAgentSessionChromePublisher";
import { useApprovalSlot } from "./harness-controls/useApprovalSlot";
import { useBoundChatComposerMeta } from "./composer/useBoundChatComposer";
import { useChatHarnessSelection } from "./harness-controls/useChatHarnessSelection";
import { useChatSurfaceModel } from "./useChatSurfaceModel";
import { useTerminalTurnFocus } from "./composer/useTerminalTurnFocus";
import {
  restoredSessionConfigView,
  withSessionConfigNotice,
} from "./harness-controls/restoredSessionConfigView";
import type * as SessionHeaderChunk from "./ChatSessionHeader";
const SessionHeaderPart = lazyParts<typeof SessionHeaderChunk>(
  () => import("./ChatSessionHeader"),
);
import { SlashPart } from "./composer/composerLazyParts";

const EMPTY_PROJECT_ROOTS = [] as const;

export function ChatSurface({ chatId }: { chatId?: string } = {}) {
  const focusedChatId = usePinnedAgentChatOwner();
  const setAgentSessionChrome = useContext(AgentSessionChromeContext);
  const messages = useWorkbenchStore((state) => state.messages);
  const activeTabId = useWorkbenchStore((state) => state.activeTabId);
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  const {
    page: acpPage,
    selectedHarnessId,
    selectedModelId,
    discoveryPhase,
    chooseHarness,
    chooseModel,
  } = useChatHarnessSelection(chatId);
  const {
    attachedContext,
    imagePreviews,
    imageUploading,
    addImages,
    queuedPrompts,
    sending,
    chatError,
    setComposerText,
    removeAttachedContext,
    sendPrompt,
    queuePrompt,
    updateQueuedPrompt,
    steerQueuedPrompt,
  } = useBoundChatComposerMeta(chatId, acpPage ?? null);
  const projectTransitioning = useWorkbenchStore((s) => s.projectTransitioning);
  const epoch = useWorkbenchStore((state) => state.nativeTransitionEpoch);
  const project = useWorkbenchStore((state) => state.project);
  const error = useWorkbenchStore((state) => state.error);
  const acpRetentionIncomplete = useAcpRetentionIncomplete(chatId);
  const acpLoadFailure = useAcpChatLoadFailure(chatId);
  const acpActions = useAcpChatActions(chatId);
  const acpHistory = useAcpChatHistory(chatId);
  const surfaceRef = useRef<HTMLElement>(null);
  const messageListRef = useRef<HTMLDivElement>(null);
  const transcriptContentRef = useRef<HTMLDivElement>(null);
  const endRef = useRef<HTMLDivElement>(null);
  const composerRef = useRef<HTMLTextAreaElement>(null);
  const [editSummaryContainer, setEditSummaryContainer] =
    useRetainedElement<HTMLDivElement>();
  const composerFieldId = chatId ? `prompt-${chatId}` : "prompt";
  const focused = chatId == null || focusedChatId === chatId;
  const {
    selectedHarness,
    selectedSession,
    useNativeAcp,
    availableBinding,
    harnessStatus,
    foregroundError,
    modeError,
    modeChanging,
    actionBusy,
    activeAcpTurn,
    workingTurnCount,
    canCloseSession,
    canEndSession,
    canPrompt,
    sessionHarnessId,
    accessTarget,
    sessionModelId,
    usage,
    composerEnabled,
    composerSizing,
    queueAvailable,
    composerHotkeyEnabled,
    imageInput,
    submit,
    closeSession,
    endSession,
    cancelTurn,
    steerAvailable,
    openResource,
    openResourceInEditor,
  } = useChatSurfaceModel({
    harnesses,
    selectedHarnessId,
    selectedModelId,
    page: acpPage,
    discoveryPhase,
    attachedContext,
    imageUploading,
    sending,
    chatError,
    chatLoadFailed: Boolean(acpLoadFailure.error),
    projectTransitioning,
    focused,
    acpActions,
    sendPrompt,
    queuePrompt,
    queuedPromptCount: queuedPrompts.length,
    queueSavePending: queuedPrompts.some(
      (prompt) => prompt.status === "saving",
    ),
  });
  const usageRequest = useUsageRequest(useNativeAcp ? acpPage : null, epoch);
  useAgentSessionChromePublisher(
    setAgentSessionChrome,
    chatId,
    focusedChatId,
    {
      harnessStatus,
      canCloseSession,
      canEndSession,
      busy: actionBusy || Boolean(activeAcpTurn) || projectTransitioning,
      acpPage: useNativeAcp ? (acpPage ?? null) : null,
      messages,
    },
    { closeSession, endSession },
    composerRef,
  );
  const approval = useApprovalSlot(
    activeAcpTurn,
    chatId ?? activeTabId,
    composerRef,
    { focused, onCancelTurn: cancelTurn ?? undefined },
  );
  useRendererRecreationFocus(surfaceRef, focused ? acpPage : null);
  useComposerFocusHotkey(composerRef, composerHotkeyEnabled);
  const pendingFirstSend = useWorkbenchStore((state) =>
    chatId && state.pendingFirstSend?.chatId === chatId
      ? state.pendingFirstSend
      : null,
  );
  const firstSendPending = Boolean(pendingFirstSend);
  const optimisticPrompt =
    acpActions.pendingPrompt ??
    ((pendingFirstSend && "text" in pendingFirstSend
      ? pendingFirstSend.text.trim()
      : "") ||
      null);
  const canSessionAction = (kind: keyof typeof sessionActions) =>
    useNativeAcp &&
    !actionBusy &&
    !projectTransitioning &&
    sessionActionAvailable(acpPage, sessionActions[kind].kind);
  const retry = acpPage && latestRetryPrompt(acpPage);
  const latestActionsRef = useRef({ acpActions, retry, setComposerText });
  useLayoutEffect(() => {
    latestActionsRef.current = { acpActions, retry, setComposerText };
  });
  const retryLastTurn = useCallback(() => {
    const { retry: r, acpActions: a } = latestActionsRef.current;
    if (!r) return;
    if (r.action) return void a.runSessionAction(r.action);
    // Retry resends what that turn carried, never the next one's paste.
    void a.submit(r.prompt, [], r.bindingId, r.modelId, { retryOf: r.turnId });
  }, []);
  const reviewChanges = useCallback(
    () =>
      void latestActionsRef.current.acpActions.runSessionAction(
        sessionActions.reviewChanges,
      ),
    [],
  );
  const compactSession = useCallback(
    () =>
      void latestActionsRef.current.acpActions.runSessionAction(
        sessionActions.compact,
      ),
    [],
  );
  const selectStarter = useCallback((prompt: string) => {
    latestActionsRef.current.setComposerText(prompt);
    composerRef.current?.focus();
  }, []);
  const canRetry = Boolean(
    useNativeAcp &&
    !projectTransitioning &&
    !actionBusy &&
    !activeAcpTurn &&
    retry &&
    (!retry.action || sessionActionAvailable(acpPage, retry.action.kind)),
  );
  const canReviewChanges = canSessionAction("reviewChanges");
  const canCompact = canSessionAction("compact");
  const lastMessage = messages.at(-1);
  const followEndSendKey =
    optimisticPrompt ?? (lastMessage?.role === "user" ? lastMessage.id : null);
  const followEndRevision = `${messages.length}:${acpPage?.projectionRevision ?? ""}${optimisticPrompt ? ":1" : ""}`;

  useTerminalTurnFocus({
    page: acpPage,
    activeTurn: activeAcpTurn,
    actionBusy,
    canPrompt,
    focused,
    projectTransitioning,
    surfaceRef,
    composerRef,
  });
  const newChat = isNewProjectChat({
    useNativeAcp,
    page: acpPage,
    project,
    projectTransitioning,
    ...acpHistory,
    retentionIncomplete: acpRetentionIncomplete,
  });
  const boundSession =
    acpPage?.sessions.find(
      (session) => session.id === acpPage.currentSessionId,
    ) ?? acpPage?.sessions.at(-1);
  const sideChat = isSideChatId(acpPage?.chatId ?? chatId);
  return (
    <section
      ref={surfaceRef}
      className={`chat-surface${setAgentSessionChrome ? " chat-surface--agent" : ""}`}
      aria-label="Agent chat"
    >
      {/* A pending first send is always this chat's (see firstSendPending). */}
      {firstSendPending ? (
        <SlashPart
          part="FirstChatSend"
          chatId={chatId!}
          page={acpPage}
          actions={acpActions}
        />
      ) : null}
      {!setAgentSessionChrome ? (
        <SessionHeaderPart
          part="ChatSessionHeader"
          workingTurnCount={workingTurnCount}
          projectTransitioning={projectTransitioning}
          busy={actionBusy || Boolean(activeAcpTurn)}
          canCloseSession={canCloseSession}
          canEndSession={canEndSession}
          closeSession={closeSession}
          endSession={endSession}
          harnessStatus={harnessStatus}
        />
      ) : null}

      <ChatTranscript
        editSummaryContainer={editSummaryContainer}
        transcriptRef={messageListRef}
        contentRef={transcriptContentRef}
        endRef={endRef}
        projectTransitioning={projectTransitioning}
        project={project}
        useNativeAcp={useNativeAcp}
        page={acpPage}
        focused={focused}
        projectRoots={project?.roots ?? EMPTY_PROJECT_ROOTS}
        retentionIncomplete={acpRetentionIncomplete}
        onOpenResource={openResource}
        onOpenInEditor={openResourceInEditor}
        {...acpHistory}
        messages={messages}
        developmentSimulator={selectedHarness?.source === "development"}
        onRetry={canRetry ? retryLastTurn : undefined}
        onReviewChanges={canReviewChanges ? reviewChanges : undefined}
        followEndOwnerKey={chatId ?? "primary"}
        followEndRevision={followEndRevision}
        followEndSendKey={followEndSendKey}
        followEndRunning={Boolean(activeAcpTurn || optimisticPrompt)}
        pendingPrompt={activeAcpTurn ? null : optimisticPrompt}
        homeHarnessName={selectedHarness?.name}
        homeModelId={selectedModelId}
        onSelectStarter={selectStarter}
      />

      <BoundChatComposerRegion
        chatId={chatId}
        sizing={composerSizing}
        approvalSlot={approval.slot}
        onEditSummaryMount={setEditSummaryContainer}
        composerRef={composerRef}
        fieldId={composerFieldId}
        dictationScope={chatId ?? activeTabId ?? ""}
        commandChatId={chatId}
        sessionId={acpPage?.currentSessionId ?? null}
        descriptionId={`${composerFieldId}-description`}
        disabledReasonId={`${composerFieldId}-disabled-reason`}
        attachedContext={attachedContext}
        pasteSession={selectedSession}
        imagePreviews={imagePreviews}
        imageUploading={imageUploading}
        imageInputAvailable={imageInput.available}
        imageInputDisabledReason={imageInput.reason}
        onAddImages={useNativeAcp ? addImages : undefined}
        enabled={composerEnabled && !firstSendPending}
        actionBusy={actionBusy || firstSendPending}
        activeTurn={Boolean(activeAcpTurn) || firstSendPending}
        onStop={
          firstSendPending
            ? () => useWorkbenchStore.setState({ pendingFirstSend: null })
            : undefined
        }
        queueAvailable={queueAvailable}
        queuedPrompts={queuedPrompts}
        steerAvailable={steerAvailable}
        projectTransitioning={projectTransitioning}
        workbenchError={composerProblem(
          "workspace",
          [project?.id, epoch],
          error,
        )}
        chatError={composerProblem(
          acpActions.errorKind ?? "command",
          [chatId ?? activeTabId, acpPage?.currentSessionId],
          foregroundError,
        )}
        chatAuth={{
          page: acpPage,
          errorKind: acpActions.errorKind,
          boundChatId: chatId,
        }}
        accessTarget={accessTarget}
        availableBinding={availableBinding}
        canPrompt={canPrompt}
        discoveryPhase={discoveryPhase}
        sessionHarnessId={sessionHarnessId}
        sessionModelId={sessionModelId}
        selectedHarnessId={selectedHarnessId}
        selectedModelId={selectedModelId}
        modelChangeDuringTurn={Boolean(
          boundSession?.runtimeEpoch &&
          boundSession.capabilities.modelChangeDuringTurn,
        )}
        sessionConfig={withSessionConfigNotice(
          acpPage?.sessionConfig ??
            restoredSessionConfigView(
              acpPage,
              selectedHarness?.bindingId,
              selectedModelId,
            ),
          acpPage?.sessionConfigNotice,
        )}
        modePending={modeChanging}
        modeError={modeError}
        focused={focused}
        onSetSessionMode={acpActions.setSessionMode}
        onSetSessionConfigOption={acpActions.setSessionConfigOption}
        onCompact={canCompact ? compactSession : undefined}
        onSelectHarness={chooseHarness}
        onSelectModel={chooseModel}
        missingBindingNotice={useNativeAcp && !availableBinding}
        onRetryLoad={acpLoadFailure.error ? acpLoadFailure.retry : null}
        project={sideChat ? null : project}
        newChat={newChat && !sideChat}
        usage={usage}
        usageRequest={usageRequest}
        goal={(useNativeAcp && acpPage?.goal) || { kind: "unsupported" }}
        goalCapabilities={
          boundSession?.runtimeEpoch
            ? boundSession.capabilities.goal
            : undefined
        }
        onSubmitText={submit}
        onTextChange={setComposerText}
        onRemoveContext={removeAttachedContext}
        onCancelTurn={cancelTurn}
        onDeleteQueuedPrompt={(id) => updateQueuedPrompt(id, "deleted")}
        onRetryQueuedPrompt={(id) => updateQueuedPrompt(id, "queued")}
        onSteerQueuedPrompt={(id) => steerQueuedPrompt(id, acpActions.steer)}
      />
    </section>
  );
}
