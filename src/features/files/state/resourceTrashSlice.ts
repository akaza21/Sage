import type { StateCreator } from "zustand";
import type { WorkbenchState } from "../../../app/storeTypes";
import type { ResourceTrashSlice } from "./types";

export function trashName(): "Recycle Bin" | "Trash" {
  if (typeof navigator === "undefined") return "Trash";
  const platform = navigator.platform || navigator.userAgent;
  return /^win|windows/i.test(platform) ? "Recycle Bin" : "Trash";
}

export const createResourceTrashSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  ResourceTrashSlice
> = (set, get) => ({
  resourceTrashInFlight: false,
  resourceTrashError: null,
  resourceTrashNotice: null,
  resourceTrashRequestGeneration: 0,
  clearResourceTrashError: () => set({ resourceTrashError: null }),
  trashProjectResource: async (source, kind, releaseOpenFile = false) => {
    const run = async () => {
      const [{ runTrashProjectResource }, { validateResourceTrashResult }] =
        await Promise.all([
          import("../../../app/project/projectResourceMutation"),
          import("../explorer/resourceTrashContract"),
        ]);
      return runTrashProjectResource(
        set,
        get,
        source,
        kind,
        trashName(),
        validateResourceTrashResult,
      );
    };
    if (kind !== "file" || !releaseOpenFile) return run();
    const { moveReleasingFile } =
      await import("../../../app/editor/openFileRelease");
    return moveReleasingFile(
      get,
      set,
      source,
      run,
      () => ({ kind: "gone" }),
      (reason) => set({ resourceTrashError: reason }),
    );
  },
});
