import { useWorkbenchStore } from "../../app/store";
import type { WorkbenchState } from "../../app/storeTypes";

export const useCheckoutLocalBranch = () =>
  useWorkbenchStore((state) => state.checkoutLocalBranch);

export const useCreateLocalBranch = () =>
  useWorkbenchStore((state) => state.createLocalBranch);

export const useRenameLocalBranch = () =>
  useWorkbenchStore((state) => state.renameLocalBranch);

export const useDeleteLocalBranch = () =>
  useWorkbenchStore((state) => state.deleteLocalBranch);

export const useRepositoryCheckoutError = () =>
  useWorkbenchStore((state) => state.repositoryCheckoutError);

export const useRepositoryRemoteError = () =>
  useWorkbenchStore((state) => state.repositoryRemoteError);

export const useRepositoryCommitErrorForRoot = (rootId: string) =>
  useWorkbenchStore((state) =>
    state.repositoryCommitError?.rootId === rootId
      ? state.repositoryCommitError
      : null,
  );

export const useRepositoryInventoryScope = () =>
  useWorkbenchStore(
    (state) =>
      `${state.project?.id}\0${state.projectGeneration}\0${state.nativeTransitionEpoch}\0${state.projectTransitioning}`,
  );

export const useRepositoryRootStatuses = () =>
  useWorkbenchStore((state) => state.repositories.roots);

export const useRepositoryRefs = () =>
  useWorkbenchStore((state) => state.repositoryRefs);

export const useRepositorySummaries = () =>
  useWorkbenchStore((state) => state.repositorySummaries);

export const useRepositoryDiscoveryTruncated = () =>
  useWorkbenchStore((state) => state.repositoryDiscoveryTruncated);

export const useRepositoryInventoryPhase = () =>
  useWorkbenchStore((state) => state.repositoryInventoryPhase);

export const useRepositoryStatusLoading = () =>
  useWorkbenchStore((state) => state.repositoryStatusPhase === "loading");

export const useRepositoryStatusError = () =>
  useWorkbenchStore(
    (state) => state.repositoryInventoryError || state.repositoryStatusError,
  );

export const useRepositoryControlsBusy = () =>
  useWorkbenchStore(
    (state) =>
      state.repositoryRefreshing ||
      state.projectTransitioning ||
      Boolean(state.repositoryMutation) ||
      Boolean(state.repositoryCommit) ||
      Boolean(state.repositoryCheckout) ||
      Boolean(state.repositoryRemote),
  );

export const dispatchCommitRepository: WorkbenchState["commitRepository"] = (
  ...args
) => useWorkbenchStore.getState().commitRepository(...args);

export const dispatchClearRepositoryCommitError: WorkbenchState["clearRepositoryCommitError"] =
  (...args) => useWorkbenchStore.getState().clearRepositoryCommitError(...args);

export const dispatchAbortInProgress: WorkbenchState["abortInProgress"] = (
  ...args
) => useWorkbenchStore.getState().abortInProgress(...args);

export const dispatchContinueCherryPick: WorkbenchState["continueCherryPick"] =
  (...args) => useWorkbenchStore.getState().continueCherryPick(...args);

export const dispatchContinueRevert: WorkbenchState["continueRevert"] = (
  ...args
) => useWorkbenchStore.getState().continueRevert(...args);

export const dispatchContinueRebase: WorkbenchState["continueRebase"] = (
  ...args
) => useWorkbenchStore.getState().continueRebase(...args);

export const dispatchMutateRepositoryFile: WorkbenchState["mutateRepositoryFile"] =
  (...args) => useWorkbenchStore.getState().mutateRepositoryFile(...args);

export const dispatchPullRepository: WorkbenchState["pullRepository"] = (
  ...args
) => useWorkbenchStore.getState().pullRepository(...args);

export const dispatchFetchRemote: WorkbenchState["fetchRemote"] = (...args) =>
  useWorkbenchStore.getState().fetchRemote(...args);
