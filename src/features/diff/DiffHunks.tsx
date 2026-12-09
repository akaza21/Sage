import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";

import type { DiffLine, DiffLineKind, FileDiff } from "../../domain/editor";
import { editorLanguageForPath } from "../../domain/editorLanguage";
import { observeResizeSettled } from "../../ui/resizeSession";
import {
  featureLoaders,
  type FeatureAdapters,
} from "../../shared/state/featureAdapters";
type CodeMirrorRuntimeAdapter = Awaited<
  ReturnType<FeatureAdapters["codeMirror"]>
>;

export type HighlightSpan = readonly [
  from: number,
  to: number,
  className: string,
];
type ChunkHighlights = ReadonlyMap<
  number,
  ReadonlyMap<number, readonly HighlightSpan[]>
>;
type DiffRow = DiffLine | string;

const EMPTY_MAP: ReadonlyMap<number, never> = new Map<number, never>();
const linePrefix: Record<DiffLineKind, string> = {
  context: " ",
  added: "+",
  removed: "-",
  meta: "\\",
};

export function firstRowAtOrAfter(
  tops: readonly number[],
  y: number,
  hi = tops.length - 1,
): number {
  let lo = 0;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (tops[mid + 1]! <= y) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

export function mapDiffHighlightSpans(
  entries: readonly (readonly [number, number, number])[],
  spans: readonly { from: number; to: number; className: string }[],
  mapped: Map<number, readonly HighlightSpan[]>,
): void {
  let si = 0;
  for (const [row, from, end] of entries) {
    while (si < spans.length && spans[si]!.to <= from) si += 1;
    const out: HighlightSpan[] = [];
    for (let j = si; j < spans.length && spans[j]!.from < end; j += 1) {
      const sp = spans[j]!;
      const s = Math.max(0, sp.from - from);
      const e = Math.min(end - from, sp.to - from);
      if (e > s) out.push([s, e, sp.className]);
    }
    if (out.length) mapped.set(row, out);
  }
}

export function renderHighlightedText(
  text: string,
  spans?: readonly HighlightSpan[],
  prefix = "",
): ReactNode {
  if (!spans?.length) return prefix ? prefix + text : text;
  const parts: ReactNode[] = prefix ? [prefix] : [];
  let off = 0;
  for (const [s, e, cls] of spans) {
    if (s > off) parts.push(text.slice(off, s));
    parts.push(
      <span key={s} className={cls}>
        {text.slice(s, e)}
      </span>,
    );
    off = e;
  }
  if (off < text.length) parts.push(text.slice(off));
  return parts;
}

export function diffEmptyState(diff: FileDiff): string | null {
  return diff.binary
    ? "Binary file changed."
    : diff.hunks.length === 0 && !diff.truncated
      ? "No textual changes for this file."
      : null;
}

export function useVirtualDiffRange(
  editorRef: RefObject<HTMLDivElement | null>,
  rows: readonly unknown[],
  tops: readonly number[],
): readonly [number, number] {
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
      const h = target.clientHeight || 640;
      const top =
        target === outer
          ? Math.max(
              0,
              outer.getBoundingClientRect().top -
                el.getBoundingClientRect().top,
            )
          : el.scrollTop;
      const s = firstRowAtOrAfter(tops, top - 384);
      const e = Math.min(
        rows.length,
        firstRowAtOrAfter(tops, top + h + 384) + 1,
      );
      setRange((p) => (p[0] === s && p[1] === e ? p : [s, e]));
    };
    const schedule = () => {
      frame ||= requestAnimationFrame(compute);
    };
    compute();
    target.addEventListener("scroll", schedule, { passive: true });
    const unobserve = observeResizeSettled(target, schedule);
    return () => {
      if (frame) cancelAnimationFrame(frame);
      unobserve();
      target.removeEventListener("scroll", schedule);
    };
  }, [editorRef, rows, tops, virtualized]);

  return [
    virtualized ? Math.min(range[0], rows.length) : 0,
    virtualized ? Math.min(range[1], rows.length) : rows.length,
  ] as const;
}

