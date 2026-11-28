import {
  Activity,
  useContext,
  Fragment,
  memo,
  useCallback,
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
import { type HarnessBrowseOwner } from "../features/preview/harnessBrowse";
import { AgentChatCenterHeader as ChatCenterHeader } from "./AgentChatCenterHeader";
import {
  AgentChatRuntimeContext,
  AgentChatToolbarContext,
} from "./AgentChatRuntimeContext";
import { AgentChatPane } from "./AgentChatPane";
import { AgentTaskHeader } from "./AgentTaskHeader";
import type * as SplitterChunk from "./AgentChatSplitter";
import { canShowAgentChatSplit } from "./agentChatSplit";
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
  const draftOpened = useWorkbenchStore(
    (state) => state.agentCenter === "draft",
  );
  const draftLoadFailed = useWorkbenchStore(
    (state) => state.newChatDraftOpenOutcome === "failed",
  );
  useEffect(
    () =>
      visible
        ? whenIdle(() => void DraftPart.preload().catch(() => undefined))
        : undefined,
    [visible],
  );
  const runtime = useContext(AgentChatRuntimeContext);
  const toolbarNode = useContext(AgentChatToolbarContext);
  const tabs = useWorkbenchStore((state) => state.tabs);
  const activeTabId = useWorkbenchStore((state) => state.activeTabId);
  const activateTab = useWorkbenchStore((state) => state.activateTab);
  const project = useWorkbenchStore((state) => state.project);
  const projectGeneration = useWorkbenchStore(
    (state) => state.projectGeneration,
  );
  const nativeTransitionEpoch = useWorkbenchStore(
    (state) => state.nativeTransitionEpoch,
  );
  const projectTransitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  // Only the focused Chat and a focused side chat's parent publish, and each
  // withdraws on cleanup, so this holds at most two entries.
  const [sessionChromeById, setSessionChromeById] = useState<
    Readonly<Record<string, AgentSessionChrome>>
  >({});
  const publishSessionChrome = useCallback(
    (chatId: string, chrome: AgentSessionChrome | null) =>
      setSessionChromeById(({ [chatId]: _withdrawn, ...rest }) =>
        chrome ? { ...rest, [chatId]: chrome } : rest,
      ),
    [],
  );
  const panesRef = useRef<HTMLDivElement>(null);
  const [narrow, setNarrow] = useState(false);
  const previousFocusedId = usePinnedAgentChatOwner();
  const [lastFocusedId, setLastFocusedId] = useState<string | null>(null);
  const chatIds = useMemo(() => collectChatTabIds(tabs), [tabs]);
  const splitPercent = useSideChatState((state) => state.split);
  const pairedId = useSideChatState((state) => state.pairedId);
  const side = useSideChatState((state) =>
    state.sides.find(
      (entry) =>
        entry.projectId === project?.id &&
        chatIds.includes(entry.id) &&
        chatIds.includes(entry.parentChatId),
    ),
  );
  const splitRequested =
    !draftOpened &&
    Boolean(
      side &&
      pairedId === side.id &&
      (!activeTabId ||
        !chatIds.includes(activeTabId) ||
        activeTabId === side.id ||
        activeTabId === side.parentChatId),
    );
  const focusCandidates =
    splitRequested && side ? [side.parentChatId, side.id] : chatIds;
  const shownChatId = focusedAgentChatId(
    focusCandidates,
    activeTabId,
    previousFocusedId ?? lastFocusedId,
  );
  const draftShown = useWorkbenchStore((state) =>
    draftShownFor(state, shownChatId),
  );
  const focusedId = draftShown ? null : shownChatId;
  const focusMemory = draftOpened ? lastFocusedId : shownChatId;
  if (lastFocusedId !== focusMemory) setLastFocusedId(focusMemory);
  const displayedIds = useMemo(
    () =>
      splitRequested && !compact && !narrow && side
        ? [side.parentChatId, side.id]
        : focusedId
          ? [focusedId]
          : [],
    [compact, narrow, focusedId, side, splitRequested],
  );
  useNotificationVisibility(displayedIds, visible && !projectTransitioning);
  pinAcpProjectionIds(displayedIds);
  pinUnreadAckIds(displayedIds);

  useLayoutEffect(() => {
    pinAgentChatOwner(focusedId, draftOpened ? null : shownChatId);
    return releaseAgentChatOwner;
  }, [draftOpened, focusedId, shownChatId]);

  const focusedProjectionStore = acpProjectionStoreFor(focusedId);
  const focusedPage = useStore(focusedProjectionStore, (state) => state.page);
  const focusedScope = useStore(focusedProjectionStore, (state) => state.scope);
  const focusedOwner = useMemo<HarnessBrowseOwner | null>(() => {
    const session = focusedPage?.sessions.find(
      (candidate) => candidate.id === focusedPage.currentSessionId,
    );
    if (
      projectTransitioning ||
      !project ||
      !focusedPage?.currentSessionId ||
      !focusedScope ||
      !session?.runtimeEpoch ||
      !Number.isSafeInteger(nativeTransitionEpoch) ||
      nativeTransitionEpoch < 0 ||
      focusedPage.projectId !== project.id ||
      focusedPage.chatId !== focusedId ||
      focusedScope.projectId !== focusedPage.projectId ||
      focusedScope.chatId !== focusedPage.chatId ||
      focusedScope.projectGeneration !== String(projectGeneration)
    ) {
      return null;
    }
    return {
      projectId: focusedPage.projectId,
      projectGeneration: focusedScope.projectGeneration,
      transitionEpoch: nativeTransitionEpoch,
      chatId: focusedPage.chatId,
      sessionId: focusedPage.currentSessionId,
      runtimeEpoch: session.runtimeEpoch,
    };
  }, [
    focusedId,
    focusedPage,
    focusedScope,
    nativeTransitionEpoch,
    project,
    projectGeneration,
    projectTransitioning,
  ]);

  useRetainedHarnessBrowse(
    focusedOwner,
    displayedIds,
    chatIds,
    Boolean(focusedId) &&
      !projectTransitioning &&
      (!focusedScope || focusedPage?.chatId !== focusedId),
  );

  // Visible artifacts still consume the focused Chat while its transcript
  // sleeps. One owner per displayed slot also avoids duplicate native readers.
  const projectionIds = useMemo(() => new Set(displayedIds), [displayedIds]);
  useLayoutEffect(() => {
    runtime?.(displayedIds);
  }, [runtime, displayedIds]);
  const presentedPage = visible ? focusedPage : null;
  const focusedSnapshot = useMemo(
    () => projectChatLiveSnapshot(focusedId ?? "", presentedPage),
    [focusedId, presentedPage],
  );
  useLayoutEffect(() => {
    const panes = panesRef.current;
    if (!visible || !panes || !splitRequested || compact) return;

    const updateWidth = (width: number) => {
      if (width > 0) setNarrow(!canShowAgentChatSplit(width));
    };
    updateWidth(panes.getBoundingClientRect().width);

    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver((entries) => {
      updateWidth(entries[0]?.contentRect.width ?? 0);
    });
    observer.observe(panes);
    return () => observer.disconnect();
  }, [compact, splitRequested, visible]);

  if (draftShown)
    return visible ? (
      <>
        {/* A draft's toolbar row keeps its title and an empty Overview. */}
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
  const header = (
    <AgentChatCenterHeader
      tabs={tabs}
      paneIds={displayedIds.some(isSideChatId) ? displayedIds : null}
      focusedId={focusedId}
      focusedSnapshot={focusedSnapshot}
      chatCount={chatIds.length}
      sessionChromeById={sessionChromeById}
      splitPercent={splitPercent}
      navigationCollapsed={navigationCollapsed}
    />
  );
  // A lone chat's header joins the toolbar row; side-by-side chats keep
  // one header cell over each pane.
  // Not tied to visibility: moving it would remount the header and drop the
  // focus a dismissed overlay hands back to its button.
  const toolbarHeader = split ? null : toolbarNode;
  return (
    <AgentSessionChromeContext.Provider value={publishSessionChrome}>
      <AcpProjectionOwnerContext value={projectionIds}>
        <ViewedChatReadMark chatIds={displayedIds} visible={visible} />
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
              style={
                split
                  ? {
                      gridTemplateColumns: `minmax(0, ${splitPercent}fr) 8px minmax(0, ${
                        100 - splitPercent
                      }fr)`,
                    }
                  : undefined
              }
            >
              {displayedIds.map((id, index) => {
                const tab = tabs.find((candidate) => candidate.id === id);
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
