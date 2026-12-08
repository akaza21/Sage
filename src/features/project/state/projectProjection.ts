import type { ProjectLayoutRequest } from "../../../domain/chat";
import type { ModelOption } from "../../../domain/harness";
import type {
  BootstrapSnapshot,
  ProjectSummary,
} from "../../../domain/project";
import { browserLiveTabs } from "../../../ports/nativeBrowserPort";
import { preferredAvailableHarness } from "../../../domain/harness";
import type { WorkbenchState } from "../../../app/storeTypes";
import { positionTab } from "../../../domain/tabState";

export function currentProjectLayout(
  state: Pick<
    WorkbenchState,
    "project" | "tabs" | "activeTabId" | "selectedRootId" | "selectedResource"
  >,
  activeTabId = state.activeTabId,
): ProjectLayoutRequest | null {
  if (!state.project) return null;
  return {
    projectId: state.project.id,
    tabs:
      new Set(state.tabs.map((tab) => tab.position)).size === state.tabs.length
        ? state.tabs
        : state.tabs.map(positionTab),
    activeTabId,
    selectedRootId: state.selectedRootId,
    // Root selection is represented by `selectedRootId` alone; Rust rejects
    // an empty `selectedResource.relativePath` when persisting a layout.
    selectedResource: state.selectedResource?.relativePath
      ? state.selectedResource
      : null,
  };
}

export async function reconcileLiveBrowserTabs(
  snapshot: BootstrapSnapshot,
): Promise<BootstrapSnapshot> {
  if (!snapshot.tabs.some((t) => t.kind === "browser" && t.status === "closed"))
    return snapshot;
  let live: Set<string>;
  try {
    live = new Set(await browserLiveTabs());
  } catch {
    return snapshot;
  }
  return {
    ...snapshot,
    tabs: snapshot.tabs.map((tab) => {
      if (
        tab.kind !== "browser" ||
        tab.status !== "closed" ||
        !live.has(tab.id)
      )
        return tab;
      const { status: _closed, ...reopened } = tab;
      return reopened;
    }),
  };
}

/** The native bootstrap also names the restored harness's last listing. */
type BootstrapReply = BootstrapSnapshot & {
  rememberedModels?: ModelOption[];
  workbenchLayout?: unknown;
};

export function hasFileMoveOrTransition(state: WorkbenchState): boolean {
  return (
    state.projectTransitioning ||
    state.fileRenameInFlight ||
    state.resourceTrashInFlight
  );
}

export function hasCreateMoveOrTransition(state: WorkbenchState): boolean {
  return (
    hasFileMoveOrTransition(state) ||
    state.fileCreateInFlight ||
    state.folderCreateInFlight
  );
}

export function hasBlockingResourceMutation(
  state: WorkbenchState,
  includeCommit = true,
): boolean {
  return (
    hasCreateMoveOrTransition(state) ||
    state.repositoryRefreshing ||
    state.repositoryMutation !== null ||
    (includeCommit && state.repositoryCommit !== null)
  );
}

export function patchSameProjectProjection(
  state: WorkbenchState,
  snapshot: BootstrapReply,
) {
  const selectedHarnessId = snapshot.sessionId
    ? snapshot.selectedHarnessId
    : (preferredAvailableHarness(snapshot.harnesses, snapshot.selectedHarnessId)
        ?.id ?? null);
  const sameHarness = selectedHarnessId === state.selectedHarnessId;
  return {
    nativeTransitionEpoch: snapshot.transitionEpoch,
    phase: "ready" as const,
    error: null,
    projects: snapshot.projects,
    unscopedChats: snapshot.unscopedChats ?? [],
    project: snapshot.project,
    tabs: snapshot.tabs,
    archivedChats: snapshot.archivedChats,
    activeTabId: snapshot.activeTabId,
    selectedRootId: snapshot.selectedRootId,
    selectedResource: snapshot.selectedResource,
    harnesses: snapshot.harnesses,
    selectedHarnessId,
    selectedModelId:
      selectedHarnessId === snapshot.selectedHarnessId
        ? snapshot.selectedModelId
        : null,
    sessionId: snapshot.sessionId,
    messages: snapshot.messages,
    ...(snapshot.repositories.roots.length > 0 && {
      repositories: snapshot.repositories,
    }),
    turnChanges: snapshot.turnChanges,
    recoveryNotice: snapshot.recoveryNotice,
    ...(!sameHarness && {
      models: snapshot.rememberedModels ?? [],
      harnessDiscoveryPhase: "idle" as const,
      harnessDiscoveryError: null,
      harnessAccount: null,
    }),
    composerText: "",
    sending: false,
  };
}

export function snapshotProjection(snapshot: BootstrapReply) {
  const selectedHarnessId = snapshot.sessionId
    ? snapshot.selectedHarnessId
    : (preferredAvailableHarness(snapshot.harnesses, snapshot.selectedHarnessId)
        ?.id ?? null);
  return {
    nativeTransitionEpoch: snapshot.transitionEpoch,
    phase: "ready" as const,
    error: null,
    projects: snapshot.projects,
    unscopedChats: snapshot.unscopedChats ?? [],
    project: snapshot.project,
    tabs: snapshot.tabs,
    archivedChats: snapshot.archivedChats,
    activeTabId: snapshot.activeTabId,
    selectedRootId: snapshot.selectedRootId,
    selectedResource: snapshot.selectedResource,
    harnesses: snapshot.harnesses,
    selectedHarnessId,
    selectedModelId:
      selectedHarnessId === snapshot.selectedHarnessId
        ? snapshot.selectedModelId
        : null,
    sessionId: snapshot.sessionId,
    messages: snapshot.messages,
    repositories: snapshot.repositories,
    repositoryRefreshing: false,
    repositoryRefreshSuperseded: false,
    repositoryMutation: null,
    repositoryMutationError: null,
    repositoryCommit: null,
    repositoryCommitError: null,
    turnChanges: snapshot.turnChanges,
    recoveryNotice: snapshot.recoveryNotice,
    directoryListings: {},
    expandedDirectories: {},
    diffs: {},
    activeEditor: null,
    fileNavigationTarget: null,
    pendingCloseTabId: null,
    fileCreateInFlight: false,
    fileCreateError: null,
    fileCreateNotice: null,
    folderCreateInFlight: false,
    folderCreateError: null,
    folderCreateNotice: null,
    fileRenameInFlight: false,
    fileRenameError: null,
    fileRenameNotice: null,
    resourceTrashInFlight: false,
    resourceTrashError: null,
    resourceTrashNotice: null,
    requestGenerations: {},
    // Native sends it only for a harness this projection keeps; shown until
    // the live listing answers, and never sent with.
    models: snapshot.rememberedModels ?? [],
    bootstrapWorkbenchLayout: snapshot.workbenchLayout,
    harnessDiscoveryPhase: "idle" as const,
    harnessDiscoveryError: null,
    harnessAccount: null,
    composerText: "",
    sending: false,
  };
}

export function selectOpenProject(
  state: Pick<WorkbenchState, "project">,
): ProjectSummary | null {
  return state.project;
}

export function selectProjectSwitchBlocked(
  state: Pick<
    WorkbenchState,
    "projectTransitioning" | "sending" | "chatUiById"
  >,
): boolean {
  return (
    state.projectTransitioning ||
    state.sending ||
    Object.values(state.chatUiById).some(
      (chat) => chat.sending || chat.modeChanging,
    )
  );
}
