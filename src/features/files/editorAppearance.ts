export type EditorFontFamily =
  "system" | "cascadiaCode" | "consolas" | "jetbrainsMono" | "firaCode";

export type EditorLineHeight = "1.35" | "1.5" | "1.65" | "1.8";

export interface EditorAppearance {
  fontSize: number;
  fontFamily: EditorFontFamily;
  lineHeight: EditorLineHeight;
  tabSize: number;
  insertSpaces: boolean;
  wordWrap: boolean;
  lineNumbers: boolean;
  highlightActiveLine: boolean;
  indentGuides: boolean;
  showWhitespace: boolean;
}

/**
 * Written out because a value import of the catalogue would pull it into the
 * CodeMirror chunk; the catalogue test keeps the two equal. For the same
 * reason, only the runtime may value-import this module.
 */
export const DEFAULT_EDITOR_APPEARANCE: EditorAppearance = {
  fontSize: 13,
  fontFamily: "system",
  lineHeight: "1.65",
  tabSize: 2,
  insertSpaces: true,
  wordWrap: false,
  lineNumbers: true,
  highlightActiveLine: true,
  indentGuides: true,
  showWhitespace: false,
};

export interface EditorEditing {
  matchBrackets: boolean;
  autoClosingBrackets: boolean;
  folding: boolean;
  occurrencesHighlight: boolean;
  multiCursorModifier: "alt" | "ctrlCmd";
}

export function sameValues<T extends object>(
  left: T | null | undefined,
  right: T | null | undefined,
): boolean {
  if (!left || !right) return !left === !right;
  return (Object.keys(left) as (keyof T)[]).every(
    (key) => left[key] === right[key],
  );
}
