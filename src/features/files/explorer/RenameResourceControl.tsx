import { useContext, useState, type FormEvent, type RefObject } from "react";
import { useFilesWorkbench } from "../state/selectors";
import { errorMessage } from "../../../domain/errors";
import { parentResource } from "../../../domain/resourceIdentity";
import type { ResourceRef } from "../../../domain/workbench";
import { FilePenLine } from "../../../ui/leanIcons";
import {
  useExplorerActionDialog,
  useResourceHasOpenTab,
} from "./explorerActionDialogController";
import { ExplorerReleasesOpenFiles } from "../../../shared/state/workbenchSlots";
import {
  renameFolderTargetResource,
  renameTargetResource,
} from "../../../domain/filePathContract";
import { previewParentPath, ResourceInlineForm } from "./ResourceInlineForm";
import { useProjectTransitioning } from "../../../app/workbenchReads";

export function RenameResourceControl({
  kind,
  source,
  rootName,
  returnFocusRef,
  onDialogOpen,
}: {
  kind: "File" | "Folder";
  source: ResourceRef | null;
  rootName: string | null;
  returnFocusRef: RefObject<HTMLButtonElement | null>;
  onDialogOpen: () => void;
}) {
  const folder = kind === "Folder";
  const id = folder ? "rename-folder" : "rename-file";
  const projectTransitioning = useProjectTransitioning();
  const inFlight = useFilesWorkbench((state) => state.fileRenameInFlight);
  const nativeError = useFilesWorkbench((state) => state.fileRenameError);
  const clearError = useFilesWorkbench.getState().clearFileRenameError;
  const releasesOpenFile = useContext(ExplorerReleasesOpenFiles) && !folder;
  const sourceOpen = useResourceHasOpenTab(source, folder, releasesOpenFile);
  const [basename, setBasename] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);
  const fieldError = localError ?? nativeError;
  const dialog = useExplorerActionDialog({
    clearError,
    inFlight,
    returnFocusRef,
  });

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    const capturedSource = dialog.target?.source;
    if (!capturedSource || inFlight) return;
    try {
      if (folder) renameFolderTargetResource(capturedSource, basename);
      else renameTargetResource(capturedSource, basename);
    } catch (error) {
      setLocalError(errorMessage(error));
      return;
    }
    setLocalError(null);
    await dialog.runWithTarget((target) => {
      const store = useFilesWorkbench.getState();
      return folder
        ? store.renameProjectFolder(target.source, basename)
        : releasesOpenFile
          ? store.renameProjectFile(target.source, basename, true)
          : store.renameProjectFile(target.source, basename);
    });
  };

  const displaySource = dialog.target?.source ?? source;
  const parent = displaySource ? parentResource(displaySource) : null;
  const previewParent = previewParentPath(parent, rootName);
  const triggerTitle = sourceOpen
    ? folder
      ? "Close file and diff tabs for the folder and its descendants before renaming"
      : "Close the source file and diff tabs before renaming"
    : source
      ? `Rename ${kind}`
      : folder
        ? "Select a visible empty folder"
        : "Select a visible regular file";

  return (
    <>
      <button
        className="menu-item explorer-action-menu__item"
        type="button"
        role="menuitem"
        tabIndex={-1}
        aria-label={`Rename ${kind}`}
        title={triggerTitle}
        disabled={!source || sourceOpen || projectTransitioning}
        onClick={() => {
          if (
            !source ||
            !dialog.openDialog({
              kind: folder ? "emptyFolder" : "file",
              source,
            })
          )
            return;
          setBasename(source.relativePath.split("/").at(-1) ?? "");
          setLocalError(null);
          onDialogOpen();
        }}
      >
        <FilePenLine size={14} aria-hidden="true" />
        <span>Rename {kind}</span>
      </button>
      {dialog.target ? (
        <ResourceInlineForm
          id={id}
          title={`Rename ${kind}`}
          description={`Rename one ${folder ? "empty folder" : "closed file"} in its current Explorer directory.`}
          label={`${kind} name`}
          value={basename}
          onChange={(next) => {
            setBasename(next);
            setLocalError(null);
            clearError();
          }}
          preview={`${previewParent}/${basename}`}
          error={fieldError}
          inFlight={inFlight}
          submit={inFlight ? "Renaming…" : "Rename"}
          disabled={inFlight || basename.length === 0}
          onDismiss={() => dialog.closeDialog()}
          onSubmit={submit}
        />
      ) : null}
    </>
  );
}
