import {
  dispatchActivateChat,
  dispatchOpenRailChat,
  dispatchRestoreChat,
  readArchivedChats,
  readOpenProject,
  readProjectList,
  readUnscopedChats,
  readWorkbenchTabs,
} from "../../../app/workbenchReads";
import type { ArchivedChatSummary, WorkbenchTab } from "../../../domain/chat";
import type { ProjectListItem, ProjectSummary } from "../../../domain/project";

export interface ChatPlacement {
  attached: boolean;
  archived: boolean;
}

export function chatPlacement(
  state: {
    project: ProjectSummary | null;
    tabs: ReadonlyArray<WorkbenchTab>;
    archivedChats: ReadonlyArray<ArchivedChatSummary>;
    projects: ReadonlyArray<ProjectListItem>;
    unscopedChats?: ReadonlyArray<ProjectListItem>;
  },
  projectId: string,
  chatId: string,
): ChatPlacement {
  if (state.project?.id === projectId) {
    return {
      attached: state.tabs.some(
        (tab) => tab.kind === "chat" && tab.id === chatId,
      ),
      archived: state.archivedChats.some((chat) => chat.id === chatId),
    };
  }
  const folder =
    state.projects.find((item) => item.id === projectId) ??
    state.unscopedChats?.find((item) => item.id === projectId);
  return {
    attached: Boolean(folder?.railChats?.some((chat) => chat.id === chatId)),
    archived: Boolean(folder?.railArchived?.some((chat) => chat.id === chatId)),
  };
}

export async function openChat(
  projectId: string,
  chatId: string,
  { attached, revealRestored }: { attached: boolean; revealRestored: boolean },
) {
  if (!attached) {
    const restored = await dispatchRestoreChat(chatId, projectId);
    if (!restored || !revealRestored) return;
    if (readOpenProject()?.id === projectId) return;
  }
  if (projectId === readOpenProject()?.id) {
    await dispatchActivateChat(chatId);
  } else {
    await dispatchOpenRailChat(projectId, chatId);
  }
}

/**
 * Rails list a bounded set of attached chats, so only a chat known to be closed
 * or archived is restored.
 */
export async function openNotifiedChat(projectId: string, chatId: string) {
  const { archived } = chatPlacement(
    {
      project: readOpenProject(),
      tabs: readWorkbenchTabs(),
      archivedChats: readArchivedChats(),
      projects: readProjectList(),
      unscopedChats: readUnscopedChats(),
    },
    projectId,
    chatId,
  );
  await openChat(projectId, chatId, {
    attached: !archived,
    revealRestored: true,
  });
}
