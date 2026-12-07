import { useEffect, useRef, useState } from "react";
import { useChatWorkbench } from "../state/selectors";
import { useColdOpen } from "../../../ui/coldOpen";
import { GitBranch } from "../../../ui/leanIcons";
import {
  preloadWorkbenchBranchList,
  WorkbenchSourceBranchList,
} from "../../../shared/state/workbenchSlots";
import { useOpenProject } from "../../../app/workbenchReads";
import { useGitStatus } from "../../git";

export function ComposerBranchChip({
  disabled: submissionBusy,
  activeTurn = false,
}: {
  disabled: boolean;
  activeTurn?: boolean;
}) {
  const project = useOpenProject();
  const repositories = useGitStatus();
  const targetId = useChatWorkbench((state) => {
    const draft = state.agentCenter === "draft" ? state.newChatDraft : null;
    return draft
      ? draft.targetProjectId === undefined
        ? draft.projectId
        : draft.targetProjectId
      : state.project?.isInternal
        ? null
        : state.project?.id;
  });
  const busy = useChatWorkbench(
    (state) =>
      state.projectTransitioning ||
      state.repositoryRefreshing ||
      !!state.repositoryCheckout ||
      !!state.repositoryMutation ||
      !!state.repositoryCommit ||
      !!state.repositoryRemote,
  );
  // Git commands are scoped to the loaded project. Never show that project's
  // branch as if it belonged to a draft targeting another project.
  const root = project && project.id === targetId ? project.roots[0] : null;
  const repository = repositories.roots.find(
    (entry) => entry.rootId === root?.id,
  );
  const [loadState, setLoadState] = useState<"idle" | "requested" | "failed">(
    "idle",
  );
  const [open, setOpen] = useState(false);
  // The branch menu module is imported on first open. Until it resolves, the
  // pending menu dismisses like a loaded one and does not pull focus back from
  // wherever the user moved it.
  const [ready, setReady] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const cold = loadState === "requested" && !ready;
  const coldOpen = useColdOpen({
    dismiss: () => setOpen(false),
    loaded: !cold,
    open,
    triggerRef: trigger,
  });
  const { focusMoved } = coldOpen;
  useEffect(() => {
    if (!cold) return;
    let live = true;
    preloadWorkbenchBranchList().then(
      () => {
        if (!live) return;
        if (focusMoved()) setOpen(false);
        setReady(true);
      },
      () => {
        if (!live) return;
        setOpen(false);
        setLoadState("failed");
      },
    );
    return () => {
      live = false;
    };
  }, [cold, focusMoved]);
  if (repository?.state !== "repository" || !root) return null;
  const disabled = submissionBusy || activeTurn || busy;
  const title = activeTurn
    ? "Can't switch branches while the agent is working"
    : loadState === "failed"
      ? "Couldn't load branches. Click to retry."
      : undefined;
  const label = (
    <>
      <GitBranch size={14} aria-hidden="true" />
      <span className="searchable-picker__trigger-label">
        {repository.branch ?? "Repository"}
      </span>
    </>
  );
  const request = () => {
    setLoadState("requested");
    setOpen(true);
  };
  const fallback = (
    <button
      ref={trigger}
      type="button"
      className="searchable-picker__trigger searchable-picker__trigger--plain"
      aria-label={`${loadState === "failed" ? "Retry loading branches" : "Switch branch"} in ${root.name}`}
      aria-haspopup="listbox"
      aria-expanded={open && !disabled}
      title={title}
      disabled={disabled}
      onClick={() => (open ? setOpen(false) : request())}
      onKeyUp={coldOpen.onKeyUp}
      onKeyDown={(event) => {
        if (coldOpen.onKeyDown(event)) return;
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          request();
        }
      }}
    >
      {label}
    </button>
  );
  return (
    <div className="composer-branch" title={title}>
      {loadState === "requested" && ready ? (
        <WorkbenchSourceBranchList
          key={`${project?.id}:${root.id}`}
          repository={repository}
          rootLabel={root.name}
          disabled={disabled}
          stateTitle={title}
          triggerClassName="composer-branch__trigger"
          triggerLabel={label}
          manageBranches={false}
          open={open}
          onOpenChange={setOpen}
          fallback={fallback}
          onLoadFailed={() => {
            setOpen(false);
            setLoadState("failed");
          }}
        />
      ) : (
        fallback
      )}
    </div>
  );
}
