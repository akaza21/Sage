import type { VirtualTurnBlock } from "./turnPresentationBlocks";

export type BlockLayout = readonly [
  blockOffsets: number[],
  turnOffsets: number[],
  blockIndexByKey: Map<string, number>,
  firstBlockByTurnId: Map<string, number>,
];

export function bsearch(high: number, goRight: (mid: number) => boolean) {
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
