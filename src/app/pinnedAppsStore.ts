import { create } from "zustand";

import {
  listPinnedApps,
  openPinnedApp,
  pinBrowserApp,
  reorderPinnedApps,
  unpinBrowserApp,
  updatePinnedApp,
  type PinAppInput,
  type PinnedAppView,
  type UpdatePinnedAppInput,
} from "../ports/nativePinnedAppsPort";
import { isTauriRuntime } from "../ports/nativeInvoke";
import { browserFaviconDataUrl } from "../features/browser/browserFavicon";
import { acpProjectionStoreFor } from "./acpProjectionRegistry";
import { useAgentArtifactFollowStore } from "./agentArtifactFollowStore";
import { agentChatFocus } from "./agentChatOwner";
import { useWorkbenchStore } from "./store";
import { ownerFromFocusedPage } from "./subagentPaneStore";
import {
  clearPaneOverlays,
  selectAgentPaneView,
} from "../shared/state/agentPaneViews";
import { loadNativeListen } from "../ports/nativeEvents";

export const MAX_SIDEBAR_PINNED_APPS = 32;

function clearThreadOwner<T extends object>(tab: T): T {
  if (!("ownerChatId" in tab)) return tab;
  const next = { ...(tab as T & { ownerChatId?: string }) };
  delete next.ownerChatId;
  return next;
}

function focusedArtifactOwner() {
  const focusedChatId = agentChatFocus();
  if (!focusedChatId) return null;
  const page = acpProjectionStoreFor(focusedChatId).getState().page;
  return ownerFromFocusedPage(page, page !== null);
}

const inFlightOpens = new Map<string, Promise<string | null>>();

export interface BrowserTabDragPayload {
  tabId: string;
  url?: string;
  title?: string;
}

interface PinnedAppsState {
  apps: PinnedAppView[];
  loadedProjectKey: string | null;
  loading: boolean;
  error: string | null;
  refresh: (projectId: string | null) => Promise<void>;
  pin: (
    input: PinAppInput,
    projectId: string | null,
  ) => Promise<PinnedAppView | null>;
  update: (
    input: UpdatePinnedAppInput,
    projectId: string | null,
  ) => Promise<PinnedAppView | null>;
  reorder: (orderedIds: string[], projectId: string | null) => Promise<void>;
  unpin: (appId: string, projectId: string | null) => Promise<void>;
  open: (appId: string) => Promise<string | null>;
  clearError: () => void;
}

let listenerInstalled = false;
let currentObservedProjectId: string | null = null;
let requestSequence = 0;

function isCurrentRequest(seq: number, projectId: string | null): boolean {
  return seq === requestSequence && projectId === currentObservedProjectId;
}

function ensureNativeListener() {
  if (listenerInstalled || !isTauriRuntime()) return;
  listenerInstalled = true;
  void loadNativeListen()
    .then((listen) =>
      listen<{ projectId?: string | null }>(
        "browser:pinned-apps-changed",
        ({ payload }) => {
          if (
            payload?.projectId == null ||
            payload.projectId === currentObservedProjectId
          ) {
            void usePinnedAppsStore
              .getState()
              .refresh(currentObservedProjectId);
          }
        },
      ),
    )
    .catch(() => {
      listenerInstalled = false;
    });
}

