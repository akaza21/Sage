import { MAX_GOTO_LINE_POSITION } from "../../domain/editorCaret";
import { fileNavigationSelection } from "./fileNavigation";
import { MAX_GOTO_LINE_INPUT_CHARS } from "./goToLineLimits";

export { MAX_GOTO_LINE_INPUT_CHARS };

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
