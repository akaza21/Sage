import type { StateCreator } from "zustand";
import { resourceKey, sameResource } from "../../../domain/resourceIdentity";
import {
  canResolveConflictedChange,
  isConflictedChange,
  isSafeDiscardChange,
} from "../../../domain/gitMutation";
import type {
  FileChange,
  GitFileMutationAction,
  ProjectRepositoryStatus,
} from "../../../domain/repository";
import type { ResourceRef } from "../../../domain/resource";
import { desktop } from "../../../services/desktop";
import { runRepositoryCommand } from "../../../app/project/runRepositoryCommand";
import type { WorkbenchState } from "../../../app/storeTypes";
import type { RepositoryMutationError, RepositoryMutationSlice } from "./types";

export type { RepositoryMutationError };

function eligibleMutation(
  state: WorkbenchState,
  resource: ResourceRef,
  action: GitFileMutationAction,
  discardConfirmed: boolean,
) {
  const change = state.repositories.roots
    .find((r) => r.rootId === resource.rootId)
    ?.changes.find((c) => sameResource(c.resource, resource));
  if (!change) return false;
  if (canResolveConflictedChange(change, action)) return true;
  if (isConflictedChange(change)) return false;
  if (action === "discard")
    return discardConfirmed && isSafeDiscardChange(change);
  const status =
    action === "stage" ? change.worktreeStatus : change.indexStatus;
  return status !== "unchanged" && status !== "unknown";
}

function optimisticChange(
  c: FileChange,
  action: "stage" | "unstage",
): FileChange {
  if (action === "stage") {
    const indexStatus =
      c.indexStatus === "added" || c.worktreeStatus === "untracked"
        ? "added"
        : c.worktreeStatus === "unchanged"
          ? c.indexStatus
          : c.worktreeStatus;
    return { ...c, indexStatus, worktreeStatus: "unchanged" };
  }
  const worktreeStatus =
    c.worktreeStatus !== "unchanged"
      ? c.worktreeStatus
      : c.indexStatus === "added"
        ? "untracked"
        : c.indexStatus;
  return { ...c, indexStatus: "unchanged", worktreeStatus };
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
    const changes = root.changes.map((c) => {
      if (!targets.has(resourceKey(c.resource))) return c;
      rootChanged = true;
      return optimisticChange(c, action);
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
      (r) => r.rootId === resource?.rootId,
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
        (c) =>
          c.rootId !== resource.rootId ||
          !eligibleMutation(state, c, action, discardConfirmed),
      )
    )
      return false;
    return runRepositoryCommand(
      get,
      set,
      "repositoryMutation",
      { resource, action },
      (projectId, epoch) => {
        const req = { projectId, resources, discardConfirmed };
        return action === "stage"
          ? desktop.stageGitPaths(req, epoch)
          : action === "unstage"
            ? desktop.unstageGitPaths(req, epoch)
            : desktop.discardGitPaths(req, epoch);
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
    )
      return false;
    return runRepositoryCommand(
      get,
      set,
      "repositoryMutation",
      { resource, action },
      (projectId, epoch) =>
        desktop.mutateGitFile(
          { projectId, resource, action, discardConfirmed },
          epoch,
        ),
      optimisticRepositories(state.repositories, [resource], action),
    );
  },
});