export const usePinnedAppsStore = create<PinnedAppsState>((set, get) => ({
  apps: [],
  loadedProjectKey: null,
  loading: false,
  error: null,
  clearError: () => set({ error: null }),
  refresh: async (projectId) => {
    currentObservedProjectId = projectId;
    const seq = ++requestSequence;
    ensureNativeListener();
    if (!isTauriRuntime()) {
      set({ loadedProjectKey: projectId ?? "__none__", loading: false });
      return;
    }
    set({ loading: true });
    try {
      const apps = await listPinnedApps(projectId);
      if (!isCurrentRequest(seq, projectId)) return;
      set({
        apps: apps.slice(0, MAX_SIDEBAR_PINNED_APPS),
        loadedProjectKey: projectId ?? "__none__",
        loading: false,
        error: null,
      });
    } catch (cause) {
      if (!isCurrentRequest(seq, projectId)) return;
      set({
        loading: false,
        error: String(cause).slice(0, 240),
      });
    }
  },
  pin: async (input, projectId) => {
    if (!isTauriRuntime()) {
      set({ error: "Pinning browser apps requires the desktop app." });
      return null;
    }
    try {
      const created = await pinBrowserApp(input);
      if (created.boundTabId) {
        useWorkbenchStore.setState((state) => ({
          tabs: state.tabs.map((tab) =>
            tab.id === created.boundTabId ? clearThreadOwner(tab) : tab,
          ),
        }));
      }
      await get().refresh(currentObservedProjectId ?? projectId);
      return created;
    } catch (cause) {
      set({ error: String(cause).slice(0, 240) });
      return null;
    }
  },
  update: async (input, projectId) => {
    if (!isTauriRuntime()) return null;
    try {
      const updated = await updatePinnedApp(input);
      await get().refresh(currentObservedProjectId ?? projectId);
      return updated;
    } catch (cause) {
      set({ error: String(cause).slice(0, 240) });
      return null;
    }
  },
  reorder: async (orderedIds, projectId) => {
    if (!isTauriRuntime()) return;
    const seq = ++requestSequence;
    try {
      const apps = await reorderPinnedApps(orderedIds, projectId);
      if (!isCurrentRequest(seq, projectId)) return;
      set({
        apps: apps.slice(0, MAX_SIDEBAR_PINNED_APPS),
        loading: false,
        error: null,
      });
    } catch (cause) {
      if (!isCurrentRequest(seq, projectId)) return;
      set({ loading: false, error: String(cause).slice(0, 240) });
    }
  },
  unpin: async (appId, projectId) => {
    if (!isTauriRuntime()) return;
    try {
      await unpinBrowserApp(appId);
      await get().refresh(currentObservedProjectId ?? projectId);
    } catch (cause) {
      set({ error: String(cause).slice(0, 240) });
    }
  },
  open: async (appId) => {
    if (!isTauriRuntime()) {
      set({ error: "Opening pinned browser apps requires the desktop app." });
      return null;
    }
    const pending = inFlightOpens.get(appId);
    if (pending) return pending;
    const task = (async () => {
      try {
        const wb = useWorkbenchStore.getState();
        await wb.flushActiveEditor();
        const result = await openPinnedApp(appId);
        const favicon =
          result.app.iconKind === "favicon"
            ? (browserFaviconDataUrl(result.app.iconValue) ?? undefined)
            : undefined;
        useWorkbenchStore.setState((state) => {
          const exists = state.tabs.some(
            (tab) =>
              tab.id === result.tabId &&
              (!result.created || tab.status !== "closed"),
          );
          const tabs = exists
            ? state.tabs.map((tab) =>
                tab.id === result.tabId
                  ? clearThreadOwner({
                      ...tab,
                      status: undefined,
                      title: tab.title || result.app.title,
                      browserUrl: tab.browserUrl ?? result.app.url,
                      favicon: favicon ?? tab.favicon,
                    })
                  : tab,
              )
            : [
                ...state.tabs.map((tab, index) =>
                  tab.id === result.tabId &&
                  tab.kind === "browser" &&
                  tab.status === "closed"
                    ? { ...tab, id: `${tab.id}-closed-${index}` }
                    : tab,
                ),
                {
                  id: result.tabId,
                  kind: "browser" as const,
                  title: result.app.title,
                  position: state.tabs.length,
                  pinned: false,
                  dirty: false,
                  browserUrl: result.app.url,
                  favicon,
                },
              ];
          return {
            tabs,
            activeTabId: result.tabId,
            userOpenedBrowserTabId: result.tabId,
            activeEditor: null,
          };
        });
        clearPaneOverlays();
        selectAgentPaneView(null, true);
        const owner = focusedArtifactOwner();
        if (owner) {
          useAgentArtifactFollowStore
            .getState()
            .pin(owner, { kind: "tab", tabId: result.tabId });
        }
        await get().refresh(currentObservedProjectId);
        return result.tabId;
      } catch (cause) {
        set({ error: String(cause).slice(0, 240) });
        return null;
      } finally {
        inFlightOpens.delete(appId);
      }
    })();
    inFlightOpens.set(appId, task);
    return task;
  },
}));
