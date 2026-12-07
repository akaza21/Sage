export interface BrowserSlice {
  userOpenedBrowserTabId: string | null;
  openBrowser: (
    url?: string,
    ownerChatId?: string | null,
  ) => Promise<void | string>;
  updateBrowserTabTitle: (
    tabId: string,
    url: string,
    documentTitle: string | null | undefined,
    revision: string,
  ) => void;
  updateBrowserTabFavicon: (
    tabId: string,
    dataUrl: string | null | undefined,
    revision: string,
  ) => void;
}
