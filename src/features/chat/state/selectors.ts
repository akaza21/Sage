import { useWorkbenchStore } from "../../../app/store";
import type { WorkbenchState } from "../../../app/storeTypes";
import { isTranscriptQuote } from "../../../domain/transcriptQuote";
import { isTauriRuntime } from "../../../ports/nativeInvoke";
import { draftOwnedChatId, selectProjectSwitchBlocked } from "../../project";

type ProjectRoot = NonNullable<WorkbenchState["project"]>["roots"][number];

const EMPTY_ROOTS: ProjectRoot[] = [];
const EMPTY_ATTACHED = [] as const;
const EMPTY_QUEUED = [] as const;

const readChatField =
  <K extends keyof WorkbenchState>(key: K) =>
  (): WorkbenchState[K] =>
    useWorkbenchStore((state) => state[key]);

/** One chat's UI entry (sending, errors, queue), or undefined when unowned. */
export function useChatUi(
  chatId: string | null | undefined,
): WorkbenchState["chatUiById"][string] | undefined {
  return useWorkbenchStore((state) =>
    chatId ? state.chatUiById[chatId] : undefined,
  );
}

export const usePendingFirstSend = readChatField("pendingFirstSend");
export const useChatHarnesses = readChatField("harnesses");
export const useChatSelectedHarnessId = readChatField("selectedHarnessId");
export const useChatHarnessModels = readChatField("models");
export const useChatHarnessDiscoveryPhase = readChatField(
  "harnessDiscoveryPhase",
);

export function useChatQueuedTurnBarrier(chatId?: string) {
  return useWorkbenchStore(
    (state) =>
      state.chatUiById[chatId ?? state.activeTabId ?? ""]?.queuedTurnBarrier ??
      null,
  );
}

export function useChatKnownTurnOrder(chatId?: string) {
  return useWorkbenchStore(
    (state) =>
      state.chatUiById[chatId ?? state.activeTabId ?? ""]?.knownTurnOrder ??
      null,
  );
}

export function usePendingFirstSendForChat(chatId?: string) {
  return useWorkbenchStore((state) =>
    chatId && state.pendingFirstSend?.chatId === chatId
      ? state.pendingFirstSend
      : null,
  );
}

export function useBoundChatSending(boundChatId?: string | null): boolean {
  return useWorkbenchStore((state) =>
    boundChatId
      ? (state.chatUiById[boundChatId]?.sending ?? false)
      : state.sending,
  );
}

export function useBoundChatError(boundChatId?: string | null): string | null {
  return useWorkbenchStore((state) =>
    boundChatId
      ? (state.chatUiById[boundChatId]?.error ?? null)
      : state.chatError,
  );
}

export function useBoundChatErrorKind(boundChatId?: string | null) {
  return useWorkbenchStore(
    (state) =>
      state.chatUiById[boundChatId ?? state.activeTabId ?? ""]?.errorKind ??
      null,
  );
}

export function useBoundChatErrorUnavailableReason(
  boundChatId?: string | null,
) {
  return useWorkbenchStore(
    (state) =>
      state.chatUiById[boundChatId ?? state.activeTabId ?? ""]
        ?.errorUnavailableReason ?? null,
  );
}

export function useBoundChatModeError(boundChatId?: string | null) {
  return useWorkbenchStore(
    (state) =>
      state.chatUiById[boundChatId ?? state.activeTabId ?? ""]?.modeError ??
      null,
  );
}

export function useBoundChatModeErrorOwner(boundChatId?: string | null) {
  return useWorkbenchStore(
    (state) =>
      state.chatUiById[boundChatId ?? state.activeTabId ?? ""]
        ?.modeErrorOwner ?? null,
  );
}

export function useBoundChatModeChanging(boundChatId?: string | null): boolean {
  return useWorkbenchStore(
    (state) =>
      state.chatUiById[boundChatId ?? state.activeTabId ?? ""]?.modeChanging ??
      false,
  );
}

