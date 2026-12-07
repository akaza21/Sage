import { boundedError } from "../../../domain/errors";
import {
  parentResource,
  resourceKey,
  sameOrDescendantResource,
  sameResource,
} from "../../../domain/resourceIdentity";
import type {
  BootstrapSnapshot,
  DirectoryListing,
  TrashProjectResourceResult,
  TrashResourceKind,
} from "../../../domain/project";
import type { ResourceRef } from "../../../domain/resource";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import {
  matchesProjectIntent,
  nextProjectGeneration,
} from "../../../app/project/projectIntent";
import {
  currentProjectLayout,
  hasBlockingResourceMutation,
} from "../../../app/project/projectProjection";
import { withoutResourceHierarchy } from "../../../app/editor/resourceStateHelpers";
import type { WorkbenchState } from "../../../app/storeTypes";

type Get = () => WorkbenchState;
type Set = (
  partial:
    | Partial<WorkbenchState>
    | ((state: WorkbenchState) => Partial<WorkbenchState>),
) => void;

const MAX_RESOURCE_MUTATION_ERROR_UNITS = 2_048;

interface ResourceMutationResultBase {
  source: ResourceRef;
  transitionEpoch: number;
  resourceConfirmed: boolean;
  parentListing: DirectoryListing | null;
  snapshot: BootstrapSnapshot | null;
  warning: string | null;
}

export function projectResourceMutationState(
  state: WorkbenchState,
  result: ResourceMutationResultBase,
  options: {
    parent: ResourceRef;
    confirmedSelection: ResourceRef;
    extraDiffTarget?: ResourceRef;
    expandedDirectories: Record<string, boolean>;
  },
) {
  const parentKey = resourceKey(options.parent);
  const directoryListings = withoutResourceHierarchy(
    state.directoryListings,
    result.source,
  );
  if (result.resourceConfirmed && result.parentListing) {
    delete directoryListings[parentKey];
    directoryListings[parentKey] = {
      phase: "ready" as const,
      value: result.parentListing,
    };
  } else {
    delete directoryListings[parentKey];
  }
  const diffs = options.extraDiffTarget
    ? withoutResourceHierarchy(
        withoutResourceHierarchy(state.diffs, result.source),
        options.extraDiffTarget,
      )
    : withoutResourceHierarchy(state.diffs, result.source);
  const snapshot = result.snapshot;
  const snapshotHasRepositories =
    snapshot !== null &&
    (snapshot.repositories.roots.length > 0 ||
      state.repositories.roots.length === 0);
  return {
    nativeTransitionEpoch: result.transitionEpoch,
    ...(snapshot
      ? {
          tabs: snapshot.tabs,
          archivedChats: snapshot.archivedChats,
          activeTabId: snapshot.activeTabId,
          selectedRootId: snapshot.selectedRootId,
          selectedResource: snapshot.selectedResource,
          ...(snapshotHasRepositories
            ? { repositories: snapshot.repositories }
            : {}),
          recoveryNotice: snapshot.recoveryNotice,
        }
      : result.resourceConfirmed
        ? {
            selectedRootId: options.confirmedSelection.rootId,
            selectedResource: options.confirmedSelection,
          }
        : {}),
    directoryListings,
    expandedDirectories: {
      ...options.expandedDirectories,
      [parentKey]: true,
    },
    diffs,
  };
}

interface ProjectResourceMutationSpec<
  TResult extends ResourceMutationResultBase,
> {
  source: ResourceRef;
  allowRootSource?: boolean;
  blockOnOpenFile?: boolean;
  isValidSource: (
    sourceEntry: DirectoryListing["entries"][number] | undefined,
    sourceListing: WorkbenchState["directoryListings"][string] | undefined,
  ) => boolean;
  invalidSourceError: string;
  hasOpenResource: (state: WorkbenchState) => boolean;
  openResourceError: string;
  throwOnOpenBeforePersist?: boolean;
  getRequestGeneration: (state: WorkbenchState) => number;
  isInFlight: (state: WorkbenchState, requestGeneration: number) => boolean;
  setStart: (requestGeneration: number) => Partial<WorkbenchState>;
  setError: (message: string) => Partial<WorkbenchState>;
  setClearInFlight: () => Partial<WorkbenchState>;
  preload?: () => Promise<void>;
  execute: (input: {
    projectId: string;
    projectGeneration: number;
    transitionEpoch: number;
    currentLayout: NonNullable<ReturnType<typeof currentProjectLayout>>;
  }) => Promise<TResult>;
  commit: (
    result: TResult,
    context: {
      projectId: string;
      projectGeneration: number;
      transitionEpoch: number;
      requestGeneration: number;
      parent: ResourceRef;
    },
  ) => Promise<boolean>;
}

