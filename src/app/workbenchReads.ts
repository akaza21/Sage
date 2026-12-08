import type { WorkbenchState } from "./storeTypes";
import { useWorkbenchStore } from "./store";

/**
 * Shared named workbench selectors and imperative dispatchers. Features, shell,
 * and App subscribe and dispatch through these named entrypoints (or their own
 * `state/selectors.ts`) instead of reading the aggregate workbench store.
 */

const readField =
  <K extends keyof WorkbenchState>(key: K) =>
  (): WorkbenchState[K] =>
    useWorkbenchStore((state) => state[key]);

const getField =
  <K extends keyof WorkbenchState>(key: K) =>
  (): WorkbenchState[K] =>
    useWorkbenchStore.getState()[key];

// Core project & lifecycle hooks
export const useWorkbenchPhase = readField("phase");
export const useWorkbenchError = readField("error");
export const useBrowserClearNotice = readField("browserClearNotice");
export const useOpenProject = readField("project");
export const useOpenProjectId = (): string | null =>
  useWorkbenchStore((state) => state.project?.id ?? null);
export const useOpenProjectName = (): string | undefined =>
  useWorkbenchStore((state) => state.project?.name);
export const useOpenProjectRoots = () =>
  useWorkbenchStore((state) => state.project?.roots);
export const useProjectGeneration = readField("projectGeneration");
export const useNativeTransitionEpoch = readField("nativeTransitionEpoch");
export const useProjectTransitioning = readField("projectTransitioning");
export const useProjectList = readField("projects");
export const useUnscopedChats = readField("unscopedChats");
export const useArchivedChats = readField("archivedChats");
export const useRecoveryNotice = readField("recoveryNotice");
export const useWorkbenchInitialize = readField("initialize");
export const useCreateProject = readField("createProject");
export const useAddProjectRoot = readField("addProjectRoot");

// Tabs, editor & sidebar hooks
export const useWorkbenchTabs = readField("tabs");
export const useActiveTabId = readField("activeTabId");
export const usePendingCloseTabId = readField("pendingCloseTabId");
export const useSelectedRootId = readField("selectedRootId");
export const useSelectedResource = readField("selectedResource");
export const useSidebarOpen = readField("sidebarOpen");
export const useSidebarView = readField("sidebarView");
export const useActiveEditor = readField("activeEditor");
export const useFileNavigationTarget = readField("fileNavigationTarget");
export const useActivateTab = readField("activateTab");
export const useCloseTab = readField("closeTab");
export const useOpenFile = readField("openFile");
export const useOpenFileLocation = readField("openFileLocation");
export const useOpenDiff = readField("openDiff");
export const useOpenSettings = readField("openSettings");
export const useToggleSidebar = readField("toggleSidebar");
export const useSetSidebarView = readField("setSidebarView");
export const useSelectRoot = readField("selectRoot");
export const useSelectDirectory = readField("selectDirectory");
export const useToggleDirectory = readField("toggleDirectory");
export const useLoadDirectory = readField("loadDirectory");

// Repository hooks
export const useRepositories = readField("repositories");
export const useRefreshRepository = readField("refreshRepository");
export const useSelectedRepository = readField("selectedRepository");
export const useSelectedRepositoryStatus = readField(
  "selectedRepositoryStatus",
);

// Harness hooks
export const useHarnesses = readField("harnesses");
export const useSelectedHarnessId = readField("selectedHarnessId");
export const useHarnessModels = readField("models");
export const useHarnessDiscoveryPhase = readField("harnessDiscoveryPhase");
export const useHarnessDiscoveryError = readField("harnessDiscoveryError");
export const useHarnessDiscoveryFailureReason = readField(
  "harnessDiscoveryFailureReason",
);
export const useHarnessAccount = readField("harnessAccount");
export const useSelectHarness = readField("selectHarness");
export const useSelectModel = readField("selectModel");

// Chat hooks
export const useChatUiById = readField("chatUiById");
export const useChatSessionId = readField("sessionId");
export const useTurnChanges = readField("turnChanges");
export const useNewChatDraft = readField("newChatDraft");
export const useDraftFocusRequest = readField("draftFocusRequest");
export const useNewChatDraftOpenOutcome = readField("newChatDraftOpenOutcome");
export const useCreateChat = readField("createChat");
export const useRestoreChat = readField("restoreChat");
export const useDeleteChat = readField("deleteChat");
export const useHandoffChat = readField("handoffChat");
export const useSetChatProject = readField("setChatProject");
export const useDismissChatRowError = readField("dismissChatRowError");
export const useUpdateNewChatDraft = readField("updateNewChatDraft");

// Named imperative readers (snapshot-at-call-time for event handlers/effects)
export const readOpenProject = getField("project");
export const readOpenProjectId = (): string | null =>
  useWorkbenchStore.getState().project?.id ?? null;
