import type { StoreApi } from "zustand";
import type { BrowserOperationProjection } from "../../../domain/browserOperation";
import { browserTabTitle } from "../../../domain/browserOperation";
import type {
  BrowserNavigation,
  BrowserPopupIntent,
} from "../../../ports/nativeBrowserPort";
import { recordBrowserAgentOperation } from "./browserAgentActivityStore";
import { matchesProjectIntent } from "../../project";
import type { WorkbenchState } from "../../../app/storeTypes";
import { reconcileNativeClosedBrowserTabs } from "./tabClosing";
import { loadNativeListen } from "../../../ports/nativeEvents";

export function subscribeNativeBrowserEvents(opts: {
  set: StoreApi<WorkbenchState>["setState"];
  get: StoreApi<WorkbenchState>["getState"];
  processPopup: (intent: BrowserPopupIntent) => Promise<void>;
  replayPopups: () => void;
  resolveOwnerChatId: (
    state: WorkbenchState,
    explicit?: string | null,
  ) => string | undefined;
  ownerMatchesFocus: (ownerChatId?: string) => boolean;
  withBrowserTab: (
    tabs: WorkbenchState["tabs"],
    id: string,
    title: string,
    url?: string,
    ownerChatId?: string,
  ) => WorkbenchState["tabs"];
}) {
  const { set, get } = opts;
  void loadNativeListen()
    .then(async (listen) => {
      const removers: Array<() => void> = [];
      let disposed = false;
      const dispose = () => {
        disposed = true;
        removers.forEach((r) => r());
        window.removeEventListener("pagehide", dispose);
      };
      window.addEventListener("pagehide", dispose, { once: true });
      try {
        const on = async <T>(ev: string, fn: (p: T) => void) => {
          const r = await listen<T>(ev, (e) => fn(e.payload));
          if (disposed) r();
          else removers.push(r);
        };
        await on<BrowserPopupIntent>(
          "browser:popup-request",
          (p) => void opts.processPopup(p),
        );
        opts.replayPopups();
        await on<BrowserOperationProjection>(
          "browser:agent-operation",
          recordBrowserAgentOperation,
        );
        await on<string>("browser:tab-closed", (id) =>
          reconcileNativeClosedBrowserTabs(set, get, [id]),
        );
        await on<BrowserNavigation>("browser:navigation", (st) => {
          const s = get();
          s.updateBrowserTabFavicon(st.tabId, st.favicon, st.revision);
          if (!st.loading && !st.error && st.url)
            s.updateBrowserTabTitle(st.tabId, st.url, st.title, st.revision);
        });
        await on<{
          projectId: string;
          chatId?: string;
          tabId: string;
          url: string;
        }>("browser:agent-opened", ({ projectId, chatId, tabId, url }) => {
          const s = get();
          const gen = s.projectGeneration;
          if (
            !matchesProjectIntent(s, gen, projectId) ||
            s.tabs.some((t) => t.id === tabId)
          )
            return;
          const ownerChatId = opts.resolveOwnerChatId(s, chatId);
          const focused = opts.ownerMatchesFocus(ownerChatId);
          let flush: Promise<void> | null = null;
          if (focused) {
            try {
              flush = s.flushActiveEditor();
            } catch (e) {
              flush = Promise.reject(e);
            }
          }
          set((st) => ({
            tabs: opts.withBrowserTab(
              st.tabs,
              tabId,
              browserTabTitle(url) ?? "New tab",
              url,
              ownerChatId,
            ),
            ...(focused ? { activeTabId: tabId } : {}),
            error: null,
          }));
          flush?.then(
            () => {
              const now = get();
              if (
                matchesProjectIntent(now, gen, projectId) &&
                now.activeTabId === tabId
              )
                set({ activeEditor: null });
            },
            () => set({ error: "Could not save the editor. Try again." }),
          );
        });
      } catch {
        dispose();
      }
    })
    .catch(() => undefined);
}
