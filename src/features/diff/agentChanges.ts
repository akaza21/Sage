import {
  readOpenProjectId,
  readProjectGeneration,
  readProjectTransitioning,
  showWorkbenchSidebar,
} from "../../app/workbenchReads";
import {
  enterEditorModeFromChat,
  enterEditorReviewSession,
  findReviewFile,
  indexGitChanges,
  latestCurrentSessionTurn,
  openReviewFileDiff,
  reviewFilesForScope,
  useEditorReviewScopeStore,
  type EditorReviewFile,
} from "../chat";
import type {
  AcpChatPage,
  FileOperation,
  TurnProjection,
} from "../../domain/acp/acpProjection";
import type { AgentDiffRef } from "../../domain/agentDiff";
import { resourceKey, sameResource } from "../../domain/resourceIdentity";
import type { ProjectRepositoryStatus } from "../../domain/repository";
import type { ResourceRef } from "../../domain/resource";
import type {
  OpenReviewInEditorFile,
  OpenReviewInEditorPayload,
} from "../../shared/state/agentChangesState";
import {
  projectChatEditSummary,
  projectTurnEditSummary,
  type AgentEditSummaryChange,
  type TurnWorkspaceChange,
} from "../chat";

type GitChangeStatus =
  ProjectRepositoryStatus["roots"][number]["changes"][number]["worktreeStatus"];

export { latestCurrentSessionTurn };
export type { OpenReviewInEditorFile, OpenReviewInEditorPayload };
export type ChangesScope = "thisTurn" | "thisChat" | "unstaged" | "staged";
type ChangeStatusBadge = "A" | "M" | "D" | "R" | "U";
type ChangesEntrySource = "snapshot" | "shellEdit" | "unstaged" | "staged";

export type ChangesEntry = {
  resource: ResourceRef;
  additions: number | null;
  deletions: number | null;
  operation?: FileOperation;
  statusBadge?: ChangeStatusBadge;
  source?: ChangesEntrySource;
  diffRef?: AgentDiffRef;
  gitScope?: "staged" | "unstaged";
  blobHash?: string | null;
  unavailable?: string;
};

export const OPEN_REVIEW_IN_EDITOR_EVENT = "sage:open-review-in-editor";

export const provenanceLabel = (e: ChangesEntry): string =>
  e.source === "snapshot" || e.diffRef
    ? "Saved turn snapshot"
    : e.source === "shellEdit"
      ? "Working tree · shell edit"
      : e.source === "staged" || e.gitScope === "staged"
        ? "Staged in Git"
        : "Unstaged in Git";

export const toEditorReviewFile = (
  e: ChangesEntry,
): OpenReviewInEditorFile => ({
  resource: e.resource,
  additions: e.additions,
  deletions: e.deletions,
  operation: e.operation,
  diffRef: e.diffRef,
  gitScope: e.gitScope,
});

const OP_BADGE: Partial<
  Record<AgentEditSummaryChange["operation"], ChangeStatusBadge>
> = { created: "A", deleted: "D" };

const GIT_BADGE: Partial<Record<GitChangeStatus, ChangeStatusBadge>> = {
  added: "A",
  untracked: "A",
  deleted: "D",
  renamed: "R",
  copied: "R",
  conflicted: "U",
};

const GIT_OP: Partial<Record<GitChangeStatus, ChangesEntry["operation"]>> = {
  added: "created",
  untracked: "created",
  deleted: "deleted",
};

function projectSummaryEntries(
  changes: readonly (AgentEditSummaryChange & { turn?: TurnProjection })[],
  currentSessionId: string | null,
  repositories: ProjectRepositoryStatus | null,
): ChangesEntry[] {
  const gitByResource = indexGitChanges(repositories);
  const byResource = new Map<string, ChangesEntry>();
  for (const change of changes) {
    const resource =
      change.resource.kind === "resource"
        ? change.resource.resource
        : change.resource.reason === "missing"
          ? change.resource.displayResource
          : null;
    if (!resource) continue;
    const key = resourceKey(resource);
    const sameSession =
      !change.turn || change.turn.sessionId === currentSessionId;
    const statusBadge = OP_BADGE[change.operation] ?? "M";
    byResource.delete(key);
    const base = {
      resource,
      additions: change.additions,
      deletions: change.deletions,
      operation: change.operation,
      statusBadge,
    };
    if (change.diffRef && sameSession) {
      byResource.set(key, {
        ...base,
        source: "snapshot",
        diffRef: change.diffRef,
      });
      continue;
    }
    const git = gitByResource.get(key);
    const conflicted =
      git?.indexStatus === "conflicted" || git?.worktreeStatus === "conflicted";
    const hasWorking = git !== undefined && git.worktreeStatus !== "unchanged";
    const hasIndexed = git !== undefined && git.indexStatus !== "unchanged";
    if (conflicted) {
      byResource.set(key, {
        ...base,
        statusBadge: "U",
        source: "shellEdit",
        unavailable:
          "Resolve this file's merge conflict before viewing its scoped diff.",
      });
    } else if (hasWorking || hasIndexed) {
      byResource.set(key, {
        ...base,
        additions: change.additions ?? git.additions,
        deletions: change.deletions ?? git.deletions,
        source: "shellEdit",
        gitScope: hasWorking ? "unstaged" : "staged",
        blobHash: git.blobHash ?? null,
      });
    } else {
      byResource.set(key, {
        ...base,
        source: "shellEdit",
        unavailable: !sameSession
          ? "Saved edit belongs to an earlier session and has no working-tree diff."
          : change.operation === "deleted"
            ? "This file was deleted. The harness did not retain an openable before/after pair."
            : "The harness did not retain a before/after pair for this file.",
      });
    }
    if (byResource.size >= 300) break;
  }
  return [...byResource.values()];
}

