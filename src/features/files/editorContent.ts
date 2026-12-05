import type { Text } from "@codemirror/state";

// Mirrors sage_workspace::MAX_EDITABLE_BYTES (50 MiB, Zed/VS Code parity).
export const MAX_EDITABLE_CONTENT_BYTES = 50 * 1024 * 1024;
export const MAX_EDITABLE_CONTENT_MIB =
  MAX_EDITABLE_CONTENT_BYTES / (1024 * 1024);
export const MAX_FIND_QUERY_LENGTH = 256;

/**
 * Holding the editor's immutable Text spares building the whole File as a
 * string per keystroke. Only the type is imported, so CodeMirror stays out of
 * the core bundle.
 */
export type EditorContent = string | Text;

const strings = new WeakMap<Text, string>();

export function contentText(content: EditorContent): string {
  if (typeof content === "string") return content;
  let text = strings.get(content);
  if (text === undefined) {
    text = content.toString();
    strings.set(content, text);
  }
  return text;
}

export function sameContent(left: EditorContent, right: EditorContent) {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  if (typeof left !== "string" && typeof right !== "string") {
    return left.eq(right);
  }
  return contentText(left) === contentText(right);
}

/** The last source string supplied to the editor, and whether the emitted document still equals it. */
export interface EditorContentBase {
  content: string;
  unchanged: boolean;
}
