import { useMemo, useRef, type ReactNode } from "react";

import type { DiffLine, FileDiff } from "../../domain/editor";
import type { highlightCodeSource } from "../files";
import type { editorLanguageForPath } from "../files";
import { alignSplitDiff, type SplitDiffRow } from "./alignSplitDiff";
import {
  DIFF_LIMIT_MESSAGE,
  diffEmptyState,
  diffSpacer,
  mapDiffHighlightSpans,
  renderHighlightedText,
  useDiffChunkHighlights,
  useVirtualDiffRange,
  type HighlightSpan,
} from "./DiffHunks";

type SideHighlights = ReadonlyMap<number, readonly HighlightSpan[]>;

async function highlightSide(
  rows: readonly SplitDiffRow[],
  chunkStart: number,
  chunkEnd: number,
  side: "left" | "right",
  highlight: typeof highlightCodeSource,
  language: ReturnType<typeof editorLanguageForPath>,
  alive: () => boolean,
): Promise<Map<number, readonly HighlightSpan[]>> {
  const mapped = new Map<number, readonly HighlightSpan[]>();
  const entries: Array<readonly [number, number, number]> = [];
  const parts: string[] = [];
  let offset = 0;

  for (let r = chunkStart; r < chunkEnd; r += 1) {
    const row = rows[r]!;
    if (row.kind !== "pair") continue;
    const line = row[side];
    if (!line || line.kind === "meta") continue;
    parts.push(line.text);
    entries.push([r, offset, offset + line.text.length]);
    offset += line.text.length + 1;
  }

  const spans = entries.length
    ? await highlight(parts.join("\n"), language, alive, 4_096)
    : null;
  if (spans?.length) mapDiffHighlightSpans(entries, spans, mapped);
  return mapped;
}

async function highlightSplitChunk(
  rows: readonly SplitDiffRow[],
  chunkStart: number,
  chunkEnd: number,
  highlight: typeof highlightCodeSource,
  language: ReturnType<typeof editorLanguageForPath>,
  alive: () => boolean,
): Promise<readonly [SideHighlights, SideHighlights]> {
  const run = (side: "left" | "right") =>
    highlightSide(rows, chunkStart, chunkEnd, side, highlight, language, alive);
  const left = await run("left");
  return [left, alive() ? await run("right") : new Map()];
}

export function DiffHunksSplit({
  diff,
  label = "Split file diff",
  maxLines = 16_000,
  limitMessage = DIFF_LIMIT_MESSAGE,
  renderComment,
}: {
  diff: FileDiff;
  label?: string;
  maxLines?: number;
  limitMessage?: string;
  renderComment?: (line: DiffLine, side: "old" | "new") => ReactNode;
}) {
  const editorRef = useRef<HTMLDivElement>(null);

  const [rows, tops, clipped] = useMemo(() => {
    const aligned = alignSplitDiff(diff, maxLines);
    const offsets: number[] = [];
    let top = 0;
    for (let i = 0; i < aligned.rows.length; i += 1) {
      offsets.push(top);
      top += aligned.rows[i]!.kind === "header" ? (i > 0 ? 40 : 28) : 24;
    }
    offsets.push(top);
    return [aligned.rows, offsets, aligned.clipped] as const;
  }, [diff, maxLines]);

  const totalHeight = tops[rows.length]!;
  const [start, end] = useVirtualDiffRange(editorRef, rows, tops);
  const highlights = useDiffChunkHighlights(
    rows,
    diff,
    start,
    end,
    highlightSplitChunk,
  );
  const emptyState = diffEmptyState(diff);

  return (
    <div
      ref={editorRef}
      className="diff-editor diff-editor--split"
      role="table"
      aria-label={label}
      aria-rowcount={rows.length}
    >
      {emptyState ? <p className="resource-state">{emptyState}</p> : null}
      {diffSpacer(tops[start]!)}
      {rows.slice(start, end).map((row, offset) => {
        const rowIndex = start + offset;
        if (row.kind === "header") {
          return (
            <div
              className={`diff-hunk__header diff-split__header${rowIndex > 0 ? " diff-hunk__header--spaced" : ""}`}
              role="row"
              aria-rowindex={rowIndex + 1}
              key={`sh${rowIndex}`}
            >
              <span role="cell">{row.header}</span>
            </div>
          );
        }
        const chunkPair = highlights.get(Math.floor(rowIndex / 96));
        return (
          <div
            className="diff-split-row"
            role="row"
            aria-rowindex={rowIndex + 1}
            key={rowIndex}
          >
            {(["left", "right"] as const).map((side, i) => {
              const line = row[side];
              const isLeft = i === 0;
              const lineNum = isLeft ? line?.oldLine : line?.newLine;
              const canCommentLine =
                line &&
                lineNum !== null &&
                lineNum !== undefined &&
                (isLeft ? line.kind === "removed" : line.kind !== "meta");
              return (
                <div
                  key={side}
                  className={`diff-split-cell diff-split-cell--${side} diff-split-cell--${line ? line.kind : "empty"}`}
                  role="cell"
                >
                  <span className="diff-split-cell__num">{lineNum ?? ""}</span>
                  <div className="diff-split-cell__comment">
                    {canCommentLine
                      ? renderComment?.(line, isLeft ? "old" : "new")
                      : null}
                  </div>
                  <code className="diff-split-cell__code">
                    {line
                      ? renderHighlightedText(
                          line.text,
                          chunkPair?.[i]?.get(rowIndex),
                        )
                      : ""}
                  </code>
                </div>
              );
            })}
          </div>
        );
      })}
      {diffSpacer(Math.max(0, totalHeight - tops[end]!))}
      {clipped && limitMessage ? (
        <p className="diff-limit">{limitMessage}</p>
      ) : null}
    </div>
  );
}
