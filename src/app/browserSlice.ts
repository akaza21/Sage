import type { StateCreator } from "zustand";

import { browserTabTitle } from "../domain/browserTabTitle";
import { isShortId } from "../domain/guards";

import type { BrowserOperationProjection } from "../domain/browserOperation";
import { browserFaviconDataUrl } from "../features/browser/browserFavicon";
import {
  browserPopupAbandon,
  browserPopupPending,
  closeBrowser,
  openBrowser,
  type BrowserNavigation,
  type BrowserPopupIntent,
} from "../ports/nativeBrowserPort";
import { isTauriRuntime } from "../ports/nativeInvoke";
import { agentChatFocus } from "./agentChatOwner";
import {
  clearBrowserAgentPresence,
  recordBrowserAgentOperation,
} from "./browserAgentActivityStore";
import { matchesProjectIntent } from "./projectIntent";
import type { WorkbenchState } from "./store";
import {
  BROWSER_CLOSE_ERROR,
  consumeBrowserAlreadyClosed,
  forgetTabStores,
  isBrowserCloseInFlight,
  reconcileNativeClosedBrowserTabs,
} from "./tabClosing";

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

function resolveOwnerChatId(
  state: WorkbenchState,
  explicit?: string | null,
): string | undefined {
  const active = state.tabs.find((tab) => tab.id === state.activeTabId);
  const id =
    explicit ||
    agentChatFocus() ||
    (active?.kind === "chat" ? active.id : active?.ownerChatId);
  return isShortId(id) ? id : undefined;
}

const ownerMatchesFocus = (ownerChatId?: string) => {
  const focused = agentChatFocus();
  return !focused || !ownerChatId || ownerChatId === focused;
};

