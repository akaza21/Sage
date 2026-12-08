import { useWorkbenchStore } from "../../../app/store";
import type { AcpChatPage, TurnProjection } from "../../../domain/acp";
import type { HarnessDefinition } from "../../../domain/harness";

export type HarnessSignInState =
  | "unsupported"
  | "unknown"
  | "checking"
  | "signedIn"
  | "signedOut"
  | "unavailable"
  | "refused";

export interface HarnessSignInStatus {
  state: HarnessSignInState;
  checkedAt: number | null;
  evidenceAt: number | null;
}

export function useActiveAgentHarnessId(): string | null {
  return useWorkbenchStore((s) =>
    s.agentCenter === "draft" && s.newChatDraft
      ? s.newChatDraft.harnessId
      : s.selectedHarnessId,
  );
}

export function useTurnRecoveryHarness(
  page: AcpChatPage,
  turn: TurnProjection,
  done: boolean,
): HarnessDefinition | undefined {
  return useWorkbenchStore((s) => {
    if (done || s.chatUiById[page.chatId]?.errorKind === "signInRequired") {
      return undefined;
    }
    const id = page.sessions.find((x) => x.id === turn.sessionId)?.bindingId;
    return s.harnesses.find((e) => e.bindingId === id);
  });
}

export function selectDraftHarnessIfDraftMode(harnessId: string): boolean {
  const s = useWorkbenchStore.getState();
  if (s.agentCenter === "draft" && s.newChatDraft) {
    void s.selectDraftHarness(harnessId);
    return true;
  }
  return false;
}
