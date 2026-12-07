import { useEditorSettingsStore } from "../../app/editorSettingsStore";
import { contentText } from "./editorContent";
import { setSaveContentFormatter } from "./fileEditorController";

export function registerSaveFormatting(): void {
  setSaveContentFormatter((content) => {
    const {
      "files.trimTrailingWhitespace": trim,
      "files.insertFinalNewline": newline,
    } = useEditorSettingsStore.getState().settings;
    if (!trim && !newline) return null;
    const raw = contentText(content);
    let next = trim ? raw.replace(/[ \t]+$/gm, "") : raw;
    if (newline && next.length > 0 && !next.endsWith("\n")) next += "\n";
    return next === raw ? null : next;
  });
}
