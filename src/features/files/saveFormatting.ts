import { useEditorSettingsStore } from "../../app/editorSettingsStore";
import { contentText } from "./editorContent";
import { setSaveContentFormatter } from "./fileEditorController";

export interface SaveFormatOptions {
  trimTrailingWhitespace: boolean;
  insertFinalNewline: boolean;
}

export function formatContentForSave(
  content: string,
  { trimTrailingWhitespace, insertFinalNewline }: SaveFormatOptions,
): string {
  const result = trimTrailingWhitespace
    ? content.replace(/[ \t]+$/gm, "")
    : content;
  return insertFinalNewline && result.length > 0 && !result.endsWith("\n")
    ? `${result}\n`
    : result;
}

export function registerSaveFormatting(): void {
  setSaveContentFormatter((content) => {
    const { settings } = useEditorSettingsStore.getState();
    const trim = settings["files.trimTrailingWhitespace"];
    const newline = settings["files.insertFinalNewline"];
    if (!trim && !newline) return null;
    const raw = contentText(content);
    const next = formatContentForSave(raw, {
      trimTrailingWhitespace: trim,
      insertFinalNewline: newline,
    });
    return next === raw ? null : next;
  });
}
