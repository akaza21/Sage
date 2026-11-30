import type { GetAcpChatPageRequest } from "../domain/acp";
import { decodeAcpGoal, type AcpGoalChangedV1 } from "../domain/acpGoal";
import { isTauriRuntime, listenNative } from "../ports/desktopRuntime";
import { acpDesktop } from "./acpDesktop";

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
