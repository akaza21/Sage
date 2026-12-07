import type {
  AcpChatPage,
  AcpMutationResult,
  AcpSessionMutationIntent,
  GetAcpChatPageRequest,
} from "../domain/acp";
import {
  decodeAcpGoal,
  type AcpGoalChangedV1,
  type GoalMutationAction,
} from "../domain/acp/acpGoal";
import { isTauriRuntime, listenNative } from "../ports/desktopRuntime";
import { acpDesktop, invokeAcpMutation } from "./acpDesktop";

export function getGoalChatPage(request: GetAcpChatPageRequest) {
  return acpDesktop.getChatPage(request, decodeAcpGoal);
}

export async function subscribeGoalChanges(
  onChange: (event: AcpGoalChangedV1) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) return () => undefined;
  const { subscribeGoalChanges } = await import("./acpGoalSubscription");
  return subscribeGoalChanges(onChange, listenNative);
}

// Goal mutation commands load with their controls, separately from chat reads.
export const goalMutations = {
  pauseExistingGoal(
    request: AcpSessionMutationIntent,
  ): Promise<AcpMutationResult> {
    return invokeAcpMutation("pause_existing_goal", request, decodeAcpGoal);
  },
  setGoal(
    request: AcpSessionMutationIntent & { objective: string },
  ): Promise<AcpMutationResult> {
    return invokeAcpMutation("set_goal", request, decodeAcpGoal);
  },
  clearExistingGoal(
    request: AcpSessionMutationIntent,
  ): Promise<AcpMutationResult> {
    return invokeAcpMutation("clear_existing_goal", request, decodeAcpGoal);
  },
};

export function canMutateGoal(
  page: AcpChatPage | null | undefined,
  action?: GoalMutationAction,
): boolean {
  const session = page?.sessions?.find(
    (item) => item.id === page.currentSessionId,
  );
  if (!session?.runtimeEpoch || !session.capabilities.goal) return false;
  const goal = session.capabilities.goal;
  if (!goal.observes && (action === "set" || action === "clear"))
    return goal[action];
  if (action === "set")
    return (
      goal.set && (page?.goal?.kind === "noGoal" || page?.goal?.kind === "goal")
    );
  return (
    page?.goal?.kind === "goal" &&
    (action ? goal[action] : goal.set || goal.pause || goal.clear)
  );
}
