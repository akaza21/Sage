import { useWorkbenchStore } from "../../../app/store";
import type { ArchivedChatSummary } from "../../../domain/chat";
import type { ProjectListItem } from "../../../domain/project";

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

export function dispatchRestoreArchivedChat(
  chatId: string,
  ownerId: string,
): Promise<boolean> {
  return useWorkbenchStore.getState().restoreChat(chatId, ownerId);
}

export function runSettingsStaleChatCleanup(
  cleanUp: (
    store: typeof useWorkbenchStore,
    command: "delete_archived_chats" | "remove_project" | "delete_stale_chats",
    target: { cutoff: number },
  ) => Promise<{ committed: boolean; stopped: string | null }>,
  cutoff: number,
): Promise<{ committed: boolean; stopped: string | null }> {
  return cleanUp(useWorkbenchStore, "delete_stale_chats", { cutoff });
}
