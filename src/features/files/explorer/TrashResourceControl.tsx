import { Trash2 } from "../../../ui/leanIcons";
import { useContext, type FormEvent, type RefObject } from "react";

import {
  useResourceTrashError,
  useResourceTrashInFlight,
} from "../state/selectors";
import type { TrashResourceKind } from "../../../domain/project";
import type { ResourceRef } from "../../../domain/resource";
import { trashName } from "../state/resourceTrashSlice";
import {
  useExplorerActionDialog,
  useResourceHasOpenTab,
} from "./explorerActionDialogController";
import { ExplorerReleasesOpenFiles } from "../../../shared/state/workbenchSlots";
import { ResourceInlineForm } from "./ResourceInlineForm";
import {
  dispatchClearResourceTrashError,
  dispatchTrashProjectResource,
  useProjectTransitioning,
} from "../../../app/workbenchReads";

interface TrashResourceControlProps {
  source: ResourceRef | null;
  kind: TrashResourceKind | null;
  rootName: string | null;
  returnFocusRef: RefObject<HTMLButtonElement | null>;
  onDialogOpen: () => void;
}

export function TrashResourceControl({
  source,
  kind,
  rootName,
  returnFocusRef,
  onDialogOpen,
}: TrashResourceControlProps) {
  const projectTransitioning = useProjectTransitioning();
  const inFlight = useResourceTrashInFlight();
  const nativeError = useResourceTrashError();
  const clearError = dispatchClearResourceTrashError;
  const releasesOpenFile =
    useContext(ExplorerReleasesOpenFiles) && kind === "file";
  const sourceOpen = useResourceHasOpenTab(
    source,
    true,
    releasesOpenFile,
    true,
  );
  const dialog = useExplorerActionDialog({
    clearError,
    inFlight,
    returnFocusRef,
  });

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!dialog.target || inFlight) return;
    await dialog.runWithTarget((target) => {
      const trash = dispatchTrashProjectResource;
      return releasesOpenFile && target.kind === "file"
        ? trash(target.source, target.kind, true)
        : trash(target.source, target.kind);
    });
  };

  const moveLabel = `Move to ${trashName()}`;
  const displayTarget =
    dialog.target ?? (source && kind ? { source, kind } : null);
  const resourceLabel =
    displayTarget?.kind === "emptyFolder" ? "empty folder" : "file";
  const path = displayTarget
    ? `${rootName ?? "Root"}/${displayTarget.source.relativePath}`
    : (rootName ?? "Root");
  const triggerTitle = sourceOpen
    ? "Close file and diff tabs for this resource and its descendants"
    : source && kind
      ? moveLabel
      : "Select one visible closed file or empty folder";

  return (
    <>
      <button
        className="menu-item explorer-action-menu__item"
        type="button"
        role="menuitem"
        tabIndex={-1}
        aria-label={moveLabel}
        title={triggerTitle}
        disabled={!source || !kind || sourceOpen || projectTransitioning}
        onClick={() => {
          if (!source || !kind || !dialog.openDialog({ kind, source })) return;
          onDialogOpen();
        }}
      >
        <Trash2 size={14} aria-hidden="true" />
        <span>{moveLabel}</span>
      </button>
      {dialog.target ? (
        <ResourceInlineForm
          id="trash-resource"
          title={`${moveLabel}?`}
          description={`Move this ${resourceLabel} to the ${trashName()}. You can restore it from there.`}
          preview={path}
          error={nativeError}
          alert
          inFlight={inFlight}
          submit={inFlight ? "Moving…" : moveLabel}
          disabled={inFlight}
          autoFocus
          onDismiss={() => dialog.closeDialog()}
          onSubmit={submit}
        />
      ) : null}
    </>
  );
}
