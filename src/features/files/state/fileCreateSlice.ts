import type { StateCreator } from "zustand";
import { boundedError } from "../../../domain/errors";
import { resourceKey } from "../../../domain/resourceIdentity";
import type { CreateProjectFileResult } from "../../../domain/project";
import type { ResourceRef } from "../../../domain/resource";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { editorNavigationUpdate } from "../../../app/workbenchSelectors";
import {
  matchesProjectIntent,
  nextProjectGeneration,
} from "../../../app/project/projectIntent";
import { hasCreateMoveOrTransition } from "../../../app/project/projectProjection";
import {
  boundedExpandedUpdate,
  boundedResourceStateUpdate,
} from "../../../app/editor/resourceStateHelpers";
import { resourceTabUpdate } from "../../../app/editor/resourceTabs";
import type { WorkbenchState } from "../../../app/storeTypes";
import {
  newFileResource,
  validateNewFilePath,
} from "../explorer/newFileContract";
import type { FileCreateSlice } from "./types";

const MAX_CACHED_DIRECTORIES = 64;
const MAX_FILE_CREATE_ERROR_UNITS = 2_048;
type Kind = "file" | "folder";

const genOf = (s: WorkbenchState, k: Kind) =>
  k === "file"
    ? s.fileCreateRequestGeneration
    : s.folderCreateRequestGeneration;

const patch = (
  k: Kind,
  fields: {
    inFlight?: boolean;
    error?: string | null;
    notice?: string | null;
    gen?: number;
  },
): Partial<WorkbenchState> => {
  const out: Record<string, unknown> = {};
  if (fields.inFlight !== undefined)
    out[`${k}CreateInFlight`] = fields.inFlight;
  if (fields.error !== undefined) out[`${k}CreateError`] = fields.error;
  if (fields.notice !== undefined) out[`${k}CreateNotice`] = fields.notice;
  if (fields.gen !== undefined) out[`${k}CreateRequestGeneration`] = fields.gen;
  return out;
};

function applyCreation(
  kind: Kind,
  state: WorkbenchState,
  result: CreateProjectFileResult,
  confirmed: boolean,
  parent: ResourceRef,
): Partial<WorkbenchState> {
  const listings = confirmed
    ? boundedResourceStateUpdate(
        state.directoryListings,
        resourceKey(result.parentListing.resource),
        { phase: "ready", value: result.parentListing },
        MAX_CACHED_DIRECTORIES,
      )
    : (() => {
        const next = { ...state.directoryListings };
        delete next[resourceKey(parent)];
        return next;
      })();
  const toExpand =
    confirmed && kind === "folder" ? [parent, result.resource] : [parent];
  return {
    ...(confirmed
      ? kind === "file"
        ? {
            ...resourceTabUpdate(state, "file", result.resource),
            activeEditor: null,
          }
        : {
            selectedRootId: result.resource.rootId,
            selectedResource: result.resource,
          }
      : {}),
    directoryListings: listings,
    expandedDirectories: boundedExpandedUpdate(
      state.expandedDirectories,
      toExpand.map(resourceKey),
      MAX_CACHED_DIRECTORIES,
    ),
  };
}

export const createFileCreateSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  FileCreateSlice
> = (set, get) => {
  const createProjectResource = async (
    kind: Kind,
    parent: ResourceRef,
    basename: string,
  ) => {
    const s0 = get();
    const { project, projectGeneration, nativeTransitionEpoch: epoch } = s0;
    const rawValidation = validateNewFilePath(parent, basename);
    const validationError =
      kind === "folder" && rawValidation
        ? rawValidation.replace(/^File/, "Folder")
        : rawValidation;
    const root = project?.roots.find((c) => c.id === parent.rootId);
    const currentInFlight =
      kind === "file" ? s0.fileCreateInFlight : s0.folderCreateInFlight;
    if (
      validationError ||
      !project ||
      !root ||
      root.availability !== "available" ||
      hasCreateMoveOrTransition(s0)
    ) {
      set(
        patch(kind, {
          inFlight: currentInFlight,
          error:
            validationError ??
            `Select one available project root to create a ${kind}.`,
        }),
      );
      return false;
    }
    const resource = newFileResource(parent, basename);
    const preflight =
      kind === "file" ? resourceTabUpdate(s0, "file", resource) : null;
    if (preflight?.error) {
      set(patch(kind, { inFlight: currentInFlight, error: preflight.error }));
      return false;
    }
    const reqGen = nextProjectGeneration(genOf(s0, kind));
    set(
      patch(kind, { inFlight: true, error: null, notice: null, gen: reqGen }),
    );
    const stillValid = () => {
      const cur = get();
      return (
        matchesProjectIntent(cur, projectGeneration, project.id) &&
        cur.nativeTransitionEpoch === epoch &&
        !cur.projectTransitioning
      );
    };
    try {
      await s0.flushActiveEditor();
      const {
        validateCreateProjectFileResult,
        validateCreateProjectFolderResult,
      } = await import("../explorer/newFileResult");
      if (!stillValid()) return false;
      const ports = getWorkbenchPorts().project;
      const result = await (
        kind === "file" ? ports.createProjectFile : ports.createProjectFolder
      )({
        projectId: project.id,
        projectGeneration,
        expectedTransitionEpoch: epoch,
        parent,
        basename,
      });
      const expected = {
        projectId: project.id,
        projectGeneration,
        transitionEpoch: epoch,
        parent,
        resource,
      };
      const confirmed =
        kind === "file"
          ? validateCreateProjectFileResult(result, expected)
          : validateCreateProjectFolderResult(result, expected);
      if (!stillValid() || genOf(get(), kind) !== reqGen) return false;
      set((state) => ({
        ...applyCreation(kind, state, result, confirmed, parent),
        ...patch(kind, {
          inFlight: false,
          error: null,
          notice: result.warning,
        }),
      }));
      if (kind === "file" && confirmed) {
        const nav = editorNavigationUpdate();
        if (nav) set(nav);
        await get().loadEditor(result.resource);
      } else {
        await get().loadDirectory(confirmed ? result.resource : parent);
      }
      return true;
    } catch (error) {
      const cur = get();
      if (
        matchesProjectIntent(cur, projectGeneration, project.id) &&
        genOf(cur, kind) === reqGen
      ) {
        set(
          patch(kind, {
            inFlight: false,
            error: boundedError(error, MAX_FILE_CREATE_ERROR_UNITS, "utf16"),
          }),
        );
      }
      return false;
    } finally {
      if (genOf(get(), kind) === reqGen) set(patch(kind, { inFlight: false }));
    }
  };

  return {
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
    createProjectFile: (p, b) => createProjectResource("file", p, b),
    createProjectFolder: (p, b) => createProjectResource("folder", p, b),
  };
};
