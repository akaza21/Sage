import type { AcpChatPage, TurnProjection } from "../../../../domain/acp";
import { utf8ByteLength } from "../../../../domain/text";

/**
 * Serialized sizes of Items and activities, keyed by object. The store never
 * mutates them, and a merge keeps the objects it does not replace, so a
 * refresh serializes only what changed instead of the whole retained page.
 */
const byteCache = new WeakMap<object, number>();

const jsonBytes = (value: unknown) => utf8ByteLength(JSON.stringify(value));

function cachedBytes(key: object, compute: () => number): number {
  let bytes = byteCache.get(key);
  if (bytes === undefined) byteCache.set(key, (bytes = compute()));
  return bytes;
}

function entriesByteLength(entries: readonly object[]): number {
  let total = Math.max(0, entries.length - 1);
  for (const entry of entries)
    total += cachedBytes(entry, () => jsonBytes(entry));
  return total;
}

function turnByteLength(turn: TurnProjection): number {
  return cachedBytes(
    turn,
    () =>
      jsonBytes({ ...turn, items: [], activities: [] }) +
      entriesByteLength(turn.items) +
      entriesByteLength(turn.activities),
  );
}

export const MAX_RETAINED_TURNS = 100;
export const MAX_RETAINED_ITEMS = 1_000;
export const MAX_RETAINED_BYTES = 8 * 1024 * 1024;

/** Exactly `utf8ByteLength(JSON.stringify(page))`, computed incrementally. */
export function pageByteLength(page: AcpChatPage): number {
  let total = jsonBytes({ ...page, turns: [] });
  total += Math.max(0, page.turns.length - 1);
  for (const turn of page.turns) total += turnByteLength(turn);
  return total;
}

function countItems(turns: readonly TurnProjection[]): number {
  return turns.reduce((total, turn) => total + turn.items.length, 0);
}

function countActivities(turns: readonly TurnProjection[]): number {
  return turns.reduce((total, turn) => total + turn.activities.length, 0);
}

function capTurnAndItemCounts(
  turns: readonly TurnProjection[],
): TurnProjection[] {
  const retained = turns.slice(-MAX_RETAINED_TURNS);

  let overflow = countItems(retained) - MAX_RETAINED_ITEMS;
  for (let index = 0; overflow > 0 && index < retained.length; index += 1) {
    const turn = retained[index];
    const remove = Math.min(overflow, turn.items.length);
    retained[index] = { ...turn, items: turn.items.slice(remove) };
    overflow -= remove;
  }
  return retained;
}

export function trimToByteLimit(page: AcpChatPage): {
  page: AcpChatPage;
  retainedBytes: number;
  retentionIncomplete: boolean;
} {
  const sourceTurnCount = page.turns.length;
  const sourceItemCount = countItems(page.turns);
  const sourceActivityCount = countActivities(page.turns);
  let turns = capTurnAndItemCounts(page.turns);
  let candidate = { ...page, turns };
  let retainedBytes = pageByteLength(candidate);
  while (retainedBytes > MAX_RETAINED_BYTES && turns.length > 1) {
    const excessRatio = (retainedBytes - MAX_RETAINED_BYTES) / retainedBytes;
    const remove = Math.max(1, Math.floor(turns.length * excessRatio));
    turns = turns.slice(remove);
    candidate = { ...candidate, turns };
    retainedBytes = pageByteLength(candidate);
  }

  while (
    retainedBytes > MAX_RETAINED_BYTES &&
    turns.length === 1 &&
    turns[0].items.length > 0
  ) {
    const turn = turns[0];
    const excessRatio = (retainedBytes - MAX_RETAINED_BYTES) / retainedBytes;
    const remove = Math.max(1, Math.floor(turn.items.length * excessRatio));
    turns = [{ ...turn, items: turn.items.slice(remove) }];
    candidate = { ...candidate, turns };
    retainedBytes = pageByteLength(candidate);
  }

  while (
    retainedBytes > MAX_RETAINED_BYTES &&
    turns.length === 1 &&
    turns[0].activities.length > 0
  ) {
    const turn = turns[0];
    turns = [{ ...turn, activities: turn.activities.slice(1) }];
    candidate = { ...candidate, turns };
    retainedBytes = pageByteLength(candidate);
  }

  return {
    page: candidate,
    retainedBytes,
    retentionIncomplete:
      turns.length < sourceTurnCount ||
      countItems(turns) < sourceItemCount ||
      countActivities(turns) < sourceActivityCount,
  };
}
