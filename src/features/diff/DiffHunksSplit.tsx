import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";

import type { DiffLine, FileDiff } from "../../domain/workbench";
import type { highlightCodeSource } from "../files/CodeMirrorEditorRuntime";
import { editorLanguageForPath } from "../files/editorLanguage";
import { alignSplitDiff, type SplitDiffRow } from "./alignSplitDiff";

type HighlightSpan = readonly [from: number, to: number, className: string];
type SideHighlights = ReadonlyMap<number, readonly HighlightSpan[]>;
type SplitChunkHighlights = ReadonlyMap<
  number,
  readonly [left: SideHighlights, right: SideHighlights]
>;

const EMPTY_HIGHLIGHTS: SplitChunkHighlights = new Map();

function firstRowAtOrAfter(tops: readonly number[], y: number): number {
  let lo = 0;
  let hi = tops.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (tops[mid + 1]! <= y) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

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
  if (!spans?.length) return mapped;

  let spanIndex = 0;
  for (const [rowIndex, from, end] of entries) {
    while (spanIndex < spans.length && spans[spanIndex]!.to <= from) {
      spanIndex += 1;
    }
    const out: HighlightSpan[] = [];
    for (let j = spanIndex; j < spans.length && spans[j]!.from < end; j += 1) {
      const sp = spans[j]!;
      const start = Math.max(0, sp.from - from);
      const stop = Math.min(end - from, sp.to - from);
      if (stop > start) out.push([start, stop, sp.className]);
    }
    if (out.length) mapped.set(rowIndex, out);
  }
  return mapped;
}

function renderSplitCode(
  line: DiffLine,
  spans?: readonly HighlightSpan[],
): ReactNode {
  if (!spans?.length) return line.text;
  const parts: ReactNode[] = [];
  let offset = 0;
  for (const [start, stop, cls] of spans) {
    if (start > offset) parts.push(line.text.slice(offset, start));
    parts.push(
      <span key={start} className={cls}>
        {line.text.slice(start, stop)}
      </span>,
    );
    offset = stop;
  }
  if (offset < line.text.length) parts.push(line.text.slice(offset));
  return parts;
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
  const [hl, setHl] = useState<
    readonly [readonly SplitDiffRow[], SplitChunkHighlights]
  >([[], EMPTY_HIGHLIGHTS]);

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
  const highlights = hl[0] === rows ? hl[1] : EMPTY_HIGHLIGHTS;
  const virtualized = rows.length > 160;
  const [range, setRange] = useState<readonly [number, number]>([0, 59]);

  useLayoutEffect(() => {
    const el = editorRef.current;
    if (!el || !virtualized) {
      setRange([0, rows.length]);
      return;
    }
    const outer = el.closest<HTMLElement>(".changes-surface, .message-list");
    const target = outer && el.clientHeight >= el.scrollHeight - 1 ? outer : el;
    let frame = 0;
    const compute = () => {
      frame = 0;
      const height = target.clientHeight || 640;
      const top =
        target === outer
          ? Math.max(
              0,
              outer.getBoundingClientRect().top -
                el.getBoundingClientRect().top,
            )
          : el.scrollTop;
      const startRow = firstRowAtOrAfter(tops, top - 384);
      const endRow = Math.min(
        rows.length,
        firstRowAtOrAfter(tops, top + height + 384) + 1,
      );
      setRange((prev) =>
        prev[0] === startRow && prev[1] === endRow ? prev : [startRow, endRow],
      );
    };
    const schedule = () => {
      frame ||= requestAnimationFrame(compute);
    };
    compute();
    target.addEventListener("scroll", schedule, { passive: true });
    const observer =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(schedule);
    observer?.observe(target);
    return () => {
      if (frame) cancelAnimationFrame(frame);
      target.removeEventListener("scroll", schedule);
      observer?.disconnect();
    };
  }, [rows, tops, virtualized]);

  const start = virtualized ? Math.min(range[0], rows.length) : 0;
  const end = virtualized ? Math.min(range[1], rows.length) : rows.length;
  const language = editorLanguageForPath(diff.resource.relativePath);
  const firstChunk = Math.floor(start / 96);
  const lastChunk = end > start ? Math.floor((end - 1) / 96) : -1;

  useEffect(() => {
    if (language === "plain" || lastChunk < firstChunk) return;
    const missing: number[] = [];
    for (let c = firstChunk; c <= lastChunk; c += 1) {
      if (!highlights.has(c)) missing.push(c);
    }
    if (!missing.length) return;
    let cancelled = false;
    void import("../files/CodeMirrorEditorRuntime")
      .then(async ({ highlightCodeSource }) => {
        const added: Array<
          readonly [number, readonly [SideHighlights, SideHighlights]]
        > = [];
        for (const chunkIdx of missing) {
          if (cancelled) return;
          const chunkStart = chunkIdx * 96;
          const chunkEnd = Math.min(rows.length, chunkStart + 96);
          const left = await highlightSide(
            rows,
            chunkStart,
            chunkEnd,
            "left",
            highlightCodeSource,
            language,
            () => !cancelled,
          );
          if (cancelled) return;
          const right = await highlightSide(
            rows,
            chunkStart,
            chunkEnd,
            "right",
            highlightCodeSource,
            language,
            () => !cancelled,
          );
          added.push([chunkIdx, [left, right]]);
        }
        if (cancelled) return;
        setHl((prev) => {
          const next = new Map(prev[0] === rows ? prev[1] : undefined);
          for (const [idx, pair] of added) {
            if (next.size >= 32) next.delete(next.keys().next().value!);
            next.set(idx, pair);
          }
          return [rows, next];
        });
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [diff, firstChunk, highlights, language, lastChunk, rows]);

  const spacer = (height: number) =>
    height > 0 ? <div aria-hidden="true" style={{ height }} /> : null;

  const emptyState = diff.binary
    ? "Binary file changed."
    : diff.hunks.length === 0 && !diff.truncated
      ? "No textual changes for this file."
      : null;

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
                {row.left ? renderSplitCode(row.left, leftSpans) : ""}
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
                {row.right ? renderSplitCode(row.right, rightSpans) : ""}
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
