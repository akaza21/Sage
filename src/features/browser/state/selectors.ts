import { useWorkbenchStore } from "../../../app/store";
import type { WorkbenchState } from "../../../app/storeTypes";
import type { WorkbenchTab } from "../../../domain/chat";
import { reconcileNativeClosedBrowserTabs } from "./tabClosing";

/** A Chat's composer context draft, or an empty list before it has one. */
function selectChatAttachedContext(
  state: Pick<WorkbenchState, "chatUiById">,
  chatId: string,
) {
  return state.chatUiById[chatId]?.attachedContext ?? [];
}

export function readChatAttachedContext(chatId: string) {
  return selectChatAttachedContext(useWorkbenchStore.getState(), chatId);
}

/** Up to `limit` open (not closed) browser tabs, in strip order. */
function selectOpenBrowserTabs(
  state: Pick<WorkbenchState, "tabs">,
  limit: number,
) {
  return state.tabs
    .filter((tab) => tab.kind === "browser" && tab.status !== "closed")
    .slice(0, limit);
}

export function readOpenBrowserTabs(limit: number) {
  return selectOpenBrowserTabs(useWorkbenchStore.getState(), limit);
}

/**
 * True once the open project or its generation moved away from a captured
 * launch, or while a transition is committing.
 */
export function projectLaunchStale(
  state: Pick<
    WorkbenchState,
    "project" | "projectGeneration" | "projectTransitioning"
  >,
  projectId: string,
  generation: number,
): boolean {
  return (
    state.project?.id !== projectId ||
    state.projectGeneration !== generation ||
    state.projectTransitioning
  );
}

export function readBrowserLaunchSnapshot() {
  const s = useWorkbenchStore.getState();
  return {
    project: s.project,
    projectGeneration: s.projectGeneration,
    projectTransitioning: s.projectTransitioning,
    tabs: s.tabs,
    activeTabId: s.activeTabId,
  };
}

export function setBrowserClearStatus(
  error: string | null,
  browserClearNotice: string | null,
): void {
  useWorkbenchStore.setState({ error, browserClearNotice });
}

export function reconcileClearedBrowserTabs(closedTabIds: string[]): void {
  reconcileNativeClosedBrowserTabs(
    useWorkbenchStore.setState,
    useWorkbenchStore.getState,
    closedTabIds,
  );
}

export function updateBrowserTabNavigation(
  tabId: string,
  favicon: string | null | undefined,
  url: string | null | undefined,
  title: string | null | undefined,
  revision: string,
  loading: boolean,
  error: string | null | undefined,
): void {
  const store = useWorkbenchStore.getState();
  store.updateBrowserTabFavicon(tabId, favicon ?? null, revision);
  if (!loading && !error && url) {
    store.updateBrowserTabTitle(tabId, url, title ?? null, revision);
  }
}

export function commitReopenedBrowserTab(
  closedTabId: string,
  id: string,
  target: string | undefined,
): void {
  useWorkbenchStore.setState((state) => {
    const existing = state.tabs.find(
      (tab) => tab.id === closedTabId && tab.kind === "browser",
    );
    if (!existing) return {};
    const nextTab: WorkbenchTab = {
      ...existing,
      id,
      ...(target && target.length <= 2048 ? { browserUrl: target } : {}),
    };
    delete nextTab.status;
    return {
      tabs: state.tabs.map((tab, index) => {
        if (tab.id === closedTabId) return nextTab;
        if (tab.id === id && tab.kind === "browser" && tab.status === "closed")
          return { ...tab, id: `${tab.id}-closed-${index}` };
        return tab;
      }),
      activeTabId: state.activeTabId === closedTabId ? id : state.activeTabId,
      userOpenedBrowserTabId: id,
      activeEditor: null,
    };
  });
}
