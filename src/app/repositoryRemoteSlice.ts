import type {
  RepositoryRemote,
  RepositoryRemoteAction,
  RepositoryRemoteError,
  RepositoryRemoteSlice,
} from "./storeRepositorySliceTypes";
export type { RepositoryRemote, RepositoryRemoteAction, RepositoryRemoteError };
import type { StateCreator } from "zustand";

import { desktop } from "../services/desktop";
import { runRepositoryCommand } from "./runRepositoryCommand";
import type { WorkbenchState } from "./storeTypes";

export const createRepositoryRemoteSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  RepositoryRemoteSlice
> = (set, get) => {
  async function transportRemote(
    rootId: string,
    remote: string | null,
    action: RepositoryRemoteAction,
  ): Promise<boolean> {
    if (action !== "pull" && !remote) return false;
    return runRepositoryCommand(
      get,
      set,
      "repositoryRemote",
      { rootId, remote, action },
      (projectId, epoch) =>
        action === "pull"
          ? desktop.pullGitRepository({ projectId, rootId }, epoch)
          : (action === "fetch"
              ? desktop.fetchGitRemote
              : desktop.pushGitRemote)(
              { projectId, rootId, remote: remote! },
              epoch,
            ),
    );
  }

  return {
    repositoryRemote: null,
    repositoryRemoteError: null,
    fetchRemote: (rootId, remote) => transportRemote(rootId, remote, "fetch"),
    pullRepository: (rootId) => transportRemote(rootId, null, "pull"),
    pushRemote: (rootId, remote) => transportRemote(rootId, remote, "push"),
  };
};