export function projectChanges(
  scope: ChangesScope,
  page: AcpChatPage | null,
  repositories: ProjectRepositoryStatus | null,
  workspaceChanges: readonly TurnWorkspaceChange[] = [],
  workspaceIncompleteTurns: ReadonlySet<string> = new Set(),
  focusTurnId: string | null = null,
): { entries: ChangesEntry[]; truncated: boolean } {
  if (scope === "thisTurn" || scope === "thisChat") {
    if (!page) return { entries: [], truncated: false };
    const turn =
      scope === "thisTurn"
        ? ((focusTurnId
            ? page.turns.find((c) => c.id === focusTurnId)
            : null) ?? latestCurrentSessionTurn(page))
        : null;
    if (scope === "thisTurn" && !turn) return { entries: [], truncated: false };
    const summary = turn
      ? projectTurnEditSummary(
          page,
          turn,
          workspaceChanges,
          workspaceIncompleteTurns.has(turn.id),
        )
      : projectChatEditSummary(
          page,
          workspaceChanges,
          workspaceIncompleteTurns.size > 0,
        );
    return {
      entries: projectSummaryEntries(
        summary.changes,
        page.currentSessionId,
        repositories,
      ),
      truncated:
        summary.sourceTruncated ||
        summary.omittedCount > 0 ||
        summary.rejectedUnsafeOrStale,
    };
  }
  const entries: ChangesEntry[] = [];
  if (!repositories) return { entries, truncated: false };
  let truncated = repositories.truncated || repositories.roots.length > 32;
  for (const root of repositories.roots.slice(0, 32)) {
    truncated ||= root.truncated || root.changes.length > 300;
    if (root.state !== "repository") continue;
    for (const change of root.changes.slice(0, 300)) {
      const status =
        scope === "staged" ? change.indexStatus : change.worktreeStatus;
      if (status === "unchanged") continue;
      if (entries.length === 300) return { entries, truncated: true };
      entries.push({
        resource: change.resource,
        additions: null,
        deletions: null,
        operation: GIT_OP[status] ?? "updated",
        statusBadge: GIT_BADGE[status] ?? "M",
        source: scope,
        gitScope: scope,
        blobHash: change.blobHash ?? null,
        unavailable:
          change.indexStatus === "conflicted" ||
          change.worktreeStatus === "conflicted"
            ? "Resolve this file's merge conflict before viewing its scoped diff."
            : undefined,
      });
    }
  }
  return { entries, truncated };
}

export async function openChangesReviewInEditor(
  payload: OpenReviewInEditorPayload,
): Promise<void> {
  const { projectId, chatId } = payload;
  if (
    !projectId.trim() ||
    !chatId.trim() ||
    readProjectTransitioning() ||
    readOpenProjectId() !== projectId
  )
    return;
  const gen = readProjectGeneration();
  const store = useEditorReviewScopeStore.getState();
  const popoverMode =
    store.session?.chatId === chatId && store.session.popoverMode === "docked"
      ? "docked"
      : store.lastExpandedPopoverMode;
  const session = enterEditorReviewSession({
    ...payload,
    origin: "changes",
    popoverMode,
  });
  if (!session) return;
  showWorkbenchSidebar("sourceControl");
  const scoped = reviewFilesForScope(session, session.scope);
  const all = session.chatFiles ?? session.files;
  const ar = payload.activeResource;
  const byPath = (list: readonly EditorReviewFile[]) =>
    list.find((f) => f.resource.relativePath === session.activePath);
  const target =
    (ar
      ? (findReviewFile(session, ar) ??
        payload.files.find((f) => sameResource(f.resource, ar)) ?? {
          resource: ar,
        })
      : undefined) ??
    (session.activePath ? (byPath(scoped) ?? byPath(all)) : undefined) ??
    scoped[0] ??
    all[0];
  if (target) await openReviewFileDiff(target);
  if (
    readProjectTransitioning() ||
    readProjectGeneration() !== gen ||
    readOpenProjectId() !== projectId
  )
    return;
  enterEditorModeFromChat(projectId, chatId);
}
