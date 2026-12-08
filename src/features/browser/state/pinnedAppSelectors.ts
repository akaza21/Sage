import { useWorkbenchStore } from "../../../app/store";
import type { WorkbenchTab } from "../../../domain/chat";

export function detachBrowserTabFromThread(boundTabId: string): void {
  useWorkbenchStore.setState((state) => ({
    tabs: state.tabs.map((tab) => {
      if (tab.id !== boundTabId || !tab.ownerChatId) return tab;
      const next = { ...tab };
      delete next.ownerChatId;
      return next;
    }),
  }));
}

export function commitOpenedPinnedBrowserTab(input: {
  tabId: string;
  created: boolean;
  title: string;
  url: string;
  favicon?: string;
}): void {
  const clearOwner = (tab: WorkbenchTab): WorkbenchTab => {
    if (!tab.ownerChatId) return tab;
    const next = { ...tab };
    delete next.ownerChatId;
    return next;
  };
  useWorkbenchStore.setState((state) => {
    const exists = state.tabs.some(
      (tab) =>
        tab.id === input.tabId && (!input.created || tab.status !== "closed"),
    );
    const tabs = exists
      ? state.tabs.map((tab) =>
          tab.id === input.tabId
            ? clearOwner({
                ...tab,
                status: undefined,
                title: tab.title || input.title,
                browserUrl: tab.browserUrl ?? input.url,
                favicon: input.favicon ?? tab.favicon,
              })
            : tab,
        )
      : [
          ...state.tabs.map((tab, index) =>
            tab.id === input.tabId &&
            tab.kind === "browser" &&
            tab.status === "closed"
              ? { ...tab, id: `${tab.id}-closed-${index}` }
              : tab,
          ),
          {
            id: input.tabId,
            kind: "browser" as const,
            title: input.title,
            position: state.tabs.length,
            pinned: false,
            dirty: false,
            browserUrl: input.url,
            favicon: input.favicon,
          },
        ];
    return {
      tabs,
      activeTabId: input.tabId,
      userOpenedBrowserTabId: input.tabId,
      activeEditor: null,
    };
  });
}

export const loadBrowserElementChipsSlot = () =>
  import("../BrowserElementChipsSlot");
export const loadBrowserNewTab = () => import("../BrowserNewTab");
export const loadBrowserSurface = () => import("../BrowserSurface");
