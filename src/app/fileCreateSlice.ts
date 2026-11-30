import type { StateCreator } from "zustand";

import { resourceKey } from "../domain/resourceIdentity";
import type {
  CreateProjectFileResult,
  DirectoryListing,
  ResourceRef,
} from "../domain/workbench";
import {
  newFileResource,
  validateNewFilePath,
} from "../features/files/newFileContract";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import { editorNavigationUpdate } from "./editorNavigation";
import { matchesProjectIntent, nextProjectGeneration } from "./projectIntent";
import { hasCreateMoveOrTransition } from "./projectProjection";
import { resourceTabUpdate } from "./resourceTabs";
import {
  boundedExpandedUpdate,
  boundedResourceStateUpdate,
} from "./resourceStateHelpers";
import type { ResourceState, WorkbenchState } from "./store";

const MAX_CACHED_DIRECTORIES = 64;
const MAX_FILE_CREATE_ERROR_UNITS = 2_048;

export interface FileCreateSlice {
  fileCreateInFlight: boolean;
  fileCreateError: string | null;
  fileCreateNotice: string | null;
  fileCreateRequestGeneration: number;
  clearFileCreateError: () => void;
  createProjectFile: (
    parent: ResourceRef,
    basename: string,
  ) => Promise<boolean>;
  folderCreateInFlight: boolean;
  folderCreateError: string | null;
  folderCreateNotice: string | null;
  folderCreateRequestGeneration: number;
  clearFolderCreateError: () => void;
  createProjectFolder: (
    parent: ResourceRef,
    basename: string,
  ) => Promise<boolean>;
}

function boundedListingUpdate(
  current: Record<string, ResourceState<DirectoryListing>>,
  listing: DirectoryListing,
) {
  return boundedResourceStateUpdate(
    current,
    resourceKey(listing.resource),
    { phase: "ready", value: listing },
    MAX_CACHED_DIRECTORIES,
  );
}

function withoutListing(
  current: Record<string, ResourceState<DirectoryListing>>,
  resource: ResourceRef,
) {
  const next = { ...current };
  delete next[resourceKey(resource)];
  return next;
}

const expandDirectories = (
  current: Record<string, boolean>,
  ...resources: ResourceRef[]
) =>
  boundedExpandedUpdate(
    current,
    resources.map(resourceKey),
    MAX_CACHED_DIRECTORIES,
  );

type ResourceCreateKind = "file" | "folder";

function creationGeneration(state: WorkbenchState, kind: ResourceCreateKind) {
  return kind === "file"
    ? state.fileCreateRequestGeneration
    : state.folderCreateRequestGeneration;
}

function creationStart(
  kind: ResourceCreateKind,
  requestGeneration: number,
): Partial<WorkbenchState> {
  return kind === "file"
    ? {
        fileCreateInFlight: true,
        fileCreateError: null,
        fileCreateNotice: null,
        fileCreateRequestGeneration: requestGeneration,
      }
    : {
        folderCreateInFlight: true,
        folderCreateError: null,
        folderCreateNotice: null,
        folderCreateRequestGeneration: requestGeneration,
      };
}

function creationFailure(
  kind: ResourceCreateKind,
  error: string,
  inFlight = false,
): Partial<WorkbenchState> {
  return kind === "file"
    ? { fileCreateInFlight: inFlight, fileCreateError: error }
    : { folderCreateInFlight: inFlight, folderCreateError: error };
}

function creationComplete(
  kind: ResourceCreateKind,
  notice: string | null,
): Partial<WorkbenchState> {
  return kind === "file"
    ? {
        fileCreateInFlight: false,
        fileCreateError: null,
        fileCreateNotice: notice,
      }
    : {
        folderCreateInFlight: false,
        folderCreateError: null,
        folderCreateNotice: notice,
      };
}

