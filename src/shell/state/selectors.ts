import { useWorkbenchStore } from "../../app/store";
import { draftShownFor } from "../../features/project";
import {
  agentCenterNeedsDraft,
  EDITOR_CANVAS_KINDS,
  type WorkbenchWindowMode,
} from "../../shared/state/workbenchWindowMode";

const NO_PROJECT = "";

export const useHasEditorTabs = () =>
  useWorkbenchStore((state) =>
    state.tabs.some((tab) =>
      (EDITOR_CANVAS_KINDS as readonly string[]).includes(tab.kind),
    ),
  );

export const useActiveFileTabPath = () =>
  useWorkbenchStore((state) => {
    const tab = state.tabs.find((item) => item.id === state.activeTabId);
    return tab?.kind === "file"
      ? (tab.resource?.relativePath ?? tab.title)
      : null;
  });

export const usePendingRepositoryChangesCount = () =>
  useWorkbenchStore((state) => {
    let count = 0;
    for (const root of state.repositories.roots) count += root.changes.length;
    for (const summary of state.repositorySummaries)
      count += summary.changeCount;
    return count;
  });

export const clearPendingFirstSend = () =>
  useWorkbenchStore.setState({ pendingFirstSend: null });

export const useAgentDraftContinuityProjectId = (
  windowMode: WorkbenchWindowMode,
) =>
  useWorkbenchStore((state) =>
    windowMode === "agent" &&
    (state.project || state.phase === "ready") &&
    !state.projectTransitioning &&
    state.agentCenter !== "draft" &&
    agentCenterNeedsDraft(state.tabs, state.activeTabId)
      ? (state.project?.id ?? NO_PROJECT)
      : null,
  );

export const useHasOtherActiveNonChatTab = (pinnedTabId: string | null) =>
  useWorkbenchStore(
    ({ activeTabId, tabs }) =>
      activeTabId !== pinnedTabId &&
      tabs.some(({ id, kind }) => id === activeTabId && kind !== "chat"),
  );

export const useDraftShownForChat = (chatId: string | null) =>
  useWorkbenchStore((state) => draftShownFor(state, chatId));

export const readDraftShownForChat = (chatId: string | null) =>
  draftShownFor(useWorkbenchStore.getState(), chatId);
