import { useCallback, useMemo, useState, type ReactNode } from "react";
import { ChevronRight, X } from "../ui/leanIcons";

import {
  clearEditorReviewSession,
  findReviewFile,
  openReviewFileDiff,
  reviewFilesForScope,
  useEditorReviewScopeStore,
  type EditorReviewFile,
  type EditorReviewScope,
  type EditorReviewSession,
} from "../app/editorReviewScopeStore";
import { useWorkbenchStore } from "../app/store";
import { resourceKey, sameResource } from "../domain/resourceIdentity";
import type {
  RepositoryRef,
  ResourceRef,
  RootRepositoryStatus,
} from "../domain/workbench";
import { FileKindIcon } from "../features/files/FileKindIcon";

export interface SourceControlScopeBarProps {
  scope: EditorReviewScope;
  turnCount: number;
  chatCount: number;
  allGitCount: number;
  onScopeChange: (scope: EditorReviewScope) => void;
  onClear: () => void;
}

export function SourceControlScopeBar({
  scope,
  turnCount,
  chatCount,
  allGitCount,
  onScopeChange,
  onClear,
}: SourceControlScopeBarProps) {
  const scopes: readonly {
    id: EditorReviewScope;
    label: string;
    count: number;
  }[] = [
    { id: "thisTurn", label: "This turn", count: turnCount },
    { id: "thisChat", label: "This chat", count: chatCount },
    { id: "allGit", label: "All Git", count: allGitCount },
  ];

  return (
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
        {scopes.map((item) => {
          const active = scope === item.id;
          return (
            <button
              key={item.id}
              type="button"
              className={`scm-scope-bar__pill${active ? " scm-scope-bar__pill--active" : ""}`}
              aria-pressed={active}
              onClick={() => onScopeChange(item.id)}
            >
              <span>{item.label}</span>
              <span className="scm-scope-bar__count">({item.count})</span>
            </button>
          );
        })}
      </div>
      <button
        type="button"
        className="scm-scope-bar__clear"
        aria-label="Clear review filter"
        title="Exit review filter and show all Git changes"
        onClick={onClear}
      >
        <X size={13} aria-hidden="true" />
      </button>
    </div>
  );
}

function CommittedInTurnGroup({
  items,
  selected,
  onOpen,
}: {
  items: readonly EditorReviewFile[];
  selected: ResourceRef | null;
  onOpen: (item: EditorReviewFile) => void;
}) {
  const [expanded, setExpanded] = useState(true);
  if (items.length === 0) return null;
  return (
    <details
      className="source-change-group source-change-group--committed"
      open={expanded}
      onToggle={(event) => setExpanded(event.currentTarget.open)}
    >
      <summary>
        <ChevronRight size={14} aria-hidden="true" />
        <span>Committed in turn</span>
        <span className="source-change-group__count">{items.length}</span>
      </summary>
      {expanded
        ? items.slice(0, 300).map((item) => {
            const path = item.resource.relativePath;
            const slash = path.lastIndexOf("/");
            const name = path.slice(slash + 1);
            const folder = slash < 0 ? "" : path.slice(0, slash);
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
                  onClick={() => onOpen(item)}
                >
                  <FileKindIcon path={path} />
                  <span className="source-change__name" title={path}>
                    {name}
                  </span>
                  <span className="source-change__folder" title={folder}>
                    {folder}
                  </span>
                </button>
                <span className="scm-committed-badge" title="Committed in turn">
                  Committed
                </span>
              </div>
            );
          })
        : null}
    </details>
  );
}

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
  const liveChanges = repository.changes.filter((change) =>
    scopedKeys.has(resourceKey(change.resource)),
  );
  const liveKeys = new Set(
    repository.changes.map((change) => resourceKey(change.resource)),
  );
  const committedFiles: EditorReviewFile[] = [];
  for (const file of scoped) {
    if (file.resource.rootId !== repository.rootId) continue;
    if (liveKeys.has(resourceKey(file.resource))) continue;
    if (file.committedInTurn || file.diffRef) {
      committedFiles.push(file);
    }
  }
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
  const session = useEditorReviewScopeStore((state) => state.session);
  const setScope = useEditorReviewScopeStore((state) => state.setScope);
  const setActivePath = useEditorReviewScopeStore(
    (state) => state.setActivePath,
  );
  const activeSession =
    session && projectId && session.projectId === projectId ? session : null;

  const turnCount = useMemo(
    () =>
      activeSession ? reviewFilesForScope(activeSession, "thisTurn").length : 0,
    [activeSession],
  );
  const chatCount = useMemo(
    () =>
      activeSession ? reviewFilesForScope(activeSession, "thisChat").length : 0,
    [activeSession],
  );
  const allGitCount = useMemo(
    () =>
      selectedRepositories.reduce(
        (total, repo) => total + Math.min(repo.changes.length, 300),
        0,
      ),
    [selectedRepositories],
  );

  const openScopedDiff = useCallback(
    async (resource: ResourceRef, repository?: RepositoryRef) => {
      if (activeSession) {
        setActivePath(resource.relativePath);
        if (activeSession.scope !== "allGit") {
          const match = findReviewFile(activeSession, resource);
          if (match?.diffRef) {
            await openReviewFileDiff(match);
            return;
          }
        }
      }
      await openDiff(resource, repository);
    },
    [activeSession, openDiff, setActivePath],
  );

  const openCommitted = useCallback(
    (file: EditorReviewFile) => {
      if (file.diffRef) {
        void openReviewFileDiff(file);
        return;
      }
      setActivePath(file.resource.relativePath);
      void useWorkbenchStore.getState().openFile(file.resource);
    },
    [setActivePath],
  );

  const filterChanges = useCallback(
    (repository: RootRepositoryStatus) =>
      activeSession
        ? partitionScopedRepository(activeSession, repository).liveChanges
        : repository.changes,
    [activeSession],
  );

  const renderExtra = useCallback(
    (repository: RootRepositoryStatus, liveCount: number) => {
      if (!activeSession || activeSession.scope === "allGit") return null;
      const { committedFiles } = partitionScopedRepository(
        activeSession,
        repository,
      );
      if (committedFiles.length > 0) {
        return (
          <CommittedInTurnGroup
            items={committedFiles}
            selected={selected}
            onOpen={openCommitted}
          />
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
    },
    [activeSession, openCommitted, selected, setScope],
  );

  return (
    <>
      {activeSession ? (
        <SourceControlScopeBar
          scope={activeSession.scope}
          turnCount={turnCount}
          chatCount={chatCount}
          allGitCount={allGitCount}
          onScopeChange={setScope}
          onClear={clearEditorReviewSession}
        />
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
