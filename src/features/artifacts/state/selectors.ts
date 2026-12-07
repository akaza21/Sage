import { useWorkbenchStore } from "../../../app/store";
import type { ScopedWorkbenchStore } from "../../../app/storeTypes";

// <keys>
export type ArtifactsWorkbenchKey =
  | "activateTab"
  | "attachChatContext"
  | "captureChatOwnership"
  | "chatUiById"
  | "detachChatContext"
  | "nativeTransitionEpoch"
  | "openFile"
  | "openFileLocation"
  | "project"
  | "setChatComposer";
// </keys>

export const useArtifactsWorkbench: ScopedWorkbenchStore<ArtifactsWorkbenchKey> =
  useWorkbenchStore;
