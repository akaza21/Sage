import { useWorkbenchStore } from "../../../app/store";
import { diffCacheKey } from "../../../domain/diffIdentity";
import type { ResourceRef } from "../../../domain/workbench";
import type {
  ScopedWorkbenchStore,
  ScopedWorkbenchView,
} from "../../../app/storeTypes";

// <keys>
export type DiffWorkbenchKey =
  | "attachChatContext"
  | "captureChatOwnership"
  | "chatUiById"
  | "diffs"
  | "loadDiff"
  | "nativeTransitionEpoch"
  | "openDiff"
  | "openFile"
  | "project"
  | "projectGeneration"
  | "projectTransitioning"
  | "refreshRepository"
  | "repositories"
  | "setChatComposer";
// </keys>

export const useDiffWorkbench: ScopedWorkbenchStore<DiffWorkbenchKey> =
  useWorkbenchStore;

/** The diff feature's view of the workbench state. */
export type DiffWorkbenchView = ScopedWorkbenchView<DiffWorkbenchKey>;

/**
 * True while a diff line comment cannot be attached: no Chat owns the diff,
 * or that Chat is still sending its last prompt.
 */
export function useDiffCommentBusy(chatId: string | null): boolean {
  return useDiffWorkbench((state) =>
    chatId ? (state.chatUiById[chatId]?.sending ?? false) : true,
  );
}

/** The store's cached diff for one tab's resource, repository and source. */
export function useCachedTabDiff(
  repository: Parameters<typeof diffCacheKey>[0],
  resource: ResourceRef | null | undefined,
  diffRef: Parameters<typeof diffCacheKey>[2],
): DiffWorkbenchView["diffs"][string] | undefined {
  return useDiffWorkbench((state) =>
    resource
      ? state.diffs[diffCacheKey(repository, resource, diffRef)]
      : undefined,
  );
}
