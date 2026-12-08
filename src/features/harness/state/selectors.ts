import { useWorkbenchStore } from "../../../app/store";
import type { WorkbenchState } from "../../../app/storeTypes";
import type { AcpChatPage, TurnProjection } from "../../../domain/acp";
import type { HarnessDefinition, ModelOption } from "../../../domain/harness";
import type { HarnessDiscoveryPhase } from "./types";

/** Every discovered harness, in discovery order. */
export function useHarnesses(): HarnessDefinition[] {
  return useWorkbenchStore((state) => state.harnesses);
}

/** The harness new chats start with; models derive from it. */
export function useSelectedHarnessId(): string | null {
  return useWorkbenchStore((state) => state.selectedHarnessId);
}

/** Where harness discovery stands (idle, running, ready or failed). */
export function useHarnessDiscoveryPhase(): HarnessDiscoveryPhase {
  return useWorkbenchStore((state) => state.harnessDiscoveryPhase);
}

/** The models the selected harness offers. */
export function useHarnessModels(): ModelOption[] {
  return useWorkbenchStore((state) => state.models);
}

/** The model new chats start with, or null for the harness default. */
export function useSelectedModelId(): string | null {
  return useWorkbenchStore((state) => state.selectedModelId);
}

export function useActiveAgentHarnessId(): string | null {
  return useWorkbenchStore((s) =>
    s.agentCenter === "draft" && s.newChatDraft
      ? s.newChatDraft.harnessId
      : s.selectedHarnessId,
  );
}

export function useCanCancelHarnessSignIn(
  bindingId: string | null | undefined,
  menuItem: boolean,
): boolean {
  return useWorkbenchStore(
    (state) =>
      menuItem &&
      Boolean(bindingId) &&
      state.pendingHarnessSignIn?.bindingId === bindingId,
  );
}

export function useHarnessRefreshRequirement(
  harness: HarnessDefinition,
  check: boolean,
): string | null {
  return useWorkbenchStore((state) => {
    if (!check || harness.installState !== "available") return null;
    if (!harness.accountModelDiscovery || !harness.bindingId) return null;
    if (!state.project || state.projectTransitioning)
      return "Open a workspace first.";
    if (state.selectedHarnessId !== harness.id)
      return `Select ${harness.name} to check sign-in.`;
    if (
      state.harnessDiscoveryPhase === "checking" ||
      state.pendingHarnessSignIn
    )
      return "Harness is busy.";
    return null;
  });
}

export function useTurnRecoveryHarness(
  page: AcpChatPage,
  turn: TurnProjection,
  done: boolean,
): HarnessDefinition | undefined {
  return useWorkbenchStore((s) => {
    if (done || s.chatUiById[page.chatId]?.errorKind === "signInRequired")
      return undefined;
    const id = page.sessions.find((x) => x.id === turn.sessionId)?.bindingId;
    return s.harnesses.find((e) => e.bindingId === id);
  });
}

export function readHarnessSignInSnapshot() {
  const s = useWorkbenchStore.getState();
  return {
    harnesses: s.harnesses,
    selectedHarnessId: s.selectedHarnessId,
    project: s.project,
    nativeTransitionEpoch: s.nativeTransitionEpoch,
    projectTransitioning: s.projectTransitioning,
    harnessAccount: s.harnessAccount,
    harnessDiscoveryPhase: s.harnessDiscoveryPhase,
    harnessAccountReadStartedAt: s.harnessAccountReadStartedAt,
    harnessRequestGeneration: s.harnessRequestGeneration,
    pendingHarnessSignIn: s.pendingHarnessSignIn,
  };
}

export function subscribeHarnessSignInState(listener: () => void) {
  return useWorkbenchStore.subscribe(listener);
}

export function selectDraftHarnessIfDraftMode(harnessId: string): boolean {
  const s = useWorkbenchStore.getState();
  if (s.agentCenter === "draft" && s.newChatDraft) {
    void s.selectDraftHarness(harnessId);
    return true;
  }
  return false;
}

export const dispatchSignInHarnessWith: WorkbenchState["signInHarnessWith"] = (
  ...args
) => useWorkbenchStore.getState().signInHarnessWith(...args);

export const dispatchLogoutHarness: WorkbenchState["logoutHarness"] = (
  ...args
) => useWorkbenchStore.getState().logoutHarness(...args);
