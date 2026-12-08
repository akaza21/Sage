import { lazy, Suspense, useId, useRef, useState } from "react";
import { dispatchPushRemote } from "../../app/workbenchReads";
import {
  dispatchFetchRemote,
  dispatchPullRepository,
} from "../state/sourceControlSelectors";
import type { RootRepositoryStatus } from "../../domain/repository";
import {
  canFetchRemote,
  canPushRemote,
  visibleRemotes,
} from "../../features/git";
import {
  sourceActionCandidates,
  type SourceGroupAction,
} from "../../features/git";
import { Ellipsis } from "../../ui/leanIcons";
import { MenuPopover } from "../../ui/MenuPopover";
import { ConfirmDialog } from "../../ui/ConfirmDialog";
const SourceBranchList = lazy(() =>
  import("../chrome/StatusBarDetails").then((module) => ({
    default: module.SourceBranchList,
  })),
);
const SourceCommitList = lazy(() =>
  import("../chrome/StatusBarDetails").then((module) => ({
    default: module.SourceCommitList,
  })),
);

export function SourceRepositoryMenu({
  repository,
  rootLabel,
  controlsDisabled,
  writable,
  onGroupAction,
}: {
  repository: RootRepositoryStatus;
  rootLabel: string;
  controlsDisabled: boolean;
  writable: boolean;
  onGroupAction: (action: SourceGroupAction) => void;
}) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const [discard, setDiscard] = useState(false);
  const [commits, setCommits] = useState(false);
  const locked = controlsDisabled || !writable;
  const item = (
    label: string,
    onClick: () => void,
    disabled?: boolean,
    close = true,
  ) => (
    <button
      className="menu-item"
      role="menuitem"
      type="button"
      disabled={disabled}
      onClick={() => {
        if (close) setOpen(false);
        onClick();
      }}
    >
      {label}
    </button>
  );
  return (
    <>
      <button
        ref={trigger}
        type="button"
        className="source-change__action"
        aria-label="More Source Control Actions"
        title="More Actions…"
        aria-haspopup="menu"
        aria-expanded={open}
        disabled={controlsDisabled}
        onClick={() => {
          setCommits(false);
          setOpen(!open);
        }}
      >
        <Ellipsis size={14} aria-hidden="true" />
      </button>
      {open ? (
        <MenuPopover
          className="menu-popover--editor"
          id={id}
          ariaLabel="Source Control actions"
          open
          triggerRef={trigger}
          onDismiss={() => setOpen(false)}
          role={commits ? "dialog" : "menu"}
        >
          {commits ? (
            <Suspense fallback={null}>
              <SourceCommitList
                rootLabel={rootLabel}
                commits={repository.recentCommits}
                truncated={repository.recentCommitsTruncated}
              />
            </Suspense>
          ) : (
            <>
              {writable ? (
                <Suspense fallback={null}>
                  <SourceBranchList
                    repository={repository}
                    rootLabel={rootLabel}
                    disabled={controlsDisabled}
                    triggerLabel="Branches…"
                    triggerRole="menuitem"
                  />
                </Suspense>
              ) : null}
              {item(
                "Pull",
                () => void dispatchPullRepository(repository.rootId),
                locked || !repository.upstream,
              )}
              {visibleRemotes(repository.remotes).map((remote) => (
                <div key={remote}>
                  {item(
                    `Fetch ${remote}`,
                    () => void dispatchFetchRemote(repository.rootId, remote),
                    locked || !canFetchRemote(repository, remote),
                  )}
                  {item(
                    `Push ${remote}`,
                    () => void dispatchPushRemote(repository.rootId, remote),
                    locked || !canPushRemote(repository, remote),
                  )}
                </div>
              ))}
              {sourceActionCandidates(repository.changes, "discard").length > 0
                ? item(
                    "Discard All Changes…",
                    () => setDiscard(true),
                    !writable ||
                      repository.truncated ||
                      repository.changes.length > 300,
                  )
                : null}
              {item("Recent commits…", () => setCommits(true), false, false)}
            </>
          )}
        </MenuPopover>
      ) : null}
      {discard ? (
        <ConfirmDialog
          title="Discard all changes?"
          description="Discard all safe unstaged changes in this repository? This cannot be undone. Staged and untracked files are preserved."
          confirmLabel="Discard All Changes"
          onCancel={() => setDiscard(false)}
          onConfirm={() => {
            setDiscard(false);
            onGroupAction("discard");
          }}
        />
      ) : null}
    </>
  );
}
