import { useWorkbenchStore } from "../../../app/store";
import { callAction, readField } from "../../../app/workbenchReads";
import {
  sameOrDescendantResource,
  sameResource,
} from "../../../domain/resourceIdentity";
import type { ResourceRef } from "../../../domain/resource";

export const useAddProjectRoot = /*#__PURE__*/ readField("addProjectRoot");
export const useSelectedRootId = /*#__PURE__*/ readField("selectedRootId");
export const useToggleDirectory = /*#__PURE__*/ readField("toggleDirectory");
export const useDirectoryListings =
  /*#__PURE__*/ readField("directoryListings");
export const useExpandedDirectories = /*#__PURE__*/ readField(
  "expandedDirectories",
);
export const useFileRenameInFlight =
  /*#__PURE__*/ readField("fileRenameInFlight");
export const useFileRenameError = /*#__PURE__*/ readField("fileRenameError");
export const useResourceTrashInFlight = /*#__PURE__*/ readField(
  "resourceTrashInFlight",
);
export const useResourceTrashError =
  /*#__PURE__*/ readField("resourceTrashError");

export const useExplorerMutationNotices = () => ({
  fileCreateNotice: useWorkbenchStore((s) => s.fileCreateNotice),
  folderCreateNotice: useWorkbenchStore((s) => s.folderCreateNotice),
  fileRenameNotice: useWorkbenchStore((s) => s.fileRenameNotice),
  resourceTrashNotice: useWorkbenchStore((s) => s.resourceTrashNotice),
});

export const useActiveEditorResource = (): ResourceRef | null =>
  useWorkbenchStore((state) => state.activeEditor?.resource ?? null);

export const collapseAllExpandedDirectories = (): void =>
  useWorkbenchStore.setState({ expandedDirectories: {} });

export const useResourceCreateInFlight = (kind: "file" | "folder"): boolean =>
  useWorkbenchStore((state) =>
    kind === "file" ? state.fileCreateInFlight : state.folderCreateInFlight,
  );

export const useResourceCreateError = (
  kind: "file" | "folder",
): string | null =>
  useWorkbenchStore((state) =>
    kind === "file" ? state.fileCreateError : state.folderCreateError,
  );

export const useClearResourceCreateError = (kind: "file" | "folder") =>
  useWorkbenchStore((state) =>
    kind === "file" ? state.clearFileCreateError : state.clearFolderCreateError,
  );

export const useResourceHasOpenTabState = (
  source: ResourceRef | null,
  includeDescendants: boolean,
  releasesOpenFile: boolean,
  checkActiveEditor = false,
): boolean =>
  useWorkbenchStore((state) =>
    source && !releasesOpenFile
      ? state.tabs.some(
          (tab) =>
            (tab.kind === "file" || tab.kind === "diff") &&
            (includeDescendants
              ? sameOrDescendantResource(tab.resource, source)
              : sameResource(tab.resource, source)),
        ) ||
        (checkActiveEditor &&
          sameOrDescendantResource(state.activeEditor?.resource, source))
      : false,
  );

export const dispatchCreateProjectFile =
  /*#__PURE__*/ callAction("createProjectFile");
export const dispatchCreateProjectFolder = /*#__PURE__*/ callAction(
  "createProjectFolder",
);
export const dispatchRenameProjectFile =
  /*#__PURE__*/ callAction("renameProjectFile");
export const dispatchRenameProjectFolder = /*#__PURE__*/ callAction(
  "renameProjectFolder",
);
export const dispatchTrashProjectResource = /*#__PURE__*/ callAction(
  "trashProjectResource",
);
export const dispatchClearFileRenameError = /*#__PURE__*/ callAction(
  "clearFileRenameError",
);
export const dispatchClearResourceTrashError = /*#__PURE__*/ callAction(
  "clearResourceTrashError",
);
