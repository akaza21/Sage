import {
  Activity,
  Fragment,
  memo,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { useStore } from "zustand";
import {
  acpProjectionStoreFor,
  pinAcpProjectionIds,
} from "../app/acpProjectionRegistry";
import {
  type AgentSessionChrome,
  AgentSessionChromeContext,
  pinAgentChatOwner,
  releaseAgentChatOwner,
  usePinnedAgentChatOwner,
} from "../app/agentChatOwner";
import { draftShownFor } from "../app/newChatDraftSlice";
import { useWorkbenchStore } from "../app/store";
import { whenIdle } from "../ui/whenIdle";
import { ChatSurface } from "../features/chat/ChatSurface";
import { pinUnreadAckIds } from "../features/chat/acp/chatUnread";
import { AcpProjectionOwnerContext } from "../features/chat/acp/AcpProjectionOwnerContext";
import { projectChatLiveSnapshot } from "../features/chat/acp/chatLiveSnapshot";
import { lazyParts } from "../features/chat/lazyParts";
import { TranscriptPart } from "../features/chat/transcriptLazy";
import { AgentChatCenterHeader as ChatCenterHeader } from "./AgentChatCenterHeader";
import {
  AgentChatRuntimeContext,
  AgentChatToolbarContext,
} from "./AgentChatRuntimeContext";
import { AgentChatPane } from "./AgentChatPane";
import { AgentTaskHeader } from "./AgentTaskHeader";
import { AgentSplitChatPickerPart } from "./agentTaskHeaderLazy";
import type * as SplitterChunk from "./AgentChatSplitter";
import {
  resolveFocusedBrowseOwner,
  useAgentPersistentSplit,
  useSplitNarrowCheck,
} from "./agentChatSplit";
import { isSideChatId, useSideChatState } from "./sideChatState";
import { useRetainedHarnessBrowse } from "./useRetainedHarnessBrowse";
import { useNotificationVisibility } from "./useTurnNotifications";
import { ViewedChatReadMark } from "./ViewedChatReadMark";
import { collectChatTabIds, focusedAgentChatId } from "./workbenchWindowMode";

const SplitterPart = lazyParts<typeof SplitterChunk>(
  () => import("./AgentChatSplitter"),
);
import type * as DraftChunk from "../features/chat/NewChatDraftSurface";
const DraftPart = lazyParts<typeof DraftChunk>(
  () => import("../features/chat/NewChatDraftSurface"),
);
const AgentChatCenterHeader = memo(ChatCenterHeader);

export function AgentChatPanes({
  visible = true,
  compact = false,
  navigationCollapsed = false,
}: {
  visible?: boolean;
  compact?: boolean;
  navigationCollapsed?: boolean;
}) {
  const draftOpened = useWorkbenchStore((s) => s.agentCenter === "draft");
  const draftLoadFailed = useWorkbenchStore(
    (s) => s.newChatDraftOpenOutcome === "failed",
  );
  useEffect(
    () =>
      visible
        ? whenIdle(() => void DraftPart.preload().catch(() => {}))
        : undefined,
    [visible],
  );
  const runtime = useContext(AgentChatRuntimeContext);
  const toolbarNode = useContext(AgentChatToolbarContext);
  const tabs = useWorkbenchStore((s) => s.tabs);
  const activeTabId = useWorkbenchStore((s) => s.activeTabId);
  const { activateTab } = useWorkbenchStore.getState();
  const project = useWorkbenchStore((s) => s.project);
  const projectGeneration = useWorkbenchStore((s) => s.projectGeneration);
  const nativeTransitionEpoch = useWorkbenchStore(
    (s) => s.nativeTransitionEpoch,
  );
  const projectTransitioning = useWorkbenchStore((s) => s.projectTransitioning);
  const [sessionChromeById, setSessionChromeById] = useState<
    Readonly<Record<string, AgentSessionChrome>>
  >({});
  const publishSessionChrome = useCallback(
    (chatId: string, chrome: AgentSessionChrome | null) =>
      setSessionChromeById(({ [chatId]: _w, ...rest }) =>
        chrome ? { ...rest, [chatId]: chrome } : rest,
      ),
    [],
  );
  const panesRef = useRef<HTMLDivElement>(null);
  const [splitPickerSignal, setSplitPickerSignal] = useState(0);
  const previousFocusedId = usePinnedAgentChatOwner();
  const [lastFocusedId, setLastFocusedId] = useState<string | null>(null);
  const chatIds = useMemo(() => collectChatTabIds(tabs), [tabs]);
  const sideSplitPercent = useSideChatState((s) => s.split);
  const activePair = useSideChatState((s) => {
    const e =
      s.pairedSub?.id === s.pairedId
        ? s.pairedSub
        : s.sides.find((c) => c.id === s.pairedId);
    return e &&
      e.projectId === project?.id &&
      chatIds.includes(e.id) &&
      chatIds.includes(e.parentChatId)
      ? e
      : null;
  });
  const ephemeralSplitRequested =
    !draftOpened &&
    !!activePair &&
    (!activeTabId ||
      !chatIds.includes(activeTabId) ||
      activeTabId === activePair.id ||
      activeTabId === activePair.parentChatId);
  const projectId = project?.id ?? null;
  const { activePersistentPair, swapSplit, closeSplitSlot } =
    useAgentPersistentSplit({
      projectId,
      projectTransitioning,
      draftOpened,
      ephemeralSplitRequested,
      chatIds,
    });
  const [pairLeftId, pairRightId] = ephemeralSplitRequested
    ? [activePair.parentChatId, activePair.id]
    : [
        activePersistentPair?.primaryChatId ?? null,
        activePersistentPair?.secondaryChatId ?? null,
      ];
  const splitRequested = pairLeftId !== null && pairRightId !== null;
  const narrow = useSplitNarrowCheck(
    panesRef,
    visible && splitRequested && !compact,
  );
  const splitPercent = ephemeralSplitRequested
    ? sideSplitPercent
    : (activePersistentPair?.splitPercent ?? sideSplitPercent);
  const focusCandidates = useMemo(
    () => (splitRequested ? [pairLeftId, pairRightId] : chatIds),
    [chatIds, pairLeftId, pairRightId, splitRequested],
  );
  const shownChatId = focusedAgentChatId(
    focusCandidates,
    activeTabId,
    previousFocusedId ?? lastFocusedId,
  );
  const draftShown = useWorkbenchStore((s) => draftShownFor(s, shownChatId));
  const focusedId = draftShown ? null : shownChatId;
  const focusMemory = draftOpened ? lastFocusedId : shownChatId;
  if (lastFocusedId !== focusMemory) setLastFocusedId(focusMemory);
  const displayedIds = useMemo(
    () =>
      splitRequested && !compact && !narrow
        ? [pairLeftId, pairRightId]
        : focusedId
          ? [focusedId]
          : [],
    [compact, narrow, focusedId, pairLeftId, pairRightId, splitRequested],
  );
  useEffect(() => {
    if (
      !visible ||
      projectTransitioning ||
      !projectId ||
      draftOpened ||
      !focusedId ||
      activePersistentPair
    )
      return;
    const onCmd = (e: Event) => {
      if ((e as CustomEvent).detail === "splitChat")
        setSplitPickerSignal((v) => v + 1);
    };
    window.addEventListener("sage:agent-command", onCmd);
    return () => window.removeEventListener("sage:agent-command", onCmd);
  }, [
    activePersistentPair,
    draftOpened,
    focusedId,
    projectId,
    projectTransitioning,
    visible,
  ]);
  useNotificationVisibility(displayedIds, visible && !projectTransitioning);
  pinAcpProjectionIds(displayedIds);
  pinUnreadAckIds(displayedIds);
  useLayoutEffect(
    () => (
      pinAgentChatOwner(focusedId, draftOpened ? null : shownChatId),
      releaseAgentChatOwner
    ),
    [draftOpened, focusedId, shownChatId],
  );
  const focusedStore = acpProjectionStoreFor(focusedId);
  const focusedPage = useStore(focusedStore, (s) => s.page);
  const focusedScope = useStore(focusedStore, (s) => s.scope);
  const focusedOwner = useMemo(
    () =>
      resolveFocusedBrowseOwner({
        projectTransitioning,
        projectId: project?.id ?? null,
        focusedId,
        page: focusedPage,
        scope: focusedScope,
        projectGeneration,
        nativeTransitionEpoch,
      }),
    [
      focusedId,
      focusedPage,
      focusedScope,
      nativeTransitionEpoch,
      project?.id,
      projectGeneration,
      projectTransitioning,
    ],
  );
  useRetainedHarnessBrowse(
    focusedOwner,
    displayedIds,
    chatIds,
    Boolean(focusedId) &&
      !projectTransitioning &&
      (!focusedScope || focusedPage?.chatId !== focusedId),
  );
  const projectionIds = useMemo(() => new Set(displayedIds), [displayedIds]);
  useLayoutEffect(() => {
    runtime?.(displayedIds);
  }, [runtime, displayedIds]);
  const focusedSnapshot = useMemo(
    () =>
      projectChatLiveSnapshot(focusedId ?? "", visible ? focusedPage : null),
    [focusedId, focusedPage, visible],
  );

  if (draftShown)
    return visible ? (
      <>
        {toolbarNode
          ? createPortal(
              <div className="agent-chat-center__header">
                <AgentTaskHeader
                  tab={null}
                  draft
                  chatCount={chatIds.length}
                  snapshot={null}
                />
              </div>,
              toolbarNode,
            )
          : null}
        <DraftPart
          part="NewChatDraftSurface"
          navigationCollapsed={navigationCollapsed}
        />
      </>
    ) : null;

  if (!focusedId) {
    return (
      <Activity mode={visible ? "visible" : "hidden"}>
        <div className="active-canvas" role="tabpanel">
          {draftLoadFailed ? (
            <div className="placeholder-surface">
              <p>
                Couldn't open a new chat.{" "}
                <button
                  className="button button--compact"
                  type="button"
                  disabled={projectTransitioning}
                  onClick={() =>
                    void useWorkbenchStore.getState().openNewChatDraft(null)
                  }
                >
                  New chat
                </button>
              </p>
            </div>
          ) : (
            <ChatSurface />
          )}
        </div>
      </Activity>
    );
  }

  const split = displayedIds.length > 1;
  const hasSideHeader = split || displayedIds.some(isSideChatId);
  const collapsedOtherId =
    !split && activePersistentPair && focusedId
      ? activePersistentPair.primaryChatId === focusedId
        ? activePersistentPair.secondaryChatId
        : activePersistentPair.primaryChatId
      : null;
  const header = (
    <AgentChatCenterHeader
      tabs={tabs}
      paneIds={hasSideHeader ? displayedIds : null}
      focusedId={focusedId}
      focusedSnapshot={focusedSnapshot}
      chatCount={chatIds.length}
      sessionChromeById={sessionChromeById}
      splitPercent={splitPercent}
      navigationCollapsed={navigationCollapsed}
      onSwapSplit={activePersistentPair ? swapSplit : undefined}
      onCloseSplit={activePersistentPair ? closeSplitSlot : undefined}
      collapsedOtherTab={tabs.find((c) => c.id === collapsedOtherId) ?? null}
      onSwitchCollapsed={
        collapsedOtherId ? () => void activateTab(collapsedOtherId) : undefined
      }
      onCloseCollapsedSplit={
        collapsedOtherId ? () => closeSplitSlot(collapsedOtherId) : undefined
      }
      splitPickerSignal={splitPickerSignal}
    />
  );
  const toolbarHeader = split ? null : toolbarNode;
  const splitStyle = split
    ? {
        gridTemplateColumns: `minmax(0, ${splitPercent}fr) 8px minmax(0, ${100 - splitPercent}fr)`,
      }
    : undefined;
  return (
    <AgentSessionChromeContext.Provider value={publishSessionChrome}>
      <AcpProjectionOwnerContext value={projectionIds}>
        <ViewedChatReadMark chatIds={displayedIds} visible={visible} />
        {activePersistentPair && projectId ? (
          <AgentSplitChatPickerPart
            part="AgentSplitRuntime"
            visible={visible && !projectTransitioning}
            projectId={projectId}
            projectName={project?.name}
            toolbarNode={toolbarNode}
            pair={activePersistentPair}
            chatIds={chatIds}
            focusedId={focusedId}
            displayedIds={displayedIds}
            onSwap={swapSplit}
            onClose={closeSplitSlot}
          />
        ) : null}
        <Activity mode={visible ? "visible" : "hidden"}>
          <div
            className={`agent-chat-center surface surface--card${toolbarHeader ? " agent-chat-center--bare" : ""}`}
          >
            {toolbarHeader ? createPortal(header, toolbarHeader) : header}
            <div
              ref={panesRef}
              id="agent-chat-panel"
              aria-label="Agent chat panes"
              className={`agent-chat-panes${split ? " agent-chat-panes--split" : ""}`}
              role="tabpanel"
              style={splitStyle}
            >
              {displayedIds.map((id, index) => {
                const tab = tabs.find((c) => c.id === id);
                if (!tab) return null;
                return (
                  <Fragment key={id}>
                    <AgentChatPane
                      tab={tab}
                      focused={id === focusedId}
                      snapshot={id === focusedId ? focusedSnapshot : undefined}
                      activateTab={activateTab}
                    />
                    {split && index === 0 ? (
                      <SplitterPart
                        part="AgentChatSplitter"
                        panesRef={panesRef}
                        persistentProjectId={
                          activePersistentPair ? (project?.id ?? null) : null
                        }
                      />
                    ) : null}
                  </Fragment>
                );
              })}
            </div>
          </div>
          {chatIds.some(isSideChatId) ? (
            <TranscriptPart part="SideChatDialogs" />
          ) : null}
        </Activity>
      </AcpProjectionOwnerContext>
    </AgentSessionChromeContext.Provider>
  );
}
