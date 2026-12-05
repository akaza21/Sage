import type { EditorSettingKey } from "../../domain/editorSettingsCatalogue";
import type { EditorSettingGroup } from "../../domain/editorSettingsCopy";

export const EDITOR_SETTING_GROUPS: readonly EditorSettingGroup[] = [
  "Text",
  "Editing",
  "Files",
  "Search",
  "Git",
  "Languages",
  "Terminal",
] as const;

export const EDITOR_SETTING_UNITS: Partial<Record<EditorSettingKey, string>> = {
  "editor.fontSize": "px",
  "editor.tabSize": "spaces",
  "terminal.fontSize": "px",
};

export const EDITOR_SETTING_CHOICE_LABELS: Partial<
  Record<
    EditorSettingKey,
    Readonly<Record<string, string | readonly [string, string]>>
  >
> = {
  "editor.fontFamily": {
    system: "System mono",
    cascadiaCode: "Cascadia Code",
    consolas: "Consolas",
    jetbrainsMono: "JetBrains Mono",
    firaCode: "Fira Code",
  },
  "editor.multiCursorModifier": {
    alt: ["Alt", "Option"],
    ctrlCmd: ["Ctrl", "Cmd"],
  },
  "explorer.showIgnored": {
    dimmed: "Dimmed",
    hidden: "Hidden",
  },
  "files.autoSave": {
    off: "Off",
    afterDelay: "After delay",
  },
};
