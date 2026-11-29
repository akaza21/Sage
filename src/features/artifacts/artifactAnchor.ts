import { truncateUtf8 } from "../../domain/text";
import type {
  MarkdownPreviewBlock,
  MarkdownPreviewDocument,
} from "../files/markdownPreview";
import { MAX_ARTIFACT_ANNOTATION_ANCHOR_BYTES } from "./types";

const MAX_SCAN_CHARS = 200_000;

export type AlertKind = "note" | "tip" | "important" | "warning" | "caution";

export interface ParsedAlertBlock {
  kind: AlertKind;
  label: string;
  children: MarkdownPreviewBlock[];
  droppedFirstChild: boolean;
}

const ALERT_LABELS: Record<AlertKind, string> = {
  note: "Note",
  tip: "Tip",
  important: "Important",
  warning: "Warning",
  caution: "Caution",
};

const ALERT_MARKER = /^\s*\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]\s*(.*)$/is;

function slugifyHeading(text: string): string {
  return text
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 80);
}

interface TextSegment {
  node: Text;
  start: number;
  end: number;
}

function collectTextSegments(root: HTMLElement): {
  fullText: string;
  segments: TextSegment[];
} {
  const doc = root.ownerDocument;
  const walker = doc.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const segments: TextSegment[] = [];
  let offset = 0;
  let total = "";
  let current = walker.nextNode();
  while (current && offset < MAX_SCAN_CHARS) {
    if (current instanceof Text && current.data.length > 0) {
      const parentTag = current.parentElement?.tagName;
      if (parentTag !== "SCRIPT" && parentTag !== "STYLE") {
        const chunk = current.data.slice(0, MAX_SCAN_CHARS - offset);
        const start = offset;
        offset += chunk.length;
        total += chunk;
        segments.push({ node: current, start, end: offset });
      }
    }
    current = walker.nextNode();
  }
  return { fullText: total, segments };
}

function textOffsetForPoint(
  root: HTMLElement,
  targetContainer: Node,
  targetOffset: number,
): number {
  const { segments } = collectTextSegments(root);
  if (targetContainer instanceof Text) {
    const match = segments.find((s) => s.node === targetContainer);
    if (match)
      return match.start + Math.min(targetOffset, targetContainer.length);
  }
  const range = root.ownerDocument.createRange();
  range.selectNodeContents(root);
  try {
    range.setEnd(targetContainer, targetOffset);
    return Math.min(range.toString().length, MAX_SCAN_CHARS);
  } catch {
    return 0;
  }
}

export function computeSelectionAnchor(
  root: HTMLElement,
  range: Range,
): string {
  const charOffset = textOffsetForPoint(
    root,
    range.startContainer,
    range.startOffset,
  );
  let headingSlug = "body";
  const headings = Array.from(root.querySelectorAll("h1, h2, h3, h4, h5, h6"));
  for (const heading of headings) {
    const pos = heading.compareDocumentPosition(range.startContainer);
    const precedes =
      pos === 0 ||
      Boolean(pos & Node.DOCUMENT_POSITION_FOLLOWING) ||
      Boolean(pos & Node.DOCUMENT_POSITION_CONTAINS);
    if (precedes) {
      const slug = slugifyHeading(heading.textContent ?? "");
      if (slug) headingSlug = slug;
    }
  }
  const raw = `heading:${headingSlug}#offset:${charOffset}`;
  return truncateUtf8(raw, MAX_ARTIFACT_ANNOTATION_ANCHOR_BYTES);
}

function parseAnchorOffset(anchor: string): number | null {
  const match = /#offset:(\d+)/.exec(anchor);
  if (!match) return null;
  const parsed = Number.parseInt(match[1], 10);
  return Number.isSafeInteger(parsed) && parsed >= 0 ? parsed : null;
}

