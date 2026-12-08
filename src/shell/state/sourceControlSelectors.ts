import { useWorkbenchStore } from "../../app/store";
import {
  callAction,
  dispatchLoadRepositoryInventory,
  dispatchRefreshRepository,
  readField,
} from "../../app/workbenchReads";

export function refreshSourceControl(): void {
  void dispatchRefreshRepository();
  void dispatchLoadRepositoryInventory();
}

export const useRepositoryRemoteError = /*#__PURE__*/ readField(
  "repositoryRemoteError",
);
export const useRepositoryRefs = /*#__PURE__*/ readField("repositoryRefs");
export const useRepositorySummaries = /*#__PURE__*/ readField(
  "repositorySummaries",
);
export const useRepositoryDiscoveryTruncated = /*#__PURE__*/ readField(
  "repositoryDiscoveryTruncated",
);
export const useRepositoryInventoryPhase = /*#__PURE__*/ readField(
  "repositoryInventoryPhase",
);

export const useRepositoryCommitErrorForRoot = (rootId: string) =>
  useWorkbenchStore((s) =>
    s.repositoryCommitError?.rootId === rootId ? s.repositoryCommitError : null,
  );
export const useRepositoryInventoryScope = () =>
  useWorkbenchStore(
    (s) =>
      `${s.project?.id}\0${s.projectGeneration}\0${s.nativeTransitionEpoch}\0${s.projectTransitioning}`,
  );
export const useRepositoryRootStatuses = () =>
  useWorkbenchStore((s) => s.repositories.roots);
export const useRepositoryStatusLoading = () =>
  useWorkbenchStore((s) => s.repositoryStatusPhase === "loading");
export const useRepositoryStatusError = () =>
  useWorkbenchStore(
    (s) => s.repositoryInventoryError || s.repositoryStatusError,
  );

export const dispatchCommitRepository =
  /*#__PURE__*/ callAction("commitRepository");
export const dispatchClearRepositoryCommitError = /*#__PURE__*/ callAction(
  "clearRepositoryCommitError",
);
export const dispatchAbortInProgress =
  /*#__PURE__*/ callAction("abortInProgress");
export const dispatchContinueCherryPick =
  /*#__PURE__*/ callAction("continueCherryPick");
export const dispatchContinueRevert =
  /*#__PURE__*/ callAction("continueRevert");
export const dispatchContinueRebase =
  /*#__PURE__*/ callAction("continueRebase");
export const dispatchMutateRepositoryFile = /*#__PURE__*/ callAction(
  "mutateRepositoryFile",
);
export const dispatchPullRepository =
  /*#__PURE__*/ callAction("pullRepository");
export const dispatchFetchRemote = /*#__PURE__*/ callAction("fetchRemote");
export const dispatchSelectRepository =
  /*#__PURE__*/ callAction("selectRepository");
export const dispatchPushRemote = /*#__PURE__*/ callAction("pushRemote");
export const dispatchClearRepositoryMutationError = /*#__PURE__*/ callAction(
  "clearRepositoryMutationError",
);
