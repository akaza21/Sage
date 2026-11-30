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

export const ANSWER_SPLIT_THRESHOLD = 2_400;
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

export function estimateTurnBlockCount(turn: TurnProjection): number {
  let count = 1 + Math.max(0, turn.items.length - 6);
  for (const item of turn.items) {
    if (
      item.kind === "text" &&
      item.payload.role === "assistant" &&
      item.payload.text.length > ANSWER_SPLIT_THRESHOLD
    ) {
      count += Math.ceil(item.payload.text.length / ANSWER_CHUNK_CHARS);
    }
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

export function projectTurnBlocks(
  turns: readonly TurnProjection[],
  ctx: TurnRenderContext,
  renderCompactTurn: (turn: TurnProjection, index: number) => ReactNode,
): VirtualTurnBlock[] {
  const blocks: VirtualTurnBlock[] = [];
  const { dayTimestamps, incompleteTurnIds, inherited = false } = ctx;

  turns.forEach((turn, turnIndex) => {
    const maySplit =
      turn.activities.length > ROLLUP_SPLIT_THRESHOLD ||
      (!terminalTurnStates.has(turn.state) &&
        turn.items.length > ROLLUP_SPLIT_THRESHOLD) ||
      turn.items.some(
        (i) =>
          i.kind === "text" &&
          i.payload.role === "assistant" &&
          i.payload.text.length > ANSWER_SPLIT_THRESHOLD,
      );
    const compact = () =>
      blocks.push([
        turn.id,
        turn,
        turnIndex,
        true,
        264,
        () => renderCompactTurn(turn, turnIndex),
      ]);
    if (!maySplit) {
      compact();
      return;
    }

    const latest = turnIndex === turns.length - 1;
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
    ] = buildTurnParts(
      turn,
      ctx,
      inherited,
      latest,
      incompleteTurnIds.has(turn.id),
    );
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
      ariaLabeled = false,
      before?: ReactNode,
      after?: ReactNode,
    ) => renderTurnShell(turn, inherited, children, ariaLabeled, before, after);

    const push = (
      suffix: string,
      estimatedHeight: number,
      render: () => ReactNode,
    ) =>
      blocks.push([
        `${turn.id}:${suffix}`,
        turn,
        turnIndex,
        false,
        estimatedHeight,
        render,
      ]);

    const dayTs = dayTimestamps[turnIndex];
    if (dayTs != null) {
      push("day", 36, () => <TurnDaySeparator timestamp={dayTs} />);
    }
    push("head", 96, () => shell(head, true, compactHeader));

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
          {shell(footer, false, undefined, !inherited && actions)}
          {inherited && actions}
        </>
      ));
    }

    const last = blocks[blocks.length - 1]!;
    last[3] = true;
  });

  return blocks;
}
