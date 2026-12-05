import { type ReactNode } from "react";

import type { TurnProjection } from "../../../domain/acp";
import { TurnDaySeparator } from "./AcpTurnDates";
import { terminalTurnStates } from "./statusSemantics";
import { groupPrimaryActivities } from "./toolActivityRollup";
import {
  buildTurnParts,
  renderTurnShell,
  type TurnRenderContext,
} from "./turnViewModel";

const ANSWER_SPLIT_THRESHOLD = 2_400;
const ANSWER_CHUNK_CHARS = 1_800;
const ROLLUP_SPLIT_THRESHOLD = 8;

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

export function estimateTurnBlockCount(turn: TurnProjection): number {
  let count = 1 + Math.max(0, turn.items.length - 6);
  for (const item of turn.items) {
    if (isLongAnswer(item))
      count += Math.ceil(item.payload.text.length / ANSWER_CHUNK_CHARS);
  }
  return count + Math.max(0, turn.activities.length - 4);
}

export type VirtualTurnBlock = [
  key: string,
  turn: TurnProjection,
  turnIndex: number,
  isTurnEnd: boolean,
  estimatedHeight: number,
  render: () => ReactNode,
];

export interface TurnBlockCacheEntry {
  turn: TurnProjection;
  revision: TurnProjection["revision"];
  turnIndex: number;
  latest: boolean;
  dayTs: number | null | undefined;
  workspaceIncomplete: boolean;
  onRetry: TurnRenderContext["onRetry"];
  sessionSurface: unknown;
  blocks: VirtualTurnBlock[];
}

export interface TurnBlocksCache {
  shared: {
    projectId: string;
    chatId: string;
    currentSessionId: string | null;
    rootLabels: TurnRenderContext["rootLabels"];
    workspaceChanges: TurnRenderContext["workspaceChanges"];
    onOpenResource: TurnRenderContext["onOpenResource"];
    onOpenInEditor: TurnRenderContext["onOpenInEditor"];
    onReviewChanges: TurnRenderContext["onReviewChanges"];
    countIncomplete: boolean | undefined;
    fileSummaryInDock: boolean | undefined;
    inherited: boolean;
    renderCompactTurn: (turn: TurnProjection, index: number) => ReactNode;
  } | null;
  byTurnId: Map<string, TurnBlockCacheEntry>;
}

export function createTurnBlocksCache(): TurnBlocksCache {
  return { shared: null, byTurnId: new Map() };
}

export function projectTurnBlocks(
  turns: readonly TurnProjection[],
  ctx: TurnRenderContext,
  renderCompactTurn: (turn: TurnProjection, index: number) => ReactNode,
  cache?: TurnBlocksCache,
): VirtualTurnBlock[] {
  const blocks: VirtualTurnBlock[] = [];
  const { dayTimestamps, incompleteTurnIds, inherited = false } = ctx;
  if (cache) {
    const prev = cache.shared;
    const sharedChanged =
      !prev ||
      prev.projectId !== ctx.page.projectId ||
      prev.chatId !== ctx.page.chatId ||
      prev.currentSessionId !== ctx.page.currentSessionId ||
      prev.rootLabels !== ctx.rootLabels ||
      prev.workspaceChanges !== ctx.workspaceChanges ||
      prev.onOpenResource !== ctx.onOpenResource ||
      prev.onOpenInEditor !== ctx.onOpenInEditor ||
      prev.onReviewChanges !== ctx.onReviewChanges ||
      prev.countIncomplete !== ctx.countIncomplete ||
      prev.fileSummaryInDock !== ctx.fileSummaryInDock ||
      prev.inherited !== inherited ||
      prev.renderCompactTurn !== renderCompactTurn;
    if (sharedChanged) {
      cache.byTurnId.clear();
      cache.shared = {
        projectId: ctx.page.projectId,
        chatId: ctx.page.chatId,
        currentSessionId: ctx.page.currentSessionId,
        rootLabels: ctx.rootLabels,
        workspaceChanges: ctx.workspaceChanges,
        onOpenResource: ctx.onOpenResource,
        onOpenInEditor: ctx.onOpenInEditor,
        onReviewChanges: ctx.onReviewChanges,
        countIncomplete: ctx.countIncomplete,
        fileSummaryInDock: ctx.fileSummaryInDock,
        inherited,
        renderCompactTurn,
      };
    }
  }
  const seenIds = cache ? new Set<string>() : null;

  turns.forEach((turn, turnIndex) => {
    const latest = turnIndex === turns.length - 1;
    const dayTs = dayTimestamps[turnIndex];
    const workspaceIncomplete = incompleteTurnIds.has(turn.id);
    const turnRetry = latest ? ctx.onRetry : undefined;
    const turnSurface = latest ? ctx.page.sessionSurface : undefined;
    seenIds?.add(turn.id);
    if (cache) {
      const hit = cache.byTurnId.get(turn.id);
      if (
        hit &&
        hit.turn === turn &&
        hit.revision === turn.revision &&
        hit.turnIndex === turnIndex &&
        hit.latest === latest &&
        hit.dayTs === dayTs &&
        hit.workspaceIncomplete === workspaceIncomplete &&
        hit.onRetry === turnRetry &&
        hit.sessionSurface === turnSurface
      ) {
        blocks.push(...hit.blocks);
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
      if (cache) {
        cache.byTurnId.set(turn.id, {
          turn,
          revision: turn.revision,
          turnIndex,
          latest,
          dayTs,
          workspaceIncomplete,
          onRetry: turnRetry,
          sessionSurface: turnSurface,
          blocks: turnBlocks,
        });
      }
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
      push(`ans:${idx}`, Math.max(48, Math.ceil(chunk.length / 4)), () =>
        shell(
          answer({
            ...finalAnswer!,
            payload: { ...finalAnswer!.payload, text: chunk },
          }),
        ),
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
