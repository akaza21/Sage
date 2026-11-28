import {
  canCommitRepository,
  exclusiveGitSequence,
} from "../../domain/gitCommit";
import { isConflictedChange } from "../../domain/gitMutation";
import type { RootRepositoryStatus } from "../../domain/workbench";
import {
  canPushRemote,
  repositoryHistoryBusy,
  visibleRemotes,
} from "./remotes";

export type RepositoryPrimaryAction =
  | { kind: "commit"; label: "Commit"; reason: null }
  | { kind: "publish"; label: "Publish Branch"; remote: string; reason: null }
  | { kind: "push"; label: "Push"; remote: string; reason: null }
  | { kind: "pull"; label: "Pull"; reason: null }
  | { kind: "sync"; label: "Sync Changes"; reason: string }
  | null;

export function repositoryPrimaryAction(
  repository: RootRepositoryStatus,
): RepositoryPrimaryAction {
  if (repository.state !== "repository") return null;
  if (canCommitRepository(repository)) {
    return { kind: "commit", label: "Commit", reason: null };
  }
  return repositoryTransportAction(repository);
}

export function repositoryTransportAction(
  repository: RootRepositoryStatus,
): RepositoryPrimaryAction {
  if (
    repository.state !== "repository" ||
    exclusiveGitSequence(repository) !== null ||
    repository.changes.some(isConflictedChange)
  ) {
    return null;
  }
  const ahead = repository.ahead ?? 0;
  const behind = repository.behind ?? 0;
  const namedBranch =
    !!repository.branch && !repository.branch.endsWith("(detached)");
  if (behind > 0) {
    const reason =
      ahead > 0
        ? "This branch has diverged from its upstream. Sage cannot yet choose a merge or rebase safely."
        : !repository.upstream ||
            !namedBranch ||
            repository.truncated ||
            repository.changes.length > 0 ||
            repositoryHistoryBusy(repository)
          ? "Pull requires a clean, complete repository projection with a current upstream branch."
          : null;
    return reason
      ? { kind: "sync", label: "Sync Changes", reason }
      : { kind: "pull", label: "Pull", reason: null };
  }
  if (ahead > 0 && repository.upstream) {
    const upstream = repository.upstream;
    // A display upstream cannot disambiguate remote and branch slashes.
    const matches = (repository.remotes ?? []).filter(
      (remote) =>
        upstream.startsWith(`${remote}/`) &&
        upstream.length > remote.length + 1,
    );
    const remote = matches.length === 1 ? matches[0] : null;
    return remote &&
      upstream.slice(remote.length + 1) === repository.branch &&
      canPushRemote(repository, remote)
      ? { kind: "push", label: "Push", remote, reason: null }
      : null;
  }
  if (!repository.upstream && namedBranch) {
    const remotes = visibleRemotes(repository.remotes);
    const remote = remotes.includes("origin")
      ? "origin"
      : remotes.length === 1
        ? remotes[0]
        : null;
    return remote && canPushRemote(repository, remote)
      ? { kind: "publish", label: "Publish Branch", remote, reason: null }
      : null;
  }
  return null;
}
