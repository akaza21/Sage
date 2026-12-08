import {
  dispatchLoadRepositoryInventory,
  dispatchOpenDiff,
  useOpenProjectId,
  useOpenProjectRoots,
  useSelectedRepository,
  useSelectedRepositoryStatus,
  useSelectedResource,
} from "../../app/workbenchReads";
import type { RepositoryMutationError } from "../../features/git";
import { resourceKey } from "../../domain/resourceIdentity";
import { useCallback, useEffect, useMemo, useState } from "react";
import { RefreshCw } from "../../ui/leanIcons";

import { useRepositoryMutationError } from "../state/editorSelectors";
import {
  useRepositoryCheckoutError,
  useRepositoryControlsBusy,
} from "../state/railLazySelectors";
import {
  dispatchMutateRepositoryFile,
  useRepositoryDiscoveryTruncated,
  useRepositoryInventoryPhase,
  useRepositoryInventoryScope,
  useRepositoryRefs,
  useRepositoryRemoteError,
  useRepositoryRootStatuses,
  useRepositoryStatusError,
  useRepositoryStatusLoading,
  useRepositorySummaries,
  dispatchClearRepositoryMutationError,
  dispatchSelectRepository,
  refreshSourceControl,
} from "../state/sourceControlSelectors";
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
} from "../../domain/repository";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
import { SearchablePicker } from "../../ui/SearchablePicker";
import { mutateSourceGroup, type SourceGroupAction } from "../../features/git";
import { Notice } from "../../ui/Notice";
import { ResourceStateNotice } from "../../ui/ResourceStateNotice";

import type { ScopedSourceControlState } from "./SourceControlScopeBar";

const loadScopedSourceControl = () =>
  import("../chrome/editorReviewLazy").then(({ ScopedSourceControlHost }) => ({
    default: ScopedSourceControlHost,
  }));

export function SourceControlView() {
  const projectId = useOpenProjectId();
  const projectRoots = useOpenProjectRoots();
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
  const inventoryScope = useRepositoryInventoryScope();
  const rootStatuses = useRepositoryRootStatuses();
  const repositoryRefs = useRepositoryRefs();
  const repositorySummaries = useRepositorySummaries();
  const discoveryTruncated = useRepositoryDiscoveryTruncated();
  const selectedRepository = useSelectedRepository();
  const selectedRepositoryStatus = useSelectedRepositoryStatus();
  const inventoryPhase = useRepositoryInventoryPhase();
  const statusLoading = useRepositoryStatusLoading();
  const statusError = useRepositoryStatusError();
  const selected = useSelectedResource();
  const storeBusy = useRepositoryControlsBusy();
  const mutationError = useRepositoryMutationError();
  const checkoutError = useRepositoryCheckoutError();
  const remoteError = useRepositoryRemoteError();
  const mutateRepositoryFile = dispatchMutateRepositoryFile;
  const openDiff = dispatchOpenDiff;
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
      void dispatchLoadRepositoryInventory();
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
        void dispatchSelectRepository(ref);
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
      void dispatchLoadRepositoryInventory({ background: true });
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
      onDismiss={() => dispatchClearRepositoryMutationError()}
    />
  );
}
