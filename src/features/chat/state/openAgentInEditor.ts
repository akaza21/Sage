import {
  dispatchActivateTab,
  dispatchOpenBrowser,
  dispatchOpenDiff,
  dispatchOpenFile,
  dispatchRevealFile,
  dispatchSelectDirectory,
  readActiveTabId,
  readOpenProjectId,
  readProjectGeneration,
  readProjectTransitioning,
  readRepositories,
  readWorkbenchTabs,
  showWorkbenchSidebar,
} from "../../../app/workbenchReads";
import { create } from "zustand";
import { acpProjectionStoreFor } from "../acp/state/acpProjectionRegistry";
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
import { useBrowserPaneDisabledState } from "./selectors";
import type { AcpChatPage } from "../../../domain/acp/acpProjection";
import type { AgentDiffRef } from "../../../domain/agentDiff";
import { resourceKey, sameResource } from "../../../domain/resourceIdentity";
import type { WorkbenchTab } from "../../../domain/chat";
import type { ProjectRepositoryStatus } from "../../../domain/repository";
import type { ResourceRef } from "../../../domain/resource";
import type { OpenReviewInEditorPayload } from "../../../shared/state/agentChangesState";
import {
  featureLoaders,
  type ChatEditSummaryChangeLike,
} from "../../../shared/state/featureAdapters";
import { enterEditorModeFromChat } from "./agentReturnAnchor";
import { isAgentArtifactTabKind } from "../../../shared/state/workbenchWindowMode";

