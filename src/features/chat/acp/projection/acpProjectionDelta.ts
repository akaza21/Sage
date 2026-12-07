import type {
  AcpChatPage,
  AcpProjectionDeltaEvent,
  TurnProjection,
} from "../../../../domain/acp";
import { compareDecimalRevision } from "../../../../app/acp/acpProjectionMerge";

const byOrdinalId = <T extends { ordinal: number; id: string }>(
  left: T,
  right: T,
) => left.ordinal - right.ordinal || left.id.localeCompare(right.id);

export function applyDeltaToPage(
  current: AcpChatPage,
  event: AcpProjectionDeltaEvent,
): AcpChatPage | null {
  if (
    current.projectId !== event.projectId ||
    current.chatId !== event.chatId ||
    current.currentSessionId !== event.sessionId
  ) {
    return null;
  }
  const turnIndex = current.turns.findIndex(
    (turn) => turn.id === event.turnId && turn.sessionId === event.sessionId,
  );
  if (turnIndex < 0) return null;
  const target = current.turns[turnIndex]!;
  const nextItems = target.items.slice();
  const indexById = new Map(nextItems.map((item, idx) => [item.id, idx]));
  let needsSort = false;
  for (const incoming of event.items) {
    const existingIndex = indexById.get(incoming.id);
    if (existingIndex === undefined) {
      const prevTail = nextItems.at(-1);
      if (prevTail && byOrdinalId(prevTail, incoming) > 0) needsSort = true;
      indexById.set(incoming.id, nextItems.length);
      nextItems.push(incoming);
    } else {
      const existing = nextItems[existingIndex]!;
      const cmp = compareDecimalRevision(incoming.revision, existing.revision);
      if (cmp !== null && cmp >= 0) {
        if (existing.ordinal !== incoming.ordinal) needsSort = true;
        nextItems[existingIndex] = incoming;
      }
    }
  }
  if (needsSort) nextItems.sort(byOrdinalId);
  const nextTurn: TurnProjection = {
    ...target,
    ...(event.turnRevision ? { revision: event.turnRevision } : {}),
    items: nextItems,
  };
  const nextTurns = current.turns.slice();
  nextTurns[turnIndex] = nextTurn;
  return {
    ...current,
    projectionRevision: event.projectionRevision,
    turns: nextTurns,
  };
}
