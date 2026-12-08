import { useWorkbenchStore } from "../../app/store";
import type { TerminalHandoff, WorkbenchState } from "../../app/storeTypes";
import { chatDisplayTitle } from "../../domain/chatTitle";
import { markedGitState } from "../../domain/gitMutation";
import type { ResourceRef } from "../../domain/resource";
import { draftShownFor } from "../../features/project";
import type { UserTerminalScope } from "../../services/userTerminalDesktop";
import {
  agentCenterNeedsDraft,
  EDITOR_CANVAS_KINDS,
  type WorkbenchWindowMode,
} from "../../shared/state/workbenchWindowMode";

const NO_PROJECT = "";
const BROWSER_TAB_LIMIT_MESSAGE =
  "Browser tab limit reached. Close a browser tab to open another.";
const MAX_OPEN_BROWSER_TABS = 64;

export const useRepositoryMutationError = () =>
  useWorkbenchStore((state) => state.repositoryMutationError);

export const useSourceControlSidebarOpen = () =>
  useWorkbenchStore(
    (state) => state.sidebarOpen && state.sidebarView === "sourceControl",
  );

export const useSaveAllFailedForCurrentProject = () =>
  useWorkbenchStore((state) =>
    Boolean(
      state.saveAllReport &&
      state.saveAllReport.projectId === state.project?.id,
    ),
  );

export const useHasEditorTabs = () =>
  useWorkbenchStore((state) =>
    state.tabs.some((tab) =>
      (EDITOR_CANVAS_KINDS as readonly string[]).includes(tab.kind),
    ),
  );

export const useActiveFileLineEnding = () =>
  useWorkbenchStore((state) => {
    const tab = state.tabs.find((item) => item.id === state.activeTabId);
    return tab?.kind === "file" && state.activeEditor?.phase === "ready"
      ? state.activeEditor.document.lineEnding
      : null;
  });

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

export const usePendingCloseTab = () =>
  useWorkbenchStore((state) =>
    state.tabs.find((candidate) => candidate.id === state.pendingCloseTabId),
  );

export const useHasGitRepository = (enabled: boolean) =>
  useWorkbenchStore(
    (state) =>
      enabled &&
      state.repositories.roots.some((root) => root.state === "repository"),
  );

export const useResourceHasGitMark = (resource: ResourceRef) =>
  useWorkbenchStore(
    (state) =>
      state.repositories.roots
        .find(
          (root) =>
            root.rootId === resource.rootId && root.state === "repository",
        )
        ?.changes.some(
          (change) =>
            change.resource.relativePath === resource.relativePath &&
            markedGitState(change) !== null,
        ) ?? false,
  );

export const clearPendingFirstSend = () =>
  useWorkbenchStore.setState({ pendingFirstSend: null });

const needsAgentDraft = (
  state: Pick<
    WorkbenchState,
    "projectTransitioning" | "agentCenter" | "tabs" | "activeTabId"
  >,
) =>
  !state.projectTransitioning &&
  state.agentCenter !== "draft" &&
  agentCenterNeedsDraft(state.tabs, state.activeTabId);

export const useAgentDraftContinuityProjectId = (
  windowMode: WorkbenchWindowMode,
) =>
  useWorkbenchStore((state) =>
    windowMode === "agent" &&
    (state.project || state.phase === "ready") &&
    needsAgentDraft(state)
      ? (state.project?.id ?? NO_PROJECT)
      : null,
  );

export function readAgentDraftContinuityState() {
  const state = useWorkbenchStore.getState();
  return {
    project: state.project,
    projectTransitioning: state.projectTransitioning,
    agentCenter: state.agentCenter,
    tabs: state.tabs,
    activeTabId: state.activeTabId,
    newChatDraftOpening: state.newChatDraftOpening,
    newChatDraftOpenOutcome: state.newChatDraftOpenOutcome,
  };
}

export const useAgentCenterIsDraft = () =>
  useWorkbenchStore((state) => state.agentCenter === "draft");

export const useNewChatDraftLoadFailed = () =>
  useWorkbenchStore((state) => state.newChatDraftOpenOutcome === "failed");

export const useDraftShownForChat = (chatId: string | null) =>
  useWorkbenchStore((state) => draftShownFor(state, chatId));

export const readDraftShownForChat = (chatId: string | null) =>
  draftShownFor(useWorkbenchStore.getState(), chatId);

export const useUserOpenedBrowserTabId = () =>
  useWorkbenchStore((state) => state.userOpenedBrowserTabId);

