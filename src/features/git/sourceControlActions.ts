import {
  dispatchLoadRepositoryInventory,
  dispatchRefreshRepository,
} from "../../app/workbenchReads";
import {
  dispatchMutateRepositoryPaths,
  readGitMutationState,
  sameProjectFence,
  selectRepositoryRoot,
} from "./state/selectors";
import {
  isConflictedChange,
  isSafeDiscardChange,
} from "../../domain/gitMutation";
import type { FileChange, RootRepositoryStatus } from "../../domain/repository";

export type SourceGroupAction = "stage" | "unstage" | "discard";

export function refreshSourceControl(): void {
  void dispatchRefreshRepository();
  void dispatchLoadRepositoryInventory();
}

export function sourceActionCandidates(
  changes: readonly FileChange[],
  action: SourceGroupAction,
): FileChange[] {
  return changes.slice(0, 300).filter((change) => {
    if (action === "discard") return isSafeDiscardChange(change);
    const status =
      action === "stage" ? change.worktreeStatus : change.indexStatus;
    return (
      !isConflictedChange(change) &&
      status !== "unchanged" &&
      status !== "unknown"
    );
  });
}

export function sourceActionChanges(
  repository: RootRepositoryStatus,
  action: SourceGroupAction,
): FileChange[] {
  if (
    repository.state !== "repository" ||
    repository.truncated ||
    repository.changes.length > 300
  )
    return [];
  return sourceActionCandidates(repository.changes, action);
}

/** One bounded native batch and authoritative refresh. A smart commit must
 * stop on failure or a project/branch change. */
export async function mutateSourceGroup(
  repository: RootRepositoryStatus,
  action: SourceGroupAction,
): Promise<boolean> {
  const initial = readGitMutationState();
  const current = () => {
    const state = readGitMutationState();
    const root = selectRepositoryRoot(state, repository.rootId);
    return (
      sameProjectFence(state, initial) &&
      root?.state === "repository" &&
      !root.truncated &&
      root.branch === repository.branch
    );
  };
  const changes = sourceActionChanges(repository, action);
  return (
    changes.length > 0 &&
    current() &&
    (await dispatchMutateRepositoryPaths(
      changes.map((change) => change.resource),
      action,
      action === "discard",
    )) &&
    current()
  );
}

const MAX_RECENT_COMMITS = 64;

const FULL_SHA = /^[0-9a-f]{40}$/u;

interface RecentCommit {
  sha: string;
  subject: string;
}

function admitRecentCommitSha(sha: string): string | null {
  const normalized = sha.trim().toLowerCase();
  return FULL_SHA.test(normalized) ? normalized : null;
}

export function visibleRecentCommits(
  commits: readonly RecentCommit[] | undefined,
): RecentCommit[] {
  const visible: RecentCommit[] = [];
  for (const commit of commits ?? []) {
    const sha = admitRecentCommitSha(commit.sha);
    if (
      sha &&
      visible.push({ sha, subject: commit.subject }) === MAX_RECENT_COMMITS
    )
      break;
  }
  return visible;
}
