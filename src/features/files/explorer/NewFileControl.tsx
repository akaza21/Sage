import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type FormEvent,
} from "react";
import { FilePlus2, FolderPlus } from "../../../ui/leanIcons";

import { useWorkbenchStore } from "../../../app/store";
import { sameResource } from "../../../domain/resourceIdentity";
import type { ResourceRef } from "../../../domain/workbench";
import {
  isExplorerScopeCurrent,
  type ExplorerActionScope,
} from "./explorerActionDialogController";
import { validateNewFilePath } from "./newFileContract";
import { previewParentPath, ResourceInlineForm } from "./ResourceInlineForm";

function NewEntryControl({
  parent,
  rootName,
  kind,
}: {
  parent: ResourceRef | null;
  rootName: string | null;
  kind: "file" | "folder";
}) {
  const projectTransitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const inFlight = useWorkbenchStore((state) =>
    kind === "file" ? state.fileCreateInFlight : state.folderCreateInFlight,
  );
  const nativeError = useWorkbenchStore((state) =>
    kind === "file" ? state.fileCreateError : state.folderCreateError,
  );
  const clearError = useWorkbenchStore((state) =>
    kind === "file" ? state.clearFileCreateError : state.clearFolderCreateError,
  );
  const [open, setOpen] = useState(false);
  const [basename, setBasename] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);
  const [scope, setScope] = useState<ExplorerActionScope | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const label = kind === "file" ? "File" : "Folder";
  const id = `new-${kind}`;
  const fieldError = localError ?? nativeError;

  const close = useCallback(
    (restoreFocus = true, force = false) => {
      if (inFlight && !force) return;
      setOpen(false);
      setScope(null);
      setBasename("");
      setLocalError(null);
      clearError();
      if (restoreFocus) queueMicrotask(() => triggerRef.current?.focus());
    },
    [clearError, inFlight],
  );

  useEffect(() => {
    if (!open || !scope) return;
    return useWorkbenchStore.subscribe((state) => {
      if (!isExplorerScopeCurrent(state, scope)) {
        close(false, true);
      }
    });
  }, [close, open, scope]);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!parent || inFlight) return;
    const validation = validateNewFilePath(parent, basename);
    const error =
      kind === "folder" && validation
        ? validation.replace(/^File/, "Folder")
        : validation;
    if (error) {
      setLocalError(error);
      return;
    }
    setLocalError(null);
    const state = useWorkbenchStore.getState();
    const before = state.activeEditor;
    const create =
      kind === "file" ? state.createProjectFile : state.createProjectFolder;
    if (!(await create(parent, basename))) return;
    const opened = useWorkbenchStore.getState().activeEditor;
    if (
      kind === "file" &&
      opened?.phase === "ready" &&
      !(before && sameResource(before.resource, opened.resource))
    ) {
      close(false);
      void import("../editor/editorFocusRequest").then((request) =>
        request.requestEditorFocus(opened.resource),
      );
    } else {
      close();
    }
  };

  const previewParent = previewParentPath(parent, rootName);
  const preview = basename
    ? `${previewParent}/${basename}`
    : `${previewParent}/`;

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        aria-label={`New ${label}`}
        title={parent ? `New ${label}` : "Select an available project root"}
        disabled={!parent || projectTransitioning}
        onClick={() => {
          const state = useWorkbenchStore.getState();
          if (!state.project) return;
          clearError();
          setScope({
            projectId: state.project.id,
            projectGeneration: state.projectGeneration,
            transitionEpoch: state.nativeTransitionEpoch,
          });
          setBasename("");
          setLocalError(null);
          setOpen(true);
        }}
      >
        {kind === "file" ? (
          <FilePlus2 size={14} aria-hidden="true" />
        ) : (
          <FolderPlus size={14} aria-hidden="true" />
        )}
      </button>
      {open && parent && scope ? (
        <ResourceInlineForm
          id={id}
          title={`New ${label}`}
          description={`Create one empty ${kind} in the selected Explorer directory.`}
          label={`${label} name`}
          value={basename}
          onChange={(next) => {
            setBasename(next);
            setLocalError(null);
            clearError();
          }}
          preview={preview}
          error={fieldError}
          inFlight={inFlight}
          submit={
            inFlight
              ? "Creating…"
              : kind === "file"
                ? "Create"
                : "Create folder"
          }
          disabled={inFlight || basename.length === 0}
          onDismiss={() => close()}
          onSubmit={submit}
        />
      ) : null}
    </>
  );
}

export function NewFileControl(props: {
  parent: ResourceRef | null;
  rootName: string | null;
}) {
  return <NewEntryControl {...props} kind="file" />;
}

export function NewFolderControl(props: {
  parent: ResourceRef | null;
  rootName: string | null;
}) {
  return <NewEntryControl {...props} kind="folder" />;
}