export const useBrowserPaneStatusMessage = (
  error: { projectId: string; message: string } | null,
) =>
  useWorkbenchStore((state) => {
    if (!state.project || state.projectTransitioning) return null;
    const openBrowserCount = state.tabs.filter(
      (tab) => tab.kind === "browser" && tab.status !== "closed",
    ).length;
    if (openBrowserCount >= MAX_OPEN_BROWSER_TABS) {
      return BROWSER_TAB_LIMIT_MESSAGE;
    }
    return error?.projectId === state.project.id &&
      error.message !== BROWSER_TAB_LIMIT_MESSAGE
      ? error.message
      : null;
  });

export const useChatDisplayTitle = (chatId: string | null) =>
  useWorkbenchStore((state) => {
    if (!chatId) return null;
    const found = state.tabs.find((tab) => tab.id === chatId);
    return found ? chatDisplayTitle(found.title) : null;
  });

export const useHasOtherActiveNonChatTab = (pinnedTabId: string | null) =>
  useWorkbenchStore(
    ({ activeTabId, tabs }) =>
      activeTabId !== pinnedTabId &&
      tabs.some(({ id, kind }) => id === activeTabId && kind !== "chat"),
  );

export const useChatTabTitle = (chatId: string | null) =>
  useWorkbenchStore(
    (state) =>
      (chatId
        ? state.tabs.find((tab) => tab.id === chatId && tab.kind === "chat")
            ?.title
        : null) ?? null,
  );

export const useChatUiState = (chatId: string | null) =>
  useWorkbenchStore((state) => (chatId ? state.chatUiById[chatId] : undefined));

export const useChatAttachedContextCount = (chatId: string | null) =>
  useWorkbenchStore((state) =>
    chatId ? (state.chatUiById[chatId]?.attachedContext?.length ?? 0) : 0,
  );

export const useTerminalHandoffForScope = (
  scope: UserTerminalScope,
): TerminalHandoff | null =>
  useWorkbenchStore((state) => {
    const handoff = state.terminalHandoff;
    return handoff?.projectId === scope.projectId &&
      handoff.projectGeneration === scope.projectGeneration &&
      (handoff.chatId ?? null) === (scope.chatId ?? null)
      ? handoff
      : null;
  });

export const subscribeWorkbenchChanges = (listener: () => void) =>
  useWorkbenchStore.subscribe(listener);

export function readRepositoryRefreshSnapshot() {
  const state = useWorkbenchStore.getState();
  return {
    repositoryRequestGeneration: state.repositoryRequestGeneration,
    repositories: state.repositories,
  };
}

export const dispatchCancelCloseTab: WorkbenchState["cancelCloseTab"] = () =>
  useWorkbenchStore.getState().cancelCloseTab();

export const dispatchSaveAndCloseTab: WorkbenchState["saveAndCloseTab"] = () =>
  useWorkbenchStore.getState().saveAndCloseTab();

export const dispatchDiscardAndCloseTab: WorkbenchState["discardAndCloseTab"] =
  () => useWorkbenchStore.getState().discardAndCloseTab();

export function ensureDelegatedSubthreadTab(
  projectId: string,
  childChatId: string,
  entry: { title: string; status: string; updatedAt: number } | undefined,
): void {
  const wb = useWorkbenchStore.getState();
  if (
    wb.tabs.some((tab) => tab.id === childChatId) ||
    wb.project?.id !== projectId
  ) {
    return;
  }
  useWorkbenchStore.setState((state) => ({
    tabs: state.tabs.some((tab) => tab.id === childChatId)
      ? state.tabs
      : [
          ...state.tabs,
          {
            id: childChatId,
            kind: "chat" as const,
            title: entry ? `Chat: ${entry.title}` : "Chat: Sub-thread",
            position: state.tabs.length,
            pinned: false,
            dirty: false,
            status: entry?.status === "working" ? "working" : "idle",
            updatedAt: entry?.updatedAt ?? Date.now(),
          },
        ],
  }));
}

export function useAgentChatPanesWorkspace() {
  const tabs = useWorkbenchStore((s) => s.tabs);
  const activeTabId = useWorkbenchStore((s) => s.activeTabId);
  const project = useWorkbenchStore((s) => s.project);
  const projectGeneration = useWorkbenchStore((s) => s.projectGeneration);
  const nativeTransitionEpoch = useWorkbenchStore(
    (s) => s.nativeTransitionEpoch,
  );
  const projectTransitioning = useWorkbenchStore((s) => s.projectTransitioning);
  return {
    tabs,
    activeTabId,
    project,
    projectGeneration,
    nativeTransitionEpoch,
    projectTransitioning,
  };
}