type OpenAgentInEditorOwner = {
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

export function latestCurrentSessionTurn(page: AcpChatPage | null) {
  if (!page) return null;
  for (
    let i = page.turns.length - 1;
    i >= Math.max(0, page.turns.length - 128);
    i -= 1
  ) {
    if (page.turns[i].sessionId === page.currentSessionId) return page.turns[i];
  }
  return null;
}

export function indexGitChanges(repos: ProjectRepositoryStatus | null) {
  const byResource = new Map<
    string,
    ProjectRepositoryStatus["roots"][number]["changes"][number]
  >();
  for (const root of repos?.roots.slice(0, 32) ?? []) {
    if (root.state !== "repository") continue;
    for (const change of root.changes.slice(0, 300)) {
      const key = resourceKey(change.resource);
      if (!byResource.has(key)) byResource.set(key, change);
      if (byResource.size >= 300) return byResource;
    }
  }
  return byResource;
}

function projectReviewEntries(
  changes: readonly ChatEditSummaryChangeLike[],
  sessionId: string | null,
  repos: ProjectRepositoryStatus | null,
): EditorReviewFile[] {
  const gitByKey = indexGitChanges(repos);
  const byKey = new Map<string, EditorReviewFile>();
  for (const c of changes) {
    const resource =
      c.resource.kind === "resource"
        ? c.resource.resource
        : c.resource.reason === "missing"
          ? c.resource.displayResource
          : null;
    if (!resource) continue;
    const key = resourceKey(resource);
    byKey.delete(key);
    const same = !c.turn || c.turn.sessionId === sessionId;
    const git = c.diffRef && same ? undefined : gitByKey.get(key);
    const live =
      git &&
      git.indexStatus !== "conflicted" &&
      git.worktreeStatus !== "conflicted" &&
      (git.worktreeStatus !== "unchanged" || git.indexStatus !== "unchanged")
        ? git
        : undefined;
    byKey.set(key, {
      resource,
      additions: live ? (c.additions ?? live.additions) : c.additions,
      deletions: live ? (c.deletions ?? live.deletions) : c.deletions,
      operation: c.operation,
      ...(c.diffRef && same
        ? { diffRef: c.diffRef }
        : live
          ? {
              gitScope:
                live.worktreeStatus !== "unchanged" ? "unstaged" : "staged",
            }
          : {}),
    });
    if (byKey.size >= 300) break;
  }
  return [...byKey.values()];
}

async function projectChatReviewFiles(chatId: string): Promise<{
  turnId: string | null;
  turnFiles: readonly EditorReviewFile[];
  chatFiles: readonly EditorReviewFile[];
}> {
  const { projectTurnEditSummary, projectChatEditSummary } =
    await featureLoaders.chatEdit();
  const page = acpProjectionStoreFor(chatId).getState().page;
  const repos = readRepositories();
  const turn = latestCurrentSessionTurn(page);
  return {
    turnId: turn?.id ?? null,
    turnFiles:
      page && turn
        ? projectReviewEntries(
            projectTurnEditSummary(page, turn).changes,
            page.currentSessionId,
            repos,
          )
        : [],
    chatFiles: page
      ? projectReviewEntries(
          projectChatEditSummary(page).changes,
          page.currentSessionId,
          repos,
        )
      : [],
  };
}

export async function openAgentInEditor(
  request: OpenAgentInEditorRequest,
): Promise<EditorReviewSession | null> {
  const projectId =
    request.kind === "changes"
      ? request.payload.projectId
      : request.owner.projectId;
  const chatId =
    request.kind === "changes" ? request.payload.chatId : request.owner.chatId;
  if (
    !projectId.trim() ||
    !chatId.trim() ||
    readProjectTransitioning() ||
    readOpenProjectId() !== projectId
  )
    return null;
  const gen = readProjectGeneration();
  const stillCurrent = () =>
    !readProjectTransitioning() &&
    readProjectGeneration() === gen &&
    readOpenProjectId() === projectId;
  const showSide = (sidebarView: "sourceControl" | "explorer") =>
    showWorkbenchSidebar(sidebarView);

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

  const { turnId, turnFiles, chatFiles } = await projectChatReviewFiles(chatId);
  if (!stillCurrent()) return null;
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
    dispatchSelectDirectory(request.resource);
    void dispatchRevealFile({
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
    const tab = readWorkbenchTabs().find(
      (t) => t.id === request.tabId && isAgentArtifactTabKind(t.kind),
    );
    if (!tab) return null;
    isDiff = tab.kind === "diff";
    activeResource = tab.resource ?? activeResource;
    await dispatchActivateTab(tab.id);
    if (!stillCurrent() || readActiveTabId() !== tab.id) return null;
    if (isDiff) showSide("sourceControl");
    else if (tab.resource) void dispatchRevealFile(tab.resource);
  } else if (request.resource) {
    if (request.target === "file") {
      await dispatchOpenFile(request.resource);
      if (!stillCurrent()) return null;
      void dispatchRevealFile(request.resource);
    } else {
      showSide("sourceControl");
      await dispatchOpenDiff(
        request.resource,
        undefined,
        request.target === "diff" ? request.diffRef : undefined,
      );
      if (!stillCurrent()) return null;
      if (request.target === "diff" && request.diffRef) {
        const activeId = readActiveTabId();
        const active = readWorkbenchTabs().find((t) => t.id === activeId);
        if (!(
          active?.kind === "diff" &&
          sameResource(active.resource, request.resource)
        ))
          await dispatchOpenDiff(request.resource);
      }
    }
    if (!stillCurrent()) return null;
  } else return null;

  return commit("artifact", activeResource, isDiff);
}

export const useBrowserPaneError = create(() => ({
  error: null as { projectId: string; message: string } | null,
}));

export const browserTabCapacity = (tabs: readonly WorkbenchTab[]) =>
  tabs.filter((tab) => tab.kind === "browser" && tab.status !== "closed")
    .length < 64;

/** Whether the pane can open another browser tab right now. */
export function useBrowserPaneDisabled() {
  return useBrowserPaneDisabledState();
}

/** Opens a browser tab in the pane; a refusal shows in the pane status. */
export function openPaneBrowser(url?: string, ownerChatId?: string | null) {
  const projectId = readOpenProjectId();
  useBrowserPaneError.setState({ error: null });
  void dispatchOpenBrowser(url, ownerChatId).then((message) => {
    if (message && projectId)
      useBrowserPaneError.setState({ error: { projectId, message } });
  });
}
