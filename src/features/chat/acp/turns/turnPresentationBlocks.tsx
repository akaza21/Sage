import { memo, type ReactNode } from "react";

import type { TurnProjection } from "../../../../domain/acp";
import { TurnDaySeparator } from "./AcpTurnDates";
import { terminalTurnStates } from "./statusSemantics";
import { groupPrimaryActivities } from "../activity/toolActivityRollup";
import {
  buildTurnParts,
  renderTurnShell,
  type TurnRenderContext,
} from "./turnViewModel";
import type { VirtualTurnBlock } from "./virtualTurnLayout";

export type { VirtualTurnBlock };

export const VirtualTurnRow = memo(function VirtualTurnRow({
  isTurnEnd,
  posInSet,
  setSize,
  render,
}: {
  isTurnEnd: boolean;
  posInSet: number;
  setSize: number;
  render: () => ReactNode;
}) {
  return (
    <div
      className={`acp-virtual-turn-row${isTurnEnd ? "" : " acp-virtual-turn-row--part"}`}
      role="listitem"
      aria-posinset={posInSet}
      aria-setsize={setSize}
    >
      {render()}
    </div>
  );
});

const ANSWER_SPLIT_THRESHOLD = 2_400;
const ANSWER_CHUNK_CHARS = 1_800;
const ROLLUP_SPLIT_THRESHOLD = 8;

const MAX_CHUNK_CACHE = 256;
const chunkItemCache = new Map<
  string,
  { text: string; lifecycle: unknown; terminalAt: unknown; item: unknown }
>();

function stableAnswerChunk<
  T extends {
    id: string;
    lifecycle: unknown;
    terminalAt?: unknown;
    payload: { text: string };
  },
>(source: T, idx: number, text: string): T {
  const key = `${source.id}\0${idx}`;
  const hit = chunkItemCache.get(key);
  if (
    hit &&
    hit.text === text &&
    hit.lifecycle === source.lifecycle &&
    hit.terminalAt === source.terminalAt
  ) {
    chunkItemCache.delete(key);
    chunkItemCache.set(key, hit);
    return hit.item as T;
  }
  const item = { ...source, payload: { ...source.payload, text } };
  chunkItemCache.delete(key);
  chunkItemCache.set(key, {
    text,
    lifecycle: source.lifecycle,
    terminalAt: source.terminalAt,
    item,
  });
  if (chunkItemCache.size > MAX_CHUNK_CACHE)
    chunkItemCache.delete(chunkItemCache.keys().next().value!);
  return item;
}

