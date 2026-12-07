import { type ReactNode } from "react";
import { ChevronRight, X } from "../../ui/leanIcons";

import {
  findReviewFile,
  openReviewFileDiff,
  reviewFilesForScope,
  useEditorReviewScopeStore,
  type EditorReviewFile,
  type EditorReviewScope,
  type EditorReviewSession,
} from "../../app/editor/editorReviewScopeStore";
import { useWorkbenchStore } from "../../app/store";
import { resourceKey, sameResource } from "../../domain/resourceIdentity";
import type {
  RepositoryRef,
  RootRepositoryStatus,
} from "../../domain/repository";
import type { ResourceRef } from "../../domain/resource";
import { FileKindIcon } from "../../features/files/shell";

export interface ScopedSourceControlState {
  active: boolean;
  scope: EditorReviewScope;
  filterChanges: (
    repository: RootRepositoryStatus,
  ) => RootRepositoryStatus["changes"];
  renderExtra: (
    repository: RootRepositoryStatus,
    liveCount: number,
  ) => ReactNode;
  openDiff: (
    resource: ResourceRef,
    repository?: RepositoryRef,
  ) => Promise<void>;
}

function partitionScopedRepository(
  session: EditorReviewSession,
  repository: RootRepositoryStatus,
): {
  liveChanges: RootRepositoryStatus["changes"];
  committedFiles: readonly EditorReviewFile[];
} {
  if (session.scope === "allGit") {
    return { liveChanges: repository.changes, committedFiles: [] };
  }
  const scoped = reviewFilesForScope(session, session.scope);
  const scopedKeys = new Set(scoped.map((file) => resourceKey(file.resource)));
  const liveChanges = repository.changes.filter((c) =>
    scopedKeys.has(resourceKey(c.resource)),
  );
  const liveKeys = new Set(liveChanges.map((c) => resourceKey(c.resource)));
  const committedFiles = scoped.filter(
    (f) =>
      f.resource.rootId === repository.rootId &&
      !liveKeys.has(resourceKey(f.resource)) &&
      Boolean(f.committedInTurn || f.diffRef),
  );
  return { liveChanges, committedFiles };
}

export function ScopedSourceControlHost({
  projectId,
  selectedRepositories,
  selected,
  openDiff,
  children,
}: {
  projectId: string | null;
  selectedRepositories: readonly RootRepositoryStatus[];
  selected: ResourceRef | null;
  openDiff: (
    resource: ResourceRef,
    repository?: RepositoryRef,
  ) => Promise<void>;
  children: (state: ScopedSourceControlState) => ReactNode;
}) {
  const { session, setScope, setActivePath } = useEditorReviewScopeStore();
  const activeSession =
    session && projectId && session.projectId === projectId ? session : null;

  const turnCount = activeSession
    ? reviewFilesForScope(activeSession, "thisTurn").length
    : 0;
  const chatCount = activeSession
    ? reviewFilesForScope(activeSession, "thisChat").length
    : 0;
  const allGitCount = selectedRepositories.reduce(
    (total, repo) => total + Math.min(repo.changes.length, 300),
    0,
  );

  const openScopedDiff = async (
    resource: ResourceRef,
    repository?: RepositoryRef,
  ) => {
    if (activeSession) {
      setActivePath(resource.relativePath);
      if (activeSession.scope !== "allGit") {
        const match = findReviewFile(activeSession, resource);
        if (match?.diffRef) return openReviewFileDiff(match);
      }
    }
    await openDiff(resource, repository);
  };

  const openCommitted = (file: EditorReviewFile) => {
    if (file.diffRef) return void openReviewFileDiff(file);
    setActivePath(file.resource.relativePath);
    void useWorkbenchStore.getState().openFile(file.resource);
  };

  const filterChanges = (repository: RootRepositoryStatus) =>
    activeSession
      ? partitionScopedRepository(activeSession, repository).liveChanges
      : repository.changes;

  const renderExtra = (repository: RootRepositoryStatus, liveCount: number) => {
    if (!activeSession || activeSession.scope === "allGit") return null;
    const { committedFiles } = partitionScopedRepository(
      activeSession,
      repository,
    );
    if (committedFiles.length > 0) {
      return (
        <details
          className="source-change-group source-change-group--committed"
          open
        >
          <summary>
            <ChevronRight size={14} aria-hidden="true" />
            <span>Committed in turn</span>
            <span className="source-change-group__count">
              {committedFiles.length}
            </span>
          </summary>
          {committedFiles.slice(0, 300).map((item) => {
            const path = item.resource.relativePath;
            const slash = path.lastIndexOf("/");
            const dir = slash < 0 ? "" : path.slice(0, slash);
            const isSelected = sameResource(selected, item.resource);
            return (
              <div
                key={resourceKey(item.resource)}
                className="source-change-row source-change-row--committed"
                data-selected={isSelected || undefined}
              >
                <button
                  className={`source-change${isSelected ? " source-change--selected" : ""}`}
                  type="button"
                  aria-label={`Open committed change ${path}`}
                  aria-current={isSelected ? "true" : undefined}
                  onClick={() => openCommitted(item)}
                >
                  <FileKindIcon path={path} />
                  <span className="source-change__name" title={path}>
                    {path.slice(slash + 1)}
                  </span>
                  <span className="source-change__folder" title={dir}>
                    {dir}
                  </span>
                </button>
                <span className="scm-committed-badge" title="Committed in turn">
                  Committed
                </span>
              </div>
            );
          })}
        </details>
      );
    }
    if (liveCount === 0) {
      return (
        <p className="scm-scope-empty">
          No changes in this scope.{" "}
          <button
            type="button"
            className="scm-scope-empty__action"
            onClick={() => setScope("allGit")}
          >
            Show All Git
          </button>
        </p>
      );
    }
    return null;
  };

  return (
    <>
      {activeSession ? (
        <div
          className="scm-scope-bar"
          role="region"
          aria-label="Review changes filter"
        >
          <div
            className="scm-scope-bar__pills"
            role="group"
            aria-label="Source Control scope"
          >
            {(
              [
                ["thisTurn", "This turn", turnCount],
                ["thisChat", "This chat", chatCount],
                ["allGit", "All Git", allGitCount],
              ] as const
            ).map(([id, label, count]) => {
              const active = activeSession.scope === id;
              return (
                <button
                  key={id}
                  type="button"
                  className={`scm-scope-bar__pill${active ? " scm-scope-bar__pill--active" : ""}`}
                  aria-pressed={active}
                  onClick={() => setScope(id)}
                >
                  <span>{label}</span>
                  <span className="scm-scope-bar__count">({count})</span>
                </button>
              );
            })}
          </div>
          <button
            type="button"
            className="scm-scope-bar__clear"
            aria-label="Clear review filter"
            title="Clear review filter and show all Git changes"
            disabled={activeSession.scope === "allGit"}
            onClick={() => setScope("allGit")}
          >
            <X size={13} aria-hidden="true" />
          </button>
        </div>
      ) : null}
      {children({
        active: Boolean(activeSession),
        scope: activeSession?.scope ?? "allGit",
        filterChanges,
        renderExtra,
        openDiff: openScopedDiff,
      })}
    </>
  );
}
