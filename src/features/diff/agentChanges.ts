import type { AcpChatPage, TurnProjection } from "../../domain/acpProjection";
import type { AgentDiffRef } from "../../domain/agentDiff";
import { resourceKey } from "../../domain/resourceIdentity";
import type {
  ProjectRepositoryStatus,
  ResourceRef,
} from "../../domain/workbench";

type GitChange = ProjectRepositoryStatus["roots"][number]["changes"][number];
type GitChangeStatus = GitChange["worktreeStatus"];
import type { AgentEditSummaryChange } from "../chat/acp/agentEditSummary";
import {
  projectChatEditSummary,
  projectTurnEditSummary,
} from "../chat/acp/chatEditSummary";
import type { TurnWorkspaceChange } from "../chat/acp/turnWorkspaceChanges";

export type ChangesScope = "thisTurn" | "thisChat" | "unstaged" | "staged";

export type ChangeStatusBadge = "A" | "M" | "D" | "R" | "U";

export type ChangesEntrySource =
  "snapshot" | "shellEdit" | "unstaged" | "staged";

export type ChangesEntry = {
  resource: ResourceRef;
  additions: number | null;
  deletions: number | null;
  operation?: "created" | "updated" | "deleted" | "renamed" | "unknown";
  statusBadge?: ChangeStatusBadge;
  source?: ChangesEntrySource;
  diffRef?: AgentDiffRef;
  gitScope?: "staged" | "unstaged";
  blobHash?: string | null;
  unavailable?: string;
};

export const OPEN_REVIEW_IN_EDITOR_EVENT = "sage:open-review-in-editor";

export interface OpenReviewInEditorFile {
  resource: ResourceRef;
  additions: number | null;
  deletions: number | null;
  operation?: "created" | "updated" | "deleted" | "renamed" | "unknown";
  diffRef?: AgentDiffRef;
  gitScope?: "staged" | "unstaged";
}

export interface OpenReviewInEditorPayload {
  projectId: string;
  chatId: string;
  sessionId: string | null;
  turnId: string | null;
  scope: "thisTurn" | "thisChat" | "allGit";
  files: readonly OpenReviewInEditorFile[];
  turnFiles?: readonly OpenReviewInEditorFile[];
  chatFiles?: readonly OpenReviewInEditorFile[];
  activePath: string | null;
  activeResource: ResourceRef | null;
}

export function provenanceLabel(entry: ChangesEntry): string {
  if (entry.source === "snapshot" || entry.diffRef) {
    return "Saved turn snapshot";
  }
  if (entry.source === "shellEdit") {
    return "Working tree · shell edit";
  }
  if (entry.source === "staged" || entry.gitScope === "staged") {
    return "Staged in Git";
  }
  return "Unstaged in Git";
}

export function toEditorReviewFile(
  entry: ChangesEntry,
): OpenReviewInEditorFile {
  return {
    resource: entry.resource,
    additions: entry.additions,
    deletions: entry.deletions,
    operation: entry.operation,
    diffRef: entry.diffRef,
    gitScope: entry.gitScope,
  };
}

export function latestCurrentSessionTurn(
  page: AcpChatPage | null,
): TurnProjection | null {
  if (!page) return null;
  for (
    let index = page.turns.length - 1;
    index >= Math.max(0, page.turns.length - 128);
    index -= 1
  ) {
    const candidate = page.turns[index];
    if (candidate.sessionId === page.currentSessionId) return candidate;
  }
  return null;
}

function badgeForOperation(
  operation: AgentEditSummaryChange["operation"],
): ChangeStatusBadge {
  if (operation === "created") return "A";
  if (operation === "deleted") return "D";
  if (operation === "renamed") return "R";
  return "M";
}

function badgeForGitStatus(status: GitChangeStatus): ChangeStatusBadge {
  if (status === "added" || status === "untracked") return "A";
  if (status === "deleted") return "D";
  if (status === "renamed" || status === "copied") return "R";
  if (status === "conflicted") return "U";
  return "M";
}

