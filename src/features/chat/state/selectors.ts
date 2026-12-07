import { useWorkbenchStore } from "../../../app/store";
import type { StoreApi } from "zustand";
import type {
  ScopedWorkbenchStore,
  ScopedWorkbenchView,
  WorkbenchState,
} from "../../../app/storeTypes";

// <keys>
export type ChatWorkbenchKey =
  | "activateTab"
  | "activeTabId"
  | "addProjectRoot"
  | "agentCenter"
  | "archivedChats"
  | "attachChatContext"
  | "cancelHarnessSignIn"
  | "captureChatOwnership"
  | "chatError"
  | "chatOwnershipEpoch"
  | "chatUiById"
  | "clearChatComposer"
  | "composerText"
  | "createProject"
  | "detachChatContext"
  | "directoryListings"
  | "discardNewChatDraft"
  | "draftFocusRequest"
  | "error"
  | "handoffChat"
  | "harnessDiscoveryError"
  | "harnessDiscoveryFailureReason"
  | "harnessDiscoveryPhase"
  | "harnesses"
  | "loadDirectory"
  | "messages"
  | "models"
  | "nativeTransitionEpoch"
  | "newChatDraft"
  | "openDiff"
  | "openFileLocation"
  | "openNewChatDraft"
  | "pendingFirstSend"
  | "phase"
  | "project"
  | "projectGeneration"
  | "projectTransitioning"
  | "projects"
  | "reloadNewChatDraft"
  | "repositoryCheckout"
  | "repositoryCommit"
  | "repositoryMutation"
  | "repositoryRefreshing"
  | "repositoryRemote"
  | "restoreChatComposer"
  | "retryHarnessDiscovery"
  | "selectDraftHarness"
  | "selectDraftModel"
  | "selectHarness"
  | "selectModel"
  | "selectedHarnessId"
  | "selectedModelId"
  | "selectedResource"
  | "selectedRootId"
  | "sendNewChatDraft"
  | "sendPrompt"
  | "sending"
  | "sessionId"
  | "setChatActionState"
  | "setChatComposer"
  | "setChatHarnessSelection"
  | "setChatProject"
  | "setComposerText"
  | "switchProject"
  | "tabs"
  | "terminalHandoff"
  | "turnChanges"
  | "unscopedChats"
  | "updateNewChatDraft";
// </keys>

export const useChatWorkbench: ScopedWorkbenchStore<ChatWorkbenchKey> =
  useWorkbenchStore;

/** The chat feature's view of the workbench state. */
export type ChatWorkbenchView = ScopedWorkbenchView<ChatWorkbenchKey>;

/**
 * Whole-store seam for cross-slice transitions that commit an authoritative
 * projection (chat/project transition contexts, editor bridges, queue
 * persistence). Everything else reads and writes through the scoped hook.
 */
export const chatTransitionStore: StoreApi<WorkbenchState> = useWorkbenchStore;

/** One chat's UI entry (sending, errors, queue), or undefined when unowned. */
export function useChatUi(
  chatId: string | null | undefined,
): ChatWorkbenchView["chatUiById"][string] | undefined {
  return useChatWorkbench((state) =>
    chatId ? state.chatUiById[chatId] : undefined,
  );
}

/** The new-chat draft's first send while it is being committed, or null. */
export function usePendingFirstSend(): ChatWorkbenchView["pendingFirstSend"] {
  return useChatWorkbench((state) => state.pendingFirstSend);
}

// Harness reads the chat feature renders. Kept here rather than read through
// the harness barrel, whose deferred sign-in modules must stay off the
// Agent chat's static closure.

/** Every installed harness, as discovery last reported them. */
export function useChatHarnesses(): ChatWorkbenchView["harnesses"] {
  return useChatWorkbench((state) => state.harnesses);
}

/** The globally selected harness's id. */
export function useChatSelectedHarnessId(): ChatWorkbenchView["selectedHarnessId"] {
  return useChatWorkbench((state) => state.selectedHarnessId);
}

/** The selected harness's discovered models. */
export function useChatHarnessModels(): ChatWorkbenchView["models"] {
  return useChatWorkbench((state) => state.models);
}

/** Where harness discovery stands for the selected harness. */
export function useChatHarnessDiscoveryPhase(): ChatWorkbenchView["harnessDiscoveryPhase"] {
  return useChatWorkbench((state) => state.harnessDiscoveryPhase);
}
