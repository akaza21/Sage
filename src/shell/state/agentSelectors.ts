import { useWorkbenchStore } from "../../app/store";
import { callAction, readField } from "../../app/workbenchReads";
import { chatDisplayTitle } from "../../domain/chatTitle";

export const dispatchCreateChat = /*#__PURE__*/ callAction("createChat");

const BROWSER_TAB_LIMIT_MESSAGE =
  "Browser tab limit reached. Close a browser tab to open another.";
const MAX_OPEN_BROWSER_TABS = 64;

export const useAgentCenterIsDraft = () =>
  useWorkbenchStore((state) => state.agentCenter === "draft");

export const useNewChatDraftLoadFailed = () =>
  useWorkbenchStore((state) => state.newChatDraftOpenOutcome === "failed");

export const useUserOpenedBrowserTabId = /*#__PURE__*/ readField(
  "userOpenedBrowserTabId",
);

export const useBrowserPaneStatusMessage = (
  error: { projectId: string; message: string } | null,
) =>
  useWorkbenchStore((state) => {
    if (!state.project || state.projectTransitioning) return null;
    const openBrowserCount = state.tabs.filter(
      (tab) => tab.kind === "browser" && tab.status !== "closed",
    ).length;
    if (openBrowserCount >= MAX_OPEN_BROWSER_TABS)
      return BROWSER_TAB_LIMIT_MESSAGE;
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

export function ensureDelegatedSubthreadTab(
  projectId: string,
  childChatId: string,
  entry: { title: string; status: string; updatedAt: number } | undefined,
): void {
  const wb = useWorkbenchStore.getState();
  if (
    wb.tabs.some((tab) => tab.id === childChatId) ||
    wb.project?.id !== projectId
  )
    return;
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
  return {
    tabs: useWorkbenchStore((s) => s.tabs),
    activeTabId: useWorkbenchStore((s) => s.activeTabId),
    project: useWorkbenchStore((s) => s.project),
    projectGeneration: useWorkbenchStore((s) => s.projectGeneration),
    nativeTransitionEpoch: useWorkbenchStore((s) => s.nativeTransitionEpoch),
    projectTransitioning: useWorkbenchStore((s) => s.projectTransitioning),
  };
}

export const useSelectedRepositoryBranch = () =>
  useWorkbenchStore((state) => state.selectedRepositoryStatus?.branch);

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

export const dispatchRestoreChat = /*#__PURE__*/ callAction("restoreChat");
