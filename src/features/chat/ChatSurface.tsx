import { useCallback, useContext, useLayoutEffect, useRef } from "react";
import { useRetainedElement } from "../../ui/useRetainedElement";
import {
  AgentSessionChromeContext,
  usePinnedAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import {
  useActiveTabId,
  useChatMessages,
  useHarnesses,
  useNativeTransitionEpoch,
  useOpenProject,
  useProjectTransitioning,
  useWorkbenchError,
} from "../../app/workbenchReads";
import { usePendingFirstSendForChat } from "./state/selectors";
import { setPendingFirstSendState } from "./state/chatActionSelectors";
import { composerProblem } from "./composer/ComposerStatusNotices";
import { BoundChatComposerRegion } from "./composer/BoundChatComposerRegion";
import { lazyParts } from "../../ui/lazyPartsFactory";
import { ChatTranscript } from "./transcript/ChatTranscript";
import { useUsageRequest } from "./acp/projection/chatUsage";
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
import { LiveActivityPart, SlashPart } from "./composer/composerLazyParts";

const EMPTY_PROJECT_ROOTS = [] as const;

export function ChatSurface({ chatId }: { chatId?: string } = {}) {
  const focusedChatId = usePinnedAgentChatOwner();
  const setAgentSessionChrome = useContext(AgentSessionChromeContext);
  const activeTabId = useActiveTabId();
  const messages = useChatMessages();
  const harnesses = useHarnesses();
  const epoch = useNativeTransitionEpoch();
  const project = useOpenProject();
  const projectTransitioning = useProjectTransitioning();
  const error = useWorkbenchError();
  const {
    page: acpPage,
    selectedHarnessId,
    selectedModelId,
    discoveryPhase,
    chooseHarness,
    chooseModel,
  } = useChatHarnessSelection(chatId);
  const meta = useBoundChatComposerMeta(chatId, acpPage ?? null);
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
  const surface = useChatSurfaceModel({
    harnesses,
    selectedHarnessId,
    selectedModelId,
    page: acpPage,
    discoveryPhase,
    attachedContext: meta.attachedContext,
    imageUploading: meta.imageUploading,
    sending: meta.sending,
    chatError: meta.chatError,
    chatLoadFailed: Boolean(acpLoadFailure.error),
    projectTransitioning,
    focused,
    acpActions,
    sendPrompt: meta.sendPrompt,
    queuePrompt: meta.queuePrompt,
    queuedPromptCount: meta.queuedPrompts.length,
    queueSavePending: meta.queuedPrompts.some(
      (prompt) => prompt.status === "saving",
    ),
  });
  const {
    selectedHarness,
    selectedSession,
    useNativeAcp,
    availableBinding,
    foregroundError,
    modeError,
    modeChanging,
    actionBusy,
    activeAcpTurn,
    canPrompt,
    sessionHarnessId,
    accessTarget,
    sessionModelId,
    usage,
    composerEnabled,
    queueAvailable,
    composerHotkeyEnabled,
    submit,
    cancelTurn,
    steerAvailable,
  } = surface;
  const usageRequest = useUsageRequest(useNativeAcp ? acpPage : null, epoch);
  useAgentSessionChromePublisher(
    setAgentSessionChrome,
    chatId,
    focusedChatId,
    {
      harnessStatus: surface.harnessStatus,
      canCloseSession: surface.canCloseSession,
      canEndSession: surface.canEndSession,
      busy: actionBusy || Boolean(activeAcpTurn) || projectTransitioning,
      acpPage: useNativeAcp ? (acpPage ?? null) : null,
      messages,
    },
    { closeSession: surface.closeSession, endSession: surface.endSession },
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
  const pendingFirstSend = usePendingFirstSendForChat(chatId);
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
  const latestActionsRef = useRef({
    acpActions,
    retry,
    setComposerText: meta.setComposerText,
  });
  useLayoutEffect(() => {
    latestActionsRef.current = {
      acpActions,
      retry,
      setComposerText: meta.setComposerText,
    };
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
          workingTurnCount={surface.workingTurnCount}
          projectTransitioning={projectTransitioning}
          busy={actionBusy || Boolean(activeAcpTurn)}
          canCloseSession={surface.canCloseSession}
          canEndSession={surface.canEndSession}
          closeSession={surface.closeSession}
          endSession={surface.endSession}
          harnessStatus={surface.harnessStatus}
        />
      ) : null}

      <ChatTranscript
        chatId={chatId}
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
        onOpenResource={surface.openResource}
        onOpenInEditor={surface.openResourceInEditor}
        {...acpHistory}
        messages={messages}
        developmentSimulator={selectedHarness?.source === "development"}
        onRetry={canRetry ? retryLastTurn : undefined}
        onReviewChanges={
          canSessionAction("reviewChanges") ? reviewChanges : undefined
        }
        followEndOwnerKey={chatId ?? "primary"}
        followEndRevision={followEndRevision}
        followEndSendKey={followEndSendKey}
        followEndRunning={Boolean(activeAcpTurn || optimisticPrompt)}
        pendingPrompt={activeAcpTurn ? null : optimisticPrompt}
        homeHarnessName={selectedHarness?.name}
        homeModelId={selectedModelId}
        onSelectStarter={selectStarter}
      />

      {useNativeAcp && acpPage ? (
        <LiveActivityPart
          part="ChatLiveActivityFooter"
          chatId={chatId ?? null}
          page={acpPage}
        />
      ) : null}

      <BoundChatComposerRegion
        chatId={chatId}
        sizing={surface.composerSizing}
        approvalSlot={approval.slot}
        onEditSummaryMount={setEditSummaryContainer}
        composerRef={composerRef}
        fieldId={composerFieldId}
        dictationScope={chatId ?? activeTabId ?? ""}
        commandChatId={chatId}
        sessionId={acpPage?.currentSessionId ?? null}
        descriptionId={`${composerFieldId}-description`}
        disabledReasonId={`${composerFieldId}-disabled-reason`}
        attachedContext={meta.attachedContext}
        pasteSession={selectedSession}
        imagePreviews={meta.imagePreviews}
        imageUploading={meta.imageUploading}
        imageInputAvailable={surface.imageInput.available}
        imageInputDisabledReason={surface.imageInput.reason}
        onAddImages={useNativeAcp ? meta.addImages : undefined}
        enabled={composerEnabled && !firstSendPending}
        actionBusy={actionBusy || firstSendPending}
        activeTurn={Boolean(activeAcpTurn) || firstSendPending}
        onStop={
          firstSendPending ? () => setPendingFirstSendState(null) : undefined
        }
        queueAvailable={queueAvailable}
        queuedPrompts={meta.queuedPrompts}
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
        onCompact={canSessionAction("compact") ? compactSession : undefined}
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
        onTextChange={meta.setComposerText}
        onRemoveContext={meta.removeAttachedContext}
        onCancelTurn={cancelTurn}
        onDeleteQueuedPrompt={(id) => meta.updateQueuedPrompt(id, "deleted")}
        onRetryQueuedPrompt={(id) => meta.updateQueuedPrompt(id, "queued")}
        onSteerQueuedPrompt={(id) =>
          meta.steerQueuedPrompt(id, acpActions.steer)
        }
      />
    </section>
  );
}