export function useResolvedAcpChatId(
  boundChatId?: string | null,
): string | null {
  return useWorkbenchStore(
    (state) =>
      boundChatId ??
      (state.tabs.find((tab) => tab.id === state.activeTabId)?.kind === "chat"
        ? state.activeTabId
        : null),
  );
}

export function useChatProjectReady(): boolean {
  return useWorkbenchStore(
    (state) => !!state.project && !state.projectTransitioning,
  );
}

export function useActiveTabKind() {
  return useWorkbenchStore(
    (state) =>
      state.tabs.find((tab) => tab.id === state.activeTabId)?.kind ?? null,
  );
}

export function useHarnessAccessModesByBinding(bindingId: string | undefined) {
  return useWorkbenchStore(
    (s) => s.harnesses.find((h) => h.bindingId === bindingId)?.accessModes,
  );
}

export function useHarnessNameByBinding(bindingId: string | undefined) {
  return useWorkbenchStore(
    (state) =>
      state.harnesses.find((entry) => entry.bindingId === bindingId)?.name,
  );
}

export function useDraftCommandsHarnessId(
  on: boolean,
  coldBinding: string | null,
) {
  const cold = coldBinding !== null;
  return useWorkbenchStore((s) =>
    on
      ? s.newChatDraft?.harnessId
      : cold
        ? coldBinding
          ? s.harnesses.find((h) => h.bindingId === coldBinding)?.id
          : s.selectedHarnessId
        : undefined,
  );
}

export function useDraftCommandsProjectId(
  on: boolean,
  coldBinding: string | null,
) {
  const cold = coldBinding !== null;
  return useWorkbenchStore((s) =>
    on ? s.newChatDraft?.projectId : cold ? s.project?.id : null,
  );
}

export function useProjectRootsOrEmpty(): ProjectRoot[] {
  return useWorkbenchStore((state) => state.project?.roots ?? EMPTY_ROOTS);
}

export function useDraftFileToken(draft: boolean): string | undefined {
  return useWorkbenchStore((state) =>
    draft ? state.newChatDraft?.fileToken : undefined,
  );
}

export function useBoundComposerTextValue(chatId?: string): string {
  return useWorkbenchStore((state) => {
    if (!chatId) return state.composerText;
    return (
      state.chatUiById[chatId]?.composerText ??
      (state.activeTabId === chatId ? state.composerText : "")
    );
  });
}

export function useBoundAttachedContext(chatId?: string) {
  return useWorkbenchStore((state) => {
    const ownerId = chatId ?? state.activeTabId;
    return ownerId
      ? (state.chatUiById[ownerId]?.attachedContext ?? EMPTY_ATTACHED)
      : EMPTY_ATTACHED;
  });
}

export function useChatAttachedContextList(chatId: string) {
  return useWorkbenchStore(
    (state) => state.chatUiById[chatId]?.attachedContext ?? EMPTY_ATTACHED,
  );
}

export function useChatTranscriptBusy(chatId: string): boolean {
  return useWorkbenchStore(
    (state) =>
      state.projectTransitioning || Boolean(state.chatUiById[chatId]?.sending),
  );
}

export function useChatHasTranscriptQuote(chatId: string): boolean {
  return useWorkbenchStore((state) =>
    Boolean(state.chatUiById[chatId]?.attachedContext?.some(isTranscriptQuote)),
  );
}

export function useChatQueuedPrompts(chatId?: string) {
  return useWorkbenchStore((state) => {
    const ownerId = chatId ?? state.activeTabId;
    return ownerId
      ? (state.chatUiById[ownerId]?.queuedPrompts ?? EMPTY_QUEUED)
      : EMPTY_QUEUED;
  });
}

export function useHasOpenChatTab(chatId: string | null | undefined): boolean {
  return useWorkbenchStore((state) =>
    Boolean(
      chatId &&
      state.tabs.some((tab) => tab.kind === "chat" && tab.id === chatId),
    ),
  );
}

