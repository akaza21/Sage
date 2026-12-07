import { useWorkbenchStore } from "../../../app/store";
import type { ScopedWorkbenchStore } from "../../../app/storeTypes";

// <keys>
export type ChatSearchWorkbenchKey =
  | "archivedChats"
  | "nativeTransitionEpoch"
  | "openNewChatDraft"
  | "project"
  | "projectGeneration"
  | "projectTransitioning"
  | "projects"
  | "tabs"
  | "unscopedChats";
// </keys>

export const useChatSearchWorkbench: ScopedWorkbenchStore<ChatSearchWorkbenchKey> =
  useWorkbenchStore;
