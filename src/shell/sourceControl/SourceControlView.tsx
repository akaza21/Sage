import type { RepositoryMutationError } from "../../features/git/state/repositoryMutationSlice";
import { resourceKey } from "../../domain/resourceIdentity";
import { useCallback, useEffect, useMemo, useState } from "react";
import { RefreshCw } from "../../ui/leanIcons";

import { useWorkbenchStore } from "../../app/store";
import {
  isRootRepository,
  repositoryKey,
  rootRepositoryStatus,
} from "../../domain/repository";
import { SourceChangeGroups } from "./SourceChangeGroups";
import { SourceRepositoryControl } from "./SourceRepositoryControl";
import { SourceRepositoryList } from "./SourceRepositoryList";
import type {
  RepositoryRef,
  RootRepositoryStatus,
} from "../../domain/workbench";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
import { SearchablePicker } from "../../ui/SearchablePicker";
import {
  mutateSourceGroup,
  refreshSourceControl,
  type SourceGroupAction,
} from "../../features/git/sourceControlActions";
import { Notice } from "../../ui/Notice";
import { ResourceStateNotice } from "../../ui/ResourceStateNotice";

import type { ScopedSourceControlState } from "./SourceControlScopeBar";

const loadScopedSourceControl = () =>
  import("../chrome/editorReviewLazy").then(({ ScopedSourceControlHost }) => ({
    default: ScopedSourceControlHost,
  }));

export function SourceControlView() {
  const projectId = useWorkbenchStore((state) => state.project?.id ?? null);
  const projectRoots = useWorkbenchStore((state) => state.project?.roots);
  const [reviewActive, setReviewActive] = useState(
    () =>
      typeof document !== "undefined" &&
      Boolean(document.documentElement.dataset.editorReview),
  );
  useEffect(() => {
    const sync = () =>
      setReviewActive(Boolean(document.documentElement.dataset.editorReview));
    window.addEventListener("sage:editor-review-change", sync);
    return () => window.removeEventListener("sage:editor-review-change", sync);
  }, []);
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
  const { mutateRepositoryFile, openDiff } = useWorkbenchStore.getState();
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

  const runGroupActionFor = useCallback(
    async (repository: RootRepositoryStatus, action: SourceGroupAction) => {
      if (controlsDisabled) return;
      setBatchPending(true);
      try {
        await mutateSourceGroup(repository, action);
      } finally {
        setBatchPending(false);
      }
    },
    [controlsDisabled],
  );
  const renderRepositories = (scoped?: ScopedSourceControlState) =>
    selectedRepositories.map((repository) => {
      const rootLabel = rootInfo.get(repository.rootId)?.label ?? "Root";
      const writable = repository.state === "repository" && !nestedSelected;
      const unavailable = repository.state === "unavailable";
      const liveChanges = scoped
        ? scoped.filterChanges(repository)
        : repository.changes;
      const effectiveRepo =
        scoped?.active && scoped.scope !== "allGit"
          ? { ...repository, changes: liveChanges }
          : repository;
      const runGroupAction = (action: SourceGroupAction) =>
        runGroupActionFor(effectiveRepo, action);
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
          {[
            { id: "checkout", failure: checkoutError },
            { id: "remote", failure: remoteError },
          ].map(({ id, failure }) =>
            failure?.rootId === repository.rootId ? (
              <p key={id} className="sidebar__error" role="alert">
                {failure.message}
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
            changes={liveChanges}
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
            openDiff={scoped ? scoped.openDiff : openDiff}
          />
          {scoped?.renderExtra(repository, liveChanges.length)}
        </section>
      );
    });
  const stockSections = renderRepositories();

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
        {reviewActive ? (
          <LazyModuleBoundary
            label="Review filter"
            load={loadScopedSourceControl}
            fallback={stockSections}
            render={(ScopedHost) => (
              <ScopedHost
                projectId={projectId}
                selectedRepositories={selectedRepositories}
                selected={selected}
                openDiff={openDiff}
              >
                {renderRepositories}
              </ScopedHost>
            )}
          />
        ) : (
          stockSections
        )}
      </div>
    </>
  );
}

/** One explanation of a failed Git file action, above the repository list. */
function RepositoryMutationNotice({
  error,
}: {
  error: RepositoryMutationError;
}) {
  const path = error.resource.relativePath;
  const { action, kind } = error;
  const detail =
    kind === "containment"
      ? `containment blocked ${action} for ${path}`
      : kind === "effectUnknown"
        ? `could not confirm ${action} for ${path}`
        : `could not ${action} ${path}`;
  return (
    <Notice
      identity={`repository-mutation:${resourceKey(error.resource)}:${action}`}
      severity="blocking"
      message={`Source Control ${detail}.`}
      details={error.message}
      onDismiss={() =>
        useWorkbenchStore.getState().clearRepositoryMutationError()
      }
    />
  );
}
