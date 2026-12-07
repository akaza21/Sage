import { useMemo } from "react";
import type {
  AcpChatPage,
  ProjectGeneration,
  TurnProjection,
} from "../../../../domain/acp";
import type { AcpUsageRequest } from "../../../../domain/acp/acpUsage";

export type ChatUsage = NonNullable<TurnProjection["usage"]>;

/** A zero count clears the context: a compaction whose size no model call has stated yet. */
export function currentChatUsage(page: AcpChatPage | null): ChatUsage | null {
  if (!page?.currentSessionId) return null;
  let current: ChatUsage | null = null;
  for (const turn of page.turns) {
    if (turn.sessionId !== page.currentSessionId || !turn.usage) continue;
    current = turn.usage.totalTokens === 0 ? null : turn.usage;
  }
  return current;
}

/** The usage read for the current session, once the harness serves usage. */
export function useUsageRequest(
  page:
    | Pick<
        AcpChatPage,
        "sessions" | "currentSessionId" | "projectId" | "chatId" | "usage"
      >
    | null
    | undefined,
  projectGeneration: number,
  served = page?.usage ?? false,
): AcpUsageRequest | null {
  const session = page?.sessions.find(
    (candidate) => candidate.id === page.currentSessionId,
  );
  const projectId = page?.projectId;
  const chatId = page?.chatId;
  const sessionId = session?.id;
  const runtimeEpoch = session?.runtimeEpoch;
  return useMemo(() => {
    if (!served || !projectId || !chatId || !sessionId || !runtimeEpoch) {
      return null;
    }
    return {
      projectId,
      projectGeneration: String(projectGeneration) as ProjectGeneration,
      chatId,
      sessionId,
      runtimeEpoch,
    };
  }, [served, projectId, chatId, sessionId, runtimeEpoch, projectGeneration]);
}
