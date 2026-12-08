import type { WorkbenchState } from "./storeTypes";
import { useWorkbenchStore } from "./store";

/**
 * Shared named workbench selectors and imperative dispatchers used across
 * multiple layers. Feature- and shell-specific selectors live in their own
 * `state/*Selectors.ts` modules.
 */

export const readField =
  <K extends keyof WorkbenchState>(key: K) =>
  (): WorkbenchState[K] =>
    useWorkbenchStore((state) => state[key]);

export const getField =
  <K extends keyof WorkbenchState>(key: K) =>
  (): WorkbenchState[K] =>
    useWorkbenchStore.getState()[key];

export const callAction = <K extends keyof WorkbenchState>(
  key: K,
): WorkbenchState[K] =>
  ((...args: unknown[]) =>
    (useWorkbenchStore.getState()[key] as (...a: unknown[]) => unknown)(
      ...args,
    )) as WorkbenchState[K];

export const useWorkbenchPhase = /*#__PURE__*/ readField("phase");
export const useWorkbenchError = /*#__PURE__*/ readField("error");
export const useBrowserClearNotice =
  /*#__PURE__*/ readField("browserClearNotice");
export const useOpenProject = /*#__PURE__*/ readField("project");
export const useOpenProjectId = (): string | null =>
  useWorkbenchStore((state) => state.project?.id ?? null);
export const useOpenProjectRoots = () =>
  useWorkbenchStore((state) => state.project?.roots);
export const useProjectGeneration =
  /*#__PURE__*/ readField("projectGeneration");
export const useNativeTransitionEpoch = /*#__PURE__*/ readField(
  "nativeTransitionEpoch",
);
export const useProjectTransitioning = /*#__PURE__*/ readField(
  "projectTransitioning",
);
export const useProjectList = /*#__PURE__*/ readField("projects");
export const useUnscopedChats = /*#__PURE__*/ readField("unscopedChats");
export const useArchivedChats = /*#__PURE__*/ readField("archivedChats");
export const useRecoveryNotice = /*#__PURE__*/ readField("recoveryNotice");
export const useWorkbenchInitialize = /*#__PURE__*/ readField("initialize");

export const useWorkbenchTabs = /*#__PURE__*/ readField("tabs");
export const useActiveTabId = /*#__PURE__*/ readField("activeTabId");
export const usePendingCloseTabId =
  /*#__PURE__*/ readField("pendingCloseTabId");
export const useSelectedResource = /*#__PURE__*/ readField("selectedResource");
export const useSidebarOpen = /*#__PURE__*/ readField("sidebarOpen");
export const useSidebarView = /*#__PURE__*/ readField("sidebarView");

export const useRepositories = /*#__PURE__*/ readField("repositories");
export const useSelectedRepository =
  /*#__PURE__*/ readField("selectedRepository");
export const useSelectedRepositoryStatus = /*#__PURE__*/ readField(
  "selectedRepositoryStatus",
);

export const useHarnesses = /*#__PURE__*/ readField("harnesses");
export const useSelectedHarnessId =
  /*#__PURE__*/ readField("selectedHarnessId");
export const useHarnessModels = /*#__PURE__*/ readField("models");
export const useHarnessDiscoveryPhase = /*#__PURE__*/ readField(
  "harnessDiscoveryPhase",
);

export const useChatUiById = /*#__PURE__*/ readField("chatUiById");
export const useNewChatDraft = /*#__PURE__*/ readField("newChatDraft");
export const useNewChatDraftOpenOutcome = /*#__PURE__*/ readField(
  "newChatDraftOpenOutcome",
);
export const useTerminalHandoff = /*#__PURE__*/ readField("terminalHandoff");

export const readOpenProject = /*#__PURE__*/ getField("project");
export const readOpenProjectId = (): string | null =>
  useWorkbenchStore.getState().project?.id ?? null;
export const readProjectGeneration =
  /*#__PURE__*/ getField("projectGeneration");
export const readNativeTransitionEpoch = /*#__PURE__*/ getField(
  "nativeTransitionEpoch",
);
export const readProjectTransitioning = /*#__PURE__*/ getField(
  "projectTransitioning",
);
export const readProjectList = /*#__PURE__*/ getField("projects");
export const readUnscopedChats = /*#__PURE__*/ getField("unscopedChats");
export const readArchivedChats = /*#__PURE__*/ getField("archivedChats");
export const readWorkbenchTabs = /*#__PURE__*/ getField("tabs");
export const readActiveTabId = /*#__PURE__*/ getField("activeTabId");
export const readActiveEditor = /*#__PURE__*/ getField("activeEditor");
export const readWorkbenchError = /*#__PURE__*/ getField("error");
export const readChatUiById = /*#__PURE__*/ getField("chatUiById");
export const readBootstrapWorkbenchLayout = /*#__PURE__*/ getField(
  "bootstrapWorkbenchLayout",
);
export const readWorkbenchNavigationSnapshot = (): Pick<
  WorkbenchState,
  | "phase"
  | "error"
  | "project"
  | "projects"
  | "unscopedChats"
  | "archivedChats"
  | "projectGeneration"
  | "nativeTransitionEpoch"
  | "projectTransitioning"
  | "tabs"
  | "activeTabId"
  | "activeEditor"
  | "selectedRootId"
  | "selectedResource"
  | "sidebarOpen"
  | "sidebarView"
  | "repositories"
  | "repositoryRequestGeneration"
  | "directoryListings"
  | "fileRenameInFlight"
  | "resourceTrashInFlight"
  | "fileCreateInFlight"
  | "folderCreateInFlight"
  | "fileNavigationTarget"
  | "chatOwnershipEpoch"
  | "chatLayoutEpoch"
  | "chatUiById"
  | "composerText"
  | "harnesses"
  | "selectedHarnessId"
  | "selectedModelId"
  | "models"
  | "harnessAccount"
  | "harnessDiscoveryPhase"
  | "harnessAccountReadStartedAt"
  | "harnessRequestGeneration"
  | "pendingHarnessSignIn"
  | "agentCenter"
  | "newChatDraft"
  | "newChatDraftOpening"
  | "newChatDraftOpenOutcome"
  | "pendingFirstSend"
  | "terminalHandoff"
