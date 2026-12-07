import { useWorkbenchStore } from "../../../app/store";
import type { StoreApi } from "zustand";
import type { ArchivedChatSummary } from "../../../domain/chat";
import type { ProjectListItem } from "../../../domain/workbench";
import type {
  ScopedWorkbenchStore,
  WorkbenchState,
} from "../../../app/storeTypes";

// <keys>
export type SettingsWorkbenchKey =
  | "archivedChats"
  | "browserClearNotice"
  | "error"
  | "project"
  | "restoreChat"
  | "selectHarness"
  | "selectModel"
  | "unscopedChats";
// </keys>

export const useSettingsWorkbench: ScopedWorkbenchStore<SettingsWorkbenchKey> =
  useWorkbenchStore;

/**
 * Whole-store seam for cross-slice transitions that commit an authoritative
 * projection (chat/project transition contexts, editor bridges, queue
 * persistence). Everything else reads and writes through the scoped hook.
 */
export const settingsTransitionStore: StoreApi<WorkbenchState> =
  useWorkbenchStore;

/** The archive list's scope for chats that belong to no project. */
export const PRIVATE_ARCHIVE_SCOPE = "scope:private";

interface ArchiveSources {
  openProjectId: string | undefined;
  projects: readonly ProjectListItem[];
  unscopedChats: readonly ProjectListItem[];
  archived: readonly ArchivedChatSummary[];
}

/**
 * One scope's archived chats, each tagged with its owning project. The open
 * project lists its live archive; other projects and the private folders list
 * their rail snapshots, private folders capped at 64 chats.
 */
export function archivedChatsInScope(
  scope: string | undefined,
  sources: ArchiveSources,
) {
  const listFor = (
    ownerId: string | undefined,
    list: readonly ArchivedChatSummary[] | undefined,
  ) =>
    (ownerId === sources.openProjectId ? sources.archived : (list ?? [])).map(
      (chat) => ({ ...chat, projectId: ownerId }),
    );
  return scope === PRIVATE_ARCHIVE_SCOPE
    ? sources.unscopedChats
        .flatMap((group) => listFor(group.id, group.railArchived))
        .slice(0, 64)
    : listFor(
        scope,
        sources.projects.find((item) => item.id === scope)?.railArchived,
      );
}