export const createBrowserSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  BrowserSlice
> = (set, get, store) => {
  const titleRevisions = new Map<string, bigint>();
  const faviconRevisions = new Map<string, bigint>();
  const nativeRuntime = isTauriRuntime();
  const processingPopups = new Set<number>();
  const replayAfterProcessing = new Set<number>();
  const finishedPopups = new Set<number>();
  async function processPopup(intent: BrowserPopupIntent) {
    if (
      !Number.isSafeInteger(intent.id) ||
      intent.id < 1 ||
      typeof intent.openerTabId !== "string" ||
      intent.openerTabId.length > 64 ||
      finishedPopups.has(intent.id)
    )
      return;
    if (processingPopups.has(intent.id)) {
      replayAfterProcessing.add(intent.id);
      return;
    }
    processingPopups.add(intent.id);
    try {
      const { adoptPopup } = await import("./browserPopupNative");
      if (!(await adoptPopup(set, get, intent))) return;
      finishedPopups.add(intent.id);
      if (finishedPopups.size > 32) {
        const first = finishedPopups.values().next().value;
        if (first !== undefined) finishedPopups.delete(first);
      }
    } catch {
      if (typeof intent.nativeTabId === "string")
        await browserPopupAbandon(
          intent.id,
          intent.openerTabId,
          intent.nativeTabId,
        ).catch(() => undefined);
      set({ error: "Could not open the browser popup. Try again." });
    } finally {
      processingPopups.delete(intent.id);
      if (replayAfterProcessing.delete(intent.id)) replayPopups();
    }
  }
  function replayPopups() {
    void browserPopupPending()
      .then((pending) => {
        for (const intent of pending) void processPopup(intent);
      })
      .catch(() =>
        set({ error: "Could not restore browser popups. Try again." }),
      );
  }
  const clearBrowserTabTracking = (tabId: string) => {
    titleRevisions.delete(tabId);
    faviconRevisions.delete(tabId);
    clearBrowserAgentPresence(tabId);
    forgetTabStores(tabId);
  };
  const withBrowserTab = (
    tabs: WorkbenchState["tabs"],
    id: string,
    title: string,
    url?: string,
    ownerChatId?: string,
  ): WorkbenchState["tabs"] => [
    ...tabs.map((tab, index) =>
      tab.id === id && tab.kind === "browser" && tab.status === "closed"
        ? { ...tab, id: `${tab.id}-closed-${index}` }
        : tab,
    ),
    {
      id,
      kind: "browser",
      title,
      position: tabs.length,
      pinned: false,
      dirty: false,
      browserUrl: url && url.length <= 2048 ? url : undefined,
      ...(ownerChatId ? { ownerChatId } : {}),
    },
  ];
  if (nativeRuntime) {
    void import("@tauri-apps/api/event")
      .then(async ({ listen }) => {
        const removers: Array<() => void> = [];
        let disposed = false;
        const dispose = () => {
          disposed = true;
          for (const remove of removers) remove();
          window.removeEventListener("pagehide", dispose);
        };
        const keep = (remove: () => void) => {
          if (disposed) remove();
          else removers.push(remove);
        };
        window.addEventListener("pagehide", dispose, { once: true });
        try {
          const on = async <T>(ev: string, fn: (payload: T) => void) =>
            keep(await listen<T>(ev, (e) => fn(e.payload)));
          await on<BrowserPopupIntent>("browser:popup-request", (payload) => {
            void processPopup(payload);
          });
          replayPopups();
          await on<BrowserOperationProjection>(
            "browser:agent-operation",
            recordBrowserAgentOperation,
          );
          await on<string>("browser:tab-closed", (tabId) => {
            reconcileNativeClosedBrowserTabs(set, get, [tabId]);
          });
          await on<BrowserNavigation>("browser:navigation", (status) => {
            const s = get();
            s.updateBrowserTabFavicon(
              status.tabId,
              status.favicon,
              status.revision,
            );
            if (!status.loading && !status.error && status.url)
              s.updateBrowserTabTitle(
                status.tabId,
                status.url,
                status.title,
                status.revision,
              );
          });
          await on<{
            projectId: string;
            chatId?: string;
            tabId: string;
            url: string;
          }>("browser:agent-opened", ({ projectId, chatId, tabId, url }) => {
            const s = get();
            const generation = s.projectGeneration;
            if (!matchesProjectIntent(s, generation, projectId)) return;
            if (s.tabs.some((tab) => tab.id === tabId)) return;
            const ownerChatId = resolveOwnerChatId(s, chatId);
            const matchesFocused = ownerMatchesFocus(ownerChatId);
            let flush: Promise<void> | null = null;
            if (matchesFocused) {
              try {
                flush = s.flushActiveEditor();
              } catch (error) {
                flush = Promise.reject(error);
              }
            }
            const title = browserTabTitle(url) ?? "New tab";
            set((state) => ({
              tabs: withBrowserTab(state.tabs, tabId, title, url, ownerChatId),
              ...(matchesFocused ? { activeTabId: tabId } : {}),
              error: null,
            }));
            if (flush) {
              void flush
                .then(() => {
                  const now = get();
                  if (
                    matchesProjectIntent(now, generation, projectId) &&
                    now.activeTabId === tabId
                  )
                    set({ activeEditor: null });
                })
                .catch(() =>
                  set({ error: "Could not save the editor. Try again." }),
                );
            }
          });
        } catch {
          dispose();
        }
      })
      .catch(() => undefined);
  }
  store.subscribe((state, previous) => {
    if (
      nativeRuntime &&
      state.project &&
      !state.projectTransitioning &&
      (previous.project?.id !== state.project.id ||
        previous.projectTransitioning)
    )
      replayPopups();
    if (state.tabs === previous.tabs) return;
    const remaining = new Set(
      state.tabs.filter((tab) => tab.kind === "browser").map((tab) => tab.id),
    );
    for (const tab of previous.tabs) {
      if (tab.kind === "browser" && !remaining.has(tab.id)) {
        if (
          tab.status === "closed" ||
          consumeBrowserAlreadyClosed(tab.id) ||
          isBrowserCloseInFlight(tab.id)
        ) {
          clearBrowserTabTracking(tab.id);
          continue;
        }
        void closeBrowser(tab.id)
          .then(() => clearBrowserTabTracking(tab.id))
          .catch(() => {
            set((current) => ({
              tabs: current.tabs.some((item) => item.id === tab.id)
                ? current.tabs
                : [...current.tabs, tab],
              error: BROWSER_CLOSE_ERROR,
            }));
          });
      }
    }
  });
  const advanceRevision = (
    revisions: Map<string, bigint>,
    tabId: string,
    revision: string,
  ) => {
    if (!/^(0|[1-9]\d{0,19})$/.test(revision)) return false;
    const incoming = BigInt(revision);
    if (
      incoming <= (revisions.get(tabId) ?? -1n) ||
      !get().tabs.some((tab) => tab.id === tabId && tab.kind === "browser")
    )
      return false;
    revisions.set(tabId, incoming);
    return true;
  };
  return {
    userOpenedBrowserTabId: null,
    updateBrowserTabFavicon: (tabId, dataUrl, revision) => {
      if (!advanceRevision(faviconRevisions, tabId, revision)) return;
      const favicon = browserFaviconDataUrl(dataUrl) ?? undefined;
      set((state) => ({
        tabs: state.tabs.map((tab) =>
          tab.id === tabId && tab.kind === "browser" && tab.favicon !== favicon
            ? { ...tab, favicon }
            : tab,
        ),
      }));
    },
    updateBrowserTabTitle: (tabId, url, documentTitle, revision) => {
      if (!advanceRevision(titleRevisions, tabId, revision)) return;
      const title = browserTabTitle(url, documentTitle);
      if (!title) return;
      const browserUrl = url.length <= 2048 ? url : undefined;
      set((state) => ({
        tabs: state.tabs.map((tab) =>
          tab.id === tabId &&
          tab.kind === "browser" &&
          (tab.title !== title || (browserUrl && tab.browserUrl !== browserUrl))
            ? { ...tab, title, browserUrl: browserUrl ?? tab.browserUrl }
            : tab,
        ),
      }));
    },
    openBrowser: async (url, explicitOwnerChatId) => {
      const projectId = get().project?.id;
      if (!projectId || get().projectTransitioning) return;
      if (!isTauriRuntime()) return "Requires the desktop app.";
      const generation = get().projectGeneration;
      const ownerChatId = resolveOwnerChatId(get(), explicitOwnerChatId);
      try {
        await get().flushActiveEditor();
        if (!matchesProjectIntent(get(), generation, projectId)) return;
        const id = await openBrowser(url);
        if (!matchesProjectIntent(get(), generation, projectId)) {
          await closeBrowser(id);
          return;
        }
        const matchesFocused = ownerMatchesFocus(ownerChatId);
        set((state) => ({
          tabs: withBrowserTab(
            state.tabs,
            id,
            url ? (browserTabTitle(url) ?? "New tab") : "New tab",
            url,
            ownerChatId,
          ),
          ...(matchesFocused
            ? {
                activeTabId: id,
                userOpenedBrowserTabId: id,
                activeEditor: null,
              }
            : {}),
        }));
      } catch {
        if (matchesProjectIntent(get(), generation, projectId))
          return "Could not open the browser tab. Try again.";
      }
    },
  };
};
