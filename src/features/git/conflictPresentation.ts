import { isConflictedChange } from "../../domain/gitMutation";
import type { FileChange, GitFileState } from "../../domain/repository";

const STATUS_CHIPS: Record<GitFileState, string> = {
  unchanged: "",
  modified: "M",
  typeChanged: "T",
  added: "A",
  deleted: "D",
  renamed: "R",
  copied: "C",
  conflicted: "Conflict",
  untracked: "U",
  unknown: "?",
};

export function visibleChangeStatus(change: FileChange): GitFileState {
  return change.worktreeStatus !== "unchanged"
    ? change.worktreeStatus
    : change.indexStatus;
}

export function sourceChangeStatusChip(change: FileChange): string {
  return STATUS_CHIPS[
    isConflictedChange(change) ? "conflicted" : visibleChangeStatus(change)
  ];
}

export function conflictGroupLabel(progress: {
  rebaseInProgress?: boolean;
  cherryPickInProgress?: boolean;
  revertInProgress?: boolean;
}): string {
  const kinds = [
    progress.rebaseInProgress === true && "Rebase",
    progress.cherryPickInProgress === true && "Cherry-pick",
    progress.revertInProgress === true && "Revert",
  ].filter(Boolean);
  return kinds.length === 1 ? (kinds[0] as string) : "Conflicts";
}

export function partitionSourceChanges(changes: readonly FileChange[]): {
  conflicts: FileChange[];
  others: FileChange[];
} {
  const conflicts: FileChange[] = [];
  const others: FileChange[] = [];
  for (const change of changes) {
    (isConflictedChange(change) ? conflicts : others).push(change);
  }
  return { conflicts, others };
}
