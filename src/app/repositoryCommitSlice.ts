import type {
  RepositoryCommit,
  RepositoryCommitError,
  RepositoryCommitSlice,
} from "./storeRepositorySliceTypes";
export type { RepositoryCommit, RepositoryCommitError };
import type { StateCreator } from "zustand";

import { errorMessage } from "../domain/errors";
import {
  canAbortGitSequence,
  canCommitRepository,
  canContinueCherryPick,
  canContinueRebase,
  canContinueRevert,
  normalizeGitCommitMessage,
} from "../domain/gitCommit";
import type {
  GitRepositoryCheckoutResult,
  RootRepositoryStatus,
} from "../domain/workbench";
import { desktop } from "../services/desktop";
import { runRepositoryCommand } from "./runRepositoryCommand";
import type { WorkbenchState } from "./storeTypes";

async function runLockedSequenceCommand(
  get: () => WorkbenchState,
  set: (
    partial:
      | Partial<WorkbenchState>
      | ((state: WorkbenchState) => Partial<WorkbenchState>),
  ) => void,
  rootId: string,
  eligible: (root: RootRepositoryStatus) => boolean,
  invoke: (
    projectId: string,
    transitionEpoch: number,
  ) => Promise<GitRepositoryCheckoutResult>,
): Promise<boolean> {
  const root = get().repositories.roots.find(
    (candidate) => candidate.rootId === rootId,
  );
  if (!root || !eligible(root)) return false;
  return runRepositoryCommand(get, set, "repositoryCommit", { rootId }, invoke);
}

export const createRepositoryCommitSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  RepositoryCommitSlice
> = (set, get) => ({
  repositoryCommit: null,
  repositoryCommitError: null,
  clearRepositoryCommitError: (rootId) => {
    const error = get().repositoryCommitError;
    if (error?.rootId === rootId && error.kind !== "effectUnknown") {
      set({ repositoryCommitError: null });
    }
  },
  abortInProgress: (rootId) =>
    runLockedSequenceCommand(
      get,
      set,
      rootId,
      canAbortGitSequence,
      (projectId, epoch) =>
        desktop.abortGitInProgress({ projectId, rootId }, epoch),
    ),
  commitRepository: (rootId, message) => {
    let normalizedMessage: string;
    try {
      normalizedMessage = normalizeGitCommitMessage(message);
    } catch (error) {
      set({
        repositoryCommitError: {
          rootId,
          kind: "failed",
          message: errorMessage(error),
        },
      });
      return Promise.resolve(false);
    }
    return runLockedSequenceCommand(
      get,
      set,
      rootId,
      canCommitRepository,
      (projectId, epoch) =>
        desktop.commitGitRepository(
          { projectId, rootId, message: normalizedMessage },
          epoch,
        ),
    );
  },
  continueCherryPick: (rootId) =>
    runLockedSequenceCommand(
      get,
      set,
      rootId,
      canContinueCherryPick,
      (projectId, epoch) =>
        desktop.continueGitCherryPick({ projectId, rootId }, epoch),
    ),
  continueRebase: (rootId) =>
    runLockedSequenceCommand(
      get,
      set,
      rootId,
      canContinueRebase,
      (projectId, epoch) =>
        desktop.continueGitRebase({ projectId, rootId }, epoch),
    ),
  continueRevert: (rootId) =>
    runLockedSequenceCommand(
      get,
      set,
      rootId,
      canContinueRevert,
      (projectId, epoch) =>
        desktop.continueGitRevert({ projectId, rootId }, epoch),
    ),
});
