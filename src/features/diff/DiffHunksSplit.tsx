import { useMemo, useRef, type ReactNode } from "react";

import type { DiffLine, FileDiff } from "../../domain/workbench";
import type { highlightCodeSource } from "../files/CodeMirrorEditorRuntime";
import type { editorLanguageForPath } from "../files/editorLanguage";
import { alignSplitDiff, type SplitDiffRow } from "./alignSplitDiff";
import {
  diffEmptyState,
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
    const line = side === "left" ? row.left : row.right;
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
  const left = await highlightSide(
    rows,
    chunkStart,
    chunkEnd,
    "left",
    highlight,
    language,
    alive,
  );
  if (!alive()) return [left, new Map()];
  const right = await highlightSide(
    rows,
    chunkStart,
    chunkEnd,
    "right",
    highlight,
    language,
    alive,
  );
  return [left, right];
}

export function DiffHunksSplit({
  diff,
  label = "Split file diff",
  maxLines = 16_000,
  limitMessage = "Diff capped at 16,000 lines to protect UI responsiveness.",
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
      const row = aligned.rows[i]!;
      if (row.kind === "header") top += i > 0 ? 40 : 28;
      else top += 24;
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

  const spacer = (height: number) =>
    height > 0 ? <div aria-hidden="true" style={{ height }} /> : null;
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
      {spacer(tops[start]!)}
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
        const leftSpans = chunkPair?.[0].get(rowIndex);
        const rightSpans = chunkPair?.[1].get(rowIndex);
        const leftKind = row.left ? row.left.kind : "empty";
        const rightKind = row.right ? row.right.kind : "empty";
        return (
          <div
            className="diff-split-row"
            role="row"
            aria-rowindex={rowIndex + 1}
            key={rowIndex}
          >
            <div
              className={`diff-split-cell diff-split-cell--left diff-split-cell--${leftKind}`}
              role="cell"
            >
              <span className="diff-split-cell__num">
                {row.left?.oldLine ?? ""}
              </span>
              <div className="diff-split-cell__comment">
                {row.left &&
                row.left.kind === "removed" &&
                row.left.oldLine !== null
                  ? renderComment?.(row.left, "old")
                  : null}
              </div>
              <code className="diff-split-cell__code">
                {row.left
                  ? renderHighlightedText(row.left.text, leftSpans)
                  : ""}
              </code>
            </div>
            <div
              className={`diff-split-cell diff-split-cell--right diff-split-cell--${rightKind}`}
              role="cell"
            >
              <span className="diff-split-cell__num">
                {row.right?.newLine ?? ""}
              </span>
              <div className="diff-split-cell__comment">
                {row.right &&
                row.right.kind !== "meta" &&
                row.right.newLine !== null
                  ? renderComment?.(row.right, "new")
                  : null}
              </div>
              <code className="diff-split-cell__code">
                {row.right
                  ? renderHighlightedText(row.right.text, rightSpans)
                  : ""}
              </code>
            </div>
          </div>
        );
      })}
      {spacer(Math.max(0, totalHeight - tops[end]!))}
      {clipped && limitMessage ? (
        <p className="diff-limit">{limitMessage}</p>
      ) : null}
    </div>
  );
}
