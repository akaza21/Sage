import { useWorkbenchStore } from "../../app/store";
import { callAction, readField } from "../../app/workbenchReads";
import type { WorkbenchTab } from "../../domain/chat";
import { loadChatArchiveStateActions } from "../../features/chat";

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

export const useRailChatArchived = (
  projectId: string | null,
  chatId: string | null,
) =>
  useWorkbenchStore((state) => {
    if (!projectId || !chatId) return true;
    if (state.project?.id === projectId)
      return state.archivedChats.some((chat) => chat.id === chatId);
    const folder =
      state.projects.find((item) => item.id === projectId) ??
      state.unscopedChats.find((item) => item.id === projectId);
    return Boolean(folder?.railArchived?.some((chat) => chat.id === chatId));
  });

export const setWorkbenchTabs = (tabs: WorkbenchTab[]) =>
  useWorkbenchStore.setState({ tabs });

export const useDismissChatRowError = /*#__PURE__*/ readField(
  "dismissChatRowError",
);
export const dispatchDeleteChat = /*#__PURE__*/ callAction("deleteChat");
export const dispatchArchiveChat = /*#__PURE__*/ callAction("archiveChat");
export const dispatchRenameChat = /*#__PURE__*/ callAction("renameChat");
export const dispatchPinChat = /*#__PURE__*/ callAction("pinChat");
export const dispatchMoveChat = /*#__PURE__*/ callAction("moveChat");
export const useCheckoutLocalBranch = /*#__PURE__*/ readField(
  "checkoutLocalBranch",
);
export const useCreateLocalBranch =
  /*#__PURE__*/ readField("createLocalBranch");
export const useRenameLocalBranch =
  /*#__PURE__*/ readField("renameLocalBranch");
export const useDeleteLocalBranch =
  /*#__PURE__*/ readField("deleteLocalBranch");
export const useRepositoryCheckoutError = /*#__PURE__*/ readField(
  "repositoryCheckoutError",
);
export { useRepositoryControlsBusy } from "../../app/workbenchReads";

export async function dispatchCleanUpProjectData(
  command: "remove_project" | "delete_archived_chats",
  projectId: string,
) {
  const actions = await loadChatArchiveStateActions();
  return actions.cleanUpProjectData(useWorkbenchStore, command, projectId);
}
