import type { RepositoryCheckoutSlice } from "./types";
import type { StateCreator } from "zustand";

import type { GitRepositoryCheckoutResult } from "../../../domain/repository";
import { desktop } from "../../../services/desktop";
import { runRepositoryCommand } from "../../../app/project/runRepositoryCommand";
import type { WorkbenchState } from "../../../app/storeTypes";

async function runLocalBranchCommand(
  get: () => WorkbenchState,
  set: (
    partial:
      | Partial<WorkbenchState>
      | ((state: WorkbenchState) => Partial<WorkbenchState>),
  ) => void,
  rootId: string,
  branch: string,
  invoke: (
    projectId: string,
    transitionEpoch: number,
  ) => Promise<GitRepositoryCheckoutResult>,
): Promise<boolean> {
  if (!branch) return false;
  return runRepositoryCommand(
    get,
    set,
    "repositoryCheckout",
    { rootId, branch },
    invoke,
  );
}

export const createRepositoryCheckoutSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  RepositoryCheckoutSlice
> = (set, get) => ({
  repositoryCheckout: null,
  repositoryCheckoutError: null,
  checkoutLocalBranch: (rootId, branch) =>
    runLocalBranchCommand(get, set, rootId, branch, (projectId, epoch) =>
      desktop.checkoutGitLocalBranch({ projectId, rootId, branch }, epoch),
    ),
  createLocalBranch: (rootId, branch) =>
    runLocalBranchCommand(get, set, rootId, branch, (projectId, epoch) =>
      desktop.createGitLocalBranch({ projectId, rootId, branch }, epoch),
    ),
  deleteLocalBranch: (rootId, branch) =>
    runLocalBranchCommand(get, set, rootId, branch, (projectId, epoch) =>
      desktop.deleteGitLocalBranch({ projectId, rootId, branch }, epoch),
    ),
  renameLocalBranch: (rootId, from, to) =>
    !to
      ? Promise.resolve(false)
      : runLocalBranchCommand(get, set, rootId, from, (projectId, epoch) =>
          desktop.renameGitLocalBranch({ projectId, rootId, from, to }, epoch),
        ),
});
