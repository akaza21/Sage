import type { ReactNode } from "react";
import type { TurnProjection } from "../../../../domain/acp";

export type VirtualTurnBlock = [
  key: string,
  turn: TurnProjection,
  turnIndex: number,
  isTurnEnd: boolean,
  estimatedHeight: number,
  render: () => ReactNode,
];

export type BlockLayout = readonly [
  blockOffsets: number[],
  turnOffsets: number[],
  blockIndexByKey: Map<string, number>,
  firstBlockByTurnId: Map<string, number>,
];

function bsearch(high: number, goRight: (mid: number) => boolean) {
  let low = 0;
  while (low < high) {
    const mid = (low + high) >>> 1;
    if (goRight(mid)) low = mid + 1;
    else high = mid;
  }
  return low;
}

export function computeBlockLayout(
  blocks: readonly VirtualTurnBlock[],
  measured: ReadonlyMap<string, number>,
  turnCount: number,
): BlockLayout {
  const blockOffsets = new Array<number>(blocks.length + 1);
  blockOffsets[0] = 0;
  const turnOffsets = new Array<number>(turnCount + 1).fill(0);
  const blockIndexByKey = new Map<string, number>();
  const firstBlockByTurnId = new Map<string, number>();
  let y = 0;
  for (let i = 0; i < blocks.length; i += 1) {
    const [key, turn, turnIndex, isTurnEnd, estimatedHeight] = blocks[i]!;
    blockIndexByKey.set(key, i);
    if (!firstBlockByTurnId.has(turn.id)) {
      firstBlockByTurnId.set(turn.id, i);
      turnOffsets[turnIndex] = y;
    }
    y += (measured.get(key) ?? estimatedHeight) + (isTurnEnd ? 24 : 12);
    blockOffsets[i + 1] = y;
  }
  turnOffsets[turnCount] = y;
  return [blockOffsets, turnOffsets, blockIndexByKey, firstBlockByTurnId];
}

export type SavedAnchor = readonly [key: string, turnId: string, inset: number];

export function anchorAt(
  blocks: readonly VirtualTurnBlock[],
  blockOffsets: readonly number[],
  relTop: number,
): SavedAnchor | null {
  if (!blocks.length) return null;
  const target = Math.max(0, relTop + 16);
  const i = bsearch(
    Math.max(0, blocks.length - 1),
    (m) => blockOffsets[m + 1]! - (blocks[m]![3] ? 24 : 12) <= target,
  );
  const b = blocks[i];
  return b ? [b[0], b[1].id, blockOffsets[i]! - relTop] : null;
}

export function visibleWindow(
  blockOffsets: readonly number[],
  blockCount: number,
  top0: number,
  vh: number,
): readonly [number, number] {
  const totalHeight = blockOffsets[blockCount]!;
  const top = Number.isFinite(top0)
    ? Math.max(0, top0)
    : Math.max(0, totalHeight - vh);
  const start = Math.max(
    0,
    bsearch(blockOffsets.length - 1, (m) => blockOffsets[m]! < top - vh) - 1,
  );
  const end = Math.min(
    blockCount,
    bsearch(blockOffsets.length - 1, (m) => blockOffsets[m]! < top + 2 * vh) +
      1,
  );
  return [start, end];
}

const MAX_CACHED_CHATS = 10;
const MAX_KEYS_PER_CHAT = 2_000;
const heightCacheByChat = new Map<string, Map<string, number>>();

export function readCachedRowHeights(chatKey?: string): Map<string, number> {
  const hit = chatKey ? heightCacheByChat.get(chatKey) : undefined;
  if (!hit) return new Map();
  heightCacheByChat.delete(chatKey!);
  heightCacheByChat.set(chatKey!, hit);
  return new Map(hit);
}

export function writeCachedRowHeights(
  chatKey: string | undefined,
  heights: ReadonlyMap<string, number>,
): void {
  if (!chatKey || !heights.size) return;
  heightCacheByChat.delete(chatKey);
  heightCacheByChat.set(
    chatKey,
    new Map(
      heights.size > MAX_KEYS_PER_CHAT
        ? [...heights].slice(-MAX_KEYS_PER_CHAT)
        : heights,
    ),
  );
  if (heightCacheByChat.size > MAX_CACHED_CHATS)
    heightCacheByChat.delete(heightCacheByChat.keys().next().value!);
}