export function useModelsForSelectedHarness(
  selectedHarnessId: string | null | undefined,
) {
  return useWorkbenchStore((s) =>
    selectedHarnessId === s.selectedHarnessId ? s.models : null,
  );
}

export function useActiveHarnessDiscoveryPhase(
  selectedHarnessId: string | null | undefined,
  fallback?: WorkbenchState["harnessDiscoveryPhase"],
) {
  return useWorkbenchStore((s) =>
    selectedHarnessId === s.selectedHarnessId
      ? s.harnessDiscoveryPhase
      : (fallback ?? "ready"),
  );
}

export function useChatSelectedModelId(chatId?: string): string | null {
  return useWorkbenchStore((state) =>
    chatId === undefined
      ? state.selectedModelId
      : (state.chatUiById[chatId]?.modelId ?? null),
  );
}

export function useChatOwnedHarnessId(
  chatId?: string,
): string | null | undefined {
  return useWorkbenchStore((state) =>
    chatId ? state.chatUiById[chatId]?.harnessId : null,
  );
}

export function useComposerBranchTargetProjectId(): string | null | undefined {
  return useWorkbenchStore((state) => {
    const draft = state.agentCenter === "draft" ? state.newChatDraft : null;
    return draft
      ? draft.targetProjectId === undefined
        ? draft.projectId
        : draft.targetProjectId
      : state.project?.isInternal
        ? null
        : state.project?.id;
  });
}

export function useComposerBranchBusy(): boolean {
  return useWorkbenchStore(
    (state) =>
      state.projectTransitioning ||
      state.repositoryRefreshing ||
      !!state.repositoryCheckout ||
      !!state.repositoryMutation ||
      !!state.repositoryCommit ||
      !!state.repositoryRemote,
  );
}

export function useProjectHasFolder(): boolean {
  return useWorkbenchStore((state) => !!state.project?.roots.length);
}

export function useDraftOwnsChat(): boolean {
  return useWorkbenchStore((state) => !!draftOwnedChatId(state));
}

export function useActiveNewChatDraft() {
  return useWorkbenchStore((state) =>
    state.agentCenter === "draft" ? state.newChatDraft : null,
  );
}

export function useProjectSwitchBlocked(): boolean {
  return useWorkbenchStore(selectProjectSwitchBlocked);
}

export function useBrowserPaneDisabledState(): boolean {
  return useWorkbenchStore(
    (state) =>
      !state.project ||
      state.projectTransitioning ||
      state.tabs.filter(
        (tab) => tab.kind === "browser" && tab.status !== "closed",
      ).length >= 64 ||
      !isTauriRuntime(),
  );
}

export function useChatHarnessControlsState(
  selectedHarnessId: string | null | undefined,
  discoveryPhase?: WorkbenchState["harnessDiscoveryPhase"],
) {
  const harnesses = useWorkbenchStore((s) => s.harnesses);
  const internalProject = useWorkbenchStore(
    (s) => s.project?.isInternal === true,
  );
  const hasProjects = useWorkbenchStore((s) => s.projects.length > 0);
  const projectId = useWorkbenchStore((s) => s.project?.id ?? null);
  const projectTransitioning = useWorkbenchStore((s) => s.projectTransitioning);
  const globalModels = useWorkbenchStore((s) =>
    selectedHarnessId === s.selectedHarnessId ? s.models : null,
  );
  const activeDiscoveryPhase = useWorkbenchStore((s) =>
    selectedHarnessId === s.selectedHarnessId
      ? s.harnessDiscoveryPhase
      : (discoveryPhase ?? "ready"),
  );
  return {
    harnesses,
    internalProject,
    hasProjects,
    projectId,
    projectTransitioning,
    globalModels,
    activeDiscoveryPhase,
  };
}
