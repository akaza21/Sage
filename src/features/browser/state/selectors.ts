import { useWorkbenchStore } from "../../../app/store";
import type { StoreApi } from "zustand";
import type {
  ScopedWorkbenchStore,
  ScopedWorkbenchView,
  WorkbenchState,
} from "../../../app/storeTypes";

// <keys>
export type BrowserWorkbenchKey =
  | "activateTab"
  | "activeTabId"
  | "attachChatContext"
  | "browserClearNotice"
  | "captureChatOwnership"
  | "chatUiById"
  | "closeTab"
  | "error"
  | "flushActiveEditor"
  | "openBrowser"
  | "project"
  | "projectGeneration"
  | "projectTransitioning"
  | "tabs";
// </keys>

export const useBrowserWorkbench: ScopedWorkbenchStore<BrowserWorkbenchKey> =
  useWorkbenchStore;

/** The browser feature's view of the workbench state. */
export type BrowserWorkbenchView = ScopedWorkbenchView<BrowserWorkbenchKey>;

/**
 * Whole-store seam for cross-slice transitions that commit an authoritative
 * projection (chat/project transition contexts, editor bridges, queue
 * persistence). Everything else reads and writes through the scoped hook.
 */
export const browserTransitionStore: StoreApi<WorkbenchState> =
  useWorkbenchStore;

/** A Chat's composer context draft, or an empty list before it has one. */
export function selectChatAttachedContext(
  state: Pick<BrowserWorkbenchView, "chatUiById">,
  chatId: string,
) {
  return state.chatUiById[chatId]?.attachedContext ?? [];
}

/** Up to `limit` open (not closed) browser tabs, in strip order. */
export function selectOpenBrowserTabs(
  state: Pick<BrowserWorkbenchView, "tabs">,
  limit: number,
) {
  return state.tabs
    .filter((tab) => tab.kind === "browser" && tab.status !== "closed")
    .slice(0, limit);
}

/**
 * True once the open project or its generation moved away from a captured
 * launch, or while a transition is committing.
 */
export function projectLaunchStale(
  state: Pick<
    BrowserWorkbenchView,
    "project" | "projectGeneration" | "projectTransitioning"
  >,
  projectId: string,
  generation: number,
): boolean {
  return (
    state.project?.id !== projectId ||
    state.projectGeneration !== generation ||
    state.projectTransitioning
  );
}