export const readProjectGeneration = getField("projectGeneration");
export const readNativeTransitionEpoch = getField("nativeTransitionEpoch");
export const readProjectTransitioning = getField("projectTransitioning");
export const readProjectList = getField("projects");
export const readUnscopedChats = getField("unscopedChats");
export const readWorkbenchTabs = getField("tabs");
export const readActiveTabId = getField("activeTabId");
export const readPendingCloseTabId = getField("pendingCloseTabId");
export const readSelectedResource = getField("selectedResource");
export const readActiveEditor = getField("activeEditor");
export const readWorkbenchError = getField("error");
export const readRepositories = getField("repositories");
export const readHarnesses = getField("harnesses");
export const readChatUiById = getField("chatUiById");
export const readChatOwnershipEpoch = getField("chatOwnershipEpoch");
export const readNewChatDraft = getField("newChatDraft");
export const readBootstrapWorkbenchLayout = getField(
  "bootstrapWorkbenchLayout",
);
export const readWorkbenchNavigationSnapshot = () => {
  const s = useWorkbenchStore.getState();
  return {
    phase: s.phase,
    project: s.project,
    projectGeneration: s.projectGeneration,
    nativeTransitionEpoch: s.nativeTransitionEpoch,
    projectTransitioning: s.projectTransitioning,
    tabs: s.tabs,
    activeTabId: s.activeTabId,
    activeEditor: s.activeEditor,
    selectedResource: s.selectedResource,
    sidebarOpen: s.sidebarOpen,
    sidebarView: s.sidebarView,
    repositories: s.repositories,
  };
};

// Named imperative actions
export const dispatchActivateTab: WorkbenchState["activateTab"] = (...args) =>
  useWorkbenchStore.getState().activateTab(...args);
export const dispatchActivateChat: WorkbenchState["activateChat"] = (...args) =>
  useWorkbenchStore.getState().activateChat(...args);
export const dispatchCloseTab: WorkbenchState["closeTab"] = (...args) =>
  useWorkbenchStore.getState().closeTab(...args);
export const dispatchOpenFile: WorkbenchState["openFile"] = (...args) =>
  useWorkbenchStore.getState().openFile(...args);
export const dispatchOpenFileLocation: WorkbenchState["openFileLocation"] = (
  ...args
) => useWorkbenchStore.getState().openFileLocation(...args);
export const dispatchOpenDiff: WorkbenchState["openDiff"] = (...args) =>
  useWorkbenchStore.getState().openDiff(...args);
export const dispatchOpenBrowser: WorkbenchState["openBrowser"] = (...args) =>
  useWorkbenchStore.getState().openBrowser(...args);
export const dispatchOpenSettings: WorkbenchState["openSettings"] = (...args) =>
  useWorkbenchStore.getState().openSettings(...args);
export const dispatchOpenNewChatDraft: WorkbenchState["openNewChatDraft"] = (
  ...args
) => useWorkbenchStore.getState().openNewChatDraft(...args);
export const dispatchRefreshRepository: WorkbenchState["refreshRepository"] = (
  ...args
) => useWorkbenchStore.getState().refreshRepository(...args);
export const dispatchApplyHarnessDiscovery: WorkbenchState["applyHarnessDiscovery"] =
  (...args) => useWorkbenchStore.getState().applyHarnessDiscovery(...args);
export const dispatchCloseWorkbench: WorkbenchState["closeWorkbench"] = (
  ...args
) => useWorkbenchStore.getState().closeWorkbench(...args);
export const dispatchFlushActiveEditor: WorkbenchState["flushActiveEditor"] = (
  ...args
) => useWorkbenchStore.getState().flushActiveEditor(...args);
export const dispatchLoadDirectory: WorkbenchState["loadDirectory"] = (
  ...args
) => useWorkbenchStore.getState().loadDirectory(...args);
export const dispatchLoadEditor: WorkbenchState["loadEditor"] = (...args) =>
  useWorkbenchStore.getState().loadEditor(...args);
export const dispatchRevealFile: WorkbenchState["revealFile"] = (...args) =>
  useWorkbenchStore.getState().revealFile(...args);
export const dispatchSelectDirectory: WorkbenchState["selectDirectory"] = (
  ...args
) => useWorkbenchStore.getState().selectDirectory(...args);
export const dispatchToggleSidebar: WorkbenchState["toggleSidebar"] = (
  ...args
) => useWorkbenchStore.getState().toggleSidebar(...args);
export const dispatchSetSidebarView: WorkbenchState["setSidebarView"] = (
  ...args
) => useWorkbenchStore.getState().setSidebarView(...args);
export const dispatchAddProjectRoot: WorkbenchState["addProjectRoot"] = (
  ...args
) => useWorkbenchStore.getState().addProjectRoot(...args);
export const dispatchSwitchProject: WorkbenchState["switchProject"] = (
  ...args
) => useWorkbenchStore.getState().switchProject(...args);
export const dispatchCreateChat: WorkbenchState["createChat"] = (...args) =>
  useWorkbenchStore.getState().createChat(...args);
