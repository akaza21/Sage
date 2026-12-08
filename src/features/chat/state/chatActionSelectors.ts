import { useWorkbenchStore } from "../../../app/store";
import type { WorkbenchState } from "../../../app/storeTypes";
import type {
  ChatOwnershipEntry,
  QueuedChatPrompt,
} from "../../../domain/chatOwnership";
import type { ProjectTransitionResult } from "../../../domain/project";
import { currentProjectLayout, nextProjectGeneration } from "../../project";
import {
  changeQueuedChatPrompt,
  persistQueuedChatPrompt,
} from "./chatQueueActions";
import {
  commitIdentityChatResult,
  createChatTransitionContext,
} from "./chatTransitions";

export function readChatWorkbenchSnapshot() {
  const s = useWorkbenchStore.getState();
  return {
    phase: s.phase,
    error: s.error,
    project: s.project,
    projects: s.projects,
    unscopedChats: s.unscopedChats,
    tabs: s.tabs,
    archivedChats: s.archivedChats,
    activeTabId: s.activeTabId,
    selectedRootId: s.selectedRootId,
    selectedResource: s.selectedResource,
    sidebarOpen: s.sidebarOpen,
    sidebarView: s.sidebarView,
    projectGeneration: s.projectGeneration,
    nativeTransitionEpoch: s.nativeTransitionEpoch,
    projectTransitioning: s.projectTransitioning,
    chatOwnershipEpoch: s.chatOwnershipEpoch,
    chatUiById: s.chatUiById,
    composerText: s.composerText,
    harnesses: s.harnesses,
    selectedHarnessId: s.selectedHarnessId,
    selectedModelId: s.selectedModelId,
    models: s.models,
    agentCenter: s.agentCenter,
    newChatDraft: s.newChatDraft,
    pendingFirstSend: s.pendingFirstSend,
    terminalHandoff: s.terminalHandoff,
    repositories: s.repositories,
    directoryListings: s.directoryListings,
  };
}

export function readCurrentChatProjectLayout(activeTabId?: string | null) {
  const s = useWorkbenchStore.getState();
  return currentProjectLayout(s, activeTabId);
}

export function setPendingFirstSendState(
  pendingFirstSend: WorkbenchState["pendingFirstSend"],
): void {
  useWorkbenchStore.setState({ pendingFirstSend });
}

export function setTerminalHandoffState(
  terminalHandoff: WorkbenchState["terminalHandoff"],
): void {
  useWorkbenchStore.setState({ terminalHandoff });
}

export function clearTerminalHandoffIfMatches(
  handoff: WorkbenchState["terminalHandoff"],
): void {
  if (useWorkbenchStore.getState().terminalHandoff === handoff) {
    useWorkbenchStore.setState({ terminalHandoff: null });
  }
}

export function setNewChatDraftFileRevision(
  token: string,
  revision: string | null,
): void {
  const draft = useWorkbenchStore.getState().newChatDraft;
  if (draft?.fileToken === token && (draft.fileRevision ?? null) !== revision) {
    useWorkbenchStore.setState({
      newChatDraft: { ...draft, fileRevision: revision },
    });
  }
}

export function setChatProjectCreationState(patch: {
  error?: string | null;
  agentCenter?: WorkbenchState["agentCenter"];
  newChatDraft?: WorkbenchState["newChatDraft"];
}): void {
  useWorkbenchStore.setState(patch);
}

export function setChatTransitioningFlag(projectTransitioning: boolean): void {
  useWorkbenchStore.setState({ projectTransitioning });
}

export function setBrowserSideChatClosedTabs(
  tabs: WorkbenchState["tabs"],
  activeTabId: string | null,
): void {
  useWorkbenchStore.setState({ tabs, activeTabId });
}

export function updateOwnedChatQueueState(
  chatId: string | undefined,
  change: Partial<
    Pick<ChatOwnershipEntry, "queuedTurnBarrier" | "knownTurnOrder">
  >,
  laterTurnOrder: (
    next: NonNullable<ChatOwnershipEntry["knownTurnOrder"]>,
    prev: NonNullable<ChatOwnershipEntry["knownTurnOrder"]>,
  ) => boolean,
): void {
  const state = useWorkbenchStore.getState();
  const ownerId = chatId ?? state.activeTabId;
  const intent = ownerId ? state.captureChatOwnership(ownerId) : null;
  if (!intent) return;
  useWorkbenchStore.setState((current) => {
    if (
      current.project?.id !== intent.projectId ||
      current.chatOwnershipEpoch !== intent.ownershipEpoch
    )
      return current;
    const owned = current.chatUiById[intent.chatId];
    if (!owned) return current;
    if (
      change.knownTurnOrder &&
      owned.knownTurnOrder &&
      !laterTurnOrder(change.knownTurnOrder, owned.knownTurnOrder)
    )
      return current;
    return {
      chatUiById: {
        ...current.chatUiById,
        [intent.chatId]: { ...owned, ...change },
      },
    };
  });
}

export function persistChatQueueInStore(
  chatId: string | undefined,
  bindingId: string,
  modelId: string | null,
) {
  return persistQueuedChatPrompt(useWorkbenchStore, chatId, bindingId, modelId);
}

export function changeChatQueuePromptInStore(
  chatId: string | undefined,
  id: string,
  status: QueuedChatPrompt["status"] | "deleted",
) {
  return changeQueuedChatPrompt(useWorkbenchStore, chatId, id, status);
}

