import { useWorkbenchStore } from "../../app/store";
import type { WorkbenchState } from "../../app/storeTypes";
import {
  dispatchSetSidebarView,
  readOpenProjectId,
  readProjectTransitioning,
  readWorkbenchNavigationSnapshot,
  setWorkbenchSidebarOpen,
} from "../../app/workbenchReads";
import { sameResource } from "../../domain/resourceIdentity";
import {
  enterEditorModeFromChat,
  enterEditorReviewSession,
  findReviewFile,
  openReviewFileDiff,
  reviewFilesForScope,
  type EditorReviewSession,
  type EnterEditorReviewSessionPayload,
} from "../../features/chat";

type ChatUiState = WorkbenchState["chatUiById"][string] | undefined;

export function useChatTabTitle(chatId: string | null): string | null {
  return useWorkbenchStore((state) =>
    chatId
      ? (state.tabs.find(
          (candidate) => candidate.id === chatId && candidate.kind === "chat",
        )?.title ?? null)
      : null,
  );
}

export function useChatUiState(chatId: string | null): ChatUiState {
  return useWorkbenchStore((state) =>
    chatId ? state.chatUiById[chatId] : undefined,
  );
}

export function useChatAttachedContextCount(chatId: string | null): number {
  return useWorkbenchStore((state) =>
    chatId ? (state.chatUiById[chatId]?.attachedContext?.length ?? 0) : 0,
  );
}

export async function openReviewInEditor(
  payload: EnterEditorReviewSessionPayload,
): Promise<EditorReviewSession | null> {
  const session = enterEditorReviewSession(payload);
  if (!session) return null;
  if (
    readOpenProjectId() === session.projectId &&
    !readProjectTransitioning()
  ) {
    dispatchSetSidebarView("sourceControl");
    if (!readWorkbenchNavigationSnapshot().sidebarOpen)
      setWorkbenchSidebarOpen(true);
    const scoped = reviewFilesForScope(session, session.scope);
    const all = session.chatFiles ?? session.files;
    const ar = payload.activeResource;
    const target =
      (ar
        ? (findReviewFile(session, ar) ??
          payload.files.find((f) => sameResource(f.resource, ar)) ?? {
            resource: ar,
          })
        : undefined) ??
      (session.activePath
        ? (scoped.find((f) => f.resource.relativePath === session.activePath) ??
          all.find((f) => f.resource.relativePath === session.activePath))
        : undefined) ??
      scoped[0] ??
      all[0];
    if (target) await openReviewFileDiff(target);
  }
  enterEditorModeFromChat(session.projectId, session.chatId);
  return session;
}