export const dispatchArchiveChat: WorkbenchState["archiveChat"] = (...args) =>
  useWorkbenchStore.getState().archiveChat(...args);
export const dispatchRenameChat: WorkbenchState["renameChat"] = (...args) =>
  useWorkbenchStore.getState().renameChat(...args);
export const dispatchPinChat: WorkbenchState["pinChat"] = (...args) =>
  useWorkbenchStore.getState().pinChat(...args);
export const dispatchMoveChat: WorkbenchState["moveChat"] = (...args) =>
  useWorkbenchStore.getState().moveChat(...args);
export const dispatchOpenRailChat: WorkbenchState["openRailChat"] = (...args) =>
  useWorkbenchStore.getState().openRailChat(...args);
export const dispatchSendPrompt: WorkbenchState["sendPrompt"] = (...args) =>
  useWorkbenchStore.getState().sendPrompt(...args);
export const dispatchSendNewChatDraft: WorkbenchState["sendNewChatDraft"] = (
  ...args
) => useWorkbenchStore.getState().sendNewChatDraft(...args);
export const dispatchUpdateNewChatDraft: WorkbenchState["updateNewChatDraft"] =
  (...args) => useWorkbenchStore.getState().updateNewChatDraft(...args);
export const dispatchSetChatComposer: WorkbenchState["setChatComposer"] = (
  ...args
) => useWorkbenchStore.getState().setChatComposer(...args);
export const dispatchSetChatActionState: WorkbenchState["setChatActionState"] =
  (...args) => useWorkbenchStore.getState().setChatActionState(...args);
export const dispatchAttachChatContext: WorkbenchState["attachChatContext"] = (
  ...args
) => useWorkbenchStore.getState().attachChatContext(...args);
export const dispatchDetachChatContext: WorkbenchState["detachChatContext"] = (
  ...args
) => useWorkbenchStore.getState().detachChatContext(...args);
export const dispatchCaptureChatOwnership: WorkbenchState["captureChatOwnership"] =
  (...args) => useWorkbenchStore.getState().captureChatOwnership(...args);
export const dispatchSelectHarness: WorkbenchState["selectHarness"] = (
  ...args
) => useWorkbenchStore.getState().selectHarness(...args);
export const dispatchRetryHarnessDiscovery: WorkbenchState["retryHarnessDiscovery"] =
  (...args) => useWorkbenchStore.getState().retryHarnessDiscovery(...args);
export const dispatchCancelHarnessSignIn: WorkbenchState["cancelHarnessSignIn"] =
  (...args) => useWorkbenchStore.getState().cancelHarnessSignIn(...args);
export const dispatchLoadRepositoryInventory: WorkbenchState["loadRepositoryInventory"] =
  (...args) => useWorkbenchStore.getState().loadRepositoryInventory(...args);
export const dispatchSelectRepository: WorkbenchState["selectRepository"] = (
  ...args
) => useWorkbenchStore.getState().selectRepository(...args);
export const dispatchPushRemote: WorkbenchState["pushRemote"] = (...args) =>
  useWorkbenchStore.getState().pushRemote(...args);
export const dispatchTrashProjectResource: WorkbenchState["trashProjectResource"] =
  (...args) => useWorkbenchStore.getState().trashProjectResource(...args);
export const dispatchClearFileRenameError: WorkbenchState["clearFileRenameError"] =
  (...args) => useWorkbenchStore.getState().clearFileRenameError(...args);
export const dispatchClearResourceTrashError: WorkbenchState["clearResourceTrashError"] =
  (...args) => useWorkbenchStore.getState().clearResourceTrashError(...args);
export const dispatchClearRepositoryMutationError: WorkbenchState["clearRepositoryMutationError"] =
  (...args) =>
    useWorkbenchStore.getState().clearRepositoryMutationError(...args);

// Narrow named mutations
export const setWorkbenchError = (error: string | null) =>
  useWorkbenchStore.setState({ error });
export const showWorkbenchSidebar = (
  sidebarView: WorkbenchState["sidebarView"],
) => useWorkbenchStore.setState({ sidebarOpen: true, sidebarView });
export const setWorkbenchSidebarOpen = (sidebarOpen: boolean) =>
  useWorkbenchStore.setState({ sidebarOpen });

export function readOutlineTarget() {
  const { activeEditor, activeTabId, tabs } = useWorkbenchStore.getState();
  return { activeEditor, activeTabId, tabs };
}

export function subscribeOutlineTarget(listener: () => void) {
  return useWorkbenchStore.subscribe(listener);
}
