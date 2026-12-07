import { MAX_GOTO_LINE_POSITION } from "../../../app/editor/editorCaretStore";
import { MAX_EDITABLE_CONTENT_BYTES } from "./editorContent";

export type FileNavigationSelectionIntent =
  { kind: "caret" } | { kind: "match"; query: string; caseSensitive: boolean };

interface FileNavigationLocation {
  lineNumber: number;
  columnNumber: number;
  selection: FileNavigationSelectionIntent;
}

const cpStep = (s: string, i: number, lim: number) =>
  Math.min(lim, i + ((s.codePointAt(i) ?? 0) > 0xffff ? 2 : 1));

function advanceCodePoints(s: string, i: number, count: number, lim: number) {
  let next = i;
  for (let n = 0; n < count && next < lim; n += 1) next = cpStep(s, next, lim);
  return next;
}

export function fileNavigationSelection(
  content: string,
  location: FileNavigationLocation,
) {
  const limit = Math.min(content.length, MAX_EDITABLE_CONTENT_BYTES);
  let lineStart = 0;
  for (
    let offset = 0, line = 1;
    offset < limit && line < location.lineNumber;
    offset += 1
  ) {
    if (content.charCodeAt(offset) === 0x0a) {
      lineStart = offset + 1;
      line += 1;
    }
  }
  let lineEnd = lineStart;
  while (lineEnd < limit && content.charCodeAt(lineEnd) !== 0x0a) lineEnd += 1;
  if (lineEnd > lineStart && content.charCodeAt(lineEnd - 1) === 0x0d) {
    lineEnd -= 1;
  }
  const start = advanceCodePoints(
    content,
    lineStart,
    location.columnNumber - 1,
    lineEnd,
  );
  if (location.selection.kind === "caret") return { start, end: start };
  const { query, caseSensitive } = location.selection;
  if (caseSensitive && content.startsWith(query, start)) {
    return { start, end: Math.min(lineEnd, start + query.length) };
  }
  if (!caseSensitive) {
    const target = query.toLowerCase();
    let folded = "";
    let end = start;
    while (end < lineEnd && folded.length < target.length) {
      const next = cpStep(content, end, lineEnd);
      folded += content.slice(end, next).toLowerCase();
      end = next;
    }
    if (folded.startsWith(target)) return { start, end };
  }
  return {
    start,
    end: advanceCodePoints(content, start, [...query].length, lineEnd),
  };
}

export const MAX_GOTO_LINE_INPUT_CHARS = 32;

export function parseGoToLineInput(raw: string): {
  lineNumber: number;
  columnNumber: number;
} | null {
  const trimmed =
    raw.length > 0 && raw.length <= MAX_GOTO_LINE_INPUT_CHARS ? raw.trim() : "";
  const match =
    trimmed.length > 0 && trimmed.length <= MAX_GOTO_LINE_INPUT_CHARS
      ? /^(\d+)(?::(\d+))?$/u.exec(trimmed)
      : null;
  if (!match) return null;
  const lineNumber = Number(match[1]);
  const columnNumber = match[2] === undefined ? 1 : Number(match[2]);
  const valid = (n: number) =>
    Number.isSafeInteger(n) && n >= 1 && n <= MAX_GOTO_LINE_POSITION;
  return valid(lineNumber) && valid(columnNumber)
    ? { lineNumber, columnNumber }
    : null;
}

export function goToLineSelection(content: string, raw: string) {
  const parsed = parseGoToLineInput(raw);
  return parsed
    ? fileNavigationSelection(content, {
        ...parsed,
        selection: { kind: "caret" },
      })
    : null;
}
