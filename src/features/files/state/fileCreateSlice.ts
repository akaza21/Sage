import type { StateCreator } from "zustand";
import type { WorkbenchState } from "../../../app/storeTypes";
import type { FileCreateSlice } from "./types";

const actions = () => import("../explorer/newFileResult");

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
    (await actions()).runCreateProjectResource(
      set,
      get,
      "file",
      parent,
      basename,
    ),
  createProjectFolder: async (parent, basename) =>
    (await actions()).runCreateProjectResource(
      set,
      get,
      "folder",
      parent,
      basename,
    ),
});
