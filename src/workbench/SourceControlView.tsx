import { useCallback, useEffect, useMemo, useState } from "react";
import { RefreshCw } from "../ui/leanIcons";

import { useWorkbenchStore } from "../app/store";
import {
  isRootRepository,
  repositoryKey,
  rootRepositoryStatus,
} from "../domain/repositoryInventory";
import { SourceChangeGroups } from "./SourceChangeGroups";
import { SourceRepositoryControl } from "./SourceRepositoryControl";
import { SourceRepositoryList } from "./SourceRepositoryList";
import type { RepositoryRef } from "../domain/workbench";
import { SearchablePicker } from "../ui/SearchablePicker";
import {
  mutateSourceGroup,
  refreshSourceControl,
  type SourceGroupAction,
} from "../features/git/sourceControlActions";
import { Notice } from "../ui/Notice";
import { ResourceStateNotice } from "../ui/ResourceStateNotice";
import { RepositoryMutationNotice } from "./RepositoryMutationNotice";

export function SourceControlView() {
  const projectRoots = useWorkbenchStore((state) => state.project?.roots);
  const inventoryScope = useWorkbenchStore(
    (state) =>
      `${state.project?.id}\0${state.projectGeneration}\0${state.nativeTransitionEpoch}\0${state.projectTransitioning}`,
  );
  const rootStatuses = useWorkbenchStore((state) => state.repositories.roots);
  const repositoryRefs = useWorkbenchStore((state) => state.repositoryRefs);
  const repositorySummaries = useWorkbenchStore(
    (state) => state.repositorySummaries,
  );
  const discoveryTruncated = useWorkbenchStore(
    (state) => state.repositoryDiscoveryTruncated,
  );
  const selectedRepository = useWorkbenchStore(
    (state) => state.selectedRepository,
  );
  const selectedRepositoryStatus = useWorkbenchStore(
    (state) => state.selectedRepositoryStatus,
  );
  const inventoryPhase = useWorkbenchStore(
    (state) => state.repositoryInventoryPhase,
  );
  const statusLoading = useWorkbenchStore(
    (state) => state.repositoryStatusPhase === "loading",
  );
  const statusError = useWorkbenchStore(
    (state) => state.repositoryInventoryError || state.repositoryStatusError,
  );
  const selected = useWorkbenchStore((state) => state.selectedResource);
  const storeBusy = useWorkbenchStore(
    (state) =>
      state.repositoryRefreshing ||
      state.projectTransitioning ||
      !!state.repositoryMutation ||
      !!state.repositoryCommit ||
      !!state.repositoryCheckout ||
      !!state.repositoryRemote,
  );
  const mutationError = useWorkbenchStore(
    (state) => state.repositoryMutationError,
  );
  const checkoutError = useWorkbenchStore(
    (state) => state.repositoryCheckoutError,
  );
  const remoteError = useWorkbenchStore((state) => state.repositoryRemoteError);
  const mutateRepositoryFile = useWorkbenchStore(
    (state) => state.mutateRepositoryFile,
  );
  const openDiff = useWorkbenchStore((state) => state.openDiff);
  const [batchPending, setBatchPending] = useState(false);
  const controlsDisabled = batchPending || storeBusy;
  const nestedSelected =
    selectedRepository !== null && !isRootRepository(selectedRepository);
  const selectedKey = selectedRepository
    ? repositoryKey(selectedRepository)
    : null;
  const selectedRootStatus =
    selectedRepository === null
      ? null
      : nestedSelected
        ? selectedRepositoryStatus
        : rootRepositoryStatus(selectedRepository, rootStatuses);
  const selectedRepositories =
    selectedRepository === null
      ? rootStatuses
      : selectedRootStatus
        ? [selectedRootStatus]
        : [];

  useEffect(() => {
    if (inventoryScope) {
      void useWorkbenchStore.getState().loadRepositoryInventory();
    }
  }, [inventoryScope]);
  const rootInfo = useMemo(() => {
    const roots = projectRoots ?? [];
    const counts = new Map<string, number>();
    for (const root of roots) {
      counts.set(root.name, (counts.get(root.name) ?? 0) + 1);
    }
    return new Map(
      roots.map((root) => [
        root.id,
        {
          root,
          label:
            (counts.get(root.name) ?? 0) > 1
              ? `${root.name} (root ${root.ordinal + 1})`
              : root.name,
        },
      ]),
    );
  }, [projectRoots]);
  const repositoryOptions = useMemo(
    () =>
      repositoryRefs.map((ref) => {
        const info = rootInfo.get(ref.rootId);
        return {
          disabledReason:
            info?.root.availability === "unavailable"
              ? (info.root.message ?? "Repository root is unavailable.")
              : undefined,
          id: repositoryKey(ref),
          label: `${info?.label ?? "Root"} — ${ref.relativePath || "Repository root"}`,
        };
      }),
    [repositoryRefs, rootInfo],
  );
  const pickerDisabled = controlsDisabled || inventoryPhase === "loading";
  const pickRepository = useCallback(
    (ref: RepositoryRef) => {
      if (!pickerDisabled) {
        void useWorkbenchStore.getState().selectRepository(ref);
      }
    },
    [pickerDisabled],
  );
  const chooseRepository = useCallback(
    (key: string) => {
      const next = repositoryRefs.find((ref) => repositoryKey(ref) === key);
      if (next) pickRepository(next);
    },
    [pickRepository, repositoryRefs],
  );
  const listsFolderRepositories = repositorySummaries.length > 0;
  useEffect(() => {
    // Nested repositories have no change notifications; a folder of
    // repositories re-reads its list when the window regains focus.
    if (!listsFolderRepositories) return;
    const onFocus = () =>
      void useWorkbenchStore
        .getState()
        .loadRepositoryInventory({ background: true });
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [listsFolderRepositories]);

  return (
    <>
      <div className="sidebar__heading">
        <span>Source Control</span>
        {selectedRepositories.length === 0 ? (
          <button
            type="button"
            aria-label="Refresh Source Control"
            disabled={controlsDisabled}
            onClick={refreshSourceControl}
          >
            <RefreshCw size={14} aria-hidden="true" />
          </button>
        ) : null}
      </div>
      <div className="source-control-list">
        {listsFolderRepositories ? (
          <SourceRepositoryList
            refs={repositoryRefs}
            summaries={repositorySummaries}
            selected={selectedRepository}
            truncated={discoveryTruncated}
            disabled={pickerDisabled}
            onSelect={pickRepository}
          />
        ) : repositoryRefs.length > 1 ? (
          <div className="source-control-selector">
            <SearchablePicker
              ariaLabel="Select repository"
              candidates={repositoryOptions}
              disabled={pickerDisabled}
              onSelect={chooseRepository}
              selectedId={selectedKey}
            />
          </div>
        ) : null}
        {statusError ? (
          <Notice
            identity={`repository-status:${selectedKey ?? "all"}`}
            severity="blocking"
            message="Repository status is unavailable."
            details={statusError}
          />
        ) : inventoryPhase === "loading" || statusLoading ? (
          <ResourceStateNotice
            state="loading"
            title="Loading repository status"
          />
        ) : inventoryPhase === "ready" &&
          repositoryRefs.length === 0 &&
          // Root status can list a repository the inventory has not.
          !selectedRepositories.some((root) => root.state === "repository") ? (
          <ResourceStateNotice state="idle" title="No repositories found" />
        ) : null}
        {nestedSelected ? (
          <p className="sidebar__notice">
            Nested repository status is read-only in this beta.
          </p>
        ) : null}
        {mutationError ? (
          // Selection must not remount an old failure's live region.
          <RepositoryMutationNotice error={mutationError} />
        ) : null}
        {selectedRepositories.map((repository) => {
          const rootLabel = rootInfo.get(repository.rootId)?.label ?? "Root";
          const writable =
            repository.state === "repository" && !nestedSelected;
          const unavailable = repository.state === "unavailable";
          const runGroupAction = async (action: SourceGroupAction) => {
            if (controlsDisabled) return;
            setBatchPending(true);
            try {
              await mutateSourceGroup(repository, action);
            } finally {
              setBatchPending(false);
            }
          };
          return (
            <section className="source-root" key={repository.rootId}>
              <SourceRepositoryControl
                repository={repository}
                rootLabel={rootLabel}
                controlsDisabled={controlsDisabled}
                writable={writable}
                showName={
                  repositoryRefs.length > 1 || selectedRepositories.length > 1
                }
                onGroupAction={runGroupAction}
              />
              {[checkoutError, remoteError].map((error, index) =>
                error?.rootId === repository.rootId ? (
                  <p key={index} className="sidebar__error" role="alert">
                    {error.message}
                  </p>
                ) : null,
              )}
              {repository.message ? (
                <p
                  className={unavailable ? "sidebar__error" : "sidebar__notice"}
                  role={unavailable ? "alert" : undefined}
                >
                  {repository.message}
                </p>
              ) : null}
              <SourceChangeGroups
                changes={repository.changes}
                truncated={repository.truncated && !repository.message}
                onGroupAction={
                  writable && !repository.truncated ? runGroupAction : undefined
                }
                repository={selectedRepository ?? undefined}
                rootName={rootLabel}
                rebaseInProgress={repository.rebaseInProgress === true}
                cherryPickInProgress={repository.cherryPickInProgress === true}
                revertInProgress={repository.revertInProgress === true}
                selected={selected}
                controlsDisabled={controlsDisabled}
                mutateRepositoryFile={mutateRepositoryFile}
                openDiff={openDiff}
              />
            </section>
          );
        })}
      </div>
    </>
  );
}
