import { useWorkbenchStore } from "../../../app/store";
import type { ScopedWorkbenchStore } from "../../../app/storeTypes";

// <keys>
export type QuickOpenWorkbenchKey =
  | "activeEditor"
  | "activeTabId"
  | "error"
  | "openFile"
  | "openFileLocation"
  | "nativeTransitionEpoch"
  | "openNewChatDraft"
  | "openSettings"
  | "project"
  | "repositories"
  | "setSidebarView"
  | "tabs"
  | "toggleSidebar";
// </keys>

export const useQuickOpenWorkbench: ScopedWorkbenchStore<QuickOpenWorkbenchKey> =
  useWorkbenchStore;
