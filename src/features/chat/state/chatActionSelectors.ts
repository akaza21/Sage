import { useWorkbenchStore } from "../../../app/store";
import type { WorkbenchState } from "../../../app/storeTypes";
import { callAction } from "../../../app/workbenchReads";
import type {
  ChatOwnershipEntry,
  QueuedChatPrompt,
} from "../../../domain/chatOwnership";

export const setPendingFirstSendState = (
  pendingFirstSend: WorkbenchState["pendingFirstSend"],
): void => useWorkbenchStore.setState({ pendingFirstSend });

export function updateOwnedChatQueueState(
  chatId: string | undefined,
  change: Partial<
    Pick<ChatOwnershipEntry, "queuedTurnBarrier" | "knownTurnOrder">
  >,
  laterTurnOrder: (
    next: NonNullable<ChatOwnershipEntry["knownTurnOrder"]>,
    prev: NonNullable<ChatOwnershipEntry["knownTurnOrder"]>,
  ) => boolean,
): void {
  const state = useWorkbenchStore.getState();
  const ownerId = chatId ?? state.activeTabId;
  const intent = ownerId ? state.captureChatOwnership(ownerId) : null;
  if (!intent) return;
  useWorkbenchStore.setState((current) => {
    if (
      current.project?.id !== intent.projectId ||
      current.chatOwnershipEpoch !== intent.ownershipEpoch
    )
      return current;
    const owned = current.chatUiById[intent.chatId];
    if (!owned) return current;
    if (
      change.knownTurnOrder &&
      owned.knownTurnOrder &&
      !laterTurnOrder(change.knownTurnOrder, owned.knownTurnOrder)
    )
      return current;
    return {
      chatUiById: {
        ...current.chatUiById,
        [intent.chatId]: { ...owned, ...change },
      },
    };
  });
}

export function subscribeArchivedChatChanges(
  onChanged: (
    next: Pick<WorkbenchState, "archivedChats" | "projects" | "unscopedChats">,
    prev: Pick<WorkbenchState, "archivedChats" | "projects" | "unscopedChats">,
  ) => void,
) {
  return useWorkbenchStore.subscribe((state, previous) => {
    if (
      state.archivedChats === previous.archivedChats &&
      state.projects === previous.projects &&
      state.unscopedChats === previous.unscopedChats
    )
      return;
    onChanged(state, previous);
  });
}

export const dispatchClearChatComposer =
  /*#__PURE__*/ callAction("clearChatComposer");
export const dispatchRestoreChatComposer = /*#__PURE__*/ callAction(
  "restoreChatComposer",
);
export const dispatchSetComposerText =
  /*#__PURE__*/ callAction("setComposerText");
export const dispatchSetChatHarnessSelection = /*#__PURE__*/ callAction(
  "setChatHarnessSelection",
);

export const persistChatQueueInStore = (
  chatId: string | undefined,
  bindingId: string,
  modelId: string | null,
) =>
  import("./chatQueueActions").then((m) =>
    m.persistQueuedChatPrompt(useWorkbenchStore, chatId, bindingId, modelId),
  );

export const changeChatQueuePromptInStore = (
  chatId: string | undefined,
  id: string,
  status: QueuedChatPrompt["status"] | "deleted",
) =>
  void import("./chatQueueActions").then((m) =>
    m.changeQueuedChatPrompt(useWorkbenchStore, chatId, id, status),
  );