export function findQuoteRange(
  root: HTMLElement,
  quote: string,
  anchor: string,
): Range | null {
  const needle = quote.trim();
  if (!needle) return null;
  const { fullText, segments } = collectTextSegments(root);
  if (!fullText || segments.length === 0) return null;

  const hint = parseAnchorOffset(anchor);
  let bestIndex = -1;
  let bestDistance = Number.POSITIVE_INFINITY;
  let searchFrom = 0;

  while (searchFrom < fullText.length) {
    const idx = fullText.indexOf(needle, searchFrom);
    if (idx < 0) break;
    if (hint === null) {
      bestIndex = idx;
      break;
    }
    const distance = Math.abs(idx - hint);
    if (distance < bestDistance) {
      bestDistance = distance;
      bestIndex = idx;
    }
    searchFrom = idx + 1;
  }

  if (bestIndex < 0) return null;
  const targetStart = bestIndex;
  const targetEnd = bestIndex + needle.length;
  const startSeg = segments.find(
    (seg) => targetStart >= seg.start && targetStart < seg.end,
  );
  const endSeg = segments.find(
    (seg) => targetEnd > seg.start && targetEnd <= seg.end,
  );
  if (!startSeg || !endSeg) return null;

  const range = root.ownerDocument.createRange();
  range.setStart(startSeg.node, targetStart - startSeg.start);
  range.setEnd(endSeg.node, targetEnd - endSeg.start);
  return range;
}

type HighlightWindow = Window & {
  Highlight?: new (...ranges: Range[]) => unknown;
};
type HighlightCss = typeof CSS & { highlights?: Map<string, unknown> };

export function registerArtifactHighlights(
  highlightName: string,
  ranges: readonly Range[],
): () => void {
  const HighlightCtor =
    typeof window !== "undefined"
      ? (window as HighlightWindow).Highlight
      : undefined;
  const highlights =
    typeof CSS !== "undefined" ? (CSS as HighlightCss).highlights : undefined;
  if (!HighlightCtor || !highlights) return () => {};
  if (ranges.length === 0) {
    highlights.delete(highlightName);
    return () => {};
  }
  highlights.set(highlightName, new HighlightCtor(...ranges));
  return () => {
    highlights.delete(highlightName);
  };
}

export function resolveAlertBlock(
  block: MarkdownPreviewBlock,
): ParsedAlertBlock | null {
  if (block.kind !== "quote" || block.children.length === 0) return null;
  const first = block.children[0];
  if (first.kind !== "paragraph") return null;
  const match = ALERT_MARKER.exec(first.text);
  if (!match) return null;
  const kind = match[1].toLowerCase() as AlertKind;
  const remainder = match[2].trim();
  const restChildren: MarkdownPreviewBlock[] = remainder
    ? [{ ...first, text: remainder }, ...block.children.slice(1)]
    : [...block.children.slice(1)];
  return {
    kind,
    label: ALERT_LABELS[kind],
    children: restChildren,
    droppedFirstChild: remainder.length === 0,
  };
}

export function sliceAlertDocument(
  source: MarkdownPreviewDocument,
  origBlockIndex: number,
  alert: ParsedAlertBlock,
): MarkdownPreviewDocument {
  const childShift = alert.droppedFirstChild ? 1 : 0;
  return {
    blocks: alert.children,
    formats: source.formats.flatMap((fmt) => {
      if (fmt.blockIndex !== origBlockIndex) return [];
      const itemIndex = fmt.itemIndex ?? 0;
      const shifted = itemIndex - childShift;
      if (shifted < 0) return [];
      return [{ blockIndex: 0, itemIndex: shifted, spans: fmt.spans }];
    }),
    fileLinks: source.fileLinks,
    truncated: false,
    sourceLimitExceeded: false,
  };
}

export function sliceMarkdownDocument(
  source: MarkdownPreviewDocument,
  blocks: readonly MarkdownPreviewBlock[],
  blockIndexMap: readonly number[],
): MarkdownPreviewDocument {
  const indexLookup = new Map<number, number>();
  blockIndexMap.forEach((origIndex, localIndex) => {
    indexLookup.set(origIndex, localIndex);
  });
  return {
    blocks: [...blocks],
    formats: source.formats.flatMap((fmt) => {
      const mapped = indexLookup.get(fmt.blockIndex);
      return mapped === undefined ? [] : [{ ...fmt, blockIndex: mapped }];
    }),
    fileLinks: source.fileLinks,
    truncated: false,
    sourceLimitExceeded: false,
  };
}
