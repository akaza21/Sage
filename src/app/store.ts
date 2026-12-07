import { create } from "zustand";
import { createNewChatDraftSlice } from "../features/chat/state/newChatDraftSlice";

import { diffCacheKey } from "../domain/diffIdentity";
import { childResource } from "../domain/resourceIdentity";
import type { ProjectRepositoryStatus } from "../domain/repository";
import { desktop } from "../services/desktop";
import { createEditorSlice } from "../features/files/state/editorSlice";
import { createEditorConflictSlice } from "../features/files/state/fileRenameSlice";
import { createFileCreateSlice } from "../features/files/state/fileCreateSlice";
import { createFileRenameSlice } from "../features/files/state/fileRenameSlice";
import { createHarnessSlice } from "../features/harness/state/harnessSlice";
import { createResourceTrashSlice } from "../features/files/state/resourceTrashSlice";
import { createChatSlice } from "../features/chat/state/chatSlice";
import { createChatArchiveSlice } from "../features/chat/state/chatArchiveSlice";
import { createChatHandoffSlice } from "../features/chat/state/chatHandoffSlice";
import { createChatOwnershipSlice } from "../features/chat/state/chatOwnershipSlice";
import {
  matchesProjectIntent,
  nextProjectGeneration,
} from "./project/projectIntent";
import { hasFileMoveOrTransition } from "./project/projectProjection";
import { createProjectSlice } from "./project/projectSlice";
import { createResourceSlice } from "../features/files/state/resourceSlice";
import { createRepositoryCommitSlice } from "../features/git/state/repositoryCommitSlice";
import { createRepositoryCheckoutSlice } from "../features/git/state/repositoryCheckoutSlice";
import { createRepositoryRemoteSlice } from "../features/git/state/repositoryRemoteSlice";
import { createRepositoryMutationSlice } from "../features/git/state/repositoryMutationSlice";
import { createRepositoryInventorySlice } from "../features/git/state/repositoryInventorySlice";
import { createFileNavigationSlice } from "../features/files/state/fileNavigationSlice";
import { closeWorkbenchTab } from "./tabClosing";
import { shareRepositoryStatus } from "./project/shareRepositoryStatus";
import { loadOpenEditorSettings } from "../features/settings";
import { createBrowserSlice } from "../features/browser/state/browserSlice";
import { registerFeatureAdapters } from "../shared/state/featureAdapters";
import type {
  BrowserSlice,
  ChatFeatureSlice,
  FilesFeatureSlice,
  GitFeatureSlice,
  HarnessSlice,
  SidebarView,
  TerminalHandoff,
  WorkbenchState,
} from "./storeTypes";

export type { SidebarView, TerminalHandoff, WorkbenchState };

registerFeatureAdapters({
  notify: () =>
    import("../features/files/explorer/workspaceNotifyCompose").then(
      (m) =>
        [
          m.WORKSPACE_NOTIFY_EVENT,
          m.workspaceNotifyBatchNotices,
          m.syncLiveProjectWorkspaceNotify,
        ] as const,
    ),
});

const emptyRepositories: ProjectRepositoryStatus = {
  roots: [],
  truncated: false,
  elapsedMs: 0,
};

