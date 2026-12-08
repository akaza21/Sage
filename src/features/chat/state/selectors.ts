import { useWorkbenchStore } from "../../../app/store";
import type { WorkbenchState } from "../../../app/storeTypes";
import {
  useHarnesses,
  useOpenProjectId,
  useProjectTransitioning,
} from "../../../app/workbenchReads";
import { isTranscriptQuote } from "../../../domain/transcriptQuote";

type ChatUiEntry = NonNullable<WorkbenchState["chatUiById"][string]>;

const EMPTY_ATTACHED = [] as const;
const EMPTY_QUEUED = [] as const;

const readBoundChatField =
  <K extends keyof ChatUiEntry, F>(key: K, fallback: F) =>
  (boundChatId?: string | null): NonNullable<ChatUiEntry[K]> | F =>
    useWorkbenchStore(
      (state) =>
        (state.chatUiById[boundChatId ?? state.activeTabId ?? ""]?.[key] ??
          fallback) as NonNullable<ChatUiEntry[K]> | F,
    );

export function useChatUi(
  chatId: string | null | undefined,
): WorkbenchState["chatUiById"][string] | undefined {
  return useWorkbenchStore((state) =>
    chatId ? state.chatUiById[chatId] : undefined,
  );
}

export const useBoundChatErrorKind = /*#__PURE__*/ readBoundChatField(
  "errorKind",
  null,
);
export const useBoundChatErrorUnavailableReason =
  /*#__PURE__*/ readBoundChatField("errorUnavailableReason", null);
export const useBoundChatModeError = /*#__PURE__*/ readBoundChatField(
  "modeError",
  null,
);
export const useBoundChatModeErrorOwner = /*#__PURE__*/ readBoundChatField(
  "modeErrorOwner",
  null,
);
export const useBoundChatModeChanging = /*#__PURE__*/ readBoundChatField(
  "modeChanging",
  false,
);

export const usePendingFirstSendForChat = (chatId?: string) =>
  useWorkbenchStore((state) =>
    chatId && state.pendingFirstSend?.chatId === chatId
      ? state.pendingFirstSend
      : null,
  );

export const useBoundChatSending = (boundChatId?: string | null): boolean =>
  useWorkbenchStore((state) =>
    boundChatId
      ? (state.chatUiById[boundChatId]?.sending ?? false)
      : state.sending,
  );

export const useBoundChatError = (boundChatId?: string | null): string | null =>
  useWorkbenchStore((state) =>
    boundChatId
      ? (state.chatUiById[boundChatId]?.error ?? null)
      : state.chatError,
  );

export const useResolvedAcpChatId = (
  boundChatId?: string | null,
): string | null =>
  useWorkbenchStore(
    (state) =>
      boundChatId ??
      (state.tabs.find((tab) => tab.id === state.activeTabId)?.kind === "chat"
        ? state.activeTabId
        : null),
  );

export const useChatProjectReady = (): boolean =>
  useWorkbenchStore((state) => !!state.project && !state.projectTransitioning);

export const useActiveTabKind = () =>
  useWorkbenchStore(
    (state) =>
      state.tabs.find((tab) => tab.id === state.activeTabId)?.kind ?? null,
  );

export const useBoundComposerTextValue = (chatId?: string): string =>
  useWorkbenchStore((state) =>
    !chatId
      ? state.composerText
      : (state.chatUiById[chatId]?.composerText ??
        (state.activeTabId === chatId ? state.composerText : "")),
  );

export const useBoundAttachedContext = /*#__PURE__*/ readBoundChatField(
  "attachedContext",
  EMPTY_ATTACHED,
);

export const useChatHasTranscriptQuote = (chatId: string): boolean =>
  useWorkbenchStore((state) =>
    Boolean(state.chatUiById[chatId]?.attachedContext?.some(isTranscriptQuote)),
  );

export const useChatQueuedPrompts = /*#__PURE__*/ readBoundChatField(
  "queuedPrompts",
  EMPTY_QUEUED,
);

export const useModelsForSelectedHarness = (
  selectedHarnessId: string | null | undefined,
) =>
  useWorkbenchStore((s) =>
    selectedHarnessId === s.selectedHarnessId ? s.models : null,
  );

export const useActiveHarnessDiscoveryPhase = (
  selectedHarnessId: string | null | undefined,
  fallback?: WorkbenchState["harnessDiscoveryPhase"],
) =>
  useWorkbenchStore((s) =>
    selectedHarnessId === s.selectedHarnessId
      ? s.harnessDiscoveryPhase
      : (fallback ?? "ready"),
  );

export const useChatSelectedModelId = (chatId?: string): string | null =>
  useWorkbenchStore((state) =>
    chatId === undefined
      ? state.selectedModelId
      : (state.chatUiById[chatId]?.modelId ?? null),
  );

export const useChatOwnedHarnessId = (
  chatId?: string,
): string | null | undefined =>
  useWorkbenchStore((state) =>
    chatId ? state.chatUiById[chatId]?.harnessId : null,
  );

export function useChatHarnessControlsState(
  selectedHarnessId: string | null | undefined,
  discoveryPhase?: WorkbenchState["harnessDiscoveryPhase"],
) {
  return {
    harnesses: useHarnesses(),
    internalProject: useWorkbenchStore((s) => s.project?.isInternal === true),
    hasProjects: useWorkbenchStore((s) => s.projects.length > 0),
    projectId: useOpenProjectId(),
    projectTransitioning: useProjectTransitioning(),
    globalModels: useModelsForSelectedHarness(selectedHarnessId),
    activeDiscoveryPhase: useActiveHarnessDiscoveryPhase(
      selectedHarnessId,
      discoveryPhase,
    ),
  };
}
