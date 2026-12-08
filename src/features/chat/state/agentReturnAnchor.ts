import type { TabKind, WorkbenchTab } from "../../../domain/chat";
import { create } from "zustand";
import { pinAgentChatOwner } from "../../../shared/state/agentChatOwner";
import {
  dispatchActivateTab,
  dispatchCloseTab,
  dispatchOpenBrowser,
  readActiveTabId,
  readOpenProjectId,
  readWorkbenchTabs,
} from "../../../app/workbenchReads";
import {
  getAgentRightPaneController,
  getEditorReviewReturnBridge,
  markReturningToAgent,
  registerReturnToAgentHandler,
  switchWorkbenchWindowMode,
  type AgentChatReturnAnchor,
} from "../../../shared/state/workbenchWindowMode";

let returnAnchor: AgentChatReturnAnchor | null = null;

function agentChatMessageList(chatId: string): HTMLElement | null {
  if (typeof document === "undefined") return null;
  for (const pane of document.querySelectorAll<HTMLElement>(
    ".agent-chat-pane",
  )) {
    if (pane.dataset.chatId === chatId) {
      return pane.querySelector<HTMLElement>(".message-list");
    }
  }
  return null;
}

export function captureAgentChatReturnAnchor(
  projectId: string,
  chatId: string,
) {
  const list = agentChatMessageList(chatId);
  const scrollTop = list?.scrollTop ?? 0;
  const rightPane = getAgentRightPaneController()?.read() ?? {
    expanded: false,
    maximized: false,
  };
  returnAnchor = {
    projectId,
    chatId,
    scrollTop,
    pauseFollow: Boolean(
      list && list.scrollHeight - scrollTop - list.clientHeight > 64,
    ),
    agentArtifactExpanded: rightPane.expanded,
    agentArtifactMaximized: rightPane.maximized,
  };
}

export function enterEditorModeFromChat(projectId: string, chatId: string) {
  captureAgentChatReturnAnchor(projectId, chatId);
  switchWorkbenchWindowMode("editor");
}

export function takeAgentChatReturnAnchor(projectId: string | null) {
  const anchor = returnAnchor;
  returnAnchor = null;
  return anchor && anchor.projectId === projectId ? anchor : null;
}

function handleReturnToAgent(
  projectId: string | null,
  fallbackOpenAgent?: () => void,
): void {
  const anchor = takeAgentChatReturnAnchor(projectId);
  const bridge = getEditorReviewReturnBridge();
  const targetChatId = anchor?.chatId ?? bridge?.readChatId(projectId) ?? null;
  if (targetChatId) pinAgentChatOwner(targetChatId, targetChatId);
  bridge?.clear();
  if (targetChatId) {
    if (
      readWorkbenchTabs().some(
        (tab) => tab.id === targetChatId && tab.kind === "chat",
      )
    ) {
      void dispatchActivateTab(targetChatId);
    }
  }
  if (anchor) {
    markReturningToAgent();
    getAgentRightPaneController()?.restore({
      expanded: anchor.agentArtifactExpanded,
      maximized: anchor.agentArtifactMaximized,
    });
  }
  switchWorkbenchWindowMode("agent", fallbackOpenAgent);
  if (!anchor) return;
  const applyScroll = () => {
    const list = agentChatMessageList(anchor.chatId);
    if (!list) return;
    if (anchor.pauseFollow) {
      list.dispatchEvent(new Event("sage-chat-navigation"));
    }
    list.scrollTop = anchor.scrollTop;
  };
  queueMicrotask(applyScroll);
  if (typeof requestAnimationFrame === "function") {
    requestAnimationFrame(() => {
      applyScroll();
      requestAnimationFrame(applyScroll);
    });
  }
}

registerReturnToAgentHandler(handleReturnToAgent);

export const isEditorTabKind = (kind: TabKind) =>
  kind === "file" || kind === "diff" || kind === "settings";

export function closeActiveEditor(): void {
  const activeTabId = readActiveTabId();
  const tab = readWorkbenchTabs().find((item) => item.id === activeTabId);
  if (tab && isEditorTabKind(tab.kind)) dispatchCloseTab(tab.id);
}

export const useBrowserPaneError = create(() => ({
  error: null as { projectId: string; message: string } | null,
}));

export const browserTabCapacity = (tabs: readonly WorkbenchTab[]) =>
  tabs.filter((tab) => tab.kind === "browser" && tab.status !== "closed")
    .length < 64;

/** Opens a browser tab in the pane; a refusal shows in the pane status. */
export function openPaneBrowser(url?: string, ownerChatId?: string | null) {
  const projectId = readOpenProjectId();
  useBrowserPaneError.setState({ error: null });
  void dispatchOpenBrowser(url, ownerChatId).then((message) => {
    if (message && projectId)
      useBrowserPaneError.setState({ error: { projectId, message } });
  });
}
