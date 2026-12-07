import type { EditorConflictSlice, SaveAllFailure } from "./types";
import type { FileRenameSlice } from "./types";
import type { StateCreator } from "zustand";

import type { WorkbenchState } from "../../../app/storeTypes";

const actions = () => import("../../../app/editor/fileRenameActions");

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
