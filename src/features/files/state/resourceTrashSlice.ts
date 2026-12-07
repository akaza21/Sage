import type { StateCreator, StoreApi } from "zustand";
import { sameOrDescendantResource } from "../../../domain/resourceIdentity";
import type { TrashResourceKind } from "../../../domain/project";
import type { ResourceRef } from "../../../domain/resource";
import type { validateResourceTrashResult } from "../explorer/resourceTrashContract";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { nextProjectGeneration } from "../../../app/project/projectIntent";
import { withoutResourceHierarchy } from "../../../app/editor/resourceStateHelpers";
import type { WorkbenchState } from "../../../app/storeTypes";
import type { ResourceTrashSlice } from "./types";

export function trashName(): "Recycle Bin" | "Trash" {
  if (typeof navigator === "undefined") return "Trash";
  const platform = navigator.platform || navigator.userAgent;
  return /^win|windows/i.test(platform) ? "Recycle Bin" : "Trash";
}

const hasOpenResource = (s: WorkbenchState, source: ResourceRef) =>
  s.tabs.some(
    (t) =>
      (t.kind === "file" || t.kind === "diff") &&
      sameOrDescendantResource(t.resource, source),
  ) || sameOrDescendantResource(s.activeEditor?.resource, source);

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
    if (kind !== "file" || !releaseOpenFile)
      return trashResource(set, get, source, kind);
    const { moveReleasingFile } =
      await import("../../../app/editor/openFileRelease");
    return moveReleasingFile(
      get,
      set,
      source,
      () => trashResource(set, get, source, kind),
      () => ({ kind: "gone" }),
      (reason) => set({ resourceTrashError: reason }),
    );
  },
});

async function trashResource(
  set: StoreApi<WorkbenchState>["setState"],
  get: StoreApi<WorkbenchState>["getState"],
  source: ResourceRef,
  kind: TrashResourceKind,
): Promise<boolean> {
  const { projectResourceMutation, projectResourceMutationState } =
    await import("./projectResourceMutation");
  let validateTrash: typeof validateResourceTrashResult | null = null;

  return projectResourceMutation(get, set, {
    source,
    isValidSource: (sourceEntry, sourceListing) =>
      (kind === "file" && sourceEntry?.kind === "file") ||
      (kind === "emptyFolder" &&
        sourceEntry?.kind === "directory" &&
        sourceListing?.phase === "ready" &&
        !sourceListing.value.truncated &&
        sourceListing.value.entries.length === 0),
    invalidSourceError:
      "Select one visible closed file or empty folder in an available project root.",
    hasOpenResource: (state) => hasOpenResource(state, source),
    openResourceError: `Close file and diff tabs for the resource and its descendants before moving it to the ${trashName()}.`,
    getRequestGeneration: (state) => state.resourceTrashRequestGeneration,
    isInFlight: (state, reqGen) =>
      state.resourceTrashInFlight &&
      state.resourceTrashRequestGeneration === reqGen,
    setStart: (reqGen) => ({
      resourceTrashInFlight: true,
      resourceTrashError: null,
      resourceTrashNotice: null,
      resourceTrashRequestGeneration: reqGen,
    }),
    setError: (message) => ({ resourceTrashError: message }),
    setClearInFlight: () => ({ resourceTrashInFlight: false }),
    preload: async () => {
      const mod = await import("../explorer/resourceTrashContract");
      validateTrash = mod.validateResourceTrashResult;
    },
    execute: ({
      projectId,
      projectGeneration,
      transitionEpoch,
      currentLayout,
    }) =>
      getWorkbenchPorts().project.trashProjectResource({
        projectId,
        projectGeneration,
        expectedTransitionEpoch: transitionEpoch,
        source,
        kind,
        currentLayout,
      }),
    commit: async (
      result,
      { projectId, projectGeneration, transitionEpoch, parent },
    ) => {
      const validated = validateTrash!(result, {
        projectId,
        projectGeneration,
        transitionEpoch,
        source,
      });
      if (validated.outcome === "unsupported") {
        set({
          resourceTrashInFlight: false,
          projectTransitioning: false,
          resourceTrashError: result.warning,
        });
        return false;
      }
      set((cur) => ({
        ...projectResourceMutationState(cur, result, {
          parent: result.parent,
          confirmedSelection: result.parent,
          expandedDirectories: withoutResourceHierarchy(
            cur.expandedDirectories,
            result.source,
          ),
        }),
        projectGeneration: nextProjectGeneration(projectGeneration),
        projectTransitioning: false,
        resourceTrashInFlight: false,
        resourceTrashError: null,
        resourceTrashNotice: result.warning,
      }));
      if (validated.outcome === "effectUnknown") {
        await Promise.all([
          get().loadDirectory(parent),
          get().refreshRepository(),
        ]);
      } else if (
        !result.snapshot ||
        result.snapshot.repositories.roots.length === 0
      ) {
        void get().refreshRepository();
      }
      return true;
    },
  });
}
