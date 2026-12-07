import { useWorkbenchStore } from "../../../app/store";
import type { ScopedWorkbenchStore } from "../../../app/storeTypes";

// <keys>
export type OutlineWorkbenchKey =
  "activeEditor" | "activeTabId" | "openFileLocation" | "tabs";
// </keys>

export const useOutlineWorkbench: ScopedWorkbenchStore<OutlineWorkbenchKey> =
  useWorkbenchStore;