function applyCreation(
  kind: ResourceCreateKind,
  state: WorkbenchState,
  result: CreateProjectFileResult,
  resourceConfirmed: boolean,
  parent: ResourceRef,
): Partial<WorkbenchState> {
  return {
    ...(resourceConfirmed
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
    directoryListings: resourceConfirmed
      ? boundedListingUpdate(state.directoryListings, result.parentListing)
      : withoutListing(state.directoryListings, parent),
    expandedDirectories: expandDirectories(
      state.expandedDirectories,
      ...(resourceConfirmed && kind === "folder"
        ? [parent, result.resource]
        : [parent]),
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
    kind: ResourceCreateKind,
    parent: ResourceRef,
    basename: string,
  ) => {
    const s0 = get();
    const project = s0.project;
    const projectGeneration = s0.projectGeneration;
    const transitionEpoch = s0.nativeTransitionEpoch;
    const validation = validateNewFilePath(parent, basename);
    const validationError =
      kind === "folder" && validation
        ? validation.replace(/^File/, "Folder")
        : validation;
    const root = project?.roots.find(
      (candidate) => candidate.id === parent.rootId,
    );
    if (
      validationError ||
      !project ||
      !root ||
      root.availability !== "available" ||
      hasCreateMoveOrTransition(s0)
    ) {
      set(
        creationFailure(
          kind,
          validationError ??
            `Select one available project root to create a ${kind}.`,
          kind === "file" ? s0.fileCreateInFlight : s0.folderCreateInFlight,
        ),
      );
      return false;
    }
    const resource = newFileResource(parent, basename);
    const preflight =
      kind === "file" ? resourceTabUpdate(s0, "file", resource) : null;
    if (preflight?.error) {
      set(
        creationFailure(
          kind,
          preflight.error,
          kind === "file" ? s0.fileCreateInFlight : s0.folderCreateInFlight,
        ),
      );
      return false;
    }
    const requestGeneration = nextProjectGeneration(
      creationGeneration(s0, kind),
    );
    set(creationStart(kind, requestGeneration));
    const stillValid = () => {
      const cur = get();
      return (
        matchesProjectIntent(cur, projectGeneration, project.id) &&
        cur.nativeTransitionEpoch === transitionEpoch &&
        !cur.projectTransitioning
      );
    };
    try {
      await s0.flushActiveEditor();
      const {
        validateCreateProjectFileResult,
        validateCreateProjectFolderResult,
      } = await import("../features/files/newFileResult");
      if (!stillValid()) return false;
      const request = {
        projectId: project.id,
        projectGeneration,
        expectedTransitionEpoch: transitionEpoch,
        parent,
        basename,
      };
      const projectPorts = getWorkbenchPorts().project;
      const result = await (
        kind === "file"
          ? projectPorts.createProjectFile
          : projectPorts.createProjectFolder
      )(request);
      const expected = {
        projectId: project.id,
        projectGeneration,
        transitionEpoch,
        parent,
        resource,
      };
      const resourceConfirmed =
        kind === "file"
          ? validateCreateProjectFileResult(result, expected)
          : validateCreateProjectFolderResult(result, expected);
      if (
        !stillValid() ||
        creationGeneration(get(), kind) !== requestGeneration
      ) {
        return false;
      }
      set((state) => ({
        ...applyCreation(kind, state, result, resourceConfirmed, parent),
        ...creationComplete(kind, result.warning),
      }));
      if (kind === "file" && resourceConfirmed) {
        const navigation = editorNavigationUpdate();
        if (navigation) set(navigation);
        await get().loadEditor(result.resource);
      } else {
        await get().loadDirectory(resourceConfirmed ? result.resource : parent);
      }
      return true;
    } catch (error) {
      const cur = get();
      if (
        matchesProjectIntent(cur, projectGeneration, project.id) &&
        creationGeneration(cur, kind) === requestGeneration
      ) {
        set(
          creationFailure(
            kind,
            boundedError(error, MAX_FILE_CREATE_ERROR_UNITS, "utf16"),
          ),
        );
      }
      return false;
    } finally {
      if (creationGeneration(get(), kind) === requestGeneration) {
        set(
          kind === "file"
            ? { fileCreateInFlight: false }
            : { folderCreateInFlight: false },
        );
      }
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
    createProjectFile: (parent, basename) =>
      createProjectResource("file", parent, basename),
    createProjectFolder: (parent, basename) =>
      createProjectResource("folder", parent, basename),
  };
};
import { boundedError } from "../domain/errors";
