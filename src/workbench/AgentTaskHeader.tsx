import {
  useId,
  useLayoutEffect,
  useEffect,
  useMemo,
  useRef,
  useState,
  useCallback,
  type KeyboardEvent,
} from "react";
import { useStore } from "zustand";

import { useWorkbenchStore } from "../app/store";
import { acpProjectionStoreFor } from "../app/acpProjectionRegistry";
import {
  countBackgroundActivities,
  liveAgent,
  projectRecentAgents,
} from "./agentArtifactTabPresentation";
import { chatDisplayTitle } from "../domain/chatTitle";
import type { WorkbenchTab } from "../domain/workbench";
import type { ChatLiveSnapshot } from "../features/chat/acp/chatLiveSnapshot";
import type { AgentSessionChrome } from "../app/agentChatOwner";
import "./agent-subagent-summary.css";
import { useDismissLayer } from "../ui/dismissLayer";
import { AgentTaskStatus } from "./AgentTaskStatus";
import { AgentTaskResourcesPart } from "./agentTaskHeaderLazy";
import { AgentNavigationPart } from "./agentNavigationLazy";

const RESOURCES_PRELOAD_DELAY_MS = 1000;

function preloadResources() {
  void AgentTaskResourcesPart.preload().catch(() => undefined);
}

export function AgentTaskHeader({
  tab,
  snapshot,
  sessionChrome,
  showNewChat = false,
  draft = false,
}: {
  tab: WorkbenchTab | null;
  chatCount?: number;
  snapshot: ChatLiveSnapshot | null;
  sessionChrome?: AgentSessionChrome | null;
  showNewChat?: boolean;
  /** A new chat not yet created: its title and an empty Overview. */
  draft?: boolean;
}) {
  const project = useWorkbenchStore((state) => state.project);
  const tabs = useWorkbenchStore((state) => state.tabs);
  const projectTransitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const generation = useWorkbenchStore((state) => state.projectGeneration);
  const [resourcesOpen, setResourcesOpen] = useState(false);
  const [showAllSources, setShowAllSources] = useState(false);
  useEffect(() => {
    const timer = setTimeout(preloadResources, RESOURCES_PRELOAD_DELAY_MS);
    return () => clearTimeout(timer);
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
  // A draft has no chat yet: its Overview opens empty.
  const overviewChatId = tab?.id ?? "";
  const overviewPage = useStore(
    acpProjectionStoreFor(overviewChatId),
    (state) => state.page,
  );
  const validOverviewPage =
    overviewPage &&
    overviewPage.chatId === overviewChatId &&
    overviewPage.projectId === project?.id &&
    !projectTransitioning
      ? overviewPage
      : null;
  const overviewSession = validOverviewPage?.sessions.find(
    (entry) => entry.id === validOverviewPage.currentSessionId,
  );
  const resourcesScope = [
    project?.id,
    generation,
    tab?.id,
    projectTransitioning,
    validOverviewPage?.currentSessionId,
    overviewSession?.runtimeEpoch,
  ].join("\u0000");
  const [[previousScope, restoreFocus], setPreviousScope] = useState<
    [scope: string, restoreFocus: boolean]
  >([resourcesScope, false]);
  if (previousScope !== resourcesScope) {
    setPreviousScope([
      resourcesScope,
      resourcesOpen &&
        !!document
          .getElementById(resourcesId)
          ?.contains(document.activeElement),
    ]);
    setResourcesOpen(false);
    setShowAllSources(false);
  }
  useLayoutEffect(() => {
    if (restoreFocus) resourcesTriggerRef.current?.focus();
  }, [previousScope, restoreFocus]);
  const overviewStatus = useMemo(() => {
    const activeAgents = validOverviewPage
      ? projectRecentAgents(validOverviewPage, overviewChatId).filter((a) =>
          liveAgent(a.status),
        ).length
      : 0;
    const bgTasks = validOverviewPage
      ? countBackgroundActivities(validOverviewPage)
      : 0;
    const bgChats = tabs.filter(
      (t) =>
        t.kind === "chat" &&
        t.id !== overviewChatId &&
        (t.status === "working" ||
          t.status === "recovering" ||
          t.status === "waiting"),
    ).length;
    const seen = new Set<string>();
    let hasPlan = false;
    for (const t of validOverviewPage?.turns.slice(-24) ?? [])
      for (const it of t.items) {
        if (it.kind === "fileChangeDiff") {
          for (const c of it.payload.changes)
            if (c.resource.kind === "resource")
              seen.add(c.resource.resource.relativePath);
        } else if (it.kind === "plan" && it.payload.entries.length > 0) {
          hasPlan = true;
        }
      }
    const count = seen.size + activeAgents + bgTasks + bgChats;
    const active = Boolean(
      snapshot?.working || activeAgents || bgTasks || bgChats,
    );
    return { count, active, hasPlan };
  }, [overviewChatId, snapshot?.working, tabs, validOverviewPage]);
  const overviewBadged =
    overviewStatus.hasPlan || overviewStatus.count > 0 || overviewStatus.active;
  const resources = (
    <div className="agent-task-header__resources">
      <button
        ref={resourcesTriggerRef}
        type="button"
        className={
          overviewBadged
            ? "agent-task-header__overview-trigger--badged"
            : undefined
        }
        aria-label="Overview"
        aria-controls={resourcesId}
        aria-haspopup="dialog"
        aria-expanded={resourcesOpen}
        title="Overview"
        onClick={() => setResourcesOpen((open) => !open)}
      >
        {overviewStatus.hasPlan ? (
          <AgentTaskResourcesPart
            part="AgentHeaderProgressPill"
            chatId={overviewChatId}
            page={validOverviewPage}
            onOpen={() => setResourcesOpen(true)}
          />
        ) : overviewBadged ? (
          <span
            className="agent-task-header__overview-badge"
            data-active={overviewStatus.active ? "true" : undefined}
            aria-hidden="true"
          >
            {overviewStatus.count > 0 ? overviewStatus.count : "•"}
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
          onToggleSources={() => setShowAllSources((shown) => !shown)}
          onDismiss={() => setResourcesOpen(false)}
        />
      ) : null}
    </div>
  );
  const headerEvents = {
    onPointerEnter: preloadResources,
    onFocus: preloadResources,
    onKeyDownCapture: (event: KeyboardEvent<HTMLElement>) => {
      if (!["Escape", "Tab"].includes(event.key)) return;
      dismissPending();
    },
  };
  if (!tab && draft)
    return (
      <header className="agent-task-header" {...headerEvents}>
        <div className="agent-task-header__breadcrumb">
          <strong className="agent-task-header__title">New chat</strong>
        </div>
        {resources}
      </header>
    );
  if (!tab || !project) return null;
  const title = chatDisplayTitle(tab.title);

  return (
    <header className="agent-task-header" {...headerEvents}>
      {showNewChat ? <AgentNavigationPart part="AgentNewChatButton" /> : null}
      <div className="agent-task-header__breadcrumb">
        <span className="agent-task-header__folder" aria-hidden="true" />
        <strong className="agent-task-header__title" title={title}>
          {title}
        </strong>
      </div>
      <AgentTaskStatus
        chatId={tab.id}
        snapshot={snapshot}
        status={tab.status}
        harnessStatus={sessionChrome?.harnessStatus}
      />
      {resources}
    </header>
  );
}
