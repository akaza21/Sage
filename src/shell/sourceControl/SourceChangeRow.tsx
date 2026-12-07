import { memo, useId, useRef, useState } from "react";
import {
  isConflictedChange,
  isSafeDiscardChange,
} from "../../domain/gitMutation";
import { isRootRepository } from "../../domain/repository";
import type {
  FileChange,
  GitFileMutationAction,
  RepositoryRef,
} from "../../domain/repository";
import type { ResourceRef } from "../../domain/resource";
import { sourceChangeStatusChip } from "../../features/git/conflictPresentation";
import { FileText, Plus, RotateCcw } from "../../ui/leanIcons";
import { lucideIcon } from "../../ui/leanIconCore";
import { FileKindIcon } from "../../features/files/shell";

export const Minus = /* @__PURE__ */ lucideIcon("minus", ["M5 12h14"]);

interface SourceChangeRowProps {
  change: FileChange;
  stagedGroup?: boolean;
  repository: RepositoryRef | undefined;
  rootName: string;
  isSelected: boolean;
  controlsDisabled: boolean;
  mutateRepositoryFile: (
    resource: ResourceRef,
    action: GitFileMutationAction,
    discardConfirmed?: boolean,
  ) => Promise<boolean>;
  openDiff: (
    resource: ResourceRef,
    repository?: RepositoryRef,
  ) => Promise<void>;
  /** Passed in so 300 rows share one store subscription. */
  openFile: (resource: ResourceRef) => Promise<void>;
}

export const SourceChangeRow = memo(function SourceChangeRow({
  change,
  stagedGroup = false,
  repository,
  rootName,
  isSelected,
  controlsDisabled,
  mutateRepositoryFile,
  openDiff,
  openFile,
}: SourceChangeRowProps) {
  const [confirmingDiscard, setConfirmingDiscard] = useState(false);
  const discardTriggerRef = useRef<HTMLButtonElement>(null);
  const discardWarningId = useId();
  const conflicted = isConflictedChange(change);
  const displayChange = stagedGroup
    ? { ...change, worktreeStatus: "unchanged" as const }
    : change;
  const readOnly = repository !== undefined && !isRootRepository(repository);
  const status = stagedGroup ? change.indexStatus : change.worktreeStatus;
  const canToggleStage =
    !readOnly && !conflicted && status !== "unchanged" && status !== "unknown";
  const canDiscard = !stagedGroup && !readOnly && isSafeDiscardChange(change);
  const path = change.resource.relativePath;
  const inRoot = `${path} in ${rootName}`;
  const confirmDiscardLabel = `Confirm discard of ${inRoot}`;
  const slash = path.lastIndexOf("/");
  const name = path.slice(slash + 1);
  const folder = slash < 0 ? "" : path.slice(0, slash);
  const cancelDiscard = () => {
    setConfirmingDiscard(false);
    queueMicrotask(() => discardTriggerRef.current?.focus());
  };

  return (
    <div
      className={`source-change-row ${
        confirmingDiscard ? "source-change-row--confirming" : ""
      }`}
      data-selected={isSelected || undefined}
    >
      <button
        className={`source-change ${
          isSelected ? "source-change--selected" : ""
        }${conflicted ? " source-change--conflicted" : ""}`}
        type="button"
        aria-label={`Open diff for ${path}`}
        aria-current={isSelected ? "true" : undefined}
        onClick={() => void openDiff(change.resource, repository)}
      >
        <FileKindIcon path={path} />
        <span className="source-change__name" title={path}>
          {name}
        </span>
        <span className="source-change__folder" title={folder}>
          {folder}
        </span>
      </button>
      {confirmingDiscard && canDiscard ? (
        <div
          className="source-change__discard-confirmation"
          role="group"
          aria-label={confirmDiscardLabel}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.preventDefault();
              event.stopPropagation();
              cancelDiscard();
            }
          }}
        >
          <span id={discardWarningId}>
            Discard unstaged changes to {inRoot}? This cannot be undone.
          </span>
          <span className="source-change__confirmation-actions">
            <button
              className="source-change__confirmation-button source-change__confirmation-button--danger"
              type="button"
              aria-label={confirmDiscardLabel}
              aria-describedby={discardWarningId}
              disabled={controlsDisabled}
              onClick={() => {
                setConfirmingDiscard(false);
                void mutateRepositoryFile(change.resource, "discard", true);
              }}
            >
              Discard
            </button>
            <button
              className="source-change__confirmation-button"
              type="button"
              aria-label={`Cancel discard of ${inRoot}`}
              aria-describedby={discardWarningId}
              autoFocus
              onClick={cancelDiscard}
            >
              Cancel
            </button>
          </span>
        </div>
      ) : (
        <span className="source-change__actions">
          {!readOnly && conflicted
            ? (
                [
                  ["ours", "Ours", "keepOurs"],
                  ["theirs", "Theirs", "keepTheirs"],
                ] as const
              ).map(([side, label, action]) => (
                <button
                  key={action}
                  className="source-change__resolve"
                  type="button"
                  aria-label={`Keep ${side} for ${inRoot}`}
                  title={`Keep ${side}`}
                  disabled={controlsDisabled}
                  onClick={() =>
                    void mutateRepositoryFile(change.resource, action)
                  }
                >
                  {label}
                </button>
              ))
            : null}
          <span className="source-change__row-actions">
            <button
              className="source-change__action"
              type="button"
              aria-label={`Open file ${path}`}
              title="Open File"
              onClick={() => void openFile(change.resource)}
            >
              <FileText size={14} aria-hidden="true" />
            </button>
            {canDiscard ? (
              <button
                className="source-change__action"
                type="button"
                aria-label={`Discard unstaged changes to ${inRoot}`}
                title="Discard unstaged changes"
                ref={discardTriggerRef}
                disabled={controlsDisabled}
                onClick={() => setConfirmingDiscard(true)}
              >
                <RotateCcw size={14} aria-hidden="true" />
              </button>
            ) : null}
            {canToggleStage ? (
              <button
                className="source-change__action"
                type="button"
                aria-label={`${stagedGroup ? "Unstage" : "Stage"} ${inRoot}`}
                title={`${stagedGroup ? "Unstage" : "Stage"} file`}
                disabled={controlsDisabled}
                onClick={() =>
                  void mutateRepositoryFile(
                    change.resource,
                    stagedGroup ? "unstage" : "stage",
                  )
                }
              >
                {stagedGroup ? (
                  <Minus size={14} aria-hidden="true" />
                ) : (
                  <Plus size={14} aria-hidden="true" />
                )}
              </button>
            ) : null}
          </span>
        </span>
      )}
      <span
        className={`source-change__status source-change__status--${status}${conflicted ? " source-change__status--conflict" : ""}`}
      >
        {sourceChangeStatusChip(displayChange)}
      </span>
    </div>
  );
});
