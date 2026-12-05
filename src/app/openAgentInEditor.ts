import { acpProjectionStoreFor } from "./acpProjectionRegistry";
import {
  enterEditorReviewSession,
  findReviewFile,
  openReviewFileDiff,
  reviewFilesForScope,
  useEditorReviewScopeStore,
  type EditorChatPopoverMode,
  type EditorReviewFile,
  type EditorReviewSession,
} from "./editorReviewScopeStore";
import { useWorkbenchStore } from "./store";
import type { AgentDiffRef } from "../domain/agentDiff";
import { sameResource } from "../domain/resourceIdentity";
import type { ResourceRef } from "../domain/workbench";
import {
  latestCurrentSessionTurn,
  projectChanges,
  toEditorReviewFile,
  type OpenReviewInEditorPayload,
} from "../features/diff/agentChanges";
import { enterEditorModeFromChat } from "../shared/state/agentReturnAnchor";
import { isAgentArtifactTabKind } from "../shared/state/workbenchWindowMode";

export type OpenAgentInEditorOwner = {
  projectId: string;
  chatId: string;
  sessionId: string | null;
};

export type OpenAgentInEditorRequest =
  | { kind: "changes"; payload: OpenReviewInEditorPayload }
  | {
      kind: "artifact";
      owner: OpenAgentInEditorOwner;
      tabId?: string;
      target?: "file" | "diff" | "workingTreeDiff";
      resource?: ResourceRef;
      diffRef?: AgentDiffRef;
      lineNumber?: number | null;
    }
  | {
      kind: "folder";
      owner: OpenAgentInEditorOwner;
      resource: ResourceRef;
    };

function resolvePopoverMode(
  chatId: string,
  preferExpanded: boolean,
): EditorChatPopoverMode {
  const s = useEditorReviewScopeStore.getState();
  return s.session?.chatId === chatId && s.session.popoverMode === "docked"
    ? "docked"
    : preferExpanded
      ? s.lastExpandedPopoverMode
      : "pill";
}

function projectChatReviewFiles(chatId: string): {
  turnId: string | null;
  turnFiles: readonly EditorReviewFile[];
  chatFiles: readonly EditorReviewFile[];
} {
  const page = acpProjectionStoreFor(chatId).getState().page;
  const repos = useWorkbenchStore.getState().repositories;
  return {
    turnId: latestCurrentSessionTurn(page)?.id ?? null,
    turnFiles: projectChanges("thisTurn", page, repos).entries.map(
      toEditorReviewFile,
    ),
    chatFiles: projectChanges("thisChat", page, repos).entries.map(
      toEditorReviewFile,
    ),
  };
}

export async function openAgentInEditor(
  request: OpenAgentInEditorRequest,
): Promise<EditorReviewSession | null> {
  const get = useWorkbenchStore.getState;
  const store = get();
  const projectId =
    request.kind === "changes"
      ? request.payload.projectId
      : request.owner.projectId;
  const chatId =
    request.kind === "changes" ? request.payload.chatId : request.owner.chatId;
  if (
    !projectId.trim() ||
    !chatId.trim() ||
    store.projectTransitioning ||
    store.project?.id !== projectId
  )
    return null;
  const gen = store.projectGeneration;
  const stillCurrent = () => {
    const c = get();
    return (
      !c.projectTransitioning &&
      c.projectGeneration === gen &&
      c.project?.id === projectId
    );
  };
  const showSide = (sidebarView: "sourceControl" | "explorer") =>
    useWorkbenchStore.setState({ sidebarOpen: true, sidebarView });

  if (request.kind === "changes") {
    const p = request.payload;
    const session = enterEditorReviewSession({
      ...p,
      origin: "changes",
      popoverMode: resolvePopoverMode(chatId, true),
    });
    if (!session) return null;
    showSide("sourceControl");
    const scoped = reviewFilesForScope(session, session.scope);
    const all = session.chatFiles ?? session.files;
    const ar = p.activeResource;
    const byPath = (list: readonly EditorReviewFile[]) =>
      list.find((f) => f.resource.relativePath === session.activePath);
    const target =
      (ar
        ? (findReviewFile(session, ar) ??
          p.files.find((f) => sameResource(f.resource, ar)) ?? { resource: ar })
        : undefined) ??
      (session.activePath ? (byPath(scoped) ?? byPath(all)) : undefined) ??
      scoped[0] ??
      all[0];
    if (target) await openReviewFileDiff(target);
    if (!stillCurrent()) return null;
    enterEditorModeFromChat(projectId, chatId);
    return session;
  }

  const { turnId, turnFiles, chatFiles } = projectChatReviewFiles(chatId);
  const scope = turnFiles.length
    ? "thisTurn"
    : chatFiles.length
      ? "thisChat"
      : "allGit";
  const commit = (
    origin: "folder" | "artifact",
    activeResource: ResourceRef | null,
    preferExpanded: boolean,
  ) => {
    const session = enterEditorReviewSession({
      projectId,
      chatId,
      sessionId: request.owner.sessionId,
      turnId,
      scope,
      origin,
      files: turnFiles,
      turnFiles,
      chatFiles,
      activePath: activeResource?.relativePath ?? null,
      activeResource,
      popoverMode: resolvePopoverMode(chatId, preferExpanded),
    });
    if (!session || !stillCurrent()) return null;
    enterEditorModeFromChat(projectId, chatId);
    return session;
  };

  if (request.kind === "folder") {
    showSide("explorer");
    store.selectDirectory(request.resource);
    void store.revealFile({
      rootId: request.resource.rootId,
      relativePath: request.resource.relativePath
        ? `${request.resource.relativePath}/_`
        : "_",
    });
    return commit("folder", request.resource, false);
  }

  let activeResource: ResourceRef | null = request.resource ?? null;
  let isDiff =
    request.target === "diff" || request.target === "workingTreeDiff";
  if (request.tabId) {
    const tab = store.tabs.find(
      (t) => t.id === request.tabId && isAgentArtifactTabKind(t.kind),
    );
    if (!tab) return null;
    isDiff = tab.kind === "diff";
    activeResource = tab.resource ?? activeResource;
    await store.activateTab(tab.id);
    if (!stillCurrent() || get().activeTabId !== tab.id) return null;
    if (isDiff) showSide("sourceControl");
    else if (tab.resource) void get().revealFile(tab.resource);
  } else if (request.resource) {
    if (request.target === "file") {
      await store.openFile(request.resource);
      if (!stillCurrent()) return null;
      void get().revealFile(request.resource);
    } else {
      showSide("sourceControl");
      await store.openDiff(
        request.resource,
        undefined,
        request.target === "diff" ? request.diffRef : undefined,
      );
      if (!stillCurrent()) return null;
      if (request.target === "diff" && request.diffRef) {
        const after = get();
        const active = after.tabs.find((t) => t.id === after.activeTabId);
        if (!(
          active?.kind === "diff" &&
          sameResource(active.resource, request.resource)
        ))
          await after.openDiff(request.resource);
      }
    }
    if (!stillCurrent()) return null;
  } else return null;

  return commit("artifact", activeResource, isDiff);
}
