import type { EditorContent } from "./editorContent";

/**
 * Thresholds above which expensive editor features (syntax parsing, folding,
 * bracket matching, occurrence highlights, indent guides, git gutter, and
 * periodic recovery snapshots) degrade gracefully to keep typing and scrolling
 * smooth — matching Zed and VS Code large-file handling.
 */
export const LARGE_FILE_BYTES = 2 * 1024 * 1024;
export const LARGE_FILE_LINES = 50_000;

export function isLargeFileContent(content: EditorContent): boolean {
  if (content.length > LARGE_FILE_BYTES) return true;
  if (typeof content !== "string") return content.lines > LARGE_FILE_LINES;
  if (content.length < LARGE_FILE_LINES) return false;
  let lines = 1;
  for (let index = content.indexOf("\n"); index !== -1;) {
    lines += 1;
    if (lines > LARGE_FILE_LINES) return true;
    index = content.indexOf("\n", index + 1);
  }
  return false;
}
