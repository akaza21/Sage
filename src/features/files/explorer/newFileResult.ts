import type { StoreApi } from "zustand";
import { boundedError } from "../../../domain/errors";
import { resourceKey, sameResource } from "../../../domain/resourceIdentity";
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
import { newFileResource, validateNewFilePath } from "./newFileContract";

const MAX_FILE_CREATE_WARNING_UNITS = 2_048;
const MAX_CACHED_DIRECTORIES = 64;
const MAX_FILE_CREATE_ERROR_UNITS = 2_048;
type CreateKind = "file" | "folder";

const genOf = (s: WorkbenchState, k: CreateKind) =>
  k === "file"
    ? s.fileCreateRequestGeneration
    : s.folderCreateRequestGeneration;

const patch = (
  k: CreateKind,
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
  kind: CreateKind,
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

export async function runCreateProjectResource(
  set: StoreApi<WorkbenchState>["setState"],
  get: StoreApi<WorkbenchState>["getState"],
  kind: CreateKind,
  parent: ResourceRef,
  basename: string,
): Promise<boolean> {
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
  set(patch(kind, { inFlight: true, error: null, notice: null, gen: reqGen }));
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
}

export function validateCreateProjectFileResult(
  result: CreateProjectFileResult,
  expected: {
    projectId: string;
    projectGeneration: number;
    transitionEpoch: number;
    parent: ResourceRef;
    resource: ResourceRef;
  },
): boolean {
  return validateCreateProjectResourceResult(result, expected, "file");
}

export function validateCreateProjectFolderResult(
  result: CreateProjectFileResult,
  expected: {
    projectId: string;
    projectGeneration: number;
    transitionEpoch: number;
    parent: ResourceRef;
    resource: ResourceRef;
  },
): boolean {
  return validateCreateProjectResourceResult(result, expected, "directory");
}

function validateCreateProjectResourceResult(
  result: CreateProjectFileResult,
  expected: {
    projectId: string;
    projectGeneration: number;
    transitionEpoch: number;
    parent: ResourceRef;
    resource: ResourceRef;
  },
  kind: "file" | "directory",
): boolean {
  const created = result.parentListing.entries.filter((entry) =>
    sameResource(entry.resource, expected.resource),
  );
  const validCreatedEntry =
    created.length === 1 &&
    created[0].kind === kind &&
    (kind === "file"
      ? created[0].byteLen !== null
      : created[0].byteLen === null);
  if (
    (result.outcome !== "committed" && result.outcome !== "effectUnknown") ||
    (result.outcome === "effectUnknown" && !result.warning) ||
    typeof result.resourceConfirmed !== "boolean" ||
    (result.outcome === "committed" && !result.resourceConfirmed) ||
    (result.warning !== null &&
      (typeof result.warning !== "string" ||
        result.warning.length > MAX_FILE_CREATE_WARNING_UNITS)) ||
    result.projectId !== expected.projectId ||
    result.projectGeneration !== expected.projectGeneration ||
    result.transitionEpoch !== expected.transitionEpoch ||
    !sameResource(result.resource, expected.resource) ||
    !sameResource(result.parentListing.resource, expected.parent) ||
    result.parentListing.truncated ||
    result.parentListing.entries.length > 500 ||
    result.parentListing.entries.some(
      (entry) => entry.resource.rootId !== expected.parent.rootId,
    ) ||
    (result.resourceConfirmed && !validCreatedEntry) ||
    (!result.resourceConfirmed && created.length !== 0 && !validCreatedEntry)
  ) {
    throw new Error(
      "native resource creation returned stale or invalid identity",
    );
  }
  return result.resourceConfirmed;
}
