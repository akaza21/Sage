import type { StateCreator, StoreApi } from "zustand";
import { boundedError } from "../../../domain/errors";
import {
  parentResource,
  resourceKey,
  resourceKeyIsSameOrDescendant,
  sameOrDescendantResource,
  sameResource,
} from "../../../domain/resourceIdentity";
import type {
  ResourceRef,
  TrashProjectResourceResult,
  TrashResourceKind,
} from "../../../domain/workbench";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { trashName } from "../../../ui/trashName";
import {
  currentProjectLayout,
  hasBlockingResourceMutation,
} from "../../../app/projectProjection";
import {
  matchesProjectIntent,
  nextProjectGeneration,
} from "../../../app/projectIntent";
import type { WorkbenchState } from "../../../app/storeTypes";
import type { ResourceTrashSlice } from "./types";

const MAX_RESOURCE_TRASH_ERROR_UNITS = 2_048;

const hasOpenResource = (s: WorkbenchState, source: ResourceRef) =>
  s.tabs.some(
    (t) =>
      (t.kind === "file" || t.kind === "diff") &&
      sameOrDescendantResource(t.resource, source),
  ) || sameOrDescendantResource(s.activeEditor?.resource, source);

const withoutHierarchy = <T>(record: Record<string, T>, source: ResourceRef) =>
  Object.fromEntries(
    Object.entries(record).filter(
      ([k]) => !resourceKeyIsSameOrDescendant(k, source),
    ),
  );

function trashProjection(
  state: WorkbenchState,
  result: TrashProjectResourceResult,
) {
  const parentKey = resourceKey(result.parent);
  const directoryListings = withoutHierarchy(
    state.directoryListings,
    result.source,
  );
  if (result.resourceConfirmed && result.parentListing) {
    directoryListings[parentKey] = {
      phase: "ready" as const,
      value: result.parentListing,
    };
  } else {
    delete directoryListings[parentKey];
  }
  const expandedDirectories = withoutHierarchy(
    state.expandedDirectories,
    result.source,
  );
  expandedDirectories[parentKey] = true;
  const snap = result.snapshot;
  const hasRepos =
    snap !== null &&
    (snap.repositories.roots.length > 0 ||
      state.repositories.roots.length === 0);
  return {
    nativeTransitionEpoch: result.transitionEpoch,
    ...(snap
      ? {
          tabs: snap.tabs,
          archivedChats: snap.archivedChats,
          activeTabId: snap.activeTabId,
          selectedRootId: snap.selectedRootId,
          selectedResource: snap.selectedResource,
          ...(hasRepos ? { repositories: snap.repositories } : {}),
          recoveryNotice: snap.recoveryNotice,
        }
      : result.resourceConfirmed
        ? {
            selectedRootId: result.parent.rootId,
            selectedResource: result.parent,
          }
        : {}),
    directoryListings,
    expandedDirectories,
    diffs: withoutHierarchy(state.diffs, result.source),
  };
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
    if (kind !== "file" || !releaseOpenFile)
      return trashResource(set, get, source, kind);
    const { moveReleasingFile } = await import("../../../app/openFileRelease");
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
  const s = get();
  const { project, projectGeneration, nativeTransitionEpoch: epoch } = s;
  const root = project?.roots.find((c) => c.id === source.rootId);
  const parent = parentResource(source);
  const parentListing = s.directoryListings[resourceKey(parent)];
  const sourceEntry =
    parentListing?.phase === "ready"
      ? parentListing.value.entries.find((e) =>
          sameResource(e.resource, source),
        )
      : undefined;
  const sourceListing = s.directoryListings[resourceKey(source)];
  const kindReady =
    (kind === "file" && sourceEntry?.kind === "file") ||
    (kind === "emptyFolder" &&
      sourceEntry?.kind === "directory" &&
      sourceListing?.phase === "ready" &&
      !sourceListing.value.truncated &&
      sourceListing.value.entries.length === 0);
  if (
    !project ||
    !root ||
    root.availability !== "available" ||
    source.relativePath === "" ||
    hasBlockingResourceMutation(s) ||
    !sameResource(s.selectedResource, source) ||
    parentListing?.phase !== "ready" ||
    parentListing.value.truncated ||
    !kindReady
  ) {
    set({
      resourceTrashError:
        "Select one visible closed file or empty folder in an available project root.",
    });
    return false;
  }
  if (hasOpenResource(s, source)) {
    set({
      resourceTrashError: `Close file and diff tabs for the resource and its descendants before moving it to the ${trashName()}.`,
    });
    return false;
  }
  const reqGen = nextProjectGeneration(s.resourceTrashRequestGeneration);
  set({
    resourceTrashInFlight: true,
    projectTransitioning: true,
    resourceTrashError: null,
    resourceTrashNotice: null,
    resourceTrashRequestGeneration: reqGen,
  });
  const matches = () => {
    const cur = get();
    return (
      matchesProjectIntent(cur, projectGeneration, project.id) &&
      cur.nativeTransitionEpoch === epoch &&
      cur.projectTransitioning &&
      cur.resourceTrashInFlight &&
      cur.resourceTrashRequestGeneration === reqGen
    );
  };
  try {
    await get().flushActiveEditor();
    const { validateResourceTrashResult } =
      await import("../resourceTrashContract");
    if (!matches() || hasOpenResource(get(), source)) return false;
    const currentLayout = currentProjectLayout(get());
    if (!currentLayout)
      throw new Error("No active project layout is available.");
    await getWorkbenchPorts().project.persistProjectLayout(
      currentLayout,
      epoch,
    );
    if (!matches() || hasOpenResource(get(), source)) return false;
    const result = await getWorkbenchPorts().project.trashProjectResource({
      projectId: project.id,
      projectGeneration,
      expectedTransitionEpoch: epoch,
      source,
      kind,
      currentLayout,
    });
    if (!matches()) return false;
    const validated = validateResourceTrashResult(result, {
      projectId: project.id,
      projectGeneration,
      transitionEpoch: epoch,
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
      ...trashProjection(cur, result),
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
  } catch (error) {
    if (matches()) {
      set({
        resourceTrashInFlight: false,
        projectTransitioning: false,
        resourceTrashError: boundedError(
          error,
          MAX_RESOURCE_TRASH_ERROR_UNITS,
          "utf16",
        ),
      });
    }
    return false;
  } finally {
    if (
      get().resourceTrashRequestGeneration === reqGen &&
      matchesProjectIntent(get(), projectGeneration, project.id)
    ) {
      set({ resourceTrashInFlight: false, projectTransitioning: false });
    }
  }
}
