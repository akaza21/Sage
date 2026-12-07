import type {
  EditorConflictSlice,
  FileCreateSlice,
  FileRenameSlice,
  SaveAllFailure,
} from "./types";
import type { StateCreator } from "zustand";

import type { WorkbenchState } from "../../../app/storeTypes";

const actions = () => import("./fileRenameActions");
const createActions = () => import("../explorer/newFileResult");

export const createFileRenameSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  FileRenameSlice
> = (set, get) => ({
  fileRenameInFlight: false,
  fileRenameError: null,
  fileRenameNotice: null,
  fileRenameRequestGeneration: 0,

  clearFileRenameError: () => set({ fileRenameError: null }),

  // The loaded rename reads the store itself, so its in-flight check and
  // claim stay in one synchronous step.
  renameProjectFile: async (source, basename, releaseOpenFile = false) => {
    const loaded = await actions();
    return releaseOpenFile
      ? loaded.renameReleasingFile(get, set, source, basename)
      : loaded.renameProjectResource(get, set, "file", source, basename);
  },
  renameProjectFolder: async (source, basename) =>
    (await actions()).renameProjectResource(
      get,
      set,
      "folder",
      source,
      basename,
    ),
});

export type { SaveAllFailure };

/**
 * The actions live in `editorConflictActions`, which loads on first use,
 * outside the initial bundle.
 */
export const createEditorConflictSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  EditorConflictSlice
> = () => ({
  saveAllReport: null,
  editorCompareKey: null,
});

// Explorer create: the action bodies load with the first create.

export const createFileCreateSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  FileCreateSlice
> = (set, get) => ({
  fileCreateInFlight: false,
  fileCreateError: null,
  fileCreateNotice: null,
  fileCreateRequestGeneration: 0,
  folderCreateInFlight: false,
  folderCreateError: null,
  folderCreateNotice: null,
  folderCreateRequestGeneration: 0,
  clearFileCreateError: () => set({ fileCreateError: null }),
  clearFolderCreateError: () => set({ folderCreateError: null }),
  createProjectFile: async (parent, basename) =>
    (await createActions()).runCreateProjectResource(
      set,
      get,
      "file",
      parent,
      basename,
    ),
  createProjectFolder: async (parent, basename) =>
    (await createActions()).runCreateProjectResource(
      set,
      get,
      "folder",
      parent,
      basename,
    ),
});