> => useWorkbenchStore.getState();

export const dispatchActivateTab = /*#__PURE__*/ callAction("activateTab");
export const dispatchActivateChat = /*#__PURE__*/ callAction("activateChat");
export const dispatchCloseTab = /*#__PURE__*/ callAction("closeTab");
export const dispatchOpenFile = /*#__PURE__*/ callAction("openFile");
export const dispatchOpenFileLocation =
  /*#__PURE__*/ callAction("openFileLocation");
export const dispatchOpenDiff = /*#__PURE__*/ callAction("openDiff");
export const dispatchOpenBrowser = /*#__PURE__*/ callAction("openBrowser");
export const dispatchOpenSettings = /*#__PURE__*/ callAction("openSettings");
export const dispatchOpenNewChatDraft =
  /*#__PURE__*/ callAction("openNewChatDraft");
export const dispatchRefreshRepository =
  /*#__PURE__*/ callAction("refreshRepository");
export const dispatchApplyHarnessDiscovery = /*#__PURE__*/ callAction(
  "applyHarnessDiscovery",
);
export const dispatchCloseWorkbench =
  /*#__PURE__*/ callAction("closeWorkbench");
export const dispatchFlushActiveEditor =
  /*#__PURE__*/ callAction("flushActiveEditor");
export const dispatchLoadDirectory = /*#__PURE__*/ callAction("loadDirectory");
export const dispatchRevealFile = /*#__PURE__*/ callAction("revealFile");
export const dispatchSelectDirectory =
  /*#__PURE__*/ callAction("selectDirectory");
export const dispatchSelectRoot = /*#__PURE__*/ callAction("selectRoot");
export const dispatchToggleSidebar = /*#__PURE__*/ callAction("toggleSidebar");
export const subscribeWorkbenchStore = (
  listener: (state: ReturnType<typeof readWorkbenchNavigationSnapshot>) => void,
) => useWorkbenchStore.subscribe(listener);
export const dispatchSetSidebarView =
  /*#__PURE__*/ callAction("setSidebarView");
export const dispatchSwitchProject = /*#__PURE__*/ callAction("switchProject");
export const dispatchRestoreChat = /*#__PURE__*/ callAction("restoreChat");
export const dispatchOpenRailChat = /*#__PURE__*/ callAction("openRailChat");
export const dispatchSendPrompt = /*#__PURE__*/ callAction("sendPrompt");
export const dispatchSetChatComposer =
  /*#__PURE__*/ callAction("setChatComposer");
export const dispatchSetChatActionState =
  /*#__PURE__*/ callAction("setChatActionState");
export const dispatchAttachChatContext =
  /*#__PURE__*/ callAction("attachChatContext");
export const dispatchDetachChatContext =
  /*#__PURE__*/ callAction("detachChatContext");
export const dispatchCaptureChatOwnership = /*#__PURE__*/ callAction(
  "captureChatOwnership",
);
export const dispatchSelectHarness = /*#__PURE__*/ callAction("selectHarness");
export const dispatchSelectModel = /*#__PURE__*/ callAction("selectModel");
export const dispatchRetryHarnessDiscovery = /*#__PURE__*/ callAction(
  "retryHarnessDiscovery",
);
export const dispatchCancelHarnessSignIn = /*#__PURE__*/ callAction(
  "cancelHarnessSignIn",
);
export const dispatchLoadRepositoryInventory = /*#__PURE__*/ callAction(
  "loadRepositoryInventory",
);
export const setWorkbenchError = (error: string | null) =>
  useWorkbenchStore.setState({ error });
export const setWorkbenchSidebarOpen = (sidebarOpen: boolean) =>
  useWorkbenchStore.setState({ sidebarOpen });
export const showWorkbenchSidebar = (
  sidebarView: WorkbenchState["sidebarView"],
) => useWorkbenchStore.setState({ sidebarOpen: true, sidebarView });
export const useHarnessAccount = /*#__PURE__*/ readField("harnessAccount");
export const useRepositoryControlsBusy = (): boolean =>
  useWorkbenchStore(
    (s) =>
      s.projectTransitioning ||
      s.repositoryRefreshing ||
      !!s.repositoryCheckout ||
      !!s.repositoryMutation ||
      !!s.repositoryCommit ||
      !!s.repositoryRemote,
  );
export const runSettingsStaleChatCleanup = (
  cleanUp: (
    store: typeof useWorkbenchStore,
    command: "delete_archived_chats" | "remove_project" | "delete_stale_chats",
    target: { cutoff: number },
  ) => Promise<{ committed: boolean; stopped: string | null }>,
  cutoff: number,
) => cleanUp(useWorkbenchStore, "delete_stale_chats", { cutoff });
export const useChatMessages = /*#__PURE__*/ readField("messages");
export const useDiffCommentBusy = (chatId: string | null): boolean =>
  useWorkbenchStore((state) =>
    chatId ? (state.chatUiById[chatId]?.sending ?? false) : true,
  );
