import { useWorkbenchStore } from "../../../app/store";
import type { WorkbenchState } from "../../../app/storeTypes";
import { callAction, getField, readField } from "../../../app/workbenchReads";
import {
  currentProjectLayout,
  draftOwnedChatId,
  selectProjectSwitchBlocked,
} from "../../project";

type ChatUiEntry = NonNullable<WorkbenchState["chatUiById"][string]>;

const EMPTY_ATTACHED = [] as const;

const readBoundChatField =
  <K extends keyof ChatUiEntry, F>(key: K, fallback: F) =>
  (boundChatId?: string | null): NonNullable<ChatUiEntry[K]> | F =>
    useWorkbenchStore(
      (state) =>
        (state.chatUiById[boundChatId ?? state.activeTabId ?? ""]?.[key] ??
          fallback) as NonNullable<ChatUiEntry[K]> | F,
    );

export const usePendingFirstSend = /*#__PURE__*/ readField("pendingFirstSend");
export const useChatQueuedTurnBarrier = /*#__PURE__*/ readBoundChatField(
  "queuedTurnBarrier",
  null,
);
export const useChatKnownTurnOrder = /*#__PURE__*/ readBoundChatField(
  "knownTurnOrder",
  null,
);
export const useDraftCommandsHarnessId = (
  on: boolean,
  coldBinding: string | null,
) =>
  useWorkbenchStore((s) =>
    on
      ? s.newChatDraft?.harnessId
      : coldBinding !== null
        ? coldBinding
          ? s.harnesses.find((h) => h.bindingId === coldBinding)?.id
          : s.selectedHarnessId
        : undefined,
  );
export const useDraftCommandsProjectId = (
  on: boolean,
  coldBinding: string | null,
) =>
  useWorkbenchStore((s) =>
    on
      ? s.newChatDraft?.projectId
      : coldBinding !== null
        ? s.project?.id
        : null,
  );
export const useChatAttachedContextList = (chatId: string) =>
  useWorkbenchStore(
    (s) => s.chatUiById[chatId]?.attachedContext ?? EMPTY_ATTACHED,
  );
export const useChatTranscriptBusy = (chatId: string): boolean =>
  useWorkbenchStore(
    (s) => s.projectTransitioning || Boolean(s.chatUiById[chatId]?.sending),
  );
export { useRepositoryControlsBusy as useComposerBranchBusy } from "../../../app/workbenchReads";
export const useDraftOwnsChat = (): boolean =>
  useWorkbenchStore((s) => !!draftOwnedChatId(s));
export const useActiveNewChatDraft = () =>
  useWorkbenchStore((s) => (s.agentCenter === "draft" ? s.newChatDraft : null));
export const useProjectSwitchBlocked = (): boolean =>
  useWorkbenchStore(selectProjectSwitchBlocked);

export const readCurrentChatProjectLayout = (activeTabId?: string | null) =>
  currentProjectLayout(useWorkbenchStore.getState(), activeTabId);
export const setTerminalHandoffState = (
  terminalHandoff: WorkbenchState["terminalHandoff"],
): void => useWorkbenchStore.setState({ terminalHandoff });
export const clearTerminalHandoffIfMatches = (
  handoff: WorkbenchState["terminalHandoff"],
): void => {
  if (useWorkbenchStore.getState().terminalHandoff === handoff)
    useWorkbenchStore.setState({ terminalHandoff: null });
};
export const setChatProjectCreationState = (patch: {
  error?: string | null;
  agentCenter?: WorkbenchState["agentCenter"];
  newChatDraft?: WorkbenchState["newChatDraft"];
}): void => useWorkbenchStore.setState(patch);
export const setChatTransitioningFlag = (projectTransitioning: boolean): void =>
  useWorkbenchStore.setState({ projectTransitioning });
export const setBrowserSideChatClosedTabs = (
  tabs: WorkbenchState["tabs"],
  activeTabId: string | null,
): void => useWorkbenchStore.setState({ tabs, activeTabId });
export const subscribeChatHandoffFence = (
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
) => useWorkbenchStore.subscribe((state) => onState(state));

export const dispatchSelectDraftHarness =
  /*#__PURE__*/ callAction("selectDraftHarness");
export const dispatchSelectDraftModel =
  /*#__PURE__*/ callAction("selectDraftModel");
export const dispatchDiscardNewChatDraft = /*#__PURE__*/ callAction(
  "discardNewChatDraft",
);
export const dispatchReloadNewChatDraft =
  /*#__PURE__*/ callAction("reloadNewChatDraft");
export const dispatchSetChatProject =
  /*#__PURE__*/ callAction("setChatProject");
export const useCreateProject = /*#__PURE__*/ readField("createProject");
export const useHarnessDiscoveryError = /*#__PURE__*/ readField(
  "harnessDiscoveryError",
);
export const useHarnessDiscoveryFailureReason = /*#__PURE__*/ readField(
  "harnessDiscoveryFailureReason",
);
export const useChatSessionId = /*#__PURE__*/ readField("sessionId");
export const useTurnChanges = /*#__PURE__*/ readField("turnChanges");
export const useDraftFocusRequest =
  /*#__PURE__*/ readField("draftFocusRequest");
export const useHandoffChat = /*#__PURE__*/ readField("handoffChat");
export const readChatOwnershipEpoch =
  /*#__PURE__*/ getField("chatOwnershipEpoch");
export const readNewChatDraft = /*#__PURE__*/ getField("newChatDraft");
export const dispatchAddProjectRoot =
  /*#__PURE__*/ callAction("addProjectRoot");
export const dispatchSendNewChatDraft =
  /*#__PURE__*/ callAction("sendNewChatDraft");
export const dispatchUpdateNewChatDraft =
  /*#__PURE__*/ callAction("updateNewChatDraft");
export function dispatchContinueInNewChat(): void {
  const s = useWorkbenchStore.getState();
  void s.openNewChatDraft(s.project?.isInternal ? null : s.project?.id);
}