export async function runChatIdentityTransition(spec: {
  failedMessage: string;
  invoke: (
    layout: NonNullable<ReturnType<typeof currentProjectLayout>>,
    expectedTransitionEpoch: number,
  ) => Promise<ProjectTransitionResult>;
}): Promise<{ committed: boolean; error: string | null }> {
  const { setState: set, getState: get } = useWorkbenchStore;
  const layout = currentProjectLayout(get());
  if (!layout || get().projectTransitioning) {
    return {
      committed: false,
      error: "Wait for the current project operation.",
    };
  }
  const context = createChatTransitionContext(set, get);
  set({ projectTransitioning: true, error: null });
  const committed = await commitIdentityChatResult({
    set,
    get,
    applyProjection: context.applyProjection,
    loadAuthoritativeProjection: context.loadAuthoritativeProjection,
    failedMessage: spec.failedMessage,
    invoke: () => spec.invoke(layout, get().nativeTransitionEpoch),
  });
  if (committed) return { committed: true, error: null };
  const reason = get().error;
  set({ error: null });
  return { committed: false, error: reason };
}

export async function applySideChatSnapshotProjection(
  snapshot: Parameters<
    ReturnType<typeof createChatTransitionContext>["applyProjection"]
  >[0],
) {
  const { setState: set, getState: get } = useWorkbenchStore;
  const context = createChatTransitionContext(set, get);
  const generation = nextProjectGeneration(get().projectGeneration);
  set({ projectGeneration: generation });
  await context.applyProjection(snapshot, generation);
}

export function subscribeArchivedChatChanges(
  onChanged: (
    next: Pick<WorkbenchState, "archivedChats" | "projects" | "unscopedChats">,
    prev: Pick<WorkbenchState, "archivedChats" | "projects" | "unscopedChats">,
  ) => void,
) {
  return useWorkbenchStore.subscribe((state, previous) => {
    if (
      state.archivedChats === previous.archivedChats &&
      state.projects === previous.projects &&
      state.unscopedChats === previous.unscopedChats
    )
      return;
    onChanged(state, previous);
  });
}

export function subscribeDraftFileTokenRelease(
  onReleased: (token: string) => void,
) {
  return useWorkbenchStore.subscribe((state, previous) => {
    const token = previous.newChatDraft?.fileToken;
    if (token && state.newChatDraft?.fileToken !== token) onReleased(token);
  });
}

export function subscribeChatHandoffFence(
  onState: (
    state: Pick<
      WorkbenchState,
      | "project"
      | "projectGeneration"
      | "nativeTransitionEpoch"
      | "projectTransitioning"
      | "activeTabId"
    >,
  ) => void,
) {
  return useWorkbenchStore.subscribe((state) => onState(state));
}

export function subscribeChatTerminalHandoff(listener: () => void) {
  return useWorkbenchStore.subscribe(listener);
}

export const dispatchClearChatComposer: WorkbenchState["clearChatComposer"] = (
  ...args
) => useWorkbenchStore.getState().clearChatComposer(...args);
export const dispatchRestoreChatComposer: WorkbenchState["restoreChatComposer"] =
  (...args) => useWorkbenchStore.getState().restoreChatComposer(...args);
export const dispatchSetComposerText: WorkbenchState["setComposerText"] = (
  ...args
) => useWorkbenchStore.getState().setComposerText(...args);
export const dispatchSetChatHarnessSelection: WorkbenchState["setChatHarnessSelection"] =
  (...args) => useWorkbenchStore.getState().setChatHarnessSelection(...args);
export const dispatchSelectModel: WorkbenchState["selectModel"] = (...args) =>
  useWorkbenchStore.getState().selectModel(...args);
export const dispatchSelectDraftHarness: WorkbenchState["selectDraftHarness"] =
  (...args) => useWorkbenchStore.getState().selectDraftHarness(...args);
export const dispatchSelectDraftModel: WorkbenchState["selectDraftModel"] = (
  ...args
) => useWorkbenchStore.getState().selectDraftModel(...args);
export const dispatchDiscardNewChatDraft: WorkbenchState["discardNewChatDraft"] =
  (...args) => useWorkbenchStore.getState().discardNewChatDraft(...args);
export const dispatchReloadNewChatDraft: WorkbenchState["reloadNewChatDraft"] =
  (...args) => useWorkbenchStore.getState().reloadNewChatDraft(...args);
export const dispatchSetChatProject: WorkbenchState["setChatProject"] = (
  ...args
) => useWorkbenchStore.getState().setChatProject(...args);
export const dispatchRestoreChat: WorkbenchState["restoreChat"] = (...args) =>
  useWorkbenchStore.getState().restoreChat(...args);
export function dispatchContinueInNewChat(): void {
  const s = useWorkbenchStore.getState();
  void s.openNewChatDraft(s.project?.isInternal ? null : s.project?.id);
}

export function useChatSurfaceWorkspace() {
  const activeTabId = useWorkbenchStore((s) => s.activeTabId);
  const messages = useWorkbenchStore((s) => s.messages);
  const harnesses = useWorkbenchStore((s) => s.harnesses);
  const epoch = useWorkbenchStore((s) => s.nativeTransitionEpoch);
  const project = useWorkbenchStore((s) => s.project);
  const projectTransitioning = useWorkbenchStore((s) => s.projectTransitioning);
  const error = useWorkbenchStore((s) => s.error);
  return {
    activeTabId,
    messages,
    harnesses,
    epoch,
    project,
    projectTransitioning,
    error,
  };
}
