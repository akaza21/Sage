import { useWorkbenchStore } from "../../../app/store";
import type { StoreApi } from "zustand";
import type {
  ScopedWorkbenchStore,
  ScopedWorkbenchView,
  WorkbenchState,
} from "../../../app/storeTypes";

// <keys>
export type FilesWorkbenchKey =
  | "activeEditor"
  | "activeTabId"
  | "addProjectRoot"
  | "clearFileCreateError"
  | "clearFileRenameError"
  | "clearFolderCreateError"
  | "clearResourceTrashError"
  | "closeTab"
  | "consumeFileNavigationTarget"
  | "createProjectFile"
  | "createProjectFolder"
  | "directoryListings"
  | "editorCompareKey"
  | "error"
  | "expandedDirectories"
  | "fileCreateError"
  | "fileCreateInFlight"
  | "fileCreateNotice"
  | "fileNavigationTarget"
  | "fileRenameError"
  | "fileRenameInFlight"
  | "fileRenameNotice"
  | "flushActiveEditor"
  | "folderCreateError"
  | "folderCreateInFlight"
  | "folderCreateNotice"
  | "loadDirectory"
  | "loadEditor"
  | "nativeTransitionEpoch"
  | "openFile"
  | "project"
  | "projectGeneration"
  | "projectTransitioning"
  | "refreshRepository"
  | "renameProjectFile"
  | "renameProjectFolder"
  | "repositories"
  | "repositoryRefreshing"
  | "resourceTrashError"
  | "resourceTrashInFlight"
  | "resourceTrashNotice"
  | "revealFile"
  | "saveActiveEditor"
  | "saveAllReport"
  | "selectDirectory"
  | "selectRoot"
  | "selectedResource"
  | "selectedRootId"
  | "setSidebarView"
  | "tabs"
  | "toggleDirectory"
  | "trashProjectResource"
  | "updateEditorContent";
// </keys>

export const useFilesWorkbench: ScopedWorkbenchStore<FilesWorkbenchKey> =
  useWorkbenchStore;

/** The files feature's view of the workbench state. */
export type FilesWorkbenchView = ScopedWorkbenchView<FilesWorkbenchKey>;

/**
 * Whole-store seam for cross-slice transitions that commit an authoritative
 * projection (chat/project transition contexts, editor bridges, queue
 * persistence). Everything else reads and writes through the scoped hook.
 */
export const filesTransitionStore: StoreApi<WorkbenchState> = useWorkbenchStore;

/** The open file's editor document, or null when no file tab is active. */
export function useActiveFileDocument(): FilesWorkbenchView["activeEditor"] {
  return useFilesWorkbench((state) => state.activeEditor);
}

/** Loaded Explorer directory listings, keyed by root-relative directory. */
export function useDirectoryListings(): FilesWorkbenchView["directoryListings"] {
  return useFilesWorkbench((state) => state.directoryListings);
}

/** Which Explorer directories are expanded. */
export function useExpandedDirectories(): FilesWorkbenchView["expandedDirectories"] {
  return useFilesWorkbench((state) => state.expandedDirectories);
}

/** The Explorer's selected file or folder, or null. */
export function useSelectedResource(): FilesWorkbenchView["selectedResource"] {
  return useFilesWorkbench((state) => state.selectedResource);
}