function operationForGitStatus(
  status: GitChangeStatus,
): ChangesEntry["operation"] {
  if (status === "added" || status === "untracked") return "created";
  if (status === "deleted") return "deleted";
  if (status === "renamed" || status === "copied") return "renamed";
  return "updated";
}

function indexGitChanges(
  repositories: ProjectRepositoryStatus | null,
): Map<string, GitChange> {
  const byResource = new Map<string, GitChange>();
  if (!repositories) return byResource;
  for (const root of repositories.roots.slice(0, 32)) {
    if (root.state !== "repository") continue;
    for (const change of root.changes.slice(0, 300)) {
      const key = resourceKey(change.resource);
      if (!byResource.has(key)) byResource.set(key, change);
      if (byResource.size >= 300) return byResource;
    }
  }
  return byResource;
}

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
    const statusBadge = badgeForOperation(change.operation);
    byResource.delete(key);

    if (change.diffRef && sameSession) {
      byResource.set(key, {
        resource,
        additions: change.additions,
        deletions: change.deletions,
        operation: change.operation,
        statusBadge,
        source: "snapshot",
        diffRef: change.diffRef,
      });
      continue;
    }

    const gitChange = gitByResource.get(key);
    const conflicted =
      gitChange?.indexStatus === "conflicted" ||
      gitChange?.worktreeStatus === "conflicted";
    const hasWorking =
      gitChange !== undefined && gitChange.worktreeStatus !== "unchanged";
    const hasIndexed =
      gitChange !== undefined && gitChange.indexStatus !== "unchanged";

    if (conflicted) {
      byResource.set(key, {
        resource,
        additions: change.additions,
        deletions: change.deletions,
        operation: change.operation,
        statusBadge: "U",
        source: "shellEdit",
        unavailable:
          "Resolve this file's merge conflict before viewing its scoped diff.",
      });
    } else if (hasWorking || hasIndexed) {
      byResource.set(key, {
        resource,
        additions: change.additions ?? gitChange.additions,
        deletions: change.deletions ?? gitChange.deletions,
        operation: change.operation,
        statusBadge,
        source: "shellEdit",
        gitScope: hasWorking ? "unstaged" : "staged",
        blobHash: gitChange.blobHash ?? null,
      });
    } else {
      byResource.set(key, {
        resource,
        additions: change.additions,
        deletions: change.deletions,
        operation: change.operation,
        statusBadge,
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
  if (scope === "thisTurn") {
    const turn =
      (focusTurnId
        ? page?.turns.find((candidate) => candidate.id === focusTurnId)
        : null) ?? latestCurrentSessionTurn(page);
    if (!page || !turn) return { entries: [], truncated: false };
    const summary = projectTurnEditSummary(
      page,
      turn,
      workspaceChanges,
      workspaceIncompleteTurns.has(turn.id),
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

  if (scope === "thisChat") {
    if (!page) return { entries: [], truncated: false };
    const summary = projectChatEditSummary(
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
      const indexed = change.indexStatus !== "unchanged";
      const working = change.worktreeStatus !== "unchanged";
      if (!(scope === "staged" ? indexed : working)) continue;
      if (entries.length === 300) return { entries, truncated: true };
      const status =
        scope === "staged" ? change.indexStatus : change.worktreeStatus;
      const unavailable =
        change.indexStatus === "conflicted" ||
        change.worktreeStatus === "conflicted"
          ? "Resolve this file's merge conflict before viewing its scoped diff."
          : undefined;
      entries.push({
        resource: change.resource,
        additions: null,
        deletions: null,
        operation: operationForGitStatus(status),
        statusBadge: badgeForGitStatus(status),
        source: scope,
        gitScope: scope,
        blobHash: change.blobHash ?? null,
        unavailable,
      });
    }
  }
  return { entries, truncated };
}
