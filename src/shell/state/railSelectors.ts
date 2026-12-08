import { useWorkbenchStore } from "../../app/store";
import type { WorkbenchState } from "../../app/storeTypes";
import type { ArchivedChatSummary, WorkbenchTab } from "../../domain/chat";
import { loadChatArchiveStateActions } from "../../features/chat";

export const useSelectedRepositoryBranch = () =>
  useWorkbenchStore((state) => state.selectedRepositoryStatus?.branch);

export const useActiveBrowserTab = () =>
  useWorkbenchStore(
    (state) =>
      state.tabs.find(
        (tab) => tab.id === state.activeTabId && tab.kind === "browser",
      ) ?? null,
  );

export const useChatRowErrorFor = (projectId: string, chatId: string) =>
  useWorkbenchStore((state) =>
    state.chatRowError?.projectId === projectId &&
    state.chatRowError.chatId === chatId
      ? state.chatRowError
      : null,
  );

export const useProjectChatRowError = (
  projectId: string,
  listAll: boolean,
  recent: boolean,
) =>
  useWorkbenchStore((state) =>
    listAll
      ? state.chatRowError
      : !recent && state.chatRowError?.projectId === projectId
        ? state.chatRowError
        : null,
  );

export const useProjectArchivedChats = (
  useActiveProject: boolean,
  fallback: ArchivedChatSummary[],
) =>
  useWorkbenchStore((state) =>
    useActiveProject ? state.archivedChats : fallback,
  );

export const useProjectNameById = (projectId: string | null) =>
  useWorkbenchStore((state) =>
    projectId === null
      ? undefined
      : (state.projects.find((project) => project.id === projectId)?.name ??
        (state.project?.id === projectId ? state.project.name : undefined)),
  );

export const useMoveDestinationProjects = (enabled: boolean) =>
  useWorkbenchStore((state) => (enabled ? state.projects : null));

export const useRailChatArchived = (
  projectId: string | null,
  chatId: string | null,
) =>
  useWorkbenchStore((state) => {
    if (!projectId || !chatId) return true;
    if (state.project?.id === projectId) {
      return state.archivedChats.some((chat) => chat.id === chatId);
    }
    const folder =
      state.projects.find((item) => item.id === projectId) ??
      state.unscopedChats.find((item) => item.id === projectId);
    return Boolean(folder?.railArchived?.some((chat) => chat.id === chatId));
  });

export const useFinishedVisibleChatMarks = (
  eligibleChatIds: readonly string[],
  visible: boolean,
) =>
  useWorkbenchStore((state) => {
    if (!visible || state.projectTransitioning) return "";
    return eligibleChatIds
      .flatMap((chatId) => {
        const tab = state.tabs.find(
          (item) => item.id === chatId && item.kind === "chat",
        );
        const finished = tab?.status === "complete" || tab?.status === "failed";
        return tab && finished ? [`${tab.id}\n${tab.finishedAt ?? 0}`] : [];
      })
      .join("\t");
  });

export function readHeldRailChatSnapshot() {
  const state = useWorkbenchStore.getState();
  return {
    phase: state.phase,
    error: state.error,
    projectTransitioning: state.projectTransitioning,
    project: state.project,
    tabs: state.tabs,
    archivedChats: state.archivedChats,
    projects: state.projects,
    unscopedChats: state.unscopedChats,
  };
}

export const subscribeProjectTransitionSettled = (listener: () => void) =>
  useWorkbenchStore.subscribe((next, previous) => {
    if (previous.projectTransitioning && !next.projectTransitioning) {
      listener();
    }
  });

export const subscribeRailHoverDismiss = (listener: () => void) =>
  useWorkbenchStore.subscribe((state, prev) => {
    if (
      state.activeTabId !== prev.activeTabId ||
      state.chatLayoutEpoch !== prev.chatLayoutEpoch ||
      state.project?.id !== prev.project?.id ||
      state.projectTransitioning !== prev.projectTransitioning
    ) {
      listener();
    }
  });

export const setWorkbenchTabs = (tabs: WorkbenchTab[]) =>
  useWorkbenchStore.setState({ tabs });

export const dispatchRestoreChat: WorkbenchState["restoreChat"] = (...args) =>
  useWorkbenchStore.getState().restoreChat(...args);

export const dispatchDeleteChat: WorkbenchState["deleteChat"] = (...args) =>
  useWorkbenchStore.getState().deleteChat(...args);

export async function dispatchCleanUpProjectData(
  command: "remove_project" | "delete_archived_chats",
  projectId: string,
) {
  const actions = await loadChatArchiveStateActions();
  return actions.cleanUpProjectData(useWorkbenchStore, command, projectId);
}
