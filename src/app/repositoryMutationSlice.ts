import type { StateCreator } from "zustand";

import { resourceKey, sameResource } from "../domain/resourceIdentity";
import {
  canResolveConflictedChange,
  isConflictedChange,
  isSafeDiscardChange,
} from "../domain/gitMutation";
import type {
  FileChange,
  GitFileMutationAction,
  GitProcessState,
  ProjectRepositoryStatus,
  ResourceRef,
} from "../domain/workbench";
import { desktop } from "../services/desktop";
import { runRepositoryCommand } from "./runRepositoryCommand";
import type { WorkbenchState } from "./store";

export interface RepositoryMutation {
  resource: ResourceRef;
  action: GitFileMutationAction;
}

export interface RepositoryMutationError extends RepositoryMutation {
  kind: "failed" | "effectUnknown" | "containment";
  message: string;
  processState?: GitProcessState;
}

export interface RepositoryMutationSlice {
  repositoryMutation: RepositoryMutation | null;
  repositoryMutationError: RepositoryMutationError | null;
  clearRepositoryMutationError: () => void;
  mutateRepositoryFile: (
    resource: ResourceRef,
    action: GitFileMutationAction,
    discardConfirmed?: boolean,
  ) => Promise<boolean>;
  mutateRepositoryPaths: (
    resources: ResourceRef[],
    action: "stage" | "unstage" | "discard",
    discardConfirmed?: boolean,
  ) => Promise<boolean>;
}

function eligibleMutation(
  state: WorkbenchState,
  resource: ResourceRef,
  action: GitFileMutationAction,
  discardConfirmed: boolean,
) {
  const change = state.repositories.roots
    .find((root) => root.rootId === resource.rootId)
    ?.changes.find((candidate) => sameResource(candidate.resource, resource));
  if (!change) {
    return false;
  }
  if (canResolveConflictedChange(change, action)) {
    return true;
  }
  if (isConflictedChange(change)) {
    return false;
  }
  if (action === "discard") {
    return discardConfirmed && isSafeDiscardChange(change);
  }
  if (action === "stage") {
    return (
      change.worktreeStatus !== "unchanged" &&
      change.worktreeStatus !== "unknown"
    );
  }
  return change.indexStatus !== "unchanged" && change.indexStatus !== "unknown";
}

function optimisticChange(
  change: FileChange,
  action: "stage" | "unstage",
): FileChange {
  if (action === "stage") {
    const nextIndex =
      change.indexStatus === "added"
        ? "added"
        : change.worktreeStatus === "untracked"
          ? "added"
          : change.worktreeStatus === "unchanged"
            ? change.indexStatus
            : change.worktreeStatus;
    return {
      ...change,
      indexStatus: nextIndex,
      worktreeStatus: "unchanged",
    };
  }
  const nextWorktree =
    change.worktreeStatus !== "unchanged"
      ? change.worktreeStatus
      : change.indexStatus === "added"
        ? "untracked"
        : change.indexStatus;
  return {
    ...change,
    indexStatus: "unchanged",
    worktreeStatus: nextWorktree,
  };
}

function optimisticRepositories(
  repositories: ProjectRepositoryStatus,
  resources: readonly ResourceRef[],
  action: GitFileMutationAction,
): ProjectRepositoryStatus | undefined {
  if (action !== "stage" && action !== "unstage") return undefined;
  const targets = new Set(resources.map(resourceKey));
  let changed = false;
  const roots = repositories.roots.map((root) => {
    if (root.state !== "repository") return root;
    let rootChanged = false;
    const changes = root.changes.map((change) => {
      if (!targets.has(resourceKey(change.resource))) return change;
      rootChanged = true;
      return optimisticChange(change, action);
    });
    if (!rootChanged) return root;
    changed = true;
    return { ...root, changes };
  });
  return changed ? { ...repositories, roots } : undefined;
}

export const createRepositoryMutationSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  RepositoryMutationSlice
> = (set, get) => ({
  repositoryMutation: null,
  repositoryMutationError: null,
  clearRepositoryMutationError: () => set({ repositoryMutationError: null }),
  mutateRepositoryPaths: async (
    resources,
    action,
    discardConfirmed = false,
  ) => {
    const state = get();
    const resource = resources[0];
    const root = state.repositories.roots.find(
      (root) => root.rootId === resource?.rootId,
    );
    if (
      !resource ||
      resources.length > 300 ||
      root?.state !== "repository" ||
      root.truncated ||
      root.changes.length > 300 ||
      state.fileRenameInFlight ||
      state.resourceTrashInFlight ||
      resources.some(
        (candidate) =>
          candidate.rootId !== resource.rootId ||
          !eligibleMutation(state, candidate, action, discardConfirmed),
      )
    )
      return false;
    return runRepositoryCommand(
      get,
      set,
      "repositoryMutation",
      { resource, action },
      (projectId, epoch) => {
        const request = { projectId, resources, discardConfirmed };
        if (action === "stage") return desktop.stageGitPaths(request, epoch);
        if (action === "unstage")
          return desktop.unstageGitPaths(request, epoch);
        return desktop.discardGitPaths(request, epoch);
      },
      optimisticRepositories(state.repositories, resources, action),
    );
  },
  mutateRepositoryFile: async (resource, action, discardConfirmed = false) => {
    const state = get();
    if (
      state.fileRenameInFlight ||
      state.resourceTrashInFlight ||
      !eligibleMutation(state, resource, action, discardConfirmed)
    ) {
      return false;
    }
    return runRepositoryCommand(
      get,
      set,
      "repositoryMutation",
      { resource, action },
      (projectId, transitionEpoch) =>
        desktop.mutateGitFile(
          { projectId, resource, action, discardConfirmed },
          transitionEpoch,
        ),
      optimisticRepositories(state.repositories, [resource], action),
    );
  },
});
