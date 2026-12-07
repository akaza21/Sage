import { boundedError } from "../../../domain/errors";
import {
  sameOrDescendantResource,
  sameResource,
} from "../../../domain/resourceIdentity";
import type { RenameProjectFolderResult } from "../../../domain/project";
import type { ResourceRef } from "../../../domain/resource";
import {
  renameFolderTargetResource,
  renameTargetResource,
} from "../../../domain/filePathContract";
import type * as FileRenameResult from "../explorer/fileRenameResult";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { nextProjectGeneration } from "../../../app/project/projectIntent";
import {
  projectResourceMutation,
  projectResourceMutationState,
} from "./projectResourceMutation";
import { remapExpandedResourceHierarchy } from "../../../app/editor/resourceStateHelpers";
import type { WorkbenchState } from "../../../app/storeTypes";

type Get = () => WorkbenchState;
type Set = (
  partial:
    | Partial<WorkbenchState>
    | ((state: WorkbenchState) => Partial<WorkbenchState>),
) => void;

const MAX_FILE_RENAME_ERROR_UNITS = 2_048;
const CLOSE_TABS_BEFORE_RENAME =
  "Close file and diff tabs for the source and target before renaming.";

type RenameKind = "file" | "folder";

function matchesRenamePath(
  candidate: ResourceRef | null | undefined,
  source: ResourceRef,
  target: ResourceRef,
  kind: RenameKind,
) {
  const match = kind === "folder" ? sameOrDescendantResource : sameResource;
  return match(candidate, source) || match(candidate, target);
}

function hasResourceTab(
  state: WorkbenchState,
  source: ResourceRef,
  target: ResourceRef,
  kind: RenameKind,
) {
  return state.tabs.some(
    (tab) =>
      (tab.kind === "file" || tab.kind === "diff") &&
      matchesRenamePath(tab.resource, source, target, kind),
  );
}

/**
 * Reads the store and claims the rename before its first await, so a second
 * rename asked for meanwhile is refused.
 */
export async function renameProjectResource(
  get: Get,
  set: Set,
  kind: RenameKind,
  source: ResourceRef,
  basename: string,
): Promise<boolean> {
  let target: ResourceRef;
  try {
    target =
      kind === "file"
        ? renameTargetResource(source, basename)
        : renameFolderTargetResource(source, basename);
  } catch (error) {
    set({
      fileRenameError: boundedError(
        error,
        MAX_FILE_RENAME_ERROR_UNITS,
        "utf16",
      ),
    });
    return false;
  }

  let validators: typeof FileRenameResult | null = null;

  return projectResourceMutation(get, set, {
    source,
    allowRootSource: kind === "file",
    blockOnOpenFile: false,
    isValidSource: (sourceEntry, sourceListing) =>
      kind === "file"
        ? sourceEntry?.kind === "file"
        : source.relativePath !== "" &&
          sourceEntry?.kind === "directory" &&
          sourceListing?.phase === "ready" &&
          !sourceListing.value.truncated &&
          sourceListing.value.entries.length === 0,
    invalidSourceError: `Select one visible ${kind === "file" ? "regular file" : "empty folder"} in an available project root to rename.`,
    hasOpenResource: (state) =>
      hasResourceTab(state, source, target, kind) ||
      matchesRenamePath(state.activeEditor?.resource, source, target, kind),
    openResourceError: CLOSE_TABS_BEFORE_RENAME,
    throwOnOpenBeforePersist: true,
    getRequestGeneration: (state) => state.fileRenameRequestGeneration,
    isInFlight: (state, requestGeneration) =>
      state.fileRenameInFlight &&
      state.fileRenameRequestGeneration === requestGeneration,
    setStart: (requestGeneration) => ({
      fileRenameInFlight: true,
      fileRenameError: null,
      fileRenameNotice: null,
      fileRenameRequestGeneration: requestGeneration,
    }),
    setError: (message) => ({ fileRenameError: message }),
    setClearInFlight: () => ({ fileRenameInFlight: false }),
    preload: async () => {
      validators = await import("../explorer/fileRenameResult");
    },
    execute: ({
      projectId,
      projectGeneration,
      transitionEpoch,
      currentLayout,
    }) => {
      const request = {
        projectId,
        projectGeneration,
        expectedTransitionEpoch: transitionEpoch,
        source,
        basename,
        currentLayout,
      };
      const projectPort = getWorkbenchPorts().project;
      return kind === "file"
        ? projectPort.renameProjectFile(request)
        : projectPort.renameProjectFolder(request);
    },
    commit: async (
      result,
      {
        projectId,
        projectGeneration,
        transitionEpoch,
        requestGeneration,
        parent,
      },
    ) => {
      const { validateFileRenameResult, validateFolderRenameResult } =
        validators!;
      const resourceConfirmed = (
        kind === "file" ? validateFileRenameResult : validateFolderRenameResult
      )(result, {
        projectId,
        projectGeneration,
        transitionEpoch,
        source,
        target,
      });
      const typed = result as RenameProjectFolderResult;
      set((state) => ({
        ...projectResourceMutationState(state, typed, {
          parent,
          confirmedSelection: typed.target,
          extraDiffTarget: typed.target,
          expandedDirectories: remapExpandedResourceHierarchy(
            state.expandedDirectories,
            typed.source,
            typed.target,
          ),
        }),
        projectGeneration: nextProjectGeneration(projectGeneration),
        projectTransitioning: false,
        fileRenameInFlight: false,
        fileRenameError: null,
        fileRenameNotice: typed.warning,
        fileRenameRequestGeneration: requestGeneration,
      }));
      if (!resourceConfirmed) {
        await get().loadDirectory(parent);
      }
      if (!typed.snapshot || typed.snapshot.repositories.roots.length === 0) {
        void get().refreshRepository();
      }
      return true;
    },
  });
}

export async function renameReleasingFile(
  get: Get,
  set: Set,
  source: ResourceRef,
  basename: string,
): Promise<boolean> {
  const rename = () =>
    renameProjectResource(get, set, "file", source, basename);
  let target: ResourceRef;
  try {
    target = renameTargetResource(source, basename);
  } catch {
    return rename();
  }
  const { moveReleasingFile } =
    await import("../../../app/editor/openFileRelease");
  return moveReleasingFile(
    get,
    set,
    source,
    rename,
    // The selection moves to the target only when the rename is
    // confirmed; otherwise where the File is now is unknown.
    () =>
      sameResource(get().selectedResource, target)
        ? { kind: "renamed", target }
        : { kind: "gone" },
    (reason) => set({ fileRenameError: reason }),
  );
}
