import { agentSessionFixture } from "../domain/acpProjection.fixture";

type TurnState = "running" | "completed" | "failed";

/**
 * A bounded page as Rust answers `get_acp_chat_page`: one hot session and
 * one Turn per entry (Rust sends at most 20 per page), each holding a single assistant answer
 * `Answer <turn id>`. It passes the app's real wire validators.
 */
export function nativeChatPage(
  chatId: string,
  turns: ReadonlyArray<string | { id: string; state: TurnState }>,
  {
    projectId = "project-1",
    revision = 1,
    nextCursor = null as string | null,
  } = {},
) {
  return {
    projectId,
    chatId,
    title: "Durable chat",
    projectionRevision: String(revision),
    currentSessionId: "session-a",
    sessions: [
      agentSessionFixture({
        state: "active",
        residency: "hot",
        runtimeEpoch: "1" as never,
      }),
    ],
    turns: turns.map((entry, ordinal) => {
      const { id, state } =
        typeof entry === "string"
          ? { id: entry, state: "completed" as TurnState }
          : entry;
      const terminalAt = state === "running" ? null : 1;
      return {
        id,
        sessionId: "session-a",
        runtimeEpoch: "1",
        ordinal,
        state,
        revision: String(revision),
        createdAt: 1,
        updatedAt: 1,
        terminalAt,
        items: [
          {
            id: `${id}-answer`,
            projectId,
            chatId,
            sessionId: "session-a",
            turnId: id,
            runtimeEpoch: "1",
            ordinal: 0,
            origin: "primary",
            activityId: null,
            kind: "text",
            lifecycle: state === "running" ? "streaming" : "completed",
            toolState: null,
            revision: "1",
            createdAt: 1,
            updatedAt: 1,
            terminalAt,
            payload: { role: "assistant", text: `Answer ${id}` },
          },
        ],
        activities: [],
      };
    }),
    nextCursor,
  };
}