export function splitMarkdownChunks(
  text: string,
  maxChars = ANSWER_CHUNK_CHARS,
): string[] {
  if (text.length <= maxChars) return [text];
  const chunks: string[] = [];
  let cur: string[] = [];
  let chars = 0;
  let fence: [string, number] | null = null;
  const flush = () => {
    if (cur.length) chunks.push(cur.join("\n"));
    cur = [];
    chars = 0;
  };
  for (const line of text.split("\n")) {
    const t = line.trimStart();
    const m = /^(`{3,}|~{3,})/.exec(t)?.[1];
    if (m) {
      if (!fence) fence = [m[0]!, m.length];
      else if (fence[0] === m[0] && m.length >= fence[1]) fence = null;
    }
    if (!fence && chars >= maxChars && (!t || /^#{1,4}\s/.test(t))) flush();
    cur.push(line);
    chars += line.length + 1;
  }
  flush();
  return chunks.length ? chunks : [text];
}

const isLongAnswer = (
  item: TurnProjection["items"][number],
): item is Extract<TurnProjection["items"][number], { kind: "text" }> =>
  item.kind === "text" &&
  item.payload.role === "assistant" &&
  item.payload.text.length > ANSWER_SPLIT_THRESHOLD;

export interface TurnBlocksCache {
  shared: readonly unknown[] | null;
  byTurnId: Map<string, readonly [readonly unknown[], VirtualTurnBlock[]]>;
}

export function createTurnBlocksCache(): TurnBlocksCache {
  return { shared: null, byTurnId: new Map() };
}

const sameTuple = (a: readonly unknown[] | null, b: readonly unknown[]) =>
  a !== null && a.length === b.length && b.every((v, i) => a[i] === v);

export function projectTurnBlocks(
  turns: readonly TurnProjection[],
  ctx: TurnRenderContext,
  renderCompactTurn: (turn: TurnProjection, index: number) => ReactNode,
  cache?: TurnBlocksCache,
): VirtualTurnBlock[] {
  const blocks: VirtualTurnBlock[] = [];
  const { dayTimestamps, incompleteTurnIds, inherited = false } = ctx;
  if (cache) {
    const nextShared = [
      ctx.page.projectId,
      ctx.page.chatId,
      ctx.page.currentSessionId,
      ctx.rootLabels,
      ctx.workspaceChanges,
      ctx.onOpenResource,
      ctx.onOpenInEditor,
      ctx.onReviewChanges,
      ctx.countIncomplete,
      ctx.fileSummaryInDock,
      inherited,
      renderCompactTurn,
    ];
    if (!sameTuple(cache.shared, nextShared)) {
      cache.byTurnId.clear();
      cache.shared = nextShared;
    }
  }
  const seenIds = cache ? new Set<string>() : null;

  turns.forEach((turn, turnIndex) => {
    const latest = turnIndex === turns.length - 1;
    const dayTs = dayTimestamps[turnIndex];
    const workspaceIncomplete = incompleteTurnIds.has(turn.id);
    const keyTuple = cache
      ? [
          turn,
          turn.revision,
          turnIndex,
          latest,
          dayTs,
          workspaceIncomplete,
          latest ? ctx.onRetry : undefined,
          latest ? ctx.page.sessionSurface : undefined,
        ]
      : null;
    seenIds?.add(turn.id);
    if (cache && keyTuple) {
      const hit = cache.byTurnId.get(turn.id);
      if (hit && sameTuple(hit[0], keyTuple)) {
        blocks.push(...hit[1]);
        return;
      }
    }
    const turnBlocks: VirtualTurnBlock[] = [];
    const maySplit =
      turn.activities.length > ROLLUP_SPLIT_THRESHOLD ||
      (!terminalTurnStates.has(turn.state) &&
        turn.items.length > ROLLUP_SPLIT_THRESHOLD) ||
      turn.items.some(isLongAnswer);
    const storeAndPush = () => {
      if (cache && keyTuple)
        cache.byTurnId.set(turn.id, [keyTuple, turnBlocks]);
      blocks.push(...turnBlocks);
    };
    const compact = () => {
      turnBlocks.push([
        turn.id,
        turn,
        turnIndex,
        true,
        264,
        () => renderCompactTurn(turn, turnIndex),
      ]);
      storeAndPush();
    };
    if (!maySplit) {
      compact();
      return;
    }

    const [
      terminal,
      workingItems,
      finalAnswer,
      actions,
      hasSummary,
      hasFooter,
      head,
      summary,
      answer,
      footer,
      compactHeader,
    ] = buildTurnParts(turn, ctx, inherited, latest, workspaceIncomplete);
    const text = finalAnswer?.payload.text;
    const chunks =
      text && text.length > ANSWER_SPLIT_THRESHOLD
        ? splitMarkdownChunks(text)
        : text
          ? [text]
          : [];
    const splitLive = !terminal && workingItems.length > ROLLUP_SPLIT_THRESHOLD;
    if (
      chunks.length <= 1 &&
      !splitLive &&
      turn.activities.length <= ROLLUP_SPLIT_THRESHOLD
    ) {
      compact();
      return;
    }

    const shell = (
      children: ReactNode,
      turnNum = 0,
      before?: ReactNode,
      after?: ReactNode,
    ) => renderTurnShell(turn, inherited, children, turnNum, before, after);

    const push = (
      suffix: string,
      estimatedHeight: number,
      render: () => ReactNode,
    ) =>
      turnBlocks.push([
        `${turn.id}:${suffix}`,
        turn,
        turnIndex,
        false,
        estimatedHeight,
        render,
      ]);

    if (dayTs != null) {
      push("day", 36, () => <TurnDaySeparator timestamp={dayTs} />);
    }
    push("head", 96, () => shell(head, turnIndex + 1, compactHeader));

    if (splitLive) {
      const grouped = groupPrimaryActivities(workingItems);
      grouped.forEach((entry, idx) => {
        const items =
          entry.kind === "item"
            ? [entry.item]
            : entry.kind === "toolRollup"
              ? entry.rollup.items
              : entry.items;
        const key =
          entry.kind === "item"
            ? entry.item.id
            : `${entry.kind}:${items[0]?.id ?? idx}`;
        push(`act:${key}`, 56, () =>
          shell(summary(items, idx === grouped.length - 1, idx > 0)),
        );
      });
    } else if (hasSummary) {
      push("summary", 52, () => shell(summary()));
    }

    chunks.forEach((chunk, idx) => {
      const chunkItem = stableAnswerChunk(finalAnswer!, idx, chunk);
      push(`ans:${idx}`, Math.max(48, Math.ceil(chunk.length / 4)), () =>
        shell(answer(chunkItem)),
      );
    });

    if (hasFooter) {
      push("foot", 68, () => (
        <>
          {shell(footer, 0, undefined, !inherited && actions)}
          {inherited && actions}
        </>
      ));
    }

    const last = turnBlocks[turnBlocks.length - 1]!;
    last[3] = true;
    storeAndPush();
  });

  if (cache && seenIds) {
    for (const key of cache.byTurnId.keys()) {
      if (!seenIds.has(key)) cache.byTurnId.delete(key);
    }
  }

  return blocks;
}
