import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { useStore } from "zustand";
import { useWorkbenchStore } from "../app/store";
import { acpProjectionStoreFor } from "../app/acpProjectionRegistry";
import {
  countBackgroundActivities,
  countLivePageAgents,
} from "./agentOverviewCounts";
import { chatDisplayTitle } from "../domain/chatTitle";
import type { WorkbenchTab } from "../domain/workbench";
import type { ChatLiveSnapshot } from "../features/chat/acp/chatLiveSnapshot";
import type { AgentSessionChrome } from "../app/agentChatOwner";
import { Columns2 } from "../ui/leanIcons";
import { useDismissLayer } from "../ui/dismissLayer";
import { AgentTaskStatus } from "./AgentTaskStatus";
import {
  AgentSplitChatPickerPart,
  AgentTaskResourcesPart,
} from "./agentTaskHeaderLazy";
import { AgentNavigationPart } from "./agentNavigationLazy";

const preloadResources = () => {
  void AgentTaskResourcesPart.preload().catch(() => undefined);
};

export function AgentTaskHeader({
  tab,
  snapshot,
  sessionChrome,
  showNewChat = false,
  draft = false,
  focused = false,
  split = false,
  onSwapSplit,
  onCloseSplit,
  collapsedOtherTab = null,
  onSwitchCollapsed,
  onCloseCollapsedSplit,
  splitPickerSignal = 0,
}: {
  tab: WorkbenchTab | null;
  chatCount?: number;
  snapshot: ChatLiveSnapshot | null;
  sessionChrome?: AgentSessionChrome | null;
  showNewChat?: boolean;
  draft?: boolean;
  focused?: boolean;
  split?: boolean;
  onSwapSplit?: () => void;
  onCloseSplit?: () => void;
  collapsedOtherTab?: WorkbenchTab | null;
  onSwitchCollapsed?: () => void;
  onCloseCollapsedSplit?: () => void;
  splitPickerSignal?: number;
}) {
  const project = useWorkbenchStore((s) => s.project);
  const tabs = useWorkbenchStore((s) => s.tabs);
  const projectTransitioning = useWorkbenchStore((s) => s.projectTransitioning);
  const generation = useWorkbenchStore((s) => s.projectGeneration);
  const [resourcesOpen, setResourcesOpen] = useState(false);
  const [splitPickerOpen, setSplitPickerOpen] = useState(false);
  const [showAllSources, setShowAllSources] = useState(false);
  const splitTriggerRef = useRef<HTMLButtonElement | null>(null);
  const splitPickerId = useId();
  const [handledSplitSignal, setHandledSplitSignal] =
    useState(splitPickerSignal);
  if (splitPickerSignal !== handledSplitSignal) {
    setHandledSplitSignal(splitPickerSignal);
    if (splitPickerSignal > 0 && !draft && !split && tab)
      setSplitPickerOpen(true);
  }
  useEffect(() => {
    const t = setTimeout(preloadResources, 1000);
    return () => clearTimeout(t);
  }, []);
  const resourcesTriggerRef = useRef<HTMLButtonElement | null>(null);
  const resourcesId = useId();
  const dismissPending = useCallback(() => {
    if (!document.getElementById(resourcesId)) setResourcesOpen(false);
  }, [resourcesId]);
  useDismissLayer(resourcesOpen, {
    inside: [resourcesTriggerRef],
    onOutside: dismissPending,
  });
  const overviewChatId = tab?.id ?? "";
  const overviewPage = useStore(
    acpProjectionStoreFor(overviewChatId),
    (s) => s.page,
  );
  const validPage =
    overviewPage &&
    overviewPage.chatId === overviewChatId &&
    overviewPage.projectId === project?.id &&
    !projectTransitioning
      ? overviewPage
      : null;
  const overviewSession = validPage?.sessions.find(
    (e) => e.id === validPage.currentSessionId,
  );
  const scope = [
    project?.id,
    generation,
    tab?.id,
    projectTransitioning,
    validPage?.currentSessionId,
    overviewSession?.runtimeEpoch,
  ].join("\0");
  const [[prevScope, restoreFocus], setPrevScope] = useState<[string, boolean]>(
    [scope, false],
  );
  if (prevScope !== scope) {
    setPrevScope([
      scope,
      resourcesOpen &&
        !!document
          .getElementById(resourcesId)
          ?.contains(document.activeElement),
    ]);
    setResourcesOpen(false);
    setSplitPickerOpen(false);
    setShowAllSources(false);
  }
  useLayoutEffect(() => {
    if (restoreFocus) resourcesTriggerRef.current?.focus();
  }, [prevScope, restoreFocus]);
  const status = useMemo(() => {
    const activeAgents = validPage ? countLivePageAgents(validPage) : 0;
    const bgTasks = countBackgroundActivities(validPage);
    const bgChats = tabs.filter(
      (t) =>
        t.kind === "chat" &&
        t.id !== overviewChatId &&
        /^(?:working|recovering|waiting)$/.test(t.status ?? ""),
    ).length;
    const seen = new Set<string>();
    let hasPlan = false;
    for (const t of validPage?.turns.slice(-24) ?? [])
      for (const it of t.items) {
        if (it.kind === "fileChangeDiff") {
          for (const c of it.payload.changes)
            if (c.resource.kind === "resource")
              seen.add(c.resource.resource.relativePath);
        } else if (it.kind === "plan" && it.payload.entries.length)
          hasPlan = true;
      }
    return {
      count: seen.size + activeAgents + bgTasks + bgChats,
      active: !!(snapshot?.working || activeAgents || bgTasks || bgChats),
      hasPlan,
    };
  }, [overviewChatId, snapshot?.working, tabs, validPage]);
  const badged = status.hasPlan || status.count > 0 || status.active;
  const resources = (
    <div className="agent-task-header__resources">
      <button
        ref={resourcesTriggerRef}
        type="button"
        className={
          badged ? "agent-task-header__overview-trigger--badged" : undefined
        }
        aria-label="Overview"
        aria-controls={resourcesId}
        aria-haspopup="dialog"
        aria-expanded={resourcesOpen}
        title="Overview"
        onClick={() => setResourcesOpen((o) => !o)}
      >
        {status.hasPlan ? (
          <AgentTaskResourcesPart
            part="AgentHeaderProgressPill"
            chatId={overviewChatId}
            page={validPage}
            onOpen={() => setResourcesOpen(true)}
          />
        ) : badged ? (
          <span
            className="agent-task-header__overview-badge"
            data-active={status.active ? "true" : undefined}
            aria-hidden="true"
          >
            {status.count > 0 ? status.count : "•"}
          </span>
        ) : null}
      </button>
      {resourcesOpen ? (
        <AgentTaskResourcesPart
          part="AgentTaskResources"
          chatId={overviewChatId}
          resourcesId={resourcesId}
          resourcesTriggerRef={resourcesTriggerRef}
          showAllSources={showAllSources}
          onToggleSources={() => setShowAllSources((v) => !v)}
          onDismiss={() => setResourcesOpen(false)}
        />
      ) : null}
    </div>
  );
  const events = {
    onPointerEnter: preloadResources,
    onFocus: preloadResources,
    onKeyDownCapture: (e: KeyboardEvent<HTMLElement>) => {
      if (e.key === "Escape" || e.key === "Tab") dismissPending();
    },
  };
  if (!tab && draft)
    return (
      <header className="agent-task-header" {...events}>
        <div className="agent-task-header__breadcrumb">
          <strong className="agent-task-header__title">New chat</strong>
        </div>
        {resources}
      </header>
    );
  if (!tab || !project) return null;
  const title = chatDisplayTitle(tab.title);
  const otherTitle = collapsedOtherTab
    ? chatDisplayTitle(collapsedOtherTab.title)
    : null;
  return (
    <header
      className={`agent-task-header${split && focused ? " agent-chat-pane-header--focused" : ""}`}
      onPointerDownCapture={
        split && !focused
          ? () => void useWorkbenchStore.getState().activateTab(tab.id)
          : undefined
      }
      {...events}
    >
      {showNewChat ? <AgentNavigationPart part="AgentNewChatButton" /> : null}
      <div className="agent-task-header__breadcrumb">
        <span className="agent-task-header__folder" aria-hidden="true" />
        <strong className="agent-task-header__title" title={title}>
          {title}
        </strong>
      </div>
      {!split && otherTitle ? (
        <AgentSplitChatPickerPart
          part="AgentSplitPill"
          otherTitle={otherTitle}
          onSwitch={onSwitchCollapsed}
          onClose={onCloseCollapsedSplit}
        />
      ) : null}
      <AgentTaskStatus
        chatId={tab.id}
        snapshot={snapshot}
        status={tab.status}
        harnessStatus={sessionChrome?.harnessStatus}
      />
      {!split && !collapsedOtherTab ? (
        <div className="agent-task-header__split">
          <button
            ref={splitTriggerRef}
            type="button"
            className="agent-task-header__icon-btn"
            aria-label="Open chat to the side"
            title="Open chat to the side"
            aria-haspopup="menu"
            aria-expanded={splitPickerOpen}
            aria-controls={splitPickerId}
            disabled={projectTransitioning}
            onClick={() => setSplitPickerOpen((o) => !o)}
          >
            <Columns2 size={15} aria-hidden="true" />
          </button>
          {splitPickerOpen ? (
            <AgentSplitChatPickerPart
              part="AgentSplitChatPicker"
              menuId={splitPickerId}
              open={splitPickerOpen}
              triggerRef={splitTriggerRef}
              projectId={project.id}
              currentChatId={tab.id}
              onDismiss={() => setSplitPickerOpen(false)}
            />
          ) : null}
        </div>
      ) : null}
      {split && onSwapSplit ? (
        <AgentSplitChatPickerPart
          part="AgentSplitSwapButton"
          onSwap={onSwapSplit}
        />
      ) : null}
      {resources}
      {split && onCloseSplit ? (
        <AgentSplitChatPickerPart
          part="AgentSplitCloseButton"
          title={title}
          onClose={onCloseSplit}
        />
      ) : null}
    </header>
  );
}