export const useWorkbenchStore = create<WorkbenchState>((set, get, store) => {
  let settingsReturnTabId: string | null = null;
  return {
    phase: "booting",
    error: null,
    browserClearNotice: null,
    projects: [],
    unscopedChats: [],
    project: null,
    tabs: [],
    archivedChats: [],
    activeTabId: null,
    selectedRootId: null,
    selectedResource: null,
    sidebarOpen: true,
    sidebarView: "explorer",
    sessionId: null,
    messages: [],
    repositories: emptyRepositories,
    turnChanges: [],
    recoveryNotice: null,
    composerText: "",
    sending: false,
    sendRequestGeneration: 0,
    repositoryRefreshing: false,
    repositoryRefreshSuperseded: false,
    repositoryRequestGeneration: 0,
    ...createProjectSlice(set, get, store),
    ...createChatSlice(set, get, store),
    ...createNewChatDraftSlice(set, get, store),
    ...createChatArchiveSlice(set, get, store),
    ...createChatHandoffSlice(set, get, store),
    ...createChatOwnershipSlice(set, get, store),
    ...createRepositoryCommitSlice(set, get, store),
    ...createRepositoryCheckoutSlice(set, get, store),
    ...createRepositoryRemoteSlice(set, get, store),
    ...createRepositoryInventorySlice(set, get, store),
    ...createRepositoryMutationSlice(set, get, store),
    ...createResourceSlice(set, get, store),
    ...createFileNavigationSlice(set, get, store),
    ...createEditorSlice(set, get, store),
    ...createEditorConflictSlice(set, get, store),
    ...createFileCreateSlice(set, get, store),
    ...createFileRenameSlice(set, get, store),
    ...createResourceTrashSlice(set, get, store),
    ...createHarnessSlice(set, get, store),
    ...createBrowserSlice(set, get, store),

    // A root is its top directory: select it as one, then list it once the
    // selection took (it refuses during a transition, rename or trash).
    selectRoot: (rootId) => {
      const resource = childResource(rootId);
      get().selectDirectory(resource);
      if (get().selectedResource === resource)
        void get().loadDirectory(resource);
    },

    activateTab: async (tabId, submission) => {
      const s0 = get();
      const generation = s0.projectGeneration;
      const projectId = s0.project?.id;
      if (!projectId || hasFileMoveOrTransition(s0)) return;
      const tab = s0.tabs.find((candidate) => candidate.id === tabId);
      if (!tab) return;
      if (s0.pendingFirstSend !== submission) set({ pendingFirstSend: null });
      if (
        tab.kind === "chat" &&
        s0.agentCenter === "draft" &&
        tab.id === s0.activeTabId
      ) {
        set({ agentCenter: "chat", pendingFirstSend: null });
        return;
      }
      if (tab.id !== s0.activeTabId) {
        try {
          await s0.flushActiveEditor();
        } catch (error) {
          if (matchesProjectIntent(get(), generation, projectId)) {
            set({ error: errorMessage(error) });
          }
          return;
        }
        const s1 = get();
        if (
          s1.projectTransitioning ||
          !matchesProjectIntent(s1, generation, projectId) ||
          !s1.tabs.some((candidate) => candidate.id === tab.id)
        ) {
          return;
        }
        if (tab.kind === "chat") {
          await s1.activateChat(tab.id, undefined, submission);
          return;
        }
        set({
          activeTabId: tab.id,
          selectedRootId: tab.resource?.rootId ?? s1.selectedRootId,
          selectedResource: tab.resource ?? s1.selectedResource,
          activeEditor: null,
          error: null,
        });
      }
      const s2 = get();
      if (tab.kind === "file" && tab.resource) {
        await s2.loadEditor(tab.resource);
        void s2.revealFile(tab.resource);
      } else if (tab.kind === "diff" && tab.resource) {
        const key = diffCacheKey(tab.repository, tab.resource, tab.diffRef);
        if (s2.diffs[key]?.phase === "loading") {
          set((state) => {
            const diffs = { ...state.diffs };
            delete diffs[key];
            return { diffs };
          });
        }
        void s2.loadDiff(tab.resource, tab.repository, tab.diffRef);
        void s2.revealFile(tab.resource);
      }
    },

    closeTab: (tabId) => {
      const preferredNextTabId =
        tabId === "settings:appearance" ? settingsReturnTabId : null;
      closeWorkbenchTab(set, get, tabId, preferredNextTabId);
      if (
        tabId === "settings:appearance" &&
        !get().tabs.some((tab) => tab.id === tabId)
      ) {
        settingsReturnTabId = null;
      }
    },

    openSettings: async (page) => {
      const source = get();
      const { default: openEditorSettings } = await loadOpenEditorSettings();
      return openEditorSettings(
        set,
        get,
        source,
        (tabId) => (settingsReturnTabId = tabId),
        page,
      );
    },

    refreshRepository: async () => {
      const s = get();
      if (
        hasFileMoveOrTransition(s) ||
        s.repositoryCommit !== null ||
        s.repositoryMutation !== null ||
        (s.repositoryRefreshing && s.repositoryRefreshSuperseded)
      )
        return;
      const generation = s.projectGeneration;
      const projectId = s.project?.id;
      if (!projectId) return;
      const requestGeneration = nextProjectGeneration(
        s.repositoryRequestGeneration,
      );
      set({
        repositoryRefreshing: true,
        repositoryRefreshSuperseded: s.repositoryRefreshing,
        repositoryRequestGeneration: requestGeneration,
      });
      const isLatest = () => {
        const cur = get();
        return (
          matchesProjectIntent(cur, generation, projectId) &&
          cur.repositoryRequestGeneration === requestGeneration
        );
      };
      try {
        const repositories = await desktop.getRepositoryStatus();
        if (isLatest()) {
          set((state) => ({
            repositories: shareRepositoryStatus(
              state.repositories,
              repositories,
            ),
            repositoryRefreshing: false,
            repositoryRefreshSuperseded: false,
            repositoryCommitError:
              state.repositoryCommitError?.kind === "effectUnknown"
                ? null
                : state.repositoryCommitError,
          }));
        }
      } catch (error) {
        if (isLatest()) {
          set({
            repositoryRefreshing: false,
            repositoryRefreshSuperseded: false,
            error: errorMessage(error),
          });
        }
      }
    },

    setSidebarView: (sidebarView) => set({ sidebarView, sidebarOpen: true }),
    toggleSidebar: () => set((state) => ({ sidebarOpen: !state.sidebarOpen })),
  };
});
import { errorMessage } from "../domain/errors";
import { agentPaneStores } from "../shared/state/featureAdapters";

agentPaneStores.workbench = useWorkbenchStore;

const getWorkbenchState = useWorkbenchStore.getState;
type SliceHook<S> = <T>(selector: (state: S) => T) => T;
export const useBrowserSlice: SliceHook<BrowserSlice> = useWorkbenchStore;
export const getBrowserSlice: () => BrowserSlice = getWorkbenchState;
export const useChatSlice: SliceHook<ChatFeatureSlice> = useWorkbenchStore;
export const getChatSlice: () => ChatFeatureSlice = getWorkbenchState;
export const useFilesSlice: SliceHook<FilesFeatureSlice> = useWorkbenchStore;
export const getFilesSlice: () => FilesFeatureSlice = getWorkbenchState;
export const useGitSlice: SliceHook<GitFeatureSlice> = useWorkbenchStore;
export const getGitSlice: () => GitFeatureSlice = getWorkbenchState;
export const useHarnessSlice: SliceHook<HarnessSlice> = useWorkbenchStore;
export const getHarnessSlice: () => HarnessSlice = getWorkbenchState;
