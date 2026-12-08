import type { Text } from "@codemirror/state";
import { ABSENT_FINGERPRINT } from "../../../domain/editor";

// Mirrors sage_workspace::MAX_EDITABLE_BYTES (50 MiB, Zed/VS Code parity).
export const MAX_EDITABLE_CONTENT_BYTES = 50 * 1024 * 1024;
export const MAX_EDITABLE_CONTENT_MIB =
  MAX_EDITABLE_CONTENT_BYTES / (1024 * 1024);
export const MAX_FIND_QUERY_LENGTH = 256;
/**
 * Thresholds above which expensive editor features (syntax parsing, folding,
 * bracket matching, occurrence highlights, indent guides, git gutter, and
 * periodic recovery snapshots) degrade gracefully to keep typing and scrolling
 * smooth — matching Zed and VS Code large-file handling.
 */
export const LARGE_FILE_BYTES = 2 * 1024 * 1024;
export const LARGE_FILE_LINES = 50_000;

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

export function isDeletedOnDisk(editor: {
  document: {
    conflict?: { kind?: string } | null;
    disk: { fingerprint: string };
  };
}): boolean {
  return (
    editor.document.conflict?.kind === "deleted" ||
    editor.document.disk.fingerprint === ABSENT_FINGERPRINT
  );
}