/**
 * Shared guard, epoch/generation fencing, layout persistence, and error
 * settlement for project file/folder rename and trash mutations.
 */
export async function projectResourceMutation<
  TResult extends ResourceMutationResultBase,
>(
  get: Get,
  set: Set,
  spec: ProjectResourceMutationSpec<TResult>,
): Promise<boolean> {
  const state = get();
  const project = state.project;
  const projectGeneration = state.projectGeneration;
  const transitionEpoch = state.nativeTransitionEpoch;
  const toError = (error: unknown) =>
    boundedError(error, MAX_RESOURCE_MUTATION_ERROR_UNITS, "utf16");

  const root = project?.roots.find(
    (candidate) => candidate.id === spec.source.rootId,
  );
  const parent = parentResource(spec.source);
  const parentListing = state.directoryListings[resourceKey(parent)];
  const sourceEntry =
    parentListing?.phase === "ready"
      ? parentListing.value.entries.find((entry) =>
          sameResource(entry.resource, spec.source),
        )
      : undefined;
  const sourceListing = state.directoryListings[resourceKey(spec.source)];
  if (
    !project ||
    !root ||
    root.availability !== "available" ||
    (!spec.allowRootSource && spec.source.relativePath === "") ||
    hasBlockingResourceMutation(state, spec.blockOnOpenFile) ||
    !sameResource(state.selectedResource, spec.source) ||
    parentListing?.phase !== "ready" ||
    parentListing.value.truncated ||
    !spec.isValidSource(sourceEntry, sourceListing)
  ) {
    set(spec.setError(spec.invalidSourceError));
    return false;
  }
  if (spec.hasOpenResource(state)) {
    set(spec.setError(spec.openResourceError));
    return false;
  }

  const requestGeneration = nextProjectGeneration(
    spec.getRequestGeneration(state),
  );
  set({
    ...spec.setStart(requestGeneration),
    projectTransitioning: true,
  });
  const matches = () => {
    const current = get();
    return (
      matchesProjectIntent(current, projectGeneration, project.id) &&
      current.nativeTransitionEpoch === transitionEpoch &&
      current.projectTransitioning &&
      spec.isInFlight(current, requestGeneration)
    );
  };

  try {
    await get().flushActiveEditor();
    if (spec.preload) await spec.preload();
    if (!matches()) return false;
    if (!spec.throwOnOpenBeforePersist && spec.hasOpenResource(get())) {
      return false;
    }
    const currentLayout = currentProjectLayout(get());
    if (spec.throwOnOpenBeforePersist) {
      if (!currentLayout || spec.hasOpenResource(get())) {
        throw new Error(spec.openResourceError);
      }
    } else if (!currentLayout) {
      throw new Error("No active project layout is available.");
    }
    await getWorkbenchPorts().project.persistProjectLayout(
      currentLayout,
      transitionEpoch,
    );
    if (!matches() || spec.hasOpenResource(get())) return false;
    const result = await spec.execute({
      projectId: project.id,
      projectGeneration,
      transitionEpoch,
      currentLayout,
    });
    if (!matches()) return false;
    return await spec.commit(result, {
      projectId: project.id,
      projectGeneration,
      transitionEpoch,
      requestGeneration,
      parent,
    });
  } catch (error) {
    if (matches()) {
      set({
        ...spec.setClearInFlight(),
        ...spec.setError(toError(error)),
        projectTransitioning: false,
      });
    }
    return false;
  } finally {
    const latest = get();
    if (
      spec.getRequestGeneration(latest) === requestGeneration &&
      matchesProjectIntent(latest, projectGeneration, project.id)
    ) {
      set({
        ...spec.setClearInFlight(),
        projectTransitioning: false,
      });
    }
  }
}

const hasOpenResource = (s: WorkbenchState, source: ResourceRef) =>
  s.tabs.some(
    (t) =>
      (t.kind === "file" || t.kind === "diff") &&
      sameOrDescendantResource(t.resource, source),
  ) || sameOrDescendantResource(s.activeEditor?.resource, source);

export async function runTrashProjectResource(
  set: Set,
  get: Get,
  source: ResourceRef,
  kind: TrashResourceKind,
  trashLabel: string,
  validateTrash: (
    result: TrashProjectResourceResult,
    expected: {
      projectId: string;
      projectGeneration: number;
      transitionEpoch: number;
      source: ResourceRef;
    },
  ) => Pick<TrashProjectResourceResult, "outcome" | "resourceConfirmed">,
): Promise<boolean> {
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
    openResourceError: `Close file and diff tabs for the resource and its descendants before moving it to the ${trashLabel}.`,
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
    preload: async () => undefined,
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
      const validated = validateTrash(result, {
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