export function useDiffChunkHighlights<Row, Chunk>(
  rows: readonly Row[],
  diff: FileDiff,
  start: number,
  end: number,
  highlightChunk: (
    rows: readonly Row[],
    chunkStart: number,
    chunkEnd: number,
    highlight: CodeMirrorRuntimeAdapter["highlightCodeSource"],
    language: ReturnType<typeof editorLanguageForPath>,
    alive: () => boolean,
  ) => Promise<Chunk>,
): ReadonlyMap<number, Chunk> {
  const [hl, setHl] = useState<
    readonly [readonly Row[], ReadonlyMap<number, Chunk>]
  >(() => [[], EMPTY_MAP]);
  const highlights = hl[0] === rows ? hl[1] : EMPTY_MAP;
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
    void featureLoaders
      .codeMirror()
      .then(async ({ highlightCodeSource }) => {
        const added: Array<readonly [number, Chunk]> = [];
        for (const chunkIdx of missing) {
          if (cancelled) return;
          const chunkStart = chunkIdx * 96;
          added.push([
            chunkIdx,
            await highlightChunk(
              rows,
              chunkStart,
              Math.min(rows.length, chunkStart + 96),
              highlightCodeSource,
              language,
              () => !cancelled,
            ),
          ]);
        }
        if (cancelled) return;
        setHl((prev) => {
          const next = new Map(prev[0] === rows ? prev[1] : undefined);
          for (const [idx, value] of added) {
            if (next.size >= 32) next.delete(next.keys().next().value!);
            next.set(idx, value);
          }
          return [rows, next];
        });
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [diff, firstChunk, highlightChunk, highlights, language, lastChunk, rows]);

  return highlights;
}

async function highlightDiffChunk(
  items: readonly DiffRow[],
  chunkStart: number,
  chunkEnd: number,
  highlight: CodeMirrorRuntimeAdapter["highlightCodeSource"],
  language: ReturnType<typeof editorLanguageForPath>,
  alive: () => boolean,
) {
  const mapped = new Map<number, readonly HighlightSpan[]>();
  for (const pass of [0, 1]) {
    const entries: Array<readonly [number, number, number]> = [];
    const parts: string[] = [];
    let off = 0;
    for (let r = chunkStart; r < chunkEnd; r += 1) {
      const l = items[r]!;
      if (
        typeof l === "string" ||
        l.kind === "meta" ||
        (pass ? l.kind === "added" : l.kind === "removed")
      )
        continue;
      parts.push(l.text);
      if (!pass || l.kind === "removed")
        entries.push([r, off, off + l.text.length]);
      off += l.text.length + 1;
    }
    const spans = entries.length
      ? await highlight(parts.join("\n"), language, alive, 4_096)
      : null;
    if (spans?.length) mapDiffHighlightSpans(entries, spans, mapped);
  }
  return mapped;
}

export const DIFF_LIMIT_MESSAGE =
  "Diff capped at 16,000 lines to protect UI responsiveness.";
export const diffSpacer = (h: number) =>
  h > 0 ? <div aria-hidden="true" style={{ height: h }} /> : null;

export function DiffHunks({
  diff,
  label,
  maxLines = 16_000,
  limitMessage = DIFF_LIMIT_MESSAGE,
  renderComment,
}: {
  diff: FileDiff;
  label: string;
  maxLines?: number;
  limitMessage?: string;
  renderComment?: (line: DiffLine) => ReactNode;
}) {
  const editorRef = useRef<HTMLDivElement>(null);

  const [items, tops, clipped] = useMemo(() => {
    let left = Math.max(0, maxLines);
    let clip = diff.truncated;
    const flat: DiffRow[] = [];
    const offsets: number[] = [];
    let top = 0;
    for (const hunk of diff.hunks) {
      const take = Math.min(hunk.lines.length, left);
      if (take < hunk.lines.length) clip = true;
      left -= take;
      if (!take) continue;
      offsets.push(top);
      top += flat.length ? 40 : 28;
      flat.push(hunk.header);
      for (let i = 0; i < take; i += 1) {
        offsets.push(top);
        flat.push(hunk.lines[i]!);
        top += 24;
      }
    }
    offsets.push(top);
    return [flat, offsets, clip] as const;
  }, [diff, maxLines]);
  const totalHeight = tops[items.length]!;
  const [start, end] = useVirtualDiffRange(editorRef, items, tops);
  const highlights: ChunkHighlights = useDiffChunkHighlights(
    items,
    diff,
    start,
    end,
    highlightDiffChunk,
  );

  const emptyState = diffEmptyState(diff);

  return (
    <div
      ref={editorRef}
      className="diff-editor"
      role="table"
      aria-label={label}
      aria-rowcount={items.length}
    >
      {emptyState ? <p className="resource-state">{emptyState}</p> : null}
      {diffSpacer(tops[start]!)}
      {items.slice(start, end).map((row, offset) => {
        const rowIndex = start + offset;
        if (typeof row === "string") {
          return (
            <div
              className={`diff-hunk__header${rowIndex > 0 ? " diff-hunk__header--spaced" : ""}`}
              role="row"
              aria-rowindex={rowIndex + 1}
              key={`h${rowIndex}`}
            >
              <span role="cell">{row}</span>
            </div>
          );
        }
        const spans = highlights.get(Math.floor(rowIndex / 96))?.get(rowIndex);
        return (
          <div
            className={`diff-line diff-line--${row.kind}${renderComment ? " diff-line--commentable" : ""}`}
            role="row"
            aria-rowindex={rowIndex + 1}
            key={rowIndex}
          >
            <span role="cell">{row.oldLine}</span>
            <span role="cell">{row.newLine}</span>
            <div className="diff-line__comment-gutter" role="cell">
              {renderComment?.(row)}
            </div>
            <code role="cell">
              {renderHighlightedText(row.text, spans, linePrefix[row.kind])}
            </code>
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
